use craft::behavior::dock::Action;
use craft::ui::canvas::{ViewCommands, ViewRequest};
use craft::ui::contract::{Politeness, announce};
use craft::ui::runtime::frame::{ChromeToggle, request_chrome_toggle};
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::params::{check_file_values, check_keys, check_object, check_passed_options, check_saved_file_values};
use vectorcraft_ui_dialogs::menus::run::opt_texts;
pub(crate) use vectorcraft_ui_dialogs::menus::run::{opt_bool, opt_text, slot_number};

use super::invoke::open_menu_dialog;
use super::model::home_key;
use super::panel_commands::panel_params;
use super::slots::{
    first_slot, recent_font_slot, recent_readable, recent_slot, saved_selection_name, saved_selection_slot, saved_view, saved_view_slot,
};
use super::state::{checked, covered_document, selected_image};
use super::ui_commands::UI_COMMANDS;
use super::{Brightness, Face, SaveMode, Value, VectorcraftApp, io, json, next_zoom};
use crate::UiState;
use crate::i18n::LangExt as _;

/// Zoom In (`up`) and Zoom Out: the next zoom stop, the selection in the middle (Selection & Anchor Display › Zoom to
/// Selection), eased from the view before. The keyboard's own path: it does not wait for a tool edit to finish.
pub(crate) fn zoom_view(app: &mut VectorcraftApp, up: bool, ease: bool) -> Result<Value, String> {
    let print = app.print_ppi();
    let canvas = app.canvas_of(None);
    let large = !canvas.is_infinite() && app.session.active().is_some_and(|d| d.doc.is_large_canvas());
    let focus = if app.session.prefs.zoom_to_selection { app.selection_box().map(|b| b.center()) } else { None };
    let before = app.view().copied();
    let result = match app.view_mut() {
        Some(v) => {
            v.zoom = next_zoom(v.zoom, up, print, canvas, large);
            v.fit_zoom = None;
            if let Some(c) = focus {
                v.center = c;
            }
            Ok(json!({"zoom": crate::state::zoom_display_percent(v.zoom, print)}))
        }
        None => Err("no document".into()),
    };
    if ease
        && let Some(before) = before
        && app.view().is_some_and(|v| v.zoom != before.zoom || v.center != before.center)
    {
        app.ease_view(before);
    }
    result
}

/// Canonical panel id for `window.panel`: a dock tab's or an icon panel's id or display label,
/// matched case-insensitively (`"Layers"`, `"swatches"`, `"Color Guide"`), or a library or plug-in
/// panel's id as it is (`library:swatches:pastels`, `plugin:org.example.shapes`).
pub(crate) fn normalize_panel(input: &str) -> Option<&str> {
    let name = input.trim();
    crate::state::all_panels()
        .find(|(id, label)| name.eq_ignore_ascii_case(id) || name.eq_ignore_ascii_case(label))
        .map(|(id, _)| id)
        .or_else(|| crate::panels::library_panel::parse(input).map(|_| input))
        .or_else(|| crate::panels::plugin_panel::parse(input).map(|_| input))
}

/// The dock panel of the `toolbar` param: a toolbar made with New Toolbar, or the Tools panel.
pub(super) fn toolbar_panel(ui: &UiState, p: &Value) -> Result<String, String> {
    let name = crate::custom_toolbars::target(ui, p)?;
    Ok(name
        .and_then(|n| crate::custom_toolbars::find(ui, &n))
        .map_or_else(|| crate::toolbar::TOOLS.to_owned(), |b| crate::custom_toolbars::panel_id(b.id)))
}

/// Whether the toolbar in dock panel `panel` lays its tools out in two columns.
pub(super) fn toolbar_double(ui: &UiState, panel: &str) -> bool {
    crate::panel_docking::column_of(crate::panel_docking::layout_of(ui), panel).is_some_and(|(_, column)| column.steps == Some(2))
}

/// An optional `{key?: number}` param: none when it is omitted or null.
pub(crate) fn opt_number(p: &Value, key: &str) -> Result<Option<f64>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| format!("`{key}` must be a number")),
    }
}

/// An optional `{key?: index}` param, a whole number of 0 or more: none when it is omitted or null.
pub(crate) fn opt_index(p: &Value, key: &str) -> Result<Option<usize>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().and_then(|i| usize::try_from(i).ok()).map(Some).ok_or_else(|| format!("`{key}` must be a whole number of 0 or more")),
    }
}

/// An optional `{key?: [x, y]}` param: none when it is omitted or null.
pub(crate) fn opt_point(p: &Value, key: &str) -> Result<Option<craft_geom::Point>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_array().map(Vec::as_slice) {
            Some([x, y]) => x.as_f64().zip(y.as_f64()).map(|(x, y)| Some(craft_geom::Point::new(x, y))),
            _ => None,
        }
        .ok_or_else(|| format!("`{key}` must be [x, y] numbers")),
    }
}

/// Returns the params description of the app's command `id` from [`UI_COMMANDS`] or [`panel_params`].
/// An unlisted perspective preset or user library slot uses the description of its [`first_slot`].
pub(crate) fn ui_params(id: &str) -> Option<&'static str> {
    let listed = |id: &str| UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| c.3);
    listed(id).or_else(|| panel_params(id)).or_else(|| listed(&first_slot(id)?))
}

/// Panics in a debug build when command `id` succeeds without a parameter description.
pub(crate) fn assert_described(id: &str, result: &Result<Value, String>) {
    debug_assert!(result.is_err() || is_described(id), "no params text describes `{id}`: add a row to PANEL_COMMANDS in menus/panel_commands.rs");
}

/// Whether the params of command `id` have a description, as one of the app's own commands ([`ui_params`]), of the engine's
/// or of a plug-in's.
pub(super) fn is_described(id: &str) -> bool {
    ui_params(id).is_some() || vectorcraft_engine::find_command(id).is_some() || vectorcraft_engine::cmd::plugin::is_command_id(id)
}

/// `params` are an object or null and have only keys that the params description of command `id` names, or the
/// parameter error naming the one it doesn't (#1442). One of the app's own commands is checked against its description
/// ([`ui_params`], [`check_keys`]), the options that it passes on to an export command against those that the export
/// takes ([`check_passed_options`]), and a `path` or another file value of its that is of the wrong type is an error too
/// ([`check_file_values`]). `file.save` and `file.exportForScreens` take the params of the engine command they run. A
/// `file.exportAs` without a `path` takes only what Export As opens with ([`check_export_as`]), and `ui.savePdfDialog` only
/// the options that its dialog uses ([`check_save_pdf`]). A command that neither the UI nor the engine lists is not checked.
pub fn check_params(session: &vectorcraft_engine::Session, id: &str, params: &Value) -> Result<(), String> {
    let id = engine_command(id);
    let Some(doc) = ui_params(id) else {
        return session.check_params(id, params).map_err(|e| e.to_string());
    };
    check_keys(id, doc, params).and_then(|()| check_passed_options(doc, params)).map_err(bare_message)?;
    check_files(id, params, false)?;
    match id {
        "file.exportAs" => check_export_as(params),
        "ui.savePdfDialog" => check_save_pdf(params),
        _ => Ok(()),
    }
}

/// What `ui.savePdfDialog` takes beside the PDF settings that are its dialog's fields.
const SAVE_PDF_CHOICES: [&str; 6] = ["path", "preset", "range", "useArtboards", "flattener", "tagged"];

/// The `params` of `ui.savePdfDialog` are PDF settings and [`SAVE_PDF_CHOICES`]. A null value counts as left out.
fn check_save_pdf(params: &Value) -> Result<(), String> {
    let takes = |key: &str| SAVE_PDF_CHOICES.contains(&key) || vectorcraft_engine::cmd::fileio::pdf::is_setting(key);
    let given = params.as_object().into_iter().flatten().filter(|(_, value)| !value.is_null());
    match given.map(|(key, _)| key.as_str()).find(|key| !takes(key)) {
        Some(key @ ("artboard" | "artboards")) => Err(format!("the Save PDF dialog has no field for `{key}`: give `range`")),
        Some(key) => Err(format!("the Save PDF dialog has no field for `{key}`")),
        None => Ok(()),
    }
}

/// What `file.exportAs` takes without a `path`, when it opens Export As.
const EXPORT_AS_CHOICES: [&str; 3] = ["format", "useArtboards", "range"];

/// The `params` of `file.exportAs` have a `path`, or nothing but the [`EXPORT_AS_CHOICES`]. A null value counts as left out.
fn check_export_as(params: &Value) -> Result<(), String> {
    let given = |key: &str| params.get(key).is_some_and(|value| !value.is_null());
    let mut keys = params.as_object().into_iter().flat_map(|params| params.keys());
    match keys.find(|key| given(key) && !EXPORT_AS_CHOICES.contains(&key.as_str())) {
        Some(key) if !given("path") => {
            Err(format!("`{key}` needs a `path`. Without one, Export As opens, which takes only: {}", EXPORT_AS_CHOICES.join(", ")))
        }
        _ => Ok(()),
    }
}

/// [`check_params`] for a control request, with the parameters that `ui.paramDialog` opens the dialog of another command on
/// ([`check_form_params`]).
pub(crate) fn check_request_params(session: &vectorcraft_engine::Session, id: &str, params: &Value) -> Result<(), String> {
    check_params(session, id, params)?;
    match (id, params["command"].as_str(), params["params"].as_object()) {
        ("ui.paramDialog", Some(command), Some(form)) => check_form_params(session, command, form),
        _ => Ok(()),
    }
}

/// The parameters `form` that the dialog of `command` opens on are parameters of that command, and the dialog has a field
/// for each of them. Keys that start with `__` are the dialog's own ([`check_form_metadata`]), and `__params` holds
/// parameters that it does not show. A list or an object has a field only when it is a color given by its components
/// ([`crate::dialogs::command::color_of_components`]). A plug-in's dialog takes the objects to change as `ids` alone. Find and
/// Replace has fields of its own.
fn check_form_params(session: &vectorcraft_engine::Session, command: &str, form: &serde_json::Map<String, Value>) -> Result<(), String> {
    if command == crate::dialogs::find_replace::COMMAND {
        return check_keys(command, crate::dialogs::find_replace::FIELDS, &Value::Object(form.clone())).map_err(bare_message);
    }
    check_form_metadata(command, form)?;
    let fields: Vec<_> = form.iter().filter(|(key, _)| !key.starts_with("__")).collect();
    let fixed = form.get("__params").and_then(Value::as_object).into_iter().flatten();
    let given: Value = fields.iter().copied().chain(fixed).map(|(key, value)| (key.clone(), value.clone())).collect();
    check_params(session, command, &given)?;
    if vectorcraft_engine::cmd::plugin::is_command_id(command) && form.keys().all(|key| key == "ids") {
        return Ok(());
    }
    let has_field = |key: &str, value: &Value| {
        !(value.is_array() || value.is_object()) || crate::dialogs::command::color_of_components(command, key, value).is_some()
    };
    match fields.iter().find(|(key, value)| !has_field(key, value)) {
        Some((key, _)) => Err(format!("the dialog has no field for `{key}`: give it in `__params`")),
        None => Ok(()),
    }
}

/// Checks that the dialog for `command` reads each key in `form` that starts with `__`.
fn check_form_metadata(command: &str, form: &serde_json::Map<String, Value>) -> Result<(), String> {
    let metadata = form.keys().filter(|key| key.starts_with("__")).map(|key| (key.clone(), Value::Null)).collect();
    check_keys("ui.paramDialog", crate::dialogs::command::metadata(command), &Value::Object(metadata)).map_err(bare_message)
}

/// What `error` says, without the command's id in front for a wrong parameter, as the UI's own commands word their errors.
fn bare_message(error: EngineError) -> String {
    match error {
        EngineError::BadParams { msg, .. } => msg,
        error => error.to_string(),
    }
}

/// The engine command whose params `file.save` and `file.exportForScreens` take, else `id` itself.
fn engine_command(id: &str) -> &str {
    match id {
        "file.save" => "document.save",
        "file.exportForScreens" => "document.exportForScreens",
        id => id,
    }
}

/// [`check_params`] for a command the app runs, in full when `full`. Otherwise, and for a saved step that is played, only
/// what [`check_files`] checks.
pub(crate) fn check_call(session: &vectorcraft_engine::Session, id: &str, params: &Value, full: bool) -> Result<(), String> {
    let saved = session.replaying();
    if full && !saved { check_params(session, id, params) } else { check_files(engine_command(id), params, saved) }
}

/// The files and folders `params` of command `id` name are of the type the command reads ([`check_file_values`], and
/// [`check_saved_file_values`] when they are those of a `saved` step). `params` of one of the UI's own commands are an
/// object or null ([`check_object`]).
fn check_files(id: &str, params: &Value, saved: bool) -> Result<(), String> {
    // `file.place` passes its params on to the engine command of that id, whose description names them all.
    let engine = vectorcraft_engine::find_command(id).map(|spec| spec.params);
    let Some(doc) = engine.or_else(|| ui_params(id)) else { return Ok(()) };
    if engine.is_none() {
        check_object(id, params).map_err(bare_message)?;
    }
    let checked = if saved { check_saved_file_values(id, doc, params) } else { check_file_values(id, doc, params) };
    checked.map_err(bare_message)
}

/// The control-channel requests that read their `path` themselves.
const PATH_METHODS: &[&str] = &["app.open", "ui.render", "ui.screenshot"];

/// The `path` in the params `p` of control-channel request `method`, when it is one of [`PATH_METHODS`], is a string
/// or left out (missing or null).
pub(crate) fn check_request_path(method: &str, p: &Value) -> Result<(), String> {
    match p.get("path") {
        Some(path) if PATH_METHODS.contains(&method) && !path.is_null() && !path.is_string() => Err("`path` must be a string".into()),
        _ => Ok(()),
    }
}

/// Pairs of UI command IDs and params whose values must be strings when supplied and non-null.
pub(crate) const UI_TEXT_PARAMS: &[(&str, &str)] = &[
    ("edit.preferences", "category"),
    ("edit.preferences", "setting"),
    ("print.printerSetup", "printer"),
    ("ui.brushOptions", "name"),
    ("ui.flattenerPresetsDialog", "selected"),
    ("ui.graphicStyleOptions", "name"),
    ("ui.newSwatch", "group"),
    ("ui.pdfPresetsDialog", "selected"),
    ("ui.perspectivePresetsDialog", "selected"),
    ("ui.printPresetsDialog", "selected"),
    ("ui.symbolOptions", "name"),
    ("tool.select", "tool"),
    ("ui.charStyleOptions", "name"),
    ("ui.paraStyleOptions", "name"),
    ("ui.swatchOptions", "name"),
];

/// Pairs of UI command IDs and params whose values must be lists of names when supplied and non-null.
pub(crate) const UI_NAME_LIST_PARAMS: &[(&str, &str)] = &[
    ("ui.mergeGraphicStyles", "names"),
    ("ui.newColorGroup", "swatches"),
    ("ui.saveBrushLibrary", "names"),
    ("ui.saveGraphicStyleLibrary", "names"),
    ("ui.saveSwatchLibrary", "names"),
    ("ui.saveSymbolLibrary", "names"),
];

/// Checks the types of non-null values listed for `id` in [`UI_TEXT_PARAMS`] and [`UI_NAME_LIST_PARAMS`].
fn check_ui_texts(id: &str, p: &Value) -> Result<(), String> {
    for (_, key) in UI_TEXT_PARAMS.iter().filter(|(command, _)| *command == id) {
        opt_text(p, key)?;
    }
    for (_, key) in UI_NAME_LIST_PARAMS.iter().filter(|(command, _)| *command == id) {
        opt_texts(p, key)?;
    }
    Ok(())
}

/// Runs `id` when the UI runs it itself: one of [`UI_COMMANDS`], or an engine command the UI
/// handles its own way (a Window menu panel item that toggles, …) → `None` to leave it to the
/// engine.
pub fn run_ui_command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if let Err(e) = check_ui_texts(id, p) {
        return Some(Err(e));
    }
    // Window menu items and the named panel function keys toggle against the checked state;
    // other commands that open panels show them.
    let toggles = if id == "window.panel" { opt_bool(p, "toggle").and_then(|t| Ok((t, opt_bool(p, "toggleGroup")?))) } else { Ok((None, None)) };
    let (toggle, toggle_group) = match toggles {
        Ok(flags) => flags,
        Err(e) => return Some(Err(e)),
    };
    if toggle == Some(true) && checked(app, id, p) == Some(true) {
        let panel = p.get("panel").and_then(Value::as_str).and_then(normalize_panel).unwrap_or_default();
        if app.ui.open_panel.as_deref() == Some(panel) {
            app.ui.open_panel = None;
            return Some(Ok(json!({"open": null})));
        }
        if toggle_group == Some(true) {
            return Some(crate::panel_docking::hide_group(app, panel));
        }
        return Some(app.run("window.panel.close", json!({"panel": panel})));
    }
    if let Some(result) = crate::panel_docking::command(app, id, p) {
        return Some(result);
    }
    if id == "app.language" {
        let lang = p.get("lang").and_then(Value::as_str).unwrap_or("");
        let value = if lang.eq_ignore_ascii_case("auto") {
            "auto".to_string()
        } else if let Some(l) = crate::i18n::Lang::from_code(lang) {
            l.code().to_string()
        } else {
            let codes: Vec<&str> = std::iter::once("auto").chain(crate::i18n::Lang::all().map(|l| l.code())).collect();
            return Some(Err(format!("lang must be one of {}", codes.join(", "))));
        };
        return Some(app.run("prefs.set", json!({"key": "interfaceLanguage", "value": value})).map(|_| json!(value)));
    }
    if let Some(r) = crate::panels::character::intercept_text_paste(app, id, p).or_else(|| crate::panels::character::intercept_text_command(app, id))
    {
        return Some(r);
    }
    if let Some(r) = crate::shortcut_editor::run_command(app, id, p)
        .or_else(|| crate::shortcuts::switches::run_command(app, id, p))
        .or_else(|| crate::workspaces::run_command(app, id, p))
        .or_else(|| crate::edit_toolbar::command(app, id, p))
        .or_else(|| crate::custom_toolbars::command(app, id, p))
        .or_else(|| crate::panels::learn::command(app, id, p))
        .or_else(|| crate::panels::discover::command(app, id, p))
        .or_else(|| crate::panels::run_menu_command(app, id, p))
    {
        return Some(r);
    }
    run_ui_part1(app, id, p)
        .or_else(|| run_ui_part2(app, id, p))
        .or_else(|| run_ui_part3(app, id, p))
        .or_else(|| run_ui_part4(app, id, p))
        .or_else(|| run_ui_part5(app, id, p))
        .or_else(|| run_ui_part6(app, id, p))
        .or_else(|| run_ui_part7(app, id, p))
        .or_else(|| run_ui_part8(app, id, p))
        .or_else(|| run_ui_part9(app, id, p))
        .or_else(|| run_ui_part10(app, id, p))
        .or_else(|| run_ui_part11(app, id, p))
        .or_else(|| run_ui_part12(app, id, p))
        .or_else(|| run_ui_part13(app, id, p))
}

/// Why Show/Hide Guides and Show/Hide Grid refuse to run while Trim View is on.
pub(crate) const TRIM_VIEW_HIDES: &str = "Trim View hides the guides and the grid; turn it off first";

/// Whether the selection holds ruler guides or guide paths that do not draw (Hide Guides, Trim View).
pub(crate) fn hidden_guides_selected(app: &VectorcraftApp) -> bool {
    !app.ui.view.guides_shown()
        && app.session.active().is_some_and(|d| {
            !d.selection.guides.is_empty()
                || d.selection
                    .objects
                    .iter()
                    .any(|id| matches!(d.doc.node(*id).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Path { guide: true, .. })))
        })
}

/// Drops the selection when it holds guides that no longer draw ([`hidden_guides_selected`]): their selection overlay
/// would otherwise reveal the geometry just hidden.
pub(crate) fn deselect_hidden_guides(app: &mut VectorcraftApp) {
    if hidden_guides_selected(app) {
        // Deselecting a document that is open cannot fail.
        let _ = app.run("select.none", json!({}));
    }
}

/// UI commands, part 1.
fn run_ui_part1(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "file.newDialog" => {
            crate::dialogs::open_new_document(app);
            Ok(Value::Null)
        }
        "file.newWithoutDialog" => crate::dialogs::new_document_without_dialog(app),
        "app.home" => {
            // The marked text of a composition stays as typed before Home takes note of the document it covers, so
            // keeping it does not count as an edit that shows the document again.
            crate::type_editing::keep_marked_text(app);
            app.ui.home = Some(home_key(app));
            app.ui.home_document = covered_document(app);
            Ok(Value::Null)
        }
        "file.open" => match s("path") {
            Some(path) => match p.get("params").filter(|v| !v.is_null()) {
                Some(params) => io::open_path_with(app, &path, params),
                None => io::open_path(app, &path),
            },
            None => io::open_dialog(app),
        },
        "file.openWith" => io::open_with(app, p),
        // Saves write through the app (save panel, download); with no path known the panel and the
        // format's options dialog ask first.
        // A confined request sees the document's own file, and the folder a save suggests, only
        // inside its read roots.
        "file.save" | "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate" => {
            let mode = match id {
                "file.save" => SaveMode::Save,
                "file.saveAs" => SaveMode::SaveAs,
                "file.saveCopy" => SaveMode::Copy,
                _ => SaveMode::Template,
            };
            let saved = if mode == SaveMode::Save { io::save_current(app, p) } else { io::save(app, mode, p, true) };
            saved.map(|mut r| {
                vectorcraft_engine::cmd::fileio::leave_out_unreadable_save_paths(&mut r, p.get("path").and_then(Value::as_str));
                r
            })
        }
        // Without params the save panel picks the file, then its format's options dialog follows.
        "document.exportSelection" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::export_selection(app),
        "document.exportSelection" => {
            io::save_command_output(app, id, "png", if p.is_object() { p.clone() } else { json!({}) }, |_, path| Ok(json!({ "path": path })))
        }
        // Bytes sent by an agent go straight to the engine; a path or nothing opens it here.
        "file.newFromTemplate" if p.get("dataBase64").is_none() => io::new_from_template(app, s("path")),
        "file.revert" if opt_bool(p, "confirmed") != Ok(Some(true)) => opt_bool(p, "confirmed").and_then(|_| io::ask_revert(app)),
        "file.reveal" => io::reveal(app),
        "file.cancelExport" => Ok(io::cancel_exports(app)),
        "file.exportInBackground" => Ok(io::hide_exports(app)),
        "file.cancelSave" => Ok(io::cancel_saves(app)),
        "file.saveInBackground" => Ok(io::hide_saves(app)),
        "file.cancelOpen" => Ok(crate::opening::cancel_all(app)),
        "file.openInBackground" => Ok(crate::opening::hide_all(app)),
        "file.cancelPlace" => Ok(crate::placing::cancel_all(app)),
        id if id.starts_with("file.openRecent") => match recent_slot(app, id).filter(|path| recent_readable(path)).cloned() {
            Some(path) => io::open_reporting(app, &path),
            None => Err("no such recent file".into()),
        },
        id if id == crate::closed_docs::LAST || crate::closed_docs::is_slot(id) => crate::closed_docs::run(app, id, p),
        "type.createFont" => {
            app.ui.font_studio.get_or_insert_with(Default::default).open = true;
            Ok(Value::Null)
        }
        crate::font_studio::add_art::CMD => {
            crate::font_studio::add_art::open(app, None).inspect(|_| app.ui.font_studio.get_or_insert_with(Default::default).open = true)
        }
        "type.findFont" => {
            crate::find_font::open(app);
            Ok(Value::Null)
        }
        crate::dialogs::compare_fonts::CMD => {
            if p.is_null() || p.as_object().is_some_and(|params| params.is_empty()) {
                crate::dialogs::compare_fonts::open(app)
            } else {
                crate::canvas::font_comparison::start(app, p)
            }
        }
        "type.addSessionFonts" => io::add_session_fonts(app),
        crate::dialogs::added_fonts::COMMAND => crate::dialogs::added_fonts::run(app, p),
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 2.
fn run_ui_part2(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let flag = |b: &mut bool| {
        *b = !*b;
        Ok(json!(*b))
    };
    let r = match id {
        "ui.missingFontsDialog" => crate::dialogs::missing_fonts::open_command(app, s("folder")),
        "ui.findFontsInFolder" => crate::dialogs::missing_fonts::find_in_folder_command(app, s("folder")),
        "file.clearRecent" => {
            app.ui.recent_files.clear();
            app.ui.recent_keys.clear();
            crate::closed_docs::clear(app);
            Ok(Value::Null)
        }
        "file.recentFiles" => Ok(json!(io::recent_files(app).iter().filter(|path| recent_readable(path)).collect::<Vec<_>>())),
        "file.place" => crate::place::run(app, p),
        "file.place.queue" => crate::place::queue(app, p),
        "file.export.svg" if p.as_object().is_none_or(|o| o.is_empty()) => {
            crate::dialogs::svg_options::open(app, crate::dialogs::svg_options::Mode::Export, None);
            Ok(Value::Null)
        }
        "file.export.svg" => io::export(app, Some("svg"), s("path"), p),
        "file.export.svg.browser" => crate::dialogs::svg_options::browser_preview(app, p),
        "file.exportForScreens" if p.as_object().is_none_or(|o| o.is_empty()) => {
            crate::dialogs::open_export_for_screens(app);
            Ok(Value::Null)
        }
        "file.exportForScreens" => io::export_for_screens(app, p.clone()),
        "file.export.png" if s("path").is_none() => pick_png_export(app, p),
        "file.export.png" => io::export(app, Some("png"), s("path"), p),
        "file.documentSetup" => crate::dialogs::open_document_setup(app),
        "edit.preferences" => crate::prefs_dialog::open_command(app, s("category").as_deref(), s("setting").as_deref()),
        #[cfg(not(target_arch = "wasm32"))]
        "prefs.agents" => crate::agents::command(app, p),
        #[cfg(target_arch = "wasm32")]
        "prefs.agents" => Err("agents in the open window need the desktop app".into()),
        // Edit → Color Settings… / Assign Profile… (no params): show the colour-management panel
        // wherever it is, as Window › Separations Preview does (it isn't in an icon column, so a
        // flyout for it never opened: #4542), scrolled to its Color Settings section, which a short
        // window shows only after scrolling past the plates and Proof Setup (#6419).
        "edit.colorSettings" | "edit.assignProfile" if p.as_object().is_none_or(|o| o.is_empty()) => {
            crate::panel_docking::reveal_panel(app, "separations").and_then(|_| {
                app.ui.color_settings_scroll = true;
                app.session.execute(id, p).map_err(|e| e.to_string())
            })
        }
        // Edit › Refresh Monitor Profile: the desktop app's next frame reads the display's profile.
        "view.refreshMonitorProfile" => app.display_profile.request_read(app.session.prefs.monitor_profile_display).map(|()| {
            if let Some(ctx) = &app.ui_ctx {
                ctx.request_repaint();
            }
            json!({ "requested": true })
        }),
        // Outline or Preview is a setting of the active document's view.
        "view.outline" => match app.view_mut() {
            Some(v) => flag(&mut v.outline),
            None => Err("no document".into()),
        },
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 3.
fn run_ui_part3(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let flag = |b: &mut bool| {
        *b = !*b;
        Ok(json!(*b))
    };
    let r = match id {
        "view.pixelPreview" => flag(&mut app.ui.view.pixel_preview),
        // Trim View hides the guides while it is on (#8363), and hidden guides cannot stay selected.
        "view.trimView" => {
            let r = flag(&mut app.ui.view.trim_view);
            deselect_hidden_guides(app);
            r
        }
        "view.cornerWidget" => flag(&mut app.ui.view.corner_widgets),
        // Hide/Show Shape Widgets: `on` sets the state, and without it the state flips.
        "view.shapeWidgets" => opt_bool(p, "on").map(|on| {
            let v = &mut app.ui.view.shape_widgets;
            *v = on.unwrap_or(!*v);
            json!(*v)
        }),
        // New View: the engine stores the current zoom, centre and rotation under the given name.
        "view.saved.new" if p.get("zoom").is_none() => {
            let Some(v) = app.view().copied() else { return Some(Err("no document".into())) };
            let mut params = if p.is_object() { p.clone() } else { json!({}) };
            params["center"] = json!([v.center.x, v.center.y]);
            params["zoom"] = json!(v.zoom);
            params["rotation"] = json!(v.rotation);
            app.session.execute(id, &params).map_err(|e| e.to_string())
        }
        // A saved view: its zoom, centre and rotation, in the current window.
        id if saved_view_slot(id).is_some() => {
            let canvas = app.canvas_of(None);
            let large = !canvas.is_infinite() && app.session.active().is_some_and(|d| d.doc.is_large_canvas());
            let saved = saved_view(app, id).and_then(|sv| crate::state::View::saved_for(sv, canvas, large).map(|to| (sv.name.clone(), to)));
            match (saved, app.view_mut()) {
                (Some((name, to)), Some(v)) => {
                    (v.center, v.zoom, v.rotation) = (to.center, to.zoom, to.rotation);
                    Ok(json!({ "name": name }))
                }
                _ => Err("no such view".into()),
            }
        }
        id if saved_selection_slot(id).is_some() => match saved_selection_name(app, id) {
            Some(name) => app.run("select.recall", json!({ "name": name })),
            None => Err("no such saved selection".into()),
        },
        "view.snapToPixel" => flag(&mut app.ui.view.snap_to_pixel),
        "view.snapToGlyph" => flag(&mut app.ui.view.snap_to_glyph),
        // The preference itself (General › Use Precise Cursors), so the command, the dialog and the saved
        // preferences share one value.
        "view.preciseCursors" => {
            let on = !app.session.prefs.use_precise_cursors;
            crate::prefs_dialog::save_switch(app, "usePreciseCursors", on).map(|()| json!(on))
        }
        id if let Some(option) = super::grid_options::option(id) => super::grid_options::run(app, option),
        // The preference itself (General › Keep Bounding Box Square to the Page), as view.preciseCursors does.
        crate::panels::transform::SQUARE_BOX => {
            let on = !app.session.prefs.bounding_box_stays_square;
            crate::prefs_dialog::save_switch(app, "boundingBoxStaysSquare", on).map(|()| json!(on))
        }
        id if let Some(option) = super::selection_options::option(id) => super::selection_options::run(app, option),
        id if let Some(option) = super::new_type_options::option(id) => super::new_type_options::run(app, option),
        // The preference itself (File Handling › Save Changes to File Automatically), as
        // view.preciseCursors does. The web saves by downloading and makes no automatic saves.
        "file.saveToFileAutomatically" => {
            if crate::io::is_web(app) {
                return Some(Err("the web version makes no automatic saves".into()));
            }
            let on = !app.session.prefs.save_to_file_automatically;
            crate::prefs_dialog::save_switch(app, "saveToFileAutomatically", on).map(|()| json!(on))
        }
        id if let Some(switch) = super::tool_switches::switch(id) => super::tool_switches::run(app, switch),
        id if let Some(option) = super::point_options::option(id) => super::point_options::run(app, option),
        "view.textThreads" => flag(&mut app.ui.view.text_threads),
        "type.hiddenCharacters" => flag(&mut app.ui.view.hidden_chars),
        "edit.autoSpellCheck" => flag(&mut app.ui.view.auto_spell_check),
        "type.bold" => crate::panels::character::toggle_face(app, Face::Bold),
        "type.italic" => crate::panels::character::toggle_face(app, Face::Italic),
        "type.highlightFontName" => crate::panels::character::highlight(app, crate::panels::character::Field::FontName),
        "type.highlightFontSize" => crate::panels::character::highlight(app, crate::panels::character::Field::FontSize),
        "type.highlightKerning" => crate::panels::character::highlight(app, crate::panels::character::Field::Kerning),
        "type.highlightTracking" => crate::panels::character::highlight(app, crate::panels::character::Field::Tracking),
        "window.focusSelectionProperties" => crate::panels::properties::focus_selection(app),
        "type.underline" => crate::panels::character::toggle_underline(app),
        "type.superscript" => crate::panels::character::toggle_position(app, "superscript"),
        "type.subscript" => crate::panels::character::toggle_position(app, "subscript"),
        "type.lineComposer" => crate::panels::paragraph::toggle_composer(app),
        "type.hyphenate" => crate::panels::paragraph::toggle_hyphenate(app),
        id if let Some((_, justify)) = crate::panels::paragraph::ALIGN_COMMANDS.iter().find(|c| c.0 == id) => {
            crate::panels::paragraph::align(app, justify)
        }
        "type.applyBullets" => crate::panels::paragraph::apply_bullets(app, p),
        "type.applyNumbers" => crate::panels::paragraph::apply_numbers(app, p),
        "ui.bulletsAndNumbering" => crate::dialogs::bullets_numbering::open(app, p),
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 4.
fn run_ui_part4(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let flag = |b: &mut bool| {
        *b = !*b;
        Ok(json!(*b))
    };
    let r = match id {
        "type.convertListToText" => crate::panels::paragraph::convert_list_to_text(app),
        id if let Some(b) = crate::panels::align::button(id) => crate::panels::align::run_button(app, b),
        id if let Some(v) = crate::panels::align::align_to_command(id) => crate::panels::align::run_align_to(app, v),
        "view.gradientAnnotator" => flag(&mut app.ui.view.gradient_annotator),
        "view.livePaintGaps" => flag(&mut app.ui.view.live_paint_gaps),
        "view.curvatureComb" => flag(&mut app.ui.view.curvature_comb),
        "view.fontMetricGuides" => flag(&mut app.ui.view.font_metric_guides),
        "view.objectCenters" => flag(&mut app.ui.view.object_centers),
        "effect.last" => match app.last_effect.clone() {
            Some((e, params)) => crate::dialogs::effect::open_last(app, &e, params),
            None => Err("no effect applied yet".into()),
        },
        id if id.starts_with("type.recentFont") => match recent_font_slot(app, id).cloned() {
            Some(font) => app.run(crate::panels::character::type_row_command(app), json!({ "font": font })),
            None => Err("no such recent font".into()),
        },
        "view.edges" => flag(&mut app.ui.view.edges),
        "view.artboards" => flag(&mut app.ui.view.artboards),
        "view.template" => flag(&mut app.ui.view.templates),
        "view.rulers" => flag(&mut app.ui.view.rulers),
        "view.videoRulers" => {
            let v = &mut app.ui.view;
            let show = !(v.video_rulers && v.rulers);
            v.video_rulers = show;
            v.rulers |= show;
            Ok(json!(show))
        }
        "view.boundingBox" => flag(&mut app.ui.view.bounding_box),
        // Trim View hides the guides and the grid while it is on, and their Show/Hide items wait
        // until it is off (#8363).
        "view.guides" | "view.grid" if app.ui.view.trim_view => Err(TRIM_VIEW_HIDES.into()),
        "view.guides" => {
            let r = flag(&mut app.ui.view.guides);
            if let Some(open) = &mut app.object_dialogs.guide_grid {
                open.keep_guide_visibility();
            }
            deselect_hidden_guides(app);
            r
        }
        "view.smartGuides" => flag(&mut app.ui.view.smart_guides),
        super::smart_guides::PREFERENCES => super::smart_guides::open_preferences(app),
        super::smart_guides::ANGLES => super::smart_guides::run_angles(app, p),
        id if let Some(option) = super::smart_guides::option(id) => super::smart_guides::run(app, option),
        id if let Some(step) = super::smart_guides::step(id) => super::smart_guides::run_step(app, step, p),
        "view.grid" => flag(&mut app.ui.view.grid),
        "view.snapToGrid" => flag(&mut app.ui.view.snap_to_grid),
        super::snapping_presets::COMMAND => super::snapping_presets::run(&mut app.ui.view, p),
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 5.
fn run_ui_part5(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let flag = |b: &mut bool| {
        *b = !*b;
        Ok(json!(*b))
    };
    let r = match id {
        "view.snapToPoint" => flag(&mut app.ui.view.snap_to_point),
        "view.zoomIn" | "view.zoomOut" => zoom_view(app, id == "view.zoomIn", false),
        "view.setZoom" => {
            let print = app.print_ppi();
            let canvas = app.canvas_of(None);
            let large = !canvas.is_infinite() && app.session.active().is_some_and(|d| d.doc.is_large_canvas());
            let (zoom, center) = match opt_number(p, "zoom").and_then(|z| Ok((z, opt_point(p, "center")?))) {
                Ok(given) => given,
                Err(e) => return Some(Err(e)),
            };
            if zoom.is_some_and(|z| z <= 0.0) {
                return Some(Err("`zoom` must be a percentage above 0".into()));
            }
            let z = crate::state::zoom_from_display_percent(zoom.unwrap_or(100.0), print);
            match app.view_mut() {
                Some(v) => {
                    v.zoom = canvas.clamp_zoom_for(z, large);
                    // A percentage, not a fit: the first reading of the display keeps it.
                    v.fit_zoom = None;
                    v.fitted = true;
                    if let Some(c) = center {
                        v.center = c;
                    }
                    Ok(Value::Null)
                }
                None => Err("no document".into()),
            }
        }
        "view.fitArtboard" | "view.fitAll" | "view.actualSize" => {
            let command = match id {
                "view.fitArtboard" => ViewCommands::FitArtboard,
                "view.fitAll" => ViewCommands::FitOnScreen,
                _ => ViewCommands::ActualPixels,
            };
            app.request_view(ViewRequest::Command(command), None);
            Ok(Value::Null)
        }
        "view.goToArtboard" => go_to_artboard(app, p),
        "view.statusBarShow" => crate::chrome::set_status_bar_show(app, p),
        // The navigator's four buttons as commands of their own, so Edit › Keyboard Shortcuts lists
        // them (view.goToArtboard needs an index, so a key alone can't run it).
        "view.firstArtboard" => go_to_artboard(app, &json!({ "index": "first" })),
        "view.previousArtboard" => go_to_artboard(app, &json!({ "index": "previous" })),
        "view.nextArtboard" => go_to_artboard(app, &json!({ "index": "next" })),
        "view.lastArtboard" => go_to_artboard(app, &json!({ "index": "last" })),
        "view.presentation" => {
            app.ui.screen_mode = if app.ui.screen_mode == 3 { 0 } else { 3 };
            Ok(json!(app.ui.screen_mode))
        }
        "view.screenMode" => {
            let mode = match opt_index(p, "mode") {
                Ok(mode) => mode,
                Err(e) => return Some(Err(e)),
            };
            app.ui.screen_mode = match mode {
                Some(m) => m.min(3) as u8,
                // F cycles the three screen modes. Without a mode, the command also goes from
                // Presentation Mode (not in the cycle) back to Normal.
                None if app.ui.screen_mode >= 2 => 0,
                None => app.ui.screen_mode + 1,
            };
            Ok(json!(app.ui.screen_mode))
        }
        // View › Rotate View and the status bar's angle menu: the view turns about the center of the
        // canvas to the angle, normalized as a Rotate View drag normalizes it.
        "view.rotate" => {
            let key = "angle";
            let Some(angle) = p.get(key).and_then(Value::as_f64).filter(|a| a.is_finite()) else {
                return Some(Err(format!("`{key}` must be a number")));
            };
            match app.view_mut() {
                Some(v) => {
                    v.rotation = craft_geom::normalize_deg(angle);
                    Ok(json!({ "angle": v.rotation }))
                }
                None => Err("no document".into()),
            }
        }
        // View › Rotate View to Selection: the view turns about the center of the canvas to the angle
        // of the selection's bounding box, so the box is square to the window.
        "view.rotateToSelection" => {
            let Some(st) = app.session.active() else { return Some(Err("no document".into())) };
            if st.selection.objects.is_empty() {
                return Some(Err("nothing selected".into()));
            }
            let shown = vectorcraft_doc::hit::drawn_document(&st.doc, st.selection.objects.iter().copied());
            let angle = craft_geom::normalize_deg(st.selection.box_angle(&shown));
            match app.view_mut() {
                Some(v) => {
                    v.rotation = angle;
                    Ok(json!({ "angle": angle }))
                }
                None => Err("no document".into()),
            }
        }
        "view.rotateReset" => {
            if let Some(v) = app.view_mut() {
                v.rotation = 0.0;
            }
            Ok(Value::Null)
        }
        // The preferences themselves (Display Print Size at 100% Zoom and Constrain Angle, both on the General page), so the
        // status bar, the dialog and the saved preferences share one value.
        "view.printSize" => {
            let on = !app.session.prefs.display_print_size;
            app.run("prefs.set", json!({"key": "displayPrintSize", "value": on})).map(|_| {
                crate::prefs_dialog::snapshot(app);
                json!(on)
            })
        }
        "view.resetConstrainAngle" if app.session.prefs.constrain_angle == 0.0 => Ok(Value::Null),
        "view.resetConstrainAngle" => app.run("prefs.set", json!({"key": "constrainAngle", "value": 0.0})).map(|_| {
            crate::prefs_dialog::snapshot(app);
            // The status bar's button leaves with the angle, so a live region tells a screen reader.
            if let Some(ctx) = &app.ui_ctx {
                announce(ctx, tl!("Constrain Angle set to 0°."), Politeness::Polite);
            }
            Value::Null
        }),
        "window.control" => flag(&mut app.ui.control_bar),
        "window.statusBar" => flag(&mut app.ui.status_bar),
        "window.helpBar" => flag(&mut app.ui.help_bar),
        "window.documentBar" => {
            let on = !crate::workspaces::document_bar_on(&app.ui);
            app.ui.document_bar = Some(on);
            Ok(json!(on))
        }
        // The preference itself (User Interface › Menus › Show All Panels in One List), as view.preciseCursors does.
        super::window_menu::ONE_LIST => {
            let on = !app.session.prefs.window_panels_in_one_list;
            crate::prefs_dialog::save_switch(app, "windowPanelsInOneList", on).map(|()| json!(on))
        }
        // The Control bar's panel menu and gripper: the edge of the window the bar docks to, or
        // floating over the window at the position it last floated at.
        "window.control.dock" => {
            let key = "edge";
            let edges = crate::chrome::CONTROL_BAR_EDGES;
            match edges.iter().position(|e| s(key).as_deref() == Some(*e)) {
                Some(i) => {
                    app.ui.control_bar_floating = i == 2;
                    if i < 2 {
                        app.ui.control_bar_bottom = i == 1;
                    }
                    Ok(json!({ key: edges[i] }))
                }
                None => Err(format!("`{key}` must be one of {}", edges.join(", "))),
            }
        }
        // The Control bar's panel menu: a group of the bar's options on or off.
        "window.control.options" => {
            let groups = crate::chrome::CONTROL_BAR_GROUPS;
            match (groups.iter().find(|g| s("group").as_deref() == Some(**g)), opt_bool(p, "visible")) {
                (None, _) => Err(format!("`group` must be one of {}", groups.join(", "))),
                (_, Err(e)) => Err(e),
                (Some(&group), Ok(visible)) => {
                    let hidden = &mut app.ui.control_bar_hidden_groups;
                    let visible = visible.unwrap_or_else(|| hidden.contains(group));
                    if visible {
                        hidden.remove(group);
                    } else {
                        hidden.insert(group.to_string());
                    }
                    Ok(json!({ "group": group, "visible": visible }))
                }
            }
        }
        "window.toolbar" => {
            if let Some(reason) = crate::panel_docking::tools_reveal_unavailable(app) {
                Err(reason.into())
            } else {
                let on = !crate::toolbar::shown(&app.ui);
                crate::toolbar::set_shown(app, on);
                Ok(json!(on))
            }
        }
        "window.toolbarCompact" => opt_bool(p, "on").map(|on| {
            let on = on.unwrap_or(!app.ui.toolbar_compact);
            app.ui.toolbar_compact = on;
            json!(on)
        }),
        "window.toolbarColumns" => {
            let panel = match toolbar_panel(&app.ui, p) {
                Ok(panel) => panel,
                Err(e) => return Some(Err(e)),
            };
            opt_bool(p, "double").and_then(|on| {
                let on = on.unwrap_or(!toolbar_double(&app.ui, &panel));
                let ctx = app.ui_ctx.clone();
                crate::panel_docking::apply(app, ctx.as_ref(), vec![Action::set_column_steps(panel, if on { 2 } else { 1 })])?;
                Ok(json!(on))
            })
        }
        "window.toolbarAdvanced" => opt_bool(p, "advanced").and_then(|advanced| match advanced {
            Some(advanced) => crate::edit_toolbar::pick_layout(app, advanced).map(|()| json!(advanced)),
            None => {
                let advanced = !app.ui.toolbar_advanced;
                crate::edit_toolbar::set_layout(app, advanced);
                Ok(json!(advanced))
            }
        }),
        "imageTrace.preview" => opt_bool(p, "on").map(|on| {
            let on = on.unwrap_or(!app.ui.image_trace_preview);
            app.ui.image_trace_preview = on;
            json!(on)
        }),
        "window.floatTools" => {
            let floating = match opt_bool(p, "floating") {
                Ok(on) => on,
                Err(e) => return Some(Err(e)),
            };
            let Some(tool) = s("tool") else { return Some(Err("tool (a tool id) is required".into())) };
            let toolbar = match crate::custom_toolbars::target(&app.ui, p) {
                Ok(t) => t,
                Err(e) => return Some(Err(e)),
            };
            crate::toolbar::float_group(app, &tool, floating, toolbar.as_deref()).map(Value::Bool)
        }
        _ => return None,
    };
    Some(r)
}

/// Pins or unpins a canvas bar (`{pinned?}`, none toggles). The bar settles it on its next pass: pinned where it
/// shows, or unpinned following its anchor from there.
fn pin_bar(place: &mut crate::canvas::bar_place::KeyedPlace, p: &Value) -> Result<Value, String> {
    opt_bool(p, "pinned").map(|pinned| {
        let pinned = pinned.unwrap_or(!place.place.pinned);
        place.place.pinned = pinned;
        json!(pinned)
    })
}

/// UI commands, part 6.
fn run_ui_part6(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let flag = |b: &mut bool| {
        *b = !*b;
        Ok(json!(*b))
    };
    let r = match id {
        id if let Some(why) = crate::application_frame::off_reason(app, id) => Err(why.into()),
        crate::application_frame::FRAME | crate::application_frame::BAR => crate::application_frame::run(app, id, p),
        "window.taskBar" => flag(&mut app.ui.task_bar),
        "window.pathfinder.compoundShapes" => flag(&mut app.ui.shape_modes_compound),
        "window.taskBar.pin" => pin_bar(&mut app.ui.task_bar_place, p),
        "window.taskBar.reset" => {
            app.ui.task_bar_place = Default::default();
            Ok(Value::Null)
        }
        // More Options › Bar Actions: one of the bar's actions or chips on or off.
        "window.taskBar.actions" => match (s("action").filter(|a| crate::canvas::is_task_bar_action(a)), opt_bool(p, "visible")) {
            (None, _) => {
                let ids = crate::canvas::TASK_BAR_ACTIONS.iter().map(|a| a.0).chain(crate::canvas::TASK_BAR_CHIPS);
                Err(format!("`action` must be one of {}", ids.collect::<Vec<_>>().join(", ")))
            }
            (_, Err(e)) => Err(e),
            (Some(action), Ok(visible)) => {
                let hidden = &mut app.ui.task_bar_hidden_actions;
                let visible = visible.unwrap_or_else(|| hidden.contains(&action));
                if visible {
                    hidden.remove(&action);
                } else {
                    hidden.insert(action.clone());
                }
                Ok(json!({ "action": action, "visible": visible }))
            }
        },
        // More Options › Reset Bar Actions: every action and chip shows again.
        "window.taskBar.resetActions" => Ok(json!(std::mem::take(&mut app.ui.task_bar_hidden_actions))),
        "window.quickPenToolbar" => flag(&mut app.ui.quick_pen_bar),
        "window.quickPenToolbar.pin" => pin_bar(&mut app.ui.quick_pen_bar_place, p),
        "window.quickPenToolbar.reset" => {
            app.ui.quick_pen_bar_place = Default::default();
            Ok(Value::Null)
        }
        "tool.quickPen.flipArc" => {
            // The toolbar uses the same flip target as C. Settle queued input first so the command
            // reports whether the flip was available when it ran.
            match app.session.finish_tool_edit() {
                Ok(reqs) => crate::canvas::apply_requests(app, Ok(reqs)),
                Err(e) => return Some(Err(e.to_string())),
            }
            let view = app.view_info();
            let key = vectorcraft_tools::ToolKey::Letter('c');
            let before = app.session.tool_key_toggle_state(key, view);
            if app.session.tool_id() != vectorcraft_tools::quickpen::ID || before.is_none() {
                return Some(Ok(json!(false)));
            }
            match app.session.tool_key(key, vectorcraft_tools::Mods::default(), view) {
                Ok(reqs) => {
                    crate::canvas::apply_requests(app, Ok(reqs));
                    Ok(json!(app.session.tool_key_toggle_state(key, view) != before))
                }
                Err(e) => Err(e.to_string()),
            }
        }
        "tool.quickPen.arcLarger" | "tool.quickPen.arcSmaller" => {
            // `]` or `[`, for Ctrl+wheel over the canvas: the arc size 15° larger or smaller. Input
            // held for an edit is finished first, as for Flip Arc. False, with nothing changed beyond
            // that, while the Quick Pen tool is not active, the step would leave 1° to 359°, or
            // the resized arc would leave the canvas.
            match app.session.finish_tool_edit() {
                Ok(reqs) => crate::canvas::apply_requests(app, Ok(reqs)),
                Err(e) => return Some(Err(e.to_string())),
            }
            if app.session.tool_id() != vectorcraft_tools::quickpen::ID {
                return Some(Ok(json!(false)));
            }
            let key =
                if id == "tool.quickPen.arcLarger" { vectorcraft_tools::ToolKey::BracketRight } else { vectorcraft_tools::ToolKey::BracketLeft };
            // A step changes the tool's size, or draws the arc again: as an edit between presses, or
            // as the preview of a drag (applied, or kept for the release with Real-time Drawing off).
            let state = |app: &VectorcraftApp| {
                let d = app.session.active();
                (
                    app.session.tool_options()["turn"].clone(),
                    d.map(|d| d.revision),
                    d.and_then(|d| d.interaction.as_ref()).and_then(|it| it.preview.clone()),
                )
            };
            let before = state(app);
            let view = app.view_info();
            match app.session.tool_key(key, vectorcraft_tools::Mods::default(), view) {
                Ok(reqs) => {
                    crate::canvas::apply_requests(app, Ok(reqs));
                    Ok(json!(state(app) != before))
                }
                Err(e) => Err(e.to_string()),
            }
        }
        "window.dock" => match app.ui_ctx.clone() {
            // Tab: hide the panels, the toolbars and the Control bar, or show what the last Tab
            // hid; the window's shell applies it in its next pass.
            Some(ctx) => {
                let hidden = crate::panel_docking::tab_hidden(app);
                request_chrome_toggle(&ctx, egui::ViewportId::ROOT, if hidden { ChromeToggle::ShowPanels } else { ChromeToggle::Panels });
                crate::panel_docking::note_tab(app);
                crate::panel_docking::invalidate_visibility(app);
                Ok(json!(hidden))
            }
            None => Err("no window".into()),
        },
        "window.panels" => match app.ui_ctx.clone() {
            // Shift+Tab: hide or show the panels, leaving the toolbars and the Control bar.
            Some(ctx) => {
                let hidden = craft::ui::shell::chrome_state(&ctx, egui::ViewportId::ROOT).panels_hidden;
                request_chrome_toggle(&ctx, egui::ViewportId::ROOT, if hidden { ChromeToggle::ShowPanels } else { ChromeToggle::PanelsKeepTools });
                crate::panel_docking::invalidate_visibility(app);
                if !hidden {
                    app.ui.open_panel = None;
                }
                Ok(json!(hidden))
            }
            None => Err("no window".into()),
        },
        "window.brightness" => match s("brightness").as_deref().and_then(Brightness::parse) {
            Some(b) => {
                app.ui.brightness = b;
                app.session.prefs.ui_brightness = b.id().into();
                app.canvas.key = None;
                app.canvas.isolation_frame = None;
                Ok(json!(b.id()))
            }
            None => Err("brightness must be dark|mediumDark|mediumLight|light".into()),
        },
        "window.newWindow" => crate::doc_windows::new_window(app),
        "window.arrange.cascade" => crate::doc_windows::cascade(app),
        "window.arrange.tile" => crate::canvas::tile(app, p),
        "window.arrange.floatInWindow" => crate::doc_windows::float_in_window(app, p),
        "window.arrange.floatAllInWindows" => crate::doc_windows::float_all(app),
        "window.arrange.consolidateAllWindows" if ["index", "view"].iter().any(|key| p.get(key).is_some_and(|v| !v.is_null())) => {
            crate::doc_windows::dock(app, p)
        }
        "window.arrange.consolidateAllWindows" => crate::canvas::consolidate(app),
        "window.nextDocument" => crate::chrome::step_document(app, true),
        "window.previousDocument" => crate::chrome::step_document(app, false),
        "tool.select" => match s("tool") {
            Some(t) if vectorcraft_tools::tool_info(&t).is_some() => app.try_select_tool(&t).map(|()| json!({"tool": app.session.tool_id()})),
            Some(t) => Err(format!("unknown tool `{t}`")),
            None => Err("missing `tool`".into()),
        },
        "tool.selectLastSelection" => {
            let id = app.session.last_selection_tool();
            let switched = if app.session.tool_id() == id { Ok(()) } else { app.try_select_tool(id) };
            switched.map(|()| json!({"tool": app.session.tool_id()}))
        }
        "tool.switchSelectionTools" => {
            if app.session.prefs.keep_drawing_tool_during_selection_hold
                && let Some(ctx) = app.ui_ctx.as_ref().filter(|ctx| ctx.input(|input| input.focused))
                && let Some(tool) = app.session.switch_lent_selection_tool(&crate::canvas::held_mods_for(app, ctx), true)
            {
                app.canvas.hover_cursor = None;
                return Some(Ok(json!({"tool": tool})));
            }
            let tool = if app.session.tool_id() == "selection" { "directSelection" } else { "selection" };
            app.try_select_tool(tool).map(|()| json!({"tool": app.session.tool_id()}))
        }
        crate::touch::TOGGLE_MODE => crate::touch::toggle_mode(app),
        crate::addons::pathtools::corner::COMMAND => crate::addons::pathtools::corner::open(app),
        crate::addons::pathtools::shared_edge::COMMAND => crate::addons::pathtools::shared_edge::open(app),
        crate::addons::pathtools::parallel_offset::TOOL_COMMAND => crate::addons::pathtools::parallel_offset::open(app),
        crate::addons::arrange::ZOOM => crate::addons::arrange::zoom(app),
        crate::addons::select::link_status::COMMAND => crate::addons::select::link_status::run(app, p),
        crate::addons::document::SAVE_COPY => crate::addons::document::save_copy(app, p),
        crate::addons::document::EXPORT_ALL => crate::addons::document::export_all(app, p),
        crate::addons::document::BATCH_TRACE => crate::addons::document::batch_trace(app, p),
        "tool.setOption" => app.session.set_tool_option_cmd(p),
        "effect.dialog" => crate::dialogs::open_effect_dialog(app, p),
        "ui.recolorDialog" => crate::dialogs::recolor::open(app, p),
        crate::panels::concept_vector::OPEN => crate::panels::concept_vector::open(app),
        crate::panels::concept_vector::GENERATE => crate::panels::concept_vector::generate_run(app),
        crate::panels::concept_vector::CANCEL => Ok(crate::panels::concept_vector::cancel_run(app)),
        "ui.cropImage" if !selected_image(app, |_| true) => Err("select an image".into()),
        "ui.cropImage" => app.try_select_tool(vectorcraft_tools::cropimage::ID).map(|()| json!({"tool": app.session.tool_id()})),
        "ui.paramDialog" => param_dialog(app, p),
        "effect.applyLast" => match app.last_effect.clone() {
            Some((e, params)) => app.run("effect.apply", json!({"effect": e, "params": params})),
            None => Err("no effect applied yet".into()),
        },
        "pathfinder.repeat" => crate::panels::pathfinder::repeat(app),
        "file.export.pdf" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::open_save_pdf(app, &json!({})),
        "file.export.pdf" => io::export_pdf(app, p.clone()),
        _ => return None,
    };
    Some(r)
}

/// `ui.paramDialog`: the parameter dialog of `command`. A missing, empty or unknown `command`, a `label` that is
/// neither a string nor null and `params` that are neither an object nor null are errors, and no dialog opens or closes.
/// A null `label` or `params` is treated as omitted.
fn param_dialog(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let cmd = match p.get("command") {
        None | Some(Value::Null) => return Err("missing `command`".into()),
        Some(Value::String(c)) if c.is_empty() => return Err("`command` must name a command".into()),
        Some(Value::String(c)) => c.clone(),
        Some(_) => return Err("`command` must be a string".into()),
    };
    let label = match p.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(l)) => Some(l.clone()),
        Some(_) => return Err("`label` must be a string".into()),
    };
    let fields = match p.get("params") {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err("`params` must be an object".into()),
    };
    // A plug-in command is known once the plug-ins still loading are installed, as `Session::execute` waits for them.
    let known = |cmd: &str| vectorcraft_engine::find_command(cmd).is_some() || UI_COMMANDS.iter().any(|c| c.0 == cmd);
    if !known(&cmd) && app.session.plugins_loading() && vectorcraft_engine::cmd::plugin::is_command_id(&cmd) {
        app.session.finish_plugin_loads();
    }
    if !known(&cmd) && !crate::panels::in_panel_menu(app, &cmd) {
        return Err(format!("unknown command `{cmd}`"));
    }
    // A plug-in command with parameters, given none or only `ids`, opens its own dialog: the manifest's rows at their
    // defaults, with Preview, as its menu item does.
    if vectorcraft_engine::cmd::plugin::is_command_id(&cmd)
        && let Some(opened) = crate::dialogs::plugin::try_open_command(app, &cmd, &Value::Object(fields.clone()))
    {
        return opened.map(|()| Value::Null);
    }
    // Create Object Mosaic… has a dialog of its own, opened on the selected image.
    if cmd == crate::dialogs::object_mosaic::COMMAND {
        return crate::dialogs::object_mosaic::open(app, p.get("params").unwrap_or(&Value::Null));
    }
    // Find and Replace has a dialog of its own, which stays open from match to match.
    if cmd == crate::dialogs::find_replace::COMMAND {
        return crate::dialogs::find_replace::open(app, &fields);
    }
    let label = label.unwrap_or_else(|| cmd.clone());
    crate::dialogs::command::open(app, &cmd, &label, fields)
}

/// UI commands, part 7.
fn run_ui_part7(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "help.about" => {
            crate::credits::open(app);
            Ok(Value::Null)
        }
        "help.checkForUpdates" => crate::updates_ui::check(app),
        "help.whatsNew" => crate::whats_new::open(app),
        "help.safeMode" => crate::dialogs::safe_mode::open(app),
        "help.copyTroubleshootingInfo" => crate::troubleshooting::copy(app),
        "help.commandPalette" => {
            crate::palette::toggle(app);
            Ok(Value::Null)
        }
        // A pick of it in the search is recorded and counted first, and then cleared with the rest.
        "help.clearRecentCommands" => {
            app.ui.recent_commands.clear();
            app.ui.command_uses = Default::default();
            Ok(Value::Null)
        }
        // Closing asks Save / Don't Save / Cancel for modified documents first (`unsaved`).
        // Without an `index`, the current window closes: one of several views of a document closes
        // without closing the document (Window › New Window).
        "file.close" => match opt_index(p, "index") {
            Err(e) => Err(e),
            Ok(Some(i)) => crate::unsaved::close(app, i),
            Ok(None) => {
                app.session.active_index()?;
                crate::doc_windows::close_current(app)
            }
        },
        "file.closeAll" => crate::unsaved::close_all(app, "closeAll"),
        "app.quit" => crate::unsaved::close_all(app, "quit"),
        "ui.swatchOptions" => match s("name") {
            Some(name) => crate::dialogs::swatch_options::open(app, &name),
            None => Err("missing `name`".into()),
        },
        "ui.newSwatch" => {
            let on = |k: &str| opt_bool(p, k).map(|on| on.unwrap_or(false));
            on("spot")
                .and_then(|spot| Ok((spot, on("global")?)))
                .and_then(|(spot, global)| crate::dialogs::new_swatch::open(app, spot, global, opt_text(p, "group")?))
        }
        "ui.newColorGroup" => color_group_swatches(p).and_then(|names| crate::dialogs::new_color_group::open(app, names)),
        "ui.colorGroupOptions" => crate::dialogs::color_group_options::open(app, p),
        "ui.colorPicker" => crate::dialogs::open_color_picker(app, p),
        "ui.sampleScreenColor" => crate::screen_color::start(app, p),
        "ui.graphicStyleOptions" => opt_text(p, "name").and_then(|name| crate::dialogs::graphic_style_options::open(app, name)),
        "ui.charStyleOptions" => match s("name") {
            Some(name) => crate::dialogs::char_style_options::open(app, &name),
            None => Err("missing `name`".into()),
        },
        "ui.charStyleOptions.resetPanel" => crate::dialogs::char_style_options::reset_panel(app),
        "ui.paraStyleOptions" => match s("name") {
            Some(name) => crate::dialogs::para_style_options::open(app, &name),
            None => Err("missing `name`".into()),
        },
        "ui.paraStyleOptions.resetPanel" => crate::dialogs::para_style_options::reset_panel(app),
        "ui.newCharStyle" => crate::panels::text_styles::open_new(app, crate::panels::text_styles::Kind::Char),
        "ui.newParaStyle" => crate::panels::text_styles::open_new(app, crate::panels::text_styles::Kind::Para),
        "ui.symbolOptions" => {
            let name = match opt_text(p, "name") {
                Ok(name) => name,
                Err(e) => return Some(Err(e)),
            };
            let edit = match opt_bool(p, "edit") {
                Ok(edit) => edit.unwrap_or(false),
                Err(e) => return Some(Err(e)),
            };
            let keep_art = match opt_bool(p, "keepArt") {
                Ok(keep) => keep.unwrap_or(false),
                Err(e) => return Some(Err(e)),
            };
            if edit || name.is_some() {
                if keep_art {
                    return Some(Err("`keepArt` applies only to a new symbol".into()));
                }
                crate::dialogs::symbol_options::open_edit(app, name)
            } else {
                crate::dialogs::symbol_options::open(app, keep_art)
            }
        }
        "ui.newBrush" => crate::dialogs::new_brush::open(app, p.get("ids").cloned()),
        "ui.brushOptions" => opt_text(p, "name").and_then(|name| crate::dialogs::brush_options::open(app, name)),
        "ui.brushObjectOptions" => crate::dialogs::brush_options::open_object(app),
        "tool.options" => match p.get("tool") {
            None | Some(Value::Null) => Err("missing `tool`".into()),
            Some(Value::String(t)) => crate::toolbar::open_options(app, t),
            Some(_) => Err("`tool` must be a string".into()),
        },
        "tool.settings" => crate::toolbar::run_settings(app, p),
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 8.
fn run_ui_part8(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "ui.colorGuideOptions" => {
            crate::dialogs::color_guide_options::open(app);
            Ok(Value::Null)
        }
        "ui.colorBalanceDialog" => {
            crate::dialogs::color_balance::open(app);
            Ok(Value::Null)
        }
        "ui.saturateDialog" => {
            crate::dialogs::saturate::open(app);
            Ok(Value::Null)
        }
        "ui.proofSetupDialog" => {
            crate::dialogs::proof_setup::open(app);
            Ok(Value::Null)
        }
        "ui.indexedColorDialog" => {
            crate::dialogs::indexed_color::open(app);
            Ok(Value::Null)
        }
        "window.swatchLibrary" => crate::panels::swatches::open_library(app, p),
        "window.pluginPanel" => crate::panels::plugin_panel::open_command(app, p),
        "window.swatchLibrary.other" => crate::panels::swatches::other_library(app, s("path")),
        "ui.saveSwatchLibrary" => {
            let names = p.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
            crate::dialogs::save_swatch_library::open(app, names.unwrap_or_default())
        }
        id if id.starts_with(crate::panels::swatches::USER_SLOT) => match crate::panels::swatches::user_library(app, id) {
            Some(l) => crate::panels::swatches::open_library(app, &json!({ "library": l.id })),
            None => Err("no such user library".into()),
        },
        "ui.mergeGraphicStyles" => {
            let names = p.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
            crate::dialogs::graphic_style_options::open_merge(app, names.unwrap_or_default())
        }
        "ui.tileEdgeColor" => crate::dialogs::tile_edge_color::open(app),
        "ui.layerOptions" => crate::dialogs::layer_options::open(app, p),
        "ui.layerDelete" => crate::panels::layers::delete(app, p),
        "ui.rename" => crate::panels::layers::rename(app, p),
        "ui.newLayer" => crate::dialogs::layer_options::open_new(app, p),
        "ui.newArtboard" => crate::dialogs::artboard_options::open_new(app),
        "artboard.selectAll" => crate::panels::artboards::select_all_command(app),
        "ui.layersPanelOptions" => crate::dialogs::layers_panel_options::open(app),
        "ui.navigatorPanelOptions" => crate::panels::navigator::set_options(app, p),
        "ui.attributesPanelOptions" => crate::panels::attributes::set_options(app, p),
        "ui.layersExpand" => crate::panels::layers::expand(app, p),
        "ui.layersFilter" => crate::panels::layers::set_filter(app, p),
        "ui.panelView" => crate::panels::set_view(app, p),
        "ui.flattenTransparencyDialog" => crate::dialogs::flatten::open(app),
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 9.
fn run_ui_part9(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "ui.flattenerPresetsDialog" => open_presets(app, p, |app, name| crate::dialogs::flattener_presets::open(app, name)),
        "ui.tracingPresetsDialog" => crate::dialogs::tracing_presets::open(app, p.get("selected")).map(|()| Value::Null),
        "ui.flattenerPreview" => crate::panels::flattener_preview::command(app, p),
        "ui.foldPreview" => crate::addons::packaging::preview::command(app, p),
        "ui.copyScriptConsole" => crate::panels::script_console::copy(app, p),
        "window.graphicStyleLibrary" => crate::panels::graphic_styles::open_library(app, p),
        "ui.libraryPanel" => crate::panels::library_panel::command(app, p),
        "ui.libraryPanel.locate" => crate::panels::library_panel::locate(app, p),
        "window.graphicStyleLibrary.other" => crate::panels::graphic_styles::other_library(app, s("path")),
        "ui.saveGraphicStyleLibrary" => {
            let names = p.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
            crate::dialogs::save_style_library::open(app, names.unwrap_or_default())
        }
        "ui.loadCharStyles" => crate::panels::text_styles::load(app, "charStyle.load", s("path")),
        "ui.loadParaStyles" => crate::panels::text_styles::load(app, "paraStyle.load", s("path")),
        "ui.loadAllStyles" => crate::panels::text_styles::load(app, "textStyle.loadAll", s("path")),
        id if id.starts_with(crate::panels::graphic_styles::USER_SLOT) => match crate::panels::graphic_styles::user_library(app, id) {
            Some(l) => crate::panels::graphic_styles::open_library(app, &json!({ "library": l.id })),
            None => Err("no such user library".into()),
        },
        "window.symbolLibrary" => crate::panels::symbols::open_library(app, p),
        "window.symbolLibrary.other" => crate::panels::symbols::other_library(app, s("path")),
        "ui.saveSymbolLibrary" => {
            let names = p.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
            crate::dialogs::save_symbol_library::open(app, names.unwrap_or_default())
        }
        id if id.starts_with(crate::panels::symbols::USER_SLOT) => match crate::panels::symbols::user_library(app, id) {
            Some(l) => crate::panels::symbols::open_library(app, &json!({ "library": l.id })),
            None => Err("no such user library".into()),
        },
        "window.brushLibrary" => crate::panels::brushes::open_library(app, p),
        "window.brushLibrary.other" => crate::panels::brushes::other_library(app, s("path")),
        "ui.saveBrushLibrary" => {
            let names = p.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
            crate::dialogs::save_brush_library::open(app, names.unwrap_or_default())
        }
        id if id.starts_with(crate::panels::brushes::USER_SLOT) => match crate::panels::brushes::user_library(app, id) {
            Some(l) => crate::panels::brushes::open_library(app, &json!({ "library": l.id })),
            None => Err("no such user library".into()),
        },
        _ => return None,
    };
    Some(r)
}

/// UI commands, part 10.
fn run_ui_part10(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "ui.expandDialog" => match opt_bool(p, "immediate") {
            Ok(Some(true)) => crate::dialogs::expand::expand_now(app),
            Ok(_) => crate::dialogs::expand::open(app),
            Err(e) => Err(e),
        },
        "ui.simplifyAuto" => crate::dialogs::simplify_slider::auto(app),
        "ui.simplifyMoreOptions" => crate::dialogs::simplify_slider::more_options(app),
        "ui.smoothAuto" => crate::dialogs::smooth_slider::auto(app),
        "ui.recolorUndo" => crate::dialogs::recolor::step(app, true),
        "ui.recolorRedo" => crate::dialogs::recolor::step(app, false),
        "ui.dialogReset" => crate::dialogs::host::reset_top(app),
        "attributes.openUrl" => crate::panels::attributes::open_url(app, p),
        "ui.javascriptFilesDialog" => crate::panels::svg_interactivity::files_dialog(app, p),
        "ui.svgFilterDialog" => crate::dialogs::svg_filter::open(app, p),
        "ui.importSvgFilter" => crate::dialogs::svg_filter::import_file(app),
        "ui.spotColors" => crate::dialogs::spot_colors::open(app),
        "ui.menuDialog" => {
            // As from the menu ([`invoke`]), the edit the tool computes on another thread first.
            let r = app.session.finish_tool_edit();
            crate::canvas::apply_requests(app, r);
            match s("command").as_deref() {
                Some(c) if crate::dialogs::envelope::opens(c) => crate::dialogs::envelope::open(app, c),
                c => c
                    .and_then(|c| open_menu_dialog(app, c))
                    .unwrap_or_else(|| Err("`command` must be a command whose menu item opens a dialog (see ui.menuDialog)".into())),
            }
        }
        "ui.widthPointEdit" => crate::dialogs::width_point::open(app, p),
        "ui.corners" => crate::dialogs::corners::open(app, p),
        "ui.hyphenation" => crate::dialogs::hyphenation::open(app),
        "ui.justification" => crate::dialogs::justification::open(app),
        "ui.tateChuYokoSettings" => crate::dialogs::tate_chu_yoko::open(app),
        "ui.warichuSettings" => crate::dialogs::warichu::open(app),
        "ui.colorGuideLimit" => crate::panels::color_guide::set_limit(app, p),
        "ui.colorPanel" => crate::panels::color::command(app, p),
        "ui.colorRgbPercent" => Ok(json!(crate::panels::color::switch_rgb_units(app))),
        "ui.colorWheel" => crate::panels::color_wheel::command(app, p),
        "ui.savePdfDialog" => crate::dialogs::open_save_pdf(app, p),
        crate::dialogs::save_pdf::SAVE_SUMMARY => crate::dialogs::save_pdf::save_summary(app, p),

        "file.exportAs" if p.get("format").is_some_and(|v| !v.is_string()) => Err("`format` must be a string".into()),
        "file.exportAs" if s("path").is_none() => {
            if let Err(e) = io::export::check_loss_answer(app, p, id, true) {
                return Some(Err(e));
            }
            if p.get("useArtboards").is_some_and(|v| !v.is_boolean()) {
                return Some(Err("`useArtboards` must be true or false".into()));
            }
            if p.get("range").is_some_and(|v| !v.is_string()) {
                return Some(Err("`range` must be a string".into()));
            }
            crate::dialogs::open_export_as(app, s("format").as_deref(), p).map(|()| Value::Null)
        }
        "file.exportAs" => io::export(app, s("format").as_deref(), s("path"), p),
        _ => return None,
    };
    Some(r)
}

/// Export As PNG without a `path`: asks for the file, then opens PNG Options with the options `p`. A wrong value of
/// `exportSelection`, `ppi` or `scale` is an error, and no file is asked for. In a saved step that plays, PNG Options opens
/// with a wrong `ppi` or `scale` too: the `scale` counts as left out, and the export refuses the `ppi` once it is confirmed.
fn pick_png_export(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let selection = opt_bool(p, io::EXPORT_SELECTION)? == Some(true);
    if !app.session.replaying() {
        check_png_resolution(p)?;
    }
    io::export::check_loss_answer(app, p, "file.export.png", true)?;
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    io::target_path(app, None, "png", move |app, path| {
        let f = vectorcraft_engine::cmd::fileio::format("png").ok_or("no PNG encoder")?;
        params["format"] = json!("png");
        params["path"] = json!(path);
        // No artboard named: the artboard in use rather than the first (#5502), or each one the
        // Artboard tool has selected, one file each.
        let named = ["useArtboards", "rect"].iter().chain(vectorcraft_engine::cmd::fileio::ARTBOARD_PARAMS.iter()).any(|k| !params[*k].is_null());
        let n = app.session.active().map_or(0, |d| d.doc.artboards.len());
        if !selection && !named && n > 0 {
            match crate::panels::artboards::picked(app, n).as_slice() {
                [i] => params["artboard"] = json!(i),
                several => {
                    params["artboards"] = json!(several);
                    params["useArtboards"] = json!(true);
                }
            }
        }
        crate::dialogs::open_raster_options_with_selection(app, f, params, selection);
        Ok(Value::Null)
    })
}

/// The `ppi` and the `scale` of `p` are numbers above 0 when they are given, and a `scale` without a `ppi` sets a resolution
/// ([`scale_ppi`](crate::dialogs::scale_ppi)).
fn check_png_resolution(p: &Value) -> Result<(), String> {
    for key in ["ppi", "scale"] {
        if let Some(value) = opt_number(p, key)?.filter(|value| *value <= 0.0) {
            return Err(format!("{key} must be a positive number, not {value}"));
        }
    }
    match (opt_number(p, "ppi")?, opt_number(p, "scale")?) {
        (None, Some(scale)) if crate::dialogs::scale_ppi(scale).is_none() => Err(format!("scale is too large for a resolution: {scale:e}")),
        _ => Ok(()),
    }
}

/// Opens the options dialog `open` of the export formats `ids` on the active document with the params `p`. A `format` in
/// `p` (an id or extension) that is none of `ids`, or that this build can't write, is an error, as is an
/// `exportSelection` that is not true or false, and nothing opens.
fn open_export_options(app: &mut VectorcraftApp, p: &Value, ids: &[&str], open: fn(&mut VectorcraftApp, &Value)) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document".into());
    }
    if let Some(asked) = opt_text(p, "format")? {
        let f = vectorcraft_engine::cmd::fileio::writable_format(Some(asked), None)?;
        if !ids.contains(&f.id) {
            return Err(format!("`format` must be {} here, not `{asked}`", ids.join(" or ")));
        }
    }
    opt_bool(p, io::EXPORT_SELECTION)?;
    open(app, p);
    Ok(Value::Null)
}

/// UI commands, part 11.
fn run_ui_part11(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "ui.fileInfoDialog" => crate::dialogs::file_info::open(app),
        "ui.rasterEffectsSettingsDialog" => crate::dialogs::raster_effects::open(app),
        "ui.effectGalleryDialog" => crate::dialogs::effect_gallery::open(app, p),
        "ui.threeDMaterials" => crate::panels::three_d::open_materials(app),
        "ui.pdfPresetsDialog" => open_presets(app, p, |app, name| crate::dialogs::pdf_presets::open(app, name)),
        "ui.pdfPresetDialog" => crate::dialogs::open_pdf_preset(app, p),
        // Save for Office Documents…: its dialog; with options, pick the file (or write `path`).
        "document.exportForOffice" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::office_export::open(app),
        "document.exportForOffice" => io::save_command_output(app, id, "png", p.clone(), |_, path| Ok(json!({ "path": path }))),
        "ui.dxfOptionsDialog" => open_export_options(app, p, &["dxf", "dwg"], crate::dialogs::dxf_options::open),
        "links.editOriginal" => crate::panels::links::open_file(app, p, false),
        "links.reveal" => crate::panels::links::open_file(app, p, true),
        "links.copyInfo" => crate::panels::links::copy_info(app, p),
        "ui.placementOptionsDialog" => crate::dialogs::placement_options::open(app, p),
        "ui.relinkDialog" => crate::dialogs::relink::open(app, p),
        "ui.findLinksInFolder" => crate::dialogs::find_links::find_in_folder_command(app, s("folder"), p.get("ids")),
        "ui.packageDialog" => crate::dialogs::package::open(app),
        "ui.cutDialog" => crate::dialogs::cut::open(app),
        "ui.cutDryRun" => crate::dialogs::cut::dry_run(app),
        crate::panels::actions::RENAME_ACTION => crate::panels::actions::rename_action(app, p),
        crate::panels::actions::INCLUDE_STEPS => crate::panels::actions::include_steps(app, p),
        crate::panels::actions::STEP_DIALOGS => crate::panels::actions::set_step_dialogs(app, p),
        crate::panels::actions::NEW_ACTION => crate::panels::actions::new_action(app, p),
        crate::panels::actions::ACTION_OPTIONS => crate::panels::actions::action_options(app, p),
        crate::panels::actions::PLAY_ACTION => crate::panels::actions::play_action(app, p),
        crate::panels::actions::PLAY_AT => crate::panels::actions::play_at(app, p),
        crate::panels::actions::BUTTON_MODE => crate::panels::actions::button_mode(app, p),
        crate::panels::actions::PLAYBACK_OPTIONS => crate::panels::actions::playback_options(app, p),
        crate::panels::actions::START_RECORDING => crate::panels::actions::record(app, p),
        crate::panels::actions::STOP_RECORDING => crate::panels::actions::stop(app, p),
        crate::panels::actions::INSERT_STOP => crate::panels::actions::insert_stop(app, p),
        crate::panels::actions::INSERT_MENU_ITEM => crate::panels::actions::insert_menu_item(app, p),
        crate::panels::actions::INSERT_SELECT_PATH => crate::panels::actions::insert_select_path(app, p),
        crate::panels::actions::INSERT_SELECT_OBJECT => crate::panels::actions::insert_select_object(app, p),
        crate::panels::actions::CONTINUE_PLAYBACK => crate::panels::actions::continue_playback(app, p),
        crate::panels::actions::DELETE_STEP => crate::panels::actions::delete_step(app, p),
        crate::panels::actions::MOVE_STEP => crate::panels::actions::move_step(app, p),
        "ui.batchDialog" => {
            let index = |k: &str| opt_index(p, k).map(|i| i.unwrap_or(0));
            index("set").and_then(|set| Ok((set, index("action")?))).and_then(|(set, action)| crate::dialogs::action_batch::open(app, set, action))
        }
        crate::panels::actions::SAVE_SET => crate::panels::actions::save_set(app, p),
        crate::panels::actions::LOAD_SET => crate::panels::actions::load_set(app, p),
        crate::panels::actions::REPLACE_SET => crate::panels::actions::replace_set(app, p),
        crate::panels::actions::DELETE_SETS => crate::panels::actions::delete_sets(app, p),
        crate::panels::actions::DUPLICATE => crate::panels::actions::duplicate(app, p),
        crate::panels::actions::RESET => crate::panels::actions::reset(app, p),
        crate::panels::actions::CLEAR => crate::panels::actions::clear(app, p),
        "ui.shortcutImportDialog" => crate::dialogs::shortcut_import::command(app, p),
        _ => return None,
    };
    Some(r)
}

/// Collects the selected objects as assets (`assets.add`), one per object when `multiple` or else one of them all, and
/// opens Export for Screens on its Assets tab with them checked → `{assets: [asset id…]}`. An error, with no dialog,
/// when nothing is selected.
fn export_selection_as_assets(app: &mut VectorcraftApp, multiple: bool) -> Result<Value, String> {
    let r = app.run("assets.add", json!({ "multiple": multiple }))?;
    let ids: Vec<u64> = r["assets"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    crate::dialogs::open_export_for_screens_assets(app, Some(&ids));
    Ok(json!({ "assets": ids }))
}

/// UI commands, part 12.
fn run_ui_part12(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let r = match id {
        "file.showPackage" => crate::dialogs::package::show_package(app, p),
        "docInfo.save" => crate::panels::doc_info::save_report(app, p),
        // Slice Options… and Divide Slices…: their dialogs, on the selected slices.
        "object.slice.options" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::slices::open_options(app),
        "object.slice.divide" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::slices::open_divide(app),
        "ui.epsOptionsDialog" => open_export_options(app, p, &["eps"], crate::dialogs::eps_options::open),
        "ui.hpglOptionsDialog" => open_export_options(app, p, &["hpgl"], crate::dialogs::hpgl_options::open),
        // Save for Web: its dialog; with settings, write the files.
        "file.saveForWeb" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::save_for_web::open(app),
        "file.saveForWeb" => crate::dialogs::save_for_web::save(app, p.clone()),
        "file.saveForWeb.browser" => crate::dialogs::save_for_web::browser_preview(app, p),
        // File → Export Selection…: collect as one asset or one per object, shown checked on
        // Export for Screens' Assets tab. The preference supplies an omitted multiple parameter.
        "file.exportSelection" => {
            let multiple = match opt_bool(p, "multiple") {
                Ok(Some(multiple)) => multiple,
                // Keep the existing meaning of an explicit null (one combined asset).
                Ok(None) => p.get("multiple").is_none() && app.session.prefs.export_selection_per_object,
                Err(e) => return Some(Err(e)),
            };
            export_selection_as_assets(app, multiple)
        }
        // File → Export Selection as Multiple Assets…: one asset per object, whatever the preference says.
        "file.exportSelectionMultiple" => export_selection_as_assets(app, true),
        // Object › Collect for Export and the Layers panel's entries: the new assets shown in Asset Export.
        "ui.collectForExport" => crate::panels::asset_export::collect_and_show(app, p),
        "css.copy" => crate::panels::css_properties::copy(app, p),
        "css.exportFile" => crate::panels::css_properties::export_file(app, p),
        // File → Print…: its dialog; with params, print (or save the job as a PDF) without it.
        "file.print" if p.as_object().is_none_or(|o| o.is_empty()) => crate::dialogs::print::open(app),
        "file.print" => crate::print::run(app, p),
        "print.printers" => Ok(crate::print::printers(app)),
        "print.printerOptions" => crate::print::printer_options(app, p),
        "print.printerSetup" => {
            let printer = s("printer").filter(|n| !n.is_empty());
            match app.services.print.as_mut() {
                Some(service) => service.setup(printer.as_deref()).map(|sheet| crate::print::sheet_json(&sheet)),
                None => Err("printing isn't available here".into()),
            }
        }
        _ => return None,
    };
    Some(r)
}

/// Opens a preset manager with its `open` on the preset `{selected?}` names. A value that names no preset is an error.
fn open_presets(app: &mut VectorcraftApp, p: &Value, open: fn(&mut VectorcraftApp, Option<&str>) -> Result<(), String>) -> Result<Value, String> {
    open(app, opt_text(p, "selected")?).map(|()| Value::Null)
}

/// Reads the swatch names for a new color group. Omission or null gives an empty list.
fn color_group_swatches(p: &Value) -> Result<Vec<String>, String> {
    Ok(opt_texts(p, "swatches")?.unwrap_or_default().into_iter().map(str::to_owned).collect())
}

/// UI commands, part 13.
fn run_ui_part13(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let r = match id {
        "ui.printPresetsDialog" => open_presets(app, p, crate::dialogs::print_presets::open),
        "ui.printPresetDialog" => crate::dialogs::print::open_preset(app, p),
        "plugin.dialog" => crate::dialogs::plugin::open(app, p),
        crate::dialogs::plugin::EDIT_COMMAND => crate::dialogs::plugin::open_edit(app, p),
        crate::dialogs::plugin::APPLY_LAST => crate::dialogs::plugin::apply_last(app),
        crate::dialogs::plugin::LAST => crate::dialogs::plugin::open_last(app),
        "ui.installPlugin" => io::install_plugin(app, p),
        crate::dialogs::failed_plugins::COMMAND => crate::dialogs::failed_plugins::open(app),
        "plugin.cancelRuns" => Ok(crate::plugin_runs::cancel_all(app)),
        "plugin.hideRuns" => Ok(crate::plugin_runs::hide_all(app)),
        "imageTrace.cancelRuns" => Ok(crate::trace_runs::cancel_all(app)),
        "imageTrace.hideRuns" => Ok(crate::trace_runs::hide_all(app)),
        "retype.cancelSearch" => Ok(crate::retype_runs::cancel(app)),
        "ui.checkScript" => crate::dialogs::script_check::command(app, p),
        "ui.runScript" => crate::dialogs::script_run::command(app, p),
        crate::scripts_menu::COMMAND => crate::scripts_menu::run(app, p),
        "ui.perspectiveGridDialog" => crate::dialogs::perspective_grid::open(app),
        "ui.perspectivePresetsDialog" => open_presets(app, p, |app, name| crate::dialogs::perspective_presets::open(app, name)),
        "ui.savePerspectivePreset" => crate::dialogs::perspective_grid::open_save(app),
        id if id.starts_with(crate::dialogs::perspective_presets::SLOT) => match crate::dialogs::perspective_presets::slot_preset(app, id) {
            Some(name) => app.run("perspective.grid.preset", json!({ "name": name })),
            None => Err("no such perspective grid preset".into()),
        },
        "ui.blendOptions" => crate::dialogs::blend_options::open(app),
        "ui.livePaintGapOptions" => crate::dialogs::live_paint_gaps::open(app),
        "ui.perspectivePlane" => crate::dialogs::perspective_plane::open(app, p),
        crate::dialogs::check_spelling::COMMAND => crate::dialogs::check_spelling::open(app),
        "ui.findAndReplace" => {
            let empty = serde_json::Map::new();
            crate::dialogs::find_replace::open(app, &empty)
        }
        "ui.retype" => crate::panel_docking::reveal_panel(app, crate::panels::retype::ID),

        _ => return None,
    };
    Some(r)
}

/// `view.goToArtboard`: make artboard `index` (a number, or first / previous / next / last from
/// the current one) active, synchronizing the Artboard tool when in use, and fit it in the window.
fn go_to_artboard(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let n = app.session.active().map(|d| d.doc.artboards.len()).ok_or("no document open")?;
    let last = n.checked_sub(1).ok_or("the document has no artboards")?;
    let current = app.view().map_or(0, |v| v.artboard).min(last);
    let to = match p.get("index") {
        Some(Value::String(s)) => match s.as_str() {
            "first" => 0,
            "previous" => current.saturating_sub(1),
            "next" => current + 1,
            "last" => last,
            other => return Err(format!("index must be a number or first, previous, next or last, not `{other}`")),
        },
        Some(v) => v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or("index must be a number or first, previous, next or last")?,
        None => return Err("missing index".into()),
    }
    .min(last);
    crate::panels::artboards::select(app, to);
    app.request_view(ViewRequest::Command(ViewCommands::FitArtboard), None);
    Ok(json!({ "index": to }))
}
