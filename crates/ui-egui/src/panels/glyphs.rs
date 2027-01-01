//! Glyphs panel: every character the current font maps (its cmap), drawn from the font's own
//! outlines, or in its own colors for a color glyph ([`colors`]); Show › Entire Font adds the glyphs
//! no character maps, by glyph id. Double-click
//! inserts the character, in the font the panel shows, at the Type tool's caret (or appends it to
//! the selected text objects).
//! A recently used glyph is drawn and inserted in the font it was picked from, whatever font the
//! panel shows, or in the panel's font when it was saved without one.
//! The character selected with the Type tool is marked in the grid.
//! The grid, the font pickers, the category list and the zoom are the framework's
//! [`GlyphsPanel`]; this module is its source ([`VcGlyphs`]) and what its outputs do.
//! A character whose glyph has alternates has a triangle in its cell's lower right corner that opens
//! a pop-up of those alternates; picking one inserts the character drawn with it
//! ([`insert_alternate`]). In Entire Font a glyph no character maps has the triangle too, and a
//! pick goes on the selected character or into the text as a double-click on its cell does.
//! Show › Alternates for Selection lists that character's alternate glyphs instead (as it stands in
//! its word), and a double-click applies the OpenType feature that draws one to that character
//! alone, so the text stays real text that joins its neighbors. A double-click on a glyph no
//! character maps in Entire Font does the same when the selected character's font gives that glyph
//! as one of its alternates in its word. A glyph no feature reaches whose name does not belong to
//! another letter is applied as a glyph choice, which may not join. A glyph that a ligature gives
//! goes in as the characters of that ligature, at the caret or over the selection, and at a caret
//! any other glyph goes in as one character with a glyph choice ([`insertion`]). The remaining
//! glyphs are drawn dimmed, and their notes say why they cannot be applied to the selection.
//! A right-click on a character, or on a glyph that a double-click inserts, offers Insert Glyph. A
//! right-click on another glyph without a character offers Apply Alternate. Both use the same text
//! target as double-click or Enter.
//! With Show East Asian Options, the panel menu sets the selected characters' East Asian glyph
//! form ([`menu_rows`]).
//! After the framework's categories, the Show menu lists the OpenType categories the browsed font
//! has ([`vectorcraft_text::FontFace::glyph_categories`]): each shows the glyphs its features give,
//! as Entire Font shows them.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft::font_manager::glyphs::{CATEGORIES, CellInfo, GlyphCell, GlyphCellMenu, GlyphFont, GlyphSource, GlyphsPanel, GlyphsWords};
use craft::keymap::CommandRef;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Env;
use craft::ui::style::StyleCx;
use craft_geom::{Affine, BezPath, PathEl};
use egui::{Color32, ColorImage, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, GlyphForm, NodeId, NodeKind};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;
use vectorcraft_text::{ContextAlternate, ContextAlternates, FeatureChange, FontDb, FontFace, FontMatch};

use crate::VectorcraftApp;

mod colors;
mod insertion;

use insertion::{PLACEHOLDER, Way};

/// The category that lists every character and the glyphs no character maps.
const ENTIRE_FONT: &str = "Entire Font";

/// The category of the Type tool's selected character's alternate glyphs. Public behavior: [Replace
/// characters with alternate glyphs](https://helpx.adobe.com/illustrator/desktop/design-with-text/special-characters-glyphs/replace-characters-with-alternate-glyphs.html)
/// (select Alternates For Current Selection from the Show menu; highlight a character, then
/// double-click the glyph to replace it).
const ALTERNATES: &str = "Alternates for Selection";

/// The category of the glyphs used last; the panel keeps that list itself.
const RECENTLY_USED: &str = "Recently Used";

/// The alternates of the character at a place in a text, kept until the document, the character or
/// the face changes: document uid, revision, text, byte and face id.
pub(crate) type FoundKey = (u64, u64, NodeId, usize, u32);

/// [`alternates_found`]'s cache slot in [`crate::caches::CanvasCache`].
pub(crate) type Found = Option<(FoundKey, Option<Arc<ContextAlternates>>)>;

/// What the faces that draw the selected text were read for: document uid and revision, the font
/// database's generation, the Type tool's range and the selected stories.
pub(crate) type FacesKey = (u64, u64, u64, Option<(NodeId, usize, usize)>, Vec<NodeId>);

/// The Show menu label of `category`: a stylistic set by the font's name for it, else `Set N`, as
/// the OpenType panel names it.
fn category_label(category: &vectorcraft_text::GlyphCategory) -> String {
    use vectorcraft_text::GlyphCategoryKind as K;
    match category.kind {
        K::Ligatures => tl!("Ligatures").to_string(),
        K::Swashes => tl!("Swash").to_string(),
        K::StylisticAlternates => tl!("Stylistic Alternates").to_string(),
        K::StylisticSet(number) => super::opentype::set_label(&vectorcraft_text::StylisticSet { number, name: category.name.clone() }),
        K::SmallCaps => tl!("Small Caps").to_string(),
        K::Ornaments => tl!("Ornaments").to_string(),
        K::Fractions => tl!("Fractions").to_string(),
        K::Figures => tl!("Figures").to_string(),
    }
}

/// The ids and Show menu labels of `face`'s OpenType categories, in the menu's order.
fn categories(face: Option<&FontFace>) -> Vec<(String, String)> {
    face.map(|f| f.glyph_categories().iter().map(|c| (c.kind.id(), category_label(c))).collect()).unwrap_or_default()
}

/// The category the panel shows: the chosen one, or Entire Font when it is not a framework category
/// and the browsed font does not have it.
fn current_category(app: &VectorcraftApp, cats: &[(String, String)]) -> String {
    let chosen = &app.ui.glyphs_panel.category;
    if CATEGORIES.contains(&chosen.as_str()) || cats.iter().any(|c| &c.0 == chosen) { chosen.clone() } else { ENTIRE_FONT.to_string() }
}

/// Whether two pairs of a family and a style name the same font, in any case.
fn same_font(a: (&str, &str), b: (&str, &str)) -> bool {
    a.0.eq_ignore_ascii_case(b.0) && a.1.eq_ignore_ascii_case(b.1)
}

/// The style of `family` that a glyph shown in `family` and `style` goes in. It is `style` when `typed`,
/// the style an inserted character takes ([`super::character::typed_style`]), is set in that font, by
/// these names or by other names of it ([`vectorcraft_text::edit::names_font_of`]), or when the family
/// has the style. A style the family lacks is else the family's closest one.
fn fitted_style<'a>(typed: Option<&CharStyle>, family: &str, style: &'a str) -> Cow<'a, str> {
    if typed.is_some_and(|typed| vectorcraft_text::edit::names_font_of(typed, family, style)) {
        return Cow::Borrowed(style);
    }
    match FontDb::global().resolve(family, style) {
        Some((face, FontMatch::Style)) => Cow::Owned(face.style.clone()),
        _ => Cow::Borrowed(style),
    }
}

/// The face that draws a glyph inserted in `family` and `style` ([`fitted_style`]). The same family and
/// style can have a different face id at the font version or variable axes of the text. That instance
/// is used when `typed` is set in the font.
fn face_of(typed: Option<&CharStyle>, family: &str, style: &str) -> Option<Arc<FontFace>> {
    let db = FontDb::global();
    let style = &*fitted_style(typed, family, style);
    typed
        .filter(|typed| vectorcraft_text::edit::names_font_of(typed, family, style))
        .and_then(|typed| db.style_face(typed))
        .or_else(|| db.face(family, style))
}

/// The face the panel browses: the font picked in the panel, else the current text's font, else
/// the fallback family, with that family and style.
fn browsed_face(app: &VectorcraftApp) -> (String, String, Option<Arc<FontFace>>) {
    browsed_face_for(app, super::character::typed_style(app).as_ref())
}

/// [`browsed_face`] with `typed`, the style an inserted character takes ([`super::character::typed_style`]).
fn browsed_face_for(app: &VectorcraftApp, typed: Option<&CharStyle>) -> (String, String, Option<Arc<FontFace>>) {
    // The panel browses the current text's font unless another font was picked here.
    let (family, style) = app
        .ui
        .glyphs_font
        .clone()
        .or_else(|| super::character::text_style(app).map(|(s, _)| (s.font_family, s.font_style)))
        .unwrap_or_else(|| (vectorcraft_text::FALLBACK_FAMILY.to_string(), "Regular".to_string()));
    let face = face_of(typed, &family, &style);
    (family, style, face)
}

/// The family, style and face of a cell shown in `font`, or in the font the panel browses when it
/// is `None`.
fn cell_font(app: &VectorcraftApp, font: Option<&GlyphFont>) -> (String, String, Option<Arc<FontFace>>) {
    match font {
        Some(font) => {
            let face = face_of(super::character::typed_style(app).as_ref(), &font.family, &font.style);
            (font.family.clone(), font.style.clone(), face)
        }
        None => browsed_face(app),
    }
}

/// The id of the face [`browsed_face`] finds, whose glyph categories the panel menu lists.
pub(crate) fn browsed_face_id(app: &VectorcraftApp) -> Option<u32> {
    browsed_face(app).2.map(|f| f.id())
}

/// Antialiased coverage mask (nonzero winding) of `path` in a `w`×`h` pixel grid.
pub(crate) fn rasterize(path: &BezPath, w: usize, h: usize) -> Vec<u8> {
    let mut edges: Vec<(f64, f64, f64, f64)> = vec![];
    let (mut start, mut last) = (None, (0.0, 0.0));
    craft_geom::kurbo::flatten(path, 0.1, |el| match el {
        PathEl::MoveTo(p) => {
            if let Some(s) = start.replace((p.x, p.y)) {
                edges.push((last.0, last.1, s.0, s.1));
            }
            last = (p.x, p.y);
        }
        PathEl::LineTo(p) => {
            edges.push((last.0, last.1, p.x, p.y));
            last = (p.x, p.y);
        }
        PathEl::ClosePath => {
            if let Some(s) = start.take() {
                edges.push((last.0, last.1, s.0, s.1));
                last = s;
            }
        }
        _ => {}
    });
    if let Some(s) = start {
        edges.push((last.0, last.1, s.0, s.1));
    }
    const SUB: usize = 4;
    let mut acc = vec![0f32; w * h];
    let mut xs: Vec<(f64, i32)> = vec![];
    for row in 0..h {
        for sy in 0..SUB {
            let y = row as f64 + (sy as f64 + 0.5) / SUB as f64;
            xs.clear();
            for &(x0, y0, x1, y1) in &edges {
                if (y0 <= y) != (y1 <= y) {
                    xs.push((x0 + (y - y0) / (y1 - y0) * (x1 - x0), if y1 > y0 { 1 } else { -1 }));
                }
            }
            xs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut wind = 0;
            for k in 0..xs.len() {
                wind += xs[k].1;
                if wind == 0 || k + 1 >= xs.len() {
                    continue;
                }
                let (a, b) = (xs[k].0.max(0.0), xs[k + 1].0.min(w as f64));
                if b <= a {
                    continue;
                }
                for px in (a.floor() as usize)..(b.ceil() as usize).min(w) {
                    let cov = (b.min(px as f64 + 1.0) - a.max(px as f64)).max(0.0);
                    acc[row * w + px] += (cov / SUB as f64) as f32;
                }
            }
        }
    }
    acc.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
}

/// Font units (y down, baseline at 0) → the pixels of a cell of `px` pixels a side, with glyph `gid`
/// of `face` centered on its advance.
fn cell_placement(face: &FontFace, gid: u32, px: u32) -> Affine {
    let (asc, desc) = face.vertical_metrics();
    let em = (asc + desc).max(1.0);
    let s = px as f64 * 0.8 / em;
    let ox = (px as f64 - face.advance(gid) * s) * 0.5;
    let oy = px as f64 * 0.1 + asc * s;
    Affine::translate((ox, oy)) * Affine::scale(s)
}

/// The outline of glyph `gid` of `face` in a square of `px` pixels: `ink`, with its coverage in the
/// alpha channel.
fn outline_image(face: &FontFace, gid: u32, px: u32, ink: Color32) -> ColorImage {
    let px = px.clamp(1, 1024);
    let mut path = (*FontDb::global().outline(face, gid)).clone();
    path.apply_affine(cell_placement(face, gid, px));
    let mask = rasterize(&path, px as usize, px as usize);
    ColorImage::new([px as usize, px as usize], mask.iter().map(|&a| ink.gamma_multiply_u8(a)).collect())
}

/// The glyph `face` draws for character `c`.
fn gid_of(face: &FontFace, c: char) -> Option<u32> {
    let all = face.mapped_chars();
    let at = all.binary_search_by_key(&c, |x| x.0).ok()?;
    all.get(at).map(|x| x.1)
}

/// The glyph of `cell` in `face`.
fn gid_of_cell(face: &FontFace, cell: GlyphCell) -> Option<u32> {
    match cell {
        GlyphCell::Char(c) => gid_of(face, c),
        GlyphCell::Glyph(g) => Some(g),
        _ => None,
    }
}

/// Whether a character is listed as a cell: control and white space characters are not.
fn listable(c: char) -> bool {
    !c.is_control() && !c.is_whitespace()
}

/// Whether `c` is in the Unicode-block category `category` (one of [`CATEGORIES`]); false for the
/// others.
fn in_block(c: char, category: &str) -> bool {
    let code = c as u32;
    match category {
        "Punctuation" => c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c) || "¡¿«»·".contains(c) || (0x2010..=0x2027).contains(&code),
        "Numbers" => c.is_numeric(),
        "Currency" => "$¢£¤¥".contains(c) || (0x20A0..=0x20CF).contains(&code),
        "Symbols" => "©®°§¶†‡•".contains(c) || (0x2100..=0x2BFF).contains(&code) && !(0x2190..=0x22FF).contains(&code),
        "Math Symbols" => "+−×÷±<=>¬".contains(c) || (0x2200..=0x22FF).contains(&code),
        "Arrows" => (0x2190..=0x21FF).contains(&code),
        "Latin" => c.is_alphabetic() && code < 0x250,
        "Greek" => (0x370..=0x3FF).contains(&code),
        "Cyrillic" => (0x400..=0x52F).contains(&code),
        "Letterlike Symbols" => (0x2100..=0x214F).contains(&code),
        "Superscripts and Subscripts" => "¹²³".contains(c) || (0x2070..=0x209F).contains(&code),
        "Ornaments" => (0x2766..=0x2767).contains(&code) || code == 0x2042,
        _ => false,
    }
}

/// The character the grid marks: the first one of the Type tool's selected range, else the
/// one before its caret. Walks the runs, not the characters, so it stays cheap on every frame.
fn selected_char(app: &VectorcraftApp) -> Option<char> {
    selected_target(app).map(|t| t.ch)
}

/// The character [`selected_char`] picks, where it is and the style of its run.
struct Target<'a> {
    id: NodeId,
    /// The character's first byte in the text.
    byte: usize,
    ch: char,
    style: &'a CharStyle,
}

fn selected_target(app: &VectorcraftApp) -> Option<Target<'_>> {
    let (id, a, b) = super::character::text_editing(app)?;
    let NodeKind::Text(t) = &app.session.active()?.doc.node(id)?.kind else { return None };
    let (at, range) = (a.min(b), a != b);
    let mut start = 0;
    for run in &t.runs {
        let end = start + run.text.len();
        let byte = if range && (start..end).contains(&at) {
            at
        } else if !range && at > start && at <= end {
            at - run.text.get(..at - start)?.chars().next_back()?.len_utf8()
        } else {
            start = end;
            continue;
        };
        let ch = run.text.get(byte - start..)?.chars().next()?;
        return Some(Target { id, byte, ch, style: &run.style });
    }
    None
}

/// The cell the grid marks: the selected character, or in Alternates for Selection the glyph the
/// character is drawn with.
fn marked_cell(app: &mut VectorcraftApp) -> Option<GlyphCell> {
    if app.ui.glyphs_panel.category == ALTERNATES {
        return alternates_listing(app).ok().map(|l| GlyphCell::Glyph(l.drawn));
    }
    selected_char(app).map(GlyphCell::Char)
}

/// Whether the app has a place to insert a glyph: the Type tool's caret or a selected text.
fn can_insert(app: &VectorcraftApp) -> bool {
    app.session.tool_wants_text() || super::character::text_style(app).is_some()
}

/// The family and style a cell shown in `font` is inserted in: the family of [`cell_font`] and the
/// [`fitted_style`] of its style, whose glyphs the panel shows.
fn inserted_font(app: &VectorcraftApp, font: Option<&GlyphFont>) -> (String, String) {
    let (family, style, _) = cell_font(app, font);
    let style = fitted_style(super::character::typed_style(app).as_ref(), &family, &style).into_owned();
    (family, style)
}

/// Insert `ch` in `font`, the font its cell is shown in ([`inserted_font`]). The character takes its
/// other formatting from the surrounding text. The return value contains any font warnings on
/// success.
fn insert(app: &mut VectorcraftApp, ch: char, font: Option<&GlyphFont>) -> Option<Value> {
    if !can_insert(app) {
        app.status("Select text or click into text with the Type tool to insert glyphs");
        return None;
    }
    let (family, style) = inserted_font(app, font);
    let text = ch.to_string();
    if app.session.tool_wants_text() {
        let view = app.view_info();
        app.session.set_tool_option("insertFont", &json!({"family": family, "style": style}));
        let warnings = vectorcraft_engine::Session::text_font_warnings(&[vectorcraft_doc::TextRun::new(
            &text,
            CharStyle { font_family: family, font_style: style, ..Default::default() },
        )]);
        let result = app.session.tool_text(&text, view);
        app.session.set_tool_option("insertFont", &Value::Null);
        if let Err(e) = &result {
            app.status(e.to_string());
        }
        app.sync_views();
        result.ok().map(|_| {
            if warnings.is_empty() {
                return Value::Null;
            }
            app.show_warnings(&warnings);
            json!({"warning": warnings.join("; "), "warningDetails": warnings})
        })
    } else {
        app.run("type.insert", json!({"text": text, "font": family, "style": style})).ok()
    }
}

/// The revision of a source whose cells depend on `parts`. A revision that is only a face's id is a
/// u32, and this one is kept in a separate range.
fn revision_of(parts: impl Hash) -> u64 {
    let mut revision = DefaultHasher::new();
    parts.hash(&mut revision);
    revision.finish() | (1 << 63)
}

/// Where the Glyphs panel gets its cells: the faces of the app's text engine. It holds the face the
/// panel shows, the faces of the recent glyphs, what a glyph can do to the selected character and the
/// alternates of that character, all read when it is made, so it borrows nothing from the app. Every
/// method answers for the font it is given ([`Self::face_in`], [`Self::cell_face`]).
pub(crate) struct VcGlyphs {
    family: String,
    style: String,
    face: Option<Arc<FontFace>>,
    /// The fonts of the recent glyphs, each once, with the faces they are inserted in. The font the
    /// panel shows is among them only in Alternates for Selection, where [`Self::face`] is the
    /// listing's.
    recent: Vec<(GlyphFont, Arc<FontFace>)>,
    revision: u64,
    /// What a glyph no character maps can do to the selected character; none for a face without one
    /// and in Alternates for Selection.
    fit: Option<Fit>,
    /// The alternates of the selected character, in Alternates for Selection.
    listing: Option<Listing>,
    /// Shown in place of the grid when there is nothing to list.
    empty: Option<String>,
    /// The text color, for glyphs with colors of their own that also paint with it.
    ink: Color32,
}

impl VcGlyphs {
    /// The source of the panel: the browsed face, or the face of the selected character's alternates
    /// in Alternates for Selection, with the fonts of the recent glyphs.
    pub(crate) fn of(app: &mut VectorcraftApp) -> Self {
        let typed = super::character::typed_style(app);
        let (family, style, face) = browsed_face_for(app, typed.as_ref());
        let mut source = Self::showing(family, style, face);
        if app.ui.glyphs_panel.category == ALTERNATES {
            match alternates_listing(app) {
                Ok(listing) => {
                    source = Self::bare(listing.face.clone());
                    source.revision = listing.revision();
                    source.listing = Some(listing);
                }
                Err(note) => source.empty = Some(note),
            }
        } else if source.face.is_some() {
            source.fit = Some(Fit::of(app));
        } else {
            source.empty = Some(tl!("No fonts are available.").to_string());
        }
        source.with_recent_fonts(app, typed.as_ref())
    }

    /// The source of `face` alone, which the panel names `family` and `style`.
    fn showing(family: String, style: String, face: Option<Arc<FontFace>>) -> Self {
        let revision = face.as_ref().map_or(0, |face| u64::from(face.id()));
        VcGlyphs { family, style, face, recent: vec![], revision, fit: None, listing: None, empty: None, ink: Color32::BLACK }
    }

    /// The source of `face` alone: it draws glyphs and describes nothing about the selection.
    fn bare(face: Arc<FontFace>) -> Self {
        Self::showing(face.family.clone(), face.style.clone(), Some(face))
    }

    /// The source with the fonts of the panel's recent glyphs; one saved without a font is shown in the
    /// panel's. `typed` is the style an inserted character takes ([`super::character::typed_style`]). The
    /// source's revision changes when one of the fonts gets another face.
    fn with_recent_fonts(mut self, app: &VectorcraftApp, typed: Option<&CharStyle>) -> Self {
        let shown = GlyphFont::new(self.family.as_str(), self.style.as_str());
        let mut seen: HashSet<&GlyphFont> = HashSet::new();
        for recent in &app.ui.glyphs_panel.recent {
            let font = recent.font.as_ref().unwrap_or(&shown);
            // The panel's font has its face already, but the face of a listing can be another one
            // than a recent glyph of its family and style is inserted in.
            let held = self.listing.is_none() && same_font((&font.family, &font.style), self.font());
            if !held
                && seen.insert(font)
                && let Some(face) = face_of(typed, &font.family, &font.style)
            {
                self.recent.push((font.clone(), face));
            }
        }
        if !self.recent.is_empty() {
            // In order and each once, so that another order of the recent glyphs leaves the revision as it is.
            let faces: BTreeSet<_> = self.recent.iter().map(|(font, face)| (&font.family, &font.style, face.id())).collect();
            self.revision = revision_of((self.revision, faces));
        }
        self
    }

    /// The face that the panel lists for `family` and `style`. The font the panel shows and the
    /// fonts of the recent glyphs have the faces the source holds, which can be instances of variable
    /// axes that no name reaches.
    fn face_in(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let shown = self.face.as_ref().filter(|_| same_font(self.font(), (family, style)));
        shown.cloned().or_else(|| self.recent_face(family, style))
    }

    /// The face that draws `cell`, shown in `family` and `style`. Alternates for Selection lists its
    /// glyphs by id, so a character there is a recent glyph, drawn in the face it is inserted in and
    /// not in the listing's, which can have the same family and style.
    fn cell_face(&self, family: &str, style: &str, cell: GlyphCell) -> Option<Arc<FontFace>> {
        match cell {
            GlyphCell::Char(_) if self.listing.is_some() => self.recent_face(family, style),
            _ => self.face_in(family, style),
        }
    }

    /// The face that draws the recent glyphs of `family` and `style`.
    fn recent_face(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let held = self.recent.iter().find(|(font, _)| same_font((&font.family, &font.style), (family, style)));
        held.map(|(_, face)| face.clone()).or_else(|| FontDb::global().face(family, style))
    }

    /// The source with the text color of `ui`, which color glyphs can paint with.
    pub(crate) fn in_text_color_of(self, ui: &Ui) -> Self {
        let env = Env::of(ui);
        let ink = StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.text.normal).egui();
        self.in_ink(ink)
    }

    /// The source with `ink` as the text color. Its pictures of a font with color glyphs hold `ink` and
    /// colors shown through the color settings, so its revision changes with both when one of its fonts
    /// has color glyphs. The panel tints the glyphs of other fonts itself.
    fn in_ink(mut self, ink: Color32) -> Self {
        self.ink = ink;
        if self.face.iter().chain(self.recent.iter().map(|(_, face)| face)).any(|face| face.has_colour_glyphs()) {
            self.revision = revision_of((self.revision, ink.to_array(), super::picture_key()));
        }
        self
    }

    /// The family and style the panel shows.
    fn font(&self) -> (&str, &str) {
        (&self.family, &self.style)
    }
}

impl GlyphSource for VcGlyphs {
    fn cells(&self, family: &str, style: &str, category: &str) -> Vec<GlyphCell> {
        if category == ALTERNATES {
            return self.listing.iter().flat_map(|l| l.variants.iter().map(|v| GlyphCell::Glyph(v.gid))).collect();
        }
        if category == RECENTLY_USED {
            return vec![];
        }
        let Some(face) = self.face_in(family, style) else { return vec![] };
        let all = face.mapped_chars();
        if let Some(found) = face.glyph_categories().iter().find(|c| c.kind.id() == category) {
            let wanted: HashSet<u32> = found.glyphs.iter().copied().collect();
            // A glyph several characters map is listed once, by the first of them; a glyph only a
            // space or control character maps is listed by glyph id, as no character it can insert.
            let mut mapped: HashSet<u32> = HashSet::new();
            let mut cells: Vec<GlyphCell> = all
                .iter()
                .copied()
                .filter(|(c, g)| listable(*c) && wanted.contains(g) && mapped.insert(*g))
                .map(|(c, _)| GlyphCell::Char(c))
                .collect();
            cells.extend(found.glyphs.iter().copied().filter(|g| !mapped.contains(g)).map(GlyphCell::Glyph));
            return cells;
        }
        if CATEGORIES.contains(&category) && category != ENTIRE_FONT {
            return all.iter().map(|x| x.0).filter(|c| listable(*c) && in_block(*c, category)).map(GlyphCell::Char).collect();
        }
        // Entire Font lists the glyphs no character maps (positional forms, alternates,
        // ligatures) by glyph id, after the characters.
        let mut cells: Vec<GlyphCell> = all.iter().map(|x| x.0).filter(|c| listable(*c)).map(GlyphCell::Char).collect();
        cells.extend(face.unencoded_glyphs().iter().copied().map(GlyphCell::Glyph));
        cells
    }

    fn glyph(&self, family: &str, style: &str, cell: GlyphCell, px: u32) -> Option<ColorImage> {
        let face = self.cell_face(family, style, cell)?;
        let gid = gid_of_cell(&face, cell)?;
        if face.is_colour_glyph(gid) {
            return Some(colors::image(&face, gid, px, self.ink));
        }
        // White: the panel tints it with the text color.
        Some(outline_image(&face, gid, px, Color32::WHITE))
    }

    fn own_colors(&self, family: &str, style: &str, cell: GlyphCell) -> bool {
        self.cell_face(family, style, cell)
            .is_some_and(|face| face.has_colour_glyphs() && gid_of_cell(&face, cell).is_some_and(|gid| face.is_colour_glyph(gid)))
    }

    fn revision(&self) -> u64 {
        // The grid uses this for both cached cells and open glyph-ID menus. Changes
        // elsewhere in the font catalog leave the displayed face and its glyph IDs valid.
        self.revision
    }

    fn categories(&self, family: &str, style: &str) -> Vec<(String, String)> {
        categories(self.face_in(family, style).as_deref())
    }

    fn describe(&self, family: &str, style: &str, cell: GlyphCell) -> CellInfo {
        let mut info = CellInfo::default();
        let Some(face) = self.cell_face(family, style, cell) else { return info };
        let Some(gid) = gid_of_cell(&face, cell) else { return info };
        info.gid = Some(gid);
        info.has_alternates = face.has_alternates(gid);
        match cell {
            GlyphCell::Char(c) => info.note = Some(encoded_tip(&face, c, gid)),
            GlyphCell::Glyph(g) => {
                info.name = Some(glyph_label(&face, g));
                info.note = match (&self.listing, &self.fit) {
                    (Some(listing), _) if listing.face.id() == face.id() => {
                        listing.variants.iter().find(|v| v.gid == g).map(|v| v.tip(tl!("Double-click to replace")))
                    }
                    (_, Some(fit)) => {
                        let (does, applies) = fit.tip(&face, g);
                        info.dimmed = !applies;
                        Some(format!("{}\n{does}", unencoded_tip(&face, g)))
                    }
                    (_, None) => Some(unencoded_tip(&face, g)),
                };
            }
            _ => {}
        }
        info
    }

    fn alternates(&self, family: &str, style: &str, cell: GlyphCell) -> Vec<GlyphCell> {
        let Some(face) = self.cell_face(family, style, cell) else { return vec![] };
        let Some(gid) = gid_of_cell(&face, cell) else { return vec![] };
        let mut list = vec![gid];
        match cell {
            GlyphCell::Char(c) => list.extend(face.alternates(c).into_iter().map(|a| a.gid)),
            GlyphCell::Glyph(g) => list.extend(face.substitutions(g).into_iter().flat_map(|s| s.glyphs)),
            _ => {}
        }
        let mut seen = HashSet::new();
        list.retain(|g| seen.insert(*g));
        list.into_iter().map(GlyphCell::Glyph).collect()
    }
}

/// The families the font list offers: the font menus' families (`menu`, from
/// [`FontDb::menu_family_list`]) without the composite fonts (`composites`), which have no glyphs
/// of their own, and with `current`, the family the panel shows, at the end when the menus leave
/// it out (a hidden system family that a document uses).
fn glyph_families<'a>(menu: &'a [String], composites: &[String], current: &str) -> Cow<'a, [String]> {
    if composites.is_empty() && (current.is_empty() || menu.iter().any(|f| f.eq_ignore_ascii_case(current))) {
        return Cow::Borrowed(menu);
    }
    let composite_names: HashSet<&str> = composites.iter().map(String::as_str).collect();
    let mut families: Vec<String> = menu.iter().filter(|f| !composite_names.contains(f.as_str())).cloned().collect();
    if !current.is_empty() && !families.iter().any(|f| f.eq_ignore_ascii_case(current)) {
        families.push(current.to_string());
    }
    Cow::Owned(families)
}

/// Browse and insert glyphs from the chosen font, with font controls below the glyph grid.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let db = FontDb::global();
    let marked = marked_cell(app);
    // The grid scrolls to the marked cell only in the pass it moves to another cell, so it still
    // scrolls freely meanwhile. A measuring run scrolls nothing and leaves the move to the run that shows the grid.
    let reveal = (marked != app.ui.glyphs_marked).then_some(marked).flatten();
    if !super::measuring(ui) {
        app.ui.glyphs_marked = marked;
    }
    let source = VcGlyphs::of(app).in_text_color_of(ui);
    let (mut family, mut style) = {
        let (family, style) = source.font();
        (family.to_string(), style.to_string())
    };
    let menu = db.menu_family_list();
    let families = glyph_families(&menu, &db.composite_font_names(), &family);
    let styles = db.styles(&family);
    let can_insert = can_insert(app);
    let mut panel =
        GlyphsPanel::new(tl!("Glyphs"), &source, Bind::bound(&mut family), Bind::bound(&mut style), Bind::bound(&mut app.ui.glyphs_panel))
            .families(&families)
            .styles(&styles)
            .can_insert(can_insert);
    if let Some(cell) = marked {
        panel = panel.marked(cell);
    }
    if let Some(cell) = reveal {
        panel = panel.reveal(cell);
    }
    if let Some(note) = &source.empty {
        panel = panel.empty(note.clone());
    }
    let out = panel.show(ui);
    if out.font_changed {
        app.ui.glyphs_font = Some((family, style));
    }
    if let Some(menu) = out.menu.as_ref().filter(|menu| !out.font_changed && cell_menu(ui, &source, can_insert, menu)) {
        activate(app, menu.cell, Some(&menu.font));
    } else if let Some(cell) = out.activated {
        activate(app, cell, out.font.as_ref());
    }
    if let Some(pick) = out.alternate {
        pick_alternate(app, pick.cell, pick.glyph, out.font.as_ref());
    }
}

/// Offer the action for the clicked cell using the cell's face and the text context for this pass.
fn cell_menu(ui: &mut Ui, source: &VcGlyphs, can_insert: bool, menu: &GlyphCellMenu) -> bool {
    let Some(face) = source.cell_face(&menu.font.family, &menu.font.style, menu.cell) else { return false };
    let (label, enabled) = match menu.cell {
        GlyphCell::Char(_) => (tl!("Insert Glyph"), true),
        GlyphCell::Glyph(gid) => {
            let action = source.fit.as_ref().and_then(|fit| fit.action(&face, gid));
            let applies = match &source.listing {
                Some(listing) => listing.variants.iter().any(|variant| variant.gid == gid),
                None => action.is_some(),
            };
            (if matches!(action, Some(Action::Insert(_))) { tl!("Insert Glyph") } else { tl!("Apply Alternate") }, applies)
        }
        _ => return false,
    };
    Menu::context(label, &menu.opener).show(ui, |ui, _| MenuItem::new(label).enabled(can_insert && enabled).show(ui).ran).inner.unwrap_or(false)
}

/// A double-click or Enter on `cell`, shown in `font` ([`cell_font`]): insert the character (its
/// letter for an Arabic presentation form), put the glyph on the selected character, or insert it.
/// Alternates for Selection lists its glyphs by id; a character there is a recent glyph, which is
/// inserted as in the other categories.
pub(crate) fn activate(app: &mut VectorcraftApp, cell: GlyphCell, font: Option<&GlyphFont>) {
    if app.ui.glyphs_panel.category == ALTERNATES
        && let GlyphCell::Glyph(gid) = cell
    {
        match alternates_listing(app) {
            Ok(listing) => listing.apply(app, gid),
            Err(note) => app.status(note),
        }
        return;
    }
    let (_, _, Some(face)) = cell_font(app, font) else { return };
    match cell {
        GlyphCell::Char(c) => insert_character(app, &face, c, font),
        GlyphCell::Glyph(gid) => put_on_selection(app, &face, gid, font),
        _ => {}
    }
}

/// A pick in the alternates pop-up of a cell shown in `font` ([`cell_font`]). The cells that
/// Alternates for Selection lists have the face of the listing ([`shown_listing`]).
pub(crate) fn pick_alternate(app: &mut VectorcraftApp, cell: GlyphCell, glyph: GlyphCell, font: Option<&GlyphFont>) {
    if let (GlyphCell::Glyph(_), GlyphCell::Glyph(picked)) = (cell, glyph)
        && let Some(listing) = shown_listing(app, font)
    {
        return put_on_selection(app, &listing.face, picked, Some(&listing.font));
    }
    let (_, _, Some(face)) = cell_font(app, font) else { return };
    let (Some(gid), Some(picked)) = (gid_of_cell(&face, cell), gid_of_cell(&face, glyph)) else { return };
    match cell {
        GlyphCell::Char(c) => insert_alternate(app, &face, c, gid, picked, font),
        // A glyph no character maps goes on the selected character or into the text as a
        // double-click on its cell in Entire Font puts it.
        _ => put_on_selection(app, &face, picked, font),
    }
}

/// Put glyph `gid` of `face` on the selected character or insert it in `font` ([`Fit::action`]), or
/// say why neither can be done.
fn put_on_selection(app: &mut VectorcraftApp, face: &FontFace, gid: u32, font: Option<&GlyphFont>) {
    let fit = Fit::of(app);
    let drawn = fit.target.as_ref().and_then(|t| t.found.as_ref()).is_some_and(|f| f.current == gid);
    let has_choice = fit.target.as_ref().is_some_and(|t| t.has_choice);
    match fit.action(face, gid) {
        Some(Action::Put(pick)) if pick.stays(drawn, has_choice) => {}
        Some(Action::Put(pick)) => fit.apply(app, pick),
        Some(Action::Insert(Way::Choice(_))) if fit.selected_placeholder_has(app, face, gid) => {}
        Some(Action::Insert(way)) => insertion::insert_glyph(app, face, gid, way, font),
        None => app.status(fit.why(face, gid)),
    }
}

/// One cell of Show › Alternates for Selection: a glyph, the feature that lists it, and the
/// feature tag that draws it on the selected character in its word (`salt=2`), when one does.
struct Variant {
    gid: u32,
    feature: [u8; 4],
    apply: Option<String>,
    /// How `apply` is set for a ligature or contextual form.
    change: Option<FeatureChange>,
    /// The glyph the shaper makes for the character with none of its own alternate features.
    default: bool,
}

impl Variant {
    /// What a double-click on the variant does to the selected character.
    fn pick(&self) -> Pick {
        if self.default { Pick::reset(self.change.as_ref()) } else { Pick::of(self.gid, self.apply.as_deref(), self.change.as_ref()) }
    }

    /// The tooltip: its id, the feature that draws it, and what `action` does.
    fn tip(&self, action: &str) -> String {
        let glyph = crate::i18n::fmt(tl!("glyph {id}"), &[("id", &self.gid.to_string())]);
        let glyph = match (&self.apply, self.default) {
            (_, true) => glyph,
            (Some(tag), _) => format!("{glyph}  ({tag})"),
            (None, _) => format!("{glyph}  ({})", String::from_utf8_lossy(&self.feature)),
        };
        let mut tip = format!("{glyph}\n{action}");
        if !self.default && self.apply.is_none() {
            tip.push('\n');
            tip.push_str(&no_feature_note());
        }
        tip
    }
}

/// Why a glyph no feature draws may not join its neighbors.
fn no_feature_note() -> String {
    tl!("No OpenType feature draws this glyph here, so it replaces the character's glyph and may not join its neighbors.").to_string()
}

/// The variants of a character in its word: the glyph the shaper makes with none of its own
/// alternate features first, then the font's alternates in its order and the glyphs ligature and
/// contextual substitutions draw there, without the glyph `omit`.
fn variant_list(found: &ContextAlternates, omit: Option<u32>) -> Vec<Variant> {
    let default = Variant { gid: found.default, feature: [0; 4], apply: None, change: found.reset.clone(), default: true };
    let default = (Some(found.default) != omit).then_some(default);
    let others = found.alternates.iter().filter(|a| a.gid != found.default && Some(a.gid) != omit).map(|a| Variant {
        gid: a.gid,
        feature: a.feature,
        apply: a.apply.clone(),
        change: a.change.clone(),
        default: false,
    });
    default.into_iter().chain(others).collect()
}

/// What a double-click on a variant does to the selected character.
enum Pick {
    /// Back to the default glyph: its alternate features off, a glyph choice taken away.
    Default,
    /// A feature that draws the variant: the text stays real Unicode and its word stays joined.
    Feature(String),
    /// A feature change that draws a ligature of the character and the ones after it, a contextual
    /// form, or the character's own glyph in place of either.
    Change(FeatureChange),
    /// No feature draws it: it replaces the character's glyph (`text.setGlyphAlternate`), which is
    /// shaped apart from its neighbors.
    Glyph(u32),
}

impl Pick {
    /// The pick for glyph `gid` that feature tag `apply` draws, set as `change` says when it is a
    /// ligature or contextual form.
    fn of(gid: u32, apply: Option<&str>, change: Option<&FeatureChange>) -> Self {
        match (change, apply) {
            (Some(change), _) => Self::Change(change.clone()),
            (None, Some(tag)) => Self::Feature(tag.to_string()),
            (None, None) => Self::Glyph(gid),
        }
    }

    /// The pick for the default glyph: `change` takes the alternate features that hide it off the
    /// characters of the glyph drawn now ([`ContextAlternates::reset`]).
    fn reset(change: Option<&FeatureChange>) -> Self {
        change.cloned().map_or(Self::Default, Self::Change)
    }

    /// The pick for alternate `a` of the selected character.
    fn alternate(a: &ContextAlternate) -> Self {
        Self::of(a.gid, a.apply.as_deref(), a.change.as_ref())
    }

    /// Whether a character `drawn` with the picked glyph already is left as it is: a ligature or
    /// contextual form, and the default glyph of a character without a glyph choice. Its alternate
    /// features, which do not draw another glyph there, stay on.
    fn stays(&self, drawn: bool, has_choice: bool) -> bool {
        drawn
            && match self {
                Self::Change(_) => true,
                Self::Default => !has_choice,
                Self::Feature(_) | Self::Glyph(_) => false,
            }
    }
}

/// The cells of Show › Alternates for Selection: the alternate glyphs of the Type tool's selected
/// character as it stands in its word ([`vectorcraft_text::alternates_in_context`]: a medial letter
/// lists its medial form's alternates), in the face the text is set in, whatever font the panel
/// browses. The glyph the shaper makes for the character with none of its own alternate features
/// comes first, and the glyph the character is drawn with is marked (none for the later characters
/// of a stylistic set's ligature, which is listed on its first).
struct Listing {
    id: NodeId,
    /// The character's bytes in the text, start and end.
    bytes: (usize, usize),
    features: Vec<String>,
    has_choice: bool,
    /// The face that supplied the character's glyph (a fallback face for a character the text's
    /// font lacks).
    face: Arc<FontFace>,
    /// The font that a glyph of `face` is inserted in: the one the text asks for, which keeps the
    /// text's version and axes, or the fallback face's own.
    font: GlyphFont,
    variants: Vec<Variant>,
    /// The glyph the character is drawn with.
    drawn: u32,
}

impl Listing {
    /// The visible alternates can change at another text target in the same face.
    fn revision(&self) -> u64 {
        let variants: Vec<u32> = self.variants.iter().map(|variant| variant.gid).collect();
        revision_of((self.face.id(), self.id, self.bytes, variants))
    }

    /// Draw the character with glyph `gid` of the listing, as one undo step. A glyph that is drawn
    /// already can stay as it is ([`Pick::stays`]).
    fn apply(&self, app: &mut VectorcraftApp, gid: u32) {
        let pick = self.variants.iter().find(|v| v.gid == gid).map(Variant::pick);
        if let Some(pick) = pick.filter(|p| !p.stays(gid == self.drawn, self.has_choice)) {
            replace_glyph(app, self.id, self.bytes, &self.features, self.has_choice, pick);
        }
    }
}

/// The listing for the selected character, or the note that says why there is none.
fn alternates_listing(app: &mut VectorcraftApp) -> Result<Listing, String> {
    let db = FontDb::global();
    let (id, byte, ch, style) = selected_target(app)
        .map(|t| (t.id, t.byte, t.ch, t.style.clone()))
        .ok_or_else(|| tl!("Select a character with the Type tool to see its alternates.").to_string())?;
    let face = db
        .style_face(&style)
        .filter(|_| db.has_family(&style.font_family))
        .ok_or_else(|| tl!("The selected character's font is not available.").to_string())?;
    let has_choice = style.glyph_alternate.is_some();
    let found = alternates_found(app, id, byte, face.id())
        .filter(|f| has_choice || f.reset.is_some() || !f.alternates.is_empty())
        .ok_or_else(|| tl!("No alternates for the selected character.").to_string())?;
    let text_face = face.id();
    let face = db.face_by_id(found.font_id).unwrap_or(face);
    let font = if face.id() == text_face {
        GlyphFont::new(style.font_family, style.font_style)
    } else {
        GlyphFont::new(face.family.as_str(), face.style.as_str())
    };
    Ok(Listing {
        id,
        bytes: (byte, byte + ch.len_utf8()),
        features: style.features,
        has_choice,
        face,
        font,
        variants: variant_list(&found, None),
        drawn: found.current,
    })
}

/// The listing that Alternates for Selection shows, when its cells are shown in `font`: the panel
/// shows them in the family and style of the listing's face. `None` in the other categories, without
/// a listing, and when the selected character is in another font by now.
fn shown_listing(app: &mut VectorcraftApp, font: Option<&GlyphFont>) -> Option<Listing> {
    if app.ui.glyphs_panel.category != ALTERNATES {
        return None;
    }
    let listing = alternates_listing(app).ok()?;
    let named = font.is_none_or(|font| same_font((&font.family, &font.style), (&listing.face.family, &listing.face.style)));
    named.then_some(listing)
}

/// Draw the character at `bytes` of text `id` with `pick`, as one undo step ([`apply_alternate`]);
/// typing in progress stays a step of its own. Whether it worked. When it is the character the Type
/// tool selects ([`selected_target`]), an action that records it draws the one selected when it plays.
fn replace_glyph(app: &mut VectorcraftApp, id: NodeId, bytes: (usize, usize), features: &[String], has_choice: bool, pick: Pick) -> bool {
    super::character::end_typing(app);
    let selected = selected_target(app).is_some_and(|t| (t.id, t.byte) == (id, bytes.0));
    apply_alternate(app, id, bytes, features, has_choice, pick, selected)
}

/// Do what a double-click on a variant says to the character at `bytes` of text `id`, whose style
/// has `features` and, when `has_choice`, a glyph choice: one command, so one undo step. A feature
/// goes through `text.setRangeStyle` on exactly the character (its other alternate features are
/// turned off, a glyph choice is taken away); a ligature or contextual form with its own changes
/// on all its characters ([`FeatureChange`]); a glyph no feature draws through
/// `text.setGlyphAlternate`. The default glyph, or a variant the character already has, changes
/// nothing. Whether the command ran or nothing needed to change; a failed command's error goes to
/// the status. With `selected`, the character is the Type tool's selection ([`TYPE_SELECTION`]).
fn apply_alternate(
    app: &mut VectorcraftApp,
    id: NodeId,
    bytes: (usize, usize),
    features: &[String],
    has_choice: bool,
    pick: Pick,
    selected: bool,
) -> bool {
    let span = match &pick {
        Pick::Change(change) if selected && (change.bytes.start < bytes.0 || change.bytes.end > bytes.1) => Some(change.bytes.clone()),
        _ => None,
    };
    let Some((cmd, mut params)) = alternate_command(id, bytes, features, has_choice, pick) else { return true };
    if selected {
        params[TYPE_SELECTION] = json!(true);
        if cmd == "text.setRangeStyle" {
            // Plays at the picked character, whose glyph choice would hide the feature.
            params["glyphAlternate"] = Value::Null;
        }
        if let Some(span) = span
            && let Some(NodeKind::Text(text)) = app.session.active().and_then(|s| s.doc.node(id)).map(|node| &node.kind)
        {
            let plain = text.plain_text();
            let before = plain.get(span.start.min(bytes.0)..bytes.0).map_or(0, |s| s.chars().count());
            let after = plain.get(bytes.1..span.end.max(bytes.1)).map_or(0, |s| s.chars().count());
            if before != 0 || after != 0 {
                params["glyphSpan"] = json!([before, after]);
            }
        }
    }
    match app.run(cmd, params) {
        Ok(_) => true,
        Err(e) => {
            app.status(e.to_string());
            false
        }
    }
}

/// The command and parameters [`apply_alternate`] runs; `None` when nothing needs to change.
fn alternate_command(
    id: NodeId,
    bytes: (usize, usize),
    features: &[String],
    has_choice: bool,
    pick: Pick,
) -> Option<(&'static str, serde_json::Value)> {
    Some(match pick {
        Pick::Glyph(gid) => ("text.setGlyphAlternate", json!({"id": id.0, "start": bytes.0, "gid": gid})),
        Pick::Change(FeatureChange { bytes, changes }) => {
            ("text.setRangeStyle", json!({"id": id.0, "start": bytes.start, "end": bytes.end, "featureChanges": changes, "glyphAlternate": null}))
        }
        Pick::Default | Pick::Feature(_) => {
            let tag = if let Pick::Feature(tag) = &pick { Some(tag.as_str()) } else { None };
            let changes = vectorcraft_text::alternate_changes(features, tag);
            if changes.is_empty() && !has_choice {
                return None;
            }
            let mut params = json!({"id": id.0, "start": bytes.0, "end": bytes.1});
            if !changes.is_empty() {
                params["featureChanges"] = json!(changes);
            }
            if has_choice {
                params["glyphAlternate"] = serde_json::Value::Null;
            }
            ("text.setRangeStyle", params)
        }
    })
}

/// The most alternate glyphs the canvas shows beside a selected character. Public behavior: at
/// most five alternates show on the canvas, and an icon to their right opens the Glyphs panel when
/// the font has more ("Replace a character with on-canvas alternate glyphs",
/// <https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf#page=479>).
pub(crate) const ON_CANVAS_ALTERNATES: usize = 5;

/// The alternate glyphs the canvas offers beside the Type tool's one selected character
/// ([`on_canvas`]).
pub(crate) struct OnCanvas {
    /// The text the character is in.
    pub id: NodeId,
    /// The character's bytes in the text, start and end.
    pub bytes: (usize, usize),
    /// The face that draws the character's glyph.
    face: Arc<FontFace>,
    /// Up to [`ON_CANVAS_ALTERNATES`] glyphs, none of them the glyph the character is drawn with.
    cells: Vec<Variant>,
    /// Whether the character has alternates that [`Self::cells`] leaves out.
    pub more: bool,
    features: Vec<String>,
    has_choice: bool,
}

impl OnCanvas {
    /// How many glyphs are offered: 1 to [`ON_CANVAS_ALTERNATES`].
    pub fn count(&self) -> usize {
        self.cells.len()
    }

    /// The id of glyph `i`.
    pub fn gid(&self, i: usize) -> Option<u32> {
        self.cells.get(i).map(|c| c.gid)
    }

    /// The face that draws the offered glyphs.
    pub fn face(&self) -> &Arc<FontFace> {
        &self.face
    }

    /// The source that draws the offered glyphs ([`Self::face`]).
    pub fn source(&self) -> VcGlyphs {
        VcGlyphs::bare(self.face.clone())
    }

    /// The tooltip of glyph `i`: its id, the feature that draws it, and what a click does.
    pub fn tip(&self, i: usize) -> String {
        self.cells.get(i).map(|c| c.tip(tl!("Click to replace"))).unwrap_or_default()
    }

    /// Draw the character with glyph `i`, as a double-click on that glyph in Show › Alternates for
    /// Selection does: one command, so one undo step.
    pub fn pick(&self, app: &mut VectorcraftApp, i: usize) {
        if let Some(c) = self.cells.get(i) {
            replace_glyph(app, self.id, self.bytes, &self.features, self.has_choice, c.pick());
        }
    }
}

/// What the canvas offers beside the Type tool's selection: the alternates of the selected
/// character as it stands in its word ([`alternates_found`], found once for each document
/// revision), in the font's order and without the glyph the character is drawn with. A character
/// drawn with an alternate gets its default glyph first. `None` unless the Type tool's selection
/// is exactly one character of one type object whose font is available and gives it another glyph,
/// and while Preferences › Type › Show Character Alternates is on. `None` too for a [`PLACEHOLDER`]
/// with a glyph choice.
pub(crate) fn on_canvas(app: &mut VectorcraftApp) -> Option<OnCanvas> {
    if !app.session.prefs.show_character_alternates {
        return None;
    }
    let (_, a, b) = super::character::text_editing(app)?;
    if a == b || super::character::text_story(app).is_some() {
        return None;
    }
    let (id, byte, ch, style) = selected_target(app).map(|t| (t.id, t.byte, t.ch, t.style.clone()))?;
    let (start, end) = (a.min(b), a.max(b));
    // The default glyph of a placeholder is the font's sign for an unknown character.
    let placeholder = ch == PLACEHOLDER && style.glyph_alternate.is_some();
    if placeholder || byte != start || start + ch.len_utf8() != end {
        return None;
    }
    let db = FontDb::global();
    let face = db.style_face(&style).filter(|_| db.has_family(&style.font_family))?;
    let found = alternates_found(app, id, start, face.id())?;
    let face = db.face_by_id(found.font_id).unwrap_or(face);
    let mut cells = variant_list(&found, Some(found.current));
    if cells.is_empty() {
        return None;
    }
    let more = cells.len() > ON_CANVAS_ALTERNATES;
    cells.truncate(ON_CANVAS_ALTERNATES);
    Some(OnCanvas { id, bytes: (start, end), face, cells, more, features: style.features, has_choice: style.glyph_alternate.is_some() })
}

/// Show the Glyphs panel on Show › Alternates for Selection, for the canvas's control that
/// stands for the alternates it leaves out. A panel that is already shown stays where it is.
pub(crate) fn show_alternates(app: &mut VectorcraftApp) {
    app.ui.glyphs_panel.category = ALTERNATES.to_string();
    if let Err(e) = crate::panel_docking::reveal_panel(app, "glyphs") {
        app.status(e);
    }
}

/// The Type tool's selected character, and what its word offers, for a double-click on a glyph no
/// character maps in Show › Entire Font ([`Fit::pick`]).
struct Fit {
    /// The selected character: its text, where it is and how it is styled. `None` without one.
    target: Option<FitTarget>,
    /// Whether the Type tool edits a text, and whether it has a caret there and no characters
    /// selected.
    typing: bool,
    caret: bool,
}

/// What a double-click on a glyph no character maps does ([`Fit::action`]).
enum Action {
    /// Draw the selected character with the glyph.
    Put(Pick),
    /// Insert characters that are drawn as the glyph.
    Insert(Way),
}

struct FitTarget {
    id: NodeId,
    byte: usize,
    ch: char,
    features: Vec<String>,
    has_choice: bool,
    /// The glyph of its choice, and the id of the face of its text, when that face draws it.
    chosen: Option<(u32, u32)>,
    /// The family the selected text is set in, and whether the app has it.
    family: String,
    available: bool,
    /// The alternates of the character in its word, from the face of its text.
    found: Option<Arc<ContextAlternates>>,
}

impl Fit {
    fn of(app: &mut VectorcraftApp) -> Self {
        let db = FontDb::global();
        let target = selected_target(app).map(|t| (t.id, t.byte, t.ch, t.style.clone())).map(|(id, byte, ch, style)| {
            let text_face = db.style_face(&style).filter(|_| db.has_family(&style.font_family));
            let found = text_face.as_ref().and_then(|f| alternates_found(app, id, byte, f.id()));
            let choice = style.glyph_alternate.as_ref();
            FitTarget {
                id,
                byte,
                ch,
                has_choice: choice.is_some(),
                chosen: text_face.as_ref().zip(choice).filter(|(f, c)| f.draws(c, ch)).map(|(f, c)| (c.gid, f.id())),
                features: style.features,
                family: style.font_family,
                available: text_face.is_some(),
                found,
            }
        });
        let editing = super::character::text_editing(app);
        Fit { target, typing: editing.is_some(), caret: editing.is_some_and(|(_, a, b)| a == b) }
    }

    /// What a double-click on glyph `gid` of `face` does to the selected character: the way to draw
    /// it with that glyph, when it is the character's default glyph or one of its alternates as it
    /// stands in its word, in the face the selected text is set in; or a glyph no feature reaches
    /// that the font's naming does not give to another letter (`A.salt` for `A`, `s.ss1` in a font
    /// with no `ss01`), which is drawn as a glyph choice. `None` when it is not.
    fn pick(&self, face: &FontFace, gid: u32) -> Option<Pick> {
        let t = self.target.as_ref().filter(|t| t.available)?;
        let found = t.found.as_ref().filter(|f| f.font_id == face.id())?;
        if gid == found.default {
            return Some(Pick::reset(found.reset.as_ref()));
        }
        if let Some(a) = found.alternates.iter().find(|a| a.gid == gid) {
            return Some(Pick::alternate(a));
        }
        face.is_unlisted_alternate(t.ch, gid).then_some(Pick::Glyph(gid))
    }

    /// What a double-click on glyph `gid` of `face` does, `None` when it can do nothing. A glyph
    /// that goes on the selected character ([`Self::pick`]) is put there. Another glyph is inserted
    /// ([`Way::of`]): a ligature's characters at the Type tool's caret or over its selection, and a
    /// character with a glyph choice at a caret or over a selected [`PLACEHOLDER`]. At a caret, a
    /// glyph is also inserted when the character before it is drawn with that glyph already, or
    /// when nothing in the font gives the glyph to that character.
    fn action(&self, face: &FontFace, gid: u32) -> Option<Action> {
        let pick = self.pick(face, gid);
        let insert = || {
            let way = self.typing.then(|| Way::of(face, gid)).flatten()?;
            (way == Way::Ligature || self.caret || self.on_placeholder()).then_some(Action::Insert(way))
        };
        match pick {
            Some(pick) if self.belongs(face, gid) => Some(Action::Put(pick)),
            Some(pick) => insert().or(Some(Action::Put(pick))),
            None => insert(),
        }
    }

    /// Whether the selection consists of just one placeholder that draws glyph `gid` of `face`.
    fn selected_placeholder_has(&self, app: &VectorcraftApp, face: &FontFace, gid: u32) -> bool {
        let Some(t) = self.target.as_ref().filter(|t| t.ch == PLACEHOLDER && t.chosen == Some((gid, face.id()))) else { return false };
        super::character::text_editing(app).is_some_and(|(id, a, b)| {
            id == t.id && (a.min(b), a.max(b)) == (t.byte, t.byte + PLACEHOLDER.len_utf8()) && super::character::text_story(app).is_none()
        })
    }

    /// Whether the selected character is a [`PLACEHOLDER`] with a glyph choice.
    fn on_placeholder(&self) -> bool {
        self.target.as_ref().is_some_and(|t| t.has_choice && t.ch == PLACEHOLDER)
    }

    /// Whether a glyph that [`Self::pick`] can put on the selected character belongs there and is
    /// not inserted. Every glyph belongs on a selected character other than a [`PLACEHOLDER`].
    fn belongs(&self, face: &FontFace, gid: u32) -> bool {
        let Some((t, found)) = self.target.as_ref().and_then(|t| Some((t, t.found.as_ref()?))) else { return false };
        let given = gid == found.default || found.alternates.iter().any(|a| a.gid == gid) || face.name_owner(gid) == Some(t.ch);
        if self.caret { given && found.current != gid } else { given || !self.on_placeholder() }
    }

    /// What the tooltip says a double-click on glyph `gid` of `face` does, or why it does nothing,
    /// and whether it does something.
    fn tip(&self, face: &FontFace, gid: u32) -> (String, bool) {
        match self.action(face, gid) {
            Some(Action::Put(Pick::Glyph(_))) => (format!("{}\n{}", tl!("Double-click to replace"), no_feature_note()), true),
            Some(Action::Put(_)) => (tl!("Double-click to replace").to_string(), true),
            Some(Action::Insert(way)) => (way.tip(face, gid), true),
            None => (self.why(face, gid), false),
        }
    }

    /// Why [`Self::action`] finds nothing for glyph `gid` of `face`, in the user's words: what the
    /// glyph belongs to (its letter and place in a word, from the font's own substitutions) and what
    /// the selection is, or that nothing is selected.
    fn why(&self, face: &FontFace, gid: u32) -> String {
        if !self.typing && Way::of(face, gid).is_some() {
            return tl!("Click into text with the Type tool to insert this glyph.").to_string();
        }
        let Some(t) = &self.target else { return tl!("Select one character with the Type tool first.").to_string() };
        if !t.available {
            return tl!("The selected character's font is not available.").to_string();
        }
        let name = glyph_label(face, gid);
        if let Some(found) = t.found.as_ref().filter(|f| f.font_id != face.id()) {
            let other = FontDb::global().face_by_id(found.font_id).map_or_else(|| t.family.clone(), |f| format!("{} {}", f.family, f.style));
            return crate::i18n::fmt(
                tl!("{glyph} is a glyph of {font}, not of the font the selected text is set in ({text_font})."),
                &[("glyph", &name), ("font", &format!("{} {}", face.family, face.style)), ("text_font", &other)],
            );
        }
        let (sel, sel_code) = (t.ch.to_string(), format!("{:04X}", t.ch as u32));
        let not_alternate = || {
            crate::i18n::fmt(
                tl!("{glyph} is not an alternate of {sel} (U+{code}) as it stands in its word."),
                &[("glyph", &name), ("sel", &sel), ("code", &sel_code)],
            )
        };
        let Some(origin) = face.glyph_origin(gid) else { return not_alternate() };
        let place = match origin.position() {
            Some(vectorcraft_text::JoiningPosition::Initial) => Some(tl!("at the start of a word")),
            Some(vectorcraft_text::JoiningPosition::Medial) => Some(tl!("in the middle of a word")),
            Some(vectorcraft_text::JoiningPosition::Final) => Some(tl!("at the end of a word")),
            Some(vectorcraft_text::JoiningPosition::Isolated) => Some(tl!("standing alone")),
            None => None,
        };
        let (Some(place), true) = (place, origin.ch != t.ch) else { return not_alternate() };
        crate::i18n::fmt(
            tl!("{glyph} belongs to {base} (U+{base_code}) {place}; your selection is {sel} (U+{code})."),
            &[
                ("glyph", &name),
                ("base", &origin.ch.to_string()),
                ("base_code", &format!("{:04X}", origin.ch as u32)),
                ("place", place),
                ("sel", &sel),
                ("code", &sel_code),
            ],
        )
    }

    /// Apply `pick` to the selected character, as a double-click on a variant of Show › Alternates
    /// for Selection does.
    fn apply(&self, app: &mut VectorcraftApp, pick: Pick) {
        let Some(t) = &self.target else { return };
        replace_glyph(app, t.id, (t.byte, t.byte + t.ch.len_utf8()), &t.features, t.has_choice, pick);
    }
}

/// `name` of glyph `gid`, or `gid N`.
fn glyph_label(face: &FontFace, gid: u32) -> String {
    face.glyph_name(gid).unwrap_or_else(|| format!("gid {gid}"))
}

/// The letter to insert in place of character `c`, an Arabic presentation form: the letter whose
/// glyph the font substitutes with `init`, `medi`, `fina` or `isol` to get `c`'s glyph. The
/// presentation form itself is a fixed shape that neither joins its neighbors nor is joined by
/// them; the letter takes the form its place in the word asks for, so the word stays joined.
/// `None` when `c` is not such a form in this font.
fn base_letter(face: &FontFace, c: char, gid: u32) -> Option<char> {
    if !matches!(c, '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}') {
        return None;
    }
    let origin = face.glyph_origin(gid)?;
    origin.position()?;
    (origin.ch != c).then_some(origin.ch)
}

/// The tooltip of an encoded glyph (a character): its code point and glyph, and what a
/// double-click inserts.
fn encoded_tip(face: &FontFace, c: char, gid: u32) -> String {
    let head = format!("U+{:04X}  {c}  (glyph {gid})", c as u32);
    match base_letter(face, c, gid) {
        Some(base) => format!(
            "{head}\n{}",
            crate::i18n::fmt(
                tl!("Double-click to insert {base} (U+{code}) instead: a presentation form does not join, the letter does."),
                &[("base", &base.to_string()), ("code", &format!("{:04X}", base as u32))]
            )
        ),
        None => format!("{head}\n{}", tl!("Double-click to insert")),
    }
}

/// Insert a character of the panel in `font`, the font its cell is shown in, which `face` draws. For
/// an Arabic presentation form, insert its base letter and report the substitution when there is no
/// font warning. A character without a glyph in `face` goes in as it does when it is typed: the face
/// that stands in for a font that is not installed can lack a recent character.
fn insert_character(app: &mut VectorcraftApp, face: &FontFace, c: char, font: Option<&GlyphFont>) {
    match gid_of(face, c).and_then(|gid| base_letter(face, c, gid)) {
        Some(base) => {
            if insert(app, base, font).is_some_and(|reply| reply.get("warning").is_none()) {
                app.status(crate::i18n::fmt(
                    tl_later!("Inserted {base} (U+{code}) instead of a presentation form: the font joins it to its neighbors by position."),
                    &[("base", &base.to_string()), ("code", &format!("{:04X}", base as u32))],
                ));
            }
        }
        None => {
            let _ = insert(app, c, font);
        }
    }
}

/// A pick in the pop-up of character `c`'s cell, whose glyph is `gid`. The cell's own glyph
/// inserts the character as a double-click on the cell does ([`insert_character`]). An alternate
/// needs the Type tool's caret or selection where typed text is set in `face`
/// ([`super::character::typed_style`]): when the selection is exactly one `c` in one type object,
/// that character is drawn with the glyph, and the selection follows it to the frame the text flows
/// it to; else `c` goes in at the caret, in place of the selection (with the rest of a threaded story that Select All selected), and is drawn with it, the two as
/// one undo step. The glyph goes on as a double-click in Show › Alternates for Selection puts it
/// ([`draw_selected_with`]). An Arabic presentation form goes in as its base letter, as a
/// double-click on its cell puts it, drawn with the glyph where the font gives it that glyph in its
/// word. Without a caret, with text in another font, or with a glyph the character cannot be drawn
/// with there, the status says why and nothing changes.
fn insert_alternate(app: &mut VectorcraftApp, face: &FontFace, c: char, gid: u32, picked: u32, font: Option<&GlyphFont>) {
    if picked == gid {
        return insert_character(app, face, c, font);
    }
    let db = FontDb::global();
    let Some((editing, a, b)) = super::character::text_editing(app) else {
        app.status("Select text or click into text with the Type tool to insert glyphs");
        return;
    };
    let style = super::character::typed_style(app);
    let text_face = style.as_ref().filter(|s| db.has_family(&s.font_family)).and_then(|s| db.style_face(s));
    if text_face.as_ref().map(|f| f.id()) != Some(face.id()) {
        let text_font = match &text_face {
            Some(f) => format!("{} {}", f.family, f.style),
            None => style.map(|s| s.font_family).unwrap_or_default(),
        };
        app.status(crate::i18n::fmt(
            tl_later!("{glyph} is a glyph of {font}, not of the font the selected text is set in ({text_font})."),
            &[("glyph", &glyph_label(face, picked)), ("font", &format!("{} {}", face.family, face.style)), ("text_font", &text_font)],
        ));
        return;
    }
    let c = base_letter(face, c, gid).unwrap_or(c);
    // Typing in progress stays a step of its own.
    super::character::end_typing(app);
    // After Select All in a threaded story, the other frames' text goes too, as typing removes it,
    // even when the edited frame holds only `c`.
    let story = super::character::text_story(app).unwrap_or_default();
    let one = story.is_empty() && selected_target(app).is_some_and(|t| t.ch == c && (a.min(b), a.max(b)) == (t.byte, t.byte + c.len_utf8()));
    if one {
        let Some(at) = app.session.active().map(|st| story_start(&st.doc, editing, &[]) + a.min(b)) else { return };
        if draw_selected_with(app, face, c, picked, false) {
            // The glyph can change the character's width and flow it on to the next frame: the
            // selection follows it there.
            select_in_story(app, (editing, at), c, (0, c.len_utf8()));
        }
        return;
    }
    // Inside an undo group that is already open, the insertion and the glyph are part of that
    // group's step; else they are one step of their own.
    let open = app.session.active().is_some_and(|st| st.undo_group.is_some());
    if !open {
        app.session.begin_named_undo_group(None);
    }
    put_alternate(app, face, c, picked, editing, (a.min(b), a.max(b)), &story);
    if !open && let Some(st) = app.session.active_mut() {
        st.undo_group = None;
    }
}

/// The insertion of [`insert_alternate`]: `c` takes the place of the Type tool's selection `lo..hi`
/// of text `id` (with the text of the other frames of `story` when the Type tool has the whole
/// threaded story selected), in the style of the selection's first character, and is drawn with
/// glyph `picked`. The edits are tried on a copy of the document first, and a pick the copy refuses
/// changes nothing, the undo history included.
fn put_alternate(app: &mut VectorcraftApp, face: &FontFace, c: char, picked: u32, id: NodeId, (lo, hi): (usize, usize), story: &[NodeId]) {
    let style = if lo < hi {
        match app.run("text.getRange", json!({"id": id.0, "start": lo, "end": hi})) {
            Ok(v) => v.pointer("/runs/0/style").cloned(),
            Err(e) => {
                app.status(e.to_string());
                return;
            }
        }
    } else {
        None
    };
    let clear: Vec<NodeId> = story.iter().copied().filter(|f| *f != id).collect();
    let mut edit = json!({"id": id.0, "start": lo, "end": hi, "clear": clear.iter().map(|f| f.0).collect::<Vec<_>>()});
    match style {
        Some(style) => edit["runs"] = json!([{"text": c.to_string(), "style": style}]),
        None => edit["insert"] = json!(c.to_string()),
    }
    // The character's place in the story: a full frame of threaded text flows it on to the next.
    let Some(at) = app.session.active().map(|st| story_start(&st.doc, id, &clear) + lo) else { return };
    if let Err(e) = try_on_a_copy(app, face, c, picked, (id, at), &edit) {
        app.status(e);
        return;
    }
    if let Err(e) = app.run("text.editRange", edit) {
        app.status(e.to_string());
        return;
    }
    let n = c.len_utf8();
    if select_in_story(app, (id, at), c, (0, n)) && draw_selected_with(app, face, c, picked, true) {
        // The glyph can change the character's width and flow it on again: find it again.
        select_in_story(app, (id, at), c, (n, n));
    }
}

/// The Type tool's selection becomes bytes `start..end` from character `c` at byte `at` of the
/// story of text `id`, in the frame that holds the character; whether it is there. When that
/// frame is not the one the Type tool edits, the tool edits it, and it is selected, as a click in
/// it selects it (`move_editing_selection` in the engine's `panelcmds.rs`).
fn select_in_story(app: &mut VectorcraftApp, (id, at): (NodeId, usize), c: char, (start, end): (usize, usize)) -> bool {
    let Some((frame, byte)) = app.session.active().and_then(|st| story_place(&st.doc, id, at, c)) else { return false };
    if super::character::text_editing(app).is_some_and(|(editing, ..)| editing == frame) {
        app.session.set_tool_option("select", &json!({"start": byte + start, "end": byte + end}));
        return true;
    }
    app.session.set_tool_option("textSelection", &json!({"editing": frame.0, "anchor": byte + start, "caret": byte + end}));
    let selected =
        app.session.active().is_some_and(|st| std::iter::successors(Some(frame), |f| st.doc.parent_of(*f)).any(|f| st.selection.contains(f)));
    if !selected && let Err(e) = app.session.select(|_, sel| sel.set([frame])) {
        app.status(e.to_string());
        return false;
    }
    true
}

/// The bytes of the text of the frames before frame `id` in its story ([`Document::story_of`]),
/// without the frames of `clear`, whose text an edit removes.
///
/// [`Document::story_of`]: vectorcraft_doc::Document::story_of
fn story_start(doc: &vectorcraft_doc::Document, id: NodeId, clear: &[NodeId]) -> usize {
    doc.story_of(id)
        .into_iter()
        .take_while(|f| *f != id)
        .filter(|f| !clear.contains(f))
        .filter_map(|f| match doc.node(f).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => Some(t.plain_text().len()),
            _ => None,
        })
        .sum()
}

/// The frame of the story of text `id` that holds the character at byte `at` of the story's text,
/// and that character's byte in the frame; `None` unless that character is `c`.
fn story_place(doc: &vectorcraft_doc::Document, id: NodeId, at: usize, c: char) -> Option<(NodeId, usize)> {
    let mut start = 0;
    for f in doc.story_of(id) {
        let Some(NodeKind::Text(t)) = doc.node(f).map(|n| &n.kind) else { continue };
        let text = t.plain_text();
        if at < start + text.len() {
            return text.get(at - start..)?.starts_with(c).then_some((f, at - start));
        }
        start += text.len();
    }
    None
}

/// The edits of [`put_alternate`] on a copy of the active document in a session of its own: `edit`
/// (`text.editRange`) puts `c` in at byte `at` of the story of text `id` (in whichever frame the
/// text flows it to), and glyph `picked` of `face` goes on it. The error of the step that fails; an
/// error too when the character is not where the edit put it.
fn try_on_a_copy(
    app: &VectorcraftApp,
    face: &FontFace,
    c: char,
    picked: u32,
    (id, at): (NodeId, usize),
    edit: &serde_json::Value,
) -> Result<(), String> {
    let Some(st) = app.session.active() else { return Ok(()) };
    let mut copy = vectorcraft_engine::Session::new();
    copy.add_document(vectorcraft_doc::Document::clone(&st.doc), None);
    copy.execute("text.editRange", edit).map_err(|e| e.to_string())?;
    let n = c.len_utf8();
    let doc = copy.active().map(|s| &s.doc);
    let step = match doc.and_then(|d| story_place(d, id, at, c).and_then(|(f, byte)| Some((f, byte, d.node(f)?)))) {
        Some((f, byte, node)) => match &node.kind {
            NodeKind::Text(text) => style_at(text, byte).and_then(|style| {
                alternate_command(f, (byte, byte + n), &style.features, style.glyph_alternate.is_some(), pick_for(text, byte, face, picked)?)
            }),
            _ => return Err("Select text or click into text with the Type tool to insert glyphs".into()),
        },
        None => return Err("Select text or click into text with the Type tool to insert glyphs".into()),
    };
    if let Some((cmd, params)) = step {
        copy.execute(cmd, &params).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Draw the Type tool's selected character, `c` (a range's first character, else the one before
/// the caret), with glyph `picked` of `face`: through the OpenType feature that draws that glyph
/// on it in its word when one does, else as a glyph choice ([`apply_alternate`]). Whether it
/// worked; nothing changes when the character already has that glyph. A character that the step
/// before put in (`inserted`) stays named in a recorded action.
fn draw_selected_with(app: &mut VectorcraftApp, face: &FontFace, c: char, picked: u32, inserted: bool) -> bool {
    let Some(t) = selected_target(app).filter(|t| t.ch == c) else { return false };
    let (id, byte, features, has_choice) = (t.id, t.byte, t.style.features.clone(), t.style.glyph_alternate.is_some());
    let pick = match app.session.active().and_then(|s| s.doc.node(id)).map(|node| &node.kind) {
        Some(NodeKind::Text(text)) => pick_for(text, byte, face, picked),
        _ => Some(Pick::Glyph(picked)),
    };
    let bytes = (byte, byte + c.len_utf8());
    pick.is_none_or(|pick| {
        if inserted {
            super::character::end_typing(app);
            return apply_alternate(app, id, bytes, &features, has_choice, pick, false);
        }
        replace_glyph(app, id, bytes, &features, has_choice, pick)
    })
}

/// How glyph `picked` of `face` goes on the character at `byte` of `text`: the OpenType feature
/// that draws it there in its word, the default glyph, else a glyph choice. `None` for a glyph
/// that is drawn already and stays as it is ([`Pick::stays`]).
fn pick_for(text: &vectorcraft_text::TextObject, byte: usize, face: &FontFace, picked: u32) -> Option<Pick> {
    let Some(found) = vectorcraft_text::alternates_in_context(FontDb::global(), text, byte).filter(|f| f.font_id == face.id()) else {
        return Some(Pick::Glyph(picked));
    };
    let pick = if found.default == picked {
        Pick::reset(found.reset.as_ref())
    } else {
        found.alternates.iter().find(|x| x.gid == picked).map_or(Pick::Glyph(picked), Pick::alternate)
    };
    let has_choice = style_at(text, byte).is_some_and(|st| st.glyph_alternate.is_some());
    (!pick.stays(found.current == picked, has_choice)).then_some(pick)
}

/// The style of the character at `byte` of `text`.
fn style_at(text: &vectorcraft_text::TextObject, byte: usize) -> Option<&CharStyle> {
    let mut start = 0;
    text.runs
        .iter()
        .find(|run| {
            let end = start + run.text.len();
            let found = (start..end).contains(&byte);
            start = end;
            found
        })
        .map(|run| &run.style)
}

/// The tooltip of a glyph no character maps (Show › Entire Font): its name from the font, `gid N`
/// when it has none, its id, and the feature that gives it, if one does.
fn unencoded_tip(face: &FontFace, gid: u32) -> String {
    let name = face.glyph_name(gid).unwrap_or_else(|| format!("gid {gid}"));
    let glyph = crate::i18n::fmt(tl!("glyph {id}"), &[("id", &gid.to_string())]);
    match face.feature_reaching(gid) {
        Some(feature) => format!("{name}  ({glyph})  ·  {}", String::from_utf8_lossy(&feature)),
        None => format!("{name}  ({glyph})"),
    }
}

/// The alternates of the character at `byte` of text `id` in its word, and the glyph it is drawn
/// with ([`vectorcraft_text::alternates_in_context`]). Kept in the canvas cache until the
/// document, the character or the face changes.
fn alternates_found(app: &mut VectorcraftApp, id: NodeId, byte: usize, face_id: u32) -> Option<Arc<ContextAlternates>> {
    let state = app.session.active()?;
    let key: FoundKey = (state.uid, state.revision, id, byte, face_id);
    if let Some((cached, found)) = &app.canvas.glyphs_found
        && *cached == key
    {
        return found.clone();
    }
    let found = state
        .doc
        .node(id)
        .and_then(|node| match &node.kind {
            NodeKind::Text(text) => vectorcraft_text::alternates_in_context(FontDb::global(), text, byte),
            _ => None,
        })
        .map(Arc::new);
    app.canvas.glyphs_found = Some((key, found.clone()));
    found
}

/// The menu label of East Asian glyph form `form` ([`GlyphForm::ALL`]).
fn glyph_form_label(form: GlyphForm) -> &'static str {
    match form {
        GlyphForm::Traditional => "Traditional Forms",
        GlyphForm::Expert => "Expert Forms",
        GlyphForm::Jis04 => "JIS 04 Forms",
        GlyphForm::Jis90 => "JIS 90 Forms",
        GlyphForm::Jis78 => "JIS 78 Forms",
        GlyphForm::Jis83 => "JIS 83 Forms",
        GlyphForm::FullWidth => "Monospaced Full-Width Forms",
        GlyphForm::HalfWidth => "Monospaced Half-Width Forms",
        GlyphForm::ThirdWidth => "Monospaced Third-Width Forms",
        GlyphForm::QuarterWidth => "Monospaced Quarter-Width Forms",
        GlyphForm::Default => "Revert To Default Forms",
    }
}

/// What [`form_face_ids`] was read for: the key of [`crate::caches::CanvasCache::glyph_form_faces`].
fn faces_key(app: &VectorcraftApp) -> Option<FacesKey> {
    let editing = super::character::text_editing(app).map(|(id, a, b)| (id, a.min(b), a.max(b)));
    let state = app.session.active()?;
    let stories = match editing {
        Some(_) => super::character::text_story(app).unwrap_or_default(),
        None => super::character::selected_stories(app),
    };
    Some((state.uid, state.revision, FontDb::global().generation(), editing, stories))
}

/// The ids of the faces that draw the characters the glyph form rows act on: the faces the
/// fonts of their styles name, and the faces layout draws them with, fallback faces included:
/// the Type tool's selected range (every frame of its story after Select All in threaded text,
/// the whole text object at a caret), else every frame of the selected stories. Overflow text is
/// included.
fn form_face_ids(app: &VectorcraftApp) -> Vec<u32> {
    let editing = super::character::text_editing(app).map(|(id, a, b)| (id, a.min(b), a.max(b)));
    let Some(state) = app.session.active() else { return vec![] };
    let story = super::character::text_story(app);
    let db = FontDb::global();
    let mut ids: Vec<u32> =
        super::character::selected_fonts(app).iter().filter_map(|(family, style)| db.face(family, style)).map(|f| f.id()).collect();
    let mut add = |t: &vectorcraft_doc::TextObject, range: Option<(usize, usize)>| {
        // Laid out as point type, so that text overflowing its area or path counts too.
        let mut all = t.clone();
        all.kind = vectorcraft_doc::TextKind::Point;
        for g in vectorcraft_text::layout(db, &all).glyphs {
            // A glyph counts when its characters overlap the range (a ligature may start before it).
            if range.is_none_or(|(a, b)| g.byte < b && g.byte + g.len.max(1) > a) && !ids.contains(&g.font_id) {
                ids.push(g.font_id);
            }
        }
    };
    let text = |id: NodeId| match state.doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    };
    match (editing, story) {
        // After Select All in threaded text: every frame of the story.
        (Some(_), Some(frames)) => frames.into_iter().filter_map(text).for_each(|t| add(t, None)),
        (Some((id, a, b)), None) => {
            if let Some(t) = text(id) {
                // A caret applies the form to all the text of the object.
                add(t, (a < b).then_some((a, b)));
            }
        }
        (None, _) => super::character::selected_story_texts(app).into_iter().for_each(|t| add(t, None)),
    }
    ids
}

/// Read the faces of the selection again when the document, the selection or the fonts changed,
/// for the readers that only borrow the app ([`form_faces`]): laying the text out is too much to
/// do for each menu state. The menu model does it before it reads the panel menus' states.
pub(crate) fn refresh_form_faces(app: &mut VectorcraftApp) {
    if !app.session.prefs.show_east_asian_options {
        return;
    }
    let Some(key) = faces_key(app) else {
        app.canvas.glyph_form_faces = None;
        return;
    };
    if app.canvas.glyph_form_faces.as_ref().is_some_and(|(cached, _)| *cached == key) {
        return;
    }
    let ids = form_face_ids(app);
    app.canvas.glyph_form_faces = Some((key, ids));
}

/// The faces of the selection: those [`refresh_form_faces`] read when they are still current, else
/// read now.
fn form_faces(app: &VectorcraftApp) -> Vec<Arc<FontFace>> {
    let read;
    let ids = match (&app.canvas.glyph_form_faces, faces_key(app)) {
        (Some((cached, ids)), Some(key)) if *cached == key => ids,
        _ => {
            read = form_face_ids(app);
            &read
        }
    };
    ids.iter().filter_map(|id| FontDb::global().face_by_id(*id)).collect()
}

/// The value `f` gives every character the glyph form rows act on: the Type tool's selected
/// range, all the text of the object at a caret (the menu formats all of it there), else every
/// frame of the selected stories. `None` where they differ, or with no type.
fn selection_shared<T: PartialEq>(app: &VectorcraftApp, f: impl Fn(&CharStyle) -> T) -> Option<T> {
    match super::character::text_editing(app) {
        Some((id, a, b)) if b <= a && super::character::text_story(app).is_none() => {
            let NodeKind::Text(t) = &app.session.active()?.doc.node(id)?.kind else { return None };
            let mut acc = super::character::Shared::None;
            for r in &t.runs {
                acc.add(f(&r.style));
            }
            acc.value()
        }
        _ => super::character::shared_in_type(app, f),
    }
}

/// The East Asian glyph form every character the glyph form rows act on has ([`selection_shared`]).
fn selection_glyph_form(app: &VectorcraftApp) -> Option<GlyphForm> {
    selection_shared(app, |s| s.glyph_form)
}

/// Does choosing `form` change the characters the glyph form rows act on? Not when they all have
/// it already, unless one of them has a glyph choice, which a form other than the default takes
/// away.
fn glyph_form_changes(app: &VectorcraftApp, form: GlyphForm) -> bool {
    selection_glyph_form(app) != Some(form) || (form != GlyphForm::Default && selection_shared(app, |s| s.glyph_alternate.is_none()) != Some(true))
}

/// The command that shows category `id`.
fn show_ref(id: &str) -> CommandRef {
    CommandRef::with_params("ui.glyphs.show", json!({"category": id}))
}

/// The command that sets East Asian glyph form `form`.
fn form_ref(form: GlyphForm) -> CommandRef {
    CommandRef::with_params("ui.glyphs.glyphForm", json!({"form": form.id()}))
}

/// The rows of the panel menu: the text's font, with Show East Asian Options the East Asian glyph
/// forms (each draws the selected characters, all the text of the selected type objects without a
/// Type tool range, in one form of their font; Revert To Default Forms draws the font's default
/// glyphs), then the categories of Show and the OpenType categories the browsed font has.
/// Public behavior: [Format East Asian characters](https://helpx.adobe.com/illustrator/using/formatting-asian-characters.html)
/// (Replace Asian characters with a different glyph form).
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let mut rows = vec![PanelRow::Command(CommandRef::new("ui.glyphs.useTextFont")), PanelRow::Separator];
    if app.session.prefs.show_east_asian_options {
        for form in GlyphForm::ALL {
            if form == GlyphForm::Default {
                rows.push(PanelRow::Separator);
            }
            rows.push(PanelRow::Command(form_ref(form)));
        }
        rows.push(PanelRow::Separator);
    }
    rows.extend(CATEGORIES.iter().map(|id| PanelRow::Command(show_ref(id))));
    let (_, _, face) = browsed_face(app);
    let cats = categories(face.as_deref());
    if !cats.is_empty() {
        rows.push(PanelRow::Separator);
        rows.extend(cats.iter().map(|(id, _)| PanelRow::Command(show_ref(id))));
    }
    rows
}

/// The row titles of a category, which are the panel's words, with the check on the shown one. A
/// form no face of the selection has a feature for is disabled ([`form_faces`]).
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    states.set(CommandRef::new("ui.glyphs.useTextFont"), CommandState::new().title(tl!("Use the Selected Text's Font")));
    let (_, _, face) = browsed_face(app);
    let cats = categories(face.as_deref());
    let current = current_category(app, &cats);
    let words = app.ui_ctx.as_ref().filter(|_| crate::i18n::current() != crate::i18n::Lang::EN).map(|ctx| Env::of_root(ctx).words::<GlyphsWords>());
    for id in CATEGORIES {
        let title = words.as_ref().map_or(*id, |w| w.category_name(id)).to_string();
        states.set(show_ref(id), CommandState::new().title(title).checked(current == *id));
    }
    for (id, label) in &cats {
        states.set(show_ref(id), CommandState::new().title(label.clone()).checked(current == *id));
    }
    for (form, enabled, checked) in form_states(app) {
        let state = CommandState::new().title(tl!(glyph_form_label(form))).enabled(enabled);
        // Revert To Default Forms is an action and has no check.
        states.set(form_ref(form), if form == GlyphForm::Default { state } else { state.checked(checked) });
    }
}

/// Whether each East Asian glyph form row is enabled and checked, in [`GlyphForm::ALL`]'s order; empty while Show East
/// Asian Options is off and the rows are hidden.
pub(crate) fn form_states(app: &VectorcraftApp) -> Vec<(GlyphForm, bool, bool)> {
    if !app.session.prefs.show_east_asian_options {
        return vec![];
    }
    let has = super::character::text_style(app).is_some();
    let faces = form_faces(app);
    let shared = selection_glyph_form(app);
    GlyphForm::ALL
        .into_iter()
        .map(|form| {
            // A width form may be drawn with other widths for the same glyphs (`GPOS`) instead of
            // other glyphs.
            let enabled = match form.feature() {
                Some(tag) => faces.iter().any(|f| f.has_substitution_feature(*tag) || (form.is_width() && f.has_positioning_feature(*tag))),
                None => has,
            };
            (form, enabled, form != GlyphForm::Default && shared == Some(form))
        })
        .collect()
}

/// Run a Glyphs panel menu command: `ui.glyphs.useTextFont`, `ui.glyphs.show {category}` and
/// `ui.glyphs.glyphForm {form}`.
// PLAN: assumed signature `run(app, id, params) -> Result<(), String>`, called by hub-w2's menus/run.rs
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<(), String> {
    match id {
        "ui.glyphs.useTextFont" => app.ui.glyphs_font = None,
        "ui.glyphs.show" => {
            let category = params.get("category").and_then(Value::as_str).ok_or("ui.glyphs.show needs a category")?;
            // A category the browsed font lacks is Entire Font.
            let known = CATEGORIES.contains(&category)
                || browsed_face(app).2.is_some_and(|face| face.glyph_categories().iter().any(|c| c.kind.id() == category));
            app.ui.glyphs_panel.category = if known { category } else { ENTIRE_FONT }.to_string();
        }
        "ui.glyphs.glyphForm" => {
            let wanted = params.get("form").and_then(Value::as_str).ok_or("ui.glyphs.glyphForm needs a form")?;
            let form = GlyphForm::ALL.into_iter().find(|f| f.id() == wanted).ok_or_else(|| format!("unknown glyph form `{wanted}`"))?;
            // Choosing the form every selected character already has changes nothing.
            if glyph_form_changes(app, form) {
                super::character::format(app, json!({"glyphForm": form.id()}));
            }
        }
        _ => return Err(format!("unknown command `{id}`")),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
