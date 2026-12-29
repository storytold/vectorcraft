//! Document tabs dragged along the tab strip move their documents (#5663); dragged off it, they
//! still float them.

use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, chrome};

include!("../../../ui-egui/src/tests/support/tests/tab_reorder.rs");

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() }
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

/// `button` going down at `at` and coming up there, with Shift held.
fn shift_click(at: Pos2, button: PointerButton) -> [Event; 3] {
    let click = |pressed| Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::SHIFT };
    [Event::PointerMoved(at), click(true), click(false)]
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
