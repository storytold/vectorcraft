use std::borrow::Cow;

use krilla::color::device_n::{Colorant, DeviceNSpace, Process};
use vectorcraft_color::gradient::{InkRamp, MAX_INK_IMAGE_STOPS, MAX_INK_TINTS};
use vectorcraft_effects::contour::ContourRaster;

use super::entry::MAX_PDF14_REAL;
use super::exporter::{MAX_COORD, MAX_FIELD_PX, MAX_GRADIENT_PX, blend, color, ctm, in_range, norm, q, to_path, writable, xf};
use super::images::{tinted_color_len, tints_image};
use super::nodes::PaintOverprint;
use super::tile_inks::TileInks;
use super::{
    Affine, BlendMode, Color, Exporter, GradientKind, LinearGradient, Paint, RadialGradient, Rect, SepColor, SeparationColorant, SeparationSpace,
    Shape, Size, SpreadMethod, Stop, Surface, SweepGradient, SymbolBoxes, Vec2, cmyk, krilla, rgb,
};

/// The overprint state a tiling pattern cell sets before drawing.
pub(super) enum CellOverprint {
    Inherit,
    KnockOut,
    Overprint(TileInks),
}

/// Most stops a conic gradient's sweep shading holds. The calculator function nests its stop
/// tests, and viewers limit the nesting depth. Longer curves use an image ([`Exporter::area_paint`]).
pub(super) const MAX_SWEEP_STOPS: usize = 97;

/// A gradient's stops in the inks it prints: the offset, the ink's or inks' tints as a `C`, and
/// the opacity.
type InkStops<C> = Vec<(f32, C, f32)>;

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
    /// Is a stop in RGB or Lab written in its CMYK amounts?
    separated: bool,
}

/// Why a gradient's inks can't be written in a DeviceN space.
enum DeviceNRejection {
    /// The file keeps the colors shown, or is PDF/A.
    Output,
    /// A spot swatch has no solid color.
    MissingColor,
    /// The inks can't share a space.
    IncompatibleInks,
}

impl DeviceNRejection {
    /// The warning for it, in a file with calculator functions or without (`calculators`).
    fn warning(&self, calculators: bool) -> Option<&'static str> {
        match self {
            Self::Output if calculators => Some(
                "gradients and gradient meshes mixing a spot color with colors written in RGB or Lab, or with a spot color named for a \
                 process ink, lose the spot ink in opacity masks, along or across strokes, and in composite print jobs",
            ),
            Self::Output => {
                Some("gradients and gradient meshes mixing a spot color with other colors are exported without the spot ink in PDF/A files")
            }
            Self::MissingColor => None,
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
}

pub(super) fn clear_contour(g: &vectorcraft_color::GradientPaint, opacity: f32) -> bool {
    opacity <= 0.0 || g.has_only_transparent_stops()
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
        color(&c)
    }

    /// Color `c` as [`Self::col`] writes it, before it becomes the PDF writer's color.
    pub(super) fn page_color(&mut self, c: &Color) -> Color {
        if self.rich_black
            && let Color::Cmyk { c, m, y, k } = self.ink_color(c)
            && c <= 0.0
            && m <= 0.0
            && y <= 0.0
            && k >= 1.0
        {
            return Color::rgb(0.0, 0.0, 0.0);
        }
        self.pixel_color(c)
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
    /// of a CMYK document.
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

    /// [`Self::written_color`] without counting it.
    fn output_color(&self, c: &Color) -> Color {
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        self.out.color(&self.ink_color(c), self.intent, cmyk_doc, self.convert)
    }

    /// The Separation color space of spot swatch `name`. Its alternate is the RGB color of an ink
    /// with an RGB alternate ([`ColorOut::rgb_alternate`](crate::output::ColorOut::rgb_alternate)),
    /// else its CMYK equivalent (a Lab spot color also gets a Lab one, [`crate::lab_spot`], unless
    /// the Spot Colors options use CMYK values); `None` when `name` isn't a spot color.
    fn separation(&mut self, name: &str) -> Option<SeparationSpace> {
        let (ink, full) = self.spot_ink(name)?;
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
        if let Color::Lab { l, a, b } = color
            && !self.lab_spots.iter().any(|(n, _)| n.as_str() == ink)
        {
            self.lab_spots.push((ink.to_owned(), vectorcraft_color::cms::Lab::new(l, a, b)));
        }
        // An ink named as a process plate prints on it, and process art uses that name too.
        let process = vectorcraft_color::cms::PROCESS_PLATES.contains(&ink);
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
    /// `All Spot 2`, `All Spot 3`, … past the names of the document's spot swatches.
    fn colorant_name(&self, name: &str) -> String {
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
            None => self.col(c),
        }
    }

    /// The colors of the points of a gradient mesh that prints spot inks, as [`Self::spot_stops`]
    /// writes the stops of a gradient: tints of one ink, or with other inks in a DeviceN space. A
    /// mesh of Registration tints and paper white is written on every plate, and one that mixes
    /// Registration with other colors as a gradient with a Registration stop is
    /// ([`Self::keeps_registration`]). `None` when no point prints a spot ink, and, with a warning, when
    /// the points can't share such a space: their colors are then written as they show.
    pub(super) fn mesh_spots(&mut self, m: &vectorcraft_doc::live::GradientMesh) -> Option<Vec<krilla::color::Color>> {
        use vectorcraft_color::{Gradient, GradientStop, swatch::REGISTRATION};
        if self.plain_rgb || m.points.iter().all(|p| p.swatch.is_none()) {
            return None;
        }
        // Paper white points print 0% of Registration.
        let registration = |p: &vectorcraft_doc::live::MeshPoint| match &p.swatch {
            Some(name) => (name == REGISTRATION).then_some(p.tint),
            None => paper(&p.color).then_some(0.0),
        };
        if let Some(tints) = m.points.iter().map(registration).collect::<Option<Vec<f32>>>() {
            return Some(tints.into_iter().map(|t| self.solid(&Color::BLACK, Some(REGISTRATION), t)).collect());
        }
        // One stop per point, apart so every stop draws. The default midpoint (0.5)
        // adds no intermediate stops, keeping output colors aligned with mesh vertices.
        let stops = m
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| GradientStop { swatch: p.swatch.clone(), tint: p.tint, ..GradientStop::new(i as f32, p.color) })
            .collect();
        let stops = self.spot_stops(&Gradient { stops, ..Default::default() })?;
        Some(stops.into_iter().map(|(_, color, _)| color).collect())
    }

    /// The stops of a gradient whose every stop is a tint of one spot ink (or paper white, 0% of
    /// it) as tints of that ink ([`Self::one_ink_stops`]), a Separation shading. An ink named for a
    /// process plate is written as that process ink, so it shows as [`Self::spot_image`] and
    /// [`Self::device_n_inks`] write it, except in PDF/A and where the file keeps the colors shown
    /// ([`Self::shown_colors`]). A gradient that mixes a spot ink with other colors, or whose
    /// Registration stops print on spot plates ([`Self::keeps_registration`]), gets
    /// [`Self::device_n_stops`]. `None` for gradients without an ink that prints on a spot plate
    /// ([`Self::printed_spot`]).
    fn spot_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<InkStops<krilla::color::Color>> {
        if let Some((ink, stops)) = self.one_ink_stops(g, MAX_INK_TINTS) {
            if let Some(plate) = process_ink(ink)
                && self.calculators
                && !self.shown_colors
            {
                // Without a solid color, the swatch is no ink.
                self.spot_ink(ink)?;
                let space = DeviceNSpace::new([Colorant::Process(plate)])?;
                let shade = |t| krilla::color::device_n::Color::new_f32(vec![t], space.clone()).map(krilla::color::Color::from);
                return stops.into_iter().map(|(o, t, a)| Some((o, shade(t)?, a))).collect();
            }
            let space = self.separation(ink)?;
            return Some(stops.into_iter().map(|(o, t, a)| (o, SepColor::new_f32(t, space.clone()).into(), a)).collect());
        }
        let every_plate = self.keeps_registration(g);
        let stops = if every_plate || self.prints_spot(g) { self.device_n_stops(g, every_plate) } else { None };
        if !every_plate || stops.is_none() {
            self.warn_registration(g);
        }
        stops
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
    /// those stops as tints of it, with midpoints as explicit stops (the tint and opacity there are
    /// halfway). A Perceptual gradient gets the stops on its curve, of at most `most`, with the
    /// tints whose lightness is the curve's there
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
        let mut out = vec![];
        for (i, s) in g.stops.iter().enumerate() {
            out.push((s.offset, tints[i], s.opacity));
            if let Some(n) = g.stops.get(i + 1)
                && (s.midpoint - 0.5).abs() > 1e-3
            {
                out.push((s.half_mix_offset(n), (tints[i] + tints[i + 1]) / 2.0, (s.opacity + n.opacity) / 2.0));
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

    /// The stops of a gradient that mixes spot inks with process colors or with each other, in
    /// a DeviceN space of the process inks the stops use (in CMYK order) and the spot inks (in
    /// the order the stops name them): that space, and the stops, each with what `make` makes of a
    /// tint for each ink. Midpoints are explicit stops (the tints and opacity there are halfway);
    /// a Perceptual gradient gets the stops on its curve, of at most `most`
    /// ([`vectorcraft_color::Gradient::ink_mixes`]). Paper white adds no ink; a spot stop with
    /// process plates ([`vectorcraft_color::GradientStop::plates`]) prints them too. A spot ink
    /// named for a process plate ([`process_ink`]) is that process ink, its tint layered over the
    /// stop's amount of it ([`vectorcraft_doc::inks::stop_inks`]). A Registration stop prints its tint
    /// in every ink of the space, which also has the document's other spot inks while they fit
    /// ([`Self::keeps_registration`]). An RGB or Lab stop is separated into the process inks, with a
    /// warning unless the Output settings write it in CMYK, and a CMYK stop keeps its inks where they
    /// convert it to RGB.
    /// Only the stops that color something that draws
    /// ([`vectorcraft_color::Gradient::drawn_stops`]) name inks: the others are written with no
    /// ink. `None`, with a warning, in a PDF/A file, for a stop written in RGB or Lab where the
    /// file keeps the colors shown ([`Self::device_n_keeps`]), or when the spot inks can't share a
    /// DeviceN space; the gradient is then written in the colors that the canvas shows
    /// ([`Self::shown_gradient`]).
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
        if matches!(layout, Ok(_) | Err(DeviceNRejection::IncompatibleInks)) {
            for (s, d) in g.stops.iter().zip(g.drawn_stops()) {
                if d && spot_of(self.doc, s).is_none() && !self.paper_stop(s) && !self.fills_every_plate(s) {
                    self.count_rgb(&s.color);
                }
            }
        }
        let DeviceNLayout { space, drawn, process, inks, separated } = match layout {
            Ok(layout) => layout,
            Err(reason) => {
                if let Some(warning) = reason.warning(self.calculators) {
                    self.warn(warning);
                }
                return None;
            }
        };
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
            let mut stops = vec![];
            for (i, s) in g.stops.iter().enumerate() {
                stops.push((s.offset, make(coverage(i), &space)?, s.opacity));
                if let Some(n) = g.stops.get(i + 1)
                    && (s.midpoint - 0.5).abs() > 1e-3
                {
                    let at = s.half_mix_offset(n);
                    let half = coverage(i).into_iter().zip(coverage(i + 1)).map(|(a, b)| (a + b) / 2.0).collect();
                    stops.push((at, make(half, &space)?, (s.opacity + n.opacity) / 2.0));
                }
            }
            stops
        };
        if separated {
            self.warn("RGB and Lab colors in gradients and gradient meshes with a spot color are written in CMYK, so the spot ink keeps its plate");
        }
        Some((space, stops))
    }

    /// Builds the DeviceN space and process amounts without recording alternates or warnings.
    /// Collects each spot colorant as it is accepted so the writer can record its alternate.
    fn device_n_layout(
        &self,
        g: &vectorcraft_color::Gradient,
        spots: &mut Vec<SpotColorant>,
        every_plate: bool,
    ) -> Result<DeviceNLayout, DeviceNRejection> {
        if !self.device_n_keeps(g) {
            return Err(DeviceNRejection::Output);
        }
        let doc = self.doc;
        let drawn = g.drawn_stops();
        for (s, &d) in g.stops.iter().zip(&drawn) {
            let Some(n) = self.printed_spot(s, d) else {
                continue;
            };
            let process = process_ink(n).is_some();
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
        let cms = vectorcraft_color::cms::active();
        let mut separated = false;
        let mut inks: Vec<[f32; 4]> = Vec::with_capacity(g.stops.len());
        for (s, &d) in g.stops.iter().zip(&drawn) {
            let mut v = [0.0; 4];
            match spot_of(doc, s) {
                _ if !d => {}
                _ if self.fills_every_plate(s) => v = [s.tint; 4],
                // Not at a tint of 0 without plates: a swatch without a solid color would add its
                // stored color's inks.
                Some(n) if process_ink(n).is_some() && self.printed_spot(s, d).is_some() => {
                    v = vectorcraft_doc::inks::stop_inks(doc, &cms, &s.color, Some((n, s.tint)), s.plates, self.intent).cmyk;
                }
                Some(_) => {
                    if let Some(p) = s.plates {
                        v = p;
                    }
                }
                None if self.paper_stop(s) => {}
                None => match self.output_color(&s.color) {
                    Color::Cmyk { c, m, y, k } => v = [c, m, y, k],
                    Color::Gray { k } => v[3] = k,
                    // The stop's own color, so a CMYK one that is converted to RGB elsewhere keeps
                    // its inks.
                    Color::Rgb { .. } | Color::Lab { .. } => {
                        separated |= matches!(s.color, Color::Rgb { .. } | Color::Lab { .. });
                        v = self.out.cmyk(&s.color, self.intent);
                    }
                },
            }
            // An amount that isn't a finite number prints no ink.
            inks.push(v.map(clamp_tint));
        }
        let process: Vec<usize> = (0..4).filter(|&i| inks.iter().any(|v| v[i] > 0.0)).collect();
        if process.len() + spots.len() > self.most_colorants {
            return Err(DeviceNRejection::IncompatibleInks);
        }
        let colorants = process.iter().map(|&i| Colorant::Process(Process::ALL[i])).chain(spots.iter().map(|spot| {
            let [c, m, y, k] = self.out.cmyk(&spot.color, self.intent);
            Colorant::Spot { name: spot.name.clone(), alternate: cmyk::Color::new_f32(c, m, y, k) }
        }));
        let space = DeviceNSpace::new(colorants).ok_or(DeviceNRejection::IncompatibleInks)?;
        Ok(DeviceNLayout { space, drawn, process, inks, separated })
    }

    /// Adds the inks of [`Self::registration_spots`] that `spots` doesn't hold.
    fn add_registration_spots(&self, g: &vectorcraft_color::Gradient, spots: &mut Vec<SpotColorant>) {
        for swatch in self.registration_spots(g) {
            if !spots.iter().any(|spot| spot.swatch == swatch)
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
            || g.expanded().nth(MAX_SWEEP_STOPS).is_some()
            || (g.links_two_inks()
                && !self.keeps_spot_stops(g)
                && self.shown_gradient(g).is_some_and(|shown| shown.expanded().nth(MAX_SWEEP_STOPS).is_some()))
    }

    /// Can the gradient's inks be written by [`Self::spot_stops`] without process fallback?
    fn keeps_spot_stops(&self, g: &vectorcraft_color::Gradient) -> bool {
        if let Some(ink) = self.one_spot_ink(g) {
            return self.doc.swatch(ink).and_then(|swatch| swatch.paint.color()).is_some();
        }
        let every_plate = self.keeps_registration(g);
        (self.prints_spot(g) || every_plate) && self.device_n_layout(g, &mut Vec::new(), every_plate).is_ok()
    }

    /// Gradient `g` as the canvas draws it, with two spot inks side by side printed over each other
    /// ([`vectorcraft_doc::inks::shown_gradient`]); `None` when it draws `g` as it is. The canvas
    /// takes an opacity mask from the colors on screen, so the art of a mask in a CMYK document mixes
    /// two inks as an RGB document does.
    fn shown_gradient(&self, g: &vectorcraft_color::Gradient) -> Option<vectorcraft_color::Gradient> {
        use vectorcraft_doc::inks::{SpotInks, shown_gradient, spot_color};
        if self.image_left_out.is_none() {
            return shown_gradient(self.doc, g);
        }
        if !g.links_two_inks() {
            return None;
        }
        SpotInks::among(g, false, |name| spot_color(self.doc, name))?.mixed(g)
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
    /// ([`vectorcraft_color::Gradient::padded_on_page`]). Where the shading can't keep its spot inks, the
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
        let (own, _) = g.padded_on_page(geom, area, page)?;
        if g.links_two_inks()
            && self.spot_stops(&own.gradient).is_none()
            && let Some(mut shown) = self.shown_gradient(g).and_then(|mixed| g.padded_as(&mixed, geom, area, page))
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
            Paint::Solid { color: c, swatch, tint } => Some(self.solid(c, swatch.as_deref(), *tint).into()),
            Paint::Gradient(g) => {
                let geom = g.resolve(bounds);
                // A linear or radial gradient that repeats or reflects, where it isn't an area
                // paint ([`Self::padded`]): its stops repeated over `bounds`, padding past them.
                if matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) && g.gradient.is_spread() {
                    let paint = match self.repeated(&g.gradient, &geom, bounds, bounds) {
                        Some(padded) => {
                            self.warn_capped(padded.capped);
                            padded_paint(g, padded)
                        }
                        // Levels over `bounds` that are not finite (a vector of no length): the
                        // stops repeated along the vector, padding past it.
                        None => {
                            self.warn_capped(true);
                            let gradient = g.gradient.unrolled().into_owned();
                            Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient, ..(**g).clone() }))
                        }
                    };
                    return self.paint_in(s, &paint, bounds, space);
                }
                let spot = match g.gradient.kind {
                    GradientKind::Freeform => None,
                    _ => self.spot_stops(&g.gradient),
                };
                let colored = match spot {
                    Some(v) => v,
                    None => {
                        // Without the spot inks in the shading, two of them side by side are drawn as
                        // the canvas shows them, printed over each other.
                        let mixed_inks = self.shown_gradient(&g.gradient);
                        let shown = mixed_inks.as_ref().unwrap_or(&g.gradient);
                        // The canvas masks with the colors on screen, so mask art keeps its stops.
                        let in_mask = self.image_left_out.is_some();
                        let black = if in_mask { None } else { shown.with_black_midpoints() };
                        let mut stops = black.as_ref().unwrap_or(shown).expanded_stops();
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
                        // models (midpoints sample in RGB) go through RGB, or stay CMYK in a CMYK
                        // document, where `col` separates the rest and a gray is black ink alone
                        // when all the others are written in inks.
                        let mixed = stops.windows(2).any(|w| w[0].1.model() != w[1].1.model());
                        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
                        let one = |c: Color| match c {
                            Color::Cmyk { .. } if cmyk_doc => c,
                            _ if mixed => c.in_model(vectorcraft_color::cms::Model::Rgb),
                            _ => c,
                        };
                        let stops = if self.plain_rgb { ink_mixed_stops(stops, g.gradient.kind) } else { stops };
                        let gray = |c: &Color| matches!(c, Color::Gray { .. });
                        let in_inks = cmyk_doc
                            && mixed
                            && !in_mask
                            && stops.iter().all(|(_, c, _)| gray(c) || matches!(self.page_color(&one(*c)), Color::Cmyk { .. }));
                        let mut written = |c: Color| match c {
                            Color::Gray { k } if in_inks => color(&Color::cmyk(0.0, 0.0, 0.0, k)),
                            c => self.col(&one(c)),
                        };
                        stops.into_iter().map(|(o, c, a)| (o, written(c), a)).collect()
                    }
                };
                let mut stops: Vec<Stop> = Vec::new();
                let mut last = 0.0f32;
                for (o, color, a) in colored {
                    let o = o.clamp(last, 1.0);
                    last = o;
                    stops.push(Stop { offset: norm(o), color, opacity: norm(a) });
                }
                if stops.is_empty() {
                    return None;
                }
                match g.gradient.kind {
                    GradientKind::Linear => {
                        if !writable(s, space, Rect::from_points(geom.start, geom.end)) {
                            return None;
                        }
                        let (s, mut e) = (geom.start, geom.end);
                        if s.distance(e) < 1e-9 {
                            e = s + Vec2::new(1.0, 0.0);
                        }
                        Some(
                            LinearGradient {
                                x1: s.x as f32,
                                y1: s.y as f32,
                                x2: e.x as f32,
                                y2: e.y as f32,
                                transform: xf(space),
                                spread_method: SpreadMethod::Pad,
                                stops,
                                anti_alias: false,
                            }
                            .into(),
                        )
                    }
                    GradientKind::Radial => {
                        let r = geom.length().max(1e-6) as f32;
                        let t = geom.radial_squash();
                        let (cx, cy) = (geom.start.x as f32, geom.start.y as f32);
                        // An off-centre focal point: a two-point radial shading from it.
                        let f = t.inverse() * geom.focal_point();
                        let circles = Rect::from_center_size(geom.start, (2.0 * f64::from(r), 2.0 * f64::from(r))).union_pt(f);
                        if !writable(s, space * t, circles) {
                            return None;
                        }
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
                        if !writable(s, space * frame, Rect::new(-1.0, -1.0, 1.0, 1.0)) {
                            return None;
                        }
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
                        Some(self.col(&average_color(&gradient)).into())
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

    /// Pattern swatch `name` placed by `at` (pattern space → the current space) as a PDF tiling
    /// pattern (ISO 32000-1, 8.7.3.1): one period of the tiling ([`vectorcraft_doc::PatternDef::period`],
    /// what the canvas repeats too) with every tile instance reaching into it, in paint order, so
    /// brick and hex tilings and overlapping tiles repeat as they are; clipped to the period when
    /// art reaches out of it. `overprint` sets the cell's initial overprint behavior.
    /// `None` for a missing pattern, or where [`writes_tiling`] is false.
    pub(super) fn tiling(&mut self, s: &mut Surface, name: &str, at: Affine, overprint: CellOverprint) -> Option<krilla::paint::Paint> {
        let doc = self.doc;
        let def = doc.pattern(name)?;
        if !writes_tiling(def, at) {
            return None;
        }
        let (pw, ph) = def.period();
        let cell = Rect::new(0.0, 0.0, pw, ph);
        let (space, height, limited) = (ctm(s), self.page_height, self.limits_reals());
        let transform = near_placement(at, (pw, ph), |at| {
            let start = (space * at).translation();
            // A page counts up from its bottom, and a form down from its top.
            !limited || [start.x, start.y, height - start.y].into_iter().all(held_in_pdf14)
        });
        let mut sb = s.stream_builder();
        let mut cs = Surface::stream(sb.surface());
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
        let tagging = std::mem::take(&mut self.tagging);
        // Each object of a non-isolated knockout group covers those before it and overprints what is
        // below the group.
        let covers = matches!(overprint, CellOverprint::Overprint(TileInks::Covered));
        if covers {
            cs.push_group(krilla::blend::GroupOptions { isolated: false, knockout: true });
            self.masked = true;
        }
        self.tile_instances(&mut cs, def, Affine::IDENTITY, cell);
        if covers {
            cs.pop();
        }
        self.tagging = tagging;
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

    /// Is `g` a Perceptual gradient of one spot ink, or of spot inks mixed with each other or
    /// with other colors that a DeviceN space holds ([`Self::device_n_keeps`]), that paints a fill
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
            && (self.one_spot_ink(gr).is_some() || (self.prints_spot(gr) && self.device_n_keeps(gr)) || self.keeps_registration(gr))
            && gr.fits_ink_tints()
    }

    /// Linear, radial, conic or diamond gradient `g`, placed on `bounds`, over `area` as an image of
    /// `cols` × `rows` pixels in the inks it prints: a DeviceN space of its one spot ink
    /// ([`Self::one_ink_stops`]), which uses the process plate when the ink has its name, or of
    /// its spot and process inks ([`Self::device_n_inks`]), with the tints the gradient's shading
    /// has there, dither's noise on each ink's own tint when it paints a fill (`fill`), and the
    /// opacity of its stops as the soft mask. When the extra Registration plates exceed the
    /// raster budget, the image uses the inks named by the stops and the process inks they print.
    /// `None` for a gradient that prints no spot swatch ([`Self::prints_spot`]) and no Registration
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
        let every_plate = registration_image_plates(self.prints_spot(gr), colorants, pixels, vectorcraft_doc::MAX_RASTER_ALLOC)?;
        if !gr.curve_fits(MAX_INK_IMAGE_STOPS) {
            return None;
        }
        let (space, stops) = match self.one_ink_stops(gr, MAX_INK_IMAGE_STOPS) {
            Some((ink, stops)) => {
                tinted_color_len(2, pixels)?;
                let (name, f) = self.spot_ink(ink)?;
                let colorant = match process_ink(&name) {
                    Some(plate) => Colorant::Process(plate),
                    None => Colorant::Spot { name, alternate: cmyk::Color::new_f32(f[0], f[1], f[2], f[3]) },
                };
                let space = DeviceNSpace::new([colorant])?;
                (space, stops.into_iter().map(|(o, t, a)| (o, vec![t], a)).collect())
            }
            None => self.device_n_inks(gr, MAX_INK_IMAGE_STOPS, every_plate, Some(pixels), |tints, _| Some(tints))?,
        };
        let inks = space.colorants().len();
        let (tints, alpha) = g.tint_pixels(&InkRamp::new(inks, stops)?, bounds, area, cols, rows, fill);
        let image = tints_image(space, tints, alpha, (cols.into(), rows.into()), self.interpolate)?;
        if !every_plate {
            self.warn_registration(gr);
        }
        Some(image)
    }

    /// Warn when gradient `g`, drawn as an image in process colors, has stops that print a spot
    /// swatch ([`Self::printed_spot`]) or Registration ([`Self::warn_registration`]): the spot inks
    /// have no plate of their own there.
    fn warn_spot_image(&mut self, g: &vectorcraft_color::GradientPaint) {
        if g.gradient.kind == GradientKind::Freeform && g.has_freeform_points() {
            return;
        }
        self.warn_registration(&g.gradient);
        if self.prints_spot(&g.gradient) {
            self.warn(
                "spot colors in gradients exported as images are written in process colors where the file keeps the colors shown \
                 (opacity mask art, composite print jobs, and gradients along or across strokes), in PDF/A, in freeform and contour gradients, \
                 in gradients mixed around the hue wheel, and in gradients with too many stops, inks that can't share a DeviceN image, \
                 or too many pixels for their inks",
            );
        }
    }

    /// Does a stop of `g` print a spot swatch ([`Self::printed_spot`]): color something that draws
    /// ([`vectorcraft_color::Gradient::drawn_stops`]) at a tint above 0 or with process plates? A
    /// stop linked to a spot swatch that colors nothing adds no spot ink.
    fn prints_spot(&self, g: &vectorcraft_color::Gradient) -> bool {
        g.stops.iter().zip(g.drawn_stops()).any(|(s, d)| self.printed_spot(s, d).is_some())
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
        let (diamond, geom, capped) = match self.repeated(&g.gradient, &g.resolve(bounds), area.abs(), page) {
            Some(padded) => (padded.gradient, padded.geom, padded.capped),
            None => (g.gradient.clone(), g.resolve(bounds), false),
        };
        // A Perceptual one of spot inks whose ink curve no longer fits with its stops repeated.
        if !diamond.method.is_classic() && !diamond.fits_ink_tints() {
            return false;
        }
        let Some(quadrants) = geom.diamond_quadrants(area.abs()) else { return false };
        let gradient = vectorcraft_color::Gradient { kind: GradientKind::Linear, ..diamond };
        let mut drawn = Vec::with_capacity(4);
        for (outline, geom) in quadrants {
            let linear = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient: gradient.clone(), geom: Some(geom), ..g.clone() }));
            let quadrant = kurbo::BezPath::from_vec(
                outline
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| if i == 0 { kurbo::PathEl::MoveTo(p) } else { kurbo::PathEl::LineTo(p) })
                    .chain([kurbo::PathEl::ClosePath])
                    .collect(),
            );
            let (Some(paint), Some(path)) = (self.paint(s, &linear, bounds), to_path(s, &quadrant)) else { return false };
            drawn.push((paint, path));
        }
        self.warn("diamond gradients are exported as four linear gradients");
        self.warn_capped(capped);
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
        let capped = padded.capped;
        let paint = padded_paint(g, padded);
        let (Some(paint), Some(path)) = (self.paint(s, &paint, bounds), to_path(s, &kurbo::Shape::to_path(&area.abs(), 0.1))) else {
            return false;
        };
        self.warn_capped(capped);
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

    /// Draw a contour as a page image or a coarser whole image. If both fail, use the first stop
    /// or mark the opacity mask incomplete.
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
        let [a, b, c, d, _, _] = ctm(s).as_coeffs();
        let scale = a.hypot(b).max(c.hypot(d)) * self.doc.raster_effects_ppi / 72.0;
        let shown = self.shown_gradient_paint(g);
        let shown = self.ink_gradient(&shown);
        let even_odd = rule == krilla::paint::FillRule::EvenOdd;
        match ContourRaster::on_page(&shown, geometry, even_odd, scale, fill, page, &Color::to_rgb) {
            Ok(None) => return,
            Ok(Some(raster)) => {
                let bounds = raster.bounds;
                if self.write_contour_image(s, paint, g, style, raster).is_some() {
                    return;
                }
                if shown.contour().is_some_and(|contour| bounds != contour.bounds(geometry.bounding_box()))
                    && let Ok(Some(whole)) = ContourRaster::new(&shown, geometry, even_odd, scale, fill, &Color::to_rgb)
                    && whole.bounds != bounds
                    && self.write_contour_image(s, paint, g, style, whole).is_some()
                {
                    return;
                }
            }
            Err(_) => {}
        }
        if let Some(incomplete) = &mut self.image_left_out {
            *incomplete = true;
            self.warn("a contour gradient could not be rasterized in an opacity mask");
        } else if let Some(stop) = stops.first().filter(|stop| stop.opacity > 0.0) {
            if self.pdf13 && stop.opacity < 1.0 {
                self.translucent_contour = true;
                return;
            }
            self.warn("a contour gradient could not be rasterized and uses its first color stop");
            if stop.plates.is_some() {
                self.warn("a contour gradient's first-stop fallback cannot preserve mixed inks");
            }
            let paint = Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
            self.draw_contour(s, &paint, style, |ex, s| {
                let paint = ex.solid(&stop.color, stop.swatch.as_deref(), stop.tint).into();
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
        draw: impl FnOnce(&mut Self, &mut Surface),
    ) {
        overprint.draw(self, s, paint, |ex, s| {
            let blended = mode != BlendMode::Normal;
            let translucent = opacity < 1.0;
            if blended {
                s.push_blend_mode(blend(mode));
            }
            if translucent {
                s.push_opacity(norm(opacity));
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

    fn write_contour_image(
        &mut self,
        s: &mut Surface,
        paint: &Paint,
        g: &vectorcraft_color::GradientPaint,
        style: (f32, BlendMode, PaintOverprint),
        mut raster: ContourRaster,
    ) -> Option<()> {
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
        let clip = if self.pdf13 {
            let mask = raster.coverage_path(128, 65_000)?;
            let clip = super::exporter::to_path(s, &mask)?;
            for pixel in raster.rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            Some(clip)
        } else {
            None
        };
        let pixels = if self.convert { self.out.pixels() } else { None };
        let image = crate::images::from_rgba_in(raster.rgba, raster.width.into(), raster.height.into(), self.interpolate, pixels)?;
        let size = Size::from_wh(bounds.width() as f32, bounds.height() as f32)?;
        if clip.is_some() {
            self.warn("contour gradients have hard raster edges in PDF 1.3");
        }
        self.warn("contour gradients are exported as raster images");
        self.warn_spot_image(g);
        self.draw_contour(s, paint, style, |_, s| {
            if let Some(clip) = &clip {
                s.push_clip_path(clip, &krilla::paint::FillRule::NonZero);
            }
            s.push_transform(&xf(Affine::translate(bounds.origin().to_vec2())));
            s.draw_image(image, size);
            s.pop();
            if clip.is_some() {
                s.pop();
            }
        });
        Some(())
    }

    /// Draw gradient `g`, placed on `bounds`, as an image over `area`, sampled at the document's
    /// raster effects resolution where it is drawn (`area` as the current transform sizes it, so
    /// scaled type gets its pixels too): a freeform gradient's colour field (at most
    /// [`MAX_FIELD_PX`] a side), or a linear, radial, conic or diamond gradient (at most [`MAX_GRADIENT_PX`] a side),
    /// with dither's noise when it paints a fill (`fill`). One that prints a spot swatch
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
    pub(super) fn field_image(&mut self, s: &mut Surface, g: &vectorcraft_color::GradientPaint, bounds: Rect, area: Rect, fill: bool, page: Rect) {
        let Some(b) = vectorcraft_color::freeform::painted_box(bounds) else { return };
        let area = area.abs();
        // How many points on the page a unit across and down is.
        let [m0, m1, m2, m3, _, _] = ctm(s).as_coeffs();
        let (across, down) = (m0.hypot(m1), m2.hypot(m3));
        let long = (area.width() * across).max(area.height() * down);
        if !(long > 1e-9 && long.is_finite()) {
            return;
        }
        let freeform = g.gradient.kind == GradientKind::Freeform;
        let max = if freeform { MAX_FIELD_PX } else { MAX_GRADIENT_PX };
        let density = self.doc.raster_effects_ppi / 72.0;
        let Some(area) = vectorcraft_color::gradient::image_area(area, page, [across, down], density, max) else { return };
        let (w, h) = (area.width() * across, area.height() * down);
        let k = density.min(max / w.max(h));
        let along = |len: f64| (len * k).ceil().clamp(1.0, max) as u16;
        let (cols, rows) = (along(w), along(h));
        let spot_image = self.spot_image(g, b, area, (cols, rows), fill);
        if spot_image.is_none() {
            self.warn_spot_image(g);
        }
        if g.gradient.kind == GradientKind::Conic {
            self.warn("conic gradients drawn as pixels (dithered fills, ones mixed around the hue wheel, and Perceptual ones other than spot ink shadings), in a PDF/A file or with more than 97 stops are exported as images");
        } else if g.gradient.kind == GradientKind::Diamond {
            self.warn("diamond gradients drawn as pixels (dithered fills, ones mixed around the hue wheel, and Perceptual ones other than spot ink shadings), with translucent stops or without an extent are exported as images");
        } else if !freeform {
            self.warn("linear and radial gradients drawn as pixels are exported as images");
        }
        let img = spot_image.or_else(|| self.process_image(g, b, area, (cols, rows), fill));
        let (Some(img), Some(size)) = (img, Size::from_wh(area.width() as f32, area.height() as f32)) else {
            return;
        };
        s.push_transform(&xf(Affine::translate(area.origin().to_vec2())));
        s.draw_image(img, size);
        s.pop();
    }

    /// Gradient `g`, placed on `bounds`, over `area` as an image of `cols` × `rows` pixels in process
    /// colors, for [`Self::field_image`]: a CMYK image, or an RGB one of the colors the canvas shows
    /// ([`Self::shown_gradient`]). Outside opacity mask art, a conic gradient that prints spot ink
    /// and needs an image only because a sweep shading cannot hold it uses the stops the canvas
    /// shows for its CMYK pixels when those stops are all CMYK.
    fn process_image(
        &self,
        g: &vectorcraft_color::GradientPaint,
        bounds: Rect,
        area: Rect,
        (cols, rows): (u16, u16),
        fill: bool,
    ) -> Option<krilla::image::Image> {
        use vectorcraft_color::cms::Model;
        let shown = self.shown_gradient_paint(g);
        let shown = self.ink_gradient(&shown);
        // A plain RGB file holds no spot inks: two of them side by side mix as the canvas shows them.
        let own = if self.plain_rgb { Cow::Borrowed(&*shown) } else { self.ink_gradient(g) };
        let freeform = g.gradient.kind == GradientKind::Freeform;
        // Points placed on each drawing mix the stops as they are, before they are separated.
        let field = freeform.then(|| {
            let mut points = g.freeform_on(bounds).into_owned();
            for p in &mut points.points {
                p.color = self.ink_color(&p.color);
            }
            points.model_field(vectorcraft_color::freeform::spread_scale(bounds))
        });
        let cmyk_doc = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        let ramp_inks = if freeform {
            None
        } else if !self.prints_spot(&g.gradient) {
            own.ink_pixels(bounds, area, cols, rows, fill)
        } else if g.gradient.kind == GradientKind::Conic && !g.draws_as_pixels(fill) && self.image_left_out.is_none() {
            shown.ink_pixels(bounds, area, cols, rows, fill)
        } else {
            None
        };
        let ink_image = |inks, alpha| {
            let convert = if self.convert { self.out.cmyk_pixels() } else { None };
            crate::images::from_inks(inks, alpha, cols.into(), rows.into(), self.interpolate, convert)
        };
        match (&field, ramp_inks) {
            (Some(field), _) if field.model() == Some(Model::Cmyk) || (cmyk_doc && field.model() == Some(Model::Gray)) => {
                let (mut inks, mut alpha) = (Vec::new(), Vec::new());
                for (color, a) in field.grid(area, cols, rows) {
                    let [c, m, y, k] = color.to_cmyk();
                    inks.extend([q(c), q(m), q(y), q(k)]);
                    alpha.push(q(a));
                }
                ink_image(inks, alpha)
            }
            (_, Some(pixels)) => {
                let (mut inks, mut alpha) = (Vec::new(), Vec::new());
                for [c, m, y, k, a] in pixels {
                    inks.extend([c, m, y, k]);
                    alpha.push(a);
                }
                ink_image(inks, alpha)
            }
            _ => {
                let rgba: Vec<u8> = match &field {
                    Some(field) => field.display_grid(area, cols, rows).flat_map(|(c, a)| [q(c[0]), q(c[1]), q(c[2]), q(a)]).collect(),
                    None => shown.pixels(bounds, area, cols, rows, fill, &|c| c.to_rgb()).flatten().collect(),
                };
                let pixels = if self.convert { self.out.pixels() } else { None };
                crate::images::from_rgba_in(rgba, cols.into(), rows.into(), self.interpolate, pixels)
            }
        }
    }
}

/// `g` written as `padded` gives it: its stops repeated, placed there.
fn padded_paint(g: &vectorcraft_color::GradientPaint, padded: vectorcraft_color::gradient::Padded) -> Paint {
    let geom = padded.geom;
    Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { gradient: padded.gradient, geom: Some(geom), angle: geom.angle_deg(), ..g.clone() }))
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
