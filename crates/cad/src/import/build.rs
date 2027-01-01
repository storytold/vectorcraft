//! Drawing items to a document: the scale and position the options ask for, one layer per DXF
//! layer that holds art (or one in all), named blocks as symbols (anonymous ones, such as
//! dimensions, as groups), and colours, lineweights, linetypes and transparency resolved through
//! layers and blocks.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_dxf::model::EntityRecord;
use craft_geom::{Affine, FillRule, PathData, Point, Rect};
use kurbo::{BezPath, PathEl};
use vectorcraft_color::{Color, Gradient, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::links::{PROXY_MIME, hash_bytes, missing_placeholder, relative_stored_path, unread_key};
use vectorcraft_doc::node::SAVE_LIMITS;
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Dash, Document, ImageBlob, ImageObject, LAYER_COLORS, LayerColor, LineCap, LinkInfo, Node, NodeKind,
    Symbol, TextObject, cancel,
};

use super::ImportOptions;
use super::entity::{Alpha, Col, Converter, Geom, ImageItem, InsertItem, Item, Lw, Props, Shade, Span, TextItem};
use super::hatch::{Grad, Second};
use super::parts::{CANCELED, CHUNK_MEMORY, Parts};
use super::reader::{self, Drawing, LayoutDef, block_name};
use super::xref::not_drawn;
use crate::dwg::NO_MEMORY;
use crate::scene::FLATNESS;
use crate::{CAP_HEIGHT, MAX_NEST, cap_height};

/// Points per millimetre.
const PT_PER_MM: f64 = 72.0 / 25.4;
/// The stroke weight of lineweight 0 (CAD apps draw it one device pixel wide), in points.
const THINNEST: f64 = 0.25;
/// The most objects an import makes. This limit and the ones below of what an import makes or looks at
/// hold for one chunk of the drawing ([`Most`]).
const MAX_NODES: usize = if cfg!(test) { 100_000 } else { 2_000_000 };
/// The most block work an import does, whatever it produces: one per insert copy drawn, and one
/// per item of the block looked at for it (art on hidden layers too), and the same for each block
/// whose dashes and widths are checked for a symbol's scale.
const MAX_VISITS: usize = if cfg!(test) { 1_000_000 } else { 20_000_000 };
/// The most scale checks kept for one block at one depth that left out a block inside itself
/// under different ancestors.
const MAX_SCANS_HERE: usize = 16;
/// The most blocks the checks of which blocks a block places look at in one import; past it the
/// checks take the art as different for each placement (a symbol of its own).
const MAX_SHAPE_WORK: usize = if cfg!(test) { 1_000_000 } else { 20_000_000 };
/// The most bytes of block names the shape checks keep in their sets of placed blocks.
const MAX_REACH_KEPT: usize = if cfg!(test) { 1_000_000 } else { 32_000_000 };
/// The most "yes" scale scans kept for one block and what it inherits.
const MAX_SCALED_YES: usize = 4;
/// The most path elements an import makes (blocks drawn as art are copied for every placement).
pub(crate) const MAX_ELEMENTS: usize = if cfg!(test) { 1_000_000 } else { 4_000_000 };
/// The most dash lengths an import keeps (every dashed path holds its own copy of its pattern).
const MAX_DASH_VALUES: usize = if cfg!(test) { 1_000 } else { 4_000_000 };
/// The most bytes of text, font names and symbol names an import copies into objects (a block's
/// text and name are copied for every placement).
const MAX_TEXT_BYTES: usize = if cfg!(test) { 64 << 10 } else { 64 << 20 };
/// The most bytes of multiline text an import measures to tell whether its lines fit their column.
const MAX_COLUMN_BYTES: usize = if cfg!(test) { 4 << 10 } else { 1 << 20 };
/// Past the limits of one chunk, how many times the import checks the free memory while it makes as much
/// again.
const MEMORY_CHECKS: usize = 8;
/// How many times the limits of an import the items of a drawing read in batches may take before they
/// are drawn. It is more than once because an item that draws nothing, such as an image without a file,
/// leaves its share to the ones after it.
const KEPT_ITEMS: usize = 2;
/// How many records are converted between checks for free memory.
pub(super) const HELD_BATCH: usize = 4096;
/// The longest font family a text style may name; a longer one is not a font, and is set in the
/// default.
const MAX_FAMILY_BYTES: usize = 256;
/// How far from the origin art may lie (points): the canvas.
pub(crate) const MAX_EXTENT: f64 = 4.0e6;
/// How far from a symbol's origin its image clip points may lie (points): as far as an insert at
/// the smallest scale it accepts (1e-12) still brings back onto the canvas.
const MAX_SYMBOL_EXTENT: f64 = MAX_EXTENT * 1e12;

const NESTED: &str = "blocks nested more than 8 deep, or inside themselves, are left out";
pub(super) const TOO_MANY: &str = "the drawing has more than 2,000,000 objects for each 64 MB of it: the rest are left out";
const UNGROUPED: &str = "the drawing has 2,000,000 objects for each 64 MB of it: the parts of some leaders and multilines are not grouped";
const TOO_MANY_POINTS: &str = "the drawing has more than 4,000,000 path points for each 64 MB of it: the rest are left out";
const TOO_MUCH_BLOCK_WORK: &str = "the drawing's blocks take too much work to place: the rest are left out";
const TOO_MANY_DASHES: &str = "the drawing has more dashed lines than can be kept: the rest are drawn solid";
const TOO_SMALL: &str = "block copies drawn too small to place are left out";
const TOO_MUCH_TEXT: &str = "the drawing has more than 64 MB of text and block names for each 64 MB of it: the rest are left out";
const TOO_LARGE_TO_SAVE: &str =
    "the drawing has more objects or path points than VectorCraft reads back from its own files: save a copy in another format, or import less of it";
const UNWRAPPED: &str = "some multiline text comes in wider than the width its drawing wraps it to: only its own line breaks are kept";
const UNCHECKED_COLUMNS: &str =
    "some multiline text is not compared with the width its drawing wraps it to: only 1 MB in all for each 64 MB of the drawing is";
const PLOT_LOST: &str = "art on layers that do not print is merged with art on layers that do, and loses that setting";
const NO_IMAGE_FILE: &str = "images that name no image file are left out";
const FAR_CLIPS: &str = "images whose clip boundaries reach out of range are left out";
const IMAGE_SIZE: &str = "images with no size in pixels, or more than 1,048,576 pixels a side, are left out";
/// The most pixels an image may have a side.
const MAX_IMAGE_SIDE: f64 = 1_048_576.0;

/// An object, with the number of the entity it is a part of ([`Item::entity`]). Every object of a
/// drawing goes through a list of these, so they hold it by reference.
type Part = (Option<u32>, Arc<Node>);

/// How a path paints.
#[derive(Clone, Copy)]
enum Look<'g> {
    /// Stroked at its width or lineweight, in its linetype.
    Line,
    /// Filled with its color.
    Fill,
    /// Filled with its color by the non-zero rule.
    Solid,
    /// Filled with a gradient hatch's gradient.
    Gradient(&'g Grad),
    /// Pattern hatch lines: stroked without the linetype; `dots` take round caps.
    Pattern { dots: bool },
}

/// What a block's art takes from the insert that places it: its colour, lineweight, linetype
/// and opacity where the art says "by block", and its layer for art on layer 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Inherit {
    color: Option<[u8; 3]>,
    lineweight: Option<i32>,
    linetype: Option<String>,
    alpha: Option<u8>,
    layer: Option<String>,
}

/// A symbol's block, what it inherits, the scale slot, the depth when the nesting limit may cut
/// off its art, and its ancestors that it places (sorted).
type SymbolKey = (String, Inherit, u64, Option<u32>, Vec<Rc<str>>);

/// A shape check's block, its levels to the nesting limit and the ancestors it holds for.
type ShapeKey = (Rc<str>, u32, Vec<Rc<str>>);

/// The blocks a block places within some levels (`None`: the shape checks' budgets ran out).
type Reach = Option<Rc<HashSet<String>>>;

/// A kept scale scan: the shallowest and deepest depths it holds at, whether the nesting limit
/// cut off art, and the blocks it went into to reach dashes or wide polylines.
type ScaledLook = (u32, u32, bool, Rc<Vec<String>>);

/// A scale scan of a block that left out a block inside itself: its answer, whether the nesting
/// limit cut off art, the blocks it went into and the ones it left out.
#[derive(Debug)]
struct ScanHere {
    scaled: bool,
    cut: bool,
    reached: HashSet<String>,
    left_out: HashSet<String>,
}

/// A step of the scale scan in progress: a block it went into, a block it left out as a block
/// inside itself, or a kept scan it reused.
#[derive(Debug)]
enum Trail {
    Went(String),
    LeftOut(String),
    Reused(Rc<ScanHere>),
}

/// What tells two [`Trail`] steps apart: a block's name, or which kept scan was reused.
#[derive(PartialEq, Eq, Hash)]
enum TrailKey {
    Went(String),
    LeftOut(String),
    Reused(*const ScanHere),
}

/// Objects, path elements, dash lengths and text bytes taken from the import's limits.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cost {
    nodes: usize,
    elements: usize,
    dash_values: usize,
    text_bytes: usize,
}

impl Cost {
    fn minus(self, o: Cost) -> Cost {
        Cost {
            nodes: self.nodes.saturating_sub(o.nodes),
            elements: self.elements.saturating_sub(o.elements),
            dash_values: self.dash_values.saturating_sub(o.dash_values),
            text_bytes: self.text_bytes.saturating_sub(o.text_bytes),
        }
    }

    fn plus(self, o: Cost) -> Cost {
        Cost {
            nodes: self.nodes.saturating_add(o.nodes),
            elements: self.elements.saturating_add(o.elements),
            dash_values: self.dash_values.saturating_add(o.dash_values),
            text_bytes: self.text_bytes.saturating_add(o.text_bytes),
        }
    }
}

/// The least that `it` takes from the limits if it is drawn.
fn item_cost(it: &Item) -> Cost {
    let own = Cost { nodes: 1, ..Cost::default() };
    match &it.geom {
        Geom::Path { bp, .. } | Geom::Shaded { bp, .. } => Cost { elements: bp.elements().len(), ..own },
        Geom::Text(t) => Cost { text_bytes: t.text.len(), ..own },
        Geom::Insert(insert) => insert.attribs.iter().fold(own, |cost, it| cost.plus(item_cost(it))),
        Geom::Image(_) => own,
    }
}

/// The art of a layout in drawing units.
#[derive(Default)]
struct Art {
    items: Vec<Item>,
    /// How many of the items are in `bounds`.
    measured: usize,
    /// The copies of blocks that were left out past the limits and are not in `bounds` yet.
    left_out: Vec<LeftOut>,
    /// Where each block with one linear part is in `left_out`.
    places: HashMap<(String, [u64; 4]), usize>,
    /// Of the items, and of those left out past the limits.
    bounds: Option<Rect>,
    /// The cost of the layout items retained by [`Build::add_art`].
    cost: Cost,
}

/// How many differently turned or scaled copies of blocks that are left out of a drawing read in batches
/// are kept before the art up to them is measured.
const MAX_LEFT_OUT: usize = if cfg!(test) { 100 } else { 100_000 };

/// Copies of one block, turned and scaled alike, that a drawing read in batches has no room for. They
/// still place the drawing.
struct LeftOut {
    /// How many items were kept before the first of them.
    before: usize,
    block: String,
    /// The first four numbers of their transforms.
    linear: [f64; 4],
    /// The box of the points that they are moved to.
    offsets: Rect,
}

impl Art {
    /// Notes where the copies that `insert` makes of its block are, without looking at the block: the
    /// blocks are converted once all the entities are, in the order they are in, as for a drawing in
    /// memory. The limit on the copies of array inserts then leaves out the same ones.
    fn leave_out(&mut self, insert: InsertItem) {
        let InsertItem { block, cells, .. } = insert;
        let parts = |cell: &Affine| {
            let [a, b, c, d, x, y] = cell.as_coeffs();
            ([a, b, c, d], Point::new(x, y))
        };
        for alike in cells.chunk_by(|a, b| parts(a).0 == parts(b).0) {
            let Some(first) = alike.first() else { continue };
            let (linear, at) = parts(first);
            let offsets = alike.iter().fold(Rect::from_points(at, at), |all, cell| all.union_pt(parts(cell).1));
            let next = self.left_out.len();
            let place = *self.places.entry((block.clone(), linear.map(f64::to_bits))).or_insert(next);
            match self.left_out.get_mut(place) {
                Some(kept) => kept.offsets = kept.offsets.union(offsets),
                None => self.left_out.push(LeftOut { before: self.items.len(), block: block.clone(), linear, offsets }),
            }
        }
    }
}

/// A drawing as a document.
pub(super) struct Built {
    pub document: Document,
    /// What was approximated or left out.
    pub warnings: Vec<String>,
    /// Why the drawing was fitted, when it couldn't come in at the scale asked for.
    pub refused: Option<String>,
}

/// The most of each thing that all the chunks of a drawing may make or look at.
struct Most {
    nodes: usize,
    visits: usize,
    shape_work: usize,
    reach_kept: usize,
    elements: usize,
    dash_values: usize,
    text_bytes: usize,
    column_bytes: usize,
}

impl Most {
    fn of(chunks: Chunks) -> Self {
        Self {
            nodes: chunks.count(MAX_NODES),
            visits: chunks.count(MAX_VISITS),
            shape_work: chunks.count(MAX_SHAPE_WORK),
            reach_kept: chunks.count(MAX_REACH_KEPT),
            elements: chunks.count(MAX_ELEMENTS),
            dash_values: chunks.count(MAX_DASH_VALUES),
            text_bytes: chunks.count(MAX_TEXT_BYTES),
            column_bytes: chunks.count(MAX_COLUMN_BYTES),
        }
    }
}

/// The warning about items that take `cost`, when that is more than [`KEPT_ITEMS`] times `most`.
fn past_kept(cost: Cost, most: &Most) -> Option<&'static str> {
    let limits = [
        (cost.nodes > most.nodes.saturating_mul(KEPT_ITEMS), TOO_MANY),
        (cost.elements > most.elements.saturating_mul(KEPT_ITEMS), TOO_MANY_POINTS),
        (cost.text_bytes > most.text_bytes.saturating_mul(KEPT_ITEMS), TOO_MUCH_TEXT),
    ];
    limits.into_iter().find_map(|(past, warning)| past.then_some(warning))
}

pub(crate) struct Build<'d, 'a> {
    d: &'d Drawing<'a>,
    o: &'d ImportOptions,
    most: Most,
    /// How often the free memory was checked ([`Build::keep_within_memory`]).
    memory_checks: usize,
    /// Why the art of a referenced drawing couldn't be read. Nothing more is made then ([`Build::check`]).
    failed: Option<String>,
    conv: Converter,
    doc: Document,
    /// What an image shows until its file is read, with the hash of its bytes.
    placeholder: Option<(Arc<Vec<u8>>, String)>,
    /// A little more than the distance (drawing units) that the DXF export flattens the curves of a
    /// hatch to.
    flatness: f64,
    /// Whether every layer has plain lines ([`Drawing::has_plain_lines`]).
    plain_layers: bool,
    /// Block items by upper-case name.
    blocks: HashMap<String, Rc<Vec<Item>>>,
    /// What the items of the layout and of `blocks` take ([`item_cost`]).
    held_cost: Cost,
    /// What the items of `blocks` kept since memory was short take ([`Build::keeps_batch`]).
    short_cost: Cost,
    bounds: HashMap<String, Option<Rect>>,
    sensitive: HashMap<String, bool>,
    /// Symbol names by block, what it inherits, the scale its art is drawn at (the bits of
    /// [`symbol_scale`]'s answer), the depth when the nesting limit may cut off some of its art
    /// there, and the ancestors it places, which are left out of its art (`None`: the block has
    /// no art).
    symbols: HashMap<SymbolKey, Option<String>>,
    /// The blocks a block places within some levels below itself (see [`Build::reach_within`]).
    reaches: HashMap<ShapeKey, Reach>,
    /// The blocks each block places directly (see [`Build::placed_blocks`]).
    placed: HashMap<String, Rc<Vec<String>>>,
    /// How many levels of blocks a block draws below itself (see [`Build::height_under`]).
    block_height: HashMap<String, u32>,
    /// Whether a block placed with so many levels left before the nesting limit reaches it (see
    /// [`Build::reaches_limit`]).
    limit_reached: HashMap<ShapeKey, bool>,
    /// The ancestors a block places, by block, levels to the nesting limit and ancestors.
    ancestors_placed: HashMap<ShapeKey, Vec<Rc<str>>>,
    /// One shared copy of each ancestor name the keys above hold.
    interned: HashSet<Rc<str>>,
    /// The steps the shape checks have taken (see [`Build::shape_step`]).
    shape_work: usize,
    /// How many bytes of names the kept sets of `reaches` hold.
    reach_kept: usize,
    /// Whether a block placed with what it inherits draws dashes or wide polylines, whose
    /// lengths and widths follow the insert's scale: the depths each answer holds at, whether
    /// the nesting limit cut off art, and for a "yes" the blocks it went into to reach the dashes
    /// or wide polylines (see [`Build::scaled_look`]).
    /// A "yes" keeps up to [`MAX_SCALED_YES`] answers that reached their dashes by different blocks.
    scaled_looks: HashMap<(String, Inherit, bool), Vec<ScaledLook>>,
    /// The same answers for scans that left out a block inside itself, by depth.
    scaled_looks_here: HashMap<(String, Inherit, u32), Vec<Rc<ScanHere>>>,
    /// The steps of the scale scan in progress.
    scan_trail: Vec<Trail>,
    /// Names of the symbols made so far, and the next suffix to try for each label.
    symbol_names: HashSet<String>,
    next_suffix: HashMap<String, usize>,
    /// Blocks being drawn, outermost first.
    stack: Vec<String>,
    /// How many symbols' art is being drawn: above 0, art is in a symbol's own space.
    in_symbol: u32,
    /// The box of the image clip points in the symbol being drawn, in its own space, and of each
    /// symbol made (none: its art has no clips).
    clip_reach: Option<Rect>,
    symbol_reach: HashMap<String, Rect>,
    /// What each symbol's own art took from the limits (not the symbols made while drawing it),
    /// how many instances place each symbol, and what the symbols made inside the one being
    /// drawn took.
    symbol_cost: HashMap<String, Cost>,
    uses: HashMap<String, usize>,
    nested: Cost,
    /// Each symbol's place in the document's symbols, and the symbols whose art was taken out.
    symbol_slot: HashMap<String, usize>,
    empty: HashSet<String>,
    /// Document space per drawing unit, and its symbols' (no translation).
    map: Affine,
    symbol_map: Affine,
    /// Lineweights are multiplied by this.
    lw_scale: f64,
    nodes: usize,
    visits: usize,
    /// Path elements made so far.
    elements: usize,
    /// Dash lengths and text bytes kept so far.
    dash_values: usize,
    text_bytes: usize,
    /// Bytes of text measured so far to compare its lines with their column.
    column_bytes: usize,
    warnings: Vec<String>,
}

/// The unit of `$INSUNITS` code `code` in points (0, unitless: none).
pub(crate) fn insunits_points(code: i64) -> Option<f64> {
    let m = 72.0 / 0.0254;
    // The US survey foot: exactly 1200/3937 m.
    let survey_ft = m * 1200.0 / 3937.0;
    Some(match code {
        1 => 72.0,
        2 => 864.0,
        3 => 72.0 * 63_360.0,
        4 => PT_PER_MM,
        5 => PT_PER_MM * 10.0,
        6 => m,
        7 => m * 1e3,
        8 => 72e-6,
        9 => 72e-3,
        10 => 2592.0,
        11 => m * 1e-10,
        12 => m * 1e-9,
        13 => m * 1e-6,
        14 => m * 0.1,
        15 => m * 10.0,
        16 => m * 100.0,
        17 => m * 1e9,
        18 => m * 1.495_978_707e11,
        19 => m * 9.460_730_472_580_8e15,
        20 => m * 3.085_677_581e16,
        21 => survey_ft,
        22 => survey_ft / 12.0,
        23 => survey_ft * 3.0,
        24 => survey_ft * 5280.0,
        _ => return None,
    })
}

impl<'d, 'a> Build<'d, 'a> {
    pub fn new(d: &'d Drawing<'a>, o: &'d ImportOptions) -> Self {
        Self {
            d,
            o,
            most: Most::of(Chunks::default()),
            memory_checks: 0,
            failed: None,
            conv: Converter::new(d.refs.clone(), d.hidden_layers(), d.referenced_blocks()),
            doc: Document::new(1.0, 1.0),
            placeholder: None,
            blocks: HashMap::new(),
            held_cost: Cost::default(),
            short_cost: Cost::default(),
            bounds: HashMap::new(),
            sensitive: HashMap::new(),
            symbols: HashMap::new(),
            reaches: HashMap::new(),
            placed: HashMap::new(),
            shape_work: 0,
            reach_kept: 0,
            limit_reached: HashMap::new(),
            ancestors_placed: HashMap::new(),
            interned: HashSet::new(),
            block_height: HashMap::new(),
            scaled_looks: HashMap::new(),
            scaled_looks_here: HashMap::new(),
            scan_trail: Vec::new(),
            symbol_names: HashSet::new(),
            next_suffix: HashMap::new(),
            stack: vec![],
            in_symbol: 0,
            clip_reach: None,
            flatness: 0.0,
            plain_layers: d.layers.iter().all(|l| d.has_plain_lines(&l.name)),
            symbol_reach: HashMap::new(),
            symbol_cost: HashMap::new(),
            uses: HashMap::new(),
            symbol_slot: HashMap::new(),
            empty: HashSet::new(),
            nested: Cost::default(),
            map: Affine::IDENTITY,
            symbol_map: Affine::IDENTITY,
            lw_scale: 1.0,
            nodes: 0,
            visits: 0,
            elements: 0,
            dash_values: 0,
            text_bytes: 0,
            column_bytes: 0,
            warnings: vec![],
        }
    }

    /// Allows the drawing the limits of one chunk for each of its `chunks`.
    pub fn in_chunks(mut self, chunks: Chunks) -> Self {
        self.most = Most::of(chunks);
        self.conv.set_chunks(chunks);
        self
    }

    fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    /// Keeps to the limits of one chunk from here on when more was made and the memory runs out: what is
    /// past them is left out with a warning, as in a drawing of one chunk. `more` objects are about to be made.
    /// The memory is checked past those limits only ([`MEMORY_CHECKS`]).
    fn keep_within_memory(&mut self, more: usize) {
        let nodes = self.nodes.saturating_add(more);
        let past = nodes > MAX_NODES || self.elements > MAX_ELEMENTS || self.text_bytes > MAX_TEXT_BYTES || self.dash_values > MAX_DASH_VALUES;
        if !past || self.conv.chunks == Chunks::default() {
            return;
        }
        let made = (nodes / (MAX_NODES / MEMORY_CHECKS))
            .saturating_add(self.elements / (MAX_ELEMENTS / MEMORY_CHECKS))
            .saturating_add(self.text_bytes / (MAX_TEXT_BYTES / MEMORY_CHECKS))
            .saturating_add(self.dash_values / (MAX_DASH_VALUES / MEMORY_CHECKS));
        if made > self.memory_checks {
            self.memory_checks = made;
            if need_memory(0).is_err() {
                self.conv.keep_to_one_chunk();
                self.follow_chunks();
            }
        }
    }

    /// Takes over the limits of one chunk once the converter keeps to it.
    fn follow_chunks(&mut self) {
        if self.conv.chunks == Chunks::default() {
            self.most = Most::of(self.conv.chunks);
        }
    }

    /// Fails once a referenced drawing couldn't be read.
    fn check(&self) -> Result<(), String> {
        self.failed.clone().map_or(Ok(()), Err)
    }

    /// Charge `bytes` against the text budget; false (with a warning) when they don't fit.
    fn charge_text(&mut self, bytes: usize) -> bool {
        let before = self.text_bytes;
        if let Some(t) = before.checked_add(bytes).filter(|t| *t <= self.most.text_bytes) {
            self.text_bytes = t;
            self.keep_within_memory(0);
            if t <= self.most.text_bytes {
                return true;
            }
            self.text_bytes = before;
        }
        self.warn(TOO_MUCH_TEXT);
        false
    }

    /// Whether an object made of `nodes` others and `elements` path elements fits; false (with a warning) when
    /// it doesn't. Nothing is charged.
    fn has_room(&mut self, nodes: usize, elements: usize) -> bool {
        if self.nodes.saturating_add(nodes) >= self.most.nodes {
            self.warn(TOO_MANY);
            return false;
        }
        if self.elements.saturating_add(elements) > self.most.elements {
            self.warn(TOO_MANY_POINTS);
            return false;
        }
        true
    }

    /// Charge an instance of the symbol `name` and its copy of the name; false (with a warning) when they
    /// don't fit.
    fn charge_instance(&mut self, name: &str) -> bool {
        let before = self.text_bytes;
        // The name can find the memory short, which leaves the limits of one chunk.
        let named = self.nodes < self.most.nodes && self.charge_text(name.len());
        if self.nodes < self.most.nodes {
            self.nodes += usize::from(named);
            return named;
        }
        self.text_bytes = before;
        self.warn(TOO_MANY);
        false
    }

    /// Charge `elements` against the path point budget; false (with a warning) when they don't fit.
    fn charge_elements(&mut self, elements: usize) -> bool {
        let before = self.elements;
        if let Some(n) = before.checked_add(elements).filter(|n| *n <= self.most.elements) {
            self.elements = n;
            self.keep_within_memory(0);
            if n <= self.most.elements {
                return true;
            }
            self.elements = before;
        }
        self.warn(TOO_MANY_POINTS);
        false
    }

    /// Charge `copies` of a dash pattern of `values` against the dash budget; false (with a warning) when
    /// they don't fit.
    fn charge_dashes(&mut self, values: usize, copies: usize) -> bool {
        let before = self.dash_values;
        if let Some(n) = values.checked_mul(copies).and_then(|v| before.checked_add(v)).filter(|n| *n <= self.most.dash_values) {
            self.dash_values = n;
            self.keep_within_memory(0);
            if n <= self.most.dash_values {
                return true;
            }
            self.dash_values = before;
        }
        self.warn(TOO_MANY_DASHES);
        false
    }

    /// What the import has taken from its limits so far.
    fn cost(&self) -> Cost {
        Cost { nodes: self.nodes, elements: self.elements, dash_values: self.dash_values, text_bytes: self.text_bytes }
    }

    fn set_cost(&mut self, c: Cost) {
        self.nodes = c.nodes;
        self.elements = c.elements;
        self.dash_values = c.dash_values;
        self.text_bytes = c.text_bytes;
    }

    /// Take symbol `name`'s art out when no instance places it, giving back its share of the limits
    /// and its art's instances of other symbols (and in turn those that no instance places any
    /// more); the art, when it was taken. The symbol stays empty until [`Self::restore`] puts the
    /// art back or [`Self::symbol`] draws it again, and is dropped at the end if still empty.
    fn take_unused(&mut self, name: &str) -> Option<Arc<Node>> {
        let first = self.take_art(name)?;
        // A worklist, not recursion: chains of symbols can be long.
        let mut todo = placed_symbols(&first);
        while let Some(s) = todo.pop() {
            if let Some(n) = self.uses.get_mut(&s) {
                *n = n.saturating_sub(1);
            }
            if let Some(art) = self.take_art(&s) {
                todo.extend(placed_symbols(&art));
            }
        }
        Some(first)
    }

    /// Symbol `name`'s art, taken out with its share of the limits when no instance places it.
    fn take_art(&mut self, name: &str) -> Option<Arc<Node>> {
        if self.uses.get(name).is_some_and(|n| *n > 0) || self.empty.contains(name) {
            return None;
        }
        let i = *self.symbol_slot.get(name)?;
        let id = self.doc.alloc_id();
        let art = std::mem::replace(&mut self.doc.symbols.get_mut(i)?.art, Arc::new(Node::group(id, vec![])));
        self.set_cost(self.cost().minus(self.symbol_cost.get(name).copied().unwrap_or_default()));
        self.empty.insert(name.to_string());
        Some(art)
    }

    /// Put `art`, taken from symbol `name` by [`Self::take_unused`], back, charging its share of
    /// the limits again; false (nothing changed) when that share no longer fits.
    fn restore(&mut self, name: &str, art: Arc<Node>) -> bool {
        let t = self.cost().plus(self.symbol_cost.get(name).copied().unwrap_or_default());
        let inner = placed_symbols(&art);
        // Its instances of symbols that are empty now need those drawn again.
        let most = &self.most;
        let fits = t.nodes < most.nodes && t.elements <= most.elements && t.dash_values <= most.dash_values && t.text_bytes <= most.text_bytes;
        if !fits || inner.iter().any(|s| self.empty.contains(s)) {
            return false;
        }
        let Some(slot) = self.symbol_slot.get(name).and_then(|i| self.doc.symbols.get_mut(*i)) else {
            return false;
        };
        slot.art = art;
        self.set_cost(t);
        self.empty.remove(name);
        for s in inner {
            *self.uses.entry(s).or_default() += 1;
        }
        true
    }

    /// The art of `layout` and its bounds. The entities of a drawing that `parts` does not hold in memory
    /// are converted a batch at a time.
    fn layout_art(&mut self, layout: &LayoutDef, parts: &Parts<'_>) -> Result<Art, String> {
        let mut art = Art::default();
        let several_chunks = self.conv.chunks != Chunks::default();
        match parts.not_held() {
            // The items of a drawing of several chunks have a limit, which is that of one once memory is short.
            None if several_chunks => {
                for records in self.d.layout_records(layout).chunks(HELD_BATCH) {
                    self.add_art(&mut art, records)?;
                    self.keep_items_within_memory();
                }
            }
            None => {
                for records in self.d.layout_records(layout).chunks(HELD_BATCH) {
                    let items = self.conv.items(records);
                    self.held_cost = items.iter().fold(self.held_cost, |cost, it| cost.plus(item_cost(it)));
                    art.items.extend(items);
                }
            }
            Some(parts) => {
                let (paper, block) = self.d.layout_art(layout);
                if let Some(paper) = paper {
                    parts.each_batch(|entities| {
                        self.add_art(&mut art, &reader::records_in(entities, paper))?;
                        self.keep_items_within_memory();
                        Ok(())
                    })?;
                }
                for records in block.chunks(HELD_BATCH) {
                    self.add_art(&mut art, records)?;
                    self.keep_items_within_memory();
                }
            }
        }
        self.measure(&mut art);
        self.join_fills(&mut art.items, false);
        Ok(art)
    }

    /// Joins the fills of `items` that are written as outlines and a hatch. In a block, art on layer 0
    /// takes the looks of the layer each insert is on, which can be any.
    fn join_fills(&self, items: &mut Vec<Item>, in_block: bool) {
        let plain = |layer: &str| if in_block && layer == "0" { self.plain_layers } else { self.d.has_plain_lines(layer) };
        super::outline::join_fills(items, plain, self.flatness, self.d.header.insunits == 0);
    }

    /// Keeps to the limits of one chunk from here on when the items held are past them and there isn't the
    /// memory for another batch.
    fn keep_items_within_memory(&mut self) {
        Self::check_items(&mut self.conv, self.held_cost);
        self.follow_chunks();
    }

    /// Has `conv` keep to one chunk when its items, which take `cost`, are past the limits of one and there
    /// isn't the memory for another batch. The memory is asked for again once the items take as much more as
    /// a batch can, not for each of many small blocks.
    fn check_items(conv: &mut Converter, cost: Cost) {
        let past = cost.nodes > MAX_NODES || cost.elements > MAX_ELEMENTS || cost.text_bytes > MAX_TEXT_BYTES || conv.past_one_chunk();
        if !past || conv.chunks == Chunks::default() {
            return;
        }
        let has_room = conv.checked_at.is_some_and(|at| {
            let more = cost.minus(at);
            more.nodes < HELD_BATCH && more.elements < MAX_ELEMENTS / MEMORY_CHECKS && more.text_bytes < MAX_TEXT_BYTES / MEMORY_CHECKS
        });
        if has_room {
            return;
        }
        if need_memory(CHUNK_MEMORY).is_err() {
            conv.keep_to_one_chunk();
        } else {
            conv.checked_at = Some(cost);
        }
    }

    /// Whether a block may keep a batch that takes `cost`. Once memory was short, the blocks together keep
    /// batches until those take more than a layout of one chunk keeps ([`KEPT_ITEMS`]), counted in `short`,
    /// and `conv` warns that the rest is left out.
    fn keeps_batch(conv: &mut Converter, cost: Cost, short: &mut Cost) -> bool {
        if !conv.is_short {
            return true;
        }
        if let Some(warning) = past_kept(*short, &Most::of(Chunks::default())) {
            conv.warn(warning);
            return false;
        }
        *short = short.plus(cost);
        true
    }

    /// Converts `records` and adds them to the items of `art`. Past [`KEPT_ITEMS`] times the limits of an
    /// import they only add to its bounds, which place the drawing. Fails when a referenced drawing that
    /// those bounds need can't be read.
    fn add_art(&mut self, art: &mut Art, records: &[EntityRecord<'_>]) -> Result<(), String> {
        for it in self.conv.items(records) {
            let own = item_cost(&it);
            let cost = art.cost.plus(own);
            if let Some(warning) = past_kept(cost, &self.most) {
                // The attributes alone may have too much text.
                if matches!(it.geom, Geom::Insert(_)) {
                    self.warn(warning);
                    self.add_bare_insert(art, it, warning == TOO_MUCH_TEXT);
                    continue;
                }
                self.warn(warning);
                art.bounds = craft_geom::union_opt(art.bounds, self.item_bounds(&it, 0));
                continue;
            }
            art.cost = cost;
            self.held_cost = self.held_cost.plus(own);
            art.items.push(it);
        }
        self.check()
    }

    /// Import `layout`, whose entities `parts` gives; `natural` and `ratio` are points per drawing unit in
    /// the drawing's own unit and at the scale asked for (fitting computes its own). With
    /// `fit_on_refusal`, a drawing that can't come in at that scale is fitted instead, and the reason
    /// is returned with it.
    pub fn run(self, layout: &LayoutDef, parts: &Parts<'_>, scale: (f64, f64), fit_on_refusal: bool) -> Result<Built, String> {
        self.run_with_save_budget(layout, parts, scale, fit_on_refusal, SAVE_LIMITS)
    }

    /// Builds the layout and warns when the finished document has more objects or anchors than
    /// `save_budget`.
    fn run_with_save_budget(
        mut self,
        layout: &LayoutDef,
        parts: &Parts<'_>,
        (natural, ratio): (f64, f64),
        fit_on_refusal: bool,
        save_budget: Option<(usize, usize)>,
    ) -> Result<Built, String> {
        if layout.block.is_some() {
            self.conv.points.leave_model_view();
        }
        // The export writes a unit code only at 1:1. For a unitless drawing, also allow for
        // export in points or at the requested import scale.
        self.flatness = if self.d.header.insunits == 0 { 1.5 * FLATNESS / natural.min(1.0).min(ratio) } else { 1.5 * FLATNESS / natural };
        let several_chunks = self.conv.chunks != Chunks::default();
        let Art { items, bounds, .. } = self.layout_art(layout, parts)?;
        self.check()?;
        let mut refused = None;
        let (k, size, offset) = match self.placement(bounds, natural, ratio, self.o.fit) {
            Err(why) if fit_on_refusal && !self.o.fit => {
                refused = Some(why);
                self.placement(bounds, natural, ratio, true)?
            }
            placed => placed?,
        };
        self.map = Affine::new([k, 0.0, 0.0, -k, offset.x, offset.y]);
        self.symbol_map = Affine::new([k, 0.0, 0.0, -k, 0.0, 0.0]);
        self.lw_scale = if self.o.scale_lineweights { k / natural } else { 1.0 };
        let layers = self.layers(&items);
        if cancel::is_cancelled() {
            return Err(CANCELED.into());
        }
        self.check()?;
        let save_budget =
            save_budget.filter(|(max_nodes, max_anchors)| several_chunks || self.nodes >= max_nodes / 2 || self.elements >= max_anchors / 2);
        let Self { mut doc, conv, warnings: notes, .. } = self;
        if !layers.is_empty() {
            doc.layers = layers;
        }
        drop_unplaced_symbols(&mut doc);
        if let Some(a) = doc.artboards.first_mut() {
            a.rect = Rect::from_origin_size(Point::ZERO, size);
        }
        doc.recenter_canvas();
        doc.fix_next_id();
        let mut warnings = conv.warnings;
        warnings.extend(notes);
        if let Some((max_nodes, max_anchors)) = save_budget {
            let (nodes, anchors) = doc.native_read_size();
            if nodes > max_nodes || anchors > max_anchors {
                warnings.push(TOO_LARGE_TO_SAVE.into());
            }
        }
        if !conv.skipped.is_empty() {
            let list: Vec<String> = conv.skipped.iter().map(|(k, n)| format!("{n} {k}")).collect();
            warnings.push(format!("entities of these types are left out: {}", list.join(", ")));
        }
        if bounds.is_none() {
            warnings.push(format!("the {}{}", layout.name, crate::note_kind::NO_ART));
        }
        Ok(Built { document: doc, warnings, refused })
    }

    /// Points per drawing unit, the artboard's size, and where the drawing's origin goes; `fit`: scaled
    /// to the artboard instead of by `ratio`.
    fn placement(&self, bounds: Option<Rect>, natural: f64, ratio: f64, fit: bool) -> Result<(f64, craft_geom::Size, Point), String> {
        let b = bounds.unwrap_or(Rect::ZERO);
        let k = if fit {
            let (w, h) = self.fit_box(b);
            let ratio = |a: f64, b: f64| (b > 1e-12).then_some(a / b);
            [ratio(w, b.width()), ratio(h, b.height())].into_iter().flatten().reduce(f64::min).unwrap_or(natural)
        } else {
            ratio
        };
        if !(k.is_finite() && k > 0.0) {
            return Err("the scale is not a usable number".into());
        }
        let size = if fit {
            let (w, h) = self.fit_box(b);
            craft_geom::Size::new(w, h)
        } else {
            craft_geom::Size::new((b.width() * k).max(1.0), (b.height() * k).max(1.0))
        };
        // Centred: the art's centre on the artboard's; else the drawing's origin (fitted art: its
        // bottom-left corner) on the artboard's bottom-left corner.
        let offset = if self.o.center {
            Point::new(size.width / 2.0 - b.center().x * k, size.height / 2.0 + b.center().y * k)
        } else if fit {
            Point::new(-b.x0 * k, size.height + b.y0 * k)
        } else {
            Point::new(0.0, size.height)
        };
        let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)].map(|p| Point::new(p.x * k + offset.x, -p.y * k + offset.y));
        let fits = corners.iter().all(|p| p.x.abs() <= MAX_EXTENT && p.y.abs() <= MAX_EXTENT) && size.width.max(size.height) <= MAX_EXTENT;
        if !fits {
            let (w, h) = (b.width() * k, b.height() * k);
            return Err(format!(
                "at this scale the drawing is {w:.0} × {h:.0} pt, more than the canvas holds: choose a smaller scale or fit it to the artboard"
            ));
        }
        Ok((k, size, offset))
    }

    /// The box Fit to Artboard fills, turned to the art's orientation.
    fn fit_box(&self, b: Rect) -> (f64, f64) {
        let (w, h) = self.o.fit_to;
        if (b.width() > b.height()) == (w > h) { (w, h) } else { (h, w) }
    }

    // ---------- blocks ----------

    /// A block's items (read once).
    fn block(&mut self, name: &str) -> Option<Rc<Vec<Item>>> {
        if self.failed.is_some() {
            return None;
        }
        if let Some(b) = self.blocks.get(name) {
            return Some(b.clone());
        }
        let def = self.d.blocks.get(name)?;
        // An external reference that wasn't read (the import says why) has no art here.
        if def.xref {
            return None;
        }
        let (mut cost, mut short) = (self.held_cost, self.short_cost);
        let items = self.conv.block_items(name, def, |conv, batch| {
            let own = batch.iter().fold(Cost::default(), |cost, it| cost.plus(item_cost(it)));
            cost = cost.plus(own);
            Self::check_items(conv, cost);
            Self::keeps_batch(conv, own, &mut short)
        });
        self.short_cost = short;
        let mut items = match items {
            Ok(items) => items,
            Err(why) => {
                self.failed = Some(if why == NO_MEMORY { why } else { not_drawn(&def.name, &why) });
                return None;
            }
        };
        self.held_cost = cost;
        self.follow_chunks();
        if let Some(prefix) = &def.prefix {
            rename(&mut items, prefix);
        }
        if let Some(lw) = def.lwdefault {
            resolve_default_lineweight(&mut items, lw);
        }
        if let Some(images) = &def.images {
            resolve_images(&mut items, images);
        }
        self.join_fills(&mut items, true);
        let items = Rc::new(items);
        self.blocks.insert(name.to_string(), items.clone());
        Some(items)
    }

    /// From block `name`'s coordinates to its insert's, less its base point.
    fn frame(&self, name: &str) -> Affine {
        self.d.blocks.get(name).map_or(Affine::IDENTITY, |b| b.frame())
    }

    /// Enter block `name` `depth` deep; false (with a warning) when too deep or inside itself. An
    /// external reference read in isn't counted: it holds another drawing, whose blocks nest from 0
    /// again ([`Self::inner`]), and the import reads references at most [`MAX_NEST`] deep.
    fn enter(&mut self, name: &str, depth: u32) -> bool {
        if (depth >= MAX_NEST && !self.is_attached(name)) || self.stack.iter().any(|s| s == name) {
            self.warn(NESTED);
            return false;
        }
        self.stack.push(name.to_string());
        true
    }

    /// Whether block `name` is an external reference whose drawing was read in.
    fn is_attached(&self, name: &str) -> bool {
        self.d.blocks.get(name).is_some_and(|b| b.attached)
    }

    /// How deep the items of block `name`, entered `depth` deep, are: those of an external
    /// reference read in start from 0, as its drawing's own model space does.
    fn inner(&self, name: &str, depth: u32) -> u32 {
        if self.is_attached(name) { 0 } else { depth + 1 }
    }

    /// The blocks block `name` places directly, once each (inserts on a hidden layer other than
    /// layer 0 are left out, as `art` leaves them out), or `None` when it is missing or an
    /// external reference. Read once per block.
    fn placed_blocks(&mut self, name: &str) -> Option<Rc<Vec<String>>> {
        if let Some(p) = self.placed.get(name) {
            return Some(p.clone());
        }
        if !self.blocks.contains_key(name) && self.d.blocks.get(name).is_none_or(|b| b.xref) {
            return None;
        }
        let items = self.block(name)?;
        let mut seen = HashSet::new();
        let mut placed = vec![];
        for it in items.iter() {
            if let Geom::Insert(ins) = &it.geom
                && !(it.props.layer != "0" && self.d.layer(&it.props.layer).is_some_and(|l| l.hidden))
                && seen.insert(ins.block.as_str())
            {
                placed.push(ins.block.clone());
            }
        }
        let placed = Rc::new(placed);
        self.placed.insert(name.to_string(), placed.clone());
        Some(placed)
    }

    /// The shared copy of block name `name`.
    fn intern(&mut self, name: &str) -> Rc<str> {
        if let Some(n) = self.interned.get(name) {
            return n.clone();
        }
        let n: Rc<str> = Rc::from(name);
        self.interned.insert(n.clone());
        n
    }

    /// Counts one step of the shape checks against their import-wide budget; false once it is
    /// spent, when the checks give their cautious answers.
    fn shape_step(&mut self) -> bool {
        self.shape_work = self.shape_work.saturating_add(1);
        self.shape_work <= self.most.shape_work
    }

    /// The blocks block `name` places within `levels` levels below itself, not looking below an
    /// ancestor (only blocks drawn above the nesting limit are read), or `None` when the shape
    /// checks' budgets ran out.
    fn reach_within(&mut self, name: &str, levels: u32) -> Option<Rc<HashSet<String>>> {
        // A set that met no ancestor is kept for any ancestors that it does not hold, where it
        // meets none either; one cut short at an ancestor is kept for these ancestors alone.
        let open = (self.intern(name), levels, vec![]);
        if let Some(r) = self.reaches.get(&open)
            && r.as_ref().is_none_or(|r| !self.stack.iter().any(|s| r.contains(s)))
        {
            return r.clone();
        }
        let stack: Vec<Rc<str>> = self.stack.clone().iter().map(|s| self.intern(s)).collect();
        let key = (open.0.clone(), levels, stack);
        if let Some(r) = self.reaches.get(&key) {
            return r.clone();
        }
        // Past the shape checks' budget the block is taken to place every ancestor. The kept
        // entries hold at most [`Most::reach_kept`] bytes in all (names, with a word or so of overhead
        // each, and each key's ancestors); past it a result is used without being kept.
        let mut seen = HashSet::new();
        let mut size = 64usize.saturating_add(key.2.len().saturating_mul(16));
        // An ancestor is left out where it is placed, so nothing is looked at below it.
        let stack = self.stack.clone();
        let mut stopped_at_ancestor = false;
        let mut layer = vec![name.to_string()];
        let mut complete = true;
        'levels: for _ in 0..levels {
            let mut next = vec![];
            for n in &layer {
                for child in self.placed_blocks(n).unwrap_or_default().iter() {
                    if !self.shape_step() {
                        complete = false;
                        break 'levels;
                    }
                    if seen.contains(child) {
                        continue;
                    }
                    size = size.saturating_add(child.len().saturating_add(32));
                    seen.insert(child.clone());
                    if stack.contains(child) {
                        stopped_at_ancestor = true;
                    } else {
                        next.push(child.clone());
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            layer = next;
        }
        let r = complete.then(|| Rc::new(seen));
        if !complete {
            size = 64usize.saturating_add(key.2.len().saturating_mul(16));
        }
        if self.reach_kept.saturating_add(size) <= self.most.reach_kept {
            self.reach_kept += size;
            self.reaches.insert(if stopped_at_ancestor || !complete { key } else { open }, r.clone());
        }
        r
    }

    /// Does block `name` placed `depth` deep draw blocks down to the nesting limit, which then
    /// cuts off art? Counted under `ancestors`, the ancestors it places, which are left out, as is
    /// a block inside itself. Yes when the shape checks' budget ran out.
    fn reaches_limit(&mut self, name: &str, depth: u32, ancestors: &[Rc<str>]) -> bool {
        let limit = match MAX_NEST.checked_sub(depth) {
            Some(limit) if limit > 0 => limit,
            _ => return true,
        };
        let key = (self.intern(name), limit, ancestors.to_vec());
        if let Some(r) = self.limit_reached.get(&key) {
            return *r;
        }
        let r = self.height_under(name, limit, &mut ancestors.iter().map(|a| a.to_string()).collect()).0.is_none();
        if self.shape_work <= self.most.shape_work {
            self.limit_reached.insert(key, r);
        }
        r
    }

    /// How many levels of blocks block `name` draws below itself under the blocks in `path`, or
    /// `None` for `limit` levels or more (`limit` is at least 1); with the shallowest index in
    /// `path` of a block it left out as a block inside itself (`usize::MAX`: none). Each child
    /// looked at counts against the shape checks' budget. Only blocks drawn above the limit are
    /// read.
    fn height_under(&mut self, name: &str, limit: u32, path: &mut Vec<String>) -> (Option<u32>, usize) {
        if let Some(&h) = self.block_height.get(name) {
            return ((h < limit).then_some(h), usize::MAX);
        }
        if !self.shape_step() {
            return (None, 0);
        }
        path.push(name.to_string());
        let mut h = Some(0);
        let mut hit = usize::MAX;
        for child in self.placed_blocks(name).unwrap_or_default().iter() {
            if !self.shape_step() {
                (h, hit) = (None, 0);
                break;
            }
            // A missing block draws nothing at any depth.
            if !self.blocks.contains_key(child) && self.d.blocks.get(child).is_none_or(|b| b.xref) {
                continue;
            }
            // A block inside itself is left out.
            if let Some(i) = path.iter().position(|p| p == child) {
                hit = hit.min(i);
                continue;
            }
            // A child at the limit is not drawn, and is not read.
            if limit == 1 {
                h = None;
                break;
            }
            let (child_h, child_hit) = self.height_under(child, limit - 1, path);
            hit = hit.min(child_hit);
            h = h.zip(child_h).map(|(a, b)| a.max(b.saturating_add(1)));
            if h.is_none() {
                break;
            }
        }
        path.pop();
        // A count that left out a block inside itself anywhere below may count a path that is a
        // loop under other ancestors, and one stopped at the limit may not have looked at every
        // child, so only a complete count with neither is kept.
        if let Some(h) = h
            && hit == usize::MAX
            && self.shape_work <= self.most.shape_work
        {
            self.block_height.insert(name.to_string(), h);
        }
        (h, hit)
    }

    /// Adds the items of `art` and the copies of blocks left out of it that are not measured yet to its
    /// bounds, in the order they are in the drawing.
    fn measure(&mut self, art: &mut Art) {
        art.places.clear();
        let mut left_out = std::mem::take(&mut art.left_out).into_iter().peekable();
        let measured = std::mem::replace(&mut art.measured, art.items.len());
        for (i, it) in art.items.iter().enumerate().skip(measured) {
            while let Some(left) = left_out.next_if(|left| left.before <= i) {
                art.bounds = craft_geom::union_opt(art.bounds, self.left_out_bounds(&left));
            }
            art.bounds = craft_geom::union_opt(art.bounds, self.item_bounds(it, 0));
        }
        for left in left_out {
            art.bounds = craft_geom::union_opt(art.bounds, self.left_out_bounds(&left));
        }
    }

    /// The bounds of the copies `left`, in world coordinates.
    fn left_out_bounds(&mut self, left: &LeftOut) -> Option<Rect> {
        let block = self.block_bounds(&left.block, 0)?;
        let [a, b, c, d] = left.linear;
        let at = |x, y| Affine::new([a, b, c, d, x, y]).transform_rect_bbox(block);
        let all = at(left.offsets.x0, left.offsets.y0).union(at(left.offsets.x1, left.offsets.y1));
        [all.x0, all.y0, all.x1, all.y1].iter().all(|v| v.is_finite()).then_some(all)
    }

    /// Adds `it`, an insert that is past the limits of a drawing read in batches with the text of its
    /// attributes, to `art` without them, as an insert is drawn whose attributes there is no room for.
    /// Without `room` for the insert itself, only its copies' places are kept. At [`MAX_LEFT_OUT`] of
    /// those, the art so far is measured to make room for more.
    fn add_bare_insert(&mut self, art: &mut Art, mut it: Item, room: bool) {
        let Geom::Insert(insert) = &mut it.geom else { return };
        for attrib in std::mem::take(&mut insert.attribs) {
            art.bounds = craft_geom::union_opt(art.bounds, self.item_bounds(&attrib, 0));
        }
        if room {
            let own = item_cost(&it);
            art.cost = art.cost.plus(own);
            self.held_cost = self.held_cost.plus(own);
            art.items.push(it);
        } else if let Geom::Insert(insert) = it.geom {
            if art.left_out.len() >= MAX_LEFT_OUT {
                self.measure(art);
            }
            art.leave_out(insert);
        }
    }

    /// A block's bounds in its coordinates less its base point.
    fn block_bounds(&mut self, name: &str, depth: u32) -> Option<Rect> {
        if let Some(b) = self.bounds.get(name) {
            return *b;
        }
        let items = self.block(name)?;
        if !self.enter(name, depth) {
            return None;
        }
        let inner = self.inner(name, depth);
        let b = items.iter().fold(None, |acc, it| craft_geom::union_opt(acc, self.item_bounds(it, inner)));
        self.stack.pop();
        let frame = self.frame(name);
        let b = b.map(|r| frame.transform_rect_bbox(r));
        self.bounds.insert(name.to_string(), b);
        b
    }

    /// An item's bounds in world coordinates (type: an estimate from its height and length).
    fn item_bounds(&mut self, it: &Item, depth: u32) -> Option<Rect> {
        match &it.geom {
            Geom::Path { bp, .. } | Geom::Shaded { bp, .. } => super::curve::bounds(bp),
            Geom::Text(t) => {
                let lines = t.text.lines().count().max(1) as f64;
                let longest = t.text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f64;
                let natural = longest * t.height * 0.9 * t.width;
                // Fit and aligned text run their span; aligned text's height scales with it.
                let k = t.span.and_then(|sp| sp.scale(natural)).unwrap_or(1.0);
                let height = if matches!(t.span, Some(Span::Aligned(_))) { t.height * k } else { t.height };
                let w = natural * k;
                let x0 = match t.justify {
                    vectorcraft_doc::Justify::Center => -w / 2.0,
                    vectorcraft_doc::Justify::Right => -w,
                    _ => 0.0,
                };
                let below = (lines - 1.0) * t.leading.unwrap_or(0.0) + height * 0.3;
                Some(t.xf.transform_rect_bbox(Rect::new(x0, -below, x0 + w, height)))
            }
            Geom::Insert(ins) => {
                let b = self.block_bounds(&ins.block, depth);
                let cells = b.into_iter().flat_map(|b| ins.cells.iter().map(move |m| m.transform_rect_bbox(b)));
                let attribs: Vec<Option<Rect>> = ins.attribs.iter().map(|a| self.item_bounds(a, depth)).collect();
                cells.map(Some).chain(attribs).fold(None, craft_geom::union_opt)
            }
            Geom::Image(im) => {
                self.image_file(im)?;
                let (w, h) = self.image_size(im)?;
                let place = im.placement(h);
                let whole = place.transform_rect_bbox(Rect::new(0.0, 0.0, w, h));
                let clip = im.clip.as_ref().and_then(|c| c.iter().map(|p| place * *p).map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)));
                Some(clip.map_or(whole, |c| c.intersect(whole)))
            }
        }
        .filter(|r| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()))
    }

    /// Does a block's look depend on its insert (art "by block", or on layer 0 "by layer")?
    fn is_sensitive(&mut self, name: &str, depth: u32) -> bool {
        if let Some(s) = self.sensitive.get(name) {
            return *s;
        }
        let Some(items) = self.block(name) else { return false };
        if !self.enter(name, depth) {
            return false;
        }
        let inner = self.inner(name, depth);
        let mut s = false;
        for it in items.iter() {
            let p = &it.props;
            let on_zero = p.layer == "0";
            // Fills draw no stroke, and pattern lines carry their own dashes.
            let filled = matches!(&it.geom, Geom::Path { fill: true, .. } | Geom::Shaded { shade: Shade::Gradient(_) | Shade::Solid, .. });
            let stroked = !filled;
            let in_linetype = !filled && !matches!(&it.geom, Geom::Shaded { shade: Shade::Pattern { .. }, .. });
            s |= p.color == Col::ByBlock || p.alpha == Alpha::ByBlock;
            s |= (stroked && p.lineweight == Lw::ByBlock) || (in_linetype && p.linetype == "BYBLOCK");
            s |= on_zero && (p.color == Col::ByLayer || (stroked && p.lineweight == Lw::ByLayer) || (in_linetype && p.linetype == "BYLAYER"));
            if let Geom::Shaded { shade: Shade::Gradient(g), .. } = &it.geom {
                let inherited = |c| c == Col::ByBlock || (on_zero && c == Col::ByLayer);
                s |= inherited(g.first) || matches!(g.second, Second::Col(c) if inherited(c));
            }
            if let Geom::Insert(ins) = &it.geom {
                s |= !ins.attribs.is_empty() || self.is_sensitive(&ins.block, inner);
            }
            if s {
                break;
            }
        }
        self.stack.pop();
        self.sensitive.insert(name.to_string(), s);
        s
    }

    // ---------- properties ----------

    /// The layer art on layer 0 takes from its block, else its own.
    fn layer_name<'p>(&self, p: &'p Props, inh: &'p Inherit) -> &'p str {
        match &inh.layer {
            Some(l) if p.layer == "0" => l,
            _ => &p.layer,
        }
    }

    fn rgb(&self, p: &Props, inh: &Inherit) -> [u8; 3] {
        match p.color {
            Col::Rgb(c) => c,
            Col::ByBlock => inh.color.unwrap_or([0; 3]),
            Col::ByLayer => self.d.layer(self.layer_name(p, inh)).map_or([0; 3], |l| l.rgb),
        }
    }

    /// The lineweight in hundredths of a millimetre.
    fn lineweight(&self, p: &Props, inh: &Inherit) -> i32 {
        let default = self.d.header.lwdefault;
        match p.lineweight {
            Lw::Hundredths(v) => v,
            Lw::Default => default,
            Lw::ByBlock => inh.lineweight.unwrap_or(default),
            Lw::ByLayer => self.d.layer(self.layer_name(p, inh)).map(|l| l.lineweight).filter(|v| *v >= 0).unwrap_or(default),
        }
    }

    /// The linetype name (upper case) after "by layer" and "by block".
    fn linetype(&self, p: &Props, inh: &Inherit) -> String {
        match p.linetype.as_str() {
            "BYLAYER" => self.d.layer(self.layer_name(p, inh)).map_or_else(|| "CONTINUOUS".into(), |l| l.linetype.clone()),
            "BYBLOCK" => inh.linetype.clone().unwrap_or_else(|| "CONTINUOUS".into()),
            other => other.to_string(),
        }
    }

    fn opacity(&self, p: &Props, inh: &Inherit) -> f32 {
        match p.alpha {
            Alpha::Opacity(a) => a,
            Alpha::ByBlock => inh.alpha.map_or(1.0, |a| f32::from(a) / 255.0),
            Alpha::ByLayer => 1.0,
        }
    }

    /// Gradient `g` as paint, placed by `map`; its colors resolved as the hatch's own would be.
    fn gradient(&self, g: &Grad, p: &Props, map: Affine, inh: &Inherit) -> Paint {
        let rgb = |c: Col| self.rgb(&Props { color: c, ..p.clone() }, inh);
        let first = rgb(g.first);
        let second = match g.second {
            Second::Col(c) => rgb(c),
            Second::Tint(t) => Grad::tinted(first, t),
        };
        let stops = g.stops.iter().map(|(at, two)| GradientStop::new(*at, rgb_color(if *two { second } else { first }))).collect();
        let mut geom = g.geom;
        geom.transform(map, g.kind);
        let mut paint = GradientPaint::new(Gradient::new(g.kind, stops));
        paint.angle = geom.angle_deg();
        paint.geom = Some(geom);
        Paint::Gradient(Box::new(paint))
    }

    /// What a block placed by an insert with `p` inherits.
    fn inherit(&self, p: &Props, inh: &Inherit) -> Inherit {
        Inherit {
            color: Some(self.rgb(p, inh)),
            lineweight: Some(self.lineweight(p, inh)),
            linetype: Some(self.linetype(p, inh)),
            alpha: Some((self.opacity(p, inh) * 255.0).round() as u8),
            layer: Some(self.layer_name(p, inh).to_string()),
        }
    }

    /// A dash pattern in points for `linetype` drawn `scale` points per drawing unit.
    fn dash(&self, linetype: &str, p: &Props, scale: f64) -> Option<(Dash, bool)> {
        let pattern = self.d.linetypes.get(linetype)?;
        let k = self.d.header.ltscale * p.ltscale * scale;
        // Dashes (positive), gaps (negative) and dots (0), merged into dash, gap, dash, gap…
        let mut out: Vec<f64> = vec![];
        // (A linetype has a few elements; every path keeps its own copy of the dashes.)
        for v in pattern.iter().take(64) {
            let dash = *v >= 0.0;
            let len = v.abs() * k;
            match out.len().is_multiple_of(2) {
                expects_dash if expects_dash == dash => out.push(len),
                _ if out.is_empty() => out.extend([0.0, len]),
                _ => {
                    if let Some(last) = out.last_mut() {
                        *last += len;
                    }
                }
            }
        }
        if !out.len().is_multiple_of(2) {
            out.push(0.0);
        }
        let dots = out.iter().step_by(2).any(|d| *d <= 1e-9);
        let d = Dash { pattern: out, offset: 0.0, align_corners: false };
        (d.is_dashed() && d.pattern.iter().skip(1).step_by(2).any(|g| *g > 1e-9) && d.pattern.iter().all(|v| v.is_finite())).then_some((d, dots))
    }

    // ---------- art ----------

    /// One doc layer per DXF layer holding art (in the order art first uses them), or one for all:
    /// its objects are hidden and locked as their DXF layers are, and it prints when any of those
    /// layers plots.
    fn layers(&mut self, items: &[Item]) -> Vec<Arc<Node>> {
        let mut layers: Vec<(String, Vec<Part>)> = vec![];
        let mut index: HashMap<String, usize> = HashMap::new();
        let top = Inherit::default();
        let map = self.map;
        let (d, merge) = (self.d, self.o.merge_layers);
        // Whether merged art lies on a layer that plots, and shown art on one that does not.
        let (mut plots, mut unplotted) = (false, false);
        for it in items {
            if cancel::is_cancelled() {
                break;
            }
            let Some(mut node) = self.item(it, map, &top, 0) else { continue };
            if merge {
                let def = d.layer(&it.props.layer);
                node.visible = def.is_none_or(|l| !l.hidden);
                node.locked = def.is_some_and(|l| l.locked);
                let plot = def.is_none_or(|l| l.plot);
                plots |= plot;
                unplotted |= !plot && node.visible;
            }
            let name = if merge { "" } else { it.props.layer.as_str() };
            let i = *index.entry(name.to_uppercase()).or_insert_with(|| {
                layers.push((name.to_string(), vec![]));
                layers.len() - 1
            });
            if let Some((_, children)) = layers.get_mut(i) {
                children.push((it.entity, Arc::new(node)));
            }
        }
        if plots && unplotted {
            self.warn(PLOT_LOST);
        }
        layers
            .into_iter()
            .enumerate()
            .map(|(i, (name, children))| {
                let id = self.doc.alloc_id();
                let color = LayerColor::Preset((i % LAYER_COLORS.len()) as u8);
                let label = if name.is_empty() { "Layer 1" } else { &name };
                let mut l = Node::layer(id, label, color);
                if merge {
                    if let NodeKind::Layer { printable, .. } = &mut l.kind {
                        *printable = plots;
                    }
                } else if let Some(def) = d.layer(&name) {
                    l.visible = !def.hidden;
                    l.locked = def.locked;
                    if let NodeKind::Layer { printable, .. } = &mut l.kind {
                        *printable = def.plot;
                    }
                }
                if let Some(c) = l.children_mut() {
                    *c = self.gathered(children);
                }
                Arc::new(l)
            })
            .collect()
    }

    /// `nodes` with the parts of each entity in a group. At the object limit the parts stay as they
    /// are, with a warning. Parts that merged layers hide or lock make a hidden or locked group, apart
    /// from the entity's other parts.
    fn gathered(&mut self, nodes: Vec<Part>) -> Vec<Arc<Node>> {
        let mut out = Vec::with_capacity(nodes.len());
        let mut rest = nodes.into_iter().peekable();
        while let Some((entity, node)) = rest.next() {
            let state = (node.visible, node.locked);
            let mut parts = vec![];
            while entity.is_some()
                && let Some((_, n)) = rest.next_if(|(e, n)| *e == entity && (n.visible, n.locked) == state)
            {
                parts.push(n);
            }
            if parts.is_empty() || self.nodes >= self.most.nodes {
                if !parts.is_empty() {
                    self.warn(UNGROUPED);
                }
                out.push(node);
                out.append(&mut parts);
                continue;
            }
            self.nodes += 1;
            let mut children: Vec<Arc<Node>> = std::iter::once(node).chain(parts).collect();
            if state != (true, false) {
                for part in children.iter_mut().map(Arc::make_mut) {
                    (part.visible, part.locked) = (true, false);
                }
            }
            let mut group = Node::group(self.doc.alloc_id(), children);
            (group.visible, group.locked) = state;
            out.push(Arc::new(group));
        }
        out
    }

    /// One item as an object, drawn by `map` (world coordinates to its parent's space).
    fn item(&mut self, it: &Item, map: Affine, inh: &Inherit, depth: u32) -> Option<Node> {
        if self.failed.is_some() {
            return None;
        }
        self.keep_within_memory(1);
        if self.nodes >= self.most.nodes {
            self.warn(TOO_MANY);
            return None;
        }
        let before = self.cost();
        let mut node = match &it.geom {
            Geom::Path { bp, fill, width } => self.path(bp, if *fill { Look::Fill } else { Look::Line }, *width, &it.props, map, inh)?,
            Geom::Shaded { bp, shade: Shade::Gradient(g) } => self.path(bp, Look::Gradient(g), 0.0, &it.props, map, inh)?,
            Geom::Shaded { bp, shade: Shade::Solid } => self.path(bp, Look::Solid, 0.0, &it.props, map, inh)?,
            Geom::Shaded { bp, shade: Shade::Pattern { dots } } => self.pattern(bp, *dots, &it.props, map, inh)?,
            Geom::Text(t) => self.text(t, &it.props, map, inh)?,
            Geom::Insert(ins) => return self.insert(ins, &it.props, map, inh, depth),
            Geom::Image(im) => self.image(im, map)?,
        };
        // Its text, points or dashes can have found the memory short, which leaves the limits of one chunk.
        if self.nodes >= self.most.nodes {
            self.set_cost(before);
            self.warn(TOO_MANY);
            return None;
        }
        node.opacity = self.opacity(&it.props, inh);
        self.nodes += 1;
        Some(node)
    }

    /// Pattern hatch lines (`bp`, a move and a line per piece). With `dots`, the pieces of no
    /// length go on a path of their own with round caps, grouped with the dashes, which keep
    /// butt caps and their lengths.
    fn pattern(&mut self, bp: &BezPath, dots: bool, p: &Props, map: Affine, inh: &Inherit) -> Option<Node> {
        if !dots {
            return self.path(bp, Look::Pattern { dots: false }, 0.0, p, map, inh);
        }
        let (mut dashes, mut points) = (BezPath::new(), BezPath::new());
        let (mut dash_count, mut dot_count) = (0usize, 0usize);
        let mut from = None;
        for el in bp.elements() {
            match *el {
                PathEl::MoveTo(a) => from = Some(a),
                PathEl::LineTo(b) => {
                    if let Some(a) = from {
                        let (out, count) = if a == b { (&mut points, &mut dot_count) } else { (&mut dashes, &mut dash_count) };
                        out.move_to(a);
                        out.line_to(b);
                        *count += 1;
                    }
                }
                _ => {}
            }
        }
        if dashes.elements().is_empty() {
            return self.path(&points, Look::Pattern { dots: true }, 0.0, p, map, inh);
        }
        if points.elements().is_empty() {
            return self.path(&dashes, Look::Pattern { dots: false }, 0.0, p, map, inh);
        }
        // Every object the split makes: the group (`item` counts it), the two paths, and each
        // piece of a path with more than one (`path` counts those).
        let loops = |count: usize| if count > 1 { count } else { 0 };
        if loops(dash_count).saturating_add(loops(dot_count)).saturating_add(3) > self.most.nodes.saturating_sub(self.nodes) {
            self.warn(TOO_MANY);
            return None;
        }
        if dashes.elements().len().saturating_add(points.elements().len()) > self.most.elements.saturating_sub(self.elements) {
            self.warn(TOO_MANY_POINTS);
            return None;
        }
        // A split that loses either path is left out whole, and charges nothing.
        let (nodes, elements) = (self.nodes, self.elements);
        let lines = self.path(&dashes, Look::Pattern { dots: false }, 0.0, p, map, inh);
        let dots = lines.as_ref().and_then(|_| self.path(&points, Look::Pattern { dots: true }, 0.0, p, map, inh));
        let (Some(lines), Some(dots)) = (lines, dots) else {
            (self.nodes, self.elements) = (nodes, elements);
            return None;
        };
        self.nodes += 2;
        Some(Node::group(self.doc.alloc_id(), vec![Arc::new(lines), Arc::new(dots)]))
    }

    /// A path painted as `look` says; `width`: a line's width in drawing units (0: the
    /// lineweight).
    fn path(&mut self, bp: &BezPath, look: Look<'_>, width: f64, p: &Props, map: Affine, inh: &Inherit) -> Option<Node> {
        let fill = matches!(look, Look::Fill | Look::Solid | Look::Gradient(_));
        if !self.charge_elements(bp.elements().len()) {
            return None;
        }
        let mut bp = bp.clone();
        bp.apply_affine(map);
        super::curve::bounds(&bp)?;
        let paint = match look {
            Look::Gradient(g) => self.gradient(g, p, map, inh),
            _ => Paint::solid(rgb_color(self.rgb(p, inh))),
        };
        let pattern = match look {
            Look::Pattern { dots } => Some(dots),
            _ => None,
        };
        let scale = map.determinant().abs().sqrt();
        let path = PathData::from_bezpath(&bp);
        // A compound path's loops each keep a copy of its appearance, beside its own.
        let copies = if path.subpaths.len() > 1 { path.subpaths.len() + 1 } else { 1 };
        let appearance = if fill {
            Appearance::basic(paint, Paint::None, 0.0)
        } else {
            let lw = self.lineweight(p, inh);
            let w = if width > 0.0 {
                width * scale
            } else if lw == 0 {
                THINNEST
            } else {
                f64::from(lw) / 100.0 * PT_PER_MM * self.lw_scale
            };
            let mut ap = Appearance::basic(Paint::None, paint, w);
            // Pattern lines carry their own dashes; dots of no length show with round caps.
            if let Some(dots) = pattern {
                if let Some(AppearanceItem::Stroke(s)) = ap.items.last_mut()
                    && dots
                {
                    s.cap = LineCap::Round;
                }
            } else if let Some(AppearanceItem::Stroke(s)) = ap.items.last_mut()
                && let Some((dash, dots)) = self.dash(&self.linetype(p, inh), p, scale)
                && self.charge_dashes(dash.pattern.len(), copies)
            {
                s.dash = Some(dash);
                if dots {
                    s.cap = LineCap::Round;
                }
            }
            ap.keep_strokes_in_range();
            ap
        };
        let rule = if fill && !matches!(look, Look::Solid) { FillRule::EvenOdd } else { FillRule::NonZero };
        let kind = |path: PathData| NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
        let mut n = if path.subpaths.len() > 1 {
            // Several loops (a hatch with islands) paint as one compound path. Each loop is an
            // object of its own, so it counts against the node limit like any other (`item`
            // counts the compound path itself).
            self.keep_within_memory(path.subpaths.len());
            if self.nodes.saturating_add(path.subpaths.len()) >= self.most.nodes {
                self.warn(TOO_MANY);
                return None;
            }
            self.nodes += path.subpaths.len();
            let children = path
                .subpaths
                .into_iter()
                .map(|sp| {
                    let mut c = Node::new(self.doc.alloc_id(), kind(PathData::single(sp)));
                    c.appearance = appearance.clone().into();
                    Arc::new(c)
                })
                .collect();
            Node::new(self.doc.alloc_id(), NodeKind::Compound { children, rule })
        } else {
            Node::new(self.doc.alloc_id(), kind(path))
        };
        n.appearance = appearance.into();
        Some(n)
    }

    fn text(&mut self, t: &TextItem, p: &Props, map: Affine, inh: &Inherit) -> Option<Node> {
        // Text space is y-down points; the item's is y-up drawing units.
        let m = map * t.xf * Affine::FLIP_Y;
        let s = m.determinant().abs().sqrt();
        // Any invertible map will do: a symbol drawn at a tiny insert scale draws its text far
        // below a point per unit, and its instances scale it back up.
        if !(s > 0.0 && s.is_finite() && s.recip().is_finite()) {
            return None;
        }
        let d = self.d;
        let family = family_of(t, &d.styles);
        if !self.charge_text(t.text.len().saturating_add(family.map_or(0, str::len))) {
            return None;
        }
        let style = CharStyle { fill: Paint::solid(rgb_color(self.rgb(p, inh))), ..char_style(t, family, s) };
        let mut obj = TextObject::point(Point::ZERO, &t.text, style);
        obj.xf = m * Affine::scale(1.0 / s);
        obj.para.justify = t.justify;
        self.check_column(t, &obj, s);
        if let Some(span) = t.span {
            fill_span(&mut obj, span, s);
        }
        Some(Node::new(self.doc.alloc_id(), NodeKind::Text(Box::new(obj))))
    }

    /// Warn when an imported line of `t`, laid out as `obj`, is wider than the column the
    /// drawing wraps it to. One warning stands for every text, so nothing is measured after the first.
    fn check_column(&mut self, t: &TextItem, obj: &TextObject, s: f64) {
        let Some(column) = t.column.filter(|_| !self.warnings.iter().any(|w| w == UNWRAPPED)) else { return };
        let bytes = self.column_bytes.saturating_add(t.text.len());
        if bytes > self.most.column_bytes {
            self.warn(UNCHECKED_COLUMNS);
            return;
        }
        self.column_bytes = bytes;
        // A line that just fits can measure a little more than the width stored.
        if longest_line(obj) / s > column * 1.001 {
            self.warn(UNWRAPPED);
        }
    }

    /// The non-empty, trimmed file path that image `im`'s IMAGEDEF names.
    fn image_file(&self, im: &ImageItem) -> Option<String> {
        // A referenced drawing's path was trimmed before it was resolved, and stays as resolved.
        let path = match &im.file {
            Some(f) => f.path.clone(),
            None => self.image_def(im)?.path.trim().to_string(),
        };
        Some(path).filter(|p| !p.is_empty())
    }

    /// Image `im`'s IMAGEDEF: from the referenced drawing it belongs to, else this drawing's.
    fn image_def<'s>(&'s self, im: &'s ImageItem) -> Option<&'s super::reader::ImageFile> {
        im.file.as_deref().or_else(|| im.def.and_then(|h| self.d.images.get(&h)))
    }

    /// The size in pixels of image `im`: its own, else its file's as its IMAGEDEF gives it.
    fn image_size(&self, im: &ImageItem) -> Option<(f64, f64)> {
        let def = self.image_def(im).map_or([0.0; 2], |f| f.size);
        let size = if im.size.iter().all(|v| *v >= 1.0) { im.size } else { def };
        let [w, h] = size.map(f64::round);
        [w, h].iter().all(|v| (1.0..=MAX_IMAGE_SIDE).contains(v)).then_some((w, h))
    }

    /// A raster image, linked to the file its IMAGEDEF names (the path as the drawing stores it,
    /// found from the drawing's folder when the document opens): until the file is read it shows
    /// a placeholder over its pixels. A clip boundary makes it a clip group.
    fn image(&mut self, im: &ImageItem, map: Affine) -> Option<Node> {
        let Some(path) = self.image_file(im) else {
            self.warn(NO_IMAGE_FILE);
            return None;
        };
        let Some((w, h)) = self.image_size(im) else {
            self.warn(IMAGE_SIZE);
            return None;
        };
        let xf = map * im.placement(h);
        if !(xf.as_coeffs().iter().all(|v| v.is_finite()) && xf.determinant() != 0.0) {
            return None;
        }
        // The clip boundary, unless it shows the whole image. Its path and the image are objects of
        // their own (`item` counts the group), and its points and the close are path elements: both
        // are checked against the limits before the points are read.
        let clip = im.clip.as_ref().filter(|c| !covers(c, w, h));
        let (nodes, elements) = clip.map_or((0, 0), |c| (2, c.len().saturating_add(1)));
        if !self.has_room(nodes, elements) {
            return None;
        }
        // In document space, or in a symbol's own space, where each instance places it.
        let clip: Option<Vec<Point>> = clip.map(|c| c.iter().map(|p| xf * *p).collect());
        let local = self.in_symbol > 0;
        let limit = if local { MAX_SYMBOL_EXTENT } else { MAX_EXTENT };
        let fits = |p: &Point| p.x.is_finite() && p.y.is_finite() && p.x.abs() <= limit && p.y.abs() <= limit;
        if clip.as_ref().is_some_and(|c| !c.iter().all(fits)) {
            self.warn(FAR_CLIPS);
            return None;
        }
        // A relative path starts at the drawing's folder, which the link keeps when the document is saved
        // in another one. Each image keeps its own copies of the paths.
        let relative = relative_stored_path(&path);
        let before = self.text_bytes;
        if !self.charge_text(path.len().saturating_add(relative.as_ref().map_or(0, String::len))) {
            return None;
        }
        // It can have found the memory short, which leaves the limits of one chunk. Nothing of the image is
        // kept yet.
        if !self.has_room(nodes, elements) {
            self.text_bytes = before;
            return None;
        }
        let key = self.placeholder_key(&path)?;
        let (w_px, h_px) = (w as u32, h as u32);
        let link = Some(LinkInfo { relative, ..LinkInfo::new(path) });
        let image = ImageObject { key, width: w_px, height: h_px, xf, link, placement: Default::default(), pixels: None };
        let image = Node::new(self.doc.alloc_id(), NodeKind::Image(Box::new(image)));
        let Some(clip) = clip else { return Some(image) };
        // A symbol's clips are checked where each of its instances places them.
        if local && let Some(b) = clip.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) {
            self.clip_reach = Some(self.clip_reach.map_or(b, |r| r.union(b)));
        }
        self.nodes += 2;
        self.elements += elements;
        let mut bp = BezPath::new();
        for (i, p) in clip.iter().enumerate() {
            if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
        }
        bp.close_path();
        let path = PathData::from_bezpath(&bp);
        let clip = Node::new(self.doc.alloc_id(), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        Some(Node::new(self.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true }))
    }

    /// The key of the image data that the images showing the file at `path` share: a placeholder, until
    /// the file is read. `None` when no placeholder can be made.
    fn placeholder_key(&mut self, path: &str) -> Option<String> {
        let (bytes, hash) = match &self.placeholder {
            Some(made) => made.clone(),
            None => {
                let bytes = missing_placeholder()?;
                let hash = hash_bytes(&bytes);
                self.placeholder.insert((Arc::new(bytes), hash)).clone()
            }
        };
        let key = unread_key(&hash, path);
        if !self.doc.images.contains_key(&key) {
            let blob = ImageBlob { mime: PROXY_MIME.into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() };
            self.doc.images.insert(key.clone(), blob);
        }
        Some(key)
    }

    /// An insert: a symbol instance per copy (anonymous blocks: a group of their art), grouped
    /// with its attributes.
    fn insert(&mut self, ins: &InsertItem, p: &Props, map: Affine, inh: &Inherit, depth: u32) -> Option<Node> {
        let child = self.inherit(p, inh);
        let unbase = self.frame(&ins.block);
        let anonymous = block_name(&ins.block).starts_with('*');
        // The art of each symbol this insert took out, by symbol (cells at other scales place
        // other symbols).
        let mut taken: HashMap<String, Arc<Node>> = HashMap::new();
        let mut parts = vec![];
        // An array's cells share their scale: the symbol is looked up again only when it changes.
        let mut last: Option<(f64, Option<(String, f64)>)> = None;
        for cell in &ins.cells {
            if anonymous {
                parts.extend(self.art(&ins.block, map * *cell * unbase, &child, depth));
                continue;
            }
            let scale = symbol_scale(map * *cell, self.symbol_map);
            let symbol = match &last {
                Some((s, symbol)) if s.to_bits() == scale.to_bits() => symbol.clone(),
                _ => {
                    // An empty symbol is drawn again only for a cell that places an instance of it.
                    let symbol = self.symbol(&ins.block, &child, scale, depth, false);
                    last = Some((scale, symbol.clone()));
                    symbol
                }
            };
            let node = match symbol {
                Some((name, drawn_at)) => {
                    let name = &name;
                    // The symbol's art is drawn `drawn_at` times larger than a drawing unit at the
                    // import's scale; the instance takes the rest of the transform. The two factors
                    // are inverted apart, so a tiny `drawn_at` at a tiny fitted scale does not
                    // overflow the inverse of their product.
                    let xf = map * *cell * Affine::scale(drawn_at.recip()) * self.symbol_map.inverse();
                    if !xf.as_coeffs().iter().all(|c| c.is_finite()) {
                        self.warn(TOO_SMALL);
                        continue;
                    }
                    // Its image clips where this instance places them: inside another symbol, their
                    // box joins that symbol's; else, when it may leave the canvas, this placement
                    // draws the block's art, which checks each clip where it lands.
                    let reach_of = |b: &Self| b.symbol_reach.get(name).map(|r| placed_reach(xf, *r));
                    let leaves =
                        |r: Option<Rect>| r.is_some_and(|b| ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_EXTENT));
                    let mut reach = reach_of(self);
                    // An empty symbol is drawn again (or its taken art put back) unless this placement
                    // draws the art anyway; the art drawn again may reach further.
                    if self.empty.contains(name) && (self.in_symbol > 0 || !leaves(reach)) {
                        if self.nodes >= self.most.nodes {
                            self.warn(TOO_MANY);
                            break;
                        }
                        let back = taken.remove(name).is_some_and(|art| self.restore(name, art));
                        if !back && self.symbol(&ins.block, &child, scale, depth, true).is_none() {
                            continue;
                        }
                        reach = reach_of(self);
                    }
                    // Joins the enclosing symbol's box once the instance is kept.
                    let inside = reach.filter(|_| self.in_symbol > 0);
                    if inside.is_none() && leaves(reach) {
                        // This placement draws the art instead of the symbol. The art of a symbol
                        // no instance places yet is taken out, so that it isn't kept and charged
                        // as well; an instance in a later cell puts it back.
                        if !taken.contains_key(name)
                            && let Some(art) = self.take_unused(name)
                        {
                            taken.insert(name.clone(), art);
                        }
                        if self.nodes >= self.most.nodes {
                            self.warn(TOO_MANY);
                            break;
                        }
                        parts.extend(self.art(&ins.block, map * *cell * unbase, &child, depth));
                        continue;
                    }
                    // Checked here, after the art drawn in its place: that art gets back the
                    // share of an unused symbol.
                    if !self.charge_instance(name) {
                        break;
                    }
                    if let Some(b) = inside {
                        self.clip_reach = Some(self.clip_reach.map_or(b, |r| r.union(b)));
                    }
                    *self.uses.entry(name.clone()).or_default() += 1;
                    Some(Node::new(self.doc.alloc_id(), NodeKind::SymbolInstance { symbol: name.clone(), xf }))
                }
                None => None,
            };
            parts.extend(node);
        }
        for a in &ins.attribs {
            parts.extend(self.item(a, map, &child, depth));
        }
        let mut node = match parts.len() {
            0 => return None,
            1 => parts.pop()?,
            _ => Node::group(self.doc.alloc_id(), parts.into_iter().map(Arc::new).collect()),
        };
        node.opacity = self.opacity(p, inh);
        Some(node)
    }

    /// The art of block `name` drawn by `map`, as one object.
    fn art(&mut self, name: &str, map: Affine, inh: &Inherit, depth: u32) -> Option<Node> {
        if self.visits >= self.most.visits {
            self.warn(TOO_MUCH_BLOCK_WORK);
            return None;
        }
        let items = self.block(name);
        // Each placement looks at every item of the block, drawn or not (art on a hidden layer
        // makes nothing, so the node budget doesn't bound it).
        self.visits = self.visits.saturating_add(1 + items.as_ref().map_or(0, |i| i.len()));
        if self.visits > self.most.visits {
            self.warn(TOO_MUCH_BLOCK_WORK);
            return None;
        }
        let items = items?;
        if !self.enter(name, depth) {
            return None;
        }
        let inner = self.inner(name, depth);
        let mut nodes = vec![];
        for it in items.iter() {
            // Art on a hidden layer stays hidden inside blocks.
            if self.d.layer(self.layer_name(&it.props, inh)).is_some_and(|l| l.hidden) && it.props.layer != "0" {
                continue;
            }
            nodes.extend(self.item(it, map, inh, inner).map(|n| (it.entity, Arc::new(n))));
        }
        self.stack.pop();
        let mut nodes = self.gathered(nodes);
        match nodes.len() {
            0 => None,
            1 => nodes.pop().map(Arc::unwrap_or_clone),
            _ => Some(Node::group(self.doc.alloc_id(), nodes)),
        }
    }

    /// Does block `name` placed with `inh` at `depth` draw dashes or wide polylines (its own art
    /// or that of the blocks it places)? Also the depths the answer holds at (shallowest,
    /// deepest). A scan cut short by the nesting limit may miss art that a shallower placement
    /// draws, so a "no" holds only from the depth it was made at; a complete "no" holds from
    /// depth 0. A "yes" holds at every depth from which the dashes or wide polylines it found are
    /// still within the nesting limit. A "no" that left out a block inside itself, or that the
    /// work budget stopped, holds nowhere. Last, whether the nesting limit cut off any of the
    /// block's art at this depth. `nested` is set when the scan of an enclosing block asks.
    fn scaled_look(&mut self, name: &str, inh: &Inherit, depth: u32, nested: bool) -> (bool, (u32, u32), bool, Rc<Vec<String>>) {
        // A block inside itself is left out only under this chain of ancestors, so the answer
        // holds nowhere else. It is left out at any depth, so the nesting limit cuts off nothing.
        if self.stack.iter().any(|s| s == name) {
            self.warn(NESTED);
            self.scan_trail.push(Trail::LeftOut(name.to_string()));
            return (false, (u32::MAX, 0), false, Rc::default());
        }
        let items = self.block(name);
        // A placement past the nesting limit draws none of the block, so its items are not
        // looked at or charged for, and no answer made at a shallower depth applies.
        // An external reference read in is drawn at any depth (see `enter`).
        if items.is_some() && depth >= MAX_NEST && !self.is_attached(name) {
            self.warn(NESTED);
            return (false, (depth, u32::MAX), true, Rc::default());
        }
        // A block can have a "yes" for shallow placements and a "no" for deep ones, so each answer
        // is kept with its own depths. A "yes" holds only while none of the blocks it went into to
        // reach the dashes or wide polylines is an ancestor, which would leave them out.
        let key = (name.to_string(), inh.clone());
        for s in [true, false] {
            let stack = &self.stack;
            if let Some((lo, hi, cut, via)) = self
                .scaled_looks
                .get(&(key.0.clone(), key.1.clone(), s))
                .and_then(|answers| answers.iter().find(|(lo, hi, _, via)| (*lo..=*hi).contains(&depth) && !via.iter().any(|v| stack.contains(v))))
            {
                return (s, (*lo, *hi), *cut, via.clone());
            }
        }
        let context = (key.0.clone(), key.1.clone(), depth);
        let stack = &self.stack;
        let here = self.scaled_looks_here.get(&context).and_then(|answers| {
            // The scan holds again when it would leave out the same ancestors: each block it
            // left out is still an ancestor, and no block it went into is one.
            answers.iter().find(|a| a.left_out.iter().all(|l| stack.contains(l)) && !stack.iter().any(|s| a.reached.contains(s)))
        });
        if let Some(a) = here.cloned() {
            // Which of the blocks it went into hold the dashes is not kept, so all of them count.
            let via = Rc::new(if a.scaled { a.reached.iter().cloned().collect() } else { vec![] });
            if !nested {
                return (a.scaled, (u32::MAX, 0), a.cut, via);
            }
            let (scaled, cut) = (a.scaled, a.cut);
            // The scan in progress keeps one reference to it, not a copy of its names (see
            // `keep_new_steps`).
            self.scan_trail.push(Trail::Reused(a));
            return (scaled, (u32::MAX, 0), cut, via);
        }
        let trail_start = self.scan_trail.len();
        // Looking at a block's items counts against the block work as placing it does, so the
        // scan stops at the same limit as `art`.
        self.visits = self.visits.saturating_add(1 + items.as_ref().map_or(0, |i| i.len()));
        if self.visits > self.most.visits {
            self.warn(TOO_MUCH_BLOCK_WORK);
            return (false, (u32::MAX, 0), false, Rc::default());
        }
        let Some(items) = items else { return (false, (0, u32::MAX), false, Rc::default()) };
        if !self.enter(name, depth) {
            return (false, (depth, u32::MAX), true, Rc::default());
        }
        self.scan_trail.push(Trail::Went(name.to_string()));
        // The steps this scan has recorded, so that each is kept once.
        let mut seen = HashSet::from([TrailKey::Went(name.to_string())]);
        let mut stopped = false;
        let mut s = false;
        let mut from = 0;
        let mut cut = false;
        // The blocks gone into to reach the art that made `s`.
        let mut via = Rc::default();
        // The items of an external reference read in are as deep wherever it is placed
        // ([`Self::inner`]), so its answer holds at every depth that its items' answers hold for.
        let attached = self.is_attached(name);
        let inner = self.inner(name, depth);
        // Set when an item's answer does not hold at `inner`: this answer then holds nowhere else.
        let mut nowhere = false;
        // The deepest placement at which the art that made `s` is still drawn.
        let mut until = if attached { u32::MAX } else { MAX_NEST - 1 };
        for it in items.iter() {
            #[cfg(test)]
            SCALED_LOOK_ITEMS.with(|n| n.set(n.get().saturating_add(1)));
            // Art on a hidden layer is not drawn (see `art`), so it does not make the block's
            // look depend on its scale.
            if self.d.layer(self.layer_name(&it.props, inh)).is_some_and(|l| l.hidden) && it.props.layer != "0" {
                continue;
            }
            s = match &it.geom {
                Geom::Path { fill: true, .. } => false,
                Geom::Path { width, .. } => {
                    *width > 0.0 || self.d.linetypes.get(&self.linetype(&it.props, inh)).is_some_and(|p| p.iter().take(64).any(|v| *v < 0.0))
                }
                // Gradients and solid areas fill, and pattern lines carry their own dashes at the lineweight.
                Geom::Shaded { .. } | Geom::Text(_) | Geom::Image(_) => false,
                Geom::Insert(ins) => {
                    let child = self.inherit(&it.props, inh);
                    // An anonymous block is drawn with all it inherits (see `insert`); a named one
                    // is looked up as its symbol is.
                    let keep = block_name(&ins.block).starts_with('*') || self.is_sensitive(&ins.block, inner);
                    let child = if keep { child } else { Inherit::default() };
                    let mark = self.scan_trail.len();
                    let (scaled, (child_lo, child_hi), child_cut, child_via) = self.scaled_look(&ins.block, &child, inner, true);
                    if !self.keep_new_steps(mark, &mut seen) {
                        stopped = true;
                        break;
                    }
                    cut |= child_cut;
                    if attached {
                        nowhere |= !(child_lo..=child_hi).contains(&inner);
                    } else if scaled {
                        until = child_hi.saturating_sub(1);
                    } else {
                        from = from.max(child_lo.saturating_sub(1));
                    }
                    if scaled {
                        let mut v = Vec::with_capacity(child_via.len() + 1);
                        v.push(ins.block.clone());
                        v.extend(child_via.iter().cloned());
                        via = Rc::new(v);
                    }
                    scaled
                }
            };
            if s {
                break;
            }
        }
        self.stack.pop();
        if stopped {
            return (false, (u32::MAX, 0), false, Rc::default());
        }
        let holds = if nowhere {
            (u32::MAX, 0)
        } else if s {
            (0, until)
        } else {
            (from, u32::MAX)
        };
        if (holds.0..=holds.1).contains(&depth) {
            let answers = self.scaled_looks.entry((key.0, key.1, s)).or_default();
            // A "no" replaces the one before; a "yes" is kept beside others, the oldest going first.
            if !s {
                answers.clear();
            } else if answers.len() >= MAX_SCALED_YES {
                answers.remove(0);
            }
            answers.push((holds.0, holds.1, cut, via.clone()));
        } else {
            // An answer that left out a block inside itself holds again wherever it would leave
            // out the same ancestors. A block left out because the scan itself went into it
            // is left out under any ancestors.
            let mut reached = HashSet::new();
            let mut hits = HashSet::new();
            let mut reused = HashSet::new();
            for step in self.scan_trail.get(trail_start..).unwrap_or_default() {
                match step {
                    Trail::Went(n) => {
                        reached.insert(n.clone());
                    }
                    Trail::LeftOut(n) => {
                        hits.insert(n.clone());
                    }
                    Trail::Reused(a) => {
                        if reused.insert(Rc::as_ptr(a)) {
                            reached.extend(a.reached.iter().cloned());
                            hits.extend(a.left_out.iter().cloned());
                        }
                    }
                }
            }
            let left_out = hits.into_iter().filter(|n| !reached.contains(n)).collect();
            let answer = Rc::new(ScanHere { scaled: s, cut, reached, left_out });
            // Each lookup tries the kept answers one by one, so few are kept for each block and
            // depth: a new one replaces the oldest.
            let answers = self.scaled_looks_here.entry(context).or_default();
            if answers.len() >= MAX_SCANS_HERE {
                answers.remove(0);
            }
            answers.push(answer);
            #[cfg(test)]
            SCANS_HERE_MOST.with(|n| n.set(n.get().max(answers.len())));
        }
        (s, holds, cut, via)
    }

    /// Keeps the steps recorded on the scan trail from `mark` on that the scan has not recorded
    /// yet (`seen`), and drops the rest. A kept reuse of a scan counts against the block work
    /// for each block it names, like looking at them. False when that work goes past the budget.
    fn keep_new_steps(&mut self, mark: usize, seen: &mut HashSet<TrailKey>) -> bool {
        let steps: Vec<Trail> = self.scan_trail.drain(mark..).collect();
        for step in steps {
            let key = match &step {
                Trail::Went(n) => TrailKey::Went(n.clone()),
                Trail::LeftOut(n) => TrailKey::LeftOut(n.clone()),
                Trail::Reused(a) => TrailKey::Reused(Rc::as_ptr(a)),
            };
            if !seen.insert(key) {
                continue;
            }
            if let Trail::Reused(a) = &step {
                self.visits = self.visits.saturating_add(a.reached.len() + a.left_out.len());
                if self.visits > self.most.visits {
                    self.warn(TOO_MUCH_BLOCK_WORK);
                    return false;
                }
            }
            self.scan_trail.push(step);
        }
        #[cfg(test)]
        SCAN_TRAIL_MOST.with(|n| n.set(n.get().max(self.scan_trail.len())));
        true
    }

    /// The symbol for block `name` placed with `inh` at `scale` (from [`symbol_scale`]), made
    /// once per look, with the scale its art is drawn at: `scale` when the block draws dashes or
    /// wide polylines, else 1. One whose art was taken out is drawn again when `draw` is set, and
    /// else returned empty.
    fn symbol(&mut self, name: &str, inh: &Inherit, scale: f64, depth: u32, draw: bool) -> Option<(String, f64)> {
        // A block inside itself is left out here, without a symbol that other placements would
        // find.
        if self.stack.iter().any(|s| s == name) {
            self.warn(NESTED);
            return None;
        }
        let inh = if self.is_sensitive(name, depth) { inh.clone() } else { Inherit::default() };
        self.scan_trail.clear();
        let (scaled, ..) = self.scaled_look(name, &inh, depth, false);
        let scale = if scaled { scale } else { 1.0 };
        let slot = scale.to_bits();
        // The art drawn here may also differ by the depth (the nesting limit) and by the
        // ancestors it places (left out of it), whatever the scan found before it stopped. The
        // depth counts only where the block's art reaches the nesting limit, under any ancestors.
        // Only an ancestor it places above the nesting limit changes the art (all of them when the
        // checks' budget ran out).
        // Down to the nesting limit itself: an ancestor there is left out either way, and counting
        // it here keeps it from looking like art the limit cuts off. The answer is kept for these
        // ancestors, whether or not the set it came from could be kept. The keys share one copy
        // of each ancestor's name.
        let levels = MAX_NEST.saturating_sub(depth);
        let context: ShapeKey = (self.intern(name), levels, self.stack.clone().iter().map(|s| self.intern(s)).collect());
        let left_out = match self.stack.is_empty() {
            true => vec![],
            false => match self.ancestors_placed.get(&context) {
                Some(found) => found.clone(),
                None => {
                    let reach = self.reach_within(name, levels);
                    let mut found: Vec<Rc<str>> = context.2.iter().filter(|s| reach.as_ref().is_none_or(|r| r.contains(&***s))).cloned().collect();
                    found.sort();
                    found.dedup();
                    // Charged to the same budget as the kept sets.
                    let size = 64usize.saturating_add(context.2.len().saturating_add(found.len()).saturating_mul(16));
                    if self.reach_kept.saturating_add(size) <= self.most.reach_kept {
                        self.reach_kept += size;
                        self.ancestors_placed.insert(context, found.clone());
                    }
                    found
                }
            },
        };
        let deep = self.reaches_limit(name, depth, &left_out);
        let key = (name.to_string(), inh, slot, deep.then_some(depth), left_out);
        if let Some(s) = self.symbols.get(&key) {
            let s = s.clone()?;
            if !draw || !self.empty.contains(&s) {
                return Some((s, scale));
            }
            let (art, reach, cost) = self.symbol_art(name, &key.1, scale, depth);
            let slot = self.symbol_slot.get(&s).and_then(|i| self.doc.symbols.get_mut(*i));
            return match (art, slot) {
                (Some(art), Some(slot)) => {
                    slot.art = Arc::new(art);
                    self.symbol_cost.insert(s.clone(), cost);
                    match reach {
                        Some(b) => self.symbol_reach.insert(s.clone(), b),
                        None => self.symbol_reach.remove(&s),
                    };
                    self.empty.remove(&s);
                    Some((s, scale))
                }
                // Nothing of it fits now: what it took goes back, and it stays empty.
                _ => {
                    self.set_cost(self.cost().minus(cost));
                    self.nested = self.nested.minus(cost);
                    None
                }
            };
        }
        let (art, reach, cost) = self.symbol_art(name, &key.1, scale, depth);
        let made = art.map(|art| {
            let label = self.d.blocks.get(name).map_or(name, |b| b.name.as_str());
            let symbol = unique(label, &mut self.next_suffix, &self.symbol_names);
            self.symbol_names.insert(symbol.clone());
            if let Some(b) = reach {
                self.symbol_reach.insert(symbol.clone(), b);
            }
            self.symbol_slot.insert(symbol.clone(), self.doc.symbols.len());
            self.symbol_cost.insert(symbol.clone(), cost);
            self.doc.symbols.push(Symbol { dynamic: false, name: symbol.clone(), art: Arc::new(art) });
            symbol
        });
        self.symbols.insert(key, made.clone());
        made.map(|s| (s, scale))
    }

    /// The art of the symbol for block `name` placed with `inh`, drawn `scale` times larger, the
    /// box of its image clips, and what it took from the limits itself (not the symbols made while
    /// drawing it, which other instances may use).
    fn symbol_art(&mut self, name: &str, inh: &Inherit, scale: f64, depth: u32) -> (Option<Node>, Option<Rect>, Cost) {
        let map = self.symbol_map * Affine::scale(scale) * self.frame(name);
        let outer = self.clip_reach.take();
        let before = self.cost();
        let outer_nested = std::mem::take(&mut self.nested);
        self.in_symbol += 1;
        let art = self.art(name, map, inh, depth);
        self.in_symbol -= 1;
        let reach = std::mem::replace(&mut self.clip_reach, outer);
        let label = self.d.blocks.get(name).map_or(name, |b| b.name.as_str()).len();
        // The symbol keeps its name: text, as its instances' copies of it are.
        let art = art.filter(|_| self.charge_text(label));
        let total = self.cost().minus(before);
        let own = total.minus(self.nested);
        self.nested = outer_nested.plus(total);
        (art, reach, own)
    }
}

/// The box of `r` placed by `xf`. A box that is not finite, or whose placed corners are not (an
/// overflow, which a union or a bounding box would drop as NaN), is the whole plane, so every
/// placement of it is out of range.
pub(crate) fn placed_reach(xf: Affine, r: Rect) -> Rect {
    let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x0, r.y1), Point::new(r.x1, r.y1)].map(|p| xf * p);
    match corners.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        true => corners.iter().fold(Rect::from_points(corners[0], corners[0]), |b, p| b.union_pt(*p)),
        false => Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY),
    }
}

/// The symbol of each instance in `art`, once per instance.
fn placed_symbols(art: &Node) -> Vec<String> {
    let mut out = vec![];
    art.walk(&mut |n: &Node| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            out.push(symbol.clone());
        }
    });
    out
}

/// Every symbol of `doc` that no instance on its layers places, directly or through other
/// symbols, removed.
fn drop_unplaced_symbols(doc: &mut Document) {
    let index: HashMap<&str, usize> = doc.symbols.iter().enumerate().map(|(i, s)| (s.name.as_str(), i)).collect();
    let mut placed = vec![false; doc.symbols.len()];
    let mut todo: Vec<usize> = vec![];
    // Each symbol is queued once, however many instances place it.
    let note = |n: &Node, placed: &mut Vec<bool>, todo: &mut Vec<usize>| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(&i) = index.get(symbol.as_str())
            && let Some(seen) = placed.get_mut(i)
            && !*seen
        {
            *seen = true;
            todo.push(i);
        }
    };
    doc.walk(|n| note(n, &mut placed, &mut todo));
    while let Some(i) = todo.pop() {
        if let Some(s) = doc.symbols.get(i) {
            s.art.walk(&mut |n: &Node| note(n, &mut placed, &mut todo));
        }
    }
    let mut keep = placed.into_iter();
    doc.symbols.retain(|_| keep.next().unwrap_or(false));
}

/// How much larger than `symbol_map` an insert copy drawn by `placed` is (the square root of the
/// ratio of their areas), rounded to 9 significant digits so that copies at one scale share a
/// symbol; 1 when either is degenerate.
fn symbol_scale(placed: Affine, symbol_map: Affine) -> f64 {
    let s = (placed.determinant().abs() / symbol_map.determinant().abs()).sqrt();
    if !(s.is_finite() && s > 0.0) {
        return 1.0;
    }
    let digits = 10f64.powi(8 - s.log10().floor() as i32);
    let r = (s * digits).round() / digits;
    if r.is_finite() && r > 0.0 { r } else { 1.0 }
}

/// The font family `t` is set in: the one it names itself, else the one of its style in `styles`
/// (families by upper-case style name). `None`: the default font.
pub(super) fn family_of<'t>(t: &'t TextItem, styles: &'t HashMap<String, String>) -> Option<&'t str> {
    let family = t.family.as_deref().or_else(|| styles.get(&t.style).map(String::as_str).filter(|f| !f.is_empty()));
    family.filter(|f| f.len() <= MAX_FAMILY_BYTES)
}

/// The type `t` is set in, in the font `family`, at `s` points per drawing unit; its fill is the
/// default. Its size is the one at which the capitals of the font the drawing names are as high as
/// the drawing asks ([`cap_height`]); when that font is missing, the size the height is 0.7 of.
fn char_style(t: &TextItem, family: Option<&str>, s: f64) -> CharStyle {
    let default = CharStyle::default();
    let mut style = CharStyle {
        font_family: family.map_or_else(|| default.font_family.clone(), str::to_string),
        h_scale: t.width * 100.0,
        leading: t.leading.map(|l| l * s),
        ..default
    };
    style.size = t.height / cap_height(&style) * s;
    style
}

/// The length of `obj`'s longest line in its own space, laid out in its font.
fn longest_line(obj: &TextObject) -> f64 {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), obj);
    layout.lines.iter().map(|l| l.x1 - l.x0).fold(0.0, f64::max)
}

/// The width in drawing units that `t`, set in the font `family`, comes in at; 0 for a height that
/// is out of range.
pub(super) fn text_width(t: &TextItem, family: Option<&str>) -> f64 {
    // Measured at about 10 pt, whatever the size of the drawing's units.
    let s = 10.0 * CAP_HEIGHT / t.height;
    if !(s > 0.0 && s.is_finite()) {
        return 0.0;
    }
    longest_line(&TextObject::point(Point::ZERO, &t.text, char_style(t, family, s))) / s
}

/// Fit text stretched or squeezed across, aligned text scaled as a whole, to run its span
/// (`s`: points per drawing unit), measured in the font it is set in.
fn fill_span(obj: &mut TextObject, span: Span, s: f64) {
    let Some(k) = span.scale(longest_line(obj) / s) else { return };
    for r in &mut obj.runs {
        match span {
            Span::Fit(_) => r.style.h_scale *= k,
            Span::Aligned(_) => r.style.size *= k,
        }
    }
}

/// Name what `items` (art of a referenced drawing) use as this drawing knows it: `prefix|name` for
/// layers (but layer 0), linetypes, text styles and blocks ([`super::reader::Drawing::attach`]).
fn rename(items: &mut [Item], prefix: &str) {
    let upper = prefix.to_uppercase();
    for it in items {
        if it.props.layer != "0" {
            it.props.layer = format!("{prefix}|{}", it.props.layer);
        }
        if !super::reader::is_keyword_linetype(&it.props.linetype) {
            it.props.linetype = format!("{upper}|{}", it.props.linetype);
        }
        match &mut it.geom {
            Geom::Text(t) => t.style = format!("{upper}|{}", t.style),
            Geom::Insert(ins) => {
                ins.block = format!("{upper}|{}", ins.block);
                rename(&mut ins.attribs, prefix);
            }
            Geom::Path { .. } | Geom::Shaded { .. } | Geom::Image(_) => {}
        }
    }
}

/// Give the images of `items` (art of a referenced drawing) that drawing's IMAGEDEFs, `images`: one
/// it has no IMAGEDEF for names no file, whatever the imported drawing's handles hold.
/// Each IMAGEDEF used is resolved once, its path from the referenced drawing's file.
fn resolve_images(items: &mut [Item], images: &super::reader::RefImages) {
    let mut resolved: HashMap<u64, Rc<super::reader::ImageFile>> = HashMap::new();
    for it in items {
        if let Geom::Image(im) = &mut it.geom
            && im.file.is_none()
        {
            im.file = im.def.and_then(|h| {
                let f = images.files.get(&h)?;
                let path = || super::reader::from_folder_of(images.drawing.as_deref(), f.path.trim());
                Some(resolved.entry(h).or_insert_with(|| Rc::new(super::reader::ImageFile { path: path(), size: f.size })).clone())
            });
            if im.file.is_none() {
                im.def = None;
            }
        }
    }
}

/// Give `items` (art of a referenced drawing) that drawing's default lineweight `lw` where they
/// draw at the default; explicit and "by block" lineweights stay.
fn resolve_default_lineweight(items: &mut [Item], lw: i32) {
    for it in items {
        if it.props.lineweight == Lw::Default {
            it.props.lineweight = Lw::Hundredths(lw);
        }
        if let Geom::Insert(ins) = &mut it.geom {
            resolve_default_lineweight(&mut ins.attribs, lw);
        }
    }
}

/// Does clip boundary `clip` (pixel space) show the whole `w` × `h` image: is it a rectangle
/// square to the image that holds it?
fn covers(clip: &[Point], w: f64, h: f64) -> bool {
    if clip.len() != 4 || clip.iter().enumerate().any(|(i, p)| clip[..i].contains(p)) {
        return false;
    }
    let Some(b) = clip.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { return false };
    let corner = |p: &Point| (p.x == b.x0 || p.x == b.x1) && (p.y == b.y0 || p.y == b.y1);
    // Each point a distinct corner, and each edge along one side: the four corners in order around.
    let side = |i: usize| {
        let (p, q) = (clip[i], clip[(i + 1) % clip.len()]);
        (p.x == q.x) != (p.y == q.y)
    };
    clip.len() == 4 && clip.iter().all(corner) && (0..4).all(side) && b.x0 <= 0.0 && b.y0 <= 0.0 && b.x1 >= w && b.y1 >= h
}

fn rgb_color([r, g, b]: [u8; 3]) -> Color {
    Color::rgb8(r, g, b)
}

#[cfg(test)]
thread_local! {
    /// How many names [`unique`] tried on this thread (tests).
    pub(crate) static SYMBOL_NAMES_TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many block items [`Build::scaled_look`] looked at on this thread (tests).
    pub(crate) static SCALED_LOOK_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most scale checks [`Build::scaled_look`] kept for one block at one depth on this
    /// thread (tests).
    pub(crate) static SCANS_HERE_MOST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most steps the scan trail of [`Build::scaled_look`] held after reusing a kept scan on
    /// this thread (tests).
    pub(crate) static SCAN_TRAIL_MOST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `taken` holds `name`, counted as one name tried (tests).
fn is_taken(taken: &HashSet<String>, name: &str) -> bool {
    #[cfg(test)]
    SYMBOL_NAMES_TRIED.with(|n| n.set(n.get().saturating_add(1)));
    taken.contains(name)
}

/// `base`, or `base 2`, `base 3`… when taken; `next` remembers where each base left off.
fn unique(base: &str, next: &mut HashMap<String, usize>, taken: &HashSet<String>) -> String {
    if !is_taken(taken, base) {
        return base.to_string();
    }
    let i = next.entry(base.to_string()).or_insert(2);
    loop {
        let name = format!("{base} {i}");
        *i += 1;
        if !is_taken(taken, &name) {
            return name;
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::path::MAX_READ_ANCHORS;
    use vectorcraft_doc::node::MAX_READ_NODES;

    use super::*;

    const EMPTY: &[u8] = b"  0\nSECTION\n  2\nENTITIES\n  0\nENDSEC\n  0\nEOF\n";

    fn props() -> Props {
        Props {
            layer: "0".into(),
            color: Col::Rgb([0, 0, 0]),
            lineweight: Lw::Default,
            linetype: "CONTINUOUS".into(),
            ltscale: 1.0,
            alpha: Alpha::Opacity(1.0),
        }
    }

    /// Text, dashes, path points and objects past one chunk's limit are left out with its warning when the
    /// memory runs out. The import goes on.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn what_is_past_one_chunk_without_memory_is_left_out_with_a_warning() {
        let tags = craft_dxf::parse(EMPTY).unwrap();
        let mut d = Drawing::read(craft_dxf::model::Document::read(&tags));
        d.linetypes.insert("DASHED".into(), vec![1.0, -1.0]);
        let o = ImportOptions::default();
        let chunks = Chunks::of(2, 1);
        let mut text = Build::new(&d, &o).in_chunks(chunks);
        let mut dashes = Build::new(&d, &o).in_chunks(chunks);
        let mut p = props();
        p.linetype = "DASHED".into();
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((1.0, 0.0));
        dashes.dash_values = MAX_DASH_VALUES - 2;
        let mut points = Build::new(&d, &o).in_chunks(chunks);
        points.elements = MAX_ELEMENTS - 2;

        vectorcraft_doc::source::with_free(Some(0), None, || {
            let mut undashed = || points.path(&line, Look::Line, 0.0, &props(), Affine::IDENTITY, &Inherit::default()).is_some();
            assert_eq!([undashed(), undashed()], [true, false]);
            assert_eq!((points.elements, points.warnings), (MAX_ELEMENTS, vec![TOO_MANY_POINTS.to_string()]));
            assert!(text.charge_text(MAX_TEXT_BYTES));
            assert!(!text.charge_text(1));
            assert_eq!((text.text_bytes, text.warnings), (MAX_TEXT_BYTES, vec![TOO_MUCH_TEXT.to_string()]));
            let mut dashed = || {
                dashes.path(&line, Look::Line, 0.0, &p, Affine::IDENTITY, &Inherit::default()).map(|n| n.appearance.stroke().unwrap().dash.is_some())
            };
            assert_eq!([dashed(), dashed()], [Some(true), Some(false)], "the second line is solid");
            assert_eq!((dashes.dash_values, dashes.warnings), (MAX_DASH_VALUES, vec![TOO_MANY_DASHES.to_string()]));

            let mut objects = Build::new(&d, &o).in_chunks(chunks);
            objects.nodes = MAX_NODES - 1;
            let item = Item::new(&props(), Geom::Path { bp: line.clone(), fill: false, width: 0.0 });
            let mut drawn = || objects.item(&item, Affine::IDENTITY, &Inherit::default(), 0).is_some();
            assert_eq!([drawn(), drawn()], [true, false]);
            assert_eq!(objects.warnings, [TOO_MANY]);

            // The loops of one path are counted before they are made.
            let mut loops = Build::new(&d, &o).in_chunks(chunks);
            loops.nodes = MAX_NODES - 1;
            let mut two = line.clone();
            two.extend(line.iter());
            assert!(loops.path(&two, Look::Line, 0.0, &props(), Affine::IDENTITY, &Inherit::default()).is_none());
            assert_eq!((loops.nodes, loops.warnings), (MAX_NODES - 1, vec![TOO_MANY.to_string()]));
        });
    }

    /// Text that finds the memory short isn't drawn, nor is an instance whose name does, when the drawing is
    /// past the objects of one chunk by then. Neither takes anything from the limits.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn an_object_whose_text_finds_the_memory_short_is_past_the_objects_of_one_chunk() {
        let tags = craft_dxf::parse(EMPTY).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        // As much text as asks for the memory again.
        let text = "x".repeat(MAX_TEXT_BYTES / MEMORY_CHECKS);
        let set = TextItem {
            text: text.clone(),
            height: 1.0,
            xf: Affine::IDENTITY,
            width: 1.0,
            justify: vectorcraft_doc::Justify::Left,
            style: "STANDARD".into(),
            family: None,
            leading: None,
            span: None,
            column: None,
        };
        let item = Item::new(&props(), Geom::Text(set));
        // The memory is asked for only past the limits of one chunk, so the drawing has one object more. It was
        // asked for with that object, and the next time is with the text.
        let full = || {
            let mut b = Build::new(&d, &o).in_chunks(Chunks::of(2, 1));
            b.nodes = MAX_NODES + 1;
            b.memory_checks = b.nodes / (MAX_NODES / MEMORY_CHECKS);
            b
        };
        let made = |free: u64| {
            vectorcraft_doc::source::with_free(Some(free), None, || {
                let (mut texts, mut instances) = (full(), full());
                let drawn = texts.item(&item, Affine::IDENTITY, &Inherit::default(), 0).is_some();
                let placed = instances.charge_instance(&text);
                [(drawn, texts), (placed, instances)].map(|(made, b)| (made, b.nodes, b.text_bytes / text.len(), b.warnings))
            })
        };
        let refused = (false, MAX_NODES + 1, 0, vec![TOO_MANY.to_string()]);
        assert_eq!(made(0), [refused.clone(), refused]);
        let kept = (true, MAX_NODES + 2, 1, Vec::<String>::new());
        assert_eq!(made(u64::MAX), [kept.clone(), kept]);

        // A clipped image is a group of two objects, and a relative path is kept twice. One that isn't drawn
        // doesn't widen its symbol's clips.
        let image = ImageItem {
            def: None,
            insert: Point::ORIGIN,
            u: craft_geom::Vec2::new(1.0, 0.0),
            v: craft_geom::Vec2::new(0.0, 1.0),
            size: [4.0; 2],
            clip: Some(vec![Point::ORIGIN, Point::new(4.0, 0.0), Point::new(0.0, 4.0)]),
            file: Some(Rc::new(reader::ImageFile { path: text.clone(), size: [4.0; 2] })),
        };
        let item = Item::new(&props(), Geom::Image(image));
        let clipped = |free: u64| {
            let mut b = Build::new(&d, &o).in_chunks(Chunks::of(2, 1));
            (b.nodes, b.dash_values, b.in_symbol) = (MAX_NODES - 2, MAX_DASH_VALUES + 1, 1);
            b.memory_checks = (MAX_NODES - 1) / (MAX_NODES / MEMORY_CHECKS) + b.dash_values / (MAX_DASH_VALUES / MEMORY_CHECKS);
            let draw = || b.item(&item, Affine::IDENTITY, &Inherit::default(), 0).is_some();
            let drawn = vectorcraft_doc::source::with_free(Some(free), None, draw);
            (drawn, b.nodes, b.text_bytes / text.len(), b.clip_reach.is_some(), b.warnings)
        };
        assert_eq!(clipped(0), (false, MAX_NODES - 2, 0, false, vec![TOO_MANY.to_string()]));
        assert_eq!(clipped(u64::MAX), (true, MAX_NODES + 1, 2, true, vec![]));
    }

    /// An image whose relative path fits in the text limit once, and not twice, is left out with its
    /// placeholder. An absolute path is kept once.
    #[test]
    fn an_image_needs_room_for_both_copies_of_its_relative_path() {
        let tags = craft_dxf::parse(EMPTY).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let import = |path: String| {
            let image = ImageItem {
                def: None,
                insert: Point::ORIGIN,
                u: craft_geom::Vec2::new(1.0, 0.0),
                v: craft_geom::Vec2::new(0.0, 1.0),
                size: [4.0; 2],
                clip: None,
                file: Some(Rc::new(reader::ImageFile { path, size: [4.0; 2] })),
            };
            let mut b = Build::new(&d, &o);
            let drawn = b.item(&Item::new(&props(), Geom::Image(image)), Affine::IDENTITY, &Inherit::default(), 0).is_some();
            (drawn, b.text_bytes, b.doc.images.len(), b.warnings)
        };
        let half = MAX_TEXT_BYTES / 2;
        assert_eq!(import("x".repeat(half)), (true, MAX_TEXT_BYTES, 1, vec![]));
        assert_eq!(import("x".repeat(half + 1)), (false, 0, 0, vec![TOO_MUCH_TEXT.to_string()]));
        assert_eq!(import(format!("/{}", "x".repeat(half))), (true, half + 1, 1, vec![]));
    }

    /// A block stops keeping items once memory is short and it has more than the limits of one chunk leave
    /// room for, and the blocks after it keep none. With memory, and in a drawing of one chunk, all of them
    /// are kept.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_block_keeps_no_more_batches_once_memory_is_short() {
        let text = format!("  0\nTEXT\n  8\n0\n 10\n0\n 20\n0\n 40\n1\n  1\n{}\n", "x".repeat(20));
        // The 80 KB of text of one batch is past the limit of one chunk, 64 KB in tests, and that of two
        // batches past the 128 KB that is kept.
        let bytes = drawing(&[("B", &text.repeat(4 * HELD_BATCH)), ("After", &text)], "");
        let tags = craft_dxf::parse(bytes.as_bytes()).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let kept = |chunks, free| {
            vectorcraft_doc::source::with_free(Some(free), None, || {
                let mut b = Build::new(&d, &o).in_chunks(chunks);
                let items = ["B", "AFTER"].map(|name| b.block(name).unwrap().len());
                (items, b.conv.warnings)
            })
        };
        assert_eq!(kept(Chunks::of(2, 1), 0), ([2 * HELD_BATCH, 0], vec![TOO_MUCH_TEXT.to_string()]));
        assert_eq!(kept(Chunks::of(2, 1), u64::MAX), ([4 * HELD_BATCH, 1], vec![]));
        assert_eq!(kept(Chunks::default(), 0), ([4 * HELD_BATCH, 1], vec![]));
    }

    /// Past the limits of one chunk, the memory is asked for once for each batch, not for each small block.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn the_memory_for_items_is_asked_for_once_for_each_batch() {
        use vectorcraft_doc::source::with_free;

        let past = Cost { nodes: MAX_NODES + 1, ..Cost::default() };
        let more = |nodes| past.plus(Cost { nodes, ..Cost::default() });
        let tags = craft_dxf::parse(EMPTY).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let mut conv = Build::new(&d, &o).in_chunks(Chunks::of(2, 1)).conv;
        with_free(Some(u64::MAX), None, || Build::check_items(&mut conv, past));
        with_free(Some(0), None, || {
            Build::check_items(&mut conv, more(HELD_BATCH - 1));
            assert!(conv.chunks != Chunks::default(), "a small block doesn't ask again");
            Build::check_items(&mut conv, more(HELD_BATCH));
            assert!(conv.chunks == Chunks::default());
        });
    }

    /// Build counters above the save limit do not trigger a warning for a small finished document.
    #[test]
    fn save_warning_uses_the_finished_document_size() {
        use super::super::parts::{Room, Want};
        use vectorcraft_doc::source::Source;

        let tags = craft_dxf::parse(EMPTY).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let parts = Parts::read(Source::Borrowed(EMPTY), Room::default(), Want::Art).unwrap();
        let mut build = Build::new(&d, &o);
        build.elements = MAX_READ_ANCHORS + 1;
        let budget = Some((MAX_READ_NODES, MAX_READ_ANCHORS));
        let built = build.run_with_save_budget(d.layout("model").unwrap(), &parts, (1.0, 1.0), false, budget).unwrap();
        assert!(built.document.native_read_size().1 <= MAX_READ_ANCHORS);
        assert!(!built.warnings.contains(&TOO_LARGE_TO_SAVE.to_string()), "{:?}", built.warnings);
    }

    /// An import that exceeds the save budget still returns its artwork with a warning.
    #[test]
    fn an_oversized_finished_document_warns() {
        use super::super::parts::{Room, Want};
        use vectorcraft_doc::source::Source;

        let bytes = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n10\n0\nENDSEC\n0\nEOF\n";
        let parts = Parts::read(Source::Borrowed(bytes), Room::default(), Want::Art).unwrap();
        let d = Drawing::read(parts.document());
        let o = ImportOptions::default();
        let run = |budget| Build::new(&d, &o).run_with_save_budget(d.layout("model").unwrap(), &parts, (1.0, 1.0), false, budget).unwrap();
        let built = run(Some((MAX_READ_NODES, 1)));
        assert!(built.document.native_read_size().1 > 1);
        assert!(built.warnings.contains(&TOO_LARGE_TO_SAVE.to_string()));
        // Desktop saves use the file's per-chunk limits.
        assert_eq!(SAVE_LIMITS.is_none(), !cfg!(target_family = "wasm"));
        assert!(!run(None).warnings.contains(&TOO_LARGE_TO_SAVE.to_string()));
    }

    /// What the import leaves out or changes is a loss. A limit of the saved copy, a check that was not made
    /// and an empty layout, whatever its name, are not.
    #[test]
    fn warnings_tell_whether_the_drawing_holds_more_than_the_document() {
        for note in [
            NESTED,
            TOO_MANY,
            UNGROUPED,
            TOO_MANY_POINTS,
            TOO_MUCH_BLOCK_WORK,
            TOO_MANY_DASHES,
            TOO_SMALL,
            TOO_MUCH_TEXT,
            UNWRAPPED,
            PLOT_LOST,
            NO_IMAGE_FILE,
            FAR_CLIPS,
            IMAGE_SIZE,
        ] {
            assert!(crate::is_loss(note), "{note}");
        }
        let empty = format!("the left out{}", crate::note_kind::NO_ART);
        for note in [TOO_LARGE_TO_SAVE, UNCHECKED_COLUMNS, &empty] {
            assert!(!crate::is_loss(note), "{note}");
        }
    }

    /// Two dashes and two dots: the group, its two paths and four pieces, in 8 path elements.
    fn mixed() -> BezPath {
        let mut bp = BezPath::new();
        for (a, b) in [((0.0, 0.0), (1.0, 0.0)), ((0.0, 1.0), (1.0, 1.0)), ((2.0, 0.0), (2.0, 0.0)), ((2.0, 1.0), (2.0, 1.0))] {
            bp.move_to(a);
            bp.line_to(b);
        }
        bp
    }

    /// A drawing 12,000 units wide, one point a unit, opens with its artboard on the drawing area.
    #[test]
    fn an_imported_drawing_centers_the_drawing_area_on_its_artboard() {
        let dxf = b"  0\nSECTION\n  2\nENTITIES\n  0\nLINE\n  8\n0\n 10\n0\n 20\n0\n 11\n12000\n 21\n5000\n  0\nENDSEC\n  0\nEOF\n";
        let o = ImportOptions { unit: Some(vectorcraft_doc::Unit::Points), ..ImportOptions::default() };
        let doc = crate::import(dxf, &o).unwrap().document;
        assert_eq!(doc.artboards.len(), 1);
        assert_eq!(doc.canvas_center, Some(doc.artboards_center()));
        assert!(doc.artboard_fits_drawing_area(doc.artboards[0].rect), "{:?}", doc.artboards[0].rect);
    }

    #[test]
    fn mixed_patterns_fit_every_object_and_point_or_charge_nothing() {
        let tags = craft_dxf::parse(EMPTY).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let (p, inh) = (props(), Inherit::default());
        // Seven objects with six slots free: refused; with seven: drawn, the group left to `item`.
        let mut b = Build::new(&d, &o);
        b.nodes = MAX_NODES - 6;
        assert!(b.pattern(&mixed(), true, &p, Affine::IDENTITY, &inh).is_none());
        assert_eq!(b.nodes, MAX_NODES - 6);
        b.nodes = MAX_NODES - 7;
        assert!(b.pattern(&mixed(), true, &p, Affine::IDENTITY, &inh).is_some());
        assert_eq!(b.nodes, MAX_NODES - 1);
        // Eight points with seven left: refused without charging them, so a 4-point path that
        // follows still fits.
        let mut b = Build::new(&d, &o);
        b.elements = MAX_ELEMENTS - 7;
        assert!(b.pattern(&mixed(), true, &p, Affine::IDENTITY, &inh).is_none());
        assert_eq!(b.elements, MAX_ELEMENTS - 7);
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((1.0, 0.0));
        line.line_to((1.0, 1.0));
        line.line_to((0.0, 1.0));
        assert!(b.path(&line, Look::Line, 0.0, &p, Affine::IDENTITY, &inh).is_some());
    }

    /// A drawing of blocks, each its name and its entities, and of the entities `art`. The block `C` holds
    /// a line.
    fn drawing(blocks: &[(&str, &str)], art: &str) -> String {
        let line = [("C", "  0\nLINE\n  8\n0\n 10\n0\n 20\n0\n 11\n1\n 21\n1\n")];
        let block = |(name, art): &(&str, &str)| format!("  0\nBLOCK\n  8\n0\n  2\n{name}\n 70\n0\n 10\n0\n 20\n0\n{art}  0\nENDBLK\n");
        let blocks: String = line.iter().chain(blocks).map(block).collect();
        format!("  0\nSECTION\n  2\nBLOCKS\n{blocks}  0\nENDSEC\n  0\nSECTION\n  2\nENTITIES\n{art}  0\nENDSEC\n  0\nEOF\n")
    }

    /// Checks two boxes within what adding numbers in another order changes.
    fn assert_same_box(a: Option<Rect>, b: Option<Rect>) {
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!([a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6), "{a:?} {b:?}");
    }

    /// An array of 10,000 copies of the block `C`.
    const ARRAY: &str = "  0\nINSERT\n  8\n0\n  2\nC\n 70\n100\n 71\n100\n 44\n2\n 45\n2\n";

    /// How many copies the array of block `A` makes.
    fn copies_in_a(b: &mut Build<'_, '_>) -> usize {
        let items = b.block("A").unwrap();
        let Geom::Insert(insert) = &items[0].geom else { panic!("an insert") };
        insert.cells.len()
    }

    /// Past the number of copies that are noted, the ones left out still place the drawing, and their
    /// blocks are looked at in the order of the drawing.
    #[test]
    fn the_notes_of_the_inserts_left_out_are_limited() {
        let turned = |i: usize| format!("  0\nINSERT\n  8\n0\n  2\nC\n 10\n{}\n 50\n{}\n", i * 10, i as f64 / 4.0);
        let turned: String = (0..MAX_LEFT_OUT + 4).map(turned).collect();
        let inserts = format!("  0\nINSERT\n  8\n0\n  2\nA\n{turned}  0\nINSERT\n  8\n0\n  2\nB\n 10\n500\n");
        let dxf = drawing(&[("A", ARRAY), ("B", &ARRAY.repeat(200))], &inserts);
        let tags = craft_dxf::parse(dxf.as_bytes()).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let records = d.layout_records(d.layout(reader::MODEL).unwrap());
        let mut whole = Build::new(&d, &o);
        let mut all = Art { items: whole.conv.items(&records), ..Art::default() };
        whole.measure(&mut all);

        let mut b = Build::new(&d, &o);
        let mut art = Art::default();
        art.cost.nodes = KEPT_ITEMS * MAX_NODES;
        b.add_art(&mut art, &records).unwrap();
        assert_eq!((art.items.len(), art.left_out.len(), art.places.len()), (0, 6, 6));
        b.measure(&mut art);
        assert_eq!((copies_in_a(&mut whole), copies_in_a(&mut b)), (10_000, 10_000));
        assert_same_box(art.bounds, all.bounds);
    }

    /// The copies that the array inserts of a drawing may make go to the blocks in the order they are
    /// placed in, also when the insert of a later block is left out past the limits.
    #[test]
    fn an_insert_left_out_takes_no_array_copies_from_the_ones_before_it() {
        let inserts = "  0\nINSERT\n  8\n0\n  2\nA\n  0\nINSERT\n  8\n0\n  2\nB\n 10\n500\n 50\n90\n";
        // The block B has as many copies as all array inserts may make together.
        let dxf = drawing(&[("A", ARRAY), ("B", &ARRAY.repeat(200))], inserts);
        let tags = craft_dxf::parse(dxf.as_bytes()).unwrap();
        let d = Drawing::read(craft_dxf::model::Document::read(&tags));
        let o = ImportOptions::default();
        let records = d.layout_records(d.layout(reader::MODEL).unwrap());
        assert_eq!(records.len(), 2);

        let mut whole = Build::new(&d, &o);
        let mut all = Art { items: whole.conv.items(&records), ..Art::default() };
        whole.measure(&mut all);

        let mut b = Build::new(&d, &o);
        let mut art = Art::default();
        b.add_art(&mut art, &records[..1]).unwrap();
        art.cost.nodes = KEPT_ITEMS * MAX_NODES;
        b.add_art(&mut art, &records[1..]).unwrap();
        assert_eq!((art.items.len(), art.left_out.len(), art.bounds), (1, 1, None));
        b.measure(&mut art);
        assert_eq!((copies_in_a(&mut whole), copies_in_a(&mut b)), (10_000, 10_000));
        assert_same_box(art.bounds, all.bounds);
    }
}
