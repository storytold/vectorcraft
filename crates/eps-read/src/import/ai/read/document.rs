use super::super::{brush, plates};
use super::art::{SymbolPdfs, element_name, links_by_object, sane};
use super::containers::drop_commented_copies;
use super::legacy_object::{LEGACY_TEXT, is_legacy_text, name_legacy_slots};
use super::ops::{Dictionaries, OwnBrushes, StyleBrushes, StyleParts, appearance_from_art_style, part_of_art_style, same_fitted_place};
use super::placed_pdf::{PaintsUsed, PlacedInk, PlacedParts};
use super::profile::IntoProfile;
use super::types::{
    APPEARANCE_LEFT_OUT, FLIP, FirstColors, GState, Kind, LayerMark, MAX_DEPTH, STYLES_PAST_LIMIT, STYLES_UNREAD, TypeLeftPlain, default_black,
    settle_black,
};
use super::{
    Affine, Arc, Artboard, BTreeSet, CANVAS_CENTRE, ColorMode, Document, FilePaints, Global, HashMap, Lexer, Node, NodeId, NodeKind, Obj,
    OpacityMask, Paint, Point, Reader, Rect, Structure, Swatch, Tok, TypePaint, Unit, Unread, V, obj,
};
use crate::import::ai::envelope::compared_pages;
use crate::import::ai::obj::{Names, ReadAs};
use crate::import::ai::style::ArtStyle;
use crate::import::ai::type_paint::{Apart, NewNames, OneOfTwo, Tints};
use crate::import::ai::{EVEN_ALONG_CURVES_KEY, NameEncoding, StepRoom, for_copies};
use memchr::memmem;
use std::borrow::Cow;
use vectorcraft_color::GradientKind;
use vectorcraft_doc::graph::{MAX_GRAPH_CATEGORIES, MAX_GRAPH_CSV, MAX_GRAPH_SERIES, drop_blank_data, value_csv};
use vectorcraft_doc::separated::MAX_NAME;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, DataSet, DataValue, GraphicStyle, Guide, ImageBlob, PatternDef, Symbol, TextWrap, Variable, VariableKind,
    Variables,
};

/// The note when a variable binding names a group whose type masks went out of it, all of them or all but the first. Type
/// masks that paint nothing only need it for a visibility variable, which hides what they clip along with the group.
const SHARED_TYPE_BINDING: &str = "a variable bound to wraparound text doesn't change all the type used as a mask in it";

/// Does this visible object have wrap options and an outline that type can flow around?
pub(super) fn is_wrap_object(n: &Node) -> bool {
    n.visible && n.extras().wrap.is_some() && has_wrap_outline(n)
}

/// Is `n` a wrap object, or a visible group that holds one, such as the group of a linked text object's frames?
pub(super) fn holds_wrap_object(n: &Node) -> bool {
    is_wrap_object(n) || (n.visible && matches!(&n.kind, NodeKind::Group { children, .. } if children.iter().any(|c| holds_wrap_object(c))))
}

/// Does this object's geometry supply a wrap outline?
fn has_wrap_outline(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => path.subpaths.iter().any(|sp| sp.closed || sp.anchors.len() > 2),
        NodeKind::Compound { children, .. } | NodeKind::Group { children, clip: false } => children.iter().any(|c| c.visible && has_wrap_outline(c)),
        NodeKind::Group { clip: true, .. } => vectorcraft_doc::text::wrap_outline_units(n) != 0,
        _ => !n.holds_only_guides() && n.geometric_bounds().is_some(),
    }
}

/// `%AI5_RulerUnits` → [`Unit`] (Illustrator 7 spec table 3; centimeters is 4; pixels is 6 in later files).
fn ruler_unit(v: u8) -> Option<Unit> {
    Some(match v {
        0 => Unit::Inches,
        1 => Unit::Millimeters,
        2 => Unit::Points,
        3 => Unit::Picas,
        4 => Unit::Centimeters,
        6 => Unit::Pixels,
        _ => return None,
    })
}

/// Gives the drawn art each live envelope in the layers of `doc` took the place of the envelope's
/// own properties (name, transparency, opacity mask…): some are written after the envelope's `XP`,
/// and the art put back in the envelope's place has them too, but for the paint that art of one path
/// keeps ([`drawn_as`]).
fn take_envelope_properties(drawn: &mut [(NodeId, Node)], doc: &Document) {
    if drawn.is_empty() {
        return;
    }
    let places = doc.index_paths(drawn.iter().map(|(id, _)| *id));
    for (id, art) in drawn {
        let Some(envelope) = places.get(id).and_then(|at| doc.node_at(at)) else { continue };
        *art = drawn_as(envelope, art);
    }
}

/// The drawn art `art` of `envelope` with the envelope's own properties, to take its place. Art that
/// is one path keeps its own fills and strokes under an appearance without any, as they are left on it
/// when the envelope takes its style.
pub(super) fn drawn_as(envelope: &Node, art: &Node) -> Node {
    let mut drawn = Node { id: art.id, kind: art.kind.clone(), ..envelope.clone() };
    if matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && envelope.appearance.items.is_empty() {
        drawn.appearance = art.appearance.clone();
        drawn.appearance.effects = envelope.appearance.effects.clone();
    }
    drawn
}

/// `base`, or the first of "base 2", "base 3"… not in `taken`, as [`Document::free_swatch_name`]
/// gives it when `taken` holds the document's swatch and colour group names (or its pattern names,
/// for a pattern), a `base` that a plate can have shortened where the number takes it past a plate's
/// longest name ([`plates::numbered`]), and a longer one cut to make room for the number
/// ([`obj::numbered_name`]); `taken` takes the name returned. `next` has the number to try first for
/// each [`obj::numbered_stem`] numbered before.
pub(crate) fn free_swatch_name(taken: &mut std::collections::HashSet<String>, next: &mut HashMap<String, usize>, base: &str) -> String {
    let name = if taken.contains(base) {
        let next = next.entry(obj::numbered_stem(base).to_string()).or_insert(2);
        loop {
            let name = if base.len() <= MAX_NAME { plates::numbered(base, *next) } else { obj::numbered_name(base, *next) };
            *next += 1;
            if !taken.contains(&name) {
                break name;
            }
        }
    } else {
        base.to_string()
    };
    taken.insert(name.clone());
    name
}

/// The names that a new swatch of `doc` can't have: those of its swatches and color groups, and the
/// registration color's. The name of a spot swatch comes with its color.
fn swatch_names(doc: &Document) -> HashMap<String, Option<vectorcraft_color::Color>> {
    let others = doc.swatch_groups.iter().map(|g| g.name.clone()).chain([vectorcraft_color::swatch::REGISTRATION.to_string()]);
    let mut names: HashMap<_, _> = others.map(|name| (name, None)).collect();
    // A link takes the first swatch of its name, so that one's color counts.
    let mut seen = std::collections::HashSet::new();
    names.extend(doc.swatches_iter().filter(|s| seen.insert(&s.name)).map(|s| (s.name.clone(), spot_color(s))));
    names
}

/// The color of `swatch` when it is a spot ink's.
fn spot_color(swatch: &Swatch) -> Option<vectorcraft_color::Color> {
    match &swatch.paint {
        Paint::Solid { color, .. } if swatch.spot => Some(*color),
        _ => None,
    }
}

/// An artboard of the `/Document`'s `ArtboardArray`: its name, its rect in art space and its
/// display options.
#[derive(Clone, Debug)]
pub(super) struct AiArtboard {
    pub name: String,
    pub rect: Rect,
    pub center_mark: bool,
    pub cross_hairs: bool,
    pub safe_areas: bool,
    /// The video ruler's pixel aspect ratio.
    pub par: f64,
}

impl AiArtboard {
    fn new(name: String, rect: Rect) -> Self {
        Self { name, rect, center_mark: false, cross_hairs: false, safe_areas: false, par: 1.0 }
    }
}

/// The pages the art may be compared with in the document's space, art space being moved there by
/// `to_doc` (none before the art starts): each of `artboards` (else `first`, the first artboard),
/// then `art_box`, the art's bounding box. A page that is an earlier one to half a point is left out.
fn pages_of(to_doc: Option<Affine>, artboards: &[AiArtboard], first: Option<Rect>, art_box: Option<Rect>) -> Vec<Rect> {
    let Some(to_doc) = to_doc else { return vec![] };
    let boards: Vec<Rect> = if artboards.is_empty() { first.into_iter().collect() } else { artboards.iter().map(|b| b.rect).collect() };
    compared_pages(boards.into_iter().chain(art_box).map(|r| to_doc.transform_rect_bbox(r)))
}

/// The number of entry `key` in `o` when it is written as one finite number of the type `ty`
/// (`/Int`, `/Real`, `/Bool`; a whole number unless `/Real`), else `None`.
pub(super) fn typed(o: &Obj, key: &str, ty: &str) -> Option<f64> {
    match o.get(key)? {
        [V::Num(v), V::Name(t)] if t == ty && v.is_finite() && (ty == "Real" || v.fract() == 0.0) => Some(*v),
        _ => None,
    }
}

/// The `/Bool` entry `key` of `o`: 0 or 1.
fn boolean(o: &Obj, key: &str) -> Option<bool> {
    match typed(o, key, "Bool")? {
        0.0 => Some(false),
        1.0 => Some(true),
        _ => None,
    }
}

/// An `ArtboardArray` entry's display options: `DisplayMark` (`/Int`, bits: 1 the center mark,
/// 2 cross hairs, 4 video safe areas) and `PAR` (`/Real`, the video ruler's pixel aspect ratio,
/// 0.1 to 10). A value of another type or out of range leaves the option off, or 1.
fn display_options(ab: &Obj, board: &mut AiArtboard) {
    if let Some(mark) = typed(ab, "DisplayMark", "Int").filter(|m| (0.0..=f64::from(u32::MAX)).contains(m)) {
        let mark = mark as u32;
        (board.center_mark, board.cross_hairs, board.safe_areas) = (mark & 1 != 0, mark & 2 != 0, mark & 4 != 0);
    }
    if let Some(par) = typed(ab, "PAR", "Real").filter(|p| (0.1..=10.0).contains(p)) {
        board.par = par;
    }
}

/// Entry `i` of a `CropAreaArray`, a `/String` of ten numbers that may be written across lines: a
/// number that isn't read, whether the artboard shows video safe areas, cross hairs and the center
/// mark, another number that isn't read, the pixel aspect ratio, and the left, top, right and bottom
/// in art space. It holds no name. `None` for an entry of another form or an artboard without area.
fn crop_area(entry: &[V], i: usize) -> Option<AiArtboard> {
    let (V::Name(ty), parts) = entry.split_last()? else { return None };
    if ty != "String" {
        return None;
    }
    let mut text = Vec::new();
    for part in parts {
        let V::Str(s) = part else { return None };
        text.extend_from_slice(s);
    }
    let text = std::str::from_utf8(&text).ok()?;
    let numbers: Vec<f64> = text.split_ascii_whitespace().map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let &[_, safe, cross, center, _, par, left, top, right, bottom] = numbers.as_slice() else { return None };
    let r = Rect::new(left, top, right, bottom).abs();
    if !sane(r) || r.area() <= 0.0 {
        return None;
    }
    let mut board = AiArtboard::new(format!("Artboard {}", i + 1), r);
    (board.center_mark, board.cross_hairs, board.safe_areas) = (center == 1.0, cross == 1.0, safe == 1.0);
    if (0.1..=10.0).contains(&par) {
        board.par = par;
    }
    Some(board)
}

/// Does the creator line `creator` name a version whose crop areas are its artboards: 14 or later?
/// The crop areas of an earlier or an unnamed version aren't.
pub(super) fn crops_are_artboards(creator: &[u8]) -> bool {
    let last = creator.rsplit(|b| *b == b' ').next().and_then(|v| std::str::from_utf8(v).ok());
    last.and_then(|v| v.split('.').next()?.parse::<u32>().ok()).is_some_and(|major| major >= 14)
}

/// The entries of the `/Document` dictionary that hold Document Setup's Simulate Colored Paper and
/// transparency grid colors, in a file a user sent: `AI9 paper simulation` (`/Bool`) and, for each
/// of the two grid colors, `AI9 artboard color 1 red`, `… green` and `… blue` (then `2`), each an
/// `/Int` from 0 to 65535. The first color is the paper's.
const PAPER_SIMULATION: &str = "AI9 paper simulation";
const GRID_COLOR_CHANNELS: [[&str; 3]; 2] = [
    ["AI9 artboard color 1 red", "AI9 artboard color 1 green", "AI9 artboard color 1 blue"],
    ["AI9 artboard color 2 red", "AI9 artboard color 2 green", "AI9 artboard color 2 blue"],
];

/// Simulate Colored Paper and the transparency grid colors of the `/Document` dictionary `o`, or of
/// the first dictionary it holds that has one of their entries, into `setup`. A grid color comes
/// in when all three of its channels are written and in range; a value of another type or out of
/// range leaves the setting as it is.
fn paper_settings(o: &Obj, setup: &mut vectorcraft_doc::DocSetup) {
    let keys = || std::iter::once(PAPER_SIMULATION).chain(GRID_COLOR_CHANNELS.into_iter().flatten());
    let Some(holder) = find_with_any(o, &keys().collect::<Vec<_>>(), 0) else { return };
    if let Some(on) = boolean(holder, PAPER_SIMULATION) {
        setup.simulate_paper = on;
    }
    for (color, channels) in setup.grid_colors.iter_mut().zip(GRID_COLOR_CHANNELS) {
        let channel = |key: &str| typed(holder, key, "Int").filter(|v| (0.0..=65535.0).contains(v)).map(|v| (v / 65535.0) as f32);
        if let [Some(r), Some(g), Some(b)] = channels.map(channel) {
            *color = vectorcraft_color::Color::rgb(r, g, b);
        }
    }
}

/// The `AI Auto Rasterize` dictionary of the `/Document` (Document Raster Effects Settings) into
/// `doc`: `dpi.` the resolution (`/Int`, 1 to 2400), `mask`, `alis` and `spot` the clipping mask,
/// anti-aliasing and Preserve Spot Colors (`/Bool`), `padd` the room added around the object
/// (`/Real`, points), and `colr` the color model and background (`/Int`: 0 RGB or 1 CMYK on white, 4
/// RGB or 5 CMYK, transparent, all four read as the document's model, and 6 grayscale, transparent).
/// A value of another type, out of range or not one of these leaves the setting as it is.
fn raster_settings(r: &Obj, doc: &mut Document) {
    use vectorcraft_doc::rastersettings::{MAX_ADD_AROUND, RasterColorModel};
    use vectorcraft_doc::setup::Background;
    if let Some(ppi) = typed(r, "dpi.", "Int").filter(|p| (1.0..=2400.0).contains(p)) {
        doc.raster_effects_ppi = ppi;
    }
    let s = &mut doc.raster_effects;
    if let Some(on) = boolean(r, "mask") {
        s.clipping_mask = on;
    }
    if let Some(on) = boolean(r, "alis") {
        s.anti_alias = on;
    }
    if let Some(on) = boolean(r, "spot") {
        s.preserve_spot_colors = on;
    }
    if let Some(pad) = typed(r, "padd", "Real").filter(|p| (0.0..=MAX_ADD_AROUND).contains(p)) {
        s.add_around = pad;
    }
    let model = match typed(r, "colr", "Int") {
        Some(0.0 | 1.0) => Some((RasterColorModel::Document, Background::White)),
        Some(4.0 | 5.0) => Some((RasterColorModel::Document, Background::Transparent)),
        Some(6.0) => Some((RasterColorModel::Grayscale, Background::Transparent)),
        _ => None,
    };
    if let Some((model, background)) = model {
        (s.color_model, s.background) = (model, background);
    }
}

/// Finds the resolution [`raster_settings`] reads (`dpi.` of the `AI Auto Rasterize` dictionary) in
/// the tokens of the editing data, for the art styles: they come before the `/Document`.
#[derive(Default)]
pub(super) struct RasterPpi {
    /// The entry being read.
    entry: RasterEntry,
    /// The dictionaries being read, the innermost last (at most [`MAX_DEPTH`]).
    open: Vec<RasterDict>,
    /// The resolution: `None` when no `/Document` gives one, NaN when one gives one that isn't read
    /// or two give different ones.
    pub found: Option<f64>,
}

/// What [`RasterPpi`] keeps of a dictionary.
#[derive(Default)]
struct RasterDict {
    /// Its type is `/Array`: its entries have no keys.
    array: bool,
    /// Its type is `/Document`.
    document: bool,
    /// Its type is one whose `X=` starts art the reader keeps apart, up to `X+`: an opacity mask or
    /// text that was never updated.
    keeps_art: bool,
    /// It stands for such art, which no entry holds: the entry read when the art started.
    art: Option<RasterEntry>,
    /// Its first `dpi.`: NaN when its value isn't a resolution.
    ppi: Option<f64>,
    /// It had an `AI Auto Rasterize` entry: the document reads the first one.
    settings: bool,
    /// The `ppi` of the settings [`find_entry`] finds in it: its own entry's dictionary, else those
    /// found in the first of the dictionaries it holds that has them.
    found: Option<Option<f64>>,
    /// The `[`s open in the entry being read.
    brackets: usize,
    /// The first dictionary the entry being read holds, as `Obj::obj` takes it: the `[`s open around
    /// it and its `ppi`.
    holds: Option<(usize, Option<f64>)>,
    /// The first dictionary the entry being read holds that has settings: the `[`s open around it
    /// and its `found`.
    holder: Option<(usize, Option<f64>)>,
}

/// What [`RasterPpi`] keeps of a dictionary entry's values.
#[derive(Default)]
struct RasterEntry {
    /// How many values were read.
    count: usize,
    /// The first value, when it is a number.
    number: Option<f64>,
    /// The second value is `/Int`.
    int: bool,
    /// The last value, when it is a string (in hex or not) or a name [`RasterPpi`] looks for.
    last: RasterKey,
    /// The last value is a name.
    named: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum RasterKey {
    #[default]
    Other,
    Dpi,
    Settings,
    Array,
    Document,
    KeepsArt,
}

impl RasterEntry {
    /// Take the next value: `text` that of a string or name, `named` for a name.
    fn value(&mut self, text: &[u8], named: bool) {
        self.int |= self.count == 1 && named && text == b"Int";
        self.count = self.count.saturating_add(1);
        self.last = match text {
            b"dpi." => RasterKey::Dpi,
            b"AI Auto Rasterize" => RasterKey::Settings,
            b"Array" => RasterKey::Array,
            b"Document" => RasterKey::Document,
            _ if text == b"Mask" || text == LEGACY_TEXT.as_bytes() => RasterKey::KeepsArt,
            _ => RasterKey::Other,
        };
        self.named = named;
    }
}

impl RasterPpi {
    pub fn token(&mut self, tok: &Tok<'_>) {
        match tok {
            Tok::Num(v) => {
                if self.entry.count == 0 {
                    self.entry.number = Some(*v);
                }
                self.entry.value(b"", false);
            }
            Tok::Str(text) | Tok::Hex(text) => self.entry.value(text, false),
            Tok::Name(text) => self.entry.value(text, true),
            Tok::Word(b"[") => {
                self.entry.value(b"", false);
                if let Some(d) = self.open.last_mut() {
                    d.brackets = d.brackets.saturating_add(1);
                }
            }
            Tok::Word(b"]") => {
                self.entry.value(b"", false);
                if let Some(d) = self.open.last_mut().filter(|d| d.brackets > 0) {
                    // A dictionary inside the array isn't one the entry holds.
                    d.holds = d.holds.filter(|(brackets, _)| *brackets < d.brackets);
                    d.holder = d.holder.filter(|(brackets, _)| *brackets < d.brackets);
                    d.brackets -= 1;
                }
            }
            Tok::Word(b",") => self.end_entry(),
            Tok::Word(b":") => {
                let ty = if self.entry.named { self.entry.last } else { RasterKey::Other };
                self.entry = RasterEntry::default();
                self.open_dict(RasterDict {
                    array: ty == RasterKey::Array,
                    document: ty == RasterKey::Document,
                    keeps_art: ty == RasterKey::KeepsArt,
                    ..RasterDict::default()
                });
            }
            // The art's own dictionaries have closed: this one closes nothing.
            Tok::Word(b";") if self.open.last().is_some_and(|d| d.art.is_some()) => {}
            Tok::Word(b";") => {
                // A last entry without a `,` is one when it ends with a name, as in `obj::close`.
                if self.entry.named && self.open.last().is_some_and(|d| !d.array) {
                    self.end_entry();
                }
                let closed = self.open.pop();
                // The dictionary is a value of the entry around it.
                self.entry = RasterEntry::default();
                self.entry.value(b"", false);
                let Some(closed) = closed else { return };
                if let Some(d) = self.open.last_mut().filter(|d| d.art.is_none()) {
                    d.holds.get_or_insert((d.brackets, closed.ppi));
                    if let Some(ppi) = closed.found {
                        d.holder.get_or_insert((d.brackets, ppi));
                    }
                } else if closed.document {
                    self.found = match (self.found, closed.found.flatten()) {
                        (Some(a), Some(b)) if a != b => Some(f64::NAN),
                        (a, b) => a.or(b),
                    };
                }
            }
            // A number the file leaves out, which the reader keeps as a value.
            Tok::Word(b"--") => self.entry.value(b"", false),
            // Around art in a dictionary: the reader leaves the entry's values.
            Tok::Word(b"X=") => {
                if self.open.last().is_some_and(|d| d.keeps_art) {
                    let art = Some(std::mem::take(&mut self.entry));
                    self.open_dict(RasterDict { art, ..RasterDict::default() });
                }
            }
            Tok::Word(b"X+") => {
                if let Some(entry) = self.open.pop_if(|d| d.art.is_some()).and_then(|d| d.art) {
                    self.entry = entry;
                }
            }
            // Any other operator takes the entry's values: in art, those before it in the dictionary
            // that keeps the art too.
            Tok::Word(_) => {
                self.entry = RasterEntry::default();
                for d in self.open.iter_mut().rev() {
                    (d.brackets, d.holds, d.holder) = (0, None, None);
                    match &mut d.art {
                        Some(entry) => *entry = RasterEntry::default(),
                        None => break,
                    }
                }
            }
            _ => {}
        }
    }

    /// Add `d` to the dictionaries being read, leaving out the outermost past [`MAX_DEPTH`].
    fn open_dict(&mut self, d: RasterDict) {
        if self.open.len() >= MAX_DEPTH {
            self.open.remove(0);
        }
        self.open.push(d);
    }

    /// End the entry being read: its last value is its key, as `obj::add_entry` takes it.
    fn end_entry(&mut self) {
        let entry = std::mem::take(&mut self.entry);
        // How deep in the `/Document` it is, as [`find_holder`] counts (no further than it looks).
        let around = self.open.iter().rev().take_while(|d| d.art.is_none()).take(MAX_HOLDER_DEPTH + 2).count();
        let depth = around.saturating_sub(1);
        let Some(d) = self.open.last_mut() else { return };
        let (holds, holder) = (d.holds.take(), d.holder.take());
        d.brackets = 0;
        if d.found.is_none() {
            d.found = holder.map(|(_, ppi)| ppi);
        }
        match entry.last {
            RasterKey::Dpi if !d.array && d.ppi.is_none() => {
                // Written as [`raster_settings`] reads it: a number, `/Int` and the key.
                let read = entry.number.filter(|v| entry.count == 3 && entry.int && v.fract() == 0.0 && (1.0..=2400.0).contains(v));
                d.ppi = Some(read.unwrap_or(f64::NAN));
            }
            RasterKey::Settings if !d.array && !std::mem::replace(&mut d.settings, true) => {
                if let Some((_, ppi)) = holds.filter(|_| depth <= MAX_HOLDER_DEPTH) {
                    d.found = Some(ppi);
                }
            }
            _ => {}
        }
    }
}

/// The name of the empty group that stands for a text object, followed by the number of its
/// story in the text document when the file says.
pub(crate) const TEXT_SLOT: &str = "\u{0}text";

/// Is `name` that of a text slot, and which story is it of?
pub(crate) fn slot_of(name: Option<&str>) -> Option<Option<u32>> {
    name?.strip_prefix(TEXT_SLOT).map(|rest| rest.split(':').next().and_then(|s| s.parse().ok()))
}

/// Which of its story's frames a text slot named `name` is (0 when it doesn't say).
pub(crate) fn slot_frame(name: Option<&str>) -> usize {
    name.and_then(|n| n.strip_prefix(TEXT_SLOT)).and_then(|rest| rest.split_once(':')).and_then(|(_, f)| f.parse().ok()).unwrap_or(0)
}

/// The name of the text slot for type that a look draws (`1 /FreeUndo`): [`TEXT_SLOT`] with no
/// story, as [`slot_of`] reads it.
pub(crate) const LOOK_SLOT: &str = "\u{0}text:look";

/// The artboard that the header of the legacy program `ps` of a `.ai` gives, in art space: the one
/// its layers are read with ([`Reader::first_board`]). `None` without one.
pub(crate) fn program_artboard(ps: &[u8]) -> Option<Rect> {
    let mut header = Reader::header_of(ps, NameEncoding::default());
    header.legacy_ai = true;
    header.first_board().filter(|board| board.width() > 0.0 && board.height() > 0.0)
}

/// The large canvas scale that the editing data `data` declares before its layers
/// ([`Reader::scale_for_definitions`]), 1 when it declares none.
pub(crate) fn canvas_scale(data: &[u8]) -> f64 {
    Reader::new(data).scale_for_definitions()
}

/// How many points a unit of editing data with the large canvas scale `canvas` ([`canvas_scale`]) can be on
/// pages whose units are `pages` points: as many as one of those, or that scale.
pub(crate) fn data_units(pages: &[f64], canvas: f64) -> Vec<f64> {
    pages.iter().copied().chain((!pages.contains(&canvas)).then_some(canvas)).collect()
}

/// The editing data without included documents ([`Tok::Document`]).
pub(super) fn own_data(data: &[u8]) -> Cow<'_, [u8]> {
    let marker = memmem::Finder::new(b"%%BeginDocument");
    if marker.find(data).is_none() {
        return Cow::Borrowed(data);
    }
    let mut lex = Lexer::new(data);
    let mut dictionaries = Dictionaries::default();
    let (mut own, mut kept) = (Vec::new(), 0);
    loop {
        let before = lex.offset();
        let Some(t) = lex.next_token() else { break };
        dictionaries.pass(&t.tok, &mut lex, None);
        if !matches!(t.tok, Tok::Document(_)) {
            continue;
        }
        let line = marker.find_iter(lex.slice(before, lex.offset())).find_map(|comment| {
            let before = data.get(..before + comment)?;
            let line = before.strip_suffix(b"%_").unwrap_or(before);
            line.last().is_none_or(|b| matches!(b, b'\n' | b'\r')).then_some(line.len())
        });
        if let Some(line) = line {
            own.push(lex.slice(kept, line));
            kept = lex.offset();
        }
    }
    if own.is_empty() {
        return Cow::Borrowed(data);
    }
    own.push(lex.slice(kept, data.len()));
    Cow::Owned(own.concat())
}

/// The artboards (names, and rects in art space) of the editing data `data` that [`read`] can't
/// read as a whole, as far as it gets: where to put the pages of its PDF part instead, and what to
/// call them (#1068); and the index among them of the active artboard (`CropAreaActive`). `names`
/// reads their names and keeps the notes on them.
pub fn artboards(data: &[u8], names: &mut obj::Names) -> (Vec<(String, Rect)>, Option<usize>) {
    let mut from_start = obj::Names::new(names.encoding);
    let found = artboards_read(data, false, &mut from_start);
    if !found.0.is_empty() && found.1.is_some() {
        names.absorb(from_start);
        return found;
    }
    // Reading can stop before the artboards (art kept in the document's data comes first), or
    // between them and the active artboard's entry: read their array on its own.
    let mut from_array = obj::Names::new(names.encoding);
    let Some((boards, active)) = artboard_array_read(data, &mut from_array) else {
        names.absorb(from_start);
        return found;
    };
    if found.0.is_empty() {
        names.absorb(from_array);
        (boards, active)
    } else if boards == found.0 {
        // The same array: its names and rects read alike.
        names.absorb(from_start);
        (found.0, active)
    } else {
        names.absorb(from_start);
        found
    }
}

/// The index of the active artboard (`CropAreaActive`) in the `ArtboardArray` of the editing data
/// `data`, as [`artboards`] reads it, from that array and the entry beside it alone.
pub fn active_artboard(data: &[u8]) -> Option<usize> {
    artboard_array_read(data, &mut obj::Names::default())?.1
}

/// Artboards as [`artboards`] gives them: names and rects in art space, and the active one's index.
type ArtboardsRead = (Vec<(String, Rect)>, Option<usize>);

/// The `ArtboardArray` entry of the editing data `data` ([`artboard_array`]), with the
/// `CropAreaActive` entry beside it, read on their own as [`artboards_read`] reads them.
fn artboard_array_read(data: &[u8], names: &mut obj::Names) -> Option<ArtboardsRead> {
    let data = own_data(data);
    let (array, active) = artboard_array(&data)?;
    let mut alone = b"%_/Document :\n%_/Dictionary :\n".to_vec();
    alone.extend_from_slice(array);
    if let Some(active) = active {
        alone.push(b'\n');
        alone.extend_from_slice(active);
    }
    alone.extend_from_slice(b"\n%_; /NotRecorded ,\n%_;\n");
    // The entry has no creator line: [`artboards_end`] gives crop areas only after checking the
    // file's.
    Some(artboards_read(&alone, true, names))
}

/// The key that ends the `ArtboardArray` entry of the editing data.
const ARTBOARD_ARRAY: &[u8] = b"%_; (ArtboardArray) ,";
/// The key that ends the `CropAreaArray` entry, which holds the artboards of version 14 files.
const CROP_AREA_ARRAY: &[u8] = b"%_; (CropAreaArray) ,";

/// Where the entry of `data` that holds the artboards ends: the `ArtboardArray`'s key, else the
/// `CropAreaArray`'s in a file whose crop areas are its artboards ([`crops_are_artboards`], as
/// [`Reader::header_of`] reads its header).
fn artboards_end(data: &[u8]) -> Option<usize> {
    let end = |key: &[u8]| Some(data.windows(key.len()).rposition(|w| w == key)? + key.len());
    end(ARTBOARD_ARRAY).or_else(|| {
        let crops = end(CROP_AREA_ARRAY)?;
        Reader::header_of(data, NameEncoding::default()).crops_are_artboards.then_some(crops)
    })
}

/// The `ArtboardArray` entry of the editing data `data` (in a version 14 file, its
/// `CropAreaArray`), from its `/Array :` to its key: found from the key back, counting the
/// dictionaries its artboards open and close; and the `CropAreaActive` entry of the dictionary that
/// holds it ([`crop_area_active`]).
fn artboard_array(data: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let end = artboards_end(data)?;
    let head = data.get(..end)?;
    let mut depth = 0usize;
    let mut line_end = head.len();
    loop {
        let line_start = head.get(..line_end)?.iter().rposition(|&b| b == b'\n' || b == b'\r').map_or(0, |at| at + 1);
        if let Some(text) = head.get(line_start..line_end)?.strip_prefix(b"%_") {
            if text.starts_with(b";") || text.starts_with(b"/Def ;") {
                depth += 1;
            } else if text.starts_with(b"/") && text.windows(2).any(|w| w == b" :") {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let breaks = |b: &u8| *b == b'\n' || *b == b'\r';
                    let after = data.get(end..).and_then(|rest| crop_area_active(rest.split(breaks), true));
                    let active = after.or_else(|| data.get(..line_start).and_then(|before| crop_area_active(before.rsplit(breaks), false)));
                    return Some((head.get(line_start..)?, active));
                }
            }
        }
        line_end = line_start.checked_sub(1)?;
    }
}

/// The `CropAreaActive` entry (`%_<n> /Int (CropAreaActive) ,`) among the entries of the dictionary
/// that holds the `ArtboardArray` entry, skipping the dictionaries and arrays inside it: `lines` are
/// the lines after that entry, in order (`forward`), or those before it, last first.
fn crop_area_active<'a>(lines: impl Iterator<Item = &'a [u8]>, forward: bool) -> Option<&'a [u8]> {
    const KEY: &[u8] = b" /Int (CropAreaActive) ,";
    let mut depth = 0usize;
    for line in lines {
        let Some(text) = line.strip_prefix(b"%_") else { continue };
        let closes = text.starts_with(b";") || text.starts_with(b"/Def ;");
        let opens = !closes && text.starts_with(b"/") && text.windows(2).any(|w| w == b" :");
        let (enters, leaves) = if forward { (opens, closes) } else { (closes, opens) };
        if enters {
            // Into a dictionary or array inside the holder.
            depth += 1;
        } else if leaves {
            // Out of one, or out of the holder itself.
            depth = depth.checked_sub(1)?;
        } else if depth == 0 {
            let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && text.get(digits..) == Some(KEY) {
                return Some(line);
            }
        }
    }
    None
}

/// The palette of a `.ai` file's editing data, as [`palette`] reads it.
#[derive(Default)]
pub struct PaletteSwatches {
    /// The swatches outside the groups, `[None]` first; empty without a palette, which leaves `notes` only.
    pub swatches: Vec<Swatch>,
    pub groups: Vec<vectorcraft_color::swatch::SwatchGroup>,
    /// The patterns the editing data defines that a swatch paints with, named apart from the given
    /// patterns ([`beside`]).
    pub patterns: Vec<PatternDef>,
    /// The image blobs the art of `patterns` shows, by key.
    pub images: std::collections::BTreeMap<String, ImageBlob>,
    /// The notes for omitted patterns, appearance left out of their tiles, and definitions left out for a limit.
    pub notes: Vec<String>,
}

/// The note for patterns left out because their tiles hold type.
pub(crate) const TYPED_TILES_LEFT_OUT: &str =
    "pattern swatches with type in their tiles are left out, as only a file whose layers are read gives them their type";

/// The editing data's patterns `defined`, for a document that has the patterns `have` (those of a
/// file's PDF part or page): each keeps its name, except one whose name a pattern of `have` already
/// has (the PDF part names its tilings `Pattern 1`, `Pattern 2` and so on), which takes a free
/// variant (`Pattern 1 2`). The art of each pattern paints with the names they got. Also the names
/// changed, old to new. The same `defined` and `have` always give the same names.
fn beside(mut defined: Vec<PatternDef>, have: &[PatternDef]) -> (Vec<PatternDef>, std::collections::BTreeMap<String, String>) {
    let (mut renamed, mut next) = (std::collections::BTreeMap::new(), HashMap::new());
    let mut taken: std::collections::HashSet<String> = have.iter().chain(&defined).map(|p| p.name.clone()).collect();
    for d in &mut defined {
        if !have.iter().any(|p| p.name == d.name) {
            continue;
        }
        let name = free_swatch_name(&mut taken, &mut next, &d.name);
        renamed.insert(std::mem::replace(&mut d.name, name.clone()), name);
    }
    if !renamed.is_empty() {
        for d in &mut defined {
            for a in &mut d.art {
                repoint(Arc::make_mut(a), &renamed);
            }
        }
    }
    (defined, renamed)
}

/// The name a paint is linked to, with its kind: `None` for a color swatch.
type PaintLink<'a> = (Option<Global>, &'a str);

/// The links of `paint` to swatches and patterns, those of its gradient stops included.
fn paint_links(paint: &Paint) -> Vec<PaintLink<'_>> {
    match paint {
        Paint::None => vec![],
        Paint::Solid { swatch, .. } => swatch.iter().map(|s| (None, s.as_str())).collect(),
        Paint::Gradient(g) => {
            let stops = g.gradient.stops.iter().filter_map(|s| s.swatch.as_deref()).map(|s| (None, s));
            g.swatch.iter().map(|s| (Some(Global::Gradient), s.as_str())).chain(stops).collect()
        }
        Paint::Pattern { pattern, .. } => vec![(Some(Global::Pattern), pattern.as_str())],
    }
}

/// The object names in `art` and what it holds, masks included, and separately its paint links.
fn art_names<'a>(art: impl IntoIterator<Item = &'a Node>) -> (Vec<&'a str>, Vec<PaintLink<'a>>) {
    use vectorcraft_doc::swatches::{graph_paints, node_paints, override_paints};
    let mut stack: Vec<&Node> = art.into_iter().collect();
    let mut names = vec![];
    let mut paints = vec![];
    while let Some(n) = stack.pop() {
        stack.extend(n.children().into_iter().flatten().chain(n.extras().mask.as_ref().map(|m| &m.art)).map(|c| &**c));
        names.extend(n.name.as_deref());
        paints.extend(node_paints(n).chain(override_paints(n)).chain(graph_paints(n)).flat_map(paint_links));
        if let NodeKind::Mesh(mesh) = &n.kind {
            paints.extend(mesh.points.iter().filter_map(|p| p.swatch.as_deref()).map(|s| (None, s)));
        }
    }
    (names, paints)
}

/// The object names in the kept patterns, and separately their paint links and the patterns' names
/// before and after renaming.
fn pattern_names_read<'a>(added: &'a [PatternDef], renamed: &'a std::collections::BTreeMap<String, String>) -> (Vec<&'a str>, Vec<PaintLink<'a>>) {
    let shown: std::collections::HashSet<&str> = added.iter().map(|p| p.name.as_str()).collect();
    let (names, mut paints) = art_names(added.iter().flat_map(|p| p.art.iter().map(|a| &**a)));
    let old = renamed.iter().filter(|(_, new)| shown.contains(new.as_str())).map(|(old, _)| old.as_str());
    paints.extend(old.chain(shown.iter().copied()).map(|name| (Some(Global::Pattern), name)));
    (names, paints)
}

/// Whether one of the kept patterns is among `lost`, the names from before `renamed`.
fn keeps_lost_pattern(lost: &std::collections::HashSet<String>, kept: &[PatternDef], renamed: &std::collections::BTreeMap<String, String>) -> bool {
    if kept.is_empty() || lost.is_empty() {
        return false;
    }
    let kept: std::collections::HashSet<&str> = kept.iter().map(|p| p.name.as_str()).collect();
    lost.iter().any(|name| kept.contains(renamed.get(name).unwrap_or(name).as_str()))
}

/// The appearance loss note when one of the kept patterns has an incomplete tile.
fn pattern_appearance_note(r: &Reader<'_>, kept: &[PatternDef], renamed: &std::collections::BTreeMap<String, String>) -> Option<&'static str> {
    keeps_lost_pattern(&r.pattern_appearance_left_out, kept, renamed).then_some(APPEARANCE_LEFT_OUT)
}

/// The note [`STYLES_PAST_LIMIT`] when objects in the tile of a kept pattern, or in a symbol that is an
/// arrowhead there, didn't take their styles.
fn pattern_styles_note(r: &Reader<'_>, kept: &[PatternDef], renamed: &std::collections::BTreeMap<String, String>) -> Option<&'static str> {
    let lost = keeps_lost_pattern(&r.pattern_styles_past_limit, kept, renamed)
        || art_has_head_of(r, &r.symbol_styles_past_limit, kept.iter().flat_map(|p| &p.art).map(|n| &**n));
    lost.then_some(STYLES_PAST_LIMIT)
}

/// Whether a stroke among `items` has an arrowhead of a symbol among `lost`.
fn has_head_of(r: &Reader<'_>, lost: &std::collections::HashSet<String>, items: &[AppearanceItem]) -> bool {
    !lost.is_empty()
        && items.iter().any(|item| {
            let AppearanceItem::Stroke(stroke) = item else { return false };
            [&stroke.start_arrow, &stroke.end_arrow].into_iter().flatten().any(|arrow| {
                matches!(arrow, Arrowhead::Custom(head)
                    if r.symbol_names.get(&head.name).is_some_and(|name| lost.contains(name)))
            })
        })
}

/// [`has_head_of`] for the strokes of `art`, its opacity masks included.
fn art_has_head_of<'a>(r: &Reader<'_>, lost: &std::collections::HashSet<String>, art: impl Iterator<Item = &'a Node>) -> bool {
    let mut found = false;
    if !lost.is_empty() {
        art.for_each(|n| vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| found |= has_head_of(r, lost, &n.appearance.items)));
    }
    found
}

/// Keep notes on the names in use: the objects' names `used`, the links `paints` with the names the file
/// has for them, and the gradient and pattern names `keys` as [`obj::Names::paint`] gives them. A
/// pattern of the page or a renamed one can have the name of a gradient of the editing data, so a link
/// keeps the notes of its own kind only, the one that names were shortened included. The link to a color
/// keeps none on a gradient's or pattern's name.
fn absorb_used(names: &mut obj::Names, r: &mut Reader<'_>, used: &[&str], paints: &[PaintLink<'_>], keys: &[(ReadAs, &str)]) {
    let shown: std::collections::HashSet<PaintLink<'_>> = paints.iter().copied().collect();
    let in_use = |kind: Global, n: &str| shown.contains(&(Some(kind), n));
    let read = r.global_names.read_as(in_use);
    let used: Vec<&str> = used.iter().copied().chain(paints.iter().filter(|(kind, _)| kind.is_none()).map(|(_, n)| *n)).collect();
    let linked = paints.iter().filter_map(|(kind, n)| kind.map(|kind| (ReadAs::of(kind), *n)));
    let keys: Vec<(ReadAs, &str)> = keys.iter().copied().chain(linked).chain(read).collect();
    names.absorb_among(std::mem::take(&mut r.names), &used, &keys);
    if r.global_names.shortened(in_use) {
        names.note_shortened_paint();
    }
}

/// `n` and what it holds painting with the patterns `renamed` renames (old to new) by their new names.
fn repoint(n: &mut Node, renamed: &std::collections::BTreeMap<String, String>) {
    for p in vectorcraft_doc::swatches::node_paints_mut(n) {
        if let Paint::Pattern { pattern, .. } = p
            && let Some(new) = renamed.get(pattern)
        {
            pattern.clone_from(new);
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        repoint(Arc::make_mut(&mut mask.art), renamed);
    }
    if let Some(children) = n.children_mut() {
        for c in children {
            repoint(Arc::make_mut(c), renamed);
        }
    }
}

/// A reader that has read the definitions of the editing data `data`, for a file whose layers aren't
/// read. They come before the art, so an error in the art leaves them read. Data without
/// `%AI9_ColorModel` is in `mode`, the color mode of the document they go to, from the start, so that
/// the paints the reader compares are the ones they end up with. Where the reader comes to a header
/// that gives the other mode, the data is read again in that one. Names that aren't UTF-8 are read in
/// `encoding`, and `large_canvas` is as [`read`] takes it. The PDFs placed in symbols are read, and the
/// patterns and spot inks of placed PDFs kept, only when the symbols are used (`for_symbols`).
fn read_definitions(data: &[u8], mode: ColorMode, encoding: NameEncoding, large_canvas: bool, for_symbols: bool) -> Box<Reader<'_>> {
    let read = |mode: ColorMode, assumed: bool| {
        let mut r = Reader::boxed(data, encoding, &[], Some(mode));
        r.defs_only = true;
        r.finishes = false;
        r.mode_assumed = assumed;
        r.large_canvas = large_canvas.then_some(1.0);
        if !for_symbols {
            r.read_no_symbol_pdfs();
        }
        let _ = r.run();
        r
    };
    let r = read(mode, true);
    let given = r.color_mode();
    if given == mode {
        return r;
    }
    drop(r);
    read(given, false)
}

/// What the notes on the names of the swatches [`Reader::palette_swatches`] kept go by.
#[derive(Default)]
struct PaletteNameNotes {
    /// The names as [`obj::Names::paint`] gives them: the labels of the gradient and pattern swatches, and
    /// the names of the gradients that name a swatch.
    keys: Vec<(ReadAs, String)>,
    /// Whether a gradient that names a swatch has a shortened name.
    shortened_gradient: bool,
}

/// The tiles of `patterns` by name, the first one's where two have a name.
fn pattern_tiles(patterns: &[PatternDef]) -> HashMap<&str, Rect> {
    patterns.iter().rev().map(|d| (d.name.as_str(), d.tile)).collect()
}

/// The swatches and color groups of the palette of the editing data `data`, for a file whose
/// layers aren't read: the swatches its PDF part has are the defaults (#4036). They come as
/// [`read`] makes them, with pattern swatches only for the patterns in `patterns` and those the
/// editing data defines, which are named apart from `patterns` ([`beside`]); `None` when the
/// palette is empty or reading stops before it. Where definitions were left out for a limit, it has
/// no swatches and the note on them in place of `None`. Art the patterns give no color is black in the
/// color mode the header gives, or else in `mode`, the document's. `names` reads their names and
/// keeps the notes on those the swatches take.
pub fn palette(data: &[u8], patterns: &[PatternDef], mode: ColorMode, names: &mut obj::Names) -> Option<PaletteSwatches> {
    let mut r = read_definitions(data, mode, names.encoding, false, false);
    r.settle_definitions(&mut []);
    // The swatches come before the patterns are renamed: a name in the file is never one given here.
    let defined = std::mem::take(&mut r.doc.patterns);
    let mut palette_names = PaletteNameNotes::default();
    let Some((mut swatches, mut groups)) = r.palette_swatches(&defined, patterns, Some(&mut palette_names)) else {
        return r.definitions_note().map(|note| PaletteSwatches { notes: vec![note.to_owned()], ..Default::default() });
    };
    let (defined, renamed) = beside(defined, patterns);
    // A swatch of a pattern the editing data defines paints with that pattern, under the name it got.
    for s in swatches.iter_mut().chain(groups.iter_mut().flat_map(|g| &mut g.swatches)) {
        if let Paint::Pattern { pattern, .. } = &mut s.paint
            && let Some(new) = renamed.get(pattern)
        {
            pattern.clone_from(new);
        }
    }
    let painted = |name: &str| {
        swatches.iter().chain(groups.iter().flat_map(|g| &g.swatches)).any(|s| matches!(&s.paint, Paint::Pattern { pattern, .. } if pattern == name))
    };
    let added: Vec<PatternDef> = defined.into_iter().filter(|d| painted(&d.name)).collect();
    let mut shown = Document::new(1.0, 1.0);
    shown.patterns.clone_from(&added);
    let mut images = std::collections::BTreeMap::new();
    shown.visit_images(|_, im| {
        if let Some(blob) = r.doc.images.get(&im.key) {
            images.insert(im.key.clone(), blob.clone());
        }
    });
    let (mut used, mut paints) = pattern_names_read(&added, &renamed);
    used.extend(groups.iter().map(|g| g.name.as_str()));
    for swatch in swatches.iter().chain(groups.iter().flat_map(|g| &g.swatches)) {
        // A gradient or pattern swatch's name is among the keys or the links.
        if !matches!(swatch.paint, Paint::Gradient(_) | Paint::Pattern { .. }) {
            used.push(&swatch.name);
        }
        paints.extend(paint_links(&swatch.paint));
    }
    let keys: Vec<(ReadAs, &str)> = palette_names.keys.iter().map(|(read_as, name)| (*read_as, name.as_str())).collect();
    absorb_used(names, &mut r, &used, &paints, &keys);
    if palette_names.shortened_gradient {
        names.note_shortened_paint();
    }
    let notes = r
        .typed_tile_left_out
        .then_some(TYPED_TILES_LEFT_OUT)
        .into_iter()
        .chain(pattern_appearance_note(&r, &added, &renamed))
        .chain(r.definitions_note())
        .chain(pattern_styles_note(&r, &added, &renamed))
        .map(str::to_owned)
        .collect();
    Some(PaletteSwatches { swatches, groups, patterns: added, images, notes })
}

/// The brushes of a `.ai` file's editing data, as [`brushes`] reads them.
pub struct Brushes {
    pub brushes: Vec<vectorcraft_brush::Brush>,
    /// The patterns the editing data defines that the brushes' art paints with, named apart from
    /// the given patterns ([`beside`]).
    pub patterns: Vec<PatternDef>,
    /// The image blobs the art of `patterns` shows, by key.
    pub images: std::collections::BTreeMap<String, ImageBlob>,
    /// The notes about brushes, brush settings, and brush art appearance left out, and about definitions left
    /// out for a limit.
    pub notes: Vec<String>,
}

/// The brushes of the editing data `data`, for a file whose layers aren't read (a brush library
/// has none), as [`read`] makes them, with the patterns of the editing data their art paints with,
/// named apart from `patterns` ([`beside`]) as [`palette`] names them. `mode`: as [`palette`] takes
/// it. `None` when the file has no brush objects or reading stops before them. `names` reads their
/// names and keeps the notes on those it brings in.
pub fn brushes(data: &[u8], patterns: &[PatternDef], mode: ColorMode, names: &mut obj::Names) -> Option<Brushes> {
    // Brush objects are plug-in objects: data without one isn't read again.
    memmem::find(data, b"BeginPluginObject")?;
    let mut r = read_definitions(data, mode, names.encoding, false, false);
    let (mut lib, mut notes) = r.brush_library()?;
    r.settle_definitions(&mut lib);
    let (defined, renamed) = beside(std::mem::take(&mut r.doc.patterns), patterns);
    if !renamed.is_empty() {
        for a in lib.iter_mut().flat_map(|b| b.art_mut()) {
            repoint(a, &renamed);
        }
    }
    // The patterns the brushes' art paints with, and those their art paints with, and so on.
    let mut stack: Vec<&vectorcraft_doc::Node> = lib.iter().flat_map(|b| b.art()).collect();
    let mut used = std::collections::BTreeSet::new();
    while let Some(n) = stack.pop() {
        stack.extend(n.children().into_iter().flatten().chain(n.extras().mask.as_ref().map(|m| &m.art)).map(|c| &**c));
        for p in vectorcraft_doc::swatches::node_paints(n) {
            if let Paint::Pattern { pattern, .. } = p
                && used.insert(pattern.clone())
                && let Some(d) = defined.iter().find(|d| &d.name == pattern)
            {
                stack.extend(d.art.iter().map(|a| &**a));
            }
        }
    }
    let added: Vec<PatternDef> = defined.into_iter().filter(|d| used.contains(&d.name)).collect();
    let mut shown = Document::new(1.0, 1.0);
    shown.patterns.clone_from(&added);
    let mut images = std::collections::BTreeMap::new();
    shown.visit_images(|_, im| {
        if let Some(blob) = r.doc.images.get(&im.key) {
            images.insert(im.key.clone(), blob.clone());
        }
    });
    let (mut used, mut paints) = pattern_names_read(&added, &renamed);
    let (objects, links) = art_names(lib.iter().flat_map(|b| b.art()));
    used.extend(lib.iter().map(|b| b.name.as_str()).chain(objects));
    paints.extend(links);
    absorb_used(names, &mut r, &used, &paints, &[]);
    if !notes.iter().any(|w| w == APPEARANCE_LEFT_OUT) {
        notes.extend(pattern_appearance_note(&r, &added, &renamed).map(str::to_owned));
    }
    notes.extend(r.definitions_note().map(str::to_owned));
    if !notes.iter().any(|w| w == STYLES_PAST_LIMIT) {
        let head = art_has_head_of(&r, &r.symbol_styles_past_limit, lib.iter().flat_map(|b| b.art())).then_some(STYLES_PAST_LIMIT);
        notes.extend(head.or_else(|| pattern_styles_note(&r, &added, &renamed)).map(str::to_owned));
    }
    Some(Brushes { brushes: lib, patterns: added, images, notes })
}

/// What [`Reader::graphic_styles`] makes of the style list.
struct ListedStyles {
    styles: Vec<GraphicStyle>,
    /// The id of each of them by its name in the file.
    ids: HashMap<String, u32>,
    /// The patterned styles that aren't read.
    warning: Option<String>,
    /// The other styles that aren't read, or only in part ([`StyleLosses::notes`]).
    notes: Vec<String>,
}

/// The listed styles that aren't read whole.
#[derive(Default)]
struct StyleLosses {
    /// A sentence for each patterned style, which isn't read.
    patterned: Vec<String>,
    /// The others that aren't read, by name.
    left_out: Vec<String>,
    /// Those read in part, by name, each with what it goes without.
    in_part: Vec<String>,
}

impl StyleLosses {
    /// The notes on the styles without a pattern: one names those read in part, and one those that
    /// aren't read.
    fn notes(&self) -> Vec<String> {
        let mut notes = vec![];
        // The translations find a message by the text it is formatted with, so each starts here as
        // `GRAPHIC_STYLES_IN_PART` and `GRAPHIC_STYLES_LEFT_OUT` say it does.
        if !self.in_part.is_empty() {
            notes.push(format!("Some graphic styles came in without parts that could not be read: {}", at_most(&self.in_part)));
        }
        if !self.left_out.is_empty() {
            notes.push(format!("Some graphic styles could not be read and were left out: {}", at_most(&self.left_out)));
        }
        notes
    }
}

/// The first of `names`, separated by commas, and how many more there are.
fn at_most(names: &[String]) -> String {
    /// The most names given.
    const SHOWN: usize = 20;
    let shown = names.get(..SHOWN).unwrap_or(names).join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

#[derive(Default)]
pub struct GraphicStyles {
    pub styles: Vec<GraphicStyle>,
    pub patterns: Vec<PatternDef>,
    pub images: std::collections::BTreeMap<String, ImageBlob>,
    /// The named inks the kept styles and patterns paint with.
    pub swatches: Vec<Swatch>,
    pub canvas_scale: f64,
    /// [`Structure::symbols_own_size`].
    pub own_size: bool,
    /// Why no style is read, or the patterned styles that aren't.
    pub warning: Option<String>,
    /// Notes on unread or partial styles without a pattern, and [`STYLES_PAST_LIMIT`] for a kept tile or
    /// arrowhead.
    pub notes: Vec<String>,
    /// The note when a recovered tile or arrowhead has incomplete appearance.
    pub appearance_note: Option<&'static str>,
}

/// The graphic styles of the editing data `data`, for a file whose layers aren't read (a graphic
/// style library has none), as [`read`] makes them, with ids from 1, and the data's declared large
/// canvas scale (1 when it declares none). `large_canvas`: as [`read`] takes it. The styles are
/// those the list names before reading stops, and none when the data has no style list or lists no
/// style this reads. The notes name unread and partial styles and include [`STYLES_PAST_LIMIT`] when it
/// applies to a kept tile or arrowhead.
/// `visible_space` is the transform to an EPS's interpreted page, when present.
/// `pattern_placement_known` allows reusable patterns when the visible pages have a common basis.
/// `mode`: as [`palette`] takes it. If a nonempty style list yields no styles, the result carries
/// the reader's warning. `names` reads the style names and keeps the notes on them.
pub fn graphic_styles(
    data: &[u8],
    large_canvas: bool,
    page: &[PatternDef],
    mode: ColorMode,
    visible_space: Option<Affine>,
    pattern_placement_known: bool,
    names: &mut obj::Names,
) -> GraphicStyles {
    if crate::import::ai::find(data, b"BeginArtStyleList").is_none() {
        return GraphicStyles { canvas_scale: 1.0, ..Default::default() };
    }
    let mut r = read_definitions(data, mode, names.encoding, large_canvas, false);
    // No layer checks the symbols here: the heads of those defined after the styles.
    r.read_arrowheads(true);
    let space = match visible_space {
        Some(page) => page * Affine::scale(r.large_canvas.unwrap_or(1.0)),
        None => r.ensure_space(),
    };
    let brushes = r.style_brushes();
    let ListedStyles { mut styles, mut warning, notes, .. } = r.graphic_styles(space, &brushes);
    if styles.is_empty() && warning.is_none() && r.style_list_filled.unwrap_or_else(|| style_list_has_content(data)) {
        warning = Some(STYLES_UNREAD.to_string());
    }
    if !pattern_placement_known {
        let mut rejected = Vec::new();
        styles.retain(|style| {
            if style.patterns().next().is_none() {
                return true;
            }
            rejected.push(format!("`{}`", style.name));
            false
        });
        if !rejected.is_empty() {
            let loss =
                format!("{} {}. The artboards use different orientations or scales.", crate::import::GRAPHIC_STYLE_LOOK_UNREAD, rejected.join(", "));
            if let Some(notes) = &mut warning {
                notes.push(' ');
                notes.push_str(&loss);
            } else {
                warning = Some(loss);
            }
        }
    }
    r.settle_definitions(&mut []);
    let (defined, renamed) = beside(std::mem::take(&mut r.doc.patterns), page);
    let mut pending = Vec::new();
    for paint in styles.iter_mut().flat_map(|style| style.appearance.items.iter_mut().map(|item| item.paint_mut())) {
        if let Paint::Pattern { pattern, .. } = paint {
            if let Some(new) = renamed.get(pattern) {
                pattern.clone_from(new);
            }
            pending.push(pattern.clone());
        }
    }
    let lookup: HashMap<&str, &PatternDef> = defined.iter().map(|p| (p.name.as_str(), p)).collect();
    let mut kept = std::collections::HashSet::new();
    while let Some(name) = pending.pop() {
        if !kept.insert(name.clone()) {
            continue;
        }
        if let Some(pattern) = lookup.get(name.as_str()) {
            for art in &pattern.art {
                vectorcraft_doc::swatches::walk_with_masks(art, &mut |node| {
                    for paint in vectorcraft_doc::swatches::node_paints(node) {
                        if let Paint::Pattern { pattern, .. } = paint {
                            pending.push(pattern.clone());
                        }
                    }
                });
            }
        }
    }
    let mut shown = Document::new(1.0, 1.0);
    shown.patterns = defined.into_iter().filter(|p| kept.contains(&p.name)).collect();
    let mut images = std::collections::BTreeMap::new();
    let mut keep_blob = |key: &str| {
        if let Some(blob) = r.doc.images.get(key) {
            images.insert(key.to_string(), blob.clone());
        }
    };
    shown.visit_images(|_, image| keep_blob(&image.key));
    shown.visit_placed(|_, placed| keep_blob(&placed.key));
    let mut file_swatches = None;
    if let Some((swatches, new_names, notes)) = r.library_swatches(&[]) {
        if !styles.is_empty() && !notes.is_empty() {
            warning = Some(warning.into_iter().chain(notes).collect::<Vec<_>>().join(" "));
        }
        shown.map_solid_paints(&mut |color, link, tint| new_names.follow(color, link, *tint));
        for item in styles.iter_mut().flat_map(|style| style.appearance.items.iter_mut()) {
            item.paint_mut().map_links(&mut |color, link, tint| new_names.follow(color, link, *tint));
        }
        file_swatches = Some(swatches);
    }
    let mut linked = std::collections::HashSet::new();
    let mut collect_links = |paint: &Paint| match paint {
        Paint::Solid { swatch, .. } => linked.extend(swatch.iter().cloned()),
        Paint::Gradient(g) => linked.extend(g.gradient.stops.iter().filter_map(|stop| stop.swatch.clone())),
        Paint::None | Paint::Pattern { .. } => {}
    };
    shown.visit_paints(&mut collect_links);
    styles.iter().flat_map(|style| style.appearance.items.iter().map(vectorcraft_doc::AppearanceItem::paint)).for_each(collect_links);
    let swatches = r.linked_swatches(file_swatches, linked);
    let (mut used, mut paints) = pattern_names_read(&shown.patterns, &renamed);
    used.extend(styles.iter().map(|s| s.name.as_str()));
    paints.extend(styles.iter().flat_map(|s| s.appearance.items.iter().flat_map(|item| paint_links(item.paint()))));
    paints.extend(swatches.iter().map(|s| (None, s.name.as_str())));
    absorb_used(names, &mut r, &used, &paints, &[]);
    let arrow_of = |lost| styles.iter().any(|style| has_head_of(&r, lost, &style.appearance.items));
    let appearance_note =
        arrow_of(&r.symbol_appearance_left_out).then_some(APPEARANCE_LEFT_OUT).or_else(|| pattern_appearance_note(&r, &shown.patterns, &renamed));
    let styles_note =
        arrow_of(&r.symbol_styles_past_limit).then_some(STYLES_PAST_LIMIT).or_else(|| pattern_styles_note(&r, &shown.patterns, &renamed));
    GraphicStyles {
        styles,
        patterns: shown.patterns,
        images,
        swatches,
        canvas_scale: r.canvas_scale,
        own_size: r.symbols_own_size,
        warning,
        notes: notes.into_iter().chain(styles_note.map(str::to_owned)).collect(),
        appearance_note,
    }
}

/// Does the style-list section contain something other than white space?
fn style_list_has_content(data: &[u8]) -> bool {
    let is_marker = |line: &[u8], expected: &str| {
        let mut depth = 0_usize;
        let mut bytes = line.iter().copied().enumerate();
        while let Some((i, byte)) = bytes.next() {
            match byte {
                b'\\' => {
                    bytes.next();
                }
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'%' if depth == 0 => {
                    return line.get(i + 1..).is_some_and(|comment| super::marker(&String::from_utf8_lossy(comment)) == expected);
                }
                _ => {}
            }
        }
        false
    };
    data.split(|b| matches!(b, b'\n' | b'\r'))
        .skip_while(|line| !is_marker(line, "BeginArtStyleList"))
        .skip(1)
        .take_while(|line| !is_marker(line, "EndArtStyleList"))
        .any(|line| !line.trim_ascii().is_empty())
}

/// The symbols of a `.ai` file's editing data, as [`symbols`] reads them.
#[derive(Default)]
pub struct Symbols {
    /// The symbols in the Symbols panel's order, each with its Symbol Options.
    pub symbols: Vec<(Symbol, crate::symbol_guides::Options)>,
    /// The warning when a symbol whose 9-slice guides are on doesn't have them.
    pub guides_warning: Option<String>,
    /// The warning when the placed PDFs in symbols have more spot inks than an import keeps.
    pub inks_warning: Option<String>,
    /// The warnings when art of a name that a spot ink and a global process color share can't be linked
    /// to its own of the two.
    pub swatch_warnings: Vec<String>,
    /// The note when a kept symbol has incomplete appearance.
    pub appearance_note: Option<&'static str>,
    /// The image blobs the symbols' art and the tiles of `patterns` show, by key.
    pub images: std::collections::BTreeMap<String, ImageBlob>,
    /// The patterns that the content of placed PDFs in the symbols paints with, named apart from
    /// the document's ([`beside`]).
    pub patterns: Vec<PatternDef>,
    /// The global and spot colors the symbols' art and the tiles of `patterns` are linked to, and the
    /// spot inks of placed PDFs that their separated images have plates for, as swatches, as
    /// [`read`] adds them to a document read from the layers.
    pub swatches: Vec<Swatch>,
    /// How many times as large the art is to be drawn, which it isn't yet; `None`: it is at its size.
    pub scale: Option<f64>,
    /// A symbol holds a blend that kept its drawn steps.
    pub blends_drawn: bool,
    /// The note when definitions of symbols, patterns or brush art were left out for a limit.
    pub limit_note: Option<&'static str>,
    /// Notes on text appearance left out of definitions, and [`STYLES_PAST_LIMIT`] for the symbols kept.
    pub text_notes: Vec<&'static str>,
}

/// The symbols of the editing data `data`, for a file whose layers aren't read (a symbol library
/// has none), as [`read`] makes them: in the symbol list's order, without those that hold an
/// instance of a symbol the data doesn't define, and with links to graphic styles kept in `visible`.
/// The symbols are those defined before reading stops and before the first layer; `None` when there
/// are none, or when a scale given later, which their art is drawn at, makes a blend steps that a symbol can't have.
/// Where definitions were left out for a limit, it has the note on them in place of `None`. Art they give no color is
/// black in the color mode the header gives, or else in that of `visible`. `names` reads their names and keeps
/// the notes on those it brings in. `scale`: how many times as large their art is to be drawn, from the data's declared large canvas scale (1 when it
/// declares none); their blends that would then make another number of steps are their drawn steps,
/// or the steps they make now where those weren't kept. It isn't asked for data VectorCraft wrote, whose
/// symbols are at their own size.
pub fn symbols(data: &[u8], visible: &Document, names: &mut obj::Names, scale: impl FnOnce(f64) -> Option<f64>) -> Option<Symbols> {
    crate::import::ai::find(data, b"BeginSymbol")?;
    let mut r = read_definitions(data, visible.color_mode, names.encoding, false, true);
    r.check_symbols();
    r.order_symbols();
    let limit_note = r.definitions_note();
    let none_read = || limit_note.map(|_| Symbols { limit_note, ..Symbols::default() });
    if r.doc.symbols.is_empty() {
        return none_read();
    }
    let scale = if r.symbols_own_size { None } else { scale(r.canvas_scale) };
    // (As in [`Reader::finish`]: a large canvas scale given after the first layer, when the art is drawn at it.)
    if scale == Some(r.canvas_scale) && r.has_barred_symbol() {
        return none_read();
    }
    let mut room = StepRoom::default();
    let mut steps_back = false;
    if let Some(k) = scale {
        steps_back = crate::import::put_back_in_symbols(&mut r.doc, &r.drawn_steps, k, &mut room);
        // A blend whose drawn steps weren't kept.
        room.refill();
        steps_back |= crate::import::keep_steps_in_symbols(&mut r.doc, k, &mut room);
    }
    let guides_warning = crate::symbol_guides::settle(&mut r.doc, &r.symbol_guides);
    let space = r.ensure_space();
    r.read_arrowheads(true);
    let brushes = r.style_brushes();
    let ListedStyles { styles, mut ids, .. } = r.graphic_styles(space, &brushes);
    r.settle_definitions(&mut []);
    ids.retain(|name, id| visible.graphic_style_by_id(*id).is_some_and(|style| style.name == *name));
    let links = r.style_links.iter().filter_map(|(node, name)| Some((*node, *ids.get(name)?))).collect();
    let links = with_copies(links, room.copies(), r.node_room.most);
    if !links.is_empty() {
        for symbol in &mut r.doc.symbols {
            link_styles(std::slice::from_mut(&mut symbol.art), &links, &styles, 0);
        }
    }
    let mut shown = Document::new(1.0, 1.0);
    shown.symbols = std::mem::take(&mut r.doc.symbols);
    // The patterns and spot inks of the placed PDFs in the symbols.
    let mut parts = r.placed_parts.take().unwrap_or_default();
    let inks_warning = parts.inks_warning();
    let mut used = PaintsUsed::default();
    shown.symbols.iter().for_each(|s| used.art(&s.art));
    let (patterns, renamed) = beside(parts.take_patterns(&mut used, &mut r.doc), &visible.patterns);
    if !renamed.is_empty() {
        for s in &mut shown.symbols {
            repoint(Arc::make_mut(&mut s.art), &renamed);
        }
    }
    shown.patterns = patterns;
    let placed_inks = parts.inks_in(&used);
    // The names of the swatches that are kept.
    let mut linked = std::collections::HashSet::new();
    let mut names_by_link = HashMap::new();
    let mut file_swatches = None;
    let mut swatch_warnings = vec![];
    if let Some((swatches, new_names, notes)) = r.library_swatches(&placed_inks) {
        swatch_warnings = notes;
        // An ink that only an image has a plate for has no paint linked to its swatch.
        linked.extend(placed_inks.iter().filter_map(|ink| new_names.renamed.get(&ink.link).cloned()));
        shown.map_solid_paints(&mut |color, link, tint| new_names.follow(color, link, *tint));
        names_by_link = new_names.renamed;
        file_swatches = Some(swatches);
    }
    // The colors the art is linked to that the file defines, once each.
    let art = shown.symbols.iter_mut().map(|s| &mut s.art).chain(shown.patterns.iter_mut().flat_map(|p| &mut p.art));
    for n in art {
        vectorcraft_doc::swatches::map_shared_solid_paints(n, &mut |_, link, _| {
            linked.extend(link.clone());
            false
        });
    }
    let swatches = r.linked_swatches(file_swatches, linked);
    // These colors count before those of `visible`: where the two differ they get other names there,
    // and the plates of their names with them.
    let mut taken = swatch_names(visible);
    taken.extend(swatches.iter().map(|s| (s.name.clone(), spot_color(s))));
    plates::show_in(&mut shown, &parts.name_plates(&names_by_link, &taken, &mut r.doc.images));
    let mut images = std::collections::BTreeMap::new();
    shown.visit_images(|_, im| {
        if let Some(blob) = r.doc.images.get(&im.key) {
            images.insert(im.key.clone(), blob.clone());
        }
    });
    let patterns = std::mem::take(&mut shown.patterns);
    let symbols = std::mem::take(&mut shown.symbols)
        .into_iter()
        .map(|s| {
            let options = crate::symbol_guides::Options::of(&r.doc, &s.name);
            (s, options)
        })
        .collect::<Vec<_>>();
    let (mut used, mut paints) = art_names(symbols.iter().map(|(s, _)| &*s.art));
    used.extend(symbols.iter().map(|(s, _)| s.name.as_str()));
    paints.extend(swatches.iter().map(|s| (None, s.name.as_str())));
    absorb_used(names, &mut r, &used, &paints, &[]);
    let blends_drawn = steps_back || symbols.iter().any(|(s, _)| r.symbol_blends_drawn.contains(&s.name));
    let appearance_note = symbols.iter().any(|(s, _)| r.symbol_appearance_left_out.contains(&s.name)).then_some(APPEARANCE_LEFT_OUT);
    let styles_note = symbols.iter().any(|(s, _)| r.symbol_styles_past_limit.contains(&s.name)).then_some(STYLES_PAST_LIMIT);
    let text_notes = r.definition_text_notes().chain(styles_note).collect();
    Some(Symbols {
        symbols,
        guides_warning,
        inks_warning,
        swatch_warnings,
        appearance_note,
        images,
        patterns,
        swatches,
        scale,
        blends_drawn,
        limit_note,
        text_notes,
    })
}

/// Gives the spot inks of placed PDFs (`placed`) their swatches in `doc`, each new name under the ink's
/// link in `renamed`: an ink takes the spot swatch that has its name (or a numbered one an ink of that
/// name got: `in_file` has the names in the file of those) and its color, else it gets a swatch of its
/// own, whose name `free` numbers when the ink's is taken.
fn place_inks(
    doc: &mut Document,
    placed: &[&PlacedInk],
    in_file: &HashMap<String, String>,
    renamed: &mut HashMap<String, String>,
    mut free: impl FnMut(&str) -> String,
) {
    if placed.is_empty() {
        return;
    }
    // The spot swatches an ink of each name can take: the one of that name and those numbered
    // for it. A swatch numbered for `Harbor` isn't one for another ink, named `Harbor 2`.
    let mut spots: HashMap<String, Vec<(String, vectorcraft_color::Color)>> = HashMap::new();
    for s in doc.swatches_iter().filter(|s| s.spot) {
        if let Paint::Solid { color, .. } = &s.paint {
            spots.entry(s.name.clone()).or_default().push((s.name.clone(), *color));
        }
    }
    for (new, name) in in_file {
        if let Some(numbered) = spots.remove(new) {
            spots.entry(name.clone()).or_default().extend(numbered);
        }
    }
    for ink in placed {
        let have = spots.entry(ink.name.clone()).or_default();
        let name = match have.iter().find(|(_, color)| ink.is(color)) {
            Some((name, _)) => name.clone(),
            None => {
                let name = free(&ink.name);
                have.push((name.clone(), ink.color));
                doc.swatches.push(ink.swatch(name.clone()));
                name
            }
        };
        renamed.insert(ink.link.clone(), name);
    }
}

/// The color `n` of the file with the RGB color that its tints are mixed from: for a spot ink, also the one
/// that `sources` has for its name.
fn tints_of(n: &super::Named, sources: &Names) -> Tints {
    let source = || sources.tint_source(&n.name).filter(|source| n.spot && source.shown == n.color).map(|source| source.ink);
    Tints { color: n.color, rgb: n.rgb.or_else(source) }
}

/// Gives each name of `kinds`, a spot ink and a global process color, a second swatch in `doc`, for the
/// color of the kind that the swatch of the name (or its new one in `renamed`) isn't. A swatch of `doc`
/// that has that name, kind and color takes the new name; else there is a new one. `free` numbers the
/// names. Returns the colors that got a swatch by their names in the file and whether any links
/// share a swatch because the full colors or the colors at tints below 100% match.
fn split_kinds<'n>(
    doc: &mut Document,
    kinds: &[(&'n super::Named, &'n super::Named)],
    tint_sources: &Names,
    renamed: &HashMap<String, String>,
    mut free: impl FnMut(&str) -> String,
) -> (HashMap<String, Apart>, bool) {
    let mut apart = HashMap::new();
    let mut alike = false;
    if kinds.is_empty() {
        return (apart, alike);
    }
    let shown = |n: &super::Named| renamed.get(&n.name).unwrap_or(&n.name).clone();
    let mut others = vec![];
    let names: Vec<String> = kinds.iter().map(|&(spot, _)| shown(spot)).collect();
    let swatches = doc.swatches_named(names.iter().map(String::as_str));
    for ((spot, process), name) in kinds.iter().zip(&names) {
        // A swatch that isn't global keeps no link to it.
        let Some(swatch) = swatches.get(name.as_str()).filter(|s| s.global || s.spot) else { continue };
        let Some(color) = swatch.paint.color() else { continue };
        let (other, keeps) = if swatch.spot { (*process, *spot) } else { (*spot, *process) };
        if other.color == color {
            alike = true;
        } else {
            // The palette can give the swatch another color than the art has for the name.
            let kept = super::Named { color, rgb: keeps.rgb.filter(|_| keeps.color == color), ..keeps.clone() };
            alike |= keeps.color == other.color;
            let color = OneOfTwo { own: tints_of(other, tint_sources), other: tints_of(&kept, tint_sources) };
            alike |= color.alike();
            others.push((other, color));
        }
    }
    let mut wanted: HashMap<String, &super::Named> = HashMap::new();
    for (n, color) in others {
        let name = free(&n.name);
        wanted.insert(shown(n), n);
        apart.insert(n.name.clone(), Apart { color, spot: n.spot, name });
    }
    // A palette can list the two colors under their one name.
    for s in doc.swatches_iter_mut().filter(|s| s.global || s.spot) {
        if let Some(n) = wanted.get(&s.name).filter(|n| n.spot == s.spot && s.paint.color() == Some(n.color))
            && let Some(a) = apart.get(&n.name)
        {
            wanted.remove(&s.name);
            s.name.clone_from(&a.name);
        }
    }
    for n in kinds.iter().flat_map(|(spot, process)| [*spot, *process]) {
        if wanted.get(&shown(n)).is_some_and(|w| w.spot == n.spot)
            && let Some(a) = apart.get(&n.name)
        {
            doc.swatches.push(Swatch { name: a.name.clone(), paint: Paint::solid(n.color), global: true, spot: n.spot });
        }
    }
    (apart, alike)
}

/// Does type color `n` define the swatch of a name that mesh corners have too (`mesh_names`,
/// [`Reader::mesh_names`])? A process color leaves a spot ink's swatch to the mesh.
fn before_mesh(mesh_names: &HashMap<&str, bool>, n: &super::Named) -> bool {
    mesh_names.get(n.name.as_str()).is_some_and(|spot| n.spot || !spot)
}

impl Reader<'_> {
    /// Read none of the placed PDFs in symbols, and keep no patterns or spot inks of those elsewhere:
    /// for a reader whose symbols and layers aren't used.
    fn read_no_symbol_pdfs(&mut self) {
        self.symbol_pdfs = SymbolPdfs::none();
        self.placed_parts = None;
    }

    /// The swatch colors of the styles that are one paint, which the text document's characters name
    /// for their fills and strokes, in the order of the styles' names.
    pub(super) fn type_colors(&self) -> Vec<(&String, &(Paint, Option<super::Named>))> {
        let mut colors: Vec<_> = self.styles.iter().filter_map(|(style, st)| Some((style, st.simple_color.as_ref()?))).collect();
        colors.sort_by_key(|(style, _)| *style);
        colors
    }

    /// Style-only ink definitions, in a stable order after artwork and header definitions.
    pub(super) fn style_colors(&self) -> impl Iterator<Item = &super::Named> {
        let mut styles: Vec<_> = self.styles.iter().collect();
        styles.sort_by_key(|(name, _)| *name);
        styles.into_iter().flat_map(|(_, style)| &style.named)
    }

    /// The swatches that the kept artwork of a library links to (`linked`): those of `file`
    /// ([`Self::library_swatches`]), or without it the file's colors of those names.
    fn linked_swatches(&self, file: Option<Vec<Swatch>>, linked: std::collections::HashSet<String>) -> Vec<Swatch> {
        match file {
            Some(mut swatches) => {
                swatches.retain(|s| linked.contains(&s.name));
                swatches
            }
            None => self.referenced_file_swatches(linked),
        }
    }

    /// The named inks defined by the file whose names the kept artwork links to, the first definition of
    /// each name in the order of [`Self::file_swatches`].
    fn referenced_file_swatches(&self, mut linked: std::collections::HashSet<String>) -> Vec<Swatch> {
        let mesh_names = self.mesh_names();
        let type_colors = self.type_colors();
        let of_type = type_colors.iter().filter_map(|(_, (_, named))| named.as_ref());
        let colors = self
            .spots
            .iter()
            .chain(of_type.filter(|n| before_mesh(&mesh_names, n)))
            .chain(&self.mesh_spots)
            .chain(&self.stop_spots)
            .map(|n| (n, n.spot))
            .chain(self.custom_colors.iter().map(|n| (n, true)))
            .chain(self.style_colors().map(|n| (n, n.spot)));
        colors
            .filter(|(n, _)| linked.remove(&n.name))
            .map(|(n, spot)| Swatch { name: n.name.clone(), paint: Paint::solid(n.color), global: true, spot })
            .collect()
    }
}

/// A reader of all of `data` for what doesn't depend on how its art draws (its artboards, its
/// variable library): it checks no envelope, no stroke with aligned dashes or a centered width
/// array, no moved object, no outline that Zig Zag or Pucker & Bloat draws, no Transform's copies, no
/// path drawn with its brush, no colors, no group with drawn looks put back in it and no group with
/// its own paint over live art against a drawn look, and it finds no area that a compound path with
/// type clips to, so it spends none of the import's checks ([`super::MAX_CHECKED`],
/// [`super::MAX_DASH_CHECKS`], [`super::MAX_MOVE_CHECKS`], [`super::ops::OutlineChecks`],
/// [`super::CopyChecks`], [`super::super::brush::ChecksLeft`],
/// [`super::super::brush::MAX_LOOK_COMPARISONS`], [`super::member_looks::MAX_WORK`],
/// [`super::member_looks::MAX_PAINT_WORK`],
/// [`super::containers::MAX_TYPE_CUT_WORK`]), which are the layers' reader's, and works out no geometry
/// effect for one. It reads no placed PDF in a symbol.
fn reader_aside(data: &[u8]) -> Box<Reader<'_>> {
    let mut r = Reader::new(data);
    r.make_no_checks();
    r.read_no_symbol_pdfs();
    r
}

/// [`artboards`] as far as reading `data` from its start gets: those read before an error, and
/// those of a `/Document` still open when it stopped (its art can be what stopped it).
/// `crops_are_artboards`: whether crop areas count as artboards ([`crops_are_artboards`]) while no
/// creator line in `data` says.
fn artboards_read(data: &[u8], crops_are_artboards: bool, names: &mut obj::Names) -> ArtboardsRead {
    let mut r = reader_aside(data);
    r.crops_are_artboards = crops_are_artboards;
    r.names = obj::Names::new(names.encoding);
    let _ = r.run();
    let open: Vec<Obj> = r.frames.iter().filter_map(|f| if let Kind::Obj(o) = &f.kind { Some((**o).clone()) } else { None }).collect();
    for o in &open {
        if r.artboards.is_empty() {
            r.document(o);
        }
    }
    let active = r.active_board.filter(|i| *i < r.artboards.len());
    let used: Vec<&str> = r.artboards.iter().map(|b| b.name.as_str()).collect();
    names.absorb_among(std::mem::take(&mut r.names), &used, &[]);
    (r.artboards.into_iter().map(|b| (b.name, b.rect)).collect(), active)
}

/// An object bound to a variable of the library: the variable's name, and the XML id of the object
/// (the `AI10_ArtUID` of its dictionary). The id is `None` when the reference can't be read.
#[derive(Clone, Debug, PartialEq)]
pub struct BindingRef {
    pub variable: String,
    pub target: Option<String>,
}

/// The variable library of the editing data, as [`variable_library`] reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariableRead {
    /// Its variables, data sets, active data set and lock, without bindings.
    pub variables: Variables,
    /// The objects bound to its variables, in the order the library declares them.
    pub bindings: Vec<BindingRef>,
    /// How many objects its declarations bind that aren't in `bindings`: those of a declaration
    /// left out, and those past [`MAX_LIBRARY_BINDINGS`].
    pub bindings_skipped: usize,
    /// How many of its declarations, data sets, values and settings were left out.
    pub skipped: usize,
    /// Whether the editing data has a variable library (a `variableSets` element).
    pub present: bool,
}

/// The import's note about the library's bindings when `skipped` of them weren't made: nothing
/// when all of them were.
pub fn bindings_note(skipped: usize) -> Option<String> {
    // A count after a colon needs no plural, so every language can translate the note whole.
    (skipped > 0).then(|| {
        format!("the file's variable bindings weren't all read (bindings skipped: {skipped}): those objects aren't bound to their variables")
    })
}

/// What the note of [`bindings_note`] starts with.
pub(super) const BINDINGS_UNREAD: &str = "the file's variable bindings weren't all read";
/// What both notes of [`VariableRead::note`] start with.
pub(super) const VARIABLES_UNREAD: &str = "the file's variable library";
/// What the note of the objects read as their drawn look ([`Reader::drawn_looks`]) starts with.
pub(super) const DRAWN_LOOKS: &str = "objects with several fills or strokes, variable-width strokes, effects or brushes came in as their drawn look";

impl VariableRead {
    /// The import's note about what of the library wasn't read: nothing when all of it was.
    pub fn note(&self) -> Option<String> {
        if !self.present || self.skipped == 0 {
            return None;
        }
        if self.variables.variables.is_empty() && self.variables.datasets.is_empty() {
            return Some("the file's variable library couldn't be read: the Variables panel doesn't list it".into());
        }
        // A count after a colon needs no plural, so every language can translate the note whole.
        Some(format!("the file's variable library was partly read (entries skipped: {}): the Variables panel lists the rest", self.skipped))
    }
}

/// The variable library of the editing data `data` ([`VariableRead`]), for a file whose layers
/// [`read`] can't read. Data without a `variableSets` element isn't read. `names` reads the
/// library's names and keeps the notes on them.
pub fn variables(data: &[u8], names: &mut obj::Names) -> VariableRead {
    if crate::import::ai::find(data, b"variableSets").is_none() {
        return VariableRead::default();
    }
    let mut r = reader_aside(data);
    r.names = obj::Names::new(names.encoding);
    let _ = r.run();
    if r.variables.present {
        absorb_library_names(&r.variables, r.names, names);
        return r.variables;
    }
    // A `/Document` still open when reading stopped.
    let open: Vec<Obj> = r.frames.iter().filter_map(|f| if let Kind::Obj(o) = &f.kind { Some((**o).clone()) } else { None }).collect();
    for o in open.iter().filter(|o| o.ty == "Document") {
        let found = variable_library(o, &mut r.names);
        if found.present {
            absorb_library_names(&found, r.names, names);
            return found;
        }
    }
    // Reading can stop before the library: read its node on its own.
    variable_sets_node(&own_data(data)).map_or(r.variables, |node| {
        let mut alone = b"%_/Document :\n%_/Dictionary :\n%_/Array :\n".to_vec();
        alone.extend_from_slice(node);
        alone.extend_from_slice(b"\n%_; (xmlnode-children) ,\n%_; /Recorded ,\n%_;\n");
        let mut r = Reader::new(&alone);
        r.names = obj::Names::new(names.encoding);
        let _ = r.run();
        absorb_library_names(&r.variables, r.names, names);
        r.variables
    })
}

/// Take into `names` the notes of `read` on the names of the variables and data sets of `library`.
fn absorb_library_names(library: &VariableRead, read: obj::Names, names: &mut obj::Names) {
    let used: Vec<&str> =
        library.variables.variables.iter().map(|v| v.name.as_str()).chain(library.variables.datasets.iter().map(|d| d.name.as_str())).collect();
    names.absorb_among(read, &used, &[]);
}

impl<'a> Reader<'a> {
    /// Take the author and custom colors that the header of a program gives (`outer`, from
    /// [`Self::header_of`]), where the editing data's own header gives none: the program of an EPS
    /// whose editing data is kept apart from it.
    pub(super) fn program_header(&mut self, outer: Box<Reader<'_>>) {
        if self.author.is_none() {
            self.author = outer.author;
        }
        // Ruler units the editing data doesn't give: the file still records them (#5820).
        if self.ruler_units.is_none() {
            self.ruler_units = outer.ruler_units;
        }
        self.names.absorb(outer.names);
        self.extend_custom_colors(outer.custom_colors);
    }

    /// Add custom colors up to the header's limit, keeping the first definition of each name.
    pub(super) fn extend_custom_colors(&mut self, colors: impl IntoIterator<Item = super::Named>) {
        for n in colors {
            if self.custom_colors.len() < super::directives::MAX_CUSTOM_COLORS && !self.custom_colors.iter().any(|c| c.name == n.name) {
                self.custom_colors.push(n);
            }
        }
    }

    /// A reader that has read the header of the program `ps` (its comment lines up to
    /// `%%EndComments`), its names that aren't UTF-8 read in `names`.
    pub(super) fn header_of(ps: &[u8], names: NameEncoding) -> Box<Reader<'_>> {
        let mut end = 0;
        for line in ps.split_inclusive(|&b| b == b'\n' || b == b'\r') {
            if !line.starts_with(b"%") && !line.trim_ascii().is_empty() {
                break;
            }
            end += line.len();
            if line.trim_ascii_end() == b"%%EndComments" {
                break;
            }
        }
        let mut outer = Reader::new(ps.get(..end).unwrap_or_default());
        outer.names = obj::Names::new(names);
        let _ = outer.run();
        outer.end_open_comment();
        outer
    }
}

/// The `variableSets` XML node of the editing data `data`, from its `/XMLNode :` line to the line
/// that closes it: found from its name back, counting the dictionaries and arrays it holds.
fn variable_sets_node(data: &[u8]) -> Option<&[u8]> {
    const NAME: &[u8] = b"variableSets) /String (xmlnode-nodename) ,";
    let at = data.windows(NAME.len()).position(|w| w == NAME)?;
    let opens = |text: &[u8]| text.starts_with(b"/") && text.windows(2).any(|w| w == b" :");
    let closes = |text: &[u8]| text.starts_with(b";") || text.starts_with(b"/Def ;");
    let mut depth = 0usize;
    let mut line_end = data.get(..at)?.iter().rposition(|&b| b == b'\n' || b == b'\r')?;
    let start = loop {
        let line_start = data.get(..line_end)?.iter().rposition(|&b| b == b'\n' || b == b'\r').map_or(0, |at| at + 1);
        if let Some(text) = data.get(line_start..line_end)?.strip_prefix(b"%_") {
            if closes(text) {
                depth += 1;
            } else if opens(text) {
                match depth.checked_sub(1) {
                    Some(d) => depth = d,
                    None => break line_start,
                }
            }
        }
        line_end = line_start.checked_sub(1)?;
    };
    let mut line_start = start;
    loop {
        let rest = data.get(line_start..)?;
        let line_end = line_start + rest.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(rest.len());
        if let Some(text) = data.get(line_start..line_end)?.strip_prefix(b"%_") {
            if closes(text) {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return data.get(start..line_end);
                }
            } else if opens(text) {
                depth += 1;
            }
        }
        if line_end >= data.len() {
            return None;
        }
        line_start = line_end + 1;
    }
}

/// The text wrap options an object's dictionary gives: its offset in points (`AI11TextWrapOffset`,
/// times `scale`, the factor that takes the art onto the document) and Invert Wrap
/// (`AI11TextWrapInvert`). The outline the file may keep with them (`AI11TextWrapPath`) is not
/// read: the object's own shape gives it. A value that isn't a number is left at its default, and
/// a dictionary without a readable entry gives none.
fn text_wrap(o: &Obj, scale: f64) -> Option<TextWrap> {
    let num = |key: &str| o.get(key).and_then(|v| v.iter().find_map(V::num)).filter(|v| v.is_finite());
    let offset = num("AI11TextWrapOffset");
    let invert = num("AI11TextWrapInvert").filter(|v| *v == 0.0 || *v == 1.0);
    if offset.is_none() && invert.is_none() && o.get("AI11TextWrapPath").is_none() {
        return None;
    }
    let default = TextWrap::default();
    let offset = offset.map(|v| v * scale).filter(|v| !v.is_nan()).map_or(default.offset, |v| v.clamp(-1000.0, 1000.0));
    Some(TextWrap { offset, invert: invert == Some(1.0) })
}

impl<'a> Reader<'a> {
    /// The export type and 9-slice guides of the symbol being defined ([`crate::symbol_guides`]), in
    /// the dictionary after its art.
    fn symbol_options(&mut self, o: &Obj) {
        let Some(head) = self.symbol.as_mut().filter(|_| self.frames.len() == 1) else { return };
        if typed(o, crate::symbol_guides::EXPORT_TYPE_KEY, "Int") == Some(f64::from(crate::symbol_guides::GRAPHIC)) {
            head.graphic = true;
        }
        if boolean(o, crate::symbol_guides::ENABLED_KEY) == Some(true) {
            // Another value among the first four leaves no usable grid: the numbers after it would
            // take the places of other guides.
            head.guides = Some(match o.get(crate::symbol_guides::GRID_KEY) {
                Some([V::Num(left), V::Num(right), V::Num(top), V::Num(bottom), ..]) => Some([*left, *right, *top, *bottom]),
                _ => None,
            });
        }
    }

    /// VectorCraft's own entries in a group's dictionary `o`, which say what the group stands for
    /// ([`LayerMark`]). One that isn't on a group, or that can't be read, says nothing. A group that the
    /// file refers to, by its XML id or from an asset, isn't only a layer's art: it stays in the document
    /// ([`Self::layer_mask`]). A group can have several dictionaries, and any of them can refer to it.
    fn layer_mark(&mut self, o: &Obj) {
        let referred = o.xml_uid().is_some() || self.asset_may_list(o);
        let mark = if o.nums(crate::ai_editing::LAYER_MASK_KEY).first() == Some(&1.0) {
            (!referred).then_some(LayerMark::Art)
        } else {
            let dim_all = o.nums(crate::ai_editing::LAYER_DIM_ALL_ART_KEY).first() == Some(&1.0);
            o.text(crate::ai_editing::SUBLAYER_KEY)
                .and_then(|text| {
                    serde_json::from_str::<(vectorcraft_doc::LayerColor, bool, bool, bool, Option<u8>, bool)>(&text)
                        .ok()
                        .map(|(c, t, p, pr, d, a)| (c, t, p, pr, d, a || dim_all))
                        .or_else(|| {
                            serde_json::from_str::<(vectorcraft_doc::LayerColor, bool, bool, bool, Option<u8>)>(&text)
                                .ok()
                                .map(|(c, t, p, pr, d)| (c, t, p, pr, d, dim_all))
                        })
                })
                .map(LayerMark::Sublayer)
        };
        if !referred && mark.is_none() {
            return;
        }
        let Some(id) = self.last_object().filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| n.id) else { return };
        if referred {
            self.referred_groups.insert(id);
        }
        if let Some(mark) = mark {
            self.layer_marks.insert(id, mark);
        }
    }

    /// What the dictionary after a symbol's art says of the symbol: its registration point, its options,
    /// and the settings that VectorCraft writes.
    fn symbol_dictionary(&mut self, o: &Obj) {
        if self.frames.len() == 1
            && let Some(head) = self.symbol.as_mut()
            && let Some(r) = o.nums("AI13PatternRegistrationType").first()
        {
            head.registration = Some(*r);
        }
        self.symbol_options(o);
        if self.frames.len() == 1
            && let Some(head) = self.symbol.as_mut()
        {
            if o.nums(crate::ai_editing::DYNAMIC_KEY).first().is_some_and(|v| *v != 0.0) {
                head.dynamic = true;
            }
            // Read after the art's one object ([`Self::define_symbol`] leaves it out of art with another).
            if self.after_object
                && let Some(bytes) = o.text(crate::ai_editing::VARIANT_KEY).and_then(|text| crate::ai_editing::hex_decode(&text))
            {
                head.variant = serde_json::from_slice(&bytes).ok();
            }
            if o.nums(crate::ai_editing::PATTERN_SPACE_KEY).first().copied() == Some(1.0) {
                head.pattern_space = true;
            }
        }
    }

    /// Record a visible wrap object other than a clipping path.
    pub(super) fn note_object_wrap(&mut self) {
        let Some(f) = self.frames.last_mut() else { return };
        let Some((object, before)) = f.children.split_last() else { return };
        if f.clips.last().copied() != Some(before.len()) && is_wrap_object(object) {
            f.wraps.note(before.len());
        }
    }

    /// Set the object's text wrap options and record its outline the first time it gets options.
    fn object_wrap(&mut self, o: &Obj) -> Result<(), String> {
        // A symbol's art is scaled whole ([`Self::symbol_scale`]), and VectorCraft writes the offsets in
        // opacity masks at their own size.
        let own_size = self.symbol.is_some() || (self.symbols_own_size && self.in_mask());
        if let Some(wrap) = text_wrap(o, self.large_canvas.filter(|_| !own_size).unwrap_or(1.0))
            && let Some(n) = self.last_object().filter(|n| !matches!(n.kind, NodeKind::Layer { .. }))
        {
            let id = n.id;
            if n.extras_mut().wrap.replace(wrap).is_none() {
                self.note_object_wrap();
            }
            // Options after a live blend's record are its own, not those that its steps share.
            self.drawn_steps.keep_wrap(id);
            self.count_linked_frames(|_| 1)?;
            self.each_linked_frame(|n| n.extras_mut().wrap = Some(wrap));
        }
        Ok(())
    }

    /// Notes an object that is a blend's key object or spine.
    fn blend_role(&mut self, o: &Obj) {
        if let Some(kind) = o.text("ShapeBlendPathType")
            && let Some(id) = self.last_object().map(|n| n.id)
            && self.blend_roles.len() < 100_000
        {
            let detail = match kind.as_str() {
                "K" => o.text("ShapeBlendPathID"),
                "S" if matches!(o.get(EVEN_ALONG_CURVES_KEY), Some([V::Num(on), V::Name(ty)]) if *on == 1.0 && ty == "Bool") => {
                    Some(EVEN_ALONG_CURVES_KEY.to_string())
                }
                _ => None,
            };
            self.blend_roles.insert(id, (kind, detail));
        }
    }

    /// An object's dictionary: its name (`AIArtName`, or the XML id `AI10_ArtUID`), the opacity
    /// mask it may carry, and in a pattern's definition the mark of the tile's box
    /// (`AIPattern_Editor_Backing_Tile_Rect`), which leaves that box out of the art. An error when
    /// what goes on every frame of linked type passes the limit of objects.
    pub(super) fn art_dictionary(&mut self, o: &Obj) -> Result<(), String> {
        // The unpainted box that a pattern's definition marks as its tile's box isn't art.
        if self.pattern.is_some()
            && o.nums("AIPattern_Editor_Backing_Tile_Rect").first().copied() == Some(1.0)
            && self.after_object
            && let Some(f) = self.frames.last_mut()
            && f.children.last().is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }) && n.appearance.items.iter().all(|i| i.paint().is_none()))
        {
            f.children.pop();
            return Ok(());
        }
        self.symbol_dictionary(o);
        if let Some(text) = o.text(crate::ai_editing::OVERRIDES_KEY)
            && let Some(bytes) = crate::ai_editing::hex_decode(&text)
            && let Ok(list) = serde_json::from_slice::<Vec<vectorcraft_doc::SymbolOverride>>(&bytes)
            && let Some(n) = self.last_object().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))
        {
            n.extras_mut().symbol_overrides = list.into_iter().filter(|s| !s.is_empty()).collect();
        }
        // Another app that changes an instance VectorCraft wrote may keep that entry as it was: its
        // own changes go over those.
        self.instance_changes(o);
        if let Some(kind) = o.nums(crate::ai_editing::OPAQUE_INK_KEY).first().copied().filter(|v| *v == 1.0 || *v == 2.0)
            && let Some(n) = self.last_object().filter(|n| matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some())
        {
            n.extras_mut().colorize_opaque = true;
            n.extras_mut().colorize_clear_on_screen = kind == 2.0;
        }
        self.layer_mark(o);
        if !self.unread_mask_owners.is_empty()
            && let Some(id) = self.last_object().map(|n| n.id)
            && self.layer_marks.contains_key(&id)
            && let Some(kinds) = self.unread_mask_owners.get(&id)
        {
            return Err(super::super::unread_error(kinds.iter()));
        }
        self.constraint_art(o);
        if let Some(turn) = o.text("BBAccumRotation")
            && let Some(id) = self.last_object().map(|n| n.id)
        {
            self.turned = Some((id, turn.trim().parse().unwrap_or(f64::NAN)));
        }
        self.asset_art(o);
        self.perspective_art(o);
        self.placed_page(o);
        self.trace_dictionary(o);
        self.live_paint_dictionary(o);
        self.blend_role(o);
        // An envelope (a distortion, `AIDeformStyle` / `DeformValue`) is written on `%_` lines as
        // a group holding the mesh that shapes it (or its contents, while they are being edited);
        // the distorted art the file's PDF part draws follows on plain lines. That group isn't
        // art, so it goes (#2405), kept aside for the live envelope ([`Reader::end_envelope`]).
        if (o.get("AIDeformStyle").is_some() || o.get("DeformValue").is_some()) && self.drop_envelope_art() {
            return Ok(());
        }
        if let Some(mask) = o.obj("AI9_Mask").or_else(|| o.obj("Mask")) {
            self.object_mask(mask)?;
        }
        if self.after_object && self.last_unread_mask_kinds().is_some() {
            return Ok(());
        }
        // Text wrap: area type below the object in its layer flows around it.
        self.object_wrap(o)?;
        // The object's XML id, which the variable library's bindings name it by. One of an object that
        // leaves the document names nothing, and stays free for another object.
        if let Some(uid) = o.xml_uid()
            && let Some(id) = self.last_object().filter(|n| !matches!(n.kind, NodeKind::Layer { .. })).map(|n| n.id)
            && !self.legacy_left_out.contains(&id)
        {
            if self.bound_xml_ids.contains(&uid) {
                self.referenced.insert(id);
            }
            if self.frames.iter().any(is_legacy_text) {
                // The object may leave the document with the text it is in ([`Self::legacy_text`]).
                self.legacy_xml_ids.push((uid, id));
            } else {
                super::remember_xml_id(&mut self.xml_ids, &mut self.xml_id_bytes, uid, id);
            }
        }
        let name = match self.names.entry(o, "AIArtName") {
            Some(name) => name,
            None => match o.obj("AI10_ArtUID").and_then(|id| self.names.xml_id_name(id)) {
                Some(name) => name,
                None => return Ok(()),
            },
        };
        let Some(n) = self.last_object().filter(|n| !matches!(n.kind, NodeKind::Layer { .. }) && !name.is_empty()) else { return Ok(()) };
        if slot_of(n.name.as_deref()).is_some() {
            let id = n.id;
            self.slot_names.insert(id, name);
        } else if n.extras().trace.is_some() {
            // An Image Trace object keeps the name that makes it one.
            let id = n.id;
            self.trace_name = Some((id, name));
        } else {
            n.name = Some(name);
        }
        Ok(())
    }

    /// Read the opacity mask in the object's dictionary.
    fn object_mask(&mut self, mask: &Obj) -> Result<(), String> {
        let enabled = mask.nums("Disabled").first().copied() != Some(1.0);
        // The object's own: the state after a group can be its last member's ([`Reader::skip_if`]).
        // One that isn't read is no object here, and has the state.
        let state_shows = !self.gs.hidden;
        let owner_shows = self.last_object().map_or(state_shows, |n| n.visible) || self.in_compound();
        let skipped = self.skipped;
        let mut partly_read = false;
        if enabled && self.legacy_mask_left_out() {
            // It had no object to go to, and what it doesn't read matters to none.
        } else if self.leave_out_unread && enabled && (mask.art.is_none() || !mask.unread.is_empty()) {
            return self.leave_out_mask_owner(mask, owner_shows);
        } else if self.leave_out_unread && self.after_unread_object && !self.after_object {
            // It goes with its owner, which isn't read.
            return Ok(());
        } else if let Some(art) = &mask.art {
            if enabled {
                self.skipped += mask.skipped;
                partly_read = mask.partly_read;
            }
            self.attach_object_mask(mask, art, enabled, owner_shows)?;
            // What the art doesn't read matters only when the mask shapes what shows.
            for what in &mask.unread {
                if !enabled {
                    self.hidden_unread.insert(what.clone());
                } else if let Some(op) = what.strip_prefix('`').and_then(|w| w.strip_suffix('`')) {
                    self.note_unknown(op, false);
                } else {
                    self.unreadable(what, false);
                }
            }
            for &note in mask.notes.iter().filter(|_| enabled) {
                self.warn_once_shown(note);
            }
        } else if enabled {
            self.skip_if(owner_shows);
            self.unreadable("opacity masks without readable art", false);
            partly_read = true;
        }
        if !owner_shows {
            self.skipped = skipped;
        }
        // The mask is read after its object ended, hidden or not: a group with it keeps its drawn
        // look when its style has fills or strokes ([`Reader::partly_read`]). Another mask with the
        // object in its art isn't read whole either.
        if partly_read {
            self.leave_out_if(owner_shows);
            if let Some(id) = self.last_object().map(|n| n.id) {
                self.partly_read.insert(id);
            }
        }
        Ok(())
    }

    /// Attach a mask to the object or to the parts that stand for it.
    fn attach_object_mask(&mut self, mask: &Obj, art: &Arc<Node>, enabled: bool, owner_shows: bool) -> Result<(), String> {
        let on = |key: &str| mask.nums(key).first().copied() == Some(1.0);
        let mut value =
            OpacityMask { art: art.clone(), clip: on("Clipping"), invert: on("Inverted"), disabled: on("Disabled"), linked: on("Linked") };
        if self.symbols_own_size
            && self.large_canvas.is_none()
            && self.symbol.is_none()
            && self.pattern.is_none()
            && self.canvas_scale > 1.0
            && !value.linked
            && on(crate::ai_editing::COMPACT_UNLINKED_MASK)
        {
            Arc::make_mut(&mut value.art).extras_mut().compact_unlinked_mask = true;
        }
        self.count_linked_frames(|r| r.copy_weight(&value.art, 1))?;
        // An image's alpha channel is its opacity mask already: that mask's art takes this one,
        // so both cover the image.
        let alpha_masked = self.last_object().map(|n| n.id).is_some_and(|id| self.alpha_masked.contains(&id));
        let parts_take_mask = self.parts_take_mask(&value) || self.mask_whole_again(&value)?;
        if let Some(n) = self.last_object().filter(|n| !parts_take_mask && !matches!(n.kind, NodeKind::Layer { .. })) {
            {
                let mut extras = n.extras_mut();
                match &mut extras.mask {
                    Some(alpha) if alpha_masked => Arc::make_mut(&mut alpha.art).extras_mut().mask = Some(Box::new(value.clone())),
                    mask => *mask = Some(Box::new(value.clone())),
                }
            }
            self.each_linked_frame(|n| n.extras_mut().mask = Some(Box::new(value.clone())));
        } else if enabled && !parts_take_mask {
            self.skip_if(owner_shows);
            self.unreadable("opacity masks without an owning object", false);
        }
        Ok(())
    }

    /// Leave an incomplete mask and its owner out together. Refuse layer masks, clipping paths,
    /// compound parts, and art with pending records or type slots. Styled looks and plug-in
    /// groups also refuse the file when their markers follow the owner.
    fn leave_out_mask_owner(&mut self, mask: &Obj, owner_shows: bool) -> Result<(), String> {
        let mut kinds = mask.unread.clone();
        if mask.art.is_none() {
            kinds.push("opacity masks without readable art".into());
        }
        if self.after_unread_object && !self.after_object {
            self.record_unread_mask(kinds, owner_shows);
            return Ok(());
        }
        let Some(owner) = self.frames.last().and_then(|f| f.children.last()).filter(|_| self.after_object) else {
            if mask.art.is_some() {
                kinds.push("opacity masks without an owning object".into());
            }
            return Err(super::super::unread_error(kinds.iter()));
        };
        if self.mask_owner_must_stay(owner) {
            if mask.art.is_some() && matches!(owner.kind, NodeKind::Layer { .. }) {
                kinds.push("opacity masks without an owning object".into());
            }
            return Err(super::super::unread_error(kinds.iter()));
        }

        // What the owner is in, when that is a copy, lacks it once the frame closes.
        if owner_shows && self.reads_copies(self.hidden_ids.contains(&owner.id)) {
            self.missing.objects += 1;
        }
        // Keep the owner in its frame until it closes so trailing state still refers to it.
        self.unread_mask_owners.insert(owner.id, kinds.clone());
        self.skip_if(owner_shows);
        self.leave_out_if(owner_shows);
        self.record_unread_mask(kinds, owner_shows);
        Ok(())
    }

    /// Record the unread art of a mask that was left out.
    fn record_unread_mask(&mut self, kinds: Vec<String>, owner_shows: bool) {
        for kind in kinds {
            if !owner_shows || !self.containers_show() {
                self.hidden_unread.insert(kind);
            } else if !self.defer_to_mask(&kind) && !self.mark_unread(kind.clone()) {
                if let Some(op) = kind.strip_prefix('`').and_then(|op| op.strip_suffix('`')) {
                    if self.unknown.len() < 16 {
                        self.unknown.insert(op.into());
                    }
                } else {
                    self.unsupported.insert(kind);
                }
            }
        }
    }

    /// The unread kinds of the last child if its mask will leave it out.
    pub(super) fn last_unread_mask_kinds(&self) -> Option<&[String]> {
        if self.unread_mask_owners.is_empty() {
            return None;
        }
        let last = self.frames.last()?.children.last()?;
        self.unread_mask_owners.get(&last.id).map(Vec::as_slice)
    }

    /// Whether dropping the owner would change clipping, break a layer, or leave pending art.
    fn mask_owner_must_stay(&self, owner: &Node) -> bool {
        let Some(frame) = self.frames.last() else { return true };
        if self.in_compound()
            || frame.clips.last().copied() == frame.children.len().checked_sub(1)
            || frame.parts.as_ref().is_some_and(|p| p.last == owner.id)
            || frame.drawn_envelope.is_some()
            || self.envelopes.last().is_some_and(|p| p.depth == self.frames.len())
            || self.plugin_ended.is_some()
            || self.graph.is_some()
        {
            return true;
        }
        let mut must_stay = false;
        vectorcraft_doc::swatches::walk_with_masks(owner, &mut |n| {
            must_stay |= matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Text(_) | NodeKind::Envelope { .. } | NodeKind::Blend { .. })
                || slot_of(n.name.as_deref()).is_some()
                || self.layer_marks.contains_key(&n.id)
                || self.type_paints.contains_key(&n.id)
                || self.type_clips.contains_key(&n.id)
                || self.linked_clips.contains_key(&n.id)
                || self.blend_art.waits.contains_key(&n.id)
                || self.blend_roles.contains_key(&n.id)
                || self.on_path.may_be_member(n.id);
        });
        must_stay
    }

    /// The `/Document` dictionary: the artboards and their display options, the active artboard
    /// (`CropAreaActive`, `/Int`: its index in the `ArtboardArray`, next to it), Document Raster
    /// Effects Settings, Simulate Colored Paper and the transparency grid colors, its color profile
    /// and variable library (the first ones read), its Objects on Path records, its Asset Export
    /// collection and its perspective grid. The artboards of a version 14 file, which has no
    /// `ArtboardArray`, are its `CropAreaArray` ([`crop_area`]).
    pub(super) fn document(&mut self, o: &Obj) {
        self.profile.document(o, &self.lex);
        if !self.variables.present {
            self.variables = variable_library(o, &mut self.names);
            self.bound_xml_ids = self.variables.bindings.iter().filter_map(|b| b.target.clone()).collect();
        }
        self.constraint_data(o);
        self.asset_data(o);
        self.perspective_data(o);
        if let Some(r) = find_entry(o, "AI Auto Rasterize", 0) {
            raster_settings(r, &mut self.doc);
        }
        paper_settings(o, &mut self.doc.setup);
        let Some(holder) = find_holder(o, "ArtboardArray", 0) else {
            if self.crops_are_artboards {
                self.crop_areas(o);
            }
            return;
        };
        let Some(list) = holder.obj("ArtboardArray") else { return };
        let active = typed(holder, "CropAreaActive", "Int");
        for (i, ab) in list.items().enumerate().take(1000) {
            let (p1, p2) = (ab.nums("PositionPoint1"), ab.nums("PositionPoint2"));
            let ([x0, y0, ..], [x1, y1, ..]) = (p1.as_slice(), p2.as_slice()) else { continue };
            let r = Rect::new(*x0, *y0, *x1, *y1).abs();
            if !sane(r) || r.area() <= 0.0 {
                continue;
            }
            let name = self.names.entry(ab, "Name").unwrap_or_else(|| format!("Artboard {}", i + 1));
            let mut board = AiArtboard::new(name, r);
            display_options(ab, &mut board);
            if active == Some(i as f64) {
                self.active_board = Some(self.artboards.len());
            }
            self.artboards.push(board);
        }
    }

    /// The artboards in the `CropAreaArray` of the `/Document` dictionary `o`, and the active one.
    fn crop_areas(&mut self, o: &Obj) {
        let Some(holder) = find_holder(o, "CropAreaArray", 0) else { return };
        let Some(list) = holder.obj("CropAreaArray") else { return };
        let active = typed(holder, "CropAreaActive", "Int");
        for (i, (_, entry)) in list.entries.iter().enumerate().take(1000) {
            let Some(board) = crop_area(entry, i) else { continue };
            if active == Some(i as f64) {
                self.active_board = Some(self.artboards.len());
            }
            self.artboards.push(board);
        }
    }

    // ---- the document ----------------------------------------------------------------------

    /// The artboard of a file without artboards or crop marks: its size around the template
    /// box's center (half a point off the grid). The program of a `.ai` of versions 3 and 4
    /// ([`Reader::legacy_ai`], no `%AI5_FileFormat`), which don't record the artboard's size, has
    /// VectorCraft's own default there, a US Letter artboard (612 × 792 pt); an EPS, or a newer
    /// file without `%AI5_ArtSize`, has none (its page is its bounding box).
    fn sized_board(&self) -> Option<Rect> {
        let (cx, cy) = self.template_center?;
        let [_, _, letter_w, letter_h] = crate::import::LETTER;
        let letter = self.legacy_ai && !self.file_format;
        let (w, h) = self.art_size.or(letter.then_some((letter_w, letter_h)))?;
        // Rounded out, but not off a whole point the decimals in the file only just miss.
        let near = |v: f64| (v - v.round()).abs() < 1e-6;
        let (left, top) = (cx - w / 2.0, cy + h / 2.0);
        let x0 = if near(left) { left.round() } else { left.floor() };
        let y1 = if near(top) { top.round() } else { top.ceil() };
        let r = Rect::new(x0, y1 - h, x0 + w, y1);
        (sane(r) && w > 0.0 && h > 0.0).then_some(r)
    }

    /// The first artboard: the `/Document`'s first, else the crop marks, else [`Self::sized_board`].
    pub(super) fn first_board(&self) -> Option<Rect> {
        self.artboards.first().map(|b| b.rect).or(self.cropmarks).or_else(|| self.sized_board())
    }

    /// Every page the art may be compared with, in the document's space, once the art has started:
    /// each artboard (else the first artboard [`Self::first_board`] gives), since a page of a file's
    /// PDF part can show any of them, and the art's bounding box ([`Self::bbox_board`]), which a page
    /// cropped to the art and the page of the legacy format show ([`pages_of`]). Worked out again
    /// only when the artboards, the art's box or the move into the document have changed.
    pub(super) fn pages_in_doc(&mut self) -> Arc<[Rect]> {
        let sources = (self.to_doc, self.artboards.len(), self.first_board(), self.bbox_board());
        if let Some((from, pages)) = &self.page_cache
            && *from == sources
        {
            return pages.clone();
        }
        let pages: Arc<[Rect]> = pages_of(sources.0, &self.artboards, sources.2, sources.3).into();
        self.page_cache = Some((sources, pages.clone()));
        pages
    }

    /// The page of a file that says nothing of its artboard (the legacy format as other apps write
    /// it): its art's bounding box.
    fn bbox_board(&self) -> Option<Rect> {
        let [x0, y0, x1, y1] = self.hires.or(self.bbox)?;
        Some(Rect::new(x0, y0, x1, y1)).filter(|r| r.width() > 0.0 && r.height() > 0.0)
    }

    /// Art space → the document (fixed when the art starts, from the artboards read by then). A
    /// Large Canvas editing copy is written at 1/N scale ([`Self::large_canvas`]): the factor makes
    /// its art and boxes reach the page's size, which is what the page it is opened beside holds.
    pub(super) fn ensure_space(&mut self) -> Affine {
        if let Some(m) = self.to_doc {
            return m;
        }
        let first = self.first_board().or_else(|| self.bbox_board());
        let top_left = first.map_or(Point::new(0.0, 792.0), |r| Point::new(r.x0, r.y1));
        let s = self.large_canvas.unwrap_or(1.0);
        let m = Affine::new([s, 0.0, 0.0, -s, -s * top_left.x, s * top_left.y]);
        self.to_doc = Some(m);
        m
    }

    /// Art space → where the art being read goes: the document, or while a pattern's definition is
    /// read, the pattern's space (y down). A symbol's definition is written in the symbol's space,
    /// except an envelope's contents in its dictionary (its `AIDeformArtKey` block), which are in the
    /// canvas's space, y down (in the symbol's space in a file without a template box). A definition
    /// in the form of versions 10 to 13 is written in art space
    /// ([`SymbolHead::art_space`](super::types::SymbolHead::art_space)), and the symbol's space is the
    /// canvas's, where its instances' `TransformMatrix` takes the art from.
    pub(crate) fn space(&mut self) -> Affine {
        if self.pattern.is_some() {
            FLIP
        } else if let Some(head) = &self.symbol {
            match self.canvas_origin() {
                Some(o) if head.art_space => Affine::new([1.0, 0.0, 0.0, -1.0, o.x, o.y]),
                Some(o) if !self.envelope_blocks.is_empty() => Affine::translate(-o.to_vec2()),
                _ => Affine::IDENTITY,
            }
        } else {
            self.ensure_space()
        }
    }

    /// How many times as long [`Self::space`] makes a length in art space: a Large Canvas copy's
    /// declared scale in the document, and 1 in a pattern's or a symbol's definition.
    pub(super) fn space_scale(&mut self) -> f64 {
        let k = self.space().determinant().abs().sqrt();
        if k.is_finite() && k > 0.0 { k } else { 1.0 }
    }

    /// Draw the symbols of `doc` `k` times as large, their instances staying as large as they were
    /// ([`crate::import::scale_read_symbols`]), those in the remembered drawn steps of blends and in the
    /// art kept beside the document ([`Self::art_apart`]) too. The blends of the symbols that would then
    /// make another number of steps are their drawn steps again.
    fn scale_symbols(&mut self, doc: &mut Document, k: f64) {
        let mut room = StepRoom::default();
        let back = crate::import::put_back_in_symbols(doc, &self.drawn_steps, k, &mut room);
        room.refill();
        if crate::import::scale_read_symbols(doc, k, &mut room) || back {
            self.warn(crate::import::ai::blend::DRAWN);
        }
        self.step_copies = room.into_copies();
        let foreign = for_copies(&self.step_copies, &self.foreign_groups);
        self.foreign_groups.extend(foreign);
        let back = Affine::scale(1.0 / k);
        for step in self.drawn_steps.objects_mut() {
            crate::import::place_instances_by(step, back);
        }
        // A brush's art holds no instances: its reader has no symbols.
        for n in self.art_apart(None) {
            crate::import::place_instances_in(n, back);
        }
    }

    /// The space an image's matrix is in → where the art being read goes: [`Self::space`], and in a
    /// symbol's art (outside a pattern's definition) the canvas's space turned y up about art space's
    /// origin there, as an instance's matrix in it is; `None` there without a template box. In a
    /// pattern's definition whose images are written that way ([`Self::tile_images_about_canvas`]),
    /// the matrix is in that same space (as the pattern's gradients are written about that point),
    /// taken on into the pattern's space; plain art space without a template box.
    pub(super) fn image_space(&mut self) -> Option<Affine> {
        let about_origin = self.canvas_origin().map(|o| Affine::new([1.0, 0.0, 0.0, -1.0, o.x, o.y]));
        if self.pattern.is_some() && self.tile_images_about_canvas {
            return Some(about_origin.map_or(FLIP, |c| FLIP * c));
        }
        if self.pattern.is_none() && self.symbol.is_some() {
            return about_origin;
        }
        Some(self.space())
    }

    /// The canvas point of art space's origin, from the template box's center (the canvas's): what
    /// a pattern's gradients and the instances in a symbol's art are written about.
    pub(super) fn canvas_origin(&self) -> Option<Point> {
        let t = self.template?;
        let (cx, cy) = ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0);
        let origin = Point::new(CANVAS_CENTRE - cx, CANVAS_CENTRE + cy);
        (origin.x.is_finite() && origin.y.is_finite()).then_some(origin)
    }

    /// The symbols in the symbol list's order, those it doesn't name after them as they were
    /// defined; names it has twice or that no symbol has don't count.
    fn order_symbols(&mut self) {
        let Some(list) = self.symbol_list.take() else { return };
        let mut slots: Vec<Option<Symbol>> = std::mem::take(&mut self.doc.symbols).into_iter().map(Some).collect();
        let at: HashMap<String, usize> = slots.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| (s.name.clone(), i))).collect();
        let mut ordered = Vec::with_capacity(slots.len());
        for name in &list {
            if let Some(s) = self.symbol_names.get(name).and_then(|named| at.get(named)).and_then(|i| slots.get_mut(*i)).and_then(Option::take) {
                ordered.push(s);
            }
        }
        ordered.extend(slots.into_iter().flatten());
        self.doc.symbols = ordered;
    }

    /// The swatches of the palette, `[None]` first, in its order, and its color groups; a gradient
    /// swatch only when its gradient was read, and a pattern swatch only for a pattern of the file's
    /// that was read (in `own`), or, where the file doesn't define it, one of the page's, `page`,
    /// placed as the palette has it in data VectorCraft wrote ([`swatch_xf`](super::ops::swatch_xf)).
    /// `name_notes`, when given, collects the name-note keys of retained labels and inherited gradient
    /// names. Returns `None` when the palette is empty.
    fn palette_swatches(
        &mut self,
        own: &[PatternDef],
        page: &[PatternDef],
        mut name_notes: Option<&mut PaletteNameNotes>,
    ) -> Option<(Vec<Swatch>, Vec<vectorcraft_color::swatch::SwatchGroup>)> {
        if self.palette.is_empty() {
            return None;
        }
        let palette = std::mem::take(&mut self.palette);
        // File keys and display names for shortened references resolved against page patterns.
        let mut shown = Vec::new();
        let own = pattern_tiles(own);
        // The page's patterns, without those whose name the file gives a pattern of its own.
        let mut page = pattern_tiles(page);
        self.global_names.pattern_names().for_each(|name| {
            page.remove(name);
        });
        let mut swatch = |mut e: crate::import::ai::palette::Entry| -> Option<Swatch> {
            use crate::import::ai::palette::Cell;
            let label_of_paint = !e.from_paint && !matches!(e.cell, Cell::Color { .. });
            let (paint, global, spot) = match e.cell {
                Cell::Color { color, global, spot } => (Paint::solid(color), global, spot),
                // A swatch named by its gradient or pattern takes the name that got in the document.
                // A gradient swatch's own paint does not link to a swatch; art painted with the
                // gradient links to it.
                Cell::Gradient(g) => {
                    let gp = vectorcraft_color::gradient::GradientPaint::new(self.gradients.get(&g)?.clone());
                    if e.from_paint {
                        e.name = self.global_names.get(Global::Gradient, &g).to_string();
                        if let Some(notes) = name_notes.as_deref_mut() {
                            notes.shortened_gradient |= obj::paint_shown(&g).1;
                            notes.keys.push((ReadAs::GRADIENT, g));
                        }
                    }
                    (Paint::Gradient(Box::new(gp)), false, false)
                }
                Cell::Pattern(p, matrix) => {
                    let defined = self.global_names.defined(Global::Pattern, &p);
                    let pattern = defined.map_or_else(|| obj::paint_text(&p), str::to_string);
                    if defined.is_none() && self.global_names.pattern_is_unread(&p) {
                        return None;
                    }
                    // A page pattern stands in only for one the editing data doesn't define.
                    let known = if defined.is_some() { &own } else { &page };
                    let found = *known.get(pattern.as_str())?;
                    // The matrix goes by the tile of the file's own definition: `own` can have another
                    // pattern of that name before it.
                    let tile = self.pattern_tiles.get(&p).copied().unwrap_or(found);
                    let xf = if self.symbols_own_size { super::ops::swatch_xf(matrix, tile) } else { Affine::IDENTITY };
                    if defined.is_none() && pattern != p {
                        shown.push((p, pattern.clone()));
                    }
                    if e.from_paint {
                        e.name.clone_from(&pattern);
                    }
                    (Paint::Pattern { pattern, xf }, false, false)
                }
            };
            if let Some(notes) = name_notes.as_deref_mut()
                && let Some(label) = e.read_as.or_else(|| label_of_paint.then(|| e.name.clone()))
            {
                notes.keys.push((ReadAs::LABEL, label));
            }
            Some(Swatch { name: e.name, paint, global, spot })
        };
        let mut swatches = vec![Swatch { name: "[None]".into(), paint: Paint::None, global: false, spot: false }];
        swatches.extend(palette.swatches.into_iter().filter_map(&mut swatch));
        let groups: Vec<_> = palette
            .groups
            .into_iter()
            .map(|(name, s)| vectorcraft_color::swatch::SwatchGroup { name, swatches: s.into_iter().filter_map(&mut swatch).collect() })
            .collect();
        shown.into_iter().for_each(|(name, shown)| self.global_names.show(name, shown));
        Some((swatches, groups))
    }

    /// Whether art, a swatch of the file's palette or a graphic style paints with pattern `name`, as the
    /// file names it.
    fn paints_with(&self, name: &str) -> bool {
        use crate::import::ai::palette::Cell;
        let swatch = |e: &crate::import::ai::palette::Entry| matches!(&e.cell, Cell::Pattern(p, _) if p == name);
        self.painted_patterns.contains(name)
            || self.palette.swatches.iter().chain(self.palette.groups.iter().flat_map(|(_, s)| s)).any(swatch)
            || self.style_patterns().any(|p| p == name)
    }

    /// The patterns the file's art styles paint with, by their names in the file.
    pub(super) fn style_patterns(&self) -> impl Iterator<Item = &String> {
        use crate::import::ai::style::StyleItem;
        let partial = self.style_list.iter().filter_map(|raw| Some(&self.styles.get(&self.names.quiet(raw))?.partial.as_ref()?.style));
        self.styles
            .values()
            .chain(partial)
            .flat_map(|st| st.items.iter().chain(&st.simple_pattern).chain(st.one_paint.iter().flatten().flatten()))
            .filter_map(|i| match i {
                StyleItem::Pattern { name, .. } | StyleItem::Stroke { pattern: Some((name, ..)), .. } => Some(name),
                _ => None,
            })
    }

    /// The swatches of the file's named colors and patterns, added to `doc`'s, and the new name of
    /// each color that took a numbered one, with a warning if a mesh spot ink still clashes with a
    /// local process swatch, and one if a spot ink and a global process color can't be told apart, by
    /// their full colors or at a tint that the file uses.
    ///
    /// Color operators and image inks come first (a gradient, defined before the art, names a global
    /// process color as a stop and would otherwise make it an ink, #1771), followed by mesh corner
    /// colors, gradient stop colors, type colors, header custom colors, and style colors. A type color of a name that a
    /// mesh corner has too comes before both the mesh's and a gradient stop's, except a process color
    /// of the name of a mesh's spot ink ([`before_mesh`]). The first definition
    /// makes its swatch and replaces a default of that name when the file has no palette of its own (`own_palette`). A reserved name in
    /// brackets, such as `[None]`, keeps its swatch. Then each pattern gets a swatch. A color whose
    /// name a gradient or pattern swatch of the palette has, a mesh spot ink whose name a local
    /// process swatch has, and a pattern whose name another swatch has, take the first free
    /// "Name 2", "Name 3"…
    /// ([`free_swatch_name`]) once the other colors and the patterns have their swatches;
    /// a pattern a swatch already paints with gets no other. Then a name that is both a spot ink's and a
    /// global process color's gets a swatch for the other one ([`split_kinds`]). The spot inks of placed PDFs (`placed`)
    /// come last ([`place_inks`]).
    fn file_swatches(&self, doc: &mut Document, own_palette: bool, type_colors: &[super::Named], placed: &[&PlacedInk]) -> (NewNames, Vec<String>) {
        let mut defined = std::collections::HashSet::new();
        let mut clashes = vec![];
        // The swatch names there are, looked up rather than scanned for each name a file defines
        // (`Document::swatch` also knows the registration colour).
        let mut have: std::collections::HashSet<String> = doc.swatches_iter().map(|s| s.name.clone()).collect();
        have.insert(vectorcraft_color::swatch::REGISTRATION.to_string());
        // The names a swatch of another kind than a gradient or pattern has.
        let mut solid: std::collections::HashSet<String> =
            doc.swatches_iter().filter(|s| !matches!(s.paint, Paint::Gradient(_) | Paint::Pattern { .. })).map(|s| s.name.clone()).collect();
        let mesh_names = self.mesh_names();
        let local_clashes: std::collections::HashSet<String> = doc
            .swatches_iter()
            .filter(|s| own_palette && !s.global && !s.spot && matches!(s.paint, Paint::Solid { .. }))
            .filter(|s| mesh_names.get(s.name.as_str()) == Some(&true))
            .map(|s| s.name.clone())
            .collect();
        // The names of `local_clashes` whose spot ink takes a numbered name, with the ink's color, and the
        // process colors of those names.
        let (mut inks_apart, mut process): (HashMap<String, Tints>, HashMap<String, Tints>) = Default::default();
        let colors = self
            .spots
            .iter()
            .chain(type_colors.iter().filter(|n| before_mesh(&mesh_names, n)))
            .chain(&self.mesh_spots)
            .chain(&self.stop_spots)
            .chain(type_colors)
            .map(|n| (n, n.spot))
            .chain(self.custom_colors.iter().map(|n| (n, true)))
            .chain(self.style_colors().map(|n| (n, n.spot)));
        for (n, spot) in colors {
            let first = defined.insert(n.name.clone());
            let swatch = Swatch { name: n.name.clone(), paint: Paint::solid(n.color), global: true, spot };
            let reserved = n.name.starts_with('[') && n.name.ends_with(']');
            if have.insert(n.name.clone()) {
                solid.insert(n.name.clone());
                doc.swatches.push(swatch);
            } else if !reserved && local_clashes.contains(&n.name) {
                // A process color of the name keeps it, and may come before the ink.
                if !spot {
                    process.entry(n.name.clone()).or_insert_with(|| tints_of(n, &self.names));
                } else if let std::collections::hash_map::Entry::Vacant(ink) = inks_apart.entry(n.name.clone()) {
                    ink.insert(tints_of(n, &self.names));
                    clashes.push(swatch);
                }
            } else if !reserved && first {
                if !own_palette && let Some(default) = doc.swatch_mut(&n.name) {
                    *default = swatch;
                    solid.insert(n.name.clone());
                } else if !solid.contains(&n.name) {
                    clashes.push(swatch);
                }
            }
        }
        let mut unnamed = vec![];
        for pattern in doc.patterns.iter().map(|p| p.name.clone()).collect::<Vec<_>>() {
            if have.insert(pattern.clone()) {
                doc.swatches.push(Swatch {
                    paint: Paint::Pattern { pattern: pattern.clone(), xf: Affine::IDENTITY },
                    name: pattern,
                    global: false,
                    spot: false,
                });
            } else {
                unnamed.push(pattern);
            }
        }
        // Every color and pattern name now has a swatch, so a numbered name takes none of them. The
        // names taken and the patterns painted with are looked up rather than scanned for each one.
        let mut taken: std::collections::HashSet<String> = swatch_names(doc).into_keys().collect();
        let mut painted: std::collections::HashSet<String> = doc
            .swatches_iter()
            .filter_map(|s| match &s.paint {
                Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                _ => None,
            })
            .collect();
        let (mut renamed, mut next) = (HashMap::new(), HashMap::new());
        for swatch in clashes {
            let name = free_swatch_name(&mut taken, &mut next, &swatch.name);
            renamed.insert(swatch.name.clone(), name.clone());
            doc.swatches.push(Swatch { name, ..swatch });
        }
        for pattern in unnamed {
            if !painted.insert(pattern.clone()) {
                continue;
            }
            let name = free_swatch_name(&mut taken, &mut next, &pattern);
            doc.swatches.push(Swatch { paint: Paint::Pattern { pattern, xf: Affine::IDENTITY }, name, global: false, spot: false });
        }
        let mut warnings: Vec<String> = local_clashes
            .iter()
            .any(|name| !renamed.contains_key(name))
            .then(|| "some gradient meshes lose their spot inks because local process swatches have the same names".to_string())
            .into_iter()
            .collect();
        let mut kinds = self.two_kinds(type_colors);
        kinds.retain(|(spot, _)| !local_clashes.contains(&spot.name));
        let (apart, alike) = split_kinds(doc, &kinds, &self.names, &renamed, |base| free_swatch_name(&mut taken, &mut next, base));
        // A local swatch keeps no link, so a process color at a tint that the ink can have too follows the ink.
        let process: HashMap<String, OneOfTwo> = process
            .into_iter()
            .filter_map(|(name, own)| {
                let other = *inks_apart.get(&name)?;
                Some((name, OneOfTwo { own, other }))
            })
            .collect();
        // At a tint where the two look alike, art in the one is linked to the swatch of the other. The full color tells
        // which of the two a gradient stop has.
        let mut uses = self.certain_kinds(type_colors).chain(&self.stop_spots);
        let shares = |n: &super::Named| {
            let of_two = apart.get(&n.name).map(|a| &a.color).or_else(|| process.get(&n.name));
            of_two.is_some_and(|of_two| of_two.is_alike_in(n))
        };
        if alike || process.values().any(OneOfTwo::alike) || uses.any(shares) {
            warnings.push("a spot ink and a global process color with the same name share one swatch where their colors or tints match".to_string());
        }
        // A link at no tint has no color to be found by, so it stays with the name, or follows the ink where a local swatch
        // has the name.
        let mut certain = self.certain_kinds(type_colors);
        let of_second = |n: &super::Named| apart.get(&n.name).map_or(!n.spot && process.contains_key(&n.name), |a| a.spot == n.spot);
        if certain.any(|n| n.is_blank() && of_second(n)) {
            warnings
                .push("colors at a 0% tint are linked to the first swatch of a name that a spot ink and a global process color share".to_string());
        }
        // Before the links of placed inks join `renamed`: they aren't names of the file.
        let numbered = renamed.iter().map(|(name, new)| (new, name)).chain(apart.iter().map(|(name, a)| (&a.name, name)));
        let in_file: HashMap<String, String> = numbered.map(|(new, name)| (new.clone(), name.clone())).collect();
        self.source_tints(doc, &in_file);
        place_inks(doc, placed, &in_file, &mut renamed, |base| free_swatch_name(&mut taken, &mut next, base));
        (NewNames { renamed, process, apart }, warnings)
    }

    /// The named colors of the file that tell whether they are spot inks: those of the art's color
    /// operators and image inks, the type (`type_colors`), the mesh corners and the art styles. A
    /// gradient stop takes the kind of its name's operators, and a color of the header is read as an ink.
    fn certain_kinds<'n>(&'n self, type_colors: &'n [super::Named]) -> impl Iterator<Item = &'n super::Named> {
        self.spots.iter().chain(type_colors).chain(&self.mesh_spots).chain(self.style_colors())
    }

    /// The names that the file defines both as a spot ink and as a global process color
    /// ([`Self::certain_kinds`]), each with its first color of either kind, the spot ink first.
    fn two_kinds<'n>(&'n self, type_colors: &'n [super::Named]) -> Vec<(&'n super::Named, &'n super::Named)> {
        let mut first: HashMap<&str, (Option<&super::Named>, Option<&super::Named>)> = HashMap::new();
        let mut both = vec![];
        for n in self.certain_kinds(type_colors) {
            let (spot, process) = first.entry(n.name.as_str()).or_default();
            let (own, other) = if n.spot { (spot, process) } else { (process, spot) };
            if own.is_none() {
                *own = Some(n);
                if other.is_some() {
                    both.push(n.name.as_str());
                }
            }
        }
        let pair = |name: &str| first.get(name).and_then(|(spot, process)| Some(((*spot)?, (*process)?)));
        both.into_iter().filter_map(pair).collect()
    }

    /// For a library, whose layers aren't read: the swatches of the file's colors and of the spot inks of
    /// placed PDFs (`placed`), the new names among them, and the warnings on them. `None` when a link's
    /// name is enough to find its color ([`Self::referenced_file_swatches`]).
    fn library_swatches(&self, placed: &[&PlacedInk]) -> Option<(Vec<Swatch>, NewNames, Vec<String>)> {
        let type_named: Vec<super::Named> = self.type_colors().into_iter().filter_map(|(_, (_, named))| named.clone()).collect();
        if placed.is_empty() && self.two_kinds(&type_named).is_empty() {
            return None;
        }
        let mut inks = Document::new(1.0, 1.0);
        inks.swatches.clear();
        inks.swatch_groups.clear();
        let (new_names, warnings) = self.file_swatches(&mut inks, true, &type_named, placed);
        Some((inks.swatches.to_vec(), new_names, warnings))
    }

    /// Record in `doc` the RGB color that the tints of each spot swatch of the file are mixed from
    /// ([`Document::tint_sources`]), for swatches with the CMYK color the file gives beside it.
    /// `in_file` has the names in the file of the swatches that got new ones.
    fn source_tints(&self, doc: &mut Document, in_file: &HashMap<String, String>) {
        if self.names.sources.is_empty() {
            return;
        }
        let mut sources = std::collections::BTreeMap::new();
        for w in doc.swatches_iter().filter(|w| w.spot) {
            let name = in_file.get(&w.name).unwrap_or(&w.name);
            if let Some(source) = self.names.tint_source(name)
                && w.paint.color() == Some(source.shown)
            {
                sources.entry(w.name.clone()).or_insert(source);
            }
        }
        doc.tint_sources = sources.into();
    }

    /// The names that mesh corners are linked to, each with whether it is a spot ink of one.
    fn mesh_names(&self) -> HashMap<&str, bool> {
        let mut names = HashMap::new();
        for n in &self.mesh_spots {
            *names.entry(n.name.as_str()).or_insert(false) |= n.spot;
        }
        names
    }

    /// The brushes read ([`brush::finish_brushes`]) and the notes for those that weren't and for the
    /// settings that weren't; `None` when the file has no brush objects (the document keeps the
    /// default brushes). The objects read as their drawn look in the art the brushes use count toward
    /// the note on drawn looks, once for each art.
    fn brush_library(&mut self) -> Option<(Vec<vectorcraft_brush::Brush>, Vec<String>)> {
        if !self.brush_objects {
            return None;
        }
        let drafts = std::mem::take(&mut self.brush_drafts);
        let settings_unread = brush::settings_unread(&drafts, &self.brushes_kept.taken, &self.brush_art);
        let (lib, left_out) = brush::finish_brushes(drafts, &self.brushes_kept.taken, &self.brush_art, self.brush_order.as_deref());
        let used: std::collections::HashSet<NodeId> = lib.iter().flat_map(|b| b.art()).map(|a| a.id).collect();
        let (mut appearance_left_out, mut styles_past_limit) = (false, false);
        for (name, art) in &self.brush_art {
            if used.contains(&art.id) {
                self.drawn_looks += self.brush_art_looks.get(name).copied().unwrap_or(0);
                appearance_left_out |= self.brush_art_appearance_left_out.contains(name);
                styles_past_limit |= self.brush_art_styles_past_limit.contains(name);
            }
        }
        let left_out = left_out + self.brushes_unread;
        let mut notes = vec![];
        for (lost, note) in [(appearance_left_out, APPEARANCE_LEFT_OUT), (styles_past_limit, STYLES_PAST_LIMIT)] {
            if lost && self.defs_only {
                notes.push(note.to_owned());
            } else if lost {
                self.warn(note);
            }
        }
        if left_out > 0 {
            notes.push(brush::left_out_note(left_out));
        }
        notes.extend(settings_unread);
        Some((lib, notes))
    }

    /// Count the colors of the brush art that the brushes `lib` use after the colors read so far,
    /// in the order the art was read: its named colors make swatches, and its colors count toward
    /// the color mode. Art that no brush of `lib` uses brings none of its colors. The art brings
    /// at most [`brush::MAX_BRUSH_ART_COLORS`] different color names in all (a name counts twice when it is
    /// both a spot ink's and a process color's), in the same order of
    /// precedence as [`Self::file_swatches`]. Colors past the limit still count toward the color mode.
    fn count_brush_art_colors(&mut self, lib: &[vectorcraft_brush::Brush]) {
        let used: std::collections::HashSet<NodeId> = lib.iter().flat_map(|b| b.art()).map(|a| a.id).collect();
        let mut names: Vec<(NodeId, String)> = self.brush_art.iter().filter(|(_, a)| used.contains(&a.id)).map(|(n, a)| (a.id, n.clone())).collect();
        names.sort();
        let mut first = FirstColors::new(brush::MAX_BRUSH_ART_COLORS);
        let mut meshes = vec![];
        let mut stops = vec![];
        for (_, name) in names {
            let Some(colors) = self.brush_art_colors.remove(&name) else { continue };
            self.spots.extend(colors.spots.into_iter().filter(|n| first.keep(n)));
            meshes.push(colors.mesh_spots);
            stops.push(colors.stop_spots);
            self.cmyk_colors += colors.cmyk;
            self.rgb_colors += colors.rgb;
            self.mixed_inks |= colors.mixed_inks;
        }
        for (colors, swatches) in [(meshes, &mut self.mesh_spots), (stops, &mut self.stop_spots)] {
            swatches.extend(colors.into_iter().flatten().filter(|n| first.keep(n)));
        }
    }

    /// The appearance of listed art style `st`, named `name`, whose tiles `space` places, with its
    /// `brushes`. Of a style that [`appearance_from_art_style`] doesn't read, the part that is read
    /// ([`part_of_art_style`]); `losses` says what it goes without. `None`, with the reason in `losses`,
    /// for a style that isn't read at all and for one with a pattern that isn't read whole.
    fn listed_appearance(&self, name: &str, st: &ArtStyle, space: Affine, brushes: &OwnBrushes, losses: &mut StyleLosses) -> Option<Appearance> {
        let patterned = st.patterned() || st.partial.as_ref().is_some_and(|rest| rest.pattern_left_out || rest.style.patterned());
        let scribbled = st.scribbled_pattern();
        if patterned && (scribbled || !st.plain) {
            let detail = if scribbled { "Scribble on its pattern could not be recreated." } else { "Its pattern settings are unsupported." };
            losses.patterned.push(format!("{} `{name}`. {detail}", crate::import::GRAPHIC_STYLE_LOOK_UNREAD));
            return None;
        }
        let mut tile_unread = false;
        let mut pattern = |tile: &str, matrix: Option<[f64; 6]>, controls: &[f64]| {
            let paint = super::ops::style_pattern(tile, matrix, controls, &self.pattern_tiles, &self.v7_patterns, &self.global_names, space);
            if paint.is_none() {
                tile_unread = true;
                let tile = obj::paint_text(tile);
                losses.patterned.push(format!("{} `{name}`. Tile `{tile}` could not be restored.", crate::import::GRAPHIC_STYLE_TILE_UNREAD));
            }
            paint
        };
        let mut parts = StyleParts { gradients: &self.gradients, arrowheads: &self.arrowheads, pattern: &mut pattern, brushes: &brushes.whole };
        if let Some(whole) = appearance_from_art_style(st, &mut parts) {
            return Some(whole);
        }
        if patterned {
            if !tile_unread {
                losses.patterned.push(format!("{} `{name}`. Its appearance settings are unsupported.", crate::import::GRAPHIC_STYLE_LOOK_UNREAD));
            }
            return None;
        }
        if st.partial.is_some() {
            parts.brushes = &brushes.part;
        }
        let Some((part, left_out)) = part_of_art_style(st, &mut parts) else {
            losses.left_out.push(format!("`{name}`"));
            return None;
        };
        if !left_out.is_empty() {
            losses.in_part.push(format!("`{name}` ({})", at_most(&left_out)));
        }
        Some(part)
    }

    /// The graphic styles of the style list, in its order: each listed name the art styles define with
    /// an appearance [`Self::listed_appearance`] reads, once (a name listed again or empty is left out),
    /// with ids from 1. `brushes`: [`Self::style_brushes`].
    fn graphic_styles(&self, space: Affine, brushes: &StyleBrushes) -> ListedStyles {
        let mut styles: Vec<GraphicStyle> = vec![];
        let mut ids = HashMap::new();
        let mut losses = StyleLosses::default();
        let mut seen = std::collections::HashSet::new();
        let none = OwnBrushes::default();
        for raw in &self.style_list {
            let name = self.names.quiet(raw);
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            let Some(st) = self.styles.get(&name) else {
                losses.left_out.push(format!("`{name}`"));
                continue;
            };
            let own = brushes.get(&name).unwrap_or(&none);
            let Some(mut appearance) = self.listed_appearance(&name, st, space, own, &mut losses) else { continue };
            // A Large Canvas copy's styles are at its art's scale ([`Self::ensure_space`]).
            if let Some(s) = self.large_canvas.filter(|s| *s != 1.0) {
                appearance.scale_strokes(s);
                appearance.scale_effects(s, crate::import::data_effect_scaling(self.symbols_own_size));
            }
            appearance.keep_strokes_in_range();
            let id = u32::try_from(styles.len() + 1).unwrap_or(u32::MAX);
            ids.insert(name.clone(), id);
            let mut style = GraphicStyle { id, ..GraphicStyle::new(name, appearance) };
            if let Some((opacity, blend, isolate, knockout)) = st.transparency {
                (style.opacity, style.blend, style.isolate, style.knockout) = (opacity, blend, isolate, knockout);
            }
            styles.push(style);
        }
        let warning = (!losses.patterned.is_empty()).then(|| losses.patterned.join(" "));
        ListedStyles { styles, ids, warning, notes: losses.notes() }
    }

    /// Link the objects of `links` in `doc`'s layers, symbols and patterns to their graphic styles
    /// ([`link_styles`]). So are those that are not in the document: in the drawn art of the live
    /// envelopes, which may take their place again, and in the contents of the envelopes of type.
    fn link_art_to_styles(&mut self, doc: &mut Document, links: &HashMap<NodeId, u32>, styles: &[GraphicStyle]) {
        link_styles(&mut doc.layers, links, styles, 0);
        for symbol in &mut doc.symbols {
            link_styles(std::slice::from_mut(&mut symbol.art), links, styles, 0);
        }
        for pattern in &mut doc.patterns {
            link_styles(&mut pattern.art, links, styles, 0);
        }
        let drawn = self.envelopes_drawn.iter_mut().map(|(_, art)| art);
        let contents = self.typed_envelopes.iter_mut().flat_map(|e| e.before.iter_mut().chain(e.inner.iter_mut()));
        for n in drawn.chain(contents) {
            link_styles_of(n, links, styles);
        }
    }

    /// Everything that isn't read on layers that show, when it is left out of them
    /// ([`Reader::leave_out_unread`]). `None` when it isn't.
    fn take_left_out(&mut self) -> Option<BTreeSet<String>> {
        if !self.leave_out_unread {
            return None;
        }
        let mut kinds = std::mem::take(&mut self.unsupported);
        kinds.extend(std::mem::take(&mut self.unknown).into_iter().map(|op| format!("`{op}`")));
        // The marks stay for the checks still to come, which look for art that isn't read whole.
        kinds.extend(self.unread.kinds().cloned());
        Some(kinds)
    }

    /// An error that names everything in the data that isn't read, when there is any.
    fn check_supported(&mut self) -> Result<(), Unread> {
        let ops: Vec<String> = self.unknown.iter().map(|op| format!("`{op}`")).collect();
        if !self.unsupported.is_empty() || !ops.is_empty() {
            let error = super::super::unread_error(self.unsupported.iter().chain(&ops));
            // The mode that the colors of the brushes' art count toward, as in [`Self::finish`].
            if let Some((lib, _)) = self.brush_library() {
                self.count_brush_art_colors(&lib);
            }
            let again = Some(self.color_mode()).filter(|mode| self.left_out_shared.has(*mode));
            return Err(Unread { error, again });
        }
        Ok(())
    }

    /// Moves the patterns of `parts` that the art of `doc`, the art of `brushes` or the art kept beside
    /// the layers (drawn looks and envelopes, blends' drawn steps) paints with to `doc`. Returns what all
    /// that art uses.
    fn bring_placed_patterns(
        &mut self,
        parts: &mut PlacedParts,
        doc: &mut Document,
        brushes: Option<&mut Vec<vectorcraft_brush::Brush>>,
    ) -> PaintsUsed {
        let mut used = PaintsUsed::default();
        if parts.is_empty() {
            return used;
        }
        doc.visit_paints(&mut |paint| used.paint(paint));
        doc.visit_images(|_, image| used.image(&image.key));
        self.art_apart(brushes).for_each(|n| used.art(n));
        self.drawn_steps.objects().for_each(|n| used.art(n));
        let patterns = parts.take_patterns(&mut used, doc);
        for p in &patterns {
            let colors = parts.colors_of(&p.name);
            self.foreign_tiles.extend(p.art.iter().map(|n| (n.id, colors.clone())));
        }
        doc.patterns.extend(patterns);
        used
    }

    /// Tag `doc` with the profile in the data, and put its art into that profile ([`IntoProfile`]), with
    /// the art of `brushes`, of the patterns of graph designs (`designs`) and the art kept beside the
    /// layers (drawn looks and envelopes, blends' drawn steps). Returns a note when the profile isn't
    /// used, or not for the images.
    fn put_in_profile(
        &mut self,
        doc: &mut Document,
        brushes: Option<&mut Vec<vectorcraft_brush::Brush>>,
        designs: &mut [(String, PatternDef)],
    ) -> Option<String> {
        let untagged = self.profile.tag(doc);
        // Without the entry that says they are in the profile, the samples of the images in data
        // VectorCraft wrote may be sRGB numbers: those images stay untagged.
        let images = if self.symbols_own_size && !self.profile.images { Default::default() } else { std::mem::take(&mut self.rgb_rasters) };
        let (groups, tiles) = (std::mem::take(&mut self.foreign_groups), std::mem::take(&mut self.foreign_tiles));
        let Some(into) = IntoProfile::new(doc, &images, &groups, self.node_room.chunks) else { return untagged };
        let mut into = into.with_tiles(&tiles);
        doc.art_roots_mut().for_each(|n| into.node(Arc::make_mut(n)));
        if let Some(lib) = brushes {
            into.brushes(lib, &self.brush_art);
        }
        self.art_apart(None).for_each(|n| into.node(n));
        let steps = self.drawn_steps.objects_mut();
        designs.iter_mut().flat_map(|(_, p)| &mut p.art).chain(steps).for_each(|n| into.node(Arc::make_mut(n)));
        let note = into.note.map(str::to_string);
        into.finish(doc);
        untagged.or(note)
    }

    /// Links the colors of `doc`, of the art of `brushes`, of the patterns of graph designs (`designs`)
    /// and of the art kept beside the layers (drawn looks and envelopes, blends' drawn steps) to the names
    /// `new_names` has for theirs, and makes the images there show those that `keys` has for their keys.
    fn follow_names(
        &mut self,
        new_names: &NewNames,
        keys: &HashMap<String, String>,
        doc: &mut Document,
        brushes: Option<&mut Vec<vectorcraft_brush::Brush>>,
        designs: &mut [(String, PatternDef)],
    ) {
        if new_names.is_empty() && keys.is_empty() {
            return;
        }
        let mut follow = |color: &mut vectorcraft_color::Color, link: &mut Option<String>, tint: &mut f32| new_names.follow(color, link, *tint);
        doc.map_solid_paints(&mut follow);
        plates::show_in(doc, keys);
        for n in self.art_apart(brushes) {
            vectorcraft_doc::swatches::map_node_solid_paints(n, &mut follow);
            plates::show(n, keys);
        }
        for n in designs.iter_mut().flat_map(|(_, p)| &mut p.art).chain(self.drawn_steps.objects_mut()) {
            vectorcraft_doc::swatches::map_shared_solid_paints(n, &mut follow);
            if !keys.is_empty() {
                plates::show(Arc::make_mut(n), keys);
            }
        }
    }

    /// The color mode of the document: the one the header gives (`%AI9_ColorModel`), or else the
    /// one most of the colors read so far are in, RGB when neither has more.
    pub(super) fn color_mode(&self) -> ColorMode {
        if self.color_model.unwrap_or(self.cmyk_colors > self.rgb_colors) { ColorMode::Cmyk } else { ColorMode::Rgb }
    }

    /// Take `model` as the color model the header gives (`Some(true)`: CMYK), and its black as the
    /// color of the art that comes before any color. A reader of a definition takes its file's, and
    /// one whose data has no such header the document's where that is known before it reads.
    pub(super) fn set_color_model(&mut self, model: Option<bool>) {
        self.color_model = model;
        if model.is_some() {
            self.gs.settle_black(default_black(self.color_mode()));
        }
    }

    /// The painting state that a dictionary's art and a pattern's layer start with.
    pub(super) fn fresh_state(&self) -> GState {
        let mut gs = GState::default();
        if self.color_model.is_some() {
            gs.settle_black(default_black(self.color_mode()));
        }
        gs
    }

    /// [`settle_black`] in the symbols and patterns read and in the art of the brushes `lib`, for a
    /// file whose layers aren't read, in the color mode [`read_definitions`] read them in.
    fn settle_definitions(&mut self, lib: &mut [vectorcraft_brush::Brush]) {
        let black = default_black(self.color_mode());
        self.doc.map_paints(&mut |p| settle_black(p, black));
        for n in lib.iter_mut().flat_map(|b| b.art_mut()) {
            vectorcraft_doc::swatches::map_node_paints(n, &mut |p| settle_black(p, black));
        }
    }

    /// The art read that isn't in the document: the art of the brushes `lib`, the looks of warped
    /// type, the type with dashes aligned to corners in its style, the parts of the envelopes that
    /// wait for their type, the drawn art of the live ones and the looks kept for objects in opacity
    /// masks. The remembered drawn steps of blends are shared art, which the callers go through on
    /// their own.
    fn art_apart<'s>(&'s mut self, lib: Option<&'s mut Vec<vectorcraft_brush::Brush>>) -> impl Iterator<Item = &'s mut Node> {
        lib.into_iter()
            .flatten()
            .flat_map(|b| b.art_mut())
            .chain(self.warped_type.iter_mut().map(|w| &mut w.look))
            .chain(self.dashed_type.iter_mut().map(|d| Arc::make_mut(&mut d.styled)))
            .chain(self.typed_envelopes.iter_mut().flat_map(|e| e.before.iter_mut().chain(&mut e.inner)))
            .chain(self.envelopes_drawn.iter_mut().map(|(_, drawn)| drawn))
            .chain(self.masked_looks.values_mut())
    }

    /// Settle the objects that the data never closed, each with a warning.
    fn settle_unclosed(&mut self) {
        if self.graph.is_some() {
            self.graph_plain();
            self.graph = None;
            self.warn(super::types::GRAPH_UNENDED);
        }
        // Envelopes whose plugin never closed them keep their drawn art.
        for p in std::mem::take(&mut self.envelopes) {
            self.warn(crate::import::ai::envelope::drawn_note(p.typed));
        }
        self.settle_unclosed_plugins();
    }

    /// Warn when Image Trace or Live Paint keeps its drawn art and hidden source.
    pub(super) fn settle_unclosed_plugins(&mut self) {
        if self.trace.take().is_some() {
            self.warn(super::trace::DRAWN);
        }
        if self.live_paint.pending.take().is_some() {
            self.warn(super::live_paint::DRAWN);
        }
    }

    /// Give the document its assets, with the art of waiting envelopes and drawn blend steps counted as present.
    fn apply_assets(&mut self) {
        fn hold(n: &Node, held: &mut std::collections::HashSet<NodeId>) {
            held.insert(n.id);
            n.children().into_iter().flatten().for_each(|c| hold(c, held));
        }
        let mut held = std::collections::HashSet::new();
        self.typed_envelopes.iter().flat_map(|e| e.before.iter().chain(&e.inner)).for_each(|n| hold(n, &mut held));
        self.drawn_steps.objects().for_each(|n| hold(n, &mut held));
        if super::assets::apply(&mut self.doc, &self.assets, &held) {
            self.warn(super::assets::CUT);
        }
    }

    pub(super) fn finish(mut self) -> Result<Structure, Unread> {
        self.settle_unclosed();
        // A pending record can move an owner out of the frame that would have dropped it.
        if !self.unread_mask_owners.is_empty() {
            return Err(super::super::unread_error(self.unread_mask_owners.values().flatten()).into());
        }
        let left_out_kinds = self.take_left_out();
        if left_out_kinds.is_none() {
            self.check_supported()?;
        }
        if self.doc.layers.is_empty() {
            return Err("it has no layers".to_string().into());
        }
        let to_doc = self.ensure_space();
        let artboard = self.first_board();
        // Before the artboards are taken below: the pages are the artboards' and the art's box.
        let pages = self.pages_in_doc();
        self.check_symbols();
        // A large canvas scale given after the first layer: the layers are made at another scale.
        if self.scales_symbol_type_alone(to_doc) {
            return Err("its large canvas scale comes after layers, and its symbols hold type".to_string().into());
        }
        if self.has_barred_symbol() {
            return Err("its large canvas scale comes after symbols with blends that become type or patterns".to_string().into());
        }
        self.order_symbols();
        self.unclip_deep_linked_type()?;
        self.name_legacy_assets();
        let keys = self.typed_blends.iter().flat_map(|b| &b.slots).copied().collect();
        drop_commented_copies(&mut self.doc.layers, &self.hidden_ids, &keys, self.dashed_type.iter().map(|d| d.slot));
        self.show_drawn_art_as_envelopes();
        self.paint_slot_frames();
        self.paint_symbol_frames();
        self.name_ungrouped_type();
        super::on_path::apply(&mut self.doc, &self.on_path);
        self.settle_waiting_groups();
        self.note_lost_type_masks();
        self.finish_perspective();
        self.apply_assets();
        self.read_arrowheads(true);
        let mut doc = std::mem::replace(&mut self.doc, Document::new(1.0, 1.0));
        // A Large Canvas copy's symbols are at its art's scale too ([`Self::ensure_space`]), except
        // in data VectorCraft wrote. The importer makes the type in them at the same scale.
        let symbol_scale = self.symbol_scale();
        if let Some(s) = symbol_scale {
            self.scale_symbols(&mut doc, s);
            crate::symbol_guides::scale(&mut self.symbol_guides, s);
        }
        // The active artboard, when it is not the first (the default).
        let active = self.active_board.filter(|i| *i > 0 && *i < self.artboards.len());
        let boards: Vec<AiArtboard> = if self.artboards.is_empty() {
            artboard.or_else(|| self.bbox_board()).map(|r| vec![AiArtboard::new("Artboard 1".to_string(), r)]).unwrap_or_default()
        } else {
            std::mem::take(&mut self.artboards)
        };
        let board_rects: Vec<Rect> = boards.iter().map(|b| b.rect).collect();
        doc.artboards = boards
            .into_iter()
            .enumerate()
            .map(|(i, b)| Artboard {
                id: i as u32 + 1,
                name: b.name,
                rect: to_doc.transform_rect_bbox(b.rect),
                locked: false,
                show_center_mark: b.center_mark,
                show_cross_hairs: b.cross_hairs,
                show_video_safe_areas: b.safe_areas,
                video_ruler_pixel_aspect_ratio: b.par,
                color: None,
                guide_label: None,
            })
            .collect();
        if doc.artboards.is_empty() {
            let rect = doc.art_bounds().filter(|r| sane(*r) && r.area() > 0.0).unwrap_or(Rect::new(0.0, 0.0, 612.0, 792.0));
            doc.artboards = vec![Artboard {
                id: 1,
                name: "Artboard 1".into(),
                rect,
                locked: false,
                show_center_mark: false,
                show_cross_hairs: false,
                show_video_safe_areas: false,
                video_ruler_pixel_aspect_ratio: 1.0,
                color: None,
                guide_label: None,
            }];
        }
        doc.recenter_canvas();
        doc.opened_artboard = active.and_then(|i| doc.artboards.get(i)).map(|a| a.id);
        if !self.ruler_guides.is_empty() {
            let ids: Vec<u32> = doc.artboards.iter().map(|a| a.id).collect();
            let (candidates, centre) = (std::mem::take(&mut self.ruler_guides), self.template_center);
            let pick = |id: NodeId| -> Option<Guide> {
                let (a, b) = candidates.get(&id)?;
                let (vertical, board) = ruler_guide(*a, *b, centre, &board_rects)?;
                let p = to_doc * *a;
                let artboard = match board {
                    Some(i) => Some(*ids.get(i)?),
                    None => None,
                };
                let pos = if vertical { p.x } else { p.y };
                pos.is_finite().then_some(Guide { artboard, ..Guide::new(vertical, pos) })
            };
            take_ruler_guides(&mut doc.layers, &pick, 0);
        }
        let style_brushes = self.style_brushes();
        let mut brushes = self.brush_library();
        if let Some((lib, _)) = &brushes {
            self.count_brush_art_colors(lib);
        }
        doc.color_mode = self.color_mode();
        if doc.color_mode == ColorMode::Cmyk {
            let (swatches, groups) = vectorcraft_color::default_swatches(ColorMode::Cmyk.model());
            (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
        }
        // The patterns of placed PDFs that the art kept paints with, and their spot inks.
        let mut parts = self.placed_parts.take().unwrap_or_default();
        self.warnings.extend(parts.inks_warning());
        let used = self.bring_placed_patterns(&mut parts, &mut doc, brushes.as_mut().map(|(lib, _)| lib));
        let placed_inks = parts.inks_in(&used);
        if let Some(u) = self.ruler_units.and_then(ruler_unit) {
            doc.units = u;
            doc.units_from_file = true;
        }
        // A pattern only graphs use, as a design, is a graph design and no pattern.
        let designs: HashMap<String, String> = self
            .graph_designs
            .iter()
            .filter(|(name, _)| !self.paints_with(name))
            .map(|(name, (design, _))| (self.global_names.get(Global::Pattern, name).to_string(), design.clone()))
            .collect();
        let mut graph_labels = std::mem::take(&mut self.graph_labels);
        doc.patterns.retain(|p| {
            let design = designs.get(&p.name);
            graph_labels.patterns.extend(design.filter(|_| !graph_labels.styled.is_empty()).map(|design| (design.clone(), p.clone())));
            design.is_none()
        });
        // The file's own swatches in place of the defaults, in its order and colour groups.
        let own_palette = match self.palette_swatches(&doc.patterns, &[], None) {
            Some((swatches, groups)) => {
                (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
                true
            }
            None => false,
        };
        let type_colors = self.type_colors();
        let type_named: Vec<super::Named> = type_colors.iter().filter_map(|(_, (_, named))| named.clone()).collect();
        let (new_names, swatch_warnings) = self.file_swatches(&mut doc, own_palette, &type_named, &placed_inks);
        let type_colors: Vec<(String, Paint)> = type_colors
            .into_iter()
            .map(|(style, (paint, _))| {
                let mut paint = paint.clone();
                // A color that took a free name is linked by that name.
                if let Paint::Solid { color, swatch: Some(link), tint } = &mut paint
                    && let Some(new) = new_names.of(link, color, *tint)
                {
                    link.clone_from(new);
                }
                (style.clone(), paint)
            })
            .collect();
        self.warnings.extend(swatch_warnings);
        if let Some(author) = self.author.take() {
            doc.metadata.author = author;
        }
        // Before the styles, which objects are linked to by the colors they end up with.
        let black = default_black(doc.color_mode);
        let black_set = if doc.color_mode == ColorMode::Cmyk { self.cmyk_black_set } else { self.rgb_black_set };
        let left_out = self.left_out_shared.has(doc.color_mode);
        // In this mode the paths read as one don't share a fill.
        if self.clips_shared.has_other(doc.color_mode) {
            return Err(super::containers::CLIPS_TOO_DEEP.to_string().into());
        }
        let mut unset = doc.map_paints(&mut |p| settle_black(p, black));
        for n in self.art_apart(brushes.as_mut().map(|(lib, _)| lib)) {
            unset += vectorcraft_doc::swatches::map_node_paints(n, &mut |p| settle_black(p, black));
        }
        // The patterns of graph designs, which can be patterns of the document again, and the drawn
        // steps of blends, which can be its art again.
        for n in graph_labels.patterns.iter_mut().flat_map(|(_, p)| &mut p.art).chain(self.drawn_steps.objects_mut()) {
            unset += vectorcraft_doc::swatches::map_shared_paints(n, &mut |p| settle_black(p, black));
        }
        // The file's graphic styles in place of the defaults, and the objects linked to them.
        let ListedStyles { styles, ids, warning, notes } = self.graphic_styles(to_doc, &style_brushes);
        self.warnings.extend(warning.into_iter().chain(notes));
        let styles_read = !styles.is_empty();
        if styles_read {
            let links = self.style_links.iter().filter_map(|(node, name)| Some((*node, *ids.get(name)?))).collect();
            let links = with_copies(links, &self.step_copies, self.node_room.most);
            if !links.is_empty() {
                self.link_art_to_styles(&mut doc, &links, &styles);
                for art in self.drawn_steps.objects_mut() {
                    link_styles(std::slice::from_mut(art), &links, &styles, 0);
                }
                for (_, pattern) in &mut graph_labels.patterns {
                    link_styles(&mut pattern.art, &links, &styles, 0);
                }
                link_look_styles(&mut self.masked_looks, &links, &styles);
            }
            self.dashed_type.iter_mut().for_each(|d| {
                let links = ids.get(&d.style).map(|id| (d.slot, *id)).into_iter().collect();
                link_styles(std::slice::from_mut(&mut d.styled), &links, &styles, 0);
            });
            doc.graphic_styles = styles.into();
        } else if self.style_list_filled == Some(true) && !self.warnings.iter().any(|w| w == STYLES_UNREAD) {
            self.warnings.push(STYLES_UNREAD.to_string());
        }
        // The colors linked to a color that took a free name follow it, and so do the plates of images
        // with such an ink. The plates of inks that aren't kept take no other color's name.
        let keys = parts.name_plates(&new_names.renamed, &swatch_names(&doc), &mut doc.images);
        self.follow_names(&new_names, &keys, &mut doc, brushes.as_mut().map(|(lib, _)| lib), &mut graph_labels.patterns);
        let untagged = self.put_in_profile(&mut doc, brushes.as_mut().map(|(lib, _)| lib), &mut graph_labels.patterns);
        if !self.pattern_appearance_left_out.is_empty() {
            self.warn(APPEARANCE_LEFT_OUT);
        }
        if !self.pattern_styles_past_limit.is_empty() {
            self.warn(STYLES_PAST_LIMIT);
        }
        let mut warnings = self.warnings;
        if let Some((lib, notes)) = brushes {
            vectorcraft_brush::store(&mut doc, &lib);
            warnings.extend(notes);
        }
        warnings.extend(untagged);
        self.drawn_looks += self.pattern_looks.values().sum::<usize>();
        if self.drawn_looks > 0 {
            warnings.push(format!("{DRAWN_LOOKS} ({}): their appearance isn't editable yet", self.drawn_looks));
        }
        let variables = std::mem::take(&mut self.variables);
        warnings.extend(variables.note());
        if variables.present {
            doc.variables = variables.variables.into();
        }
        let (bindings, bindings_skipped) = (variables.bindings, variables.bindings_skipped);
        // Symbols that hold instances of themselves can't be drawn: those instances go before the
        // layers are compared with the page.
        let mut frames_of_left_keys = vec![];
        if !doc.symbols.is_empty() {
            // Merging objects would leave the own art of a blend that waits for its type, hidden, among
            // the art round it: that art leaves first, and the blends keep their drawn steps.
            if !self.typed_blends.is_empty() && doc.layers_too_deep() {
                let waiting = super::super::blend::TypedBlends { blends: std::mem::take(&mut self.typed_blends), budget: 0, grown: None };
                let slots = waiting.slots();
                doc.walk(|n| {
                    let name = n.name.as_deref().filter(|_| slots.contains(&n.id));
                    frames_of_left_keys.extend(slot_of(name).flatten().map(|story| (story, slot_frame(name))));
                });
                let drawn = super::super::blend::DRAWN;
                if waiting.settle(&mut doc, Some) > 0 && !warnings.iter().any(|w| w == drawn) {
                    warnings.push(drawn.to_string());
                }
            }
            doc.limit_depth_noting(&mut warnings);
        }
        warnings.extend(self.names.notes());
        // The patterns of the styles that are one paint, which the text document's characters
        // name for their fills and strokes, placed in art space: type on the layers takes them into
        // the document and type in a symbol into the symbol's space, each as its own place goes.
        // With them, those styles' swatch colors.
        let art = Affine::IDENTITY;
        let type_paints: Vec<(String, Paint)> = self
            .styles
            .iter()
            .filter_map(|(style, st)| {
                let Some(crate::import::ai::style::StyleItem::Pattern { name, matrix, controls }) = &st.simple_pattern else { return None };
                let paint = super::ops::carried_pattern(name, *matrix, controls, &self.pattern_tiles, &self.v7_patterns, &self.global_names, art)?;
                Some((style.clone(), paint))
            })
            .chain(type_colors)
            .collect();
        // With them, those styles' gradients, each read only for characters that name its style.
        let file = Arc::new(FilePaints::new(self.gradients, self.global_names, new_names, art));
        let type_gradients = self.styles.into_iter().filter_map(|(style, st)| Some((style, TypePaint::gradient(st.simple_gradient?, &file))));
        let text_paints = type_paints.into_iter().map(|(style, paint)| (style, TypePaint::read(paint, &file))).chain(type_gradients).collect();
        let mut envelopes_drawn = self.envelopes_drawn;
        take_envelope_properties(&mut envelopes_drawn, &doc);
        let misses_type = |b: &BindingRef| {
            let id = b.target.as_ref().and_then(|target| self.xml_ids.get(target).copied().flatten());
            let hides = || doc.variables.variable(&b.variable).is_some_and(|v| v.kind == VariableKind::Visibility);
            id.is_some_and(|id| self.shared_type_stand_ins.contains(&id) || (self.unpainted_type_groups.contains(&id) && hides()))
        };
        if !(self.shared_type_stand_ins.is_empty() && self.unpainted_type_groups.is_empty()) && bindings.iter().any(misses_type) {
            warnings.push(SHARED_TYPE_BINDING.to_string());
        }
        name_legacy_slots(&mut self.xml_ids, &self.legacy_slot_ids);
        let looks = super::super::envelope::clipped_looks(&doc, &self.restyled);
        for look in &mut self.warped_type {
            look.left_out = look.left_out.and_then(|_| looks.get(&look.slot).copied());
        }
        Ok(Structure {
            doc,
            to_doc,
            bbox: self.hires.or(self.bbox),
            artboard,
            template: self.template,
            hidden_unread: self.hidden_unread,
            unread: if left_out_kinds.is_some() { vec![] } else { self.unread.into_marks() },
            left_out_kinds,
            unread_elsewhere: self.unread_elsewhere,
            unread_links: links_by_object(self.unread_links, &self.unlinked),
            type_fills: self.type_fills,
            slot_names: self.slot_names,
            slot_frames: self.slot_frames,
            type_clips: self.type_clips.clone(),
            restyled: self.restyled.iter().filter_map(|(id, _)| Some((*id, *looks.get(id)?))).collect(),
            restyled_instances: self.restyled_instances,
            placeholders: self.placeholders,
            placed_elsewhere: self.placed_elsewhere,
            placed_pages: self.placed_pages,
            placed_eps: self.placed_eps,
            envelopes_drawn,
            warped_type: super::super::envelope::WarpedType {
                looks: self.warped_type,
                dashed: self.dashed_type,
                dash_checks: self.dash_checks,
                masked: self.masked_looks,
                alpha_masked: self.alpha_masked,
                shadows_in_look: self.shadows_in_look,
                envelopes: self.typed_envelopes,
                checks: self.envelope_checks,
                spent: self.envelope_spent,
                pages: pages.to_vec(),
                non_printing: false,
                alone: None,
                type_clips: self.type_clips,
            },
            typed_blends: super::super::blend::TypedBlends { blends: self.typed_blends, budget: self.blend_budget, grown: None },
            frames_of_left_keys,
            drawn_steps: self.drawn_steps,
            styles_read,
            text_paints,
            page_widths: Default::default(),
            canvas_scale: self.canvas_scale,
            symbols_own_size: self.symbols_own_size,
            symbol_scale: symbol_scale.unwrap_or(1.0),
            says_hidden: self.says_hidden,
            symbol_guides: self.symbol_guides,
            template_layers_flagged: self.template_layers_flagged,
            xml_ids: self.xml_ids,
            text_looks: self.text_looks.into_iter().map(|(group, slot)| (slot, group)).collect(),
            looks_beside: self.looks_beside,
            type_left_plain: self.type_left_plain.into_iter().map(|(slot, beside)| TypeLeftPlain { slot, beside }).collect(),
            bindings,
            bindings_skipped,
            mixed_inks: self.mixed_inks,
            graph_labels,
            line_strokes: HashMap::new(),
            unset_black: left_out || self.color_model.is_none() && black_set && (unset > 0 || self.unset_black_dropped),
            warnings,
        })
    }
}

/// [`link_styles`] for one object, `n`, that is not in the layers.
fn link_styles_of(n: &mut Node, links: &HashMap<NodeId, u32>, styles: &[GraphicStyle]) {
    let empty = Node::group(n.id, vec![]);
    let mut one = Arc::new(std::mem::replace(n, empty));
    link_styles(std::slice::from_mut(&mut one), links, styles, 0);
    *n = Arc::unwrap_or_clone(one);
}

/// [`link_styles`] for what each of `looks`, the drawn looks kept for objects in opacity masks
/// ([`Reader::masked_looks`]), holds.
fn link_look_styles(looks: &mut std::collections::BTreeMap<NodeId, Node>, links: &HashMap<NodeId, u32>, styles: &[GraphicStyle]) {
    for look in looks.values_mut() {
        if let Some(mask) = look.extras_if_any().and_then(|e| e.mask.as_mut()) {
            link_styles(std::slice::from_mut(&mut mask.art), links, styles, 0);
        }
        if let Some(members) = look.children_mut() {
            link_styles(members, links, styles, 0);
        }
    }
}

/// `links`, the graphic styles of objects by id, with those of the copies `copies` made of them for the
/// steps of blends ([`StepRoom::copies`]), up to `most`, as many as the reader keeps.
fn with_copies(mut links: HashMap<NodeId, u32>, copies: &[(NodeId, NodeId)], most: usize) -> HashMap<NodeId, u32> {
    let copied = for_copies(copies, &links);
    let room = most.saturating_sub(links.len());
    links.extend(copied.into_iter().take(room));
    links
}

/// The objects of `doc`'s layers and symbols and of `steps`, opacity masks included, that are linked to a
/// graphic style, each with the style's id.
pub(crate) fn linked_styles<'a>(doc: &'a Document, steps: impl Iterator<Item = &'a Arc<Node>>) -> HashMap<NodeId, u32> {
    let mut linked = HashMap::new();
    for n in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(steps) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| linked.extend(n.extras().graphic_style.map(|style| (n.id, style))));
    }
    linked
}

/// Link the copies `copies` in `doc`'s layers and symbols ([`StepRoom::copies`]) to the graphic styles of
/// the objects they are made from (`linked`, the [`linked_styles`] before they were copied), each only when
/// it has the style's look ([`link_styles`]). The art and the styles are in the same units.
pub(crate) fn link_copies(doc: &mut Document, copies: &[(NodeId, NodeId)], linked: &HashMap<NodeId, u32>) {
    let links: HashMap<NodeId, u32> = for_copies(copies, linked).into_iter().collect();
    if links.is_empty() {
        return;
    }
    let Document { layers, symbols, graphic_styles, .. } = doc;
    link_styles(layers, &links, graphic_styles, 0);
    for symbol in symbols {
        link_styles(std::slice::from_mut(&mut symbol.art), &links, graphic_styles, 0);
    }
}

/// Link the objects of `links` among `nodes` to their graphic style's id, each only when it has its
/// style's appearance and transparency (`styles`, whose ids are 1, 2, … in order), their members
/// and their opacity masks' art included. A path, which has no contents, takes the style's contents
/// slot.
fn link_styles(nodes: &mut [Arc<Node>], links: &HashMap<NodeId, u32>, styles: &[GraphicStyle], depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for n in nodes {
        if let Some(id) = links.get(&n.id)
            && let Some(g) = id.checked_sub(1).and_then(|i| styles.get(usize::try_from(i).ok()?)).filter(|g| g.id == *id)
        {
            let mut appearance = (*n.appearance).clone();
            if !n.is_container() && !matches!(n.kind, NodeKind::Text(_) | NodeKind::Image(_)) {
                appearance.contents_index = g.appearance.contents_index;
            }
            // A panel style's gradients name no swatch. One fitted to the object does, and has the
            // style's stops all the same.
            let style = g.appearance_on(n);
            if g.transparency_matches(n) && (style.is_style_of(&appearance) || fit_style_gradients(n, &style, &mut appearance)) {
                let n = Arc::make_mut(n);
                n.appearance = appearance.into();
                n.extras_mut().graphic_style = Some(*id);
            }
        }
        if n.extras().mask.is_some()
            && let Some(m) = Arc::make_mut(n).extras_mut().mask.as_mut()
        {
            link_styles(std::slice::from_mut(&mut m.art), links, styles, depth + 1);
        }
        if n.children().is_some_and(|c| !c.is_empty())
            && let Some(c) = Arc::make_mut(n).children_mut()
        {
            link_styles(c, links, styles, depth + 1);
        }
    }
}

/// A linked path may carry the fitted panel gradient as a placed gradient in its drawn look.
/// Restore the fit only when placing the style on this path gives the same gradient and appearance.
fn fit_style_gradients(n: &Node, style: &Appearance, appearance: &mut Appearance) -> bool {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || !style.has_unplaced_gradient() {
        return false;
    }
    let Some(bounds) = n.geometric_bounds() else { return false };
    let mut placed = style.clone();
    let mut fitted = appearance.clone();
    for (expected, actual) in placed.items.iter_mut().zip(&mut fitted.items) {
        let bounds = match expected {
            AppearanceItem::Stroke(stroke) => stroke.paint_bounds(bounds),
            AppearanceItem::Fill(_) => bounds,
        };
        if let (Paint::Gradient(expected), Paint::Gradient(actual)) = (expected.paint_mut(), actual.paint_mut())
            && !expected.is_placed()
            && matches!(expected.gradient.kind, GradientKind::Linear | GradientKind::Radial)
            && actual.is_placed()
        {
            expected.pin(bounds);
            if !same_fitted_place(expected, actual) {
                return false;
            }
            expected.geom = actual.geom;
            if expected.swatch.is_none() {
                expected.swatch.clone_from(&actual.swatch);
            }
            let angle = expected.angle;
            expected.angle = actual.angle;
            actual.geom = None;
            actual.angle = angle;
        }
    }
    if placed.is_style_of(appearance) && style.is_style_of(&fitted) {
        *appearance = fitted;
        true
    } else {
        false
    }
}

/// The dictionary of entry `key` in `o` or the dictionaries it holds.
/// How far (points) a ruler guide's ends may lie from the canvas's or an artboard's edges.
const GUIDE_TOLERANCE: f64 = 0.01;

/// Whether the straight guide path from `a` to `b` (art space) is a ruler guide → whether it is
/// vertical, and the index in `boards` of the artboard it belongs to (`None`: a canvas guide). A
/// canvas guide runs across the whole canvas, 16,383 points centred on the template box's
/// centre `centre`; an artboard guide runs from edge to edge of one artboard of `boards`, inside it.
fn ruler_guide(a: Point, b: Point, centre: Option<(f64, f64)>, boards: &[Rect]) -> Option<(bool, Option<usize>)> {
    let near = |u: f64, v: f64| (u - v).abs() <= GUIDE_TOLERANCE;
    let vertical = match (near(a.x, b.x), near(a.y, b.y)) {
        (true, false) => true,
        (false, true) => false,
        _ => return None,
    };
    let (along, across) = if vertical { ((a.y.min(b.y), a.y.max(b.y)), a.x) } else { ((a.x.min(b.x), a.x.max(b.x)), a.y) };
    if let Some((cx, cy)) = centre {
        let c = if vertical { cy } else { cx };
        if near(along.0, c - CANVAS_CENTRE) && near(along.1, c + CANVAS_CENTRE) {
            return Some((vertical, None));
        }
    }
    let mut on = boards.iter().enumerate().filter(|(_, r)| {
        let (ends, sides) =
            if vertical { ((r.min_y(), r.max_y()), (r.min_x(), r.max_x())) } else { ((r.min_x(), r.max_x()), (r.min_y(), r.max_y())) };
        near(along.0, ends.0) && near(along.1, ends.1) && (sides.0..=sides.1).contains(&across)
    });
    match (on.next(), on.next()) {
        (Some((i, _)), None) => Some((vertical, Some(i))),
        _ => None,
    }
}

/// Makes the children of the layers and sublayers of `nodes` that `pick` makes a guide of into
/// ruler guide nodes with the same ids, names, locks and visibility, moved to the top of their layer
/// in their order.
fn take_ruler_guides(nodes: &mut [Arc<Node>], pick: &dyn Fn(NodeId) -> Option<Guide>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for n in nodes {
        if !matches!(n.kind, NodeKind::Layer { .. }) {
            continue;
        }
        let Some(kids) = Arc::make_mut(n).children_mut() else { continue };
        let mut guides = vec![];
        kids.retain(|k| match pick(k.id) {
            Some(g) => {
                let mut n = Node::new(k.id, NodeKind::RulerGuide { vertical: g.vertical, pos: g.pos, angle: g.angle, artboard: g.artboard });
                n.name = k.name.clone();
                n.locked = k.locked;
                n.visible = k.visible;
                guides.push(Arc::new(n));
                false
            }
            None => true,
        });
        take_ruler_guides(kids, pick, depth + 1);
        kids.extend(guides);
    }
}

pub(super) fn find_entry<'o>(o: &'o Obj, key: &str, depth: usize) -> Option<&'o Obj> {
    find_holder(o, key, depth).and_then(|h| h.obj(key))
}

/// How many dictionaries deep [`find_holder`] looks.
const MAX_HOLDER_DEPTH: usize = 8;

/// The dictionary that [`find_entry`] finds the entry `key` in: `o` or one it holds.
pub(super) fn find_holder<'o>(o: &'o Obj, key: &str, depth: usize) -> Option<&'o Obj> {
    find_with(o, &|o| o.obj(key).is_some(), depth)
}

/// The first dictionary with an entry `key`, whatever its value is: `o` or one it holds.
pub(super) fn find_keyed<'o>(o: &'o Obj, key: &str, depth: usize) -> Option<&'o Obj> {
    find_with(o, &|o| o.get(key).is_some(), depth)
}

/// The first dictionary that `is` picks: `o` or one it holds.
fn find_with<'o>(o: &'o Obj, is: &dyn Fn(&Obj) -> bool, depth: usize) -> Option<&'o Obj> {
    if depth > MAX_HOLDER_DEPTH {
        return None;
    }
    if is(o) {
        return Some(o);
    }
    o.entries.iter().flat_map(|(_, v)| v.iter()).filter_map(V::obj).find_map(|c| find_with(c, is, depth + 1))
}

/// The first dictionary, `o` or one it holds, that has an entry of any of `keys`, whatever the
/// entry's value.
fn find_with_any<'o>(o: &'o Obj, keys: &[&str], depth: usize) -> Option<&'o Obj> {
    if depth > 8 {
        return None;
    }
    if keys.iter().any(|key| o.get(key).is_some()) {
        return Some(o);
    }
    o.entries.iter().flat_map(|(_, v)| v.iter()).filter_map(V::obj).find_map(|c| find_with_any(c, keys, depth + 1))
}

// ---- the variable library -----------------------------------------------------------------

/// Caps on the variable library of the editing data, as Load Variable Library has them: the XML
/// nodes read, the variables and data sets kept, the characters of a name, and the bytes of the
/// names and values kept. Past those, the objects bound to the variables.
const MAX_LIBRARY_NODES: usize = 2_000_000;
const MAX_LIBRARY_VARIABLES: usize = 256;
const MAX_LIBRARY_BINDINGS: usize = 100_000;
const MAX_LIBRARY_DATASETS: usize = 1_000;
const MAX_LIBRARY_NAME: usize = 255;
const MAX_LIBRARY_BYTES: usize = 8 << 20;
/// The most XML nodes in the `data` elements of graph values that are read, and the most bytes of the
/// graph values kept. They are counted apart from the caps above, so that graph values take no room
/// from the names and the other values.
const MAX_LIBRARY_GRAPH_NODES: usize = 1_000_000;
const MAX_LIBRARY_GRAPH_BYTES: usize = 8 << 20;

/// The variable library in `o` or the dictionaries it holds: XML nodes (`/XMLNode`), each with its
/// name (`xmlnode-nodename`), value (`xmlnode-nodevalue`), type (`xmlnode-nodetype`: 1 an element, 2
/// an attribute, 3 text), children (`xmlnode-children`, an array in order) and attributes
/// (`xmlnode-attributes`, a dictionary of attribute nodes). The library is a `variableSets` element
/// holding a `variableSet` (its `locked` attribute `none`, or `variableAndTypes` when the variables
/// are locked), with a `variables` element of `variable` elements (`varName`, and `trait`:
/// `textcontent`, `visibility`, `fileref` or `graphdata`; another trait or none is a variable of
/// unknown kind), and a `sampleDataSets` element (`activeDataSet`, the data set shown) of
/// `sampleDataSet` elements (`dataSetName`). A `variable` bound to an object has a `docRef` attribute
/// whose value is the object's XML id (`/XMLUIDREF`); a variable bound to several objects is
/// declared once for each, with the same name and trait. In a data set, the element named after a
/// variable holds its value: `p` elements of text, one paragraph each; a `/Bool` text, whether its
/// objects show; a linked file's URL (`file://`) or path; a graph's `data` element
/// ([`LibraryWalk::graph_value`]). What is malformed, repeated or past the caps (a declaration, a
/// data set, a value, a setting, a second `variableSet`) is left out and counted; a library past
/// [`MAX_LIBRARY_NODES`] isn't read. Text that isn't UTF-8 is read in the encoding of `names`, which
/// gets a note on each such name of a variable or a data set.
fn variable_library(o: &Obj, names: &mut obj::Names) -> VariableRead {
    let Some(sets) = find_variable_sets(o, 0) else { return VariableRead::default() };
    let mut legacy = HashMap::new();
    let read = read_variable_sets(&library_in_utf8(sets, names.encoding, &mut legacy, 0));
    for name in read.variables.variables.iter().map(|v| &v.name).chain(read.variables.datasets.iter().map(|d| &d.name)) {
        if let Some(replaced) = legacy.get(name) {
            names.note(name, *replaced);
        }
    }
    read
}

/// The XML nodes of a variable library with their text (a `/String` or `/UnicodeString` entry, whose
/// strings a long one is written across are joined first: a string may end inside a character) in
/// UTF-8, so that an element named after a variable and that variable's name are alike whatever
/// the encoding. `legacy` gets the text that wasn't UTF-8, trimmed as [`library_name`] trims it, and
/// whether parts of it weren't valid in the encoding either.
fn library_in_utf8(o: &Obj, encoding: NameEncoding, legacy: &mut HashMap<String, bool>, depth: usize) -> Obj {
    let mut out = o.clone();
    if depth > MAX_DEPTH {
        return out;
    }
    for (_, values) in &mut out.entries {
        match values.split_last_mut() {
            Some((V::Name(ty), strings)) if matches!(ty.as_str(), "String" | "UnicodeString") && strings.iter().all(|v| matches!(v, V::Str(_))) => {
                let bytes: Vec<u8> = strings.iter().flat_map(|v| if let V::Str(s) = v { s.as_slice() } else { &[] }).copied().collect();
                let (text, not_utf8, replaced) = encoding.decoded(&bytes);
                if not_utf8 {
                    legacy.insert(text.trim().to_string(), replaced);
                }
                let ty = V::Name(ty.clone());
                *values = vec![V::Str(text.into_bytes()), ty];
            }
            _ => {
                for v in values.iter_mut() {
                    if let V::Obj(child) = v {
                        *child = std::rc::Rc::new(library_in_utf8(child, encoding, legacy, depth + 1));
                    }
                }
            }
        }
    }
    for v in &mut out.content {
        if let V::Obj(child) = v {
            *child = std::rc::Rc::new(library_in_utf8(child, encoding, legacy, depth + 1));
        }
    }
    out
}

/// The `variableSets` XML node in `o` or the dictionaries it holds.
fn find_variable_sets(o: &Obj, depth: usize) -> Option<&Obj> {
    if depth > MAX_DEPTH {
        return None;
    }
    if o.ty == "XMLNode" && element_name(o).as_deref() == Some("variableSets") {
        return Some(o);
    }
    o.items().find_map(|c| find_variable_sets(c, depth + 1))
}

/// A value of an XML node's entry, by the type the editing data gives it.
#[derive(Clone, Debug, PartialEq)]
enum XmlValue {
    /// A `/String` or `/UnicodeString`: its strings joined (a long one is written across lines).
    Text(String),
    /// A `/Bool`.
    Bool(bool),
}

/// The value of entry `key` of the XML node `o`; `None` without it, when it is of another type, or
/// when its text is longer than [`MAX_LIBRARY_BYTES`].
fn xml_value(o: &Obj, key: &str) -> Option<XmlValue> {
    let (V::Name(ty), rest) = o.get(key)?.split_last()? else { return None };
    match ty.as_str() {
        "String" | "UnicodeString" => {
            let len = rest.iter().map(|v| if let V::Str(s) = v { s.len() } else { 0 }).fold(0usize, usize::saturating_add);
            if len > MAX_LIBRARY_BYTES {
                return None;
            }
            let mut bytes = Vec::with_capacity(len);
            for v in rest {
                let V::Str(s) = v else { return None };
                bytes.extend_from_slice(s);
            }
            Some(XmlValue::Text(obj::text(&bytes)))
        }
        "Bool" => match rest {
            [V::Num(n)] if *n == 0.0 => Some(XmlValue::Bool(false)),
            [V::Num(n)] if *n == 1.0 => Some(XmlValue::Bool(true)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `o` is an XML node of type `ty` (1 an element, 2 an attribute, 3 text).
fn is_node(o: &Obj, ty: f64) -> bool {
    o.ty == "XMLNode" && o.nums("xmlnode-nodetype") == [ty]
}

/// The name of the XML node `o` as the file writes it, prefix and all.
fn node_name(o: &Obj) -> Option<String> {
    match xml_value(o, "xmlnode-nodename")? {
        XmlValue::Text(name) => Some(name),
        XmlValue::Bool(_) => None,
    }
}

/// Whether `o` is an element whose name without its prefix is `name`.
fn is_element(o: &Obj, name: &str) -> bool {
    is_node(o, 1.0) && node_name(o).is_some_and(|n| n.rsplit(':').next() == Some(name))
}

/// The text of the attribute `name` (without its prefix) of the element `o`.
fn xml_attribute(o: &Obj, name: &str) -> Option<String> {
    let attributes = o.obj("xmlnode-attributes").filter(|a| a.ty == "Dictionary")?;
    let node = attributes.items().find(|a| is_node(a, 2.0) && node_name(a).is_some_and(|n| n.rsplit(':').next() == Some(name)))?;
    match xml_value(node, "xmlnode-nodevalue")? {
        XmlValue::Text(text) => Some(text),
        XmlValue::Bool(_) => None,
    }
}

/// A name of the library (a variable's or a data set's): trimmed, not empty and at most
/// [`MAX_LIBRARY_NAME`] characters.
fn library_name(name: Option<String>) -> Option<String> {
    let name = name?.trim().to_string();
    (!name.is_empty() && name.chars().count() <= MAX_LIBRARY_NAME).then_some(name)
}

/// The file path of a linked file's value: a `file://` URL (`file:////Users/…`) as its path, its
/// `%XX` escapes decoded (a URL that names a host other than `localhost` as a network path,
/// `//host/…`), or an absolute path as it is. White space around it isn't part of it.
fn linked_path(text: &str) -> Option<String> {
    let text = text.trim_matches([' ', '\t', '\n', '\r']);
    let drive = |p: &str| matches!(p.as_bytes(), [l, b':', ..] if l.is_ascii_alphabetic());
    let path = match text.strip_prefix("file://") {
        Some(rest) => {
            let rest = rest.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(rest);
            if rest.starts_with('/') {
                let p = percent_decoded(rest.trim_start_matches('/'));
                if drive(&p) { p } else { format!("/{p}") }
            } else {
                // A host: the share it names.
                format!("//{}", percent_decoded(rest))
            }
        }
        None => text.to_string(),
    };
    (path.len() > 1 && (path.starts_with('/') || path.starts_with("\\\\") || drive(&path))).then_some(path)
}

/// `s` with `%XX` escapes decoded (a file URL's path); as it is when the decoded bytes aren't UTF-8.
fn percent_decoded(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = tail
            .get(..2)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b == b'%' => {
                out.push(v);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// The object an element's `docRef` attribute names: `None` without one, `Some(None)` when its
/// value isn't an XML id (`/XMLUIDREF`) of at most [`MAX_LIBRARY_NAME`] characters.
fn doc_ref(o: &Obj) -> Option<Option<String>> {
    let attributes = o.obj("xmlnode-attributes").filter(|a| a.ty == "Dictionary")?;
    let node = attributes.items().find(|a| is_node(a, 2.0) && node_name(a).is_some_and(|n| n.rsplit(':').next() == Some("docRef")))?;
    let id = node.obj("xmlnode-nodevalue").filter(|v| v.ty == "XMLUIDREF").and_then(Obj::content_text);
    Some(id.filter(|id| !id.is_empty() && id.chars().count() <= MAX_LIBRARY_NAME))
}

/// The walk through a variable library: the nodes read, the bytes kept, the bindings, and what was
/// left out.
#[derive(Default)]
struct LibraryWalk {
    nodes: usize,
    bytes: usize,
    graph_nodes: usize,
    graph_bytes: usize,
    bindings: Vec<BindingRef>,
    bindings_skipped: usize,
    skipped: usize,
}

impl LibraryWalk {
    /// The child nodes of the XML node `o`, in order. `None` when they aren't an array, or when the
    /// library has more nodes than [`MAX_LIBRARY_NODES`].
    fn children<'o>(&mut self, o: &'o Obj) -> Option<Vec<&'o Obj>> {
        let list = o.obj("xmlnode-children").filter(|c| c.ty == "Array")?;
        let children: Vec<&Obj> = list.items().collect();
        self.nodes = self.nodes.saturating_add(children.len());
        (self.nodes <= MAX_LIBRARY_NODES).then_some(children)
    }

    /// Whether `len` more bytes of names and values fit in [`MAX_LIBRARY_BYTES`] (they are then counted).
    fn keep(&mut self, len: usize) -> bool {
        let fits = self.bytes.saturating_add(len) <= MAX_LIBRARY_BYTES;
        if fits {
            self.bytes += len;
        }
        fits
    }

    /// Whether a value of `len` bytes would still fit in [`MAX_LIBRARY_BYTES`] (nothing is counted).
    fn room(&self, len: usize) -> bool {
        self.bytes.saturating_add(len) <= MAX_LIBRARY_BYTES
    }

    /// The `variableSet` `set`, into `vars`.
    fn variable_set(&mut self, set: &Obj, vars: &mut Variables) {
        vars.locked = match xml_attribute(set, "locked").as_deref() {
            None | Some("none") => false,
            Some("variableAndTypes") => true,
            Some(_) => {
                self.skipped += 1;
                false
            }
        };
        let Some(children) = self.children(set) else {
            self.skipped += 1;
            return;
        };
        for list in children.iter().filter(|c| is_element(c, "variables")) {
            self.declarations(list, vars);
        }
        for list in children.iter().filter(|c| is_element(c, "sampleDataSets")) {
            self.data_sets(list, vars);
        }
    }

    /// The `variable` elements of the `variables` element `list`, into `vars`, and the objects they
    /// bind. A second declaration of a variable binds one more object to it.
    fn declarations(&mut self, list: &Obj, vars: &mut Variables) {
        let Some(children) = self.children(list) else {
            self.skipped += 1;
            return;
        };
        for v in children.into_iter().filter(|c| !is_node(c, 3.0)) {
            let name = is_element(v, "variable").then(|| library_name(xml_attribute(v, "varName"))).flatten();
            let kind = match xml_attribute(v, "trait").as_deref() {
                Some("textcontent") => VariableKind::Text,
                Some("visibility") => VariableKind::Visibility,
                Some("fileref") => VariableKind::Image,
                Some("graphdata") => VariableKind::Graph,
                _ => VariableKind::Unknown,
            };
            let target = doc_ref(v);
            // A declaration left out, and the object it binds.
            let left_out = |walk: &mut Self| {
                walk.skipped += 1;
                walk.bindings_skipped += usize::from(target.is_some());
            };
            let Some(name) = name else {
                left_out(self);
                continue;
            };
            match vars.variable(&name) {
                // Another object bound to the variable.
                Some(declared) if declared.kind == kind => {}
                // A second variable of that name, of another kind.
                Some(_) => {
                    left_out(self);
                    continue;
                }
                None if vars.variables.len() < MAX_LIBRARY_VARIABLES && self.keep(name.len()) => {
                    vars.variables.push(Variable { name: name.clone(), kind });
                }
                None => {
                    left_out(self);
                    continue;
                }
            }
            if let Some(target) = target {
                // The binding keeps its own copy of the name, and its target.
                let len = name.len().saturating_add(target.as_ref().map_or(0, String::len));
                if self.bindings.len() < MAX_LIBRARY_BINDINGS && self.keep(len) {
                    self.bindings.push(BindingRef { variable: name, target });
                } else {
                    self.bindings_skipped += 1;
                }
            }
        }
    }

    /// The `sampleDataSet` elements of the `sampleDataSets` element `list`, into `vars`, and the
    /// data set it shows.
    fn data_sets(&mut self, list: &Obj, vars: &mut Variables) {
        let Some(children) = self.children(list) else {
            self.skipped += 1;
            return;
        };
        for row in children.into_iter().filter(|c| !is_node(c, 3.0)) {
            let name = is_element(row, "sampleDataSet").then(|| library_name(xml_attribute(row, "dataSetName"))).flatten();
            let Some(name) = name.filter(|n| vars.dataset(n).is_none() && vars.datasets.len() < MAX_LIBRARY_DATASETS && self.keep(n.len())) else {
                self.skipped += 1;
                continue;
            };
            let values = self.values(row, vars);
            vars.datasets.push(DataSet { name, values });
        }
        if let Some(active) = xml_attribute(list, "activeDataSet").and_then(|a| library_name(Some(a))) {
            vars.active_dataset = vars.dataset(&active).map(|_| active);
        }
    }

    /// The values of the `sampleDataSet` element `row`, for the variables of `vars`.
    fn values(&mut self, row: &Obj, vars: &Variables) -> std::collections::BTreeMap<String, DataValue> {
        let mut values = std::collections::BTreeMap::new();
        let Some(children) = self.children(row) else {
            self.skipped += 1;
            return values;
        };
        for el in children.into_iter().filter(|c| !is_node(c, 3.0)) {
            let variable = is_node(el, 1.0).then(|| node_name(el)).flatten().and_then(|n| vars.variable(n.rsplit(':').next().unwrap_or(&n)));
            let Some(variable) = variable.filter(|v| !values.contains_key(&v.name)) else {
                self.skipped += 1;
                continue;
            };
            match self.value(el, variable.kind) {
                Ok(Some(value)) => {
                    values.insert(variable.name.clone(), value);
                }
                Ok(None) => {}
                Err(()) => self.skipped += 1,
            }
        }
        values
    }

    /// The value of a variable of `kind` that the element `el` holds: `Ok(None)` when it holds none,
    /// `Err` when it can't be read.
    fn value(&mut self, el: &Obj, kind: VariableKind) -> Result<Option<DataValue>, ()> {
        let children = self.children(el).ok_or(())?;
        if children.is_empty() {
            return Ok(None);
        }
        let value = match kind {
            VariableKind::Text => {
                let (mut paragraphs, mut total) = (Vec::new(), 0usize);
                // Text between the paragraphs is white space the XML had.
                for p in children.into_iter().filter(|c| !is_node(c, 3.0)) {
                    if !is_element(p, "p") {
                        return Err(());
                    }
                    let mut paragraph = String::new();
                    for t in self.children(p).ok_or(())? {
                        match (is_node(t, 3.0), xml_value(t, "xmlnode-nodevalue")) {
                            (true, Some(XmlValue::Text(text))) if self.room(total.saturating_add(text.len())) => {
                                total += text.len();
                                paragraph.push_str(&text);
                            }
                            _ => return Err(()),
                        }
                    }
                    // The line break that joins it to the next one.
                    total = total.saturating_add(1);
                    paragraphs.push(paragraph);
                }
                if paragraphs.is_empty() {
                    return Ok(None);
                }
                DataValue::Text(paragraphs.join("\n"))
            }
            VariableKind::Visibility => match children.as_slice() {
                [t] if is_node(t, 3.0) => match xml_value(t, "xmlnode-nodevalue") {
                    Some(XmlValue::Bool(show)) => DataValue::Visible(show),
                    _ => return Err(()),
                },
                _ => return Err(()),
            },
            VariableKind::Image => {
                let mut text = String::new();
                for t in children {
                    match (is_node(t, 3.0), xml_value(t, "xmlnode-nodevalue")) {
                        (true, Some(XmlValue::Text(s))) if self.room(text.len().saturating_add(s.len())) => text.push_str(&s),
                        _ => return Err(()),
                    }
                }
                if text.trim_matches([' ', '\t', '\n', '\r']).is_empty() {
                    return Ok(None);
                }
                DataValue::Image(linked_path(&text).ok_or(())?)
            }
            VariableKind::Graph => return self.graph_value(&children),
            VariableKind::Unknown => return Err(()),
        };
        let len = match &value {
            DataValue::Text(s) | DataValue::Image(s) | DataValue::Graph(s) => s.len(),
            DataValue::Visible(_) => 1,
        };
        if self.keep(len) { Ok(Some(value)) } else { Err(()) }
    }

    /// The graph value of an element with the child nodes `children`: the `data` element Save Variable
    /// Library writes, as nodes. Its `propertyRow` holds a corner cell and then the names of the
    /// series, and each `row` of its `values` the row's category in a first `value` whose `key` is
    /// `name`, then its numbers. The graph has categories when a row's name isn't blank or is marked
    /// `type="string"`. Labels are read as they are; a number is read without the white space round
    /// it, and one that is empty, marked `type="string"` or not finite is a blank. Other elements in
    /// them are passed over. The value is the CSV that capturing a graph with that data gives
    /// ([`drop_blank_data`], [`value_csv`]). `Ok(None)` without rows and series, and when `children` are
    /// only white space. `Err` for another element than `data`, for a cell that holds more than text,
    /// for more than a graph value holds, and past the caps on the library's graph values.
    fn graph_value(&mut self, children: &[&Obj]) -> Result<Option<DataValue>, ()> {
        let elements: Vec<&Obj> = children.iter().copied().filter(|c| !is_node(c, 3.0)).collect();
        let data = match elements.as_slice() {
            [data] if is_element(data, "data") => *data,
            [] if children.iter().all(|t| matches!(xml_value(t, "xmlnode-nodevalue"), Some(XmlValue::Text(t)) if t.trim().is_empty())) => {
                return Ok(None);
            }
            _ => return Err(()),
        };
        let mut room = MAX_GRAPH_CSV;
        let mut series: Option<Vec<String>> = None;
        let mut has_categories = false;
        let (mut categories, mut rows) = (vec![], vec![]);
        for part in self.graph_children(data)? {
            if is_element(part, "propertyRow") && series.is_none() {
                let mut names = vec![];
                for cell in self.graph_elements(part, "value", MAX_GRAPH_SERIES + 1)? {
                    names.push(self.graph_cell(cell, &mut room)?);
                }
                // The corner cell.
                names.drain(..names.len().min(1));
                series = Some(names);
                continue;
            }
            if !is_element(part, "values") {
                continue;
            }
            for row in self.graph_elements(part, "row", MAX_GRAPH_CATEGORIES - rows.len())? {
                let mut category = String::new();
                let mut numbers = vec![];
                for (i, cell) in self.graph_elements(row, "value", MAX_GRAPH_SERIES + 1)?.into_iter().enumerate() {
                    let text = self.graph_cell(cell, &mut room)?;
                    let string = xml_attribute(cell, "type").as_deref() == Some("string");
                    if i == 0 && xml_attribute(cell, "key").as_deref() == Some("name") {
                        has_categories |= string || !text.is_empty();
                        category = text;
                    } else {
                        let number = text.trim_matches([' ', '\t', '\n', '\r']).parse::<f64>().ok();
                        numbers.push(number.filter(|n| !string && n.is_finite()));
                    }
                }
                categories.push(category);
                rows.push(numbers);
            }
        }
        let mut series = series.unwrap_or_default();
        if !has_categories {
            categories.clear();
        }
        drop_blank_data(&mut series, &mut categories, &mut rows);
        if rows.is_empty() && series.is_empty() {
            return Ok(None);
        }
        // Every cell takes at least a separator or a line break, each row as long as the longest.
        let cells = rows.len().saturating_mul(rows.iter().map(Vec::len).max().unwrap_or(0));
        if self.graph_bytes.saturating_add(cells) > MAX_LIBRARY_GRAPH_BYTES {
            return Err(());
        }
        let csv = value_csv(series, categories, rows).ok_or(())?;
        let bytes = self.graph_bytes.saturating_add(csv.len());
        if bytes > MAX_LIBRARY_GRAPH_BYTES {
            return Err(());
        }
        self.graph_bytes = bytes;
        Ok(Some(DataValue::Graph(csv)))
    }

    /// The child nodes of the XML node `o` of a graph value, in order. `Err` when they aren't an array,
    /// and when the library's graph values have more nodes than [`MAX_LIBRARY_GRAPH_NODES`] with them.
    fn graph_children<'o>(&mut self, o: &'o Obj) -> Result<Vec<&'o Obj>, ()> {
        let list = o.obj("xmlnode-children").filter(|c| c.ty == "Array").ok_or(())?;
        let nodes = self.graph_nodes.saturating_add(list.items().count());
        if nodes > MAX_LIBRARY_GRAPH_NODES {
            return Err(());
        }
        self.graph_nodes = nodes;
        Ok(list.items().collect())
    }

    /// The child elements `name` of `o`, in order. `Err` for more than `most`.
    fn graph_elements<'o>(&mut self, o: &'o Obj, name: &str, most: usize) -> Result<Vec<&'o Obj>, ()> {
        let mut children = self.graph_children(o)?;
        children.retain(|c| is_element(c, name));
        if children.len() <= most { Ok(children) } else { Err(()) }
    }

    /// The text of `cell`, a `value` element of a graph value, taken off the `room` left for the
    /// value's text. `Err` when it holds anything but text, or has more text than that.
    fn graph_cell(&mut self, cell: &Obj, room: &mut usize) -> Result<String, ()> {
        let mut out = String::new();
        for t in self.graph_children(cell)? {
            match (is_node(t, 3.0), xml_value(t, "xmlnode-nodevalue")) {
                (true, Some(XmlValue::Text(text))) => {
                    *room = room.checked_sub(text.len()).ok_or(())?;
                    out.push_str(&text);
                }
                _ => return Err(()),
            }
        }
        Ok(out)
    }
}

/// Whether an XML node in `o` or the dictionaries it holds has a value or a type
/// (`xmlnode-nodevalue`, `xmlnode-nodetype`). `seen` counts the dictionaries looked at; past
/// [`MAX_LIBRARY_NODES`] of them, or deeper than [`MAX_DEPTH`], the library is taken to hold some.
fn holds_values(o: &Obj, seen: &mut usize, depth: usize) -> bool {
    *seen = seen.saturating_add(1);
    if *seen > MAX_LIBRARY_NODES || depth > MAX_DEPTH {
        return true;
    }
    if o.ty == "XMLNode" && (o.get("xmlnode-nodevalue").is_some() || o.get("xmlnode-nodetype").is_some()) {
        return true;
    }
    o.items().any(|c| holds_values(c, seen, depth + 1))
}

/// The library of the `variableSets` element `sets` (see [`variable_library`]).
fn read_variable_sets(sets: &Obj) -> VariableRead {
    let mut walk = LibraryWalk::default();
    let mut vars = Variables::default();
    match walk.children(sets) {
        Some(children) => {
            let (sets, other): (Vec<&Obj>, Vec<&Obj>) = children.into_iter().filter(|c| !is_node(c, 3.0)).partition(|c| is_element(c, "variableSet"));
            // A node that isn't a variable set, and a second set (VectorCraft keeps one set of
            // variables), are left out.
            walk.skipped += other.len() + sets.len().saturating_sub(1);
            if let Some(first) = sets.first() {
                walk.variable_set(first, &mut vars);
            }
        }
        None => walk.skipped += 1,
    }
    if walk.nodes > MAX_LIBRARY_NODES {
        return VariableRead { variables: Variables::default(), bindings: vec![], bindings_skipped: 0, skipped: 1, present: true };
    }
    if vars == Variables::default() && walk.bindings.is_empty() && !holds_values(sets, &mut 0, 0) {
        // The empty library a file can keep: nodes with names and nothing else (no value, no
        // type). There is nothing in it to list, so nothing was left out.
        walk.skipped = 0;
    }
    VariableRead { variables: vars, bindings: walk.bindings, bindings_skipped: walk.bindings_skipped, skipped: walk.skipped, present: true }
}

#[cfg(test)]
mod tests {
    /// A guide with text wrap options is no wrap object, on its own or as all that a live object holds.
    #[test]
    fn a_guide_is_no_wrap_object() {
        use super::*;

        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        let mut guide = square(1);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let holding = |n: &Node| Node::new(NodeId(9), NodeKind::Intertwine { children: vec![std::sync::Arc::new(n.clone())] });
        let wraps = |mut n: Node| {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            is_wrap_object(&n)
        };
        assert_eq!([wraps(holding(&guide)), wraps(holding(&square(2)))], [false, true]);
        assert_eq!([wraps(guide), wraps(square(2))], [false, true]);
    }

    /// The colors of brush art keep the first use of a name at each tint, as many more than the names as the limit allows,
    /// and one at no tint apart from those.
    #[test]
    fn the_colors_of_brush_art_keep_the_tints_of_a_name_up_to_a_limit() {
        use super::*;

        let uses = [("A", 1.0), ("A", 0.5), ("A", 0.5), ("B", 1.0), ("A", 0.25), ("A", 0.125), ("B", 0.5), ("A", 0.0), ("A", 0.0), ("C", 1.0)];
        let named = |(name, tint): (&str, f32)| super::super::Named {
            name: name.to_string(),
            color: vectorcraft_color::Color::rgb(1.0, 0.0, 0.0),
            rgb: None,
            tint,
            spot: true,
        };
        let mut first = FirstColors::new(2);
        let kept: Vec<_> = uses.into_iter().filter(|n| first.keep(&named(*n))).collect();
        assert_eq!(kept, [("A", 1.0), ("A", 0.5), ("B", 1.0), ("A", 0.25), ("A", 0.0)]);
    }

    #[test]
    fn a_large_linked_gradient_keeps_a_placement_beyond_file_rounding() {
        use super::*;
        use craft_geom::{Vec2, shapes};
        use vectorcraft_color::{Gradient, GradientPaint};

        let bounds = Rect::new(0.0, 0.0, 100_000.0, 100.0);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let style = Appearance::basic(gradient, Paint::None, 0.0);
        let n = Node::path(NodeId(1), shapes::rectangle(bounds), style.clone());
        let placed = |shift| {
            let mut appearance = style.clone();
            appearance.pin_gradients(bounds);
            let Paint::Gradient(g) = appearance.items[0].paint_mut() else { panic!("a gradient fill") };
            let geom = g.geom.as_mut().unwrap();
            geom.start += Vec2::new(shift, 0.0);
            geom.end += Vec2::new(shift, 0.0);
            appearance
        };

        let mut exact = placed(0.0002);
        assert!(fit_style_gradients(&n, &style, &mut exact));
        assert_eq!(exact, style);
        let mut offset = placed(5.0);
        assert!(!fit_style_gradients(&n, &style, &mut offset));
        assert_eq!(offset, placed(5.0));
    }

    use super::*;
    use std::rc::Rc;

    /// An instance in the drawn art of a live envelope and one in the saved look of an object in an opacity
    /// mask stay as large as one on a layer does when the symbols are drawn ten times as large.
    #[test]
    fn instances_in_drawn_envelopes_and_masked_looks_stay_as_large_when_their_symbols_grow() {
        fn placed(n: &Node) -> Vec<Affine> {
            let mut found = vec![];
            n.walk(&mut |n| {
                if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
                    found.push(*xf);
                }
            });
            found
        }
        let at = Affine::translate((30.0, 40.0));
        let dot = |id: u64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: at });
        let mut doc = Document::new(100.0, 100.0);
        let square = Node::path(NodeId(900), craft_geom::shapes::rectangle(Rect::new(-2.0, -2.0, 2.0, 2.0)), Appearance::default());
        doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(square), dynamic: false });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(dot(901)));
        let mut reader = Reader::new(&[]);
        reader.envelopes_drawn.push((NodeId(902), Node::group(NodeId(903), vec![Arc::new(dot(904))])));
        reader.masked_looks.insert(NodeId(905), Node::group(NodeId(906), vec![Arc::new(dot(907))]));
        reader.scale_symbols(&mut doc, 10.0);
        let size = doc.symbols[0].art.geometric_bounds().expect("a box");
        assert!((size.width() - 40.0).abs() < 1e-9, "the symbol is ten times as large: {size:?}");
        let on_layer = placed(&doc.layers[0]);
        let [xf] = on_layer.as_slice() else { panic!("one instance on the layer: {on_layer:?}") };
        assert!((*xf * Point::new(20.0, 20.0) - at * Point::new(2.0, 2.0)).hypot() < 1e-9, "drawn where it was: {xf:?}");
        assert_eq!(placed(&reader.envelopes_drawn[0].1), [*xf]);
        assert_eq!(placed(&reader.masked_looks[&NodeId(905)]), [*xf]);
    }

    /// A visible group holds the wrap objects shown in it, at any depth, as type flows around them there.
    #[test]
    fn a_group_holds_the_wrap_objects_shown_in_it() {
        let group = |n: Node, visible: bool| {
            let mut group = Node::group(NodeId(2), vec![Arc::new(n)]);
            group.visible = visible;
            group
        };
        let outline = kurbo::Shape::to_path(&Rect::new(0.0, 0.0, 10.0, 10.0), 0.1);
        let plain = Node::path(NodeId(1), craft_geom::PathData::from_bezpath(&outline), Default::default());
        let mut wraps = plain.clone();
        wraps.extras_mut().wrap = Some(TextWrap::default());
        assert!(!holds_wrap_object(&group(plain, true)));
        assert!(holds_wrap_object(&wraps) && holds_wrap_object(&group(group(wraps.clone(), true), true)));
        assert!(!holds_wrap_object(&group(group(wraps, false), true)), "the group in it is hidden");
    }

    /// The names in art are those of its objects and of what their paints are linked to: a swatch, a
    /// gradient, the swatches of its stops, and a pattern, in a mask's art and in what a group holds
    /// too.
    #[test]
    fn names_in_art_are_those_of_objects_and_paint_links() {
        use vectorcraft_color::Color;
        use vectorcraft_color::gradient::{Gradient, GradientKind, GradientPaint, GradientStop};
        use vectorcraft_doc::Appearance;
        let red = Color::rgb(1.0, 0.0, 0.0);
        let mut stop = GradientStop::new(0.0, red);
        stop.swatch = Some("Stop".into());
        let sky = GradientPaint { swatch: Some("Sky".into()), ..GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop])) };
        let ink = Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 };
        let filled = |id: u64, paint: Paint| Node::path(NodeId(id), Default::default(), Appearance::basic(paint, Paint::None, 0.0));
        let mut named = filled(1, Paint::Gradient(Box::new(sky)));
        named.name = Some("Cloud".into());
        named.extras_mut().mask = Some(Box::new(OpacityMask::new(filled(2, ink), false)));
        let dots = filled(3, Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
        let group = Node::group(NodeId(4), vec![Arc::new(named), Arc::new(dots)]);
        let (names, mut paints) = art_names([&group]);
        paints.sort_unstable_by_key(|(_, name)| *name);
        assert_eq!(names, ["Cloud"]);
        assert_eq!(paints, [(Some(Global::Pattern), "Dots"), (None, "Ink"), (Some(Global::Gradient), "Sky"), (None, "Stop")]);
    }

    /// Patterns whose names the page's patterns have take free numbers, also where long names that
    /// start alike share them.
    #[test]
    fn patterns_beside_the_pages_take_free_numbers() {
        let long = "x".repeat(1003);
        let pattern = |name: &String| PatternDef::new(name, vec![]);
        for (stem, given) in [(long.as_str(), [4, 5]), ("Dots", [2, 2])] {
            let names = [2, 3].map(|i| format!("{stem} {i}"));
            let patterns: Vec<PatternDef> = names.iter().map(pattern).collect();
            let (defined, renamed) = beside(patterns.clone(), &patterns);
            let base = |name: &str| if stem == long { stem.to_string() } else { name.to_string() };
            let want = [format!("{} {}", base(&names[0]), given[0]), format!("{} {}", base(&names[1]), given[1])];
            assert_eq!(defined.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), want);
            assert_eq!(renamed.into_iter().collect::<Vec<_>>(), names.into_iter().zip(want).collect::<Vec<_>>());
        }
    }

    /// A crop area's numbers may be split across strings anywhere, in a number too. An entry of
    /// another form, without area or with numbers that aren't finite is no artboard, and a pixel
    /// aspect ratio out of range is left at 1.
    #[test]
    fn a_crop_area_is_read_from_its_strings() {
        let entry =
            |parts: &[&str], ty: &str| -> Vec<V> { parts.iter().map(|p| V::Str(p.as_bytes().to_vec())).chain([V::Name(ty.into())]).collect() };
        let board = crop_area(&entry(&["0 1 0 1 0 1.5 -10.25 20", "0.5 90 -40\n"], "String"), 3).unwrap();
        assert_eq!((board.name.as_str(), board.rect, board.par), ("Artboard 4", Rect::new(-10.25, -40.0, 90.0, 200.5), 1.5));
        assert!(board.safe_areas && !board.cross_hairs && board.center_mark);
        assert_eq!(crop_area(&entry(&["0 0 0 0 0 50 0 100 100 0"], "String"), 0).unwrap().par, 1.0);
        for (parts, ty) in [
            ("0 0 0 0 0 1 0 100 100", "String"),
            ("0 0 0 0 0 1 0 100 100 0", "Int"),
            ("0 0 0 0 0 1 0 100 0 0", "String"),
            ("0 0 0 0 0 1 0 inf 100 0", "String"),
            ("0 0 0 0 0 1 0 1e300 100 0", "String"),
            ("0 0 0 0 0 1 0 x 100 0", "String"),
            ("", "String"),
        ] {
            assert!(crop_area(&entry(&[parts], ty), 0).is_none(), "{parts:?} {ty}");
        }
        assert!(crop_area(&[], 0).is_none());
    }

    /// Crop areas are the artboards from version 14 on, not in an earlier version's file or one
    /// whose creator line has no version number.
    #[test]
    fn crop_areas_are_artboards_from_version_14() {
        assert!(!crops_are_artboards(b"Some App 13.0.2"));
        assert!(crops_are_artboards(b"Some App 14.0.2"));
        // Read from the array alone, the creator is found after a long comment too.
        let data = |version: &str, before: &str| {
            format!(
                "%!PS\n%%Title: {}\n%%Creator: Some App {version}\n%%EndComments\n%_/Document :\n%_/Dictionary :\n{before}%_/Array :\n\
                 %_(0 0 0 0 0 1 0 100 100 0) /String ,\n%_; (CropAreaArray) ,\n%_0 /Int (CropAreaActive) ,\n%_; /Recorded ,\n%_;\n",
                "x".repeat(10_000)
            )
        };
        assert_eq!(active_artboard(data("13.0", "").as_bytes()), None);
        assert_eq!(active_artboard(data("without a version", "").as_bytes()), None);
        assert_eq!(active_artboard(data("14.0", "").as_bytes()), Some(0));
        // A header that nothing closes ends before the program: a creator line after it isn't the file's.
        let unclosed = data("14.0", "").replace("%%EndComments\n", "0 g\n%%BeginDocument: a\n%%Creator: Other App 6.0\n%%EndDocument\n");
        assert_eq!(active_artboard(unclosed.as_bytes()), Some(0));
        // Also when art in the document's own data stops the reading before the crop areas.
        for before in ["", "%_/Array :\n%_/Dictionary :\nLB\n"] {
            let boards = |version: &str| artboards(data(version, before).as_bytes(), &mut obj::Names::default());
            assert_eq!(boards("13.0"), (vec![], None), "{before}");
            let one = (vec![("Artboard 1".to_string(), Rect::new(0.0, 0.0, 100.0, 100.0))], Some(0));
            assert_eq!(boards("14.0"), one, "{before}");
            // Of two creator lines, the last one counts.
            assert_eq!(boards("14.0\n%%Creator: Some App 13.0"), (vec![], None), "{before}");
            assert_eq!(boards("13.0\n%%Creator: Some App 14.0"), one, "{before}");
        }
    }

    /// A placed file can have a `/Document` of its own in the data that includes it. Its artboards and its
    /// variables aren't those of this data, also when reading stops before both.
    #[test]
    fn the_document_of_a_placed_file_is_not_the_datas() {
        use vectorcraft_testkit::ai::variable_library;

        // The end of a layer that didn't start stops the reading.
        let data = |documents: &[&str]| format!("%!PS\n%%EndComments\nLB\n{}", documents.concat());
        let placed = |document: &str| format!("%%BeginDocument: a\n{document}%%EndDocument\n");

        let board_at = |x: i32| {
            format!(
                "%_/Document :\n%_/Dictionary :\n%_/Array :\n%_/Dictionary :\n%_{x} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n\
                 %_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n%_; (ArtboardArray) ,\n%_0 /Int (CropAreaActive) ,\n\
                 %_; /NotRecorded ,\n%_;\n",
                x + 100
            )
        };
        let boards = |documents: &[&str]| artboards(data(documents).as_bytes(), &mut obj::Names::default());
        let (own, other) = (board_at(0), placed(&board_at(200)));
        let one = (vec![("Artboard 1".to_string(), Rect::new(0.0, 0.0, 100.0, 100.0))], Some(0));
        assert_eq!(boards(&[&own, &other]), one);
        assert_eq!(boards(&[&other]), (vec![], None));

        let named = |documents: &[&str]| {
            let library = variables(data(documents).as_bytes(), &mut obj::Names::default()).variables;
            library.variables.iter().map(|v| v.name.clone()).collect::<Vec<_>>()
        };
        let (own, other) = (variable_library(&["Own"], &["Set"]), placed(&variable_library(&["Other"], &["Set"])));
        assert_eq!(named(&[&other, &own]), ["Own"]);
        assert!(named(&[&other]).is_empty());
    }

    /// Removes included documents and borrows data without them.
    #[test]
    fn included_documents_are_left_out_of_the_data() {
        let own = |data: &str| String::from_utf8(own_data(data.as_bytes()).into_owned()).unwrap();
        assert_eq!(own("a\n%%BeginDocument: x\nb\n%%EndDocument\nc\n"), "a\nc\n");
        assert_eq!(own("%_a\r%_%%BeginDocument: x\r%_b\r%_%%EndDocument\r%_c\r"), "%_a\r%_c\r");
        let nested = "%%BeginDocument: x\n%%BeginDocument: y\nb\n%%EndDocument\nc\n%%EndDocument\n";
        assert_eq!(own(&format!("{nested}d\n{nested}e")), "d\ne");
        assert_eq!(own("a\n%%BeginDocument: x\nb\n"), "a\n");
        let string = "(a\n%%BeginDocument: in a string\nb) % trailing comment\n\n";
        assert_eq!(own(&format!("{string}{nested}c\n")), format!("{string}c\n"));
        let binary = "%_/Document :\n%_/Binary : /ASCII85Decode ,\n%_(]<[%\n%;;;~>\n%_; (Profile) ,\n%_;\n";
        assert_eq!(own(&format!("{binary}{nested}c\n")), format!("{binary}c\n"));
        for none in ["", "a\nb %%BeginDocument: x\nc\n%%EndDocument\n", string] {
            assert!(matches!(own_data(none.as_bytes()), Cow::Borrowed(data) if data == none.as_bytes()), "{none}");
        }
    }

    /// An XML node holding `child` (when given) and nothing else: no value, no type.
    fn node(child: Option<Obj>) -> Obj {
        let children = Obj { ty: "Array".into(), content: child.map(|c| V::Obj(Rc::new(c))).into_iter().collect(), ..Obj::default() };
        Obj { ty: "XMLNode".into(), entries: vec![(Some("xmlnode-children".into()), vec![V::Obj(Rc::new(children))])], ..Obj::default() }
    }

    /// An empty library is taken to hold values past the caps on what is looked at: nested deeper
    /// than [`MAX_DEPTH`], or once [`MAX_LIBRARY_NODES`] dictionaries have been looked at.
    #[test]
    fn an_empty_library_past_the_caps_is_taken_to_hold_values() {
        let shallow = node(Some(node(None)));
        assert!(!holds_values(&shallow, &mut 0, 0));
        let deep = (0..MAX_DEPTH).fold(node(None), |inner, _| node(Some(inner)));
        assert!(holds_values(&deep, &mut 0, 0));
        let mut seen = MAX_LIBRARY_NODES;
        assert!(holds_values(&shallow, &mut seen, 0));
    }
}
