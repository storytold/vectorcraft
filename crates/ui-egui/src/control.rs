//! Programmatic control of the running app (agents, tests, MCP).
//!
//! Methods (JSON-lines over the host's transport):
//! - `engine.execute {command, params}` / `ui.menu.invoke {command|id, params}`: run any command
//! - `engine.commands`: engine + UI commands with enablement
//! - `document.inspect`: document summary; `ui.inspect`: UI state
//! - `ui.docking`: the panel layout in use, the open flyout, the focused panel and the docking
//!   controls' rects
//! - `ui.menu.list`: flattened menu tree
//! - `ui.contextMenu.list`: the canvas context menu for the current selection, flattened
//! - `ui.tool.select {tool}`, `ui.tool.list`
//! - `ui.pointer {events:[{kind: down|drag|up|move|doubleclick|tripleclick, x, y, backquote?, space?: "doc"|"screen"}], mods?, backquote?}`:
//!   drive the active tool through the same path as the mouse; the reply waits for an edit the
//!   gesture started on another thread
//! - `ui.key`, `ui.type` (`ui.text`), `ui.move`, `ui.click`, `ui.wheel`, `ui.release`, `ui.ime`,
//!   `ui.capsLock`: real input queued on the window host ([`synthetic::input_method`]), answered
//!   once it was processed; `ui.drag {x, y, toX, toY, steps?}` is a held click, moves and a release
//! - `ui.find`: the controls of the window's access tree that match a name or role
//! - `ui.set {brightness?, panel?, dockTab?, rulers?, outline?, …}`
//! - `ui.dialog.set` / `ui.dialog.confirm` / `ui.dialog.cancel`: answered by
//!   `craft::automation::dialogs::dialog_reply` for the dialog asked for (`dialog`, default `"top"`), and by
//!   `dialogs::simplify_slider::dialog_method` for the Simplify and Smooth sliders. A set with an `action` replies
//!   `{dialog, result}`: the dialog as the set left it, and the reply to its confirm or cancel. A confirm, or a set with
//!   `action: "confirm"`, of a dialog that holds its OK replies once the app accepts it, or with the app's
//!   refusal as its error
//! - `ui.resize {width, height}`, `ui.focus`, `ui.screenshot {path?, focus?, viewport?}` (without a path the
//!   PNG comes back in the reply; `viewport` is `"main"`, the default, `"preferences"` or a floating panel's id)
//! - `ui.render {path?, scale?, artboard?, data?, traceViews?}`: render an artboard headlessly
//!   (`artboard`: its 0-based index, default the first; PNG with the pixels of a PNG export on
//!   white; `traceViews: true` draws Image Trace objects in their View, as the canvas does; without
//!   a path, or with `data: true`, as `pngBase64`; linked images and placed documents drawn from
//!   their files, the artboard's background color behind its art, and the temporary layer of symbol
//!   or opacity mask editing left out; `warnings` as a PNG export gives them: type that doesn't fit
//!   its frame, a stroke outline drawn with its inner lobes, an image that couldn't be decoded, a
//!   Rasterize image made at the resolution of the drawing around it, type in a missing font or
//!   style, and linked files drawn from their previews)
//! - `app.open {path}` (any readable format) / `app.save {path?, svg?: {…SVG options}}` / `app.quit`
//!   (`file.close`, `file.closeAll` and `app.quit` first open a `saveChanges` dialog for each
//!   modified document: `ui.dialog.confirm` saves, set `choice: "dontSave"` then confirm to close
//!   without saving; `app.quit` returns `{"pending": "generateImageQuit"}` while a picture of the
//!   Generate Image panel is being made or not private yet, and only the person quits then)
//! - `app.export {path?, format?, …document.export options}`: encoded by the engine, written through
//!   the host; the document keeps its path. No path → `{dataBase64, format, bytes}` (as headless)
//! - `wait: true` on `app.save` and `app.export`: the file is written before the reply, even with
//!   Background Save or Background Export on. A `wait` other than true, false or null is refused

use std::sync::atomic::{AtomicU64, Ordering};

use craft::automation::control::JobId;
use craft::automation::dialogs::MAX_DIALOG_FIELDS;
use craft::automation::protocol::Params;
use craft::automation::screenshot::ScreenshotParams;
use craft::automation::synthetic::{self, Click, Move, Release};
use craft::automation::{ControlRequest, Reply};
use craft::behavior::CanvasView;
use craft::ui::canvas::ViewTurn;
use craft::ui::dialog::DialogId;
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::ParamsPlace;
use vectorcraft_engine::cmd::links::LinkBase;
use vectorcraft_engine::cmd::rasterfx::{checking_type_edges, png_export_render_options, with_png_export_warnings};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::VectorcraftApp;

/// The most `ui.move` steps one `ui.drag` queues between its press and its release.
pub(crate) const MAX_DRAG_STEPS: u64 = 256;

fn input_count(p: &Value, key: &str, default: u64, max: u64) -> Result<usize, String> {
    let n = match p.get(key) {
        None => default,
        Some(v) => v.as_u64().ok_or_else(|| format!("`{key}` must be a non-negative integer"))?,
    };
    if n > max {
        return Err(format!("`{key}` must be at most {max}"));
    }
    // Preserve legacy zero behaviour: zero steps still perform once.
    usize::try_from(n.max(1)).map_err(|_| format!("`{key}` is out of range"))
}

/// The token of a reply the channel holds: a screenshot's or a `ui.pointer` wait's job. Each differs
/// from every one handed out before, so no two pending replies share one.
fn next_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A `ui.pointer` reply the channel holds as job `job` ([`Reply::AfterJob`]) until the events numbered
/// `from..to` ([`vectorcraft_engine::Session::input_applied`]) have been made and the edit they started
/// on another thread is applied, so it shows the selection after the edit.
pub(crate) struct PointerWait {
    job: JobId,
    from: u64,
    to: u64,
    document: Option<u64>,
}

/// Answers each held `ui.pointer` reply whose edit is applied ([`PointerWait`]), with the selection of
/// the document the gesture was made in. Runs once per pass, after the canvas checked on the tool.
pub(crate) fn answer_pointer_waits(app: &mut VectorcraftApp) {
    for wait in std::mem::take(&mut app.pointer_waits) {
        if !app.session.input_applied(wait.from, wait.to) {
            app.pointer_waits.push(wait);
            continue;
        }
        let reply = pointer_reply_for(app, wait.document);
        if let Some(channel) = app.channel.as_mut() {
            channel.job_finished(wait.job, &reply);
        }
    }
}

/// The reply to `ui.pointer`: the selection, the key object and the active tool.
pub(crate) fn pointer_reply(app: &mut VectorcraftApp) -> Value {
    pointer_reply_for(app, app.session.active().map(|d| d.uid))
}

pub(crate) fn pointer_reply_for(app: &VectorcraftApp, document: Option<u64>) -> Value {
    let state = document.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid));
    match state {
        Some(state) => json!({
            "ok": true,
            "result": {
                "selection": state.selection.objects.iter().map(|id| id.0).collect::<Vec<_>>(),
                "key": state.selection.key.map(|id| id.0),
                "tool": app.session.tool_id(),
            }
        }),
        None => json!({"ok": false, "error": "the gesture's document is no longer open"}),
    }
}

fn ok(v: Value) -> Reply {
    Reply::from_result(Ok(v))
}
pub(crate) fn err(e: impl std::fmt::Display) -> Reply {
    Reply::from_result(Err(e.to_string()))
}
/// How the error of a request that stopped with a panic starts.
pub(crate) const INTERNAL_ERROR: &str = "internal error: ";
/// The reply to a request that stopped with the panic `msg`.
pub(crate) fn panicked(msg: &str) -> Reply {
    err(format!("{INTERNAL_ERROR}{msg} (please report this bug)"))
}
fn wrap(r: Result<Value, String>) -> Reply {
    Reply::from_result(r)
}

/// The hosted dialogs open on `host` as a reply lists them (`ui.inspect`, `ui.dialog.set`), without the whole paths of
/// files the request may not see.
fn shown_dialogs(app: &VectorcraftApp, host: &craft::ui::dialog::DialogHost) -> Value {
    let mut open = craft::automation::dialogs::inspect(host);
    crate::dialogs::javascript_files::show_selected(app, &mut open);
    crate::dialogs::save_for_web::output_settings::show_background(&mut open);
    open
}

/// The hosted dialog that `params` names (`dialog`: an id as a decimal string or a number, or `"top"` for the top
/// one) as `ui.inspect` lists it, `{id, parent, key, fields}`, or null when none is open.
fn set_dialog(app: &VectorcraftApp, host: &craft::ui::dialog::DialogHost, params: &Value) -> Value {
    let Ok(id) = craft::automation::dialogs::dialog_id(host, params) else { return Value::Null };
    let id = id.value().to_string();
    let open = shown_dialogs(app, host);
    open.as_array().and_then(|list| list.iter().find(|d| d["id"] == id.as_str())).cloned().unwrap_or(Value::Null)
}

/// The reply to a `ui.dialog.set` with an `action`, from `reply`, the reply to its confirm or cancel: on success
/// `{dialog, result}`, with `dialog` as the set left it and `result` the answer's result, and otherwise `reply`.
pub(crate) fn answered_set(dialog: Value, reply: Value) -> Value {
    if reply["ok"] != true {
        return reply;
    }
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    json!({"ok": true, "result": {"dialog": dialog, "result": result}})
}

pub fn all_commands(app: &VectorcraftApp) -> Value {
    let mut v: Vec<Value> = app.session.commands().into_iter().map(|c| serde_json::to_value(c).unwrap_or_default()).collect();
    for (id, label, sc, params) in crate::menus::UI_COMMANDS {
        let sc = crate::shortcut_editor::ui_command_default(id, sc, crate::keymap::platform());
        v.push(json!({"id": id, "label": label, "shortcut": sc, "params": params, "enabled": crate::menus::enabled(app, id), "ui": true}));
    }
    Value::Array(v)
}

pub fn inspect(app: &VectorcraftApp, ctx: &egui::Context) -> Value {
    let r = ctx.content_rect();
    let mut ui = serde_json::to_value(&app.ui).unwrap_or_default();
    // The old floating panels' record, kept only to read older preferences: `ui.docking` has
    // the layout.
    if let Some(fields) = ui.as_object_mut() {
        fields.remove("floating_panels");
        // Preferences is the app's own window, not a hosted dialog: its draft shows as an open dialog's fields.
        if let Some(prefs) = crate::prefs_dialog::fields(app) {
            fields.insert("dialog".into(), json!({"kind": "preferences", "fields": prefs}));
        }
        leave_out_unreadable_paths(fields);
    }
    let mut dialogs = app.dialogs().map_or_else(|| json!([]), |dialogs| dialogs.with(|host| shown_dialogs(app, host)));
    crate::dialogs::find_replace::show_action(app, &mut dialogs);
    // The Simplify or Smooth slider over the canvas, listed first: `"top"` names a hosted dialog open with it.
    if let (Some(open), Some(strip)) = (dialogs.as_array_mut(), crate::dialogs::simplify_slider::inspected(app)) {
        open.insert(0, strip);
    }
    if let (Some(open), Some(options)) = (dialogs.as_array_mut(), crate::prefs_dialog::inspect_options(app)) {
        open.push(options);
    }
    // Until the first frame of a document is drawn, the canvas holds the last one of another.
    let active = app.session.active().map(|st| st.uid as usize);
    let own_frame = app.canvas.key.as_ref().is_some_and(|key| Some(key.doc) == active);
    json!({
        "scriptRunning": app.session.script_running(),
        "scriptReport": app.session.shown_script_report(),
        "tool": app.session.tool_id(),
        "toolOptions": app.session.tool_options(),
        "ui": ui,
        // The window's open dialogs, the top one last, with their fields.
        "dialogs": dialogs,
        // Not saved with the UI state, so not in `ui`: 0 normal … 3 Presentation Mode.
        "screenMode": app.ui.screen_mode,
        // The Contextual Task Bar: pinned (not saved either); `ui.locate` finds where it shows.
        "taskBar": {"pinned": app.ui.task_bar_place.place.pinned},
        // The Quick Pen toolbar: pinned (not saved either); `ui.locate` finds where it shows.
        "quickPenToolbar": {"pinned": app.ui.quick_pen_bar_place.place.pinned},
        "view": app.view().map(|v| serde_json::to_value(v).unwrap_or_default()),
        "canvasRect": app.canvas_view().map(|v| json!([v.rect.left(), v.rect.top(), v.rect.width(), v.rect.height()])),
        "contourGradientFallback": own_frame && app.canvas.contour_fallback,
        "contourGradientReduced": own_frame && app.canvas.contour_reduced,
        // The display profile the canvas is drawn through, or why none (Preferences ›
        // User Interface › Use Monitor Profile for Canvas).
        "displayProfile": app.display_profile.status(app.session.prefs.monitor_profile_display),
        // With Preferences › General › Display Print Size at 100% Zoom on, the measured density of
        // the main window's display in points per inch (null where none was measured), and the
        // points an inch takes at 100% in the current window. Both are null with it off, when the
        // desktop app does not measure the displays.
        "screenPpi": app.session.prefs.display_print_size.then(|| app.services.screen_ppi.ppi()).flatten(),
        "printPpi": app.print_ppi(),
        // Window › Arrange › Tile and its layout (not saved, so not in `ui`) and the panes the
        // last frame drew: each one's document index, view number (Window › New Window) and rect.
        // Canvas coordinates map to the current window's pane, inside its rulers and scroll bars
        // (`canvasRect`).
        "tiled": app.ui.tiled,
        "tileLayout": app.ui.tile_layout.name(),
        "panes": app.canvas.panes.last.iter().map(|(w, c)| json!({
            "document": w.0,
            "view": w.1,
            "rect": [c.left(), c.top(), c.width(), c.height()],
            "active": crate::doc_windows::current(app) == Some(*w),
        })).collect::<Vec<_>>(),
        // Window › Arrange › Float in Window: the floating windows' documents, by index. While the
        // current one floats, `canvasRect` is in its window's coordinates.
        "floating": crate::doc_windows::floating_windows(app).iter().map(|w| w.0).collect::<Vec<_>>(),
        // Window › New Window: every window, as [document index, view number], in tab order, and
        // the current one.
        "windows": crate::doc_windows::windows(app),
        "currentWindow": crate::doc_windows::current(app),
        "window": [r.width(), r.height()],
        "documents": app.session.documents().iter().map(|d| json!({"title": d.title(), "dirty": d.is_dirty()})).collect::<Vec<_>>(),
        "activeDocument": app.session.active_index(),
        // `frameMs` is the presented UI pass. The other spans describe the main window's last
        // finished frame (`FrameSpans`): `inputMs` is the work before it, which `frameMs` leaves
        // out, and `passesMs` adds the passes egui discarded.
        "perf": {
            "frameMs": app.perf.frame_ms,
            "renderMs": app.perf.render_ms,
            "fps": app.perf.fps,
            "inputMs": app.spans.input_ms,
            "inputRuns": app.spans.input_runs,
            "dockMs": app.spans.dock_ms,
            "canvasMs": app.spans.canvas_ms,
            "passes": app.spans.passes,
            "passesMs": app.spans.passes_ms,
            "discardReasons": app.spans.discard_reasons,
            "accesskit": app.spans.accesskit,
        },
        "graphicsAdapter": app.graphics_adapter,
        // The menus are in the macOS menu bar rather than the window.
        "nativeMenuBar": app.services.native_menu.is_some(),
        // Saves and exports still being written in the background (Background Save / Export), then those that wait for them.
        "background": app.background.jobs.iter().map(|j| j.label.as_str()).filter(|l| !l.is_empty()).chain(app.background.queued_labels()).collect::<Vec<_>>(),
        // Current plug-in filter runs, separate from background saves and exports. Reading them
        // does not poll a worker or apply its output.
        "pluginRuns": crate::plugin_runs::inspect(app),
        // Documents still being read off the UI thread (File › Open, Open Recent): their paths, without
        // the ones outside the read root.
        "opening": app.opening.pending.iter().map(|p| p.path.as_str()).filter(|p| readable(p)).collect::<Vec<_>>(),
        // Files still being read off the UI thread for Place (the Place dialog's OK, drops): their
        // names, in the order they are placed.
        "placing": app.placing.pending.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        // The screen color sampler is shown, waiting for the person at the computer
        // (`ui.sampleScreenColor`).
        // PLAN: assumed `ScreenPick::busy(&self) -> bool` on `app.screen_pick` (shell C2)
        "screenSampler": app.screen_pick.busy(),
        // A native file dialog open off the UI thread (`open`, `place`, `save`, `folder`), waiting
        // for the person at the computer: what asked for it runs again when it answers.
        // PLAN: assumed `file_dialog_kind() -> Option<&'static str>` (files-01:77)
        "fileDialog": app.file_dialog_kind(),
    })
}

/// The fields of the UI state, by their keys in `ui.inspect`'s `ui`, that hold panel ids: the panel
/// popped out of the collapsed column, the dock's workspace (its layout, closed and floated panels), the older
/// docking layout, closed panels' places and groups, the panels shown as icons or collapsed, and the older floating
/// panels' record.
const PANEL_FIELDS: [&str; 8] =
    ["open_panel", "dock", "docking", "docking_hidden", "docking_hidden_groups", "docking_icons", "docking_collapsed", "floating_panels"];

/// The ids of the loaded libraries (`loaded/<path>`) that the UI state refers to and whose file the
/// request may not read, each with the id a reply shows instead: `loaded/<file name>`, as a library
/// loaded without a path is named. The UI state refers to a library by its bare id in a library panel
/// and the Color Guide's limit, by a panel id (`library:<kind>:loaded/<path>`) in the fields of
/// [`PANEL_FIELDS`], the workspaces' layouts and the keys of shortcut overrides (`panel:<panel id>`,
/// saved and in an open Keyboard Shortcuts dialog), and by either in the `library` and `panel` params of
/// recorded actions' steps. Text the person types (a command palette query, a workspace's or an
/// action's name) is not read. The session's loaded libraries whose file the request may not read are
/// hidden too. The ids are numbered as the library commands number them
/// ([`vectorcraft_engine::cmd::swatchlib::concealed_library_ids`]), so that two libraries stay two and
/// `ui.inspect`, `ui.docking` and the library commands show a library under the same id.
fn unreadable_library_ids(app: &VectorcraftApp) -> Hiding {
    let mut rest = std::collections::BTreeSet::new();
    let ui = serde_json::to_value(&app.ui).unwrap_or_default();
    for field in PANEL_FIELDS {
        collect_library_panel_ids(&ui[field], &mut rest);
    }
    // A shortcut for showing a panel is kept under its `window.panel {panel}` command, in the saved sets and in an
    // open Keyboard Shortcuts dialog.
    let editing = app.shortcuts_dialog.iter().filter_map(|d| d.keymap.as_ref()).map(|keymap| keymap.overrides());
    for (key, _) in app.ui.shortcut_sets.sets().values().chain(editing).flat_map(|overrides| overrides.iter()) {
        if let Some(panel) = crate::keymap::entry_of_stored(key).strip_prefix("panel:") {
            collect_library_panel_ids(&json!(panel), &mut rest);
        }
    }
    collect_library_params(&ui["action_sets"], &mut rest);
    for workspace in ["custom_workspaces", "workspace_changes"].iter().filter_map(|k| ui[k].as_array()).flatten() {
        for (_, layout) in workspace.as_object().into_iter().flatten().filter(|(k, _)| k.as_str() != "name") {
            collect_library_panel_ids(layout, &mut rest);
        }
    }
    collect_library_panel_ids(&json!(app.ui.transient_panel), &mut rest);
    let mut ids = rest;
    for id in app.ui.library_panels.iter().map(|p| p.id.as_str()).chain([app.ui.color_guide_limit.as_str()]) {
        add_library_id(id, &mut ids);
    }
    let mut hidden = vectorcraft_engine::cmd::swatchlib::concealed_library_ids(&app.session, ids.iter().cloned());
    // The other loaded library ids the session and the UI state hold.
    let s = &app.session;
    let loaded = s.swatch_libraries.infos().chain(s.style_libraries.infos()).chain(s.symbol_libraries.infos()).chain(s.brush_libraries.infos());
    let readable_ids = loaded
        .map(|info| info.id.clone())
        .chain(ids)
        .filter(|id| id.len() > "loaded/".len() && id.starts_with("loaded/") && !hidden.iter().any(|(h, _)| h == id))
        .collect();
    // The longest first, so that an id that begins another one does not replace part of it.
    hidden.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
    Hiding { hidden, readable: readable_ids, sent: Vec::new(), folders: Vec::new(), plug_in_params: false }
}

/// What a reply hides ([`hide_library_ids`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct Hiding {
    /// The ids of the loaded libraries the request may not read, longest first, each with the id
    /// shown instead ([`unreadable_library_ids`]).
    hidden: Vec<(String, String)>,
    /// The other loaded library ids the UI state and the session hold: an occurrence of a hidden id or
    /// path that begins one of them stays ([`begins_known_id`]).
    readable: std::collections::BTreeSet<String>,
    /// The paths outside the read roots that the request sent ([`sent_paths`]), each as a hidden
    /// library id with the id shown. They are matched after the hidden libraries.
    sent: Vec<(String, String)>,
    /// The recovery folders in use and those a failure message named: a reply hides each, and each folder on the way
    /// to one that it writes as a whole path ([`Hiding::hide`]).
    folders: Vec<String>,
    /// The request sets fields of a dialog whose fields are a plug-in's params ([`sets_plug_in_params`]).
    plug_in_params: bool,
}

impl Hiding {
    /// Hides in `reply` what this hides, and the paths outside the read root that `sent`, the request's params, holds.
    fn hide(&self, reply: &mut Value, sent: &Value) {
        if !holds_a_separator(reply) {
            return;
        }
        let mut given = Vec::new();
        written_paths(sent, ParamsPlace::top(None), false, &mut given);
        let kept = kept_written_paths(reply, &given);
        let mut paths = Vec::new();
        if self.plug_in_params {
            sent_paths(&without_own_fields(sent), &mut paths);
        } else {
            sent_paths(sent, &mut paths);
        }
        for folder in &self.folders {
            collect_sent_paths(&json!(folder), ParamsPlace::top(None), true, &mut paths);
            for on_the_way in std::path::Path::new(folder).ancestors().skip(1).map(|p| p.to_string_lossy()) {
                if !on_the_way.is_empty() && writes_whole_path(reply, &on_the_way) {
                    collect_sent_paths(&json!(on_the_way), ParamsPlace::top(None), true, &mut paths);
                }
            }
        }
        let mut hiding = self.clone();
        hiding.set_hidden(paths, cfg!(windows));
        hide_library_ids(reply, &hiding);
        restore_written_paths(reply, kept);
    }

    /// `error`, the failure of a reply sent after its request was handled, as that reply shows it with `sent` as the
    /// request's params. Without a read root in force it is `error` as it is.
    pub(crate) fn hide_error(&self, error: &str, sent: &Value) -> String {
        if vectorcraft_engine::file_access::current().is_none() {
            return error.to_owned();
        }
        let mut reply = json!({"ok": false, "error": error});
        self.hide(&mut reply, sent);
        reply["error"].as_str().map_or_else(|| error.to_owned(), str::to_owned)
    }

    /// Adds the hidden and readable ids of `other` that this one does not hold, and whether its request sets a
    /// plug-in's params.
    fn merge(&mut self, other: Hiding) {
        self.add_hidden(other.hidden);
        self.readable.extend(other.readable);
        self.plug_in_params |= other.plug_in_params;
    }

    /// Adds the hidden ids of `pairs` that this one does not hold, each with the id shown.
    fn add_hidden(&mut self, pairs: Vec<(String, String)>) {
        for pair in pairs {
            if !self.hidden.iter().any(|(id, _)| *id == pair.0) {
                self.hidden.push(pair);
            }
        }
        self.hidden.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
    }

    /// Adds the sent paths of `pairs`, each as a hidden id with the id shown. A hidden id this one holds
    /// for the same path (written with either separator when it is a Windows path
    /// ([`splits_at_backslash`]), relative or as the absolute path it reads as ([`absolute_form`]), and
    /// in any case of ASCII letters with `fold`) is shown as the sent path is.
    fn set_hidden(&mut self, pairs: Vec<(String, String)>, fold: bool) {
        let key = |id: &str| {
            let path = id.strip_prefix("loaded/").unwrap_or(id);
            let id = absolute_form(path).unwrap_or_else(|| path.to_string());
            let windows = splits_at_backslash(&id);
            let id = if windows { id.replace('\\', "/") } else { id };
            (windows, if fold { id.to_ascii_lowercase() } else { id })
        };
        let sent: Vec<(bool, String)> = pairs.iter().map(|(id, _)| key(id)).collect();
        for (id, shown) in &mut self.hidden {
            if let Some(at) = sent.iter().position(|k| *k == key(id)) {
                shown.clone_from(&pairs[at].1);
            }
        }
        for pair in pairs {
            if !self.sent.iter().any(|(id, _)| *id == pair.0) {
                self.sent.push(pair);
            }
        }
    }
}

/// The paths outside the read roots that `v`'s strings and keys name at any depth, written as paths
/// ([`unreadable_path_like`]) or held by a path param, a relative one too, each as a hidden library id
/// (`loaded/<path>`) with `loaded/<file name>` shown. A param is a path param as the command it is
/// for reads it ([`ParamsPlace`]: `engine.execute`'s `params`, a `command.batch` step's and a
/// recorded step's), and a dialog field's `value` as its `field` names it ([`path_member`]), so a web
/// link or an export's folder grouping is not one. A reply hides them as
/// it hides a hidden library's path, with that file name also for a hidden library shown as
/// `loaded/<file name> (2)`, so that it reads the same whether or not a library was loaded from one
/// of them.
fn sent_paths(v: &Value, out: &mut Vec<(String, String)>) {
    collect_sent_paths(v, ParamsPlace::top(None), false, out);
}

/// The place of member `key`, holding `v`, of an object at `place`, and whether it names a file or a folder
/// there ([`ParamsPlace::member`]). `field` is the object's `field` string: the `value` of a dialog field
/// (`{field, value}`, `ui.dialog.set`) is read as the param that field names. Where keys are names
/// ([`ParamsPlace::holds_names`]: external references in `xrefPaths`, a data set's variables), `field`
/// and `value` are names as any other key is. A URL names no file where one
/// is taken as well as a file ([`ParamsPlace::takes_web_link`]), the JavaScript Files dialog's `file` too.
/// A dialog field of [`DIALOG_PATHS`] and a folder preference's
/// ([`vectorcraft_engine::cmd::prefscmds::names_a_folder`]) name a file or a folder too.
fn path_member(place: ParamsPlace, field: Option<&str>, key: &str, v: &Value, carried: Option<ParamsPlace>) -> (ParamsPlace, bool) {
    let field = field.filter(|_| key == "value" && !place.holds_names());
    let (below, location) = place.member(field.unwrap_or(key), carried);
    let takes_link = place.takes_web_link(key) || field == Some("file");
    let link = takes_link && v.as_str().is_some_and(vectorcraft_engine::cmd::links::is_url);
    let folder_pref = |f: &str| v.as_str().is_some_and(|v| vectorcraft_engine::cmd::prefscmds::names_a_folder(f, v));
    let dialog_path = field.is_some_and(|f| DIALOG_PATHS.contains(&f) || folder_pref(f));
    (below, dialog_path || (location.is_some() && !link))
}

/// The dialog fields that name files or a folder and are no command's param: the cutter connection's file
/// or device, the folder searched for missing links or fonts, the files picked for them, an effect's
/// texture file and the Print dialog's PPD file.
const DIALOG_PATHS: [&str; 6] = ["chosen", "devicePath", "picks", "ppd.path", "searchFolder", "texturePath"];

/// Does a `ui.dialog.set` with `params` set the fields of a dialog whose fields are a plug-in's params: a plug-in's
/// own dialog, or the dialog of an effect without Load Texture… ([`crate::dialogs::effect_params::loads_texture`])?
fn sets_plug_in_params(app: &VectorcraftApp, params: &Value) -> bool {
    let effect = app.effect_dialogs.effect.as_ref().filter(|open| !crate::dialogs::effect_params::loads_texture(&open.cx.id));
    let own = [effect.map(|open| open.id), app.plugin_dialog.as_ref().map(|open| open.id())];
    if own == [None, None] {
        return false;
    }
    let dialog = params.get("dialog").filter(|d| !d.is_null()).cloned().unwrap_or_else(|| json!("top"));
    let target = app.dialogs().and_then(|d| d.with(|host| craft::automation::dialogs::dialog_id(host, &json!({ "dialog": dialog })).ok()));
    target.is_some_and(|id| own.contains(&Some(id)))
}

/// `sent`, a `ui.dialog.set` on a plug-in's params, without the names of the fields that hold a path only in the
/// app's own dialogs ([`DIALOG_PATHS`], a scratch disk preference): under such a name a plug-in's param holds any text. A
/// field with a path param's name keeps it, as `effect.apply` reads a plug-in effect's `path` as a path too.
fn without_own_fields(sent: &Value) -> Value {
    let mut sent = sent.clone();
    let unname = |set: &mut Value| {
        let own = |f: &str| DIALOG_PATHS.contains(&f) || vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS.contains(&f);
        let names_path = |f: &str| ParamsPlace::top(None).member(f, None).1.is_some();
        if set.get("field").and_then(Value::as_str).is_some_and(|f| own(f) && !names_path(f)) {
            set["field"] = Value::Null;
        }
    };
    unname(&mut sent);
    sent.get_mut("fields").and_then(Value::as_array_mut).into_iter().flatten().for_each(unname);
    sent
}

/// [`sent_paths`] on `v`, found at `place`, which a path param holds when `path_param` is set.
fn collect_sent_paths(v: &Value, place: ParamsPlace, path_param: bool, out: &mut Vec<(String, String)>) {
    fn add(s: &str, path_param: bool, out: &mut Vec<(String, String)>) {
        if !unreadable_path_like(s) && !(path_param && !readable_value(s)) {
            return;
        }
        // A URL that names another host as the path after its scheme (`//host/share/…`).
        let path = match file_url_path(s) {
            Some(Some(path)) => path,
            Some(None) => percent_decoded(&s[5..]),
            None => s.to_string(),
        };
        let name = vectorcraft_engine::cmd::swatchlib::concealed_file_name(&path);
        if name == path {
            return;
        }
        let pair = (format!("loaded/{path}"), format!("loaded/{name}"));
        if !out.contains(&pair) {
            out.push(pair);
        }
    }
    match v {
        Value::String(s) => add(s, path_param, out),
        Value::Array(items) => {
            let step = ParamsPlace::step(items);
            for (i, item) in items.iter().enumerate() {
                collect_sent_paths(item, place.item(i, step), path_param, out);
            }
        }
        Value::Object(fields) => {
            let carried = ParamsPlace::carried(fields);
            let field = fields.get("field").and_then(Value::as_str);
            for (key, item) in fields {
                add(key, false, out);
                let (below, names_file) = path_member(place, field, key, item, carried);
                collect_sent_paths(item, below, names_file, out);
            }
        }
        _ => {}
    }
}

/// Adds `id` to `ids` when it is a loaded library's id (`loaded/<path>`).
fn add_library_id(id: &str, ids: &mut std::collections::BTreeSet<String>) {
    if id.len() > "loaded/".len() && id.starts_with("loaded/") {
        ids.insert(id.to_string());
    }
}

/// Adds to `ids` the loaded library id of every library panel id (`library:<kind>:loaded/<path>`)
/// that `v` holds as a string or a key.
fn collect_library_panel_ids(v: &Value, ids: &mut std::collections::BTreeSet<String>) {
    let add = |s: &str, ids: &mut std::collections::BTreeSet<String>| {
        if let Some((_, id)) = s.strip_prefix(crate::panels::library_panel::PREFIX).and_then(|rest| rest.split_once(':')) {
            add_library_id(id, ids);
        }
    };
    match v {
        Value::String(s) => add(s, ids),
        Value::Array(items) => items.iter().for_each(|item| collect_library_panel_ids(item, ids)),
        Value::Object(fields) => {
            for (key, item) in fields {
                add(key, ids);
                collect_library_panel_ids(item, ids);
            }
        }
        _ => {}
    }
}

/// Writes each id of `ids` as the id the reply shows instead, and the path in it as the file name
/// shown, wherever `v` holds them, in every string and key: a library's id, its panel's id
/// (`library:swatches:loaded/<path>`), status text, a dialog, the command palette query, a script's
/// report and a recorded step. An occurrence that begins another loaded library's id stays
/// ([`begins_known_id`]): a readable library's id that begins with a hidden one keeps its path. On
/// Windows the ids and paths are matched in any case of ASCII letters.
fn hide_library_ids(v: &mut Value, hiding: &Hiding) {
    let pairs = hidden_text(hiding);
    if pairs.iter().all(Vec::is_empty) {
        return;
    }
    replace_in_value(v, &Rewrite { pairs, hiding, fold: cfg!(windows) });
}

/// The text [`hide_library_ids`] replaces, in two groups: the hidden libraries' text, then the text of
/// the paths the request sent ([`Hiding::sent`]), each longest first. For each id, that is the id with
/// the id shown, and the path in it with the file name shown, a Windows path ([`splits_at_backslash`])
/// written with either separator too, and as `{:?}` quotes it (each `\`, quote and control character
/// escaped). A relative path is also replaced as the absolute path the file access check reads it as,
/// against the working folder.
fn hidden_text(hiding: &Hiding) -> Vec<Vec<(String, String)>> {
    vec![text_pairs(&hiding.hidden), text_pairs(&hiding.sent)]
}

/// Is `path` a Windows path, whose parts a `\` separates as well as a `/`: any path on Windows, and
/// elsewhere one that starts with a drive (`C:`) or a `\`? Outside Windows, a `\` in any other path is
/// part of a name.
fn splits_at_backslash(path: &str) -> bool {
    cfg!(windows) || path.starts_with('\\') || matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}

/// The absolute path that `path`, a relative path (one that does not start with a separator, a drive
/// or `~`), reads as from the working folder, as the file access check reads it; `None` for any other
/// path.
fn absolute_form(path: &str) -> Option<String> {
    let relative = !path.starts_with(['/', '\\', '~']) && !matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    relative.then(|| std::path::absolute(path).ok()).flatten().map(|p| p.to_string_lossy().into_owned())
}

/// The text [`hidden_text`] replaces for the ids of `ids`, longest first.
fn text_pairs(ids: &[(String, String)]) -> Vec<(String, String)> {
    let quoted = |s: &str| {
        let q = format!("{s:?}");
        q[1..q.len() - 1].to_string()
    };
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (id, shown) in ids {
        let path = &id["loaded/".len()..];
        let name = shown.strip_prefix("loaded/").unwrap_or(shown);
        for path in std::iter::once(path.to_string()).chain(absolute_form(path)) {
            // A Windows path is also written with the other separator; outside Windows, a native
            // path's `\` is part of a name, so that path is written only as it is.
            let mut spellings = vec![path.clone()];
            if splits_at_backslash(&path) {
                spellings.extend([path.replace('\\', "/"), path.replace('/', "\\")].into_iter().filter(|p| splits_at_backslash(p)));
            }
            let debug: Vec<_> = spellings.iter().map(|p| (quoted(p), quoted(name))).collect();
            let plain = spellings.into_iter().map(|p| (p, name.to_string()));
            for (path, name) in plain.chain(debug) {
                for (from, to) in [(format!("loaded/{path}"), format!("loaded/{name}")), (path, name)] {
                    if !pairs.iter().any(|(f, _)| *f == from) {
                        pairs.push((from, to));
                    }
                }
            }
        }
    }
    pairs.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    pairs
}

/// What [`replace_in_value`] writes: the groups of text to replace ([`hidden_text`]), what the reply
/// hides, and whether to match in any case of ASCII letters.
struct Rewrite<'a> {
    pairs: Vec<Vec<(String, String)>>,
    hiding: &'a Hiding,
    fold: bool,
}

/// The keys of encoded file data in a reply. `thumbnail` holds the PNG of a library item in
/// `library.get` and of a page in `document.pdfInfo`.
const BASE64_FIELDS: [&str; 4] = ["dataBase64", "pngBase64", "thumbnailBase64", "thumbnail"];

/// Is `s` written in the base64 alphabet, padded to a multiple of 4?
fn is_base64(s: &str) -> bool {
    let body = s.trim_end_matches('=');
    s.len().is_multiple_of(4) && s.len() - body.len() <= 2 && body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Writes each `from` text of the rewrite's pairs as its `to` text in every string and key of `v`, as
/// [`replace_text`] does. Encoded file data, a base64 string under a key of [`BASE64_FIELDS`], stays
/// as it is. A rewritten key that reads the same as another key of its object takes ` (2)`, ` (3)`
/// and so on; a key that is not rewritten keeps its name.
fn replace_in_value(v: &mut Value, r: &Rewrite) {
    match v {
        Value::String(s) => {
            if let Some(replaced) = replace_text(s, r) {
                *s = replaced;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| replace_in_value(item, r)),
        Value::Object(fields) => {
            // The keys that stay are written first, so a rewritten key that reads as one of them, or
            // as another rewritten key, is the one numbered and no field is lost.
            let mut rewritten = Vec::new();
            for (key, mut item) in std::mem::take(fields) {
                if BASE64_FIELDS.contains(&key.as_str()) && item.as_str().is_some_and(is_base64) {
                    fields.insert(key, item);
                    continue;
                }
                replace_in_value(&mut item, r);
                match replace_text(&key, r) {
                    Some(written) => rewritten.push((written, item)),
                    None => {
                        fields.insert(key, item);
                    }
                }
            }
            for (written, item) in rewritten {
                let mut key = written.clone();
                let mut n = 2;
                while fields.contains_key(&key) {
                    key = format!("{written} ({n})");
                    n += 1;
                }
                fields.insert(key, item);
            }
        }
        _ => {}
    }
}

/// The byte offsets in `text` at which `needle` starts, not overlapping, in any case of ASCII letters
/// with `fold`.
fn occurrences(text: &str, needle: &str, fold: bool) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    if fold {
        let (text, needle) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
        text.match_indices(needle.as_str()).map(|(at, _)| at).collect()
    } else {
        text.match_indices(needle).map(|(at, _)| at).collect()
    }
}

/// `s` with the `from` texts of the rewrite's pairs written as their `to` texts, at each occurrence
/// that does not begin another loaded library's id ([`begins_known_id`]). A hidden id or path written
/// with `%XX` escapes (in a `file:` URL) is replaced too; the escapes around it stay. Every occurrence
/// is found in `s` as it was given, the hidden libraries' text before the sent paths' text, each group
/// longest `from` first, and one that overlaps an occurrence already found, or a loaded library's id
/// that one began, stays: a replacement's text is not searched again. With the rewrite's `fold`, the
/// ids and paths of a group as written are found first, so that two libraries whose paths differ only
/// in letter case keep their own ids, and then the ones written in another case. `None` when nothing
/// changed.
fn replace_text(s: &str, r: &Rewrite) -> Option<String> {
    let decoded = if has_percent_escape(s) { decoded_with_spans(s).filter(|(decoded, _)| decoded != s) } else { None };
    let mut found = Found { kept: readable_ids_in(s, None, r), ..Found::default() };
    if let Some((text, spans)) = &decoded {
        found.kept.extend(readable_ids_in(text, Some(spans.as_slice()), r));
    }
    for group in &r.pairs {
        for fold in [false, true].into_iter().take(if r.fold { 2 } else { 1 }) {
            for (from, to) in group {
                if let Some((text, spans)) = &decoded {
                    found.claim(text, Some(spans.as_slice()), from, to, fold, r);
                }
                found.claim(s, None, from, to, fold, r);
            }
        }
    }
    if found.cuts.is_empty() {
        return None;
    }
    let mut cuts = found.cuts;
    cuts.sort_unstable_by_key(|&(start, _, _)| start);
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    for (start, stop, to) in cuts {
        out.push_str(&s[copied..start]);
        out.push_str(to);
        copied = stop;
    }
    out.push_str(&s[copied..]);
    Some(out)
}

/// The spans of a text that [`replace_text`] replaces, each with its replacement, every span it has
/// taken (the ones it replaces and the loaded library ids it keeps), and the whole readable library ids
/// the text holds ([`readable_ids_in`]).
#[derive(Default)]
struct Found<'a> {
    cuts: Vec<(usize, usize, &'a str)>,
    taken: Vec<(usize, usize)>,
    kept: Vec<(usize, usize)>,
}

impl<'a> Found<'a> {
    /// Takes each occurrence of `from` in `text` that overlaps no span taken and lies inside no whole
    /// readable library id: as a span to write as `to`, or, where it begins a loaded library's id
    /// ([`begins_known_id`]), that id's span, kept. `spans` gives the range of the original text each
    /// byte of a decoded `text` was read from.
    fn claim(&mut self, text: &str, spans: Option<&[(usize, usize)]>, from: &str, to: &'a str, fold: bool, r: &Rewrite) {
        let span = |at: usize, end: usize| spans.map_or((at, end), |s| (s[at].0, s[end - 1].1));
        for at in occurrences(text, from, fold) {
            let end = at + from.len();
            let (start, stop) = span(at, end);
            let inside_readable = self.kept.iter().any(|&(a, b)| a <= start && stop <= b);
            if inside_readable || self.taken.iter().any(|&(a, b)| start < b && a < stop) || ends_a_longer_path(text, at, from) {
                continue;
            }
            match begins_known_id(text, at, end, r) {
                Some(len) => self.taken.push(span(at, at + len)),
                None => {
                    // A `file:` URL of the path is replaced whole, so no `file://<name>` is left that
                    // would name a host, unless part of its scheme was taken already.
                    let url = span(url_start(text, at, from), end).0;
                    let start = if self.taken.iter().any(|&(a, b)| url < b && a < stop) { start } else { url };
                    self.taken.push((start, stop));
                    self.cuts.push((start, stop, to));
                }
            }
        }
    }
}

/// Where a `file:` URL that holds `from`, an absolute path found at `at` in `text`, begins: `at` less
/// the `file:` before it, with `//` and a host (`localhost`, another host or none) between them, in any
/// case of its letters; before a drive, the host is followed by a `/` too, or the drive follows `file:` at once
/// (`file:C:/x`). `at` when no such URL holds it.
fn url_start(text: &str, at: usize, from: &str) -> usize {
    let drive = matches!(from.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    if !from.starts_with('/') && !drive {
        return at;
    }
    let Some(before) = text.get(..at) else { return at };
    let Some(scheme) = before.to_ascii_lowercase().rfind("file:") else { return at };
    let rest = &before[scheme + "file:".len()..];
    let host = |h: &str| h.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%'));
    let holds = if drive {
        rest.is_empty() || rest.strip_prefix("//").and_then(|r| r.strip_suffix('/')).is_some_and(host)
    } else {
        rest.is_empty() || rest.strip_prefix("//").is_some_and(host)
    };
    if holds { scheme } else { at }
}

/// `text` with its `%XX` escapes decoded, and for each byte of the decoded text the range of `text`
/// it was read from. A decoded byte that is not part of UTF-8 text is read as U+FFFD.
fn decoded_with_spans(text: &str) -> Option<(String, Vec<(usize, usize)>)> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut spans = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .filter(|h| bytes[i] == b'%' && h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                spans.push((i, i + 3));
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                spans.push((i, i + 1));
                i += 1;
            }
        }
    }
    let mut decoded = String::with_capacity(out.len());
    let mut decoded_spans = Vec::with_capacity(spans.len());
    let mut at = 0;
    for chunk in out.utf8_chunks() {
        decoded.push_str(chunk.valid());
        decoded_spans.extend_from_slice(spans.get(at..at + chunk.valid().len())?);
        at += chunk.valid().len();
        for _ in chunk.invalid() {
            decoded.push(char::REPLACEMENT_CHARACTER);
            let span = *spans.get(at)?;
            decoded_spans.extend([span; 3]);
            at += 1;
        }
    }
    Some((decoded, decoded_spans))
}

/// Does `text` hold a `%XX` escape, one that [`decoded_with_spans`] decodes? Only such an escape
/// changes the decoded text.
fn has_percent_escape(text: &str) -> bool {
    text.as_bytes().windows(3).any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
}

/// Is `from`, a relative path (one that does not start with a separator, a drive or `loaded/`), at
/// `text[at..]` the end of a longer path: after any `.` and `..` parts just before it, is it preceded by
/// a letter, a digit, `_`, `-`, `.`, `~` or a separator? `/work/data/icon.svg` and
/// `/work/./data/icon.svg` do not hold the path `data/icon.svg`; `./data/icon.svg` and
/// `../data/icon.svg` do.
fn ends_a_longer_path(text: &str, at: usize, from: &str) -> bool {
    let absolute =
        from.starts_with(['/', '\\']) || from.starts_with("loaded/") || matches!(from.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    let mut before = &text[..at];
    while let Some(head) = before.strip_suffix(['/', '\\']) {
        let Some(rest) = head.strip_suffix("..").or_else(|| head.strip_suffix('.')) else { break };
        before = rest;
        if !before.ends_with(['/', '\\']) {
            break;
        }
    }
    !absolute && before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '/' | '\\'))
}

/// Does text that follows a path continue it: a letter, a digit, `_` or a separator, after any `.`,
/// `-` or `~`? A space, punctuation, a quote, a sentence's final period and the end of the text end it.
fn continues_path(rest: &str) -> bool {
    rest.trim_start_matches(['.', '-', '~']).starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | '\\'))
}

/// Does the occurrence `text[at..end]` begin a longer loaded library id ([`Hiding::readable`]), written
/// with or without its `loaded/` and with no `.` or `..` part, that ends where the text stops
/// continuing a path ([`continues_path`])? The length of that id as written, when it does.
/// A readable library's id that begins with a hidden one stays, also with a space after the hidden
/// part; a hidden path followed by other path text (`<path>.bak`, `<path>/../x`) is still hidden.
fn begins_known_id(text: &str, at: usize, end: usize, r: &Rewrite) -> Option<usize> {
    let rest = &text[at..];
    let same = |a: &str, b: &str| if r.fold { a.eq_ignore_ascii_case(b) } else { a == b };
    let dotted = |id: &str| id.split(['/', '\\']).any(|part| part == "." || part == "..");
    let prefixed = rest.get(.."loaded/".len()).is_some_and(|head| same(head, "loaded/"));
    r.hiding.readable.iter().filter(|known| !dotted(known)).find_map(|known| {
        let id = if prefixed { known.as_str() } else { known.strip_prefix("loaded/").unwrap_or(known) };
        let begins = id.len() > end - at && rest.get(..id.len()).is_some_and(|head| same(head, id)) && !continues_path(&rest[id.len()..]);
        begins.then_some(id.len())
    })
}

/// The spans of `text` that hold a whole loaded library id ([`Hiding::readable`]), written with or
/// without its `loaded/` and with no `.` or `..` part: text that does not continue a path follows it
/// ([`continues_path`]), and it begins the text or follows a space, a quote, `,`, `;`, an opening
/// bracket or, written with its `loaded/`, `=`, unless a `file:` URL holds it ([`url_start`]). Any
/// other character before it, such as `+` or `@`, can be part of a longer path's name, and so can `=`
/// before a path. The URL must name no host or `localhost`
/// ([`in_local_file_url`]).
/// A hidden id or path found inside such a span stays, wherever it begins. `spans` gives the range of
/// the original text each byte of a decoded `text` was read from.
fn readable_ids_in(text: &str, spans: Option<&[(usize, usize)]>, r: &Rewrite) -> Vec<(usize, usize)> {
    let span = |at: usize, end: usize| spans.map_or((at, end), |s| (s[at].0, s[end - 1].1));
    let dotted = |id: &str| id.split(['/', '\\']).any(|part| part == "." || part == "..");
    let mut kept = Vec::new();
    for known in r.hiding.readable.iter().filter(|known| !dotted(known)) {
        let bare = known.strip_prefix("loaded/").filter(|bare| !bare.is_empty());
        for id in std::iter::once(known.as_str()).chain(bare) {
            let prefixed = id.starts_with("loaded/");
            for at in occurrences(text, id, r.fold) {
                let end = at + id.len();
                let after_delimiter = text[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | '[' | '{' | '<') || (prefixed && c == '='));
                if !continues_path(&text[end..]) && (after_delimiter || in_local_file_url(text, at, id)) {
                    kept.push(span(at, end));
                }
            }
        }
    }
    kept
}

/// Is `path`, an absolute path at `text[at..]`, held by a `file:` URL ([`url_start`]) that names no host
/// or `localhost`, in any case of its letters?
fn in_local_file_url(text: &str, at: usize, path: &str) -> bool {
    let url = url_start(text, at, path);
    let Some(between) = text.get(url + "file:".len()..at).filter(|_| url < at) else { return false };
    let host = between.strip_prefix("//").unwrap_or(between).trim_end_matches('/');
    host.is_empty() || host.eq_ignore_ascii_case("localhost")
}

/// Text that a person or a script wrote, by its key: a command palette query, a script's report and a
/// workspace's name. [`swap_library_ids`] leaves it as written.
const TEXT_FIELDS: [&str; 3] = ["palette_query", "scriptReport", "name"];

/// Writes each `from` id of `pairs` as its `to` id wherever `v` holds it as a whole id ([`swap_whole_ids`]),
/// in strings and keys, except in the [`TEXT_FIELDS`].
fn swap_library_ids(v: &mut Value, pairs: &[(&str, &str)]) {
    if pairs.is_empty() {
        return;
    }
    match v {
        Value::String(s) => {
            if let Some(swapped) = swap_whole_ids(s, pairs) {
                *s = swapped;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| swap_library_ids(item, pairs)),
        Value::Object(fields) => {
            for (key, mut item) in std::mem::take(fields) {
                if TEXT_FIELDS.contains(&key.as_str()) {
                    fields.insert(key, item);
                    continue;
                }
                swap_library_ids(&mut item, pairs);
                fields.insert(swap_whole_ids(&key, pairs).unwrap_or(key), item);
            }
        }
        _ => {}
    }
}

/// `s` with each `from` id of `pairs` written as its `to` id where it is a whole id: the whole string,
/// or a part that starts the string or follows a `:`, `"` or `` ` `` (a panel id, a quoted id) and ends
/// the string or a quote. An id that only begins or ends a longer one stays. `None` when nothing changed.
fn swap_whole_ids(s: &str, pairs: &[(&str, &str)]) -> Option<String> {
    let mut out: Option<String> = None;
    for (from, to) in pairs {
        let text = out.as_deref().unwrap_or(s);
        if !text.contains(from) {
            continue;
        }
        let mut next = String::with_capacity(text.len());
        let mut copied = 0;
        for (at, _) in text.match_indices(from) {
            let end = at + from.len();
            let starts = at == 0 || text[..at].ends_with([':', '"', '`']);
            let ends = end == text.len() || text[end..].starts_with(['"', '`']);
            if at >= copied && starts && ends {
                next.push_str(&text[copied..at]);
                next.push_str(to);
                copied = end;
            }
        }
        if copied > 0 {
            next.push_str(&text[copied..]);
            out = Some(next);
        }
    }
    out
}

/// Does `v` hold a string or a key that names a loaded library (`loaded/…`)?
fn names_a_loaded_library(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains("loaded/"),
        Value::Array(items) => items.iter().any(names_a_loaded_library),
        Value::Object(fields) => fields.iter().any(|(key, item)| key.contains("loaded/") || names_a_loaded_library(item)),
        _ => false,
    }
}

/// May the request being served read `path`? Under an automation read root (a control client's
/// request), `ui.inspect` leaves out a path outside the root, as `ui.menu.list` leaves out a recent
/// file or a listed script outside it. Another platform's absolute path
/// ([`vectorcraft_engine::file_access::written_elsewhere`]) is never readable under a read root.
fn readable(path: &str) -> bool {
    !vectorcraft_engine::file_access::written_elsewhere(path) && vectorcraft_engine::file_access::check_read(path).is_ok()
}

/// Is `s` a path the request may not read, written as an absolute path (either separator, with or
/// without a drive) or a `file:` URL ([`file_url_path`])? Under a read root, a `file:` URL that names
/// another host is never readable.
fn unreadable_absolute(s: &str) -> bool {
    match file_url_path(s) {
        Some(path) => !readable_url_path(path),
        None => {
            let absolute = s.starts_with(['/', '\\']) || matches!(s.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
            absolute && !readable(s)
        }
    }
}

/// Is `s` written as a path that the request may not read: an absolute path or a `file:` URL
/// ([`unreadable_absolute`]), as written or with surrounding whitespace trimmed, `~` or a path under
/// it, or a path that starts with `.` or `..` and a separator? It is checked as the file access check
/// reads it, relative to the working folder. Other text with a separator (`a/b`) stays.
fn unreadable_path_like(s: &str) -> bool {
    if unreadable_absolute(s) || unreadable_absolute(s.trim()) {
        return true;
    }
    let t = s.trim_start();
    let relative = t.trim_end() == "~" || ["~/", "~\\", "./", ".\\", "../", "..\\"].iter().any(|p| t.starts_with(p));
    relative && !readable_value(s)
}

/// May the request read the path `s` names, a path or a `file:` URL ([`file_url_path`])?
fn readable_value(s: &str) -> bool {
    match file_url_path(s) {
        Some(path) => readable_url_path(path),
        None => readable(s),
    }
}

/// May the request read the local path a `file:` URL names ([`file_url_path`])? A URL that names
/// another host may be read only without a read root in force.
fn readable_url_path(path: Option<String>) -> bool {
    match path {
        Some(path) => readable(&path),
        None => vectorcraft_engine::file_access::current().is_none(),
    }
}

/// The local path that `s` names when it is a `file:` URL, with the scheme in any case and its `%XX`
/// escapes decoded: `Some(None)` for a URL that names another host (`file://host/share`).
/// `file:///C:/x` names `C:/x`.
fn file_url_path(s: &str) -> Option<Option<String>> {
    let rest = s.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("file:")).map(|_| &s[5..])?;
    let Some(rest) = rest.strip_prefix("//") else { return Some(Some(percent_decoded(rest))) };
    let rest = if rest.get(..9).is_some_and(|host| host.eq_ignore_ascii_case("localhost")) { &rest[9..] } else { rest };
    if !rest.starts_with('/') {
        return Some(None);
    }
    let path = match rest.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &rest[1..],
        _ => rest,
    };
    Some(Some(percent_decoded(path)))
}

/// `s` with `%XX` escapes decoded, as the SVG importer decodes an href.
fn percent_decoded(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = tail
            .get(..2)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b == b'%' => {
                out.push(v);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The command and params of each step of each action of action set `set` (`ui.action_sets`).
fn steps_mut(set: &mut Value) -> impl Iterator<Item = (String, &mut serde_json::Map<String, Value>)> {
    let actions = set.get_mut("actions").and_then(Value::as_array_mut).into_iter().flatten();
    let steps = actions.filter_map(|action| action.get_mut("steps").and_then(Value::as_array_mut)).flatten();
    steps.filter_map(|step| {
        let command = step.get(0).and_then(Value::as_str).unwrap_or_default().to_string();
        step.get_mut(1).and_then(Value::as_object_mut).map(|params| (command, params))
    })
}

/// Takes out of the params of a recorded step running `command` the paths the request may not read:
/// the folder preferences' values [`leave_out_unreadable_pref_steps`] takes out, and what
/// [`leave_out_unreadable_params`] takes out, each in one pass over the params.
pub(crate) fn leave_out_unreadable_step(command: &str, params: &mut serde_json::Map<String, Value>) {
    leave_out_unreadable_pref_steps(command, params);
    leave_out_unreadable_params(params, ParamsPlace::of(command));
}

/// Takes out of the params of a step running `command` the folder preferences' values the request
/// may not read ([`shows_folder`]): in a `prefs.set` step, given as `{key, value}` or in `values`; in
/// a `command.batch` step, the same in each of its commands, at any depth.
fn leave_out_unreadable_pref_steps(command: &str, params: &mut serde_json::Map<String, Value>) {
    match command {
        "prefs.set" => {
            if let Some(Value::Object(values)) = params.get_mut("values") {
                leave_out_unreadable_folders(values);
            }
            if let (Some(key), Some(value)) = (params.get("key").and_then(Value::as_str), params.get("value").and_then(Value::as_str))
                && !shows_folder(key, value)
            {
                params.remove("value");
            }
        }
        "command.batch" => {
            for step in params.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                let command = step.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
                if let Some(Value::Object(params)) = step.get_mut("params") {
                    leave_out_unreadable_pref_steps(&command, params);
                }
            }
        }
        _ => {}
    }
}

/// Takes out of a recorded step's params at `place`, at any depth (the commands of a `command.batch`
/// step), the paths the request may not read: the value of a path param as the command reads it
/// ([`ParamsPlace`]: `path`, `file`, `diffPath`, `destinationFolder` and the like, but not a key that
/// names part of the document in that command), a dialog field's `value` as its `field` names it
/// ([`path_member`]), each path of a list under such a param, and under any other param, as a key too,
/// a string written as a path ([`unreadable_path_like`]). A web link where one is taken, a choice or a
/// switch whose name ends like a path param's (`alignToPath`, `linksFolder`) stays, and so does an empty
/// or blank value, which names no path.
fn leave_out_unreadable_params(params: &mut serde_json::Map<String, Value>, place: ParamsPlace) {
    let shown = |p: &str| p.trim().is_empty() || readable_value(p);
    let carried = ParamsPlace::carried(params);
    let field = params.get("field").and_then(Value::as_str).map(str::to_owned);
    params.retain(|key, v| {
        !unreadable_path_like(key)
            && match v.as_str() {
                Some(p) => !unreadable_path_like(p) && !(path_member(place, field.as_deref(), key, v, carried).1 && !shown(p)),
                None => true,
            }
    });
    let carried = ParamsPlace::carried(params);
    for (key, v) in params.iter_mut() {
        let (below, names_file) = path_member(place, field.as_deref(), key, v, carried);
        if let Value::Array(paths) = v
            && names_file
        {
            paths.retain(|p| p.as_str().is_none_or(shown));
        }
        leave_out_unreadable_values(v, below);
    }
}

/// [`leave_out_unreadable_params`] on each object `v`, found at `place`, holds, and a string written
/// as a path that the request may not read ([`unreadable_path_like`]) taken out of each list.
fn leave_out_unreadable_values(v: &mut Value, place: ParamsPlace) {
    match v {
        Value::Object(fields) => leave_out_unreadable_params(fields, place),
        Value::Array(items) => {
            items.retain(|item| !item.as_str().is_some_and(unreadable_path_like));
            let step = ParamsPlace::step(items);
            for (i, item) in items.iter_mut().enumerate() {
                leave_out_unreadable_values(item, place.item(i, step));
            }
        }
        _ => {}
    }
}

/// Takes out of `ui.inspect`'s copy of the UI state the paths the request may not read: recent files
/// and their cached resolved path strings, a library panel's file, folder preferences (saved and in
/// an open Preferences dialog), the page background images of Save for Web's settings and presets, and
/// paths in recorded action steps. The filter edits only the copy.
fn leave_out_unreadable_paths(ui: &mut serde_json::Map<String, Value>) {
    if let Some(Value::Array(files)) = ui.get_mut("recent_files") {
        files.retain(|f| f.as_str().is_some_and(readable));
    }
    if let Some(Value::Object(keys)) = ui.get_mut("recent_keys") {
        keys.retain(|entry, resolved| readable(entry) && resolved.as_str().is_some_and(readable));
    }
    if let Some(Value::Array(panels)) = ui.get_mut("library_panels") {
        for panel in panels.iter_mut().filter_map(Value::as_object_mut) {
            if panel.get("path").and_then(Value::as_str).is_some_and(|p| !readable(p)) {
                panel.remove("path");
            }
        }
    }
    for (command, params) in ui.get_mut("action_sets").and_then(Value::as_array_mut).into_iter().flatten().flat_map(steps_mut) {
        leave_out_unreadable_step(&command, params);
    }
    if let Some(Value::Object(prefs)) = ui.get_mut("engine_prefs") {
        leave_out_unreadable_folders(prefs);
        vectorcraft_engine::cmd::webexport::leave_out_hidden_backgrounds(prefs);
    }
    if let Some(Value::Object(dialog)) = ui.get_mut("dialog")
        && dialog.get("kind").and_then(Value::as_str) == Some("preferences")
        && let Some(Value::Object(fields)) = dialog.get_mut("fields")
    {
        leave_out_unreadable_folders(fields);
    }
}

/// Takes out of `prefs` the folder preferences
/// ([`vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS`]) the request may not read ([`shows_folder`]), and
/// the records of who chose a folder ([`vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS`]) for every request.
fn leave_out_unreadable_folders(prefs: &mut serde_json::Map<String, Value>) {
    for key in vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS {
        prefs.remove(key);
    }
    for key in vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS {
        if prefs.get(key).and_then(Value::as_str).is_some_and(|written| !shows_folder(key, written)) {
            prefs.remove(key);
        }
    }
}

/// May the request see `written` as the value of preference `key`? Yes unless it names a folder
/// ([`vectorcraft_engine::cmd::prefscmds::names_a_folder`]: an empty value and a scratch disk choice
/// do not) that the request may not read as written, or trimmed as the app uses it, also as a `file:`
/// URL ([`readable_value`]).
fn shows_folder(key: &str, written: &str) -> bool {
    !vectorcraft_engine::cmd::prefscmds::names_a_folder(key, written) || (readable(written) && readable_value(written.trim()))
}

/// An optional number param of a control request as `f32`, `default` when it is omitted or null.
fn coord(p: &Value, key: &str, default: f32) -> Result<f32, String> {
    crate::menus::opt_number(p, key).map(|n| n.map_or(default, |n| n as f32))
}

/// The OS window a `ui.screenshot` captures, from its `viewport` param: `"main"` (also when omitted) for the
/// main window, `"preferences"` for the Preferences window, or the id of a panel in a floating window for that window
/// (as `ui.docking` lists them). An open window awaiting its first pass returns `None` so the control drain can
/// defer the request. Floating windows also wait for changes to screen mode or panel visibility to reach the shell.
/// A window that is not open or is hidden by the shell is an error.
pub(crate) fn screenshot_viewport(app: &VectorcraftApp, p: &Value) -> Result<Option<egui::ViewportId>, String> {
    let name = match p.get("viewport") {
        None => return Ok(Some(egui::ViewportId::ROOT)),
        Some(v) => v.as_str().ok_or("`viewport` must be a string")?,
    };
    // A confined caller uses the library panel id shown by `ui.docking`. Resolve it here so
    // preflight and dispatch select the same window, including before its first draw.
    let hidden = if name.contains("loaded/") && vectorcraft_engine::file_access::current().is_some() {
        unreadable_library_ids(app)
    } else {
        Hiding::default()
    };
    let shown: Vec<_> = hidden.hidden.iter().map(|(id, shown)| (shown.as_str(), id.as_str())).collect();
    let resolved = swap_whole_ids(name, &shown);
    let name = resolved.as_deref().unwrap_or(name);
    match name {
        "main" => Ok(Some(egui::ViewportId::ROOT)),
        "preferences" if crate::prefs_dialog::is_open(app) => Ok(crate::prefs_dialog::viewport(app)),
        panel if crate::panel_docking::floating_window(crate::panel_docking::layout_of(&app.ui), panel).is_some() => {
            match crate::panel_docking::floating_window_shown(app, panel) {
                None => return Ok(None),
                Some(false) => return Err(format!("`viewport`: the `{name}` window is hidden")),
                Some(true) => {}
            }
            if app.ui_ctx.as_ref().is_some_and(|ctx| {
                let host = craft::ui::runtime::windows::WindowHost::of(ctx);
                !host.opens_windows() || !host.positions_reported()
            }) {
                return Err(format!("`viewport`: the `{name}` panel has no separate window on this platform"));
            }
            Ok(crate::panel_docking::window_viewport(app, panel))
        }
        _ => Err(format!("`viewport`: no `{name}` window is open")),
    }
}

/// A pointer packet's `mods`: none when omitted or null, else an object of booleans.
fn packet_mods(value: Option<&Value>) -> Result<Option<Mods>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(m) if !m.is_object() => Err("`mods` must be an object of true or false values".to_string()),
        Some(m) => serde_json::from_value(m.clone()).map(Some).map_err(|e| format!("`mods` must be an object of true or false values: {e}")),
    }
}

/// The params that name a library or a library panel, at any depth of a request (`ui.set {panel}`,
/// `engine.execute {params: {panel}}`, `ui.libraryPanel {panel, library}`), with the docking
/// commands' destinations (`window.panel.move {anchor, before}`, `ui.dock {target}`,
/// `window.panel.float {onto, above, below}`) and a list of panels. Only a whole id is translated
/// ([`swap_whole_ids`]), so other text in these params stays. A screenshot's `viewport` is resolved
/// by [`screenshot_viewport`], shared with the control queue's preflight.
const LIBRARY_PARAMS: [&str; 9] = ["panel", "library", "anchor", "target", "before", "onto", "above", "below", "panels"];

/// The param of `window.panel.layout` that holds a serialized docking action: each panel id in it is
/// translated.
const DOCKING_ACTION: &str = "action";

/// Runs a control request. A library loaded from outside the read root keeps the id `ui.inspect`
/// shows for it ([`unreadable_library_ids`]) both ways: a request may name it or its panel by that id
/// in a [`LIBRARY_PARAMS`] param, and the reply shows that id. Under a read root, the reply shows each
/// such library's id and path as `ui.inspect` does ([`hide_library_ids`]) in every string and key,
/// errors included, an error from a panic too: the libraries hidden before it ran and after it. The
/// reply also shows each path outside the read root that the request sent by its file name, whether it
/// succeeded or failed ([`sent_paths`]), except where a `path` or `files` entry of its result names the
/// file the request wrote inside the write roots, as the request gave it. A reply with no `/`, `\` or `%` in it is not searched, since every hidden path
/// holds a separator, written or escaped. A screenshot's reply is hidden when it is sent
/// ([`Hiding::hide_error`]), and so is a confirm's reply held on a dialog's OK ([`HeldConfirm::forward`]); a `ui.pointer` reply sent after the tool's edit holds no library id
/// or path.
pub fn handle(app: &mut VectorcraftApp, ctx: &egui::Context, req: &ControlRequest) -> Reply {
    app.held_set = None;
    app.held_before = Hiding::default();
    // Before the request and after it: neither it nor the window's next edit can hide a change by undoing it.
    crate::dialogs::save_pdf::observe(app);
    let reply = handle_observed(app, ctx, req);
    crate::dialogs::save_pdf::observe(app);
    reply
}

/// [`handle`] between its two looks at the open Save PDF dialog.
fn handle_observed(app: &mut VectorcraftApp, ctx: &egui::Context, req: &ControlRequest) -> Reply {
    let method = req.method.as_str();
    if vectorcraft_engine::file_access::current().is_none() {
        return dispatch(app, ctx, method, &req.params);
    }
    // Pointer, key and text input does not load, close or rename a library: the libraries hidden after
    // it ran are the ones hidden before, so frequent input does not read the UI state twice.
    let mut before = if INPUT_METHODS.contains(&method) { Hiding::default() } else { unreadable_library_ids(app) };
    // Read before the request runs: its `action` may close the dialog it sets.
    before.plug_in_params = method == "ui.dialog.set" && sets_plug_in_params(app, &req.params);
    let shown: Vec<_> = before.hidden.iter().map(|(id, shown)| (shown.as_str(), id.as_str())).collect();
    let mut params = req.params.clone();
    let swapped = !shown.is_empty() && names_a_loaded_library(&req.params) && swap_library_params(&mut params, &shown);
    let sent = if swapped { &params } else { &req.params };
    let reply = match vectorcraft_engine::guard::catch_panic(|| dispatch(app, ctx, method, sent)) {
        Ok(reply) => reply,
        Err(msg) => {
            app.session.set_replaying(false);
            panicked(&msg)
        }
    };
    let mut reply = match reply {
        Reply::Done(reply) => reply,
        held @ Reply::AfterHeldOk { .. } => {
            app.held_before = before;
            return held;
        }
        other => return other,
    };
    // `agent.folders` names the request's own roots, which it may use whole.
    if method != "agent.folders" {
        hide_in_reply(app, &mut reply, &req.params, before);
    }
    Reply::Done(reply)
}

/// A `ui.dialog.confirm`, or a `ui.dialog.set` with `action: "confirm"`, whose reply waits for the app's answer to
/// the dialog's held OK ([`Reply::AfterHeldOk`]). The control channel sends that answer to `answer`, and
/// [`Self::forward`] sends it on as the request's reply.
pub(crate) struct HeldConfirm {
    /// The open instance whose confirmation came from the control channel.
    target: (DialogId, u64),
    /// Where the control channel sends the answer.
    answer: std::sync::mpsc::Receiver<Value>,
    /// Where the request's reply goes.
    reply: std::sync::mpsc::Sender<Value>,
    /// The request's params: the reply hides the paths outside the read root that they hold.
    params: Value,
    /// The dialog that a set with an `action` set, which the reply shows as `dialog`.
    dialog: Option<Value>,
    /// The libraries hidden before the request ran ([`handle`]): the reply hides them too.
    before: Hiding,
}

impl HeldConfirm {
    /// Holds the reply of `req`: the control channel answers the returned confirm in its place. `dialog` is the
    /// dialog `req` set, for a set with an `action`, and `before` the libraries hidden before `req` ran.
    pub(crate) fn hold(req: &mut ControlRequest, target: (DialogId, u64), dialog: Option<Value>, before: Hiding) -> Self {
        let (to_confirm, answer) = std::sync::mpsc::channel();
        let reply = std::mem::replace(&mut req.reply, to_confirm);
        Self { target, answer, reply, params: req.params.clone(), dialog, before }
    }

    pub(crate) fn confirms(&self, target: (DialogId, u64)) -> bool {
        self.target == target
    }

    /// Sends the control channel's answer on as the request's reply: inside `{dialog, result}` for a set with an
    /// `action`, and under a read root with the libraries hidden before the request ran and what `hiding` returns
    /// hidden, as [`handle`] hides a reply it sends at once. `hiding` is called only for an answer sent under a read
    /// root that holds a `/`, `\` or `%`. True while the answer has not come.
    pub(crate) fn forward<'a>(&self, hiding: impl FnOnce() -> &'a Hiding) -> bool {
        let answer = match self.answer.try_recv() {
            Ok(answer) => answer,
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
        };
        let mut reply = match &self.dialog {
            Some(dialog) => answered_set(dialog.clone(), answer),
            None => answer,
        };
        if vectorcraft_engine::file_access::current().is_some() && holds_a_separator(&reply) {
            let mut hiding = hiding().clone();
            hiding.merge(self.before.clone());
            hiding.hide(&mut reply, &self.params);
        }
        let _ = self.reply.send(reply);
        false
    }
}

/// Hides in `reply` the libraries hidden now and in `before`, and the paths outside the read root that
/// `sent`, the request's params, holds ([`handle`]), and the recovery folders outside the read root
/// that are in use or that a failure message named, with each folder on the way to one that the reply
/// writes as a whole path ([`writes_whole_path`]): a failure names a file or a missing folder there.
/// The `path`, `errorLogPath` and `files` entries of the reply's
/// `result`, at any depth, that name a file the request gave inside the write roots, the file it
/// wrote, stay as given ([`written_paths`]).
fn hide_in_reply(app: &VectorcraftApp, reply: &mut Value, sent: &Value, before: Hiding) {
    if !holds_a_separator(reply) {
        return;
    }
    let mut hiding = deferred_hiding(app);
    hiding.merge(before);
    hiding.hide(reply, sent);
}

/// What a reply hides as the app holds it now: the libraries hidden now and the recovery folders. A reply sent after
/// its request was handled (a screenshot's) is hidden with it ([`Hiding::hide_error`]).
pub(crate) fn deferred_hiding(app: &VectorcraftApp) -> Hiding {
    let mut hiding = unreadable_library_ids(app);
    // The status text of a recovery copy that failed names the recovery folder it went to, or the
    // first folder on the way to it that is a file or is missing.
    let current = vectorcraft_engine::cmd::recovery::folder(&app.session).map(|(f, _)| f);
    hiding.folders = app.recovery.named.iter().cloned().chain(current).collect();
    hiding
}

/// Does `v` write `path` in a string or a key at any depth with no path text before it (a letter, a
/// digit, `_`, `-`, `.`, `~` or a separator) or after it ([`continues_path`]), a Windows path
/// ([`splits_at_backslash`]) with either separator and in any case of ASCII letters too? Only the text
/// is compared: nothing on disk is looked up.
fn writes_whole_path(v: &Value, path: &str) -> bool {
    let windows = splits_at_backslash(path);
    let path_before =
        |before: &str| before.chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '/' | '\\'));
    let whole = |s: &str| {
        let spellings = if windows { vec![path.replace('\\', "/"), path.replace('/', "\\")] } else { vec![path.to_string()] };
        spellings.iter().any(|p| occurrences(s, p, windows).into_iter().any(|at| !path_before(&s[..at]) && !continues_path(&s[at + p.len()..])))
    };
    match v {
        Value::String(s) => whole(s),
        Value::Array(items) => items.iter().any(|item| writes_whole_path(item, path)),
        Value::Object(fields) => fields.iter().any(|(key, item)| whole(key) || writes_whole_path(item, path)),
        _ => false,
    }
}

/// The strings that `v`'s path params hold at any depth, as the command they are for reads them
/// ([`ParamsPlace`]), that name a file inside the write roots; `v`, found at `place`, is a path
/// param's value when `path_param` is set. The files `xrefPaths` gives are only read
/// ([`ParamsPlace::holds_named_files`]), and a dialog field's name does not tell whether its dialog reads
/// or writes the file its `value` names, so both are left out.
fn written_paths(v: &Value, place: ParamsPlace, path_param: bool, out: &mut Vec<String>) {
    use vectorcraft_engine::file_access::{Access, current};
    match v {
        Value::String(s) if path_param && !s.is_empty() && current().is_some_and(|r| r.check(s, Access::Write).is_ok()) => out.push(s.clone()),
        Value::Array(items) => {
            let step = ParamsPlace::step(items);
            for (i, item) in items.iter().enumerate() {
                written_paths(item, place.item(i, step), path_param, out);
            }
        }
        Value::Object(fields) => {
            let carried = ParamsPlace::carried(fields);
            for (key, item) in fields {
                let dialog_value = key == "value" && fields.get("field").is_some_and(Value::is_string);
                let (below, location) = place.member(key, carried);
                if !dialog_value && !below.holds_named_files() {
                    written_paths(item, below, location.is_some(), out);
                }
            }
        }
        _ => {}
    }
}

/// The entries under `reply`'s `result`, at any depth (a `command.batch` step's result too), that a
/// `path` or `errorLogPath` key or a `files` list holds and that are one of `given`, or a relative one made absolute:
/// each entry's JSON pointer and the path as given.
fn kept_written_paths(reply: &Value, given: &[String]) -> Vec<(String, String)> {
    let mut kept = Vec::new();
    if !given.is_empty() {
        kept_under(&reply["result"], "/result", given, &mut kept);
    }
    kept
}

/// Whether `text` is `given`, a path a request holds, as it is or made absolute.
fn names_given(text: &str, given: &str) -> bool {
    text == given || std::path::absolute(given).is_ok_and(|path| path.to_string_lossy() == text)
}

/// [`kept_written_paths`] for `v`, found at the JSON pointer `at`.
fn kept_under(v: &Value, at: &str, given: &[String], out: &mut Vec<(String, String)>) {
    let is_given = |v: &Value| {
        let s = v.as_str()?;
        given.iter().find(|g| *g == s).or_else(|| given.iter().find(|g| names_given(s, g))).cloned()
    };
    match v {
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                kept_under(item, &format!("{at}/{i}"), given, out);
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                let here = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                match (key.as_str(), is_given(item), item.as_array()) {
                    ("path" | "errorLogPath", Some(path), _) => out.push((here, path)),
                    ("files", _, Some(rows)) => {
                        for (i, row) in rows.iter().enumerate() {
                            match is_given(row) {
                                Some(path) => out.push((format!("{here}/{i}"), path)),
                                None => kept_under(row, &format!("{here}/{i}"), given, out),
                            }
                        }
                    }
                    _ => kept_under(item, &here, given, out),
                }
            }
        }
        _ => {}
    }
}

/// Writes back in `reply` the entries [`kept_written_paths`] took from it that hiding changed.
fn restore_written_paths(reply: &mut Value, kept: Vec<(String, String)>) {
    for (at, path) in kept {
        if let Some(slot) = reply.pointer_mut(&at)
            && !slot.as_str().is_some_and(|text| names_given(text, &path))
        {
            *slot = json!(path);
        }
    }
}

/// The control methods that send synthetic input.
const INPUT_METHODS: [&str; 11] =
    ["ui.pointer", "ui.click", "ui.drag", "ui.move", "ui.wheel", "ui.key", "ui.text", "ui.type", "ui.release", "ui.ime", "ui.capsLock"];

/// Does a string or a key of `v`, at any depth, hold a `/`, a `\` or a `%`?
fn holds_a_separator(v: &Value) -> bool {
    let has = |s: &str| s.contains(['/', '\\', '%']);
    match v {
        Value::String(s) => has(s),
        Value::Array(items) => items.iter().any(holds_a_separator),
        Value::Object(fields) => fields.iter().any(|(key, item)| has(key) || holds_a_separator(item)),
        _ => false,
    }
}

/// Writes each `from` id of `pairs` in the [`LIBRARY_PARAMS`] params of `params`, at any depth, as its
/// `to` id → whether one was.
fn swap_library_params(params: &mut Value, pairs: &[(&str, &str)]) -> bool {
    match params {
        Value::Array(items) => items.iter_mut().fold(false, |swapped, item| swap_library_params(item, pairs) | swapped),
        Value::Object(fields) => fields.iter_mut().fold(false, |swapped, (key, item)| {
            let this = match item {
                Value::String(s) if LIBRARY_PARAMS.contains(&key.as_str()) => swap_whole_ids(s, pairs).map(|to| *s = to).is_some(),
                Value::Array(items) if LIBRARY_PARAMS.contains(&key.as_str()) => items.iter_mut().fold(false, |swapped, item| {
                    let this = item.as_str().and_then(|s| swap_whole_ids(s, pairs)).map(|to| *item = Value::String(to)).is_some();
                    this | swapped
                }),
                Value::Object(_) if key == DOCKING_ACTION => {
                    let before = item.clone();
                    swap_library_ids(item, pairs);
                    *item != before
                }
                _ => swap_library_params(item, pairs),
            };
            this | swapped
        }),
        _ => false,
    }
}

/// Adds to `ids` the loaded library ids that the [`LIBRARY_PARAMS`] params of `v` name, at any depth:
/// a library's id or its panel's id.
fn collect_library_params(v: &Value, ids: &mut std::collections::BTreeSet<String>) {
    match v {
        Value::Array(items) => items.iter().for_each(|item| collect_library_params(item, ids)),
        Value::Object(fields) => {
            for (key, item) in fields {
                if !LIBRARY_PARAMS.contains(&key.as_str()) {
                    collect_library_params(item, ids);
                    continue;
                }
                for s in item.as_str().into_iter().chain(item.as_array().into_iter().flatten().filter_map(Value::as_str)) {
                    add_library_id(s, ids);
                    collect_library_panel_ids(&json!(s), ids);
                }
            }
        }
        _ => {}
    }
}

/// What `ui.menu.invoke` of command `id` does as its menu item does, unlike `engine.execute`; `None` when it runs the
/// command as `engine.execute` does.
fn invoke_as_menu(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Reply> {
    // A plug-in command's menu item with parameters opens its dialog, as a click on it does.
    if vectorcraft_engine::cmd::plugin::is_command_id(id) {
        if app.session.plugins_loading() {
            app.session.finish_plugin_loads();
        }
        if let Some(opened) = crate::dialogs::plugin::try_open_command(app, id, params) {
            return Some(wrap(opened.map(|()| Value::Null)));
        }
    }
    // A set of construction guide angles is refused while its row is dimmed. Other commands with params run as they are.
    if !params.as_object().is_some_and(serde_json::Map::is_empty) {
        return crate::menus::smart_guides::off_reason(&app.session.prefs, id).map(err);
    }
    // View › Snapping › Pixel Snapping Options… and Snap to Glyph Options… open their dialogs, after an edit the tool is
    // still computing.
    if let Some(open) = crate::menus::snapping_options_opener(id) {
        crate::unsaved::finish_tool_edit(app);
        return Some(wrap(open(app).map(|()| Value::Null)));
    }
    // Paste and Paste Without Formatting with no params type the clipboard's text in a drawing tool's open value box, and
    // Select All, Copy and Cut act on its value, as the menu items do; with params, and from `engine.execute`, they act
    // on the document.
    if let Some(edited) = crate::canvas::value_box::menu_edit(app, ctx, id) {
        return Some(edited.map_or_else(err, |()| ok(json!({"handledBy": "valueBox"}))));
    }
    crate::canvas::value_box::menu_paste(app, ctx, id).map(|typed| typed.map_or_else(err, |()| ok(json!({"handledBy": "valueBox"}))))
}

/// The control a `ui.find` request asks for. A control of the Generate Image panel is answered as no control.
fn find_control(app: &VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Reply {
    #[cfg(target_arch = "wasm32")]
    let _ = app;
    match craft::automation::access::access_method(method, p, &WindowHost::of(ctx), egui::ViewportId::ROOT) {
        #[cfg(not(target_arch = "wasm32"))]
        Some(Ok(found)) if crate::artcraft_generate::hides(app, ctx, p, &found) => err(craft::automation::access::NO_CONTROL),
        Some(r) => wrap(r),
        None => err(format!("unknown method `{method}`")),
    }
}

fn dispatch(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Reply {
    #[cfg(not(target_arch = "wasm32"))]
    if (method == "ui.find" || INPUT_METHODS.contains(&method))
        && let Some(answer) = without_library(app, ctx, method, p)
    {
        return answer;
    }
    dispatch_known(app, ctx, method, p)
}

/// What a request for a control of the ArtCraft Library panel asks for instead: a name, or the number of an id, that no
/// control has.
#[cfg(not(target_arch = "wasm32"))]
const NO_SUCH_CONTROL: &str = "no-such-control-7d1f0c52";
#[cfg(not(target_arch = "wasm32"))]
const NO_SUCH_ID: u64 = 7_310_552_904_416_623_981;

/// The answer to a request whose control matches one of the ArtCraft Library panel, as if the panel's were not there. A
/// control outside the panel is reached. For no control, the request runs with [`NO_SUCH_CONTROL`] or [`NO_SUCH_ID`] in
/// place of the one it names, so that it gets the error of that. `None` when no control of the panel matches.
#[cfg(not(target_arch = "wasm32"))]
fn without_library(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Option<Reply> {
    use crate::artcraft_account::Reach;
    let nested = method != "ui.find" && p.get("control").is_some_and(Value::is_object);
    let target = if nested { &p["control"] } else { p };
    let mut request = p.clone();
    match crate::artcraft_account::library_reach(app, ctx, target, method == "ui.click")? {
        Reach::Refused(error) => return Some(err(error)),
        Reach::Outside(outside) if nested => request["control"] = outside,
        Reach::Outside(outside) => request = outside,
        Reach::Missing => {
            let asked = name_no_control(if nested { &mut request["control"] } else { &mut request });
            return Some(naming_again(dispatch_known(app, ctx, method, &request), &asked));
        }
    }
    Some(dispatch_known(app, ctx, method, &request))
}

/// Puts [`NO_SUCH_CONTROL`] or [`NO_SUCH_ID`] in place of the control that `target` names, and gives what it named.
#[cfg(not(target_arch = "wasm32"))]
fn name_no_control(target: &mut Value) -> String {
    let mut named = None;
    for field in ["name", "label", "id"] {
        let Some(asked) = target.get_mut(field).filter(|asked| asked.is_string() || asked.is_u64()) else { continue };
        let text = asked.as_str().map_or_else(|| asked.to_string(), str::to_owned);
        let numbered = field == "id" && text.parse::<u64>().is_ok();
        *asked = if numbered { json!(NO_SUCH_ID.to_string()) } else { json!(NO_SUCH_CONTROL) };
        named.get_or_insert(text);
    }
    named.unwrap_or_default()
}

/// `reply` with `asked` in its error where [`NO_SUCH_CONTROL`], quoted or not, or [`NO_SUCH_ID`] stands.
#[cfg(not(target_arch = "wasm32"))]
fn naming_again(mut reply: Reply, asked: &str) -> Reply {
    if let Reply::Done(done) = &mut reply
        && let Some(Value::String(error)) = done.get_mut("error")
    {
        let named = error.replace(&format!("{NO_SUCH_CONTROL:?}"), &format!("{asked:?}")).replace(NO_SUCH_CONTROL, asked);
        *error = named.replace(&NO_SUCH_ID.to_string(), asked);
    }
    reply
}

fn dispatch_known(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Reply {
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    match method {
        "engine.execute" | "ui.menu.invoke" | "command" => {
            let Some(id) = s("command").or(s("id")) else { return err("missing `command`") };
            let params = p.get("params").cloned().unwrap_or(json!({}));
            let params = if params.is_null() { json!({}) } else { params };
            // A key the command's description doesn't name is an error, not a default (#1442).
            if let Err(e) = crate::menus::check_params(&app.session, id, &params) {
                return err(e);
            }
            // The app's own commands are not in that check: params that aren't an object would run them
            // with their defaults.
            if let Err(e) = vectorcraft_engine::cmd::params::check_object(id, &params) {
                return err(e.to_string());
            }
            if method == "ui.menu.invoke"
                && let Some(reply) = invoke_as_menu(app, ctx, id, &params)
            {
                return reply;
            }
            wrap(app.run(id, params))
        }
        "engine.commands" => ok(vectorcraft_engine::cmd::filter_command_catalog(all_commands(app), p)),
        "document.inspect" => wrap(app.run("document.inspect", p.clone())),
        // Each request runs confined to the window's automation roots ([`VectorcraftApp::run_control`]).
        #[cfg(not(target_arch = "wasm32"))]
        "agent.folders" => {
            if !p.is_null() && !p.as_object().is_some_and(|fields| fields.is_empty()) {
                return err("`agent.folders` takes no parameters");
            }
            ok(crate::agents::folders(vectorcraft_engine::file_access::current().as_deref()))
        }
        "ui.inspect" => ok(inspect(app, ctx)),
        "ui.docking" => ok(crate::panel_docking::inspect(app, ctx)),
        // A request that stops with a panic quoting the status text, after clearing the Color Guide's
        // limit with `forget`. The second name is taken for a dialog request.
        #[cfg(test)]
        "test.panic" | "ui.dialog.testPanic" => {
            if p.get("forget").and_then(Value::as_bool) == Some(true) {
                app.ui.color_guide_limit.clear();
            }
            panic!("failed on {}", app.ui.status)
        }
        // A request that succeeds with the status text.
        #[cfg(test)]
        "test.status" => ok(json!(app.ui.status)),
        "ui.menu.list" => ok(serde_json::to_value(crate::menus::menu_entries(app)).unwrap_or_default()),
        "ui.contextMenu.list" => ok(serde_json::to_value(crate::menus::context_entries(app)).unwrap_or_default()),
        "ui.tool.select" => wrap(app.run("tool.select", json!({"tool": s("tool").unwrap_or("")}))),
        "ui.tool.list" => ok(serde_json::to_value(vectorcraft_tools::catalog::groups()).unwrap_or_default()),
        "ui.pointer" => pointer_events(app, ctx, p),
        "ui.text" => synthetic_input(app, ctx, "ui.type", p),
        "ui.drag" => match queue_drag(app, ctx, &input_params(method, p)) {
            Ok(()) => Reply::AfterInput,
            Err(e) => err(e),
        },
        "ui.click" | "ui.move" | "ui.wheel" | "ui.key" | "ui.type" | "ui.release" | "ui.ime" | "ui.capsLock" => {
            synthetic_input(app, ctx, method, &input_params(method, p))
        }
        "ui.find" => find_control(app, ctx, method, p),
        "ui.set" => set_ui(app, p),
        "ui.dialog.set" | "ui.dialog.confirm" | "ui.dialog.cancel" => {
            // Create Object Mosaic and Width Point convert against the selection as it is now, and Transform Each limits its
            // moves by the canvas as it is now.
            crate::dialogs::host::sync(app);
            let Some(dialogs) = app.dialogs() else { return err("no window") };
            let top = p.get("dialog").is_none_or(|d| d.is_null() || d == "top");
            if let Some(id) = crate::prefs_dialog::options_id(app) {
                let target = &p["dialog"];
                if top || target.as_u64() == Some(id.value()) || target.as_str().and_then(|s| s.parse().ok()) == Some(id.value()) {
                    return wrap(crate::prefs_dialog::options_method(app, ctx, method, p));
                }
            }
            // Preferences takes a request that names it, or the top dialog while no hosted dialog is open.
            if crate::prefs_dialog::is_open(app)
                && (p["dialog"] == "preferences" || (top && dialogs.with(|host| craft::automation::dialogs::open_ids(host).is_empty())))
            {
                if crate::prefs_dialog::options_open(app) {
                    return err("an options dialog is open over Preferences: confirm or cancel it first");
                }
                return wrap(preferences_method(app, method, p));
            }
            // The Simplify and Smooth sliders are the app's own strip over the canvas, not hosted dialogs: they take a
            // request that names them, or the top dialog while no hosted dialog is open.
            let hosted_open = dialogs.with(|host| !craft::automation::dialogs::open_ids(host).is_empty());
            if let Some(r) = crate::dialogs::simplify_slider::dialog_method(app, method, p, hosted_open) {
                return wrap(r);
            }
            // The dialog asked for is `dialog`, the top one when it is missing.
            let mut params = if p.is_object() { p.clone() } else { json!({}) };
            if params.get("dialog").is_none_or(Value::is_null) {
                params["dialog"] = json!("top");
            }
            // A confirm or cancel, and a set with an `action` that answers, are refused while a dialog over the one named
            // closes with the app's accepted answer: a cancel would close that dialog with Cancel instead. The refusal
            // comes before the ScriptUI dialog and Find and Replace, which answer without the framework's method.
            let answers = method != "ui.dialog.set" || matches!(params.get("action").and_then(Value::as_str), Some("confirm" | "cancel"));
            if answers
                && dialogs.with(|host| {
                    craft::automation::dialogs::dialog_id(host, &params).is_ok_and(|id| craft::automation::dialogs::closing_over(host, id))
                })
            {
                return err("a dialog over it closes with the app's accepted answer at the next pass");
            }
            // Save PDF's Custom… options are the app's, not the dialog's settings.
            if method == "ui.dialog.set"
                && let Some(r) = crate::dialogs::save_pdf::dialog_set(app, &params)
            {
                return wrap(r);
            }
            // A script's ScriptUI dialog gives the script an event and stays open.
            if let Some(r) = crate::dialogs::script_window::dialog_method(app, method, &params) {
                return wrap(r);
            }
            // Find and Replace presses the button its `action` field names and stays open.
            if let Some(r) = crate::dialogs::find_replace::dialog_method(app, ctx, method, &params) {
                return wrap(r);
            }
            // `ui.dialog.set {action}` answers the dialog after setting its fields: the app's own key, which the
            // framework's method does not take.
            let action = if method == "ui.dialog.set" { params.as_object_mut().and_then(|o| o.remove("action")) } else { None };
            let answer = match action.as_ref().map(Value::as_str) {
                None => None,
                Some(Some("confirm")) => Some("ui.dialog.confirm"),
                Some(Some("cancel")) => Some("ui.dialog.cancel"),
                Some(_) => return err("`action` must be confirm or cancel"),
            };
            let pdf = app.save_pdf.as_ref().map(|open| open.id).filter(|_| method == "ui.dialog.set");
            let mut held_set = None;
            let reply = dialogs.with(|host| {
                // A Color Picker refuses OK when its Recolor Artwork row, Effect Gallery layer or 3D color row changed while
                // it was open. The Edit or Add New question refuses Edit of an effect that changed. Missing Fonts refuses a
                // download that can't start and a document's Fonts folder that can't be read, and Save for Web a background
                // the request may not see.
                if method == "ui.dialog.confirm"
                    && let Err(reason) = crate::dialogs::color_picker::check_confirm(app, host, &params)
                        .and_then(|()| crate::dialogs::effect::check_confirm(app, host, &params))
                        .and_then(|()| crate::dialogs::missing_fonts::check_confirm(app, host, &params))
                        .and_then(|()| crate::dialogs::save_for_web::check_confirm(app, host, &params))
                {
                    return Some(err(reason));
                }
                // Swatch Conflict's OK asks about the next conflict while one is left, and the question stays open.
                if method == "ui.dialog.confirm"
                    && let Some(r) = crate::dialogs::swatch_conflict::confirm_next(host, ctx, &params)
                {
                    return Some(wrap(r));
                }
                // The answer goes to the dialog the fields went to, even when setting them opens another over it.
                // "top" is the top dialog automation reaches, which leaves out a dialog whose accepted OK closes it.
                if answer.is_some()
                    && params["dialog"] == "top"
                    && let Some(top) = craft::automation::dialogs::open_ids(host).last()
                {
                    params["dialog"] = json!(top.value().to_string());
                }
                if method == "ui.dialog.set"
                    && let Ok(id) = craft::automation::dialogs::dialog_id(host, &params)
                {
                    crate::dialogs::effect::normalize_set_mode(app, id, &mut params);
                }
                // A set with `action: confirm` on such a picker changes none of its fields.
                if answer == Some("ui.dialog.confirm")
                    && let Err(reason) = crate::dialogs::color_picker::check_confirm(app, host, &params)
                {
                    return Some(wrap(Err(reason)));
                }
                let sets = params.as_object().is_some_and(|o| o.keys().any(|k| k != "dialog"));
                let set = if answer.is_none() || sets {
                    // A Save PDF settings object keeps the options it leaves out.
                    match pdf.and_then(|id| crate::dialogs::save_pdf::set_settings_objects(host, ctx, id, &params)) {
                        Some(set) => Some(set.map(|()| Value::Null)),
                        // A confirm that files a dialog's held OK replies once the app accepts or refuses it.
                        None if method != "ui.dialog.set" => return craft::automation::dialogs::dialog_reply(host, ctx, method, &params),
                        None => crate::dialogs::export_as::set_inline_batch(host, &params)
                            .or_else(|| craft::automation::dialogs::dialog_method(host, ctx, method, &params)),
                    }
                } else {
                    Some(Ok(Value::Null))
                };
                match (set, answer) {
                    // A set with an `action` replies `{dialog, result}`: the dialog as the set left it, and the answer's
                    // result. A confirm that files the dialog's held OK replies once the app answers it.
                    (Some(Ok(_)), Some(answer)) => {
                        if answer == "ui.dialog.confirm"
                            && let Err(reason) = crate::dialogs::effect::check_confirm(app, host, &params)
                                .and_then(|()| crate::dialogs::missing_fonts::check_confirm(app, host, &params))
                                .and_then(|()| crate::dialogs::save_for_web::check_confirm(app, host, &params))
                        {
                            return Some(err(reason));
                        }
                        let dialog = set_dialog(app, host, &params);
                        if answer == "ui.dialog.confirm"
                            && let Some(r) = crate::dialogs::swatch_conflict::confirm_next(host, ctx, &json!({ "dialog": params["dialog"] }))
                        {
                            return Some(match wrap(r) {
                                Reply::Done(reply) => Reply::Done(answered_set(dialog, reply)),
                                other => other,
                            });
                        }
                        if answer == "ui.dialog.confirm"
                            && let Ok(id) = craft::automation::dialogs::dialog_id(host, &params)
                        {
                            crate::dialogs::print::prepare_confirm(app, host, id);
                        }
                        match craft::automation::dialogs::dialog_reply(host, ctx, answer, &json!({ "dialog": params["dialog"] })) {
                            Some(Reply::Done(reply)) => Some(Reply::Done(answered_set(dialog, reply))),
                            Some(held) => {
                                held_set = Some(dialog);
                                Some(held)
                            }
                            None => None,
                        }
                    }
                    // A set answers with the dialog it set, `{id, parent, key, fields}`, as production did.
                    (Some(Ok(_)), None) if method == "ui.dialog.set" => Some(ok(set_dialog(app, host, &params))),
                    (set, _) => set.map(wrap),
                }
            });
            app.held_set = held_set;
            // Continue in a stop's message box plays on here, where the steps left keep to the request's file access. The
            // frame's dialog pump runs outside the request.
            crate::dialogs::actions::take_stop_answer(app);
            reply.unwrap_or_else(|| err(format!("unknown method `{method}`")))
        }
        "ui.resize" => {
            let (w, h) = match coord(p, "width", 1440.0).and_then(|w| Ok((w, coord(p, "height", 900.0)?))) {
                Ok(size) => size,
                Err(e) => return err(e),
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
            ok(Value::Null)
        }
        "ui.focus" => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ok(Value::Null)
        }
        "ui.screenshot" => {
            // Refused now rather than once the frame comes (it is checked again then).
            if let Some(Err(e)) = s("path").map(vectorcraft_engine::file_access::check_write) {
                return err(e);
            }
            let given = (|| {
                let focus = crate::menus::opt_bool(p, "focus")?;
                let viewport = screenshot_viewport(app, p)?.ok_or("`viewport`: the window has not drawn yet")?;
                Ok::<_, String>((focus, viewport))
            })();
            let (focus, viewport) = match given {
                Ok(given) => given,
                Err(e) => return err(e),
            };
            if focus.unwrap_or(true) {
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            }
            ctx.request_repaint();
            let mut shot = ScreenshotParams::default();
            shot.path = s("path").map(str::to_string);
            Reply::screenshot(next_token(), shot, viewport)
        }
        "ui.render" => {
            let given = (|| {
                Ok::<_, String>((
                    crate::menus::opt_index(p, "artboard")?,
                    crate::menus::opt_number(p, "scale")?,
                    crate::menus::opt_bool(p, "traceViews")?,
                    crate::menus::opt_bool(p, "data")?,
                ))
            })();
            let (index, scale, trace_views, data) = match given {
                Ok(given) => given,
                Err(e) => return err(e),
            };
            let Some(st) = app.session.active() else { return err("no document") };
            let doc = st.doc.clone();
            // The artboard asked for (0-based, as headless), else the first.
            let index = index.unwrap_or(0);
            let Some(r) = doc.artboards.get(index).map(|a| a.rect) else { return err("no such artboard") };
            let scale = scale.unwrap_or(1.0);
            if let Err(e) = vectorcraft_render::raster_size(r, scale) {
                return err(e);
            }
            // Rendered with the options of a PNG export on white, so its pixels are the exported file's.
            // `traceViews: true` draws Image Trace objects as their View shows them, as the canvas does.
            let mut opts = png_export_render_options(&app.session, [255; 3]);
            opts.trace_views = trace_views == Some(true);
            // Linked images and placed documents are drawn from their files, the artboard's background
            // color behind the art, and no symbol or opacity mask editing layer, as in a PNG export.
            let base = LinkBase::of(st);
            let renderer = &mut app.canvas.renderer;
            let edges = app.session.prefs.warn_type_over_artboard_edge;
            let (img, warnings) = checking_type_edges(edges, || {
                with_png_export_warnings(&doc, base, index, Some(&opts), |full| renderer.render_region_with(full, r, scale, &opts))
            });
            let png = match img.to_png() {
                Ok(png) => png,
                Err(e) => return err(e),
            };
            let data = data == Some(true);
            let mut out = json!({"width": img.width, "height": img.height});
            // The notes a PNG export of the artboard gives, in its order.
            if !warnings.is_empty() {
                out["warnings"] = json!(warnings);
            }
            match s("path") {
                Some(path) => match app.services.write.as_mut() {
                    Some(w) => wrap(w(path, &png).map(|_| {
                        out["path"] = json!(path);
                        with_data(out, data.then_some(png.as_slice()))
                    })),
                    None => err("no writer"),
                },
                None => ok(with_data(out, Some(&png))),
            }
        }
        "app.open" => match p.get("importer").filter(|v| !v.is_null()) {
            // The importer's parameters, else their defaults: automation gets no dialog asking for them.
            Some(importer) => {
                let params = p.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
                wrap(app.run("file.openWith", json!({"path": s("path"), "importer": importer, "params": params})))
            }
            // `params` go to the importer File › Open picks for the file, as in `document.open`.
            None => {
                let mut open = json!({"path": s("path")});
                if let Some(params) = p.get("params").filter(|v| !v.is_null()) {
                    open["params"] = params.clone();
                }
                wrap(app.run("file.open", open))
            }
        },
        "app.save" | "app.export" => {
            // The key check below refuses params that aren't an object.
            let mut p = if p.is_null() { json!({}) } else { p.clone() };
            // `wait: true`: the file is written before the reply, whatever Background Save and
            // Background Export are set to, so the reply is the written file or the error.
            let wait = match crate::menus::opt_bool(&p, "wait") {
                Ok(w) => w == Some(true),
                Err(e) => return err(e),
            };
            if let Some(o) = p.as_object_mut() {
                o.remove("wait");
            }
            // The key check of `document.export` or `document.save` runs before the file is written.
            let checked = if method == "app.export" { "document.export" } else { "document.save" };
            if let Err(e) = crate::menus::check_params(&app.session, checked, &p) {
                return err(e);
            }
            wrap(if wait { crate::background::in_foreground(app, |app| save_or_export(app, method, &p)) } else { save_or_export(app, method, &p) })
        }
        // As the menu's Quit: `{"pending": "generateImageQuit"}` while a picture being made is asked
        // about, `{"pending": "saveChanges"}` while a modified document is; otherwise null, and the
        // host closes the window (#830).
        "app.quit" => wrap(app.run("app.quit", json!({}))),
        other => err(format!("unknown method `{other}`")),
    }
}

/// `ui.dialog.set`, `ui.dialog.confirm` or `ui.dialog.cancel` (`method`) on the Preferences window, in the
/// forms the hosted dialogs take: `field` and `value` or a `fields` list, and `ui.dialog.set`'s `action`.
fn preferences_method(app: &mut VectorcraftApp, method: &str, p: &Value) -> Result<Value, String> {
    let keys: &[&str] = if method == "ui.dialog.set" { &["dialog", "field", "value", "fields", "action"] } else { &["dialog"] };
    let p = Params(p).only(None, keys)?;
    // The Reset question over the window takes the answer first, as it does the user's.
    let answer = match method {
        "ui.dialog.confirm" => Some(craft::ui::dialog::PromptChoice::Proceed),
        "ui.dialog.cancel" => Some(craft::ui::dialog::PromptChoice::Cancel),
        _ => None,
    };
    if answer.is_some_and(|choice| crate::prefs_dialog::answer_reset(app, choice)) {
        return Ok(Value::Null);
    }
    let action = match method {
        "ui.dialog.set" => match p.get("action").map(Value::as_str) {
            None => None,
            Some(Some(action @ ("confirm" | "cancel"))) => Some(action),
            Some(_) => return Err("`action` must be confirm or cancel".into()),
        },
        "ui.dialog.confirm" => Some("confirm"),
        _ => Some("cancel"),
    };
    let fields = match (p.get("fields"), p.get("field")) {
        (Some(_), field) if field.is_some() || p.get("value").is_some() => return Err("`fields` takes the place of `field` and `value`".into()),
        (Some(list), _) => {
            let items = list.as_array().ok_or("`fields` is not a list")?;
            if items.len() > MAX_DIALOG_FIELDS {
                return Err(format!("`fields` holds {} items; at most {MAX_DIALOG_FIELDS}", items.len()));
            }
            items
                .iter()
                .map(|item| {
                    let field = item.get("field").and_then(Value::as_str).ok_or("an item of `fields` has no string `field`")?;
                    Ok((field.to_owned(), item.get("value").cloned().unwrap_or(Value::Null)))
                })
                .collect::<Result<Vec<_>, String>>()?
        }
        (None, Some(field)) => {
            vec![(field.as_str().ok_or("`field` must be a string")?.to_owned(), p.get("value").cloned().unwrap_or(Value::Null))]
        }
        (None, None) if method != "ui.dialog.set" || action.is_some() => Vec::new(),
        (None, None) => return Err("missing `field`".into()),
    };
    crate::prefs_dialog::set_fields(app, &fields)?;
    // A set with an `action` replies `{dialog, result}`: the window as the set left it, as `ui.inspect` shows it, and
    // the answer's result. Under a read root, the folder preferences the request may not read are left out, as
    // `ui.inspect` leaves them out.
    let dialog = (method == "ui.dialog.set" && action.is_some()).then(|| {
        let mut fields = crate::prefs_dialog::fields(app);
        if vectorcraft_engine::file_access::current().is_some()
            && let Some(fields) = fields.as_mut()
        {
            leave_out_unreadable_folders(fields);
        }
        json!({"kind": "preferences", "fields": fields})
    });
    let result = match action {
        Some("confirm") => crate::prefs_dialog::confirm(app)?,
        Some(_) => {
            crate::prefs_dialog::cancel(app);
            Value::Null
        }
        None => Value::Null,
    };
    Ok(match dialog {
        Some(dialog) => json!({"dialog": dialog, "result": result}),
        None => result,
    })
}

/// `app.save` (`method`) or `app.export` with params `p`.
fn save_or_export(app: &mut VectorcraftApp, method: &str, p: &Value) -> Result<Value, String> {
    if method == "app.save" {
        return app.run("file.save", p.clone());
    }
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    match s("path") {
        Some(path) => crate::io::export(app, s("format"), Some(path.to_string()), p),
        // No save dialog for an agent: the bytes come back, as in headless mode.
        None => app.run("document.export", p.clone()),
    }
}

/// `result` with the PNG as `pngBase64` when there is one.
fn with_data(mut result: Value, png: Option<&[u8]>) -> Value {
    if let Some(png) = png {
        result["pngBase64"] = json!(vectorcraft_format::base64_encode(png));
    }
    result
}

#[cfg(test)]
mod tests;

/// The window and view where a control-channel Rotate View drag began, and its turn.
#[derive(Clone, Copy)]
pub(crate) struct RotateViewPress {
    window: (u64, u32),
    document_resets: u64,
    view: CanvasView,
    turn: ViewTurn,
}

/// Rotate View belongs to the canvas, not the engine's placeholder tool. Keep its press view
/// across requests so document-coordinate drags do not move again as the view turns underneath.
fn rotate_view_pointer(app: &mut VectorcraftApp, kind: PointerKind, position: craft_geom::Point, screen: bool, shift: bool) -> Result<(), String> {
    let window = app.session.active().zip(crate::doc_windows::current(app)).map(|(d, w)| (d.uid, w.1)).ok_or("no document")?;
    let document_resets = app.session.tool_resets();
    let stored = if kind == PointerKind::Down { None } else { app.control_rotate_press };
    if kind == PointerKind::Drag && stored.is_none() {
        return Err("Rotate View needs a down event before a drag".into());
    }
    let view = match stored {
        Some(press) => press.view,
        None => app.canvas_view().ok_or("no canvas yet")?,
    };
    let point = if screen { egui::pos2(position.x as f32, position.y as f32) } else { view.to_screen(position) };
    if !point.is_finite() || !view.rect.center().is_finite() {
        return Err("Rotate View needs finite canvas coordinates".into());
    }
    let press = stored.unwrap_or_else(|| RotateViewPress { window, document_resets, view, turn: ViewTurn::begin(&view, point) });
    // A gesture cannot turn a different document/view or resume after its document was reset.
    if (press.window, press.document_resets) != (window, document_resets) {
        return Err("the Rotate View gesture's window or document changed".into());
    }
    match kind {
        PointerKind::Down => app.control_rotate_press = Some(press),
        PointerKind::Drag => app.view_mut().ok_or("no document")?.rotation = press.turn.drag(point, shift, view.flip_x),
        PointerKind::Up => app.control_rotate_press = None,
        PointerKind::Move | PointerKind::DoubleClick | PointerKind::TripleClick => {}
    }
    Ok(())
}

/// A Rotate View packet accepts only the documented boolean modifier fields.
fn validate_rotate_view_mods(value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value.filter(|value| !value.is_null()) else { return Ok(()) };
    let Some(fields) = value.as_object() else { return Err("Rotate View `mods` must be an object of booleans".into()) };
    if fields.iter().any(|(key, value)| !matches!(key.as_str(), "shift" | "alt" | "cmd" | "ctrl" | "space") || !value.is_boolean()) {
        return Err("Rotate View `mods` accepts only boolean shift, alt, cmd, ctrl and space".into());
    }
    Ok(())
}

/// Reject malformed coordinates and modifiers before any event can change the angle or press.
fn validate_rotate_view_events(params: &Value, events: &[Value]) -> Result<(), String> {
    validate_rotate_view_mods(params.get("mods"))?;
    for event in events {
        for axis in ["x", "y"] {
            if event.get(axis).and_then(Value::as_f64).filter(|value| value.is_finite()).is_none() {
                return Err(format!("Rotate View `{axis}` must be a finite number"));
            }
        }
        validate_rotate_view_mods(event.get("mods"))?;
        if event.get("space").is_some_and(|space| !matches!(space.as_str(), Some("doc" | "screen"))) {
            return Err("Rotate View `space` must be doc or screen".into());
        }
    }
    Ok(())
}

/// `ui.pointer`: pointer events through the tools.
fn pointer_events(app: &mut VectorcraftApp, ctx: &egui::Context, p: &Value) -> Reply {
    let rotating = app.session.tool_id() == "rotateView";
    let before = if rotating { app.view().map(|view| view.rotation) } else { None };
    let outcome = pointer_events_inner(app, ctx, p);
    if rotating && matches!(&outcome, Reply::Done(reply) if reply.get("ok").and_then(Value::as_bool) == Some(false)) {
        // A failed packet must neither leave a partial turn nor allow a later drag to resume it.
        app.control_rotate_press = None;
        if let (Some(before), Some(view)) = (before, app.view_mut()) {
            view.rotation = before;
        }
        ctx.request_repaint();
    }
    outcome
}

/// Apply a pointer packet after Rotate View validation; other tools retain their existing routing.
fn pointer_events_inner(app: &mut VectorcraftApp, ctx: &egui::Context, p: &Value) -> Reply {
    let Some(events) = p.get("events").and_then(Value::as_array) else { return err("missing `events`") };
    let rotating = app.session.tool_id() == "rotateView";
    if rotating && let Err(error) = validate_rotate_view_events(p, events) {
        return err(error);
    }
    // Every event is read before any is sent, so a malformed packet sends none of them.
    let read = packet_mods(p.get("mods")).and_then(|base| {
        let base = base.unwrap_or_default();
        events
            .iter()
            .map(|e| {
                let kind = match e.get("kind").and_then(Value::as_str).unwrap_or("") {
                    "down" => PointerKind::Down,
                    "drag" => PointerKind::Drag,
                    "up" => PointerKind::Up,
                    "move" => PointerKind::Move,
                    "doubleclick" | "dblclick" => PointerKind::DoubleClick,
                    "tripleclick" => PointerKind::TripleClick,
                    other => return Err(format!("unknown pointer kind `{other}`")),
                };
                PointerEvent::json_check(e)?;
                Ok((kind, PointerEvent::json_position(e)?, packet_mods(e.get("mods"))?.unwrap_or(base)))
            })
            .collect::<Result<Vec<_>, String>>()
    });
    let read = match read {
        Ok(read) => read,
        Err(e) => return err(e),
    };
    let view = app.view_info();
    let canvas = app.canvas_view();
    let screen = |e: &Value| e.get("space").and_then(Value::as_str) == Some("screen");
    if !rotating && canvas.is_none() && events.iter().any(screen) {
        return err("no canvas yet");
    }
    let from = app.session.input_count();
    let held =
        PointerEvent::json_backquote(p, false).and_then(|d| events.iter().map(|e| PointerEvent::json_backquote(e, d)).collect::<Result<Vec<_>, _>>());
    let held = match held {
        Ok(held) => held,
        Err(e) => return err(e),
    };
    for ((e, backquote), (kind, at, mods)) in events.iter().zip(held).zip(read) {
        let screen = screen(e);
        if rotating {
            if let Err(e) = rotate_view_pointer(app, kind, at, screen, mods.shift) {
                return err(e);
            }
            continue;
        }
        let pos = if screen {
            match canvas {
                Some(canvas) => canvas.to_doc(egui::pos2(at.x as f32, at.y as f32)),
                None => return err("no canvas yet"),
            }
        } else {
            at
        };
        // A tilt given in screen axes leans the same way on the page as on the screen.
        let pen = PointerEvent::json_pen(e).map(|q| match &canvas {
            Some(canvas) if screen => crate::canvas::pose_on_page(q, canvas),
            _ => q,
        });
        crate::canvas::dispatch(app, &PointerEvent { kind, pos, mods, backquote, pressure: PointerEvent::json_pressure(e), pen }, view);
        let hold = PointerEvent::json_hold(e);
        if hold > 0.0 {
            let r = app.session.tool_tick(hold, view);
            crate::canvas::apply_requests(app, r);
        }
    }
    ctx.request_repaint();
    // A Shape Builder merge of a large selection is computed on another thread, and the
    // reply to the events that started it waits for it without holding the frames up. A
    // gesture sent while it is computed is made after it, and its reply waits until then;
    // a hover is answered at once.
    let to = app.session.input_count();
    if !app.session.input_applied(from, to) {
        let job = next_token();
        app.pointer_waits.push(PointerWait { job, from, to, document: app.session.active().map(|d| d.uid) });
        return Reply::AfterJob(job);
    }
    Reply::Done(pointer_reply(app))
}

/// Where the canvas shows a document point on the screen ([`synthetic::DocumentMap`]). VectorCraft's
/// artboards share one coordinate space: its document has one page, 0.
fn document_map(app: &VectorcraftApp) -> impl Fn(usize, egui::Pos2) -> Option<egui::Pos2> + use<> {
    let canvas = app.canvas_view();
    move |page, at| canvas.filter(|_| page == 0).map(|view| view.to_screen(craft_geom::Point::new(f64::from(at.x), f64::from(at.y))))
}

/// The params of an input method in the window host's spelling: `cmd`, which agents still send, is
/// `command`, and a wheel turn without a `unit` turns in notches of lines, as a mouse wheel does.
fn input_params(method: &str, p: &Value) -> Value {
    let mut p = p.clone();
    if let Some(fields) = p.as_object_mut() {
        if let Some(cmd) = fields.remove("cmd") {
            fields.entry("command").or_insert(cmd);
        }
        if method == "ui.wheel" {
            fields.entry("unit").or_insert_with(|| json!("lines"));
        }
    }
    p
}

/// Real input queued on the main window's host ([`synthetic::input_method`]); the reply waits until
/// it was processed.
fn synthetic_input(app: &VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Reply {
    match synthetic::input_method(method, p, &WindowHost::of(ctx), egui::ViewportId::ROOT, &document_map(app)) {
        Some(Ok(())) => Reply::AfterInput,
        Some(Err(e)) => err(e),
        None => err(format!("unknown method `{method}`")),
    }
}

/// The point and modifier fields a `ui.drag` gives each of its moves, and the point fields and the
/// button it gives its release.
const DRAG_MOVE_FIELDS: [&str; 8] = ["coordinates", "page", "control", "modifiers", "shift", "alt", "command", "ctrl"];
const DRAG_RELEASE_FIELDS: [&str; 4] = ["coordinates", "page", "control", "button"];

/// `ui.drag {x, y, toX, toY, steps?, button?, …}`: a held `ui.click` at the start, `steps` `ui.move`s
/// on the way to the end (8 by default, at most [`MAX_DRAG_STEPS`]) and a `ui.release` there. The whole
/// drag is read before any of it is queued, so a refused one queues nothing.
fn queue_drag(app: &VectorcraftApp, ctx: &egui::Context, p: &Value) -> Result<(), String> {
    let Some(fields) = p.as_object() else { return Err("params must be an object".into()) };
    let steps = input_count(p, "steps", 8, MAX_DRAG_STEPS)?;
    let start = egui::pos2(coord(p, "x", 0.0)?, coord(p, "y", 0.0)?);
    let end = egui::pos2(coord(p, "toX", 0.0)?, coord(p, "toY", 0.0)?);
    let params_at = |pos: egui::Pos2, keep: &dyn Fn(&str) -> bool| {
        let mut step: serde_json::Map<String, Value> = fields.iter().filter(|(k, _)| keep(k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        step.insert("x".into(), json!(pos.x));
        step.insert("y".into(), json!(pos.y));
        Value::Object(step)
    };
    let mut press = params_at(start, &|k: &str| !matches!(k, "toX" | "toY" | "steps"));
    press["hold"] = json!(true);
    let press = Click::from_params(&press)?;
    let moves = (1..=steps)
        .map(|i| Move::from_params(&params_at(start + (end - start) * (i as f32 / steps as f32), &|k: &str| DRAG_MOVE_FIELDS.contains(&k))))
        .collect::<Result<Vec<_>, _>>()?;
    let release = Release::from_params(&params_at(end, &|k: &str| DRAG_RELEASE_FIELDS.contains(&k)))?;
    let host = WindowHost::of(ctx);
    let map = document_map(app);
    press.inject(&host, egui::ViewportId::ROOT, &map)?;
    for step in &moves {
        step.inject(&host, egui::ViewportId::ROOT, &map)?;
    }
    release.inject(&host, egui::ViewportId::ROOT, &map)
}

/// `ui.set`: view flags, panels and status.
fn set_ui(app: &mut VectorcraftApp, p: &Value) -> Reply {
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    // A flag of the wrong type is refused before anything is set.
    let flags = ["rulers", "outline", "grid", "smartGuides", "boundingBox", "controlBar", "imageTracePreview"];
    if let Some(e) = flags.iter().find_map(|k| crate::menus::opt_bool(p, k).err()) {
        return err(e);
    }
    // Outline is a setting of the active document's view: without one, nothing is set.
    if p.get("outline").is_some_and(Value::is_boolean) && app.session.active().is_none() {
        return err("no document");
    }
    let mut r = Ok(Value::Null);
    if let Some(b) = s("brightness") {
        r = app.run("window.brightness", json!({"brightness": b}));
    }
    if let Some(pn) = s("panel") {
        r = app.run("window.panel", json!({"panel": pn}));
    }
    if let Some(st) = s("status") {
        app.status(st);
    }
    for (k, flag) in [
        ("rulers", "view.rulers"),
        ("outline", "view.outline"),
        ("grid", "view.grid"),
        ("smartGuides", "view.smartGuides"),
        ("boundingBox", "view.boundingBox"),
    ] {
        if let Some(want) = p.get(k).and_then(Value::as_bool) {
            let cur = match k {
                "rulers" => app.ui.view.rulers,
                "outline" => app.outline_view(),
                "grid" => app.ui.view.grid,
                "smartGuides" => app.ui.view.smart_guides,
                _ => app.ui.view.bounding_box,
            };
            if cur != want {
                r = app.run(flag, json!({}));
            }
        }
    }
    if let Some(v) = p.get("controlBar").and_then(Value::as_bool) {
        app.ui.control_bar = v;
    }
    if let Some(v) = p.get("imageTracePreview").and_then(Value::as_bool) {
        r = app.run("imageTrace.preview", json!({"on": v}));
    }
    if p.get("closePanel").is_some() {
        app.ui.open_panel = None;
    }
    wrap(r)
}
