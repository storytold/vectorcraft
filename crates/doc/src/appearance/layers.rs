use super::profile::{AngleProfile, PressureProfile, WidthProfile};
use super::stroke_style::{ArrowAlign, Arrowhead, Dash, LineCap, LineJoin, StrokeAlign};
use super::wire::read_buffered;
use super::{BlendMode, Deserialize, Paint, Serialize};

/// A live effect in an appearance stack. Parameters are interpreted by `vectorcraft-effects`.
///
/// Two effects are equal when they are the same effect with the same settings and both shown or both
/// hidden. A setting's number counts by its value ([`Effect::same_settings`]): a dialog stores a typed
/// whole number as `5` and an effect's defaults hold `5.0`, and both are one radius. On one object,
/// equal effects draw the same.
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
    /// Is `other` the same effect with the same settings? Whether either is shown is left aside, unlike
    /// in `==`. Each setting is compared
    /// by its value, whichever way its numbers are stored (`5` or `5.0`), except the one whose two
    /// forms draw differently: the `surface` of a map directly in the settings' `mapArt` list.
    pub fn same_settings(&self, other: &Self) -> bool {
        self.id == other.id && same_value(&self.params, &other.params) && mapped_surfaces(&self.params) == mapped_surfaces(&other.params)
    }

    /// Whether this visible effect can create pixels without painted input. SVG filters also
    /// require validation by the effect evaluator.
    pub fn paints_without_input(&self) -> bool {
        self.visible
            && (self.id == "svg.filter"
                || (self.id == "rasterize"
                    && self.params.get("background").and_then(serde_json::Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("white"))))
    }

    /// Whether this is a visible Rasterize effect with Create Clipping Mask.
    pub(crate) fn clips_to_outline(&self) -> bool {
        self.visible && self.id == "rasterize" && crate::random_transform::flag(&self.params, "clippingMask", false)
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

    /// Whether the group of an object's art carries this effect of the object, for an object that is
    /// no group or layer (type, a symbol instance, a path drawn as pieces). A visible Pathfinder
    /// effect would combine the pieces of the art in the group, so it stays off it: it does nothing on
    /// such an object, and the outlines of type are already what it makes of the letters
    /// ([`crate::Node::combines_letters`]). With a 3D effect it combines the faces of any object but a
    /// symbol instance, and the group carries it ([`crate::Node::effects_as_group`]).
    pub fn goes_on_art(&self) -> bool {
        !(self.visible && self.id.starts_with("pathfinder."))
    }

    /// Whether this Pathfinder effect has the parameter that applies it after the fills and strokes of
    /// its group.
    pub fn is_after_paint(&self) -> bool {
        self.params.get("afterPaint").and_then(serde_json::Value::as_bool) == Some(true)
    }

    /// Whether this is a Subtract or Minus Back that applies after the paint, which leaves the members
    /// as they are.
    pub fn leaves_members(&self) -> bool {
        matches!(self.id.as_str(), "pathfinder.subtract" | "pathfinder.minusBack") && self.is_after_paint()
    }

    /// Whether this effect and `other` are one row of a selection of several objects: they are equal,
    /// leaving aside the `onArt` of an effect that takes it ([`takes_on_art`]), which a new effect
    /// has on for a path and not for type or a group.
    pub fn same_row(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        if self.id != other.id || self.visible != other.visible || !takes_on_art(&self.id) {
            return false;
        }
        // An effect saved without parameters has null for them.
        let (a, b) = (&self.params, &other.params);
        if ![a, b].iter().all(|params| params.is_object() || params.is_null()) {
            return false;
        }
        let rest = |params: &serde_json::Value| params.as_object().map_or(0, |params| params.keys().filter(|key| *key != ON_ART).count());
        let same = |(key, value): (&String, &serde_json::Value)| key == ON_ART || b.get(key).is_some_and(|other| same_value(value, other));
        rest(a) == rest(b) && a.as_object().into_iter().flatten().all(same)
    }
}

/// The option of Outline Stroke, Scribble and Convert to Shape with which they work on what an
/// object's fills and strokes draw instead of on its path. An effect without it has it off.
pub const ON_ART: &str = "onArt";

/// Does effect `id` read [`ON_ART`]?
pub fn takes_on_art(id: &str) -> bool {
    matches!(id, "path.outlineStroke" | "stylize.scribble") || id.starts_with("convertToShape.")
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
    /// The inks of a piece of a gradient mesh that one swatch link can't hold, kept while a
    /// separation is prepared ([`super::with_mesh_inks`]). Never saved.
    #[serde(skip)]
    pub mesh_inks: Option<std::sync::Arc<super::MeshInks>>,
    /// The gradient mesh this piece comes from, kept during [`super::with_mesh_sources`]. Never saved.
    #[serde(skip)]
    pub mesh_source: Option<std::sync::Arc<super::MeshSource>>,
    #[serde(default = "one", deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_one")]
    pub opacity: f32,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub blend: BlendMode,
    #[serde(default = "yes", skip_serializing_if = "crate::skip::is_true")]
    pub visible: bool,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Overprint Fill: on press the fill's inks print over the inks below instead of knocking
    /// them out (Overprint Preview and Separations Preview show it).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub overprint: bool,
    /// Whether `blend` is Darken in place of Normal because the fill overprints, in a document as
    /// it is drawn or printed ([`crate::overprint::darken_overprints`]). Never saved.
    #[serde(skip)]
    pub darkened: bool,
    /// What Don't Fill Open Paths did with this fill in a document as it is drawn
    /// ([`crate::Document::with_open_fills_hidden`]). Never saved.
    #[serde(skip)]
    pub open: crate::open_fills::OpenFill,
    /// The subpaths that this fill paints, where its path no longer tells them. Never saved.
    #[serde(skip)]
    pub part: Option<std::sync::Arc<crate::open_fills::FillPart>>,
    /// Hidden where a clipping path or its pieces draw Crop Marks without this fill, but still used to
    /// place the marks, so that they go around what the fill's own effects make it paint. Never saved.
    #[serde(skip)]
    pub measure_for_marks: bool,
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
            mesh_inks: None,
            mesh_source: None,
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            effects: vec![],
            overprint: false,
            darkened: false,
            open: Default::default(),
            part: None,
            measure_for_marks: false,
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
    /// The transform from the coordinates of the placed file named by [`Self::brush_placement`] to
    /// those of the path: the brush art is made in the file's coordinates, as the canvas draws the
    /// file, and then transformed. It does nothing without a placement, and is never saved.
    #[serde(skip)]
    pub brush_space: Option<Box<craft_geom::Affine>>,
    /// Hidden in the fills of a clipping path, in the region that clipping type gives, or where a plate
    /// is drawn without the stroke ([`crate::overprint::leave_out_item`]), but still used for stroke bounds.
    #[serde(skip)]
    pub measure_in_clip_fill: bool,
    /// Hidden on a piece of a clipping path, or a group of its pieces, that is there for Crop Marks alone,
    /// but still used for visual bounds, so that the marks go around what the stroke paints.
    #[serde(skip)]
    pub measure_for_marks: bool,
    /// Weight in points.
    pub width: f64,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub cap: LineCap,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub join: LineJoin,
    #[serde(default = "ten", deserialize_with = "read_miter_limit", skip_serializing_if = "is_ten")]
    pub miter_limit: f64,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub align: StrokeAlign,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub dash: Option<Dash>,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub start_arrow: Option<Arrowhead>,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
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
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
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
    /// stroke only, and an Art brush's `art_scale`, the scale and guides a path of a `.ai` file has
    /// apart from its brush's. Empty: the stroke draws the brush as it is. `vectorcraft-brush` reads
    /// them.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub brush_options: serde_json::Map<String, serde_json::Value>,
    /// Whether a supporting brush uses the stroke's width profile as its size source.
    /// Older files omit this flag and continue using the brush's own size source.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub brush_uses_width_profile: bool,
    #[serde(default = "one", deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_one")]
    pub opacity: f32,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub blend: BlendMode,
    #[serde(default = "yes", skip_serializing_if = "crate::skip::is_true")]
    pub visible: bool,
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Arrowhead placement at both ends.
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub arrow_align: ArrowAlign,
    /// Overprint Stroke (see [`FillLayer::overprint`]).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub overprint: bool,
    /// Whether `blend` is Darken because the stroke overprints (see [`FillLayer::darkened`]).
    #[serde(skip)]
    pub darkened: bool,
    /// How a gradient paint maps onto the stroke (within, along or across it).
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "crate::skip::is_default")]
    pub gradient_mode: StrokeGradientMode,
    /// The pen pressure the stroke was drawn with (Paintbrush with a tablet): pressure-sensitive
    /// brushes vary with it. It belongs to this path's shape, so appearances copied to other
    /// art leave it behind ([`Appearance::without_pressure`]).
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub pressure: Option<PressureProfile>,
    /// How far the pen leaned from upright along the stroke (Paintbrush with a tablet that reads
    /// tilt): 0 upright to 1 lying flat (90°). Brushes with Tilt variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub tilt: Option<PressureProfile>,
    /// Which way the pen leaned along the stroke, in degrees counter-clockwise on the page from the
    /// x axis. Brushes with Bearing variation vary with it. Like the pressure, it stays with this
    /// path.
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub bearing: Option<AngleProfile>,
    /// How far the pen's barrel was turned along the stroke, in degrees counter-clockwise (a pen
    /// that reads barrel rotation). Brushes with Rotation variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
    pub rotation: Option<AngleProfile>,
    /// Where the finger wheel of an airbrush pen was set along the stroke: 0 at one end of its
    /// travel to 1 at the other. Brushes with Stylus Wheel variation vary with it. Like the
    /// pressure, it stays with this path.
    #[serde(default, deserialize_with = "read_buffered", skip_serializing_if = "Option::is_none")]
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
            brush_space: None,
            measure_in_clip_fill: false,
            measure_for_marks: false,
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
            brush_uses_width_profile: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            effects: vec![],
            arrow_align: ArrowAlign::Extend,
            overprint: false,
            darkened: false,
            gradient_mode: StrokeGradientMode::Within,
            pressure: None,
            tilt: None,
            bearing: None,
            rotation: None,
            wheel: None,
        }
    }
    /// Keeps the numbers an importer reads for a stroke within the ranges a character's stroke
    /// takes ([`crate::CharStyle::check_ranges`]), and the opacity within 0 to 1: the weight at most
    /// [`crate::MAX_COORD`], the miter limit ([`miter_limit_in_range`]) and the dashes
    /// ([`Dash::in_range`]). A saved document holds only finite numbers. Numbers within their
    /// ranges stay as they are; a weight that is not a number becomes 0.
    pub fn keep_in_range(&mut self) {
        self.width = stroke_width_in_range(self.width);
        self.miter_limit = miter_limit_in_range(self.miter_limit);
        self.dash = self.dash.take().and_then(Dash::in_range);
        self.opacity = if self.opacity.is_nan() { 1.0 } else { self.opacity.clamp(0.0, 1.0) };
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
    /// Clear the per-stroke settings that belong to the previously applied brush.
    pub fn clear_brush_options(&mut self) {
        self.brush_options.clear();
        self.brush_uses_width_profile = false;
    }

    /// Change the profile and let compatible brushes take their size from this explicit edit.
    pub fn set_width_profile(&mut self, profile: Option<WidthProfile>) {
        if self.profile.is_none() || profile.is_none() {
            self.profile_start = 0.0;
        }
        self.brush_uses_width_profile = profile.is_some();
        self.profile = profile;
    }

    /// The widest the width profile makes the stroke, as a factor of its weight (1 without one).
    pub fn profile_max(&self) -> f64 {
        self.profile.as_ref().and_then(|p| p.points.iter().map(|&(_, l, r)| l.max(r)).reduce(f64::max)).unwrap_or(1.0).max(0.0)
    }
    /// The stroke's weight, times the most its brush widens with the width points it follows. The
    /// room left for brush art is measured from it.
    pub fn brush_weight(&self) -> f64 {
        self.width * if self.brush_uses_width_profile { self.profile_max().max(1.0) } else { 1.0 }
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
        self.reach_with_spikes(self.join == LineJoin::Miter)
    }
    /// [`Self::reach`], without the miter spikes of a brushed stroke: its brush draws in place of its line.
    pub(crate) fn reach_beside_brush_art(&self) -> f64 {
        self.reach_with_spikes(self.join == LineJoin::Miter && self.brush.is_none())
    }
    fn reach_with_spikes(&self, spikes: bool) -> f64 {
        let side = self.side_reach(true).max(self.side_reach(false));
        let miter = if spikes { self.miter_limit.max(1.0) } else { 1.0 };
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

/// `width`, a stroke weight, within 0 to [`crate::MAX_COORD`]: 0 when it is not a number.
pub fn stroke_width_in_range(width: f64) -> f64 {
    if width.is_nan() { 0.0 } else { width.clamp(0.0, crate::MAX_COORD) }
}

/// `limit`, a miter limit, within [`crate::text::CHAR_MITER_LIMIT`], the range the Stroke panel
/// takes: the default, 10, when it is not a number.
pub fn miter_limit_in_range(limit: f64) -> f64 {
    if limit.is_nan() { ten() } else { limit.clamp(*crate::text::CHAR_MITER_LIMIT.start(), *crate::text::CHAR_MITER_LIMIT.end()) }
}

/// Reads a miter limit. JSON holds an infinite one as null, which reads as the largest limit of
/// the range.
pub(crate) fn read_miter_limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(*crate::text::CHAR_MITER_LIMIT.end()))
}

fn deserialize_profile_start<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(normalize_profile_start(<f64 as Deserialize>::deserialize(d)?))
}

/// The box an unplaced gradient on a stroke of `width` fits to: the geometric bounds grown by half
/// the weight (object strokes and type strokes alike, on screen and in exports).
pub fn stroke_paint_bounds(geometric: craft_geom::Rect, width: f64) -> craft_geom::Rect {
    geometric.inflate(width / 2.0, width / 2.0)
}
