//! #1212: real ruler gestures and position fields share the document's zero point.

use craft_geom::Point;
use egui::{Event, Key, PointerButton, Pos2, Rect, Ui, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::{NodeId, Unit};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::{VectorcraftApp, canvas, chrome, panels};

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.rulers = true;
    app.ui.control_bar = true;
    app
}

fn context() -> egui::Context {
    crate::testing::ui_context()
}

/// One frame of `draw` with `events`. The window is wide enough for the Control bar to keep its inline X/Y/W/H fields
/// beside the align strip.
fn output(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>, draw: fn(&mut VectorcraftApp, &mut Ui)) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2200.0, 900.0))),
        time: Some(ctx.input(|i| i.time) + 0.05),
        events,
        ..Default::default()
    };
    crate::testing::part_frame(app, ctx, raw, draw)
}

/// The texts one frame of `draw` with `events` painted ([`output`]), and where.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Vec<(String, Rect)> {
    let out = output(app, ctx, events, draw);
    crate::tests_labels::text_shapes(&out)
        .into_iter()
        .map(|(t, transform)| (t.galley.text().to_string(), transform * Rect::from_min_size(t.pos, t.galley.size())))
        .collect()
}

/// How many fields show `v` points: painted as one run, or as its number with the unit as the next run on its row.
fn shown(texts: &[(String, Rect)], v: f64) -> usize {
    let whole = Unit::Points.format(v);
    let Some((number, unit)) = whole.rsplit_once(' ') else { return texts.iter().filter(|(t, _)| *t == whole).count() };
    let unit_next = |r: &Rect| {
        texts
            .iter()
            .filter(|(_, u)| u.left() >= r.right() && (u.center().y - r.center().y).abs() < 4.0)
            .min_by(|a, b| a.1.left().total_cmp(&b.1.left()))
            .is_some_and(|(t, _)| t == unit)
    };
    texts.iter().filter(|(t, r)| *t == whole || (t == number && unit_next(r))).count()
}

fn press(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn key(key: Key) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

/// The middle of the rulers' corner. The view starts one strip thickness in from the corner of the canvas area, which
/// is the screen's, so the corner's middle is half of the view's start.
pub(crate) fn corner(app: &VectorcraftApp) -> Pos2 {
    let min = app.view().map_or(Pos2::ZERO, |v| v.rect.min);
    pos2(min.x / 2.0, min.y / 2.0)
}

fn start_drag(app: &mut VectorcraftApp, ctx: &egui::Context, to: Pos2) {
    let at = corner(app);
    frame(app, ctx, vec![Event::PointerMoved(at)], canvas::show);
    frame(app, ctx, vec![press(at, true)], canvas::show);
    frame(app, ctx, vec![Event::PointerMoved(to)], canvas::show);
}

#[test]
fn ruler_origin_drag_uses_the_rotated_zoomed_view_and_commits_only_on_release() {
    let mut app = app();
    app.select_tool("rectangle");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let v = app.view_mut().unwrap();
    v.center = Point::new(220.0, 130.0);
    v.zoom = 2.3;
    v.rotation = 35.0;
    frame(&mut app, &ctx, vec![], canvas::show);
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    let goal = Point::new(125.25, 90.5);
    let to = app.canvas_view().unwrap().to_screen(goal);
    start_drag(&mut app, &ctx, to);
    assert_eq!(&*app.session.doc().unwrap().doc, &*before, "preview does not edit the document");
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    let st = app.session.doc().unwrap();
    assert!(st.doc.ruler_origin_for(0).distance(goal) < 1e-4, "{:?}", st.doc.ruler_origin_for(0));
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.doc.art_bounds(), None, "the drawing tool never receives the corner drag");
    assert!(st.doc.ruler_guides().is_empty());
    let origin = st.doc.ruler_origin_for(0);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(&*app.session.doc().unwrap().doc, &*before);
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.ruler_origin(), origin);
}

/// The origin snaps as a drawn point does: dragged next to a rectangle's corner, it is set on it.
#[test]
fn ruler_origin_drag_snaps_onto_the_art() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    // The Hand tool shows no smart guides of its own as the pointer passes over the corner.
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let to = app.canvas_view().unwrap().to_screen(Point::new(100.4, 99.6));
    frame(&mut app, &ctx, vec![Event::PointerMoved(to)], canvas::show);
    assert!(app.session.overlays(app.view_info()).is_empty());
    start_drag(&mut app, &ctx, to);
    frame(&mut app, &ctx, vec![], canvas::show);
    assert!(!app.session.overlays(app.view_info()).is_empty(), "the guide showing what it snapped to");
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    assert_eq!(app.ruler_origin(), Point::new(100.0, 100.0));
    assert!(app.session.overlays(app.view_info()).is_empty());
}

/// The straight lines a canvas frame with `events` painted, more than half the view long: the x of the upright ones and
/// the y of the level ones.
fn long_lines(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) -> (Vec<f32>, Vec<f32>) {
    let out = output(app, ctx, events, canvas::show);
    let view = app.view().unwrap().rect;
    let (mut upright, mut level) = (vec![], vec![]);
    for (shape, transform, _) in crate::tests_labels::painted_shapes(&out.shapes) {
        let ends = match shape {
            egui::Shape::LineSegment { points, .. } => *points,
            egui::Shape::Path(path) if path.points.len() == 2 => [path.points[0], path.points[1]],
            _ => continue,
        };
        let [a, b] = ends.map(|p| transform * p);
        if (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() > view.height() / 2.0 {
            upright.push(a.x);
        } else if (a.y - b.y).abs() < 0.5 && (a.x - b.x).abs() > view.width() / 2.0 {
            level.push(a.y);
        }
    }
    (upright, level)
}

/// #15516: while the origin is dragged next to a rectangle's corner, its two lines cross on the corner it snaps to,
/// where the release puts it, and none is drawn through the pointer.
#[test]
fn ruler_origin_drag_draws_its_lines_at_the_snapped_point() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let snapped = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let to = snapped + vec2(2.0, -2.0);
    let at = corner(&app);
    frame(&mut app, &ctx, vec![Event::PointerMoved(at)], canvas::show);
    frame(&mut app, &ctx, vec![press(at, true)], canvas::show);
    let (upright, level) = long_lines(&mut app, &ctx, vec![Event::PointerMoved(to)]);
    let near = |lines: &[f32], at: f32| lines.iter().any(|v| (v - at).abs() < 1.0);
    assert!(near(&upright, snapped.x) && near(&level, snapped.y), "at the corner: {snapped:?} {upright:?} {level:?}");
    assert!(!near(&upright, to.x) && !near(&level, to.y), "at the pointer: {to:?} {upright:?} {level:?}");
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    assert_eq!(app.ruler_origin(), Point::new(100.0, 100.0));
}

/// How near a target pulls the dragged origin counts from the zoom the frame shows: in the frame a pinch moves the
/// rectangle's corner out of reach, the lines are at the pointer already.
#[test]
fn ruler_origin_drag_snaps_at_the_zoom_a_pinch_gives_in_the_same_frame() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let target = Point::new(100.0, 100.0);
    let to = app.canvas_view().unwrap().to_screen(target) + vec2(2.0, -2.0);
    start_drag(&mut app, &ctx, to);
    assert!(!app.session.overlays(app.view_info()).is_empty(), "it snaps before the pinch");
    let (upright, level) = long_lines(&mut app, &ctx, vec![Event::Zoom(3.0)]);
    let snapped = app.canvas_view().unwrap().to_screen(target);
    let reach = app.session.prefs.snapping_tolerance as f32;
    assert!((snapped.x - to.x).abs() > reach && (snapped.y - to.y).abs() > reach, "the pinch moves the corner away: {snapped:?} {to:?}");
    let near = |lines: &[f32], at: f32| lines.iter().any(|v| (v - at).abs() < 1.0);
    assert!(near(&upright, to.x) && near(&level, to.y), "at the pointer: {to:?} {upright:?} {level:?}");
    assert!(!near(&upright, snapped.x) && !near(&level, snapped.y), "at the corner: {snapped:?} {upright:?} {level:?}");
}

/// Dragged onto a snap and back over the rulers' corner, the origin is at its start again: the frame that takes it there
/// paints no guide, and the release records no undo step.
#[test]
fn ruler_origin_dragged_back_over_the_corner_shows_no_snapping_guide() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let undo = app.session.doc().unwrap().history.undo.len();
    let to = app.canvas_view().unwrap().to_screen(Point::new(100.4, 99.6));
    start_drag(&mut app, &ctx, to);
    // The smart guide on a path's corner is its label.
    let labels = |texts: Vec<(String, Rect)>| texts.iter().filter(|(text, _)| text == "anchor").count();
    assert_eq!(labels(frame(&mut app, &ctx, vec![], canvas::show)), 1, "the guide shows");
    let back = corner(&app);
    assert_eq!(labels(frame(&mut app, &ctx, vec![Event::PointerMoved(back)], canvas::show)), 0, "none is painted over the corner");
    assert!(app.session.overlays(app.view_info()).is_empty(), "the guide is gone");
    frame(&mut app, &ctx, vec![press(back, false)], canvas::show);
    assert_eq!(app.ruler_origin(), Point::ZERO);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
}

/// Dropped so that it snaps onto the point it is already at, the origin runs no command: nothing is journaled, so a
/// recorded action does not set the origin.
#[test]
fn ruler_origin_dropped_where_it_already_is_runs_no_command() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("document.setRulerOrigin", json!({"x": 100, "y": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let ran = app.session.journal.len();
    let to = app.canvas_view().unwrap().to_screen(Point::new(100.4, 99.6));
    start_drag(&mut app, &ctx, to);
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    assert_eq!(app.ruler_origin(), Point::new(100.0, 100.0));
    assert_eq!(app.session.journal.len(), ran);
}

/// The rulers show the artboard's corner for an artboard origin out of range. An origin dropped on that corner still
/// clears the stored one.
#[test]
fn ruler_origin_dropped_on_the_corner_shown_for_one_out_of_range_clears_it() {
    let mut app = app();
    app.select_tool("hand");
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.rulers = vectorcraft_doc::RulerMode::Artboard;
    let (id, far) = (doc.artboards[0].id, 2.0 * doc.coord_limit());
    doc.artboard_ruler_origins.insert(id, craft_geom::Vec2::new(far, 0.0));
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    assert_eq!(app.ruler_origin(), Point::ZERO);
    let to = app.canvas_view().unwrap().to_screen(Point::new(0.4, 0.4));
    start_drag(&mut app, &ctx, to);
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    assert!(app.session.doc().unwrap().doc.artboard_ruler_origins.is_empty());
}

/// Video rulers count from the artboard's corner whatever the document's origin, so an origin dropped so that it snaps
/// onto that corner lands where the shown one was: the document's still moves there.
#[test]
fn ruler_origin_snapped_onto_the_video_rulers_zero_sets_the_documents_origin() {
    let mut app = app();
    app.run("document.setRulerOrigin", json!({"x": 50, "y": 50})).unwrap();
    app.ui.view.video_rulers = true;
    app.select_tool("hand");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    let to = app.canvas_view().unwrap().to_screen(Point::new(0.4, 0.4));
    start_drag(&mut app, &ctx, to);
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    assert_eq!(app.session.doc().unwrap().doc.ruler_origin_for(0), Point::ZERO);
}

#[test]
fn ruler_origin_double_click_resets_to_the_active_artboard() {
    let mut app = app();
    app.run("view.globalRulers", json!({"global": true})).unwrap();
    app.run("artboard.new", json!({"x": 700, "y": -250, "width": 200, "height": 150})).unwrap();
    app.run("document.setRulerOrigin", json!({"x": 125, "y": 90})).unwrap();
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    app.view_mut().unwrap().artboard = 1;
    let at = corner(&app);
    let undo = app.session.doc().unwrap().history.undo.len();
    for _ in 0..2 {
        frame(&mut app, &ctx, vec![Event::PointerMoved(at)], canvas::show);
        frame(&mut app, &ctx, vec![press(at, true)], canvas::show);
        frame(&mut app, &ctx, vec![press(at, false)], canvas::show);
    }
    assert_eq!(app.ruler_origin(), Point::new(700.0, -250.0));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.ruler_origin(), Point::new(125.0, 90.0));
}

#[test]
fn ruler_origin_cancelled_drags_do_not_modify_either_document() {
    #[derive(Debug, PartialEq)]
    enum Cancel {
        Outside,
        Escape,
        Focus,
        Document,
        HideRulers,
    }
    for cancel in [Cancel::Outside, Cancel::Escape, Cancel::Focus, Cancel::Document, Cancel::HideRulers] {
        let mut app = app();
        app.run("document.setRulerOrigin", json!({"x": 25, "y": 30})).unwrap();
        let ctx = context();
        frame(&mut app, &ctx, vec![], canvas::show);
        let to = app.view().unwrap().rect.center();
        let before = app.session.doc().unwrap().doc.clone();
        let undo = app.session.doc().unwrap().history.undo.len();
        start_drag(&mut app, &ctx, to);
        let release = match cancel {
            Cancel::Outside => pos2(4.0, 4.0),
            Cancel::Escape => {
                frame(&mut app, &ctx, vec![key(Key::Escape)], canvas::show);
                assert!(app.session.overlays(app.view_info()).is_empty(), "the snapping guides go too");
                to
            }
            Cancel::Focus => {
                // As the host reports it: the window unfocused, and the event that says so.
                let lost = egui::RawInput { focused: false, events: vec![Event::WindowFocused(false)], ..Default::default() };
                let mut out = ctx.run_ui(lost, |ui| canvas::show(&mut app, ui));
                out.textures_delta.clear();
                to
            }
            Cancel::Document => {
                app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
                to
            }
            Cancel::HideRulers => {
                assert!(!app.session.overlays(app.view_info()).is_empty(), "the snapping guides show");
                app.ui.view.rulers = false;
                frame(&mut app, &ctx, vec![], canvas::show);
                assert!(app.session.overlays(app.view_info()).is_empty(), "the snapping guides go with the rulers");
                to
            }
        };
        frame(&mut app, &ctx, vec![Event::PointerMoved(release), press(release, false)], canvas::show);
        if cancel == Cancel::Document {
            assert_eq!(app.ruler_origin(), Point::ZERO);
            app.run("document.activate", json!({"index": 0})).unwrap();
            assert_eq!(&*app.session.doc().unwrap().doc, &*before);
        } else {
            assert_eq!(&*app.session.doc().unwrap().doc, &*before, "{cancel:?}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{cancel:?}");
        }
    }
}

#[test]
fn ruler_origin_position_fields_show_relative_values_and_edit_absolute_positions() {
    for draw in [panels::properties::show as fn(&mut VectorcraftApp, &mut Ui), panels::transform::show, chrome::control_bar] {
        for (label, arrow) in [("X", (1.0, 0.0)), ("Y", (0.0, 1.0))] {
            let mut app = app();
            let id = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
            app.run("document.setRulerOrigin", json!({"x": 120, "y": 50})).unwrap();
            let ctx = context();
            frame(&mut app, &ctx, vec![], draw);
            let texts = frame(&mut app, &ctx, vec![], draw);
            assert!(shown(&texts, 20.0) >= 2, "{texts:?}");
            let label = texts.iter().find(|(t, _)| t == label).unwrap().1;
            let at = pos2(label.right() + 40.0, label.center().y);
            frame(&mut app, &ctx, vec![Event::PointerMoved(at), press(at, true)], draw);
            frame(&mut app, &ctx, vec![press(at, false)], draw);
            frame(&mut app, &ctx, vec![key(Key::ArrowUp)], draw);
            let bounds = app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
            assert_eq!((bounds.x0, bounds.y0), (100.0 + arrow.0, 50.0 + arrow.1));
            assert_eq!((bounds.width(), bounds.height()), (80.0, 40.0));
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0, 100.0);
        }
    }
}

#[test]
fn ruler_origin_artboard_fields_preserve_the_absolute_reference_point() {
    for draw in [panels::properties::show as fn(&mut VectorcraftApp, &mut Ui), panels::transform::show] {
        for label in ["X", "Y"] {
            let mut app = app();
            app.run("document.setRulerOrigin", json!({"x": 120, "y": 50})).unwrap();
            app.select_tool("artboard");
            let ctx = context();
            frame(&mut app, &ctx, vec![], draw);
            let texts = frame(&mut app, &ctx, vec![], draw);
            let label_rect = texts.iter().find(|(t, _)| t == label).unwrap().1;
            let at = pos2(label_rect.right() + 40.0, label_rect.center().y);
            frame(&mut app, &ctx, vec![Event::PointerMoved(at), press(at, true)], draw);
            frame(&mut app, &ctx, vec![press(at, false)], draw);
            frame(&mut app, &ctx, vec![key(Key::ArrowUp)], draw);
            let ab = app.session.doc().unwrap().doc.artboards[0].rect;
            assert_eq!((ab.x0, ab.y0), if label == "X" { (1.0, 0.0) } else { (0.0, 1.0) });
            assert_eq!((ab.width(), ab.height()), (400.0, 300.0));
        }
    }
}

// View › Rulers › Change to Global / Artboard Rulers (public documentation:
// https://helpx.adobe.com/illustrator/desktop/measure-and-align/grids-and-guides/about-rulers.html):
// artboard rulers, a new document's, count from the active artboard's top-left corner; global
// rulers from one zero point for the whole document.

/// A document with a second artboard at (700, -250) and a rectangle on it at (720, -230).
fn two_boards() -> (VectorcraftApp, NodeId) {
    let mut app = app();
    app.run("artboard.new", json!({"x": 700, "y": -250, "width": 200, "height": 150})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 720, "y": -230, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
    (app, id)
}

#[test]
fn artboard_rulers_position_fields_count_from_the_active_artboard() {
    for draw in [panels::properties::show as fn(&mut VectorcraftApp, &mut Ui), panels::transform::show, chrome::control_bar] {
        let (mut app, id) = two_boards();
        let ctx = context();
        frame(&mut app, &ctx, vec![], draw);
        app.view_mut().unwrap().artboard = 1;
        assert_eq!(app.ruler_origin(), Point::new(700.0, -250.0));
        let texts = frame(&mut app, &ctx, vec![], draw);
        // The reference point is the centre (760, -210): 60 and 40 from artboard 2's corner.
        for v in [60.0, 40.0] {
            assert!(shown(&texts, v) > 0, "X and Y count from artboard 2: {texts:?}");
        }
        // Typing a position puts the object there on the active artboard's rulers.
        let label = texts.iter().find(|(t, _)| t == "X").unwrap().1;
        let at = pos2(label.right() + 40.0, label.center().y);
        frame(&mut app, &ctx, vec![Event::PointerMoved(at), press(at, true)], draw);
        frame(&mut app, &ctx, vec![press(at, false)], draw);
        frame(&mut app, &ctx, vec![key(Key::ArrowUp)], draw);
        let bounds = app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        assert_eq!((bounds.x0, bounds.y0), (721.0, -230.0));
        // Global rulers: the same object reads from the document's zero point.
        app.run("view.globalRulers", json!({"global": true})).unwrap();
        assert_eq!(app.ruler_origin(), Point::ZERO);
        frame(&mut app, &ctx, vec![], draw);
        let texts = frame(&mut app, &ctx, vec![], draw);
        assert!(shown(&texts, 761.0) > 0, "{texts:?}");
        assert_eq!(shown(&texts, 61.0), 0, "{texts:?}");
    }
}

#[test]
fn ruler_origin_drag_with_artboard_rulers_sets_the_active_artboards_origin() {
    let (mut app, _) = two_boards();
    app.select_tool("rectangle");
    let ctx = context();
    frame(&mut app, &ctx, vec![], canvas::show);
    app.view_mut().unwrap().artboard = 1;
    let v = app.view_mut().unwrap();
    v.center = Point::new(800.0, -175.0);
    frame(&mut app, &ctx, vec![], canvas::show);
    let goal = Point::new(760.0, -200.0);
    let to = app.canvas_view().unwrap().to_screen(goal);
    start_drag(&mut app, &ctx, to);
    frame(&mut app, &ctx, vec![press(to, false)], canvas::show);
    let doc = app.session.doc().unwrap().doc.clone();
    assert!(doc.ruler_origin_for(1).distance(goal) < 1e-4, "{:?}", doc.ruler_origin_for(1));
    assert_eq!(doc.ruler_origin_for(0), Point::ZERO, "the first artboard keeps its own");
    assert_eq!(doc.ruler_origin, Point::ZERO, "the global zero point is apart");
    assert!(app.ruler_origin().distance(goal) < 1e-4);
    app.view_mut().unwrap().artboard = 0;
    assert_eq!(app.ruler_origin(), Point::ZERO);
}

#[test]
fn change_to_global_rulers_menu_item_toggles_and_names_the_other_mode() {
    let (mut app, _) = two_boards();
    assert_eq!(crate::menus::dynamic_label(&app, "view.globalRulers", "Change to Global Rulers"), "Change to Global Rulers");
    app.run("view.globalRulers", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.rulers, vectorcraft_doc::RulerMode::Global);
    assert_eq!(crate::menus::dynamic_label(&app, "view.globalRulers", "Change to Global Rulers"), "Change to Artboard Rulers");
    app.run("view.globalRulers", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.rulers, vectorcraft_doc::RulerMode::Artboard);
}

/// #2849: View › Rulers › Show Video Rulers shows the rulers in video pixels (what they read is
/// `canvas::rulers::tests`). The item then reads Hide Video Rulers, which puts the rulers back in
/// points from the ruler origin, and hiding the rulers names the item Show Video Rulers again.
#[test]
fn show_video_rulers_command_state_follows_the_rulers() {
    let (mut app, _) = two_boards();
    app.ui.view.rulers = false;
    let label = |app: &VectorcraftApp| crate::menus::dynamic_label(app, "view.videoRulers", "Show Video Rulers");
    assert_eq!(label(&app), "Show Video Rulers");
    assert_eq!(app.run("view.videoRulers", json!({})).unwrap(), json!(true));
    assert!(app.ui.view.rulers && app.ui.view.video_rulers, "the rulers show");
    assert_eq!(label(&app), "Hide Video Rulers");
    assert_eq!(app.run("view.videoRulers", json!({})).unwrap(), json!(false));
    assert!(app.ui.view.rulers && !app.ui.view.video_rulers, "the rulers stay");
    assert_eq!(label(&app), "Show Video Rulers");
    app.run("view.videoRulers", json!({})).unwrap();
    app.run("view.rulers", json!({})).unwrap();
    assert_eq!(label(&app), "Show Video Rulers", "hidden with Show Rulers, the item offers to show them again");
}
