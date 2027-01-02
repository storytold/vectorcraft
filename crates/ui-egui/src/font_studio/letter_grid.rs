//! The letters of the font on the Glyphs tab of Create Font, and how to start one without a drawing.

use std::borrow::Cow;
use std::sync::Arc;

use craft::behavior::Selection;
use craft::theme::TypeRole;
use craft::ui::buttons::FILLED;
use craft::ui::contract::{CollectionEvent, Gap};
use craft::ui::display::{Elide, EmptyFace, Picture, PictureSize, Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Grid;
use craft::ui::list::{ThumbAspect, ThumbPoints, ThumbSize};
use craft::ui::primitives::{
    ContentPainterCx, HAlign, LoadFailure, LoadedPicture, PaintShape, Priority, Revision, StrokeWidth, TextRun, ThumbPaint, ThumbRender,
    ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::env::Env;
use craft::ui::style::{SurfaceKind, UiTokens};
use craft::ui::tile_grid::{CaptionPlace, ColumnRule, Tile, TileGrid};
use egui::emath::GuiRounding as _;
use vectorcraft_color::Color;
use vectorcraft_engine::font_letters::{Letter, LetterArt};

use super::window::{Contents, Tab, painted};
use super::*;

/// The height of an artboard in its tile, in points.
pub(super) const LETTER: f32 = 28.;

/// The most letters the tab shows at once. A longer list scrolls in the grid, which then builds only the rows in view.
const MOST_WHOLE: usize = 400;

/// The rows of a grid that scrolls.
const ROWS: u16 = 8;

/// The side of the sample tiles shown without a drawing, in points.
const SAMPLE: f32 = 72.;

/// The columns above the grid: the name of the font with its count, and the import button at its whole width.
const HEADER: [ColumnWidth; 2] = [ColumnWidth::fill(1.0), ColumnWidth::Content];

/// The seconds without a change before the letters are read again, and between two looks at a tool edit or a gesture that
/// has to end first.
const WAIT: f64 = 0.3;

/// The store of the pictures of the letters.
const STORE: &str = "create-font-letters";

/// What the letters are read from.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    revision: u64,
    sequence: String,
    components: String,
}

impl Key {
    /// What the letters of `studio` are read from now, in its drawing `state`.
    fn of(studio: &Studio, state: &vectorcraft_engine::DocState) -> Self {
        Self { revision: state.revision, sequence: studio.sequence.clone(), components: studio.features.components.clone() }
    }
}

/// A character of the grid with its artboard, if it has one.
#[derive(Clone, Debug)]
struct Entry {
    character: char,
    letter: Option<Letter>,
}

impl Entry {
    fn drawn(&self) -> bool {
        self.letter.as_ref().is_some_and(|letter| letter.drawn)
    }
}

/// The letters of one drawing's font, read on a job.
#[derive(Clone, Debug, Default)]
pub(super) struct Letters {
    /// The job still to report, if any.
    running: Option<Arc<()>>,
    /// What the last job read.
    read: Option<Key>,
    /// The letters of the last job that found them.
    shown: Option<Arc<Vec<Entry>>>,
    /// Why the last job found no letters, in English.
    error: Option<&'static str>,
    /// The letter selected in the grid.
    selected: Option<char>,
    /// Whether the user selected a letter since the active artboard became active.
    picked: bool,
    /// A letter selected from outside the grid, which the keys start from once the grid has shown it.
    start: Option<char>,
    /// The active artboard the selection follows.
    followed: Option<Followed>,
    /// A change since the last job, with the time it is read when nothing else changes until then.
    changed: Option<(Key, f64)>,
    /// Whether an inline job is to read the letters again.
    requested: bool,
}

/// An artboard that became active.
#[derive(Clone, Copy, Debug)]
struct Followed {
    board: u32,
    /// The letter of the artboard; `None` where it has none, or none that was read yet.
    character: Option<char>,
}

impl Letters {
    /// Takes the letter that the grid has selected. One that differs from the last is the user's.
    fn select(&mut self, selected: Option<char>) {
        self.picked |= selected != self.selected;
        self.selected = selected;
    }

    /// Selects the letter of the active artboard `board` when another artboard became active, or when the artboard has
    /// another letter and the user has selected none since.
    fn follow(&mut self, board: Option<u32>) {
        let Some(board) = board else { return };
        let of_board = |entry: &&Entry| entry.letter.as_ref().is_some_and(|letter| letter.artboard == board);
        let entries = self.shown.as_deref().map_or(&[][..], Vec::as_slice);
        let last = self.followed.filter(|followed| followed.board == board);
        let known = last.and_then(|followed| followed.character).and_then(|character| find(entries, character)).filter(of_board);
        let character = known.or_else(|| entries.iter().find(of_board)).map(|entry| entry.character);
        if last.is_some_and(|followed| followed.character == character) {
            return;
        }
        self.picked &= last.is_some();
        if !self.picked && character.is_some() {
            self.selected = character;
            self.start = character;
        }
        self.followed = Some(Followed { board, character });
    }
}

/// The characters every font shows in the grid: the letters without accents, then the digits.
pub(super) fn basic() -> impl Iterator<Item = char> {
    ["Basic Latin", "Digits"].into_iter().filter_map(builtin_character_set).flat_map(|set| set.chars().collect::<Vec<_>>())
}

/// The basic characters, then the other ones of `letters`, which are in code point order.
fn entries(mut letters: Vec<Letter>) -> Vec<Entry> {
    let mut entries: Vec<_> = basic()
        .map(|character| {
            let letter = letters.binary_search_by_key(&character, |letter| letter.character).ok().map(|at| letters.remove(at));
            Entry { character, letter }
        })
        .collect();
    entries.extend(letters.into_iter().map(|letter| Entry { character: letter.character, letter: Some(letter) }));
    entries
}

/// Reads the letters on a job while the Glyphs tab shows: at once the first time, then after each pause in the changes of
/// the drawing, the character sequence and the components. Inline jobs, which hold up the window, read them again only when
/// `requested`, as the preview does. The last letters stay until the next ones are there.
pub(super) fn update(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context, requested: bool) {
    let inline = app.jobs().runs_inline();
    studio.letters.requested |= inline && requested;
    if app.ui.font_studio_view.tab != Tab::Glyphs || studio.letters.running.is_some() {
        return;
    }
    let Some(state) = app.session.active().filter(|state| studio.uid == Some(state.uid)) else { return };
    let key = Key::of(studio, state);
    // Preview reads the letters again after a job that found none, although nothing changed.
    let again = studio.letters.requested && studio.letters.error.is_some();
    if studio.letters.read.as_ref() == Some(&key) && !again {
        studio.letters.requested = false;
        // A change that was taken back no longer waits. The same change later starts a new pause.
        studio.letters.changed = None;
        return;
    }
    if inline && studio.letters.read.is_some() && !studio.letters.requested {
        return;
    }
    if app.session.tool_editing() || crate::canvas::in_gesture(app, ctx) {
        ctx.request_repaint_after_secs(WAIT as f32);
        return;
    }
    if !inline && studio.letters.read.is_some() {
        let now = ctx.input(|input| input.time);
        let due = match &studio.letters.changed {
            Some((changed, due)) if *changed == key => *due,
            _ => now + WAIT,
        };
        if now < due {
            studio.letters.changed = Some((key, due));
            ctx.request_repaint_after_secs((due - now) as f32);
            return;
        }
        studio.letters.changed = None;
    }
    let (uid, doc) = (state.uid, state.doc.clone());
    let ticket = Arc::new(());
    studio.letters.requested = false;
    studio.letters.running = Some(ticket.clone());
    let (lost_ticket, lost_key) = (ticket.clone(), key.clone());
    let lost = Box::new(move |app: &mut VectorcraftApp| {
        finish(app, uid, &lost_ticket, lost_key, Err(tl_later!("The letters could not be read.")));
    });
    crate::background::look_up(app, "vectorcraft-font-letters", lost, move || {
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
        // The preview says what is wrong with the mapping.
        let read = vectorcraft_engine::font_letters::letters(&doc, &key.sequence, &key.components)
            .map(entries)
            .map_err(|_| tl_later!("The characters do not match the artboards."));
        Box::new(move |app: &mut VectorcraftApp| finish(app, uid, &ticket, key, read))
    });
    ctx.request_repaint();
}

/// Takes the reported job from the active Studio or its draft.
fn finish(app: &mut VectorcraftApp, uid: u64, ticket: &Arc<()>, key: Key, read: Result<Vec<Entry>, &'static str>) {
    let Some(letters) = super::studio_of(app, Some(uid)).map(|studio| &mut studio.letters) else { return };
    if letters.running.take_if(|running| Arc::ptr_eq(running, ticket)).is_none() {
        return;
    }
    letters.read = Some(key);
    match read {
        Ok(read) => {
            letters.shown = Some(Arc::new(read));
            letters.error = None;
        }
        Err(error) => letters.error = Some(error),
    }
}

impl Contents<'_> {
    /// The name of the font, how much of it is drawn, and the grid of its letters.
    pub(super) fn letters(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) {
        self.s.letters.follow(self.active_board.map(|board| board.id));
        self.letters_header(ui, st);
        self.letters_grid(ui, st);
    }

    fn letters_header(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let family = self.s.family.trim();
        let family = if family.is_empty() { tr("Untitled") } else { family };
        let letters = &self.s.letters;
        // Where the letters wait for Preview, an error is about the settings they were read with only.
        let waits = self.manual_preview && letters.read.as_ref().is_some_and(|read| *read != Key::of(self.s, st));
        let error = letters.error.filter(|_| !waits);
        let note = match (error, &letters.shown) {
            (Some(error), _) => tr(error).to_owned(),
            (None, Some(shown)) => {
                let (drawn, total) = (shown.iter().filter(|entry| entry.drawn()).count().to_string(), shown.len().to_string());
                crate::i18n::fmt(tr("{drawn} of {total} letters drawn"), &[("drawn", &drawn), ("total", &total)])
            }
            (None, None) if waits => tr("Press Preview to read the letters.").to_owned(),
            (None, None) => tr("Reading letters…").to_owned(),
        };
        let folders = self.picks_folders;
        let import = Grid::new(&HEADER).fill_width().show(ui, |ui, _| {
            Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
                Text::new(family.to_owned()).role(TypeRole::BodyStrong).elide(Elide::End).show(ui);
                let note = Text::new(note.clone()).role(TypeRole::Caption);
                if error.is_some() { note.tone(Tone::Bad) } else { note.shade(Shade::Muted) }.show(ui);
            });
            import_fonts::pick_button(ui, lang, tl_later!("Import Fonts…"), folders, FILLED)
        });
        if let Some(Some(action)) = import.inner {
            self.asked.action = Some(action);
        }
    }

    fn letters_grid(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) {
        let lang = self.lang;
        let shown = self.s.letters.shown.clone();
        let read = match (&shown, self.s.letters.error) {
            (Some(_), _) => Read::Done,
            (None, Some(_)) => Read::Failed,
            (None, None) => Read::Waiting,
        };
        let entries = shown.unwrap_or_else(|| Arc::new(entries(Vec::new())));
        let side = LETTER + 2. * Env::of(ui).tokens.space.gap.stack;
        let before = self.s.letters.selected;
        // The keys start from the letter the grid was last asked to reveal or the user picked, not from the selection.
        let start = if painted(ui) { self.s.letters.start.take() } else { None };
        let mut selection = before.map_or_else(Selection::default, Selection::single);
        let source = keyed(&entries[..], |entry: &Entry| entry.character).with_text(|entry| Cow::Owned(entry.character.to_string()));
        let grid = TileGrid::<char>::new(crate::i18n::tr(lang, "Letters")).select(SelectMode::Single).caption(CaptionPlace::None);
        let grid = grid.column_rule(ColumnRule::FillRow).thumb_size(ThumbSize::Custom(ThumbPoints::new(side.round() as u16)));
        let grid = if entries.len() > MOST_WHOLE { grid.max_rows(ROWS) } else { grid.natural_height(true) };
        let grid = if let Some(start) = start { grid.reveal(start) } else { grid };
        let out = grid.selection(Bind::bound(&mut selection)).show_items(ui, &source, &mut |character, _| {
            find(&entries, *character).map_or_else(|| Tile::new(character.to_string()), |entry| tile(lang, st.uid, side, entry, read))
        });
        let selected = selection.lead.or(before);
        self.s.letters.select(selected);
        let grid = out.response.response.id;
        if painted(ui) && ui.memory(|memory| memory.has_focus(grid)) {
            // The selected letter scrolls into view in place of the whole grid. One under the pointer stays there for a
            // second click.
            let pending = self.s.reveal.as_ref().is_some_and(|reveal| reveal.id == grid);
            if let Some(tile) = out.response.shown.iter().find(|tile| Some(tile.key) == selected) {
                if pending {
                    self.s.reveal = None;
                }
                if (pending || start.is_some() || selected != before) && !ui.rect_contains_pointer(tile.rect) {
                    self.s.body_scroll.start(ui, tile.rect, None);
                }
            } else if pending && start.is_none() && selected.is_some_and(|character| find(&entries, character).is_some()) {
                // A grid that scrolls by itself shows its selected letter in the next frame.
                self.s.letters.start = selected;
                ui.ctx().request_repaint();
            }
        }
        for event in out.response.events {
            if let CollectionEvent::Activate(character) = event {
                self.open_letter(st, character);
            }
        }
    }

    /// Goes to the artboard of `character`, or adds one.
    fn open_letter(&mut self, st: &vectorcraft_engine::DocState, character: char) {
        let glyphs = match glyph_artboards(&st.doc, &self.s.sequence) {
            Ok(glyphs) => glyphs,
            Err(error) => return self.s.fail(error),
        };
        if let Ok(at) = glyphs.binary_search_by_key(&character, |(mapped, _)| *mapped) {
            self.asked.jump = Some(glyphs[at].1);
        } else if let Some(reason) = add_refusal(&st.doc, &self.s.sequence, glyphs.len()) {
            self.s.fail(reason.to_owned());
        } else {
            self.asked.add = Some(character);
        }
    }

    /// How to start a font without a drawing.
    pub(super) fn first_letter(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let picture = Picture::painter(tr("Letters A, B and C"), ThumbAspect::of_size(ui.available_width(), SAMPLE), sample_letters);
        picture.extent(PictureSize::Fill).show(ui);
        let text = tr("Draw one letter on each artboard. Name the artboards A, B, C and so on, and they appear here.");
        Notice::new(Tone::Neutral, text).title(tr("Draw your first letter")).layout(NoticeLayout::Centred).show(ui);
        let (folders, action) = (self.picks_folders, &mut self.asked.action);
        Row::new().fill_width().align(RowAlign::Center).wrap(true).show(ui, |ui, _| {
            if Button::new(tr("Open Drawing…")).show(ui).clicked() {
                *action = Some("open");
            }
            *action = action.or(import_fonts::pick_button(ui, lang, tl_later!("Import Fonts…"), folders, FILLED));
        });
    }
}

/// The entry of `character`.
fn find(entries: &[Entry], character: char) -> Option<&Entry> {
    // Behind the basic characters, which are few, the others are in code point order.
    let (basic, others) = entries.split_at(basic().count().min(entries.len()));
    let other = || others.binary_search_by_key(&character, |entry| entry.character).ok().map(|at| &others[at]);
    basic.iter().find(|entry| entry.character == character).or_else(other)
}

/// Whether the letters of a drawing are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// The first job has not reported yet.
    Waiting,
    /// No job found the letters.
    Failed,
    /// A job found the letters.
    Done,
}

/// The tile of `entry` in the drawing `uid`, with a picture `side` points wide and high. Only letters that are `read` can
/// be called missing.
fn tile(lang: crate::i18n::Lang, uid: u64, side: f32, entry: &Entry, read: Read) -> Tile<'_> {
    let text = entry.character.to_string();
    let missing = read == Read::Done && !entry.drawn();
    let name = if missing { tl_later!("Letter {letter}, not drawn") } else { tl_later!("Letter {letter}") };
    let tile = Tile::new(text.clone()).accessible_name(crate::i18n::fmt(crate::i18n::tr(lang, name), &[("letter", &text)]));
    if read == Read::Waiting {
        return tile.empty_face(EmptyFace::Waiting);
    }
    if !entry.drawn() {
        return tile.glyph(text).empty_face(EmptyFace::Unmade);
    }
    // Artwork without outlines, as live type, shows as the character.
    let Some(art) = entry.letter.as_ref().and_then(|letter| letter.art.as_ref()) else { return tile.glyph(text) };
    tile.thumb(ThumbAspect::SQUARE, move |cx, rect| paint_letter(cx, rect, side, (uid, entry.character), art))
}

/// The picture of a letter, drawn on a job.
struct Request<'a> {
    art: &'a Arc<LetterArt>,
    size: [u32; 2],
    density: f32,
}

/// A letter of a drawing in one ink.
type PictureKey = (u64, char, [u8; 4]);

impl ThumbSource<PictureKey> for Request<'_> {
    fn revision(&self, _: &PictureKey, _: &ThumbRequest) -> Revision {
        Revision::of(&(self.art.key(), self.size, self.density.to_bits(), crate::panels::color_key()))
    }

    fn render(&self, (_, _, ink): &PictureKey, _: &ThumbRequest) -> ThumbRender {
        let (art, size, density) = (self.art.clone(), self.size, self.density);
        let [r, g, b, a] = *ink;
        let ink = egui::Color32::from_rgba_premultiplied(r, g, b, a);
        let colors = vectorcraft_color::cms::active();
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".to_owned()));
            }
            vectorcraft_color::cms::with_active(colors, || draw(&art, size, density, ink)).map(LoadedPicture::Image).map_err(LoadFailure::Message)
        }))
    }
}

/// Paints the letter `art` in the middle of `rect`, `side` points wide and high, in the ink of the tile. A letter out of
/// view is not drawn.
fn paint_letter(cx: &ContentPainterCx<'_>, rect: egui::Rect, side: f32, (uid, character): (u64, char), art: &Arc<LetterArt>) {
    if !cx.painter.clip_rect().intersects(rect) {
        return;
    }
    let ctx = cx.painter.ctx();
    let rect = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side)).round_to_pixels(ctx.pixels_per_point());
    let (size, density) = preview_well::raster(ctx, rect.size());
    if size.contains(&0) {
        return;
    }
    let thumbs = Thumbnails::in_context(ctx, STORE, ThumbnailOptions::new());
    let asked = ThumbRequest::exact(rect.width().max(rect.height()), density);
    let source = Request { art, size, density };
    let state = thumbs.state(ctx, &source, &(uid, character, cx.ink().to_array()), &asked, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false));
}

/// `art` in `ink` on a transparent picture of `size` pixels with `density` pixels per point.
pub(super) fn draw(art: &LetterArt, size: [u32; 2], density: f32, ink: egui::Color32) -> Result<egui::ColorImage, String> {
    let [r, g, b, _] = ink.to_normalized_gamma_f32();
    let side = f64::from(size[0].min(size[1])) / f64::from(density);
    let doc = art.fit(side, f64::from(LETTER), Color::from_display_rgb([r, g, b]))?;
    Ok(preview_well::render(&doc, size, density))
}

/// The first three letters of a font: a drawn A, and the places of B and C.
fn sample_letters(cx: &ContentPainterCx<'_>, rect: egui::Rect) {
    let style = cx.style_cx();
    let gap = style.tokens.space.gap.inline;
    let mut well = style.surface(SurfaceKind::Sunken);
    well.radius = UiTokens::corner(style.tokens.shape.radius.sm);
    let row = egui::Rect::from_center_size(rect.center(), egui::vec2(3. * SAMPLE + 2. * gap, SAMPLE));
    cx.with_draw(|draw| {
        for (index, letter) in ["A", "B", "C"].into_iter().enumerate() {
            let plate = egui::Rect::from_min_size(row.min + egui::vec2(index as f32 * (SAMPLE + gap), 0.), egui::Vec2::splat(SAMPLE));
            let ink = if index == 0 {
                draw.surface_styled(plate, &well);
                draw.stroke(&PaintShape::Rect(plate, well.radius), StrokeWidth::Thick, draw.role(|colors| colors.accent.indicator));
                draw.role(|colors| colors.text.normal)
            } else {
                let edge = plate.shrink(draw.width(StrokeWidth::Thin) / 2.);
                let around = [edge.left_top(), edge.right_top(), edge.right_bottom(), edge.left_bottom(), edge.left_top()];
                draw.dashed(&around, draw.dashes(), StrokeWidth::Thin, draw.role(|colors| colors.line.control_edge));
                draw.role(|colors| colors.text.faint)
            };
            draw.text(plate, &TextRun::new(letter).role(TypeRole::Display).align(HAlign::Center).color(ink));
        }
    });
}

#[cfg(test)]
mod tests {
    use craft::host::ManualJobs;
    use craft::host::queue::Cancel;
    use craft::ui::contract::Role;
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Document, Node};

    use super::super::tests::{open_tab, settle_preview, studio_with_a_clean_glyph, studio_with_jobs};
    use super::*;
    use crate::tests::panel_harness::Panel;

    /// Create Font on a drawing with an artboard for each of `names`. A rectangle is drawn on the first one.
    fn window(names: &[&str]) -> Panel {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                let id = doc.next_artboard_id();
                let x = 340. * index as f64;
                let board = vectorcraft_doc::Artboard { id, rect: Rect::new(x, 0., x + 300., 500.), ..doc.artboards[0].clone() };
                doc.artboards.push(board);
            }
            doc.artboards[index].name = (*name).into();
        }
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(40., 60., 200., 300.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), margin: 50, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        settle_preview(&mut panel);
        panel
    }

    fn active_board(panel: &Panel) -> Option<String> {
        let app = panel.app();
        let index = app.view()?.artboard;
        app.session.active()?.doc.artboards.get(index).map(|board| board.name.clone())
    }

    fn error(panel: &Panel) -> String {
        panel.app().ui.font_studio.as_ref().map(|studio| studio.error.clone()).unwrap_or_default()
    }

    /// The tab names the font, counts its letters and says of each one whether it is drawn. A character past the basic ones
    /// joins them.
    #[test]
    fn the_tab_shows_which_letters_are_drawn() {
        let panel = window(&["A", "B", "\u{C9}"]);
        assert!(panel.shows("Proof") && panel.shows("1 of 63 letters drawn"), "{:?}", panel.texts());
        assert!(panel.shows("Letter A") && !panel.shows("Letter A, not drawn"));
        for missing in ["Letter B, not drawn", "Letter z, not drawn", "Letter 9, not drawn", "Letter \u{C9}, not drawn"] {
            assert!(panel.shows(missing), "{missing}");
        }
    }

    /// The preview shows the drawn letters while other mapped artboards are empty, and a note names the first letter to draw
    /// and counts the rest. An export still reports the empty artboard.
    #[test]
    fn the_preview_shows_the_letters_drawn_so_far() {
        let mut panel = window(&["A", "B", "\u{C9}"]);
        let preview_error = |panel: &Panel| panel.app().ui.font_studio.as_ref().unwrap().live.error.clone();
        assert_eq!(preview_error(&panel), None);
        assert!(panel.shows("Font preview A") && panel.shows("1 of 63 letters drawn"), "{:?}", panel.texts());
        // 62 of the 63 letters are missing: B and 61 others.
        assert!(!panel.painted("B and 61 more letters are not drawn yet").is_empty(), "{:?}", panel.texts());

        panel.set_text("Sample", "AZ");
        settle_preview(&mut panel);
        assert_eq!(preview_error(&panel), None);
        assert!(panel.shows("Font preview AZ"));
        assert!(!panel.painted("Z and 61 more letters are not drawn yet").is_empty(), "the letter the sample needs comes first");

        // A browser builds the font at the click. The desktop asks for the file first.
        let picker = crate::tests::picks::scripted_browser(&mut panel.app());
        panel.click("Export TTF");
        panel.frame();
        assert!(picker.requests().is_empty(), "there is no font to save");
        assert_eq!(error(&panel), "The artboard for B has no filled shape. Draw a closed path with a fill on it.");
    }

    /// A drawing in which each artboard has its letter needs no note, also with most of the alphabet missing.
    #[test]
    fn no_note_while_each_artboard_has_its_letter() {
        let mut panel = window(&["A"]);
        assert!(panel.shows("Font preview A") && !panel.texts().iter().any(|(text, _)| text.contains("not drawn yet")));
        panel.set_text("Sample", "\u{C9}");
        settle_preview(&mut panel);
        assert_eq!(panel.painted("\u{C9} and 61 more letters are not drawn yet").len(), 1, "{:?}", panel.texts());
    }

    /// A letter typed as a base and an accent is noted as the accented letter that the font has an artboard for.
    #[test]
    fn the_note_names_the_letter_an_accent_makes() {
        let mut panel = window(&["A", "\u{C9}"]);
        panel.set_text("Sample", "E\u{301}");
        settle_preview(&mut panel);
        assert_eq!(panel.painted("\u{C9} and 61 more letters are not drawn yet").len(), 1, "{:?}", panel.texts());
    }

    /// A scroll bar that appears leaves the window and the settings as wide as they were. In the padding beside them, a drag
    /// and the wheel scroll the settings.
    #[test]
    fn the_scroll_bar_stands_beside_the_settings() {
        let mut panel = window(&["A"]);
        let dialog = |panel: &Panel| panel.rect_role("Create Font", craft::ui::contract::Role::DIALOG);
        let before = (dialog(&panel).width(), panel.rect("Letter A").width());
        panel.room(egui::vec2(800., 500.)).frame();
        for _ in 0..5 {
            panel.advance(0.1);
            panel.frame();
        }
        let after = (dialog(&panel).width(), panel.rect("Letter A").width());
        assert!((after.0 - before.0).abs() < 0.5 && (after.1 - before.1).abs() < 0.5, "{before:?} became {after:?}");

        let (texts, place) = (panel.texts(), dialog(&panel));
        let bar = egui::pos2(panel.rect("Letters").right() + 9., place.center().y);
        panel.drag_hold_between(bar, bar + egui::vec2(0., 60.));
        panel.release();
        assert_eq!(dialog(&panel), place, "the window stays");
        let dragged = panel.texts();
        assert_ne!(dragged, texts, "a drag scrolls the settings");
        panel.scroll_at(bar, -60.);
        assert_ne!(panel.texts(), dragged, "the wheel scrolls the settings");
    }

    /// A long family name is cut before the import button beside it.
    #[test]
    fn a_long_family_name_leaves_the_import_button_whole() {
        let mut panel = window(&["A"]);
        let name = "Proof Condensed ".repeat(20);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.family = name.clone();
        }
        for width in [380., 560.] {
            panel.exact_window(egui::vec2(width, 1600.)).frame();
            panel.frame();
            panel.assert_whole(&["Import Fonts…"], width);
            assert!(panel.elided(name.trim()), "{width}: {:?}", panel.cut_texts());
        }
    }

    /// Drawing a letter, and clearing it, changes its tile and the count.
    #[test]
    fn the_letters_follow_the_drawing() {
        let mut panel = window(&["A", "B"]);
        panel.app().run("shape.rectangle", serde_json::json!({"x": 400, "y": 60, "width": 100, "height": 200})).unwrap();
        settle_preview(&mut panel);
        assert!(panel.shows("2 of 62 letters drawn") && panel.shows("Letter B"));
        panel.app().run("edit.undo", serde_json::json!({})).unwrap();
        settle_preview(&mut panel);
        assert!(panel.shows("1 of 62 letters drawn") && panel.shows("Letter B, not drawn"));
    }

    /// The characters field maps the artboards. While it does not match them the last letters stay.
    #[test]
    fn the_letters_follow_the_character_sequence() {
        let mut panel = window(&["A", "B"]);
        for (sequence, drawn, note) in
            [("xyz", "Letter A", "The characters do not match the artboards."), ("xy", "Letter x", "1 of 62 letters drawn")]
        {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.sequence = sequence.into();
                studio.settings_changed();
            }
            settle_preview(&mut panel);
            assert!(panel.shows(drawn) && panel.shows(note), "{sequence}: {:?}", panel.texts());
        }
        assert!(!panel.shows("The characters do not match the artboards."));
        assert!(panel.selected("Letter x"), "the active artboard draws x now");
    }

    /// When the first job finds no letters, the tiles show their characters and none is called missing.
    #[test]
    fn a_failed_first_read_shows_the_characters() {
        let panel = window(&["A", "A"]);
        assert!(panel.shows("The characters do not match the artboards."), "{:?}", panel.texts());
        assert!(panel.shows("Letter Q") && !panel.painted("Q").is_empty());
    }

    /// The letters are read again once the changes pause.
    #[test]
    fn a_pause_in_the_changes_reads_the_letters() {
        let mut panel = window(&["A"]);
        let running = |panel: &Panel| panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.letters.running.is_some());
        for sequence in ["b", "bc", "x"] {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.sequence = sequence.into();
            }
            panel.advance(WAIT * 0.6);
            panel.frame();
            assert!(!running(&panel), "{sequence} is a new change");
        }
        panel.advance(WAIT * 1.2);
        panel.frame();
        assert!(running(&panel));
        settle_preview(&mut panel);
        assert!(panel.shows("Letter x"));
    }

    /// A change that is taken back before it is read does not shorten the pause of the same change made again.
    #[test]
    fn a_change_made_again_waits_for_its_own_pause() {
        let mut panel = window(&["A"]);
        let set = |panel: &mut Panel, sequence: &str| {
            panel.app().ui.font_studio.as_mut().unwrap().sequence = sequence.into();
            panel.frame();
        };
        let running = |panel: &Panel| panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.letters.running.is_some());
        set(&mut panel, "b");
        set(&mut panel, "");
        panel.advance(WAIT * 1.2);
        set(&mut panel, "b");
        assert!(!running(&panel), "the second change has just begun");
        panel.advance(WAIT * 1.2);
        panel.frame();
        assert!(running(&panel));
        settle_preview(&mut panel);
        assert!(panel.shows("Letter b"));
    }

    /// The letters keep their places while the drawing is read for the first time.
    #[test]
    fn the_grid_has_its_size_before_the_letters_are_read() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = studio_with_jobs(jobs.clone());
        panel.frame();
        assert!(panel.shows("Reading letters…") && panel.shows("Letter B"), "no letter is called missing yet");
        let waiting = panel.rect("Letter 9");
        jobs.run_all();
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(!panel.shows("Reading letters…"));
        let ready = panel.rect("Letter 9, not drawn");
        assert!((ready.min - waiting.min).abs().max_elem() < 1. && (ready.size() - waiting.size()).abs().max_elem() < 1., "{waiting:?}, {ready:?}");
    }

    /// The grid is one Tab stop. The arrows move in both directions.
    #[test]
    fn the_arrows_move_between_the_letters() {
        let mut panel = window(&["A"]);
        assert!(panel.selected("Letter A"), "the letter of the active artboard is selected");
        let first = panel.rect("Letter A");
        let columns = ('B'..='Z').take_while(|letter| panel.rect(&format!("Letter {letter}, not drawn")).top() < first.bottom()).count() + 1;
        assert!(columns > 1, "{columns} columns");
        panel.click("Letter A");
        panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert!(panel.selected("Letter B, not drawn"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        let below = char::from(b'B' + columns as u8);
        assert!(panel.selected(&format!("Letter {below}, not drawn")), "{below} is below B in {columns} columns");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert!(!panel.focus_stop().contains("Letter"), "{}", panel.focus_stop());
    }

    /// A wider window shows more letters in a row.
    #[test]
    fn a_wider_window_has_more_columns() {
        let columns = |width: f32| {
            let mut panel = studio_with_a_clean_glyph();
            panel.exact_window(egui::vec2(width, 1600.)).frame();
            settle_preview(&mut panel);
            let row = panel.rect("Letter A");
            ('B'..='Z').take_while(|letter| panel.rect(&format!("Letter {letter}, not drawn")).top() < row.bottom()).count() + 1
        };
        let (narrow, wide) = (columns(380.), columns(560.));
        assert!(narrow > 1 && wide > narrow, "{narrow} and {wide} columns");
    }

    /// In a narrow window whose settings scroll, the last column of letters takes the pointer up to its right edge, which the
    /// scroll bar does not cover.
    #[test]
    fn the_scroll_bar_leaves_the_last_column_free() {
        let mut panel = window(&["A"]);
        panel.exact_window(egui::vec2(380., 700.)).frame();
        settle_preview(&mut panel);
        let row = panel.rect("Letter A");
        let (last, tile) = ('B'..='Z')
            .map(|letter| (letter, panel.rect(&format!("Letter {letter}, not drawn"))))
            .take_while(|(_, tile)| tile.top() < row.bottom())
            .last()
            .unwrap();
        panel.double_click_at(tile.right_center() - egui::vec2(2., 0.));
        panel.frame();
        assert_eq!(active_board(&panel), Some(format!("U+{:04X}", u32::from(last))));
    }

    /// Enter and a double click go to the artboard of a letter.
    #[test]
    fn a_letter_opens_its_artboard() {
        let mut panel = window(&["A", "B", "C"]);
        assert_eq!(active_board(&panel).as_deref(), Some("A"));
        panel.double_click("Letter B, not drawn");
        panel.frame();
        assert_eq!(active_board(&panel).as_deref(), Some("B"));
        panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert_eq!(active_board(&panel).as_deref(), Some("B"), "the arrow only selects");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        assert_eq!(active_board(&panel).as_deref(), Some("C"));
    }

    /// A letter without an artboard gets one, in one undo step.
    #[test]
    fn a_letter_without_an_artboard_gets_one() {
        let mut panel = window(&["A"]);
        panel.double_click("Letter Q, not drawn");
        panel.frame();
        assert_eq!(active_board(&panel).as_deref(), Some("U+0051"));
        settle_preview(&mut panel);
        assert!(panel.selected("Letter Q, not drawn"));
        panel.app().run("edit.undo", serde_json::json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), 1);
    }

    /// A letter picked after an artboard was added stays selected when the new letter is read, so the next one can be added.
    #[test]
    fn several_letters_get_artboards_one_after_the_other() {
        let mut panel = window(&["A"]);
        panel.click("Letter Q, not drawn");
        for name in ["U+0051", "U+0052", "U+0053"] {
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            panel.frame();
            assert_eq!(active_board(&panel).as_deref(), Some(name));
            panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
            settle_preview(&mut panel);
        }
        assert!(panel.selected("Letter T, not drawn"));
    }

    /// A letter picked before the first read reports stays selected.
    #[test]
    fn a_letter_picked_before_the_letters_are_read_stays() {
        let read = |letters: Vec<Letter>| Some(Arc::new(entries(letters)));
        let letter = |character, artboard| Letter { character, artboard, drawn: false, art: None };
        let mut letters = Letters::default();
        letters.follow(Some(7));
        letters.select(Some('z'));
        letters.shown = read(vec![letter('A', 7)]);
        letters.follow(Some(7));
        assert_eq!((letters.selected, letters.start), (Some('z'), None));
        letters.shown = read(vec![letter('A', 7), letter('B', 8)]);
        letters.follow(Some(8));
        assert_eq!((letters.selected, letters.start.take()), (Some('B'), Some('B')), "another artboard became active");
        letters.shown = read(vec![letter('A', 7), letter('C', 8)]);
        letters.follow(Some(8));
        assert_eq!((letters.selected, letters.start), (Some('C'), Some('C')), "the artboard has another letter");
        // Back on the letter of the artboard, the selection is still the user's.
        letters.start = None;
        letters.select(Some('z'));
        letters.select(Some('C'));
        letters.shown = read(vec![letter('A', 7), letter('D', 8)]);
        letters.follow(Some(8));
        assert_eq!((letters.selected, letters.start), (Some('C'), None), "the user selected C");
        letters.follow(Some(7));
        assert_eq!((letters.selected, letters.start), (Some('A'), Some('A')), "another artboard became active again");
    }

    /// With a character sequence no artboard can be added, and the window says why.
    #[test]
    fn a_character_sequence_refuses_new_artboards() {
        let mut panel = window(&["A"]);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.sequence = "A".into();
            studio.settings_changed();
        }
        settle_preview(&mut panel);
        panel.double_click("Letter Q, not drawn");
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), 1);
        assert_eq!(error(&panel), ARTBOARD_NAME_MAPPING_GUIDANCE);
    }

    /// The selection follows the active artboard, and stays where the user put it while that artboard stays active.
    #[test]
    fn the_selection_follows_the_active_artboard() {
        let mut panel = window(&["A", "B"]);
        panel.click("Letter z, not drawn");
        panel.frame();
        assert!(panel.selected("Letter z, not drawn"));
        panel.app().run("view.goToArtboard", serde_json::json!({"index": 1})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.selected("Letter B, not drawn"));
    }

    /// The keys start from the letter of the active artboard, also when it became active outside the grid.
    #[test]
    fn the_keys_start_from_the_letter_of_the_active_artboard() {
        let mut panel = window(&["A", "B"]);
        panel.click("Letter A");
        panel.frame();
        panel.app().run("view.goToArtboard", serde_json::json!({"index": 1})).unwrap();
        panel.frame();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        assert_eq!(active_board(&panel).as_deref(), Some("B"));
        panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert!(panel.selected("Letter C, not drawn"));
    }

    /// In a window that shows a part of the grid, the letter picked with the keys scrolls into view, and so does the
    /// selected letter when the grid takes the focus.
    #[test]
    fn the_selected_letter_scrolls_into_view() {
        let mut panel = window(&["A"]);
        panel.exact_window(egui::vec2(500., 440.)).frame();
        settle_preview(&mut panel);
        let settle = |panel: &mut Panel| {
            for _ in 0..3 {
                panel.advance(1.);
                panel.frame();
            }
        };
        let last = "Letter 9, not drawn";
        assert!(!panel.in_view(last), "the window cuts the grid");
        panel.click("Letter A");
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        settle(&mut panel);
        assert!(panel.selected(last) && panel.in_view(last));
        panel.key(egui::Key::Home, egui::Modifiers::NONE);
        settle(&mut panel);
        assert!(panel.selected("Letter A") && panel.in_view("Letter A") && !panel.in_view(last));

        // Shift+Tab from the grid goes to the control before it.
        panel.key(egui::Key::Tab, egui::Modifiers::SHIFT);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            (studio.letters.selected, studio.letters.start) = (Some('9'), Some('9'));
        }
        settle(&mut panel);
        assert!(!panel.in_view(last), "a grid without the focus does not scroll");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        settle(&mut panel);
        assert!(panel.focus_stop().contains("Letter") && panel.in_view(last), "{}", panel.focus_stop());
    }

    /// Inline jobs read the letters once, then again when Preview is pressed.
    #[test]
    fn inline_letters_wait_for_the_preview_button() {
        let mut panel = studio_with_jobs(Arc::new(craft::host::InlineJobs));
        settle_preview(&mut panel);
        assert!(panel.shows("1 of 62 letters drawn") && panel.shows("Letter A"));
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.sequence = "B".into();
            studio.settings_changed();
        }
        settle_preview(&mut panel);
        assert!(panel.shows("Letter A"), "the change waits");
        panel.click("Preview");
        settle_preview(&mut panel);
        assert!(panel.shows("Letter B") && panel.shows("Letter A, not drawn"));
        assert!(panel.app().ui.font_studio.as_ref().is_some_and(|studio| !studio.letters.requested));

        let error = "The characters do not match the artboards.";
        for (sequence, press, shows) in [("xyz", true, true), ("y", false, false)] {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.sequence = sequence.into();
                studio.settings_changed();
            }
            if press {
                panel.click("Preview");
            }
            settle_preview(&mut panel);
            assert_eq!(panel.shows(error), shows, "{sequence}: {:?}", panel.texts());
        }
    }

    /// Where the first inline read fails, the window says how to read the letters once the settings have changed.
    #[test]
    fn a_failed_inline_read_names_the_button() {
        let mut panel = studio_with_jobs(Arc::new(craft::host::InlineJobs));
        for (sequence, note) in [("xyz", "The characters do not match the artboards."), ("x", "Press Preview to read the letters.")] {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.sequence = sequence.into();
                if sequence == "xyz" {
                    studio.letters = Letters::default();
                }
                studio.settings_changed();
            }
            settle_preview(&mut panel);
            assert!(panel.shows(note), "{sequence}: {:?}", panel.texts());
        }
    }

    /// Preview reads the letters again after a job that was lost, without a change of the drawing or the settings.
    #[test]
    fn preview_reads_the_letters_again_after_a_lost_job() {
        const LOST: &str = "The letters could not be read.";
        let mut panel = studio_with_jobs(Arc::new(craft::host::InlineJobs));
        settle_preview(&mut panel);
        let (uid, ticket) = (panel.app().session.active().unwrap().uid, Arc::new(()));
        let key = {
            let mut app = panel.app();
            let letters = &mut app.ui.font_studio.as_mut().unwrap().letters;
            letters.running = Some(ticket.clone());
            letters.read.clone().unwrap()
        };
        finish(&mut panel.app(), uid, &ticket, key, Err(LOST));
        settle_preview(&mut panel);
        assert!(panel.shows(LOST), "nothing asked for another read yet");
        panel.click("Preview");
        settle_preview(&mut panel);
        assert!(!panel.shows(LOST) && panel.shows("1 of 62 letters drawn"), "{:?}", panel.texts());
    }

    /// A grid without a selected letter scrolls into view when it takes the focus.
    #[test]
    fn a_grid_without_a_selection_scrolls_into_view() {
        let mut panel = window(&["Notes"]);
        panel.exact_window(egui::vec2(500., 260.)).frame();
        settle_preview(&mut panel);
        assert!(!panel.in_view("Letters"), "the grid starts below the view");
        panel.focus("Letters");
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(panel.in_view("Letters"));
    }

    /// A click on a letter in a window that shows a part of the grid leaves the letters where they are, so a second click
    /// opens the same letter.
    #[test]
    fn a_click_does_not_scroll_the_letters() {
        let mut panel = window(&["A"]);
        panel.exact_window(egui::vec2(500., 520.)).frame();
        settle_preview(&mut panel);
        let before = panel.rect("Letter C, not drawn");
        assert!(panel.in_view("Letter C, not drawn"));
        panel.click("Letter C, not drawn");
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert_eq!(panel.rect("Letter C, not drawn"), before);
    }

    /// The letters are read only while their tab shows.
    #[test]
    fn another_tab_reads_no_letters() {
        let mut panel = window(&["A", "B"]);
        open_tab(&mut panel, "Info");
        panel.app().run("shape.rectangle", serde_json::json!({"x": 400, "y": 60, "width": 100, "height": 200})).unwrap();
        settle_preview(&mut panel);
        let read = |panel: &Panel| panel.app().ui.font_studio.as_ref().and_then(|studio| studio.letters.read.as_ref().map(|key| key.revision));
        let revision = panel.app().session.active().unwrap().revision;
        assert_ne!(read(&panel), Some(revision));
        open_tab(&mut panel, "Glyphs");
        settle_preview(&mut panel);
        assert_eq!(read(&panel), Some(revision));
        assert!(panel.shows("2 of 62 letters drawn"));
    }

    /// Unchanged letters are read once.
    #[test]
    fn read_letters_start_no_other_job() {
        let mut panel = window(&["A"]);
        for _ in 0..3 {
            panel.frame();
        }
        assert!(!panel.app().background.looking_up());
        assert!(panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.letters.running.is_none()));
    }

    /// A job that is lost is reported and not started again for the same drawing.
    #[test]
    fn a_lost_job_is_reported_once() {
        let mut panel = window(&["A"]);
        let (uid, ticket) = (panel.app().session.active().unwrap().uid, Arc::new(()));
        let key = {
            let mut app = panel.app();
            let letters = &mut app.ui.font_studio.as_mut().unwrap().letters;
            letters.running = Some(ticket.clone());
            letters.read.clone().unwrap()
        };
        finish(&mut panel.app(), uid, &Arc::new(()), key.clone(), Err("another job"));
        panel.frame();
        assert!(!panel.shows("another job"), "the result of a job that was replaced is dropped");
        finish(&mut panel.app(), uid, &ticket, key, Err("The letters could not be read."));
        panel.frame();
        assert!(panel.shows("The letters could not be read.") && panel.shows("Letter A"), "the last letters stay");
        assert!(!panel.app().background.looking_up());
    }

    /// The picture of a letter has its outline in the ink, and is drawn on a job, which a canceled request ends.
    #[test]
    fn a_letter_is_drawn_on_a_job() -> Result<(), String> {
        let mut doc = Document::new(500., 1000.);
        doc.artboards[0].name = "l".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(150., 100., 350., 900.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        let letter = vectorcraft_engine::font_letters::letters(&doc, "", "")?.remove(0);
        let art = letter.art.ok_or("no outline")?;
        let ink = egui::Color32::from_rgb(200, 40, 40);
        let (source, request) = (Request { art: &art, size: [88, 88], density: 2. }, ThumbRequest::exact(44., 2.));
        let job = || match source.render(&(1, 'l', ink.to_array()), &request) {
            ThumbRender::Later(job) => job,
            _ => panic!("expected a deferred picture"),
        };
        let Ok(LoadedPicture::Image(image)) = job()(&Cancel::new()) else { panic!("expected the picture") };
        assert_eq!(image.size, [88, 88]);
        assert_eq!(image.pixels[44 * 88 + 44], ink);
        let rows = image.pixels.chunks(88).filter(|row| row.iter().any(|pixel| pixel.a() > 0)).count() as f32;
        assert!((rows - LETTER * 2. * 0.8).abs() <= 2., "a letter of 0.8 of its artboard is {rows} pixels high");
        let cancel = Cancel::new();
        cancel.cancel();
        assert!(job()(&cancel).is_err());
        Ok(())
    }

    /// Characters past the basic ones follow them in code point order, and each entry is found by its character.
    #[test]
    fn other_characters_follow_the_basic_ones() {
        let letter = |character| Letter { character, artboard: 0, drawn: true, art: None };
        let entries = entries(vec![letter('!'), letter('b'), letter('\u{C9}'), letter('\u{416}')]);
        let basic = basic().count();
        assert_eq!(entries[..basic].iter().filter(|entry| entry.drawn()).map(|entry| entry.character).collect::<String>(), "b");
        assert_eq!(entries[basic..].iter().map(|entry| entry.character).collect::<String>(), "!\u{C9}\u{416}");
        for character in ['A', 'b', '!', '\u{416}'] {
            assert_eq!(find(&entries, character).map(|entry| entry.character), Some(character));
        }
        assert!(find(&entries, '?').is_none());
    }

    /// Without a drawing the window says how to start: with a drawing, or with fonts.
    #[test]
    fn without_a_drawing_the_window_says_how_to_start() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1000.)).frame();
        assert!(panel.shows("Draw your first letter") && panel.shows_role("Letters A, B and C", Role::IMAGE));
        for action in ["Open Drawing…", "Import Fonts…"] {
            assert!(panel.enabled_role(action, Role::BUTTON), "{action}");
        }
        assert!(!panel.shows_role("Glyphs", Role::TAB) && !panel.shows("Sample") && !panel.shows("Export TTF"));
    }
}
