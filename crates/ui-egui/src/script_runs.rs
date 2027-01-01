//! A running script, advanced one slice per frame: `script.run` starts it and [`poll`] takes it to
//! its end, while the app goes on drawing the documents as they were before the run. The status bar
//! shows it with a Stop button; a run that has added a great deal, or that opened a dialog with
//! `alert`, `confirm`, `prompt`, `app.showColorPicker`, a ScriptUI dialog's `show()` or a `File` or
//! `Folder` file dialog, waits for the person's answer. A run that prepared jobs for a printer ends
//! with the question before they are sent. With no run going, the oldest event a ScriptUI palette
//! waits with starts its run ([`crate::script_palettes`]).

use serde_json::{Value, json};
use vectorcraft_engine::WindowView;
use vectorcraft_engine::script::DialogKind;

use crate::VectorcraftApp;
use crate::dialogs::color_picker;
use crate::dialogs::script_run::{self, GrowthQuestion, ScriptFiles, ScriptNotice};
use crate::dialogs::script_window;

/// Between two queued runs, the next one waits until the last run's print jobs are approved or canceled.
pub(crate) fn waiting_for_print(app: &VectorcraftApp) -> bool {
    app.session.script_name().is_none() && (app.session.script_prints_waiting() || script_run::asking_to_print(app))
}

/// Advances the running script by one slice, or asks what its growth needs asked.
pub fn poll(app: &mut VectorcraftApp) {
    startup_failures(app);
    script_run::ask_print(app);
    // With no run going, a waiting palette event starts its run.
    if !app.session.script_running() && !crate::script_palettes::start_next(app) {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::agents::stop_refused_script(app);
    script_run::settle_close(app);
    if ask(app) {
        return;
    }
    // Between two queued runs, the next one waits for the answer to the quit question.
    if app.session.script_name().is_none() && (script_run::asking_to_close(app) || script_run::answer_close_between_runs(app)) {
        return;
    }
    if waiting_for_print(app) {
        return;
    }
    // A script reads and measures type in the installed fonts.
    let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
    let name = app.session.script_name().unwrap_or_default();
    let startup = app.session.startup_script_running();
    let shared = share_views(app);
    // A slice may delete an artboard; the one an open Create Font Sheet dialog uses is refused.
    let guard = crate::addons::dialogs::artboard_deletion_guard(app);
    let previous_guard = std::mem::replace(&mut app.session.artboard_deletion_guard, guard);
    // Between two queued runs, this pump starts the next one: it lists the printers listed when the
    // runs were queued, and gets the workspaces and the Swatches panel's selection as they are now.
    if app.session.script_name().is_none() {
        crate::panels::swatches::remember_selection(app);
        app.session.script_printers = app.queued_script_printers.clone();
        app.session.script_workspaces = Some(crate::workspaces::for_script(app));
    }
    // A slice that changes the document the Home screen covers shows the document again.
    let covered = crate::menus::covered_document(app);
    // A name that an open dialog holds stays noted as free when the script writes that file.
    let pumped = vectorcraft_engine::cmd::fileio::NewNames::apart(|| app.session.script_pump());
    crate::menus::reveal_changed(app, covered);
    app.session.script_printers = None;
    app.session.script_workspaces = None;
    app.session.artboard_deletion_guard = previous_guard;
    if !app.session.script_running() {
        app.queued_script_printers = None;
    }
    take_views(app, &shared);
    let Some(result) = pumped else {
        // A pump that started the next queued run shows the runs before it that could not start
        // in this frame: with none left running, the app may draw no next one.
        startup_failures(app);
        // The app draws no more frames while the run waits: its question opens in this one.
        ask(app);
        return;
    };
    script_run::forget::<GrowthQuestion>(app);
    script_run::settle_close(app);
    script_window::sync(app);
    // The Swatches panel's selection and the open color dialogs follow the swatches it renamed or deleted.
    color_picker::follow_swatch_renames(app);
    let boards = result.as_ref().ok().and_then(|r| r["activeArtboards"].as_array().cloned()).unwrap_or_default();
    match result {
        // The commands it ran are journaled now: a recording they no longer fit in names its limit.
        Ok(report) => {
            let limited = crate::panels::actions::after_journaled_edit(app);
            if !limited {
                app.status(format!("Ran {name}"));
            }
            // What the script's Copy or Cut left on the clipboard is offered to other apps, as
            // Edit › Copy does. The SVG is left out when it would name a linked image's file outside
            // the read roots the run came in.
            if report["copied"] == true {
                let limit = limited.then(|| app.ui.status.clone());
                app.publish_script_copy(report["copySvgRefused"] == true);
                // The limit's message is set again, so the notes of the Copy's formats do not
                // replace it, whether they are written later or at once (while the worker has a
                // save, an export, a print or a recovery copy to finish). A write failure reported
                // at once stays on the status bar.
                if let Some(limit) = limit
                    && (app.ui.status == limit || app.clipboard_publishing.shows_notes(&app.ui))
                {
                    app.status(limit);
                    app.ui.status_notes = None;
                    app.ui.status_startup_note_text.clear();
                }
            }
            // In a startup round, the message of a later run does not hide a workspace change left out.
            if let Some(error) = crate::workspaces::apply_script_changes(app)
                && startup
            {
                startup_failure_note(app, &name, &error);
                app.status(format!("{name}: {error}"));
            }
            // The jobs it prepared for a printer wait for the person's answer.
            script_run::ask_print(app);
        }
        Err(e) => ended_with_error(app, startup, e.to_string()),
    }
    startup_failures(app);
    app.note_clipboard_import();
    app.sync_views();
    show_artboards(app, &boards);
}

/// Makes each artboard a run's `setActiveArtboardIndex` chose the active one of its document's view
/// (`activeArtboards` in the run's report: `{document, artboard}`, both indexes). The end of a run
/// starts the tool afresh, so the Artboard tool then takes the active document's active artboard as
/// its only selected one, as choosing it in the Artboards panel does.
fn show_artboards(app: &mut VectorcraftApp, boards: &[serde_json::Value]) {
    for b in boards {
        let index = |k: &str| b[k].as_u64().and_then(|i| usize::try_from(i).ok());
        let (Some(doc), Some(board)) = (index("document"), index("artboard")) else { continue };
        let count = app.session.documents().get(doc).map_or(0, |d| d.doc.artboards.len());
        if let Some(view) = app.views.get_mut(doc)
            && board < count
        {
            view.artboard = board;
        }
    }
    if app.session.tool_id() == "artboard"
        && let Some(n) = app.session.active().map(|d| d.doc.artboards.len()).filter(|n| *n > 0)
    {
        crate::panels::artboards::select(app, crate::panels::artboards::selected(app, n));
    }
}

/// The running script reads each drawn window in `Document.views`, with its last drawn area.
/// The returned list contains those windows for [`take_views`].
pub(crate) fn share_views(app: &mut VectorcraftApp) -> Vec<((u64, u64), WindowView)> {
    // The view's zoom counts screen points before UI scaling; its area is in the interface's points.
    let scaling = f64::from(app.ui_scaling());
    let mode = app.ui.screen_mode;
    let shared: Vec<((u64, u64), WindowView)> = crate::doc_windows::windows(app)
        .into_iter()
        .filter_map(|window| {
            let st = app.session.documents().get(window.0)?;
            let (uid, canvas) = (st.uid, st.doc.canvas);
            let v = crate::doc_windows::view(app, window)?;
            if !v.fitted || v.rect.width() <= 0.0 || v.rect.height() <= 0.0 {
                return None;
            }
            let print = app.print_ppi_of(Some(window));
            let baseline = crate::state::zoom_baseline(print);
            let size = [f64::from(v.rect.width()) * scaling / baseline, f64::from(v.rect.height()) * scaling / baseline];
            let zoom = crate::state::zoom_display_percent(v.zoom, print) / 100.0;
            Some((
                (uid, v.runtime_id),
                WindowView { center: v.center, zoom, zoom_baseline: baseline, rotation: v.rotation, size, screen_mode: mode, canvas },
            ))
        })
        .collect();
    app.session.window_views.clone_from(&shared);
    shared
}

/// Applies the zoom, center and screen mode a script assigned to the views from [`share_views`].
pub(crate) fn take_views(app: &mut VectorcraftApp, shared: &[((u64, u64), WindowView)]) {
    for (key, before) in shared {
        let Some(now) = app.session.window_views.iter().find(|(k, _)| k == key).map(|(_, v)| *v) else { continue };
        if now == *before {
            continue;
        }
        // The document's canvas after the run, which the script may have changed.
        let (canvas, is_large) = app
            .session
            .documents()
            .iter()
            .find(|st| st.uid == key.0)
            .map_or((before.canvas, false), |st| (st.doc.canvas, !st.doc.canvas.is_infinite() && st.doc.is_large_canvas()));
        if let Some(v) = crate::doc_windows::view_by_id_mut(app, *key) {
            if now.zoom != before.zoom {
                let (min, max) = canvas.zoom_range_for(is_large);
                v.zoom = (now.zoom * now.zoom_baseline).clamp(min, max);
            }
            v.center = now.center;
        }
    }
    // The screen mode is the app's: a script that sets it on any view sets it on every view.
    if let (Some((_, before)), Some((_, now))) = (shared.first(), app.session.window_views.first())
        && now.screen_mode != before.screen_mode
    {
        app.ui.screen_mode = now.screen_mode.min(3);
    }
}

/// Shows each run `script.startup.run` queued that could not start, and once the
/// round has no run left, the round's notes again ([`end_round`]).
fn startup_failures(app: &mut VectorcraftApp) {
    let failures = app.session.take_startup_failures();
    let has_failures = !failures.is_empty();
    for (name, error) in failures {
        startup_failure_note(app, &name, &error);
    }
    if app.session.script_running() {
        if has_failures {
            show_round_notes(app);
        }
    } else {
        end_round(app);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StartupNoteText {
    name: String,
    authored: Option<(String, String, String)>,
}

impl StartupNoteText {
    pub(crate) fn localized(&self, lang: crate::i18n::Lang, note: &str) -> String {
        if let Some((before, text, after)) = &self.authored {
            return crate::i18n::message_keeping_script_name(lang, &self.name, before, text, after);
        }
        match note.strip_prefix(&self.name) {
            Some(tail) => crate::i18n::message_keeping(lang, "", &self.name, tail),
            None => crate::i18n::message(lang, note),
        }
    }
}

fn startup_failure_note(app: &mut VectorcraftApp, name: &str, error: &str) {
    app.ui.startup_notes.push(format!("{name}: {error}"));
    app.ui.startup_note_text.push((!name.is_empty()).then(|| StartupNoteText { name: name.to_string(), authored: None }));
}

/// Shows the startup notes so far; a round with no run left keeps none.
fn show_round_notes(app: &mut VectorcraftApp) {
    show_notes(app, app.ui.startup_notes.clone(), app.ui.startup_note_text.clone());
    if !app.session.script_running() {
        app.ui.startup_notes.clear();
        app.ui.startup_note_text.clear();
    }
}

/// When the startup scripts' round has notes and its last run has ended: shows them again, before
/// the message that run ended with and its own notes, so a later message does not hide them.
fn end_round(app: &mut VectorcraftApp) {
    if app.ui.startup_notes.is_empty() {
        return;
    }
    let mut notes = std::mem::take(&mut app.ui.startup_notes);
    let mut note_text = std::mem::take(&mut app.ui.startup_note_text);
    let mut failures = Vec::new();
    match app.ui.status_notes.take() {
        Some((status, more)) if status == app.ui.status && more == notes => {
            failures = std::mem::take(&mut app.ui.script_print_failure_notes);
        }
        Some((status, more)) if status == app.ui.status && !more.is_empty() => {
            failures = std::mem::take(&mut app.ui.script_print_failure_notes);
            for (_, i) in &mut failures {
                *i += notes.len();
            }
            let added = more.len();
            note_text.extend(std::mem::take(&mut app.ui.status_startup_note_text));
            note_text.resize(notes.len() + added, None);
            notes.extend(more);
        }
        _ if app.ui.status.is_empty() || notes.contains(&app.ui.status) => {}
        _ => {
            note_text.push(failure_note_text(app));
            notes.push(app.ui.status.clone());
        }
    }
    show_notes(app, notes, note_text);
    app.ui.script_print_failure_notes = failures;
}

/// Shows the first of `notes` in the status bar, and keeps them all for its hover, which lists
/// them when there are several. Without notes the status bar keeps its message.
fn show_notes(app: &mut VectorcraftApp, notes: Vec<String>, text: Vec<Option<StartupNoteText>>) {
    if let Some(first) = notes.first().cloned() {
        crate::io::show_with_notes(app, first, notes);
        app.ui.status_startup_note_text = text;
    }
}

/// Opens what the run waits at, once no other dialog is open, or over the script's ScriptUI dialog:
/// the script's own dialog, or the question about its growth. Closes the script's dialog when the
/// run no longer waits at it, and the ScriptUI dialog when its `show()` ends. → true while the run
/// waits.
fn ask(app: &mut VectorcraftApp) -> bool {
    script_window::sync(app);
    if let Some(picker) = app.session.script_picker() {
        if script_run::can_ask(app) {
            script_run::open_picker(app, picker);
        }
        return true;
    }
    script_run::forget::<ScriptFiles>(app);
    if let Some(dialog) = app.session.script_dialog() {
        if dialog.kind == DialogKind::ColorPicker {
            // A picker that closed this frame answers the run in its own pump.
            if color_picker::script_picker(app).is_none()
                && script_run::can_ask(app)
                && let Some(color) = dialog.color
            {
                color_picker::open_for_script(app, color, dialog.cmyk_document, dialog.profiles, dialog.picker_document.as_deref());
            }
        } else if script_run::can_ask(app) {
            script_run::open_notice(app, &dialog);
        }
        return true;
    }
    // A run asked to stop no longer waits at its dialog.
    script_run::forget::<ScriptNotice>(app);
    script_run::forget_color_picker(app);
    // A run past its growth allowance asks about it first, also when its ScriptUI dialog waits
    // again.
    if app.session.script_waiting() {
        if script_run::can_ask(app) {
            script_run::open_growth(app);
        }
        return true;
    }
    app.session.script_window().is_some()
}

/// Runs the script of `params` (`script.run`'s) that the person chose from File › Scripts, after
/// the startup scripts when General › Run Startup Scripts is on (`script.startup.run`). A startup
/// script that cannot start, a listing of the Startup Scripts folder that was not read in full, and
/// a folder that is there and cannot be read show in the status bar ([`reply_notes`]).
/// → `script.run`'s reply, with `startup` holding `script.startup.run`'s when the startup scripts
/// were run: the chosen script's own reply when it ran to its end at once, `{running: true, name}`
/// when it is running, or `{running: true, queued: true}` while the chosen script waits to start.
/// A chosen script that could not start gives its error, as `script.run` does.
pub(crate) fn run_chosen(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    if app.session.startup_skip().is_some() {
        return app.run("script.run", params);
    }
    let mut startup = app.run("script.startup.run", json!({"reason": "menu", "then": params}))?;
    reply_notes(app, &startup);
    let mut reply = match startup.as_object_mut().and_then(|o| o.remove("then")) {
        Some(then) => then,
        // Nothing runs and the chosen script gave no reply: it could not start, and it is the
        // last of the runs that could not start.
        None if !app.session.script_running() => {
            let last = startup["failed"].as_array().and_then(|failed| failed.last());
            return Err(last.and_then(|failed| failed["error"].as_str()).unwrap_or_default().to_string());
        }
        None if app.session.startup_script_running() || app.session.script_name().is_none() => json!({"running": true, "queued": true}),
        None => json!({"running": true, "name": app.session.script_name().unwrap_or_default()}),
    };
    if let Some(o) = reply.as_object_mut() {
        o.insert("startup".to_string(), startup);
    }
    Ok(reply)
}

/// Starts the notes of a startup scripts' round with what its `script.startup.run` reply says was
/// left out: each startup script it names under `failed` (the queued runs that
/// could not start before the first one did), then a listing that was not read in full
/// (`truncated`) or a folder that cannot be read (`unreadable`). The notes show again when the
/// round's last run ends ([`end_round`]).
pub(crate) fn reply_notes(app: &mut VectorcraftApp, reply: &Value) {
    app.ui.startup_notes.clear();
    app.ui.startup_note_text.clear();
    for failed in reply["failed"].as_array().into_iter().flatten() {
        startup_failure_note(app, failed["name"].as_str().unwrap_or_default(), failed["error"].as_str().unwrap_or_default());
    }
    if reply["truncated"] == true {
        app.ui.startup_notes.push(STARTUP_TRUNCATED.to_string());
        app.ui.startup_note_text.push(None);
    }
    if reply["unreadable"] == true {
        app.ui.startup_notes.push(STARTUP_UNREADABLE.to_string());
        app.ui.startup_note_text.push(None);
    }
    if !app.ui.startup_notes.is_empty() {
        show_round_notes(app);
    }
}

/// The status bar's note when a listing of the Startup Scripts folder stopped at a limit, left out
/// scripts past its limit or skipped an entry it could not read.
pub(crate) const STARTUP_TRUNCATED: &str = "The Startup Scripts folder was not read in full";
/// The status bar's note when the Startup Scripts folder is there and cannot be read.
pub(crate) const STARTUP_UNREADABLE: &str = "The Startup Scripts folder cannot be read";

/// When the app has started, out of Safe Mode: the startup scripts run when General › Run Startup
/// Scripts is on (`script.startup.run`). A failure to start them, a listing of the folder that was
/// not read in full, or a Startup Scripts folder that is there and cannot be read shows in the
/// status bar ([`reply_notes`]).
pub fn run_at_launch(app: &mut VectorcraftApp) {
    if app.session.startup_skip().is_some() {
        return;
    }
    match app.run("script.startup.run", json!({"reason": "launch"})) {
        Ok(reply) => reply_notes(app, &reply),
        Err(e) => app.status(e),
    }
}

/// Shows why the print jobs of a script were not sent. While other runs wait, which are those of the
/// startup scripts' round, the message also stays in the round's notes ([`end_round`]).
pub(crate) fn prints_not_sent(app: &mut VectorcraftApp, error: String) {
    app.status(error);
    if app.session.script_running() {
        app.ui.startup_notes.push(app.ui.status.clone());
        app.ui.startup_note_text.push(None);
    }
}

/// Shows why a run ended without its changes ([`failed`]). When the run was a startup script
/// (`startup`), the message also stays in the round's notes, so the message of the run that ends
/// the round does not hide it ([`end_round`]).
pub(crate) fn ended_with_error(app: &mut VectorcraftApp, startup: bool, error: String) {
    failed(app, error);
    if startup {
        let text = failure_note_text(app);
        app.ui.startup_notes.push(app.ui.status.clone());
        app.ui.startup_note_text.push(text);
    }
}

fn failure_note_text(app: &VectorcraftApp) -> Option<StartupNoteText> {
    let name = app.session.script_report()?.get("name")?.as_str().filter(|name| !name.is_empty())?;
    app.ui.status.strip_prefix(name)?.strip_prefix(": ")?;
    let authored = app.session.script_authored_failure().and_then(|(before, text, after)| {
        (app.ui.status.strip_prefix(&before).and_then(|tail| tail.strip_suffix(&after)) == Some(text)).then(|| (before, text.to_string(), after))
    });
    if authored.is_none() && app.session.script_failure_text().as_deref() != Some(app.ui.status.as_str()) {
        return None;
    }
    Some(StartupNoteText { name: name.to_string(), authored })
}

/// Shows why a run ended without its changes. A stopped run that wrote no file says only that it
/// was stopped; any other failure shows its error, which names the files left written.
pub(crate) fn failed(app: &mut VectorcraftApp, error: String) {
    let stopped = app.session.script_report().is_some_and(|r| r["kind"] == "stopped" && r["written"].as_array().is_none_or(Vec::is_empty));
    if stopped {
        app.status("The script was stopped and its changes were undone");
    } else {
        app.status(error);
        keep_failure_name(app);
    }
}

/// Keep the literal name in the status for a built-in script error. The report also carries the
/// diagnostic and written paths, so compare it with the status once when the error is shown.
pub(crate) fn keep_failure_name(app: &mut VectorcraftApp) {
    let Some(report) = app.session.script_report().filter(|report| report["ok"] == false && report["messageOrigin"] != "script") else {
        return;
    };
    let Some(name) = report["name"].as_str().filter(|name| !name.is_empty()) else { return };
    let status = app.ui.status.as_str();
    if let Some(tail) = status.strip_prefix(name).filter(|tail| tail.starts_with(": "))
        && app.session.script_failure_text().as_deref() == Some(status)
    {
        app.ui.status_kept = Some((String::new(), name.to_string(), tail.to_string()));
    }
}

/// Shows that the runs `script.startup.run` queued were stopped between two of them, before the
/// next one started. The message shows first, before the round's notes ([`end_round`]).
pub(crate) fn stopped_between_runs(app: &mut VectorcraftApp) {
    let message = "The scripts waiting to run were not run";
    let mut notes = vec![message.to_string()];
    notes.append(&mut app.ui.startup_notes);
    let mut text = vec![None];
    text.append(&mut app.ui.startup_note_text);
    if notes.len() == 1 {
        // Notes an earlier round left for the same message are not this round's.
        app.ui.status_notes = None;
        app.ui.status_startup_note_text.clear();
        app.status(message);
    } else {
        show_notes(app, notes, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, LangExt, message};

    #[test]
    fn chosen_script_errors_keep_authored_text_after_startup_notes() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.script_frames = false;
        app.ui.startup_notes.push(STARTUP_TRUNCATED.to_string());
        app.ui.startup_note_text.push(None);

        let error = "Open a document before drawing a graph";
        let result = app.run("script.run", json!({"name": "chosen.js", "source": format!("throw {error:?}")})).unwrap_err();
        ended_with_error(&mut app, false, result);
        end_round(&mut app);

        let notes = &app.ui.status_notes.as_ref().unwrap().1;
        let swedish = Lang::from_code("sv").expect("Swedish is bundled");
        assert_ne!(message(swedish, error), error);
        let text = app.ui.status_startup_note_text[1].as_ref().expect("the chosen script retains its literal text");
        let shown = text.localized(swedish, &notes[1]);
        assert!(shown.starts_with("chosen.js: ") && shown.contains(error) && !shown.contains("(thrown)"), "{shown}");
    }
}
