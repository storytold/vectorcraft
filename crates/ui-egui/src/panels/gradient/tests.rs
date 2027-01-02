use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, Pos2, pos2, vec2};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;

include!("../../tests/support/panels/gradient/tests.rs");

/// Two selected rectangles with ramps of their own, stop 1 selected: the first has [`four_stops`] and the second a red
/// stop, a faded green one at 20 percent, a yellow one at 50 percent and a blue one.
fn two_ramps() -> (VectorcraftApp, [NodeId; 2]) {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    let first = app.session.active().unwrap().selection.objects[0];
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let second = app.session.active().unwrap().selection.objects[0];
    let stops = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.2, "color": "#00ff00", "opacity": 0.75},
        {"offset": 0.5, "color": "#ffff00"},
        {"offset": 1, "color": "#0000ff"},
    ]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("select.set", json!({"ids": [first.0, second.0]})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    (app, [first, second])
}

/// The stops of the gradient fills of `ids`.
fn ramps_of(app: &VectorcraftApp, ids: [NodeId; 2]) -> [Vec<GradientStop>; 2] {
    let doc = &app.session.doc().unwrap().doc;
    ids.map(|id| match doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.gradient.stops.clone(),
        other => panic!("expected a gradient fill, got {other:?}"),
    })
}

/// The Color panel's target with [`two_ramps`] selected: the stop shown as selected. The ramps differ, so the Fill proxy
/// shows "?".
fn shown_stop_target(app: &VectorcraftApp) -> crate::panels::color::Target {
    use crate::panels::color::{Target as ColorTarget, target_now};
    assert!(crate::panels::mixed_paints_now(app).0, "the two ramps differ");
    let index = app.session.shown_stop().expect("a stop is selected");
    let target = target_now(app);
    assert!(matches!(target, ColorTarget::Stop { index: at, .. } if at == index), "the Color panel edits the selected stop");
    target
}

/// `ramps` with stop 1 of each put at `offset`, after its other stops before that offset.
fn with_moved_stops(mut ramps: [Vec<GradientStop>; 2], offset: f32) -> [Vec<GradientStop>; 2] {
    for stops in &mut ramps {
        let stop = stops.remove(1);
        let to = stops.iter().filter(|s| s.offset < offset).count();
        stops.insert(to, GradientStop { offset, ..stop });
    }
    ramps
}

/// Where [`two_moved_ramps`] puts the selected stop.
const MOVED_TO: f32 = 0.55;

/// [`two_ramps`] after an edit that moves their selected stop to [`MOVED_TO`]. It passes a neighbor in the second ramp
/// only, so the stops moved together have the indices 1 and 2.
fn two_moved_ramps() -> (VectorcraftApp, [NodeId; 2]) {
    let (mut app, ids) = two_ramps();
    let moved = with_moved_stops(ramps_of(&app, ids), MOVED_TO);
    edit_stop(&mut app, 1, json!({"offset": MOVED_TO}), true, Some(1), Live::Released).unwrap();
    assert_eq!(ramps_of(&app, ids), moved);
    assert_eq!(moved.map(|ramp| moved_stop(&ramp)), [1, 2]);
    (app, ids)
}

/// The index of the stop at [`MOVED_TO`].
fn moved_stop(ramp: &[GradientStop]) -> usize {
    ramp.iter().position(|stop| stop.offset == MOVED_TO).expect("the ramp has the moved stop")
}

/// While a plug-in run holds the documents, the panel's edits of a freeform point, of the gradient's type and of a paint
/// that is not a gradient yet are refused, and the refusal shows in the status line.
#[test]
fn a_panel_edit_refused_while_a_run_holds_the_documents_shows_its_error() {
    // Runs `run` with a rectangle of each of `fills` selected.
    let refused = |what: &str, fills: &[&Value], run: &dyn Fn(&mut VectorcraftApp)| {
        let mut app = crate::tests::plugin_runs::held_by_a_run(|app| {
            for fill in fills {
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
                app.run("paint.setFill", (*fill).clone()).unwrap();
            }
            app.run("select.all", json!({})).unwrap();
        });
        let doc = app.session.active().unwrap().doc.clone();
        app.status("");
        run(&mut app);
        assert_eq!(app.ui.status, vectorcraft_engine::EngineError::PluginBusy.to_string(), "{what}: the refusal shows");
        assert_eq!(app.session.active().unwrap().doc, doc, "{what}: the document stays");
    };
    let freeform = json!({"gradient": {"kind": "freeform"}});
    for phase in [Live::Dragging, Live::Released] {
        refused(&format!("{phase:?} opacity"), &[&freeform], &|app| {
            set_point(app, json!({"index": 0, "opacity": 0.4, "stroke": false}), phase);
            let sets = app.ui.status_sets;
            set_point(app, json!({"index": 0, "opacity": 0.5, "stroke": false}), phase);
            assert_eq!(app.ui.status_sets, sets, "the same refusal again does not write the status line");
        });
    }
    refused("point removal", &[&freeform], &|app| edit_point(app, "paint.freeform.deletePoint", json!({"index": 0})));
    refused("type", &[&json!({"gradient": {}})], &|app| edit(app, json!({"kind": "radial"}), Live::Released));
    let (blue, red) = (json!({"color": "#336699"}), json!({"color": "#993333"}));
    refused("solid fill", &[&blue], &apply_fill_draft);
    refused("mixed fills", &[&blue, &red], &|app| {
        assert!(matches!(fill_draft(app), Some(FillDraft::Mixed)));
        apply_fill_draft(app);
    });
}

/// The ramp shown for a selection of different fills is the last gradient without its placement, aspect ratio included.
#[test]
fn the_ramp_of_mixed_fills_has_no_aspect_ratio() {
    let mut app = app(json!({"color": "#336699"}));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#993333"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut last = GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Conic, ..Default::default() });
    last.pin(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    last.geom.as_mut().unwrap().aspect = -0.5;
    last.shape = last.own_shape();
    last.geom = None;
    app.session.last_gradient = last;
    let ramp = fill_draft(&app).expect("different fills").ramp(&app);
    assert_eq!((ramp.gradient.kind, ramp.shape), (GradientKind::Conic, None));
}

#[test]
fn text_range_fill_drafts_use_only_selected_characters() {
    for (start, end) in [(0, 2), (2, 4), (1, 3)] {
        let mut app = app(json!({"gradient": {"stops": [
            {"offset": 0, "color": "#ad173d"}, {"offset": 1, "color": "#0048bd"}
        ]}}));
        app.session.select_tool("type", Default::default()).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "ABCD"})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "fill": "#20965f"})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 2, "end": 4, "fill": "#0048bd"})).unwrap();
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": start, "end": end}));
        let mixed = start == 1;
        assert_eq!(matches!(fill_draft(&app), Some(FillDraft::Mixed)), mixed);
        let expected = if mixed {
            app.session.last_gradient.gradient.stops[0].color
        } else if start == 0 {
            Color::rgb8(32, 150, 95)
        } else {
            Color::rgb8(0, 72, 189)
        };
        let before = app.session.doc().unwrap().doc.clone();
        let mut rig = Rig::new(app);
        rig.click("Gradient Fill");
        let mut app = rig.app();
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        let paints: Vec<_> = text.runs.iter().flat_map(|run| run.text.chars().map(|_| run.style.fill.clone())).collect();
        for (index, paint) in paints.iter().enumerate() {
            if (start..end).contains(&index) {
                assert!(matches!(paint, Paint::Gradient(g) if g.gradient.stops[0].color == expected), "selected character {index}");
            } else {
                let original = if index < 2 { Color::rgb8(32, 150, 95) } else { Color::rgb8(0, 72, 189) };
                assert_eq!(*paint, Paint::solid(original), "unselected character {index}");
            }
        }
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
    }
}

#[test]
fn gradient_only_selected_characters_keep_the_existing_edit_path() {
    for start in [0, 2] {
        let mut app = app(json!({"gradient": {}}));
        let ramp = current(&app).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "ABCD"})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "fill": "#20965f"})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 2, "end": 4, "fill": "#0048bd"})).unwrap();
        app.session
            .edit("Text fixture", |doc, _| {
                let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
                let mut offset = 0;
                for run in &mut text.runs {
                    if offset == start {
                        run.style.fill = Paint::Gradient(Box::new(ramp.clone()));
                    }
                    offset += run.text.chars().count();
                }
                Ok(())
            })
            .unwrap();
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": start, "end": start + 1}));
        assert!(fill_draft(&app).is_none(), "gradient-only characters retain the existing edit path");
    }
}

#[test]
fn the_type_buttons_change_only_the_selected_characters_gradient() {
    let mut app = app(json!({"gradient": {}}));
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "ABCDEF"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 4}));
    let kinds = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        let kind = |paint: &Paint| if let Paint::Gradient(g) = paint { Some(g.gradient.kind) } else { None };
        text.runs.iter().map(|run| (run.text.clone(), kind(&run.style.fill))).collect::<Vec<_>>()
    };
    let expected = [("AB", GradientKind::Linear), ("CD", GradientKind::Radial), ("EF", GradientKind::Linear)];
    let mut rig = Rig::new(app);
    rig.click("Radial Gradient");
    assert_eq!(kinds(&rig.app()), expected.map(|(text, kind)| (text.to_string(), Some(kind))));
    assert_eq!(current(&rig.app()).map(|g| g.gradient.kind), Some(GradientKind::Radial), "the panel shows the selected characters' gradient");
}

#[test]
fn add_to_swatches_requires_a_drawing_even_when_the_default_gradient_remains() {
    let enabled = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        states.get(&CommandRef::new(MENU_ADD_TO_SWATCHES)).is_some_and(CommandState::is_enabled)
    };
    let mut app = app(json!({"gradient": {}}));
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    assert!(enabled(&app));
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(current(&app).is_some(), "the default gradient remains visible without a drawing");
    assert!(!enabled(&app), "there is no drawing to receive a swatch");
    assert!(app.run(MENU_ADD_TO_SWATCHES, json!({})).is_err());

    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    assert!(enabled(&app));
    let before = app.session.active().unwrap().doc.swatches.len();
    run(&mut app, MENU_ADD_TO_SWATCHES, &json!({})).unwrap().unwrap();
    assert_eq!(app.session.active().unwrap().doc.swatches.len(), before + 1);
}

/// A color dropped beside the stops adds an opaque stop to each selected gradient, which keeps its other stops, and
/// selects it.
#[test]
fn a_color_dropped_beside_the_stops_adds_an_opaque_stop_to_each_selected_ramp() {
    let (mut app, ids) = two_ramps();
    let before = ramps_of(&app, ids);
    let magenta = Color::rgb(1.0, 0.0, 1.0);
    let shown = current(&app).unwrap().gradient.stops;
    add_dropped(&mut app, &shown, 0.3, magenta, None).unwrap();
    for (before, mut after) in before.into_iter().zip(ramps_of(&app, ids)) {
        let at = after.iter().position(|stop| stop.offset == 0.3).expect("a stop where the color was dropped");
        let added = after.remove(at);
        assert_eq!((added.color, added.opacity), (magenta, 1.0));
        assert_eq!(after, before, "the other stops stay");
    }
    let selected = app.session.selected_stop().expect("the added stop is selected");
    assert_eq!(current(&app).unwrap().gradient.stops[selected].color, magenta);
}

/// In a CMYK document an RGB swatch's color applied to the selected stop or freeform point
/// keeps its model, as the swatch applied to a fill does.
#[test]
fn a_swatch_color_on_a_stop_or_a_point_keeps_its_model_in_a_cmyk_document() {
    let stops = json!([{"offset": 0, "color": {"c": 0, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 1}}]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let orange = Color::rgb8(255, 128, 0);
    app.run("swatch.new", json!({"name": "Screen", "color": "#ff8000", "keepModel": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    assert_eq!(recolor_selected(&mut app, orange, &json!({"swatch": "Screen"})), Ok(true));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[1].color, orange);
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    assert_eq!(recolor_selected(&mut app, orange, &json!({"swatch": "Screen"})), Ok(true));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.freeform.map(|f| f.points[1].color), Some(orange));
}

/// A swatch color applied to the selected stop or freeform point in the pass where a canvas press committed a
/// field's preview is written, and the field's own release still finds that commit.
#[test]
fn a_swatch_color_is_written_beside_a_preview_the_canvas_press_committed() {
    let red = Color::rgb8(255, 0, 0);
    let blue = Color::rgb8(0, 0, 255);
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.canvas.committed_preview = true;
    assert_eq!(recolor_selected(&mut app, red, &json!({})), Ok(true));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[1].color, red);
    assert!(std::mem::take(&mut app.canvas.committed_preview), "the field's release still finds the commit");
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    app.canvas.committed_preview = true;
    assert_eq!(recolor_selected(&mut app, blue, &json!({})), Ok(true));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.freeform.map(|f| f.points[1].color), Some(blue));
    assert!(app.canvas.committed_preview, "the field's release still finds the commit");
}

/// While the Shape Builder paints with a freeform fill, which lies on no object, the panel shows
/// that fill's stops, and a swatch color recolors the selected stop instead of a point. Lines
/// mode gives the fill a freeform state without points, which the stops edit keeps.
#[test]
fn the_shape_builders_freeform_fill_is_edited_by_its_stops() {
    let mut app = app(json!({"color": "#000000"}));
    app.select_tool("shapeBuilder");
    app.run("paint.editGradient", json!({"stroke": false, "kind": "freeform", "mode": "lines"})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": stops})).unwrap();
    let Paint::Gradient(g) = active_paint(&app) else { panic!("the tool's fill is not a gradient") };
    assert_eq!(g.freeform.as_ref().map(|f| (f.points.len(), f.mode)), Some((0, FreeformMode::Lines)));
    assert_eq!(g.gradient.stops[0].color, Color::rgb8(255, 0, 0), "the stops edit keeps the supplied stops");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let orange = Color::rgb8(255, 128, 0);
    assert_eq!(recolor_selected(&mut app, orange, &json!({})), Ok(true), "the selected stop takes the color");
    let Paint::Gradient(g) = active_paint(&app) else { panic!("the tool's fill is not a gradient") };
    assert_eq!(g.gradient.kind, GradientKind::Freeform);
    assert_eq!(g.gradient.stops[0].color, Color::rgb8(255, 0, 0));
    assert_eq!(g.gradient.stops[1].color, orange);
    assert_eq!(g.freeform.map(|f| f.mode), Some(FreeformMode::Lines));
    let rig = Rig::new(app);
    for label in ["Draw", "Location", "Opacity", "Delete Stop"] {
        let _ = rig.target(label);
    }
    assert!(rig.fixture.by_label("Delete Point").is_none(), "no point controls for the tool's fill");
}

/// In a CMYK document Add to Swatches and Save to Swatches keep the gradient's RGB stops RGB.
#[test]
fn a_gradient_saved_as_a_swatch_keeps_its_stops_models_in_a_cmyk_document() {
    let mut app = app(json!({"color": "#000000"}));
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff8000"}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 1}}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": true})).unwrap();
    let g = current(&app).expect("a gradient fill");
    let colors = |g: &GradientPaint| g.gradient.stops.iter().map(|s| s.color).collect::<Vec<_>>();
    assert_eq!(colors(&g), [Color::rgb8(255, 128, 0), Color::cmyk(0.0, 0.0, 0.0, 1.0)]);
    save_to_swatches(&mut app, &g).unwrap();
    let Some(Paint::Gradient(saved)) = app.session.doc().unwrap().doc.swatches.last().map(|w| w.paint.clone()) else { panic!("a gradient swatch") };
    assert_eq!(colors(&saved), colors(&g));
}

#[test]
fn successive_draft_placement_previews_keep_the_ramp_and_fail_without_changing_the_fill() {
    let mut app = app(json!({ "color": "#20965f" }));
    let original = active_paint(&app);
    let draft = app.session.gradient_from_fill_color(&original).unwrap();
    edit_placement(&mut app, "angle", 20.0, Live::Dragging, Some(&draft));
    edit_placement(&mut app, "angle", 45.0, Live::Dragging, None);
    let shown = current(&app).unwrap();
    assert_eq!(shown.gradient.stops, draft.gradient.stops);
    assert_eq!(shown.angle, 45.0);
    edit_placement(&mut app, "angle", 65.0, Live::Released, None);
    assert_eq!(current(&app).unwrap().gradient.stops, draft.gradient.stops);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(active_paint(&app), original, "the entire draft scrub is one undo step");
    // A linear ramp cannot take a negative aspect. A failed draft leaves the original paint intact.
    edit_placement(&mut app, "aspect", -75.0, Live::Released, Some(&draft));
    assert_eq!(active_paint(&app), original);
    assert!(!app.ui.status.is_empty(), "the failed draft reports its error");
}

impl Rig {
    /// Where the Swatches panel's tile of swatch `name` is: a tile is named by its swatch and the colour it shows
    /// ("Drop Red, #ff0000").
    fn swatch(&self, name: &str) -> Pos2 {
        let tree = self.fixture.tree();
        let prefix = format!("{name}, ");
        let full = tree.keys().into_iter().filter_map(|k| tree.name_of(k)).find(|n| n.starts_with(&prefix)).map(str::to_owned);
        self.at(&full.unwrap_or_else(|| panic!("no swatch tile `{name}`")))
    }
}

/// A diamond picked on the selected object's gradient is not selected on another gradient the
/// panel shows with that object still selected: the Live Paint Bucket's, or the stroke's after the
/// proxy toggles. Going back to the object's fill selects it again.
#[test]
fn a_picked_diamond_stays_with_the_gradient_it_was_picked_on() {
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("paint.setStroke", json!({"gradient": {"kind": "radial"}})).unwrap();
    app.session.fill_active = true;
    let mut rig = Rig::new(app);
    rig.click("Midpoint 1");
    let mid = |rig: &Rig| selected_mid(&rig.app(), 2);
    assert_eq!(mid(&rig), Some(0), "the diamond is picked");
    {
        let mut app = rig.app();
        app.select_tool("livePaintBucket");
        app.run("paint.setFill", json!({"gradient": {"kind": "radial"}})).unwrap();
    }
    rig.fixture.settle();
    assert_eq!(mid(&rig), None, "the bucket's gradient");
    rig.app().select_tool("selection");
    rig.fixture.settle();
    assert_eq!(mid(&rig), Some(0), "the object's fill again");
    rig.app().session.fill_active = false;
    rig.fixture.settle();
    assert_eq!(mid(&rig), None, "the object's stroke");
}

/// Dragging the document's tab along the strip keeps its selected stop and its picked diamond
/// selected: both stay with the document, not with the tab it was in.
#[test]
fn a_selected_stop_and_a_picked_diamond_stay_selected_when_the_document_tab_moves() {
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("document.move", json!({"to": 0})).unwrap();
    assert_eq!(app.session.selected_stop(), Some(1), "the stop stays selected in the moved tab");
    let mut rig = Rig::new(app);
    rig.click("Midpoint 1");
    assert_eq!(selected_mid(&rig.app(), 2), Some(0), "the diamond is picked");
    rig.app().run("document.move", json!({"to": 1})).unwrap();
    rig.fixture.settle();
    assert_eq!(selected_mid(&rig.app(), 2), Some(0), "the diamond stays picked in the moved tab");
    assert_eq!(rig.number("Location"), Some(30.0), "Location still shows the midpoint");
}

/// The fill's stops as (percent, hex, opacity percent) after `edit`, run once Undo has put back a Location scrub that
/// moved the selected 40 % stop past its 60 % neighbor.
fn edited_after_undoing_a_scrub(edit: impl FnOnce(&mut Rig)) -> Vec<(f64, String, f64)> {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let field = rig.at("Location");
    rig.drag(field, field + vec2(40.0, 0.0));
    rig.app().run("edit.undo", json!({})).unwrap();
    rig.fixture.settle();
    edit(&mut rig);
    let stops = fill(&rig.app()).gradient.stops;
    stops.iter().map(|s| (percent(s.offset), s.color.to_hex(), percent(s.opacity))).collect()
}

fn stop_row(at: f64, hex: &str, opacity: f64) -> (f64, String, f64) {
    (at, hex.to_owned(), opacity)
}

/// After Undo of a Location scrub past a neighbor, Opacity changes the scrubbed stop.
#[test]
fn opacity_after_undoing_a_location_scrub_changes_the_scrubbed_stop() {
    assert_eq!(
        edited_after_undoing_a_scrub(|rig| rig.type_into("Opacity", "50")),
        [stop_row(0.0, "#ffffff", 100.0), stop_row(40.0, "#808080", 50.0), stop_row(60.0, "#404040", 100.0), stop_row(100.0, "#000000", 100.0)],
        "Opacity changes the 40 % stop"
    );
}

/// After Undo of a Location scrub past a neighbor, a typed Location moves the scrubbed stop.
#[test]
fn location_after_undoing_a_location_scrub_moves_the_scrubbed_stop() {
    assert_eq!(
        edited_after_undoing_a_scrub(|rig| rig.type_into("Location", "30")),
        [stop_row(0.0, "#ffffff", 100.0), stop_row(30.0, "#808080", 100.0), stop_row(60.0, "#404040", 100.0), stop_row(100.0, "#000000", 100.0)],
        "Location moves the 40 % stop"
    );
}

/// After Undo of a Location scrub past a neighbor, Delete Stop removes the scrubbed stop.
#[test]
fn delete_stop_after_undoing_a_location_scrub_removes_the_scrubbed_stop() {
    assert_eq!(
        edited_after_undoing_a_scrub(|rig| rig.click("Delete Stop")),
        [stop_row(0.0, "#ffffff", 100.0), stop_row(60.0, "#404040", 100.0), stop_row(100.0, "#000000", 100.0)],
        "Delete Stop removes the 40 % stop"
    );
}

/// A Location value outside a gesture (an arrow step) moves the stop from the stops shown, even when a gesture on the
/// same stop was left without an end.
#[test]
fn a_location_step_moves_the_stop_from_the_stops_shown() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let field = rig.target("Location");
    rig.fixture.click(&field).settle();
    let owner = rig.app().session.gradient_owner();
    let stops = fill(&rig.app()).gradient.stops;
    let stop = stops[2].clone();
    rig.app().ui.gradient_panel.location_scrub = Some(LocationScrub {
        id: GestureId::default(),
        retired: false,
        owner,
        interaction: None,
        opened: true,
        from: 1,
        origin: stops.get(1).cloned(),
        start: 2,
        at: 2,
        stop,
        began: stops.clone(),
        stops,
        inherited: None,
        previous_preview: None,
    });
    rig.fixture.key(Key::ArrowUp, Modifiers::NONE).settle();
    let expected = vec![(0.0, "#ffffff".to_owned()), (41.0, "#808080".to_owned()), (60.0, "#404040".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&rig.app()), (expected, Some(1)), "the step moves stop 1 of the stops shown");
}

/// The stop popover opened on the neighbor of a stop that a Location gesture moved keeps that neighbor selected, also
/// when another edit wrote to the gesture's preview, and the gesture's later events change nothing.
#[test]
fn the_popover_keeps_its_stop_after_another_edit_continues_a_location_gesture() {
    let mut app = crate::testing::windowed(app(json!({"gradient": {"stops": four_stops()}})));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let recolored = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    assert_eq!(app.session.shown_stop(), Some(2), "the other edit keeps the gray stop where the gesture moved it");
    gradient_stop::open_at(&mut app, 1, Anchor::Opener(egui::Rect::from_min_size(pos2(200.0, 200.0), vec2(16.0, 16.0))));
    assert!(!app.session.in_interaction(), "opening the popover ends the preview");
    assert!(!end_lost_location_scrub(&mut app), "the next panel pass loses no stop");
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    let expected = vec![(0.0, "#ff0000".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(1)), "the popover's stop stays selected");
    assert!(app.settled_previews.is_empty(), "the gesture's end clears its record");
}

/// A ramp gesture whose panel goes away in the pass after its stop moved past a neighbor selects that stop at its new
/// index only when removing the gesture commits its preview.
#[test]
fn a_removed_ramp_gesture_settles_its_reordered_stop_only_when_committed() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    for later_preview in [false, true] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
        // The pass that moves the stop past its neighbor is the last one that draws the panel.
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
        let mut app = rig.app();
        assert!(app.session.in_interaction(), "the ramp drag opens a preview");
        let shown = fill(&app).gradient.stops;
        assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
        assert_eq!(app.session.selected_stop(), Some(1), "the selection waits for the ramp preview to commit");
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp gesture tracks its pending selection").id;
        assert!(app.ui.gradient_panel.previewed.is_some(), "the ramp drag records the editor's previewed stops");
        for command in ["gradient.selectStop", "gradient.selectMidpoint"] {
            assert!(app.run(command, json!({"index": before.len()})).is_err(), "an out-of-range selection is refused");
        }
        drop(app);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.6, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_eq!(app.session.selected_stop(), Some(1), "a later pass defers selection and refused commands leave the gesture eligible");
        if later_preview {
            app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": stops_json(&shown)})).unwrap();
        }

        crate::edits::end_removed(&mut app, &[id]);

        assert!(app.ui.gradient_panel.begun.is_none(), "removing the ramp clears its starting stop list");
        assert!(app.ui.gradient_panel.previewed.is_none(), "removing the ramp clears the editor stops tagged against its starting list");
        assert!(app.ui.gradient_panel.ramp.is_none(), "removing the ramp clears its gesture and pending selection");
        assert_eq!(fill(&app).gradient.stops, shown, "removing the ramp preserves the previewed stop positions");
        if later_preview {
            assert!(app.session.in_interaction(), "the later preview stays open for its owner");
            assert_eq!(app.session.selected_stop(), Some(1), "an uncommitted ramp leaves the selection unchanged");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "an uncommitted ramp adds no undo step");
        } else {
            assert!(!app.session.in_interaction(), "removing the ramp commits its preview");
            assert_eq!(app.session.selected_stop(), Some(2), "the dragged stop is selected at its new index");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the ramp preview commits as one undo step");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(fill(&app).gradient.stops, before, "one undo restores the stops before the ramp drag");
        }
    }
}

/// After a ramp gesture that reordered the stops is removed, the next ramp drag keeps every stop's color.
#[test]
fn a_ramp_drag_after_a_removed_reordering_ramp_keeps_the_stop_colors() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
    let shown = {
        let mut app = rig.app();
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp gesture tracks its pending selection").id;
        crate::edits::end_removed(&mut app, &[id]);
        assert!(!app.session.in_interaction(), "removing the ramp commits its preview");
        fill(&app).gradient.stops
    };
    let Rig { app, fixture } = rig;
    drop(fixture);
    let app = Rc::try_unwrap(app).ok().expect("the panel no longer holds the app").into_inner();

    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 1 of 4");
    let span = rig.at("Color stop 2 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.1, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.2, 0.0))]);
    let app = rig.app();
    assert!(app.session.in_interaction(), "the second ramp drag opens a preview");
    let colors = |stops: &[GradientStop]| stops.iter().map(|s| s.color).collect::<Vec<_>>();
    assert_eq!(colors(&fill(&app).gradient.stops), colors(&shown), "the second ramp drag keeps each stop's color");
}

/// A replacement ramp drawn while the pointer is held preserves the removed ramp's pending selection.
#[test]
fn a_removed_ramp_gesture_keeps_its_reordered_selection_when_replaced_before_removal() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let owner = app.session.gradient_owner();
    let selection_watch = app.session.gradient_selections_on(owner);
    let before = fill(&app).gradient.stops;
    let app = Rc::new(RefCell::new(app));
    let shown = Rc::clone(&app);
    let replacement = Rc::new(std::cell::Cell::new(false));
    let drawn_replacement = Rc::clone(&replacement);
    let mut fixture = Fixture::new(move |ui| {
        ui.push_id(drawn_replacement.get(), |ui| show(&mut shown.borrow_mut(), ui));
    });
    fixture.room(vec2(320.0, 1200.0)).settle();
    let mut rig = Rig { app, fixture };
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
    }]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
    let (id, previews, selections, stops) = {
        let app = rig.app();
        let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
        assert_eq!(ramp.selected, Some(StopRef::Color(2)), "the ramp selects the dragged stop after crossing");
        let stops = fill(&app).gradient.stops;
        assert_eq!(stops[2].color, before[1].color, "the dragged stop moves past its neighbor");
        (ramp.id, app.session.preview_count(), selection_watch.count(), stops)
    };

    replacement.set(true);
    rig.fixture.frame(vec![]);
    let mut app = rig.app();
    assert!(app.session.in_interaction(), "drawing the replacement leaves the held preview open");
    assert_eq!(app.session.preview_count(), previews, "the replacement emits no preview update");
    assert_eq!(selection_watch.count(), selections, "the replacement makes no explicit selection");
    assert_eq!(app.session.selected_stop(), Some(1), "the session selection waits for removal");
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the held ramp stays tracked until removal");
    assert_eq!(ramp.id, id, "the replacement begins no gesture");
    assert_eq!(ramp.selected, Some(StopRef::Color(2)), "the replacement preserves the held ramp's pending selection");

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the held ramp preview");
    assert_eq!(fill(&app).gradient.stops, stops, "removal keeps the moved stops");
    assert_eq!(app.session.selected_stop(), Some(2), "the dragged stop is selected at its new index");
}

/// Removing a ramp gesture after switching gradient owners commits its preview without changing the selection.
#[test]
fn a_removed_ramp_gesture_keeps_selection_on_the_gradient_it_began_on() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
    let mut app = rig.app();
    assert!(app.session.in_interaction(), "the ramp drag opens a preview");
    let shown = fill(&app).gradient.stops;
    assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
    assert_eq!(app.session.selected_stop(), Some(1), "the selection waits for the ramp preview to commit");
    let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp gesture tracks its pending selection").id;
    app.session.fill_active = false;
    assert_eq!(app.session.selected_stop(), None, "the stroke has no selected stop");

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removing the ramp commits its preview");
    assert!(app.ui.gradient_panel.begun.is_none(), "removing the ramp clears its starting stop list");
    assert!(app.ui.gradient_panel.ramp.is_none(), "removing the ramp clears its gesture and pending selection");
    assert_eq!(fill(&app).gradient.stops, shown, "removing the ramp preserves the previewed stop positions");
    assert_eq!(app.session.selected_stop(), None, "the fill gesture does not select a stroke stop");
    app.session.fill_active = true;
    assert_eq!(app.session.selected_stop(), Some(1), "the fill keeps its previous selection");
}

/// Ending a ramp preserves an explicit stop selection across another pointer update.
#[test]
fn a_removed_ramp_gesture_preserves_a_newer_stop_selection() {
    for release in [false, true] {
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection").id;
        app.run("gradient.selectStop", json!({"index": 0})).unwrap();
        let before_update = fill(&app).gradient.stops;
        drop(app);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.6, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_ne!(shown, before_update, "the later pointer update writes another stop preview");

        assert_eq!(app.session.shown_stop(), Some(0), "the temporary marker does not replace the newer selection");

        if release {
            drop(app);
            rig.fixture.frame(vec![button(from + vec2(span * 1.6, 0.0), false)]);
        } else {
            crate::edits::end_removed(&mut app, &[id]);
            drop(app);
        }
        let app = rig.app();

        assert!(!app.session.in_interaction(), "ending the ramp commits its preview");
        assert_eq!(fill(&app).gradient.stops, shown, "ending the ramp keeps the moved stops");
        assert_eq!(app.session.selected_stop(), Some(0), "the explicit selection stays");
    }
}

/// Reselecting the stored index during a ramp drag keeps its neighbor selected through another update and either ending.
#[test]
fn a_removed_ramp_gesture_preserves_a_newer_selection_of_the_same_index() {
    for release in [false, true] {
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
        assert_eq!(app.session.selected_stop(), Some(1), "the stored selection waits for the ramp to end");
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection").id;
        assert!(app.session.in_interaction(), "the ramp preview is open before selecting the neighbor");
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        drop(app);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.6, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;

        assert_eq!(app.session.shown_stop(), Some(1), "the temporary marker does not replace the newer selection");

        if release {
            drop(app);
            rig.fixture.frame(vec![button(from + vec2(span * 1.6, 0.0), false)]);
        } else {
            crate::edits::end_removed(&mut app, &[id]);
            drop(app);
        }
        let app = rig.app();

        assert!(!app.session.in_interaction(), "ending the ramp commits its preview");
        assert_eq!(fill(&app).gradient.stops, shown, "ending the ramp keeps the moved stops");
        assert_eq!(app.session.selected_stop(), Some(1), "the explicitly selected neighbor stays selected");
    }
}

/// A midpoint selection command run during a ramp drag counts as a newer selection, even one that leaves the selected
/// stop as it is: another pointer update and removal keep that selection.
#[test]
fn a_removed_ramp_gesture_preserves_the_selection_after_a_midpoint_command() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;
    assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert_eq!(ramp.selected, Some(StopRef::Color(2)), "the ramp selects the dragged stop after crossing");
    let id = ramp.id;
    assert_eq!(app.session.selected_stop(), Some(1), "the stored selection waits for the ramp to end");
    app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    assert_eq!(app.session.selected_stop(), Some(1), "clearing the midpoint leaves the selected stop");
    drop(app);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.6, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the ramp preview");
    assert_eq!(fill(&app).gradient.stops, shown, "removal keeps the moved stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the selection made by the midpoint command stays");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "no midpoint is selected");
}

/// A midpoint selected on the stroke leaves the fill ramp's pending selection to settle on removal. A stop selected on
/// the stroke replaces the fill's selected stop, and removal keeps that newer selection.
#[test]
fn a_removed_ramp_gesture_after_selection_commands_on_another_gradient() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    for command in ["gradient.selectMidpoint", "gradient.selectStop"] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
        app.session.fill_active = true;
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_eq!(shown[2].color, before[1].color, "the dragged fill stop moves past its neighbor: {command}");
        let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
        assert_eq!(ramp.selected, Some(StopRef::Color(2)), "the ramp selects the dragged fill stop after crossing: {command}");
        let id = ramp.id;
        app.session.fill_active = false;
        app.run(command, json!({"index": 0})).unwrap();
        app.session.fill_active = true;

        crate::edits::end_removed(&mut app, &[id]);

        assert!(!app.session.in_interaction(), "removal commits the fill ramp preview: {command}");
        assert_eq!(fill(&app).gradient.stops, shown, "removal keeps the moved fill stops: {command}");
        if command == "gradient.selectMidpoint" {
            assert_eq!(app.session.selected_stop(), Some(2), "the stroke midpoint leaves the dragged fill stop selected at its new index");
        } else {
            assert_eq!(app.session.selected_stop(), None, "the newer stroke stop selection replaces the fill's");
            app.session.fill_active = false;
            assert_eq!(app.session.selected_stop(), Some(0), "the stroke stop stays selected");
        }
    }
}

/// Another pointer update and removal of a fill midpoint drag preserve a newer stroke midpoint selection.
#[test]
fn a_removed_ramp_gesture_preserves_a_newer_midpoint_on_another_gradient() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(5.0, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    let mut app = rig.app();
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert!(matches!(ramp.selected, Some(StopRef::Midpoint(..))), "the ramp has a pending midpoint selection");
    let id = ramp.id;
    assert!(app.session.in_interaction(), "the fill midpoint preview is open before selecting the stroke midpoint");
    app.session.fill_active = false;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    app.session.fill_active = true;
    drop(app);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(15.0, 0.0))]);
    let mut app = rig.app();

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the fill midpoint preview");
    app.session.fill_active = false;
    assert_eq!(app.session.selected_gradient_midpoint(), Some(0), "the newer stroke midpoint stays selected");
}

/// Removing a fill midpoint drag after its selection is cleared preserves a newer midpoint selection on the stroke.
#[test]
fn a_removed_ramp_gesture_preserves_a_newer_midpoint_after_clearing_on_another_gradient() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(5.0, 0.0))]);
    {
        let mut app = rig.app();
        app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    }
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert!(matches!(ramp.selected, Some(StopRef::Midpoint(..))), "the ramp has a pending midpoint selection after refreshing");
    let id = ramp.id;
    assert_eq!(app.session.selected_gradient_midpoint(), None, "the fill midpoint selection stays cleared after the ramp refreshes");
    app.session.fill_active = false;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    app.session.fill_active = true;

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the fill midpoint preview");
    assert_eq!(fill(&app).gradient.stops, shown, "removal keeps the moved fill midpoint");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "removal leaves the fill midpoint selection cleared");
    app.session.fill_active = false;
    assert_eq!(app.session.selected_gradient_midpoint(), Some(0), "the newer stroke midpoint stays selected");
}

#[test]
fn a_removed_ramp_gesture_preserves_a_reselected_midpoint_on_another_gradient() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(5.0, 0.0))]);
    {
        let mut app = rig.app();
        app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
        app.session.fill_active = false;
        app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
        app.session.fill_active = true;
    }
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert!(matches!(ramp.selected, Some(StopRef::Midpoint(..))), "the ramp has a pending midpoint selection after refreshing");
    let id = ramp.id;
    assert_eq!(app.session.selected_gradient_midpoint(), None, "the fill midpoint selection stays cleared after the ramp refreshes");
    app.session.fill_active = false;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    app.session.fill_active = true;

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the fill midpoint preview");
    assert_eq!(fill(&app).gradient.stops, shown, "removal keeps the moved fill midpoint");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "removal leaves the fill midpoint selection cleared");
    app.session.fill_active = false;
    assert_eq!(app.session.selected_gradient_midpoint(), Some(0), "the reselected stroke midpoint stays selected");
}

/// Removing a fill midpoint drag preserves a stroke midpoint cleared by selecting a stroke stop.
#[test]
fn a_removed_ramp_gesture_preserves_a_midpoint_cleared_on_another_gradient() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("paint.setStroke", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(5.0, 0.0))]);
    {
        let mut app = rig.app();
        app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
        app.session.fill_active = false;
        app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
        app.session.fill_active = true;
    }
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert!(matches!(ramp.selected, Some(StopRef::Midpoint(..))), "the refreshed ramp has a pending fill midpoint selection");
    let id = ramp.id;
    app.session.fill_active = false;
    assert_eq!(app.session.selected_gradient_midpoint(), Some(0), "the stroke midpoint is selected at the ramp's last refresh");
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    assert_eq!(app.session.selected_gradient_midpoint(), None, "selecting a stroke stop clears its midpoint");
    app.session.fill_active = true;

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the fill midpoint preview");
    assert_eq!(fill(&app).gradient.stops, shown, "removal keeps the moved fill midpoint");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "removal leaves the fill midpoint selection cleared");
    app.session.fill_active = false;
    assert_eq!(app.session.selected_gradient_midpoint(), None, "removal preserves the cleared stroke midpoint");
    assert_eq!(app.session.selected_stop(), Some(0), "the selected stroke stop stays selected");
}

/// Removing a ramp preserves the stop selection restored by canceling an undo scope during its preview.
#[test]
fn a_removed_ramp_gesture_preserves_a_stop_restored_by_canceling_an_undo_scope() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    let original = fill(&app);
    let undo = app.session.doc().unwrap().history.undo.len();
    let undo_target = app.session.doc().unwrap().history.undo.last().unwrap().doc.clone();
    let scope = app.session.begin_undo_scope().expect("the panel gesture opens an undo scope");
    app.run("paint.editGradient", json!({"angle": 20})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 1 of 4");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from - vec2(2.0, 0.0))]);
    let mut app = rig.app();
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert_eq!(ramp.selected, Some(StopRef::Color(0)), "the ramp has a pending selection of the dragged stop");
    let id = ramp.id;
    let writes = app.session.gradient_stop_writes();
    assert_eq!(fill(&app).gradient.stops, before, "the dragged stop returns to its original position");
    assert_eq!(app.session.selected_stop(), Some(0), "the scope's stop is selected before cancellation");
    assert!(app.session.in_interaction(), "the ramp preview stays open before cancellation");

    app.session.end_undo_scope(scope, true);

    assert!(!app.session.in_interaction(), "canceling the scope discards the stale ramp preview");
    assert_eq!(app.session.selected_stop(), Some(2), "canceling the scope restores the earlier stop selection");
    assert_eq!(app.session.gradient_stop_writes(), writes, "restoring the selection does not run a selection command");
    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal leaves the canceled ramp preview closed");
    assert!(app.ui.gradient_panel.ramp.is_none(), "removal clears the ramp's pending selection");
    assert_eq!(app.session.selected_stop(), Some(2), "removal preserves the stop selection restored by cancellation");
    assert_eq!(fill(&app), original, "cancellation restores the original gradient");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "removal adds no stale undo target after cancellation");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, undo_target, "undo reaches the edit before the canceled scope");
}

/// Removing a color stop drag preserves a midpoint restored by canceling an undo scope during its preview.
#[test]
fn a_removed_ramp_gesture_preserves_a_midpoint_restored_by_canceling_an_undo_scope() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    let scope = app.session.begin_undo_scope().expect("the panel gesture opens an undo scope");
    app.run("gradient.selectMidpoint", json!({"index": 1})).unwrap();
    app.run("paint.editGradient", json!({"angle": 20})).unwrap();
    app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 1 of 4");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(10.0, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from - vec2(2.0, 0.0))]);
    let mut app = rig.app();
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert_eq!(ramp.selected, Some(StopRef::Color(0)), "the ramp has a pending selection of the dragged color stop");
    let id = ramp.id;
    let writes = app.session.gradient_stop_writes();
    let midpoint_writes = app.session.gradient_midpoint_writes();
    let selections = ramp.selection_watch.count();
    assert_eq!(fill(&app).gradient.stops, before, "the dragged stop returns to its original position");
    assert_eq!(app.session.selected_stop(), Some(0), "pressing the stop selects it");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "the scope clears the midpoint before the drag");
    assert!(app.session.in_interaction(), "the ramp preview stays open before cancellation");

    app.session.end_undo_scope(scope, true);

    assert!(!app.session.in_interaction(), "canceling the scope discards the stale ramp preview");
    assert_eq!(app.session.selected_stop(), None, "canceling the scope clears the stop selected inside it");
    assert_eq!(app.session.selected_gradient_midpoint(), Some(1), "canceling the scope restores the fill midpoint");
    assert_eq!(app.session.gradient_stop_writes(), writes, "restoring the midpoint does not write the stop slot through a command");
    assert_eq!(app.session.gradient_midpoint_writes(), midpoint_writes, "restoring the midpoint does not run a midpoint selection command");
    assert_eq!(
        app.ui.gradient_panel.ramp.as_ref().unwrap().selection_watch.count(),
        selections,
        "restoring the midpoint leaves the ramp's selection watch unchanged"
    );
    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal leaves the canceled ramp preview closed");
    assert!(app.ui.gradient_panel.ramp.is_none(), "removal clears the ramp's pending selection");
    assert_eq!(app.session.selected_gradient_midpoint(), Some(1), "removal preserves the fill midpoint restored by cancellation");
    assert_eq!(app.session.selected_stop(), None, "removal leaves the restored midpoint without a selected color stop");
}

/// Removing a midpoint drag preserves a stop restored by canceling an undo scope while the midpoint slot stays empty.
#[test]
fn a_removed_ramp_gesture_preserves_a_stop_restored_during_a_midpoint_drag() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut stops = four_stops();
    stops[0]["midpoint"] = json!(0.13);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    let scope = app.session.begin_undo_scope().expect("the panel gesture opens an undo scope");
    app.run("paint.editGradient", json!({"angle": 20})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(5.0, 0.0))]);
    {
        let mut app = rig.app();
        assert_eq!(app.session.selected_stop(), None, "pressing the midpoint clears the selected stop");
        assert_eq!(app.session.selected_gradient_midpoint(), Some(0), "pressing the midpoint selects it");
        app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    }
    // The diamond returns to its lower limit so scope cancellation preserves the ramp's stop list.
    rig.fixture.frame(vec![egui::Event::PointerMoved(from - vec2(20.0, 0.0))]);
    let mut app = rig.app();
    let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
    assert!(matches!(ramp.selected, Some(StopRef::Midpoint(..))), "the refreshed ramp has a pending midpoint selection");
    let id = ramp.id;
    let writes = app.session.gradient_stop_writes();
    let midpoint_writes = app.session.gradient_midpoint_writes();
    let selections = ramp.selection_watch.count();
    assert_eq!(ramp.stop_mark, None, "the ramp retains its starting empty stop slot");
    assert!(ramp.mid_mark.is_some(), "the ramp retains the midpoint selected when it began");
    assert_eq!(fill(&app).gradient.stops, before, "the midpoint returns to its original position");
    assert!(app.session.in_interaction(), "the midpoint preview stays open before cancellation");

    app.session.end_undo_scope(scope, true);

    assert!(!app.session.in_interaction(), "canceling the scope discards the stale midpoint preview");
    assert_eq!(app.session.selected_stop(), Some(2), "canceling the scope restores the fill stop");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "canceling the scope leaves the midpoint slot empty");
    assert_eq!(app.session.gradient_stop_writes(), writes, "restoring the stop does not run a stop selection command");
    assert_eq!(app.session.gradient_midpoint_writes(), midpoint_writes, "restoring the stop does not run a midpoint selection command");
    let ramp = app.ui.gradient_panel.ramp.as_ref().unwrap();
    assert_eq!(ramp.selection_watch.count(), selections, "restoring the stop leaves the selection watch unchanged");
    assert_eq!(fill(&app).gradient.stops, ramp.stops, "scope cancellation preserves the pending midpoint's stop list");

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal leaves the canceled midpoint preview closed");
    assert!(app.ui.gradient_panel.ramp.is_none(), "removal clears the ramp's pending selection");
    assert_eq!(app.session.selected_stop(), Some(2), "removal preserves the restored fill stop");
    assert_eq!(app.session.selected_gradient_midpoint(), None, "removal leaves the midpoint slot empty");
}

/// A ramp keeps an unchanged duplicate's index but cannot identify it by value after a direct edit changes the list.
#[test]
fn a_removed_ramp_gesture_resolves_identical_stops_only_in_an_unchanged_list() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    for change in ["unchanged", "recolored", "removed"] {
        let mut stops = four_stops();
        stops[3]["color"] = stops[1]["color"].clone();
        let mut app = app(json!({"gradient": {"stops": stops}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        let end = rig.at("Color stop 4 of 4");
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
        rig.fixture.frame(vec![egui::Event::PointerMoved(end + vec2(20.0, 0.0))]);
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        let ramp = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection");
        let id = ramp.id;
        let Some(StopRef::Color(at)) = ramp.selected else { panic!("the ramp selects the dragged color stop") };
        assert_ne!(at, 1, "the dragged stop moves away from the stored selection");
        assert_eq!(shown.iter().filter(|stop| **stop == shown[at]).count(), 2, "the drag lands on an identical stop");
        assert_eq!(app.session.selected_stop(), Some(1), "the stored selection waits for the ramp to end");
        assert!(app.session.in_interaction(), "the ramp preview is open before the direct edit");
        let count = app.session.preview_count();
        let mut changed = stops_json(&shown);
        match change {
            "recolored" => changed[at]["color"] = json!("#ff8000"),
            "removed" => {
                changed.as_array_mut().unwrap().remove(at);
            }
            _ => {}
        }
        if change != "unchanged" {
            app.run("paint.editGradient", json!({"stroke": false, "stops": changed})).unwrap();
        }
        assert!(app.session.in_interaction(), "the direct edit leaves the ramp preview open");
        assert_eq!(app.session.preview_count(), count, "the direct edit does not increment the preview count");
        let committed = fill(&app).gradient.stops;

        crate::edits::end_removed(&mut app, &[id]);

        assert!(!app.session.in_interaction(), "removal commits the ramp preview");
        assert_eq!(fill(&app).gradient.stops, committed, "removal keeps the edited stops");
        let selected = if change == "unchanged" { at } else { 1 };
        assert_eq!(app.session.selected_stop(), Some(selected), "removal selects only an identifiable dragged stop: {change}");
    }
}

/// Removing a ramp resolves its selected stop after a command moves a neighbor past it inside the preview.
#[test]
fn a_removed_ramp_gesture_resolves_its_stop_after_a_direct_command() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut rig = Rig::new(app);
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 0.5, 0.0))]);
    rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
    let mut app = rig.app();
    let shown = fill(&app).gradient.stops;
    assert_eq!(shown[2].color, before[1].color, "the dragged stop moves past its neighbor");
    let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp tracks its pending selection").id;
    assert!(app.session.in_interaction(), "the ramp preview is open before the command");
    let count = app.session.preview_count();
    let mut changed = stops_json(&shown);
    changed[3]["offset"] = json!((shown[1].offset + shown[2].offset) / 2.0);
    app.run("paint.editGradient", json!({"stroke": false, "stops": changed})).unwrap();
    assert!(app.session.in_interaction(), "the command leaves the ramp preview open");
    assert_eq!(app.session.preview_count(), count, "the direct command does not increment the preview count");
    let reordered = fill(&app).gradient.stops;
    assert_eq!(reordered[3], shown[2], "the dragged stop is unchanged at its new index");
    assert_eq!(app.session.selected_stop(), Some(1), "the session selection still waits for the ramp to end");

    crate::edits::end_removed(&mut app, &[id]);

    assert!(!app.session.in_interaction(), "removal commits the ramp preview");
    assert_eq!(fill(&app).gradient.stops, reordered, "removal keeps the command's stop order");
    assert_eq!(app.session.selected_stop(), Some(3), "the dragged stop is selected at its current index");
    let mut replay = VectorcraftApp::new(Session::new(), Default::default());
    for (command, params) in app.session.journal.since(0) {
        replay.session.replay(command, params).unwrap();
    }
    assert_eq!(fill(&replay).gradient.stops, reordered, "journal replay keeps the committed stop order");
}

/// A ramp drag whose preview another edit kept ends on the stop that preview shows, wherever the pointer went after it.
#[test]
fn a_ramp_drag_ended_after_its_preview_was_kept_selects_the_stop_the_preview_shows() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    // The pointer passes the neighbor at a distance of 1.
    for (kept_at, later, selected) in [(0.5, 1.5, 1), (1.5, 0.5, 2)] {
        for ending in ["release", "escape", "removal"] {
            let case = format!("{ending} at {later} after {kept_at}");
            let mut rig = rig_with_stop(&four_stops(), 1);
            let undo = rig.app().session.doc().unwrap().history.undo.len();
            let from = rig.at("Color stop 2 of 4");
            let span = rig.at("Color stop 3 of 4").x - from.x;
            rig.fixture.drag_hold_at(from, vec2(span * kept_at, 0.0));
            let (id, kept) = {
                let mut app = rig.app();
                assert!(app.session.in_interaction(), "the drag opens a preview: {case}");
                crate::edits::settle_other_preview(&mut app, None);
                assert!(!app.session.in_interaction(), "the other edit keeps the preview: {case}");
                let id = app.ui.gradient_panel.ramp.as_ref().expect("the drag is still held").id;
                (id, fill(&app).gradient.stops)
            };
            assert_eq!(kept[selected].color.to_hex(), "#808080", "the preview shows the dragged stop at its index: {case}");
            let last = from + vec2(span * later, 0.0);
            rig.fixture.frame(vec![egui::Event::PointerMoved(last)]);
            match ending {
                "release" => {
                    rig.fixture.frame(vec![button(last, false)]);
                }
                "escape" => {
                    rig.fixture.key(Key::Escape, Modifiers::NONE);
                }
                _ => crate::edits::end_removed(&mut rig.app(), &[id]),
            }
            let app = rig.app();
            assert!(app.ui.gradient_panel.ramp.is_none(), "the drag has ended: {case}");
            assert_eq!(fill(&app).gradient.stops, kept, "the later pointer positions move no stop: {case}");
            assert_eq!(app.session.selected_stop(), Some(selected), "the dragged stop is the selected one: {case}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the kept preview is the only undo step: {case}");
        }
    }
}

/// A color that keeps a held ramp drag's preview and recolors the dragged stop leaves the drag to select that stop,
/// whether a field's edit settles the drag first or a direct pick commits the preview with the color.
#[test]
fn a_ramp_drag_whose_kept_stop_is_recolored_selects_the_recolored_stop() {
    use crate::panels::color::{Target as ColorTarget, apply as apply_color};
    for settled_first in [true, false] {
        let mut rig = rig_with_stop(&four_stops(), 1);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.drag_hold_at(from, vec2(span * 1.5, 0.0));
        let mut app = rig.app();
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the drag is held").id;
        let tgt = ColorTarget::stop(&*app, active_paint(&app), 2);
        if settled_first {
            crate::edits::settle_other_preview(&mut app, None);
        }
        assert_eq!(app.session.selected_stop(), Some(1), "the selection waits for the drag to end");
        apply_color(&mut app, &tgt, Color::from_hex("#ff0000").unwrap(), Live::Released, false);
        assert!(!app.session.in_interaction(), "the color keeps the preview: settled first {settled_first}");
        crate::edits::end_removed(&mut app, &[id]);
        assert_eq!(hexes(&app), ["#ffffff", "#404040", "#ff0000", "#000000"], "the dragged stop takes the color: settled first {settled_first}");
        assert_eq!(app.session.selected_stop(), Some(2), "the drag's end selects the recolored stop: settled first {settled_first}");
    }
}

/// A command that moves another stop during a ramp drag ends the drag on the panel's next pass, which keeps the preview
/// and selects the dragged stop at its new index.
#[test]
fn a_ramp_drag_canceled_by_a_stop_reorder_selects_the_dragged_stop() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let from = rig.at("Color stop 2 of 4");
    let span = rig.at("Color stop 3 of 4").x - from.x;
    rig.fixture.drag_hold_at(from, vec2(span * 1.5, 0.0));

    let reordered = {
        let mut app = rig.app();
        let shown = fill(&app).gradient.stops;
        assert_eq!(shown[2].color.to_hex(), "#808080", "the drag moves the 40% stop past its neighbor");
        let mut changed = stops_json(&shown);
        changed[3]["offset"] = json!(0.65);
        app.run("paint.editGradient", json!({"stroke": false, "stops": changed})).unwrap();
        let id = app.ui.gradient_panel.ramp.as_ref().expect("the ramp is still held").id;
        assert!(crate::edits::removed_preview_may_commit(&app, id), "the ramp still owns the open preview");
        assert_eq!(app.session.selected_stop(), Some(1), "the selection waits for the drag to end");
        let reordered = fill(&app).gradient.stops;
        assert_eq!(reordered[3], shown[2], "the dragged stop is unchanged at index 3");
        reordered
    };

    // The panel-only rig does not call the app's removal handler.
    rig.fixture.frame(vec![]);

    let app = rig.app();
    assert!(app.ui.gradient_panel.ramp.is_none(), "the panel pass ends the held drag");
    assert!(!app.session.in_interaction(), "the panel pass closes the preview");
    assert_eq!(fill(&app).gradient.stops, reordered, "cancel keeps the reordered stops");
    assert_eq!(app.session.selected_stop(), Some(3), "the dragged stop stays selected at its new index");
}

/// Removing a Location gesture whose preview it opened commits that preview with the moved stop.
#[test]
fn a_removed_location_gesture_commits_the_preview_it_opened() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert!(app.session.in_interaction(), "the Location gesture opens a preview");
    crate::edits::end_removed(&mut app, &[GestureId::default()]);
    assert!(!app.session.in_interaction(), "removing the gesture ends the preview it opened");
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the removed preview keeps the moved stop, selected");
}

/// Removing overlapping Location gestures commits the replacement's moved stop in one undo step.
#[test]
fn a_removed_location_gesture_commits_a_replacement_scrubs_preview() {
    let first = GestureId::default();
    let replacement = GestureId::new(1);
    for removed in [[first, replacement], [replacement, first]] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let undo = app.session.doc().unwrap().history.undo.len();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        assert!(app.session.in_interaction(), "the first Location gesture opens a preview");
        let count = app.session.preview_count();
        let mut events = EditEvents::new();
        events.push(EditEvent::begin(replacement, Mixed::Same(Some(80.0)), "Location".into(), None));
        events.push(EditEvent::update(replacement, Some(90.0)));
        apply_location(&mut app, &events, true);
        assert!(app.session.preview_count() > count, "the replacement writes before the first gesture is reported removed");
        assert!(app.session.in_interaction(), "the replacement keeps the inherited preview open");
        let shown = fill(&app).gradient.stops;
        let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (90.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];

        crate::edits::end_removed(&mut app, &removed);

        assert!(!app.session.in_interaction(), "removing both gestures commits the replacement's preview");
        assert!(app.ui.gradient_panel.location_scrub.is_none(), "removal clears the Location tracking");
        assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the replacement's moved stop stays selected");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "both scrubs commit as one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fill(&app).gradient.stops, before, "one undo restores the stop before either scrub");
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(fill(&app).gradient.stops, shown, "one redo restores the replacement's moved stop");
    }
}

/// Removing a Location gesture commits its moved stop, and its replacement continues as a separate undo step.
#[test]
fn a_removed_location_gesture_commits_before_a_replacement_scrub_writes() {
    let first = GestureId::default();
    let replacement = GestureId::new(1);
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let undo = app.session.doc().unwrap().history.undo.len();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert!(app.session.in_interaction(), "the first Location gesture opens a preview");
    let count = app.session.preview_count();
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(replacement, Mixed::Same(Some(80.0)), "Location".into(), None));
    apply_location(&mut app, &events, true);
    assert_eq!(app.session.preview_count(), count, "the replacement begins without writing a preview");
    assert!(app.session.in_interaction(), "the replacement keeps the inherited preview open");
    let shown = fill(&app).gradient.stops;
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];

    crate::edits::end_removed(&mut app, &[first]);

    assert!(!app.session.in_interaction(), "removing the first gesture commits its preview");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the first scrub commits as one undo step");
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the first gesture's moved stop stays selected");

    let mut events = EditEvents::new();
    events.push(EditEvent::update(replacement, Some(90.0)));
    apply_location(&mut app, &events, true);
    assert!(app.session.in_interaction(), "the replacement opens its own preview");
    assert!(app.edit_previews.contains_key(&replacement), "the replacement records its own preview");
    let mut events = EditEvents::new();
    events.push(EditEvent::commit(replacement, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &events, true);

    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (90.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert!(!app.session.in_interaction(), "the replacement commits its own preview");
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the replacement moves the stop and keeps it selected");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 2, "the replacement adds a separate undo step");

    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&app).gradient.stops, shown, "one undo restores the first gesture's moved stop");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "two undos restore the stop before either scrub");
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(fill(&app).gradient.stops, shown, "one redo restores the first gesture's moved stop");
}

/// Removing a Location gesture leaves its preview open when another edit previewed into it after the gesture's last write.
#[test]
fn a_removed_location_gesture_leaves_a_later_preview_open() {
    for owner_cancels in [true, false] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        assert!(app.session.in_interaction(), "the Location gesture opens a preview");
        let undo = app.session.doc().unwrap().history.undo.len();
        let later = json!([
            {"offset": 0, "color": "#ffffff"},
            {"offset": 0.4, "color": "#ff0000"},
            {"offset": 0.6, "color": "#404040"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": later})).unwrap();
        crate::edits::end_removed(&mut app, &[GestureId::default()]);
        assert!(app.session.in_interaction(), "the later preview stays open for the edit that ran it");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "removing the gesture adds no undo step");
        assert_eq!(app.session.selected_stop(), None, "the later preview drops the moved stop and clears its selection");
        if owner_cancels {
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), Some(1), "canceling the later preview selects the original stop again");
        } else {
            app.session.commit_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), None, "committing the later preview leaves the missing moved stop unselected");
        }
    }
}

/// A Location gesture whose stop another edit's later preview dropped writes nothing with its next value, and removing
/// it then leaves that preview open for the edit that ran it.
#[test]
fn a_removed_location_gesture_after_a_value_that_writes_nothing_leaves_a_later_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert!(app.session.in_interaction(), "the Location gesture opens a preview");
    let undo = app.session.doc().unwrap().history.undo.len();
    let later = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": later})).unwrap();
    let shown = app.session.doc().unwrap().doc.clone();
    let mut next = EditEvents::new();
    next.push(EditEvent::update(GestureId::default(), Some(70.0)));
    apply_location(&mut app, &next, true);
    assert!(Arc::ptr_eq(&app.session.doc().unwrap().doc, &shown), "the value for the dropped stop writes nothing");
    crate::edits::end_removed(&mut app, &[GestureId::default()]);
    assert!(app.session.in_interaction(), "the later preview stays open for the edit that ran it");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "removing the gesture adds no undo step");
}

/// A Location gesture and a scoped gesture removed in the same frame stay two undo steps, the Location ID listed first.
#[test]
fn a_removed_location_gesture_commits_after_a_removed_scope_ends() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    let scope = GestureId::new(7);
    let mut moved = |app: &mut VectorcraftApp, dx: &f64, _: Live| {
        app.run("object.move", json!({"dx": dx, "dy": 0})).unwrap();
    };
    crate::edits::apply_event(&mut app, &EditEvent::begin(scope, Mixed::Same(0.0), "Move".into(), None), &EditPath::Scope, &mut moved);
    crate::edits::apply_event(&mut app, &EditEvent::update(scope, 5.0), &EditPath::Scope, &mut moved);
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert!(app.session.in_interaction(), "the Location gesture opens a preview");

    crate::edits::end_removed(&mut app, &[GestureId::default(), scope]);
    assert!(!app.session.in_interaction(), "removing the Location gesture commits its preview");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 2, "the move and the Location preview are a step each");
}

/// A Word Gap step settles a typed Location as its own step and keeps its moved stop selected. Enter or Escape in
/// Location keeps both steps, and a Location committed without another field's step moves its stop normally.
#[test]
fn stepping_word_gap_keeps_a_location_being_typed() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    for (step, end) in [(true, Key::Enter), (false, Key::Enter), (true, Key::Escape)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 10, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [id], "on": true, "lineGap": 2})).unwrap();
        app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let base = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, |app, ui| {
            show(app, ui);
            crate::panels::properties::type_sections(app, ui);
        });
        panel.click_role("Location", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("80");
        assert!(panel.app().session.in_interaction());
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), base);
        if step {
            panel.click_part("Word Gap", craft::ui::text::NumberField::STEP_UP, Modifiers::NONE);
            assert!(!panel.app().session.in_interaction());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), base + 2);
        }
        let word_gap = {
            let app = panel.app();
            let vectorcraft_doc::NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else {
                panic!("the area text frame remains");
            };
            text.area.block_gaps().0
        };
        if step {
            assert!(word_gap > 100.0, "Word Gap steps up");
        } else {
            assert_eq!(word_gap, 100.0);
        }
        panel.key(end, Modifiers::NONE);
        let app = panel.app();
        let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
        assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the moved stop stays selected");
        assert_eq!(app.session.active().unwrap().history.undo.len(), base + if step { 2 } else { 1 });
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else {
            panic!("the area text frame remains");
        };
        assert_eq!(text.area.block_gaps().0, word_gap, "ending Location keeps the Word Gap value");
        assert!(!app.session.in_interaction());
        assert!(app.settled_previews.is_empty());
    }
}

#[test]
fn a_removed_location_gesture_leaves_no_tracking() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert!(app.ui.gradient_panel.location_scrub.is_some(), "the Location gesture tracks its stop");
    crate::edits::end_removed(&mut app, &[GestureId::default()]);
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "the removed Location gesture leaves no tracking");
    assert_eq!(app.session.selected_stop(), Some(2), "the moved #808080 stop stays selected after the Location gesture is removed");
}

/// Removing a Location gesture after its preview is rolled back keeps the restored stop selected.
#[test]
fn a_removed_location_gesture_after_rollback_keeps_the_original_stop_selected() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.session.cancel_interaction().unwrap();
    crate::edits::end_removed(&mut app, &[GestureId::default()]);
    let stops = fill(&app).gradient.stops;
    assert_eq!(percent(stops[1].offset), 40.0, "the original stop returns to 40 percent");
    assert_eq!(percent(stops[2].offset), 60.0, "the neighbor stays at 60 percent");
    assert_eq!(app.session.selected_stop(), Some(1), "removing the gesture keeps the restored stop selected");
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "the removed Location gesture leaves no tracking");
}

/// A Location gesture canceled because its field went away keeps its preview and selects the stop it moved.
#[test]
fn a_removed_location_cancel_keeps_the_moved_stop_selected() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Removed, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), Some(2), "the moved #808080 stop stays selected after a Removed cancel");
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "a Removed cancel clears the Location gesture tracking");
}

/// A Location gesture canceled with Escape puts the stops and the selection back.
#[test]
fn an_escape_location_cancel_restores_the_stops_and_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), Some(1), "an Escape cancel leaves the original stop selected");
    assert_eq!(fill(&app).gradient.stops, before, "an Escape cancel restores the original stops");
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "an Escape cancel clears the Location gesture tracking");
}

/// A Location gesture whose interaction ended leaves another edit's preview open when its stop is lost, and stops
/// tracking its stop. Its remaining events leave that preview and selection unchanged.
#[test]
fn a_location_gesture_whose_interaction_ended_leaves_another_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.session.cancel_interaction().unwrap();
    app.begin_interaction("Other edit").unwrap();
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let stops = fill(&app).gradient.stops;
    let other_selection = app.session.active().unwrap().interaction.as_ref().unwrap().selection.clone();
    end_lost_location_scrub(&mut app);
    assert!(app.session.in_interaction(), "the other edit's preview stays open after the gesture's stop is lost");
    assert!(app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.retired), "the gesture retires after its interaction ends");
    assert_eq!(app.session.selected_stop(), Some(1), "the selection stays as it was");
    for event in [EditEvent::update(GestureId::default(), Some(90.0)), EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0))] {
        let mut events = EditEvents::new();
        events.push(event);
        apply_location(&mut app, &events, true);
        assert_eq!(fill(&app).gradient.stops, stops, "the retired gesture's event preserves the other edit's previewed stops");
        assert!(app.session.in_interaction(), "the retired gesture's event leaves the other interaction open");
        assert!(
            app.session.active().unwrap().interaction.as_ref().is_some_and(|interaction| Arc::ptr_eq(&interaction.selection, &other_selection)),
            "the retired gesture's event preserves the other interaction"
        );
        assert_eq!(app.session.selected_stop(), Some(1), "the retired gesture's event leaves the selection unchanged");
    }
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "the retired gesture's Commit drops its tracking");
}

/// Removing a Location gesture after clearing history keeps its committed stop selected.
#[test]
fn a_removed_location_gesture_after_clear_history_keeps_the_moved_stop_selected() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.run("edit.clearHistory", json!({})).unwrap();
    crate::edits::end_removed(&mut app, &[GestureId::default()]);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "removing the gesture keeps the committed #808080 stop selected at 80 percent");
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "the removed Location gesture leaves no tracking");
}

/// Undoing a Location scrub and an endpoint recolor keeps the original stop selected.
#[test]
fn a_location_scrub_undone_with_an_earlier_recolor_keeps_the_original_stop_selected() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    let before = fill(&app).gradient.stops;
    let recolored = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    edit(&mut app, json!({"stops": recolored}), Live::Released);
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[60.0]), true);
    app.session.commit_interaction().unwrap();
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "both undos restore the original four stops with a white endpoint");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    assert_eq!(app.session.selected_stop(), Some(1), "the original 40 percent stop is selected before settlement");
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), Some(1), "settlement keeps the original stop selected instead of its identical 60 percent neighbor");
}

/// A Location scrub settles against the reversed gradient's current stop order.
#[test]
fn a_location_scrub_settles_against_the_reversed_stop_order() {
    let mut app = app(json!({"gradient": {"stops": five_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[50.0]), true);
    app.session.commit_interaction().unwrap();
    edit(&mut app, json!({"reverse": true}), Live::Released);
    assert!(!app.session.in_interaction(), "no preview is open after the reversal");
    end_lost_location_scrub(&mut app);
    let stops = fill(&app).gradient.stops;
    let selected = &stops[app.session.selected_stop().unwrap()];
    assert_eq!(selected.color.to_hex(), "#c0c0c0", "the moved gray stop stays selected in the reversed list");
    assert_eq!(percent(selected.offset), 50.0, "the selected stop is at its reversed location");
}

/// A Location gesture whose stop disappears discards its late Cancel without ending another preview.
#[test]
fn a_location_scrub_whose_stop_disappears_leaves_another_preview_open_on_cancel() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    end_lost_location_scrub(&mut app);
    assert!(!app.session.in_interaction(), "losing the moved stop commits its preview");
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    let stops = fill(&app).gradient.stops;
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::UndoDuringGesture, None));
    apply_location(&mut app, &cancel, true);
    assert!(app.session.in_interaction(), "the old gesture's Cancel leaves the other preview open");
    assert_eq!(fill(&app).gradient.stops, stops, "the other preview keeps its stops");
    assert!(app.ui.gradient_panel.location_scrub.is_none(), "the old gesture's Cancel drops its tracking");
}

/// Releasing a Location scrub that joined another edit's preview shows its moved stop and leaves that preview open;
/// canceling that preview keeps the original stop selected.
#[test]
fn a_location_release_leaves_its_joined_preview_open() {
    let (mut app, before) = released_into_a_joined_preview();
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the release moves the stop");
    assert_eq!(shown_stop(&app, &fill(&app).gradient.stops), Some(2), "the panel shows the moved stop");
    assert!(app.session.in_interaction(), "the release leaves the other edit's preview open");
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original stop stays selected");
}

/// A midpoint picked after a Location scrub's stop was lost in a joined preview stays selected when that preview is
/// canceled.
#[test]
fn a_canceled_joined_preview_keeps_a_midpoint_picked_after_the_loss() {
    let mut app = lost_in_a_joined_preview(four_stops(), 1, moved_and_recolored());
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "no stop replaces the midpoint selection");
    assert_eq!(selected_mid(&app, fill(&app).gradient.stops.len()), Some(0), "the first midpoint stays selected");
}

/// Restoring the stop a lost Location scrub began on, when the joined preview is canceled, is announced.
#[test]
fn a_restored_location_stop_is_announced() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    rig.app().begin_interaction("Other edit").unwrap();
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut rig.app(), &location_gesture(40.0, &[80.0]), true);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut rig.app(), &cancel, true);
    rig.fixture.frame(vec![]);
    rig.fixture.advance(0.5).frame(vec![]);
    rig.app().session.cancel_interaction().unwrap();
    rig.app().sync_views();
    rig.fixture.frame(vec![]);
    assert_eq!(rig.app().session.selected_stop(), Some(1), "the original stop is selected again");
    let message = tl!("Another edit was canceled. The stop is selected again.");
    let tree = rig.fixture.tree();
    let announced =
        tree.keys().into_iter().any(|key| tree.role_of(key) == Some(craft::ui::contract::Role::STATUS) && tree.name_of(key) == Some(message));
    assert!(announced, "the restored selection is announced after view synchronization");
    assert!(!rig.app().ui.gradient_panel.location_restored, "drawing consumes the notification once");
}

/// A stop lost while the panel was closed is announced when the panel opens: its first pass measures the panel before
/// it draws it, and the measuring run leaves the notification to the drawing one.
#[test]
fn a_stop_lost_with_the_panel_closed_is_announced_when_it_opens() {
    let app = lost_in_a_joined_preview(four_stops(), 1, moved_and_recolored());
    assert!(app.ui.gradient_panel.location_lost, "the loss waits for a panel pass");
    let rig = Rig::new(app);
    let message = tl!("The stop was changed by another edit. No stop is selected.");
    let tree = rig.fixture.tree();
    let said = |key| tree.role_of(key) == Some(craft::ui::contract::Role::STATUS) && tree.name_of(key) == Some(message);
    assert!(tree.keys().into_iter().any(said), "the lost stop is announced");
    assert!(!rig.app().ui.gradient_panel.location_lost, "drawing consumes the notification once");
}

/// Removing a Location gesture that joined another edit's preview keeps the original selection until that preview
/// ends: canceling it keeps the original stop, and committing it selects the moved stop.
#[test]
fn a_removed_location_gesture_in_a_joined_preview_waits_for_its_owner() {
    for owner_cancels in [true, false] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        end_removed_location_scrub(&mut app, &[GestureId::default()]);
        assert!(app.session.in_interaction(), "the other edit's preview stays open");
        assert_eq!(app.session.selected_stop(), Some(1), "the original stop stays selected while that preview is open");
        if owner_cancels {
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), Some(1), "canceling keeps the original 40 percent stop, not its 60 percent neighbor");
        } else {
            app.session.commit_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), Some(2), "committing selects the moved stop");
        }
    }
}

/// A Location scrub in a joined preview moves the stop the field shows even when another edit left the selected
/// index past the end of the stops.
#[test]
fn a_location_scrub_moves_the_shown_stop_when_the_selected_index_is_out_of_bounds() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 3})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(100.0, &[20.0]), true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(100.0)), Some(20.0)));
    apply_location(&mut app, &end, true);
    let removed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#000000"},
        {"offset": 0.4, "color": "#808080"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": removed})).unwrap();
    assert_eq!(app.session.selected_stop(), Some(3), "the selected index is past the end of the three stops");
    assert_eq!(shown_stop(&app, &fill(&app).gradient.stops), Some(1), "the field shows the moved black stop");
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(20.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(50.0)));
    apply_location(&mut app, &events, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (40.0, "#808080".to_owned()), (50.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the shown black stop moves to 50 percent");
}

/// A deferred loss report is dropped when a stop is selected again before the next pass.
#[test]
fn a_deferred_location_loss_is_not_reported_after_a_new_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    app.session.commit_interaction().unwrap();
    end_removed_location_scrub(&mut app, &[GestureId::default()]);
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    assert!(!end_lost_location_scrub(&mut app), "the next pass does not report a loss");
}

/// A removed Location gesture whose kept preview lost its stop reports the cleared selection in the next pass.
#[test]
fn a_removed_location_gesture_reports_its_lost_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    app.session.commit_interaction().unwrap();
    end_removed_location_scrub(&mut app, &[GestureId::default()]);
    assert_eq!(app.session.selected_stop(), None, "no stop is selected");
    assert!(end_lost_location_scrub(&mut app), "the next pass reports the loss");
}

/// After a Location rollback, the ramp and fields show the selected stop in another edit's preview.
#[test]
fn a_rolled_back_location_scrub_shows_the_same_stop_in_the_ramp_and_fields() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    apply_location(&mut rig.app(), &location_gesture(40.0, &[70.0, 80.0]), true);
    rig.app().session.cancel_interaction().unwrap();
    rig.app().begin_interaction("Other edit").unwrap();
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let stops = fill(&rig.app()).gradient.stops;
    assert_eq!(shown_stop(&rig.app(), &stops), Some(1), "the ramp uses the session's selection before the fields retire stale tracking");
    rig.fixture.frame(vec![]);
    assert_eq!(rig.app().session.selected_stop(), Some(1), "the other preview keeps the session's selected stop");
    assert_eq!(rig.number("Location"), Some(40.0), "the fields show the session's selected stop in the other preview");
    let marked = |name: &str| rig.fixture.tree().selected_of(rig.target(name).node) == Some(true);
    assert_eq!(
        (marked("Color stop 2 of 4"), marked("Color stop 3 of 4")),
        (true, false),
        "the ramp marks the same stop the fields show in the first frame after rollback"
    );
}

// PLAN: assumed color-w10's Swatches panel: each swatch tile is named by its swatch's name and drags a `PanelDrag::Paint` with `params {swatch}` (wg.S7).
/// The Gradient panel over the Swatches panel, which fills the room under it: a swatch tile dragged onto the slider is
/// a real drop.
fn with_swatches(app: &mut VectorcraftApp, ui: &mut Ui) {
    Stack::new().show(ui, |ui, _| {
        show(app, ui);
        super::super::swatches::show(app, ui);
    });
}

/// The Gradient Fill thumbnail dragged onto the Swatches panel adds the gradient as a new swatch,
/// without its placement, and leaves the fill as it was.
#[test]
fn the_gradient_fill_thumbnail_drags_onto_the_swatches_panel() {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("swatch.new", json!({"name": "Drop Red", "color": "#ff0000"})).unwrap();
    let gradients = |app: &VectorcraftApp| -> Vec<GradientPaint> {
        let doc = &app.session.active().unwrap().doc;
        doc.swatches_iter()
            .filter_map(|w| match &w.paint {
                Paint::Gradient(g) => Some((**g).clone()),
                _ => None,
            })
            .collect()
    };
    let mut rig = Rig::with(app, with_swatches);
    let before = fill(&rig.app());
    let count = gradients(&rig.app()).len();
    rig.drag(rig.at("Gradient Fill"), rig.swatch("Drop Red"));
    let after = gradients(&rig.app());
    assert_eq!(after.len(), count + 1, "the drop adds one gradient swatch");
    let added = after.iter().find(|g| g.gradient == before.gradient).expect("a swatch of the dragged gradient");
    assert!(added.geom.is_none(), "a gradient swatch carries no placement");
    assert_eq!(fill(&rig.app()), before);
}

/// A swatch tile dropped on the slider between two stops adds a stop of its colour; dropped on a
/// stop it recolours it. A spot swatch dropped on a stop links it: editing the swatch recolours
/// the stop.
#[test]
fn a_dropped_swatch_adds_or_recolours_a_stop() {
    let mut app = app(json!({"gradient": {}}));
    app.run("swatch.new", json!({"name": "Drop Red", "color": "#ff0000"})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    let mut rig = Rig::with(app, with_swatches);
    let (a, b) = (rig.at("Color stop 1 of 2"), rig.at("Color stop 2 of 2"));
    rig.drag(rig.swatch("Drop Red"), pos2((a.x + b.x) / 2.0, a.y));
    assert_eq!(hexes(&rig.app()), ["#ffffff", "#ff0000", "#000000"]);
    rig.drag(rig.swatch("Drop Red"), rig.at("Color stop 3 of 3"));
    assert_eq!(hexes(&rig.app()), ["#ffffff", "#ff0000", "#ff0000"]);
    rig.drag(rig.swatch("Ink"), rig.at("Color stop 1 of 3"));
    let st = fill(&rig.app()).gradient.stops[0].clone();
    assert_eq!((st.swatch.as_deref(), st.tint, st.color.to_hex()), (Some("Ink"), 1.0, "#cc0066".to_string()));
    rig.app().run("swatch.edit", json!({"name": "Ink", "color": "#0066cc"})).unwrap();
    assert_eq!(hexes(&rig.app())[0], "#0066cc");
}

/// While a plug-in run holds the documents, a swatch dropped on a stop or between two is refused: the stops stay and
/// the refusal shows in the status line.
#[test]
fn a_refused_drop_on_the_slider_shows_its_error() {
    let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
    let app = crate::tests::plugin_runs::held_by_a_run(|app| {
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("paint.setFill", json!({"gradient": {}})).unwrap();
        app.run("swatch.new", json!({"name": "Drop Red", "color": "#ff0000"})).unwrap();
    });
    let mut rig = Rig::with(app, with_swatches);
    let (a, b) = (rig.at("Color stop 1 of 2"), rig.at("Color stop 2 of 2"));
    for (place, to) in [("on a stop", b), ("between two stops", pos2((a.x + b.x) / 2.0, a.y))] {
        rig.app().status("");
        rig.drag(rig.swatch("Drop Red"), to);
        let status = rig.app().ui.status.clone();
        assert_eq!(status, busy, "{place}: the refusal shows");
        assert_eq!(hexes(&rig.app()), ["#ffffff", "#000000"], "{place}: the stops stay");
    }
}

/// A color linked to a spot swatch, dragged onto the slider in its own document, links the stop to that swatch. In
/// another document it links no stop, even where a swatch there has the same name and another color.
#[test]
fn a_linked_color_from_another_document_links_no_stop() {
    let mut app = app(json!({"gradient": {}}));
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "spot": true})).unwrap();
    let source = app.session.active().map(|st| (st.uid, st.reverts));
    let red = Color::from_hex("#ff0000").unwrap();
    let drag = PanelDrag::paint_from(Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 }, source);
    assert_eq!(drag_link(&app, &drag), Some(("Ink".to_string(), 1.0)), "linked in its own document");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true})).unwrap();
    assert_eq!(drag_link(&app, &drag), None, "another document's Ink is another color");
}

/// In a CMYK document a colour dropped on the slider of an RGB gradient keeps its model, as the
/// gradient's other stops do.
#[test]
fn a_color_dropped_on_the_ramp_keeps_its_model_in_a_cmyk_document() {
    let mut app = app(json!({"gradient": {}}));
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let rgb = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": rgb}, "keepModel": true})).unwrap();
    app.run("swatch.new", json!({"name": "Drop Red", "color": "#ff0000", "keepModel": true})).unwrap();
    let mut rig = Rig::with(app, with_swatches);
    let (a, b) = (rig.at("Color stop 1 of 2"), rig.at("Color stop 2 of 2"));
    rig.drag(rig.swatch("Drop Red"), pos2((a.x + b.x) / 2.0, a.y));
    let stops: Vec<Color> = fill(&rig.app()).gradient.stops.iter().map(|s| s.color).collect();
    assert_eq!(stops, [Color::WHITE, Color::rgb(1.0, 0.0, 0.0), Color::BLACK]);
}

/// In a CMYK document the Gradient Fill box, the slider and the selected stop's swatch show an out-of-gamut stop as its
/// nearest CMYK reproduction, and so do the gradient swatches menu and the Presets picker. The gradient keeps its
/// colors.
#[test]
fn a_cmyk_documents_gradient_shows_printable_colors() {
    use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};

    let (blue, green) = (Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0));
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#ffffff"}]);
    // Everything that shows the selected stop's color in an RGB document.
    let previews = {
        let mut app = app(json!({"gradient": {"stops": stops}}));
        app.run("gradient.selectStop", json!({"index": 0})).unwrap();
        previews_of(&mut Panel::new(app, show), blue)
    };
    assert!(previews > 0, "an RGB document shows the blue itself");
    let mut app = cmyk_app_with_rgb_stops(&stops);
    let ramp = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#00ff00"}]);
    app.run("swatch.new", json!({"name": "Vivid Ramp", "gradient": {"stops": ramp}, "keepModel": true})).unwrap();
    let soft = app.session.gradient_preset("Soft Spectrum").unwrap().gradient.stops;
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let stored = fill(&app);
    let mut panel = Panel::new(app, show);
    assert_shown_printable(&mut panel, blue, previews);

    panel.click("Gradient swatches");
    panel.frame();
    assert!(panel.shows("Vivid Ramp"), "the menu is open");
    assert_shown_printable(&mut panel, green, 1);
    panel.key(Key::Escape, Modifiers::NONE);

    panel.click("Presets");
    panel.frame();
    assert!(panel.shows("Soft Spectrum"), "the picker is open");
    let outside =
        soft.iter().map(|s| s.color).find(|c| indicator_color(&panel.app(), *c).to_hex() != c.to_hex()).expect("an out-of-gamut preset stop");
    let printable = indicator_color(&panel.app(), outside);
    assert!(previews_of(&mut panel, printable) > 0, "the preset's preview shows the printable color");
    assert_eq!(previews_of(&mut panel, outside), 0, "no preview shows the preset's stored color");
    assert_eq!(fill(&panel.app()), stored, "the gradient keeps its colors");
}

/// In a CMYK document the swatch of a freeform gradient's selected point shows its out-of-gamut color as the nearest
/// CMYK reproduction, and the point keeps it.
#[test]
fn a_cmyk_documents_freeform_point_shows_its_printable_color() {
    use crate::tests::panel_harness::{Panel, assert_shown_printable};

    let blue = Color::rgb8(0, 0, 255);
    let mut app = cmyk_app_with_rgb_stops(&json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]));
    app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    assert_eq!(recolor_selected(&mut app, blue, &json!({"swatch": "Vivid Blue"})), Ok(true));
    let mut panel = Panel::new(app, show);
    assert_shown_printable(&mut panel, blue, 1);
    assert_eq!(fill(&panel.app()).freeform.map(|f| f.points[1].color), Some(blue), "the point keeps its color");
}

#[test]
fn the_stop_eyedropper_arms_the_eyedropper_for_the_stop() {
    let dropper = "Eyedropper: click the art to sample the stop's colour";
    let mut app = app(json!({"gradient": {}}));
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    assert!(rig.fixture.by_label("#FFFFFF").is_some(), "the stop's colour row");
    rig.click(dropper);
    {
        let app = rig.app();
        assert_eq!((app.session.tool_id(), app.session.tool_options()), ("eyedropper", json!({"stop": "gradient", "brushKeyColor": false})));
    }
    assert_eq!(rig.fixture.tree().toggled_of(rig.target(dropper).node), Some(Mixed::Same(true)));
    // Clicking the pressed button leaves the stop pick armed.
    rig.click(dropper);
    assert_eq!(rig.app().session.tool_options()["stop"], "gradient");
}

#[test]
fn the_stop_eyedropper_replaces_an_armed_paint_pick() {
    let mut app = app(json!({"gradient": {}}));
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    arm_eyedropper(&mut app, "paint", None);
    assert_eq!(app.session.tool_options()["paint"], "selection");

    let mut rig = Rig::new(app);
    let dropper = "Eyedropper: click the art to sample the stop's colour";
    assert_eq!(rig.fixture.tree().toggled_of(rig.target(dropper).node), Some(Mixed::Same(false)));
    rig.click(dropper);
    let options = rig.app().session.tool_options();
    assert_eq!(options["stop"], "selection");
    assert!(options.get("paint").is_none());
}

/// #8024: Escape ends the stop eyedropper's pick and returns to the Gradient tool. The stop keeps
/// its color and the selection stays.
#[test]
fn escape_ends_the_stop_eyedropper_and_returns_to_the_gradient_tool() {
    let mut app = app(json!({"gradient": {}}));
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let (paint, selected) = (current(&app), app.session.active().unwrap().selection.objects.clone());
    stop_eyedropper(&mut app);
    let ctx = crate::testing::ui_context();
    let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![escape]);
    assert_eq!(app.session.tool_id(), "gradient");
    assert_eq!(current(&app), paint, "the stop keeps its color");
    assert_eq!(app.session.active().unwrap().selection.objects, selected, "the selection stays");
}

/// The selected stop as the Color panel and the Gradient tool show it: the Color panel's stop index and color, and the
/// colors of the stop handles the tool marks as selected.
fn stop_shown_elsewhere(app: &mut VectorcraftApp) -> (Option<(usize, String)>, Vec<String>) {
    let panel = match crate::panels::color::target_now(app) {
        crate::panels::color::Target::Stop { index, color, .. } => Some((index, color.to_hex())),
        _ => None,
    };
    let view = app.view_info();
    let handles = app
        .session
        .overlays(view)
        .into_iter()
        .filter_map(|o| match o {
            vectorcraft_tools::Overlay::Swatch { color, selected: true, .. } => Some(format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])),
            _ => None,
        })
        .collect();
    (panel, handles)
}

/// The moved gray stop, shown at index 2 by the Color panel and marked by the Gradient tool.
fn moved_gray() -> (Option<(usize, String)>, Vec<String>) {
    (Some((2, "#808080".to_owned())), vec!["#808080".to_owned()])
}

/// While a Location scrub moves the selected stop past its neighbor, the Color panel and the Gradient tool's handles
/// show the moved stop, not the neighbor now at its old index, and they keep showing it after the release.
#[test]
fn the_color_panel_and_the_gradient_tool_follow_a_location_scrub_past_a_neighbor() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    rig.app().run("tool.select", json!({"tool": "gradient"})).unwrap();
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    assert_eq!(hexes(&rig.app())[2], "#808080", "the preview has the stop past its neighbor");
    assert_eq!(stop_shown_elsewhere(&mut rig.app()), moved_gray(), "during the scrub");
    rig.fixture.release_at(at + vec2(40.0, 0.0));
    rig.fixture.settle();
    assert_eq!(stop_shown_elsewhere(&mut rig.app()), moved_gray(), "after the release");
    assert_eq!(rig.app().session.selected_stop(), Some(2), "the moved stop is selected after the release");
}

/// A Location gesture canceled after its preview moved the stop past its neighbor leaves the Color panel and the
/// Gradient tool on the stop at its original index again.
#[test]
fn a_canceled_location_gesture_puts_the_color_panel_and_the_gradient_tool_back_on_the_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("tool.select", json!({"tool": "gradient"})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert_eq!(stop_shown_elsewhere(&mut app), moved_gray(), "during the gesture");
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    let back = (Some((1, "#808080".to_owned())), vec!["#808080".to_owned()]);
    assert_eq!(stop_shown_elsewhere(&mut app), back, "after the cancel");
}

/// A canvas press commits the Location preview and samples into the stop shown on hover. Settling the
/// Location gesture keeps that selection and adds no undo step.
#[test]
fn an_eyedropper_canvas_press_samples_into_the_stop_shown_by_a_location_preview() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    let target: Vec<_> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": target})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    stop_eyedropper(&mut app);

    crate::tests::taskbar::on_canvas(&mut app, |rig| {
        rig.fx.settle();
        apply_location(&mut rig.app(), &location_gesture(40.0, &[80.0]), true);
        assert_eq!(rig.app().session.shown_stop(), Some(2), "hover shows the moved stop");
        assert_eq!(rig.app().session.selected_stop(), Some(1), "the preview keeps the starting selection");
        assert_eq!(hexes(&rig.app())[2], "#808080");
        assert!(rig.app().session.active().unwrap().interaction.as_ref().unwrap().keep_on_switch);
        let at = rig.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(30.0, 30.0));
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        rig.fx.frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        assert!(rig.app().canvas.committed_preview, "the canvas press commits the field preview");
        assert_eq!(rig.app().session.selected_stop(), Some(2), "the press keeps the moved stop selected");
        assert_eq!(hexes(&rig.app()), ["#ffffff", "#404040", "#ff0000", "#000000"], "only the moved stop takes the sample");
        let undo = rig.app().session.doc().unwrap().history.undo.len();
        assert!(!end_lost_location_scrub(&mut rig.app()));
        let mut end = EditEvents::new();
        end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
        apply_location(&mut rig.app(), &end, true);
        assert!(rig.app().ui.gradient_panel.location_scrub.is_none(), "the settled gesture clears its tracking");
        assert_eq!(rig.app().session.selected_stop(), Some(2), "settling keeps the sampled stop selected");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo, "settling adds no undo step");
        rig.fx.release_at(at);
    });
}

/// A swatch applied to the selected stop while a Location gesture's preview has moved it past its neighbor recolors
/// the moved stop, not the neighbor now at its old index.
#[test]
fn a_swatch_applied_during_a_location_gesture_recolors_the_moved_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert_eq!(recolor_selected(&mut app, Color::from_hex("#ff0000").unwrap(), &json!({})), Ok(true));
    assert_eq!(hexes(&app), ["#ffffff", "#404040", "#ff0000", "#000000"], "the moved stop takes the color");
}

/// Selecting the neighbor at a joined Location scrub's starting index ends its tracking and keeps all panels and the
/// Gradient tool on the selected neighbor. The old gesture's remaining events leave the preview and selection alone.
#[test]
fn selecting_a_neighbor_ends_the_location_gesture_and_shows_the_selected_stop_everywhere() {
    for settle in [false, true] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("tool.select", json!({"tool": "gradient"})).unwrap();
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        assert_eq!(stop_shown_elsewhere(&mut app), moved_gray(), "during the gesture");
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let stops = fill(&app).gradient.stops;
        assert_eq!(shown_stop(&app, &stops), Some(1), "the Gradient panel immediately shows the selected neighbor");
        let selected = (Some((1, "#404040".to_owned())), vec!["#404040".to_owned()]);
        assert_eq!(stop_shown_elsewhere(&mut app), selected, "the Color panel and Gradient tool show the neighbor");
        if settle {
            assert!(!end_lost_location_scrub(&mut app), "the explicit selection is not a lost stop");
        }
        let mut events = EditEvents::new();
        events.push(EditEvent::update(GestureId::default(), Some(90.0)));
        events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0)));
        apply_location(&mut app, &events, true);
        assert_eq!(fill(&app).gradient.stops, stops, "the old gesture's events leave the stops alone");
        assert_eq!(app.session.selected_stop(), Some(1), "the explicit selection stays");
        assert_eq!(shown_stop(&app, &stops), Some(1));
        assert_eq!(stop_shown_elsewhere(&mut app), selected);
        assert!(app.session.in_interaction(), "the joined preview stays open for its owner");
        assert!(app.ui.gradient_panel.location_scrub.is_none(), "the old gesture's Commit drops its tracking");
    }
}

/// Selecting a neighbor retires a Location gesture, whose own preview ends on its Commit or Cancel.
#[test]
fn selecting_a_neighbor_ends_the_location_gestures_own_preview_on_commit_or_cancel() {
    for cancel in [false, true] {
        for settle in [false, true] {
            let mut app = app(json!({"gradient": {"stops": four_stops()}}));
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            app.run("tool.select", json!({"tool": "gradient"})).unwrap();
            let before = fill(&app).gradient.stops;
            let undo = app.session.doc().unwrap().history.undo.len();
            apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
            assert_eq!(stop_shown_elsewhere(&mut app), moved_gray());
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            let moved = fill(&app).gradient.stops;
            let selected = (Some((1, "#404040".to_owned())), vec!["#404040".to_owned()]);
            assert_eq!(stop_shown_elsewhere(&mut app), selected);
            if settle {
                assert!(!end_lost_location_scrub(&mut app), "the explicit selection is not a lost stop");
            }
            let mut events = EditEvents::new();
            events.push(EditEvent::update(GestureId::default(), Some(90.0)));
            if cancel {
                events.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
            } else {
                events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0)));
            }
            apply_location(&mut app, &events, true);
            assert!(!app.session.in_interaction(), "the gesture closes its own preview");
            assert!(app.ui.gradient_panel.location_scrub.is_none());
            assert_eq!(app.session.selected_stop(), Some(1), "the explicit selection stays");
            if cancel {
                assert_eq!(fill(&app).gradient.stops, before, "cancel restores the original stops");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "cancel adds no undo step");
            } else {
                assert_eq!(fill(&app).gradient.stops, moved, "retired updates and the final value do not move the stop");
                assert_eq!(stop_shown_elsewhere(&mut app), selected);
                assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the move is one undo step");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(fill(&app).gradient.stops, before, "one undo restores the original stops");
            }
        }
    }
}

/// While a preview shows no stop, the Color panel edits the first stop, as it does with no stop selected, not the
/// stop selected before the preview.
#[test]
fn a_preview_showing_no_stop_puts_the_color_panel_on_the_first_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    assert!(matches!(crate::panels::color::target_now(&app), crate::panels::color::Target::Stop { index: 2, .. }));
    app.begin_interaction("Gradient").unwrap();
    assert!(app.session.preview_stop(None));
    assert!(matches!(crate::panels::color::target_now(&app), crate::panels::color::Target::Stop { index: 0, .. }));
}

/// Removing a Location field after selecting a neighbor commits the gesture's own preview and keeps the explicit selection.
#[test]
fn selecting_a_neighbor_ends_the_location_gestures_own_preview_on_removal() {
    for settle in [false, true] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let undo = app.session.doc().unwrap().history.undo.len();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        let moved = fill(&app).gradient.stops;
        assert_ne!(moved, before, "the scrub moves the stop");
        assert!(app.session.in_interaction(), "the gesture's preview is open");
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        if settle {
            assert!(!end_lost_location_scrub(&mut app), "the explicit selection is not a lost stop");
        }
        end_removed_location_scrub(&mut app, &[GestureId::default()]);
        assert!(!app.session.in_interaction(), "removal closes the gesture's own preview");
        assert!(app.ui.gradient_panel.location_scrub.is_none(), "removal drops the gesture's tracking");
        assert_eq!(app.session.selected_stop(), Some(1), "the explicit selection stays");
        assert_eq!(fill(&app).gradient.stops, moved, "removal keeps the moved stops");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the move is one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fill(&app).gradient.stops, before, "one undo restores the original stops");
    }
}

/// Selecting a neighbor during a Location scrub keeps that selection when another command commits the scrub's preview
/// before the next panel pass, whether the pass, the gesture's removal or its last events settle it.
#[test]
fn selecting_a_neighbor_survives_a_commit_from_another_command() {
    for settle in 0..3 {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        let moved = fill(&app).gradient.stops;
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("edit.clearHistory", json!({})).unwrap();
        assert!(!app.session.in_interaction(), "clearing history commits the Location preview");
        match settle {
            0 => assert!(!end_lost_location_scrub(&mut app), "the explicit selection is not a lost stop"),
            1 => crate::edits::end_removed(&mut app, &[GestureId::default()]),
            _ => {
                let mut events = EditEvents::new();
                events.push(EditEvent::update(GestureId::default(), Some(90.0)));
                events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0)));
                apply_location(&mut app, &events, true);
            }
        }
        assert_eq!(app.session.selected_stop(), Some(1), "the explicit selection stays");
        assert_eq!(fill(&app).gradient.stops, moved, "the committed stops stay");
    }
}

/// Covers an earlier gesture's preview that shows the selected stop moved past its neighbor.
#[test]
fn a_location_scrub_during_a_preview_showing_a_moved_stop_tracks_that_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Gradient").unwrap();
    let mut moved = four_stops();
    moved[1]["offset"] = json!(0.7);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    assert!(app.session.preview_stop(Some(2)));
    apply_location(&mut app, &location_gesture(70.0, &[80.0, 90.0]), true);
    let scrub = scrub_of(&app).expect("the scrub tracks the selected stop while moving the shown stop");
    assert_eq!((scrub.from, scrub.start, scrub.at), (1, 2, 2));
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (90.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(1)), "successive scrub updates move the shown gray stop");
    assert_eq!(app.session.shown_stop(), Some(2));
    assert!(app.session.in_interaction(), "the joined preview stays open");
}

/// A Color drag on the stop an open Location gesture moved past its neighbor recolors that stop on every update, and
/// the panel's passes between the updates keep finding the recolored stop instead of treating it as lost.
#[test]
fn a_color_drag_during_a_location_gesture_keeps_recoloring_the_moved_stop() {
    use crate::panels::color::{Target as ColorTarget, apply as apply_color, target_now};
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert_eq!(app.session.shown_stop(), Some(2), "the gray stop moved past its neighbor");
    for (hex, phase) in [("#ff0000", Live::Dragging), ("#00ff00", Live::Dragging), ("#0000ff", Live::Released)] {
        assert!(!end_lost_location_scrub(&mut app), "the panel's pass finds the moved stop before {hex}");
        let tgt = target_now(&app);
        assert!(matches!(tgt, ColorTarget::Stop { index: 2, .. }), "the drag targets the moved stop before {hex}");
        apply_color(&mut app, &tgt, Color::from_hex(hex).unwrap(), phase, false);
    }
    let hexes: Vec<String> = fill(&app).gradient.stops.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(hexes, ["#ffffff", "#404040", "#0000ff", "#000000"], "only the moved stop takes the drag's colors");
}

/// A replacement that has not written cannot cancel a later edit after its inherited opener disappears.
#[test]
fn a_replacement_location_scrub_leaves_a_continued_preview_open() {
    for ending in ["commit", "cancel", "failed preview"] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let original = fill(&app).gradient;
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        let replacement = GestureId::new(1);
        let mut events = EditEvents::new();
        events.push(EditEvent::begin(replacement, Mixed::Same(Some(80.0)), "Location".into(), None));
        apply_location(&mut app, &events, true);
        let continued = json!({"stroke": false, "angle": 45.0, "stops": [
            {"offset": 0, "color": "#ffffff"},
            {"offset": 0.6, "color": "#404040"},
            {"offset": 0.8, "color": "#808080"},
            {"offset": 1, "color": "#000000"}
        ]});
        app.session.preview("paint.editGradient", &continued).unwrap();
        if ending == "failed preview" {
            assert!(app.session.preview("paint.editGradient", &json!({"angle": "invalid"})).is_err());
        }
        let shown = fill(&app).gradient;
        let undo = app.session.doc().unwrap().history.undo.len();
        crate::edits::end_removed(&mut app, &[GestureId::default()]);
        let mut events = EditEvents::new();
        events.push(EditEvent::cancel(replacement, CancelReason::Escape, None));
        apply_location(&mut app, &events, true);
        assert!(app.session.in_interaction(), "the replacement's cancel leaves the continued preview open");
        assert_eq!(fill(&app).gradient, shown, "the continued preview is unchanged");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "the replacement adds no step");
        if ending != "commit" {
            app.session.cancel_interaction().unwrap();
            assert_eq!(fill(&app).gradient, original, "the continuing edit can still cancel");
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), Some(1), "canceling restores the original stop selection");
        } else {
            app.session.commit_interaction().unwrap();
            assert_eq!(fill(&app).gradient, shown, "the continuing edit can still commit");
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), Some(2), "committing selects the moved stop");
        }
    }
}

/// Retained Location tracking settles through the normal app sync while the Gradient panel stays closed.
#[test]
fn a_removed_location_scrub_settles_without_drawing_its_panel() {
    for ending in ["commit", "cancel", "failed preview"] {
        for newer in [None, Some(0), Some(1)] {
            let mut app = app(json!({"gradient": {"stops": four_stops()}}));
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
            let stops = fill(&app).gradient.stops;
            app.session.preview("paint.editGradient", &json!({"angle": 45.0, "stops": stops_json(&stops)})).unwrap();
            crate::edits::end_removed(&mut app, &[GestureId::default()]);
            app.sync_views();
            assert!(app.session.in_interaction(), "sync leaves the continuing preview open");
            assert_eq!(app.session.selected_stop(), Some(1), "stored selection waits for the preview to end");
            if let Some(index) = newer {
                app.run("gradient.selectStop", json!({"index": index})).unwrap();
            }
            match ending {
                "commit" => app.session.commit_interaction().unwrap(),
                "cancel" => app.session.cancel_interaction().unwrap(),
                _ => {
                    assert!(app.session.preview("paint.editGradient", &json!({"angle": "invalid"})).is_err());
                    app.session.commit_interaction().unwrap();
                }
            }
            app.sync_views();
            let expected = newer.unwrap_or(if ending == "commit" { 2 } else { 1 });
            assert_eq!(app.session.selected_stop(), Some(expected), "{ending}: settlement preserves newer selections and rollback");
            assert!(
                matches!(crate::panels::color::target_now(&app), crate::panels::color::Target::Stop { index, .. } if index == expected),
                "the Color panel immediately targets the settled stop"
            );
        }
    }
}

/// Scope rollback of a tool-paint preview remembers cancellation even after a replacement Location gesture writes.
#[test]
fn a_replacement_tool_paint_location_scrub_keeps_selection_after_scope_rollback() {
    for joined in [false, true] {
        for ending in ["cancel", "accept", "failed preview"] {
            let mut app = app(json!({"gradient": {"stops": four_stops()}}));
            app.select_tool("shapeBuilder");
            app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            if joined {
                app.session.begin_undo_group();
            }
            let scope = app.session.begin_undo_scope().unwrap();
            app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
            let original = current(&app).unwrap().gradient.stops;
            apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
            let id = GestureId::new(1);
            let mut events = EditEvents::new();
            events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
            events.push(EditEvent::update(id, Some(90.0)));
            apply_location(&mut app, &events, true);
            assert_ne!(current(&app).unwrap().gradient.stops, original, "the replacement changes the tool's stops");
            if ending == "failed preview" {
                assert!(app.session.preview("paint.editGradient", &json!({"angle": "invalid"})).is_err());
            }
            app.session.end_undo_scope(scope, ending != "accept");
            if ending == "accept" {
                assert!(app.session.in_interaction(), "accepting leaves the preview open");
                assert_ne!(current(&app).unwrap().gradient.stops, original, "accepting keeps the tentative stops");
                app.session.cancel_interaction().unwrap();
            }
            assert_eq!(app.session.selected_stop(), Some(1), "joined={joined}, {ending}: rollback preserves the starting stop");
            crate::edits::end_removed(&mut app, &[GestureId::default(), id]);
            app.sync_views();
            assert_eq!(current(&app).unwrap().gradient.stops, original, "rollback restores the tool paints");
            assert_eq!(app.session.selected_stop(), Some(1), "removing the replacement preserves the restored stop");
            if joined {
                app.session.end_undo_group(false);
            }
        }
    }
}

/// The temporary ramp marker is refreshed on updates and idle passes without changing stored selection.
#[test]
fn the_color_panel_follows_an_open_ramp_drag() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    for ending in ["release", "commit", "cancel", "continued preview", "failed preview"] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut rig = Rig::new(app);
        let from = rig.at("Color stop 2 of 4");
        let span = rig.at("Color stop 3 of 4").x - from.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        rig.fixture.frame(vec![button(from, true)]);
        for distance in [0.5, 1.5, 1.6] {
            rig.fixture.frame(vec![egui::Event::PointerMoved(from + vec2(span * distance, 0.0))]);
            rig.fixture.frame(vec![]);
            let app = rig.app();
            let Some(StopRef::Color(marker)) = app.ui.gradient_panel.ramp.as_ref().and_then(|r| r.selected) else {
                panic!("the ramp marks a color stop");
            };
            assert_eq!(app.session.selected_stop(), Some(1), "the stored selection waits for release");
            assert_eq!(app.session.shown_stop(), Some(marker), "the preview shows the current ramp marker");
            assert!(
                matches!(crate::panels::color::target_now(&app), crate::panels::color::Target::Stop { index, .. } if index == marker),
                "the Color panel targets the ramp marker"
            );
        }
        if ending == "release" {
            rig.fixture.frame(vec![button(from + vec2(span * 1.6, 0.0), false)]);
            assert!(!rig.app().session.in_interaction(), "release ends the preview");
            assert_eq!(rig.app().session.selected_stop(), Some(2), "release stores the temporary marker");
            continue;
        }
        let mut app = rig.app();
        match ending {
            "commit" => {
                let id = app.ui.gradient_panel.ramp.as_ref().unwrap().id;
                crate::edits::end_removed(&mut app, &[id]);
                assert_eq!(app.session.shown_stop(), Some(2), "commit settles the moved stop");
            }
            "cancel" => {
                app.session.cancel_interaction().unwrap();
                assert_eq!(app.session.shown_stop(), Some(1), "cancel restores the original stop");
            }
            "continued preview" => {
                let stops = fill(&app).gradient.stops;
                app.session.preview("paint.editGradient", &json!({"angle": 45.0, "stops": stops_json(&stops)})).unwrap();
                assert!(app.session.preview_stop(Some(0)));
                drop(app);
                rig.fixture.frame(vec![]);
                let app = rig.app();
                assert!(app.session.in_interaction(), "the continuing preview stays open");
                assert_eq!(app.session.shown_stop(), Some(0), "the continuing edit keeps its temporary marker");
            }
            _ => {
                assert!(app.session.preview("paint.editGradient", &json!({"angle": "invalid"})).is_err());
                drop(app);
                rig.fixture.frame(vec![]);
                let mut app = rig.app();
                assert_ne!(app.session.shown_stop(), Some(2), "a failed preview does not republish the old ramp marker");
                app.session.commit_interaction().unwrap();
                assert_eq!(app.session.shown_stop(), Some(1), "failure restores the original stop");
            }
        }
    }
}

#[test]
fn review_view_sync_keeps_location_restoration_notification() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
    assert!(end_lost_location_scrub(&mut app));
    app.session.cancel_interaction().unwrap();
    app.sync_views();
    assert_eq!(app.session.selected_stop(), Some(1));
    assert!(app.ui.gradient_panel.location_restored, "view sync queues the restored selection announcement");
    app.sync_views();
    assert!(app.ui.gradient_panel.location_restored, "another sync does not consume the notification");
    let ctx = egui::Context::default();
    ctx.run_ui(Default::default(), |ui| announce_location_changes(&mut app, ui)).drop_without_applying_deltas();
    assert!(!app.ui.gradient_panel.location_restored, "drawing the panel consumes the notification once");
    app.sync_views();
    assert!(!app.ui.gradient_panel.location_restored, "later synchronization does not repeat the announcement");
}

#[test]
fn fading_a_stop_keeps_the_other_stops_of_each_selected_ramp() {
    let mut setup = app(json!({"gradient": {"stops": four_stops()}}));
    let first = setup.session.active().unwrap().selection.objects[0];
    setup.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let second = setup.session.active().unwrap().selection.objects[0];
    let second_stops = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.2, "color": "#00ff00", "opacity": 0.75},
        {"offset": 1, "color": "#0000ff"},
    ]);
    setup.run("paint.setFill", json!({"gradient": {"stops": second_stops}})).unwrap();
    setup.run("select.set", json!({"ids": [first.0, second.0]})).unwrap();
    setup.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let ramps = |app: &VectorcraftApp| {
        [first, second].map(|id| match app.session.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
            Paint::Gradient(g) => g.gradient.stops.clone(),
            other => panic!("expected a gradient fill, got {other:?}"),
        })
    };
    let original = ramps(&setup);
    let mut changed = original.clone();
    for stops in &mut changed {
        stops[1].opacity = 0.25;
    }
    let mut rig = Rig::new(setup);
    rig.type_into("Opacity", "25");
    assert_eq!(ramps(&rig.app()), changed);
    assert_eq!(rig.app().session.selected_stop(), Some(1));
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(ramps(&rig.app()), original);
}

/// A Location typed for the selected stop moves that stop of each selected ramp and keeps the other stops, also where
/// the stop passes a neighbor in one ramp only. One undo restores both.
#[test]
fn a_typed_location_moves_the_stop_of_each_selected_ramp() {
    let (app, ids) = two_ramps();
    let original = ramps_of(&app, ids);
    let mut rig = Rig::new(app);
    rig.type_into("Location", "55");
    let moved = with_moved_stops(original.clone(), 0.55);
    assert_ne!(moved[0][1].offset, moved[1][1].offset, "the stop passes a neighbor in one ramp only");
    assert_eq!(ramps_of(&rig.app(), ids), moved);
    let shown = fill(&rig.app()).gradient.stops;
    assert_eq!(rig.app().session.selected_stop(), shown.iter().position(|s| s.offset == 0.55), "the moved stop is selected");
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(ramps_of(&rig.app(), ids), original);
}

/// Each update of a Location scrub moves the stop of each selected ramp from where the scrub began, past neighbors and
/// back, and a color chosen meanwhile recolors that stop only.
#[test]
fn a_location_scrub_moves_and_recolors_the_stop_of_each_selected_ramp() {
    use crate::panels::color::apply as apply_color;
    let (mut app, ids) = two_ramps();
    let original = ramps_of(&app, ids);
    let undo = app.session.doc().unwrap().history.undo.len();
    let id = GestureId::default();
    apply_location(&mut app, &location_gesture(40.0, &[55.0]), true);
    assert_eq!(ramps_of(&app, ids), with_moved_stops(original.clone(), 0.55));
    for (percent, offset) in [(80.0, 0.8), (10.0, 0.1), (55.0, 0.55)] {
        let mut update = EditEvents::new();
        update.push(EditEvent::update(id, Some(percent)));
        apply_location(&mut app, &update, true);
        assert_eq!(ramps_of(&app, ids), with_moved_stops(original.clone(), offset), "at {percent} percent");
    }
    let mut recolored = original.clone();
    for (hex, percent, offset) in [("#ff00ff", 70.0, 0.7), ("#00ffff", 30.0, 0.3)] {
        let color = Color::from_hex(hex).unwrap();
        for stops in &mut recolored {
            stops[1].color = color;
        }
        let target = shown_stop_target(&app);
        apply_color(&mut app, &target, color, Live::Dragging, false);
        let mut update = EditEvents::new();
        update.push(EditEvent::update(id, Some(percent)));
        apply_location(&mut app, &update, true);
        assert_eq!(ramps_of(&app, ids), with_moved_stops(recolored.clone(), offset), "{hex} at {percent} percent");
    }
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(40.0)), Some(55.0)));
    apply_location(&mut app, &end, true);
    assert_eq!(ramps_of(&app, ids), with_moved_stops(recolored, 0.55));
    assert!(!app.session.in_interaction(), "the scrub's end commits its preview");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "the scrub is one undo step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(ramps_of(&app, ids), original);
}

/// A drag keeps one move and one color step, even when the bar skips the first selected gradient.
#[test]
fn repeated_color_previews_replace_the_color_step_after_a_move() {
    for contour_first in [false, true] {
        let (mut app, ids) = two_ramps();
        if contour_first {
            let contour = app.run("shape.rectangle", json!({"x": 130, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
            app.run("paint.editGradient", json!({"kind": "contour", "stops": four_stops(), "stroke": false})).unwrap();
            app.run("select.set", json!({"ids": [contour, ids[0].0, ids[1].0]})).unwrap();
        }
        app.select_tool("gradient");
        let original = ramps_of(&app, ids);
        let at = move_shown_stop(&mut app, &original[0], 1, MOVED_TO, Live::Dragging);
        assert_eq!(at, 1);
        assert_eq!(ramps_of(&app, ids), with_moved_stops(original.clone(), MOVED_TO));
        for hex in ["#ff00ff", "#00ffff", "#008000"] {
            edit_stop(&mut app, at, json!({"color": hex}), true, None, Live::Dragging).unwrap();
            let preview = app.session.doc().unwrap().interaction.as_ref().unwrap().preview.as_ref().unwrap();
            assert_eq!(preview.0, "command.batch");
            let steps = preview.1["commands"].as_array().unwrap();
            assert_eq!(steps.len(), 2, "contour first: {contour_first}, color: {hex}");
            assert_eq!(steps[0]["params"]["countIn"], json!(usize::from(contour_first)));
            assert_eq!(steps[1]["params"]["stop"]["offset"], json!(MOVED_TO));
            let mut expected = original.clone();
            for ramp in &mut expected {
                ramp[1].set_color(Color::from_hex(hex).unwrap(), None);
            }
            assert_eq!(ramps_of(&app, ids), with_moved_stops(expected, MOVED_TO));
        }
    }
}

/// A stop dragged along the slider past its neighbor moves in each selected ramp, which keeps its other stops.
#[test]
fn a_slider_drag_moves_the_stop_of_each_selected_ramp() {
    let (app, ids) = two_ramps();
    let original = ramps_of(&app, ids);
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut rig = Rig::new(app);
    let (from, next) = (rig.at("Color stop 2 of 4"), rig.at("Color stop 3 of 4"));
    rig.drag(from, from + (next - from) * 1.25);
    let shown = fill(&rig.app()).gradient.stops;
    let selected = rig.app().session.selected_stop();
    assert_eq!(selected, Some(2), "the dragged stop is selected past its neighbor");
    assert_eq!(ramps_of(&rig.app(), ids), with_moved_stops(original.clone(), shown[2].offset));
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "the drag is one undo step");
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(ramps_of(&rig.app(), ids), original);
}

/// A marker dragged away and back to its place edits no ramp: the other ramp has that stop, or that midpoint, elsewhere.
#[test]
fn a_marker_dragged_back_to_its_place_leaves_each_selected_ramp_as_it_was() {
    let cases = [
        ("a stop moved along the slider", "Color stop 2 of 4", vec2(30.0, 0.0), (Some(1), None)),
        ("a stop pulled off the slider", "Color stop 2 of 4", vec2(0.0, 300.0), (Some(1), None)),
        ("a diamond", "Midpoint 2", vec2(10.0, 0.0), (None, Some(1))),
    ];
    for (what, marker, by, selected) in cases {
        let (mut app, ids) = two_ramps();
        app.run("paint.editGradient", json!({"ids": [ids[1].0], "stop": {"index": 1, "midpoint": 0.3}, "stroke": false})).unwrap();
        let original = ramps_of(&app, ids);
        let (undo, ran) = (app.session.doc().unwrap().history.undo.len(), app.session.journal.len());
        let mut rig = Rig::new(app);
        let from = rig.at(marker);
        rig.fixture.drag_hold_at(from, by);
        let away = ramps_of(&rig.app(), ids);
        assert!(away[0] != original[0] && away[1] != original[1], "{what}: the drag shows the change in both ramps");

        rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
        assert_eq!(ramps_of(&rig.app(), ids), original, "{what}, held at its place");

        rig.fixture.release_at(from);
        let app = rig.app();
        assert_eq!(ramps_of(&app, ids), original, "{what}, released at its place");
        assert!(!app.session.in_interaction(), "{what}: the release ends the preview");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{what} adds no undo step");
        let edits = app.session.journal.since(ran).iter().filter(|(command, _)| !command.starts_with("gradient.select")).collect::<Vec<_>>();
        assert_eq!(edits, Vec::<&(String, Value)>::new(), "{what} runs no edit");
        assert_eq!((app.session.selected_stop(), app.session.selected_gradient_midpoint()), selected, "{what} stays selected");
    }
}

/// On the slider a click adds a stop, an Alt drag copies one or exchanges its color with that of the stop it ends on, and
/// a drag off the slider removes one. Each selected ramp keeps its other stops, and the gesture is one undo step.
#[test]
fn a_slider_gesture_edits_one_stop_of_each_selected_ramp() {
    type Gesture = fn(&mut Rig);
    type Change = fn(&mut Vec<GradientStop>, f32);
    /// Halfway between the last two stops on the slider.
    fn gap(rig: &Rig) -> Pos2 {
        let (from, to) = (rig.at("Color stop 3 of 4"), rig.at("Color stop 4 of 4"));
        from + (to - from) * 0.5
    }
    fn alt_drag(rig: &mut Rig, to: Pos2) {
        let from = rig.at("Color stop 2 of 4");
        rig.fixture.hold(Modifiers::ALT);
        rig.drag(from, to);
        rig.fixture.hold(Modifiers::NONE);
    }
    let cases: [(&str, Gesture, Change); 4] = [
        (
            "a click",
            |rig| {
                let at = gap(rig);
                rig.fixture.click_at(at).settle();
            },
            |ramp, offset| {
                let (color, opacity) = Gradient::new(GradientKind::Linear, ramp.clone()).sample(offset);
                ramp.insert(3, GradientStop { opacity, ..GradientStop::new(offset, color) });
            },
        ),
        (
            "an Alt drag to a place without a stop",
            |rig| {
                let to = gap(rig);
                alt_drag(rig, to);
            },
            |ramp, offset| {
                let copy = GradientStop { offset, ..ramp[1].clone() };
                ramp.insert(3, copy);
            },
        ),
        (
            "an Alt drag onto the last stop",
            |rig| {
                let to = rig.at("Color stop 4 of 4");
                alt_drag(rig, to);
            },
            |ramp, _| {
                let (dragged, last) = (ramp[1].color, ramp[3].color);
                ramp[1].color = last;
                ramp[3].color = dragged;
            },
        ),
        (
            "a drag off the slider",
            |rig| {
                let from = rig.at("Color stop 2 of 4");
                rig.drag(from, from + vec2(0.0, 300.0));
            },
            |ramp, _| {
                ramp.remove(1);
            },
        ),
    ];
    for (what, gesture, change) in cases {
        let (app, ids) = two_ramps();
        let original = ramps_of(&app, ids);
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut rig = Rig::new(app);
        gesture(&mut rig);
        let fourth = fill(&rig.app()).gradient.stops.get(3).map_or(1.0, |stop| stop.offset);
        let mut expected = original.clone();
        for ramp in &mut expected {
            change(ramp, fourth);
        }
        assert_eq!(ramps_of(&rig.app(), ids), expected, "{what}");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "{what} is one undo step");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(ramps_of(&rig.app(), ids), original, "{what}, undone");
    }
}

/// Insert adds a stop halfway to the next one, and an arrow key in the same pass moves it. The stop of each selected ramp
/// has the color and opacity that the ramp shows where the stop was inserted. That is so when the slider shows one color from
/// the second stop on, and when the minus key selects the second stop in the same pass.
#[test]
fn a_stop_moved_in_the_pass_that_inserts_it_keeps_the_color_of_its_first_place() {
    let key = |key: Key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    let add = [Key::Insert, Key::ArrowRight].map(key).to_vec();
    let step_and_add = [Key::Minus, Key::Insert, Key::ArrowRight].map(key).to_vec();
    for (what, flat, selected, keys) in [
        ("a fade", false, "Color stop 2 of 4", add.clone()),
        ("one color", true, "Color stop 2 of 4", add),
        ("one color, after a step back", true, "Color stop 3 of 4", step_and_add),
    ] {
        let (mut app, ids) = two_ramps();
        app.run("paint.editGradient", json!({"stop": {"index": 2, "opacity": 0.2}})).unwrap();
        if flat {
            for index in [1, 2, 3] {
                let stop = json!({"index": index, "color": "#808080", "opacity": 0.5});
                app.run("paint.editGradient", json!({"ids": [ids[0].0], "stop": stop})).unwrap();
            }
        }
        let original = ramps_of(&app, ids);
        let undo = app.session.doc().unwrap().history.undo.len();
        let stops = fill(&app).gradient.stops;
        assert_eq!(stops, original[0], "{what}: the slider shows the first ramp");
        let from = ((stops[1].offset + stops[2].offset) / 2.0 * 1000.0).round() / 1000.0;
        let to = from + 0.01;
        let mut rig = Rig::new(app);
        rig.click(selected);
        rig.fixture.frame(keys).settle();
        let expected = original.clone().map(|mut ramp| {
            let (color, opacity) = Gradient::new(GradientKind::Linear, ramp.clone()).sample(from);
            let at = ramp.iter().filter(|stop| stop.offset <= to).count();
            ramp.insert(at, GradientStop { opacity, ..GradientStop::new(to, color) });
            ramp
        });
        assert_eq!(ramps_of(&rig.app(), ids), expected, "{what}");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "{what}: the keys are one undo step");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(ramps_of(&rig.app(), ids), original, "{what}: undone");
    }
}

/// A copy, a removal and an exchange of colors on the slider go to the stop that an earlier edit moved in each selected
/// ramp, also when the move gave it another index in one of them.
#[test]
fn a_slider_edit_goes_to_the_stops_that_were_moved_together() {
    type Edit = fn(&mut Vec<ColorStop>);
    type Change = fn(&mut Vec<GradientStop>, usize);
    let cases: [(&str, Edit, Change); 3] = [
        (
            "a copy",
            |stops| {
                let mut copy = stops[1];
                copy.location = 0.8;
                stops.insert(3, copy);
            },
            |ramp, moved| {
                let copy = GradientStop { offset: 0.8, ..ramp[moved].clone() };
                ramp.insert(3, copy);
            },
        ),
        (
            "a removal",
            |stops| {
                stops.remove(1);
            },
            |ramp, moved| {
                ramp.remove(moved);
            },
        ),
        (
            "an exchange of colors",
            |stops| {
                let (first, second) = (stops[0].tag, stops[1].tag);
                stops[0].tag = second;
                stops[1].tag = first;
            },
            |ramp, moved| {
                let (first, second) = (ramp[0].color, ramp[moved].color);
                ramp[0].color = second;
                ramp[moved].color = first;
            },
        ),
    ];
    for (what, edit, change) in cases {
        let (mut app, ids) = two_moved_ramps();
        let original = ramps_of(&app, ids);
        let undo = app.session.doc().unwrap().history.undo.len();
        let g = current(&app).expect("the panel shows a gradient").gradient;
        let mut slider = editor_stops(&shown_stops(&app, &g.stops));
        edit(&mut slider.color);
        let colors = RampColors { spots: None, sampled: &[] };
        write_ramp(&mut app, &g, &g.stops, &slider, &colors, None, Live::Released);
        let mut expected = original.clone();
        for ramp in &mut expected {
            change(ramp, moved_stop(ramp));
        }
        assert_eq!(ramps_of(&app, ids), expected, "{what}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{what} is one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(ramps_of(&app, ids), original, "{what}, undone");
    }
}

/// Each control that edits the stop shown edits the stop that an earlier edit moved with it in the other selected ramp,
/// also when the move gave that one another index. Both ramps keep their other stops.
#[test]
fn a_control_edits_the_stops_that_were_moved_together() {
    use craft::color_ui::ui::ColorPanelCommand;
    use craft::keymap::CommandRef;

    use crate::panels::color::apply as apply_color;
    use crate::panels::color_wheel::{Used, apply_typed, apply_used};
    type Edit = fn(&mut Rig);
    type Change = fn(&mut Vec<GradientStop>, usize);
    fn blue() -> Color {
        Color::from_hex("#0080ff").unwrap()
    }
    fn run(rig: &Rig, command: ColorPanelCommand) {
        rig.app().run(&CommandRef::from(command).id, json!({})).unwrap();
    }
    let cases: [(&str, Edit, Change); _] = [
        (
            "a color picked in the Color panel",
            |rig| {
                let mut app = rig.app();
                let target = shown_stop_target(&app);
                apply_color(&mut app, &target, blue(), Live::Released, false);
            },
            |ramp, moved| ramp[moved].set_color(blue(), None),
        ),
        ("Invert", |rig| run(rig, ColorPanelCommand::Invert), |ramp, moved| ramp[moved].color = ramp[moved].color.invert_keep_model()),
        ("Complement", |rig| run(rig, ColorPanelCommand::Complement), |ramp, moved| ramp[moved].color = ramp[moved].color.complement_keep_model()),
        (
            "a typed color value",
            |rig| {
                let mut app = rig.app();
                let target = shown_stop_target(&app);
                apply_typed(&mut app, &target, blue(), None);
            },
            |ramp, moved| ramp[moved].set_color(blue(), None),
        ),
        (
            "a document color",
            |rig| {
                let mut app = rig.app();
                let target = shown_stop_target(&app);
                apply_used(&mut app, &target, &Used { color: blue(), hex: blue().to_hex(), count: 1, link: None }, false);
            },
            |ramp, moved| ramp[moved].set_color(blue(), None),
        ),
        (
            "a swatch",
            |rig| assert_eq!(recolor_selected(&mut rig.app(), blue(), &json!({})), Ok(true)),
            |ramp, moved| {
                ramp[moved].set_color(blue(), None);
                ramp[moved].opacity = 1.0;
            },
        ),
        ("Opacity", |rig| set_stop_opacity(&mut rig.app(), 1, 0.5, Live::Released).unwrap(), |ramp, moved| ramp[moved].opacity = 0.5),
        ("Location", |rig| rig.type_into("Location", "57"), |ramp, moved| ramp[moved].offset = 0.57),
        (
            "Delete Stop",
            |rig| rig.click("Delete Stop"),
            |ramp, moved| {
                ramp.remove(moved);
            },
        ),
    ];
    for (what, edit, change) in cases {
        let (app, ids) = two_moved_ramps();
        let original = ramps_of(&app, ids);
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut rig = Rig::new(app);
        edit(&mut rig);
        let mut expected = original.clone();
        for ramp in &mut expected {
            change(ramp, moved_stop(ramp));
        }
        assert_ne!(expected[1], original[1], "{what} changes the second ramp");
        assert_eq!(ramps_of(&rig.app(), ids), expected, "{what}");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "{what} is one undo step");
    }
}

/// With nothing selected, a Location scrub moves the stop of the default fill from where the scrub began.
#[test]
fn a_location_scrub_of_the_default_fill_moves_one_stop() {
    let mut app = app(json!({"gradient": {}}));
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0, 70.0, 30.0, 90.0]), true);
    let hexes: Vec<String> = fill(&app).gradient.stops.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(hexes, ["#ffffff", "#404040", "#808080", "#000000"], "only the scrubbed stop moves");
}

/// With an object selected, a Location scrub past a neighbor leaves the default fill with the stops of the art, also
/// when the scrub returns to where it began.
#[test]
fn a_location_scrub_gives_new_art_the_moved_ramp() {
    for (end, order) in [(80.0, ["#ffffff", "#404040", "#808080", "#000000"]), (40.0, ["#ffffff", "#808080", "#404040", "#000000"])] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[70.0, end]), true);
        let mut commit = EditEvents::new();
        commit.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(end)));
        apply_location(&mut app, &commit, true);
        assert!(!app.session.in_interaction(), "the scrub's end commits its preview");
        assert_eq!(hexes(&app), order, "the art after a scrub to {end} percent");
        let Paint::Gradient(default) = &app.session.paint.fill else { panic!("expected a gradient default fill") };
        assert_eq!(default.gradient.stops, fill(&app).gradient.stops, "the default after a scrub to {end} percent");
    }
}

/// A Location scrub in an open preview that reverses the stops of the active fill or stroke moves the stop shown and
/// keeps the reversal.
#[test]
fn a_location_scrub_joins_a_preview_that_reverses_the_stops() {
    for command in ["paint.setFill", "paint.setStroke"] {
        let mut app = app(json!({"color": "#ff0000"}));
        app.run(command, json!({"gradient": {"stops": four_stops()}})).unwrap();
        assert_eq!(app.session.fill_active, command == "paint.setFill");
        let shown = |app: &VectorcraftApp| -> Vec<String> {
            current(app).map(|g| g.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect()).unwrap_or_default()
        };
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"reverse": true})).unwrap();
        assert_eq!(shown(&app), ["#000000", "#404040", "#808080", "#ffffff"], "{command}");
        apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
        assert_eq!(shown(&app), ["#000000", "#808080", "#404040", "#ffffff"], "{command}: the dark stop shown at 40 percent moves");
    }
}

/// Another caller's preview that moves the scrubbed stop elsewhere takes the place of the scrub's move: a color edit then
/// recolors the stop shown at the index it names, also when the last step of that preview repeats the scrub's move.
#[test]
fn a_color_edit_after_another_move_of_the_scrubbed_stop_recolors_the_stop_shown() {
    let step = |index: usize, offset: f64| json!({"stroke": false, "stop": {"index": index, "offset": offset}});
    let batch = json!({"commands": [
        {"command": "paint.editGradient", "params": step(2, 0.9)},
        {"command": "paint.editGradient", "params": step(1, 0.7)},
    ]});
    for (command, params) in [("paint.editGradient", step(1, 0.5)), ("command.batch", batch)] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
        assert_eq!(hexes(&app), ["#ffffff", "#404040", "#808080", "#000000"]);
        app.session.preview(command, &params).unwrap();
        assert_eq!(hexes(&app), ["#ffffff", "#808080", "#404040", "#000000"], "{command}");
        edit_stop(&mut app, 2, json!({"color": "#ff0000"}), true, None, Live::Dragging).unwrap();
        assert_eq!(hexes(&app), ["#ffffff", "#808080", "#ff0000", "#000000"], "{command}");
    }
}

/// A swatch dropped on a stop of the slider recolors that stop of each selected ramp and keeps its other stops.
#[test]
fn a_swatch_dropped_on_a_stop_recolors_it_in_each_selected_ramp() {
    let (mut app, ids) = two_ramps();
    app.run("swatch.new", json!({"name": "Drop Red", "color": "#ff0000"})).unwrap();
    let mut expected = ramps_of(&app, ids);
    let mut rig = Rig::with(app, with_swatches);
    rig.drag(rig.swatch("Drop Red"), rig.at("Color stop 2 of 4"));
    for stops in &mut expected {
        stops[1].set_color(Color::from_hex("#ff0000").unwrap(), None);
        stops[1].opacity = 1.0;
    }
    assert_eq!(ramps_of(&rig.app(), ids), expected);
}

/// A document color, a hex value and an applied swatch recolor the selected stop of each selected ramp and keep its
/// other stops.
#[test]
fn a_chosen_color_recolors_the_stop_of_each_selected_ramp() {
    use crate::panels::color_wheel::{Used, apply_typed, apply_used};
    let (mut app, ids) = two_ramps();
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff8000", "global": true})).unwrap();
    let mut expected = ramps_of(&app, ids);

    let blue = Color::from_hex("#0080ff").unwrap();
    let target = shown_stop_target(&app);
    apply_typed(&mut app, &target, blue, None);
    for stops in &mut expected {
        stops[1].set_color(blue, None);
    }
    assert_eq!(ramps_of(&app, ids), expected, "a typed value keeps each stop's opacity");

    let half = app.session.active().unwrap().doc.tint_paint("Ink", 0.5).unwrap().color().unwrap();
    let used = Used { color: half, hex: half.to_hex(), count: 1, link: Some(("Ink".into(), 0.5)) };
    let target = shown_stop_target(&app);
    apply_used(&mut app, &target, &used, false);
    for stops in &mut expected {
        stops[1].set_color(half, Some(("Ink".into(), 0.5)));
    }
    assert_eq!(ramps_of(&app, ids), expected, "a document color stays linked at its tint");

    let red = Color::from_hex("#c00000").unwrap();
    assert_eq!(recolor_selected(&mut app, red, &json!({})), Ok(true));
    for stops in &mut expected {
        stops[1].set_color(red, None);
        stops[1].opacity = 1.0;
    }
    assert_eq!(ramps_of(&app, ids), expected, "an applied swatch makes each stop opaque");
}

/// A recolor takes the place of an open preview that names another object, whose stop keeps its color.
#[test]
fn a_panel_recolor_replaces_a_preview_targeting_another_object() {
    let (mut app, ids) = two_ramps();
    let [first, second] = ids;
    app.run("select.set", json!({"ids": [first.0]})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let mut expected = ramps_of(&app, ids);

    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"id": second.0, "stop": {"index": 1, "color": "#ff8000"}})).unwrap();
    assert_ne!(ramps_of(&app, ids)[1], expected[1], "the preview changes the unselected object's ramp");

    let red = Color::from_hex("#c00000").unwrap();
    assert_eq!(recolor_selected(&mut app, red, &json!({})), Ok(true));
    expected[0][1].set_color(red, None);
    expected[0][1].opacity = 1.0;
    assert_eq!(ramps_of(&app, ids), expected);
}

/// A Color Wheel opacity drag on the stop a Location gesture moved past its neighbor inside another edit's preview
/// changes that stop on every update, and the panel's passes between the updates keep finding the changed stop.
#[test]
fn an_opacity_drag_in_a_joined_location_preview_keeps_changing_the_moved_stop() {
    use crate::panels::color::{Target as ColorTarget, target_now};
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    assert_eq!(app.session.shown_stop(), Some(2), "the gray stop moved past its neighbor");
    for opacity in [0.75, 0.5, 0.25] {
        assert!(!end_lost_location_scrub(&mut app), "the panel's pass finds the moved stop before {opacity}");
        let tgt = target_now(&app);
        assert!(matches!(tgt, ColorTarget::Stop { index: 2, .. }), "the drag targets the moved stop before {opacity}");
        crate::panels::color_wheel::apply_opacity(&mut app, &tgt, opacity, Live::Dragging);
    }
    let opacities: Vec<f32> = fill(&app).gradient.stops.iter().map(|s| s.opacity).collect();
    assert_eq!(opacities, [1.0, 1.0, 0.25, 1.0], "only the moved stop takes the drag's opacities");
    assert!(app.session.in_interaction(), "the other edit's preview stays open");
}

/// A hex value typed into the Color Wheel for the stop a released Location scrub moved inside another edit's preview
/// recolors that stop and commits the preview, and the recolored stop is selected afterward.
#[test]
fn a_typed_hex_in_a_joined_location_preview_selects_the_recolored_stop() {
    use crate::panels::color::{Target as ColorTarget, target_now};
    let (mut app, _) = released_into_a_joined_preview();
    let tgt = target_now(&app);
    assert!(matches!(tgt, ColorTarget::Stop { index: 2, .. }), "the hex field edits the moved stop");
    crate::panels::color_wheel::apply_typed(&mut app, &tgt, Color::from_hex("#ff0000").unwrap(), None);
    end_lost_location_scrub(&mut app);
    assert!(!app.session.in_interaction(), "the typed value commits the preview");
    assert_eq!(hexes(&app), ["#ffffff", "#404040", "#ff0000", "#000000"], "only the moved stop takes the typed color");
    assert_eq!(app.session.selected_stop(), Some(2), "the recolored stop is selected");
}

/// Picking a linked Document Colors tint for the stop a Location scrub moved commits the joined preview and keeps
/// the recolored stop selected at that tint.
#[test]
fn a_linked_document_color_in_a_joined_location_preview_selects_the_recolored_stop() {
    use crate::panels::color::{Target as ColorTarget, target_now};
    use crate::panels::color_wheel::{Used, apply_used};
    let (mut app, _) = released_into_a_joined_preview();
    let tint = 0.5;
    let color = app.session.active().unwrap().doc.tint_paint("Ink", tint).unwrap().color().unwrap();
    let used = Used { color, hex: color.to_hex(), count: 1, link: Some(("Ink".into(), tint)) };
    assert!(app.session.in_interaction(), "the Location scrub leaves the joined preview open");
    let tgt = target_now(&app);
    assert!(matches!(tgt, ColorTarget::Stop { index: 2, .. }), "the pick targets the moved stop");
    apply_used(&mut app, &tgt, &used, false);
    end_lost_location_scrub(&mut app);
    assert!(!app.session.in_interaction(), "the pick commits the preview");
    assert_eq!(hexes(&app), ["#ffffff", "#404040", used.hex.as_str(), "#000000"], "only the moved stop takes the picked color");
    let stops = fill(&app).gradient.stops;
    assert_eq!(stops[2].swatch.as_deref(), Some("Ink"), "the moved stop keeps the swatch link");
    assert_eq!(stops[2].tint, tint, "the moved stop keeps the swatch tint");
    assert_eq!(app.session.selected_stop(), Some(2), "the recolored stop is selected");
}

/// Failed recolors settle rollback, and recoloring a neighbor never adopts the moved stop's record.
#[test]
fn a_joined_location_recolor_preserves_tracking_only_for_its_target() {
    for outcome in ["open", "commit", "failure", "refused", "neighbor"] {
        let (mut app, _) = released_into_a_joined_preview();
        let index = if outcome == "neighbor" { 1 } else { 2 };
        let result = crate::panels::color::recolor_stop(&mut app, index, |app| {
            if outcome == "refused" {
                return Err("refused".into());
            }
            if outcome == "failure" {
                return super::super::try_live_run(app, "Color", "paint.editGradient", json!({"angle": "invalid"}), Live::Released);
            }
            edit_stop(app, index, json!({"color": "#ff0000"}), true, None, if outcome == "open" { Live::Dragging } else { Live::Released })
        });
        assert_eq!(result.is_err(), matches!(outcome, "failure" | "refused"));
        if matches!(outcome, "open" | "refused") {
            assert!(app.session.in_interaction());
            assert_eq!(app.session.shown_stop(), Some(2), "the open recolor keeps the moved marker");
            assert!(location_scrub_moves(&app, 2), "later updates still find the recolored stop");
        } else {
            assert!(!app.session.in_interaction());
            assert_eq!(app.session.selected_stop(), Some(if outcome == "failure" { 1 } else { 2 }), "{outcome}: settlement follows the correct stop");
        }
    }
}

#[test]
fn a_swatch_only_recolors_one_stop_of_each_selected_run() {
    let mut app = app(json!({"gradient": {}}));
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "ABCD"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    app.run("paint.editGradient", json!({"stops": four_stops()})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#008000", "global": true})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 4}));
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let stops = |app: &VectorcraftApp| {
        app.session
            .proxy_character_paints(false)
            .into_iter()
            .map(|(_, _, paint)| {
                let Paint::Gradient(g) = paint else { panic!("expected gradient") };
                g.gradient.stops.clone()
            })
            .collect::<Vec<_>>()
    };
    let mut expected = stops(&app);
    assert_eq!(expected.len(), 2);
    assert_ne!(expected[0][1..], expected[1][1..]);
    let color = Color::from_hex("#008000").unwrap();
    for stops in &mut expected {
        stops[0].set_color(color, Some(("Ink".into(), 1.0)));
        stops[0].opacity = 1.0;
    }

    assert_eq!(recolor_selected(&mut app, color, &json!({"swatch": "Ink"})), Ok(true));

    assert_eq!(stops(&app), expected);

    let label = format!("Color stop 2 of {}", expected[0].len());
    for stops in &mut expected {
        stops[1].set_color(color, Some(("Ink".into(), 1.0)));
        stops[1].opacity = 1.0;
    }
    let mut rig = Rig::with(app, with_swatches);
    rig.drag(rig.swatch("Ink"), rig.at(&label));
    assert_eq!(stops(&rig.app()), expected);
}

#[test]
fn the_gradient_panel_uses_the_automatic_points_fitted_to_selected_type() {
    let mut app = app(json!({"gradient": {}}));
    let id = app
        .run(
            "text.create",
            json!({
                "x": 20, "y": 100, "text": "ABCDEFGH", "area": {"width": 240, "height": 40}
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.session
        .edit("Text fixture", |doc, _| {
            let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("expected text") };
            let gradient = Gradient::new(GradientKind::Freeform, Gradient::default().stops);
            text.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            Ok(())
        })
        .unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    let (freeform, _) = app.session.proxy_freeform(false).unwrap();
    // The points fit the box of the letters, which is wide enough for more than four of them.
    let last = freeform.points.len() - 1;
    assert!(last >= 4);
    app.run("paint.freeform.selectPoint", json!({"index": last})).unwrap();

    let rig = Rig::new(app);

    assert!(!rig.disabled("Edit the point"));
    assert_eq!(rig.number("Opacity"), Some(100.0));
}

/// Midpoints shows Straight for a gradient without a curve of its own, and picking Smooth sets it in one undo step,
/// leaving the stops and their midpoints as they are.
#[test]
fn the_midpoints_menu_sets_the_curve() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut panel = Panel::new(app(json!({"gradient": {"stops": stops}})), show);
    let before = fill(&panel.app()).gradient;
    let undo = panel.app().session.doc().unwrap().history.undo.len();
    assert_eq!(panel.value_role("Midpoints", Role::COMBO_BOX).as_deref(), Some("Straight"));
    panel.click_role("Midpoints", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.value_role("Midpoints", Role::COMBO_BOX).as_deref(), Some("Smooth"));
    assert_eq!(fill(&panel.app()).gradient, Gradient { midpoints: MidpointCurve::Smooth, ..before });
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1);
}

/// The controls of the captioned settings start at one x.
#[test]
fn the_settings_line_up_after_their_captions() {
    let rig = Rig::new(app(json!({"gradient": {}})));
    let edges = ["Presets", "Method", "Midpoints", "Spread"].map(|name| rig.target(name).rect.left());
    for edge in &edges[1..] {
        assert!((edge - edges[0]).abs() <= 0.5, "{edges:?}");
    }
}

/// The Opacity and Location fields of a stop are beside each other where they fit, and one under the other at one x in
/// a narrow panel, with Delete Stop beside Location at both widths.
#[test]
fn the_stop_fields_stack_in_a_narrow_panel() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    for (width, stacked) in [(420.0, false), (200.0, true)] {
        rig.fixture.room(vec2(width, 1200.0)).settle();
        let [opacity, location, delete] = ["Opacity", "Location", "Delete Stop"].map(|name| rig.target(name).rect);
        assert_eq!(location.top() >= opacity.bottom(), stacked, "at {width}: {opacity:?} {location:?}");
        assert_eq!((location.left() - opacity.left()).abs() <= 0.5, stacked, "at {width}: {opacity:?} {location:?}");
        assert!(delete.left() >= location.right() && delete.y_range().contains(location.center().y), "at {width}: {location:?} {delete:?}");
    }
}

/// The type buttons stay on one line in a narrow panel, where they go under the thumbnail.
#[test]
fn the_type_buttons_keep_one_line_in_a_narrow_panel() {
    let mut rig = Rig::new(app(json!({"gradient": {}})));
    rig.fixture.room(vec2(200.0, 1200.0)).settle();
    let [thumbnail, first, last] = ["Gradient Fill", "Linear Gradient", "Freeform Gradient"].map(|name| rig.target(name).rect);
    assert!((first.top() - last.top()).abs() <= 0.5, "{first:?} {last:?}");
    assert!(first.top() >= thumbnail.bottom(), "{thumbnail:?} {first:?}");
    assert!(last.right() <= 200.0 && (last.width() - first.width()).abs() <= 0.5, "{first:?} {last:?}");
}

/// The two percent fields of a freeform gradient's point have captions.
#[test]
fn the_point_fields_have_captions() {
    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
    let rig = Rig::new(app);
    for name in ["Opacity", "Spread"] {
        let field = rig.target(name).rect;
        let caption = rig.fixture.texts().iter().find(|run| run.text == name).unwrap_or_else(|| panic!("no caption `{name}`")).rect;
        assert!(caption.right() <= field.left() && field.y_range().contains(caption.center().y), "{name}: {caption:?} {field:?}");
    }
}

/// A caption's colon is not part of its control's name.
#[test]
fn a_control_is_named_by_its_caption_without_the_colon() {
    for (caption, name) in [("Type:", "Type"), ("Type\u{a0}:", "Type"), ("类型：", "类型"), ("Direction", "Direction")] {
        assert_eq!(named(caption), name);
    }
}

/// The type buttons have the caption's translation, "Typ" in German, where the word "Type" alone is "Text".
#[test]
fn the_type_buttons_have_the_translation_of_their_caption() {
    use crate::i18n::LangExt as _;
    use crate::tests::panel_harness::Panel;

    crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
    let shown = [show as fn(&mut VectorcraftApp, &mut Ui), type_row].map(|draw| {
        let panel = Panel::new(app(json!({"gradient": {}})), draw);
        [panel.shows("Typ"), panel.shows("Text")]
    });
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(shown, [[true, false]; 2]);
}

/// The Gradient section of Properties names its type buttons by their caption too, and its Draw buttons set the mode.
#[test]
fn the_properties_section_names_type_and_sets_draw() {
    use crate::i18n::LangExt as _;
    use crate::tests::panel_harness::Panel;

    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.select_tool("gradient");
    let mut panel = Panel::new(app, crate::panels::properties::show);
    panel.click("Lines");
    panel.frame();
    assert_eq!(fill(&panel.app()).freeform.unwrap().mode, FreeformMode::Lines);
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
    panel.frame();
    let shown = panel.shows_role("Typ", craft::ui::contract::Role::RADIO_GROUP);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(shown);
}

/// A contour gradient has Distance in place of Spread, and Corners only while it runs outward.
#[test]
fn a_contour_gradient_shows_its_own_settings() {
    use crate::tests::panel_harness::Panel;

    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "contour"})).unwrap();
    app.run("paint.editGradient", json!({"contour": {"direction": "outward"}})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Distance") && panel.shows("Round Corners") && !panel.shows("Spread"));
    assert!(!panel.painted("Distance").is_empty(), "no Distance caption");
    panel.type_into("Distance", "20 pt");
    assert_eq!(fill(&panel.app()).contour().unwrap().distance, 20.0);
    panel.click("Inward");
    panel.frame();
    assert_eq!(fill(&panel.app()).contour().unwrap().direction, ContourDirection::Inward);
    assert!(panel.shows("Distance") && !panel.shows("Round Corners"));
}

/// With no point selected, the fields of a point are blank and dimmed, and so is Delete Point.
#[test]
fn the_point_fields_are_blank_without_a_point() {
    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": null})).unwrap();
    let rig = Rig::new(app);
    for name in ["Opacity", "Spread"] {
        assert!(rig.disabled(name), "{name}");
        assert_eq!(rig.number(name), None, "{name}");
    }
    assert!(rig.disabled("Delete Point"));
}

/// Method, Midpoints and Spread show no single setting while the selected gradients differ in it, and a pick of the one
/// the shown gradient already has sets it on the others too.
#[test]
fn a_pick_reaches_every_gradient_where_the_settings_differ() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let mut setup = app(json!({"gradient": {}}));
    let first = setup.session.active().unwrap().selection.objects[0].0;
    let set = json!({"method": "perceptual", "midpoints": "smooth", "spread": "reflect"});
    setup.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    setup.run("paint.setFill", json!({"gradient": {}})).unwrap();
    setup.run("paint.editGradient", set).unwrap();
    let second = setup.session.active().unwrap().selection.objects[0].0;
    setup.run("select.set", json!({"ids": [first, second]})).unwrap();
    let shown = fill(&setup).gradient;
    let mut panel = Panel::new(setup, show);
    let settings = |panel: &Panel| -> Vec<(GradientMethod, MidpointCurve, GradientSpread)> {
        let app = panel.app();
        let doc = &app.session.doc().unwrap().doc;
        [first, second]
            .iter()
            .map(|id| match doc.node(NodeId(*id)).unwrap().appearance.fill_paint() {
                Paint::Gradient(g) => (g.gradient.method, g.gradient.midpoints, g.gradient.spread),
                p => panic!("expected a gradient fill, got {p:?}"),
            })
            .collect()
    };
    for (menu, pick) in [("Method", shown.method.label()), ("Midpoints", shown.midpoints.label()), ("Spread", shown.spread.label())] {
        assert_eq!(panel.value_role(menu, Role::COMBO_BOX).as_deref(), Some("Mixed"), "{menu} before the pick");
        panel.click_role(menu, Role::COMBO_BOX);
        panel.click_role(pick, Role::LIST_BOX_OPTION);
        assert_eq!(panel.value_role(menu, Role::COMBO_BOX).as_deref(), Some(pick), "{menu} after the pick");
    }
    let want = (shown.method, shown.midpoints, shown.spread);
    assert_eq!(settings(&panel), [want, want]);
}
