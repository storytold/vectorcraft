use super::profile::{AngleProfile, PressureProfile, WidthProfile};
use super::stroke_style::{ArrowAlign, Arrowhead, Dash, LineCap, LineJoin, StrokeAlign};
use super::{BlendMode, Deserialize, Paint, Serialize};

/// A live effect in an appearance stack. Parameters are interpreted by `vectorcraft-effects`.
///
/// Two effects are equal when they are the same effect with the same settings and both shown or both
/// hidden. A setting's number counts by its value ([`Effect::same_settings`]): a dialog stores a typed
/// whole number as `5` and an effect's defaults hold `5.0`, and both are one radius. Equal effects
/// draw the same.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Effect {
    /// Stable id, e.g. `stylize.dropShadow`, `distort.roughen`, `path.offsetPath`, `warp.arc`.
    pub id: String,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default = "yes")]
    pub visible: bool,
}

impl PartialEq for Effect {
    fn eq(&self, other: &Self) -> bool {
        self.visible == other.visible && self.same_settings(other)
    }
}

/// Are `a` and `b` one value of a setting? Numbers are equal by value, however each is stored (`5`
/// and `5.0`): effects read their numbers as floats. The comparison is exact: an integer past what
/// a float holds exactly equals only that integer. Lists and objects are equal part by part, and
/// every other value as it is stored: the text `"5"` is no number.
fn same_value(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || same_number(x, y),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_value(x, y)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(key, x)| y.get(key).is_some_and(|y| same_value(x, y))),
        _ => a == b,
    }
}

/// The `surface` of each map in the settings' `mapArt` list, as stored. It is the one number an
/// effect reads as an integer only: a classic 3D effect leaves out a map whose surface is stored as
/// a float (`1.0`), so there the two forms are different settings.
fn mapped_surfaces(params: &serde_json::Value) -> Option<Vec<Option<&serde_json::Value>>> {
    Some(params.get("mapArt")?.as_array()?.iter().map(|map| map.get("surface")).collect())
}

/// Are `a` and `b`, which are not equal as stored, one number: an integer and a float that is that
/// whole number exactly (`0` and `-0.0` too)?
fn same_number(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    let whole = |n: &serde_json::Number| n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from));
    let (int, float) = match (whole(a), whole(b)) {
        (Some(i), None) => (i, b.as_f64()),
        (None, Some(i)) => (i, a.as_f64()),
        // Two integers, or two floats: equal only as stored.
        _ => return false,
    };
    // Every whole float in an i128's range converts to it exactly; a larger one is no i64 or u64.
    float.is_some_and(|f| f.fract() == 0.0 && f.abs() < 1e30 && f as i128 == int)
}

impl Effect {
    /// Is `other` the same effect with the same settings, shown or hidden? Each setting is compared
    /// by its value, whichever way its numbers are stored (`5` or `5.0`), except the one whose two
    /// forms draw differently: the `surface` of a map directly in the settings' `mapArt` list.
    pub fn same_settings(&self, other: &Effect) -> bool {
        self.id == other.id && same_value(&self.params, &other.params) && mapped_surfaces(&self.params) == mapped_surfaces(&other.params)
    }

    /// Whether this effect gives an image's fill or stroke a shape to paint: it is a visible
    /// Convert to Shape or Outline Object.
    pub fn gives_image_shape(&self) -> bool {
        self.visible
            && matches!(
                self.id.as_str(),
                "convertToShape.rectangle" | "convertToShape.roundedRectangle" | "convertToShape.ellipse" | "path.outlineObject"
            )
    }
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FillLayer {
    pub paint: Paint,
    /// The original fill paint for a blend key on a separation plate.
    #[serde(skip)]
    pub plate_source: Option<Box<Paint>>,
    /// Transient source inks retained while exporting generated art. Copies keep attribution
    /// independently of object ids; serialization and paint evaluation leave it out.
    #[serde(skip)]
    pub source_inks: super::PaintSources,
    #[serde(default = "one", skip_serializing_if = "crate::skip::is_one")]
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub blend: BlendMode,
    #[serde(default = "yes", skip_serializing_if = "crate::skip::is_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Overprint Fill: on press the fill's inks print over the inks below instead of knocking
    /// them out (Overprint Preview and Separations Preview show it).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub overprint: bool,
}

impl FillLayer {
    pub(super) fn drawing_gradients_mut(&mut self) -> impl Iterator<Item = &mut vectorcraft_color::GradientPaint> {
        std::iter::once(&mut self.paint).chain(self.plate_source.as_deref_mut()).filter_map(|paint| match paint {
            Paint::Gradient(gradient) => Some(&mut **gradient),
            _ => None,
        })
    }

    pub fn new(paint: Paint) -> Self {
        Self {
            paint,
            plate_source: None,
            source_inks: None,
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            effects: vec![],
            overprint: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeLayer {
    pub paint: Paint,
    /// Transient source inks retained while exporting generated art. Copies keep attribution
    /// independently of object ids; serialization and paint evaluation leave it out.
    #[serde(skip)]
    pub source_inks: super::PaintSources,
    /// The source paint when a print plate separates the colors generated by this brush.
    #[serde(skip)]
    pub plate_source: Option<Box<Paint>>,
    /// Transient owner of a linked brush. Its name stays local to that file.
    #[serde(skip)]
    pub brush_placement: Option<std::sync::Arc<str>>,
    /// Weight in points.
    pub width: f64,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub cap: LineCap,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub join: LineJoin,
    #[serde(default = "ten", skip_serializing_if = "is_ten")]
    pub miter_limit: f64,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub align: StrokeAlign,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dash: Option<Dash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_arrow: Option<Arrowhead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_arrow: Option<Arrowhead>,
    /// The subpath whose end has the end arrowhead, counted through the path's subpaths in order
    /// (a compound path's members one after another) without its open lone anchors. `None`, or an
    /// index past them: the last subpath. The steps of a blend set it where the subpaths of the two
    /// heads cannot be first and last. Like the pressure, it stays with this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_arrow_subpath: Option<usize>,
    /// Arrowhead scale in percent (start, end).
    #[serde(default = "hundreds", skip_serializing_if = "is_hundreds")]
    pub arrow_scale: (f64, f64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<WidthProfile>,
    /// Where the width profile starts along a closed subpath, as a fraction `0..1` of its length.
    /// Zero starts at the subpath's first anchor; open subpaths ignore it.
    #[serde(default, deserialize_with = "deserialize_profile_start", skip_serializing_if = "crate::skip::is_default")]
    pub profile_start: f64,
    /// Brush applied to the stroke (by brush name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<String>,
    /// This stroke's own brush settings (the Brushes panel's Options of Selected Object): brush
    /// definition fields, by their `brush.options` names, that replace the brush's values on this
    /// stroke only. Empty: the stroke draws the brush as it is. `vectorcraft-brush` reads them.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub brush_options: serde_json::Map<String, serde_json::Value>,
    #[serde(default = "one", skip_serializing_if = "crate::skip::is_one")]
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub blend: BlendMode,
    #[serde(default = "yes", skip_serializing_if = "crate::skip::is_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Arrowhead placement at both ends.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub arrow_align: ArrowAlign,
    /// Overprint Stroke (see [`FillLayer::overprint`]).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub overprint: bool,
    /// How a gradient paint maps onto the stroke (within, along or across it).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub gradient_mode: StrokeGradientMode,
    /// The pen pressure the stroke was drawn with (Paintbrush with a tablet): pressure-sensitive
    /// brushes vary with it. It belongs to this path's shape, so appearances copied to other
    /// art leave it behind ([`Appearance::without_pressure`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<PressureProfile>,
    /// How far the pen leaned from upright along the stroke (Paintbrush with a tablet that reads
    /// tilt): 0 upright to 1 lying flat (90°). Brushes with Tilt variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt: Option<PressureProfile>,
    /// Which way the pen leaned along the stroke, in degrees counter-clockwise on the page from the
    /// x axis. Brushes with Bearing variation vary with it. Like the pressure, it stays with this
    /// path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing: Option<AngleProfile>,
    /// How far the pen's barrel was turned along the stroke, in degrees counter-clockwise (a pen
    /// that reads barrel rotation). Brushes with Rotation variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<AngleProfile>,
    /// Where the finger wheel of an airbrush pen was set along the stroke: 0 at one end of its
    /// travel to 1 at the other. Brushes with Stylus Wheel variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel: Option<PressureProfile>,
}

/// How a gradient on a stroke is laid out (the Gradient panel's Stroke buttons). Saved by variant
/// name: new modes are appended, never renamed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StrokeGradientMode {
    /// Placed on the page like a fill's gradient and seen through the stroke.
    #[default]
    Within,
    /// From the start of each subpath to its end, following the path.
    Along,
    /// From the stroke's left edge to its right edge (left of the path's direction), all along it.
    Across,
}

impl StrokeGradientMode {
    pub const ALL: [StrokeGradientMode; 3] = [StrokeGradientMode::Within, StrokeGradientMode::Along, StrokeGradientMode::Across];
    /// The name commands use (`within`, `along`, `across`).
    pub fn name(self) -> &'static str {
        match self {
            StrokeGradientMode::Within => "within",
            StrokeGradientMode::Along => "along",
            StrokeGradientMode::Across => "across",
        }
    }
    /// Parse a mode name (any case).
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(s))
    }
}

fn ten() -> f64 {
    10.0
}

fn hundreds() -> (f64, f64) {
    (100.0, 100.0)
}

fn is_ten(v: &f64) -> bool {
    *v == 10.0
}

fn is_hundreds(v: &(f64, f64)) -> bool {
    *v == (100.0, 100.0)
}

impl StrokeLayer {
    pub(super) fn drawing_gradients_mut(&mut self) -> impl Iterator<Item = &mut vectorcraft_color::GradientPaint> {
        std::iter::once(&mut self.paint).chain(self.plate_source.as_deref_mut()).filter_map(|paint| match paint {
            Paint::Gradient(gradient) => Some(&mut **gradient),
            _ => None,
        })
    }

    pub fn new(paint: Paint, width: f64) -> Self {
        Self {
            paint,
            source_inks: None,
            plate_source: None,
            brush_placement: None,
            width,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.0,
            align: StrokeAlign::Center,
            dash: None,
            start_arrow: None,
            end_arrow: None,
            end_arrow_subpath: None,
            arrow_scale: (100.0, 100.0),
            profile: None,
            profile_start: 0.0,
            brush: None,
            brush_options: serde_json::Map::new(),
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            effects: vec![],
            arrow_align: ArrowAlign::Extend,
            overprint: false,
            gradient_mode: StrokeGradientMode::Within,
            pressure: None,
            tilt: None,
            bearing: None,
            rotation: None,
            wheel: None,
        }
    }
    /// The index of the subpath, of a path's `count`, whose end has the end arrowhead
    /// ([`Self::end_arrow_subpath`]). The start arrowhead is always on the first.
    pub fn end_arrow_index(&self, count: usize) -> usize {
        self.end_arrow_subpath.filter(|&i| i < count).unwrap_or(count.saturating_sub(1))
    }
    /// The least weight an arrowhead is drawn at, in points ([`Self::arrow_weight`]).
    pub const LEAST_ARROW_WEIGHT: f64 = 0.25;
    /// Weight of the start (`end == false`) or end arrowhead: stroke weight × its scale, at least
    /// [`Self::LEAST_ARROW_WEIGHT`]. A head of weight `hw` fits a box about `4·hw` long and wide (see
    /// [`Arrowhead::reach`] and [`Arrowhead::half_width`]).
    pub fn arrow_weight(&self, end: bool) -> f64 {
        let pct = if end { self.arrow_scale.1 } else { self.arrow_scale.0 };
        (self.width * pct / 100.0).max(Self::LEAST_ARROW_WEIGHT)
    }
    /// How far the start (`end == false`) or end arrowhead can reach from its end point (0
    /// without one): the head's diagonal, or with [`ArrowAlign::Extend`] its length, plus the cap.
    pub fn head_reach(&self, end: bool) -> f64 {
        let head = if end { &self.end_arrow } else { &self.start_arrow };
        // A custom head can paint in front of its tip, which Extend puts past the end point.
        let reach = |k: &Arrowhead| if self.arrow_align == ArrowAlign::Extend { k.reach().max(k.length()) } else { k.reach() };
        head.as_ref().map_or(0.0, |k| reach(k) * self.arrow_weight(end) + self.width / 2.0)
    }
    /// How far the arrowheads can reach from the path's end points (0 without heads).
    pub fn arrow_reach(&self) -> f64 {
        self.head_reach(false).max(self.head_reach(true))
    }
    /// The widest the width profile makes the stroke, as a factor of its weight (1 without one).
    pub fn profile_max(&self) -> f64 {
        self.profile.as_ref().and_then(|p| p.points.iter().map(|&(_, l, r)| l.max(r)).reduce(f64::max)).unwrap_or(1.0).max(0.0)
    }
    /// [`Self::profile_start`] wrapped into `[0, 1)`, returning `0.0` when there is no profile or
    /// the offset is non-finite.
    pub fn profile_start_norm(&self) -> f64 {
        if self.profile.is_none() {
            return 0.0;
        }
        normalize_profile_start(self.profile_start)
    }
    /// Map a subpath arc-length fraction `path_t` (`0..=1`) to its width-profile coordinate.
    /// Open subpaths ignore [`Self::profile_start`].
    pub fn profile_t(&self, path_t: f64, closed: bool) -> f64 {
        let start = if closed { self.profile_start_norm() } else { 0.0 };
        if start == 0.0 {
            return path_t;
        }
        let u = (path_t - start).rem_euclid(1.0);
        if u >= 1.0 - 1e-12 { 0.0 } else { u }
    }
    /// Map a width-profile coordinate `profile_t` (`0..=1`) to its subpath arc-length fraction
    /// using normalized offset `start` (`0..1`).
    pub fn shift_path_t(profile_t: f64, start: f64) -> f64 {
        if start == 0.0 {
            return profile_t;
        }
        let p = (profile_t + start).rem_euclid(1.0);
        if p >= 1.0 - 1e-12 { 0.0 } else { p }
    }
    /// Map a width-profile coordinate `profile_t` (`0..=1`) to its arc-length fraction on the
    /// subpath. Open subpaths ignore [`Self::profile_start`].
    pub fn path_t(&self, profile_t: f64, closed: bool) -> f64 {
        let start = if closed { self.profile_start_norm() } else { 0.0 };
        Self::shift_path_t(profile_t, start)
    }
    /// (left, right) factors of `profile` at subpath fraction `path_t`. At a closed subpath's
    /// shifted seam that is the wider of the one-sided widths the outline draws either side of it
    /// (the profile's end coming in, its start going out), not an end point neither side uses;
    /// positions just before or after the seam stay on their own side.
    pub fn profile_width_at(&self, profile: &WidthProfile, path_t: f64, closed: bool) -> (f64, f64) {
        if closed {
            let start = self.profile_start_norm();
            let raw = path_t - start;
            let signed = raw - raw.round();
            if signed.abs() <= 1e-12 {
                let ((bl, br), (al, ar)) = profile.seam_limits();
                return (bl.max(al), br.max(ar));
            }
            if start != 0.0 {
                let u = if signed < 0.0 { (1.0 + signed).min(1.0 - 1e-12) } else { signed.max(1e-12) };
                return profile.at(u);
            }
        }
        profile.at(self.profile_t(path_t, closed))
    }
    /// The stroke's body across a path that is `closed` or open: how far it reaches from the path
    /// at full width (half the weight centred; the whole weight on one side when aligned inside or
    /// outside a closed path, which open paths ignore), and for aligned strokes which side it
    /// paints (`Some(true)`: inside).
    pub fn body(&self, closed: bool) -> (f64, Option<bool>) {
        match self.align {
            StrokeAlign::Outside if closed => (self.width, Some(false)),
            StrokeAlign::Inside if closed => (self.width, Some(true)),
            _ => (self.width / 2.0, None),
        }
    }
    /// How far the body paints outside a path that is `closed` or open, at the profile's widest.
    pub fn side_reach(&self, closed: bool) -> f64 {
        match self.body(closed) {
            (_, Some(true)) => 0.0,
            (half, _) => half * self.profile_max(),
        }
    }
    /// The farthest this stroke can paint from any path: its body, miter spikes up to the miter
    /// limit, projecting caps' corners and the arrowheads ([`Appearance::outset`]).
    pub fn reach(&self) -> f64 {
        let side = self.side_reach(true).max(self.side_reach(false));
        let miter = if self.join == LineJoin::Miter { self.miter_limit.max(1.0) } else { 1.0 };
        let cap = if self.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
        (side * miter.max(cap)).max(self.arrow_reach()) + self.paint.contour_outset()
    }
    /// The box an unplaced gradient on this stroke fits to (see [`stroke_paint_bounds`]).
    pub fn paint_bounds(&self, geometric: craft_geom::Rect) -> craft_geom::Rect {
        stroke_paint_bounds(geometric, self.width)
    }
    /// The gradient this stroke lays along or across its path: its linear or radial gradient
    /// paint when [`Self::gradient_mode`] isn't Within. Freeform and contour gradients use the
    /// stroke's outline.
    pub fn path_gradient(&self) -> Option<&vectorcraft_color::GradientPaint> {
        match &self.paint {
            Paint::Gradient(g)
                if self.gradient_mode != StrokeGradientMode::Within
                    && !matches!(g.gradient.kind, vectorcraft_color::GradientKind::Freeform | vectorcraft_color::GradientKind::Contour) =>
            {
                Some(g)
            }
            _ => None,
        }
    }
}

/// Wrap `profile_start` into `[0, 1)`, treating non-finite or seam-adjacent values as `0.0`.
pub fn normalize_profile_start(raw: f64) -> f64 {
    if !raw.is_finite() {
        return 0.0;
    }
    let s = raw.rem_euclid(1.0);
    if s >= 1.0 - 1e-12 || s <= 1e-12 { 0.0 } else { s }
}

fn deserialize_profile_start<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(normalize_profile_start(<f64 as Deserialize>::deserialize(d)?))
}

/// The box an unplaced gradient on a stroke of `width` fits to: the geometric bounds grown by half
/// the weight (object strokes and type strokes alike, on screen and in exports).
pub fn stroke_paint_bounds(geometric: craft_geom::Rect, width: f64) -> craft_geom::Rect {
    geometric.inflate(width / 2.0, width / 2.0)
}
