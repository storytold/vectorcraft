use super::profile::{AngleProfile, PressureProfile, WidthProfile};
use super::stroke_style::{ArrowAlign, Arrowhead, Dash, LineCap, LineJoin, StrokeAlign};
use super::{BlendMode, Deserialize, Paint, Serialize};

/// A live effect in an appearance stack. Parameters are interpreted by `vectorcraft-effects`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    /// Stable id, e.g. `stylize.dropShadow`, `distort.roughen`, `path.offsetPath`, `warp.arc`.
    pub id: String,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default = "yes")]
    pub visible: bool,
}

impl Effect {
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
    pub fn new(paint: Paint) -> Self {
        Self { paint, opacity: 1.0, blend: BlendMode::Normal, visible: true, effects: vec![], overprint: false }
    }
}

/// One lane of an enhanced parallel line style. `offset` is signed relative to the path's
/// direction (positive to its left); absent attributes inherit the parent stroke.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SubLine {
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub offset: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint: Option<Paint>,
    /// An absent value inherits the parent dash; an empty pattern means solid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dash: Option<Dash>,
    /// An absent value inherits the parent cap; a lane of dots needs a round or projecting cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<LineCap>,
}

/// Maximum number of additional lanes attached to one parent stroke.
pub const MAX_SUB_LINES: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeLayer {
    pub paint: Paint,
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
    /// Arrowhead scale in percent (start, end).
    #[serde(default = "hundreds", skip_serializing_if = "is_hundreds")]
    pub arrow_scale: (f64, f64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<WidthProfile>,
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
    /// Additional lanes for a composite parallel line style; empty preserves legacy single strokes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_lines: Vec<SubLine>,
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

impl SubLine {
    /// Whether the lane is safe to use in rendering and bounds calculations.
    pub fn is_valid(&self) -> bool {
        self.offset.is_finite()
            && self.offset.abs() <= 10_000.0
            && self.width.is_none_or(|w| w.is_finite() && (0.0..=1000.0).contains(&w))
            && self.dash.as_ref().is_none_or(|d| d.pattern.len() <= 6 && d.pattern.iter().all(|v| v.is_finite() && *v >= 0.0) && d.offset.is_finite())
    }
}

impl StrokeLayer {
    pub fn new(paint: Paint, width: f64) -> Self {
        Self {
            paint,
            width,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.0,
            align: StrokeAlign::Center,
            dash: None,
            start_arrow: None,
            end_arrow: None,
            arrow_scale: (100.0, 100.0),
            profile: None,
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
            sub_lines: vec![],
        }
    }
    /// Whether the parent stroke or any valid lane has a positive, finite weight.
    pub fn has_positive_width(&self) -> bool {
        (self.width.is_finite() && self.width > 0.0)
            || self.sub_lines.iter().take(MAX_SUB_LINES).filter(|line| line.is_valid()).any(|line| {
                let width = line.width.unwrap_or(self.width);
                width.is_finite() && width > 0.0
            })
    }
    /// Whether the parent stroke or any valid lane paints visible art.
    pub fn paints_anything(&self) -> bool {
        self.visible
            && ((self.width.is_finite() && self.width > 0.0 && !self.paint.is_none())
                || self.sub_lines.iter().take(MAX_SUB_LINES).filter(|line| line.is_valid()).any(|line| {
                    let sub = self.sub_line_stroke(line);
                    sub.width.is_finite() && sub.width > 0.0 && !sub.paint.is_none()
                }))
    }
    /// Make an independent single-stroke lane from this style's shared stroke attributes.
    pub fn sub_line_stroke(&self, line: &SubLine) -> Self {
        let mut stroke = self.clone();
        stroke.sub_lines.clear();
        stroke.width = line.width.unwrap_or(self.width);
        stroke.paint = line.paint.clone().unwrap_or_else(|| self.paint.clone());
        if let Some(dash) = &line.dash {
            stroke.dash = Some(dash.clone());
        }
        if let Some(cap) = line.cap {
            stroke.cap = cap;
        }
        stroke
    }
    /// Parent paint and any explicit per-lane paint overrides.
    pub fn paints(&self) -> impl Iterator<Item = &Paint> {
        std::iter::once(&self.paint).chain(self.sub_lines.iter().take(MAX_SUB_LINES).filter_map(|line| line.paint.as_ref()))
    }
    /// Mutable parent paint and explicit per-lane overrides.
    pub fn paints_mut(&mut self) -> impl Iterator<Item = &mut Paint> {
        std::iter::once(&mut self.paint).chain(self.sub_lines.iter_mut().take(MAX_SUB_LINES).filter_map(|line| line.paint.as_mut()))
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
        let own = (side * miter.max(cap)).max(self.arrow_reach());
        self.sub_lines.iter().take(MAX_SUB_LINES).filter(|line| line.is_valid()).fold(own, |reach, line| {
            let sub = self.sub_line_stroke(line);
            reach.max(line.offset.abs() + sub.reach())
        })
    }
    /// The box an unplaced gradient on this stroke fits to (see [`stroke_paint_bounds`]).
    pub fn paint_bounds(&self, geometric: vectorcraft_geom::Rect) -> vectorcraft_geom::Rect {
        stroke_paint_bounds(geometric, self.width)
    }
    /// The gradient this stroke lays along or across its path: its linear or radial gradient
    /// paint when [`Self::gradient_mode`] isn't Within (freeform gradients always paint within).
    pub fn path_gradient(&self) -> Option<&vectorcraft_color::GradientPaint> {
        match &self.paint {
            Paint::Gradient(g)
                if self.gradient_mode != StrokeGradientMode::Within && g.gradient.kind != vectorcraft_color::GradientKind::Freeform =>
            {
                Some(g)
            }
            _ => None,
        }
    }
}

/// The box an unplaced gradient on a stroke of `width` fits to: the geometric bounds grown by half
/// the weight (object strokes and type strokes alike, on screen and in exports).
pub fn stroke_paint_bounds(geometric: vectorcraft_geom::Rect, width: f64) -> vectorcraft_geom::Rect {
    geometric.inflate(width / 2.0, width / 2.0)
}
