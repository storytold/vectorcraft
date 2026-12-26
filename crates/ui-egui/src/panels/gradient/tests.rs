use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, Pos2, pos2, vec2};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::{Place, Shown, floated};

#[test]
fn contour_controls_appear_only_after_opt_in_and_edit_the_art() {
    let mut rig = Rig::new(app(json!({"gradient": {}})));
    assert!(rig.fixture.by_label("Contour Gradient").is_none());
    rig.app().run("prefs.set", json!({"key":"showContourGradient", "value":true})).unwrap();
    rig.fixture.settle();
    rig.click("Contour Gradient");
    rig.click("Outward");
    let paint = current(&rig.app()).unwrap().contour().unwrap();
    assert_eq!(paint.direction, ContourDirection::Outward);
    assert!(rig.number("Distance").is_some());
}

/// With Show Contour Gradient Type off, art that already has a contour gradient still shows its
/// type and settings, and the type leaves the row once the art has another one.
#[test]
fn a_contour_gradient_shows_its_type_while_the_type_is_not_offered() {
    let mut rig = Rig::new(app(json!({"gradient": {"kind": "contour", "contour": {"distance": 14.0}}})));
    assert!(!rig.app().session.prefs.show_contour_gradient);
    let on = |rig: &Rig, label: &str| rig.fixture.tree().toggled_of(rig.target(label).node);
    assert_eq!(on(&rig, "Contour Gradient"), Some(Mixed::Same(true)));
    assert_eq!(on(&rig, "Linear Gradient"), Some(Mixed::Same(false)));
    assert!(rig.fixture.by_label("Distance").is_some());
    rig.click("Linear Gradient");
    assert_eq!(current(&rig.app()).map(|g| g.gradient.kind), Some(GradientKind::Linear));
    assert!(rig.fixture.by_label("Contour Gradient").is_none());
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

#[test]
fn dropped_colours_recolour_or_add_an_opaque_stop() {
    let mut g = Gradient::default();
    g.stops[1].opacity = 0.5;
    let red = Color::rgb(1.0, 0.0, 0.0);
    let (v, i) = drop_color(&g, Some(1), 0.3, red, None);
    assert_eq!((v.len(), i, v[1].color, v[1].opacity), (2, 1, red, 1.0));
    let (v, i) = drop_color(&g, None, 0.3, red, None);
    assert_eq!((v.len(), i, v[1].color, v[1].offset, v[1].opacity), (3, 1, red, 0.3, 1.0));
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
    assert!(recolor_selected(&mut app, orange, &json!({"swatch": "Screen"})));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[1].color, orange);
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    assert!(recolor_selected(&mut app, orange, &json!({"swatch": "Screen"})));
    let Paint::Gradient(g) = active_paint(&app) else { panic!("a gradient fill") };
    assert_eq!(g.freeform.map(|f| f.points[1].color), Some(orange));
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
    assert!(recolor_selected(&mut app, orange, &json!({})), "the selected stop takes the color");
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

// ---------- framework fixture ----------

/// A selected rectangle filled with `fill` (`paint.setFill` params).
fn app(fill: Value) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", fill).unwrap();
    app
}

// These regressions drive the full panel across gesture frames to check commits, cancellation,
// and undo together. Full fixture setup and multiple selection cases can take over 0.1 seconds.
#[test]
fn gradient_controls_use_the_solid_fill_as_the_first_stop() {
    let fill = Color::rgb8(32, 150, 95);
    let mut rig = Rig::new(app(json!({ "color": "#20965f" })));
    for (control, kind) in [("Gradient Fill", GradientKind::Linear), ("Radial Gradient", GradientKind::Radial)] {
        rig.click(control);
        let ramp = current(&rig.app()).expect("the selected artwork has a gradient");
        assert_eq!(ramp.gradient.kind, kind);
        assert_eq!(ramp.gradient.stops[0].color, fill);
        assert_ne!(ramp.gradient.stops[1].color, fill);
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(active_paint(&rig.app()), Paint::solid(fill), "one undo restores the original fill");
        rig.fixture.settle();
    }
}

#[test]
fn editing_the_gradient_slider_applies_the_displayed_fill_draft() {
    let fill = Color::rgb8(32, 150, 95);
    let mut rig = Rig::new(app(json!({ "color": "#20965f" })));
    let first = rig.at("Color stop 1 of 2");
    let last = rig.at("Color stop 2 of 2");
    rig.drag(last, last - (last - first) * 0.25);
    let ramp = current(&rig.app()).expect("editing the draft slider makes a gradient");
    assert_eq!(ramp.gradient.stops[0].color, fill);
    assert!(ramp.gradient.stops[1].offset < 0.9, "the draft keeps the slider edit");
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(active_paint(&rig.app()), Paint::solid(fill));
}

#[test]
fn editing_the_default_slider_keeps_the_edit_for_an_empty_fill_or_solid_stroke() {
    for stroke in [false, true] {
        let mut app = app(json!({ "none": true }));
        if stroke {
            app.run("paint.setStroke", json!({ "color": "#20965f" })).unwrap();
            app.session.fill_active = false;
        }
        let before = active_paint(&app);
        let mut rig = Rig::new(app);
        let first = rig.at("Color stop 1 of 2");
        let last = rig.at("Color stop 2 of 2");
        rig.drag(last, last - (last - first) * 0.25);
        let ramp = current(&rig.app()).expect("the active paint becomes a gradient");
        assert!(ramp.gradient.stops[1].offset < 0.9, "the default slider keeps the edit");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(active_paint(&rig.app()), before);
    }
}

#[test]
fn editing_the_angle_applies_the_displayed_fill_draft() {
    let fill = Color::rgb8(32, 150, 95);
    let mut rig = Rig::new(app(json!({ "color": "#20965f" })));
    rig.type_into("Angle", "65");
    let ramp = current(&rig.app()).expect("editing the angle makes a gradient");
    assert_eq!(ramp.gradient.stops[0].color, fill);
    assert_eq!(ramp.angle, 65.0);
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(active_paint(&rig.app()), Paint::solid(fill));
}

#[test]
fn gradient_fill_uses_the_last_ramp_for_a_mixed_selection() {
    let mut app = app(json!({ "gradient": { "stops": [
        { "offset": 0, "color": "#ad173d" }, { "offset": 1, "color": "#0048bd" }
    ] } }));
    let first = app.session.active().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({ "color": "#20965f" })).unwrap();
    let second = app.run("shape.rectangle", json!({ "x": 220, "y": 100, "width": 40, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({ "color": "#e6ad02" })).unwrap();
    app.run("select.set", json!({ "ids": [first.0, second] })).unwrap();
    let mut rig = Rig::new(app);
    rig.click("Gradient Fill");
    for id in [first.0, second] {
        rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
        let ramp = current(&rig.app()).expect("the selected rectangle has the last gradient");
        assert_eq!(ramp.gradient.stops[0].color, Color::rgb8(173, 23, 61));
        assert_eq!(ramp.gradient.stops[1].color, Color::rgb8(0, 72, 189));
    }
}

/// Every text run participates in choosing the draft, including a later non-gradient run.
#[test]
fn text_run_fill_drafts_compare_every_run() {
    for (different, invalid) in [(true, false), (false, false), (true, true)] {
        let mut app = app(json!({"gradient": {"stops": [
            {"offset": 0, "color": "#ad173d"}, {"offset": 1, "color": "#0048bd"}
        ]}}));
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "fill": "#20965f"})).unwrap();
        app.run(
            "text.setRangeStyle",
            json!({"id": id, "start": 1, "end": 2,
            "fill": if different { "#0048bd" } else { "#20965f" }, "size": 30}),
        )
        .unwrap();
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else {
            panic!("text fixture")
        };
        assert_eq!(text.runs.len(), 2, "uniform fills still span distinct styles");
        if invalid {
            app.run("swatch.new", json!({"name": "Text ink", "color": {"c": 80, "m": 30, "y": 0, "k": 10}, "spot": true})).unwrap();
            let stop = &mut app.session.last_gradient.gradient.stops[1];
            stop.set_color(Color::cmyk(0.8, 0.3, 0.0, 0.1), Some(("Text ink".into(), 1.0)));
            stop.plates = Some([f32::NAN, 0.0, 0.0, 0.0]);
        }
        let expected = if different { app.session.last_gradient.gradient.stops[0].color } else { Color::rgb8(32, 150, 95) };
        let before = app.session.doc().unwrap().doc.clone();
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut rig = Rig::new(app);
        if invalid && different {
            let first = rig.at("Color stop 1 of 2");
            let last = rig.at("Color stop 2 of 2");
            rig.drag(last, last - (last - first) * 0.25);
            assert_eq!(rig.app().session.doc().unwrap().doc, before);
            assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
            assert!(rig.app().ui.status.contains("plates"));
        } else {
            rig.click("Gradient Fill");
            let app = rig.app();
            let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else {
                panic!("text remains editable")
            };
            assert!(text.runs.iter().all(|run| matches!(&run.style.fill, Paint::Gradient(g) if g.gradient.stops[0].color == expected)));
            drop(app);
            rig.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(rig.app().session.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn freeform_text_shows_draw_and_point_controls_with_an_empty_solid_run() {
    let solid = Paint::solid(Color::WHITE);
    for insertion in [false, true] {
        let mut app = app(json!({"gradient": {"kind": "freeform"}}));
        let gradient = active_paint(&app);
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session
            .edit("Text fixture", |doc, _| {
                let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
                let mut unused = text.runs[0].clone();
                unused.text.clear();
                unused.style.fill = solid.clone();
                text.runs[0].style.fill = gradient.clone();
                if insertion {
                    text.runs[0].text.clear();
                }
                text.runs.insert(usize::from(insertion), unused);
                Ok(())
            })
            .unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
        let rig = Rig::new(app);
        let _ = rig.target("Draw");
        assert!(!rig.disabled("Delete Point"), "the selected point is editable for insertion={insertion}");
    }
}

#[test]
fn solid_fill_drafts_compare_swatch_links_and_tints() {
    for difference in ["same", "link", "tint", "unlinked"] {
        let mut app = app(json!({"gradient": {"stops": [
            {"offset": 0, "color": "#ad173d"}, {"offset": 1, "color": "#0048bd"}
        ]}}));
        for name in ["Ink one", "Ink two"] {
            app.run("swatch.new", json!({"name": name, "color": "#ffffff", "spot": true})).unwrap();
        }
        let first = app.session.active().unwrap().selection.objects[0].0;
        app.run("paint.setFill", json!({"swatch": "Ink one", "tint": 45})).unwrap();
        let fill = active_paint(&app);
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        let params = match difference {
            "link" => json!({"swatch": "Ink two", "tint": 45}),
            "tint" => json!({"swatch": "Ink one", "tint": 75}),
            "unlinked" => json!({"color": "#ffffff"}),
            _ => json!({"swatch": "Ink one", "tint": 45}),
        };
        app.run("paint.setFill", params).unwrap();
        assert_eq!(active_paint(&app).color(), fill.color(), "only metadata differs");
        app.run("select.set", json!({"ids": [first, second]})).unwrap();
        let expected = if difference == "same" { app.session.gradient_from_fill_color(&fill).unwrap() } else { app.session.last_gradient.clone() };
        let before = app.session.doc().unwrap().doc.clone();
        let mut rig = Rig::new(app);
        rig.click("Gradient Fill");
        for id in [first, second] {
            rig.app().run("select.set", json!({"ids": [id]})).unwrap();
            assert_eq!(current(&rig.app()).unwrap().gradient.stops, expected.gradient.stops, "{difference}");
        }
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(rig.app().session.doc().unwrap().doc, before);
    }
}

#[test]
fn text_run_fill_drafts_detect_a_gradient_followed_by_a_solid() {
    for all_gradients in [false, true] {
        let mut app = app(json!({"gradient": {}}));
        let mut first = current(&app).unwrap();
        first.gradient.stops[0].color = Color::rgb8(32, 150, 95);
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "fill": "#0048bd", "size": 30})).unwrap();
        app.session
            .edit("Text fixture", |doc, _| {
                let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
                assert_eq!(text.runs.len(), 2);
                text.runs[0].style.fill = Paint::Gradient(Box::new(first.clone()));
                if all_gradients {
                    text.runs[1].style.fill = Paint::Gradient(Box::new(first.clone()));
                }
                Ok(())
            })
            .unwrap();
        let expected = app.session.last_gradient.gradient.stops.clone();
        let before = app.session.doc().unwrap().doc.clone();
        let mut rig = Rig::new(app);
        rig.click("Gradient Fill");
        if all_gradients {
            assert_eq!(rig.app().session.doc().unwrap().doc, before, "existing text gradients keep their edit path");
        } else {
            let app = rig.app();
            let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else {
                panic!("editable text")
            };
            assert!(text.runs.iter().all(|run| matches!(&run.style.fill, Paint::Gradient(g) if g.gradient.stops == expected)));
            drop(app);
            rig.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(rig.app().session.doc().unwrap().doc, before);
        }
    }
}

/// A placed radial ramp followed by a solid fill, selected in either order.
fn mixed_gradient_app(gradient_first: bool) -> (VectorcraftApp, [u64; 2]) {
    let mut app = app(json!({ "gradient": {
        "kind": "radial", "start": [100, 100], "end": [200, 100], "aspect": 50,
        "stops": [{ "offset": 0, "color": "#ad173d" }, { "offset": 1, "color": "#0048bd" }]
    } }));
    let first = app.session.active().unwrap().selection.objects[0].0;
    let second = app.run("shape.rectangle", json!({ "x": 220, "y": 100, "width": 40, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({ "color": "#20965f" })).unwrap();
    // Distinguish the remembered ramp from the first object's ramp.
    app.session.last_gradient.gradient.stops[0].color = Color::rgb8(230, 173, 2);
    app.run("swatch.new", json!({ "name": "Ramp ink", "color": { "c": 80, "m": 30, "y": 0, "k": 10 }, "spot": true })).unwrap();
    let stop = &mut app.session.last_gradient.gradient.stops[1];
    stop.set_color(Color::cmyk(0.8, 0.3, 0.0, 0.1).tinted(0.45), Some(("Ramp ink".into(), 0.45)));
    stop.opacity = 0.6;
    stop.midpoint = 0.35;
    let remembered = app.session.last_gradient.clone();
    let mut preset = crate::panels::swatch_paint_params(&Paint::Gradient(Box::new(remembered.clone())));
    preset["name"] = json!("Remembered ramp");
    app.run("swatch.new", preset).unwrap();
    app.session.last_gradient = remembered;
    app.session.last_gradient.swatch = Some("Remembered ramp".into());
    let ids = if gradient_first { [first, second] } else { [second, first] };
    app.run("select.set", json!({ "ids": ids })).unwrap();
    (app, ids)
}

#[test]
fn a_missing_fill_row_uses_the_mixed_gradient_draft_in_either_order() {
    for gradient_first in [true, false] {
        for invalid in [false, true] {
            let (mut app, ids) = mixed_gradient_app(gradient_first);
            let empty = ids[usize::from(gradient_first)];
            app.run("select.set", json!({ "ids": [empty] })).unwrap();
            let index = app.session.doc().unwrap().doc.node(NodeId(empty)).unwrap().appearance.items.iter().position(|row| row.is_fill()).unwrap();
            app.run("appearance.removeItem", json!({ "index": index })).unwrap();
            app.run("select.set", json!({ "ids": ids })).unwrap();
            if invalid {
                app.session.last_gradient.gradient.stops[1].plates = Some([f32::NAN, 0.0, 0.0, 0.0]);
            }
            let expected = app.session.last_gradient.gradient.stops.clone();
            let before = app.session.doc().unwrap().doc.clone();
            let undo = app.session.doc().unwrap().history.undo.len();
            let mut rig = Rig::new(app);
            if invalid {
                let first = rig.at("Color stop 1 of 2");
                let last = rig.at("Color stop 2 of 2");
                rig.drag(last, last - (last - first) * 0.25);
            } else {
                rig.click("Gradient Fill");
            }
            if invalid {
                assert_eq!(rig.app().session.doc().unwrap().doc, before);
                assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
                assert!(rig.app().ui.status.contains("plates"), "an invalid draft reports its failure");
            } else {
                for id in ids {
                    rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
                    assert_eq!(current(&rig.app()).unwrap().gradient.stops, expected);
                }
                assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1);
                rig.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(rig.app().session.doc().unwrap().doc, before, "Undo restores the absent fill row too");
            }
        }
    }
}

#[test]
fn different_existing_gradients_keep_the_edit_path() {
    let (mut app, ids) = mixed_gradient_app(true);
    app.run("select.set", json!({ "ids": [ids[1]] })).unwrap();
    app.run("paint.setFill", json!({ "gradient": {} })).unwrap();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut rig = Rig::new(app);
    rig.click("Gradient Fill");
    assert_eq!(rig.app().session.doc().unwrap().doc, before);
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn mixed_gradient_controls_apply_the_last_ramp_in_either_selection_order() {
    for gradient_first in [false, true] {
        for control in ["Gradient Fill", "Linear Gradient", "Radial Gradient", "slider", "Angle", "Aspect Ratio"] {
            let (mut app, ids) = mixed_gradient_app(gradient_first);
            let before = ids.map(|id| {
                app.run("select.set", json!({ "ids": [id] })).unwrap();
                active_paint(&app)
            });
            app.run("select.set", json!({ "ids": ids })).unwrap();
            let expected = app.session.last_gradient.gradient.stops.clone();
            let mut rig = Rig::new(app);
            let undo = rig.app().session.doc().unwrap().history.undo.len();
            match control {
                "slider" => {
                    let first = rig.at("Color stop 1 of 2");
                    let last = rig.at("Color stop 2 of 2");
                    rig.drag(last, last - (last - first) * 0.25);
                }
                "Angle" => rig.type_into(control, "65"),
                "Aspect Ratio" => rig.type_into(control, "75"),
                _ => rig.click(control),
            }
            assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "{control} applies in one undo step");
            for id in ids {
                rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
                let ramp = current(&rig.app()).expect("each mixed fill becomes a gradient");
                let mut expected = expected.clone();
                if control == "slider" {
                    assert!(ramp.gradient.stops[1].offset < 0.9, "the slider edit survives applying the draft");
                    assert!(ramp.gradient.stops[1].offset > 0.6, "the moved stop stays inside the ramp");
                    expected[1].offset = ramp.gradient.stops[1].offset;
                }
                assert_eq!(ramp.gradient.stops, expected, "{control}, gradient first: {gradient_first}");
                assert_eq!(ramp.swatch.as_deref(), (control != "slider").then_some("Remembered ramp"));
                assert_eq!(ramp.gradient.kind, if control == "Linear Gradient" { GradientKind::Linear } else { GradientKind::Radial });
            }
            rig.app().run("edit.undo", json!({})).unwrap();
            for (id, paint) in ids.into_iter().zip(before) {
                rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
                assert_eq!(active_paint(&rig.app()), paint, "one undo restores both original fills");
            }
        }
    }
}

#[test]
fn returning_a_draft_stop_to_its_start_keeps_the_gradient_swatch() {
    let (app, _) = mixed_gradient_app(true);
    let expected = app.session.last_gradient.clone();
    let mut rig = Rig::new(app);
    let first = rig.at("Color stop 1 of 2");
    let last = rig.at("Color stop 2 of 2");
    rig.fixture.drag_hold_at(last, (first - last) * 0.25);
    rig.fixture.release_at(last).settle();
    let ramp = current(&rig.app()).expect("a committed draft becomes a gradient");
    assert_eq!(ramp.gradient.stops, expected.gradient.stops);
    assert_eq!(ramp.swatch, expected.swatch, "unchanged stops keep the gradient swatch");
}

#[test]
fn canceling_a_draft_slider_drag_preserves_the_original_fills() {
    for gradient_first in [false, true] {
        let (mut app, ids) = mixed_gradient_app(gradient_first);
        let before = ids.map(|id| {
            app.run("select.set", json!({ "ids": [id] })).unwrap();
            active_paint(&app)
        });
        app.run("select.set", json!({ "ids": ids })).unwrap();
        let mut rig = Rig::new(app);
        let undo = rig.app().session.doc().unwrap().history.undo.len();
        let first = rig.at("Color stop 1 of 2");
        let last = rig.at("Color stop 2 of 2");
        let delta = (first - last) * 0.25;
        rig.fixture.drag_hold_at(last, delta);
        rig.fixture.key(Key::Escape, Modifiers::NONE).release_at(last + delta).settle();
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
        for (id, paint) in ids.into_iter().zip(before) {
            rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
            assert_eq!(active_paint(&rig.app()), paint);
        }
    }
}

#[test]
fn a_failed_draft_slider_commit_keeps_the_original_fills() {
    let (mut app, ids) = mixed_gradient_app(true);
    app.session.last_gradient.gradient.stops[1].plates = Some([f32::NAN, 0.0, 0.0, 0.0]);
    let remembered = app.session.last_gradient.swatch.clone();
    let before = active_paint(&app);
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut rig = Rig::new(app);
    let first = rig.at("Color stop 1 of 2");
    let last = rig.at("Color stop 2 of 2");
    rig.drag(last, last - (last - first) * 0.25);
    assert_eq!(active_paint(&rig.app()), before);
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
    assert!(rig.app().ui.status.contains("plates"), "invalid ink metadata reports the failed commit");
    assert_eq!(rig.app().session.last_gradient.swatch, remembered, "failure keeps the remembered gradient association");
    rig.app().run("select.set", json!({ "ids": [ids[1]] })).unwrap();
    assert_eq!(active_paint(&rig.app()), Paint::solid(Color::rgb8(32, 150, 95)));
}

#[test]
fn mixed_gradient_fields_show_the_fitted_ramp_before_and_after_application() {
    for gradient_first in [false, true] {
        for control in ["Gradient Fill", "Radial Gradient", "Angle"] {
            let (app, ids) = mixed_gradient_app(gradient_first);
            assert!(app.session.last_gradient.geom.is_some(), "the remembered ramp has placement to discard");
            let mut rig = Rig::new(app);
            let aspect = rig.number("Aspect Ratio");
            assert_eq!(aspect, Some(100.0), "the draft fits each object without the remembered aspect");
            if control == "Angle" {
                rig.type_into(control, "65");
            } else {
                rig.click(control);
            }
            for id in ids {
                rig.app().run("select.set", json!({ "ids": [id] })).unwrap();
                rig.fixture.settle();
                assert_eq!(rig.number("Aspect Ratio"), aspect, "application agrees with the preview");
            }
        }
    }
}

#[test]
fn uniform_gradient_keeps_its_placement_and_thumbnail_activation_is_a_noop() {
    let mut rig = Rig::new(app(json!({ "gradient": {
        "kind": "radial", "start": [100, 100], "end": [200, 100], "aspect": 50
    } })));
    let before = active_paint(&rig.app());
    let undo = rig.app().session.doc().unwrap().history.undo.len();
    assert_eq!(rig.number("Aspect Ratio"), Some(50.0));
    rig.click("Gradient Fill");
    assert_eq!(active_paint(&rig.app()), before);
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn canceling_a_mixed_gradient_angle_preview_restores_both_fills() {
    let (app, ids) = mixed_gradient_app(true);
    let mut rig = Rig::new(app);
    let undo = rig.app().session.doc().unwrap().history.undo.len();
    let at = rig.at("Angle");
    rig.fixture.drag_hold_at(at, vec2(25.0, 0.0));
    assert_eq!(current(&rig.app()).unwrap().gradient.stops[0].color, Color::rgb8(230, 173, 2));
    rig.fixture.key(Key::Escape, Modifiers::NONE).release_at(at + vec2(25.0, 0.0)).settle();
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo);
    rig.app().run("select.set", json!({ "ids": [ids[0]] })).unwrap();
    assert_eq!(current(&rig.app()).unwrap().gradient.stops[0].color, Color::rgb8(173, 23, 61));
    rig.app().run("select.set", json!({ "ids": [ids[1]] })).unwrap();
    assert_eq!(active_paint(&rig.app()), Paint::solid(Color::rgb8(32, 150, 95)));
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

#[test]
fn the_seeded_gradient_stop_keeps_the_solid_fills_spot_ink_and_tint() {
    let mut app = app(json!({ "color": "#20965f" }));
    app.run("file.documentColorMode", json!({ "mode": "cmyk" })).unwrap();
    app.run("swatch.new", json!({ "name": "Spot ink", "color": { "c": 0, "m": 80, "y": 60, "k": 10 }, "spot": true })).unwrap();
    app.run("paint.setFill", json!({ "swatch": "Spot ink", "tint": 45 })).unwrap();
    let Paint::Solid { color, swatch, tint } = active_paint(&app) else { panic!("a linked solid fill") };
    let mut rig = Rig::new(app);
    rig.click("Gradient Fill");
    let ramp = current(&rig.app()).expect("the selected artwork has a gradient");
    let first = &ramp.gradient.stops[0];
    assert_eq!((first.color, &first.swatch, first.tint), (color, &swatch, tint));
    assert!(ramp.gradient.stops[1].swatch.is_none(), "the far end uses process color");
}

/// The Gradient panel in a framework fixture over one app: the trials drive it through its
/// controls' accessible names and read the app. Each `app()` borrow ends before the next drive.
struct Rig {
    app: Rc<RefCell<VectorcraftApp>>,
    fixture: Fixture,
}

impl Rig {
    /// The panel alone.
    fn new(app: VectorcraftApp) -> Self {
        Self::with(app, show)
    }

    /// `draw` (the panel, or the panel with others) over `app`.
    fn with(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Self {
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| draw(&mut shown.borrow_mut(), ui));
        fixture.room(vec2(320.0, 1200.0)).settle();
        Rig { app, fixture }
    }

    fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// The control named `label`.
    fn target(&self, label: &str) -> Target {
        self.fixture.by_label(label).unwrap_or_else(|| panic!("no `{label}` in the panel"))
    }

    /// Where the control named `label` is.
    fn at(&self, label: &str) -> Pos2 {
        self.target(label).center()
    }

    /// Where the Swatches panel's tile of swatch `name` is: a tile is named by its swatch and the colour it shows
    /// ("Drop Red, #ff0000").
    fn swatch(&self, name: &str) -> Pos2 {
        let tree = self.fixture.tree();
        let prefix = format!("{name}, ");
        let full = tree.keys().into_iter().filter_map(|k| tree.name_of(k)).find(|n| n.starts_with(&prefix)).map(str::to_owned);
        self.at(&full.unwrap_or_else(|| panic!("no swatch tile `{name}`")))
    }

    /// The number the field named `label` shows.
    fn number(&self, label: &str) -> Option<f64> {
        self.fixture.tree().numeric_of(self.target(label).node).and_then(|n| n.value)
    }

    /// Whether the control named `label` is disabled.
    fn disabled(&self, label: &str) -> bool {
        self.fixture.tree().is_disabled_key(self.target(label).node)
    }

    /// Click the control named `label`.
    fn click(&mut self, label: &str) {
        let target = self.target(label);
        self.fixture.click(&target).settle();
    }

    /// Cmd/Ctrl-click the control named `label`.
    fn cmd_click(&mut self, label: &str) {
        let target = self.target(label);
        self.fixture.hold(Modifiers::COMMAND).click(&target);
        self.fixture.hold(Modifiers::NONE).settle();
    }

    /// Type `text` over the text of the field named `label` and commit it with Enter.
    fn type_into(&mut self, label: &str, text: &str) {
        let field = self.target(label);
        self.fixture.click(&field).key(Key::A, Modifiers::COMMAND).type_text(text).key(Key::Enter, Modifiers::NONE).settle();
    }

    /// The text the field named `label` shows.
    fn text(&self, label: &str) -> Option<String> {
        self.fixture.tree().value_of(self.target(label).node).map(str::to_owned)
    }

    /// Type `text` over the text of the field named `label` without committing it.
    fn type_unfinished(&mut self, label: &str, text: &str) {
        let field = self.target(label);
        self.fixture.click(&field).key(Key::A, Modifiers::COMMAND).type_text(text).settle();
    }

    /// Type `text` into the focused field and commit it with Enter.
    fn finish(&mut self, text: &str) {
        self.fixture.type_text(text).key(Key::Enter, Modifiers::NONE).settle();
    }

    /// Drag from `from` and release at `to`.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.fixture.drag_at(from, to - from).settle();
    }
}

fn fill(app: &VectorcraftApp) -> GradientPaint {
    match crate::panels::current_paints(app).0 {
        Paint::Gradient(g) => *g,
        p => panic!("expected a gradient fill, got {p:?}"),
    }
}

fn hexes(app: &VectorcraftApp) -> Vec<String> {
    fill(app).gradient.stops.iter().map(|s| s.color.to_hex()).collect()
}

/// A diamond clicked on the slider takes the selection from the stop, shows its midpoint in
/// Location, and a location typed there moves the midpoint; a stop clicked takes it back.
#[test]
fn a_selected_diamond_shows_and_sets_its_midpoint_in_location() {
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let mut rig = Rig::new(app);
    assert_eq!(rig.number("Location"), Some(100.0), "the stop's location");
    rig.click("Midpoint 1");
    assert_eq!(rig.app().session.selected_stop(), None, "the diamond replaces the stop selection");
    assert_eq!(rig.app().session.selected_gradient_midpoint(), Some(0));
    assert_eq!(rig.number("Location"), Some(30.0), "the midpoint");
    rig.type_into("Location", "60");
    let stops = fill(&rig.app()).gradient.stops;
    assert!((stops[0].midpoint - 0.6).abs() < 1e-6, "{stops:?}");
    rig.click("Color stop 1 of 2");
    assert_eq!(rig.app().session.selected_stop(), Some(0));
    assert_eq!(rig.app().session.selected_gradient_midpoint(), None);
    assert_eq!(rig.number("Location"), Some(0.0), "the stop's location again");
}

/// The first stop's midpoint, in percent.
fn first_midpoint(rig: &Rig) -> f64 {
    f64::from(fill(&rig.app()).gradient.stops[0].midpoint) * 100.0
}

/// The range of the field named `label`.
fn field_range(rig: &Rig, label: &str) -> Option<std::ops::RangeInclusive<f64>> {
    rig.fixture.tree().numeric_of(rig.target(label).node).map(|n| n.range)
}

/// A Location typed key by key for a selected diamond keeps its text: "6", outside the midpoint range, shows the
/// midpoint at 13 % while the text stays "6", so "60" moves the midpoint to 60 %, and Enter keeps 60 % as one undo
/// step with the diamond still selected.
#[test]
fn a_midpoint_location_typed_key_by_key_ends_at_the_typed_value() {
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    rig.click("Midpoint 1");
    let undo = rig.app().session.doc().unwrap().history.undo.len();
    let field = rig.target("Location");
    rig.fixture.click(&field).key(Key::A, Modifiers::COMMAND).type_text("6").settle();
    assert_eq!(rig.text("Location").as_deref(), Some("6 %"), "the field keeps the typed 6");
    assert!((first_midpoint(&rig) - 13.0).abs() < 1e-3, "\"6\" shows the midpoint at its 13 % end");
    rig.fixture.type_text("0").settle();
    assert!((first_midpoint(&rig) - 60.0).abs() < 1e-3, "\"60\" moves the midpoint to 60 %");
    rig.fixture.key(Key::Enter, Modifiers::NONE).settle();
    let midpoint = fill(&rig.app()).gradient.stops[0].midpoint;
    assert!((midpoint - 0.6).abs() < 1e-6, "Enter writes 60 %: {midpoint}");
    assert_eq!(rig.app().session.selected_gradient_midpoint(), Some(0), "the diamond stays selected");
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "the typed Location is one undo step");
    assert_eq!(rig.number("Location"), Some(60.0));
}

#[test]
fn a_stop_location_typed_key_by_key_commits_when_another_stop_is_clicked() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.3, "color": "#808080"},
        {"offset": 1, "color": "#000000"}
    ]);
    let mut panel = Panel::new(app(json!({"gradient": {"stops": stops}})), show);
    panel.click("Color stop 2 of 3");
    assert_eq!(panel.app().session.selected_stop(), Some(1));
    let original = fill(&panel.app()).gradient.stops;
    let undo = panel.app().session.doc().unwrap().history.undo.len();
    panel.click_role("Location", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("6");
    let mut expected = original.clone();
    expected[1].offset = 0.06;
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the first key previews 6%");
    panel.type_text("0");
    expected[1].offset = 0.6;
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the second key previews 60%");
    assert!(panel.app().session.in_interaction(), "typing opens a preview");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);

    panel.click("Color stop 3 of 3");
    assert_eq!(panel.app().session.selected_stop(), Some(2));
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the click keeps the typed location");
    assert!(!panel.app().session.in_interaction(), "the marker click closes the Location preview");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&panel.app()).gradient.stops, original, "one Undo restores the original stops");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn a_midpoint_location_typed_key_by_key_commits_when_a_stop_is_clicked() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut panel = Panel::new(app(json!({"gradient": {"stops": stops}})), show);
    panel.click("Midpoint 1");
    assert_eq!(panel.app().session.selected_gradient_midpoint(), Some(0));
    let original = fill(&panel.app()).gradient.stops;
    let undo = panel.app().session.doc().unwrap().history.undo.len();
    panel.click_role("Location", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("6");
    let mut expected = original.clone();
    expected[0].midpoint = 0.13;
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the first key previews the lower midpoint limit");
    panel.type_text("0");
    expected[0].midpoint = 0.6;
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the second key previews 60%");
    assert!(panel.app().session.in_interaction(), "typing opens a preview");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);

    panel.click("Color stop 2 of 2");
    assert_eq!(panel.app().session.selected_stop(), Some(1));
    assert_eq!(panel.app().session.selected_gradient_midpoint(), None);
    assert_eq!(fill(&panel.app()).gradient.stops, expected, "the click keeps the typed midpoint");
    assert!(!panel.app().session.in_interaction(), "the marker click closes the Location preview");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&panel.app()).gradient.stops, original, "one Undo restores the original midpoint");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);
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

/// A Location typed for a diamond and left unfinished by a click on a stop of the ramp keeps its value on that
/// diamond's midpoint (a value outside the midpoint range at its nearer end), one Undo puts it back, and the stop takes
/// the selection. Escape instead puts the midpoint back and records nothing.
#[test]
fn a_typed_midpoint_location_commits_when_a_stop_is_clicked() {
    for (typed, expected) in [("60", 60.0), ("5", 13.0), ("1", 13.0)] {
        let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
        let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
        rig.click("Midpoint 1");
        let undo = rig.app().session.doc().unwrap().history.undo.len();
        rig.type_unfinished("Location", typed);
        rig.click("Color stop 2 of 2");
        assert!((first_midpoint(&rig) - expected).abs() < 1e-3, "{typed} leaves the midpoint at {expected} %");
        assert_eq!(fill(&rig.app()).gradient.stops[1].offset, 1.0, "the clicked stop keeps its location after {typed}");
        assert_eq!(rig.app().session.selected_stop(), Some(1), "the clicked stop is selected after {typed}");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert!((first_midpoint(&rig) - 30.0).abs() < 1e-3, "one Undo puts the midpoint back at 30 % after {typed}");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo, "{typed} was one undo step");
    }
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.3}, {"offset": 1, "color": "#000000"}]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    rig.click("Midpoint 1");
    let undo = rig.app().session.doc().unwrap().history.undo.len();
    rig.type_unfinished("Location", "5");
    assert!((first_midpoint(&rig) - 13.0).abs() < 1e-3, "the typed 5 shows the midpoint at 13 %");
    rig.fixture.key(Key::Escape, Modifiers::NONE).settle();
    rig.click("Color stop 2 of 2");
    assert!((first_midpoint(&rig) - 30.0).abs() < 1e-3, "Escape puts the midpoint back at 30 %");
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo, "Escape records no undo step");
}

/// With a diamond selected, Location takes the midpoint range: a value typed outside 13 % to 87 % goes to the nearer
/// end and the field shows the value written. With a stop selected, Location takes 0 % to 100 % again, so a typed
/// 5 moves the stop to 5 %.
#[test]
fn a_midpoint_location_outside_its_range_goes_to_the_nearer_end() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff", "midpoint": 0.3},
        {"offset": 0.5, "color": "#808080"},
        {"offset": 1, "color": "#000000"}
    ]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    rig.click("Midpoint 1");
    assert_eq!(field_range(&rig, "Location"), Some(13.0..=87.0), "a diamond's Location takes the midpoint range");
    for (typed, end) in [("5", 13.0), ("95", 87.0)] {
        rig.type_into("Location", typed);
        assert!((first_midpoint(&rig) - end).abs() < 1e-3, "{typed} gives {end} %");
        assert_eq!(rig.number("Location"), Some(end), "the field shows {end} % after {typed}");
    }
    rig.click("Color stop 2 of 3");
    assert_eq!(field_range(&rig, "Location"), Some(0.0..=100.0), "a stop's Location takes 0 % to 100 %");
    rig.type_into("Location", "5");
    let offsets: Vec<f64> = fill(&rig.app()).gradient.stops.iter().map(|s| percent(s.offset)).collect();
    assert_eq!(offsets, [0.0, 5.0, 100.0], "the stop moves to 5 %");
}

/// A diamond dragged on the ramp past the midpoint range stops at 13 %, where the ramp draws it, and dragged back
/// inside it in the same gesture lands where the pointer is, as one undo step.
#[test]
fn a_diamond_dragged_past_its_range_follows_the_pointer_back() {
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::default() };
    let stops = json!([{"offset": 0, "color": "#ffffff", "midpoint": 0.5}, {"offset": 1, "color": "#000000"}]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    let undo = rig.app().session.doc().unwrap().history.undo.len();
    let (left, right) = (rig.at("Color stop 1 of 2"), rig.at("Color stop 2 of 2"));
    let from = rig.at("Midpoint 1");
    rig.fixture.frame(vec![egui::Event::PointerMoved(from)]);
    rig.fixture.frame(vec![button(from, true)]);
    let past = pos2(left.x + (right.x - left.x) * 0.06, from.y);
    rig.fixture.frame(vec![egui::Event::PointerMoved(past)]);
    rig.fixture.settle();
    assert!((first_midpoint(&rig) - 13.0).abs() < 1e-3, "the midpoint stops at 13 %");
    let shown = (rig.at("Midpoint 1").x - left.x) / (right.x - left.x);
    assert!((shown - 0.13).abs() < 0.01, "the ramp draws the diamond at 13 %, where the midpoint is: {shown}");
    let back = pos2(left.x + (right.x - left.x) * 0.3, from.y);
    rig.fixture.frame(vec![egui::Event::PointerMoved(back)]);
    rig.fixture.frame(vec![button(back, false)]);
    rig.fixture.settle();
    assert!((first_midpoint(&rig) - 30.0).abs() < 2.0, "the diamond follows the pointer back to about 30 %: {}", first_midpoint(&rig));
    assert!(!rig.app().session.in_interaction(), "the drag's preview ends on release");
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "the drag is one undo step");
}

/// With a part of a symbol instance's art picked, `gradient.selectMidpoint` refuses, so the ramp shows no diamond to
/// click or focus and no error reaches the status bar; a painting tool's default ramp keeps its diamonds selectable.
#[test]
fn a_diamond_click_selects_nothing_while_a_symbol_part_is_picked() {
    let mut app = app(json!({"gradient": {}}));
    let id = app.session.active().unwrap().selection.objects[0];
    let other = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    let symbol = app.run("symbol.new", json!({"name": "Pair", "type": "dynamic", "ids": [id.0, other]})).unwrap()["id"].clone();
    app.run("symbol.instance.selectPart", json!({"id": symbol, "path": [0]})).unwrap();
    app.ui.status.clear();
    let mut rig = Rig::new(app);
    assert!(rig.fixture.by_label("Midpoint 1").is_none(), "no diamond shows");
    assert_eq!(rig.app().ui.status, "", "no refusal reaches the status bar");
    {
        let mut app = rig.app();
        app.select_tool("livePaintBucket");
        app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    }
    rig.fixture.settle();
    rig.click("Midpoint 1");
    assert_eq!(rig.app().session.selected_gradient_midpoint(), Some(0), "the bucket's default ramp keeps its diamonds");
}

/// Clicking a stop in another document leaves the first document's midpoint selected.
#[test]
fn clicking_a_stop_in_another_document_keeps_the_first_documents_midpoint() {
    let mut rig = Rig::new(app(json!({"gradient": {}})));
    rig.click("Midpoint 1");
    assert_eq!(rig.app().session.selected_gradient_midpoint(), Some(0));
    {
        let mut app = rig.app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    }
    rig.fixture.settle();
    rig.click("Color stop 1 of 2");
    assert_eq!(rig.app().session.selected_stop(), Some(0));
    rig.app().run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(rig.app().session.selected_gradient_midpoint(), Some(0), "the first document's diamond stays selected");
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

/// An unfinished Opacity or Location value belongs to the stop or midpoint it was typed for: after another stop, a
/// midpoint or another object's stop is selected, the field shows the new target's value, even where it is the same,
/// and further typing starts a new value instead of finishing the old expression.
#[test]
fn an_unfinished_stop_value_does_not_reach_another_stop() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.5, "color": "#808080"},
        {"offset": 0.5, "color": "#404040"},
        {"offset": 1, "color": "#000000"}
    ]);
    let mut app = app(json!({"gradient": {"stops": stops.clone()}}));
    let a = app.session.active().unwrap().selection.objects[0];
    let b = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let stops_of = |rig: &Rig, id: NodeId| match rig.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| (s.offset, s.opacity)).collect::<Vec<_>>(),
        p => panic!("expected a gradient fill, got {p:?}"),
    };
    let mut rig = Rig::new(app);

    rig.type_unfinished("Opacity", "20+");
    rig.app().run("gradient.selectStop", json!({"index": 2})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Opacity").as_deref(), Some("100 %"), "Opacity shows the other stop's value");
    rig.finish("1");
    let opacities: Vec<f32> = stops_of(&rig, a).into_iter().map(|(_, o)| o).collect();
    assert_eq!(opacities, [1.0, 1.0, 0.01, 1.0], "the typing gives the other stop 1%, not 20+1");

    rig.type_unfinished("Location", "20+");
    rig.app().run("gradient.selectStop", json!({"index": 1})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Location").as_deref(), Some("50 %"), "Location shows the other stop's location");
    rig.finish("1");
    let offsets: Vec<f32> = stops_of(&rig, a).into_iter().map(|(o, _)| o).collect();
    assert_eq!(offsets, [0.0, 0.01, 0.5, 1.0], "the other stop moves to 1%, not to 21%");

    // Two midpoints, both at 50%.
    let pick_mid = |rig: &Rig, i: usize| {
        let mut app = rig.app();
        app.run("gradient.selectMidpoint", json!({"index": i})).unwrap();
    };
    pick_mid(&rig, 0);
    rig.fixture.settle();
    rig.type_unfinished("Location", "20+");
    pick_mid(&rig, 2);
    rig.fixture.settle();
    assert_eq!(rig.text("Location").as_deref(), Some("50 %"), "Location shows the other midpoint");

    // The same stop of another object's gradient.
    rig.app().run("gradient.selectStop", json!({"index": 0})).unwrap();
    rig.fixture.settle();
    rig.type_unfinished("Opacity", "20+");
    rig.app().run("select.set", json!({"ids": [b]})).unwrap();
    rig.app().run("gradient.selectStop", json!({"index": 0})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Opacity").as_deref(), Some("100 %"), "Opacity shows the other object's stop");
    rig.finish("1");
    let b = NodeId(b.as_u64().unwrap());
    assert_eq!((stops_of(&rig, a)[0].1, stops_of(&rig, b)[0].1), (1.0, 0.01), "the other object's stop takes 1%");
}

/// The arrow keys step a stop's Opacity by one percent at every press: 51% reads back from its f32 as 50.999999%, and
/// the next Up still goes to 52%, as 99% going Down goes to 98%.
#[test]
fn a_stops_opacity_steps_at_every_arrow_press() {
    let mut app = app(json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}));
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let mut rig = Rig::new(app);
    let opacity = |rig: &Rig| fill(&rig.app()).gradient.stops[0].opacity;
    for (start, key, steps) in [("50", Key::ArrowUp, [51.0, 52.0, 53.0]), ("100", Key::ArrowDown, [99.0, 98.0, 97.0])] {
        rig.type_into("Opacity", start);
        for percent in steps {
            rig.fixture.key(key, Modifiers::NONE).settle();
            assert_eq!(opacity(&rig), (percent / 100.0) as f32, "{key:?} from {start}% reaches {percent}%");
        }
    }
}

/// The selected freeform point follows a wheel run over its Opacity or Spread before the run ends, and the run is one
/// undo step that leaves the other points alone.
#[test]
fn a_wheel_run_on_a_point_shows_in_the_gradient_as_it_turns() {
    use craft::ui::testing::pointer::{moved, wheel_lines};
    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
    app.run("paint.freeform.setPoint", json!({"index": 0, "opacity": 0.5, "spread": 0.5})).unwrap();
    let mut rig = Rig::new(app);
    let points = |rig: &Rig| fill(&rig.app()).freeform.unwrap().points.iter().map(|p| (p.opacity, p.spread)).collect::<Vec<_>>();
    let steps = |rig: &Rig| rig.app().session.active().unwrap().history.undo.len();
    let (before, depth) = (points(&rig), steps(&rig));
    for (label, turned) in [("Opacity", (0.53, 0.5)), ("Spread", (0.5, 0.53))] {
        let mut want = before.clone();
        want[0] = turned;
        rig.click(label);
        let at = rig.at(label);
        for _ in 0..3 {
            rig.fixture.frame(vec![moved(at), wheel_lines(1.0)]);
        }
        rig.fixture.frame(vec![]);
        assert_eq!((points(&rig), steps(&rig)), (want.clone(), depth), "{label} shows before the run ends");
        rig.fixture.advance(craft::behavior::GESTURE_GAP * 2.0).idle(3);
        assert_eq!((points(&rig), steps(&rig)), (want, depth + 1), "{label} is one undo step");
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.fixture.settle();
        assert_eq!(points(&rig), before, "{label}");
    }
}

/// Clearing the selected freeform point during a wheel run or typing in its Opacity or Spread ends the edit: the point
/// keeps the value it showed, as one undo step, and no preview stays open.
#[test]
fn clearing_the_point_ends_an_edit_of_its_opacity_or_spread() {
    use craft::ui::testing::pointer::{moved, wheel_lines};
    let mut app = app(json!({"gradient": {}}));
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.setPoint", json!({"index": 0, "opacity": 0.5, "spread": 0.5})).unwrap();
    let mut rig = Rig::new(app);
    let point = |rig: &Rig| fill(&rig.app()).freeform.map(|f| (f.points[0].opacity, f.points[0].spread)).unwrap();
    let steps = |rig: &Rig| rig.app().session.active().unwrap().history.undo.len();
    let depth = steps(&rig);
    for (label, typed, want) in
        [("Opacity", false, (0.52, 0.5)), ("Opacity", true, (0.2, 0.5)), ("Spread", false, (0.5, 0.52)), ("Spread", true, (0.5, 0.2))]
    {
        rig.app().run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        rig.fixture.settle();
        if typed {
            rig.type_unfinished(label, "20");
        } else {
            rig.click(label);
            let at = rig.at(label);
            for _ in 0..2 {
                rig.fixture.frame(vec![moved(at), wheel_lines(1.0)]);
            }
        }
        assert_eq!((point(&rig), steps(&rig)), (want, depth), "{label}, typed {typed}: the value shows");
        rig.app().run("paint.freeform.selectPoint", json!({"index": null})).unwrap();
        rig.fixture.frame(vec![]);
        rig.fixture.advance(craft::behavior::GESTURE_GAP * 2.0).idle(3);
        assert!(!rig.app().session.in_interaction(), "{label}, typed {typed}: no preview is open");
        assert_eq!((point(&rig), steps(&rig)), (want, depth + 1), "{label}, typed {typed}: the value stays as one undo step");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(point(&rig), (0.5, 0.5), "{label}, typed {typed}");
    }
}

/// An unfinished value in a freeform point's Opacity or Spread field does not reach the next point selected, and one
/// in Angle does not reach another object's gradient.
#[test]
fn an_unfinished_point_or_angle_value_does_not_reach_a_new_target() {
    let mut app = app(json!({"gradient": {}}));
    let a = app.session.active().unwrap().selection.objects[0];
    let b = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut rig = Rig::new(app);

    let angle = rig.text("Angle");
    rig.type_unfinished("Angle", "20+");
    rig.app().run("select.set", json!({"ids": [b]})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Angle"), angle, "Angle shows the other object's angle");

    rig.app().run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    let points =
        |rig: &Rig| fill(&rig.app()).freeform.map(|f| f.points.iter().map(|p| (p.opacity, p.spread)).collect::<Vec<_>>()).unwrap_or_default();
    let before = points(&rig);
    for (n, label) in ["Opacity", "Spread"].into_iter().enumerate() {
        rig.app().run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        rig.fixture.settle();
        rig.type_unfinished(label, "20+");
        rig.app().run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
        rig.fixture.settle();
        assert!(!rig.text(label).is_some_and(|t| t.contains('+')), "{label} shows the other point's value, not {:?}", rig.text(label));
        rig.finish("1");
        let now = points(&rig);
        let value = |p: (f32, f32)| if n == 0 { p.0 } else { p.1 };
        assert_eq!((value(now[0]), value(now[1])), (value(before[0]), 0.01), "{label}: the other point takes 1%, not 20+1");
    }
}

/// An unfinished Aspect Ratio or Repeats value belongs to the gradient it was typed for: after another object with the
/// same value is selected, the field shows that object's value, and further typing starts a new value.
#[test]
fn an_unfinished_aspect_or_repeats_value_does_not_reach_another_object() {
    let gradient = json!({"gradient": {"kind": "radial", "aspect": 50, "spread": "repeat", "repeats": 3}});
    let mut app = app(gradient.clone());
    let a = app.session.active().unwrap().selection.objects[0];
    let b = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    app.run("paint.setFill", gradient).unwrap();
    let of = |rig: &Rig, id: NodeId| match rig.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => (g.geom.map(|x| (x.aspect * 100.0).round()), g.gradient.repeats),
        p => panic!("expected a gradient fill, got {p:?}"),
    };
    let mut rig = Rig::new(app);

    for (label, shown) in [("Aspect Ratio", "50 %"), ("Repeats", "3")] {
        rig.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        rig.fixture.settle();
        rig.type_unfinished(label, "20+");
        rig.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        rig.fixture.settle();
        assert_eq!(rig.text(label).as_deref(), Some(shown), "{label} shows the other object's value");
        rig.finish("2");
    }
    assert_eq!(of(&rig, a), (Some(50.0), 3), "the first object keeps its gradient");
    assert_eq!(of(&rig, b), (Some(2.0), 2), "the other object takes 2%, not 20+2, and 2 repeats, not 20+2");
}

/// A selected rectangle with a white-to-black gradient at 30°, then a red-to-blue one at 30° set over it.
fn two_gradients() -> VectorcraftApp {
    let mut app = app(json!({"gradient": {"angle": 30}}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.setFill", json!({"gradient": {"angle": 30, "stops": stops}})).unwrap();
    app
}

/// File › Revert drops an unfinished Angle value, though the reverted document has the same object, with a gradient at
/// the same angle, selected again before the next frame.
#[test]
fn an_unfinished_angle_value_is_dropped_by_file_revert() {
    let mut app = app(json!({"gradient": {"angle": 30}}));
    let a = app.session.active().unwrap().selection.objects[0];
    let dir = vectorcraft_testkit::TempDir::new("gradient-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Gradient.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo: another gradient at the same angle.
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.setFill", json!({"gradient": {"angle": 30, "stops": stops}})).unwrap();
    let mut rig = Rig::new(app);
    rig.type_unfinished("Angle", "20+");
    rig.app().run("file.revert", json!({"confirmed": true})).unwrap();
    rig.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    rig.finish("1");
    assert_eq!(hexes(&rig.app()), ["#ffffff", "#000000"], "the reverted gradient is selected");
    assert_eq!(fill(&rig.app()).angle, 1.0, "Revert drops the unfinished value: 1°, not 20+1");
}

/// Undo drops an unfinished Angle value typed for the gradient it takes away, though the gradient it brings back has
/// the same angle on the same selected object.
#[test]
fn an_unfinished_angle_value_is_dropped_by_undo() {
    let mut rig = Rig::new(two_gradients());
    rig.type_unfinished("Angle", "20+");
    rig.app().run("edit.undo", json!({})).unwrap();
    rig.finish("1");
    assert_eq!(hexes(&rig.app()), ["#ffffff", "#000000"], "Undo brings back the first gradient");
    assert_eq!(fill(&rig.app()).angle, 1.0, "Undo drops the unfinished value: 1°, not 20+1");
}

/// Redo drops an unfinished Angle value typed for the gradient it takes away, though the gradient it brings back has
/// the same angle on the same selected object.
#[test]
fn an_unfinished_angle_value_is_dropped_by_redo() {
    let mut app = two_gradients();
    app.run("edit.undo", json!({})).unwrap();
    let mut rig = Rig::new(app);
    rig.type_unfinished("Angle", "20+");
    rig.app().run("edit.redo", json!({})).unwrap();
    rig.finish("1");
    assert_eq!(hexes(&rig.app()), ["#ff0000", "#0000ff"], "Redo brings back the second gradient");
    assert_eq!(fill(&rig.app()).angle, 1.0, "Redo drops the unfinished value: 1°, not 20+1");
}

/// An unfinished value is dropped when another object joins the selection, which keeps the same first object, and when
/// another part of the same symbol instance is selected.
#[test]
fn an_unfinished_value_does_not_reach_a_wider_selection_or_another_symbol_part() {
    let gradient = json!({"gradient": {"angle": 30}});
    let angle_of = |rig: &Rig, id: NodeId| match rig.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.angle,
        p => panic!("expected a gradient fill, got {p:?}"),
    };
    let mut objects = app(gradient.clone());
    let a = objects.session.active().unwrap().selection.objects[0];
    let b = NodeId(objects.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    objects.run("paint.setFill", gradient.clone()).unwrap();
    objects.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut rig = Rig::new(objects);
    let angle = rig.text("Angle");
    rig.type_unfinished("Angle", "20+");
    rig.app().run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Angle"), angle, "Angle shows the wider selection's angle");
    rig.finish("1");
    assert_eq!((angle_of(&rig, a), angle_of(&rig, b)), (1.0, 1.0), "both objects take 1°, not 20+1");

    // Two parts of one symbol instance with the same angle.
    let mut parts = app(gradient.clone());
    let left = parts.session.active().unwrap().selection.objects[0];
    let right = parts.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    parts.run("paint.setFill", gradient).unwrap();
    let symbol = parts.run("symbol.new", json!({"name": "Pair", "type": "dynamic", "ids": [left.0, right]})).unwrap()["id"].clone();
    parts.run("symbol.instance.selectPart", json!({"id": symbol, "path": [0]})).unwrap();
    let mut rig = Rig::new(parts);
    let angle = rig.text("Angle");
    rig.type_unfinished("Angle", "20+");
    rig.app().run("symbol.instance.selectPart", json!({"id": symbol, "path": [1]})).unwrap();
    rig.fixture.settle();
    assert_eq!(rig.text("Angle"), angle, "Angle shows the other part's angle");
}

/// White, three grays and black: stops at 0, 40, 50, 60 and 100 %.
fn five_stops() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#c0c0c0"},
        {"offset": 0.5, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// White, two grays and black: stops at 0, 40, 60 and 100 %.
fn four_stops() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// The fill's stops as (percent, hex) pairs, and the selected stop.
fn stops_and_selection(app: &VectorcraftApp) -> (Vec<(f64, String)>, Option<usize>) {
    let stops = fill(app).gradient.stops.iter().map(|s| (percent(s.offset), s.color.to_hex())).collect();
    (stops, app.session.selected_stop())
}

/// The panel over a rectangle filled with `stops`, stop `select` selected.
fn rig_with_stop(stops: &Value, select: usize) -> Rig {
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": select})).unwrap();
    Rig::new(app)
}

/// A scrub of Location, or a location typed with Enter, moves only the selected stop, past one or two neighbors in
/// either direction: the neighbors keep their locations, the stop stays selected, and the scrub is one undo step.
#[test]
fn scrubbing_location_past_neighbors_moves_only_the_selected_stop() {
    // (stops, the stop moved, points dragged, where it ends in percent)
    let cases = [(four_stops(), 1, 40.0, "80"), (four_stops(), 2, -40.0, "20"), (five_stops(), 1, 40.0, "80"), (five_stops(), 3, -40.0, "20")];
    for (stops, from, by, typed) in cases {
        let mut rig = rig_with_stop(&stops, from);
        let before = stops_and_selection(&rig.app());
        let mut expected = before.0.clone();
        let moved = expected.remove(from);
        let to: f64 = typed.parse().unwrap();
        let at = expected.iter().position(|(p, _)| *p > to).unwrap_or(expected.len());
        expected.insert(at, (to, moved.1));
        let expected = (expected, Some(at));

        let undo = rig.app().session.doc().unwrap().history.undo.len();
        let field = rig.at("Location");
        rig.drag(field, field + vec2(by, 0.0));
        assert_eq!(stops_and_selection(&rig.app()), expected, "a scrub of stop {from} by {by}");
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "the scrub of stop {from} is one undo step");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(stops_and_selection(&rig.app()), before, "undo puts the stops of stop {from}'s scrub back, that stop selected");
        rig.app().run("edit.redo", json!({})).unwrap();
        assert_eq!(stops_and_selection(&rig.app()), expected, "redo moves stop {from} again, still selected");

        let mut typing = rig_with_stop(&stops, from);
        typing.type_into("Location", typed);
        assert_eq!(stops_and_selection(&typing.app()), expected, "typing {typed} for stop {from}");
    }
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

/// Undo of a Location scrub selects the scrubbed stop again in place of a diamond picked after the scrub, and Redo
/// selects that diamond again, after the same stop; a Location typed then sets that stop's midpoint.
#[test]
fn undo_and_redo_of_a_location_scrub_keep_a_picked_diamond_on_its_stop() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let field = rig.at("Location");
    rig.drag(field, field + vec2(40.0, 0.0));
    // The 60 % stop is second now: its diamond runs to the scrubbed stop at 80 %.
    rig.click("Midpoint 2");
    let selection = |rig: &Rig| {
        let app = rig.app();
        (app.session.selected_stop(), app.session.selected_gradient_midpoint())
    };
    assert_eq!(selection(&rig), (None, Some(1)));
    rig.app().run("edit.undo", json!({})).unwrap();
    rig.fixture.settle();
    assert_eq!(selection(&rig), (Some(1), None), "undo selects the 40 % stop as before the scrub");
    rig.app().run("edit.redo", json!({})).unwrap();
    rig.fixture.settle();
    assert_eq!(selection(&rig), (None, Some(1)), "redo selects the 60 % stop's diamond again");
    rig.type_into("Location", "30");
    let midpoints: Vec<f64> = fill(&rig.app()).gradient.stops.iter().map(|s| percent(s.midpoint)).collect();
    assert_eq!(midpoints, [50.0, 30.0, 50.0, 50.0], "the 60 % stop's midpoint is set");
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

/// The Location field's events for a gesture: its begin from `from` percent and its updates to `values`.
fn location_gesture(from: f64, values: &[f64]) -> EditEvents<Option<f64>> {
    let id = GestureId::default();
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(from)), "Location".into(), None));
    for v in values {
        events.push(EditEvent::update(id, Some(*v)));
    }
    events
}

/// The gradient behind the stroke proxy as (percent, hex) pairs.
fn stroke_stops(app: &VectorcraftApp) -> Vec<(f64, String)> {
    let Paint::Gradient(g) = crate::panels::current_paints(app).1 else { panic!("a gradient stroke") };
    g.gradient.stops.iter().map(|s| (percent(s.offset), s.color.to_hex())).collect()
}

/// A gesture that ends in the same pass as a step that follows it (a wheel scrub, then an arrow key): the step moves
/// the stop the gesture moved, from where the gesture left it.
#[test]
fn a_step_after_a_location_gesture_in_one_pass_moves_the_same_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    let mut ends = EditEvents::new();
    ends.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    ends.push(EditEvent::set(Mixed::Same(Some(80.0)), Some(81.0), "Location".into(), None));
    apply_location(&mut app, &ends, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (81.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the step moves the stop the gesture moved");
}

/// A step during a Location gesture's live preview moves the stop shown in the field past its neighbor.
#[test]
fn a_step_during_a_location_gesture_moves_the_same_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    assert!(app.session.in_interaction(), "the gesture's preview is live");
    let mut step = EditEvents::new();
    step.push(EditEvent::set(Mixed::Same(Some(80.0)), Some(81.0), "Location".into(), None));
    apply_location(&mut app, &step, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (81.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the step moves the stop shown in Location");
}

/// A Location gesture finds its stop after another edit adds a stop before it.
#[test]
fn a_location_gesture_finds_its_stop_after_another_edit_adds_one() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    let added = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": added})).unwrap();
    let mut update = EditEvents::new();
    update.push(EditEvent::update(GestureId::default(), Some(90.0)));
    apply_location(&mut app, &update, true);
    let expected = vec![
        (0.0, "#ffffff".to_owned()),
        (20.0, "#ff0000".to_owned()),
        (60.0, "#404040".to_owned()),
        (90.0, "#808080".to_owned()),
        (100.0, "#000000".to_owned()),
    ];
    assert_eq!(stops_and_selection(&app), (expected, Some(1)), "the gesture's stop moves and its neighbor stays at 60%");
}

/// A Location gesture finds its stop when removing earlier stops puts its original index outside the list.
#[test]
fn a_location_gesture_finds_its_stop_after_another_edit_removes_earlier_stops() {
    let mut app = app(json!({"gradient": {"stops": five_stops()}}));
    app.run("gradient.selectStop", json!({"index": 3})).unwrap();
    apply_location(&mut app, &location_gesture(60.0, &[20.0]), true);
    let remaining = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": remaining})).unwrap();
    assert_eq!(app.session.selected_stop(), Some(3), "the selected index is outside the remaining stops");
    let mut update = EditEvents::new();
    update.push(EditEvent::update(GestureId::default(), Some(30.0)));
    apply_location(&mut app, &update, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (30.0, "#404040".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the gesture's stop moves and the endpoints stay in place");
}

/// A Location gesture moves no stop when another edit recolors its stop, and its commit closes the preview and
/// leaves no stop selected.
#[test]
fn a_location_gesture_moves_nothing_when_its_stop_is_gone() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored, "angle": 30})).unwrap();
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#ff0000".to_owned()), (100.0, "#000000".to_owned())];
    let mut update = EditEvents::new();
    update.push(EditEvent::update(GestureId::default(), Some(90.0)));
    apply_location(&mut app, &update, true);
    assert_eq!(stops_and_selection(&app), (expected.clone(), Some(1)), "the update leaves every stop in place");
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    assert_eq!(stops_and_selection(&app), (expected, None), "the commit leaves every stop in place and selects no stop");
    assert_eq!(fill(&app).angle, 30.0, "the commit keeps the preview's angle");
    assert!(!app.session.in_interaction(), "the commit closes the preview");
}

/// A Location gesture distinguishes stops with the same color and offset by their opacity.
#[test]
fn a_location_gesture_moves_only_its_own_stop_among_stops_of_its_color() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let added = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#ff0000"},
        {"offset": 0.8, "color": "#808080", "opacity": 0.5},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 0.95, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": added})).unwrap();
    let expected = vec![
        (0.0, "#ffffff".to_owned()),
        (20.0, "#ff0000".to_owned()),
        (80.0, "#808080".to_owned()),
        (80.0, "#808080".to_owned()),
        (95.0, "#404040".to_owned()),
        (100.0, "#000000".to_owned()),
    ];
    assert_eq!(stops_and_selection(&app), (expected, Some(1)), "the preview places both gray stops after the added red stop");
    let opacities = |app: &VectorcraftApp| fill(app).gradient.stops.iter().map(|s| s.opacity).collect::<Vec<_>>();
    assert_eq!(opacities(&app), vec![1.0, 1.0, 0.5, 1.0, 1.0, 1.0], "the half-opaque stop takes the recorded index 2");
    let mut update = EditEvents::new();
    update.push(EditEvent::update(GestureId::default(), Some(90.0)));
    apply_location(&mut app, &update, true);
    let expected = vec![
        (0.0, "#ffffff".to_owned()),
        (20.0, "#ff0000".to_owned()),
        (80.0, "#808080".to_owned()),
        (90.0, "#808080".to_owned()),
        (95.0, "#404040".to_owned()),
        (100.0, "#000000".to_owned()),
    ];
    assert_eq!(stops_and_selection(&app), (expected, Some(1)), "only the fully opaque gray stop moves to 90%");
    assert_eq!(opacities(&app), vec![1.0, 1.0, 0.5, 1.0, 1.0, 1.0], "the gray stop at 80% stays half opaque");
}

/// A Location gesture moves no stop when a changed list puts another identical stop at its recorded index.
#[test]
fn a_location_gesture_moves_nothing_when_identical_stops_are_ambiguous() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 0.8, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 3})).unwrap();
    apply_location(&mut app, &location_gesture(80.0, &[80.0]), true);
    let added = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#ff0000"},
        {"offset": 0.4, "color": "#0000ff"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 0.8, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": added})).unwrap();
    let before = fill(&app).gradient.stops;
    let mut update = EditEvents::new();
    update.push(EditEvent::update(GestureId::default(), Some(90.0)));
    apply_location(&mut app, &update, true);
    assert_eq!(fill(&app).gradient.stops, before, "the gesture moves no stop when the identical stops make its match ambiguous");
}

/// A Location gesture keeps a change made to another stop while it runs: it moves only its own stop.
#[test]
fn a_location_gesture_keeps_a_neighbor_changed_while_it_runs() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#ff0000"},
        {"offset": 0.7, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    let mut end = EditEvents::new();
    end.push(EditEvent::update(GestureId::default(), Some(80.0)));
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#ff0000".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the recolored neighbor stays");
}

/// The Color chip opens the stop a Location scrub is moving, even when it is activated before the scrub ends.
#[test]
fn the_color_chip_opens_the_stop_a_location_scrub_moves() {
    // The popover opens, and selects its stop, only in an app with a window.
    let mut app = crate::testing::windowed(app(json!({"gradient": {"stops": four_stops()}})));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let mut rig = Rig::new(app);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    let chip = rig.target("Edit the stop");
    rig.fixture.access(AccessActionKind::Click, &chip).settle();
    assert_eq!(rig.app().session.selected_stop(), Some(2), "the chip selects the moved stop for its popover");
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

/// The eyedropper selects the stop a Location scrub is moving before sampling its color.
#[test]
fn the_eyedropper_samples_into_the_stop_a_location_scrub_moves() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    let dropper = rig.target("Eyedropper: click the art to sample the stop's colour");
    rig.fixture.access(AccessActionKind::Click, &dropper).settle();
    assert_eq!(rig.app().session.selected_stop(), Some(2), "the eyedropper selects the moved stop for sampling");
}

/// A Location gesture begun on the fill's stop does not write the fill's stops into the stroke when the stroke's stop
/// of the same index is selected before the gesture ends.
#[test]
fn a_location_gesture_keeps_to_the_gradient_it_began_on() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    let stroke = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.3, "color": "#00ff00"},
        {"offset": 0.7, "color": "#0000ff"},
        {"offset": 1, "color": "#ffff00"},
    ]);
    app.run("paint.setStroke", json!({"gradient": {"stops": stroke}})).unwrap();
    app.session.fill_active = true;
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.session.fill_active = false;
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(30.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    let expected = vec![(0.0, "#ff0000".to_owned()), (30.0, "#00ff00".to_owned()), (70.0, "#0000ff".to_owned()), (100.0, "#ffff00".to_owned())];
    assert_eq!(stroke_stops(&app), expected, "the fill gesture's Commit leaves the stroke's stops unchanged");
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
        let tgt = ColorTarget::stop(&app, active_paint(&app), 2);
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

/// A Location scrub that begins inside another edit's preview and loses its stop before its first write leaves that
/// preview open on its Commit.
#[test]
fn a_location_commit_before_its_first_write_leaves_another_edits_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#ff0000"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    assert!(app.session.in_interaction(), "the Commit leaves the other edit's preview open");
    app.session.cancel_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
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

/// A Location cancel after its preview is restored keeps the original stop selected among identical stops.
#[test]
fn a_location_cancel_after_restoring_the_preview_keeps_the_original_stop_selected() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    app.session.cancel_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "canceling the interaction restores the original stops");
    assert!(!app.session.in_interaction(), "the preview ends before the field receives its Cancel event");
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::UndoDuringGesture, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), Some(1), "the Cancel keeps stop 1 selected instead of the identical stop at 80%");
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

/// While a Location scrub has moved the selected stop past a neighbor, the panel shows that stop: Location gives its
/// location and the slider marks it, not the neighbor that took its place in the list.
#[test]
fn a_location_scrub_shows_the_stop_it_moves() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    let stops = fill(&rig.app()).gradient.stops;
    let moved = stops.iter().position(|s| s.color.to_hex() == "#808080");
    assert_eq!(moved, Some(2), "the preview has the stop past its neighbor: {stops:?}");
    assert_eq!(rig.number("Location"), Some(80.0), "Location shows the stop being moved");
    let marked = |name: &str| rig.fixture.tree().selected_of(rig.target(name).node) == Some(true);
    assert_eq!((marked("Color stop 2 of 4"), marked("Color stop 3 of 4")), (false, true), "the slider marks the stop being moved");
    rig.fixture.release_at(at + vec2(40.0, 0.0));
    assert_eq!(rig.app().session.selected_stop(), Some(2), "the stop stays selected after the release");
}

/// A Location scrub keeps showing its stop when another edit removes earlier stops.
#[test]
fn a_location_scrub_shows_its_stop_after_another_edit_removes_earlier_stops() {
    let mut rig = rig_with_stop(&five_stops(), 3);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(-40.0, 0.0));
    let remaining = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.2, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": remaining})).unwrap();
    rig.fixture.frame(vec![]);
    assert_eq!(rig.number("Location"), Some(20.0), "Location shows the moved stop");
    assert!(!rig.disabled("Location"), "Location stays enabled for the moved stop");
    rig.fixture.release_at(at + vec2(-40.0, 0.0));
    assert_eq!(rig.app().session.selected_stop(), Some(1), "the stop stays selected after the release");
}

/// A Location scrub shows no selected stop when another edit changes the moved stop's color.
#[test]
fn a_location_scrub_shows_no_stop_after_another_edit_changes_its_color() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    rig.fixture.frame(vec![]);
    assert!(rig.disabled("Delete Stop"), "Delete Stop is disabled when the moved stop cannot be identified");
    assert!(
        (1..=4).all(|i| rig.fixture.tree().selected_of(rig.target(&format!("Color stop {i} of 4")).node) != Some(true)),
        "the slider marks no color stop when the moved stop cannot be identified"
    );
    rig.fixture.release_at(at + vec2(40.0, 0.0));
}

/// A Location scrub whose moved stop another edit recolors ends at the next frame: the preview's stops stay, no stop
/// is selected, and the rest of the drag moves nothing.
#[test]
fn a_location_scrub_whose_stop_is_recolored_ends_with_no_stop_selected() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    rig.fixture.frame(vec![]);
    assert!(!rig.app().session.in_interaction(), "the frame closes the preview of the gesture whose stop is lost");
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#ff0000".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&rig.app()), (expected.clone(), None), "the other edit stays and no stop is selected");
    rig.fixture.release_at(at + vec2(80.0, 0.0));
    assert_eq!(stops_and_selection(&rig.app()), (expected, None), "the rest of the drag moves no stop");
    assert!(rig.disabled("Delete Stop"), "Delete Stop is disabled with no stop selected");
}

/// Losing the moved stop announces the cleared selection in that frame and retires the scrub.
#[test]
fn a_location_scrub_announces_when_its_stop_is_recolored() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    let at = rig.at("Location");
    rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
    assert!(rig.app().session.in_interaction(), "the scrub keeps its preview open");
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    rig.app().session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    rig.fixture.frame(vec![]);
    assert_eq!(rig.app().session.selected_stop(), None, "the lost stop clears the selection");
    let message = tl!("The stop was changed by another edit. No stop is selected.");
    let announces = |rig: &Rig| {
        let tree = rig.fixture.tree();
        tree.keys().into_iter().any(|key| tree.role_of(key) == Some(craft::ui::contract::Role::STATUS) && tree.name_of(key) == Some(message))
    };
    assert!(announces(&rig), "the cleared selection is announced in the frame where the stop is lost");
    // The status node keeps an announcement for a quarter second after its frame.
    rig.fixture.advance(0.5).frame(vec![]);
    assert!(!announces(&rig), "a later frame does not announce it again");
    rig.fixture.release_at(at + vec2(80.0, 0.0));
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

/// Clearing history during a Location gesture keeps its preview and selects the moved stop.
#[test]
fn a_location_gesture_committed_by_clear_history_keeps_the_moved_stop_selected() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.run("edit.clearHistory", json!({})).unwrap();
    assert!(!app.session.in_interaction(), "clearing history commits the Location preview");
    end_lost_location_scrub(&mut app);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the committed stops keep #808080 at 80 percent and its neighbor at 60 percent");
    assert_eq!(app.session.selected_stop(), Some(2), "the moved #808080 stop stays selected after clearing history");
}

/// Clearing history during a Location gesture on the default fill selects the moved stop without changing the document.
#[test]
fn a_default_location_gesture_committed_by_clear_history_keeps_the_moved_stop_selected() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "no artwork is selected");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let document = app.session.active().unwrap().doc.clone();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    assert!(Arc::ptr_eq(&document, &app.session.active().unwrap().doc), "the default fill scrub keeps the same document");
    app.run("edit.clearHistory", json!({})).unwrap();
    assert!(!app.session.in_interaction(), "clearing history commits the Location preview");
    end_lost_location_scrub(&mut app);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the default fill keeps the committed stops");
    assert_eq!(app.session.selected_stop(), Some(2), "the moved stop stays selected after clearing history");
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

/// Clearing history after another edit recolors a neighbor keeps the uniquely identified moved stop selected.
#[test]
fn a_location_gesture_committed_by_clear_history_keeps_its_stop_selected_after_a_neighbor_is_recolored() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#ff0000"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    app.run("edit.clearHistory", json!({})).unwrap();
    end_lost_location_scrub(&mut app);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#ff0000".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the recolored neighbor stays and the moved #808080 stop is selected");
}

/// After clearing history commits a Location scrub, the first frame marks and shows the moved stop.
#[test]
fn a_location_scrub_committed_by_clear_history_shows_the_same_stop_in_the_ramp_and_fields() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    apply_location(&mut rig.app(), &location_gesture(40.0, &[70.0, 80.0]), true);
    rig.app().run("edit.clearHistory", json!({})).unwrap();
    rig.fixture.frame(vec![]);
    assert_eq!(rig.number("Location"), Some(80.0), "the fields show the committed stop at 80 percent");
    let marked = |name: &str| rig.fixture.tree().selected_of(rig.target(name).node) == Some(true);
    assert_eq!(
        (marked("Color stop 2 of 4"), marked("Color stop 3 of 4")),
        (false, true),
        "the ramp marks the same moved stop the fields show in the first frame after clearing history"
    );
}

/// When Clear History commits a Location scrub and Reverse Gradient runs in the next panel pass, that pass settles the
/// selection against the reversed stops, and the ramp and fields show the moved stop in the reversed list.
#[test]
fn a_location_scrub_committed_by_clear_history_then_reversed_shows_the_moved_stop() {
    let mut rig = rig_with_stop(&four_stops(), 1);
    apply_location(&mut rig.app(), &location_gesture(40.0, &[50.0]), true);
    let reverse = rig.target("Reverse Gradient");
    rig.fixture.press(&reverse);
    rig.app().run("edit.clearHistory", json!({})).unwrap();
    // The pass that reverses the gradient is the frame's last, as when egui has no pass left to run it again.
    rig.fixture.ctx().options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    rig.fixture.release(&reverse);
    assert_eq!(rig.fixture.passes(), 1, "the release frame runs one pass");
    let (stops, selected) = stops_and_selection(&rig.app());
    let expected = vec![(0.0, "#000000".to_owned()), (40.0, "#404040".to_owned()), (50.0, "#808080".to_owned()), (100.0, "#ffffff".to_owned())];
    assert_eq!((stops, selected), (expected, Some(2)), "the moved #808080 stop is selected at 50 percent in the reversed list");
    assert_eq!(rig.number("Location"), Some(50.0), "the fields show the moved stop, not the #404040 stop at its old index");
    let marked = |name: &str| rig.fixture.tree().selected_of(rig.target(name).node) == Some(true);
    assert_eq!(
        (marked("Color stop 2 of 4"), marked("Color stop 3 of 4")),
        (false, true),
        "the ramp marks the moved stop in the reversed list in the same pass"
    );
}

/// Restoring a Location preview keeps the original stop selected when the moved stop matched a neighbor.
#[test]
fn a_rolled_back_location_scrub_keeps_the_original_stop_selected() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    apply_location(&mut app, &location_gesture(40.0, &[60.0]), true);
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "the original four stops stay restored");
    assert_eq!(app.session.selected_stop(), Some(1), "the original stop stays selected instead of its identical neighbor");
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

/// Canceling a Location scrub and an endpoint recolor keeps the original stop selected.
#[test]
fn a_location_scrub_canceled_with_an_earlier_recolor_keeps_the_original_stop_selected() {
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let recolored = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.begin_interaction("Endpoint recolor").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[60.0]), true);
    app.session.cancel_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "canceling restores the original four stops with a white endpoint");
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

/// Losing a Location scrub's stop commits the preview it opened after a Typing interaction.
#[test]
fn a_location_scrub_whose_stop_disappears_commits_its_preview_after_typing() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.session.begin_interaction("Typing").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    assert!(app.session.in_interaction(), "the Typing preview is open before the gesture");
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().label, "Gradient", "the scrub replaces the Typing interaction");
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let stops = fill(&app).gradient.stops;
    end_lost_location_scrub(&mut app);
    assert!(!app.session.in_interaction(), "losing the moved stop commits the preview the scrub opened");
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    assert_eq!(fill(&app).gradient.stops, stops, "committing keeps the recolored stops");
}

/// Losing a Location scrub's stop leaves the interaction it joined open for its owner to cancel.
#[test]
fn a_location_scrub_whose_stop_disappears_leaves_its_joined_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    end_lost_location_scrub(&mut app);
    assert!(app.session.in_interaction(), "losing the moved stop leaves the other edit's preview open");
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app.session.cancel_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
}

/// A Location scrub's Commit with its stop lost leaves the interaction it joined open for its owner to cancel.
#[test]
fn a_location_commit_with_a_lost_stop_leaves_its_joined_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    assert!(app.session.in_interaction(), "the Commit leaves the other edit's preview open");
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app.session.cancel_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
}

/// Releases a Location scrub of stop 1 to 80% inside another edit's preview, and returns the app and the stops from
/// before that preview.
fn released_into_a_joined_preview() -> (VectorcraftApp, Vec<GradientStop>) {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    (app, before)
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

/// Committing the preview a released Location scrub joined selects the moved stop.
#[test]
fn a_committed_joined_preview_selects_the_released_location_stop() {
    let (mut app, _) = released_into_a_joined_preview();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), Some(2), "the moved stop is selected");
}

/// A second Location scrub inside the preview a released scrub joined moves the stop the field shows.
#[test]
fn a_second_location_scrub_in_a_joined_preview_moves_the_shown_stop() {
    let (mut app, _) = released_into_a_joined_preview();
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (90.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app).0, expected, "the moved stop moves again and its neighbor stays");
}

/// When the owner of a joined preview recolors the stop a second Location scrub moved and commits, the selection is
/// cleared rather than left on the unchanged neighbor at the selected index.
#[test]
fn a_second_location_scrubs_stop_recolored_in_its_joined_preview_clears_the_selection() {
    let (mut app, _) = released_into_a_joined_preview();
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.9, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "the #404040 neighbor is not left selected");
}

/// When the owner of a joined preview puts the stop a second Location scrub moved back where that scrub began, edits
/// the neighbor and commits, the restored stop is selected rather than the neighbor at the selected index.
#[test]
fn a_second_location_scrubs_stop_restored_in_its_joined_preview_is_selected() {
    let (mut app, _) = released_into_a_joined_preview();
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    let restored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#505050"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": restored})).unwrap();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), Some(2), "the restored #808080 stop at 80 percent is selected");
}

/// When the owner of a joined preview restores the stop a second Location scrub moved twice over, the restored stop
/// cannot be identified and the selection is cleared.
#[test]
fn a_second_location_scrubs_stop_restored_twice_in_its_joined_preview_clears_the_selection() {
    let (mut app, _) = released_into_a_joined_preview();
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    let restored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": restored})).unwrap();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "neither #808080 stop at 80 percent is selected");
}

/// When a second Location scrub begins on one of two identical stops in a joined preview and its stop is recolored
/// there, the unchanged twin is not selected in its place.
#[test]
fn a_second_location_scrub_begun_on_one_of_two_identical_stops_does_not_select_the_twin() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    let twins = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": twins})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(50.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(50.0)));
    apply_location(&mut app, &end, true);
    let recolored: Vec<Value> = fill(&app)
        .gradient
        .stops
        .iter()
        .map(|s| {
            let color = if percent(s.offset) == 50.0 { "#ff0000".to_owned() } else { s.color.to_hex() };
            json!({"offset": s.offset, "color": color})
        })
        .collect();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "the unchanged #808080 twin at 80 percent is not selected");
}

/// A canceled Location preview followed by a recolor of the restored stop cannot be told from a kept preview whose
/// stop was lost, so the selection is cleared and the loss reported rather than another stop left selected.
#[test]
fn a_canceled_location_preview_then_a_recolor_of_its_stop_clears_the_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.session.cancel_interaction().unwrap();
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#ff00ff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": recolored})).unwrap();
    assert!(end_lost_location_scrub(&mut app), "the loss is reported");
    assert_eq!(app.session.selected_stop(), None, "no stop is selected");
}

/// A kept Location preview whose moved stop is lost clears the selection even when another stop now sits at the
/// starting stop's location.
#[test]
fn a_kept_location_preview_with_a_neighbor_at_the_starting_location_clears_the_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    app.session.commit_interaction().unwrap();
    assert!(end_lost_location_scrub(&mut app), "the loss is reported");
    assert_eq!(app.session.selected_stop(), None, "the neighbor is not left selected");
}

/// A Location scrub that landed on an identical stop moves nothing after another edit removes one of the pair.
#[test]
fn a_location_scrub_on_an_identical_pair_moves_nothing_after_one_is_removed() {
    let pair = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = app(json!({"gradient": {"stops": pair}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let removed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": removed})).unwrap();
    let stops = fill(&app).gradient.stops;
    let mut more = EditEvents::new();
    more.push(EditEvent::update(GestureId::default(), Some(90.0)));
    apply_location(&mut app, &more, true);
    assert_eq!(fill(&app).gradient.stops, stops, "the surviving stop does not move");
}

/// A Location scrub's Cancel with its stop lost in the preview it joined clears the selection, reports the loss and
/// leaves that preview open.
#[test]
fn a_location_cancel_with_a_lost_stop_in_a_joined_preview_clears_the_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let changed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": changed})).unwrap();
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert!(app.session.in_interaction(), "the other edit's preview stays open");
    assert_eq!(app.session.selected_stop(), None, "no stop is selected");
    assert!(end_lost_location_scrub(&mut app), "the next pass reports the loss");
}

/// A Location scrub's Cancel leaves the preview it joined open for the edit that opened it, and canceling that
/// preview keeps the original stop selected.
#[test]
fn a_location_cancel_leaves_its_joined_preview_open() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert!(app.session.in_interaction(), "the other edit's preview stays open");
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original stop stays selected");
}

/// Stops of [`four_stops`] after a Location scrub to 80 percent, with the moved #808080 stop recolored.
fn moved_and_recolored() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// A Location scrub's Commit with its stop lost in the preview it joined reports the loss in the next pass.
#[test]
fn a_location_commit_with_a_lost_stop_in_a_joined_preview_reports_the_loss() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    assert!(end_lost_location_scrub(&mut app), "the next pass reports the loss");
}

/// When the owner of a joined preview cancels it after a Location scrub's stop was lost there, the original stop is
/// selected again; when the owner commits it, the selection stays cleared.
#[test]
fn a_rolled_back_joined_preview_restores_the_stop_a_lost_location_scrub_began_on() {
    for (end, owner_cancels) in [("cancel", true), ("commit", true), ("cancel", false), ("commit", false)] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
        let mut events = EditEvents::new();
        if end == "cancel" {
            events.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
        } else {
            events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
        }
        apply_location(&mut app, &events, true);
        assert_eq!(app.session.selected_stop(), None, "the gesture's {end} clears the selection");
        if owner_cancels {
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
            assert_eq!(app.session.selected_stop(), Some(1), "after the gesture's {end}, the original stop is selected again");
        } else {
            app.session.commit_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), None, "after the gesture's {end}, the committed lost stop stays unselected");
        }
    }
}

/// With the Live Paint Bucket active, the joined preview edits the tool's fill and leaves the document in place:
/// canceling it still selects the stop a lost Location scrub began on, and committing it keeps the selection cleared.
#[test]
fn a_rolled_back_bucket_preview_restores_the_stop_a_lost_location_scrub_began_on() {
    for owner_cancels in [true, false] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        app.select_tool("livePaintBucket");
        app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        let doc = Arc::clone(&app.session.active().unwrap().doc);
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
        assert!(Arc::ptr_eq(&doc, &app.session.active().unwrap().doc), "the preview edits the tool's fill, not the document");
        let mut cancel = EditEvents::new();
        cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
        apply_location(&mut app, &cancel, true);
        assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
        if owner_cancels {
            app.session.cancel_interaction().unwrap();
            app.begin_interaction("Later edit").unwrap();
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
            assert_eq!(app.session.selected_stop(), Some(1), "the original stop is selected again after a later canceled edit");
        } else {
            app.session.commit_interaction().unwrap();
            app.begin_interaction("Later edit").unwrap();
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(app.session.selected_stop(), None, "a later canceled edit does not restore the committed lost stop");
        }
    }
}

/// With the Live Paint Bucket active, an edit that removes the original stop after the joined preview is canceled and
/// before the panel settles clears the selection rather than leave its neighbor selected.
#[test]
fn a_canceled_bucket_preview_then_a_removed_stop_clears_the_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.select_tool("livePaintBucket");
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut events = EditEvents::new();
    events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    events.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(80.0)), "Location".into(), None));
    apply_location(&mut app, &events, true);
    app.session.cancel_interaction().unwrap();
    let removed = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": removed})).unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "the 60 percent neighbor is not left selected");
}

/// With the Live Paint Bucket active, a second Location scrub that moves the stop back before the joined preview is
/// canceled keeps the original stop selected.
#[test]
fn a_canceled_bucket_preview_after_a_second_scrub_moved_the_stop_back_keeps_the_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.select_tool("livePaintBucket");
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    let mut events = EditEvents::new();
    events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    events.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(GestureId::new(1), Some(40.0)));
    apply_location(&mut app, &events, true);
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling restores the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original 40 percent stop stays selected");
}

/// A Location scrub of an object's fill that ends back on its starting location keeps the stop selected when the
/// joined preview is canceled, while the new-art fill is a plain color.
#[test]
fn a_canceled_joined_preview_after_a_scrub_back_to_the_start_keeps_the_objects_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 40.0]), true);
    let mut events = EditEvents::new();
    events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(40.0)));
    events.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(40.0)), "Location".into(), None));
    apply_location(&mut app, &events, true);
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling keeps the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the 40 percent stop stays selected");
}

/// With the Live Paint Bucket active, an edit that recolors only a neighbor after the joined preview is canceled keeps
/// the original stop selected.
#[test]
fn a_canceled_bucket_preview_then_a_recolored_neighbor_keeps_the_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.select_tool("livePaintBucket");
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut events = EditEvents::new();
    events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    events.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(80.0)), "Location".into(), None));
    apply_location(&mut app, &events, true);
    app.session.cancel_interaction().unwrap();
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": recolored})).unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), Some(1), "the unchanged 40 percent stop stays selected");
}

/// With the Live Paint Bucket active, a joined preview that moved the stop before a Location scrub moved it back keeps
/// the original stop selected when it is canceled.
#[test]
fn a_canceled_bucket_preview_that_moved_the_stop_first_keeps_the_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.select_tool("livePaintBucket");
    app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    let moved = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.5, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    apply_location(&mut app, &location_gesture(50.0, &[40.0]), true);
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling restores the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original 40 percent stop stays selected");
}

/// A second Location scrub begun after a released one in a joined preview keeps the first one's settlement when the
/// owner ends that preview before the second scrub writes: a commit selects the moved stop, now at index 2, and a
/// cancel keeps the original stop at index 1, for the object's fill and for the Live Paint Bucket's.
#[test]
fn a_joined_preview_ended_before_a_second_scrub_writes_settles_the_first_scrubs_stop() {
    for (bucket, owner_cancels) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut app = app(json!({"gradient": {"stops": four_stops()}}));
        if bucket {
            app.select_tool("livePaintBucket");
            app.run("paint.setFill", json!({"gradient": {"stops": four_stops()}})).unwrap();
        }
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fill(&app).gradient.stops;
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
        apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
        let mut events = EditEvents::new();
        events.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
        events.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(80.0)), "Location".into(), None));
        apply_location(&mut app, &events, true);
        if owner_cancels {
            app.session.cancel_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(fill(&app).gradient.stops, before, "bucket {bucket}: canceling restores the original four stops");
            assert_eq!(app.session.selected_stop(), Some(1), "bucket {bucket}: the original 40 percent stop stays selected");
        } else {
            app.session.commit_interaction().unwrap();
            end_lost_location_scrub(&mut app);
            assert_eq!(fill(&app).gradient.stops[2].color.to_hex(), "#808080", "bucket {bucket}: the commit keeps the moved stop at index 2");
            assert_eq!(app.session.selected_stop(), Some(2), "bucket {bucket}: the moved stop is selected, not its 60 percent neighbor");
        }
    }
}

/// When the owner of a joined preview puts the original stops back and commits before a second Location scrub writes,
/// the original stop, back at index 1, stays selected.
#[test]
fn a_joined_preview_committed_with_the_original_stops_before_a_second_scrub_writes_keeps_the_stop() {
    let (mut app, before) = released_into_a_joined_preview();
    let mut begin = EditEvents::new();
    begin.push(EditEvent::begin(GestureId::new(1), Mixed::Same(Some(80.0)), "Location".into(), None));
    apply_location(&mut app, &begin, true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    app.session.commit_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "the commit keeps the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original 40 percent stop stays selected");
}

/// Joins another edit's preview showing `preview`, selects stop `select`, scrubs it to 80 percent, previews `lost` so its
/// stop is lost, and cancels the scrub; returns the app with the joined preview still open.
fn lost_in_a_joined_preview(preview: Value, select: usize, lost: Value) -> VectorcraftApp {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": preview})).unwrap();
    app.run("gradient.selectStop", json!({"index": select})).unwrap();
    let from = percent(fill(&app).gradient.stops[select].offset);
    apply_location(&mut app, &location_gesture(from, &[80.0]), true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": lost})).unwrap();
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app
}

/// A stop the joined preview added and a lost Location scrub began on is not restored by index after that preview is
/// canceled, since another stop sits at that index then.
#[test]
fn a_canceled_joined_preview_does_not_restore_a_stop_it_added() {
    let added = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.5, "color": "#ffaa00"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    let lost = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    let mut app = lost_in_a_joined_preview(added, 2, lost);
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), None, "the #404040 stop now at index 2 is not selected");
}

/// After two Location scrubs move the same stop past its neighbor in a joined preview and the second one loses it,
/// canceling that preview selects the original stop again.
#[test]
fn a_canceled_joined_preview_restores_the_stop_two_location_scrubs_moved() {
    let (mut app, before) = released_into_a_joined_preview();
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let lost = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.9, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": lost})).unwrap();
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(id, CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(fill(&app).gradient.stops, before, "canceling the other edit restores the original four stops");
    assert_eq!(app.session.selected_stop(), Some(1), "the original 40 percent stop is selected again");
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

/// A Location scrub's stop lost in a joined preview and found by the panel pass is selected again when the owner
/// cancels that preview.
#[test]
fn a_joined_preview_canceled_after_the_panel_lost_its_location_stop_restores_the_selection() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[80.0]), true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
    assert!(end_lost_location_scrub(&mut app), "the panel pass reports the loss");
    app.session.cancel_interaction().unwrap();
    end_lost_location_scrub(&mut app);
    assert_eq!(app.session.selected_stop(), Some(1), "the original stop is selected again");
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

/// A Location scrub that begins after another edit changed the tracked stop in the same frame moves nothing and
/// leaves the selection to the loss check, rather than moving the neighbor at the selected index.
#[test]
fn a_location_scrub_begun_after_its_tracked_stop_changed_moves_nothing() {
    let (mut app, _) = released_into_a_joined_preview();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved_and_recolored()})).unwrap();
    let stops = fill(&app).gradient.stops;
    let id = GestureId::new(1);
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(80.0)), "Location".into(), None));
    events.push(EditEvent::update(id, Some(90.0)));
    apply_location(&mut app, &events, true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(id, Mixed::Same(Some(80.0)), Some(90.0)));
    apply_location(&mut app, &end, true);
    assert_eq!(fill(&app).gradient.stops, stops, "neither the recolored stop nor its #404040 neighbor moves");
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    assert!(app.session.in_interaction(), "the other edit's preview stays open");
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

/// A canceled Location preview followed by another edit of a neighbor keeps the original stop selected.
#[test]
fn a_canceled_location_preview_then_a_neighbor_edit_keeps_the_original_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0, 80.0]), true);
    app.session.cancel_interaction().unwrap();
    let recolored = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": recolored})).unwrap();
    assert!(!end_lost_location_scrub(&mut app), "no loss is reported");
    assert_eq!(app.session.selected_stop(), Some(1), "the original stop stays selected");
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

/// A held Location scrub writes nothing after another edit ends its preview, even before the panel settles.
#[test]
fn a_location_update_after_another_edit_ends_its_preview_writes_nothing() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    app.session.commit_interaction().unwrap();
    let stops = fill(&app).gradient.stops;
    let mut more = EditEvents::new();
    more.push(EditEvent::update(GestureId::default(), Some(80.0)));
    apply_location(&mut app, &more, true);
    assert!(!app.session.in_interaction(), "the update opens no new preview");
    assert_eq!(fill(&app).gradient.stops, stops, "the update does not move the stop");
}

/// Losing a Location scrub's stop after another edit commits its preview clears the selection and reports the loss.
#[test]
fn a_location_scrub_whose_committed_preview_lost_its_stop_clears_the_selection() {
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
    assert!(end_lost_location_scrub(&mut app), "the loss is reported");
    assert_eq!(app.session.selected_stop(), None, "no stop is selected");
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

/// A mirrored conic's Aspect Ratio field shows the extent's size, and a typed value keeps the
/// sweep mirrored (the field's value times the mirror's sign).
#[test]
fn the_aspect_field_keeps_a_mirrored_conic_mirrored() {
    let mut rig = Rig::new(app(json!({"gradient": {"kind": "conic", "aspect": -50}})));
    assert_eq!(rig.number("Aspect Ratio"), Some(50.0), "the size shows");
    rig.type_into("Aspect Ratio", "80");
    let geom = fill(&rig.app()).geom.unwrap();
    assert!((geom.aspect + 0.8).abs() < 1e-9 && geom.is_mirrored(), "{geom:?}");
}

/// With nothing selected, and while the Live Paint Bucket is active, the Aspect Ratio field is
/// disabled: the default gradient fits each object and has no aspect. A centred gradient on a
/// selected object takes one.
#[test]
fn the_aspect_field_is_dimmed_for_the_default_gradient() {
    for bucket in [false, true] {
        let mut app = app(json!({"gradient": {"kind": "radial"}}));
        if bucket {
            app.select_tool("livePaintBucket");
        } else {
            app.run("select.set", json!({"ids": []})).unwrap();
        }
        let rig = Rig::new(app);
        assert!(rig.disabled("Aspect Ratio"), "bucket {bucket}: the default gradient has no aspect");
    }
    let rig = Rig::new(app(json!({"gradient": {"kind": "radial"}})));
    assert!(!rig.disabled("Aspect Ratio"), "a radial gradient on the selected rectangle");
}

/// Cmd/Ctrl-click on the Gradient Fill box gives an unpainted stroke (no paint, no weight) the
/// White, Black gradient with the 1 pt weight, so the gradient shows.
#[test]
fn cmd_click_on_the_gradient_fill_box_gives_an_unpainted_stroke_its_weight() {
    let mut app = app(json!({"color": "#336699"}));
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let stroke = |app: &VectorcraftApp| {
        let st = app.session.doc().unwrap();
        let n = st.doc.node(st.selection.objects[0]).unwrap();
        n.appearance.stroke().map(|s| (s.paint.clone(), s.width)).unwrap()
    };
    assert_eq!(stroke(&app).1, 0.0);
    app.session.fill_active = false;
    let mut rig = Rig::new(app);
    rig.cmd_click("Gradient Fill");
    let (paint, width) = stroke(&rig.app());
    let Paint::Gradient(g) = paint else { panic!("expected a gradient stroke, got {paint:?}") };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(width, 1.0, "the stroke gets the 1 pt default");
}

/// With characters selected with the Type tool, Cmd/Ctrl-click on the Gradient Fill box gives
/// only those characters the White, Black gradient, as one undo step.
#[test]
fn cmd_click_on_the_gradient_fill_box_resets_only_the_selected_characters() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Sample Text", "size": 24})).unwrap()["id"].clone();
    let id = NodeId(id.as_u64().unwrap());
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 6}));
    let runs = |app: &VectorcraftApp| match app.session.doc().unwrap().doc.node(id).map(|n| &n.kind) {
        Some(vectorcraft_doc::NodeKind::Text(t)) => t.runs.iter().map(|r| (r.text.clone(), r.style.fill.clone())).collect::<Vec<_>>(),
        k => panic!("expected type, got {k:?}"),
    };
    let before = runs(&app)[0].1.clone();
    let mut rig = Rig::new(app);
    rig.cmd_click("Gradient Fill");
    let after = runs(&rig.app());
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].0, "Sample");
    let Paint::Gradient(g) = &after[0].1 else { panic!("expected a gradient fill, got {:?}", after[0].1) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(g.gradient.stops.iter().map(|s| s.color.to_hex()).collect::<Vec<_>>(), ["#ffffff", "#000000"]);
    assert_eq!(after[1], (" Text".to_string(), before.clone()), "the rest keeps its fill");
    rig.app().run("edit.undo", json!({})).unwrap();
    assert!(runs(&rig.app()).iter().all(|(_, f)| *f == before), "one undo step");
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

/// `app` with a CMYK document whose gradient fill keeps the RGB colors of `stops`.
fn cmyk_app_with_rgb_stops(stops: &Value) -> VectorcraftApp {
    let mut app = app(json!({"gradient": {}}));
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": true})).unwrap();
    app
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
    assert!(recolor_selected(&mut app, blue, &json!({"swatch": "Vivid Blue"})));
    let mut panel = Panel::new(app, show);
    assert_shown_printable(&mut panel, blue, 1);
    assert_eq!(fill(&panel.app()).freeform.map(|f| f.points[1].color), Some(blue), "the point keeps its color");
}

/// The slider of a CMYK document shows printable colors and edits the stored ones: dragging a stop over several frames
/// and adding a stop leave the same stops as in an RGB document, one undo step each.
#[test]
fn slider_edits_in_a_cmyk_document_keep_the_stored_colors() {
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 0.3, "color": "#00ff00"}, {"offset": 1, "color": "#ff00ff"}]);
    let edited = |app: VectorcraftApp| {
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut rig = Rig::new(app);
        let (first, second, last) = (rig.at("Color stop 1 of 3"), rig.at("Color stop 2 of 3"), rig.at("Color stop 3 of 3"));
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        let width = last.x - first.x;
        rig.fixture.frame(vec![egui::Event::PointerMoved(second)]);
        rig.fixture.frame(vec![button(second, true)]);
        for step in [0.1, 0.2, 0.3] {
            rig.fixture.frame(vec![egui::Event::PointerMoved(second + vec2(width * step, 0.0))]);
            rig.fixture.frame(Vec::new());
            assert!(rig.app().session.in_interaction(), "the drag goes on");
        }
        rig.fixture.frame(vec![button(second + vec2(width * 0.3, 0.0), false)]);
        rig.fixture.settle();
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 1, "the drag is one undo step");
        let dragged = fill(&rig.app()).gradient.stops;
        // Insert adds a stop after the selected one.
        rig.click("Color stop 1 of 3");
        rig.fixture.key(Key::Insert, Modifiers::NONE).settle();
        assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo + 2, "the added stop is one undo step");
        (dragged, fill(&rig.app()).gradient.stops)
    };
    let rgb = edited(app(json!({"gradient": {"stops": stops}})));
    assert_eq!(rgb.0.iter().map(|s| s.color).collect::<Vec<_>>(), [Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0), Color::rgb8(255, 0, 255)]);
    assert!((rgb.0[1].offset - 0.6).abs() < 0.02, "the drag moved the stop to {}", rgb.0[1].offset);
    assert_eq!(rgb.1.len(), 4, "Insert added a stop");
    assert_eq!(edited(cmyk_app_with_rgb_stops(&stops)), rgb);
}

#[test]
fn the_stop_eyedropper_arms_the_eyedropper_for_the_stop() {
    let mut app = app(json!({"gradient": {}}));
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let rig = Rig::new(app);
    assert!(rig.fixture.by_label("#FFFFFF").is_some(), "the stop's colour row");
    stop_eyedropper(&mut rig.app());
    {
        let app = rig.app();
        assert_eq!((app.session.tool_id(), app.session.tool_options()), ("eyedropper", json!({"stop": "gradient", "brushKeyColor": false})));
    }
    // A second click on the eyedropper while the pick is armed still hands back to the Gradient tool.
    stop_eyedropper(&mut rig.app());
    assert_eq!(rig.app().session.tool_options()["stop"], "gradient");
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

// ---------- the panel in the app window ----------

/// A selected gradient stop: the panel shows its Color row.
fn select_a_stop(app: &mut VectorcraftApp) {
    app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
}

/// The Gradient panel shown at `place` in the whole app window over a selected rectangle that `setup` paints, drawn
/// in `lang`, with the catalog strings `names` as `lang` shows them. The Gradient Fill box is always asked for, so a
/// docked panel is found by it.
fn shown(lang: &str, place: Place, setup: fn(&mut VectorcraftApp), names: &[&str]) -> Shown {
    let mut app = super::super::tests_appearance::app_with_rect();
    setup(&mut app);
    let asked: Vec<&str> = names.iter().copied().chain(["Gradient Fill"]).collect();
    floated(app, "gradient", lang, place, &asked)
}

/// Docked, every control of the panel stays inside its column, with a solid fill (the panel shows its notice) and
/// with a stop selected (its Color row), in languages with longer words.
#[test]
fn the_gradient_panel_stays_inside_its_dock_column() {
    for lang in ["en", "fr", "de"] {
        for setup in [|_: &mut VectorcraftApp| {}, select_a_stop] {
            let panel = shown(lang, Place::Docked, setup, &[]);
            let past = panel.past(panel.nodes.clone());
            assert!(past.is_empty(), "past the docked panel in {lang}: {past:?}");
        }
    }
}

/// In a panel at the narrowest panel width the Type, Method, Spread and stop rows wrap: their controls stay inside
/// the panel, except the last type button. The five type buttons are one `Segmented` control, which keeps its
/// segments on one line, so at this width Freeform Gradient reaches 2 pt past the panel's right edge. The test
/// holds that button to the 2 pt until the widget can wrap its segments.
#[test]
fn the_gradient_rows_wrap_in_a_narrow_panel() {
    /// How far Freeform Gradient reaches past the panel's right edge at the narrowest width.
    const TYPE_OVERFLOW: f32 = 2.0;
    let names = [
        "Linear Gradient",
        "Radial Gradient",
        "Conic Gradient",
        "Diamond Gradient",
        "Edit Gradient",
        "Method",
        "Midpoints",
        "Spread",
        "Repeats",
        "Opacity",
        "Location",
        "Delete Stop",
    ];
    for lang in ["en", "fr"] {
        let asked: Vec<&str> = names.iter().copied().chain(["Freeform Gradient"]).collect();
        let panel = shown(lang, Place::Floating(crate::panel_docking::PANEL_MIN_WIDTH), select_a_stop, &asked);
        let past = panel.past_named(&names);
        assert!(past.is_empty(), "past the panel in {lang}: {past:?}");
        for freeform in panel.rects("Freeform Gradient") {
            let inside = freeform.left() >= panel.body.left() - 0.5 && freeform.right() <= panel.body.right() + TYPE_OVERFLOW + 0.5;
            assert!(inside, "Freeform Gradient at {freeform:?} is more than {TYPE_OVERFLOW} pt past {:?} in {lang}", panel.body);
        }
    }
}

/// In a wide panel the rows stay on one line each, and the thumbnail stays level with the top of the type buttons.
#[test]
fn the_gradient_rows_stay_on_one_line_in_a_wide_panel() {
    let rows: [&[&str]; 4] = [
        &["Method:", "Method"],
        &["Midpoints:", "Midpoints"],
        &["Spread:", "Spread", "Repeats"],
        &["Opacity:", "Opacity", "Location:", "Location", "Delete Stop"],
    ];
    let names: Vec<&'static str> = rows.iter().flat_map(|row| row.iter().copied()).chain(["Gradient Fill", "Linear Gradient"]).collect();
    let panel = shown("en", Place::Floating(400.0), select_a_stop, &names);
    for row in rows {
        let middles = panel.middles(row);
        assert!(middles.len() >= 2, "{row:?}: {middles:?}");
        assert!(middles.windows(2).all(|m| (m[0] - m[1]).abs() < 1.0), "{row:?} is not on one line: {middles:?}");
    }
    let (thumb, linear) = (panel.rects("Gradient Fill")[0], panel.rects("Linear Gradient")[0]);
    assert!((thumb.top() - linear.top()).abs() < 1.0, "the thumbnail {thumb:?} is not level with the type buttons {linear:?}");
}

/// The paints of the selected object's appearance rows, in stack order.
fn row_paints(app: &VectorcraftApp) -> Vec<Paint> {
    let st = app.session.active().unwrap();
    let node = st.doc.node(st.selection.subjects()[0]).unwrap();
    node.appearance.items.iter().map(|i| i.paint().clone()).collect()
}

/// The indices of the selected object's fill (`fill`) or stroke rows.
fn rows_of_kind(app: &VectorcraftApp, fill: bool) -> Vec<usize> {
    let st = app.session.active().unwrap();
    let node = st.doc.node(st.selection.subjects()[0]).unwrap();
    node.appearance.items.iter().enumerate().filter(|(_, i)| i.is_fill() == fill).map(|(n, _)| n).collect()
}

/// A selected rectangle with a gradient fill and a gradient stroke.
fn gradient_fill_and_stroke() -> VectorcraftApp {
    let mut app = app(json!({"gradient": {}}));
    app.run("paint.setStroke", json!({"gradient": {}, "focus": false})).unwrap();
    app
}

/// The Presets picker's list only picks: a secondary click on a preset opens no menu.
#[test]
fn a_preset_of_the_presets_list_has_no_rename_or_delete() {
    let mut panel = crate::tests::panel_harness::Panel::new(app(json!({"gradient": {}})), show);
    panel.click("Presets");
    panel.frame();
    panel.secondary_click("Soft Spectrum");
    assert!(panel.shows("Soft Spectrum"), "the picker is still open");
    assert!(!panel.shows("Rename…") && !panel.shows("Delete"), "no menu opens");
}

/// With appearance row `active` active and the Fill (`front_fill`) or Stroke proxy in front,
/// chooses Soft Spectrum from the Presets picker and checks that row `target` takes the preset
/// while every other row keeps its paint.
fn assert_preset_goes_to(mut app: VectorcraftApp, active: usize, front_fill: bool, target: usize) {
    let soft = app.session.gradient_preset("Soft Spectrum").unwrap().gradient.stops;
    app.run("appearance.setActiveItem", json!({ "index": active })).unwrap();
    app.session.fill_active = front_fill;
    let before = row_paints(&app);
    let mut rig = Rig::new(app);
    assert_eq!(rig.app().session.appearance_item(), Some(active), "the row stays active");
    rig.click("Presets");
    rig.click("Soft Spectrum");
    let after = row_paints(&rig.app());
    assert_eq!(after.len(), before.len());
    for (n, (was, now)) in before.iter().zip(&after).enumerate() {
        if n == target {
            assert!(matches!(now, Paint::Gradient(g) if g.gradient.stops == soft), "row {n} takes the preset: {now:?}");
        } else {
            assert_eq!(now, was, "row {n} keeps its paint");
        }
    }
}

/// With a fill row active and the Stroke proxy in front, the Presets picker applies the preset to
/// the stroke.
#[test]
fn the_presets_menu_applies_to_the_stroke_in_front_over_an_active_fill_row() {
    let app = gradient_fill_and_stroke();
    let (fill_row, stroke_row) = (rows_of_kind(&app, true)[0], rows_of_kind(&app, false)[0]);
    assert_preset_goes_to(app, fill_row, false, stroke_row);
}

/// With a stroke row active and the Fill proxy in front, the Presets picker applies the preset to
/// the fill.
#[test]
fn the_presets_menu_applies_to_the_fill_in_front_over_an_active_stroke_row() {
    let app = gradient_fill_and_stroke();
    let (fill_row, stroke_row) = (rows_of_kind(&app, true)[0], rows_of_kind(&app, false)[0]);
    assert_preset_goes_to(app, stroke_row, true, fill_row);
}

/// With the proxy of the active row's kind in front, the Presets picker applies the preset to the
/// active row, not to the topmost row of that kind.
#[test]
fn the_presets_menu_applies_to_the_active_row_of_the_kind_in_front() {
    for fill in [true, false] {
        let mut app = gradient_fill_and_stroke();
        app.run(if fill { "appearance.addFill" } else { "appearance.addStroke" }, json!({})).unwrap();
        // Without an active row a solid goes to the topmost row of the kind; the other stays a gradient.
        app.run(if fill { "paint.setFill" } else { "paint.setStroke" }, json!({"color": "#ff0000", "focus": false})).unwrap();
        let paints = row_paints(&app);
        let rows = rows_of_kind(&app, fill);
        assert_eq!(rows.len(), 2);
        let lower = rows.into_iter().find(|&n| matches!(paints[n], Paint::Gradient(_))).expect("a gradient row under the solid one");
        assert_preset_goes_to(app, lower, fill, lower);
    }
}

/// #10846: an Alt-drag of a stop leaves a copy with that stop's colour where it is dropped; the
/// dragged stop and the other stops keep their colours and places, and one undo takes the copy back.
#[test]
fn alt_drag_copies_a_stop_and_keeps_the_others() {
    for colors in [["#ffffff", "#000000"], ["#ff0000", "#0000ff"]] {
        let stops = json!([{"offset": 0, "color": colors[0]}, {"offset": 1, "color": colors[1]}]);
        let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
        let (a, b) = (rig.at("Color stop 1 of 2"), rig.at("Color stop 2 of 2"));
        rig.fixture.hold(Modifiers::ALT).drag_at(a, (b - a) * 0.5);
        rig.fixture.hold(Modifiers::NONE).settle();
        let after = fill(&rig.app()).gradient.stops;
        let shown: Vec<String> = after.iter().map(|s| s.color.to_hex()).collect();
        assert_eq!(shown, [colors[0], colors[0], colors[1]], "the copy has the dragged stop's colour, the last stop its own");
        assert_eq!((after[0].offset, after[2].offset), (0.0, 1.0), "the stops at the ends stay");
        assert!(after[1].offset > 0.0 && after[1].offset < 1.0, "the copy is between them: {}", after[1].offset);
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(hexes(&rig.app()), colors, "one undo takes the copy back");
    }
}

/// An Alt-drag of a stop dropped on another stop swaps their colours: the stops stay where they
/// were and only their colours trade places, in one undo step.
#[test]
fn alt_drag_onto_a_stop_swaps_the_colours() {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    let offsets = |rig: &Rig| fill(&rig.app()).gradient.stops.iter().map(|s| s.offset).collect::<Vec<_>>();
    let before = offsets(&rig);
    let (a, b) = (rig.at("Color stop 1 of 3"), rig.at("Color stop 2 of 3"));
    rig.fixture.hold(Modifiers::ALT).drag_at(a, b - a);
    rig.fixture.hold(Modifiers::NONE).settle();
    assert_eq!(hexes(&rig.app()), ["#00ff00", "#ff0000", "#0000ff"], "the two stops trade colours");
    assert_eq!(offsets(&rig), before, "the stops stay where they were");
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(hexes(&rig.app()), ["#ff0000", "#00ff00", "#0000ff"], "one undo takes the swap back");
}

/// A stop dragged past its neighbour moves there with its colour: the drag is not cancelled when
/// the stops change order, and it lands as one undo step.
#[test]
fn a_stop_dragged_past_its_neighbour_keeps_its_colour() {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]);
    let mut rig = Rig::new(app(json!({"gradient": {"stops": stops}})));
    let (a, b, c) = (rig.at("Color stop 1 of 3"), rig.at("Color stop 2 of 3"), rig.at("Color stop 3 of 3"));
    rig.drag(a, b + (c - b) * 0.5);
    let after = fill(&rig.app()).gradient.stops;
    let shown: Vec<String> = after.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(shown, ["#00ff00", "#ff0000", "#0000ff"], "the dragged stop passed its neighbour with its colour");
    assert!(after[1].offset > 0.5 && after[1].offset < 1.0, "it sits between its old neighbour and the end: {}", after[1].offset);
    rig.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(hexes(&rig.app()), ["#ff0000", "#00ff00", "#0000ff"], "one undo takes the move back");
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

/// Idle ramp frames preserve a held Location scrub's temporary selection across further updates and both endings.
#[test]
fn a_location_scrub_keeps_moving_past_a_neighbor_across_idle_ramp_frames() {
    for cancel in [false, true] {
        let mut rig = rig_with_stop(&four_stops(), 1);
        let original = fill(&rig.app()).gradient.stops;
        let at = rig.at("Location");
        rig.fixture.drag_hold_at(at, vec2(40.0, 0.0));
        for distance in [45.0, 50.0] {
            rig.fixture.frame(vec![]);
            assert_eq!(rig.app().session.selected_stop(), Some(1), "idle ramp rendering keeps the starting selection until release");
            let before = fill(&rig.app()).gradient.stops[2].offset;
            rig.fixture.frame(vec![egui::Event::PointerMoved(at + vec2(distance, 0.0))]);
            let app = rig.app();
            let stops = fill(&app).gradient.stops;
            assert_eq!(stops[2].color.to_hex(), "#808080", "the scrub keeps moving the same stop");
            assert!(stops[2].offset > before, "the held Location scrub keeps responding after crossing its neighbor");
            assert_eq!(app.session.shown_stop(), Some(2), "other panels follow the moved stop");
        }
        if cancel {
            rig.fixture.key(Key::Escape, Modifiers::NONE).settle();
            assert_eq!(fill(&rig.app()).gradient.stops, original, "Escape restores the original gradient");
            assert_eq!(rig.app().session.selected_stop(), Some(1), "Escape restores the original stop selection");
        } else {
            rig.fixture.release_at(at + vec2(50.0, 0.0)).settle();
            assert!(fill(&rig.app()).gradient.stops[2].offset > original[2].offset, "release keeps the moved stop");
            assert_eq!(rig.app().session.selected_stop(), Some(2), "release selects the moved stop");
        }
        assert!(!rig.app().session.in_interaction(), "both endings close the Location preview");
    }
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
    assert!(recolor_selected(&mut app, Color::from_hex("#ff0000").unwrap(), &json!({})));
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
fn a_location_set_during_a_preview_showing_a_moved_stop_moves_that_stop() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Gradient").unwrap();
    let mut moved = four_stops();
    moved[1]["offset"] = json!(0.7);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    assert!(app.session.preview_stop(Some(2)));
    assert_eq!(app.session.selected_stop(), Some(1));
    let mut events = EditEvents::new();
    events.push(EditEvent::set(Mixed::Same(Some(70.0)), Some(80.0), "Location".into(), None));
    apply_location(&mut app, &events, true);
    let expected = vec![(0.0, "#ffffff".to_owned()), (60.0, "#404040".to_owned()), (80.0, "#808080".to_owned()), (100.0, "#000000".to_owned())];
    assert_eq!(stops_and_selection(&app), (expected, Some(2)), "the gray stop shown in Location moves and its neighbor stays put");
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
fn review_clearing_midpoint_invalidates_only_its_gradient_marker() {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.begin_interaction("Ramp").unwrap();
    assert!(app.session.preview_stop(Some(2)));
    assert!(app.run("gradient.selectMidpoint", json!({"index": 99})).is_err());
    assert_eq!(app.session.shown_stop(), Some(2), "a refused choice leaves the marker");
    app.session.fill_active = false;
    app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    app.session.fill_active = true;
    assert_eq!(app.session.shown_stop(), Some(2), "clearing another gradient leaves the marker");
    app.run("gradient.selectMidpoint", json!({"index": null})).unwrap();
    assert_eq!(app.session.shown_stop(), Some(1));
    assert_eq!(app.session.selected_stop(), Some(1), "clearing keeps the stored color stop");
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
            let mut stops = fill(app).gradient.stops;
            stops[index].set_color(Color::from_hex("#ff0000").unwrap(), None);
            try_set_stops(app, &stops, true, if outcome == "open" { Live::Dragging } else { Live::Released })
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

    assert!(recolor_selected(&mut app, color, &json!({"swatch": "Ink"})));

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
                "x": 20, "y": 100, "text": "AB", "area": {"width": 240, "height": 40}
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
    let last = freeform.points.len() - 1;
    assert!(last >= 4);
    app.run("paint.freeform.selectPoint", json!({"index": last})).unwrap();

    let rig = Rig::new(app);

    assert!(!rig.disabled("Edit the point"));
    assert_eq!(rig.number("Opacity"), Some(100.0));
}
