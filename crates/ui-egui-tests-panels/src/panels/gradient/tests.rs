use std::cell::{RefCell, RefMut};
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, Pos2, pos2, vec2};
use vectorcraft_color::ContourCorners;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::{Place, Shown, floated};

include!("../../../../ui-egui/src/tests/support/panels/gradient/tests.rs");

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

/// An outward contour offers round and sharp corners, and an inward one, which has the same corners
/// either way, neither. The choice is kept while the ramp runs inward.
#[test]
fn only_an_outward_contour_offers_its_corners() {
    let mut rig = Rig::new(app(json!({"gradient": {"kind": "contour"}})));
    assert!(rig.fixture.by_label("Sharp Corners").is_none());
    rig.click("Outward");
    let on = |rig: &Rig, label: &str| rig.fixture.tree().toggled_of(rig.target(label).node);
    assert_eq!((on(&rig, "Round Corners"), on(&rig, "Sharp Corners")), (Some(Mixed::Same(true)), Some(Mixed::Same(false))));
    rig.click("Sharp Corners");
    let corners = |rig: &Rig| current(&rig.app()).unwrap().contour().unwrap().corners;
    assert_eq!(corners(&rig), ContourCorners::Sharp);
    assert_eq!(on(&rig, "Sharp Corners"), Some(Mixed::Same(true)));
    rig.click("Inward");
    assert!(rig.fixture.by_label("Sharp Corners").is_none());
    assert_eq!(corners(&rig), ContourCorners::Sharp);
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

impl Rig {
    /// Cmd/Ctrl-click the control named `label`.
    fn cmd_click(&mut self, label: &str) {
        let target = self.target(label);
        self.fixture.hold(Modifiers::COMMAND).click(&target);
        self.fixture.hold(Modifiers::NONE).settle();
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

#[test]
fn a_midpoint_edit_preserves_the_ramps_of_two_selected_objects() {
    for drag in [false, true] {
        let mut app = app(json!({"gradient": {"stops": [
            {"offset": 0, "color": "#a02020"}, {"offset": 1, "color": "#2020a0"}
        ]}}));
        let first = app.session.active().unwrap().selection.objects[0].0;
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run(
            "paint.setFill",
            json!({"ids": [second], "gradient": {"stops": [
                {"offset": 0, "color": "#206020"}, {"offset": 0.6, "color": "#803080"}, {"offset": 1, "color": "#a0a020"}
            ]}}),
        )
        .unwrap();
        let ramps = |app: &VectorcraftApp| {
            [first, second].map(|id| {
                let state = app.session.doc().unwrap();
                let paint = state.doc.node(NodeId(id)).unwrap().proxy_paint_only(false, None).unwrap();
                let Paint::Gradient(paint) = paint else { panic!("the object keeps its gradient") };
                paint.gradient.stops.clone()
            })
        };
        app.run("select.set", json!({"ids": [first, second]})).unwrap();
        let mut expected = ramps(&app);
        for stops in &mut expected {
            stops[0].midpoint = 0.7;
        }
        let mut rig = Rig::new(app);
        if drag {
            let from = rig.at("Midpoint 1");
            let first = rig.fixture.by_label("Color stop 1 of 2").or_else(|| rig.fixture.by_label("Color stop 1 of 3")).unwrap().center();
            // The initial midpoint is centered in the first interval of whichever ramp is displayed.
            rig.drag(from, from + vec2((from.x - first.x) * 0.4, 0.0));
        } else {
            rig.click("Midpoint 1");
            rig.type_into("Location", "70");
        }
        let mut actual = ramps(&rig.app());
        for (actual, expected) in actual.iter_mut().zip(expected) {
            assert!((actual[0].midpoint - expected[0].midpoint).abs() < 0.025);
            actual[0].midpoint = expected[0].midpoint;
            assert_eq!(*actual, expected, "the midpoint edit keeps the target's own stops");
        }
    }
}

/// Midpoint Location joins a ramp preview without losing the earlier edits to that ramp.
#[test]
fn a_midpoint_location_keeps_a_joined_stop_preview() {
    let mut app = app(json!({"gradient": {}}));
    app.run("gradient.selectMidpoint", json!({"index": 0})).unwrap();
    app.begin_interaction("Ramp edit").unwrap();
    app.session
        .preview(
            "paint.editGradient",
            &json!({"stops": [
                {"offset": 0, "color": "#ff0000"},
                {"offset": 0.4, "color": "#00ff00"},
                {"offset": 1, "color": "#000000"},
            ]}),
        )
        .unwrap();

    let mut expected = fill(&app).gradient.stops;
    expected[0].midpoint = 0.8;
    let events = location_gesture(50.0, &[60.0, 80.0]);
    apply_location(&mut app, &events, true);
    assert!(app.session.in_interaction(), "the ramp still owns its preview");
    app.session.commit_interaction().unwrap();
    assert_eq!(fill(&app).gradient.stops, expected, "the midpoint and previous edits are committed together");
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

/// `gradient.selectMidpoint` refuses a freeform gradient, so its stop list, shown with nothing selected to paint, has no
/// diamond to click.
#[test]
fn a_freeform_gradient_shows_no_diamonds() {
    let mut app = app(json!({"gradient": {"kind": "freeform"}}));
    assert!(app.run("gradient.selectMidpoint", json!({"index": 0})).is_err());
    app.run("select.none", json!({})).unwrap();
    app.ui.status.clear();
    let rig = Rig::new(app);
    assert!(rig.fixture.by_label("Color stop 1 of 2").is_some(), "the ramp shows the gradient's stops");
    assert!(rig.fixture.by_label("Midpoint 1").is_none(), "no diamond shows");
    assert_eq!(rig.app().ui.status, "");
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

/// The Opacity of the selected stop, or of the selected freeform point, has a slider: the gradient follows its drag, and
/// the whole drag is one undo step.
#[test]
fn a_drag_on_the_opacity_slider_of_a_stop_or_point_is_one_undo_step() {
    use craft::ui::contract::Role;
    for point in [false, true] {
        let mut app = app(json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff", "opacity": 0.5}, {"offset": 1, "color": "#000000"}]}}));
        if point {
            app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
            app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
            app.run("paint.freeform.setPoint", json!({"index": 0, "opacity": 0.5})).unwrap();
        } else {
            app.run("gradient.selectStop", json!({"index": 0})).unwrap();
        }
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        let state = |panel: &crate::tests::panel_harness::Panel| {
            let app = panel.app();
            let paint = fill(&app);
            let opacity = if point { paint.freeform.unwrap().points[0].opacity } else { paint.gradient.stops[0].opacity };
            (opacity, app.session.active().unwrap().history.undo.len())
        };
        let (start, depth) = state(&panel);
        assert_eq!(start, 0.5, "point: {point}");
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::ArrowDown, Modifiers::ALT);
        let track = panel.rect_role("Opacity", Role::SLIDER);
        panel.drag_hold_between(track.center(), pos2(track.right() + 40.0, track.center().y));
        assert_eq!(state(&panel), (1.0, depth), "point: {point}: the gradient follows the drag");
        panel.release();
        assert_eq!(state(&panel), (1.0, depth + 1), "point: {point}: the drag is one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(state(&panel), (0.5, depth), "point: {point}");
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

/// A value with two decimals typed in the Opacity or Spread of a freeform point, or in the Aspect Ratio, shows while the
/// edit goes on, and Enter makes it one undo step.
#[test]
fn a_typed_value_with_two_decimals_does_not_end_the_edit() {
    for label in ["Opacity", "Spread", "Aspect Ratio"] {
        let aspect = label == "Aspect Ratio";
        let mut app = app(if aspect { json!({"gradient": {"kind": "radial", "aspect": 50}}) } else { json!({"gradient": {}}) });
        if !aspect {
            app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
            app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
            app.run("paint.freeform.setPoint", json!({"index": 0, "opacity": 0.5, "spread": 0.5})).unwrap();
        }
        let mut rig = Rig::new(app);
        let value = |rig: &Rig| {
            let paint = fill(&rig.app());
            match label {
                "Opacity" => f64::from(paint.freeform.unwrap().points[0].opacity),
                "Spread" => f64::from(paint.freeform.unwrap().points[0].spread),
                _ => paint.geom.unwrap().aspect,
            }
        };
        let steps = |rig: &Rig| rig.app().session.active().unwrap().history.undo.len();
        let depth = steps(&rig);
        rig.type_unfinished(label, "33.33");
        rig.fixture.idle(2);
        assert!((value(&rig) - 0.3333).abs() < 1e-6, "{label} shows while it is typed");
        assert!(rig.app().session.in_interaction(), "{label}: the edit goes on");
        assert_eq!(steps(&rig), depth, "{label}: typing makes no undo step");
        rig.fixture.key(Key::Enter, Modifiers::NONE).settle();
        assert!((value(&rig) - 0.3333).abs() < 1e-6, "{label} stays");
        assert_eq!(steps(&rig), depth + 1, "{label}: the edit is one undo step");
    }
}

/// An Aspect Ratio typed with more decimals than the field shows stays an open edit, and Escape puts the old one back.
#[test]
fn a_typed_aspect_at_a_rounding_boundary_can_be_canceled() {
    let mut rig = Rig::new(app(json!({"gradient": {"kind": "radial", "aspect": 50}})));
    let aspect = |rig: &Rig| fill(&rig.app()).geom.unwrap().aspect;
    let original = aspect(&rig);
    let undo = rig.app().session.doc().unwrap().history.undo.len();

    rig.type_unfinished("Aspect Ratio", "4.0005");
    rig.fixture.idle(2);
    assert!((aspect(&rig) - 0.040005).abs() < 1e-9, "the typed aspect previews");
    assert!(rig.app().session.in_interaction(), "the preview stays open");

    rig.fixture.key(Key::Escape, Modifiers::NONE).settle();
    assert_eq!(aspect(&rig), original, "Escape restores the original aspect");
    assert_eq!(rig.app().session.doc().unwrap().history.undo.len(), undo, "Escape records no undo step");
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

/// A gradient swatch chosen as the fill for new art shows the aspect that new art takes, which the
/// field does not edit there.
#[test]
fn the_aspect_field_shows_the_aspect_of_the_current_swatch() {
    let mut app = app(json!({"color": "#20965f"}));
    app.run("swatch.new", json!({"name": "Glow", "gradient": {"kind": "radial", "aspect": 50}})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Glow"})).unwrap();
    let rig = Rig::new(app);
    assert_eq!(rig.number("Aspect Ratio"), Some(50.0));
    assert!(rig.disabled("Aspect Ratio"));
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
    let names = ["Linear Gradient", "Radial Gradient", "Conic Gradient", "Diamond Gradient", "Edit Gradient", "Repeats", "Delete Stop"];
    // These controls have the translation of their caption, "Étendue" in French.
    let captions = ["Method:", "Midpoints:", "Spread:", "Opacity:", "Location:"];
    for lang in ["en", "fr"] {
        let asked: Vec<&str> = names.iter().chain(&captions).copied().chain(["Freeform Gradient"]).collect();
        let panel = shown(lang, Place::Floating(crate::panel_docking::PANEL_MIN_WIDTH), select_a_stop, &asked);
        let past = panel.past_named(&names);
        assert!(past.is_empty(), "past the panel in {lang}: {past:?}");
        let past = panel.past(panel.captioned(&captions));
        assert!(past.is_empty(), "past the panel in {lang}: {past:?}");
        for freeform in panel.rects("Freeform Gradient") {
            let inside = freeform.left() >= panel.body.left() - 0.5 && freeform.right() <= panel.body.right() + TYPE_OVERFLOW + 0.5;
            assert!(inside, "Freeform Gradient at {freeform:?} is more than {TYPE_OVERFLOW} pt past {:?} in {lang}", panel.body);
        }
    }
}

/// In a wide panel the rows stay on one line each, and the thumbnail stays level with the top of the type buttons. A
/// name stands for the captioned field, as high as its caption and control together, and for the control in it: their
/// middles differ when the caption is above the control.
#[test]
fn the_gradient_rows_stay_on_one_line_in_a_wide_panel() {
    let rows: [&[&str]; 4] = [&["Method"], &["Midpoints"], &["Spread", "Repeats"], &["Opacity", "Location", "Delete Stop"]];
    let names: Vec<&'static str> = rows.iter().flat_map(|row| row.iter().copied()).chain(["Gradient Fill", "Linear Gradient"]).collect();
    let panel = shown("en", Place::Floating(400.0), select_a_stop, &names);
    for row in rows {
        let middles = panel.middles(row);
        assert!(middles.len() >= 2, "{row:?}: {middles:?}");
        assert!(middles.len() > row.len(), "{row:?}: {middles:?}");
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
