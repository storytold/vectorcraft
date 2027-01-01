use super::super::frames::object_frame;
use super::containers::close;
use super::document::TEXT_SLOT;
use super::legacy_object::LEGACY_TEXT;
use super::placed_pdf::Brought;
use super::profile::{Foreign, ForeignColors};
use super::raster::{self, Limits, Shape};
use super::types::{
    EPS_MIME, FLIP, Frame, GState, IMAGE_TOO_LARGE, IMAGE_UNREAD, Kind, LARGE_IMAGES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, MAX_PATTERNS, MAX_PIXELS,
    MAX_PLACED_ELSEWHERE, MAX_POINTS, MAX_SIDE, NON_NATIVE_ART, NON_NATIVE_ART_UNREAD, PLACED_COPIES_LEFT_OUT, PLACED_CROP, PLACED_FILES,
    PLACED_PAGE, Place, PlacedEps, PlacedPage, PlacedTail, UNSET_BLACK, UnreadLink,
};
use super::{
    Affine, AnchorKind, Appearance, AppearanceItem, Arc, BTreeMap, BTreeSet, BezPath, CANVAS_CENTRE, Document, FillLayer, Gradient, HashSet,
    ImageBlob, ImageObject, Inks, Instance, LinkInfo, Node, NodeId, NodeKind, Obj, OpacityMask, PageBox, Paint, PathData, PathEl, Point, Reader,
    Rect, StrokeLayer, V, ps,
};
use crate::import::ai::mesh::{name_bytes, settle_links, show_tints};
use crate::import::ai::no_memory;
use vectorcraft_doc::links::{hash_bytes, missing_placeholder};
use vectorcraft_doc::overprint::is_white;
use vectorcraft_doc::placed_document::key_for;
use vectorcraft_doc::source::{Chunks, Room, SPARE_MEMORY, free_memory};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{PlacedDocument, Scaling, cancel};
use vectorcraft_pdf::is_postscript;

/// The samples a raster's pixels come from ([`Reader::add_raster`]).
#[derive(Clone, Copy)]
enum Samples {
    /// RGB ones, numbers in the document's RGB profile when it has one ([`Reader::rgb_rasters`]).
    Rgb,
    /// Ones of another color space, read as RGB pixels in sRGB.
    ReadAsRgb,
    /// Ones of another color space, which the image keeps.
    Own,
}

/// What ends the key of an image of [`Samples::ReadAsRgb`]: the same pixels from RGB samples are
/// other colors in a file with a profile, so the two are never one image.
const READ_AS_RGB: &str = "-read-as-rgb";

/// What comes before a warning of an EPS file that the file includes.
pub(crate) const IN_PLACED_EPS: &str = "a placed EPS file: ";

/// The note for an image with fewer samples than its size takes.
pub(super) const IMAGE_CUT_SHORT: &str = "an image whose data is cut short was left out";

/// The start of the note for an embedded image that opens with fewer pixels than the file holds.
pub(super) const IMAGE_REDUCED: &str = "an embedded image of ";

/// Warning when the swatch name limit or conflicting swatch links leave mesh points unlinked.
pub(super) const MESH_LINKS_LIMIT: &str = "some gradient meshes keep the colors of their points, but not their links to swatches, and the colors between them can change: \
     the swatch names of a file's meshes are read up to 16 MiB, and a large mesh whose patches name different swatches at one point is read \
     without them";

/// The most objects that the placed PDFs in symbols make in one read of the editing data, for each of its
/// chunks ([`Chunks::of_art`]): fewer than
/// the PDF importer reads of one PDF, so that a PDF whose art it cuts short isn't kept. An import can
/// read the editing data more than once, such as when its layers can't be used, each time with this
/// limit.
const MAX_SYMBOL_PDF_OBJECTS: usize = vectorcraft_doc::node::MAX_READ_NODES / 4;

/// The objects that each placed PDF in a symbol counts as at the least, a 64th of
/// [`MAX_SYMBOL_PDF_OBJECTS`]. A page can take long to draw and leave no art, so this is what bounds
/// how many of these PDFs one read of the editing data opens.
pub(super) const MIN_SYMBOL_PDF_OBJECTS: usize = MAX_SYMBOL_PDF_OBJECTS / 64;

/// The most bytes that the images of the placed PDFs in symbols take in one read of the editing data, for
/// each of its chunks.
const MAX_SYMBOL_PDF_BYTES: usize = 256 << 20;

/// Is `note`, of a PDF's import, one that leaves none of the art its page shows out: art outside its
/// artboards, glyphs read as outlines and the fonts they name? Art clipped to the page is not: its
/// clip has the page's box, and the box of the art, which its placement measures, isn't known. Nor
/// are colors that lose a mix of inks, which the page's art keeps where it can.
fn keeps_art(note: &str) -> bool {
    vectorcraft_pdf::is_outlines_note(note) || note == vectorcraft_pdf::OFF_ARTBOARD_NOTE || vectorcraft_text::UnavailableFonts::is_note(note)
}

/// The box of `art`, a placed PDF's, that is fitted to `bounds`, the box the file measures of it: that
/// of its paths. An object that reaches past the PDF's page comes in clipped to it, and its clip
/// measures as the page. With `page`, the box of a page that clips some, the box is that of the objects
/// in those clips where that one is as large as `bounds` and that of the clips isn't, as a file can
/// measure either.
fn placed_box(art: &[Node], bounds: Rect, page: Option<Rect>) -> Option<Rect> {
    let sized = |b: &Rect| {
        let same = |a: f64, b: f64| (a - b).abs() <= 0.01 + 0.001 * b;
        b.width() > 0.0 && b.height() > 0.0 && same(b.width(), bounds.width()) && same(b.height(), bounds.height())
    };
    let shown = art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.geometric_bounds()));
    let Some(page) = page.filter(|_| !shown.as_ref().is_some_and(sized)) else { return shown };
    // A clip of the art's own measures as the file measures it.
    let clips_as_page =
        |clip: &Node| clip.geometric_bounds().is_some_and(|b| page.inflate(0.01, 0.01).contains_rect(b) && b.inflate(0.01, 0.01).contains_rect(page));
    let inside = |n: &Node| match (&n.kind, n.children().map(Vec::as_slice)) {
        (NodeKind::Group { clip: true, .. }, Some([clip, object])) if clips_as_page(clip) => object.geometric_bounds(),
        _ => n.geometric_bounds(),
    };
    art.iter().fold(None, |acc, n| craft_geom::union_opt(acc, inside(n))).filter(sized).or(shown)
}

/// What the placed PDFs in symbols may still take in this read of the editing data.
#[derive(Debug)]
pub(super) struct SymbolPdfs {
    pub(super) objects: usize,
    pub(super) bytes: usize,
    /// What `bytes` started with.
    most_bytes: usize,
    /// The memory for the images past those of one chunk.
    room: Room,
    /// The keys of the images counted, which the document has once.
    images: BTreeSet<String>,
}

#[cfg(test)]
impl Default for SymbolPdfs {
    fn default() -> Self {
        Self::in_chunks(Chunks::default())
    }
}

impl SymbolPdfs {
    /// The room of one read for each of the `chunks` of the editing data.
    pub(super) fn in_chunks(chunks: Chunks) -> Self {
        let most_bytes = chunks.count(MAX_SYMBOL_PDF_BYTES);
        Self {
            objects: chunks.count(MAX_SYMBOL_PDF_OBJECTS),
            bytes: most_bytes,
            most_bytes,
            room: Room::new(MAX_SYMBOL_PDF_BYTES, 1),
            images: BTreeSet::new(),
        }
    }

    /// No room, for a reader whose symbols aren't used: it reads none of their PDFs.
    pub(super) fn none() -> Self {
        Self { objects: 0, bytes: 0, most_bytes: 0, room: Room::new(0, 1), images: BTreeSet::new() }
    }

    /// Are these PDFs read at all? They aren't where the symbols aren't used ([`Self::none`]).
    fn are_read(&self) -> bool {
        self.most_bytes > 0
    }

    /// Is there room left? There is none after a PDF whose art took more than was left.
    pub(super) fn has_room(&self) -> bool {
        self.objects > 0
    }

    /// Takes the least that a placed PDF counts as. Returns whether there was room to read it.
    /// Called before each read, so that a PDF counts however its read ends.
    pub(super) fn start(&mut self) -> bool {
        let left = self.objects.checked_sub(MIN_SYMBOL_PDF_OBJECTS);
        self.objects = left.unwrap_or(0);
        left.is_some()
    }

    /// Takes what the art of `pdf`, read from a placed PDF, and the tiles of its patterns have past
    /// the least that [`Self::start`] took for it. Returns whether a symbol can keep the art, which
    /// it can't when the art holds type, or `None` when there was no room for it. Art that isn't kept
    /// is taken off what is left too, as reading it took as long, and art there was no room for
    /// leaves none.
    pub(super) fn takes(&mut self, pdf: &Document) -> Option<bool> {
        let (mut objects, mut typed) = (0usize, false);
        let tiles = pdf.patterns.iter().flat_map(|p| &p.art);
        for n in pdf.layers.iter().filter_map(|l| l.children()).flatten().chain(tiles) {
            walk_with_masks(n, &mut |n| {
                objects += 1;
                typed |= matches!(n.kind, NodeKind::Text(_));
            });
        }
        let new = pdf.images.iter().filter(|(key, _)| self.images.insert((*key).clone()));
        let bytes = new.fold(0usize, |sum, (_, b)| sum.saturating_add(b.bytes.len()));
        let objects = objects.saturating_sub(MIN_SYMBOL_PDF_OBJECTS);
        let left = self.objects.checked_sub(objects).zip(self.bytes.checked_sub(bytes));
        let fits = left.filter(|(_, bytes)| self.room.check(self.most_bytes.saturating_sub(*bytes)).is_ok());
        (self.objects, self.bytes) = fits.unwrap_or_default();
        fits.map(|_| !typed)
    }
}

/// The images of the placed PDFs outside symbols that the document keeps so far. There is no limit on
/// them where the free memory isn't known. Where it is, those past `free_of_checks` bytes are kept only
/// while [`SPARE_MEMORY`] is free.
#[derive(Debug)]
pub(super) struct PlacedPdfImages {
    pub(super) bytes: usize,
    /// The bytes that are kept without a look at the free memory.
    pub(super) free_of_checks: usize,
    /// The keys of the images counted, which the document has once, each with `bytes` before it.
    images: BTreeMap<String, usize>,
    /// While the reader of a definition has this count, the images of the document that each reader
    /// around it reads, those of its symbols included. The outermost is first.
    around: Vec<BTreeMap<String, ImageBlob>>,
}

impl Default for PlacedPdfImages {
    fn default() -> Self {
        Self { bytes: 0, free_of_checks: MAX_SYMBOL_PDF_BYTES, images: BTreeMap::new(), around: vec![] }
    }
}

impl PlacedPdfImages {
    /// Counts the images `read` from a placed PDF that are neither counted yet nor among the document's
    /// images `kept` or those of the readers around this one. Returns whether the document can keep them;
    /// it counts none of them when it can't. They are in memory already, so only the memory to spare must
    /// be free.
    fn takes(&mut self, read: &BTreeMap<String, ImageBlob>, kept: &BTreeMap<String, ImageBlob>) -> bool {
        let has = |key: &str| self.images.contains_key(key) || self.around.iter().chain([kept]).any(|images| images.contains_key(key));
        let new: Vec<_> = read.iter().filter(|(key, _)| !has(key)).collect();
        let bytes = new.iter().fold(self.bytes, |sum, (_, b)| sum.saturating_add(b.bytes.len()));
        if bytes > self.bytes && bytes > self.free_of_checks && free_memory().is_some_and(|free| free < SPARE_MEMORY) {
            return false;
        }
        for (key, blob) in new {
            self.images.insert(key.clone(), self.bytes);
            self.bytes = self.bytes.saturating_add(blob.bytes.len());
        }
        true
    }

    /// Holds `images`, those of the document of a reader that lends this count to the reader of a
    /// definition, until [`Self::give_back`].
    pub(super) fn hold(&mut self, images: BTreeMap<String, ImageBlob>) {
        self.around.push(images);
    }

    /// The image `key` of a reader around this one, which shares its bytes with that one.
    fn held(&self, key: &str) -> Option<ImageBlob> {
        self.around.iter().find_map(|images| images.get(key)).cloned()
    }

    /// The images held last ([`Self::hold`]).
    pub(super) fn give_back(&mut self) -> BTreeMap<String, ImageBlob> {
        self.around.pop().unwrap_or_default()
    }

    /// Takes the images counted since `bytes` were counted off the count: those of a definition that
    /// isn't kept.
    pub(super) fn forget_since(&mut self, bytes: usize) {
        if self.bytes > bytes {
            self.images.retain(|_, before| *before < bytes);
            self.bytes = bytes;
        }
    }
}

/// Open-check results by content and nesting depth: the remaining depth changes their warnings.
type EpsChecks = Vec<((String, usize), Option<Vec<String>>)>;

/// The most open-check results kept during one outer check; no file bytes are retained.
const MAX_EPS_CHECKS: usize = 64;

std::thread_local! {
    /// How many included EPS files [`readable_eps`] is reading inside one another on this thread.
    static READING_EPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Checks completed during this thread's outer check, including files that do not read.
    static EPS_CHECKS: std::cell::RefCell<EpsChecks> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How many included EPS files are being read inside one another on this thread.
pub(super) fn included_depth() -> usize {
    READING_EPS.with(std::cell::Cell::get)
}

/// An included EPS file being read by [`readable_eps`] ([`READING_EPS`]): the count goes down when
/// this goes.
struct ReadingEps;

impl ReadingEps {
    /// `None` when 8 are being read.
    fn enter() -> Option<Self> {
        READING_EPS.with(|d| (d.get() < 8).then(|| d.set(d.get() + 1))).map(|()| Self)
    }
}

impl Drop for ReadingEps {
    fn drop(&mut self) {
        READING_EPS.with(|d| d.set(d.get().saturating_sub(1)));
        if READING_EPS.with(std::cell::Cell::get) == 0 {
            EPS_CHECKS.with_borrow_mut(Vec::clear);
        }
    }
}

/// The warnings of reading `bytes` as an EPS file, the way a placed document's art is read from
/// them (art left out after an operator that isn't read, for one); `None` when they don't read.
/// Past 8 included files read inside one another they count as readable without warnings; drawing
/// reads a bounded number of them in turn. The check uses previews for placed documents, so
/// drawing does not start another chain of checks inside this one. Repeated structural reads
/// share completed checks at the same depth until the outer check ends.
fn readable_eps(bytes: &[u8]) -> Option<Vec<String>> {
    let key = (hash_bytes(bytes), READING_EPS.with(std::cell::Cell::get));
    if let Some(warnings) = EPS_CHECKS.with_borrow(|c| c.iter().find(|(k, _)| *k == key).map(|(_, warnings)| warnings.clone())) {
        return warnings;
    }
    let Some(_reading) = ReadingEps::enter() else { return Some(vec![]) };
    #[cfg(any(test, feature = "work-count"))]
    crate::INCLUDED_EPS_READS.with(|n| n.set(n.get() + 1));
    let warnings = vectorcraft_doc::placed_document::with_previews(|| {
        let read = crate::import::read_checked(bytes, true, false, crate::NameEncoding::default(), false).ok()?;
        let (db, d) = (vectorcraft_text::FontDb::global(), &read.document);
        let hidden = vectorcraft_text::thread::hiding_shown_text(db, d, d.layers.iter().map(|l| &**l));
        let note = vectorcraft_text::thread::hidden_text_note(hidden.len());
        Some(read.warnings.into_iter().chain(note).collect())
    });
    EPS_CHECKS.with_borrow_mut(|c| {
        if c.len() >= MAX_EPS_CHECKS {
            c.remove(0);
        }
        c.push((key, warnings.clone()));
    });
    warnings
}

impl<'a> Reader<'a> {
    /// Do the bytes `eps` of an included EPS file read ([`readable_eps`])? When they do, what reading
    /// them warns of is a warning of this file's too.
    fn read_included(&mut self, eps: &[u8]) -> Result<bool, String> {
        let read = readable_eps(eps);
        cancel::check().map_err(|e| e.to_string())?;
        let Some(warnings) = read else { return Ok(false) };
        for w in warnings {
            self.warn(&format!("{IN_PLACED_EPS}{w}"));
        }
        Ok(true)
    }

    /// The text object whose frame (the `/Art` of its `/ConfiningPath`) is being read, and the frame's
    /// dictionary. Not one on `%_` lines (the look before it can draw the frame), unless the opacity
    /// mask or the pattern's definition it is in is on them, where every object is
    /// ([`Self::style_marker`] leaves out the paint of a frame that a look there draws). Nor one in another object's dictionary (an envelope's type),
    /// unless that is in the art of text that was never updated, which takes the text's place, or in
    /// an opacity mask's art.
    fn text_frame(&mut self) -> Option<(&mut Frame, &mut Frame)> {
        let [around @ .., text, art] = self.frames.as_mut_slice() else { return None };
        let is = |f: &Frame, ty: &str| matches!(&f.kind, Kind::Obj(o) if o.ty == ty);
        // The art of the innermost opacity mask is art wherever its object is: only the dictionaries in it count.
        let mask = around.iter().rposition(|f| matches!(f.kind, Kind::Mask));
        let around = around.get(mask.unwrap_or(0)..).unwrap_or_default();
        let hidden = text.hidden && self.pattern.is_none() && !around.first().is_some_and(|f| mask.is_some() && f.hidden);
        // A dictionary's art is one frame in it.
        let in_place = |f: &Frame, inner: Option<&Frame>| is(f, LEGACY_TEXT) && inner.is_some_and(|i| matches!(i.kind, Kind::LegacyText));
        let mut dictionaries = around.iter().enumerate().filter(|(_, f)| matches!(f.kind, Kind::Obj(_)));
        let own = is(text, "AI11Text") && is(art, "Art") && !hidden && dictionaries.all(|(i, f)| in_place(f, around.get(i + 1)));
        own.then_some((text, art))
    }

    /// `X=` in a text object's frame: its art goes on from the paint and the transparency before the
    /// text, as the writer leaves out what doesn't change.
    pub(super) fn begin_text_frame(&mut self) {
        let Some((text, _)) = self.text_frame() else { return };
        let (before, unread) = (text.gs.clone(), (text.pending_unread_fill, text.pending_unread_stroke));
        let gs = &mut self.gs;
        gs.take_paint(&before);
        (gs.opacity, gs.blend, gs.isolate) = (before.opacity, before.blend, before.isolate);
        (gs.knockout, gs.knockout_shape, gs.set_in) = (before.knockout, before.knockout_shape, before.set_in);
        (self.pending_unread_fill, self.pending_unread_stroke) = unread;
    }

    /// `X+` in a text object's frame: a frame that paints stays with the text object, and what
    /// follows goes on from the frame's paint.
    pub(super) fn end_text_frame(&mut self) {
        let (gs, unread) = (self.gs.clone(), (self.pending_unread_fill, self.pending_unread_stroke));
        let Some((text, art)) = self.text_frame() else { return };
        text.gs.take_paint(&gs);
        (text.pending_unread_fill, text.pending_unread_stroke) = unread;
        let painted = match art.children.as_slice() {
            [frame]
                if frame.visible
                    && matches!(frame.kind, NodeKind::Path { clipping: false, guide: false, .. })
                    && frame.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) =>
            {
                let around = (text.gs.opacity, text.gs.blend, text.gs.knockout_shape);
                Some((frame.clone(), (frame.opacity, frame.blend, frame.knockout_shape) != around))
            }
            _ => None,
        };
        self.painted_frame = painted;
    }

    /// A text object (`/AI11Text`, what it holds from `start` in the data): an empty group standing
    /// for it, named after its story.
    pub(super) fn text_slot(&mut self, o: &Obj, start: usize) -> Result<(), String> {
        let painted = self.painted_frame.take();
        // `1 /FreeUndo`: type in a drawn look. Its story is one of another text document
        // (`/AI11UndoFreeTextDocument`), which counts its stories on its own, so its slot has none.
        // In the look of a text object that has an appearance, the object itself follows the look,
        // on `%_` lines, and is the type (`style_marker` takes the slot out); in the look of a layer
        // or a group it is the type of a copy that the look draws.
        let look = o.nums("FreeUndo").first() == Some(&1.0);
        let index = |key: &str| o.nums(key).first().copied().filter(|v| (0.0..f64::from(u32::MAX)).contains(v)).map(|v| v as u32);
        let (story, frame) = (index("StoryIndex").filter(|_| !look), index("FrameIndex").unwrap_or(0));
        // Type in a symbol's art is kept as a slot that the import fills from the text document
        // (`fill_symbol_type`), in symbol space, the canvas's. Type whose story isn't known, a
        // threaded frame after the first, type in an envelope's contents, which are moved off that
        // space, or type without a template box to place it is left out. A look's type leaves the
        // symbol out only when its slot is still there at the end of the definition
        // (`define_symbol`), as `style_marker` may yet take it out.
        let placed = self.canvas_origin().is_some() && self.envelope_blocks.is_empty();
        if self.symbol.is_some() && !look && (story.is_none() || frame > 0 || !placed) {
            self.left_out_of_symbol();
        }
        // So is type in a pattern's tile and in the opacity masks there (`take_tile_type`), in the
        // pattern's space. A tile with type of an unknown story, a threaded frame after the first or
        // type that a look draws, or without a template box, isn't read. Type in a brush's art isn't
        // filled, so such art isn't read either.
        if self.pattern.is_some() && (self.in_brush_art || story.is_none() || frame > 0 || self.canvas_origin().is_none()) {
            self.unreadable("type in a pattern", false);
        }
        if story.is_none() && !look {
            self.skip();
            self.leave_out_if(!self.gs.hidden);
        }
        let gs = self.gs.clone();
        let mut n = self.new_node(NodeKind::Group { children: vec![], clip: false }, &gs);
        n.name = Some(match story {
            _ if look => super::document::LOOK_SLOT.to_string(),
            Some(s) => format!("{TEXT_SLOT}{s}:{frame}"),
            None => TEXT_SLOT.to_string(),
        });
        self.type_in_layer = true;
        // The type takes the state's transparency, as a path does; an `Xy` after it sets the slot's own.
        n.opacity = gs.opacity;
        n.blend = gs.blend;
        n.knockout_shape = gs.knockout_shape;
        // An `Xy` before the text object was the object's, not its layer's, when the layer's `LB` follows.
        self.layer_state = None;
        if story.is_some()
            && let Some(frame) = object_frame(o, self.lex.slice(start, self.lex.offset()))
        {
            // A frame in a symbol's art is kept in the symbol's space.
            let in_art_space = self.symbol.as_ref().is_some_and(|head| head.art_space);
            let to_symbol = if in_art_space { self.space() } else { Affine::IDENTITY };
            self.slot_frames.insert(n.id, frame.map(|path| to_symbol * path));
        }
        // The story's XML id (`AI11_StoryUID` in its `/StoryDictionary`), which the variable
        // library's text variables bind it by, besides the object's own `AI10_ArtUID`: the first
        // frame's slot is the story's. A story written twice, plainly and on `%_` lines, keeps
        // the plain copy's slot, the one [`super::containers::drop_commented_copies`] keeps. Any
        // other object with the id, as two objects with one id, leaves the id to neither.
        let hidden = self.obj_hidden;
        if let Some(s) = story
            && frame == 0
            && let Some(uid) = o.obj("StoryDictionary").and_then(|d| d.obj("AI11_StoryUID")).and_then(Obj::content_text).filter(|u| !u.is_empty())
        {
            let copy = |seen: &NodeId| self.story_slots.get(seen) == Some(&s);
            match self.xml_ids.get(&uid).copied().flatten() {
                Some(seen) if hidden && !self.hidden_ids.contains(&seen) && copy(&seen) => {}
                Some(seen) if !hidden && self.hidden_ids.contains(&seen) && copy(&seen) => {
                    self.xml_ids.insert(uid, Some(n.id));
                }
                _ => super::remember_xml_id(&mut self.xml_ids, &mut self.xml_id_bytes, uid, n.id),
            }
            self.story_slots.insert(n.id, s);
        }
        if let Some(frame) = painted {
            self.painted_frames.insert(n.id, frame);
        }
        self.add(n, hidden)
    }

    /// Non-native art (`/ForeignObject`): the content of a placed PDF, which Illustrator shows but
    /// doesn't edit. Its `/Data` is that PDF (ASCII85 in comment lines, kept by the `,` handler),
    /// `/Bounds` the art's box in a space measured from `/Origin` with y down, and `/RTransform`
    /// maps that space onto the art (both read off files: the box lands on the clipping paths
    /// around it). The PDF importer reads the PDF, and its art is fitted to the box, as one
    /// group, with the patterns and spot inks it paints with ([`super::placed_pdf`]). Art that the
    /// PDF's page clips is measured without the page where the box is its size ([`placed_box`]). Without data,
    /// or with a PDF that can't be read, that takes the objects read past their room or whose images
    /// there is no memory for ([`PlacedPdfImages`]), nothing is drawn. What a pattern past
    /// [`MAX_PATTERNS`] paints isn't drawn either.
    ///
    /// In a symbol's art `/RTransform` is taken as an image's matrix is ([`Self::image_space`]).
    /// The symbol is left out when its PDF can't be read whole or placed, has more than one page,
    /// draws nothing or past its page, holds type (the import matches the page's type with a
    /// symbol's text slots only), or is more than [`SymbolPdfs`] has room for.
    pub(super) fn foreign_art(&mut self, o: &Obj) -> Result<(), String> {
        let missing = self.missing;
        self.skip();
        let Some(text) = self.foreign_data.take() else {
            self.leave_out_if(!self.gs.hidden);
            self.leave_out_copy(self.obj_hidden);
            return Ok(());
        };
        let in_symbol = self.symbol.is_some();
        // A symbol left out already doesn't need the PDF.
        if self.symbol.as_ref().is_some_and(|head| head.left_out) {
            return Ok(());
        }
        let space = if in_symbol { self.symbol_pdf_space() } else { Some(self.space()) };
        let Some(space) = space else {
            self.left_out_of_symbol();
            return Ok(());
        };
        let (rt, origin, bounds) = (o.get("RTransform").map(Self::nums), o.get("Origin").map(Self::nums), o.get("Bounds").map(Self::nums));
        let (Some([a, b, c, d, tx, ty]), Some([ox, oy]), Some([x0, y0, x1, y1])) = (rt.as_deref(), origin.as_deref(), bounds.as_deref()) else {
            self.foreign_left_out(NON_NATIVE_ART_UNREAD);
            return Ok(());
        };
        let place = Affine::new([*a, *b, *c, *d, *tx, *ty]) * Affine::new([1.0, 0.0, 0.0, -1.0, *ox, *oy]);
        let bounds = Rect::new(*x0, *y0, *x1, *y1).abs();
        let art_box = place.transform_rect_bbox(bounds);
        if !sane(art_box) || (place.determinant() * bounds.area()).abs() < 1e-9 {
            self.foreign_left_out(NON_NATIVE_ART_UNREAD);
            return Ok(());
        }
        // The box the art is fitted by is that of its paths, which outlines of its strokes reach past.
        // The strokes are kept in range below, at the size the art is drawn at. The spot inks keep the
        // names the PDF has for them, which the file's own swatches are looked up by. The links of its pages
        // are not art, and their rectangles would count for the box. They stay in the report, as does the
        // warning for links left out, which are no reason to leave a symbol out.
        let opts = vectorcraft_pdf::ImportOptions {
            layers: false,
            line_outlines: false,
            strokes_in_range: false,
            default_swatches: false,
            placed: true,
            links: false,
            ..Default::default()
        };
        if in_symbol && !self.symbol_pdfs.start() {
            self.symbol_past_pdf_limit();
            return Ok(());
        }
        // One `%` starts each line; the rest, `_` included, is data. Decoded last, for a PDF that has a
        // place and counts toward the limit.
        let mut encoded = String::with_capacity(text.len());
        for line in text.split(|b| matches!(b, b'\r' | b'\n')) {
            encoded.push_str(&String::from_utf8_lossy(line.strip_prefix(b"%").unwrap_or(line)));
        }
        let Some(pdf) = ps::ascii85_decode(&encoded) else {
            self.foreign_left_out(NON_NATIVE_ART_UNREAD);
            return Ok(());
        };
        // Opening a PDF doesn't check for a cancel: this does before the PDF is opened, and after it,
        // also when it doesn't open.
        cancel::check().map_err(|e| e.to_string())?;
        let pdf = Arc::new(pdf);
        let read = cancel::quiet(|| {
            let opened = vectorcraft_pdf::open_shared_pdf(&pdf, None)?;
            // What a PDF in a symbol counts as is for one page: many pages can share one content.
            if in_symbol && opened.page_count() != 1 {
                return Ok(None);
            }
            vectorcraft_pdf::import_opened(&pdf, &opened, &opts).map(Some)
        });
        cancel::check().map_err(|e| e.to_string())?;
        let read = match read {
            Ok(Some(r)) => r,
            Ok(None) => {
                self.left_out_of_symbol();
                return Ok(());
            }
            Err(e @ vectorcraft_pdf::PdfError::Cancelled) => return Err(e.to_string()),
            Err(e) => {
                self.foreign_left_out(&format!("{NON_NATIVE_ART_UNREAD} ({e})"));
                return Ok(());
            }
        };
        let shown = read.apart.as_deref().filter(|_| self.finishes).unwrap_or(&read.document);
        if in_symbol && !self.symbol_takes(shown, &read.warnings) {
            return Ok(());
        }
        let mut art: Vec<Node> = shown.layers.iter().filter_map(|l| l.children()).flatten().map(|n| n.as_ref().clone()).collect();
        let clipped = read.warnings.iter().any(|w| w == vectorcraft_pdf::PAST_PAGE_NOTE);
        let bbox = placed_box(&art, bounds, shown.artboards.first().filter(|_| clipped).map(|a| a.rect));
        // Nothing is drawn.
        let Some(bbox) = bbox.filter(|b| b.width() > 0.0 || b.height() > 0.0) else {
            self.left_out_of_symbol();
            return Ok(());
        };
        // A level or upright line has no box to fit to the object's.
        if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
            self.foreign_left_out(NON_NATIVE_ART_UNREAD);
            return Ok(());
        }
        // Art past the PDF's artboard, its strokes included, which a page with an editor's private
        // data keeps unclipped.
        let page = shown.artboards.first().map(|a| a.rect.inflate(0.01, 0.01));
        if in_symbol && !page.is_some_and(|page| art.iter().filter_map(Node::visual_bounds).all(|b| page.contains_rect(b))) {
            self.left_out_of_symbol();
            return Ok(());
        }
        let colors: ForeignColors = read.srgb_but.map(Arc::new);
        // Kept below, once the art is.
        let brought = match self.placed_parts.as_ref() {
            Some(parts) => parts.read(shown, &colors, &mut self.global_names),
            None => Brought::default(),
        };
        if brought.patterns_left_out {
            // On a layer the rest of the art is drawn, and what the patterns left out paint is not.
            self.foreign_past_limit(&format!("patterns in placed PDFs are left out (the placed PDFs have more than {MAX_PATTERNS})"));
            if in_symbol {
                return Ok(());
            }
        }
        // Its objects count toward the objects read, those in the tiles of its patterns included, and
        // the group they come in as when it is added. Art that there is no room for is left out, and
        // the rest of the file still reads.
        let nodes = art.iter().fold(self.nodes.saturating_add(brought.objects()), |sum, n| sum.saturating_add(n.count_with_masks()));
        let with_group = nodes.saturating_add(1);
        let mut room = self.node_room;
        if let Err(why) = room.check(with_group) {
            self.refused_nodes = self.refused_nodes.min(with_group.saturating_sub(self.design_objects));
            self.foreign_past_limit(&format!("{NON_NATIVE_ART_UNREAD} ({why} with the placed PDF)"));
            return Ok(());
        }
        if !in_symbol && !self.placed_images.takes(&read.document.images, &self.doc.images) {
            self.foreign_left_out(&format!("{NON_NATIVE_ART_UNREAD} ({})", no_memory()));
            return Ok(());
        }
        self.node_room = room;
        self.nodes = nodes;
        // The art's own box onto the object's box (its measure of the same art), then its placement,
        // which can turn, slant or mirror it. The PDF importer hands the art back as the page shows
        // it, y down, and the greatest y of `/Bounds` is its top: with the usual `/RTransform`
        // `1 0 0 -1 …` it shows as the file's own PDF part draws it.
        let fit = space
            * place
            * Affine::translate((bounds.x0, bounds.y1))
            * Affine::scale_non_uniform(bounds.width() / bbox.width(), -bounds.height() / bbox.height())
            * Affine::translate((-bbox.x0, -bbox.y0));
        self.mixed_inks |= read.warnings.iter().any(|w| vectorcraft_pdf::is_inks_note(w)) || (!brought.all_inks && gradients_mix_inks(shown));
        for n in &mut art {
            brought.rename(n);
            n.transform(fit, Scaling { strokes: true, patterns: true, ..Scaling::default() });
            n.keep_strokes_in_range();
        }
        // Before the new ids: an object keeps its links to the inks kept.
        if let Some(parts) = self.placed_parts.as_mut() {
            parts.keep(brought);
        }
        self.reid_imported(&mut art);
        for (key, blob) in read.document.images {
            let blob = self.placed_images.held(&key).unwrap_or(blob);
            self.doc.images.entry(key).or_insert(blob);
        }
        let gs = self.gs.clone();
        let mut group = self.new_node(NodeKind::Group { children: art.into_iter().map(Arc::new).collect(), clip: false }, &gs);
        group.name = Some(NON_NATIVE_ART.into());
        self.foreign_groups.insert(group.id, Foreign::Members(colors));
        self.partly_read.insert(group.id);
        (group.opacity, group.blend, group.isolate, group.knockout, group.knockout_shape) =
            (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
        // An `Xy` before the object was the object's, not its layer's, when the layer's `LB` follows.
        self.layer_state = None;
        let (id, visible) = (group.id, group.visible);
        self.add(group, self.obj_hidden)?;
        self.note_missing_in(id, visible, missing);
        // The state block after its dictionary is its own, as a group's follows its end.
        self.group_ended = true;
        Ok(())
    }

    /// The space for the art of a placed PDF in a symbol ([`Self::image_space`]): `None` without one, and
    /// where there is no room to read the PDF ([`SymbolPdfs`]).
    fn symbol_pdf_space(&mut self) -> Option<Affine> {
        let space = self.image_space()?;
        if !self.symbol_pdfs.has_room() {
            self.symbol_past_pdf_limit();
            return None;
        }
        Some(space)
    }

    /// Leave the symbol out as there is no room to read its placed PDF. That counts as a limit
    /// ([`Self::definition_past_limit`]) where the PDFs of symbols are read at all.
    fn symbol_past_pdf_limit(&mut self) {
        self.definition_past_limit |= self.symbol_pdfs.are_read();
        self.left_out_of_symbol();
    }

    /// Whether the symbol can keep the art of its placed PDF, `shown`, which was read with `warnings`
    /// ([`SymbolPdfs::takes`]). It is left out otherwise.
    fn symbol_takes(&mut self, shown: &Document, warnings: &[String]) -> bool {
        match self.symbol_pdfs.takes(shown) {
            Some(true) if warnings.iter().all(|w| keeps_art(w)) => return true,
            Some(_) => self.left_out_of_symbol(),
            None => self.symbol_past_pdf_limit(),
        }
        false
    }

    /// [`Self::foreign_left_out`] for art past a limit, which a symbol and brush art are left out for.
    fn foreign_past_limit(&mut self, warning: &str) {
        self.definition_past_limit |= self.symbol.is_some() || self.in_brush_art;
        self.foreign_left_out(warning);
    }

    /// Leave non-native art out with `warning`. In a symbol's art, the symbol is left out instead,
    /// and its instances come in as the page draws them. A pattern isn't kept without it
    /// when the page's art can take its place ([`Self::keep_pattern`]).
    fn foreign_left_out(&mut self, warning: &str) {
        self.foreign_incomplete = true;
        self.leave_out_if(!self.gs.hidden);
        self.leave_out_copy(self.obj_hidden);
        if self.symbol.is_some() {
            self.left_out_of_symbol();
        } else {
            self.warn(warning);
        }
    }

    // ---- paths -----------------------------------------------------------------------------

    pub(super) fn path_op(&mut self, w: &str, vals: &[V]) -> Result<(), String> {
        let n = Self::nums(vals);
        let p = |i: usize| -> Option<Point> {
            let at = n.len().checked_sub(i)?;
            Some(Point::new(*n.get(at)?, *n.get(at + 1)?))
        };
        self.points += 1;
        if self.points > MAX_POINTS {
            return Err("a path has too many points".into());
        }
        let current = self.path.elements().last().and_then(|e| e.end_point());
        let kind = if w.starts_with(|c: char| c.is_ascii_lowercase()) { AnchorKind::Smooth } else { AnchorKind::Corner };
        let added = match w {
            "m" => {
                let Some(a) = p(2) else { return Ok(()) };
                self.path.move_to(a);
                return Ok(());
            }
            _ if current.is_none() => false,
            "l" | "L" => match p(2) {
                Some(a) => {
                    self.path.line_to(a);
                    true
                }
                None => false,
            },
            "c" | "C" => match (p(6), p(4), p(2)) {
                (Some(a), Some(b), Some(c)) => {
                    self.path.curve_to(a, b, c);
                    true
                }
                _ => false,
            },
            "v" | "V" => match (current, p(4), p(2)) {
                (Some(cur), Some(b), Some(c)) => {
                    self.path.curve_to(cur, b, c);
                    true
                }
                _ => false,
            },
            _ => match (p(4), p(2)) {
                (Some(a), Some(c)) => {
                    self.path.curve_to(a, c, c);
                    true
                }
                _ => false,
            },
        };
        if added {
            self.path_kinds.push(kind);
        }
        Ok(())
    }

    /// A path left unpainted before a container opens.
    pub(crate) fn end_path_quietly(&mut self) {
        self.path = BezPath::new();
        self.path_kinds.clear();
        self.points = 0;
        self.clip_next = false;
        if let Some(head) = self.symbol.as_mut() {
            (head.missing_fill, head.missing_stroke) = (false, false);
        }
    }

    /// Paint the current path (`op`), as a guide when `guide`.
    pub(super) fn paint(&mut self, op: &str, hidden: bool, guide: bool) -> Result<(), String> {
        let mut bp = std::mem::take(&mut self.path);
        let kinds = std::mem::take(&mut self.path_kinds);
        self.points = 0;
        let clip = std::mem::take(&mut self.clip_next);
        if let Some(i) = self.instance.take() {
            self.set_instance(&i);
        }
        let (fill_gradient, stroke_gradient) = (self.pending_fill.take(), self.pending_stroke.take());
        let unread_gradient = (fill_gradient.as_ref().is_some_and(Result::is_err), stroke_gradient.as_ref().is_some_and(Result::is_err));
        let (fill_paint, stroke_paint) = (fill_gradient.and_then(Result::ok), stroke_gradient.and_then(Result::ok));
        let missing = self.symbol.as_mut().map_or((false, false), |h| (std::mem::take(&mut h.missing_fill), std::mem::take(&mut h.missing_stroke)));
        let (fill, stroke) = match op.to_ascii_lowercase().as_str() {
            "f" => (true, false),
            "s" => (false, true),
            "b" => (true, true),
            _ => (false, false),
        };
        if bp.elements().is_empty() {
            return Ok(());
        }
        self.gs.fill_for.painted(clip && fill && fill_paint.is_none());
        // `1 BB` can still stroke a clipping path a gradient fills ([`Self::stroke_last`]).
        if stroke || !clip || fill_paint.is_none() {
            self.gs.stroke_for.painted(clip && stroke && stroke_paint.is_none());
        }
        if op.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
            close(&mut bp);
        }
        let line = match bp.elements() {
            [PathEl::MoveTo(a), PathEl::LineTo(b)] => Some((*a, *b)),
            _ => None,
        };
        let to_doc = self.space();
        let path = path_data(&(to_doc * bp), &kinds);
        let gs = self.gs.clone();
        // A symbol's art painted with a gradient the file doesn't define is left out.
        if (missing.0 && fill) || (missing.1 && stroke) {
            self.left_out_of_symbol();
        }
        // A gradient instance's paint replaces the missing pattern.
        let unread_fill = fill && self.pending_unread_fill && fill_paint.is_none();
        let unread_stroke = stroke && self.pending_unread_stroke && stroke_paint.is_none();
        let unread = unread_fill || unread_stroke;
        // Without page art to take its place, the path is painted with nothing there: the state still has
        // the paint set before the pattern.
        let or_nothing = |unread: bool, paint: Option<Paint>| if unread && self.leave_out_unread { Some(Paint::None) } else { paint };
        let (fill_paint, stroke_paint) = (or_nothing(unread_fill, fill_paint), or_nothing(unread_stroke, stroke_paint));
        let mut items = Vec::new();
        // A clipping path keeps its fill and its stroke: its fill paints under the art it clips and its stroke over it
        // (`Node::clip_paint`), as the file's PDF part draws them.
        if fill {
            items.push(AppearanceItem::Fill(FillLayer { overprint: gs.overprint_fill, ..FillLayer::new(fill_paint.unwrap_or(gs.fill.clone())) }));
        }
        if stroke {
            let st = self.stroke_layer(stroke_paint.unwrap_or(gs.stroke.clone()), &gs);
            items.push(AppearanceItem::Stroke(st));
        }
        let kind = NodeKind::Path { path, rule: gs.rule, live: None, clipping: clip, guide };
        let mut node = self.new_node(kind, &gs);
        // A ruler guide is written as a straight `(N) *` guide path on its layer, shown or hidden.
        if guide
            && op == "N"
            && !hidden
            && !clip
            && self.pattern.is_none()
            && matches!(self.frames.last(), Some(Frame { kind: Kind::Layer(_), .. }))
            && let Some((a, b)) = line
            && [a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite())
        {
            self.ruler_guides.insert(node.id, (a, b));
        }
        node.appearance = Appearance { items, ..Appearance::default() }.into();
        node.opacity = gs.opacity;
        node.blend = gs.blend;
        node.knockout_shape = gs.knockout_shape;
        if clip && let Some(f) = self.frames.last_mut() {
            f.clips.push(f.children.len());
            self.note_carried_look(node.id, gs.set_in);
        }
        node.edit_attrs(|a| {
            a.note = gs.note.clone().unwrap_or_default();
            a.show_center = gs.show_center;
        });
        let unread_bounds = unread.then(|| node.visual_bounds()).flatten();
        let unread_id = node.id;
        self.add(node, hidden)?;
        let gradient = (fill && unread_gradient.0) || (stroke && unread_gradient.1);
        self.partly_read.extend((unread || gradient).then_some(unread_id));
        self.miss_paints(hidden, unread, gradient);
        if unread {
            self.skip();
        }
        if unread && self.pattern.is_some() {
            // Art in a pattern's definition painted with a pattern it doesn't have: the tile can't be read.
            self.unsupported.insert("pattern fills".into());
        } else if unread && (self.reads_copies(hidden) || gs.hidden || !self.containers_show()) {
            self.hidden_unread.insert("pattern fills".into());
            self.leave_out_if(!gs.hidden);
        } else if unread && self.in_mask() {
            self.unreadable("pattern fills", false);
        } else if unread {
            match unread_bounds {
                Some(b) if sane(b) && b.area() > 0.0 => {
                    if !self.mark_unread("pattern fills".into()) {
                        self.unread.push(unread_id, vec!["pattern fills".into()]);
                    }
                }
                _ => {
                    self.unsupported.insert("pattern fills".into());
                }
            }
        }
        Ok(())
    }

    /// A gradient mesh's `X#` entry `vals`. In a symbol's art, corners are in the space an image's
    /// matrix is in there; a mesh there in a file that doesn't say where the canvas is is unread. In
    /// a pattern's definition they are read in plain art space: no file at hand has a mesh there.
    pub(super) fn mesh_entry(&mut self, vals: &[V]) {
        let to_doc = if self.pattern.is_some() { Some(self.space()) } else { self.image_space() };
        if let Some((m, _)) = self.mesh.as_mut() {
            match to_doc {
                Some(to_doc) => m.entry_in(vals, to_doc, &mut self.names),
                None => m.unread = true,
            }
        }
    }

    /// `/End X!`: the gradient mesh read, as one object.
    pub(super) fn end_mesh(&mut self) -> Result<(), String> {
        let Some((mut m, hidden)) = self.mesh.take() else { return Ok(()) };
        if m.unread || m.patches.is_empty() {
            self.unread_object("gradient meshes it can't read", hidden && self.pattern.is_none());
            return Ok(());
        }
        // One mesh where the patches join up into the grid they say they make; else each patch is
        // a mesh of its own, in a group, up to a number of them.
        let mut one = m.one_mesh();
        if one.is_err() && m.patches.len() > crate::import::ai::mesh::MAX_SEPARATE {
            self.unread_object("gradient meshes it can't read", hidden && self.pattern.is_none());
            return Ok(());
        }
        let names = match &one {
            Ok(mesh) => name_bytes(mesh),
            Err(_) => m.patches.iter().map(name_bytes).sum(),
        };
        self.mesh_link_bytes = self.mesh_link_bytes.saturating_add(names);
        let stitched_without_links = !m.named.is_empty() && one.is_ok() && names == 0;
        self.mixed_inks |= m.mixes_inks() || (stitched_without_links && m.named.iter().any(|n| n.spot));
        if m.links_dropped || stitched_without_links {
            self.warn(MESH_LINKS_LIMIT);
        }
        let meshes = match &mut one {
            Ok(mesh) => std::slice::from_mut(mesh),
            Err(_) => m.patches.as_mut_slice(),
        };
        // The patches join using CMYK colors before spot tints take on their RGB colors.
        settle_links(meshes.iter_mut(), &mut m.named, &m.linked);
        show_tints(meshes.iter_mut(), (&m.named, &m.in_rgb), &self.names);
        // The mesh's color spaces define whether its named swatches are spot or global process.
        self.mesh_spots.extend(m.named);
        let gs = self.gs.clone();
        match one {
            Ok(one) => {
                let mut node = self.new_node(NodeKind::Mesh(one), &gs);
                node.opacity = gs.opacity;
                node.blend = gs.blend;
                node.knockout_shape = gs.knockout_shape;
                self.add(node, hidden)?;
                self.mesh_ended = true;
                return Ok(());
            }
            Err(crate::import::ai::mesh::NotOne::Unjoined) => {
                self.warn("a gradient mesh whose patches don't join up comes in as a group of its patches")
            }
            Err(crate::import::ai::mesh::NotOne::Unplaced) => {}
        }
        let mut patches: Vec<Node> = m.patches.into_iter().map(|p| self.new_node(NodeKind::Mesh(p), &gs)).collect();
        let mut node = match patches.len() {
            1 => patches.pop().unwrap_or_else(|| self.new_node(NodeKind::Group { children: vec![], clip: false }, &gs)),
            _ => self.new_node(NodeKind::Group { children: patches.into_iter().map(Arc::new).collect(), clip: false }, &gs),
        };
        node.opacity = gs.opacity;
        node.blend = gs.blend;
        node.knockout_shape = gs.knockout_shape;
        self.add(node, hidden)?;
        self.mesh_ended = true;
        Ok(())
    }

    /// Stroke the path just painted (`1 BB` or `2 BB`) with the current stroke state, routing it
    /// to the text path's own appearance while inside `Tp` and `TP`. Close its last subpath first
    /// when `close_path` is true (`2 BB`), merging coincident endpoints through the path conversion;
    /// preserve its closure for `1 BB`.
    pub(super) fn stroke_last(&mut self, close_path: bool) {
        if self.in_text_path() {
            self.stroke_text_path(close_path);
            return;
        }
        let gs = self.gs.clone();
        if !self.after_object {
            return;
        }
        let Some(n) = self.frames.last_mut().and_then(|f| f.children.last_mut()) else { return };
        if !matches!(n.kind, NodeKind::Path { .. }) || n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_))) {
            return;
        }
        let clips = matches!(n.kind, NodeKind::Path { clipping: true, .. });
        let hidden = self.hidden_ids.contains(&n.id);
        self.gs.stroke_for.painted(clips);
        // A stroke pattern that isn't read, in a file that leaves out what isn't, strokes with nothing. On an
        // object's copy on `%_` lines it is no part of what shows.
        let unread = self.leave_out_unread && self.pending_unread_stroke;
        if unread {
            self.unreadable("pattern fills", hidden);
        }
        let st = self.stroke_layer(if unread { Paint::None } else { gs.stroke.clone() }, &gs);
        if self.pending_unread_stroke {
            self.miss_pattern(hidden);
        }
        let Some(n) = self.frames.last_mut().and_then(|f| f.children.last_mut()) else { return };
        self.partly_read.extend(self.pending_unread_stroke.then_some(n.id));
        if close_path
            && let NodeKind::Path { path, .. } = &mut n.kind
            && let Some(subpath) = path.subpaths.last_mut()
            && !subpath.closed
        {
            let mut bp = BezPath::new();
            subpath.to_bezpath_into(&mut bp);
            let kinds: Vec<_> = subpath.anchors.iter().skip(1).map(|a| a.kind).collect();
            close(&mut bp);
            if let Some(closed) = path_data(&bp, &kinds).subpaths.pop() {
                *subpath = closed;
            }
            subpath.closed = true;
        }
        let mut a = (*n.appearance).clone();
        a.items.push(AppearanceItem::Stroke(st));
        n.appearance = a.into();
    }

    /// A stroke of `paint` with graphics state `gs`'s weight, caps, joins, miter limit, dashes and
    /// overprint, its weight and dashes at the scale the art is read at ([`Self::space_scale`]).
    pub(super) fn stroke_layer(&mut self, paint: Paint, gs: &GState) -> StrokeLayer {
        let k = self.space_scale();
        let mut st = StrokeLayer::new(paint, gs.line_width() * k);
        st.cap = gs.cap;
        st.join = gs.join;
        st.miter_limit = gs.miter;
        st.dash = gs.dash.clone().map(|mut d| {
            d.scale(k);
            d
        });
        st.overprint = gs.overprint_stroke;
        st.keep_in_range();
        st
    }

    pub(super) fn set_instance(&mut self, i: &Instance) {
        let mut to_doc = self.space();
        // In a pattern's definition a gradient's `Xm` and `Bm` are written y down about the canvas point of art space's
        // origin, as the file's PDF part draws them; in a symbol's, as the instances in its art are, an envelope's
        // contents' included (which `space` moves alone). `space` has that turn already for a symbol whose art is
        // in art space.
        if (self.pattern.is_some() || self.symbol.as_ref().is_some_and(|head| !head.art_space))
            && i.has_matrix()
            && let Some(t) = self.template
        {
            if self.pattern.is_none() && !self.envelope_blocks.is_empty() {
                to_doc = Affine::IDENTITY;
            }
            let (cx, cy) = ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0);
            to_doc *= Affine::new([1.0, 0.0, 0.0, -1.0, CANVAS_CENTRE - cx, CANVAS_CENTRE + cy]);
        }
        let paint = i.paint(&self.gradients, &self.global_names, to_doc);
        if let Some(head) = self.symbol.as_mut() {
            let missing = if i.stroke { &mut head.missing_stroke } else { &mut head.missing_fill };
            *missing = paint.is_none();
        }
        let pending = if i.stroke { &mut self.pending_stroke } else { &mut self.pending_fill };
        match paint {
            Some(p) => *pending = Some(Ok(p)),
            None => {
                pending.get_or_insert(Err(()));
                let name = i.name.as_deref().map(super::obj::paint_text).unwrap_or_default();
                self.warn(&format!("gradient “{name}” isn't defined in the file: a plain colour stands in for it"));
            }
        }
    }

    // ---- images ----------------------------------------------------------------------------

    /// The samples after `XI`, its operands on the stack; `hidden` when they are on `%_` lines.
    pub(super) fn image(&mut self, data: &[u8], hidden: bool) -> Result<(), String> {
        let vals = self.operands();
        // Operands that came before an `XI` on their own line are this image's, unless it has its own:
        // then they are those of an image before it, whose samples nothing ended, which isn't read.
        if vals.iter().any(|v| matches!(v, V::Arr(_))) && self.raster.as_ref().is_some_and(|r| r.operands.is_some()) {
            self.images_incomplete = true;
            self.count_open_image();
            if let Some(r) = self.raster.as_mut() {
                r.operands = None;
            }
        }
        let vals = self.raster.as_mut().and_then(|r| r.operands.take()).unwrap_or(vals);
        self.image_hidden = hidden;
        let read = self.image_from(vals, data, false);
        self.image_hidden = false;
        read
    }

    /// The matrix and the numbers of an image's operands (`[a b c d tx ty] llx lly urx ury w h bits
    /// ImageType AlphaChannelCount reserved bin-ascii ImageMask`, as `XI` and `XF` take them); `None`
    /// without a matrix or with fewer numbers than up to the encoding (bin-ascii).
    fn image_operands(vals: &[V]) -> Option<(Vec<f64>, Vec<f64>)> {
        let m = vals.iter().find_map(|v| if let V::Arr(a) = v { Some(Self::nums(a)) } else { None })?;
        let n = Self::nums(vals);
        (n.len() >= 11).then_some((m, n))
    }

    /// `XG` (`w`, which names the file of the image after it) or `XF` (that image), with their
    /// operands `vals`. Before the art, the setup's procedures run: there they do nothing.
    pub(super) fn image_link_op(&mut self, w: &str, vals: Vec<V>, hidden: bool) -> Result<(), String> {
        if self.frames.is_empty() {
            return Ok(());
        }
        if w == "XG" {
            self.image_link = Self::image_link(&vals);
            return Ok(());
        }
        if let Some(raster) = &mut self.raster {
            raster.header_read = true;
        }
        self.image_hidden = hidden;
        let read = self.linked_image(vals, hidden);
        self.image_hidden = false;
        read
    }

    /// The file `XG`'s operands (`(path) modified`) name; `None` for operands of another shape or
    /// an empty path.
    fn image_link(vals: &[V]) -> Option<String> {
        match vals {
            [.., V::Str(path), V::Num(_)] if !path.is_empty() => Some(super::obj::text(path)),
            _ => None,
        }
    }

    /// The bytes of samples (colour and alpha) that the image of `XI` operands `vals` reads: 0 when
    /// it isn't read (operands missing, or past the hard limits).
    pub(super) fn sample_bytes(&self, vals: &[V]) -> usize {
        let space = self.raster.as_ref().and_then(|r| r.space.clone()).unwrap_or_default();
        let n = Self::nums(vals);
        let [_, _, _, _, w, h, bits, kind, alpha, ..] = n.as_slice() else { return 0 };
        let shape = Shape { w: *w as u64, h: *h as u64, channels: channels(&space, *kind) as u64, bits: *bits as u64, alpha: *alpha > 0.0 };
        match (shape.step(&Limits::get()), shape.lens()) {
            (Some(_), Some((colour, alpha))) => usize::try_from(colour + alpha).unwrap_or(0),
            _ => 0,
        }
    }

    /// An image of operands `vals` and samples `data` (`decoded`: bytes already, whatever the
    /// operands say).
    pub(super) fn image_from(&mut self, vals: Vec<V>, data: &[u8], decoded: bool) -> Result<(), String> {
        if let Some(raster) = &mut self.raster {
            raster.header_read = true;
        }
        // A file `XG` named before this image isn't the file of a later `XF`.
        self.image_link = None;
        let space = self.raster.as_ref().and_then(|r| r.space.clone()).unwrap_or_default();
        let Some((m, n)) = Self::image_operands(&vals) else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let [_, _, _, _, w, h, bits, kind, alpha, _, binary, rest @ ..] = n.as_slice() else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        // ImageMask 1: the image is transparent and takes a color (version 7 specification §8.1).
        let image_mask = rest.first() == Some(&1.0);
        let (w, h) = (*w as u64, *h as u64);
        if w == 0 || h == 0 || ![1.0, 8.0].contains(bits) {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        }
        let channels = channels(&space, *kind);
        // The size is checked before anything is decoded or allocated.
        let shape = Shape { w, h, channels: channels as u64, bits: *bits as u64, alpha: *alpha > 0.0 };
        let (Some(k), Some((need, alpha_len))) = (shape.step(&Limits::for_channels(channels)), shape.lens()) else {
            return self.too_large_image(&m, w, h);
        };
        // Within the limits, these fit in memory (see `Limits::bytes`).
        let (need, alpha_len) = (need as usize, alpha_len as usize);
        let hex;
        let data = if *binary == 0.0 && !decoded {
            let (max, mut half) = (need + alpha_len, None);
            let mut out = Vec::with_capacity(max.min(data.len() / 2));
            raster::push_hex(&mut out, &mut half, data, max);
            raster::end_hex(&mut out, half, max);
            hex = out;
            hex.as_slice()
        } else {
            data
        };
        let row = shape.row().unwrap_or(0) as usize;
        // An alpha channel follows the colour samples, one byte a pixel.
        let (Some(samples), opacity) = (data.get(..need), data.get(need..need.saturating_add(alpha_len))) else {
            self.image_left_out(IMAGE_CUT_SHORT);
            return Ok(());
        };
        if alpha_len > 0 && opacity.is_none() {
            self.images_incomplete = true;
        }
        let opacity = opacity.filter(|_| alpha_len > 0);
        // An image in one ink's Separation space (`XC`) comes in as a grayscale image of the ink,
        // black at 100 %, that the ink colorizes, as a Separation image opens from a PDF; its alpha
        // channel becomes its opacity mask. The number in ImageMask's place says how its samples
        // read. In the files seen so far it is 2 or 3 after `XC`. With 2 a sample is the gray the ink
        // shows, 0 at 100 % (the PDF part's Separation image of the same art holds 255 minus each
        // sample), so it's kept as it is. With 3 it is the ink's tint, 255 (or a set bit) at 100 %
        // (the PDF part's image holds the same bytes), so it's inverted. Any other number, or none,
        // is read as tints too, as before 2 was told apart: no file seen so far shows how it reads.
        let ink = if channels == 1 && !image_mask { self.raster.as_mut().and_then(|r| r.ink.take()) } else { None };
        let gray_levels = rest.first() == Some(&2.0);
        let inverted;
        let samples = if ink.is_some() && !gray_levels {
            inverted = samples.iter().map(|b| !b).collect::<Vec<u8>>();
            inverted.as_slice()
        } else {
            samples
        };
        let ink = ink.map(|(paint, named)| {
            // Its colour counts toward the document's colour model, as a fill's does (Registration
            // says nothing of it).
            let registration = matches!(&paint, Paint::Solid { swatch: Some(s), .. } if s == vectorcraft_color::swatch::REGISTRATION);
            match paint.color().filter(|_| !registration) {
                Some(vectorcraft_color::Color::Rgb { .. }) => self.rgb_colors += 1,
                Some(vectorcraft_color::Color::Cmyk { .. }) => self.cmyk_colors += 1,
                _ => {}
            }
            self.spots.extend(named);
            paint
        });
        let gray1 = *bits == 1.0 && channels == 1 && opacity.is_none();
        let mask = image_mask && channels == 1 && *bits == 1.0;
        // Small 8-bit gray images keep the same channels as large ones. An image
        // in one ink still needs the colorization below.
        let gray8 = channels == 1 && *bits == 8.0 && !image_mask && ink.is_none();
        // 1-bit CMYK images keep their ink amounts at every size, so they show as a fill in the same
        // inks does, whatever CMYK space the document is shown through.
        let cmyk1 = channels == 4 && *bits == 1.0;
        if k > 1 || w * h > raster::SMALL || (gray1 && !image_mask) || gray8 || cmyk1 {
            // An image mask keeps the color that colorizes it, an ink image its ink.
            let colorize = if mask { Some(self.mask_paint()) } else { ink };
            let nodes = self.nodes;
            let read = self.large_image(samples, opacity, shape, k, &m, colorize);
            self.mask_tail = mask && (self.mask_tail || self.nodes > nodes);
            return read;
        }
        // CMYK samples keep their ink amounts as a CMYK TIFF, as the PDF importer keeps a CMYK
        // image's, and an alpha channel that hides part of the image becomes its opacity mask.
        if channels == 4 {
            // One that can't be encoded is left to the page's art, as a large image is.
            return match Inks::new(w as u32, h as u32, samples.to_vec()).and_then(|i| i.into_cmyk_tiff(None, None)) {
                Some(blob) => self.add_raster(blob, Samples::Own, opacity, &m, (w as u32, h as u32), None),
                None => self.too_large_image(&m, w, h),
            };
        }
        if mask {
            let paint = self.mask_paint();
            let nodes = self.nodes;
            let read = self.colorized_raster(samples, (row, 1), opacity, &m, (w as u32, h as u32), paint);
            self.mask_tail |= self.nodes > nodes;
            return read;
        }
        if let Some(paint) = ink {
            return self.colorized_raster(samples, (row, *bits as u8), opacity, &m, (w as u32, h as u32), paint);
        }
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let line = samples.get(y * row..(y + 1) * row).unwrap_or_default();
            for x in 0..w as usize {
                // A 1-bit row holds each pixel's channels in turn, a bit each, padded to a whole
                // byte (`row`); a set bit is the channel at full strength (255).
                let s = |c: usize| {
                    let i = x * channels + c;
                    if *bits == 1.0 { line.get(i / 8).map_or(0, |b| ((b >> (7 - i % 8)) & 1) * 255) } else { line.get(i).copied().unwrap_or(0) }
                };
                let px = match channels {
                    1 => [s(0); 3],
                    _ => [s(0), s(1), s(2)],
                };
                let a = opacity.and_then(|o| o.get(y * w as usize + x)).copied().unwrap_or(255);
                rgba.extend_from_slice(&[px[0], px[1], px[2], a]);
            }
        }
        let Ok(img) = craft_image_codecs::Image::from_raw(
            w as u32,
            h as u32,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            rgba,
        ) else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let Some(png) = crate::import::png(&img) else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let samples = if channels == 3 { Samples::Rgb } else { Samples::ReadAsRgb };
        self.add_raster(ImageBlob::new("image/png", png), samples, None, &m, (w as u32, h as u32), None)
    }

    /// A one-channel image (`samples` of `bits` bits, `row` bytes a row) as a grayscale image
    /// colorized with `paint`: a 1-bit gray image whose ImageMask is 1, with the fill color (its 0
    /// bits, which open black with ImageMask 0, take that color, and its 1 bits are transparent; a
    /// fill that isn't a solid color colorizes it black), or an ink's gray levels with the ink.
    fn colorized_raster(
        &mut self,
        samples: &[u8],
        (row, bits): (usize, u8),
        alpha: Option<&[u8]>,
        m: &[f64],
        (w, h): (u32, u32),
        paint: Paint,
    ) -> Result<(), String> {
        let mut gray = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h as usize {
            let line = samples.get(y * row..(y + 1) * row).unwrap_or_default();
            for x in 0..w as usize {
                let v = if bits == 1 { line.get(x / 8).map_or(0, |b| ((b >> (7 - x % 8)) & 1) * 255) } else { line.get(x).copied().unwrap_or(0) };
                gray.push(v);
            }
        }
        let written = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, gray)
            .ok()
            .and_then(|img| crate::import::png(&img));
        let Some(png) = written else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        self.add_raster(ImageBlob::new("image/png", png), Samples::Own, alpha, m, (w, h), Some(paint))
    }

    /// The color that colorizes an image mask: the fill color, or the document's black
    /// ([`UNSET_BLACK`]) when the fill isn't a solid color.
    fn mask_paint(&mut self) -> Paint {
        self.gs.used_by_art();
        match &self.gs.fill {
            p @ Paint::Solid { .. } => p.clone(),
            _ => Paint::solid(UNSET_BLACK),
        }
    }

    /// `N` after an image mask's `%AI5_EndRaster`: Illustrator didn't colorize it (it writes `F`
    /// when it does), and the page paints it black, whatever fill an earlier object left in
    /// effect. It stays an image mask, colorized in the document's black ([`UNSET_BLACK`]).
    pub(super) fn uncolorized_mask(&mut self) {
        self.mask_tail = false;
        if !self.image_tail {
            return;
        }
        if let Some(n) = self.last_object()
            && matches!(n.kind, NodeKind::Image(_))
            && n.extras().colorize.is_some()
        {
            n.extras_mut().colorize = Some(Box::new(Paint::solid(UNSET_BLACK)));
            n.extras_mut().colorize_overprint = false;
        }
    }

    /// `XF` (§8.2): an image whose pixels are in the file the `XG` before it names becomes a linked
    /// image of that file, of its `w` × `h` pixels placed as the matrix maps them, as `XI` places an
    /// image. The data keeps no pixels or preview of it, so a placeholder is spread over those pixels
    /// until its file is found. A 1-bit image mask is colorized as `XI` colorizes one. One without
    /// that file name, or whose operands `XI` couldn't read (no
    /// matrix, too few numbers, no pixels, or samples of other than 1 or 8 bits), is left out with a
    /// warning. No pixels are read, so its size isn't held to the limit on `XI`'s samples.
    fn linked_image(&mut self, vals: Vec<V>, hidden: bool) -> Result<(), String> {
        let path = self.image_link.take();
        let operands = Self::image_operands(&vals);
        let (Some(path), Some((m, n))) = (path, operands) else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let (&[a, b, c, d, tx, ty], &[_, _, _, _, w, h, bits, ..]) = (m.as_slice(), n.as_slice()) else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        if !(1.0..=MAX_SIDE).contains(&w) || !(1.0..=MAX_SIDE).contains(&h) || ![1.0, 8.0].contains(&bits) {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        }
        let (w, h) = (w as u32, h as u32);
        let Some(to_doc) = self.image_space() else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let xf = to_doc * Affine::new([a, b, c, d, tx, ty]) * FLIP;
        if !xf.as_coeffs().iter().all(|v| v.is_finite()) || xf.determinant().abs() < 1e-12 {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        }
        // A 1-bit image mask (ImageMask 1) keeps the color that colorizes it once its file is relinked.
        let image_mask = bits == 1.0 && n.get(7) == Some(&1.0) && n.get(11) == Some(&1.0);
        let colorize = image_mask.then(|| self.mask_paint());
        if self.add_placeholder(LinkInfo::new(path), (w, h), xf, colorize, hidden)? {
            self.mask_tail = image_mask;
        } else {
            self.image_left_out(IMAGE_UNREAD);
        }
        Ok(())
    }

    /// A linked image of the file `link`, `w` × `h` pixels placed by `xf`, that shows a placeholder
    /// until its file is found. `false` when no placeholder can be made.
    fn add_placeholder(&mut self, link: LinkInfo, (w, h): (u32, u32), xf: Affine, colorize: Option<Paint>, hidden: bool) -> Result<bool, String> {
        let area = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        let Some(blob) = self.placeholder_over(area, hidden) else { return Ok(false) };
        let key = linked_key(&blob, &link.path);
        self.doc.images.entry(key.clone()).or_insert(blob);
        let im = ImageObject { key, width: w, height: h, xf, link: Some(link), placement: Default::default(), pixels: None };
        self.placeholder_images.push(NodeId(self.doc.peek_next_id()));
        self.add_image_colorized(im, None, colorize, hidden)?;
        Ok(true)
    }

    /// The placeholder that the next object, a linked one over `area` (the document's coordinates),
    /// shows until its file is found, noted in the open result. `None` when none can be made.
    fn placeholder_over(&mut self, area: Rect, hidden: bool) -> Option<ImageBlob> {
        // The placeholder is all the document has of the file: what a missing link shows.
        let bytes = Arc::new(missing_placeholder()?);
        self.warn(LINKED_PLACEHOLDERS);
        // A PostScript page doesn't draw the placeholder: there its pixels are left out of the
        // comparisons with the page.
        if !hidden && !self.gs.hidden && self.containers_show() {
            self.placeholders.push((NodeId(self.doc.peek_next_id()), area));
        }
        Some(ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() })
    }

    /// A placed file that the program of a legacy format file names without its bytes or a preview, which
    /// the program's page doesn't draw, or a raster file that the page doesn't show either
    /// ([`Self::place_without_preview`]): it shows a placeholder over its box `b`, which `m` takes
    /// into art space. A raster file (`raster`) is a linked image, its rows running down from the
    /// box's `lly`. An EPS file, whose rows run down from the box's `ury`, is a placed document, as is
    /// a file with the name of a PDF or `.ai` file. Whether it could be placed.
    fn place_without_pixels(&mut self, m: Affine, b: Rect, raster: bool, link: LinkInfo, hidden: bool) -> Result<bool, String> {
        let (width, height) = (b.width(), b.height());
        let from_top_left = if raster { Affine::translate(b.origin().to_vec2()) } else { Affine::new([1.0, 0.0, 0.0, -1.0, b.x0, b.y1]) };
        let xf = self.space() * m * from_top_left;
        let area = xf.transform_rect_bbox(Rect::new(0.0, 0.0, width, height));
        if !sane(area) || xf.determinant().abs() < 1e-12 {
            return Ok(false);
        }
        if raster && !document_named(&link.path) {
            let pixels = |side: f64| side.round().clamp(1.0, MAX_SIDE) as u32;
            let (w, h) = (pixels(width), pixels(height));
            let xf = xf * Affine::scale_non_uniform(width / f64::from(w), height / f64::from(h));
            return self.add_placeholder(link, (w, h), xf, None, hidden);
        }
        let Some(blob) = self.placeholder_over(area, hidden) else { return Ok(false) };
        let preview_key = linked_key(&blob, &link.path);
        let key = key_for(&preview_key, 1, false, PageBox::Crop);
        let link = LinkInfo { page: Some(1), ..link };
        self.wait_for_page(&key, Some(preview_key), (width, height), !self.doc.images.contains_key(&key));
        let placed = PlacedDocument { link, key, bounding: false, page_box: PageBox::Crop, width, height, xf, placement: Default::default() };
        self.add_placed_eps(placed, blob, hidden)?;
        Ok(true)
    }

    /// An image of `s` past [`raster::SMALL`] pixels, or reduced by the step `k`, or 1-bit gray:
    /// 1-bit gray at full size is a 1-bit PNG of its rows as they are; other images keep their
    /// channels a byte each (gray or RGB in a PNG with the alpha channel, CMYK in a TIFF with the
    /// alpha channel as its opacity mask), averaged over blocks of `k` × `k` pixels. The matrix
    /// `m` places the image where its full size would be.
    fn large_image(&mut self, samples: &[u8], opacity: Option<&[u8]>, s: Shape, k: u64, m: &[f64], colorize: Option<Paint>) -> Result<(), String> {
        let (ow, oh) = (s.w.div_ceil(k) as u32, s.h.div_ceil(k) as u32);
        if k == 1 && s.bits == 1 && s.channels == 1 && opacity.is_none() {
            let Some(png) = raster::gray1_png(samples, ow, oh, s.row().unwrap_or(0) as usize) else {
                return self.too_large_image(m, s.w, s.h);
            };
            return self.add_raster(ImageBlob::new("image/png", png), Samples::Own, None, m, (ow, oh), colorize);
        }
        let cmyk = s.channels == 4;
        // A colorized image's alpha channel becomes its opacity mask, as at its full size: a
        // grayscale image whose pixels have alpha takes only a spot color, black or white.
        let inline = !cmyk && colorize.is_none();
        let (pixels, mask) = raster::reduce(samples, opacity, s, k, inline);
        let blob = if cmyk {
            Inks::new(ow, oh, pixels).and_then(|i| i.into_cmyk_tiff(None, None))
        } else {
            let layout = match (s.channels, inline && opacity.is_some()) {
                (1, false) => craft_image_codecs::ChannelLayout::Gray,
                (1, true) => craft_image_codecs::ChannelLayout::GrayA,
                (_, false) => craft_image_codecs::ChannelLayout::Rgb,
                (_, true) => craft_image_codecs::ChannelLayout::Rgba,
            };
            craft_image_codecs::Image::from_raw(ow, oh, layout, craft_image_codecs::SampleType::U8, pixels)
                .ok()
                .and_then(|img| crate::import::png(&img))
                .map(|png| ImageBlob::new("image/png", png))
        };
        // One that can't be encoded is left to the page's art, as one past the hard limits.
        let Some(blob) = blob else {
            return self.too_large_image(m, s.w, s.h);
        };
        // Each pixel as read stands for a block of the full size's.
        let (sx, sy) = (s.w as f64 / f64::from(ow), s.h as f64 / f64::from(oh));
        let m: Vec<f64> = match m {
            [a, b, c, d, tx, ty] => vec![a * sx, b * sx, c * sy, d * sy, *tx, *ty],
            other => other.to_vec(),
        };
        if k > 1 {
            self.warn(&format!("an embedded image of {} × {} pixels was reduced to {ow} × {oh} pixels to keep the layers", s.w, s.h));
        }
        let samples = if s.channels == 3 { Samples::Rgb } else { Samples::Own };
        self.add_raster(blob, samples, mask.as_deref(), &m, (ow, oh), colorize)
    }

    /// An image of `w` × `h` pixels past the hard limits, which matrix `m` maps into art space: a
    /// box for the page's art to replace ([`Reader::unread_box`]), or, without page art, left out
    /// with a note. On `%_` lines the image's drawn look shows it, and the box goes where the image
    /// has one ([`Reader::note_large_copy`]).
    fn too_large_image(&mut self, m: &[f64], w: u64, h: u64) -> Result<(), String> {
        if !self.page_art {
            self.image_left_out(IMAGE_TOO_LARGE);
            return Ok(());
        }
        let [a, b, c, d, tx, ty] = m else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let xf = self.space() * Affine::new([*a, *b, *c, *d, *tx, *ty]) * FLIP;
        let bounds = xf.transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        let boxed = self.unread_box(LARGE_IMAGES, bounds, false)?;
        // One in a dictionary has no box, and is counted already.
        if self.image_hidden && !self.in_dictionary() {
            self.note_large_copy(boxed);
        }
        self.unread_image_tail();
        Ok(())
    }

    /// An image that isn't read came last. What ends its raster, the `F` after an image mask's too, leaves the box in its
    /// place the last object, as it does an image, and leaves the style marker after a copy on `%_` lines that copy's.
    fn unread_image_tail(&mut self) {
        self.image_tail = self.after_object || self.after_unread_object;
        self.mask_tail = self.image_tail;
    }

    /// Add the image `blob` (`w` × `h` pixels), which the matrix `m` maps into art space, with
    /// `alpha` (its alpha channel, one byte a pixel) as its opacity mask when it hides part of the
    /// image, and `colorize` as the color that colorizes it. It is on `%_` lines when its samples
    /// are ([`Self::image`]).
    fn add_raster(
        &mut self,
        blob: ImageBlob,
        samples: Samples,
        alpha: Option<&[u8]>,
        m: &[f64],
        (w, h): (u32, u32),
        colorize: Option<Paint>,
    ) -> Result<(), String> {
        // The matrix is an art-space matrix (y up) applied to the pixels with their rows running
        // downwards, (u, -v): pixels → (u, -v) → art space. Flipping the matrix's result instead
        // gives the same place only when the image isn't rotated (b = c = 0).
        let [a, b, c, d, tx, ty] = m else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let Some(to_doc) = self.image_space() else {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        };
        let xf = to_doc * Affine::new([*a, *b, *c, *d, *tx, *ty]) * FLIP;
        if !xf.as_coeffs().iter().all(|v| v.is_finite()) || xf.determinant().abs() < 1e-12 {
            self.image_left_out(IMAGE_UNREAD);
            return Ok(());
        }
        let mask = alpha.and_then(|a| self.alpha_mask(a, w, h, xf));
        let mut key = blob.content_key();
        match samples {
            Samples::Rgb => {
                self.rgb_rasters.insert(key.clone());
            }
            Samples::ReadAsRgb => key.push_str(READ_AS_RGB),
            Samples::Own => {}
        }
        self.doc.images.entry(key.clone()).or_insert(blob);
        let im = ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None };
        // An image on `%_` lines is the copy of a styled object, as the other objects there are.
        self.add_image_colorized(im, mask, colorize, self.image_hidden)
    }

    /// Leave the image out with `warning`. In a symbol's art, the symbol is not read whole,
    /// so its instances come in as the page draws them. Mark the pattern tile or symbol
    /// being read as incomplete.
    fn image_left_out(&mut self, warning: &str) {
        self.images_incomplete = true;
        self.skip();
        self.leave_out_if(!self.gs.hidden);
        self.leave_out_copy(self.image_hidden);
        self.unread_image_tail();
        if self.symbol.is_some() {
            self.left_out_of_symbol();
        } else {
            self.warn(warning);
        }
    }

    /// Note art of a symbol's definition that is left out: the symbol isn't kept, and its
    /// instances come in as the page draws them, within the box of the art that is read.
    pub(super) fn left_out_of_symbol(&mut self) {
        if let Some(head) = self.symbol.as_mut() {
            head.left_out = true;
        }
    }

    /// An image's alpha channel (`w` × `h` bytes) as a grayscale image over the image (`xf`): its
    /// opacity mask, as in PDF import. `None` when it hides nothing.
    fn alpha_mask(&mut self, alpha: &[u8], w: u32, h: u32, xf: Affine) -> Option<OpacityMask> {
        if alpha.iter().all(|v| *v == 255) {
            return None;
        }
        let raw =
            craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, alpha.to_vec())
                .ok()?;
        let png = crate::import::png(&raw)?;
        let blob = ImageBlob::new("image/png", png);
        let key = blob.content_key();
        self.doc.images.entry(key.clone()).or_insert(blob);
        let art = Node::new(
            self.doc.alloc_id(),
            NodeKind::Image(Box::new(ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None })),
        );
        Some(OpacityMask::new(art, true))
    }

    /// Add an image object with the state's transparency.
    fn add_image(&mut self, im: ImageObject, hidden: bool) -> Result<(), String> {
        self.add_image_masked(im, None, hidden)
    }

    /// Add an image object with the state's transparency and `mask` as its opacity mask.
    fn add_image_masked(&mut self, im: ImageObject, mask: Option<OpacityMask>, hidden: bool) -> Result<(), String> {
        self.add_image_colorized(im, mask, None, hidden)
    }

    /// Add an image object with the state's transparency, `mask` as its opacity mask and
    /// `colorize` as the color that colorizes it, which overprints while the fill overprint (`O`)
    /// in force is on.
    fn add_image_colorized(&mut self, im: ImageObject, mask: Option<OpacityMask>, colorize: Option<Paint>, hidden: bool) -> Result<(), String> {
        let gs = self.gs.clone();
        let mut node = self.new_node(NodeKind::Image(Box::new(im)), &gs);
        node.opacity = gs.opacity;
        node.blend = gs.blend;
        node.knockout_shape = gs.knockout_shape;
        if mask.is_some() {
            self.alpha_masked.insert(node.id);
        }
        node.extras_mut().mask = mask.map(Box::new);
        node.extras_mut().colorize_overprint = colorize.is_some() && gs.overprint_fill;
        node.extras_mut().colorize = colorize.map(Box::new);
        self.add(node, hidden)?;
        self.image_tail = self.after_object;
        self.mask_tail = false;
        Ok(())
    }

    /// `~`: the placed file read since `%AI5_BeginPlace` becomes a linked image in its place that
    /// shows the preview the data keeps of it, as a linked image whose file is missing does. An EPS
    /// file whose bytes the data includes becomes a placed document when it can be read as one
    /// ([`Self::placed_eps`]); one with a preview is a linked image until the importer has settled where
    /// placed files go ([`PlacedEps`]). A named file in a legacy program with no preview or retained bytes
    /// shows a placeholder ([`Self::place_without_pixels`]). For any other file without a preview or
    /// readable bytes, see [`Self::place_without_preview`]. One without a path or a matrix isn't read.
    /// Included bytes that a link doesn't keep are noted ([`PLACED_COPIES_LEFT_OUT`]).
    pub(super) fn end_place(&mut self, hidden: bool) -> Result<(), String> {
        self.skip();
        // Where a symbol's art puts a placed file's pixels isn't known.
        if self.symbol.is_some() {
            self.place = None;
            self.left_out_of_symbol();
            return Ok(());
        }
        let mut deferred = None;
        let included = self.place.as_ref().is_some_and(|p| p.included);
        let (m, b, path, png, w, h, folder) = match self.place.take() {
            Some(Place { broken: true, .. }) => {
                self.unread_object(PLACED_FILES, hidden);
                return Ok(());
            }
            Some(Place { matrix: Some(m), bounds: Some(b), path, document: Some(eps), preview, folder, .. })
                // A file without a bounding box of its own has its art read on a page of another
                // size, which the placed box can't be matched to.
                // One named `.ai` or `.ait` is read with the artboard its header gives rather than
                // its bounding box, so it isn't read either. Bytes that don't read as an EPS file
                // leave it as a placed file without them: its preview, or an unread one.
                if !path.is_empty()
                    && !ai_named(&path)
                    && is_postscript(&eps)
                    // A native document's artboard, rather than its bounding box, frames what the loader reads.
                    && !native_eps(&eps)
                    && crate::dcs::read(&eps).is_none()
                    && sane(b)
                    && b.width() > 0.0
                    && b.height() > 0.0
                    && eps_box(&eps).is_some()
                    && self.read_included(&eps)? =>
            {
                let Some((placed, blob)) = self.placed_eps(m, path.clone(), eps, folder.clone(), hidden) else { return Ok(()) };
                if let Some((png, w, h)) = preview {
                    // A reader of its own reads pattern and brush art, whose placed files stay
                    // where they are: there the placed document goes in at once.
                    if self.pattern.is_some() {
                        return self.add_placed_eps(placed, blob, hidden);
                    }
                    deferred = Some((placed, blob));
                    (m, b, path, png, w, h, folder)
                } else {
                    return self.add_placed_eps(placed, blob, hidden);
                }
            }
            Some(Place { matrix: Some(m), bounds: Some(b), path, preview: Some((png, w, h)), folder, .. }) if !path.is_empty() => {
                (m, b, path, png, w, h, folder)
            }
            // The page of a legacy program has no art for this named file.
            Some(Place { matrix: Some(m), bounds: Some(b), path, document: None, named: true, unterminated: false, raster, folder, .. })
                if self.legacy_program && !path.is_empty() && sane(b) && b.width() > 0.0 && b.height() > 0.0 =>
            {
                return self.place_legacy_placeholder(m, b, raster, linked_file(path, folder.as_deref()), hidden, included);
            }
            other => return self.place_without_preview(other.unwrap_or_default(), hidden),
        };
        // The file's pixels (y down) start at the canvas point of art space's origin (the box's own
        // corner when the file doesn't say where the canvas is); the preview's are spread over them.
        let centre = self.template.map(|t| ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0));
        let origin = centre.map_or(b.origin(), |(x, y)| Point::new(CANVAS_CENTRE - x, CANVAS_CENTRE + y));
        let (sx, sy) = (b.width() / f64::from(w), b.height() / f64::from(h));
        let over_file = Affine::translate(origin.to_vec2()) * Affine::scale_non_uniform(sx, sy);
        // Many files put the pixels at the box's own corner instead: that placement is kept for
        // when the layers don't draw as the page does with this one (a move in the preview's
        // pixels, which later moves of the image keep).
        let to_corner = b.origin() - origin;
        let elsewhere = (to_corner.hypot() > 0.01 && sx.abs() > 1e-12 && sy.abs() > 1e-12)
            .then(|| Affine::translate((to_corner.x / sx, to_corner.y / sy)))
            .filter(|a| a.as_coeffs().iter().all(|v| v.is_finite()));
        let xf = self.space() * m * over_file;
        if !xf.as_coeffs().iter().all(|v| v.is_finite()) || xf.determinant().abs() < 1e-12 {
            // An included EPS file is still read when its preview can't be placed.
            if let Some((placed, blob)) = deferred {
                return self.add_placed_eps(placed, blob, hidden);
            }
            self.unread_object(PLACED_FILES, hidden);
            return Ok(());
        }
        // The preview is all the document has of the file: what a missing link shows.
        let bytes = Arc::new(png);
        let blob = ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() };
        let key = linked_key(&blob, &path);
        let fresh = !self.doc.images.contains_key(&key);
        self.doc.images.entry(key.clone()).or_insert(blob);
        // An included EPS file shows its preview only until the importer puts its placed document there.
        if deferred.is_none() {
            self.mixed_inks = true;
            self.warn(LINKED_PREVIEWS);
            if included {
                self.warn(PLACED_COPIES_LEFT_OUT);
            }
        }
        let id = NodeId(self.doc.peek_next_id());
        let shift = elsewhere.filter(|_| self.placed_elsewhere.len() < MAX_PLACED_ELSEWHERE);
        self.placed_elsewhere.extend(shift.map(|shift| (id, shift)));
        self.wait_for_page(&key, None, (b.width(), b.height()), fresh);
        let link = linked_file(path, folder.as_deref());
        self.add_image(ImageObject { key, width: w, height: h, xf, link: Some(link), placement: Default::default(), pixels: None }, hidden)?;
        if shift.is_some() || deferred.is_some() {
            self.mark_placed(id);
        }
        if let Some((placed, blob)) = deferred {
            self.placed_eps.push(PlacedEps { id, placed, blob });
        }
        Ok(())
    }

    /// A placed file with no preview, and no bytes that can be read. Where it shows, a box stands for it: the page's art
    /// takes its place, or it becomes a linked image with the picture that the page has of it ([`UnreadLink`]). A raster
    /// file that doesn't show, that is on a layer the page doesn't draw ([`Reader::containers_on_page`]), or whose data
    /// has no page, is a linked image with a placeholder. Any other isn't read.
    fn place_without_preview(&mut self, place: Place, hidden: bool) -> Result<(), String> {
        let shows = !hidden && !self.gs.hidden && self.containers_show() && !self.leave_out_unread;
        let boxed = place.matrix.zip(place.bounds).filter(|(_, b)| sane(*b) && b.area() > 0.0);
        // What a compound path, a pattern or an opacity mask holds isn't a linked image of its own.
        let apart = self.pattern.is_none() && !self.in_compound() && !self.in_mask();
        let link = raster_link(place).filter(|_| apart && boxed.is_some_and(|(_, b)| b.width() > 0.0));
        let over_page = shows && (link.is_none() || self.containers_on_page());
        let read = match (boxed, link) {
            (Some((m, b)), link) if over_page => self.box_placed_file(m, b, link)?,
            (Some((m, b)), Some(link)) if !hidden && !self.in_dictionary() => {
                let at_canvas = self.at_canvas(b);
                self.place_without_pixels(m, at_canvas, true, link, hidden)?
            }
            _ => false,
        };
        if !read && over_page {
            self.unsupported.insert(PLACED_FILES.into());
        } else if !read {
            self.unread_object(PLACED_FILES, hidden);
        }
        Ok(())
    }

    /// The box `b` of a placed file moved to the canvas point of art space's origin, where the file's pixels start. Without
    /// a template box that point isn't known, and the box stays where it is.
    fn at_canvas(&self, b: Rect) -> Rect {
        let origin = self.canvas_origin().unwrap_or(b.origin());
        Rect::new(origin.x, origin.y, origin.x + b.width(), origin.y + b.height())
    }

    /// Put a box where a placed file shows, for the page's art or picture of it: `m` takes the file's box `b` from the canvas
    /// into art space, and `link` is that of a raster file. `false` when it has no place.
    fn box_placed_file(&mut self, m: Affine, b: Rect, link: Option<LinkInfo>) -> Result<bool, String> {
        let to_doc = self.space() * m;
        let boxes = [self.at_canvas(b), b];
        let [bounds, corner] = boxes.map(|b| to_doc.transform_rect_bbox(b));
        if !sane(bounds) || bounds.area() <= 0.0 {
            return Ok(false);
        }
        let start = self.top_start();
        let Some(id) = self.unread_box(PLACED_FILES, bounds, false)? else { return Ok(true) };
        if self.unread_elsewhere.len() < MAX_PLACED_ELSEWHERE && sane(corner) && corner.area() > 0.0 && corner != bounds {
            self.unread_elsewhere.push((id, corner));
        }
        let places = boxes.map(|b| to_doc * Affine::translate(b.origin().to_vec2()) * Affine::scale_non_uniform(b.width(), b.height()));
        let whole = places.iter().all(|place| place.is_finite() && place.determinant().abs() > 1e-12);
        if let Some(link) = link.filter(|_| whole) {
            let GState { opacity, blend, knockout_shape, .. } = self.gs;
            self.unread_links.push((start, UnreadLink { id, link, places, opacity, blend, knockout_shape }));
        } else {
            self.unlinked.extend(start);
        }
        Ok(true)
    }

    /// Places a legacy placeholder and notes any included copy it leaves out.
    fn place_legacy_placeholder(&mut self, m: Affine, b: Rect, raster: bool, link: LinkInfo, hidden: bool, included: bool) -> Result<(), String> {
        if !self.place_without_pixels(m, b, raster, link, hidden)? {
            self.unread_object(PLACED_FILES, hidden);
        } else if included {
            self.warn(PLACED_COPIES_LEFT_OUT);
        }
        Ok(())
    }

    /// Mark the linked image `id`, the object just read, as the one that the lists of placed files name by
    /// that id ([`vectorcraft_doc::NodeExtras::placed_image`]): its copies come in as it does. The art of a
    /// pattern or a brush has no such lists.
    fn mark_placed(&mut self, id: NodeId) {
        if self.pattern.is_some() {
            return;
        }
        if let Some(n) = self.last_object().filter(|n| n.id == id) {
            n.extras_mut().placed_image = Some(id);
        }
    }

    /// The next object is a placed file, `size` large, showing the blob at `key` (`fresh`: stored for
    /// it): it waits for the dictionary after it ([`Self::placed_page`]).
    fn wait_for_page(&mut self, key: &str, preview_key: Option<String>, size: (f64, f64), fresh: bool) {
        // One waits at each depth: a placed file in another's opacity mask doesn't take the place of the outer one.
        // An outer one waiting shares its blob with this one now: it no longer has it alone.
        let depth = self.frames.len();
        self.placed_tails.retain(|t| t.depth < depth);
        for t in self.placed_tails.iter_mut().filter(|t| t.key == key) {
            t.fresh = false;
        }
        let id = NodeId(self.doc.peek_next_id());
        self.placed_tails.push(PlacedTail { id, key: key.to_string(), preview_key, size, fresh, depth });
    }

    /// The dictionary `o` after the placed file just read: with a page or a box in it, that file is
    /// a page of a PDF or `.ai` file. Its image keeps the preview under a key of its own for that
    /// page and box, so that it doesn't share one with an image of another page of the file. A file
    /// that is a placed document already ([`Self::place_without_pixels`]) takes that page and box.
    pub(super) fn placed_page(&mut self, o: &Obj) {
        // The dictionaries of art read inside the placed file's own (its opacity mask's) are not its.
        let depth = self.frames.len();
        self.placed_tails.retain(|t| t.depth <= depth);
        if self.placed_tails.last().is_none_or(|t| t.depth != depth) {
            return;
        }
        let Some(tail) = self.placed_tails.pop() else { return };
        let (page, crop) = (o.get(PLACED_PAGE).map(|_| o.nums(PLACED_PAGE)), o.get(PLACED_CROP).map(|_| o.nums(PLACED_CROP)));
        // A placed document's box runs from (0, 0) to a positive size: a box written backward stays a linked image.
        if (page.is_none() && crop.is_none()) || !(tail.size.0 > 0.0 && tail.size.1 > 0.0) {
            return;
        }
        // An entry that is there but not a number leaves a linked image, as an unknown number does.
        let page = page.map_or(Some(1), |v| v.first().copied().and_then(placed_page_number));
        let crop = crop.map_or(Some((false, PageBox::Crop)), |v| v.first().copied().and_then(placed_crop));
        let (Some(page), Some((bounding, page_box))) = (page, crop) else { return };
        let key = key_for(tail.preview_key.as_deref().unwrap_or(&tail.key), page, bounding, page_box);
        let (old, image) = match self.last_object().filter(|n| n.id == tail.id).map(|n| &mut n.kind) {
            Some(NodeKind::Image(im)) => (std::mem::replace(&mut im.key, key.clone()), true),
            Some(NodeKind::PlacedDocument(p)) => {
                (p.link.page, p.bounding, p.page_box) = (Some(page), bounding, page_box);
                (std::mem::replace(&mut p.key, key.clone()), false)
            }
            _ => return,
        };
        let blob = if tail.fresh { self.doc.images.remove(&old) } else { self.doc.images.get(&old).cloned() };
        if let Some(blob) = blob {
            self.doc.images.entry(key).or_insert(blob);
        }
        if image {
            self.placed_pages.push(PlacedPage { id: tail.id, page, bounding, page_box, size: tail.size });
            self.mark_placed(tail.id);
        }
    }

    /// The placed EPS file at `path` whose bytes `eps` the data includes, its box (in its own space,
    /// y up: the bounding box its comments give, [`eps_box`], which its art is read in) taken into
    /// art space by `m`: a placed document showing that box, which keeps the bytes and draws them
    /// whether or not its file is found. Its link has the size and hash of those bytes, so a file
    /// found unchanged isn't reported as modified. The placed document has no preview, so a save
    /// keeps the bytes. Not read without that box.
    fn placed_eps(&mut self, m: Affine, path: String, eps: Vec<u8>, folder: Option<String>, hidden: bool) -> Option<(PlacedDocument, ImageBlob)> {
        let Some(b) = eps_box(&eps) else {
            self.unread_object(PLACED_FILES, hidden);
            return None;
        };
        // The placed document's box runs down from the file's top left corner.
        let xf = self.space() * m * Affine::new([1.0, 0.0, 0.0, -1.0, b.x0, b.y1]);
        if !xf.as_coeffs().iter().all(|v| v.is_finite()) || xf.determinant().abs() < 1e-12 {
            self.unread_object(PLACED_FILES, hidden);
            return None;
        }
        let hash = hash_bytes(&eps);
        let key = key_for(&hash, 1, false, PageBox::Crop);
        let mut link = linked_file(path, folder.as_deref());
        (link.page, link.size, link.hash) = (Some(1), u64::try_from(eps.len()).ok(), Some(hash));
        let blob = ImageBlob { mime: EPS_MIME.into(), bytes: Arc::new(eps), proxy: None, file_font: Default::default() };
        let placed = PlacedDocument {
            link,
            key,
            bounding: false,
            page_box: PageBox::Crop,
            width: b.width(),
            height: b.height(),
            xf,
            placement: Default::default(),
        };
        Some((placed, blob))
    }

    /// `placed` ([`Self::placed_eps`], [`Self::place_without_pixels`]) added as an object, its bytes
    /// or its placeholder `blob` kept under its key.
    /// Placements of the same bytes share one blob.
    fn add_placed_eps(&mut self, placed: PlacedDocument, blob: ImageBlob, hidden: bool) -> Result<(), String> {
        self.doc.images.entry(placed.key.clone()).or_insert(blob);
        let gs = self.gs.clone();
        let mut node = self.new_node(NodeKind::PlacedDocument(Box::new(placed)), &gs);
        node.opacity = gs.opacity;
        node.blend = gs.blend;
        node.knockout_shape = gs.knockout_shape;
        self.add(node, hidden)
    }

    /// Adds the note `w` once. There are at most 64 notes, and up to 128 with those that say writing
    /// over the file loses something ([`crate::is_loss`]), so other notes don't crowd those out.
    pub(super) fn warn(&mut self, w: &str) {
        let most = if crate::is_loss(w) { 128 } else { 64 };
        if self.warnings.len() < most && !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }
}

/// `bp` as a path whose anchors take the kinds in `kinds`, one for each segment of `bp` in order,
/// for the anchor the segment ends on. A closed subpath's last segment ends on its first anchor
/// when it returns to the start point, and that anchor takes its kind. Anchors no segment ends on
/// (a subpath's start) keep the kind [`PathData::from_bezpath`] gives them, and so does a subpath
/// whose anchors don't match its segments.
pub(super) fn path_data(bp: &BezPath, kinds: &[AnchorKind]) -> PathData {
    let mut path = PathData::from_bezpath(bp);
    // Each subpath's anchors as `from_bezpath` starts them: one for its start, one for each segment.
    let mut subpaths: Vec<Vec<Option<AnchorKind>>> = Vec::new();
    let mut kinds = kinds.iter().copied();
    let mut open = false;
    for el in bp.elements() {
        match el {
            PathEl::MoveTo(_) => {
                subpaths.push(vec![None]);
                open = true;
            }
            PathEl::ClosePath => open = false,
            _ => {
                let kind = kinds.next();
                match subpaths.last_mut() {
                    Some(s) if open => s.push(kind),
                    _ => {
                        subpaths.push(vec![None, kind]);
                        open = true;
                    }
                }
            }
        }
    }
    if subpaths.len() != path.subpaths.len() {
        return path;
    }
    for (sp, mut set) in path.subpaths.iter_mut().zip(subpaths) {
        // The closing anchor merged into the first: its kind goes to the first.
        if sp.closed
            && set.len() == sp.anchors.len() + 1
            && let Some(last) = set.pop()
            && let Some(first) = set.first_mut()
        {
            *first = last;
        }
        if set.len() != sp.anchors.len() {
            continue;
        }
        for (a, kind) in sp.anchors.iter_mut().zip(set) {
            if let Some(kind) = kind {
                a.kind = kind;
            }
        }
    }
    path
}

/// The name of the XML node `o` (its `xmlnode-nodename`) without a namespace prefix (`v:`).
pub(super) fn element_name(o: &Obj) -> Option<String> {
    let name = o.text("xmlnode-nodename")?;
    Some(name.rsplit(':').next().unwrap_or(&name).to_string())
}

/// A placed file's preview as a PNG, with its size: `w h rowBytes 32 n ` (each number followed by
/// a space), then `h` rows of `rowBytes` bytes, ARGB with `straight` alpha or with colors multiplied
/// by it. `None` when it isn't that, is larger than [`MAX_PIXELS`] or is cut short.
pub(super) fn preview_png(data: &[u8], straight: bool) -> Option<(Vec<u8>, u32, u32)> {
    // A placed file's copy on `%_` lines has its header on one too: `%_512 256 2048 32 17 `.
    let data = data.trim_ascii_start();
    let mut rest = data.strip_prefix(b"%_").unwrap_or(data);
    let mut head = [0usize; 5];
    for v in &mut head {
        let n = rest.iter().position(|b| *b == b' ')?;
        *v = std::str::from_utf8(rest.get(..n)?).ok()?.parse().ok()?;
        rest = rest.get(n + 1..)?;
    }
    let [w, h, row, bits, _] = head;
    let (width, height) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    if w == 0 || h == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS || bits != 32 || row < w * 4 {
        return None;
    }
    // Every row is there before anything is allocated for them.
    if rest.len() < (h - 1).checked_mul(row)?.checked_add(w * 4)? {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for line in rest.chunks(row).take(h) {
        for &[a, r, g, b] in line.get(..w * 4)?.as_chunks::<4>().0 {
            let color = |c: u8| match a {
                _ if straight => c,
                0 => 0,
                _ => (u32::from(c) * 255 / u32::from(a)).min(255) as u8,
            };
            rgba.extend_from_slice(&[color(r), color(g), color(b), a]);
        }
    }
    let raw =
        craft_image_codecs::Image::from_raw(width, height, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).ok()?;
    let png = crate::import::png(&raw)?;
    Some((png, width, height))
}

/// The page a placed file's dictionary names: a whole number from 1.
fn placed_page_number(v: f64) -> Option<u32> {
    (v.fract() == 0.0 && v >= 1.0 && v <= f64::from(u32::MAX)).then_some(v as u32)
}

/// The box a placed file's dictionary names: whether the art's bounds are shown, and the box of
/// the page otherwise.
fn placed_crop(v: f64) -> Option<(bool, PageBox)> {
    match v {
        0.0 => Some((false, PageBox::Art)),
        1.0 => Some((false, PageBox::Crop)),
        2.0 => Some((false, PageBox::Trim)),
        3.0 => Some((false, PageBox::Bleed)),
        4.0 => Some((false, PageBox::Media)),
        5.0 => Some((true, PageBox::Crop)),
        _ => None,
    }
}

/// The bytes of a placed file the data includes (`doc`: between the `%%BeginDocument:` line and
/// the `%%EndDocument` one), as the file has them: on `%_` lines (`hidden`) without the `%_` that
/// starts each line, then without a line end the data adds before `%%EndDocument` after the file's
/// own last one. A single line end at the end is the file's own. The line end added is `sep`, the
/// one the data ends its `%%BeginDocument:` line with, when the bytes end with it; otherwise the
/// last line end they end with. An LF `sep` after a CR isn't taken apart from it when the file's
/// first line ends with CRLF: that CRLF is one line end of the file's.
pub(super) fn included_document(doc: &[u8], hidden: bool, sep: Option<&[u8]>) -> Vec<u8> {
    let mut out = if hidden { unhidden(doc) } else { doc.to_vec() };
    let eol = |b: &[u8]| b.ends_with(b"\r") || b.ends_with(b"\n");
    let first_eol = out.iter().position(|&b| b == b'\r' || b == b'\n').and_then(|i| out.get(i..i + 2));
    let crlf_file = first_eol == Some(b"\r\n") && out.ends_with(b"\r\n");
    let added = sep
        .filter(|s| out.ends_with(s) && !(crlf_file && *s == b"\n"))
        .or_else(|| [&b"\r\n"[..], b"\r", b"\n"].into_iter().find(|e| out.ends_with(e)))
        .map(|e| out.len() - e.len());
    if let Some(n) = added.filter(|&n| out.get(..n).is_some_and(eol)) {
        out.truncate(n);
    }
    out
}

/// The bounding box an EPS file's comments give (`%%HiResBoundingBox` when it has one), in its
/// own space; `None` without one, or when it is empty or out of range.
fn eps_box(eps: &[u8]) -> Option<Rect> {
    let [x0, y0, x1, y1] = crate::import::bounding_box(eps)?;
    Some(Rect::new(x0, y0, x1, y1)).filter(|r| sane(*r) && r.width() > 0.0 && r.height() > 0.0)
}

/// Does `eps` have a native document's begin comment line, without reading that document?
fn native_eps(eps: &[u8]) -> bool {
    eps.split(|b| *b == b'\r' || *b == b'\n')
        .any(|line| line.strip_prefix(crate::BEGIN_DATA.as_bytes()).is_some_and(|name| name.trim_ascii() == crate::NATIVE.as_bytes()))
}

/// Does the file name at the end of `path` (`/` or `\` separators) end in `.ai` or `.ait`, any case?
fn ai_named(path: &str) -> bool {
    named_as(path, &["ai", "ait"])
}

/// Does the file at `path` have the name of an `.ai`, EPS or PDF file?
fn document_named(path: &str) -> bool {
    named_as(path, &["ai", "ait", "eps", "epsf", "pdf"])
}

/// The link of the placed raster file `place`. `None` for a file of another kind, and for one without a path or whose bytes
/// the data includes, or for an unterminated record.
fn raster_link(place: Place) -> Option<LinkInfo> {
    if place.unterminated || !place.raster || place.included || place.path.is_empty() || document_named(&place.path) {
        return None;
    }
    Some(linked_file(place.path, place.folder.as_deref()))
}

/// The files `links`, in reading order, each with where the top-level object it is in starts: a list for each of those
/// objects, those at `unlinked` left out, and one for each file directly in a layer.
pub(super) fn links_by_object(links: Vec<(Option<usize>, UnreadLink)>, unlinked: &HashSet<usize>) -> Vec<Vec<UnreadLink>> {
    let mut objects: Vec<(Option<usize>, Vec<UnreadLink>)> = vec![];
    for (start, link) in links {
        match objects.last_mut().filter(|(last, _)| start.is_some() && *last == start) {
            Some((_, links)) => links.push(link),
            None => objects.push((start, vec![link])),
        }
    }
    objects.retain(|(start, _)| start.is_none_or(|start| !unlinked.contains(&start)));
    objects.into_iter().map(|(_, links)| links).collect()
}

/// Does the file name at the end of `path` (`/` or `\` separators) end in one of `extensions`, any case?
fn named_as(path: &str, extensions: &[&str]) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(_, ext)| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// `doc` without the `%_` that starts each of its lines.
fn unhidden(doc: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(doc.len());
    let mut line_start = true;
    let mut i = 0;
    while let Some(&b) = doc.get(i) {
        if line_start && doc.get(i..i + 2) == Some(b"%_") {
            i += 2;
            line_start = false;
            continue;
        }
        out.push(b);
        line_start = b == b'\r' || b == b'\n';
        i += 1;
    }
    out
}

/// A placed file's path relative to the document's folder (`/` separators): its relative `folder`
/// (`src/`, `..\art`) followed by its file `name`; the name alone when the folder is empty (the
/// document's own folder). `None` when the folder is absolute or holds control characters, or
/// when there is no name.
pub(super) fn relative_path(folder: &str, name: &str) -> Option<String> {
    let folder = folder.replace('\\', "/");
    let absolute = folder.starts_with('/') || folder.as_bytes().get(1) == Some(&b':') || folder.contains("://");
    if absolute || name.is_empty() || folder.chars().chain(name.chars()).any(char::is_control) {
        return None;
    }
    if folder.is_empty() {
        return Some(name.to_string());
    }
    Some(format!("{}/{name}", folder.trim_end_matches('/')))
}

/// The link to the file at `path`, as the data stores it. Its path relative to the document's folder is
/// the one that `folder` gives ([`relative_path`]).
fn linked_file(path: String, folder: Option<&str>) -> LinkInfo {
    let mut link = LinkInfo::new(path);
    link.relative = folder.and_then(|folder| relative_path(folder, link.name()));
    link
}

/// The image key of a linked image of the file at `path` that shows `blob` (its preview or a
/// placeholder): the blob's own key and the path's. Images of other files that show the same pixels
/// have keys of their own, and reading one file's pixels in changes that file's images only.
fn linked_key(blob: &ImageBlob, path: &str) -> String {
    linked_content_key(&blob.content_key(), path)
}

/// [`linked_key`] of a blob whose own key is `content`.
pub(crate) fn linked_content_key(content: &str, path: &str) -> String {
    format!("{content}-{}", vectorcraft_doc::links::hash_bytes(path.as_bytes()))
}

/// Does a gradient in `doc`, the art of opacity masks and pattern tiles included, mix a spot ink with
/// another ink, at a stop or between its stops? It loses that mix once its stops are unlinked.
fn gradients_mix_inks(doc: &Document) -> bool {
    let spots = doc.spot_ink_names();
    // The inks a gradient paints with: each spot ink by name, and `None` for any process ink.
    let mixes = |g: &Gradient| {
        let mut inks = BTreeSet::new();
        for s in &g.stops {
            let spot = s.swatch.as_ref().filter(|n| spots.contains(*n));
            if s.tint > 0.0 && spot.is_some() {
                inks.insert(spot);
            }
            if s.plates.is_some_and(|p| p.iter().any(|v| *v > 0.0)) || (spot.is_none() && !is_white(&Paint::solid(s.color))) {
                inks.insert(None);
            }
        }
        inks.len() > 1
    };
    let mut found = false;
    for art in doc.layers.iter().chain(doc.patterns.iter().flat_map(|p| &p.art)) {
        walk_with_masks(art, &mut |n| {
            found = found || n.appearance.items.iter().any(|it| matches!(it.paint(), Paint::Gradient(g) if mixes(&g.gradient)));
        });
    }
    found
}

pub(super) fn sane(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_SIDE)
}

/// The four numbers of a comment's value (a box that may be a point).
pub(super) fn four(v: &str) -> Option<[f64; 4]> {
    let n: Vec<f64> = v.split_whitespace().map_while(|w| w.parse::<f64>().ok()).collect();
    let [a, b, c, d] = n.as_slice() else { return None };
    [a, b, c, d].iter().all(|v| v.is_finite() && v.abs() <= MAX_SIDE).then_some([*a, *b, *c, *d])
}

/// The first two numbers of a comment's value.
pub(super) fn two(v: &str) -> Option<(f64, f64)> {
    let n: Vec<f64> = v.split_whitespace().filter_map(|w| w.parse().ok()).filter(|v: &f64| v.is_finite()).collect();
    match n.as_slice() {
        [a, b, ..] => Some((*a, *b)),
        _ => None,
    }
}

/// The colour channels of an image in the colour space `space` (`XN`), else of image type `kind`.
fn channels(space: &str, kind: f64) -> usize {
    match space {
        "DeviceGray" => 1,
        "DeviceCMYK" => 4,
        "DeviceRGB" => 3,
        _ => match kind as i64 {
            1 => 1,
            4 => 4,
            _ => 3,
        },
    }
}

/// `a`, `a and b`, `a, b and c`.
pub(crate) fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::Swatch;
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_color::gradient::{GradientKind, GradientPaint, GradientStop};

    /// A gradient between two spot inks counts where an object paints with it and where the art of
    /// the object's opacity mask does.
    #[test]
    fn a_masks_gradient_between_spot_inks_mixes_inks() {
        let gradient = |to: &str| {
            let stop =
                |offset: f32, ink: &str| GradientStop { swatch: Some(ink.into()), ..GradientStop::new(offset, Color::cmyk(1.0, 0.0, 0.0, 0.0)) };
            let stops = vec![stop(0.0, "Harbor"), stop(1.0, to)];
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
        };
        let object = |id: u64, fill: Paint| Node::path(NodeId(id), PathData::default(), Appearance::basic(fill, Paint::None, 1.0));
        let mixes = |fill: Paint, mask: Option<Paint>| {
            let mut doc = Document::new(100.0, 100.0);
            for name in ["Harbor", "Berry"] {
                doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
            }
            let mut node = object(100, fill);
            node.extras_mut().mask = mask.map(|paint| Box::new(OpacityMask::new(object(101, paint), true)));
            doc.layers.push(Arc::new(node));
            gradients_mix_inks(&doc)
        };
        let black = || Paint::solid(Color::BLACK);
        assert!(mixes(gradient("Berry"), None), "an object's gradient");
        assert!(mixes(black(), Some(gradient("Berry"))), "a mask's gradient");
        assert!(!mixes(gradient("Harbor"), Some(gradient("Harbor"))), "one ink");
        // A gradient that only a pattern's tile has.
        for (to, mixed) in [("Berry", true), ("Harbor", false)] {
            let mut doc = Document::new(100.0, 100.0);
            for name in ["Harbor", "Berry"] {
                doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
            }
            doc.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(object(100, gradient(to)))]));
            assert_eq!(gradients_mix_inks(&doc), mixed, "a tile's gradient to {to}");
        }
    }

    /// A placed PDF in a symbol counts as the least when it holds that many objects or fewer, and as
    /// its objects when it holds more.
    #[test]
    fn a_placed_pdf_counts_its_objects_past_the_least() {
        let pdf = |objects: usize| {
            let path = Arc::new(Node::path(NodeId(101), PathData::default(), Appearance::basic(Paint::None, Paint::None, 1.0)));
            let mut layer = Node::layer(NodeId(100), "Art", vectorcraft_doc::LayerColor::Preset(0));
            *layer.children_mut().unwrap() = vec![path; objects];
            let mut doc = Document::new(10.0, 10.0);
            doc.layers.clear();
            doc.layers.push(Arc::new(layer));
            doc
        };
        for (objects, kept) in [(1, Some(true)), (MIN_SYMBOL_PDF_OBJECTS, Some(true)), (MIN_SYMBOL_PDF_OBJECTS + 1, None)] {
            let mut pdfs = SymbolPdfs { objects: 2 * MIN_SYMBOL_PDF_OBJECTS, ..SymbolPdfs::default() };
            assert!(pdfs.start(), "{objects}");
            assert_eq!(pdfs.takes(&pdf(1)), Some(true), "{objects}");
            assert_eq!(pdfs.objects, MIN_SYMBOL_PDF_OBJECTS, "{objects}");
            assert!(pdfs.start(), "{objects}");
            assert_eq!(pdfs.takes(&pdf(objects)), kept, "{objects}");
            assert!(!pdfs.start(), "{objects}");
        }
    }

    /// A placed PDF in a symbol needs free memory for images past one chunk's bytes.
    #[test]
    fn a_symbols_placed_pdf_needs_memory_for_more_images() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let mut pdf = Document::new(10.0, 10.0);
        pdf.images.insert("image".into(), ImageBlob::new("image/png", vec![0; 2]));
        for (free, kept) in [(0, None), (1, Some(true))] {
            let mut pdfs = SymbolPdfs { bytes: 3, most_bytes: 3, room: Room::new(1, 1), ..SymbolPdfs::default() };
            assert!(pdfs.start());
            assert_eq!(with_free(Some(SPARE_MEMORY + free), None, || pdfs.takes(&pdf)), kept);
            assert_eq!(pdfs.has_room(), kept.is_some());
        }
    }

    /// The images of placed PDFs outside symbols are kept past the bytes that need no look at the free
    /// memory only while there is memory to spare, or where the free memory isn't known. An image counts
    /// once, one that the document has already does not count, and neither does one that is refused.
    #[test]
    fn placed_pdfs_need_memory_for_more_images() {
        use vectorcraft_doc::source::with_free;

        let pdf = |name: &str, bytes: usize| BTreeMap::from([(name.to_owned(), ImageBlob::new("image/png", vec![0; bytes]))]);
        let (first, second, third) = (pdf("first", 2), pdf("second", 1), pdf("third", 1));
        let none = BTreeMap::new();
        let mut images = PlacedPdfImages { free_of_checks: 2, ..PlacedPdfImages::default() };
        let low = Some(SPARE_MEMORY - 1);
        let mut takes = |read, kept, free| with_free(free, None, || images.takes(read, kept));
        assert!(takes(&first, &none, low), "the first bytes need no check");
        assert!(takes(&first, &none, low), "an image counts once");
        assert!(!takes(&second, &none, low), "no memory to spare");
        assert!(takes(&first, &none, low), "a refused image does not count");
        assert!(takes(&second, &second, low), "the document has the image already");
        assert!(takes(&second, &none, Some(SPARE_MEMORY)), "memory to spare");
        assert!(takes(&second, &none, low), "an image counts once past the first bytes");
        assert!(!takes(&third, &none, low), "no memory to spare for another");
        assert!(takes(&third, &none, None), "the free memory isn't known");
    }

    /// The images that the readers around the one of a definition hold need no memory there, and the
    /// definition shares their bytes. They count as before once they are given back.
    #[test]
    fn a_definition_shares_the_images_held_around_it() {
        use vectorcraft_doc::source::with_free;

        let pdf = |name: &str| BTreeMap::from([(name.to_owned(), ImageBlob::new("image/png", vec![0; 2]))]);
        let (outer, inner, none) = (pdf("outer"), pdf("inner"), BTreeMap::new());
        let bytes = Arc::clone(&outer["outer"].bytes);
        let mut images = PlacedPdfImages { free_of_checks: 0, ..PlacedPdfImages::default() };
        images.hold(outer);
        images.hold(inner);
        for (name, takes) in [("outer", true), ("inner", true), ("other", false)] {
            assert_eq!(with_free(Some(SPARE_MEMORY - 1), None, || images.takes(&pdf(name), &none)), takes, "{name}");
        }
        assert_eq!(images.bytes, 0);
        assert!(images.held("outer").is_some_and(|b| Arc::ptr_eq(&b.bytes, &bytes)));
        assert!(images.give_back().contains_key("inner"));
        assert!(images.held("inner").is_none());
        assert!(!with_free(Some(SPARE_MEMORY - 1), None, || images.takes(&pdf("inner"), &none)));
        assert!(images.give_back().contains_key("outer"));
    }

    /// The objects in the tiles of a placed PDF's patterns count as the art's do, and a symbol keeps
    /// art with patterns and spot inks, but not type in a tile.
    #[test]
    fn a_placed_pdf_counts_the_objects_of_its_patterns() {
        let path = || Arc::new(Node::path(NodeId(101), PathData::default(), Appearance::basic(Paint::None, Paint::None, 1.0)));
        let pdf = |tile: Vec<Arc<Node>>| {
            let mut layer = Node::layer(NodeId(100), "Art", vectorcraft_doc::LayerColor::Preset(0));
            *layer.children_mut().unwrap() = vec![path()];
            let mut doc = Document::new(10.0, 10.0);
            doc.layers.clear();
            doc.layers.push(Arc::new(layer));
            doc.patterns = vec![vectorcraft_doc::PatternDef::new("Pattern 1", tile)];
            doc.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
            doc
        };
        for (tile, kept) in [(MIN_SYMBOL_PDF_OBJECTS - 1, Some(true)), (MIN_SYMBOL_PDF_OBJECTS, None)] {
            let mut pdfs = SymbolPdfs { objects: MIN_SYMBOL_PDF_OBJECTS, ..SymbolPdfs::default() };
            assert!(pdfs.start(), "{tile}");
            assert_eq!(pdfs.takes(&pdf(vec![path(); tile])), kept, "{tile}");
        }
        let mut pdfs = SymbolPdfs { objects: 3 * MIN_SYMBOL_PDF_OBJECTS, ..SymbolPdfs::default() };
        assert!(pdfs.start());
        pdfs.takes(&pdf(vec![path(); MIN_SYMBOL_PDF_OBJECTS + 4]));
        assert_eq!(pdfs.objects, 2 * MIN_SYMBOL_PDF_OBJECTS - 5, "the path and the tile's, past the least");
        let text = Node::new(NodeId(102), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::ZERO, "Hi", Default::default()))));
        let mut pdfs = SymbolPdfs::default();
        assert!(pdfs.start());
        assert_eq!(pdfs.takes(&pdf(vec![Arc::new(text)])), Some(false), "type in a tile");
    }

    /// Check results keep their warnings and failures, respect depth, and expire with the outer check.
    #[test]
    fn included_eps_checks_keep_the_depth_limit_and_expire() {
        let eps = b"%!PS\n%%BoundingBox: 0 0 60 60\n%%EndComments\n1 0 0 setrgbcolor 0 0 60 60 rectfill nosuchoperator\n%%EOF\n";
        {
            let _outer = ReadingEps::enter().unwrap();
            let warnings = readable_eps(eps).unwrap();
            assert!(!warnings.is_empty(), "a partly read file still passes, with warnings");
            let reads = crate::included_eps_reads();
            assert_eq!(readable_eps(eps).unwrap(), warnings);
            assert_eq!(crate::included_eps_reads(), reads, "the repeated check did not parse again");
            let limits: Vec<_> = std::iter::from_fn(ReadingEps::enter).collect();
            assert!(!limits.is_empty());
            assert!(readable_eps(eps).unwrap().is_empty(), "past the depth limit, warnings are not read");
            drop(limits);
            assert_eq!(readable_eps(eps).unwrap(), warnings, "the deeper check did not replace the cached warnings");
            let broken = b"%!PS\n%%BoundingBox: 0 0 60 60\n%%EndComments\n0 0 60 60 nosuchoperator\n%%EOF\n";
            assert!(readable_eps(broken).is_none());
            let reads = crate::included_eps_reads();
            assert!(readable_eps(broken).is_none());
            assert_eq!(crate::included_eps_reads(), reads, "a repeated failed check did not parse again");
        }
        let _outer = ReadingEps::enter().unwrap();
        let reads = crate::included_eps_reads();
        assert!(readable_eps(eps).is_some());
        assert!(crate::included_eps_reads() > reads, "the outer check's results were discarded");
    }
}
