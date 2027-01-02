use super::compare::{
    FlowedPaths, MAX_DIFFERENCE, MAX_PAGES_COMPARED, MAX_PIXELS_COMPARED, MAX_SOLID_DIFFERENCE, PAST_THE_PAGE, PageComparison, PageView, compare,
    comparison_samples, non_printing_in, on_page, overhangs, pixels_compared, without_undrawn,
};
use super::mask_type::{
    MaskPlaces, MaskType, mask_frames, mask_type_made, masks_hold_type, masks_show_type, self_painted_type, shown_mask_slots, take_mask_type,
    take_tile_type, tile_slots, tile_type_made, tile_type_size, tiles_show_type,
};
use super::page_pictures::{TakenPictures, link_page_pictures, take_page_pictures};
use super::plan::{
    FlowedPathMatches, StoryReads, TypeNotes, blank_frame, made_only, made_or_blank, make_slots, plan, readable_all, shows_made_words, spelling,
};
use super::slots::{
    Content, DREW_DIFFERENTLY, Filled, LineStrokes, MAX_LINE_WORK, MAX_PAIRS, MAX_PLACE_PAIRS, MAX_SLOTS, MAX_TEXT, OUTLINE_REACH, OutOfWork,
    SHOWN_NOT_ON_PAGE, SlotInfo, TEXT_LEFT_OUT, TYPE_LEFT_OUT, box_with_line, collect_slots, extent, fill_slots, hidden_art_note, left_out_art_note,
    letters, see_through, text_objects, words,
};
use super::stored_wrap::{TOO_MUCH_WRAPPED, any_wraps, lay_out_again, made_of, wrap_stored_art};
use super::symbol_type::{
    InstanceType, SYMBOL_TYPE_SHARED_PAGE, SymbolSource, SymbolSpace, SymbolType, leave_out_overprinted_fills, shows_instance_type, symbol_objects,
    symbol_type_made, take_symbol_type, without_instance_type,
};
use super::symbols_left_out::{TYPE_AS_OUTLINES, Waiting, why};
use super::tile_words::take_tile_words;
use super::{
    Affine, Arc, BTreeSet, Document, Imported, Node, NodeId, NodeKind, PathData, Rect, Scaling, Story, Structure, Texts, Unit, VariableKind, Vec2, ai,
};
use crate::import::ate::{NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE, area_length_fits, box_center, linked_own_scales, tidy_style_lengths, type_center};
use crate::import::file_fonts::{PageFontBindings, PageFonts, keep_copied_page_fonts};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use vectorcraft_color::swatch::{REGISTRATION, registration};
use vectorcraft_color::{Swatch, recolor::ColorKey};
use vectorcraft_doc::live::BlendSpacing;
use vectorcraft_doc::{Appearance, Artboard, ImageBlob, PatternDef, PlacedDocument, Symbol, SymbolBoxes, TextKind, TextObject, WrapShape};
use vectorcraft_pdf::ArtPages;

/// Which box of the editing copy is the page.
#[derive(Clone, Copy)]
pub(super) enum Page {
    /// An EPS's page is its art's bounding box.
    Art,
    /// Our exported EPS carries visible artwork, including layers with Print turned off.
    ExportedArt,
    /// A `.ai` is read on its saved artboards.
    Artboard,
    /// An explicit PDF Crop Box allows native artboards that match the pages they preview.
    CropBox,
    /// A `.ai` in the legacy format (PostScript, not an EPS): its page is its art's bounding box, as
    /// an EPS's is, and its artboard is the one its header gives.
    Program,
}

impl Page {
    /// Is the page the art's bounding box?
    fn of_art(self) -> bool {
        matches!(self, Page::Art | Page::ExportedArt | Page::Program)
    }

    /// Does the page draw the layers whose Print option is off? Only that of an editable EPS we
    /// exported does.
    pub(super) fn includes_non_printing(self) -> bool {
        matches!(self, Page::ExportedArt)
    }
}

/// How art moved from a page to its place in the layers' document transforms: its pattern tiles
/// move with it.
pub(super) const PAGE_MOVE: Scaling = Scaling {
    strokes: false,
    effects: None,
    keep_type_strokes: false,
    symbol_art_strokes: false,
    keep_corners: false,
    stretch_corners: false,
    patterns: true,
    pattern_frame: None,
    keep_fit_when_flat: false,
    repeater_extent: vectorcraft_doc::RepeaterExtent::Whole,
    repeater_choice: None,
    stroke_scale: None,
    keep_box_angle: false,
    start_corner_axes: false,
    keep_brush_spaces: false,
};

/// The page (`visible`, the file read as its page) and the place of its area in the layers'
/// document.
pub(super) struct Frame<'a> {
    pub(super) page: &'a Document,
    /// The page's area in `page`.
    pub(super) page_rect: Rect,
    /// The same area in the layers' document.
    pub(super) rect: Rect,
    /// The page holds all the art that prints (an EPS's page is its art's box, unless it was
    /// saved as its artboard): the layers print nothing outside it.
    pub(super) whole: bool,
    /// The PDF page areas and their moves into the editing document.
    pub(super) pages: Vec<(Rect, Affine)>,
    /// Which of `pages` drew each object of `page`, when the import of the PDF tells.
    pub(super) art_pages: Option<&'a ArtPages>,
    /// The pages after the first that show artboards of the layers' document, in the order of
    /// [`Self::pages`], each with that artboard (as many as [`MAX_PIXELS_COMPARED`] allows): the
    /// layers are compared with them as with the first.
    pub(super) more: Vec<(Rect, Rect)>,
    /// The page draws the layers that show and don't print ([`Page::ExportedArt`]).
    pub(super) non_printing: bool,
    /// The layers' data says which objects are hidden ([`Structure::says_hidden`]): otherwise the
    /// page can leave out objects that the layers show.
    pub(super) says_hidden: bool,
    /// The strokes of the outlines of lines on the page.
    pub(super) lines: LineStrokes,
}

impl Frame<'_> {
    /// The index in [`Self::pages`] of the page that has the object `n` of [`Self::page`], whose box is
    /// `bounds`: the one that drew it, or the one with most of the box when that isn't known.
    pub(super) fn page_of(&self, n: &Node, bounds: Rect) -> usize {
        let drawn_by = self.art_pages.and_then(|pages| pages.page_of(n)).filter(|page| *page < self.pages.len());
        drawn_by.unwrap_or_else(|| page_for(bounds, self.pages.iter().map(|(area, _)| *area)))
    }
}

#[cfg(test)]
impl<'a> Frame<'a> {
    /// The one page of `page` on `rect`, in the same place in the layers' document.
    pub(super) fn alone(page: &'a Document, rect: Rect) -> Self {
        Self {
            page,
            page_rect: rect,
            rect,
            whole: false,
            pages: vec![(rect, Affine::IDENTITY)],
            art_pages: None,
            more: vec![],
            non_printing: false,
            says_hidden: true,
            lines: LineStrokes::new(),
        }
    }
}

/// The document of the editing copy `data`, with the text (and strokes round it) of `visible`, the
/// file read as its page, put in its text objects → the document and its notes. Without a page
/// (a `.ai` saved without its PDF part), its type is made from the file's text document alone and
/// nothing is compared. `outlined`: the page's type was read as outlines, so it has none to put in
/// the text objects. `unit`: the size in points of a unit of the page's user space (see
/// [`layered_ai`]). `names`: the encoding of names that aren't UTF-8.
pub(super) fn build(
    data: &[u8],
    visible: Option<&Imported>,
    page: Page,
    outlined: bool,
    trust: bool,
    unit: f64,
    names: ai::NameEncoding,
) -> Result<(Document, Vec<String>), String> {
    // An EPS (its page is its art) draws a Large Canvas page at full size; a `.ai` keeps its art
    // space, as its PDF part may (#2031).
    let large_canvas = page.of_art();
    let mut structure = match page {
        Page::Program | Page::Art => ai::read_program(data, visible.is_some(), matches!(page, Page::Program), names)?,
        _ if visible.is_some() => ai::read_over_page(data, large_canvas, names)?,
        _ => ai::read_in(data, large_canvas, names)?,
    };
    structure.line_strokes = visible.map(|v| v.line_strokes.clone()).unwrap_or_default();
    build_from(structure, data, visible.map(|v| &v.document), page, outlined, trust, unit)
}

/// [`build`] without a page, for a `.ai` whose PDF part can't be read, its first page `page`
/// (width and height, either way round) points large in units of `unit` points: the document is
/// drawn `unit` times as large when its first artboard, or its art's box, has the page's size in
/// those units and not in points, as [`build_from`] decides with a page; else as many times as
/// large as its declared large canvas scale when it has the page's size at that scale. Art it can't
/// read is left out with a note, as no page has it. `names`: the encoding of names that aren't UTF-8.
pub(super) fn build_on_page(data: &[u8], page: (f64, f64), unit: f64, names: ai::NameEncoding) -> Result<(Document, Vec<String>), String> {
    let mut structure = ai::read_leaving_out(data, false, names)?;
    let board = structure.artboard.map(|a| structure.to_doc.transform_rect_bbox(a));
    let art = structure.bbox.map(|[a, b, c, d]| structure.to_doc.transform_rect_bbox(Rect::new(a, b, c, d)));
    let (w, h) = page;
    let fits = |r: Option<Rect>, k: f64| {
        r.is_some_and(|r| [(w, h), (h, w)].iter().any(|(a, b)| (r.width() - a / k).abs() <= 0.5 && (r.height() - b / k).abs() <= 0.5))
    };
    let in_units = |r: Option<Rect>, k: f64| k.is_finite() && k > 1.0 && fits(r, k) && !fits(r, 1.0);
    let scale = [unit, structure.canvas_scale].into_iter().find(|&k| in_units(board, k) || (!fits(board, 1.0) && in_units(art, k)));
    let own_size = structure.symbols_own_size;
    if let Some(k) = scale {
        let s = &mut *structure;
        let steps = StepsRead { drawn: &s.drawn_steps, pages: &mut s.placed_pages, eps: &mut s.placed_eps, elsewhere: &mut s.placed_elsewhere };
        let waiting = waiting_art(&mut s.warped_type, &mut s.envelopes_drawn);
        ready_blends(&mut s.doc, &mut s.typed_blends, waiting, steps, k, own_size, &mut s.warnings);
    }
    let (mut doc, notes) = build_weighing(
        structure,
        data,
        None,
        None,
        Page::Artboard,
        false,
        false,
        scale.unwrap_or(1.0),
        &mut None,
        &mut ReadText::default(),
        &mut false,
        &mut false,
    )?;
    clear_compact_masks(&mut doc);
    Ok((doc, notes))
}

/// A document read from the editing copy and its notes, or why it can't be read.
pub(super) type Built = Result<(Document, Vec<String>), String>;

/// [`build`] of a `.ai` without importing its PDF part, whose pages (each its trim box in points,
/// width and height) are `pages` and are in units of `unit` points: the document read from
/// `structure` (the editing copy `data` read) with nothing compared with the pages, when the file's
/// text document makes the type of every text object (at least one shows, and none is type that a
/// look draws), no object is unread or has another placement or drawn art that the page would
/// choose, no linked image shows a placeholder, and its artboards are the pages, one for one and of their size, in points or in the pages'
/// units ([`page_scale_alone`]). The document is drawn at that scale. Else `Err(structure)`, for
/// [`build_from`] with the page. `text` keeps what was read of the text of `data` for the check and
/// the build, and for any later build of `data`.
pub(super) fn build_without_page(
    mut structure: Box<Structure>,
    data: &[u8],
    pages: &[(f64, f64)],
    unit: f64,
    text: &mut ReadText,
    fonts: Option<&PageFonts>,
) -> Result<Built, Box<Structure>> {
    let Some(scale) = alone_scale(&structure, data, pages, unit, text) else {
        return Err(structure);
    };
    let own_size = structure.symbols_own_size;
    let s = &mut *structure;
    let steps = StepsRead { drawn: &s.drawn_steps, pages: &mut s.placed_pages, eps: &mut s.placed_eps, elsewhere: &mut s.placed_elsewhere };
    let waiting = waiting_art(&mut s.warped_type, &mut s.envelopes_drawn);
    ready_blends(&mut s.doc, &mut s.typed_blends, waiting, steps, scale, own_size, &mut s.warnings);
    let built = build_weighing(structure, data, None, fonts, Page::Artboard, false, false, scale, &mut None, text, &mut false, &mut false).map(
        |(mut doc, notes)| {
            clear_compact_masks(&mut doc);
            (doc, notes)
        },
    );
    Ok(built)
}

/// The scale [`build_without_page`] draws `structure` (the editing copy `data` read) at on `pages`
/// in units of `unit` points, when it builds it without the page. `text` keeps what was read of the
/// text of `data`.
pub(super) fn alone_scale(structure: &Structure, data: &[u8], pages: &[(f64, f64)], unit: f64, text: &mut ReadText) -> Option<f64> {
    page_scale_alone(structure, pages, unit).filter(|_| nothing_waits_on_page(structure) && type_all_made(structure, data, text, true))
}

/// The text objects' frames and the text document of an editing copy, each read the first time it
/// is asked for and kept for every later check and build of the same copy.
#[derive(Default)]
pub(super) struct ReadText {
    /// [`ai::text_frames`] of the copy, once scanned.
    frames: Option<Arc<std::collections::HashMap<(u32, usize), kurbo::BezPath>>>,
    /// [`Texts::read`] of the copy, once read: `Some(None)` when it has no text document that can
    /// be read.
    texts: Option<Option<Texts>>,
}

#[cfg(test)]
thread_local! {
    /// While set, [`ReadText`] keeps nothing on this thread: each check and build reads the text afresh.
    pub(crate) static READ_AFRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl ReadText {
    /// Forgets what was read while [`READ_AFRESH`] is set (only in tests).
    fn forget_in_tests(&mut self) {
        #[cfg(test)]
        if READ_AFRESH.get() {
            *self = Self::default();
        }
    }

    /// The `/Art` path of each text object of `data` ([`ai::text_frames`]).
    fn frames(&mut self, data: &[u8]) -> Arc<std::collections::HashMap<(u32, usize), kurbo::BezPath>> {
        self.forget_in_tests();
        self.frames.get_or_insert_with(|| Arc::new(ai::text_frames(data))).clone()
    }

    /// The text document of `data` ([`Texts::read`]), if it has one that can be read, with the widths
    /// `page_widths` the file's page gives its fonts ([`Texts::with_page_widths`]). They are given
    /// when it is first read, before any of its fonts is found: each is found once, with the widths
    /// it has then. Every check and build of one open passes the same widths.
    pub(super) fn texts(&mut self, data: &[u8], page_widths: &vectorcraft_pdf::PageWidths) -> Option<&Texts> {
        self.forget_in_tests();
        self.texts.get_or_insert_with(|| Texts::read(data).map(|t| t.with_page_widths(page_widths))).as_ref()
    }

    /// [`Self::texts`] with its characters painted by `paints` ([`Texts::with_paints`]), or in the
    /// black of a document of color mode `mode` where they have no paint
    /// ([`Texts::with_default_black`]).
    fn texts_with(
        &mut self,
        data: &[u8],
        paints: std::collections::HashMap<String, Arc<ai::TypePaint>>,
        mode: vectorcraft_doc::ColorMode,
        page_widths: &vectorcraft_pdf::PageWidths,
    ) -> Option<&Texts> {
        self.forget_in_tests();
        let read = self.texts.take().unwrap_or_else(|| Texts::read(data).map(|t| t.with_page_widths(page_widths)));
        self.texts.insert(read.map(|t| t.with_paints(paints).with_default_black(ai::default_black(mode)))).as_ref()
    }
}

/// Sets Document Setup `setup` to the Superscript, Subscript and Small Caps proportions of the text
/// document `texts`, which its type is set at. Without a text document, `setup` keeps its own.
fn take_type_proportions(setup: &mut vectorcraft_doc::DocSetup, texts: Option<&Texts>) {
    if let Some(t) = texts {
        t.scripts().apply(setup);
    }
}

/// Is nothing in `structure` waiting on the page: no object unread (the page's art takes its
/// place), no placed file with another placement, no live envelope with the drawn art it replaced
/// (the comparison with the page chooses between them), no linked image showing a placeholder
/// where the page has its pixels?
fn nothing_waits_on_page(structure: &Structure) -> bool {
    structure.placeholders.is_empty()
        && structure.unread.is_empty()
        && structure.unread_elsewhere.is_empty()
        && structure.placed_elsewhere.is_empty()
        && structure.envelopes_drawn.is_empty()
}

/// Does the text document of `data` (read as `structure`) make the type of every text object, those
/// that don't show included, with at least one that shows (`shows`) or none, and none of them type that a look draws? An
/// empty frame or path in data VectorCraft wrote counts as made.
/// Neither may the type of an opacity mask's art be left out, nor that of a pattern that paints an object,
/// nor that of a symbol with an instance that shows ([`symbol_type_made`]). The type of the key objects of
/// blends that wait for it isn't looked at: a blend whose keys don't get theirs keeps its drawn steps, the
/// page there or not. A story that draws something and flows from such a key object into a text object
/// outside the keys isn't made there ([`leave_later_frames`]). The frames and the text document are read
/// into `text` when it doesn't have them yet.
fn type_all_made(structure: &Structure, data: &[u8], text: &mut ReadText, shows: bool) -> bool {
    let mut infos = vec![];
    collect_slots(&structure.doc.layers, true, &mut infos);
    let of_keys = structure.typed_blends.slots();
    infos.iter_mut().for_each(|i| i.key = of_keys.contains(&i.id));
    let own_art = structure.typed_blends.own_art(&structure.doc);
    let left = [structure.frames_of_left_keys.as_slice(), &mask_frames(own_art.iter().copied())].concat();
    let mut broken = stories_broken_by_keys(&infos, &left);
    infos.retain(|i| !i.key);
    if infos.iter().any(|i| i.shown) != shows || infos.iter().any(|i| i.look.is_some()) {
        return false;
    }
    let scanned = text.frames(data);
    place_frames(&mut infos, &structure.slot_frames, &scanned, structure.to_doc);
    let texts = text.texts(data, &structure.page_widths);
    if texts.is_none() && !infos.is_empty() {
        return false;
    }
    let mut read = StoryReads::of(texts);
    let template = type_center(data, structure.template);
    // The symbols' type is made too, or their instances need no page art.
    let waiting = Waiting::new(&structure.envelopes_drawn, &structure.warped_type, &structure.typed_blends, &structure.unread, None);
    let space = SymbolSpace { frames: &structure.slot_frames, template: structure.template.map(box_center), scale: structure.symbol_scale };
    let Some((symbol_text, frames)) = symbol_type_made(&structure.doc, &mut read, space, &waiting) else { return false };
    broken.extend(stories_broken_by_keys(&infos, &frames));
    let places = MaskPlaces { own: &structure.slot_frames, scanned: &scanned, template, to_doc: structure.to_doc };
    let in_tiles = MaskPlaces { to_doc: Affine::FLIP_Y, ..places };
    // Each slot needs its story, and the layers, symbols, masks and patterns share the text limit.
    let tile_text = tile_type_size(&structure.doc.patterns, &mut read, in_tiles);
    let used = read.size_of_all(&infos).saturating_add(symbol_text).saturating_add(tile_text);
    let Some(text_left) = MAX_TEXT.checked_sub(used) else { return false };
    let own_art = own_art.iter().map(|n| n.id).collect();
    if !mask_type_made(&structure.doc.layers, &own_art, &mut read, places, text_left)
        || !tile_type_made(&structure.doc, structure.text_paints.values().filter_map(|p| p.pattern()), &mut read, in_tiles)
    {
        return false;
    }
    let mut stories = read.stories(&infos);
    leave_later_frames(&infos, &broken, &mut stories);
    let made = make_slots(&infos, &stories, template, structure.to_doc, &mut read.notes, |_| false);
    // Page type goes into no empty frame of data VectorCraft wrote ([`slot_content`]).
    // This only asks whether the slot is one, so what the frame leaves out isn't noted.
    let empty = |info: &SlotInfo, story: &Story| {
        let mut unused = super::plan::TypeNotes::default();
        structure.symbols_own_size && template.is_some_and(|t| blank_frame(info, story, t, structure.to_doc, &mut unused).is_some())
    };
    infos.iter().zip(&stories).zip(&made).all(|((i, s), m)| s.as_deref().is_some_and(|s| m.is_some() || empty(i, s)))
}

/// The frame or path in art space of the text object of slot `info`: the object's own, by its slot's
/// id (`own`, [`Structure::slot_frames`]), or for an object that carries none, the first that
/// `scanned` ([`ai::text_frames`]) has for its story and frame. Text objects of a file can share
/// both, so one whose own path can't be read gets none: it keeps its story's frame.
pub(super) fn frame_path<'a>(
    info: &SlotInfo,
    own: &'a std::collections::HashMap<NodeId, Option<kurbo::BezPath>>,
    scanned: &'a std::collections::HashMap<(u32, usize), kurbo::BezPath>,
) -> Option<&'a kurbo::BezPath> {
    match own.get(&info.id) {
        Some(own) => own.as_ref(),
        None => info.story.and_then(|story| scanned.get(&(story, info.frame))),
    }
}

/// Gives each of `infos` the frame or path of its text object ([`frame_path`]), which `to_doc` takes
/// to the document.
fn place_frames(
    infos: &mut [SlotInfo],
    own: &std::collections::HashMap<NodeId, Option<kurbo::BezPath>>,
    scanned: &std::collections::HashMap<(u32, usize), kurbo::BezPath>,
    to_doc: Affine,
) {
    for info in infos {
        info.art_path = frame_path(info, own, scanned).map(|p| PathData::from_bezpath(&(to_doc * p.clone())));
    }
}

/// The scale at which the artboards of `structure` are the pages `pages` (each its width and height
/// in points), one for one and in order, each within half a point: 1 when they are in points, else
/// `unit` (the pages' `UserUnit`) when they are in those units, as [`page_scale`] finds it with the
/// page. `None` when they aren't the pages, and for a file that declares a large canvas scale (a
/// `.ai` saved without its PDF part reads one at that scale, [`super::ai_alone`]).
fn page_scale_alone(structure: &Structure, pages: &[(f64, f64)], unit: f64) -> Option<f64> {
    let boards = &structure.doc.artboards;
    if boards.is_empty() || boards.len() != pages.len() || structure.canvas_scale != 1.0 {
        return None;
    }
    let fits = |k: f64| boards.iter().zip(pages).all(|(b, (w, h))| (b.rect.width() - w / k).abs() <= 0.5 && (b.rect.height() - h / k).abs() <= 0.5);
    [1.0, unit].into_iter().find(|&k| k.is_finite() && k >= 1.0 && fits(k))
}

/// The areas left out of the comparisons with `page`: the `restyled` looks', and on a PostScript
/// page, which draws nothing for them, the linked images' `placeholders`. A PDF part draws those
/// images' pixels, which the placeholders don't match. Each area goes with its object in `doc`: one
/// that draws nothing on the page ([`ai::undrawn`]) or is on a layer that the page doesn't draw
/// ([`without_undrawn`]) leaves no area out.
fn left_out_of_comparisons(page: Page, doc: &Document, mut restyled: Vec<(NodeId, Rect)>, placeholders: Vec<(NodeId, Rect)>) -> Vec<Rect> {
    if page.of_art() {
        restyled.extend(placeholders);
    }
    if restyled.is_empty() {
        return vec![];
    }
    let drawn = without_undrawn(doc, page.includes_non_printing());
    let undrawn = ai::undrawn(drawn.as_deref().unwrap_or(doc));
    restyled.into_iter().filter(|(id, _)| !undrawn.contains(id)).map(|(_, area)| area).collect()
}

/// The boxes of what `doc`'s symbol instances and groups `ids` show, instances measured by their
/// symbols' art and cut to the clipping objects round them ([`ai::ClipBoxes`]). One that draws nothing on
/// the page ([`ai::undrawn`]) and an id the document doesn't have add none, nor
/// does a layer that the page doesn't draw, in a group too, or one on it ([`without_undrawn`];
/// `non_printing` as in [`Frame`]), nor art at 0% opacity in a symbol where nothing moves what shows of it
/// ([`ai::without_clear_art`]), so the other art there is compared.
fn instance_boxes(doc: &Document, ids: &[NodeId], non_printing: bool) -> Vec<Rect> {
    if ids.is_empty() {
        return vec![];
    }
    let drawn = without_undrawn(doc, non_printing);
    let doc = drawn.as_deref().unwrap_or(doc);
    let clear = ai::without_clear_art(doc);
    let symbols = ai::SymbolArt::new(doc, clear.as_deref());
    let (paths, undrawn) = (doc.index_paths(ids.iter().copied()), ai::undrawn(doc));
    let mut clips = ai::ClipBoxes::new(doc);
    let shown = |id| {
        let path = paths.get(id)?;
        clips.cut(path, ai::shown_bounds(doc.node_at(path)?, Some(&symbols))?)
    };
    ids.iter().filter(|id| !undrawn.contains(id)).filter_map(shown).collect()
}

/// A single PDF page capped at the format's 14,400-unit limit, without user-space scaling.
/// The other dimension must still match; unrelated page-size mismatches remain errors.
fn capped_pdf_page(doc: &Document, visible: &Document, board: Rect, page: Rect, unit: f64) -> bool {
    let capped = |side: f64, pdf: f64| (pdf - 14_400.0).abs() <= 0.5 && side > pdf + 0.5;
    let matching = |side: f64, pdf: f64| (side - pdf).abs() <= 0.5 || capped(side, pdf);
    unit == 1.0
        && doc.artboards.len() == 1
        && visible.artboards.len() == 1
        && (capped(board.width(), page.width()) || capped(board.height(), page.height()))
        && matching(board.width(), page.width())
        && matching(board.height(), page.height())
}
/// The PDF-covered area of a trusted oversized artboard; its full artboard stays in the document.
fn compared_page_rect(
    doc: &Document,
    visible: &Document,
    board: Rect,
    pdf: Rect,
    trusted_page: Option<Page>,
    unit: f64,
    warnings: &mut Vec<String>,
) -> Rect {
    if matches!(trusted_page, Some(Page::Artboard)) && capped_pdf_page(doc, visible, board, pdf, unit) {
        warnings.push("the editing data's artboard is larger than the PDF page: the full artboard comes from its editing data".into());
        Rect::new(board.x0, board.y0, board.x0 + pdf.width(), board.y0 + pdf.height())
    } else {
        board
    }
}

/// [`build`] from `structure`, the editing copy `data` already read.
pub(super) fn build_from(
    structure: Box<Structure>,
    data: &[u8],
    visible: Option<&Document>,
    page: Page,
    outlined: bool,
    trust: bool,
    unit: f64,
) -> Result<(Document, Vec<String>), String> {
    let (text, no_pages) = (&mut ReadText::default(), ArtPages::default());
    let visible = visible.map(|visible| (visible, &no_pages));
    // Changed where it is: a copy of the document would take stack while a file placed in it is read.
    let mut built = build_weighing(structure, data, visible, None, page, outlined, trust, unit, &mut None, text, &mut false, &mut false);
    if let Ok((doc, _)) = &mut built {
        clear_compact_masks(doc);
    }
    built
}

/// Report page sizes in points and their ratio when both dimensions are proportional.
/// `points_per_unit` converts the coordinates used for comparison back to points.
fn page_size_mismatch(rect: Rect, page_rect: Rect, points_per_unit: f64) -> String {
    let n = |v: f64| Unit::Points.number(v);
    let (w, h, pw, ph) = (
        n(rect.width() * points_per_unit),
        n(rect.height() * points_per_unit),
        n(page_rect.width() * points_per_unit),
        n(page_rect.height() * points_per_unit),
    );
    let k = page_rect.width() / rect.width();
    let factor = n(k.max(1.0 / k));
    if k.is_finite() && k > 0.0 && (rect.height() * k - page_rect.height()).abs() <= 0.5 && factor != "1" {
        let scale = if k >= 1.0 { format!("1:{factor}") } else { format!("{factor}:1") };
        return format!("its editing data is for a {w} × {h} pt page, the file's {pw} × {ph} pt page at {scale}");
    }
    format!("its editing data is for a {w} × {h} pt page, not the file's {pw} × {ph} pt page")
}

/// The fonts a `.ai`'s PDF part carries for the type its editing data reads ([`PageFonts`]), and
/// those stored in the document so far.
pub(super) struct SlotFonts<'a> {
    fonts: &'a PageFonts,
    bindings: PageFontBindings,
}

impl<'a> SlotFonts<'a> {
    fn new(fonts: &'a PageFonts) -> Self {
        Self { fonts, bindings: PageFontBindings::default() }
    }

    /// `given`, or else the fonts the page `page` carries ([`PageFonts::of`]), kept in `derived`.
    fn of(given: Option<&'a PageFonts>, page: Option<&Document>, derived: &'a mut Option<PageFonts>) -> &'a PageFonts {
        match given {
            Some(fonts) => fonts,
            None => derived.insert(page.map(PageFonts::of).unwrap_or_default()),
        }
    }

    /// Set `t` in the fonts the PDF part carries for it, stored among `images`, and say whether it
    /// took any.
    pub(super) fn bind(&mut self, t: &mut vectorcraft_doc::TextObject, images: &mut std::collections::BTreeMap<String, ImageBlob>) -> bool {
        self.fonts.bind_text(t, images, &mut self.bindings)
    }

    /// Make each slot's type and fit it in the fonts the PDF part carries for it.
    fn make(
        &mut self,
        doc: &mut Document,
        infos: &[SlotInfo],
        stories: &[Option<Arc<Story>>],
        (template, to_doc): (Option<(f64, f64)>, Affine),
        notes: &mut TypeNotes,
    ) -> Vec<Option<super::plan::Made>> {
        make_slots(infos, stories, template, to_doc, notes, |t| self.bind(t, &mut doc.images))
    }

    /// [`PageFonts::keep_in`] for the rest of `doc`'s type.
    fn keep_in(&mut self, doc: &mut Document) {
        self.fonts.keep_in_with(doc, &mut self.bindings);
    }

    /// Remove the fonts stored for type that `doc` no longer holds.
    fn prune_unused(self, doc: &mut Document) {
        self.bindings.prune_unused(doc);
    }
}

/// The scale of the text styles no type links, and of the Normal ones, in a document drawn `unit`
/// times as large as its data: beside its page `visible` when that was scaled down to `small`, and
/// without a page. These are at the document's size, as the type on the layers is
/// ([`enlarged_type`]). A named style that only type at another scale links, as type in a symbol is, is
/// at the scale of that type.
fn unlinked_scale(visible: Option<&Document>, small: Option<&Document>, unit: f64) -> f64 {
    if visible.is_none() || small.is_some() { unit } else { 1.0 }
}

/// Puts the wrap offsets in the opacity masks of `nodes`, which VectorCraft writes at their own size,
/// into the units of the document read, `to_units` times as large. The document is scaled once it is
/// read, and these offsets with it.
fn wrap_offsets_to_units<'a>(nodes: impl Iterator<Item = &'a mut Node>, to_units: f64) {
    if to_units != 1.0 {
        nodes.for_each(|n| scale_mask_wrap_offsets(n, to_units, true, true));
    }
}

/// [`build_from`]. When the layers with their live envelopes don't draw as the page, and don't with
/// the drawn art of every live envelope put back either, `free` is set to the envelopes of type
/// (by their place among them, as read) that opened live and that the page doesn't hold against
/// them ([`held_back`]), whether or not the layers are then used, and however. The text of `data`
/// is taken from `text`, and read into it when it doesn't have it yet. Its type in fonts that
/// aren't available is set in the fonts `fonts` keeps for them, or else in those the page
/// `visible` carries (see [`SlotFonts::make`]). `page_inks` is set when the page's notes on mixed
/// inks can hold for the document: some of it is the page's type or art, the layers' own art
/// loses inks that its colors mix ([`Structure::mixed_inks`]), or a placed file shows only its
/// preview, which may lack mixed inks. `visible`: the file read as its page, and which of its pages drew
/// each object. Without it, the document is drawn `unit` times as large as the data has it.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_weighing(
    structure: Box<Structure>,
    data: &[u8],
    visible: Option<(&Document, &ArtPages)>,
    fonts: Option<&PageFonts>,
    page: Page,
    outlined: bool,
    trust: bool,
    unit: f64,
    free: &mut Option<Vec<usize>>,
    text: &mut ReadText,
    page_inks: &mut bool,
    visual_mismatch: &mut bool,
) -> Result<(Document, Vec<String>), String> {
    let (visible, art_pages) = visible.unzip();
    let complete = read_without_shown_type(&structure, data, visible, text);
    let Structure {
        mut doc,
        to_doc,
        bbox,
        artboard,
        template,
        mut hidden_unread,
        mut left_out_kinds,
        mut unread,
        mut unread_elsewhere,
        unread_links,
        type_fills,
        slot_names,
        slot_frames,
        type_clips,
        restyled,
        restyled_instances,
        placeholders,
        mut placed_elsewhere,
        mut placed_pages,
        mut placed_eps,
        mut envelopes_drawn,
        styles_read,
        text_paints,
        page_widths,
        canvas_scale,
        symbols_own_size,
        symbol_scale,
        says_hidden,
        symbol_guides,
        template_layers_flagged: _,
        xml_ids,
        mut text_looks,
        looks_beside,
        type_left_plain,
        bindings,
        bindings_skipped,
        mut warped_type,
        mut typed_blends,
        frames_of_left_keys,
        drawn_steps,
        mixed_inks,
        graph_labels,
        line_strokes,
        unset_black: _,
        mut warnings,
    } = *structure;
    *page_inks |= mixed_inks;
    let mut restyled = left_out_of_comparisons(page, &doc, restyled, placeholders);
    // Editing data in the units of the page's user space ([`in_units`]), or at its declared large
    // canvas scale ([`page_scale`]), is compared with the page scaled down to those units, and the
    // document read from it is scaled up by `unit`.
    let board = artboard.map(|a| to_doc.transform_rect_bbox(a));
    // A page cropped to the art (see below) is in those units as well, when the art's box is and
    // the artboard isn't the page in points.
    let art = bbox.map(|[a, b, c, d]| to_doc.transform_rect_bbox(Rect::new(a, b, c, d)));
    let scaled = page_scale(board, art, visible.filter(|_| !page.of_art()), unit, canvas_scale);
    let unit = scaled.unwrap_or(unit);
    let small = visible.filter(|_| scaled.is_some()).map(|v| {
        let mut v = Box::new(v.clone());
        scale_document(&mut v, 1.0 / unit, false, symbols_own_size);
        v
    });
    let steps = StepsRead { drawn: &drawn_steps, pages: &mut placed_pages, eps: &mut placed_eps, elsewhere: &mut placed_elsewhere };
    let waiting = waiting_art(&mut warped_type, &mut envelopes_drawn);
    ready_blends(&mut doc, &mut typed_blends, waiting, steps, small.as_ref().map_or(1.0, |_| unit), symbols_own_size, &mut warnings);
    let visible = small.as_deref().or(visible);
    if symbols_own_size {
        let nodes = doc.layers.iter_mut().map(Arc::make_mut).chain(envelopes_drawn.iter_mut().map(|(_, n)| n));
        wrap_offsets_to_units(nodes, 1.0 / unlinked_scale(visible, small.as_deref(), unit));
    }
    let (mut shown, mut hidden) = (vec![], vec![]);
    // The outlines of lines in the page's text objects, which hold their strokes until the objects
    // are matched with the slots.
    let mut line_outlines = LineStrokes::new();
    // The glyphs the page kept as outlines that no text object of it takes in, one by one.
    let mut lone: Vec<Vec<Arc<Node>>> = vec![];
    let mut pictures_taken = TakenPictures::default();
    let mut frame = None;
    if let Some(visible) = visible {
        let art_box = match page {
            Page::Art | Page::ExportedArt | Page::Program => {
                bbox.map(|[a, b, c, d]| Rect::new(a, b, c, d)).ok_or("its editing data doesn't say where its art is")?
            }
            Page::Artboard | Page::CropBox => artboard.ok_or("its editing data doesn't say where its artboard is")?,
        };
        let page_rect = visible.artboards.first().map(|a| a.rect).ok_or("it has no page")?;
        // The layers' art in the document's terms: a Large Canvas editing copy is written at 1/N
        // scale, which `to_doc` carries, so its art and the page reach the same size (#2031).
        let fits = |r: &Rect| (r.width() - page_rect.width()).abs() <= 0.5 && (r.height() - page_rect.height()).abs() <= 0.5;
        let mut rect = to_doc.transform_rect_bbox(art_box);
        // A PDF saved with some of its artboards has pages for those only, the first of them not
        // always the first artboard: the editing data keeps them all (`first`, the page's).
        let first = shown_artboard(&doc, visible, art_pages, page, page_rect, fits);
        rect = doc.artboards.get(first).filter(|_| first > 0).map_or(rect, |a| a.rect);
        // A `.ai` whose PDF part's pages are cropped to its art (each page the box of all of it,
        // the editing data's bounding box) rather than to its artboards: the layers are compared
        // with the page on that box, and keep their artboards. Each page then holds all the art
        // again, so every page must be that box.
        let mut cropped = false;
        if matches!(page, Page::Artboard)
            && !fits(&rect)
            && visible.artboards.iter().all(|a| fits(&a.rect))
            && let Some(art) = art.filter(fits)
        {
            (rect, cropped) = (art, true);
        }
        rect = compared_page_rect(&doc, visible, rect, page_rect, trust.then_some(page), unit, &mut warnings);
        if !fits(&rect) {
            return Err(page_size_mismatch(rect, page_rect, scaled.unwrap_or(1.0)));
        }
        // The page's area in the layers' document, and the page's type moved there.
        let shift = Affine::translate(Vec2::new(rect.x0 - page_rect.x0, rect.y0 - page_rect.y0));
        for l in &visible.layers {
            if let Some(c) = l.children() {
                text_objects(c, l.visible, &line_strokes, art_pages, &mut shown, &mut hidden);
            }
        }
        let taken: BTreeSet<NodeId> = shown.iter().chain(&hidden).flatten().map(|n| n.id).collect();
        line_outlines = taken_outlines(visible, &line_strokes, &taken);
        visible.walk(|n| {
            if vectorcraft_pdf::is_glyph_outlines(n) && !taken.contains(&n.id) {
                lone.push(vec![Arc::new(n.clone())]);
            }
        });
        // A `.ai` read as its PDF part has a page for each artboard it was saved with, in a row:
        // the type on each goes where the layers have that artboard.
        let pages: Vec<Rect> = visible.artboards.iter().map(|a| a.rect).collect();
        let boards = page_boards(&doc, visible, art_pages, first, &pages);
        if matches!(page, Page::CropBox) && pages.len() > 1 && boards.is_none() {
            return Err("its editing data's artboards do not match the PDF crop boxes".into());
        }
        // The first page's type goes to the first artboard only when that artboard is the page's
        // (every artboard has a page); otherwise it goes to `rect`, the art's box or the editing
        // data's artboard.
        let first_board = first > 0 || pages.len() == doc.artboards.len();
        let board_of = |i: usize| boards.as_ref()?.get(i).filter(|_| i > 0 || first_board);
        let page_moves: Vec<(Rect, Affine)> = pages
            .iter()
            .enumerate()
            .map(|(i, page)| {
                let move_to_doc = board_of(i).map(|board| Affine::translate(board.rect.origin() - page.origin())).unwrap_or(shift);
                (*page, move_to_doc)
            })
            .collect();
        // Pages cropped to the art are copies of one another: the type is the first page's.
        if cropped {
            for objects in [&mut shown, &mut hidden, &mut lone] {
                objects.retain(|object| page_of_object(object, &pages, art_pages) == 0);
            }
        }
        for object in shown.iter_mut().chain(hidden.iter_mut()).chain(lone.iter_mut()) {
            let on = page_of_object(object, &pages, art_pages);
            let shift = page_moves.get(on).filter(|_| on > 0).map_or(shift, |(_, page_move)| *page_move);
            move_object(object, &mut line_outlines, shift);
        }
        // Pages cropped to the art are copies of the first, and a PDF saved with some of the
        // artboards can hold any of them.
        let more = more_pages(boards.as_deref().filter(|b| !cropped && b.len() == doc.artboards.len()), &pages, comparison_samples(visible));
        // An EPS saved as its artboard has the art outside it left out of its page.
        let artboard_page =
            artboard.is_some_and(|a| [a.x0 - art_box.x0, a.y0 - art_box.y0, a.x1 - art_box.x1, a.y1 - art_box.y1].iter().all(|d| d.abs() <= 1.0));
        let whole = page.of_art() && !artboard_page;
        // A `.ai` keeps the artboard its editing copy gives, with the art outside it.
        if whole && matches!(page, Page::Art | Page::ExportedArt) {
            // Its page is the file's own (its bounding box), as when it comes in as its page: art
            // reaching past the editing data's artboard stays on it (#1102).
            doc.artboards.truncate(1);
            doc.opened_artboard = None;
            if let Some(a) = doc.artboards.first_mut() {
                a.rect = rect;
            }
            drop_guides_off_boards(&mut doc);
        }
        let non_printing = page.includes_non_printing();
        let drawn =
            Frame { page: visible, page_rect, rect, whole, pages: page_moves, art_pages, more, non_printing, says_hidden, lines: line_strokes };
        let unread_art = (&mut unread, &mut unread_elsewhere);
        *page_inks |= link_page_pictures(&mut doc, &drawn, &mut pictures_taken, &unread_links, unread_art, &placed_elsewhere, &mut warnings);
        frame = Some(drawn);
    }
    let mut infos = vec![];
    collect_slots(&doc.layers, true, &mut infos);
    let of_keys = typed_blends.slots();
    infos.iter_mut().for_each(|i| i.key = of_keys.contains(&i.id));
    let left = [frames_of_left_keys, mask_frames(typed_blends.own_art(&doc))].concat();
    let mut broken = stories_broken_by_keys(&infos, &left);
    blends_sharing_no_story(&mut typed_blends, &mut doc, &mut infos, &mut warnings);
    super::slots::limit_look_slots(&mut doc.layers, &mut infos, shown.len(), outlined);
    let scanned = text.frames(data);
    place_frames(&mut infos, &slot_frames, &scanned, to_doc);
    // Type asked for as outlines is the page's: the text objects that show and the type of the opacity
    // masks of what shows can't be filled. Symbols whose type shows are left out one by one.
    if outlined && outlines_on_page(&doc, &infos, symbols_own_size, data, text, &page_widths) {
        return Err(TYPE_AS_OUTLINES.into());
    }
    let texts = text.texts_with(data, text_paints, doc.color_mode, &page_widths);
    let center = type_center(data, template);
    // Match shown page text to symbol instances when no layer slot shows type. Match hidden page text
    // to instances when the layers have no slots.
    let none_shown = !infos.iter().any(|i| i.shown);
    let no_slots = infos.iter().all(|i| i.key);
    // Each story is read once, however many text objects name it.
    let mut read = StoryReads::of(texts);
    let none_drawn = none_shown || (symbols_own_size && only_empty_shown(&infos, &mut read));
    let mut derived = None;
    let mut page_fonts = SlotFonts::new(SlotFonts::of(fonts, visible.filter(|_| !page.of_art()), &mut derived));
    let waiting = Waiting::new(&envelopes_drawn, &warped_type, &typed_blends, &unread, frame.as_ref().map(|f| f.non_printing))
        .leaving_out(left_out_kinds.is_some());
    // A symbol's art, the matrices of its type's paints included, is written about the template box's center.
    let space = SymbolSpace { frames: &slot_frames, template: template.map(box_center), scale: symbol_scale };
    let source = SymbolSource { space, names: &slot_names, outlined, own_data: symbols_own_size, waiting };
    let page_type = [(&mut shown, none_drawn), (&mut hidden, no_slots)];
    let SymbolType { size: symbol_text, instances, removed: symbol_shown, made: symbol_made, filled: symbol_filled, left_out } =
        take_symbol_type(&mut doc, &mut read, &source, page_type, &mut page_fonts, &mut warnings)?;
    let beside = warped_type.art_beside().chain(envelopes_drawn.iter_mut().map(|(_, art)| art)).collect();
    leave_out_overprinted_fills(&mut doc, beside, &type_fills, &mut warnings);
    left_out.discard_removed(&mut infos, &mut typed_blends, &mut warped_type, &mut envelopes_drawn);
    // The later frames of a story whose earlier one goes with its symbol don't flow it as the file does.
    broken.extend(stories_broken_by_keys(&infos, &left_out.frames));
    left_out.name_shown(&mut left_out_kinds);
    let page_objects = frame.as_ref().map(|_| [shown.as_slice(), &lone]);
    let (symbols_note, unfilled) = left_out.settle(page_objects, &unread_elsewhere, &mut unread, &mut hidden_unread)?;
    warnings.extend(symbols_note);
    warnings.extend(crate::symbol_guides::settle(&mut doc, &symbol_guides));
    // A tile is drawn in the units of the file's art, whatever scale the layers come in at.
    let in_tiles = MaskPlaces { own: &slot_frames, scanned: &scanned, template: center, to_doc: Affine::FLIP_Y };
    // The sizes of the stories of the layers, the opacity masks and the patterns' tiles are held to the
    // limit before any of them is decoded. The type of blends' key objects gives way to the masks' and
    // the tiles' ([`slots_within_limits`]).
    let tile_text = tile_type_size(&doc.patterns, &mut read, in_tiles);
    let own_text = read.size_of_all(infos.iter().filter(|i| !i.key));
    let used = own_text.saturating_add(symbol_text).saturating_add(tile_text);
    let text_left = MAX_TEXT.checked_sub(used).ok_or("it has too much text")?;
    // Before the layers' slots are filled: a text object's own opacity mask goes to its type with it.
    let mask_type = take_mask_type(
        &mut doc,
        &mut envelopes_drawn,
        &mut read,
        MaskPlaces { own: &slot_frames, scanned: &scanned, template: center, to_doc },
        &slot_names,
        &type_clips,
        text_left,
        &mut page_fonts,
        &mut warnings,
    )?;
    let tile_type = take_tile_type(&mut doc, &mut read, in_tiles, &slot_names, &type_clips, &mut page_fonts, &mut warnings)?;
    let unread_elsewhere = boxes_without_slot_type(unread_elsewhere, &unread, !infos.is_empty(), &shown);
    // The page's type inside an unread object's box comes in with the page's art that replaces the
    // object (see [`replace_unread`]), not in a text object.
    let unread_type = take_unread_type(&doc, frame.as_ref(), &unread, &unread_elsewhere, &mut shown);
    // The page's type that needs no text object of the layers: the layers' own legacy text, or
    // placed files, patterns' tiles or outlines that show it.
    let mut page_type_outlined = OutlinedType::default();
    let (type_shown, compared_with) = ((no_slots, none_shown), (frame.as_ref(), complete));
    let as_outlines = page_type_elsewhere(type_shown, &mut shown, &mut hidden, &doc, &placed_elsewhere, compared_with, &mut page_type_outlined)?;
    take_type_proportions(&mut doc.setup, texts);
    let template = center;
    let mut notes = warnings;
    // The stories' sizes are held to the limit before any is decoded.
    let pieces: usize = shown.iter().map(Vec::len).sum();
    let text_elsewhere = symbol_text.saturating_add(mask_type.size).saturating_add(tile_text);
    let typed_blends = slots_within_limits(typed_blends, &mut doc, &mut infos, &mut read, (text_elsewhere, pieces), &mut notes)?;
    let mut stories = read.stories(&infos);
    leave_later_frames(&infos, &broken, &mut stories);
    let made = page_fonts.make(&mut doc, &infos, &stories, (template, to_doc), &mut read.notes);
    // The type of the symbols, the opacity masks and the layers is made: its notes count all of it.
    read.notes.add_to(&mut notes);
    // The page's type that shows outside placed files and visible symbol instances' type.
    let own = (!outlined).then_some(|| without_instance_type(outside_placed_files(&shown, &doc, &placed_elsewhere), instances.shown()));
    let (mut content, reflow, flowed_paths) = slot_content(
        &infos,
        (&stories, made),
        (template, to_doc),
        own,
        ([&shown, &hidden], &instances, symbols_own_size),
        &mut notes,
        MAX_LINE_WORK,
    )?;
    *page_inks |= content.iter().any(|c| matches!(c, Content::Page(parts) if !parts.is_empty()));
    // Where the symbols' instances draw the page's type and no layer slot shows any, the page's type is
    // all laid out again too (`symbol_shown` is empty while a layer slot shows type).
    // Type of the page that the layers have as outlines differs from them as type laid out again does.
    let reflow = reflow || (!symbol_shown.is_empty() && (none_shown || shown.is_empty())) || !page_type_outlined.objects.is_empty();
    // The glyphs left out with the rest of the page's art, and how many text objects take type of
    // the page right next to them (not counted past `MAX_PAIRS` comparisons).
    let compared = lone.len().saturating_mul(shown.iter().chain(&hidden).map(Vec::len).sum());
    let missing: Vec<Rect> = if compared > MAX_PAIRS { vec![] } else { lone.iter().filter_map(|g| extent(g)).collect() };
    let next_to_missing = |n: &Arc<Node>| {
        matches!(n.kind, NodeKind::Text(_))
            && n.visual_bounds().is_some_and(|b| missing.iter().any(|r| !b.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(*r).is_zero_area()))
    };
    let short = content.iter().filter(|c| matches!(c, Content::Page(p) if p.iter().any(next_to_missing))).count();
    let clipping = type_clips.values().copied().collect();
    let framed = place_frame_paint(&mut doc, 0, &infos, &mut content, &clipping, &mut notes);
    outlines_for_strokes(&mut content, &line_outlines);
    // The text slots of blends' key objects that aren't merged away. One left without type isn't
    // counted as text left out: its blend keeps the steps that are drawn.
    let key_slots: Vec<NodeId> = infos.iter().zip(&content).filter(|(i, c)| i.key && !matches!(c, Content::Merged)).map(|(i, _)| i.id).collect();
    let mut empty = 0;
    let mut layers = std::mem::take(&mut doc.layers);
    let mut made = vec![];
    let mut filled = std::collections::HashMap::new();
    fill_slots(&mut doc, &mut layers, &mut content.into_iter(), &slot_names, &mut empty, &mut made, &mut vec![], &mut filled)?;
    // Before the frames join: a key's frame without its type isn't a text object either.
    empty = empty.saturating_sub(key_slots.iter().filter(|id| !filled.contains_key(id)).count());
    empty = empty.saturating_add(mask_type.left_out).saturating_add(tile_type.left_out);
    frames_join_slots(framed, &mut filled);
    clip_by_type(&mut layers, &type_clips, &filled);
    doc.layers = layers;
    assets_follow_slots(&mut doc, &filled);
    on_path_follows_slots(&mut doc, &filled);
    page_fonts.keep_in(&mut doc);
    made.sort();
    let threads = threads_of(&made);
    let threaded_frames: BTreeSet<NodeId> = threads.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
    if !unread.is_empty() {
        let Some(frame) = frame.as_ref() else { return Err(ai::unread_error(unread.iter().flat_map(|(_, kinds)| kinds))) };
        let file_boxes = unfilled.check(&doc)?;
        let mut copied = BTreeSet::new();
        let kinds = replace_unread(&mut doc, frame, &unread, &unread_elsewhere, &held_frames(&infos, &stories, &threads), &mut copied)?;
        // A placed file beside a symbol left out can be drawn outside its group's box: the art there must
        // have come in with the group.
        if leaves_page_art(frame, &file_boxes, &doc.artboards, &copied, MAX_OWNER_CHECKS) {
            return Err(why(outlined).into());
        }
        // With the text objects filled, the page art chosen can differ from the first try's: the
        // page's type set aside for it must be in it. Type drawn by layer text or symbol instances
        // stays with that art.
        let all_copied = |o: &Vec<Arc<Node>>| !o.is_empty() && o.iter().all(|n| copied.contains(&n.id));
        if !unread_type.iter().all(all_copied) || shown.iter().chain(&symbol_shown).any(all_copied) {
            return Err("the page's type in an unread object's box isn't in its page art".into());
        }
        *page_inks = true;
        notes.push(format!("{}: they came in as the page's art", kinds.join(", ")));
    }
    // The frames still threaded: unread objects can take frames of a story that draws nothing with them.
    let threaded_frames = add_threads(&mut doc, threads, &threaded_frames, !unread.is_empty());
    let mut flowed_paths = FlowedPaths::new(&doc, &made, flowed_paths);
    // Area type flows around the wrap objects above it before it is compared with the page.
    note_unwrapped(resolve_wrap_around_blends(&typed_blends, &filled, &mut doc, &bindings, &xml_ids, [&text_looks, &looks_beside])?, &mut notes);
    flowed_paths.refresh_wrapped(&doc);
    let bound_text = bound_slots(&doc, &bindings, &xml_ids, VariableKind::Text);
    let bound_visible = bound_slots(&doc, &bindings, &xml_ids, VariableKind::Visibility);
    // Waiting envelopes keep their drawn art unless the layers have a page for comparison or
    // a previous comparison identified envelopes that can open live without a page.
    let warped_type = warped_type.compared(frame.is_some(), page.includes_non_printing(), &mut notes);
    let kept = [&threaded_frames, &bound_text, &bound_visible];
    let slots = (&filled, &mask_type.filled, &text_looks);
    let ai::TypedSettled { put_back: typed, retyped, ungrouped, .. } =
        settle_warped_type(warped_type, &mut doc, &mut envelopes_drawn, slots, kept, &mut restyled, &mut notes)?;
    // Type that took the place of its group with its look is what a visibility variable binds.
    ungrouped.iter().for_each(|slot| _ = text_looks.remove(slot));
    // A live envelope's type is the text object it took the place of, under an id of its own: a
    // variable bound to that text object binds the type in the envelope instead.
    let retyped_ids: std::collections::HashMap<NodeId, NodeId> = retyped.iter().copied().collect();
    let made_ids: std::collections::HashMap<NodeId, (u32, usize)> = made.iter().map(|(story, frame, id)| (*id, (*story, *frame))).collect();
    made.extend(retyped.into_iter().filter_map(|(old, new)| made_ids.get(&old).map(|(story, frame)| (*story, *frame, new))));
    // A live envelope of type takes its drawn art's place under an id of its own (the drawn art is
    // the last of what would take its place again): an asset holding that art holds the envelope.
    let enveloped: std::collections::HashMap<NodeId, NodeId> =
        typed.iter().filter_map(|(_, id, back)| back.last().map(|art| (art.id, *id))).collect();
    // Each live envelope of type's place among the envelopes of type, by its id.
    let places: Vec<(NodeId, usize)> = typed.iter().map(|(place, id, _)| (*id, *place)).collect();
    // The live envelopes and what takes the place of each again, when the layers with them don't
    // draw as the page, with the note that says so. The art of an envelope without type takes its id
    // too, which the XML ids and the assets name.
    let envelopes_drawn: Vec<(NodeId, Vec<Node>, &str)> = envelopes_drawn
        .into_iter()
        .map(|(id, art)| (id, vec![Node { id, ..art }], ai::ENVELOPE_DRAWN))
        .chain(typed.into_iter().map(|(_, id, nodes)| (id, nodes, ai::ENVELOPE_TYPE_DRAWN)))
        .collect();
    if empty > 0 {
        notes.push(format!("{empty} {}", if frame.is_some() { TEXT_LEFT_OUT } else { TYPE_LEFT_OUT }));
    }
    if short > 0 {
        notes.push(format!("{short} {PAGE_TYPE_WITHOUT_OUTLINES}"));
    }
    if as_outlines > 0 {
        notes.push(format!("{as_outlines} {PAGE_TYPE_AS_OUTLINES}"));
    }
    notes.extend(shown_art_note(&doc, left_out_kinds)?);
    notes.extend(hidden_art_note(hidden_unread));
    match frame {
        Some(frame) => {
            let documents = placed_pages.iter().map(|p| p.id).chain(placed_eps.iter().map(|p| p.id)).collect();
            take_page_pictures(&mut doc, &frame, &mut pictures_taken, &mut placed_elsewhere, &documents, &mut notes);
            let mut view = PageView::new(&frame).with_flowed_paths(flowed_paths).with_reflow(reflow);
            restyled.extend(instance_boxes(&doc, &restyled_instances, frame.non_printing));
            view.restyled(&restyled, frame.rect);
            view.outlined(&page_type_outlined.areas, frame.rect);
            // The placed files' other placement starts from the layers as read: which text the page
            // doesn't draw is weighed again with the images there, since an image that covered a
            // text object at the first placement may not cover it at the other.
            let other = elsewhere(&doc, &placed_elsewhere);
            let unseen = prune_unseen(&frame, &mut view, &mut doc, reflow);
            let unseen_note = |n: usize| (n > 0).then(|| format!("{n} {UNSEEN_TEXT}"));
            match compare(&frame, &mut view, &doc, reflow) {
                // Placed files at the other point their data gives, where that draws closer to the
                // page: a small image in the wrong place differs too little to fail. Each is weighed in
                // the colors that it passes the page check in.
                Ok(note) => {
                    let closer = other.and_then(|mut other| {
                        let unseen = prune_unseen(&frame, &mut view, &mut other, reflow);
                        let note = compare(&frame, &mut view, &other, reflow).ok()?;
                        let closer = view.difference_on_every_page(&other, frame.rect, reflow).any
                            < view.difference_on_every_page(&doc, frame.rect, reflow).any;
                        closer.then_some((other, unseen, note))
                    });
                    match closer {
                        Some((other, unseen, note)) => {
                            doc = *other;
                            notes.extend(unseen_note(unseen).into_iter().chain(note));
                        }
                        None => notes.extend(unseen_note(unseen).into_iter().chain(note)),
                    }
                }
                // Placed files at the other point their data gives, where that draws as the page.
                Err(why) => match other.map(|mut other| {
                    let unseen = prune_unseen(&frame, &mut view, &mut other, reflow);
                    (compare(&frame, &mut view, &other, reflow), other, unseen)
                }) {
                    Some((Ok(note), other, unseen)) => {
                        doc = *other;
                        notes.extend(unseen_note(unseen).into_iter().chain(note));
                    }
                    other => {
                        let why_other = other.as_ref().and_then(|(compared, ..)| compared.as_ref().err()).map(String::as_str);
                        let other = other.as_ref().map(|(_, other, unseen)| (&**other, *unseen));
                        let placed = &placed_elsewhere;
                        let layers = Placements { doc: &doc, unseen, other, placed, drawn: &envelopes_drawn, places: &places };
                        match drawn_or_trusted(&frame, &mut view, &layers, &notes, trust, (&why, why_other), reflow) {
                            Some((used, more, held)) => {
                                doc = *used;
                                *free = held.map(|held| free_places(&places, &held));
                                notes.extend(more);
                            }
                            // The objects that draw differently from the page come in as its art, from
                            // the placement that draws closer to it. The layers don't draw as the page:
                            // the envelopes of type it holds against them keep their drawn art and their
                            // type, hidden. Where no placement's differing objects can then come in as the
                            // page's art (an object whose type shows isn't replaced), every envelope of type
                            // keeps its drawn art, and that is tried again.
                            None => {
                                shown.extend(symbol_shown);
                                shown.extend(page_type_outlined.objects);
                                let found = keep_differing_typed(&frame, &mut view, &layers, &threaded_frames, &shown, reflow, free);
                                let Some((kept, unseen, kept_notes, typed)) = found else {
                                    *visual_mismatch = true;
                                    return Err(why);
                                };
                                doc = *kept;
                                // A placement that only had envelopes' drawn art put back holds no page art.
                                *page_inks |= kept_notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY));
                                let typed = typed.then(|| ai::ENVELOPE_TYPE_DRAWN.to_string()).filter(|n| !notes.contains(n));
                                notes.extend(typed.into_iter().chain(unseen_note(unseen)).chain(kept_notes));
                            }
                        }
                    }
                },
            }
        }
        None => unmark(&mut doc.layers, true, true, false, &mut vec![]),
    }
    let wrapped_as_live = typed_blends.wraps_as_live(&doc);
    let typed_blends = blends_left_waiting(typed_blends, &mut doc, &filled, &mut notes);
    doc.limit_depth_noting(&mut notes);
    // Before a graph variable binds a graph, which may be plain art after all, and before the document is
    // scaled: a graph's data keeps the file's units.
    ai::settle_label_styles(&mut doc, graph_labels, &mut notes);
    let redirected = [&text_looks, &retyped_ids, &looks_beside];
    let (skipped, bound) = bind_variables(&mut doc, &bindings, bindings_skipped, &xml_ids, &filled, redirected);
    settle_typed_blends(typed_blends, &mut doc, &filled, &mut notes);
    wrap_around_settled(wrapped_as_live, &mut doc, &mut notes)?;
    // The bindings of the key objects of a blend that keeps its drawn steps go with those objects.
    let gone = bound.iter().filter(|b| !is_bound(&doc, b)).count();
    notes.extend(ai::bindings_note(skipped + gone));
    settle_placed(&mut doc, &placed_elsewhere, &placed_pages, &placed_eps);
    notes.extend(plain_type_note(&doc, &type_left_plain, [&filled, &symbol_filled], &mask_type, &retyped_ids));
    // The graphic styles read from the file are drawn in its units too.
    let enlarged = if small.is_some() || (visible.is_none() && unit != 1.0) {
        let type_made = made.iter().chain(&mask_type.made).map(|(_, _, id)| *id).collect();
        scale_read_document(&mut doc, unit, styles_read, symbols_own_size, &type_made, &mut notes)
    } else {
        // Once more for the note: art the page chose instead may take more of the limit.
        note_unwrapped(relayout_stored(&mut doc), &mut notes);
        HashSet::new()
    };
    if let Some(texts) = texts {
        // The text objects made from the text document that the document still holds, with the
        // paragraphs each holds: type the page's art replaced, or an empty frame left out, links no
        // paragraph style.
        let at = doc.index_paths(made.iter().map(|(_, _, id)| *id));
        let shown = made.iter().filter_map(|(story, _, id)| {
            let NodeKind::Text(t) = &doc.node_at(at.get(id)?)?.kind else { return None };
            Some((*id, read.shown_text(*story, t)?))
        });
        let text_shown = shown.collect();
        let kept = made.iter().filter_map(|(story, frame, id)| {
            let NodeKind::Text(t) = &doc.node_at(at.get(id)?)?.kind else { return None };
            Some((*id, read.own_scale(*story, *frame)?, &**t))
        });
        // The opacity masks' type is made at the art's scale, as the layers' is.
        let in_masks = mask_type.in_masks(&doc, &read);
        let (large, as_read): (Vec<_>, Vec<_>) = kept.chain(in_masks).partition(|(id, ..)| enlarged.contains(id));
        // The symbols' type is made at their own scale and that of patterns' tiles without one, and the
        // styles are defined at the art's. On a large canvas VectorCraft wrote, whose symbols are at
        // their own size, the styles are in the units of the canvas whatever type in a symbol they set.
        let scale = crate::import::ate::art_scale(to_doc);
        let in_symbols = symbol_objects(&doc);
        let styles_of_symbols = !(symbols_own_size && canvas_scale != 1.0);
        let in_symbols = symbol_made.iter().filter(|_| styles_of_symbols).filter_map(|(story, frame, id)| {
            let NodeKind::Text(t) = &in_symbols.get(id)?.kind else { return None };
            Some((read.own_scale(*story, *frame)? * symbol_scale, &**t))
        });
        let in_tiles = tile_type.in_tiles(&doc, &read);
        let unscaled = in_symbols.chain(in_tiles.into_iter().map(|(_, own, t)| (own, t))).map(|(own, t)| (own / scale, t));
        let as_read: Vec<_> = as_read.into_iter().map(|(_, own, t)| (own, t)).chain(unscaled).collect();
        let large: Vec<_> = large.into_iter().map(|(_, own, t)| (own, t)).collect();
        let [character_scales, own_scales] = [true, false].map(|character| scales_of_styles(&as_read, &large, unit, character));
        let kept = [true, false].map(|character| styles_as_read(&as_read, &large, character));
        let unlinked = unlinked_scale(visible, small.as_deref(), unit);
        doc.char_styles = texts.character_style_defs(scale, &character_scales, &own_scales, unlinked, symbols_own_size, &mut notes).into();
        // A style's swatch link takes the room that the type left.
        texts.note_paints_left_out(&mut notes);
        doc.para_styles = texts.paragraph_style_defs(scale, &own_scales, &character_scales, unlinked, symbols_own_size, &mut notes).into();
        tidy_scaled_styles(&mut doc, unlinked, &kept);
        doc.text_shown = text_shown;
    }
    // Once the page has had its say (an envelope may get its drawn art and hidden type back), the
    // assets follow the live envelopes left, and their type. Other steps take objects out (a blank
    // point-type slot merged away, type the page doesn't draw, art the page replaces): an asset
    // keeps what is left of its art, or goes.
    assets_follow(&mut doc, &enveloped);
    assets_follow(&mut doc, &retyped_ids);
    doc.prune_assets();
    keep_copied_page_fonts(&mut doc, visible);
    page_fonts.prune_unused(&mut doc);
    doc.large_canvas |= canvas_scale != 1.0;
    // The page may have given the artboard after the reader centered the drawing area.
    doc.recenter_canvas();
    Ok((doc, notes))
}

/// The scales the text styles are defined at for the type in them ([`linked_own_scales`]), type given
/// with its own scale: `as_read` has the lengths of the data, and `large` took the scale `unit` of the
/// document into its lengths ([`enlarged_type`]), which decides over the other type of a style.
fn scales_of_styles(as_read: &[(f64, &TextObject)], large: &[(f64, &TextObject)], unit: f64, character: bool) -> HashMap<String, f64> {
    let mut scales = linked_own_scales(as_read.iter().copied(), character);
    scales.extend(linked_own_scales(large.iter().copied(), character).into_iter().map(|(name, own)| (name, own * unit)));
    scales
}

/// The names of the text styles (`character` or paragraph) that only type of `as_read` has, whose
/// lengths are not rounded, and no type of `large` ([`scales_of_styles`]). The Normal styles aren't
/// among them: they are at the document's size, whatever type is in them.
fn styles_as_read(as_read: &[(f64, &TextObject)], large: &[(f64, &TextObject)], character: bool) -> HashSet<String> {
    let names = |type_of: &[(f64, &TextObject)]| linked_own_scales(type_of.iter().copied(), character).into_keys().collect::<HashSet<_>>();
    let (mut kept, rounded) = (names(as_read), names(large));
    kept.retain(|name| !rounded.contains(name) && ![NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE].contains(&name.as_str()));
    kept
}

/// The text styles of `doc`, defined at `scale` ([`unlinked_scale`]), without the noise of the
/// multiplication in their lengths ([`tidy_style_lengths`]). Styles at the data's own size stay as
/// they were read, and so do the character and the paragraph styles named in `kept`
/// ([`styles_as_read`]), which match the lengths of their type.
fn tidy_scaled_styles(doc: &mut Document, scale: f64, [characters, paragraphs]: &[HashSet<String>; 2]) {
    if scale == 1.0 {
        return;
    }
    let char_styles = doc.char_styles.iter_mut().filter(|style| !characters.contains(&style.name));
    let para_styles = doc.para_styles.iter_mut().filter(|style| !paragraphs.contains(&style.name));
    for style in char_styles.chain(para_styles) {
        tidy_style_lengths(&mut style.attrs);
        tidy_style_lengths(&mut style.char_attrs);
    }
}

/// What the reader keeps beside the document that the steps of its blends need.
pub(crate) struct StepsRead<'a> {
    /// The steps as the file draws them ([`ai::Structure::drawn_steps`]).
    pub(crate) drawn: &'a ai::DrawnSteps,
    /// The placed files, by the id of the image of each: a step made from one shows the same file.
    pub(crate) pages: &'a mut Vec<ai::PlacedPage>,
    pub(crate) eps: &'a mut Vec<ai::PlacedEps>,
    /// See [`ai::Structure::placed_elsewhere`].
    pub(crate) elsewhere: &'a mut Vec<(NodeId, Affine)>,
}

impl StepsRead<'_> {
    /// Where the images of the included EPS files are in `doc` and in the drawn steps.
    fn eps_places(&self, doc: &Document) -> std::collections::HashMap<NodeId, Affine> {
        image_places(doc.layers.iter().chain(self.drawn.objects()), &self.eps.iter().map(|eps| eps.id).collect())
    }

    /// The copies `copies` in `doc` ([`ai::StepRoom::copies`]) of the images of placed files are of those
    /// files too. An included EPS file is where its image is: `before` has where the images were
    /// ([`Self::eps_places`]), and Align to Path can have turned a key about its center. A copy whose image
    /// has no size stays a linked image.
    fn follow(&mut self, doc: &Document, before: &std::collections::HashMap<NodeId, Affine>, copies: &[(NodeId, NodeId)]) {
        let pages = ai::for_copies(copies, &self.pages.iter().map(|page| (page.id, *page)).collect());
        self.pages.extend(pages.into_iter().map(|(id, page)| ai::PlacedPage { id, ..page }));
        let moves = ai::for_copies(copies, &self.elsewhere.iter().copied().collect());
        if self.elsewhere.len().saturating_add(moves.len()) <= ai::MAX_PLACED_ELSEWHERE {
            self.elsewhere.extend(moves);
        } else {
            // Without room for every step, no image of a blend with such steps has another place: a blend
            // with only some of its images there would be drawn in both.
            let in_blends = beside_copies(&doc.layers, copies);
            self.elsewhere.retain(|(id, _)| !in_blends.contains(id));
        }
        if before.is_empty() {
            return;
        }
        let copied = ai::for_copies(copies, &self.eps.iter().enumerate().map(|(i, eps)| (eps.id, i)).collect());
        let now = image_places(doc.layers.iter(), &before.keys().copied().chain(copied.iter().map(|(id, _)| *id)).collect());
        let place = |eps: &ai::PlacedEps, id: NodeId| {
            let (was, is) = (before.get(&eps.id)?, now.get(&id)?);
            let xf = if was == is { eps.placed.xf } else { *is * was.inverse() * eps.placed.xf };
            (xf.is_finite() && xf.determinant() != 0.0).then_some(xf)
        };
        let mut steps = vec![];
        for (id, i) in copied {
            if let Some(eps) = self.eps.get(i)
                && let Some(xf) = place(eps, id)
            {
                steps.push(ai::PlacedEps { id, placed: PlacedDocument { xf, ..eps.placed.clone() }, blob: eps.blob.clone() });
            }
        }
        for eps in self.eps.iter_mut() {
            eps.placed.xf = place(eps, eps.id).unwrap_or(eps.placed.xf);
        }
        self.eps.extend(steps);
    }
}

/// The objects of `art` in a group that has one of the copies `copies` ([`ai::StepRoom::copies`]) as a
/// member: the keys and steps of the blends that make steps of their own, with all that is in them.
fn beside_copies(art: &[Arc<Node>], copies: &[(NodeId, NodeId)]) -> std::collections::HashSet<NodeId> {
    let copies: std::collections::HashSet<NodeId> = copies.iter().map(|(_, id)| *id).collect();
    let mut beside = std::collections::HashSet::new();
    for n in art {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            if !beside.contains(&n.id) && n.children().into_iter().flatten().any(|c| copies.contains(&c.id)) {
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
                    beside.insert(n.id);
                });
            }
        });
    }
    beside
}

/// The transforms of the images `ids` in `art`, opacity masks included.
fn image_places<'a>(art: impl Iterator<Item = &'a Arc<Node>>, ids: &std::collections::HashSet<NodeId>) -> std::collections::HashMap<NodeId, Affine> {
    let mut places = std::collections::HashMap::new();
    if ids.is_empty() {
        return places;
    }
    for n in art {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            if let NodeKind::Image(im) = &n.kind
                && ids.contains(&n.id)
            {
                places.insert(n.id, im.xf);
            }
        });
    }
    places
}

/// Ready the blends of `doc`'s layers, and unless `own_size` of its symbols, which are to be drawn
/// `k` times as large once they are built ([`scale_read_document`]): the live ones that would then
/// make another number of steps are their drawn steps ([`StepsRead::drawn`]) again, with a note, and
/// those that wait for their type are held to the same. The steps a blend makes itself in their place
/// have the graphic styles and the placed files that its keys have.
/// So are the live ones of the art `waiting` ([`waiting_art`]), which goes into the layers later and is
/// drawn as large with them; the note is given whether or not it does, as the reader gives it for the
/// blends of such art. That art is held to the depth caps with the layers, once it is in them.
/// The reader brings a document with symbols within the depth caps before it is compared with the
/// page, and steps that come back can nest deeper than the key objects they replace and hold
/// instances those don't, so such a document is brought within them again
/// ([`Document::limit_depth_noting`]). `own_size` is as in [`scale_read_document`].
pub(crate) fn ready_blends<'a>(
    doc: &mut Document,
    typed: &mut ai::TypedBlends,
    waiting: impl Iterator<Item = &'a mut Node>,
    mut steps: StepsRead,
    k: f64,
    own_size: bool,
    notes: &mut Vec<String>,
) {
    if k == 1.0 {
        return;
    }
    typed.drawn_at(k);
    if steps.drawn.is_empty() {
        return;
    }
    // The waiting art is with the layers meanwhile, so its steps get their styles and placed files too.
    let mut waiting: Vec<&mut Node> = waiting.collect();
    let layers = doc.layers.len();
    doc.layers.extend(waiting.iter_mut().map(|n| {
        let empty = Node::group(n.id, vec![]);
        Arc::new(std::mem::replace(&mut **n, empty))
    }));
    let back = put_steps_back(doc, &mut steps, k, own_size);
    for (n, art) in waiting.into_iter().zip(doc.layers.split_off(layers)) {
        *n = Arc::unwrap_or_clone(art);
    }
    doc.drop_lookup_cache();
    if !back {
        return;
    }
    if !notes.iter().any(|n| n == ai::BLEND_DRAWN) {
        notes.push(ai::BLEND_DRAWN.to_string());
    }
    if !doc.symbols.is_empty() {
        let mut limited = vec![];
        doc.limit_depth_noting(&mut limited);
        limited.retain(|n| !notes.contains(n));
        notes.append(&mut limited);
    }
}

/// The blends of `doc`'s layers, and unless `own_size` of its symbols, that would make another number of
/// steps `k` times as large are their steps again ([`ready_blends`]), with the graphic styles and the
/// placed files that their keys have. Is there one?
fn put_steps_back(doc: &mut Document, steps: &mut StepsRead, k: f64, own_size: bool) -> bool {
    // A blend in a key can leave with its own keys, so what the keys have is looked up first.
    let (linked, places) = (ai::linked_styles(doc, steps.drawn.objects()), steps.eps_places(doc));
    let mut room = ai::StepRoom::default();
    let mut layers = std::mem::take(&mut doc.layers);
    let mut back = steps.drawn.put_back(&mut layers, k, own_size, &mut room, &mut |n| reid_page_art(doc, n));
    doc.layers = layers;
    if !own_size {
        back |= put_back_in_symbols(doc, steps.drawn, k, &mut room);
    }
    if back {
        ai::link_copies(doc, room.copies(), &linked);
        steps.follow(doc, &places, room.copies());
    }
    back
}

/// The blends of `doc`'s symbols that would make another number of steps `k` times as large are their
/// steps `drawn` again ([`ai::DrawnSteps::put_back`], laying out as many objects as there is `room` for). Is
/// there one?
pub(crate) fn put_back_in_symbols(doc: &mut Document, drawn: &ai::DrawnSteps, k: f64, room: &mut ai::StepRoom) -> bool {
    let mut symbols = std::mem::take(&mut doc.symbols);
    let back = drawn.put_back(symbols.iter_mut().map(|s| &mut s.art), k, false, room, &mut |n| reid_page_art(doc, n));
    doc.symbols = symbols;
    back
}

/// The art read with the layers that is outside them until it is known which of two takes its place
/// there: that of `warped` ([`ai::WarpedType::waiting_art`]), and the drawn art of the live envelopes
/// ([`ai::Structure::envelopes_drawn`]).
pub(crate) fn waiting_art<'a>(warped: &'a mut ai::WarpedType, envelopes_drawn: &'a mut [(NodeId, Node)]) -> impl Iterator<Item = &'a mut Node> {
    warped.waiting_art().chain(envelopes_drawn.iter_mut().map(|(_, art)| art))
}

/// The one object that the part `part` of a blend became: the text object of a text slot, unless it
/// became several or that text object with others, or the part itself.
fn object_of(part: NodeId, filled: &std::collections::HashMap<NodeId, Filled>) -> Option<NodeId> {
    match filled.get(&part) {
        Some(f) if f.text != f.objects => None,
        Some(f) => <[NodeId; 1]>::try_from(f.text.as_slice()).ok().map(|[one]| one),
        None => Some(part),
    }
}

/// Make the blends of type of `doc` live where they come out as their drawn steps
/// ([`ai::TypedBlends::settle`]), which are what was compared with the page, with a note when
/// one keeps its steps. A key object that is a text slot is the one text object the slot became.
fn settle_typed_blends(blends: ai::TypedBlends, doc: &mut Document, filled: &std::collections::HashMap<NodeId, Filled>, notes: &mut Vec<String>) {
    if blends.settle(doc, |part| object_of(part, filled)) > 0 && !notes.iter().any(|n| n == ai::BLEND_DRAWN) {
        notes.push(ai::BLEND_DRAWN.to_string());
    }
}

/// Once the blends have settled, lay out the area type that wrapped around their drawn steps as around
/// live blends (`wrapped_as_live`, [`ai::TypedBlends::wraps_as_live`]) around what they became. Fails as
/// [`resolve_text_wrap`] does, for the outlines of the drawn steps that stay.
fn wrap_around_settled(wrapped_as_live: bool, doc: &mut Document, notes: &mut Vec<String>) -> Result<(), String> {
    if wrapped_as_live {
        note_unwrapped(resolve_text_wrap(doc)?, notes);
    }
    Ok(())
}

/// [`resolve_text_wrap`] with the drawn steps of the blends that wait as the live blends they are to
/// become ([`ai::TypedBlends::wrap_as_live`]), so that type is laid out the same around blends of paths,
/// which are live by then, and blends of type. Blends in layers that are too deep keep their drawn
/// steps.
fn resolve_wrap_around_blends(
    blends: &ai::TypedBlends,
    filled: &std::collections::HashMap<NodeId, Filled>,
    doc: &mut Document,
    bindings: &[ai::BindingRef],
    ids: &HashMap<String, Option<NodeId>>,
    [text_looks, looks_beside]: [&HashMap<NodeId, NodeId>; 2],
) -> Result<bool, String> {
    if has_wraps(doc) && !blends.is_empty() && !doc.layers_too_deep() {
        let (_, bound) = variable_binding_targets(doc, bindings, ids, filled, [text_looks, &HashMap::new(), looks_beside]);
        blends.wrap_as_live(doc, bound.into_iter().flat_map(|(targets, _)| targets), |part| object_of(part, filled));
    }
    resolve_text_wrap(doc)
}

/// The stories that flow from a frame that only a blend's key object holds into a later frame outside
/// the keys: once the key objects are gone, the frames left no longer show what they do in the file.
/// `left` has the frames of the key objects that are gone already ([`Structure::frames_of_left_keys`])
/// and those in the opacity masks of the others ([`mask_frames`]).
fn stories_broken_by_keys(infos: &[SlotInfo], left: &[(u32, usize)]) -> BTreeSet<u32> {
    let frames = |key: bool| infos.iter().filter(move |i| i.key == key).filter_map(|i| Some((i.story?, i.frame)));
    let others: BTreeSet<(u32, usize)> = frames(false).collect();
    let breaks = |at: &(u32, usize)| !others.contains(at) && others.range(*at..=(at.0, usize::MAX)).next().is_some();
    frames(true).chain(left.iter().copied()).filter(breaks).map(|(story, _)| story).collect()
}

/// Take the story out of each of `infos` that is a later frame of one of the stories `broken`
/// ([`stories_broken_by_keys`]): the first frame holds a story's type, and the frames left don't flow it
/// as the file does. The type of the later frames is the page's. A story that draws nothing
/// ([`Story::draws_nothing`]) has none.
fn leave_later_frames(infos: &[SlotInfo], broken: &BTreeSet<u32>, stories: &mut [Option<Arc<Story>>]) {
    for (info, story) in infos.iter().zip(stories) {
        let later = info.frame > 0 && info.story.is_some_and(|s| broken.contains(&s));
        story.take_if(|s| later && !s.draws_nothing());
    }
}

/// Leave in `blends` only those whose key objects share no story with a text object of `doc` outside
/// the keys, by the text slots `infos`, and have no type in an opacity mask: the others keep their drawn
/// steps, and their slots go. A blend with threaded type in its keys never opens live, and its key
/// objects leave `doc`: they go before the layers are compared with the page, so that it is compared
/// with the type the story then has. Nor does a blend of type with a mask in its keys: they go before
/// the masks' type is made, so that theirs is neither counted nor noted.
fn blends_sharing_no_story(blends: &mut ai::TypedBlends, doc: &mut Document, infos: &mut Vec<SlotInfo>, notes: &mut Vec<String>) {
    let others: BTreeSet<u32> = infos.iter().filter(|i| !i.key).filter_map(|i| i.story).collect();
    let shared = infos.iter().filter(|i| i.key && i.story.is_some_and(|s| others.contains(&s))).map(|i| i.id);
    let mut slots: std::collections::HashSet<NodeId> = shared.collect();
    if !blends.is_empty() {
        slots.extend(blends.slots_where(doc, masks_hold_type));
    }
    let taken = blends.take_as_drawn(&slots);
    if taken.is_empty() {
        return;
    }
    let slots = taken.slots();
    settle_typed_blends(taken, doc, &std::collections::HashMap::new(), notes);
    infos.retain(|i| !slots.contains(&i.id));
}

/// The blends of type of `doc` that still wait once the text slots `infos` are held to the limits on
/// text objects and their text (`symbol_text` bytes of it in symbols, `shown` pieces of the page's
/// type). Where the slots of the blends' own key objects take them past a limit, the blends keep their
/// drawn steps and those slots go. An error when the other slots hold too much text.
fn slots_within_limits(
    blends: ai::TypedBlends,
    doc: &mut Document,
    infos: &mut Vec<SlotInfo>,
    read: &mut StoryReads,
    (symbol_text, shown): (usize, usize),
    notes: &mut Vec<String>,
) -> Result<ai::TypedBlends, String> {
    let mut too_much_text = |infos: &[SlotInfo]| read.size_of_all(infos).saturating_add(symbol_text) > MAX_TEXT;
    // Matching the page's type with the text objects stops past `MAX_PAIRS`, key objects counted: they
    // go only where the others are within it. Past `MAX_PLACE_PAIRS` the text can be refused.
    let pairs = |slots: usize| slots.saturating_mul(shown);
    let others = infos.iter().filter(|i| !i.key).count();
    let too_many = pairs(infos.len()) > MAX_PLACE_PAIRS || (pairs(infos.len()) > MAX_PAIRS && pairs(others) <= MAX_PAIRS);
    let blends = if infos.iter().any(|i| i.key) && (too_many || too_much_text(infos)) {
        settle_typed_blends(blends.left_as_drawn(), doc, &std::collections::HashMap::new(), notes);
        infos.retain(|i| !i.key);
        ai::TypedBlends::default()
    } else {
        blends
    };
    if too_much_text(infos) {
        return Err("it has too much text".into());
    }
    Ok(blends)
}

/// The blends of type of `doc` that still wait once it is about to be brought within the depth limit:
/// all of them, or none when its layers are too deep. Merging objects would leave a blend's own art, hidden,
/// among the art round it, so that art leaves first and the blends keep their drawn steps.
fn blends_left_waiting(
    blends: ai::TypedBlends,
    doc: &mut Document,
    filled: &std::collections::HashMap<NodeId, Filled>,
    notes: &mut Vec<String>,
) -> ai::TypedBlends {
    if blends.is_empty() || !doc.layers_too_deep() {
        return blends;
    }
    settle_typed_blends(blends.left_as_drawn(), doc, filled, notes);
    ai::TypedBlends::default()
}

/// The objects on the layers of `doc` that `ids` names, that the text slots `filled` became, or that a live
/// envelope holds in their place (`retyped`), by id. All of them are looked up in one walk of the layers.
fn objects_on_layers<'a, 'f>(
    doc: &'a Document,
    mut ids: HashSet<NodeId>,
    filled: impl Iterator<Item = &'f Filled>,
    retyped: &HashMap<NodeId, NodeId>,
) -> HashMap<NodeId, &'a Node> {
    for id in filled.flat_map(|f| f.objects.iter().chain(&f.text)) {
        ids.insert(*id);
        ids.extend(retyped.get(id));
    }
    let paths = doc.index_paths(ids);
    paths.into_iter().filter_map(|(id, path)| Some((id, doc.node_at(&path)?))).collect()
}

/// The note ([`ai::TYPE_STYLE_UNREAD`]) when `doc` holds type of `left`, which lost the drawing of its
/// art style, with nothing of the type its look showed beside it, whether as type or as the art drawn
/// for it. `layers` and `symbols` have what each text slot of the layers and of the symbols' art
/// became, `masks` what those in opacity masks did, and `retyped` the type a live envelope holds in
/// place of a text object.
fn plain_type_note(
    doc: &Document,
    left: &[ai::TypeLeftPlain],
    [layers, symbols]: [&std::collections::HashMap<NodeId, Filled>; 2],
    masks: &MaskType,
    retyped: &std::collections::HashMap<NodeId, NodeId>,
) -> Option<String> {
    if left.is_empty() {
        return None;
    }
    let in_symbols = symbol_objects(doc);
    let in_masks = masks.objects_with(left.iter().map(|t| t.slot), doc);
    let filled = |slot: &NodeId| layers.get(slot).or_else(|| symbols.get(slot)).or_else(|| masks.filled.get(slot));
    let slots = left.iter().flat_map(|t| std::iter::once(&t.slot).chain(&t.beside)).filter_map(|slot| layers.get(slot));
    let on_layers = objects_on_layers(doc, HashSet::new(), slots, retyped);
    let object = |id: &NodeId| in_symbols.get(id).or_else(|| in_masks.get(id)).or_else(|| on_layers.get(id)).copied();
    let type_of = |id: &NodeId| object(id).filter(|n| matches!(n.kind, NodeKind::Text(_)));
    let types = |f: &Filled| -> Vec<&Node> { f.text.iter().filter_map(|id| type_of(id).or_else(|| retyped.get(id).and_then(type_of))).collect() };
    let came_in = |slot: &NodeId| filled(slot).is_some_and(|f| !types(f).is_empty());
    // Anything left of the type beside a copy draws there, as other art in the look does: warped type
    // as its drawn look (under its own id), the page's type as outlines, or its painted frame alone.
    // The type and its frame, which may be a path beside it, are taken together: they draw there
    // unless all their paints are hidden or fully transparent.
    let drawn = |slot: &NodeId| {
        filled(slot).is_some_and(|f| {
            let objects = f.objects.iter().filter_map(object);
            objects.chain(types(f)).map(paint_shows).max().is_some_and(|shows| shows != Some(false))
        })
    };
    left.iter().any(|t| came_in(&t.slot) && !t.beside.iter().any(drawn)).then(|| ai::TYPE_STYLE_UNREAD.to_string())
}

/// Does a paint of `n` or of an object in it show? `None` when there is no paint at all, and
/// `Some(false)` when every fill and stroke is hidden or fully transparent, or in an object that is.
/// The paints of type are its object's, its frame's and its characters'. An object other than type, a
/// path, a compound path or a group shows. `n`'s own visibility and opacity don't count.
pub(super) fn paint_shows(n: &Node) -> Option<bool> {
    let shows = |a: &Appearance| a.items.iter().filter(|i| !i.paint().is_none()).map(|i| i.visible() && i.opacity() > 0.0).max();
    let inside = match (&n.kind, n.children()) {
        (NodeKind::Text(t), _) => {
            let characters = t.runs.iter().any(|r| !r.text.is_empty() && (!r.style.fill.is_none() || r.style.has_stroke()));
            characters.then_some(true).max(t.type_path_paint.as_deref().and_then(shows))
        }
        (NodeKind::Path { .. } | NodeKind::Compound { .. }, _) => None,
        (NodeKind::Group { .. }, Some(children)) => {
            children.iter().map(|c| if c.visible && c.opacity > 0.0 { paint_shows(c) } else { Some(false) }).max().flatten()
        }
        _ => Some(true),
    };
    shows(&n.appearance).max(inside)
}

/// The Asset Export assets holding a text object's slot hold what the slot became (`filled`): its
/// type, or the page's art for it.
fn assets_follow_slots(doc: &mut Document, filled: &std::collections::HashMap<NodeId, Filled>) {
    for a in &mut doc.assets {
        if !a.nodes.iter().any(|id| filled.contains_key(id)) {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        let nodes = a.nodes.iter().flat_map(|id| filled.get(id).map_or_else(|| vec![*id], |f| f.objects.clone()));
        a.nodes = nodes.filter(|id| seen.insert(*id)).collect();
    }
}

/// The Objects on Path groups of `doc` holding text slots hold what took each slot's place
/// (`filled`) instead. One whose slot was left empty, was removed, or became several objects, is a
/// plain group.
fn on_path_follows_slots(doc: &mut Document, filled: &std::collections::HashMap<NodeId, Filled>) {
    let mut groups = vec![];
    doc.walk(|n| {
        let Some(on_path) = n.extras().objects_on_path.as_deref() else { return };
        let children: std::collections::HashSet<NodeId> = n.children().into_iter().flatten().map(|c| c.id).collect();
        if on_path.members.iter().any(|m| filled.contains_key(&m.id) || !children.contains(&m.id)) {
            groups.push((n.id, children));
        }
    });
    for (id, children) in groups {
        let Some(mut extras) = doc.node_mut(id).map(Node::extras_mut) else { continue };
        let Some(on_path) = extras.objects_on_path.as_mut() else { continue };
        let one = on_path.members.iter_mut().all(|m| match filled.get(&m.id).map(|f| f.objects.as_slice()) {
            Some([one]) => {
                m.id = *one;
                true
            }
            Some(_) => false,
            None => children.contains(&m.id),
        });
        if !one {
            extras.objects_on_path = None;
        }
    }
}

/// The Asset Export assets holding an object another took the place of under an id of its own
/// (`retyped`, old id to new) hold that one instead, while it is in the document: the drawn art of
/// a live envelope of type, or a text object its type took the place of ([`settle_warped_type`]).
/// An envelope given its drawn art back holds them again.
fn assets_follow(doc: &mut Document, retyped: &std::collections::HashMap<NodeId, NodeId>) {
    let there = doc.index_paths(retyped.values().copied());
    let live: std::collections::HashMap<NodeId, NodeId> =
        retyped.iter().filter(|(_, new)| there.contains_key(new)).map(|(old, new)| (*old, *new)).collect();
    for a in &mut doc.assets {
        if !a.nodes.iter().any(|id| live.contains_key(id)) {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        let nodes = a.nodes.iter().map(|id| live.get(id).copied().unwrap_or(*id));
        a.nodes = nodes.filter(|id| seen.insert(*id)).collect();
    }
}

/// The linked images of `pages` and included `eps` still in `doc`, opacity-mask art and their copies
/// ([`placed_image`]) included, as placed documents of their page and box. PDF pages keep their previews,
/// and EPS files keep their included bytes. An object keeps its id, so the variables bound to the image
/// drive the placed document.
pub(in crate::import) fn placed_documents(doc: &mut Document, pages: &[ai::PlacedPage], eps: &[ai::PlacedEps]) {
    if pages.is_empty() && eps.is_empty() {
        return;
    }
    let pages: std::collections::HashMap<NodeId, ai::PlacedPage> = pages.iter().map(|p| (p.id, *p)).collect();
    let eps: std::collections::HashMap<NodeId, &ai::PlacedEps> = eps.iter().map(|p| (p.id, p)).collect();
    for layer in &mut doc.layers {
        to_placed_documents(Arc::make_mut(layer), &pages, &eps, &mut doc.images);
    }
}

/// [`placed_documents`] in `n` and everything in it.
fn to_placed_documents(
    n: &mut Node,
    pages: &std::collections::HashMap<NodeId, ai::PlacedPage>,
    eps: &std::collections::HashMap<NodeId, &ai::PlacedEps>,
    images: &mut std::collections::BTreeMap<String, vectorcraft_doc::ImageBlob>,
) {
    if let Some(eps) = placed_image(n, eps)
        && let NodeKind::Image(im) = &n.kind
        && im.link.is_some()
    {
        images.entry(eps.placed.key.clone()).or_insert_with(|| eps.blob.clone());
        n.kind = NodeKind::PlacedDocument(Box::new(eps.placed.clone()));
    }
    // A box too small to take the image's pixels to (its transform not finite) keeps the linked image.
    if let Some(page) = placed_image(n, pages)
        && let NodeKind::Image(im) = &n.kind
        && let Some(link) = &im.link
        && let (width, height) = page.size
        && let xf = im.xf * Affine::scale_non_uniform(f64::from(im.width) / width, f64::from(im.height) / height)
        && xf.as_coeffs().iter().all(|v| v.is_finite())
        && xf.determinant().abs() > 1e-12
    {
        let link = vectorcraft_doc::LinkInfo { page: Some(page.page), ..link.clone() };
        let placed = PlacedDocument {
            link,
            key: im.key.clone(),
            bounding: page.bounding,
            page_box: page.page_box,
            width,
            height,
            xf,
            placement: im.placement,
        };
        n.kind = NodeKind::PlacedDocument(Box::new(placed));
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        to_placed_documents(Arc::make_mut(&mut m.art), pages, eps, images);
    }
    for c in n.children_mut().into_iter().flatten() {
        to_placed_documents(Arc::make_mut(c), pages, eps, images);
    }
}

/// Bind the objects of `doc` to the variables of its library that `bindings` binds them to, each
/// object named by its XML id (`ids`: the object read with that id, or what `filled` made of a text
/// object's slot: for a visibility variable every object that took the slot's place, for a text
/// variable the one text object among them). `redirected` sends each kind elsewhere in one case. A
/// visibility variable binds a styled text object's group with its look (the first map, by slot) in
/// place of the type: the group is what is hidden or shown. A text variable binds, where that
/// hidden text object went for a live envelope's type, the type in the envelope's contents (the
/// second map). The two don't meet on one slot: a slot bound to a visibility variable doesn't open
/// as a live envelope's type ([`settle_warped_type`]). A visibility variable also binds the look beside
/// a text object that shares no group with it (the third map, by slot). An object is bound when it is
/// of the variable's kind: type for a text variable, a linked file for an image variable, a graph that
/// came in with its data for a graph variable, any object or layer for a visibility variable.
/// Locked and hidden objects, objects in locked or hidden layers and groups, and objects on locked
/// artboards keep their bindings. Variables of unknown kind bind nothing. Returns how many bindings
/// weren't made, with `skipped` more that the reader left out, and those that `doc` holds: the
/// objects each binds, and its variable.
fn bind_variables<'a>(
    doc: &mut Document,
    bindings: &'a [ai::BindingRef],
    skipped: usize,
    ids: &std::collections::HashMap<String, Option<NodeId>>,
    filled: &std::collections::HashMap<NodeId, Filled>,
    redirected: [&std::collections::HashMap<NodeId, NodeId>; 3],
) -> (usize, Vec<(Vec<NodeId>, &'a str)>) {
    let (unmatched, mut bound) = variable_binding_targets(doc, bindings, ids, filled, redirected);
    for (targets, variable) in &bound {
        for id in targets {
            doc.variables.bind(*id, variable);
        }
    }
    bound.retain(|b| is_bound(doc, b));
    (skipped + unmatched, bound)
}

/// Select the objects that each variable binds in the document as it stands.
fn variable_binding_targets<'a>(
    doc: &Document,
    bindings: &'a [ai::BindingRef],
    ids: &HashMap<String, Option<NodeId>>,
    filled: &HashMap<NodeId, Filled>,
    [text_looks, retyped, looks_beside]: [&HashMap<NodeId, NodeId>; 3],
) -> (usize, Vec<(Vec<NodeId>, &'a str)>) {
    let mut skipped = 0;
    let mut bound = vec![];
    let target_of = |b: &ai::BindingRef| b.target.as_ref().and_then(|t| ids.get(t).copied().flatten());
    let mut named: HashSet<NodeId> = bindings.iter().filter_map(target_of).collect();
    let mut looks: Vec<NodeId> = named.iter().filter_map(|id| text_looks.get(id).copied()).collect();
    // The look beside is found by the slot or by the look that takes the slot's place.
    looks.extend(named.iter().chain(&looks).filter_map(|id| looks_beside.get(id).copied()).collect::<Vec<_>>());
    named.extend(looks);
    let slots: Vec<&Filled> = named.iter().filter_map(|id| filled.get(id)).collect();
    let objects = objects_on_layers(doc, named, slots.into_iter(), retyped);
    for b in bindings {
        let kind = doc.variables.variable(&b.variable).map(|v| v.kind);
        let target = target_of(b);
        let target = match kind {
            Some(VariableKind::Visibility) => target.map(|id| text_looks.get(&id).copied().unwrap_or(id)),
            _ => target,
        };
        let targets = match (target, kind) {
            (Some(id), Some(kind)) => match filled.get(&id) {
                Some(f) if kind == VariableKind::Visibility => f.objects.clone(),
                Some(f) => match f.text.as_slice() {
                    [one] => vec![retyped.get(one).copied().filter(|id| objects.contains_key(id)).unwrap_or(*one)],
                    _ => vec![],
                },
                None => vec![id],
            },
            _ => vec![],
        };
        // Those still in the document: a part of a slot can have been taken out since.
        let beside = target.filter(|_| kind == Some(VariableKind::Visibility)).and_then(|id| looks_beside.get(&id).copied());
        let targets: Vec<NodeId> = targets.into_iter().chain(beside).filter(|id| objects.contains_key(id)).collect();
        let fits = |id: &NodeId| {
            objects.get(id).is_some_and(|n| match (kind, &n.kind) {
                (Some(VariableKind::Visibility), _) => true,
                (Some(VariableKind::Text), NodeKind::Text(_)) => true,
                (Some(VariableKind::Image), NodeKind::Image(im)) => im.link.is_some(),
                (Some(VariableKind::Image), NodeKind::PlacedDocument(_)) => true,
                (Some(VariableKind::Graph), _) => n.extras().graph.is_some(),
                _ => false,
            })
        };
        if !targets.is_empty() && targets.iter().all(fits) {
            bound.push((targets, b.variable.as_str()));
        } else {
            skipped += 1;
        }
    }
    (skipped, bound)
}

/// Does `doc` bind each of these objects to this variable?
fn is_bound(doc: &Document, (targets, variable): &(Vec<NodeId>, &str)) -> bool {
    targets.iter().all(|id| doc.variables.bindings.get(id).is_some_and(|names| names.contains(*variable)))
}

/// The objects of `doc`, text object slots among them, that `bindings` binds to a variable of
/// `kind`, each named by its XML id (`ids`).
fn bound_slots(
    doc: &Document,
    bindings: &[ai::BindingRef],
    ids: &std::collections::HashMap<String, Option<NodeId>>,
    kind: VariableKind,
) -> BTreeSet<NodeId> {
    bindings
        .iter()
        .filter(|b| doc.variables.variable(&b.variable).is_some_and(|v| v.kind == kind))
        .filter_map(|b| b.target.as_ref().and_then(|t| ids.get(t).copied().flatten()))
        .collect()
}

/// By the ids of text slots: what each slot of the layers became, what each slot in the art of the
/// opacity masks became, and the group of each slot's type and its look.
type SlotMaps<'a> =
    (&'a std::collections::HashMap<NodeId, Filled>, &'a std::collections::HashMap<NodeId, Filled>, &'a std::collections::HashMap<NodeId, NodeId>);

/// Warped type stays type where its live warp draws as its look, where a text variable binds it
/// (`bound_text`, by slot), and in the frames of threaded type (`threaded`). Elsewhere the look takes
/// its place, and one note says how many did. The comparisons with the page leave out the boxes in
/// `restyled`. Type in opacity masks is settled too, warped or with dashes aligned to corners, that in
/// the masks of `drawn`, the drawn art kept aside for live envelopes, included. No variable binds type in
/// a mask ([`bind_variables`]), so none keeps it type. Type whose look
/// can't take its place stays type, with a note ([`ai::WARPED_TYPE_KEPT`]). The other objects in
/// opacity masks that were read with their appearance keep it within what the type leaves of each
/// page's share, and come in as their drawn looks past it, with a note
/// ([`ai::MASKED_LOOKS_DRAWN`]). Fails as
/// [`resolve_text_wrap`] does when the looks give the wrap shapes too many anchors. Before that,
/// the envelopes of type open live where they draw as their drawn art, with the type of their text
/// slots (made type, one text object for the slot, not threaded, bound to no visibility variable,
/// `bound_visible`, and no wrap object); the others keep their drawn art, with a note. A text variable
/// doesn't keep the drawn art: it binds the type in the live envelope ([`bind_variables`]).
/// Returns what the envelopes of type did: each live one's place among them (in the order they were
/// read) and id, with what takes its place again (its hidden
/// type, then its drawn art), and each hidden text object a live one's type took the place of, with
/// the id of that type. Type with dashes aligned to corners or an Art brush opens with its style live
/// in place of its drawn look where it draws as that look; `grouped` has the group of each such look
/// and its type, by the type's slot, and the slots of the type that took its group's place are returned too.
fn settle_warped_type(
    mut warped: ai::WarpedType,
    doc: &mut Document,
    drawn: &mut [(NodeId, Node)],
    (filled, in_masks, grouped): SlotMaps<'_>,
    [threaded, bound_text, bound_visible]: [&BTreeSet<NodeId>; 3],
    restyled: &mut Vec<Rect>,
    notes: &mut Vec<String>,
) -> Result<ai::TypedSettled, String> {
    let one_text = |f: &Filled| match f.text.as_slice() {
        &[one] => Some(one),
        _ => None,
    };
    let made_type = |slot| filled.get(&slot).and_then(one_text);
    // The text object a slot became, and the one object that is all of it: a group where the text
    // object's painted frame is a path of its own ([`place_frame_paint`]).
    let made = |slot| {
        let f = in_masks.get(&slot).or_else(|| filled.get(&slot).filter(|_| !bound_text.contains(&slot)))?;
        let text = one_text(f)?;
        Some((text, if let &[whole] = f.objects.as_slice() { whole } else { text }))
    };
    // An envelope's type: the one text object a slot became (hidden, with nothing else), named as
    // the slot (made type is no longer weighed against the page: the envelope draws it). The live
    // envelope's type takes the place of that hidden text object with an id of its own: a text
    // variable bound to the hidden one binds the type in the envelope instead ([`bind_variables`]).
    // A visibility variable would show and hide only the type in the envelope, not the envelope, so
    // a slot bound to one keeps its type hidden, and the drawn art stays.
    let type_of = |doc: &Document, slot: NodeId| {
        if bound_visible.contains(&slot) {
            return None;
        }
        let id = made_type(slot).filter(|id| !threaded.contains(id) && filled.get(&slot).is_some_and(|f| f.objects == [*id]))?;
        let mut text = doc.node(id).filter(|n| matches!(n.kind, NodeKind::Text(_)) && n.extras().wrap.is_none())?.clone();
        if let Some(name) = text.name.as_deref().and_then(|n| n.strip_prefix(MADE)) {
            text.name = (!name.is_empty()).then(|| name.to_string());
        }
        Some((id, text))
    };
    let mut typed = warped.settle_envelopes(doc, type_of);
    if !typed.kept.is_empty() && !notes.iter().any(|n| n == ai::ENVELOPE_TYPE_DRAWN) {
        notes.push(ai::ENVELOPE_TYPE_DRAWN.into());
    }
    // Art kept aside is as deep as the envelope it can take the place of.
    let envelopes = drawn.iter().map(|(id, _)| *id).chain(typed.put_back.iter().map(|(_, id, _)| *id));
    let depths: std::collections::HashMap<NodeId, usize> = doc.index_paths(envelopes).into_iter().map(|(id, at)| (id, at.len())).collect();
    // One that isn't in the layers itself (in a mask's art, say) counts as an object of a layer.
    let depth = |id: &NodeId| depths.get(id).copied().unwrap_or(2);
    let of_type = typed.put_back.iter_mut().flat_map(|(_, id, nodes)| nodes.iter_mut().map(move |n| (*id, n)));
    let mut aside: Vec<(usize, &mut Node)> = drawn.iter_mut().map(|(id, n)| (*id, n)).chain(of_type).map(|(id, n)| (depth(&id), n)).collect();
    // Warped type comes first: in masks both take from the same share of each page.
    let (replaced, kept) = warped.settle_with(doc, &mut aside, made, threaded, restyled);
    if kept > 0 {
        notes.push(format!("{}: {kept}", ai::WARPED_TYPE_KEPT));
    }
    let made_alone = |slot| in_masks.get(&slot).or_else(|| filled.get(&slot)).and_then(only_text);
    let dashed = warped.settle_dashed(doc, &mut aside, made_alone, grouped, threaded, restyled);
    for id in &dashed.live {
        // Like other type with an art style, it isn't weighed against the page.
        if let Some(text) = doc.node_mut(*id)
            && let Some(name) = text.name.as_deref().and_then(|n| n.strip_prefix(MADE))
        {
            text.name = (!name.is_empty()).then(|| name.to_string());
        }
    }
    // The other objects in masks take what the envelopes and the type leave of each page's share.
    let looks = warped.settle_masked(doc, &mut aside);
    typed.ungrouped = dashed.ungrouped;
    if replaced > 0 {
        notes.push(format!("{}: {replaced}", ai::WARPED_TYPE_DRAWN));
    }
    if looks > 0 {
        notes.push(format!("{}: {looks}", ai::MASKED_LOOKS_DRAWN));
    }
    if replaced > 0 || looks > 0 || !dashed.live.is_empty() {
        note_unwrapped(resolve_text_wrap(doc)?, notes);
    }
    Ok(typed)
}

/// The text object that a slot became, where it became that object alone.
fn only_text(filled: &Filled) -> Option<NodeId> {
    match (filled.text.as_slice(), filled.objects.as_slice()) {
        ([text], [object]) if text == object => Some(*text),
        _ => None,
    }
}

/// Most work on the wrap shapes of a file's area type ([`vectorcraft_doc::text::wrap_work`]): the
/// anchors copied into them, and finding where the members of clipping paths overlap.
pub const MAX_WRAP_WORK: usize = vectorcraft_doc::text::MAX_WRAP_WORK;

/// [`relayout_wrapped`], or an error when the wrap shapes would hold more than [`MAX_WRAP_WORK`]
/// anchors. Then [`relayout_stored`], and whether that left some type as it was.
fn resolve_text_wrap(doc: &mut Document) -> Result<bool, String> {
    if has_wraps(doc) && vectorcraft_doc::text::wrap_work(doc) > MAX_WRAP_WORK {
        return Err("it has too many text objects".into());
    }
    relayout_wrapped(doc);
    Ok(relayout_stored(doc))
}

/// Lay out the area type in the art of `doc`'s opacity masks, symbols, graph designs and patterns
/// around the wrap objects in the same art, with the work that its layers leave of [`MAX_WRAP_WORK`]
/// ([`wrap_stored_art`]). Whether some of it is left without wrap because it takes more.
fn relayout_stored(doc: &mut Document) -> bool {
    if !any_wraps(doc) {
        return false;
    }
    // The layers of a file past the limit aren't read ([`resolve_text_wrap`]).
    let left = MAX_WRAP_WORK.checked_sub(vectorcraft_doc::text::wrap_work(doc));
    left.is_some_and(|left| wrap_stored_art(doc, left))
}

/// Adds the note on type left without wrap ([`relayout_stored`]) to `notes`, once.
fn note_unwrapped(left_out: bool, notes: &mut Vec<String>) {
    if left_out && !notes.iter().any(|n| n == TOO_MUCH_WRAPPED) {
        notes.push(TOO_MUCH_WRAPPED.into());
    }
}

/// Does an object of `doc` have text wrap options, or a text object wrap shapes?
fn has_wraps(doc: &Document) -> bool {
    let mut wraps = false;
    doc.walk(|n| wraps |= n.extras().wrap.is_some() || matches!(&n.kind, NodeKind::Text(t) if !t.wrap.is_empty()));
    wraps
}

/// Resolve the wrap shapes of the area type in `doc` that has wrap objects above it (see
/// [`vectorcraft_doc::text::resolve_wrap`]); the type whose shapes changed is laid out again.
/// Nothing is resolved when the shapes would hold more than [`MAX_WRAP_WORK`] anchors (such a
/// file isn't read from its layers: see [`resolve_text_wrap`]).
fn relayout_wrapped(doc: &mut Document) {
    if !has_wraps(doc) || vectorcraft_doc::text::wrap_work(doc) > MAX_WRAP_WORK {
        return;
    }
    for id in vectorcraft_doc::text::resolve_wrap(None, doc) {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            lay_out_again(t);
        }
    }
}

/// A visible page node, with its source order and subtree range.
struct PageArt {
    node: Arc<Node>,
    bounds: Rect,
    page: usize,
    end: usize,
    stateful_ancestor: bool,
}

impl PageArt {
    /// Is it inside `area` and not a clipping path?
    fn is_in(&self, area: Rect) -> bool {
        !matches!(self.node.kind, NodeKind::Path { clipping: true, .. }) && inside(self.bounds, area)
    }
}

const ART_MARGIN: f64 = 1.0;

pub(super) fn inside(art: Rect, bounds: Rect) -> bool {
    art.x0 >= bounds.x0 - ART_MARGIN && art.y0 >= bounds.y0 - ART_MARGIN && art.x1 <= bounds.x1 + ART_MARGIN && art.y1 <= bounds.y1 + ART_MARGIN
}

/// The index among `pages` of the page that has the page's object `object` (the nodes it came in as): the one
/// that drew it, which `art_pages` gives, or the one with most of it when that isn't known, the first for
/// what is on none.
fn page_of_object(object: &[Arc<Node>], pages: &[Rect], art_pages: Option<&ArtPages>) -> usize {
    let drawn_by = object.iter().find_map(|n| art_pages?.page_of(n)).filter(|page| *page < pages.len());
    drawn_by.unwrap_or_else(|| extent(object).map_or(0, |bounds| page_for(bounds, pages.iter().copied())))
}

/// Pick the page holding the most of a box. The first page wins a tie.
fn page_for(bounds: Rect, pages: impl IntoIterator<Item = Rect>) -> usize {
    let mut best = (0, 0.0);
    for (i, page) in pages.into_iter().enumerate() {
        let area = page.intersect(bounds).area().max(0.0);
        if area > best.1 {
            best = (i, area);
        }
    }
    best.0
}

/// Does the page leave out `node`: hidden, at 0% opacity, a layer it doesn't draw ([`on_page`]), or
/// a guide? `non_printing` as in [`Frame`] for a layer ([`non_printing_in`]).
pub(super) fn undrawn(node: &Node, non_printing: bool) -> bool {
    !node.visible || node.opacity <= 0.0 || !on_page(node, non_printing) || matches!(node.kind, NodeKind::Path { guide: true, .. })
}

/// The art in the group `node` that the page leaves out ([`undrawn`]), in groups and layers inside it
/// too: what goes under the group's drawn objects, and what goes over them. A layer between drawn
/// objects goes under them: the canvas shows a template layer, which would cover them. Art that
/// `node`, or a group or layer inside it, clips, fades, blends or masks comes in a group with that
/// look ([`look_of`]), one for each side it has art on. An object in a locked group or layer inside
/// `node` is locked itself, or by such a group around it. A clipping path isn't art. `non_printing`
/// as in [`Frame`] for a layer ([`non_printing_in`]).
fn undrawn_in(doc: &mut Document, node: &Node, non_printing: bool) -> [Vec<Arc<Node>>; 2] {
    struct Walk<'a> {
        doc: &'a mut Document,
        /// How many objects the page draws of the whole group, and of the part already walked.
        drawn: usize,
        passed: usize,
    }
    /// The art in a group or layer, `None` for another object.
    fn art_in(node: &Node) -> Option<impl Iterator<Item = &Arc<Node>>> {
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &node.kind else { return None };
        Some(children.iter().skip(usize::from(node.clips())).filter(|child| !child.is_clipping_path()))
    }
    fn count_drawn(node: &Node, non_printing: bool) -> usize {
        let Some(art) = art_in(node) else { return 1 };
        let non_printing = non_printing_in(node, non_printing);
        let mut drawn = 0;
        for child in art {
            #[cfg(test)]
            UNDRAWN_WALKED.with(|n| n.set(n.get() + 1));
            if !undrawn(child, non_printing) {
                drawn += count_drawn(child, non_printing);
            }
        }
        drawn
    }
    fn collect(node: &Node, non_printing: bool, locked: bool, walk: &mut Walk<'_>, sides: &mut [Vec<Arc<Node>>; 2]) {
        let Some(art) = art_in(node) else {
            walk.passed += 1;
            return;
        };
        let non_printing = non_printing_in(node, non_printing);
        let look = look_of(node);
        let mut held = [vec![], vec![]];
        let out = if look.is_some() { &mut held } else { &mut *sides };
        // The group with the look of `node` is locked for the art in it.
        let art_locked = locked && look.is_none();
        for child in art {
            #[cfg(test)]
            UNDRAWN_WALKED.with(|n| n.set(n.get() + 1));
            if undrawn(child, non_printing) {
                let mut art = Arc::clone(child);
                if art_locked && !art.locked {
                    Arc::make_mut(&mut art).locked = true;
                }
                let below = walk.passed == 0 || (art.is_layer() && walk.passed < walk.drawn);
                let [under, over] = &mut *out;
                if below { under.push(art) } else { over.push(art) }
            } else {
                collect(child, non_printing, art_locked || child.locked, walk, out);
            }
        }
        let Some(look) = look else { return };
        for (side, art) in sides.iter_mut().zip(held) {
            if !art.is_empty() {
                side.push(Arc::new(with_look(walk.doc, node, look.clone(), art, locked)));
            }
        }
    }
    let mut walk = Walk { drawn: count_drawn(node, non_printing), passed: 0, doc };
    let mut sides = [vec![], vec![]];
    collect(node, non_printing, false, &mut walk, &mut sides);
    sides
}

/// The bounds of what the page draws of `node`: the art in it that the page leaves out ([`undrawn_in`])
/// isn't in them. All of the object's bounds when the page leaves out the object itself or all of its art.
fn drawn_bounds(node: &Node, symbols: &SymbolBoxes<'_>, non_printing: bool) -> Option<Rect> {
    let whole = || node.visual_bounds_with(symbols);
    if undrawn(node, non_printing) {
        return whole();
    }
    let Some(drawn) = without_left_out(node, non_printing, false).filter(holds_drawn_art) else { return whole() };
    drawn.visual_bounds_with(symbols).or_else(whole)
}

/// Does the group or layer `node` hold an object other than its clipping path, or a clipping path
/// that draws on its own?
fn holds_drawn_art(node: &Node) -> bool {
    let clips = usize::from(node.clips());
    let draws = |(i, child): (usize, &Arc<Node>)| {
        let art = i >= clips && !child.is_clipping_path();
        art || (child.visible && child.opacity > 0.0 && vectorcraft_effects::clip_paints(child))
    };
    node.children().is_some_and(|children| children.iter().enumerate().any(draws))
}

/// Do the fills and strokes of a group or layer paint along its member `node`? They do at 0% opacity too,
/// but not along a hidden object, a layer the page doesn't draw, a guide, an image or a symbol instance.
fn takes_container_paint(node: &Node, non_printing: bool) -> bool {
    let unpainted = matches!(node.kind, NodeKind::Path { guide: true, .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. });
    node.visible && on_page(node, non_printing) && !unpainted
}

/// The group or layer `node` without the art in it that the page leaves out ([`undrawn_in`]), and without
/// the groups and layers in it that then hold no art. Members at 0% opacity stay where the fills and
/// strokes of `node`, or of a group or layer around it (`painted`), paint along them, and so does a clipping
/// group, whose region they paint. `None` when nothing is taken out, for a Shaper group whose bounds leave
/// its first member out by its place ([`Node::editing_children`]), or when the node's Crop Marks use the
/// bounds of all its members.
fn without_left_out(node: &Node, non_printing: bool, painted: bool) -> Option<Node> {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &node.kind else { return None };
    let draws_marks = |e: &vectorcraft_doc::Effect| e.visible && e.id == vectorcraft_effects::CROP_MARKS;
    if node.extras().shaper.is_some()
        || vectorcraft_effects::has_crop_marks(node)
        || node.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(draws_marks))
    {
        return None;
    }
    let non_printing = non_printing_in(node, non_printing);
    let clips = usize::from(node.clips());
    // The paint of a clipping group follows its clipping path, not its members.
    let painted = clips == 0 && (painted || node.appearance.paints_members());
    let mut changed = false;
    let mut kept: Vec<Arc<Node>> = Vec::with_capacity(children.len());
    for (i, child) in children.iter().enumerate() {
        let takes_paint = painted && takes_container_paint(child, non_printing);
        if i < clips || child.is_clipping_path() || (takes_paint && child.clips()) {
            kept.push(Arc::clone(child));
        } else if !takes_paint && undrawn(child, non_printing) {
            changed = true;
        } else if let Some(drawn) = without_left_out(child, non_printing, painted) {
            changed = true;
            kept.extend(holds_drawn_art(&drawn).then(|| Arc::new(drawn)));
        } else {
            kept.push(Arc::clone(child));
        }
    }
    if !changed {
        return None;
    }
    let mut drawn = Node::clone(node);
    *drawn.children_mut()? = kept;
    Some(drawn)
}

#[cfg(test)]
thread_local! {
    /// How many objects [`undrawn_in`] looked at on this thread, one looked at twice counted twice.
    static UNDRAWN_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An empty group that draws what is put in it as the group or layer `node` does: at its opacity,
/// with its blending and opacity mask. Its own fills and strokes are left out, since the page's art
/// has them, and so are its effects: a Transform, for one, scales about the center of all the art in
/// `node`. `None` when `node` has none of this and doesn't clip. [`with_look`] adds the clipping path.
fn look_of(node: &Node) -> Option<Node> {
    let mut look = Node::group(node.id, vec![]);
    look.opacity = node.opacity;
    look.blend = node.blend;
    look.isolate = node.isolate;
    look.knockout = node.knockout;
    look.knockout_shape = node.knockout_shape;
    if let Some(mask) = &node.extras().mask {
        look.extras_mut().mask = Some(mask.clone());
    }
    (node.clips() || page_node_has_drawing_state(&look)).then_some(look)
}

/// `art` in the group `look` made from `node` ([`look_of`]), clipped as `node` clips it. The group,
/// its clipping path and its mask's art get ids of their own: `node` can need two such groups.
fn with_look(doc: &mut Document, node: &Node, mut look: Node, mut art: Vec<Arc<Node>>, locked: bool) -> Node {
    look.id = doc.alloc_id();
    look.name = node.name.clone();
    look.locked = locked;
    if look.extras().mask.is_some()
        && let Some(mask) = &mut look.extras_mut().mask
    {
        mask.art = Arc::new(reid_page_art(doc, &mask.art));
    }
    let clip = node.clips();
    if clip && let Some(path) = node.children().and_then(|children| children.first()) {
        let mut path = doc.reid(path);
        unpaint(&mut path);
        art.insert(0, Arc::new(path));
    }
    look.kind = NodeKind::Group { children: art, clip };
    look
}

/// Take the paint of the clipping path `node` out and keep the shape it clips to: the page's art has
/// the fills and strokes it draws. Type in it is no longer marked as type to weigh against the page
/// ([`MADE`]).
fn unpaint(node: &mut Node) {
    use vectorcraft_color::Paint;
    for item in &mut node.appearance.items {
        *item.paint_mut() = Paint::None;
    }
    if node.extras().mask.is_some() || node.extras().wrap.is_some() {
        node.extras_mut().mask = None;
        node.extras_mut().wrap = None;
    }
    if let NodeKind::Text(text) = &mut node.kind {
        text.type_path_paint = None;
        for run in &mut text.runs {
            (run.style.fill, run.style.stroke) = (Paint::None, Paint::None);
        }
    }
    if let Some(name) = node.name.as_deref().and_then(|name| name.strip_prefix(MADE)) {
        node.name = (!name.is_empty()).then(|| name.to_string());
    }
    for child in node.children_mut().into_iter().flatten() {
        unpaint(Arc::make_mut(child));
    }
}

/// The bounds of the live objects that the page draws.
#[derive(Default)]
struct LiveArt {
    /// Those of each object without objects in it, and where the geometry effects of an object draw it or each of its
    /// copies ([`copy_bounds`]).
    objects: Vec<Rect>,
    /// Those of each object that the page can draw as several, each smaller than it: a symbol instance,
    /// type, a blend, an object with effects. What the effects draw has bounds of its own, and so has each of the copies.
    in_pieces: Vec<Rect>,
    /// How many copies have bounds of their own in both, the first place of each object not counted.
    copies: usize,
}

impl LiveArt {
    fn sort(&mut self) {
        self.objects.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    }

    /// The bounds in `objects`, which are sorted ([`Self::sort`]), whose left edge is in the width of `area`.
    fn starting_in(&self, area: Rect) -> &[Rect] {
        let start = self.objects.partition_point(|b| b.x0 < area.x0 - ART_MARGIN);
        let end = self.objects.partition_point(|b| b.x0 <= area.x1 + ART_MARGIN);
        &self.objects[start..end.max(start)]
    }

    /// Is a live object inside `area`?
    fn is_in(&self, area: Rect) -> bool {
        self.starting_in(area).iter().any(|b| inside(*b, area))
    }
}

/// Does `node` have effects that show, on itself or on one of its fills and strokes that shows?
fn has_effects(node: &Node) -> bool {
    shows_any(&node.appearance.effects) || has_item_effects(node)
}

/// Does a fill or stroke of `node` that shows have effects of its own that show?
fn has_item_effects(node: &Node) -> bool {
    node.appearance.items.iter().any(|item| item.visible() && shows_any(item.effects()))
}

/// Does one of `effects` show?
fn shows_any(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| e.visible)
}

/// `node` without its effects that draw nothing: those of a fill or stroke that paints nothing, and raster effects such as
/// a shadow on a path whose fills and strokes all paint nothing. An effect that paints without art stays
/// ([`vectorcraft_effects::paints_without_art`]). With `clear_shapes`, something around `node` uses the shape of its clear
/// paint ([`uses_clear_shapes`]), so the effects of a fill or stroke at 0% opacity stay too.
fn with_drawing_effects(node: &Node, clear_shapes: bool) -> Cow<'_, Node> {
    use vectorcraft_doc::{AppearanceItem, Effect, coverage::draws_color};
    use vectorcraft_effects::{draws_effects, is_raster, paints, paints_without_art};

    let instance = matches!(node.kind, NodeKind::SymbolInstance { .. });
    let draws = |item: &AppearanceItem| {
        // The art of a brush has colors of its own.
        let brushed = matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
        let shows = clear_shapes || (item.opacity() > 0.0 && (instance || brushed || draws_color(item.paint())));
        let painted = shows && (instance || paints(item));
        draws_effects(node, item) && (painted || item.effects().iter().any(paints_without_art))
    };
    let Appearance { items, effects, .. } = &*node.appearance;
    let mut drawn = Cow::Borrowed(node);
    for (at, item) in items.iter().enumerate() {
        if shows_any(item.effects()) && !draws(item) {
            drawn.to_mut().appearance.items[at].effects_mut().clear();
        }
    }
    let needs_art = |e: &Effect| !e.visible || (is_raster(&e.id) && !paints_without_art(e));
    let unpainted = matches!(node.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !items.iter().any(draws);
    if unpainted && shows_any(effects) && effects.iter().all(needs_art) {
        drawn.to_mut().appearance.effects.clear();
    }
    drawn
}

/// Does `node` use the shapes of the objects in it whose paint is clear? A knockout group or layer does, and so does an
/// object that paints, combines, reshapes or measures its members.
fn uses_clear_shapes(node: &Node) -> bool {
    let plain = matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && !node.is_compound_shape() && node.extras().shaper.is_none();
    !plain || node.knocks_out(false) || node.appearance.paints_members() || shows_any(&node.appearance.effects)
}

/// The most places of one object that get bounds of their own ([`copy_bounds`]).
const MAX_PLACES_BOUNDED: usize = 256;
/// The most copies of all live objects that get bounds of their own ([`LiveArt::copies`]).
const MAX_COPIES_BOUNDED: usize = 1 << 16;

/// The bounds of `node` at each place where its Transform effects draw it, without room for the images of its other
/// effects (`symbols` as in [`collect_live`]). `None` when an effect of it that shows draws more than such an image, when one
/// is on a fill or stroke, when there are more than `most` places, or when they can't be told apart
/// ([`vectorcraft_effects::transform_places`]).
fn copy_bounds(node: &Node, symbols: &SymbolBoxes<'_>, most: usize) -> Option<Vec<Rect>> {
    let only_moves = |e: &vectorcraft_doc::Effect| !e.visible || e.id == "distort.transform" || vectorcraft_effects::is_raster(&e.id);
    if has_item_effects(node) || !node.appearance.effects.iter().all(only_moves) {
        return None;
    }
    let own = node.visual_bounds_with(symbols)?;
    let places = vectorcraft_effects::transform_places(node, most)?;
    Some(places.into_iter().map(|(at, _)| at.transform_rect_bbox(own)).collect())
}

/// `copies`, the bounds of an object's copies ([`copy_bounds`]), each with the room that `all`, the bounds of what all
/// its effects draw, has past them on each side. Images such as a shadow lie there, and strokes that keep their weight.
fn with_room(copies: &[Rect], all: Rect) -> impl Iterator<Item = Rect> + '_ {
    let drawn = copies.iter().copied().reduce(|a, b| a.union(b)).unwrap_or(all);
    let room = all.union(drawn) - drawn;
    copies.iter().map(move |copy| *copy + room)
}

/// Can the page draw `node` as several objects that aren't objects in it?
fn draws_in_pieces(node: &Node) -> bool {
    let as_read =
        matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Path { .. } | NodeKind::Image(_));
    !as_read || has_effects(node)
}

/// Adds the bounds of what the page draws of `node` to `live`, the objects in `unread` left out, a symbol
/// instance's by its symbol's art (`symbols`), and those of what effects draw of it: they can move it and
/// draw copies of it outside its own bounds. Art the page doesn't draw ([`undrawn`]) has no copy in
/// the page's art. `non_printing` as in [`Frame`] for a layer ([`non_printing_in`]), `clear_shapes` as in
/// [`with_drawing_effects`].
fn collect_live(node: &Node, symbols: &SymbolBoxes<'_>, unread: &BTreeSet<NodeId>, non_printing: bool, clear_shapes: bool, live: &mut LiveArt) {
    if undrawn(node, non_printing) || unread.contains(&node.id) {
        return;
    }
    let drawn = with_drawing_effects(node, clear_shapes);
    let node = &*drawn;
    let own = || node.visual_bounds_with(symbols);
    if draws_in_pieces(node) {
        live.in_pieces.extend(own());
    }
    if has_effects(node) {
        let (own, all) = (own(), vectorcraft_render::effect_bounds(symbols, node));
        // Each object has a place that is no copy.
        let most = MAX_COPIES_BOUNDED.saturating_sub(live.copies).saturating_add(1).min(MAX_PLACES_BOUNDED);
        if let Some((copies, all)) = copy_bounds(node, symbols, most).zip(all) {
            live.copies = live.copies.saturating_add(copies.len().saturating_sub(1));
            live.in_pieces.extend(with_room(&copies, all));
            live.objects.extend(copies.into_iter().filter(|copy| Some(*copy) != own));
        } else {
            live.in_pieces.extend(all);
            live.objects.extend(vectorcraft_effects::preview::visual_bounds(symbols, node).filter(|drawn| Some(*drawn) != own));
        }
    }
    if let Some(children) = node.children() {
        let non_printing = non_printing_in(node, non_printing);
        let clear_shapes = clear_shapes || uses_clear_shapes(node);
        for child in children {
            collect_live(child, symbols, unread, non_printing, clear_shapes, live);
        }
    } else {
        live.objects.extend(own());
    }
}

fn page_node_has_drawing_state(node: &Node) -> bool {
    node.clips()
        || matches!(node.kind, NodeKind::Path { clipping: true, .. })
        || node.opacity < 1.0
        || node.blend != super::BlendMode::Normal
        || node.isolate
        || node.knockout != vectorcraft_doc::Knockout::Neutral
        || node.extras().mask.is_some()
        || !node.appearance.items.is_empty()
        || !node.appearance.effects.is_empty()
}

/// The visible art of `nodes` with its page ([`Frame::page_of`]) and its bounds, those of an outline in
/// [`Frame::lines`] its stroke's: the art of an object that a stretched line reaches out of has the
/// line too. A fill and its outlined line have the same bounds ([`box_with_line`]), so an object has
/// both or neither.
fn index_page(nodes: &[Arc<Node>], frame: &Frame<'_>, moves: &[Affine], art: &mut Vec<PageArt>, stateful_ancestor: bool) {
    for (at, node) in nodes.iter().enumerate().filter(|(_, n)| n.visible) {
        let start = art.len();
        let mut indexed = false;
        if let Some(bounds) = box_with_line(nodes, at, |n| frame.lines.get(&n.id).unwrap_or(n).visual_bounds()) {
            let page = frame.page_of(node, bounds);
            if let Some(shift) = moves.get(page) {
                art.push(PageArt { node: Arc::clone(node), bounds: shift.transform_rect_bbox(bounds), page, end: start + 1, stateful_ancestor });
                indexed = true;
            }
        }
        if let Some(children) = node.children() {
            index_page(children, frame, moves, art, stateful_ancestor || page_node_has_drawing_state(node));
        }
        let end = art.len();
        if indexed && let Some(entry) = art.get_mut(start) {
            entry.end = end;
        }
    }
}

/// Node IDs belong to the importing document, not to the pattern's drawing.
fn same_pattern_art(existing: &vectorcraft_doc::PatternDef, source: &vectorcraft_doc::PatternDef) -> bool {
    fn clear_ids(node: &mut Node) {
        node.id = NodeId(0);
        if let Some(children) = node.children_mut() {
            for child in children {
                clear_ids(Arc::make_mut(child));
            }
        }
        if let Some(mask) = &mut node.extras_mut().mask {
            clear_ids(Arc::make_mut(&mut mask.art));
        }
    }

    let mut a = existing.clone();
    let mut b = source.clone();
    for pattern in [&mut a, &mut b] {
        for node in &mut pattern.art {
            clear_ids(Arc::make_mut(node));
        }
    }
    a == b
}

/// Is `have` a spot swatch in the color of the spot swatch `ink`, but for rounding?
pub(super) fn same_ink(have: &Swatch, ink: &Swatch) -> bool {
    match (&have.paint, &ink.paint) {
        (vectorcraft_color::Paint::Solid { color: a, .. }, vectorcraft_color::Paint::Solid { color: b, .. }) => {
            have.spot && ink.spot && ColorKey::of(a).near(&ColorKey::of(b))
        }
        _ => false,
    }
}

/// Most that a component of an RGB ink's color on the page differs from the swatch's: the page has it
/// from a tint transform, and the editing data as it is, each rounded to as few as 4 decimals.
const RGB_INK_ROUNDING: f32 = 1.5e-4;

/// Most that an ink's color on the page differs from the swatch's (CIEDE2000) when the two are in
/// different color models, which other color settings than the active ones may have converted.
const CONVERTED_INK_DIFFERENCE: f32 = 5.0;

/// Is `ink`, a spot swatch of the page, the document's spot swatch `have` of its name? A Separation
/// space names the colorant it prints on (PLRM 3rd ed., §4.8.4), so inks of one name are one ink unless
/// their colors are apart, as those of a placed file can be. The page has an ink's color as the
/// alternate color space of its Separation space gives it: for an ink in Lab it is the CMYK or RGB
/// equivalent, and an ink in RGB can have a CMYK one.
fn page_shows_ink(have: &Swatch, ink: &Swatch) -> bool {
    use vectorcraft_color::Color;
    use vectorcraft_color::cms::delta_e2000;

    if !have.spot || !ink.spot {
        return false;
    }
    let (Some(own), Some(shown)) = (have.paint.color(), ink.paint.color()) else { return false };
    match (own, shown) {
        (Color::Rgb { r, g, b }, Color::Rgb { r: shown_r, g: shown_g, b: shown_b }) => {
            [r - shown_r, g - shown_g, b - shown_b].iter().all(|d| d.abs() <= RGB_INK_ROUNDING)
        }
        _ if own.model() == shown.model() => same_ink(have, ink),
        _ => delta_e2000(own.in_model_separated(shown.model()).to_lab(), shown.to_lab()) <= CONVERTED_INK_DIFFERENCE,
    }
}

/// The swatch of `doc` in the color of the spot swatch `ink` of `page`, whose name another swatch has:
/// one with that name and a number, or a new one. Its name is no other swatch's of `page`, whose ink
/// would then share a plate with this one.
fn numbered_ink(doc: &mut Document, page: &Document, ink: &Swatch) -> String {
    let number = |s: &Swatch| s.name.rsplit_once(' ').and_then(|(_, n)| n.parse::<usize>().ok());
    let numbered = |s: &&Swatch| number(s).is_some_and(|n| s.name == ai::plates::numbered(&ink.name, n));
    if let Some(have) = doc.swatches_iter().filter(numbered).find(|s| same_ink(s, ink) && !page.swatch_name_taken(&s.name)) {
        return have.name.clone();
    }
    let name = ai::plates::free_name(&ink.name, |n| doc.swatch_name_taken(n) || page.swatch_name_taken(n));
    doc.swatches.push(Swatch { name: name.clone(), ..ink.clone() });
    name
}

/// What the page art copied so far is called in the document it comes into, by its names on the page,
/// where the two differ.
#[derive(Debug, Default)]
struct PageNames {
    /// The names of its spot inks.
    inks: HashMap<String, String>,
    /// The keys of its separated images that have plates for those inks.
    images: HashMap<String, String>,
}

impl PageNames {
    /// Links the colors of `n` and what it holds to these inks, and makes its images show these.
    fn relink(&self, n: &mut Node) {
        // An image is under a new key only when its ink got another name.
        if self.inks.is_empty() {
            return;
        }
        vectorcraft_doc::swatches::map_node_solid_paints(n, &mut |_, link, _| {
            let Some(name) = link.as_ref().and_then(|l| self.inks.get(l)) else { return false };
            *link = Some(name.clone());
            true
        });
        ai::plates::show(n, &self.images);
    }
}

#[cfg(test)]
thread_local! {
    /// How many swatches and patterns [`PageResources`] has read for their names on this thread.
    static RESOURCES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The first resource of each name, on the page and in the document. `P` is a place in the document.
struct ByName<'a, T, P> {
    drawn: HashMap<&'a str, &'a T>,
    held: HashMap<String, P>,
}

impl<'a, T, P> ByName<'a, T, P> {
    fn new(drawn: impl Iterator<Item = (&'a str, &'a T)>, held: impl Iterator<Item = (String, P)>) -> Self {
        let mut names = Self { drawn: HashMap::new(), held: HashMap::new() };
        for (name, resource) in drawn {
            #[cfg(test)]
            RESOURCES_READ.with(|c| c.set(c.get() + 1));
            names.drawn.entry(name).or_insert(resource);
        }
        for (name, place) in held {
            #[cfg(test)]
            RESOURCES_READ.with(|c| c.set(c.get() + 1));
            names.held.entry(name).or_insert(place);
        }
        names
    }
}

/// What [`copy_page_resources`] keeps from one piece of page art to the next for one document. The
/// names are read when the first one is looked up. A name is looked up once, so what is copied after
/// that is not looked for, and the places in the document stay as they were read.
struct PageResources<'a> {
    page: &'a Document,
    patterns: Option<ByName<'a, PatternDef, usize>>,
    /// The place in the document: the color group, none for an ungrouped swatch, and the index.
    swatches: Option<ByName<'a, Swatch, (Option<usize>, usize)>>,
    /// The names on the page of the images, patterns and swatches that are in the document, as the page
    /// has them or under the names in `names`.
    copied: [BTreeSet<String>; 3],
    /// What the document calls the inks and images that are there under other names.
    names: PageNames,
}

impl<'a> PageResources<'a> {
    fn new(page: &'a Document) -> Self {
        Self { page, patterns: None, swatches: None, copied: Default::default(), names: PageNames::default() }
    }
}

/// Bring document resources used by page art across before reassigning its node IDs, the swatches of
/// the inks its separated images have plates for too. A spot ink whose name has another color in `doc`
/// gets a swatch with a number, and the copies of its images name their plates after that swatch: the
/// names of `resources` take what such inks and images are called in `doc`. Pass the same `resources`
/// for all the art copied from one page to `doc`.
fn copy_page_resources(doc: &mut Document, resources: &mut PageResources<'_>, nodes: &[&Node]) -> Result<(), String> {
    fn collect(node: &Node, images: &mut BTreeSet<String>, patterns: &mut BTreeSet<String>, swatches: &mut BTreeSet<String>) {
        if let NodeKind::Image(im) = &node.kind {
            images.insert(im.key.clone());
        }
        // A colorized image's color is a paint as a fill's is: a spot ink's swatch comes with it.
        let colorize = node.extras().colorize.as_deref();
        for paint in node.appearance.items.iter().map(|i| i.paint()).chain(colorize) {
            match paint {
                vectorcraft_color::Paint::Solid { swatch: Some(name), .. } => {
                    swatches.insert(name.clone());
                }
                vectorcraft_color::Paint::Gradient(gradient) => {
                    if let Some(name) = &gradient.swatch {
                        swatches.insert(name.clone());
                    }
                    for stop in &gradient.gradient.stops {
                        if let Some(name) = &stop.swatch {
                            swatches.insert(name.clone());
                        }
                    }
                }
                vectorcraft_color::Paint::Pattern { pattern, .. } => {
                    patterns.insert(pattern.clone());
                }
                _ => {}
            }
        }
        if let Some(mask) = &node.extras().mask {
            collect(&mask.art, images, patterns, swatches);
        }
        for child in node.children().into_iter().flatten() {
            collect(child, images, patterns, swatches);
        }
    }

    let (mut images, mut patterns, mut swatches) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for node in nodes {
        collect(node, &mut images, &mut patterns, &mut swatches);
    }
    let page = resources.page;
    let [copied_images, copied_patterns, _] = &mut resources.copied;
    // The patterns to copy, each with the place of the one that has its name in the document.
    let mut sources = vec![];
    while let Some(name) = patterns.pop_first() {
        if !copied_patterns.insert(name.clone()) {
            continue;
        }
        let names = resources.patterns.get_or_insert_with(|| {
            let held = doc.patterns.iter().enumerate().map(|(i, pattern)| (pattern.name.clone(), i));
            ByName::new(page.patterns.iter().map(|pattern| (pattern.name.as_str(), pattern)), held)
        });
        let Some(source) = names.drawn.get(name.as_str()).copied() else { return Err(format!("page art is missing pattern {name}")) };
        let held = names.held.get(&name).copied();
        if held.and_then(|i| doc.patterns.get(i)).is_some_and(|existing| same_pattern_art(existing, source)) {
            continue;
        }
        for node in &source.art {
            collect(node, &mut images, &mut patterns, &mut swatches);
        }
        sources.push((source, held));
    }
    let mut copies = std::collections::BTreeMap::new();
    let mut plates = BTreeSet::new();
    for key in images {
        if !copied_images.insert(key.clone()) {
            continue;
        }
        let Some(blob) = page.images.get(&key) else { return Err(format!("page art is missing image data for {key}")) };
        plates.extend(blob.spot_plates().into_iter().map(|(ink, _)| ink));
        copies.insert(key, blob.clone());
    }
    copy_page_swatches(doc, resources, swatches, plates)?;
    let names = &mut resources.names;
    if !names.inks.is_empty() {
        let copied: Vec<String> = copies.keys().cloned().collect();
        let plates = copied.into_iter().map(|key| (key, &names.inks));
        names.images.extend(ai::plates::rename(&mut copies, plates));
    }
    for (key, blob) in copies {
        if doc.images.get(&key).is_some_and(|existing| existing.bytes != blob.bytes) {
            return Err(format!("page art conflicts with image data for {key}"));
        }
        doc.images.entry(key).or_insert(blob);
    }
    for (source, held) in sources {
        let mut pattern = source.clone();
        if !names.inks.is_empty() {
            for n in &mut pattern.art {
                names.relink(Arc::make_mut(n));
            }
        }
        match held.and_then(|i| doc.patterns.get(i)) {
            // The document has it from other page art, with its inks under their names here.
            Some(existing) if same_pattern_art(existing, &pattern) => {}
            Some(_) => return Err(format!("page art conflicts with pattern {}", pattern.name)),
            None => {
                pattern.art = pattern.art.iter().map(|node| Arc::new(reid_page_art(doc, node))).collect();
                doc.patterns.push(pattern);
            }
        }
    }
    Ok(())
}

/// Brings the swatches `linked` that page art links to across for [`copy_page_resources`], and those of
/// `plates`, the spot inks its images have plates for, that are spot swatches on the page.
fn copy_page_swatches(
    doc: &mut Document,
    resources: &mut PageResources<'_>,
    linked: BTreeSet<String>,
    plates: BTreeSet<String>,
) -> Result<(), String> {
    let page = resources.page;
    let [_, _, copied_swatches] = &mut resources.copied;
    let mut added = vec![];
    for (name, plate) in linked.into_iter().map(|name| (name, false)).chain(plates.into_iter().map(|name| (name, true))) {
        // An ink keeps the name it got first: images and tiles copied before have it.
        if copied_swatches.contains(&name) {
            continue;
        }
        let names = resources.swatches.get_or_insert_with(|| {
            let ungrouped = doc.swatches.iter().enumerate().map(|(i, w)| (w.name.clone(), (None, i)));
            let grouped = doc.swatch_groups.iter().enumerate();
            let grouped = grouped.flat_map(|(g, group)| group.swatches.iter().enumerate().map(move |(i, w)| (w.name.clone(), (Some(g), i))));
            ByName::new(page.swatches_iter().map(|w| (w.name.as_str(), w)), ungrouped.chain(grouped))
        });
        let built_in = (name == REGISTRATION).then(registration);
        let source = names.drawn.get(name.as_str()).copied().or(built_in);
        if plate && !source.is_some_and(|s| s.spot) {
            continue;
        }
        let Some(source) = source else { return Err(format!("page art is missing swatch {name}")) };
        copied_swatches.insert(name.clone());
        let existing = names.held.get(&name).and_then(|&(group, i)| match group {
            Some(group) => doc.swatch_groups.get(group)?.swatches.get(i),
            None => doc.swatches.get(i),
        });
        match existing.or(built_in) {
            // The art of an ink that the page has in another color model keeps the page's color.
            Some(existing) if existing == source || page_shows_ink(existing, source) => {}
            // The page's ink takes a default swatch's place. The layers' art links to none: the
            // swatches of the colors it links to are global.
            Some(existing) if source.spot && is_default_swatch(doc, existing) => {
                if let Some(place) = doc.swatch_mut(&name) {
                    place.clone_from(source);
                }
            }
            Some(_) if source.spot => {
                let numbered = numbered_ink(doc, page, source);
                resources.names.inks.insert(name, numbered);
            }
            Some(_) => return Err(format!("page art conflicts with swatch {name}")),
            None => added.push(source.clone()),
        }
    }
    if !added.is_empty() {
        doc.swatches.extend(added);
    }
    Ok(())
}

/// Whether `swatch` is one that a new document in `doc`'s color mode has, None and Registration
/// aside.
fn is_default_swatch(doc: &Document, swatch: &vectorcraft_color::Swatch) -> bool {
    let (swatches, groups) = vectorcraft_color::default_swatches(doc.color_mode.model());
    !swatch.is_reserved() && swatches.iter().chain(groups.iter().flat_map(|g| &g.swatches)).any(|d| d == swatch)
}

/// The PDF importer keeps group transparency on a group, or folds it into its only child.
/// If the editing object's state cannot be located in that art, use the PDF page as a whole.
/// Every selected page object must carry the state, on itself or down a chain of only children.
fn page_carries_state(editing: &Node, page: &[&Node]) -> bool {
    fn carried(node: &Node, matches: &dyn Fn(&Node) -> bool) -> bool {
        matches(node)
            || match node.children().map(Vec::as_slice) {
                Some([only]) => carried(only, matches),
                _ => false,
            }
    }
    let has = |matches: &dyn Fn(&Node) -> bool| !page.is_empty() && page.iter().all(|node| carried(node, matches));
    let opacity = editing.opacity >= 0.999 || has(&|node: &Node| (node.opacity - editing.opacity).abs() < 0.001);
    let blend = editing.blend == super::BlendMode::Normal || has(&|node: &Node| node.blend == editing.blend);
    let isolate = !editing.isolate || has(&|node: &Node| node.isolate);
    let knockout = matches!(editing.knockout, vectorcraft_doc::Knockout::Neutral | vectorcraft_doc::Knockout::Off)
        || has(&|node: &Node| node.knockout == editing.knockout);
    let appearance = !matches!(editing.kind, NodeKind::Group { .. }) || *editing.appearance == vectorcraft_doc::Appearance::default();
    opacity && blend && isolate && knockout && appearance
}

/// The note on the art of layers that show that was left out of `doc`, which `kinds` name, if there is
/// any. An error when the layers of `doc` hold no other art.
fn shown_art_note(doc: &Document, kinds: Option<BTreeSet<String>>) -> Result<Option<String>, String> {
    fn hold_art(nodes: &[Arc<Node>]) -> bool {
        nodes.iter().any(|n| match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => hold_art(children),
            _ => !n.is_ruler_guide(),
        })
    }
    let Some(kinds) = kinds.filter(|kinds| !kinds.is_empty()) else { return Ok(None) };
    if !hold_art(&doc.layers) {
        return Err(ai::unread_error(kinds.iter()));
    }
    Ok(Some(left_out_art_note(kinds)))
}

/// The outlines of the lines in `lines` that `page` draws in the text objects with the nodes `taken`.
fn taken_outlines(page: &Document, lines: &LineStrokes, taken: &BTreeSet<NodeId>) -> LineStrokes {
    let mut outlines = LineStrokes::new();
    if !lines.is_empty() {
        page.walk(|n| {
            if lines.contains_key(&n.id) && taken.contains(&n.id) {
                outlines.insert(n.id, Arc::new(n.clone()));
            }
        });
    }
    outlines
}

/// Move the page's text object `object` by `shift`, and those of `outlines` whose strokes it has.
fn move_object(object: &mut [Arc<Node>], outlines: &mut LineStrokes, shift: Affine) {
    for n in object {
        Arc::make_mut(n).transform(shift, PAGE_MOVE);
        if let Some(outline) = outlines.get_mut(&n.id) {
            Arc::make_mut(outline).transform(shift, PAGE_MOVE);
        }
    }
}

/// Put the lines as the page draws them, `outlines`, in `content` in place of their strokes.
fn outlines_for_strokes(content: &mut [Content], outlines: &LineStrokes) {
    for c in content {
        let Content::Page(parts) = c else { continue };
        for part in parts {
            if let Some(outline) = outlines.get(&part.id) {
                *part = outline.clone();
            }
        }
    }
}

/// The other boxes `elsewhere` of placed files, without those of files inside the `unread` objects that hold
/// some of the page's type `shown` where the layers have text slots (`slots`): the type can be that of a
/// slot, which is known only once the slots are filled. Where finding them takes more than [`MAX_PAIRS`]
/// comparisons, no file inside keeps its other box.
fn boxes_without_slot_type(
    mut elsewhere: Vec<(NodeId, Rect)>,
    unread: &[(NodeId, Vec<String>)],
    slots: bool,
    shown: &[Vec<Arc<Node>>],
) -> Vec<(NodeId, Rect)> {
    if !slots || elsewhere.is_empty() || shown.is_empty() {
        return elsewhere;
    }
    let whole: HashSet<NodeId> = unread.iter().map(|(id, _)| *id).collect();
    let type_boxes: Vec<Rect> = shown.iter().flatten().filter_map(|n| n.visual_bounds()).collect();
    let too_many = elsewhere.len().saturating_mul(type_boxes.len()) > MAX_PAIRS;
    elsewhere.retain(|(id, other)| whole.contains(id) || !(too_many || type_boxes.iter().any(|b| inside(*b, *other))));
    elsewhere
}

/// The page's text objects in `shown` that the page objects replacing `doc`'s unread objects hold
/// (see [`replace_unread`], tried on a copy of `doc` before its text objects are filled), taken out
/// of `shown`.
fn take_unread_type(
    doc: &Document,
    frame: Option<&Frame<'_>>,
    unread: &[(NodeId, Vec<String>)],
    elsewhere: &[(NodeId, Rect)],
    shown: &mut Vec<Vec<Arc<Node>>>,
) -> Vec<Vec<Arc<Node>>> {
    let Some(frame) = frame.filter(|_| !unread.is_empty() && !shown.is_empty()) else { return vec![] };
    let mut copied = BTreeSet::new();
    if replace_unread(&mut doc.clone(), frame, unread, elsewhere, &BTreeSet::new(), &mut copied).is_err() {
        return vec![];
    }
    let (taken, kept) = std::mem::take(shown).into_iter().partition(|o| !o.is_empty() && o.iter().all(|n| copied.contains(&n.id)));
    *shown = kept;
    taken
}

/// The group of `art` that takes the place of `editing`: it has the id, name, visibility, lock, text
/// wrap options and perspective plane of that object, and what [`Node::stand_in_for`] copies: its
/// attributes (note, Show Center, URL and data among them), compound shape mode and slice options.
fn stand_in(editing: &Node, art: Vec<Arc<Node>>) -> Node {
    let mut group = Node::group(editing.id, art);
    group.stand_in_for(editing);
    group.name = editing.name.clone();
    group.visible = editing.visible;
    group.locked = editing.locked;
    if let Some(wrap) = editing.extras().wrap {
        group.extras_mut().wrap = Some(wrap);
    }
    ai::take_plane(&mut group, editing);
    group
}

/// Do the lost outlines change the lines beyond the rounding allowed for page art?
/// A lost inverted outline replaces the page outline from the same source because their interiors intersect.
fn wrap_changes_lines(text: &TextObject, lost: &[LostSource<'_>], sources: &[&Node], wrap: Vec<WrapShape>) -> bool {
    let mut text = TextObject { wrap, ..text.clone() };
    let fonts = vectorcraft_text::FontDb::global();
    let art = vectorcraft_text::layout(fonts, &text).lines;
    let lost_ids: std::collections::HashSet<NodeId> = lost.iter().map(|(source, _)| source.id).collect();
    text.wrap = sources
        .iter()
        .zip(text.wrap)
        .filter(|(source, shape)| !shape.wrap.invert || !lost_ids.contains(&source.id))
        .map(|(_, shape)| shape)
        .collect();
    text.wrap.extend(lost.iter().map(|(_, shape)| shape.clone()));
    let read = vectorcraft_text::layout(fonts, &text).lines;
    let tolerance = 0.1 / text.xf.determinant().abs().sqrt().max(1.0);
    let near = |a: f64, b: f64| (a - b).abs() <= tolerance;
    let same = art.iter().zip(&read).all(|(a, b)| {
        (a.start, a.end, a.region) == (b.start, b.end, b.region) && near(a.baseline, b.baseline) && near(a.x0, b.x0) && near(a.x1, b.x1)
    });
    art.len() != read.len() || !same
}

/// Do the corresponding contours have matching bounds and absolute area?
fn same_contour(read: &craft_geom::SubPath, art: &craft_geom::SubPath) -> bool {
    let bounds = |sp: &craft_geom::SubPath| {
        let mut path = kurbo::BezPath::new();
        sp.to_bezpath_into(&mut path);
        craft_geom::path::curve_bounds(&path)
    };
    let a = bounds(read);
    let b = bounds(art);
    let area_margin = ART_MARGIN * 2.0 * (a.width() + a.height());
    inside(a, b) && inside(b, a) && (read.signed_area().abs() - art.signed_area().abs()).abs() <= area_margin
}

/// Does the art keep the source's wrap outline for a threaded frame?
fn keeps_outline(source: &Node, read: &PathData, art: &PathData) -> bool {
    if source.clips() {
        read.subpaths.len() == art.subpaths.len() && read.subpaths.iter().zip(&art.subpaths).all(|(a, b)| same_contour(a, b))
    } else {
        read.bounds().is_none_or(|read| art.bounds().is_some_and(|art| inside(read, art)))
    }
}

/// Can the wrap object of `shape` reach the lines of `text`, a frame of threaded type with the bounds
/// `frame`? Allow `rise` above the frame's top (right of its right edge in vertical type) for line
/// ascents and upward baseline shifts from negative paragraph spacing. The frame's inset keeps lines
/// as far from its edges as from the object, so it adds nothing to the object's offset.
fn reaches_frame(shape: &vectorcraft_doc::WrapShape, text: &vectorcraft_doc::TextObject, frame: Rect, rise: f64) -> bool {
    let lines = if text.vertical { Rect { x1: frame.x1 + rise, ..frame } } else { Rect { y0: frame.y0 - rise, ..frame } };
    let reach = shape.wrap.offset.max(0.0);
    shape.wrap.invert || shape.path.bounds().is_some_and(|b| b.inflate(reach, reach).overlaps(lines))
}

type LostSource<'a> = (&'a Node, WrapShape);

/// Can a lost outline reach the threaded frame without a matching outline in the page art?
fn loses_threaded_wrap(text: &TextObject, frame: Rect, rise: f64, lost: &[LostSource<'_>], sources: &[&Node], shapes: &[WrapShape]) -> bool {
    let art_by_id: std::collections::HashMap<NodeId, &PathData> =
        sources.iter().zip(shapes).map(|(source, shape)| (source.id, &shape.path)).collect();
    lost.iter().any(|(source, shape)| {
        reaches_frame(shape, text, frame, rise)
            && !art_by_id.get(&source.id).copied().is_some_and(|outline| {
                let mut read_path = shape.path.clone();
                let mut art_path = outline.clone();
                read_path.transform(text.xf);
                art_path.transform(text.xf);
                keeps_outline(source, &read_path, &art_path)
            })
    })
}

/// The most that a line of the threaded stories can rise above the top of its frame, wherever the
/// lines break: the tallest line's ascent, and how far negative space between paragraphs moves the
/// baseline up when each paragraph is one line with the story's smallest leading. The ascents are
/// those of the type laid out as point type, which has the lines that don't fit in the frames.
fn largest_rise(doc: &Document, frames: &BTreeSet<NodeId>) -> f64 {
    let mut rise: f64 = 0.0;
    doc.walk(|n| {
        if let NodeKind::Text(text) = &n.kind
            && frames.contains(&n.id)
        {
            let point = vectorcraft_doc::TextObject { kind: vectorcraft_doc::TextKind::Point, ..vectorcraft_doc::TextObject::clone(text) };
            let lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &point).lines;
            let ascent = lines.iter().map(|line| line.ascent).fold(0.0, f64::max);
            let auto = text.para_styles().map(|p| p.justification.auto_leading / 100.0).fold(1.2, f64::min);
            let leadings = text.runs.iter().map(|run| run.style.leading.unwrap_or(run.style.size * auto));
            let leading = leadings.fold(f64::INFINITY, f64::min).max(0.0);
            let mut up: f64 = 0.0;
            rise = rise.max(ascent);
            for i in 1..text.paragraph_count() {
                let space = text.para_at(i - 1).space_after + text.para_at(i).space_before;
                up = (up - space - leading).max(0.0);
                rise = rise.max(ascent + up);
            }
        }
    });
    rise
}

/// The unread objects to check for changes to text wrap when a wrap object or part of an outline
/// is missing from their replacements.
#[derive(Default)]
struct LostWraps {
    /// Those unread objects, without the type that their replacements lack too.
    held_by: Vec<Node>,
    /// The wrap objects whose outlines may be missing or incomplete.
    wraps: BTreeSet<NodeId>,
}

impl LostWraps {
    /// Add what `replacement` lacks of `editing`. `moved`: the page draws the object at another place
    /// than its readable bounds, so its wrap outline is the page art's.
    fn add(&mut self, editing: &Node, replacement: &Node, moved: bool) {
        fn drop_type(node: &mut Node, kept: &BTreeSet<NodeId>) {
            let Some(children) = node.children_mut() else { return };
            let stays = |c: &Node| c.extras().wrap.is_some() || c.is_clipping_path() || kept.contains(&c.id);
            children.retain(|c| !matches!(c.kind, NodeKind::Text(_)) || stays(c));
            // What a wrap object holds is part of its outline.
            for child in children.iter_mut().filter(|c| c.extras().wrap.is_none()) {
                drop_type(Arc::make_mut(child), kept);
            }
        }
        let mut wraps = BTreeSet::new();
        editing.walk(&mut |n| {
            if n.extras().wrap.is_some() {
                wraps.insert(n.id);
            }
        });
        if wraps.is_empty() {
            return;
        }
        let mut kept = BTreeSet::new();
        replacement.walk(&mut |n| {
            kept.insert(n.id);
        });
        wraps.retain(|id| !kept.contains(id) || (*id == editing.id && !moved));
        if !wraps.is_empty() {
            let mut object = editing.clone();
            if object.extras().wrap.is_none() {
                drop_type(&mut object, &kept);
            }
            self.held_by.push(object);
            self.wraps.append(&mut wraps);
        }
    }

    /// Fails when restoring a lost outline changes the lines of unthreaded area type in `doc`, or
    /// when a lost outline can reach one of its threaded frames without a matching outline.
    fn check(self, doc: &Document, threaded: &BTreeSet<NodeId>) -> Result<(), String> {
        if self.wraps.is_empty() {
            return Ok(());
        }
        let mut before = doc.clone();
        for object in self.held_by {
            if let Some(place) = before.node_mut(object.id) {
                *place = object;
            }
        }
        if vectorcraft_doc::text::wrap_work(&before) > MAX_WRAP_WORK {
            return Err("it has too many text objects".into());
        }
        let mut lost_by_text = std::collections::HashMap::new();
        vectorcraft_doc::text::wrap_sources(&before, |n, around, shapes| {
            let lost: Vec<LostSource<'_>> = around.into_iter().zip(shapes).filter(|(source, _)| self.wraps.contains(&source.id)).collect();
            if !lost.is_empty() {
                lost_by_text.insert(n.id, lost);
            }
        });
        if lost_by_text.is_empty() {
            return Ok(());
        }
        if vectorcraft_doc::text::wrap_work(doc) > MAX_WRAP_WORK {
            return Err("it has too many text objects".into());
        }
        let rise = std::cell::LazyCell::new(|| largest_rise(&before, threaded));
        let mut moves_type = false;
        let mut check_text = |n: &Node, sources: Vec<&Node>, shapes: Vec<WrapShape>| {
            if moves_type {
                return;
            }
            let Some(lost) = lost_by_text.remove(&n.id) else { return };
            let NodeKind::Text(text) = &n.kind else { return };
            let TextKind::Area { frame } = &text.kind else { return };
            moves_type = if threaded.contains(&n.id) {
                frame.bounds().is_some_and(|b| loses_threaded_wrap(text, b, *rise, &lost, &sources, &shapes))
            } else {
                text.runs.iter().any(|run| !run.text.is_empty()) && wrap_changes_lines(text, &lost, &sources, shapes)
            };
        };
        vectorcraft_doc::text::wrap_sources(doc, &mut check_text);
        // The wrap walk only visits frames with shapes. A surviving frame can lose all of them.
        doc.walk(|n| check_text(n, vec![], vec![]));
        if moves_type {
            return Err("an unread object holds an object that area type wraps around".into());
        }
        Ok(())
    }
}

/// Replace each unread top-level object as [`replace_objects`] does. Fails if the replacement loses
/// clearance for unthreaded lines or loses an outline that can reach threaded area type.
fn replace_unread(
    doc: &mut Document,
    frame: &Frame<'_>,
    unread: &[(NodeId, Vec<String>)],
    elsewhere: &[(NodeId, Rect)],
    threaded_frames: &BTreeSet<NodeId>,
    copied: &mut BTreeSet<NodeId>,
) -> Result<Vec<String>, String> {
    let (kinds, lost_wraps) = replace_objects(doc, frame, unread, elsewhere, threaded_frames, copied)?;
    lost_wraps.check(doc, threaded_frames)?;
    Ok(kinds)
}

/// A placed file in a group: its id, the box it has there, and another box that its page can be in.
struct MemberBox {
    id: NodeId,
    own: Rect,
    other: Rect,
}

/// The box of each placed file that shows in the groups `unread`, with each other box that `elsewhere`
/// says its page can be in, by the group's id. What a group clips is left out: the page draws it inside
/// the clipping path alone.
fn member_boxes(
    doc: &Document,
    unread: &[(NodeId, Vec<String>)],
    elsewhere: &[(NodeId, Rect)],
    non_printing: bool,
) -> HashMap<NodeId, Vec<MemberBox>> {
    fn walk(n: &Node, others: &HashMap<NodeId, Vec<Rect>>, symbols: &SymbolBoxes<'_>, non_printing: bool, out: &mut Vec<MemberBox>) {
        if n.clipping_path().is_some() {
            return;
        }
        let non_printing = non_printing_in(n, non_printing);
        for child in n.children().into_iter().flatten().filter(|c| !undrawn(c, non_printing)) {
            if let Some(boxes) = others.get(&child.id)
                && let Some(own) = child.visual_bounds_with(symbols)
            {
                out.extend(boxes.iter().map(|other| MemberBox { id: child.id, own, other: *other }));
            }
            walk(child, others, symbols, non_printing, out);
        }
    }
    if elsewhere.is_empty() {
        return HashMap::new();
    }
    let mut others: HashMap<NodeId, Vec<Rect>> = HashMap::new();
    for (id, other) in elsewhere {
        others.entry(*id).or_default().push(*other);
    }
    let symbols = doc.symbol_boxes();
    let mut members = HashMap::new();
    for (id, _) in unread {
        let mut found = vec![];
        if let Some(n) = doc.node(*id) {
            walk(n, &others, &symbols, non_printing, &mut found);
        }
        if !found.is_empty() {
            members.insert(*id, found);
        }
    }
    members
}

/// The limit on page art comparisons. Ownership and art fit have separate budgets.
/// When ownership checks run out, unchecked boxes are skipped.
/// When art fit checks run out, the remaining boxes count as fit.
const MAX_OWNER_CHECKS: usize = 1 << 26;

/// The page art of `frame`, each piece moved to its artboard by the shift of its page in `moves`, and the
/// places of the pieces in the order of their left edges.
fn page_art(frame: &Frame<'_>, moves: &[Affine]) -> (Vec<PageArt>, Vec<usize>) {
    let mut art = Vec::new();
    for layer in &frame.page.layers {
        if layer.visible
            && let Some(children) = layer.children()
        {
            index_page(children, frame, moves, &mut art, false);
        }
    }
    let mut by_x: Vec<usize> = (0..art.len()).collect();
    by_x.sort_by(|a, b| art[*a].bounds.x0.total_cmp(&art[*b].bounds.x0));
    (art, by_x)
}

/// The places in `by_x`, which indexes art by its left edge, of the art whose left edge is in the width of `area`.
fn starting_in(area: Rect, art: &[PageArt], by_x: &[usize]) -> std::ops::Range<usize> {
    let start = by_x.partition_point(|i| art[*i].bounds.x0 < area.x0 - ART_MARGIN);
    let end = by_x.partition_point(|i| art[*i].bounds.x0 <= area.x1 + ART_MARGIN);
    start..end.max(start)
}

/// Returns the page art inside `area`, excluding clipping paths. `by_x` indexes art by its left edge.
fn page_art_in<'a>(area: Rect, art: &'a [PageArt], by_x: &'a [usize]) -> impl Iterator<Item = &'a PageArt> + 'a {
    by_x[starting_in(area, art, by_x)].iter().map(move |i| &art[*i]).filter(move |a| a.is_in(area))
}

/// Takes `checks` from `checks_left`. Returns false, with none left, when there are fewer.
fn spend(checks_left: &mut usize, checks: usize) -> bool {
    let left = checks_left.checked_sub(checks);
    *checks_left = left.unwrap_or(0);
    left.is_some()
}

/// Does `wanted` accept a piece of page art inside `area` ([`page_art_in`])? Each piece looked at whose left
/// edge is in the width of `area`, inside it or not, takes one of `checks_left`. `None` when they run out.
fn finds_page_art(area: Rect, art: &[PageArt], by_x: &[usize], checks_left: &mut usize, wanted: impl Fn(&PageArt) -> bool) -> Option<bool> {
    for a in by_x[starting_in(area, art, by_x)].iter().map(|i| &art[*i]) {
        if !spend(checks_left, 1) {
            return None;
        }
        if a.is_in(area) && wanted(a) {
            return Some(true);
        }
    }
    Some(false)
}

/// Returns the bounds of the art that [`page_art_in`] finds.
fn page_art_bounds_in<'a>(area: Rect, art: &'a [PageArt], by_x: &'a [usize]) -> impl Iterator<Item = Rect> + 'a {
    page_art_in(area, art, by_x).map(|a| a.bounds)
}

/// Does the page have art inside one of `areas` that isn't among `copied`, the ids of the page art that
/// replaced unread objects? Also true when finding out takes more than `checks` comparisons, or when an area is on one
/// of the `artboards` that has no page.
fn leaves_page_art(frame: &Frame<'_>, areas: &[Rect], artboards: &[Artboard], copied: &BTreeSet<NodeId>, mut checks: usize) -> bool {
    if areas.is_empty() {
        return false;
    }
    let pages: Vec<Rect> = frame.pages.iter().map(|(page, shift)| shift.transform_rect_bbox(*page)).collect();
    if areas.iter().any(|area| lacks_page(*area, &pages, artboards)) {
        return true;
    }
    let moves: Vec<Affine> = frame.pages.iter().map(|(_, shift)| *shift).collect();
    let (art, by_x) = page_art(frame, &moves);
    areas.iter().any(|area| {
        let Some(left) = checks.checked_sub(starting_in(*area, &art, &by_x).len()) else { return true };
        checks = left;
        page_art_in(*area, &art, &by_x).any(|a| !copied.contains(&a.node.id))
    })
}

/// Does the group `node` have an object, with paint or without, that isn't [`undrawn`] or one of `files`?
/// `non_printing` as in [`Frame`] for a layer ([`non_printing_in`]).
fn draws_besides(node: &Node, files: &BTreeSet<NodeId>, non_printing: bool) -> bool {
    let non_printing = non_printing_in(node, non_printing);
    node.children().into_iter().flatten().any(|child| {
        let skipped = files.contains(&child.id) || child.is_clipping_path() || undrawn(child, non_printing);
        !skipped && (child.children().is_none() || draws_besides(child, files, non_printing))
    })
}

/// The other box of each placed file of a group ([`member_boxes`]) that has no page art in its own box and
/// has some in the other outside the group's `bounds`. A box with an object in `live`, or with page art that
/// can be a piece of one, is left out, and so is one that takes more comparisons than `checks_left`. → each box
/// with the id of its file. `by_x`: the places of `art` in the order of their left edges.
fn with_member_art(
    bounds: Rect,
    members: &[MemberBox],
    (art, by_x): (&[PageArt], &[usize]),
    live: &LiveArt,
    checks_left: &mut usize,
) -> Vec<(NodeId, Rect)> {
    let missed = |file: &&MemberBox| {
        !inside(file.other, bounds)
            && spend(checks_left, live.starting_in(file.other).len())
            && !live.is_in(file.other)
            && finds_page_art(file.own, art, by_x, checks_left, |_| true) == Some(false)
            && finds_page_art(file.other, art, by_x, checks_left, |a| !inside(a.bounds, bounds)) == Some(true)
            && is_free(file.other, live.in_pieces.iter().copied(), art, by_x, checks_left)
    };
    members.iter().filter(missed).map(|file| (file.id, file.other)).collect()
}

/// The places in `art` of the outermost objects of page `page` inside one of `areas`, clipping paths left out.
/// `by_x`: the places of `art` in the order of their left edges.
fn art_in_boxes(areas: &[Rect], page: usize, art: &[PageArt], by_x: &[usize]) -> Vec<usize> {
    // Store each matching index once and visit the indices in page-art order.
    let mut places = BTreeSet::new();
    for area in areas {
        places.extend(by_x[starting_in(*area, art, by_x)].iter().copied().filter(|i| art[*i].page == page && inside(art[*i].bounds, *area)));
    }
    let mut covered_until = 0;
    let mut outermost = Vec::new();
    for i in places {
        if i < covered_until || matches!(art[i].node.kind, NodeKind::Path { clipping: true, .. }) {
            continue;
        }
        covered_until = art[i].end;
        outermost.push(i);
    }
    outermost
}

/// Picks the other boxes of the placed files of groups whose page art can stand in for the files.
struct MemberArt<'a> {
    doc: &'a Document,
    /// The pages, where the document has them.
    pages: &'a [Rect],
    live: &'a LiveArt,
    art: &'a [PageArt],
    /// The places of `art` in the order of their left edges.
    by_x: &'a [usize],
    /// The boxes that the unread objects can take page art in ([`Self::art_owners`]).
    owners: &'a [(NodeId, Rect)],
}

impl MemberArt<'_> {
    /// Returns the other boxes that can stand in for files in each of the groups among `unread` ([`Self::boxes`]), by
    /// the group's id. `bounds` has the bounds of the `unread` objects, and `members` the files of the groups. When the
    /// comparisons take more than `checks_left`, it returns none: the boxes of a group that isn't checked can't keep
    /// other groups from the page art that it could use.
    fn group_boxes(
        &self,
        unread: &[(NodeId, Vec<String>)],
        bounds: &[Option<Rect>],
        members: &HashMap<NodeId, Vec<MemberBox>>,
        checks_left: &mut usize,
        unfit_checks_left: &mut usize,
    ) -> Vec<(NodeId, Vec<(NodeId, Rect)>)> {
        let mut found = vec![];
        for ((id, _), bounds) in unread.iter().zip(bounds) {
            if let Some((files, bounds)) = members.get(id).zip(*bounds) {
                let boxes = self.boxes(*id, bounds, files, checks_left, unfit_checks_left);
                if !boxes.is_empty() {
                    found.push((*id, boxes));
                }
            }
        }
        if *checks_left == 0 { vec![] } else { found }
    }

    /// Returns the other boxes that can stand in for files in the group `id`, with their file ids.
    /// It skips boxes that another unread object can use or that fail the art fit checks.
    /// If `unfit_checks_left` runs out, the remaining boxes are used and block other groups as if they fit.
    fn boxes(&self, id: NodeId, bounds: Rect, members: &[MemberBox], checks_left: &mut usize, unfit_checks_left: &mut usize) -> Vec<(NodeId, Rect)> {
        let Some(editing) = self.doc.node(id) else { return vec![] };
        let mut boxes = with_member_art(bounds, members, (self.art, self.by_x), self.live, checks_left);
        boxes.retain(|(_, area)| {
            let taken = self.owners.iter().filter(|(owner, _)| *owner != id).map(|(_, b)| *b);
            page_of_boxes(&[bounds, *area], self.pages, &self.doc.artboards).is_ok() && is_free(*area, taken, self.art, self.by_x, checks_left)
        });
        // Without a box, art in the others can lose the ancestor that was taken with it.
        while !boxes.is_empty() {
            let areas: Vec<Rect> = std::iter::once(bounds).chain(boxes.iter().map(|(_, area)| *area)).collect();
            let Some(unfit) = self.unfit(editing, &areas, unfit_checks_left) else { break };
            let before = boxes.len();
            boxes.retain(|(_, area)| !unfit.iter().any(|b| inside(*b, *area)));
            if boxes.len() == before {
                break;
            }
        }
        boxes
    }

    /// Returns the bounds of page art that depends on an ancestor or lacks the group's state.
    /// The boxes are on one page ([`page_of_boxes`]). Returns `None` if the scan exceeds `unfit_checks_left`.
    fn unfit(&self, editing: &Node, areas: &[Rect], unfit_checks_left: &mut usize) -> Option<Vec<Rect>> {
        let page = page_for(*areas.first()?, self.pages.iter().copied());
        let near = areas.iter().map(|area| starting_in(*area, self.art, self.by_x).len()).sum();
        let left = unfit_checks_left.checked_sub(near);
        *unfit_checks_left = left.unwrap_or(0);
        let left = left?;
        let places = art_in_boxes(areas, page, self.art, self.by_x);
        let art = places.iter().map(|&i| &self.art[i]);
        let unfit: Vec<Rect> = art.filter(|a| a.stateful_ancestor || !page_carries_state(editing, &[a.node.as_ref()])).map(|a| a.bounds).collect();
        // Each of them is compared with each of the boxes.
        let left = left.checked_sub(unfit.len().saturating_mul(areas.len()));
        *unfit_checks_left = left.unwrap_or(0);
        left.map(|_| unfit)
    }

    /// Can the page art in the box `area` alone stand in for the unread object `editing`? When `unfit_checks_left`
    /// runs out, art in the box counts as fit. `None` when finding the art takes more comparisons than `checks_left`.
    fn fits_alone(&self, editing: &Node, area: Rect, checks_left: &mut usize, unfit_checks_left: &mut usize) -> Option<bool> {
        let Ok(page) = page_of_boxes(&[area], self.pages, &self.doc.artboards) else { return Some(false) };
        if !spend(checks_left, self.live.starting_in(area).len()) {
            return None;
        }
        if self.live.is_in(area) || !finds_page_art(area, self.art, self.by_x, checks_left, |a| a.page == page)? {
            return Some(false);
        }
        Some(self.unfit(editing, &[area], unfit_checks_left).is_none_or(|unfit| unfit.is_empty()))
    }

    /// The boxes that the `unread` objects can take page art in, with their ids: their own `bounds`, and their other
    /// boxes in `elsewhere` when they can't take any in their own. The boxes of an object that holds no placed files
    /// (`members`) are left out when their art can't stand in for it. A group that holds some can take the art in its
    /// own box together with that of their boxes. `None` when finding that out takes more comparisons than
    /// `checks_left`.
    fn art_owners(
        &self,
        unread: &[(NodeId, Vec<String>)],
        bounds: &[Option<Rect>],
        elsewhere: &[(NodeId, Rect)],
        members: &HashMap<NodeId, Vec<MemberBox>>,
        checks_left: &mut usize,
        unfit_checks_left: &mut usize,
    ) -> Option<Vec<(NodeId, Rect)>> {
        let mut owners = vec![];
        // The objects whose other boxes count, with the object where the art there has to fit it alone.
        let mut moved: HashMap<NodeId, Option<&Node>> = HashMap::new();
        let with_others: BTreeSet<NodeId> = elsewhere.iter().map(|(id, _)| *id).collect();
        for ((id, _), own) in unread.iter().zip(bounds) {
            let Some(own) = *own else { continue };
            let alone = self.doc.node(*id).filter(|_| !members.contains_key(id));
            let (owns, moves) = match alone {
                Some(editing) => {
                    let fits = self.fits_alone(editing, own, checks_left, unfit_checks_left)?;
                    (fits, !fits)
                }
                None => (true, with_others.contains(id) && !finds_page_art(own, self.art, self.by_x, checks_left, |_| true)?),
            };
            if owns {
                owners.push((*id, own));
            }
            if moves {
                moved.insert(*id, alone);
            }
        }
        for (id, area) in elsewhere {
            let takes = match moved.get(id) {
                None => false,
                Some(None) => true,
                Some(Some(editing)) => self.fits_alone(editing, *area, checks_left, unfit_checks_left)?,
            };
            if takes {
                owners.push((*id, *area));
            }
        }
        Some(owners)
    }
}

/// Is no page art in `area` inside one of `boxes`? Also false when the comparisons take more than
/// `checks_left`. The page art is looked at only when one of `boxes` is so near `area` that the same art can
/// be inside both ([`inside`]).
fn is_free(area: Rect, boxes: impl Iterator<Item = Rect>, art: &[PageArt], by_x: &[usize], checks_left: &mut usize) -> bool {
    let reach = |b: Rect| b.inflate(ART_MARGIN, ART_MARGIN);
    let mut near = vec![];
    for b in boxes {
        if !spend(checks_left, 1) {
            return false;
        }
        if reach(b).overlaps(reach(area)) {
            near.push(b);
        }
    }
    if near.is_empty() {
        return true;
    }
    by_x[starting_in(area, art, by_x)].iter().map(|i| &art[*i]).all(|a| {
        let inside_area = a.is_in(area);
        let checks = if inside_area { 1 + near.len() } else { 1 };
        spend(checks_left, checks) && !(inside_area && near.iter().any(|b| inside(a.bounds, *b)))
    })
}

/// Is a part of `area` on one of the `artboards` that none of the `pages` covers?
fn lacks_page(area: Rect, pages: &[Rect], artboards: &[Artboard]) -> bool {
    let mut parts = artboards.iter().map(|a| a.rect.intersect(area));
    parts.any(|part| pages.iter().all(|page| part.area() > page.intersect(part).area().max(0.0)))
}

/// The one of the `pages` that art in the boxes `areas` is on, or why the page's art can't stand in for it.
fn page_of_boxes(areas: &[Rect], pages: &[Rect], artboards: &[Artboard]) -> Result<usize, &'static str> {
    let page_of = |area: &Rect| page_for(*area, pages.iter().copied());
    let on = areas.first().map_or(0, page_of);
    for area in areas {
        // Each page has its own copy of art across artboards: one page's art can't stand in for it.
        if page_of(area) != on || pages.iter().filter(|page| page.intersect(*area).area() > 0.0).count() > 1 {
            return Err("an unread object lies on more than one artboard");
        }
        // An artboard that has no page (a PDF part saved with some of the artboards) has no art
        // on the page for the object's part on it.
        if let Some(page) = pages.get(on)
            && lacks_page(*area, std::slice::from_ref(page), artboards)
        {
            return Err("an unread object lies on an artboard that has no page");
        }
    }
    Ok(on)
}

/// Replace each of the top-level objects `unread` with painted page objects inside its readable
/// bounds, those of what the page draws of it ([`drawn_bounds`]), and those of a group with the boxes its
/// placed files are drawn in ([`with_member_art`]). The art in a group that the page leaves out
/// ([`undrawn_in`]) stays in the group that replaces it, a frame of threaded type (`threaded_frames`)
/// too. One that the page's art would take the place of is an error. `copied` gets the ids of the copied
/// page nodes. → the kinds of objects with their counts, and the wrap outlines that the replacements may lack.
fn replace_objects(
    doc: &mut Document,
    frame: &Frame<'_>,
    unread: &[(NodeId, Vec<String>)],
    elsewhere: &[(NodeId, Rect)],
    threaded_frames: &BTreeSet<NodeId>,
    copied: &mut BTreeSet<NodeId>,
) -> Result<(Vec<String>, LostWraps), String> {
    /// How many of `frames`, the frames of threaded type, are in `node`.
    fn count_frames(node: &Node, frames: &BTreeSet<NodeId>) -> usize {
        let held = node.children().into_iter().flatten().map(|child| count_frames(child, frames)).sum::<usize>();
        held + usize::from(frames.contains(&node.id))
    }
    fn subtree(node: &Node, ids: &mut BTreeSet<NodeId>) {
        ids.insert(node.id);
        for child in node.children().into_iter().flatten() {
            subtree(child, ids);
        }
    }

    let unread_ids: BTreeSet<NodeId> = unread.iter().map(|(id, _)| *id).collect();
    let mut live = LiveArt::default();
    let unread_bounds: Vec<Option<Rect>> = {
        let (symbols, in_knockout_page) = (doc.symbol_boxes(), doc.layers_in_knockout_page());
        for layer in &doc.layers {
            collect_live(layer, &symbols, &unread_ids, frame.non_printing, in_knockout_page(layer.id), &mut live);
        }
        unread.iter().map(|(id, _)| doc.node(*id).and_then(|n| drawn_bounds(n, &symbols, frame.non_printing))).collect()
    };
    live.sort();

    let moves: Vec<Affine> = frame.pages.iter().map(|(_, shift)| *shift).collect();
    let destination_pages: Vec<Rect> = frame.pages.iter().map(|(page, shift)| shift.transform_rect_bbox(*page)).collect();
    let (art, by_x) = page_art(frame, &moves);
    let members = member_boxes(doc, unread, elsewhere, frame.non_printing);
    let mut claimed = std::collections::BTreeMap::<usize, usize>::new();
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut resources = PageResources::new(frame.page);
    let mut lost_wraps = LostWraps::default();
    let mut checks_left = MAX_OWNER_CHECKS;
    let mut unfit_checks_left = MAX_OWNER_CHECKS;
    // The boxes with art that can stand in for the placed files of each group, by the group's id.
    let mut member_art: Vec<(NodeId, Vec<(NodeId, Rect)>)> = vec![];
    let page_boxes = MemberArt { doc: &*doc, pages: &destination_pages, live: &live, art: &art, by_x: &by_x, owners: &[] };
    // Without all the owners, art that another object can use could be taken: no group gets other boxes then.
    if !members.is_empty()
        && let Some(owners) = page_boxes.art_owners(unread, &unread_bounds, elsewhere, &members, &mut checks_left, &mut unfit_checks_left)
    {
        let stand_ins = MemberArt { owners: &owners, ..page_boxes };
        member_art = stand_ins.group_boxes(unread, &unread_bounds, &members, &mut checks_left, &mut unfit_checks_left);
    }
    for ((id, kinds), bounds) in unread.iter().zip(&unread_bounds) {
        let Some((bounds, editing)) = (*bounds).zip(doc.node(*id).cloned()) else {
            return Err("an unread object has no readable bounds".into());
        };
        if !bounds.area().is_finite() || bounds.area() <= 0.0 {
            return Err("an unread object has no readable bounds".into());
        }
        let mut selected = Vec::new();
        let mut page = 0;
        let mut moved = false;
        let mut first_rejection = None;
        let mut with_files = vec![bounds];
        if let Some((_, others)) = member_art.iter().find(|(group, _)| group == id) {
            let mut others = others.clone();
            others.retain(|(_, area)| {
                let taken = member_art.iter().filter(|(group, _)| group != id).flat_map(|(_, files)| files.iter().map(|(_, b)| *b));
                is_free(*area, taken, &art, &by_x, &mut checks_left)
            });
            // Without page art in the group's own box, its objects that the page art doesn't stand in for would be lost.
            let found: BTreeSet<NodeId> = others.iter().map(|(file, _)| *file).collect();
            if page_art_bounds_in(bounds, &art, &by_x).next().is_some() || !draws_besides(&editing, &found, frame.non_printing) {
                with_files.extend(others.into_iter().map(|(_, area)| area));
            }
        }
        // The group's own box alone is next, for when the page art of its files' boxes can't stand in for it.
        let with_files = Some(with_files).filter(|areas| areas.len() > 1);
        let others = elsewhere.iter().filter(|(other, _)| *other == *id).map(|(_, b)| vec![*b]);
        for candidate in with_files.into_iter().chain(std::iter::once(vec![bounds])).chain(others) {
            if candidate.iter().any(|area| live.is_in(*area)) {
                first_rejection.get_or_insert("an unread object's bounds also contain live art");
                continue;
            }
            let candidate_page = match page_of_boxes(&candidate, &destination_pages, &doc.artboards) {
                Ok(page) => page,
                Err(why) => {
                    first_rejection.get_or_insert(why);
                    continue;
                }
            };
            let candidate_selected = art_in_boxes(&candidate, candidate_page, &art, &by_x);
            if candidate_selected.iter().any(|&i| art[i].stateful_ancestor) {
                first_rejection.get_or_insert("an unread object's page art depends on a clipping or appearance ancestor");
                continue;
            }
            if !candidate_selected.is_empty()
                && !page_carries_state(&editing, &candidate_selected.iter().map(|&i| art[i].node.as_ref()).collect::<Vec<_>>())
            {
                first_rejection.get_or_insert("an unread object's appearance is not identifiable in the page art");
                continue;
            }
            if candidate_selected.iter().any(|&i| claimed.range(..art[i].end).next_back().is_some_and(|(_, end)| *end > i)) {
                first_rejection.get_or_insert("one page object matches more than one unread object");
                continue;
            }
            if !candidate_selected.is_empty() {
                selected = candidate_selected;
                page = candidate_page;
                moved = candidate != [bounds];
                break;
            }
        }
        if selected.is_empty() {
            return Err(first_rejection.unwrap_or("an unread object's page art wasn't found in its bounds").into());
        }
        let [mut found, over] = undrawn_in(doc, &editing, frame.non_printing);
        let staying: usize = found.iter().chain(&over).map(|n| count_frames(n, threaded_frames)).sum();
        if count_frames(&editing, threaded_frames) > staying {
            return Err("an unread object holds a frame of threaded type".into());
        }
        copy_page_resources(doc, &mut resources, &selected.iter().map(|&i| art[i].node.as_ref()).collect::<Vec<_>>())?;
        for &i in &selected {
            let mut copy = Node::clone(&art[i].node);
            if let Some(shift) = moves.get(page) {
                copy.transform(*shift, PAGE_MOVE);
            }
            resources.names.relink(&mut copy);
            found.push(Arc::new(reid_page_art(doc, &copy)));
            claimed.insert(i, art[i].end);
            subtree(&art[i].node, copied);
        }
        found.extend(over);
        let replacement = stand_in(&editing, found);
        lost_wraps.add(&editing, &replacement, moved);
        let Some(target) = doc.node_mut(*id) else { return Err("an unread object is missing from its layer".into()) };
        *target = replacement;
        for kind in kinds {
            *counts.entry(kind.clone()).or_default() += 1;
        }
    }
    Ok((counts.into_iter().map(|(kind, count)| format!("{kind} ({count})")).collect(), lost_wraps))
}

/// Most objects of the layers that come in as the page's art where they draw differently from it, or
/// that stay shown though the page leaves them out, and most weighed at a time to find those.
const MAX_DIFFERING: usize = 64;

/// Most times that objects of the same bounds are weighed one by one to find the one that the page
/// leaves out. Each time draws the layers once or twice.
const MAX_TIED_ROUNDS: usize = 8;

/// Most pairs of a patch where the layers and the page differ and a top-level object that may hold
/// it, weighed to find the objects that come in as the page's art or that the page leaves out.
const MAX_PATCH_PAIRS: usize = 4_000_000;

/// The layers as read and at the placed files' other placement (each with its count of text
/// objects the page doesn't draw, and what goes with it), the one that draws closer to the page
/// first. `reflow` as in [`PageView::difference`].
fn closer_first<T>(
    frame: &Frame<'_>,
    view: &mut PageView,
    doc: (Document, usize, T),
    other: Option<(Document, usize, T)>,
    reflow: bool,
) -> Vec<(Document, usize, T)> {
    match other {
        Some(other)
            if view.difference_on_every_page(&other.0, frame.rect, reflow).any < view.difference_on_every_page(&doc.0, frame.rect, reflow).any =>
        {
            vec![other, doc]
        }
        Some(other) => vec![doc, other],
        None => vec![doc],
    }
}

/// `doc`, whose layers draw differently from the page (an object in another color, or one that only
/// one of them draws), with each of its top-level objects that holds such a difference replaced by the
/// page's art in its bounds, when that makes the two look alike → the document and its notes: the
/// comparison's, and how many objects were replaced on each layer (by name, in the layers' order).
/// `None` when only edges or type differ, a difference can't be given to an object
/// ([`differing_objects`]), more than half of the objects (or more than [`MAX_DIFFERING`]) hold one,
/// one of them holds a wrap object, or type other than what the page leaves out of a group (which
/// stays in it, [`undrawn_in`]), the page's art can't replace one of them ([`replace_objects`]), the
/// page's type of a text object that stays is copied into a replacement, or the two still differ.
/// An object that the page leaves out ([`left_out_of_page`]) stays as it is, shown, when the data
/// doesn't say which objects are hidden: it is hidden while the two are compared, and the notes count
/// it too. `shown` is the page's type drawn by the layers' shown text objects and symbol instances.
/// `reflow` as in [`PageView::difference`].
fn keep_differing(
    doc: &Document,
    frame: &Frame<'_>,
    view: &mut PageView,
    threaded_frames: &BTreeSet<NodeId>,
    shown: &[Vec<Arc<Node>>],
    reflow: bool,
) -> Option<(Document, Vec<String>)> {
    /// The top-level objects that the page draws (the outermost objects under a layer or
    /// sublayer), none at 0% opacity or in a layer at 0% opacity, with the name of that layer or
    /// sublayer as the Layers panel shows it and their bounds, a symbol instance's by its symbol's
    /// art (`symbols`). `non_printing` as in [`Frame`].
    fn top_level(nodes: &[Arc<Node>], symbols: &SymbolBoxes<'_>, layer: &str, non_printing: bool, out: &mut Vec<(String, NodeId, Rect)>) {
        for n in nodes.iter().filter(|n| n.visible && n.opacity > 0.0 && on_page(n, non_printing)) {
            match &n.kind {
                NodeKind::Layer { .. } => {
                    let name = Some(n.display_name()).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("<{}>", n.kind_label()));
                    top_level(n.children().map_or(&[], Vec::as_slice), symbols, &name, non_printing, out);
                }
                NodeKind::Path { guide: true, .. } => {}
                _ => {
                    if let Some(b) = n.visual_bounds_with(symbols).filter(|b| b.area().is_finite() && b.area() > 0.0) {
                        out.push((layer.to_string(), n.id, b));
                    }
                }
            }
        }
    }

    // Where only spread edges or type differ, or only the art around the page, no object is
    // replaced.
    let (diff, regions) = view.solid_regions_on_every_page(doc, reflow)?;
    if diff.solid <= MAX_SOLID_DIFFERENCE {
        return None;
    }
    let mut objects = vec![];
    top_level(&doc.layers, &doc.symbol_boxes(), "", frame.non_printing, &mut objects);
    let pages = view.regions(frame.rect);
    objects.retain(|(_, _, b)| pages.iter().any(|page| !b.intersect(*page).is_zero_area()));
    let (targets, left_out) = differing_objects(doc, frame, view, &objects, &regions, reflow)?;
    // A replaced wrap object keeps its wrap options ([`stand_in`]), and the area type is wrapped
    // around the page's art that replaces it. An object inside a replaced group can't keep them, so
    // such a group isn't replaced.
    let mut type_held = BTreeSet::new();
    for id in &targets {
        let node = doc.node(*id)?;
        if matches!(node.kind, NodeKind::Text(_)) {
            return None;
        }
        let mut wraps_inside = false;
        for child in node.children().into_iter().flatten() {
            child.walk(&mut |n| {
                wraps_inside |= n.extras().wrap.is_some();
                if matches!(n.kind, NodeKind::Text(_)) {
                    type_held.insert(n.id);
                }
            });
        }
        if wraps_inside {
            return None;
        }
    }
    let mut kept = doc.clone();
    set_shown(&mut kept, &left_out, false);
    let replace: Vec<(NodeId, Vec<String>)> = targets.iter().map(|id| (*id, vec![])).collect();
    let mut copied = BTreeSet::new();
    // Type that moves because the page's art has a smaller outline is left to the comparison below.
    replace_objects(&mut kept, frame, &replace, &[], threaded_frames, &mut copied).ok()?;
    // An object whose type would go isn't replaced: the page's art that replaces it would hold type
    // the page draws for other text objects too. Type the page leaves out of a group, as an
    // envelope's hidden source type, stays in the group.
    if !type_held.is_empty() {
        kept.walk(|n| {
            type_held.remove(&n.id);
        });
        if !type_held.is_empty() {
            return None;
        }
    }
    // Text objects and symbol instances that stay draw their page type, so copying it would draw it twice.
    if shown.iter().flatten().any(|n| copied.contains(&n.id)) {
        return None;
    }
    resolve_text_wrap(&mut kept).ok()?;
    let mut notes: Vec<String> = compare(frame, view, &kept, reflow).ok()?.into_iter().collect();
    set_shown(&mut kept, &left_out, true);
    for (what, ids) in [(DREW_DIFFERENTLY, &targets), (SHOWN_NOT_ON_PAGE, &left_out)] {
        let mut layers: Vec<(&str, usize)> = vec![];
        for (layer, _, _) in objects.iter().filter(|(_, id, _)| ids.contains(id)) {
            match layers.iter_mut().find(|(name, _)| name == layer) {
                Some((_, count)) => *count += 1,
                None => layers.push((layer.as_str(), 1)),
            }
        }
        if !layers.is_empty() {
            let layers: Vec<String> = layers.into_iter().map(|(layer, count)| format!("{layer} ({count})")).collect();
            notes.push(format!("{what}: {}", layers.join(", ")));
        }
    }
    Some((kept, notes))
}

/// The smallest of `objects` that holds `region`, those in `hidden` left out.
fn smallest_holder<'a>(objects: &'a [(String, NodeId, Rect)], region: Rect, hidden: &BTreeSet<NodeId>) -> Option<&'a (String, NodeId, Rect)> {
    objects.iter().filter(|(_, id, b)| !hidden.contains(id) && inside(region, *b)).min_by(|a, b| a.2.area().total_cmp(&b.2.area()))
}

/// Whether two boxes have the same bounds to [`ART_MARGIN`].
fn same_bounds(a: Rect, b: Rect) -> bool {
    inside(a, b) && inside(b, a)
}

/// The smallest of `objects` that holds `region` and the holders that share its bounds to
/// [`ART_MARGIN`], smallest first, those in `hidden` left out.
fn tied_holders(objects: &[(String, NodeId, Rect)], region: Rect, hidden: &BTreeSet<NodeId>) -> Vec<NodeId> {
    let Some((_, _, smallest)) = smallest_holder(objects, region, hidden) else { return vec![] };
    let mut tied: Vec<(NodeId, f64)> = objects
        .iter()
        .filter(|(_, id, b)| !hidden.contains(id) && inside(region, *b) && same_bounds(*b, *smallest))
        .map(|(_, id, b)| (*id, b.area()))
        .collect();
    tied.sort_by(|a, b| a.1.total_cmp(&b.1));
    tied.into_iter().map(|(id, _)| id).collect()
}

/// The objects that may be left out of the page where it differs in `regions`: those mostly in a
/// patch and smaller than its smallest holder, or else its holders ([`tied_holders`]). The smallest
/// holder of each patch alone when those are more than [`MAX_DIFFERING`]; `None` when the holders
/// are too.
fn first_candidates(objects: &[(String, NodeId, Rect)], regions: &[Rect]) -> Option<BTreeSet<NodeId>> {
    let hidden = BTreeSet::new();
    let mut candidates = BTreeSet::new();
    let mut holders = BTreeSet::new();
    for &region in regions {
        let outer = smallest_holder(objects, region, &hidden);
        holders.extend(outer.map(|(_, id, _)| *id));
        // Touching omitted objects can share a patch inside an unchanged background, and a solid
        // patch can lose several points at its edges on a large page.
        let mut inner = objects
            .iter()
            .filter(|(_, _, b)| region.intersect(*b).area() >= b.area() / 2.0 && outer.is_none_or(|(_, _, bounds)| b.area() < bounds.area()))
            .map(|(_, id, _)| *id)
            .peekable();
        if inner.peek().is_some() {
            candidates.extend(inner);
        } else {
            candidates.extend(tied_holders(objects, region, &hidden));
        }
    }
    if candidates.len() > MAX_DIFFERING {
        candidates = holders;
    }
    (candidates.len() <= MAX_DIFFERING).then_some(candidates)
}

/// The holders of `regions` to test next, those in `hidden` left out: with `together` every one of
/// them ([`tied_holders`]), else one for each patch, the first that isn't in `tried` (or its
/// smallest, so that its patch counts against no other object). Empty when no patch has one left to
/// try. Adds to `tried` those that are tested without another of the same bounds.
fn next_candidates(
    objects: &[(String, NodeId, Rect)],
    regions: &[Rect],
    hidden: &BTreeSet<NodeId>,
    tried: &mut BTreeSet<NodeId>,
    together: bool,
) -> BTreeSet<NodeId> {
    let mut candidates = BTreeSet::new();
    let mut fresh: BTreeSet<NodeId> = BTreeSet::new();
    for &region in regions {
        let tied = tied_holders(objects, region, hidden);
        if together {
            if let [only] = tied.as_slice() {
                tried.insert(*only);
            }
            candidates.extend(tied);
            continue;
        }
        let untried = tied.iter().find(|id| !tried.contains(id));
        fresh.extend(untried);
        candidates.extend(untried.or(tied.first()));
    }
    if !together && fresh.is_empty() {
        return BTreeSet::new();
    }
    tried.extend(fresh);
    candidates
}

/// Finds omitted objects and assigns each remaining difference patch to its smallest holder.
/// Returns the replacement targets and the objects to hide for comparison.
fn differing_objects(
    doc: &Document,
    frame: &Frame<'_>,
    view: &mut PageView,
    objects: &[(String, NodeId, Rect)],
    regions: &[Rect],
    reflow: bool,
) -> Option<(BTreeSet<NodeId>, BTreeSet<NodeId>)> {
    let too_many_pairs = |regions: &[Rect]| regions.len().saturating_mul(objects.len()) > MAX_PATCH_PAIRS;
    if regions.is_empty() || too_many_pairs(regions) {
        return None;
    }
    let most = MAX_DIFFERING.min(objects.len() / 2);
    let mut targets = BTreeSet::new();
    let mut left_out = BTreeSet::new();
    if frame.says_hidden {
        for &region in regions {
            targets.insert(smallest_holder(objects, region, &left_out)?.1);
            if targets.len() > most {
                return None;
            }
        }
        return Some((targets, left_out));
    }

    left_out = left_out_of_page(doc, view, objects, &first_candidates(objects, regions)?, reflow);
    if left_out.len() > most {
        return None;
    }
    let mut without = doc.clone();
    set_shown(&mut without, &left_out, false);
    let (mut diff, mut regions) = view.solid_regions_on_every_page(&without, reflow)?;

    // Test the holders of the remaining patches with the first omissions hidden: all of them at
    // once, then those that share their bounds one at a time.
    let mut tried = BTreeSet::new();
    for round in 0..=MAX_TIED_ROUNDS {
        if !diff.refused(reflow) {
            break;
        }
        if too_many_pairs(&regions) {
            return None;
        }
        let candidates = next_candidates(objects, &regions, &left_out, &mut tried, round == 0);
        if candidates.is_empty() {
            break;
        }
        if candidates.len() > MAX_DIFFERING {
            continue;
        }
        let more = left_out_of_page(&without, view, objects, &candidates, reflow);
        if more.is_empty() {
            continue;
        }
        if left_out.len() + more.len() > most {
            return None;
        }
        set_shown(&mut without, &more, false);
        left_out.extend(more);
        (diff, regions) = view.solid_regions_on_every_page(&without, reflow)?;
    }
    if diff.refused(reflow) {
        if too_many_pairs(&regions) {
            return None;
        }
        for region in regions {
            targets.insert(smallest_holder(objects, region, &left_out)?.1);
            if targets.len() + left_out.len() > most {
                return None;
            }
        }
    }
    Some((targets, left_out))
}

/// Show or hide the objects `ids` of `doc`.
fn set_shown(doc: &mut Document, ids: &BTreeSet<NodeId>, shown: bool) {
    for id in ids {
        if let Some(n) = doc.node_mut(*id) {
            n.visible = shown;
        }
    }
}

/// Finds candidates that can be hidden without a remaining difference in their bounds.
/// A difference contained by a smaller candidate counts only against that smaller object and others
/// its size (to [`ART_MARGIN`]) or smaller. Objects with text wrap or descendants with text wrap
/// stay visible.
fn left_out_of_page(
    doc: &Document,
    view: &mut PageView,
    objects: &[(String, NodeId, Rect)],
    candidates: &BTreeSet<NodeId>,
    reflow: bool,
) -> BTreeSet<NodeId> {
    if candidates.is_empty() {
        return BTreeSet::new();
    }
    let wraps = |id: NodeId| {
        let mut wraps = false;
        if let Some(n) = doc.node(id) {
            n.walk(&mut |n| wraps |= n.extras().wrap.is_some());
        }
        wraps
    };
    let mut without = doc.clone();
    set_shown(&mut without, candidates, false);
    let Some((_, regions)) = view.solid_regions_on_every_page(&without, reflow) else { return BTreeSet::new() };
    let bounds: Vec<(NodeId, Rect)> = objects.iter().filter(|(_, id, _)| candidates.contains(id)).map(|(_, id, b)| (*id, *b)).collect();
    if regions.len().saturating_mul(bounds.len()) > MAX_PATCH_PAIRS {
        return BTreeSet::new();
    }
    // Record the smallest candidate that holds each difference.
    let regions: Vec<(Rect, Option<Rect>)> = regions
        .into_iter()
        .map(|region| (region, bounds.iter().map(|(_, b)| *b).filter(|b| inside(region, *b)).min_by(|a, b| a.area().total_cmp(&b.area()))))
        .collect();
    let differs = |b: Rect| regions.iter().any(|(region, holder)| counts_against(b, *holder) && !region.intersect(b).is_zero_area());
    bounds.iter().filter(|(id, b)| !differs(*b) && !wraps(*id)).map(|(id, _)| *id).collect()
}

/// Whether a difference whose smallest candidate is `holder` also counts against an object of
/// `bounds`: one no larger than the holder, or of the same bounds. One that no candidate holds
/// counts against every object.
fn counts_against(bounds: Rect, holder: Option<Rect>) -> bool {
    holder.is_none_or(|holder| holder.area() >= bounds.area() || same_bounds(bounds, holder))
}

/// The places (among the envelopes of type, as read) of the live envelopes of type in `places`
/// (each with its id) that `held` doesn't list.
fn free_places(places: &[(NodeId, usize)], held: &BTreeSet<NodeId>) -> Vec<usize> {
    places.iter().filter(|(id, _)| !held.contains(id)).map(|(_, place)| *place).collect()
}

/// The layers of [`drawn_or_trusted`] and [`keep_differing_typed`]: `doc`, `unseen` text objects of it
/// taken out; the placed files' other placement of it, when it has one, with how many of its text
/// objects were; the moves that make it, as [`elsewhere`] takes them; the live envelopes with what each
/// took the place of (see [`ai::Structure::envelopes_drawn`]) and the note for when that is put back;
/// and the place of each live envelope of type among the envelopes of type, by its id.
struct Placements<'a> {
    doc: &'a Document,
    unseen: usize,
    other: Option<(&'a Document, usize)>,
    placed: &'a [(NodeId, Affine)],
    drawn: &'a [(NodeId, Vec<Node>, &'a str)],
    places: &'a [(NodeId, usize)],
}

/// [`keep_differing`] of the placement of `layers` that draws closer to the page, the envelopes of
/// type the page holds against that placement ([`held_back`], each placement weighed on its own: the
/// other one draws placed files elsewhere, under or over the envelopes) having their drawn art and
/// hidden type back; and where none of the placements' differing objects can then come in as the
/// page's art, every envelope of type: the document, how many of its text objects were taken out,
/// its notes, and whether an envelope of type got its drawn art back. A placement that draws as the
/// page with only the envelopes the page holds put back is used as it is, as one with all the live
/// envelopes' drawn art put back would have been ([`drawn_or_trusted`]): nothing in it differs to
/// come in as the page's art. `free` is set to the places of those the page doesn't hold against
/// the layers as read. `shown` includes page type drawn by symbol instances or patterns' tiles, or
/// matched to outlines.
#[allow(clippy::too_many_arguments)]
fn keep_differing_typed(
    frame: &Frame<'_>,
    view: &mut PageView,
    layers: &Placements<'_>,
    threaded_frames: &BTreeSet<NodeId>,
    shown: &[Vec<Arc<Node>>],
    reflow: bool,
    free: &mut Option<Vec<usize>>,
) -> Option<(Box<Document>, usize, Vec<String>, bool)> {
    let held = held_back(frame, view, layers.doc, layers.drawn, reflow);
    *free = Some(free_places(layers.places, &held));
    // The other placement weighs and gets back the drawn art as it is there.
    let drawn_other = if layers.other.is_some() { drawn_elsewhere(layers.drawn, layers.placed) } else { vec![] };
    let held_other = layers.other.map(|(other, _)| held_back(frame, view, other, &drawn_other, reflow));
    let all: BTreeSet<NodeId> = layers.places.iter().map(|(id, _)| *id).collect();
    let fewer = held.len() < all.len() || held_other.as_ref().is_some_and(|h| h.len() < all.len());
    let mut tries = vec![];
    if fewer {
        tries.push((held, held_other));
    }
    tries.push((all.clone(), Some(all.clone())));
    tries.into_iter().find_map(|(held, held_other)| {
        // Each placement with what it put back: whether an envelope of type, and whether only some.
        let mut base = layers.doc.clone();
        let typed = (type_drawn(&mut base, layers.drawn, &held), held.len() < all.len());
        let other = layers.other.map(|(other, unseen)| {
            let (mut other, held) = (other.clone(), held_other.as_ref().unwrap_or(&held));
            let typed = (type_drawn(&mut other, &drawn_other, held), held.len() < all.len());
            (other, unseen, typed)
        });
        let placements = closer_first(frame, view, (base, layers.unseen, typed), other, reflow);
        placements.into_iter().find_map(|(base, unseen, (typed, some))| {
            if some && let Ok(notes) = compare(frame, view, &base, reflow) {
                return Some((Box::new(base), unseen, notes, typed));
            }
            keep_differing(&base, frame, view, threaded_frames, shown, reflow).map(|(kept, notes)| (Box::new(kept), unseen, notes, typed))
        })
    })
}

/// Copy page drawing IDs, including mask art outside the ordinary child tree.
pub(super) fn reid_page_art(doc: &mut Document, source: &Node) -> Node {
    let mut copy = doc.reid(source);
    if let Some(mask) = &mut copy.extras_mut().mask {
        mask.art = Arc::new(reid_page_art(doc, &mask.art));
    }
    if let Some(children) = copy.children_mut() {
        for child in children {
            let node = reid_page_art_masks(doc, child);
            *child = Arc::new(node);
        }
    }
    copy
}

fn reid_page_art_masks(doc: &mut Document, source: &Node) -> Node {
    let mut copy = source.clone();
    if let Some(mask) = &mut copy.extras_mut().mask {
        mask.art = Arc::new(reid_page_art(doc, &mask.art));
    }
    if let Some(children) = copy.children_mut() {
        for child in children {
            *child = Arc::new(reid_page_art_masks(doc, child));
        }
    }
    copy
}

/// The page's shown and hidden type, the boxes of the symbol instances' type, and whether VectorCraft wrote the
/// file's editing data.
type PageType<'a> = ([&'a [Vec<Arc<Node>>]; 2], &'a InstanceType, bool);

/// The fallback reason when matching page type to story lines runs out of work.
const STORY_LINE_WORK_EXHAUSTED: &str = "it has too much type to match with its page";

/// What goes into each of `infos`' slots, and whether the type is all made from the file's text
/// document. When the text document makes the type of every text object that shows and outlines
/// aren't requested, each slot takes its own made type. A shown text object of a story that draws
/// nothing ([`Story::draws_nothing`]) has no type to make, so it doesn't stop that: it takes only page
/// type that no made type takes ([`made_only`]). When there is one, the type isn't all made if a shown
/// slot takes page type or no made type has words. In editing data VectorCraft wrote (`own_data`), type
/// the text document can't hold is outlines on the layers, so a blank story's slot takes no page type.
/// The comparison uses `own` to get the shown page text
/// outside placed files and visible symbol instances' type. Type laid out again
/// may differ from the page's, including when the file's font isn't installed. Otherwise see
/// [`plan`], which matches slots by position using the supplied shown and hidden page lists.
/// Returns an error before matching if the plan needs the shown list and it still contains type
/// drawn by a symbol instance, or if an unmade hidden slot could take an instance's hidden type.
fn slot_content(
    infos: &[SlotInfo],
    (stories, made): (&[Option<Arc<Story>>], Vec<Option<super::plan::Made>>),
    placement: (Option<(f64, f64)>, Affine),
    own: Option<impl FnOnce() -> Result<Vec<Vec<Arc<Node>>>, &'static str>>,
    (mut pages, instances, own_data): PageType<'_>,
    notes: &mut Vec<String>,
    line_work: usize,
) -> Result<(Vec<Content>, bool, FlowedPathMatches), String> {
    let (template, to_doc) = placement;
    if own_data && !hidden_slot_unread(infos, stories, &made) {
        pages[1] = &[];
    }
    instances.check_hidden(infos, &made, pages[1])?;
    if let Some(own) = own.filter(|_| made_or_blank(infos, stories, &made)) {
        let own = own()?;
        let (all, words) = (readable_all(infos, &made), shows_made_words(infos, &made));
        let (mut content, flowed) = made_only(infos, stories, made, [&own, pages[1]], !own_data, notes);
        let from_page = |(i, c): (&SlotInfo, &Content)| i.shown && i.look.is_none() && matches!(c, Content::Page(parts) if !parts.is_empty());
        let all_made = all || (words && !infos.iter().zip(&content).any(from_page));
        settle_blank_stories(infos, stories, template, to_doc, &mut content, notes);
        return Ok((content, all_made, flowed));
    }
    // The page's type is matched with every text object whose type isn't made, and weighed against
    // where every made one draws: that has its limits (the slots of type that looks draw are within
    // them, see `build_from`). A file whose text document makes all but a few text objects is
    // matched only with those few (#9176).
    // The page draws no type of a blend's key objects.
    let open = infos.iter().zip(&made).filter(|(i, m)| i.look.is_none() && !i.key && m.is_none()).count();
    let shown = pages[0].len();
    if open > MAX_SLOTS || open.saturating_mul(shown) > MAX_PAIRS || infos.len().saturating_mul(shown) > MAX_PLACE_PAIRS {
        return Err("it has too many text objects".into());
    }
    if shows_instance_type(pages[0], instances.shown())? {
        return Err(SYMBOL_TYPE_SHARED_PAGE.into());
    }
    let mut content = plan(infos, stories, made, placement, pages, notes, line_work).map_err(|OutOfWork| STORY_LINE_WORK_EXHAUSTED.to_string())?;
    settle_blank_stories(infos, stories, template, to_doc, &mut content, notes);
    Ok((content, false, vec![]))
}

/// Do the slots of `infos` that show all have a blank story, for which the page has no type? Stories past
/// the size limit aren't read.
fn only_empty_shown(infos: &[SlotInfo], read: &mut StoryReads<'_>) -> bool {
    read.size_of_all(infos) <= MAX_TEXT && infos.iter().zip(read.stories(infos)).all(|(i, s)| !i.shown || s.is_some_and(|s| s.is_blank()))
}

/// Has only the page the outlines of type of `doc`, whose layers' text slots are `infos`: is there a
/// text object that shows, one in the opacity masks of what shows or one in a pattern that paints an
/// object? The type of symbols isn't looked at: those whose type shows are left out one by one. In
/// editing data VectorCraft wrote (`own_data`, read from `data`), type counts only where its story has
/// outlines ([`Story::has_outlines`]), and white space only where its characters or something else paint
/// it too ([`self_painted_type`]).
fn outlines_on_page(
    doc: &Document,
    infos: &[SlotInfo],
    own_data: bool,
    data: &[u8],
    text: &mut ReadText,
    page_widths: &vectorcraft_pdf::PageWidths,
) -> bool {
    let in_tiles = tiles_show_type(doc);
    let found = in_tiles || infos.iter().any(|i| i.shown) || doc.layers.iter().any(|l| masks_show_type(l));
    if !found || !own_data {
        return found;
    }
    let mut elsewhere = vec![];
    doc.layers.iter().for_each(|l| shown_mask_slots(l, &mut elsewhere));
    if in_tiles {
        tile_slots(doc, &mut elsewhere);
    }
    let mut read = StoryReads::of(text.texts(data, page_widths));
    // The stories' sizes are held to the limit before any is decoded.
    if read.size_of_all(infos.iter().chain(&elsewhere)) > MAX_TEXT {
        return true;
    }
    let self_painted = self_painted_type(doc);
    let painted = |i: &SlotInfo, s: &Story| !s.is_blank() || !self_painted.contains(&i.id) || s.is_filled(own_data) || s.is_stroked(own_data);
    let drawn = |(i, s): (&SlotInfo, Option<Arc<Story>>)| s.is_none_or(|s| s.has_outlines(own_data) && painted(i, &s));
    infos.iter().zip(read.stories(infos)).filter(|(i, _)| i.shown).any(drawn) || elsewhere.iter().zip(read.stories(&elsewhere)).any(drawn)
}

/// Is the type of a slot that doesn't show neither made nor a blank story's? The slots in a blend's
/// key objects don't count: the page never draws their type.
fn hidden_slot_unread(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], made: &[Option<super::plan::Made>]) -> bool {
    let blank = |s: &Option<Arc<Story>>| s.as_ref().is_some_and(|s| s.is_blank());
    infos.iter().zip(stories).zip(made).any(|((i, s), m)| !i.shown && !i.key && m.is_none() && !blank(s))
}

/// The threads of the text objects `made` (story, frame and id of each, sorted): each story in
/// several frames, with its frames in order (the first holds the story).
fn threads_of(made: &[(u32, usize, NodeId)]) -> Vec<(u32, Vec<NodeId>)> {
    made.chunk_by(|a, b| a.0 == b.0)
        .filter(|thread| thread.len() > 1)
        .map(|thread| (thread[0].0, thread.iter().map(|(_, _, id)| *id).collect()))
        .collect()
}

/// The frames of `threads` that an unread object can't take with it: those of a thread whose story draws
/// nothing ([`Story::draws_nothing`]) may go.
fn held_frames(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], threads: &[(u32, Vec<NodeId>)]) -> BTreeSet<NodeId> {
    let empty: BTreeSet<u32> =
        infos.iter().zip(stories).filter(|(_, s)| s.as_ref().is_some_and(|s| s.draws_nothing())).filter_map(|(i, _)| i.story).collect();
    threads.iter().filter(|(story, _)| !empty.contains(story)).flat_map(|(_, ids)| ids.iter().copied()).collect()
}

/// `threads` as `doc`'s text threads, and the frames of the threads added. With `replaced` (unread
/// objects were replaced by page art), the frames they took with them (`frames` that `doc` no longer
/// has, only those of a story that draws nothing) are left out, and so is a thread left with one frame.
fn add_threads(doc: &mut Document, threads: Vec<(u32, Vec<NodeId>)>, frames: &BTreeSet<NodeId>, replaced: bool) -> BTreeSet<NodeId> {
    let present = replaced.then(|| doc.index_paths(frames.iter().copied()));
    let mut threaded = BTreeSet::new();
    for (_, mut ids) in threads {
        if let Some(present) = &present {
            ids.retain(|id| present.contains_key(id));
        }
        if ids.len() > 1 {
            threaded.extend(ids.iter().copied());
            doc.text_threads.push(ids);
        }
    }
    threaded
}

/// The slots of blank stories (nothing but spaces and line ends) that neither the text document nor
/// the page fills: point type that draws nothing has nothing to keep, so it is left out without
/// a note, as VectorCraft's Type tool discards empty point type (#85, #154); area type and type on a
/// path that draw nothing come in as an empty text object with their frame or path, as the Type tool
/// keeps such an empty frame, also where the page's type went to another text object (`Merged`). An
/// empty frame draws nothing, so the page can't show it: it is kept without being weighed against the
/// page (`prune_unseen` would take it out), and so are the later frames of its thread, which the
/// text document makes empty. The type made of a blank story that draws something
/// ([`Story::draws_nothing`]) is kept without being weighed too. Type that a look draws is left as it is.
fn settle_blank_stories(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    template: Option<(f64, f64)>,
    to_doc: Affine,
    content: &mut [Content],
    notes: &mut Vec<String>,
) {
    // The stories whose first frame came in as an empty frame: their later frames stay with it.
    let mut kept = BTreeSet::new();
    // Which blank stories stay is known only here, after the notes on the made type are added.
    let mut left_out = TypeNotes::default();
    for ((story, info), c) in stories.iter().zip(infos).zip(content.iter_mut()) {
        let Some(story) = story.as_ref().filter(|s| s.is_blank() && info.look.is_none()) else { continue };
        let unfilled = match c {
            Content::Empty => true,
            Content::Page(parts) => parts.is_empty(),
            Content::Made(_, _, seen) => {
                *seen |= !story.draws_nothing();
                false
            }
            Content::Merged => false,
        };
        if story.blank_point(info.frame) {
            if unfilled {
                *c = Content::Merged;
            }
        } else if (unfilled || matches!(c, Content::Merged))
            && let Some((node, region)) = template.and_then(|t| super::plan::blank_frame(info, story, t, to_doc, &mut left_out))
        {
            *c = Content::Made(node, region.filter(|_| info.shown), true);
            kept.extend(info.story);
        }
    }
    left_out.add_to(notes);
    for (info, c) in infos.iter().zip(content.iter_mut()) {
        if let Content::Made(_, _, seen) = c
            && info.frame > 0
            && info.look.is_none()
            && info.story.is_some_and(|s| kept.contains(&s))
        {
            *seen = true;
        }
    }
}

/// The document [`drawn_or_trusted`] uses, the notes to add, and the envelopes of type it keeps back.
type UsedLayers = (Box<Document>, Vec<String>, Option<BTreeSet<NodeId>>);

/// Neither placement of `layers` draws as the page with its live envelopes (`why`, and why the other
/// one doesn't): the document to use, the notes to add, and the envelopes of type it keeps back. That is
/// a placement that draws as the page with its envelopes' drawn art put back ([`with_drawn_art`]), the
/// one closer to the page when both do; at the other one, the envelopes that needn't go back stay live
/// ([`with_less_drawn_art`]). Else, with `trust`, it is a placement as it is but for the envelopes of type
/// the page holds against it ([`held_back`]), which keep their drawn art ([`type_drawn`]) and are the ones
/// returned: the placement that then draws closer to the page ([`closer_first`]). `None` without either.
/// The envelope note is added unless `notes` has it.
fn drawn_or_trusted(
    frame: &Frame<'_>,
    view: &mut PageView,
    layers: &Placements<'_>,
    notes: &[String],
    trust: bool,
    (why, why_other): (&str, Option<&str>),
    reflow: bool,
) -> Option<UsedLayers> {
    let unseen_note = |n: usize| (n > 0).then(|| format!("{n} {UNSEEN_TEXT}"));
    // The other placement gets back the drawn art as it is there.
    let drawn_other = if layers.other.is_some() { drawn_elsewhere(layers.drawn, layers.placed) } else { vec![] };
    let first = with_drawn_art(frame, view, (layers.doc, layers.unseen), layers.drawn, reflow);
    let other = layers.other.and_then(|live| Some((live, with_drawn_art(frame, view, live, &drawn_other, reflow)?)));
    let mut off = |doc: &Document| view.difference_on_every_page(doc, frame.rect, reflow).any;
    let other = other.filter(|(_, (other, ..))| first.as_ref().is_none_or(|(first, ..)| off(other) < off(first)));
    let closest = match other {
        Some((live, all)) => Some(with_less_drawn_art(frame, view, live, &drawn_other, reflow).unwrap_or(all)),
        None => first,
    };
    if let Some((doc, unseen, (says, note))) = closest {
        let mut envelope: Vec<String> = vec![];
        for say in says {
            if !notes.iter().chain(&envelope).any(|n| n == say) {
                envelope.push(say.to_string());
            }
        }
        return Some((Box::new(doc), envelope.into_iter().chain(unseen_note(unseen)).chain(note).collect(), None));
    }
    if !trust {
        return None;
    }
    let mut as_trusted = |(doc, unseen): (&Document, usize), drawn: &[(NodeId, Vec<Node>, &str)], why| {
        let mut doc = doc.clone();
        let held = held_back(frame, view, &doc, drawn, reflow);
        let typed = type_drawn(&mut doc, drawn, &held);
        (doc, unseen, (held, typed, why))
    };
    let first = as_trusted((layers.doc, layers.unseen), layers.drawn, why);
    let other = layers.other.map(|other| as_trusted(other, &drawn_other, why_other.unwrap_or(why)));
    let (doc, unseen, (held, typed, why)) = closer_first(frame, view, first, other, reflow).into_iter().next()?;
    let typed = typed.then(|| ai::ENVELOPE_TYPE_DRAWN.to_string()).filter(|n| !notes.contains(n));
    let trusted = format!("{why}: they come from its editing data all the same");
    Some((Box::new(doc), typed.into_iter().chain(unseen_note(unseen)).chain([trusted]).collect(), Some(held)))
}

/// A document that draws as the page once the drawn art of its live envelopes is put back: with how many
/// of its text objects are taken out, and the notes of the envelopes and of the comparison.
type PutBack<'a> = (Document, usize, (Vec<&'a str>, Vec<String>));

/// The layers `doc`, `unseen` text objects of them taken out, with each live envelope that `drawn` lists
/// (as [`Placements::drawn`] does) replaced by the drawn art it took the place of, when they then draw as
/// the page. Layers with none of the envelopes aren't drawn.
fn with_drawn_art<'a>(
    frame: &Frame<'_>,
    view: &mut PageView,
    (doc, unseen): (&Document, usize),
    drawn: &[(NodeId, Vec<Node>, &'a str)],
    reflow: bool,
) -> Option<PutBack<'a>> {
    let mut put_back = doc.clone();
    // Each envelope still there, in place of the art it took the place of.
    let there: Vec<&(NodeId, Vec<Node>, &'a str)> = drawn.iter().filter(|(id, ..)| put_back.node(*id).is_some()).collect();
    if there.is_empty() {
        return None;
    }
    let inside = inside_of(&put_back, there.iter().map(|(id, ..)| *id));
    let outermost = there.iter().filter(|(id, ..)| !inside.contains(id)).map(|(id, art, _)| (*id, art.clone())).collect();
    put_back.insert_beside(outermost, true).ok()?;
    // The type in the masks of the art put back is laid out like the rest.
    relayout_stored(&mut put_back);
    let more = prune_unseen(frame, view, &mut put_back, reflow);
    let note = compare(frame, view, &put_back, reflow).ok()?;
    let says = there.into_iter().map(|(.., say)| *say).collect();
    Some((put_back, unseen + more, (says, note)))
}

/// The nodes inside the envelopes `ids` of `doc`. An envelope inside another one goes with its drawn art:
/// only the outermost are put back (a place inside another place fails [`Document::insert_beside`]).
fn inside_of(doc: &Document, ids: impl Iterator<Item = NodeId>) -> std::collections::HashSet<NodeId> {
    let mut inside = std::collections::HashSet::new();
    for n in ids.filter_map(|id| doc.node(id)) {
        n.walk(&mut |c| {
            if c.id != n.id {
                inside.insert(c.id);
            }
        });
    }
    inside
}

/// [`with_drawn_art`] for only some of the envelopes, where the page doesn't hold every envelope of type
/// against the layers ([`held_back`]): the ones it does, and where the layers still don't draw as the page,
/// the envelopes of other objects too.
fn with_less_drawn_art<'a>(
    frame: &Frame<'_>,
    view: &mut PageView,
    live: (&Document, usize),
    drawn: &[(NodeId, Vec<Node>, &'a str)],
    reflow: bool,
) -> Option<PutBack<'a>> {
    let held = held_back(frame, view, live.0, drawn, reflow);
    let of_type = |say: &str| say == ai::ENVELOPE_TYPE_DRAWN;
    if !drawn.iter().any(|(id, _, say)| of_type(say) && !held.contains(id) && live.0.node(*id).is_some()) {
        return None;
    }
    let some =
        |others: bool| -> Vec<_> { drawn.iter().filter(|(id, _, say)| if of_type(say) { held.contains(id) } else { others }).cloned().collect() };
    let (held_only, more) = (some(false), some(true));
    let tried = with_drawn_art(frame, view, live, &held_only, reflow);
    tried.or_else(|| if more.len() > held_only.len() { with_drawn_art(frame, view, live, &more, reflow) } else { None })
}

/// The live envelopes of type in `drawn` (as [`drawn_or_trusted`] takes them) that the page holds
/// against the layers `doc`, which don't draw as it even with every live envelope's drawn art put
/// back: by their ids, those where the layers don't draw as the page. The envelope and its drawn art
/// are drawn together on a layer of their own, without the rest of the layers, on the page check's
/// drawing of each page they lie on: in the pixels they ink there, the layers with the envelope may
/// differ from the page in no more than the envelope's own check allows against its drawn art (at
/// all, and with all their neighbors, away from type: [`compare`]); and in the order they were
/// read, the envelopes that stay live may differ there in no more of each page together than half
/// of what the page check allows (a budget of the same size as the one their own checks share, kept
/// apart from it). Art that differs elsewhere on the page doesn't hold them. One the layers don't
/// draw where it is and as itself ([`drawn_in_place`]) is held, wherever it lies: drawn on its own,
/// it would be weighed elsewhere than it draws, or on pixels a clip or mask hides, and what holds it
/// can draw it onto a page from off it. Another envelope on no page stays live, as the page check
/// doesn't see it, unless the page holds all the art that prints ([`Frame::whole`]), where art past
/// it is compared too: there one reaching past the page is held. Past [`MAX_WEIGHED`] of them on
/// the pages, or where the page check can't weigh one, they are all held.
fn held_back(frame: &Frame<'_>, view: &mut PageView, doc: &Document, drawn: &[(NodeId, Vec<Node>, &str)], reflow: bool) -> BTreeSet<NodeId> {
    let typed: Vec<(NodeId, &Node, &Node)> = drawn
        .iter()
        .filter(|(_, _, say)| *say == ai::ENVELOPE_TYPE_DRAWN)
        .filter_map(|(id, art, _)| Some((*id, doc.node(*id)?, art.last()?)))
        .collect();
    let all: BTreeSet<NodeId> = typed.iter().map(|(id, ..)| *id).collect();
    if all.is_empty() {
        return all;
    }
    let pages = view.regions(frame.rect);
    let past = |b: Rect| frame.whole && !frame.rect.inflate(PAST_THE_PAGE, PAST_THE_PAGE).contains_rect(b);
    let mut held = BTreeSet::new();
    let mut in_place = std::collections::HashMap::new();
    drawn_in_place(&doc.layers, &all, true, &mut in_place);
    // Those the page check sees, by the boxes of the envelope and its drawn art.
    let mut seen = vec![];
    for (id, live, art) in typed {
        if !in_place.get(&id).copied().unwrap_or(false) {
            held.insert(id);
            continue;
        }
        match craft_geom::union_opt(live.visual_bounds(), art.visual_bounds()) {
            Some(b) if past(b) => {
                held.insert(id);
            }
            Some(b) if pages_touched(b, &pages, 1.0).is_empty() => {}
            _ => seen.push((id, live, art)),
        }
    }
    if seen.len() > MAX_WEIGHED {
        return all;
    }
    // The pixels of each page where the envelopes that stay live differ from it: at all, and with
    // all their neighbors.
    let mut spent = vec![(0usize, 0usize); pages.len()];
    for (id, live, art) in seen {
        // The envelope and its drawn art, shown, on a layer of their own in `doc`.
        let mut nodes: Vec<Arc<Node>> = [live, art].into_iter().cloned().map(Arc::new).collect();
        for n in &mut nodes {
            let n = Arc::make_mut(n);
            (n.visible, n.opacity) = (true, 1.0);
        }
        let mut one = doc.clone();
        let mut layer = Node::layer(NodeId(0), "", vectorcraft_doc::LayerColor::Preset(0));
        if let Some(children) = layer.children_mut() {
            *children = nodes;
        }
        one.layers = vec![Arc::new(layer)];
        let bounds = vectorcraft_render::encode::art_bounds(&one);
        if bounds.is_some_and(past) {
            held.insert(id);
            continue;
        }
        let on = bounds.map_or(vec![], |b| pages_touched(b, &pages, 1.0));
        let most = bounds.map_or(0.0, ai::fitted_any);
        let mut added = spent.clone();
        let mut fits = true;
        for (i, ink) in view.inked(&one, &on) {
            let Some((any, solid)) = view.differing_in(doc, i, &ink, reflow) else { return all };
            let inked = ink.iter().filter(|p| **p).count() as f64;
            let pixels = ink.len().max(1) as f64;
            let Some((a, s)) = added.get_mut(i) else { return all };
            *a += any;
            *s += solid;
            fits &= any as f64 <= inked * most
                && solid as f64 <= inked * ai::ENVELOPE_MAX_SOLID
                && *a as f64 <= pixels * MAX_DIFFERENCE / 2.0
                && *s as f64 <= pixels * MAX_SOLID_DIFFERENCE / 2.0;
        }
        if fits {
            spent = added;
        } else {
            held.insert(id);
        }
    }
    held
}

/// Which of the objects `ids` among `nodes` (or what they hold) are drawn where they are and as
/// themselves (`plain`: so far, above `nodes`), into `out` by id: under layers and groups that
/// neither clip them, mask them nor have an appearance of their own (whose effects can move or copy
/// them), and in no envelope, repeat, blend or other object that draws what it holds elsewhere or
/// more than once.
fn drawn_in_place(nodes: &[Arc<Node>], ids: &BTreeSet<NodeId>, plain: bool, out: &mut std::collections::HashMap<NodeId, bool>) {
    for n in nodes {
        if ids.contains(&n.id) {
            out.insert(n.id, plain);
        }
        let Some(children) = n.children() else { continue };
        let keeps = match n.kind {
            NodeKind::Layer { clip, .. } | NodeKind::Group { clip, .. } => {
                !clip && n.appearance == vectorcraft_doc::Appearance::default() && n.extras().mask.is_none()
            }
            _ => false,
        };
        drawn_in_place(children, ids, plain && keeps, out);
    }
}

/// Put each live envelope of type in `drawn` (as [`drawn_or_trusted`] takes them) that `doc` still
/// has and `held` lists back as its hidden type and its drawn art: whether one was. An envelope of
/// type opens live only where the page doesn't hold it against the layers ([`held_back`]), so where
/// they don't draw as the page though they are used all the same (the editing data trusted, or the
/// objects that differ come in as the page's art), one the page holds against them keeps its drawn
/// art.
fn type_drawn(doc: &mut Document, drawn: &[(NodeId, Vec<Node>, &str)], held: &BTreeSet<NodeId>) -> bool {
    let back = |(id, _, say): &&(NodeId, Vec<Node>, &str)| *say == ai::ENVELOPE_TYPE_DRAWN && held.contains(id) && doc.node(*id).is_some();
    let inside = inside_of(doc, drawn.iter().filter(back).map(|(id, ..)| *id));
    let typed: Vec<(NodeId, Vec<Node>)> =
        drawn.iter().filter(back).filter(|(id, ..)| !inside.contains(id)).map(|(id, art, _)| (*id, art.clone())).collect();
    if typed.is_empty() || doc.insert_beside(typed, true).is_err() {
        return false;
    }
    // The type put back is still marked as made from the text document, which the rest no longer
    // is once the page has weighed it ([`prune_unseen`]).
    unmark(&mut doc.layers, true, true, false, &mut vec![]);
    relayout_stored(doc);
    true
}

/// `doc` with the placed files `placed` lists at their other placement (see
/// [`ai::Structure::placed_elsewhere`]), those in opacity masks included: each image's transform
/// followed by its move. `None` when no listed image survives replacement. The listed images all move
/// together, on the layers and in masks, and so do their copies with ids of their own, as in mask art
/// copied for each object it masks ([`placed_image`]).
#[inline(never)]
fn elsewhere(doc: &Document, placed: &[(NodeId, Affine)]) -> Option<Box<Document>> {
    let mut doc = moved_elsewhere(doc, placed)?;
    // Area type wrapped around a moved image flows around it where it now is.
    relayout_wrapped(&mut doc);
    relayout_stored(&mut doc);
    Some(doc)
}

/// [`elsewhere`], with area type still laid out around the images' first placement: for a look at where the
/// placed files are.
#[inline(never)]
fn moved_elsewhere(doc: &Document, placed: &[(NodeId, Affine)]) -> Option<Box<Document>> {
    if placed.is_empty() {
        return None;
    }
    let layers = PlacedMoves::new(placed).layers_of(doc);
    if layers.is_empty() {
        return None;
    }
    let mut doc = Box::new(doc.clone());
    put_layers(&mut doc, layers);
    Some(doc)
}

/// `layers`, each with its index, in place of those of `doc`.
fn put_layers(doc: &mut Document, layers: Vec<(usize, Arc<Node>)>) {
    for (i, layer) in layers {
        if let Some(slot) = doc.layers.get_mut(i) {
            *slot = layer;
        }
    }
}

/// What `list`, by the ids of the placed files' images, has for the image `n`: for a copy that isn't listed
/// itself, what it has for the image it was copied from ([`vectorcraft_doc::NodeExtras::placed_image`]).
fn placed_image<'a, T>(n: &Node, list: &'a std::collections::HashMap<NodeId, T>) -> Option<&'a T> {
    list.get(&n.id).or_else(|| list.get(&n.extras().placed_image?))
}

/// [`placed_documents`] of `doc`, whose placed files are where they stay, and then the marks that
/// [`placed_image`] reads cleared, when a list names a placed file.
fn settle_placed(doc: &mut Document, placed: &[(NodeId, Affine)], pages: &[ai::PlacedPage], eps: &[ai::PlacedEps]) {
    placed_documents(doc, pages, eps);
    if !(placed.is_empty() && pages.is_empty() && eps.is_empty()) {
        let layers = PlacedMoves { forget: true, ..PlacedMoves::new(&[]) }.layers_of(doc);
        put_layers(doc, layers);
    }
}

/// `drawn`, the live envelopes with their drawn art (as [`drawn_or_trusted`] takes them), with that art at
/// the placed files' other placement: an envelope of type has the opacity mask of its drawn art, whose placed
/// files are at that placement in [`elsewhere`]'s layers.
fn drawn_elsewhere<'a>(drawn: &[(NodeId, Vec<Node>, &'a str)], placed: &[(NodeId, Affine)]) -> Vec<(NodeId, Vec<Node>, &'a str)> {
    // The art stands where its envelope does, in a layer at least.
    let art: Vec<Vec<Arc<Node>>> = drawn.iter().map(|(_, art, _)| art.iter().cloned().map(Arc::new).collect()).collect();
    let mut moves = PlacedMoves::new(placed);
    let mut moved = |n: &Arc<Node>| moves.made_in(n, 2).map_or_else(|| Node::clone(n), Arc::unwrap_or_clone);
    drawn.iter().zip(&art).map(|((id, _, say), art)| (*id, art.iter().map(&mut moved).collect(), *say)).collect()
}

/// The deepest level [`PlacedMoves`] looks at, a layer being the first and the art of an opacity mask one
/// below the object it masks: past what the reader of the editing data nests.
pub(super) const MAX_PLACED_DEPTH: usize = 320;

#[cfg(test)]
thread_local! {
    /// How many objects [`PlacedMoves::made_in`] has looked at on this thread.
    static PLACED_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The moves of the placed files' images to their other placement, all made in one walk of the document,
/// however many they are: on the layers and in the art of opacity masks.
pub(super) struct PlacedMoves {
    /// By the image's id, as [`placed_image`] looks them up.
    shifts: std::collections::HashMap<NodeId, Affine>,
    /// Clear the images' marks too ([`settle_placed`]).
    forget: bool,
    /// The mask art looked at, by where it is, with what its moves made of it (`None`: it has none). The
    /// frames of one text object share their mask's art, which is looked at once and stays shared.
    masks: std::collections::HashMap<*const Node, Option<Arc<Node>>>,
}

impl PlacedMoves {
    fn new(placed: &[(NodeId, Affine)]) -> Self {
        let mut shifts = std::collections::HashMap::with_capacity(placed.len());
        for (id, shift) in placed {
            shifts.entry(*id).and_modify(|s| *s *= *shift).or_insert(*shift);
        }
        Self { shifts, forget: false, masks: Default::default() }
    }

    /// The layers of `doc` that [`Self::made_in`] makes others of, each with its index.
    fn layers_of(mut self, doc: &Document) -> Vec<(usize, Arc<Node>)> {
        doc.layers.iter().enumerate().filter_map(|(i, l)| Some((i, self.made_in(l, 1)?))).collect()
    }

    /// `n`, at level `depth` of the document, with the moves of the images in it and in its opacity masks
    /// made (and their marks cleared, to [`Self::forget`] them), or `None` when it has none: only the objects
    /// on the way to such an image are copied.
    fn made_in(&mut self, n: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        if depth > MAX_PLACED_DEPTH {
            return None;
        }
        #[cfg(test)]
        PLACED_LOOKS.set(PLACED_LOOKS.get() + 1);
        let shift = if matches!(n.kind, NodeKind::Image(_)) { placed_image(n, &self.shifts).copied() } else { None };
        let forget = self.forget && n.extras().placed_image.is_some();
        let mask = n.extras().mask.as_ref().and_then(|m| self.made_in_mask(&m.art, depth + 1));
        let children: Vec<(usize, Arc<Node>)> =
            n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| Some((i, self.made_in(c, depth + 1)?))).collect();
        (shift.is_some() || forget || mask.is_some() || !children.is_empty()).then(|| Self::copy_with(n, shift, forget, mask, children))
    }

    /// A copy of `n` with its image moved by `shift`, its mark cleared to `forget` it, its opacity mask's art
    /// replaced by `mask`, and its children by `children` (each with its index). On its own, so that
    /// [`Self::made_in`] keeps no object on the stack at each level.
    #[inline(never)]
    pub(super) fn copy_with(n: &Node, shift: Option<Affine>, forget: bool, mask: Option<Arc<Node>>, children: Vec<(usize, Arc<Node>)>) -> Arc<Node> {
        let mut moved = n.clone();
        if forget {
            moved.extras_mut().placed_image = None;
        }
        if let (Some(shift), NodeKind::Image(im)) = (shift, &mut moved.kind) {
            im.xf *= shift;
        }
        if let Some(art) = mask
            && let Some(m) = moved.extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
        }
        if let Some(held) = moved.children_mut() {
            for (i, child) in children {
                if let Some(slot) = held.get_mut(i) {
                    *slot = child;
                }
            }
        }
        Arc::new(moved)
    }

    /// [`Self::made_in`] for the art of an opacity mask, looked at once wherever it is shared.
    fn made_in_mask(&mut self, art: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        if let Some(made) = self.masks.get(&Arc::as_ptr(art)) {
            return made.clone();
        }
        let made = self.made_in(art, depth);
        self.masks.insert(Arc::as_ptr(art), made.clone());
        made
    }
}

/// The page's type that needs no text object of the layers, taken out of `shown` and `hidden` (the
/// page's text objects that show and that don't): how many of them the layers have as outlines.
/// Type in the legacy format (`To` … `TO`, as files saved for Illustrator 10 and earlier keep it)
/// is read as text objects of the layers' own, with no slot (`no_slots`) for the page's type; the
/// page's type that neither their words nor patterns' tiles ([`take_tile_words`]) hold is outlines on
/// the layers, and the comparison with the page says whether they draw it. Without such text and with
/// no slot that shows (`none_shown`), the page's type must all lie inside placed files, which show it,
/// or, on layers that are read completely (`complete`), where patterns draw it from their tiles or the
/// layers have the outlines of type ([`outlined_type`]). The type outside placed files is then put in
/// `outlined`.
fn page_type_elsewhere(
    (no_slots, none_shown): (bool, bool),
    shown: &mut Vec<Vec<Arc<Node>>>,
    hidden: &mut Vec<Vec<Arc<Node>>>,
    doc: &Document,
    placed: &[(NodeId, Affine)],
    (frame, complete): (Option<&Frame<'_>>, bool),
    outlined: &mut OutlinedType,
) -> Result<usize, String> {
    let mut own = vec![];
    own_text(&doc.layers, &mut own);
    let mut as_outlines = 0;
    if no_slots && !own.is_empty() {
        let mut others = std::mem::take(shown);
        take_tile_words(&mut others, doc, (frame.map(|f| f.page), frame.is_some_and(|f| f.non_printing)));
        as_outlines = others.iter().filter(|o| !in_own_text(o, &own)).count();
        hidden.clear();
    }
    if none_shown && !shown.is_empty() && own.is_empty() {
        // Type inside placed files is theirs, which their previews show, and needs no text object.
        if !in_placed_files(shown, doc, placed) {
            let frame = frame.filter(|_| complete).ok_or(PAGE_TYPE_ALONE)?;
            let mut others = outside_placed_files(shown, doc, placed);
            let in_tiles = take_tile_words(&mut others, doc, (Some(frame.page), frame.non_printing));
            *outlined = outlined_type(&others, doc, frame).ok_or(PAGE_TYPE_ALONE)?;
            as_outlines = outlined.objects.len();
            outlined.objects.extend(in_tiles);
            outlined.areas.extend(shown.iter().filter_map(|object| extent(object)).map(|r| r.inflate(OUTLINE_REACH, OUTLINE_REACH)));
        }
        shown.clear();
    }
    Ok(as_outlines)
}

/// Checks that the page has text and the editing copy was read completely, including hidden art.
/// No text slot on the layers may show, and [`type_all_made`] must be able to fill the hidden slots.
fn read_without_shown_type(structure: &Structure, data: &[u8], visible: Option<&Document>, text: &mut ReadText) -> bool {
    let mut on_page = false;
    if let Some(visible) = visible {
        visible.walk(|n| on_page |= matches!(n.kind, NodeKind::Text(_)));
    }
    on_page
        && structure.hidden_unread.is_empty()
        && nothing_waits_on_page(structure)
        && !structure.warped_type.has_envelopes()
        && type_all_made(structure, data, text, false)
}

/// Minimum ratio of a contour's larger side to the font size for it to count as a glyph outline.
const MIN_CONTOUR_EMS: f64 = 0.25;

/// Maximum ratio of a contour's larger side to the font size for it to count as a glyph outline.
const MAX_CONTOUR_EMS: f64 = 1.5;

/// Extra vertical search distance above and below a text object, in multiples of its font size.
const OUTLINES_APART_EMS: f64 = 3.0;

/// Type of the page that the layers have as outlines ([`outlined_type`]) or draw from patterns' tiles
/// ([`take_tile_words`]).
#[derive(Default)]
struct OutlinedType {
    /// The page text objects matched to outlines, and then those that tiles draw.
    objects: Vec<Vec<Arc<Node>>>,
    /// Bounds of nearby outlines and, after matching, of all shown page text with a margin.
    areas: Vec<Rect>,
}

/// Counts non-whitespace characters once per string and position rounded to a tenth of a point.
/// Also finds the largest font size in document coordinates.
fn outline_text_size(object: &[Arc<Node>]) -> (usize, f64) {
    let mut seen = HashSet::new();
    let (mut characters, mut size) = (0, 0.0_f64);
    let tenths = |v: f64| (v * 10.0).round() as i64;
    for n in object {
        if let NodeKind::Text(t) = &n.kind {
            let [_, _, _, _, x, y] = t.xf.as_coeffs();
            let words = t.plain_text();
            let count = words.chars().filter(|c| !c.is_whitespace()).count();
            if seen.insert((words, tenths(x), tenths(y))) {
                characters += count;
            }
            let scale = t.xf.determinant().abs().sqrt();
            size = t.runs.iter().map(|r| r.style.size * scale).fold(size, f64::max);
        }
    }
    (characters, size)
}

/// Finds outlined text when each text object can claim one nearby painted contour of glyph size per
/// two non-whitespace characters, rounded up. The object's center picks its page, with the first
/// page as a fallback. Contours must have their centers on that page. The page can have the same
/// contours, under other art. Objects with the fewest contours to spare go first, with ties ordered by
/// vertical then horizontal position. Each takes the available contours closest to its vertical
/// center, and the others move to further ones when that leaves it short ([`make_room`]). The returned
/// areas cover nearby eligible contours.
fn outlined_type(objects: &[Vec<Arc<Node>>], doc: &Document, frame: &Frame<'_>) -> Option<OutlinedType> {
    let mut contours = vec![];
    painted_contours(&doc.layers, (None, frame.non_printing, None), &mut contours);
    if objects.len().saturating_mul(contours.len()) > MAX_PAIRS {
        return None;
    }
    let pages: Vec<_> = frame.pages.iter().map(|(page, shift)| shift.transform_rect_bbox(*page)).collect();
    let first = *pages.first()?;
    let mut near = vec![false; contours.len()];
    let mut matches = vec![];
    let mut found_type = OutlinedType::default();
    for object in objects {
        let (characters, size) = outline_text_size(object);
        if characters == 0 {
            continue;
        }
        let drawn = extent(object)?;
        let page = pages.iter().copied().find(|p| p.contains(drawn.center())).unwrap_or(first);
        let reach = drawn.inflate(OUTLINE_REACH, OUTLINE_REACH + size * OUTLINES_APART_EMS);
        let (least, most) = (size * MIN_CONTOUR_EMS, size * MAX_CONTOUR_EMS);
        let mut candidates = vec![];
        for (i, contour) in contours.iter().enumerate() {
            let side = contour.width().max(contour.height());
            let middle = contour.center();
            if side >= least && side <= most && reach.contains(middle) && page.contains(middle) {
                near[i] = true;
                candidates.push(((middle.y - drawn.center().y).abs(), i));
            }
        }
        let needed = characters.div_ceil(2);
        let spare = candidates.len().checked_sub(needed)?;
        matches.push((spare, drawn, size, needed, candidates));
        found_type.objects.push(object.clone());
    }
    matches.sort_by(|(spare_a, a, size_a, needed_a, _), (spare_b, b, size_b, needed_b, _)| {
        spare_a
            .cmp(spare_b)
            .then_with(|| a.y0.total_cmp(&b.y0))
            .then_with(|| a.x0.total_cmp(&b.x0))
            .then_with(|| a.y1.total_cmp(&b.y1))
            .then_with(|| a.x1.total_cmp(&b.x1))
            .then_with(|| size_a.total_cmp(size_b))
            .then_with(|| needed_a.cmp(needed_b))
    });
    let mut counts = vec![];
    let mut candidates: Vec<Vec<usize>> = vec![];
    for (_, _, _, needed, mut nearest) in matches {
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
        counts.push(needed);
        candidates.push(nearest.into_iter().map(|(_, i)| i).collect());
    }
    let mut owners = vec![None; contours.len()];
    let mut work = MAX_PAIRS;
    for (object, needed) in counts.into_iter().enumerate() {
        let free: Vec<usize> = candidates[object].iter().copied().filter(|i| owners[*i].is_none()).take(needed).collect();
        for &i in &free {
            owners[i] = Some(object);
        }
        for _ in free.len()..needed {
            make_room(object, &candidates, &mut owners, &mut work)?;
        }
    }
    found_type.areas.extend(contours.into_iter().zip(near).filter_map(|(contour, near)| near.then_some(contour)));
    Some(found_type)
}

/// Gives `object` one more of its `candidates` when all of them have `owners`: the owner of one takes
/// another of its own instead, whose owner can do the same. `None` when no such exchange ends at a
/// contour without an owner, or `work`, the candidates that may still be looked at, runs out.
fn make_room(object: usize, candidates: &[Vec<usize>], owners: &mut [Option<usize>], work: &mut usize) -> Option<()> {
    *work = work.checked_sub(owners.len())?;
    // The object that reached each contour, and the contour each object was reached through.
    let mut reached_by = vec![None; owners.len()];
    let mut reached_through = vec![None; candidates.len()];
    let mut waiting = std::collections::VecDeque::from([object]);
    while let Some(taker) = waiting.pop_front() {
        *work = work.checked_sub(candidates[taker].len())?;
        for &contour in &candidates[taker] {
            if reached_by[contour].is_some() {
                continue;
            }
            reached_by[contour] = Some(taker);
            let Some(owner) = owners[contour] else {
                let mut next = Some(contour);
                while let Some(contour) = next {
                    let taker = reached_by[contour]?;
                    owners[contour] = Some(taker);
                    next = reached_through[taker];
                }
                return Some(());
            };
            if owner != object && reached_through[owner].is_none() {
                reached_through[owner] = Some(contour);
                waiting.push_back(owner);
            }
        }
    }
    None
}

/// Can live effects draw `n` away from its path: a visible Transform or another effect that distorts
/// or warps, on the object, or on each fill and stroke that shows of a path or a compound path? The fills
/// and strokes of a group or a layer are drawn apart from its contents, which stay.
pub(super) fn moved_by_effects(n: &Node) -> bool {
    let outline = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let mut rows = n.appearance.items.iter().filter(|i| i.visible() && i.opacity() > 0.0 && !i.paint().is_none()).peekable();
    effects_move(&n.appearance.effects) || (outline && rows.peek().is_some() && rows.all(|i| effects_move(i.effects())))
}

/// Can `effects`, those of an object or of one of its fills and strokes, draw it away from its geometry
/// ([`moved_by_effects`])? A Transform that leaves the geometry in place doesn't move it.
pub(super) fn effects_move(effects: &[vectorcraft_doc::Effect]) -> bool {
    let stays = |e: &vectorcraft_doc::Effect| {
        if e.id != "distort.transform" {
            return false;
        }
        // Whether it takes patterns along doesn't change where the geometry is.
        let mut plain = e.clone();
        if let Some(params) = plain.params.as_object_mut() {
            params.insert("patterns".into(), false.into());
        }
        !vectorcraft_doc::random_transform::flag(&e.params, "objects", true)
            || vectorcraft_effects::transform_translation(&plain).is_some_and(|(by, _)| by == craft_geom::Vec2::ZERO)
    };
    effects.iter().any(|e| {
        let distorts = (e.id.starts_with("distort.") || e.id.starts_with("warp.")) && vectorcraft_effects::is_geometry(&e.id);
        e.visible && distorts && !stays(e)
    })
}

/// Does the outline of `contour` pass through `clip`, the line that closes an open contour for its fill
/// included? Where it does not, the clip shows an even area at most, and no edge of a glyph.
fn outline_enters(contour: &craft_geom::SubPath, clip: Rect) -> bool {
    let corners = [(clip.x0, clip.y0), (clip.x1, clip.y0), (clip.x1, clip.y1), (clip.x0, clip.y1)];
    let sides = [(0, 1), (1, 2), (2, 3), (3, 0)].map(|(a, b)| kurbo::Line::new(corners[a], corners[b]));
    let crosses = |segment: kurbo::PathSeg| sides.iter().any(|side| !segment.intersect_line(*side).is_empty());
    let closing = contour.anchors.last().zip(contour.anchors.first()).filter(|_| !contour.closed);
    contour.anchors.iter().any(|a| clip.contains(a.p))
        || closing.is_some_and(|(last, first)| crosses(kurbo::PathSeg::Line(kurbo::Line::new(last.p, first.p))))
        || (0..contour.segment_count()).any(|i| {
            let curve = contour.segment(i);
            let straight = contour.segment_is_line(i);
            crosses(if straight { kurbo::PathSeg::Line(kurbo::Line::new(curve.p0, curve.p3)) } else { kurbo::PathSeg::Cubic(curve) })
        })
}

/// Collects anchor bounds of visible contours painted by their path or enclosing compound path
/// (`painted`, with how far that paints past the contour). Skips masked art, art that live effects can
/// move ([`moved_by_effects`]) and art under clips that do not fill their bounds with a single contour.
/// A contour's center must lie in the intersection of the clips' bounds (`clip`), and its outline or the
/// edge of its stroke must pass through it. `non_printing` follows [`on_page`].
fn painted_contours(nodes: &[Arc<Node>], (painted, non_printing, clip): (Option<f64>, bool, Option<Rect>), out: &mut Vec<Rect>) {
    let shown = |n: &Node| n.visible && n.opacity > 0.0 && n.extras().mask.is_none() && on_page(n, non_printing);
    for n in nodes.iter().filter(|n| shown(n) && !moved_by_effects(n)) {
        let outline = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let painted = painted.or_else(|| (outline && paint_shows(n) == Some(true)).then(|| n.appearance.outset()));
        match (&n.kind, painted) {
            (NodeKind::Path { clipping: true, .. } | NodeKind::Path { guide: true, .. }, _) => {}
            (NodeKind::Path { path, .. }, Some(reach)) => {
                out.extend(path.subpaths.iter().filter_map(|s| {
                    let bounds = s.anchors.iter().map(|a| Rect::from_points(a.p, a.p)).reduce(|a, b| a.union(b))?;
                    let enters = |clip: Rect| clip.contains(bounds.center()) && outline_enters(s, clip.inflate(reach, reach));
                    clip.is_none_or(enters).then_some(bounds)
                }));
            }
            _ => {
                let Some(c) = n.children() else { continue };
                let clip = if let Some(path) = n.clipping_path() {
                    let Some(own) = outline_clip_bounds(path) else { continue };
                    Some(clip.map_or(own, |clip| clip.intersect(own)))
                } else {
                    clip
                };
                painted_contours(c, (painted, non_printing_in(n, non_printing), clip), out);
            }
        }
    }
}

/// Bounds of a single-contour clip whose area covers at least 99% of its bounds.
fn outline_clip_bounds(node: &Node) -> Option<Rect> {
    let NodeKind::Path { path, .. } = &node.kind else { return None };
    if path.subpaths.len() != 1 {
        return None;
    }
    let bounds = node.geometric_bounds()?;
    (kurbo::Shape::area(&path.to_bezpath()).abs() >= 0.99 * bounds.area()).then_some(bounds)
}

/// Is the page's text object `object` the layers' own text (`own`, from [`own_text`]): one with its
/// words next to it? The rest of the page's type is what the editing data keeps as outlines (what
/// the legacy format can't hold), and the comparison with the page says whether the layers draw it.
fn in_own_text(object: &[Arc<Node>], own: &[(Rect, String)]) -> bool {
    let Some(r) = extent(object) else { return false };
    let near: String =
        own.iter().filter(|(b, _)| !b.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(r).is_zero_area()).map(|(_, l)| l.as_str()).collect();
    let page_words: Vec<String> = object
        .iter()
        .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(words(&t.plain_text().to_lowercase())) } else { None })
        .flatten()
        .collect();
    !near.is_empty() && page_words.iter().all(|w| near.contains(w.as_str()))
}

/// The text objects of their own (not slots for the page's type) that show in `nodes`: their
/// bounds and their letters, in lower case.
fn own_text(nodes: &[Arc<Node>], out: &mut Vec<(Rect, String)>) {
    for n in nodes.iter().filter(|n| n.visible) {
        match &n.kind {
            NodeKind::Text(t) => out.extend(n.visual_bounds().map(|b| (b, letters(&t.plain_text().to_lowercase())))),
            NodeKind::Compound { .. } => {}
            _ => {
                if let Some(c) = n.children() {
                    own_text(c, out);
                }
            }
        }
    }
}

/// Has `r` the size of `page`'s first artboard (in points)?
fn same_size(r: Option<Rect>, page: &Document) -> bool {
    let (Some(r), Some(p)) = (r, page.artboards.first().map(|a| a.rect)) else { return false };
    (r.width() - p.width()).abs() <= 0.5 && (r.height() - p.height()).abs() <= 0.5
}

/// Does all of `objects` (the page's text objects) lie inside placed files that show in `doc`? The
/// page draws a placed file, type and all, where the layers show its preview (a linked image, see
/// `ai::Reader::end_place`), at its first placement or at the other one that `placed` lists (see
/// [`elsewhere`]).
fn in_placed_files(objects: &[Vec<Arc<Node>>], doc: &Document, placed: &[(NodeId, Affine)]) -> bool {
    let inside = |d: &Document| {
        let mut files = vec![];
        placed_files(&d.layers, &mut files);
        !files.is_empty()
            && objects
                .iter()
                .all(|o| extent(o).is_some_and(|r| files.iter().any(|f: &Rect| f.inflate(OUTLINE_REACH, OUTLINE_REACH).contains_rect(r))))
    };
    inside(doc) || moved_elsewhere(doc, placed).is_some_and(|other| inside(&other))
}

/// The page's text objects in `objects` that don't lie inside a placed file that shows in `doc`, at
/// either placement (see [`in_placed_files`]): the placed file's preview has the others.
fn outside_placed_files(objects: &[Vec<Arc<Node>>], doc: &Document, placed: &[(NodeId, Affine)]) -> Vec<Vec<Arc<Node>>> {
    if objects.is_empty() {
        return vec![];
    }
    let mut files = vec![];
    placed_files(&doc.layers, &mut files);
    if let Some(other) = moved_elsewhere(doc, placed) {
        placed_files(&other.layers, &mut files);
    }
    if files.is_empty() {
        return objects.to_vec();
    }
    let inside = |o: &[Arc<Node>]| extent(o).is_some_and(|r| files.iter().any(|f| f.inflate(OUTLINE_REACH, OUTLINE_REACH).contains_rect(r)));
    objects.iter().filter(|o| !inside(o)).cloned().collect()
}

/// Where the placed files that show in `nodes` are: the linked images the editing data's reader
/// makes of them, and the placed documents it makes of the EPS files whose bytes it includes.
fn placed_files(nodes: &[Arc<Node>], out: &mut Vec<Rect>) {
    for n in nodes.iter().filter(|n| n.visible) {
        match &n.kind {
            NodeKind::Image(im) if im.link.is_some() => out.extend(n.visual_bounds()),
            NodeKind::PlacedDocument(_) => out.extend(n.visual_bounds()),
            _ => {
                if let Some(c) = n.children() {
                    placed_files(c, out);
                }
            }
        }
    }
}

/// Is the editing data in units of `unit` points beside `page` ([`in_units`])? Its first artboard
/// `board` is, or, when that isn't the page in points, its art's box `art` is (a page cropped to the
/// art).
fn in_units_or_art(board: Option<Rect>, art: Option<Rect>, page: &Document, unit: f64) -> bool {
    in_units(board, page, unit) || (!same_size(board, page) && in_units(art, page, unit))
}

/// The size in points of a unit of the editing data whose first artboard is `board` and whose
/// art's box is `art` (the document's coordinates), read beside `page`: `unit` (the page's
/// `UserUnit`) when the data is in those units ([`in_units_or_art`]), else `canvas_scale` (its
/// declared large canvas scale) when the data is at that scale; `None` when it is in points or
/// there is no page.
fn page_scale(board: Option<Rect>, art: Option<Rect>, page: Option<&Document>, unit: f64, canvas_scale: f64) -> Option<f64> {
    let page = page?;
    [unit, canvas_scale].into_iter().find(|&k| in_units_or_art(board, art, page, k))
}

/// Does the editing data's first artboard `board` (in the document read from it: art space through
/// `to_doc`) have the size of `page`'s first artboard in units of `unit` points, `unit` being above
/// 1, and not its size in points? `page` is a PDF part read in points from pages of `unit` points a
/// unit (their `UserUnit`).
fn in_units(board: Option<Rect>, page: &Document, unit: f64) -> bool {
    let (Some(board), Some(p)) = (board, page.artboards.first().map(|a| a.rect)) else { return false };
    let fits = |k: f64| (board.width() - p.width() / k).abs() <= 0.5 && (board.height() - p.height() / k).abs() <= 0.5;
    unit.is_finite() && unit > 1.0 && fits(unit) && !fits(1.0)
}

/// The most artboards [`shown_artboard`] weighs for the first page, and the most [`page_boards`]
/// weighs for all the pages after it together, a render each.
const MAX_BOARDS_WEIGHED: usize = 16;

/// Does artboard `a` have the size of `page`?
fn board_fits(a: &vectorcraft_doc::Artboard, page: &Rect) -> bool {
    (a.rect.width() - page.width()).abs() <= 0.5 && (a.rect.height() - page.height()).abs() <= 0.5
}

/// The last of the artboards `boards` that each page of `pages` can show when every page shows
/// one, in the pages' order. A page after the first shows an artboard of its size. Working from
/// the last page back, each page's entry is the last artboard of its size before the next page's
/// entry. The first page's entry is the artboard before the second page's entry, or the last
/// artboard when there is one page. `None` when the pages after the first have no such artboards.
fn last_boards(boards: &[vectorcraft_doc::Artboard], pages: &[Rect]) -> Option<Vec<usize>> {
    let mut last = vec![0; pages.len()];
    let mut end = boards.len();
    for (i, page) in pages.iter().enumerate().skip(1).rev() {
        let j = (1..end).rev().find(|&j| boards.get(j).is_some_and(|a| board_fits(a, page)))?;
        *last.get_mut(i)? = j;
        end = j;
    }
    if let Some(l) = last.first_mut() {
        *l = end.checked_sub(1)?;
    }
    Some(last)
}

/// Which of the artboards of `doc` (the layers' document) the page `page_rect` of `visible` shows,
/// when `visible` has fewer pages than `doc` has artboards (a PDF saved with a range of them): of
/// those of the page's size (`fits`) that leave an artboard for each later page ([`last_boards`]),
/// the one whose art draws most like the page, the first of them on a tie. Else (and for an EPS,
/// whose page is its art) the first artboard (0). What other pages draw over the page doesn't count,
/// as far as `art_pages` tells which page drew it.
#[inline(never)]
fn shown_artboard(
    doc: &Document,
    visible: &Document,
    art_pages: Option<&ArtPages>,
    page: Page,
    page_rect: Rect,
    fits: impl Fn(&Rect) -> bool,
) -> usize {
    if page.of_art() || visible.artboards.len() >= doc.artboards.len() {
        return 0;
    }
    let pages: Vec<Rect> = visible.artboards.iter().map(|a| a.rect).collect();
    let last = last_boards(&doc.artboards, &pages).and_then(|l| l.first().copied()).unwrap_or(usize::MAX);
    let sized: Vec<usize> =
        doc.artboards.iter().enumerate().filter(|(i, a)| *i <= last && fits(&a.rect)).map(|(i, _)| i).take(MAX_BOARDS_WEIGHED).collect();
    match sized.as_slice() {
        [] => return 0,
        [only] => return *only,
        _ => {}
    }
    let overhangs = overhangs(visible, &pages, art_pages);
    let mut comparison = PageComparison::new(visible, (0, page_rect), &overhangs, doc);
    let mut best: Option<(usize, f64)> = None;
    for (i, a) in sized.iter().filter_map(|&i| Some((i, doc.artboards.get(i)?))) {
        let d = comparison.difference(a.rect);
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((i, d));
        }
    }
    best.map_or(0, |(i, _)| i)
}

/// The pages after the first, each with the artboard it shows ([`page_boards`]), as [`Frame::more`]
/// holds them: none when the pages don't show the artboards. They stop before the page that would
/// take the pixels the comparisons draw (`samples`, [`comparison_samples`]), the first page's
/// included, past [`MAX_PIXELS_COMPARED`], and after [`MAX_PAGES_COMPARED`] pages.
fn more_pages(boards: Option<&[vectorcraft_doc::Artboard]>, pages: &[Rect], samples: u32) -> Vec<(Rect, Rect)> {
    let Some(boards) = boards else { return vec![] };
    let mut left = MAX_PIXELS_COMPARED;
    pages
        .iter()
        .zip(boards)
        .map_while(|(page, board)| {
            left = left.checked_sub(pixels_compared(*page, samples))?;
            Some((*page, board.rect))
        })
        .take(MAX_PAGES_COMPARED)
        .skip(1)
        .collect()
}

/// The artboards (or other areas) of `pages` that `bounds` lies on, with `margin` (points) round it:
/// the pages whose drawings taking it out can change.
fn pages_touched(bounds: Rect, pages: &[Rect], margin: f64) -> Vec<usize> {
    let b = bounds.inflate(margin, margin);
    pages.iter().enumerate().filter(|(_, p)| !b.intersect(**p).is_zero_area()).map(|(i, _)| i).collect()
}

/// The artboards of the layers' document (`doc`) that the pages of `visible` (`pages`) show, one a
/// page, the first page's being `first`, each of its page's size. The artboards are in the pages'
/// order. A page after the first shows an artboard after the previous page's, and only one that
/// leaves an artboard for each later page ([`last_boards`]). When several artboards can be the
/// page's (a PDF saved with some of them), the page shows the one whose art draws most like it,
/// the first of them on a tie. At most [`MAX_BOARDS_WEIGHED`] artboards are weighed for all the
/// later pages together, each page's candidates in order: a page takes the best of its candidates
/// that were weighed, or its first candidate when none of them were. `None` when the pages have no
/// such artboards. What other pages draw over a page doesn't count, as far as `art_pages` tells which
/// page drew it.
#[inline(never)]
fn page_boards(
    doc: &Document,
    visible: &Document,
    art_pages: Option<&ArtPages>,
    first: usize,
    pages: &[Rect],
) -> Option<Vec<vectorcraft_doc::Artboard>> {
    let boards = &doc.artboards;
    let same = |j: usize, p: &Rect| boards.get(j).is_some_and(|a| board_fits(a, p));
    let last = last_boards(boards, pages)?;
    if !pages.first().is_some_and(|p| same(first, p)) || last.first().is_none_or(|&l| first > l) {
        return None;
    }
    let mut shown = vec![boards.get(first)?.clone()];
    let (mut after, mut weighed) = (first + 1, 0);
    let mut overhanging = None;
    for (i, page) in pages.iter().enumerate().skip(1) {
        let sized: Vec<usize> = (after..=*last.get(i)?).filter(|&j| same(j, page)).collect();
        let j = match sized.as_slice() {
            [] => return None,
            [only] => *only,
            many => {
                let weigh: Vec<usize> = many.iter().copied().take(MAX_BOARDS_WEIGHED.saturating_sub(weighed)).collect();
                weighed += weigh.len();
                let mut best: Option<(usize, f64)> = None;
                let mut comparison = None;
                for (j, a) in weigh.iter().filter_map(|&j| Some((j, boards.get(j)?))) {
                    let d = comparison
                        .get_or_insert_with(|| {
                            let overhangs = overhanging.get_or_insert_with(|| overhangs(visible, pages, art_pages));
                            PageComparison::new(visible, (i, *page), overhangs, doc)
                        })
                        .difference(a.rect);
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some((j, d));
                    }
                }
                best.map_or(many.first().copied(), |(j, _)| Some(j))?
            }
        };
        shown.push(boards.get(j)?.clone());
        after = j + 1;
    }
    Some(shown)
}

/// Drops the guides of artboards `doc` no longer has: an artboard guide goes with its artboard.
fn drop_guides_off_boards(doc: &mut Document) {
    let kept: Vec<u32> = doc.artboards.iter().map(|a| a.id).collect();
    doc.retain_guides(&mut vectorcraft_doc::Selection::default(), |g| g.artboard.is_none_or(|id| kept.contains(&id)));
}

/// Draw `doc`'s layers ([`scale_art`]), artboards, guides and perspective grid `k` times as large, from
/// the origin, and with `styles` the strokes and effects of its graphic styles. `own`: as
/// [`data_effect_scaling`] takes it.
pub fn scale_document(doc: &mut Document, k: f64, styles: bool, own: bool) {
    let a = Affine::scale(k);
    for layer in &mut doc.layers {
        let layer = Arc::make_mut(layer);
        scale_art(layer, k, own);
        // A transform leaves ruler guides where they are: their positions scale here.
        layer.map_ruler_guide_positions(&mut |_, pos| *pos *= k);
    }
    for board in &mut doc.artboards {
        board.rect = a.transform_rect_bbox(board.rect);
    }
    ai::scale_perspective(doc, k);
    if styles {
        for g in doc.graphic_styles.iter_mut() {
            scale_style(g, k, own);
        }
    }
}

/// Draw `n` `k` times as large, from the origin, with its strokes, effects, pattern tiles, text wrap
/// offsets, blend distances and Live Paint gap sizes. The art of an opacity mask that doesn't move
/// with its object stays as it is. `own`: as [`data_effect_scaling`] takes it.
pub fn scale_art(n: &mut Node, k: f64, own: bool) {
    n.transform(Affine::scale(k), document_scaling(own));
    scale_wrap_offsets(n, k);
    scale_blend_distances(n, k);
    scale_live_paint_gaps(n, k);
}

pub(super) fn scale_style(style: &mut vectorcraft_doc::GraphicStyle, scale: f64, own: bool) {
    style.appearance.scale_strokes(scale);
    style.appearance.scale_effects(scale, data_effect_scaling(own));
    transform_style_patterns(style, Affine::scale(scale));
}

/// What scales the effects of editing data between its units and the document's points. `own`: the
/// data is VectorCraft's own, which holds the default Precision of a Pathfinder effect whatever its
/// canvas's scale is ([`scale_own_effect`]). Other data holds every length in its units.
pub(crate) fn data_effect_scaling(own: bool) -> fn(&mut vectorcraft_doc::Effect, f64) {
    if own { scale_own_effect } else { vectorcraft_effects::scale_effect }
}

/// Scales the lengths of `e` by `s` as [`vectorcraft_effects::scale_effect`] does, but keeps the
/// Precision of a Pathfinder effect, which is in the document's points.
fn scale_own_effect(e: &mut vectorcraft_doc::Effect, s: f64) {
    let precision = vectorcraft_effects::takes_pathfinder_options(&e.id).then(|| e.params.get("precision").cloned());
    vectorcraft_effects::scale_effect(e, s);
    let (Some(precision), Some(params)) = (precision, e.params.as_object_mut()) else { return };
    match precision {
        Some(p) => {
            params.insert("precision".to_string(), p);
        }
        None => {
            params.remove("precision");
        }
    }
}

pub(super) fn transform_style_patterns(style: &mut vectorcraft_doc::GraphicStyle, transform: Affine) {
    for item in &mut style.appearance.items {
        if let vectorcraft_color::Paint::Pattern { xf, .. } = item.paint_mut() {
            *xf = vectorcraft_doc::pattern::moved_placement(transform, *xf);
        }
    }
}

/// What [`scale_document`] and [`scale_symbols`] scale with the art: strokes, effects and pattern
/// tiles. `own`: as [`data_effect_scaling`] takes it.
fn document_scaling(own: bool) -> Scaling {
    Scaling { strokes: true, effects: Some(data_effect_scaling(own)), patterns: true, ..Default::default() }
}

/// A document read in units of `1/k` points drawn at its size: [`scale_document`], and its wrapped
/// type laid out again. Unless `own_size` (data VectorCraft wrote, whose symbols and opacity masks
/// that don't move with their object are at their own size), also the art of those masks on the
/// layers and its symbols ([`scale_read_symbols`]), with a note in `notes` when a blend of theirs is
/// its steps from then on. The type of `type_made`, the type objects made from the data, takes the
/// scale into its lengths where it is drawn on the layers ([`enlarged_type`]); the page's type has the
/// lengths of the page. The scaled strokes are kept within the ranges a document takes
/// ([`Node::keep_strokes_in_range`]). `notes` also says when some type in symbols and masks was left
/// without wrap ([`relayout_stored`]). Returns the type objects that took the scale.
fn scale_read_document(
    doc: &mut Document,
    k: f64,
    styles: bool,
    own_size: bool,
    type_made: &HashSet<NodeId>,
    notes: &mut Vec<String>,
) -> HashSet<NodeId> {
    let mut placed = HashMap::new();
    if !type_made.is_empty() {
        doc.layers.iter().for_each(|layer| type_areas(layer, type_made, &mut placed));
    }
    scale_document(doc, k, styles, own_size);
    if styles {
        for g in doc.graphic_styles.iter_mut() {
            g.appearance.keep_strokes_in_range();
        }
    }
    // Before the marks of the compact masks are taken.
    for layer in &mut doc.layers {
        scale_mask_wrap_offsets(Arc::make_mut(layer), k, own_size, true);
    }
    if !own_size || compact_masks_present(doc) {
        for layer in &mut doc.layers {
            transform_unlinked_masks(Arc::make_mut(layer), Affine::scale(k), document_scaling(own_size), own_size);
        }
    }
    let enlarged = enlarged_type(doc, k, &placed);
    if !enlarged.is_empty() {
        for layer in &mut doc.layers {
            put_type(Arc::make_mut(layer), &enlarged);
        }
    }
    for layer in &mut doc.layers {
        Arc::make_mut(layer).keep_strokes_in_range();
    }
    if !own_size && !doc.symbols.is_empty() {
        let (linked, mut room) = (ai::linked_styles(doc, std::iter::empty()), ai::StepRoom::default());
        if scale_read_symbols(doc, k, &mut room) && !notes.iter().any(|n| n == ai::BLEND_DRAWN) {
            notes.push(ai::BLEND_DRAWN.to_string());
        }
        // Once the symbols are drawn in the units the styles are.
        ai::link_copies(doc, room.copies(), &linked);
    }
    relayout_wrapped(doc);
    note_unwrapped(relayout_stored(doc), notes);
    enlarged.into_keys().collect()
}

/// Adds to `areas` how many times the matrix of each type object of `type_made` in `n` (opacity masks
/// included) enlarges areas, by the object's id. The labels of a graph are left out: the graph sets
/// them in its own units and draws them through its transform.
fn type_areas(n: &Node, type_made: &HashSet<NodeId>, areas: &mut HashMap<NodeId, f64>) {
    if n.extras().graph.is_some() {
        return;
    }
    if let NodeKind::Text(t) = &n.kind
        && type_made.contains(&n.id)
    {
        areas.insert(n.id, t.xf.determinant());
    }
    if let Some(mask) = n.extras().mask.as_deref() {
        type_areas(&mask.art, type_made, areas);
    }
    n.children().into_iter().flatten().for_each(|c| type_areas(c, type_made, areas));
}

/// The type on the layers of `doc` (opacity masks included) whose matrix a scale by `k` has changed
/// since `areas` were taken ([`type_areas`]), with that scale in its lengths
/// ([`TextObject::take_scale`]), as type made in the document has them, by its id. Type with a length
/// that a document doesn't take at that size is left out, and so is a whole thread that has such type:
/// type flows between the frames of one with the lengths it has.
fn enlarged_type(doc: &Document, k: f64, areas: &HashMap<NodeId, f64>) -> HashMap<NodeId, TextObject> {
    let mut scaled: HashMap<NodeId, &TextObject> = HashMap::new();
    for layer in &doc.layers {
        vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
            let NodeKind::Text(t) = &n.kind else { return };
            let now = t.xf.determinant();
            if areas.get(&n.id).is_some_and(|was| (now - was * k * k).abs() <= 1e-9 * now.abs()) {
                scaled.insert(n.id, &**t);
            }
        });
    }
    // The paragraphs of a thread have the same distance between implicit tab stops in all its frames.
    let tabbed: HashSet<NodeId> = doc
        .text_threads
        .iter()
        .filter(|thread| thread.iter().any(|id| scaled.get(id).is_some_and(|t| t.uses_tab_stops())))
        .flat_map(|thread| thread.iter().copied())
        .collect();
    let mut enlarged: HashMap<NodeId, TextObject> = scaled
        .into_iter()
        .filter_map(|(id, t)| {
            let area = &t.area;
            let lengths = [area.gutter, area.row_gutter.unwrap_or(0.0), area.inset, area.first_baseline_min];
            let mut large = t.clone();
            let fits = lengths.iter().all(|v| area_length_fits(v * k)) && large.take_scale(k, tabbed.contains(&id) || t.uses_tab_stops());
            fits.then_some((id, large))
        })
        .collect();
    for thread in &doc.text_threads {
        if thread.iter().any(|id| !enlarged.contains_key(id)) {
            for id in thread {
                enlarged.remove(id);
            }
        }
    }
    enlarged
}

/// Puts the type objects of `enlarged` ([`enlarged_type`]) in the place of those of their id in `n`,
/// opacity masks included.
fn put_type(n: &mut Node, enlarged: &HashMap<NodeId, TextObject>) {
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(large) = enlarged.get(&n.id)
    {
        **t = large.clone();
    }
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        // The art of a mask at its own size stays shared.
        let mut holds = false;
        vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |c| holds |= enlarged.contains_key(&c.id));
        if holds {
            put_type(Arc::make_mut(&mut mask.art), enlarged);
        }
    }
    for child in n.children_mut().into_iter().flatten() {
        put_type(Arc::make_mut(child), enlarged);
    }
}

/// [`scale_symbols`] of a document read from a file, with the blends that would then make another number
/// of steps as [`keep_steps_in_symbols`] leaves them. Whether one is its steps.
/// The blends whose drawn steps the reader kept are those steps by then ([`ready_blends`]).
pub(crate) fn scale_read_symbols(doc: &mut Document, k: f64, room: &mut ai::StepRoom) -> bool {
    let kept = keep_steps_in_symbols(doc, k, room);
    scale_symbols(doc, k);
    kept
}

/// A live blend in a symbol of `doc` that would make another number of steps `k` times as large is the
/// steps it makes now ([`ai::keep_rescaled_steps`], while there is `room`). Whether one is.
pub(crate) fn keep_steps_in_symbols(doc: &mut Document, k: f64, room: &mut ai::StepRoom) -> bool {
    let mut symbols = std::mem::take(&mut doc.symbols);
    let mut kept = false;
    for symbol in &mut symbols {
        kept |= ai::keep_rescaled_steps(&mut symbol.art, k, room, &mut |n| reid_page_art(doc, n));
    }
    doc.symbols = symbols;
    kept
}

/// Draw the art of `doc`'s symbols `k` times as large ([`scale_symbol_art`]), with every instance
/// on the layers and in a pattern's tile (opacity masks included) placed by its transform times
/// `1/k`, so it draws where and as large as before, with the symbol's strokes and effects `k`
/// times as wide.
fn scale_symbols(doc: &mut Document, k: f64) {
    if !(k.is_finite() && k > 0.0) || k == 1.0 || doc.symbols.is_empty() {
        return;
    }
    scale_symbol_art(&mut doc.symbols, k);
    let back = Affine::scale(1.0 / k);
    for n in doc.layers.iter_mut().chain(doc.patterns.iter_mut().flat_map(|p| p.art.iter_mut())) {
        place_instances_by(n, back);
    }
}

/// Draw the art of `symbols` `k` times as large, from each symbol's origin, with its strokes,
/// effects and pattern tiles, as [`scale_document`] draws the layers. An instance in the art keeps
/// its own scale and turn: it is placed by its transform times `1/k`. The scaled strokes are kept
/// within the ranges a document takes ([`Node::keep_strokes_in_range`]).
pub(crate) fn scale_symbol_art(symbols: &mut [Symbol], k: f64) {
    if !(k.is_finite() && k > 0.0) || k == 1.0 {
        return;
    }
    let (a, back) = (Affine::scale(k), Affine::scale(1.0 / k));
    for s in symbols {
        let art = Arc::make_mut(&mut s.art);
        scale_art(art, k, false);
        transform_unlinked_masks(art, a, document_scaling(false), false);
        art.keep_strokes_in_range();
        scale_mask_wrap_offsets(art, k, false, true);
        place_instances_by(&mut s.art, back);
    }
}

/// The art of the opacity masks in `n` that don't move with their object, which
/// [`Node::transform`] leaves where it is, transformed by `a` with `scaling` as `n` was: a change of
/// units moves them too.
fn transform_unlinked_masks(n: &mut Node, a: Affine, scaling: Scaling, compact_only: bool) {
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        let art = Arc::make_mut(&mut mask.art);
        let compact = art.extras_if_any().is_some_and(|extras| std::mem::take(&mut extras.compact_unlinked_mask));
        if !mask.linked && (!compact_only || compact) && a != Affine::IDENTITY {
            art.transform(a, scaling);
            let k = a.determinant().abs().sqrt();
            scale_blend_distances(art, k);
            scale_live_paint_gaps(art, k);
        }
        transform_unlinked_masks(art, a, scaling, compact_only);
    }
    if let Some(children) = n.children_mut() {
        for child in children {
            transform_unlinked_masks(Arc::make_mut(child), a, scaling, compact_only);
        }
    }
}

fn compact_masks_present(doc: &Document) -> bool {
    let mut found = false;
    for layer in &doc.layers {
        vectorcraft_doc::swatches::walk_with_masks(layer, &mut |node| found |= node.extras().compact_unlinked_mask);
    }
    found
}

pub(super) fn clear_compact_masks(doc: &mut Document) {
    if compact_masks_present(doc) {
        for layer in &mut doc.layers {
            transform_unlinked_masks(Arc::make_mut(layer), Affine::IDENTITY, document_scaling(false), true);
        }
    }
}

/// Every symbol instance in `n` (opacity masks included) placed by its transform times `m`. Only
/// the objects on the way to an instance are copied.
pub(crate) fn place_instances_by(n: &mut Arc<Node>, m: Affine) {
    let mut holds = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| holds |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    if holds {
        place_instances_in(Arc::make_mut(n), m);
    }
}

/// [`place_instances_by`] for an object that isn't shared. The art of the instances stays where it is,
/// so an envelope around them keeps the box it maps from, which a document measures by their transforms.
pub(crate) fn place_instances_in(n: &mut Node, m: Affine) {
    let source = vectorcraft_doc::live::envelope_source(n);
    if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
        *xf *= m;
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        place_instances_by(&mut mask.art, m);
    }
    if let Some(children) = n.children_mut() {
        for c in children {
            place_instances_by(c, m);
        }
    }
    vectorcraft_doc::live::keep_envelope_source(n, source);
}

/// [`scale_wrap_offsets`] for the art of the opacity masks on `n` and in it that is scaled with the
/// document ([`scale_read_document`]): with `own_size`, that of the masks that move with their object,
/// where `n` is itself scaled (`with`), and of the compact ones. Art whose offsets stay as they are stays
/// shared.
fn scale_mask_wrap_offsets(n: &mut Node, k: f64, own_size: bool, with: bool) {
    if let Some(scaled) = with_scaled_mask_wraps(n, k, own_size, with, false) {
        *n = Arc::unwrap_or_clone(scaled);
    }
}

/// `n` with the offsets [`scale_mask_wrap_offsets`] scales times `k`, or `None` when none of them changes.
/// `in_mask`: `n` is in a mask's art, where its own offset is one of them.
fn with_scaled_mask_wraps(n: &Node, k: f64, own_size: bool, with: bool, in_mask: bool) -> Option<Arc<Node>> {
    let offset = n.extras().wrap.filter(|_| in_mask && with).map(|w| (w.offset, scaled_wrap_offset(w.offset, k)));
    let offset = offset.filter(|(was, scaled)| was != scaled).map(|(_, scaled)| scaled);
    let mask = n.extras().mask.as_ref().and_then(|m| {
        let with = !own_size || if m.linked { with } else { m.art.extras().compact_unlinked_mask };
        with_scaled_mask_wraps(&m.art, k, own_size, with, true)
    });
    let children = made_of(n.children().into_iter().flatten(), |c| with_scaled_mask_wraps(c, k, own_size, with, in_mask));
    if offset.is_none() && mask.is_none() && children.is_empty() {
        return None;
    }
    let mut copy = PlacedMoves::copy_with(n, None, false, mask, children);
    if let Some(offset) = offset
        && let Some(w) = Arc::make_mut(&mut copy).extras_if_any().and_then(|e| e.wrap.as_mut())
    {
        w.offset = offset;
    }
    Some(copy)
}

/// The text wrap offset `offset` times `k`, within the -1000 to 1000 points it may be.
fn scaled_wrap_offset(offset: f64, k: f64) -> f64 {
    let v = offset * k;
    if v.is_nan() { offset } else { v.clamp(-1000.0, 1000.0) }
}

/// The text wrap offsets of `n` and what it holds, without its opacity masks, times `k`
/// ([`scaled_wrap_offset`]).
fn scale_wrap_offsets(n: &mut Node, k: f64) {
    if let Some(w) = n.extras_if_any().and_then(|e| e.wrap.as_mut()) {
        w.offset = scaled_wrap_offset(w.offset, k);
    }
    if let Some(children) = n.children_mut() {
        for c in children {
            scale_wrap_offsets(Arc::make_mut(c), k);
        }
    }
}

/// The gap sizes of the Live Paint groups in `n` and what it holds, the opacity masks that move with
/// their objects included, times `k`, up to the widest there is. Nothing is copied where there is no
/// such group.
fn scale_live_paint_gaps(n: &mut Node, k: f64) {
    use vectorcraft_doc::GapSize;

    fn painted(n: &Node) -> bool {
        n.extras().live_paint_gaps.is_some()
            || n.children().into_iter().flatten().any(|c| painted(c))
            || n.extras().mask.as_ref().is_some_and(|m| m.linked && painted(&m.art))
    }
    fn scale(n: &mut Node, k: f64) {
        if let Some(gaps) = n.extras_if_any().and_then(|e| e.live_paint_gaps.as_mut()) {
            let points = (gaps.size.points() * k).min(GapSize::MAX);
            let preset = GapSize::PRESETS.iter().map(|(size, _)| *size).find(|size| (size.points() - points).abs() < 0.0005);
            gaps.size = preset.unwrap_or(GapSize::Custom(points));
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked) {
            scale(Arc::make_mut(&mut mask.art), k);
        }
        for c in n.children_mut().into_iter().flatten() {
            scale(Arc::make_mut(c), k);
        }
    }
    if k != 1.0 && painted(n) {
        scale(n, k);
    }
}

/// The Specified Distances of the blends in `n` and what it holds, the opacity masks that move with
/// their objects included, times `k` ([`ai::scaled_distance`]). A [`Node::transform`] leaves them as
/// they are, so a blend it scales makes more or fewer steps without this. Nothing is copied where
/// there is no such blend.
pub fn scale_blend_distances(n: &mut Node, k: f64) {
    fn spaced(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Blend { spec, .. } if matches!(spec.spacing, BlendSpacing::Distance(_)))
            || n.children().into_iter().flatten().any(|c| spaced(c))
            || n.extras().mask.as_ref().is_some_and(|m| m.linked && spaced(&m.art))
    }
    fn scale(n: &mut Node, k: f64) {
        if let NodeKind::Blend { spec, .. } = &mut n.kind
            && let BlendSpacing::Distance(d) = &mut spec.spacing
        {
            *d = ai::scaled_distance(*d, k);
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked) {
            scale(Arc::make_mut(&mut mask.art), k);
        }
        for c in n.children_mut().into_iter().flatten() {
            scale(Arc::make_mut(c), k);
        }
    }
    if spaced(n) {
        scale(n, k);
    }
}

/// Marks (in a node's name, until [`prune_unseen`] has looked) the text objects made from the file's
/// text document.
pub(super) const MADE: &str = "\u{1}made";

/// How many such objects are weighed against the page (each takes a render of the page's size).
const MAX_WEIGHED: usize = 12;

/// The text objects the file keeps that the page doesn't draw.
pub(super) const UNSEEN_TEXT: &str =
    "text objects that the file keeps but its page doesn't draw (what is left of type turned to outlines) are left out";

/// The text objects that hold the page's type next to glyphs the page kept as outlines, which are
/// left out.
const PAGE_TYPE_WITHOUT_OUTLINES: &str = "text objects hold their type as the page draws it, without the characters the page has only as outlines";

/// Why layers without type can't be used where the page has some that they don't have as outlines.
pub(crate) const PAGE_TYPE_ALONE: &str = "its page has text, and its layers have no text objects to put it in";

/// The page's text objects that the layers have as outlines, as the editing data keeps them.
pub(crate) const PAGE_TYPE_AS_OUTLINES: &str = "text objects of the page are outlines on the layers, as the file's editing data keeps them";

/// How much more of the page (0 to 1) the layers may differ without a text object and still look no worse.
const UNSEEN_MARGIN: f64 = 5e-5;

/// Clear the marks in `nodes` and say which marked objects show and print, by id: none on a template
/// layer, which no page draws. An `exported` page is one VectorCraft wrote ([`Page::ExportedArt`]),
/// which doesn't have what is at 0% opacity, itself or by an object or layer around it.
fn unmark(nodes: &mut [Arc<Node>], shown: bool, prints: bool, exported: bool, found: &mut Vec<(NodeId, Option<Rect>)>) {
    for n in nodes {
        let shown = shown && n.visible && !(exported && n.opacity <= 0.0);
        let prints = prints && on_page(n, false);
        if let Some(name) = n.name.as_deref().and_then(|m| m.strip_prefix(MADE)) {
            if shown && prints {
                found.push((n.id, n.visual_bounds()));
            }
            let name = (!name.is_empty()).then(|| name.to_string());
            Arc::make_mut(n).name = name;
        } else if !matches!(n.kind, NodeKind::Compound { .. })
            && let Some(c) = Arc::make_mut(n).children_mut()
        {
            unmark(c, shown, prints, exported, found);
        }
    }
}

/// Make the clipping groups in `layers` that their type clips ([`Structure::type_clips`]) clip by it,
/// where its slot became one text object (`filled`). The page shows that type by what it clips, so
/// it is never weighed as type the page doesn't draw ([`prune_unseen`]).
pub(super) fn clip_by_type(
    layers: &mut [Arc<Node>],
    type_clips: &std::collections::HashMap<NodeId, NodeId>,
    filled: &std::collections::HashMap<NodeId, Filled>,
) {
    let one = |slot: NodeId| {
        filled.get(&slot).and_then(|f| match f.objects.as_slice() {
            [id] => Some(*id),
            _ => None,
        })
    };
    let mut seen = |n: &mut Node| {
        if let Some(name) = n.name.as_deref().and_then(|m| m.strip_prefix(MADE)) {
            n.name = (!name.is_empty()).then(|| name.to_string());
        }
    };
    for l in layers {
        ai::clip_by_type(Arc::make_mut(l), type_clips, &one, &mut seen);
    }
}

/// The note for type that clips its group and whose frame's paint has no place.
pub(super) const CLIPPING_FRAME_UNPAINTED: &str = "the fill and the stroke of a text frame whose type clips its group are left out";

/// The note for type of the page that a group round it and its frame would take past the depth limit.
pub(super) const DEEP_FRAME_UNPAINTED: &str = "the fill and the stroke of a text frame nested too deep to go behind its type are left out";

/// Where [`place_frame_paint`] put a frame it made a path of: in a group that takes the slot's place,
/// or beside what takes it, where the depth limit merges that group away.
pub(super) enum PlacedFrame {
    Group(NodeId),
    Beside(NodeId),
}

/// What each slot became (`filled`) holds its frame too.
pub(super) fn frames_join_slots(framed: Vec<(NodeId, PlacedFrame)>, filled: &mut std::collections::HashMap<NodeId, Filled>) {
    for (slot, placed) in framed {
        let objects = &mut filled.entry(slot).or_default().objects;
        match placed {
            PlacedFrame::Group(group) => *objects = vec![group],
            PlacedFrame::Beside(frame) => objects.insert(0, frame),
        }
    }
}

/// How many levels of objects `n` is, itself and the art of opacity masks included.
fn levels(n: &Node) -> usize {
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    1 + n.children().into_iter().flatten().chain(mask).map(|c| levels(c)).max().unwrap_or(0)
}

/// Does [`fill_slots`] put several `parts` of the page in a group to give them what `slot` has: its
/// transparency, its wrap, or its mask where none of them has one?
fn parts_grouped(slot: &Node, parts: &[Arc<Node>]) -> bool {
    let masked = slot.extras().mask.is_some() && parts.iter().all(|p| p.extras().mask.is_none());
    see_through(slot) || slot.knockout_shape || slot.extras().wrap.is_some() || masked
}

/// Gives the paint of each text object's frame, which its slot holds, to the type that takes the
/// slot's place (`content`), as its type path's. Only type made from the text document has a type
/// path, and made type can be in a taller frame than the file's, to show its lines. Elsewhere the
/// frame is a path behind the slot, the two in a group that takes the slot's transparency, mask,
/// wrap, visibility and lock, so it is one object still; the page's own drawing of that frame goes.
/// Type that clips its group (`type_clips`) is its one clipping path, so it takes the paint in its
/// taller frame too, and where it is the page's the paint is left out. Where the page's parts come with
/// masks of their own, the frame is one of them, masked as they are. Where a group round them would take
/// them past the depth limit, it is one of them with no group, or its paint is left out where they
/// would be grouped for the slot's sake. In the art of an opacity mask, held as `doc`'s one layer, on
/// an object `masked` deep (0 for the layers themselves), a group past the depth limit would take the
/// mask out, so the paint is left out there. The frames, by their slot.
pub(super) fn place_frame_paint(
    doc: &mut Document,
    masked: usize,
    infos: &[SlotInfo],
    content: &mut [Content],
    clipping: &BTreeSet<NodeId>,
    notes: &mut Vec<String>,
) -> Vec<(NodeId, PlacedFrame)> {
    let mut placed = vec![];
    let mut work = FrameWork { left: MAX_FRAME_WORK, skipped: false };
    let at = doc.index_paths(infos.iter().map(|i| i.id));
    for (info, content) in infos.iter().zip(content) {
        let Some(at) = at.get(&info.id) else { continue };
        let Some(mut frame) = doc.node_at(at).and_then(Node::type_path_shape) else { continue };
        let bounds = frame.geometric_bounds();
        let framed = |other: Option<Rect>, within: f64| {
            let near = |(a, b): (Rect, Rect)| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= within);
            bounds.zip(other).is_some_and(near)
        };
        let clips = clipping.contains(&info.id);
        let ids = [doc.alloc_id(), doc.alloc_id()];
        let Some(slot) = doc.node_mut_at(at) else { continue };
        let NodeKind::Text(held) = &mut slot.kind else { continue };
        let paint = held.type_path_paint.take();
        if let Content::Made(node, ..) = content
            && let NodeKind::Text(t) = &mut node.kind
            && t.type_path_outline().is_some_and(|own| clips || framed(own.bounds(), 0.01))
        {
            t.type_path_paint = paint;
            continue;
        }
        if clips {
            if !notes.iter().any(|n| n == CLIPPING_FRAME_UNPAINTED) {
                notes.push(CLIPPING_FRAME_UNPAINTED.into());
            }
            continue;
        }
        if masked > 0 && masked + at.len() >= vectorcraft_doc::MAX_DEPTH {
            if !notes.iter().any(|n| n == DEEP_FRAME_UNPAINTED) {
                notes.push(DEEP_FRAME_UNPAINTED.into());
            }
            continue;
        }
        if let Content::Page(parts) = content {
            parts.retain(|p| !draws_frame(p, &frame, 0.5, &mut work));
        }
        frame.id = ids[1];
        if let Content::Page(parts) = content
            && at.len() < vectorcraft_doc::MAX_DEPTH
            && parts.iter().any(|p| at.len() + levels(p) > vectorcraft_doc::MAX_DEPTH)
        {
            if !parts_grouped(slot, parts) {
                parts.insert(0, Arc::new(frame));
            } else if !notes.iter().any(|n| n == DEEP_FRAME_UNPAINTED) {
                notes.push(DEEP_FRAME_UNPAINTED.into());
            }
            continue;
        }
        let mut group = Node::group(ids[0], vec![]);
        if at.len() < vectorcraft_doc::MAX_DEPTH {
            (group.visible, group.locked) = (slot.visible, slot.locked);
            (group.opacity, group.blend, group.isolate) = (slot.opacity, slot.blend, slot.isolate);
            (group.knockout, group.knockout_shape) = (slot.knockout, slot.knockout_shape);
            (slot.visible, slot.locked) = (true, false);
            (slot.opacity, slot.blend, slot.isolate) = (1.0, vectorcraft_color::BlendMode::Normal, false);
            (slot.knockout, slot.knockout_shape) = (vectorcraft_doc::Knockout::Neutral, false);
            group.extras_mut().wrap = slot.extras_mut().wrap.take();
            placed.push((info.id, PlacedFrame::Group(group.id)));
            if let Content::Page(parts) = content
                && slot.extras().mask.is_some()
                && parts.iter().any(|p| p.extras().mask.is_some())
            {
                parts.insert(0, Arc::new(frame));
                group.kind = NodeKind::Group { children: vec![Arc::new(slot.clone())], clip: false };
                *slot = group;
                continue;
            }
            group.extras_mut().mask = slot.extras_mut().mask.take();
        } else {
            // The depth limit merges this group into the one around it, so each member keeps the
            // slot's state for itself.
            (frame.visible, frame.locked) = (slot.visible, slot.locked);
            (frame.opacity, frame.blend, frame.knockout_shape) = (slot.opacity, slot.blend, slot.knockout_shape);
            placed.push((info.id, PlacedFrame::Beside(frame.id)));
        }
        group.kind = NodeKind::Group { children: vec![Arc::new(frame), Arc::new(slot.clone())], clip: false };
        *slot = group;
    }
    if work.skipped && !notes.iter().any(|n| n == FRAME_UNCOMPARED) {
        notes.push(FRAME_UNCOMPARED.into());
    }
    placed
}

/// The most segments [`draws_frame`] compares point by point in each of the two outlines; past it
/// only a path with the frame's anchors matches.
const MAX_FRAME_SEGMENTS: usize = 256;

/// The most anchors of a closed page path [`draws_frame`] tries as the one that matches the frame's
/// first, anchor by anchor.
const MAX_FRAME_STARTS: usize = 4;

/// About how many point lookups the point-by-point comparisons of [`draws_frame`] make in one
/// import; past it only page paths with a frame's anchors match.
const MAX_FRAME_WORK: usize = 4_000_000;

/// The note for page paths that the limits of [`draws_frame`] kept from being compared with a text
/// frame they may draw.
const FRAME_UNCOMPARED: &str = "page paths too complex to compare with a text frame they lie on are kept beside its paint";

/// What the point-by-point comparisons of [`draws_frame`] may still cost in one import, and whether
/// a page path went uncompared for the limits.
struct FrameWork {
    left: usize,
    skipped: bool,
}

/// The longest dash pattern [`drawn_dashes`] cuts to its shortest repeat.
const MAX_DASH_REPEAT: usize = 64;

/// A stroke's dashes as they draw: none for a solid stroke, an odd pattern given twice and a pattern
/// that repeats itself cut to its shortest repeat, with the offset within one period of the pattern.
fn drawn_dashes(dash: Option<&vectorcraft_doc::Dash>) -> Option<(Vec<f64>, f64)> {
    let d = dash.filter(|d| d.is_dashed())?;
    let twice = d.pattern.len() % 2 == 1;
    let mut pattern: Vec<f64> = d.pattern.iter().chain(d.pattern.iter().filter(|_| twice)).copied().collect();
    let len = pattern.len();
    // Within the tolerance the comparison uses; patterns past `MAX_DASH_REPEAT` values are kept as
    // written.
    let repeats = |k: &usize| len.is_multiple_of(*k) && pattern.iter().zip(pattern.iter().skip(*k)).all(|(x, y)| (x - y).abs() <= 0.01);
    if len <= MAX_DASH_REPEAT
        && let Some(k) = (2..len).step_by(2).find(repeats)
    {
        pattern.truncate(k);
    }
    let period: f64 = pattern.iter().sum();
    let offset = if period > 0.0 && d.offset.is_finite() { d.offset.rem_euclid(period) } else { d.offset };
    Some((pattern, offset))
}

/// Is `part`, a path of the page, the page's own drawing of `frame`, the path a text frame paints
/// as? Each of its painted fills and strokes is one of the frame's, in the same paint (a stroke in the
/// same width and dashes as they draw), and it is closed where the frame is (a path that only fills
/// is closed). Its box and its outline are the frame's within `within`: its anchors and handles are
/// the frame's, in order or traced the other way, or, both ways, each anchor of one and the points a
/// quarter, half and three quarters along each of its segments lie that near the other, while `work`
/// ([`MAX_FRAME_WORK`]) lasts. Another path in the frame's box, such as a line across it, is not.
fn draws_frame(part: &Node, frame: &Node, within: f64, work: &mut FrameWork) -> bool {
    use craft_geom::ParamCurve;
    let (NodeKind::Path { path: a, .. }, NodeKind::Path { path: b, .. }) = (&part.kind, &frame.kind) else { return false };
    let same = |x: &vectorcraft_color::Paint, y: &vectorcraft_color::Paint| match (x.color(), y.color()) {
        (Some(x), Some(y)) => x.to_rgb().iter().zip(y.to_rgb()).all(|(p, q)| (p - q).abs() <= 0.01),
        _ => x == y,
    };
    let dashes_alike = |x: Option<(Vec<f64>, f64)>, y: Option<(Vec<f64>, f64)>| match (x, y) {
        (None, None) => true,
        (Some((p, o)), Some((q, r))) => p.len() == q.len() && p.iter().zip(&q).all(|(s, t)| (s - t).abs() <= 0.01) && (o - r).abs() <= 0.01,
        _ => false,
    };
    // A stroke is the frame's in its width and dashes too.
    let alike = |i: &vectorcraft_doc::AppearanceItem, f: &vectorcraft_doc::AppearanceItem| match (i, f) {
        (vectorcraft_doc::AppearanceItem::Fill(x), vectorcraft_doc::AppearanceItem::Fill(y)) => same(&x.paint, &y.paint),
        (vectorcraft_doc::AppearanceItem::Stroke(x), vectorcraft_doc::AppearanceItem::Stroke(y)) => {
            same(&x.paint, &y.paint)
                && (x.width - y.width).abs() <= 0.01
                && dashes_alike(drawn_dashes(x.dash.as_ref()), drawn_dashes(y.dash.as_ref()))
        }
        _ => false,
    };
    let mut painted = part.appearance.items.iter().filter(|i| !i.paint().is_none()).peekable();
    // A fill paints a subpath as closed whether or not the path closes it.
    let stroked = |n: &Node| n.appearance.items.iter().any(|i| !i.is_fill() && !i.paint().is_none());
    let shut = |p: &PathData| PathData::new(p.subpaths.iter().map(|s| s.closed_for_fill()).collect());
    let (shut_a, shut_b);
    let a = if stroked(part) {
        a
    } else {
        shut_a = shut(a);
        &shut_a
    };
    let b = if stroked(frame) {
        b
    } else {
        shut_b = shut(b);
        &shut_b
    };
    // An open page path is not a closed frame's drawing, nor a closed one an open frame's.
    let closed = |p: &PathData| p.subpaths.iter().all(|s| s.closed);
    if painted.peek().is_none() || a.subpaths.is_empty() || closed(a) != closed(b) {
        return false;
    }
    if !painted.all(|i| frame.appearance.items.iter().any(|f| alike(i, f))) {
        return false;
    }
    let boxed = |(x, y): (Rect, Rect)| [x.x0 - y.x0, x.y0 - y.y0, x.x1 - y.x1, x.y1 - y.y1].iter().all(|d| d.abs() <= within);
    if !a.bounds().zip(b.bounds()).is_some_and(boxed) {
        return false;
    }
    let close = |p: craft_geom::Point, q: craft_geom::Point| (p - q).hypot() <= within;
    // Each anchor of a subpath as its point and its two handles, forwards or traced the other way
    // (the handles swap). The handles past the ends of an open one draw nothing and count as its ends.
    let points = |s: &craft_geom::SubPath, back: bool| -> Vec<[craft_geom::Point; 3]> {
        let all = s.anchors.iter().enumerate().map(|(i, x)| {
            let h_in = if s.closed || i > 0 { x.h_in } else { x.p };
            let h_out = if s.closed || i + 1 < s.anchors.len() { x.h_out } else { x.p };
            if back { [x.p, h_out, h_in] } else { [x.p, h_in, h_out] }
        });
        if back { all.rev().collect() } else { all.collect() }
    };
    // A closed subpath can start at any of its anchors: each anchor of `s` near `t`'s first is tried
    // as its start, up to `MAX_FRAME_STARTS` of them.
    let matches = |s: &[[craft_geom::Point; 3]], t: &[[craft_geom::Point; 3]], closed: bool| {
        let Some(first) = t.first() else { return s.is_empty() };
        let from = |start: usize| {
            let mut x = s.iter().cycle().skip(start);
            t.iter().all(|y| x.next().is_some_and(|x| x.iter().zip(y).all(|(p, q)| close(*p, *q))))
        };
        let starts = if closed { s.len() } else { 1 };
        s.len() == t.len() && s.iter().take(starts).enumerate().filter(|(_, x)| close(x[0], first[0])).take(MAX_FRAME_STARTS).any(|(k, _)| from(k))
    };
    let in_order = a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(s, t)| {
            let want = points(t, false);
            s.closed == t.closed
                && s.anchors.len() == t.anchors.len()
                && [false, true].into_iter().any(|back| matches(&points(s, back), &want, t.closed))
        });
    let segments = |p: &PathData| p.subpaths.iter().map(|s| s.segment_count()).sum::<usize>();
    let (m, n) = (segments(a), segments(b));
    // The point-by-point comparison looks up about four points per segment of each outline in the
    // other one: what it costs comes out of `work`, which every frame of the import shares.
    let cost = m.saturating_add(1).saturating_mul(n.saturating_add(1)).saturating_mul(8);
    if in_order {
        return true;
    }
    if m > MAX_FRAME_SEGMENTS || n > MAX_FRAME_SEGMENTS || cost > work.left {
        work.skipped = true;
        return false;
    }
    work.left -= cost;
    let on = |from: &PathData, to: &PathData| {
        let near = |p: craft_geom::Point| to.nearest(p).is_some_and(|(.., d)| d <= within);
        from.subpaths.iter().all(|s| {
            s.anchors.iter().all(|a| near(a.p))
                && (0..s.segment_count()).all(|i| {
                    let c = s.segment(i);
                    [0.25, 0.5, 0.75].into_iter().all(|t| near(c.eval(t)))
                })
        })
    };
    on(a, b) && on(b, a)
}

/// Take object `id` out of `nodes` (`hide`: leave it, hidden); whether it was there.
fn take_out(nodes: &mut Vec<Arc<Node>>, id: NodeId, hide: bool) -> bool {
    if let Some(i) = nodes.iter().position(|n| n.id == id) {
        if hide {
            if let Some(n) = nodes.get_mut(i) {
                Arc::make_mut(n).visible = false;
            }
        } else {
            nodes.remove(i);
        }
        return true;
    }
    nodes.iter_mut().any(|n| !matches!(n.kind, NodeKind::Compound { .. }) && Arc::make_mut(n).children_mut().is_some_and(|c| take_out(c, id, hide)))
}

/// A line of text object `t`, spelled ([`spelling`]), with the box it is laid out in (in the
/// coordinates of `t`'s document), for each line with a letter or digit.
fn laid_out_lines(t: &vectorcraft_doc::TextObject) -> Vec<(Rect, String)> {
    laid_out_lines_with_ink(t, false).into_iter().map(|(line, spelled, ..)| (line, spelled)).collect()
}

/// [`laid_out_lines`], each line with the areas its glyphs paint in the document ([`painted`];
/// `ink`, none without it) and points of them: the points their segments start and end at, at most [`INK_POINTS`] of them,
/// spread over the line.
fn laid_out_lines_with_ink(t: &vectorcraft_doc::TextObject, ink: bool) -> Vec<(Rect, String, Vec<craft_geom::Point>, Vec<kurbo::BezPath>)> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let text = t.plain_text();
    let to_doc = t.xf * lay.line_xf;
    lay.lines
        .iter()
        .filter_map(|l| {
            let spelled = spelling(text.get(l.start..l.end)?);
            let line = Rect::new(l.x0.min(l.x1), l.baseline - l.ascent, l.x0.max(l.x1), l.baseline + l.descent);
            let glyphs = l.glyph_start..l.glyph_end;
            let outlines: Vec<kurbo::BezPath> = if ink {
                lay.glyphs.get(glyphs).unwrap_or_default().iter().filter_map(|g| painted(t, g, l.ascent, l.descent).map(|p| t.xf * &p)).collect()
            } else {
                vec![]
            };
            let all: Vec<craft_geom::Point> = outlines.iter().flat_map(|o| o.elements().iter().filter_map(|e| e.end_point())).collect();
            let step = all.len().div_ceil(INK_POINTS).max(1);
            let points = all.into_iter().step_by(step).collect();
            (!spelled.is_empty()).then(|| (to_doc.transform_rect_bbox(line), spelled, points, outlines))
        })
        .collect()
}

/// The area glyph `g` of text object `t` paints, in text space: its outline when its run is filled,
/// the band its run's stroke paints along the outline when the run is only stroked, and the glyph's
/// box (`ascent` above its baseline, `descent` below) for a glyph drawn as a picture or as art, which
/// has no outline. `None`: nothing of it is painted.
fn painted(t: &vectorcraft_doc::TextObject, g: &vectorcraft_text::PositionedGlyph, ascent: f64, descent: f64) -> Option<kurbo::BezPath> {
    let style = &t.runs.get(g.run)?.style;
    if g.outline.elements().is_empty() {
        let drawn = g.image.is_some() || g.colour.is_some();
        let (x0, x1) = (g.origin.x.min(g.origin.x + g.advance), g.origin.x.max(g.origin.x + g.advance));
        return drawn.then(|| kurbo::Shape::to_path(&Rect::new(x0, g.origin.y - ascent, x1, g.origin.y + descent), 0.1));
    }
    if !matches!(style.fill, vectorcraft_color::Paint::None) {
        return Some(g.outline.clone());
    }
    (!matches!(style.stroke, vectorcraft_color::Paint::None) && style.stroke_width > 0.0)
        .then(|| kurbo::stroke(g.outline.iter(), &kurbo::Stroke::new(style.stroke_width), &kurbo::StrokeOpts::default(), 0.01))
}

/// The shape of clipping path `n`, a path or a compound path, with its fill rule.
fn clip_shape(n: &Node) -> Option<(craft_geom::PathData, craft_geom::FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            let subpaths = children.iter().map(|c| c.path_data().map(|p| p.subpaths.clone())).collect::<Option<Vec<_>>>()?;
            Some((craft_geom::PathData::new(subpaths.into_iter().flatten().collect()), *rule))
        }
        _ => None,
    }
}

/// How much [`clips_show`] may spend on one page's type: the sum, over the glyphs and clipping paths
/// it intersects, of the squared number of their segments.
const CLIP_WORK: usize = 1 << 24;

/// Whether the clipping paths `shapes` all show some part of a glyph among `outlines`. A clipping path
/// this can't read, a failed intersection or `budget` running out count as showing it: the line is
/// then taken to draw, which keeps type rather than taking it out.
fn clips_show(outlines: &[kurbo::BezPath], shapes: &[Option<(craft_geom::PathData, craft_geom::FillRule)>], budget: &mut usize) -> bool {
    let segments = |p: &craft_geom::PathData| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>();
    outlines.iter().any(|outline| {
        let mut area = craft_geom::PathData::from_bezpath(outline);
        let mut rule = craft_geom::FillRule::NonZero;
        for shape in shapes {
            let Some((clip, clip_rule)) = shape else { return true };
            let count = segments(&area).saturating_add(segments(clip));
            let Some(left) = budget.checked_sub(count.saturating_mul(count)) else { return true };
            *budget = left;
            match craft_pathops::try_boolean_checked(
                &area,
                rule,
                clip,
                *clip_rule,
                craft_pathops::BoolOp::Intersect,
                craft_pathops::DEFAULT_PRECISION,
            ) {
                Ok(common) => area = common,
                Err(_) => return true,
            }
            rule = craft_geom::FillRule::NonZero;
            if area.subpaths.is_empty() {
                return false;
            }
        }
        area.bounds().is_some_and(|b| b.area() > 0.0)
    })
}

/// The most points of a line's glyphs [`page_lines`] tests against the clipping paths around it.
const INK_POINTS: usize = 256;

/// The lines of the page's type that draw near any of `near` (boxes in the layers' document), each
/// with where it lies there ([`laid_out_lines`]): type that is shown, not fully transparent and
/// filled or stroked, the part of each line inside every clipping group's path around it.
fn page_lines(frame: &Frame<'_>, near: &[Rect]) -> Vec<(Rect, String)> {
    struct Walk<'a> {
        frame: &'a Frame<'a>,
        near: &'a [Rect],
        clips: Vec<Rect>,
        /// The clipping paths around the node walked, by shape: `None` for one this can't read.
        shapes: Vec<Option<(craft_geom::PathData, craft_geom::FillRule)>>,
        /// What [`clips_show`] may still spend.
        budget: usize,
        out: Vec<(Rect, String)>,
    }
    // `lineage`: the layer and the containers down to `n`, which is last.
    fn walk<'n>(n: &'n Node, lineage: &mut Vec<&'n Node>, w: &mut Walk<'_>) {
        if !n.visible || n.opacity <= 0.0 {
            return;
        }
        lineage.push(n);
        if let NodeKind::Text(t) = &n.kind
            && t.runs
                .iter()
                .any(|r| !matches!(r.style.fill, vectorcraft_color::Paint::None) || !matches!(r.style.stroke, vectorcraft_color::Paint::None))
            && let Some(bounds) = n.visual_bounds()
            && let Some((_, shift)) = w.frame.pages.get(w.frame.page_of(n, bounds))
        {
            let shift = *shift;
            if w.near.iter().any(|b| shift.transform_rect_bbox(bounds).intersect(*b).area() > 0.0) {
                // The clipping paths' boxes rule out most of what they hide; whether a point of its
                // glyphs' outlines, or else any of the glyphs' area, lies inside every one of them decides.
                let clips = (!w.clips.is_empty()).then(|| vectorcraft_doc::hit::AncestorClips::of_lineage(lineage, Default::default()));
                for (line, spelled, ink, outlines) in laid_out_lines_with_ink(t, clips.is_some()) {
                    let shown = w.clips.iter().fold(line, |r, clip| r.intersect(*clip));
                    // A clip can also show a part of a glyph that holds none of its points.
                    let drawn = shown.area() > 0.0
                        && clips.as_ref().is_none_or(|c| ink.iter().any(|p| c.contains(*p)) || clips_show(&outlines, &w.shapes, &mut w.budget));
                    if drawn {
                        w.out.push((shift.transform_rect_bbox(shown), spelled));
                    }
                }
            }
        }
        let clip = match &n.kind {
            NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } if n.clips() => {
                n.clipping_path().and_then(|c| c.geometric_bounds().map(|b| (b, clip_shape(c))))
            }
            _ => None,
        };
        let clipped = clip.is_some();
        if let Some((bounds, shape)) = clip {
            w.clips.push(bounds);
            w.shapes.push(shape);
        }
        for c in n.children().into_iter().flatten() {
            walk(c, lineage, w);
        }
        if clipped {
            w.clips.pop();
            w.shapes.pop();
        }
        lineage.pop();
    }
    let mut w = Walk { frame, near, clips: vec![], shapes: vec![], budget: CLIP_WORK, out: vec![] };
    for l in &frame.page.layers {
        walk(l, &mut vec![], &mut w);
    }
    w.out
}

/// Whether the page draws every line of text object `n` ([`page_lines`]), each where one of
/// its own lines lies and not yet taken by another object (`used`), though the page's type wasn't
/// matched to it (one of the page's text objects can hold the lines of several of the file's,
/// #13055): the lines it takes are marked used. Small type differs from the page in too few of the
/// compared pixels to be weighed.
fn spelled_by_page(n: &Node, page: &[(Rect, String)], used: &mut [bool]) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    let lines = laid_out_lines(t);
    let mut by_spelling: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
    for (i, (_, spelled)) in page.iter().enumerate() {
        if !used.get(i).copied().unwrap_or(true) {
            by_spelling.entry(spelled.as_str()).or_default().push(i);
        }
    }
    let mut taken: Vec<usize> = Vec::with_capacity(lines.len());
    for (at, spelled) in &lines {
        let candidates = by_spelling.get_mut(spelled.as_str());
        let Some((k, i)) = candidates.as_ref().and_then(|c| c.iter().copied().enumerate().find(|&(_, i)| page[i].0.intersect(*at).area() > 0.0))
        else {
            return false;
        };
        // Taken out in place, so the next line looks at the page's lines in the same order.
        if let Some(c) = candidates {
            c.remove(k);
        }
        taken.push(i);
    }
    for &i in &taken {
        used[i] = true;
    }
    !taken.is_empty()
}

/// The text objects made from the file's text document that show and print on a page's area (the
/// frame's first page or another one, [`Frame::more`]), where the page has no type to match them, and
/// that the layers look no worse without on every page they lie on, are not drawn by the app that
/// wrote the file (which paints every shown text object; it keeps the type of what was turned to
/// outlines): they are taken out. How many. `reflow`: the type is all laid out again from the text
/// document (see [`compare`]).
pub(super) fn prune_unseen(frame: &Frame<'_>, view: &mut PageView, doc: &mut Document, reflow: bool) -> usize {
    let mut found = vec![];
    unmark(&mut doc.layers, true, true, frame.non_printing, &mut found);
    if found.is_empty() || found.len() > MAX_WEIGHED {
        return 0;
    }
    let pages = view.regions(frame.rect);
    let near: Vec<Rect> = found.iter().filter_map(|(_, b)| *b).collect();
    let page_type = page_lines(frame, &near);
    let mut used = vec![false; page_type.len()];
    // Taking a text object out changes only what is drawn in its box. When the art on a page would
    // still differ from it by more than `compare` allows with every candidate gone, pruning doesn't
    // make that page pass: the objects on it aren't drawn again one by one (#758).
    let margin = OUTLINE_REACH + 1.0;
    let hopeless: Vec<bool> = view
        .differences(doc, frame.rect, reflow)
        .iter()
        .zip(&pages)
        .map(|(with, rect)| {
            let boxes: f64 = found.iter().filter_map(|(_, b)| *b).map(|b| b.inflate(margin, margin).intersect(*rect).area().max(0.0)).sum();
            with.weighed(reflow) - boxes / rect.area().max(1e-9) > MAX_DIFFERENCE
        })
        .collect();
    // Weighed by colour, not only lightness: a text object's red stroke over a dark red one is no
    // less there for being about as light (#1102). The view keeps each page's drawing and share: a
    // removal has only the pages in `on` drawn again.
    let mut removed = 0;
    for (id, bounds) in found {
        // A removal before it can have let its area type flow differently.
        let bounds = if removed > 0 { doc.node(id).and_then(|n| n.visual_bounds()) } else { bounds };
        let Some(b) = bounds else { continue };
        let mut lies = pages_touched(b, &pages, 0.0);
        if lies.is_empty() || doc.node(id).is_some_and(|n| spelled_by_page(n, &page_type, &mut used)) {
            continue;
        }
        // The pages its strokes and effects can reach past its box are drawn again too.
        let mut on = pages_touched(b, &pages, margin);
        // Area type that flows around it can reach other pages: they are all weighed.
        if has_wraps(doc) {
            (lies, on) = ((0..pages.len()).collect(), (0..pages.len()).collect());
        }
        if lies.iter().any(|i| hopeless.get(*i).copied().unwrap_or(true)) {
            continue;
        }
        let mut without = doc.clone();
        if !take_out(&mut without.layers, id, true) {
            continue;
        }
        // Area type that wrapped around the text object flows without it.
        relayout_wrapped(&mut without);
        let shares = view.weigh_without(doc, &without, &on);
        if shares.len() == on.len() && shares.iter().all(|(_, before, after)| after - before <= UNSEEN_MARGIN) {
            take_out(&mut doc.layers, id, false);
            relayout_wrapped(doc);
            // Only the pages in `on` can draw differently (every page when type wraps).
            view.adopt(doc);
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod candidate_tests {
    use super::*;

    use vectorcraft_color::{Color, Paint, SwatchGroup};
    use vectorcraft_doc::ImageObject;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::swatches::swatch_scans;

    /// A Transform with Transform Objects off leaves the path where it is, also when the switch is stored
    /// as a number.
    #[test]
    fn a_transform_moves_a_path_as_its_objects_switch_says() {
        for (objects, moved) in [(serde_json::json!(1), true), (serde_json::json!(0), false), (serde_json::json!(false), false)] {
            let path = PathData::single(craft_geom::SubPath::polyline(&[(0.0, 0.0), (90.0, 0.0)].map(craft_geom::Point::from), false));
            let mut n = Node::path(NodeId(1), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let params = serde_json::json!({"moveH": 30.0, "objects": objects});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            assert_eq!(moved_by_effects(&n), moved, "{objects}");
        }
    }

    #[test]
    fn exhausted_story_line_work_leaves_the_file_to_its_page() {
        use crate::import::tests_native::{native_with_text, unsplit_text_document};
        let data = native_with_text("", &unsplit_text_document(&[("A\r", 0, (8200.0, 8200.0), (0.0, 0.0), 0.0)]));
        let story = Texts::read(data.as_bytes()).unwrap().story(0).map(Arc::new).unwrap();
        let template = (50.0, 50.0);
        let lines = story.line_starts(template);
        let [(_, (x, y))] = lines.as_slice() else { panic!("expected one story line") };
        let text = TextObject::point(craft_geom::Point::new(*x, *y), "A", vectorcraft_doc::CharStyle::default());
        let shown = [vec![Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))]];
        let infos = [SlotInfo { id: NodeId(1), story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None, key: false }];
        let stories = [Some(story)];
        let read = |work| {
            slot_content(
                &infos,
                (&stories, vec![None]),
                (Some(template), Affine::IDENTITY),
                None::<fn() -> Result<Vec<Vec<Arc<Node>>>, &'static str>>,
                ([&shown, &[]], &InstanceType::default(), false),
                &mut vec![],
                work,
            )
        };
        // One window lookup, one line, and one byte from each string.
        assert!(read(4).is_ok());
        assert_eq!(read(3).err().as_deref(), Some(STORY_LINE_WORK_EXHAUSTED));
    }

    /// A fill-only open page path draws the frame it lies on also when one of the two has handles past
    /// its ends, which its fill does not draw.
    #[test]
    fn handles_past_the_ends_of_a_filled_frame_do_not_tell_it_from_its_drawing() {
        let corner = [(0.0, 0.0), (90.0, 0.0), (90.0, 90.0)].map(craft_geom::Point::from);
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let path = |sp: craft_geom::SubPath| Node::path(NodeId(1), PathData::single(sp), look());
        let frame = craft_geom::SubPath::polyline(&corner, false);
        let mut drawing = frame.clone();
        // Setting only `closed` keeps the same bounds but puts the closing curve's midpoint far from y = x.
        drawing.anchors[0].h_in = craft_geom::Point::new(0.0, 90.0);
        drawing.anchors[2].h_out = craft_geom::Point::new(0.0, 90.0);
        let mut curved = drawing.clone();
        curved.closed = true;
        let frame = path(frame);
        let mut work = FrameWork { left: MAX_FRAME_WORK, skipped: false };
        assert!(draws_frame(&path(drawing), &frame, 0.5, &mut work));
        assert!(!draws_frame(&path(curved), &frame, 0.5, &mut work));
    }

    /// A stroked open page path matches its frame without the handles past its ends too, traced either
    /// way, also when no work is left for the point-by-point comparison.
    #[test]
    fn handles_past_the_ends_of_a_stroked_frame_do_not_tell_it_from_its_drawing() {
        let look = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let path = |sp: craft_geom::SubPath| Node::path(NodeId(1), PathData::single(sp), look());
        let corner = [(0.0, 0.0), (90.0, 0.0), (90.0, 90.0)].map(craft_geom::Point::from);
        let frame = path(craft_geom::SubPath::polyline(&corner, false));
        let mut back = corner;
        back.reverse();
        for points in [corner, back] {
            let mut drawing = craft_geom::SubPath::polyline(&points, false);
            drawing.anchors[0].h_in = craft_geom::Point::new(0.0, 90.0);
            drawing.anchors[2].h_out = craft_geom::Point::new(0.0, 90.0);
            let mut work = FrameWork { left: 0, skipped: false };
            assert!(draws_frame(&path(drawing), &frame, 0.5, &mut work), "{points:?}");
        }
    }

    /// Instances placed for art drawn twice as large show it where it was, so an envelope around one
    /// still maps from the box it mapped from, whichever box that is.
    #[test]
    fn an_envelope_keeps_its_source_when_its_instances_are_placed_again() {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, EnvelopeSource, WARP_NET, envelope_source, keep_envelope_source};
        let xf = Affine::translate((100.0, 50.0));
        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(instance)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::default(),
        };
        let square = Rect::new(90.0, 40.0, 110.0, 60.0);
        for bounds in [square, Rect::new(70.0, 45.0, 140.0, 58.0)] {
            let mut n = Node::new(NodeId(2), envelope.clone());
            keep_envelope_source(&mut n, Some(EnvelopeSource { bounds, edit_margin: false }));
            place_instances_in(&mut n, Affine::scale(0.5));
            let source = envelope_source(&n).unwrap().bounds;
            let off = [source.x0 - bounds.x0, source.y0 - bounds.y0, source.x1 - bounds.x1, source.y1 - bounds.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{bounds:?}: {source:?}");
            let NodeKind::SymbolInstance { xf: placed, .. } = &n.children().unwrap()[0].kind else { panic!("{n:?}") };
            assert_eq!(*placed, xf * Affine::scale(0.5));
        }
    }

    /// Ten letters of 8 points with their baseline at `y`, which need five outlines.
    fn words(y: f64) -> Vec<Arc<Node>> {
        let style = vectorcraft_doc::CharStyle { size: 8.0, ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(10.0, y), "Ten letters", style);
        vec![Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))))]
    }

    /// Five contours of `side` points per baseline, changed by `change`.
    fn outlines_at(side: f64, baselines: &[f64], change: &dyn Fn(&mut Node)) -> Document {
        let mut doc = Document::new(200.0, 200.0);
        let layer = doc.layers[0].id;
        for (y, i) in baselines.iter().copied().flat_map(|y| (0..5).map(move |i| (y, i))) {
            let (id, x) = (doc.alloc_id(), 10.0 + 5.0 * f64::from(i));
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(id, craft_geom::shapes::rectangle(Rect::new(x, y - side, x + side, y)), look);
            change(&mut n);
            doc.insert(Some(layer), usize::MAX, n).unwrap();
        }
        doc
    }

    /// How many of `objects` have outlines in `doc`, `None` when one of them lacks its own.
    fn outlined_in(objects: &[Vec<Arc<Node>>], doc: &Document) -> Option<usize> {
        let empty = Document::new(200.0, 200.0);
        let frame = Frame::alone(&empty, empty.artboards[0].rect);
        outlined_type(objects, doc, &frame).map(|found| found.objects.len())
    }

    /// Two lines of type share the contours between them: the first leaves the second enough of them
    /// and takes further ones that only it can use.
    #[test]
    fn type_shares_the_outlines_that_two_lines_can_use() {
        // `apart` contours that only one of the lines can use, on each side, and five between the lines.
        let outlines = |apart: usize| {
            outlines_at(4.0, &[78.0, 108.0, 140.0], &|n| {
                let b = n.geometric_bounds().unwrap();
                n.visible = b.y1 == 108.0 || b.x0 < 10.0 + 5.0 * apart as f64;
            })
        };
        for (apart, found) in [(3, Some(2)), (2, None)] {
            let doc = outlines(apart);
            assert_eq!(outlined_in(&[words(100.0), words(120.0)], &doc), found, "{apart} apart");
            assert_eq!(outlined_in(&[words(120.0), words(100.0)], &doc), found, "{apart} apart, the second line first");
        }
    }

    /// Beside text objects of the layers' own, the page's text that a tile draws isn't counted as
    /// outlines on the layers.
    #[test]
    fn a_tiles_words_beside_the_layers_own_text_are_not_counted_as_outlines() {
        let typed = |spelled: &str, y: f64| {
            let style = vectorcraft_doc::CharStyle { size: 8.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(10.0, y), spelled, style);
            Arc::new(Node::new(NodeId(900), NodeKind::Text(Box::new(text))))
        };
        let mut doc = Document::new(200.0, 200.0);
        // What is at the height 40 in the tile is drawn at 100 on the box.
        let mut def = PatternDef::new("Words", vec![typed("Words", 40.0)]);
        def.tile = Rect::new(0.0, 0.0, 200.0, 60.0);
        doc.patterns.push(def);
        let (layer, id) = (doc.layers[0].id, doc.alloc_id());
        let square = craft_geom::shapes::rectangle(Rect::new(5.0, 85.0, 155.0, 105.0));
        doc.insert(Some(layer), usize::MAX, Node::path(id, square, Appearance::basic(pattern_paint("Words"), Paint::None, 0.0))).unwrap();
        doc.insert(Some(layer), usize::MAX, Node::clone(&typed("Own", 40.0))).unwrap();
        let mut shown = vec![vec![typed("Own", 40.0)], vec![typed("Words", 100.0)], vec![typed("Else", 160.0)]];
        let empty = Document::new(200.0, 200.0);
        let frame = Frame::alone(&empty, empty.artboards[0].rect);
        let mut outlined = OutlinedType::default();
        let counted = page_type_elsewhere((true, true), &mut shown, &mut vec![], &doc, &[], (Some(&frame), true), &mut outlined);
        assert_eq!((counted, shown.len()), (Ok(1), 0));
    }

    /// Contours that live effects can move away from their paths stand for no type, also where the
    /// effect is on a group around them or on their only fill.
    #[test]
    fn outlines_moved_by_live_effects_are_not_those_of_the_type() {
        let effect = |id: &str, params: serde_json::Value, visible: bool| vectorcraft_doc::Effect { id: id.into(), params, visible };
        let away = || serde_json::json!({"moveH": 500.0});
        for (effect, found) in [
            (effect("distort.transform", away(), true), None),
            (effect("warp.arc", serde_json::json!({"bend": 50.0}), true), None),
            (effect("distort.transform", away(), false), Some(1)),
            (effect("distort.transform", serde_json::json!({"moveH": 500.0, "objects": false}), true), Some(1)),
            (effect("distort.transform", serde_json::json!({"scaleH": 100.0, "moveV": 0.0, "patterns": true}), true), Some(1)),
            (effect("stylize.dropShadow", serde_json::json!({}), true), Some(1)),
        ] {
            let own = outlines_at(4.0, &[100.0], &|n| n.appearance.effects = vec![effect.clone()]);
            assert_eq!(outlined_in(&[words(100.0)], &own), found, "{effect:?} on each path");
            let on_fill = outlines_at(4.0, &[100.0], &|n| *n.appearance.items[0].effects_mut() = vec![effect.clone()]);
            assert_eq!(outlined_in(&[words(100.0)], &on_fill), found, "{effect:?} on each fill");
            let mut around = outlines_at(4.0, &[100.0], &|_| {});
            Arc::make_mut(&mut around.layers[0]).appearance.effects = vec![effect.clone()];
            assert_eq!(outlined_in(&[words(100.0)], &around), found, "{effect:?} on the layer");
            // A fill of the layer's own is drawn apart from the paths in it.
            let mut beside = outlines_at(4.0, &[100.0], &|_| {});
            let mut fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
            *fill[0].effects_mut() = vec![effect.clone()];
            Arc::make_mut(&mut beside.layers[0]).appearance.items = fill;
            assert_eq!(outlined_in(&[words(100.0)], &beside), Some(1), "{effect:?} on the layer's own fill");
        }
    }

    /// A contour counts under a clipping path that its outline passes through, not where the clip only
    /// has the middle of its bounds.
    #[test]
    fn outlines_clipped_away_around_their_middle_are_not_those_of_the_type() {
        // Five L shapes of 4 points with a stroke of `weight`, each clipped to a square of `side` points
        // around its middle.
        let clipped = |side: f64, weight: f64| {
            let mut doc = Document::new(200.0, 200.0);
            let layer = doc.layers[0].id;
            for x in (0..5).map(|i| 10.0 + 5.0 * f64::from(i)) {
                let corners = [(0.0, 96.0), (0.5, 96.0), (0.5, 99.5), (4.0, 99.5), (4.0, 100.0), (0.0, 100.0)];
                let shape = craft_geom::SubPath::polyline(&corners.map(|(across, y)| craft_geom::Point::new(x + across, y)), true);
                let stroke = if weight > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
                let look = Appearance::basic(Paint::solid(Color::BLACK), stroke, weight);
                let letter = Node::path(doc.alloc_id(), PathData::new(vec![shape]), look);
                let square = craft_geom::shapes::rectangle(Rect::from_center_size((x + 2.0, 98.0), (side, side)));
                let mut clip = Node::path(doc.alloc_id(), square, Appearance::default());
                clip.set_clipping_path(true);
                let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(letter)], clip: true });
                doc.insert(Some(layer), usize::MAX, group).unwrap();
            }
            doc
        };
        assert_eq!(outlined_in(&[words(100.0)], &clipped(2.0, 0.0)), None);
        assert_eq!(outlined_in(&[words(100.0)], &clipped(3.6, 0.0)), Some(1));
        assert_eq!(outlined_in(&[words(100.0)], &clipped(2.0, 2.0)), Some(1), "the edge of the stroke is in the clip");
        // One diagonal crosses the clip, with both of its ends outside.
        let diagonal = |clip| outline_enters(&craft_geom::SubPath::polyline(&[(0.0, 0.0).into(), (10.0, 10.0).into()], false), clip);
        assert!(diagonal(Rect::new(4.0, 3.0, 6.0, 7.0)));
        assert!(!diagonal(Rect::new(1.0, 4.0, 3.0, 9.0)));
        // The fill of an open triangle ends at the line between its ends.
        let open = craft_geom::SubPath::polyline(&[(0.0, 0.0).into(), (10.0, 0.0).into(), (10.0, 10.0).into()], false);
        assert!(outline_enters(&open, Rect::new(4.0, 4.0, 6.0, 6.0)));
        assert!(!outline_enters(&open, Rect::new(6.0, 2.0, 8.0, 4.0)));
    }

    /// Visible painted contours of glyph size can count for nearby text. Each contour counts once,
    /// and text with fewer contours to spare claims its outlines first.
    #[test]
    fn outlines_of_type_are_found_lines_away_and_counted_once() {
        let outlines = |side: f64, change: &dyn Fn(&mut Node)| outlines_at(side, &[100.0], change);
        let empty = Document::new(200.0, 200.0);
        let frame = Frame::alone(&empty, empty.artboards[0].rect);
        let found = |objects: &[Vec<Arc<Node>>], doc: &Document| outlined_type(objects, doc, &frame).map(|found| found.objects.len());
        let plain = outlines(4.0, &|_| {});
        assert_eq!(found(&[words(100.0)], &plain), Some(1));
        let mut stacked = words(100.0);
        stacked.push(stacked[0].clone());
        assert_eq!(found(&[stacked], &plain), Some(1), "two paint passes share one set of outlines");
        assert_eq!(found(&[words(120.0)], &plain), Some(1), "two and a half times its size below");
        let page_copy = Frame::alone(&plain, plain.artboards[0].rect);
        assert!(outlined_type(&[words(100.0)], &plain, &page_copy).is_some(), "the page has the same contours");
        let mut split = Frame::alone(&empty, Rect::new(0.0, 0.0, 200.0, 110.0));
        split.pages.push((Rect::new(0.0, 200.0, 200.0, 290.0), Affine::translate(Vec2::new(0.0, -90.0))));
        assert!(outlined_type(&[words(120.0)], &plain, &split).is_none());
        let second = outlines_at(4.0, &[120.0], &|_| {});
        assert!(outlined_type(&[words(120.0)], &second, &split).is_some());
        let with_dots = outlines(4.0, &|n| {
            if let NodeKind::Path { path, .. } = &mut n.kind {
                path.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(15.0, 93.0, 16.0, 94.0)).subpaths);
            }
        });
        let areas = |doc| outlined_type(&[words(100.0)], doc, &frame).map(|found| found.areas);
        let Some(expected) = areas(&plain) else { panic!("the five glyph contours should match") };
        assert_eq!(areas(&with_dots), Some(expected));
        assert_eq!(found(&[words(150.0)], &plain), None, "too far below");
        assert_eq!(found(&[words(100.0), words(110.0)], &plain), None, "five contours for twenty letters");
        assert_eq!(found(&[words(100.0)], &outlines(1.0, &|_| {})), None, "dots are too small");
        // The line at 100 is closest to the only contours the line at 120 can use.
        let shared = outlines_at(4.0, &[78.0, 100.0], &|_| {});
        assert_eq!(found(&[words(100.0), words(120.0)], &shared), Some(2));
        assert_eq!(found(&[words(120.0), words(100.0)], &shared), Some(2));
        assert_eq!(found(&[words(100.0)], &outlines(13.0, &|_| {})), None, "larger than glyphs");
        assert_eq!(found(&[words(100.0)], &outlines(4.0, &|n| n.visible = false)), None, "hidden");
        assert_eq!(found(&[words(100.0)], &outlines(4.0, &|n| n.appearance = Appearance::default().into())), None, "without paint");
        let clipping = outlines(4.0, &|n| {
            if let NodeKind::Path { clipping, .. } = &mut n.kind {
                *clipping = true;
            }
        });
        assert_eq!(found(&[words(100.0)], &clipping), None, "clipping paths");
        let mut unprinted = plain.clone();
        if let NodeKind::Layer { printable, .. } = &mut Arc::make_mut(&mut unprinted.layers[0]).kind {
            *printable = false;
        }
        assert_eq!(found(&[words(100.0)], &unprinted), None, "a layer that doesn't print");
        let mut masked = plain.clone();
        let mask = vectorcraft_doc::OpacityMask::new(Node::group(masked.alloc_id(), vec![]), true);
        Arc::make_mut(&mut masked.layers[0]).extras_mut().mask = Some(Box::new(mask));
        assert_eq!(found(&[words(100.0)], &masked), None);
        // Wrap the outlines in a clip group.
        let clipped = |shape: PathData| {
            let mut doc = plain.clone();
            let mut children = std::mem::take(Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap());
            let mut path = Node::path(doc.alloc_id(), shape, Appearance::default());
            if let NodeKind::Path { clipping, .. } = &mut path.kind {
                *clipping = true;
            }
            children.insert(0, Arc::new(path));
            let group = Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true });
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, group).unwrap();
            doc
        };
        let clip_rect = |x| craft_geom::shapes::rectangle(Rect::new(x, 90.0, x + 40.0, 110.0));
        assert_eq!(found(&[words(100.0)], &clipped(clip_rect(0.0))), Some(1), "inside the clipping path");
        assert_eq!(found(&[words(100.0)], &clipped(clip_rect(100.0))), None, "clipped away");
        let mut two_contours = clip_rect(0.0);
        two_contours.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(5.0, 95.0, 30.0, 105.0)).subpaths);
        assert_eq!(found(&[words(100.0)], &clipped(two_contours)), None);
        let mut triangle = kurbo::BezPath::new();
        triangle.move_to((0.0, 90.0));
        triangle.line_to((40.0, 90.0));
        triangle.line_to((0.0, 110.0));
        triangle.close_path();
        assert_eq!(found(&[words(100.0)], &clipped(PathData::from_bezpath(&triangle))), None, "the triangle only fills half its bounds");
        // Spaces draw nothing, so they need no outlines.
        let mut spaces = words(20.0);
        if let NodeKind::Text(t) = &mut Arc::make_mut(&mut spaces[0]).kind {
            t.runs[0].text = "  ".into();
        }
        assert_eq!(found(&[spaces], &plain), Some(0));
    }

    /// Spot swatch `name` of gray `k`.
    fn ink(name: &str, k: f32) -> Swatch {
        Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true }
    }

    /// A square with id `id` painted with `paint`.
    fn painted(id: u64, paint: Paint) -> Node {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(NodeId(id), square, Appearance::basic(paint, Paint::None, 0.0))
    }

    /// The paint that links to swatch `w`.
    fn linked(w: &Swatch) -> Paint {
        Paint::Solid { color: w.paint.color().unwrap(), swatch: Some(w.name.clone()), tint: 1.0 }
    }

    /// The swatches and patterns that page art links to come with it once, those of a pattern's
    /// tile included, and those the document has alike are its own.
    #[test]
    fn page_art_brings_the_swatches_and_patterns_the_document_lacks() {
        // No spot ink: one of another color would come with a number.
        let red = Swatch { spot: false, ..ink("Red", 0.1) };
        let (blue, own) = (ink("Blue", 0.2), ink("Own", 0.3));
        let mut page = Document::new(100.0, 100.0);
        page.swatches = vec![red.clone(), blue.clone(), own.clone()].into();
        let dots = vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(painted(5, linked(&blue)))]);
        page.patterns = vec![dots, vectorcraft_doc::PatternDef::new("Rows", vec![Arc::new(painted(6, pattern_paint("Dots")))])];
        let mut doc = Document::new(100.0, 100.0);
        doc.swatches = vec![own.clone()].into();
        let art = [painted(1, linked(&red)), painted(2, linked(&own)), painted(3, pattern_paint("Rows"))];
        let nodes: Vec<&Node> = art.iter().collect();
        let mut resources = PageResources::new(&page);
        copy_page_resources(&mut doc, &mut resources, &nodes).unwrap();
        // The same art again finds everything there, also when the names are read again.
        copy_page_resources(&mut doc, &mut resources, &nodes).unwrap();
        copy_page_resources(&mut doc, &mut PageResources::new(&page), &nodes).unwrap();
        assert_eq!(doc.swatches.to_vec(), [own, blue, red]);
        assert_eq!(doc.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Rows", "Dots"]);

        // Another color of the name, and a link to no swatch of the page.
        doc.swatches = vec![ink("Red", 0.9)].into();
        let mut copy = |nodes: &[&Node]| copy_page_resources(&mut doc, &mut PageResources::new(&page), nodes);
        assert_eq!(copy(&nodes[..1]), Err("page art conflicts with swatch Red".into()));
        assert_eq!(copy(&[&painted(4, linked(&ink("Lost", 0.5)))]), Err("page art is missing swatch Lost".into()));
        assert_eq!(doc.swatches.to_vec(), [ink("Red", 0.9)]);
    }

    /// A swatch in a color group and the built-in Registration swatch are the document's own.
    #[test]
    fn page_art_finds_a_grouped_swatch_and_registration_in_the_document() {
        // No spot ink: one of another color would come with a number.
        let own = |k: f32| Swatch { spot: false, ..ink("Own", k) };
        let grouped = |k: f32| SwatchGroup { name: "Inks".into(), swatches: vec![ink("Other", 0.1), own(k)] };
        let mut page = Document::new(100.0, 100.0);
        page.swatches = vec![own(0.3)].into();
        let art = [painted(1, linked(&own(0.3))), painted(2, linked(registration()))];
        let nodes: Vec<&Node> = art.iter().collect();
        for (k, copied) in [(0.3, Ok(())), (0.9, Err("page art conflicts with swatch Own".to_string()))] {
            let mut doc = Document::new(100.0, 100.0);
            doc.swatches = vec![].into();
            doc.swatch_groups = vec![grouped(k)].into();
            assert_eq!(copy_page_resources(&mut doc, &mut PageResources::new(&page), &nodes), copied);
            assert!(doc.swatches.is_empty());
        }

        // A spot ink in its own color is the group's; one of another color comes with a number, and the
        // group keeps its own.
        page.swatches = vec![ink("Own", 0.3)].into();
        for (k, added) in [(0.3, None), (0.9, Some("Own 2"))] {
            let group = SwatchGroup { name: "Inks".into(), swatches: vec![ink("Own", k)] };
            let mut doc = Document::new(100.0, 100.0);
            doc.swatches = vec![].into();
            doc.swatch_groups = vec![group.clone()].into();
            let mut resources = PageResources::new(&page);
            assert_eq!(copy_page_resources(&mut doc, &mut resources, &nodes), Ok(()));
            assert_eq!(resources.names.inks.get("Own").map(String::as_str), added);
            let came: Vec<Swatch> = added.map(|name| Swatch { name: name.into(), ..ink("Own", 0.3) }).into_iter().collect();
            assert_eq!(doc.swatches.to_vec(), came);
            assert_eq!(doc.swatch_groups.to_vec(), [group]);
        }
    }

    /// Unread objects that each take page art with its own swatch and pattern have the names on the
    /// page and in the document read once between them.
    #[test]
    fn the_resources_for_many_unread_objects_are_read_once() {
        const OBJECTS: usize = 30;
        let square = |i: usize, from: f64, to: f64| {
            let x = i as f64 * 20.0;
            craft_geom::shapes::rectangle(Rect::new(x + from, from, x + to, to))
        };
        let width = OBJECTS as f64 * 20.0;
        let (mut doc, mut page) = (Document::new(width, 20.0), Document::new(width, 20.0));
        page.swatches = (0..OBJECTS).map(|i| ink(&format!("Ink {i}"), 0.5)).collect::<Vec<_>>().into();
        let tile = painted(1, Paint::solid(Color::BLACK));
        page.patterns = (0..OBJECTS).map(|i| PatternDef::new(&format!("Dots {i}"), vec![Arc::new(tile.clone())])).collect();
        let mut unread = vec![];
        for i in 0..OBJECTS {
            let object = Node::path(doc.alloc_id(), square(i, 2.0, 18.0), Appearance::default());
            unread.push((object.id, vec!["placed files".to_string()]));
            doc.insert(Some(doc.layers[0].id), i, object).unwrap();
            let paints = [linked(&page.swatches[i]), pattern_paint(&format!("Dots {i}"))];
            for (at, paint) in paints.into_iter().enumerate() {
                let from = 4.0 + at as f64 * 6.0;
                let art = Node::path(page.alloc_id(), square(i, from, from + 4.0), Appearance::basic(paint, Paint::None, 0.0));
                page.insert(Some(page.layers[0].id), i * 2 + at, art).unwrap();
            }
        }
        let had = (doc.swatches.len(), doc.patterns.len());
        let names = |d: &Document| d.swatches_iter().count() + d.patterns.len();
        let once = names(&doc) + names(&page);

        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, width, 20.0));
        let before = RESOURCES_READ.with(std::cell::Cell::get);
        replace_unread(&mut doc, &frame, &unread, &[], &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        assert_eq!(RESOURCES_READ.with(std::cell::Cell::get) - before, once);
        assert_eq!((doc.swatches.len(), doc.patterns.len()), (had.0 + OBJECTS, had.1 + OBJECTS));
    }

    #[test]
    fn the_swatches_of_page_art_are_found_without_a_search_for_each() {
        const INKS: usize = 200;
        let mut page = Document::new(100.0, 100.0);
        page.swatches = (0..INKS).map(|i| ink(&format!("Ink {i}"), 0.5)).collect::<Vec<_>>().into();
        let art: Vec<Node> = page.swatches.iter().map(|w| painted(1, linked(w))).collect();
        let mut doc = Document::new(100.0, 100.0);
        let had = doc.swatches.len();
        let before = swatch_scans();
        copy_page_resources(&mut doc, &mut PageResources::new(&page), &art.iter().collect::<Vec<_>>()).unwrap();
        assert_eq!(swatch_scans() - before, 0);
        assert_eq!(doc.swatches.len(), had + INKS);
    }

    /// Page art brings a spot ink whose name has another color in the document under a number, in its
    /// own colors and in the tiles it paints with. Art copied later takes the same swatch and tile.
    #[test]
    fn page_art_brings_an_ink_of_another_color_under_a_number() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::PatternDef;

        let harbor = |color: Color| Swatch { name: "Harbor".into(), paint: Paint::solid(color), global: true, spot: true };
        let filled = |id: u64, paint: Paint| Node::path(NodeId(id), PathData::default(), Appearance::basic(paint, Paint::None, 1.0));
        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let inked = Paint::Solid { color: cyan, swatch: Some("Harbor".into()), tint: 1.0 };
        let (mut doc, mut page) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
        doc.swatches = vec![harbor(magenta)].into();
        page.swatches = vec![harbor(cyan)].into();
        page.patterns = vec![PatternDef::new("Dots", vec![Arc::new(filled(7, inked.clone()))])];
        let tiled = filled(1, Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
        let mut solid = filled(2, inked);
        for node in [&tiled, &solid] {
            let mut resources = PageResources::new(&page);
            copy_page_resources(&mut doc, &mut resources, &[node]).unwrap();
            assert_eq!(resources.names.inks.get("Harbor").map(String::as_str), Some("Harbor 2"));
        }
        let mut resources = PageResources::new(&page);
        copy_page_resources(&mut doc, &mut resources, &[&tiled, &solid]).unwrap();
        resources.names.relink(&mut solid);
        assert_eq!(doc.swatches.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Harbor", "Harbor 2"]);
        assert_eq!(doc.patterns.len(), 1);
        for n in doc.patterns.iter().flat_map(|p| p.art.iter().map(Arc::as_ref)).chain([&solid]) {
            let fill = n.appearance.fill().map(|f| &f.paint);
            assert!(matches!(fill, Some(Paint::Solid { swatch: Some(link), .. }) if link == "Harbor 2"), "{fill:?}");
        }
    }

    /// Page art in a spot ink whose color the page has converted or rounded links to the document's
    /// swatch of that ink. An ink of its name in a color far from it gets a numbered swatch.
    #[test]
    fn page_art_links_to_the_ink_whose_color_the_page_converted() {
        use vectorcraft_color::{Color, Paint};

        let harbor = |color: Color| Swatch { name: "Harbor".into(), paint: Paint::solid(color), global: true, spot: true };
        let blue = Color::lab(50.0, -5.0, -30.0);
        let Color::Cmyk { c, m, y, k } = blue.separated() else { panic!("inks") };
        let [r, g, b] = blue.to_rgb();
        let rgb = Color::rgb(0.200_85, 0.4, 0.6);
        let orange = Color::cmyk(0.0, 0.6, 1.0, 0.0);
        let cases = [
            ("Lab as CMYK", blue, Color::cmyk(c, m, y, k), None),
            ("Lab as the CMYK of other settings", blue, Color::cmyk(c - 0.02, m + 0.02, y, k), None),
            ("Lab as RGB", blue, Color::rgb(r, g, b), None),
            ("RGB, rounded", rgb, Color::rgb(0.2008, 0.4, 0.6), None),
            ("Lab, another CMYK color", blue, orange, Some("Harbor 2")),
            ("RGB, another color", rgb, Color::rgb(0.21, 0.4, 0.6), Some("Harbor 2")),
        ];
        for (what, own, shown, numbered) in cases {
            let (mut doc, mut page) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
            doc.swatches = vec![harbor(own)].into();
            page.swatches = vec![harbor(shown)].into();
            let mut resources = PageResources::new(&page);
            let art = painted(1, linked(&harbor(shown)));
            copy_page_resources(&mut doc, &mut resources, &[&art]).unwrap();
            assert_eq!(resources.names.inks.get("Harbor").map(String::as_str), numbered, "{what}");
            let names: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, std::iter::once("Harbor").chain(numbered).collect::<Vec<_>>(), "{what}");
            assert_eq!(doc.swatch("Harbor"), Some(&harbor(own)), "{what}");
        }
    }

    /// An ink of page art keeps the numbered swatch it got first for all the art copied from the page,
    /// also when the document gets another numbered swatch in its color before that one.
    #[test]
    fn page_art_keeps_the_first_numbered_swatch_of_an_ink() {
        use vectorcraft_color::swatch::SwatchGroup;
        use vectorcraft_color::{Color, Paint};

        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let spot = |name: &str, color: Color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
        let (mut doc, mut page) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
        doc.swatches = vec![spot("Harbor", Color::cmyk(0.0, 1.0, 0.0, 0.0))].into();
        doc.swatch_groups = vec![SwatchGroup { name: "Inks".into(), swatches: vec![spot("Harbor 5", cyan)] }].into();
        page.swatches = vec![spot("Harbor", cyan)].into();
        let inked = Paint::Solid { color: cyan, swatch: Some("Harbor".into()), tint: 1.0 };
        let art = Node::path(NodeId(1), PathData::default(), Appearance::basic(inked, Paint::None, 1.0));
        let mut resources = PageResources::new(&page);
        for _ in 0..2 {
            copy_page_resources(&mut doc, &mut resources, &[&art]).unwrap();
            assert_eq!(resources.names.inks.get("Harbor").map(String::as_str), Some("Harbor 5"));
            doc.swatches.push(spot("Harbor 3", cyan));
        }
    }

    /// Two inks of the page in one color stay two, whether or not the document has the numbered one: the
    /// ink that takes a number gets none that the page has for the other.
    #[test]
    fn page_art_keeps_two_inks_of_one_color_apart() {
        use vectorcraft_color::{Color, Paint};

        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let spot = |name: &str, color: Color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
        let art = |name: &str| {
            let inked = Paint::Solid { color: cyan, swatch: Some(name.into()), tint: 1.0 };
            Node::path(NodeId(1), PathData::default(), Appearance::basic(inked, Paint::None, 1.0))
        };
        let (first, second) = (art("Harbor"), art("Harbor 2"));
        for own in [vec![spot("Harbor", magenta)], vec![spot("Harbor", magenta), spot("Harbor 2", cyan)]] {
            let (mut doc, mut page) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
            doc.swatches = own.into();
            page.swatches = vec![spot("Harbor", cyan), spot("Harbor 2", cyan)].into();
            let mut resources = PageResources::new(&page);
            // One object after the other, so the second ink isn't in the art that names the first.
            for node in [&first, &second] {
                copy_page_resources(&mut doc, &mut resources, &[node]).unwrap();
            }
            assert_eq!(resources.names.inks, HashMap::from([("Harbor".to_string(), "Harbor 3".to_string())]));
            let mut swatches: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
            swatches.sort_unstable();
            assert_eq!(swatches, ["Harbor", "Harbor 2", "Harbor 3"]);
        }
    }

    /// A separated image in page art, alone or in a tile, names its plate after the numbered swatch its
    /// ink gets, which it brings though no paint links to it, also when the ink's name is as long as a
    /// plate's can be. The document's own image with the same plates keeps its ink. Art copied later
    /// takes the same image, tile and swatch, without reading the page's image again.
    #[test]
    fn page_art_with_a_separated_image_names_its_plate_after_the_numbered_ink() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::PatternDef;
        use vectorcraft_doc::separated::{InkPlate, MAX_NAME, Separated};

        for ink in ["Harbor".to_string(), "x".repeat(MAX_NAME)] {
            let spot = |color: Color| Swatch { name: ink.clone(), paint: Paint::solid(color), global: true, spot: true };
            let plate = |name: &str, cmyk: [f32; 4]| InkPlate { name: name.into(), cmyk, data: vec![100] };
            let plates = vec![plate("Black", [0.0, 0.0, 0.0, 1.0]), plate(&ink, [1.0, 0.0, 0.0, 0.0])];
            let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap();
            let key = blob.content_key();
            let image = |id: u64| {
                let xf = Affine::IDENTITY;
                let im = ImageObject { key: key.clone(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
                Node::new(NodeId(id), NodeKind::Image(Box::new(im)))
            };
            let (mut doc, mut page) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
            doc.swatches = vec![spot(Color::cmyk(0.0, 1.0, 0.0, 0.0))].into();
            page.swatches = vec![spot(Color::cmyk(1.0, 0.0, 0.0, 0.0))].into();
            doc.images.insert(key.clone(), blob.clone());
            page.images.insert(key.clone(), blob);
            page.patterns = vec![PatternDef::new("Dots", vec![Arc::new(image(7))])];
            let paint = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
            let tiled = Node::path(NodeId(1), PathData::default(), Appearance::basic(paint, Paint::None, 1.0));
            let mut alone = image(2);
            let mut emptied = page.clone();
            emptied.images.clear();
            copy_page_resources(&mut doc, &mut PageResources::new(&page), &[&tiled]).unwrap();
            let mut resources = PageResources::new(&page);
            copy_page_resources(&mut doc, &mut resources, &[&alone]).unwrap();
            resources.page = &emptied;
            copy_page_resources(&mut doc, &mut resources, &[&tiled, &alone]).unwrap();
            resources.names.relink(&mut alone);

            let swatches: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
            let [own, numbered] = swatches.as_slice() else { panic!("{swatches:?}") };
            assert_eq!(*own, ink);
            assert!(numbered.ends_with(" 2") && numbered.len() <= MAX_NAME, "{numbered}");
            let inks = |key: &str| doc.images[key].ink_plates().into_iter().map(|(name, _)| name).collect::<Vec<_>>();
            assert_eq!(inks(&key), ["Black", *own], "the document's own image");
            assert_eq!((doc.images.len(), doc.patterns.len()), (2, 1));
            for n in [&alone, doc.patterns[0].art[0].as_ref()] {
                let NodeKind::Image(im) = &n.kind else { panic!("{n:?}") };
                assert_eq!(inks(&im.key), ["Black", *numbered]);
            }
        }
    }

    /// Type is compared with its drawn look only where its slot became one text object and nothing
    /// else: not two, not one beside other art, and not one in a group.
    #[test]
    fn a_slot_that_became_more_than_a_text_object_has_no_type_of_its_own() {
        let ids = |ids: &[u64]| -> Vec<NodeId> { ids.iter().copied().map(NodeId).collect() };
        for (text, objects, only) in
            [(&[7][..], &[7][..], Some(7)), (&[7], &[7, 8], None), (&[7, 8], &[7, 8], None), (&[7], &[9], None), (&[], &[], None)]
        {
            assert_eq!(only_text(&Filled { text: ids(text), objects: ids(objects) }), only.map(NodeId), "{text:?} {objects:?}");
        }
    }

    /// An Objects on Path group holds the object that took its slot's place, and is a plain group once
    /// the slot was removed or became several objects.
    #[test]
    fn an_objects_on_path_group_follows_its_slot() {
        use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};
        let group = |held: &[u64]| {
            let mut doc = Document::new(100.0, 100.0);
            let child = |id: u64| Node::group(NodeId(id), vec![]);
            let (slot, tag) = (child(902), child(903));
            let mut g = Node::group(NodeId(900), held.iter().map(|id| Arc::new(child(*id))).collect());
            g.extras_mut().objects_on_path = Some(Box::new(ObjectsOnPath::new(NodeId(901), &[&slot, &tag], CENTER, 0.0)));
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(g));
            doc
        };
        let members = |held: &[u64], took: Option<&[u64]>| {
            let mut doc = group(held);
            let objects = |ids: &[u64]| Filled { text: vec![], objects: ids.iter().copied().map(NodeId).collect() };
            let filled = took.map(|ids| (NodeId(902), objects(ids))).into_iter().collect();
            on_path_follows_slots(&mut doc, &filled);
            let on_path = doc.node(NodeId(900)).unwrap().extras().objects_on_path.as_deref().cloned();
            on_path.map(|o| o.members.iter().map(|m| m.id.0).collect::<Vec<_>>())
        };
        assert_eq!(members(&[901, 902, 903], None), Some(vec![902, 903]));
        assert_eq!(members(&[901, 904, 903], Some(&[904])), Some(vec![904, 903]));
        assert_eq!(members(&[901, 904, 905, 903], Some(&[904, 905])), None);
        assert_eq!(members(&[901, 903], None), None, "the slot was removed");
    }

    /// The text slots of blends' key objects go where they take the slots past the limit on text or on
    /// pieces of the page's type, and the other slots stay; those are refused only for their own text.
    #[test]
    fn key_slots_past_a_limit_leave_the_other_slots() {
        let slot = |id: u64, key: bool| SlotInfo {
            id: NodeId(id),
            story: u32::try_from(id).ok(),
            frame: 0,
            shown: !key,
            art_path: None,
            look: None,
            group: None,
            key,
        };
        let held = |key_text: usize, own_text: usize, pieces: usize| {
            let (mut doc, mut notes) = (Document::new(100.0, 100.0), vec![]);
            let mut infos = vec![slot(1, true), slot(2, false)];
            let mut read = StoryReads::of_sizes(&[(1, key_text), (2, own_text)]);
            slots_within_limits(ai::TypedBlends::default(), &mut doc, &mut infos, &mut read, (10, pieces), &mut notes)?;
            Ok::<_, String>(infos.iter().map(|i| i.id.0).collect::<Vec<_>>())
        };
        assert_eq!(held(MAX_TEXT - 30, 20, 1), Ok(vec![1, 2]), "within the limits");
        assert_eq!(held(MAX_TEXT - 29, 20, 1), Ok(vec![2]), "too much text");
        assert_eq!(held(5, 5, MAX_PAIRS / 2), Ok(vec![1, 2]));
        assert_eq!(held(5, 5, MAX_PAIRS / 2 + 1), Ok(vec![2]), "too many pieces of the page's type");
        assert_eq!(held(5, 5, MAX_PAIRS + 1), Ok(vec![1, 2]), "too many for the other slot alone");
        assert_eq!(held(5, 5, MAX_PLACE_PAIRS / 2 + 1), Ok(vec![2]), "too many to weigh by place");
        assert_eq!(held(5, MAX_TEXT, 1), Err("it has too much text".to_string()), "its own text");
    }

    /// The pages compared stop where their drawings would take more than the pixels allowed.
    #[test]
    fn the_pages_compared_stop_at_the_pixel_bound() {
        let pages: Vec<Rect> = (0..1000).map(|i| Rect::new(f64::from(i) * 700.0, 0.0, f64::from(i) * 700.0 + 612.0, 792.0)).collect();
        let doc = Document::new(612.0, 792.0);
        let boards: Vec<vectorcraft_doc::Artboard> = pages
            .iter()
            .map(|page| {
                let mut board = doc.artboards[0].clone();
                board.rect = *page;
                board
            })
            .collect();
        let more = more_pages(Some(&boards), &pages, 1);
        let each = pixels_compared(pages[0], 1);
        assert_eq!(more.len() + 1, (MAX_PIXELS_COMPARED / each) as usize);
        assert!(more.len() >= 64, "{}", more.len());
        assert_eq!(more_pages(Some(&boards[..3]), &pages[..3], 1).len(), 2);
        // Pages drawn with 4 × 4 samples a pixel take 16 times the pixels.
        assert_eq!(more_pages(Some(&boards), &pages, 4).len() + 1, (MAX_PIXELS_COMPARED / (each * 16)) as usize);
        // Tiny pages stop at the page count.
        let tiny: Vec<Rect> = (0..1000).map(|i| Rect::new(f64::from(i) * 2.0, 0.0, f64::from(i) * 2.0 + 1.0, 1.0)).collect();
        let tiny_boards: Vec<vectorcraft_doc::Artboard> =
            boards.iter().zip(&tiny).map(|(b, r)| vectorcraft_doc::Artboard { rect: *r, ..b.clone() }).collect();
        assert_eq!(more_pages(Some(&tiny_boards), &tiny, 1).len() + 1, MAX_PAGES_COMPARED);
    }

    /// A page after the first doesn't take an artboard that a later page of another size needs,
    /// even one that draws more like it.
    #[test]
    fn a_later_page_leaves_an_artboard_of_each_later_pages_size() {
        let square = |doc: &mut Document, x: f64| {
            let art = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, art).unwrap();
        };
        let board = |doc: &Document, x0: f64, width: f64| vectorcraft_doc::Artboard {
            rect: Rect::new(x0, 0.0, x0 + width, 100.0),
            ..doc.artboards[0].clone()
        };
        // Artboards of 100, 100, 200, 100 and 100 points, a square on the fourth.
        let mut doc = Document::new(100.0, 100.0);
        doc.artboards = [(0.0, 100.0), (150.0, 100.0), (300.0, 200.0), (550.0, 100.0), (700.0, 100.0)].map(|(x, w)| board(&doc, x, w)).to_vec();
        square(&mut doc, 560.0);
        // Pages of 100, 100 and 200 points, the second with the fourth artboard's square.
        let mut page = Document::new(100.0, 100.0);
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0), Rect::new(240.0, 0.0, 440.0, 100.0)];
        page.artboards = pages.iter().map(|r| board(&page, r.x0, r.width())).collect();
        square(&mut page, 130.0);
        let shown = page_boards(&doc, &page, None, 0, &pages).map(|b| b.iter().map(|a| a.rect.x0).collect::<Vec<_>>());
        assert_eq!(shown, Some(vec![0.0, 150.0, 300.0]));
    }

    /// The pages after the first weigh at most [`MAX_BOARDS_WEIGHED`] artboards together: a page
    /// takes the best of its candidates that were weighed, and a page left with none to weigh
    /// takes its first candidate, even when a later candidate draws like it.
    #[test]
    fn the_later_pages_weigh_a_bounded_number_of_artboards() {
        let square = |doc: &mut Document, x: f64| {
            let art = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, art).unwrap();
        };
        let board = |doc: &Document, x0: f64, width: f64| vectorcraft_doc::Artboard {
            rect: Rect::new(x0, 0.0, x0 + width, 100.0),
            ..doc.artboards[0].clone()
        };
        // Artboards 0 to 17 are 100 points wide, 150 apart; artboards 18 and 19 are 200 points
        // wide. The second page's square is on artboard 17 and the third page's on artboard 19.
        let n = MAX_BOARDS_WEIGHED + 2;
        let mut doc = Document::new(100.0, 100.0);
        let mut boards: Vec<vectorcraft_doc::Artboard> = (0..n).map(|i| board(&doc, i as f64 * 150.0, 100.0)).collect();
        let wide = n as f64 * 150.0;
        boards.push(board(&doc, wide, 200.0));
        boards.push(board(&doc, wide + 250.0, 200.0));
        doc.artboards = boards;
        square(&mut doc, (n - 1) as f64 * 150.0 + 10.0);
        square(&mut doc, wide + 260.0);
        let mut page = Document::new(100.0, 100.0);
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0), Rect::new(240.0, 0.0, 440.0, 100.0)];
        page.artboards = pages.iter().map(|r| board(&page, r.x0, r.width())).collect();
        square(&mut page, 130.0);
        square(&mut page, 250.0);
        // The second page weighs artboards 1 to 16, which draw alike, and takes artboard 1. The
        // third page has no weighing left and takes artboard 18.
        let shown = page_boards(&doc, &page, None, 0, &pages).map(|b| b.iter().map(|a| a.rect.x0).collect::<Vec<_>>());
        assert_eq!(shown, Some(vec![0.0, 150.0, wide]));
        assert_eq!(super::super::compare::take_reference_page_draws(), 1);
    }

    /// The first page of a PDF of some artboards shows an artboard that leaves one for each later
    /// page, even when a later artboard draws more like it.
    #[test]
    fn the_first_page_leaves_an_artboard_for_each_later_page() {
        let square = |doc: &mut Document, x: f64| {
            let art = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, art).unwrap();
        };
        let board = |doc: &Document, x0: f64| vectorcraft_doc::Artboard { rect: Rect::new(x0, 0.0, x0 + 100.0, 100.0), ..doc.artboards[0].clone() };
        // Three artboards of one size, a square on the third.
        let mut doc = Document::new(100.0, 100.0);
        doc.artboards = [0.0, 150.0, 300.0].map(|x| board(&doc, x)).to_vec();
        square(&mut doc, 310.0);
        // Two pages, the square on the first.
        let mut page = Document::new(100.0, 100.0);
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0)];
        page.artboards = pages.iter().map(|r| board(&page, r.x0)).collect();
        square(&mut page, 10.0);
        let fits = |r: &Rect| (r.width() - 100.0).abs() <= 0.5 && (r.height() - 100.0).abs() <= 0.5;
        let first = shown_artboard(&doc, &page, None, Page::Artboard, pages[0], fits);
        assert_eq!(first, 0);
        assert_eq!(super::super::compare::take_reference_page_draws(), 1);
        let shown = page_boards(&doc, &page, None, first, &pages).map(|b| b.iter().map(|a| a.rect.x0).collect::<Vec<_>>());
        assert_eq!(shown, Some(vec![0.0, 150.0]));
    }

    /// The first page and a later one of a PDF of some artboards show the artboards that draw like their own
    /// art, also where a bar of the other page lies over them and another artboard has such a bar.
    #[test]
    fn pages_show_the_artboards_that_match_without_other_pages_overhangs() {
        let document = |origins: &[f64]| {
            let mut doc = Document::new(100.0, 100.0);
            doc.artboards = origins
                .iter()
                .map(|&x| vectorcraft_doc::Artboard { rect: Rect::new(x, 0.0, x + 100.0, 100.0), ..doc.artboards[0].clone() })
                .collect();
            doc
        };
        let black_rect = |doc: &mut Document, rect: Rect| {
            let art = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(rect),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap()
        };

        let mut doc = document(&[0.0, 120.0, 240.0]);
        let mut page = document(&[0.0, 120.0]);
        let pages = [page.artboards[0].rect, page.artboards[1].rect];
        let bar = Rect::new(50.0, 10.0, 170.0, 40.0);
        black_rect(&mut doc, bar);
        black_rect(&mut doc, Rect::new(250.0, 70.0, 260.0, 80.0));
        let first = black_rect(&mut page, bar);
        let second = black_rect(&mut page, Rect::new(130.0, 70.0, 140.0, 80.0));
        let art_pages = ArtPages::new(vec![first, second], page.alloc_id());
        let later = |art_pages| page_boards(&doc, &page, art_pages, 0, &pages).unwrap()[1].rect;
        assert_eq!(later(Some(&art_pages)), doc.artboards[2].rect);
        assert_eq!(later(None), doc.artboards[1].rect);

        let mut doc = document(&[0.0, 120.0, 360.0]);
        let mut page = document(&[0.0, 120.0]);
        black_rect(&mut doc, Rect::new(40.0, 10.0, 100.0, 40.0));
        black_rect(&mut doc, Rect::new(130.0, 70.0, 140.0, 80.0));
        black_rect(&mut doc, Rect::new(280.0, 10.0, 390.0, 40.0));
        let first = black_rect(&mut page, Rect::new(10.0, 70.0, 20.0, 80.0));
        let second = black_rect(&mut page, Rect::new(40.0, 10.0, 150.0, 40.0));
        let art_pages = ArtPages::new(vec![first, second], page.alloc_id());
        let fits = |r: &Rect| (r.width() - pages[0].width()).abs() <= 0.5 && (r.height() - pages[0].height()).abs() <= 0.5;
        let shown = |art_pages| shown_artboard(&doc, &page, art_pages, Page::Artboard, pages[0], fits);
        assert_eq!(shown(Some(&art_pages)), 1);
        assert_eq!(shown(None), 0);
    }

    /// A page in CMYK shows the artboard of an RGB document whose art draws like it blended in inks:
    /// a green screened over a gray of black ink leaves no ink there, and is a light green in screen
    /// colors, in which another artboard, with a smaller white square, draws more like the page. The
    /// first page and a later one each find it.
    #[test]
    fn a_cmyk_page_shows_the_artboard_that_draws_like_it_blended_in_inks() {
        use vectorcraft_color::{BlendMode, Color};
        use vectorcraft_doc::ColorMode;
        let gray = Color::cmyk(0.0, 0.0, 0.0, 0.6);
        let (green, white) = (Color::cmyk(1.0, 0.0, 1.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
        // The gray artboard at `x`, with a square of `color` `inset` points inside it.
        let art = |doc: &mut Document, x: f64, inset: f64, color: Color, blend: BlendMode| {
            let layer = doc.layers[0].id;
            for (inset, color, blend) in [(0.0, gray, BlendMode::Normal), (inset, color, blend)] {
                let square = Rect::new(x, 0.0, x + 100.0, 100.0).inset(-inset);
                let paint = vectorcraft_color::Paint::solid(color);
                let look = vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0);
                let mut node = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(square), look);
                node.blend = blend;
                doc.insert(Some(layer), usize::MAX, node).unwrap();
            }
        };
        let board = |doc: &Document, x0: f64| vectorcraft_doc::Artboard { rect: Rect::new(x0, 0.0, x0 + 100.0, 100.0), ..doc.artboards[0].clone() };
        let mut doc = Document::new(100.0, 100.0);
        doc.artboards = [0.0, 150.0, 300.0].map(|x| board(&doc, x)).to_vec();
        art(&mut doc, 150.0, 30.0, white, BlendMode::Normal);
        art(&mut doc, 300.0, 20.0, green, BlendMode::Screen);
        // One page, the middle of its gray without ink.
        let mut page = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        art(&mut page, 0.0, 20.0, white, BlendMode::Normal);
        let rect = page.artboards[0].rect;
        assert_eq!(shown_artboard(&doc, &page, None, Page::Artboard, rect, |r| (r.width() - 100.0).abs() <= 0.5), 2);
        // The same page after an empty one.
        let mut pages = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        pages.artboards = [0.0, 120.0].map(|x| board(&pages, x)).to_vec();
        art(&mut pages, 120.0, 20.0, white, BlendMode::Normal);
        let rects: Vec<Rect> = pages.artboards.iter().map(|a| a.rect).collect();
        let shown = page_boards(&doc, &pages, None, 0, &rects).map(|b| b.iter().map(|a| a.rect.x0).collect::<Vec<_>>());
        assert_eq!(shown, Some(vec![0.0, 300.0]));
    }

    /// A linked image showing a placeholder (`XF`) waits on the page, whose PDF part draws its
    /// pixels: the layers aren't used without it.
    #[test]
    fn a_linked_image_placeholder_waits_on_the_page() {
        let raster = "%AI5_File:\n%AI5_BeginRaster\n(photo.tif) 0 XG\n[ 1 0 0 1 0 4 ] 0 0 4 4 4 4 8 3 0 0 0 0 XF\n%AI5_EndRaster\n";
        let data = format!(
            "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n{raster}LB\n%AI5_EndLayer--\n%%Trailer\n"
        );
        let structure = ai::read(data.as_bytes(), false).unwrap();
        assert_eq!(structure.placeholders.len(), 1);
        assert!(!nothing_waits_on_page(&structure));
    }

    /// The pages a box touches with a margin round it include those it only comes near.
    #[test]
    fn the_pages_within_reach_of_a_box_count_as_touched() {
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(110.0, 0.0, 210.0, 100.0)];
        let near_the_second = Rect::new(60.0, 40.0, 106.0, 60.0);
        assert_eq!(pages_touched(near_the_second, &pages, 0.0), vec![0]);
        assert_eq!(pages_touched(near_the_second, &pages, OUTLINE_REACH + 1.0), vec![0, 1]);
    }

    /// Layers read in the units of a page scaled up to points take their wrap offsets with their art,
    /// within ±1000 points.
    #[test]
    fn scaling_the_document_scales_its_wrap_offsets() {
        let mut doc = Document::new(100.0, 100.0);
        let mut ids = vec![];
        for (x, offset) in [(0.0, 6.0), (20.0, 200.0), (40.0, -150.0)] {
            let id = doc.alloc_id();
            let mut n = Node::path(id, craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Default::default());
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset, invert: true });
            doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
            ids.push(id);
        }
        scale_document(&mut doc, 10.0, false, false);
        let offsets: Vec<_> = ids.iter().map(|id| doc.node(*id).and_then(|n| n.extras().wrap)).collect();
        let wrap = |offset| Some(vectorcraft_doc::TextWrap { offset, invert: true });
        assert_eq!(offsets, [wrap(60.0), wrap(1000.0), wrap(-1000.0)]);
    }

    /// The boxes left out of the comparison for symbol instances read with their art style are those
    /// of the art their symbols draw where they place it; an id the document lost has none, and
    /// neither has an instance in a hidden group or layer, or in one at 0% opacity. In a knockout group,
    /// art at 0% opacity still hides what is below it, and keeps its box, but not in a group in it whose
    /// own knockout is off. The looks of other objects and linked images' placeholders are left out as
    /// instances are. A box is cut to the clipping paths round its instance.
    #[test]
    fn an_instances_box_is_its_symbols_art_placed() {
        let mut doc = Document::new(100.0, 100.0);
        let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-1.0, -2.0, 1.0, 2.0)), Default::default());
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
        let xf = Affine::translate((40.0, 30.0)) * Affine::scale(3.0);
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf })).unwrap();
        let boxes = super::instance_boxes(&doc, &[NodeId(id.0 + 100), id], false);
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        let b = boxes[0];
        for (side, want) in [(b.x0, 37.0), (b.y0, 24.0), (b.x1, 43.0), (b.y1, 36.0)] {
            assert!((side - want).abs() < 1e-6, "{b:?}");
        }

        let (layer, inner, group) = (doc.layers[0].id, doc.alloc_id(), doc.alloc_id());
        let instance = Node::new(inner, NodeKind::SymbolInstance { symbol: "Box".into(), xf });
        doc.insert(Some(layer), 0, Node::group(group, vec![Arc::new(instance)])).unwrap();
        // How many boxes the instances have, and how many areas as many looks and placeholders leave out
        // on the art's page and on an artboard, whose page has the images' pixels.
        let left_out = |doc: &Document| {
            let areas = || vec![(id, b), (inner, b)];
            let on = |page| super::left_out_of_comparisons(page, doc, areas(), areas()).len();
            (super::instance_boxes(doc, &[id, inner], false).len(), on(Page::Art), on(Page::Artboard))
        };
        assert_eq!(left_out(&doc), (2, 4, 2));
        doc.node_mut(group).unwrap().visible = false;
        assert_eq!(left_out(&doc), (1, 2, 1));
        // GUARDS: a group at 0% opacity left the boxes of what is in it out of the comparison.
        (doc.node_mut(group).unwrap().visible, doc.node_mut(group).unwrap().opacity) = (true, 0.0);
        assert_eq!(left_out(&doc), (1, 2, 1));
        doc.node_mut(layer).unwrap().knockout = vectorcraft_doc::Knockout::On;
        assert_eq!(left_out(&doc), (2, 4, 2));
        doc.node_mut(layer).unwrap().opacity = 0.0;
        assert_eq!(left_out(&doc), (0, 0, 0));
        (doc.node_mut(layer).unwrap().opacity, doc.node_mut(layer).unwrap().visible) = (1.0, false);
        assert_eq!(left_out(&doc), (0, 0, 0));

        // GUARDS: an instance at 0% opacity in a group with its knockout off left its box out.
        doc.node_mut(layer).unwrap().visible = true;
        doc.node_mut(group).unwrap().opacity = 1.0;
        doc.node_mut(inner).unwrap().opacity = 0.0;
        assert_eq!(left_out(&doc), (2, 4, 2));
        doc.node_mut(group).unwrap().knockout = vectorcraft_doc::Knockout::Off;
        assert_eq!(left_out(&doc), (1, 2, 1));

        // GUARDS: an instance left all of its box out, past the clipping path round it.
        doc.node_mut(inner).unwrap().opacity = 1.0;
        for (clip, cut) in [(Rect::new(0.0, 0.0, 40.0, 100.0), Some(40.0)), (Rect::new(60.0, 0.0, 90.0, 100.0), None)] {
            let mut doc = doc.clone();
            let path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(clip), Default::default());
            doc.insert(Some(group), 0, path).unwrap();
            if let NodeKind::Group { clip, .. } = &mut doc.node_mut(group).unwrap().kind {
                *clip = true;
            }
            let right: Vec<f64> = super::instance_boxes(&doc, &[inner], false).iter().map(|b| b.x1).collect();
            assert_eq!(right, Vec::from_iter(cut));
        }
    }

    /// Art drawn at another scale takes the Specified Distance of its blends with it, in groups and
    /// the opacity masks that move with their objects, so each makes as many steps; a mask that stays
    /// where it is keeps its blend's, and the scale back gives every distance back.
    #[test]
    fn scaling_art_scales_the_distances_of_its_blends() {
        use vectorcraft_doc::OpacityMask;
        use vectorcraft_doc::live::BlendSpec;
        let blend = |id: u64| {
            let key = |id: u64, x: f64| {
                let square = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
                Arc::new(Node::path(NodeId(id), square, Default::default()))
            };
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Distance(3.0), ..BlendSpec::default() });
            Node::new(NodeId(id), NodeKind::Blend { children: vec![key(id + 1, 0.0), key(id + 2, 30.0)], spec })
        };
        let masked = |id: u64, linked: bool| {
            let mut n = Node::group(NodeId(id), vec![]);
            n.extras_mut().mask = Some(Box::new(OpacityMask { linked, ..OpacityMask::new(blend(id + 1), true) }));
            Arc::new(n)
        };
        let mut art = Node::group(NodeId(1), vec![Arc::new(blend(10)), masked(20, true), masked(30, false)]);
        let read = |art: &Node| {
            let mut out = vec![];
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
                if let NodeKind::Blend { children, spec } = &n.kind {
                    out.push((spec.spacing, vectorcraft_doc::blend::blend_steps(children, spec)));
                }
            });
            out
        };
        let at = |d: f64| (BlendSpacing::Distance(d), vec![9]);
        assert_eq!(read(&art), [at(3.0), at(3.0), at(3.0)]);
        scale_art(&mut art, 0.1, false);
        assert_eq!(read(&art), [at(0.3), at(0.3), at(3.0)]);
        scale_art(&mut art, 10.0, false);
        assert_eq!(read(&art), [at(3.0), at(3.0), at(3.0)]);
    }

    /// The gap sizes of Live Paint groups scale with the art, in the masks that move with it too.
    #[test]
    fn scaling_art_scales_the_gap_sizes_of_its_live_paint_groups() {
        use vectorcraft_doc::{GapOptions, GapSize, OpacityMask};
        let group = |id: u64, size: GapSize| {
            let mut n = Node::group(NodeId(id), vec![]);
            n.extras_mut().live_paint_gaps = Some(Box::new(GapOptions { detect: true, size, ..GapOptions::default() }));
            n
        };
        let masked = |id: u64, linked: bool| {
            let mut n = Node::group(NodeId(id), vec![]);
            n.extras_mut().mask = Some(Box::new(OpacityMask { linked, ..OpacityMask::new(group(id + 1, GapSize::Small), true) }));
            Arc::new(n)
        };
        let widest = Arc::new(group(11, GapSize::Custom(60.0)));
        let mut art = Node::group(NodeId(1), vec![Arc::new(group(10, GapSize::Small)), widest, masked(20, true), masked(30, false)]);
        scale_art(&mut art, 2.0, false);
        let mut sizes = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| sizes.extend(n.extras().live_paint_gaps.as_ref().map(|g| g.size)));
        assert_eq!(sizes, [GapSize::Medium, GapSize::Custom(GapSize::MAX), GapSize::Medium, GapSize::Small]);
    }

    /// The wrap offsets in the opacity masks that are scaled with the document are scaled with them: all
    /// of them, on the layers and in symbols, or those linked to an object on a layer in data that has the
    /// others at their own size.
    #[test]
    fn scaling_a_read_document_scales_the_wrap_offsets_in_its_masks() {
        for own_size in [false, true] {
            for linked in [true, false] {
                let on_layers = if own_size && !linked { 6.0 } else { 60.0 };
                let in_symbols = if own_size { 6.0 } else { 60.0 };
                let mut doc = Document::new(100.0, 100.0);
                let holder = |doc: &mut Document| {
                    let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
                    let mut art = Node::path(doc.alloc_id(), shape.clone(), Default::default());
                    art.extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 6.0, invert: true });
                    let mut n = Node::path(doc.alloc_id(), shape, Default::default());
                    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
                    mask.linked = linked;
                    n.extras_mut().mask = Some(Box::new(mask));
                    n
                };
                let on_layer = holder(&mut doc);
                let id = doc.insert(Some(doc.layers[0].id), 0, on_layer).unwrap();
                let art = holder(&mut doc);
                doc.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
                let mut notes = vec![];
                scale_read_document(&mut doc, 10.0, false, own_size, &HashSet::new(), &mut notes);
                assert!(notes.is_empty(), "{notes:?}");
                let offset = |n: &Node| n.extras().mask.as_ref().and_then(|m| m.art.extras().wrap).map(|w| w.offset);
                assert_eq!(doc.node(id).and_then(offset), Some(on_layers), "layer, own size {own_size}, linked {linked}");
                assert_eq!(offset(&doc.symbols[0].art), Some(in_symbols), "symbol, own size {own_size}, linked {linked}");
            }
        }
    }

    /// Mask art that two objects share stays shared where no wrap offset in it is scaled: in a mask at its
    /// own size, in one without wrap options, and beside the object whose offset is.
    #[test]
    fn mask_art_whose_wrap_offsets_stay_stays_shared() {
        let mut ids = (1..).map(NodeId);
        let mut path = |offset: Option<f64>| {
            let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(ids.next().unwrap(), shape, Default::default());
            n.extras_mut().wrap = offset.map(|offset| vectorcraft_doc::TextWrap { offset, invert: false });
            n
        };
        for (linked, offset, scaled) in [(false, Some(6.0), false), (true, None, false), (true, Some(6.0), true)] {
            let art = Arc::new(Node::group(NodeId(900), vec![Arc::new(path(None)), Arc::new(path(offset))]));
            let mut holder = path(None);
            let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(901), vec![]), true);
            (mask.art, mask.linked) = (art.clone(), linked);
            holder.extras_mut().mask = Some(Box::new(mask));
            let holder = Arc::new(holder);
            let mut n = Node::group(NodeId(902), vec![holder.clone()]);
            scale_mask_wrap_offsets(&mut n, 10.0, true, true);
            let held = &n.children().unwrap()[0];
            let now = &held.extras().mask.as_ref().unwrap().art;
            assert_eq!((Arc::ptr_eq(held, &holder), Arc::ptr_eq(now, &art)), (!scaled, !scaled), "linked {linked}, {offset:?}");
            let (was, now) = (art.children().unwrap(), now.children().unwrap());
            assert!(Arc::ptr_eq(&was[0], &now[0]), "the object without wrap options");
            assert_eq!(now[1].extras().wrap.map(|w| w.offset), if scaled { Some(60.0) } else { offset });
        }
    }

    /// The Precision of a Pathfinder effect is in the document's points in VectorCraft's own data, set
    /// or missing, and in the data's units in other files, as an effect's other lengths are in both.
    #[test]
    fn only_other_apps_data_scales_a_pathfinder_precision() {
        let scaled = |own: bool, id: &str, params: serde_json::Value, key: &str| {
            let mut e = vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            data_effect_scaling(own)(&mut e, 10.0);
            e.params.get(key).and_then(serde_json::Value::as_f64)
        };
        for (own, set, missing) in [(true, Some(0.5), None), (false, Some(5.0), Some(0.1))] {
            assert_eq!(scaled(own, "pathfinder.add", serde_json::json!({"precision": 0.5}), "precision"), set, "own: {own}");
            assert_eq!(scaled(own, "pathfinder.add", serde_json::json!({}), "precision"), missing, "own: {own}");
            assert_eq!(scaled(own, "stylize.feather", serde_json::json!({"radius": 2.0}), "radius"), Some(20.0), "own: {own}");
        }
    }

    /// The box left out of the comparison for a group that shows a symbol instance holds what the group
    /// shows, not its hidden members, whether they are in the group or in a group in it.
    #[test]
    fn a_groups_box_leaves_out_its_hidden_members() {
        let mut doc = Document::new(100.0, 100.0);
        let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-1.0, -2.0, 1.0, 2.0)), Default::default());
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
        let xf = Affine::translate((40.0, 30.0));
        let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf });
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        let [mut beside, mut nested] = [(); 2].map(|()| Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(far), Default::default()));
        (beside.visible, nested.visible) = (false, false);
        let inner = Node::group(doc.alloc_id(), vec![Arc::new(placed.clone()), Arc::new(nested)]);
        let group = Node::group(doc.alloc_id(), vec![Arc::new(inner), Arc::new(beside)]);
        let id = group.id;
        let alone = placed.visual_bounds_with(&doc.symbol_boxes()).unwrap();
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        assert_eq!(super::instance_boxes(&doc, &[id], false), [alone]);
    }

    /// A member at 0% opacity adds nothing to the box left out for a group without a fill or stroke that
    /// draws. With one, of the group or of a group round the member's own, the box holds the member too:
    /// the paint is drawn along it.
    #[test]
    fn a_groups_box_holds_a_member_at_no_opacity_only_where_the_group_paints() {
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        for (case, holds) in [("no paint", false), ("fill of no paint", false), ("fill", true), ("fill round the group", true)] {
            let mut doc = Document::new(100.0, 100.0);
            let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-1.0, -2.0, 1.0, 2.0)), Default::default());
            doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
            let xf = Affine::translate((40.0, 30.0));
            let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf });
            let mut faded = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(far), Default::default());
            faded.opacity = 0.0;
            let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(faded)]);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed.clone())]);
            let fill = |paint| vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))];
            match case {
                "fill of no paint" => inner.appearance.items = fill(vectorcraft_doc::color::Paint::None),
                "fill" => inner.appearance.items = fill(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK)),
                "fill round the group" => group.appearance.items = fill(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK)),
                _ => {}
            }
            if let NodeKind::Group { children, .. } = &mut group.kind {
                children.push(Arc::new(inner));
            }
            let id = group.id;
            let alone = placed.visual_bounds_with(&doc.symbol_boxes()).unwrap();
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let want = if holds { alone.union(far) } else { alone };
            assert_eq!(super::instance_boxes(&doc, &[id], false), [want], "{case}");
        }
    }

    /// A template layer in a group, in its groups and layers too, adds nothing to the box left out for
    /// the group, also where a fill of the group is drawn along its members. A layer that only has its
    /// Print option off does: the page draws it in a group. So does a template layer in a clipping object,
    /// which adds to the region that object clips to.
    #[test]
    fn a_groups_box_leaves_out_its_template_layers() {
        // GUARDS: the box hid a difference of other art under the template layer from the page check.
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        for round in ["the group", "a group in it", "a layer in it", "a clipping object in it"] {
            for painted in [false, true] {
                for is_template in [true, false] {
                    let mut doc = Document::new(100.0, 100.0);
                    let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-1.0, -2.0, 1.0, 2.0)), Default::default());
                    doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
                    let xf = Affine::translate((40.0, 30.0));
                    let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf });
                    let alone = placed.visual_bounds_with(&doc.symbol_boxes()).unwrap();
                    let traced = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(far), Default::default());
                    let mut layer = Node::layer(doc.alloc_id(), "Tracing", vectorcraft_doc::LayerColor::Preset(0));
                    let NodeKind::Layer { template, printable, children, .. } = &mut layer.kind else { panic!("the fixture must be a layer") };
                    (*template, *printable, *children) = (is_template, false, vec![Arc::new(traced)]);
                    let held = match round {
                        "a group in it" => Node::group(doc.alloc_id(), vec![Arc::new(layer)]),
                        "a layer in it" => {
                            let mut outer = Node::layer(doc.alloc_id(), "Outer", vectorcraft_doc::LayerColor::Preset(0));
                            outer.children_mut().unwrap().push(Arc::new(layer));
                            outer
                        }
                        "a clipping object in it" => {
                            let clip = Node::group(doc.alloc_id(), vec![Arc::new(layer)]);
                            let clipped = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(far), Default::default());
                            Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true })
                        }
                        _ => layer,
                    };
                    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(held)]);
                    if painted {
                        let fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK));
                        group.appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
                    }
                    let id = group.id;
                    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
                    let left_out = is_template && round != "a clipping object in it";
                    let want = if left_out { alone } else { alone.union(far) };
                    let boxes = super::instance_boxes(&doc, &[id], false);
                    assert_eq!(boxes, [want], "in {round}, painted: {painted}, template: {is_template}");
                }
            }
        }
    }

    /// The box left out of the comparison for a symbol instance is cut to the clipping objects round it,
    /// and there is none for one in a hidden group or layer, or clipped by a path without anchors. A
    /// clipping path with live effects, on it or
    /// on its fill, and type on a path or point type that isn't laid out, whose glyphs its box may not
    /// hold, leave the box whole.
    #[test]
    fn an_instances_box_is_what_shows_of_it() {
        let whole = Rect::new(20.0, 20.0, 60.0, 60.0);
        for (case, want) in [
            ("clipped", Some(Rect::new(30.0, 25.0, 50.0, 60.0))),
            ("clipped away", None),
            ("clip of an empty path", None),
            ("clip with an effect", Some(whole)),
            ("clip with a fill's effect", Some(whole)),
            ("clip of a group", Some(Rect::new(30.0, 20.0, 50.0, 60.0))),
            ("clip of type on a path", Some(whole)),
            ("clip of point type", Some(whole)),
            ("hidden group", None),
            ("hidden layer", None),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let square = |doc: &mut Document, r| Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(r), Default::default()));
            let art = square(&mut doc, whole);
            doc.symbols.push(Symbol { name: "Box".into(), art, dynamic: false });
            let id = doc.alloc_id();
            let mut inner = Arc::new(Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY }));
            // The first clip cuts the sides, the second one the top.
            let clips = match case {
                "clipped" => vec![Rect::new(30.0, 0.0, 50.0, 100.0), Rect::new(0.0, 25.0, 100.0, 100.0)],
                "clipped away" => vec![Rect::new(70.0, 0.0, 90.0, 100.0)],
                "hidden group" | "hidden layer" => vec![],
                _ => vec![Rect::new(30.0, 0.0, 50.0, 100.0)],
            };
            for r in clips {
                let mut clip = square(&mut doc, r);
                let effect = || {
                    let params = serde_json::json!({ "offset": 20.0 });
                    vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true }
                };
                match case {
                    "clip with an effect" => Arc::make_mut(&mut clip).appearance.effects.push(effect()),
                    "clip with a fill's effect" => {
                        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::None);
                        fill.effects.push(effect());
                        Arc::make_mut(&mut clip).appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
                    }
                    "clip of an empty path" => clip = Arc::new(Node::path(clip.id, Default::default(), Default::default())),
                    "clip of a group" => clip = Arc::new(Node::group(doc.alloc_id(), vec![clip])),
                    "clip of type on a path" | "clip of point type" => {
                        let NodeKind::Path { path, .. } = &clip.kind else { panic!("a square is a path") };
                        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(30.0, 50.0), "Clip", Default::default());
                        if case == "clip of type on a path" {
                            t.kind = vectorcraft_doc::TextKind::OnPath { path: path.clone(), start: 0.0, end: None };
                        }
                        clip = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))));
                    }
                    _ => {}
                }
                inner = Arc::new(Node::new(doc.alloc_id(), NodeKind::Group { children: vec![clip, inner], clip: true }));
            }
            let mut group = Node::group(doc.alloc_id(), vec![inner]);
            group.visible = case != "hidden group";
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, group).unwrap();
            doc.node_mut(layer).unwrap().visible = case != "hidden layer";
            assert_eq!(super::instance_boxes(&doc, &[id], false), want.into_iter().collect::<Vec<_>>(), "{case}");
        }
    }

    /// Ids that left the document, as those of instances in a group replaced by the page's art do,
    /// are looked up in one walk of it rather than in one each.
    #[test]
    fn instances_that_left_the_document_take_one_walk() {
        let mut doc = Document::new(100.0, 100.0);
        let lost: Vec<NodeId> = (0..100).map(|_| doc.alloc_id()).collect();
        // The lookup cache is built before the count starts.
        assert!(doc.node(doc.layers[0].id).is_some());
        let walks = vectorcraft_doc::tree_walks();
        assert!(super::instance_boxes(&doc, &lost, false).is_empty());
        assert_eq!(vectorcraft_doc::tree_walks() - walks, 1);
    }

    /// The box of an instance on a template layer, or on a layer whose Print option is off, isn't left
    /// out of the comparison with a page that doesn't draw that layer, also from a group on a sublayer of
    /// it. A page with the layers that don't print draws the second.
    #[test]
    fn an_instance_on_a_layer_the_page_does_not_draw_has_no_box() {
        // GUARDS: the box hid a difference of other art there from the page check.
        let mut doc = Document::new(100.0, 100.0);
        let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
        let (id, inner) = (doc.alloc_id(), doc.alloc_id());
        let instance = |id| Arc::new(Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY }));
        let mut sublayer = Node::layer(doc.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
        sublayer.children_mut().unwrap().push(Arc::new(Node::group(doc.alloc_id(), vec![instance(inner)])));
        let mut layer = Node::layer(doc.alloc_id(), "Layer", vectorcraft_doc::LayerColor::Preset(0));
        layer.children_mut().unwrap().extend([instance(id), Arc::new(sublayer)]);
        for (is_template, prints, drawn) in [(false, true, [2, 2]), (false, false, [0, 2]), (true, true, [0, 0])] {
            let mut layer = layer.clone();
            if let NodeKind::Layer { template, printable, .. } = &mut layer.kind {
                (*template, *printable) = (is_template, prints);
            }
            doc.layers = vec![Arc::new(layer)];
            let boxes = [false, true].map(|non_printing| super::instance_boxes(&doc, &[id, inner], non_printing).len());
            assert_eq!(boxes, drawn, "template: {is_template}, prints: {prints}");
            // The boxes of looks there go the same way.
            let looks = || [id, inner].map(|id| (id, Rect::new(0.0, 0.0, 10.0, 10.0))).to_vec();
            let left_out = [Page::Artboard, Page::ExportedArt].map(|page| super::left_out_of_comparisons(page, &doc, looks(), vec![]).len());
            assert_eq!(left_out, drawn, "looks, template: {is_template}, prints: {prints}");
        }
    }

    /// An instance of a symbol whose art is a template layer draws nothing, so its box isn't left out.
    #[test]
    fn an_instance_of_a_template_layer_has_no_box() {
        // GUARDS: the square that stands for a symbol without a box hid a difference near the instance.
        for (is_template, boxes) in [(false, 1), (true, 0)] {
            let mut doc = Document::new(100.0, 100.0);
            let mut art = Node::layer(doc.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(0));
            let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            art.children_mut().unwrap().push(Arc::new(boxed));
            if let NodeKind::Layer { template, .. } = &mut art.kind {
                *template = is_template;
            }
            doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
            let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
            let id = placed.id;
            doc.insert(Some(doc.layers[0].id), 0, placed).unwrap();
            assert_eq!(super::instance_boxes(&doc, &[id], false).len(), boxes, "template: {is_template}");
        }
    }

    /// A clipping group round a symbol instance has the box of what its clipping path shows of the
    /// instance. Where the symbol's art has an effect, it has the clipping path's box.
    #[test]
    fn a_clipped_instance_has_the_box_of_what_shows() {
        // GUARDS: a clipping path over most of a page hid a difference of other art from the page check.
        let (all, small) = (Rect::new(0.0, 0.0, 90.0, 90.0), Rect::new(80.0, 20.0, 100.0, 40.0));
        for (effect, want) in [(false, small.intersect(all)), (true, all)] {
            let mut doc = Document::new(100.0, 100.0);
            let mut boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(small), Default::default());
            if effect {
                let params = serde_json::json!({"moveX": -50.0});
                boxed.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
            }
            doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
            let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(all), Default::default());
            let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip), Arc::new(placed)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            let id = group.id;
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            assert_eq!(super::instance_boxes(&doc, &[id], false), [want], "effect: {effect}");
        }
    }

    /// The art of a symbol at 0% opacity adds nothing to the box of its instance, and an instance of a
    /// symbol with only such art has none. Where an effect moves what the instance draws, it has the box
    /// of all the art.
    #[test]
    fn an_instances_box_leaves_out_art_at_no_opacity() {
        // GUARDS: a distant path at 0% opacity in the symbol hid a difference of the art between.
        let (near, far) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(80.0, 80.0, 90.0, 90.0));
        let both = near.union(far);
        let cases = [([1.0, 1.0], false, Some(both)), ([1.0, 0.0], false, Some(near)), ([1.0, 0.0], true, Some(both)), ([0.0, 0.0], false, None)];
        for (opacity, moved, want) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let members = [near, far].into_iter().zip(opacity).map(|(square, opacity)| {
                let mut n = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(square), Default::default());
                n.opacity = opacity;
                // In a group of its own.
                Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(n)]))
            });
            let members = members.collect();
            let art = Node::group(doc.alloc_id(), members);
            doc.symbols.push(Symbol { name: "Pair".into(), art: Arc::new(art), dynamic: false });
            let mut placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
            if moved {
                let params = serde_json::json!({"bend": 40.0});
                placed.appearance.effects = vec![vectorcraft_doc::Effect { id: "warp.arc".into(), params, visible: true }];
            }
            let id = placed.id;
            doc.insert(Some(doc.layers[0].id), 0, placed).unwrap();
            let want: Vec<Rect> = want.into_iter().collect();
            assert_eq!(super::instance_boxes(&doc, &[id], false), want, "opacity: {opacity:?}, moved: {moved}");
        }
    }

    /// The box of a group holds nothing of a sublayer in it, or in a layer in it, that the page doesn't
    /// draw: a template layer. The page can hold one that only has its Print option off.
    #[test]
    fn a_groups_box_leaves_out_a_template_sublayer() {
        // GUARDS: a distant template sublayer hid a difference of the art between from the page check.
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        let layers = [(false, true, true), (false, false, true), (true, true, false)];
        for ((is_template, prints, holds), deeper) in layers.into_iter().flat_map(|l| [(l, false), (l, true)]) {
            let mut doc = Document::new(100.0, 100.0);
            let near = Rect::new(0.0, 0.0, 10.0, 10.0);
            let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(near), Default::default());
            doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
            let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
            let mut sublayer = Node::layer(doc.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
            let beside = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(far), Default::default());
            sublayer.children_mut().unwrap().push(Arc::new(beside));
            if let NodeKind::Layer { template, printable, .. } = &mut sublayer.kind {
                (*template, *printable) = (is_template, prints);
            }
            if deeper {
                let mut round = Node::layer(doc.alloc_id(), "Round", vectorcraft_doc::LayerColor::Preset(0));
                round.children_mut().unwrap().push(Arc::new(sublayer));
                sublayer = round;
            }
            let group = Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(sublayer)]);
            let id = group.id;
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));
            let want = if holds { near.union(far) } else { near };
            assert_eq!(super::instance_boxes(&doc, &[id], false), [want], "template: {is_template}, prints: {prints}, deeper: {deeper}");
        }
    }

    /// The box of an instance that is hidden or at 0% opacity, itself or by a group or layer round it,
    /// isn't left out of the comparison with the page.
    #[test]
    fn an_instance_that_does_not_show_has_no_box() {
        // GUARDS: the box hid a difference of other art there from the page check.
        for (case, drawn) in [("shown", 1), ("instance", 0), ("group", 0), ("layer", 0)] {
            for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
                let mut doc = Document::new(100.0, 100.0);
                let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
                doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
                let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
                let instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
                let group = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
                let group = doc.insert(Some(layer), 0, group).unwrap();
                let faded = match case {
                    "instance" => Some(id),
                    "group" => Some(group),
                    "layer" => Some(layer),
                    _ => None,
                };
                if let Some(n) = faded.and_then(|id| doc.node_mut(id)) {
                    (n.visible, n.opacity) = (visible, opacity);
                }
                assert_eq!(super::instance_boxes(&doc, &[id], false).len(), drawn, "{case}, visible: {visible}, opacity: {opacity}");
            }
        }
    }

    /// Symbols drawn ten times as large keep every instance where and as large as it was (on a layer,
    /// in an opacity mask's art, linked or not, and in a pattern's tile), and an instance in a
    /// symbol's art keeps its own scale and turn, moved with the art.
    #[test]
    fn scaling_the_symbols_keeps_their_instances_in_place() {
        let mut doc = Document::new(100.0, 100.0);
        let boxed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-1.0, -0.5, 1.0, 0.5)), Default::default());
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(boxed), dynamic: false });
        let turn = Affine::translate((3.0, 4.0)) * Affine::rotate(0.5) * Affine::scale(2.0);
        let nested = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: turn });
        let mut pair = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
        // An opacity mask that doesn't move with its object, holding an instance too.
        let masking = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: turn });
        let mut unlinked = vectorcraft_doc::OpacityMask::new(masking, true);
        unlinked.linked = false;
        pair.extras_mut().mask = Some(Box::new(unlinked));
        doc.symbols.push(Symbol { name: "Pair".into(), art: Arc::new(pair), dynamic: false });
        let place = Affine::translate((40.0, 30.0)) * Affine::scale(3.0);
        let mut on_layer = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: place });
        let in_mask = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: place });
        on_layer.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(in_mask, true)));
        doc.insert(Some(doc.layers[0].id), 0, on_layer).unwrap();
        let tiled = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: place });
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Tiles", vec![Arc::new(tiled)]));
        // Each instance's box on the page, by the art of Box it places (through Pair's instance).
        let placed = |d: &Document| {
            let xf = |n: &Node| match &n.kind {
                NodeKind::SymbolInstance { xf, .. } => *xf,
                other => panic!("an instance: {other:?}"),
            };
            let art = d.symbols[0].art.geometric_bounds().unwrap();
            let layer = &d.layers[0].children().unwrap()[0];
            let mask = &layer.extras().mask.as_ref().unwrap().art;
            let tile = &d.patterns[0].art[0];
            let nested = &d.symbols[1].art.children().unwrap()[0];
            let masking = &d.symbols[1].art.extras().mask.as_ref().unwrap().art;
            [xf(layer) * xf(nested), xf(layer) * xf(masking), xf(mask), xf(tile)].map(|m| m.transform_rect_bbox(art))
        };
        let before = placed(&doc);
        scale_symbols(&mut doc, 10.0);
        let after = placed(&doc);
        for (a, b) in after.iter().zip(&before) {
            let far = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
            assert!(far < 1e-9, "{after:?} {before:?}");
        }
        let pair = &doc.symbols[1].art.children().unwrap()[0];
        let NodeKind::SymbolInstance { xf, .. } = &pair.kind else { panic!("an instance") };
        let want = Affine::translate((30.0, 40.0)) * Affine::rotate(0.5) * Affine::scale(2.0);
        let far = xf.as_coeffs().iter().zip(want.as_coeffs()).fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(far < 1e-9, "{xf:?}");
        let art = doc.symbols[0].art.geometric_bounds().unwrap();
        assert_eq!(art, Rect::new(-10.0, -5.0, 10.0, 5.0));
    }

    /// Layers read in the units of a page scaled up to points take the art of their opacity masks
    /// with them, a mask that doesn't move with its object included, except in data VectorCraft
    /// wrote, where that mask's art is at its own size.
    #[test]
    fn scaling_a_read_document_scales_unlinked_opacity_masks() {
        use vectorcraft_doc::{GapOptions, GapSize};

        for own_size in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let mut boxes = vec![];
            for linked in [true, false] {
                let path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(1.0, 2.0, 3.0, 4.0)), Default::default());
                let mut art = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
                art.extras_mut().live_paint_gaps = Some(Box::new(GapOptions { detect: true, size: GapSize::Small, ..GapOptions::default() }));
                let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
                mask.linked = linked;
                let mut n = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Default::default());
                n.extras_mut().mask = Some(Box::new(mask));
                boxes.push((linked, doc.insert(Some(doc.layers[0].id), 0, n).unwrap()));
            }
            let mut notes = vec![];
            scale_read_document(&mut doc, 10.0, false, own_size, &HashSet::new(), &mut notes);
            assert!(notes.is_empty(), "{notes:?}");
            for (linked, id) in boxes {
                let art = &doc.node(id).unwrap().extras().mask.as_ref().unwrap().art;
                let scaled = linked || !own_size;
                let want = if scaled { Rect::new(10.0, 20.0, 30.0, 40.0) } else { Rect::new(1.0, 2.0, 3.0, 4.0) };
                assert_eq!(art.geometric_bounds(), Some(want), "linked {linked}, own size {own_size}");
                assert_eq!(art.gap_options().size, if scaled { GapSize::Custom(30.0) } else { GapSize::Small });
            }
        }
    }

    /// Type made from the data takes the scale of the document into its size, on the layers and in a
    /// mask that is scaled. Type in a mask at its own size, the page's type and type with an inset
    /// that a document doesn't take at that size keep theirs, and so does the type threaded with it.
    #[test]
    fn scaling_a_read_document_gives_its_type_the_size_it_is_drawn_at() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let words = |id: NodeId, inset: f64| {
            let style = vectorcraft_doc::CharStyle { size: 3.0, ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::new(2.0, 4.0), "Type", style);
            if inset > 0.0 {
                text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)) };
                text.area.inset = inset;
            }
            Node::new(id, NodeKind::Text(Box::new(text)))
        };
        let [large, page, inset, threaded] = [(); 4].map(|()| doc.alloc_id());
        for (id, by) in [(large, 0.0), (page, 0.0), (inset, 2_000.0), (threaded, 1.0)] {
            doc.insert(Some(layer), usize::MAX, words(id, by)).unwrap();
        }
        doc.text_threads.push(vec![threaded, inset]);
        let masks = [true, false].map(|linked| {
            let (id, art) = (doc.alloc_id(), doc.alloc_id());
            let mut mask = vectorcraft_doc::OpacityMask::new(words(art, 0.0), true);
            mask.linked = linked;
            let mut n = Node::path(id, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Default::default());
            n.extras_mut().mask = Some(Box::new(mask));
            doc.insert(Some(layer), usize::MAX, n).unwrap();
            (id, art)
        });
        let type_made = HashSet::from([large, inset, threaded, masks[0].1, masks[1].1]);
        let enlarged = scale_read_document(&mut doc, 10.0, false, true, &type_made, &mut vec![]);
        assert_eq!(enlarged, HashSet::from([large, masks[0].1]));

        let size = |n: &Node| {
            let NodeKind::Text(t) = &n.kind else { panic!("expected type: {:?}", n.kind) };
            (t.runs[0].style.size, t.xf.determinant().sqrt())
        };
        let in_mask = |id: NodeId| size(&doc.node(id).unwrap().extras().mask.as_ref().unwrap().art);
        for (what, (points, scale), want) in [
            ("on a layer", size(doc.node(large).unwrap()), (30.0, 1.0)),
            ("of the page", size(doc.node(page).unwrap()), (3.0, 10.0)),
            ("with a wide inset", size(doc.node(inset).unwrap()), (3.0, 10.0)),
            ("threaded with that", size(doc.node(threaded).unwrap()), (3.0, 10.0)),
            ("in a linked mask", in_mask(masks[0].0), (30.0, 1.0)),
            ("in a mask at its own size", in_mask(masks[1].0), (3.0, 1.0)),
        ] {
            assert!((points - want.0).abs() < 1e-9 && (scale - want.1).abs() < 1e-9, "type {what}: {points} at {scale}");
        }
    }

    /// A style that as many objects use at half their size as at their own is defined for those at their
    /// own size, in a document drawn larger than its data too. Type that took the scale of the document
    /// decides over type that keeps the lengths of the data.
    #[test]
    fn styles_follow_the_unscaled_type_of_a_document_drawn_larger() {
        let linked = |name: &str| {
            let style = vectorcraft_doc::CharStyle { style_name: Some(name.into()), ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, "Type", style);
            text.para.style_name = Some(name.into());
            text
        };
        let [shared, in_tile] = ["Shared", "In a tile"].map(linked);
        for character in [true, false] {
            let as_read = [(1.0, &shared), (1.0, &in_tile)];
            let scales = scales_of_styles(&as_read, &[(0.5, &shared), (1.0, &shared)], 10.0, character);
            assert_eq!(scales, HashMap::from([("Shared".to_string(), 10.0), ("In a tile".to_string(), 1.0)]), "{character}");
        }
    }

    /// Character and paragraph styles that a scale enlarged lose the noise of the multiplication, the
    /// character attributes of a paragraph style too. Styles at the data's own size stay as read.
    #[test]
    fn enlarged_text_styles_have_no_noise_in_their_lengths() {
        let noisy = 1.1 * 3.0;
        for (scale, want) in [(3.0, 3.3), (1.0, noisy)] {
            let attrs = |key: &str| serde_json::Map::from_iter([(key.to_string(), serde_json::json!(noisy))]);
            let mut body = vectorcraft_doc::TextStyleDef::new("Body", attrs("left_indent"));
            body.char_attrs = attrs("size");
            let mut doc = Document::new(100.0, 100.0);
            doc.char_styles = vec![vectorcraft_doc::TextStyleDef::new("Large", attrs("size"))].into();
            doc.para_styles = vec![body].into();
            let lengths = |doc: &Document| {
                let (large, body) = (&doc.char_styles[0], &doc.para_styles[0]);
                [&large.attrs["size"], &body.attrs["left_indent"], &body.char_attrs["size"]].map(|v| v.as_f64())
            };
            // Styles whose type keeps the lengths of the data keep them too.
            let kept = ["Large", "Body"].map(|name| HashSet::from([name.to_string()]));
            tidy_scaled_styles(&mut doc, scale, &kept);
            assert_eq!(lengths(&doc), [Some(noisy); 3], "{scale}, as read");
            tidy_scaled_styles(&mut doc, scale, &[HashSet::new(), HashSet::new()]);
            assert_eq!(lengths(&doc), [Some(want); 3], "{scale}");
        }
    }

    /// The styles that only type with the lengths of the data has are kept as read: not one that type
    /// with rounded lengths has too, nor the Normal styles.
    #[test]
    fn styles_of_type_that_keeps_its_lengths_are_kept_as_read() {
        let linked = |character: &str, paragraph: &str| {
            let style = vectorcraft_doc::CharStyle { style_name: Some(character.into()), ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, "Type", style);
            text.para.style_name = Some(paragraph.into());
            text
        };
        let [own, shared, normal] =
            [linked("Own letters", "Own lines"), linked("Shared letters", "Shared lines"), linked(NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE)];
        let kept = [true, false].map(|character| styles_as_read(&[(1.0, &own), (1.0, &shared), (1.0, &normal)], &[(1.0, &shared)], character));
        assert_eq!(kept, ["Own letters", "Own lines"].map(|name| HashSet::from([name.to_string()])));
    }

    /// All type of a thread gets the same distance between its implicit tab stops when one of its
    /// frames has a tab. Type in no thread that has one keeps the standard distance.
    #[test]
    fn a_tab_in_one_frame_scales_the_tab_distance_of_its_whole_thread() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let [with_tab, threaded, single] = ["A\ttab", "without", "alone"].map(|words| {
            let id = doc.alloc_id();
            let style = vectorcraft_doc::CharStyle { size: 3.0, ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, words, style);
            text.xf = Affine::scale(10.0);
            doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
            id
        });
        doc.text_threads.push(vec![with_tab, threaded]);
        // Before the scale the matrices enlarged no area.
        let areas = HashMap::from([with_tab, threaded, single].map(|id| (id, 1.0)));
        let enlarged = enlarged_type(&doc, 10.0, &areas);
        let interval = |id: NodeId| enlarged.get(&id).map(|t| (t.runs[0].style.size, t.para.default_tab_interval));
        let wider = Some(10.0 * vectorcraft_doc::text::DEFAULT_TAB_INTERVAL);
        assert_eq!([with_tab, threaded, single].map(interval), [Some((30.0, wider)), Some((30.0, wider)), Some((30.0, None))]);
    }

    /// Layers, opacity masks, graphic styles and symbols read in the units of a page scaled up to
    /// points keep their strokes within the range a document takes.
    #[test]
    fn scaling_a_read_document_keeps_its_strokes_in_range() {
        use vectorcraft_color::Paint;
        let max = vectorcraft_doc::MAX_COORD;
        let look = |width: f64| {
            let mut ap = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), width);
            if let Some(st) = ap.stroke_mut() {
                st.dash = Some(vectorcraft_doc::Dash { pattern: vec![width, 2.0], offset: 0.0, align_corners: false });
            }
            ap
        };
        for (width, want) in [(3.0, 30.0), (max / 2.0, max)] {
            let mut doc = Document::new(100.0, 100.0);
            let shape = |id| Node::path(id, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), look(width));
            let art = shape(doc.alloc_id());
            doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
            let mut n = shape(doc.alloc_id());
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shape(doc.alloc_id()), true)));
            let id = doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
            doc.graphic_styles.push(vectorcraft_doc::GraphicStyle::new("Wide", look(width)));
            scale_read_document(&mut doc, 10.0, true, false, &HashSet::new(), &mut vec![]);
            let n = doc.node(id).unwrap();
            let mask = &n.extras().mask.as_ref().unwrap().art.appearance;
            let style = &doc.graphic_style("Wide").unwrap().appearance;
            for (what, ap) in [("object", &*n.appearance), ("mask", &**mask), ("symbol", &*doc.symbols[0].art.appearance), ("style", style)] {
                let st = ap.stroke().unwrap();
                assert_eq!((st.width, &st.dash.as_ref().unwrap().pattern[..]), (want, &[want, 20.0][..]), "{what} {width}");
            }
        }
    }

    /// Area type in `doc`'s first layer at `index`, in the frame `r`.
    fn insert_area(doc: &mut Document, index: usize, r: Rect) -> NodeId {
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Wrapped", Default::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), index, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap()
    }

    /// A wrap object on top of `doc`'s first layer: a closed path of `anchors` anchors in `r`.
    fn insert_wrap(doc: &mut Document, r: Rect, anchors: usize) -> NodeId {
        let mut bp = kurbo::BezPath::new();
        bp.move_to((r.x0, r.y0));
        for i in 1..anchors {
            let t = i as f64 / anchors as f64;
            bp.line_to((r.x0 + r.width() * t, if i % 2 == 0 { r.y0 } else { r.y1 }));
        }
        bp.close_path();
        let id = doc.alloc_id();
        let mut n = Node::path(id, PathData::from_bezpath(&bp), Default::default());
        n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        let top = doc.layers[0].children().map_or(0, Vec::len);
        doc.insert(Some(doc.layers[0].id), top, n).unwrap()
    }

    fn wrap_shapes(doc: &Document, id: NodeId) -> usize {
        match doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.wrap.len(),
            _ => panic!("area type"),
        }
    }

    /// A file whose wrap shapes would copy more than `MAX_WRAP_WORK` anchors isn't read from its
    /// layers; one below that is.
    #[test]
    fn wrap_shapes_of_too_many_text_objects_are_refused() {
        for (texts, ok) in [(150, true), (250, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let ids: Vec<NodeId> = (0..texts).map(|_| insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 100.0, 100.0))).collect();
            insert_wrap(&mut doc, Rect::new(40.0, 0.0, 60.0, 100.0), 10_000);
            assert!(vectorcraft_doc::text::wrap_work(&doc) >= texts * 10_000);
            assert_eq!(resolve_text_wrap(&mut doc).is_ok(), ok, "{texts} text objects");
            // Nor is anything copied on the way, as the placed files' other placement does.
            relayout_wrapped(&mut doc);
            // test-lint: allow all-unguarded ids holds one id for each of the 150 or 250 text objects
            assert!(ids.iter().all(|id| wrap_shapes(&doc, *id) == usize::from(ok)), "{texts} text objects");
        }
    }

    /// Warped type whose look takes its place, with the type's wrap setting, is held to the same
    /// limit on wrap shapes: a file whose looks would copy more than `MAX_WRAP_WORK` anchors isn't
    /// read from its layers.
    #[test]
    fn warped_type_replaced_by_its_look_is_held_to_the_wrap_limit() {
        for (texts, ok) in [(150, true), (250, false)] {
            let mut doc = Document::new(100.0, 100.0);
            (0..texts).for_each(|_| _ = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 100.0, 100.0)));
            let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(50.0, 50.0), "TILT", Default::default());
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            let mut appearance = vectorcraft_doc::Appearance::default();
            appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: true });
            text.appearance = appearance.into();
            text.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            let top = doc.layers[0].children().map_or(0, Vec::len);
            let id = doc.insert(Some(doc.layers[0].id), top, text).unwrap();
            let look = insert_wrap(&mut doc, Rect::new(40.0, 0.0, 60.0, 100.0), 10_000);
            let look = doc.remove(look).unwrap();
            assert!(resolve_text_wrap(&mut doc).is_ok());
            let warped = ai::WarpedType::unchecked(vec![(id, (*look).clone())]);
            let filled = std::collections::HashMap::from([(id, Filled { text: vec![id], objects: vec![id] })]);
            let mut notes = vec![];
            let slots = (&filled, &std::collections::HashMap::new(), &std::collections::HashMap::new());
            let settled = settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes);
            assert_eq!(settled.is_ok(), ok, "{texts} text objects");
            assert_eq!(notes, ["warped text objects that came in as drawn art, not as editable type: 1"]);
        }
    }

    /// Type under a Warp, and a look for it: a group of one painted path.
    fn warped_text_and_look(doc: &mut Document) -> (Node, Node) {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(50.0, 50.0), "TILT", Default::default());
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut appearance = vectorcraft_doc::Appearance::default();
        appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: true });
        text.appearance = appearance.into();
        let paint = vectorcraft_doc::Appearance::default_art();
        let path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 50.0)), paint);
        let look = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
        (text, look)
    }

    /// Where a warped text object's painted frame is a path in a group with it, the look, which draws
    /// the frame too, takes the place of the group, on a layer and in an opacity mask.
    #[test]
    fn a_look_takes_the_place_of_warped_type_and_its_frame() {
        for in_mask in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let (text, look) = warped_text_and_look(&mut doc);
            let frame = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Default::default());
            let (slot, whole) = (text.id, doc.alloc_id());
            let mut group = Node::group(whole, vec![Arc::new(frame), Arc::new(text)]);
            group.opacity = 0.5;
            let object = if in_mask {
                let mut masked = Node::group(doc.alloc_id(), vec![]);
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
                masked
            } else {
                group
            };
            let object = doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let warped = ai::WarpedType::unchecked(vec![(slot, look.clone())]);
            let filled = std::collections::HashMap::from([(slot, Filled { text: vec![slot], objects: vec![whole] })]);
            let none = std::collections::HashMap::new();
            let grouped = std::collections::HashMap::new();
            let slots = if in_mask { (&none, &filled, &grouped) } else { (&filled, &none, &grouped) };
            let mut notes = vec![];
            settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes).unwrap();
            let object = doc.node(object).unwrap();
            let settled = if in_mask { &*object.extras().mask.as_ref().unwrap().art } else { object };
            assert_eq!((settled.id, settled.opacity), (whole, look.opacity));
            assert_eq!(settled.children(), look.children(), "{settled:#?}");
            assert_eq!(notes, ["warped text objects that came in as drawn art, not as editable type: 1"]);
        }
    }

    /// Where warped type in a group with its painted frame has an opacity mask of its own, the look takes
    /// the place of the type alone, with that mask, which doesn't mask the frame.
    #[test]
    fn a_look_takes_the_mask_of_warped_type_beside_its_frame() {
        let mut doc = Document::new(100.0, 100.0);
        let (mut text, look) = warped_text_and_look(&mut doc);
        let art = filled_rect(&mut doc, Rect::new(0.0, 0.0, 30.0, 30.0), vectorcraft_color::Color::WHITE);
        text.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let mask = text.extras().mask.clone();
        let frame = Arc::new(filled_rect(&mut doc, Rect::new(0.0, 0.0, 90.0, 90.0), vectorcraft_color::Color::BLACK));
        let slot = text.id;
        let group = Node::group(doc.alloc_id(), vec![frame.clone(), Arc::new(text)]);
        let whole = doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let warped = ai::WarpedType::unchecked(vec![(slot, look.clone())]);
        let filled = std::collections::HashMap::from([(slot, Filled { text: vec![slot], objects: vec![whole] })]);
        let slots = (&filled, &std::collections::HashMap::new(), &std::collections::HashMap::new());
        let mut notes = vec![];
        settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes).unwrap();
        let [under, over] = doc.node(whole).unwrap().children().unwrap().as_slice() else { panic!("the frame and the look") };
        assert_eq!(under, &frame);
        assert_eq!((over.id, over.children()), (slot, look.children()), "{over:#?}");
        assert_eq!(over.extras().mask, mask);
        assert_eq!(notes, ["warped text objects that came in as drawn art, not as editable type: 1"]);
    }

    /// The look of warped type that clips its group, on a layer or in an opacity mask, clips it with its
    /// fills and strokes painted, the fills behind the clipped art and the strokes over it. The type stays,
    /// with a note, where the look draws more than its letters (a painted frame, the shape an effect gives
    /// one fill, crop marks, a stroke drawn as filled shapes), and where the look is an image, or holds one,
    /// a clipped group or a path that paints nothing.
    #[test]
    fn a_look_that_clips_a_group_paints_as_its_type_did() {
        let looks = [
            "paths",
            "nested paths",
            "paths with a frame",
            "paths with a fill's shape",
            "paths with crop marks",
            "outlined stroke",
            "brushed stroke",
            "stroke of varied width",
            "outside stroke",
            "dashes aligned to corners",
            "image",
            "held image",
            "clipped group",
            "unpainted path",
        ];
        let effect = |id: &str| vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true };
        for (in_mask, drawn) in [false, true].into_iter().flat_map(|m| looks.map(|l| (m, l))) {
            let mut doc = Document::new(100.0, 100.0);
            let (mut text, mut look) = warped_text_and_look(&mut doc);
            let slot = text.id;
            let stays = !matches!(drawn, "paths" | "nested paths");
            let image =
                ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            let image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
            let mut held = |n: Node| look.children_mut().unwrap().push(Arc::new(n));
            match drawn {
                "nested paths" => look = Node::group(doc.alloc_id(), vec![Arc::new(look)]),
                "image" => look = image,
                "held image" => held(Node::group(doc.alloc_id(), vec![Arc::new(image)])),
                "clipped group" => {
                    if let NodeKind::Group { clip, .. } = &mut look.kind {
                        *clip = true;
                    }
                    look = Node::group(doc.alloc_id(), vec![Arc::new(look)]);
                }
                "unpainted path" => {
                    let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0));
                    held(Node::path(doc.alloc_id(), shape, vectorcraft_doc::Appearance::default()));
                }
                "paths with a frame" => {
                    if let NodeKind::Text(t) = &mut text.kind {
                        t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)) };
                        t.type_path_paint = Some(vectorcraft_doc::Appearance::default_art().into());
                    }
                }
                "paths with a fill's shape" => {
                    text.appearance.items = vectorcraft_doc::Appearance::default_art().items;
                    text.appearance.items[0].effects_mut().push(effect("convertToShape.rectangle"));
                }
                "paths with crop marks" => text.appearance.effects.push(effect(vectorcraft_effects::CROP_MARKS)),
                "outlined stroke" => text.appearance.effects.push(effect("path.outlineStroke")),
                "brushed stroke" | "stroke of varied width" | "outside stroke" | "dashes aligned to corners" => {
                    text.appearance.items = vectorcraft_doc::Appearance::default_art().items;
                    let vectorcraft_doc::AppearanceItem::Stroke(stroke) = &mut text.appearance.items[1] else { panic!("a stroke") };
                    match drawn {
                        "brushed stroke" => stroke.brush = Some("Round".into()),
                        "stroke of varied width" => stroke.profile = Some(vectorcraft_doc::WidthProfile::default()),
                        "outside stroke" => stroke.align = vectorcraft_doc::StrokeAlign::Outside,
                        _ => stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![4.0], offset: 0.0, align_corners: true }),
                    }
                }
                _ => {}
            }
            let clipped = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Default::default());
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(text), Arc::new(clipped)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            let object = if in_mask {
                let mut masked = Node::group(doc.alloc_id(), vec![]);
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
                masked
            } else {
                group
            };
            let object = doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let filled = std::collections::HashMap::from([(slot, Filled { text: vec![slot], objects: vec![slot] })]);
            let (none, grouped) = Default::default();
            let slots = if in_mask { (&none, &filled, &grouped) } else { (&filled, &none, &grouped) };
            let mut notes = vec![];
            let warped = ai::WarpedType::unchecked(vec![(slot, look)]);
            settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes).unwrap();
            let object = doc.node(object).unwrap();
            let group = if in_mask { &*object.extras().mask.as_ref().unwrap().art } else { object };
            let clip = &group.children().unwrap()[0];
            assert_eq!((clip.id, matches!(clip.kind, NodeKind::Text(_))), (slot, stays), "{drawn}: {clip:#?}");
            assert_eq!(clip.extras().clip_pieces, !stays, "{drawn}");
            if !stays {
                let paint = clip.clip_paint();
                for (part, fills) in [(paint.fill, true), (paint.stroke, false)] {
                    let mut kinds = vec![];
                    part.unwrap().walk(&mut |n| kinds.extend(n.appearance.items.iter().map(|i| i.is_fill())));
                    assert_eq!(kinds, [fills], "{drawn}");
                }
                let mut ids = vec![];
                clip.walk(&mut |n| ids.push(n.id));
                let distinct: BTreeSet<NodeId> = ids.iter().copied().collect();
                assert_eq!(distinct.len(), ids.len(), "{drawn}: {clip:#?}");
            }
            assert_eq!(notes, [format!("{}: 1", if stays { ai::WARPED_TYPE_KEPT } else { ai::WARPED_TYPE_DRAWN })], "{drawn}");
        }
    }

    /// Warped type in the opacity mask of an object in the drawn art kept aside for a live envelope is
    /// settled too, since that art can take the envelope's place again.
    #[test]
    fn warped_type_in_masks_of_art_kept_aside_is_settled() {
        let mut doc = Document::new(100.0, 100.0);
        let (text, look) = warped_text_and_look(&mut doc);
        let slot = text.id;
        let mut masked = Node::group(doc.alloc_id(), vec![]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(text, true)));
        let mut drawn = [(doc.alloc_id(), Node::group(doc.alloc_id(), vec![Arc::new(masked)]))];
        let filled = std::collections::HashMap::from([(slot, Filled { text: vec![slot], objects: vec![slot] })]);
        let slots = (&std::collections::HashMap::new(), &filled, &std::collections::HashMap::new());
        let warped = ai::WarpedType::unchecked(vec![(slot, look.clone())]);
        settle_warped_type(warped, &mut doc, &mut drawn, slots, [&BTreeSet::new(); 3], &mut vec![], &mut vec![]).unwrap();
        let art = &drawn[0].1.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
        assert_eq!((art.id, art.children()), (slot, look.children()), "{art:#?}");
    }

    /// A look that would nest past the depth limit in an opacity mask, which would take the mask out,
    /// leaves the type there, with a note.
    #[test]
    fn a_look_too_deep_for_an_opacity_mask_leaves_the_type() {
        // The masked object is this deep, the type in its mask one deeper, and the look's path two.
        for (depth, fits) in [(vectorcraft_doc::MAX_DEPTH - 2, true), (vectorcraft_doc::MAX_DEPTH - 1, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let (text, look) = warped_text_and_look(&mut doc);
            let slot = text.id;
            let mut object = Node::group(doc.alloc_id(), vec![]);
            object.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(text, true)));
            let masked = object.id;
            for _ in 2..depth {
                object = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
            }
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let warped = ai::WarpedType::unchecked(vec![(slot, look)]);
            let filled = std::collections::HashMap::from([(slot, Filled { text: vec![slot], objects: vec![slot] })]);
            let slots = (&std::collections::HashMap::new(), &filled, &std::collections::HashMap::new());
            let mut notes = vec![];
            settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes).unwrap();
            let note = if fits { ai::WARPED_TYPE_DRAWN } else { ai::WARPED_TYPE_KEPT };
            assert_eq!(notes, [format!("{note}: 1")]);
            assert!(crate::is_loss(&notes[0]));
            doc.limit_depth_noting(&mut notes);
            let mask = doc.node(masked).unwrap().extras().mask.as_ref().unwrap();
            assert_eq!(matches!(mask.art.kind, NodeKind::Text(_)), !fits, "{mask:#?}");
            assert_eq!(notes.len(), 1, "{notes:?}");
        }
    }

    /// A look that takes the place of warped type takes the type's opacity mask with it, unless it has
    /// a mask of its own.
    #[test]
    fn warped_type_replaced_by_its_look_keeps_its_opacity_mask() {
        use vectorcraft_color::Color;
        for own in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let [on_type, on_look] = [30.0, 60.0].map(|side| {
                let art = filled_rect(&mut doc, Rect::new(0.0, 0.0, side, side), Color::WHITE);
                Box::new(vectorcraft_doc::OpacityMask::new(art, true))
            });
            let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(50.0, 50.0), "TILT", Default::default());
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            let mut appearance = vectorcraft_doc::Appearance::default();
            appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: true });
            text.appearance = appearance.into();
            text.extras_mut().mask = Some(on_type);
            let id = doc.insert(Some(doc.layers[0].id), 0, text).unwrap();
            let mut look = filled_rect(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
            if own {
                look.extras_mut().mask = Some(on_look);
            }
            let warped = ai::WarpedType::unchecked(vec![(id, look)]);
            let filled = std::collections::HashMap::from([(id, Filled { text: vec![id], objects: vec![id] })]);
            let mut notes = vec![];
            let slots = (&filled, &std::collections::HashMap::new(), &std::collections::HashMap::new());
            settle_warped_type(warped, &mut doc, &mut [], slots, [&BTreeSet::new(); 3], &mut vec![], &mut notes).unwrap();
            assert_eq!(notes, ["warped text objects that came in as drawn art, not as editable type: 1"]);
            let [n] = doc.layers[0].children().unwrap().as_slice() else { panic!("one object") };
            assert!(matches!(n.kind, NodeKind::Path { .. }), "{n:?}");
            let side = n.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds()).map(|b| b.width());
            assert_eq!(side, Some(if own { 60.0 } else { 30.0 }));
        }
    }

    /// Area type that wrapped around an object taken out of the layers flows without it.
    #[test]
    fn wrap_shapes_go_with_their_wrap_object() {
        let mut doc = Document::new(100.0, 100.0);
        let text = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 100.0, 100.0));
        let wrap = insert_wrap(&mut doc, Rect::new(40.0, 0.0, 60.0, 100.0), 4);
        resolve_text_wrap(&mut doc).unwrap();
        assert_eq!(wrap_shapes(&doc, text), 1);
        doc.remove(wrap).unwrap();
        relayout_wrapped(&mut doc);
        assert_eq!(wrap_shapes(&doc, text), 0);
    }

    /// An image variable binds the linked image or placed document its XML id names, and not an
    /// embedded image or a path; a text variable binds the type a slot became, and not a slot that became two text
    /// objects; a visibility variable binds every object that took a slot's place and is still in
    /// the document, and a layer; a graph variable binds a graph with its data, and not a path or
    /// a plain group. A locked object, one in a hidden group and objects on a locked artboard are
    /// bound too. Every binding left out, and those the reader left out, are counted in one note.
    #[test]
    fn variable_bindings_take_objects_of_their_kind() {
        use vectorcraft_doc::{LinkInfo, Variable, Variables};
        let mut doc = Document::new(100.0, 100.0);
        let made = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 50.0, 50.0));
        let (one, two) = (insert_area(&mut doc, 1, Rect::new(50.0, 0.0, 60.0, 10.0)), insert_area(&mut doc, 2, Rect::new(60.0, 0.0, 70.0, 10.0)));
        let path = insert_wrap(&mut doc, Rect::new(0.0, 60.0, 10.0, 70.0), 4);
        let locked = insert_wrap(&mut doc, Rect::new(20.0, 60.0, 30.0, 70.0), 4);
        let image = |doc: &mut Document, link: Option<LinkInfo>| {
            let id = doc.alloc_id();
            let im = ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link, placement: Default::default(), pixels: None };
            doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
            id
        };
        let (linked, embedded) = (image(&mut doc, Some(LinkInfo::new("/a.png"))), image(&mut doc, None));
        let file = doc.alloc_id();
        let placed = PlacedDocument {
            link: LinkInfo::new("/a.eps"),
            key: "e".into(),
            bounding: false,
            page_box: vectorcraft_doc::PageBox::Crop,
            width: 10.0,
            height: 10.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        doc.insert(Some(doc.layers[0].id), 0, Node::new(file, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        doc.node_mut(locked).unwrap().locked = true;
        let hidden = doc.alloc_id();
        let inside = doc.alloc_id();
        let mut group = Node::group(
            hidden,
            vec![Arc::new(Node::new(
                inside,
                NodeKind::Image(Box::new(ImageObject {
                    key: "k".into(),
                    width: 1,
                    height: 1,
                    xf: Affine::IDENTITY,
                    link: Some(LinkInfo::new("/b.png")),
                    placement: Default::default(),
                    pixels: None,
                })),
            ))],
        );
        group.visible = false;
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let (layer, graph) = (doc.layers[0].id, doc.alloc_id());
        let mut art = Node::group(graph, vec![]);
        art.extras_mut().graph = Some(Default::default());
        doc.insert(Some(layer), 0, art).unwrap();
        doc.artboards[0].locked = true;
        let var = |name: &str, kind| Variable { name: name.into(), kind };
        doc.variables = Variables {
            variables: vec![
                var("v_image", VariableKind::Image),
                var("v_text", VariableKind::Text),
                var("v_shown", VariableKind::Visibility),
                var("v_graph", VariableKind::Graph),
            ],
            ..Default::default()
        }
        .into();
        // The slots the text objects came from are gone; their ids are the ones the reader gave.
        let (slot, split) = (NodeId(9000), NodeId(9001));
        let ids: std::collections::HashMap<String, Option<NodeId>> = [
            ("linked", Some(linked)),
            ("embedded", Some(embedded)),
            ("file", Some(file)),
            ("path", Some(path)),
            ("locked", Some(locked)),
            ("inside", Some(inside)),
            ("layer", Some(layer)),
            ("graph", Some(graph)),
            ("group", Some(hidden)),
            ("slot", Some(slot)),
            ("split", Some(split)),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .into();
        let filled: std::collections::HashMap<NodeId, Filled> = [
            (slot, Filled { text: vec![made], objects: vec![made] }),
            (split, Filled { text: vec![one, two], objects: vec![one, two, NodeId(9002)] }),
        ]
        .into();
        let bind = |variable: &str, target: &str| ai::BindingRef { variable: variable.into(), target: Some(target.into()) };
        let refs = [
            bind("v_image", "linked"),
            bind("v_image", "embedded"),
            bind("v_image", "file"),
            bind("v_image", "path"),
            bind("v_image", "inside"),
            bind("v_text", "slot"),
            bind("v_text", "split"),
            bind("v_shown", "split"),
            bind("v_shown", "locked"),
            bind("v_shown", "layer"),
            bind("v_graph", "path"),
            bind("v_graph", "group"),
            bind("v_graph", "graph"),
        ];
        let none = std::collections::HashMap::new();
        let (skipped, held) = bind_variables(&mut doc, &refs, 3, &ids, &filled, [&none; 3]);
        let sorted = |mut v: Vec<NodeId>| {
            v.sort();
            v
        };
        assert_eq!(sorted(doc.variables.objects_of("v_image")), sorted(vec![linked, inside, file]));
        assert_eq!(doc.variables.objects_of("v_text"), [made]);
        assert_eq!(sorted(doc.variables.objects_of("v_shown")), sorted(vec![one, two, locked, layer]));
        assert_eq!(doc.variables.objects_of("v_graph"), [graph]);
        assert_eq!((skipped, held.len()), (5 + 3, 8));
        // Of the bindings made, one is lost with its object.
        doc.variables.bindings.remove(&made);
        assert_eq!(held.iter().filter(|b| !is_bound(&doc, b)).map(|(targets, _)| targets.clone()).collect::<Vec<_>>(), [vec![made]]);
        // Type with its look beside it shows and hides with the look, and its text is the type's alone.
        let beside = std::collections::HashMap::from([(slot, path)]);
        let refs = [bind("v_shown", "slot"), bind("v_text", "slot")];
        let (skipped, held) = bind_variables(&mut doc, &refs, 0, &ids, &filled, [&none, &none, &beside]);
        assert_eq!(held, [(vec![made, path], "v_shown"), (vec![made], "v_text")]);
        assert_eq!(skipped, 0);
    }

    /// The objects of variable bindings are looked up in one walk of the document, however many bindings name
    /// objects that aren't on its layers. A linked image, the group that a visibility variable binds in place
    /// of its type, and the live envelope's type that a text variable binds are bound.
    #[test]
    fn variable_bindings_look_their_objects_up_in_one_walk() {
        use vectorcraft_doc::{Variable, Variables};
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let typed = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 50.0, 50.0));
        let (linked, group) = (doc.alloc_id(), doc.alloc_id());
        doc.insert(Some(layer), 1, linked_image(linked)).unwrap();
        doc.insert(Some(layer), 2, Node::group(group, vec![])).unwrap();
        let [slot, styled, hidden_type] = std::array::from_fn(|_| doc.alloc_id());
        let mut ids: HashMap<String, Option<NodeId>> =
            [("linked", linked), ("slot", slot), ("styled", styled)].map(|(name, id)| (name.to_string(), Some(id))).into();
        ids.extend((0..20).map(|i| (format!("gone{i}"), Some(doc.alloc_id()))));
        let var = |name: &str, kind| Variable { name: name.into(), kind };
        doc.variables = Variables {
            variables: vec![var("v_image", VariableKind::Image), var("v_text", VariableKind::Text), var("v_shown", VariableKind::Visibility)],
            ..Default::default()
        }
        .into();
        let bind = |variable: &str, target: &str| ai::BindingRef { variable: variable.into(), target: Some(target.into()) };
        let mut refs = vec![bind("v_image", "linked"), bind("v_text", "slot"), bind("v_shown", "styled")];
        refs.extend((0..20).map(|i| bind("v_image", &format!("gone{i}"))));
        let filled = [(slot, Filled { text: vec![hidden_type], objects: vec![hidden_type] })].into();
        let (text_looks, retyped, beside) = ([(styled, group)].into(), [(hidden_type, typed)].into(), HashMap::new());
        let walks = vectorcraft_doc::tree_walks();
        let (skipped, held) = bind_variables(&mut doc, &refs, 0, &ids, &filled, [&text_looks, &retyped, &beside]);
        assert_eq!(vectorcraft_doc::tree_walks() - walks, 1, "walks of the document");
        assert_eq!(doc.variables.objects_of("v_image"), [linked]);
        assert_eq!(doc.variables.objects_of("v_text"), [typed]);
        assert_eq!(doc.variables.objects_of("v_shown"), [group]);
        assert_eq!((skipped, held.len()), (20, 3));
    }

    /// The type that lost its art style's drawing is looked for in one walk of the document, however much of it
    /// isn't on the layers any more.
    #[test]
    fn type_without_its_styles_drawing_is_looked_up_in_one_walk() {
        let mut doc = Document::new(100.0, 100.0);
        let there = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 50.0, 50.0));
        let made: Vec<(NodeId, NodeId)> = (0..20).map(|_| (doc.alloc_id(), doc.alloc_id())).collect();
        let mut filled: HashMap<NodeId, Filled> =
            made.iter().map(|(slot, gone)| (*slot, Filled { text: vec![*gone], objects: vec![*gone] })).collect();
        let last = doc.alloc_id();
        let mut left: Vec<ai::TypeLeftPlain> = made.iter().map(|(slot, _)| ai::TypeLeftPlain { slot: *slot, beside: vec![last] }).collect();
        let none = HashMap::new();
        let note = |filled: &HashMap<NodeId, Filled>, left: &[ai::TypeLeftPlain]| {
            let walks = vectorcraft_doc::tree_walks();
            let note = plain_type_note(&doc, left, [filled, &none], &Default::default(), &Default::default());
            (note.is_some(), vectorcraft_doc::tree_walks() - walks)
        };
        assert_eq!(note(&filled, &left), (false, 1));
        filled.insert(last, Filled { text: vec![there], objects: vec![there] });
        left.push(ai::TypeLeftPlain { slot: last, beside: vec![] });
        assert_eq!(note(&filled, &left), (true, 1));
    }

    /// What took the place of the assets' objects is looked up in one walk of the document, however much of it
    /// isn't on the layers: an asset follows what is there.
    #[test]
    fn assets_look_up_what_took_their_objects_places_in_one_walk() {
        let mut doc = Document::new(100.0, 100.0);
        let there = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 50.0, 50.0));
        let old = doc.alloc_id();
        let gone: Vec<(NodeId, NodeId)> = (0..20).map(|_| (doc.alloc_id(), doc.alloc_id())).collect();
        let mut retyped: std::collections::HashMap<NodeId, NodeId> = gone.iter().copied().collect();
        retyped.insert(old, there);
        doc.assets.push(vectorcraft_doc::ExportAsset { id: 1, name: "Asset".into(), nodes: vec![gone[0].0, old], format_3d: None });
        let walks = vectorcraft_doc::tree_walks();
        assets_follow(&mut doc, &retyped);
        assert_eq!(vectorcraft_doc::tree_walks() - walks, 1, "walks of the document");
        assert_eq!(doc.assets[0].nodes, [gone[0].0, there]);
    }

    /// A linked 10 × 10 image at the page's origin.
    fn linked_image(id: NodeId) -> Node {
        let link = Some(vectorcraft_doc::LinkInfo::new("/a.png"));
        let im = ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link, placement: Default::default(), pixels: None };
        Node::new(id, NodeKind::Image(Box::new(im)))
    }

    /// How many objects `look` looks at for the placed files' images.
    fn looks<T>(look: impl FnOnce() -> T) -> (T, usize) {
        let before = PLACED_LOOKS.get();
        let made = look();
        (made, PLACED_LOOKS.get() - before)
    }

    /// The horizontal place of the image `n`.
    fn image_x(n: &Node) -> f64 {
        let NodeKind::Image(im) = &n.kind else { panic!("an image: {:?}", n.kind) };
        im.xf.as_coeffs()[4]
    }

    /// The group `owner` whose opacity mask's art is `art`.
    fn group_masked_by(owner: NodeId, art: Node) -> Node {
        Node::group(owner, vec![]).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))))
    }

    /// The images of placed files in opacity masks move to their other placement in the same walk as those on
    /// the layers, however many they are: in the mask of a group, a layer, mask art, or an object in mask art.
    #[test]
    fn placed_files_in_opacity_masks_move_in_one_walk() {
        let mut doc = Document::new(1000.0, 100.0);
        let layer = doc.layers[0].id;
        let mut placed = vec![];
        let mut image = |doc: &mut Document| {
            let id = doc.alloc_id();
            placed.push((id, Affine::translate(Vec2::new(200.0, 0.0))));
            linked_image(id)
        };
        for i in 0..20 {
            let (art, owner) = (image(&mut doc), doc.alloc_id());
            doc.insert(Some(layer), i, group_masked_by(owner, art)).unwrap();
        }
        // The art of a mask is itself masked, and so is an object in a group in mask art.
        let (art, inner, outer) = (image(&mut doc), doc.alloc_id(), doc.alloc_id());
        doc.insert(Some(layer), 20, group_masked_by(outer, group_masked_by(inner, art))).unwrap();
        let (art, inner, held, outer) = (image(&mut doc), doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
        let holder = Node::group(held, vec![Arc::new(group_masked_by(inner, art))]);
        doc.insert(Some(layer), 21, group_masked_by(outer, holder)).unwrap();
        // The layer's own mask.
        let on_layer = image(&mut doc);
        Arc::make_mut(&mut doc.layers[0]).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(on_layer, true)));
        let images = |d: &Document| {
            let mut xs = vec![];
            for l in &d.layers {
                vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
                    if matches!(n.kind, NodeKind::Image(_)) {
                        xs.push(image_x(n));
                    }
                });
            }
            xs
        };
        let objects: usize = doc.layers.iter().map(|l| l.count_with_masks()).sum();
        let (moved, looked) = looks(|| elsewhere(&doc, &placed).unwrap());
        assert_eq!(looked, objects, "each object is looked at once");
        assert_eq!(images(&moved), [200.0; 23]);
        assert_eq!(images(&doc), [0.0; 23], "the document keeps the first placement");
    }

    /// Mask art that several objects share is looked at once, moves for each of them, and stays shared.
    #[test]
    fn a_placed_file_in_a_shared_opacity_mask_moves_for_each_object() {
        let mut doc = Document::new(1000.0, 100.0);
        let layer = doc.layers[0].id;
        let [image, one, other] = std::array::from_fn(|_| doc.alloc_id());
        let first = group_masked_by(one, linked_image(image));
        let second = Node::group(other, vec![]).with_mask(first.extras().mask.clone());
        doc.insert(Some(layer), 0, first).unwrap();
        doc.insert(Some(layer), 1, second).unwrap();
        let (moved, looked) = looks(|| elsewhere(&doc, &[(image, Affine::translate(Vec2::new(200.0, 0.0)))]).unwrap());
        assert_eq!(looked, 4, "the layer, the two groups and the art they share");
        let [a, b] = &moved.layers[0].children().unwrap()[..] else { panic!("two groups") };
        let art = |n: &Node| n.extras().mask.as_ref().unwrap().art.clone();
        assert_eq!((image_x(&art(a)), image_x(&art(b))), (200.0, 200.0));
        assert!(Arc::ptr_eq(&art(a), &art(b)));
    }

    /// Copies of a placed file's image with ids of their own move to its other placement and come in as the
    /// placed document it does, all in one walk: in mask art copied for each object it masks, and in the mask
    /// of a group that keeps the art the page leaves out. The document they come in keeps no mark of them.
    #[test]
    fn copies_of_a_placed_file_move_and_come_in_as_it_does() {
        const COPIES: usize = 50;
        let mut doc = Document::new(1000.0, 100.0);
        let layer = doc.layers[0].id;
        let [image, owner] = std::array::from_fn(|_| doc.alloc_id());
        let mut file = linked_image(image);
        file.extras_mut().placed_image = Some(image);
        let group = group_masked_by(owner, file);
        let left_out = filled_rect(&mut doc, Rect::new(10.0, 10.0, 20.0, 20.0), vectorcraft_color::Color::BLACK);
        let kept = with_look(&mut doc, &group, look_of(&group).unwrap(), vec![Arc::new(left_out)], false);
        let copies: Vec<Node> = (0..COPIES).map(|_| reid_page_art(&mut doc, &group)).collect();
        for n in [group, kept].into_iter().chain(copies) {
            doc.insert(Some(layer), 0, n).unwrap();
        }
        let files = |d: &Document| {
            let mut files = vec![];
            for l in &d.layers {
                vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
                    if matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) {
                        files.push(n.clone());
                    }
                });
            }
            files
        };
        let ids: BTreeSet<NodeId> = files(&doc).iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), COPIES + 2, "each copy has an id of its own");
        let objects: usize = doc.layers.iter().map(|l| l.count_with_masks()).sum();
        let placed = [(image, Affine::translate(Vec2::new(200.0, 0.0)))];
        let (moved, looked) = looks(|| elsewhere(&doc, &placed).unwrap());
        assert_eq!(looked, objects, "each object is looked at once");
        assert_eq!(files(&moved).iter().map(image_x).collect::<Vec<_>>(), [200.0; COPIES + 2]);

        let mut moved = *moved;
        let page = ai::PlacedPage { id: image, page: 2, bounding: false, page_box: vectorcraft_doc::PageBox::Media, size: (10.0, 10.0) };
        settle_placed(&mut moved, &placed, &[page], &[]);
        let documents = files(&moved);
        assert_eq!(documents.len(), COPIES + 2);
        for n in &documents {
            let NodeKind::PlacedDocument(p) = &n.kind else { panic!("a placed document: {:?}", n.kind) };
            assert_eq!((p.link.page, p.xf.as_coeffs()[4]), (Some(2), 200.0));
            assert_eq!(n.extras().placed_image, None);
        }
    }

    /// A copy of a placed file's image that is listed itself, as a step of a blend of placed files can be,
    /// makes its own move.
    #[test]
    fn a_listed_copy_of_a_placed_file_makes_its_own_move() {
        let mut doc = Document::new(1000.0, 100.0);
        let layer = doc.layers[0].id;
        let [image, step] = std::array::from_fn(|_| doc.alloc_id());
        for id in [step, image] {
            let mut file = linked_image(id);
            file.extras_mut().placed_image = Some(image);
            doc.insert(Some(layer), 0, file).unwrap();
        }
        let across = |x: f64| Affine::translate(Vec2::new(x, 0.0));
        let moved = elsewhere(&doc, &[(image, across(200.0)), (step, across(300.0))]).unwrap();
        assert_eq!([image, step].map(|id| image_x(moved.node(id).unwrap())), [200.0, 300.0]);
    }

    /// Placed files are looked for down to a fixed level of masks in masks: one below it keeps its placement.
    #[test]
    fn placed_files_are_looked_for_to_a_fixed_depth() {
        for (depth, found) in [(MAX_PLACED_DEPTH, true), (MAX_PLACED_DEPTH + 1, false)] {
            let mut doc = Document::new(1000.0, 100.0);
            let image = doc.alloc_id();
            // The layer is the first level and the image the last.
            let mut n = linked_image(image);
            for _ in 2..depth {
                n = group_masked_by(doc.alloc_id(), n);
            }
            Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(n));
            let (moved, looked) = looks(|| moved_elsewhere(&doc, &[(image, Affine::translate(Vec2::new(200.0, 0.0)))]));
            assert_eq!((moved.is_some(), looked), (found, MAX_PLACED_DEPTH), "an image at level {depth}");
        }
    }

    /// The placed files' images are looked up in one walk of the document, however many of them aren't on its
    /// layers. Each move of an image is made, on both of two that share an id, and on one in an opacity mask.
    #[test]
    fn placed_files_are_looked_up_in_one_walk() {
        let mut doc = Document::new(1000.0, 100.0);
        let layer = doc.layers[0].id;
        let [once, twice, repeated, masked, owner] = std::array::from_fn(|_| doc.alloc_id());
        let with_mask = group_masked_by(owner, linked_image(masked));
        let nodes = [linked_image(once), linked_image(twice), linked_image(repeated), linked_image(repeated), with_mask];
        for (i, n) in nodes.into_iter().enumerate() {
            doc.insert(Some(layer), i, n).unwrap();
        }
        let aside = Affine::translate(Vec2::new(200.0, 0.0));
        let mut placed: Vec<(NodeId, Affine)> = [once, twice, repeated, masked, owner, twice].map(|id| (id, aside)).to_vec();
        placed.extend((0..20).map(|_| (doc.alloc_id(), aside)));
        let xs = |d: &Document| -> Vec<Option<f64>> {
            let x = |n: &Node| if let NodeKind::Image(im) = &n.kind { Some(im.xf.as_coeffs()[4]) } else { None };
            let on_layer = d.layers[0].children().unwrap();
            on_layer.iter().map(|n| x(n)).chain([x(&on_layer[4].extras().mask.as_ref().unwrap().art)]).collect()
        };

        // One walk looks at the layer, the five objects on it and the mask's art.
        let walk = 7;
        let id_walks = vectorcraft_doc::tree_walks();
        let (moved, looked) = looks(|| elsewhere(&doc, &placed).unwrap());
        assert_eq!(looked, walk, "one walk of the document");
        assert_eq!(xs(&moved), [Some(200.0), Some(400.0), Some(200.0), Some(200.0), None, Some(200.0)]);
        assert_eq!(xs(&doc), [Some(0.0), Some(0.0), Some(0.0), Some(0.0), None, Some(0.0)], "the document keeps the first placement");
        assert!(elsewhere(&doc, &placed[6..]).is_none(), "none of the images is in the document");

        // The page's type at the images' first placement, at the other one, and at neither.
        let object = |x: f64| {
            let text = craft_geom::shapes::rectangle(Rect::new(x + 2.0, 2.0, x + 8.0, 8.0));
            vec![Arc::new(Node::path(NodeId(9000), text, Default::default()))]
        };
        let (outside, looked) = looks(|| outside_placed_files(&[object(0.0), object(400.0), object(600.0)], &doc, &placed));
        assert_eq!(outside, [object(600.0)]);
        assert_eq!(looked, walk, "one walk of the document for the page's type");
        let (outside, looked) = looks(|| outside_placed_files(&[], &doc, &placed));
        assert!(outside.is_empty());
        assert_eq!(looked, 0, "no type to look for");
        let (inside, looked) = looks(|| in_placed_files(&[object(200.0), object(400.0)], &doc, &placed));
        assert!(inside);
        assert_eq!(looked, walk, "one walk of the document for type inside placed files");
        assert!(!in_placed_files(&[object(600.0)], &doc, &placed));
        assert_eq!(vectorcraft_doc::tree_walks() - id_walks, 0, "no image is looked up by its id on its own");
    }

    /// Area type wrapped around a placed image flows around it at the image's other placement.
    #[test]
    fn wrap_shapes_follow_an_image_to_its_other_placement() {
        let mut doc = Document::new(100.0, 100.0);
        let text = insert_area(&mut doc, 0, Rect::new(0.0, 0.0, 100.0, 100.0));
        let image = doc.alloc_id();
        let mut n = Node::new(
            image,
            NodeKind::Image(Box::new(ImageObject {
                key: "k".into(),
                width: 10,
                height: 10,
                xf: Affine::translate(Vec2::new(10.0, 10.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        doc.insert(Some(doc.layers[0].id), 1, n).unwrap();
        resolve_text_wrap(&mut doc).unwrap();
        let x0 = |d: &Document| match d.node(text).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.wrap.first().and_then(|w| w.path.bounds()).map(|b| b.x0),
            _ => None,
        };
        assert_eq!(x0(&doc), Some(10.0));
        let moved = elsewhere(&doc, &[(image, Affine::translate(Vec2::new(50.0, 0.0)))]).unwrap();
        assert_eq!(x0(&moved), Some(60.0));
    }

    /// A page image with a different proxy keeps its editing layer and original blob.
    #[test]
    fn page_image_with_different_proxy_keeps_editing_layer() {
        let mut doc = Document::new(100.0, 100.0);
        let placeholder_id = doc.alloc_id();
        let placeholder = Node::path(placeholder_id, craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 54.0, 54.0)), Default::default());
        doc.insert(Some(doc.layers[0].id), 0, placeholder).unwrap();

        let mut page = Document::new(100.0, 100.0);
        let mut editing_blob = ImageBlob::new("image/png", vec![1, 2, 3]);
        editing_blob.proxy = Some(Arc::new(vec![4, 5, 6]));
        let page_blob = ImageBlob::new("image/png", vec![1, 2, 3]);
        let key = editing_blob.content_key();
        assert_eq!(key, page_blob.content_key());
        doc.images.insert(key.clone(), editing_blob.clone());
        page.images.insert(key.clone(), page_blob);
        let image = Node::new(
            page.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key: key.clone(),
                width: 4,
                height: 4,
                xf: Affine::translate(Vec2::new(50.0, 50.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        page.insert(Some(page.layers[0].id), 0, image).unwrap();

        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let kinds = replace_unread(
            &mut doc,
            &frame,
            &[(placeholder_id, vec!["placed files".into()])],
            &[(placeholder_id, Rect::new(50.0, 50.0, 54.0, 54.0))],
            &BTreeSet::new(),
            &mut BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(kinds, ["placed files (1)"]);
        let replacement = doc.node(placeholder_id).unwrap();
        let [image] = replacement.children().unwrap().as_slice() else { panic!("{replacement:?}") };
        assert!(matches!(image.kind, NodeKind::Image(_)));
        assert_eq!(doc.images.get(&key), Some(&editing_blob));
    }

    /// An unread object across two artboards isn't replaced by the art of one page only.
    #[test]
    fn unread_object_across_two_pages_is_not_replaced() {
        let mut doc = Document::new(200.0, 100.0);
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::path(id, craft_geom::shapes::rectangle(Rect::new(90.0, 10.0, 110.0, 20.0)), Default::default()))
            .unwrap();
        let mut page = Document::new(200.0, 100.0);
        for bounds in [Rect::new(91.0, 11.0, 99.0, 19.0), Rect::new(101.0, 11.0, 109.0, 19.0)] {
            let art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            page.insert(Some(page.layers[0].id), page.layers[0].children().unwrap().len(), art).unwrap();
        }
        let (first, second) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 0.0, 200.0, 100.0));
        let frame = Frame {
            page: &page,
            page_rect: first,
            rect: first,
            whole: false,
            pages: vec![(first, Affine::IDENTITY), (second, Affine::IDENTITY)],
            art_pages: None,
            more: vec![],
            non_printing: false,
            says_hidden: true,
            lines: LineStrokes::new(),
        };
        let result = replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new());
        assert_eq!(result.unwrap_err(), "an unread object lies on more than one artboard");
    }

    /// An unread object reaching an artboard that has no page isn't replaced by the page's part of it.
    #[test]
    fn unread_object_on_an_artboard_without_a_page_is_not_replaced() {
        let mut doc = Document::new(100.0, 100.0);
        doc.artboards.push(vectorcraft_doc::Artboard { id: 2, rect: Rect::new(100.0, 0.0, 200.0, 100.0), ..doc.artboards[0].clone() });
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::path(id, craft_geom::shapes::rectangle(Rect::new(90.0, 10.0, 110.0, 20.0)), Default::default()))
            .unwrap();
        let mut page = Document::new(100.0, 100.0);
        let art = Node::path(
            page.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(91.0, 11.0, 99.0, 19.0)),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
        );
        page.insert(Some(page.layers[0].id), 0, art).unwrap();
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let result = replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new());
        assert_eq!(result.unwrap_err(), "an unread object lies on an artboard that has no page");

        // Half a point onto it is still on it.
        let narrow = Node::path(id, craft_geom::shapes::rectangle(Rect::new(90.0, 10.0, 100.5, 20.0)), Default::default());
        *doc.node_mut(id).unwrap() = narrow;
        let result = replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new());
        assert_eq!(result.unwrap_err(), "an unread object lies on an artboard that has no page");
    }

    /// Art and type that a page draws over the artboard after its own go to the page's own artboard. When the
    /// page that drew them isn't known, they go to the artboard of the page with most of them.
    #[test]
    fn what_a_page_draws_over_the_next_one_goes_to_its_own_artboard() {
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0)];
        let boards = [pages[0], Rect::new(0.0, 150.0, 100.0, 250.0)];
        let moves = [Affine::IDENTITY, Affine::translate((-120.0, 150.0))];
        let mut page = black_page(&[Rect::new(90.0, 10.0, 200.0, 20.0)]);
        let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(95.0, 50.0), "Over the edge", style);
        let text = Node::new(page.alloc_id(), NodeKind::Text(Box::new(text)));
        let (layer, end) = (page.layers[0].id, NodeId(text.id.0 + 1));
        page.insert(Some(layer), 1, text).unwrap();
        let [bar, text] = page.layers[0].children().unwrap().as_slice() else { panic!("the bar and the type") };
        let drawn_by_the_first = ArtPages::new(vec![bar.id, end], end);
        for (art_pages, on) in [(Some(&drawn_by_the_first), 0), (None, 1)] {
            assert_eq!(page_of_object(std::slice::from_ref(text), &pages, art_pages), on);
            let frame = Frame { pages: pages.into_iter().zip(moves).collect(), art_pages, ..Frame::alone(&page, pages[0]) };
            let (art, _) = page_art(&frame, &moves);
            assert_eq!(art.iter().map(|piece| piece.page).collect::<Vec<_>>(), [on, on]);
            let lines = page_lines(&frame, &[boards[0].union(boards[1])]);
            let [(line, _)] = lines.as_slice() else { panic!("one line: {lines:?}") };
            assert_eq!(boards.map(|board| board.intersect(*line).area() > 0.0), [on == 0, on == 1], "{line:?}");
        }
    }

    /// An unread object is replaced by a filled shape of the page and its outlined line together: by
    /// neither when the line's stroke reaches out of the object, though the fill doesn't.
    #[test]
    fn a_fill_and_its_outlined_line_replace_an_unread_object_together() {
        use crate::import::graphics::{LINE_OUTLINE, STROKED_FILL};
        let shape = Rect::new(20.0, 20.0, 60.0, 60.0);
        let replaced = |weight: f64| {
            let mut doc = Document::new(100.0, 100.0);
            let id = doc.alloc_id();
            doc.insert(Some(doc.layers[0].id), 0, Node::path(id, craft_geom::shapes::rectangle(shape), Default::default())).unwrap();
            let mut page = Document::new(100.0, 100.0);
            let layer = page.layers[0].id;
            let black = || vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            let art = |id: NodeId, name: &str, (fill, stroke, weight)| {
                let look = vectorcraft_doc::Appearance::basic(fill, stroke, weight);
                let mut n = Node::path(id, craft_geom::shapes::rectangle(shape), look);
                n.name = Some(name.into());
                n
            };
            let filled = || (black(), vectorcraft_color::Paint::None, 0.0);
            let (fill, line) = (page.alloc_id(), page.alloc_id());
            page.insert(Some(layer), 0, art(fill, STROKED_FILL, filled())).unwrap();
            page.insert(Some(layer), 1, art(line, LINE_OUTLINE, filled())).unwrap();
            let mut frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let stroke = art(line, LINE_OUTLINE, (vectorcraft_color::Paint::None, black(), weight));
            frame.lines.insert(line, Arc::new(stroke));
            replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new())
                .map(|_| doc.node(id).and_then(Node::children).map_or(0, Vec::len))
        };
        // The stroke reaches half its weight out of the shape, whose bounds allow for 1 pt.
        assert_eq!(replaced(1.0), Ok(2));
        assert_eq!(replaced(10.0), Err("an unread object's page art wasn't found in its bounds".into()));
    }

    /// A nested placeholder's corner cannot replace its readable sibling.
    #[test]
    fn nested_placeholder_corner_cannot_replace_readable_sibling() {
        let mut doc = Document::new(100.0, 100.0);
        let group_id = doc.alloc_id();
        let placeholder = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Default::default());
        let placeholder_id = placeholder.id;
        let sibling = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(70.0, 70.0, 74.0, 74.0)), Default::default());
        let sibling_id = sibling.id;
        let group = Node::group(group_id, vec![Arc::new(placeholder), Arc::new(sibling)]);
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

        let mut page = Document::new(100.0, 100.0);
        let art = Node::path(
            page.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(81.0, 81.0, 89.0, 89.0)),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
        );
        page.insert(Some(page.layers[0].id), 0, art).unwrap();
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let result = replace_unread(
            &mut doc,
            &frame,
            &[(group_id, vec!["placed files".into()])],
            &[(placeholder_id, Rect::new(80.0, 80.0, 90.0, 90.0))],
            &BTreeSet::new(),
            &mut BTreeSet::new(),
        );
        assert_eq!(result.unwrap_err(), "an unread object's page art wasn't found in its bounds");
        let group = doc.node(group_id).unwrap();
        assert!(group.children().unwrap().iter().any(|child| child.id == sibling_id));
    }

    /// An alternative box may carry opacity missing from the first box.
    #[test]
    fn alternative_box_can_carry_opacity_when_first_box_cannot() {
        let mut doc = Document::new(100.0, 100.0);
        let id = doc.alloc_id();
        let mut editing = Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Default::default());
        editing.opacity = 0.5;
        doc.insert(Some(doc.layers[0].id), 0, editing).unwrap();

        let mut page = Document::new(100.0, 100.0);
        for (bounds, opacity) in [(Rect::new(11.0, 11.0, 19.0, 19.0), 1.0), (Rect::new(51.0, 51.0, 59.0, 59.0), 0.5)] {
            let mut art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            art.opacity = opacity;
            page.insert(Some(page.layers[0].id), page.layers[0].children().unwrap().len(), art).unwrap();
        }
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let kinds = replace_unread(
            &mut doc,
            &frame,
            &[(id, vec!["placed files".into()])],
            &[(id, Rect::new(50.0, 50.0, 60.0, 60.0))],
            &BTreeSet::new(),
            &mut BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(kinds, ["placed files (1)"]);
        let replacement = doc.node(id).unwrap();
        let [art] = replacement.children().unwrap().as_slice() else { panic!("{replacement:?}") };
        assert_eq!(art.opacity, 0.5);
        assert_eq!(art.geometric_bounds(), Some(Rect::new(51.0, 51.0, 59.0, 59.0)));
    }

    /// Opacity on one of two page objects in the box is not the unread object's opacity.
    #[test]
    fn opacity_on_one_of_two_page_objects_is_not_identifiable() {
        let mut doc = Document::new(100.0, 100.0);
        let id = doc.alloc_id();
        let mut editing = Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), Default::default());
        editing.opacity = 0.5;
        doc.insert(Some(doc.layers[0].id), 0, editing).unwrap();

        let mut page = Document::new(100.0, 100.0);
        for (bounds, opacity) in [(Rect::new(11.0, 11.0, 19.0, 19.0), 0.5), (Rect::new(21.0, 21.0, 39.0, 39.0), 1.0)] {
            let mut art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            art.opacity = opacity;
            page.insert(Some(page.layers[0].id), page.layers[0].children().unwrap().len(), art).unwrap();
        }
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let result = replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new());
        assert_eq!(result.unwrap_err(), "an unread object's appearance is not identifiable in the page art");
    }

    /// The page's art that replaces an object, one that isn't read or one that the page draws in another
    /// color, keeps the object's note, Show Center, URL and data.
    #[test]
    fn page_art_keeps_the_attributes_of_the_object_it_replaces() {
        let (black, gray) = (vectorcraft_color::Color::BLACK, vectorcraft_color::Color::rgb(0.5, 0.5, 0.5));
        let (mut doc, [id, ..]) = four_squares([gray, black, black, black]);
        doc.node_mut(id).unwrap().edit_attrs(|a| {
            a.note = "front door".into();
            a.show_center = Some(true);
            a.url = "https://example.com/door".into();
            a.data.push(("part".into(), "A-12".into()));
        });
        let attrs = |d: &Document| d.node(id).unwrap().extras().attrs.clone();
        let read = attrs(&doc);
        assert!(read.is_some());
        let page = black_page(&FOUR);
        let frame = frame_of(&page, false);

        let mut unread = doc.clone();
        replace_unread(&mut unread, &frame, &[(id, vec!["placed files".into()])], &[], &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        let mut view = PageView::new(&frame);
        let (differing, _) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        for (what, replaced) in [("unread", &unread), ("differing", &differing)] {
            assert!(matches!(replaced.node(id).unwrap().kind, NodeKind::Group { .. }), "{what}");
            assert_eq!(attrs(replaced), read, "{what}");
        }
    }

    /// A group that isn't read, with a wrap object above a square in it, isn't replaced where area type
    /// wraps around that object. The wrap object goes with the group where no type does.
    #[test]
    fn a_wrap_object_in_an_unread_group_keeps_the_group_where_type_wraps_around_it() {
        use vectorcraft_doc::{AreaOptions, FirstBaseline, Justify, TextObject};
        // `area`: where area type goes into the layer, 0 for below the group and 1 for above it, that
        // type, and the optional first frame of its thread, on top of the layer.
        // `held`: how many area type objects are at the bottom of the group. With more than
        // one, the wrap object has 10,000 anchors. `change` gets the group's objects, bottom first.
        // The result: is the wrap object still there?
        let replaced = |area: Option<(usize, TextObject, Option<TextObject>)>, held: usize, change: fn(&mut [Node])| {
            let mut doc = Document::new(100.0, 100.0);
            let mut objects = vec![];
            for _ in 0..held {
                let text = insert_area(&mut doc, 0, Rect::new(42.0, 42.0, 98.0, 58.0));
                objects.push(Node::clone(&doc.remove(text).unwrap()));
            }
            let square = craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 60.0, 60.0));
            objects.push(Node::path(doc.alloc_id(), square, Default::default()));
            let wrap = insert_wrap(&mut doc, Rect::new(40.0, 40.0, 50.0, 50.0), if held > 1 { 10_000 } else { 4 });
            objects.push(Node::clone(&doc.remove(wrap).unwrap()));
            change(&mut objects);
            let group = Node::group(doc.alloc_id(), objects.into_iter().map(Arc::new).collect());
            let id = doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let mut threaded = BTreeSet::new();
            if let Some((index, text, first)) = area {
                let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
                let text = doc.insert(Some(doc.layers[0].id), index, text).unwrap();
                if let Some(first) = first {
                    let first = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(first)));
                    threaded.extend([text, doc.insert(Some(doc.layers[0].id), 2, first).unwrap()]);
                }
            }
            let mut page = Document::new(100.0, 100.0);
            let art = filled_rect(&mut page, Rect::new(51.0, 51.0, 59.0, 59.0), vectorcraft_color::Color::BLACK);
            page.insert(Some(page.layers[0].id), 0, art).unwrap();
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &threaded, &mut BTreeSet::new())
                .map(|_| doc.node(wrap).is_some_and(|n| n.extras().wrap.is_some()))
        };
        let refused = Err("an unread object holds an object that area type wraps around".to_string());
        let area = |frame: Rect, text: &str, options: AreaOptions| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, text, Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(frame) };
            t.area = options;
            t
        };
        // Words that fit every frame here, and more of them than the frames hold.
        let story = "it is as if we go on ".repeat(20);
        let whole = || area(Rect::new(0.0, 0.0, 100.0, 100.0), &story, AreaOptions::default());
        let below = || Some((0, whole(), None));
        assert_eq!(replaced(below(), 0, |_| {}), refused, "type below the group");
        assert_eq!(replaced(Some((1, whole(), None)), 0, |_| {}), Ok(false), "type above the group");
        // The frame ends before the object, whose left edge is at 40 and whose offset is 6.
        let frame = Rect::new(0.0, 0.0, 35.0, 100.0);
        let mut right = area(frame, &story, AreaOptions::default());
        right.para.justify = Justify::Right;
        assert_eq!(replaced(Some((0, right, None)), 0, |_| {}), refused, "type within the offset");
        let options = AreaOptions { first_baseline: FirstBaseline::Fixed, first_baseline_min: 45.0, ..AreaOptions::default() };
        let short = area(frame, "it", options);
        assert_eq!(replaced(Some((0, short, None)), 0, |_| {}), Ok(false), "left-aligned type keeps its place");
        let ending_at = |x: f64, options: AreaOptions| Some((0, area(Rect::new(0.0, 0.0, x, 100.0), &story, options), None));
        assert_eq!(replaced(ending_at(30.0, AreaOptions::default()), 0, |_| {}), Ok(false), "type the object doesn't reach");
        let inset = AreaOptions { inset: 5.0, ..AreaOptions::default() };
        assert_eq!(replaced(ending_at(30.0, inset), 0, |_| {}), Ok(false), "an inset doesn't bring type nearer");
        let inverted = |held: &mut [Node]| held[1].extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 6.0, invert: true });
        assert_eq!(replaced(ending_at(30.0, AreaOptions::default()), 0, inverted), refused, "type kept inside the object");
        // The frame starts 10 points below the object. A first baseline on its top puts the first
        // line's 12-point characters above it.
        let under = |text: &str, first_baseline: FirstBaseline| {
            area(Rect::new(0.0, 60.0, 100.0, 100.0), text, AreaOptions { first_baseline, ..AreaOptions::default() })
        };
        assert_eq!(replaced(Some((0, under(&story, FirstBaseline::Ascent), None)), 0, |_| {}), Ok(false), "a first line inside its frame");
        assert_eq!(replaced(Some((0, under(&story, FirstBaseline::Fixed), None)), 0, |_| {}), refused, "a first line above its frame");
        // The second line's 40-point character is set 1 point below the first baseline.
        let mut tall = under("i\n", FirstBaseline::Ascent);
        tall.runs.push(vectorcraft_doc::TextRun::new("i", vectorcraft_doc::CharStyle { size: 40.0, leading: Some(1.0), ..Default::default() }));
        assert_eq!(replaced(Some((0, tall, None)), 0, |_| {}), refused, "a second line that starts above its frame");
        // Vertical type's first column is at the right edge of its frame, 10 points left of the object.
        let columns = |first_baseline: FirstBaseline| {
            let options = AreaOptions { first_baseline, ..AreaOptions::default() };
            Some((0, TextObject { vertical: true, ..area(Rect::new(0.0, 0.0, 30.0, 100.0), &story, options) }, None))
        };
        assert_eq!(replaced(columns(FirstBaseline::Ascent), 0, |_| {}), Ok(false), "a first column inside its frame");
        assert_eq!(replaced(columns(FirstBaseline::Fixed), 0, |_| {}), refused, "a first column right of its frame");
        let first = |text: &str| area(Rect::new(0.0, 0.0, 30.0, 30.0), text, AreaOptions::default());
        let empty = |first| Some((0, under("", FirstBaseline::Fixed), first));
        assert_eq!(replaced(empty(None), 0, |_| {}), Ok(false), "a frame without type");
        assert_eq!(replaced(empty(Some(first("Wrapped"))), 0, |_| {}), refused, "a frame that type flows into");
        let far = || area(Rect::new(0.0, 80.0, 100.0, 100.0), "", AreaOptions::default());
        assert_eq!(replaced(Some((0, far(), Some(first("Wrapped")))), 0, |_| {}), Ok(false), "a frame that type flows into out of reach");
        let mut spaced = first("Wrapped\nit");
        spaced.para.space_after = -50.0;
        assert_eq!(replaced(Some((0, far(), Some(spaced))), 0, |_| {}), refused, "negative paragraph spacing brings type within reach");
        // The second paragraph's first line has 1-point leading where the paragraph wraps. On one
        // line with the last character it has 100-point leading.
        let mut mixed = first("Wrapped\n");
        mixed.para.space_after = -50.0;
        for (text, leading) in [("it is as if we go on ", 1.0), ("i", 100.0)] {
            mixed.runs.push(vectorcraft_doc::TextRun::new(text, vectorcraft_doc::CharStyle { leading: Some(leading), ..Default::default() }));
        }
        assert_eq!(replaced(Some((0, far(), Some(mixed))), 0, |_| {}), refused, "a first line above the last character's leading");
        // Space before the first paragraph isn't used, the space on both sides of a break adds up, and
        // negative space smaller than the leading moves no line up.
        let many = "it\n".repeat(30);
        for (text, before, after) in [("Wrapped", -50.0, 0.0), ("Wrapped\nit", 50.0, -50.0), (many.as_str(), 0.0, -2.0)] {
            let mut down = first(text);
            (down.para.space_before, down.para.space_after) = (before, after);
            assert_eq!(replaced(Some((0, far(), Some(down))), 0, |_| {}), Ok(false), "paragraphs that only go down: {text:?}");
        }
        assert_eq!(replaced(None, 1, |_| {}), Ok(false), "type that goes with the group");
        // 250 copies of the wrap object's 10,000 anchors are more than `MAX_WRAP_WORK`.
        assert_eq!(replaced(None, 250, |_| {}), Ok(false), "type that goes with the group isn't counted as wrapped");
        assert_eq!(replaced(None, 1, |held| held[0].opacity = 0.0), refused, "type at 0% opacity stays in the group");
        let text_on_top = |held: &mut [Node]| {
            held.swap(0, 2);
            held[2].opacity = 0.0;
        };
        assert_eq!(replaced(None, 1, text_on_top), Ok(false), "type at 0% opacity above the wrap object");
        assert_eq!(replaced(below(), 0, |held| held[1].opacity = 0.0), Ok(true), "a wrap object at 0% opacity stays in the group");
        assert_eq!(replaced(below(), 0, |held| held[1].visible = false), Ok(true), "a hidden object moves no type");
    }

    /// The page art must preserve the clearance of the clipping path for unthreaded lines and
    /// keep the clipping outline when it reaches a threaded frame.
    #[test]
    fn an_unread_wrap_object_is_replaced_by_art_that_reaches_as_far() {
        let square = Rect::new(45.0, 45.0, 55.0, 55.0);
        let square_path = craft_geom::shapes::rectangle(square);
        let painted = |doc: &mut Document, path: &PathData| {
            let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            Node::path(doc.alloc_id(), path.clone(), Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0))
        };
        let clip_group = |doc: &mut Document, clip: Rect, art: Node| {
            let mut path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(clip), Default::default());
            path.set_clipping_path(true);
            Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(path), Arc::new(art)], clip: true })
        };
        // `page_clips` includes the clipping path in the page art. `index` places the area type in
        // the layer. The result reports whether the replacement keeps the wrap options.
        let replaced = |clip: Rect, path: &PathData, page_clips: bool, index: usize, area: Rect, threaded: bool, invert: bool| {
            let mut doc = Document::new(100.0, 100.0);
            let art = painted(&mut doc, path);
            let mut group = clip_group(&mut doc, clip, art);
            let wrap = Some(if invert { vectorcraft_doc::TextWrap { offset: -6.0, invert } } else { vectorcraft_doc::TextWrap::default() });
            group.extras_mut().wrap = wrap;
            let id = doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let text = insert_area(&mut doc, index, area);
            let threaded = if threaded { BTreeSet::from([text]) } else { BTreeSet::new() };
            let mut page = Document::new(100.0, 100.0);
            let art = painted(&mut page, path);
            let art = if page_clips { clip_group(&mut page, clip, art) } else { art };
            page.insert(Some(page.layers[0].id), 0, art).unwrap();
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            // An object that is read keeps its options whatever its new outline is.
            let mut read = doc.clone();
            assert!(replace_objects(&mut read, &frame, &[(id, vec![])], &[], &threaded, &mut BTreeSet::new()).is_ok());
            assert_eq!(read.node(id).and_then(|n| n.extras().wrap), wrap, "an object that is read");
            let result = replace_unread(&mut doc, &frame, &[(id, vec!["placed files".into()])], &[], &threaded, &mut BTreeSet::new())
                .map(|_| doc.node(id).and_then(|n| n.extras().wrap) == wrap);
            (result, doc, text)
        };
        let refused = Err("an unread object holds an object that area type wraps around".to_string());
        let wide = Rect::new(10.0, 10.0, 60.0, 60.0);
        let area = Rect::new(30.0, 20.0, 100.0, 100.0);
        assert_eq!(replaced(wide, &square_path, false, 0, area, false, false).0, refused, "the page has only the smaller art");
        assert_eq!(replaced(wide, &square_path, false, 1, area, false, false).0, Ok(true), "type above the group");
        assert_eq!(replaced(wide, &square_path, true, 0, area, false, false).0, Ok(true), "the page has the clipping path");
        assert_eq!(replaced(square, &square_path, false, 0, area, false, false).0, Ok(true), "the art is as large as the clipping path");

        // The inward offset leaves no room inside the smaller art. Intersecting it with the
        // clipping outline also leaves no room, while the clipping outline alone allows type.
        let clip = Rect::new(5.0, 5.0, 95.0, 95.0);
        assert_eq!(replaced(clip, &square_path, false, 0, area, false, true).0, refused, "the smaller art loses room for inverted wrap");

        let mut triangle = kurbo::BezPath::new();
        triangle.move_to((wide.x0, wide.y0));
        triangle.line_to((wide.x1, wide.y1));
        triangle.line_to((wide.x0, wide.y1));
        triangle.close_path();
        let triangle = PathData::from_bezpath(&triangle);
        assert_eq!(replaced(wide, &triangle, false, 0, area, false, false).0, refused, "type beside the triangle's diagonal");
        assert_eq!(replaced(wide, &triangle, false, 0, area, true, false).0, refused, "the triangle has the clipping path's bounds");
        assert_eq!(replaced(wide, &square_path, false, 0, area, true, false).0, refused, "a threaded frame reaches the omitted clipping path");
        assert_eq!(replaced(wide, &square_path, true, 0, area, true, false).0, Ok(true), "a threaded frame keeps the clipping outline");

        let larger = craft_geom::shapes::rectangle(Rect { x1: square.x1 + 0.5, ..square });
        let beside = Rect::new(40.0, 45.0, 120.0, 100.0);
        assert_eq!(replaced(square, &larger, false, 0, beside, false, false).0, Ok(true), "the art reaches farther toward the type");

        let clip = Rect { x1: 75.0, ..square };
        let area = Rect::new(40.0, 45.0, 54.0, 100.0);
        let (result, doc, text_id) = replaced(clip, &square_path, false, 0, area, false, false);
        assert_eq!(result, Ok(true), "the type meets the shared left edge");
        let mut wraps = false;
        vectorcraft_doc::text::wrap_sources(&doc, |n, sources, shapes| {
            if n.id == text_id
                && let NodeKind::Text(text) = &n.kind
            {
                let lost = sources.into_iter().zip(shapes).collect::<Vec<_>>();
                wraps = wrap_changes_lines(text, &lost, &[], vec![]);
            }
        });
        assert!(wraps, "the lines change without wrap");
    }

    /// A claimed first box lets a second unread object use its own corner box.
    #[test]
    fn second_unread_object_tries_corner_after_first_box_is_claimed() {
        let mut doc = Document::new(100.0, 100.0);
        let first = doc.alloc_id();
        let second = doc.alloc_id();
        for (id, bounds) in [(first, Rect::new(10.0, 10.0, 20.0, 20.0)), (second, Rect::new(12.0, 12.0, 22.0, 22.0))] {
            let node = Node::path(id, craft_geom::shapes::rectangle(bounds), Default::default());
            doc.insert(Some(doc.layers[0].id), doc.layers[0].children().unwrap().len(), node).unwrap();
        }

        let mut page = Document::new(100.0, 100.0);
        for bounds in [Rect::new(14.0, 14.0, 16.0, 16.0), Rect::new(51.0, 51.0, 59.0, 59.0)] {
            let art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            page.insert(Some(page.layers[0].id), page.layers[0].children().unwrap().len(), art).unwrap();
        }
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let unread = [(first, vec!["placed files".into()]), (second, vec!["placed files".into()])];
        let mut one_box_doc = doc.clone();
        let kinds = replace_unread(&mut doc, &frame, &unread, &[(second, Rect::new(50.0, 50.0, 60.0, 60.0))], &BTreeSet::new(), &mut BTreeSet::new())
            .unwrap();
        assert_eq!(kinds, ["placed files (2)"]);
        let first_art = doc.node(first).unwrap().children().unwrap()[0].geometric_bounds();
        let second_art = doc.node(second).unwrap().children().unwrap()[0].geometric_bounds();
        assert_eq!(first_art, Some(Rect::new(14.0, 14.0, 16.0, 16.0)));
        assert_eq!(second_art, Some(Rect::new(51.0, 51.0, 59.0, 59.0)));
        assert_eq!(
            replace_unread(&mut one_box_doc, &frame, &unread, &[], &BTreeSet::new(), &mut BTreeSet::new()).unwrap_err(),
            "one page object matches more than one unread object"
        );
    }

    /// A group with a placed file that the page draws in the file's other box, outside the group, comes in
    /// with that art too. The other box isn't used when the file's own box has page art, when the file is
    /// hidden or clipped, or when the art there is that of a live object or another unread one.
    #[test]
    fn a_group_takes_page_art_from_the_other_box_of_its_placed_file() {
        let (member, own, other) = (Rect::new(10.0, 10.0, 20.0, 20.0), Rect::new(30.0, 10.0, 40.0, 20.0), Rect::new(60.0, 10.0, 70.0, 20.0));
        let overlap = Rect::new(65.0, 10.0, 80.0, 20.0);
        let black = || Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        // `there` gives the bounds of an object near the other box and whether it is read.
        for (what, own_art, hidden, clipped, there, moved) in [
            ("its own box is empty", false, false, false, None, true),
            ("its own box has art", true, false, false, None, false),
            ("a hidden file", false, true, false, None, false),
            ("a clipped file", false, false, true, None, false),
            ("a live object in the other box", false, false, false, Some((other, true)), false),
            ("an unread object in the other box", false, false, false, Some((other, false)), false),
            ("an unread object overlaps the other box without holding its art", false, false, false, Some((overlap, false)), true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.layers[0].id;
            let painted = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(member), black());
            let mut placed = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(own), black());
            placed.visible = !hidden;
            let placed_id = placed.id;
            let mut inner = vec![Arc::new(placed)];
            if clipped {
                let mut clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(own), Appearance::default());
                let NodeKind::Path { clipping, .. } = &mut clip.kind else { panic!("a path: {:?}", clip.kind) };
                *clipping = true;
                inner.insert(0, Arc::new(clip));
            }
            let mut inner = Node::group(doc.alloc_id(), inner);
            let NodeKind::Group { clip, .. } = &mut inner.kind else { panic!("a group: {:?}", inner.kind) };
            *clip = clipped;
            let group = Node::group(doc.alloc_id(), vec![Arc::new(painted), Arc::new(inner)]);
            let group_id = group.id;
            doc.insert(Some(layer), 0, group).unwrap();
            // An object between the group and the other box is not in the way.
            let between = Rect::new(45.0, 10.0, 55.0, 20.0);
            let mut unread = vec![(group_id, vec!["placed files".to_string()])];
            for (bounds, read) in [Some((between, true)), there].into_iter().flatten() {
                let object = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(bounds), black());
                if !read {
                    unread.push((object.id, vec!["placed files".to_string()]));
                }
                doc.insert(Some(layer), 1, object).unwrap();
            }

            let mut page = Document::new(100.0, 100.0);
            let overlap_art = (there == Some((overlap, false))).then_some(Rect::new(72.0, 12.0, 78.0, 18.0));
            for bounds in [Some(member), own_art.then_some(own), Some(between), Some(other), overlap_art].into_iter().flatten() {
                let art = Node::path(page.alloc_id(), craft_geom::shapes::rectangle(bounds), black());
                page.insert(Some(page.layers[0].id), usize::MAX, art).unwrap();
            }
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            replace_unread(&mut doc, &frame, &unread, &[(placed_id, other)], &BTreeSet::new(), &mut BTreeSet::new())
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let mut drawn = vec![];
            doc.node(group_id).unwrap().walk(&mut |n| {
                if matches!(n.kind, NodeKind::Path { clipping: false, .. }) && n.visible {
                    drawn.extend(n.geometric_bounds());
                }
            });
            let expected: Vec<Rect> = [Some(member), own_art.then_some(own), moved.then_some(other)].into_iter().flatten().collect();
            assert_eq!(drawn, expected, "{what}");
        }
    }

    /// The box of the square in [`group_with_file`].
    const SQUARE: Rect = Rect::new(10.0, 10.0, 20.0, 20.0);
    /// The own box of the placed file there.
    const FILE: Rect = Rect::new(30.0, 10.0, 40.0, 20.0);
    /// The other box of that file.
    const ELSEWHERE: Rect = Rect::new(60.0, 10.0, 70.0, 20.0);

    /// Puts a group of a square and a placed file in the first layer of `doc`. → the ids of the group and the file.
    fn group_with_file(doc: &mut Document) -> (NodeId, NodeId) {
        let square = filled_rect(doc, SQUARE, vectorcraft_color::Color::BLACK);
        let file = filled_rect(doc, FILE, vectorcraft_color::Color::BLACK);
        let file_id = file.id;
        let group = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(file)]);
        let group_id = group.id;
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        (group_id, file_id)
    }

    /// A page with a black square on each of `boxes`.
    fn page_of_squares(boxes: &[Rect]) -> Document {
        let mut page = Document::new(100.0, 100.0);
        for bounds in boxes {
            let art = filled_rect(&mut page, *bounds, vectorcraft_color::Color::BLACK);
            page.insert(Some(page.layers[0].id), usize::MAX, art).unwrap();
        }
        page
    }

    /// The boxes of the painted paths in the object `id` of `doc`.
    fn path_boxes(doc: &Document, id: NodeId) -> Vec<Rect> {
        let mut boxes = vec![];
        doc.node(id).unwrap().walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) && (n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()) {
                boxes.extend(n.geometric_bounds());
            }
        });
        boxes
    }

    /// A group doesn't take the page art in the other box of its placed file when that art is a piece of a
    /// live symbol instance, which is inside the box or reaches out of it.
    #[test]
    fn a_group_leaves_the_pieces_of_a_live_instance() {
        let pieces_inside = [Rect::new(60.0, 10.0, 64.0, 20.0), Rect::new(66.0, 10.0, 70.0, 20.0)];
        let pieces_reaching_out = [Rect::new(61.0, 10.0, 69.0, 20.0), Rect::new(80.0, 10.0, 90.0, 20.0)];
        for pieces in [pieces_inside, pieces_reaching_out] {
            let mut doc = Document::new(100.0, 100.0);
            let (group, file) = group_with_file(&mut doc);
            let art = pieces.map(|piece| Arc::new(filled_rect(&mut doc, piece, vectorcraft_color::Color::BLACK)));
            let art = Arc::new(Node::group(doc.alloc_id(), art.to_vec()));
            doc.symbols.push(Symbol { name: "Two".into(), art, dynamic: false });
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Two".into(), xf: Affine::IDENTITY });
            doc.insert(Some(doc.layers[0].id), 1, instance).unwrap();
            let page = page_of_squares(&[SQUARE, pieces[0], pieces[1]]);
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let unread = [(group, vec!["placed files".into()])];
            replace_unread(&mut doc, &frame, &unread, &[(file, ELSEWHERE)], &BTreeSet::new(), &mut BTreeSet::new())
                .unwrap_or_else(|e| panic!("{pieces:?}: {e}"));
            assert_eq!(path_boxes(&doc, group), [SQUARE], "{pieces:?}");
        }
    }

    /// Puts an effect on a live object.
    type PutEffect = fn(&mut Document, Node, vectorcraft_doc::Effect) -> Node;

    const ON_THE_OBJECT: (&str, PutEffect) = ("the object", |_, mut object, effect| {
        object.appearance.effects.push(effect);
        object
    });

    const ON_ITS_FILL: (&str, PutEffect) = ("its fill", |_, mut object, effect| {
        object.appearance.items[0].effects_mut().push(effect);
        object
    });

    const ON_A_GROUP: (&str, PutEffect) = ("a group around it", |doc, object, effect| {
        let mut around = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
        around.appearance.effects.push(effect);
        around
    });

    /// On a second fill of the object, which is hidden.
    const ON_A_HIDDEN_FILL: (&str, PutEffect) = ("a hidden fill", |_, mut object, effect| {
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        fill.visible = false;
        fill.effects.push(effect);
        object.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
        object
    });

    /// What effects draw of a live object is live art, be they on it, on its fill or on a group around it. A group doesn't
    /// take the page art in the other box of its placed file when a live object is moved or copied there, and page art can't
    /// take the place of a group when a live object is moved or copied into the group's own bounds.
    #[test]
    fn a_group_leaves_what_the_effects_of_a_live_object_draw() {
        let far = Rect::new(80.0, 10.0, 90.0, 20.0);
        // Between the group's square and its file, and that place moved out of the group.
        let (between, outside) = (Rect::new(22.0, 12.0, 28.0, 18.0), Rect::new(72.0, 12.0, 78.0, 18.0));
        let moves = [(far, 0, ELSEWHERE), (far, 1, ELSEWHERE), (outside, 0, between)];
        let each = [ON_THE_OBJECT, ON_ITS_FILL, ON_A_GROUP].into_iter().flat_map(|put| moves.map(|moved| (put, moved)));
        // The copies of a fill have one box for all, which reaches out of the group.
        let copied_into_the_group = [ON_THE_OBJECT, ON_A_GROUP].map(|put| (put, (outside, 1, between)));
        for ((on, put), (from, copies, drawn)) in each.chain(copied_into_the_group) {
            let what = format!("effects on {on}, {copies} copies drawn at {drawn:?}");
            let mut doc = Document::new(100.0, 100.0);
            let (group, file) = group_with_file(&mut doc);
            let object = filled_rect(&mut doc, from, vectorcraft_color::Color::BLACK);
            let params = serde_json::json!({"moveH": drawn.x0 - from.x0, "copies": copies});
            let live = put(&mut doc, object, vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            doc.insert(Some(doc.layers[0].id), 1, live).unwrap();
            let squares = [SQUARE, drawn, from];
            let page = page_of_squares(&squares[..2 + copies]);
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let unread = [(group, vec!["placed files".into()])];
            let result = replace_unread(&mut doc, &frame, &unread, &[(file, ELSEWHERE)], &BTreeSet::new(), &mut BTreeSet::new());
            if drawn == between {
                assert_eq!(result, Err("an unread object's bounds also contain live art".to_string()), "{what}");
            } else {
                assert!(result.is_ok(), "{what}: {result:?}");
                assert_eq!(path_boxes(&doc, group), [SQUARE], "{what}");
            }
        }
    }

    /// Each copy that a Transform effect draws has bounds of its own, with room for the object's shadow.
    #[test]
    fn each_copy_of_a_live_object_has_bounds_with_room_for_its_shadow() {
        let mut doc = Document::new(100.0, 100.0);
        let mut object = filled_rect(&mut doc, SQUARE, vectorcraft_color::Color::BLACK);
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        object.appearance.effects.push(effect("stylize.dropShadow", serde_json::json!({"x": 5.0, "y": 0.0, "blur": 0.0})));
        let with_shadow = vectorcraft_render::effect_bounds(&doc.symbol_boxes(), &object).unwrap();
        assert_eq!(with_shadow.x1, SQUARE.x1 + 5.0);
        object.appearance.effects.insert(0, effect("distort.transform", serde_json::json!({"moveH": 30.0, "copies": 2})));
        let mut live = LiveArt::default();
        collect_live(&object, &doc.symbol_boxes(), &BTreeSet::new(), false, false, &mut live);
        let copies = |b: Rect| [30.0, 60.0].map(|x| b + craft_geom::Vec2::new(x, 0.0));
        let [second, third] = copies(SQUARE);
        assert_eq!(live.objects, [second, third, SQUARE]);
        let [second, third] = copies(with_shadow);
        assert_eq!(live.in_pieces, [SQUARE, with_shadow, second, third]);
    }

    /// The live objects share the copies that get bounds of their own. All the places of an object with more copies than are
    /// left have one box, and none of them counts.
    #[test]
    fn the_copies_of_live_objects_past_the_most_have_one_box() {
        let mut doc = Document::new(100.0, 100.0);
        let mut object = filled_rect(&mut doc, SQUARE, vectorcraft_color::Color::BLACK);
        let params = serde_json::json!({"moveH": 30.0, "copies": 2});
        object.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let [second, third] = [30.0, 60.0].map(|x| SQUARE + craft_geom::Vec2::new(x, 0.0));
        let mut live = LiveArt { copies: MAX_COPIES_BOUNDED - 3, ..LiveArt::default() };
        for _ in 0..2 {
            collect_live(&object, &doc.symbol_boxes(), &BTreeSet::new(), false, false, &mut live);
            assert_eq!(live.copies, MAX_COPIES_BOUNDED - 1);
        }
        assert_eq!(live.in_pieces, [SQUARE, SQUARE, second, third, SQUARE, SQUARE.union(third)]);
    }

    /// The boxes of the paths in the group of [`group_with_file`] when it comes in as the art of a page with a square on each
    /// of `squares`. A live object on `from` is over it, with a Transform effect from `put` that copies it 30 points to the
    /// right when the effect `shows`.
    fn boxes_beside_a_copied_object(from: Rect, put: PutEffect, shows: bool, squares: &[Rect]) -> Vec<Rect> {
        let mut doc = Document::new(100.0, 100.0);
        let (group, file) = group_with_file(&mut doc);
        let object = filled_rect(&mut doc, from, vectorcraft_color::Color::BLACK);
        let params = serde_json::json!({"moveH": 30.0, "copies": 1});
        let live = put(&mut doc, object, vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: shows });
        doc.insert(Some(doc.layers[0].id), 1, live).unwrap();
        let page = page_of_squares(squares);
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let unread = [(group, vec!["placed files".into()])];
        replace_unread(&mut doc, &frame, &unread, &[(file, ELSEWHERE)], &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        path_boxes(&doc, group)
    }

    /// A group takes the page art in the other box of its placed file when that box is between a live object and its copy.
    #[test]
    fn a_group_takes_the_art_between_the_copies_of_a_live_object() {
        let from = Rect::new(45.0, 10.0, 55.0, 20.0);
        let squares = [SQUARE, from, ELSEWHERE, Rect::new(75.0, 10.0, 85.0, 20.0)];
        for (on, put) in [ON_THE_OBJECT, ON_A_GROUP] {
            assert_eq!(boxes_beside_a_copied_object(from, put, true, &squares), [SQUARE, ELSEWHERE], "effects on {on}");
        }
    }

    /// A live object whose only effect is hidden, or is on a hidden fill, is no object in pieces: a group takes the page art
    /// in the other box of its placed file when that art lies on the object.
    #[test]
    fn a_hidden_effect_of_a_live_object_draws_nothing() {
        let from = Rect::new(50.0, 5.0, 95.0, 45.0);
        for ((on, put), shows) in [(ON_THE_OBJECT, false), (ON_ITS_FILL, false), (ON_A_HIDDEN_FILL, true)] {
            assert_eq!(boxes_beside_a_copied_object(from, put, shows, &[SQUARE, from, ELSEWHERE]), [SQUARE, ELSEWHERE], "effects on {on}");
        }
    }

    /// The effects of a fill or stroke that paints nothing draw nothing either, and nor does the shadow of an object whose
    /// fills all do, so the object is no object in pieces. It is one where an effect paints without art, and where
    /// something around the object uses the shape of its clear paint.
    #[test]
    fn an_effect_on_paint_that_does_not_show_draws_nothing() {
        use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, Knockout, StrokeLayer};

        fn with_fill(mut object: Node, paint: Paint, opacity: f32, effect: Effect) -> Node {
            let mut fill = FillLayer::new(paint);
            (fill.opacity, fill.effects) = (opacity, vec![effect]);
            object.appearance.items.push(AppearanceItem::Fill(fill));
            object
        }
        fn with_clear_fill(object: Node, effect: Effect) -> Node {
            with_fill(object, Paint::solid(Color::BLACK), 0.0, effect)
        }
        /// `object` with its own fill clear and `effect` on all of it.
        fn cleared(mut object: Node, effect: Effect) -> Node {
            object.appearance.fill_mut().unwrap().opacity = 0.0;
            object.appearance.effects.push(effect);
            object
        }
        fn with_stroke(mut object: Node, paint: Paint, width: f64, brush: Option<&str>, effect: Effect) -> Node {
            let mut stroke = StrokeLayer::new(paint, width);
            (stroke.brush, stroke.effects) = (brush.map(Into::into), vec![effect]);
            object.appearance.items.push(AppearanceItem::Stroke(stroke));
            object
        }
        fn clear_gradient() -> Paint {
            let stops = [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) });
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))))
        }
        fn shadow(effect: Effect) -> Effect {
            Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), ..effect }
        }
        fn white_background(effect: Effect) -> Effect {
            Effect { id: vectorcraft_effects::RASTERIZE.into(), params: serde_json::json!({"background": "white"}), ..effect }
        }
        fn grouped(doc: &mut Document, object: Node, knockout: Knockout) -> Node {
            let mut around = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
            around.knockout = knockout;
            around
        }

        let cases: [(&str, PutEffect, bool); _] = [
            ("a clear fill", |_, object, effect| with_clear_fill(object, effect), false),
            ("a fill without a paint", |_, object, effect| with_fill(object, Paint::None, 1.0, effect), false),
            ("the shadow of a gradient of clear stops", |_, object, effect| with_fill(object, clear_gradient(), 1.0, shadow(effect)), false),
            (
                "the shadow of a stroke of no weight",
                |_, object, effect| with_stroke(object, Paint::solid(Color::BLACK), 0.0, None, shadow(effect)),
                false,
            ),
            ("the shadow of an object with a clear fill alone", |_, object, effect| cleared(object, shadow(effect)), false),
            ("a clear fill in a group", |doc, object, effect| grouped(doc, with_clear_fill(object, effect), Knockout::Neutral), false),
            ("the white behind a clear fill", |_, object, effect| with_clear_fill(object, white_background(effect)), true),
            ("the white behind an object with a clear fill alone", |_, object, effect| cleared(object, white_background(effect)), true),
            (
                "the shadow of a brush in a gradient of clear stops",
                |_, object, effect| with_stroke(object, clear_gradient(), 2.0, Some("Round"), shadow(effect)),
                true,
            ),
            ("a clear fill in a knockout group", |doc, object, effect| grouped(doc, with_clear_fill(object, effect), Knockout::On), true),
            (
                "a clear fill in a group in a knockout group",
                |doc, object, effect| {
                    let inner = grouped(doc, with_clear_fill(object, effect), Knockout::Off);
                    grouped(doc, inner, Knockout::On)
                },
                true,
            ),
            (
                "a clear fill on a knockout page",
                |doc, object, effect| {
                    doc.page_knockout = true;
                    with_clear_fill(object, effect)
                },
                true,
            ),
            (
                "a clear fill in a group with a fill of its own",
                |doc, object, effect| {
                    let mut around = grouped(doc, with_clear_fill(object, effect), Knockout::Neutral);
                    around.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
                    around
                },
                true,
            ),
        ];
        let from = Rect::new(50.0, 5.0, 95.0, 45.0);
        for (what, put, draws) in cases {
            let boxes = |shows| boxes_beside_a_copied_object(from, put, shows, &[SQUARE, from, ELSEWHERE]);
            assert_eq!(boxes(false), [SQUARE, ELSEWHERE], "{what}, the effect hidden");
            let expected: &[Rect] = if draws { &[SQUARE] } else { &[SQUARE, ELSEWHERE] };
            assert_eq!(boxes(true), expected, "{what}");
        }
    }

    /// A group leaves the page art in the other box of its placed file to an unread object that has its own
    /// other box there and no page art in its first one.
    #[test]
    fn a_group_leaves_the_art_of_an_unread_object_drawn_elsewhere() {
        let mut doc = Document::new(100.0, 100.0);
        let (group, file) = group_with_file(&mut doc);
        let alone = filled_rect(&mut doc, Rect::new(80.0, 80.0, 90.0, 90.0), vectorcraft_color::Color::BLACK);
        let alone_id = alone.id;
        doc.insert(Some(doc.layers[0].id), 1, alone).unwrap();
        let page = page_of_squares(&[SQUARE, ELSEWHERE]);
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let unread = [(group, vec!["placed files".into()]), (alone_id, vec!["placed files".into()])];
        let elsewhere = [(file, ELSEWHERE), (alone_id, ELSEWHERE)];
        replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        assert_eq!([path_boxes(&doc, group), path_boxes(&doc, alone_id)], [vec![SQUARE], vec![ELSEWHERE]]);
    }

    /// An unread object that holds no placed file with another box, and can't take the page art in its own box since that art
    /// lacks its opacity, leaves it to a group whose placed file can be drawn there, and takes the art of its other box. One
    /// that fits the art keeps it.
    #[test]
    fn a_group_takes_the_art_in_the_box_of_an_object_that_cant_use_it() {
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        for (opacity, group_last) in [(0.5, false), (0.5, true), (1.0, false), (1.0, true)] {
            let mut doc = Document::new(100.0, 100.0);
            let (group, file) = group_with_file(&mut doc);
            let mut alone = filled_rect(&mut doc, ELSEWHERE, vectorcraft_color::Color::BLACK);
            alone.opacity = opacity;
            let alone_id = alone.id;
            doc.insert(Some(doc.layers[0].id), 1, alone).unwrap();
            let mut page = page_of_squares(&[SQUARE, ELSEWHERE]);
            let mut faded = filled_rect(&mut page, far, vectorcraft_color::Color::BLACK);
            faded.opacity = 0.5;
            page.insert(Some(page.layers[0].id), usize::MAX, faded).unwrap();
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut unread = vec![(group, vec!["placed files".into()]), (alone_id, vec!["placed files".into()])];
            if group_last {
                unread.reverse();
            }
            let elsewhere = [(file, ELSEWHERE), (alone_id, far)];
            replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
            let expected = if opacity < 1.0 { [vec![SQUARE, ELSEWHERE], vec![far]] } else { [vec![SQUARE], vec![ELSEWHERE]] };
            assert_eq!([path_boxes(&doc, group), path_boxes(&doc, alone_id)], expected, "opacity {opacity}, group last: {group_last}");
        }
    }

    /// An unread object that can take the page art neither in its own box nor in one of its other boxes leaves the art in
    /// that other box to a group whose placed file can be drawn there, and takes the art of its third box.
    #[test]
    fn a_group_takes_the_art_in_another_box_that_an_object_cant_use() {
        let own = Rect::new(30.0, 50.0, 40.0, 60.0);
        let far = Rect::new(80.0, 80.0, 90.0, 90.0);
        for group_last in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let (group, file) = group_with_file(&mut doc);
            let mut alone = filled_rect(&mut doc, own, vectorcraft_color::Color::BLACK);
            alone.opacity = 0.5;
            let alone_id = alone.id;
            doc.insert(Some(doc.layers[0].id), 1, alone).unwrap();
            let mut page = page_of_squares(&[SQUARE, own, ELSEWHERE]);
            let mut faded = filled_rect(&mut page, far, vectorcraft_color::Color::BLACK);
            faded.opacity = 0.5;
            page.insert(Some(page.layers[0].id), usize::MAX, faded).unwrap();
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut unread = vec![(group, vec!["placed files".into()]), (alone_id, vec!["placed files".into()])];
            if group_last {
                unread.reverse();
            }
            let elsewhere = [(file, ELSEWHERE), (alone_id, ELSEWHERE), (alone_id, far)];
            replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
            assert_eq!([path_boxes(&doc, group), path_boxes(&doc, alone_id)], [vec![SQUARE, ELSEWHERE], vec![far]], "group last: {group_last}");
        }
    }

    /// The boxes of a second group like that of [`group_with_file`], below it: its square's and its placed file's.
    const SECOND: [Rect; 2] = [Rect::new(10.0, 50.0, 20.0, 60.0), Rect::new(30.0, 50.0, 40.0, 60.0)];

    /// Puts that group over the first object of the first layer of `doc`. → the ids of the group and the file.
    fn second_group_with_file(doc: &mut Document) -> (NodeId, NodeId) {
        let [square, file] = SECOND.map(|b| filled_rect(doc, b, vectorcraft_color::Color::BLACK));
        let file_id = file.id;
        let group = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(file)]);
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), 1, group).unwrap();
        (id, file_id)
    }

    /// Page art in the other boxes of the placed files of two groups comes in with neither. Boxes that don't meet can have
    /// the same art too, as art that reaches a little out of a box is in it.
    #[test]
    fn two_groups_leave_the_art_that_both_their_files_can_have() {
        for (other, shared) in [(ELSEWHERE, ELSEWHERE), (Rect::new(71.0, 10.0, 81.0, 20.0), Rect::new(70.2, 10.0, 70.8, 20.0))] {
            let mut doc = Document::new(100.0, 100.0);
            let (first, first_file) = group_with_file(&mut doc);
            let (second, second_file) = second_group_with_file(&mut doc);
            let page = page_of_squares(&[SQUARE, SECOND[0], shared]);
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let unread = [(first, vec!["placed files".into()]), (second, vec!["placed files".into()])];
            let elsewhere = [(first_file, ELSEWHERE), (second_file, other)];
            replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
            assert_eq!([path_boxes(&doc, first), path_boxes(&doc, second)], [vec![SQUARE], vec![SECOND[0]]], "the other box {other:?}");
        }
    }

    /// When the comparisons run out while the other boxes of the files in groups are worked out, no group has one. A group
    /// whose boxes were found before could take page art that a group after it can use.
    #[test]
    fn no_group_has_other_boxes_when_the_owner_checks_run_out() {
        let mut doc = Document::new(100.0, 100.0);
        let (first, first_file) = group_with_file(&mut doc);
        let (second, second_file) = second_group_with_file(&mut doc);
        let far = Rect::new(80.0, 50.0, 90.0, 60.0);
        let page = page_of_squares(&[SQUARE, SECOND[0], ELSEWHERE, far]);
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let (art, by_x) = page_art(&Frame::alone(&page, pages[0]), &[Affine::IDENTITY]);
        let live = LiveArt::default();
        let stand_ins = MemberArt { doc: &doc, pages: &pages, live: &live, art: &art, by_x: &by_x, owners: &[] };
        let unread = [first, second].map(|id| (id, vec!["placed files".to_string()]));
        let bounds = [Some(SQUARE.union(FILE)), Some(SECOND[0].union(SECOND[1]))];
        let members = HashMap::from([
            (first, vec![MemberBox { id: first_file, own: FILE, other: ELSEWHERE }]),
            (second, vec![MemberBox { id: second_file, own: SECOND[1], other: far }]),
        ]);
        let found = |checks: usize| {
            let (mut left, mut unfit_checks) = (checks, MAX_OWNER_CHECKS);
            (stand_ins.group_boxes(&unread, &bounds, &members, &mut left, &mut unfit_checks), left)
        };
        let (all, left) = found(MAX_OWNER_CHECKS);
        assert_eq!(all, [(first, vec![(first_file, ELSEWHERE)]), (second, vec![(second_file, far)])]);
        let spent = MAX_OWNER_CHECKS - left;
        assert!(spent > 1, "{spent}");
        for checks in 0..=spent {
            assert_eq!(found(checks), (vec![], 0), "{checks} of {spent}");
        }
        assert_eq!(found(spent + 1), (all, 1));
    }

    /// A group whose opacity the page art in the other box of its placed file doesn't have can't take that art, and
    /// leaves it to another group with a placed file that can be drawn there.
    #[test]
    fn a_group_takes_the_art_that_another_group_cant_use() {
        let mut doc = Document::new(100.0, 100.0);
        let (first, first_file) = group_with_file(&mut doc);
        let own = [Rect::new(10.0, 50.0, 20.0, 60.0), Rect::new(30.0, 50.0, 40.0, 60.0)];
        let [square, file] = own.map(|b| filled_rect(&mut doc, b, vectorcraft_color::Color::BLACK));
        let second_file = file.id;
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(file)]);
        group.opacity = 0.5;
        let second = group.id;
        doc.insert(Some(doc.layers[0].id), 1, group).unwrap();
        let mut page = page_of_squares(&[SQUARE, ELSEWHERE]);
        let mut faded = filled_rect(&mut page, own[0], vectorcraft_color::Color::BLACK);
        faded.opacity = 0.5;
        page.insert(Some(page.layers[0].id), usize::MAX, faded).unwrap();
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let unread = [(first, vec!["placed files".into()]), (second, vec!["placed files".into()])];
        let elsewhere = [(first_file, ELSEWHERE), (second_file, ELSEWHERE)];
        replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        assert_eq!([path_boxes(&doc, first), path_boxes(&doc, second)], [vec![SQUARE, ELSEWHERE], vec![own[0]]]);
    }

    /// A group can't take page art that depends on a faded group reaching out of its placed file's other box, and
    /// leaves it to a group whose file has a box around the faded group. It also does when it has a second file whose
    /// box is around the faded group but holds a part of another faded group too, so that box can't be used either.
    #[test]
    fn a_group_leaves_art_in_a_faded_page_group_to_the_group_that_can_take_all_of_it() {
        let rect = |x0, x1| Rect::new(x0, 70.0, x1, 80.0);
        let (around, part, wide) = (rect(50.0, 72.0), rect(60.0, 70.0), rect(50.0, 80.0));
        let faded = [[rect(52.0, 58.0), part], [rect(74.0, 78.0), rect(90.0, 95.0)]];
        let own = [Rect::new(10.0, 50.0, 20.0, 60.0), Rect::new(30.0, 50.0, 40.0, 60.0), Rect::new(50.0, 50.0, 60.0, 60.0)];
        for others in [&[part][..], &[wide, part]] {
            let mut doc = Document::new(100.0, 100.0);
            let (first, first_file) = group_with_file(&mut doc);
            let members: Vec<Node> = own.iter().take(1 + others.len()).map(|b| filled_rect(&mut doc, *b, vectorcraft_color::Color::BLACK)).collect();
            let mut elsewhere = vec![(first_file, around)];
            elsewhere.extend(members.iter().skip(1).map(|file| file.id).zip(others.iter().copied()));
            let group = Node::group(doc.alloc_id(), members.into_iter().map(Arc::new).collect());
            let second = group.id;
            doc.insert(Some(doc.layers[0].id), 1, group).unwrap();
            let mut page = page_of_squares(&[SQUARE, own[0]]);
            for boxes in faded {
                let art = boxes.map(|b| Arc::new(filled_rect(&mut page, b, vectorcraft_color::Color::BLACK)));
                let mut art = Node::group(page.alloc_id(), art.to_vec());
                art.opacity = 0.5;
                page.insert(Some(page.layers[0].id), usize::MAX, art).unwrap();
            }
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let unread = [(first, vec!["placed files".into()]), (second, vec!["placed files".into()])];
            replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
            let taken = [path_boxes(&doc, first), path_boxes(&doc, second)];
            assert_eq!(taken, [vec![SQUARE, faded[0][0], part], vec![own[0]]], "{others:?}");
        }
    }

    /// The other box of a placed file whose art lacks its group's opacity is left out, but kept when there are no
    /// checks left to find that out.
    #[test]
    fn a_group_keeps_its_files_other_box_when_fit_checks_run_out() {
        let mut doc = Document::new(100.0, 100.0);
        let square = Rect::new(10.0, 50.0, 20.0, 60.0);
        let file_box = Rect::new(30.0, 50.0, 40.0, 60.0);
        let [square_node, file] = [square, file_box].map(|bounds| filled_rect(&mut doc, bounds, vectorcraft_color::Color::BLACK));
        let file_id = file.id;
        let members = [MemberBox { id: file_id, own: file_box, other: ELSEWHERE }];
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(square_node), Arc::new(file)]);
        group.opacity = 0.5;
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

        let mut page = page_of_squares(&[SQUARE, ELSEWHERE]);
        let mut faded = filled_rect(&mut page, square, vectorcraft_color::Color::BLACK);
        faded.opacity = 0.5;
        page.insert(Some(page.layers[0].id), usize::MAX, faded).unwrap();
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let frame = Frame::alone(&page, pages[0]);
        let (art, by_x) = page_art(&frame, &[Affine::IDENTITY]);
        let live = LiveArt::default();
        let stand_ins = MemberArt { doc: &doc, pages: &pages, live: &live, art: &art, by_x: &by_x, owners: &[] };
        let bounds = Rect::new(10.0, 50.0, 40.0, 60.0);
        let mut checks_left = MAX_OWNER_CHECKS;
        let mut unfit_checks_left = MAX_OWNER_CHECKS;
        assert_eq!(stand_ins.boxes(id, bounds, &members, &mut checks_left, &mut unfit_checks_left), [(file_id, ELSEWHERE); 0]);
        unfit_checks_left = 0;
        assert_eq!(stand_ins.boxes(id, bounds, &members, &mut checks_left, &mut unfit_checks_left), [(file_id, ELSEWHERE)]);
    }

    /// Each piece of page art looked at for an unread object's own box takes one of the checks. When they run out, the
    /// boxes that the objects can use aren't known, which isn't the same as no art in their own boxes. An object without
    /// another box takes none.
    #[test]
    fn finding_the_boxes_of_unread_objects_spends_the_checks_for_page_art() {
        let mut ids = Document::new(100.0, 100.0);
        let [first, second, single] = [ids.alloc_id(), ids.alloc_id(), ids.alloc_id()];
        // Two pieces in the width of the first object's box, both below it, and one in the second object's box.
        let below = [50.0, 70.0].map(|y| Rect::new(10.0, y, 20.0, y + 10.0));
        let page = page_of_squares(&[below[0], below[1], FILE]);
        let (art, by_x) = page_art(&Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0)), &[Affine::IDENTITY]);
        let unread = [first, second, single].map(|id| (id, vec!["placed files".to_string()]));
        let bounds = [Some(SQUARE), Some(FILE), Some(below[0])];
        let elsewhere = [(first, ELSEWHERE), (second, ELSEWHERE)];
        let all = vec![(first, SQUARE), (second, FILE), (single, below[0]), (first, ELSEWHERE)];
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let live = LiveArt::default();
        let page_boxes = MemberArt { doc: &ids, pages: &pages, live: &live, art: &art, by_x: &by_x, owners: &[] };
        // Each of them holds placed files.
        let members: HashMap<NodeId, Vec<MemberBox>> = [first, second, single].map(|id| (id, vec![])).into();
        for (mut checks, owners, left) in [(5, Some(all.clone()), 2), (3, Some(all), 0), (2, None, 0), (1, None, 0)] {
            let (given, mut unfit_checks) = (checks, MAX_OWNER_CHECKS);
            let found = page_boxes.art_owners(&unread, &bounds, &elsewhere, &members, &mut checks, &mut unfit_checks);
            assert_eq!(found, owners, "{given} checks");
            assert_eq!(checks, left, "{given} checks");
        }
    }

    /// An object that holds no placed files takes one of the checks for each live object and each piece of page art in the
    /// width of its box. When they run out, whether the art there fits the object isn't known.
    #[test]
    fn finding_if_page_art_fits_an_object_alone_spends_the_checks() {
        let doc = Document::new(100.0, 100.0);
        // A piece of page art and a live object are below the box, which has a piece of its own.
        let below = Rect::new(30.0, 50.0, 40.0, 60.0);
        let page = page_of_squares(&[below, FILE]);
        let pages = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let (art, by_x) = page_art(&Frame::alone(&page, pages[0]), &[Affine::IDENTITY]);
        let live = LiveArt { objects: vec![below], ..LiveArt::default() };
        let page_boxes = MemberArt { doc: &doc, pages: &pages, live: &live, art: &art, by_x: &by_x, owners: &[] };
        let object = Node::group(NodeId(7), vec![]);
        let found = [4, 3, 2, 0].map(|checks| {
            let (mut left, mut unfit_checks) = (checks, MAX_OWNER_CHECKS);
            (page_boxes.fits_alone(&object, FILE, &mut left, &mut unfit_checks), left)
        });
        assert_eq!(found, [(Some(true), 1), (Some(true), 0), (None, 0), (None, 0)]);
    }

    /// A group of two placed files without page art in its own box takes the art of their other boxes only when
    /// the page has art for both.
    #[test]
    fn a_group_of_files_alone_takes_the_art_of_all_of_them_or_none() {
        let boxes = [ELSEWHERE, Rect::new(80.0, 10.0, 90.0, 20.0)];
        for drawn in [1, 2] {
            let mut doc = Document::new(100.0, 100.0);
            let files = [SQUARE, FILE].map(|b| filled_rect(&mut doc, b, vectorcraft_color::Color::BLACK));
            let elsewhere = [(files[0].id, boxes[0]), (files[1].id, boxes[1])];
            let group = Node::group(doc.alloc_id(), files.map(Arc::new).into());
            let id = group.id;
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let page = page_of_squares(&boxes[..drawn]);
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let unread = [(id, vec!["placed files".into()])];
            let result = replace_unread(&mut doc, &frame, &unread, &elsewhere, &BTreeSet::new(), &mut BTreeSet::new());
            assert_eq!(result.is_ok(), drawn == 2, "{drawn} drawn: {result:?}");
            let expected = if drawn == 2 { boxes } else { [SQUARE, FILE] };
            assert_eq!(path_boxes(&doc, id), expected, "{drawn} drawn");
        }
    }

    /// A group is replaced by the page art in its own bounds when the art in the other box of its placed file
    /// depends on a group that reaches out of that box.
    #[test]
    fn a_group_is_replaced_from_its_own_bounds_when_the_other_box_cant_be_used() {
        let mut doc = Document::new(100.0, 100.0);
        let (group, file) = group_with_file(&mut doc);
        let mut page = page_of_squares(&[SQUARE]);
        let faded = [ELSEWHERE, Rect::new(80.0, 10.0, 90.0, 20.0)];
        let faded = faded.map(|bounds| Arc::new(filled_rect(&mut page, bounds, vectorcraft_color::Color::BLACK)));
        let mut faded = Node::group(page.alloc_id(), faded.to_vec());
        faded.opacity = 0.5;
        page.insert(Some(page.layers[0].id), usize::MAX, faded).unwrap();
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let unread = [(group, vec!["placed files".into()])];
        replace_unread(&mut doc, &frame, &unread, &[(file, ELSEWHERE)], &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        assert_eq!(path_boxes(&doc, group), [SQUARE]);
    }

    /// The page art in the other box of a group's placed file is all copied when the file is drawn there or
    /// when that box is empty. It isn't when the file's own box has art too, nor when a live object is there.
    #[test]
    fn page_art_that_a_group_leaves_in_the_other_box_of_its_file_is_found() {
        for (what, drawn, live, left) in [
            ("drawn in its own box", vec![SQUARE, FILE], false, false),
            ("drawn in the other box", vec![SQUARE, ELSEWHERE], false, false),
            ("art in both boxes", vec![SQUARE, FILE, ELSEWHERE], false, true),
            ("a live object in the other box", vec![SQUARE, ELSEWHERE], true, true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let (group, file) = group_with_file(&mut doc);
            if live {
                let object = filled_rect(&mut doc, ELSEWHERE, vectorcraft_color::Color::BLACK);
                doc.insert(Some(doc.layers[0].id), 1, object).unwrap();
            }
            let page = page_of_squares(&drawn);
            let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut copied = BTreeSet::new();
            let unread = [(group, vec!["placed files".into()])];
            replace_unread(&mut doc, &frame, &unread, &[(file, ELSEWHERE)], &BTreeSet::new(), &mut copied).unwrap_or_else(|e| panic!("{what}: {e}"));
            let boards = &doc.artboards;
            assert_eq!(leaves_page_art(&frame, &[ELSEWHERE], boards, &copied, MAX_OWNER_CHECKS), left, "{what}");
            assert!(!leaves_page_art(&frame, &[], boards, &copied, 0), "{what}");
            // Without comparisons left, art that starts in the width of the box counts as art that stays.
            let near = drawn.contains(&ELSEWHERE);
            assert_eq!(leaves_page_art(&frame, &[ELSEWHERE], boards, &copied, 0), near, "{what}");
            // The page doesn't show what is on an artboard that reaches past it.
            let mut wide = boards.clone();
            wide[0].rect = Rect::new(0.0, 0.0, 200.0, 100.0);
            let past = [Rect::new(150.0, 10.0, 160.0, 20.0)];
            assert!(leaves_page_art(&frame, &past, &wide, &copied, MAX_OWNER_CHECKS), "{what}");
            assert!(!leaves_page_art(&frame, &past, boards, &copied, MAX_OWNER_CHECKS), "{what}");
        }
    }

    /// The searches for the page art of a placed file count each piece that starts in the width of a box, also
    /// one above or below it, and each live object there. A file whose searches take more than are left has no
    /// other box.
    #[test]
    fn a_files_page_art_searches_past_the_owner_checks_find_no_box() {
        let at = |x: f64, y: f64| Rect::new(x, y, x + 10.0, y + 10.0);
        // Two pieces are below the file's own box, and one is in its other box.
        let page = page_of_squares(&[SQUARE, at(30.0, 40.0), at(30.0, 60.0), ELSEWHERE]);
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let (art, by_x) = page_art(&frame, &[Affine::IDENTITY]);
        // One live object is below the other box.
        let live = LiveArt { objects: vec![at(60.0, 80.0)], ..LiveArt::default() };
        let file = NodeId(7);
        let members = [MemberBox { id: file, own: FILE, other: ELSEWHERE }];
        let found = [5, 4, 3, 2].map(|checks| {
            let mut left = checks;
            (with_member_art(SQUARE.union(FILE), &members, (&art, &by_x), &live, &mut left).len(), left)
        });
        assert_eq!(found, [(1, 1), (1, 0), (0, 0), (0, 0)]);
    }

    /// Each box, each page object that starts in the width of the area, and each comparison of one in the area
    /// with a box near it counts. Page objects don't count without a box near the area. A box that takes more
    /// than are left isn't free.
    #[test]
    fn a_box_past_the_owner_checks_isnt_free() {
        let page = page_of_squares(&[ELSEWHERE]);
        let node = Arc::clone(&page.layers[0].children().unwrap()[0]);
        let art = [PageArt { node, bounds: ELSEWHERE, page: 0, end: 1, stateful_ancestor: false }];
        let owners = [SQUARE, Rect::new(65.0, 10.0, 80.0, 20.0)];
        let free = [5, 4, 3, 2, 1].map(|checks| {
            let mut left = checks;
            (is_free(ELSEWHERE, owners.into_iter(), &art, &[0], &mut left), left)
        });
        assert_eq!(free, [(true, 1), (true, 0), (false, 0), (false, 0), (false, 0)]);
        // The page object is above this area, and takes one check there.
        let below = Rect::new(60.0, 30.0, 70.0, 40.0);
        let mut left = 2;
        assert!(is_free(below, std::iter::once(below), &art, &[0], &mut left));
        assert_eq!(left, 0);
        let mut left = 1;
        assert!(is_free(ELSEWHERE, std::iter::once(SQUARE), &art, &[0], &mut left), "no box is near");
    }

    /// Where the layers have text slots, the page's type in the other box of a group's placed file can be a
    /// slot's: the box isn't used and the type stays for the slots. A placed file that isn't in a group keeps
    /// its other box, and so does any file where there are no slots.
    #[test]
    fn page_type_that_can_be_a_slots_stays_out_of_a_group() {
        let mut doc = Document::new(100.0, 100.0);
        let (group, file) = group_with_file(&mut doc);
        let page = page_of_squares(&[SQUARE, ELSEWHERE]);
        let frame = Frame::alone(&page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let page_type = Arc::clone(&page.layers[0].children().unwrap()[1]);
        let unread = [(group, vec!["placed files".to_string()])];
        for (slots, taken) in [(true, 0), (false, 1)] {
            let mut shown = vec![vec![Arc::clone(&page_type)]];
            let elsewhere = boxes_without_slot_type(vec![(file, ELSEWHERE), (group, ELSEWHERE)], &unread, slots, &shown);
            assert_eq!(elsewhere.contains(&(file, ELSEWHERE)), !slots);
            assert!(elsewhere.contains(&(group, ELSEWHERE)), "{slots}");
            let elsewhere = boxes_without_slot_type(vec![(file, ELSEWHERE)], &unread, slots, &shown);
            assert_eq!(take_unread_type(&doc, Some(&frame), &unread, &elsewhere, &mut shown).len(), taken, "{slots}");
            assert_eq!(shown.len(), 1 - taken, "{slots}");
        }
    }

    /// Only the page's type in the page art that replaces an unread object is taken out of the
    /// page's type for the text objects: type in the object's other box, which isn't used, stays.
    #[test]
    fn only_page_type_in_the_chosen_box_is_taken_for_an_unread_object() {
        let mut doc = Document::new(100.0, 100.0);
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Default::default()))
            .unwrap();
        let mut page = Document::new(100.0, 100.0);
        let mut nodes = vec![];
        for bounds in [Rect::new(12.0, 12.0, 18.0, 18.0), Rect::new(52.0, 52.0, 58.0, 58.0)] {
            let art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                vectorcraft_doc::Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::None,
                    0.0,
                ),
            );
            nodes.push(Arc::new(art.clone()));
            page.insert(Some(page.layers[0].id), page.layers[0].children().unwrap().len(), art).unwrap();
        }
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let frame = Frame::alone(&page, rect);
        let unread = [(id, vec!["placed files".into()])];
        let mut shown: Vec<Vec<Arc<Node>>> = nodes.iter().map(|n| vec![Arc::clone(n)]).collect();
        let taken = take_unread_type(&doc, Some(&frame), &unread, &[(id, Rect::new(50.0, 50.0, 60.0, 60.0))], &mut shown);
        assert_eq!(taken.iter().flatten().map(|n| n.id).collect::<Vec<_>>(), [nodes[0].id]);
        assert_eq!(shown.iter().flatten().map(|n| n.id).collect::<Vec<_>>(), [nodes[1].id]);
        let mut copied = BTreeSet::new();
        replace_unread(&mut doc, &frame, &unread, &[], &BTreeSet::new(), &mut copied).unwrap();
        assert!(copied.contains(&nodes[0].id) && !copied.contains(&nodes[1].id));
    }

    /// A rectangle on `rect` filled with `color`, with an id of `doc`'s.
    fn filled_rect(doc: &mut Document, rect: Rect, color: vectorcraft_color::Color) -> Node {
        let paint = vectorcraft_color::Paint::solid(color);
        Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(rect),
            vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0),
        )
    }

    /// A spot ink of the page's art takes the place of a default swatch, and not of another swatch of
    /// its name, which the layers' art may link to: the ink then comes in with a number.
    #[test]
    fn page_art_replaces_only_a_default_swatch_of_its_ink() {
        use vectorcraft_color::{Color, Paint, Swatch};
        let ink = |color| Swatch { name: "Red".into(), paint: Paint::solid(color), global: true, spot: true };
        let (theirs, own) = (ink(Color::cmyk(0.0, 1.0, 0.5, 0.0)), ink(Color::cmyk(0.0, 1.0, 1.0, 0.2)));
        let mut page = Document::new(100.0, 100.0);
        *page.swatch_mut("Red").unwrap() = theirs.clone();
        let mut node = filled_rect(&mut page, Rect::new(0.0, 0.0, 9.0, 9.0), Color::BLACK);
        node.appearance.set_fill(Paint::Solid { color: Color::cmyk(0.0, 1.0, 0.5, 0.0), swatch: Some("Red".into()), tint: 1.0 });

        let mut doc = Document::new(100.0, 100.0);
        let mut resources = PageResources::new(&page);
        assert_eq!(copy_page_resources(&mut doc, &mut resources, &[&node]), Ok(()));
        assert_eq!(doc.swatch("Red"), Some(&theirs));
        assert!(resources.names.inks.is_empty(), "{:?}", resources.names.inks);

        *doc.swatch_mut("Red").unwrap() = own.clone();
        let mut resources = PageResources::new(&page);
        assert_eq!(copy_page_resources(&mut doc, &mut resources, &[&node]), Ok(()));
        assert_eq!(doc.swatch("Red"), Some(&own));
        assert_eq!(resources.names.inks.get("Red").map(String::as_str), Some("Red 2"));
        assert_eq!(doc.swatch("Red 2").map(|s| (&s.paint, s.spot)), Some((&theirs.paint, true)));
    }

    #[test]
    fn exported_art_does_not_weigh_zero_opacity_editable_text() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 20.0), "Fixture", vectorcraft_doc::CharStyle::default());
        let mut node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        node.name = Some(format!("{MADE}Hidden by opacity"));
        node.opacity = 0.0;
        let id = doc.insert(Some(layer), 0, node).unwrap();

        let mut found = vec![];
        unmark(&mut doc.layers, true, true, true, &mut found);
        assert!(found.is_empty(), "the EPS page cannot contain zero-opacity editable text");
        assert_eq!(doc.node(id).unwrap().name.as_deref(), Some("Hidden by opacity"));
    }

    #[test]
    fn exported_art_does_not_weigh_editable_text_in_a_zero_opacity_container() {
        let mut doc = Document::new(100.0, 100.0);
        let marked = |doc: &mut Document, parent: NodeId, name: &str| {
            let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 20.0), "Fixture", vectorcraft_doc::CharStyle::default());
            let mut node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            node.name = Some(format!("{MADE}{name}"));
            doc.insert(Some(parent), 0, node).unwrap()
        };
        let mut layer = Node::layer(doc.alloc_id(), "Clear", vectorcraft_doc::LayerColor::Preset(0));
        layer.opacity = 0.0;
        let layer = doc.insert(None, usize::MAX, layer).unwrap();
        let in_layer = marked(&mut doc, layer, "In a clear layer");
        let mut group = Node::group(doc.alloc_id(), vec![]);
        group.opacity = 0.0;
        let first = doc.layers[0].id;
        let group = doc.insert(Some(first), 0, group).unwrap();
        let in_group = marked(&mut doc, group, "In a clear group");
        let drawn = marked(&mut doc, first, "Drawn");

        let mut found = vec![];
        unmark(&mut doc.layers, true, true, true, &mut found);
        assert_eq!(found.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [drawn], "only the text the EPS page draws is weighed");
        for (id, name) in [(in_layer, "In a clear layer"), (in_group, "In a clear group"), (drawn, "Drawn")] {
            assert_eq!(doc.node(id).unwrap().name.as_deref(), Some(name));
        }
    }

    /// A live envelope as [`drawn_or_trusted`] takes it: its id, what takes its place again, its note.
    type Envelope = (NodeId, Vec<Node>, &'static str);

    /// The layers `doc` with a black rectangle on each of `lives` standing in for a live envelope of
    /// type, its drawn art a black rectangle on the matching one of `arts`: the layers, and the
    /// envelopes as [`drawn_or_trusted`] takes them.
    fn stand_ins(lives: &[Rect], arts: &[Rect]) -> (Document, Vec<Envelope>) {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut drawn = vec![];
        for (live, art) in lives.iter().zip(arts) {
            let n = filled_rect(&mut doc, *live, vectorcraft_color::Color::BLACK);
            let id = n.id;
            doc.insert(Some(layer), 0, n).unwrap();
            let art = filled_rect(&mut doc, *art, vectorcraft_color::Color::BLACK);
            drawn.push((id, vec![art], ai::ENVELOPE_TYPE_DRAWN));
        }
        (doc, drawn)
    }

    /// Where an envelope of type the page holds back lies inside another one it holds back, the outer one gets
    /// its drawn art back, which is the inner one's too, and so does one beside them. An inner one whose
    /// outer envelope stays live gets its own.
    #[test]
    fn an_envelope_of_type_inside_another_goes_with_its_drawn_art() {
        let black = vectorcraft_color::Color::BLACK;
        let at = |x: f64| Rect::new(x, 10.0, x + 20.0, 30.0);
        for outer_held in [true, false] {
            // The envelope beside the others.
            let (mut doc, mut drawn) = stand_ins(&[at(60.0)], &[at(64.0)]);
            let layer = doc.layers[0].id;
            let inner = filled_rect(&mut doc, at(10.0), black);
            let inner_id = inner.id;
            let outer = doc.alloc_id();
            doc.insert(Some(layer), 0, Node::group(outer, vec![Arc::new(inner)])).unwrap();
            for id in [outer, inner_id] {
                let art = filled_rect(&mut doc, at(14.0), black);
                drawn.push((id, vec![art], ai::ENVELOPE_TYPE_DRAWN));
            }
            let held = drawn.iter().map(|(id, ..)| *id).filter(|id| outer_held || *id != outer).collect();
            assert!(type_drawn(&mut doc, &drawn, &held), "drawn art is put back, outer held: {outer_held}");
            let there = |id: NodeId| doc.node(id).is_some();
            let art = |i: usize| there(drawn[i].1[0].id);
            assert_eq!((there(drawn[0].0), art(0)), (false, true), "the one beside them, outer held: {outer_held}");
            assert_eq!((there(outer), art(1)), (!outer_held, outer_held), "the outer one, held: {outer_held}");
            assert_eq!((there(inner_id), art(2)), (false, !outer_held), "the inner one, outer held: {outer_held}");
        }
    }

    /// The page holds an envelope of type against layers that don't draw as it only where the
    /// layers with the envelope differ from the page where it or its drawn art inks: not where the
    /// page draws other art that the layers don't have.
    #[test]
    fn the_page_holds_back_only_envelopes_of_type_where_it_differs_from_them() {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut page = Document::new(100.0, 100.0);
        let layer = page.layers[0].id;
        // The first two envelopes' drawn art, and a square the layers don't have.
        for r in [Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0), Rect::new(10.0, 60.0, 30.0, 80.0)] {
            let n = filled_rect(&mut page, r, vectorcraft_color::Color::BLACK);
            page.insert(Some(layer), 0, n).unwrap();
        }
        // Live where its drawn art is; moved off its drawn art; and where the page draws nothing.
        let (doc, drawn) = stand_ins(
            &[Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(66.0, 10.0, 86.0, 30.0), Rect::new(60.0, 60.0, 80.0, 80.0)],
            &[Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0), Rect::new(60.0, 60.0, 80.0, 80.0)],
        );
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        assert!(compare(&frame, &mut view, &doc, false).is_err());
        assert_eq!(held_back(&frame, &mut view, &doc, &drawn, false), BTreeSet::from([drawn[1].0, drawn[2].0]));
        // Only envelopes of type are weighed.
        let other: Vec<_> = drawn.iter().map(|(id, art, _)| (*id, art.clone(), ai::ENVELOPE_DRAWN)).collect();
        assert!(held_back(&frame, &mut view, &doc, &other, false).is_empty());
    }

    /// The envelopes of type that stay live may together differ from the page where they ink in no
    /// more than half of what the page check allows: the next one past that is held back, though
    /// on its own it would stay.
    #[test]
    fn envelopes_of_type_stay_live_within_half_of_what_the_page_check_allows() {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let halves = [Rect::new(0.0, 0.0, 100.0, 25.0), Rect::new(0.0, 25.0, 100.0, 50.0)];
        let mut page = Document::new(100.0, 100.0);
        let layer = page.layers[0].id;
        for r in halves {
            let n = filled_rect(&mut page, r, vectorcraft_color::Color::BLACK);
            page.insert(Some(layer), 0, n).unwrap();
        }
        // White lines two pixels high over each, 6 points apart: 8% of what each inks differs, 2% of
        // the page, and none of it with all its neighbors.
        for (i, y) in [3.0, 9.0, 15.0, 21.0, 28.0, 34.0, 40.0, 46.0].into_iter().enumerate() {
            let n = filled_rect(&mut page, Rect::new(0.0, y, 100.0, y + 0.5), vectorcraft_color::Color::WHITE);
            page.insert(Some(layer), halves.len() + i, n).unwrap();
        }
        let (doc, drawn) = stand_ins(&halves, &halves);
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        assert_eq!(held_back(&frame, &mut view, &doc, &drawn, false), BTreeSet::from([drawn[1].0]));
        assert!(held_back(&frame, &mut view, &doc, &drawn[1..], false).is_empty());
    }

    /// A page of 100 points with a black rectangle on each of `rects`, and its frame (`whole`: the
    /// page holds all the art that prints).
    fn black_page(rects: &[Rect]) -> Document {
        let mut page = Document::new(100.0, 100.0);
        let layer = page.layers[0].id;
        for r in rects {
            let n = filled_rect(&mut page, *r, vectorcraft_color::Color::BLACK);
            page.insert(Some(layer), 0, n).unwrap();
        }
        page
    }

    /// The frame of `page`, its 100-point square (`whole`: the page holds all the art that prints).
    fn frame_of(page: &Document, whole: bool) -> Frame<'_> {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        Frame { whole, ..Frame::alone(page, rect) }
    }

    /// An envelope of type is held back where the layers with it differ from the page in more of
    /// the pixels it and its drawn art ink than its own check allows against its drawn art, though
    /// that is far less of the page than the page check allows.
    #[test]
    fn an_envelope_of_type_differing_in_more_of_its_pixels_than_its_check_allows_is_held_back() {
        // Half a point off its drawn art, which the page draws: 22% of the pixels they ink differ,
        // a tenth of a percent of the page, and none with all their neighbors.
        let page = black_page(&[Rect::new(30.5, 10.0, 34.5, 20.0)]);
        let (doc, drawn) = stand_ins(&[Rect::new(30.0, 10.0, 34.0, 20.0)], &[Rect::new(30.5, 10.0, 34.5, 20.0)]);
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        assert_eq!(held_back(&frame, &mut view, &doc, &drawn, false), BTreeSet::from([drawn[0].0]));
    }

    /// An envelope of type that the layers don't draw where it is and as itself is held back though
    /// it draws as the page, wherever it lies: one that a clip group or a clipping sublayer clips, an
    /// opacity mask masks, or that a group with an appearance of its own, another envelope, a repeat
    /// or a blend holds. Drawn on its own, it would be weighed on pixels a clip hides, or elsewhere
    /// than it draws, and what holds it can draw it onto the page from off it. One in a plain group
    /// is weighed, and one off the page in a plain group stays live.
    #[test]
    fn envelopes_of_type_the_layers_dont_draw_in_place_are_held_back() {
        let at = |i: usize| {
            let (x, y) = if i < 4 { (5.0 + 20.0 * i as f64, 5.0) } else { (5.0 + 20.0 * (i - 4) as f64, 30.0) };
            Rect::new(x, y, x + 15.0, y + 15.0)
        };
        let off = [Rect::new(120.0, 5.0, 135.0, 20.0), Rect::new(140.0, 5.0, 155.0, 20.0)];
        let page = black_page(&(0..8).map(at).collect::<Vec<_>>());
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut drawn = vec![];
        let mut stand_in = |doc: &mut Document, r: Rect| {
            let n = filled_rect(doc, r, vectorcraft_color::Color::BLACK);
            drawn.push((n.id, vec![filled_rect(doc, r, vectorcraft_color::Color::BLACK)], ai::ENVELOPE_TYPE_DRAWN));
            Arc::new(n)
        };
        let group = |doc: &mut Document, children: Vec<Arc<Node>>, clip: bool| Node::new(doc.alloc_id(), NodeKind::Group { children, clip });
        let fill = vectorcraft_doc::Appearance {
            items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(
                vectorcraft_color::Color::BLACK,
            )))],
            ..Default::default()
        };
        let mut objects = vec![];
        // 0: in a plain group.
        let n = stand_in(&mut doc, at(0));
        objects.push(group(&mut doc, vec![n], false));
        // 1: in a clip group.
        let n = stand_in(&mut doc, at(1));
        let mut clip = filled_rect(&mut doc, at(1).inflate(2.0, 2.0), vectorcraft_color::Color::BLACK);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        objects.push(group(&mut doc, vec![Arc::new(clip), n], true));
        // 2: in another envelope.
        let n = stand_in(&mut doc, at(2));
        let r = at(2);
        let points = vec![kurbo::Point::new(r.x0, r.y0), kurbo::Point::new(r.x1, r.y0), kurbo::Point::new(r.x0, r.y1), kurbo::Point::new(r.x1, r.y1)];
        let kind = Box::new(vectorcraft_doc::live::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] });
        let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
        objects.push(Node::new(
            doc.alloc_id(),
            NodeKind::Envelope { content: vec![n], kind, fidelity: 50.0, editing: false, options, frame: Box::default() },
        ));
        // 3: in a group with an appearance of its own.
        let n = stand_in(&mut doc, at(3));
        let mut styled = group(&mut doc, vec![n], false);
        styled.appearance = fill.clone().into();
        objects.push(styled);
        // 4: in a group with an opacity mask.
        let n = stand_in(&mut doc, at(4));
        let mut masked = group(&mut doc, vec![n], false);
        let mask = filled_rect(&mut doc, at(4).inflate(2.0, 2.0), vectorcraft_color::Color::WHITE);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        objects.push(masked);
        // 5: in a clipping sublayer.
        let n = stand_in(&mut doc, at(5));
        let mut clip = filled_rect(&mut doc, at(5).inflate(2.0, 2.0), vectorcraft_color::Color::BLACK);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let mut sublayer = Node::layer(doc.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
        if let NodeKind::Layer { clip: c, children, .. } = &mut sublayer.kind {
            (*c, *children) = (true, vec![Arc::new(clip), n]);
        }
        objects.push(sublayer);
        // 6: in a repeat; 7: in a blend.
        let n = stand_in(&mut doc, at(6));
        objects.push(Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![n], 0.0, 0.0))));
        let n = stand_in(&mut doc, at(7));
        objects.push(Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![n], spec: Box::default() }));
        // 8: off the page in a group with an appearance of its own (an effect could draw it onto the
        // page); 9: off the page in a plain group.
        let n = stand_in(&mut doc, off[0]);
        let mut styled = group(&mut doc, vec![n], false);
        styled.appearance = fill.into();
        objects.push(styled);
        let n = stand_in(&mut doc, off[1]);
        objects.push(group(&mut doc, vec![n], false));
        for n in objects {
            doc.insert(Some(layer), 0, n).unwrap();
        }
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        let held = held_back(&frame, &mut view, &doc, &drawn, false);
        assert_eq!(held, drawn[1..9].iter().map(|(id, ..)| *id).collect::<BTreeSet<_>>());
    }

    /// On a page that holds all the art that prints, which the page check also compares past the
    /// page, an envelope of type reaching past the page, or lying off it, is held back; on another
    /// page, the part on the page is weighed, and one off it stays live.
    #[test]
    fn on_a_page_that_holds_all_the_art_an_envelope_of_type_past_it_is_held_back() {
        let on = Rect::new(10.0, 10.0, 30.0, 30.0);
        let across = Rect::new(90.0, 40.0, 110.0, 60.0);
        let off = Rect::new(120.0, 10.0, 140.0, 30.0);
        let page = black_page(&[on, Rect::new(90.0, 40.0, 100.0, 60.0)]);
        let (doc, drawn) = stand_ins(&[on, across, off], &[on, across, off]);
        for (whole, held) in [(true, BTreeSet::from([drawn[1].0, drawn[2].0])), (false, BTreeSet::new())] {
            let frame = frame_of(&page, whole);
            let mut view = PageView::new(&frame);
            assert_eq!(held_back(&frame, &mut view, &doc, &drawn, false), held, "whole: {whole}");
        }
        // On the page by its box, past it by what it draws: a Transform effect of its own draws a
        // copy of it 100 points to the right, off the page.
        let page = black_page(&[on]);
        let (mut doc, drawn) = stand_ins(&[on], &[on]);
        let effect =
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 100, "copies": 1}), visible: true };
        doc.node_mut(drawn[0].0).unwrap().appearance.effects.push(effect);
        for (whole, held) in [(true, BTreeSet::from([drawn[0].0])), (false, BTreeSet::new())] {
            let frame = frame_of(&page, whole);
            let mut view = PageView::new(&frame);
            assert_eq!(held_back(&frame, &mut view, &doc, &drawn, false), held, "drawn past the page, whole: {whole}");
        }
    }

    /// Where the objects that draw differently from the page are to come in as its art and the
    /// envelopes of type the page doesn't hold stay live, but one of those holds the difference in
    /// its box (an object whose type shows isn't replaced), every envelope of type gets its drawn art
    /// back and that is tried again: the layers are still used.
    #[test]
    fn objects_come_in_as_the_page_art_with_every_envelope_of_type_put_back_where_a_live_one_holds_a_difference() {
        let (a, b, dot, other) = (
            Rect::new(10.0, 10.0, 20.0, 20.0),
            Rect::new(40.0, 10.0, 50.0, 20.0),
            Rect::new(27.0, 12.0, 33.0, 18.0),
            Rect::new(70.0, 70.0, 90.0, 90.0),
        );
        // The page draws a dot in the gap between the two rectangles of the envelope's stand-in.
        let page = black_page(&[a, b, dot, other]);
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let square = filled_rect(&mut doc, other, vectorcraft_color::Color::BLACK);
        doc.insert(Some(layer), 0, square).unwrap();
        // The stand-in holds shown type with no words, which draws nothing; its drawn art is the two
        // rectangles.
        let style = vectorcraft_doc::CharStyle::default();
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(kurbo::Point::new(12.0, 18.0), "", style))));
        let parts = vec![
            Arc::new(filled_rect(&mut doc, a, vectorcraft_color::Color::BLACK)),
            Arc::new(filled_rect(&mut doc, b, vectorcraft_color::Color::BLACK)),
        ];
        let mut children = parts.clone();
        children.push(Arc::new(text));
        let live = Node::new(doc.alloc_id(), NodeKind::Group { children, clip: false });
        let id = live.id;
        doc.insert(Some(layer), 0, live).unwrap();
        let art = Node::new(doc.alloc_id(), NodeKind::Group { children: parts, clip: false });
        let drawn: Vec<Envelope> = vec![(id, vec![art], ai::ENVELOPE_TYPE_DRAWN)];
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        assert!(compare(&frame, &mut view, &doc, false).is_err());
        let layers = Placements { doc: &doc, unseen: 0, other: None, placed: &[], drawn: &drawn, places: &[(id, 0)] };
        let mut free = None;
        let found = keep_differing_typed(&frame, &mut view, &layers, &BTreeSet::new(), &[], false, &mut free);
        assert_eq!(free, Some(vec![0]), "the page doesn't hold the envelope");
        let Some((kept, _, notes, typed)) = found else { panic!("the layers aren't used") };
        assert!(typed, "the envelope got its drawn art back");
        assert!(kept.node(id).is_none());
        assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
    }

    /// A page that draws a dot in the gap between two rectangles, and layers that have the two
    /// rectangles in a group and, on a layer "Over" of its own, a larger square at the dot. With the
    /// ids of that layer and that square.
    fn page_with_a_dot_under_a_square() -> (Document, Document, NodeId, NodeId) {
        let black = vectorcraft_color::Color::BLACK;
        let (a, b, dot, other) = (
            Rect::new(10.0, 10.0, 20.0, 20.0),
            Rect::new(40.0, 10.0, 50.0, 20.0),
            Rect::new(27.0, 12.0, 33.0, 18.0),
            Rect::new(70.0, 70.0, 90.0, 90.0),
        );
        let page = black_page(&[a, b, dot, other]);
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let square = filled_rect(&mut doc, other, black);
        doc.insert(Some(layer), 0, square).unwrap();
        let children = vec![Arc::new(filled_rect(&mut doc, a, black)), Arc::new(filled_rect(&mut doc, b, black))];
        let group = Node::group(doc.alloc_id(), children);
        doc.insert(Some(layer), 0, group).unwrap();
        let over = Node::layer(doc.alloc_id(), "Over", vectorcraft_doc::LayerColor::Preset(0));
        let over = doc.insert(None, usize::MAX, over).unwrap();
        let square = filled_rect(&mut doc, dot.inflate(3.0, 3.0), black);
        let square = doc.insert(Some(over), 0, square).unwrap();
        (page, doc, over, square)
    }

    /// An object in a layer at 0% opacity draws nothing: a difference in its box is the visible
    /// object's around it, which comes in as the page's art.
    #[test]
    fn objects_in_a_zero_opacity_layer_are_not_replaced_by_the_page_art() {
        let (page, mut doc, clear, unseen) = page_with_a_dot_under_a_square();
        doc.node_mut(clear).unwrap().opacity = 0.0;

        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        assert!(compare(&frame, &mut view, &doc, false).is_err());
        let Some((kept, notes)) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false) else {
            panic!("the group comes in as the page's art");
        };
        assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY) && !n.contains("Over")), "{notes:?}");
        assert_eq!(kept.node(unseen), doc.node(unseen), "the object that draws nothing stays as it was");
    }

    /// Four squares on a page of 100 points.
    const FOUR: [Rect; 4] =
        [Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0), Rect::new(10.0, 60.0, 30.0, 80.0), Rect::new(60.0, 60.0, 80.0, 80.0)];

    /// Layers that have [`FOUR`], painted in `colors`, with their ids.
    fn four_squares(colors: [vectorcraft_color::Color; 4]) -> (Document, [NodeId; 4]) {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        doc.node_mut(layer).unwrap().name = Some("Art".into());
        let mut ids = [layer; 4];
        for ((id, rect), color) in ids.iter_mut().zip(FOUR).zip(colors) {
            let n = filled_rect(&mut doc, rect, color);
            *id = n.id;
            doc.insert(Some(layer), 0, n).unwrap();
        }
        (doc, ids)
    }

    /// In data that doesn't say which objects are hidden, an object that the page leaves out stays as
    /// it is and is noted, beside one that comes in as the page's art. One with a text wrap isn't
    /// kept so, and in data that says what is hidden the page's art can't replace it.
    #[test]
    fn an_object_the_page_leaves_out_stays_where_the_data_does_not_say_what_is_hidden() {
        let (black, gray) = (vectorcraft_color::Color::BLACK, vectorcraft_color::Color::rgb(0.5, 0.5, 0.5));
        let page = black_page(&FOUR[1..]);
        let shown = format!("{SHOWN_NOT_ON_PAGE}: Art (1)");
        let replaced = format!("{DREW_DIFFERENTLY}: Art (1)");
        for (second, wrapped, says_hidden, want) in [
            (black, false, false, Some(vec![shown.clone()])),
            (gray, false, false, Some(vec![replaced, shown])),
            (black, true, false, None),
            (black, false, true, None),
        ] {
            let (mut doc, [extra, second_id, ..]) = four_squares([black, second, black, black]);
            if wrapped {
                doc.node_mut(extra).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 2.0, invert: false });
            }
            let frame = Frame { says_hidden, ..frame_of(&page, false) };
            let mut view = PageView::new(&frame);
            assert!(compare(&frame, &mut view, &doc, false).is_err());
            let found = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false);
            let what = format!("wrapped {wrapped}, says hidden {says_hidden}");
            assert_eq!(found.is_some(), want.is_some(), "{what}");
            let Some((kept, notes)) = found else { continue };
            let notes: Vec<String> = notes.into_iter().filter(|n| n.starts_with(DREW_DIFFERENTLY) || n.starts_with(SHOWN_NOT_ON_PAGE)).collect();
            assert_eq!(Some(notes), want, "{what}");
            assert_eq!(kept.node(extra), doc.node(extra), "{what}: the object the page leaves out stays as it was");
            assert_eq!(kept.node(second_id) == doc.node(second_id), second == black, "{what}: only a square of another color is replaced");
        }
    }

    /// Tests how a shared difference patch is assigned when two touching squares or their background differ.
    #[test]
    fn a_difference_across_two_objects_is_of_both() {
        let squares = [Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(30.0, 10.0, 50.0, 30.0)];
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut objects = vec![];
        for rect in squares {
            let n = filled_rect(&mut doc, rect, vectorcraft_color::Color::BLACK);
            objects.push((String::new(), n.id, rect));
            doc.insert(Some(layer), 0, n).unwrap();
        }
        let targets: BTreeSet<NodeId> = objects.iter().map(|(_, id, _)| *id).collect();
        for (drawn, left_out) in [(&squares[..], BTreeSet::new()), (&squares[..0], targets.clone())] {
            let page = black_page(drawn);
            let mut view = PageView::new(&frame_of(&page, false));
            assert_eq!(left_out_of_page(&doc, &mut view, &objects, &targets, false), left_out, "{drawn:?}");
        }
        // Both omitted squares stay editable when their difference is one patch.
        let drawn = [FOUR[2], FOUR[3]];
        for rect in drawn {
            let n = filled_rect(&mut doc, rect, vectorcraft_color::Color::BLACK);
            objects.push((String::new(), n.id, rect));
            doc.insert(Some(layer), 0, n).unwrap();
        }
        let page = black_page(&drawn);
        for says_hidden in [false, true] {
            let frame = Frame { says_hidden, ..frame_of(&page, false) };
            let mut view = PageView::new(&frame);
            let kept = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false);
            assert_eq!(kept.is_none(), says_hidden);
            if let Some((kept, notes)) = kept {
                assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE) && n.ends_with("(2)")), "{notes:?}");
                assert_eq!(targets.iter().filter(|id| kept.node(**id) == doc.node(**id)).count(), 2);
            }
        }

        let gray = vectorcraft_color::Color::rgb(0.5, 0.5, 0.5);
        let background = Rect::new(5.0, 5.0, 55.0, 35.0);
        let n = filled_rect(&mut doc, background, gray);
        let background_id = n.id;
        objects.push((String::new(), background_id, background));
        doc.insert(Some(layer), 0, n).unwrap();

        // The same background on both sides leaves the squares as the only difference.
        let mut omitted_page = page;
        let n = filled_rect(&mut omitted_page, background, gray);
        omitted_page.insert(Some(omitted_page.layers[0].id), 0, n).unwrap();
        let frame = Frame { says_hidden: false, ..frame_of(&omitted_page, false) };
        let mut view = PageView::new(&frame);
        let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE) && n.ends_with("(2)")), "{notes:?}");
        assert_eq!(objects.iter().filter(|(_, id, _)| kept.node(*id) == doc.node(*id)).count(), 5);

        // A changed background is the replacement target when the page draws both squares.
        let mut changed_page = black_page(&[squares[0], squares[1], drawn[0], drawn[1]]);
        // A gray that the comparison tells from the bare page too: it takes 0.9 for white, which
        // looks as if the page left the background out.
        let n = filled_rect(&mut changed_page, background, vectorcraft_color::Color::rgb(0.75, 0.75, 0.75));
        changed_page.insert(Some(changed_page.layers[0].id), 0, n).unwrap();
        let frame = Frame { says_hidden: false, ..frame_of(&changed_page, false) };
        let mut view = PageView::new(&frame);
        let (_, regions) = view.solid_regions_on_every_page(&doc, false).unwrap();
        let [region] = regions.as_slice() else { panic!("the background difference forms one patch") };
        assert!(squares.iter().all(|bounds| inside(*bounds, *region)));
        assert_eq!(differing_objects(&doc, &frame, &mut view, &objects, &regions, false), Some((BTreeSet::from([background_id]), BTreeSet::new())));
    }

    /// An object that the page leaves out stays live beside a smaller one over it that both draw,
    /// though the document has only the two.
    #[test]
    fn an_omitted_rectangle_and_its_unchanged_overlap_stay_live() {
        let small = Rect::new(21.0, 16.0, 32.0, 24.0);
        let page = black_page(&[small]);
        let doc = black_page(&[FOUR[0], small]);
        let frame = Frame { says_hidden: false, ..frame_of(&page, false) };
        let mut view = PageView::new(&frame);
        let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        assert_eq!(kept.layers, doc.layers);
        assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE) && n.ends_with("(1)")), "{notes:?}");
    }

    /// Of two touching objects, the page leaves one out and draws the other in another color: the
    /// first stays live and shown, and the second comes in as the page's art.
    #[test]
    fn a_shared_patch_can_hold_an_omitted_object_and_a_replacement() {
        let (black, gray) = (vectorcraft_color::Color::BLACK, vectorcraft_color::Color::rgb(0.5, 0.5, 0.5));
        let (mut doc, [omitted, changed, ..]) = four_squares([black, gray, black, black]);
        doc.node_mut(omitted).unwrap().transform(Affine::translate((30.0, 0.0)), false);
        let page = black_page(&FOUR[1..]);
        let frame = Frame { says_hidden: false, ..frame_of(&page, false) };
        let mut view = PageView::new(&frame);
        let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        assert_eq!(kept.node(omitted), doc.node(omitted));
        assert_ne!(kept.node(changed), doc.node(changed));
        assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
        assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE)), "{notes:?}");
    }

    /// An object that the page leaves out around a smaller one that both draw stays live and shown.
    #[test]
    fn a_ring_patch_can_belong_to_an_omitted_holder() {
        let page = black_page(&[FOUR[0].inflate(-5.0, -5.0), FOUR[2], FOUR[3]]);
        let mut doc = page.clone();
        let large = filled_rect(&mut doc, FOUR[0], vectorcraft_color::Color::BLACK);
        let omitted = doc.insert(Some(doc.layers[0].id), 0, large).unwrap();
        let frame = Frame { says_hidden: false, ..frame_of(&page, false) };
        let mut view = PageView::new(&frame);
        let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        assert_eq!(kept.node(omitted), doc.node(omitted));
        assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE)), "{notes:?}");
    }

    /// On a large page a comparison pixel is some points wide, so the patch of two touching squares
    /// that the page leaves out is smaller than the two: both are still found in it.
    #[test]
    fn a_patch_can_find_an_inner_object_on_a_large_page() {
        let black = vectorcraft_color::Color::BLACK;
        let mut page = Document::new(2000.0, 2000.0);
        let layer = page.layers[0].id;
        for rect in [Rect::new(200.0, 1000.0, 400.0, 1200.0), Rect::new(1000.0, 1000.0, 1200.0, 1200.0)] {
            let n = filled_rect(&mut page, rect, black);
            page.insert(Some(layer), 0, n).unwrap();
        }
        let mut doc = page.clone();
        let omitted = [Rect::new(200.0, 200.0, 400.0, 400.0), Rect::new(400.0, 200.0, 600.0, 400.0)].map(|rect| {
            let n = filled_rect(&mut doc, rect, black);
            doc.insert(Some(layer), 0, n).unwrap()
        });
        let frame = Frame { says_hidden: false, ..Frame::alone(&page, Rect::new(0.0, 0.0, 2000.0, 2000.0)) };
        let mut view = PageView::new(&frame);
        let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap();
        assert!(omitted.iter().all(|id| kept.node(*id) == doc.node(*id)));
        assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE) && n.ends_with("(2)")), "{notes:?}");
    }

    /// A background of another color comes in as the page's art though more objects than are weighed
    /// at a time reach out of it, and those stay as they are.
    #[test]
    fn a_changed_background_is_replaced_under_many_unchanged_tabs() {
        let gray = |level| vectorcraft_color::Color::rgb(level, level, level);
        let background = Rect::new(8.0, 20.0, 92.0, 80.0);
        for count in [MAX_DIFFERING, MAX_DIFFERING + 1] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.layers[0].id;
            let n = filled_rect(&mut doc, background, gray(0.9));
            let background_id = doc.insert(Some(layer), 0, n).unwrap();
            let mut tabs = vec![];
            for i in 0..count {
                let (x, y) = (10.0 + 2.4 * (i / 2) as f64, if i % 2 == 0 { 14.0 } else { 68.0 });
                let n = filled_rect(&mut doc, Rect::new(x, y, x + 1.2, y + 18.0), vectorcraft_color::Color::BLACK);
                tabs.push(doc.insert(Some(layer), i + 1, n).unwrap());
            }
            let mut page = doc.clone();
            let n = filled_rect(&mut page, background, gray(0.5));
            page.node_mut(background_id).unwrap().appearance = n.appearance;
            let frame = Frame { says_hidden: false, ..frame_of(&page, false) };
            let mut view = PageView::new(&frame);
            let (kept, notes) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false)
                .unwrap_or_else(|| panic!("{count} tabs: the background comes in as the page's art"));
            assert_ne!(kept.node(background_id), doc.node(background_id), "{count} tabs");
            assert_eq!(tabs.iter().filter(|id| kept.node(**id) == doc.node(**id)).count(), count);
            assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY) && n.ends_with("(1)")), "{notes:?}");
            assert!(!notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE)), "{notes:?}");
        }
    }

    /// A difference counts against its smallest holder and objects of the same bounds or smaller, not
    /// against a larger object around the holder or over a part of a thin one.
    #[test]
    fn a_difference_counts_against_objects_no_larger_than_its_holder() {
        let square = Rect::new(40.0, 40.0, 60.0, 60.0);
        let line = Rect::new(0.0, 0.0, 100.0, 0.5);
        for (bounds, holder, counts) in [
            (square, None, true),
            (square, Some(square), true),
            (square.inflate(0.4, 0.4), Some(square), true),
            (square.inflate(-5.0, -5.0), Some(square), true),
            (Rect::new(0.0, 0.0, 100.0, 100.0), Some(square), false),
            (Rect::new(10.0, -0.9, 60.0, 1.4), Some(line), false),
        ] {
            assert_eq!(counts_against(bounds, holder), counts, "{bounds:?} with {holder:?}");
        }
    }

    /// Of objects with the same bounds (or a fraction of a point larger or smaller), those that the
    /// page leaves out stay live and shown, whether the page draws the others or none.
    #[test]
    fn an_omitted_object_over_others_of_its_bounds_stays_live() {
        let gray = |level| vectorcraft_color::Color::rgb(level, level, level);
        for (drawn, omitted, larger) in [(1, 1, 0.0), (2, 1, 0.0), (0, 2, 0.0), (1, 1, 0.4), (1, 1, -0.4), (0, 2, 0.4)] {
            let mut doc = black_page(&FOUR[1..]);
            let layer = doc.layers[0].id;
            for i in 0..drawn {
                let n = filled_rect(&mut doc, FOUR[0], gray(0.5 + 0.2 * i as f32));
                doc.insert(Some(layer), 3 + i, n).unwrap();
            }
            let page = doc.clone();
            for i in 0..omitted {
                let by = larger * (i + 1) as f64;
                let n = filled_rect(&mut doc, FOUR[0].inflate(by, by), vectorcraft_color::Color::BLACK);
                doc.insert(Some(layer), 3 + drawn + i, n).unwrap();
            }
            let what = format!("{drawn} drawn, {omitted} left out, {larger} larger");
            let frame = Frame { says_hidden: false, ..frame_of(&page, false) };
            let mut view = PageView::new(&frame);
            let (kept, notes) =
                keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false).unwrap_or_else(|| panic!("{what}: the layers stay live"));
            assert_eq!(kept.layers, doc.layers, "{what}");
            let count = format!("({omitted})");
            assert!(notes.iter().any(|n| n.starts_with(SHOWN_NOT_ON_PAGE) && n.ends_with(&count)), "{what}: {notes:?}");
        }
    }

    /// Live art is measured by the art it draws, a symbol instance's by its symbol's.
    #[test]
    fn a_live_symbol_instance_is_measured_by_its_symbols_art() {
        let mut doc = Document::new(100.0, 100.0);
        let art = filled_rect(&mut doc, Rect::new(-2.0, -1.0, 2.0, 1.0), vectorcraft_color::Color::BLACK);
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::translate((20.0, 30.0)) });
        let mut live = LiveArt::default();
        collect_live(&instance, &doc.symbol_boxes(), &BTreeSet::new(), false, false, &mut live);
        assert_eq!(live.objects, [Rect::new(18.0, 29.0, 22.0, 31.0)]);
        assert_eq!(live.in_pieces, [Rect::new(18.0, 29.0, 22.0, 31.0)]);
    }

    /// A symbol instance that draws differently from the page comes in as the page's art within the
    /// box of its symbol's art, and the rest stays.
    #[test]
    fn a_symbol_instance_that_draws_differently_comes_in_as_the_page_art() {
        let (black, gray) = (vectorcraft_color::Color::BLACK, vectorcraft_color::Color::rgb(0.5, 0.5, 0.5));
        let page = black_page(&FOUR);
        let (mut doc, [first, rest @ ..]) = four_squares([black; 4]);
        let art = filled_rect(&mut doc, Rect::new(-10.0, -10.0, 10.0, 10.0), gray);
        doc.symbols.push(Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
        let xf = Affine::translate(FOUR[0].center().to_vec2());
        *doc.node_mut(first).unwrap() = Node::new(first, NodeKind::SymbolInstance { symbol: "Box".into(), xf });
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        let Some((kept, notes)) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false) else {
            panic!("the instance comes in as the page's art");
        };
        assert!(notes.contains(&format!("{DREW_DIFFERENTLY}: Art (1)")), "{notes:?}");
        assert!(matches!(kept.node(first).unwrap().kind, NodeKind::Group { .. }));
        for id in rest {
            assert_eq!(kept.node(id), doc.node(id));
        }
    }

    /// A group that holds type is replaced by the page's art where the type is hidden, as an
    /// envelope's source type is, and the type stays in it. It isn't where the type shows.
    #[test]
    fn a_group_with_hidden_type_comes_in_as_the_page_art_and_keeps_the_type() {
        for shown in [false, true] {
            let (page, mut doc, over, _) = page_with_a_dot_under_a_square();
            doc.node_mut(over).unwrap().visible = false;
            let group = doc.layers[0].children().unwrap().iter().find(|c| matches!(c.kind, NodeKind::Group { .. })).unwrap().id;
            // Shown type with no words draws nothing.
            let words = if shown { "" } else { "A" };
            let style = vectorcraft_doc::CharStyle::default();
            let text = vectorcraft_doc::TextObject::point(kurbo::Point::new(12.0, 18.0), words, style);
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            text.visible = shown;
            doc.insert(Some(group), 0, text.clone()).unwrap();
            let frame = frame_of(&page, false);
            let mut view = PageView::new(&frame);
            let found = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false);
            if shown {
                assert!(found.is_none(), "a group with shown type isn't replaced");
                continue;
            }
            let Some((kept, notes)) = found else { panic!("the group comes in as the page's art") };
            assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
            assert_eq!(kept.node(text.id), Some(&text), "the hidden type stays");
        }
    }

    /// The same for an object the page leaves out for another reason: hidden, at 0% opacity itself,
    /// a guide, or on a hidden layer, a template layer (its Print setting on too) or, unless the page
    /// draws those, another layer that doesn't print. On a page that draws the layers that don't
    /// print, the object on one is the one that differs.
    #[test]
    fn objects_the_page_leaves_out_are_not_replaced_by_its_art() {
        fn set_layer(doc: &mut Document, layer: NodeId, as_template: bool, prints: bool) {
            let NodeKind::Layer { template, printable, .. } = &mut doc.node_mut(layer).unwrap().kind else { panic!("the fixture must be a layer") };
            (*template, *printable) = (as_template, prints);
        }
        fn set_guide(doc: &mut Document, object: NodeId) {
            let NodeKind::Path { guide, .. } = &mut doc.node_mut(object).unwrap().kind else { panic!("the fixture must be a path") };
            *guide = true;
        }
        type Change = fn(&mut Document, NodeId, NodeId);
        let left_out: [(&str, Change, &[bool]); 7] = [
            ("hidden object", |doc, _, object| doc.node_mut(object).unwrap().visible = false, &[false, true]),
            ("clear object", |doc, _, object| doc.node_mut(object).unwrap().opacity = 0.0, &[false, true]),
            ("guide", |doc, _, object| set_guide(doc, object), &[false, true]),
            ("hidden layer", |doc, layer, _| doc.node_mut(layer).unwrap().visible = false, &[false, true]),
            ("template layer", |doc, layer, _| set_layer(doc, layer, true, false), &[false, true]),
            ("template layer set to print", |doc, layer, _| set_layer(doc, layer, true, true), &[false, true]),
            ("layer that doesn't print", |doc, layer, _| set_layer(doc, layer, false, false), &[false]),
        ];
        for (what, change, pages) in left_out {
            for non_printing in pages.iter().copied() {
                let (page, mut doc, layer, object) = page_with_a_dot_under_a_square();
                change(&mut doc, layer, object);
                let frame = Frame { non_printing, ..frame_of(&page, false) };
                let mut view = PageView::new(&frame);
                let Some((kept, notes)) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false) else {
                    panic!("{what} ({non_printing}): the group comes in as the page's art");
                };
                assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY) && !n.contains("Over")), "{what} ({non_printing}): {notes:?}");
                assert_eq!(kept.node(object), doc.node(object), "{what} ({non_printing}): the object stays as it was");
            }
        }

        let (page, mut doc, layer, object) = page_with_a_dot_under_a_square();
        set_layer(&mut doc, layer, false, false);
        let frame = Frame { non_printing: true, ..frame_of(&page, false) };
        let mut view = PageView::new(&frame);
        let Some((kept, notes)) = keep_differing(&doc, &frame, &mut view, &BTreeSet::new(), &[], false) else {
            panic!("the object on the layer that doesn't print comes in as the page's art");
        };
        assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY) && n.ends_with(": Over (1)")), "{notes:?}");
        assert_ne!(kept.node(object), doc.node(object));
    }

    /// A group on a layer that doesn't print, replaced by the art of a page that draws the layer,
    /// keeps what the page leaves out of it: a guide under that art, a template layer between the
    /// group's objects under it too, an object at 0% opacity over it, and so a hidden object in a
    /// locked group, locked. When the group clips, that art stays clipped, in a clipping group under
    /// the page's art and one over it.
    #[test]
    fn a_group_replaced_by_the_page_art_keeps_what_the_page_leaves_out() {
        let black = vectorcraft_color::Color::BLACK;
        for clips in [false, true] {
            let (page, mut doc, over, _) = page_with_a_dot_under_a_square();
            doc.node_mut(over).unwrap().visible = false;
            let first = doc.layers[0].id;
            let NodeKind::Layer { printable, children, .. } = &mut doc.node_mut(first).unwrap().kind else { panic!("the fixture must be a layer") };
            *printable = false;
            let group = children.iter().find(|c| matches!(c.kind, NodeKind::Group { .. })).unwrap().id;
            let small = Rect::new(12.0, 12.0, 16.0, 16.0);
            let [mut guide, traced, mut clear, mut hidden] = std::array::from_fn(|_| filled_rect(&mut doc, small, black));
            let mut tracing = Node::layer(doc.alloc_id(), "Tracing", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { template, children, .. } = &mut tracing.kind else { panic!("the fixture must be a layer") };
            (*template, *children) = (true, vec![Arc::new(traced)]);
            let mut clip = filled_rect(&mut doc, Rect::new(10.0, 10.0, 50.0, 20.0), black);
            let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("the fixture must be a path") };
            *is_guide = true;
            clear.opacity = 0.0;
            hidden.visible = false;
            clip.visible = false;
            clip.set_clipping_path(true);
            let left_out = [guide.clone(), tracing.clone(), clear.clone(), Node { locked: true, ..hidden.clone() }];
            let (clip_id, nested) = (clip.id, doc.alloc_id());
            let NodeKind::Group { children, clip: group_clips } = &mut doc.node_mut(group).unwrap().kind else {
                panic!("the fixture must be a group")
            };
            let last = children.pop().unwrap();
            children.insert(0, Arc::new(guide));
            let nested = Node { locked: true, ..Node::group(nested, vec![last, Arc::new(hidden)]) };
            children.extend([tracing, clear, nested].map(Arc::new));
            if clips {
                *group_clips = true;
                children.insert(0, Arc::new(clip));
            }

            let frame = Frame { non_printing: true, ..frame_of(&page, false) };
            let mut copied = BTreeSet::new();
            replace_unread(&mut doc, &frame, &[(group, vec![])], &[], &BTreeSet::new(), &mut copied).unwrap();
            for n in &left_out {
                assert_eq!(doc.node(n.id), Some(n), "clips {clips}: what the page leaves out stays as it was");
            }
            assert!(doc.node(clip_id).is_none(), "clips {clips}: the clipping path stays as copies with ids of their own");
            let children = doc.node(group).unwrap().children().unwrap();
            let ids = left_out.each_ref().map(|n| n.id);
            if clips {
                // Between the two groups: the page's two rectangles and its dot.
                assert_eq!(children.len(), 5, "the art the page leaves out is in two clipping groups: {children:?}");
                assert_eq!(held_ids(&children[0]), ids[..2], "under the page's art");
                assert_eq!(held_ids(&children[4]), ids[2..], "over the page's art");
                assert!(children[0].clips() && children[4].clips(), "both groups clip: {children:?}");
            } else {
                let places = ids.map(|id| children.iter().position(|c| c.id == id));
                // Between them: the page's two rectangles and its dot.
                assert_eq!(places, [Some(0), Some(1), Some(5), Some(6)], "{children:?}");
            }
        }
    }

    /// An object that the page leaves out of an unread group doesn't stretch the box its page art is looked for
    /// in: art beside the group stays apart from it. This holds in a nested clipping group too, whose clipping
    /// path draws nothing. Visible art stretches the box, including a clipping path's paint or Crop Marks.
    /// A group's own Crop Marks use the bounds of hidden members, even when all its members are hidden.
    #[test]
    fn hidden_art_of_an_unread_group_does_not_stretch_its_box() {
        let black = vectorcraft_color::Color::BLACK;
        let (drawn, wide, beside) = (Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(5.0, 5.0, 95.0, 95.0), Rect::new(60.0, 60.0, 80.0, 80.0));
        let live_art: Result<Vec<String>, String> = Err("an unread object's bounds also contain live art".to_string());
        let cases = [
            (None, false, Ok(vec![])),
            (Some("unpainted"), false, Ok(vec![])),
            (Some("painted"), false, live_art.clone()),
            (Some("crop marks"), false, live_art.clone()),
            (None, true, live_art),
        ];
        for (nested, visible, replaced) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let mut stretched = filled_rect(&mut doc, wide, black);
            stretched.visible = visible;
            let hidden = stretched.id;
            if let Some(appearance) = nested {
                let mut clip = filled_rect(&mut doc, wide, black);
                if appearance != "painted" {
                    unpaint(&mut clip);
                }
                if appearance == "crop marks" {
                    clip.appearance.effects.push(vectorcraft_doc::Effect {
                        id: vectorcraft_effects::CROP_MARKS.into(),
                        params: serde_json::json!({}),
                        visible: true,
                    });
                }
                clip.set_clipping_path(true);
                let art = vec![Arc::new(clip), Arc::new(stretched)];
                stretched = Node::new(doc.alloc_id(), NodeKind::Group { children: art, clip: true });
            }
            let held = filled_rect(&mut doc, drawn, black);
            let group = Node::group(doc.alloc_id(), vec![Arc::new(held), Arc::new(stretched)]);
            let layer = doc.layers[0].id;
            let group = doc.insert(Some(layer), 0, group).unwrap();
            let neighbor = filled_rect(&mut doc, beside, black);
            doc.insert(Some(layer), 1, neighbor).unwrap();
            let page = black_page(&[drawn, beside]);
            let frame = frame_of(&page, false);
            let result = replace_unread(&mut doc, &frame, &[(group, vec![])], &[], &BTreeSet::new(), &mut BTreeSet::new());
            assert_eq!(result, replaced, "nested: {nested:?}, visible: {visible}");
            if !visible {
                assert_eq!(doc.node(group).unwrap().children().unwrap().len(), 2, "nested: {nested:?}: the page's square and what it leaves out");
                assert!(doc.node(hidden).is_some_and(|n| !n.visible), "nested: {nested:?}");
            }
        }

        for (on_item, item_visible, effect_visible, keeps_hidden) in
            [(false, true, true, true), (false, true, false, false), (true, true, true, true), (true, false, true, false)]
        {
            let mut doc = Document::new(100.0, 100.0);
            let mut hidden = filled_rect(&mut doc, wide, black);
            hidden.visible = false;
            let mut marked = Node::group(doc.alloc_id(), vec![Arc::new(hidden)]);
            let marks =
                vectorcraft_doc::Effect { id: vectorcraft_effects::CROP_MARKS.into(), params: serde_json::json!({}), visible: effect_visible };
            if on_item {
                let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(black));
                fill.visible = item_visible;
                fill.effects.push(marks);
                marked.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
            } else {
                marked.appearance.effects.push(marks);
            }
            let held = filled_rect(&mut doc, drawn, black);
            let group = Node::group(doc.alloc_id(), vec![Arc::new(held), Arc::new(marked)]);
            let symbols = doc.symbol_boxes();
            let bounds = drawn_bounds(&group, &symbols, false).unwrap();
            assert_eq!(
                bounds.contains(beside.center()),
                keeps_hidden,
                "item: {on_item}, item visible: {item_visible}, effect visible: {effect_visible}"
            );
        }
    }

    /// The fill of a group paints along its members at 0% opacity, in groups inside it too, and over the
    /// region of a clipping group whose art is hidden: the box of an unread group takes them in. A fill that
    /// draws nothing doesn't, and hidden members take no paint.
    #[test]
    fn members_at_no_opacity_are_in_the_box_of_a_group_whose_fill_paints_them() {
        let black = vectorcraft_color::Color::BLACK;
        let (drawn, far) = (Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 60.0, 80.0, 80.0));
        let filled = |opacity: f32| {
            let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(black));
            fill.opacity = opacity;
            vectorcraft_doc::AppearanceItem::Fill(fill)
        };
        // What the group holds beside its visible square, the opacity of the fills of the group and of the
        // group inside it, and whether the box reaches that member.
        let cases = [
            ("clear", None, None, false),
            ("clear", Some(1.0), None, true),
            ("clear", Some(0.0), None, false),
            ("clear", None, Some(1.0), true),
            ("in a clear group", Some(1.0), None, true),
            ("in a clear group", None, Some(1.0), false),
            ("hidden", Some(1.0), Some(1.0), false),
            ("hidden in a clipping group", Some(1.0), None, true),
            ("hidden in a clipping group", None, None, false),
        ];
        for (member, outer, inner, reached) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let mut art = filled_rect(&mut doc, far, black);
            match member {
                "clear" => art.opacity = 0.0,
                "in a clear group" => {}
                _ => art.visible = false,
            }
            let clips = member == "hidden in a clipping group";
            let mut members = vec![Arc::new(art)];
            if clips {
                let mut clip = filled_rect(&mut doc, far, black);
                unpaint(&mut clip);
                clip.set_clipping_path(true);
                members.insert(0, Arc::new(clip));
            }
            let mut nested = Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: clips });
            if member == "in a clear group" {
                nested.opacity = 0.0;
            }
            nested.appearance.items.extend(inner.map(filled));
            let held = filled_rect(&mut doc, drawn, black);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(held), Arc::new(nested)]);
            group.appearance.items.extend(outer.map(filled));
            let bounds = drawn_bounds(&group, &doc.symbol_boxes(), false).unwrap();
            assert_eq!(bounds.contains(far.center()), reached, "{member}, outer fill: {outer:?}, inner fill: {inner:?}");
        }
    }

    /// A frame of threaded type that the page leaves out of an unread group stays in the group beside the
    /// page's art. One that the page draws keeps the group from being replaced.
    #[test]
    fn a_hidden_threaded_frame_stays_in_the_group_the_page_art_replaces() {
        let black = vectorcraft_color::Color::BLACK;
        let square = Rect::new(10.0, 10.0, 30.0, 30.0);
        for (visible, replaced) in [(false, Ok(vec![])), (true, Err("an unread object holds a frame of threaded type".to_string()))] {
            let mut doc = Document::new(100.0, 100.0);
            let text = insert_area(&mut doc, 0, Rect::new(12.0, 12.0, 28.0, 28.0));
            let mut text = Node::clone(&doc.remove(text).unwrap());
            text.visible = visible;
            let frame_id = text.id;
            let held = filled_rect(&mut doc, square, black);
            let group = Node::group(doc.alloc_id(), vec![Arc::new(held), Arc::new(text)]);
            let group = doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let page = black_page(&[square]);
            let threaded = BTreeSet::from([frame_id]);
            let result = replace_unread(&mut doc, &frame_of(&page, false), &[(group, vec![])], &[], &threaded, &mut BTreeSet::new());
            assert_eq!(result, replaced, "visible: {visible}");
            assert!(doc.node(frame_id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))), "visible: {visible}");
        }
    }

    /// The ids of what a group holds, its clipping path left out.
    fn held_ids(group: &Node) -> Vec<NodeId> {
        group.children().unwrap().iter().skip(usize::from(group.clips())).map(|n| n.id).collect()
    }

    /// Art the page leaves out of a group inside the replaced one stays clipped, faded and masked as
    /// that group did it: a template layer in such a group under the page's art, and a guide, an
    /// object at 0% opacity and a hidden object in one over it. The page's art isn't faded or
    /// clipped again, and the clipping path's fill, which that art has, isn't painted again.
    #[test]
    fn art_kept_from_a_group_in_a_replaced_one_stays_clipped_faded_and_masked() {
        let black = vectorcraft_color::Color::BLACK;
        let (page, mut doc, over, _) = page_with_a_dot_under_a_square();
        doc.node_mut(over).unwrap().visible = false;
        let first = doc.layers[0].id;
        let group = doc.node(first).unwrap().children().unwrap().iter().find(|c| matches!(c.kind, NodeKind::Group { .. })).unwrap().id;
        let place = Rect::new(40.0, 10.0, 50.0, 20.0);
        let [mut guide, traced, mut clear, mut hidden] = std::array::from_fn(|_| filled_rect(&mut doc, place, black));
        let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("the fixture must be a path") };
        *is_guide = true;
        clear.opacity = 0.0;
        hidden.visible = false;
        let mut tracing = Node::layer(doc.alloc_id(), "Tracing", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template, children, .. } = &mut tracing.kind else { panic!("the fixture must be a layer") };
        (*template, *children) = (true, vec![Arc::new(traced)]);
        let mut clip = filled_rect(&mut doc, place, black);
        clip.set_clipping_path(true);
        let mask = filled_rect(&mut doc, place, vectorcraft_color::Color::WHITE);
        let left_out = [&tracing, &guide, &clear, &hidden].map(Node::clone);

        let nested = doc.alloc_id();
        let NodeKind::Group { children, .. } = &mut doc.node_mut(group).unwrap().kind else { panic!("the fixture must be a group") };
        let last = children.pop().unwrap();
        let art = [clip.clone(), guide, tracing].map(Arc::new).into_iter().chain([last]).chain([clear, hidden].map(Arc::new)).collect();
        let mut nested = Node::new(nested, NodeKind::Group { children: art, clip: true });
        (nested.opacity, nested.locked) = (0.5, true);
        nested.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask.clone(), true)));
        children.push(Arc::new(nested));

        let frame = frame_of(&page, false);
        replace_unread(&mut doc, &frame, &[(group, vec![])], &[], &BTreeSet::new(), &mut BTreeSet::new()).unwrap();
        let children = doc.node(group).unwrap().children().unwrap();
        assert_eq!(children.len(), 5, "a group under the page's three objects and one over them: {children:?}");
        let [under, page_art @ .., over] = children.as_slice() else { panic!("the group must hold art") };
        assert_eq!(held_ids(under), [left_out[0].id]);
        assert_eq!(held_ids(over), [left_out[1].id, left_out[2].id, left_out[3].id]);
        for n in &left_out {
            assert_eq!(doc.node(n.id), Some(n), "what the page leaves out stays as it was");
        }
        assert_eq!(page_art.len(), 3, "the page's two rectangles and its dot");
        assert!(page_art.iter().all(|n| n.opacity == 1.0 && !n.clips() && n.extras().mask.is_none()), "the page's art stays as the page has it");
        for held in [under, over] {
            assert_eq!((held.opacity, held.clips(), held.locked), (0.5, true, true), "the nested group's look: {held:?}");
            let path = &held.children().unwrap()[0];
            assert!(path.is_clipping_path(), "{path:?}");
            assert_eq!(path.geometric_bounds(), clip.geometric_bounds(), "the shape it clips to");
            assert!(path.clip_paint().fill.is_none(), "the page's art has the clipping path's fill");
            assert_eq!(held.extras().mask.as_ref().unwrap().art.kind, mask.kind, "the opacity mask");
        }
        let mask_ids = [under, over].map(|held| held.extras().mask.as_ref().unwrap().art.id);
        assert_ne!(mask_ids[0], mask_ids[1], "each group's mask art has an id of its own");
    }

    /// The template layers between a group's drawn objects go under the page's art in their order,
    /// each object of the group looked at twice however many of them there are.
    #[test]
    fn layers_between_drawn_objects_are_sorted_in_two_walks() {
        const LAYERS: usize = 200;
        let mut doc = Document::new(100.0, 100.0);
        let square = Rect::new(10.0, 10.0, 20.0, 20.0);
        let mut children = vec![Arc::new(filled_rect(&mut doc, square, vectorcraft_color::Color::BLACK))];
        let mut layers = vec![];
        for _ in 0..LAYERS {
            let mut layer = Node::layer(doc.alloc_id(), "Tracing", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { template, .. } = &mut layer.kind else { panic!("the fixture must be a layer") };
            *template = true;
            layers.push(layer.id);
            children.push(Arc::new(layer));
            children.push(Arc::new(filled_rect(&mut doc, square, vectorcraft_color::Color::BLACK)));
        }
        let objects = children.len();
        let group = Node::group(doc.alloc_id(), children);

        UNDRAWN_WALKED.with(|n| n.set(0));
        let [under, over] = undrawn_in(&mut doc, &group, false);
        assert_eq!(UNDRAWN_WALKED.with(std::cell::Cell::get), 2 * objects, "each object is looked at once to count and once to sort");
        assert_eq!(under.iter().map(|n| n.id).collect::<Vec<_>>(), layers, "the layers go under the drawn objects, in order");
        assert!(over.is_empty(), "{over:?}");
    }

    /// The page draws a layer in a group whose Print option is off, so its art counts as art the page
    /// has; it leaves out such a layer among the layers, and a template layer in a group.
    #[test]
    fn a_layer_in_a_group_that_does_not_print_is_live() {
        let bounds = Rect::new(10.0, 10.0, 20.0, 20.0);
        for (in_group, as_template, drawn) in [(true, false, true), (false, false, false), (true, true, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let square = filled_rect(&mut doc, bounds, vectorcraft_color::Color::BLACK);
            let mut held = Node::layer(doc.alloc_id(), "Held", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { template, printable, children, .. } = &mut held.kind else { panic!("the fixture must be a layer") };
            (*template, *printable, *children) = (as_template, false, vec![Arc::new(square)]);
            let held = if in_group { Node::group(doc.alloc_id(), vec![Arc::new(held)]) } else { held };
            let first = doc.layers[0].id;
            doc.insert(Some(first), 0, held).unwrap();
            let mut live = LiveArt::default();
            collect_live(&doc.layers[0], &doc.symbol_boxes(), &BTreeSet::new(), false, false, &mut live);
            assert_eq!(live.objects, if drawn { vec![bounds] } else { vec![] }, "in a group {in_group}, a template layer {as_template}");
        }
    }

    /// The placed files' other placement is weighed on its own: an envelope of type that the layers
    /// as read draw as the page, but that a placed file moved over it at the other placement makes
    /// differ, gets its drawn art back there, where that placement's differing objects then come in
    /// as the page's art.
    #[test]
    fn the_other_placement_of_placed_files_is_weighed_on_its_own() {
        let black = vectorcraft_color::Color::BLACK;
        let gray = vectorcraft_color::Color::rgb(0.5, 0.5, 0.5);
        let (envelope, fillers) = (Rect::new(10.0, 10.0, 30.0, 30.0), [Rect::new(40.0, 80.0, 50.0, 90.0), Rect::new(70.0, 80.0, 80.0, 90.0)]);
        let placed = Rect::new(60.0, 60.0, 76.0, 76.0);
        // The page draws the envelope's drawn art in two halves.
        let page = black_page(&[Rect::new(10.0, 10.0, 20.0, 30.0), Rect::new(20.0, 10.0, 30.0, 30.0), placed, fillers[0], fillers[1]]);
        let (mut doc, drawn) = stand_ins(&[envelope], &[envelope]);
        let layer = doc.layers[0].id;
        for r in fillers {
            let n = filled_rect(&mut doc, r, black);
            doc.insert(Some(layer), 0, n).unwrap();
        }
        // Two placed files, standing in as rectangles: one 20 points above where the page has it, one
        // a gray rectangle off the art. At their other placement the first is where the page has it
        // and the gray one lies over half of the envelope.
        let image = filled_rect(&mut doc, Rect::new(60.0, 40.0, 76.0, 56.0), black);
        let strip = filled_rect(&mut doc, Rect::new(85.0, 40.0, 95.0, 60.0), gray);
        // On top of the layer: the strip covers the envelope where it lies over it.
        let top = doc.layers[0].children().map_or(0, Vec::len);
        let (image, strip) = (doc.insert(Some(layer), top, image).unwrap(), doc.insert(Some(layer), top + 1, strip).unwrap());
        let mut other = doc.clone();
        other.node_mut(image).unwrap().transform(Affine::translate(Vec2::new(0.0, 20.0)), PAGE_MOVE);
        other.node_mut(strip).unwrap().transform(Affine::translate(Vec2::new(-65.0, -30.0)), PAGE_MOVE);
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        assert!(held_back(&frame, &mut view, &doc, &drawn, false).is_empty());
        assert_eq!(held_back(&frame, &mut view, &other, &drawn, false), BTreeSet::from([drawn[0].0]));
        let layers = Placements { doc: &doc, unseen: 0, other: Some((&other, 0)), placed: &[], drawn: &drawn, places: &[(drawn[0].0, 0)] };
        let mut free = None;
        let found = keep_differing_typed(&frame, &mut view, &layers, &BTreeSet::new(), &[], false, &mut free);
        assert_eq!(free, Some(vec![0]), "the layers as read don't hold the envelope");
        let Some((kept, _, notes, typed)) = found else { panic!("the layers aren't used") };
        assert!(notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
        assert!(typed && kept.node(drawn[0].0).is_none(), "the envelope keeps its drawn art at the other placement");
    }

    /// Where putting back only the envelopes of type the page holds makes the layers draw as the page,
    /// though putting back every live envelope's drawn art doesn't (an envelope of type the page
    /// doesn't hold has stale drawn art), the layers are used as they then are: nothing differs to
    /// come in as the page's art.
    #[test]
    fn layers_that_draw_as_the_page_with_the_held_envelopes_of_type_put_back_are_used_so() {
        let (held, kept_live) = (Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0));
        let page = black_page(&[held, kept_live]);
        // The first is drawn 6 points off its drawn art, which the page draws; the second draws as the
        // page, its drawn art 6 points off.
        let (doc, drawn) = stand_ins(&[Rect::new(16.0, 10.0, 36.0, 30.0), kept_live], &[held, Rect::new(66.0, 10.0, 86.0, 30.0)]);
        let frame = frame_of(&page, false);
        let mut view = PageView::new(&frame);
        assert!(compare(&frame, &mut view, &doc, false).is_err());
        let mut all = doc.clone();
        all.insert_beside(drawn.iter().map(|(id, art, _)| (*id, art.clone())).collect(), true).unwrap();
        assert!(compare(&frame, &mut view, &all, false).is_err(), "with every drawn art put back they don't draw as the page");
        let places = [(drawn[0].0, 0), (drawn[1].0, 1)];
        let layers = Placements { doc: &doc, unseen: 0, other: None, placed: &[], drawn: &drawn, places: &places };
        let mut free = None;
        let found = keep_differing_typed(&frame, &mut view, &layers, &BTreeSet::new(), &[], false, &mut free);
        assert_eq!(free, Some(vec![1]));
        let Some((kept, _, notes, typed)) = found else { panic!("the layers aren't used") };
        assert!(typed && kept.node(drawn[0].0).is_none() && kept.node(drawn[1].0).is_some());
        assert!(!notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
    }

    /// The drawn art put back for an envelope of type has the placed files in its opacity mask where the
    /// layers it goes to have them: at their first placement, or at the other one.
    #[test]
    fn drawn_art_put_back_has_its_masks_placed_files_at_the_placement_chosen() {
        let (held, kept_live) = (Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0));
        let square = |y: f64| Rect::new(60.0, y, 76.0, y + 16.0);
        // The first envelope is drawn 6 points off its drawn art, which the page draws; the second draws as
        // the page.
        let (mut doc, mut drawn) = stand_ins(&[Rect::new(16.0, 10.0, 36.0, 30.0), kept_live], &[held, kept_live]);
        // Both have one mask that holds a placed file's image. It is off, so the page check draws neither
        // placement of that image: a square that moves with it stands for the placed files on the layers.
        let image = doc.alloc_id();
        let mut mask = vectorcraft_doc::OpacityMask::new(linked_image(image), true);
        mask.disabled = true;
        drawn[0].1[0].extras_mut().mask = Some(Box::new(mask.clone()));
        doc.node_mut(drawn[0].0).unwrap().extras_mut().mask = Some(Box::new(mask));
        let (layer, file) = (doc.layers[0].id, filled_rect(&mut doc, square(40.0), vectorcraft_color::Color::BLACK));
        let file = doc.insert(Some(layer), 0, file).unwrap();
        let placed = [(image, Affine::translate(Vec2::new(200.0, 0.0)))];
        let mut other = *elsewhere(&doc, &placed).unwrap();
        other.node_mut(file).unwrap().transform(Affine::translate(Vec2::new(0.0, 20.0)), PAGE_MOVE);
        let places = [(drawn[0].0, 0), (drawn[1].0, 1)];
        for (y, x) in [(40.0, 0.0), (60.0, 200.0)] {
            let page = black_page(&[held, kept_live, square(y)]);
            let frame = frame_of(&page, false);
            let mut view = PageView::new(&frame);
            let layers = Placements { doc: &doc, unseen: 0, other: Some((&other, 0)), placed: &placed, drawn: &drawn, places: &places };
            let found = keep_differing_typed(&frame, &mut view, &layers, &BTreeSet::new(), &[], false, &mut None);
            let Some((kept, _, notes, typed)) = found else { panic!("the layers aren't used with the file at {y}") };
            assert!(typed && kept.node(drawn[0].0).is_none() && !notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
            assert_eq!(kept.node(file).unwrap().geometric_bounds(), Some(square(y)), "the placement the page draws");
            let art = kept.node(drawn[0].1[0].id).expect("the drawn art is put back");
            assert_eq!(image_x(&art.extras().mask.as_ref().unwrap().art), x, "the file in its mask, with the file at {y}");
        }
    }

    /// What [`build_weighing`] returns.
    type Built = Result<(Document, Vec<String>), String>;

    /// A file of 100 × 100 points with a placed file and a live envelope, a black rectangle standing in for
    /// it and another one for its drawn art, opened over a page that draws the drawn art, the placed file at
    /// `file` and black rectangles on `more`. The placed file's first placement is [`FIRST_PLACE`], the
    /// other one [`OTHER_PLACE`]. What it opens as, and the ids of the live envelope and of its drawn art.
    fn open_with_an_envelope(file: Rect, more: &[Rect], trust: bool) -> (Built, NodeId, NodeId) {
        // A 2 × 2 preview of half-transparent black, of a file whose box's corner the matrix takes to
        // (30, 30) on the page. The template box's canvas point puts it 10 points to the left.
        let place = format!(
            "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(photo.png)`\n\
             %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n",
            "\x7f\0\0\0".repeat(4)
        );
        let data = format!(
            "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n\
             %AI3_TemplateBox: 201.5 -191.5 201.5 -191.5\n%AI5_NumLayers: 1\n{}%%Trailer\n",
            crate::import::tests_native::layer("Art", true, &place)
        )
        .into_bytes();
        let mut structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        assert_eq!(structure.placed_elsewhere.len(), 1, "the placed file has another placement");
        let black = vectorcraft_color::Color::BLACK;
        let (live_at, art_at) = (Rect::new(10.0, 5.0, 30.0, 25.0), Rect::new(60.0, 5.0, 80.0, 25.0));
        let layer = structure.doc.layers[0].id;
        let live = filled_rect(&mut structure.doc, live_at, black);
        let live = structure.doc.insert(Some(layer), 0, live).unwrap();
        let art = filled_rect(&mut structure.doc, art_at, black);
        let art_id = art.id;
        structure.envelopes_drawn.push((live, art));
        let mut page = black_page(&[art_at]);
        let on = page.layers[0].id;
        for r in more {
            let n = filled_rect(&mut page, *r, black);
            page.insert(Some(on), 0, n).unwrap();
        }
        let gray = filled_rect(&mut page, file, vectorcraft_color::Color::gray(0.5));
        page.insert(Some(on), 0, gray).unwrap();
        let (mut free, mut text, no_pages) = (None, ReadText::default(), ArtPages::default());
        let (page_inks, mismatch) = (&mut false, &mut false);
        let page = Some((&page, &no_pages));
        let opened = build_weighing(structure, &data, page, None, Page::Artboard, false, trust, 1.0, &mut free, &mut text, page_inks, mismatch);
        (opened, live, art_id)
    }

    /// Where the placed file of [`open_with_an_envelope`] is at its first placement.
    const FIRST_PLACE: Rect = Rect::new(20.0, 30.0, 60.0, 70.0);
    /// Where it is at its other placement.
    const OTHER_PLACE: Rect = Rect::new(30.0, 30.0, 70.0, 70.0);

    /// Where the image of `doc` is, to the nearest point.
    fn image_place(doc: &Document) -> Rect {
        let mut at = vec![];
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                at.extend(n.geometric_bounds());
            }
        });
        let [r] = at.as_slice() else { panic!("one image: {at:?}") };
        Rect::new(r.x0.round(), r.y0.round(), r.x1.round(), r.y1.round())
    }

    /// A file whose page draws a live envelope as its drawn art opens with its layers and that art,
    /// wherever of its two placements the page draws a placed file, with the envelope's note once.
    #[test]
    fn a_live_envelope_gets_its_drawn_art_back_at_either_placement_of_the_placed_files() {
        for at in [FIRST_PLACE, OTHER_PLACE] {
            let (opened, live, art) = open_with_an_envelope(at, &[], false);
            let (doc, notes) = opened.unwrap_or_else(|why| panic!("the layers aren't used with the file at {at:?}: {why}"));
            assert_eq!(notes.iter().filter(|n| *n == ai::ENVELOPE_DRAWN).count(), 1, "{notes:?}");
            assert!(!notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)), "{notes:?}");
            assert_eq!(image_place(&doc), at);
            // The live envelope had taken the drawn art's id, and the art put back takes it again. It is
            // 50 points to the right of the live one.
            assert!(doc.node(art).is_none(), "the drawn art comes in once, with the file at {at:?}");
            let place = doc.node(live).and_then(Node::geometric_bounds);
            assert_eq!(place, Some(Rect::new(60.0, 5.0, 80.0, 25.0)), "the drawn art is in the envelope's place, with the file at {at:?}");
        }
    }

    /// Trusted layers that draw as the page at neither placement, with the envelopes live or drawn, open
    /// from the editing data with the envelopes live, at the placement that draws closer to the page.
    #[test]
    fn trusted_layers_open_at_the_placement_closer_to_the_page() {
        // A square of the page that the layers don't have.
        let missing = [Rect::new(80.0, 75.0, 95.0, 90.0)];
        for at in [FIRST_PLACE, OTHER_PLACE] {
            let (opened, live, art) = open_with_an_envelope(at, &missing, true);
            let (doc, notes) = opened.unwrap();
            assert!(notes.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{notes:?}");
            assert_eq!(image_place(&doc), at);
            assert!(doc.node(live).is_some() && doc.node(art).is_none(), "the envelope stays live, with the file at {at:?}");
        }
    }

    /// Layers with an envelope's stand-in on (16, 10) to (36, 30), its drawn art 6 points to the left of it,
    /// and a square of `size` points for a placed file at (60, 40); the envelope; the layers with that
    /// square 20 points lower, as at the placed files' other placement; and the square.
    fn envelope_and_file(size: f64) -> (Document, Vec<Envelope>, Document, NodeId) {
        let (mut doc, drawn) = stand_ins(&[Rect::new(16.0, 10.0, 36.0, 30.0)], &[Rect::new(10.0, 10.0, 30.0, 30.0)]);
        let layer = doc.layers[0].id;
        let file = filled_rect(&mut doc, Rect::new(60.0, 40.0, 60.0 + size, 40.0 + size), vectorcraft_color::Color::BLACK);
        let file = doc.insert(Some(layer), 0, file).unwrap();
        let mut other = doc.clone();
        other.node_mut(file).unwrap().transform(Affine::translate(Vec2::new(0.0, 20.0)), PAGE_MOVE);
        (doc, drawn, other, file)
    }

    /// Where both placements draw as the page with the drawn art put back, a file as small as this one
    /// being no reason to refuse either, the one closer to the page is used, with its own count of text
    /// objects that the page doesn't draw.
    #[test]
    fn drawn_art_goes_back_at_the_placement_closer_to_the_page() {
        let (doc, drawn, other, file) = envelope_and_file(2.0);
        for (y, count) in [(40.0, 3), (60.0, 5)] {
            let small = Rect::new(60.0, y, 62.0, y + 2.0);
            let page = black_page(&[Rect::new(10.0, 10.0, 30.0, 30.0), small]);
            let frame = frame_of(&page, false);
            let mut view = PageView::new(&frame);
            for (which, layers) in [("first", &doc), ("other", &other)] {
                assert!(compare(&frame, &mut view, layers, false).is_err(), "the {which} placement with the envelope live");
                let mut back = layers.clone();
                back.insert_beside(vec![(drawn[0].0, drawn[0].1.clone())], true).unwrap();
                assert!(compare(&frame, &mut view, &back, false).is_ok(), "the {which} placement with its drawn art");
            }
            let layers = Placements { doc: &doc, unseen: 3, other: Some((&other, 5)), placed: &[], drawn: &drawn, places: &[] };
            let Some((used, notes, held)) = drawn_or_trusted(&frame, &mut view, &layers, &[], false, ("first", Some("other")), false) else {
                panic!("the layers aren't used with the file at {y}")
            };
            assert_eq!(used.node(file).unwrap().geometric_bounds(), Some(small));
            assert!(used.node(drawn[0].0).is_none() && held.is_none());
            assert_eq!(notes[..2], [ai::ENVELOPE_TYPE_DRAWN.to_string(), format!("{count} {UNSEEN_TEXT}")]);
        }
    }

    /// At the other placement, only the envelopes whose drawn art the page needs get it back: one of type
    /// that the page draws as the layers do stays live, whether the other one is of type or not.
    #[test]
    fn an_envelope_of_type_the_page_draws_stays_live_at_the_other_placement() {
        let (off, as_drawn) = (Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, 10.0, 80.0, 30.0));
        let square = |y: f64| Rect::new(60.0, y, 76.0, y + 16.0);
        let page = black_page(&[off, as_drawn, square(60.0)]);
        let frame = frame_of(&page, false);
        for note in [ai::ENVELOPE_TYPE_DRAWN, ai::ENVELOPE_DRAWN] {
            let (mut doc, mut drawn) = stand_ins(&[Rect::new(16.0, 10.0, 36.0, 30.0), as_drawn], &[off, as_drawn]);
            drawn[0].2 = note;
            let (layer, file) = (doc.layers[0].id, filled_rect(&mut doc, square(40.0), vectorcraft_color::Color::BLACK));
            let file = doc.insert(Some(layer), 0, file).unwrap();
            let mut other = doc.clone();
            other.node_mut(file).unwrap().transform(Affine::translate(Vec2::new(0.0, 20.0)), PAGE_MOVE);
            let mut view = PageView::new(&frame);
            let layers = Placements { doc: &doc, unseen: 0, other: Some((&other, 0)), placed: &[], drawn: &drawn, places: &[] };
            let Some((used, notes, _)) = drawn_or_trusted(&frame, &mut view, &layers, &[], false, ("first", Some("other")), false) else {
                panic!("the layers aren't used: {note}")
            };
            assert_eq!(used.node(file).unwrap().geometric_bounds(), Some(square(60.0)));
            assert!(used.node(drawn[0].0).is_none() && used.node(drawn[1].0).is_some(), "only the first gets its drawn art back: {note}");
            assert_eq!(notes, [note]);
        }
    }

    /// Trusted layers have the reason and the count of text objects of the placement they open at.
    #[test]
    fn trusted_layers_say_why_their_own_placement_differs() {
        let (doc, drawn, other, file) = envelope_and_file(16.0);
        for (y, note, count) in [(40.0, "first", 3), (60.0, "other", 5)] {
            let page = black_page(&[Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, y, 76.0, y + 16.0), Rect::new(5.0, 70.0, 25.0, 90.0)]);
            let frame = frame_of(&page, false);
            let mut view = PageView::new(&frame);
            let layers = Placements { doc: &doc, unseen: 3, other: Some((&other, 5)), placed: &[], drawn: &drawn, places: &[] };
            let (used, notes, held) = drawn_or_trusted(&frame, &mut view, &layers, &[], true, ("first", Some("other")), false).unwrap();
            assert_eq!(used.node(file).unwrap().geometric_bounds().map(|b| b.y0), Some(y));
            assert_eq!(held, Some(BTreeSet::from([drawn[0].0])), "the page holds the envelope of type against either placement");
            let trusted = format!("{note}: they come from its editing data all the same");
            assert_eq!(notes, [ai::ENVELOPE_TYPE_DRAWN.to_string(), format!("{count} {UNSEEN_TEXT}"), trusted]);
        }
    }

    /// The placed files in an envelope's drawn art, and in the opacity mask of that art, stand at the
    /// placement the art is put back at.
    #[test]
    fn placed_files_in_drawn_art_stand_at_the_placement_it_goes_back_at() {
        let (mut doc, mut drawn, _, file) = envelope_and_file(16.0);
        // The images are hidden or in a mask that is off: the page check draws neither.
        let (inside, masking) = (doc.alloc_id(), doc.alloc_id());
        let mut hidden = linked_image(inside);
        hidden.visible = false;
        let mut mask = vectorcraft_doc::OpacityMask::new(linked_image(masking), true);
        mask.disabled = true;
        doc.node_mut(drawn[0].0).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(drawn[0].1.remove(0)), Arc::new(hidden)]);
        art.extras_mut().mask = Some(Box::new(mask));
        let art_id = art.id;
        drawn[0].1.push(art);
        let across = Affine::translate(Vec2::new(200.0, 0.0));
        let placed = [(inside, across), (masking, across)];
        let mut other = *elsewhere(&doc, &placed).unwrap();
        other.node_mut(file).unwrap().transform(Affine::translate(Vec2::new(0.0, 20.0)), PAGE_MOVE);
        for (y, x) in [(40.0, 0.0), (60.0, 200.0)] {
            let page = black_page(&[Rect::new(10.0, 10.0, 30.0, 30.0), Rect::new(60.0, y, 76.0, y + 16.0)]);
            let frame = frame_of(&page, false);
            let mut view = PageView::new(&frame);
            let layers = Placements { doc: &doc, unseen: 0, other: Some((&other, 0)), placed: &placed, drawn: &drawn, places: &[] };
            let Some((used, ..)) = drawn_or_trusted(&frame, &mut view, &layers, &[], false, ("first", Some("other")), false) else {
                panic!("the layers aren't used with the file at {y}")
            };
            let art = used.node(art_id).expect("the drawn art is put back");
            assert_eq!(image_x(&art.extras().mask.as_ref().unwrap().art), x, "the file in its mask, with the file at {y}");
            assert_eq!(image_x(used.node(inside).unwrap()), x, "the file in the art, with the file at {y}");
        }
    }

    /// The layers are drawn once more for the other placement, when they have one, and not at all for a
    /// placement that has no live envelope.
    #[test]
    fn only_a_placement_with_a_live_envelope_is_drawn_again() {
        let (doc, drawn, other, _) = envelope_and_file(16.0);
        // Neither placement draws as this page, with the envelope or its drawn art.
        let page = black_page(&[Rect::new(5.0, 70.0, 25.0, 90.0)]);
        let frame = frame_of(&page, false);
        let mut without = other.clone();
        without.insert_beside(vec![(drawn[0].0, vec![])], true).unwrap();
        for (other, drawn, draws) in [
            (None, &drawn[..], 1),
            (Some((&other, 0)), &drawn[..], 2),
            (Some((&without, 0)), &drawn[..], 1),
            (None, &drawn[..0], 0),
            (Some((&other, 0)), &drawn[..0], 0),
        ] {
            let mut view = PageView::new(&frame);
            let layers = Placements { doc: &doc, unseen: 0, other, placed: &[], drawn, places: &[] };
            assert!(drawn_or_trusted(&frame, &mut view, &layers, &[], false, ("first", None), false).is_none());
            assert_eq!(view.draws, draws, "another placement: {}, envelopes: {}", other.is_some(), drawn.len());
        }
    }

    /// The editing copy of a 100 × 100 file whose one layer holds a square and `stories` objects of
    /// point type, each its own story, with the text document that makes them.
    fn many_stories(stories: u32) -> Vec<u8> {
        use crate::import::tests_native::{Story, layer, native_with_text, square, text_object, unsplit_text_document};
        let texts: Vec<String> = (0..stories).map(|i| format!("Story {i}\r")).collect();
        let anchor = |i: u32| (8170.0 + f64::from(i % 40), 8180.0 + f64::from(i / 40 % 40));
        let list: Vec<Story<'_>> = (0..stories).zip(&texts).map(|(i, t)| (t.as_str(), 0, anchor(i), (0.0, 0.0), 0.0)).collect();
        let objects: String = (0..stories).map(text_object).collect();
        native_with_text(&layer("Art", true, &format!("{}\n{objects}", square(10, 10))), &unsplit_text_document(&list)).into_bytes()
    }

    /// The check and the build of layers that open without the page, each reading the text of the
    /// editing copy afresh, as [`build_without_page`] did before it read it once for both.
    fn alone_reading_twice(structure: Box<Structure>, data: &[u8], pages: &[(f64, f64)]) -> Option<Built> {
        let scale = alone_scale(&structure, data, pages, 1.0, &mut ReadText::default())?;
        assert_eq!(scale, 1.0);
        Some(build_from(structure, data, None, Page::Artboard, false, false, 1.0))
    }

    /// Layers that open without the page, their text read once for the check and the build, come in
    /// as they do with the text read afresh for each.
    #[test]
    fn layers_alone_read_their_text_once_and_come_in_as_with_two_reads() {
        let data = many_stories(12);
        let read = || ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        let pages = [(100.0, 100.0)];
        let Some(Ok(twice)) = alone_reading_twice(read(), &data, &pages) else { panic!("didn't open without the page") };
        let Ok(Ok(once)) = build_without_page(read(), &data, &pages, 1.0, &mut ReadText::default(), None) else {
            panic!("didn't open without the page")
        };
        assert_eq!(once, twice);
        let mut texts = vec![];
        once.0.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push(t.plain_text());
            }
        });
        assert_eq!(texts.len(), 12, "{:?}", once.1);
        assert!(texts.iter().enumerate().all(|(i, t)| *t == format!("Story {i}")), "{texts:?}");
    }

    /// The editing copy of a 100 × 100 file whose one layer holds point type, "Shown", and a blend whose
    /// two key objects are type, stories 1 and 2, drawn as two squares. The text document has the first
    /// `stories` of the three.
    fn blend_of_type(stories: usize) -> Vec<u8> {
        use crate::import::tests_native::{Story, layer, native_with_text, square, text_object, type_blend, unsplit_text_document};
        let list: [Story<'_>; 3] = ["Shown\r", "One\r", "Two\r"].map(|t| (t, 0, (8170.0, 8180.0), (0.0, 0.0), 0.0));
        let body = text_object(0) + &type_blend([text_object(1), text_object(2)], [square(20, 20), square(40, 20)]);
        native_with_text(&layer("Art", true, &body), &unsplit_text_document(&list[..stories])).into_bytes()
    }

    /// Layers open without the page though the text document has no type for the key objects of a blend:
    /// the blend keeps its drawn steps and the rest of the type comes in.
    #[test]
    fn layers_open_alone_without_the_type_of_a_blends_keys() {
        let data = blend_of_type(1);
        let structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        assert_eq!(structure.typed_blends.slots().len(), 2, "{:?}", structure.warnings);
        let Ok(Ok((doc, notes))) = build_without_page(structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default(), None) else {
            panic!("didn't open without the page")
        };
        let (mut texts, mut blends) = (vec![], 0);
        doc.walk(|n| match &n.kind {
            NodeKind::Text(t) => texts.push(t.plain_text()),
            NodeKind::Blend { .. } => blends += 1,
            _ => {}
        });
        assert_eq!((texts, blends), (vec!["Shown".to_string()], 0), "{notes:?}");
    }

    /// `art` with the first key object `key` of its blend as a group of the objects `group`.
    fn with_key(art: &str, key: &str, group: &str) -> Vec<u8> {
        let commented = |art: &str| -> String { art.replace("%_", "").lines().map(|l| format!("%_{l}\n")).collect() };
        let out = art.replacen(&commented(key), &commented(&format!("u\n{group}U\n")), 1);
        assert_ne!(out, art);
        out.into_bytes()
    }

    /// The type in the opacity mask of a blend's spine, which a live blend doesn't take, leaves the blend
    /// waiting for the type of its key objects.
    #[test]
    fn only_a_mask_in_a_key_object_takes_a_blend_as_drawn() {
        use crate::import::tests_native::{masked_by, text_object};
        let art = String::from_utf8(blend_of_type(3)).unwrap();
        let spine: String = masked_by(&text_object(0)).replace("%_", "").lines().map(|l| format!("%_{l}\n")).collect();
        let data = art.replacen("%_U\n%_9 () XW\n", &format!("{spine}%_U\n%_9 () XW\n"), 1);
        assert_ne!(data, art);
        let structure = ai::read_over_page(data.as_bytes(), false, ai::NameEncoding::default()).unwrap();
        assert_eq!(structure.typed_blends.slots().len(), 2, "{:?}", structure.warnings);
        assert_eq!(structure.typed_blends.own_art(&structure.doc).into_iter().filter(|n| masks_hold_type(n)).count(), 1);
        assert!(structure.typed_blends.slots_where(&structure.doc, masks_hold_type).is_empty());
    }

    /// Layers don't open without the page where a story flows from the opacity mask of a blend's key
    /// object into a text object outside the blend, as from the key object itself.
    #[test]
    fn a_story_that_flows_out_of_the_mask_of_a_blends_key_needs_the_page() {
        use crate::import::tests_native::{frame_object, masked_by, story_from_a_blends_key, text_object};
        let group = text_object(7) + &masked_by(&frame_object(0, 0));
        let data = with_key(&story_from_a_blends_key(false), &frame_object(0, 0), &group);
        let structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        assert_eq!(structure.typed_blends.slots().len(), 2, "{:?}", structure.warnings);
        assert_eq!(mask_frames(structure.typed_blends.own_art(&structure.doc)), [(0, 0)]);
        assert!(!type_all_made(&structure, &data, &mut ReadText::default(), true));
        let built = build_without_page(structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default(), None);
        assert!(built.is_err(), "opened without the page");
    }

    /// Layers don't need the type in the opacity masks of a blend's key objects: a blend of type with such a
    /// mask keeps its drawn steps, and its masks' type is neither made nor noted as left out.
    #[test]
    fn layers_open_alone_without_the_type_in_the_masks_of_a_blends_keys() {
        use crate::import::tests_native::{masked_by, text_object};
        // The key's mask has a story that the text document doesn't have.
        let group = text_object(1) + &masked_by(&text_object(7));
        let data = with_key(&String::from_utf8(blend_of_type(1)).unwrap(), &text_object(1), &group);
        let structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        assert_eq!(structure.typed_blends.slots().len(), 2, "{:?}", structure.warnings);
        assert_eq!(structure.typed_blends.slots_where(&structure.doc, masks_hold_type).len(), 2);
        assert!(type_all_made(&structure, &data, &mut ReadText::default(), true));
        let Ok(Ok((doc, notes))) = build_without_page(structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default(), None) else {
            panic!("didn't open without the page")
        };
        let (mut texts, mut blends) = (vec![], 0);
        doc.walk(|n| match &n.kind {
            NodeKind::Text(t) => texts.push(t.plain_text()),
            NodeKind::Blend { .. } => blends += 1,
            _ => {}
        });
        assert_eq!((texts, blends), (vec!["Shown".to_string()], 0), "{notes:?}");
        assert!(notes.iter().any(|n| n == ai::BLEND_DRAWN), "{notes:?}");
        assert!(!notes.iter().any(|n| n.ends_with(TYPE_LEFT_OUT)), "{notes:?}");
    }

    /// Layers don't open without the page where a story flows from a blend's key object into a text
    /// object outside the blend: the page alone has that object's type once the key goes.
    #[test]
    fn a_story_that_flows_out_of_a_blends_key_needs_the_page() {
        for typed in [false, true] {
            let data = crate::import::tests_native::story_from_a_blends_key(typed).into_bytes();
            let structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
            assert_eq!(structure.typed_blends.slots().len(), 2, "{:?}", structure.warnings);
            let built = build_without_page(structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default(), None);
            assert!(built.is_err(), "opened without the page, typed steps {typed}");
            // In a file with a symbol, where the key objects are too deep to stay, they leave as the
            // layers are read.
            let symbol = crate::import::tests_native::symbol_def("Dot", "0 0 1 0 k\n0 0 m\n4 0 L\n4 4 L\nf\n", 5);
            let groups = vectorcraft_doc::MAX_DEPTH - 2;
            let deep = crate::import::tests_native::story_from_a_blends_key(typed)
                .replacen("%AI5_BeginLayer", &format!("%AI5_Begin_NonPrinting\n{symbol}%AI5_End_NonPrinting--\n%AI5_BeginLayer"), 1)
                .replacen("(Art) Ln\n", &format!("(Art) Ln\n{}", "u\n".repeat(groups)), 1)
                .replacen("\nLB\n", &format!("\n{}LB\n", "U\n".repeat(groups)), 1)
                .into_bytes();
            let structure = ai::read_over_page(&deep, false, ai::NameEncoding::default()).unwrap();
            assert_eq!(structure.doc.symbols.len(), 1);
            assert_eq!((structure.typed_blends.is_empty(), &structure.frames_of_left_keys[..]), (true, &[(0, 0), (1, 0)][..]));
            assert!(!type_all_made(&structure, &deep, &mut ReadText::default(), true), "typed steps {typed}");
        }
    }

    /// A story is broken where only a blend's key object has one of its frames and a text object outside
    /// the keys a later one. Its frames after the first then have no story, but for those of a story that
    /// draws nothing.
    #[test]
    fn a_story_with_a_frame_only_a_key_has_is_broken() {
        let slot = |story: u32, frame: usize, key: bool| SlotInfo {
            id: NodeId(0),
            story: Some(story),
            frame,
            shown: true,
            art_path: None,
            look: None,
            group: None,
            key,
        };
        let broken = |infos: &[SlotInfo]| stories_broken_by_keys(infos, &[]).into_iter().collect::<Vec<_>>();
        assert_eq!(broken(&[slot(1, 0, true), slot(1, 1, false)]), [1]);
        assert_eq!(broken(&[slot(1, 2, true), slot(1, 0, false), slot(1, 1, false), slot(1, 3, false)]), [1]);
        // The last frame, a frame another object has too, and a story only keys have.
        assert!(broken(&[slot(1, 0, false), slot(1, 1, true)]).is_empty());
        assert!(broken(&[slot(1, 0, true), slot(1, 0, false), slot(1, 1, false)]).is_empty());
        assert!(broken(&[slot(1, 0, true), slot(1, 1, true), slot(2, 1, false)]).is_empty());
        // The key objects that are gone already count as those that wait.
        let left = |infos: &[SlotInfo]| stories_broken_by_keys(infos, &[(1, 0)]).into_iter().collect::<Vec<_>>();
        assert_eq!(left(&[slot(1, 1, false), slot(2, 1, false)]), [1]);
        assert!(left(&[slot(1, 0, false), slot(1, 1, false)]).is_empty());
        let infos = [slot(1, 0, false), slot(1, 1, false), slot(2, 1, false), slot(3, 1, false), slot(4, 1, false)];
        let [one, same, blank, two] = ["One", "One", " \r", "Two"].map(Story::of_characters);
        let mut stories = [one, same, blank, Story::of_underlined_spaces(), two].map(Arc::new).map(Some);
        leave_later_frames(&infos, &[1, 2, 3].into(), &mut stories);
        assert_eq!(stories.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, true, false, true]);
    }

    /// The binding of a key object of a blend that keeps its drawn steps goes with the key, and the note
    /// on the bindings counts it.
    #[test]
    fn a_binding_lost_with_a_blends_key_is_noted() {
        use vectorcraft_doc::{Variable, Variables};
        let data = blend_of_type(3);
        let mut structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        let key = structure.typed_blends.slots().into_iter().min().expect("a key that is type");
        structure.xml_ids.insert("key".into(), Some(key));
        structure.bindings = vec![ai::BindingRef { variable: "Name".into(), target: Some("key".into()) }];
        structure.doc.variables =
            Variables { variables: vec![Variable { name: "Name".into(), kind: VariableKind::Text }], ..Default::default() }.into();
        let Ok(Ok((doc, notes))) = build_without_page(structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default(), None) else {
            panic!("didn't open without the page")
        };
        assert!(doc.variables.bindings.is_empty(), "{:?}", doc.variables);
        let lost = ai::bindings_note(1).expect("a note");
        assert_eq!(notes.iter().filter(|n| **n == lost).count(), 1, "{notes:?}");
    }

    /// An appearance of one black fill.
    fn one_fill(visible: bool, opacity: f32) -> Appearance {
        let layer = vectorcraft_doc::FillLayer {
            visible,
            opacity,
            ..vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK))
        };
        Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(layer)], ..Default::default() }
    }

    /// Point type "Side" with the paint `characters`.
    fn side_type(id: NodeId, characters: vectorcraft_color::Paint) -> Node {
        let style = vectorcraft_doc::CharStyle { fill: characters, ..Default::default() };
        Node::new(id, NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Side", style))))
    }

    #[test]
    fn type_with_a_paint_that_shows_on_its_object_frame_or_characters_is_seen() {
        use vectorcraft_color::{Color, Paint};
        let (clear, hidden, shown) = (|| one_fill(true, 0.0), || one_fill(false, 1.0), || one_fill(true, 0.5));
        for (what, object, frame, characters, expected) in [
            ("a transparent fill", clear(), None, Paint::None, Some(false)),
            ("a hidden fill", hidden(), None, Paint::None, Some(false)),
            ("a fill that shows", shown(), None, Paint::None, Some(true)),
            ("a transparent frame", clear(), Some(clear()), Paint::None, Some(false)),
            ("a frame that shows", clear(), Some(shown()), Paint::None, Some(true)),
            ("characters that show", clear(), None, Paint::solid(Color::BLACK), Some(true)),
            ("no paint at all", Appearance::default(), None, Paint::None, None),
        ] {
            let mut node = side_type(NodeId(1), characters);
            if let NodeKind::Text(text) = &mut node.kind {
                text.type_path_paint = frame.map(Box::new);
            }
            node.appearance = object.into();
            assert_eq!(paint_shows(&node), expected, "{what}");
        }
    }

    /// Type beside type that lost its look may have its frame as a path, in a group with it or
    /// before it ([`frames_join_slots`]): it draws there when a paint of the frame or the type shows.
    #[test]
    fn type_whose_frame_is_a_path_beside_it_draws_when_a_paint_of_either_shows() {
        use vectorcraft_color::{Color, Paint};
        // GUARDS: the group of a frame and its type counted as art that draws whatever its paints.
        for (what, frame, characters, noted) in [
            ("a transparent frame", one_fill(true, 0.0), Paint::None, true),
            ("a hidden fill on the frame", one_fill(false, 1.0), Paint::None, true),
            ("a frame that shows", one_fill(true, 0.5), Paint::None, false),
            ("characters that show", one_fill(true, 0.0), Paint::solid(Color::BLACK), false),
            ("no paint at all", Appearance::default(), Paint::None, false),
        ] {
            for (grouped, in_symbol) in [(true, false), (false, false), (true, true), (false, true)] {
                let mut doc = Document::new(100.0, 100.0);
                let [plain, side, path, group] = [(); 4].map(|()| doc.alloc_id());
                let frame = Node::path(path, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), frame.clone());
                let framed = vec![Arc::new(frame), Arc::new(side_type(side, characters.clone()))];
                let layer = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
                layer.push(Arc::new(side_type(plain, Paint::solid(Color::BLACK))));
                let objects = if grouped {
                    layer.push(Arc::new(Node::group(group, framed)));
                    vec![group]
                } else {
                    layer.extend(framed);
                    vec![path, side]
                };
                if in_symbol {
                    let art = Arc::new(Node::group(NodeId(1000), std::mem::take(layer)));
                    doc.symbols.push(Symbol { name: "Tag".into(), art, dynamic: false });
                }
                let (plain_slot, side_slot) = (NodeId(1001), NodeId(1002));
                let filled = std::collections::HashMap::from([
                    (plain_slot, Filled { text: vec![plain], objects: vec![plain] }),
                    (side_slot, Filled { text: vec![side], objects }),
                ]);
                let left = [ai::TypeLeftPlain { slot: plain_slot, beside: vec![side_slot] }];
                let none = std::collections::HashMap::new();
                let filled = if in_symbol { [&none, &filled] } else { [&filled, &none] };
                let note = plain_type_note(&doc, &left, filled, &Default::default(), &Default::default());
                assert_eq!(note.is_some(), noted, "{what}, grouped: {grouped}, in a symbol: {in_symbol}");
            }
        }
    }

    /// Layers open without the page only when the type is made in the tile of each pattern that paints an
    /// object or that a style of the file's characters names. Type that isn't made in a pattern that
    /// paints nothing leaves them as they are.
    #[test]
    fn layers_alone_need_the_type_of_the_patterns_they_paint_with() {
        use crate::import::tests_native::{Story, layer, native_with_text, square, text_object, typed_tile, unsplit_text_document, words_square};
        let stories: [Story<'_>; 2] = [("Layer\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Tile\r", 0, (8170.0, 8190.0), (0.0, 0.0), 0.0)];
        let style = "%AI9_BeginArtStyles\n/KnownStyle :\n(Tile Fill) /Name ,\n/SimpleStyle :\n0 O\n(Words) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n/Paint ;\n/Def ;\n%AI9_EndArtStyles\n";
        for (tile, painted, alone) in [(1, "object", true), (7, "object", false), (7, "style", false), (7, "nothing", true)] {
            let paint = if painted == "object" { words_square(20, 20) } else { square(20, 20) };
            let style = if painted == "style" { style } else { "" };
            let art = layer("Art", true, &format!("{paint}\n{}", text_object(0)));
            let data = native_with_text(&(typed_tile(&text_object(tile)) + style + &art), &unsplit_text_document(&stories)).into_bytes();
            let structure = ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
            let scale = alone_scale(&structure, &data, &[(100.0, 100.0)], 1.0, &mut ReadText::default());
            assert_eq!(scale.is_some(), alone, "story {tile}, painting {painted}");
        }
    }

    /// The check and the build of layers that open without the page, 2,000 objects of point type in
    /// them, timed with the text read afresh for each and read once for both, alternating, seven runs
    /// of each: `cargo test -p vectorcraft-eps --lib -- --ignored --nocapture text_read_once_timing`.
    #[test]
    #[ignore = "a timing, run by hand"]
    fn text_read_once_timing() {
        let data = many_stories(2000);
        let read = || ai::read_over_page(&data, false, ai::NameEncoding::default()).unwrap();
        let pages = [(100.0, 100.0)];
        let (mut twice, mut once) = (vec![], vec![]);
        for _ in 0..7 {
            let structure = read();
            let start = std::time::Instant::now();
            let Some(Ok(a)) = alone_reading_twice(structure, &data, &pages) else { panic!("didn't open without the page") };
            twice.push(start.elapsed());
            let structure = read();
            let start = std::time::Instant::now();
            let Ok(Ok(b)) = build_without_page(structure, &data, &pages, 1.0, &mut ReadText::default(), None) else {
                panic!("didn't open without the page")
            };
            once.push(start.elapsed());
            assert_eq!(a, b);
        }
        println!("read twice: {twice:?}\nread once:  {once:?}");
        twice.sort();
        once.sort();
        println!("median: read twice {:?}, read once {:?}", twice[3], once[3]);
    }
}
