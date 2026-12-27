//! The Simplify and Smooth sliders' strip and the Simplify dialog it opens, driven through the window's frame.

// PLAN: `mod tests_scroll;` (dialogs.rs) goes with the deleted `tests_scroll.rs`; the line is hub-w2's.

use egui::accesskit::Role;
use egui::{Event, Pos2, Rect, Vec2, pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::tests::{SCREEN, confirm, frame, set, settle, window};
use super::*;
use crate::VectorcraftApp;

/// The name of the strip's slider in the access tree: the command's, as production named it.
const STRIP_SLIDER: &str = "Simplify";

fn key(code: egui::Key) -> Event {
    Event::Key { key: code, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Drag with the mouse from `from` by `by`, in steps, then let go.
fn drag(app: &mut VectorcraftApp, from: Pos2, by: Vec2) {
    frame(app, vec![Event::PointerMoved(from), button(from, true)]);
    for i in 1..=6 {
        frame(app, vec![Event::PointerMoved(from + by * (i as f32 / 6.0))]);
    }
    frame(app, vec![button(from + by, false)]);
    frame(app, vec![]);
}

fn click(app: &mut VectorcraftApp, pos: Pos2) {
    frame(app, vec![Event::PointerMoved(pos), button(pos, true)]);
    frame(app, vec![button(pos, false)]);
    frame(app, vec![]);
}

/// The strip's slider, found by its role and name in the access tree.
fn strip_slider(app: &mut VectorcraftApp) -> Rect {
    settle(app);
    let out = frame(app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    let (_, node) = update
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Slider && node.label().is_some_and(|name| name.contains(STRIP_SLIDER)))
        .expect("the strip's slider");
    let b = node.bounds().expect("bounds");
    Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
}

/// Drags the strip's slider to its start (level 0) or its end (level 100).
fn drag_strip(app: &mut VectorcraftApp, to_end: bool) {
    let rail = strip_slider(app);
    let by = rail.width() * if to_end { 2.0 } else { -2.0 };
    drag(app, rail.center(), vec2(by, 0.0));
}

fn app_with_dense_path() -> VectorcraftApp {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let anchors: Vec<_> = (0..20).map(|i| json!({"x": 30 + i * 15, "y": 100.0 + (i % 2) as f64 * 0.1})).collect();
    let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 19]]})).unwrap();
    app
}

/// Object › Path › Simplify, then the slider's More Options: the Simplify dialog.
fn open_simplify_dialog(app: &mut VectorcraftApp) {
    crate::menus::invoke(app, "object.path.simplify", json!({}));
    simplify_slider::more_options(app).unwrap();
}

/// The anchors of the paths in `app`'s document.
fn anchor_count(app: &VectorcraftApp) -> usize {
    let mut n = 0;
    app.session.doc().unwrap().doc.walk(|node| {
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &node.kind {
            n += path.anchor_count();
        }
    });
    n
}

/// The parameters of the Simplify preview on the canvas.
fn simplify_preview(app: &VectorcraftApp) -> serde_json::Value {
    app.session.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).expect("a preview").1
}

/// Object › Path › Simplify opens a slider under the selection that previews the auto-simplified result (the path is
/// 285 pt wide: level 55, 0.7125 pt). Dragging it to the right previews more anchor points and to the left fewer, and
/// Enter keeps the result as one undo step.
#[test]
fn simplify_opens_a_slider_whose_drag_previews_fewer_or_more_points() {
    let mut app = app_with_dense_path();
    let undo_len = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    assert!(simplify_slider::showing(&app));
    settle(&mut app);
    assert_eq!(simplify_preview(&app), json!({"level": 55.0}));
    assert_eq!(anchor_count(&app), 2, "the auto-simplified result");
    drag_strip(&mut app, true);
    assert_eq!(simplify_preview(&app), json!({"level": 100.0}));
    let most = anchor_count(&app);
    assert!(most > 2, "{most}");
    drag_strip(&mut app, false);
    assert_eq!(simplify_preview(&app), json!({"level": 0.0}));
    assert_eq!(anchor_count(&app), 2);
    frame(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!simplify_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    assert_eq!(anchor_count(&app), 2);
}

/// The Simplify dialog's count of anchor points before and after is in the window's accessibility tree.
#[test]
fn the_simplify_dialog_names_its_anchor_point_counts() {
    let mut app = app_with_dense_path();
    open_simplify_dialog(&mut app);
    settle(&mut app);
    let out = frame(&mut app, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    let names: Vec<&str> = nodes.iter().filter_map(|(_, node)| node.label()).collect();
    assert!(names.iter().any(|n| n.starts_with("Anchor Points:") && n.contains('→')), "{names:?}");
}

/// A wave of 20 anchors `width` pt wide and `width / 5` pt high, selected.
fn app_with_wave(width: f64) -> VectorcraftApp {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 2000, "height": 2000})).unwrap();
    let anchors: Vec<_> = (0..20)
        .map(|i| {
            let t = i as f64 / 19.0;
            json!({"x": 30.0 + width * t, "y": 500.0 + width / 5.0 * (3.0 * std::f64::consts::PI * t).sin()})
        })
        .collect();
    app.run("path.create", json!({"anchors": anchors})).unwrap();
    app
}

/// Object › Path › Simplify opens the slider at Auto-Simplify's level for the selection's size, not at a fixed level, and
/// the canvas previews the paths as Auto-Simplify leaves them.
#[test]
fn simplify_slider_opens_at_the_auto_simplify_level_of_the_selection() {
    // 1/400 of the longer side: 2.85 pt (level 35), 0.7125 pt (55), 0.07125 pt (89).
    for (width, level) in [(1140.0, 35.0), (285.0, 55.0), (28.5, 89.0)] {
        let mut app = app_with_wave(width);
        crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
        assert_eq!(simplify_slider::opening_level(&app, simplify_slider::StripKind::Simplify), level, "{width} pt");
        settle(&mut app);
        assert_eq!(simplify_preview(&app), json!({ "level": level }), "{width} pt");
        let previewed = app.session.doc().unwrap().doc.clone();
        frame(&mut app, vec![key(egui::Key::Escape)]);
        assert!(!simplify_slider::showing(&app), "{width} pt");
        let auto = app.run("object.path.simplify", json!({"auto": true})).unwrap();
        assert_eq!(auto["level"], json!(level), "{width} pt");
        assert_eq!(app.session.doc().unwrap().doc, previewed, "{width} pt: the preview is Auto-Simplify's result");
    }
}

/// Escape closes the Simplify slider and puts the paths back as they were, with no undo step.
#[test]
fn simplify_slider_escape_puts_the_paths_back() {
    let mut app = app_with_dense_path();
    let before = app.session.doc().unwrap().doc.clone();
    let undo_len = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    // Level 0's tolerance of 32 pt takes out the path's 0.1 pt zigzag; level 100's 1/32 pt keeps it.
    drag_strip(&mut app, false);
    assert_eq!(simplify_preview(&app), json!({"level": 0.0}));
    assert_ne!(app.session.doc().unwrap().doc, before, "the preview changes the path");
    frame(&mut app, vec![key(egui::Key::Escape)]);
    assert!(!simplify_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len);
    assert_eq!(anchor_count(&app), 20);
}

#[test]
fn path_sliders_close_on_a_drawing_switch() {
    for (kind, command) in
        [(simplify_slider::StripKind::Simplify, "object.path.simplify"), (simplify_slider::StripKind::Smooth, "object.path.smooth")]
    {
        let mut app = app_with_dense_path();
        let original = app.session.doc().unwrap().doc.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let anchors: Vec<_> = (0..20).map(|i| json!({"x": 30 + i * 15, "y": 120.0 + (i % 2) as f64 * 0.2})).collect();
        let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
        app.run("select.anchors", json!({"id": id, "anchors": [[0, 19]]})).unwrap();
        let second = app.session.doc().unwrap().doc.clone();
        app.run("document.activate", json!({"index": 0})).unwrap();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());

        app.run("document.activate", json!({"index": 1})).unwrap();
        assert!(simplify_slider::auto_of(&mut app, kind).is_err(), "Auto must not use the second drawing");
        frame(&mut app, vec![]);
        assert!(!simplify_slider::showing_of(&app, kind));
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.doc().unwrap().doc, second);
        assert_eq!(app.session.documents()[0].doc, original);
    }
}

/// The Simplify slider stays where it opened, under the paths as they were, while the preview changes their bounds, so a
/// drag doesn't move the rail under the pointer.
#[test]
fn simplify_slider_stays_where_it_opened_while_the_preview_changes_the_bounds() {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.view_mut().unwrap().rect = Rect::from_min_size(Pos2::ZERO, SCREEN);
    // A hump 20 pt high, which level 0 (32 pt) fits with a lower curve, seen at 400%.
    let anchors: Vec<_> = (0..20).map(|i| json!({"x": 30 + i * 15, "y": 100.0 + 20.0 * (std::f64::consts::PI * i as f64 / 19.0).sin()})).collect();
    app.run("path.create", json!({"anchors": anchors})).unwrap();
    app.run("view.setZoom", json!({"zoom": 400})).unwrap();
    app.view_mut().unwrap().center = craft_geom::Point::new(172.5, 60.0);
    let before = app.selection_bounds().unwrap();
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    let opened = strip_slider(&mut app);
    drag_strip(&mut app, false);
    assert_eq!(simplify_preview(&app), json!({"level": 0.0}));
    let after = app.selection_bounds().unwrap();
    assert!(after.height() < before.height() - 0.5, "the preview changes the bounds: {before:?} → {after:?}");
    assert_eq!(strip_slider(&mut app), opened);
}

/// Auto-Simplify moves the slider back to the level that keeps the path within 1/400 of its size, and a click outside the
/// strip keeps the result as one undo step.
#[test]
fn simplify_slider_auto_simplify_and_a_click_outside_keep_the_result() {
    let mut app = app_with_dense_path();
    let before = app.session.doc().unwrap().doc.clone();
    let undo_len = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    drag_strip(&mut app, true);
    assert_eq!(simplify_preview(&app), json!({"level": 100.0}));
    simplify_slider::auto(&mut app).unwrap();
    frame(&mut app, vec![]);
    // The path is 285 pt wide: 0.7125 pt at most, level 55.
    assert_eq!(app.session.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).unwrap().1, json!({"auto": true}));
    assert_eq!(anchor_count(&app), 2);
    assert!(app.session.in_interaction(), "the result waits for a click outside");
    click(&mut app, Pos2::new(20.0, 20.0));
    assert!(!simplify_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    assert_ne!(app.session.doc().unwrap().doc, before);
}

/// With anchors 10 to 30 of a 41-anchor wave direct-selected, the Simplify slider previews and Enter keeps a refit of only
/// the segments between them, as one undo step: the anchors before and after the run stay exactly as they were. The
/// Simplify dialog (More Options) does the same.
#[test]
fn simplify_slider_and_dialog_simplify_only_the_direct_selected_part_of_a_path() {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 20 + i * 8, "y": 150.0 + 60.0 * (f64::from(i) / 6.0).sin()})).collect();
    let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
    let path = |app: &VectorcraftApp| {
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).and_then(|n| n.path_data()).expect("a path").subpaths[0].anchors.to_vec()
    };
    let original = path(&app);
    let run: Vec<_> = (10..=30).map(|i| json!([0, i])).collect();
    app.run("select.anchors", json!({"id": id, "anchors": run})).unwrap();
    let undo_len = app.session.doc().unwrap().history.undo.len();
    let kept = |app: &VectorcraftApp, how: &str| {
        let now = path(app);
        assert!(now.len() < 41, "{how}: the run loses anchors");
        assert_eq!(now[..10], original[..10], "{how}: the anchors before the run");
        assert_eq!(now[10].p, original[10].p, "{how}: the run's start anchor");
        assert_eq!(now[now.len() - 10..], original[31..], "{how}: the anchors after the run");
        assert_eq!(now[now.len() - 11].p, original[30].p, "{how}: the run's end anchor");
    };
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    app.object_dialogs.strip.as_mut().expect("the slider is open").level = 20.0;
    settle(&mut app);
    assert_eq!(simplify_preview(&app), json!({"level": 20.0}));
    kept(&app, "the slider's preview");
    frame(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!simplify_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    kept(&app, "the slider");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(path(&app), original);
    open_simplify_dialog(&mut app);
    set(&mut app, "tolerance", json!(4));
    settle(&mut app);
    assert!(confirm(&mut app));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    kept(&app, "the dialog");
}

#[test]
fn path_sliders_close_when_file_revert_restores_the_artwork() {
    for (kind, command) in
        [(simplify_slider::StripKind::Simplify, "object.path.simplify"), (simplify_slider::StripKind::Smooth, "object.path.smooth")]
    {
        let mut app = app_with_dense_path();
        let id = app.session.active().unwrap().selection.objects[0];
        let dir = vectorcraft_testkit::TempDir::new("path-slider-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 19]]})).unwrap();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 19]]})).unwrap();
        let restored = app.session.active().unwrap().doc.clone();
        frame(&mut app, vec![]);
        assert!(!simplify_slider::showing_of(&app, kind), "{command}");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().doc, restored);

        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());
    }
}

/// The two sliders: the dialog key `ui.inspect` lists, the menu command that opens it and its undo step's name.
const PATH_SLIDERS: [(&str, &str, &str); 2] =
    [("simplifySlider", "object.path.simplify", "Simplify"), ("smoothSlider", "object.path.smooth", "Smooth")];

/// One control channel request, answered at once.
fn control(app: &mut VectorcraftApp, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = app.ui_ctx.clone().unwrap();
    let (req, _) = craft::automation::ControlRequest::new(method, params);
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("{method} answered later") };
    r
}

/// The open dialog `key` in `ui.inspect`'s `dialogs`.
fn inspected_dialog(app: &mut VectorcraftApp, key: &str) -> Option<serde_json::Value> {
    let r = control(app, "ui.inspect", json!({}));
    r["result"]["dialogs"].as_array()?.iter().find(|d| d["key"] == key).cloned()
}

/// Both sliders show in `ui.inspect` as the dialog their params text names, with field `level`. `ui.dialog.set`
/// moves the slider and previews the level, and `ui.dialog.confirm` keeps the result as one undo step.
#[test]
fn path_sliders_show_in_ui_inspect_and_ui_dialog_confirm_keeps_the_level() {
    for (key, command, label) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        let open = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"));
        assert!(open["fields"]["level"].is_number(), "{open}");

        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 20}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["fields"]["level"], 20.0, "{r}");
        let preview = app.session.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).map(|p| p.1);
        assert_eq!(preview, Some(json!({"level": 20.0})), "{key}");
        settle(&mut app);
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(json!(20.0)), "{key}");

        let r = control(&mut app, "ui.dialog.confirm", json!({"dialog": key}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(inspected_dialog(&mut app, key).is_none(), "{key}");
        assert!(!app.session.in_interaction(), "{key}");
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), undo_len + 1, "{key}");
        assert_eq!(history.undo.last().map(|step| step.label.as_str()), Some(label), "{key}");
    }
}

/// A repeated level succeeds, but another active edit blocks a set and leaves the slider's level unchanged.
#[test]
fn path_sliders_refuse_a_set_when_another_edit_owns_the_interaction() {
    for (key, command, _) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        for _ in 0..2 {
            let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 30}));
            assert_eq!(r["ok"], true, "{key}: {r}");
        }
        let level = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"))["fields"]["level"].clone();
        app.session.cancel_interaction().unwrap();
        app.begin_interaction("Other").unwrap();

        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 20}));
        assert_eq!(r["ok"], false, "{key}: {r}");
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level.clone()), "{key}");
        settle(&mut app);
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level), "{key}");
    }
}

/// `ui.dialog.set` with `action` sets the level and answers in one request, replying `{dialog, result}` with the
/// slider as the set left it: `confirm` keeps the level as one undo step, and `cancel` puts the paths back.
#[test]
fn path_sliders_answer_a_set_with_an_action_in_one_request() {
    for (key, command, label) in PATH_SLIDERS {
        for action in ["confirm", "cancel"] {
            let mut app = app_with_dense_path();
            let before = app.session.active().unwrap().doc.clone();
            let undo_len = app.session.doc().unwrap().history.undo.len();
            crate::menus::invoke(&mut app, command, json!({}));
            settle(&mut app);
            let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "fields": [{"field": "level", "value": 30}], "action": action}));
            assert_eq!(r["ok"], true, "{key} {action}: {r}");
            assert_eq!(r["result"]["dialog"]["key"], key, "{r}");
            assert_eq!(r["result"]["dialog"]["fields"]["level"], 30.0, "{r}");
            assert!(r["result"].get("result").is_some(), "{r}");
            assert!(inspected_dialog(&mut app, key).is_none(), "{key} {action}");
            assert!(!app.session.in_interaction(), "{key} {action}");
            let history = &app.session.doc().unwrap().history;
            if action == "confirm" {
                assert_eq!(history.undo.len(), undo_len + 1, "{key}");
                assert_eq!(history.undo.last().map(|step| step.label.as_str()), Some(label), "{key}");
            } else {
                assert_eq!(history.undo.len(), undo_len, "{key}");
                assert_eq!(app.session.active().unwrap().doc, before, "{key}");
            }
        }
    }
}

/// With a hosted dialog open over a slider, `ui.inspect` lists the slider first, and `"top"` names the hosted dialog.
#[test]
fn path_sliders_list_below_a_hosted_dialog_that_top_names() {
    let mut app = app_with_dense_path();
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    settle(&mut app);
    app.run("ui.javascriptFilesDialog", json!({})).unwrap();
    let r = control(&mut app, "ui.inspect", json!({}));
    let open = r["result"]["dialogs"].as_array().cloned().unwrap_or_default();
    assert!(open.len() >= 2 && open[0]["key"] == "simplifySlider", "{open:?}");
    let r = control(&mut app, "ui.dialog.cancel", json!({"dialog": "top"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(inspected_dialog(&mut app, "simplifySlider").is_some(), "the hosted dialog closed, the slider stays");
    let r = control(&mut app, "ui.inspect", json!({}));
    assert_eq!(r["result"]["dialogs"].as_array().map(Vec::len), Some(open.len() - 1), "{r}");
}

/// `ui.dialog.cancel` on the top dialog puts the paths back, as Escape does. A level outside 0..100, a value that
/// isn't a number and another field are refused, and the slider keeps its level.
#[test]
fn path_sliders_answer_ui_dialog_cancel_and_refuse_bad_fields() {
    for (key, command, _) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        let before = app.session.active().unwrap().doc.clone();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        let level = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"))["fields"]["level"].clone();
        for bad in [json!({"field": "level", "value": 101}), json!({"field": "level", "value": "20"}), json!({"field": "tolerance", "value": 2})] {
            let mut params = bad.clone();
            params["dialog"] = json!(key);
            let r = control(&mut app, "ui.dialog.set", params);
            assert_eq!(r["ok"], false, "{key} {bad}: {r}");
            assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level.clone()), "{key} {bad}");
        }

        let r = control(&mut app, "ui.dialog.cancel", json!({}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(inspected_dialog(&mut app, key).is_none(), "{key}");
        assert!(!app.session.in_interaction(), "{key}");
        assert_eq!(app.session.active().unwrap().doc, before, "{key}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len, "{key}");
    }
}

/// A preview the command refuses (a type object selected, no path) leaves its edit in progress with nothing
/// previewed; `ui.dialog.cancel` still ends that edit, and the document is as it was.
#[test]
fn path_sliders_cancel_ends_the_edit_after_a_refused_preview() {
    for (key, kind) in [("simplifySlider", simplify_slider::StripKind::Simplify), ("smoothSlider", simplify_slider::StripKind::Smooth)] {
        let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        simplify_slider::open(&mut app, kind);
        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 30}));
        assert_eq!(r["ok"], false, "{key}: {r}");
        assert!(app.session.in_interaction(), "{key}: the refused preview's edit is still in progress");

        let r = control(&mut app, "ui.dialog.cancel", json!({"dialog": key}));
        assert_eq!(r["ok"], true, "{key}: {r}");
        assert!(!simplify_slider::showing_of(&app, kind), "{key}");
        assert!(!app.session.in_interaction(), "{key}");
        assert_eq!(app.session.active().unwrap().doc, before, "{key}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len, "{key}");
    }
}

/// A Measure drag joins no edit: `ui.dialog.cancel` and Escape still end the edit a refused preview left open.
#[test]
fn path_sliders_cancel_a_refused_preview_during_a_measure_drag() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    for (key, kind) in [("simplifySlider", simplify_slider::StripKind::Simplify), ("smoothSlider", simplify_slider::StripKind::Smooth)] {
        for escape in [false, true] {
            let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            let before = app.session.active().unwrap().doc.clone();
            let undo_len = app.session.doc().unwrap().history.undo.len();
            let view = ViewInfo::default();
            app.session.select_tool("measure", view).unwrap();
            app.session.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), view).unwrap();
            app.session.pointer(&PointerEvent::new(PointerKind::Drag, 80.0, 70.0), view).unwrap();
            assert!(app.session.tool_busy());
            assert!(!app.session.in_interaction());

            simplify_slider::open(&mut app, kind);
            let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 30}));
            assert_eq!(r["ok"], false, "{key}: {r}");
            assert!(app.session.doc().unwrap().interaction.as_ref().unwrap().preview.is_none());
            assert!(!app.session.interaction_joined_by_tool());
            if escape {
                settle(&mut app);
                frame(&mut app, vec![self::key(egui::Key::Escape)]);
            } else {
                let r = control(&mut app, "ui.dialog.cancel", json!({"dialog": key}));
                assert_eq!(r["ok"], true, "{key}: {r}");
                assert!(app.session.tool_busy());
            }
            assert!(!simplify_slider::showing_of(&app, kind), "{key}, Escape: {escape}");
            assert!(!app.session.in_interaction(), "{key}, Escape: {escape}");
            assert_eq!(app.session.active().unwrap().doc, before, "{key}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len, "{key}");
        }
    }
}

/// A Selection press opens a new drag after a failed slider preview. The slider's Cancel leaves that drag in progress
/// and its release records one undo step.
#[test]
fn path_sliders_cancel_preserves_a_selection_drag_before_its_first_preview() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    for (key, kind) in [("simplifySlider", simplify_slider::StripKind::Simplify), ("smoothSlider", simplify_slider::StripKind::Smooth)] {
        let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap();
        let view = ViewInfo { show_bbox: true, ..ViewInfo::default() };
        app.session.select_tool("selection", view).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        simplify_slider::open(&mut app, kind);
        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 30}));
        assert_eq!(r["ok"], false, "{key}: {r}");
        let selection = app.session.doc().unwrap().interaction.as_ref().unwrap().selection.clone();
        let grab = app.session.with_tool_context(view, vectorcraft_tools::select::bbox_handle_points)[0];

        app.session.pointer(&PointerEvent::new(PointerKind::Down, grab.x, grab.y), view).unwrap();
        assert!(app.session.tool_busy());
        assert!(app.session.interaction_joined_by_tool());
        let interaction = app.session.doc().unwrap().interaction.as_ref().unwrap();
        assert!(interaction.by_tool());
        assert!(interaction.over_dialog_preview);
        assert!(interaction.preview.is_none());
        assert!(!std::sync::Arc::ptr_eq(&interaction.selection, &selection), "{key}: the drag opened a new interaction");
        assert_eq!(interaction.selection, selection);
        let drag_selection = interaction.selection.clone();

        let r = control(&mut app, "ui.dialog.cancel", json!({"dialog": key}));
        assert_eq!(r["ok"], true, "{key}: {r}");
        assert!(!simplify_slider::showing_of(&app, kind), "{key}");
        assert!(app.session.tool_busy());
        let interaction = app.session.doc().unwrap().interaction.as_ref().unwrap();
        assert!(std::sync::Arc::ptr_eq(&interaction.selection, &drag_selection));
        assert!(interaction.preview.is_none());
        assert_eq!(app.session.active().unwrap().doc, before, "{key}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len, "{key}");

        app.session.pointer(&PointerEvent::new(PointerKind::Drag, grab.x - 20.0, grab.y - 20.0), view).unwrap();
        assert!(app.session.doc().unwrap().interaction.as_ref().unwrap().preview.is_some());
        app.session.pointer(&PointerEvent::new(PointerKind::Up, grab.x - 20.0, grab.y - 20.0), view).unwrap();
        assert!(!app.session.in_interaction(), "{key}");
        assert!(!app.session.tool_busy(), "{key}");
        assert_ne!(app.session.active().unwrap().doc, before, "{key}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1, "{key}");
    }
}

/// Object › Path › Smooth opens at level 0 without altering the path, Auto-Smooth moves to an
/// adaptive level and previews it, Escape restores the original path, and confirming keeps one
/// undo step.
#[test]
fn smooth_slider_opens_at_zero_untouched_and_auto_smooth_adapts() {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
    let anchors: Vec<_> =
        (0..=40).map(|i| json!({"x": 30 + i * 9, "y": 180.0 + 40.0 * (f64::from(i) / 6.0).sin() + if i % 2 == 0 { 4.0 } else { -4.0 }})).collect();
    app.run("path.create", json!({"anchors": anchors})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let undo_len = app.session.doc().unwrap().history.undo.len();

    crate::menus::invoke(&mut app, "object.path.smooth", json!({}));
    settle(&mut app);
    assert!(smooth_slider::showing(&app));
    let open = inspected_dialog(&mut app, "smoothSlider").expect("smoothSlider in ui.inspect");
    assert_eq!(open["fields"]["level"], json!(0.0), "Smooth opens untouched at level 0");
    assert_eq!(app.session.active().unwrap().doc, before, "opening Smooth at 0 does not alter the path");

    // Confirming at level 0 closes without recording an undo step.
    frame(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!smooth_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len);
    assert_eq!(app.session.active().unwrap().doc, before);

    // Re-open, run Auto-Smooth, and verify adaptive level + preview + Escape cancel.
    crate::menus::invoke(&mut app, "object.path.smooth", json!({}));
    settle(&mut app);
    let auto = smooth_slider::auto(&mut app).unwrap();
    let level = auto["level"].as_f64().unwrap();
    assert!((25.0..=65.0).contains(&level), "jagged wave gets adaptive level: {level}");
    assert_ne!(app.session.active().unwrap().doc, before, "Auto-Smooth previews immediately");
    frame(&mut app, vec![key(egui::Key::Escape)]);
    assert!(!smooth_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len);

    // Re-open, set high smoothing, drag the move grip to reposition the strip, then click Close.
    crate::menus::invoke(&mut app, "object.path.smooth", json!({}));
    settle(&mut app);
    let r = control(&mut app, "ui.dialog.set", json!({"dialog": "smoothSlider", "field": "level", "value": 90}));
    assert_eq!(r["ok"], true, "{r}");
    let out = frame(&mut app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    let find_bounds = |u: &egui::accesskit::TreeUpdate, role: Role, label: &str| {
        let (_, node) = u
            .nodes
            .iter()
            .find(|(_, node)| node.role() == role && node.label().is_some_and(|name| name == label))
            .unwrap_or_else(|| panic!("{label} node missing"));
        let b = node.bounds().expect("node bounds");
        Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
    };
    let slider_before = find_bounds(&update, Role::Slider, "Smooth");
    let grip = find_bounds(&update, Role::Image, "Move");
    drag(&mut app, grip.center(), vec2(60.0, -30.0));
    settle(&mut app);
    let out = frame(&mut app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    let slider_after = find_bounds(&update, Role::Slider, "Smooth");
    assert!(
        (slider_after.center().x - slider_before.center().x - 60.0).abs() < 4.0
            && (slider_after.center().y - slider_before.center().y + 30.0).abs() < 4.0,
        "dragging Move grip should reposition slider: {slider_before:?} -> {slider_after:?}"
    );
    let close = find_bounds(&update, Role::Button, "Close");
    click(&mut app, close.center());
    assert!(!smooth_slider::showing(&app) && !app.session.in_interaction());
    assert_ne!(app.session.active().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    assert_eq!(app.session.doc().unwrap().history.undo.last().map(|s| s.label.as_str()), Some("Smooth"));
}
