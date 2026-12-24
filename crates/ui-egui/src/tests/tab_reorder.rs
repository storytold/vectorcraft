//! Document tabs dragged along the tab strip move their documents (#5663); dragged off it, they
//! still float them.

use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, chrome};

const SIZE: egui::Vec2 = egui::vec2(1000.0, 700.0);
const NAMES: [&str; 4] = ["Alpha", "Bravo", "Charlie", "Delta"];

/// Run a tab-strip frame; → the tabs' accessible names with their rects, and the frame's output.
// PLAN: assumed the shell's context (craft_ui install) is set up by `app()`; tabs are read from the AccessKit tree
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>) -> (Vec<(String, egui::Rect)>, egui::FullOutput) {
    let mut out = ctx.run_ui(
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, SIZE)), time: Some(time), events, ..Default::default() },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| chrome::doc_tabs(app, ui));
        },
    );
    out.textures_delta.clear();
    let tabs = out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Tab)
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
            Some((n.label()?.to_owned(), rect))
        })
        .collect();
    (tabs, out)
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// An app with documents Alpha, Bravo, Charlie and Delta, Delta current, and a context that has
/// drawn the strip once.
fn app() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for name in NAMES {
        app.run("file.new", json!({"width": 100, "height": 100, "name": name})).unwrap();
    }
    app.sync_views();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    frame(&mut app, &ctx, 0.0, vec![]);
    (app, ctx)
}

fn order(app: &VectorcraftApp) -> Vec<String> {
    app.session.documents().iter().map(|d| d.title()).collect()
}

fn current(app: &VectorcraftApp) -> String {
    app.session.active().map(|d| d.title()).unwrap_or_default()
}

/// `name`'s tab.
fn tab_rect(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, name: &str) -> egui::Rect {
    let (texts, _) = frame(app, ctx, time, vec![]);
    texts.iter().find(|(t, _)| t.starts_with(name)).map(|(_, r)| *r).unwrap_or_else(|| panic!("{name}'s tab: {texts:?}"))
}

/// The middle of `name`'s tab.
fn tab(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, name: &str) -> Pos2 {
    tab_rect(app, ctx, time, name).center()
}

/// A point on the left edge of `name`'s tab: a tab dropped there goes before it.
fn before(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, name: &str) -> Pos2 {
    let r = tab_rect(app, ctx, time, name);
    egui::pos2(r.left() + 4.0, r.center().y)
}

/// Press at `from`, move to `to` in steps, and release there; → the output of the frame before
/// the release (while the tab is still dragged).
fn drag(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, from: Pos2, to: Pos2) -> egui::FullOutput {
    frame(app, ctx, time, vec![Event::PointerMoved(from)]);
    frame(app, ctx, time + 0.05, vec![button(from, true)]);
    let mut last = None;
    for k in 1..=8 {
        let p = from + (to - from) * (k as f32 / 8.0);
        last = Some(frame(app, ctx, time + 0.05 + 0.02 * f64::from(k), vec![Event::PointerMoved(p)]).1);
    }
    frame(app, ctx, time + 0.3, vec![button(to, false)]);
    frame(app, ctx, time + 0.35, vec![]);
    last.unwrap()
}

#[test]
fn a_tab_dragged_along_the_strip_moves_its_document_and_the_current_one_stays() {
    let (mut app, ctx) = app();
    assert_eq!(current(&app), "Delta");
    let alpha = tab(&mut app, &ctx, 0.1, "Alpha");
    let delta = tab(&mut app, &ctx, 0.15, "Delta");
    drag(&mut app, &ctx, 0.2, alpha, delta + egui::vec2(80.0, 0.0));
    assert_eq!(order(&app), ["Bravo", "Charlie", "Delta", "Alpha"]);
    assert_eq!(current(&app), "Delta", "a move is not a switch");
    assert!(app.ui.floating.is_empty(), "a move along the strip floats no document");
    // The tabs are drawn in the new order.
    let xs: Vec<f32> = NAMES.iter().map(|n| tab(&mut app, &ctx, 1.0, n).x).collect();
    assert!(xs[1] < xs[2] && xs[2] < xs[3] && xs[3] < xs[0], "Bravo, Charlie, Delta, Alpha: {xs:?}");

    // And back to the start, before Bravo.
    let alpha = tab(&mut app, &ctx, 1.1, "Alpha");
    let bravo = before(&mut app, &ctx, 1.15, "Bravo");
    drag(&mut app, &ctx, 1.2, alpha, bravo);
    assert_eq!(order(&app), NAMES);
    assert_eq!(current(&app), "Delta");
}

#[test]
fn a_document_keeps_its_own_zoom_after_its_tab_moves() {
    let (mut app, ctx) = app();
    for (k, v) in app.views.iter_mut().enumerate() {
        v.zoom = 1.0 + k as f64;
    }
    let bravo = tab(&mut app, &ctx, 0.1, "Bravo");
    let delta = tab(&mut app, &ctx, 0.15, "Delta");
    drag(&mut app, &ctx, 0.2, bravo, delta + egui::vec2(80.0, 0.0));
    assert_eq!(order(&app), ["Alpha", "Charlie", "Delta", "Bravo"]);
    let zooms: Vec<f64> = app.views.iter().map(|v| v.zoom).collect();
    assert_eq!(zooms, [1.0, 3.0, 4.0, 2.0], "each view went with its document");
    assert_eq!(app.view().map(|v| v.zoom), Some(4.0), "the current document's view is still Delta's");
}

/// One batch that closes documents and moves others (a script, a recording) leaves every view with
/// its own document; the views are put right once, after the whole batch.
#[test]
fn views_follow_closes_and_moves_made_in_one_batch() {
    let (mut app, _ctx) = app();
    let zooms = |app: &VectorcraftApp| app.views.iter().map(|v| v.zoom).collect::<Vec<_>>();
    for (k, v) in app.views.iter_mut().enumerate() {
        v.zoom = 1.0 + k as f64;
    }
    // A close alone, in the middle: the documents after it keep their own views.
    app.run("command.batch", json!({"commands": [{"command": "file.close", "params": {"index": 1}}]})).unwrap();
    assert_eq!(order(&app), ["Alpha", "Charlie", "Delta"]);
    assert_eq!(zooms(&app), [1.0, 3.0, 4.0], "Charlie and Delta keep theirs, not Bravo's and Charlie's");
    // A close and a move together.
    app.run(
        "command.batch",
        json!({"commands": [
            {"command": "file.close", "params": {"index": 0}},
            {"command": "document.move", "params": {"from": 1, "to": 0}},
        ]}),
    )
    .unwrap();
    assert_eq!(order(&app), ["Delta", "Charlie"]);
    assert_eq!(zooms(&app), [4.0, 3.0], "Delta does not take the closed Alpha's view");
    // Closing other documents by index leaves the current one (Delta) current; it shows its own view.
    assert_eq!((current(&app), app.view().map(|v| v.zoom)), ("Delta".into(), Some(4.0)));
    // A document opened afterwards starts with a view of its own.
    app.run("file.new", json!({"width": 100, "height": 100, "name": "Echo"})).unwrap();
    app.sync_views();
    assert_eq!(order(&app), ["Delta", "Charlie", "Echo"]);
    assert_eq!(app.views.len(), 3);
    assert_eq!(&zooms(&app)[..2], [4.0, 3.0]);
}

#[test]
fn a_tab_dragged_off_the_strip_still_floats_and_moves_nothing() {
    let (mut app, ctx) = app();
    let alpha = tab(&mut app, &ctx, 0.1, "Alpha");
    drag(&mut app, &ctx, 0.2, alpha, alpha + egui::vec2(150.0, 300.0));
    assert_eq!(order(&app), NAMES, "the documents keep their order");
    let uid = app.session.documents()[0].uid;
    assert!(app.ui.floating.iter().any(|w| w.uid == uid), "Alpha floats in a window");
}

#[test]
fn next_document_steps_through_the_tabs_in_their_new_order() {
    let (mut app, ctx) = app();
    let delta = tab(&mut app, &ctx, 0.1, "Delta");
    let alpha = before(&mut app, &ctx, 0.15, "Alpha");
    drag(&mut app, &ctx, 0.2, delta, alpha);
    assert_eq!(order(&app), ["Delta", "Alpha", "Bravo", "Charlie"]);
    assert_eq!(current(&app), "Delta");
    app.run("window.nextDocument", json!({})).unwrap();
    assert_eq!(current(&app), "Alpha", "after Delta, now first, comes Alpha");
    app.run("window.previousDocument", json!({})).unwrap();
    app.run("window.previousDocument", json!({})).unwrap();
    assert_eq!(current(&app), "Charlie", "before the first tab comes the last");
}

/// Only the current tab shows its whole title (name, zoom, mode); every other shows the name alone,
/// so more tabs fit (#8582).
#[test]
fn inactive_tabs_show_the_name_alone_and_the_current_one_its_whole_title() {
    let (mut app, ctx) = app();
    let (tabs, _) = frame(&mut app, &ctx, 0.1, vec![]);
    let label = |name: &str| tabs.iter().find(|(t, _)| t.starts_with(name)).map(|(t, _)| t.clone()).unwrap_or_default();
    assert!(label("Delta").contains(" @ ") && label("Delta").ends_with("(RGB/Preview)"), "the current tab: {tabs:?}");
    for name in ["Alpha", "Bravo", "Charlie"] {
        assert_eq!(label(name), name, "an inactive tab shows the name alone: {tabs:?}");
    }
}

/// The middle of the accessible close button of `name`'s tab.
fn close_button(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) -> Pos2 {
    let (_, out) = frame(app, ctx, 0.1, vec![]);
    out.platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| &u.nodes)
        .find_map(|(_, n)| {
            if n.role() != egui::accesskit::Role::Button || !n.label()?.starts_with(&format!("Close {name}")) {
                return None;
            }
            let b = n.bounds()?;
            Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        })
        .expect("the tab's close button")
}

/// `button` going down at `at` and coming up there, with Shift held.
fn shift_click(at: Pos2, button: PointerButton) -> [Event; 3] {
    let click = |pressed| Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::SHIFT };
    [Event::PointerMoved(at), click(true), click(false)]
}

/// Click the accessible close button using pointer events, including the release modifiers.
fn click_close(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str, modifiers: egui::Modifiers) {
    let at = close_button(app, ctx, name);
    let click = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
    frame(app, ctx, 0.2, vec![Event::PointerMoved(at), click(true)]);
    frame(app, ctx, 0.3, vec![click(false)]);
}

/// A slow frame can hold the end of a middle click on one tab and a whole Shift-click elsewhere. The middle click closes
/// its own document only, whether the Shift-click lands on another tab or off the strip.
#[test]
fn a_middle_click_in_the_same_frame_as_a_shift_click_closes_one_document() {
    for on_strip in [true, false] {
        let (mut app, ctx) = app();
        let bravo = tab(&mut app, &ctx, 0.1, "Bravo");
        let other = if on_strip { tab(&mut app, &ctx, 0.15, "Alpha") } else { egui::pos2(500.0, 500.0) };
        let [moved, down, up] = shift_click(bravo, PointerButton::Middle);
        frame(&mut app, &ctx, 0.2, vec![moved, down]);
        let mut batch = vec![up];
        batch.extend(shift_click(other, PointerButton::Primary));
        frame(&mut app, &ctx, 0.3, batch);
        frame(&mut app, &ctx, 0.4, vec![]);
        assert_eq!(order(&app), ["Alpha", "Charlie", "Delta"], "on the strip: {on_strip}");
    }
}

/// The strip follows the button that went down first: a Shift-click made while the middle button is down is not a click,
/// and the middle button coming up closes its own document, also when both buttons come up in one frame.
#[test]
fn a_middle_click_that_ends_in_the_same_frame_as_a_shift_press_closes_one_document() {
    for middle_first in [true, false] {
        let (mut app, ctx) = app();
        let bravo = tab(&mut app, &ctx, 0.1, "Bravo");
        let [moved, middle_down, middle_up] = shift_click(bravo, PointerButton::Middle);
        let [_, down, up] = shift_click(bravo, PointerButton::Primary);
        frame(&mut app, &ctx, 0.2, vec![moved, middle_down]);
        frame(&mut app, &ctx, 0.3, vec![down]);
        frame(&mut app, &ctx, 0.4, if middle_first { vec![middle_up, up] } else { vec![up, middle_up] });
        assert_eq!(order(&app), ["Alpha", "Charlie", "Delta"], "the middle button comes up first: {middle_first}");
    }
}

#[test]
fn shift_clicking_a_document_tab_close_button_closes_all_documents() {
    let (mut app, ctx) = app();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::SHIFT);
    assert!(app.session.documents().is_empty());
}

#[test]
fn ordinary_tab_close_and_shift_middle_click_close_only_that_document() {
    let (mut app, ctx) = app();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::NONE);
    assert_eq!(order(&app), ["Alpha", "Bravo", "Charlie"]);
    let at = tab(&mut app, &ctx, 0.4, "Bravo");
    let middle = |pressed| Event::PointerButton { pos: at, button: PointerButton::Middle, pressed, modifiers: egui::Modifiers::SHIFT };
    frame(&mut app, &ctx, 0.5, vec![Event::PointerMoved(at), middle(true)]);
    frame(&mut app, &ctx, 0.6, vec![middle(false)]);
    assert_eq!(order(&app), ["Alpha", "Charlie"]);
}

/// A tab's × on a document whose file is being written leaves the tab until the file is written.
#[test]
fn a_tab_close_waits_for_its_save_while_frames_go_on() {
    use super::background::{Gate, threaded};
    let (mut app, _) = app();
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |_: &str, _: &[u8]| {
        writer.wait();
        Ok(())
    }));
    threaded(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    ctx.enable_accesskit();
    assert_eq!(app.run("file.save", json!({"path": "/docs/delta.vectorcraft"})).unwrap()["background"], true);
    let waited = gate.open_on_wait();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::NONE);
    frame(&mut app, &ctx, 0.4, vec![]);
    crate::background::ON_WAIT.set(None);
    assert!(!waited.get(), "the interface waited for the file");
    assert_eq!(order(&app), NAMES, "the tab stays");
    gate.open();
    crate::background::wait_until(&mut app, |_| false);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert_eq!(order(&app), ["Alpha", "Bravo", "Charlie"]);
}

#[test]
fn shift_tab_close_prompts_for_modified_documents_and_cancel_keeps_them_open() {
    let (mut app, _) = app();
    app.session.set_active(1);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.set_active(3);
    let ctx = crate::unsaved::ready_for_test(&mut app);
    ctx.enable_accesskit();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::SHIFT);
    assert_eq!(order(&app), NAMES);
    assert!(app.closing.is_some());
    assert_eq!(current(&app), "Bravo");
    crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    crate::unsaved::pump(&mut app, &ctx);
    assert!(app.closing.is_none());
    assert_eq!(order(&app), NAMES);
    assert!(app.session.documents()[1].is_dirty());
}

/// Shift-click on a tab's × and File › Close All answer alike with two modified documents: Don't Save closes the first at
/// once, and Cancel on the second stops there and keeps the rest.
#[test]
fn shift_tab_close_and_close_all_agree_when_the_second_question_is_canceled() {
    for by_tab in [true, false] {
        let (mut app, _) = app();
        for i in [1, 2] {
            app.session.set_active(i);
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        }
        app.session.set_active(3);
        let ctx = crate::unsaved::ready_for_test(&mut app);
        ctx.enable_accesskit();
        if by_tab {
            click_close(&mut app, &ctx, "Delta", egui::Modifiers::SHIFT);
        } else {
            app.run("file.closeAll", json!({})).unwrap();
        }
        assert_eq!(current(&app), "Bravo", "Shift-click: {by_tab}");
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.set", json!({"field": "choice", "value": "dontSave"}));
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.confirm", json!({}));
        crate::unsaved::pump(&mut app, &ctx);
        assert_eq!(current(&app), "Charlie", "Shift-click: {by_tab}");
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
        crate::unsaved::pump(&mut app, &ctx);
        assert!(app.closing.is_none());
        assert_eq!(order(&app), ["Alpha", "Charlie", "Delta"], "Shift-click: {by_tab}");
        assert!(app.session.documents()[1].is_dirty());
    }
}
