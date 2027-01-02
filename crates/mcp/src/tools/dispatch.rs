use super::batch_group::BatchGroup;
use super::definitions::{INSPECT_KEYS, SAVE_FILE_OPTIONS, tool_definitions};
use super::handlers::{
    Args, absolute_path, add_text, answer_dialog, apply_paint, draw_path, draw_shape, exec, image_result, max_side, need_ui, opt_path, req_str,
    screenshot, select_ids, transform,
};
use super::{ARTBOARD_PARAMS, Backend, Map, ToolResult, Value, json, writable_format};
use vectorcraft_doc::resample::{Resample, fitted};
use vectorcraft_engine::cmd::fileio::check_acknowledge_loss;
use vectorcraft_engine::cmd::filter_command_catalog;
use vectorcraft_tools::{Mods, PointerEvent};

/// The `menu` argument of the command listings.
pub(super) const MENU_FILTER: &str =
    "Case-insensitive substring of the menu path, its levels joined with \" > \" (e.g. \"Object\", \"Object > Path\")";

/// The `brief` argument of the command listings.
pub(super) const BRIEF: &str = "Leave out each command's params description and its schema and inputSchema (the bulk of the catalogue); run command_list with the id as filter to read them";

/// The `max_side` argument of the window captures.
pub(super) const MAX_SIDE_WINDOW: &str =
    "Window capture only: longest side of the returned image in pixels; a larger capture is scaled down to it (default: the full capture)";

/// The `viewport` argument of the window captures.
pub(super) const VIEWPORT_WINDOW: &str = "Window capture only: the window to capture: \"main\" (default), \"preferences\" for the Preferences window, or the id of a panel in a floating window (\"swatches\"); a window that is not open is an error";

/// The `traceViews` argument of the artboard renders.
pub(super) const TRACE_VIEWS: &str = "Draw Image Trace objects in the view set with imageTrace.setView (outlines, the source image…), as the app's window does; by default they draw their tracing result, as exports do";

/// The `text_wrap` tool's `release` and its `offset` and `invert` for `object.textWrap.make`, checked
/// before the tool changes the selection: an omitted or null value is left out, an `offset` that is
/// not a number or lies outside [`vectorcraft_engine::TEXT_WRAP_OFFSET_RANGE`] is an error, and so is
/// an `invert` or `release` that is not true or false.
fn text_wrap_args(a: &Args) -> Result<(bool, Value), String> {
    let mut p = json!({});
    for k in ["offset", "invert", "release"] {
        let Some(v) = a.get(k).filter(|v| !v.is_null()) else { continue };
        if k == "offset" {
            let range = vectorcraft_engine::TEXT_WRAP_OFFSET_RANGE;
            let n = v.as_f64().ok_or_else(|| format!("`{k}` must be a number, not {v}"))?;
            if !range.contains(&n) {
                return Err(format!("`{k}` must be from {} to {}", range.start(), range.end()));
            }
        } else if !v.is_boolean() {
            return Err(format!("`{k}` must be true or false"));
        }
        p[k] = v.clone();
    }
    let release = p.as_object_mut().and_then(|m| m.remove("release")).is_some_and(|v| v == true);
    Ok((release, p))
}

/// `traceViews`: false when absent.
pub(super) fn trace_views(a: &Args) -> Result<bool, String> {
    match a.get("traceViews") {
        None => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| "`traceViews` must be a boolean".into()),
    }
}

fn dispatch(b: &mut dyn Backend, name: &str, a: &Args) -> Result<ToolResult, String> {
    let j = |v: Value| Ok(ToolResult::json(&v));
    match name {
        "command_list" => {
            let all = b.call("engine.commands", json!({}))?;
            // A connected app may predate filtered control requests. Filter its ordinary catalogue here.
            let mut filters = a.clone();
            if let Some(v) = filters.remove("enabled_only") {
                filters.insert("enabledOnly".into(), v);
            }
            j(filter_command_catalog(all, &Value::Object(filters)))
        }
        "command_batch" => command_batch(b, a),
        "render_preview" => render_preview(b, a),
        "ui_screenshot" => {
            let mut args = a.clone();
            args.insert("window".into(), json!(true));
            screenshot(b, &args)
        }
        "list_commands" => {
            let all = b.call("engine.commands", json!({}))?;
            let list = filter_command_catalog(all, &Value::Object(a.clone()));
            j(json!({"count": list.as_array().map_or(0, Vec::len), "commands": list}))
        }
        "command_run" | "run_command" | "invoke_menu" => {
            let cmd = req_str(a, if name == "command_run" { "id" } else { "command" })?;
            let params = match a.get("params") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => return Err("`params` must be an object".into()),
            };
            let method = if name == "invoke_menu" && b.ui()? { "ui.menu.invoke" } else { "engine.execute" };
            j(b.call(method, json!({"command": cmd, "params": params}))?)
        }
        "list_documents" => j(exec(b, "document.list", json!({}))?),
        "doc_inspect" | "inspect_document" => {
            // Only the slicing and scope options reach the command, which validates them.
            let slice: Map<String, Value> =
                a.iter().filter(|(k, _)| INSPECT_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
            j(b.call("document.inspect", Value::Object(slice))?)
        }
        "ui_inspect" | "inspect_ui" => {
            need_ui(b, name)?;
            j(b.call("ui.inspect", json!({}))?)
        }
        "select_tool" => j(b.call("ui.tool.select", json!({"tool": req_str(a, "tool")?}))?),
        "pointer_gesture" => {
            let events = a.get("events").and_then(Value::as_array).filter(|e| !e.is_empty()).ok_or("`events` must be a non-empty array")?;
            for (i, e) in events.iter().enumerate() {
                PointerEvent::json_step(e).map_err(|error| format!("event {i}: {error}"))?;
                if e.get("space").and_then(Value::as_str) == Some("screen") {
                    return Err(format!("event {i}: `pointer_gesture` requires document coordinates"));
                }
                PointerEvent::json_mods(e).map_err(|error| format!("event {i}: {error}"))?;
                if e.get("backquote").is_some_and(|v| !v.is_boolean()) {
                    return Err(format!("event {i}: `backquote` must be a boolean"));
                }
            }
            if a.get("backquote").is_some_and(|v| !v.is_boolean()) {
                return Err("`backquote` must be a boolean".into());
            }
            let events: Vec<Value> = events
                .iter()
                .map(|e| {
                    let mut e = e.clone();
                    e["space"] = json!("doc");
                    e
                })
                .collect();
            let mut p = json!({"events": events});
            if let Some(m) = a.get("mods") {
                p["mods"] = m.clone();
            }
            if let Some(backquote) = a.get("backquote") {
                p["backquote"] = backquote.clone();
            }
            PointerEvent::json_mods(&p)?;
            if let Some(t) = a.get("tool").and_then(Value::as_str) {
                b.call("ui.tool.select", json!({"tool": t}))?;
            }
            j(b.call("ui.pointer", p)?)
        }
        "draw_path" => j(draw_path(b, a)?),
        "draw_shape" => j(draw_shape(b, a)?),
        "set_paint" => {
            if !["fill", "stroke", "strokeWidth"].iter().any(|k| a.contains_key(*k)) {
                return Err("give at least one of `fill`, `stroke`, `strokeWidth`".into());
            }
            let (applied, objects, unpainted) = apply_paint(b, a, a.get("ids").cloned())?;
            let mut reply = json!({"applied": applied, "objects": objects});
            if objects == 0 {
                reply["note"] = json!(
                    "no object was painted (nothing selected, the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no `ids` were given, or `ids` is empty or holds no object this paint applies to): only the paint for new art changed"
                );
            } else if !unpainted.is_empty() {
                reply["unpainted"] = json!(unpainted);
                reply["note"] = json!(
                    "the commands in `unpainted` painted no object: no given or selected object takes that paint, or, for a fill, the Shape Builder is the active tool and no `ids` were given, and the fill changed for new art only"
                );
            }
            j(reply)
        }
        "press_key" => {
            let mut p = json!({"key": req_str(a, "key")?});
            if let Some(mods) = Mods::from_json(&json!({"mods": a.get("mods")}), false)? {
                for (name, held) in [("shift", mods.shift), ("alt", mods.alt), ("cmd", mods.cmd), ("ctrl", mods.ctrl)] {
                    p[name] = json!(held);
                }
            }
            j(b.call("ui.key", p)?)
        }
        "type_text" => {
            need_ui(b, name)?;
            j(b.call("ui.text", json!({"text": req_str(a, "text")?}))?)
        }
        "answer_dialog" => {
            need_ui(b, name)?;
            j(answer_dialog(b, a)?)
        }
        "open_panel" => {
            need_ui(b, name)?;
            j(b.call("ui.set", json!({"panel": req_str(a, "panel")?}))?)
        }
        "screenshot" => screenshot(b, a),
        craft::control::agents::FOLDERS_TOOL => j(b.call(crate::agents::FOLDERS_METHOD, json!({}))?),
        "open_file" => {
            let path = absolute_path(b, req_str(a, "path")?)?;
            let mut p = json!({"path": path});
            for k in ["importer", "params"] {
                if let Some(v) = a.get(k).filter(|v| !v.is_null()) {
                    p[k] = v.clone();
                }
            }
            j(b.call("app.open", p)?)
        }
        "save_file" => {
            let mut p = json!({"path": opt_path(b, a)?});
            for k in SAVE_FILE_OPTIONS {
                if let Some(v) = a.get(k).filter(|v| !v.is_null()) {
                    p[k] = v.clone();
                }
            }
            // The app that answers can be an older one, which reads a wrong value as false.
            check_acknowledge_loss(&p, "save_file", true).map_err(|e| e.to_string())?;
            // The app writes the file before it replies, even with Background Save on, so a failed
            // save is this call's error.
            if b.ui()? {
                p["wait"] = json!(true);
            }
            j(b.call("app.save", p)?)
        }
        "export" => j(export(b, a)?),
        "add_text" => j(add_text(b, a)?),
        "apply_effect" => {
            let Some(effect) = a.get("effect").and_then(Value::as_str) else {
                let all = exec(b, "effect.list", json!({}))?;
                return j(json!({"catalog": all.get("catalog")}));
            };
            let mut p = json!({"effect": effect, "params": a.get("params").cloned().unwrap_or(json!({}))});
            if let Some(ids) = a.get("ids") {
                p["ids"] = ids.clone();
            }
            j(exec(b, "effect.apply", p)?)
        }
        "pathfinder" => {
            select_ids(b, a)?;
            j(exec(b, &format!("object.pathfinder.{}", req_str(a, "operation")?), json!({}))?)
        }
        "transform" => {
            // Validate all numeric steps before the handler changes selection or runs a step.
            for field in ["dx", "dy", "rotate", "scale", "scaleX", "scaleY", "shear"] {
                if a.get(field).is_some_and(|value| !value.is_null() && value.as_f64().is_none()) {
                    return Err(format!("`{field}` must be a number"));
                }
            }
            j(transform(b, a)?)
        }
        "create_graph" => {
            let mut p = Value::Object(a.clone());
            if p.get("type").is_none() {
                p["type"] = json!("column");
            }
            j(exec(b, "graph.create", p)?)
        }
        "text_wrap" => {
            let (release, p) = text_wrap_args(a)?;
            select_ids(b, a)?;
            if release {
                return j(exec(b, "object.textWrap.release", json!({}))?);
            }
            j(exec(b, "object.textWrap.make", p)?)
        }
        "undo" => j(exec(b, "edit.undo", json!({}))?),
        "redo" => j(exec(b, "edit.redo", json!({}))?),
        other => Err(format!("unknown tool `{other}` (see tools/list)")),
    }
}

/// Runs the export command for either backend. Named non-null arguments override `options`.
/// A named artboard or range replaces every artboard choice in `options`.
fn export(b: &mut dyn Backend, a: &Args) -> Result<Value, String> {
    let mut params = match a.get("options") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(options)) => options.clone(),
        Some(_) => return Err("`options` must be an object".into()),
    };
    if ["artboard", "range"].iter().any(|k| a.get(*k).is_some_and(|v| !v.is_null())) {
        for k in ARTBOARD_PARAMS {
            params.remove(k);
        }
    }
    for k in named_export_params(a) {
        if let Some(v) = a.get(*k).filter(|v| !v.is_null()) {
            params.insert((*k).into(), v.clone());
        }
    }
    if let Some(path) = params.get("path").and_then(Value::as_str) {
        let path = absolute_path(b, path)?;
        params.insert("path".into(), json!(path));
    }
    let cmd = if a.get("selection").and_then(Value::as_bool) == Some(true) { "document.exportSelection" } else { "document.export" };
    let params = Value::Object(params);
    // The app that answers can be an older one, which reads a wrong value as false.
    check_acknowledge_loss(&params, cmd, false).map_err(|e| e.to_string())?;
    exec(b, cmd, params)
}

/// The named `export` arguments passed on to `document.export`. `scale` is raster pixels per
/// point, so only a raster format gets it: DXF's own (drawing units per unit, given in `options`)
/// would resize the drawing and leave its units unset.
fn named_export_params(a: &Args) -> &'static [&'static str] {
    let format = writable_format(a.get("format").and_then(Value::as_str), a.get("path").and_then(Value::as_str));
    if format.is_ok_and(|f| f.raster) {
        &["path", "format", "scale", "artboard", "range", "outlineText", "acknowledgeLoss"]
    } else {
        &["path", "format", "artboard", "range", "outlineText", "acknowledgeLoss"]
    }
}

/// Run one tool. Failures (unknown tool, bad arguments, command errors) come back as an
/// `isError` result so the model can read and correct them.
pub fn call_tool(b: &mut dyn Backend, name: &str, args: &Value) -> ToolResult {
    let empty = Map::new();
    let a = match args {
        Value::Object(o) => o,
        Value::Null => &empty,
        _ => return ToolResult::error("tool arguments must be a JSON object"),
    };
    match vectorcraft_engine::guard::catch_panic(|| dispatch(b, name, a)) {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => ToolResult::error(format!("{name}: {e}")),
        Err(e) => ToolResult::error(format!("internal error in `{name}`: {e} (please report this bug)")),
    }
}

/// Most steps one `command_batch` may hold, and most bytes its kept step results may total.
/// Batches run sequentially and every result is kept for later steps' `"$N.path"` references, so
/// without caps one batch could do unbounded work and pile up an unbounded reply (#1727).
pub(crate) const MAX_COMMAND_BATCH_STEPS: usize = 256;

pub(crate) const MAX_COMMAND_BATCH_BYTES: usize = 8 * 1024 * 1024;

/// Refuses an argument the tool's schema doesn't list, as `tools/call` does (#713).
pub(crate) fn check_tool_arguments(name: &str, args: &Args) -> Result<(), String> {
    let defs = tool_definitions();
    let props =
        defs.iter().find(|t| t.get("name").and_then(Value::as_str) == Some(name)).and_then(|t| t.get("inputSchema")?.get("properties")?.as_object());
    match props.and_then(|p| args.keys().find(|k| !p.contains_key(*k))) {
        Some(key) => Err(format!("unknown argument `{key}` for `{name}`")),
        None => Ok(()),
    }
}

fn command_batch(b: &mut dyn Backend, a: &Args) -> Result<ToolResult, String> {
    let steps = a.get("steps").and_then(Value::as_array).ok_or("`steps` must be an array")?;
    if steps.len() > MAX_COMMAND_BATCH_STEPS {
        return Err(format!("`steps` holds {} steps; at most {MAX_COMMAND_BATCH_STEPS}", steps.len()));
    }
    let stop = match a.get("stop_on_error") {
        None => true,
        Some(v) => v.as_bool().ok_or("`stop_on_error` must be a boolean")?,
    };
    let atomic = match a.get("atomic") {
        None => false,
        Some(v) => v.as_bool().ok_or("`atomic` must be a boolean")?,
    };
    let label = a.get("label");
    if label.is_some() && !atomic {
        return Err("`label` names the undo step of an atomic batch: give atomic:true too".into());
    }
    let mut group = atomic.then(|| BatchGroup::begin(b, label.unwrap_or(&Value::Null))).transpose()?;
    let (mut completed, mut failed, mut results) = (0, 0, Vec::new());
    // Each step's result (null for a failed one), for later steps' `"$N.path"` references.
    let mut values: Vec<Value> = vec![];
    // The kept results all go back in the reply, so their total size is capped: one batch can't
    // pile up an unbounded answer (#1727).
    let mut kept_bytes = 0usize;
    // The objects the drawing steps made (#2113).
    let mut created: Vec<Value> = vec![];
    // The steps whose work goes on after their reply: it can edit after the group ended.
    let mut background: Vec<usize> = vec![];
    for step in steps {
        let result = vectorcraft_engine::guard::catch_panic(|| {
            let args = step.as_object().ok_or("each step must be an object")?;
            if args.keys().any(|k| k != "id" && k != "params") {
                return Err("unknown step argument (expected id, params)".into());
            }
            let id = req_str(args, "id")?;
            let params = match args.get("params") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => vectorcraft_engine::steps::resolve(v, &values)?,
                Some(_) => return Err("`params` must be an object".into()),
            };
            match id {
                // The drawing tools, with the arguments `tools/call` takes (#2113).
                "draw_path" | "draw_shape" => {
                    let args = params.as_object().cloned().unwrap_or_default();
                    check_tool_arguments(id, &args)?;
                    let made = if id == "draw_path" { draw_path(b, &args)? } else { draw_shape(b, &args)? };
                    if let Some(new) = made.get("id").filter(|v| v.is_u64()) {
                        created.push(new.clone());
                    }
                    Ok(made)
                }
                _ => {
                    let result = b.call("engine.execute", json!({"command":id,"params":params}))?;
                    if let Some(group) = &mut group {
                        group.note_ended(Some(id), &params, &result);
                        if goes_on(id, &params, &result) {
                            background.push(results.len());
                        }
                    }
                    Ok(result)
                }
            }
        })
        .unwrap_or_else(|e| Err(format!("internal error: {e}")));
        match result {
            Ok(v) => {
                let entry = json!({"ok": true, "result": v});
                let size = entry.to_string().len();
                if kept_bytes.saturating_add(size) > MAX_COMMAND_BATCH_BYTES {
                    // The results already kept stay; this step ran, and its result is replaced by
                    // the reason the batch stops (saying it ran, so nobody runs it again). The loop breaks either way — carrying on would defeat the cap —
                    // and the atomic group below still closes, as for any stopped batch.
                    failed += 1;
                    values.push(Value::Null);
                    results.push(json!({"ok": false, "error": format!("this step ran, but the batch's results exceed {MAX_COMMAND_BATCH_BYTES} bytes: its result is dropped and the batch stops here")}));
                    break;
                }
                kept_bytes += size;
                completed += 1;
                values.push(entry["result"].clone());
                results.push(entry);
            }
            Err(e) => {
                failed += 1;
                values.push(Value::Null);
                results.push(json!({"ok":false,"error":e}));
                if stop {
                    break;
                }
            }
        }
    }
    // The steps that ran stay, as one undo step.
    let group_error = group.and_then(|group| group.end(b).err());
    let mut reply = json!({"completed":completed,"failed":failed,"results":results,"created":created});
    if !background.is_empty() {
        reply["background"] = json!(background);
    }
    if let Some(error) = &group_error {
        reply["undoGroupError"] = json!(error);
    }
    let mut r = ToolResult::json(&reply);
    r.is_error = failed > 0 || group_error.is_some();
    Ok(r)
}

/// Whether the work of `command`, run with `params`, goes on after its `reply`: in the background, or as the handler of a
/// script palette's event, which the app runs once no undo group is open. A `command.batch` goes on when one of its steps
/// does.
fn goes_on(command: &str, params: &Value, reply: &Value) -> bool {
    let waits = match command {
        "script.palette.event" => reply["waiting"] == true,
        "command.batch" => {
            let steps = params["commands"].as_array().into_iter().flatten();
            let replies = reply["results"].as_array().into_iter().flatten();
            steps.zip(replies).any(|(step, reply)| goes_on(step["command"].as_str().unwrap_or_default(), &step["params"], reply))
        }
        _ => false,
    };
    waits || reply["background"] == true
}

fn render_preview(b: &mut dyn Backend, a: &Args) -> Result<ToolResult, String> {
    let max = max_side(a)?.unwrap_or(1024);
    let index = match a.get("artboard") {
        None => 0,
        Some(v) => v.as_u64().ok_or("`artboard` must be a 0-based artboard index")?,
    };
    let trace_views = trace_views(a)?;
    let doc = b.call("document.inspect", json!({"depth":0}))?;
    let board =
        doc.get("artboards").and_then(Value::as_array).and_then(|v| v.get(usize::try_from(index).ok()?)).ok_or(format!("no artboard {index}"))?;
    let width = board.get("width").and_then(Value::as_f64).ok_or("artboard has no width")?;
    let height = board.get("height").and_then(Value::as_f64).ok_or("artboard has no height")?;
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err("invalid artboard dimensions".into());
    }
    // The headless renderer takes no smaller scale than the range's start. Bound its allocation even for
    // a huge artboard, then downsize to the requested dimensions.
    let scale = (f64::from(max) / width.max(height)).clamp(*crate::headless::SCALES.start(), 1.0);
    if width.max(height) * scale > 4096.0 {
        return Err("artboard is too large for a bounded preview".into());
    }
    let mut p = json!({"scale":scale, "artboard": index});
    if trace_views {
        p["traceViews"] = json!(true);
    }
    let r = b.call("ui.render", p)?;
    let encoded = r.get("pngBase64").and_then(Value::as_str).ok_or("renderer returned no image")?;
    let png = vectorcraft_format::base64_decode(encoded).ok_or("renderer returned bad base64")?;
    // The render was asked for at most 4096 a side.
    let img = super::handlers::decode_png(&png, 8192).map_err(|e| format!("read preview: {e}"))?;
    let img = if img.width() > max || img.height() > max { fitted(img, max, max, Resample::Average) } else { img };
    let rgba = img.to_rgba8();
    let raw = craft_image_codecs::Image::from_raw(
        rgba.width(),
        rgba.height(),
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        rgba.into_raw(),
    )
    .map_err(|e| format!("encode preview: {e}"))?;
    let out = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
        .map_err(|e| format!("encode preview: {e}"))?;
    let mut info = json!({"width":img.width(),"height":img.height()});
    if let Some(warnings) = r.get("warnings") {
        info["warnings"] = warnings.clone();
    }
    Ok(image_result(&out, info))
}
