use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;

use super::state::{SUBJECT_COMMANDS, has_subject, waits_for_ime};
use super::{Value, VectorcraftApp, json};
use crate::panels::run_or_report;

/// What a menu click runs: items whose label ends with "…" and that carry default params open a
/// generic parameter dialog (fields = the defaults) instead of running immediately. A script of the
/// Scripts folder runs, whatever its name ends with, and so does a proof setup saved in the Proof
/// Setups folder. A plug-in command's item runs its command, which opens the plug-in's own dialog, and
/// so does an Edit › Edit Colors › Recolor with Preset item. An Edit › Recorded Operations row plays its entry.
pub fn click_target(label: &str, id: &str, p: &Value) -> (String, Value) {
    let dialog = label.ends_with('…')
        && p.as_object().is_some_and(|o| !o.is_empty())
        && !vectorcraft_engine::cmd::plugin::is_command_id(id)
        && !matches!(
            id,
            "effect.dialog"
                | "edit.preferences"
                | "window.panel"
                | "window.brightness"
                | "view.screenMode"
                | "plugin.dialog"
                | "ui.recolorDialog"
                | crate::scripts_menu::COMMAND
                | crate::dialogs::proof_setup::LOAD
                | crate::panels::action_studio::PLAY_ENTRY
        );
    if dialog {
        return ("ui.paramDialog".into(), json!({"command": id, "label": label.trim_end_matches('…'), "params": p}));
    }
    (id.to_string(), if p.is_null() { json!({}) } else { p.clone() })
}

/// The dialog of command `id` that shows the selection's current values (its query): its heading
/// and the queried values it doesn't show. Type on a Path Options leaves the brackets where they
/// are. Color Mask opens on the selected image's mask settings (the defaults without one).
fn queried_dialog(id: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match id {
        // Whether the text overflows, and Shrink Text's factor, are read-only facts.
        "text.areaOptions" => ("Area Type Options", &["overflow", "fitScale"]),
        "type.pathOptions" => ("Type on a Path Options", &["start", "end"]),
        crate::addons::image::COLOR_MASK => ("Color Mask", &["masked"]),
        _ => return None,
    })
}

/// Opens the dialog the menu item of command `id` opens, as the reference app's does; `None` when `id`'s
/// item opens none.
pub(super) fn open_menu_dialog(app: &mut VectorcraftApp, id: &str) -> Option<Result<Value, String>> {
    if crate::dialogs::object_dialogs::open_from_menu(app, id) {
        return Some(Ok(Value::Null));
    }
    if id == crate::dialogs::guide_grid::CMD {
        crate::shortcuts::switches::end_views(app, &["view.guides", "view.trimView"]);
        if app.ui.view.trim_view {
            return Some(Err(super::TRIM_VIEW_HIDES.into()));
        }
        crate::io::remember_active_artboard(app);
        return Some(crate::dialogs::guide_grid::open(app));
    }
    if let Some(opened) = crate::addons::dialogs::open_from_menu(app, id) {
        return Some(opened);
    }
    if crate::dialogs::variables::opens(id) {
        crate::dialogs::variables::open(app, id, None);
        return Some(Ok(Value::Null));
    }
    Some(match id {
        crate::dialogs::paired_pdf::CMD => crate::dialogs::paired_pdf::open(app),
        crate::dialogs::halftone::CMD => crate::dialogs::halftone::open(app),
        crate::dialogs::rearrange_artboards::CMD => crate::dialogs::rearrange_artboards::open(app),
        crate::dialogs::rename_artboards::CMD => crate::dialogs::rename_artboards::open(app),
        crate::dialogs::smart_punctuation::COMMAND => crate::dialogs::smart_punctuation::open(app),
        // These three open on the document's own fonts or sets, to edit before OK sets them.
        crate::dialogs::composite_fonts::COMMAND => crate::dialogs::composite_fonts::open(app),
        crate::dialogs::kinsoku_sets::COMMAND => crate::dialogs::kinsoku_sets::open(app),
        crate::dialogs::mojikumi_sets::COMMAND => crate::dialogs::mojikumi_sets::open(app),
        // Set Fold Angle… opens on the angle the selected fold lines fold at, and says why while it can change none.
        crate::addons::packaging::SET_FOLD_ANGLE => crate::addons::packaging::open_dialog(app),
        // Create Font shows the progress of the run and its result.
        vectorcraft_engine::font_auto_kern::COMMAND if app.session.active().is_some() => {
            crate::font_studio::auto_kern::open(app);
            Ok(Value::Null)
        }
        _ => return None,
    })
}

/// Invoke a menu/command id with UI side effects (dialogs for "…" commands that need input).
/// Object › Graph › Type… or Data… (`id`): its dialog, with the selected graph's current values
/// (the command's query).
pub(crate) fn graph_dialog(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    // Graph Data: the worksheet.
    if id == "graph.setData" {
        return crate::dialogs::graph_data::open(app);
    }
    crate::dialogs::graph_type::open(app)
}

/// Runs a UI action, opening its dialog when it needs input. Menu, shortcut, and palette callers check availability
/// before dispatch. A panel can edit a covered document and bring it back into view.
pub fn invoke(app: &mut VectorcraftApp, id: &str, p: Value) {
    let id = if id == "file.recentFiles" { "app.home" } else { id };
    if waits_for_ime(app, id) {
        return;
    }
    // Type › Font and Type › Size choose for new type with no type selected.
    let font_or_size = p.as_object().is_some_and(|o| !o.is_empty() && o.keys().all(|k| k == "font" || k == "size"));
    let id = if id == "text.setStyle" && font_or_size { crate::panels::character::type_row_command(app) } else { id };
    // A command chosen while the tool computes an edit on another thread (a Shape Builder merge)
    // comes after it: the edit is applied first, so the command's dialog, or the app's own dialog
    // (Recolor Artwork), opens on the art as the gesture left it.
    crate::unsaved::finish_tool_edit(app);
    // So do the plug-ins the launch is still loading, for a command chosen meanwhile that the
    // engine holds until they install (a plug-in's own command, one that may edit); view commands
    // and queries go ahead.
    if vectorcraft_engine::waits_for_plugin_loads(id) {
        app.session.finish_plugin_loads();
    }
    // A dialog that writes the document out opens on type laid out in the installed fonts.
    let _fonts = match app.finish_fonts_for(id) {
        Ok(fonts) => fonts,
        Err(e) => return app.status(e),
    };
    // A filter plug-in needs an active document.
    if id == "plugin.dialog" && app.session.active().is_none() {
        return;
    }
    if SUBJECT_COMMANDS.contains(&id)
        && p.get("ids").is_none_or(|ids| ids.as_array().is_some_and(Vec::is_empty))
        && p.get("id").is_none()
        && !has_subject(app)
    {
        return;
    }
    // The Artboard tool's Rearrange (its canvas menu) opens Rearrange for the artboards it lists,
    // whose OK waits for a click on the canvas.
    if id == "artboard.rearrange"
        && let Some(indices) = crate::dialogs::rearrange_artboards::menu_indices(&p)
    {
        crate::dialogs::rearrange_artboards::open_selected(app, &indices);
        return;
    }
    // Params first: some dialogs' fields take a look through the session (Move's last move).
    if p.as_object().is_none_or(|o| o.is_empty())
        && let Some(opened) = open_menu_dialog(app, id)
    {
        if let Err(e) = opened {
            app.status(e);
        }
        return;
    }
    // A plug-in command with parameters asks for them, from its menu item, its shortcut or a
    // context menu (which gives only `ids`).
    if crate::dialogs::plugin::open_command(app, id, &p) {
        return;
    }
    if open_view_dialog(app, id, &p) || open_repeat_dialog(app, id, &p) || open_object_dialog(app, id, &p) {
        return;
    }
    // Help links: the command returns the URL; a menu click opens it (agents just get the URL).
    if matches!(id, "help.discord" | "help.website" | "help.appPage" | "help.github") {
        app.open_link(id);
        return;
    }
    // Object → Align aligns to what the align buttons align to, unless the call names `to`. With
    // anchors selected (Direct Selection) it sends its params unchanged, and the points align to
    // their own bounds.
    let mut p = if id == "object.align" { crate::panels::align::menu_align_params(app, p) } else { p };
    // Change Case changes the characters the Type tool selects, not its whole object (#8521).
    let mut case_selection = None;
    if id == "type.changeCase" && p.is_object() && ["id", "ids", "start", "end"].iter().all(|k| p.get(k).is_none()) {
        match crate::panels::character::text_editing_kept(app) {
            // After Select All in threaded text the Type tool selects the whole story: every frame
            // changes, in thread order (#8521).
            Ok(Some(_)) if let Some(frames) = crate::panels::character::text_story(app) => {
                p["ids"] = json!(frames.iter().map(|f| f.0).collect::<Vec<_>>());
                p[TYPE_SELECTION] = json!(true);
            }
            Ok(Some((text, a, b))) if a != b => {
                p["id"] = json!(text.0);
                p["start"] = json!(a.min(b));
                p["end"] = json!(a.max(b));
                p[TYPE_SELECTION] = json!(true);
                let before = app.session.active().map_or(0, |st| story_start(crate::panels::character::command_text_doc(st), text));
                case_selection = Some((text, a.min(b), before));
            }
            Ok(_) => {}
            Err(e) => return app.status(e),
        }
    }
    // Image Trace traces off the UI thread, with its progress (#3098).
    if matches!(id, "imageTrace.make" | "imageTrace.makeAndExpand") {
        if let Err(e) = crate::trace_runs::start(app, id, p, false) {
            app.status(e);
        }
        return;
    }
    // Retype and Find Matching Fonts read the installed fonts off the UI thread, with their
    // progress; Find more font matches lists what the last search found at once, and before any
    // search it is a new one.
    let new_search = match p.get("more") {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => true,
        Some(serde_json::Value::Bool(true)) => !app.ui.retype.searched,
        Some(_) => false,
    };
    if id == "type.retype" || (id == "retype.find" && new_search) {
        let r = if id == "type.retype" { crate::retype_runs::start(app, id, p, false) } else { crate::panels::retype::find_in_background(app, &p) };
        if let Err(e) = r {
            app.status(e);
        }
        return;
    }
    if let Some(r) = crate::panels::artboards::run_menu_item(app, id, &p) {
        if let Err(e) = r {
            app.status(e);
        }
        return;
    }
    // Check Fold Lines shows its summary and lists its issues in the Fold Lines panel.
    if id == crate::addons::packaging::CHECK {
        crate::addons::packaging::check(app, p);
        return;
    }
    // Embed Image, Update Link and Update Changed Links read the files they need off the UI thread first.
    if crate::panels::links::run_menu_item(app, id, &p) {
        return;
    }
    // A Paste the user gives decodes a bitmap off the UI thread ([`crate::placing::adopt_for_paste`]).
    app.placing.for_user = id.starts_with("edit.paste");
    let r = app.run(id, p);
    app.placing.for_user = false;
    if let (Ok(done), Some(selected)) = (&r, case_selection) {
        keep_case_selection(app, selected, done);
    }
    if let Err(e) = r {
        if e.contains(vectorcraft_engine::OFF_DRAWING_AREA_ERR) {
            crate::dialogs::confirm::tell(app, &e, "");
        }
        // The command runner records the status update for Use Profile Defaults.
        if id != "file.newProfiles.applyDefaults" {
            app.status(e);
        }
    } else if matches!(id, "object.pattern.make" | "object.pattern.edit") {
        app.ui.open_panel = Some("patternOptions".into());
    }
}

/// After Change Case on the characters the Type tool selects in `text`, from `start`, the Type tool
/// keeps those characters selected, up to the `end` the command `done` gives: a case can be longer or
/// shorter in bytes (`ſ` upper case is `S`), and in threaded text characters after the selection
/// flow into or out of the frame, so the old end would cover other characters. `before` is the
/// bytes of the story's text in the frames before `text` before the change. The changed characters
/// are found again from their place in the story, since the change can also flow them, or the
/// characters before them, into another frame: the Type tool then edits the frame that holds the
/// first of them, and selects them up to that frame's end. The anchor stays at the end of the
/// selection it was at (#8521). In the same frame it moves only the selection (`select`, from the
/// anchor to the caret), so the tool still knows the text it edits and Undo leaves a caret, as after
/// any change.
fn keep_case_selection(app: &mut VectorcraftApp, (text, start, before): (vectorcraft_doc::NodeId, usize, usize), done: &Value) {
    let Some(end) = done.get("end").and_then(Value::as_u64).and_then(|e| usize::try_from(e).ok()) else { return };
    let end = end.max(start);
    let o = app.session.tool_options();
    if o.get("editing").and_then(Value::as_u64) != Some(text.0) {
        return;
    }
    let backward = o.get("anchor").and_then(Value::as_u64) > o.get("caret").and_then(Value::as_u64);
    select_in_story(app, text, before + start, end - start, backward);
}

/// The Type tool, editing frame `text`, selects the `bytes` bytes of its story's text from byte
/// `at_story`, up to the end of the frame that holds the first of them, with the anchor at the end
/// when `backward`. It edits that frame when it can enter it.
pub(crate) fn select_in_story(app: &mut VectorcraftApp, text: vectorcraft_doc::NodeId, at_story: usize, bytes: usize, backward: bool) {
    let Some((frame, at, len)) = app.session.active().and_then(|st| story_place(&st.doc, text, at_story)) else { return };
    let (start, end) = (at, (at + bytes).min(len));
    let (anchor, caret) = if backward { (end, start) } else { (start, end) };
    if frame == text {
        app.session.set_tool_option("select", &json!({"start": anchor, "end": caret}));
        return;
    }
    let Some(st) = app.session.active() else { return };
    let in_selection =
        |st: &vectorcraft_engine::DocState| std::iter::successors(Some(frame), |f| st.doc.parent_of(*f)).any(|f| st.selection.contains(f));
    let selected = in_selection(st);
    // A frame the Type tool cannot enter (hidden, locked, on a locked artboard, or outside the group
    // in isolation mode) is not edited: the tool keeps a caret in `text`, at the side the
    // characters flowed out of.
    let side = match st.doc.node(text).map(|n| &n.kind) {
        Some(vectorcraft_doc::NodeKind::Text(t)) if at_story >= story_start(&st.doc, text) => t.plain_text().len(),
        _ => 0,
    };
    let enterable = st.doc.is_editable_with(&st.doc.locked_artboards(), frame)
        && st.isolation.is_none_or(|group| st.doc.ancestry(frame).is_some_and(|a| a.contains(&group)));
    if !enterable {
        app.session.set_tool_option("select", &json!({"start": side, "end": side}));
        return;
    }
    // Another frame: the Type tool edits it, and it is selected, as a click in it selects it, with
    // `select.set`, so an action being recorded selects it too. When it is selected already, the
    // selection stays as it is (its key object too), and the query `text.getRange` of no
    // characters runs instead. After either command the Type tool takes the frame's text, so Undo
    // leaves a caret in it.
    app.session.set_tool_option("textSelection", &json!({"editing": frame.0, "anchor": anchor, "caret": caret}));
    let r = if selected {
        app.run("text.getRange", json!({"id": frame.0, "start": start, "end": start}))
    } else {
        app.run("select.set", json!({"ids": [frame.0]}))
    };
    if r.is_err() || !app.session.active().is_some_and(in_selection) {
        // The selection could not change (an action being recorded is full): the Type tool goes
        // back to `text`, with the caret where the characters left it.
        app.session.set_tool_option("textSelection", &json!({"editing": text.0, "anchor": side, "caret": side}));
    }
    if let Err(e) = r {
        app.status(e.to_string());
    }
}

/// The bytes of the text of the frames before frame `id` in its story ([`Document::story_of`]).
///
/// [`Document::story_of`]: vectorcraft_doc::Document::story_of
pub(crate) fn story_start(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> usize {
    doc.story_of(id)
        .into_iter()
        .take_while(|f| *f != id)
        .filter_map(|f| match doc.node(f).map(|n| &n.kind) {
            Some(vectorcraft_doc::NodeKind::Text(t)) => Some(t.plain_text().len()),
            _ => None,
        })
        .sum()
}

/// The frame of the story of text `id` that holds byte `at` of the story's text, with that byte in
/// the frame and the length of the frame's text; at the end of the story, the last frame and its end.
fn story_place(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId, at: usize) -> Option<(vectorcraft_doc::NodeId, usize, usize)> {
    let mut start = 0;
    let mut last = None;
    for f in doc.story_of(id) {
        let Some(vectorcraft_doc::NodeKind::Text(t)) = doc.node(f).map(|n| &n.kind) else { continue };
        let len = t.plain_text().len();
        if at < start + len {
            return Some((f, at - start, len));
        }
        start += len;
        last = Some((f, len, len));
    }
    last.filter(|_| at == start)
}

pub(crate) type SnappingOptionsOpener = fn(&mut VectorcraftApp) -> Result<(), String>;

/// Returns the function that opens the snapping options dialog for `id`.
pub(crate) fn snapping_options_opener(id: &str) -> Option<SnappingOptionsOpener> {
    match id {
        "view.snapToPixel.options" => Some(|app| crate::dialogs::pixel_snap_options::open(app)),
        "view.snapToGlyph.options" => Some(|app| crate::dialogs::glyph_snap_options::open(app)),
        _ => None,
    }
}

/// Reports why a set of construction guide angles or a step of the angle ticks cannot be chosen, and asks for the set or
/// the rotation step when none is given. Returns whether it handled the command.
fn open_guide_angles(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    // A shortcut also runs a dimmed row: it says why its angles can't be chosen, and they stay as they are.
    if let Some(why) = super::smart_guides::off_reason(&app.session.prefs, id) {
        app.status(why);
        return true;
    }
    if !p.as_object().is_none_or(|o| o.is_empty()) {
        return false;
    }
    // Construction Guide Angles with no set, as the command palette and a toolbar button run it, asks for the set the
    // same way, and so do the rotation steps, whose submenus have a row for it.
    let Some(dialog) = super::smart_guides::dialog(&app.session.prefs, id) else { return false };
    run_or_report(app, "ui.paramDialog", dialog);
    true
}

/// Opens the dialogs for Envelope, Variables, Pathfinder, snapping options, type, graph and View commands, Playback
/// Options and AI Integrations without params, and handles the guide angles ([`open_guide_angles`]). Returns whether it
/// handled the command.
fn open_view_dialog(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    // Envelope Distort: Warp Options, Envelope Mesh and Envelope Options, from the selection.
    if crate::dialogs::envelope::opens(id) && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::envelope::open(app, id) {
            app.status(e);
        }
        return true;
    }
    // Variables (data merge): a name and a kind, a name and a row of values.
    if crate::dialogs::variables::opens(id) && p.as_object().is_none_or(|o| o.is_empty()) {
        crate::dialogs::variables::open(app, id, None);
        return true;
    }
    // Pathfinder Options: a dialog with the current options.
    if id == "object.pathfinder.options" && p.as_object().is_none_or(|o| o.is_empty()) {
        crate::dialogs::pathfinder_options::open(app);
        return true;
    }
    // Pixel Snapping Options and Snap to Glyph Options: dialogs with the current options.
    if p.as_object().is_none_or(|o| o.is_empty())
        && let Some(open) = snapping_options_opener(id)
    {
        if let Err(e) = open(app) {
            app.status(e);
        }
        return true;
    }
    // Area Type Options and Type on a Path Options: dialogs with the selected type's current
    // values (the command's query), less those the dialog leaves alone. The open dialog's preview goes
    // first, so the values are the type's own; when the query fails, that dialog previews again.
    if let Some((label, hidden)) = queried_dialog(id)
        && p.as_object().is_none_or(|o| o.is_empty())
    {
        crate::dialogs::command::cancel_open_preview(app);
        // The colors are asked for in the space that the dialog shows them in, and the dialog opens with that space.
        let query: serde_json::Map<String, Value> =
            crate::dialogs::command::color_space(id).into_iter().map(|(key, space)| (key.to_owned(), space.into())).collect();
        match app.session.execute(id, &Value::Object(query.clone())) {
            Ok(mut fields) => {
                if let Some(o) = fields.as_object_mut() {
                    o.retain(|k, _| !hidden.contains(&k.as_str()));
                    o.extend(query);
                    // Area type whose rows have no gutter of their own: its Row Gutter follows the
                    // Gutter unless it is changed (see `dialogs::command`).
                    if id == "text.areaOptions"
                        && let Some(g) = o.get("rowGutter").filter(|g| Some(*g) == o.get("gutter")).cloned()
                    {
                        o.insert("__rowGutterLinked".into(), g);
                    }
                }
                if id == "type.pathOptions"
                    && let Value::Object(fields) = fields
                {
                    if let Err(e) = crate::dialogs::command::open_path_options(app, label, fields) {
                        app.status(e);
                    }
                } else {
                    run_or_report(app, "ui.paramDialog", json!({"command": id, "label": label, "params": fields}));
                }
            }
            Err(e) => app.status(e.to_string()),
        }
        return true;
    }
    // Object → Graph → Type… / Data…: dialogs with the selected graph's current values.
    if matches!(id, "graph.setType" | "graph.setData") && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = graph_dialog(app, id) {
            app.status(e);
        }
        return true;
    }
    // Object → Graph → Design… / Column… / Marker…: the document's graph designs.
    if matches!(id, "graph.design" | "graph.column" | "graph.marker") && p.as_object().is_none_or(|o| o.is_empty()) {
        let r = match id {
            "graph.design" => crate::dialogs::graph_design::open_design(app),
            "graph.column" => crate::dialogs::graph_design::open_column(app),
            _ => crate::dialogs::graph_design::open_marker(app),
        };
        if let Err(e) = r {
            app.status(e);
        }
        return true;
    }
    // New View…: a name dialog, starting from the first free "View N".
    if id == "view.saved.new" && p.as_object().is_none_or(|o| o.is_empty()) {
        let name = app.session.active().map(|d| vectorcraft_engine::doc::SavedView::default_name(&d.doc.views)).unwrap_or_default();
        run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "New View","params": {"name": name}}));
        return true;
    }
    // Edit Custom Dictionary…: the custom dictionary's words in a list, to add, delete or change.
    if id == crate::dialogs::custom_dictionary::COMMAND && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::custom_dictionary::open(app) {
            app.status(e);
        }
        return true;
    }
    // Find Next with no text to find, as its menu item runs it: the next match of the last Find
    // and Replace search, or the dialog when there has been none.
    if id == crate::dialogs::find_replace::NEXT
        && p.get("find").is_none_or(|f| f.as_str() == Some(""))
        && p.as_object().is_none_or(|o| o.len() <= 1)
        && app.session.active().is_some()
    {
        if let Err(e) = crate::dialogs::find_replace::find_next(app) {
            app.status(e);
        }
        return true;
    }
    // Check Spelling…: dialog to walk through unknown words.
    if id == crate::dialogs::check_spelling::COMMAND && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::check_spelling::open(app) {
            app.status(e);
        }
        return true;
    }
    // Edit Views…: the saved views in a list, to rename or delete.
    if id == "view.saved.edit" && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::edit_views::open(app) {
            app.status(e);
        }
        return true;
    }
    // Rotate View with no angle, as the command palette runs it, opens a dialog for the angle, with
    // the view's angle filled in.
    if id == "view.rotate" && p.as_object().is_none_or(|o| o.is_empty()) {
        match app.view_mut().map(|v| v.rotation) {
            Some(angle) => {
                run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "Rotate View","params": {"angle": angle}}));
            }
            None => app.status("no document"),
        }
        return true;
    }
    // Snapping Preset with no preset, as the command palette runs it, opens a dialog for the preset. The command run
    // directly reports the preset in use.
    if id == super::snapping_presets::COMMAND && p.as_object().is_none_or(|o| o.is_empty()) {
        let preset = super::snapping_presets::current(&app.ui.view);
        run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "Snapping Preset","params": {"preset": preset}}));
        return true;
    }
    // Playback Options with no options opens its dialog, as the Actions panel's menu does. The command run directly
    // reports the options in use.
    if id == crate::panels::actions::PLAYBACK_OPTIONS && p.as_object().is_none_or(|o| o.is_empty()) {
        crate::dialogs::action_playback::open(app);
        return true;
    }
    // AI Integrations with no settings opens Preferences on that page. A window without the page runs the command,
    // which says why.
    #[cfg(not(target_arch = "wasm32"))]
    if id == "prefs.agents" && app.agents.is_some() && (p.is_null() || p.as_object().is_some_and(|o| o.is_empty())) {
        run_or_report(app, "edit.preferences", json!({"category": crate::agents::PAGE_TITLE}));
        return true;
    }
    open_guide_angles(app, id, p)
}

/// The dialogs the Repeat commands open when called without params; whether `id` was one of them. Repeat Options checks its opening selection in the dialog and applies through the selection-based
/// command.
fn open_repeat_dialog(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    // Radial, Grid and Mirror with Preferences › General › Repeat › Open Repeat Options After Making
    // a Repeat: the repeat is made, then Repeat Options opens on it. Cancel undoes a standalone make.
    // The Nest Repeat menu also makes a repeat with defaults. Other explicit params go to the command as before.
    if matches!(id, "object.repeat.radial" | "object.repeat.grid" | "object.repeat.mirror")
        && app.session.prefs.repeat_options_on_make
        && (p.is_null() || p.as_object().is_some_and(|o| o.is_empty() || (o.len() == 1 && o.get("nest").and_then(Value::as_bool) == Some(true))))
    {
        crate::dialogs::command::cancel_open_preview(app);
        let before = crate::dialogs::command::standalone_undo_step(app);
        let journal_start = app.session.journal.len();
        let made = match app.run(id, if p.is_null() { json!({}) } else { p.clone() }) {
            Ok(result) => result["id"].as_u64(),
            Err(e) => {
                app.status(e);
                return true;
            }
        };
        let after = crate::dialogs::command::standalone_undo_step(app);
        // Read before the dialog opens: a new step can be typing that a make without a step of its own ended.
        let unchanged = app.session.active().is_some_and(|st| st.last_edit_unchanged());
        let make_journal = journal_start..app.session.journal.len();
        if let Some(repeat) = made
            && let Some(uid) = app.session.active().map(|st| st.uid)
            && let Some(mut fields) = crate::panels::pattern_options::repeat_fields_for(app, vectorcraft_doc::NodeId(repeat))
        {
            fields["__doc"] = json!(uid);
            match app.run("ui.paramDialog", json!({"command": "object.repeat.options", "label": "Repeat Options", "params": fields})) {
                Ok(_) => crate::dialogs::command::cancel_undoes(app, before, after, unchanged, make_journal, id),
                Err(e) => app.status(e),
            }
        }
        return true;
    }
    if id != "object.repeat.options" || p.as_object().is_some_and(|o| !o.is_empty()) {
        return false;
    }
    // Repeat Options on a Repeater runs `object.repeater.options`, so it has a dialog of its own.
    if crate::panels::repeater::any_selected(app) {
        if let Err(e) = crate::dialogs::repeater_options::open(app) {
            app.status(e);
        }
        return true;
    }
    // Repeat Options opens with the first repeat's values and checks that the selected targets stay the same. With a
    // repeat selected, the open dialog's preview goes first, so the values read are the repeat's own.
    if crate::panels::pattern_options::repeat_fields(app).is_some() {
        crate::dialogs::command::cancel_open_preview(app);
    }
    if let Some(uid) = app.session.active().map(|st| st.uid)
        && let Some((_, mut fields)) = crate::panels::pattern_options::repeat_fields(app)
    {
        fields["__doc"] = json!(uid);
        if let Err(e) = app.run("ui.paramDialog", json!({"command": id, "label": "Repeat Options", "params": fields})) {
            app.status(e);
        }
        return true;
    }
    false
}

/// The dialogs the selection, raster, wrap, blend and Expand commands open, and the panel the Asset Export commands
/// open, when called without params; whether `id` was one of them.
fn open_object_dialog(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    // Save Selection…: a name dialog, starting from the first free "Selection N".
    if id == "select.save" && p.as_object().is_none_or(|o| o.is_empty()) {
        let name = app.session.active().map(|d| vectorcraft_engine::doc::SavedSelection::default_name(&d.doc.saved_selections)).unwrap_or_default();
        run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "Save Selection","params": {"name": name}}));
        return true;
    }
    // Edit Selection…: the saved selections in a list, to rename or delete.
    if id == "select.editSaved" && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::edit_selection::open(app) {
            app.status(e);
        }
        return true;
    }
    // Document Raster Effects Settings and File Info: their dialogs.
    if matches!(id, "document.rasterEffectsSettings" | "file.info") && p.as_object().is_none_or(|o| o.is_empty()) {
        let r = if id == "file.info" { crate::dialogs::file_info::open(app) } else { crate::dialogs::raster_effects::open(app) };
        if let Err(e) = r {
            app.status(e);
        }
        return true;
    }
    // Rasterize…: its options, starting from the document's raster effects settings.
    if id == "object.rasterize" && p.as_object().is_none_or(|o| o.is_empty()) {
        match app.session.execute("document.rasterEffectsSettings", &json!({})) {
            Ok(v) => {
                let params = json!({"ppi": v["resolution"], "colorModel": v["colorModel"], "background": v["background"], "antiAlias": if v["antiAlias"] == true { "art" } else { "none" }, "clippingMask": v["clippingMask"], "addAround": v["addAround"]});
                run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "Rasterize","params": params}));
            }
            Err(e) => app.status(e.to_string()),
        }
        return true;
    }
    // Text Wrap Options: a dialog with the selected wrap object's current values.
    if id == "object.textWrap.options" && p.as_object().is_none_or(|o| o.is_empty()) {
        match app.session.execute(id, &json!({})) {
            Ok(fields) => {
                run_or_report(app, "ui.paramDialog", json!({"command": id, "label": "Text Wrap Options","params": fields}));
            }
            Err(e) => app.status(e.to_string()),
        }
        return true;
    }
    // Make (Blend): Blend Options on the blend it makes, previewed live; OK makes it.
    if id == crate::dialogs::blend_options::MAKE_CMD && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::blend_options::open_make(app) {
            app.status(e);
        }
        return true;
    }
    // Blend Options…: its dialog, on the selected blend's options.
    if id == "object.blend.options" && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::blend_options::open(app) {
            app.status(e);
        }
        return true;
    }
    // Expand…: its dialog.
    if id == "object.expand" && p.as_object().is_none_or(|o| o.is_empty()) {
        if let Err(e) = crate::dialogs::expand::open(app) {
            app.status(e);
        }
        return true;
    }
    // Export Assets, Remove, Rename, Asset Export Settings, Export 3D Assets and 3D Export Format
    // with no params, as the command palette runs them (#4864): the Asset Export panel, where each
    // one is done. A panel that already shows stays open.
    if matches!(id, "assets.export" | "assets.remove" | "assets.rename" | "assets.settings.set" | "assets.export3D" | "assets.set3DFormat")
        && p.as_object().is_none_or(|o| o.is_empty())
    {
        if let Err(e) = crate::panel_docking::reveal_panel(app, crate::panels::asset_export::ID) {
            app.status(e);
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_options_reports_a_missing_window() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let grid = app.run("object.repeat.grid", json!({"ids": [rect["id"]]})).unwrap();
        app.run("select.set", json!({"ids": [grid["id"]]})).unwrap();

        invoke(&mut app, "object.repeat.options", json!({}));

        assert!(app.ui.status.contains("no window"), "{}", app.ui.status);
    }

    #[test]
    fn repeat_options_opens_on_a_repeater_when_invoked_without_params() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let steps = app.session.active().unwrap().history.undo.len();
        let options = craft::ui::dialog::dialog_id(crate::dialogs::repeater_options::KEY);
        let host = app.dialogs().unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        invoke(&mut app, "object.repeat.options", json!({}));
        assert!(host.with(|host| host.open_serial(options).is_some()));
        host.with(|host| host.cancel_by_id(&ctx, options));
        invoke(&mut app, "object.repeat.options", json!({"hSpacing": 5}));
        assert!(host.with(|host| host.open_serial(options).is_none()));
        assert!(app.ui.status.contains("object.repeater.options"), "{}", app.ui.status);
        assert_eq!(app.session.active().unwrap().doc, before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
    }

    /// Open Repeat Options After Making a Repeat leaves Options… on a Repeater as it is: the Repeater's dialog opens.
    #[test]
    fn repeat_options_on_make_keeps_the_dialog_of_a_repeater() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        invoke(&mut app, "object.repeat.options", json!({}));
        let options = craft::ui::dialog::dialog_id(crate::dialogs::repeater_options::KEY);
        assert!(app.dialogs().unwrap().with(|host| host.open_serial(options).is_some()));
        assert!(app.command_dialog.label().is_none());
    }
}
