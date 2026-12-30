//! The drawing VectorCraft imports: pages, layers and paths in y-down points, with transforms
//! already baked in. One FreeHand point is one document point (1/72 inch).

mod frame;
mod inline;
mod tile;

pub use inline::TextShape;
pub use tile::Tile;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use kurbo::{Affine, CubicBez, ParamCurveExtrema, Point, Rect, Vec2};

use crate::Error;
use crate::arrow::Arrowhead;
use crate::container::{self, Limits};
use crate::perspective::{Bend, Projection, SLANTED_TEXT, art_box, art_size, has_unsized_text};
use crate::records::{
    ColorRec, FillRec, GradNote, IDENTITY, ImageRec, Matrix, Node3, PerspectiveRec, Prop, RawFile, Rec, ShapeRec, StrokeRec, TextRec,
};
use crate::room::Room;
use frame::Frame;

/// Red, green, blue and alpha, each 0…1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// One gradient stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub offset: f64,
    pub color: Rgba,
}

/// A fill already resolved to a colour, a gradient or the art of a tile.
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    None,
    Solid(Rgba),
    /// `angle` is degrees for a y-down page: 0 points to +x, positive angles point toward the top.
    Linear {
        angle: f64,
        /// Endpoints in page points, already transformed with the outline.
        start: [f64; 2],
        end: [f64; 2],
        stops: Vec<Stop>,
    },
    /// Centre as a fraction of the shape bounds, `cx` from the left and `cy` from the top.
    Radial {
        cx: f64,
        cy: f64,
        stops: Vec<Stop>,
    },
    /// Copies of `tile` side by side in both directions. Where the art leaves the tile empty, what is
    /// behind the shape shows.
    Tile {
        /// Every shape filled with the same art shares it.
        tile: Arc<Tile>,
        /// From points measured from the tile's top-left corner to page points. x' = `xf[0]` x +
        /// `xf[2]` y + `xf[4]`, and y' = `xf[1]` x + `xf[3]` y + `xf[5]`.
        xf: [f64; 6],
    },
}

/// A solid stroke. Caps and joins are not stored in the records this reader trusts, so callers
/// use butt caps and a miter join.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub color: Rgba,
    pub width: f64,
    pub dash: Vec<f64>,
    /// The arrowhead at the start of the first subpath. Strokes that name one record share it.
    pub start_arrow: Option<Arc<Arrowhead>>,
    /// The arrowhead at the end of the last subpath.
    pub end_arrow: Option<Arc<Arrowhead>>,
}

/// One cubic segment. The three points are control 1, control 2 and the end, in absolute points.
#[derive(Debug, Clone, PartialEq)]
pub struct Subpath {
    pub start: [f64; 2],
    pub cubics: Vec<[[f64; 2]; 3]>,
    pub closed: bool,
}

/// A path with its paint. A compound is the same shape with more than one subpath.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub subpaths: Vec<Subpath>,
    pub even_odd: bool,
    pub fill: Fill,
    pub stroke: Option<Stroke>,
}

/// One run of characters that share a font, a size and a colour, or one shape in the line.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub font: String,
    pub size: f64,
    pub color: Rgba,
    /// The shape that stands here in place of a letter. `text` is then U+FFFC alone. Runs that name
    /// one shape share it.
    pub shape: Option<Arc<TextShape>>,
}

/// A text object. `x` and `y` are the top-left of the box in y-down points, the start of the
/// path the text runs along, or, with neither, the left end of the baseline of its first line.
/// `width` and `height` are 0 without a box.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Local right and down axes in document points, including scale and shear.
    pub axes: [f64; 4],
    pub runs: Vec<TextRun>,
    /// The path the text runs along from its start, measured from (`x`, `y`) along `axes`. `None`
    /// for text in a box or at a point.
    pub path: Option<Subpath>,
    /// The left end of the baseline of the only line, measured as `path` is, when the box is drawn
    /// around that line. Such a box gives the text a size, but is too low for the lines of many fonts.
    pub baseline: Option<[f64; 2]>,
}

/// The file of a placed image. Its debug text gives the size and address of stored bytes.
#[derive(Clone, PartialEq)]
pub enum ImageFile {
    /// The bytes of the file as it was placed, in its own format. This crate does not decode them.
    /// Every instance of one stored file shares them.
    Stored(Arc<Vec<u8>>),
    /// The drawing only names the file.
    Linked(LinkedFile),
}

impl fmt::Debug for ImageFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stored(bytes) => f.debug_tuple("Stored").field(&bytes.len()).field(&Arc::as_ptr(bytes)).finish(),
            Self::Linked(file) => f.debug_tuple("Linked").field(file).finish(),
        }
    }
}

/// A file outside the drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedFile {
    /// The file name alone, with no folder.
    pub name: String,
    /// The full path the file had on the computer the drawing was saved on. It ends in `name`, whose
    /// letters can differ in case. `None` when the drawing stores none that can be read.
    pub path: Option<String>,
}

/// A placed image. The picture's box is the parallelogram that starts at `origin`, its top-left
/// corner, and has the sides `right` and `down`, in y-down points.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub origin: [f64; 2],
    pub right: [f64; 2],
    pub down: [f64; 2],
    /// The width and height of the picture's box in points, before any transform. The box of a
    /// black-and-white picture can be the bounds of its black dots, without the white border around
    /// them, and the box of any other picture is all of it.
    pub size: [f64; 2],
    /// The solid fill of the picture's style. FreeHand draws a black-and-white or gray picture in
    /// this color.
    pub color: Option<Rgba>,
    /// Whether the white of a black-and-white or gray picture is see-through. Otherwise it is solid.
    pub transparent: bool,
    pub file: ImageFile,
}

/// One object on a layer, back to front within its parent.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Group(Vec<Item>),
    /// The clip's own fill is drawn under the children and its own stroke over them.
    ClipGroup {
        clip: Path,
        children: Vec<Item>,
    },
    /// The two objects a blend goes between, with `steps` evenly spaced steps from the first to
    /// the last. The steps are not stored in the drawing. The objects are made of the same parts:
    /// paths, compound paths with as many subpaths, and groups of those.
    Blend {
        ends: Box<[Item; 2]>,
        steps: u32,
    },
    Compound(Path),
    Path(Path),
    Text(Text),
    Image(Image),
}

/// A layer. Visibility 3 is shown. Any other value is kept, with its objects, and marked hidden.
/// The file does not document a lock bit, so `locked` stays false.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub items: Vec<Item>,
}

/// One page, already placed in y-down document points. Pages keep their relative positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A FreeHand drawing converted for a y-down editor.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub pages: Vec<Page>,
    pub layers: Vec<Layer>,
    pub warnings: Vec<String>,
}

const KAPPA: f64 = 0.5522847498307936;
const DEPTH: u8 = 64;
const CUT_OFF: &str = "cyclic or deeply nested objects were left out";
/// The warning for text on a path that has no usable path and no place of its own.
const PATHLESS_TEXT: &str = "text whose path could not be read was placed at the top left of the first page";
/// The warning for a perspective envelope whose art takes more than envelopes may spend.
const ENVELOPE_PAST_LIMIT: &str = "art in perspective envelopes past the safety limit was left out";

/// Read a FreeHand drawing. `limits` caps the sizes an untrusted file may ask for. They are those of a
/// file of one chunk, so the caller passes [`Limits::for_chunks`] for a longer one.
pub fn read(bytes: &[u8], limits: Limits) -> Result<Document, Error> {
    let limits = limits.for_file(bytes.len());
    let raw = container::open(bytes, &limits)?;
    let _ = raw.version;
    build(&raw, &limits)
}

/// [`read`] of a file of `len` bytes that is not in memory. `head` is the start of the file, and
/// `from` reads the file from an offset on. The compressed drawing is decompressed as it is read. When
/// the header is not in `head`, the file is read whole. An error of `from` ends the read with its text.
pub fn read_parts<R: std::io::Read>(head: &[u8], len: u64, from: impl Fn(u64) -> R, limits: Limits) -> Result<Document, Error> {
    let len = usize::try_from(len).map_err(|_| Error::new("the FreeHand file is larger than can be read"))?;
    let limits = limits.for_file(len);
    let head = head.get(..len).unwrap_or(head);
    build(&container::open_parts(head, len, from, &limits)?, &limits)
}

fn build(raw: &RawFile, limits: &Limits) -> Result<Document, Error> {
    let mut b = Builder::new(raw, limits);
    let (pages, matrix) = b.pages()?;
    b.base = Some(matrix);
    if let Some(page) = pages.first() {
        b.corner = Some([page.x, page.y]);
    }
    let ids = b.list(b.block_layers());
    b.spend_work(ids.len())?;
    let mut layers = Vec::new();
    for &id in ids {
        if let Some(layer) = b.layer(id, matrix)? {
            layers.push(layer);
        }
    }
    b.room.check()?;
    if layers.is_empty() {
        b.note("no layers were found, so no art was read");
    }
    let warnings = b.notes.into_iter().map(|(k, n)| format!("{k} ({n})")).collect();
    Ok(Document { pages, layers, warnings })
}

fn stroke_width(width: f64) -> f64 {
    if width.is_finite() { width.max(0.0) } else { 1.0 }
}

struct Builder<'a> {
    raw: &'a RawFile,
    /// The memory the drawing takes. A refusal is an error of the whole drawing, also where the art that
    /// met it is left out with a warning.
    room: Room,
    depth_cap: u8,
    /// Visits of object records still allowed. Starts at `Limits::max_items`.
    budget: usize,
    /// Bytes still allowed for expanded text. Starts at `Limits::max_decompressed`.
    text_budget: usize,
    /// Bytes still allowed for image files joined from their pieces. Starts at
    /// `Limits::max_decompressed`, or at the size of the stored pieces when that is larger.
    image_budget: usize,
    /// Bytes still allowed for finding image files that are stored twice. Starts at
    /// `Limits::max_stream`.
    compare_budget: usize,
    attribute_bytes: usize,
    /// Cubic segments still allowed. Starts at `Limits::max_geometry`.
    geometry: usize,
    /// Cubic segments of arrowheads still allowed, counted for each line that has one. The steps of a
    /// blend count theirs in `step_art`. Starts at `Limits::max_geometry`.
    arrow_geometry: usize,
    /// Steps of blends still allowed. They are drawn from the blend later and are not built here.
    /// Starts at `Limits::max_blend_steps`.
    steps: usize,
    /// Art still allowed in those steps ([`step_size`]). Starts at `Limits::max_geometry`.
    step_art: usize,
    /// Art still allowed in shapes in text, counted for each mark. Starts at `Limits::max_geometry`.
    shape_art: usize,
    /// Blends read so far, with or without their steps, except in tiles, in shapes in text and in content
    /// fills that were not drawn.
    /// A blend whose objects add to it holds another one.
    blends: usize,
    /// Objects left out so far, except those of tiles and of shapes in text. An envelope that loses art is fitted to the box
    /// of the rest.
    lost: usize,
    /// Perspective envelopes and content fills around the object that is read now. Text with a place of
    /// its own on the page waits in `page_text` until the outermost one is read.
    holders: usize,
    /// How many of those are perspective envelopes.
    envelopes: usize,
    /// The `budget`, `geometry` and `attribute_bytes` of the art in perspective envelopes, a quarter as
    /// large as those of the other art. That art is still read when an envelope has spent them.
    envelope_room: [usize; 3],
    /// Segments that envelopes may still add to their curves. Starts at `Limits::max_geometry`.
    halvings: usize,
    /// Segments added that way so far, except in tiles and in content fills that were not drawn.
    added: usize,
    /// Objects and segments that envelopes may still project. Art that is in several envelopes
    /// counts for each one. Starts at twice what a drawing can hold.
    projected: usize,
    /// Text of envelopes and content fills that already has its place on the page, in clip groups when
    /// it was in some, and text that a tile leaves out, without them.
    page_text: Vec<Item>,
    notes: BTreeMap<String, usize>,
    // Cache only local data by source record. Parent transforms and style overrides
    // are applied separately on each visit. Record sizes are charged by the parser.
    frames: HashMap<u32, Frame>,
    baselines: HashMap<u32, Option<[f64; 2]>>,
    fonts: HashMap<u32, (&'a str, Option<f64>)>,
    style_parts: HashMap<u32, StylePick>,
    styles: HashMap<u32, (u32, u32, u32)>,
    text_styles: HashMap<u32, (&'a str, f64, Rgba)>,
    /// Arrowheads by the id of their record, or why one was left off. `None` draws nothing.
    arrows: HashMap<u32, Result<Option<Arc<Arrowhead>>, &'static str>>,
    /// Image files by the id of their data list, or why one could not be read.
    images: HashMap<u32, Result<Arc<Vec<u8>>, &'static str>>,
    /// The joined image files, by size.
    files: HashMap<usize, Vec<Arc<Vec<u8>>>>,
    /// Shapes in lines of text by the id of the character style that names them.
    shapes: HashMap<u32, inline::Made>,
    /// Shapes in lines of text by the id of their holder, or why they were left out.
    shape_holders: HashMap<u32, inline::Made>,
    /// Whether the art of such a shape is being built. Text in that art is not read.
    in_shape: bool,
    /// Text objects met so far, also those that were not read. A tile with text that is used again
    /// counts as one.
    texts: usize,
    /// The name and the stored path of linked image files by the id of their record, `None` for one
    /// without a file name.
    links: HashMap<u32, Option<(&'a str, Option<&'a str>)>>,
    /// The file names of `links` by the id of their text, `None` for a text that is not one. Many
    /// links can share a text.
    link_names: HashMap<u32, Option<&'a str>>,
    /// The tiles made so far, by the id of their art.
    tiles: HashMap<u32, tile::BuiltTile>,
    /// The tiles with text made for shapes in lines of text, which lack that text.
    shape_tiles: HashMap<u32, tile::BuiltTile>,
    stack: Vec<u32>,
    /// The most ids `stack` has held since the tile being made was started.
    deepest: usize,
    /// The first place in `stack` whose object was the reason to leave one out since the tile being
    /// made was started, or `usize::MAX`.
    cut_at: usize,
    /// The objects read for the tile being made. `None` outside a tile.
    held: Option<tile::Held>,
    /// The ids of the objects read for any tile so far.
    in_tiles: HashSet<u32>,
    mask_only: bool,
    /// Top left of the first page, where text that has lost its path is placed. `None` in the art of
    /// a tile.
    corner: Option<[f64; 2]>,
    /// The matrix of an object that no group or symbol moves, on the page, in an envelope or in a tile.
    /// `None` in an envelope that one moves.
    base: Option<Matrix>,
}

impl<'a> Builder<'a> {
    fn new(raw: &'a RawFile, limits: &Limits) -> Self {
        Self {
            raw,
            room: Room::new(limits),
            depth_cap: u8::try_from(limits.max_depth).unwrap_or(DEPTH).min(DEPTH),
            // One visit of a record spends one unit. Sharing is not a cycle: the stack has
            // already dropped a record before its sibling names it again, so a list of the
            // same child twice would otherwise expand as 2^n. A child list spends its
            // length before that walk, and compound-path children spend this same budget.
            budget: limits.max_items,
            // Expanded text, style runs and scratch storage, charged before allocation.
            text_budget: limits.max_decompressed,
            // A data list can name one piece many times, so the joined size is charged.
            // Pictures that are each stored once always fit.
            image_budget: raw
                .recs
                .iter()
                .map(|rec| if let Rec::Data(piece) = rec { piece.bytes().len() } else { 0 })
                .fold(0, usize::saturating_add)
                .max(limits.max_decompressed),
            // A drawing that names each piece once compares each of its bytes once.
            compare_budget: limits.max_stream,
            attribute_bytes: limits.max_decompressed,
            // Cubic segments still allowed across every path and shape. A shared path
            // record is charged again each time its geometry is built.
            geometry: limits.max_geometry,
            arrow_geometry: limits.max_geometry,
            steps: limits.max_blend_steps,
            step_art: limits.max_geometry,
            shape_art: limits.max_geometry,
            blends: 0,
            lost: 0,
            holders: 0,
            envelopes: 0,
            envelope_room: [limits.max_items, limits.max_geometry, limits.max_decompressed].map(|limit| limit / 4),
            halvings: limits.max_geometry,
            added: 0,
            projected: limits.max_geometry.saturating_add(limits.max_items).saturating_mul(2),
            page_text: Vec::new(),
            notes: BTreeMap::new(),
            frames: HashMap::new(),
            baselines: HashMap::new(),
            fonts: HashMap::new(),
            style_parts: HashMap::new(),
            styles: HashMap::new(),
            text_styles: HashMap::new(),
            arrows: HashMap::new(),
            images: HashMap::new(),
            files: HashMap::new(),
            shapes: HashMap::new(),
            shape_holders: HashMap::new(),
            in_shape: false,
            texts: 0,
            links: HashMap::new(),
            link_names: HashMap::new(),
            tiles: HashMap::new(),
            shape_tiles: HashMap::new(),
            stack: Vec::new(),
            deepest: 0,
            cut_at: usize::MAX,
            held: None,
            in_tiles: HashSet::new(),
            mask_only: false,
            corner: Some([0.0, 0.0]),
            base: Some(IDENTITY),
        }
    }

    fn note(&mut self, msg: &str) {
        *self.notes.entry(msg.to_string()).or_insert(0) += 1;
    }

    /// Record `msg` for an object that is not in the drawing.
    fn left_out(&mut self, msg: &str) {
        self.lost += 1;
        self.note(msg);
    }

    /// Count an object that has nothing to draw, such as a path with one point. It has no warning of its
    /// own, but the objects of a blend or the art of an envelope are not whole without it.
    fn skip_empty(&mut self) {
        self.lost += 1;
    }

    /// Record `msg` for text that is drawn. A mask that holds text cannot be imported and has its own
    /// warning, so its text gets none.
    fn note_text(&mut self, msg: &str) {
        if !self.mask_only {
            self.note(msg);
        }
    }

    /// Record `msg` a single time. Further hits leave the count at 1.
    fn note_once(&mut self, msg: &str) {
        self.notes.entry(msg.to_string()).or_insert(1);
    }

    /// Whether object `id` is left out, because it is inside itself or too deep.
    fn cut_off(&mut self, id: u32) -> bool {
        if self.stack.len() >= usize::from(self.depth_cap) {
            self.lost += 1;
            self.note_too_deep();
            return true;
        }
        let Some(at) = self.stack.iter().position(|&around| around == id) else { return false };
        self.cut_at = self.cut_at.min(at);
        self.left_out(CUT_OFF);
        true
    }

    /// Record an object or a tile left out because of its depth. An object on a layer, first in `stack`, has
    /// the most room, so only a deeper place could be the reason.
    fn note_too_deep(&mut self) {
        self.cut_at = self.cut_at.min(1);
        self.note(CUT_OFF);
    }

    /// Charge list entries before traversal and object records before dispatch.
    fn spend_work(&mut self, n: usize) -> Result<(), Error> {
        if n > self.budget {
            return Err("the FreeHand file claims more objects than can be read".into());
        }
        self.budget -= n;
        self.room.take_all::<Item>(n)
    }

    /// Spend `n` bytes of expanded paragraph text from [`Limits::max_decompressed`].
    /// False when the budget is spent; the caller keeps the runs already made.
    fn spend_text(&mut self, n: usize) -> bool {
        if n > self.text_budget {
            return false;
        }
        self.text_budget -= n;
        self.room.take(n as u64).is_ok()
    }

    /// Reserve `n` cubic segments from [`Limits::max_geometry`], before the points are allocated.
    fn charge_geometry(&mut self, n: usize) -> Result<(), Error> {
        if n > self.geometry {
            return Err("the FreeHand file claims more path geometry than can be read".into());
        }
        self.geometry -= n;
        self.room.take_all::<[[f64; 2]; 3]>(n)
    }

    /// Charge `steps` steps that hold `size` art each. False when they do not fit in what is left.
    fn spend_steps(&mut self, steps: u32, size: usize) -> bool {
        let steps = usize::try_from(steps).unwrap_or(usize::MAX);
        let (Some(steps), Some(art)) = (self.steps.checked_sub(steps), self.step_art.checked_sub(size.saturating_mul(steps))) else {
            return false;
        };
        (self.steps, self.step_art) = (steps, art);
        true
    }

    fn refund_geometry(&mut self, n: usize) {
        self.geometry = self.geometry.saturating_add(n);
    }

    fn block_layers(&self) -> u32 {
        if let Some(Rec::Block { layers }) = self.raw.get(self.raw.block_id) {
            return *layers;
        }
        self.raw
            .recs
            .iter()
            .find_map(|r| match r {
                Rec::Block { layers } => Some(*layers),
                _ => None,
            })
            .unwrap_or(0)
    }

    fn list(&self, id: u32) -> &'a [u32] {
        match self.raw.get(id) {
            Some(Rec::List { ids, .. }) => ids,
            _ => &[],
        }
    }

    /// The objects in list `id`. A list that the file does not hold counts as an object left out, as
    /// [`Step::Missing`] does. Id 0 is an empty list.
    fn objects(&mut self, id: u32) -> &'a [u32] {
        if id != 0 && !matches!(self.raw.get(id), Some(Rec::List { .. })) {
            self.lost += 1;
        }
        self.list(id)
    }

    fn pages(&mut self) -> Result<(Vec<Page>, Matrix), Error> {
        let found = self.page_rects()?;
        let rects = if found.is_empty() { self.fallback_page() } else { found };
        let origin_x = rects.iter().map(|r| r[0]).fold(f64::INFINITY, f64::min);
        let origin_top = rects.iter().map(|r| r[1] + r[3]).fold(f64::NEG_INFINITY, f64::max);
        if !origin_x.is_finite() || !origin_top.is_finite() {
            self.note("no page size was stored; a US Letter page was used");
            return Ok((vec![Page { x: 0.0, y: 0.0, width: 612.0, height: 792.0 }], [1.0, 0.0, 0.0, 0.0, -1.0, 792.0]));
        }
        let pages = rects
            .iter()
            .filter(|r| r[2].is_finite() && r[3].is_finite() && r[2] > 0.0 && r[3] > 0.0)
            .map(|r| Page { x: r[0] - origin_x, y: origin_top - (r[1] + r[3]), width: r[2], height: r[3] })
            .collect::<Vec<_>>();
        let matrix = [1.0, 0.0, -origin_x, 0.0, -1.0, origin_top];
        if pages.is_empty() {
            self.note("no page size was stored; a US Letter page was used");
            Ok((vec![Page { x: 0.0, y: 0.0, width: 612.0, height: 792.0 }], [1.0, 0.0, 0.0, 0.0, -1.0, 792.0]))
        } else {
            Ok((pages, matrix))
        }
    }

    /// Page rectangles in FreeHand y-up points: min x, min y, width, height.
    fn page_rects(&mut self) -> Result<Vec<[f64; 4]>, Error> {
        let Some(Rec::Pairs { pairs, .. }) = self.raw.get(self.raw.props_id) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        let mut rectangles = HashMap::new();
        for (name, value) in pairs {
            if self.raw.property_name(*name) != "pages" {
                continue;
            }
            let ids = self.list(*value);
            self.spend_work(ids.len())?;
            for &id in ids {
                let rect = rectangles.entry(id).or_insert_with(|| match self.raw.get(id) {
                    Some(Rec::Props(props)) => page_rect(props),
                    _ => None,
                });
                if let Some(r) = *rect {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    fn fallback_page(&mut self) -> Vec<[f64; 4]> {
        if let Some((w, h)) = self.raw.fallback {
            self.note("the page size came from the file trailer, not a page record");
            vec![[0.0, 0.0, w, h]]
        } else {
            self.note("no page size was stored; a US Letter page was used");
            vec![[0.0, 0.0, 612.0, 792.0]]
        }
    }

    fn charge_attributes(&mut self, bytes: usize) -> Result<(), Error> {
        self.attribute_bytes = self.attribute_bytes.checked_sub(bytes).ok_or_else(crate::entries)?;
        self.room.take(bytes as u64)
    }

    fn layer(&mut self, id: u32, matrix: Matrix) -> Result<Option<Layer>, Error> {
        let Some(Rec::Layer { elements, name, visibility }) = self.raw.get(id) else { return Ok(None) };
        let (elements, name, visibility) = (*elements, *name, *visibility);
        let visible = visibility == 3;
        let items = self.children(elements, matrix)?;
        let label = self.raw.text(name);
        let label = if label.is_empty() { "Layer" } else { label };
        self.charge_attributes(label.len())?;
        Ok(Some(Layer { name: label.to_owned(), visible, locked: false, items }))
    }

    fn children(&mut self, list: u32, matrix: Matrix) -> Result<Vec<Item>, Error> {
        let ids = self.objects(list);
        // Charge also zero ids and entries the cycle or depth check skips.
        self.spend_work(ids.len())?;
        let mut out = Vec::new();
        for &id in ids {
            out.extend(self.one(id, matrix)?);
        }
        Ok(out)
    }

    fn one(&mut self, id: u32, matrix: Matrix) -> Result<Vec<Item>, Error> {
        if id == 0 {
            return Ok(Vec::new());
        }
        if self.cut_off(id) {
            return Ok(Vec::new());
        }
        self.spend_work(1)?;
        self.enter(id);
        let items = self.dispatch(id, matrix);
        self.stack.pop();
        items
    }

    /// Put object `id` on the stack, and among the objects of the tile being made.
    fn enter(&mut self, id: u32) {
        if let Some(held) = &mut self.held {
            held.ids.push(id);
        }
        self.stack.push(id);
        self.deepest = self.deepest.max(self.stack.len());
    }

    fn dispatch(&mut self, id: u32, matrix: Matrix) -> Result<Vec<Item>, Error> {
        match self.step(id) {
            Step::Group { elements, xform, clip } => {
                let next = mul(matrix, self.xform(xform));
                if clip {
                    self.clip_source(elements, next)
                } else {
                    let kids = self.children(elements, next)?;
                    // An empty group is still a group. FreeHand stores some with a child list
                    // whose count is zero; dropping them flattened the layer.
                    Ok(vec![Item::Group(kids)])
                }
            }
            Step::Composite { style, elements } => Ok(self.compound(style, elements, matrix)?.into_iter().collect()),
            Step::Path { style, closed, even_odd } => Ok(self.path_item(id, style, closed, even_odd, matrix)?.into_iter().collect()),
            Step::Shape(shape) => Ok(self.shape_item(&shape, matrix)?.into_iter().collect()),
            Step::Symbol { class, matrix: local } => self.symbol(class, local, matrix),
            Step::Blend { lists: [objects, first, last], steps } => {
                let objects = self.objects(objects);
                self.spend_work(objects.len())?;
                self.blends = self.blends.saturating_add(1);
                let (blends, added) = (self.blends, self.added);
                let mut ends = [Vec::new(), Vec::new()];
                let mut between = Vec::new();
                // Whether an end went to the page as text, out of a perspective envelope.
                let mut moved = [false; 2];
                // Whether an end lost a part and kept another one. The parts that are left could
                // match the wrong parts of the other end.
                let mut partial = false;
                for (i, &id) in objects.iter().enumerate() {
                    let (texts, lost) = (self.page_text.len(), self.lost);
                    let items = self.one(id, matrix)?;
                    let end = match i {
                        0 => 0,
                        _ if i + 1 == objects.len() => 1,
                        _ => {
                            between.extend(items);
                            continue;
                        }
                    };
                    partial |= self.lost != lost && has_art(&items);
                    ends[end] = items;
                    // Text that a tile leaves out does not get to the page.
                    moved[end] = self.corner.is_some() && self.page_text.len() > texts;
                }
                // The other lists repeat the paths of the objects at the two ends. They stand in
                // for an end that was left out.
                for ((end, paths), moved) in ends.iter_mut().zip([first, last]).zip(moved) {
                    if moved || has_art(end) {
                        continue;
                    }
                    let lost = self.lost;
                    let stand_in = self.children(paths, matrix)?;
                    if has_art(&stand_in) {
                        partial |= self.lost != lost;
                        *end = stand_in;
                    }
                }
                let [mut out, last] = ends;
                // The files that were checked blend two objects made of the same parts. How the steps
                // of other blends are made is not known. A blend left without its steps looks like plain
                // objects here, so blends inside this one are counted.
                let nested = self.blends != blends;
                // Envelopes in the two objects cut their curves apart, so the corners no longer pair up.
                let uneven = self.added != added;
                let whole = objects.len() == 2 && !nested && !uneven && !partial && has_art(&out);
                let size = if whole { step_size(&out, &last) } else { None };
                match steps.zip(size) {
                    Some((steps, size)) => {
                        if self.spend_steps(steps, size) {
                            return Ok(vec![Item::Blend { ends: Box::new([one_item(out), one_item(last)]), steps }]);
                        }
                        self.note("blends past the safety limit were drawn without their steps");
                    }
                    None => self.note("blends were drawn without their steps"),
                }
                out.extend(between);
                out.extend(last);
                Ok(out)
            }
            Step::Text(text) => {
                self.texts += 1;
                // Text in a shape could name the shape again.
                if self.in_shape {
                    return Ok(Vec::new());
                }
                Ok(self.text_item(id, text, matrix)?.into_iter().collect())
            }
            Step::Image(image) => Ok(self.image_item(image, matrix)?.into_iter().collect()),
            Step::Perspective(envelope) => Ok(self.perspective(envelope, matrix)),
            Step::Movie => {
                self.left_out("placed Flash movies were left out");
                Ok(Vec::new())
            }
            Step::Guides => {
                self.note("guide objects were left out");
                Ok(Vec::new())
            }
            Step::Other(label) => {
                self.left_out(&format!("unsupported objects ({label}) were left out"));
                Ok(Vec::new())
            }
            Step::Missing => {
                // The file names an object it does not hold. The blend or envelope around it warns.
                self.lost += 1;
                Ok(Vec::new())
            }
        }
    }

    fn step(&self, id: u32) -> Step<'a> {
        match self.raw.get(id) {
            Some(Rec::Group { style, elements, xform, clip, .. }) => {
                let _ = style;
                Step::Group { elements: *elements, xform: *xform, clip: *clip }
            }
            Some(Rec::Composite { style, elements, .. }) => Step::Composite { style: *style, elements: *elements },
            Some(Rec::Path { style, closed, even_odd, .. }) => Step::Path { style: *style, closed: *closed, even_odd: *even_odd },
            Some(Rec::Shape(shape)) => Step::Shape(shape.clone()),
            Some(Rec::SymbolInstance { class, matrix }) => Step::Symbol { class: *class, matrix: *matrix },
            Some(Rec::Blend { lists, steps }) => Step::Blend { lists: *lists, steps: *steps },
            Some(Rec::Text(text)) => Step::Text(text),
            Some(Rec::Image(image)) => Step::Image(*image),
            Some(Rec::Perspective(envelope)) => Step::Perspective(*envelope),
            Some(Rec::Movie) => Step::Movie,
            Some(_) if self.raw.name(id) == "Guides" => Step::Guides,
            Some(_) => {
                let n = self.raw.name(id);
                Step::Other(if n.is_empty() { "unknown".into() } else { n.to_string() })
            }
            None => Step::Missing,
        }
    }

    /// The art of a perspective envelope, drawn so that the corners of its box are at the corners of
    /// the envelope. Art past a limit is left out with its text, and the rest of the drawing is still read.
    fn perspective(&mut self, envelope: PerspectiveRec, matrix: Matrix) -> Vec<Item> {
        let outermost = self.envelopes == 0;
        let texts = self.page_text.len();
        if outermost {
            self.swap_envelope_room();
        }
        self.envelopes += 1;
        self.holders += 1;
        let items = self.in_perspective(envelope, matrix);
        self.holders -= 1;
        self.envelopes -= 1;
        if outermost {
            self.swap_envelope_room();
        }
        let mut items = items.unwrap_or_else(|_| {
            self.page_text.truncate(texts);
            self.left_out(ENVELOPE_PAST_LIMIT);
            Vec::new()
        });
        items.extend(self.placed_page_text());
        items
    }

    /// Change between what the art in perspective envelopes may spend and what the other art may.
    fn swap_envelope_room(&mut self) {
        let [budget, geometry, attribute_bytes] = &mut self.envelope_room;
        std::mem::swap(&mut self.budget, budget);
        std::mem::swap(&mut self.geometry, geometry);
        std::mem::swap(&mut self.attribute_bytes, attribute_bytes);
    }

    /// The text that goes to the page now, with a warning for each one. There is none inside an
    /// envelope, a content fill or a tile.
    fn placed_page_text(&mut self) -> Vec<Item> {
        if self.holders > 0 || self.corner.is_none() {
            return Vec::new();
        }
        let texts = std::mem::take(&mut self.page_text);
        for _ in 0..text_count(&texts) {
            self.note_text(PATHLESS_TEXT);
        }
        texts
    }

    fn in_perspective(&mut self, envelope: PerspectiveRec, matrix: Matrix) -> Result<Vec<Item>, Error> {
        // The art is read on its own first, with y down, because its box is needed to place it.
        let down = [1.0, 0.0, 0.0, 0.0, -1.0, 0.0];
        let (lost, texts) = (self.lost, self.page_text.len());
        let base = self.base;
        self.base = (base == Some(matrix)).then_some(down);
        let items = self.one(envelope.art, down);
        self.base = base;
        let items = items?;
        let placed = self.page_text.split_off(texts);
        // The clipping paths around text that goes to the page are drawn in perspective, so they are art too.
        if !has_art(&items) && !placed.iter().any(|item| matches!(item, Item::ClipGroup { .. })) {
            self.page_text.extend(placed);
            self.left_out("perspective envelopes without art were left out");
            return Ok(Vec::new());
        }
        let Some(room) = self.projected.checked_sub(art_size(&items).saturating_add(art_size(&placed))) else {
            return Err(ENVELOPE_PAST_LIMIT.into());
        };
        self.projected = room;
        let to = envelope.corners.map(|corners| corners.map(|corner| apply(matrix, corner)));
        let projection = to.and_then(|to| Projection::new(art_box(&items)?, to));
        if projection.is_some() && (self.lost != lost || has_unsized_text(&items)) {
            self.note("perspective envelopes were fitted without art that was left out or text without a size, so the art can be too large");
        }
        let map = projection.unwrap_or_else(|| {
            self.note("art was drawn without its perspective, because its envelope could not be used");
            Projection::flat(mul(matrix, down))
        });
        // A style that cannot be read within the limits gives the warning too. The art is already read.
        if !matches!(self.styles(envelope.style), Ok((0, 0, 0))) {
            self.note("the fill or stroke of a perspective envelope was left out");
        }
        if !envelope.plain {
            self.note("perspective envelopes with bent sides were drawn from their four corners");
        }
        let halvings = self.halvings;
        let mut bend = Bend::new(&map, &mut self.halvings, &mut self.step_art, &mut self.room);
        let items = bend.items(items);
        let placed = bend.clips_of(placed);
        let (notes, lost) = (bend.notes, bend.lost);
        self.room.check()?;
        self.page_text.extend(placed);
        self.lost += lost;
        self.added += halvings - self.halvings;
        for note in notes {
            if note == SLANTED_TEXT {
                self.note_text(note);
            } else {
                self.note(note);
            }
        }
        Ok(items)
    }

    fn clip_source(&mut self, list: u32, matrix: Matrix) -> Result<Vec<Item>, Error> {
        let ids = self.objects(list);
        self.spend_work(ids.len())?;
        let Some((&first, rest)) = ids.split_first() else { return Ok(vec![Item::Group(Vec::new())]) };
        let was_mask = self.mask_only;
        let texts = self.page_text.len();
        self.mask_only = true;
        let mask = self.one(first, matrix);
        self.mask_only = was_mask;
        // A mask that holds text cannot be imported. Its text is not drawn, so it does not go to the
        // page either.
        let has_text = self.page_text.len() > texts;
        self.page_text.truncate(texts);
        let mut mask = mask?;
        let mut children = Vec::new();
        for &id in rest {
            children.extend(self.one(id, matrix)?);
        }
        if !has_text && let [Item::Path(clip) | Item::Compound(clip)] = mask.as_slice() {
            if self.corner.is_some() && self.page_text.len() > texts {
                // Text that goes to the page from in here is still clipped, so it takes a copy of the
                // clipping path with it. A tile leaves the text out, so there the path is not copied.
                self.charge_geometry(path_segments(clip))?;
                let clip = Path { subpaths: clip.subpaths.clone(), even_odd: clip.even_odd, fill: Fill::None, stroke: None };
                let children = self.page_text.split_off(texts);
                self.page_text.push(Item::ClipGroup { clip, children });
            }
            mask.extend(children);
            Ok(self.clip(mask))
        } else {
            self.left_out("a clipping mask could not be imported");
            Ok(vec![Item::Group(children)])
        }
    }

    /// A mask with nothing inside but empty groups is a plain path or compound path.
    fn clip(&mut self, mut kids: Vec<Item>) -> Vec<Item> {
        if !matches!(kids.first(), Some(Item::Path(_) | Item::Compound(_))) {
            return vec![Item::Group(kids)];
        }
        if !kids.get(1..).is_some_and(has_art) {
            kids.truncate(1);
            return kids;
        }
        let (Item::Path(clip) | Item::Compound(clip)) = kids.remove(0) else { return Vec::new() };
        vec![Item::ClipGroup { clip, children: kids }]
    }

    /// Add the paths of a compound path to `out`, with those of the compound paths inside it.
    /// Returns the style they are painted with: that of its first path with one, else its own
    /// `style`, else that of the first compound path inside it with one.
    fn compound_paths(&mut self, style: u32, list: u32, out: &mut Vec<u32>) -> Result<u32, Error> {
        let ids = self.objects(list);
        self.spend_work(ids.len())?;
        let (mut direct, mut nested) = (0, 0);
        for &id in ids {
            match self.raw.get(id) {
                Some(Rec::Path { style, .. }) => {
                    out.push(id);
                    if direct == 0 {
                        direct = *style;
                    }
                }
                Some(Rec::Composite { .. }) if self.cut_off(id) => {}
                Some(Rec::Composite { style, elements }) => {
                    self.enter(id);
                    let inner = self.compound_paths(*style, *elements, out);
                    self.stack.pop();
                    let inner = inner?;
                    if nested == 0 {
                        nested = inner;
                    }
                }
                _ => self.left_out("a compound path contained something other than a path"),
            }
        }
        Ok([direct, style, nested].into_iter().find(|&id| id != 0).unwrap_or(0))
    }

    fn compound(&mut self, style: u32, list: u32, matrix: Matrix) -> Result<Option<Item>, Error> {
        let mut paths = Vec::new();
        let paint_style = self.compound_paths(style, list, &mut paths)?;
        let mut subpaths = Vec::new();
        let mut even = false;
        for id in paths {
            let Some(Rec::Path { closed, even_odd, nodes, .. }) = self.raw.get(id) else { continue };
            let (closed, even_odd, segs) = (*closed, *even_odd, segment_count(nodes.len(), *closed));
            even |= even_odd;
            self.charge_geometry(segs)?;
            match self.with_segments(subpath(nodes, closed)?) {
                Some(sub) => {
                    let used = sub.cubics.len();
                    if used > segs {
                        return Err("the FreeHand file claims more path geometry than can be read".into());
                    }
                    self.refund_geometry(segs - used);
                    subpaths.push(sub);
                }
                None => {
                    self.refund_geometry(segs);
                    self.skip_empty();
                }
            }
        }
        if subpaths.is_empty() {
            return Ok(None);
        }
        let (path, contents) = self.paint(paint_style, matrix, matrix, subpaths, even)?;
        Ok(Some(self.with_content(path, true, contents, matrix)?))
    }

    /// `sub`, unless it is a closed path of one point, which draws nothing. A clipping path like that
    /// stays, because it hides the art it clips.
    fn with_segments(&self, sub: Option<Subpath>) -> Option<Subpath> {
        sub.filter(|sub| self.mask_only || !sub.cubics.is_empty())
    }

    fn path_item(&mut self, id: u32, style: u32, closed: bool, even_odd: bool, matrix: Matrix) -> Result<Option<Item>, Error> {
        let segs = match self.raw.get(id) {
            Some(Rec::Path { nodes, .. }) => segment_count(nodes.len(), closed),
            _ => return Ok(None),
        };
        // The node count is known and the segment budget is spent before the cubic vector exists.
        self.charge_geometry(segs)?;
        let built = match self.raw.get(id) {
            Some(Rec::Path { nodes, .. }) => subpath(nodes, closed)?,
            _ => None,
        };
        let Some(sub) = self.with_segments(built) else {
            self.refund_geometry(segs);
            self.skip_empty();
            return Ok(None);
        };
        let used = sub.cubics.len();
        if used > segs {
            return Err("the FreeHand file claims more path geometry than can be read".into());
        }
        self.refund_geometry(segs - used);
        let (path, contents) = self.paint(style, matrix, matrix, vec![sub], even_odd)?;
        Ok(Some(self.with_content(path, false, contents, matrix)?))
    }

    fn shape_item(&mut self, shape: &ShapeRec, matrix: Matrix) -> Result<Option<Item>, Error> {
        // Rectangles, ovals and polygons allocate a bounded point list (a polygon is at most 720).
        // Charge that upper bound before building it. Repeated visits of one shape still add up.
        let Some(bound) = shape_segment_bound(shape) else {
            self.skip_empty();
            return Ok(None);
        };
        self.charge_geometry(bound)?;
        let built = match shape {
            ShapeRec::Rect { style, xform, b, rx, ry, .. } => rect_sub(*b, *rx, *ry).map(|sub| (*style, self.xform(*xform), sub, false)),
            ShapeRec::Oval { style, xform, b, arc, .. } => oval_sub(*b, *arc).map(|sub| (*style, self.xform(*xform), sub, false)),
            ShapeRec::Poly { style, xform, n, even_odd, cx, cy, r1, r2, a1, a2, .. } => {
                poly_sub(*n, *cx, *cy, *r1, *r2, *a1, *a2).map(|sub| (*style, self.xform(*xform), sub, *even_odd))
            }
        };
        let Some((style, local, sub, even_odd)) = built else {
            self.refund_geometry(bound);
            self.skip_empty();
            return Ok(None);
        };
        let m = mul(matrix, local);
        if !std::iter::once(&sub.start).chain(sub.cubics.iter().flatten()).all(|p| finite_pt(apply(m, *p))) {
            self.refund_geometry(bound);
            self.left_out("non-finite shape coordinates were left out");
            return Ok(None);
        }
        let used = sub.cubics.len();
        if used > bound {
            return Err("the FreeHand file claims more path geometry than can be read".into());
        }
        self.refund_geometry(bound - used);
        if used == 0 {
            self.skip_empty();
            return Ok(None);
        }
        let (path, contents) = self.paint(style, m, matrix, vec![sub], even_odd)?;
        Ok(Some(self.with_content(path, false, contents, matrix)?))
    }

    /// A non-zero `contents` id is artwork pasted inside the shape. The shape clips that art and
    /// keeps its own fill under it and its own stroke over it. Art that does not resolve, or is inside
    /// a mask, is left out with a warning.
    fn with_content(&mut self, path: Path, compound: bool, content: u32, matrix: Matrix) -> Result<Item, Error> {
        let plain = |path: Path| if compound { Item::Compound(path) } else { Item::Path(path) };
        if self.mask_only || content == 0 {
            if content != 0 {
                self.note("content fills were left unfilled");
            }
            return Ok(plain(path));
        }
        let before = (self.lost, self.blends, self.added);
        let texts = self.page_text.len();
        // Text that goes to the page is no part of the fill.
        self.holders += 1;
        let art = self.one(content, matrix);
        self.holders -= 1;
        let art = art?;
        if !has_art(&art) {
            // Only the fill is missing. The shape itself is whole, and what the fill held does not
            // count. Its text does not go to the page. The work it took stays spent.
            (self.lost, self.blends, self.added) = before;
            self.page_text.truncate(texts);
            self.note("content fills were left unfilled");
            return Ok(plain(path));
        }
        // Text in `page_text` has left the fill, so the shape does not clip it. Clip groups in the fill do.
        let mut parts = vec![Item::ClipGroup { clip: path, children: art }];
        parts.extend(self.placed_page_text());
        Ok(one_item(parts))
    }

    fn symbol(&mut self, class: u32, local: Matrix, matrix: Matrix) -> Result<Vec<Item>, Error> {
        let Some(Rec::SymbolClass { group }) = self.raw.get(class) else {
            self.left_out("a symbol instance had no art");
            return Ok(Vec::new());
        };
        let group = *group;
        let local = sane(local, self);
        self.one(group, mul(matrix, local))
    }

    /// A placed image, or a warning that says why it was left out.
    fn image_item(&mut self, image: ImageRec, matrix: Matrix) -> Result<Option<Item>, Error> {
        let m = mul(matrix, self.xform(image.xform));
        let [left, bottom, width, height] = image.b;
        let origin = apply(m, [left, bottom + height]);
        let right = [m[0] * width, m[3] * width];
        let down = [-m[1] * height, -m[4] * height];
        // The cross product is the area of the drawn parallelogram.
        let area = (right[0] * down[1] - right[1] * down[0]).abs();
        let finite = origin.iter().chain(&right).chain(&down).all(|v| v.is_finite());
        if !finite || width <= 0.0 || height <= 0.0 || area <= 0.0 {
            self.left_out("placed images without a size were left out");
            return Ok(None);
        }
        let file = if image.data == 0 { self.linked_file(image.link) } else { self.image_file(image.data).map(ImageFile::Stored) };
        let file = match file {
            Ok(file) => file,
            Err(why) => {
                self.left_out(why);
                return Ok(None);
            }
        };
        let (fill, ..) = self.styles(image.style)?;
        let color = match self.raw.get(fill) {
            Some(Rec::Fill(FillRec::Solid(color))) => self.rgba(*color, 0),
            _ => None,
        };
        Ok(Some(Item::Image(Image { origin, right, down, size: [width, height], color, transparent: image.transparent, file })))
    }

    /// The file outside the drawing that record `id` names. Its name and path are spent from the text
    /// budget before they are copied, for each image that shows it.
    fn linked_file(&mut self, id: u32) -> Result<ImageFile, &'static str> {
        let found = match self.links.get(&id) {
            Some(found) => *found,
            None => {
                let found = self.link_parts(id);
                self.links.insert(id, found);
                found
            }
        };
        let (name, path) = found.ok_or("placed images that name no file were left out")?;
        if !self.spend_text(name.len().saturating_add(path.map_or(0, str::len))) {
            return Err("placed images past the safety limit were left out");
        }
        Ok(ImageFile::Linked(LinkedFile { name: name.to_string(), path: path.map(str::to_string) }))
    }

    /// The file name and the stored path in the linked file record `id`, or `None` without a name.
    fn link_parts(&mut self, id: u32) -> Option<(&'a str, Option<&'a str>)> {
        let Some(Rec::LinkedFile { name, path }) = self.raw.get(id) else { return None };
        let name = self.link_name(*name)?;
        Some((name, path.as_deref().filter(|path| file_name(path).eq_ignore_ascii_case(name))))
    }

    /// The file name in text record `id`, with no folder, so that it cannot lead out of a folder it
    /// is looked for in. A text is looked through once, however many links name it.
    fn link_name(&mut self, id: u32) -> Option<&'a str> {
        let raw = self.raw;
        *self.link_names.entry(id).or_insert_with(|| {
            let Some(Rec::Str(text)) = raw.get(id) else { return None };
            let name = file_name(text);
            let usable = !name.is_empty() && name != "." && name != ".." && !name.chars().any(char::is_control);
            usable.then_some(name)
        })
    }

    /// The image file `list` holds, joined from its pieces once however often it is drawn.
    fn image_file(&mut self, list: u32) -> Result<Arc<Vec<u8>>, &'static str> {
        if let Some(found) = self.images.get(&list) {
            return found.clone();
        }
        let found = self.join_pieces(list);
        self.images.insert(list, found.clone());
        found
    }

    fn join_pieces(&mut self, list: u32) -> Result<Arc<Vec<u8>>, &'static str> {
        let raw = self.raw;
        let Some(Rec::DataList(ids)) = raw.get(list) else {
            return Err("placed images with missing data were left out");
        };
        let pieces: Option<Vec<&[u8]>> = ids
            .iter()
            .map(|&id| match raw.get(id) {
                Some(Rec::Data(piece)) => Some(piece.bytes()),
                _ => None,
            })
            .collect();
        let Some(pieces) = pieces.filter(|pieces| pieces.iter().any(|piece| !piece.is_empty())) else {
            return Err("placed images with missing data were left out");
        };
        let size = pieces.iter().fold(0usize, |sum, piece| sum.saturating_add(piece.len()));
        if let Some(file) = self.joined_before(&pieces, size) {
            return Ok(file);
        }
        let mut joined = Vec::new();
        if size > self.image_budget || self.room.take(size as u64).is_err() || joined.try_reserve_exact(size).is_err() {
            return Err("placed images past the safety limit were left out");
        }
        self.image_budget -= size;
        for piece in pieces {
            joined.extend_from_slice(piece);
        }
        // The file keeps the buffer reserved above. An `Arc<[u8]>` would copy it with an allocation
        // that aborts when memory runs out.
        let file = Arc::new(joined);
        self.files.entry(size).or_default().push(Arc::clone(&file));
        Ok(file)
    }

    /// The file already joined from another list with the same bytes. FreeHand can store a picture
    /// again for each place that shows it.
    fn joined_before(&mut self, pieces: &[&[u8]], size: usize) -> Option<Arc<Vec<u8>>> {
        // A comparison costs this much besides its bytes.
        const STEP: usize = 64;
        for file in self.files.get(&size)? {
            let mut rest = &file[..];
            let mut same = true;
            for piece in pieces {
                self.compare_budget = self.compare_budget.checked_sub(piece.len().saturating_add(STEP))?;
                match rest.split_at_checked(piece.len()) {
                    Some((head, tail)) if head == *piece => rest = tail,
                    _ => {
                        same = false;
                        break;
                    }
                }
            }
            if same {
                return Some(Arc::clone(file));
            }
        }
        None
    }

    fn text_item(&mut self, id: u32, text: &TextRec, matrix: Matrix) -> Result<Option<Item>, Error> {
        let m = mul(matrix, self.xform(text.xform));
        let on_path = self.raw.name(id) == "TFOnPath";
        if on_path {
            if let Some(line) = self.text_line(text)? {
                return self.text_along(text, m, line);
            }
            if prop_num(&text.props, 0x134C).or_else(|| prop_num(&text.props, 0x13DC)).is_none() {
                return self.unplaced_text(text);
            }
        }
        let frame = *self.frames.entry(id).or_insert_with(|| Frame::of(&text.props));
        let origin = apply(m, frame.corner);
        let axes = text_axes(m);
        if !origin.iter().chain(axes.iter()).all(|v| v.is_finite()) {
            self.left_out("non-finite text coordinates were left out");
            return Ok(None);
        }
        let runs = self.runs(text.text, text.attrs)?;
        if runs.iter().all(|r| r.text.is_empty()) {
            self.skip_empty();
            return Ok(None);
        }
        let [width, height] = frame.size;
        // Reading the text again here costs no more than `runs` has charged for it.
        let raw = self.raw;
        let baseline = *self.baselines.entry(id).or_insert_with(|| frame.baseline(raw, text.text, &text.props));
        let one_line = !on_path && !runs.iter().any(|run| run.text.contains('\n'));
        let baseline =
            baseline.filter(|start| one_line && finite_pt(apply(m, *start))).map(|start| [start[0] - frame.corner[0], frame.corner[1] - start[1]]);
        if on_path {
            self.note_text("text whose path could not be read was placed at its stored frame");
        }
        // Glyph and frame coordinates run downwards from the FreeHand box top.
        Ok(Some(Item::Text(Text { x: origin[0], y: origin[1], width, height, axes, runs, path: None, baseline })))
    }

    /// The path a `TFOnPath` record names, in the record's own coordinates. `None` when the id is
    /// missing, names something other than a path, or names a path with no length. Every visit
    /// keeps its geometry charge, because each one builds the path again even when no text uses it.
    fn text_line(&mut self, text: &TextRec) -> Result<Option<Subpath>, Error> {
        let raw = self.raw;
        let Some(Rec::Path { closed, nodes, .. }) = prop_ref(&text.props, 0x13D1).and_then(|id| raw.get(id)) else { return Ok(None) };
        self.charge_geometry(segment_count(nodes.len(), *closed))?;
        Ok(subpath(nodes, *closed)?.filter(|sub| sub.cubics.iter().flatten().any(|p| *p != sub.start)))
    }

    /// Text along `line`. The letters stand on the left of the path's direction in FreeHand's y-up
    /// space, and flipping the path with them keeps them on that side.
    fn text_along(&mut self, text: &TextRec, m: Matrix, mut line: Subpath) -> Result<Option<Item>, Error> {
        let start = line.start;
        let axes = text_axes(m);
        let placed = std::iter::once(&start).chain(line.cubics.iter().flatten()).all(|p| finite_pt(apply(m, *p)));
        if !(placed && axes.iter().all(|v| v.is_finite())) {
            self.left_out("non-finite text coordinates were left out");
            return Ok(None);
        }
        let mut runs = self.runs(text.text, text.attrs)?;
        let joined = join_lines(&mut runs);
        if runs.is_empty() {
            self.skip_empty();
            return Ok(None);
        }
        self.note_text(
            "text on a path was laid out again from the start of its path, without its stored letter positions, and letters past the end of the path are hidden",
        );
        if joined {
            self.note_text("text on a path with more than one line was joined into one line");
        }
        line.start = [0.0, 0.0];
        for p in line.cubics.iter_mut().flatten() {
            *p = [p[0] - start[0], start[1] - p[1]];
        }
        let [x, y] = apply(m, start);
        Ok(Some(Item::Text(Text { x, y, width: 0.0, height: 0.0, axes, runs, path: Some(line), baseline: None })))
    }

    /// Text that has lost its path, upright with its first line at the top left of the first page.
    fn unplaced_text(&mut self, text: &TextRec) -> Result<Option<Item>, Error> {
        let runs = self.runs(text.text, text.attrs)?;
        if runs.iter().all(|r| r.text.is_empty()) {
            self.skip_empty();
            return Ok(None);
        }
        let size = runs.iter().map(|r| r.size).fold(0.0, f64::max);
        let [x, y] = self.corner.unwrap_or_default();
        let axes = [1.0, 0.0, 0.0, 1.0];
        let item = Item::Text(Text { x, y: y + size, width: 0.0, height: 0.0, axes, runs, path: None, baseline: None });
        if self.holders > 0 || self.corner.is_none() {
            // An envelope would move the text off this place, and a content fill would hide it. The
            // outermost one adds it to the page with its warning, unless the art that holds it is not
            // drawn. A tile has no such place, and leaves the text out with a warning of its own.
            self.page_text.push(item);
            self.lost += 1;
            return Ok(None);
        }
        self.note_text(PATHLESS_TEXT);
        Ok(Some(item))
    }

    fn runs(&mut self, story: u32, defaults: u32) -> Result<Vec<TextRun>, Error> {
        let Some(Rec::Story { paras }) = self.raw.get(story) else { return Ok(Vec::new()) };
        let mut out: Vec<TextRun> = Vec::new();
        for (i, &para) in paras.iter().enumerate() {
            if !self.spend_text(size_of::<u32>() + usize::from(i > 0)) {
                self.note_once("text expansion exceeded the safety limit");
                break;
            }
            if i > 0 {
                inline::end_with(&mut out, "\n");
            }
            let Some(Rec::Paragraph(p)) = self.raw.get(para) else { continue };
            let first_visible = out.is_empty();
            let block = self.raw.text(p.block);
            let complete = if p.runs.is_empty() {
                block.is_empty() || self.push_run(&mut out, defaults, block.len(), || normalize_text(block.chars()))?
            } else {
                self.styled_runs(&mut out, block, &p.runs, defaults)?
            };
            // Earlier empty paragraphs have no run to carry their separators.
            // Their newline bytes were already charged at the start of the loop.
            if first_visible && i > 0 && !out.is_empty() {
                inline::start_with(&mut out, &"\n".repeat(i));
            }
            if !complete {
                self.note_once("text expansion exceeded the safety limit");
                break;
            }
        }
        Ok(out)
    }

    fn styled_runs(&mut self, out: &mut Vec<TextRun>, block: &str, runs: &[(u16, u32)], defaults: u32) -> Result<bool, Error> {
        // UTF-16 offsets are measured in the original paragraph. Encode it only once,
        // and allow for both the copied run table and the stable sort's scratch space.
        let count = runs.len().saturating_add(1);
        let scratch = block.len().saturating_mul(size_of::<u16>()).saturating_add(count.saturating_mul(2 * size_of::<(u16, u32)>()));
        if !self.spend_text(scratch) {
            return Ok(false);
        }
        let units: Vec<u16> = block.encode_utf16().collect();
        // Before the first explicit style the column defaults apply. A real run
        // starting at zero supersedes this empty range in the stable sort.
        let mut ordered = Vec::with_capacity(count);
        ordered.push((0, defaults));
        ordered.extend_from_slice(runs);
        ordered.sort_by_key(|(start, _)| *start);
        let runs = ordered;
        for (i, &(start, style)) in runs.iter().enumerate() {
            let from = usize::from(start).min(units.len());
            let to = runs.get(i + 1).map_or(units.len(), |(s, _)| usize::from(*s).min(units.len()));
            let span = &units[from..to];
            if !span.is_empty() {
                let style = if style == 0 { defaults } else { style };
                // Each UTF-16 unit decodes to at most three UTF-8 bytes, including a
                // replacement for an unpaired surrogate at a run boundary.
                if !self.push_run(out, style, span.len().saturating_mul(3), || {
                    normalize_text(char::decode_utf16(span.iter().copied()).map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)))
                })? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn push_run(&mut self, out: &mut Vec<TextRun>, style: u32, text_bytes: usize, text: impl FnOnce() -> String) -> Result<bool, Error> {
        let (font, size, color) = self.text_style(style);
        if !self.spend_text(size_of::<TextRun>().saturating_add(font.len()).saturating_add(text_bytes)) {
            return Ok(false);
        }
        let mut run = TextRun { text: text(), font: font.to_owned(), size, color, shape: None };
        if run.text.contains(inline::MARK) {
            let text = std::mem::take(&mut run.text);
            return self.push_marked(out, style, &run, &text);
        }
        if !run.text.is_empty() {
            out.push(run);
        }
        Ok(true)
    }

    fn text_style(&mut self, style: u32) -> (&'a str, f64, Rgba) {
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        if let Some(&resolved) = self.text_styles.get(&style) {
            return resolved;
        }
        let Some(Rec::Props(props)) = self.raw.get(style) else { return ("Times", 12.0, black) };
        let mut font = prop_text(self.raw, props, 0x1739);
        let mut size = prop_num(props, 0x1734);
        if let Some(font_id) = prop_ref(props, 0x16C1)
            && let Some(Rec::Props(font_props)) = self.raw.get(font_id)
        {
            let (family, point_size) = *self.fonts.entry(font_id).or_insert_with(|| {
                let name = prop_text(self.raw, font_props, 0x0E11);
                let family = if name.is_empty() { prop_text(self.raw, font_props, 0x0E39) } else { name };
                (family, prop_num(font_props, 0x0E24))
            });
            if font.is_empty() {
                font = family;
            }
            size = size.or(point_size);
        }
        let resolved = (
            if font.is_empty() { "Times" } else { font },
            size.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(12.0),
            prop_ref(props, 0x16B9).and_then(|id| self.rgba(id, 0)).unwrap_or(black),
        );
        self.text_styles.insert(style, resolved);
        resolved
    }

    fn xform(&mut self, id: u32) -> Matrix {
        match self.raw.get(id) {
            Some(Rec::Xform(m)) => sane(*m, self),
            _ => IDENTITY,
        }
    }

    /// `subpaths` placed by `matrix` and painted with `style`, and the id of its content fill.
    /// `around` is `matrix` without the transform the shape has of its own.
    fn paint(&mut self, style: u32, matrix: Matrix, around: Matrix, mut subpaths: Vec<Subpath>, even_odd: bool) -> Result<(Path, u32), Error> {
        let (fill_id, stroke_id, contents) = self.styles(style)?;
        if let Some(Rec::Fill(FillRec::Linear { stops, .. } | FillRec::Radial { stops, .. })) = self.raw.get(fill_id) {
            let count = match self.raw.get(*stops) {
                Some(Rec::Stops(entries)) => entries.len().max(2),
                _ => 2,
            };
            self.charge_attributes(count.saturating_mul(size_of::<Stop>()))?;
        }
        if let Some(Rec::Stroke(stroke)) = self.raw.get(stroke_id)
            && let Some(Rec::Dashes(entries)) = self.raw.get(stroke.dashes)
        {
            self.charge_attributes(entries.len().saturating_mul(size_of::<f64>()))?;
        }
        // Resolve bounds-relative paint while the local outline is still available.
        let fill = match self.raw.get(fill_id) {
            Some(Rec::Fill(FillRec::Tile(rec))) => self.tile_fill(*rec, around, around != matrix)?,
            Some(Rec::Fill(fill)) => self.fill_of(fill, matrix, &subpaths),
            _ => Fill::None,
        };
        let mut stroke = self.stroke_of(stroke_id);
        if let Some(stroke) = &mut stroke {
            [stroke.start_arrow, stroke.end_arrow] = self.arrowheads(stroke_id, &subpaths);
        }
        for sub in &mut subpaths {
            sub.start = apply(matrix, sub.start);
            for p in sub.cubics.iter_mut().flatten() {
                *p = apply(matrix, *p);
            }
        }
        Ok((Path { subpaths, even_odd, fill, stroke }, contents))
    }

    fn styles(&mut self, style: u32) -> Result<(u32, u32, u32), Error> {
        if self.raw.get(style).is_none() {
            return Ok((0, 0, 0));
        }
        if let Some(&resolved) = self.styles.get(&style) {
            return Ok(resolved);
        }
        let mut chain = Vec::new();
        let mut id = style;
        while id != 0 && chain.len() < 32 && !chain.contains(&id) {
            chain.push(id);
            id = parent_of(self.raw, id);
        }
        chain.reverse();
        let mut fill = 0u32;
        let mut stroke = 0u32;
        let mut contents = 0u32;
        // Each style record is applied once per lookup. A second edge to the same record
        // (two holders of one nested graphic) must not walk it again.
        let mut seen = HashSet::new();
        for id in chain {
            self.apply_style_depth(id, &mut fill, &mut stroke, &mut contents, 0, &mut seen)?;
        }
        let resolved = (fill, stroke, contents);
        self.styles.insert(style, resolved);
        Ok(resolved)
    }

    fn apply_style_depth(
        &mut self,
        id: u32,
        fill: &mut u32,
        stroke: &mut u32,
        contents: &mut u32,
        depth: u8,
        seen: &mut HashSet<u32>,
    ) -> Result<(), Error> {
        if depth > 32 {
            self.note(CUT_OFF);
            return Ok(());
        }
        if !seen.insert(id) {
            return Ok(());
        }
        // Nested and inherited styles can also be shared by many distinct roots.
        self.spend_work(1)?;
        let picked = self.peek_style(id);
        if let Some(attrs) = picked.attrs {
            self.attributes(attrs, fill, stroke, contents, depth, seen)?;
        }
        if let Some(v) = picked.fill {
            *fill = v;
        }
        if let Some(v) = picked.stroke {
            *stroke = v;
        }
        if let Some(v) = picked.contents
            && v != 0
        {
            *contents = v;
        }
        if let Some(style) = picked.filter {
            self.note("filters on styles were left off");
            self.apply_style_depth(style, fill, stroke, contents, depth + 1, seen)?;
        }
        Ok(())
    }

    /// Fill, stroke and content-fill ids on one style record. Read while the record is borrowed,
    /// then applied after the borrow ends.
    fn peek_style(&mut self, id: u32) -> StylePick {
        if let Some(&picked) = self.style_parts.get(&id) {
            return picked;
        }
        let mut picked = StylePick::default();
        match self.raw.get(id) {
            Some(Rec::Pairs { pairs, .. }) => self.scan_pairs(pairs, &mut picked),
            Some(Rec::Graphic { attrs, pairs, .. }) => {
                picked.attrs = Some(*attrs);
                self.scan_pairs(pairs, &mut picked);
            }
            Some(Rec::FilterStyle { style }) => picked.filter = Some(*style),
            _ => {}
        }
        self.style_parts.insert(id, picked);
        picked
    }

    fn scan_pairs(&self, pairs: &[(u32, u32)], picked: &mut StylePick) {
        for (name, value) in pairs {
            match self.raw.property_name(*name) {
                "fill" => picked.fill = Some(*value),
                "stroke" => picked.stroke = Some(*value),
                "contents" if *value != 0 => picked.contents = Some(*value),
                _ => {}
            }
        }
    }

    fn attributes(
        &mut self,
        list: u32,
        fill: &mut u32,
        stroke: &mut u32,
        contents: &mut u32,
        depth: u8,
        seen: &mut HashSet<u32>,
    ) -> Result<(), Error> {
        if depth > 32 {
            self.note(CUT_OFF);
            return Ok(());
        }
        let ids = self.list(list);
        self.spend_work(ids.len())?;
        for &id in ids {
            let Some(value) = holder_value(self.raw, id, 0) else { continue };
            match self.raw.get(value) {
                Some(Rec::Fill(_)) => *fill = value,
                Some(Rec::Stroke(_)) => *stroke = value,
                Some(Rec::Graphic { .. } | Rec::Pairs { .. } | Rec::FilterStyle { .. }) => {
                    self.apply_style_depth(value, fill, stroke, contents, depth + 1, seen)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Any fill but a tile, which [`Self::tile_fill`] makes.
    fn fill_of(&mut self, fill: &FillRec, matrix: Matrix, subpaths: &[Subpath]) -> Fill {
        match fill {
            FillRec::Tile(_) => Fill::None,
            FillRec::Solid(c) => self.rgba(*c, 0).map(Fill::Solid).unwrap_or(Fill::None),
            FillRec::PostScript(c) => {
                self.note("PostScript paints were drawn as a solid colour");
                self.rgba(*c, 0).map(Fill::Solid).unwrap_or(Fill::None)
            }
            FillRec::Pattern(c) => {
                self.note("pattern fills were drawn as their solid colour");
                self.rgba(*c, 0).map(Fill::Solid).unwrap_or(Fill::None)
            }
            FillRec::Custom { color, .. } => {
                self.note("procedure paints were drawn as a solid colour");
                self.rgba(*color, 0).map(Fill::Solid).unwrap_or(Fill::None)
            }
            FillRec::Lens { color, value, mode } => self.lens(*color, *value, *mode),
            FillRec::Linear { c1, c2, angle, stops, note } => {
                self.grad_note(*note, false);
                let stops = self.stops(*stops, *c1, *c2);
                if stops.is_empty() {
                    return Fill::None;
                }
                let Some((start, end)) = linear_placement(*angle, matrix, subpaths) else { return Fill::None };
                Fill::Linear { angle: gradient_angle(end - start), start: [start.x, start.y], end: [end.x, end.y], stops }
            }
            FillRec::Radial { c1, c2, cx, cy, stops, note } => {
                self.grad_note(*note, true);
                let mut stops = self.stops(*stops, *c1, *c2);
                if stops.is_empty() {
                    return Fill::None;
                }
                if *note == GradNote::Contour {
                    // The file lists a contour's stops from the outline inward, and a radial
                    // gradient starts at its center.
                    stops.reverse();
                    for stop in &mut stops {
                        stop.offset = 1.0 - stop.offset;
                    }
                }
                let [cx, cy] = gradient_centre(*cx, *cy, matrix, subpaths);
                Fill::Radial { cx, cy, stops }
            }
        }
    }

    fn grad_note(&mut self, note: GradNote, radial: bool) {
        match note {
            GradNote::None => {}
            GradNote::Tapered => self.note("tapered gradients were drawn as linear gradients"),
            GradNote::Cone => self.note("conic gradients were drawn as linear gradients"),
            GradNote::Contour if radial => self.note("contour gradients were drawn as radial gradients"),
            GradNote::Contour => self.note("contour gradients were drawn as linear gradients"),
        }
    }

    fn lens(&mut self, color: u32, value: f64, mode: u8) -> Fill {
        self.note("lens fills were approximated");
        let pct = if value.is_finite() { (value / 100.0).clamp(0.0, 1.0) } else { 0.0 };
        let ink = self.rgba(color, 0).unwrap_or(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
        let rgba = match mode {
            0 => Rgba { a: (1.0 - pct).clamp(0.0, 1.0), ..ink },
            1 | 4 => return Fill::None,
            2 => Rgba { r: 1.0, g: 1.0, b: 1.0, a: pct },
            3 => Rgba { r: 0.0, g: 0.0, b: 0.0, a: pct },
            _ => {
                let y = 0.3 * ink.r + 0.59 * ink.g + 0.11 * ink.b;
                Rgba { r: y, g: y, b: y, a: 1.0 }
            }
        };
        Fill::Solid(rgba)
    }

    fn stops(&mut self, id: u32, c1: u32, c2: u32) -> Vec<Stop> {
        if let Some(Rec::Stops(list)) = self.raw.get(id) {
            let mut out = Vec::new();
            for (color, pos) in list {
                if let Some(color) = self.rgba(*color, 0)
                    && pos.is_finite()
                {
                    out.push(Stop { offset: pos.clamp(0.0, 1.0), color });
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        let mut out = Vec::new();
        if let Some(color) = self.rgba(c1, 0) {
            out.push(Stop { offset: 0.0, color });
        }
        if let Some(color) = self.rgba(c2, 0) {
            out.push(Stop { offset: 1.0, color });
        }
        out
    }

    fn stroke_of(&mut self, id: u32) -> Option<Stroke> {
        let Rec::Stroke(stroke) = self.raw.get(id)? else {
            if let Some(Rec::Fill(FillRec::Custom { color, width })) = self.raw.get(id) {
                self.note("procedure paints were drawn as a solid colour");
                let color = self.rgba(*color, 0)?;
                return Some(Stroke { color, width: stroke_width(width.unwrap_or(1.0)), dash: Vec::new(), start_arrow: None, end_arrow: None });
            }
            return None;
        };
        let stroke = stroke.clone();
        self.stroke_rec(&stroke)
    }

    fn stroke_rec(&mut self, stroke: &StrokeRec) -> Option<Stroke> {
        if stroke.patterned {
            self.note("pattern strokes were drawn solid");
        }
        if stroke.postscript {
            self.note("PostScript paints were drawn as a solid colour");
        }
        let color = self.rgba(stroke.color, 0)?;
        let width = stroke_width(stroke.width);
        let dash = match self.raw.get(stroke.dashes) {
            Some(Rec::Dashes(v)) if v.len() >= 2 && v.iter().all(|n| n.is_finite() && *n >= 0.0) => v.clone(),
            _ => Vec::new(),
        };
        // The arrowheads depend on the path the stroke is on, so `paint` adds them.
        Some(Stroke { color, width, dash, start_arrow: None, end_arrow: None })
    }

    /// The arrowheads of stroke `id` on a path of `subpaths`: at the start of the first subpath and at
    /// the end of the last. A closed subpath has no ends, and one without a segment is not drawn.
    fn arrowheads(&mut self, id: u32, subpaths: &[Subpath]) -> [Option<Arc<Arrowhead>>; 2] {
        let Some(Rec::Stroke(stroke)) = self.raw.get(id) else { return [None, None] };
        let arrows = stroke.arrows;
        // A line without a width keeps its heads. They are not drawn on it, but the steps of a blend
        // that starts or ends there have a width and take them.
        if arrows == [0, 0] {
            return [None, None];
        }
        let drawn = || subpaths.iter().filter(|sub| !sub.cubics.is_empty());
        if drawn().nth(1).is_some() && drawn().any(|sub| !sub.closed) {
            self.note("a compound path has arrowheads only at the start of its first path and the end of its last");
        }
        let [start, end] = arrows;
        [(start, drawn().next()), (end, drawn().next_back())].map(|(id, sub)| sub.filter(|sub| !sub.closed).and_then(|_| self.arrowhead(id)))
    }

    /// The arrowhead in record `id`, or a warning that says why it was left off.
    fn arrowhead(&mut self, id: u32) -> Option<Arc<Arrowhead>> {
        if id == 0 {
            return None;
        }
        let raw = self.raw;
        let found = self.arrows.entry(id).or_insert_with(|| match raw.get(id) {
            Some(Rec::Arrow(arrow)) => Ok(arrow.head()?.map(Arc::new)),
            _ => Err("arrowheads whose art could not be read were left off"),
        });
        let head = match found.clone() {
            Ok(head) => head?,
            Err(why) => {
                self.note(why);
                return None;
            }
        };
        let Some(left) = self.arrow_geometry.checked_sub(head.outline.cubics.len()) else {
            self.note("arrowheads past the safety limit were left off");
            return None;
        };
        self.arrow_geometry = left;
        self.note("arrowheads were sized by the width of their line, and can be a little larger or smaller than in the drawing");
        Some(head)
    }

    fn rgba(&self, id: u32, depth: u8) -> Option<Rgba> {
        if depth > 8 {
            return None;
        }
        match self.raw.get(id)? {
            Rec::Color(ColorRec::Rgb(r, g, b)) => Some(rgba(*r, *g, *b, 1.0)),
            Rec::Color(ColorRec::Tint { base, tint }) => {
                let base = self.rgba(*base, depth + 1)?;
                let t = f64::from(*tint) / 65536.0;
                Some(rgba(base.r * t + (1.0 - t), base.g * t + (1.0 - t), base.b * t + (1.0 - t), 1.0))
            }
            Rec::Fill(FillRec::Solid(c) | FillRec::PostScript(c) | FillRec::Pattern(c)) => self.rgba(*c, depth + 1),
            _ => None,
        }
    }
}

fn normalize_text(chars: impl Iterator<Item = char>) -> String {
    chars
        .filter_map(|c| match c {
            '\u{000b}' => Some('\n'),
            '\t' => Some(c),
            '\u{0001}'..='\u{001f}' => None,
            _ => Some(c),
        })
        .collect()
}

/// Fit in FreeHand's y-up coordinates. The two end colours lie on lines perpendicular
/// to the local axis. After a shear or stretch the mapped axis need not be perpendicular.
fn linear_placement(fh_deg: f64, m: Matrix, subpaths: &[Subpath]) -> Option<(Point, Point)> {
    let bounds = outline_bounds(subpaths, Affine::IDENTITY)?;
    let (sin, cos) = fh_deg.to_radians().sin_cos();
    let span = bounds.width() * cos.abs() + bounds.height() * sin.abs();
    let local_start = bounds.center() - Vec2::new(cos, sin) * (span / 2.0);
    let start = Affine::new([m[0], m[3], m[1], m[4], m[2], m[5]]) * local_start;
    let map = |x, y| Vec2::new(m[0] * x + m[1] * y, m[3] * x + m[4] * y);
    let end = start + unslanted(map(cos, sin) * span, map(-sin, cos));
    (start.is_finite() && end.is_finite()).then_some((start, end))
}

/// The part of a gradient's mapped `axis` that is square to its mapped color bands, as in
/// `GradientGeom::transform`. If the band collapses to a point, the axis stays as it is.
pub(crate) fn unslanted(axis: Vec2, band: Vec2) -> Vec2 {
    let length = band.hypot();
    if length > 0.0 {
        let normal = Vec2::new(band.y, -band.x) / length;
        normal * axis.dot(normal)
    } else {
        axis
    }
}

/// The angle of a linear gradient along `axis`, in degrees, counterclockwise from the right.
pub(crate) fn gradient_angle(axis: Vec2) -> f64 {
    if axis == Vec2::ZERO { 0.0 } else { (-axis.y).atan2(axis.x).to_degrees() }
}

pub(crate) fn outline_bounds(subpaths: &[Subpath], transform: Affine) -> Option<Rect> {
    let point = |[x, y]: [f64; 2]| Point::new(x, y);
    let mut bounds: Option<Rect> = None;
    for sub in subpaths {
        let mut start = sub.start;
        for &[a, b, end] in &sub.cubics {
            let curve = CubicBez::new(point(start), point(a), point(b), point(end));
            let transformed = transform * curve;
            if !transformed.is_finite() {
                return None;
            }
            let mapped = transformed.bounding_box();
            bounds = Some(bounds.map_or(mapped, |b| b.union(mapped)));
            start = end;
        }
    }
    bounds
}

/// Both formats store fractions of the outline bounds. Map the actual point, then express
/// it in the new bounds. Rotating the old bounding rectangle would overestimate curved art.
fn gradient_centre(cx: f64, cy: f64, m: Matrix, subpaths: &[Subpath]) -> [f64; 2] {
    // Translation cancels out of the fractions. Omit it to preserve small local offsets.
    let transform = Affine::new([m[0], m[3], m[1], m[4], 0.0, 0.0]);
    let Some(before) = outline_bounds(subpaths, Affine::IDENTITY) else { return [0.5, 0.5] };
    let Some(after) = outline_bounds(subpaths, transform) else { return [0.5, 0.5] };
    let centre = transform * Point::new(before.x0 + cx * before.width(), before.y0 + cy * before.height());
    let fraction = |offset: f64, span: f64| {
        let value = offset / span;
        if value.is_finite() { value } else { 0.5 }
    };
    [fraction(centre.x - after.x0, after.width()), fraction(centre.y - after.y0, after.height())]
}

fn rgba(r: f64, g: f64, b: f64, a: f64) -> Rgba {
    let c = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    Rgba { r: c(r), g: c(g), b: c(b), a: c(a) }
}

fn page_rect(props: &[Prop]) -> Option<[f64; 4]> {
    let x = prop_num(props, 0x1C24).or_else(|| prop_num(props, 0x1C7C))?;
    let y = prop_num(props, 0x1C2C).or_else(|| prop_num(props, 0x1C84))?;
    let w = prop_num(props, 0x1C34)?;
    let h = prop_num(props, 0x1C3C)?;
    (w > 0.0 && h > 0.0 && w < 1.0e7 && h < 1.0e7).then_some([x, y, w, h])
}

fn prop_value(p: &Prop) -> Option<f64> {
    if p.kind == 2 {
        return None;
    }
    let v = f64::from(p.num as i32) / 65536.0;
    v.is_finite().then_some(v)
}

fn prop_num(props: &[Prop], id: u16) -> Option<f64> {
    props.iter().rev().find(|p| p.id == id).and_then(prop_value)
}

fn prop_ref(props: &[Prop], id: u16) -> Option<u32> {
    props.iter().rev().find(|p| p.id == id && p.kind == 2).map(|p| p.num)
}

fn prop_text<'a>(raw: &'a RawFile, props: &[Prop], id: u16) -> &'a str {
    prop_ref(props, id).map(|n| raw.text(n)).unwrap_or_default()
}

fn parent_of(raw: &RawFile, id: u32) -> u32 {
    match raw.get(id) {
        Some(Rec::Pairs { parent, .. } | Rec::Graphic { parent, .. }) => *parent,
        _ => 0,
    }
}

fn holder_value(raw: &RawFile, id: u32, depth: u8) -> Option<u32> {
    if depth > 32 {
        return None;
    }
    match raw.get(id)? {
        Rec::Holder { value, .. } if *value != 0 => Some(*value),
        Rec::Holder { parent, .. } => holder_value(raw, *parent, depth + 1),
        Rec::FilterStyle { style } => Some(*style),
        _ => None,
    }
}

fn sane(m: Matrix, b: &mut Builder<'_>) -> Matrix {
    if m.iter().all(|v| v.is_finite()) {
        m
    } else {
        b.note("a non-finite transform was ignored");
        IDENTITY
    }
}

fn mul(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[3],
        a[0] * b[1] + a[1] * b[4],
        a[0] * b[2] + a[1] * b[5] + a[2],
        a[3] * b[0] + a[4] * b[3],
        a[3] * b[1] + a[4] * b[4],
        a[3] * b[2] + a[4] * b[5] + a[5],
    ]
}

/// Put the lines of `runs` on one line, with a space for the breaks between two of them. Breaks
/// before the first line and after the last are dropped, and so are runs left empty. True when
/// there was more than one line.
fn join_lines(runs: &mut Vec<TextRun>) -> bool {
    let (mut started, mut broken, mut joined) = (false, false, false);
    let mut out = Vec::with_capacity(runs.len());
    for mut run in std::mem::take(runs) {
        if run.shape.is_some() {
            if broken {
                out.push(TextRun { text: " ".into(), shape: None, ..run.clone() });
                joined = true;
            }
            (started, broken) = (true, false);
            out.push(run);
            continue;
        }
        let mut line = String::with_capacity(run.text.len());
        for c in run.text.chars() {
            if c == '\n' {
                broken = started;
                continue;
            }
            if broken {
                line.push(' ');
                joined = true;
            }
            (started, broken) = (true, false);
            line.push(c);
        }
        if !line.is_empty() {
            run.text = line;
            out.push(run);
        }
    }
    *runs = out;
    joined
}

/// The right and down axes of text placed by `m`, for [`Text::axes`].
fn text_axes(m: Matrix) -> [f64; 4] {
    [m[0], m[3], -m[1], -m[4]]
}

fn apply(m: Matrix, p: [f64; 2]) -> [f64; 2] {
    [m[0] * p[0] + m[1] * p[1] + m[2], m[3] * p[0] + m[4] * p[1] + m[5]]
}

/// Cubics a path of `node_count` points will allocate: one per step, plus the closing step.
fn segment_count(node_count: usize, closed: bool) -> usize {
    let between = node_count.saturating_sub(1);
    if closed && node_count >= 2 { between.saturating_add(1) } else { between }
}

fn path_segments(path: &Path) -> usize {
    path.subpaths.iter().map(|sub| sub.cubics.len()).sum()
}

pub(crate) fn subpath(nodes: &[Node3], closed: bool) -> Result<Option<Subpath>, Error> {
    let Some(first) = nodes.first() else { return Ok(None) };
    if !finite_pt(first.a) {
        return Ok(None);
    }
    let segs = segment_count(nodes.len(), closed);
    let start = first.a;
    let cin = first.cin;
    let mut cubics = Vec::new();
    // `segs` was already charged against `Limits::max_geometry`. Reserve that many, not the raw node count.
    if cubics.try_reserve(segs).is_err() {
        return Err("the FreeHand file claims more path geometry than can be read".into());
    }
    for pair in nodes.windows(2) {
        let Some(a) = pair.first() else { continue };
        let Some(b) = pair.get(1) else { continue };
        push_cubic(&mut cubics, a.cout, b.cin, b.a);
    }
    if closed && nodes.len() >= 2 {
        let Some(last) = nodes.last() else { return Ok(None) };
        push_cubic(&mut cubics, last.cout, cin, start);
    }
    if cubics.is_empty() && !closed {
        return Ok(None);
    }
    Ok(Some(Subpath { start, cubics, closed: closed && nodes.len() >= 2 }))
}

fn push_cubic(out: &mut Vec<[[f64; 2]; 3]>, c1: [f64; 2], c2: [f64; 2], end: [f64; 2]) {
    if finite_pt(c1) && finite_pt(c2) && finite_pt(end) {
        out.push([c1, c2, end]);
    }
}

fn finite_pt(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn line_to(end: [f64; 2]) -> [[f64; 2]; 3] {
    [end, end, end]
}

/// Cubics [`rect_sub`], [`oval_sub`] or [`poly_sub`] will allocate for `shape`, or `None` when
/// the shape is not drawable. The number is an upper bound, never a file-sized reservation.
fn shape_segment_bound(shape: &ShapeRec) -> Option<usize> {
    match shape {
        ShapeRec::Rect { b, rx, ry, .. } => {
            if !b.iter().all(|v| v.is_finite()) {
                return None;
            }
            let (x0, x1) = ord(b[0], b[2]);
            let (y0, y1) = ord(b[1], b[3]);
            let (w, h) = (x1 - x0, y1 - y0);
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let rx = if rx.is_finite() { rx.abs().min(w / 2.0) } else { 0.0 };
            let ry = if ry.is_finite() { ry.abs().min(h / 2.0) } else { 0.0 };
            Some(if rx < 1.0e-6 && ry < 1.0e-6 { 4 } else { 8 })
        }
        ShapeRec::Oval { b, arc, .. } => {
            if !b.iter().all(|v| v.is_finite()) {
                return None;
            }
            let (x0, x1) = ord(b[0], b[2]);
            let (y0, y1) = ord(b[1], b[3]);
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            Some(match arc {
                None => 4,
                Some((start, end, pie)) => arc_segment_bound(*start, *end, *pie),
            })
        }
        ShapeRec::Poly { n, cx, cy, r1, r2, a1, a2, .. } => {
            if !(cx.is_finite() && cy.is_finite() && r1.is_finite() && r2.is_finite() && a1.is_finite() && a2.is_finite()) {
                return None;
            }
            let n = usize::from(*n);
            (3..=720).contains(&n).then_some(n)
        }
    }
}

fn arc_segment_bound(start: f64, end: f64, pie: bool) -> usize {
    let mut sweep = end - start;
    if sweep <= 0.0 {
        sweep += 360.0;
    }
    if sweep > 360.0 {
        sweep = 360.0;
    }
    let steps = ((sweep / 12.0).ceil() as usize).clamp(1, 48);
    // `arc_sub` pushes `steps + 1` samples, plus the centre twice when the arc is a pie.
    if pie { steps.saturating_add(3) } else { steps }
}

fn rect_sub(b: [f64; 4], rx: f64, ry: f64) -> Option<Subpath> {
    if !b.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (x0, x1) = ord(b[0], b[2]);
    let (y0, y1) = ord(b[1], b[3]);
    let (w, h) = (x1 - x0, y1 - y0);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let rx = if rx.is_finite() { rx.abs().min(w / 2.0) } else { 0.0 };
    let ry = if ry.is_finite() { ry.abs().min(h / 2.0) } else { 0.0 };
    if rx < 1.0e-6 && ry < 1.0e-6 {
        let pts = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        return Some(poly_line(&pts, true));
    }
    let (rk, ry_k) = (rx * KAPPA, ry * KAPPA);
    let mut cubics = Vec::new();
    let corner = |out: &mut Vec<[[f64; 2]; 3]>, a: [f64; 2], b: [f64; 2], c1: [f64; 2], c2: [f64; 2]| {
        out.push(line_to(a));
        out.push([c1, c2, b]);
    };
    // Start just after the bottom-left corner and walk counterclockwise in y-up space.
    let start = [x0 + rx, y0];
    corner(&mut cubics, [x1 - rx, y0], [x1, y0 + ry], [x1 - rx + rk, y0], [x1, y0 + ry - ry_k]);
    corner(&mut cubics, [x1, y1 - ry], [x1 - rx, y1], [x1, y1 - ry + ry_k], [x1 - rx + rk, y1]);
    corner(&mut cubics, [x0 + rx, y1], [x0, y1 - ry], [x0 + rx - rk, y1], [x0, y1 - ry + ry_k]);
    corner(&mut cubics, [x0, y0 + ry], start, [x0, y0 + ry - ry_k], [x0 + rx - rk, y0]);
    Some(Subpath { start, cubics, closed: true })
}

fn oval_sub(b: [f64; 4], arc: Option<(f64, f64, bool)>) -> Option<Subpath> {
    if !b.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (x0, x1) = ord(b[0], b[2]);
    let (y0, y1) = ord(b[1], b[3]);
    let (rx, ry) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    let c = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    if let Some((start, end, pie)) = arc {
        return Some(arc_sub(c, rx, ry, start, end, pie));
    }
    let k = KAPPA;
    let right = [c[0] + rx, c[1]];
    let top = [c[0], c[1] + ry];
    let left = [c[0] - rx, c[1]];
    let bottom = [c[0], c[1] - ry];
    let cubics = vec![
        [[c[0] + rx, c[1] + k * ry], [c[0] + k * rx, c[1] + ry], top],
        [[c[0] - k * rx, c[1] + ry], [c[0] - rx, c[1] + k * ry], left],
        [[c[0] - rx, c[1] - k * ry], [c[0] - k * rx, c[1] - ry], bottom],
        [[c[0] + k * rx, c[1] - ry], [c[0] + rx, c[1] - k * ry], right],
    ];
    Some(Subpath { start: right, cubics, closed: true })
}

fn arc_sub(c: [f64; 2], rx: f64, ry: f64, start: f64, end: f64, pie: bool) -> Subpath {
    let mut sweep = end - start;
    if sweep <= 0.0 {
        sweep += 360.0;
    }
    if sweep > 360.0 {
        sweep = 360.0;
    }
    let steps = ((sweep / 12.0).ceil() as usize).clamp(1, 48);
    let at = |deg: f64| {
        let r = deg.to_radians();
        [c[0] + rx * r.cos(), c[1] + ry * r.sin()]
    };
    let mut pts = Vec::new();
    if pie {
        pts.push(c);
    }
    for i in 0..=steps {
        pts.push(at(start + sweep * (i as f64) / (steps as f64)));
    }
    if pie {
        pts.push(c);
    }
    poly_line(&pts, pie)
}

fn poly_sub(n: u16, cx: f64, cy: f64, r1: f64, r2: f64, a1: f64, a2: f64) -> Option<Subpath> {
    if !(cx.is_finite() && cy.is_finite() && r1.is_finite() && r2.is_finite() && a1.is_finite() && a2.is_finite()) {
        return None;
    }
    let n = usize::from(n);
    if !(3..=720).contains(&n) {
        return None;
    }
    let step = 360.0 / n as f64;
    let mut pts = Vec::new();
    if pts.try_reserve(n).is_err() {
        return None;
    }
    for i in 0..n {
        let radius = if i % 2 == 0 { r1 } else { r2 };
        let mut ang = a1 + step * i as f64;
        if i % 2 == 1 {
            ang += a2;
        }
        let r = ang.to_radians();
        pts.push([cx + radius * r.cos(), cy + radius * r.sin()]);
    }
    Some(poly_line(&pts, true))
}

fn poly_line(pts: &[[f64; 2]], closed: bool) -> Subpath {
    let start = pts.first().copied().unwrap_or([0.0, 0.0]);
    let mut cubics = Vec::new();
    for p in pts.iter().skip(1) {
        cubics.push(line_to(*p));
    }
    if closed && pts.len() >= 2 {
        cubics.push(line_to(start));
    }
    Subpath { start, cubics, closed: closed && pts.len() >= 2 }
}

/// The file name in `path`, where classic Mac OS separates folders with colons.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\', ':']).next().unwrap_or(path)
}

/// Whether `items` hold anything but groups, painted or not. A clip group holds at least its shape.
fn has_art(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Group(kids) => has_art(kids),
        _ => true,
    })
}

/// Whether `items` hold anything with paint, text or an image. The shape of a clip group is painted too.
fn has_drawable(items: &[Item]) -> bool {
    // A stroke without a width is not drawn.
    let stroked = |path: &Path| path.stroke.as_ref().is_some_and(|stroke| stroke.width > 0.0);
    let painted = |path: &Path| !path.subpaths.is_empty() && (!matches!(path.fill, Fill::None) || stroked(path));
    items.iter().any(|item| match item {
        Item::Group(kids) => has_drawable(kids),
        Item::ClipGroup { clip, children } => painted(clip) || has_drawable(children),
        Item::Blend { ends, .. } => has_drawable(&ends[..]),
        Item::Path(path) | Item::Compound(path) => painted(path),
        Item::Text(text) => text.runs.iter().any(|run| !run.text.is_empty()),
        Item::Image(_) => true,
    })
}

/// How many texts are in `items`, which hold only text and clip groups of it.
fn text_count(items: &[Item]) -> usize {
    items.iter().map(|item| if let Item::ClipGroup { children, .. } = item { text_count(children) } else { 1 }).sum()
}

/// `items` as one object: a group, unless there is only one.
fn one_item(mut items: Vec<Item>) -> Item {
    match items.pop() {
        Some(only) if items.is_empty() => only,
        Some(last) => {
            items.push(last);
            Item::Group(items)
        }
        None => Item::Group(items),
    }
}

/// How much art a step between the objects `a` and `b` holds at most, or `None` when they are not
/// made of the same parts: paths, compound paths with as many subpaths, and groups of those.
pub(crate) fn step_size(a: &[Item], b: &[Item]) -> Option<usize> {
    if a.len() != b.len() {
        return None;
    }
    a.iter().zip(b).try_fold(a.len(), |sum, pair| {
        let size = match pair {
            (Item::Group(a), Item::Group(b)) => step_size(a, b)?,
            (Item::ClipGroup { clip: a, children: held_a }, Item::ClipGroup { clip: b, children: held_b })
                if a.subpaths.len() == b.subpaths.len() =>
            {
                path_step_size(a, b).saturating_add(step_size(held_a, held_b)?)
            }
            (Item::Path(a), Item::Path(b)) => path_step_size(a, b),
            (Item::Compound(a), Item::Compound(b)) if a.subpaths.len() == b.subpaths.len() => path_step_size(a, b),
            _ => return None,
        };
        Some(sum.saturating_add(size))
    })
}

/// [`step_size`] of two paths: the segments, subpaths, gradient stops, dash lengths and arrowhead
/// segments of both, and the work of giving each pair of subpaths the same number of segments. For each segment that
/// is added, the segments of the shorter subpath are looked at. When one of the two is closed, the
/// blend also tries up to 512 starts, and a 64th of the longer subpath's segments more, and looks at
/// all of its segments for each. A thousand of those looks count as one segment. An open subpath runs
/// there and back to blend with a closed one, so it counts twice.
fn path_step_size(a: &Path, b: &Path) -> usize {
    let art = |path: &Path| {
        let stops = match &path.fill {
            Fill::Linear { stops, .. } | Fill::Radial { stops, .. } => stops.len(),
            // The steps share the tile.
            Fill::None | Fill::Solid(_) | Fill::Tile { .. } => 0,
        };
        let stroke = path.stroke.as_ref();
        let dash = stroke.map_or(0, |stroke| stroke.dash.len());
        let head = |arrow: &Option<Arc<Arrowhead>>| arrow.as_ref().map_or(0, |head| head.outline.cubics.len());
        let heads = stroke.map_or(0, |stroke| head(&stroke.start_arrow).saturating_add(head(&stroke.end_arrow)));
        [path_segments(path), path.subpaths.len(), stops, dash, heads].into_iter().fold(0, usize::saturating_add)
    };
    let looks = a.subpaths.iter().zip(&b.subpaths).map(|(a, b)| {
        let segments = |sub: &Subpath| sub.cubics.len().saturating_mul(if !sub.closed && a.closed != b.closed { 2 } else { 1 });
        let closed = a.closed || b.closed;
        let (a, b) = (segments(a), segments(b));
        let longer = a.max(b);
        let starts = if closed { longer.min(512).saturating_add(longer / 64) } else { 0 };
        a.min(b).saturating_mul(a.abs_diff(b)).saturating_add(starts.saturating_mul(longer))
    });
    let looks = looks.fold(0, usize::saturating_add);
    art(a).saturating_add(art(b)).saturating_add(looks / 1000)
}

fn ord(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

#[derive(Default, Clone, Copy)]
struct StylePick {
    fill: Option<u32>,
    stroke: Option<u32>,
    contents: Option<u32>,
    attrs: Option<u32>,
    filter: Option<u32>,
}

enum Step<'a> {
    Group { elements: u32, xform: u32, clip: bool },
    Composite { style: u32, elements: u32 },
    Path { style: u32, closed: bool, even_odd: bool },
    Shape(ShapeRec),
    Symbol { class: u32, matrix: Matrix },
    Blend { lists: [u32; 3], steps: Option<u32> },
    Text(&'a TextRec),
    Image(ImageRec),
    Perspective(PerspectiveRec),
    Movie,
    Guides,
    Other(String),
    Missing,
}

impl RawFile {
    fn property_name(&self, id: u32) -> &str {
        if self.name(id) == "MName" { self.text(id) } else { "" }
    }

    fn text(&self, id: u32) -> &str {
        match self.get(id) {
            Some(Rec::Str(s)) => s,
            _ => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrow::ArrowRec;

    #[test]
    fn a_drawing_past_the_memory_is_an_error_also_when_its_art_would_be_left_out() {
        let refuse = Limits { unasked: 0, more_memory: |_| false, ..Limits::default() };
        let raw = container::open(&crate::synth::perspective_envelope(9), &Limits::default()).unwrap();
        assert!(build(&raw, &Limits::default()).is_ok());
        assert_eq!(build(&raw, &refuse), Err(crate::no_memory()));
        let mut builder = Builder::new(&raw, &refuse);
        assert!(!builder.spend_text(1), "the text ends here");
        assert_eq!(builder.room.check(), Err(crate::no_memory()), "and so does the drawing");
    }

    #[test]
    fn page_origin_prefers_position_over_alternate_coordinates() {
        let fixed = |id, value: u32| Prop { kind: 0, id, num: value << 16 };
        let primary = [fixed(0x1C24, 70), fixed(0x1C2C, 90)];
        let alternate = [fixed(0x1C7C, 10), fixed(0x1C84, 20), fixed(0x1C34, 200), fixed(0x1C3C, 100)];
        assert_eq!(page_rect(&[primary.as_slice(), alternate.as_slice()].concat()), Some([70.0, 90.0, 200.0, 100.0]));
        assert_eq!(page_rect(&alternate), Some([10.0, 20.0, 200.0, 100.0]));
    }

    #[test]
    fn styled_paragraph_keeps_unicode_and_skips_empty_ranges() {
        use crate::records::ParaRec;
        let file = RawFile {
            version: 11,
            recs: vec![
                Rec::Str("a\u{001f}😀bc".into()),
                Rec::Paragraph(ParaRec { block: 1, runs: vec![(4, 0), (0, 0), (0, 0), (6, 0)] }),
                Rec::Story { paras: vec![2, 2] },
            ],
            names: Vec::new(),
            block_id: 0,
            props_id: 0,
            fallback: None,
        };
        let limits = Limits::default();
        let mut builder = Builder::new(&file, &limits);
        let runs = builder.runs(3, 0).unwrap();
        assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["a😀", "bc\n", "a😀", "bc"]);
    }
    #[test]
    fn transformed_text_keeps_its_local_frame_and_both_axes() {
        let file = RawFile {
            version: 11,
            names: Vec::new(),
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![Rec::Str("Ink".into()), Rec::Paragraph(crate::records::ParaRec { block: 1, runs: vec![] }), Rec::Story { paras: vec![2] }],
        };
        let column = crate::records::TextRec {
            xform: 0,
            text: 3,
            attrs: 0,
            props: vec![Prop { kind: 0, id: 0x140C, num: 90 << 16 }, Prop { kind: 0, id: 0x131C, num: 60 << 16 }],
        };
        let matrix = [0.0, -2.0, 30.0, -1.0, 0.5, 40.0];
        let mut builder = Builder::new(&file, &Limits::default());
        let Some(Item::Text(t)) = builder.text_item(4, &column, matrix).unwrap() else { panic!("text") };
        let corner = [t.x + t.axes[0] * t.width + t.axes[2] * t.height, t.y + t.axes[1] * t.width + t.axes[3] * t.height];
        assert_eq!(corner, apply(matrix, [90.0, -60.0]));
        let Some(Item::Text(other)) = builder.text_item(4, &column, IDENTITY).unwrap() else { panic!("second instance") };
        assert_eq!((other.width, other.height), (t.width, t.height));
        assert_ne!(other.axes, t.axes);
        assert_eq!(builder.frames.len(), 1);
    }
    #[test]
    fn a_blend_opens_as_its_objects_or_else_as_the_paths_of_its_ends() {
        let path = |x| {
            let node = |a| crate::records::Node3 { a, cin: a, cout: a };
            Rec::Path { style: 0, closed: false, even_odd: false, nodes: vec![node([x, 0.0]), node([x, 9.0])] }
        };
        let mut names = vec!["".into(); 15];
        names[14] = "MName".into();
        let file = RawFile {
            version: 9,
            names,
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                path(1.0),
                path(2.0),
                Rec::List { ids: vec![1] },
                Rec::List { ids: vec![2] },
                Rec::List { ids: vec![2, 1] },
                Rec::Blend { lists: [5, 3, 4], steps: None },
                Rec::Blend { lists: [0, 3, 4], steps: None },
                path(3.0),
                Rec::Group { style: 0, elements: 0, xform: 0, clip: false },
                // The first end is an empty group, and the last end is missing.
                Rec::List { ids: vec![9, 8, 1] },
                Rec::List { ids: vec![2, 8, 0] },
                Rec::Blend { lists: [10, 4, 3], steps: None },
                Rec::Blend { lists: [11, 3, 3], steps: None },
                Rec::Blend { lists: [10, 0, 0], steps: None },
                Rec::Str("fill".into()),
                Rec::Pairs { parent: 0, pairs: vec![(15, 17)] },
                Rec::Fill(FillRec::Solid(18)),
                Rec::Color(ColorRec::Rgb(0., 0., 0.)),
                Rec::Shape(ShapeRec::Rect { style: 16, xform: 0, b: [0., 0., 10., 10.], rx: 0., ry: 0. }),
                Rec::List { ids: vec![19] },
                Rec::Group { style: 0, elements: 20, xform: 0, clip: true },
                Rec::List { ids: vec![21, 2] },
                Rec::Blend { lists: [22, 3, 4], steps: Some(5) },
                Rec::List { ids: vec![8] },
                Rec::Group { style: 0, elements: 24, xform: 0, clip: true },
                Rec::List { ids: vec![25, 2] },
                Rec::Blend { lists: [26, 3, 4], steps: Some(5) },
                Rec::List { ids: vec![2, 21] },
                Rec::Group { style: 0, elements: 28, xform: 0, clip: false },
                Rec::List { ids: vec![2, 25] },
                Rec::Group { style: 0, elements: 30, xform: 0, clip: false },
                Rec::List { ids: vec![29, 31] },
                Rec::Blend { lists: [32, 0, 0], steps: Some(5) },
                // Two shapes with an empty group inside, the first one painted, and their blends with
                // each other and with a path.
                Rec::List { ids: vec![19, 9] },
                Rec::Group { style: 0, elements: 34, xform: 0, clip: true },
                Rec::List { ids: vec![8, 9] },
                Rec::Group { style: 0, elements: 36, xform: 0, clip: true },
                Rec::List { ids: vec![35, 37] },
                Rec::Blend { lists: [38, 3, 4], steps: Some(5) },
                Rec::List { ids: vec![35, 2] },
                Rec::Blend { lists: [40, 3, 4], steps: Some(5) },
            ],
        };
        // With no paths to stand in for it, the empty group stays.
        let kept = Builder::new(&file, &Limits::default()).one(14, IDENTITY).expect("blend");
        assert!(matches!(kept.as_slice(), [Item::Group(kids), Item::Path(_), Item::Path(_)] if kids.is_empty()), "{kept:?}");
        let cases = [(6, vec![2.0, 1.0]), (7, vec![1.0, 2.0]), (12, vec![2.0, 3.0, 1.0]), (13, vec![2.0, 3.0, 1.0])];
        for (blend, expected) in cases {
            let items = Builder::new(&file, &Limits::default()).one(blend, IDENTITY).expect("blend");
            let found: Vec<f64> = items
                .iter()
                .map(|item| match item {
                    Item::Path(path) => path.subpaths[0].start[0],
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(found, expected, "record {blend}");
        }

        let mut builder = Builder::new(&file, &Limits::default());
        let painted = builder.one(21, IDENTITY).expect("painted mask");
        let [Item::Path(mask)] = painted.as_slice() else { panic!("{painted:?}") };
        assert_eq!(mask.fill, Fill::Solid(rgba(0., 0., 0., 1.)));
        let items = builder.one(23, IDENTITY).expect("blend");
        let [Item::Blend { ends, steps: 5 }] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!(std::slice::from_ref(&ends[0]), painted.as_slice());
        let last = builder.one(2, IDENTITY).expect("last path");
        assert_eq!(std::slice::from_ref(&ends[1]), last.as_slice());

        let unpainted = builder.one(25, IDENTITY).expect("unpainted mask");
        assert!(matches!(unpainted.as_slice(), [Item::Path(mask)] if mask.fill == Fill::None && mask.stroke.is_none()));
        let items = builder.one(27, IDENTITY).expect("blend");
        let [Item::Blend { ends, steps: 5 }] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!(std::slice::from_ref(&ends[0]), unpainted.as_slice());
        assert_eq!(std::slice::from_ref(&ends[1]), last.as_slice());

        let items = builder.one(33, IDENTITY).expect("blend of groups with empty masks");
        let [Item::Blend { ends, steps: 5 }] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!(
            ends.as_ref(),
            &[Item::Group([last.as_slice(), painted.as_slice()].concat()), Item::Group([last.as_slice(), unpainted.as_slice()].concat())]
        );

        for (blend, other) in [(39, &unpainted), (41, &last)] {
            let items = builder.one(blend, IDENTITY).expect("blend of a shape around an empty group");
            let [Item::Blend { ends, steps: 5 }] = items.as_slice() else { panic!("record {blend}: {items:?}") };
            assert_eq!(ends.as_slice(), [painted.as_slice(), other.as_slice()].concat(), "record {blend}");
        }
        assert!(builder.notes.is_empty(), "{:?}", builder.notes);
    }

    /// A blend of two paths (record 11), one between two paths and one path (12), one of three
    /// objects (13), one without a step count (14), one that lost its last object (15), one between
    /// the first blend and a path (17), and one of two groups of two paths (19). The groups are
    /// empty, so the stored copies of their paths stand in for them. Then a blend between two blends
    /// without a step count (21), and one between two groups that hold such a blend (25).
    fn blends() -> RawFile {
        let path = |x| {
            let node = |a| crate::records::Node3 { a, cin: a, cout: a };
            Rec::Path { style: 0, closed: false, even_odd: false, nodes: vec![node([x, 0.0]), node([x, 9.0])] }
        };
        let recs = vec![
            path(1.0),
            path(2.0),
            path(3.0),
            Rec::List { ids: vec![1, 2] },
            Rec::List { ids: vec![3, 1] },
            Rec::List { ids: vec![2] },
            Rec::Group { style: 0, elements: 0, xform: 0, clip: false },
            Rec::List { ids: vec![7, 2] },
            Rec::List { ids: vec![1, 2, 3] },
            Rec::List { ids: vec![1, 0] },
            Rec::Blend { lists: [4, 0, 6], steps: Some(5) },
            Rec::Blend { lists: [8, 5, 6], steps: Some(5) },
            Rec::Blend { lists: [9, 0, 0], steps: Some(5) },
            Rec::Blend { lists: [4, 0, 6], steps: None },
            Rec::Blend { lists: [10, 0, 0], steps: Some(5) },
            Rec::List { ids: vec![11, 3] },
            Rec::Blend { lists: [16, 0, 0], steps: Some(4) },
            Rec::List { ids: vec![7, 7] },
            Rec::Blend { lists: [18, 5, 4], steps: Some(6) },
            Rec::List { ids: vec![14, 14] },
            Rec::Blend { lists: [20, 0, 0], steps: Some(4) },
            Rec::List { ids: vec![14] },
            Rec::Group { style: 0, elements: 22, xform: 0, clip: false },
            Rec::List { ids: vec![23, 23] },
            Rec::Blend { lists: [24, 0, 0], steps: Some(4) },
        ];
        RawFile { version: 9, names: vec![], block_id: 0, props_id: 0, fallback: None, recs }
    }

    /// Where the paths of `item` start, with `steps(first last)` for a blend and brackets for a group.
    fn outline(item: &Item) -> String {
        let all = |items: &[Item]| items.iter().map(outline).collect::<Vec<_>>().join(" ");
        match item {
            Item::Path(path) => path.subpaths[0].start[0].to_string(),
            Item::Group(kids) => format!("[{}]", all(kids)),
            Item::Blend { ends, steps } => format!("{steps}({})", all(&ends[..])),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_blend_of_two_like_objects_keeps_its_steps() {
        let file = blends();
        let without = "blends were drawn without their steps";
        for (id, expected, warning) in [
            (11, "5(1 2)", None),
            (12, "3 1 2", Some(without)),
            (13, "1 2 3", Some(without)),
            (14, "1 2", Some(without)),
            (15, "1", Some(without)),
            (17, "5(1 2) 3", Some(without)),
            (19, "6([3 1] [1 2])", None),
            (21, "1 2 1 2", Some(without)),
            (25, "[1 2] [1 2]", Some(without)),
        ] {
            let mut builder = Builder::new(&file, &Limits::default());
            let items = builder.one(id, IDENTITY).expect("blend");
            assert_eq!(items.iter().map(outline).collect::<Vec<_>>().join(" "), expected, "record {id}");
            assert!(builder.notes.keys().map(String::as_str).eq(warning), "record {id}: {:?}", builder.notes);
        }
    }

    #[test]
    fn a_blend_of_an_object_that_lost_a_part_has_no_steps() {
        let path = |x| {
            let node = |a| Node3 { a, cin: a, cout: a };
            Rec::Path { style: 0, closed: false, even_odd: false, nodes: vec![node([x, 0.0]), node([x, 9.0])] }
        };
        let list = |ids: &[u32]| Rec::List { ids: ids.to_vec() };
        let group = |elements| Rec::Group { style: 0, elements, xform: 0, clip: false };
        let blend = |lists| Rec::Blend { lists, steps: Some(3) };
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let recs = vec![
            path(1.0),
            path(2.0),
            Rec::Movie,
            // A group of a movie and a path (5), and a group of a path (7).
            list(&[3, 1]),
            group(4),
            list(&[2]),
            group(6),
            list(&[5, 7]),
            blend([8, 0, 0]),
            list(&[7, 5]),
            blend([10, 0, 0]),
            // A movie and a path. The copies stand in for the movie: all of them (14), or without a
            // part (15).
            list(&[3, 2]),
            list(&[1]),
            blend([12, 13, 0]),
            blend([12, 4, 0]),
            Rec::Perspective(PerspectiveRec { style: 0, art: 9, corners, plain: true }),
            // A group of a path and a record that the file does not hold (18).
            list(&[1, 999]),
            group(17),
            list(&[18, 7]),
            blend([19, 0, 0]),
        ];
        let file = RawFile { version: 10, names: vec![], block_id: 0, props_id: 0, fallback: None, recs };
        let without = "blends were drawn without their steps";
        let cases = [(9, "[1] [2]", false), (11, "[2] [1]", false), (14, "3(1 2)", true), (15, "1 2", false), (20, "[1] [2]", false)];
        for (id, expected, live) in cases {
            let mut builder = Builder::new(&file, &Limits::default());
            let items = builder.one(id, IDENTITY).expect("blend");
            assert_eq!(items.iter().map(outline).collect::<Vec<_>>().join(" "), expected, "record {id}");
            assert_eq!(builder.notes.contains_key(without), !live, "record {id}: {:?}", builder.notes);
        }
        let mut builder = Builder::new(&file, &Limits::default());
        let items = builder.one(16, IDENTITY).expect("envelope");
        assert!(matches!(items.as_slice(), [Item::Group(_), Item::Group(_)]), "{items:?}");
        assert!(builder.notes.contains_key(without), "{:?}", builder.notes);
    }

    #[test]
    fn an_object_list_that_the_file_does_not_hold_counts_as_lost_art() {
        let path = |x| {
            let node = |a| Node3 { a, cin: a, cout: a };
            Rec::Path { style: 0, closed: false, even_odd: false, nodes: vec![node([x, 0.0]), node([x + 5.0, 9.0])] }
        };
        let list = |ids: &[u32]| Rec::List { ids: ids.to_vec() };
        let group = |elements, clip| Rec::Group { style: 0, elements, xform: 0, clip };
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let fitted = "perspective envelopes were fitted without art that was left out or text without a size, so the art can be too large";
        // List 0 is empty. Record 999 is past the end of the file, and record 1 is a path.
        for (elements, lost) in [(0, false), (999, true), (1, true)] {
            for (what, holder, empty) in [
                ("group", group(elements, false), group(0, false)),
                ("clip group", group(elements, true), group(0, true)),
                ("compound path", Rec::Composite { style: 0, elements }, Rec::Composite { style: 0, elements: 0 }),
            ] {
                let recs = vec![
                    path(1.0),
                    path(2.0),
                    holder,
                    empty,
                    // The two objects of the blend hold a path and an object without parts each.
                    list(&[1, 3]),
                    list(&[2, 4]),
                    group(5, false),
                    group(6, false),
                    list(&[7, 8]),
                    Rec::Blend { lists: [9, 0, 0], steps: Some(3) },
                    Rec::Perspective(PerspectiveRec { style: 0, art: 7, corners, plain: true }),
                ];
                let file = RawFile { version: 10, names: vec![], block_id: 0, props_id: 0, fallback: None, recs };
                let mut builder = Builder::new(&file, &Limits::default());
                let items = builder.one(10, IDENTITY).expect("blend");
                let live = matches!(items.as_slice(), [Item::Blend { steps: 3, .. }]);
                assert_eq!(live, !lost, "{what} with list {elements}: {items:?}");
                assert_eq!(builder.notes.contains_key("blends were drawn without their steps"), lost, "{what} with list {elements}");
                let mut builder = Builder::new(&file, &Limits::default());
                builder.one(11, IDENTITY).expect("envelope");
                assert_eq!(builder.notes.contains_key(fitted), lost, "{what} with list {elements} in an envelope: {:?}", builder.notes);
            }
        }
    }

    #[test]
    fn a_blend_of_objects_with_a_part_that_draws_nothing_has_no_steps() {
        let list = |ids: &[u32]| Rec::List { ids: ids.to_vec() };
        let text = |props| Rec::Text(TextRec { xform: 0, text: 0, attrs: 0, props });
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let fitted = "perspective envelopes were fitted without art that was left out or text without a size, so the art can be too large";
        for compound in [false, true] {
            for (what, empty, name, in_compound) in [
                ("no points", line_through(&[], true), "Path", true),
                ("one point", line_through(&[[3.0, 3.0]], false), "Path", true),
                ("one point, closed", line_through(&[[3.0, 3.0]], true), "Path", true),
                ("no height", Rec::Shape(ShapeRec::Rect { style: 0, xform: 0, b: [0., 4., 8., 4.], rx: 0., ry: 0. }), "Rectangle", false),
                ("no letters", text(vec![]), "TextColumn", false),
                ("no letters on a path", text(vec![line_id(1)]), "TFOnPath", false),
                ("no letters and no path", text(vec![]), "TFOnPath", false),
            ] {
                if compound && !in_compound {
                    continue;
                }
                let holder = |elements| {
                    if compound { Rec::Composite { style: 0, elements } } else { Rec::Group { style: 0, elements, xform: 0, clip: false } }
                };
                // Both objects keep one path. It is the second part of the first object and the first
                // part of the last one.
                let recs = vec![
                    line_through(&[[1.0, 0.0], [6.0, 9.0]], false),
                    line_through(&[[2.0, 0.0], [7.0, 9.0]], false),
                    empty,
                    list(&[3, 1]),
                    list(&[2, 3]),
                    holder(4),
                    holder(5),
                    list(&[6, 7]),
                    Rec::Blend { lists: [8, 0, 0], steps: Some(3) },
                    Rec::Perspective(PerspectiveRec { style: 0, art: 6, corners, plain: true }),
                ];
                let names = ["", "", name].map(Into::into).to_vec();
                let file = RawFile { version: 10, names, block_id: 0, props_id: 0, fallback: None, recs };
                let mut builder = Builder::new(&file, &Limits::default());
                let items = builder.one(9, IDENTITY).expect("blend");
                assert_eq!(items.len(), 2, "{what}, compound {compound}: {items:?}");
                assert!(builder.notes.contains_key("blends were drawn without their steps"), "{what}, compound {compound}: {:?}", builder.notes);
                let mut builder = Builder::new(&file, &Limits::default());
                builder.one(10, IDENTITY).expect("envelope");
                assert!(builder.notes.contains_key(fitted), "{what}, compound {compound}: {:?}", builder.notes);
            }
        }
    }

    #[test]
    fn a_blend_of_shapes_without_their_content_fills_keeps_its_steps() {
        let path = |x| {
            let node = |a| Node3 { a, cin: a, cout: a };
            Rec::Path { style: 2, closed: false, even_odd: false, nodes: vec![node([x, 0.0]), node([x, 9.0])] }
        };
        let corners = Some([[0.0, 0.0], [100.0, 20.0], [100.0, 70.0], [0.0, 90.0]]);
        let node = |a: [f64; 2], cout: [f64; 2]| Node3 { a, cin: a, cout };
        let curve = vec![node([0.0, 0.0], [0.0, 10.0]), node([10.0, 0.0], [10.0, 0.0]), node([10.0, 10.0], [10.0, 10.0])];
        // The fill of both paths is a movie, which is left out, or art without paint, which stays: a
        // curve in an envelope, or a blend. Paths with a blend or a cut curve inside do not blend.
        for (what, fill, cuts) in [
            ("movie", Rec::Movie, false),
            ("envelope", Rec::Perspective(PerspectiveRec { style: 0, art: 8, corners, plain: true }), true),
            ("blend", Rec::Blend { lists: [9, 0, 0], steps: Some(3) }, false),
        ] {
            let recs = vec![
                Rec::Str("contents".into()),
                Rec::Pairs { parent: 0, pairs: vec![(1, 3)] },
                fill,
                path(1.0),
                path(2.0),
                Rec::List { ids: vec![4, 5] },
                Rec::Blend { lists: [6, 0, 0], steps: Some(3) },
                Rec::Path { style: 0, closed: false, even_odd: false, nodes: curve.clone() },
                Rec::List { ids: vec![8, 8] },
            ];
            let file = RawFile { version: 10, names: vec!["MName".into()], block_id: 0, props_id: 0, fallback: None, recs };
            let limits = Limits::default();
            let mut builder = Builder::new(&file, &limits);
            let items = builder.one(7, IDENTITY).expect("blend");
            let left_out = what == "movie";
            if left_out {
                assert_eq!(items.iter().map(outline).collect::<Vec<_>>().join(" "), "3(1 2)");
            } else {
                assert!(matches!(items.as_slice(), [Item::ClipGroup { .. }, Item::ClipGroup { .. }]), "{what}: {items:?}");
            }
            for (note, given) in [
                ("placed Flash movies were left out", left_out),
                ("content fills were left unfilled", left_out),
                ("blends were drawn without their steps", !left_out),
            ] {
                assert_eq!(builder.notes.contains_key(note), given, "{what}, {note}: {:?}", builder.notes);
            }
            assert_eq!(builder.halvings < limits.max_geometry, cuts, "{what}: the pieces of the curve stay spent");
        }
    }

    #[test]
    fn blend_steps_past_the_limit_are_left_out_with_a_warning() {
        let file = blends();
        // Each of the 5 steps of one blend counts 5: itself, and the subpath and the segment of each
        // of the two paths.
        for (art, steps, expected) in [(50, 10, "5(1 2) 5(1 2)"), (49, 10, "5(1 2) 1 2"), (50, 9, "5(1 2) 1 2"), (24, 10, "1 2 1 2")] {
            let mut builder = Builder::new(&file, &Limits { max_geometry: art, ..Limits::default() });
            builder.steps = steps;
            let mut items = builder.one(11, IDENTITY).expect("first blend");
            items.extend(builder.one(11, IDENTITY).expect("second blend"));
            assert_eq!(items.iter().map(outline).collect::<Vec<_>>().join(" "), expected, "{art} {steps}");
            let warned = builder.notes.contains_key("blends past the safety limit were drawn without their steps");
            assert_eq!(warned, (art, steps) != (50, 10), "{art} {steps}");
        }
    }

    #[test]
    fn only_objects_of_the_same_parts_blend() {
        let path = || Item::Path(Path { subpaths: vec![], even_odd: false, fill: Fill::None, stroke: None });
        let group = |n: usize| Item::Group((0..n).map(|_| path()).collect());
        let clip = |n: usize| Item::ClipGroup {
            clip: Path { subpaths: vec![], even_odd: false, fill: Fill::None, stroke: None },
            children: (0..n).map(|_| path()).collect(),
        };
        let compound = |n: usize| {
            let empty = Subpath { start: [0.0; 2], cubics: vec![], closed: false };
            Item::Compound(Path { subpaths: vec![empty; n], even_odd: false, fill: Fill::None, stroke: None })
        };
        let image = || {
            Item::Image(Image {
                origin: [0.0; 2],
                right: [1.0, 0.0],
                down: [0.0, 1.0],
                size: [1.0; 2],
                color: None,
                transparent: false,
                file: ImageFile::Stored(Arc::default()),
            })
        };
        let clipped_by = |clip: Item| match clip {
            Item::Compound(clip) => Item::ClipGroup { clip, children: vec![path()] },
            other => other,
        };
        let blend = || Item::Blend { ends: Box::new([path(), path()]), steps: 1 };
        let nested = |n| Item::Group(vec![path(), group(n)]);
        for (a, b, same) in [
            (compound(2), compound(2), true),
            (compound(2), compound(3), false),
            (compound(1), path(), false),
            (clipped_by(compound(2)), clipped_by(compound(2)), true),
            (clipped_by(compound(2)), clipped_by(compound(3)), false),
            (image(), image(), false),
            (group(2), group(2), true),
            (group(2), group(3), false),
            (nested(2), nested(2), true),
            (nested(2), nested(1), false),
            (clip(2), clip(2), true),
            (clip(2), clip(1), false),
            (clip(2), group(2), false),
            (group(1), path(), false),
            (blend(), blend(), false),
        ] {
            assert_eq!(step_size(std::slice::from_ref(&a), std::slice::from_ref(&b)).is_some(), same, "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_step_counts_all_that_it_copies() {
        let line = |n| Subpath { start: [0.0; 2], cubics: vec![[[1.0; 2]; 3]; n], closed: false };
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let plain = Path { subpaths: vec![line(1)], even_odd: false, fill: Fill::None, stroke: None };
        let long = |n| Item::Path(Path { subpaths: vec![line(n)], ..plain.clone() });
        let closed = |n| Item::Path(Path { subpaths: vec![Subpath { closed: true, ..line(n) }], ..plain.clone() });
        let compound = |lens: [usize; 2]| Item::Compound(Path { subpaths: lens.map(line).to_vec(), ..plain.clone() });
        let stops = vec![Stop { offset: 0.0, color: black }; 40];
        let shaded = Path { fill: Fill::Radial { cx: 0.5, cy: 0.5, stops }, ..plain.clone() };
        let stroked = |dash: Vec<f64>, heads: [Option<usize>; 2]| {
            let [start_arrow, end_arrow] = heads.map(|head| head.map(|n| Arc::new(Arrowhead { outline: line(n) })));
            Path { stroke: Some(Stroke { color: black, width: 1.0, dash, start_arrow, end_arrow }), ..plain.clone() }
        };
        let dashed = stroked(vec![1.0; 20], [None, None]);
        let arrowed = stroked(vec![], [Some(30), Some(7)]);
        let clip = |clip: &Path| Item::ClipGroup { clip: clip.clone(), children: vec![Item::Path(plain.clone())] };
        for (case, a, b, size) in [
            ("stops", clip(&shaded), clip(&plain), 50),
            ("shaded", Item::Path(shaded), long(1), 45),
            ("dashed", Item::Path(dashed), long(1), 25),
            ("arrowheads", Item::Path(arrowed), long(1), 42),
            // 2000 segments are added to the shorter path of 1000.
            ("unequal", long(1000), long(3000), 1 + 1001 + 3001 + 2000),
            // 527 starts of 1000 segments, then 558 starts of 3000 beside the 2000 segments added.
            ("closed", closed(1000), closed(1000), 1 + 1001 + 1001 + 527),
            ("closed and unequal", closed(1000), closed(3000), 1 + 1001 + 3001 + 2000 + 1674),
            // There and back, the open path has 2000 segments, so 1000 are added and 543 starts tried.
            ("open and closed", long(1000), closed(1000), 1 + 1001 + 1001 + 1000 + 1086),
            ("crossed", compound([1000, 3000]), compound([3000, 1000]), 1 + 4002 + 4002 + 4000),
        ] {
            assert_eq!(step_size(&[a], &[b]), Some(size), "{case}");
        }
    }

    #[test]
    fn shared_attributes_cost_work_once_per_uncached_style() {
        let style = || Rec::Graphic { parent: 0, attrs: 1, pairs: vec![] };
        let file = RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![Rec::List { ids: vec![0, 0] }, style(), style()],
        };
        let mut builder = Builder::new(&file, &Limits { max_items: 4, ..Limits::default() });
        builder.styles(2).expect("first lookup fits");
        builder.styles(2).expect("cached lookup fits");
        assert!(builder.styles(3).is_err());
    }

    #[test]
    fn compound_masks_preserve_their_holes_and_empty_masks_stay_unpainted() {
        let file = RawFile { version: 11, names: vec![], block_id: 0, props_id: 0, fallback: None, recs: vec![] };
        let mut builder = Builder::new(&file, &Limits::default());
        let mask = Path {
            subpaths: vec![rect_sub([0., 0., 10., 10.], 0., 0.).expect("outer"), rect_sub([2., 2., 8., 8.], 0., 0.).expect("inner")],
            even_odd: true,
            fill: Fill::None,
            stroke: None,
        };
        let art = Item::Path(mask.clone());
        let group = builder.clip(vec![Item::Compound(mask.clone()), art.clone()]);
        assert!(matches!(group.as_slice(), [Item::ClipGroup { clip, children }] if clip == &mask && children == &[art]));
        for inside in [vec![], vec![Item::Group(vec![])], vec![Item::Group(vec![Item::Group(vec![])]), Item::Group(vec![])]] {
            for shape in [Item::Path(mask.clone()), Item::Compound(mask.clone())] {
                let kids = [vec![shape.clone()], inside.clone()].concat();
                assert_eq!(builder.clip(kids), [shape], "{inside:?}");
            }
        }
    }
    #[test]
    fn style_keys_follow_referenced_names_even_when_text_matches() {
        let file = RawFile {
            version: 11,
            block_id: 0,
            props_id: 0,
            fallback: None,
            names: ["TextBlok", "MName", "MName", "MName", "MName", "PropLst"].map(Into::into).to_vec(),
            recs: vec![
                Rec::Str("fill".into()),
                Rec::Str("fill".into()),
                Rec::Str("fill".into()),
                Rec::Str("stroke".into()),
                Rec::Str("contents".into()),
                Rec::Pairs { parent: 0, pairs: vec![(3, 7), (4, 8), (5, 9), (1, 10), (0, 11)] },
            ],
        };
        assert_eq!(Builder::new(&file, &Limits::default()).styles(6).unwrap(), (7, 8, 9));
    }

    #[test]
    fn a_perspective_envelope_turns_with_its_group_and_warns_about_what_it_does_not_draw() {
        let node = |a| Node3 { a, cin: a, cout: a };
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]].map(node);
        let corners = [[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]];
        let envelope = |style, corners, plain| Rec::Perspective(PerspectiveRec { style, art: 5, corners, plain });
        let file = RawFile {
            version: 10,
            block_id: 0,
            props_id: 0,
            fallback: None,
            names: vec!["MName".into()],
            recs: vec![
                Rec::Str("stroke".into()),
                Rec::Color(ColorRec::Rgb(0., 0., 0.)),
                Rec::Stroke(StrokeRec { color: 2, dashes: 0, width: 1.0, arrows: [0, 0], patterned: false, postscript: false }),
                Rec::Pairs { parent: 0, pairs: vec![(1, 3)] },
                Rec::Path { style: 0, closed: true, even_odd: false, nodes: square.to_vec() },
                envelope(0, Some(corners), true),
                envelope(4, Some(corners), false),
                envelope(0, None, true),
            ],
        };
        // A quarter turn, twice as large, and moved.
        let matrix = [0.0, -2.0, 30.0, 2.0, 0.0, 40.0];
        let bent = "perspective envelopes with bent sides were drawn from their four corners";
        let painted = "the fill or stroke of a perspective envelope was left out";
        let unused = "art was drawn without its perspective, because its envelope could not be used";
        for (id, wanted, notes) in [(6, corners, vec![]), (7, corners, vec![bent, painted]), (8, square.map(|n| n.a), vec![unused])] {
            let mut builder = Builder::new(&file, &Limits::default());
            let items = builder.one(id, matrix).expect("a square");
            let [Item::Path(path)] = items.as_slice() else { panic!("{id}: {items:?}") };
            let sub = &path.subpaths[0];
            let found = [sub.start, sub.cubics[0][2], sub.cubics[1][2], sub.cubics[2][2]];
            for (found, wanted) in found.iter().zip(wanted) {
                let wanted = apply(matrix, wanted);
                assert!((found[0] - wanted[0]).hypot(found[1] - wanted[1]) < 1e-6, "{id}: {found:?} {wanted:?}");
            }
            assert_eq!(builder.notes.keys().collect::<Vec<_>>(), notes, "{id}");
        }
    }

    #[test]
    fn a_clip_group_that_loses_its_art_still_sizes_the_envelope_around_it() {
        let square = |side| Rec::Shape(ShapeRec::Rect { style: 0, xform: 0, b: [0.0, 0.0, side, side], rx: 0.0, ry: 0.0 });
        let group = |elements, clip| Rec::Group { style: 0, elements, xform: 0, clip };
        let corners = Some([[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]);
        // Square 1 is beside clip group 5, whose clipping path 2 is twice as wide and whose only art is a movie.
        let file = RawFile {
            version: 10,
            block_id: 0,
            props_id: 0,
            fallback: None,
            names: vec![],
            recs: vec![
                square(10.0),
                square(20.0),
                Rec::Movie,
                Rec::List { ids: vec![2, 3] },
                group(4, true),
                Rec::List { ids: vec![1, 5] },
                group(6, false),
                Rec::Perspective(PerspectiveRec { style: 0, art: 7, corners, plain: true }),
            ],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        let items = builder.one(8, IDENTITY).expect("within the budgets");
        let [Item::Group(kids)] = items.as_slice() else { panic!("{items:?}") };
        // Without its art, the clip group is the path it was clipped by.
        let [Item::Path(shape), Item::Path(_)] = kids.as_slice() else { panic!("{kids:?}") };
        let found = outline_bounds(&shape.subpaths, Affine::IDENTITY).expect("an outline");
        assert!((found.width() - 50.0).abs() < 1e-6 && (found.height() - 50.0).abs() < 1e-6, "half of the envelope: {found:?}");
    }

    #[test]
    fn custom_strokes_use_the_same_width_rules_as_basic_strokes() {
        for width in [-2.0, 3.0, f64::NAN] {
            let file = RawFile {
                version: 11,
                block_id: 0,
                props_id: 0,
                fallback: None,
                names: vec![],
                recs: vec![
                    Rec::Color(ColorRec::Rgb(0., 0., 0.)),
                    Rec::Fill(FillRec::Custom { color: 1, width: Some(width) }),
                    Rec::Stroke(StrokeRec { color: 1, dashes: 0, width, arrows: [0, 0], patterned: false, postscript: false }),
                ],
            };
            let mut builder = Builder::new(&file, &Limits::default());
            let custom = builder.stroke_of(2).unwrap();
            assert!(custom.width.is_finite() && custom.width >= 0.0);
            assert_eq!(custom, builder.stroke_of(3).unwrap());
        }
    }

    /// Record 1 is a three-sided arrowhead, and record 2 a stroke with `arrows` at its ends.
    fn arrow_file(arrows: [u32; 2]) -> RawFile {
        let nodes = [[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.5]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
        RawFile {
            version: 9,
            block_id: 0,
            props_id: 0,
            fallback: None,
            names: vec![],
            recs: vec![
                Rec::Arrow(ArrowRec { nodes: Some(nodes), kind: 5 }),
                Rec::Stroke(StrokeRec { color: 0, dashes: 0, width: 1.0, arrows, patterned: false, postscript: false }),
            ],
        }
    }

    fn line(closed: bool) -> Subpath {
        Subpath { start: [0.0, 0.0], cubics: vec![line_to([10.0, 0.0])], closed }
    }

    #[test]
    fn arrowheads_past_the_segment_limit_are_left_off() {
        let file = arrow_file([1, 1]);
        for (max_geometry, shown) in [(6, [true, true]), (5, [true, false]), (2, [false, false])] {
            let mut builder = Builder::new(&file, &Limits { max_geometry, ..Limits::default() });
            let heads = builder.arrowheads(2, &[line(false)]);
            assert_eq!(heads.map(|head| head.is_some()), shown, "{max_geometry}");
            let lost = shown.iter().filter(|shown| !**shown).count();
            assert_eq!(builder.notes.get("arrowheads past the safety limit were left off").copied().unwrap_or(0), lost, "{max_geometry}");
            assert_eq!(builder.geometry, max_geometry, "the paths keep their own limit");
        }
    }

    /// Each step of a blend counts the arrowheads of its strokes, so a stroke must not hold one that the
    /// document has no room for.
    #[test]
    fn strokes_hold_only_arrowheads_that_a_document_has_room_for() {
        let corners = |tip: f64, back: f64, side: f64| vec![[back, side], [tip, 0.0], [back, -side]];
        let many = |n: usize| [[0.0, 0.25], [1.0, 0.0]].into_iter().cycle().take(n).collect::<Vec<_>>();
        // One unit is four line widths, and an arrowhead has room for 64 from its tip.
        for (what, art, fits) in [
            ("ahead", corners(15.75, 0.0, 0.5), true),
            ("too far ahead", corners(16.25, 1.0, 0.5), false),
            ("behind", corners(-1.0, -15.75, 0.5), true),
            ("too far behind", corners(-1.0, -16.25, 0.5), false),
            ("too long", corners(8.0, -8.25, 0.5), false),
            ("wide", corners(1.0, 0.0, 15.75), true),
            ("too wide", corners(1.0, 0.0, 16.25), false),
            ("many points", many(4096), true),
            ("too many points", many(4097), false),
        ] {
            let nodes = art.into_iter().map(|a| Node3 { a, cin: a, cout: a }).collect();
            let mut file = arrow_file([0, 1]);
            file.recs[0] = Rec::Arrow(ArrowRec { nodes: Some(nodes), kind: 5 });
            let mut builder = Builder::new(&file, &Limits::default());
            let heads = builder.arrowheads(2, &[line(false)]);
            assert_eq!(heads.map(|head| head.is_some()), [false, fits], "{what}");
            let lost = builder.notes.get("arrowheads that are too large or have too many points were left off");
            assert_eq!(lost.copied().unwrap_or(0), usize::from(!fits), "{what}");
        }
    }

    #[test]
    fn an_arrowhead_id_without_art_leaves_that_end_plain_with_a_warning() {
        for missing in [2, 9] {
            let file = arrow_file([missing, 1]);
            let mut builder = Builder::new(&file, &Limits::default());
            let heads = builder.arrowheads(2, &[line(false)]);
            assert_eq!(heads.map(|head| head.is_some()), [false, true], "record {missing}");
            assert_eq!(builder.notes.get("arrowheads whose art could not be read were left off"), Some(&1), "record {missing}");
        }
    }

    #[test]
    fn a_line_without_a_width_keeps_its_arrowheads_for_the_steps_of_a_blend() {
        let mut file = arrow_file([1, 1]);
        if let Some(Rec::Stroke(stroke)) = file.recs.last_mut() {
            stroke.width = 0.0;
        }
        let mut builder = Builder::new(&file, &Limits::default());
        assert_eq!(builder.arrowheads(2, &[line(false)]).map(|head| head.is_some()), [true, true]);
    }

    #[test]
    fn a_compound_path_has_arrowheads_at_its_outer_ends_only() {
        let file = arrow_file([1, 1]);
        let dot = Subpath { cubics: vec![], ..line(false) };
        for (subpaths, shown, warns) in [
            (vec![line(false), line(false)], [true, true], true),
            (vec![line(true), line(false)], [false, true], true),
            (vec![line(false), line(true)], [true, false], true),
            (vec![line(true), line(true)], [false, false], false),
            (vec![dot.clone(), line(false), dot], [true, true], false),
        ] {
            let mut builder = Builder::new(&file, &Limits::default());
            let heads = builder.arrowheads(2, &subpaths);
            assert_eq!(heads.map(|head| head.is_some()), shown, "{subpaths:?}");
            assert_eq!(builder.notes.keys().any(|note| note.starts_with("a compound path has arrowheads only")), warns, "{subpaths:?}");
        }
    }

    #[test]
    fn shared_font_keeps_each_character_styles_overrides() {
        let reference = |id, num| Prop { kind: 2, id, num };
        let size = |id, points| Prop { kind: 0, id, num: points << 16 };
        let file = RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Str("Shared".into()),
                Rec::Props(vec![reference(0x0E39, 1), size(0x0E24, 12u32)]),
                Rec::Props(vec![reference(0x16C1, 2), size(0x1734, 18u32)]),
                Rec::Props(vec![reference(0x16C1, 2)]),
            ],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        let first = builder.text_style(3);
        let second = builder.text_style(4);
        assert_eq!(first.0, "Shared");
        assert_eq!(second.0, first.0);
        assert!(first.1 > second.1);
        assert_eq!(builder.fonts.len(), 1);
    }

    #[test]
    fn shared_parent_paint_is_resolved_once_with_independent_child_overrides() {
        let file = RawFile {
            version: 11,
            names: ["MName", "MName", "PropLst", "PropLst", "PropLst"].map(Into::into).to_vec(),
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Str("fill".into()),
                Rec::Str("stroke".into()),
                Rec::Pairs { parent: 0, pairs: vec![(1, 6), (2, 7)] },
                Rec::Pairs { parent: 3, pairs: vec![(1, 8)] },
                Rec::Pairs { parent: 3, pairs: vec![(2, 9)] },
            ],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        assert_eq!(builder.styles(4).unwrap(), (8, 7, 0));
        assert_eq!(builder.styles(5).unwrap(), (6, 9, 0));
        assert_eq!(builder.style_parts.len(), 3);
    }
    #[test]
    fn leading_blank_paragraphs_and_unstyled_prefixes_keep_their_positions() {
        use crate::records::ParaRec;
        let file = RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Str(String::new()),
                Rec::Paragraph(ParaRec { block: 1, runs: vec![] }),
                Rec::Str("ABC".into()),
                Rec::Paragraph(ParaRec { block: 3, runs: vec![(2, 6)] }),
                Rec::Story { paras: vec![2, 2, 4, 2, 4] },
                Rec::Props(vec![Prop { kind: 0, id: 0x1734, num: 20 << 16 }]),
            ],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        let runs = builder.runs(5, 0).unwrap();
        assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<String>(), "\n\nABC\n\nABC");
        assert!(runs.first().unwrap().size < runs.last().unwrap().size);
    }
    #[test]
    fn source_mask_survives_content_fills_and_missing_first_children() {
        let shape = |style| Rec::Shape(ShapeRec::Rect { style, xform: 0, b: [0., 0., 10., 10.], rx: 0., ry: 0. });
        let file = RawFile {
            version: 11,
            names: vec!["MName".into(), "MName".into()],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Str("contents".into()),
                Rec::Str("fill".into()),
                Rec::Pairs { parent: 0, pairs: vec![(1, 5), (2, 6)] },
                shape(3),
                shape(7),
                Rec::Fill(FillRec::Solid(8)),
                Rec::Pairs { parent: 0, pairs: vec![(2, 6)] },
                Rec::Color(ColorRec::Rgb(0., 0., 0.)),
                Rec::List { ids: vec![4, 5] },
                Rec::List { ids: vec![0, 5] },
                Rec::List { ids: vec![4] },
            ],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        let ordinary = builder.one(4, IDENTITY).unwrap();
        assert!(matches!(ordinary.as_slice(), [Item::ClipGroup { .. }]));
        assert!(builder.notes.is_empty());
        let clipped = builder.clip_source(9, IDENTITY).unwrap();
        assert!(builder.notes.contains_key("content fills were left unfilled"), "the art in the contents of the mask itself");
        assert!(matches!(clipped.as_slice(), [Item::ClipGroup { children, .. }] if children.len() == 1));
        let missing = builder.clip_source(10, IDENTITY).unwrap();
        assert!(matches!(missing.as_slice(), [Item::Group(children)] if matches!(children.as_slice(), [Item::Path(_)])));
        assert!(builder.notes.contains_key("a clipping mask could not be imported"));
        let painted = builder.clip_source(11, IDENTITY).unwrap();
        assert!(matches!(painted.as_slice(), [Item::Path(path)] if path.fill == Fill::Solid(rgba(0., 0., 0., 1.))));
    }

    #[test]
    fn a_shape_keeps_unpainted_content_and_warns_when_there_is_none() {
        let file = RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Shape(ShapeRec::Rect { style: 0, xform: 0, b: [0., 0., 5., 5.], rx: 0., ry: 0. }),
                // A picture that cannot be read, alone and beside the unpainted shape.
                Rec::Image(ImageRec { style: 0, data: 0, link: 0, xform: 0, b: [0., 0., 20., 10.], transparent: false }),
                Rec::List { ids: vec![2, 1] },
                Rec::Group { style: 0, elements: 3, xform: 0, clip: false },
                Rec::List { ids: vec![2] },
                Rec::Group { style: 0, elements: 5, xform: 0, clip: false },
            ],
        };
        let black = rgba(0., 0., 0., 1.);
        let path = Path {
            subpaths: vec![rect_sub([0., 0., 10., 10.], 0., 0.).unwrap()],
            even_odd: false,
            fill: Fill::Solid(black),
            stroke: Some(Stroke { color: black, width: 1., dash: vec![], start_arrow: None, end_arrow: None }),
        };
        let unpainted = Builder::new(&file, &Limits::default()).one(1, IDENTITY).unwrap();
        assert!(matches!(unpainted.as_slice(), [Item::Path(path)] if path.fill == Fill::None && path.stroke.is_none()), "{unpainted:?}");
        for (content, inside) in [(1, Some(unpainted.clone())), (4, Some(vec![Item::Group(unpainted)])), (2, None), (6, None)] {
            let mut builder = Builder::new(&file, &Limits::default());
            let result = builder.with_content(path.clone(), false, content, IDENTITY).unwrap();
            assert_eq!(builder.notes.contains_key("content fills were left unfilled"), inside.is_none(), "record {content}: {:?}", builder.notes);
            let expected = match inside {
                Some(children) => Item::ClipGroup { clip: path.clone(), children },
                None => Item::Path(path.clone()),
            };
            assert_eq!(result, expected, "record {content}");
        }
    }

    /// Records 1 and 2 are pieces of 4 and 2 bytes. Lists: 3 names both, 4 repeats the first, 5
    /// names a record that is not a piece, and 6 is empty.
    fn image_pieces() -> RawFile {
        RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                Rec::Data(vec![1, 2, 3, 4].into()),
                Rec::Data(vec![5, 6].into()),
                Rec::DataList(vec![1, 2]),
                Rec::DataList(vec![1, 1, 1]),
                Rec::DataList(vec![1, 3]),
                Rec::DataList(vec![]),
            ],
        }
    }

    #[test]
    fn an_image_that_cannot_be_read_is_left_out_with_the_reason() {
        let file = image_pieces();
        let b = [0., 0., 20., 10.];
        for (data, b, matrix, note) in [
            (0, b, IDENTITY, "placed images that name no file were left out"),
            (1, b, IDENTITY, "placed images with missing data were left out"),
            (5, b, IDENTITY, "placed images with missing data were left out"),
            (6, b, IDENTITY, "placed images with missing data were left out"),
            (3, [0., 0., 0., 10.], IDENTITY, "placed images without a size were left out"),
            (3, [0., 0., 20., -10.], IDENTITY, "placed images without a size were left out"),
            (3, b, [1., 1., 0., 1., 1., 0.], "placed images without a size were left out"),
            (3, b, [f64::MAX, 0., 0., 0., f64::MAX, 0.], "placed images without a size were left out"),
        ] {
            let mut builder = Builder::new(&file, &Limits::default());
            assert_eq!(builder.image_item(ImageRec { style: 0, data, link: 0, xform: 0, b, transparent: false }, matrix).unwrap(), None, "{note}");
            assert_eq!(builder.notes.keys().collect::<Vec<_>>(), [note], "list {data}, {b:?}, {matrix:?}");
        }
    }

    #[test]
    fn joined_image_files_stop_at_the_budget_and_repeats_are_free() {
        let file = image_pieces();
        let mut builder = Builder::new(&file, &Limits { max_decompressed: 10, ..Limits::default() });
        let image = |data| ImageRec { style: 0, data, link: 0, xform: 0, b: [0., 0., 20., 10.], transparent: false };
        for _ in 0..3 {
            let Some(Item::Image(joined)) = builder.image_item(image(3), IDENTITY).unwrap() else { panic!("the image fits") };
            assert_eq!(joined.file, ImageFile::Stored(Arc::new(vec![1, 2, 3, 4, 5, 6])));
        }
        assert_eq!(builder.image_budget, 4);
        assert_eq!(builder.image_item(image(4), IDENTITY).unwrap(), None);
        assert!(builder.notes.contains_key("placed images past the safety limit were left out"));
        assert_eq!(builder.image_budget, 4);
    }

    #[test]
    fn each_linked_image_spends_its_name_and_path() {
        let mut file = image_pieces();
        file.recs.extend([Rec::Str("logo.tif".into()), Rec::LinkedFile { name: 7, path: Some("/art/logo.tif".into()) }]);
        // The name and the path take 21 bytes together.
        let mut builder = Builder::new(&file, &Limits { max_decompressed: 43, ..Limits::default() });
        let image = ImageRec { style: 0, data: 0, link: 8, xform: 0, b: [0., 0., 20., 10.], transparent: false };
        let drawn = [(); 3].map(|()| builder.image_item(image, IDENTITY).unwrap().is_some());
        assert_eq!(drawn, [true, true, false]);
        assert_eq!(builder.notes.keys().collect::<Vec<_>>(), ["placed images past the safety limit were left out"]);
    }

    #[test]
    fn links_that_share_a_name_look_through_it_once_and_keep_their_own_paths() {
        let mut file = image_pieces();
        let link = |name, path: &str| Rec::LinkedFile { name, path: Some(path.into()) };
        file.recs.extend([
            Rec::Str("logo.tif".into()),
            Rec::Str("a\nb.tif".into()),
            link(7, "/one/logo.tif"),
            link(7, "/two/logo.tif"),
            link(7, "/two/other.tif"),
            link(8, "/one/a"),
            link(8, "/two/a"),
        ]);
        let mut builder = Builder::new(&file, &Limits::default());
        for (id, path) in [(9, Some("/one/logo.tif")), (10, Some("/two/logo.tif")), (11, None)] {
            let expected = LinkedFile { name: "logo.tif".into(), path: path.map(str::to_string) };
            assert_eq!(builder.linked_file(id), Ok(ImageFile::Linked(expected)), "record {id}");
        }
        for id in [12, 13] {
            assert_eq!(builder.linked_file(id), Err("placed images that name no file were left out"), "record {id}");
        }
        assert_eq!(builder.link_names, HashMap::from([(7, Some("logo.tif")), (8, None)]), "a name that is refused is kept too");
        // A kept answer is used in place of the text.
        builder.link_names.insert(7, None);
        builder.links.clear();
        assert!(builder.linked_file(9).is_err());
    }

    #[test]
    fn a_compound_path_is_painted_with_its_own_style_before_a_nested_one() {
        let path = |style| Rec::Path { style, closed: true, even_odd: false, nodes: vec![] };
        let file = RawFile {
            recs: vec![
                path(0),
                path(21),
                Rec::List { ids: vec![2] },
                Rec::Composite { style: 22, elements: 3 },
                Rec::List { ids: vec![4, 1] },
                path(23),
                Rec::List { ids: vec![4, 6] },
            ],
            ..image_pieces()
        };
        for (style, list, paint, paths) in [(30, 5, 30, vec![2, 1]), (0, 5, 21, vec![2, 1]), (30, 7, 23, vec![2, 6])] {
            let mut found = Vec::new();
            assert_eq!(Builder::new(&file, &Limits::default()).compound_paths(style, list, &mut found).unwrap(), paint, "style {style}, list {list}");
            assert_eq!(found, paths);
        }
    }

    /// Lists 3 and 6 hold the same six bytes, cut in different places. List 7 differs in one byte.
    fn repeated_pictures() -> RawFile {
        let mut file = image_pieces();
        file.recs = vec![
            Rec::Data(vec![1, 2, 3, 4].into()),
            Rec::Data(vec![5, 6].into()),
            Rec::DataList(vec![1, 2]),
            Rec::Data(vec![1, 2, 3].into()),
            Rec::Data(vec![4, 5, 6].into()),
            Rec::DataList(vec![4, 5]),
            Rec::DataList(vec![4, 8]),
            Rec::Data(vec![4, 5, 7].into()),
        ];
        file
    }

    #[test]
    fn a_picture_stored_twice_is_joined_once() {
        let file = repeated_pictures();
        let mut builder = Builder::new(&file, &Limits { max_decompressed: 12, ..Limits::default() });
        assert_eq!(builder.image_budget, 15, "the pieces in the drawing hold 15 bytes");
        let first = builder.join_pieces(3).unwrap();
        let again = builder.join_pieces(6).unwrap();
        assert!(Arc::ptr_eq(&first, &again), "one file for both lists");
        assert_eq!(builder.image_budget, 9, "the copy is not charged");
        let other = builder.join_pieces(7).unwrap();
        assert_eq!(*other, [1, 2, 3, 4, 5, 7]);
        assert_eq!(builder.image_budget, 3);
    }

    #[test]
    fn a_spent_compare_budget_joins_the_picture_again() {
        let file = repeated_pictures();
        let mut builder = Builder::new(&file, &Limits { max_stream: 66, ..Limits::default() });
        let first = builder.join_pieces(3).unwrap();
        let again = builder.join_pieces(6).unwrap();
        assert_eq!(first, again);
        assert!(!Arc::ptr_eq(&first, &again), "comparing the first piece costs 67");
        assert_eq!(builder.compare_budget, 66);
    }

    #[test]
    fn a_shape_can_be_filled_with_a_placed_image() {
        let mut file = image_pieces();
        file.recs.push(Rec::Image(ImageRec { style: 0, data: 3, link: 0, xform: 0, b: [0., 0., 20., 10.], transparent: false }));
        let mut builder = Builder::new(&file, &Limits::default());
        let fill = Fill::Solid(rgba(1., 0., 0., 1.));
        let path = Path { subpaths: vec![rect_sub([0., 0., 10., 10.], 0., 0.).unwrap()], even_odd: false, fill, stroke: None };
        let Item::ClipGroup { clip, children } = builder.with_content(path.clone(), false, 7, IDENTITY).unwrap() else { panic!("a clip group") };
        assert_eq!(clip, path, "the shape keeps its own fill for an image that cannot be decoded");
        assert!(matches!(children.as_slice(), [Item::Image(_)]));
        assert!(builder.notes.is_empty(), "{:?}", builder.notes);
    }

    #[test]
    fn a_placed_image_carries_the_solid_fill_of_its_style() {
        let mut file = image_pieces();
        file.recs.extend([
            Rec::Str("fill".into()),
            Rec::Color(ColorRec::Rgb(1., 0., 0.)),
            Rec::Fill(FillRec::Solid(8)),
            Rec::Pairs { parent: 0, pairs: vec![(7, 9)] },
        ]);
        file.names = vec!["Data".into(); 6];
        file.names.push("MName".into());
        let mut builder = Builder::new(&file, &Limits::default());
        for (style, color) in [(10, Some(rgba(1., 0., 0., 1.))), (0, None)] {
            let image = ImageRec { style, data: 3, link: 0, xform: 0, b: [0., 0., 20., 10.], transparent: false };
            let Some(Item::Image(image)) = builder.image_item(image, IDENTITY).unwrap() else { panic!("an image") };
            assert_eq!(image.color, color);
        }
    }

    #[test]
    fn overflowing_shape_transforms_warn_and_refund_geometry() {
        let file = RawFile { version: 11, names: vec![], block_id: 0, props_id: 0, fallback: None, recs: vec![] };
        let mut builder = Builder::new(&file, &Limits::default());
        let shape = ShapeRec::Rect { style: 0, xform: 0, b: [4., 4., 8., 8.], rx: 0., ry: 0. };
        let matrix = [f64::MAX / 2., 0., 0., 0., f64::MAX / 2., 0.];
        let geometry = builder.geometry;
        assert!(builder.shape_item(&shape, matrix).unwrap().is_none());
        assert_eq!(builder.geometry, geometry);
        assert!(builder.notes.contains_key("non-finite shape coordinates were left out"));
        assert!(builder.shape_item(&shape, IDENTITY).unwrap().is_some());
    }

    #[test]
    fn overflowing_text_origins_do_not_expand_the_story() {
        let file = RawFile {
            version: 11,
            names: vec![],
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![Rec::Str("Ink".into()), Rec::Paragraph(crate::records::ParaRec { block: 1, runs: vec![] }), Rec::Story { paras: vec![2] }],
        };
        let mut builder = Builder::new(&file, &Limits::default());
        let matrix = [f64::MAX / 2., 0., 0., 0., f64::MAX / 2., 0.];
        let column = crate::records::TextRec {
            xform: 0,
            text: 3,
            attrs: 0,
            props: vec![Prop { kind: 0, id: 0x134C, num: 4 << 16 }, Prop { kind: 0, id: 0x13DC, num: 4 << 16 }],
        };
        let text_budget = builder.text_budget;
        assert!(builder.text_item(1, &column, matrix).unwrap().is_none());
        assert_eq!(builder.text_budget, text_budget);
        assert!(builder.notes.contains_key("non-finite text coordinates were left out"));
        assert!(builder.text_item(1, &column, IDENTITY).unwrap().is_some());
    }

    /// Record 1 is `line`, record 4 a story that reads "Ink", and record 5 a `TFOnPath`.
    fn path_text_file(line: Rec) -> RawFile {
        RawFile {
            version: 11,
            names: ["Path", "TextBlok", "Paragraph", "TString", "TFOnPath"].map(Into::into).to_vec(),
            block_id: 0,
            props_id: 0,
            fallback: None,
            recs: vec![
                line,
                Rec::Str("Ink".into()),
                Rec::Paragraph(crate::records::ParaRec { block: 2, runs: vec![] }),
                Rec::Story { paras: vec![3] },
            ],
        }
    }

    fn line_through(points: &[[f64; 2]], closed: bool) -> Rec {
        let nodes = points.iter().map(|&a| Node3 { a, cin: a, cout: a }).collect();
        Rec::Path { style: 0, closed, even_odd: false, nodes }
    }

    fn on_line(props: Vec<Prop>) -> TextRec {
        TextRec { xform: 0, text: 4, attrs: 0, props }
    }

    fn line_id(num: u32) -> Prop {
        Prop { kind: 2, id: 0x13D1, num }
    }

    #[test]
    fn a_text_line_lands_where_the_groups_matrix_puts_the_path() {
        let points = [[10.0, 20.0], [40.0, 20.0], [40.0, 60.0]];
        let turned_and_mirrored = [0.0, -2.0, 30.0, -1.0, 0.5, 40.0];
        for closed in [false, true] {
            let file = path_text_file(line_through(&points, closed));
            let mut builder = Builder::new(&file, &Limits::default());
            let Some(Item::Text(t)) = builder.text_item(5, &on_line(vec![line_id(1)]), turned_and_mirrored).unwrap() else { panic!("text") };
            let line = t.path.expect("a path");
            assert_eq!(line.closed, closed);
            assert_eq!([t.x, t.y], apply(turned_and_mirrored, points[0]));
            let placed: Vec<_> = std::iter::once(line.start)
                .chain(line.cubics.iter().map(|c| c[2]))
                .map(|p| [t.x + t.axes[0] * p[0] + t.axes[2] * p[1], t.y + t.axes[1] * p[0] + t.axes[3] * p[1]])
                .collect();
            let back = closed.then_some(points[0]);
            let want: Vec<_> = points.into_iter().chain(back).map(|p| apply(turned_and_mirrored, p)).collect();
            assert_eq!(placed, want);
        }
    }

    #[test]
    fn text_without_a_usable_path_goes_to_the_first_pages_corner() {
        let straight = || line_through(&[[900.0, 900.0], [950.0, 900.0]], false);
        for (what, line, props) in [
            ("no id", straight(), vec![]),
            ("an id past the records", straight(), vec![line_id(77)]),
            ("an id of another record", straight(), vec![line_id(2)]),
            ("a path with no nodes", line_through(&[], false), vec![line_id(1)]),
            ("a path with no length", line_through(&[[900.0, 900.0], [900.0, 900.0]], true), vec![line_id(1)]),
        ] {
            let file = path_text_file(line);
            let mut builder = Builder::new(&file, &Limits::default());
            builder.corner = Some([300.0, 50.0]);
            let Some(Item::Text(t)) = builder.text_item(5, &on_line(props), [1.0, 0.0, -5000.0, 0.0, -1.0, 5000.0]).unwrap() else {
                panic!("{what}")
            };
            assert_eq!((t.x, t.path), (300.0, None), "{what}");
            assert_eq!(t.y, 50.0 + t.runs[0].size, "{what}");
            assert!(builder.notes.contains_key("text whose path could not be read was placed at the top left of the first page"), "{what}");
        }
    }

    #[test]
    fn an_envelope_warns_when_it_loses_art_and_leaves_page_text_in_its_corner() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let envelope = |art, corners| Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true });
        let group = |elements| Rec::Group { style: 0, elements, xform: 0, clip: false };
        let mut file = path_text_file(line_through(&[], false));
        // A square with text that lost its path (9), or with a movie (13).
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            line_through(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], true),
            Rec::Movie,
            Rec::List { ids: vec![5, 6] },
            group(8),
            envelope(9, corners),
            envelope(10, corners),
            envelope(9, None),
            Rec::List { ids: vec![6, 7] },
            group(13),
            envelope(14, corners),
            envelope(6, corners),
        ]);
        let fitted = "perspective envelopes were fitted without art that was left out or text without a size, so the art can be too large";
        for (id, text, warns) in [(10, true, true), (11, true, true), (12, true, false), (15, false, true), (16, false, false)] {
            let mut builder = Builder::new(&file, &Limits::default());
            builder.corner = Some([300.0, 50.0]);
            let mut items = builder.one(id, [1.0, 0.0, 7.0, 0.0, -1.0, 500.0]).unwrap();
            if text {
                let Some(Item::Text(t)) = items.pop() else { panic!("{id}: {items:?}") };
                assert_eq!(([t.x, t.y], t.axes), ([300.0, 50.0 + t.runs[0].size], [1.0, 0.0, 0.0, 1.0]), "{id}");
            }
            assert!(matches!(items.as_slice(), [Item::Group(_) | Item::Path(_)]), "{id}: {items:?}");
            assert_eq!(builder.notes.contains_key(fitted), warns, "{id}: {:?}", builder.notes);
        }

        // The text of an envelope that is left out is not drawn.
        let mut builder = Builder::new(&file, &Limits::default());
        builder.projected = 0;
        assert!(builder.one(10, IDENTITY).unwrap().is_empty());
        assert!(builder.notes.contains_key(ENVELOPE_PAST_LIMIT), "{:?}", builder.notes);
        assert!(!builder.notes.contains_key(PATHLESS_TEXT), "{:?}", builder.notes);
    }

    /// Text that lost its path keeps its place on the page, and the clipping paths around it go through
    /// the envelope with the art.
    #[test]
    fn page_text_of_an_envelope_stays_in_its_clip_groups() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let envelope = |art, corners| Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true });
        let square = |from: f64, to: f64| line_through(&[[from, from], [to, from], [to, to], [from, to]], true);
        let clip_group = |elements| Rec::Group { style: 0, elements, xform: 0, clip: true };
        let mut file = path_text_file(line_through(&[], false));
        // Record 5 is the text. The first object of each list is the clipping path.
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            square(0.0, 10.0),
            square(2.0, 8.0),
            Rec::List { ids: vec![6, 7, 5] },
            clip_group(8),
            envelope(9, corners),
            envelope(9, None),
            envelope(10, corners),
            Rec::List { ids: vec![6, 5] },
            clip_group(13),
            envelope(14, corners),
            Rec::List { ids: vec![7, 14, 5] },
            clip_group(16),
            envelope(17, corners),
            envelope(15, Some([[0.0, 0.0], [100.0, 20.0], [100.0, 60.0], [0.0, 80.0]])),
        ]);
        let run = |id| {
            let mut builder = Builder::new(&file, &Limits::default());
            builder.corner = Some([300.0, 50.0]);
            let items = builder.one(id, IDENTITY).unwrap();
            assert!(!builder.notes.contains_key("perspective envelopes without art were left out"), "{id}: {:?}", builder.notes);
            (items, builder.notes.get(PATHLESS_TEXT).copied())
        };
        let in_place = |item: &Item| matches!(item, Item::Text(t) if [t.x, t.y] == [300.0, 50.0 + t.runs[0].size]);
        let at_corner = |clip: &Path| {
            let [x, y] = clip.subpaths[0].start;
            (x - 50.0).hypot(y - 10.0) < 1e-6
        };
        // With other art in the clip group: in an envelope (10), in one that cannot be used (11), and in
        // two envelopes (12).
        for id in [10, 11, 12] {
            let (items, warned) = run(id);
            let [Item::ClipGroup { clip: around, children: art }, Item::ClipGroup { clip, children: texts }] = items.as_slice() else {
                panic!("{id}: {items:?}")
            };
            assert!(matches!(art.as_slice(), [Item::Path(_)]), "{id}: {art:?}");
            assert!(matches!(texts.as_slice(), [text] if in_place(text)), "{id}: {texts:?}");
            assert_eq!(clip.subpaths, around.subpaths, "{id}");
            assert_eq!(at_corner(clip), id != 11, "{id}: {clip:?}");
            assert_eq!(warned, Some(1), "{id}");
        }
        // Without other art, in one clip group and in two. The clipping path itself stays, as a path.
        let (items, warned) = run(15);
        let [Item::Path(_), Item::ClipGroup { clip, children: texts }] = items.as_slice() else { panic!("{items:?}") };
        assert!(at_corner(clip) && matches!(texts.as_slice(), [text] if in_place(text)), "{items:?}");
        assert_eq!(warned, Some(1));
        // An envelope around the first one is fitted to the clipping path too.
        let (items, _) = run(19);
        let [_, Item::ClipGroup { clip, .. }] = items.as_slice() else { panic!("{items:?}") };
        let [x, y] = clip.subpaths[0].start;
        assert!(x.hypot(y) < 1e-6, "{clip:?}");
        let (items, warned) = run(18);
        let [_, Item::ClipGroup { clip, children }] = items.as_slice() else { panic!("{items:?}") };
        let [Item::ClipGroup { children: inner, .. }, text] = children.as_slice() else { panic!("{items:?}") };
        assert!(at_corner(clip) && in_place(text) && matches!(inner.as_slice(), [text] if in_place(text)), "{items:?}");
        assert_eq!(warned, Some(2));
    }

    #[test]
    fn a_closed_path_of_one_point_does_not_take_the_rest_of_its_compound_path_away() {
        // The horizon is 1.1 pt to the left of the square, and the point is behind it.
        let corners = Some([[0.0, 0.0], [100.0, 45.0], [100.0, 55.0], [0.0, 100.0]]);
        let recs = vec![
            line_through(&[[-30.0, 5.0]], true),
            line_through(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], true),
            Rec::List { ids: vec![1, 2] },
            Rec::Composite { style: 0, elements: 3 },
            Rec::Perspective(PerspectiveRec { style: 0, art: 4, corners, plain: true }),
            Rec::List { ids: vec![4, 2] },
            Rec::Group { style: 0, elements: 6, xform: 0, clip: true },
            Rec::Perspective(PerspectiveRec { style: 0, art: 7, corners, plain: true }),
            Rec::Group { style: 0, elements: 3, xform: 0, clip: true },
        ];
        let file = RawFile { version: 10, block_id: 0, props_id: 0, fallback: None, names: vec![], recs };
        let one = |id| Builder::new(&file, &Limits::default()).one(id, IDENTITY).unwrap();
        for id in [4, 5] {
            let items = one(id);
            assert!(matches!(items.as_slice(), [Item::Compound(path)] if path_segments(path) == 4), "{id}: {items:?}");
        }
        let clipped = one(8);
        let [Item::ClipGroup { clip, children }] = clipped.as_slice() else { panic!("{clipped:?}") };
        assert!(path_segments(clip) == 4 && matches!(children.as_slice(), [Item::Path(_)]), "{clipped:?}");
        // The point does not enlarge the box of the art, so the square still reaches the corner.
        let [x, y] = clip.subpaths[1].start;
        assert!(x.hypot(y) < 1e-6, "{clip:?}");
        // As a clipping path of its own the point hides the art, so it stays.
        let hidden = one(9);
        assert!(matches!(hidden.as_slice(), [Item::ClipGroup { children, .. }] if children.len() == 1), "{hidden:?}");
        assert!(one(1).is_empty(), "a point by itself draws nothing");
    }

    #[test]
    fn text_of_a_fill_or_mask_that_is_not_drawn_does_not_reach_the_page() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let envelope = |art| Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true });
        let square = |style| {
            let nodes = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
            Rec::Path { style, closed: true, even_odd: false, nodes }
        };
        let mut file = path_text_file(Rec::Str("contents".into()));
        file.names[0] = "MName".into();
        // Record 5 is text that lost its path. It is the fill of the square 7, the mask of the group
        // 11, and a part of the blend that is the mask of the group 15.
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            Rec::Pairs { parent: 0, pairs: vec![(1, 5)] },
            square(6),
            envelope(7),
            square(0),
            Rec::List { ids: vec![5, 9] },
            Rec::Group { style: 0, elements: 10, xform: 0, clip: true },
            envelope(11),
            Rec::Blend { lists: [10, 0, 0], steps: Some(3) },
            Rec::List { ids: vec![13, 9] },
            Rec::Group { style: 0, elements: 14, xform: 0, clip: true },
            envelope(15),
        ]);
        let mask = "a clipping mask could not be imported";
        for (id, warning) in [(8, "content fills were left unfilled"), (12, mask), (16, mask)] {
            let mut builder = Builder::new(&file, &Limits::default());
            let items = builder.one(id, IDENTITY).unwrap();
            assert!(matches!(items.as_slice(), [Item::Path(_) | Item::Group(_)]), "{id}: {items:?}");
            assert!(builder.notes.contains_key(warning), "{id}: {:?}", builder.notes);
            assert!(!builder.notes.contains_key(PATHLESS_TEXT), "{id}: {:?}", builder.notes);
        }
    }

    #[test]
    fn page_text_in_a_content_fill_is_not_the_fill() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let envelope = |art| Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true });
        let group = |elements| Rec::Group { style: 0, elements, xform: 0, clip: false };
        let shape = |style| Rec::Shape(ShapeRec::Rect { style, xform: 0, b: [0.0, 0.0, 10.0, 10.0], rx: 0.0, ry: 0.0 });
        // The square 21 is filled with the art, and has the solid fill 7 as well.
        for (what, art, drawn) in [
            ("the text", 5, false),
            ("an envelope of the text", 11, false),
            ("a group with an envelope of the text", 13, false),
            ("the text and a square", 16, true),
            ("an envelope of the text and a square", 17, true),
            ("a group with an envelope of the text, and a square", 19, true),
        ] {
            let mut file = path_text_file(Rec::Str("contents".into()));
            // Record 2 names the fill, and is the string of the text as well.
            file.names[0] = "MName".into();
            file.names[1] = "MName".into();
            file.recs[1] = Rec::Str("fill".into());
            file.recs.extend([
                Rec::Text(on_line(vec![])),
                Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0)),
                Rec::Fill(FillRec::Solid(6)),
                Rec::Pairs { parent: 0, pairs: vec![(2, 7)] },
                Rec::List { ids: vec![5] },
                group(9),
                envelope(10),
                Rec::List { ids: vec![11] },
                group(12),
                shape(8),
                Rec::List { ids: vec![5, 14] },
                group(15),
                envelope(16),
                Rec::List { ids: vec![11, 14] },
                group(18),
                Rec::Pairs { parent: 0, pairs: vec![(1, art), (2, 7)] },
                shape(20),
            ]);
            let mut builder = Builder::new(&file, &Limits::default());
            builder.corner = Some([300.0, 50.0]);
            let items = builder.one(21, IDENTITY).expect("within the budgets");
            assert_eq!(builder.notes.contains_key(PATHLESS_TEXT), drawn, "{what}: {:?}", builder.notes);
            assert_eq!(builder.notes.contains_key("content fills were left unfilled"), !drawn, "{what}: {:?}", builder.notes);
            assert!(builder.page_text.is_empty(), "{what}: {:?}", builder.page_text);
            if drawn {
                let [Item::Group(parts)] = items.as_slice() else { panic!("{what}: {items:?}") };
                let [Item::ClipGroup { children, .. }, Item::Text(text)] = parts.as_slice() else { panic!("{what}: {parts:?}") };
                assert!(has_drawable(children) && !has_unsized_text(children), "{what}: {children:?}");
                assert_eq!([text.x, text.y], [300.0, 50.0 + text.runs[0].size], "{what}");
            } else {
                let [Item::Path(path)] = items.as_slice() else { panic!("{what}: {items:?}") };
                assert_eq!(path.fill, Fill::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), "{what}");
            }
        }
    }

    #[test]
    fn page_text_of_a_drawn_content_fill_is_shown_whole() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let square = |style| {
            let nodes = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
            Rec::Path { style, closed: true, even_odd: false, nodes }
        };
        let mut file = path_text_file(Rec::Str("contents".into()));
        file.names[0] = "MName".into();
        file.names[1] = "MName".into();
        // The square 13 is filled with the group 11 of the text 5 and the red square 9. Record 2 names
        // the fill of that square, and is the string of the text as well.
        file.recs[1] = Rec::Str("fill".into());
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0)),
            Rec::Fill(FillRec::Solid(6)),
            Rec::Pairs { parent: 0, pairs: vec![(2, 7)] },
            square(8),
            Rec::List { ids: vec![5, 9] },
            Rec::Group { style: 0, elements: 10, xform: 0, clip: false },
            Rec::Pairs { parent: 0, pairs: vec![(1, 11)] },
            square(12),
            Rec::Perspective(PerspectiveRec { style: 0, art: 13, corners, plain: true }),
        ]);
        let mut builder = Builder::new(&file, &Limits::default());
        let items = builder.one(14, IDENTITY).unwrap();
        assert!(matches!(items.as_slice(), [Item::ClipGroup { .. }, Item::Text(_)]), "{items:?}");
        assert_eq!(builder.notes.get(PATHLESS_TEXT), Some(&1), "{:?}", builder.notes);
    }

    /// The square 14 is filled with `art`, which can hold the text 5 and the red square 9, half as wide.
    /// `more` starts at record 10 and ends before 13.
    fn filled_square(art: u32, more: [Rec; 3]) -> RawFile {
        let square = |style, side| Rec::Shape(ShapeRec::Rect { style, xform: 0, b: [0.0, 0.0, side, side], rx: 0.0, ry: 0.0 });
        let mut file = path_text_file(Rec::Str("contents".into()));
        // Record 2 names the fill of the red square, and is the string of the text as well.
        file.names[0] = "MName".into();
        file.names[1] = "MName".into();
        file.recs[1] = Rec::Str("fill".into());
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0)),
            Rec::Fill(FillRec::Solid(6)),
            Rec::Pairs { parent: 0, pairs: vec![(2, 7)] },
            square(8, 10.0),
        ]);
        file.recs.extend(more);
        file.recs.extend([Rec::Pairs { parent: 0, pairs: vec![(1, art)] }, square(13, 20.0)]);
        file
    }

    #[test]
    fn each_text_in_a_clip_group_of_a_content_fill_has_its_own_warning() {
        // The clip group 11 holds the red square and two texts, clipped by the red square.
        let file = filled_square(
            11,
            [Rec::List { ids: vec![9, 9, 5, 5] }, Rec::Group { style: 0, elements: 10, xform: 0, clip: true }, Rec::Str("unused".into())],
        );
        let mut builder = Builder::new(&file, &Limits::default());
        let items = builder.one(14, IDENTITY).expect("within the budgets");
        let [Item::Group(parts)] = items.as_slice() else { panic!("{items:?}") };
        let [Item::ClipGroup { clip: shape, children: art }, Item::ClipGroup { clip, children: texts }] = parts.as_slice() else {
            panic!("{parts:?}")
        };
        let [Item::ClipGroup { clip: around, children }] = art.as_slice() else { panic!("{art:?}") };
        assert!(matches!(children.as_slice(), [Item::Path(_)]), "{children:?}");
        assert!(clip.subpaths == around.subpaths && clip.subpaths != shape.subpaths, "the clip group of the text clips it, not the shape: {parts:?}");
        assert!(matches!(texts.as_slice(), [Item::Text(_), Item::Text(_)]), "{texts:?}");
        assert_eq!(builder.notes.get(PATHLESS_TEXT), Some(&2), "{:?}", builder.notes);
    }

    #[test]
    fn an_envelope_in_a_content_fill_spends_the_allowance_of_envelopes() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let envelope = Rec::Perspective(PerspectiveRec { style: 0, art: 9, corners, plain: true });
        let file = filled_square(10, [envelope, Rec::Str("unused".into()), Rec::Str("unused".into())]);
        let mut builder = Builder::new(&file, &Limits::default());
        let (geometry, room) = (builder.geometry, builder.envelope_room[1]);
        let items = builder.one(14, IDENTITY).expect("within the budgets");
        assert!(matches!(items.as_slice(), [Item::ClipGroup { children, .. }] if matches!(children.as_slice(), [Item::Path(_)])), "{items:?}");
        // Each square has four sides, and only the red one is in the envelope.
        assert_eq!((geometry - builder.geometry, room - builder.envelope_room[1]), (4, 4));
    }

    /// A mask that holds text is not drawn, so nothing is said about where its text went.
    #[test]
    fn text_in_a_mask_has_no_warning_of_its_own() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let left = Prop { kind: 0, id: 0x134C, num: 30 << 16 };
        for (what, props, note) in [
            ("no path", vec![], PATHLESS_TEXT),
            ("a stored frame", vec![left], "text whose path could not be read was placed at its stored frame"),
            ("a path", vec![line_id(1)], "text on a path with more than one line was joined into one line"),
        ] {
            let mut file = path_text_file(line_through(&[[0.0, 0.0], [90.0, 0.0]], false));
            file.recs[3] = Rec::Story { paras: vec![3, 3] };
            // The mask of the group 10 is the text 5, and that of the group 12 is the envelope 8,
            // which holds the text and the square 6.
            file.recs.extend([
                Rec::Text(on_line(props)),
                line_through(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], true),
                Rec::Group { style: 0, elements: 13, xform: 0, clip: false },
                Rec::Perspective(PerspectiveRec { style: 0, art: 7, corners, plain: true }),
                Rec::List { ids: vec![5, 6] },
                Rec::Group { style: 0, elements: 9, xform: 0, clip: true },
                Rec::List { ids: vec![8, 6] },
                Rec::Group { style: 0, elements: 11, xform: 0, clip: true },
                Rec::List { ids: vec![5, 6] },
            ]);
            for (id, masked) in [(5, false), (8, false), (10, true), (12, true)] {
                let mut builder = Builder::new(&file, &Limits::default());
                let items = builder.one(id, IDENTITY).unwrap();
                assert_eq!(builder.notes.contains_key(note), !masked, "{what}, {id}: {:?}", builder.notes);
                if masked {
                    assert!(matches!(items.as_slice(), [Item::Group(kids)] if matches!(kids.as_slice(), [Item::Path(_)])), "{what}, {id}: {items:?}");
                    assert!(builder.notes.contains_key("a clipping mask could not be imported"), "{what}, {id}: {:?}", builder.notes);
                    assert!(!builder.notes.keys().any(|note| note.starts_with("text ")), "{what}, {id}: {:?}", builder.notes);
                }
            }
        }
    }

    #[test]
    fn text_moved_out_of_a_blend_in_an_envelope_appears_once() {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        let mut file = path_text_file(line_through(&[], false));
        // The list that repeats the paths of the first object names the text as well.
        file.recs.extend([
            Rec::Text(on_line(vec![])),
            line_through(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], true),
            Rec::List { ids: vec![5, 6] },
            Rec::List { ids: vec![5] },
            Rec::List { ids: vec![6] },
            Rec::Blend { lists: [7, 8, 9], steps: Some(3) },
            Rec::Perspective(PerspectiveRec { style: 0, art: 10, corners, plain: true }),
        ]);
        for id in [10, 11] {
            let items = Builder::new(&file, &Limits::default()).one(id, IDENTITY).unwrap();
            assert_eq!(items.len(), 2, "{id}: {items:?}");
            assert_eq!(items.iter().filter(|item| matches!(item, Item::Text(_))).count(), 1, "{id}: {items:?}");
        }
    }

    #[test]
    fn a_blend_of_two_envelopes_keeps_its_steps_only_without_cut_curves() {
        let node = |a: [f64; 2], cout: [f64; 2]| Node3 { a, cin: a, cout };
        for (out, live) in [([0.0, 0.0], true), ([0.0, 10.0], false)] {
            let nodes = vec![node([0.0, 0.0], out), node([10.0, 0.0], [10.0, 0.0]), node([10.0, 10.0], [10.0, 10.0])];
            let envelope = |right: f64| {
                let corners = Some([[0.0, 0.0], [right, 20.0], [right, 70.0], [0.0, 90.0]]);
                Rec::Perspective(PerspectiveRec { style: 0, art: 1, corners, plain: true })
            };
            let recs = vec![
                Rec::Path { style: 0, closed: false, even_odd: false, nodes },
                envelope(100.0),
                envelope(30.0),
                Rec::List { ids: vec![2, 3] },
                Rec::Blend { lists: [4, 0, 0], steps: Some(3) },
            ];
            let file = RawFile { version: 10, block_id: 0, props_id: 0, fallback: None, names: vec![], recs };
            let mut builder = Builder::new(&file, &Limits::default());
            let items = builder.one(5, IDENTITY).unwrap();
            assert_eq!(matches!(items.as_slice(), [Item::Blend { steps: 3, .. }]), live, "{items:?}");
            assert_eq!(builder.notes.contains_key("blends were drawn without their steps"), !live);
        }
    }

    #[test]
    fn envelopes_spend_their_own_allowances() {
        let node = |a: [f64; 2], out: [f64; 2]| Node3 { a, cin: a, cout: out };
        let curve = vec![node([0.0, 0.0], [0.0, 10.0]), node([10.0, 0.0], [10.0, 0.0]), node([10.0, 10.0], [10.0, 10.0])];
        let corners = Some([[0.0, 0.0], [100.0, 20.0], [100.0, 70.0], [0.0, 90.0]]);
        // Record 1 is the art, and each envelope after it holds the record before it.
        let mut recs = vec![Rec::Path { style: 0, closed: true, even_odd: false, nodes: curve }];
        recs.extend((1..=40).map(|art| Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true })));
        let file = RawFile { version: 10, block_id: 0, props_id: 0, fallback: None, names: vec![], recs };
        let limits = Limits { max_geometry: 1000, max_items: 50, ..Limits::default() };
        let mut builder = Builder::new(&file, &limits);
        let items = builder.one(2, IDENTITY).unwrap();
        let [Item::Path(path)] = items.as_slice() else { panic!("{items:?}") };
        assert!(path.subpaths[0].cubics.len() > 3, "the curve was halved");
        assert_eq!(builder.geometry, 1000, "an envelope leaves the segments of other paths alone");
        assert_eq!(builder.envelope_room[1], 1000 / 4 - 3, "added pieces are counted apart");

        // Forty envelopes would project the path, its object and its three segments forty times.
        let mut builder = Builder::new(&file, &Limits::default());
        builder.projected = 100;
        assert!(builder.one(41, IDENTITY).unwrap().is_empty());
        assert!(builder.notes.contains_key(ENVELOPE_PAST_LIMIT), "{:?}", builder.notes);
    }

    /// The group in the envelope shows the square four times. It takes 9 visits and 16 segments, a quarter
    /// of the first limits. The layer around it takes 4 visits and 4 segments. The visit for the style of
    /// the envelope is past the first limits, and the art stays.
    #[test]
    fn an_envelope_past_a_limit_leaves_the_rest_of_the_drawing() {
        let nodes = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
        let corners = Some([[0.0, 0.0], [100.0, 20.0], [100.0, 70.0], [0.0, 90.0]]);
        let recs = vec![
            Rec::Path { style: 0, closed: true, even_odd: false, nodes },
            Rec::List { ids: vec![1; 4] },
            Rec::Group { style: 0, elements: 2, xform: 0, clip: false },
            Rec::Perspective(PerspectiveRec { style: 6, art: 3, corners, plain: true }),
            Rec::List { ids: vec![4, 1] },
            Rec::Pairs { parent: 0, pairs: vec![] },
        ];
        let file = RawFile { version: 10, block_id: 0, props_id: 0, fallback: None, names: vec![], recs };
        for (max_items, max_geometry, whole) in [(36, 64, true), (32, 64, false), (36, 60, false)] {
            let what = format!("{max_items} visits, {max_geometry} segments");
            let mut builder = Builder::new(&file, &Limits { max_items, max_geometry, ..Limits::default() });
            let items = builder.children(5, IDENTITY).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(matches!(items.as_slice(), [Item::Group(_), Item::Path(_)]), whole, "{what}: {items:?}");
            assert_eq!(matches!(items.as_slice(), [Item::Path(_)]), !whole, "{what}: {items:?}");
            assert_eq!(builder.notes.contains_key(ENVELOPE_PAST_LIMIT), !whole, "{what}: {:?}", builder.notes);
            assert_eq!((builder.budget, builder.geometry), (max_items - 4, max_geometry - 4), "{what}");
        }
    }

    #[test]
    fn path_text_without_a_path_keeps_a_stored_frame() {
        let file = path_text_file(line_through(&[], false));
        let left = || Prop { kind: 0, id: 0x134C, num: 30 << 16 };
        let top = || Prop { kind: 0, id: 0x13DC, num: 70 << 16 };
        for (props, corner) in [(vec![left(), top()], [30.0, 70.0]), (vec![left()], [30.0, 0.0]), (vec![top()], [0.0, 70.0])] {
            let mut builder = Builder::new(&file, &Limits::default());
            builder.corner = Some([300.0, 50.0]);
            let Some(Item::Text(t)) = builder.text_item(5, &on_line(props), IDENTITY).unwrap() else { panic!("text at {corner:?}") };
            assert_eq!([t.x, t.y], corner);
            assert!(builder.notes.contains_key("text whose path could not be read was placed at its stored frame"), "{:?}", builder.notes);
        }
    }

    #[test]
    fn overflowing_text_lines_do_not_expand_the_story() {
        let file = path_text_file(line_through(&[[4.0, 4.0], [8.0, 4.0]], false));
        let mut builder = Builder::new(&file, &Limits::default());
        let huge = [f64::MAX / 2.0, 0.0, 0.0, 0.0, f64::MAX / 2.0, 0.0];
        let text_budget = builder.text_budget;
        assert!(builder.text_item(5, &on_line(vec![line_id(1)]), huge).unwrap().is_none());
        assert_eq!(builder.text_budget, text_budget);
        assert!(builder.notes.contains_key("non-finite text coordinates were left out"));
    }

    /// Text that draws nothing, or whose path has no length, still builds the path on each visit.
    #[test]
    fn every_visit_of_a_text_line_spends_geometry() {
        let bent = || line_through(&[[4.0, 4.0], [8.0, 4.0], [8.0, 8.0]], false);
        let flat = || line_through(&[[4.0, 4.0]; 3], false);
        let text = || on_line(vec![line_id(1)]);
        for (what, line, record) in [("shown", bent(), text()), ("no story", bent(), TextRec { text: 0, ..text() }), ("no length", flat(), text())] {
            let file = path_text_file(line);
            let mut builder = Builder::new(&file, &Limits { max_geometry: 5, ..Limits::default() });
            assert!(builder.text_item(5, &record, IDENTITY).is_ok(), "{what}");
            assert!(builder.text_item(5, &record, IDENTITY).is_ok(), "{what}");
            let error = builder.text_item(5, &record, IDENTITY).unwrap_err().to_string();
            assert_eq!(error, "the FreeHand file claims more path geometry than can be read", "{what}");
        }
    }

    #[test]
    fn only_text_with_a_second_line_warns_that_its_lines_were_joined() {
        for (paras, joined) in [(vec![3], false), (vec![5, 3, 5], false), (vec![3, 3], true)] {
            let mut file = path_text_file(line_through(&[[0.0, 0.0], [90.0, 0.0]], false));
            file.recs[3] = Rec::Story { paras: paras.clone() };
            file.recs.push(Rec::Paragraph(crate::records::ParaRec { block: 0, runs: vec![] }));
            let mut builder = Builder::new(&file, &Limits::default());
            assert!(builder.text_item(5, &on_line(vec![line_id(1)]), IDENTITY).unwrap().is_some(), "{paras:?}");
            assert_eq!(builder.notes.contains_key("text on a path with more than one line was joined into one line"), joined, "{paras:?}");
        }
    }
}
