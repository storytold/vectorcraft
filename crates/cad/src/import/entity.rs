//! Entities to drawing items: their geometry in world coordinates (drawing units, y up) and the
//! properties they take from their layer or block (resolved when the items become art).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use craft_geom::{Affine, Point, Vec2};
use kurbo::{BezPath, ParamCurve, ParamCurveDeriv, PathEl, PathSeg, Shape};
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::{Justify, cancel};

use craft_dxf::acis;
use craft_dxf::model::{self, EntityRecord, Groups, HatchEdge, HatchPath};

use super::build::MAX_ELEMENTS;
use super::curve::{self, Vertex};
use super::hatch::{self, Grad, NoPattern};
use super::parts::{CANCELED, CHUNK_MEMORY};
use super::reader::{BlockDef, aci_paper, block_name, is_keyword_linetype, point, records_in};
use super::refs::{AttributeDisplay, Constant, PointStyle, Refs};

/// How far below the baseline the lowest descender reaches, as a fraction of the cap height.
const DESCENT: f64 = 0.3;
/// Baseline-to-baseline distance of multiline text at line spacing 1, in cap heights.
const LINE_SPACING: f64 = 5.0 / 3.0;
/// The most copies one array insert (MINSERT) makes.
const MAX_CELLS: i64 = 10_000;
/// The most copies all the array inserts of one chunk of a drawing make together.
const MAX_TOTAL_CELLS: usize = 2_000_000;
/// The most winding steps for island nesting: loops times boundary elements times samples.
const MAX_ISLAND_WORK: usize = if cfg!(test) { 1_000 } else { 10_000_000 };
/// The most segment midpoints sampled just inside each loop for island nesting.
const MAX_ISLAND_SAMPLES: usize = 16;
/// The most path elements the points, leaders and multilines of one chunk of a drawing have together: as
/// many as an import makes of all its art.
const MAX_PART_ELEMENTS: usize = if cfg!(test) { 4_000 } else { MAX_ELEMENTS };
/// The layer CAD apps put a dimension's definition points on.
const DEFPOINTS: &str = "DEFPOINTS";
/// Art farther than this from the origin (drawing units) is damaged data, left out.
const MAX_COORD: f64 = 1e12;
/// How far fit and aligned text may be squeezed or stretched to span their two points: at width
/// factor 1, the 1 to 10,000% horizontal scale the Character panel allows.
const SPAN_SCALE: (f64, f64) = (0.01, 100.0);

/// An entity's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Col {
    ByLayer,
    ByBlock,
    Rgb([u8; 3]),
}

impl From<model::Color> for Col {
    fn from(c: model::Color) -> Self {
        match c {
            model::Color::Rgb(rgb) => Self::Rgb(rgb),
            model::Color::ByBlock => Self::ByBlock,
            model::Color::ByLayer => Self::ByLayer,
            model::Color::Index(i) => Self::Rgb(aci_paper(i)),
        }
    }
}

impl Col {
    /// The color of a part of an entity of this color: `part`, unless that is "by block".
    pub fn of_part(self, part: model::Color) -> Self {
        if part == model::Color::ByBlock { self } else { part.into() }
    }
}

/// An entity's lineweight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Lw {
    ByLayer,
    ByBlock,
    Default,
    /// Hundredths of a millimetre.
    Hundredths(i32),
}

impl From<model::Lineweight> for Lw {
    fn from(lw: model::Lineweight) -> Self {
        match lw {
            model::Lineweight::ByBlock => Self::ByBlock,
            model::Lineweight::Default => Self::Default,
            model::Lineweight::Hundredths(v @ 0..=211) => Self::Hundredths(i32::from(v)),
            _ => Self::ByLayer,
        }
    }
}

/// An entity's opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Alpha {
    ByLayer,
    ByBlock,
    Opacity(f32),
}

/// What an entity takes from its layer or block unless it sets it itself.
#[derive(Clone, Debug)]
pub(crate) struct Props {
    pub layer: String,
    pub color: Col,
    pub lineweight: Lw,
    /// The linetype name in upper case (`BYLAYER`, `BYBLOCK`, `CONTINUOUS` or a table entry).
    pub linetype: String,
    pub ltscale: f64,
    pub alpha: Alpha,
}

impl Props {
    fn read(c: &model::Common) -> Self {
        let alpha = match c.transparency {
            model::Transparency::Alpha(a) => Alpha::Opacity(f32::from(a) / 255.0),
            model::Transparency::ByBlock => Alpha::ByBlock,
            model::Transparency::ByLayer => Alpha::ByLayer,
        };
        Self {
            layer: c.layer.clone(),
            color: c.color.into(),
            lineweight: c.lineweight.into(),
            linetype: c.linetype.as_deref().unwrap_or("BYLAYER").to_uppercase(),
            ltscale: c.ltscale,
            alpha,
        }
    }
}

/// Text, of one line or several.
#[derive(Clone, Debug)]
pub(crate) struct TextItem {
    pub text: String,
    /// Cap height, in drawing units.
    pub height: f64,
    /// Text space (the first baseline's start at the origin, x along it, y up; drawing units) to
    /// world coordinates.
    pub xf: Affine,
    /// Width factor (1: as designed).
    pub width: f64,
    pub justify: Justify,
    /// The text style (upper case).
    pub style: String,
    /// A font family the text names itself (multiline text's font changes).
    pub family: Option<String>,
    /// Baseline-to-baseline distance (drawing units), for several lines.
    pub leading: Option<f64>,
    /// The distance aligned and fit text run along their baseline.
    pub span: Option<Span>,
    /// The width the drawing wraps the lines of multiline text to (drawing units).
    pub column: Option<f64>,
}

/// How text fills the distance between its two points (drawing units).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Span {
    /// Stretched or squeezed across, its height kept.
    Fit(f64),
    /// Scaled as a whole, height included.
    Aligned(f64),
}

impl Span {
    /// The scale that makes text `natural` long run the span, within [`SPAN_SCALE`] (None when
    /// either length is degenerate).
    pub fn scale(self, natural: f64) -> Option<f64> {
        let (Self::Fit(d) | Self::Aligned(d)) = self;
        let k = d / natural;
        (k.is_finite() && k > 0.0).then(|| k.clamp(SPAN_SCALE.0, SPAN_SCALE.1))
    }
}

/// A block reference: one transform per copy (an array insert makes several), each from the
/// block's coordinates (less its base point) to world coordinates.
#[derive(Clone, Debug)]
pub(crate) struct InsertItem {
    /// The block (upper case).
    pub block: String,
    pub cells: Vec<Affine>,
    /// Its attributes' text.
    pub attribs: Vec<Item>,
}

/// A raster image: the file its IMAGEDEF names, shown on a parallelogram.
#[derive(Clone, Debug)]
pub(crate) struct ImageItem {
    /// The handle of its IMAGEDEF.
    pub def: Option<u64>,
    /// The lower-left corner, and one pixel along the width and up the height (world
    /// coordinates, drawing units).
    pub insert: Point,
    pub u: Vec2,
    pub v: Vec2,
    /// Its size in pixels (0: its IMAGEDEF's).
    pub size: [f64; 2],
    /// The clip boundary in pixel space ([`ImageItem::placement`]); `None`: the whole image.
    pub clip: Option<Vec<Point>>,
    /// For an image of a referenced drawing: its IMAGEDEF's file as that drawing names it, a
    /// relative path made relative to that drawing's folder (`def` is cleared when that drawing has
    /// no such IMAGEDEF, so the imported drawing's own IMAGEDEFs are not used for it).
    pub file: Option<std::rc::Rc<super::reader::ImageFile>>,
}

impl ImageItem {
    /// Pixel space (the top-left corner at the origin, x right, y down, one unit a pixel) to world
    /// coordinates, for an image `height` pixels high.
    pub fn placement(&self, height: f64) -> Affine {
        let top = self.insert + self.v * height;
        Affine::new([self.u.x, self.u.y, -self.v.x, -self.v.y, top.x, top.y])
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Geom {
    /// A path in world coordinates; `fill`: a filled area (hatch, solid), else a line of
    /// `width` drawing units (0: the lineweight).
    Path {
        bp: BezPath,
        fill: bool,
        width: f64,
    },
    /// A hatch filled with a gradient, a pattern hatch's lines, or areas that may overlap (`bp`,
    /// world coordinates).
    Shaded {
        bp: BezPath,
        shade: Shade,
    },
    Text(TextItem),
    Insert(InsertItem),
    Image(ImageItem),
}

/// How a [`Geom::Shaded`] path paints.
#[derive(Clone, Debug)]
pub(crate) enum Shade {
    /// The area filled with a gradient.
    Gradient(Box<Grad>),
    /// Pattern lines, stroked at the lineweight without a linetype; `dots`: some pieces have no
    /// length and need round caps to show.
    Pattern { dots: bool },
    /// The area filled with the entity's color by the non-zero rule: where outlines drawn the same
    /// way round overlap, it stays filled.
    Solid,
}

/// An entity as art, or a part of one: its geometry and its properties.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub props: Props,
    pub geom: Geom,
    /// For one of several parts of an entity: the entity's number. Its parts follow each other,
    /// and are drawn as one group.
    pub entity: Option<u32>,
    /// A solid hatch in the form the DXF export writes ([`is_plain_hatch`]).
    pub plain_hatch: bool,
}

impl Item {
    pub fn new(props: &Props, geom: Geom) -> Self {
        Self { props: props.clone(), geom, entity: None, plain_hatch: false }
    }
}

/// Whether `kind` is a solid hatch like the ones the DXF export writes after the outlines of a fill:
/// polyline loops filled by the even-odd rule that follow no other entities.
fn is_plain_hatch(kind: &model::EntityKind) -> bool {
    let model::EntityKind::Hatch(h) = kind else { return false };
    h.solid
        && !h.associative
        && h.style == 0
        && h.gradient.is_none()
        && h.loops.iter().all(|l| l.sources.is_empty() && matches!(l.path, HatchPath::Polyline { .. }))
}

/// The tags (upper case) and texts of attributes, each with whether it is multiline text.
type TagTexts = HashSet<(String, String, bool)>;

/// What a block read from a referenced drawing brings from there.
pub(crate) struct Referenced {
    /// What `rename` in `build` puts before the names its art uses, with the bar.
    pub prefix: String,
    /// The lookups of that drawing.
    pub refs: Rc<Refs>,
}

/// Turns entity records into items, noting what it leaves out.
#[derive(Default)]
pub(crate) struct Converter {
    /// Entity types left out, with how many.
    pub skipped: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    /// How many chunks the drawing is read in: the limits of all its entities hold for one. One chunk once
    /// there wasn't the memory for more ([`Self::keep_to_one_chunk`]).
    pub(super) chunks: Chunks,
    /// Whether there wasn't the memory for more than one chunk.
    pub(super) is_short: bool,
    /// What all the items took when there was last the memory for another batch of them.
    pub(super) checked_at: Option<super::build::Cost>,
    /// How many array copies, and dashes of pattern hatches, there was free memory for when it was last asked.
    cells_room: i64,
    pieces_room: usize,
    /// Array insert copies made so far, against [`MAX_TOTAL_CELLS`].
    cells: i64,
    /// The pattern budget shared by entity sections and blocks.
    patterns: hatch::Budget,
    /// The lookups of the drawing whose entities are converted.
    pub(super) refs: Rc<Refs>,
    /// How points show: as the imported drawing says, in referenced drawings too.
    pub(super) points: PointStyle,
    /// Which attributes show: as the imported drawing says, in referenced drawings too.
    pub(super) attributes: AttributeDisplay,
    /// The constant attributes that blocks show, as [`Self::shown_constants`] found them, by the
    /// block's name (upper case, with `prefix`).
    shown_constants: HashMap<String, Rc<TagTexts>>,
    /// The blocks read from referenced drawings, by the same names.
    referenced: HashMap<String, Referenced>,
    /// The entities being converted are a block's.
    pub(super) in_block: bool,
    /// That block is a dimension's art.
    in_dimension: bool,
    /// How many entities came in as several parts.
    entities: u32,
    /// How many attributes the blocks of multileaders have so far.
    pub(super) leader_attribs: usize,
    /// How many bytes of names the parts of multilines have so far.
    pub(super) mline_names: usize,
    /// How many bytes of those names past one chunk's there was free memory for when it was last asked.
    pub(super) mline_names_room: usize,
    /// There wasn't the memory for more names, so it isn't asked again.
    pub(super) mline_names_full: bool,
    /// How many path elements the entities in several parts have so far.
    part_elements: usize,
    /// The layers of the imported drawing that are off or frozen (upper case).
    hidden: HashSet<String>,
    /// What `rename` in `build` puts before the names the block being converted uses, with the bar;
    /// empty in the imported drawing.
    prefix: String,
    /// How many bytes that is, in upper case too.
    prefix_bytes: usize,
}

const PATTERN_HATCH: &str = "pattern hatches without usable pattern lines come in as their boundaries";
const DENSE_PATTERN: &str =
    "pattern hatches of more than 20,000 dashes, 200,000 boundary edges or 20,000,000 clipping steps come in as their boundaries";
const MANY_PATTERNS: &str =
    "the drawing's pattern hatches have more than 2,000,000 dashes in all for each 64 MB of the drawing: the rest come in as their boundaries";
const MUCH_PATTERN_WORK: &str = "the drawing's pattern hatches take too much work to clip: the rest come in as their boundaries";
const MUCH_ISLAND_WORK: &str = "hatches with too many boundary points to sort into islands are filled as if every loop were a boundary";
const MESH_VERTICES: &str = "polygon meshes and polyface mesh faces whose vertices are missing are left out";
const BIG_ARRAY: &str = "array inserts are limited to 10,000 copies each";
pub(super) const MANY_ARRAYS: &str = "array inserts are limited to 2,000,000 copies in all for each 64 MB of the drawing";
const FAR_AWAY: &str = "entities with coordinates out of range are left out";
const MANY_PART_ELEMENTS: &str = "points, leaders and multilines past 4,000,000 path points in all for each 64 MB of the drawing are left out";
const TEXT_FILLS: &str = "fills behind multiline text are left out";
const TEXT_FRAMES: &str = "frames around multiline text are left out";
const FLAT_IMAGES: &str = "images with no width or height are left out";
const IMAGE_ADJUSTMENTS: &str = "the brightness, contrast and fade of images are left out";
const OPAQUE_IMAGES: &str = "images set to show opaque keep their file's transparency";
const INVERTED_CLIPS: &str = "inverted image clips are left out: those images show whole";
const REGION_CURVES: &str = "region edges of some curve types come in as straight lines";
const REGION_BROKEN: &str = "regions whose outlines break off are closed with straight lines";
const REGION_AMBIGUOUS: &str = "region edges on curves that cross themselves may come in along the wrong part of the curve";

impl Converter {
    /// A converter for the imported drawing, whose lookups are `refs`, whose layers `hidden`
    /// (upper case) are off or frozen, and whose blocks `referenced` come from other drawings.
    pub fn new(refs: Rc<Refs>, hidden: HashSet<String>, referenced: HashMap<String, Referenced>) -> Self {
        Self { points: refs.points, attributes: refs.attribute_display, refs, hidden, referenced, ..Self::default() }
    }

    /// Allows the drawing the limits of one chunk for each of its `chunks`. Called before any entity is
    /// converted.
    pub fn set_chunks(&mut self, chunks: Chunks) {
        self.chunks = chunks;
        self.patterns = hatch::Budget::of(chunks);
    }

    pub(super) fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    fn skip(&mut self, kind: &str) {
        *self.skipped.entry(kind.to_string()).or_default() += 1;
    }

    /// The items of `records` (an entity section or a block), in drawing order.
    pub fn items(&mut self, records: &[EntityRecord<'_>]) -> Vec<Item> {
        let mut out = Vec::new();
        for e in records {
            // The import fails once it is done here ([`super::build::Build::run`]).
            if cancel::is_cancelled() {
                break;
            }
            let m = model::Entity::read(e);
            // Invisible entities.
            if !m.common.visible {
                continue;
            }
            if let Some(parts) = self.parts(e, &m) {
                self.add_parts(parts, &mut out);
                continue;
            }
            match self.geom(e, &m).map(usable_paint) {
                Some(geom) if !in_range(&geom) => self.warn(FAR_AWAY),
                Some(geom) => out.push(Item { plain_hatch: is_plain_hatch(&m.kind), ..Item::new(&Props::read(&m.common), geom) }),
                None if is_known(e.kind) => {}
                None => self.skip(e.kind),
            }
        }
        out
    }

    /// Convert block `name` with its own drawing's lookups, keeping shared limits and warnings.
    /// The name of an external reference gets put before the names its art uses. In a drawing of
    /// more than one chunk, `converted` gets each batch of items, may keep the rest to one chunk, and leaves
    /// that batch and the rest out with `false`.
    /// Fails when the entities of a referenced drawing can't be read.
    pub fn block_items(
        &mut self,
        name: &str,
        def: &BlockDef<'_>,
        mut converted: impl FnMut(&mut Self, &[Item]) -> bool,
    ) -> Result<Vec<Item>, String> {
        let dimension = block_name(name).get(..2).is_some_and(|s| s.eq_ignore_ascii_case("*D"));
        let prefix = def.prefix.as_ref().map_or_else(String::new, |p| format!("{p}|"));
        // Upper case, as linetypes take it, can be longer.
        let prefix_bytes = prefix.len().max(prefix.to_uppercase().len());
        let refs = std::mem::replace(&mut self.refs, def.refs.clone());
        let in_block = std::mem::replace(&mut self.in_block, true);
        let in_dimension = std::mem::replace(&mut self.in_dimension, dimension);
        let prefix = std::mem::replace(&mut self.prefix, prefix);
        let prefix_bytes = std::mem::replace(&mut self.prefix_bytes, prefix_bytes);
        let items = if def.batches.is_none() && self.chunks == Chunks::default() && !self.is_short {
            Ok(self.items(&def.records))
        } else {
            self.items_in_batches(def, &mut converted)
        };
        (self.refs, self.in_block, self.in_dimension) = (refs, in_block, in_dimension);
        (self.prefix, self.prefix_bytes) = (prefix, prefix_bytes);
        items
    }

    /// The items of `def`, a batch at a time, until `converted` or a cancel stops them.
    fn items_in_batches(&mut self, def: &BlockDef<'_>, converted: &mut impl FnMut(&mut Self, &[Item]) -> bool) -> Result<Vec<Item>, String> {
        let mut items = Vec::new();
        let mut add = |records: &[EntityRecord<'_>]| {
            let batch = self.items(records);
            let kept = converted(self, &batch);
            if kept {
                items.extend(batch);
            }
            kept && !cancel::is_cancelled()
        };
        if let Some(parts) = def.batches {
            let mut more = true;
            // The progress is that of the imported drawing. An error is the only way to end the read early.
            let read = cancel::quiet(|| {
                parts.each_batch(|entities| {
                    more = add(&records_in(entities, false));
                    if more { Ok(()) } else { Err(CANCELED.into()) }
                })
            });
            // Any other error, such as that the file changed, leaves no items to keep.
            if !more && (cancel::is_cancelled() || read.as_ref().is_err_and(|why| why == CANCELED)) {
                return Ok(items);
            }
            read?;
        }
        for records in def.records.chunks(super::build::HELD_BATCH) {
            if !add(records) {
                break;
            }
        }
        Ok(items)
    }

    /// Whether a block's art on `layer` shows: art on layer 0 is on the layer of what places the
    /// block.
    pub(super) fn shows_in_block(&self, layer: &str) -> bool {
        self.shows_under(&self.prefix, layer)
    }

    /// [`Self::shows_in_block`] for a block whose names get `prefix` put before them.
    fn shows_under(&self, prefix: &str, layer: &str) -> bool {
        layer == "0" || !self.hidden.contains(&format!("{prefix}{layer}").to_uppercase())
    }

    /// Whether an attribute on `layer` shows, of an insert or multileader on layer `placed`. One on
    /// that same layer comes in with it, also when the layer is hidden. So does one on layer 0,
    /// which takes the layer of its insert or multileader as the block's art does (`layer_name` in
    /// `build`). `placed` counts as it is named: layer 0 inside a block is not the layer of what
    /// places that block.
    pub(super) fn shows_with(&self, layer: &str, placed: &str) -> bool {
        // No copy of `placed`: each of many attributes is compared with it.
        fn upper(s: &str) -> impl Iterator<Item = char> {
            s.chars().flat_map(char::to_uppercase)
        }
        self.shows_in_block(layer) || upper(layer).eq(upper(placed))
    }

    /// Whether a block shows its constant attribute `constant`.
    pub(super) fn shows_constant(&self, constant: &Constant) -> bool {
        self.attributes.shows(constant.flags) && self.shows_in_block(&constant.layer)
    }

    /// The tag (upper case) and text of each constant attribute that `block` (upper case) shows, and
    /// whether it is multiline text.
    fn shown_constants(&mut self, block: &str) -> Rc<TagTexts> {
        let name = format!("{}{block}", self.prefix).to_uppercase();
        if let Some(shown) = self.shown_constants.get(&name) {
            return shown.clone();
        }
        // The art of a referenced drawing replaces a copy of the block that this one saved.
        let (prefix, refs) = self.referenced.get(&name).map_or((&self.prefix, &self.refs), |r| (&r.prefix, &r.refs));
        // A reference itself has no name there: its art is that drawing's model space.
        let constants = name.strip_prefix(&prefix.to_uppercase()).and_then(|own| refs.constants.get(own));
        let Some(constants) = constants.filter(|c| !c.is_empty()) else { return Rc::default() };
        let shows = |c: &Constant| self.attributes.shows(c.flags) && self.shows_under(prefix, &c.layer);
        let shown: TagTexts = constants.iter().filter(|(_, c)| shows(c)).map(|(tag, c)| (tag.clone(), c.text.clone(), c.multiline)).collect();
        let shown = Rc::new(shown);
        self.shown_constants.insert(name, shown.clone());
        shown
    }

    /// The bytes of `layer` and `linetype` as the import keeps them: with the name of their external
    /// reference before them, where `rename` in `build` puts it.
    pub(super) fn name_bytes(&self, layer: &str, linetype: &str) -> usize {
        let layer_prefix = if layer == "0" { 0 } else { self.prefix_bytes };
        let linetype_prefix = if is_keyword_linetype(linetype) { 0 } else { self.prefix_bytes };
        [layer.len(), layer_prefix, linetype.len(), linetype_prefix].into_iter().fold(0, usize::saturating_add)
    }

    /// The parts of an entity that can have several: points, leaders and multilines. `None` for
    /// any other entity.
    fn parts(&mut self, e: &EntityRecord<'_>, m: &model::Entity) -> Option<Vec<Item>> {
        use model::EntityKind::{Leader, MLeader, MLine, Point};
        // A block's art on a hidden layer is never drawn, so it takes nothing from the limits.
        if self.in_block && matches!(m.kind, Point { .. } | Leader(_) | MLeader(_) | MLine(_)) && !self.shows_in_block(&m.common.layer) {
            return Some(vec![]);
        }
        match &m.kind {
            // The points a dimension's block measures between, which don't print.
            model::EntityKind::Point { .. } if self.in_dimension && m.common.layer.eq_ignore_ascii_case(DEFPOINTS) => Some(vec![]),
            model::EntityKind::Point { location, angle } => Some(self.mark(point(*location), *angle, &Props::read(&m.common))),
            model::EntityKind::Leader(l) => Some(self.leader(l, e, &Props::read(&m.common))),
            model::EntityKind::MLeader(l) => Some(self.mleader(l, e, &Props::read(&m.common))),
            model::EntityKind::MLine(l) => Some(self.mline(l, &Props::read(&m.common))),
            _ => None,
        }
    }

    /// Add the parts of one entity to `out`, unless one is out of range or they go past
    /// [`MAX_PART_ELEMENTS`].
    fn add_parts(&mut self, mut parts: Vec<Item>, out: &mut Vec<Item>) {
        if !parts.iter().all(|p| in_range(&p.geom)) {
            self.warn(FAR_AWAY);
            return;
        }
        let elements = parts.iter().fold(self.part_elements, |n, p| match &p.geom {
            Geom::Path { bp, .. } | Geom::Shaded { bp, .. } => n.saturating_add(bp.elements().len()),
            Geom::Text(_) | Geom::Insert(_) | Geom::Image(_) => n,
        });
        if elements > self.chunks.count(MAX_PART_ELEMENTS) {
            self.warn(MANY_PART_ELEMENTS);
            return;
        }
        self.part_elements = elements;
        if parts.len() > 1 {
            self.entities = self.entities.wrapping_add(1);
            for p in &mut parts {
                p.entity = Some(self.entities);
            }
        }
        out.append(&mut parts);
    }

    fn geom(&mut self, e: &EntityRecord<'_>, m: &model::Entity) -> Option<Geom> {
        let g = e.groups();
        let path = |bp: BezPath| Some(Geom::Path { bp, fill: false, width: 0.0 });
        let ocs = ocs(m.common.extrusion);
        match &m.kind {
            model::EntityKind::Line { start, end } => {
                let mut bp = BezPath::new();
                bp.move_to(point(*start));
                bp.line_to(point(*end));
                path(bp)
            }
            model::EntityKind::Circle { center, radius } => path(transformed(curve::arc(point(*center), *radius, 0.0, std::f64::consts::TAU)?, ocs)),
            model::EntityKind::Arc { center, radius, start_angle, end_angle } => {
                let sweep = ccw_sweep(*start_angle, *end_angle);
                path(transformed(curve::arc(point(*center), *radius, start_angle.to_radians(), sweep.to_radians())?, ocs))
            }
            model::EntityKind::Ellipse { center, major, ratio, start, end } => {
                path(ellipse(m.common.extrusion, *center, *major, *ratio, *start, *end)?)
            }
            model::EntityKind::LwPolyline(p) => lwpolyline(p, ocs),
            model::EntityKind::Polyline(p) => self.polyline(p, &g, ocs),
            model::EntityKind::Spline(s) => path(spline(s)?),
            model::EntityKind::Helix(h) => path(spline(&h.spline)?),
            model::EntityKind::Solid { corners } | model::EntityKind::Trace { corners } => {
                let [a, b, c, d] = corners.map(point);
                // The corners zigzag: the outline runs 1, 2, 4, 3.
                Some(Geom::Path { bp: transformed(polygon(&[a, b, d, c]), ocs), fill: true, width: 0.0 })
            }
            model::EntityKind::Face3d { corners, hidden_edges } => {
                // Bit n of group 70 hides the edge from corner n.
                let corners: Vec<(Point, bool)> = corners.iter().enumerate().map(|(i, c)| (point(*c), hidden_edges & (1 << i) == 0)).collect();
                let mut bp = BezPath::new();
                face(&mut bp, &corners);
                (!bp.elements().is_empty()).then_some(bp).and_then(path)
            }
            model::EntityKind::Hatch(h) => self.hatch(h, ocs, Props::read(&m.common).color),
            model::EntityKind::Text(t) => text(t, &g, false, ocs).map(Geom::Text),
            model::EntityKind::MText(t) => {
                let text = mtext(t, e.tags)?;
                self.note_back(TextBack::read(model::text::split_embedded(e.tags).0), &m.common.layer);
                Some(Geom::Text(text))
            }
            // The block shows its constant attributes itself.
            model::EntityKind::AttDef(a) if self.in_block && self.attributes.shows(a.flags) => {
                let (text, _) = constant_attribute(e)?;
                self.note_back(TextBack::of_attribute(a, e.tags), &m.common.layer);
                Some(Geom::Text(text))
            }
            model::EntityKind::Insert(ins) => self.insert(ins, &m.common.layer, &e.followers, ocs),
            // A dimension draws the anonymous block of its lines, arrows and text.
            model::EntityKind::Dimension(d) => {
                Some(Geom::Insert(InsertItem { block: d.block.as_ref()?.to_uppercase(), cells: vec![Affine::IDENTITY], attribs: vec![] }))
            }
            // Group 70 without its Show Image bit: a hidden image (an IMAGE without group 70 shows).
            model::EntityKind::Image(_) if g.i(70).is_some_and(|flags| flags & 1 == 0) => None,
            model::EntityKind::Image(im) => self.image(im, g.i(70).is_some()),
            _ if e.kind == "REGION" => self.region(e),
            _ => None,
        }
    }

    /// An IMAGE (its points are in world coordinates).
    fn image(&mut self, im: &model::Image, has_display: bool) -> Option<Geom> {
        let (u, v) = (point(im.u).to_vec2(), point(im.v).to_vec2());
        let area = u.cross(v);
        if !(area.is_finite() && area != 0.0) {
            self.warn(FLAT_IMAGES);
            return None;
        }
        if (im.brightness, im.contrast, im.fade) != (50, 50, 0) {
            self.warn(IMAGE_ADJUSTMENTS);
        }
        if has_display && im.display & 8 == 0 {
            self.warn(OPAQUE_IMAGES);
        }
        let clip = if !im.clipping || (has_display && im.display & 4 == 0) {
            None
        } else if im.clip_inverted {
            self.warn(INVERTED_CLIPS);
            None
        } else {
            image_clip(im)
        };
        Some(Geom::Image(ImageItem { def: im.image_def, insert: point(im.insert), u, v, size: im.size, clip, file: None }))
    }

    fn polyline(&mut self, p: &model::Polyline, g: &Groups<'_>, ocs: Affine) -> Option<Geom> {
        // Meshes are in world coordinates, seen from above.
        if p.is_polyface() || p.is_mesh() {
            let bp = if p.is_polyface() { self.polyface(p) } else { self.mesh(p, g) }?;
            return Some(Geom::Path { bp, fill: false, width: 0.0 });
        }
        // Spline frame control points and polyface faces aren't on the line.
        let verts: Vec<Vertex> =
            p.vertices.iter().filter(|v| v.flags & (16 | 128) == 0).map(|v| Vertex { p: point(v.location), bulge: v.bulge }).collect();
        let bp = curve::polyline(&verts, p.closed())?;
        // 3D polylines are in world coordinates; 2D ones in their plane's.
        let bp = if p.is_3d() { bp } else { transformed(bp, ocs) };
        Some(Geom::Path { bp, fill: false, width: p.start_width.max(0.0) })
    }

    /// A polyface mesh's faces: each one's visible edges, closed when all of them are.
    fn polyface(&mut self, p: &model::Polyline) -> Option<BezPath> {
        let points: Vec<Point> = p.vertices.iter().filter(|v| !v.is_face()).map(|v| point(v.location)).collect();
        let mut bp = BezPath::new();
        for f in p.vertices.iter().filter(|v| v.is_face()) {
            // Vertex numbers count from 1, negative when the edge from that vertex is hidden;
            // 0 ends a triangle's list.
            let corners: Option<Vec<(Point, bool)>> = f
                .face
                .iter()
                .take_while(|n| **n != 0)
                .map(|n| {
                    let i = usize::try_from(n.unsigned_abs()).ok()?.checked_sub(1)?;
                    Some((*points.get(i)?, *n > 0))
                })
                .collect();
            match corners {
                Some(corners) => face(&mut bp, &corners),
                None => self.warn(MESH_VERTICES),
            }
        }
        (!bp.elements().is_empty()).then_some(bp)
    }

    /// A polygon mesh as its M lines and N lines. Its vertices go row by row (N to a row); a
    /// smoothed mesh holds its surface's vertices (groups 73 and 74 count them) after the frame.
    fn mesh(&mut self, p: &model::Polyline, g: &Groups<'_>) -> Option<BezPath> {
        let points: Vec<Point> = p.vertices.iter().filter(|v| !v.is_spline_frame()).map(|v| point(v.location)).collect();
        let size = |m: i64, n: i64| {
            let (m, n) = (usize::try_from(m).ok()?, usize::try_from(n).ok()?);
            (m > 0 && n > 0 && m.checked_mul(n) == Some(points.len())).then_some((m, n))
        };
        let (frame, surface) = ((p.m, p.n), (g.i_or(73, 0), g.i_or(74, 0)));
        // Without the frame's vertices only the surface's counts describe the grid.
        let dims = if p.vertices.iter().any(model::Vertex::is_spline_frame) {
            size(surface.0, surface.1)
        } else {
            size(frame.0, frame.1).or_else(|| size(surface.0, surface.1))
        };
        let Some((m, n)) = dims else {
            self.warn(MESH_VERTICES);
            return None;
        };
        let mut bp = BezPath::new();
        for row in points.chunks(n) {
            line(&mut bp, row, p.flags & 32 != 0);
        }
        for col in 0..n {
            let pts: Vec<Point> = (0..m).map(|r| points[r * n + col]).collect();
            line(&mut bp, &pts, p.closed());
        }
        (!bp.elements().is_empty()).then_some(bp)
    }

    /// Whether array copies or hatch dashes exceed one chunk's budget.
    pub fn past_one_chunk(&self) -> bool {
        self.cells > MAX_TOTAL_CELLS as i64 || self.patterns.past_one_chunk(self.chunks)
    }

    /// Keeps to the limits of one chunk from here on: there isn't the memory for more. What is past them is
    /// left out with the warnings of a drawing of one chunk.
    pub fn keep_to_one_chunk(&mut self) {
        self.patterns.keep_to_one_chunk(self.chunks);
        self.chunks = Chunks::default();
        self.is_short = true;
    }

    /// Keeps to one chunk when `more` array copies are past its limit and there isn't the memory for them.
    fn keep_copies_within_memory(&mut self, more: i64) {
        let copies = self.cells.saturating_add(more);
        if self.chunks == Chunks::default() || copies <= self.cells_room.max(MAX_TOTAL_CELLS as i64) {
            return;
        }
        if need_memory(CHUNK_MEMORY).is_err() {
            self.keep_to_one_chunk();
        } else {
            self.cells_room = copies.saturating_add(MAX_TOTAL_CELLS as i64);
        }
    }

    /// Keeps to one chunk when the dashes of another pattern hatch can go past its limit and there isn't the
    /// memory for them.
    fn keep_patterns_within_memory(&mut self) {
        let pieces = self.patterns.pieces_made(self.chunks).saturating_add(hatch::MAX_PIECES);
        if self.chunks == Chunks::default() || pieces <= self.pieces_room.max(hatch::MAX_TOTAL_PIECES) {
            return;
        }
        if need_memory(CHUNK_MEMORY).is_err() {
            self.keep_to_one_chunk();
        } else {
            self.pieces_room = pieces.saturating_add(hatch::MAX_TOTAL_PIECES);
        }
    }

    /// Insert `ins` on `layer`, with the attributes in `followers`.
    fn insert(&mut self, ins: &model::Insert, layer: &str, followers: &[model::Record<'_>], ocs: Affine) -> Option<Geom> {
        let block = Some(ins.block.trim()).filter(|b| !b.is_empty())?.to_uppercase();
        let [sx, sy, _] = ins.scale;
        if sx.abs() < 1e-12 || sy.abs() < 1e-12 {
            return None;
        }
        let place = ocs * Affine::translate(point(ins.insert).to_vec2()) * Affine::rotate(ins.rotation.to_radians());
        let (cols, rows) = (ins.columns, ins.rows);
        let (cs, rs) = (ins.column_spacing, ins.row_spacing);
        let (cols, rows) = if cols.saturating_mul(rows) > MAX_CELLS {
            self.warn(BIG_ARRAY);
            (cols.min(MAX_CELLS), (MAX_CELLS / cols.min(MAX_CELLS)).max(1).min(rows))
        } else {
            (cols, rows)
        };
        self.keep_copies_within_memory(cols * rows);
        // Past the file-wide budget, each insert keeps only its first copy.
        let most = i64::try_from(self.chunks.count(MAX_TOTAL_CELLS)).unwrap_or(i64::MAX);
        let left = most.saturating_sub(self.cells).max(1);
        let (cols, rows) = if cols * rows > left {
            self.warn(MANY_ARRAYS);
            (cols.min(left), (left / cols.min(left)).max(1).min(rows))
        } else {
            (cols, rows)
        };
        self.cells = self.cells.saturating_add(cols * rows);
        let cells = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| (r, c)))
            .map(|(r, c)| place * Affine::translate((c as f64 * cs, r as f64 * rs)) * Affine::scale_non_uniform(sx, sy))
            .collect();
        let attribs = self.attribs(&block, layer, followers);
        Some(Geom::Insert(InsertItem { block, cells, attribs }))
    }

    /// The attributes that show of an insert of `block` (upper case) on `layer`, as text, without
    /// the ones that repeat a constant attribute the block shows.
    fn attribs(&mut self, block: &str, layer: &str, followers: &[model::Record<'_>]) -> Vec<Item> {
        if followers.is_empty() || self.attributes == AttributeDisplay::Off {
            return vec![];
        }
        let constants = self.shown_constants(block);
        let mut out = Vec::new();
        for r in followers {
            let c = model::Common::read(r.tags);
            if !c.visible || !self.shows_with(&c.layer, layer) {
                continue;
            }
            let a = model::Attrib::read("ATTRIB", r.tags);
            if !self.attributes.shows(a.flags) {
                continue;
            }
            let Some((t, multiline)) = attribute_text(&a, r.tags, ocs(c.extrusion)) else { continue };
            if !constants.is_empty() {
                // An insert may repeat multiline text on one line, with its codes. In the text of any
                // other attribute they are characters.
                let coded = (!multiline).then(|| super::text::mtext(&r.groups().s(1).unwrap_or_default()).0);
                let same = [(t.text.clone(), false), (t.text.clone(), true)];
                let mut texts = same.into_iter().chain(coded.map(|text| (text, true)));
                if texts.any(|(text, multiline)| constants.contains(&(a.tag.to_uppercase(), text, multiline))) {
                    continue;
                }
            }
            self.note_back(TextBack::of_attribute(&a, r.tags), layer);
            out.extend(self.attribute(&Props::read(&c), t));
        }
        out
    }

    /// Warn about the fill and the frame in `back`, unless the text's entity is a block's art on
    /// `layer`, which does not show.
    pub(super) fn note_back(&mut self, back: TextBack, layer: &str) {
        if self.in_block && !self.shows_in_block(layer) {
            return;
        }
        if back.fill {
            self.warn(TEXT_FILLS);
        }
        if back.frame {
            self.warn(TEXT_FRAMES);
        }
    }

    /// An attribute's text, unless it is out of range.
    pub(super) fn attribute(&mut self, props: &Props, t: TextItem) -> Option<Item> {
        let geom = Geom::Text(t);
        if !in_range(&geom) {
            self.warn(FAR_AWAY);
            return None;
        }
        Some(Item::new(props, geom))
    }

    /// A region as a filled path: its solid-modeler data as text in groups 1 (a line each) and 3
    /// (the rest of a long line), or, from DXF 2013 on, binary data kept by handle.
    fn region(&mut self, e: &EntityRecord<'_>) -> Option<Geom> {
        let text = acis::text_data(e)?;
        let outline = if text.trim().is_empty() {
            acis::from_binary(self.refs.regions.get(&e.record().handle()?)?, MAX_ELEMENTS)
        } else {
            acis::from_text(&text, MAX_ELEMENTS)
        }?;
        if outline.approximated {
            self.warn(REGION_CURVES);
        }
        if outline.broken {
            self.warn(REGION_BROKEN);
        }
        if outline.ambiguous {
            self.warn(REGION_AMBIGUOUS);
        }
        Some(Geom::Path { bp: outline.path, fill: true, width: 0.0 })
    }

    /// A hatch's art; `own`: its color, which a gradient without color records takes.
    fn hatch(&mut self, h: &model::Hatch, ocs: Affine, own: Col) -> Option<Geom> {
        let mut loops = Vec::new();
        for l in &h.loops {
            let Some(path) = boundary(&l.path) else { break };
            loops.push(path);
        }
        let mut max_depth = match h.style {
            1 => Some(1),
            2 => Some(0),
            _ => None,
        };
        if max_depth.is_some() {
            let elements = loops.iter().fold(0usize, |total, path| total.saturating_add(path.elements().len()));
            // Count each loop's samples against every loop, including its own containment checks.
            if loops.len().saturating_mul(elements).saturating_mul(MAX_ISLAND_SAMPLES) > MAX_ISLAND_WORK {
                self.warn(MUCH_ISLAND_WORK);
                max_depth = None;
            }
        }
        let nesting: Vec<_> = if max_depth.is_some() {
            loops
                .iter()
                .map(|path| {
                    let bounds = path.bounding_box();
                    // Center each loop independently so distant loops do not erase small geometry.
                    let center = bounds.center();
                    let local = transformed(path.clone(), Affine::translate(-center.to_vec2()));
                    let area = local.area();
                    // Area divided by perimeter measures thickness independently of the loop's rotation.
                    let perimeter = local.perimeter(bounds.width().max(bounds.height()) * 1e-3);
                    let inset = if perimeter > 0.0 { area.abs() / perimeter * 1e-3 * area.signum() } else { 0.0 };
                    let step = local.segments().count().div_ceil(MAX_ISLAND_SAMPLES).max(1);
                    let mut samples: Vec<_> = local
                        .segments()
                        .step_by(step)
                        .filter_map(|segment| {
                            let tangent = match segment {
                                PathSeg::Line(line) => line.deriv().eval(0.5),
                                PathSeg::Quad(quad) => quad.deriv().eval(0.5),
                                PathSeg::Cubic(cubic) => cubic.deriv().eval(0.5),
                            }
                            .to_vec2();
                            let tangent = if tangent.hypot() > 0.0 { tangent } else { segment.end() - segment.start() };
                            let length = tangent.hypot();
                            if length == 0.0 {
                                return None;
                            }
                            // Positive area puts the interior to the left of the tangent in y-up coordinates.
                            Some(segment.eval(0.5) + Vec2::new(-tangent.y, tangent.x) * (inset / length))
                        })
                        .take(MAX_ISLAND_SAMPLES)
                        .filter(|sample| local.winding(*sample) != 0)
                        .collect();
                    if samples.is_empty()
                        && let Some(PathEl::MoveTo(first)) = local.elements().first()
                    {
                        samples.push(*first);
                    }
                    (bounds, center, local, area.abs(), samples)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut bp = BezPath::new();
        for (i, path) in loops.iter().enumerate() {
            if let Some(limit) = max_depth {
                let (bounds, center, _, area, samples) = &nesting[i];
                // Require geometric containment and a majority of samples so a shared
                // edge or a single vertex on the boundary does not decide nesting.
                let depth = nesting
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| {
                        let (other_bounds, other_center, other, other_area, _) = &nesting[*j];
                        let offset = *center - *other_center;
                        *j != i
                            && area < other_area
                            && bounds.x0 >= other_bounds.x0
                            && bounds.y0 >= other_bounds.y0
                            && bounds.x1 <= other_bounds.x1
                            && bounds.y1 <= other_bounds.y1
                            && samples.iter().filter(|p| other.winding(**p + offset) != 0).count() > samples.len() / 2
                    })
                    .count();
                if depth > limit {
                    continue;
                }
            }
            bp.extend(path.iter());
        }
        if bp.elements().is_empty() {
            return None;
        }
        if let Some(g) = &h.gradient {
            let shade = hatch::gradient(g, &bp, ocs, own).map(|g| Shade::Gradient(Box::new(g)));
            let bp = transformed(bp, ocs);
            return Some(match shade {
                Some(shade) => Geom::Shaded { bp, shade },
                None => Geom::Path { bp, fill: true, width: 0.0 },
            });
        }
        if h.solid {
            return Some(Geom::Path { bp: transformed(bp, ocs), fill: true, width: 0.0 });
        }
        // The pattern lines are in the hatch's plane, as its boundary is.
        let doubled;
        let lines = if h.pattern_type == 0 && h.double && h.pattern_lines.len() == 1 {
            doubled = hatch::doubled(&h.pattern_lines);
            &doubled
        } else {
            &h.pattern_lines
        };
        self.keep_patterns_within_memory();
        match hatch::pattern(lines, &bp, &mut self.patterns) {
            Ok((lines, _)) if lines.elements().is_empty() => None,
            Ok((lines, dots)) => Some(Geom::Shaded { bp: transformed(lines, ocs), shade: Shade::Pattern { dots } }),
            Err(why) => {
                self.warn(match why {
                    NoPattern::Undefined => PATTERN_HATCH,
                    NoPattern::TooDense => DENSE_PATTERN,
                    NoPattern::DrawingPieces => MANY_PATTERNS,
                    NoPattern::DrawingWork => MUCH_PATTERN_WORK,
                });
                Some(Geom::Path { bp: transformed(bp, ocs), fill: false, width: 0.0 })
            }
        }
    }
}

/// A gradient hatch whose gradient cannot be placed (numbers out of range) as a solid fill.
fn usable_paint(g: Geom) -> Geom {
    match g {
        Geom::Shaded { bp, shade: Shade::Gradient(grad) } => {
            let geom = &grad.geom;
            let finite = |p: Point| p.x.is_finite() && p.y.is_finite();
            if finite(geom.start) && finite(geom.end) && geom.aspect.is_finite() && geom.focal.is_none_or(finite) {
                Geom::Shaded { bp, shade: Shade::Gradient(grad) }
            } else {
                Geom::Path { bp, fill: true, width: 0.0 }
            }
        }
        g => g,
    }
}

/// Is the geometry within [`MAX_COORD`] of the origin? A gradient's handles may lie beyond it.
fn in_range(g: &Geom) -> bool {
    let origin = |m: &Affine| near(m.translation().to_point());
    match g {
        Geom::Path { bp, width, .. } => {
            curve::bounds(bp).is_some_and(|b| near(Point::new(b.x0, b.y0)) && near(Point::new(b.x1, b.y1))) && *width <= MAX_COORD
        }
        Geom::Shaded { bp, .. } => curve::bounds(bp).is_some_and(|b| near(Point::new(b.x0, b.y0)) && near(Point::new(b.x1, b.y1))),
        Geom::Text(t) => text_in_range(t),
        Geom::Insert(i) => i.cells.iter().all(|m| origin(m) && m.as_coeffs().iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)),
        Geom::Image(i) => {
            let [w, h] = i.size;
            let far = i.insert + i.u * w + i.v * h;
            near(i.insert) && near(far) && [i.u.x, i.u.y, i.v.x, i.v.y, w, h].iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)
        }
    }
}

fn near(p: Point) -> bool {
    p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD
}

/// [`in_range`] of a text.
pub(super) fn text_in_range(t: &TextItem) -> bool {
    near(t.xf.translation().to_point()) && t.height <= MAX_COORD
}

/// The clip boundary of IMAGE `im` in pixel space ([`ImageItem::placement`]): two opposite corners
/// of a rectangle, or a polygon of three points or more. The boundary's points are pixel centres
/// counted from the top-left pixel, so the image's own corners are at (−0.5, −0.5) and
/// (width − 0.5, height − 0.5). `None` when it has too few points.
fn image_clip(im: &model::Image) -> Option<Vec<Point>> {
    let pts: Vec<Point> = im.clip.iter().map(|[x, y]| Point::new(x + 0.5, y + 0.5)).collect();
    match pts.as_slice() {
        [a, b] if im.clip_type == 1 => {
            let (x0, x1, y0, y1) = (a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y));
            Some(vec![Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)])
        }
        p if p.len() >= 3 => Some(p.to_vec()),
        _ => None,
    }
}

/// Entity types that are read but draw nothing themselves (or were reported when read).
fn is_known(kind: &str) -> bool {
    matches!(
        kind,
        "LINE"
            | "CIRCLE"
            | "ARC"
            | "ELLIPSE"
            | "LWPOLYLINE"
            | "POLYLINE"
            | "SPLINE"
            | "SOLID"
            | "TRACE"
            | "3DFACE"
            | "HATCH"
            | "TEXT"
            | "ATTRIB"
            | "MTEXT"
            | "INSERT"
            | "DIMENSION"
            | "IMAGE"
            | "ATTDEF"
            | "SEQEND"
            | "VERTEX"
    )
}

/// The sweep from `start` to `end` degrees counter-clockwise, in (0, 360].
fn ccw_sweep(start: f64, end: f64) -> f64 {
    let s = (end - start).rem_euclid(360.0);
    if s < 1e-9 { 360.0 } else { s }
}

pub(super) fn transformed(mut bp: BezPath, m: Affine) -> BezPath {
    if m != Affine::IDENTITY {
        bp.apply_affine(m);
    }
    bp
}

pub(super) fn polygon(pts: &[Point]) -> BezPath {
    let mut bp = BezPath::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
    }
    bp.close_path();
    bp
}

/// Adds the line through `pts` to `bp`, closed if `closed` (nothing for fewer than two points).
pub(super) fn line(bp: &mut BezPath, pts: &[Point], closed: bool) {
    if pts.len() < 2 {
        return;
    }
    for (i, p) in pts.iter().enumerate() {
        if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
    }
    if closed {
        bp.close_path();
    }
}

/// Adds a face's outline to `bp`: its corners with whether the edge from each to the next is
/// visible. All visible, the outline is closed; otherwise each run of visible edges is an open
/// line.
fn face(bp: &mut BezPath, corners: &[(Point, bool)]) {
    let pts: Vec<Point> = corners.iter().map(|c| c.0).collect();
    let Some(hidden) = corners.iter().position(|c| !c.1) else {
        line(bp, &pts, true);
        return;
    };
    // Start after a hidden edge, so that no run is split where the list wraps.
    let n = corners.len();
    let mut run: Vec<Point> = Vec::new();
    for k in 1..=n {
        let i = (hidden + k) % n;
        if corners[i].1 {
            if run.is_empty() {
                run.push(pts[i]);
            }
            run.push(pts[(i + 1) % n]);
        } else {
            line(bp, &run, false);
            run.clear();
        }
    }
    line(bp, &run, false);
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A planar entity's coordinate system seen from above: its x and y axes in world space by the
/// arbitrary axis algorithm (identity for drawings in the world's plane; extruded along −z it
/// mirrors x).
fn ocs(extrusion: model::Point) -> Affine {
    let [ax, ay, _] = model::ocs_axes(extrusion);
    if ax == [1.0, 0.0, 0.0] && ay == [0.0, 1.0, 0.0] {
        return Affine::IDENTITY;
    }
    Affine::new([ax[0], ax[1], ay[0], ay[1], 0.0, 0.0])
}

fn ellipse(extrusion: model::Point, centre: model::Point, major: model::Point, ratio: f64, start: f64, end: f64) -> Option<BezPath> {
    let centre = point(centre);
    let major = point(major).to_vec2();
    if ratio <= 0.0 || major.hypot() < 1e-12 {
        return None;
    }
    // The minor axis is the major one turned a quarter about the extrusion direction.
    let n = model::ocs_axes(extrusion)[2];
    let m = cross(n, [major.x, major.y, 0.0]);
    let minor = Vec2::new(m[0], m[1]) * ratio;
    let sweep = ccw_sweep(start.to_degrees(), end.to_degrees()).to_radians();
    curve::ellipse(Affine::new([major.x, major.y, minor.x, minor.y, centre.x, centre.y]), start, sweep)
}

fn lwpolyline(p: &model::LwPolyline, ocs: Affine) -> Option<Geom> {
    let verts: Vec<Vertex> = p.vertices.iter().map(|v| Vertex { p: Point::new(v.x, v.y), bulge: v.bulge }).collect();
    let bp = transformed(curve::polyline(&verts, p.closed)?, ocs);
    // One width for every vertex is the line's width.
    let widths: Vec<f64> = p.vertices.iter().flat_map(|v| [v.start_width, v.end_width]).collect();
    let uniform = widths.first().filter(|w| widths.iter().all(|x| (x - *w).abs() < 1e-12)).copied();
    let width = Some(p.const_width).filter(|w| *w > 0.0).or(uniform).unwrap_or(0.0).max(0.0);
    Some(Geom::Path { bp, fill: false, width })
}

fn spline(s: &model::Spline) -> Option<BezPath> {
    let ctrl: Vec<Point> = s.control.iter().map(|p| point(*p)).collect();
    let degree = usize::try_from(s.degree).ok()?;
    let weights = (s.flags & 4 != 0 && s.weights.len() == ctrl.len()).then_some(s.weights.as_slice());
    curve::nurbs(degree, &s.knots, &ctrl, weights)
        .map(|mut path| {
            if s.flags & 1 != 0 {
                path.close_path();
            }
            path
        })
        .or_else(|| curve::through(&s.fit.iter().map(|p| point(*p)).collect::<Vec<_>>(), s.flags & 1 != 0))
}

/// One hatch boundary loop, closed.
fn boundary(path: &HatchPath) -> Option<BezPath> {
    let xy = |p: &[f64; 2]| Point::new(p[0], p[1]);
    match path {
        HatchPath::Polyline { vertices, .. } => {
            let verts: Vec<Vertex> = vertices.iter().map(|[x, y, b]| Vertex { p: Point::new(*x, *y), bulge: *b }).collect();
            curve::polyline(&verts, true)
        }
        HatchPath::Edges(edges) => {
            let mut bp = BezPath::new();
            for e in edges {
                let seg = match e {
                    HatchEdge::Line { start, end } => {
                        let mut bp = BezPath::new();
                        bp.move_to(xy(start));
                        bp.line_to(xy(end));
                        Some(bp)
                    }
                    HatchEdge::Arc { center, radius, start_angle, end_angle, ccw } => {
                        let sweep = ccw_sweep(*start_angle, *end_angle);
                        // Clockwise arcs have their angles measured clockwise.
                        let (start, sweep) = if *ccw { (*start_angle, sweep) } else { (-start_angle, -sweep) };
                        curve::arc(xy(center), *radius, start.to_radians(), sweep.to_radians())
                    }
                    HatchEdge::Ellipse { center, major, ratio, start_angle, end_angle, ccw } => {
                        let (centre, major) = (xy(center), xy(major).to_vec2());
                        let minor = Vec2::new(-major.y, major.x) * *ratio * if *ccw { 1.0 } else { -1.0 };
                        let sweep = ccw_sweep(*start_angle, *end_angle).to_radians();
                        curve::ellipse(Affine::new([major.x, major.y, minor.x, minor.y, centre.x, centre.y]), start_angle.to_radians(), sweep)
                    }
                    HatchEdge::Spline { degree, rational, knots, control, weights, fit, .. } => {
                        let ctrl: Vec<Point> = control.iter().map(xy).collect();
                        let degree = usize::try_from(*degree).ok()?;
                        let weights = (*rational && weights.len() == ctrl.len()).then_some(weights.as_slice());
                        curve::nurbs(degree, knots, &ctrl, weights).or_else(|| curve::through(&fit.iter().map(xy).collect::<Vec<_>>(), false))
                    }
                };
                append(&mut bp, &seg?);
            }
            if bp.elements().is_empty() {
                return None;
            }
            bp.close_path();
            Some(bp)
        }
    }
}

/// `seg` continuing `bp`: joined by a line when it starts elsewhere.
pub(super) fn append(bp: &mut BezPath, seg: &BezPath) {
    for el in seg.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                let here = bp.elements().last().and_then(|e| e.end_point());
                match here {
                    None => bp.move_to(p),
                    Some(q) if q.distance(p) > 1e-9 => bp.line_to(p),
                    Some(_) => {}
                }
            }
            PathEl::ClosePath => {}
            other => bp.push(other),
        }
    }
}

/// The baseline offset of vertical alignment `v` (0 baseline, 1 bottom, 2 middle, 3 top).
fn baseline(v: i64, height: f64) -> f64 {
    match v {
        1 => height * DESCENT,
        2 => -height / 2.0,
        3 => -height,
        _ => 0.0,
    }
}

/// TEXT, or an ATTRIB's text. The string is read from group 1 as written, so that the caret and
/// percent codes are turned into text once, by `super::text`.
fn text(t: &model::Text, g: &Groups<'_>, attrib: bool, ocs: Affine) -> Option<TextItem> {
    let s = super::text::plain(&g.s(1)?);
    if s.trim().is_empty() {
        return None;
    }
    // An ATTRIB's 73 is its field length: its vertical alignment is 74.
    placed_text(t, s, if attrib { g.i_or(74, 0) } else { t.valign }, ocs)
}

/// The text of a constant attribute (bit 2 of group 70), which ATTDEF `e` holds and every insert of
/// its block shows when [`AttributeDisplay::shows`] says so, and whether it is multiline text. `None`
/// for any other definition, and for one without text to show.
pub(super) fn constant_attribute(e: &EntityRecord<'_>) -> Option<(TextItem, bool)> {
    let c = model::Common::read(e.tags);
    let a = model::Attrib::read("ATTDEF", e.tags);
    if !c.visible || a.flags & 2 == 0 {
        return None;
    }
    attribute_text(&a, e.tags, ocs(c.extrusion))
}

/// The text of `a`, an ATTRIB or ATTDEF with the groups `tags`: its embedded multiline text, else its
/// own line; and whether it is the multiline text.
fn attribute_text(a: &model::Attrib, tags: &[craft_dxf::Tag], ocs: Affine) -> Option<(TextItem, bool)> {
    match embedded_text(a, tags).filter(|(m, _)| !m.contents.is_empty()) {
        Some((m, embedded)) => mtext(&m, embedded).map(|t| (t, true)),
        None => text(&a.text, &Groups(tags), true, ocs).map(|t| (t, false)),
    }
}

/// The embedded multiline text of `a`, an ATTRIB or ATTDEF with the groups `tags`, and its groups.
/// It takes the attribute's place, angle, style and height where it has none.
fn embedded_text<'t>(a: &model::Attrib, tags: &'t [craft_dxf::Tag]) -> Option<(model::MText, &'t [craft_dxf::Tag])> {
    let embedded = model::text::split_embedded(tags).1?;
    let mut m = a.multiline.clone()?;
    let has = |code: i32| embedded.iter().any(|t| t.code == code);
    if !has(10) {
        m.insert = a.text.insert;
    }
    if !has(11) && !has(50) {
        m.rotation = a.text.rotation;
    }
    if embedded.iter().find(|t| t.code == 7).is_none_or(|t| t.str().trim().is_empty()) {
        m.style.clone_from(&a.text.style);
    }
    if m.height <= 0.0 {
        m.height = a.text.height;
    }
    Some((m, embedded))
}

/// What multiline text has behind and around it, which the import leaves out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextBack {
    pub fill: bool,
    pub frame: bool,
}

impl TextBack {
    /// Of multiline text with the groups `own`. The bits of group 90: 1 a fill in a color of its own,
    /// 2 one in the drawing window's, 16 a frame.
    fn read(own: &[craft_dxf::Tag]) -> Self {
        let flags = Groups(own).i_or(90, 0);
        Self { fill: flags & 3 != 0, frame: flags & 16 != 0 }
    }

    /// Of the embedded multiline text of an ATTRIB or ATTDEF with the groups `tags`.
    pub fn of_embedded(tags: &[craft_dxf::Tag]) -> Self {
        model::text::split_embedded(tags).1.map(Self::read).unwrap_or_default()
    }

    /// Of the text that `a`, an ATTRIB or ATTDEF with the groups `tags`, shows: its own line, shown
    /// when its multiline text is empty, has neither.
    fn of_attribute(a: &model::Attrib, tags: &[craft_dxf::Tag]) -> Self {
        if a.multiline.as_ref().is_some_and(|m| !m.contents.is_empty()) { Self::of_embedded(tags) } else { Self::default() }
    }
}

/// How the text of the attributes of ATTDEF `e` is set when it has several lines.
pub(super) fn attribute_lines(e: &EntityRecord<'_>) -> Option<model::MText> {
    let (m, _) = embedded_text(&model::Attrib::read("ATTDEF", e.tags), e.tags)?;
    Some(model::MText { contents: String::new(), ..m })
}

/// The properties of an ATTDEF, and where and how the text of its attributes goes (the text itself
/// is empty). `None` when the entity is invisible or its text has no height.
pub(super) fn attribute_definition(e: &EntityRecord<'_>) -> Option<(Props, TextItem)> {
    let c = model::Common::read(e.tags);
    let a = model::Attrib::read("ATTDEF", e.tags);
    if !c.visible {
        return None;
    }
    let text = placed_text(&a.text, String::new(), e.groups().i_or(74, 0), ocs(c.extrusion))?;
    Some((Props::read(&c), text))
}

/// `s` set as `t` says, with vertical alignment `v`.
fn placed_text(t: &model::Text, s: String, v: i64, ocs: Affine) -> Option<TextItem> {
    let height = Some(t.height).filter(|h| *h > 0.0)?;
    let h = t.halign;
    let (p1, p2) = (point(t.insert), t.align.map(point));
    let mut angle = t.rotation.to_radians();
    let mut span = None;
    // Aligned and fit text run from the first point to the second.
    let anchor = match (h, p2) {
        (3 | 5, Some(p)) => {
            angle = (p - p1).atan2();
            let d = p1.distance(p);
            span = (d > 1e-12).then_some(if h == 3 { Span::Aligned(d) } else { Span::Fit(d) });
            p1
        }
        (0, _) if v == 0 => p1,
        (_, Some(p)) => p,
        _ => p1,
    };
    let justify = match h {
        1 | 4 => Justify::Center,
        2 => Justify::Right,
        _ => Justify::Left,
    };
    let v = if h == 4 { 2 } else { v };
    let flags = t.generation;
    let mirror = Affine::scale_non_uniform(if flags & 2 != 0 { -1.0 } else { 1.0 }, if flags & 4 != 0 { -1.0 } else { 1.0 });
    let xf = ocs * Affine::translate(anchor.to_vec2()) * Affine::rotate(angle) * mirror * Affine::translate((0.0, baseline(v, height)));
    Some(TextItem {
        text: s,
        height,
        xf,
        width: Some(t.width_factor).filter(|w| *w > 0.0).unwrap_or(1.0),
        justify,
        style: t.style.to_uppercase(),
        family: None,
        leading: None,
        span,
        column: None,
    })
}

/// MTEXT. The contents are read from groups 3 and 1 as written, as for [`text`].
pub(super) fn mtext(t: &model::MText, tags: &[craft_dxf::Tag]) -> Option<TextItem> {
    // The text comes in 250-character chunks (3) before the last (1), up to an embedded object.
    let (own, _) = model::text::split_embedded(tags);
    let g = Groups(own);
    let raw: String = own.iter().filter(|t| t.code == 3).map(craft_dxf::Tag::str).chain(g.s(1)).collect();
    multiline_as(t, &raw)
}

/// The multiline text value `raw` set as `t`.
pub(super) fn multiline_as(t: &model::MText, raw: &str) -> Option<TextItem> {
    let lines = Lines {
        height: t.height,
        spacing: t.line_spacing,
        attach: i64::from(t.attach),
        at: point(t.insert),
        angle: t.angle(),
        style: &t.style,
        column: t.columns.as_ref().map(|c| c.width).filter(|w| *w > 0.0).unwrap_or(t.width),
    };
    multiline(raw, &lines)
}

/// How multiline text is set.
pub(super) struct Lines<'a> {
    pub height: f64,
    /// The line spacing factor.
    pub spacing: f64,
    /// The attachment point: 1 to 9, left to right, then top to bottom.
    pub attach: i64,
    /// Where the attachment point goes, and the lines' angle in radians.
    pub at: Point,
    pub angle: f64,
    pub style: &'a str,
    /// The width the lines wrap to; 0 when they don't.
    pub column: f64,
}

/// The multiline text value `raw` set as `l` says, its lines not wrapped.
pub(super) fn multiline(raw: &str, l: &Lines<'_>) -> Option<TextItem> {
    let (s, family) = super::text::mtext(raw);
    if s.trim().is_empty() {
        return None;
    }
    let height = Some(l.height).filter(|h| *h > 0.0)?;
    let leading = height * LINE_SPACING * Some(l.spacing).filter(|f| *f > 0.0).unwrap_or(1.0);
    // An empty last paragraph is a line too.
    let lines = s.split('\n').count() as f64;
    let attach = l.attach - 1;
    let justify = [Justify::Left, Justify::Center, Justify::Right].get((attach % 3) as usize).copied().unwrap_or_default();
    // The first baseline below the attachment point: under the top, around the middle, above
    // the bottom of the lines.
    let total = height + (lines - 1.0) * leading;
    let first = match attach / 3 {
        0 => -height,
        1 => total / 2.0 - height,
        _ => (lines - 1.0) * leading,
    };
    let xf = Affine::translate(l.at.to_vec2()) * Affine::rotate(l.angle) * Affine::translate((0.0, first));
    let column = Some(l.column).filter(|w| *w > 0.0);
    Some(TextItem { text: s, height, xf, width: 1.0, justify, style: l.style.to_uppercase(), family, leading: Some(leading), span: None, column })
}
