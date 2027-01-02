use super::paint::Ends;
use super::transfer::Transfer;
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, CURVE_BUDGET, Clip, Color, Counted, DefaultHasher, DictRef, Document, Drawn, ELEMENT_MEMORY,
    FAR_AWAY, FillLayer, FillRule, GradientStop, Hash, HashMap, HashSet, Hasher, LIMIT, LINE_OUTLINE, LineCap, LineJoin, Live, MAX_DRAWN, MAX_NEST,
    MAX_NODES, MISSING_CID_FONT, NEAR_CMAP, NO_MEMORY_FOR_ART, NO_NOTDEF, NODE_MEMORY, Node, NodeId, NodeKind, OTHER_OUTLINES, Obj, Paint, PathData,
    PatternDef, Point, REGISTRATION, Range, Rc, Rect, STROKED_FILL, Shared, Spare, StrokeLayer, TOO_MUCH, TRANSFER_BUDGET, UNMAPPED_CMAP,
    UNREAD_CMAP, Unsure,
};
use vectorcraft_doc::ColorMode;
use vectorcraft_doc::coarse_images::SampleSizes;
use vectorcraft_doc::geom::path::MAX_READ_ANCHORS;
use vectorcraft_doc::node::MAX_READ_NODES;
use vectorcraft_doc::source::{Chunks, Room};
use vectorcraft_doc::stroke_geometry::stretched::{MEAN_WEIGHTS, MEAN_WEIGHTS_MEMORY};

/// The maximum number of clips whose character uncertainty is tracked.
const MAX_UNSURE_CLIPS: usize = 4096;

/// A colour space.
#[derive(Clone, Debug)]
pub(crate) enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// Separation and DeviceN: the ink names, the alternate space and the tint transform.
    Inks {
        names: Rc<Counted<Vec<Rc<str>>>>,
        alt: Rc<Space>,
        tint: Obj,
    },
    Indexed {
        base: Rc<Space>,
        table: Rc<Counted<Table>>,
        /// The last index.
        hival: usize,
    },
    /// Patterns; an uncoloured one paints in a colour of the underlying space.
    Pattern(Option<Rc<Space>>),
}

/// The color table of an indexed space: the components of each entry's color, one after another.
#[derive(Clone, Debug)]
pub(crate) enum Table {
    /// A lookup string's bytes, 0 to 255 standing for 0 to 1.
    Bytes(Rc<[u8]>),
    /// The numbers a lookup procedure left.
    Nums(Rc<[f64]>),
}

impl Table {
    /// Read the color of index `index` into `color`, its components. An index that isn't a whole number
    /// from 0 to `hival` is the nearest that is (PLRM 3rd ed., §4.8.4). `None` past the end of the table.
    pub(crate) fn read(&self, index: f64, hival: usize, color: &mut [f64]) -> Option<()> {
        let i = (index.round().max(0.0) as usize).min(hival);
        let at = i.checked_mul(color.len())?;
        let entry = at..at.checked_add(color.len())?;
        match self {
            Self::Bytes(b) => color.iter_mut().zip(b.get(entry)?).for_each(|(c, v)| *c = f64::from(*v) / 255.0),
            Self::Nums(v) => color.iter_mut().zip(v.get(entry)?).for_each(|(c, v)| *c = *v),
        }
        Some(())
    }
}

impl Space {
    /// Components a colour has in it.
    pub fn n(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } | Self::Pattern(_) => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Inks { names, .. } => names.len().max(1),
        }
    }

    /// The colour `setcolorspace` starts with.
    pub(super) fn initial(&self) -> Vec<f64> {
        match self {
            Self::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Self::Inks { names, .. } => vec![1.0; names.len().max(1)],
            s => vec![0.0; s.n()],
        }
    }

    /// The color mode its colors are in: that of the alternate space for inks, and of the base for indexed
    /// colors. `None` for gray, which both modes have, and for patterns.
    pub(crate) fn mode(&self) -> Option<ColorMode> {
        match self {
            Self::Rgb => Some(ColorMode::Rgb),
            Self::Cmyk => Some(ColorMode::Cmyk),
            Self::Inks { alt, .. } => alt.mode(),
            Self::Indexed { base, .. } => base.mode(),
            Self::Gray | Self::Pattern(_) => None,
        }
    }
}

/// A process colour from components in `space` (grey, RGB or CMYK), each clamped to 0–1.
pub(crate) fn process(space: &Space, c: &[f64]) -> Option<Color> {
    let v = |i: usize| c.get(i).map_or(0.0, |x| if x.is_finite() { x.clamp(0.0, 1.0) as f32 } else { 0.0 });
    Some(match space {
        Space::Gray => Color::gray(1.0 - v(0)),
        Space::Rgb => Color::rgb(v(0), v(1), v(2)),
        Space::Cmyk => Color::cmyk(v(0), v(1), v(2), v(3)),
        _ => return None,
    })
}

/// The bytes a copy of `paint` takes besides [`Paint`] itself: a gradient with its stops, and the
/// names of swatches.
pub(crate) fn paint_bytes(paint: &Paint) -> usize {
    let name = |swatch: &Option<String>| swatch.as_ref().map_or(0, String::len);
    match paint {
        Paint::None => 0,
        Paint::Solid { swatch, .. } => name(swatch),
        Paint::Gradient(g) => {
            let stops = g.gradient.stops.as_slice();
            std::mem::size_of_val(&**g) + std::mem::size_of_val(stops) + name(&g.swatch) + stop_names(stops)
        }
        Paint::Pattern { pattern, .. } => pattern.len(),
    }
}

/// The bytes the names of the inks of `stops` take.
pub(super) fn stop_names(stops: &[GradientStop]) -> usize {
    stops.iter().filter_map(|s| s.swatch.as_ref()).map(String::len).sum()
}

#[derive(Clone, Debug)]
pub(crate) struct GState {
    /// What this copy counts for: all of it when it is a graphics state object's
    /// ([`GState::to_object`]), otherwise its paint ([`GState::set_paint`]).
    pub live: Live,
    /// User space → PostScript's default space.
    pub ctm: Affine,
    pub space: Rc<Space>,
    /// The `setcolorspace` operand, for `currentcolorspace`.
    pub space_obj: Obj,
    pub comps: Vec<f64>,
    pub paint: Paint,
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter: f64,
    /// The dash pattern, shared by the states saved or copied from this one.
    pub dash: Rc<[f64]>,
    pub dash_offset: f64,
    /// The current path, in document space.
    pub path: BezPath,
    /// Which of the characters whose outlines are in the current path may differ from the file's.
    pub path_unsure: Unsure,
    pub cur: Option<Point>,
    pub start: Option<Point>,
    pub clips: Vec<Arc<Clip>>,
    /// The clips `clipsave` saved, for `cliprestore`.
    pub saved_clips: Vec<Rc<[Arc<Clip>]>>,
    pub overprint: bool,
    /// The transfer functions set last. `None` for the device's own.
    pub transfer: Option<Rc<Transfer>>,
    pub font: Option<DictRef>,
    /// `nulldevice`: painting draws nothing.
    pub null: bool,
    /// The colour is a shading pattern whose shading is a mesh: a fill paints it (the shading
    /// and pattern space → the document).
    pub mesh: Option<(DictRef, Affine)>,
    /// The colour is a shading pattern whose shading is a gradient (`paint`) that may stop at its
    /// ends: what tells them in the shading, and pattern space → the document.
    pub shading: Option<(DictRef, Affine)>,
    /// In a saved graphics state, the number of the `save` that saved it (`gsave` gives none).
    pub save: Option<u64>,
}

impl Default for GState {
    fn default() -> Self {
        Self {
            live: Live::default(),
            ctm: Affine::IDENTITY,
            space: Rc::new(Space::Gray),
            space_obj: Obj::name("DeviceGray"),
            comps: vec![0.0],
            paint: Paint::solid(Color::gray(1.0)),
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: Rc::from([]),
            dash_offset: 0.0,
            path: BezPath::new(),
            path_unsure: Unsure::default(),
            cur: None,
            start: None,
            clips: vec![],
            saved_clips: vec![],
            overprint: false,
            transfer: None,
            font: None,
            null: false,
            mesh: None,
            shading: None,
            save: None,
        }
    }
}

impl GState {
    /// Paint in `paint`, which counts for as long as this state or a copy of it has it.
    pub fn set_paint(&mut self, paint: Paint) {
        self.live = Live::new(paint_bytes(&paint));
        self.paint = paint;
    }

    /// A copy of this state for a graphics state object, counted for as long as the object lives:
    /// a program can keep millions of them in arrays and dictionaries.
    pub fn to_object(&self) -> Obj {
        let bytes = std::mem::size_of::<Self>()
            + std::mem::size_of_val(self.comps.as_slice())
            + paint_bytes(&self.paint)
            + std::mem::size_of_val(self.path.elements())
            + std::mem::size_of_val(self.clips.as_slice())
            + std::mem::size_of_val(self.saved_clips.as_slice());
        let mut copy = self.clone();
        copy.live = Live::new(bytes);
        Obj::GState(Rc::new(copy))
    }

    /// A copy of a graphics state object's state, to draw with.
    pub fn from_object(object: &Self) -> Self {
        Self { live: Live::new(paint_bytes(&object.paint)), ..object.clone() }
    }
}

/// A clip to a path with an open subpath, which the next clip can repeat ([`Out::repeats_clip`]).
pub(super) struct LastClip {
    path: BezPath,
    rule: FillRule,
    /// How many objects were drawn before it.
    drawn: usize,
    /// How many graphics states were saved when it was made.
    saves: usize,
    /// How many clips were in force with it, and the innermost one.
    depth: usize,
    clip: Option<Arc<Clip>>,
    /// Which of the characters whose outlines are in the path may differ from the file's.
    unsure: Unsure,
}

impl LastClip {
    /// Are the saved graphics states, `saves` of them, and the clips in force, `clips`, still the
    /// ones there were right after this one was made?
    fn in_force(&self, saves: usize, clips: &[Arc<Clip>]) -> bool {
        self.saves == saves
            && self.depth == clips.len()
            && match (&self.clip, clips.last()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }
}

/// What the program draws.
pub(crate) struct Out {
    /// The document being made: ids, images and swatches.
    pub doc: Document,
    pub drawn: Drawn,
    /// What the art warned of, each once. While a pattern's cell is drawn it has only the cell's.
    pub warnings: Vec<String>,
    /// Those of them that the art in the pattern swatches warned of.
    swatch_warnings: Vec<String>,
    /// PostScript's default space → document space.
    pub page: Affine,
    /// The page (the bounding box) in document space.
    pub frame: Rect,
    /// Clip and group ids are given in the order they open, so a chain of both sorts by id.
    next_clip: u32,
    /// The clips made of the outlines of characters that may differ from the file's, by id.
    unsure_clips: HashMap<u32, Unsure>,
    /// The same of the clips made once that map was full, together.
    untracked_clips: Unsure,
    /// The groups open (outermost first), and how many more opened past [`MAX_NEST`] (their art
    /// goes in the innermost group kept).
    pub(super) groups: Vec<Arc<Clip>>,
    pub(super) too_deep: usize,
    /// Path elements (and the clips and groups of each object) drawn so far (see [`MAX_DRAWN`]).
    pub(in super::super) elements: usize,
    /// How many of them are in the cells of the pattern swatches.
    in_swatches: usize,
    /// What a saved document holds of what is drawn so far.
    pub(in super::super) saved: SavedSize,
    /// How much of it is in the cells of the pattern swatches.
    saved_in_swatches: SavedSize,
    /// An object was left out for lack of room ([`Self::past_room`]), and so would be all that follow: the
    /// program ends.
    pub(in super::super) full: bool,
    /// Path elements of the outlines made of lines so far (see [`MAX_OUTLINED`](super::MAX_OUTLINED)).
    pub(in super::super) outlined: usize,
    /// How many times larger than it is drawn what is drawn is shown: more than 1 in the cell of a
    /// pattern that its matrix enlarges.
    pub(super) enlarged: f64,
    /// Whether what is drawn (since [`Interp::tiling`](super::Interp) last asked) depends on
    /// [`Self::enlarged`].
    pub(super) sized: bool,
    /// The path the last object was filled with: a stroke of the same path right after joins it.
    pub(super) merge: Option<BezPath>,
    /// The last clip, when it can be the first of a repeated pair: see [`Self::repeats_clip`].
    pub(super) last_clip: Option<LastClip>,
    /// The last clip, once another one repeated it.
    pub(super) repeated: Option<LastClip>,
    /// Each [`LINE_OUTLINE`] as a stroke of the line's mean weight with round joins, with the id and
    /// name of the outline: along the whole path, over the fill under it ([`STROKED_FILL`]).
    pub line_strokes: HashMap<NodeId, Arc<Node>>,
    /// The colors painted, for the color mode the document opens in.
    pub colors: ColorCounts,
    /// How many of them are in the cells of the pattern swatches.
    swatch_colors: ColorCounts,
    /// Spot inks used: name and colour at full tint.
    pub spots: Vec<(String, Color)>,
    /// The color at full tint of each spot ink in [`Self::spots`], by name.
    pub(super) spot_colors: HashMap<Rc<str>, Color>,
    /// Rectangles painted with a shading (`shfill`): a clipping group of one is the clip path
    /// filled with it.
    pub shadings: HashSet<NodeId>,
    /// What the shading pattern last painted with paints.
    pub(super) ends: Option<Ends>,
    /// What is left of [`CURVE_BUDGET`].
    pub(super) curve_budget: Spare,
    /// What is left of [`TRANSFER_BUDGET`].
    pub(in super::super) transfer_budget: Spare,
    /// Tiling patterns made into pattern swatches. Each list holds the patterns of one
    /// [`tiling_hash`]; a pattern whose cell has a NaN corner is left out.
    pub(super) tilings: HashMap<u64, Vec<Tiling>>,
    /// The hash of each one listed there, in the order they were listed.
    listed: Vec<u64>,
    /// How deep art drawn apart (a pattern's cell, a Type 3 glyph) is nested.
    pub apart: u32,
    /// The space art is drawn in → the document: a pattern cell's placement by its pattern (and
    /// by those around it) while the cell is drawn, else the identity.
    pub cell: Affine,
    /// The images drawn so far in that space.
    pub(super) images: Images,
    /// How many graphics state objects (`gstate`, `currentgstate`) the program made so far. One can
    /// name a swatch, and outlive the art it was made in.
    pub(super) gstates_made: u64,
    /// The glyphs of fonts the file carries for families that aren't available, gathered for the
    /// fonts kept with the document (see `file_fonts`).
    pub file_glyphs: super::super::file_fonts::FileFontGlyphs,
    /// The chunks of the file, each with the limits of its own.
    chunks: Chunks,
    /// The memory for the objects, their path elements and the outlines of lines past one chunk's.
    room: [Room; 3],
}

/// The objects and path anchors a saved document holds, which the reader of native files limits
/// ([`MAX_READ_NODES`], [`MAX_READ_ANCHORS`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedSize {
    pub objects: usize,
    pub anchors: usize,
}

impl SavedSize {
    /// The most a file of one chunk may draw: what a native file may hold, with room for the layers.
    pub const MOST: Self = Self { objects: MAX_READ_NODES - (1 << 10), anchors: MAX_READ_ANCHORS };

    /// The groups and clipping paths around an object in the clips and groups `chain`, drawn after one in those of
    /// `before`. Each clip or group that the two don't share makes a group, and a clip adds its path.
    fn of_chain(chain: &[Arc<Clip>], before: &[Arc<Clip>]) -> Self {
        let shared = chain.iter().zip(before).take_while(|(a, b)| a.id == b.id).count();
        chain.iter().skip(shared).fold(Self::default(), |size, clip| {
            let path = clip.region.as_ref().map_or(Self::default(), |(path, _)| Self { objects: 1, anchors: path.elements().len() });
            size.plus(Self { objects: 1, anchors: 0 }).plus(path)
        })
    }

    /// The art of the opacity mask of `node`.
    fn of_mask(node: &Node) -> Self {
        let mut size = Self::default();
        if let Some(mask) = node.extras().mask.as_deref() {
            vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
                let anchors = n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum());
                size = size.plus(Self { objects: 1, anchors });
            });
        }
        size
    }

    fn plus(self, more: Self) -> Self {
        Self { objects: self.objects.saturating_add(more.objects), anchors: self.anchors.saturating_add(more.anchors) }
    }

    /// This with what was added from `from` to `to`.
    fn plus_since(self, from: Self, to: Self) -> Self {
        self.plus(Self { objects: to.objects.saturating_sub(from.objects), anchors: to.anchors.saturating_sub(from.anchors) })
    }

    /// Is this more than a file of `chunks` may draw?
    fn is_past(self, chunks: Chunks) -> bool {
        self.objects > chunks.count(Self::MOST.objects) || self.anchors > chunks.count(Self::MOST.anchors)
    }
}

/// How much was drawn and listed at one time ([`Out::mark`]).
#[derive(Clone, Copy)]
pub(super) struct OutMark {
    elements: usize,
    in_swatches: usize,
    saved: SavedSize,
    saved_in_swatches: SavedSize,
    colors: ColorCounts,
    swatch_colors: ColorCounts,
    patterns: usize,
    listed: usize,
    spots: usize,
    gstates_made: u64,
    untracked_clips: Unsure,
}

/// What art warned of ([`Out::swap_warnings`]).
#[derive(Default)]
pub(super) struct Warned {
    all: Vec<String>,
    /// Those of them that the art in the pattern swatches made for it warned of.
    swatches: Vec<String>,
}

/// How many colors were painted in CMYK, and how many in RGB. Gray counts as neither.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ColorCounts {
    /// The process colors of fills, strokes and type, with each gradient and mesh as one.
    pub(in super::super) paints: (usize, usize),
    /// The spot inks, each by the process color that stands for it, and the images.
    pub(in super::super) others: (usize, usize),
}

impl ColorCounts {
    /// Those of an object in paint `p`. The stops of a gradient are all in the color space of its shading, so
    /// the first one tells. The colors of a pattern count as its cell is drawn.
    pub(in super::super) fn of_paint(p: &Paint) -> Self {
        let (color, swatch) = match p {
            Paint::Solid { color, swatch, .. } => (Some(color), swatch.as_deref()),
            Paint::Gradient(g) => g.gradient.stops.first().map_or((None, None), |stop| (Some(&stop.color), stop.swatch.as_deref())),
            Paint::None | Paint::Pattern { .. } => (None, None),
        };
        let mode = match color {
            Some(Color::Cmyk { .. }) => Some(ColorMode::Cmyk),
            Some(Color::Rgb { .. }) => Some(ColorMode::Rgb),
            _ => None,
        };
        match swatch {
            None => Self { paints: one_in(mode), ..Self::default() },
            // It prints on every plate, in either mode.
            Some(REGISTRATION) => Self::default(),
            Some(_) => Self { others: one_in(mode), ..Self::default() },
        }
    }

    /// Those of a mesh whose colors are in `mode`.
    pub(in super::super) fn of_mesh(mode: Option<ColorMode>) -> Self {
        Self { paints: one_in(mode), ..Self::default() }
    }

    /// Those of an image whose colors are in `mode`.
    pub(in super::super) fn of_image(mode: Option<ColorMode>) -> Self {
        Self { others: one_in(mode), ..Self::default() }
    }

    /// Does the document open in CMYK: were most of the process colors painted in it? The spot inks and the
    /// images say where no process color was painted.
    pub(in super::super) fn mostly_cmyk(self) -> bool {
        let (cmyk, rgb) = if self.paints == (0, 0) { self.others } else { self.paints };
        cmyk > rgb
    }

    /// These and `more`.
    fn plus(self, more: Self) -> Self {
        self.plus_since(Self::default(), more)
    }

    /// These with what was counted from `from` to `to` added.
    fn plus_since(self, from: Self, to: Self) -> Self {
        let add = |now: (usize, usize), from: (usize, usize), to: (usize, usize)| {
            (now.0 + to.0.saturating_sub(from.0), now.1 + to.1.saturating_sub(from.1))
        };
        Self { paints: add(self.paints, from.paints, to.paints), others: add(self.others, from.others, to.others) }
    }
}

/// One color in `mode`, as a count of those in CMYK and one of those in RGB.
fn one_in(mode: Option<ColorMode>) -> (usize, usize) {
    match mode {
        Some(ColorMode::Cmyk) => (1, 0),
        Some(ColorMode::Rgb) => (0, 1),
        None => (0, 0),
    }
}

pub(super) fn sane(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= LIMIT)
}

/// A tiling pattern made into a pattern swatch, as [`Out::tilings`] lists it.
pub(super) struct Tiling {
    /// Its `PaintProc` (a pattern made again with `makepattern` shares it).
    pub proc: Shared<Obj>,
    pub tile: Rect,
    /// The colour an uncoloured one painted in.
    pub under: Option<Paint>,
    /// The placement ([`Out::cell`]) its cell was drawn at, and the images drawn in it.
    pub cell: Affine,
    pub images: Images,
    /// The [`Out::enlarged`] its cell was drawn for, when that shaped its art.
    pub size: Option<f64>,
    /// The most memory its cell had at one time while it was drawn, and the operations it took (see
    /// [`super::Interp::used`]).
    pub cost: (usize, u64),
    /// The swatch's name. A pattern that couldn't be drawn again for another placement is listed
    /// for that one too, with the swatch it kept.
    pub name: String,
}

impl Tiling {
    /// Would the cell placed by `cell` draw the same images with hard pixels as this swatch does?
    pub fn same_pixels(&self, cell: Affine) -> bool {
        self.images.sizes.same_pixels(self.cell, cell)
    }
}

/// The images drawn in one space (a pattern's cell, or the document), with those of the patterns
/// painted there.
#[derive(Clone, Default)]
pub(super) struct Images {
    /// The sizes of those whose size tells whether they are coarse.
    pub sizes: SampleSizes,
    /// Did a source not have all the data its image reads (zeros stand for the rest), or was an
    /// image left out, too large to read?
    short: bool,
    /// How many bytes each read of image data was short of ([`LEFT_OUT`] for an image left out), in
    /// the order drawn: the first [`MAX_READS`].
    reads: Vec<usize>,
    /// A hash of the same for the reads after those.
    more_reads: u64,
}

/// Most reads of image data listed for one space ([`Images::reads`]).
const MAX_READS: usize = 64;

/// What [`Images::reads`] has for an image left out.
const LEFT_OUT: usize = usize::MAX;

impl Images {
    /// Add the images of a pattern's cell, which `m` maps into this space.
    pub fn add(&mut self, cell: &Self, m: Affine) {
        self.sizes.add(&cell.sizes, m);
        self.short |= cell.short;
        cell.reads.iter().for_each(|lacked| self.note(*lacked));
        if cell.more_reads != 0 {
            self.note_more(cell.more_reads);
        }
    }

    /// Note how many bytes a read lacked, after those before it.
    fn note(&mut self, lacked: usize) {
        if self.reads.len() < MAX_READS {
            self.reads.push(lacked);
        } else {
            self.note_more(lacked as u64);
        }
    }

    /// Note a read, or a hash of several, past those listed.
    fn note_more(&mut self, read: u64) {
        let mut h = DefaultHasher::new();
        (self.more_reads, read).hash(&mut h);
        self.more_reads = h.finish();
    }

    /// Does each image have as much of its data as in `first`, the same ones read before? It does
    /// when none lacks any, or when none lacks more than it did then. One left out then has to be
    /// left out now or have all its data: zeros for the rest would be drawn. Past the reads listed,
    /// each has to lack just what it did.
    pub fn as_whole_as(&self, first: &Self) -> bool {
        let as_whole = |(now, then): (&usize, &usize)| now == then || *now == 0 || (*then != LEFT_OUT && now < then);
        let same_reads = self.reads.len() == first.reads.len() && self.more_reads == first.more_reads;
        !self.short || (same_reads && self.reads.iter().zip(&first.reads).all(as_whole))
    }
}

/// A hash of what tells tiling patterns apart in [`Out::tilings`]. Patterns that compare equal
/// hash alike: each number goes in by its bits, and −0 goes in as 0.
pub(super) fn tiling_hash(proc: &Shared<Obj>, tile: Rect, under: Option<&Paint>) -> u64 {
    let mut h = DefaultHasher::new();
    proc.hash(&mut h);
    [tile.x0, tile.y0, tile.x1, tile.y1].map(|v| (v + 0.0).to_bits()).hash(&mut h);
    if let Some(Paint::Solid { color, swatch, tint }) = under {
        let c = match *color {
            Color::Rgb { r, g, b } => [r, g, b, 0.0],
            Color::Cmyk { c, m, y, k } => [c, m, y, k],
            Color::Gray { k } => [k, 0.0, 0.0, 0.0],
            Color::Lab { l, a, b } => [l, a, b, 0.0],
        };
        c.map(|v| (v + 0.0).to_bits()).hash(&mut h);
        swatch.hash(&mut h);
        (tint + 0.0).to_bits().hash(&mut h);
    }
    h.finish()
}

impl Out {
    pub fn new(doc: Document, page: Affine, frame: Rect) -> Self {
        Self {
            doc,
            drawn: vec![],
            warnings: vec![],
            swatch_warnings: vec![],
            page,
            frame,
            next_clip: 0,
            unsure_clips: HashMap::new(),
            untracked_clips: Unsure::default(),
            groups: vec![],
            too_deep: 0,
            elements: 0,
            in_swatches: 0,
            saved: SavedSize::default(),
            saved_in_swatches: SavedSize::default(),
            full: false,
            outlined: 0,
            enlarged: 1.0,
            sized: false,
            merge: None,
            last_clip: None,
            repeated: None,
            line_strokes: HashMap::new(),
            colors: ColorCounts::default(),
            swatch_colors: ColorCounts::default(),
            spots: vec![],
            spot_colors: HashMap::new(),
            shadings: HashSet::new(),
            ends: None,
            curve_budget: CURVE_BUDGET,
            transfer_budget: TRANSFER_BUDGET,
            tilings: HashMap::new(),
            listed: vec![],
            apart: 0,
            cell: Affine::IDENTITY,
            images: Images::default(),
            gstates_made: 0,
            file_glyphs: Default::default(),
            chunks: Chunks::default(),
            room: [Room::new(MAX_NODES, NODE_MEMORY), Room::new(MAX_DRAWN, ELEMENT_MEMORY), Room::new(super::MAX_OUTLINED, ELEMENT_MEMORY)],
        }
    }

    /// `self` for a file of `chunks`.
    pub(in super::super) fn in_chunks(self, chunks: Chunks) -> Self {
        Self { chunks, ..self }
    }

    /// The note for an object that is past what the file may draw, or that there is no memory for.
    fn past_room(&mut self) -> Option<&'static str> {
        if self.drawn.len() >= self.chunks.count(MAX_NODES) || self.elements > self.chunks.count(MAX_DRAWN) || self.saved.is_past(self.chunks) {
            return Some(TOO_MUCH);
        }
        let [nodes, elements, _] = &mut self.room;
        let fits = nodes.check(self.drawn.len() + 1).and_then(|()| elements.check(self.elements));
        fits.is_err().then_some(NO_MEMORY_FOR_ART)
    }

    /// Checks whether another outline may be made and whether there is memory for its `points`.
    pub(super) fn outlines_fit(&mut self, points: usize) -> Result<(), &'static str> {
        if self.outlined >= self.chunks.count(super::MAX_OUTLINED) {
            return Err(MEAN_WEIGHTS);
        }
        if self.chunks != Chunks::default() {
            let [.., outlines] = &mut self.room;
            outlines.check(self.outlined.saturating_add(points)).map_err(|_| MEAN_WEIGHTS_MEMORY)?;
        }
        Ok(())
    }

    /// List `tiling`, whose hash is `hash`, in [`Self::tilings`].
    pub(super) fn list_tiling(&mut self, hash: u64, tiling: Tiling) {
        self.tilings.entry(hash).or_insert_with(|| Vec::with_capacity(1)).push(tiling);
        self.listed.push(hash);
    }

    /// How much is drawn and listed so far, for [`Self::take_back`].
    pub(super) fn mark(&self) -> OutMark {
        OutMark {
            elements: self.elements,
            in_swatches: self.in_swatches,
            saved: self.saved,
            saved_in_swatches: self.saved_in_swatches,
            colors: self.colors,
            swatch_colors: self.swatch_colors,
            patterns: self.doc.patterns.len(),
            listed: self.listed.len(),
            spots: self.spots.len(),
            gstates_made: self.gstates_made,
            untracked_clips: self.untracked_clips,
        }
    }

    /// Put `warned` in place of what the art warned of so far, and give that.
    pub(super) fn swap_warnings(&mut self, warned: Warned) -> Warned {
        Warned { all: std::mem::replace(&mut self.warnings, warned.all), swatches: std::mem::replace(&mut self.swatch_warnings, warned.swatches) }
    }

    /// Add what the art of a pattern's cell warned of.
    pub(super) fn add_warnings(&mut self, warned: &Warned) {
        warned.all.iter().for_each(|w| self.warn(w));
        self.warn_in_swatches(&warned.swatches);
    }

    /// Add `warnings`, which the art in pattern swatches gave.
    fn warn_in_swatches(&mut self, warnings: &[String]) {
        for w in warnings {
            self.warn(w);
            if !self.swatch_warnings.contains(w) {
                self.swatch_warnings.push(w.clone());
            }
        }
    }

    /// Add pattern swatch `def`, whose cell was drawn since `mark` and gave the warnings `warned`.
    pub(super) fn add_pattern(&mut self, def: PatternDef, mark: OutMark, warned: &Warned) {
        // With what the swatches made for the cell itself have: it was drawn since then too.
        self.in_swatches = mark.in_swatches + self.elements.saturating_sub(mark.elements);
        self.saved_in_swatches = mark.saved_in_swatches.plus_since(mark.saved, self.saved);
        self.swatch_colors = mark.swatch_colors.plus_since(mark.colors, self.colors);
        self.warn_in_swatches(&warned.all);
        self.doc.patterns.push(def);
    }

    /// Count the colors of a pattern's cell that was drawn again since `mark` only in the swatches
    /// made for it: the pattern's first swatch has the cell's own.
    pub(super) fn count_colors_once(&mut self, mark: OutMark) {
        self.colors = mark.colors.plus_since(mark.swatch_colors, self.swatch_colors);
    }

    /// Take back what a pattern's cell that isn't used left since `mark`: its share of the elements
    /// and colors drawn and the swatches of the patterns and spot inks first used in it. What it
    /// warned of (`warned`) isn't added. When it made a graphics state object, which the program can
    /// set later, the swatches stay, with their elements, colors and warnings, and the next use of
    /// their patterns finds them.
    pub(super) fn take_back(&mut self, mark: OutMark, warned: &Warned) {
        let unnamed = self.gstates_made == mark.gstates_made;
        if unnamed {
            self.in_swatches = mark.in_swatches;
            self.saved_in_swatches = mark.saved_in_swatches;
            self.swatch_colors = mark.swatch_colors;
            self.doc.patterns.truncate(mark.patterns);
            self.untracked_clips = mark.untracked_clips;
        } else {
            self.warn_in_swatches(&warned.swatches);
            // A graphics state kept from the art can still have a clip that isn't tracked.
            self.warn_unsure(self.untracked_clips);
        }
        self.count_colors_once(mark);
        self.elements = mark.elements + self.in_swatches.saturating_sub(mark.in_swatches);
        self.saved = mark.saved.plus_since(mark.saved_in_swatches, self.saved_in_swatches);
        // The room the cell took is free again.
        self.full = false;
        if unnamed {
            // The last one listed under a hash is the last in its list.
            for hash in self.listed.drain(mark.listed..).rev() {
                if let Some(list) = self.tilings.get_mut(&hash) {
                    list.pop();
                }
            }
            for (ink, _) in self.spots.drain(mark.spots..) {
                self.spot_colors.remove(ink.as_str());
            }
        }
    }

    /// Is more than half of what the file may draw drawn?
    pub(super) fn half_drawn(&self) -> bool {
        self.elements > self.chunks.count(MAX_DRAWN) / 2 || self.saved.plus(self.saved).is_past(self.chunks)
    }

    /// Note an image that is coarse or not by its size, whose samples `samples` maps into the space
    /// art is drawn in.
    pub fn measure(&mut self, samples: Affine) {
        self.images.sizes.note(samples);
    }

    /// Note a read of image data whose source was `bytes` short (0 when it had them all).
    pub fn miss(&mut self, bytes: usize) {
        self.images.short |= bytes > 0;
        self.images.note(bytes);
    }

    /// Note an image left out, too large to read.
    pub fn leave_out(&mut self) {
        self.images.short = true;
        self.images.note(LEFT_OUT);
    }

    pub fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    /// Warn that characters in the document may differ from the file's or are left out of it, as
    /// `unsure` says.
    pub fn warn_unsure(&mut self, unsure: Unsure) {
        if unsure.near {
            self.warn(NEAR_CMAP);
        }
        if unsure.unmapped {
            self.warn(UNMAPPED_CMAP);
        }
        if unsure.undrawn {
            self.warn(OTHER_OUTLINES);
        }
        if unsure.unread {
            self.warn(UNREAD_CMAP);
        }
        if unsure.no_font {
            self.warn(MISSING_CID_FONT);
        }
        if unsure.no_glyph {
            self.warn(NO_NOTDEF);
        }
        if unsure.unread_name {
            self.warn(super::super::text::UNREAD_NAMES);
        }
    }

    /// Clip `c` is made of the outlines of characters that may differ from the file's, as `unsure`
    /// says. Art drawn in it warns ([`Self::push`]). Once the map reaches its limit, warn
    /// immediately instead of tracking the clip.
    pub(super) fn unsure_clip(&mut self, c: &Clip, unsure: Unsure) {
        if unsure != Unsure::default() {
            if self.unsure_clips.len() >= MAX_UNSURE_CLIPS {
                self.untracked_clips.include(unsure);
                self.warn_unsure(unsure);
            } else {
                self.unsure_clips.insert(c.id, unsure);
            }
        }
    }

    /// Which of the characters whose outlines clip `c` is made of may differ from the file's.
    pub(super) fn unsure_of(&self, c: &Clip) -> Unsure {
        self.unsure_clips.get(&c.id).copied().unwrap_or_default()
    }

    /// Open a group: what is drawn until it ends ([`Self::end_group`]) goes in it.
    pub fn begin_group(&mut self) {
        if self.groups.len() >= MAX_NEST {
            self.too_deep += 1;
            self.warn(&format!("groups nested more than {MAX_NEST} deep were read as part of the group around them"));
            return;
        }
        self.next_clip += 1;
        self.groups.push(Arc::new(Clip { id: self.next_clip, region: None }));
    }

    /// End the innermost group open (an end without a beginning ends nothing).
    pub fn end_group(&mut self) {
        if self.too_deep > 0 {
            self.too_deep -= 1;
        } else {
            self.groups.pop();
        }
    }

    /// The chain an object drawn under `clips` is drawn in: the clips and the groups open, in the
    /// order they opened.
    pub fn chain(&self, clips: &[Arc<Clip>]) -> Vec<Arc<Clip>> {
        if self.groups.is_empty() {
            return clips.to_vec();
        }
        let mut chain = Vec::with_capacity(clips.len() + self.groups.len());
        let (mut a, mut b) = (clips.iter().peekable(), self.groups.iter().peekable());
        while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
            let next = if x.id < y.id { a.next() } else { b.next() };
            chain.extend(next.cloned());
        }
        chain.extend(a.chain(b).cloned());
        chain
    }

    /// Add `node` under `clips` (in the groups open); `None` when it was left out.
    pub fn push(&mut self, node: Node, clips: &[Arc<Clip>]) -> Option<NodeId> {
        self.merge = None;
        let chain = self.chain(clips);
        let anchors = node.path_data().map(|p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>());
        self.elements = self.elements.saturating_add(anchors.unwrap_or(1) + chain.len());
        // The document doesn't hold an object that is too far away.
        let is_near = node.visual_bounds().is_none_or(sane);
        if is_near {
            let before = self.drawn.last().map(|(chain, _)| chain.as_slice()).unwrap_or_default();
            let object = SavedSize { objects: 1, anchors: anchors.unwrap_or(0) };
            self.saved = self.saved.plus(object).plus(SavedSize::of_chain(&chain, before)).plus(SavedSize::of_mask(&node));
        }
        if let Some(note) = self.past_room() {
            self.full = true;
            self.warn(note);
            return None;
        }
        if !is_near {
            self.warn(FAR_AWAY);
            return None;
        }
        Some(self.place(node, chain))
    }

    /// Add `group`, which holds objects taken out of those drawn, under `clips` (in the groups open). It counts
    /// toward what the file may draw, and is added also past that: its objects had room.
    pub fn push_group_of_drawn(&mut self, group: Node, clips: &[Arc<Clip>]) {
        self.merge = None;
        let chain = self.chain(clips);
        self.elements = self.elements.saturating_add(1);
        if !group.visual_bounds().is_none_or(sane) {
            self.warn(FAR_AWAY);
            return;
        }
        self.saved = self.saved.plus(SavedSize { objects: 1, anchors: 0 });
        self.place(group, chain);
    }

    /// Add `node` under `chain`.
    fn place(&mut self, mut node: Node, chain: Vec<Arc<Clip>>) -> NodeId {
        node.id = self.doc.alloc_id();
        let id = node.id;
        if !self.unsure_clips.is_empty() {
            let each: Vec<Unsure> = chain.iter().map(|c| self.unsure_of(c)).collect();
            self.warn_unsure(Unsure::together(&each));
        }
        self.drawn.push((chain, node));
        id
    }

    /// [`Self::push`] for an object in the colors `colors`, which count toward the color mode the document
    /// opens in ([`Self::colors`]) unless it was left out.
    pub(in super::super) fn push_colored(&mut self, node: Node, clips: &[Arc<Clip>], colors: ColorCounts) -> Option<NodeId> {
        let id = self.push(node, clips)?;
        self.colors = self.colors.plus(colors);
        Some(id)
    }

    /// Replace the path a stroke can join and return the previous path.
    pub fn swap_merge(&mut self, path: Option<BezPath>) -> Option<BezPath> {
        std::mem::replace(&mut self.merge, path)
    }

    /// Take the objects at `runs` (places in the objects drawn, in order and apart from each other)
    /// out of the objects drawn since `start`, in the order they were drawn.
    /// With nonempty `runs`, the next stroke cannot join a previous fill.
    pub fn take_runs(&mut self, start: usize, runs: Vec<Range<usize>>) -> Drawn {
        if runs.is_empty() {
            return vec![];
        }
        // The last object may be another one now.
        self.merge = None;
        let start = start.min(self.drawn.len());
        let mut runs = runs.into_iter().peekable();
        let mut places = start..;
        let taken = self.drawn.extract_if(start.., |_| {
            places.next().is_some_and(|i| {
                while runs.next_if(|run| run.end <= i).is_some() {}
                runs.peek().is_some_and(|run| run.contains(&i))
            })
        });
        taken.collect()
    }

    /// The groups and clipping paths around the objects drawn since `start`, in the order they are in.
    pub(in super::super) fn chains_since(&self, start: usize) -> SavedSize {
        let mut before = start.checked_sub(1).and_then(|i| self.drawn.get(i)).map(|(chain, _)| chain.as_slice()).unwrap_or_default();
        let mut size = SavedSize::default();
        for (chain, _) in self.drawn.iter().skip(start) {
            size = size.plus(SavedSize::of_chain(chain, before));
            before = chain;
        }
        size
    }

    /// Count the groups and clipping paths around the objects drawn since `start`, which are now in another order,
    /// in place of the ones they had before ([`Self::chains_since`]).
    pub(in super::super) fn recount_chains(&mut self, start: usize, had: SavedSize) {
        let others = SavedSize::default().plus_since(had, self.saved);
        self.saved = others.plus(self.chains_since(start));
    }

    /// The objects drawn, `before` of them, were put in groups or in another order: a clip made
    /// after the last of them counts them as they are now ([`Self::repeats_clip`],
    /// [`Self::unpainted`]). One with art drawn after it is forgotten.
    pub(in super::super) fn regrouped(&mut self, before: usize) {
        let now = self.drawn.len();
        for clip in [&mut self.last_clip, &mut self.repeated] {
            if let Some(last) = clip.take_if(|last| last.drawn == before) {
                *clip = Some(LastClip { drawn: now, ..last });
            } else {
                *clip = None;
            }
        }
    }

    /// The clip around what the current shading pattern paints ([`Interp::painted_clips`]).
    pub fn ends_clip(&self) -> Option<Arc<Clip>> {
        self.ends.as_ref().and_then(|e| e.clip.as_ref()).map(|(c, _)| c.clone())
    }

    /// Fill `bp` with `paint`; `false` when it was left out.
    #[must_use]
    pub(super) fn fill(&mut self, bp: BezPath, rule: FillRule, paint: Paint, overprint: bool, clips: &[Arc<Clip>]) -> bool {
        let colors = ColorCounts::of_paint(&paint);
        let item = AppearanceItem::Fill(FillLayer { overprint, ..FillLayer::new(paint) });
        let mut n = Node::path(NodeId(0), PathData::from_bezpath(&bp), Appearance { items: vec![item], ..Appearance::default() });
        if let NodeKind::Path { rule: r, .. } = &mut n.kind {
            *r = rule;
        }
        let added = self.push_colored(n, clips, colors).is_some();
        if added {
            self.merge = Some(bp);
        }
        added
    }

    /// Fill `outline`, the outline of a line that no stroke of one weight draws, in the color of
    /// `mean`, the line as a stroke of its mean weight along `bp`: a path named [`LINE_OUTLINE`].
    /// The object just filled with the line itself (`bp`) under the same clips, which a stroke
    /// would join, is named [`STROKED_FILL`]. `false` when the outline was left out.
    #[must_use]
    pub(super) fn line_outline(&mut self, bp: BezPath, mean: StrokeLayer, outline: BezPath, clips: &[Arc<Clip>]) -> bool {
        let at = self.drawn.len();
        let filled = self.merge.as_ref() == Some(&bp);
        let added = self.fill(outline, FillRule::NonZero, mean.paint.stroke_as_fill(), mean.overprint, clips);
        self.merge = None;
        let Some((before, [(over, line), ..])) = self.drawn.split_at_mut_checked(at).filter(|_| added) else { return false };
        line.name = Some(LINE_OUTLINE.into());
        if filled
            && let Some((under, fill)) = before.last_mut()
            && under.iter().map(|c| c.id).eq(over.iter().map(|c| c.id))
        {
            fill.name = Some(STROKED_FILL.into());
        }
        // Without the spikes of its joins, which are of other lengths once the line is stretched.
        let items = vec![AppearanceItem::Stroke(StrokeLayer { join: LineJoin::Round, ..mean })];
        let mut stroke = Node::path(line.id, PathData::from_bezpath(&bp), Appearance { items, ..Appearance::default() });
        stroke.name.clone_from(&line.name);
        self.line_strokes.insert(line.id, Arc::new(stroke));
        true
    }

    /// Stroke `bp` with `st`: joins the object just filled with the same path, under the same
    /// clips (`gsave fill grestore stroke`). `false` when it was left out.
    #[must_use]
    pub(super) fn stroke(&mut self, bp: BezPath, st: StrokeLayer, clips: &[Arc<Clip>]) -> bool {
        let colors = ColorCounts::of_paint(&st.paint);
        if self.merge.as_ref() == Some(&bp) {
            let here = self.chain(clips);
            if let Some((chain, last)) = self.drawn.last_mut()
                && chain.iter().map(|c| c.id).eq(here.iter().map(|c| c.id))
            {
                last.appearance.items.push(AppearanceItem::Stroke(st));
                self.colors = self.colors.plus(colors);
                self.merge = None;
                return true;
            }
        }
        let n = Node::path(NodeId(0), PathData::from_bezpath(&bp), Appearance { items: vec![AppearanceItem::Stroke(st)], ..Appearance::default() });
        self.push_colored(n, clips, colors).is_some()
    }

    /// Does a clip to `path` repeat the one just made, a path with an open subpath, with nothing
    /// drawn between? The writer holds an open path that is not painted this way
    /// ([`crate::ps::push_unpainted`]): it is one when the graphics state is restored
    /// ([`Self::unpainted`]) with nothing drawn in the clips. `saves` and `clips`: how many graphics
    /// states are saved and the clips in force, among which the last clip must still be. `unsure`: of
    /// the characters whose outlines are in the path.
    pub(super) fn repeats_clip(&mut self, path: &BezPath, rule: FillRule, saves: usize, clips: &[Arc<Clip>], unsure: Unsure) -> bool {
        let drawn = self.drawn.len();
        self.repeated = None;
        if let Some(mut last) = self.last_clip.take()
            && last.drawn == drawn
            && last.rule == rule
            && last.path == *path
            && last.in_force(saves, clips)
        {
            last.unsure.include(unsure);
            if let Some(clip) = &last.clip
                && unsure != Unsure::default()
            {
                if let Some(tracked) = self.unsure_clips.get_mut(&clip.id) {
                    tracked.include(unsure);
                } else {
                    self.unsure_clip(clip, unsure);
                }
            }
            self.repeated = Some(last);
            return true;
        }
        if PathData::from_bezpath(path).subpaths.iter().any(|sp| !sp.closed) {
            self.last_clip = Some(LastClip { path: path.clone(), rule, drawn, saves, depth: 0, clip: None, unsure });
        }
        false
    }

    /// The clip last asked about was made: `clips` are the ones now in force.
    pub(super) fn clipped(&mut self, clips: &[Arc<Clip>]) {
        if let Some(last) = &mut self.last_clip {
            (last.depth, last.clip) = (clips.len(), clips.last().cloned());
        }
    }

    /// The unpainted path that `grestore` ends, if the clips it leaves held one: a clip repeated in
    /// the graphics state it leaves, with nothing drawn since. `saves` and `clips`: as before the
    /// `grestore`. One of a state saved later leaves the clips in force.
    pub(super) fn unpainted(&mut self, saves: usize, clips: &[Arc<Clip>]) -> Option<Node> {
        self.last_clip = None;
        let last = self.repeated.take()?;
        if last.drawn != self.drawn.len() {
            return None;
        }
        if saves > last.saves {
            self.repeated = Some(last);
            return None;
        }
        last.in_force(saves, clips).then(|| {
            self.warn_unsure(last.unsure);
            let kind = NodeKind::Path { path: PathData::from_bezpath(&last.path), rule: last.rule, live: None, clipping: false, guide: false };
            Node::new(NodeId(0), kind)
        })
    }

    /// A new clip of `path` inside `clips`; `None` for a rectangle around the whole page, which
    /// clips nothing.
    pub(super) fn clip(&mut self, path: BezPath, rule: FillRule) -> Option<Arc<Clip>> {
        // Only a polygon that really covers the page: a diamond touching its edges has the page as
        // its bounding box but cuts its corners away (#1542).
        if path.elements().len() <= 6 && craft_geom::hit::polygon_covers_rect(&path, self.frame, 0.5) {
            return None;
        }
        Some(self.new_clip(path, rule))
    }

    /// A new clip of `path`, one around the whole page too: art can reach past the page.
    pub(super) fn new_clip(&mut self, path: BezPath, rule: FillRule) -> Arc<Clip> {
        self.next_clip += 1;
        Arc::new(Clip { id: self.next_clip, region: Some((path, rule)) })
    }
}

/// The smallest angle from `a` to `b` (radians, −π to π).
pub(super) fn turn(a: f64, b: f64) -> f64 {
    let d = (b - a).rem_euclid(std::f64::consts::TAU);
    if d > std::f64::consts::PI { d - std::f64::consts::TAU } else { d }
}

/// The angle from `a` counterclockwise to `b` (degrees, 0 to 360), worked out from what is left
/// of each after whole turns.
pub(super) fn ccw_turn(a: f64, b: f64) -> f64 {
    (b % 360.0 - a % 360.0).rem_euclid(360.0)
}
