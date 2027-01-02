//! Printing inks: the plates of a document (four process inks and its spot inks), separating a
//! colour into them ([`inks`]), and visiting every colour of the art with its swatch link (the
//! Separations Preview recolours the art with these; print separates it into plates).

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{Point, Rect};
use vectorcraft_color::cms::{Cms, Intent, Model, PROCESS_PLATES, with_ink_table};
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::gradient::SpotMix;
use vectorcraft_color::swatch::{InkColor, REGISTRATION};
use vectorcraft_color::{BlendMode, Color, Freeform, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

use crate::{Appearance, AppearanceItem, ColorMode, Document, Effect, Node, NodeKind};

/// Ink coverage of one paint colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Inks {
    /// Process inks C, M, Y, K (0..1).
    pub cmyk: [f32; 4],
    /// Spot ink (swatch name, tint 0..1). A spot ink named like a process plate ("Cyan",
    /// "Magenta", "Yellow", "Black") prints on that plate: its tint is in `cmyk` too.
    pub spot: Option<(String, f32)>,
    /// Registration: the tint (every process ink's) prints on every spot plate too.
    pub registration: bool,
}

impl Inks {
    /// The tint this colour prints on spot plate `name`.
    pub fn spot_tint(&self, name: &str) -> f32 {
        match &self.spot {
            _ if self.registration => self.cmyk[0],
            Some((n, t)) if n == name => *t,
            _ => 0.0,
        }
    }

    /// The ink this colour prints on `plate` (a process plate name or a spot swatch name).
    pub fn on_plate(&self, plate: &str) -> f32 {
        match PROCESS_PLATES.iter().position(|p| *p == plate) {
            Some(i) => self.cmyk[i],
            None => self.spot_tint(plate),
        }
    }
}

/// A printing plate.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub name: String,
    pub spot: bool,
    /// Display colour of the ink (for the panel swatch).
    pub rgb: [f32; 3],
}

/// Spot swatch `name` as art links to it: [`Document::swatch`] `name` when that is a spot swatch of
/// a solid colour.
fn spot_swatch<'a>(doc: &'a Document, name: &str) -> Option<&'a vectorcraft_color::Swatch> {
    doc.swatch(name).filter(|s| s.spot && s.paint.color().is_some())
}

/// The index in [`PROCESS_PLATES`] of the process plate named `name`.
pub fn process_plate(name: &str) -> Option<usize> {
    PROCESS_PLATES.iter().position(|p| *p == name)
}

/// The plates of `doc`: the four process plates plus one per spot swatch that art can link to. A
/// link names a swatch, which is the first swatch of that name ([`Document::swatch`]), so a spot
/// swatch after another of its name, or named like a process plate, gets no plate.
pub fn plates(doc: &Document) -> Vec<Plate> {
    let c = vectorcraft_color::cms::active();
    let mut v: Vec<Plate> = PROCESS_PLATES
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut ink = [0.0; 4];
            ink[i] = 1.0;
            Plate { name: (*n).into(), spot: false, rgb: c.cmyk_to_srgb(ink, false) }
        })
        .collect();
    v.extend(spot_plates(doc).map(|(name, color)| Plate { name: name.into(), spot: true, rgb: c.display_rgb(&doc.linked_color(color, true)) }));
    v
}

/// The names of the [`plates`] of `doc`, in their order.
pub fn plate_names(doc: &Document) -> impl Iterator<Item = &str> {
    PROCESS_PLATES.into_iter().chain(spot_plates(doc).map(|(name, _)| name))
}

/// The name and ink color of each spot plate of `doc`. Only the first swatch of a name is the one
/// [`spot_swatch`] finds.
fn spot_plates(doc: &Document) -> impl Iterator<Item = (&str, Color)> {
    let mut seen = std::collections::HashSet::new();
    doc.swatches_iter().filter(move |sw| seen.insert(sw.name.as_str())).filter_map(|sw| Some((sw.name.as_str(), swatch_ink(sw)?)))
}

/// The ink colour of spot swatch `name` as it shows ([`Document::linked_color`]); `None` when
/// [`Document::swatch`] `name` is not a spot swatch, or `name` is a process plate's, whose ink
/// prints on that plate.
pub fn spot_color(doc: &Document, name: &str) -> Option<Color> {
    if process_plate(name).is_some() {
        return None;
    }
    swatch_ink(doc.swatch(name)?).map(|c| doc.linked_color(c, true))
}

/// The ink color `swatch` stores when it is a spot swatch of a solid color with a plate of its
/// own; `None` for any other swatch and for one named like a process plate.
pub fn swatch_ink(swatch: &vectorcraft_color::Swatch) -> Option<Color> {
    swatch.paint.color().filter(|_| swatch.spot && process_plate(&swatch.name).is_none())
}

/// A colour's swatch link and tint (`(swatch name, tint 0..1)`), as the colour visitors pass it.
pub type Link<'a> = Option<(&'a str, f32)>;

/// An ink amount clamped to 0..1; an amount that is not a finite number prints no ink.
pub fn ink_amount(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// Separate one colour into inks. A colour linked to a spot swatch prints on that plate only, at
/// its tint, and one linked to a spot swatch named like a process plate prints its tint on that
/// process plate, as PDF and EPS export write it; one linked to the Registration swatch prints its
/// tint on every plate. A tint that is not a finite number prints no ink.
pub fn inks(doc: &Document, c: &Cms, color: &Color, link: Link, intent: Intent) -> Inks {
    inks_with(doc, link, || c.to_cmyk(color, intent))
}

/// [`inks`] of a color whose own process inks `separate` gives. It runs only for a color that prints them,
/// and not for one that prints in the ink of its link.
pub fn inks_with(doc: &Document, link: Link, separate: impl FnOnce() -> [f32; 4]) -> Inks {
    if let Some((REGISTRATION, tint)) = link {
        return Inks { cmyk: [ink_amount(tint); 4], spot: None, registration: true };
    }
    if let Some((name, tint)) = link
        && spot_swatch(doc, name).is_some()
    {
        let tint = ink_amount(tint);
        let mut cmyk = [0.0; 4];
        if let Some(i) = process_plate(name) {
            cmyk[i] = tint;
        }
        return Inks { cmyk, spot: Some((name.to_string(), tint)), registration: false };
    }
    Inks { cmyk: separate(), spot: None, registration: false }
}

/// Process plates a colour prints together with its spot tint (C, M, Y, K, 0..1): a gradient
/// stop's [`vectorcraft_color::GradientStop::plates`]; `None` for every other colour.
pub type StopPlates = Option<[f32; 4]>;

/// [`inks`] of a colour that may print process plates `plates` with its spot tint. The plates
/// print only beside a spot ink: a colour without a valid spot link, or linked to Registration,
/// prints as [`inks`] separates it. A spot ink named like a process plate prints its tint layered
/// over that plate's amount, in print separations and in the gradients PDF and EPS export write in
/// several inks. A plate amount that is not a finite number prints no ink.
pub fn stop_inks(doc: &Document, c: &Cms, color: &Color, link: Link, plates: StopPlates, intent: Intent) -> Inks {
    stop_inks_with(doc, link, plates, || c.to_cmyk(color, intent))
}

/// [`stop_inks`] of a color whose own process inks `separate` gives. It runs only for a color that prints
/// them, as in [`inks_with`].
pub fn stop_inks_with(doc: &Document, link: Link, plates: StopPlates, separate: impl FnOnce() -> [f32; 4]) -> Inks {
    let mut ink = inks_with(doc, link, separate);
    if let (Some(p), Some((name, tint))) = (plates, &ink.spot) {
        ink.cmyk = plates_with(name, *tint, p);
    }
    ink
}

/// The amounts that `plates` print beside `tint` of the spot ink `name`, which prints on them too when it is named like
/// one of them.
fn plates_with(name: &str, tint: f32, plates: [f32; 4]) -> [f32; 4] {
    let mut cmyk = plates.map(ink_amount);
    if let Some(i) = process_plate(name) {
        cmyk[i] = 1.0 - (1.0 - cmyk[i]) * (1.0 - tint);
    }
    cmyk
}

/// Display a newly chosen tint of an existing mixed spot/process stop using the same process
/// equivalent and ink layering as print. The imported alternate-color transform is not stored;
/// callers keep the original display color when the tint has not changed.
pub fn mixed_stop_color(doc: &Document, cms: &Cms, name: &str, tint: f32, plates: [f32; 4], intent: Intent) -> Option<Color> {
    let swatch = spot_swatch(doc, name).filter(|_| name != REGISTRATION)?;
    let ink = doc.own_ink(swatch).or_else(|| Some(doc.linked_color(swatch.paint.color()?, true).into()))?;
    Some(mixed_ink_color(cms, name, ink, tint, plates, intent))
}

/// [`mixed_stop_color`] for the spot ink `name` that shows `ink`. An ink named like a process plate prints on that
/// plate, whatever its color.
fn mixed_ink_color(cms: &Cms, name: &str, ink: InkColor, tint: f32, plates: [f32; 4], intent: Intent) -> Color {
    let tint = ink_amount(tint);
    let printed = plates_with(name, tint, plates);
    let equivalent = if process_plate(name).is_some() { [0.0; 4] } else { cms.to_cmyk(&ink.tinted(tint), intent) };
    let [c, m, y, k] = std::array::from_fn(|i| 1.0 - (1.0 - printed[i]) * (1.0 - equivalent[i]));
    Color::cmyk(c, m, y, k)
}

/// The color that a gradient stop with process plates takes when the swatch it links to changes, or is replaced by
/// another one. The stop's color is how the ink and the plates look together, which is no tint of the swatch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixedStops {
    /// The ink is the one the stop had: it keeps its color.
    Keep,
    /// The ink shows this color now: the stop takes the color of its new mix, as [`mixed_stop_color`] gives it.
    Mix(InkColor),
    /// The swatch is no spot color, and plates beside it don't print: the stop shows a tint of the swatch. It loses its
    /// plates when `unplate`, where the swatch it had is a spot color and they did print.
    Tint { unplate: bool },
}

impl MixedStops {
    /// How stops linked to `from` follow when they link to `to`, a swatch that shows `shown`.
    pub fn of(from: &vectorcraft_color::Swatch, to: &vectorcraft_color::Swatch, shown: InkColor) -> Self {
        let color = to.paint.color().filter(|_| to.spot);
        if color.is_none() {
            Self::Tint { unplate: from.spot }
        } else if from.spot && from.paint.color() == color && process_plate(&from.name) == process_plate(&to.name) {
            Self::Keep
        } else {
            Self::Mix(shown)
        }
    }

    /// The color of `stop`, which has its new link, tint and tint color, for [`Paint::map_links_mixing`].
    pub fn color(self, stop: &mut GradientStop) -> Option<Color> {
        match (self, stop.swatch.as_deref(), stop.plates) {
            (Self::Keep, ..) => None,
            (Self::Tint { unplate: false }, ..) => Some(stop.color),
            (Self::Mix(ink), Some(name), Some(plates)) => {
                let cms = vectorcraft_color::cms::active();
                Some(mixed_ink_color(&cms, name, ink, stop.tint, plates, cms.settings().intent))
            }
            _ => {
                stop.plates = None;
                Some(stop.color)
            }
        }
    }
}

/// The spot inks a gradient's stops are linked to, which [`Self::mixed`] prints over each other. It
/// borrows nothing, so a closure that outlives the document can keep it.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotInks {
    /// Each ink's name and color ([`spot_color`]).
    inks: Vec<(String, Color)>,
    /// Do the inks overlap in CMYK, as a CMYK document draws them?
    cmyk: bool,
}

impl SpotInks {
    /// The spot inks of `doc` among the stops of gradient `g`, side by side or not, so they still
    /// serve once the stops are moved; `None` when it has fewer than two and mixes no tints of one
    /// ([`Gradient::mixes_inks`]).
    pub fn of(doc: &Document, g: &Gradient) -> Option<Self> {
        Self::among(g, doc.color_mode == ColorMode::Cmyk, |name| spot_color(doc, name))
    }

    /// [`Self::of`] for a gradient whose swatches are not in a document: `spot_ink` gives the color
    /// of the spot ink a swatch's name is, and `None` for any other swatch. `cmyk` tells whether the
    /// inks overlap in CMYK, as a CMYK document draws them.
    pub fn among(g: &Gradient, cmyk: bool, spot_ink: impl Fn(&str) -> Option<Color>) -> Option<Self> {
        let mut inks: Vec<(String, Color)> = Vec::new();
        for name in g.stops.iter().filter_map(|s| s.swatch.as_ref()) {
            if inks.iter().all(|(n, _)| n != name)
                && let Some(color) = spot_ink(name)
            {
                inks.push((name.clone(), color));
            }
        }
        (inks.len() > 1 || g.mixes_inks()).then_some(Self { inks, cmyk })
    }

    /// Whether the document draws the mixed gradient in CMYK ink planes.
    pub fn is_cmyk(&self) -> bool {
        self.cmyk
    }

    /// `g` with the stops that show two of these inks printed over each other
    /// ([`Gradient::with_spot_mixes`]), separated for a CMYK document by the active color settings.
    /// `None` when `g` shows as it is.
    pub fn mixed(&self, g: &Gradient) -> Option<Gradient> {
        let cms = vectorcraft_color::cms::active();
        let intent = cms.settings().intent;
        let amounts = |c: &Color| cms.to_cmyk(c, intent);
        let spot_ink = |name: &str| self.inks.iter().find(|(n, _)| n == name).map(|(_, color)| *color);
        g.with_spot_mixes(spot_ink, if self.cmyk { SpotMix::Inks(&amounts) } else { SpotMix::Color })
    }
}

/// Gradient `g` as `doc` shows it, with two spot inks side by side printed over each other
/// and tints mixed as their ink is defined ([`SpotInks`]); `None` when it shows as it is.
pub fn shown_gradient(doc: &Document, g: &Gradient) -> Option<Gradient> {
    shown_gradient_in(doc, g, false)
}

/// [`shown_gradient`], or for the art of an opacity mask when `in_mask`. The canvas takes a mask from
/// the colors on screen, so its art in a CMYK document mixes two inks as an RGB document does.
pub fn shown_gradient_in(doc: &Document, g: &Gradient, in_mask: bool) -> Option<Gradient> {
    if !g.mixes_inks() {
        return None;
    }
    SpotInks::among(g, doc.color_mode == ColorMode::Cmyk && !in_mask, |name| spot_color(doc, name))?.mixed(g)
}

/// Solid color `c` as `doc` shows it, for output in display colors: a CMYK document draws a Gray, RGB
/// or Lab color in the inks it separates into with the active color settings ([`Color::separated`]).
/// One that is black ink alone at 100% stays plain black. Not for the art of an opacity mask, which is
/// drawn in the colors themselves: its callers leave those as they are.
pub fn shown_solid(doc: &Document, c: &Color) -> Color {
    if doc.color_mode == ColorMode::Cmyk { shown_in_inks(c) } else { *c }
}

/// Color `c` as a CMYK document draws it ([`shown_solid`]).
fn shown_in_inks(c: &Color) -> Color {
    if matches!(c, Color::Cmyk { .. }) {
        return *c;
    }
    shown_separation(c.separated())
}

/// A separation of black ink alone at 100% shows as plain black.
fn shown_separation(inks: Color) -> Color {
    match inks {
        Color::Cmyk { c, m, y, k } if c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0 => Color::gray(1.0),
        inks => inks,
    }
}

/// Most cells along a side of a freeform gradient's image in which Lab colors are separated into inks
/// one by one, as many as the canvas separates.
const MAX_LAB_CELLS: u16 = 64;

/// The straight RGBA pixels, `cols` across and `rows` down over `area`, of freeform gradient `f`
/// painted on box `b`, a unit of which is `scale` points long on the page
/// ([`Freeform::page_grid`]). The colors at the box's edge run on past it, as on the canvas.
///
/// Callers must pass `b` from [`vectorcraft_color::freeform::painted_box`], pass a finite `area`
/// with positive sides, and limit `cols` and `rows`.
///
/// With `in_inks`, each color shows in the inks it separates into, as the canvas of a CMYK document
/// draws art outside opacity masks. Points in different color models mix in inks; points that share a
/// model mix in it first. Each pixel can have a color of its own, so the inks of RGB colors are read
/// from a table. Past the edge of the field, the outer cells' inks mix. Lab colors, which the table
/// does not hold, are separated in cells over `b`, at most [`MAX_LAB_CELLS`] a side, and their inks
/// smoothed between those ([`smoothed_inks`]).
pub fn freeform_pixels(f: &Freeform, b: Rect, scale: f64, area: Rect, (cols, rows): (u16, u16), in_inks: bool) -> Vec<u8> {
    let along = |n: u16, len: f64, side: f64| (f64::from(n) * side / len - 1e-6).ceil().clamp(1.0, f64::from(MAX_LAB_CELLS)) as u16;
    let over_box = (along(cols, area.width(), b.width()), along(rows, area.height(), b.height()));
    freeform_pixels_as_fine(f, b, scale, area, (cols, rows), over_box, in_inks)
}

/// [`freeform_pixels`] with Lab colors separated into inks in at least as many cells across and down `b` as
/// `over_box` says, up to [`MAX_LAB_CELLS`] a side. An image that covers a large area with few pixels keeps
/// the colors of a smaller one this way.
pub fn freeform_pixels_as_fine(
    f: &Freeform,
    b: Rect,
    scale: f64,
    area: Rect,
    (cols, rows): (u16, u16),
    over_box: (u16, u16),
    in_inks: bool,
) -> Vec<u8> {
    let cells = f.page_grid(b, scale, in_inks);
    let mut points = Cow::Borrowed(f);
    if in_inks && f.shared_model().is_none() {
        points.to_mut().points.iter_mut().for_each(|p| p.color = p.color.separated());
    }
    let field = points.model_field(spread_scale(b)).padded(b, cells);
    if !in_inks {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        return field.display_grid(area, cols, rows).flat_map(|([red, green, blue], a)| [q(red), q(green), q(blue), q(a)]).collect();
    }
    if field.model() == Some(Model::Lab) {
        // As many cells as the canvas has, or as the image has pixels along the box when it is finer.
        let (across, down) = (cells.0.max(over_box.0.min(MAX_LAB_CELLS)), cells.1.max(over_box.1.min(MAX_LAB_CELLS)));
        let (cw, ch) = (b.width() / f64::from(across), b.height() / f64::from(down));
        return smoothed_inks(b, (across, down), area, (cols, rows), |column, row| {
            let (c, a) = field.sample(Point::new(b.x0 + (column as f64 + 0.5) * cw, b.y0 + (row as f64 + 0.5) * ch));
            (c.inks(), a)
        });
    }
    if matches!(field.model(), Some(Model::Gray | Model::Rgb)) {
        return with_ink_table(|| field.ink_grid(area, cols, rows).flat_map(|(c, a)| shown_separation(c).to_rgba8(a)).collect());
    }
    with_ink_table(|| field.grid(area, cols, rows).flat_map(|(c, a)| shown_in_inks(&c).to_rgba8(a)).collect())
}

/// The straight RGBA pixels, `cols` across and `rows` down over `area`, of an `across` × `down` grid
/// over box `b`. Each pixel mixes the surrounding cells' inks by their opacity, with the outer
/// cells running on past the box. `sample` reads a cell's inks and opacity on first use.
fn smoothed_inks(
    b: Rect,
    (across, down): (u16, u16),
    area: Rect,
    (cols, rows): (u16, u16),
    mut sample: impl FnMut(usize, usize) -> ([f32; 4], f32),
) -> Vec<u8> {
    // The two cells around the center of pixel `i` of `n`, and the share of the second.
    let between = |i: u16, n: u16, (from, len): (f64, f64), (start, side): (f64, f64), cells: u16| {
        let at = from + (f64::from(i) + 0.5) * len / f64::from(n);
        let last = f64::from(cells.max(1) - 1);
        let v = ((at - start) / side * f64::from(cells) - 0.5).clamp(0.0, last);
        let first = v.floor();
        (first as usize, (first + 1.0).min(last) as usize, (v - first) as f32)
    };
    let columns: Vec<_> = (0..cols).map(|x| between(x, cols, (area.x0, area.width()), (b.x0, b.width()), across)).collect();
    let mut inks = vec![None; usize::from(across) * usize::from(down)];
    let mut pixels = Vec::with_capacity(usize::from(cols) * usize::from(rows) * 4);
    for y in 0..rows {
        let (above, below, low) = between(y, rows, (area.y0, area.height()), (b.y0, b.height()), down);
        for &(left, right, far) in &columns {
            let (mut sum, mut opacity) = ([0.0; 4], 0.0);
            for (row, column, share) in [
                (above, left, (1.0 - low) * (1.0 - far)),
                (above, right, (1.0 - low) * far),
                (below, left, low * (1.0 - far)),
                (below, right, low * far),
            ] {
                if share == 0.0 {
                    continue;
                }
                let (cell, a) = *inks[row * usize::from(across) + column].get_or_insert_with(|| sample(column, row));
                opacity += a * share;
                sum.iter_mut().zip(cell).for_each(|(sum, ink)| *sum += ink * a * share);
            }
            let [c, m, y, k] = if opacity > 0.0 { sum.map(|ink| ink / opacity) } else { [0.0; 4] };
            pixels.extend(Color::cmyk(c, m, y, k).to_rgba8(opacity));
        }
    }
    pixels
}

/// Solid color `c` in 8-bit display RGB as `doc` shows it ([`shown_solid`]), for a file that holds
/// one RGB color for a paint.
pub fn shown_rgb8(doc: &Document, c: &Color) -> [u8; 3] {
    let [r, g, b, _] = shown_solid(doc, c).to_rgba8(1.0);
    [r, g, b]
}

/// Gradient `g` as the ink planes of a CMYK document draw it, for output that mixes display colors
/// ([`Gradient::with_ink_curves`]), two spot inks side by side printed over each other
/// ([`shown_gradient`]). `None` in an RGB document, for a freeform gradient, which draws from its
/// points, and without stops. The art of an opacity mask isn't drawn in inks ([`shown_gradient_in`]).
pub fn ink_ramp(doc: &Document, g: &Gradient) -> Option<Gradient> {
    if doc.color_mode != ColorMode::Cmyk || g.kind == GradientKind::Freeform || g.stops.is_empty() {
        return None;
    }
    let cms = vectorcraft_color::cms::active();
    let intent = cms.settings().intent;
    let mixed = shown_gradient(doc, g);
    Some(mixed.as_ref().unwrap_or(g).with_ink_curves(|c| cms.to_cmyk(c, intent)))
}

/// `g` with its gradient as [`shown_gradient`] gives it.
pub fn shown_gradient_paint<'g>(doc: &Document, g: &'g GradientPaint) -> Cow<'g, GradientPaint> {
    match shown_gradient(doc, &g.gradient) {
        Some(gradient) => Cow::Owned(GradientPaint { gradient, ..g.clone() }),
        None => Cow::Borrowed(g),
    }
}

/// `paint` with a gradient as [`shown_gradient`] gives it.
pub fn shown_paint<'p>(doc: &Document, paint: &'p Paint) -> Cow<'p, Paint> {
    match paint {
        Paint::Gradient(g) => match shown_gradient_paint(doc, g) {
            Cow::Owned(g) => Cow::Owned(Paint::Gradient(Box::new(g))),
            Cow::Borrowed(_) => Cow::Borrowed(paint),
        },
        _ => Cow::Borrowed(paint),
    }
}

/// Visits one colour: the colour, its swatch link, its tint and its process plates
/// ([`StopPlates`]), all of which it may change.
pub type ColorVisitor<'a> = dyn FnMut(&mut Color, &mut Option<String>, &mut f32, &mut StopPlates) + 'a;

fn visit_paint(p: &mut Paint, f: &mut ColorVisitor) {
    match p {
        Paint::Solid { color, swatch, tint } => f(color, swatch, tint, &mut None),
        Paint::Gradient(g) => {
            for s in &mut g.gradient.stops {
                f(&mut s.color, &mut s.swatch, &mut s.tint, &mut s.plates);
            }
            for p in g.freeform.iter_mut().flat_map(|ff| ff.points.iter_mut()) {
                f(&mut p.color, &mut None, &mut 1.0, &mut None);
            }
        }
        _ => {}
    }
}

/// Visit every colour of a node tree (fills, strokes, gradient stops, a freeform gradient's
/// points, text runs and frames, mesh points, an image's colorize color, the fills and strokes a dynamic
/// symbol instance keeps for objects of its art, not opacity masks) with its swatch link, tint and
/// process plates. Freeform points have no link or plates and mesh points no plates: those `f`
/// gives them are dropped.
pub fn visit_node_colors(n: &mut Node, f: &mut ColorVisitor) {
    for paint in crate::swatches::node_paints_mut(n) {
        visit_paint(paint, f);
    }
    if let Some(e) = n.extras.0.as_deref_mut() {
        for p in e.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
            visit_paint(p, f);
        }
    }
    if let NodeKind::Mesh(m) = &mut n.kind {
        for p in &mut m.points {
            f(&mut p.color, &mut p.swatch, &mut p.tint, &mut None);
        }
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            visit_node_colors(Arc::make_mut(c), f);
        }
    }
}

/// Apply `f` to every colour of a node tree (fills, strokes, gradient stops, a freeform
/// gradient's points, text runs, mesh points, a dynamic symbol instance's own fills and strokes)
/// given its swatch link and tint, keeping the links and process plates.
pub fn map_node_colors(n: &mut Node, f: &mut dyn FnMut(&Color, Link) -> Color) {
    map_node_inks(n, &mut |c, link, _| f(c, link));
}

/// [`map_node_colors`], with each colour's process plates ([`StopPlates`]) passed to `f` too.
pub fn map_node_inks(n: &mut Node, f: &mut dyn FnMut(&Color, Link, StopPlates) -> Color) {
    visit_node_colors(n, &mut |c, swatch, tint, plates| *c = f(c, swatch.as_deref().map(|s| (s, *tint)), *plates));
}

/// Give node `n` (not its children, nor its opacity mask) the blending modes that spot inks blend
/// with ([`vectorcraft_color::BlendMode::on_spot_ink`]): the object's own, those of its fills and
/// strokes and of an area type frame's or type path's, those of its shadows and glows, and those a
/// dynamic symbol instance keeps for objects of its art.
///
/// `in_source_colors` gives, for a list of effects that draws from the art's own colors before the
/// plate is made, how many effects at its start are drawn in those colors too. These keep their
/// modes. For the object's own list, so do its fills, strokes and overrides; a fill or stroke with
/// such a list of its own still blends as a spot ink does. `None`: the list draws from the art as
/// the plate shows it.
pub fn node_blends_on_spot_ink(n: &mut Node, in_source_colors: &dyn Fn(&[Effect]) -> Option<usize>) {
    n.blend = n.blend.on_spot_ink();
    appearance_on_spot_ink(&mut n.appearance, in_source_colors);
    if in_source_colors(&n.appearance.effects).is_some() {
        return;
    }
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(ap) = t.type_path_paint.as_deref_mut()
    {
        appearance_on_spot_ink(ap, in_source_colors);
    }
    if let Some(e) = n.extras.0.as_deref_mut() {
        for mode in e.symbol_overrides.iter_mut().filter_map(|o| o.blend.as_mut()) {
            *mode = mode.on_spot_ink();
        }
    }
}

/// [`node_blends_on_spot_ink`] of a whole node tree, none of whose effects draws from the art's own
/// colors, as a printed spot plate takes it.
pub fn tree_blends_on_spot_ink(n: &mut Node) {
    node_blends_on_spot_ink(n, &|_| None);
    for c in n.children_mut().into_iter().flatten() {
        tree_blends_on_spot_ink(Arc::make_mut(c));
    }
}

/// [`node_blends_on_spot_ink`] of one appearance.
fn appearance_on_spot_ink(ap: &mut Appearance, in_source_colors: &dyn Fn(&[Effect]) -> Option<usize>) {
    let source = in_source_colors(&ap.effects);
    effects_on_spot_ink(&mut ap.effects, source.unwrap_or(0));
    if source.is_some() {
        return;
    }
    for item in &mut ap.items {
        match item {
            AppearanceItem::Fill(f) => f.blend = f.blend.on_spot_ink(),
            AppearanceItem::Stroke(s) => s.blend = s.blend.on_spot_ink(),
        }
        let kept = in_source_colors(item.effects()).unwrap_or(0);
        effects_on_spot_ink(item.effects_mut(), kept);
    }
}

/// Change the blending modes of the shadows and glows of `effects` after the first `kept` to
/// those spot inks blend with. One without a mode takes Multiply or Screen, which they do.
fn effects_on_spot_ink(effects: &mut [Effect], kept: usize) {
    for e in effects.iter_mut().skip(kept) {
        if effect_mode(e).is_some_and(|m| m.on_spot_ink() != m)
            && let Some(mode) = e.params.get_mut("mode")
        {
            *mode = "normal".into();
        }
    }
}

/// The blending mode that the parameters of a shadow or glow name. `None` for other effects and for one
/// without a mode.
fn effect_mode(e: &Effect) -> Option<BlendMode> {
    if !matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow") {
        return None;
    }
    // Effects read a mode's name by its letters alone.
    let name = e.params.get("mode")?.as_str()?;
    BlendMode::parse(&name.chars().filter(char::is_ascii_alphanumeric).collect::<String>())
}

/// Whether node `n` itself (not its children, its opacity mask or the art of its symbol) blends with Hue,
/// Saturation, Color or Luminosity, which mix the inks of a color with each other: as an object, in a visible
/// fill or stroke, or in a visible shadow or glow. Effects that create pixels can draw for a fill or stroke at
/// 0% opacity or for a stroke without weight. The resulting image uses the row's mode, and shadows and glows
/// can draw with their own modes. A fill or stroke of an image draws only with an effect that gives it a shape
/// ([`Effect::gives_image_shape`]). Those of a symbol instance do not draw: the topmost fill and the topmost stroke
/// pass their effects to its art when they are visible and have positive opacity.
pub fn blends_inks_together(n: &Node) -> bool {
    let is_image = matches!(n.kind, NodeKind::Image(_));
    let mixes = |mode: BlendMode| !mode.is_separable();
    let effects = |list: &[Effect]| {
        list.iter().any(|e| {
            e.visible
                && effect_mode(e).is_some_and(mixes)
                && ((crate::random_transform::num(&e.params, "opacity", 75.0) / 100.0).clamp(0.0, 1.0) as f32) > 0.0
        })
    };
    let paints = |i: &AppearanceItem| match i {
        AppearanceItem::Stroke(s) if s.width <= 0.0 => i.paints_without_input(),
        _ => i.visible() && !i.paint().is_none(),
    };
    let item = |i: &AppearanceItem| {
        let draws = if i.opacity() > 0.0 { paints(i) } else { i.paints_without_input() };
        let has_shape = !is_image || i.effects().iter().any(Effect::gives_image_shape);
        draws && has_shape && (mixes(i.blend()) || effects(i.effects()))
    };
    let passed = |ap: &Appearance| {
        ap.fill().is_some_and(|f| f.visible && f.opacity > 0.0 && effects(&f.effects))
            || ap.stroke().is_some_and(|s| s.visible && s.opacity > 0.0 && effects(&s.effects))
    };
    let rows = |ap: &Appearance| if matches!(n.kind, NodeKind::SymbolInstance { .. }) { passed(ap) } else { ap.items.iter().any(item) };
    let appearance = |ap: &Appearance| effects(&ap.effects) || rows(ap);
    mixes(n.blend) || appearance(&n.appearance) || n.type_path_shape().is_some_and(|frame| appearance(&frame.appearance))
}

/// Apply `f` to every colour in the document's art and symbol definitions.
pub fn map_document_colors(doc: &mut Document, f: &mut dyn FnMut(&Color, Link) -> Color) {
    for l in &mut doc.layers {
        map_node_colors(Arc::make_mut(l), f);
    }
    for s in &mut doc.symbols {
        map_node_colors(Arc::make_mut(&mut s.art), f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeId, SymbolOverride};
    use craft_geom::Affine;
    use vectorcraft_color::{FreeformPoint, GradientStop, Swatch, SwatchGroup};

    /// A document with spot swatch `Gold` and process swatch `Teal`, before the default `Teal`.
    fn gold_doc() -> Document {
        let mut d = Document::new(100.0, 100.0);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
        d.swatches.insert(0, Swatch { name: "Teal".into(), paint: Paint::solid(Color::cmyk(0.8, 0.0, 0.3, 0.0)), global: true, spot: false });
        d
    }

    /// A gradient between two linked swatches mixes as overlapping inks when both are spot inks of
    /// the document, in display RGB in an RGB document and in CMYK in a CMYK one.
    #[test]
    fn a_gradient_shows_two_spot_inks_printed_over_each_other() {
        let mut d = gold_doc();
        let (red, sky) = (Color::rgb(1.0, 0.2, 0.0), Color::rgb(0.2, 0.6, 1.0));
        d.swatches.push(Swatch { name: "Sky".into(), paint: Paint::solid(sky), global: true, spot: true });
        let linked = |c: Color, name: &str, at: f32| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, c) };
        let g = Gradient::new(GradientKind::Linear, vec![linked(red, "Gold", 0.0), linked(sky, "Sky", 1.0)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));

        let middle = shown_gradient(&d, &g).unwrap().sample(0.5).0.to_rgb();
        // Half of each ink: what half of red lets through times what half of sky does.
        for (got, want) in middle.into_iter().zip([1.0 * 0.6, 0.6 * 0.8, 0.5 * 1.0]) {
            assert!((got - want).abs() < 0.005, "{middle:?}");
        }
        let Cow::Owned(Paint::Gradient(shown)) = shown_paint(&d, &paint) else { panic!("the paint shows the mix") };
        assert_eq!(Some(shown.gradient), shown_gradient(&d, &g));

        let freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..g.clone() });
        let bounds = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(shown_gradient_paint(&d, &freeform).freeform_on(bounds), freeform.freeform_on(bounds));

        d.color_mode = ColorMode::Cmyk;
        let cms = vectorcraft_color::cms::active();
        let [a, b] = [red, sky].map(|c| cms.to_cmyk(&c, cms.settings().intent));
        let inked = shown_gradient(&d, &g).unwrap().sample_keep_model(0.5).0;
        let Color::Cmyk { c, m, y, k } = inked else { panic!("a CMYK document mixes inks: {inked:?}") };
        for (i, got) in [c, m, y, k].into_iter().enumerate() {
            let want = 1.0 - (1.0 - a[i] / 2.0) * (1.0 - b[i] / 2.0);
            assert!((got - want).abs() < 0.005, "ink {i}: {got} against {want}");
        }

        // The inks of a gradient with white between them still serve once the white is gone.
        let mut apart = g.clone();
        apart.stops.insert(1, GradientStop::new(0.5, Color::WHITE));
        let spots = SpotInks::of(&d, &apart).unwrap();
        assert_eq!((spots.mixed(&apart), spots.mixed(&g)), (None, shown_gradient(&d, &g)));

        // Teal is a process swatch, and Sky is one once its spot flag is off.
        let mut teal = g.clone();
        teal.stops[0].swatch = Some("Teal".into());
        assert_eq!(shown_gradient(&d, &teal), None);
        d.swatches.iter_mut().filter(|w| w.name == "Sky").for_each(|w| w.spot = false);
        assert_eq!(shown_gradient(&d, &g), None);
        assert!(matches!(shown_paint(&d, &paint), Cow::Borrowed(_)));
    }

    #[test]
    fn a_spot_stops_process_plates_print_with_its_tint() {
        let d = gold_doc();
        let c = vectorcraft_color::cms::active();
        let look = Color::cmyk(0.25, 0.1, 0.8, 0.05);
        let ink = |link: Link, plates: StopPlates| stop_inks(&d, &c, &look, link, plates, Intent::RelativeColorimetric);
        let mixed = ink(Some(("Gold", 0.5)), Some([0.25, 0.0, 0.4, 0.0]));
        assert_eq!(mixed, Inks { cmyk: [0.25, 0.0, 0.4, 0.0], spot: Some(("Gold".into(), 0.5)), registration: false });
        assert_eq!((mixed.on_plate("Cyan"), mixed.on_plate("Gold")), (0.25, 0.5));
        // Amounts outside 0..1 are clamped; one that is not a number prints no ink.
        let odd = ink(Some(("Gold", 1.0)), Some([f32::NAN, 2.0, -1.0, f32::INFINITY]));
        assert_eq!(odd.cmyk, [0.0, 1.0, 0.0, 0.0]);
        // Without plates the spot ink prints alone, as `inks` separates it.
        assert_eq!(ink(Some(("Gold", 0.5)), None), inks(&d, &c, &look, Some(("Gold", 0.5)), Intent::RelativeColorimetric));
        // Plates beside no spot ink print nothing of their own: a process swatch, an unknown
        // swatch, no link and Registration separate as `inks` does.
        for link in [Some(("Teal", 1.0)), Some(("Missing", 1.0)), None, Some((REGISTRATION, 0.5))] {
            assert_eq!(ink(link, Some([0.25, 0.0, 0.4, 0.0])), inks(&d, &c, &look, link, Intent::RelativeColorimetric), "{link:?}");
        }
    }

    /// The names of `doc`'s spot plates, in order.
    fn spot_plates(doc: &Document) -> Vec<String> {
        plates(doc).into_iter().filter(|p| p.spot).map(|p| p.name).collect()
    }

    #[test]
    fn a_spot_swatch_named_like_an_earlier_process_swatch_gets_no_plate() {
        // Art links to a swatch by name, which finds the earlier process `Teal`: the later spot
        // `Teal` in a colour group prints nothing, so it gets no plate.
        let mut d = gold_doc();
        let spot_teal = Swatch { name: "Teal".into(), paint: Paint::solid(Color::cmyk(0.9, 0.0, 0.4, 0.0)), global: true, spot: true };
        d.swatch_groups.push(SwatchGroup { name: "Inks".into(), swatches: vec![spot_teal.clone()] });
        let c = vectorcraft_color::cms::active();
        let look = Color::cmyk(0.8, 0.0, 0.3, 0.0);
        let teal = inks(&d, &c, &look, Some(("Teal", 1.0)), Intent::RelativeColorimetric);
        assert_eq!(teal, Inks { cmyk: c.to_cmyk(&look, Intent::RelativeColorimetric), spot: None, registration: false });
        let stop = stop_inks(&d, &c, &look, Some(("Teal", 1.0)), Some([0.25, 0.0, 0.4, 0.0]), Intent::RelativeColorimetric);
        assert_eq!(stop, teal, "a gradient stop linked to it separates as process too");
        assert_eq!(spot_color(&d, "Teal"), None);
        assert_eq!(spot_plates(&d), ["Gold"], "no plate for the spot swatch that no art reaches");
        // The first swatch of a name decides either way: a spot swatch first gets its plate, and a
        // later process swatch of the same name does not take it away.
        let mut d = gold_doc();
        d.swatches.retain(|s| s.name != "Teal");
        d.swatches.insert(0, spot_teal);
        let process_teal = Swatch { name: "Teal".into(), paint: Paint::solid(look), global: true, spot: false };
        d.swatch_groups.push(SwatchGroup { name: "Inks".into(), swatches: vec![process_teal] });
        assert_eq!(spot_plates(&d), ["Teal", "Gold"]);
        let teal = inks(&d, &c, &look, Some(("Teal", 0.5)), Intent::RelativeColorimetric);
        assert_eq!(teal, Inks { cmyk: [0.0; 4], spot: Some(("Teal".into(), 0.5)), registration: false });
        assert_eq!(spot_color(&d, "Teal"), Some(Color::cmyk(0.9, 0.0, 0.4, 0.0)));
    }

    #[test]
    fn a_spot_swatch_named_like_a_process_plate_prints_on_that_plate() {
        // A spot `Cyan` has the process Cyan plate's name, so art linked to it prints its tint on
        // that plate, as a Separation ink named `Cyan` in PDF and EPS export does, instead of a
        // spot amount that no plate prints.
        let mut d = gold_doc();
        let blue = Color::cmyk(1.0, 0.3, 0.0, 0.1);
        d.swatches.insert(0, Swatch { name: "Cyan".into(), paint: Paint::solid(blue), global: true, spot: true });
        let c = vectorcraft_color::cms::active();
        let ink = inks(&d, &c, &blue, Some(("Cyan", 0.5)), Intent::RelativeColorimetric);
        assert_eq!(ink, Inks { cmyk: [0.5, 0.0, 0.0, 0.0], spot: Some(("Cyan".into(), 0.5)), registration: false });
        assert_eq!((ink.on_plate("Cyan"), ink.on_plate("Magenta"), ink.on_plate("Gold")), (0.5, 0.0, 0.0));
        let nan = inks(&d, &c, &blue, Some(("Cyan", f32::NAN)), Intent::RelativeColorimetric);
        assert_eq!(nan.cmyk, [0.0; 4], "a tint that is not a number prints no ink");
        // A gradient stop's own process plates still print, with the tint layered over its Cyan.
        let stop = stop_inks(&d, &c, &blue, Some(("Cyan", 0.5)), Some([0.2, 0.4, 0.0, 0.0]), Intent::RelativeColorimetric);
        assert!((stop.on_plate("Cyan") - 0.6).abs() < 1e-6, "{stop:?}");
        assert_eq!((stop.on_plate("Magenta"), stop.on_plate("Yellow"), stop.on_plate("Black")), (0.4, 0.0, 0.0));
        assert_eq!(spot_color(&d, "Cyan"), None);
        assert_eq!(spot_plates(&d), ["Gold"]);
        // A gradient from it to another spot ink mixes evenly: a DeviceN shading can't hold a spot
        // ink of that name. No default swatch is named `Harbor`; the first swatch of a name is used.
        d.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(blue), global: true, spot: true });
        let to_gold = |name: &str| {
            let linked = |color, name: &str, at| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) };
            Gradient::new(GradientKind::Linear, vec![linked(blue, name, 0.0), linked(Color::cmyk(0.0, 0.2, 0.8, 0.1), "Gold", 1.0)])
        };
        assert_eq!(shown_gradient(&d, &to_gold("Cyan")), None);
        assert!(shown_gradient(&d, &to_gold("Harbor")).is_some(), "the same color under another name overprints");
    }

    #[test]
    fn a_spot_or_registration_tint_that_is_not_a_finite_number_prints_no_ink() {
        let d = gold_doc();
        let c = vectorcraft_color::cms::active();
        let look = Color::cmyk(0.25, 0.1, 0.8, 0.05);
        let ink = |link: Link| inks(&d, &c, &look, link, Intent::RelativeColorimetric);
        for t in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let spot = ink(Some(("Gold", t)));
            assert_eq!(spot, Inks { cmyk: [0.0; 4], spot: Some(("Gold".into(), 0.0)), registration: false }, "{t}");
            assert_eq!((spot.on_plate("Gold"), spot.on_plate("Cyan")), (0.0, 0.0), "{t}");
            let reg = ink(Some((REGISTRATION, t)));
            assert_eq!(reg, Inks { cmyk: [0.0; 4], spot: None, registration: true }, "{t}");
            assert_eq!((reg.on_plate("Gold"), reg.on_plate("Black")), (0.0, 0.0), "{t}");
            // A stop's process plates still print beside a spot tint that prints nothing.
            let stop = stop_inks(&d, &c, &look, Some(("Gold", t)), Some([0.25, 0.0, 0.4, 0.0]), Intent::RelativeColorimetric);
            assert_eq!((stop.cmyk, stop.on_plate("Gold")), ([0.25, 0.0, 0.4, 0.0], 0.0), "{t}");
        }
        // Finite tints outside 0..1 are clamped.
        assert_eq!(ink(Some(("Gold", 2.0))).on_plate("Gold"), 1.0);
        assert_eq!(ink(Some(("Gold", -1.0))).on_plate("Gold"), 0.0);
        assert_eq!(ink(Some((REGISTRATION, 2.0))).cmyk, [1.0; 4]);
        assert_eq!(ink(Some((REGISTRATION, -1.0))).cmyk, [0.0; 4]);
    }

    /// The process inks of a color are asked for only when it prints them.
    #[test]
    fn a_color_in_the_ink_of_its_link_is_not_separated() {
        let d = gold_doc();
        let own = [0.1, 0.2, 0.3, 0.4];
        let printed = |link: Link, plates: StopPlates| {
            let mut asked = 0;
            let separate = || {
                asked += 1;
                own
            };
            (stop_inks_with(&d, link, plates, separate), asked)
        };
        let process = Inks { cmyk: own, spot: None, registration: false };
        let registration = Inks { cmyk: [0.5; 4], spot: None, registration: true };
        for plates in [None, Some([0.25, 0.0, 0.4, 0.0])] {
            assert_eq!(printed(None, plates), (process.clone(), 1), "{plates:?}");
            assert_eq!(printed(Some(("Teal", 0.5)), plates), (process.clone(), 1), "a process swatch, {plates:?}");
            let spot = Inks { cmyk: plates.unwrap_or_default(), spot: Some(("Gold".into(), 0.5)), registration: false };
            assert_eq!(printed(Some(("Gold", 0.5)), plates), (spot, 0), "{plates:?}");
            assert_eq!(printed(Some((REGISTRATION, 0.5)), plates), (registration.clone(), 0), "{plates:?}");
        }
    }

    #[test]
    fn gradient_stops_pass_their_plates_and_freeform_points_are_visited() {
        let mut stop = GradientStop::new(0.0, Color::cmyk(0.25, 0.1, 0.8, 0.05));
        (stop.swatch, stop.tint, stop.plates) = (Some("Gold".into()), 0.5, Some([0.25, 0.0, 0.4, 0.0]));
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))]));
        let point = FreeformPoint::new(kurbo::Point::new(10.0, 10.0), Color::rgb(0.0, 1.0, 0.0));
        g.freeform = Some(Freeform { points: vec![point], ..Default::default() });
        let mut n = Node::path(
            NodeId(1),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
            crate::Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
        );
        let mut seen = vec![];
        let gray = Color::Gray { k: 0.5 };
        map_node_inks(&mut n, &mut |c, link, plates| {
            seen.push((*c, link.map(|(s, t)| (s.to_string(), t)), plates));
            gray
        });
        assert_eq!(
            seen,
            vec![
                (Color::cmyk(0.25, 0.1, 0.8, 0.05), Some(("Gold".to_string(), 0.5)), Some([0.25, 0.0, 0.4, 0.0])),
                (Color::rgb(1.0, 1.0, 1.0), None, None),
                (Color::rgb(0.0, 1.0, 0.0), None, None),
            ]
        );
        let Some(Paint::Gradient(g)) = n.appearance.fill().map(|f| f.paint.clone()) else { panic!("no gradient fill") };
        assert_eq!(g.gradient.stops[0].plates, Some([0.25, 0.0, 0.4, 0.0]), "mapping a colour keeps its plates");
        assert!(g.gradient.stops.iter().all(|s| s.color == gray));
        assert_eq!(g.freeform.map(|f| f.points[0].color), Some(gray), "the freeform point is mapped too");
    }

    /// A shadow with the blending mode `mode`.
    fn shadow(mode: &str) -> Effect {
        Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"mode": mode}), visible: true }
    }

    /// A square whose object, fill, stroke, shadow and fill's shadow blend with Difference.
    fn differing_square(id: u64) -> Node {
        let black = Paint::solid(Color::BLACK);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut n = Node::path(NodeId(id), square, Appearance::basic(black.clone(), black, 1.0));
        n.blend = BlendMode::Difference;
        for item in &mut n.appearance.items {
            match item {
                AppearanceItem::Fill(f) => {
                    f.blend = BlendMode::Difference;
                    f.effects.push(shadow("difference"));
                }
                AppearanceItem::Stroke(s) => s.blend = BlendMode::Difference,
            }
        }
        n.appearance.effects.push(shadow("difference"));
        n
    }

    /// The modes of `n`'s fill and stroke, in stack order.
    fn item_modes(n: &Node) -> Vec<BlendMode> {
        n.appearance.items.iter().map(AppearanceItem::blend).collect()
    }

    /// Every place that gives an object a mode counts while it shows. A mask, a member and a separable mode do not.
    #[test]
    fn an_object_blends_inks_together_with_a_nonseparable_mode_that_shows() {
        fn instance_with_shadow(n: &mut Node, visible: bool) {
            *n = Node::new(n.id, NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            n.appearance.items.push(AppearanceItem::Fill(crate::FillLayer {
                effects: vec![shadow("luminosity")],
                visible,
                ..crate::FillLayer::new(Paint::None)
            }));
        }

        /// Makes `n` an image with a fill that blends with Hue.
        fn image_with_fill(n: &mut Node) -> &mut crate::FillLayer {
            let image = crate::ImageObject {
                key: "photo".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            *n = Node::new(n.id, NodeKind::Image(Box::new(image)));
            n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            let fill = n.appearance.fill_mut().unwrap();
            fill.blend = BlendMode::Hue;
            fill
        }

        fn text_with_frame_shadow(n: &mut Node, kind: crate::TextKind) {
            let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "Ink", crate::CharStyle::default());
            text.kind = kind;
            let mut paint = differing_square(2).appearance.into_inner();
            paint.effects.push(shadow("hue"));
            text.type_path_paint = Some(Box::new(paint));
            *n = Node::new(n.id, NodeKind::Text(Box::new(text)));
        }

        fn rasterize_clear_fill(n: &mut Node) -> &mut crate::FillLayer {
            let fill = n.appearance.fill_mut().unwrap();
            fill.opacity = 0.0;
            fill.effects.push(Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true });
            fill
        }

        type Change = fn(&mut Node);
        let cases: [(&str, bool, Change); _] = [
            ("separable modes", false, |_| {}),
            ("the object", true, |n| n.blend = BlendMode::Hue),
            ("the stroke", true, |n| {
                let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("no stroke") };
                s.blend = BlendMode::Saturation;
            }),
            ("a hidden stroke", false, |n| {
                let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("no stroke") };
                (s.blend, s.visible) = (BlendMode::Saturation, false);
            }),
            ("a stroke at 0% opacity", false, |n| {
                let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("no stroke") };
                (s.blend, s.opacity) = (BlendMode::Saturation, 0.0);
            }),
            ("a stroke without a weight", false, |n| {
                let Some(AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() else { panic!("no stroke") };
                (s.blend, s.width) = (BlendMode::Saturation, 0.0);
            }),
            ("the object's shadow", true, |n| n.appearance.effects.push(shadow("(Color)"))),
            ("a hidden shadow", false, |n| n.appearance.effects.push(Effect { visible: false, ..shadow("color") })),
            ("a shadow at 0% opacity", false, |n| {
                let mut effect = shadow("luminosity");
                effect.params["opacity"] = serde_json::json!(0);
                n.appearance.effects.push(effect);
            }),
            ("the shadow of a fill", true, |n| {
                n.appearance.items[0].effects_mut().push(shadow("luminosity"));
            }),
            ("the shadow of a rasterized fill at 0% opacity", true, |n| {
                rasterize_clear_fill(n).effects.push(shadow("luminosity"));
            }),
            ("the rasterized fill's own mode at 0% opacity", true, |n| rasterize_clear_fill(n).blend = BlendMode::Hue),
            ("the shadow of an unpainted instance fill", true, |n| instance_with_shadow(n, true)),
            ("the shadow of a hidden instance fill", false, |n| instance_with_shadow(n, false)),
            ("the shadow of an instance stroke without a weight", true, |n| {
                instance_with_shadow(n, false);
                let mut stroke = crate::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
                stroke.effects.push(shadow("luminosity"));
                n.appearance.items.push(AppearanceItem::Stroke(stroke));
            }),
            ("the mode of an instance fill and the shadow of a lower one", false, |n| {
                instance_with_shadow(n, true);
                let black = Paint::solid(Color::BLACK);
                n.appearance.fill_mut().unwrap().paint = black.clone();
                n.appearance.items.push(AppearanceItem::Fill(crate::FillLayer { blend: BlendMode::Hue, ..crate::FillLayer::new(black) }));
            }),
            ("the fill of an image without a shape of its own", false, |n| image_with_fill(n).effects.push(shadow("hue"))),
            ("the fill of an image in a rectangle", true, |n| {
                let shape = Effect { id: "convertToShape.rectangle".into(), params: serde_json::json!({}), visible: true };
                image_with_fill(n).effects.push(shape);
            }),
            ("the mask", false, |n| {
                let mut art = differing_square(2);
                art.blend = BlendMode::Color;
                n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(art, true)));
            }),
            ("an area text frame", true, |n| {
                let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 60.0, 30.0));
                text_with_frame_shadow(n, crate::TextKind::Area { frame });
            }),
            ("stored frame paint on point text", false, |n| text_with_frame_shadow(n, crate::TextKind::Point)),
        ];
        for (what, together, change) in cases {
            let mut n = differing_square(1);
            change(&mut n);
            assert_eq!(blends_inks_together(&n), together, "{what}");
            let group = Node::group(NodeId(4), vec![Arc::new(n)]);
            assert!(!blends_inks_together(&group), "{what}: the group of the object has no mode of its own");
        }
    }

    #[test]
    fn a_tree_blends_on_a_spot_ink_with_the_modes_the_ink_takes() {
        let mut child = differing_square(1);
        child.appearance.effects.extend([shadow("multiply"), shadow("(Exclusion)")]);
        child.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(differing_square(2), true)));
        let mut inst = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], blend: Some(BlendMode::Exclusion), ..Default::default() }];
        let mut tree = Node::group(NodeId(4), vec![Arc::new(child), Arc::new(inst)]);
        tree.blend = BlendMode::Hue;

        tree_blends_on_spot_ink(&mut tree);

        assert_eq!(tree.blend, BlendMode::Normal);
        let children = tree.children().unwrap();
        assert_eq!(children[0].blend, BlendMode::Normal);
        assert_eq!(item_modes(&children[0]), [BlendMode::Normal; 2]);
        assert_eq!(children[0].appearance.effects, [shadow("normal"), shadow("multiply"), shadow("normal")], "Multiply blends spot inks");
        assert_eq!(children[0].appearance.fill().unwrap().effects, [shadow("normal")]);
        assert_eq!(children[1].extras().symbol_overrides[0].blend, Some(BlendMode::Normal));
        let mask = &children[0].extras().mask.as_ref().unwrap().art;
        assert_eq!(mask.blend, BlendMode::Difference, "an opacity mask is no plate");
    }

    #[test]
    fn a_type_paths_paints_blend_on_a_spot_ink_with_the_modes_the_ink_takes() {
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "Ink", crate::CharStyle::default());
        text.type_path_paint = Some(Box::new(differing_square(1).appearance.into_inner()));
        let mut n = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        tree_blends_on_spot_ink(&mut n);
        let NodeKind::Text(t) = &n.kind else { panic!("no text") };
        let paint = t.type_path_paint.as_deref().unwrap();
        assert_eq!(paint.items.iter().map(AppearanceItem::blend).collect::<Vec<_>>(), [BlendMode::Normal; 2]);
        assert_eq!(paint.effects, [shadow("normal")]);
    }

    #[test]
    fn art_drawn_in_its_own_colors_keeps_its_modes_on_a_spot_ink() {
        let mut n = differing_square(1);
        n.appearance.effects.push(shadow("exclusion"));
        // The first shadow is drawn with the art; the second one blends with the plate.
        node_blends_on_spot_ink(&mut n, &|effects| (effects.len() == 2).then_some(1));
        assert_eq!(n.blend, BlendMode::Normal, "the finished picture blends with the plate");
        assert_eq!(item_modes(&n), [BlendMode::Difference; 2]);
        assert_eq!(n.appearance.effects, [shadow("difference"), shadow("normal")]);
    }

    /// Only a CMYK document separates a solid color, and black ink alone at 100% stays plain black.
    #[test]
    fn a_solid_color_shows_in_its_inks_in_a_cmyk_document() {
        let (rgb, cmyk) = (Document::new(10.0, 10.0), Document::new_with_mode(10.0, 10.0, ColorMode::Cmyk));
        let ink = Color::cmyk(0.2, 0.4, 0.0, 1.0);
        for c in [Color::gray(0.5), Color::rgb(0.0, 0.0, 1.0), Color::lab(50.0, 70.0, -70.0), ink] {
            assert_eq!((shown_solid(&rgb, &c), shown_solid(&cmyk, &c)), (c, c.separated()));
        }
        // Gray, which shows as #000000 whatever black the working RGB space has.
        assert_eq!(shown_solid(&cmyk, &Color::gray(1.0)), Color::gray(1.0));
    }

    /// The pixels of a freeform gradient show the inks of its colors with `in_inks`, where points in
    /// different models also mix in inks, and the colors themselves without. An image of Lab points
    /// with more pixels than the cells they are separated in keeps its size.
    #[test]
    fn the_pixels_of_a_freeform_gradient_show_in_its_inks() {
        let b = Rect::new(0.0, 0.0, 100.0, 100.0);
        // The middle pixel of 101, halfway between a point of each color.
        let middle = |colors: [Color; 2], in_inks| {
            let points = [20.0, 80.0].into_iter().zip(colors).map(|(x, c)| FreeformPoint::new(Point::new(x, 50.0), c)).collect();
            let f = Freeform { points, ..Default::default() };
            let pixels = freeform_pixels(&f, b, 1.0, b, (101, 101), in_inks);
            assert_eq!(pixels.len(), 101 * 101 * 4);
            let at = (50 * 101 + 50) * 4;
            [0, 1, 2, 3].map(|i| pixels[at + i])
        };
        let apart = |a: [u8; 4], b: [u8; 4]| a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        let (gray, blue, lab) = (Color::gray(0.5), Color::rgb(0.0, 0.0, 1.0), Color::lab(50.0, 60.0, 40.0));
        for (colors, own, inks) in [
            ([gray; 2], gray, gray.separated()),
            ([blue; 2], blue, blue.separated()),
            ([lab; 2], lab, lab.separated()),
            ([Color::gray(1.0); 2], Color::BLACK, Color::BLACK),
        ] {
            for (in_inks, want) in [(false, own), (true, inks)] {
                let (got, want) = (middle(colors, in_inks), want.to_rgba8(1.0));
                assert!(apart(got, want) <= 3, "{colors:?}, in inks {in_inks}: {got:?}, not {want:?}");
            }
        }
        let [mut c, mut m, mut y, mut k] = gray.inks();
        for (ink, other) in [&mut c, &mut m, &mut y, &mut k].into_iter().zip(blue.inks()) {
            *ink = (*ink + other) / 2.0;
        }
        let (got, want) = (middle([gray, blue], true), Color::cmyk(c, m, y, k).to_rgba8(1.0));
        assert!(apart(got, want) <= 3, "two models: {got:?}, not {want:?}");
    }

    #[test]
    fn pixels_past_the_box_mix_the_inks_of_the_outer_cells() {
        let b = Rect::new(8.0, 8.0, 48.0, 48.0);
        let area = Rect::new(4.0, 27.5, 5.0, 28.5);
        let pixel = |colors: [Color; 2]| {
            // The pixel lies halfway between two cells on the left edge.
            let points = [(27.375, 1.0), (28.625, 0.5)]
                .into_iter()
                .zip(colors)
                .map(|((y, opacity), c)| FreeformPoint { opacity, spread: 0.0, ..FreeformPoint::new(Point::new(8.625, y), c) })
                .collect();
            freeform_pixels(&Freeform { points, ..Default::default() }, b, 1.0, area, (1, 1), true)
        };
        vectorcraft_color::cms::with_active(Arc::new(Cms::default()), || {
            let colors = [Color::BLACK, Color::rgb(0.0, 0.0, 1.0)];
            let [first, second] = with_ink_table(|| colors.map(|c| c.inks()));
            let [c, m, y, k] = std::array::from_fn(|i| (first[i] * 0.5 + second[i] * 0.25) / 0.75);
            assert_eq!(pixel(colors), Color::cmyk(c, m, y, k).to_rgba8(0.75));
            assert_eq!(pixel([Color::gray(1.0); 2]), Color::gray(1.0).to_rgba8(0.75));
        });
    }

    #[test]
    fn a_corner_of_the_lab_grid_samples_only_its_four_cells() {
        let b = Rect::new(0.0, 0.0, 64.0, 64.0);
        let area = Rect::new(0.5, 0.5, 1.5, 1.5);
        for size in [1, 2] {
            let mut sampled = Vec::new();
            let pixels = smoothed_inks(b, (64, 64), area, (size, size), |column, row| {
                sampled.push((column, row));
                ([0.0; 4], 1.0)
            });
            assert_eq!(sampled, [(0, 0), (1, 0), (0, 1), (1, 1)]);
            assert_eq!(pixels.len(), usize::from(size).pow(2) * 4);
        }
    }

    #[test]
    fn smoothing_inks_weights_the_cells_by_opacity() {
        let b = Rect::new(0.0, 0.0, 2.0, 1.0);
        let opaque = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let clear = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        let cells = [(clear.inks(), 0.0), (opaque.inks(), 1.0)];
        let pixels = smoothed_inks(b, (2, 1), b, (3, 1), |column, _| cells[column]);
        let (pixels, rest) = pixels.as_chunks::<4>();
        assert!(rest.is_empty());
        assert_eq!(pixels.len(), 3);
        assert_eq!(pixels[0][3], 0);
        assert_eq!(pixels[1], opaque.to_rgba8(0.5));
        assert_eq!(pixels[2], opaque.to_rgba8(1.0));
    }

    /// An image that reaches past the box of a gradient of Lab points has the pixels of the box as they
    /// are without that, and the colors at the box's edge past it.
    #[test]
    fn the_cells_of_lab_points_stay_on_the_box_when_the_image_reaches_past_it() {
        // A box of fewer cells than the most there can be, and one of more pixels than those.
        for (side, px) in [(20.0, 20_u16), (100.0, 100)] {
            let b = Rect::new(0.0, 0.0, side, side);
            let points = [(0.4, 80.0), (0.6, 20.0)].map(|(x, l)| FreeformPoint::new(Point::new(x * side, side / 2.0), Color::lab(l, 0.0, 0.0)));
            let f = Freeform { points: points.to_vec(), ..Default::default() };
            let own = freeform_pixels(&f, b, 1.0, b, (px, px), true);
            let wide = freeform_pixels(&f, b, 1.0, Rect::new(-3.0 * side, 0.0, side, side), (4 * px, px), true);
            let row = usize::from(px) * 4;
            assert_eq!((own.len(), wide.len()), (row * usize::from(px), 4 * row * usize::from(px)));
            let close = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1);
            for (own, wide) in own.chunks_exact(row).zip(wide.chunks_exact(4 * row)) {
                assert!(close(own, &wide[3 * row..]), "side {side}: the box's pixels changed");
                // The box's first pixel is no farther in than the center of its outer cell.
                assert!(close(&wide[..4], &own[..4]), "side {side}: the edge's color changes past the box");
            }
        }
    }

    #[test]
    fn a_dynamic_instances_own_fills_and_strokes_are_visited() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let spot = Paint::Solid { color: red, swatch: Some("Spot".into()), tint: 0.5 };
        let mut inst = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        inst.extras_mut().symbol_overrides = vec![
            SymbolOverride { path: vec![0], fill: Some(spot), stroke: Some(Paint::solid(red)), ..Default::default() },
            SymbolOverride { path: vec![1], opacity: Some(0.5), ..Default::default() },
        ];
        let mut links = vec![];
        map_node_colors(&mut inst, &mut |_, link| {
            links.push(link.map(|(s, t)| (s.to_string(), t)));
            blue
        });
        assert_eq!(links, vec![Some(("Spot".to_string(), 0.5)), None], "each override paint is visited once, with its link");
        let o = &inst.extras().symbol_overrides;
        assert_eq!(o[0].fill, Some(Paint::Solid { color: blue, swatch: Some("Spot".into()), tint: 0.5 }), "the link is kept");
        assert_eq!(o[0].stroke, Some(Paint::solid(blue)));
        assert_eq!((o[1].fill.as_ref(), o[1].stroke.as_ref()), (None, None), "an override without paint gets none");
    }
}
