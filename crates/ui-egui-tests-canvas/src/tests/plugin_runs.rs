//! Heavy plug-in filters in the app ([`crate::plugin_runs`]): installing one asks first, its dialog
//! has no Preview, and it runs off the UI thread, its result applied as one undo step once it is
//! done, unless the document changed meanwhile. Cancel stops it; its progress window shows it. A
//! light filter that reports its progress runs there too.

use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::host::{Host, ManualJobs};
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use egui_kittest::Harness;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::{registry, wat as tpl};
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::plugins::window;
use crate::{VectorcraftApp, dialogs, export_progress, plugin_runs};

mod inspection;

include!("../../../ui-egui/src/tests/support/tests/plugin_runs.rs");

/// The window of an [`app`] whose background work waits until the test runs it: a run that OK
/// started is still running when the frame that started it ends. On threads a fast run could end
/// before a later pass of that frame, which applies it. The app's clock stands still, so the
/// progress window, which would hold the results back, opens only when a test moves the clock.
fn held_window() -> (Harness<'static, VectorcraftApp>, Arc<ManualJobs>) {
    let mut app = app();
    app.now_override = Some(0.0);
    let jobs = hold_jobs(&mut app);
    (window(app), jobs)
}

/// Whether the open filter dialog previews, `None` without one.
fn previewing(app: &VectorcraftApp) -> Option<bool> {
    app.dialogs().and_then(|d| d.with(|host| host.get::<HostedParamDialog>().map(HostedParamDialog::is_previewing)))
}

/// Sets the Preview check box of the open dialog.
fn set_preview(h: &mut Harness<'static, VectorcraftApp>, on: bool) {
    let ctx = h.state().ui_ctx().clone().unwrap();
    let id = open_id(h.state()).unwrap();
    h.state().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "preview", json!(on))).unwrap();
    frame(h);
}

/// The dialog has no Preview; OK closes it and the filter runs in the background, the status bar
/// saying so, and its result is one undo step named after it, selected.
#[test]
fn a_heavy_filter_runs_off_the_ui_thread_and_applies_as_one_undo_step() {
    let (mut h, jobs) = held_window();
    let id = "test.ui.heavy.run";
    install(h.state_mut(), id, 1000, r#"{"size":{"type":"number","min":1,"max":9,"default":3}}"#);
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    frame(&mut h);
    assert_eq!(previewing(h.state()), Some(false), "no Preview: a run may take minutes");
    assert!(!h.state().session.in_interaction(), "nothing previewed");
    let undo = h.state().session.doc().unwrap().history.undo.len();
    answer(&mut h, true);
    assert!(none_open(h.state()));
    assert_eq!(h.state().plugin_runs.running.len(), 1);
    assert_eq!(h.state().ui.status, format!("Running “Test {id}”…"));
    let app = h.state_mut();
    finish_held(app, &jobs);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step");
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
    assert_eq!(st.selection.objects.len(), 1, "the triangle it added, selected");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
}

/// The progress window opens once the run is [`export_progress::DELAY`] old on the app's clock,
/// however long the frames take; after Continue in Background closes it the result applies.
#[test]
fn the_progress_window_opens_by_the_app_clock() {
    use egui_kittest::kittest::Queryable;
    let (mut h, jobs) = held_window();
    let id = "test.ui.heavy.clock";
    install(h.state_mut(), id, 1, "{}");
    let undo = h.state().session.doc().unwrap().history.undo.len();
    assert_eq!(h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    // Only the progress window shows its step.
    let step = "The plug-in is computing…";
    frame(&mut h);
    assert!(h.query_by_label(step).is_none(), "not before the delay");
    h.state_mut().now_override = Some(export_progress::DELAY);
    frame(&mut h);
    assert!(h.query_by_label(step).is_some(), "the progress window, after the delay");
    assert_eq!(h.state_mut().run("plugin.hideRuns", json!({})).unwrap(), json!({"hidden": 1}));
    frame(&mut h);
    assert!(h.query_by_label(step).is_none(), "Continue in Background closed it");
    finish_held(h.state_mut(), &jobs);
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
}

/// A document edited while the filter runs doesn't take its result: nothing changes, and the status
/// bar says to run it again.
#[test]
fn a_heavy_filter_s_result_needs_the_document_as_it_was() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let id = "test.ui.heavy.stale";
    install(&mut app, id, 1, "{}");
    // Without parameters it runs at once, in the background.
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    // An edit made while it runs: its result no longer fits.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let doc = app.session.doc().unwrap().doc.clone();
    finish_held(&mut app, &jobs);
    assert_eq!(app.session.doc().unwrap().doc, doc, "nothing changed");
    assert_eq!(app.ui.status, format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again"));
}

/// A press that its tool does not count as a gesture yet holds a finished filter back too: the Dimension
/// tool's first point, and a Rotate press that has not dragged.
#[test]
fn a_finished_filter_waits_for_a_press_before_its_tool_is_busy() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let id = "test.ui.heavy.firstpress";
    for tool in ["dimension", "rotate"] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        install(&mut app, id, 1, "{}");
        let undo = app.session.doc().unwrap().history.undo.len();
        app.run("plugin.dialog", json!({"id": id})).unwrap();
        app.select_tool(tool);
        point(&mut app, Down, 20.0);
        assert!(app.session.pointer_held() && !app.session.tool_busy(), "{tool}: held before the tool is busy");
        jobs.run_all();
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 1, "{tool}: it waits for the release: {}", app.ui.status);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{tool}: nothing applied during the press");
        point(&mut app, Up, 20.0);
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "{tool}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{tool}: {}", app.ui.status);
    }
}

/// A finished filter kept during a press ends at once when it is canceled or its document changes.
#[test]
fn a_filter_kept_during_a_press_ends_at_once_when_it_cannot_apply() {
    let id = "test.ui.heavy.presscancel";
    for cancel in [true, false] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        install(&mut app, id, 1, "{}");
        app.run("plugin.dialog", json!({"id": id})).unwrap();
        press(&mut app);
        jobs.run_all();
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 1, "cancel {cancel}: kept during the press");
        let status = if cancel {
            app.run("plugin.cancelRuns", json!({})).unwrap();
            vectorcraft_engine::EngineError::Cancelled.to_string()
        } else {
            app.session.select(|_, selection| selection.set(vec![])).unwrap();
            format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again")
        };
        let doc = app.session.doc().unwrap().doc.clone();
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "cancel {cancel}");
        assert_eq!(app.ui.status, status, "cancel {cancel}");
        assert_eq!(app.session.doc().unwrap().doc, doc, "cancel {cancel}");
    }
}

/// Draws and selects 40 overlapping squares and points the Shape Builder at an overlap, so that
/// [`click_overlap`] merges them on another thread.
fn point_at_overlap(app: &mut VectorcraftApp) {
    let ids: Vec<_> = (0..40)
        .map(|k| app.run("shape.rectangle", json!({"x": f64::from(k) * 10.0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone())
        .collect();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    let v = app.view_info();
    app.session.select_tool("shapeBuilder", v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), v).unwrap();
    app.session.tool_poll(v, true).unwrap();
}

/// Clicks the overlap of [`point_at_overlap`]: the merge is being computed on another thread, and
/// the document is as it was.
fn click_overlap(app: &mut VectorcraftApp) {
    let v = app.view_info();
    let revision = app.session.doc().unwrap().revision;
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 15.0, 10.0), v).unwrap();
    }
    assert!(app.session.tool_editing(), "the merge is being computed");
    assert_eq!(app.session.doc().unwrap().revision, revision, "the merge is not applied yet");
}

/// An edit the active tool still computes on another thread (a Shape Builder merge) when a run ends
/// goes first, and the run was not given it: its result does not apply, and the filter does not run
/// again on what the edit left.
#[test]
fn a_heavy_filter_s_result_does_not_apply_after_the_tool_edit_in_progress() {
    let (mut h, jobs) = held_window();
    let app = h.state_mut();
    let id = "test.ui.heavy.tooledit";
    install(app, id, 1, "{}");
    point_at_overlap(app);
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    click_overlap(app);
    finish_held(app, &jobs);
    assert!(!app.session.tool_editing(), "the merge applied");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Shape Builder", "nothing after the merge");
    assert_eq!(app.ui.status, format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again"));
}

/// A heavy filter that writes type, run while typing is in progress whose edit is not in the document
/// yet: the typing is kept before the run starts, so the plug-in is given the typed text and its result
/// applies once it is done. A run that can't start keeps no typing. Typing started while it runs isn't
/// in what it was given: nothing changes, and the status bar says to run it again.
#[test]
fn a_heavy_filter_is_given_the_typing_in_progress() {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};
    let id = "test.ui.heavy.typing";
    let plain = |app: &VectorcraftApp, t: NodeId| match &app.session.doc().unwrap().doc.node(t).unwrap().kind {
        NodeKind::Text(x) => x.plain_text(),
        _ => panic!("type"),
    };
    // Clicks into the end of `t` with the Type tool and types `text`.
    let type_into = |app: &mut VectorcraftApp, t: NodeId, text: &str| {
        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        let b = app.session.doc().unwrap().doc.bounds_of(&[t], false).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(k, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        app.session.tool_text(text, v).unwrap();
    };
    let mut app = app();
    app.session.prefs.real_time_drawing = false;
    let t = NodeId(app.run("text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let style = match &app.session.doc().unwrap().doc.node(t).unwrap().kind {
        NodeKind::Text(x) => serde_json::to_value(&x.runs[0].style).unwrap(),
        _ => panic!("type"),
    };
    let retyped = |text: &str| json!({"objects": [{"id": t.0, "text": {"runs": [{"text": text, "style": style}]}}]}).to_string();
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","budget":"heavy","api":3,"permissions":["doc.read","doc.write"],"inputs":["type"],"writes":["type"]}}"#
    );
    // It adds "!" to the text it is given: "AB" or, given only "A", "A".
    let src = tpl::when_given_else(&manifest, tpl::Given::Input, r#""AB""#, &retyped("AB!"), &retyped("A!"));
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "allowHeavy": true, "grant": ["doc.read", "doc.write"]})).unwrap();
    type_into(&mut app, t, "B");
    super::synthetic::unapply_typing(&mut app);
    // A run that can't start leaves the typing in progress, out of the document.
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(plugin_runs::start(&mut app, json!({"id": "test.ui.heavy.missing", "ids": [t.0]})).is_err());
    assert_eq!(plain(&app, t), "A", "a run that can't start keeps no typing");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert!(app.session.in_interaction(), "the typing is still in progress");
    let p = json!({"id": id, "ids": [t.0]});
    assert_eq!(plugin_runs::start(&mut app, p.clone()).unwrap()["background"], true);
    assert_eq!(plain(&app, t), "AB", "the typing is kept before the run starts");
    finish_runs(&mut app);
    assert_eq!(plain(&app, t), "AB!", "{}", app.ui.status);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // Typing started while it runs.
    plugin_runs::start(&mut app, p).unwrap();
    type_into(&mut app, t, "C");
    super::synthetic::unapply_typing(&mut app);
    let doc = app.session.doc().unwrap().doc.clone();
    finish_runs(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, doc, "nothing changed");
    assert_eq!(app.ui.status, format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again"));
}

/// Runs the jobs [`held_window`] held, then applies the runs' results as the frames would.
fn finish_held(app: &mut VectorcraftApp, jobs: &ManualJobs) {
    jobs.run_all();
    finish_runs(app);
}

/// A light filter that may report its progress runs off the UI thread when it runs at once, as a
/// heavy one does: the status bar says so, and its result is one undo step named after it.
#[test]
fn a_light_filter_that_reports_progress_runs_off_the_ui_thread() {
    let mut app = app();
    let id = "test.ui.light.progress.run";
    install_light(&mut app, id, true, "{}", "(call $vc_progress (i64.const 1) (i64.const 2))");
    let undo = app.session.doc().unwrap().history.undo.len();
    let r = app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    assert_eq!(app.ui.status, format!("Running “Test {id}”…"));
    finish_runs(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step");
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
    assert_eq!(st.selection.objects.len(), 1, "the triangle it added, selected");
}

/// In the dialog of a light filter that reports its progress, OK with Preview off runs it in the
/// background, also right after Preview was turned off; with Preview on, OK keeps the previewed
/// run, as for any light filter.
#[test]
fn ok_runs_a_light_progress_filter_in_the_background_without_a_preview() {
    let (mut h, jobs) = held_window();
    let id = "test.ui.light.progress.dialog";
    install_light(h.state_mut(), id, true, r#"{"size":{"type":"number","min":1,"max":9,"default":3}}"#, "");
    let undo = h.state().session.doc().unwrap().history.undo.len();
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    frame(&mut h);
    set_preview(&mut h, false);
    assert!(!h.state().session.in_interaction(), "nothing previewed");
    answer(&mut h, true);
    assert!(none_open(h.state()));
    assert_eq!(h.state().plugin_runs.running.len(), 1, "running in the background");
    finish_held(h.state_mut(), &jobs);
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
    // Preview on: OK keeps the previewed run, and nothing runs in the background.
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    frame(&mut h);
    assert_eq!(previewing(h.state()), Some(true));
    assert!(h.state().session.in_interaction(), "previewed");
    answer(&mut h, true);
    assert!(h.state().plugin_runs.running.is_empty());
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 2);
    // Preview turned off after a preview: the next frame rolls it back and OK goes to the background.
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    frame(&mut h);
    assert!(h.state().session.in_interaction(), "previewed");
    set_preview(&mut h, false);
    assert!(!h.state().session.in_interaction(), "the preview was rolled back");
    answer(&mut h, true);
    assert_eq!(h.state().plugin_runs.running.len(), 1, "running in the background");
    finish_held(h.state_mut(), &jobs);
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 3);
}

/// In the dialog of a light filter that reports its progress, a failed preview is not kept: OK
/// rolls it back and runs the filter in the background instead of again on the UI thread.
#[test]
fn ok_after_a_failed_preview_runs_a_light_progress_filter_in_the_background() {
    let (mut h, jobs) = held_window();
    let id = "test.ui.light.progress.fails";
    install_light(h.state_mut(), id, true, r#"{"size":{"type":"number","min":1,"max":9,"default":3}}"#, "(unreachable)");
    let doc = h.state().session.doc().unwrap().doc.clone();
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    frame(&mut h);
    assert!(h.state().session.in_interaction(), "the preview's interaction");
    answer(&mut h, true);
    assert!(none_open(h.state()));
    // Only a refused preview is not kept; a kept one would have committed and left no run.
    assert!(!h.state().session.in_interaction(), "the failed preview was rolled back");
    assert_eq!(h.state().plugin_runs.running.len(), 1, "running in the background");
    finish_held(h.state_mut(), &jobs);
    assert_eq!(h.state().session.doc().unwrap().doc, doc);
}

/// A light filter without the `progress` permission still runs at once, on the UI thread.
#[test]
fn a_light_filter_that_does_not_report_progress_runs_at_once() {
    let mut app = app();
    let id = "test.ui.light.plain";
    install_light(&mut app, id, false, "{}", "");
    let r = app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(r.get("background").is_none(), "{r}");
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "the triangle, added at once");
}

#[test]
fn artboard_properties_show_refusals_while_a_run_holds_the_documents() {
    use super::panel_harness::Panel;

    let app = held_by_a_run(|app| {
        app.select_tool("artboard");
        crate::panels::artboards::select(app, 0);
    });
    let mut panel = Panel::new(app, crate::panels::properties::show);
    panel.room(egui::vec2(800.0, 900.0));
    let values = |panel: &Panel| {
        let app = panel.app();
        (app.session.active().unwrap().doc.artboards[0].show_center_mark, app.session.prefs.fade_region_outside_artboard)
    };
    let before = values(&panel);
    let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
    for name in ["Show Center Mark", "Fade Region Outside Artboard"] {
        panel.app().ui.status.clear();
        panel.click(name);
        assert_eq!(values(&panel), before, "{name}");
        assert_eq!(panel.app().ui.status, busy, "{name}");
    }
}

/// The status line shows why a command is refused while a run holds the documents, also when its caller drops the
/// error, and the refusal is cleared once the run ends.
#[test]
fn on_the_web_a_refusal_shown_while_a_run_holds_the_documents_clears_when_it_ends() {
    let (mut app, fake) = web_app();
    hold(&mut app);
    let busy = app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap_err();
    assert_eq!(busy, vectorcraft_engine::EngineError::PluginBusy.to_string());
    assert_eq!(app.ui.status, busy, "the refusal shows");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.ui.status, busy, "the run still holds the documents");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open(), "the run ended");
    assert_eq!(app.ui.status, "", "the refusal no longer applies");
}

/// A picture pasted while the progress window of a run that holds the documents is open is refused, and the status bar
/// says why. Read once the run has ended, it is still not pasted.
#[test]
fn on_the_web_a_paste_behind_a_holding_runs_progress_window_says_the_plugin_is_busy() {
    use crate::tests_sysclip::blue_png;
    use vectorcraft_engine::cmd::clipboard::{Flavour, PNG};

    let (mut app, fake) = web_app();
    hold(&mut app);
    let ctx = app.ui_ctx().clone().unwrap();
    let window_frame = |app: &mut VectorcraftApp| {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() });
    };
    for _ in 0..3 {
        window_frame(&mut app);
    }
    assert!(app.dialog_has_keys() && plugin_runs::holds_documents(&app), "the run's window is open");
    let before = app.session.doc().unwrap().doc.clone();
    let picture = || Flavour { mime: PNG, data: blue_png() };
    let behind = VectorcraftApp::paste_origin(&ctx);
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, behind);
    assert_eq!(app.ui.status, vectorcraft_engine::EngineError::PluginBusy.to_string());
    assert_eq!(app.session.doc().unwrap().doc, before, "the refused paste changes nothing");
    fake.ready(0);
    for _ in 0..2 {
        plugin_runs::poll(&mut app);
        fake.serve(0);
    }
    plugin_runs::poll(&mut app);
    for _ in 0..3 {
        window_frame(&mut app);
    }
    assert!(!app.dialog_has_keys() && !plugin_runs::holds_documents(&app), "the run ended");
    let before = app.session.doc().unwrap().doc.clone();
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, behind);
    assert_eq!(app.session.doc().unwrap().doc, before, "a paste that came behind the window pastes nothing");
}

/// On the web, typing started while a filter runs in a worker isn't in what it was given: its output is
/// discarded and the typing goes on, also where the typing's edit is not in the document yet.
#[test]
fn on_the_web_typing_discards_worker_output() {
    for applied in [true, false] {
        typing_discards_worker_output(applied);
    }
}

fn typing_discards_worker_output(applied: bool) {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};

    let (mut app, fake) = web_app();
    app.session.prefs.real_time_drawing = false;
    let id = "test.ui.web.deferredtyping";
    let text = NodeId(app.run("text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":3,"inputs":["type"],"writes":["type"],"permissions":["doc.read","doc.write"]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, "{}")).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    let view = ViewInfo::default();
    app.session.select_tool("type", view).unwrap();
    let bounds = app.session.doc().unwrap().doc.bounds_of(&[text], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, bounds.x1 - 1.0, bounds.center().y), view).unwrap();
    }
    plugin_runs::start(&mut app, json!({"id": id, "ids": [text.0]})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    let revision = app.session.doc().unwrap().revision;
    app.session.tool_text("B", view).unwrap();
    if !applied {
        super::synthetic::unapply_typing(&mut app);
        assert_eq!(app.session.doc().unwrap().revision, revision, "the worker's document revision still stands");
    }
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(plugin_runs::in_workers(&app));
    assert!(app.session.in_interaction());
    assert!(matches!(&before.node(text).unwrap().kind, NodeKind::Text(value) if value.plain_text() == if applied { "AB" } else { "A" }));

    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(fake.worker(0).terminated.get());
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert!(app.session.in_interaction());
    assert!(app.ui.status.contains("the document or the plug-in changed meanwhile"), "{}", app.ui.status);
}

#[test]
fn on_the_web_a_filter_runs_in_a_worker_and_applies_as_one_undo_step() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.run";
    install_light(&mut app, id, false, "{}", "");
    let undo = app.session.doc().unwrap().history.undo.len();
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    plugin_runs::poll(&mut app);
    assert!(fake.worker(0).sent.borrow().is_empty(), "nothing is posted before the worker is ready");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(fake.worker(0).sent.borrow().len(), 1, "the run, once it is ready");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "nothing applied before the worker answers");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
    assert_eq!(st.selection.objects.len(), 1, "the triangle it added");
    assert!(fake.worker(0).terminated.get(), "the worker ends with the run");
}

/// On the web a filter's dialog has no Preview, which would run the plug-in on the page: OK runs it
/// in a worker.
#[test]
fn on_the_web_a_filter_dialog_has_no_preview_and_ok_runs_it_in_a_worker() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.dialog";
    install_light(&mut app, id, false, r#"{"size":{"type":"number","min":1,"max":9,"default":3}}"#, "");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    pump(&mut app);
    assert!(!app.session.in_interaction(), "nothing previewed");
    answer_open(&mut app, true);
    assert!(none_open(&app));
    assert_eq!(app.plugin_runs.running.len(), 1);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, format!("Test {id}"));
}

/// A worker that never answers is terminated once the run's time budget and the grace after it
/// have passed on the page's clock; until then the page goes on, and the run changes nothing.
#[test]
fn on_the_web_a_plugin_that_never_answers_is_ended_at_its_time_budget() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.hung";
    install_light(&mut app, id, false, "{}", "");
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    let budget = vectorcraft_plugins::Limits::default().wall_time_ms as f64;
    fake.clock.set(budget);
    plugin_runs::poll(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 1, "still within its budget and grace");
    fake.clock.set(budget + plugin_runs::GRACE_MS);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(fake.worker(0).terminated.get());
    assert!(app.ui.status.contains("time budget"), "{}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().doc, doc);
}

/// On the web a plug-in command runs in a worker too, and applies as the command: one undo step
/// named after it.
#[test]
fn on_the_web_a_plugin_command_runs_in_a_worker() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.command";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same"}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    let cmd = format!("plugin.{id}.same");
    assert_eq!(app.run(&cmd, json!({})).unwrap()["background"], true);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same");
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "the triangle it added");
}

/// On the web, a plug-in command whose run can't start, as one of a plug-in removed meanwhile, shows why in the
/// status line.
#[test]
fn on_the_web_a_plugin_command_that_cannot_start_shows_why() {
    let (mut app, fake) = web_app();
    app.status("");
    let refused = app.run("plugin.test.ui.web.removed.same", json!({})).unwrap_err();
    assert!(!refused.is_empty());
    assert_eq!(app.ui.status, refused);
    assert!(app.plugin_runs.running.is_empty() && fake.started.borrow().is_empty(), "nothing runs");
}

/// On the web a plug-in command's dialog has no Preview, and OK runs the command in a worker, also
/// while an interaction is open.
#[test]
fn on_the_web_a_command_dialog_runs_its_command_in_a_worker() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.commanddialog";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same","params":{{"size":{{"type":"number","min":1,"max":9,"default":3}}}}}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    assert!(dialogs::plugin::open_command(&mut app, &format!("plugin.{id}.same"), &serde_json::Value::Null));
    pump(&mut app);
    assert!(!app.session.in_interaction(), "nothing previewed");
    app.session.begin_interaction("Move").unwrap();
    let doc = app.session.doc().unwrap().doc.clone();
    answer_open(&mut app, true);
    assert!(none_open(&app));
    assert_eq!(app.session.doc().unwrap().doc, doc, "nothing ran on the page");
    assert_eq!(app.plugin_runs.running.len(), 1);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(!app.session.in_interaction());
    assert_ne!(app.session.doc().unwrap().doc, doc, "the worker's output applied");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same", "as an undo step of its own");
}

/// On the web a plug-in command's dialog that automation confirms runs the command on the page, as
/// a command automation runs directly does: no worker starts, and the command has applied.
#[test]
fn on_the_web_a_command_dialog_automation_confirms_runs_on_the_page() {
    let (mut app, _fake) = web_app();
    let id = "test.ui.web.commandautomation";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same","params":{{"size":{{"type":"number","min":1,"max":9,"default":3}}}}}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    assert!(dialogs::plugin::open_command(&mut app, &format!("plugin.{id}.same"), &serde_json::Value::Null));
    pump(&mut app);
    app.ui.answering_control = true;
    answer_open(&mut app, true);
    app.ui.answering_control = false;
    assert!(none_open(&app));
    assert!(app.plugin_runs.running.is_empty(), "no worker run");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same", "it applied at once");
}

/// While a dialog is open a worker still gets its run, and Cancel and the time budget still end it;
/// only an output waits for the dialog to close.
#[test]
fn on_the_web_a_dialog_holds_back_the_output_but_not_cancel_or_the_time_budget() {
    let (mut app, fake) = web_app();
    let (id, dialog_id) = ("test.ui.web.underdialog", "test.ui.web.thedialog");
    install_light(&mut app, id, false, "{}", "");
    install_light(&mut app, dialog_id, false, r#"{"size":{"type":"number","min":1,"max":9,"default":3}}"#, "");
    let budget = vectorcraft_plugins::Limits::default().wall_time_ms as f64;
    // Overdue under a dialog.
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    app.run("plugin.dialog", json!({"id": dialog_id})).unwrap();
    assert!(!none_open(&app));
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(fake.worker(0).sent.borrow().len(), 1, "the run is posted under the dialog");
    fake.clock.set(budget + plugin_runs::GRACE_MS);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(0).terminated.get());
    // Canceled under a dialog.
    answer_open(&mut app, false);
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    app.run("plugin.dialog", json!({"id": dialog_id})).unwrap();
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(1).terminated.get());
    // An output waits for the dialog to close.
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(2);
    plugin_runs::poll(&mut app);
    fake.serve(2);
    plugin_runs::poll(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 1, "the dialog is open");
    answer_open(&mut app, false);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, format!("Test {id}"));
}

/// Cancel terminates the worker at once, and an edit made while it runs stops it too: neither
/// changes the document.
#[test]
fn on_the_web_cancel_and_an_edit_end_the_worker_at_once() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.cancel";
    install_light(&mut app, id, false, "{}", "");
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(fake.worker(0).terminated.get());
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().doc, doc);
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(1);
    plugin_runs::poll(&mut app);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    plugin_runs::poll(&mut app);
    assert!(fake.worker(1).terminated.get(), "stopped once the document changed");
    assert_eq!(app.ui.status, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"));
}

/// A run that ends while another run holds the documents waits for it, and doesn't end it.
#[test]
fn on_the_web_a_run_that_ends_while_another_holds_the_documents_waits() {
    let (mut app, fake) = web_app();
    let (plain, caller) = ("test.ui.web.waits", "test.ui.web.holds");
    install_light(&mut app, plain, false, "{}", "");
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest =
        format!(r#"{{"id":"{caller}","name":"Test {caller}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, TRIANGLE)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.run("plugin.dialog", json!({"id": plain})).unwrap();
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    assert!(app.session.plugin_calls_open());
    fake.ready(0);
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.session.plugin_calls_open(), "the other run's end leaves the holder running");
    fake.serve(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    let labels: Vec<String> = app.session.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert!(labels.contains(&format!("Test {caller}")), "{labels:?}");
}

/// Install Plug-in on the web checks the module in a worker first: the page installs it once the
/// worker has read its manifest, and a module that fails there is not installed, the status bar
/// saying why.
#[test]
fn on_the_web_a_module_is_checked_in_a_worker_before_it_installs() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.install";
    let manifest = tpl::manifest(id, "filter", "{}");
    let good = wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap();
    let r = app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&good)})).unwrap();
    assert_eq!(r, json!({"pending": true}));
    assert!(registry::get(id).is_none(), "not before the worker checked it");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some());
    assert!(fake.worker(0).terminated.get());
    let bad_id = "test.ui.web.badinstall";
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&traps)})).unwrap();
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    assert!(registry::get(bad_id).is_none());
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    registry::remove(id);
}

/// On the web, a module checked in a worker while a panel shows in its icon column's flyout installs once the check
/// ends: the flyout is not a dialog, and the install does not wait for it to close.
#[test]
fn on_the_web_a_checked_module_installs_while_a_panel_shows_in_its_flyout() {
    let (app, fake) = web_app();
    let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app);
    let id = "test.ui.web.flyoutinstall";
    let good = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE)).unwrap();
    let r = app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&good)})).unwrap();
    assert_eq!(r, json!({"pending": true}));
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some(), "the checked module installs");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    registry::remove(id);
}

/// A worker's inbox keeps its latest progress report and a few other messages; one more, a message
/// the page can't read, or a worker of another protocol ends what it is doing.
#[test]
fn a_worker_inbox_is_bounded() {
    use vectorcraft_plugins::worker::FromWorker;
    let mut inbox = plugin_runs::Inbox::default();
    for done in 0..10_000 {
        inbox.push(&FromWorker::Progress { done, total: 0 }.encode());
    }
    for _ in 0..plugin_runs::MAX_QUEUED {
        inbox.push(&FromWorker::Call { command: "select.all".into(), args: json!({}) }.encode());
    }
    assert!(!inbox.failed(), "progress reports replace each other");
    inbox.push(&FromWorker::Call { command: "select.all".into(), args: json!({}) }.encode());
    assert!(inbox.failed());
    let (mut app, fake) = web_app();
    let id = "test.ui.web.flood";
    install_light(&mut app, id, false, "{}", "");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let w = fake.worker(0);
    for _ in 0..=plugin_runs::MAX_QUEUED {
        w.inbox.borrow_mut().push(&FromWorker::Ready { protocol: vectorcraft_plugins::worker::PROTOCOL }.encode());
    }
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && w.terminated.get());
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.worker(1).inbox.borrow_mut().push(&FromWorker::Ready { protocol: 0 }.encode());
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(1).terminated.get(), "another protocol");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.worker(2).inbox.borrow_mut().push(b"junk");
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(2).terminated.get(), "a message it can't read");
}

/// A worker that is ready only after the run's deadline is not sent the run, with or without a
/// dialog open: the run ends at its time budget.
#[test]
fn on_the_web_a_worker_ready_after_the_deadline_is_not_sent_the_run() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.readylate";
    install_light(&mut app, id, false, "{}", "");
    let late = vectorcraft_plugins::Limits::default().wall_time_ms as f64 + plugin_runs::GRACE_MS;
    for (k, dialog) in [(0, false), (1, true)] {
        fake.clock.set(0.0);
        app.run("plugin.dialog", json!({"id": id})).unwrap();
        if dialog {
            open_dialog(&app);
        }
        fake.clock.set(late);
        fake.ready(k);
        plugin_runs::poll(&mut app);
        assert!(fake.worker(k).sent.borrow().is_empty(), "dialog {dialog}: nothing is posted past the deadline");
        assert!(app.plugin_runs.running.is_empty() && fake.worker(k).terminated.get(), "dialog {dialog}");
        assert!(app.ui.status.contains("time budget"), "{}", app.ui.status);
    }
}

/// A run that holds the documents and fails while a dialog is open ends at once: its calls are
/// undone and the documents are free, without waiting for the dialog or the deadline.
#[test]
fn on_the_web_a_holding_run_that_fails_under_a_dialog_frees_the_documents() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.failsunderdialog";
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))"#;
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, "unreachable", TRIANGLE)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(app.session.plugin_calls_open());
    open_dialog(&app);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(0).terminated.get(), "{}", app.ui.status);
    assert!(!app.session.plugin_calls_open(), "the documents are free again");
    assert_eq!(app.session.doc().unwrap().doc, doc);
    assert!(app.ui.status.contains("failed"), "{}", app.ui.status);
}

/// A run whose document changes is stopped at once, also while a dialog is open.
#[test]
fn on_the_web_an_edit_ends_the_worker_while_a_dialog_is_open() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.staleunderdialog";
    install_light(&mut app, id, false, "{}", "");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    open_dialog(&app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(0).terminated.get(), "stopped once the document changed");
    assert_eq!(app.ui.status, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"));
}

/// A module checked while a run holds the documents installs once the run ends, without asking
/// for it again.
#[test]
fn on_the_web_a_checked_install_waits_for_the_run_that_holds_the_documents() {
    let (mut app, fake) = web_app();
    let (id, caller) = ("test.ui.web.installwaits", "test.ui.web.installwaits.caller");
    install_caller(&mut app, caller, TRIANGLE);
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE)).unwrap();
    let r = app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    assert_eq!(r, json!({"pending": true}));
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    assert!(app.session.plugin_calls_open());
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_none(), "not while the run holds the documents");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some(), "{}", app.ui.status);
    registry::remove(id);
}

/// A check that fails while a run holds the documents ends at once: its worker is terminated and
/// the status bar says why, while the run goes on holding them.
#[test]
fn on_the_web_a_failed_check_ends_while_a_run_holds_the_documents() {
    let (mut app, fake) = web_app();
    let (bad_id, caller) = ("test.ui.web.failswhileheld", "test.ui.web.failswhileheld.caller");
    install_caller(&mut app, caller, TRIANGLE);
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&traps)})).unwrap();
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(fake.worker(0).terminated.get(), "the check's worker ends");
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    assert!(app.session.plugin_calls_open(), "the run still holds the documents");
    assert!(registry::get(bad_id).is_none());
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

/// An edit the active tool computes on another thread (a Shape Builder merge) is applied before a
/// worker run is given the document, so the run sees it and its output still applies.
#[test]
fn on_the_web_a_worker_run_starts_after_the_tool_edit_in_progress() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.tooledit";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same"}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    point_at_overlap(&mut app);
    click_overlap(&mut app);
    let unmerged = app.session.doc().unwrap().doc.clone();
    assert_eq!(app.run(&format!("plugin.{id}.same"), json!({})).unwrap()["background"], true);
    assert!(!app.session.tool_editing(), "the merge is no longer in progress");
    assert_ne!(app.session.doc().unwrap().doc, unmerged, "the merge applied before the run was given the document");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same", "{}", app.ui.status);
}

/// One that starts while a worker runs goes before the worker's output, which was made without it
/// and does not apply.
#[test]
fn on_the_web_a_worker_s_output_does_not_apply_after_the_tool_edit_in_progress() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.tooledit.during";
    install_light(&mut app, id, false, "{}", "");
    point_at_overlap(&mut app);
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    click_overlap(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(!app.session.tool_editing(), "the merge applied");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Shape Builder", "nothing after the merge");
    assert_eq!(app.ui.status, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"));
}

/// A recovery round waits while a run holds the documents, since a run that fails or is canceled
/// undoes its edits, and runs once the run ends.
#[test]
fn recovery_copies_wait_for_the_run_that_holds_the_documents() {
    let store = std::sync::Arc::new(vectorcraft_engine::cmd::recovery::MemoryStore::default());
    let services = crate::Services { recovery_store: Some(store), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let id = "test.ui.recovery.holds";
    install_caller(&mut app, id, r#"{"objects":[]}"#);
    app.session.prefs.autosave_interval = 2;
    assert_eq!(crate::recovery::tick(&mut app, 10.0), 0);
    vectorcraft_engine::cmd::plugin::FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": id})).unwrap();
    assert_eq!(crate::recovery::tick(&mut app, 130.0), 0, "not while the run holds the documents");
    app.session.end_plugin_calls();
    assert_eq!(crate::recovery::tick(&mut app, 131.0), 1);
    registry::remove(id);
}
