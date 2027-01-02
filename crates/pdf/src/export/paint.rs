use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::sync::Arc;

use krilla::color::device_n::{Colorant, DeviceNSpace, Process};
use vectorcraft_color::gradient::{InkRamp, MAX_INK_IMAGE_STOPS, MAX_INK_TINTS, RunColors, cut_stops};
use vectorcraft_doc::CutMesh;
use vectorcraft_doc::ink_names::NameLimit;
use vectorcraft_effects::contour::{ContourField, ContourRaster};

use super::covered_spots::CoveredSpots;
use super::entry::MAX_PDF14_REAL;
use super::exporter::{MAX_COORD, MAX_FIELD_PX, MAX_GRADIENT_PX, UNWRITABLE_MASK_ART, blend, color, ctm, in_range, norm, q, to_path, writable, xf};
use super::images::{printed_inks, process_image, tinted_color_len, tints_image};
use super::nodes::PaintOverprint;
use super::tile_inks::TileInks;
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Color, Exporter, GradientKind, HashMap, HashSet, LinearGradient, Paint, Path, RadialGradient, Rect,
    SepColor, SeparationColorant, SeparationSpace, Shape, Size, SpreadMethod, Standard, Stop, StrokeLayer, Surface, SweepGradient, SymbolBoxes, Vec2,
    cmyk, krilla, rgb,
};

/// The warning for overprinting gradients that knock out.
pub(crate) const GRADIENTS_KNOCK_OUT: &str = concat!(
    "some overprinting gradients knock out the process inks below them: ones with colors that are written in RGB or Lab, ",
    "ones in grays alone in an RGB document, contour gradients, ones mixed around the hue wheel, Perceptual ones along or across a stroke, ",
    "ones in a fill or stroke below 100% opacity that are drawn as images or slices ",
    "or in a clipped area, ones without ink whose see-through stops can't be drawn as a soft mask in an object with a blend mode, ",
    "ones in the art of a brush stroke or in pattern tiles too large for PDF, where the stroke or fill is ",
    "below 100% opacity or a gradient in it covers other art of it, ",
    "ones with spot colors that are exported as images or without the spot inks, ",
    "ones with spot colors along a stroke, in the parts that are written without the spot ink, ",
    "and meshes with see-through points whose colors mix into other inks than those of the points"
);
/// The warning for overprinting solid colors that knock out.
pub(crate) const SOLIDS_KNOCK_OUT: &str = concat!(
    "some overprinting colors knock out the process inks below them: ones that are written in RGB or Lab, ",
    "grays in an RGB document, and CMYK colors and grays that are written with a color profile"
);
/// The warning for overprinting process colors in PDF/A, which has no nonzero overprint mode for them.
pub(crate) const PDFA_KNOCKS_OUT: &str = "overprinting process colors knock out every process ink below them in PDF/A files";

/// The warning for CMYK colors that share a DeviceN space with a spot ink where the Output settings
/// convert the other CMYK colors to RGB.
pub(crate) const CMYK_KEPT_BESIDE_SPOT: &str =
    "CMYK colors in gradients and gradient meshes with a spot color are not converted to RGB, so the inks keep their plates";

/// The warning for covered spot inks ([`Exporter::covered_spots`]) that a gradient can't name in its color space.
pub(crate) const COVERED_SPOTS_SHOW: &str = concat!(
    "some gradients and gradient meshes that cover other art of an overprinting brush stroke or of overprinting pattern tiles ",
    "let the spot inks of that art print through them: ones in PDF/A files, contour gradients, images in RGB colors, ones with colors ",
    "written in RGB or Lab along or across strokes and in composite print jobs, and ones that cover more spot inks than one color space or image holds"
);

/// The overprint state a tiling pattern cell sets before drawing.
pub(super) enum CellOverprint {
    Inherit,
    KnockOut,
    Overprint(TileInks),
}

/// What the cell of a tiling pattern is written for. Fills with the same one have the same cell, which the
/// file holds once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PeriodCell {
    /// The address of the pattern.
    def: usize,
    /// The pattern tiles and the inline graphics that the fill is in.
    depths: [u32; 2],
    /// The transforms of the pattern, of the content it paints in, and of the tiles and cells around it.
    places: [[u64; 6]; 4],
    /// How the fill and the art around it overprint, and what they show.
    states: [bool; 10],
}

/// The cells written so far that took room from [`Exporter::tile_work`], and how much more the fills that
/// repeat them may take to write.
#[derive(Debug)]
pub(super) struct PeriodCells {
    written: HashMap<PeriodCell, usize>,
    left: usize,
}

impl Default for PeriodCells {
    /// As much room as the tiles of one page have.
    fn default() -> Self {
        Self::with_limit(vectorcraft_effects::TileWork::default().left())
    }
}

impl PeriodCells {
    /// No cells yet, with room for `limit` in repeated ones.
    pub(super) fn with_limit(limit: usize) -> Self {
        Self { written: HashMap::new(), left: limit }
    }

    /// Whether `cell` is written already and there is room to write it again, which is taken.
    pub(super) fn repeats(&mut self, cell: &PeriodCell) -> bool {
        let left = self.written.get(cell).and_then(|size| self.left.checked_sub(*size));
        self.left = left.unwrap_or(self.left);
        left.is_some()
    }

    /// Note that `cell`, which holds `size`, is written.
    pub(super) fn write(&mut self, cell: PeriodCell, size: usize) {
        self.written.insert(cell, size);
    }
}

/// The mesh whose flat pieces are being drawn, and the plates that they set.
pub(super) struct DrawnMesh {
    cut: Arc<CutMesh>,
    /// Whether art as drawn knocks out ([`Exporter::art_knocks_out`]), covers earlier art
    /// ([`Exporter::covers_art`]), keeps the colors shown, or shows nothing: the plates can differ with each.
    state: [bool; 4],
    /// The spot inks of earlier art that it covers ([`Exporter::covered_spots`]).
    covered: CoveredSpots,
    plates: Option<MeshPlates>,
}

/// The DeviceN space that the pieces of a mesh share.
struct PieceSpace {
    space: DeviceNSpace,
    /// The process inks in it, as indexes into CMYK amounts.
    process: Vec<usize>,
    spots: Vec<SpotColorant>,
    /// Whether a point of the mesh prints a spot ink, one with the name of a process plate included, or the
    /// mesh covers one.
    mixes_spot: bool,
}

/// The plates that every flat piece of an overprinting gradient mesh sets ([`Exporter::mesh_plates`]).
struct MeshPlates {
    /// The process inks (C, M, Y, K).
    process: [bool; 4],
    /// A stop that prints each spot ink.
    spots: Vec<vectorcraft_color::GradientStop>,
    /// Whether the mesh is Registration tints and paper white ([`registration_tints`]): its white
    /// pieces print 0% of Registration, which is on every plate.
    registration: bool,
    /// Whether the mesh prints spot inks that fit in no DeviceN space with its process inks: every piece
    /// is then written in the process colors shown, also one whose own spot ink would fit.
    process_only: bool,
    /// The space of those plates ([`Exporter::with_piece_space`]). `None` where a piece needs none, or
    /// where one has to be found for each piece.
    space: Option<PieceSpace>,
    /// Whether the mesh is grays alone in an RGB document ([`Exporter::grays_in_rgb`]): its pieces stay gray, as
    /// its shading does when it is opaque.
    grays: bool,
}

/// The points of the patches of valid mesh `m` that show: those with a corner above 0% opacity.
pub(super) fn shown_points(m: &vectorcraft_doc::live::GradientMesh) -> Vec<vectorcraft_doc::live::MeshPoint> {
    let mut shown = vec![false; m.points.len()];
    for r in 0..m.rows as usize {
        for c in 0..m.cols as usize {
            let corners = [m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)];
            if corners.iter().any(|&i| m.points[i].opacity > 0.0) {
                corners.iter().for_each(|&i| shown[i] = true);
            }
        }
    }
    m.points.iter().zip(shown).filter(|(_, shown)| *shown).map(|(p, _)| p.clone()).collect()
}

/// The `points` of a mesh as the stops of a gradient, one stop per point, apart so every stop draws. The
/// default midpoint (0.5) adds no intermediate stops, keeping output colors aligned with mesh vertices.
fn mesh_points(points: &[vectorcraft_doc::live::MeshPoint]) -> vectorcraft_color::Gradient {
    use vectorcraft_color::{Gradient, GradientStop};
    let stop = |(i, p): (usize, &vectorcraft_doc::live::MeshPoint)| GradientStop {
        swatch: p.swatch.clone(),
        tint: p.tint,
        ..GradientStop::new(i as f32, p.color)
    };
    Gradient { stops: points.iter().enumerate().map(stop).collect(), ..Default::default() }
}

/// The tint of Registration at each of the `points` of a mesh of its tints and paper white, which prints 0%
/// of it. `None` for any other points.
fn registration_tints(points: &[vectorcraft_doc::live::MeshPoint]) -> Option<Vec<f32>> {
    if points.iter().all(|p| p.swatch.is_none()) {
        return None;
    }
    let tint = |p: &vectorcraft_doc::live::MeshPoint| match &p.swatch {
        Some(name) => (name == vectorcraft_color::swatch::REGISTRATION).then_some(p.tint),
        None => paper(&p.color).then_some(0.0),
    };
    points.iter().map(tint).collect()
}

/// Most stops a conic gradient's sweep shading holds. The calculator function nests its stop
/// tests, and viewers limit the nesting depth. Longer curves use an image ([`Exporter::area_paint`]).
pub(super) const MAX_SWEEP_STOPS: usize = 97;

/// The alpha from which a cell of a contour gradient's image is painted in a PDF 1.3 file, which
/// holds no soft mask, where the image is not clipped to the outline of the paint ([`ContourClip`]).
const PDF13_COVERAGE: u8 = 128;
/// Most path elements of the clip around those cells, or along the outline.
const PDF13_CLIP_ELEMENTS: usize = 65_000;
/// Most path elements of a shape that is grown to the outer edge of its outward contour gradient, for
/// the clip of a PDF 1.3 file.
const PDF13_GROWN_ELEMENTS: usize = 1024;

/// The outline of what a contour gradient paints: the clip of its image in a PDF 1.3 file.
#[derive(Clone, Copy)]
struct ContourClip<'a> {
    outline: &'a BezPath,
    path: &'a Path,
    rule: krilla::paint::FillRule,
}

/// A gradient's stops in the inks it prints: the offset, the ink's or inks' tints as a `C`, and
/// the opacity.
pub(super) type InkStops<C> = Vec<(f32, C, f32)>;

/// The color space of a gradient written in its inks.
enum InkSpace {
    /// The Separation space of one spot ink.
    Separation(SeparationSpace),
    /// A DeviceN space for tints of the one of its inks that has this place in it.
    OneOf(DeviceNSpace, usize),
    /// A DeviceN space for a tint of each of its inks.
    Shared(DeviceNSpace),
}

impl InkSpace {
    /// The color of `tints` in the space: one tint, or for [`Self::Shared`] one for each ink.
    fn color(&self, tints: &[f32]) -> Option<krilla::color::Color> {
        let one = tints.first().copied().unwrap_or_default();
        let (space, tints) = match self {
            Self::Separation(space) => return Some(SepColor::new_f32(one, space.clone()).into()),
            Self::OneOf(space, at) => (space, tint_at(space.colorants().len(), *at, one)),
            Self::Shared(space) => (space, tints.to_vec()),
        };
        krilla::color::device_n::Color::new_f32(tints, space.clone()).map(krilla::color::Color::from)
    }
}

/// The inks of a gradient along or across a stroke, or of a part of it, for its slices.
struct SliceInks {
    space: InkSpace,
    /// The stops at their offsets in the whole gradient: the tints in `space` and the opacity.
    stops: Vec<(f32, (Vec<f32>, f32))>,
}

/// What the slices of a gradient with a spot ink along or across a stroke are written in
/// ([`Exporter::slice_spots`]).
pub(super) struct SliceSpots {
    /// The gradient the slices have pieces of.
    gradient: vectorcraft_color::Gradient,
    /// The inks of the whole gradient, when one space holds them.
    whole: Option<SliceInks>,
    /// Without `whole`: the stops around the slice written last, and their inks.
    part: Option<(RangeInclusive<usize>, Option<SliceInks>)>,
}

impl SliceSpots {
    /// Do all slices share one color space?
    pub(super) fn share_a_space(&self) -> bool {
        self.whole.is_some()
    }
}

/// The stops of a shading from those in its colors, with offsets that do not decrease.
fn shading_stops(colored: InkStops<krilla::color::Color>) -> Vec<Stop> {
    let mut last = 0.0f32;
    let mut stops = Vec::with_capacity(colored.len());
    for (offset, color, opacity) in colored {
        last = offset.clamp(last, 1.0);
        stops.push(Stop { offset: norm(last), color, opacity: norm(opacity) });
    }
    stops
}

/// A linear shading of `stops` placed at `geom` in a space that `space` maps to the one drawn in.
fn linear_shading(geom: &vectorcraft_color::GradientGeom, stops: Vec<Stop>, space: Affine) -> krilla::paint::Paint {
    let (start, mut end) = (geom.start, geom.end);
    if start.distance(end) < 1e-9 {
        end = start + Vec2::new(1.0, 0.0);
    }
    LinearGradient {
        x1: start.x as f32,
        y1: start.y as f32,
        x2: end.x as f32,
        y2: end.y as f32,
        transform: xf(space),
        spread_method: SpreadMethod::Pad,
        stops,
        anti_alias: false,
    }
    .into()
}

/// A spot ink of a gradient with a plate of its own.
struct SpotColorant {
    /// The name of its swatch.
    swatch: String,
    /// Its colorant name.
    name: String,
    color: Color,
}

/// What a gradient's stops print in a DeviceN space ([`Exporter::device_n_layout`]).
struct DeviceNLayout {
    space: DeviceNSpace,
    /// Does each stop color something that draws?
    drawn: Vec<bool>,
    /// The process inks in the space, as indexes into CMYK amounts.
    process: Vec<usize>,
    /// The CMYK amounts of each stop.
    inks: Vec<[f32; 4]>,
    written: InkedColors,
    /// Does the space have no room for a spot ink that the gradient covers ([`Exporter::covered_spots`])?
    leaves_covered: bool,
}

/// The colors beside a spot ink that a DeviceN space holds in CMYK amounts instead of the color space
/// the file writes them in elsewhere ([`Exporter::stop_process_inks`]).
#[derive(Clone, Copy, Default)]
struct InkedColors {
    /// Is a stop in RGB or Lab written in its CMYK amounts?
    separated: bool,
    /// Does a CMYK stop, or do the process plates of a spot stop, stay in CMYK where the Output settings
    /// convert such colors to RGB? A gray stop is black ink with any destination, and Registration is a
    /// tint of every plate, so neither counts.
    kept: bool,
}

/// Why a gradient's inks can't be written in a DeviceN space.
enum DeviceNRejection {
    /// The file keeps the colors shown, or is PDF/A.
    Output,
    /// A spot swatch has no solid color.
    MissingColor,
    /// The inks can't share a space.
    IncompatibleInks,
    /// A gradient without a spot ink has a color written in RGB or Lab.
    ShownColors,
}

impl DeviceNRejection {
    /// The warning for it, in a file with calculator functions or without (`calculators`).
    fn warning(&self, calculators: bool) -> Option<&'static str> {
        match self {
            Self::Output if calculators => Some(
                "gradients and gradient meshes mixing a spot color with colors written in RGB or Lab, or with a spot color named for a \
                 process ink, lose the spot ink in opacity masks, along or across strokes, and in composite print jobs",
            ),
            Self::Output => Some(
                "gradients and gradient meshes mixing a spot color with other colors, or in the art of an overprinting brush stroke or in \
                 overprinting pattern tiles where a gradient covers other art of it, are exported without the spot ink in PDF/A files",
            ),
            Self::MissingColor | Self::ShownColors => None,
            Self::IncompatibleInks => Some("gradients whose spot inks can't share a DeviceN color space are exported without the spot inks"),
        }
    }
}

/// The name of the spot swatch of `doc` that stop `s` is linked to.
fn spot_of<'s>(doc: &vectorcraft_doc::Document, s: &'s vectorcraft_color::GradientStop) -> Option<&'s str> {
    s.swatch.as_deref().filter(|n| doc.swatch(n).is_some_and(|w| w.spot))
}

/// Clamps a finite spot tint to the range from 0 to 1 and treats a non-finite tint as zero ink.
fn clamp_tint(tint: f32) -> f32 {
    if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 }
}

/// The tints of a DeviceN color of `inks` colorants that prints `tint` of the one at `at` and none of the others.
fn tint_at(inks: usize, at: usize, tint: f32) -> Vec<f32> {
    (0..inks).map(|i| if i == at { tint } else { 0.0 }).collect()
}

/// The tint of Registration that stop `s` prints; `None` when it is not linked to Registration.
fn registration_tint(s: &vectorcraft_color::GradientStop) -> Option<f32> {
    (s.swatch.as_deref() == Some(vectorcraft_color::swatch::REGISTRATION)).then_some(clamp_tint(s.tint))
}

/// Returns whether the image includes every Registration plate, counting opacity in its budget.
/// Returns `None` when the gradient uses process colors.
pub(crate) fn registration_image_plates(prints_spot: bool, colorants: Option<usize>, pixels: usize, limit: u64) -> Option<bool> {
    let every_plate =
        colorants.and_then(|n| n.checked_add(1)?.checked_mul(pixels)).and_then(|bytes| u64::try_from(bytes).ok()).is_some_and(|bytes| bytes <= limit);
    (every_plate || prints_spot).then_some(every_plate)
}

/// Does stop `s` have process plates ([`vectorcraft_color::GradientStop::plates`]) that print:
/// one with an amount above 0?
fn prints_plates(s: &vectorcraft_color::GradientStop) -> bool {
    s.plates.is_some_and(|p| p.into_iter().any(|v| clamp_tint(v) > 0.0))
}

/// The process ink that a spot swatch named `name` prints as: one named exactly like a process
/// plate prints on that plate ([`vectorcraft_doc::inks::inks`]).
pub(super) fn process_ink(name: &str) -> Option<Process> {
    Process::ALL.into_iter().find(|p| p.name() == name)
}

#[cfg(test)]
thread_local! {
    /// Components allocated for DeviceN point/stop coverage on this thread.
    pub(crate) static INK_COVERAGE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// DeviceN spaces worked out for gradients and mesh pieces on this thread.
    pub(crate) static INK_SPACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether contour gradient `g` paints past the shape it is on.
fn paints_outward(g: &vectorcraft_color::GradientPaint) -> bool {
    g.contour().is_some_and(|contour| contour.direction == vectorcraft_color::ContourDirection::Outward)
}

pub(super) fn clear_contour(g: &vectorcraft_color::GradientPaint, opacity: f32) -> bool {
    opacity <= 0.0 || g.has_only_transparent_stops()
}

/// The parts of the cell of a tiling pattern with period (`w`, `h`) that show where the fill it paints
/// covers `filled`, a box in pattern space. A box over the edge of a tile shows parts at both ends of
/// the cell.
fn cell_parts(filled: Rect, (w, h): (f64, f64)) -> Vec<Rect> {
    let spans = |from: f64, to: f64, period: f64| {
        let len = to - from;
        if len.is_nan() || len >= period {
            return vec![(0.0, period)];
        }
        let start = from.rem_euclid(period);
        let end = start + len;
        if end <= period { vec![(start, end)] } else { vec![(start, period), (0.0, end - period)] }
    };
    let columns = spans(filled.x0, filled.x1, w);
    let rows = spans(filled.y0, filled.y1, h);
    rows.iter().flat_map(|&(y0, y1)| columns.iter().map(move |&(x0, x1)| Rect::new(x0, y0, x1, y1))).collect()
}

/// Whether pattern `def`, placed by `at`, is written as a PDF tiling pattern. One with a period or
/// placement beyond [`super::exporter::MAX_COORD`], or with a placement that flattens the tiles, is
/// written as its tile instances.
pub(super) fn writes_tiling(def: &vectorcraft_doc::PatternDef, at: Affine) -> bool {
    let (pw, ph) = def.period();
    in_range(&[pw, ph]) && in_range(&at.as_coeffs()) && at.determinant().abs() > 1e-12
}

/// Placement `at` of a tiling pattern with period (`w`, `h`), moved by whole periods to near 0 when
/// it is farther than [`MAX_NEAR_ART`]: the tiles stay where they are, and the numbers written for
/// it stay small. A strongly slanted placement can round to periods that end farther away, and then
/// stays as it is. So does one that the file can hold, as `held` tells, and would not once moved.
fn near_placement(at: Affine, (w, h): (f64, f64), held: impl Fn(Affine) -> bool) -> Affine {
    let distance = |at: Affine| at.translation().x.abs().max(at.translation().y.abs());
    if distance(at) <= MAX_NEAR_ART {
        return at;
    }
    let zero = at.inverse() * craft_geom::Point::ZERO;
    let near = at * Affine::translate(((zero.x / w).round() * w, (zero.y / h).round() * h));
    if distance(near) < distance(at) && (held(near) || !held(at)) { near } else { at }
}

/// Can a file that holds fractions only up to [`MAX_PDF14_REAL`] hold `v`, written as the nearest
/// `f32`? Past the limit, only a whole number.
fn held_in_pdf14(v: f64) -> bool {
    let v = v as f32;
    f64::from(v.abs()) <= MAX_PDF14_REAL || (v as i32) as f32 == v
}

/// The farthest from pattern space's origin that a tile's art can start and be drawn at the
/// coordinates it is stored at. An `f32` holds them to 1/8192 pt up to there, and PDF 1.4 and older
/// hold no number past 32,767.
const MAX_NEAR_ART: f64 = 1024.0;
/// The same limit along an axis as a multiple of the art's side there, for art so small that those
/// steps show in a pattern that enlarges it: an `f32` holds the side to 1/4096 of its length.
const MAX_NEAR_SIDES: f64 = 4096.0;

/// The point of pattern space that object `n` of the art of tile `tile` is drawn about
/// ([`tile_art`]). On each axis it is the point of `n` nearest the origin, or nearest the tile's
/// corner where that is farther than [`MAX_NEAR_ART`]; and the origin itself where that point is no
/// farther from it than [`MAX_NEAR_ART`] and [`MAX_NEAR_SIDES`], or only `n` moved by it reaches
/// past the PDF number limits.
pub(super) fn tile_origin(tile: Rect, n: &vectorcraft_doc::Node, symbols: &SymbolBoxes) -> Vec2 {
    let Some(b) = n.visual_bounds_with(symbols) else { return Vec2::ZERO };
    let near = |corner: f64, lo: f64, hi: f64| {
        // Long art is always moved when its far end is past what PDF 1.4 holds.
        let long = lo.abs().max(hi.abs()) > 32_767.0;
        let most = if long { 0.0 } else { (MAX_NEAR_SIDES * (hi - lo)).min(MAX_NEAR_ART) };
        let from = if corner.abs() > MAX_NEAR_ART { corner } else { 0.0 };
        let point = from.max(lo).min(hi);
        let lost = in_range(&[lo, hi]) && !in_range(&[lo - point, hi - point]);
        if point.is_finite() && point.abs() > most && !lost { point } else { 0.0 }
    };
    Vec2::new(near(tile.x0, b.x0, b.x1), near(tile.y0, b.y0, b.y1))
}

/// Objects of a pattern's tile that lie next to each other in the stacking order and are drawn
/// about the same point ([`tile_art`]).
pub(super) struct TileRun {
    /// The point, which the objects are moved to 0 from. It is the origin they are drawn mounted at
    /// ([`Exporter`]'s `mounted_origin`): the patterns in the symbol, brush and live art they draw
    /// move by it too.
    pub(super) origin: Vec2,
    /// The objects, each with its [`written_box`], moved with it.
    pub(super) art: Vec<(vectorcraft_doc::Node, Rect)>,
}

/// A box round the coordinates object `n` is written with, which can lie far outside the box it
/// shows in: the members a clipping path hides and the art of opacity masks are written, and so are
/// the control points of curves. On each axis those of a cubic lie within 5 times half its box's
/// side from the box's center. Art hidden inside a symbol is not counted.
fn written_box(n: &vectorcraft_doc::Node, symbols: &SymbolBoxes) -> Rect {
    let mut b = n.visual_bounds_with(symbols);
    add_hidden_boxes(n, symbols, &mut b);
    let b = b.unwrap_or_default();
    b.inflate(2.0 * b.width(), 2.0 * b.height())
}

/// Add to `b` the boxes of the opacity mask art and clipped members that are written with object
/// `n`. Turned-off masks, hidden members, and what the members of a compound path carry are not
/// written.
fn add_hidden_boxes(n: &vectorcraft_doc::Node, symbols: &SymbolBoxes, b: &mut Option<Rect>) {
    if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
        *b = craft_geom::union_opt(*b, mask.art.visual_bounds_with(symbols));
        add_hidden_boxes(&mask.art, symbols, b);
    }
    if matches!(n.kind, vectorcraft_doc::NodeKind::Compound { .. }) {
        return;
    }
    for member in n.children().into_iter().flatten().filter(|member| member.visible) {
        if n.clips() {
            *b = craft_geom::union_opt(*b, member.visual_bounds_with(symbols));
        }
        add_hidden_boxes(member, symbols, b);
    }
}

/// Object `n` of a tile's art moved so that `origin` ([`tile_origin`]) lies at 0.
pub(super) fn drawn_about(mut n: vectorcraft_doc::Node, origin: Vec2) -> vectorcraft_doc::Node {
    if origin != Vec2::ZERO {
        let scaling = vectorcraft_doc::Scaling { patterns: true, ..Default::default() };
        vectorcraft_doc::pattern::place_art(&mut n, Affine::translate(-origin), scaling);
    }
    n
}

/// The art of `def`'s tile from the back to the front, each object about its [`tile_origin`].
/// Hidden objects are left out, as on the canvas.
pub(super) fn tile_art(def: &vectorcraft_doc::PatternDef, symbols: &SymbolBoxes) -> Vec<TileRun> {
    let mut runs: Vec<TileRun> = vec![];
    for n in def.tile_art().into_iter().filter(|n| n.visible) {
        let origin = tile_origin(def.tile, &n, symbols);
        let n = drawn_about(n, origin);
        let b = written_box(&n, symbols);
        match runs.last_mut() {
            Some(run) if run.origin == origin => run.art.push((n, b)),
            _ => runs.push(TileRun { origin, art: vec![(n, b)] }),
        }
    }
    runs
}

/// Whether any object of a tile may be drawn already placed because its placement `at` goes past
/// [`MAX_COORD`]: with a scale above 1000. With the reach that [`may_move_object`] allows, that
/// leaves a factor of 10 for the transforms the tiles are drawn under.
pub(super) fn may_move_tiles(at: Affine) -> bool {
    !at.as_coeffs()[..4].iter().all(|v| v.abs() <= 1e3)
}

/// Whether object `n` of `def`'s tile may be drawn already placed because its [`written_box`] goes
/// past [`MAX_COORD`] about `origin` ([`tile_origin`]): it reaches more than 100,000 pt from there in a
/// tile instance. In the `cell` of a tiling pattern, whose tiles are only moved to their offsets,
/// one that shows in the cell and reaches no farther than half of what the period leaves of
/// [`MAX_COORD`] stays within it.
pub(super) fn may_move_object(def: &vectorcraft_doc::PatternDef, n: &vectorcraft_doc::Node, origin: Vec2, cell: bool, symbols: &SymbolBoxes) -> bool {
    let (pw, ph) = def.period();
    let most = if cell { (MAX_COORD - pw.max(ph)) / 2.0 } else { 1e5 };
    let b = written_box(n, symbols) - origin;
    ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= most)
}

/// The most steps [`ink_mixed_stops`] cuts the stretch between two stops into.
const INK_STEPS: usize = 8;
/// The most stops [`ink_mixed_stops`] gives a linear or radial gradient that has fewer.
const MAX_INK_STOPS: usize = 1024;

/// `stops` for a file that mixes them in RGB, where the canvas mixes CMYK stops in their inks:
/// with stops of the mixed inks between two different CMYK colors, up to [`MAX_INK_STOPS`]
/// ([`MAX_SWEEP_STOPS`] for a conic gradient) in all.
fn ink_mixed_stops(stops: Vec<(f32, Color, f32)>, kind: GradientKind) -> Vec<(f32, Color, f32)> {
    let max = if kind == GradientKind::Conic { MAX_SWEEP_STOPS } else { MAX_INK_STOPS };
    let steps = (max.saturating_sub(1) / stops.len().saturating_sub(1).max(1)).min(INK_STEPS);
    let mut out = Vec::with_capacity(stops.len());
    for (i, &(offset, color, opacity)) in stops.iter().enumerate() {
        out.push((offset, color, opacity));
        let Some(&(next, Color::Cmyk { c: c1, m: m1, y: y1, k: k1 }, end)) = stops.get(i + 1) else { continue };
        let Color::Cmyk { c, m, y, k } = color else { continue };
        if [c, m, y, k] == [c1, m1, y1, k1] || next <= offset {
            continue;
        }
        for step in 1..steps {
            let t = step as f32 / steps as f32;
            let mix = |a: f32, b: f32| a + (b - a) * t;
            out.push((mix(offset, next), Color::cmyk(mix(c, c1), mix(m, m1), mix(y, y1), mix(k, k1)), mix(opacity, end)));
        }
    }
    out
}

/// `stops` without the ones that change the colors least, where there are more than a shading of a
/// `kind` gradient takes ([`MAX_SWEEP_STOPS`] for a conic one, else
/// [`vectorcraft_color::gradient::MAX_SPREAD_STOPS`]). The sweep limit here guards paints
/// that bypass [`Exporter::area_paint`].
fn fitted_stops(stops: Vec<(f32, Color, f32)>, kind: GradientKind) -> Vec<(f32, Color, f32)> {
    use vectorcraft_color::{Gradient, GradientStop, gradient::MAX_SPREAD_STOPS};
    let most = if kind == GradientKind::Conic { MAX_SWEEP_STOPS } else { MAX_SPREAD_STOPS };
    if stops.len() <= most {
        return stops;
    }
    let stops = stops.into_iter().map(|(offset, color, opacity)| GradientStop { opacity, ..GradientStop::new(offset, color) }).collect();
    Gradient::new(GradientKind::Linear, stops).fitted(most).stops.iter().map(|s| (s.offset, s.color, s.opacity)).collect()
}

/// Whether a part of `g` is see-through: one of the stops that it reaches
/// ([`vectorcraft_color::Gradient::reached_stops`]) is below 100% opacity. The stops of a part at 0% count too.
fn reached_stops_fade(g: &vectorcraft_color::Gradient) -> bool {
    g.stops.iter().zip(g.reached_stops()).any(|(s, reached)| reached && s.opacity < 1.0)
}

/// The average of the display colors of `g`'s stops, as an RGB color in the working RGB space.
fn average_color(g: &vectorcraft_color::Gradient) -> Color {
    let n = g.stops.len().max(1) as f32;
    let mut sum = [0.0f32; 3];
    for s in &g.stops {
        for (total, v) in sum.iter_mut().zip(s.color.to_rgb()) {
            *total += v / n;
        }
    }
    Color::from_display_rgb(sum)
}

impl Exporter<'_> {
    /// A colour for the page, as the Output settings write it ([`ColorOut::color`]): without
    /// conversion, RGB and Lab colours of CMYK documents are separated into CMYK through the
    /// document's colour spaces, so the file carries press values.
    fn col(&mut self, c: &Color) -> krilla::color::Color {
        let c = self.page_color(c);
        color(&self.gray_ink(c))
    }

    /// Are grays written as black ink: is the art drawn in a file whose CMYK colors are DeviceCMYK
    /// ([`ColorOut::device_cmyk`](crate::output::ColorOut::device_cmyk))? A RIP can convert the
    /// profile that would tag them to four inks. Opacity mask art keeps its grays, which mask by
    /// their brightness on screen.
    fn grays_are_ink(&self) -> bool {
        self.out.device_cmyk() && self.image_left_out.is_none()
    }

    /// `c`, as [`Self::page_color`] gives it, or its black ink when it is a gray that is written so
    /// ([`Self::grays_are_ink`]).
    pub(super) fn gray_ink(&self, c: Color) -> Color {
        match c {
            Color::Gray { k } if self.grays_are_ink() => Color::cmyk(0.0, 0.0, 0.0, k),
            c => c,
        }
    }

    /// Color `c` as [`Self::col`] writes it, before it becomes the PDF writer's color.
    pub(super) fn page_color(&mut self, c: &Color) -> Color {
        if self.writes_rich_black(c) { Color::rgb(0.0, 0.0, 0.0) } else { self.pixel_color(c) }
    }

    /// Is `c` black ink alone that [`Exporter::rich_black`] writes as RGB black?
    fn writes_rich_black(&self, c: &Color) -> bool {
        self.rich_black && matches!(self.ink_color(c), Color::Cmyk { c, m, y, k } if c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0)
    }

    /// Color `c` in the document's inks with [`Exporter::ink_colors`], else as it is.
    pub(super) fn ink_color(&self, c: &Color) -> Color {
        if self.ink_colors { self.out.in_inks(c, self.intent) } else { *c }
    }

    /// Gradient `g`, not a freeform one, as its pixels are drawn: its stops in the document's inks
    /// ([`Self::ink_color`]), mixed in them. One whose stops are all CMYK stays as it is.
    fn ink_gradient<'g>(&self, g: &'g vectorcraft_color::GradientPaint) -> Cow<'g, vectorcraft_color::GradientPaint> {
        if !self.ink_colors || g.gradient.stops.iter().all(|s| matches!(s.color, Color::Cmyk { .. })) {
            return Cow::Borrowed(g);
        }
        let mut g = g.clone();
        if let Some(mixed) = g.gradient.in_inks(|c| self.ink_color(c).to_cmyk()) {
            g.gradient = mixed;
        }
        for s in &mut g.gradient.stops {
            s.color = self.ink_color(&s.color);
        }
        Cow::Owned(g)
    }

    /// [`Self::page_color`] for the pixels of an image, which [`Exporter::rich_black`] leaves alone.
    pub(super) fn pixel_color(&mut self, c: &Color) -> Color {
        let c = self.written_color(c);
        if let (Color::Rgb { .. }, Some(note)) = (c, &self.out.srgb_note) {
            let note = note.clone();
            self.warn(note);
        }
        c
    }

    /// Color `c` ([`Self::ink_color`]) as the Output settings write it, counted among the RGB colors
    /// of a CMYK document unless it is drawn in an opacity mask.
    fn written_color(&mut self, c: &Color) -> Color {
        self.count_rgb(c);
        self.output_color(c)
    }

    /// Counts `c` among the RGB colors of a CMYK document when it is one that the file converts.
    fn count_rgb(&mut self, c: &Color) {
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        if let (true, true, None, Color::Rgb { r, g, b }) = (cmyk_doc, self.convert, self.image_left_out, c) {
            self.rgb_in_cmyk.colours.insert([r.to_bits(), g.to_bits(), b.to_bits()]);
        }
    }

    /// [`Self::count_rgb`] of each stop of `g`, which [`Self::shown_gradient`] separates for a CMYK
    /// document.
    fn count_rgb_stops(&mut self, g: &vectorcraft_color::Gradient) {
        for s in &g.stops {
            self.count_rgb(&s.color);
        }
    }

    /// [`Self::count_rgb_stops`] of `g`, a conic gradient drawn as an image in process colors only
    /// because a sweep shading can't hold it, where [`Self::process_image`] writes the image in CMYK:
    /// a CMYK destination converts its pixels, or outside opacity mask art the stops that show two
    /// spot inks overlapping are separated and stay in CMYK. An image written in RGB counts none.
    fn count_sweep_image_stops(&mut self, g: &vectorcraft_color::GradientPaint, fill: bool) {
        let rgb = |s: &vectorcraft_color::GradientStop| matches!(s.color, Color::Rgb { .. });
        if g.gradient.kind != GradientKind::Conic || g.draws_as_pixels(fill) || !g.gradient.stops.iter().any(rgb) {
            return;
        }
        let separated = || {
            self.image_left_out.is_none()
                && self.prints_spot(&g.gradient)
                && self.out.cmyk_pixels().is_none_or(|p| p.cmyk)
                && self.shown_gradient(&g.gradient).is_some()
        };
        if matches!(self.out.pixels(), Some(crate::output::Pixels::Cmyk(_))) || separated() {
            // The destination converts the pixels of an image in opacity mask art too, whose other
            // colors [`Self::count_rgb`] leaves out.
            let mask_art = self.image_left_out.take();
            self.count_rgb_stops(&g.gradient);
            self.image_left_out = mask_art;
        }
    }

    /// [`Self::written_color`] without counting it.
    fn output_color(&self, c: &Color) -> Color {
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        self.out.color(&self.ink_color(c), self.intent, cmyk_doc, self.convert)
    }

    /// The Separation color space of spot swatch `name`. Its alternate is the RGB color of an ink
    /// with an RGB alternate ([`ColorOut::rgb_alternate`](crate::output::ColorOut::rgb_alternate)),
    /// else its CMYK equivalent (a Lab spot color also gets a Lab one, [`crate::lab_spot`], unless
    /// the Spot Colors options use CMYK values or it is named as a process plate); `None` when
    /// `name` isn't a spot color.
    fn separation(&mut self, name: &str) -> Option<SeparationSpace> {
        let (ink, full) = self.spot_ink(name)?;
        self.note_long_ink(name);
        let alt = match self.rgb_spots.iter().find(|(n, _)| *n == ink) {
            Some(&(_, [r, g, b])) => krilla::color::RegularColor::Rgb(rgb::Color::new(r, g, b)),
            None => krilla::color::RegularColor::Cmyk(cmyk::Color::new_f32(full[0], full[1], full[2], full[3])),
        };
        Some(SeparationSpace::new(SeparationColorant::Custom(ink), alt))
    }

    /// The ink name of spot swatch `name` ([`Self::colorant_name`]) and its CMYK equivalent at
    /// 100% (a Lab spot color is noted for [`crate::lab_spot`], and one with an RGB alternate for
    /// [`crate::rgb_spot`]); `None` when `name` isn't a spot color, and in a plain RGB file
    /// ([`Exporter::plain_rgb`]).
    pub(super) fn spot_ink(&mut self, name: &str) -> Option<(String, [f32; 4])> {
        if self.plain_rgb {
            return None;
        }
        let doc = self.doc;
        let sw = doc.swatch(name).filter(|s| s.spot)?;
        let color = doc.linked_color(sw.paint.color()?, true);
        let ink = self.colorant_name(&sw.name);
        self.record_spot_alternate(&ink, color);
        Some((ink, self.out.cmyk(&color, self.intent)))
    }

    /// Records the alternate color for a spot ink named `ink` where the PDF uses Lab or RGB.
    fn record_spot_alternate(&mut self, ink: &str, color: Color) {
        // An ink named as a process plate prints on it, and process art uses that name too: its
        // spaces keep their CMYK alternate.
        let process = vectorcraft_color::cms::PROCESS_PLATES.contains(&ink);
        if !process
            && let Color::Lab { l, a, b } = color
            && !self.lab_spots.iter().any(|(n, _)| n.as_str() == ink)
        {
            self.lab_spots.push((ink.to_owned(), vectorcraft_color::cms::Lab::new(l, a, b)));
        }
        if !process
            && !self.rgb_spots.iter().any(|(n, _)| n.as_str() == ink)
            && let Some(alternate) = self.out.rgb_alternate(&color, self.intent, self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk)
        {
            self.rgb_spots.push((ink.to_owned(), alternate.map(q)));
            if let Some(note) = self.out.srgb_note.clone() {
                self.warn(note);
            }
        }
    }

    /// The colorant name spot swatch `name` is written under: its own name, except that `All`
    /// (every plate in PDF) and `None` (no plate) become `All Spot` and `None Spot`, numbered
    /// `All Spot 2`, `All Spot 3`, … past the names of the document's spot swatches. A name past
    /// [`NameLimit::PDF`] is cut to it, and numbered when another ink has the cut name.
    fn colorant_name(&self, name: &str) -> String {
        if let Some(shortened) = self.shortened_inks.get(name) {
            return shortened;
        }
        if name != "All" && name != "None" {
            return name.to_string();
        }
        let taken = |c: &str| self.doc.swatches_iter().any(|s| s.spot && s.name == c);
        let mut colorant = format!("{name} Spot");
        let mut n = 2;
        while taken(&colorant) {
            colorant = format!("{name} Spot {n}");
            n += 1;
        }
        colorant
    }

    /// Note that the file has a color space of spot swatch `name`, for the warning about a name past
    /// [`NameLimit::PDF`] ([`Exporter::long_inks`]).
    pub(super) fn note_long_ink(&mut self, name: &str) {
        if !NameLimit::PDF.fits(name) {
            self.long_inks.insert(name.to_string());
        }
    }

    /// A solid paint, in the Separation colour space at its tint when it's linked to a spot swatch
    /// or to Registration (`/All`: every plate). A plain RGB file ([`Exporter::plain_rgb`]) has no
    /// plates: `c` as it shows.
    fn solid(&mut self, c: &Color, link: Option<&str>, tint: f32) -> krilla::color::Color {
        if link == Some(vectorcraft_color::swatch::REGISTRATION) && !self.plain_rgb {
            let alt = krilla::color::RegularColor::Cmyk(cmyk::Color::new(255, 255, 255, 255));
            return SepColor::new_f32(tint, SeparationSpace::new(SeparationColorant::AllColorants, alt)).into();
        }
        match link.and_then(|n| self.separation(n)) {
            Some(space) => SepColor::new_f32(tint, space).into(),
            None => {
                if self.knocks_out_white(c) {
                    return color(&self.page_color(c));
                }
                if self.keeps_inks_below() {
                    self.warn_solid_knocks_out(c);
                }
                match *c {
                    Color::Gray { k } if self.overprints_as_ink() => color(&Color::cmyk(0.0, 0.0, 0.0, k)),
                    _ => self.col(c),
                }
            }
        }
    }

    /// Warn when `c`, the solid color of overprinting paint, sets the plates of process inks it has none of.
    /// Only a DeviceCMYK color leaves them as they are, with the overprint mode of the file, and no color
    /// does in PDF/A. Art that shows nothing ([`Exporter::unseen_art`]) loses no overprint.
    fn warn_solid_knocks_out(&mut self, c: &Color) {
        if self.unseen_art || self.leaves_an_ink_out([*c]) == Some(false) {
            return;
        }
        if self.out.standard == Standard::PdfA2b {
            self.warn(PDFA_KNOCKS_OUT);
            return;
        }
        let keeps = match self.page_color(c) {
            Color::Cmyk { .. } => !self.out.tagged || self.out.device_cmyk(),
            Color::Gray { .. } => self.overprints_as_ink() || self.grays_are_ink(),
            Color::Rgb { .. } | Color::Lab { .. } => false,
        };
        if !keeps {
            self.warn(SOLIDS_KNOCK_OUT);
        }
    }

    /// Is a solid gray that is drawn now written as black ink, to overprint ([`Self::keeps_inks_below`])?
    /// With the overprint mode of the file (`/OPM 1`), only a DeviceCMYK color leaves the inks it has
    /// none of as they are: a DeviceGray one sets them to none. An RGB file has no inks to keep, and in
    /// one whose CMYK colors are tagged with a profile no color overprints that way.
    fn overprints_as_ink(&self) -> bool {
        self.keeps_inks_below()
            && (!self.out.tagged || self.out.device_cmyk())
            && self.out.blends_cmyk(self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk)
    }

    /// Do overprinting gradients of grays leave the inks below as they are? In a CMYK document they do, and
    /// in an RGB one where solid grays do ([`Self::overprints_as_ink`]). Elsewhere black ink would show
    /// lighter than the grays beside it.
    fn gray_ramps_are_ink(&self) -> bool {
        self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk || self.overprints_as_ink()
    }

    /// Where inkless paint covers earlier art, use the same color as solid paper white.
    pub(super) fn inkless_cover(&mut self) -> Option<krilla::color::Color> {
        self.inkless_covers.then(|| self.solid(&Color::cmyk(0.0, 0.0, 0.0, 0.0), None, 1.0))
    }

    /// The paint of an overprinting gradient without ink: paper white where it covers, or the None colorant.
    fn inkless_paint(&mut self) -> krilla::color::Color {
        if let Some(cover) = self.inkless_cover() {
            return cover;
        }
        // The None colorant paints nothing on any plate, regardless of its alternate
        // color space (ISO 32000-1, 8.6.6.4). Text painted with it stays text.
        let alt = krilla::color::RegularColor::Cmyk(cmyk::Color::new(0, 0, 0, 0));
        let paint = SepColor::new_f32(0.0, SeparationSpace::new(SeparationColorant::NoColorant, alt));
        paint.into()
    }

    /// Whether gradient `g`, without ink, is in an overprinting paint of an object with a blend mode
    /// ([`Self::inkless_blends`]) and written as the solid color [`NO_INK`]: `Some(true)` when stops or points
    /// of it are see-through. The solid color keeps the inks below, which a shading or an image in a process
    /// color space sets to none (ISO 32000-1, 8.6.7). `None` for any other gradient, and where an image
    /// knocks out.
    pub(super) fn inkless_blend(&mut self, g: &vectorcraft_color::GradientPaint) -> Option<bool> {
        if !self.inkless_blends || !self.image_keeps_inks_below() {
            return None;
        }
        let fades = self.gradient_without_ink(g)?;
        (self.process_inks([NO_INK]) == Some([false; 4])).then_some(fades)
    }

    /// Whether gradient `g` puts down no ink, wherever it is drawn: `Some(true)` when stops or points of it
    /// are see-through. `None` for one with ink, a contour gradient, and one that the document's mode writes
    /// in RGB.
    pub(super) fn gradient_without_ink(&self, g: &vectorcraft_color::GradientPaint) -> Option<bool> {
        if g.contour().is_some() {
            return None;
        }
        let cmyk = |c: &Color| matches!(c, Color::Cmyk { .. });
        let points = g.freeform.as_ref().map(|f| &f.points).filter(|_| g.gradient.kind == GradientKind::Freeform && g.has_freeform_points());
        let (inkless, inks, fades) = match points {
            // The points are drawn in place of the stops and link to no swatch.
            Some(points) => (points.iter().all(|p| paper(&p.color)), points.iter().any(|p| cmyk(&p.color)), points.iter().any(|p| p.opacity < 1.0)),
            None if self.prints_spot(&g.gradient) => return None,
            None => {
                let stops = &g.gradient.stops;
                let drawn = g.gradient.drawn_stops();
                let inkless = stops.iter().zip(&drawn).all(|(s, &draws)| !draws || self.inkless_stop(s));
                let inks = stops.iter().zip(&drawn).any(|(s, &draws)| draws && cmyk(&s.color));
                (inkless && !stops.is_empty(), inks, reached_stops_fade(&g.gradient))
            }
        };
        // An RGB document writes a gradient that draws no CMYK color in RGB. The output conversion can give a CMYK
        // white ink.
        let written_in_inks = inks || self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        (inkless && written_in_inks).then_some(fades)
    }

    /// The stops of an inkless gradient that covers earlier art and fades: paper white with the opacity
    /// of each stop. It sets every process plate, with a warning where the inks below should blend with
    /// themselves ([`Self::inkless_blends`]), as they do through a soft mask ([`Self::without_ink`]).
    fn fading_cover(&mut self, g: &vectorcraft_color::Gradient) -> Option<Vec<(f32, krilla::color::Color, f32)>> {
        if !reached_stops_fade(g) {
            return None;
        }
        let color = self.inkless_cover()?;
        if self.inkless_blends {
            self.warn_gradient_knocks_out();
        }
        Some(g.expanded_stops().into_iter().map(|(offset, _, opacity)| (offset, color.clone(), opacity)).collect())
    }

    /// Whether what is drawn leaves the inks below it where its color space has none: it is in a
    /// form or a pattern cell marked to overprint, with Normal blending. Never in opacity mask
    /// art, which has no inks to overprint, or a plain RGB file ([`Exporter::plain_rgb`]), which has no plates.
    pub(super) fn keeps_inks_below(&self) -> bool {
        self.overprint && self.tiles_overprint && !self.overprint_blends && !self.plain_rgb
    }

    /// Is `c` a gray without ink that knocks out where the art around it overprints, such as a brush on an
    /// overprinting stroke? With Discard White Overprint, paper white does. As DeviceCMYK it would keep the
    /// inks below it. In PDF/A every gray sets the plates of the process inks as it is.
    fn knocks_out_white(&self, c: &Color) -> bool {
        matches!(*c, Color::Gray { k } if k <= 0.0)
            && self.doc.setup.discard_white_overprint
            && self.keeps_inks_below()
            && self.out.standard != Standard::PdfA2b
    }

    /// Is `p` a white in the art of a brush on an overprinting stroke that Discard White Overprint lets knock
    /// out? The color it is written in would keep inks below it. `0 0 0 0 k` keeps all of them with the
    /// overprint mode of the file, and in PDF/A the spot inks. 0% of a spot ink keeps the other inks, and a
    /// white in gray or RGB the spot inks. So it is written as 0% of every plate ([`Self::brush_white`]). A
    /// file that blends in RGB can still write a CMYK white in CMYK, and a white in gray or RGB there sets
    /// every plate of a document without spot inks as it is.
    fn brush_white_knocks_out(&mut self, p: &Paint) -> bool {
        let Paint::Solid { color, .. } = p else { return false };
        self.brush_overprints
            && self.doc.setup.discard_white_overprint
            && self.keeps_inks_below()
            && self.paper_white(p)
            && (self.out.blends_cmyk(self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk)
                || matches!(self.output_color(color), Color::Cmyk { .. })
                || self.doc.swatches_iter().any(|s| s.spot))
    }

    /// The color of `p` where it is a white that knocks out in overprinting brush art
    /// ([`Self::brush_white_knocks_out`]): 0% of every plate.
    fn brush_white(&mut self, p: &Paint) -> Option<krilla::color::Color> {
        self.brush_white_knocks_out(p).then(|| self.solid(&Color::BLACK, Some(vectorcraft_color::swatch::REGISTRATION), 0.0))
    }

    /// Whether gradients of process colors in the brush art or pattern tiles being drawn knock out: the
    /// art is in the group of an opacity, or one of its gradients covers earlier art.
    fn art_knocks_out(&self) -> bool {
        self.gradients_in_group || self.gradients_cover.is_some()
    }

    /// Whether gradients and meshes drawn now set every process plate, beside their spot inks and those of
    /// the art they cover ([`Self::covered_spots`]), so that the inks of earlier art of the same brush stroke
    /// or tiles do not show through them. Also in the group or mask of an opacity, where a gradient itself
    /// does not overprint ([`Self::keeps_inks_below`]). Not with a blend mode, which mixes them with that art.
    pub(super) fn covers_art(&self) -> bool {
        self.gradients_cover.is_some() && self.overprint && !self.overprint_blends && !self.plain_rgb
    }

    /// Can the spot inks of the art that `g` covers ([`Self::covered_spots`]) be in a DeviceN space of its
    /// shading ([`Self::device_n_stops`])? Its colors are then written as those beside a spot ink are.
    fn names_covered_spots(&self, g: &vectorcraft_color::Gradient) -> bool {
        !self.covered_spots().is_empty()
            && !g.stops.is_empty()
            && self.device_n_keeps(g)
            && (g.method.is_classic() || (!g.method.is_hue() && g.fits_ink_tints()))
    }

    /// Warn when what is drawn now covers spot inks ([`Self::covered_spots`]), for paint that doesn't name
    /// them. Art that shows nothing ([`Exporter::unseen_art`]) covers none.
    fn warn_covered_spots(&mut self) {
        if !self.unseen_art && !self.covered_spots().is_empty() {
            self.warn(COVERED_SPOTS_SHOW);
        }
    }

    /// Can a gradient of tints of spot ink `ink` alone be written in that ink where it is drawn now? One that
    /// covers earlier art ([`Self::covers_art`]) needs a DeviceN space. A PDF/A file has none, and where the
    /// file keeps the colors shown ([`Self::shown_colors`]) one can't hold an ink named for a process plate.
    fn keeps_one_ink(&self, ink: &str) -> bool {
        !self.covers_art() || (self.calculators && !(self.shown_colors && process_ink(ink).is_some()))
    }

    /// How many colorants [`Self::one_ink_space`] gives the space of spot ink `ink`.
    fn one_ink_colorants(&self, ink: &str) -> usize {
        if !self.covers_art() {
            return 1;
        }
        let own = Process::ALL.len() + usize::from(process_ink(ink).is_none());
        own + self.covered_spots_beside(&[ink], own).0.len()
    }

    /// The DeviceN space of spot ink `ink`, with every process ink where it covers earlier art
    /// ([`Self::covers_art`]) and the spot inks of that art, and the place of the ink in it. An ink named for
    /// a process plate is that process ink.
    fn one_ink_space(&mut self, ink: &str) -> Option<(DeviceNSpace, usize)> {
        let (name, [c, m, y, k]) = self.spot_ink(ink)?;
        let plate = Process::ALL.iter().position(|p| p.name() == name.as_str());
        let mut colorants: Vec<Colorant> = vec![];
        if self.covers_art() {
            colorants.extend(Process::ALL.map(Colorant::Process));
        }
        let at = match plate {
            Some(i) if !colorants.is_empty() => i,
            _ => {
                colorants.push(match plate {
                    Some(i) => Colorant::Process(Process::ALL[i]),
                    None => Colorant::Spot { name, alternate: cmyk::Color::new_f32(c, m, y, k) },
                });
                colorants.len() - 1
            }
        };
        let (covered, left_out) = self.covered_spots_beside(&[ink], colorants.len());
        colorants.extend(self.spot_colorants(&covered));
        let space = DeviceNSpace::new(colorants)?;
        if left_out {
            self.warn(COVERED_SPOTS_SHOW);
        }
        self.note_long_ink(ink);
        Some((space, at))
    }

    /// The colorants of the spot swatches `names`, noted as written.
    fn spot_colorants(&mut self, names: &[String]) -> Vec<Colorant> {
        let mut colorants = Vec::with_capacity(names.len());
        for swatch in names {
            if let Some((name, [c, m, y, k])) = self.spot_ink(swatch) {
                self.note_long_ink(swatch);
                colorants.push(Colorant::Spot { name, alternate: cmyk::Color::new_f32(c, m, y, k) });
            }
        }
        colorants
    }

    /// The space of a gradient of tints of spot ink `ink` that covers earlier art, which sets every process
    /// plate ([`Self::one_ink_space`]). `None` when the file can't hold it: the gradient is then
    /// written in the colors shown. It knocks out either way, with a warning.
    fn covering_ink_space(&mut self, ink: &str) -> Option<InkSpace> {
        self.warn_gradient_knocks_out();
        let space =
            if self.keeps_one_ink(ink) { self.one_ink_space(ink).ok_or(DeviceNRejection::MissingColor) } else { Err(DeviceNRejection::Output) };
        match space {
            Ok((space, at)) => Some(InkSpace::OneOf(space, at)),
            Err(reason) => {
                if let Some(warning) = reason.warning(self.calculators) {
                    self.warn(warning);
                }
                None
            }
        }
    }

    /// Warn when `g`, written in its spot and process inks, covers earlier art ([`Self::covers_art`]) and
    /// leaves out a process ink or covers a spot ink, which it then knocks out.
    fn warn_covering_inks(&mut self, g: &vectorcraft_color::Gradient) {
        if !self.covers_art() {
            return;
        }
        let Ok((inks, _)) = self.stop_process_inks(g, &g.drawn_stops(), true) else { return };
        if !self.covered_spots().is_empty() || (0..4).any(|k| inks.iter().all(|v| v[k] <= 0.0)) {
            self.warn_gradient_knocks_out();
        }
    }

    /// The color shown for `piece`, a solid piece in a spot ink of a mesh that covers earlier art
    /// ([`Self::covers_art`]), where the file can't hold a space of that ink and the process inks: in process
    /// colors it sets every process plate. `None` for any other piece. Warns where the covered art prints
    /// spot inks, except for a piece in Registration, which is on every plate.
    fn covering_piece(&mut self, piece: &Paint) -> Option<krilla::color::Color> {
        let Paint::Solid { color, swatch, .. } = piece else { return None };
        if swatch.as_deref() != Some(vectorcraft_color::swatch::REGISTRATION) {
            self.warn_covered_spots();
        }
        let name = swatch.as_deref()?;
        if !self.covers_art() || self.doc.swatch(name).is_none_or(|w| !w.spot) {
            return None;
        }
        if !self.calculators
            && let Some(warning) = DeviceNRejection::Output.warning(false)
        {
            self.warn(warning);
        }
        self.warn_gradient_knocks_out();
        Some(self.covering_color(color, true))
    }

    /// [`Self::col`] for a color of a gradient or a mesh piece, which is drawn `flat` or in a shading. A flat
    /// one that covers earlier art ([`Self::covers_art`]) sets every process plate
    /// ([`Self::every_plate_color`]), as a shading does.
    fn covering_color(&mut self, c: &Color, flat: bool) -> krilla::color::Color {
        if flat && self.covers_art() { self.every_plate_color(c) } else { self.col(c) }
    }

    /// The flat color `c` as [`Self::col`] writes it, in a DeviceN space of the four process inks, and of the
    /// covered spot inks ([`Self::covered_spots`]) at 0%, where that is DeviceCMYK. With the overprint mode of
    /// the file (`/OPM 1`), a flat DeviceCMYK color leaves the plates it has no ink for as they are; a DeviceN
    /// one sets the plates of all its colorants, zeros included, and leaves other spot inks (ISO 32000-1,
    /// 8.6.7). A PDF/A file holds no such space.
    fn every_plate_color(&mut self, c: &Color) -> krilla::color::Color {
        let page = self.page_color(c);
        let page = self.gray_ink(page);
        if let Color::Cmyk { c, m, y, k } = page
            && self.calculators
            && let Some(inks) = self.every_plate_inks([c, m, y, k])
        {
            return inks;
        }
        color(&page)
    }

    /// The process inks `cmyk` in the space of [`Self::every_plate_color`].
    fn every_plate_inks(&mut self, cmyk: [f32; 4]) -> Option<krilla::color::Color> {
        let (covered, left_out) = self.covered_spots_beside(&[], Process::ALL.len());
        let spots = self.spot_colorants(&covered);
        let tints = cmyk.into_iter().map(clamp_tint).chain(spots.iter().map(|_| 0.0)).collect();
        let space = DeviceNSpace::new(Process::ALL.map(Colorant::Process).into_iter().chain(spots))?;
        let inks = krilla::color::device_n::Color::new_f32(tints, space)?;
        if left_out {
            self.warn(COVERED_SPOTS_SHOW);
        }
        Some(inks.into())
    }

    /// The flat color of gradient stop `stop`, which stands in for its whole gradient. Where that covers
    /// earlier art ([`Self::covers_art`]), it sets every process plate beside the spot ink of the stop.
    fn stop_color(&mut self, stop: &vectorcraft_color::GradientStop) -> krilla::color::Color {
        if !self.covers_art() || registration_tint(stop).is_some() {
            return self.solid(&stop.color, stop.swatch.as_deref(), stop.tint);
        }
        self.warn_gradient_knocks_out();
        let own = vectorcraft_color::GradientStop { plates: None, ..stop.clone() };
        let own = vectorcraft_color::Gradient { stops: vec![own], ..Default::default() };
        let spot = self.spot_stops(&own).and_then(|stops| stops.into_iter().next());
        spot.map_or_else(|| self.every_plate_color(&stop.color), |(_, color, _)| color)
    }

    /// Whether `colors`, as the page writes them ([`Self::page_color`]), put nothing down in one of
    /// the process inks or more; `None` when one of them is written in RGB or Lab.
    fn leaves_an_ink_out(&mut self, colors: impl IntoIterator<Item = Color>) -> Option<bool> {
        Some(self.process_inks(colors)?.contains(&false))
    }

    /// The process inks and the ramp that an overprinting stroke samples for its slices.
    pub(super) fn overprinted_inks<'g>(
        &mut self,
        g: &'g vectorcraft_color::GradientPaint,
    ) -> Option<([bool; 4], Cow<'g, vectorcraft_color::GradientPaint>)> {
        if !self.keeps_inks_below() || self.out.standard == Standard::PdfA2b || self.art_knocks_out() || !g.gradient.method.is_classic() {
            return None;
        }
        let ramp = g.gradient.unrolled();
        if self.prints_spot(&ramp) {
            return None;
        }
        let drawn = ramp.drawn_stops();
        let g = match ramp {
            Cow::Borrowed(_) => Cow::Borrowed(g),
            Cow::Owned(gradient) => Cow::Owned(vectorcraft_color::GradientPaint { gradient, ..g.clone() }),
        };
        // The spot stops left here have no tint. The slices between stops have no swatch link, so a stop
        // without ink is paper white.
        let spot = |s: &vectorcraft_color::GradientStop| s.swatch.as_deref().and_then(|name| self.doc.swatch(name)).is_some_and(|w| w.spot);
        let printed = g.gradient.stops.iter().zip(&drawn).filter(|&(s, &draws)| draws && !spot(s)).map(|(s, _)| s.color);
        let whites = grays_and_whites(printed);
        let inkless: Vec<bool> =
            g.gradient.stops.iter().zip(&drawn).map(|(s, &draws)| !draws || spot(s) || (whites && !matches!(s.color, Color::Gray { .. }))).collect();
        let gray = g.gradient.stops.iter().zip(&inkless).all(|(s, &inkless)| inkless || matches!(s.color, Color::Gray { .. }));
        // An RGB document writes a ramp in process inks when a drawn stop is stored in them, and grays
        // where solid ones are.
        let cmyk = self.gray_ramps_are_ink() || g.gradient.stops.iter().zip(&drawn).any(|(s, &draws)| draws && matches!(s.color, Color::Cmyk { .. }));
        let mut g = if gray { g } else { self.in_process_inks(g, &drawn) };
        if gray {
            for (i, _) in inkless.iter().enumerate().filter(|(_, inkless)| **inkless) {
                if g.gradient.stops[i].color != Color::gray(0.0) {
                    g.to_mut().gradient.stops[i].color = Color::gray(0.0);
                }
            }
        }
        let colors = g.gradient.stops.iter().zip(drawn).filter_map(|(s, draws)| draws.then_some(s.color));
        if !cmyk && colors.clone().all(|c| matches!(c, Color::Gray { .. })) {
            return None;
        }
        let inks = self.process_inks(colors)?;
        Some((inks, g))
    }

    /// The process inks (C, M, Y, K) that `colors` put down, as the page writes them
    /// ([`Self::page_color`]); `None` when one of them is written in RGB or Lab.
    pub(super) fn process_inks(&mut self, colors: impl IntoIterator<Item = Color>) -> Option<[bool; 4]> {
        let mut used = [false; 4];
        for color in colors {
            let inks = match self.page_color(&color) {
                Color::Cmyk { c, m, y, k } => [c, m, y, k],
                Color::Gray { k } => [0.0, 0.0, 0.0, k],
                Color::Rgb { .. } | Color::Lab { .. } => return None,
            };
            for (used, ink) in used.iter_mut().zip(inks) {
                *used |= ink > 0.0;
            }
        }
        Some(used)
    }

    /// Whether an image drawn now leaves the inks below it where it puts none down
    /// ([`process_image`]): not in PDF/A, in art that covers other art or is in the group of an
    /// opacity ([`Self::art_knocks_out`]), or when CMYK images are converted to RGB.
    fn image_keeps_inks_below(&self) -> bool {
        self.keeps_inks_below() && self.file_images_keep_inks() && !self.art_knocks_out()
    }

    /// Whether [`Self::image_keeps_inks_below`] can be true for some art in this file.
    pub(super) fn file_images_keep_inks(&self) -> bool {
        !self.plain_rgb
            && self.out.standard != Standard::PdfA2b
            && !(self.convert && self.out.cmyk_pixels().is_some_and(|pixels| !pixels.keeps_inks()))
    }

    /// Warn when an overprinting gradient knocks out. For gradients drawn as images or slices
    /// or in a clipped area, fill or stroke opacity below 100% opens a transparency group.
    /// Stop opacity applies through a soft mask on the paint itself (ISO 32000-1, 11.7.4). Art that shows
    /// nothing ([`Exporter::unseen_art`]) loses no overprint.
    pub(super) fn warn_gradient_knocks_out(&mut self) {
        if !self.unseen_art && self.keeps_inks_below() {
            self.warn(if self.out.standard == Standard::PdfA2b { PDFA_KNOCKS_OUT } else { GRADIENTS_KNOCK_OUT });
        }
    }

    /// The colors of the points of a gradient mesh that prints spot inks, as [`Self::spot_stops`]
    /// writes the stops of a gradient: tints of one ink, or with other inks in a DeviceN space. A
    /// mesh of Registration tints and paper white is written on every plate, and one that mixes
    /// Registration with other colors as a gradient with a Registration stop is
    /// ([`Self::keeps_registration`]). One drawn where it overprints is written in the process inks it
    /// puts down ([`Self::overprinting_stops`]). `None` for any other mesh without a point that prints a
    /// spot ink, and, with a warning, when the points can't share such a space: their colors are then
    /// written as they show.
    pub(super) fn mesh_spots(&mut self, m: &vectorcraft_doc::live::GradientMesh) -> Option<Vec<krilla::color::Color>> {
        use vectorcraft_color::swatch::REGISTRATION;
        let linked = m.points.iter().any(|p| p.swatch.is_some());
        if self.plain_rgb || !(linked || self.keeps_inks_below() || self.covers_art()) {
            return None;
        }
        if let Some(tints) = registration_tints(&m.points) {
            return Some(tints.into_iter().map(|t| self.solid(&Color::BLACK, Some(REGISTRATION), t)).collect());
        }
        let points = mesh_points(&m.points);
        let stops = self.spot_stops(&points).or_else(|| self.overprinting_stops(&points))?;
        Some(stops.into_iter().map(|(_, color, _)| color).collect())
    }

    /// The plates that the flat pieces of gradient mesh `cut` set where the mesh overprints: those of
    /// the inks of its points, as in the shading of an opaque mesh ([`Self::mesh_spots`]), so that a piece
    /// without one of the inks knocks it out. Patches at 0% opacity do not count ([`shown_points`]). The
    /// white pieces of a mesh of Registration set every plate, spot ones included. Every process plate
    /// where that shading knocks out, and where the inks fit in no DeviceN space. A piece whose mixed
    /// color separates into other inks adds them, and it warns, as it does for a piece written in RGB or
    /// Lab. `None` for an invalid mesh.
    #[inline(never)]
    fn mesh_plates(&mut self, cut: &CutMesh) -> Option<MeshPlates> {
        if !cut.mesh.is_valid() {
            return None;
        }
        let shown = shown_points(&cut.mesh);
        let registration = registration_tints(&shown).is_some();
        let points = mesh_points(&shown);
        let process_only = !registration && self.prints_spot(&points);
        let grays = !registration && !process_only && self.grays_in_rgb(&points);
        let every = MeshPlates { process: [true; 4], spots: vec![], registration, process_only, space: None, grays };
        // The pieces of grays alone stay gray also where a ramp of them is black ink ([`Self::gray_ramps_are_ink`]).
        let gray_ink = grays && self.gray_ramps_are_ink();
        if gray_ink && self.keeps_inks_below() {
            self.warn_gradient_knocks_out();
        }
        if registration || gray_ink || self.spot_stops(&points).or_else(|| self.overprinting_stops(&points)).is_none() {
            return Some(self.with_piece_space(every));
        }
        let doc = self.doc;
        let mut names = HashSet::new();
        let mut spots: Vec<vectorcraft_color::GradientStop> = vec![];
        for p in &points.stops {
            if let Some(name) = self.printed_spot(p, true)
                && names.insert(name)
            {
                spots.push(vectorcraft_color::GradientStop { offset: spots.len() as f32 + 1.0, ..p.clone() });
            }
        }
        // A spot ink is a plate of its own. A white puts no ink down, except that the output conversion can
        // give a CMYK one ink in a mesh without a spot ink ([`Self::device_n_stops`]).
        let inked = |color: &Color, swatch: Option<&str>| {
            let spot = swatch.is_some_and(|n| doc.swatch(n).is_some_and(|w| w.spot));
            !spot && ((spots.is_empty() && matches!(color, Color::Cmyk { .. })) || !vectorcraft_doc::overprint::is_white(&Paint::solid(*color)))
        };
        let own = points.stops.iter().filter(|p| inked(&p.color, p.swatch.as_deref())).map(|p| p.color);
        let own = self.process_inks(own).filter(|_| !self.covers_art()).unwrap_or([true; 4]);
        let mut process = own;
        let mut knocks_out = false;
        for (color, swatch) in cut.colors() {
            if inked(color, swatch.as_deref()) {
                match self.process_inks([*color]) {
                    Some(inks) => process.iter_mut().zip(inks).for_each(|(plate, ink)| *plate |= ink),
                    None => knocks_out = true,
                }
            }
        }
        if knocks_out || process != own {
            self.warn_gradient_knocks_out();
        }
        let plates = MeshPlates { process, spots, registration, process_only: false, space: None, grays: false };
        // The inks that mixed pieces add can be more than a DeviceN space holds.
        let white = self.piece_color(&Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), &plates);
        Some(self.with_piece_space(if white.is_some() { plates } else { every }))
    }

    /// `plates` with the DeviceN space that its pieces share, for [`Self::color_in`].
    fn with_piece_space(&mut self, plates: MeshPlates) -> MeshPlates {
        use vectorcraft_color::{Gradient, GradientStop};
        // Such a piece has a color without a DeviceN space ([`Self::piece_color`]).
        if plates.process == [false; 4] && plates.spots.len() < 2 {
            return plates;
        }
        let white = GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let stops = std::iter::once(white).chain(plates.spots.iter().cloned()).collect();
        let mut spots = vec![];
        let outer = std::mem::replace(&mut self.slice_inks, plates.process);
        let layout = self.device_n_layout(&Gradient { stops, ..Default::default() }, &mut spots, false);
        self.slice_inks = outer;
        let mixes_spot = !plates.spots.is_empty() || !self.covered_spots().is_empty();
        let space = layout.ok().map(|DeviceNLayout { space, process, .. }| PieceSpace { space, process, spots, mixes_spot });
        MeshPlates { space, ..plates }
    }

    /// The paint of `fl`, the fill of a flat piece of an overprinting gradient mesh
    /// ([`vectorcraft_doc::FillLayer::mesh_source`]), in a DeviceN space of the plates of that mesh
    /// ([`Self::mesh_plates`]). `None` for any other fill, for a piece that overprints on its own, as black
    /// ones do in a print job with Overprint Black, for one that [`Self::solid`] writes on the same plates or
    /// in RGB or Lab, and in PDF/A, where flat process colors set every process plate. A piece in a spot ink
    /// that covers earlier art is written as shown where such a space can't hold it ([`Self::covering_piece`]).
    pub(super) fn mesh_piece_paint(&mut self, fl: &vectorcraft_doc::FillLayer) -> Option<krilla::paint::Paint> {
        let cut = fl.mesh_source.as_ref()?.of(&fl.paint)?;
        if fl.overprint || !self.keeps_inks_below() {
            return None;
        }
        if self.out.standard == Standard::PdfA2b {
            return self.covering_piece(&fl.paint).map(Into::into);
        }
        let state = [self.art_knocks_out(), self.covers_art(), self.shown_colors, self.unseen_art];
        let covered = self.covered_spots();
        let mesh = match self.drawn_mesh.take().filter(|mesh| mesh.state == state && mesh.covered == covered && Arc::ptr_eq(&mesh.cut, cut)) {
            Some(mesh) => mesh,
            None => DrawnMesh { cut: Arc::clone(cut), state, covered, plates: self.mesh_plates(cut) },
        };
        // The color of an invisible piece is not among the inks of the mesh.
        let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let color = mesh.plates.as_ref().and_then(|plates| self.piece_color(if fl.opacity > 0.0 { &fl.paint } else { &white }, plates));
        self.drawn_mesh = Some(mesh);
        color.or_else(|| self.covering_piece(&fl.paint)).map(Into::into)
    }

    /// The paint of fill `fl` of an object with `bounds`. The pieces of an overprinting mesh set the plates of the
    /// whole mesh ([`Self::mesh_piece_paint`]), so a white one is not a white of its own in brush art
    /// ([`Self::brush_white_knocks_out`]).
    pub(super) fn fill_paint(&mut self, s: &Surface, fl: &vectorcraft_doc::FillLayer, bounds: Rect) -> Option<krilla::paint::Paint> {
        if let Some(paint) = self.mesh_piece_paint(fl) {
            return Some(paint);
        }
        let cut = fl.mesh_source.as_ref().and_then(|source| source.of(&fl.paint));
        let piece = cut.is_some_and(|cut| cut.mesh.is_valid());
        let outer = self.brush_overprints;
        self.brush_overprints &= !piece;
        let paint = self.paint(s, &fl.paint, bounds);
        self.brush_overprints = outer;
        paint
    }

    /// The color of `piece`, the solid color of a piece of a mesh as a stop, in `shared`, the space of the
    /// mesh. `None` when the piece prints an ink outside it, or a color that no DeviceN space holds.
    fn color_in(&mut self, shared: &PieceSpace, piece: &vectorcraft_color::GradientStop) -> Option<krilla::color::Color> {
        let doc = self.doc;
        let printed = self.printed_spot(piece, true);
        if printed.is_some_and(|n| process_ink(n).is_none() && !shared.spots.iter().any(|spot| spot.swatch == n)) {
            return None;
        }
        let mixes_spot = printed.is_some() || shared.mixes_spot;
        let own = vectorcraft_color::Gradient { stops: vec![piece.clone()], ..Default::default() };
        if mixes_spot && !self.device_n_keeps(&own) {
            return None;
        }
        let (inks, written) = self.stop_process_inks(&own, &[true], mixes_spot).ok()?;
        let inks = inks.first()?;
        if (0..4).any(|k| inks[k] > 0.0 && !shared.process.contains(&k)) {
            return None;
        }
        let spot = spot_of(doc, piece);
        let tint = |ink: &SpotColorant| if spot == Some(ink.swatch.as_str()) { clamp_tint(piece.tint) } else { 0.0 };
        let tints = shared.process.iter().map(|&k| inks[k]).chain(shared.spots.iter().map(tint)).collect();
        let color = krilla::color::device_n::Color::new_f32(tints, shared.space.clone())?.into();
        if spot.is_none() && !self.paper_stop(piece) {
            self.count_rgb(&piece.color);
        }
        self.warn_inked(written);
        Some(color)
    }

    /// The color of the solid `paint` of a piece on `plates`, as [`Self::mesh_piece_paint`] writes it.
    fn piece_color(&mut self, paint: &Paint, plates: &MeshPlates) -> Option<krilla::color::Color> {
        use vectorcraft_color::{Gradient, GradientStop, swatch::REGISTRATION};
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let link = swatch.as_deref();
        if link == Some(REGISTRATION) {
            return None;
        }
        if plates.registration && paper(color) {
            return Some(self.solid(&Color::BLACK, Some(REGISTRATION), 0.0));
        }
        let spot = link.is_some_and(|n| self.doc.swatch(n).is_some_and(|w| w.spot));
        if spot && plates.process_only {
            return Some(self.every_plate_color(color));
        }
        if !spot {
            // DeviceGray, DeviceRGB and Lab colors set every process plate themselves. A gray written as
            // black ink leaves the other plates as they are.
            let covers_spots = !self.covered_spots().is_empty();
            let every = plates.process == [true; 4] && plates.spots.is_empty() && !covers_spots;
            let shown = self.page_color(color);
            let keeps = match shown {
                Color::Cmyk { .. } => true,
                Color::Gray { .. } => {
                    let ink = matches!(self.solid(color, None, 0.0), krilla::color::Color::Regular(krilla::color::RegularColor::Cmyk(_)));
                    // A plain gray would leave the spot inks below it.
                    if ink && plates.grays && !covers_spots && !self.grays_are_ink() {
                        return Some(self::color(&shown));
                    }
                    !every || ink
                }
                Color::Rgb { .. } | Color::Lab { .. } => covers_spots || (!every && vectorcraft_doc::overprint::is_white(paint)),
            };
            if !keeps {
                return None;
            }
        }
        if plates.process == [false; 4] {
            match plates.spots.as_slice() {
                [] => return Some(self.inkless_paint()),
                // One spot ink is written as a Separation color, whatever its name. Any other piece prints 0% of it.
                [ink] => {
                    let name = ink.swatch.as_deref();
                    return Some(self.solid(color, name, if link == name { *tint } else { 0.0 }));
                }
                _ => {}
            }
        }
        let piece = GradientStop { swatch: swatch.clone(), tint: *tint, ..GradientStop::new(0.0, *color) };
        if let Some(color) = plates.space.as_ref().and_then(|shared| self.color_in(shared, &piece)) {
            return Some(color);
        }
        let stops = std::iter::once(piece).chain(plates.spots.iter().cloned()).collect();
        let outer = std::mem::replace(&mut self.slice_inks, plates.process);
        let written = self.device_n_stops(&Gradient { stops, ..Default::default() }, false);
        self.slice_inks = outer;
        written?.into_iter().next().map(|(_, color, _)| color)
    }

    /// The stops of a gradient whose every stop is a tint of one spot ink (or paper white, 0% of
    /// it) as tints of that ink ([`Self::one_ink_stops`]), a Separation shading. An ink named for a
    /// process plate is written as that process ink, so it shows as [`Self::spot_image`] and
    /// [`Self::device_n_inks`] write it, except in PDF/A and where the file keeps the colors shown
    /// ([`Self::shown_colors`]). A gradient that mixes a spot ink with other colors, or whose
    /// Registration stops print on spot plates ([`Self::keeps_registration`]), gets
    /// [`Self::device_n_stops`]. One that covers earlier art of the same brush stroke or tiles
    /// ([`Self::covers_art`]) sets every process plate too, and the plates of the spot inks of that art
    /// ([`Self::covered_spots`]), which a gradient of process colors sets as well. `None` for other gradients
    /// without an ink that prints on a spot plate ([`Self::printed_spot`]), and, with a warning, for ones
    /// whose inks the file can't hold.
    fn spot_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<InkStops<krilla::color::Color>> {
        let stops = self.inked_stops(g);
        if stops.is_none() {
            self.warn_covered_spots();
        }
        stops
    }

    /// The stops of [`Self::spot_stops`], without the warning for covered spot inks.
    fn inked_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<InkStops<krilla::color::Color>> {
        if let Some((ink, stops)) = self.one_ink_stops(g, MAX_INK_TINTS) {
            let space = self.gradient_ink_space(ink)?;
            return stops.into_iter().map(|(o, t, a)| Some((o, space.color(&[t])?, a))).collect();
        }
        let every_plate = self.keeps_registration(g);
        let named = every_plate || self.prints_spot(g) || self.names_covered_spots(g);
        let stops = if named { self.device_n_stops(g, every_plate) } else { None };
        if !every_plate || stops.is_none() {
            self.warn_registration(g);
        }
        if stops.is_some() {
            self.warn_covering_inks(g);
        }
        stops
    }

    /// The space of a gradient whose stops are all tints of spot ink `ink` ([`Self::one_ink_stops`]).
    fn gradient_ink_space(&mut self, ink: &str) -> Option<InkSpace> {
        if self.covers_art() {
            return self.covering_ink_space(ink);
        }
        if let Some(plate) = process_ink(ink)
            && self.calculators
            && !self.shown_colors
        {
            // Without a solid color, the swatch is no ink.
            self.spot_ink(ink)?;
            return Some(InkSpace::OneOf(DeviceNSpace::new([Colorant::Process(plate)])?, 0));
        }
        self.separation(ink).map(InkSpace::Separation)
    }

    /// The inks of the slices of gradient `g`, which runs along or across a stroke: `None` when it prints no
    /// spot ink, or none that a slice can keep.
    pub(super) fn slice_spots(&mut self, g: &vectorcraft_color::Gradient) -> Option<SliceSpots> {
        if g.method.is_hue() || !self.prints_spot(g) {
            return None;
        }
        // The slices are drawn in the colors shown, as their paints are.
        let outer = std::mem::replace(&mut self.shown_colors, true);
        let (unrolled, _) = g.unrolled_simplified(self.repeats_in(g));
        let spots = unrolled.into_owned().into_parts().map(|gradient| {
            let whole = self.slice_space(&gradient);
            SliceSpots { gradient, whole, part: None }
        });
        self.shown_colors = outer;
        spots
    }

    /// The space of `g`, all or a part of a gradient along or across a stroke ([`Self::slice_spots`]), and
    /// its stops as tints in it. `None` when it can't keep its spot inks.
    fn slice_space(&mut self, g: &vectorcraft_color::Gradient) -> Option<SliceInks> {
        let mixes_inks = g.method.is_classic() || g.fits_ink_tints();
        if !mixes_inks || !self.prints_spot(g) || !self.keeps_spot_stops(g) {
            return None;
        }
        let (space, stops): (_, InkStops<Vec<f32>>) = if let Some((ink, stops)) = self.one_ink_stops(g, MAX_INK_TINTS) {
            (self.gradient_ink_space(ink)?, stops.into_iter().map(|(o, t, a)| (o, vec![t], a)).collect())
        } else {
            let (space, stops) = self.device_n_inks(g, MAX_INK_TINTS, false, None, |tints, _| Some(tints))?;
            self.warn_covering_inks(g);
            (InkSpace::Shared(space), stops)
        };
        Some(SliceInks { space, stops: stops.into_iter().map(|(o, tints, opacity)| (o, (tints, opacity))).collect() })
    }

    /// Cache the stops around a span and the inks they can keep.
    fn cache_slice_part(&mut self, spots: &mut SliceSpots, from: f32, to: f32) -> Option<()> {
        let around = spots.gradient.stops_around(from, to)?;
        if spots.part.as_ref().is_none_or(|(part, _)| *part != around) {
            let part = spots.gradient.part(around.clone());
            spots.part = Some((around, self.slice_space(&part)));
        }
        Some(())
    }

    /// Whether the slices use different parts of the gradient for their inks. A part without retained
    /// inks uses the colors shown.
    pub(super) fn parts_differ(&mut self, spots: &mut SliceSpots, spans: &[(f64, f64)]) -> bool {
        if spots.whole.is_some() {
            return false;
        }
        let outer = std::mem::replace(&mut self.shown_colors, true);
        let mut parts = spans.iter().map(|&(from, to)| {
            self.cache_slice_part(spots, from as f32, to as f32)?;
            let (around, inks) = spots.part.as_ref()?;
            inks.as_ref().map(|_| around.clone())
        });
        let differ = parts.next().is_some_and(|first| parts.any(|part| part != first));
        self.shown_colors = outer;
        differ
    }

    /// The stops of the slice whose piece of the gradient runs from `from` to `to`, in the space of the whole
    /// gradient, or else in one of the stops around that piece alone. `None` when it can't keep its spot
    /// inks: it is then written in the colors shown.
    pub(super) fn slice_stops(&mut self, spots: &mut SliceSpots, (from, to): (f64, f64)) -> Option<InkStops<krilla::color::Color>> {
        let (from, to) = (from as f32, to as f32);
        let inks = match &spots.whole {
            Some(inks) => inks,
            None => {
                self.cache_slice_part(spots, from, to)?;
                spots.part.as_ref()?.1.as_ref()?
            }
        };
        let mix = |a: &(Vec<f32>, f32), b: &(Vec<f32>, f32), v: f32| -> (Vec<f32>, f32) {
            (a.0.iter().zip(&b.0).map(|(a, b)| a + (b - a) * v).collect(), a.1 + (b.1 - a.1) * v)
        };
        cut_stops(&inks.stops, from, to, mix).into_iter().map(|(o, (tints, opacity))| Some((o, inks.space.color(&tints)?, opacity))).collect()
    }

    /// Slice `slice` of a gradient along or across a stroke as a shading of `stops` ([`Self::slice_stops`]).
    /// `None` when the file can't hold its coordinates.
    pub(super) fn slice_shading(&self, s: &Surface, slice: &Paint, stops: InkStops<krilla::color::Color>) -> Option<krilla::paint::Paint> {
        let Paint::Gradient(g) = slice else { return None };
        let geom = g.geom?;
        s.count_resources(1);
        if let Some((frame, reach)) = shading_reach(GradientKind::Linear, &geom)
            && !writable(s, frame, reach)
        {
            return None;
        }
        Some(linear_shading(&geom, shading_stops(stops), Affine::IDENTITY))
    }

    /// The document's spot inks with a plate of their own, which a Registration stop of `g` prints
    /// as well as the process inks. A spot ink named for a process plate ([`process_ink`]) prints on
    /// that plate. Empty when no stop that colors something that draws prints Registration above a
    /// tint of 0, in a plain RGB file ([`Exporter::plain_rgb`]) and where the file keeps the colors
    /// shown ([`Self::shown_colors`]).
    fn registration_spots(&self, g: &vectorcraft_color::Gradient) -> Vec<String> {
        let prints = |s: &vectorcraft_color::GradientStop| registration_tint(s).is_some_and(|t| t > 0.0);
        if self.plain_rgb
            || self.shown_colors
            || !g.stops.iter().any(prints)
            || !g.stops.iter().zip(g.drawn_stops()).any(|(s, drawn)| drawn && prints(s))
        {
            return vec![];
        }
        self.doc.spot_ink_names().into_iter().filter(|n| process_ink(n).is_none()).collect()
    }

    /// Do the Registration stops of `g` print on every plate, in a DeviceN space of the process inks
    /// and every spot ink of the document ([`Self::registration_spots`])? No in PDF/A and when those
    /// are more than a DeviceN space of the file holds.
    fn keeps_registration(&self, g: &vectorcraft_color::Gradient) -> bool {
        self.registration_colorants(g).is_some()
    }

    /// The number of colorants when Registration prints on every plate in a DeviceN space.
    fn registration_colorants(&self, g: &vectorcraft_color::Gradient) -> Option<usize> {
        if !self.calculators {
            return None;
        }
        let spots = self.registration_spots(g).len();
        let colorants = Process::ALL.len() + spots;
        (spots > 0 && colorants <= self.most_colorants).then_some(colorants)
    }

    /// Warn when `g` has a Registration stop that would print on spot plates
    /// ([`Self::registration_spots`]) and is written without one of them.
    pub(super) fn warn_registration(&mut self, g: &vectorcraft_color::Gradient) {
        if !self.registration_spots(g).is_empty() {
            self.warn("gradients and gradient meshes with a Registration color are exported without it on one or more spot plates");
        }
    }

    /// The spot swatch whose tints are the stops of gradient `g` ([`Self::one_spot_ink`]), and
    /// those stops as tints of it, with midpoints as explicit stops
    /// ([`vectorcraft_color::MidpointCurve::stops_between`]). A Perceptual gradient gets the stops on
    /// its curve, of at most `most`, with the tints whose lightness is the curve's there
    /// ([`vectorcraft_color::Gradient::ink_tints`]); one of an ink too light for lightness to tell
    /// its tints apart, or with a longer curve, the stops' own tints. `None` for other gradients.
    fn one_ink_stops<'g>(&self, g: &'g vectorcraft_color::Gradient, most: usize) -> Option<(&'g str, InkStops<f32>)> {
        let ink = self.one_spot_ink(g)?;
        // Paper white, and a stop that colors nothing that draws, is 0% of the ink.
        let tints: Vec<f32> =
            g.stops.iter().zip(g.drawn_stops()).map(|(s, d)| if d && s.swatch.as_deref() == Some(ink) { clamp_tint(s.tint) } else { 0.0 }).collect();
        if g.method == vectorcraft_color::GradientMethod::Perceptual {
            let full = self.doc.linked_color(self.doc.swatch(ink)?.paint.color()?, true);
            if let Some(stops) = g.ink_tints_within(&full, &tints, most) {
                return Some((ink, stops));
            }
        }
        let curve = g.painted_midpoints();
        let mut out = vec![];
        for (i, s) in g.stops.iter().enumerate() {
            out.push((s.offset, tints[i], s.opacity));
            let Some(n) = g.stops.get(i + 1) else { continue };
            for (at, v) in curve.stops_between(s, n) {
                out.push((at, tints[i] + (tints[i + 1] - tints[i]) * v, s.opacity + (n.opacity - s.opacity) * v));
            }
        }
        Some((ink, out))
    }

    /// The stops of a gradient that mixes spot inks with process colors or with each other
    /// ([`Self::device_n_inks`]), as the colors of a DeviceN shading.
    fn device_n_stops(&mut self, g: &vectorcraft_color::Gradient, every_plate: bool) -> Option<InkStops<krilla::color::Color>> {
        let shade = |tints: Vec<f32>, space: &DeviceNSpace| -> Option<krilla::color::Color> {
            Some(krilla::color::device_n::Color::new_f32(tints, space.clone())?.into())
        };
        Some(self.device_n_inks(g, MAX_INK_TINTS, every_plate, None, shade)?.1)
    }

    /// The stops of a gradient without a spot ink that prints, drawn where it overprints, as tints of
    /// the process inks its stops use ([`Self::device_n_stops`]): a shading in a process color space
    /// sets every process plate, zeros included (ISO 32000-1, 8.6.7), and the plates a DeviceN space
    /// has no colorant for keep the inks below. No stops for one that puts no ink down, which paints
    /// nothing. `None` for a gradient that knocks out, and, with a warning, for one that can't be
    /// written so: one with colors that are written in RGB or Lab, one in grays alone in an RGB
    /// document where solid grays aren't black ink ([`Self::gray_ramps_are_ink`]), one whose colors
    /// between two stops are not mixes of their inks, one drawn as one color, one in art that covers
    /// other art or is in the group of an opacity ([`Self::art_knocks_out`]), and any in PDF/A, where
    /// the PDF writer refuses the calculator function every DeviceN space has.
    fn overprinting_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<Vec<(f32, krilla::color::Color, f32)>> {
        if !self.keeps_inks_below() || g.stops.is_empty() || self.prints_spot(g) {
            return None;
        }
        if !matches!(self.page_color(&Color::cmyk(0.0, 0.0, 0.0, 0.0)), Color::Cmyk { .. }) {
            self.warn_gradient_knocks_out();
            return None;
        }
        let shades = matches!(g.kind, GradientKind::Linear | GradientKind::Radial | GradientKind::Conic);
        let grays = !self.gray_ramps_are_ink() && self.grays_in_rgb(g);
        if !shades || grays || g.method.is_hue() || !(g.method.is_classic() || g.fits_ink_tints()) {
            self.warn_gradient_knocks_out();
            return None;
        }
        if self.out.standard == Standard::PdfA2b || self.art_knocks_out() {
            let colors = g.stops.iter().zip(g.drawn_stops()).filter_map(|(s, draws)| draws.then_some(s.color));
            if self.leaves_an_ink_out(colors) != Some(false) {
                self.warn_gradient_knocks_out();
            }
            return None;
        }
        self.device_n_stops(g, false)
    }

    /// Is `g` grays alone, with RGB or Lab whites, in an RGB document, where black ink can show lighter than the
    /// grays?
    fn grays_in_rgb(&mut self, g: &vectorcraft_color::Gradient) -> bool {
        self.doc.color_mode != vectorcraft_doc::ColorMode::Cmyk
            && g.stops.iter().zip(g.drawn_stops()).filter(|(_, draws)| *draws).all(|(s, _)| {
                matches!(self.page_color(&s.color), Color::Gray { .. })
                    || (matches!(s.color, Color::Rgb { .. } | Color::Lab { .. }) && vectorcraft_doc::overprint::is_white(&Paint::solid(s.color)))
            })
    }

    /// The stops of a gradient that mixes spot inks with process colors or with each other, or that
    /// overprints in process colors alone ([`Self::overprinting_stops`]), in
    /// a DeviceN space of the process inks the stops use (in CMYK order) and the spot inks (in
    /// the order the stops name them): that space, and the stops, each with what `make` makes of a
    /// tint for each ink. Midpoints are explicit stops
    /// ([`vectorcraft_color::MidpointCurve::stops_between`]);
    /// a Perceptual gradient gets the stops on its curve, of at most `most`
    /// ([`vectorcraft_color::Gradient::ink_mixes`]). Paper white adds no ink unless conversion
    /// puts ink into a CMYK white in a process-only gradient. A spot stop with process plates
    /// ([`vectorcraft_color::GradientStop::plates`]) prints them too. A spot ink
    /// named for a process plate ([`process_ink`]) is that process ink, its tint layered over the
    /// stop's amount of it ([`vectorcraft_doc::inks::stop_inks`]). A Registration stop prints its tint
    /// in every ink of the space, which also has the document's other spot inks while they fit
    /// ([`Self::keeps_registration`]). Beside a spot ink, an RGB or Lab stop is separated into the
    /// process inks, with a warning unless the Output settings write it in CMYK, and a CMYK stop
    /// keeps its inks where they convert it to RGB, with a warning too.
    /// Only the stops that color something that draws
    /// ([`vectorcraft_color::Gradient::drawn_stops`]) name inks: the others are written with no
    /// ink. No stops when none names an ink. `None`, with a warning, in a PDF/A file, for a stop
    /// written in RGB or Lab in a process-only gradient or where the file keeps the colors shown
    /// ([`Self::device_n_keeps`]), or when the spot inks can't share a DeviceN space; the gradient is
    /// then written in the colors that the canvas shows ([`Self::shown_gradient`]), and knocks out
    /// where it overprints.
    fn device_n_inks<C>(
        &mut self,
        g: &vectorcraft_color::Gradient,
        most: usize,
        every_plate: bool,
        image_pixels: Option<usize>,
        mut make: impl FnMut(Vec<f32>, &DeviceNSpace) -> Option<C>,
    ) -> Option<(DeviceNSpace, InkStops<C>)> {
        let mut spots = Vec::new();
        let layout = self.device_n_layout(g, &mut spots, every_plate);
        if let (Some(pixels), Ok(layout)) = (image_pixels, &layout) {
            tinted_color_len(layout.space.colorants().len() + 1, pixels)?;
        }
        if image_pixels.is_none() || layout.is_ok() {
            for spot in &spots {
                self.record_spot_alternate(&spot.name, spot.color);
            }
        }
        // An image without the spot inks is written in the colors its pixels show, which
        // [`Self::count_sweep_image_stops`] counts where they are converted.
        let shades_without_spots = image_pixels.is_none() && matches!(layout, Err(DeviceNRejection::IncompatibleInks));
        if layout.is_ok() || shades_without_spots {
            for (s, d) in g.stops.iter().zip(g.drawn_stops()) {
                if d && spot_of(self.doc, s).is_none() && !self.paper_stop(s) && !self.fills_every_plate(s) {
                    self.count_rgb(&s.color);
                }
            }
        }
        let DeviceNLayout { space, drawn, process, inks, written, leaves_covered } = match layout {
            Ok(layout) => layout,
            Err(reason) => {
                if let Some(warning) = reason.warning(self.calculators) {
                    self.warn(warning);
                }
                self.warn_gradient_knocks_out();
                return None;
            }
        };
        if process.is_empty() && spots.is_empty() {
            return Some((space, vec![]));
        }
        // Make coverage only as each stop is produced. Undrawn stops and
        // zero tints contribute nothing, even when another stop names their ink.
        let coverage = |i: usize| -> Vec<f32> {
            let s = &g.stops[i];
            let (spot, every) = (spot_of(self.doc, s), self.fills_every_plate(s));
            #[cfg(test)]
            INK_COVERAGE.with(|n| n.set(n.get() + process.len() + spots.len()));
            let tint = |ink: &SpotColorant| if drawn[i] && (every || spot == Some(ink.swatch.as_str())) { clamp_tint(s.tint) } else { 0.0 };
            process.iter().map(|&k| inks[i][k]).chain(spots.iter().map(tint)).collect()
        };
        // A Perceptual gradient: the stops on its curve, each a mix of two stops' inks.
        let stops = if let Some(curve) = g.ink_mixes_within(most) {
            curve
                .into_iter()
                .map(|(o, i, w, opacity)| {
                    let a = coverage(i);
                    let b = coverage((i + 1).min(g.stops.len() - 1));
                    let mixed = a.into_iter().zip(b).map(|(a, b)| a + (b - a) * w).collect();
                    Some((o, make(mixed, &space)?, opacity))
                })
                .collect::<Option<_>>()?
        } else {
            let curve = g.painted_midpoints();
            let mut stops = vec![];
            for (i, s) in g.stops.iter().enumerate() {
                stops.push((s.offset, make(coverage(i), &space)?, s.opacity));
                let Some(n) = g.stops.get(i + 1) else { continue };
                for (at, v) in curve.stops_between(s, n) {
                    let mixed = coverage(i).into_iter().zip(coverage(i + 1)).map(|(a, b)| a + (b - a) * v).collect();
                    stops.push((at, make(mixed, &space)?, s.opacity + (n.opacity - s.opacity) * v));
                }
            }
            stops
        };
        self.warn_inked(written);
        if leaves_covered {
            self.warn(COVERED_SPOTS_SHOW);
        }
        for spot in &spots {
            self.note_long_ink(&spot.swatch);
        }
        Some((space, stops))
    }

    /// Warn about the colors beside a spot ink that are `written` in CMYK amounts.
    fn warn_inked(&mut self, written: InkedColors) {
        if written.separated {
            self.warn("RGB and Lab colors in gradients and gradient meshes with a spot color are written in CMYK, so the spot ink keeps its plate");
        }
        if written.kept {
            self.warn(CMYK_KEPT_BESIDE_SPOT);
        }
    }

    /// Builds the DeviceN space and process amounts without recording alternates or warnings.
    /// Collects each spot colorant as it is accepted so the writer can record its alternate.
    fn device_n_layout(
        &self,
        g: &vectorcraft_color::Gradient,
        spots: &mut Vec<SpotColorant>,
        every_plate: bool,
    ) -> Result<DeviceNLayout, DeviceNRejection> {
        #[cfg(test)]
        INK_SPACES.with(|n| n.set(n.get() + 1));
        // Without a spot ink that prints or is covered, the gradient overprints in process inks alone.
        let mixes_spot = every_plate || self.prints_spot(g) || !self.covered_spots().is_empty();
        if mixes_spot && !self.device_n_keeps(g) {
            return Err(DeviceNRejection::Output);
        }
        let doc = self.doc;
        let drawn = g.drawn_stops();
        for (s, &d) in g.stops.iter().zip(&drawn) {
            let Some(n) = self.printed_spot(s, d) else {
                continue;
            };
            let process = process_ink(n).is_some();
            // test-lint: allow repeat-scan-in-loop the list holds at most `most_colorants` inks
            if !process && spots.iter().any(|spot| spot.swatch == n) {
                continue;
            }
            if !process && spots.len() == self.most_colorants {
                return Err(DeviceNRejection::IncompatibleInks);
            }
            let swatch = doc.swatch(n).ok_or(DeviceNRejection::MissingColor)?;
            let color = swatch.paint.color().ok_or(DeviceNRejection::MissingColor)?;
            if !process {
                spots.push(SpotColorant { swatch: n.to_string(), name: self.colorant_name(&swatch.name), color: doc.linked_color(color, true) });
            }
        }
        if every_plate {
            self.add_registration_spots(g, spots);
        }
        // Determine process inks with fixed-size storage. Validate the colorant set before
        // allocating coverage that grows with its size, especially for large meshes.
        let (inks, written) = self.stop_process_inks(g, &drawn, mixes_spot)?;
        let covers = self.covers_art();
        let process: Vec<usize> = (0..4).filter(|&i| covers || self.slice_inks[i] || inks.iter().any(|v| v[i] > 0.0)).collect();
        if process.is_empty() && !mixes_spot {
            // In an RGB document whites in RGB or Lab alone set every plate, as solid ones do.
            let mut colors = g.stops.iter().zip(&drawn).filter_map(|(s, &draws)| draws.then_some(s.color));
            let cmyk = doc.color_mode == vectorcraft_doc::ColorMode::Cmyk || colors.clone().any(|c| matches!(c, Color::Cmyk { .. }));
            if !cmyk && colors.any(|c| matches!(c, Color::Rgb { .. } | Color::Lab { .. })) {
                return Err(DeviceNRejection::ShownColors);
            }
            // No color is written in the space of a gradient that puts no ink down.
            let space = DeviceNSpace::new([Colorant::Process(Process::ALL[3])]).ok_or(DeviceNRejection::IncompatibleInks)?;
            return Ok(DeviceNLayout { space, drawn, process, inks, written, leaves_covered: false });
        }
        if process.len() + spots.len() > self.most_colorants {
            return Err(DeviceNRejection::IncompatibleInks);
        }
        let leaves_covered = self.add_covered_spots(process.len(), spots);
        let colorants = process.iter().map(|&i| Colorant::Process(Process::ALL[i])).chain(spots.iter().map(|spot| {
            let [c, m, y, k] = self.out.cmyk(&spot.color, self.intent);
            Colorant::Spot { name: spot.name.clone(), alternate: cmyk::Color::new_f32(c, m, y, k) }
        }));
        let space = DeviceNSpace::new(colorants).ok_or(DeviceNRejection::IncompatibleInks)?;
        Ok(DeviceNLayout { space, drawn, process, inks, written, leaves_covered })
    }

    /// Adds the inks of [`Self::covered_spots`] that `spots` doesn't hold and that have room in a space beside
    /// it and `process` process inks. Returns whether some have none.
    fn add_covered_spots(&self, process: usize, spots: &mut Vec<SpotColorant>) -> bool {
        let own: Vec<&str> = spots.iter().map(|spot| spot.swatch.as_str()).collect();
        let (covered, left_out) = self.covered_spots_beside(&own, process + spots.len());
        for swatch in covered {
            if let Some(color) = vectorcraft_doc::inks::spot_color(self.doc, &swatch) {
                spots.push(SpotColorant { name: self.colorant_name(&swatch), swatch, color });
            }
        }
        left_out
    }

    /// The amounts of the process inks at each stop of `g`, of which those `drawn` color something, for
    /// [`Self::device_n_layout`], and which colors beside a spot ink (`mixes_spot`) are in them instead of
    /// in RGB or Lab. Fails for a gradient without one that has a color written in RGB or Lab.
    fn stop_process_inks(
        &self,
        g: &vectorcraft_color::Gradient,
        drawn: &[bool],
        mixes_spot: bool,
    ) -> Result<(Vec<[f32; 4]>, InkedColors), DeviceNRejection> {
        let doc = self.doc;
        let cms = vectorcraft_color::cms::active();
        let mut written = InkedColors::default();
        let mut inks = Vec::with_capacity(g.stops.len());
        for (s, &d) in g.stops.iter().zip(drawn) {
            let mut v = [0.0; 4];
            let cmyk = matches!(s.color, Color::Cmyk { .. });
            match spot_of(doc, s) {
                _ if !d => {}
                _ if self.fills_every_plate(s) => v = [s.tint; 4],
                // Not at a tint of 0 without plates: a swatch without a solid color would add its
                // stored color's inks.
                Some(n) if process_ink(n).is_some() && self.printed_spot(s, d).is_some() => {
                    let plates = s.plates.map(|p| self.written_plates(p, &mut written));
                    v = vectorcraft_doc::inks::stop_inks(doc, &cms, &s.color, Some((n, s.tint)), plates, self.intent).cmyk;
                }
                Some(_) => {
                    if let Some(p) = s.plates {
                        v = self.written_plates(p, &mut written);
                    }
                }
                // Beside a spot ink, paper white adds no ink. In a process-only gradient,
                // full whites in RGB, Lab and gray add no ink, and CMYK white goes through conversion.
                None if self.paper_stop(s) && (mixes_spot || (!cmyk && vectorcraft_doc::overprint::is_white(&Paint::solid(s.color)))) => {}
                None if !mixes_spot && self.writes_rich_black(&s.color) => return Err(DeviceNRejection::ShownColors),
                None => match self.output_color(&s.color) {
                    Color::Cmyk { c, m, y, k } => v = [c, m, y, k],
                    Color::Gray { k } => v[3] = k,
                    Color::Rgb { .. } | Color::Lab { .. } if !mixes_spot => return Err(DeviceNRejection::ShownColors),
                    // The stop's own color, so a CMYK one that is converted to RGB elsewhere keeps
                    // its inks.
                    Color::Rgb { .. } | Color::Lab { .. } => {
                        let separated = matches!(s.color, Color::Rgb { .. } | Color::Lab { .. });
                        written.separated |= separated;
                        written.kept |= cmyk;
                        v = self.out.cmyk(&s.color, self.intent);
                    }
                },
            }
            // An amount that isn't a finite number prints no ink.
            inks.push(v.map(clamp_tint));
        }
        Ok((inks, written))
    }

    /// Process plates `p` of a spot stop, converted as the CMYK colors of the page are. Plates with ink
    /// that the page's conversion would turn to RGB stay as they are, which `written` records.
    fn written_plates(&self, p: [f32; 4], written: &mut InkedColors) -> [f32; 4] {
        let v = p.map(clamp_tint);
        let own = Color::cmyk(v[0], v[1], v[2], v[3]);
        if paper(&own) {
            return v;
        }
        match self.output_color(&own) {
            Color::Cmyk { c, m, y, k } => [c, m, y, k],
            Color::Rgb { .. } | Color::Lab { .. } => {
                written.kept = true;
                v
            }
            Color::Gray { .. } => v,
        }
    }

    /// Adds the inks of [`Self::registration_spots`] that `spots` doesn't hold.
    fn add_registration_spots(&self, g: &vectorcraft_color::Gradient, spots: &mut Vec<SpotColorant>) {
        let mut held: HashSet<String> = spots.iter().map(|spot| spot.swatch.clone()).collect();
        for swatch in self.registration_spots(g) {
            if held.insert(swatch.clone())
                && let Some(color) = vectorcraft_doc::inks::spot_color(self.doc, &swatch)
            {
                spots.push(SpotColorant { name: self.colorant_name(&swatch), swatch, color });
            }
        }
    }

    /// Does stop `s` print its tint in every ink of its gradient's DeviceN space: is it linked to
    /// Registration, where the file doesn't keep the colors shown ([`Self::shown_colors`])?
    fn fills_every_plate(&self, s: &vectorcraft_color::GradientStop) -> bool {
        !self.shown_colors && registration_tint(s).is_some()
    }

    /// Does the curve used for a conic shading need an image instead?
    pub(super) fn sweep_unwritable(&self, g: &vectorcraft_color::Gradient) -> bool {
        !self.calculators
            || self.overfills_sweep(g)
            || (g.mixes_inks()
                && !self.keeps_spot_stops(g)
                && self.shown_gradient(g).is_some_and(|shown| shown.expanded().nth(MAX_SWEEP_STOPS).is_some()))
    }

    /// Can the gradient's inks be written by [`Self::spot_stops`] without process fallback?
    fn keeps_spot_stops(&self, g: &vectorcraft_color::Gradient) -> bool {
        if let Some(ink) = self.one_spot_ink(g) {
            return self.keeps_one_ink(ink) && self.doc.swatch(ink).and_then(|swatch| swatch.paint.color()).is_some();
        }
        let every_plate = self.keeps_registration(g);
        (self.prints_spot(g) || every_plate) && self.device_n_layout(g, &mut Vec::new(), every_plate).is_ok()
    }

    /// Gradient `g` as the canvas draws it, with two spot inks side by side printed over each other
    /// ([`vectorcraft_doc::inks::shown_gradient`]); `None` when it draws `g` as it is. The canvas
    /// takes an opacity mask from the colors on screen, so the art of a mask in a CMYK document mixes
    /// two inks as an RGB document does.
    fn shown_gradient(&self, g: &vectorcraft_color::Gradient) -> Option<vectorcraft_color::Gradient> {
        vectorcraft_doc::inks::shown_gradient_in(self.doc, g, self.image_left_out.is_some())
    }

    /// Gradient paint `g` with its gradient as [`Self::shown_gradient`] gives it.
    fn shown_gradient_paint<'g>(&self, g: &'g vectorcraft_color::GradientPaint) -> Cow<'g, vectorcraft_color::GradientPaint> {
        match self.shown_gradient(&g.gradient) {
            Some(gradient) => Cow::Owned(vectorcraft_color::GradientPaint { gradient, ..g.clone() }),
            None => Cow::Borrowed(g),
        }
    }

    /// Gradient `g`, placed at `geom`, with its stops repeated over `area`, or over what `page` shows
    /// of an area that needs too many of them
    /// ([`vectorcraft_color::Gradient::padded_on_page`]), in the colors of [`Self::repeats_in`].
    /// Where the shading can't keep its spot inks, the
    /// stops the canvas shows between two of them ([`Self::shown_gradient`]) are added before that, so
    /// they are worked out once and count toward the limit on repeated stops. The mixed ramp keeps
    /// the resulting colors and clears the swatch links, tints, and process plates. If adding the
    /// stops changes the run placement or count, [`Self::paint_in`] adds them after repetition.
    fn repeated(
        &mut self,
        g: &vectorcraft_color::Gradient,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
        page: Rect,
    ) -> Option<vectorcraft_color::gradient::Padded> {
        let (own, _) = g.runs_on_page(geom, area, page, self.repeats_in(g))?;
        if g.mixes_inks()
            && self.spot_stops(&own.gradient).is_none()
            && let Some(mut shown) = self.shown_gradient(g).and_then(|mixed| g.runs_as(&mixed, geom, area, page, self.repeats_in(&mixed)))
        {
            for stop in &mut shown.gradient.stops {
                stop.swatch = None;
                stop.tint = 1.0;
                stop.plates = None;
            }
            self.count_rgb_stops(g);
            return Some(shown);
        }
        Some(own)
    }

    /// Warn when `effects` (an object's, a fill's or a stroke's) has a visible raster effect: the
    /// app renders them to images before export (`vectorcraft_engine::export_pdf`), so the ones
    /// still here (on `what`) can't be written.
    pub(super) fn warn_raster(&mut self, effects: &[vectorcraft_doc::Effect], what: impl FnOnce() -> String) {
        if effects.iter().any(|e| e.visible && vectorcraft_effects::is_raster(&e.id)) {
            self.warn(format!("raster effects (shadows, glows, blur, feather) on {} are left out of the PDF", what()));
        }
    }

    pub(super) fn warn(&mut self, w: impl Into<String>) {
        let w = w.into();
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// Whether paint `p` at `opacity` shows anything: it isn't clear, a gradient whose stops (a freeform
    /// one's own points, when it has them) are all clear, or a pattern whose tile paints nothing
    /// ([`vectorcraft_doc::PatternDef::stand_in_draws`]). Without stops, only a freeform gradient shows.
    pub(super) fn paint_shows(&self, p: &Paint, opacity: f32) -> bool {
        let draws = match p {
            Paint::Gradient(g) if g.gradient.stops.is_empty() && g.gradient.kind != GradientKind::Freeform => false,
            Paint::Pattern { pattern, .. } => {
                // A brush without art of its own draws nothing in a clear paint.
                let brushed = |st: &StrokeLayer| {
                    self.brushes.stroke(self.doc, st).is_some_and(|brush| brush.has_art() || vectorcraft_doc::coverage::draws_color(&st.paint))
                };
                self.doc.pattern(pattern).is_none_or(|def| def.stand_in_draws(&brushed))
            }
            _ => vectorcraft_doc::coverage::draws_color(p),
        };
        opacity > 0.0 && draws
    }

    /// Whether fill or stroke `item` shows anything where its path is. Brush art can have colors of its
    /// own, whatever the paint of the stroke. A brush without art, or one that the document lacks, draws
    /// with that paint.
    pub(super) fn item_shows(&self, item: &AppearanceItem) -> bool {
        let (brushed, drawn) = match item {
            AppearanceItem::Fill(_) => (false, true),
            AppearanceItem::Stroke(st) => (self.brushes.stroke(self.doc, st).is_some_and(|brush| brush.has_art()), st.width > 0.0),
        };
        let shows = || self.paint_shows(item.paint(), item.opacity()) || (brushed && !item.paint().is_none() && item.opacity() > 0.0);
        item.visible() && drawn && shows()
    }

    /// Note that art painting in `painted` is not written, as a coordinate of it is past
    /// [`super::exporter::MAX_COORD`]. In opacity mask art, the mask then can't be drawn whole.
    /// Elsewhere, and where `shown` (what the page shows, `None` for art that is clear) shows none of
    /// it, nothing is noted. Art that only touches the edge of `shown` shows nothing, and neither does
    /// art between the parts of a pattern tile that show, beside the masked object, or in a clipping
    /// path only outside its outline ([`Self::clipped_parts`]). Both boxes are in the drawing space of
    /// `s`.
    #[inline(never)]
    pub(super) fn past_limits(&mut self, s: &Surface, painted: Rect, shown: Option<Rect>) {
        if self.image_left_out.is_some() && shown.is_some_and(|page| !self.clipped_parts(s, painted.intersect(page)).is_empty()) {
            self.image_left_out = Some(true);
            self.warn(UNWRITABLE_MASK_ART);
        }
    }

    /// [`Self::past_limits`] for paint `p` over `painted`, which [`Self::paint`] gave no paint for.
    #[inline(never)]
    pub(super) fn paint_past_limits(&mut self, s: &Surface, p: &Paint, painted: Rect, shown: Option<Rect>) {
        if self.paint_shows(p, 1.0) {
            self.past_limits(s, painted, shown);
        }
    }

    /// [`Self::past_limits`] for outline `bp`, painted up to `reach` around it, when `s` can't hold
    /// it. An empty outline is not noted.
    #[inline(never)]
    pub(super) fn outline_past_limits(&mut self, s: &Surface, bp: &BezPath, reach: f64, shown: Option<Rect>) {
        let b = bp.control_box();
        if self.image_left_out.is_some() && !bp.elements().is_empty() && !writable(s, Affine::IDENTITY, b) {
            self.past_limits(s, b.inflate(reach, reach), shown);
        }
    }

    /// [`to_path`] of outline `bp`, which paints up to `reach` around it. One that can't be written is
    /// noted ([`Self::outline_past_limits`]).
    pub(super) fn art_path(&mut self, s: &Surface, bp: &BezPath, reach: f64, shown: Option<Rect>) -> Option<Path> {
        let path = to_path(s, bp);
        if path.is_none() {
            self.outline_past_limits(s, bp, reach, shown);
        }
        path
    }

    /// Convert a paint to draw on `s`. `bounds` resolves unset gradient geometry (like the
    /// renderer). A gradient placed beyond [`MAX_COORD`] there gives no paint.
    pub(super) fn paint(&mut self, s: &Surface, p: &Paint, bounds: Rect) -> Option<krilla::paint::Paint> {
        self.paint_in(s, p, bounds, Affine::IDENTITY)
    }

    /// [`Self::paint`] drawn in another space: `space` maps the paint's space (where `bounds`
    /// is) to the one drawn in.
    pub(super) fn paint_in(&mut self, s: &Surface, p: &Paint, bounds: Rect, space: Affine) -> Option<krilla::paint::Paint> {
        match p {
            Paint::None => None,
            Paint::Solid { color: c, swatch, tint } => {
                let white = self.brush_white(p);
                Some(white.unwrap_or_else(|| self.solid(c, swatch.as_deref(), *tint)).into())
            }
            Paint::Gradient(g) => {
                s.count_resources(1);
                // PDF shadings omit intervals with matching offsets. Keep the outside colors
                // in separate constant intervals so the shading extends them past the vector.
                // Near the largest coordinate the intervals can reach past it. The gradient is then written
                // without them.
                let fits = |g: &vectorcraft_color::GradientPaint| {
                    shading_reach(g.gradient.kind, &g.resolve(bounds)).is_none_or(|(frame, reach)| writable(s, space * frame, reach))
                };
                let padded = g.with_hard_padding(bounds, 1e-5).filter(fits);
                let g = padded.as_ref().unwrap_or(g);
                let geom = g.resolve(bounds);
                // A linear or radial gradient that repeats or reflects, where it isn't an area
                // paint ([`Self::padded`]): its stops repeated over `bounds`, padding past them.
                if matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) && g.gradient.is_spread() {
                    let paint = match self.repeated(&g.gradient, &geom, bounds, bounds) {
                        Some(padded) => {
                            self.warn_capped(padded.capped);
                            self.warn_straightened(padded.gradient.straightens(&g.gradient));
                            self.warn_simplified(padded.simplified);
                            padded_paint(g, padded)
                        }
                        // Levels over `bounds` that are not finite (a vector of no length): the
                        // stops repeated along the vector, padding past it.
                        None => {
                            self.warn_capped(true);
                            let (gradient, simplified) = g.gradient.unrolled_simplified(self.repeats_in(&g.gradient));
                            let gradient = gradient.into_owned();
                            self.warn_straightened(gradient.straightens(&g.gradient));
                            self.warn_simplified(simplified);
                            Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient, ..g.clone() }))
                        }
                    };
                    return self.paint_in(s, &paint, bounds, space);
                }
                // Before the stops: a gradient that isn't written has no inks to note.
                if let Some((frame, reach)) = shading_reach(g.gradient.kind, &geom)
                    && !writable(s, space * frame, reach)
                {
                    return None;
                }
                let spot = match g.gradient.kind {
                    GradientKind::Freeform => None,
                    _ => self.spot_stops(&g.gradient),
                };
                let colored = match spot.or_else(|| self.overprinting_stops(&g.gradient)) {
                    Some(v) if v.is_empty() => {
                        let Some(stops) = self.fading_cover(&g.gradient) else { return Some(self.inkless_paint().into()) };
                        stops
                    }
                    Some(v) => v,
                    None => {
                        // Without the spot inks in the shading, two of them side by side are drawn as
                        // the canvas shows them, printed over each other.
                        let mixed_inks = self.shown_gradient(&g.gradient);
                        let shown = mixed_inks.as_ref().unwrap_or(&g.gradient);
                        // The canvas masks with the colors on screen, so mask art keeps its stops.
                        let in_mask = self.image_left_out.is_some();
                        let to_inks = self.writes_stops_in_inks();
                        // Stops of mixed models are written in RGB in an RGB document, whose canvas mixes them
                        // there, so their midpoints do too, unless the file converts them to CMYK.
                        let one_model = || shown.stops.windows(2).all(|w| w[0].color.model() == w[1].color.model());
                        let inked = if !in_mask && (to_inks || one_model()) { shown.with_ink_midpoints() } else { None };
                        let mut stops = inked.as_ref().unwrap_or(shown).expanded_stops();
                        if mixed_inks.is_some() {
                            self.count_rgb_stops(&g.gradient);
                            stops = fitted_stops(stops, g.gradient.kind);
                        }
                        if self.ink_colors {
                            for (_, c, _) in &mut stops {
                                *c = self.ink_color(c);
                            }
                        }
                        // The PDF writer needs every stop in one colour space: stops of mixed
                        // models (midpoints sample in RGB) go through RGB, or stay CMYK where stops
                        // are written in inks: there `col` separates the rest, and a gray is black
                        // ink alone when all the others are written in inks.
                        let mixed = stops.windows(2).any(|w| w[0].1.model() != w[1].1.model());
                        let one = |c: Color| match c {
                            Color::Cmyk { .. } if to_inks => c,
                            _ if mixed => c.in_model(vectorcraft_color::cms::Model::Rgb),
                            _ => c,
                        };
                        let stops = if self.plain_rgb { ink_mixed_stops(stops, g.gradient.kind) } else { stops };
                        let gray = |c: &Color| matches!(c, Color::Gray { .. });
                        let in_inks = to_inks
                            && mixed
                            && !in_mask
                            && stops.iter().all(|(_, c, _)| gray(c) || matches!(self.page_color(&one(*c)), Color::Cmyk { .. }));
                        // The PDF writer fills with a flat color for a gradient of one stop.
                        let flat = stops.len() == 1;
                        let mut written = |c: Color| match c {
                            Color::Gray { k } if in_inks => color(&Color::cmyk(0.0, 0.0, 0.0, k)),
                            c => self.covering_color(&one(c), flat),
                        };
                        stops.into_iter().map(|(o, c, a)| (o, written(c), a)).collect()
                    }
                };
                let stops = shading_stops(colored);
                if stops.is_empty() {
                    return None;
                }
                match g.gradient.kind {
                    GradientKind::Linear => Some(linear_shading(&geom, stops, space)),
                    GradientKind::Radial => {
                        let r = geom.length().max(1e-6) as f32;
                        let t = geom.radial_squash();
                        let (cx, cy) = (geom.start.x as f32, geom.start.y as f32);
                        // An off-centre focal point: a two-point radial shading from it.
                        let f = t.inverse() * geom.focal_point();
                        Some(
                            RadialGradient {
                                fx: f.x as f32,
                                fy: f.y as f32,
                                fr: 0.0,
                                cx,
                                cy,
                                cr: r,
                                transform: xf(space * t),
                                spread_method: SpreadMethod::Pad,
                                stops,
                                anti_alias: false,
                            }
                            .into(),
                        )
                    }
                    // A function-based shading (ISO 32000-1, 8.7.4.5.2) whose calculator function
                    // turns the angle about the origin into the ramp, once around (0 to 360
                    // degrees), carried onto the extent ellipse by its frame. Stops that repeat
                    // or reflect `n` times run over 360/`n` degrees, the function repeating or
                    // reflecting them past it.
                    GradientKind::Conic => {
                        let frame = geom.conic_frame();
                        let (end_angle, spread_method) = match g.gradient.spread {
                            _ if !g.gradient.is_spread() => (360.0, SpreadMethod::Pad),
                            vectorcraft_color::GradientSpread::Reflect => (360.0 / g.gradient.repeat_count() as f32, SpreadMethod::Reflect),
                            _ => (360.0 / g.gradient.repeat_count() as f32, SpreadMethod::Repeat),
                        };
                        Some(
                            SweepGradient {
                                cx: 0.0,
                                cy: 0.0,
                                start_angle: 0.0,
                                end_angle,
                                transform: xf(space * frame),
                                spread_method,
                                stops,
                                anti_alias: false,
                            }
                            .into(),
                        )
                    }
                    // Painted areas get an image of the field, or a diamond's four linear gradients
                    // ([`Self::area`]); elsewhere (gradient slices) the average color stands in.
                    GradientKind::Freeform | GradientKind::Diamond | GradientKind::Contour => {
                        self.warn(match g.gradient.kind {
                            GradientKind::Diamond => "diamond gradients in gradient slices are exported as their average color",
                            GradientKind::Contour => "contour paints without an outline are exported as their average color",
                            _ => "freeform gradients are exported as their average colour",
                        });
                        let mut gradient = g.gradient.clone();
                        for s in &mut gradient.stops {
                            s.color = self.ink_color(&s.color);
                        }
                        let average = average_color(&gradient);
                        // Only a DeviceN color names the covered spot inks ([`Self::every_plate_color`]).
                        if !self.calculators || !matches!(self.page_color(&average), Color::Cmyk { .. }) {
                            self.warn_covered_spots();
                        }
                        Some(self.covering_color(&average, true).into())
                    }
                }
            }
            // Patterns paint through [`Self::area`]: only a missing one gets here.
            Paint::Pattern { .. } => {
                self.warn("missing patterns are exported as mid-grey");
                Some(rgb::Color::new(128, 128, 128).into())
            }
        }
    }

    /// [`near_placement`] of a tiling pattern that is painted in `space` (that space → the page), by
    /// the numbers this file holds.
    pub(super) fn near_tiling(&self, space: Affine, at: Affine, period: (f64, f64)) -> Affine {
        let (height, limited) = (self.page_height, self.limits_reals());
        near_placement(at, period, |at| {
            let start = (space * at).translation();
            // A page counts up from its bottom, and a form down from its top.
            !limited || [start.x, start.y, height - start.y].into_iter().all(held_in_pdf14)
        })
    }

    /// What [`Self::tiling`] writes the cell of `def`, placed by `at`, for in a fill at `opacity` and
    /// `mode`.
    pub(super) fn period_cell(&self, s: &Surface, def: &vectorcraft_doc::PatternDef, at: Affine, (opacity, mode): (f32, BlendMode)) -> PeriodCell {
        let overprints = self.tiles_overprint && self.overprint && mode == BlendMode::Normal;
        PeriodCell {
            def: std::ptr::from_ref(def).addr(),
            depths: [self.pattern_depth, self.inline_depth],
            places: [at, ctm(s), self.tile_placement, self.cell_space].map(|xf| xf.as_coeffs().map(f64::to_bits)),
            states: [
                overprints,
                overprints && opacity >= 1.0,
                self.tiles_overprint || self.tiles_knock_out,
                self.art_knocks_out(),
                self.shown_colors,
                self.unseen_art,
                self.overprint_blends,
                self.brush_overprints,
                self.inkless_covers,
                self.inkless_blends,
            ],
        }
    }

    /// Pattern swatch `name` placed by `at` (pattern space → the current space) as a PDF tiling
    /// pattern (ISO 32000-1, 8.7.3.1): one period of the tiling ([`vectorcraft_doc::PatternDef::period`],
    /// what the canvas repeats too) with every tile instance reaching into it, in paint order, so
    /// brick and hex tilings and overlapping tiles repeat as they are; clipped to the period when
    /// art reaches out of it. `overprint` sets the cell's initial overprint behavior.
    /// `None` for a missing pattern, or where [`writes_tiling`] is false.
    /// `shown`: in opacity mask art, the boxes in the current space that show of the fill. What can't be
    /// written is noted where the fill shows it ([`Self::tile_instances`]).
    pub(super) fn tiling(
        &mut self,
        s: &mut Surface,
        name: &str,
        at: Affine,
        overprint: CellOverprint,
        shown: Option<&[Rect]>,
    ) -> Option<krilla::paint::Paint> {
        let doc = self.doc;
        let def = doc.pattern(name)?;
        if !writes_tiling(def, at) {
            return None;
        }
        s.count_resources(1);
        let (pw, ph) = def.period();
        let cell = Rect::new(0.0, 0.0, pw, ph);
        let space = ctm(s);
        let transform = self.near_tiling(space, at, (pw, ph));
        let split = s.splits_resources();
        let mut sb = s.stream_builder();
        let mut cs = Surface::separate_stream(sb.surface(), split);
        match overprint {
            CellOverprint::Inherit => {}
            CellOverprint::KnockOut => crate::forms::mark_cell(&mut cs, false),
            CellOverprint::Overprint(_) => crate::forms::mark_cell(&mut cs, true),
        }
        let boxes: Vec<Rect> = def.art.iter().filter_map(|n| n.visual_bounds_with(&self.symbols)).collect();
        let reaches_out = def.offsets_covering(cell).into_iter().any(|o| {
            let shift = def.instance_xf(o).translation();
            boxes.iter().any(|&b| cell.intersect(b + shift) != b + shift)
        });
        let clip = reaches_out.then(|| to_path(&cs, &cell.to_path(0.1))).flatten();
        if let Some(c) = &clip {
            cs.push_clip_path(c, &krilla::paint::FillRule::NonZero);
        }
        // Pattern art is a picture of its own: it takes no part in a knockout group around the object.
        let knockout = std::mem::take(&mut self.knockout);
        let placement = self.tile_placement;
        self.tile_placement = placement * at;
        let outer = self.cell_space;
        self.cell_space = outer * space * at;
        let tagging = std::mem::take(&mut self.tagging);
        // Each object of a non-isolated knockout group covers those before it and overprints what is
        // below the group.
        let covers = matches!(overprint, CellOverprint::Overprint(TileInks::Covered));
        // In an overprinting fill of an object with a blend mode, the inks below blend with themselves under
        // the tiles too.
        let outer_cover = std::mem::replace(&mut self.inkless_covers, covers || self.inkless_blends);
        if covers {
            cs.push_group(krilla::blend::GroupOptions { isolated: false, knockout: true });
            self.masked = true;
        }
        let to_art = at.inverse();
        let parts: Option<Vec<Rect>> =
            shown.map(|shown| shown.iter().flat_map(|part| cell_parts(to_art.transform_rect_bbox(*part), (pw, ph))).collect());
        // The cell is a space of its own.
        let outer_art = (std::mem::replace(&mut self.art_parts, parts.clone().unwrap_or_default()), std::mem::take(&mut self.art_clips));
        self.tile_instances(&mut cs, def, Affine::IDENTITY, cell, parts.as_deref());
        (self.art_parts, self.art_clips) = outer_art;
        self.inkless_covers = outer_cover;
        if covers {
            cs.pop();
        }
        self.tagging = tagging;
        self.cell_space = outer;
        self.tile_placement = placement;
        self.knockout = knockout;
        if clip.is_some() {
            cs.pop();
        }
        cs.finish();
        Some(krilla::paint::Pattern { stream: sb.finish(), transform: xf(transform), width: pw as f32, height: ph as f32 }.into())
    }

    /// Is stop `s` paper white ([`paper`]), unlinked or linked to a swatch that isn't a spot color
    /// (a white spot color is an ink of its own)? It adds no ink to a Separation or DeviceN shading.
    fn paper_stop(&self, s: &vectorcraft_color::GradientStop) -> bool {
        !s.swatch.as_deref().is_some_and(|n| self.doc.swatch(n).is_some_and(|w| w.spot)) && paper(&s.color)
    }

    /// The spot swatch stop `s` prints: the one it is linked to, when the stop colors something
    /// that draws (`drawn`, [`vectorcraft_color::Gradient::drawn_stops`]) at a tint above 0 or
    /// with process plates that print ([`prints_plates`]), in the same DeviceN space. `None` in a
    /// plain RGB file ([`Exporter::plain_rgb`]).
    fn printed_spot<'s>(&self, s: &'s vectorcraft_color::GradientStop, drawn: bool) -> Option<&'s str> {
        let prints = drawn && !self.plain_rgb && (clamp_tint(s.tint) > 0.0 || prints_plates(s));
        s.swatch.as_deref().filter(|n| prints && self.doc.swatch(n).is_some_and(|w| w.spot))
    }

    /// Does stop `s` add no ink to a Separation or DeviceN shading: is it paper white
    /// ([`Self::paper_stop`]) or linked to a spot swatch at a tint of 0 without process plates that
    /// print?
    fn inkless_stop(&self, s: &vectorcraft_color::GradientStop) -> bool {
        let spot = s.swatch.as_deref().is_some_and(|n| self.doc.swatch(n).is_some_and(|w| w.spot));
        self.paper_stop(s) || (spot && self.printed_spot(s, true).is_none())
    }

    /// The spot swatch whose tints are every stop of `g` that colors something that draws
    /// ([`vectorcraft_color::Gradient::drawn_stops`]) and adds ink ([`Self::inkless_stop`]); `None`
    /// when no such stop prints a spot swatch ([`Self::printed_spot`]) or one has another color.
    fn one_spot_ink<'g>(&self, g: &'g vectorcraft_color::Gradient) -> Option<&'g str> {
        let drawn = g.drawn_stops();
        let ink = g.stops.iter().zip(&drawn).find_map(|(s, &d)| self.printed_spot(s, d))?;
        g.stops.iter().zip(&drawn).all(|(s, &d)| !d || (s.swatch.as_deref() == Some(ink) && !prints_plates(s)) || self.inkless_stop(s)).then_some(ink)
    }

    /// Is stop `s` of a spot gradient written in inks where the file keeps the colors shown
    /// ([`Self::shown_colors`]): is it linked to a spot swatch, paper white
    /// ([`Self::paper_stop`]) or written in CMYK or gray? One that prints a spot swatch named for a
    /// process plate isn't, since that process ink can show another color than the swatch.
    fn ink_stop(&self, s: &vectorcraft_color::GradientStop) -> bool {
        if self.printed_spot(s, true).is_some_and(|n| process_ink(n).is_some()) {
            return false;
        }
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        s.swatch.as_deref().is_some_and(|n| self.doc.swatch(n).is_some_and(|w| w.spot))
            || self.paper_stop(s)
            || matches!(self.out.color(&self.ink_color(&s.color), self.intent, cmyk_doc, self.convert), Color::Cmyk { .. } | Color::Gray { .. })
    }

    /// Can [`Self::device_n_inks`] write the spot inks of `g`, but for a set of inks that can't
    /// share a space: outside PDF/A, with every stop that colors something that draws an ink one
    /// ([`Self::ink_stop`]) where the file keeps the colors shown?
    fn device_n_keeps(&self, g: &vectorcraft_color::Gradient) -> bool {
        self.calculators && (!self.shown_colors || g.stops.iter().zip(g.drawn_stops()).all(|(s, d)| !d || self.ink_stop(s)))
    }

    /// Is `g` a Perceptual gradient of one spot ink, of spot inks mixed with each other or
    /// with other colors that a DeviceN space holds ([`Self::device_n_keeps`]), or of such colors over
    /// spot inks that it covers ([`Self::names_covered_spots`]), that paints a fill
    /// (`fill`) without dither or a stroke, with a curve short enough for
    /// [`vectorcraft_color::Gradient::fits_ink_tints`]: one that [`Self::spot_stops`] writes as a
    /// Separation or DeviceN shading, rather than an image?
    pub(super) fn perceptual_spot(&self, g: &vectorcraft_color::GradientPaint, fill: bool) -> bool {
        let gr = &g.gradient;
        // Not one mixed around the hue wheel: its colors between two stops are not tints or
        // mixes of the stops' inks, so it stays an image.
        gr.method == vectorcraft_color::GradientMethod::Perceptual
            && !matches!(gr.kind, GradientKind::Freeform | GradientKind::Contour)
            && !(fill && gr.dither)
            && (self.one_spot_ink(gr).is_some_and(|ink| self.keeps_one_ink(ink))
                || (self.prints_spot(gr) && self.device_n_keeps(gr))
                || self.keeps_registration(gr)
                || self.names_covered_spots(gr))
            && gr.fits_ink_tints()
    }

    /// Linear, radial, conic or diamond gradient `g`, placed on `bounds`, over `area` as an image of
    /// `cols` × `rows` pixels in the inks it prints: a DeviceN space of its one spot ink
    /// ([`Self::one_ink_stops`]), which uses the process plate when the ink has its name, or of
    /// its spot and process inks ([`Self::device_n_inks`]), with the tints the gradient's shading
    /// has there, dither's noise on each ink's own tint when it paints a fill (`fill`), and the
    /// opacity of its stops as the soft mask. When the extra Registration plates exceed the
    /// raster budget, the image uses the inks named by the stops and the process inks they print.
    /// Where the gradient covers spot inks ([`Self::covered_spots`]), the space has them too.
    /// `None` for a gradient that prints no spot swatch ([`Self::prints_spot`]), covers none, and has no Registration
    /// on every plate, one mixed around the hue wheel (its colors between two stops are not mixes of the stops' inks),
    /// one whose inks can't share a DeviceN space, one with more than [`MAX_INK_IMAGE_STOPS`] stops on its curve, and an image past
    /// the size [`tinted_color_len`] allows. Always returns `None` in PDF/A and where the file keeps the
    /// colors shown (opacity mask art, composite print jobs, and gradients along or across strokes).
    fn spot_image(
        &mut self,
        g: &vectorcraft_color::GradientPaint,
        bounds: Rect,
        area: Rect,
        (cols, rows): (u16, u16),
        fill: bool,
    ) -> Option<krilla::image::Image> {
        let gr = &g.gradient;
        if matches!(gr.kind, GradientKind::Freeform | GradientKind::Contour) || gr.method.is_hue() || self.shown_colors || !self.calculators {
            return None;
        }
        // The size checks below count a byte a pixel for each ink and one for the opacity.
        let pixels = usize::from(cols) * usize::from(rows);
        let colorants = self.registration_colorants(gr);
        let named = self.prints_spot(gr) || !self.covered_spots().is_empty();
        let every_plate = registration_image_plates(named, colorants, pixels, vectorcraft_doc::MAX_RASTER_ALLOC)?;
        if !gr.curve_fits(MAX_INK_IMAGE_STOPS) {
            return None;
        }
        let (space, stops) = match self.one_ink_stops(gr, MAX_INK_IMAGE_STOPS) {
            Some((ink, stops)) => {
                tinted_color_len(self.one_ink_colorants(ink) + 1, pixels)?;
                let (space, at) = self.one_ink_space(ink)?;
                if self.covers_art() {
                    self.warn_gradient_knocks_out();
                }
                let inks = space.colorants().len();
                (space, stops.into_iter().map(|(o, t, a)| (o, tint_at(inks, at, t), a)).collect())
            }
            None => {
                let written = self.device_n_inks(gr, MAX_INK_IMAGE_STOPS, every_plate, Some(pixels), |tints, _| Some(tints))?;
                self.warn_covering_inks(gr);
                written
            }
        };
        let inks = space.colorants().len();
        let (tints, alpha) = g.tint_pixels(&InkRamp::new(inks, stops)?, bounds, area, cols, rows, fill);
        let image = tints_image(space, tints, alpha, (cols.into(), rows.into()), self.interpolate)?;
        if !every_plate {
            self.warn_registration(gr);
        }
        Some(image)
    }

    /// [`Self::spot_image`], without the spot inks that the gradient covers where an image that has them too
    /// is past the size, with a warning.
    fn fitting_spot_image(
        &mut self,
        g: &vectorcraft_color::GradientPaint,
        bounds: Rect,
        area: Rect,
        size: (u16, u16),
        fill: bool,
    ) -> Option<krilla::image::Image> {
        let image = self.spot_image(g, bounds, area, size, fill);
        if image.is_some() || self.covered_spots().is_empty() || !self.prints_spot(&g.gradient) {
            return image;
        }
        let covered = self.gradients_cover.replace(CoveredSpots::default());
        let image = self.spot_image(g, bounds, area, size, fill);
        self.gradients_cover = covered;
        if image.is_some() {
            self.warn_covered_spots();
        }
        image
    }

    /// Warn when gradient `g`, drawn as an image in process colors, has stops that print a spot
    /// swatch ([`Self::printed_spot`]) or Registration ([`Self::warn_registration`]): the spot inks
    /// have no plate of their own there. Returns whether the image loses a spot ink.
    fn warn_spot_image(&mut self, g: &vectorcraft_color::GradientPaint) -> bool {
        if g.gradient.kind == GradientKind::Freeform && g.has_freeform_points() {
            return false;
        }
        self.warn_registration(&g.gradient);
        let spot = self.prints_spot(&g.gradient);
        if spot {
            self.warn(
                "spot colors in gradients exported as images are written in process colors where the file keeps the colors shown \
                 (opacity mask art, composite print jobs, and gradients along or across strokes), in PDF/A, in freeform and contour gradients, \
                 in gradients mixed around the hue wheel, and in gradients with too many stops, inks that can't share a DeviceN image, \
                 or too many pixels for their inks",
            );
        }
        spot
    }

    /// Does a stop of `g` print a spot swatch ([`Self::printed_spot`]): color something that draws
    /// ([`vectorcraft_color::Gradient::drawn_stops`]) at a tint above 0 or with process plates? A
    /// stop linked to a spot swatch that colors nothing adds no spot ink.
    pub(super) fn prints_spot(&self, g: &vectorcraft_color::Gradient) -> bool {
        g.stops.iter().zip(g.drawn_stops()).any(|(s, d)| self.printed_spot(s, d).is_some())
    }

    /// Whether `slices` of a gradient with a spot ink are written in different inks, so that one which
    /// overprints another adds its inks to those of the other. Slices in process inks alone set every process
    /// plate.
    pub(super) fn slices_differ_in_inks(&mut self, slices: &[(BezPath, Paint)]) -> bool {
        let inks: Vec<_> = slices.iter().filter_map(|(_, slice)| self.slice_colorants(slice)).collect();
        inks.iter().any(|(spots, _)| !spots.is_empty()) && inks.windows(2).any(|w| w[0] != w[1])
    }

    /// The spot swatches that gradient `slice` prints, and the process inks (C, M, Y, K) beside them: all
    /// four for a color that is written in RGB or Lab.
    fn slice_colorants<'g>(&mut self, slice: &'g Paint) -> Option<(std::collections::BTreeSet<&'g str>, [bool; 4])> {
        let Paint::Gradient(g) = slice else { return None };
        let (mut spots, mut process) = (std::collections::BTreeSet::new(), [false; 4]);
        for (stop, _) in g.gradient.stops.iter().zip(g.gradient.drawn_stops()).filter(|(_, drawn)| *drawn) {
            let spot = self.printed_spot(stop, true);
            let inks = if spot.is_some() {
                let plates = self.written_plates(stop.plates.unwrap_or_default(), &mut InkedColors::default());
                plates.map(|ink| clamp_tint(ink) > 0.0)
            } else if self.inkless_stop(stop) {
                [false; 4]
            } else {
                self.process_inks([stop.color]).unwrap_or([true; 4])
            };
            spots.extend(spot);
            for (used, ink) in process.iter_mut().zip(inks) {
                *used |= ink;
            }
        }
        Some((spots, process))
    }

    /// Is `g` written with more than [`MAX_SWEEP_STOPS`] stops? One written in spot inks has the
    /// stops its tints take between two stops of one color too.
    pub(super) fn overfills_sweep(&self, g: &vectorcraft_color::Gradient) -> bool {
        if g.expanded().nth(MAX_SWEEP_STOPS).is_some() {
            return true;
        }
        if !g.method.is_classic()
            || !(self.one_spot_ink(g).is_some()
                || (self.prints_spot(g) && self.device_n_keeps(g))
                || self.keeps_registration(g)
                || self.names_covered_spots(g))
        {
            return false;
        }
        let curve = g.painted_midpoints();
        g.stops.len() + g.stops.windows(2).map(|w| curve.stops_between(&w[0], &w[1]).len()).sum::<usize>() > MAX_SWEEP_STOPS
    }

    /// Are the stops of a shading that mixes color models written in inks: in a CMYK document, or where the
    /// file converts the colors of an RGB one to CMYK? Opacity mask art of an RGB document keeps the colors
    /// on screen, which it masks with.
    fn writes_stops_in_inks(&self) -> bool {
        self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk || (self.convert && self.image_left_out.is_none() && self.out.blends_cmyk(false))
    }

    /// The colors of the stops written on the curves of repeating gradient `g`'s midpoints: they keep the
    /// amounts of ink of its CMYK and gray stops, and mix a gray and a CMYK color in inks where stops are
    /// written so ([`Self::writes_stops_in_inks`]). In mask art they are the colors on screen.
    fn repeats_in(&self, g: &vectorcraft_color::Gradient) -> RunColors {
        if self.image_left_out.is_some() || !g.has_ink_colors() {
            RunColors::Shown
        } else if self.writes_stops_in_inks() {
            RunColors::Inks
        } else {
            RunColors::Model
        }
    }

    /// Draw diamond gradient `g`, placed on `bounds`, over `area` (inside the current clip) as four
    /// linear gradients, one for each quadrant of its frame, each equal to the diamond there (PDF
    /// has no diamond shading; [`vectorcraft_color::GradientGeom::diamond_quadrants`]). The
    /// quadrants overlap so no hairline shows between them, which needs opaque stops. False
    /// (nothing drawn) for a diamond with translucent stops or without a frame, for one with a
    /// quadrant whose shading or outline PDF can't hold, and for a Perceptual one of spot inks
    /// whose ink curve has too many tints once its stops are repeated, which
    /// [`Self::field_image`] draws instead. `page` is what shows of the drawing space.
    pub(super) fn diamond(&mut self, s: &mut Surface, g: &vectorcraft_color::GradientPaint, bounds: Rect, area: Rect, page: Rect) -> bool {
        if g.gradient.stops.iter().any(|st| st.opacity < 1.0) {
            return false;
        }
        // A diamond that repeats or reflects: its stops repeated over the levels the area reaches
        // from the center, then split into quadrants, each of which runs those levels.
        let (diamond, geom, capped, simplified) = match self.repeated(&g.gradient, &g.resolve(bounds), area.abs(), page) {
            Some(padded) => (padded.gradient, padded.geom, padded.capped, padded.simplified),
            None => (g.gradient.clone(), g.resolve(bounds), false, false),
        };
        // A Perceptual one of spot inks whose ink curve no longer fits with its stops repeated.
        if !diamond.method.is_classic() && !diamond.fits_ink_tints() {
            return false;
        }
        let Some(quadrants) = geom.diamond_quadrants(area.abs()) else { return false };
        let straightened = diamond.straightens(&g.gradient);
        let gradient = vectorcraft_color::Gradient { kind: GradientKind::Linear, ..diamond };
        // Every quadrant is placed before one is painted, so none notes the inks of a diamond that
        // isn't written.
        let mut placed = Vec::with_capacity(4);
        for (outline, geom) in quadrants {
            let quadrant = kurbo::BezPath::from_vec(
                outline
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| if i == 0 { kurbo::PathEl::MoveTo(p) } else { kurbo::PathEl::LineTo(p) })
                    .chain([kurbo::PathEl::ClosePath])
                    .collect(),
            );
            let Some(path) = to_path(s, &quadrant).filter(|_| writable(s, Affine::IDENTITY, Rect::from_points(geom.start, geom.end))) else {
                return false;
            };
            placed.push((geom, path));
        }
        let mut drawn = Vec::with_capacity(4);
        for (geom, path) in placed {
            let linear = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient: gradient.clone(), geom: Some(geom), ..g.clone() }));
            let Some(paint) = self.paint(s, &linear, bounds) else { return false };
            drawn.push((paint, path));
        }
        self.warn("diamond gradients are exported as four linear gradients");
        self.warn_capped(capped);
        self.warn_straightened(straightened);
        self.warn_simplified(simplified);
        for (paint, path) in drawn {
            s.set_stroke(None);
            s.set_fill(Some(krilla::paint::Fill { paint, opacity: krilla::num::NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero }));
            s.draw_path(&path);
            s.set_fill(None);
        }
        true
    }

    /// Draw linear or radial gradient `g`, placed on `bounds`, that repeats or reflects, over
    /// `area` (inside the current clip): PDF's axial and radial shadings pad past their ends, so
    /// its stops are repeated as many times as the area needs, or as `page`, what shows of the
    /// drawing space, needs of an area too large for that ([`Self::repeated`]). False (nothing
    /// drawn) for another gradient, for one whose shading or area PDF can't hold, and for a
    /// Perceptual one of spot inks whose ink curve has too many tints once repeated, which
    /// [`Self::field_image`] draws instead.
    pub(super) fn padded(&mut self, s: &mut Surface, g: &vectorcraft_color::GradientPaint, bounds: Rect, area: Rect, page: Rect) -> bool {
        if !matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) {
            return false;
        }
        let Some(padded) = self.repeated(&g.gradient, &g.resolve(bounds), area.abs(), page) else { return false };
        // A Perceptual gradient of spot inks whose ink curve no longer fits once its stops are
        // repeated is an image, as one with too many stops is.
        if !g.gradient.method.is_classic() && !padded.gradient.fits_ink_tints() {
            return false;
        }
        let (capped, straightened, simplified) = (padded.capped, padded.gradient.straightens(&g.gradient), padded.simplified);
        let paint = padded_paint(g, padded);
        // The path before the paint, which notes its inks.
        let Some(path) = to_path(s, &kurbo::Shape::to_path(&area.abs(), 0.1)) else { return false };
        let Some(paint) = self.paint(s, &paint, bounds) else { return false };
        self.warn_capped(capped);
        self.warn_straightened(straightened);
        self.warn_simplified(simplified);
        s.set_stroke(None);
        s.set_fill(Some(krilla::paint::Fill { paint, opacity: krilla::num::NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero }));
        s.draw_path(&path);
        s.set_fill(None);
        true
    }

    /// Warn when a gradient that repeats or reflects needed more runs of its stops than were
    /// written.
    fn warn_capped(&mut self, capped: bool) {
        if capped {
            self.warn(format!(
                "gradients that repeat or reflect are exported with at most {} runs of their stops (at most {} stops); they pad past those",
                vectorcraft_color::gradient::MAX_SPREAD_RUNS,
                vectorcraft_color::gradient::MAX_SPREAD_STOPS
            ));
        }
    }

    /// Warn when the runs written of a gradient that repeats or reflects mix Smooth midpoints
    /// Straight ([`vectorcraft_color::Gradient::straightens`]).
    pub(super) fn warn_straightened(&mut self, straightened: bool) {
        if straightened {
            self.warn(format!(
                "gradients that repeat or reflect with more than {} Smooth midpoints in all are exported with those between a swatch and another color Straight",
                vectorcraft_color::gradient::MAX_SMOOTH_MIDPOINTS
            ));
        }
    }

    /// Warn when the runs written of a gradient that repeats or reflects left out stops along the
    /// curves of its Smooth midpoints ([`vectorcraft_color::gradient::Padded::simplified`]).
    pub(super) fn warn_simplified(&mut self, simplified: bool) {
        if simplified {
            self.warn(format!(
                "gradients that repeat or reflect are exported with fewer stops along the curves of their Smooth midpoints when all their runs would need more than {}",
                vectorcraft_color::gradient::MAX_SPREAD_STOPS
            ));
        }
    }

    /// The outer edge of contour gradient `shown` on the shape `filled`, drawn at `scale` pixels per point,
    /// for a nonzero clip in a PDF 1.3 file. `None` for an inward gradient and in other files, for a shape
    /// of too many elements ([`PDF13_GROWN_ELEMENTS`]), and where the edge can't be worked out or written.
    fn contour_edge(&self, s: &Surface, shown: &vectorcraft_color::GradientPaint, filled: ContourClip<'_>, scale: f64) -> Option<(BezPath, Path)> {
        if !self.pdf13 || !paints_outward(shown) || filled.outline.elements().len() > PDF13_GROWN_ELEMENTS {
            return None;
        }
        let even_odd = filled.rule == krilla::paint::FillRule::EvenOdd;
        let field = ContourField::new(shown, filled.outline, even_odd, scale, false, &Color::to_rgb).ok()??;
        let edge = field.outer_edge(scale).filter(|edge| (1..=PDF13_CLIP_ELEMENTS).contains(&edge.elements().len()))?;
        let written = to_path(s, &edge)?;
        Some((edge, written))
    }

    /// The outline of what contour gradient `shown` paints on the shape `filled`, for the clip of its image
    /// in a PDF 1.3 file: the shape itself, or the outer edge `edge` of an outward gradient
    /// ([`Self::contour_edge`]). `None` for an outward gradient without one, and in other files.
    fn contour_outline<'a>(
        &self,
        shown: &vectorcraft_color::GradientPaint,
        filled: ContourClip<'a>,
        edge: Option<&'a (BezPath, Path)>,
    ) -> Option<ContourClip<'a>> {
        match edge {
            Some((outline, path)) => Some(ContourClip { outline, path, rule: krilla::paint::FillRule::NonZero }),
            None => (self.pdf13 && !paints_outward(shown)).then_some(filled),
        }
    }

    /// The image of the contour gradient `shown` along `path` at `scale` pixels per point: of what `page`
    /// shows when it is large, or whole without a `page`. A PDF 1.3 file without the outline of the paint
    /// ([`ContourClip`]) clips the image to its covered cells. With `coarser`, an image of many parts gets
    /// coarser cells until that clip fits, as long as they show each part and no translucent stop that the
    /// finest image missed.
    fn contour_raster(
        &self,
        shown: &vectorcraft_color::GradientPaint,
        path: &craft_geom::BezPath,
        even_odd: bool,
        scale: f64,
        fill: bool,
        (page, coarser): (Option<Rect>, bool),
    ) -> Result<Option<ContourRaster>, vectorcraft_effects::contour::ContourRasterError> {
        let sampled = |max_side| ContourRaster::within_on_page(shown, path, even_odd, scale, fill, (max_side, page), &Color::to_rgb);
        let fits = |image: &ContourRaster| image.has_stop_transparency || image.coverage_path(PDF13_COVERAGE, PDF13_CLIP_ELEMENTS).is_some();
        let Some(finest) = sampled(ContourRaster::MAX_SIDE)? else { return Ok(None) };
        if self.pdf13 && coarser && !fits(&finest) {
            let mut side = finest.coarser_side();
            while let Some(max_side) = side
                && let Ok(Some(image)) = sampled(max_side)
                && !image.has_stop_transparency
                && image.keeps_parts_of(&finest, PDF13_COVERAGE)
            {
                if fits(&image) {
                    return Ok(Some(image));
                }
                side = image.coarser_side();
            }
        }
        Ok(Some(finest))
    }

    /// Draw a contour in its path's space, as a page image, a coarser whole image or, in a PDF 1.3 file
    /// whose clip is the covered cells of the image, a coarser page image. If all fail, use the first
    /// stop. In an opacity mask, a failed image makes the mask art incomplete.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn contour_image(
        &mut self,
        s: &mut Surface,
        paint: &Paint,
        (path, geometry): (&krilla::geom::Path, &craft_geom::BezPath),
        rule: krilla::paint::FillRule,
        fill: bool,
        style: (f32, BlendMode, PaintOverprint),
        page: Rect,
    ) {
        let Paint::Gradient(g) = paint else { return };
        let stops = &g.gradient.stops;
        if clear_contour(g, style.0) {
            return;
        }
        // Try the stream scale and any larger page scale.
        let [on_page, here] = [self.on_page(s), ctm(s)].map(|space| {
            let [a, b, c, d, _, _] = space.as_coeffs();
            a.hypot(b).max(c.hypot(d)) * self.doc.raster_effects_ppi / 72.0
        });
        let shown = self.shown_gradient_paint(g);
        let shown = self.ink_gradient(&shown);
        let even_odd = rule == krilla::paint::FillRule::EvenOdd;
        let mut rasters = Vec::new();
        for scale in (here < on_page).then_some(on_page).into_iter().chain([here]) {
            let Ok(raster) = self.contour_raster(&shown, geometry, even_odd, scale, fill, (Some(page), false)) else { continue };
            let Some(raster) = raster else { return };
            rasters.push((scale, raster));
        }
        // Prefer nonzero alpha bytes, then more pixels in the same area: the images can cover
        // different parts of the contour. The bits of positive numbers are in the numbers' order.
        rasters.sort_by_cached_key(|(_, raster)| {
            let visible = raster.rgba.iter().skip(3).step_by(4).any(|&a| a > 0);
            let density = f64::from(raster.width) * f64::from(raster.height) / raster.bounds.area();
            std::cmp::Reverse((visible, density.to_bits()))
        });
        // A PDF 1.3 clip along the outline of the paint keeps the parts that are narrower than a cell.
        let filled = ContourClip { outline: geometry, path, rule };
        let edge = self.contour_edge(s, &shown, filled, on_page.max(here));
        let outline = self.contour_outline(&shown, filled, edge.as_ref());
        let mut failed = Vec::new();
        for (scale, raster) in rasters {
            failed.push((scale, raster.bounds, (raster.width, raster.height)));
            if self.write_contour_image(s, paint, &shown, style, (raster, outline), page).is_some() {
                return;
            }
        }
        // The whole contour, coarser, where an image of the part that shows can't be written.
        let whole_bounds = shown.contour().map(|contour| contour.bounds(geometry.bounding_box()));
        for (scale, bounds, _) in &failed {
            if whole_bounds.is_some_and(|whole| whole != *bounds)
                && let Ok(Some(whole)) = self.contour_raster(&shown, geometry, even_odd, *scale, fill, (None, outline.is_none()))
                && whole.bounds != *bounds
                && self.write_contour_image(s, paint, &shown, style, (whole, outline), page).is_some()
            {
                return;
            }
        }
        // Coarser images of the part that shows, whose covered cells a PDF 1.3 clip has room for.
        let clipped = if self.pdf13 && outline.is_none() { failed } else { vec![] };
        for (scale, _, size) in clipped {
            if let Ok(Some(image)) = self.contour_raster(&shown, geometry, even_odd, scale, fill, (Some(page), true))
                && (image.width, image.height) != size
                && self.write_contour_image(s, paint, &shown, style, (image, None), page).is_some()
            {
                return;
            }
        }
        if self.image_left_out.is_some() {
            let reach = paint.contour_outset();
            if self.left_out_of_mask(s, geometry.bounding_box().inflate(reach, reach)) {
                self.warn("a contour gradient could not be rasterized in an opacity mask");
            }
        } else if let Some(stop) = stops.first().filter(|stop| stop.opacity > 0.0 && !self.unseen_art) {
            if self.pdf13 && stop.opacity < 1.0 {
                self.translucent_contour = true;
                return;
            }
            self.warn("a contour gradient could not be rasterized and uses its first color stop");
            if stop.plates.is_some() {
                self.warn("a contour gradient's first-stop fallback cannot preserve mixed inks");
            }
            let paint = Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
            self.draw_contour(s, &paint, style, page, |ex, s| {
                let white = ex.brush_white(&paint);
                let paint = white.unwrap_or_else(|| ex.stop_color(stop)).into();
                ex.fill_path(s, (geometry, path), krilla::paint::Fill { paint, opacity: norm(stop.opacity), rule }, true, page);
                s.set_fill(None);
            });
        } else {
            self.warn("a contour gradient could not be rasterized and was left out");
        }
    }

    fn draw_contour(
        &mut self,
        s: &mut Surface,
        paint: &Paint,
        (opacity, mode, overprint): (f32, BlendMode, PaintOverprint),
        page: Rect,
        draw: impl FnOnce(&mut Self, &mut Surface),
    ) {
        overprint.draw(self, s, paint, mode, |ex, s| {
            let overprints = ex.overprints_on(s, mode);
            let blended = mode != BlendMode::Normal;
            let translucent = opacity < 1.0;
            if blended {
                s.push_blend_mode(blend(mode));
            }
            if translucent {
                ex.push_paint_opacity(s, page, opacity, overprints);
            }
            draw(ex, s);
            if translucent {
                s.pop();
            }
            if blended {
                s.pop();
            }
        });
    }

    /// Are `rgba`, the pixels of a gradient whose drawn stops are all grays (`grays`), written as gray levels,
    /// as solid grays are: in black ink with a CMYK destination, and as they are with an RGB one? Gives them
    /// one dither noise then ([`share_noise`]). Opacity mask art keeps the pixels the canvas shows.
    fn writes_gray_levels(&self, grays: bool, rgba: &mut [u8]) -> bool {
        let gray_levels = grays && self.image_left_out.is_none();
        if gray_levels {
            share_noise(rgba);
        }
        gray_levels
    }

    /// Draw `raster`, the image of the contour gradient `shown`, which is the one of `paint` as its pixels are
    /// drawn, for [`Self::contour_image`]. A PDF 1.3 file clips it to `outline`, or to its cells that are at
    /// least half covered where there is none, with a warning. `None` when the image or its clip can't be
    /// written.
    fn write_contour_image(
        &mut self,
        s: &mut Surface,
        paint: &Paint,
        shown: &vectorcraft_color::GradientPaint,
        style: (f32, BlendMode, PaintOverprint),
        (mut raster, outline): (ContourRaster, Option<ContourClip<'_>>),
        page: Rect,
    ) -> Option<()> {
        let Paint::Gradient(g) = paint else { return None };
        if !raster.has_visible_samples {
            return Some(());
        }
        if self.pdf13 && raster.has_stop_transparency {
            self.translucent_contour = true;
            return Some(());
        }
        let bounds = raster.bounds;
        if !super::exporter::writable(s, Affine::IDENTITY, bounds) {
            return None;
        }
        let cells = if self.pdf13 && outline.is_none() {
            let mask = raster.coverage_path(PDF13_COVERAGE, PDF13_CLIP_ELEMENTS)?;
            let written = to_path(s, &mask)?;
            Some((mask, written))
        } else {
            None
        };
        let clip = match &cells {
            Some((outline, path)) => Some(ContourClip { outline, path, rule: krilla::paint::FillRule::NonZero }),
            None => outline,
        };
        if clip.is_some() {
            for pixel in raster.rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        let grays = only_grays(&shown.gradient);
        let gray_levels = self.writes_gray_levels(grays, &mut raster.rgba);
        let pixels = if self.convert && !gray_levels { self.out.pixels() } else { None };
        let keeps_rgb = self.keeps_neutral_rgb() && !grays;
        let image = crate::images::from_rgba_in(raster.rgba, raster.width.into(), raster.height.into(), self.interpolate, pixels, keeps_rgb)?;
        let size = Size::from_wh(bounds.width() as f32, bounds.height() as f32)?;
        if cells.is_some() {
            self.warn("contour gradients have hard raster edges in PDF 1.3");
        }
        self.warn("contour gradients are exported as raster images");
        if raster.is_reduced {
            self.warn(ContourRaster::REDUCED_WARNING);
        }
        self.warn_spot_image(g);
        self.draw_contour(s, paint, style, page, |ex, s| {
            ex.warn_gradient_knocks_out();
            ex.warn_covered_spots();
            let draw = |s: &mut Surface| {
                s.push_transform(&xf(Affine::translate(bounds.origin().to_vec2())));
                s.draw_image(image.clone(), size);
                s.pop();
            };
            match clip {
                Some(clip) => ex.draw_opaque_clipped(s, (clip.outline, clip.path), clip.rule, page, draw),
                None => draw(s),
            }
        });
        Some(())
    }

    /// Draw gradient `g`, placed on `bounds`, as an image over `area`, sampled at the document's
    /// raster effects resolution where it is drawn (each side of `area` at its size on the page, or in
    /// the stream being drawn where that is larger, so scaled type and enlarged tiles get their pixels
    /// and reduced tiles keep theirs): a freeform gradient's color field (at most
    /// [`MAX_FIELD_PX`] a side), whose colors at the edge of `bounds` run on past it as on the canvas
    /// ([`vectorcraft_color::freeform::ModelField::padded`]), or a linear, radial, conic or diamond
    /// gradient (at most [`MAX_GRADIENT_PX`] a side), with dither's noise when it paints a fill
    /// (`fill`). One that prints a spot swatch
    /// ([`Self::prints_spot`]) is an image in its inks where the file can hold it
    /// ([`Self::spot_image`]). In PDF/A and where the file keeps the colors shown, it is an image
    /// in process colors with a warning. One that prints no spot ink and whose stops are all CMYK is a
    /// CMYK image unless its Perceptual curve has too many stops. A conic gradient uses this image
    /// path when a sweep shading cannot hold it, counting the overlap stops against
    /// [`MAX_SWEEP_STOPS`] when its spot inks cannot be kept. Outside opacity mask art, that sweep
    /// fallback uses CMYK if the stops the canvas shows are all CMYK. Other process images use RGB,
    /// with neighboring spot inks printed over each other ([`Self::shown_gradient`]).
    /// With [`Exporter::ink_colors`] the stops and points are separated into the document's inks.
    /// Where the most pixels a side would make the image coarser, it covers only what `page`, the
    /// part of the drawing space that shows, has of `area` ([`vectorcraft_color::gradient::image_area`]).
    /// False when no image was drawn.
    pub(super) fn field_image(
        &mut self,
        s: &mut Surface,
        g: &vectorcraft_color::GradientPaint,
        bounds: Rect,
        area: Rect,
        fill: bool,
        page: Rect,
    ) -> bool {
        let Some(b) = vectorcraft_color::freeform::painted_box(bounds) else { return false };
        let area = area.abs();
        let on_page = self.on_page(s);
        // How many points a unit across and down is, on the page and in the stream being drawn.
        let scales = [on_page, ctm(s)].map(|space| {
            let [a, b, c, d, _, _] = space.as_coeffs();
            (a.hypot(b), c.hypot(d))
        });
        let sizes = |area: Rect| scales.map(|(across, down)| (area.width() * across, area.height() * down));
        let whole = sizes(area);
        if whole.iter().any(|(w, h)| !w.is_finite() || !h.is_finite()) || whole.iter().all(|&(w, h)| w.max(h) <= 1e-9) {
            return false;
        }
        let freeform = g.gradient.kind == GradientKind::Freeform;
        let max = if freeform { MAX_FIELD_PX } else { MAX_GRADIENT_PX };
        let density = self.doc.raster_effects_ppi / 72.0;
        // The limit on pixels is met first where the area is drawn larger.
        let largest = [scales[0].0.max(scales[1].0), scales[0].1.max(scales[1].1)];
        let Some(area) = vectorcraft_color::gradient::image_area(area, page, largest, density, max) else { return false };
        // Cap each space separately so a tile keeps at least its stream resolution on each side.
        let [(page_cols, page_rows), (stream_cols, stream_rows)] = sizes(area).map(|(w, h)| {
            let k = density.min(max / w.max(h));
            let along = |len: f64| (len * k).ceil().clamp(1.0, max) as u16;
            (along(w), along(h))
        });
        let (cols, rows) = (page_cols.max(stream_cols), page_rows.max(stream_rows));
        let spot_image = self.fitting_spot_image(g, b, area, (cols, rows), fill);
        // Whether the image loses a spot ink.
        let spot = spot_image.is_none() && self.warn_spot_image(g);
        if spot_image.is_none() {
            self.count_sweep_image_stops(g, fill);
        }
        if g.gradient.kind == GradientKind::Conic {
            self.warn("conic gradients drawn as pixels (dithered fills, ones mixed around the hue wheel, and Perceptual ones other than spot ink shadings), in a PDF/A file or with more than 97 stops are exported as images");
        } else if g.gradient.kind == GradientKind::Diamond {
            self.warn("diamond gradients drawn as pixels (dithered fills, ones mixed around the hue wheel, and Perceptual ones other than spot ink shadings), with translucent stops or without an extent are exported as images");
        } else if !freeform {
            self.warn("linear and radial gradients drawn as pixels are exported as images");
        }
        let img = spot_image.or_else(|| self.process_image(g, (b, on_page), area, (cols, rows), fill, spot));
        let (Some(img), Some(size)) = (img, Size::from_wh(area.width() as f32, area.height() as f32)) else {
            return false;
        };
        s.push_transform(&xf(Affine::translate(area.origin().to_vec2())));
        s.draw_image(img, size);
        s.pop();
        true
    }

    /// Gradient `g`, placed on `bounds`, over `area` as an image of `cols` × `rows` pixels in process
    /// colors, for [`Self::field_image`]: a CMYK image, or an RGB one of the colors the canvas shows
    /// ([`Self::shown_gradient`]). Outside opacity mask art, a conic gradient that prints spot ink
    /// and needs an image only because a sweep shading cannot hold it uses the stops the canvas
    /// shows for its CMYK pixels when those stops are all CMYK. `on_page` places the space drawn in on
    /// the page. An image that loses a spot ink (`spot`) knocks out where it overprints, with a warning.
    fn process_image(
        &mut self,
        g: &vectorcraft_color::GradientPaint,
        (bounds, on_page): (Rect, Affine),
        area: Rect,
        (cols, rows): (u16, u16),
        fill: bool,
        spot: bool,
    ) -> Option<krilla::image::Image> {
        use vectorcraft_color::cms::Model;
        let shown = self.shown_gradient_paint(g);
        let freeform = g.gradient.kind == GradientKind::Freeform;
        let grays = if freeform && g.has_freeform_points() {
            grays_and_whites(g.freeform_on(bounds).points.iter().map(|p| p.color))
        } else {
            self.stops_are_grays(&shown.gradient, &shown.gradient.drawn_stops())
        };
        let shown = self.ink_gradient(&shown);
        // A plain RGB file holds no spot inks: two of them side by side mix as the canvas shows them.
        let own = if self.plain_rgb { Cow::Borrowed(&*shown) } else { self.ink_gradient(g) };
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        let spot_knocks_out = spot && self.keeps_inks_below();
        let overprints = !spot_knocks_out && self.image_keeps_inks_below();
        // Without its spot inks the image sets every process plate.
        let plates = |colors| if spot_knocks_out { vec![255; 4] } else { colors };
        // Points placed on each drawing mix the stops before they are separated: as they are, or for
        // automatic points of an overprinting gradient, with the ramp in process inks.
        let field = freeform.then(|| {
            let ramp = if overprints && !g.has_freeform_points() {
                self.in_process_inks(Cow::Borrowed(g), &g.gradient.drawn_stops())
            } else {
                Cow::Borrowed(g)
            };
            let mut points = ramp.freeform_on(bounds).into_owned();
            // The canvas draws a pattern's tiles as an image, which can be larger or smaller than they
            // are on the page, and draws an opacity mask's art in screen colors.
            let scale = (self.drawn_space * on_page).determinant().abs().sqrt();
            let cells = points.page_grid(bounds, scale, cmyk_doc && self.image_left_out.is_none());
            for p in &mut points.points {
                p.color = self.ink_color(&p.color);
            }
            let gray_ink = grays && self.gray_ramps_are_ink();
            if overprints && (cmyk_doc || gray_ink || points.points.iter().any(|p| matches!(p.color, Color::Cmyk { .. }))) {
                for p in &mut points.points {
                    if let Some(color) = process_ink_color(p.color) {
                        p.color = color;
                    }
                }
            }
            let colors = plates(image_inks(points.points.iter().map(|p| p.color)));
            (points.model_field(vectorcraft_color::freeform::spread_scale(bounds)).padded(bounds, cells), colors)
        });
        let ramp_inks = |ramp: &vectorcraft_color::GradientPaint, drawn: &[bool]| {
            ramp.ink_pixels(bounds, area, cols, rows, fill).map(|pixels| {
                let colors = ramp.gradient.stops.iter().zip(drawn).filter_map(|(s, draws)| draws.then_some(s.color));
                (pixels, plates(image_inks(colors)))
            })
        };
        let ramp_inks = if freeform {
            None
        } else if !self.prints_spot(&g.gradient) {
            let drawn = own.gradient.drawn_stops();
            let own = if overprints { self.in_process_inks(own, &drawn) } else { own };
            ramp_inks(&own, &drawn)
        } else if g.gradient.kind == GradientKind::Conic && !g.draws_as_pixels(fill) && self.image_left_out.is_none() {
            ramp_inks(&shown, &shown.gradient.drawn_stops())
        } else {
            None
        };
        if spot_knocks_out {
            self.warn_gradient_knocks_out();
        }
        match (&field, ramp_inks) {
            (Some((field, colors)), _) if field.model() == Some(Model::Cmyk) || (cmyk_doc && field.model() == Some(Model::Gray)) => {
                let (mut inks, mut alpha) = (Vec::new(), Vec::new());
                for (color, a) in field.grid(area, cols, rows) {
                    let [c, m, y, k] = color.to_cmyk();
                    inks.extend([q(c), q(m), q(y), q(k)]);
                    alpha.push(q(a));
                }
                self.ink_image(inks, alpha, (cols, rows), (colors, grays))
            }
            (_, Some((pixels, colors))) => {
                let (mut inks, mut alpha) = (Vec::new(), Vec::new());
                for [c, m, y, k, a] in pixels {
                    inks.extend([c, m, y, k]);
                    alpha.push(a);
                }
                self.ink_image(inks, alpha, (cols, rows), (&colors, grays))
            }
            _ => {
                self.warn_gradient_knocks_out();
                self.warn_covered_spots();
                let mut rgba: Vec<u8> = match &field {
                    Some((field, _)) => field.display_grid(area, cols, rows).flat_map(|(c, a)| [q(c[0]), q(c[1]), q(c[2]), q(a)]).collect(),
                    None => shown.pixels(bounds, area, cols, rows, fill, &|c| c.to_rgb()).flatten().collect(),
                };
                let grays = field.as_ref().map_or_else(|| only_grays(&shown.gradient), |(field, _)| field.model() == Some(Model::Gray));
                let gray_levels = self.writes_gray_levels(grays, &mut rgba);
                let pixels = if self.convert && !gray_levels { self.out.pixels() } else { None };
                crate::images::from_rgba_in(rgba, cols.into(), rows.into(), self.interpolate, pixels, self.keeps_neutral_rgb() && !grays)
            }
        }
    }

    /// An image of `cols` × `rows` pixels of CMYK ink amounts `inks` with `alpha`
    /// ([`crate::images::from_inks`]), as the Output settings convert them. Drawn where it overprints
    /// it uses the destination inks put down by its visible pixels and its drawn stop or point
    /// `colors` treated as opaque ([`process_image`]). An inkless image that covers earlier art
    /// sets every plate, with a warning where the inks below should blend with themselves
    /// ([`Self::inkless_blends`]). In PDF/A or when converted to RGB it knocks out, with a warning. One
    /// that covers spot inks sets their plates too ([`Self::covering_image`]). With `grays`, the gradient
    /// has colors of the Gray model only: its black ink stays as it is in another CMYK profile, as that of
    /// a gray fill does.
    fn ink_image(&mut self, inks: Vec<u8>, alpha: Vec<u8>, (cols, rows): (u16, u16), (colors, grays): (&[u8], bool)) -> Option<krilla::image::Image> {
        let (out, interpolate) = (self.out.clone(), self.interpolate);
        let black_alone = grays && inks.as_chunks::<4>().0.iter().zip(&alpha).all(|([c, m, y, _], &a)| a == 0 || [*c, *m, *y] == [0; 3]);
        let convert = if self.convert { out.cmyk_pixels() } else { None };
        let convert = convert.filter(|pixels| !(black_alone && pixels.keeps_inks()));
        let (width, height) = (u32::from(cols), u32::from(rows));
        if !self.image_keeps_inks_below() {
            if convert.is_some_and(|pixels| !pixels.keeps_inks()) || printed_inks(&inks, &alpha).contains(&false) {
                self.warn_gradient_knocks_out();
            }
            if !self.covered_spots().is_empty() {
                // The pixels are converted here only for an image that can name the covered inks.
                if self.calculators && convert.is_none_or(|pixels| pixels.keeps_inks()) {
                    let converted = convert.map(|p| p.convert(&inks).0);
                    if let Some(image) = self.covering_image(converted.as_deref().unwrap_or(&inks), &alpha, (width, height)) {
                        return Some(image);
                    }
                }
                self.warn_covered_spots();
            }
            return crate::images::from_inks(inks, alpha, width, height, interpolate, convert);
        }
        let converted = convert.map(|p| p.convert(&inks).0);
        let samples = converted.as_deref().unwrap_or(&inks);
        let converted_colors = convert.map(|p| p.convert(colors).0);
        let colors = converted_colors.as_deref().unwrap_or(colors);
        let mut used = printed_inks(samples, &alpha);
        for (used, plate) in used.iter_mut().zip(printed_inks(colors, &vec![255; colors.len() / 4])) {
            *used |= plate;
        }
        if used == [true; 4] || (self.inkless_covers && used == [false; 4]) {
            if self.inkless_blends && used == [false; 4] {
                self.warn_gradient_knocks_out();
            }
            return crate::images::from_inks(converted.unwrap_or(inks), alpha, width, height, interpolate, None);
        }
        process_image(samples, used, alpha, (width, height), interpolate)
    }

    /// An image of the CMYK ink amounts `inks` with `alpha` that also sets the plates of the spot inks it covers
    /// ([`Self::covered_spots`]), at 0%. `None` where it covers none, in PDF/A, and past the size
    /// [`tinted_color_len`] allows.
    fn covering_image(&mut self, inks: &[u8], alpha: &[u8], (width, height): (u32, u32)) -> Option<krilla::image::Image> {
        let (covered, left_out) = self.covered_spots_beside(&[], Process::ALL.len());
        if covered.is_empty() || !self.calculators {
            return None;
        }
        let len = tinted_color_len(Process::ALL.len() + covered.len() + 1, alpha.len())?;
        let spots = self.spot_colorants(&covered);
        let none = vec![0; spots.len()];
        let space = DeviceNSpace::new(Process::ALL.map(Colorant::Process).into_iter().chain(spots))?;
        let mut tints = Vec::with_capacity(len);
        for pixel in inks.as_chunks::<4>().0 {
            tints.extend_from_slice(pixel);
            tints.extend_from_slice(&none);
        }
        let image = tints_image(space, tints, alpha.to_vec(), (width, height), self.interpolate)?;
        self.warn_gradient_knocks_out();
        if left_out {
            self.warn(COVERED_SPOTS_SHOW);
        }
        Some(image)
    }

    /// [`grays_and_whites`] for the `drawn` stops of `g`. A stop linked to a spot swatch that prints none of
    /// it ([`Self::printed_spot`]) adds no ink, whatever color it stores.
    fn stops_are_grays(&self, g: &vectorcraft_color::Gradient, drawn: &[bool]) -> bool {
        let spot = |s: &vectorcraft_color::GradientStop| s.swatch.as_deref().is_some_and(|name| self.doc.swatch(name).is_some_and(|w| w.spot));
        let inked = |s: &vectorcraft_color::GradientStop| !spot(s) || self.printed_spot(s, true).is_some();
        grays_and_whites(g.stops.iter().zip(drawn).filter(|&(s, &draws)| draws && inked(s)).map(|(s, _)| s.color))
    }

    /// In a CMYK document, a ramp with a drawn CMYK stop, or one of grays that are written in ink
    /// ([`Self::gray_ramps_are_ink`]), gray uses black ink alone, and paper white and undrawn stops use
    /// zero ink. Drawn stops that print a spot keep their colors.
    fn in_process_inks<'g>(&self, mut g: Cow<'g, vectorcraft_color::GradientPaint>, drawn: &[bool]) -> Cow<'g, vectorcraft_color::GradientPaint> {
        let inks = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk
            || g.gradient.stops.iter().zip(drawn).any(|(s, &draws)| draws && matches!(s.color, Color::Cmyk { .. }))
            || (self.gray_ramps_are_ink() && self.stops_are_grays(&g.gradient, drawn));
        if !inks {
            return g;
        }
        for (i, &draws) in drawn.iter().enumerate() {
            let stop = &g.gradient.stops[i];
            if self.printed_spot(stop, draws).is_some() {
                continue;
            }
            let color = if !draws || stop.swatch.as_deref().is_some_and(|name| self.doc.swatch(name).is_some_and(|w| w.spot)) {
                Some(Color::cmyk(0.0, 0.0, 0.0, 0.0))
            } else {
                process_ink_color(stop.color)
            };
            if let Some(color) = color.filter(|color| *color != stop.color) {
                g.to_mut().gradient.stops[i].color = color;
            }
        }
        g
    }
}

/// Gives every channel of `rgba`, the pixels of a gradient between grays, the dither noise of the first. The
/// noise differs in each, which would make an image of grays an RGB one, whose pixels print in four inks.
fn share_noise(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        (px[1], px[2]) = (px[0], px[0]);
    }
}

/// Are all the stops of `g` that draw something colors of the Gray model?
fn only_grays(g: &vectorcraft_color::Gradient) -> bool {
    g.stops.iter().zip(g.drawn_stops()).all(|(s, draws)| !draws || matches!(s.color, Color::Gray { .. }))
}

/// Are `colors` of the Gray model, except exact whites in RGB or Lab beside them?
fn grays_and_whites(colors: impl IntoIterator<Item = Color>) -> bool {
    let mut gray = false;
    let all = colors.into_iter().all(|c| match c {
        Color::Gray { .. } => {
            gray = true;
            true
        }
        Color::Rgb { .. } | Color::Lab { .. } => vectorcraft_doc::overprint::is_white(&Paint::solid(c)),
        Color::Cmyk { .. } => false,
    });
    all && gray
}

/// The quantized inks of a raster gradient's CMYK or gray colors, with a byte for each plate.
fn image_inks(colors: impl IntoIterator<Item = Color>) -> Vec<u8> {
    // These bytes select plates. Even the smallest positive ink keeps its plate.
    let plate = |ink| q(ink).max(u8::from(ink > 0.0));
    colors
        .into_iter()
        .filter_map(|color| match color {
            Color::Cmyk { c, m, y, k } => Some([c, m, y, k].map(plate)),
            Color::Gray { k } => Some([0, 0, 0, plate(k)]),
            Color::Rgb { .. } | Color::Lab { .. } => None,
        })
        .flatten()
        .collect()
}

/// Gray as black ink alone, or exact RGB or Lab white as zero process ink.
fn process_ink_color(color: Color) -> Option<Color> {
    match color {
        Color::Gray { k } => Some(Color::cmyk(0.0, 0.0, 0.0, k)),
        Color::Rgb { .. } | Color::Lab { .. } if vectorcraft_doc::overprint::is_white(&Paint::solid(color)) => Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)),
        _ => None,
    }
}

/// The frame a shading of `kind` placed by `geom` is written in and what it spans there, which must
/// both be [`writable`]; `None` for the kinds that aren't one shading.
fn shading_reach(kind: GradientKind, geom: &vectorcraft_color::GradientGeom) -> Option<(Affine, Rect)> {
    match kind {
        GradientKind::Linear => Some((Affine::IDENTITY, Rect::from_points(geom.start, geom.end))),
        GradientKind::Radial => {
            let t = geom.radial_squash();
            let across = 2.0 * f64::from(geom.length().max(1e-6) as f32);
            Some((t, Rect::from_center_size(geom.start, (across, across)).union_pt(t.inverse() * geom.focal_point())))
        }
        GradientKind::Conic => Some((geom.conic_frame(), Rect::new(-1.0, -1.0, 1.0, 1.0))),
        GradientKind::Freeform | GradientKind::Diamond | GradientKind::Contour => None,
    }
}

/// `g` written as `padded` gives it: its stops repeated, placed there.
fn padded_paint(g: &vectorcraft_color::GradientPaint, padded: vectorcraft_color::gradient::Padded) -> Paint {
    let geom = padded.geom;
    Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient: padded.gradient, geom: Some(geom), angle: geom.angle_deg(), ..g.clone() }))
}

/// No ink on any process plate.
pub(super) const NO_INK: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };

/// Gradient `g` in one color ([`NO_INK`]) with the opacities it has, for a mask of them. It has no dither,
/// which changes colors alone.
pub(super) fn opacities(g: &vectorcraft_color::GradientPaint) -> vectorcraft_color::GradientPaint {
    let mut fade = g.clone();
    fade.gradient.dither = false;
    for stop in &mut fade.gradient.stops {
        *stop = vectorcraft_color::GradientStop {
            opacity: stop.opacity,
            midpoint: stop.midpoint,
            ..vectorcraft_color::GradientStop::new(stop.offset, NO_INK)
        };
    }
    for point in fade.freeform.iter_mut().flat_map(|f| &mut f.points) {
        point.color = NO_INK;
    }
    fade
}

/// Is `c` paper white: no ink in CMYK or gray, white in RGB or Lab?
fn paper(c: &Color) -> bool {
    match *c {
        Color::Cmyk { c, m, y, k } => c <= 0.0 && m <= 0.0 && y <= 0.0 && k <= 0.0,
        Color::Gray { k } => k <= 0.0,
        _ => c.to_rgba8(1.0)[..3] == [255; 3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each object of a tile is drawn about a point near it, whatever else the tile holds, so one
    /// left near the origin doesn't keep a far one at coordinates an `f32` rounds.
    #[test]
    fn far_objects_in_a_tile_are_drawn_near_zero_beside_a_near_one() {
        use vectorcraft_doc::{Appearance, Node, NodeId, PatternDef};
        let square = |x: f64| {
            let r = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0));
            std::sync::Arc::new(Node::path(NodeId(0), r, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let mut def = PatternDef::new("Tile", vec![square(3.0), square(1e7), square(-1e7), square(5.0)]);
        def.tile = Rect::new(0.0, 0.0, 30.0, 20.0);
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let symbols = &doc.symbol_boxes();
        let run = |run: &TileRun| (run.origin.x, run.art.iter().filter_map(|(n, _)| n.visual_bounds_with(symbols).map(|b| b.x0)).collect::<Vec<_>>());
        let runs: Vec<_> = tile_art(&def, symbols).iter().map(run).collect();
        assert_eq!(runs, [(0.0, vec![3.0]), (1e7, vec![0.0]), (-1e7 + 20.0, vec![-20.0]), (0.0, vec![5.0])]);
        // Each is small about its own point, however far apart they are.
        assert!(def.art.iter().all(|n| !may_move_object(&def, n, tile_origin(def.tile, n, symbols), false, symbols)));
    }

    /// An object too thin for the steps an `f32` has where it lies is drawn about its own edge on
    /// that axis, so a pattern that enlarges it shows it whole. A thicker one keeps its coordinates.
    #[test]
    fn a_thin_object_in_a_tile_is_drawn_about_its_edge() {
        use vectorcraft_doc::{Appearance, Node, NodeId};
        for (width, height, origin) in
            [(0.001, 0.001, (1e3, 1e3)), (0.001, 1000.0, (1e3, 0.0)), (1000.0, 0.001, (0.0, 1e3)), (20.0, 20.0, (0.0, 0.0))]
        {
            let r = Rect::new(1e3, 1e3, 1e3 + width, 1e3 + height);
            let n = Node::path(NodeId(0), craft_geom::shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let doc = vectorcraft_doc::Document::new(10.0, 10.0);
            assert_eq!(tile_origin(r, &n, &doc.symbol_boxes()), Vec2::from(origin), "{width} x {height} pt");
        }
    }

    /// The box an object of a tile is written with takes in the art of its opacity mask and the
    /// members it clips, and nothing that is not written: a turned-off mask with a clipped member in
    /// its art, a hidden member's mask, and the mask of a compound path's member.
    #[test]
    fn the_written_box_takes_in_only_the_hidden_art_that_is_written() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind, OpacityMask};
        let square = |side: f64| {
            let r = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Node::path(NodeId(0), r, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let masked = |art: Node, disabled: bool| {
            let mut n = square(20.0);
            n.extras_mut().mask = Some(Box::new(OpacityMask { disabled, ..OpacityMask::new(art, true) }));
            n
        };
        let clipped = || Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(square(20.0)), Arc::new(square(1e6))], clip: true });
        let with_member = |visible: bool| {
            let mut member = masked(square(1e6), false);
            member.visible = visible;
            Node::group(NodeId(0), vec![Arc::new(square(20.0)), Arc::new(member)])
        };
        let mut compound = with_member(true);
        if let NodeKind::Group { children, .. } = &mut compound.kind {
            let children = std::mem::take(children);
            compound = Node::new(NodeId(0), NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero });
        }
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        for (name, n, far) in [
            ("mask", masked(square(1e6), false), true),
            ("clipped member", clipped(), true),
            ("clipped member in a mask", masked(clipped(), false), true),
            ("mask of a member", with_member(true), true),
            ("turned-off mask", masked(clipped(), true), false),
            ("mask of a hidden member", with_member(false), false),
            ("mask of a compound path's member", compound, false),
        ] {
            assert_eq!(written_box(&n, &doc.symbol_boxes()).x1 > 1e6, far, "{name}");
        }
    }

    /// A far placement is moved by the whole periods that bring it nearest 0: none for a period
    /// longer than the way there.
    #[test]
    fn a_far_placement_is_moved_by_whole_periods() {
        for (x, period, near) in [(1025.0, 1e9, 1025.0), (1025.0, 20.0, 5.0), (-1e8, 7.0, -2.0), (1000.0, 20.0, 1000.0)] {
            let at = Affine::translate((x, 0.0));
            assert_eq!(near_placement(at, (period, 20.0), |_| true), Affine::translate((near, 0.0)), "{x} by {period}");
        }
        // The nearest whole periods of this slanted placement end 41,025 pt away.
        let slanted = Affine::new([1000.0, 0.0, 1000.0, 1.0, 1025.5, 1025.5]);
        assert_eq!(near_placement(slanted, (80.0, 100.0), |_| true), slanted);
    }

    /// One period nearer than x = 100,000 is -60,000.5, a fraction that PDF 1.4 cannot hold. A
    /// placement that is one already is moved nearer, as every one is in a file without that limit. A
    /// fraction too small for the `f32` that is written does not count.
    #[test]
    fn a_placement_pdf_1_4_holds_is_not_moved_to_one_it_cannot_hold() {
        let wide = |x: f64| Affine::translate((x, 0.0)) * Affine::scale_non_uniform(1.5, 1.0);
        let in_pdf14 = |at: Affine| held_in_pdf14(at.translation().x);
        for (x, near) in [(100_000.0, 100_000.0), (100_000.000_1, 100_000.000_1), (100_000.25, -60_000.25)] {
            assert_eq!(near_placement(wide(x), (106_667.0, 20.0), in_pdf14), wide(near), "{x}");
        }
        assert_eq!(near_placement(wide(100_000.0), (106_667.0, 20.0), |_| true), wide(-60_000.5));
        // Past 2^23 an `f32` holds no fraction, so this number is written as a whole one.
        assert!(held_in_pdf14(100_000_000.3) && held_in_pdf14(32_767.000_1) && held_in_pdf14(-32_000.5));
        assert!(!held_in_pdf14(-60_000.499_9) && !held_in_pdf14(32_767.25));
    }

    /// An object that reaches from the origin to a far tile is drawn about the tile's corner, so the
    /// part of it in the tile keeps its place, unless its other end would then be too far away to
    /// write.
    #[test]
    fn an_object_from_the_origin_to_a_far_tile_is_drawn_about_the_tile() {
        use vectorcraft_doc::{Appearance, Node, NodeId};
        for (x0, x1, x, origin) in [(0.0, 1e7 + 5.5, 1e7, 1e7), (0.0, 1e7 + 5.5, 50.0, 0.0), (-9e8, 9e8, 8e8, 0.0), (0.0, 2e9, 2e9, 2e9)] {
            let r = craft_geom::shapes::rectangle(Rect::new(x0, 0.0, x1, 20.0));
            let n = Node::path(NodeId(0), r, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let (tile, doc) = (Rect::new(x, 0.0, x + 20.0, 20.0), vectorcraft_doc::Document::new(10.0, 10.0));
            assert_eq!(tile_origin(tile, &n, &doc.symbol_boxes()), Vec2::new(origin, 0.0), "tile at {x}");
        }
    }

    #[test]
    fn stops_between_cmyk_colors_hold_their_mixed_inks() {
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let out = ink_mixed_stops(vec![(0.0, cyan, 1.0), (0.5, yellow, 0.5), (1.0, yellow, 1.0)], GradientKind::Linear);
        let offsets: Vec<f32> = out.iter().map(|s| s.0).collect();
        assert_eq!(offsets, [0.0, 0.0625, 0.125, 0.1875, 0.25, 0.3125, 0.375, 0.4375, 0.5, 1.0], "nothing between two stops of one color");
        assert_eq!(out[INK_STEPS / 2], (0.25, Color::cmyk(0.5, 0.0, 0.5, 0.0), 0.75));
        // Colors that aren't both CMYK, and stops at one offset, get none.
        for stops in [
            vec![(0.0, cyan, 1.0), (1.0, Color::rgb(1.0, 0.0, 0.0), 1.0)],
            vec![(0.0, Color::gray(0.2), 1.0), (1.0, yellow, 1.0)],
            vec![(0.5, cyan, 1.0), (0.5, yellow, 1.0)],
            vec![(0.0, cyan, 1.0)],
            vec![],
        ] {
            assert_eq!(ink_mixed_stops(stops.clone(), GradientKind::Radial), stops);
        }
        // Many stops get fewer in between, or none: a conic gradient has a stop limit.
        for n in [2, 20, 60, MAX_SWEEP_STOPS] {
            let many: Vec<_> = (0..n).map(|i| (i as f32 / (n - 1) as f32, if i % 2 == 0 { cyan } else { yellow }, 1.0)).collect();
            let out = ink_mixed_stops(many, GradientKind::Conic);
            assert!((n..=MAX_SWEEP_STOPS).contains(&out.len()), "{n}: {}", out.len());
        }
    }

    /// The runs of a repeating gradient that loses its spot inks (in PDF/A) each have the stops the
    /// canvas shows between two inks, without swatch links. One that keeps its inks repeats its own
    /// stops.
    #[test]
    fn a_repeating_gradient_without_its_spot_inks_repeats_the_shown_stops() {
        use craft_geom::Point;
        use vectorcraft_color::{Gradient, GradientGeom, GradientSpread, GradientStop, Swatch};
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        let mut stops = vec![];
        for (offset, name, color) in [(0.0, "Gold", Color::cmyk(0.0, 0.2, 0.8, 0.1)), (1.0, "Leaf", Color::cmyk(1.0, 0.0, 1.0, 0.0))] {
            doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
            stops.push(GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) });
        }
        let g = Gradient { spread: GradientSpread::Repeat, repeats: 2, ..Gradient::new(GradientKind::Linear, stops) };
        let geom = GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(100.0, 0.0), aspect: 1.0, focal: None };
        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        let own = g.padded_over(&geom, area).unwrap();
        let one_run = vectorcraft_doc::inks::shown_gradient(&doc, &g).unwrap().stops.len();
        assert!(own.runs > 1 && one_run > 2, "{} runs of {one_run} stops", own.runs);

        let settings = crate::PdfSettings::default();
        assert_eq!(Exporter::new(&doc, &settings).repeated(&g, &geom, area, area), Some(own.clone()));
        let settings = crate::PdfSettings { standard: crate::Standard::PdfA2b, ..Default::default() };
        let shown = Exporter::new(&doc, &settings).repeated(&g, &geom, area, area).unwrap();
        assert_eq!((shown.runs, shown.gradient.stops.len()), (own.runs, own.runs * one_run));
        let linked: Vec<_> = shown.gradient.stops.iter().filter(|s| s.swatch.is_some()).collect();
        assert!(linked.is_empty(), "{linked:?}");
    }

    /// Stops past what a sweep shading holds lose the ones nearest the line between the others, and
    /// the ends and a corner stay. Other shadings hold them all.
    #[test]
    fn a_conic_gradient_keeps_the_stops_that_shape_it() {
        let ink = |c: f32| Color::cmyk(c, 0.0, 0.0, 0.0);
        // Up to full cyan at stop 40 and back down.
        let amount = |i: usize| if i <= 40 { i as f32 / 40.0 } else { (200 - i) as f32 / 160.0 };
        let stops: Vec<_> = (0..=200).map(|i| (i as f32 / 200.0, ink(amount(i)), 1.0)).collect();
        assert_eq!(fitted_stops(stops.clone(), GradientKind::Radial), stops);
        let fitted = fitted_stops(stops.clone(), GradientKind::Conic);
        assert_eq!(fitted.len(), MAX_SWEEP_STOPS);
        assert_eq!((fitted[0], fitted[MAX_SWEEP_STOPS - 1]), (stops[0], stops[200]));
        assert!(fitted.contains(&stops[40]), "the corner: {fitted:?}");
    }

    /// Where the colors of a print job are made in the document's inks and then converted to RGB, a CMYK stop beside a
    /// spot ink counts as kept in its inks, an RGB one as separated, and a gray one, which is black ink, as neither.
    #[test]
    fn only_cmyk_stops_count_as_kept_beside_a_spot_ink() {
        use vectorcraft_color::{Gradient, GradientStop};
        let doc = vectorcraft_doc::Document::new(100.0, 100.0);
        let output = crate::OutputSettings {
            conversion: crate::ColorConversion::Destination,
            destination: vectorcraft_color::cms::SRGB.into(),
            ..Default::default()
        };
        let settings = crate::PdfSettings { output, ..Default::default() };
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.out = std::sync::Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
        exporter.ink_colors = true;
        for (case, color, want) in [
            ("gray", Color::gray(0.5), (false, false)),
            ("CMYK", Color::cmyk(0.6, 0.0, 0.0, 0.0), (true, false)),
            ("RGB", Color::rgb(0.2, 0.7, 0.4), (false, true)),
        ] {
            assert!(matches!(exporter.output_color(&color), Color::Rgb { .. }), "{case} is converted");
            let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, color)]);
            let Ok((_, written)) = exporter.stop_process_inks(&gradient, &[true], true) else { panic!("{case} has no inks") };
            assert_eq!((written.kept, written.separated), want, "{case}");
        }
    }

    /// The average color that stands in for a gradient without a shading sets the plates of the spot inks it
    /// covers only in a DeviceN space, which an RGB color and a PDF/A file have none of. Without one the inks
    /// print through it, with a warning.
    #[test]
    fn an_average_color_that_can_not_name_the_covered_inks_gives_a_warning() {
        use vectorcraft_color::{Gradient, GradientStop, Swatch};
        let (red, cyan) = (Color::rgb(1.0, 0.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let (rgb, cmyk) = (vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk);
        let (plain, pdf_a) = (crate::Standard::default(), crate::Standard::PdfA2b);
        for (case, mode, standard, color, warns) in
            [("RGB", rgb, plain, red, true), ("RGB in a CMYK document", cmyk, plain, red, false), ("PDF/A", cmyk, pdf_a, cyan, true)]
        {
            let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
            doc.color_mode = mode;
            doc.swatches.push(Swatch { name: "Under".into(), paint: Paint::solid(cyan), global: true, spot: true });
            let settings = crate::PdfSettings { standard, ..Default::default() };
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.overprint = true;
            exporter.cover_spots(Some(["Under".to_owned()].into()));
            let mut pdf = krilla::Document::new();
            let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let surface = Surface::page(page.surface(), 100.0);
            let gradient = Gradient::new(GradientKind::Diamond, vec![GradientStop::new(0.0, color), GradientStop::new(1.0, color)]);
            let fill = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(gradient)));
            assert!(exporter.paint(&surface, &fill, Rect::new(0.0, 0.0, 100.0, 100.0)).is_some(), "{case}");
            surface.finish();
            page.finish();
            assert_eq!(exporter.warnings.iter().any(|w| w == COVERED_SPOTS_SHOW), warns, "{case}: {:?}", exporter.warnings);
        }
    }

    /// Under a working RGB space other than sRGB, the color that stands in for a gradient shows as
    /// the average of the colors its stops show.
    #[test]
    fn an_average_color_shows_the_average_of_its_stops_under_a_wide_working_space() {
        use vectorcraft_color::{Gradient, GradientStop, cms};
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let (a, b) = (Color::rgb(0.5, 0.3, 0.4), Color::lab(70.0, -20.0, 30.0));
            let (shown, other) = (a.to_rgb(), b.to_rgb());
            let want = [0, 1, 2].map(|i| (shown[i] + other[i]) / 2.0);
            let got = average_color(&Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)])).to_rgb();
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1.0 / 255.0), "{got:?}, not {want:?}");
        });
    }
}
