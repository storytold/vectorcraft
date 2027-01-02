use super::*;
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_doc::pattern::RepeatKind;
use vectorcraft_engine::Session;

// PLAN: these drive `Layout::of` and `advance` (the control's own steps) with the document points a press reports;
// a one-pass canvas harness for the real input path belongs to canvas-w32's fixture.

const ALL: Show = Show { nine: true, selecting: true, shaper: true, trace: true };

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    app
}

fn view(app: &VectorcraftApp) -> CanvasView {
    app.view().unwrap().canvas(app.ui_scaling(), Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)))
}

fn layout(app: &mut VectorcraftApp, show: Show) -> Layout {
    let (view, info) = (view(app), app.view_info());
    app.session.with_tool_context(info, |cx| Layout::of(cx, &view, show, None, None))
}

fn widgets(l: &Layout, w: Widget) -> usize {
    l.items.iter().filter(|i| i.widget == w).count()
}

fn node(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::Node {
    app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).cloned().unwrap()
}

/// Presses at screen point `from`, drags to `to` in two moves and releases.
fn drag_through(app: &mut VectorcraftApp, widget: Widget, from: Pos2, to: Pos2) -> Option<Held> {
    let v = view(app);
    let mut held = None;
    let mid = from + (to - from) * 0.5;
    for g in [Gesture::Press(v.to_doc(from)), Gesture::Move(v.to_doc(mid)), Gesture::Move(v.to_doc(to)), Gesture::Release(v.to_doc(to))] {
        advance(app, &mut held, widget, g, Mods::default());
    }
    held
}

/// A press on `widget` at screen point `at`, dragged to `q` and released at `r`, is dragged to `r` before it ends: the
/// release keeps what a drag to `r` shows.
fn check_release_away(app: &mut VectorcraftApp, widget: Widget, at: Pos2, q: Pos2, r: Pos2) {
    let v = view(app);
    let (at, q, r) = (v.to_doc(at), v.to_doc(q), v.to_doc(r));
    let pressed = |app: &mut VectorcraftApp| {
        let mut held = None;
        plan(app, &mut held, widget, Gesture::Press(at), Mods::default());
        assert!(!plan(app, &mut held, widget, Gesture::Move(q), Mods::default()).is_empty(), "the drag to {q:?} changes the widget");
        held
    };
    let mut held = pressed(app);
    let mut want = plan(app, &mut held, widget, Gesture::Move(r), Mods::default());
    assert!(!want.is_empty(), "the drag to {r:?} changes the widget");
    want.push(Action::Commit);
    let mut held = pressed(app);
    assert_eq!(plan(app, &mut held, widget, Gesture::Release(r), Mods::default()), want, "released at {r:?}");
}

/// A drag of `widget` from screen point `at` to `q` is cancelled by a switch to another tool: what it changed goes
/// back, and the release after it commits nothing.
fn check_tool_switch_cancels(app: &mut VectorcraftApp, widget: Widget, at: Pos2, q: Pos2) {
    let v = view(app);
    let before = app.session.active().unwrap().doc.clone();
    let mut held = None;
    advance(app, &mut held, widget, Gesture::Press(v.to_doc(at)), Mods::default());
    advance(app, &mut held, widget, Gesture::Move(v.to_doc(q)), Mods::default());
    assert_ne!(*app.session.active().unwrap().doc, *before, "the drag previews");
    app.select_tool("directSelection");
    let visible = shown(app, app.session.tool_id());
    let l = layout(app, visible);
    end_hidden(app, &mut held, &l);
    assert!(held.is_none(), "a tool switch cancels the drag");
    assert_eq!(*app.session.active().unwrap().doc, *before, "its value goes back");
    assert!(plan(app, &mut held, widget, Gesture::Release(v.to_doc(q)), Mods::default()).is_empty(), "the release commits nothing");
}

fn mirror_app() -> (VectorcraftApp, u64) {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 80})).unwrap();
    let id = app.run("object.repeat.mirror", json!({})).unwrap()["id"].as_u64().unwrap();
    (app, id)
}

fn grid_of(app: &VectorcraftApp, id: u64) -> (u32, u32, f64) {
    let NodeKind::Repeat(spec) = &node(app, id).kind else { panic!("a repeat") };
    let RepeatKind::Grid { rows, cols, h_spacing, .. } = spec.kind else { panic!("a grid") };
    (rows, cols, h_spacing)
}

fn radial_of(app: &VectorcraftApp, id: u64) -> (u32, f64) {
    let NodeKind::Repeat(spec) = &node(app, id).kind else { panic!("a repeat") };
    let RepeatKind::Radial { instances, radius, .. } = spec.kind else { panic!("a radial") };
    (instances, radius)
}

fn radial_center_of(app: &VectorcraftApp, id: u64) -> Point {
    let NodeKind::Repeat(spec) = &node(app, id).kind else { panic!("a repeat") };
    let RepeatKind::Radial { center, .. } = spec.kind else { panic!("a radial") };
    center
}

#[test]
fn the_shaper_widget_points_to_the_other_mode() {
    let mut app = app();
    for x in [0, 50] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
    }
    app.run("shaper.scribble", json!({"points": [[25, 20], [75, 35], [30, 50], [125, 65]]})).unwrap();
    let mark = layout(&mut app, ALL).shaper.unwrap();
    assert!(!mark.construction);
    let v = view(&app);
    let mut drag = None;
    advance(&mut app, &mut drag, Widget::Shaper, Gesture::Click(v.to_doc(mark.at)), Mods::default());
    assert!(layout(&mut app, ALL).shaper.unwrap().construction, "a press switches to Construction mode");
    advance(&mut app, &mut drag, Widget::Shaper, Gesture::Click(v.to_doc(mark.at)), Mods::default());
    assert!(!layout(&mut app, ALL).shaper.unwrap().construction, "and back");
}

#[test]
fn mirror_axis_tracks_selection_options_and_view_without_editing_art() {
    let (mut app, _) = mirror_app();
    let revision = app.session.active().unwrap().revision;
    let l = layout(&mut app, ALL);
    let (ends, centre) = l.mirror.unwrap();
    // test-lint: allow all-unguarded an axis always has two ends
    assert!(ends.iter().all(|e| e.distance(centre) > 10.0));
    app.view_mut().unwrap().zoom *= 2.0;
    let zoomed = layout(&mut app, ALL).mirror.unwrap();
    assert_ne!(zoomed.1, centre, "the axis follows the view");
    assert!(layout(&mut app, Show { selecting: false, ..ALL }).mirror.is_none(), "not with Edges hidden");
    assert_eq!(app.session.active().unwrap().revision, revision, "showing the axis edits nothing");
    app.run("select.none", json!({})).unwrap();
    let revision = app.session.active().unwrap().revision;
    assert!(layout(&mut app, ALL).mirror.is_none());
    assert_eq!(app.session.active().unwrap().revision, revision, "hiding the axis edits nothing");
}

#[test]
fn mirror_axis_drag_uses_canvas_coordinates_in_a_zoomed_rotated_view() {
    let (mut app, id) = mirror_app();
    app.view_mut().unwrap().zoom = 1.5;
    app.view_mut().unwrap().rotation = 30.0;
    let before = node(&app, id);
    let l = layout(&mut app, ALL);
    let (_, centre) = l.mirror.unwrap();
    let to = centre + Vec2::new(30.0, 10.0);
    drag_through(&mut app, Widget::Mirror, centre, to);
    let v = view(&app);
    let moved = v.to_doc(to) - v.to_doc(centre);
    let st = app.session.active().unwrap();
    let axis = mirror::MirrorAxis::of(&st.doc, &st.selection, 1.0).unwrap();
    let NodeKind::Repeat(old) = &before.kind else { panic!() };
    let RepeatKind::Mirror { center: was, .. } = old.kind else { panic!() };
    assert!((axis.center - was - moved).hypot() < 1e-6, "{:?} vs {moved:?}", axis.center - was);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(node(&app, id), before, "one undo step");
}

#[test]
fn trace_split_divider_drag_in_a_zoomed_rotated_view_is_one_undo_step() {
    let mut app = app();
    let data = vectorcraft_format::base64_encode(&crate::tests_sysclip::blue_png());
    app.run("file.place", json!({"name": "blue.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.run("imageTrace.make", json!({"preset": "Default"})).unwrap();
    app.run("imageTrace.setView", json!({"view": "split"})).unwrap();
    // Zoomed in on the 4 × 2 pixel image, where its bounding-box handles leave the divider room.
    let ends = {
        let st = app.session.active().unwrap();
        vectorcraft_tools::trace_split::TraceDivider::of(&st.doc, &st.selection, 1.0).unwrap().ends
    };
    let v = app.view_mut().unwrap();
    (v.zoom, v.rotation, v.center) = (30.0, 30.0, ends[0].midpoint(ends[1]));
    let l = layout(&mut app, ALL);
    let [a, b] = l.trace.unwrap();
    let (from, along) = (a + (b - a) * 0.25, b - a);
    let to = from + Vec2::new(-along.y, along.x).normalized() * 20.0;
    let before = app.session.active().unwrap().doc.clone();
    drag_through(&mut app, Widget::Trace, from, to);
    assert!(!std::sync::Arc::ptr_eq(&before, &app.session.active().unwrap().doc), "the split moved");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(*app.session.active().unwrap().doc, *before, "one undo step puts it back");
}

#[test]
fn grid_repeat_handles_set_rows_and_spacing_in_one_undo_step_each() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})).unwrap();
    let id = app.run("object.repeat.grid", json!({"hSpacing": 10, "vSpacing": 10})).unwrap()["id"].as_u64().unwrap();
    let (rows, ..) = grid_of(&app, id);
    let l = layout(&mut app, ALL);
    let rows_handle = l.grid[0].at;
    let step = 50.0 * view(&app).zoom as f32;
    drag_through(&mut app, Widget::Grid, rows_handle, rows_handle + Vec2::new(0.0, 2.0 * step));
    assert_eq!(grid_of(&app, id).0, rows + 2);
    let l = layout(&mut app, ALL);
    let slider = l.grid.iter().find(|g| g.bar.is_some()).unwrap().at;
    let spacing = grid_of(&app, id).2;
    drag_through(&mut app, Widget::Grid, slider, slider + Vec2::new(6.0, 0.0));
    assert!(grid_of(&app, id).2 > spacing);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!((grid_of(&app, id).0, grid_of(&app, id).2), (rows + 2, spacing), "the spacing was its own step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(grid_of(&app, id).0, rows, "and the rows theirs");
}

/// At Selection & Anchor Display › Size 7 the bounding box's handles are drawn bigger, and the repeat grid's controls
/// leave the whole drawn square of each handle to the handle, its corners included.
#[test]
fn grid_repeat_controls_leave_a_large_handles_whole_square_to_it() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.grid", json!({"hSpacing": 10, "vSpacing": 10})).unwrap();
    app.run("prefs.set", json!({"key": "anchorSize", "value": 7})).unwrap();
    let (v, info) = (view(&app), app.view_info());
    let (handles, half) = app.session.with_tool_context(info, |cx| {
        let points: Vec<Pos2> = select::bbox_handle_points(cx).into_iter().map(|p| v.to_screen(p)).collect();
        (points, (cx.box_handle_side() / 2.0) as f32)
    });
    assert!(!handles.is_empty(), "the selection shows its bounding box");
    let l = layout(&mut app, ALL);
    let holes: Vec<(Pos2, f32)> = l
        .items
        .iter()
        .filter(|i| i.widget == Widget::Grid)
        .filter_map(|i| match &i.hit {
            HitShape::Excluding { holes, .. } => Some(holes.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!holes.is_empty(), "the grid controls leave room for the box's handles");
    for h in &handles {
        let corner = *h + Vec2::splat(half);
        assert!(
            holes.iter().any(|(c, r)| c.distance(*h) < 0.01 && c.distance(corner) <= *r),
            "the drawn corner {corner:?} of the handle at {h:?} is left to the handle"
        );
    }
}

/// A press held past the longest click drags a handle by a movement smaller than the click's slop. On the Shaper widget
/// it stays a click.
#[test]
fn a_slow_small_drag_moves_a_handle_and_clicks_the_shaper_widget() {
    for (widget, clicks) in [(Widget::Radial, false), (Widget::Shaper, true)] {
        let at = Pos2::new(100.0, 100.0);
        let mut layout = Layout::default();
        layout.item(widget, HitShape::circle(at, 20.0), craft::behavior::CursorIcon::Grab.into(), 0);
        let phases = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = phases.clone();
        let mut fixture = craft::ui::testing::Fixture::new(move |ui| {
            let shown = SelectionWidgets::new(layout.clone()).show_at(ui, Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.0)));
            seen.borrow_mut().extend(shown.presses.into_iter().map(|(_, press)| press.phase));
        });
        fixture.drag_slowly_at(at, Vec2::new(2.0, 0.0));
        let phases = phases.borrow();
        assert_eq!(phases.iter().any(PressPhase::is_drag), !clicks, "{widget:?}: {phases:?}");
        assert_eq!(phases.iter().any(PressPhase::is_click), clicks, "{widget:?}: {phases:?}");
    }
}

#[test]
fn radial_repeat_handles_set_instances_and_radius_in_one_undo_step_each() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    let id = app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap()["id"].as_u64().unwrap();
    let l = layout(&mut app, ALL);
    let instances = l.radial.as_ref().unwrap().handles[0].0;
    drag_through(&mut app, Widget::Radial, instances, instances + Vec2::new(0.0, 2.0 * repeat_radial::INSTANCE_STEP as f32));
    assert_eq!(radial_of(&app, id), (8, 60.0));
    let l = layout(&mut app, ALL);
    let (centre, _) = l.radial.as_ref().unwrap().circle.unwrap();
    let radius = l.radial.as_ref().unwrap().handles[1].0;
    let out = (radius - centre).normalized();
    let outward = 20.0 * view(&app).zoom as f32;
    drag_through(&mut app, Widget::Radial, radius, radius + out * outward);
    assert_eq!(radial_of(&app, id), (8, 80.0));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(radial_of(&app, id), (8, 60.0));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(radial_of(&app, id), (6, 60.0));
}

#[test]
fn radial_repeat_center_handle_follows_the_preference_and_moves_the_center_in_one_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    let id = app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap()["id"].as_u64().unwrap();
    let before = radial_center_of(&app, id);
    // Off by default: the instances, radius and splitter handles only, and a press at the center takes no handle.
    let l = layout(&mut app, ALL);
    let (centre, _) = l.radial.as_ref().unwrap().circle.unwrap();
    assert_eq!(l.radial.as_ref().unwrap().handles.len(), 3);
    assert!(!l.radial.as_ref().unwrap().handles.iter().any(|(c, _)| c.distance(centre) < 0.5));
    let n = widgets(&l, Widget::Radial);
    drag_through(&mut app, Widget::Radial, centre, centre + Vec2::new(30.0, 0.0));
    assert_eq!(radial_center_of(&app, id), before, "off: the center does not move");
    app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": true})).unwrap();
    let l = layout(&mut app, ALL);
    let handles = &l.radial.as_ref().unwrap().handles;
    assert_eq!(handles.len(), 4);
    assert!(handles[3].0.distance(centre) < 0.5, "the fourth handle sits at the circle's center");
    assert_eq!(widgets(&l, Widget::Radial), n + 1);
    let zoom = view(&app).zoom;
    drag_through(&mut app, Widget::Radial, centre, centre + Vec2::new(30.0, -15.0));
    let moved = radial_center_of(&app, id);
    assert!((moved.x - before.x - 30.0 / zoom).abs() < 1e-3 && (moved.y - before.y + 15.0 / zoom).abs() < 1e-3, "{before:?} -> {moved:?}");
    assert_eq!(radial_of(&app, id), (6, 60.0), "the instance count and radius stay");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(radial_center_of(&app, id), before, "the move was one step");
}

#[test]
fn escape_cancels_a_radial_repeat_center_drag_without_an_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    let id = app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": true})).unwrap();
    let before = radial_center_of(&app, id);
    let steps = app.session.active().unwrap().history.undo.len();
    let (center, _) = layout(&mut app, ALL).radial.unwrap().circle.unwrap();
    let v = view(&app);
    let mut held = None;
    advance(&mut app, &mut held, Widget::Radial, Gesture::Press(v.to_doc(center)), Mods::default());
    let pointer = v.to_doc(center + Vec2::new(30.0, -15.0));
    advance(&mut app, &mut held, Widget::Radial, Gesture::Move(pointer), Mods::default());
    assert_ne!(radial_center_of(&app, id), before, "the drag previews a new center");
    advance(&mut app, &mut held, Widget::Radial, Gesture::Cancel, Mods::default());
    assert!(held.is_none());
    assert_eq!(radial_center_of(&app, id), before);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
}

#[test]
fn radial_center_handle_accepts_presses_around_the_shown_center_and_keeps_its_part_while_held() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap();
    app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": true})).unwrap();
    // A shown center point on the circle's center: the center handle refuses a new press there.
    app.run("attributes.set", json!({"showCenter": true})).unwrap();
    let (v, info) = (view(&app), app.view_info());
    let free = layout(&mut app, ALL);
    let (centre, _) = free.radial.as_ref().unwrap().circle.unwrap();
    let disc_at = |hit: &HitShape| match hit {
        HitShape::Circle { center, .. } => Some(*center),
        HitShape::Excluding { shape, .. } => match shape.as_ref() {
            HitShape::Circle { center, .. } => Some(*center),
            _ => None,
        },
        _ => None,
    };
    let on_centre = |centre: Pos2| move |i: &&Item| i.widget == Widget::Radial && disc_at(&i.hit).is_some_and(|c| c.distance(centre) < 0.5);
    let center_handle = free.items.iter().find(on_centre(centre)).expect("the center handle has a part");
    let HitShape::Excluding { shape, holes, .. } = &center_handle.hit else {
        panic!("the center handle leaves holes for competing controls");
    };
    let beside_center = centre + Vec2::new(5.0, 0.0);
    assert!(shape.hit(beside_center), "the offset press is within the center handle's disc");
    assert!(holes.iter().all(|(c, r)| c.distance(beside_center) > *r), "the offset press is outside every hole");
    let (drag, held) = app.session.with_tool_context(info, |cx| {
        let (_, shown_center) = select::shown_centers(cx)[0];
        let shown_center = v.to_screen(shown_center);
        assert!(holes.iter().any(|(c, r)| c.distance(shown_center) < 0.01 && c.distance(centre) <= *r));
        assert!(!center_handle.hit.hit(centre), "a press at the midpoint goes to the shown center point");
        assert!(repeat_radial::RadialDrag::hit(cx, v.to_doc(shown_center), Mods::default()).is_none());
        let drag = repeat_radial::RadialDrag::hit(cx, v.to_doc(beside_center), Mods::default());
        assert!(drag.is_some(), "the press takes the center handle");
        let held = Layout::of(cx, &v, ALL, None, drag.as_ref());
        (drag, held)
    });
    // Every available control stays declared under its own key while a drag holds one.
    assert_eq!(widgets(&held, Widget::Radial), held.radial.as_ref().unwrap().handles.len());
    assert_eq!(widgets(&held, Widget::Radial), widgets(&free, Widget::Radial));
    assert_eq!(held.items.iter().filter(on_centre(centre)).count(), 1, "the held center handle keeps its part until the release");
    // Zoomed far out, a control on a bounding-box handle refuses a new press, but stays a part while a drag holds one.
    app.view_mut().unwrap().zoom = 0.02;
    let (v, info) = (view(&app), app.view_info());
    let free = layout(&mut app, ALL);
    assert!(widgets(&free, Widget::Radial) < free.radial.as_ref().unwrap().handles.len(), "a control refuses a new press");
    let held = app.session.with_tool_context(info, |cx| Layout::of(cx, &v, ALL, None, drag.as_ref()));
    assert_eq!(widgets(&held, Widget::Radial), held.radial.as_ref().unwrap().handles.len());
    let (centre, _) = free.radial.as_ref().unwrap().circle.unwrap();
    let free_center = free.items.iter().find(on_centre(centre)).expect("the free center handle has a part");
    let held_center = held.items.iter().find(on_centre(centre)).expect("the held center handle has a part");
    assert_eq!(free_center.index, held_center.index, "the center handle keeps its key until release");
}

/// The drag a press on handle `n` of the selected radial repeat begins.
fn radial_press(app: &mut VectorcraftApp, n: usize) -> repeat_radial::RadialDrag {
    let at = layout(app, ALL).radial.unwrap().handles[n].0;
    let (v, info) = (view(app), app.view_info());
    app.session.with_tool_context(info, |cx| repeat_radial::RadialDrag::hit(cx, v.to_doc(at), Mods::default())).expect("the press takes the handle")
}

#[test]
fn radial_center_stays_as_the_press_found_it_when_the_preference_changes_during_a_drag() {
    let is_center = |item: &Item| item.widget == Widget::Radial && item.index == radial_index(repeat_radial::RadialPart::Center);
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap();
    for shown in [true, false] {
        for n in 0..if shown { 4 } else { 3 } {
            app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": shown})).unwrap();
            let drag = radial_press(&mut app, n);
            app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": !shown})).unwrap();
            let (v, info) = (view(&app), app.view_info());
            let held = app.session.with_tool_context(info, |cx| Layout::of(cx, &v, ALL, None, Some(&drag)));
            assert_eq!(held.items.iter().any(is_center), shown, "handle {n} held, center shown at the press: {shown}");
            assert_eq!(held.radial.as_ref().unwrap().handles.len(), if shown { 4 } else { 3 }, "handle {n}");
            // The release lets the preference decide again.
            assert_eq!(layout(&mut app, ALL).items.iter().any(is_center), !shown);
        }
    }
}

#[test]
fn radial_center_keeps_its_key_at_zero_radius_during_a_radius_drag() {
    use repeat_radial::RadialPart;

    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap();
    app.run("prefs.set", json!({"key": "radialRepeatCenterHandle", "value": true})).unwrap();
    let drag = radial_press(&mut app, 1);
    app.run("object.repeat.options", json!({"radius": 0})).unwrap();

    let (v, info) = (view(&app), app.view_info());
    let (held, free) = app.session.with_tool_context(info, |cx| (Layout::of(cx, &v, ALL, None, Some(&drag)), Layout::of(cx, &v, ALL, None, None)));
    let is_center = |item: &Item| item.widget == Widget::Radial && item.index == radial_index(RadialPart::Center);
    assert!(held.items.iter().any(is_center));
    assert!(!free.items.iter().any(is_center));
}

#[test]
fn radial_repeat_splitter_hides_instances_in_one_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    let id = app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap()["id"].as_u64().unwrap();
    let l = layout(&mut app, ALL);
    let m = l.radial.unwrap();
    let (centre, _) = m.circle.unwrap();
    let splitter = m.handles[2].0;
    let (v, mut drag) = (view(&app), None);
    advance(&mut app, &mut drag, Widget::Radial, Gesture::Press(v.to_doc(splitter)), Mods::default());
    // Back round the circle in 30 degree moves: past two of the six instances.
    let from = splitter - centre;
    let mut last = v.to_doc(splitter);
    for k in 1..=4 {
        let a = (-30.0_f32 * k as f32).to_radians();
        let turned = Vec2::new(from.x * a.cos() - from.y * a.sin(), from.x * a.sin() + from.y * a.cos());
        last = v.to_doc(centre + turned);
        advance(&mut app, &mut drag, Widget::Radial, Gesture::Move(last), Mods::default());
    }
    advance(&mut app, &mut drag, Widget::Radial, Gesture::Release(last), Mods::default());
    assert_eq!(radial_of(&app, id).0, 4);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(radial_of(&app, id).0, 6, "the split was one step");
}

#[test]
fn the_edited_symbols_nine_slice_guides_are_drawn_and_dragged_on_the_canvas() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("symbol.new", json!({"name": "Box", "nineSlice": true})).unwrap();
    app.run("symbol.edit", json!({})).unwrap();
    app.select_tool("directSelection");
    let l = layout(&mut app, Show { nine: true, selecting: false, shaper: false, trace: false });
    assert_eq!(l.nine.len(), 4, "the guides show with any tool");
    let lines = |app: &VectorcraftApp| app.session.active().unwrap().doc.edited_nine_slice().unwrap().lines();
    let left = lines(&app)[0].1;
    let from = l.nine[0][0] + (l.nine[0][1] - l.nine[0][0]) * 0.5;
    let v = view(&app);
    drag_through(&mut app, Widget::Nine, from, from - Vec2::new(20.0 * v.zoom as f32, 0.0));
    let moved = lines(&app)[0].1;
    assert!((moved.x - (left.x - 20.0)).abs() < 1e-3, "{left:?} to {moved:?}");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(lines(&app)[0].1, left);
}

#[test]
fn a_press_cancel_mid_drag_gives_one_cancel_and_no_undo_step() {
    let (mut app, id) = mirror_app();
    let before = node(&app, id);
    let l = layout(&mut app, ALL);
    let (_, centre) = l.mirror.unwrap();
    let v = view(&app);
    let mut drag = None;
    let mut steps = vec![];
    let to = v.to_doc(centre + Vec2::new(40.0, 0.0));
    for g in [Gesture::Press(v.to_doc(centre)), Gesture::Move(to), Gesture::Cancel, Gesture::Release(to)] {
        let actions = plan(&mut app, &mut drag, Widget::Mirror, g, Mods::default());
        steps.push(actions.clone());
        app.session.apply_actions(actions).unwrap();
    }
    assert_eq!(steps[2], vec![Action::Cancel]);
    assert!(steps[3].is_empty(), "the release after a cancel does nothing");
    assert!(drag.is_none());
    assert_eq!(node(&app, id), before);
}

#[test]
fn a_mirror_axis_drag_reads_its_release_and_a_tool_switch_cancels_it() {
    let (mut app, _) = mirror_app();
    let (_, centre) = layout(&mut app, ALL).mirror.unwrap();
    check_release_away(&mut app, Widget::Mirror, centre, centre + Vec2::new(20.0, 0.0), centre + Vec2::new(40.0, 0.0));
    check_tool_switch_cancels(&mut app, Widget::Mirror, centre, centre + Vec2::new(20.0, 0.0));
}

#[test]
fn a_grid_repeat_handle_drag_reads_its_release_and_a_tool_switch_cancels_it() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.grid", json!({"hSpacing": 10, "vSpacing": 10})).unwrap();
    let rows_handle = layout(&mut app, ALL).grid[0].at;
    let step = 50.0 * view(&app).zoom as f32;
    let (q, r) = (rows_handle + Vec2::new(0.0, 2.0 * step), rows_handle + Vec2::new(0.0, 4.0 * step));
    check_release_away(&mut app, Widget::Grid, rows_handle, q, r);
    check_tool_switch_cancels(&mut app, Widget::Grid, rows_handle, q);
}

#[test]
fn a_radial_repeat_handle_drag_reads_its_release_and_a_tool_switch_cancels_it() {
    let mut app = app_with_radial();
    let instances = layout(&mut app, ALL).radial.unwrap().handles[0].0;
    let step = repeat_radial::INSTANCE_STEP as f32;
    let (q, r) = (instances + Vec2::new(0.0, 2.0 * step), instances + Vec2::new(0.0, 4.0 * step));
    check_release_away(&mut app, Widget::Radial, instances, q, r);
    check_tool_switch_cancels(&mut app, Widget::Radial, instances, q);
}

/// The guides are the canvas's, not the Selection tool's: they stay with any tool, and so does their drag.
#[test]
fn a_nine_slice_guide_drag_reads_its_release() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("symbol.new", json!({"name": "Box", "nineSlice": true})).unwrap();
    app.run("symbol.edit", json!({})).unwrap();
    let l = layout(&mut app, ALL);
    let from = l.nine[0][0] + (l.nine[0][1] - l.nine[0][0]) * 0.5;
    let unit = view(&app).zoom as f32;
    check_release_away(&mut app, Widget::Nine, from, from - Vec2::new(10.0 * unit, 0.0), from - Vec2::new(20.0 * unit, 0.0));
}

#[test]
fn no_part_is_declared_where_a_widget_is_hidden() {
    let (mut app, _) = mirror_app();
    assert!(widgets(&layout(&mut app, ALL), Widget::Mirror) > 0);
    assert_eq!(widgets(&layout(&mut app, Show { selecting: false, ..ALL }), Widget::Mirror), 0, "Edges hidden");
    app.ui.view.bounding_box = false;
    assert_eq!(widgets(&layout(&mut app, ALL), Widget::Mirror), 0, "Bounding Box hidden");
    let mut other = app_with_radial();
    let l = layout(&mut other, ALL);
    assert_eq!((widgets(&l, Widget::Mirror), widgets(&l, Widget::Grid)), (0, 0), "another repeat kind");
    assert!(widgets(&l, Widget::Radial) > 0);
}

fn app_with_radial() -> VectorcraftApp {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 180, "y": 40, "width": 40, "height": 40})).unwrap();
    app.run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap();
    app
}

/// The widgets only the Selection tool presses (a Shaper Group's mode widget, a mirror repeat's axis, a grid or radial
/// repeat's handles) hide while Cmd lends Direct Selection, and come back when the key is let go.
#[test]
fn selection_tool_widgets_hide_while_cmd_lends_direct_selection() {
    let count = |app: &mut VectorcraftApp, held: egui::Modifiers, widget: Widget| {
        let tool = app.session.hover_tool_id(&crate::canvas::mods(held, false));
        let visible = shown(app, tool);
        widgets(&layout(app, visible), widget)
    };
    // Each widget that does not show, hide or come back as it should.
    let mut wrong = vec![];
    let mut check = |app: &mut VectorcraftApp, widget: Widget| {
        app.select_tool("selection");
        let plain = count(app, egui::Modifiers::NONE, widget);
        let cmd = count(app, egui::Modifiers::COMMAND, widget);
        let back = count(app, egui::Modifiers::NONE, widget);
        if plain == 0 || cmd != 0 || back != plain {
            wrong.push(format!("{widget:?}: {plain} shown, {cmd} with Cmd held, {back} after"));
        }
    };
    let mut shaper = app();
    for x in [0, 50] {
        shaper.run("shape.rectangle", json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
    }
    shaper.run("shaper.scribble", json!({"points": [[25, 20], [75, 35], [30, 50], [125, 65]]})).unwrap();
    check(&mut shaper, Widget::Shaper);
    check(&mut mirror_app().0, Widget::Mirror);
    let mut grid = app();
    grid.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})).unwrap();
    grid.run("object.repeat.grid", json!({"hSpacing": 10, "vSpacing": 10})).unwrap();
    check(&mut grid, Widget::Grid);
    check(&mut app_with_radial(), Widget::Radial);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// With Direct Selection, Cmd held lends the Selection tool, and its widgets show.
#[test]
fn cmd_held_with_direct_selection_shows_the_selection_tools_widgets() {
    let (mut app, _) = mirror_app();
    app.select_tool("directSelection");
    let tool = |app: &VectorcraftApp, held| app.session.hover_tool_id(&crate::canvas::mods(held, false));
    let own = shown(&app, tool(&app, egui::Modifiers::NONE));
    assert_eq!(widgets(&layout(&mut app, own), Widget::Mirror), 0, "Direct Selection's own");
    let lent = tool(&app, egui::Modifiers::COMMAND);
    assert_eq!(lent, "selection");
    let visible = shown(&app, lent);
    assert!(widgets(&layout(&mut app, visible), Widget::Mirror) > 0, "the Selection tool's, lent by Cmd");
}

#[test]
fn escape_cancels_a_repeater_handle_preview_without_an_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.repeater.make", json!({})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let steps = app.session.active().unwrap().history.undo.len();
    let info = app.view_info();
    let at = app.session.with_tool_context(info, |cx| repeater::RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
    let mut held = None;
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Press(at), Mods::default());
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(at + DocVec::new(5.0, 0.0)), Mods::default());
    assert_ne!(app.session.active().unwrap().doc, before, "the drag applied a preview");
    // The press arena sends Cancel for Escape.
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Cancel, Mods::default());
    assert!(held.is_none());
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
}

#[test]
fn shift_on_the_repeater_spacing_handle_changes_both_spacings_in_one_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.repeater.make", json!({"extentW": 10, "extentH": 10, "spaceX": 10, "spaceY": 4})).unwrap();
    let steps = app.session.active().unwrap().history.undo.len();
    let info = app.view_info();
    let at = app.session.with_tool_context(info, |cx| repeater::RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
    let shift = Mods { shift: true, ..Mods::default() };
    let spacings = |app: &mut VectorcraftApp| {
        let info = app.session.execute("object.repeater.info", &json!({})).unwrap();
        [info["repeaters"][0]["spaceX"].clone(), info["repeaters"][0]["spaceY"].clone()]
    };
    let mut held = None;
    let to = at + DocVec::new(5.0, 0.0);
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Press(at), Mods::default());
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(to), Mods::default());
    assert_eq!(spacings(&mut app), [json!(20.0), json!(4.0)]);
    // Shift goes down with the pointer still: the next pass of the held drag reads it.
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(to), shift);
    assert_eq!(spacings(&mut app), [json!(20.0), json!(14.0)]);
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Release(to), shift);
    assert!(held.is_none());
    assert_eq!(spacings(&mut app), [json!(20.0), json!(14.0)]);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(spacings(&mut app), [json!(10.0), json!(4.0)]);
}

#[test]
fn a_repeater_spacing_release_uses_the_shift_state_of_the_release() {
    let none = Mods::default();
    let shift = Mods { shift: true, ..none };
    for (moved, released, space_y) in [(none, shift, 14.0), (shift, none, 4.0)] {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({"extentW": 10, "extentH": 10, "spaceX": 10, "spaceY": 4})).unwrap();
        let info = app.view_info();
        let at = app.session.with_tool_context(info, |cx| repeater::RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
        let to = at + DocVec::new(5.0, 0.0);
        let mut held = None;
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Press(at), none);
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(to), moved);
        // Shift changes in the pass of the release, where the pointer already was.
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Release(to), released);
        let info = app.session.execute("object.repeater.info", &json!({})).unwrap();
        assert_eq!(info["repeaters"][0]["spaceX"], json!(20.0));
        assert_eq!(info["repeaters"][0]["spaceY"], json!(space_y), "moved {moved:?}, released {released:?}");
    }
}

#[test]
fn repeater_review_repeater_widgets_survive_overlapping_box_handles() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x":0,"y":0,"width":5,"height":5})).unwrap();
    app.run("shape.rectangle", json!({"x":20,"y":0,"width":1,"height":1})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.repeater.make", json!({"extentW":1,"extentH":1,"spaceX":39,"spaceY":39})).unwrap();
    let info = app.view_info();
    let at = app.session.with_tool_context(info, |cx| repeater::RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
    let mut held = None;
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Press(at), Mods::default());
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(craft_geom::Point::new(3.0, 3.0)), Mods::default());
    let shown = shown(&app, "selection");
    let rebuilt = layout(&mut app, shown);
    end_hidden(&mut app, &mut held, &rebuilt);
    assert!(held.is_some());
    advance(&mut app, &mut held, Widget::Repeater, Gesture::Release(craft_geom::Point::new(3.0, 3.0)), Mods::default());
    assert_eq!(app.session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0]["spaceX"], json!(0.0));
}

#[test]
fn review_shift_handles_keep_their_grab_offset_during_preview() {
    for (index, delta) in [(1, DocVec::new(4.0, 0.0)), (2, DocVec::new(0.0, 4.0))] {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({"extentW":20,"extentH":20,"spaceX":0,"spaceY":0,"shiftX":100,"shiftY":100})).unwrap();
        let info = app.view_info();
        let at = app.session.with_tool_context(info, |cx| repeater::RepeaterHandles::of(cx.doc, cx.selection).unwrap().parts()[index].1);
        let mut held = None;
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Press(at), Mods::default());
        let pointer = at + delta;
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Move(pointer), Mods::default());
        let Some(Held { drag: Drag::Repeater(drag), .. }) = held.as_ref() else { panic!("shift drag") };
        assert!(drag.adjusting());
        let view = view(&app);
        let visible = shown(&app, "selection");
        let layout = app.session.with_tool_context(info, |cx| Layout::of(cx, &view, visible, Some(drag), None));
        let drawn = layout.grid[index].at;
        assert!(drawn.distance(view.to_screen(pointer)) < 0.1, "{drawn:?} should be under the pointer");
        advance(&mut app, &mut held, Widget::Repeater, Gesture::Cancel, Mods::default());
        assert!(held.is_none());
    }
}

#[test]
fn a_selected_smart_connector_shows_its_own_handles_in_place_of_the_box_and_a_handle_drag_is_one_undo_step() {
    let mut app = app();
    let left = app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap()["id"].clone();
    let right = app.run("shape.rectangle", json!({"x": 260, "y": 160, "width": 60, "height": 60})).unwrap()["id"].clone();
    let ends = json!({"start": {"object": left, "port": "auto"}, "end": {"object": right, "port": "auto"}, "route": "elbow"});
    let id = app.run("connector.create", ends).unwrap()["id"].clone();
    assert!(crate::canvas::widgets::bounding_box(&mut app, "selection").is_none(), "a connector has no box to scale or turn");
    let connectors = |app: &mut VectorcraftApp, drag: Option<&connector_edit::ConnectorDrag>| {
        let (view, info) = (view(app), app.view_info());
        app.session.with_tool_context(info, |cx| {
            let mut layout = Layout::default();
            layout.connectors(cx, &view, drag, false);
            layout
        })
    };
    let shown = connectors(&mut app, None);
    let marks = shown.connector.clone().unwrap();
    assert_eq!((marks.ends.len(), marks.waypoints.len()), (2, 0));
    assert!(!marks.middles.is_empty(), "each leg long enough has a handle in its middle");
    assert!(widgets(&shown, Widget::Connector) >= 3, "the ends, the middles and the line take a press");

    // Dragging the middle of the leg on the start moves it across its length, which leaves a lead out of the start
    // and so more legs; the press keeps its part while the route changes under it.
    let (v, from) = (view(&app), marks.middles[0]);
    let mut held = None;
    advance(&mut app, &mut held, Widget::Connector, Gesture::Press(v.to_doc(from)), Mods::default());
    advance(&mut app, &mut held, Widget::Connector, Gesture::Move(v.to_doc(from + Vec2::new(0.0, 30.0))), Mods::default());
    let Some(Held { drag: Drag::Connector(drag), .. }) = held.as_ref() else { panic!("the middle takes the press") };
    let during = connectors(&mut app, Some(drag));
    assert_eq!(during.items.iter().map(|item| item.index).collect::<Vec<_>>(), [drag.key()], "only the held part is declared");
    advance(&mut app, &mut held, Widget::Connector, Gesture::Release(v.to_doc(from + Vec2::new(0.0, 40.0))), Mods::default());
    let waypoints = |app: &mut VectorcraftApp| app.run("connector.get", json!({"id": id})).unwrap()["waypoints"].as_array().unwrap().len();
    assert!(waypoints(&mut app) > 0, "the moved leg is kept as waypoints");
    let after = connectors(&mut app, None).connector.unwrap();
    assert!(after.waypoints.is_empty() && after.middles.len() >= marks.middles.len(), "an elbow shows its legs' middles, not its waypoints");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(waypoints(&mut app), 0, "one undo takes the whole drag back");

    // With another object selected too, the ordinary box is back.
    app.run("select.set", json!({"ids": [id, left]})).unwrap();
    assert!(connectors(&mut app, None).connector.is_none());
    assert!(crate::canvas::widgets::bounding_box(&mut app, "selection").is_some());
}

/// The connector handles alone over the canvas view, with the keys run as the canvas runs them.
fn connector_handles(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let (view, info) = (view(app), app.view_info());
    let own_tool = app.session.tool_id() == vectorcraft_tools::connector::ID;
    let layout = app.session.with_tool_context(info, |cx| {
        let mut layout = Layout::default();
        layout.connectors(cx, &view, None, own_tool);
        layout
    });
    let mut widgets = SelectionWidgets::new(layout);
    widgets.refocus = app.ui.connector_refocus.take();
    let out = widgets.show_at(ui, view.rect);
    for (index, key) in out.keys {
        handle_key(app, &view, index, key);
    }
}

/// With the Smart Connector tool a plain press on an attached end is the tool's, but the end is still a focus stop
/// that the arrow keys move.
#[test]
fn an_attached_end_keeps_the_keyboard_with_the_connector_tool() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};
    let mut app = app();
    let left = app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap()["id"].clone();
    let right = app.run("shape.rectangle", json!({"x": 260, "y": 160, "width": 60, "height": 60})).unwrap()["id"].clone();
    let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "straight"});
    let id = app.run("connector.create", ends).unwrap()["id"].clone();
    app.run("tool.select", json!({"tool": vectorcraft_tools::connector::ID})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, connector_handles);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": id})).unwrap();
    panel.focus("Smart Connector End");
    assert!(panel.focused("Smart Connector End"), "{:?}", panel.read_out());
    assert!(!info(&panel)["end"].is_null());
    panel.key(Key::ArrowLeft, Modifiers::SHIFT);
    assert!(info(&panel)["end"].is_null(), "the arrow key moves the end off its port: {}", info(&panel));
}

/// The entry of an end handle says whether the end is attached, before any key has moved it.
#[test]
fn an_end_handle_says_whether_its_end_is_attached() {
    use crate::tests::panel_harness::Panel;
    let mut app = app();
    let left = app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap()["id"].clone();
    let ends = json!({"start": {"object": left, "port": "right"}, "end": [300, 200], "route": "straight"});
    let id = app.run("connector.create", ends).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, connector_handles);
    panel.frame();
    let (start, end) = (panel.description("Smart Connector Start"), panel.description("Smart Connector End"));
    assert!(start.is_some() && end.is_some(), "{start:?} {end:?}");
    assert_ne!(start, end, "the attached start and the free end read differently");
    panel.app().run("connector.set", json!({"id": id, "start": [120, 300]})).unwrap();
    panel.frame();
    assert_eq!(panel.description("Smart Connector Start"), end, "the start is free now");
}

/// A double click on the middle of a connector that is not selected is one on the connector: it gets its label and
/// keeps its route, though the first click put a dot under the second. On a connector that is selected already, the
/// double click on the dot gives the next route.
#[test]
fn a_double_click_on_the_middle_changes_the_route_only_of_a_connector_that_was_selected() {
    use crate::tests::panel_harness::Panel;
    let mut unselected = app();
    let id = unselected.run("connector.create", json!({"start": [60, 80], "end": [260, 80], "route": "straight"})).unwrap()["id"].clone();
    unselected.run("select.set", json!({"ids": []})).unwrap();
    unselected.select_tool("selection");
    let mut panel = Panel::new(unselected, crate::canvas::show);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": id})).unwrap();
    let middle = panel.app().canvas_view().unwrap().to_screen(Point::new(160.0, 80.0));

    panel.double_click_at(middle);
    assert_eq!(info(&panel)["route"], "straight", "the route stays");
    assert!(!info(&panel)["label"].is_null(), "the connector has its label: {}", info(&panel));

    // A connector that is selected, in a canvas of its own: these two clicks are not counted on from the two before.
    let mut selected = app();
    let id = selected.run("connector.create", json!({"start": [60, 80], "end": [260, 80], "route": "straight"})).unwrap()["id"].clone();
    selected.run("connector.set", json!({"id": id, "waypoints": [[160, 140]]})).unwrap();
    selected.run("select.set", json!({"ids": [id]})).unwrap();
    selected.select_tool("selection");
    let mut panel = Panel::new(selected, crate::canvas::show);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": id})).unwrap();
    let dot = panel.app().canvas_view().unwrap().to_screen(Point::new(110.0, 110.0));
    panel.frame();
    panel.double_click_at(dot);
    assert_ne!(info(&panel)["route"], "straight", "the double click on a dot of a selected connector gives the next route");
}

/// Each handle of a selected connector is a focus stop. On the focused handle the arrow keys move a waypoint and an
/// end, Delete removes a waypoint, Enter makes a waypoint of a plus sign, and Tab goes on to the next handle.
#[test]
fn the_keys_move_the_focused_handle_of_a_connector_and_the_line_takes_the_next_route() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};
    let mut app = app();
    let left = app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap()["id"].clone();
    let right = app.run("shape.rectangle", json!({"x": 260, "y": 160, "width": 60, "height": 60})).unwrap()["id"].clone();
    let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "straight"});
    let id = app.run("connector.create", ends).unwrap()["id"].clone();
    let node_id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    app.run("connector.set", json!({"id": id, "waypoints": [[180.0, 30.0]]})).unwrap();
    let mut panel = Panel::new(app, connector_handles);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": id})).unwrap();
    let waypoints = |panel: &Panel| info(panel)["waypoints"].as_array().unwrap().clone();
    let undo = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();

    panel.focus("Smart Connector Waypoint 1");
    assert!(panel.focused("Smart Connector Waypoint 1"));
    let (before, steps) = (waypoints(&panel)[0].clone(), undo(&panel));
    panel.key(Key::ArrowRight, Modifiers::NONE);
    let moved = waypoints(&panel)[0].clone();
    assert!(moved[0].as_f64() > before[0].as_f64() && moved[1] == before[1], "the arrow moves the waypoint: {before} to {moved}");
    assert_eq!(undo(&panel), steps + 1, "as one undo step");
    assert!(panel.focused("Smart Connector Waypoint 1"), "the keyboard stays on it");

    panel.key(Key::Delete, Modifiers::NONE);
    assert!(waypoints(&panel).is_empty(), "Delete removes the waypoint, not the connector");
    panel.frame();
    assert!(panel.focused("Add Smart Connector Waypoint 1"), "the plus sign in its place has the keyboard: {:?}", panel.read_out());
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(waypoints(&panel).len(), 1, "Enter makes a waypoint of the plus sign");
    panel.frame();
    assert!(panel.focused("Smart Connector Waypoint 1"), "{:?}", panel.read_out());

    // An end lets go of its port as it moves away from it, and the status bar says so.
    panel.focus("Smart Connector End");
    assert!(!info(&panel)["end"].is_null());
    panel.key(Key::ArrowLeft, Modifiers::SHIFT);
    assert!(info(&panel)["end"].is_null(), "{}", info(&panel));
    assert_eq!(panel.app().ui.status, "Smart Connector end free.", "the status bar, a live region, says it");
    // Back toward the port, within reach of it: attached again.
    panel.key(Key::ArrowRight, Modifiers::SHIFT);
    assert!(!info(&panel)["end"].is_null(), "{}", info(&panel));
    assert_eq!(panel.app().ui.status, "Smart Connector end attached.");
    // Delete on an end is Delete on the canvas: the selected connector goes.
    panel.key(Key::Tab, Modifiers::SHIFT);
    assert!(!panel.focused("Smart Connector End"), "Shift+Tab goes to the handle before");
    let (route, kept) = (info(&panel)["route"].clone(), waypoints(&panel).len());
    next_route(&mut panel.app(), node_id);
    assert_ne!(info(&panel)["route"], route);
    assert_eq!(waypoints(&panel).len(), kept, "the next route keeps the waypoints");
}
