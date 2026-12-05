//! Entities to drawing items: their geometry in world coordinates (drawing units, y up) and the
//! properties they take from their layer or block (resolved when the items become art).

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use kurbo::{BezPath, ParamCurve, ParamCurveDeriv, PathEl, PathSeg, Shape};
use vectorcraft_doc::Justify;
use vectorcraft_geom::{Affine, Point, Vec2};

use craft_dxf::model::{self, EntityRecord, Groups, HatchEdge, HatchPath};

use super::acis;
use super::curve::{self, Vertex};
use super::hatch::{self, Grad, NoPattern};
use super::reader::{aci_paper, point};

/// How far below the baseline the lowest descender reaches, as a fraction of the cap height.
const DESCENT: f64 = 0.3;
/// Baseline-to-baseline distance of multiline text at line spacing 1, in cap heights.
const LINE_SPACING: f64 = 5.0 / 3.0;
/// The most copies one array insert (MINSERT) makes.
const MAX_CELLS: i64 = 10_000;
/// The most copies all the array inserts of a file make together.
const MAX_TOTAL_CELLS: i64 = 2_000_000;
/// The most winding steps for island nesting: loops times boundary elements times samples.
const MAX_ISLAND_WORK: usize = if cfg!(test) { 1_000 } else { 10_000_000 };
/// The most segment midpoints sampled just inside each loop for island nesting.
const MAX_ISLAND_SAMPLES: usize = 16;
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

/// An entity's lineweight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Lw {
    ByLayer,
    ByBlock,
    Default,
    /// Hundredths of a millimetre.
    Hundredths(i32),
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
        let color = match c.color {
            model::Color::Rgb(rgb) => Col::Rgb(rgb),
            model::Color::ByBlock => Col::ByBlock,
            model::Color::ByLayer => Col::ByLayer,
            model::Color::Index(i) => Col::Rgb(aci_paper(i)),
        };
        let lineweight = match c.lineweight {
            model::Lineweight::ByBlock => Lw::ByBlock,
            model::Lineweight::Default => Lw::Default,
            model::Lineweight::Hundredths(v @ 0..=211) => Lw::Hundredths(i32::from(v)),
            _ => Lw::ByLayer,
        };
        let alpha = match c.transparency {
            model::Transparency::Alpha(a) => Alpha::Opacity(f32::from(a) / 255.0),
            model::Transparency::ByBlock => Alpha::ByBlock,
            model::Transparency::ByLayer => Alpha::ByLayer,
        };
        Self {
            layer: c.layer.clone(),
            color,
            lineweight,
            linetype: c.linetype.as_deref().unwrap_or("BYLAYER").to_uppercase(),
            ltscale: c.ltscale,
            alpha,
        }
    }
}

/// A line of text.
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
    /// A hatch filled with a gradient, or a pattern hatch's lines (`bp`, world coordinates).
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
}

/// An entity as art: its geometry and its properties.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub props: Props,
    pub geom: Geom,
}

/// Turns entity records into items, noting what it leaves out.
#[derive(Default)]
pub(crate) struct Converter {
    /// Entity types left out, with how many.
    pub skipped: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    /// Array insert copies made so far, against [`MAX_TOTAL_CELLS`].
    cells: i64,
    /// The pattern budget shared by entity sections and blocks.
    patterns: hatch::Budget,
    /// The binary solid-modeler data of regions, by handle (DXF 2013 and later).
    regions: Rc<HashMap<u64, Vec<u8>>>,
}

const PATTERN_HATCH: &str = "pattern hatches without usable pattern lines come in as their boundaries";
const DENSE_PATTERN: &str =
    "pattern hatches of more than 20,000 dashes, 200,000 boundary edges or 20,000,000 clipping steps come in as their boundaries";
const MANY_PATTERNS: &str = "the drawing's pattern hatches have more than 2,000,000 dashes in all: the rest come in as their boundaries";
const MUCH_PATTERN_WORK: &str = "the drawing's pattern hatches take too much work to clip: the rest come in as their boundaries";
const MUCH_ISLAND_WORK: &str = "hatches with too many boundary points to sort into islands are filled as if every loop were a boundary";
const MESH_VERTICES: &str = "polygon meshes and polyface mesh faces whose vertices are missing are left out";
const BIG_ARRAY: &str = "array inserts are limited to 10,000 copies each";
const MANY_ARRAYS: &str = "array inserts are limited to 2,000,000 copies in all";
const FAR_AWAY: &str = "entities with coordinates out of range are left out";
const FLAT_IMAGES: &str = "images with no width or height are left out";
const IMAGE_ADJUSTMENTS: &str = "the brightness, contrast and fade of images are left out";
const OPAQUE_IMAGES: &str = "images set to show opaque keep their file's transparency";
const INVERTED_CLIPS: &str = "inverted image clips are left out: those images show whole";
const REGION_CURVES: &str = "region edges of some curve types come in as straight lines";
const REGION_BROKEN: &str = "regions whose outlines break off are closed with straight lines";
const REGION_AMBIGUOUS: &str = "region edges on curves that cross themselves may come in along the wrong part of the curve";

impl Converter {
    /// A converter reading regions' binary data from `regions`.
    pub fn new(regions: Rc<HashMap<u64, Vec<u8>>>) -> Self {
        Self { regions, ..Self::default() }
    }

    fn warn(&mut self, w: &str) {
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
            let m = model::Entity::read(e);
            // Invisible entities.
            if !m.common.visible {
                continue;
            }
            match self.geom(e, &m).map(usable_paint) {
                Some(geom) if !in_range(&geom) => self.warn(FAR_AWAY),
                Some(geom) => out.push(Item { props: Props::read(&m.common), geom }),
                None if is_known(e.kind) => {}
                None => self.skip(e.kind),
            }
        }
        out
    }

    /// Convert a block with its own drawing's region data, keeping shared limits and warnings.
    pub fn block_items(&mut self, records: &[EntityRecord<'_>], regions: Rc<HashMap<u64, Vec<u8>>>) -> Vec<Item> {
        let previous = std::mem::replace(&mut self.regions, regions);
        let items = self.items(records);
        self.regions = previous;
        items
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
            model::EntityKind::MText(t) => mtext(t, e.tags).map(Geom::Text),
            model::EntityKind::Insert(ins) => self.insert(ins, &e.followers, ocs),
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

    fn insert(&mut self, ins: &model::Insert, followers: &[model::Record<'_>], ocs: Affine) -> Option<Geom> {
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
        // Past the file-wide budget, each insert keeps only its first copy.
        let left = (MAX_TOTAL_CELLS - self.cells).max(1);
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
        let attribs = self.attribs(followers);
        Some(Geom::Insert(InsertItem { block, cells, attribs }))
    }

    /// An insert's attributes as text.
    fn attribs(&mut self, followers: &[model::Record<'_>]) -> Vec<Item> {
        let mut out = Vec::new();
        for r in followers {
            let c = model::Common::read(r.tags);
            if !c.visible {
                continue;
            }
            let a = model::Attrib::read("ATTRIB", r.tags);
            match text(&a.text, &r.groups(), true, ocs(c.extrusion)) {
                Some(t) if !in_range(&Geom::Text(t.clone())) => self.warn(FAR_AWAY),
                Some(t) => out.push(Item { props: Props::read(&c), geom: Geom::Text(t) }),
                None => {}
            }
        }
        out
    }

    /// A region as a filled path: its solid-modeler data as text in groups 1 (a line each) and 3
    /// (the rest of a long line), or, from DXF 2013 on, binary data kept by handle.
    fn region(&mut self, e: &EntityRecord<'_>) -> Option<Geom> {
        let g = e.groups();
        let own = g.subclass("AcDbModelerGeometry");
        let tags = if own.0.is_empty() { g.0 } else { own.0 };
        let mut text = String::new();
        for t in tags {
            match t.code {
                1 => {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(t.str_ref().unwrap_or_default());
                }
                3 => text.push_str(t.str_ref().unwrap_or_default()),
                _ => {}
            }
            if text.len() > acis::MAX_BYTES {
                return None;
            }
        }
        let outline = if text.trim().is_empty() { acis::from_binary(self.regions.get(&e.record().handle()?)?) } else { acis::from_text(&text) }?;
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
    let near = |p: Point| p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD;
    let origin = |m: &Affine| near(m.translation().to_point());
    match g {
        Geom::Path { bp, width, .. } => {
            curve::bounds(bp).is_some_and(|b| near(Point::new(b.x0, b.y0)) && near(Point::new(b.x1, b.y1))) && *width <= MAX_COORD
        }
        Geom::Shaded { bp, .. } => curve::bounds(bp).is_some_and(|b| near(Point::new(b.x0, b.y0)) && near(Point::new(b.x1, b.y1))),
        Geom::Text(t) => origin(&t.xf) && t.height <= MAX_COORD,
        Geom::Insert(i) => i.cells.iter().all(|m| origin(m) && m.as_coeffs().iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)),
        Geom::Image(i) => {
            let [w, h] = i.size;
            let far = i.insert + i.u * w + i.v * h;
            near(i.insert) && near(far) && [i.u.x, i.u.y, i.v.x, i.v.y, w, h].iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)
        }
    }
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

fn transformed(mut bp: BezPath, m: Affine) -> BezPath {
    if m != Affine::IDENTITY {
        bp.apply_affine(m);
    }
    bp
}

fn polygon(pts: &[Point]) -> BezPath {
    let mut bp = BezPath::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
    }
    bp.close_path();
    bp
}

/// Adds the line through `pts` to `bp`, closed if `closed` (nothing for fewer than two points).
fn line(bp: &mut BezPath, pts: &[Point], closed: bool) {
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
    if attrib && g.i_or(70, 0) & 1 != 0 {
        return None;
    }
    let s = super::text::plain(&g.s(1)?);
    if s.trim().is_empty() {
        return None;
    }
    let height = Some(t.height).filter(|h| *h > 0.0)?;
    // An ATTRIB's 73 is its field length: its vertical alignment is 74.
    let (h, v) = (t.halign, if attrib { g.i_or(74, 0) } else { t.valign });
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
    })
}

/// MTEXT. The contents are read from groups 3 and 1 as written, as for [`text`].
fn mtext(t: &model::MText, tags: &[craft_dxf::Tag]) -> Option<TextItem> {
    // The text comes in 250-character chunks (3) before the last (1), up to an embedded object.
    let (own, _) = model::text::split_embedded(tags);
    let g = Groups(own);
    let raw: String = own.iter().filter(|t| t.code == 3).map(craft_dxf::Tag::str).chain(g.s(1)).collect();
    let (s, family) = super::text::mtext(&raw);
    if s.trim().is_empty() {
        return None;
    }
    let height = Some(t.height).filter(|h| *h > 0.0)?;
    let leading = height * LINE_SPACING * Some(t.line_spacing).filter(|f| *f > 0.0).unwrap_or(1.0);
    let lines = s.lines().count().max(1) as f64;
    let attach = i64::from(t.attach) - 1;
    let justify = [Justify::Left, Justify::Center, Justify::Right].get((attach % 3) as usize).copied().unwrap_or_default();
    // The first baseline below the attachment point: under the top, around the middle, above
    // the bottom of the lines.
    let total = height + (lines - 1.0) * leading;
    let first = match attach / 3 {
        0 => -height,
        1 => total / 2.0 - height,
        _ => (lines - 1.0) * leading,
    };
    let xf = Affine::translate(point(t.insert).to_vec2()) * Affine::rotate(t.angle()) * Affine::translate((0.0, first));
    Some(TextItem { text: s, height, xf, width: 1.0, justify, style: t.style.to_uppercase(), family, leading: Some(leading), span: None })
}
