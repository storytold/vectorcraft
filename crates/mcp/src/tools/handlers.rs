use super::dispatch::trace_views;
use super::{Backend, Map, ToolResult, Value, json};
use vectorcraft_doc::resample::{Resample, fitted};

// ---------- implementation ----------

pub(crate) type Args = Map<String, Value>;

pub(super) fn req_str<'a>(a: &'a Args, k: &str) -> Result<&'a str, String> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| format!("missing string argument `{k}`"))
}

/// A file tool's optional `path`, made absolute ([`absolute_path`]): none when it is omitted or null, and an error for
/// any other value that is not a string.
pub(super) fn opt_path(b: &dyn Backend, a: &Args) -> Result<Option<String>, String> {
    match a.get("path") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => absolute_path(b, v.as_str().ok_or("`path` must be a string")?).map(Some),
    }
}

/// A file tool's path made absolute against this process's working directory when it goes to the app
/// (the open window). Headless, and for an empty path, it is returned as given. A window that could
/// not be reached is an error: the call might reach it and use the path from another folder.
pub(super) fn absolute_path(b: &dyn Backend, p: &str) -> Result<String, String> {
    if p.is_empty() || !b.ui()? {
        return Ok(p.to_owned());
    }
    let abs = std::path::absolute(p).map_err(|e| format!("{p}: {e}"))?;
    abs.into_os_string().into_string().map_err(|abs| format!("{p}: the absolute path {} is not UTF-8", abs.to_string_lossy()))
}

pub(super) fn exec(b: &mut dyn Backend, cmd: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": cmd, "params": params}))
}

pub(super) fn need_ui(b: &dyn Backend, tool: &str) -> Result<(), String> {
    // A window that could not be reached says why, rather than that it isn't open.
    if b.ui()? { Ok(()) } else { Err(format!("`{tool}` {}", crate::agents::NEEDS_WINDOW)) }
}

/// Paint argument → `paint.setFill` / `paint.setStroke` params.
fn paint_params(v: &Value) -> Result<Value, String> {
    Ok(match v {
        Value::Null => json!({"none": true}),
        Value::String(s) if s.eq_ignore_ascii_case("none") => json!({"none": true}),
        Value::String(_) | Value::Array(_) => json!({"color": v}),
        Value::Object(o) if ["color", "none", "swatch", "pattern", "gradient"].iter().any(|k| o.contains_key(*k)) => v.clone(),
        // A color object would leave the matrix out without a word.
        Value::Object(o) if o.contains_key("patternMatrix") => return Err("`patternMatrix` goes with a `pattern`".into()),
        Value::Object(_) => json!({"color": v}),
        other => return Err(format!("unsupported paint value {other}")),
    })
}

/// A command a drawing tool runs and its params.
type Step<'a> = (&'a str, Value);

/// The commands that apply `a`'s `fill`, `stroke`, `strokeWidth`, `dash`, `cap` and `join`, without
/// targets, and what each applies.
fn paint_steps(a: &Args) -> Result<(Vec<Step<'static>>, Map<String, Value>), String> {
    let (mut steps, mut applied) = (vec![], Map::new());
    if let Some(f) = a.get("fill") {
        steps.push(("paint.setFill", paint_params(f)?));
        applied.insert("fill".into(), f.clone());
    }
    if let Some(s) = a.get("stroke") {
        steps.push(("paint.setStroke", paint_params(s)?));
        applied.insert("stroke".into(), s.clone());
    }
    // Weight, dash, cap and join go to one stroke.set.
    let mut stroke = Map::new();
    if let Some(w) = a.get("strokeWidth") {
        let w = w.as_f64().ok_or("`strokeWidth` must be a number")?;
        stroke.insert("weight".into(), json!(w));
        applied.insert("strokeWidth".into(), json!(w));
    }
    for k in ["dash", "cap", "join"] {
        if let Some(v) = a.get(k) {
            stroke.insert(k.into(), v.clone());
            applied.insert(k.into(), v.clone());
        }
    }
    if !stroke.is_empty() {
        steps.push(("stroke.set", Value::Object(stroke)));
    }
    Ok((steps, applied))
}

/// Runs `steps` as one `command.batch`, one undo step named `label` → the result of each step. A step
/// the engine refuses rolls the whole batch back. The engine names the failed step of its batch; the
/// caller sent no batch, so the error is the step's own. With `standalone`, each step updates the paints
/// for new art and the recent colors as a command run on its own does.
fn exec_batch(b: &mut dyn Backend, label: &str, steps: Vec<Step<'_>>, standalone: bool) -> Result<Vec<Value>, String> {
    let mut commands: Vec<Value> = steps.into_iter().map(|(cmd, p)| json!({"command": cmd, "params": p})).collect();
    if standalone {
        for step in &mut commands {
            step["standalonePaints"] = json!(true);
        }
    }
    let r = exec(b, "command.batch", json!({"label": label, "commands": commands})).map_err(|e| match e.split_once(" failed: ") {
        Some((step, error)) if step.starts_with("batch step ") => error.to_string(),
        _ => e,
    })?;
    r.get("results").and_then(Value::as_array).cloned().ok_or_else(|| "command.batch returned no results".into())
}

/// Sets the paint `a` gives on `ids` (default: the selection) and as the default for new art, as one
/// undo step: when the engine refuses one of the edits, none of them is kept.
/// Returns the paint applied, the most objects one of its edits painted (the `objects` of the
/// `paint.setFill`, `paint.setStroke` and `stroke.set` replies) and the commands among them that
/// painted no object.
pub(super) fn apply_paint(b: &mut dyn Backend, a: &Args, ids: Option<Value>) -> Result<(Value, u64, Vec<&'static str>), String> {
    let (mut steps, applied) = paint_steps(a)?;
    if let Some(ids) = &ids {
        for (_, p) in &mut steps {
            p["ids"] = ids.clone();
        }
    }
    let commands: Vec<&'static str> = steps.iter().map(|(cmd, _)| *cmd).collect();
    let results = if steps.len() > 1 {
        exec_batch(b, "Set Paint", steps, true)?
    } else {
        steps.into_iter().map(|(cmd, p)| exec(b, cmd, p)).collect::<Result<_, _>>()?
    };
    let (mut objects, mut unpainted) = (0, vec![]);
    for (cmd, r) in commands.into_iter().zip(&results) {
        let n = r.get("objects").and_then(Value::as_u64).unwrap_or(0);
        if n == 0 {
            unpainted.push(cmd);
        }
        objects = objects.max(n);
    }
    Ok((Value::Object(applied), objects, unpainted))
}

/// Checks `draw_path` / `draw_shape`'s `dash`, `cap`, `join`, `opacity`, `name` and `effects`
/// before anything is drawn, so a bad one leaves no half-styled object behind (#2112).
fn check_draw_options(b: &mut dyn Backend, a: &Args) -> Result<(), String> {
    match a.get("dash") {
        None | Some(Value::Null) => {}
        Some(Value::Array(d)) if d.iter().all(|v| v.as_f64().is_some_and(f64::is_finite)) => {}
        Some(_) => return Err("`dash` must be a list of lengths (numbers) or null".into()),
    }
    let one_of = |k: &str, names: &[&str]| match a.get(k) {
        None => Ok(()),
        Some(v) if v.as_str().is_some_and(|s| names.contains(&s)) => Ok(()),
        Some(_) => Err(format!("`{k}` must be one of {}", names.join(", "))),
    };
    one_of("cap", &["butt", "round", "square", "projecting"])?;
    one_of("join", &["miter", "round", "bevel"])?;
    if let Some(o) = a.get("opacity")
        && !o.as_f64().is_some_and(|o| (0.0..=100.0).contains(&o))
    {
        return Err("`opacity` must be a number from 0 to 100 (%)".into());
    }
    if a.get("name").is_some_and(|n| !n.is_string()) {
        return Err("`name` must be a string".into());
    }
    let Some(effects) = a.get("effects") else { return Ok(()) };
    let effects = effects.as_array().ok_or("`effects` must be a list of {effect, params?}")?;
    if effects.is_empty() {
        return Ok(());
    }
    let catalog = exec(b, "effect.list", json!({}))?;
    let known: Vec<&str> = catalog.get("catalog").and_then(Value::as_array).into_iter().flatten().filter_map(|e| e.get("id")?.as_str()).collect();
    for (i, e) in effects.iter().enumerate() {
        let e = e.as_object().ok_or_else(|| format!("effect {i} must be {{effect, params?}}"))?;
        if let Some(k) = e.keys().find(|k| *k != "effect" && *k != "params") {
            return Err(format!("effect {i}: unknown key `{k}` (expected effect, params)"));
        }
        let id = e.get("effect").and_then(Value::as_str).ok_or_else(|| format!("effect {i}: missing string `effect`"))?;
        if !known.contains(&id) {
            return Err(format!("effect {i}: unknown effect `{id}` (see apply_effect without arguments)"));
        }
        if e.get("params").is_some_and(|p| !p.is_object()) {
            return Err(format!("effect {i}: `params` must be an object"));
        }
    }
    Ok(())
}

/// Draws an object with `create` (a creating command and its params) and styles it with `a`'s
/// paint and draw options ([`check_draw_options`], checked first) as ONE `command.batch`, named
/// `label` (the undo step the creating command makes on its own): any step the engine refuses — a
/// colour it can't read, a swatch the document lacks — rolls the whole call back, so it leaves no
/// object and no undo step behind (#3545). The styling steps act on the new object, which the
/// creating command selects, and on its whole appearance (`item: null`) → `made` with the new
/// object's `id`, the `paint` applied and the other options applied.
fn draw(b: &mut dyn Backend, a: &Args, label: &str, create: Step<'_>, mut made: Value) -> Result<Value, String> {
    check_draw_options(b, a)?;
    let (paint, applied) = paint_steps(a)?;
    let mut steps = vec![create];
    steps.extend(paint);
    let mut props = json!({});
    for k in ["name", "opacity"] {
        if let Some(v) = a.get(k) {
            props[k] = v.clone();
            made[k] = v.clone();
        }
    }
    if a.contains_key("name") || a.contains_key("opacity") {
        steps.push(("object.setProps", props));
    }
    // The fill, stroke and effects go to the new object's whole appearance (item: null), as the
    // Fill and Stroke proxies and the Effect menu apply them to a selected object.
    let effects = a.get("effects").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    for e in effects {
        steps.push(("effect.apply", json!({"effect": e.get("effect"), "params": e.get("params").cloned().unwrap_or(json!({}))})));
    }
    for (cmd, p) in &mut steps {
        if matches!(*cmd, "paint.setFill" | "paint.setStroke" | "stroke.set" | "effect.apply") {
            p["item"] = Value::Null;
        }
    }
    let results = exec_batch(b, label, steps, false)?;
    made["id"] = results.first().and_then(|r| r.get("id")).cloned().unwrap_or(Value::Null);
    made["paint"] = Value::Object(applied);
    if !effects.is_empty() {
        made["effects"] = Value::Array(results.iter().skip(results.len().saturating_sub(effects.len())).cloned().collect());
    }
    Ok(made)
}

pub(super) fn draw_path(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    let mut p = json!({});
    if let Some(d) = a.get("d").and_then(Value::as_str) {
        p["d"] = json!(d);
    } else {
        let pts = a.get("points").and_then(Value::as_array).ok_or("give `points` or `d`")?;
        let mut anchors = vec![];
        for (i, pt) in pts.iter().enumerate() {
            let anchor = match pt {
                Value::Array(xy) if xy.len() >= 2 && xy[0].is_number() && xy[1].is_number() => json!({"x": xy[0], "y": xy[1]}),
                Value::Object(o) if o.get("x").is_some_and(Value::is_number) && o.get("y").is_some_and(Value::is_number) => pt.clone(),
                _ => return Err(format!("point {i} must be [x,y] or {{x,y,…}}")),
            };
            anchors.push(anchor);
        }
        if anchors.is_empty() {
            return Err("`points` is empty".into());
        }
        p["anchors"] = Value::Array(anchors);
        p["closed"] = json!(a.get("closed").and_then(Value::as_bool).unwrap_or(false));
    }
    draw(b, a, "Pen", ("path.create", p), json!({}))
}

pub(super) fn draw_shape(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    let shape = req_str(a, "shape")?;
    // Each command and the name of the undo step it makes.
    let (cmd, label) = match shape {
        "rectangle" | "rect" if a.get("radius").and_then(Value::as_f64).is_some_and(|r| r > 0.0) => ("shape.rectangle", "Rounded Rectangle"),
        "rectangle" | "rect" => ("shape.rectangle", "Rectangle"),
        "ellipse" | "circle" => ("shape.ellipse", "Ellipse"),
        "polygon" => ("shape.polygon", "Polygon"),
        "star" => ("shape.star", "Star"),
        "line" => ("shape.line", "Line"),
        other => return Err(format!("unknown shape `{other}` (rectangle, ellipse, polygon, star, line)")),
    };
    let mut p = a.clone();
    for k in ["shape", "fill", "stroke", "strokeWidth", "dash", "cap", "join", "opacity", "name", "effects"] {
        p.remove(k);
    }
    draw(b, a, label, (cmd, Value::Object(p)), json!({"shape": shape}))
}

/// Select `ids` when given (tools that act on the selection).
pub(super) fn select_ids(b: &mut dyn Backend, a: &Args) -> Result<(), String> {
    if let Some(ids) = a.get("ids") {
        exec(b, "select.set", json!({"ids": ids}))?;
    }
    Ok(())
}

pub(super) fn add_text(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    let text = a.get("text").and_then(Value::as_str).ok_or("missing string argument `text`")?;
    // Creating type on a path replaces the path. Refuse an invalid effect before editing.
    let path_effect = match a.get("pathEffect") {
        None | Some(Value::Null) => None,
        Some(Value::String(effect)) if vectorcraft_doc::PathEffect::parse(effect).is_some() => Some(effect),
        Some(Value::String(effect)) => return Err(format!("unknown path effect `{effect}`")),
        Some(_) => return Err("`pathEffect` must be a string".into()),
    };
    if path_effect.is_some() && (!a.contains_key("path") || a.get("mode").is_some_and(|m| !matches!(m.as_str(), Some("onPath" | "path")))) {
        return Err("`pathEffect` requires type on a path".into());
    }
    let mut style = json!({});
    for k in ["size", "font", "color", "justify", "vertical"] {
        if let Some(v) = a.get(k) {
            style[k] = v.clone();
        }
    }
    let r = if let Some(path) = a.get("path") {
        let mut p = json!({"path": path, "mode": a.get("mode").cloned().unwrap_or(json!("onPath")), "text": text});
        for (k, v) in style.as_object().into_iter().flatten() {
            p[k.as_str()] = v.clone();
        }
        exec(b, "text.createInPath", p)?
    } else {
        let x = a.get("x").and_then(Value::as_f64).ok_or("give `x` and `y` (or a `path`)")?;
        let y = a.get("y").and_then(Value::as_f64).ok_or("give `x` and `y` (or a `path`)")?;
        let mut p = json!({"x": x, "y": y, "text": text});
        for (k, v) in style.as_object().into_iter().flatten() {
            p[k.as_str()] = v.clone();
        }
        if let (Some(w), Some(h)) = (a.get("width"), a.get("height")) {
            p["area"] = json!({"width": w, "height": h});
            for k in ["fit", "fitMinPercent"] {
                if let Some(v) = a.get(k) {
                    p["area"][k] = v.clone();
                }
            }
        }
        exec(b, "text.create", p)?
    };
    if let Some(e) = path_effect {
        exec(b, "type.pathOptions", json!({"effect": e}))?;
    }
    let mut made = json!({"id": r.get("id")});
    // A path effect is applied after the text is made: ask again how it fits then.
    let overflow = match r.get("id").filter(|_| path_effect.is_some()) {
        Some(id) => exec(b, "document.node", json!({"id": id, "summary": true}))?.get("overflow").and_then(Value::as_bool) == Some(true),
        None => r.get("overflow").is_some(),
    };
    if overflow {
        made["overflow"] = json!(true);
    }
    Ok(made)
}

/// Runs `object.scale` or `object.reflect` along the page axes. Without an explicit `origin`, it
/// requests the page center. Older apps refuse unsupported keys before editing. Apps from before
/// `basis` already use the page axes. If an app refuses `pivot`, use a fixed center if available
/// and warn when the step uses a fixed origin or an unknown center. A canceled call sends no
/// further request: the app has run none of those it refused.
fn exec_about_page_center(b: &mut dyn Backend, cmd: &str, mut p: Value) -> Result<(Value, Option<String>), String> {
    if p.get("origin").is_none() {
        p["pivot"] = json!("page");
    }
    let mut warning = None;
    loop {
        // An open window whose probe was canceled reconnects and would run the next request.
        vectorcraft_engine::cancel::check().map_err(|e| format!("`{cmd}` {e} before it ran"))?;
        match exec(b, cmd, p.clone()) {
            Err(e) if e.contains("unknown parameter `basis`") && p.as_object_mut().is_some_and(|p| p.remove("basis").is_some()) => {}
            Err(e) if e.contains("unknown parameter `pivot`") && p.as_object_mut().is_some_and(|p| p.remove("pivot").is_some()) => {
                // A failed probe leaves the center unknown. The transform itself still reports a lost
                // connection, and the check above a cancellation.
                warning = match page_center(b).unwrap_or(PageCenter::Unknown) {
                    PageCenter::Own => None,
                    PageCenter::SelectionChanged => {
                        return Err(format!(
                            "`{cmd}` changed nothing because the selection changed while its center was read. Inspect the selection and run it again."
                        ));
                    }
                    PageCenter::At(center) => {
                        p["origin"] = json!(center);
                        Some(format!(
                            "the connected app is an older version: `{cmd}` was sent with a fixed `origin`, the center the selection had just before, so an action that records this step replays it about that point"
                        ))
                    }
                    PageCenter::Unknown => Some(format!(
                        "the connected app is an older version: `{cmd}` acted about that app's own center, which may not be the center of the bounds square to the page; pass `origin` to name the point"
                    )),
                };
            }
            answer => return answer.map(|result| (result, warning)),
        }
    }
}

/// Where the center of the selection's bounds square to the page is in a connected app from before
/// `pivot` ([`page_center`]).
#[derive(PartialEq)]
enum PageCenter {
    /// Other objects were selected during the probes, so a transform would change those.
    SelectionChanged,
    /// The bounding box is not turned, so the app acts about that center without an `origin`.
    Own,
    At([f64; 2]),
    /// The app could not confirm the bounds a transform acts about.
    Unknown,
}

/// Whether selected objects may be nested. A transform acts on the outer object alone. Its box
/// may be turned even when the selection as a whole reports no rotation.
fn may_nest(b: &mut dyn Backend, selection: &Value) -> Result<bool, String> {
    /// The most ids `document.inspect` takes.
    const MAX_IDS: usize = 10_000;
    let Some(ids) = selection.as_array().filter(|ids| ids.len() <= MAX_IDS) else { return Ok(true) };
    if ids.len() < 2 {
        return Ok(false);
    }
    let listed = b.call("document.inspect", json!({"ids": ids, "depth": 0}))?;
    Ok(listed["nodes"].as_array().is_none_or(|nodes| nodes.iter().any(|n| n["childCount"].as_u64().is_some_and(|count| count > 0))))
}

/// Finds the [`PageCenter`] of the selection. The person or another connection can select or move
/// something between the requests, so the center holds only when the app gives the same answers twice.
/// The last request reads what is selected and where; a change after it goes unnoticed.
fn page_center(b: &mut dyn Backend) -> Result<PageCenter, String> {
    let doc = b.call("document.inspect", json!({"depth": 0}))?;
    let center = center_of(b, &doc).unwrap_or(PageCenter::Unknown);
    vectorcraft_engine::cancel::check().map_err(|e| e.to_string())?;
    let again = if center == PageCenter::Unknown { PageCenter::Unknown } else { center_of(b, &doc).unwrap_or(PageCenter::Unknown) };
    let now = b.call("document.inspect", json!({"depth": 0}))?;
    if now["uid"] != doc["uid"] || now["selection"] != doc["selection"] {
        return Ok(PageCenter::SelectionChanged);
    }
    let same = again == center && ["selectionBounds", "selectionRotation"].iter().all(|k| now[k] == doc[k]);
    Ok(if same { center } else { PageCenter::Unknown })
}

/// The [`PageCenter`] of the selection that `doc`, a reply of `document.inspect`, reports. A drag or
/// dialog can preview an upright box. Check both before trusting the reported rotation. Apps through
/// v0.24 lack `info.readout`. For a turned box, use its geometric bounds only if the app confirms
/// they match the transform bounds. Selected guides, anchors or blends and the preview and glyph
/// bounds preferences can affect that match.
fn center_of(b: &mut dyn Backend, doc: &Value) -> Result<PageCenter, String> {
    let shown = exec(b, "info.readout", json!({}))?;
    // Between drags only the Paintbrush has a readout. A Free Transform drag has none, and neither has
    // a resize or a rotation at the bounding box, which no reply of an older app tells of.
    let dragging = shown["tool"] == "freeTransform" || shown.get("readout").is_some_and(|r| r["kind"] != "brush");
    if dragging || shown["boundsApproximate"] == true {
        return Ok(PageCenter::Unknown);
    }
    if b.has_ui() && !b.call("ui.inspect", json!({}))?["dialogs"].as_array().is_some_and(Vec::is_empty) {
        return Ok(PageCenter::Unknown);
    }
    if doc["selectionRotation"].as_f64() == Some(0.0) && !may_nest(b, &doc["selection"])? {
        return Ok(PageCenter::Own);
    }
    // A blend can draw its key objects away from where they are stored, which `selectionBounds` measures.
    let blends = b.call("document.inspect", json!({"ids": doc["selection"], "kind": "Blend", "limit": 1, "depth": 0}))?;
    if !blends["nodes"].as_array().is_some_and(Vec::is_empty) {
        return Ok(PageCenter::Unknown);
    }
    let guides = exec(b, "guide.list", json!({}))?;
    let Some(guides) = guides.as_array() else { return Ok(PageCenter::Unknown) };
    let guided = guides.iter().any(|g| g["selected"] == true && g["editable"] != false);
    let prefs = exec(b, "prefs.get", json!({}))?;
    let geometric = ["usePreviewBounds", "typeGlyphBounds"].iter().all(|k| prefs["prefs"][k] == false);
    if guided || !geometric {
        return Ok(PageCenter::Unknown);
    }
    let side = |v: &Value, k: &str| v[k].as_f64();
    let bounds = &doc["selectionBounds"];
    let (Some(x), Some(y), Some(w), Some(h)) = (side(bounds, "x"), side(bounds, "y"), side(bounds, "width"), side(bounds, "height")) else {
        return Ok(PageCenter::Unknown);
    };
    let same = |a: f64, b: Option<f64>| b.is_some_and(|b| (a - b).abs() <= 1e-6 * a.abs().max(1.0));
    if !same(w, side(&shown, "width")) || !same(h, side(&shown, "height")) {
        return Ok(PageCenter::Unknown);
    }
    Ok(PageCenter::At([x + w / 2.0, y + h / 2.0]))
}

pub(super) fn transform(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    // Each operation is its own command: check the params the later ones refuse before the first
    // runs, so a refused request changes nothing. The `transform` arm of `dispatch` has already
    // refused a `dx`, `dy`, `rotate`, `scale`, `scaleX`, `scaleY` or `shear` that is not a number.
    fn bad(cmd: &'static str) -> impl Fn(String) -> String {
        move |e| format!("invalid parameters for `{cmd}`: {e}")
    }
    let s = a.get("scale").and_then(Value::as_f64);
    let (sx, sy) = (a.get("scaleX").and_then(Value::as_f64).or(s), a.get("scaleY").and_then(Value::as_f64).or(s));
    if sx.is_some() || sy.is_some() {
        vectorcraft_engine::cmd::scale_factors(sx.unwrap_or(100.0), sy.unwrap_or(100.0)).map_err(bad("object.scale"))?;
    }
    // A null `reflect`, `copy` or `origin` is left out.
    let reflect = match a.get("reflect") {
        None | Some(Value::Null) => None,
        Some(Value::String(axis)) => Some(axis.as_str()),
        Some(v) => return Err(format!("invalid parameters for `object.reflect`: axis must be \"vertical\" or \"horizontal\", not `{v}`")),
    };
    if let Some(axis) = reflect {
        vectorcraft_engine::cmd::reflect_axis(Some(&json!(axis))).map_err(bad("object.reflect"))?;
    }
    let shear = a.get("shear").and_then(Value::as_f64);
    if let Some(sh) = shear {
        vectorcraft_engine::cmd::shear_tangent(sh).map_err(bad("object.shear"))?;
    }
    let copy = match a.get("copy") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| format!("`copy` must be true or false, not {v}"))?,
    };
    let origin = a.get("origin").filter(|o| !o.is_null());
    if let Some(o) = origin
        && !o.as_array().is_some_and(|xy| xy.len() == 2 && xy.iter().all(Value::is_number))
    {
        return Err(format!("`origin` must be [x, y], not {o}"));
    }
    let moving = a.contains_key("dx") || a.contains_key("dy");
    let rotate = a.get("rotate").and_then(Value::as_f64);
    let scaling = sx.is_some() || sy.is_some();
    if !copy && !moving && rotate.is_none() && !scaling && reflect.is_none() && shear.is_none() {
        return Err("give at least one of dx/dy, rotate, scale/scaleX/scaleY, reflect, shear".into());
    }
    select_ids(b, a)?;
    // The first operation selects its copies and returns their IDs. Later operations use that selection.
    let mut copy = copy;
    let mut copied = None;
    let mut warnings = vec![];
    let mut run = |cmd: &str, mut p: Value| -> Result<(), String> {
        if cmd != "object.move"
            && let Some(o) = origin
        {
            p["origin"] = o.clone();
        }
        let copying = std::mem::take(&mut copy);
        p["copy"] = json!(copying);
        let (mut result, warning) =
            if matches!(cmd, "object.scale" | "object.reflect") { exec_about_page_center(b, cmd, p)? } else { (exec(b, cmd, p)?, None) };
        warnings.extend(warning);
        if copying {
            copied = Some(result["ids"].take());
        }
        Ok(())
    };
    let mut done = vec![];
    if moving {
        let num = |k: &str| a.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        run("object.move", json!({"dx": num("dx"), "dy": num("dy")}))?;
        done.push("move");
    }
    if let Some(r) = rotate {
        run("object.rotate", json!({"angle": r}))?;
        done.push("rotate");
    }
    // An app of another version may have another default `basis` and center, so both name the page's.
    if scaling {
        run("object.scale", json!({"sx": sx.unwrap_or(100.0), "sy": sy.unwrap_or(100.0), "basis": "page"}))?;
        done.push("scale");
    }
    if let Some(axis) = reflect {
        run("object.reflect", json!({"axis": axis, "basis": "page"}))?;
        done.push("reflect");
    }
    if let Some(sh) = shear {
        run("object.shear", json!({"angle": sh}))?;
        done.push("shear");
    }
    if done.is_empty() {
        run("object.move", json!({"dx": 0, "dy": 0}))?;
    }
    let mut made = json!({"applied": done});
    if let Some(ids) = copied {
        made["ids"] = ids;
    }
    if !warnings.is_empty() {
        made["warnings"] = json!(warnings);
    }
    Ok(made)
}

/// Most fields one `answer_dialog` call may set.
pub(super) const MAX_DIALOG_FIELDS: usize = 256;

/// Sets the open dialog's fields in order with one `ui.dialog.set {fields, action?}`, which stores
/// all of them or none and then confirms or cancels that same dialog, so a dialog another
/// connection opens in between is not answered in its place. Every argument is checked before
/// anything is sent to the app.
pub(super) fn answer_dialog(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    let set = match a.get("set") {
        None => &[][..],
        Some(Value::Array(s)) => s.as_slice(),
        Some(_) => return Err("`set` must be a list of {field, value?}".into()),
    };
    if set.len() > MAX_DIALOG_FIELDS {
        return Err(format!("`set` holds {} fields; at most {MAX_DIALOG_FIELDS}", set.len()));
    }
    let mut fields = vec![];
    for (i, item) in set.iter().enumerate() {
        let item = item.as_object().ok_or_else(|| format!("set {i} must be {{field, value?}}"))?;
        if let Some(k) = item.keys().find(|k| *k != "field" && *k != "value") {
            return Err(format!("set {i}: unknown key `{k}` (expected field, value)"));
        }
        let field = item.get("field").and_then(Value::as_str).ok_or_else(|| format!("set {i}: missing string `field`"))?;
        fields.push(json!({"field": field, "value": item.get("value").cloned().unwrap_or(Value::Null)}));
    }
    let (action, then) = match a.get("action") {
        None => (None, None),
        Some(v) if v == "confirm" => (Some("confirm"), Some("ui.dialog.confirm")),
        Some(v) if v == "cancel" => (Some("cancel"), Some("ui.dialog.cancel")),
        Some(_) => return Err("`action` must be confirm or cancel".into()),
    };
    if fields.is_empty() && then.is_none() {
        return Err("give `set` and/or `action`".into());
    }
    if fields.is_empty() {
        let result = match then {
            Some(method) => b.call(method, json!({}))?,
            None => Value::Null,
        };
        return Ok(json!({"dialog": Value::Null, "result": result}));
    }
    let mut params = json!({"fields": fields});
    if let Some(action) = action {
        params["action"] = json!(action);
    }
    let reply = b.call("ui.dialog.set", params)?;
    match then {
        None => Ok(json!({"dialog": reply, "result": Value::Null})),
        // The app answered the dialog in the same request.
        Some(_) if reply.get("dialog").is_some() => Ok(reply),
        // Releases 0.25.0 to 0.25.2 answered it too, but replied with the answer's own result, null here.
        Some(_) if reply.is_null() => Ok(json!({"dialog": Value::Null, "result": Value::Null})),
        // Releases 0.25.3 to 0.27.0 pressed the button in Find and Replace, then replied with the dialog as
        // the button left it, `{id, key, fields, …}`.
        Some(_) if reply.get("id").is_some() => Ok(json!({"dialog": Value::Null, "result": reply})),
        // An app older than 0.24.0 replied with the dialog alone, `{kind, fields}`, and did not answer it.
        Some(method) => {
            let result = b.call(method, json!({}))?;
            Ok(json!({"dialog": reply, "result": result}))
        }
    }
}

pub(super) fn screenshot(b: &mut dyn Backend, a: &Args) -> Result<ToolResult, String> {
    let path = opt_path(b, a)?;
    let path = path.as_deref();
    let window = a.get("window").and_then(Value::as_bool) == Some(true);
    let max = max_side(a)?;
    if max.is_some() && !window {
        return Err("`max_side` applies to a window capture (`window: true`); size an artboard render with `scale`".into());
    }
    let viewport = match a.get("viewport") {
        None => None,
        Some(v) => Some(v.as_str().ok_or("`viewport` must be a string")?),
    };
    if viewport.is_some() && !window {
        return Err("`viewport` applies to a window capture (`window: true`)".into());
    }
    let trace_views = trace_views(a)?;
    // The backend writes the file, where its automation roots allow, and sends the image back too
    // (`data`): this process writes nothing.
    let mut p = json!({"data": true});
    if let Some(path) = path {
        p["path"] = json!(path);
    }
    if let Some(viewport) = viewport {
        p["viewport"] = json!(viewport);
    }
    let r = if window {
        need_ui(b, "screenshot {window:true}")?;
        b.call("ui.screenshot", p)?
    } else {
        for k in ["scale", "artboard"] {
            if let Some(v) = a.get(k) {
                p[k] = v.clone();
            }
        }
        if trace_views {
            p["traceViews"] = json!(true);
        }
        b.call("ui.render", p)?
    };
    let png = match r.get("pngBase64").and_then(Value::as_str) {
        Some(b64) => vectorcraft_format::base64_decode(b64).ok_or("the backend returned bad base64")?,
        // An app from before `data` wrote the file without sending the image: read it back
        // (loopback: the same machine).
        None => match path {
            Some(path) => std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?,
            None if window => return old_window_capture(b, max, viewport),
            None => return Err("the renderer returned no image".into()),
        },
    };
    if window {
        let mut info = json!({"window": true, "width": r.get("width"), "height": r.get("height"), "path": path});
        let png = fit_capture(png, max, &mut info)?;
        Ok(image_result(&png, info))
    } else {
        let mut info = json!({"width": r.get("width"), "height": r.get("height"), "path": path});
        if let Some(warnings) = r.get("warnings") {
            info["warnings"] = warnings.clone();
        }
        Ok(image_result(&png, info))
    }
}

/// The window of an app from before `ui.screenshot {data}`, captured through a temporary file in a
/// new folder of its own inside the system's temporary folder ([`new_capture_folder`]). The folder
/// and everything in it are removed once the capture is read, and also when the app or the read
/// fails. `viewport` names the window to capture, as `ui.screenshot` takes it.
fn old_window_capture(b: &mut dyn Backend, max: Option<u32>, viewport: Option<&str>) -> Result<ToolResult, String> {
    let dir = new_capture_folder(&std::env::temp_dir())?;
    let tmp = dir.join("window.png");
    let params = || {
        let path = tmp.to_str().ok_or_else(|| format!("{}: the path is not Unicode text", tmp.display()))?;
        let mut p = json!({"path": path});
        if let Some(viewport) = viewport {
            p["viewport"] = json!(viewport);
        }
        Ok::<_, String>(p)
    };
    let captured = params()
        .and_then(|p| b.call("ui.screenshot", p))
        .and_then(|r| Ok((std::fs::read(&tmp).map_err(|e| format!("read {}: {e}", tmp.display()))?, r)));
    // Best effort: a folder that can't be removed holds only this capture, and on unix only its
    // owner can open it.
    let _ = std::fs::remove_dir_all(&dir);
    let (png, r) = captured?;
    let mut info = json!({"window": true, "width": r.get("width"), "height": r.get("height"), "path": Value::Null});
    let png = fit_capture(png, max, &mut info)?;
    Ok(image_result(&png, info))
}

/// A new folder in `parent` named `vectorcraft-window-` followed by the process id, `-` and a count
/// of the process's captures; on unix only its owner can open it. A name that is already taken, by
/// an earlier process with the same id or by anyone else, is skipped for the next count.
fn new_capture_folder(parent: &std::path::Path) -> Result<std::path::PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    loop {
        let dir = parent.join(format!("vectorcraft-window-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        match private_folder().create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
}

/// A builder for folders that only their owner can read, write or open (mode 0o700).
#[cfg(unix)]
fn private_folder() -> std::fs::DirBuilder {
    let mut b = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

/// A builder for folders: a plain one outside unix.
#[cfg(not(unix))]
fn private_folder() -> std::fs::DirBuilder {
    std::fs::DirBuilder::new()
}

/// `max_side`: absent, or an integer in 1..4096.
pub(super) fn max_side(a: &Args) -> Result<Option<u32>, String> {
    match a.get("max_side") {
        None => Ok(None),
        Some(v) => Ok(Some(
            v.as_u64().filter(|v| (1..=4096).contains(v)).and_then(|v| u32::try_from(v).ok()).ok_or("`max_side` must be an integer in 1..4096")?,
        )),
    }
}

/// The longest side of a window capture that is decoded (a screen is never wider).
const MAX_CAPTURE_SIDE: u32 = 16_384;

/// `png` decoded, refused when a side is longer than `side` or the decode needs more than 256 MiB:
/// the picture is the app's reply, and its header names the size it is decoded at.
pub(super) fn decode_png(png: &[u8], side: u32) -> Result<image::DynamicImage, String> {
    let mut opts = craft_image_codecs::DecodeOptions::default();
    opts.limits.max_width = side;
    opts.limits.max_height = side;
    opts.limits.max_alloc = 256 << 20;
    let img = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, png, &opts).map_err(|e| e.to_string())?;
    let (w, h) = img.dimensions();
    image::RgbaImage::from_raw(w, h, img.to_rgba8())
        .map(image::DynamicImage::ImageRgba8)
        .ok_or_else(|| "decoded PNG buffer size mismatch".to_string())
}

/// A window capture with `max_side`: scaled down when its longer side is larger, with its own size
/// in `capturedWidth` / `capturedHeight` and the returned image's in `width` / `height`. Without
/// `max_side` the capture and `info` stay as they are.
fn fit_capture(png: Vec<u8>, max: Option<u32>, info: &mut Value) -> Result<Vec<u8>, String> {
    let Some(max) = max else { return Ok(png) };
    let img = decode_png(&png, MAX_CAPTURE_SIDE).map_err(|e| format!("read capture: {e}"))?;
    info["capturedWidth"] = json!(img.width());
    info["capturedHeight"] = json!(img.height());
    if img.width().max(img.height()) <= max {
        info["width"] = json!(img.width());
        info["height"] = json!(img.height());
        return Ok(png);
    }
    let img = fitted(img, max, max, Resample::Average);
    info["width"] = json!(img.width());
    info["height"] = json!(img.height());
    let rgba = img.to_rgba8();
    let raw = craft_image_codecs::Image::from_raw(
        rgba.width(),
        rgba.height(),
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        rgba.into_raw(),
    )
    .map_err(|e| format!("encode capture: {e}"))?;
    craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
        .map_err(|e| format!("encode capture: {e}"))
}

pub(super) fn image_result(png: &[u8], info: Value) -> ToolResult {
    ToolResult {
        content: vec![
            json!({"type": "image", "data": vectorcraft_format::base64_encode(png), "mimeType": "image/png"}),
            json!({"type": "text", "text": info.to_string()}),
        ],
        is_error: false,
    }
}

#[cfg(test)]
mod decode_tests {
    use super::decode_png;

    #[test]
    fn a_picture_with_a_side_past_the_limit_is_not_decoded() {
        let img = craft_image_codecs::Image::from_raw(
            200,
            10,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![0; 200 * 10 * 4],
        )
        .unwrap();
        let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        assert!(decode_png(&png, 100).is_err());
        assert_eq!(decode_png(&png, 200).unwrap().width(), 200);
    }
}
