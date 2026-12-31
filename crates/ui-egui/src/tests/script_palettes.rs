//! A script's ScriptUI palette in the app: it stays open on the dialog host after the run, follows
//! the session's palette, and a click on it waits in line and starts its handler's run on the next
//! frame.

use serde_json::json;
use vectorcraft_engine::script::{UiEvent, UiKind, UiValue};

use super::script_dialogs::{app, confirm, is_open};
use crate::dialogs::script_run::{NOTICE_KIND, ScriptNotice};
use crate::script_palettes::{self, PaletteWindow, with_palette};
use crate::{VectorcraftApp, menus, script_runs};

const TOOLS: &str = "#targetengine tools\nvar p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go'); \
                     go.onClick = function () { vc.log('clicked'); }; p.show();";

fn start(app: &mut VectorcraftApp, source: &str) {
    menus::run_ui_command(app, "ui.runScript", &json!({"source": source, "name": "p.js"})).unwrap().unwrap();
}

fn run_to_end(app: &mut VectorcraftApp) {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return;
        }
        script_runs::poll(app);
    }
    panic!("the script did not end");
}

/// Runs `source`, then follows its palettes into the dialog host. → the first palette's id.
fn shown(app: &mut VectorcraftApp, source: &str) -> u64 {
    start(app, source);
    run_to_end(app);
    follow(app);
    app.session.script_palettes()[0].id
}

/// The frame's follow of the session's palettes into the dialog host.
fn follow(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    script_palettes::show(app, &ctx);
}

/// One headless pass in which `f` runs. → how long until the pass asked for the next one;
/// `Duration::MAX` when it asked for none.
fn frame_delay(app: &mut VectorcraftApp, mut f: impl FnMut(&mut VectorcraftApp, &egui::Context)) -> std::time::Duration {
    let ctx = app.ui_ctx.clone().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let out = crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, |app, ui| f(app, ui.ctx()));
    out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
}

/// Runs passes of `f` until one asks for no frame at once. → whether one did.
fn settle(app: &mut VectorcraftApp, mut f: impl FnMut(&mut VectorcraftApp, &egui::Context)) -> bool {
    (0..10).any(|_| !frame_delay(app, &mut f).is_zero())
}

fn give(app: &VectorcraftApp, id: u64, event: UiEvent) {
    with_palette(app, id, |w| w.give(event)).unwrap();
}

#[test]
fn a_shown_palette_opens_on_the_dialog_host_and_closes_when_hidden() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    assert!(is_open::<PaletteWindow>(&app), "the palette stays open after the run");
    start(&mut app, "#targetengine tools\np.hide();");
    run_to_end(&mut app);
    follow(&mut app);
    assert!(with_palette(&app, id, |_| ()).is_none(), "a hidden palette's dialog closes");
    start(&mut app, "#targetengine tools\np.show();");
    run_to_end(&mut app);
    follow(&mut app);
    assert!(with_palette(&app, id, |_| ()).is_some(), "showing it again opens it");
}

/// Closes the palette `id` as a panic of its dialog does.
fn fail(app: &mut VectorcraftApp, id: u64) {
    let dialog = script_palettes::palette_id(id);
    let ctx = app.ui_ctx.clone().unwrap();
    assert!(app.close_failed_dialog(&ctx, dialog), "the palette was open");
}

/// A palette closed because it panicked stays closed while the session shows it, and opens when its script shows it
/// anew: in a run after the one that hid it, or in the same run.
#[test]
fn a_palette_that_panicked_opens_only_when_its_script_shows_it_anew() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    for runs in [&[("p.hide();", false), ("p.show();", true)][..], &[("p.hide(); p.show();", true)]] {
        fail(&mut app, id);
        follow(&mut app);
        assert!(with_palette(&app, id, |_| ()).is_none(), "the palette stays closed");
        for (source, open) in runs {
            start(&mut app, &format!("#targetengine tools\n{source}"));
            run_to_end(&mut app);
            follow(&mut app);
            assert_eq!(with_palette(&app, id, |_| ()).is_some(), *open, "{source}");
        }
    }
    // Shown anew while the dialog still draws the palette of the show before, which panics.
    start(&mut app, "#targetengine tools\np.hide(); p.show();");
    run_to_end(&mut app);
    fail(&mut app, id);
    follow(&mut app);
    assert!(with_palette(&app, id, |_| ()).is_some(), "the later show opens it");
}

#[test]
fn a_script_dialog_opens_while_a_palette_is_open() {
    let mut app = app();
    shown(&mut app, TOOLS);
    start(&mut app, "vc.log(confirm('Go?'));");
    for _ in 0..10_000 {
        if is_open::<ScriptNotice>(&app) {
            break;
        }
        assert!(app.session.script_running(), "the run waits at its confirm");
        script_runs::poll(&mut app);
    }
    assert!(is_open::<ScriptNotice>(&app), "the palette beside the documents does not keep the confirm from opening");
    assert!(is_open::<PaletteWindow>(&app));
}

/// A message reported while a palette shows (a save or export that failed in the background) waits its turn, and
/// the palette beside the documents does not keep it from opening.
#[test]
fn a_message_told_while_a_palette_is_open_opens_beside_it() {
    let mut app = app();
    shown(&mut app, TOOLS);
    crate::dialogs::confirm::tell(&mut app, "Could not save", "");
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| dialogs.with(|host| host.run(ui)));
    out.textures_delta.clear();
    assert!(is_open::<crate::dialogs::confirm::Message>(&app), "the message opens beside the palette");
    assert!(is_open::<PaletteWindow>(&app), "the palette stays open");
}

/// An export that ends while a palette shows asks about replacing files in the next frame, and a close that waits for
/// that export stays put off until the answer.
#[test]
fn a_waiting_close_follows_the_replace_question_asked_beside_a_palette() {
    use crate::background::{Kind, Waits, queue};
    use crate::dialogs::confirm::{ask_replace_files, open_replace_files};
    let mut app = app();
    shown(&mut app, TOOLS);
    let uid = app.session.active().unwrap().uid;
    let file = "/docs/Box.usda".to_string();
    let export = move |app: &mut VectorcraftApp| {
        ask_replace_files(app, uid, std::slice::from_ref(&file), &[], "", "edit.undo", json!({}));
        Ok(json!({}))
    };
    queue(&mut app, Waits::All, Kind::Export, "Exporting docs".into(), export).unwrap();
    assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending": "saving"}));
    let ctx = app.ui_ctx.clone().unwrap();
    let frames = |app: &mut VectorcraftApp| (0..2).for_each(|_| drop(crate::testing::app_frame(app, &ctx, egui::RawInput::default())));
    frames(&mut app);
    assert!(is_open::<PaletteWindow>(&app) && open_replace_files(&app).is_some(), "the question opens beside the palette");
    assert_eq!(app.session.documents().len(), 1, "the document stays until the question is answered");
    super::picks::answer_replace(&mut app, false);
    frames(&mut app);
    assert!(app.session.documents().is_empty(), "{}", app.ui.status);
}

/// A name picked in a save panel stays noted as free while the replace question is open, and is an ordinary name again
/// once that is answered, although a palette still shows.
#[test]
fn a_palette_does_not_keep_a_picked_name_noted() {
    use crate::dialogs::confirm::{ask_replace_files, open_replace_files};
    use vectorcraft_engine::cmd::fileio::{expect_new, expects_new};
    let mut app = app();
    shown(&mut app, TOOLS);
    let uid = app.session.active().unwrap().uid;
    let path = "/docs/picked-beside-a-palette.png".to_string();
    expect_new(&path);
    app.file_asks.picked_free.push(path.clone());
    ask_replace_files(&mut app, uid, &["/docs/Box.usda".to_string()], &[], "", "edit.undo", json!({}));
    let ctx = app.ui_ctx.clone().unwrap();
    let frames = |app: &mut VectorcraftApp| (0..2).for_each(|_| drop(crate::testing::app_frame(app, &ctx, egui::RawInput::default())));
    frames(&mut app);
    assert!(open_replace_files(&app).is_some() && expects_new(&path), "the question is open");
    super::picks::answer_replace(&mut app, false);
    frames(&mut app);
    assert!(is_open::<PaletteWindow>(&app), "the palette stays open");
    assert!(!expects_new(&path));
}

#[test]
fn a_palette_shown_before_a_modal_dialog_does_not_open_above_it() {
    let mut app = app();
    start(
        &mut app,
        "#targetengine tools\nvar p = new Window('palette', 'Tools'); p.add('button', undefined, 'Go'); p.show(); \
         var d = new Window('dialog', 'Ask'); d.add('button', undefined, 'OK'); vc.log(d.show());",
    );
    for _ in 0..10_000 {
        if app.session.script_window().is_some() {
            break;
        }
        script_runs::poll(&mut app);
    }
    assert!(app.session.script_window().is_some(), "the run waits at its dialog");
    script_runs::poll(&mut app);
    follow(&mut app);
    assert!(crate::dialogs::script_window::is_top(&app), "the modal dialog stays on top and takes its answers");
    assert!(!is_open::<PaletteWindow>(&app), "the palette waits for the modal dialog to close");
}

#[test]
fn a_palette_a_dialog_s_handler_shows_does_not_open_above_the_dialog() {
    let mut app = app();
    start(
        &mut app,
        "#targetengine tools\nvar p = new Window('palette', 'Tools'); var d = new Window('dialog', 'Ask'); \
         d.add('button', undefined, 'Go').onClick = function () { p.show(); p.update(); }; d.add('button', undefined, 'OK'); vc.log(d.show());",
    );
    let until_waiting = |app: &mut VectorcraftApp| {
        let mut paused = false;
        for _ in 0..10_000 {
            script_runs::poll(app);
            follow(app);
            if app.session.script_window().is_some() {
                return paused;
            }
            paused |= !app.session.script_palettes().is_empty();
        }
        panic!("the dialog does not wait");
    };
    until_waiting(&mut app);
    app.session.script_window_answer(UiEvent::Click(1)).unwrap();
    assert!(until_waiting(&mut app), "the handler paused with its palette shown");
    assert!(crate::dialogs::script_window::is_top(&app), "the modal dialog stays on top and takes its answers");
    assert!(!is_open::<PaletteWindow>(&app));
    app.session.script_window_answer(UiEvent::Click(2)).unwrap();
    run_to_end(&mut app);
    follow(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!([1]));
    assert!(is_open::<PaletteWindow>(&app), "the palette opens once the dialog has closed");
}

#[test]
fn a_click_on_a_palette_asks_for_the_frame_that_starts_its_run() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    assert!(settle(&mut app, |_, _| {}), "an idle pass asks for no other");
    give(&app, id, UiEvent::Click(1));
    assert!(frame_delay(&mut app, script_palettes::show).is_zero(), "the click asks for the next frame");
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    script_runs::poll(&mut app);
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked"]));
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

/// A palette's handler cannot save another document to the file that a background Save As is still giving its document,
/// and can once that save has failed. No command runs between the save's start or end and the click.
#[test]
fn a_palette_does_not_save_to_a_file_that_another_document_is_being_saved_to() {
    let folder = crate::tests_folder::Folder::new("ui-palette-saving-elsewhere");
    let script = folder.file(
        "save.js",
        b"#targetengine tools\nvar p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go'); \
          var f = new File(Folder.userData.fsName + '/same.vectorcraft'); vc.log(f.fsName); \
          go.onClick = function () { Folder.userData; try { app.activeDocument.saveAs(f); vc.log('saved'); } catch (e) { vc.log(String(e)); } }; p.show();",
    );
    let mut app = app();
    app.session.attach_script_data(folder.join("Script Data"));
    app.services.write_shared = Some(std::sync::Arc::new(|_: &str, _: &[u8]| Err("write failed".into())));
    crate::testing::background::with_jobs(&mut app, std::sync::Arc::new(craft::host::InlineJobs));
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    menus::run_ui_command(&mut app, "ui.runScript", &json!({"path": script})).unwrap().unwrap();
    run_to_end(&mut app);
    let id = app.session.script_palettes()[0].id;
    let path = app.session.script_report().unwrap()["log"][0].as_str().unwrap().to_string();
    let click = |app: &mut VectorcraftApp| {
        app.session.script_palette_event(id, UiEvent::Click(1)).unwrap();
        script_runs::poll(app);
        run_to_end(app);
        app.session.script_report().unwrap()["log"][0].as_str().unwrap().to_string()
    };

    assert_eq!(app.run("file.saveAs", json!({"path": path})).unwrap()["background"], true);
    assert!(app.session.set_active(0));
    let refused = click(&mut app);
    assert!(refused.contains("open in another document"), "{refused}");
    assert_eq!(app.session.documents().iter().filter(|st| st.path.is_some()).count(), 0);

    crate::background::wait_all(&mut app);
    assert_eq!(click(&mut app), "saved", "the save that failed no longer keeps the file");
    let files: Vec<_> = app.session.documents().iter().map(|st| st.path.is_some()).collect();
    assert_eq!(files, [true, false]);
}

#[test]
fn recorded_palette_events_keep_their_scopes_across_the_engine_handoff() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    for recorded_confined in [false, true] {
        let mut app = app();
        let id = shown(&mut app, TOOLS);
        if recorded_confined {
            confine(Some(&roots), || give(&app, id, UiEvent::Click(1)));
            unconfined(|| follow(&mut app));
        } else {
            unconfined(|| give(&app, id, UiEvent::Click(1)));
            confine(Some(&roots), || follow(&mut app));
        }
        unconfined(|| {
            start(&mut app, "#targetengine tools\np.update(); vc.log('after');");
            run_to_end(&mut app);
        });
        if recorded_confined {
            assert_eq!(app.session.script_report().unwrap()["log"], json!(["after"]));
            assert_eq!(app.session.script_palette_events_waiting(), 1);
            unconfined(|| {
                script_runs::poll(&mut app);
                run_to_end(&mut app);
            });
            assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked"]));
        } else {
            assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked", "after"]));
        }
        assert_eq!(app.session.script_palette_events_waiting(), 0);
    }
}

#[test]
fn a_recorded_text_change_is_not_given_again_in_a_later_clicks_scope() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine texts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed'); }; \
         go.onClick = function () { vc.log('clicked'); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    confine(Some(&roots), || {
        with_palette(&app, id, |w| {
            w.type_text(1, "typed");
            w.give(UiEvent::Change(1, UiValue::Text("typed".into())));
        })
        .unwrap();
    });
    unconfined(|| {
        give(&app, id, UiEvent::Click(2));
        follow(&mut app);
        start(&mut app, "#targetengine texts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked", "a"]));
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    unconfined(|| {
        script_runs::poll(&mut app);
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["changed"]));
    assert_eq!(app.session.script_palettes()[0].dialog.nodes[1].text, "typed");
}

#[test]
fn a_typed_text_goes_to_the_script_in_the_scope_it_was_typed_in() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed'); }; \
         go.onClick = function () { vc.log('clicked'); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
    unconfined(|| {
        give(&app, id, UiEvent::Click(2));
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "the text and the click that gave it wait in the confined scope");
    assert_eq!(app.session.script_palette_events_waiting(), 2);
    for expected in ["changed", "clicked"] {
        unconfined(|| {
            script_runs::poll(&mut app);
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
    }
    assert_eq!(app.session.script_palettes()[0].dialog.nodes[1].text, "typed");
}

#[test]
fn a_click_or_close_narrows_the_scope_of_the_draft_it_commits() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    for closing in [UiEvent::Click(2), UiEvent::Close] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
             var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed'); }; \
             go.onClick = function () { vc.log('clicked ' + t.text); }; \
             p.onClose = function () { vc.log('closed ' + t.text); return false; }; p.show();",
        );
        unconfined(|| with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
        confine(Some(&roots), || give(&app, id, closing.clone()));
        unconfined(|| {
            follow(&mut app);
            start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "the committed draft waits in the confined scope");
        assert_eq!(app.session.script_palette_events_waiting(), 2);
        let last = if matches!(closing, UiEvent::Close) { "closed typed" } else { "clicked typed" };
        for expected in ["changed", last] {
            unconfined(|| {
                script_runs::poll(&mut app);
                run_to_end(&mut app);
            });
            assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
        }
        assert_eq!(app.session.script_palette_events_waiting(), 0);
    }
}

#[test]
fn a_click_reads_a_typed_text_that_matches_the_field_while_another_change_of_it_waits() {
    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); go.onClick = function () { vc.log('clicked ' + t.text); }; p.show();",
    );
    app.session.script_palette_event(id, UiEvent::Change(1, UiValue::Text("b".into()))).unwrap();
    // The person types the field's text back and clicks before the change to `b` is delivered.
    with_palette(&app, id, |w| w.type_text(1, "a")).unwrap();
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    let mut logs = Vec::new();
    for _ in 0..10 {
        script_runs::poll(&mut app);
        if !app.session.script_running() && app.session.script_palette_events_waiting() == 0 {
            break;
        }
        run_to_end(&mut app);
        logs.extend(app.session.script_report().unwrap()["log"].as_array().cloned().unwrap_or_default());
    }
    run_to_end(&mut app);
    if let Some(report) = app.session.script_report() {
        logs.extend(report["log"].as_array().cloned().unwrap_or_default());
    }
    assert!(logs.contains(&json!("clicked a")), "the click reads the text the person typed: {logs:?}");
    assert!(!logs.contains(&json!("clicked b")), "{logs:?}");
}

#[test]
fn focus_loss_commits_a_restored_text_while_another_change_of_the_field_waits() {
    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); go.onClick = function () { vc.log('clicked ' + t.text); }; p.show();",
    );
    app.session.script_palette_event(id, UiEvent::Change(1, UiValue::Text("b".into()))).unwrap();
    follow(&mut app);
    with_palette(&app, id, |w| w.type_text(1, "a")).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let paint = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput { events, ..Default::default() };
        crate::testing::part_frame(app, &ctx, raw, |app, ui| {
            with_palette(app, id, |w| w.paint(ui));
        });
    };
    paint(&mut app, Vec::new());
    // Tab gives the edit field, the palette's first control, the keyboard focus.
    let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    paint(&mut app, vec![tab(true), tab(false)]);
    paint(&mut app, Vec::new());
    let focused = ctx.memory(|m| m.focused()).expect("the edit field has the keyboard focus");
    assert!(ctx.text_edit_focused());
    assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).flatten().as_deref(), Some("a"));
    // Tab moves the keyboard focus on to the Go button, and the pass after it gives the field's text to the script.
    paint(&mut app, vec![tab(true), tab(false)]);
    paint(&mut app, Vec::new());
    paint(&mut app, Vec::new());
    assert_ne!(ctx.memory(|m| m.focused()), Some(focused), "the edit field lost the keyboard focus");
    assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).flatten(), None, "focus loss gives the typed text");
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1, "focus loss merges the restored text into the waiting change");
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 2, "the click follows the restored text");
    for _ in 0..2 {
        assert!(script_palettes::start_next(&mut app));
        run_to_end(&mut app);
    }
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked a"]));
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

/// The click on Normalize waits and sets the field to another text. The person then takes the field
/// back to the text it shows and leaves it, in the frame after the click or a later one, or clicks Go
/// with the text still in it.
#[test]
fn a_text_typed_back_while_a_click_waits_is_the_one_a_later_click_reads() {
    for (leaves, frames) in [(true, 1), (true, 2), (false, 1), (false, 2)] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
             var n = p.add('button', undefined, 'Normalize'); n.onClick = function () { t.text = 'Bob'; }; \
             var go = p.add('button', undefined, 'Go'); go.onClick = function () { vc.log('clicked ' + t.text); }; p.show();",
        );
        give(&app, id, UiEvent::Click(2));
        for _ in 0..frames {
            follow(&mut app);
        }
        assert_eq!(app.session.script_palette_events_waiting(), 1);
        if leaves {
            with_palette(&app, id, |w| w.commit_text(1, "a")).unwrap();
        } else {
            with_palette(&app, id, |w| w.type_text(1, "a")).unwrap();
        }
        give(&app, id, UiEvent::Click(3));
        follow(&mut app);
        assert_eq!(app.session.script_palette_events_waiting(), 3, "the text waits between the clicks, {frames} frames after the first");
        for _ in 0..3 {
            assert!(script_palettes::start_next(&mut app));
            run_to_end(&mut app);
        }
        assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked a"]));
    }
}

/// A click in one palette may change a field of another palette of its engine, so a text typed back
/// in that field in the next frame is given to the script.
#[test]
fn a_text_typed_back_after_a_click_in_another_palette_of_the_engine_is_given() {
    let mut app = app();
    let fields = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); p.show(); \
         var q = new Window('palette'); var n = q.add('button', undefined, 'Normalize'); n.onClick = function () { t.text = 'Bob'; }; q.show();",
    );
    let buttons = app.session.script_palettes()[1].id;
    give(&app, buttons, UiEvent::Click(1));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    with_palette(&app, fields, |w| w.commit_text(1, "a")).unwrap();
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 2, "the text waits after the click");
}

#[test]
fn escape_in_a_palette_s_field_drops_the_typed_text_also_while_an_event_waits() {
    for waits in [false, true] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
             var go = p.add('button', undefined, 'Go'); go.onClick = function () { vc.log(t.text); }; p.show();",
        );
        if waits {
            give(&app, id, UiEvent::Click(2));
            follow(&mut app);
        }
        follow(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let paint = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
            let raw = egui::RawInput { events, ..Default::default() };
            crate::testing::part_frame(app, &ctx, raw, |app, ui| {
                with_palette(app, id, |w| w.paint(ui));
            });
        };
        let press =
            |key| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
        paint(&mut app, Vec::new());
        // Tab gives the edit field, the palette's first control, the keyboard focus.
        paint(&mut app, press(egui::Key::Tab).to_vec());
        paint(&mut app, Vec::new());
        paint(&mut app, vec![egui::Event::Text("Ann".into())]);
        let typed = |app: &VectorcraftApp| with_palette(app, id, |w| w.typed(1).map(str::to_string)).flatten();
        assert_ne!(typed(&app), None, "the field keeps the typed text, with an event waiting: {waits}");
        paint(&mut app, press(egui::Key::Escape).to_vec());
        paint(&mut app, Vec::new());
        assert_eq!(typed(&app), None, "Escape takes the typing back, with an event waiting: {waits}");
        assert_eq!(with_palette(&app, id, |w| w.shown_text(1)).flatten().as_deref(), Some("a"));
    }
}

/// Only a run of the palette's engine can set its field, so a text typed back during another run is
/// no change.
#[test]
fn a_text_typed_back_during_a_run_is_given_only_when_the_run_has_the_palette_s_engine() {
    for (engine, waiting) in [("#targetengine fields\n", 1), ("#targetengine others\n", 0), ("", 0)] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); \
             t.onChange = function () { vc.log(t.text); }; p.show();",
        );
        start(&mut app, &format!("{engine}while (true) {{}}"));
        script_runs::poll(&mut app);
        assert!(app.session.script_running());
        follow(&mut app);
        with_palette(&app, id, |w| w.commit_text(1, "old")).unwrap();
        follow(&mut app);
        assert_eq!(app.session.script_palette_events_waiting(), waiting, "a run with {engine:?}");
        assert!(app.session.script_abandon());
    }
}

#[test]
fn a_text_typed_in_two_scopes_goes_to_the_script_in_what_both_allow() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         t.onChange = function () { vc.log('changed'); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    unconfined(|| with_palette(&app, id, |w| w.type_text(1, "ty")).unwrap());
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| w.commit_text(1, "typed")).unwrap();
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "the text waits in the confined scope");
    assert_eq!(app.session.script_palette_events_waiting(), 1);
}

#[test]
fn a_click_in_the_pass_that_gives_a_text_runs_after_the_text() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed'); }; \
         go.onClick = function () { vc.log('clicked ' + t.text); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| w.pass(&[(1, None)], vec![UiEvent::Change(1, UiValue::Text("typed".into())), UiEvent::Click(2)])).unwrap();
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "the click waits with the text it follows");
    assert_eq!(app.session.script_palette_events_waiting(), 2);
}

#[test]
fn a_click_reported_before_a_text_commit_waits_in_the_texts_scope() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var go = p.add('button', undefined, 'Go'); \
         var t = p.add('edittext', undefined, 'a'); t.onChange = function () { vc.log('changed'); }; \
         go.onClick = function () { vc.log('clicked ' + t.text); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(2, "typed")).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| w.pass(&[(2, None)], vec![UiEvent::Click(1), UiEvent::Change(2, UiValue::Text("typed".into()))])).unwrap();
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "both events wait in the text's confined scope");
    assert_eq!(app.session.script_palette_events_waiting(), 2);
    for expected in ["changed", "clicked typed"] {
        unconfined(|| {
            script_runs::poll(&mut app);
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
    }
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

#[test]
fn a_pass_orders_changes_before_a_click_before_splitting_scopes() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var a = p.add('edittext', undefined, 'a'); \
         var b = p.add('edittext', undefined, 'b'); var go = p.add('button', undefined, 'Go'); \
         a.onChange = function () { vc.log('first ' + a.text); }; b.onChange = function () { vc.log('second ' + b.text); }; \
         go.onClick = function () { vc.log(a.text + ' ' + b.text); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    unconfined(|| with_palette(&app, id, |w| w.type_text(1, "first")).unwrap());
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(2, "second")).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| {
            w.pass(
                &[(1, None), (2, None)],
                vec![UiEvent::Click(3), UiEvent::Change(1, UiValue::Text("first".into())), UiEvent::Change(2, UiValue::Text("second".into()))],
            );
        })
        .unwrap();
        follow(&mut app);
    });
    assert_eq!(app.session.script_palette_events_waiting(), 3);
    for expected in ["first first", "second second", "first second"] {
        unconfined(|| {
            script_runs::poll(&mut app);
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
    }
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

#[test]
fn a_focus_loss_and_click_or_close_keep_another_drafts_scope_independent() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    for closing in [UiEvent::Click(3), UiEvent::Close] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine drafts\nvar p = new Window('palette'); var a = p.add('edittext', undefined, 'a'); \
             var b = p.add('edittext', undefined, 'b'); var go = p.add('button', undefined, 'Go'); \
             a.onChange = function () { vc.log('first ' + a.text); }; b.onChange = function () { vc.log('second ' + b.text); }; \
             go.onClick = function () { vc.log(a.text + ' ' + b.text); }; \
             p.onClose = function () { vc.log(a.text + ' ' + b.text); return false; }; p.show();",
        );
        confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(1, "first")).unwrap());
        unconfined(|| {
            with_palette(&app, id, |w| {
                w.type_text(2, "second");
                w.pass(&[(1, None)], vec![UiEvent::Change(1, UiValue::Text("first".into())), closing]);
            })
            .unwrap();
            follow(&mut app);
            start(&mut app, "#targetengine drafts\np.update(); vc.log(a.text + ' ' + b.text);");
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!(["second second", "a second"]));
        assert_eq!(app.session.script_palette_events_waiting(), 2);
        for expected in ["first first", "first second"] {
            unconfined(|| {
                script_runs::poll(&mut app);
                run_to_end(&mut app);
            });
            assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
        }
        assert_eq!(app.session.script_palette_events_waiting(), 0);
    }
}

#[test]
fn buffered_passes_keep_a_click_or_close_before_a_later_text_commit() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    for confined in [false, true] {
        for closing in [UiEvent::Click(2), UiEvent::Close] {
            let mut app = app();
            let id = shown(
                &mut app,
                "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
                 var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed ' + t.text); }; \
                 go.onClick = function () { vc.log('clicked ' + t.text); }; \
                 p.onClose = function () { vc.log('closed ' + t.text); return false; }; p.show();",
            );
            let first = if matches!(closing, UiEvent::Close) { "closed a" } else { "clicked a" };
            let record = || {
                with_palette(&app, id, |w| {
                    w.pass(&[], vec![closing]);
                    w.type_text(1, "typed");
                    w.commit_text(1, "typed");
                })
                .unwrap();
            };
            if confined {
                confine(Some(&roots), record);
            } else {
                unconfined(record);
            }
            unconfined(|| follow(&mut app));
            assert_eq!(app.session.script_palette_events_waiting(), 2);
            for expected in [first, "changed typed"] {
                unconfined(|| {
                    script_runs::poll(&mut app);
                    run_to_end(&mut app);
                });
                assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
            }
            assert_eq!(app.session.script_palette_events_waiting(), 0);
        }
    }
}

#[test]
fn a_buffered_click_or_close_does_not_give_a_text_typed_after_it() {
    for closing in [UiEvent::Click(2), UiEvent::Close] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine later\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
             var go = p.add('button', undefined, 'Go'); t.onChange = function () { vc.log('changed ' + t.text); }; \
             go.onClick = function () { vc.log('clicked ' + t.text); }; \
             p.onClose = function () { vc.log('closed ' + t.text); return false; }; p.show();",
        );
        let first = if matches!(closing, UiEvent::Close) { "closed" } else { "clicked" };
        with_palette(&app, id, |w| {
            w.type_text(1, "early");
            w.pass(&[], vec![closing]);
            w.type_text(1, "later");
        })
        .unwrap();
        follow(&mut app);
        assert_eq!(app.session.script_palette_events_waiting(), 2);
        for expected in ["changed early".to_string(), format!("{first} early")] {
            script_runs::poll(&mut app);
            run_to_end(&mut app);
            assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
        }
        assert_eq!(app.session.script_palette_events_waiting(), 0);
        assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).unwrap().as_deref(), Some("later"));
    }
}

#[test]
fn a_click_or_close_commits_drafts_in_dialog_order_across_scopes() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    for closing in [UiEvent::Click(3), UiEvent::Close] {
        let mut app = app();
        let id = shown(
            &mut app,
            "#targetengine drafts\nvar p = new Window('palette'); var a = p.add('edittext', undefined, 'a'); \
             var b = p.add('edittext', undefined, 'b'); var go = p.add('button', undefined, 'Go'); \
             a.onChange = function () { vc.log('first ' + a.text); }; b.onChange = function () { vc.log('second ' + a.text); }; \
             go.onClick = function () { vc.log(a.text + ' ' + b.text); }; \
             p.onClose = function () { vc.log(a.text + ' ' + b.text); return false; }; p.show();",
        );
        let long = "x".repeat(16 * 1024 + 1);
        confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(2, &long)).unwrap());
        unconfined(|| {
            with_palette(&app, id, |w| w.type_text(1, "first")).unwrap();
            give(&app, id, closing.clone());
            follow(&mut app);
        });
        assert_eq!(app.session.script_palette_events_waiting(), 0, "every draft is validated before any is queued");
        assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).unwrap(), Some("first".into()));
        assert_eq!(with_palette(&app, id, |w| w.typed(2).map(str::to_string)).unwrap(), Some(long));
        confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(2, "second")).unwrap());
        unconfined(|| {
            give(&app, id, closing);
            follow(&mut app);
        });
        assert_eq!(app.session.script_palette_events_waiting(), 3);
        for expected in ["first first", "second first", "first second"] {
            unconfined(|| {
                script_runs::poll(&mut app);
                run_to_end(&mut app);
            });
            assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
        }
        assert_eq!(app.session.script_palette_events_waiting(), 0);
    }
}

#[test]
fn a_click_that_flushes_two_scopes_keeps_each_texts_scope() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var a = p.add('edittext', undefined, 'a'); \
         var b = p.add('edittext', undefined, 'b'); var go = p.add('button', undefined, 'Go'); \
         a.onChange = function () { vc.log('wide ' + a.text); }; b.onChange = function () { vc.log('narrow ' + b.text); }; \
         go.onClick = function () { vc.log(a.text + ' ' + b.text); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    unconfined(|| with_palette(&app, id, |w| w.type_text(1, "first")).unwrap());
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(2, "second")).unwrap());
    unconfined(|| {
        give(&app, id, UiEvent::Click(3));
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(a.text + ' ' + b.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["wide first", "first b"]), "the wide change runs in the wide scope");
    assert_eq!(app.session.script_palette_events_waiting(), 2, "the narrow change and the click still wait");
    for expected in ["narrow second", "first second"] {
        unconfined(|| {
            script_runs::poll(&mut app);
            run_to_end(&mut app);
        });
        assert_eq!(app.session.script_report().unwrap()["log"], json!([expected]));
    }
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

#[test]
fn a_pass_that_leaves_a_typed_text_as_it_was_keeps_its_scope() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         t.onChange = function () { vc.log('changed'); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    unconfined(|| with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
    confine(Some(&roots), || with_palette(&app, id, |w| w.pass(&[(1, Some("typed"))], Vec::new())).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| w.commit_text(1, "typed")).unwrap();
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["changed", "typed"]));
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

#[test]
fn a_text_given_at_enter_goes_to_the_script_in_the_scope_it_was_typed_in() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine drafts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         t.onChange = function () { vc.log('changed'); }; p.show();",
    );
    let roots = AutomationRoots::new(&[&std::env::temp_dir()], &[]).unwrap().unwrap();
    confine(Some(&roots), || with_palette(&app, id, |w| w.type_text(1, "typed")).unwrap());
    unconfined(|| {
        with_palette(&app, id, |w| w.commit_text(1, "typed")).unwrap();
        follow(&mut app);
        start(&mut app, "#targetengine drafts\np.update(); vc.log(t.text);");
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["a"]), "the text waits in its confined scope");
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    unconfined(|| {
        script_runs::poll(&mut app);
        run_to_end(&mut app);
    });
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["changed"]));
}

#[test]
fn a_click_waiting_behind_a_run_at_its_dialog_asks_for_no_frames() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    start(&mut app, "vc.log(confirm('Go?'));");
    for _ in 0..10_000 {
        if app.session.script_dialog().is_some() {
            break;
        }
        script_runs::poll(&mut app);
    }
    assert!(app.session.script_dialog().is_some(), "the run waits at its confirm");
    give(&app, id, UiEvent::Click(1));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    let delay = settled_delay(&mut app);
    assert_eq!(delay, std::time::Duration::MAX, "the waiting click asks for no frames, now or later, while the run waits for its answer");
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the click still waits");
}

#[test]
fn a_confirm_from_a_palette_s_button_opens_and_answers_the_handler() {
    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine tools\nvar p = new Window('palette'); var go = p.add('button', undefined, 'Go'); \
         go.onClick = function () { vc.log(confirm('Go?')); }; p.show();",
    );
    give(&app, id, UiEvent::Click(1));
    follow(&mut app);
    for _ in 0..10_000 {
        script_runs::poll(&mut app);
        if is_open::<ScriptNotice>(&app) {
            break;
        }
    }
    assert!(is_open::<ScriptNotice>(&app), "the confirm opens beside the palette");
    assert!(confirm(&mut app, NOTICE_KIND));
    run_to_end(&mut app);
    follow(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!([true]));
    assert!(with_palette(&app, id, |_| ()).is_some(), "the palette stays open");
}

/// Runs the app's ticks until one asks for no later frame, at most five. → the last one's delay.
fn settled_delay(app: &mut VectorcraftApp) -> std::time::Duration {
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
    let mut delay = std::time::Duration::ZERO;
    for _ in 0..5 {
        delay = frame_delay(app, |app, ctx| app.tick(ctx));
        if delay == std::time::Duration::MAX {
            break;
        }
    }
    delay
}

#[test]
fn a_click_waiting_for_an_open_undo_group_asks_for_no_frames_and_runs_after_it() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    give(&app, id, UiEvent::Click(1));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    let delay = settled_delay(&mut app);
    assert_eq!(delay, std::time::Duration::MAX, "the waiting click asks for no frames, now or later, while the undo group is open");
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the click still waits");
    app.run("edit.undoGroup.end", json!({})).unwrap();
    frame_delay(&mut app, |app, ctx| app.tick(ctx));
    assert_eq!(app.session.script_palette_events_waiting(), 0, "with the group ended the next frame starts the click's run");
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked"]));
}

#[test]
fn a_given_text_stays_in_its_field_while_its_change_waits_for_a_run() {
    let mut app = app();
    let source = "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); \
                  t.onChange = function () { vc.log(t.text); }; p.show();";
    let id = shown(&mut app, source);
    start(&mut app, "while (true) {}");
    script_runs::poll(&mut app);
    assert!(app.session.script_running());
    with_palette(&app, id, |w| w.commit_text(1, "new")).unwrap();
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the change waits for the run");
    follow(&mut app);
    let shown = |app: &VectorcraftApp| with_palette(app, id, |w| w.shown_text(1)).flatten();
    assert_eq!(shown(&app).as_deref(), Some("new"), "the field keeps the given text while its change waits");
    assert!(app.session.script_abandon());
    assert!(script_palettes::start_next(&mut app));
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["new"]));
    follow(&mut app);
    follow(&mut app);
    assert_eq!(shown(&app).as_deref(), Some("new"), "the field holds the text the script took");
}

#[test]
fn a_given_text_stays_in_its_field_while_its_change_waits_after_a_run_set_the_field_to_it() {
    let mut app = app();
    let source = "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); \
                  t.onChange = function () { vc.log('change ' + t.text); }; p.show();";
    let id = shown(&mut app, source);
    start(&mut app, "while (true) {}");
    script_runs::poll(&mut app);
    with_palette(&app, id, |w| w.commit_text(1, "A")).unwrap();
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the change waits for the run");
    assert!(app.session.script_abandon());
    let shown = |app: &VectorcraftApp| with_palette(app, id, |w| w.shown_text(1)).flatten();
    // Runs before the change's set the field to the given text, then to another one.
    for text in ["A", "B"] {
        start(&mut app, &format!("#targetengine fields\nt.text = '{text}';"));
        run_to_end(&mut app);
        follow(&mut app);
        assert_eq!(app.session.script_palette_events_waiting(), 1, "the change still waits after the run that set {text}");
        assert_eq!(shown(&app).as_deref(), Some("A"), "the field keeps the given text after the run that set {text}");
    }
    assert!(script_palettes::start_next(&mut app));
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["change A"]));
}

#[test]
fn a_typed_text_a_click_gives_stays_in_its_field_while_its_change_waits_for_a_run() {
    let mut app = app();
    let source = "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); \
                  var b = p.add('button', undefined, 'Go'); b.onClick = function () { vc.log(t.text); }; p.show();";
    let id = shown(&mut app, source);
    start(&mut app, "while (true) {}");
    script_runs::poll(&mut app);
    assert!(app.session.script_running());
    with_palette(&app, id, |w| w.type_text(1, "new")).unwrap();
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 2, "the typed change and the click wait for the run");
    follow(&mut app);
    let shown = with_palette(&app, id, |w| w.shown_text(1)).flatten();
    assert_eq!(shown.as_deref(), Some("new"), "the field keeps the typed text the click gave");
    assert!(app.session.script_abandon());
}

#[test]
fn a_given_text_leaves_its_field_once_a_running_update_took_its_change() {
    let mut app = app();
    let source = "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); \
                  var b = p.add('button', undefined, 'Go'); t.onChange = function () { t.text = t.text.toUpperCase(); }; \
                  b.onClick = function () {}; p.show();";
    let id = shown(&mut app, source);
    start(&mut app, "#targetengine fields\nwhile (true) { p.update(); }");
    script_runs::poll(&mut app);
    with_palette(&app, id, |w| w.commit_text(1, "new")).unwrap();
    follow(&mut app);
    // The palette's controls go to the app before the click after the change is taken.
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    for _ in 0..10_000 {
        if app.session.script_palette_events_waiting() == 0 {
            break;
        }
        script_runs::poll(&mut app);
    }
    assert_eq!(app.session.script_palette_events_waiting(), 0, "update() took both events");
    assert!(app.session.script_running());
    follow(&mut app);
    let shown = with_palette(&app, id, |w| w.shown_text(1)).flatten();
    assert_eq!(shown.as_deref(), Some("NEW"), "the field shows the text the handler set");
    assert!(app.session.script_abandon());
}

#[test]
fn a_given_text_the_script_refuses_stays_in_its_field_after_the_next_pass() {
    let mut app = app();
    let source = "#targetengine fields\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'old'); p.show();";
    let id = shown(&mut app, source);
    let long = "x".repeat(crate::dialogs::script_window::DRAFT_CHARS / 2 + 1);
    with_palette(&app, id, |w| w.commit_text(1, &long)).unwrap();
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 0, "the text is too long for the script");
    let ctx = app.ui_ctx.clone().unwrap();
    crate::testing::part_frame(&mut app, &ctx, egui::RawInput::default(), |app, ui| {
        with_palette(app, id, |w| w.paint(ui));
    });
    follow(&mut app);
    assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).flatten().as_deref(), Some(long.as_str()));
}

#[test]
fn a_click_whose_run_cannot_begin_after_a_stopped_run_shows_its_own_error() {
    let mut app = app();
    let id = shown(&mut app, TOOLS);
    start(&mut app, "while (true) {}");
    script_runs::poll(&mut app);
    assert!(app.session.script_abandon());
    assert_eq!(app.session.script_report().unwrap()["kind"], "stopped");
    // The document has changes, and the session has nowhere to keep a recovery copy of it.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.script_copy_first = true;
    give(&app, id, UiEvent::Click(1));
    follow(&mut app);
    assert!(!script_palettes::start_next(&mut app));
    assert!(app.ui.status.contains("recovery copy"), "{}", app.ui.status);
}

#[test]
fn a_click_whose_run_cannot_begin_asks_for_no_frame_until_the_next_input() {
    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine two\nvar p = new Window('palette'); p.add('button', undefined, 'A').onClick = function () { vc.log('a'); }; \
         p.add('button', undefined, 'B').onClick = function () { vc.log('b'); }; p.show();",
    );
    // The document has changes, and the session has nowhere to keep a recovery copy of it.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.script_copy_first = true;
    give(&app, id, UiEvent::Click(1));
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert!(!script_palettes::start_next(&mut app));
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the second click still waits");
    assert!(!script_palettes::can_start(&app), "the failed start does not retry, nor ask for a frame, on every pass");
    // An event given without the window, as automation gives one, changes what the start depends on.
    app.session.script_palette_event(id, UiEvent::Click(1)).unwrap();
    assert!(script_palettes::can_start(&app), "a change of the edit state lets the start try again");
    assert!(!script_palettes::start_next(&mut app));
    assert!(!script_palettes::can_start(&app));
    let ctx = app.ui_ctx.clone().unwrap();
    let input = egui::RawInput { events: vec![egui::Event::PointerGone], ..Default::default() };
    crate::testing::part_frame(&mut app, &ctx, input, |app, ui| script_palettes::clear_failed_start(app, ui.ctx()));
    assert!(script_palettes::can_start(&app), "the person's next input lets the click try again");
    app.session.script_copy_first = false;
    assert!(script_palettes::start_next(&mut app));
}

#[test]
fn a_failed_palette_start_retries_after_recovery_settings_change_without_input() {
    let mut app = app();
    let id = shown(
        &mut app,
        "#targetengine retries\nvar p = new Window('palette'); \
         for (var i = 0; i < 3; i++) { p.add('button', undefined, 'Go ' + i).onClick = function () { vc.log('clicked'); }; } p.show();",
    );
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.script_copy_first = true;
    for i in 1..=3 {
        give(&app, id, UiEvent::Click(i));
    }
    follow(&mut app);
    assert!(!script_palettes::start_next(&mut app));
    assert_eq!(app.session.script_palette_events_waiting(), 2);
    assert!(!script_palettes::can_start(&app));
    assert_eq!(settled_delay(&mut app), std::time::Duration::MAX, "the failed start asks for no frames");
    app.session.execute("prefs.set", &json!({"key": "recoveryOffForComplex", "value": true})).unwrap();
    assert!(script_palettes::can_start(&app), "automation can change the recovery condition without window input");
    assert!(!script_palettes::start_next(&mut app), "the missing recovery store still prevents a start");
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    assert!(!script_palettes::can_start(&app));
    assert_eq!(settled_delay(&mut app), std::time::Duration::MAX, "a repeated failure still asks for no frames");
    app.session.script_copy_first = false;
    assert!(script_palettes::can_start(&app), "disabling the recovery prerequisite permits another attempt");
    assert!(script_palettes::start_next(&mut app));
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["clicked"]));
    assert_eq!(app.session.script_palette_events_waiting(), 0);
}

#[test]
fn a_typed_text_stays_in_its_field_when_a_run_adds_a_control_before_it() {
    let mut app = app();
    let source = "#targetengine places\nvar p = new Window('palette'); var g = p.add('group'); g.add('button', undefined, 'First'); \
                  var t = p.add('edittext', undefined, ''); p.show();";
    let id = shown(&mut app, source);
    assert_eq!(app.session.script_palettes()[0].dialog.nodes[3].kind, UiKind::EditText);
    with_palette(&app, id, |w| w.type_text(3, "typed")).unwrap();
    start(&mut app, "#targetengine places\ng.add('button', undefined, 'Added');");
    run_to_end(&mut app);
    follow(&mut app);
    assert_eq!(app.session.script_palettes()[0].dialog.nodes[4].kind, UiKind::EditText, "the added button comes before the field");
    assert_eq!(with_palette(&app, id, |w| w.typed(4).map(str::to_string)).unwrap().as_deref(), Some("typed"));
    assert_eq!(with_palette(&app, id, |w| w.typed(3).map(str::to_string)).unwrap(), None);
}

#[test]
fn a_click_given_before_a_run_removes_a_control_before_it_reaches_its_button() {
    let mut app = app();
    let source = "#targetengine moves\nvar p = new Window('palette'); var a = p.add('button', undefined, 'A'); \
                  var b = p.add('button', undefined, 'B'); a.onClick = function () { vc.log('a'); }; \
                  b.onClick = function () { vc.log('b'); }; p.show();";
    let id = shown(&mut app, source);
    give(&app, id, UiEvent::Click(2));
    // A run removes A before the app takes the click, so B is now the palette's first control.
    start(&mut app, "#targetengine moves\np.remove(a);");
    run_to_end(&mut app);
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 1, "the click waits for its run");
    script_runs::poll(&mut app);
    run_to_end(&mut app);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["b"]), "the click reaches the button it was given to");
}

#[test]
fn a_typed_text_the_full_line_refuses_stays_in_its_field() {
    use vectorcraft_engine::script::palettes::MAX_WAITING;
    let mut app = app();
    let source = format!(
        "#targetengine full\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
         var go = p.add('button', undefined, 'Go'); go.onClick = function () {{ vc.log(t.text); }}; \
         for (var k = 0; k < {MAX_WAITING}; k++) {{ p.add('button', undefined, 'B' + k); }} p.show();"
    );
    let id = shown(&mut app, &source);
    for c in 3..3 + MAX_WAITING {
        app.session.script_palette_event(id, UiEvent::Click(c)).unwrap();
    }
    assert_eq!(app.session.script_palette_events_waiting(), MAX_WAITING, "the line is full");
    give(&app, id, UiEvent::Change(1, UiValue::Text("typed".into())));
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert_eq!(
        with_palette(&app, id, |w| w.typed(1).map(str::to_string)).unwrap().as_deref(),
        Some("typed"),
        "the refused text goes back in its field"
    );
    assert_eq!(app.session.script_palette_events_waiting(), MAX_WAITING, "neither the text nor the click is kept");
}

#[test]
fn a_typed_text_the_script_refuses_keeps_the_palette_click_out_of_line() {
    let mut app = app();
    let source = "#targetengine texts\nvar p = new Window('palette'); var t = p.add('edittext', undefined, 'a'); \
                  var go = p.add('button', undefined, 'Go'); go.onClick = function () { vc.log(t.text); }; p.show();";
    let id = shown(&mut app, source);
    let long = "x".repeat(16 * 1024 + 1);
    with_palette(&app, id, |w| w.type_text(1, &long)).unwrap();
    give(&app, id, UiEvent::Change(1, UiValue::Text(long.clone())));
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 0, "neither the long text nor the click is given");
    assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).unwrap(), Some(long), "the refused text stays in its field");
    with_palette(&app, id, |w| w.type_text(1, "fine")).unwrap();
    give(&app, id, UiEvent::Click(2));
    follow(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 2, "the typed text, then the click");
    assert_eq!(with_palette(&app, id, |w| w.typed(1).map(str::to_string)).unwrap(), None, "the text is given once");
    // The change's run, then the click's.
    for _ in 0..2 {
        script_runs::poll(&mut app);
        run_to_end(&mut app);
    }
    assert_eq!(app.session.script_palette_events_waiting(), 0);
    assert_eq!(app.session.script_report().unwrap()["log"], json!(["fine"]), "the click's handler reads the given text");
}
