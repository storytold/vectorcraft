//! Symbolism tools (Symbol Sprayer, Shifter, Scruncher, Sizer, Spinner, Stainer, Screener,
//! Styler) and the brush-aware Paintbrush.
//!
//! Symbolism gestures preview one command (`symbol.spray` / `symbol.adjust`) with every point of
//! the drag so far, re-applied on the interaction snapshot, and commit on release — one undo
//! step, replayable from the journal. The Paintbrush wraps the freehand gesture tool and turns its
//! `path.freehand` previews into `brush.freehand` when a brush is current (tool option `brush`,
//! else the document's current brush).

use std::sync::Arc;

use craft_geom::{Point, Shape};
use serde_json::{Value, json};
use vectorcraft_brush::{Brush, BrushLookup, Variation};
use vectorcraft_doc::{NodeId, NodeKind, StrokeLayer};

use crate::draw2::{FEEDBACK, GestureTool};
use crate::{Action, Cursor, MAX_STROKE_SAMPLES, Mods, Overlay, PointerEvent, PointerKind, TipRing, Tool, ToolContext, ToolKey, previews_at};

/// Create a symbolism tool or the brush-aware Paintbrush (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "paintbrush" => Box::new(BrushPaintTool::default()),
        "symbolSprayer" | "symbolShifter" | "symbolScruncher" | "symbolSizer" | "symbolSpinner" | "symbolStainer" | "symbolScreener"
        | "symbolStyler" => Box::new(SymbolismTool::new(id)),
        _ => return None,
    })
}

/// The values of Method in the Symbolism Tools Options.
pub const METHODS: [&str; 3] = ["userDefined", "average", "random"];

/// The values of each Symbol Sprayer option in the Symbolism Tools Options.
pub const SPRAY_MODES: [&str; 2] = ["average", "userDefined"];

/// The Symbol Sprayer options: (tool option, key in `symbol.spray`'s `attributes`).
pub const SPRAY_ATTRIBUTES: [(&str, &str); 6] = [
    ("sprayScrunch", "scrunch"),
    ("spraySize", "size"),
    ("spraySpin", "spin"),
    ("sprayScreen", "screen"),
    ("sprayStain", "stain"),
    ("sprayStyle", "style"),
];

pub struct SymbolismTool {
    id: &'static str,
    /// The drag's points, each with its pen pressure (0..1).
    points: Vec<(Point, f64)>,
    /// How many points the last preview had ([`previews_at`] thins previews of a long drag).
    previewed: usize,
    active: bool,
    hover: Option<Point>,
    alt: bool,
    /// Shift was held when the drag began (the Shifter, Sizer, Stainer and Styler have a Shift form).
    shift: bool,
    /// Brush diameter in points.
    pub diameter: f64,
    /// 1..10.
    pub intensity: f64,
    /// Symbol set density 1..10 (Sprayer).
    pub density: f64,
    /// Symbol to spray (None = the document's current symbol).
    pub symbol: Option<String>,
    /// Graphic style for the Styler (None = the document's first non-default style).
    pub style: Option<String>,
    /// Use Pressure Pen: each point's pen pressure is the intensity there.
    pub use_pressure: bool,
    /// Method of the Scruncher, Sizer, Spinner, Stainer, Screener and Styler: one of [`METHODS`].
    pub method: &'static str,
    /// Show Brush Size and Intensity: the brush outline follows the pointer.
    pub show_brush: bool,
    /// The Symbol Sprayer options, in the order of [`SPRAY_ATTRIBUTES`]: each one of [`SPRAY_MODES`].
    pub spray: [&'static str; 6],
    /// Symbol Sizer: Proportional Resizing.
    pub proportional: bool,
    /// Symbol Sizer: Resizing Affects Density.
    pub affects_density: bool,
}

/// Checks the Symbolism Tools Options in `values` before `tool.setOption` sets any, when `tool` is
/// a symbolism tool, with the tool's own checks ([`Tool::check_option`]): a number out of its
/// range, `method` that is not one of [`METHODS`], a Symbol Sprayer option that is not one of
/// [`SPRAY_MODES`], and `usePressure`, `showBrush`, `proportional` or `affectsDensity` that is not
/// true or false are errors. Ok for every other tool, and for a key the tool does not report
/// (`tool.setOption` refuses that one as an unknown option). Saved settings go to the tool's
/// `set_option` instead, which skips a value it cannot read.
pub fn check_options(tool: &str, values: &serde_json::Map<String, Value>) -> Result<(), String> {
    if !tool.starts_with("symbol") || create(tool).is_none() {
        return Ok(());
    }
    let tool = SymbolismTool::new(tool);
    let known = tool.options();
    values.iter().filter(|(key, _)| known.get(key.as_str()).is_some()).try_for_each(|(key, v)| tool.check_option(key, v))
}

/// `v` as one of `allowed`, when it is one.
fn one_of(v: &Value, allowed: &[&'static str]) -> Option<&'static str> {
    let s = v.as_str()?;
    allowed.iter().copied().find(|a| *a == s)
}

impl SymbolismTool {
    pub fn new(id: &str) -> Self {
        let id: &'static str = match id {
            "symbolShifter" => "symbolShifter",
            "symbolScruncher" => "symbolScruncher",
            "symbolSizer" => "symbolSizer",
            "symbolSpinner" => "symbolSpinner",
            "symbolStainer" => "symbolStainer",
            "symbolScreener" => "symbolScreener",
            "symbolStyler" => "symbolStyler",
            _ => "symbolSprayer",
        };
        Self {
            id,
            points: vec![],
            previewed: 0,
            active: false,
            hover: None,
            alt: false,
            shift: false,
            diameter: 80.0,
            intensity: 5.0,
            density: 5.0,
            symbol: None,
            style: None,
            use_pressure: false,
            method: "userDefined",
            show_brush: true,
            spray: ["average"; 6],
            proportional: true,
            affects_density: false,
        }
    }

    fn label(&self) -> &'static str {
        match self.id {
            "symbolShifter" => "Symbol Shifter",
            "symbolScruncher" => "Symbol Scruncher",
            "symbolSizer" => "Symbol Sizer",
            "symbolSpinner" => "Symbol Spinner",
            "symbolStainer" => "Symbol Stainer",
            "symbolScreener" => "Symbol Screener",
            "symbolStyler" => "Symbol Styler",
            _ => "Symbol Sprayer",
        }
    }

    /// The command + params for the gesture so far.
    pub fn command(&self, cx: &ToolContext) -> (String, Value) {
        let radius = self.diameter / 2.0;
        if self.id == "symbolSprayer" {
            let pts = Value::Array(self.points.iter().map(|(p, _)| json!([p.x, p.y])).collect());
            let attributes: serde_json::Map<String, Value> =
                SPRAY_ATTRIBUTES.iter().zip(self.spray).map(|((_, key), mode)| (key.to_string(), json!(mode))).collect();
            let mut v = json!({"points": pts, "radius": radius, "density": self.density, "alt": self.alt, "attributes": attributes});
            if let Some(s) = &self.symbol {
                v["name"] = json!(s);
            }
            // Stain: User Defined stains the new instances with the fill color in its own model.
            if self.spray[4] == "userDefined"
                && let Some(c) = cx.paint.fill.color()
            {
                v["color"] = serde_json::to_value(c).unwrap_or(Value::Null);
                v["keepModel"] = json!(true);
            }
            // A style the document no longer has (a deleted one) is left out: the default style applies.
            if let Some(s) = self.style.as_ref().filter(|s| cx.doc.graphic_styles.iter().any(|g| g.name == **s)) {
                v["style"] = json!(s);
            }
            return ("symbol.spray".into(), v);
        }
        let pressure = self.use_pressure;
        let pts = Value::Array(self.points.iter().map(|(p, f)| if pressure { json!([p.x, p.y, f]) } else { json!([p.x, p.y]) }).collect());
        let tool = match self.id {
            "symbolShifter" => "shift",
            "symbolScruncher" => "scrunch",
            "symbolSizer" => "size",
            "symbolSpinner" => "spin",
            "symbolStainer" => "stain",
            "symbolScreener" => "screen",
            _ => "style",
        };
        let mut v = json!({"tool": tool, "points": pts, "radius": radius, "intensity": self.intensity, "alt": self.alt});
        if tool == "stain"
            && let Some(c) = cx.paint.fill.color()
        {
            v["color"] = serde_json::to_value(c).unwrap_or(Value::Null);
            v["keepModel"] = json!(true);
        }
        if let Some(s) = &self.style {
            v["style"] = json!(s);
        }
        if pressure {
            v["usePressure"] = json!(true);
        }
        // The Symbol Shifter has no Method.
        if tool != "shift" {
            v["method"] = json!(self.method);
        }
        if tool == "size" {
            v["proportional"] = json!(self.proportional);
            v["affectsDensity"] = json!(self.affects_density);
        }
        if self.shift && matches!(tool, "shift" | "size" | "stain" | "style") {
            v["shift"] = json!(true);
        }
        ("symbol.adjust".into(), v)
    }
}

impl SymbolismTool {
    /// Ends the drag: what is committed is the last preview, so the whole drag is shown first.
    fn finish(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.active = false;
        let stale = (self.previewed != self.points.len()).then(|| {
            let (c, v) = self.command(cx);
            Action::Preview(c, v)
        });
        self.points.clear();
        stale.into_iter().chain([Action::Commit]).collect()
    }
}

impl Tool for SymbolismTool {
    fn id(&self) -> &'static str {
        self.id
    }
    /// With Use Pressure Pen, except the Sprayer, which does not use the pressure.
    fn reads_pen(&self) -> bool {
        self.use_pressure && self.id != "symbolSprayer"
    }
    fn busy(&self) -> bool {
        self.active
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Move | PointerKind::Down | PointerKind::Drag => self.hover = Some(p),
            PointerKind::Up => self.hover = None,
            _ => {}
        }
        let sample = (p, f64::from(ev.pressure).clamp(0.0, 1.0));
        match ev.kind {
            PointerKind::Down => {
                self.points = vec![sample];
                self.previewed = 1;
                self.active = true;
                self.alt = ev.mods.alt;
                self.shift = ev.mods.shift;
                let (c, v) = self.command(cx);
                vec![Action::Begin(self.label().into()), Action::Preview(c, v)]
            }
            PointerKind::Drag if self.active => {
                // Sprayer: thin the samples to a fraction of the brush; others: every few pixels.
                let step = if self.id == "symbolSprayer" { (self.diameter * 0.15).max(cx.tol(3.0)) } else { cx.tol(3.0) };
                // With Use Pressure Pen a change of pressure of at least 0.05 is kept where the pen
                // stays (the Sprayer does not use the pressure).
                let pressed = self.reads_pen();
                let thinned = self.points.last().is_some_and(|(l, f)| l.distance(p) < step && !(pressed && (sample.1 - f).abs() >= 0.05));
                // Each preview carries every point so far: a long drag stops growing and previews less often.
                if self.points.len() >= MAX_STROKE_SAMPLES || thinned {
                    return vec![];
                }
                self.points.push(sample);
                if !previews_at(self.points.len()) {
                    return vec![];
                }
                self.previewed = self.points.len();
                let (c, v) = self.command(cx);
                vec![Action::Preview(c, v)]
            }
            PointerKind::Up if self.active => self.finish(cx),
            _ => vec![],
        }
    }
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::BracketLeft | ToolKey::BracketRight)
    }
    fn key(&mut self, _cx: &ToolContext, key: ToolKey, m: Mods) -> Vec<Action> {
        match key {
            ToolKey::BracketLeft if m.shift => self.intensity = (self.intensity - 1.0).max(1.0),
            ToolKey::BracketRight if m.shift => self.intensity = (self.intensity + 1.0).min(10.0),
            ToolKey::BracketLeft => self.diameter = (self.diameter - 10.0).max(2.0),
            ToolKey::BracketRight => self.diameter = (self.diameter + 10.0).min(2000.0),
            ToolKey::Escape if self.active => {
                self.active = false;
                self.points.clear();
                return vec![Action::Cancel];
            }
            _ => {}
        }
        vec![]
    }
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        if self.active {
            return self.finish(cx);
        }
        vec![]
    }
    fn overlays(&self, _cx: &ToolContext) -> Vec<Overlay> {
        let Some(p) = self.hover.filter(|_| self.show_brush) else { return vec![] };
        let ring = |radius: f64, dashed| Overlay::Path { path: kurbo::Circle::new(p, radius).to_path(0.1), color: FEEDBACK, width: 1.0, dashed };
        let mut v = vec![ring(self.diameter / 2.0, false)];
        // The intensity: a dashed ring that fills the brush at 10. A pen's pressure sets it instead
        // with Use Pressure Pen, so no ring is drawn then. The Symbol Sprayer uses neither, so it
        // draws no ring.
        if self.id != "symbolSprayer" && !self.use_pressure && self.intensity < 10.0 {
            v.push(ring(self.diameter / 2.0 * self.intensity / 10.0, true));
        }
        v
    }
    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        match self.id {
            "symbolShifter" => Cursor::SymbolShifter,
            "symbolScruncher" => Cursor::SymbolScruncher,
            "symbolSizer" => Cursor::SymbolSizer,
            "symbolSpinner" => Cursor::SymbolSpinner,
            "symbolStainer" => Cursor::SymbolStainer,
            "symbolScreener" => Cursor::SymbolScreener,
            "symbolStyler" => Cursor::SymbolStyler,
            _ => Cursor::SymbolSprayer,
        }
    }
    fn options(&self) -> Value {
        let mut v = json!({
            "diameter": self.diameter,
            "intensity": self.intensity,
            "density": self.density,
            "symbol": self.symbol,
            "style": self.style,
            "usePressure": self.use_pressure,
            "method": self.method,
            "showBrush": self.show_brush,
            "proportional": self.proportional,
            "affectsDensity": self.affects_density,
        });
        for ((key, _), mode) in SPRAY_ATTRIBUTES.iter().zip(self.spray) {
            v[*key] = json!(mode);
        }
        v
    }
    fn set_option(&mut self, key: &str, v: &Value) {
        match key {
            "diameter" => self.diameter = v.as_f64().unwrap_or(self.diameter).clamp(2.0, 2000.0),
            "intensity" => self.intensity = v.as_f64().unwrap_or(self.intensity).clamp(1.0, 10.0),
            "density" => self.density = v.as_f64().unwrap_or(self.density).clamp(1.0, 10.0),
            "symbol" => self.symbol = v.as_str().map(str::to_string),
            "style" => self.style = v.as_str().map(str::to_string),
            "usePressure" => self.use_pressure = v.as_bool().unwrap_or(self.use_pressure),
            "method" => self.method = one_of(v, &METHODS).unwrap_or(self.method),
            "showBrush" => self.show_brush = v.as_bool().unwrap_or(self.show_brush),
            "proportional" => self.proportional = v.as_bool().unwrap_or(self.proportional),
            "affectsDensity" => self.affects_density = v.as_bool().unwrap_or(self.affects_density),
            _ => {
                if let Some(i) = SPRAY_ATTRIBUTES.iter().position(|(k, _)| *k == key) {
                    self.spray[i] = one_of(v, &SPRAY_MODES).unwrap_or(self.spray[i]);
                }
            }
        }
    }
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        use crate::option_check as c;
        let must_be = |names: &[&str]| format!("`{key}` must be one of {}", names.join(", "));
        match key {
            "diameter" => c::number(key, v, 2.0, 2000.0),
            "intensity" | "density" => c::number(key, v, 1.0, 10.0),
            "symbol" | "style" => c::string_or_null(key, v),
            "usePressure" | "showBrush" | "proportional" | "affectsDensity" => c::boolean(key, v),
            "method" => one_of(v, &METHODS).map(drop).ok_or_else(|| must_be(&METHODS)),
            k if SPRAY_ATTRIBUTES.iter().any(|(a, _)| *a == k) => one_of(v, &SPRAY_MODES).map(drop).ok_or_else(|| must_be(&SPRAY_MODES)),
            _ => Err(c::unknown(key)),
        }
    }
}

/// Paintbrush: the freehand gesture, painting with the current brush.
pub struct BrushPaintTool {
    inner: GestureTool,
    /// Brush override (None = the document's current brush, if any).
    pub brush: Option<String>,
}

impl Default for BrushPaintTool {
    fn default() -> Self {
        Self { inner: GestureTool::new("paintbrush"), brush: None }
    }
}

impl BrushPaintTool {
    /// The tool's brush, else the document's current brush, skipping a name the document's brush
    /// library no longer has (a deleted brush), so the stroke is drawn without it.
    fn chosen_brush(&self, cx: &ToolContext, lookup: &BrushLookup) -> Option<Arc<Brush>> {
        self.brush
            .as_deref()
            .and_then(|name| lookup.get(cx.doc, name))
            .or_else(|| vectorcraft_brush::current(cx.doc).and_then(|name| lookup.get(cx.doc, &name)))
    }

    fn brush_name(&self, cx: &ToolContext) -> Option<String> {
        self.chosen_brush(cx, &BrushLookup::default()).map(|brush| brush.name.clone())
    }
    /// The Bristle brush whose paint opacity the number keys set: the brush [`Self::chosen_brush`]
    /// gives, else the brush new art's stroke has. None when that is no Bristle brush, while a
    /// stroke is painted, and while the perspective grid shows, whose planes the number keys pick.
    fn opacity_brush(&self, cx: &ToolContext) -> Option<String> {
        if self.inner.busy() || crate::distort::perspective::PerspectiveGrid::current(cx.doc).visible {
            return None;
        }
        let of_new_art = || cx.paint.template(cx.new_art_basic)?.stroke().filter(|stroke| stroke.brush_placement.is_none())?.brush.clone();
        let names: Vec<String> = [self.brush.clone(), vectorcraft_brush::current(cx.doc), of_new_art()].into_iter().flatten().collect();
        // The canvas asks on every frame: a brush of another type is read only when a Bristle brush
        // comes after it, to skip one the library cannot give.
        let (before, from_bristle) = names.split_at(names.iter().position(|name| vectorcraft_brush::is_bristle(cx.doc, name))?);
        from_bristle.first().filter(|_| !before.iter().any(|name| vectorcraft_brush::is_listed(cx.doc, name))).cloned()
    }
    /// The brush and stroke-specific settings on the stroke that receives the pen samples. A
    /// hidden stroke counts: it keeps the brush and the samples for when it is shown.
    fn released_brush(&self, cx: &ToolContext, continued: Option<NodeId>) -> Option<Arc<Brush>> {
        let lookup = BrushLookup::default();
        let chosen = if self.inner.keeps_look() { None } else { self.chosen_brush(cx, &lookup) };
        let stroke = if let Some(id) = continued {
            // A compound's brush paints the compound, while the samples go on its member path.
            if cx.doc.parent_of(id).and_then(|p| cx.doc.node(p)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                return None;
            }
            // A brush does not go on a path whose stroke is None.
            let stroke = cx.doc.node(id)?.appearance.stroke()?;
            if stroke.paint.is_none() {
                return None;
            }
            Some(stroke)
        } else {
            // New art's brushed stroke always has a paint (black when the stroke proxy is None).
            cx.paint.template(cx.new_art_basic).and_then(|ap| ap.stroke())
        };
        let Some(stroke) = stroke else { return chosen };
        let mut stroke = stroke.clone();
        if let Some(chosen) = chosen
            && stroke.brush.as_deref() != Some(chosen.name.as_str())
        {
            // Changing the brush clears the continued path's options. New art keeps its template's options.
            if continued.is_some() {
                stroke.clear_brush_options();
            }
            stroke.brush = Some(chosen.name.clone());
        }
        Self::stroke_brush(cx, &lookup, &stroke)
    }
    /// The brush `stroke` draws with, with the options of its own that the stroke has.
    fn stroke_brush(cx: &ToolContext, lookup: &BrushLookup, stroke: &StrokeLayer) -> Option<Arc<Brush>> {
        let brush = lookup.stroke(cx.doc, stroke)?;
        if stroke.brush_options.is_empty() {
            return Some(brush);
        }
        Some(brush.with_stroke_options(&stroke.brush_options).map(Arc::new).unwrap_or(brush))
    }
    /// Can Join to Open Path Ends continue a path whose own brush varies with the wheel? Such a path keeps
    /// its brush, and which path a stroke continues is known only at the press, too late for a host that
    /// opens the wheel for the stroke. While a stroke continues a path, only that one counts, until the
    /// release and also with the option turned off.
    fn continues_a_wheel_brush(&self, cx: &ToolContext) -> bool {
        let continued = self.inner.continued();
        if continued.is_none() && !self.inner.joins() {
            return false;
        }
        let (lookup, editable) = (BrushLookup::default(), cx.doc.editable());
        let mut found = false;
        cx.doc.walk(|n| {
            let NodeKind::Path { path, guide: false, .. } = &n.kind else { return };
            let Some(stroke) = n.appearance.stroke().filter(|stroke| stroke.brush.is_some() && !stroke.paint.is_none()) else { return };
            // The stroke's own preview can have closed the path it continues.
            let counts = match continued {
                Some(id) => id == n.id,
                None => path.subpaths.iter().any(|sp| !sp.closed && !sp.anchors.is_empty()) && editable(n.id),
            };
            if found || !counts {
                return;
            }
            found = Self::stroke_brush(cx, &lookup, stroke).is_some_and(|brush| Self::brush_varies_with(&brush, Variation::StylusWheel));
        });
        found
    }
    /// Does the brush vary with the pen's `mode`: a Calligraphic brush with a value on
    /// it and a variation other than 0, a Scatter brush with a value on it whose two values differ,
    /// an Art brush whose width is on it with two different widths, or a Pattern brush whose scale
    /// is on it with two different scales? A Bristle brush always varies with pressure, which
    /// spreads and widens its strands, and never with the wheel.
    fn brush_varies_with(brush: &Brush, mode: Variation) -> bool {
        use vectorcraft_brush::BrushKind;
        let on = |m: Variation| m == mode;
        match &brush.kind {
            BrushKind::Calligraphic(c) => c.modes().into_iter().zip(c.variation).any(|(m, v)| on(m) && v != 0.0),
            BrushKind::Scatter(s) => s.modes().into_iter().zip(s.values()).any(|(m, (a, b))| on(m) && a != b),
            BrushKind::Art(a) => a.width_mode.is_some_and(on) && a.width_range().0 != a.width_range().1,
            BrushKind::Pattern(p) => p.scale_mode.is_some_and(on) && p.scale_range().0 != p.scale_range().1,
            BrushKind::Bristle(_) => mode == Variation::Pressure,
        }
    }
    fn map(&self, cx: &ToolContext, acts: Vec<Action>) -> Vec<Action> {
        if !acts.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "path.freehand")) {
            return acts;
        }
        // A path that Join to Open Path Ends continues or joins keeps the stroke it has.
        if self.inner.keeps_look() {
            return acts;
        }
        let Some(b) = self.brush_name(cx) else { return acts };
        acts.into_iter()
            .map(|a| match a {
                Action::Preview(c, mut v) if c == "path.freehand" => {
                    v["brush"] = json!(b);
                    Action::Preview("brush.freehand".into(), v)
                }
                o => o,
            })
            .collect()
    }
}

impl Tool for BrushPaintTool {
    fn id(&self) -> &'static str {
        "paintbrush"
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let mut acts = self.inner.pointer(cx, ev);
        // A stroke painted with a brush on Pressure says when the pen sent none.
        if let Some(status) = crate::draw2::pressure_status(self.inner.take_released_light()) {
            let continued = acts.iter().find_map(|a| match a {
                Action::Preview(c, p) if c == "path.freehand" => p["extend"]["id"].as_u64().map(NodeId),
                _ => None,
            });
            if self.released_brush(cx, continued).is_some_and(|brush| Self::brush_varies_with(&brush, Variation::Pressure)) {
                acts.push(status);
            }
        }
        // A click's dot (Paintbrush Click Draws a Dot) is drawn only without a named brush; with one, the click draws nothing.
        let dot = |a: &Action| matches!(a, Action::Exec(c, v) if c == "path.freehand" && v["dot"] == json!(true));
        if acts.iter().any(dot) && self.brush_name(cx).is_some() {
            return acts.into_iter().filter(|a| !dot(a)).collect();
        }
        self.map(cx, acts)
    }
    /// The number keys set the paint opacity of a Bristle brush.
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        if matches!(key, ToolKey::Digit(_)) { self.opacity_brush(cx).is_some() } else { self.inner.claims_key(cx, key) }
    }
    /// The number keys only without modifiers; Shift, Alt and Cmd/Ctrl numbers keep their shortcuts.
    fn claims_key_with(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> bool {
        self.claims_key(cx, key) && (!matches!(key, ToolKey::Digit(_)) || crate::builder::plain(mods))
    }
    /// 1 to 9 set a Bristle brush's paint opacity to 10% to 90%, and 0 to 100%.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, m: Mods) -> Vec<Action> {
        if let ToolKey::Digit(digit) = key {
            let Some(name) = self.opacity_brush(cx).filter(|_| crate::builder::plain(m)) else { return vec![] };
            let opacity = if digit == 0 { 100 } else { u32::from(digit) * 10 };
            return vec![Action::Exec("brush.options".into(), json!({"name": name, "params": {"opacity": opacity}}))];
        }
        let acts = self.inner.key(cx, key, m);
        self.map(cx, acts)
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.inner.overlays(cx)
    }
    fn pointer_ring(&self, cx: &ToolContext) -> Option<TipRing> {
        self.inner.pointer_ring(cx)
    }
    fn hover_ended(&mut self, cx: &ToolContext) {
        self.inner.hover_ended(cx);
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        self.inner.cursor(cx, p, m)
    }
    fn options(&self) -> Value {
        let mut v = self.inner.options();
        v["brush"] = json!(self.brush);
        v
    }
    fn set_option(&mut self, key: &str, v: &Value) {
        if key == "brush" {
            self.brush = v.as_str().map(str::to_string);
        } else {
            self.inner.set_option(key, v);
        }
    }
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        if key == "brush" { crate::option_check::string_or_null(key, v) } else { self.inner.check_option(key, v) }
    }
    fn wants_samples(&self) -> bool {
        self.inner.wants_samples()
    }
    /// The brush it paints with varies with the wheel: a Calligraphic brush with a value on Stylus
    /// Wheel and a variation other than 0, a Scatter brush with a value on it whose two values
    /// differ, an Art brush whose width is on it with two different widths, or a Pattern brush
    /// whose scale is on it with two different scales. With Join to Open Path Ends on, a path that a
    /// stroke can continue with such a brush counts too.
    fn reads_wheel(&self, cx: &ToolContext) -> bool {
        self.chosen_brush(cx, &BrushLookup::default()).is_some_and(|brush| Self::brush_varies_with(&brush, Variation::StylusWheel))
            || self.continues_a_wheel_brush(cx)
    }
    fn reads_pen(&self) -> bool {
        self.inner.reads_pen()
    }
    fn busy(&self) -> bool {
        self.inner.busy()
    }
    fn readout(&self, cx: &ToolContext) -> Option<crate::Readout> {
        Some(crate::Readout::Brush { name: self.brush_name(cx) })
    }
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        let acts = self.inner.deactivate(cx);
        self.map(cx, acts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    #[test]
    fn sprayer_previews_all_points_and_commits() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolSprayer");
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        assert_eq!(a[0], Action::Begin("Symbol Sprayer".into()));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 50.0, 0.0));
        assert!(matches!(&a[0], Action::Preview(c, v) if c == "symbol.spray" && v["points"].as_array().unwrap().len() == 2));
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 51.0, 0.0)).is_empty(), "thinned");
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 51.0, 0.0)), vec![Action::Commit]);
        assert!(!t.busy());
    }

    #[test]
    fn a_long_drag_previews_less_often_and_commits_all_of_it() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolShifter");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        let n = 7 * crate::PREVIEW_ALL_UNTIL + 1; // not a point that previews
        let previews = (1..n).filter(|&i| !t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 50.0 * i as f64, 0.0)).is_empty()).count();
        assert!(previews < n * 3 / 4, "{previews} previews of {n} points");
        let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 0.0, 0.0));
        let last = up.iter().rev().nth(1);
        assert!(matches!(last, Some(Action::Preview(_, v)) if v["points"].as_array().unwrap().len() == n), "{up:?}");
        assert_eq!(up.last(), Some(&Action::Commit));
    }

    #[test]
    fn switching_tools_mid_drag_previews_the_whole_drag_before_committing() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolShifter");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        let n = 7 * crate::PREVIEW_ALL_UNTIL + 1; // not a point that previews
        for i in 1..n {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 50.0 * i as f64, 0.0));
        }
        let a = t.deactivate(&cx);
        assert!(matches!(a.first(), Some(Action::Preview(_, v)) if v["points"].as_array().unwrap().len() == n), "{a:?}");
        assert_eq!(a.last(), Some(&Action::Commit));
        assert!(!t.busy());
    }

    #[test]
    fn adjust_tools_map_to_symbol_adjust() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        for (id, tool) in [("symbolShifter", "shift"), ("symbolSizer", "size"), ("symbolStainer", "stain"), ("symbolStyler", "style")] {
            let mut t = create(id).unwrap();
            assert_eq!(t.id(), id);
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 5.0, 5.0).with_mods(Mods { alt: true, ..Default::default() }));
            assert!(matches!(&a[1], Action::Preview(c, v) if c == "symbol.adjust" && v["tool"] == tool && v["alt"] == true), "{a:?}");
        }
        // The Symbol Stainer sends the fill color in its own model.
        let fill = serde_json::to_value(p.fill.color().unwrap()).unwrap();
        let a = create("symbolStainer").unwrap().pointer(&cx, &PointerEvent::new(PointerKind::Down, 5.0, 5.0));
        assert!(matches!(&a[1], Action::Preview(_, v) if v["color"] == fill && v["keepModel"] == true), "{a:?}");
    }

    /// The Symbolism Tools Options the tools keep, with what each is before it is set.
    #[test]
    fn the_options_dialog_fields_are_tool_options() {
        let mut t = SymbolismTool::new("symbolSizer");
        let o = t.options();
        assert_eq!((o["usePressure"].clone(), o["method"].clone(), o["showBrush"].clone()), (json!(false), json!("userDefined"), json!(true)));
        assert_eq!((o["proportional"].clone(), o["affectsDensity"].clone()), (json!(true), json!(false)));
        for (key, _) in SPRAY_ATTRIBUTES {
            assert_eq!(o[key], "average", "{key}");
        }
        for (key, v) in [
            ("usePressure", json!(true)),
            ("method", json!("random")),
            ("showBrush", json!(false)),
            ("proportional", json!(false)),
            ("affectsDensity", json!(true)),
            ("sprayStain", json!("userDefined")),
        ] {
            t.set_option(key, &v);
            assert_eq!(t.options()[key], v, "{key}");
        }
        // A value that is none of an option's choices leaves it as it was.
        for (key, v) in [("method", json!("smooth")), ("method", json!(2)), ("sprayStain", json!("random")), ("usePressure", json!("yes"))] {
            let before = t.options();
            t.set_option(key, &v);
            assert_eq!(t.options(), before, "{key}: {v}");
        }
    }

    /// The adjusting tools send the Method (the Shifter has none), the Sizer its two options, and
    /// with Use Pressure Pen each point's pen pressure.
    #[test]
    fn adjust_tools_send_the_method_the_sizer_options_and_the_pen_pressure() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let press = |t: &mut SymbolismTool| {
            let down = PointerEvent { pressure: 0.25, ..PointerEvent::new(PointerKind::Down, 5.0, 5.0) };
            match t.pointer(&cx, &down).swap_remove(1) {
                Action::Preview(_, v) => v,
                other => panic!("{other:?}"),
            }
        };
        let mut sizer = SymbolismTool::new("symbolSizer");
        let v = press(&mut sizer);
        assert_eq!((v["method"].clone(), v["proportional"].clone(), v["affectsDensity"].clone()), (json!("userDefined"), json!(true), json!(false)));
        assert_eq!((v["points"].clone(), v.get("usePressure")), (json!([[5.0, 5.0]]), None));
        sizer.set_option("usePressure", &json!(true));
        sizer.set_option("method", &json!("average"));
        sizer.set_option("affectsDensity", &json!(true));
        let v = press(&mut sizer);
        assert_eq!((v["points"].clone(), v["usePressure"].clone()), (json!([[5.0, 5.0, 0.25]]), json!(true)));
        assert_eq!((v["method"].clone(), v["affectsDensity"].clone()), (json!("average"), json!(true)));
        let mut shifter = SymbolismTool::new("symbolShifter");
        shifter.set_option("method", &json!("random"));
        let v = press(&mut shifter);
        assert!(v.get("method").is_none() && v.get("proportional").is_none(), "{v}");
        let mut spinner = SymbolismTool::new("symbolSpinner");
        spinner.set_option("method", &json!("random"));
        let v = press(&mut spinner);
        assert!(v["method"] == "random" && v.get("proportional").is_none(), "{v}");
    }

    /// A drag begun with Shift sends `shift` with the Shifter, Sizer, Stainer and Styler, and only
    /// with them; one begun without it sends none.
    #[test]
    fn shift_reaches_the_tools_that_have_a_shift_form() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let shifted = Mods { shift: true, ..Default::default() };
        for (id, sends) in [
            ("symbolShifter", true),
            ("symbolSizer", true),
            ("symbolStainer", true),
            ("symbolStyler", true),
            ("symbolScruncher", false),
            ("symbolSpinner", false),
            ("symbolScreener", false),
            ("symbolSprayer", false),
        ] {
            let mut t = SymbolismTool::new(id);
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 5.0, 5.0).with_mods(shifted));
            let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
            assert_eq!(v.get("shift"), sends.then_some(&json!(true)), "{id}");
            // The drag keeps the Shift it began with.
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 5.0));
            let Action::Preview(_, v) = &a[0] else { panic!("{a:?}") };
            assert_eq!(v.get("shift"), sends.then_some(&json!(true)), "{id} drag");
            t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 60.0, 5.0));
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 5.0, 5.0));
            let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
            assert!(v.get("shift").is_none(), "{id} without Shift: {v}");
        }
    }

    /// With Use Pressure Pen a drag sample where the pen stays is kept when the pressure changes;
    /// without it, or with the same pressure, the drag keeps thinning the samples by distance.
    #[test]
    fn a_pressure_change_where_the_pen_stays_is_kept() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let stroke = |use_pressure: bool, pressures: [f32; 3]| {
            let mut t = SymbolismTool::new("symbolSizer");
            t.set_option("usePressure", &json!(use_pressure));
            let at = |kind, pressure| PointerEvent { pressure, ..PointerEvent::new(kind, 5.0, 5.0) };
            let events =
                [(PointerKind::Down, pressures[0]), (PointerKind::Drag, pressures[1]), (PointerKind::Drag, pressures[2]), (PointerKind::Up, 0.0)];
            // The points of the last preview, the one the drag commits.
            let mut last = Value::Null;
            for (kind, pressure) in events {
                for a in t.pointer(&cx, &at(kind, pressure)) {
                    if let Action::Preview(_, v) = a {
                        last = v["points"].clone();
                    }
                }
            }
            last
        };
        assert_eq!(stroke(true, [0.0, 1.0, 1.0]), json!([[5.0, 5.0, 0.0], [5.0, 5.0, 1.0]]));
        assert_eq!(stroke(true, [0.5, 0.52, 0.5]), json!([[5.0, 5.0, 0.5]]));
        assert_eq!(stroke(false, [0.0, 1.0, 1.0]), json!([[5.0, 5.0]]));
    }

    /// A symbolism tool reads the pen with Use Pressure Pen, and the Sprayer never does.
    #[test]
    fn use_pressure_pen_reads_the_pen_except_in_the_sprayer() {
        for (id, reads) in [("symbolSizer", true), ("symbolSprayer", false)] {
            let mut t = SymbolismTool::new(id);
            assert!(!t.reads_pen(), "{id} without Use Pressure Pen");
            t.set_option("usePressure", &json!(true));
            assert_eq!(t.reads_pen(), reads, "{id} with Use Pressure Pen");
        }
        assert!(BrushPaintTool::default().reads_pen(), "the Paintbrush");
    }

    /// The Sprayer sends its six options as `attributes`, and the fill color only while Stain is
    /// User Defined.
    #[test]
    fn the_sprayer_sends_its_attributes() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolSprayer");
        t.set_option("usePressure", &json!(true));
        let spray = |t: &mut SymbolismTool| match t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 5.0, 5.0)).swap_remove(1) {
            Action::Preview(c, v) if c == "symbol.spray" => v,
            other => panic!("{other:?}"),
        };
        let v = spray(&mut t);
        let average =
            json!({"scrunch": "average", "size": "average", "spin": "average", "screen": "average", "stain": "average", "style": "average"});
        assert_eq!((v["attributes"].clone(), v.get("color"), v["points"].clone()), (average, None, json!([[5.0, 5.0]])));
        t.set_option("sprayStain", &json!("userDefined"));
        t.set_option("spraySpin", &json!("userDefined"));
        let v = spray(&mut t);
        assert_eq!(
            (v["attributes"]["stain"].clone(), v["attributes"]["spin"].clone(), v["attributes"]["size"].clone()),
            (json!("userDefined"), json!("userDefined"), json!("average"))
        );
        assert_eq!((v["color"].clone(), v["keepModel"].clone()), (serde_json::to_value(p.fill.color().unwrap()).unwrap(), json!(true)));
    }

    /// Show Brush Size and Intensity: the brush's outline with a dashed ring for the intensity
    /// inside it; no ring with Use Pressure Pen, at intensity 10 or for the Symbol Sprayer, and
    /// nothing with it off.
    #[test]
    fn show_brush_size_and_intensity_draws_the_brush() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolScruncher");
        assert!(t.overlays(&cx).is_empty(), "no pointer yet");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 50.0, 50.0));
        let rings = |t: &SymbolismTool| {
            t.overlays(&cx)
                .into_iter()
                .map(|o| match o {
                    Overlay::Path { path, dashed, .. } => (path.bounding_box().width().round(), dashed),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(rings(&t), [(80.0, false), (40.0, true)]);
        t.hover_ended(&cx);
        assert!(rings(&t).is_empty(), "brush and intensity rings clear when the pointer leaves the canvas");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 55.0, 50.0));
        assert!(!rings(&t).is_empty(), "rings are visible during the stroke");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 50.0, 50.0));
        assert!(rings(&t).is_empty(), "the stroke's release clears the rings");
        for kind in [PointerKind::DoubleClick, PointerKind::TripleClick] {
            t.pointer(&cx, &PointerEvent::new(kind, 50.0, 50.0));
            assert!(rings(&t).is_empty(), "a release's multi-click event does not restore hover");
        }
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 50.0, 50.0));
        assert_eq!(rings(&t), [(80.0, false), (40.0, true)]);
        t.set_option("intensity", &json!(10));
        assert_eq!(rings(&t), [(80.0, false)]);
        t.set_option("intensity", &json!(2));
        t.set_option("usePressure", &json!(true));
        assert_eq!(rings(&t), [(80.0, false)]);
        t.set_option("showBrush", &json!(false));
        assert!(t.overlays(&cx).is_empty());
        // The Symbol Sprayer uses neither Intensity nor pen pressure: the outline only.
        let mut t = SymbolismTool::new("symbolSprayer");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 50.0, 50.0));
        assert_eq!(rings(&t), [(80.0, false)]);
    }

    #[test]
    fn paintbrush_bristle_tip_clears_when_hover_ends() {
        let (mut doc, _) = doc_with_rect();
        doc.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Bristle Flat Fan"));
        let selection = Selection::default();
        let paint = paint();
        let context = cx(&doc, &selection, &paint);
        let mut tool = BrushPaintTool::default();
        let hover = PointerEvent {
            pen: Some(crate::PenPose { tilt: Some([30.0, 0.0]), rotation: Some(0.0), wheel: None }),
            ..PointerEvent::new(PointerKind::Move, 100.0, 50.0)
        };
        tool.pointer(&context, &hover);
        assert!(tool.pointer_ring(&context).is_some());
        assert!(tool.overlays(&context).is_empty(), "the pointer has the only tip");
        tool.hover_ended(&context);
        assert!(tool.pointer_ring(&context).is_none());
        tool.pointer(&context, &hover);
        assert!(tool.pointer_ring(&context).is_some());
    }

    #[test]
    fn brackets_change_diameter_and_intensity() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = SymbolismTool::new("symbolSizer");
        t.key(&cx, ToolKey::BracketRight, Mods::default());
        t.key(&cx, ToolKey::BracketLeft, Mods { shift: true, ..Default::default() });
        assert_eq!(t.options()["diameter"], json!(90.0));
        assert_eq!(t.options()["intensity"], json!(4.0));
    }

    /// The number keys are the Paintbrush's with a Bristle brush: 3 sets its paint opacity to 30%
    /// and 0 to 100%. They stay free with another brush, with a modifier, while a stroke is painted
    /// and while the perspective grid shows.
    #[test]
    fn number_keys_set_a_bristle_brushs_paint_opacity() {
        let (mut d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let plain = Mods::default();
        let sets = |name: &str, opacity: u32| vec![Action::Exec("brush.options".into(), json!({"name": name, "params": {"opacity": opacity}}))];
        let free = |d: &vectorcraft_doc::Document, t: &mut BrushPaintTool, why: &str| {
            let cx = cx(d, &s, &p);
            assert!(!t.claims_key(&cx, ToolKey::Digit(3)), "{why}");
            assert!(t.key(&cx, ToolKey::Digit(3), plain).is_empty(), "{why}");
        };
        let mut t = BrushPaintTool::default();
        free(&d, &mut t, "no brush");
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Charcoal"));
        free(&d, &mut t, "an Art brush");
        // Without a chosen brush, strokes take the brush of new art's stroke; a chosen one goes before it.
        let mut stroke = vectorcraft_doc::StrokeLayer::new(p.stroke.clone(), 1.0);
        stroke.brush = Some("Bristle Round".into());
        let items = vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)];
        let look = crate::PaintDefaults { appearance: Some(vectorcraft_doc::Appearance { items, ..Default::default() }), ..paint() };
        assert!(t.key(&cx(&d, &s, &look), ToolKey::Digit(3), plain).is_empty(), "the Art brush is chosen");
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Deleted brush"));
        assert_eq!(t.key(&cx(&d, &s, &look), ToolKey::Digit(3), plain), sets("Bristle Round", 30));
        // With New Art Has Basic Appearance on, strokes take nothing from the last selection's appearance.
        let inherited = crate::PaintDefaults { inherited: true, ..look };
        for (new_art_basic, expected) in [(true, vec![]), (false, sets("Bristle Round", 30))] {
            let cx = ToolContext { new_art_basic, ..cx(&d, &s, &inherited) };
            assert_eq!(t.claims_key(&cx, ToolKey::Digit(3)), !new_art_basic, "basic {new_art_basic}");
            assert_eq!(t.key(&cx, ToolKey::Digit(3), plain), expected, "basic {new_art_basic}");
        }
        // The tool's own brush goes before the current one.
        t.set_option("brush", &json!("Bristle Flat Fan"));
        assert_eq!(t.key(&cx(&d, &s, &p), ToolKey::Digit(3), plain), sets("Bristle Flat Fan", 30));
        t.set_option("brush", &json!(null));
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Bristle Round"));
        let mut on_grid = d.clone();
        let mut grid = crate::distort::perspective::PerspectiveGrid::current(&d);
        grid.visible = true;
        grid.store(&mut on_grid);
        free(&on_grid, &mut t, "the perspective grid shows");

        let view = cx(&d, &s, &p);
        assert!(t.claims_key(&view, ToolKey::Digit(3)) && t.claims_key(&view, ToolKey::Digit(0)));
        assert_eq!(t.key(&view, ToolKey::Digit(3), plain), sets("Bristle Round", 30));
        assert_eq!(t.key(&view, ToolKey::Digit(0), plain), sets("Bristle Round", 100));
        let cmd = Mods { cmd: true, ..plain };
        assert!(!t.claims_key_with(&view, ToolKey::Digit(3), cmd));
        assert!(t.key(&view, ToolKey::Digit(3), cmd).is_empty());
        t.pointer(&view, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        t.pointer(&view, &PointerEvent::new(PointerKind::Drag, 30.0, 0.0));
        free(&d, &mut t, "a stroke is painted");
        t.pointer(&view, &PointerEvent::new(PointerKind::Up, 30.0, 0.0));
        assert!(t.claims_key(&view, ToolKey::Digit(3)), "after the stroke");

        // A stored entry that is no valid brush is skipped, as for the stroke.
        let mut library = serde_json::to_value(vectorcraft_brush::library(&d)).unwrap();
        library.as_array_mut().unwrap().push(json!({"name": "Broken", "type": "unknown"}));
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), library);
        t.set_option("brush", &json!("Broken"));
        assert_eq!(t.key(&cx(&d, &s, &p), ToolKey::Digit(3), plain), sets("Bristle Round", 30));
    }

    #[test]
    fn paintbrush_rewrites_freehand_to_brush_freehand() {
        let (mut d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        {
            let cx = cx(&d, &s, &p);
            let mut t = BrushPaintTool::default();
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 30.0, 0.0));
            assert!(matches!(&a[1], Action::Preview(c, _) if c == "path.freehand"), "no brush: plain freehand");
        }
        d.unknown.insert("currentBrush".into(), json!("Charcoal"));
        let cx = cx(&d, &s, &p);
        let mut t = BrushPaintTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 30.0, 0.0));
        assert!(matches!(&a[1], Action::Preview(c, v) if c == "brush.freehand" && v["brush"] == "Charcoal"));
        t.set_option("brush", &json!("Dots"));
        assert_eq!(t.options()["brush"], "Dots");
    }

    #[test]
    fn paintbrush_skips_a_brush_the_document_does_not_have() {
        let (mut d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let drag = |d: &vectorcraft_doc::Document, t: &mut BrushPaintTool| {
            let cx = cx(d, &s, &p);
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 30.0, 0.0)).swap_remove(1)
        };
        d.unknown.insert("currentBrush".into(), json!("Charcoal"));
        let mut t = BrushPaintTool::default();
        t.set_option("brush", &json!("Deleted"));
        let a = drag(&d, &mut t);
        assert!(matches!(&a, Action::Preview(c, v) if c == "brush.freehand" && v["brush"] == "Charcoal"), "the current brush: {a:?}");
        d.unknown.insert("currentBrush".into(), json!("Also deleted"));
        let a = drag(&d, &mut BrushPaintTool::default());
        assert!(matches!(&a, Action::Preview(c, v) if c == "path.freehand" && v.get("brush").is_none()), "no brush: {a:?}");
    }

    #[test]
    fn the_paintbrush_reads_the_wheel_only_with_a_stylus_wheel_brush() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, PatternBrush, Scatter, Variation};
        let wheel = Variation::StylusWheel;
        let calligraphic =
            |modes, size| BrushKind::Calligraphic(Calligraphic { variation: [0.0, 0.0, size], modes: Some(modes), ..Calligraphic::default() });
        let scatter = |size| {
            BrushKind::Scatter(Scatter { size, modes: Some([wheel, Variation::Fixed, Variation::Fixed, Variation::Fixed]), ..Scatter::default() })
        };
        let art = |width_mode, width_max| BrushKind::Art(ArtBrush { width_mode, width_max: Some(width_max), ..ArtBrush::default() });
        let pattern = |scale_mode, scale_max| BrushKind::Pattern(PatternBrush { scale_mode, scale_max: Some(scale_max), ..PatternBrush::default() });
        let library = [
            Brush { name: "Plain".into(), kind: calligraphic([Variation::Fixed, Variation::Fixed, Variation::Pressure], 2.0) },
            Brush { name: "Nib".into(), kind: calligraphic([Variation::Fixed, Variation::Fixed, wheel], 2.0) },
            Brush { name: "Still nib".into(), kind: calligraphic([Variation::Fixed, Variation::Fixed, wheel], 0.0) },
            Brush { name: "Dots".into(), kind: scatter((50.0, 150.0)) },
            Brush { name: "Even dots".into(), kind: scatter((100.0, 100.0)) },
            Brush { name: "Taper".into(), kind: art(Some(wheel), 200.0) },
            Brush { name: "Even taper".into(), kind: art(Some(wheel), 100.0) },
            Brush { name: "Flat".into(), kind: art(None, 200.0) },
            Brush { name: "Tiles".into(), kind: pattern(Some(wheel), 200.0) },
            Brush { name: "Even tiles".into(), kind: pattern(Some(wheel), 100.0) },
            Brush { name: "Fixed tiles".into(), kind: pattern(None, 200.0) },
        ];
        let (mut d, _) = doc_with_rect();
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::to_value(library).unwrap());
        let (s, p) = (Selection::default(), paint());
        let reads = |d: &vectorcraft_doc::Document, t: &BrushPaintTool| t.reads_wheel(&cx(d, &s, &p));
        let mut t = BrushPaintTool::default();
        assert!(!reads(&d, &t), "no brush");
        let brushes = [
            ("Plain", false),
            ("Nib", true),
            ("Still nib", false),
            ("Dots", true),
            ("Even dots", false),
            ("Taper", true),
            ("Even taper", false),
            ("Flat", false),
            ("Tiles", true),
            ("Even tiles", false),
            ("Fixed tiles", false),
            ("Deleted", false),
        ];
        for (name, varies) in brushes {
            d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!(name));
            assert_eq!(reads(&d, &t), varies, "the current brush {name}");
        }
        t.set_option("brush", &json!("Deleted"));
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Nib"));
        assert!(reads(&d, &t), "a deleted explicit brush falls back to the current wheel brush");
        t.set_option("brush", &json!("Plain"));
        assert!(!reads(&d, &t), "the tool's own brush comes first");
        t.set_option("brush", &json!("Nib"));
        d.unknown.remove(vectorcraft_brush::CURRENT_KEY);
        assert!(reads(&d, &t), "and reads the wheel");
    }

    /// With Join to Open Path Ends on, the Paintbrush reads the wheel for the brush of a path it can
    /// continue, which keeps that brush: not for a closed or locked path, and not with the option off.
    #[test]
    fn the_paintbrush_reads_the_wheel_for_a_path_it_can_continue() {
        use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Variation};
        let nib = |name: &str, mode| {
            let modes = Some([Variation::Fixed, Variation::Fixed, mode]);
            let kind = BrushKind::Calligraphic(Calligraphic { variation: [0.0, 0.0, 2.0], modes, ..Calligraphic::default() });
            Brush { name: name.into(), kind }
        };
        let library = [nib("Nib", Variation::StylusWheel), nib("Plain", Variation::Pressure)];
        type Change = fn(&mut vectorcraft_doc::Node);
        let cases: [(&str, bool, bool, Change); _] = [
            ("Nib", true, true, |_| {}),
            ("Nib", false, false, |_| {}),
            ("Plain", true, false, |_| {}),
            ("Nib", true, false, |n| n.locked = true),
            ("Nib", true, false, |n| n.path_data_mut().unwrap().subpaths[0].closed = true),
        ];
        for (i, (brush, join, want, change)) in cases.into_iter().enumerate() {
            let (mut d, id) = doc_with_rect();
            d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::to_value(&library).unwrap());
            let n = d.node_mut(id).unwrap();
            n.path_data_mut().unwrap().subpaths[0].closed = false;
            n.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            change(n);
            let (s, p) = (Selection::default(), paint());
            let mut t = BrushPaintTool::default();
            t.set_option("join", &json!(join));
            let cx = cx(&d, &s, &p);
            assert_eq!(t.reads_wheel(&cx), want, "case {i}: {brush}, join {join}");
            if want {
                // Turned off during the stroke, the wheel is read until the release.
                t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
                t.set_option("join", &json!(false));
                t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, 60.0));
                assert!(t.reads_wheel(&cx), "during the stroke");
                t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 40.0, 60.0));
                assert!(!t.reads_wheel(&cx), "after it");
                // Escape ends the stroke as the release does.
                t.set_option("join", &json!(true));
                t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
                t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, 60.0));
                t.set_option("join", &json!(false));
                t.key(&cx, ToolKey::Escape, Mods::default());
                assert!(!t.reads_wheel(&cx), "after Escape");
            }
        }
    }

    /// A Paintbrush stroke with a brush that varies with pressure says in the status bar when the
    /// pen read full pressure at every point, and clears that message after a stroke that read
    /// pressure. A brush on Pressure with no variation, and no brush, say nothing.
    #[test]
    fn a_paintbrush_stroke_on_a_pressure_brush_without_pen_pressure_says_so() {
        use crate::draw2::NO_PEN_PRESSURE;
        use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Variation};
        let calligraphic = |size| {
            BrushKind::Calligraphic(Calligraphic {
                variation: [0.0, 0.0, size],
                modes: Some([Variation::Fixed, Variation::Fixed, Variation::Pressure]),
                ..Calligraphic::default()
            })
        };
        let library = [
            Brush { name: "Swell".into(), kind: calligraphic(2.0) },
            Brush { name: "Still".into(), kind: calligraphic(0.0) },
            Brush { name: "Hair".into(), kind: BrushKind::Bristle(vectorcraft_brush::Bristle::default()) },
        ];
        let (mut d, _) = doc_with_rect();
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::to_value(library).unwrap());
        let (s, p) = (Selection::default(), paint());
        // With New Art Has Basic Appearance on (`basic`) or off.
        let message_with = |d: &vectorcraft_doc::Document, p: &crate::PaintDefaults, pressure: f32, basic: bool| {
            let cx = ToolContext { new_art_basic: basic, ..cx(d, &s, p) };
            let mut t = BrushPaintTool::default();
            let at = |kind, x| PointerEvent { pressure, ..PointerEvent::new(kind, x, 100.0) };
            t.pointer(&cx, &at(PointerKind::Down, 50.0));
            t.pointer(&cx, &at(PointerKind::Drag, 100.0));
            t.pointer(&cx, &at(PointerKind::Drag, 150.0));
            let up = t.pointer(&cx, &at(PointerKind::Up, 150.0));
            up.into_iter().find(|a| matches!(a, Action::Status(m) | Action::ClearStatus(m) if m == NO_PEN_PRESSURE))
        };
        let message = |d: &vectorcraft_doc::Document, p: &crate::PaintDefaults, pressure: f32| message_with(d, p, pressure, false);
        assert_eq!(message(&d, &p, 1.0), None, "no brush");
        let mut inherited = p.clone();
        let mut appearance = vectorcraft_doc::Appearance::default_art();
        appearance.stroke_mut().unwrap().brush = Some("Swell".into());
        inherited.appearance = Some(appearance);
        inherited.inherited = true;
        assert_eq!(message(&d, &inherited, 1.0), Some(Action::Status(NO_PEN_PRESSURE.into())), "the new-art appearance supplies the brush");
        assert_eq!(message_with(&d, &inherited, 1.0, true), None, "a basic appearance leaves an inherited brush out");
        inherited.inherited = false;
        assert_eq!(message_with(&d, &inherited, 1.0, true), Some(Action::Status(NO_PEN_PRESSURE.into())), "a brush set for new art stays");
        inherited.inherited = true;
        inherited.appearance.as_mut().unwrap().stroke_mut().unwrap().visible = false;
        assert_eq!(message(&d, &inherited, 1.0), Some(Action::Status(NO_PEN_PRESSURE.into())), "a hidden new-art stroke keeps the brush");
        inherited.appearance.as_mut().unwrap().stroke_mut().unwrap().brush = Some("Still".into());
        assert_eq!(message(&d, &inherited, 1.0), None, "the new-art appearance's brush without variation");
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Swell"));
        assert_eq!(message(&d, &p, 1.0), Some(Action::Status(NO_PEN_PRESSURE.into())));
        assert_eq!(message(&d, &p, 0.4), Some(Action::ClearStatus(NO_PEN_PRESSURE.into())));
        let unstroked = crate::PaintDefaults { stroke: crate::Paint::None, ..p.clone() };
        assert_eq!(
            message(&d, &unstroked, 1.0),
            Some(Action::Status(NO_PEN_PRESSURE.into())),
            "a brushed stroke gets a paint when the stroke proxy is None"
        );
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Still"));
        assert_eq!(message(&d, &p, 1.0), None, "a brush on Pressure with no variation");
        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Hair"));
        assert_eq!(message(&d, &p, 1.0), Some(Action::Status(NO_PEN_PRESSURE.into())), "a Bristle brush follows pressure");

        d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Swell"));
        let still = cx(&d, &s, &p);
        let mut t = BrushPaintTool::default();
        for (kind, x) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 100.0), (PointerKind::Drag, 150.0), (PointerKind::Up, 150.0)] {
            t.pointer(&still, &PointerEvent::new(kind, x, 100.0));
        }
        let again = t.pointer(&still, &PointerEvent::new(PointerKind::Up, 150.0, 100.0));
        assert!(again.is_empty(), "a second release without a press says nothing: {again:?}");
        t.pointer(&still, &PointerEvent::new(PointerKind::Down, 50.0, 100.0));
        let up = t.pointer(&still, &PointerEvent::new(PointerKind::Up, 150.0, 100.0));
        assert!(!up.iter().any(|a| matches!(a, Action::Status(_) | Action::ClearStatus(_))), "a press and a release that paint nothing: {up:?}");

        let l = d.layers[0].id;
        let id = d.alloc_id();
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
            craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
        ]));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([id]);
        let continued_message = |d: &vectorcraft_doc::Document| {
            let cx = cx(d, &s, &p);
            let mut t = BrushPaintTool::default();
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 402.0, 300.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 440.0, 300.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 480.0, 300.0));
            let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 480.0, 300.0));
            assert!(up.iter().any(|a| matches!(a, Action::Preview(_, v) if v["extend"]["id"] == id.0)), "the stroke continues the path: {up:?}");
            up.into_iter().find(|a| matches!(a, Action::Status(m) | Action::ClearStatus(m) if m == NO_PEN_PRESSURE))
        };
        assert_eq!(continued_message(&d), Some(Action::Status(NO_PEN_PRESSURE.into())), "the current brush paints the unbrushed path");

        let cx = cx(&d, &s, &p);
        let mut t = BrushPaintTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 330.0, 300.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 350.0, 320.0));
        let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 370.0, 300.0));
        assert!(up.iter().any(|a| matches!(a, Action::Preview(_, v) if v["redraw"]["id"] == id.0)), "the stroke redraws the path: {up:?}");
        assert!(!up.iter().any(|a| matches!(a, Action::Status(_) | Action::ClearStatus(_))), "a redraw keeps its old pressure profile: {up:?}");

        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.brush = Some("Swell".into());
        stroke.brush_options.insert("modes".into(), json!([Variation::Fixed, Variation::Fixed, Variation::Fixed]));
        assert_eq!(continued_message(&d), None, "the same brush keeps the path's Fixed settings");
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Still".into());
        assert_eq!(
            continued_message(&d),
            Some(Action::Status(NO_PEN_PRESSURE.into())),
            "the current brush replaces another brush and its settings on the path"
        );
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().paint = crate::Paint::None;
        assert_eq!(continued_message(&d), None, "a brush does not go on a path whose stroke is None");
    }
}
