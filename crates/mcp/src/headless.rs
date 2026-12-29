//! An in-process engine session that answers the control-channel methods itself.

use std::path::Path;
use std::sync::Arc;

use craft::platform::open::same_file;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::{SaveMode, gives_import_options, saves_library_graphic};
use vectorcraft_engine::cmd::links::LinkBase;
use vectorcraft_engine::cmd::rasterfx::{checking_type_edges, png_export_render_options, with_png_export_warnings};
use vectorcraft_engine::file_access::{self, AutomationRoots};
use vectorcraft_engine::{Session, UiRequest, ViewInfo};
use vectorcraft_render::Renderer;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, TOOL_GROUPS, ToolKey};

use crate::backend::Backend;

/// Headless backend: a [`Session`] plus a CPU [`Renderer`] for screenshots and PNG export.
pub struct Headless {
    pub session: Session,
    pub renderer: Renderer,
    /// View state handed to tools (zoom 1, smart guides on).
    pub view: ViewInfo,
    /// The folders its methods may read and write (`--automation-read-root`,
    /// `--automation-write-root`); `None`: anywhere.
    roots: Option<Arc<AutomationRoots>>,
    /// The last drag of the gesture in progress, kept across pointer calls: the canvas sends a
    /// final drag with the release's position and keys when they differ, which Rotate reads at
    /// the release. Cleared when the gesture ends or is canceled.
    last_drag: Option<PointerEvent>,
}

impl Default for Headless {
    fn default() -> Self {
        Self::new()
    }
}

/// Desktop UI commands that the app refuses for every control and MCP request, because each one
/// opens another app (`refuse_automation` in `vectorcraft-ui-egui`). `--connect` does not run them.
const KEYBOARD_ONLY: &[&str] =
    &["attributes.openUrl", "file.export.svg.browser", "file.reveal", "file.saveForWeb.browser", "file.showPackage", "links.reveal"];

/// Commands the desktop app adds on top of the engine; the headless backend implements them too so
/// `run_command` behaves the same in both modes.
const HOST_COMMANDS: &[(&str, &str, &str)] = &[
    (
        "file.open",
        "Open…",
        "{path} open any readable file (see document.formats) as a new document; when an open document was opened from or saved to this file, it comes to the front with its unsaved edits instead (`activated: true`) and the file is not read again (document.open reads it again); a document converted from a file Save does not write back to (a PNG or DXF, a .ai without its VectorCraft document) counts until it is saved under a name, and the file opens as a new document when it changed on disk since, or when the document was opened with import options (pages, layers, a DXF layout); templates open untitled",
    ),
    (
        "file.save",
        "Save",
        "{…as document.save} = document.save {path?, format?, options?, svg?: {…SVG options}}: .vectorcraft, .ai (a PDF that reopens editable), .pdf, .svg or .svgz (default: the document's own path and format)",
    ),
    ("file.export", "Export…", "{…as document.export} = document.export {path?, format?, artboard?, range?, scale?, …} (no path → dataBase64)"),
    (
        "file.exportForScreens",
        "Export for Screens…",
        "{folder?, zip?, artboards? | range? | fullDocument? | assets?, includeBleed?, includeArtboardFill?, subfolders?, preset?, formats?, settings?, prefix?} = document.exportForScreens (no folder → the files, or one zip, as dataBase64)",
    ),
    (
        "tool.select",
        "Select Tool",
        "{tool} e.g. selection, directSelection, sharedPoints, pen, rectangle, ellipse, polygon, star, lineSegment, or an installed tool plug-in's `tool` in plugin.list",
    ),
    (
        "tool.selectLastSelection",
        "Select Last Selection Tool",
        "{} choose the selection tool chosen last (Selection, Direct Selection, Group Selection or Shared Points; none yet: the Selection tool) → {tool}",
    ),
    (
        "tool.setOption",
        "Tool Option",
        "{key?, value? | values?: {key: value…}, tool?: id (default: the active tool)} → the tool's options (`{}` or no params reads them; params that are not an object are an error); kept options last across tool switches",
    ),
];

fn s<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str)
}

/// An optional param read with `read`: none when it is omitted or null, else an error naming the
/// key when `read` gets nothing from its value.
fn opt<T>(p: &Value, k: &str, read: impl Fn(&Value) -> Option<T>, what: &str) -> Result<Option<T>, String> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => read(v).map(Some).ok_or_else(|| format!("`{k}` must be {what}")),
    }
}

fn opt_bool(p: &Value, k: &str) -> Result<Option<bool>, String> {
    opt(p, k, Value::as_bool, "true or false")
}

fn opt_text(p: &Value, k: &str) -> Result<Option<String>, String> {
    opt(p, k, |v| v.as_str().map(str::to_owned), "a string")
}

/// A pointer packet's `mods`: none when omitted or null, else an object of booleans.
fn packet_mods(p: &Value) -> Result<Option<Mods>, String> {
    opt(p, "mods", |m| m.as_object().and_then(|_| serde_json::from_value(m.clone()).ok()), "an object of true or false values")
}

pub(crate) fn pointer_kind(k: &str) -> Option<PointerKind> {
    Some(match k {
        "down" => PointerKind::Down,
        "drag" => PointerKind::Drag,
        "up" => PointerKind::Up,
        "move" => PointerKind::Move,
        "doubleclick" | "dblclick" => PointerKind::DoubleClick,
        "tripleclick" => PointerKind::TripleClick,
        _ => return None,
    })
}

fn tool_key(name: &str) -> Option<ToolKey> {
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => ToolKey::Enter,
        "esc" | "escape" => ToolKey::Escape,
        "backspace" => ToolKey::Backspace,
        "delete" => ToolKey::Delete,
        "up" | "arrowup" => ToolKey::Up,
        "down" | "arrowdown" => ToolKey::Down,
        "left" | "arrowleft" => ToolKey::Left,
        "right" | "arrowright" => ToolKey::Right,
        "[" | "bracketleft" | "openbracket" => ToolKey::BracketLeft,
        "]" | "bracketright" | "closebracket" => ToolKey::BracketRight,
        "tab" => ToolKey::Tab,
        k if k.len() == 1 && k.bytes().all(|b| b.is_ascii_lowercase()) => ToolKey::Letter(k.chars().next()?),
        k if k.len() == 1 => ToolKey::Digit(k.parse().ok()?),
        _ => return None,
    })
}

/// Does a shortcut like `Cmd+Shift+]` match `key` + `mods`?
fn shortcut_matches(shortcut: &str, key: &str, mods: Mods) -> bool {
    let parts: Vec<&str> = shortcut.split('+').collect();
    let Some((k, ms)) = parts.split_last() else { return false };
    let has = |m: &str| ms.iter().any(|x| x.eq_ignore_ascii_case(m));
    k.eq_ignore_ascii_case(key)
        && has("cmd") == mods.cmd
        && has("shift") == mods.shift
        && (has("alt") || has("option")) == mods.alt
        && has("ctrl") == mods.ctrl
}

impl Headless {
    /// A session with no document (the first `file.new` / `app.open` creates one).
    pub fn new() -> Self {
        Self { session: Session::new(), renderer: Renderer::new(), view: ViewInfo::default(), roots: None, last_drag: None }
    }

    /// Confine the files every method reads and writes to `roots` ([`file_access`]).
    pub fn with_automation_roots(mut self, roots: Option<Arc<AutomationRoots>>) -> Self {
        self.roots = roots;
        self
    }

    /// A session with a fresh default (Letter) document, ready to draw into.
    pub fn with_document() -> Self {
        let mut h = Self::new();
        h.ensure_document();
        h
    }

    /// Create a default document when none is open.
    pub fn ensure_document(&mut self) {
        if self.session.active().is_none()
            && let Err(e) = self.session.execute("file.new", &json!({}))
        {
            log::error!("file.new failed: {e}");
        }
    }

    fn exec(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        // A command can switch tools, change the document or cancel a gesture: the drag in
        // progress no longer belongs to a release that follows.
        self.last_drag = None;
        // A key the command's description doesn't name is an error, not a default (#1442).
        match HOST_COMMANDS.iter().find(|c| c.0 == id) {
            Some(&(_, _, doc)) => vectorcraft_engine::check_keys(id, doc, params)
                .and_then(|()| vectorcraft_engine::cmd::params::check_file_values(id, doc, params))
                .map_err(|e| e.to_string())?,
            None if vectorcraft_engine::find_command(id).is_some() => {
                self.session.check_params(id, params).map_err(|e| e.to_string())?;
            }
            None if KEYBOARD_ONLY.contains(&id) => {
                return Err(format!(
                    "`{id}` opens another app: only the person at the keyboard can run it in the desktop app; control and MCP requests are refused, in the open window too"
                ));
            }
            None if crate::ui_catalog::UI_COMMANDS.iter().any(|(cid, ..)| *cid == id) => {
                if id == "type.addSessionFonts" {
                    return Err("`type.addSessionFonts` is available only in the VectorCraft web app".into());
                }
                return Err(format!("`{id}` is a desktop UI command (`ui: true`): it {}", crate::agents::NEEDS_WINDOW));
            }
            None => self.session.check_params(id, params).map_err(|e| e.to_string())?,
        }
        match id {
            "file.open" => self.open(params),
            "file.save" => self.save(params),
            "file.export" => self.export(params),
            "file.exportForScreens" => self.session.execute("document.exportForScreens", params).map_err(|e| e.to_string()),
            "tool.select" => self.select_tool(params),
            "tool.selectLastSelection" => self.select_last_selection_tool(),
            "tool.setOption" => self.session.set_tool_option_cmd(params),
            _ => self.session.execute(id, params).map_err(|e| e.to_string()),
        }
    }

    fn commands(&self) -> Value {
        let mut v: Vec<Value> = self.session.commands().into_iter().map(|c| serde_json::to_value(c).unwrap_or_default()).collect();
        let mut seen: std::collections::HashSet<String> = v.iter().filter_map(|c| c.get("id").and_then(Value::as_str).map(str::to_owned)).collect();
        for (id, label, params) in HOST_COMMANDS {
            if !seen.insert((*id).to_owned()) {
                continue;
            }
            v.push(json!({"id": id, "label": label, "menu": [], "shortcut": null, "params": params, "enabled": true, "host": true}));
        }
        // Desktop menu commands (`UI_COMMANDS`): listed for discovery with `ui: true`. Running one
        // that only the desktop app implements still needs `--connect` (see `exec`).
        for (id, label, shortcut, params) in crate::ui_catalog::UI_COMMANDS {
            if !seen.insert((*id).to_owned()) {
                continue;
            }
            let sc = if shortcut.is_empty() { Value::Null } else { json!(shortcut) };
            v.push(json!({
                "id": id,
                "label": label,
                "menu": [],
                "shortcut": sc,
                "params": params,
                "enabled": true,
                "ui": true,
            }));
        }
        Value::Array(v)
    }

    fn select_tool(&mut self, p: &Value) -> Result<Value, String> {
        let t = s(p, "tool").ok_or("missing `tool`")?;
        if vectorcraft_tools::tool_info(t).is_none() {
            return Err(format!("unknown tool `{t}` (see ui.tool.list)"));
        }
        self.session.select_tool(t, self.view).map_err(|e| e.to_string())?;
        self.last_drag = None;
        Ok(json!({"tool": self.session.tool_id()}))
    }

    /// `tool.selectLastSelection`: the selection tool chosen last, kept when it is already active.
    fn select_last_selection_tool(&mut self) -> Result<Value, String> {
        let id = self.session.last_selection_tool();
        if self.session.tool_id() != id {
            self.session.select_tool(id, self.view).map_err(|e| e.to_string())?;
            self.last_drag = None;
        }
        Ok(json!({"tool": self.session.tool_id()}))
    }

    fn apply_ui_requests(&mut self, reqs: Vec<UiRequest>, out: &mut Vec<Value>) -> Result<(), String> {
        for r in reqs {
            match r {
                UiRequest::SwitchTool(t) => {
                    self.session.select_tool(&t, self.view).map_err(|e| e.to_string())?;
                }
                UiRequest::Dialog(k, p) => out.push(json!({"dialog": k, "params": p})),
                UiRequest::Panel(panel) => out.push(json!({"panel": panel})),
                UiRequest::Status(msg) => out.push(json!({"status": msg})),
                // Headless has no status bar to clear.
                UiRequest::ClearStatus(_) => {}
                // The place cursor's file, placed at once.
                UiRequest::Place(p) => {
                    self.session.execute("file.place", &p).map_err(|e| e.to_string())?;
                }
                // The host keeps its view's artboard on a press, as for the presses it hands over.
                UiRequest::HeldPress { .. } => {}
            }
        }
        Ok(())
    }

    fn pointer(&mut self, p: &Value) -> Result<Value, String> {
        let events = p.get("events").and_then(Value::as_array).ok_or("missing `events`")?;
        let base = packet_mods(p)?.unwrap_or_default();
        let default = PointerEvent::json_backquote(p, false)?;
        let held = events.iter().map(|e| PointerEvent::json_backquote(e, default)).collect::<Result<Vec<_>, _>>()?;
        // Every event is read before any is sent, so a malformed packet sends none of them.
        let read = events
            .iter()
            .zip(held)
            .map(|(e, backquote)| {
                let mods = packet_mods(e)?.unwrap_or(base);
                let kind = s(e, "kind").unwrap_or("");
                let kind = pointer_kind(kind).ok_or_else(|| format!("unknown pointer kind `{kind}` (down|drag|up|move|doubleclick|tripleclick)"))?;
                PointerEvent::json_check(e)?;
                if s(e, "space") == Some("screen") {
                    return Err("screen-space pointer events need the desktop app; use document coordinates".to_string());
                }
                Ok((e, kind, PointerEvent::json_position(e)?, mods, backquote))
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.ensure_document();
        let mut last_drag = self.last_drag;
        let result = (|| -> Result<Value, String> {
            let mut requests = vec![];
            for (e, kind, pos, mods, backquote) in read {
                let ev = PointerEvent { kind, pos, mods, backquote, pressure: PointerEvent::json_pressure(e), pen: PointerEvent::json_pen(e) };
                // The interactive canvas sends a final drag with the release's position and modifiers
                // when they differ from the last drag's: Rotate commits that drag's matrix and Ctrl
                // state, so pointer-up alone must not be the only event carrying them. Other tools
                // keep their earlier headless behaviour, which the release from the last drag gave.
                let events = if self.session.tool_id() == "rotate"
                    && kind == PointerKind::Up
                    && let Some(last) = last_drag
                    && (last.pos, last.mods, last.backquote) != (ev.pos, ev.mods, ev.backquote)
                {
                    vec![PointerEvent { kind: PointerKind::Drag, ..ev }, ev]
                } else {
                    vec![ev]
                };
                last_drag = match kind {
                    PointerKind::Drag => Some(ev),
                    PointerKind::Down | PointerKind::Up => None,
                    _ => last_drag,
                };
                for ev in events {
                    let reqs = self.session.pointer(&ev, self.view).map_err(|e| e.to_string())?;
                    self.apply_ui_requests(reqs, &mut requests)?;
                    // With no frames to show the highlight or apply an edit in later, each event waits for
                    // the work the tool runs on another thread (a hover's map, a release's merge).
                    if self.session.tool_waiting() {
                        let reqs = self.session.tool_poll(self.view, true).map_err(|e| e.to_string())?;
                        self.apply_ui_requests(reqs, &mut requests)?;
                    }
                }
                let hold = PointerEvent::json_hold(e);
                if hold > 0.0 {
                    let reqs = self.session.tool_tick(hold, self.view).map_err(|e| e.to_string())?;
                    self.apply_ui_requests(reqs, &mut requests)?;
                }
            }
            let sel = self.session.active().map(|d| d.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>()).unwrap_or_default();
            let key = self.session.active().and_then(|d| d.selection.key).map(|k| k.0);
            Ok(json!({"selection": sel, "key": key, "tool": self.session.tool_id(), "requests": requests}))
        })();
        self.last_drag = if result.is_ok() { last_drag } else { None };
        result
    }

    fn key(&mut self, p: &Value) -> Result<Value, String> {
        let key = s(p, "key").ok_or("missing `key`")?;
        let b = |n: &str| opt_bool(p, n).map(|on| on.unwrap_or(false));
        let mods = Mods { shift: b("shift")?, alt: b("alt")?, cmd: b("cmd")?, ctrl: b("ctrl")?, ..Mods::default() };
        // A character an open on-canvas value box takes (a digit, a decimal sign, a unit's letter)
        // is typed in it, ahead of what the key does otherwise. Shift uppercases letters; a digit
        // or punctuation key produces a different character when shifted and stays out.
        let text = if mods.shift { key.to_ascii_uppercase() } else { key.to_string() };
        if key.chars().count() == 1
            && !(mods.cmd || mods.ctrl || mods.alt)
            && (!mods.shift || key.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
            && self.session.tool_value_box_takes(&text)
        {
            let mut out = vec![];
            let reqs = self.session.tool_typed_text(&text, self.view).map_err(|e| e.to_string())?;
            self.apply_ui_requests(reqs, &mut out)?;
            return Ok(json!({"handledBy": "tool", "requests": out}));
        }
        // While an on-canvas value box is open, a paste key types the clipboard's text in it in the app, and Select All,
        // Copy and Cut keys act on the value it shows. Automation without the app has no system clipboard, so a paste
        // key fails instead of pasting objects, and while the box shows a value a Copy or Cut key fails instead of
        // acting on objects and Select All selects the typed value. With no value shown they act on the document.
        if self.session.tool_value_box_open()
            && let Some(c) = vectorcraft_engine::command_specs().iter().find(|c| c.shortcut.is_some_and(|sc| shortcut_matches(sc, key, mods)))
        {
            let shows = self.session.overlays(self.view).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::ValueBox { .. }));
            match c.id {
                "edit.paste" | "edit.pasteWithoutFormatting" => {
                    return Err(format!("`{}` needs the system clipboard for the open value box; type the value instead", c.id));
                }
                "edit.copy" | "edit.cut" if shows => {
                    return Err(format!("`{}` needs the system clipboard for the open value box", c.id));
                }
                "select.all" if shows => {
                    let edit = vectorcraft_tools::value_box::ValueEdit::SelectAll;
                    self.session.tool_value_box_edit(edit, self.view).map_err(|e| e.to_string())?;
                    return Ok(json!({"handledBy": "tool", "requests": []}));
                }
                _ => {}
            }
        }
        // A letter reaches the tool only when the tool claims it without Cmd, Ctrl or Alt (E while
        // a selection marquee is dragged); otherwise it is a shortcut.
        let mut tk = tool_key(key);
        if let Some(k @ ToolKey::Letter(_)) = tk
            && (mods.cmd || mods.ctrl || mods.alt || !self.session.tool_claims_key(k, self.view))
        {
            tk = None;
        }
        // An active text edit keeps Backspace and Delete after the pointer has been released.
        // A busy tool and a tool that claims a specific key with these modifiers also take it before commands. A tool
        // claims `[` and `]` without Cmd, Ctrl or Alt; with one held they are shortcuts (Cmd+] is Bring Forward), as in
        // the desktop app.
        let bracket_chord = matches!(tk, Some(ToolKey::BracketLeft | ToolKey::BracketRight)) && (mods.cmd || mods.ctrl || mods.alt);
        if let Some(k) = tk
            && (self.session.tool_busy()
                || !bracket_chord && self.session.tool_claims_key_with(k, mods, self.view)
                || matches!(k, ToolKey::Backspace | ToolKey::Delete) && self.session.tool_wants_text())
        {
            let mut out = vec![];
            let reqs = self.session.tool_key(k, mods, self.view).map_err(|e| e.to_string())?;
            if matches!(k, ToolKey::Escape | ToolKey::Enter) {
                self.last_drag = None;
            }
            self.apply_ui_requests(reqs, &mut out)?;
            return Ok(json!({"handledBy": "tool", "requests": out}));
        }
        if let Some(c) = vectorcraft_engine::command_specs().iter().find(|c| c.shortcut.is_some_and(|sc| shortcut_matches(sc, key, mods))) {
            let r = self.exec(c.id, &json!({}))?;
            return Ok(json!({"handledBy": "command", "command": c.id, "result": r}));
        }
        if let Some(t) = TOOL_GROUPS.iter().flat_map(|g| g.iter()).find(|t| t.shortcut.is_some_and(|sc| shortcut_matches(sc, key, mods))) {
            self.session.select_tool(t.id, self.view).map_err(|e| e.to_string())?;
            self.last_drag = None;
            return Ok(json!({"handledBy": "tool.select", "tool": t.id}));
        }
        // Backspace clears the selection as Delete does (as in the desktop app).
        if tk == Some(ToolKey::Backspace) && mods == Mods::default() && self.session.active().is_some_and(|d| !d.selection.is_empty()) {
            let r = self.exec("edit.clear", &json!({}))?;
            return Ok(json!({"handledBy": "command", "command": "edit.clear", "result": r}));
        }
        if let Some(k) = tk.filter(|_| !bracket_chord) {
            let mut out = vec![];
            let reqs = self.session.tool_key(k, mods, self.view).map_err(|e| e.to_string())?;
            if matches!(k, ToolKey::Escape | ToolKey::Enter) {
                self.last_drag = None;
            }
            self.apply_ui_requests(reqs, &mut out)?;
            return Ok(json!({"handledBy": "tool", "requests": out}));
        }
        Err(format!("no headless binding for key `{key}`"))
    }

    fn render(&mut self, p: &Value) -> Result<Value, String> {
        let idx = opt(p, "artboard", |v| v.as_u64().and_then(|i| usize::try_from(i).ok()), "a whole number of 0 or more")?.unwrap_or(0);
        let scale = opt(p, "scale", Value::as_f64, "a number")?.unwrap_or(1.0).clamp(0.01, 16.0);
        let trace_views = opt_bool(p, "traceViews")? == Some(true);
        let data = opt_bool(p, "data")? == Some(true);
        let path = opt_text(p, "path")?;
        let st = self.session.active().ok_or("no document")?;
        let doc = st.doc.clone();
        let r = doc.artboards.get(idx).map(|a| a.rect).ok_or("no such artboard")?;
        vectorcraft_render::raster_size(r, scale)?;
        // Rendered with the options of a PNG export on white, so its pixels are the exported file's.
        // `traceViews: true` draws Image Trace objects as their View shows them, as the canvas does.
        let mut opts = png_export_render_options(&self.session, [255; 3]);
        opts.trace_views = trace_views;
        // Linked images and placed documents are drawn from their files, the artboard's background
        // color behind the art, and no symbol or opacity mask editing layer, as in a PNG export.
        let base = LinkBase::of(st);
        let renderer = &mut self.renderer;
        let edges = self.session.prefs.warn_type_over_artboard_edge;
        let (img, warnings) = checking_type_edges(edges, || {
            with_png_export_warnings(&doc, base, idx, Some(&opts), |full| renderer.render_region_with(full, r, scale, &opts))
        });
        // A cancelled render stops drawing: the picture is not whole and is not written.
        vectorcraft_engine::cancel::check().map_err(|e| e.to_string())?;
        let png = img.to_png()?;
        let mut out = json!({"width": img.width, "height": img.height});
        // The notes a PNG export of the artboard gives, in its order.
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        match path.as_deref() {
            Some(path) => {
                file_access::check_write(path)?;
                vectorcraft_format::write_atomic(std::path::Path::new(path), &png).map_err(|e| format!("write {path}: {e}"))?;
                out["path"] = json!(path);
                // `data: true` asks for the image as well as the file.
                if data {
                    out["pngBase64"] = json!(vectorcraft_format::base64_encode(&png));
                }
            }
            None => out["pngBase64"] = json!(vectorcraft_format::base64_encode(&png)),
        }
        Ok(out)
    }

    /// `app.open {path, importer?, params?}`: any readable file as a new active document
    /// (`document.open`, with the importer plug-in `importer` names and its parameters `params`).
    /// An open document whose own file this is, or that was converted from it, comes to the front
    /// with its unsaved edits instead, as in the app; `importer` (File › Open With) always reads
    /// the file again.
    pub fn open(&mut self, p: &Value) -> Result<Value, String> {
        let path = opt_text(p, "path")?.ok_or("missing `path`")?;
        let path = path.as_str();
        let roots = self.roots.clone();
        if p.get("importer").is_none_or(Value::is_null)
            && let Some(r) = file_access::confine(roots.as_ref(), || self.activate_open(path, p))?
        {
            return Ok(r);
        }
        let mut params = json!({"path": path});
        for k in ["importer", "params"] {
            if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
                params[k] = v.clone();
            }
        }
        file_access::confine(roots.as_ref(), || self.session.execute("document.open", &params)).map_err(|e| e.to_string())
    }

    /// The open document whose own file is `path`, or that was converted from it when `p` gives no
    /// import options ([`gives_import_options`]), made active → [`Session::activated_reply`], or
    /// `None` when there is none.
    fn activate_open(&mut self, path: &str, p: &Value) -> Result<Option<Value>, String> {
        // A folder the agent may not read stays out of reach, open or not.
        file_access::check_read(path)?;
        let canonical = std::fs::canonicalize(path).ok();
        let is_file = |open: &str| same_file(Path::new(open), Path::new(path), canonical.as_deref());
        let Some(index) = self.session.index_of_file(is_file, !gives_import_options(p)) else {
            return Ok(None);
        };
        let Some(r) = self.session.activated_reply(index) else {
            return Ok(None);
        };
        self.session.execute("document.activate", &json!({"index": index})).map_err(|e| e.to_string())?;
        Ok(Some(r))
    }

    /// `app.save {path?, format?, options?}`: `document.save` (by default the document's own path and
    /// format); remembers the path and clears the dirty flag. A document opened from a library graphic
    /// or text item is saved to the library without a path.
    pub fn save(&mut self, p: &Value) -> Result<Value, String> {
        let path = opt_text(p, "path")?;
        let st = self.session.active().ok_or("no document")?;
        let needs_path = path.is_none() && st.path.is_none();
        if needs_path && !saves_library_graphic(&self.session, SaveMode::Save, p) {
            return Err("missing `path` (document was never saved)".into());
        }
        let roots = self.roots.clone();
        file_access::confine(roots.as_ref(), || self.session.execute("document.save", p)).map_err(|e| e.to_string())
    }

    /// `app.export {path?, format?, …}`: `document.export` (format defaults to the path's extension).
    pub fn export(&mut self, p: &Value) -> Result<Value, String> {
        // The key check of `document.export` runs before the file is written.
        self.session.check_params("document.export", p).map_err(|e| e.to_string())?;
        let roots = self.roots.clone();
        file_access::confine(roots.as_ref(), || self.session.execute("document.export", p)).map_err(|e| e.to_string())
    }
}

impl Backend for Headless {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let roots = self.roots.clone();
        file_access::confine(roots.as_ref(), || self.answer(method, &params))
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        "headless".into()
    }
}

impl Headless {
    /// One control-channel method ([`Backend::call`]).
    fn answer(&mut self, method: &str, p: &Value) -> Result<Value, String> {
        match method {
            "engine.execute" | "ui.menu.invoke" | "command" => {
                let id = s(p, "command").or(s(p, "id")).ok_or("missing `command`")?.to_string();
                let params = match p.get("params") {
                    None | Some(Value::Null) => json!({}),
                    Some(v) => v.clone(),
                };
                self.exec(&id, &params)
            }
            "engine.commands" => Ok(vectorcraft_engine::cmd::filter_command_catalog(self.commands(), p)),
            "document.inspect" => self.exec("document.inspect", p),
            "document.node" => self.exec("document.node", p),
            "document.json" => self.exec("document.json", &json!({})),
            "ui.tool.select" => self.select_tool(p),
            "ui.tool.list" => Ok(serde_json::to_value(vectorcraft_tools::catalog::groups()).unwrap_or_default()),
            "ui.pointer" => self.pointer(p),
            "ui.key" => self.key(p),
            "ui.render" | "ui.screenshot" => self.render(p),
            "app.open" => self.open(p),
            "app.save" => self.save(p),
            "app.export" => self.export(p),
            "app.quit" => Ok(Value::Null),
            crate::agents::FOLDERS_METHOD => Ok(crate::agents::headless_folders(self.roots.as_deref())),
            m if m.starts_with("ui.") => Err(format!("`{m}` {}", crate::agents::NEEDS_WINDOW)),
            other => Err(format!("unknown method `{other}`")),
        }
    }
}
