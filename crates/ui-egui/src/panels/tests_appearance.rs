//! Headless frames of the Appearance panel and the panels that follow its active item.

use craft::ui::dialog::{DialogHost, DialogId};
// PLAN: assumed path of the hosted dialog type (`craft-ui-patterns` is not a dependency of this crate in the tree yet)
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Role;

include!("../tests/support/panels/tests_appearance.rs");

/// The value the open effect dialog holds for `key`, as JSON.
pub(super) fn dialog_json(app: &mut VectorcraftApp, key: &str) -> Option<Value> {
    let id = effect_dialog_id(app);
    with_host(app, |host, _| host.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().get(key)).and_then(|v| serde_json::to_value(v).ok()))
}

/// A harness over the Appearance panel of `app`, with the rows `open` disclosed.
fn appearance_panel(mut app: VectorcraftApp, open: &[appearance::RowKey]) -> Panel {
    // PLAN: assumed `RowKey` with `Sel`'s row variants (appearance-w6)
    app.ui.appearance_panel.open.extend(open.iter().cloned());
    Panel::new(app, appearance::show)
}

/// Runs a frame of `panel`, then whether it shows a control named `name`.
fn shows(panel: &mut Panel, name: &str) -> bool {
    panel.frame();
    panel.shows(name)
}

#[test]
fn stroke_panel_shows_the_active_rows_weight() {
    let mut app = app_with_rect();
    run(&mut app, "appearance.addStroke", json!({})); // [Fill, Stroke 1 pt, Stroke 1 pt]
    run(&mut app, "stroke.set", json!({"item": 1, "weight": 6}));
    let six = Unit::Points.format(6.0);
    let mut panel = Panel::new(app, stroke::show);
    // PLAN: assumed the weight field's accessible name
    let weight = |panel: &mut Panel| {
        panel.frame();
        panel.value("Weight")
    };
    assert_ne!(weight(&mut panel), Some(six.clone()), "top stroke shown");
    // Clicking the lower stroke row in the Appearance panel targets it.
    appearance::select_row(&mut panel.app(), appearance::Sel::Item(1));
    assert_eq!(panel.app().session.appearance_item(), Some(1));
    assert_eq!(weight(&mut panel), Some(six.clone()));
    {
        let app = panel.app();
        let (_, painted) = current_paints(&app);
        assert_eq!(painted, current_stroke(&app).unwrap().paint);
    }
    // The object row clears it.
    appearance::select_row(&mut panel.app(), appearance::Sel::None);
    assert_eq!(panel.app().session.appearance_item(), None);
    assert_ne!(weight(&mut panel), Some(six));
}

#[test]
fn transparency_panel_reads_the_active_item() {
    let mut app = app_with_rect();
    run(&mut app, "transparency.set", json!({"item": 0, "opacity": 40}));
    assert_eq!(transparency::shown(&mut app).opacity, Some(100.0));
    run(&mut app, "appearance.setActiveItem", json!({"index": 0}));
    assert_eq!(transparency::shown(&mut app).opacity, Some(40.0));
    let mut panel = Panel::new(app, transparency::show);
    panel.frame();
    // PLAN: assumed the opacity field's accessible name
    assert!(panel.value("Opacity").is_some_and(|v| v.starts_with("40")), "{:?}", panel.value("Opacity"));
}

/// "toggle cells": the eye of an item-effect row hides and shows the effect.
#[test]
fn item_effect_rows_toggle_their_eye() {
    let mut app = app_with_rect();
    run(&mut app, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
    // The stroke row's disclosure is open: its Opacity sub-row and its effect show under it.
    let mut panel = appearance_panel(app, &[appearance::RowKey::Item(1)]);
    // A row's eye cell is named for what it shows and hides.
    let eye = "Visibility Roughen";
    let visible = |panel: &Panel| current_stroke_effects(&panel.app())[0].visible;
    panel.click(eye);
    assert!(!visible(&panel));
    panel.click(eye);
    assert!(visible(&panel));
    // Clicking the effect's row selects it and makes its stroke the active item.
    panel.click("Roughen");
    assert_eq!(panel.app().session.appearance_item(), Some(1));
}

/// The effects of the selected object's stroke (item 1).
fn current_stroke_effects(app: &VectorcraftApp) -> Vec<vectorcraft_doc::Effect> {
    first_selected(app).unwrap().appearance.items[1].effects().clone()
}

/// The object row names the selection as the Control bar does.
#[test]
fn object_row_names_the_selection_like_the_control_bar() {
    let app = app_with_rect();
    let a = first_selected(&app).unwrap().id.0;
    let mut panel = Panel::new(app, appearance::show);
    assert!(shows(&mut panel, "Rectangle"));
    let b = run(&mut panel.app(), "shape.rectangle", json!({"x": 120, "y": 10, "width": 50, "height": 50}))["id"].clone();
    // Objects of one kind with one appearance are named by their kind and list it (#4174).
    run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
    assert!(shows(&mut panel, "Rectangle") && shows(&mut panel, "Stroke:"));
    assert!(!shows(&mut panel, "Mixed Appearances"));
    // Objects whose opacity differs list what they share.
    run(&mut panel.app(), "select.set", json!({"ids": [b]}));
    run(&mut panel.app(), "transparency.set", json!({"opacity": 50}));
    run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
    assert!(shows(&mut panel, "Mixed Appearances") && shows(&mut panel, "Stroke:"));
    // Type objects are "Type".
    let t = run(&mut panel.app(), "text.create", json!({"x": 10, "y": 150, "text": "Hi"}))["id"].clone();
    run(&mut panel.app(), "select.set", json!({ "ids": [t] }));
    assert_eq!(appearance::object_label(&panel.app()), "Type");
    assert!(shows(&mut panel, "Type"));
}

/// A selected type path is "Path", and the panel lists its own fill and stroke, not the type's
/// Characters row. Clicking its stroke row makes that row active for stroke edits.
#[test]
fn a_selected_type_path_lists_as_a_path_with_its_fill_and_stroke() {
    let app = app_with_rect();
    let mut panel = Panel::new(app, appearance::show);
    let t = run(&mut panel.app(), "text.create", json!({"x": 10, "y": 150, "size": 12, "area": {"width": 100, "height": 40}, "text": "Hi"}))["id"]
        .clone();
    run(&mut panel.app(), "select.set", json!({ "ids": [t] }));
    assert!(shows(&mut panel, "Characters"));
    run(&mut panel.app(), "select.typePath", json!({ "ids": [t] }));
    run(&mut panel.app(), "paint.setFill", json!({ "color": "#ff0000" }));
    run(&mut panel.app(), "paint.setStroke", json!({ "color": "#0000ff" }));
    assert_eq!(appearance::object_label(&panel.app()), "Path");
    assert!(shows(&mut panel, "Path") && shows(&mut panel, "Fill:") && shows(&mut panel, "Stroke:"));
    assert!(!shows(&mut panel, "Characters"));
    click_row(&mut panel, "Stroke:", egui::Modifiers::NONE);
    assert_eq!(panel.app().session.appearance_item(), Some(1));
    run(&mut panel.app(), "stroke.set", json!({"weight": 6}));
    assert_eq!(panel.app().session.shown_stroke().unwrap().width, 6.0);
}

/// An Appearance panel with an area type path selected and both of its paint rows visible.
fn selected_type_path_panel() -> Panel {
    let mut app = app_with_rect();
    let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "area": {"width": 100, "height": 40}, "text": "Hi"}))["id"].clone();
    run(&mut app, "select.typePath", json!({"ids": [id]}));
    run(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut app, "paint.setStroke", json!({"color": "#0000ff"}));
    appearance_panel(app, &[])
}

/// The document, undo and redo depths, and status before an unsupported stack gesture.
fn stack_gesture_state(panel: &Panel) -> (std::sync::Arc<vectorcraft_doc::Document>, usize, usize, String) {
    let app = panel.app();
    let st = app.session.active().expect("a document");
    (st.doc.clone(), st.history.undo.len(), st.history.redo.len(), app.ui.status.clone())
}

/// Both type path paint menus expose Duplicate and Delete as disabled menu items.
#[test]
fn type_path_row_menus_disable_duplicate_and_delete() {
    for (row, duplicate, delete) in [("Fill:", "Duplicate Fill", "Delete Fill"), ("Stroke:", "Duplicate Stroke", "Delete Stroke")] {
        let mut panel = selected_type_path_panel();
        panel.secondary_click(row);
        assert!(!panel.menu_item_enabled(duplicate), "{duplicate} is disabled");
        assert!(!panel.menu_item_enabled(delete), "{delete} is disabled");
    }
}

/// Delete on a selected type path paint row leaves the document, history and status unchanged.
#[test]
fn delete_on_a_type_path_row_does_not_attempt_a_stack_edit() {
    let mut panel = selected_type_path_panel();
    click_row(&mut panel, "Stroke:", egui::Modifiers::NONE);
    let before = stack_gesture_state(&panel);
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(stack_gesture_state(&panel), before);
}

/// A type path paint row cannot start a list drag; release leaves the document, history and status unchanged.
#[test]
fn dragging_a_type_path_row_does_not_offer_reordering() {
    let mut panel = selected_type_path_panel();
    let from = row_spot(&mut panel, "Fill:");
    let to = row_spot(&mut panel, "Stroke:");
    let before = stack_gesture_state(&panel);
    panel.drag_hold_between(from, to);
    assert!(craft::ui::runtime::drag::active::<craft::ui::contract::ListDrag<appearance::RowKey>>(panel.ctx()).is_none());
    panel.release();
    assert_eq!(stack_gesture_state(&panel), before);
}

/// Ordinary path paint menus enable Duplicate and Delete, each changing the stack in one undo step.
#[test]
fn ordinary_path_row_menus_allow_duplicate_and_delete() {
    for (action, duplicates) in [("Duplicate Stroke", true), ("Delete Stroke", false)] {
        let mut panel = appearance_panel(app_with_rect(), &[]);
        let before = stack_items(&panel.app());
        let undo = panel.app().session.active().expect("a document").history.undo.len();
        panel.secondary_click("Stroke:");
        assert!(panel.menu_item_enabled("Duplicate Stroke"));
        assert!(panel.menu_item_enabled("Delete Stroke"));
        panel.click_menu_item(action);
        let after = stack_items(&panel.app());
        assert_eq!(after.len(), if duplicates { before.len() + 1 } else { before.len() - 1 });
        assert_eq!(panel.app().session.active().expect("a document").history.undo.len(), undo + 1);
        run(&mut panel.app(), "edit.undo", json!({}));
        assert_eq!(stack_items(&panel.app()), before);
    }
}

/// Ordinary path rows still delete by keyboard and reorder by dragging, with each edit undoable in one step.
#[test]
fn ordinary_path_rows_allow_delete_and_reorder() {
    let mut panel = appearance_panel(app_with_rect(), &[]);
    click_row(&mut panel, "Stroke:", egui::Modifiers::NONE);
    let before = stack_items(&panel.app());
    let undo = panel.app().session.active().expect("a document").history.undo.len();
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()), before[..before.len() - 1]);
    assert_eq!(panel.app().session.active().expect("a document").history.undo.len(), undo + 1);
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(stack_items(&panel.app()), before);
    drag_row(&mut panel, "Fill:", "Stroke:", egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()), before.iter().copied().rev().collect::<Vec<_>>());
    assert_eq!(panel.app().session.active().expect("a document").history.undo.len(), undo + 1);
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(stack_items(&panel.app()), before);
}

/// The selected object's fills/strokes as (is fill, stroke weight).
fn stack_items(app: &VectorcraftApp) -> Vec<(bool, Option<f32>)> {
    first_selected(app)
        .unwrap()
        .appearance
        .items
        .iter()
        .map(|it| match it {
            vectorcraft_doc::AppearanceItem::Stroke(s) => (false, Some(s.width as f32)),
            _ => (true, None),
        })
        .collect()
}

const DELETE: &str = "Delete Selected Item";
const DUPLICATE: &str = "Duplicate Selected Item";

/// "drop on footer button": fill and stroke rows dropped on Delete Selected Item are removed, on
/// Duplicate Selected Item copied, as rows dropped on the Layers panel's buttons are.
#[test]
fn rows_dropped_on_delete_are_removed_and_on_duplicate_copied() {
    // [Fill, Stroke]: dropping the stroke on Delete leaves the fill.
    let mut panel = appearance_panel(app_with_rect(), &[]);
    drag_row(&mut panel, "Stroke:", DELETE, egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()), [(true, None)]);
    // Dropping the fill on Duplicate adds one copy of it.
    let mut panel = appearance_panel(app_with_rect(), &[]);
    drag_row(&mut panel, "Fill:", DUPLICATE, egui::Modifiers::NONE);
    let items = stack_items(&panel.app());
    assert_eq!(items.iter().filter(|(f, _)| *f).count(), 2, "{items:?}");
    assert_eq!(items.len(), 3, "{items:?}");
}

/// Dragging one of the selected rows onto Delete removes every selected row; dragging a row outside
/// the selection removes only that row.
#[test]
fn dropping_a_selected_row_acts_on_the_selection() {
    let setup = || {
        // [Fill, Stroke] and the object's Twist; the fill and the stroke are highlighted.
        let mut app = app_with_rect();
        run(&mut app, "effect.apply", json!({"effect": "distort.twist", "item": null}));
        let mut panel = appearance_panel(app, &[]);
        click_row(&mut panel, "Stroke:", egui::Modifiers::NONE);
        click_row(&mut panel, "Fill:", egui::Modifiers::COMMAND);
        panel
    };
    // The stroke is in the selection: the fill and the stroke go, Twist stays.
    let mut panel = setup();
    drag_row(&mut panel, "Stroke:", DELETE, egui::Modifiers::NONE);
    assert!(stack_items(&panel.app()).is_empty());
    assert_eq!(object_effects(&panel.app()), ["distort.twist"]);
    // Twist is not: only it goes.
    let mut panel = setup();
    drag_row(&mut panel, "Twist", DELETE, egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()).len(), 2);
    assert!(object_effects(&panel.app()).is_empty());
    // Onto Duplicate, the selected rows are both copied.
    let mut panel = setup();
    drag_row(&mut panel, "Stroke:", DUPLICATE, egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()).len(), 4);
}

/// An effect row dropped on Delete removes that effect, on Duplicate copies it; the stroke it
/// belongs to stays.
#[test]
fn effect_rows_dropped_on_delete_or_duplicate() {
    for (button, left) in [(DELETE, 0), (DUPLICATE, 2)] {
        let mut app = app_with_rect();
        run(&mut app, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
        let mut panel = appearance_panel(app, &[appearance::RowKey::Item(1)]);
        panel.drag("Roughen", button, egui::Modifiers::NONE);
        assert_eq!(current_stroke_effects(&panel.app()).len(), left, "{button}");
        assert_eq!(stack_items(&panel.app()).len(), 2, "{button}: the fill and stroke stay");
    }
}

/// The Contents row can be neither copied nor removed: dropped on either button it changes nothing.
/// A row released outside the panel changes nothing either, and the next drop still works.
#[test]
fn contents_rows_and_drops_elsewhere_change_nothing() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let b = run(&mut app, "shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [a, b]}));
    run(&mut app, "object.group", json!({}));
    run(&mut app, "appearance.addFill", json!({}));
    let mut panel = appearance_panel(app, &[]);
    let before = first_selected(&panel.app()).unwrap().appearance.clone();
    for button in [DELETE, DUPLICATE] {
        panel.drag("Contents", button, egui::Modifiers::NONE);
        assert_eq!(first_selected(&panel.app()).unwrap().appearance, before, "{button}");
    }
    // Released far below the panel: nothing happens.
    let fill = row_spot(&mut panel, "Fill:");
    panel.drag_between(fill, egui::pos2(fill.x, 9000.0), egui::Modifiers::NONE);
    assert_eq!(first_selected(&panel.app()).unwrap().appearance, before);
    drag_row(&mut panel, "Fill:", DELETE, egui::Modifiers::NONE);
    assert!(first_selected(&panel.app()).unwrap().appearance.items.is_empty());
}

/// The selected object's own effect ids, in order.
fn object_effects(app: &VectorcraftApp) -> Vec<String> {
    first_selected(app).unwrap().appearance.effects.iter().map(|e| e.id.clone()).collect()
}

/// A rectangle with Outer Glow, Drop Shadow and Twist on the object.
fn rect_with_three_effects() -> VectorcraftApp {
    let mut app = app_with_rect();
    for e in ["stylize.outerGlow", "stylize.dropShadow", "distort.twist"] {
        run(&mut app, "effect.apply", json!({"effect": e, "item": null}));
    }
    app
}

/// "Delete keys": Ctrl-clicking two of the object's effects highlights both, and Delete removes both
/// in one undo step, leaving the fill and stroke.
#[test]
fn ctrl_clicked_effects_are_deleted_together() {
    let mut panel = appearance_panel(rect_with_three_effects(), &[]);
    panel.click_with("Outer Glow", egui::Modifiers::NONE);
    panel.click_with("Drop Shadow", egui::Modifiers::COMMAND);
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(object_effects(&panel.app()), ["distort.twist"]);
    assert_eq!(stack_items(&panel.app()).len(), 2, "the fill and stroke stay");
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(object_effects(&panel.app()).len(), 3, "one undo step");
}

/// Ctrl-clicking an effect of another list (the stroke's) starts a new selection there: Delete then
/// removes only that effect.
#[test]
fn ctrl_clicking_an_effect_of_another_list_starts_a_new_selection() {
    let mut app = rect_with_three_effects();
    run(&mut app, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
    let mut panel = appearance_panel(app, &[appearance::RowKey::Item(1)]);
    click_row(&mut panel, "Outer Glow", egui::Modifiers::NONE);
    click_row(&mut panel, "Roughen", egui::Modifiers::COMMAND);
    panel.click(DELETE);
    assert!(current_stroke_effects(&panel.app()).is_empty());
    assert_eq!(object_effects(&panel.app()).len(), 3);
}

/// "row reorder": Alt held at the release copies both highlighted effects onto the stroke; the
/// originals stay.
#[test]
fn alt_dragging_highlighted_effects_copies_them_together() {
    let mut panel = appearance_panel(rect_with_three_effects(), &[]);
    click_row(&mut panel, "Outer Glow", egui::Modifiers::NONE);
    click_row(&mut panel, "Twist", egui::Modifiers::COMMAND);
    drag_row(&mut panel, "Outer Glow", "Stroke:", egui::Modifiers::ALT);
    let ids: Vec<_> = current_stroke_effects(&panel.app()).iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids, ["stylize.outerGlow", "distort.twist"]);
    assert_eq!(object_effects(&panel.app()).len(), 3, "the originals stay");
}

/// "row link to popup": the name of an effect row opens the effect's settings dialog on a click, with
/// or without Ctrl/Cmd or Shift held.
#[test]
fn an_effects_name_edits_it_and_its_empty_space_highlights_it() {
    for m in [egui::Modifiers::NONE, egui::Modifiers::COMMAND, egui::Modifiers::SHIFT] {
        let mut panel = appearance_panel(rect_with_three_effects(), &[]);
        panel.click_role_with("Outer Glow", Role::LINK, m);
        assert!(dialog_open(&panel.app()), "{m:?}: a click on the name opens the dialog");
    }
    // PLAN: the row's empty space has no name, so the single Ctrl-click and the double-click there need a point driver on op.A15
}

/// "row link to popup": a fill or stroke row's label ("Fill:", "Stroke:") is a link: a click opens the
/// Color or Stroke panel with or without modifiers.
#[test]
fn fill_and_stroke_labels_are_links_and_their_empty_space_only_highlights() {
    for (label, panel_name) in [("Stroke:", "stroke"), ("Fill:", "color")] {
        for m in [egui::Modifiers::NONE, egui::Modifiers::COMMAND, egui::Modifiers::SHIFT] {
            let mut panel = appearance_panel(app_with_rect(), &[]);
            panel.click_with(label, m);
            assert_eq!(panel.app().ui.transient_panel.as_deref(), Some(panel_name), "{label} {m:?}");
        }
    }
    // PLAN: the row's empty space has no name; its refusals need a point driver on op.A15
}

/// The "Fill:" link of a fill with a gradient opens the Gradient panel on that fill's stops, and opening it leaves the
/// gradient as it is.
#[test]
fn a_gradient_fills_link_opens_the_gradient_panel() {
    let mut app = app_with_rect();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut app, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
    let before = crate::panels::current_paints(&app).0;
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = appearance_panel(app, &[]);
    panel.click("Fill:");
    let app = panel.app();
    assert_eq!(app.ui.transient_panel.as_deref(), Some("gradient"));
    assert_eq!(crate::panels::current_paints(&app).0, before, "opening it changes no stop");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// "row link to popup": "Opacity:" is a link to the Transparency panel, whatever modifiers are held:
/// on a stroke's Opacity row it makes that stroke the active row first; on the object's own Opacity
/// row no fill/stroke is active.
#[test]
fn the_opacity_label_opens_the_transparency_panel_on_its_row() {
    for m in [egui::Modifiers::NONE, egui::Modifiers::COMMAND, egui::Modifiers::SHIFT] {
        // With the stroke open there are two Opacity rows; the harness picks the first, the stroke's.
        let mut panel = appearance_panel(app_with_rect(), &[appearance::RowKey::Item(1)]);
        panel.click_with("Opacity:", m);
        {
            let app = panel.app();
            assert_eq!((app.ui.transient_panel.as_deref(), app.session.appearance_item()), (Some("transparency"), Some(1)), "{m:?}");
        }
        // Closed, only the object's own Opacity row shows.
        let mut panel = appearance_panel(app_with_rect(), &[]);
        panel.click_with("Opacity:", m);
        let app = panel.app();
        assert_eq!((app.ui.transient_panel.as_deref(), app.session.appearance_item()), (Some("transparency"), None), "{m:?}");
    }
}

/// An Opacity row is no item: while one is highlighted Duplicate is greyed out, dragging it changes
/// nothing, and Delete resets it to Default without removing the object or a fill/stroke.
#[test]
fn an_opacity_row_cannot_be_deleted_duplicated_or_dragged() {
    let mut app = app_with_rect();
    run(&mut app, "transparency.set", json!({"item": 1, "opacity": 40}));
    appearance::select_row(&mut app, appearance::Sel::ItemOpacity(1));
    let before = stack_items(&app);
    let mut panel = appearance_panel(app, &[appearance::RowKey::Item(1)]);
    panel.frame();
    assert!(!panel.enabled(DUPLICATE), "Duplicate is greyed out");
    drag_row(&mut panel, "Opacity:", "Fill:", egui::Modifiers::NONE);
    assert_eq!(stack_items(&panel.app()), before, "dragged: nothing moves");
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert!(first_selected(&panel.app()).is_some(), "the object stays");
    assert_eq!(stack_items(&panel.app()), before);
    assert_eq!(transparency::shown(&mut panel.app()).opacity, Some(100.0), "the opacity is back to Default");
}

/// Dragging a highlighted effect onto Delete removes every highlighted effect, the active one too:
/// nothing is left active then, so the effect that moved up into the active one's place is not
/// taken for it (Delete Selected Item then removes nothing).
#[test]
fn a_drop_on_delete_that_removes_the_active_effect_leaves_no_effect_active() {
    let mut panel = appearance_panel(rect_with_three_effects(), &[]);
    // Drop Shadow, then Outer Glow with Ctrl: both highlighted, Outer Glow active.
    click_row(&mut panel, "Drop Shadow", egui::Modifiers::NONE);
    click_row(&mut panel, "Outer Glow", egui::Modifiers::COMMAND);
    drag_row(&mut panel, "Drop Shadow", DELETE, egui::Modifiers::NONE);
    assert_eq!(object_effects(&panel.app()), ["distort.twist"]);
    panel.click(DELETE);
    assert_eq!(object_effects(&panel.app()), ["distort.twist"], "Twist was never highlighted");
}

/// Dragging an effect that isn't highlighted onto Delete removes only it: the highlighted effects
/// below it move up with their rows, so they stay highlighted and active, and Delete Selected Item
/// then removes them.
#[test]
fn a_drop_on_delete_above_the_active_effect_keeps_the_highlight_on_its_rows() {
    let mut panel = appearance_panel(rect_with_three_effects(), &[]);
    // Drop Shadow, then Twist with Ctrl: both highlighted, Twist active.
    click_row(&mut panel, "Drop Shadow", egui::Modifiers::NONE);
    click_row(&mut panel, "Twist", egui::Modifiers::COMMAND);
    drag_row(&mut panel, "Outer Glow", DELETE, egui::Modifiers::NONE);
    assert_eq!(object_effects(&panel.app()), ["stylize.dropShadow", "distort.twist"]);
    panel.click(DELETE);
    assert!(object_effects(&panel.app()).is_empty(), "both highlighted effects removed: {:?}", object_effects(&panel.app()));
}

/// `first_selected` gives the `Arc` the document holds for the first selected object, nested in a
/// group too, not a copy of it; nothing with nothing selected or no document open.
#[test]
fn first_selected_is_the_node_the_document_holds() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    assert!(first_selected(&app).is_none(), "no document");
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let a = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}))["id"].clone();
    let b = run(&mut app, "shape.ellipse", json!({"x": 70, "y": 10, "width": 50, "height": 50}))["id"].clone();
    let held = |app: &VectorcraftApp, id: &Value| layers::node_arc(&app.session.active().unwrap().doc, NodeId(id.as_u64().unwrap())).unwrap();
    run(&mut app, "select.set", json!({ "ids": [a, b] }));
    let id = app.session.active().unwrap().selection.objects[0];
    let first = first_selected(&app).expect("a selected object");
    assert_eq!(first.id, id, "the first of the selection");
    assert!(Arc::ptr_eq(&first, &held(&app, &json!(id.0))), "the first selected object, as the document holds it");
    run(&mut app, "object.group", json!({}));
    run(&mut app, "select.set", json!({ "ids": [a] }));
    assert!(Arc::ptr_eq(&first_selected(&app).expect("the rectangle"), &held(&app, &a)), "a node inside a group");
    run(&mut app, "select.none", json!({}));
    assert!(first_selected(&app).is_none(), "nothing selected");
}

/// Right-clicking a stroke row, on its label, picks it and opens its menu: Duplicate, Delete and Hide Stroke.
#[test]
fn right_clicking_a_stroke_row_selects_it_and_exposes_context_menu() {
    let mut panel = appearance_panel(app_with_rect(), &[]);
    assert_eq!(panel.app().session.appearance_item(), None);
    panel.secondary_click("Stroke:");
    assert_eq!(panel.app().session.appearance_item(), Some(1), "right-clicking the stroke row picked it");
    for name in ["Duplicate Stroke", "Delete Stroke", "Hide Stroke"] {
        assert!(panel.shows(name), "the menu has {name}");
    }
}

/// The menu's Duplicate Stroke copies the stroke in one undo step.
#[test]
fn clicking_duplicate_stroke_duplicates_the_stroke_with_one_undo_step() {
    let mut panel = appearance_panel(app_with_rect(), &[]);
    let before = stack_items(&panel.app());
    panel.secondary_click("Stroke:");
    panel.click("Duplicate Stroke");
    let items = stack_items(&panel.app());
    assert_eq!(items.len(), before.len() + 1, "{items:?}");
    assert_eq!(items.iter().filter(|(fill, _)| !*fill).count(), 2, "two strokes: {items:?}");
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(stack_items(&panel.app()), before, "one undo step");
}

/// Right-clicking an effect row, on its label, opens Edit Effect…, Duplicate, Delete and Hide Effect; Delete Effect
/// removes it in one undo step.
#[test]
fn clicking_delete_effect_removes_the_effect_from_appearance() {
    let mut app = app_with_rect();
    run(&mut app, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    let mut panel = appearance_panel(app, &[]);
    panel.secondary_click("Drop Shadow");
    for name in ["Edit Effect…", "Duplicate Effect", "Delete Effect", "Hide Effect"] {
        assert!(panel.shows(name), "the menu has {name}");
    }
    panel.click("Delete Effect");
    assert!(object_effects(&panel.app()).is_empty());
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(object_effects(&panel.app()), ["stylize.dropShadow"], "one undo step");
}

/// Right-clicking the object row picks it, so no fill or stroke stays active, and opens Clear Appearance and Reduce
/// to Basic Appearance; Clear Appearance clears it in one undo step.
#[test]
fn right_clicking_root_object_row_exposes_clear_and_reduce_appearance() {
    let mut app = app_with_rect();
    appearance::select_row(&mut app, appearance::Sel::Item(1));
    assert_eq!(app.session.appearance_item(), Some(1));
    let mut panel = appearance_panel(app, &[]);
    panel.secondary_click("Rectangle");
    assert_eq!(panel.app().session.appearance_item(), None, "the object row is picked");
    assert!(panel.shows("Clear Appearance") && panel.shows("Reduce to Basic Appearance"));
    // The menu's item, not the footer's button of the same name.
    panel.click_menu_item("Clear Appearance");
    let cleared = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 1.0);
    assert_eq!(first_selected(&panel.app()).unwrap().appearance, cleared);
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_ne!(first_selected(&panel.app()).unwrap().appearance, cleared, "one undo step");
}

/// Reduce to Basic Appearance is on when any selected object has more than a basic appearance, and reduces each of
/// them.
#[test]
fn reduce_to_basic_enabled_when_any_selected_subject_needs_reduction() {
    let mut app = app_with_rect();
    let basic = first_selected(&app).unwrap().id.0;
    let extra = run(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "select.set", json!({"ids": [basic]}));
    let mut panel = appearance_panel(app, &[]);
    panel.secondary_click("Rectangle");
    assert!(panel.shows("Reduce to Basic Appearance") && !panel.enabled("Reduce to Basic Appearance"), "off with only a basic object");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    run(&mut panel.app(), "select.set", json!({"ids": [basic, extra]}));
    panel.secondary_click("Rectangle");
    assert!(panel.enabled("Reduce to Basic Appearance"), "on with an object to reduce");
    panel.click("Reduce to Basic Appearance");
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    for id in [basic, extra] {
        assert!(doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.is_basic(), "{id} is basic");
    }
}

/// With two fills/strokes picked, the menu's Duplicate Items copies both in one undo step.
#[test]
fn right_clicking_multi_selected_items_shows_plural_duplicate_and_delete() {
    let mut panel = appearance_panel(app_with_rect(), &[]);
    click_row(&mut panel, "Stroke:", egui::Modifiers::NONE);
    click_row(&mut panel, "Fill:", egui::Modifiers::COMMAND);
    panel.secondary_click("Stroke:");
    assert!(panel.shows("Duplicate Items") && panel.shows("Delete Items"));
    panel.click("Duplicate Items");
    assert_eq!(stack_items(&panel.app()).len(), 4, "both rows copied");
    run(&mut panel.app(), "edit.undo", json!({}));
    assert_eq!(stack_items(&panel.app()).len(), 2, "one undo step");
}

/// A frame's object menu disables actions that require an ordinary object appearance.
#[test]
fn type_path_review_object_menu_disables_unsupported_actions() {
    let mut frame = selected_type_path_panel();
    let before = stack_gesture_state(&frame);
    frame.secondary_click("Path");
    assert!(!frame.menu_item_enabled("Clear Appearance"));
    assert!(!frame.menu_item_enabled("Reduce to Basic Appearance"));
    frame.click("Clear Appearance");
    assert_eq!(stack_gesture_state(&frame), before);
    let mut ordinary = appearance_panel(app_with_rect(), &[]);
    ordinary.secondary_click("Rectangle");
    assert!(ordinary.menu_item_enabled("Clear Appearance"));
}
