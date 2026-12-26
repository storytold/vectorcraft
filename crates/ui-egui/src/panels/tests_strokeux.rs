//! Headless frames of the Stroke panel's reach: Units > Stroke in the panel, the Control bar and
//! the Properties panel, mixed values shown blank, Align Stroke for open paths and type (also
//! while the Type tool edits it), and the weight presets.

use egui::Modifiers;
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;

/// Changing the active type path stroke row refreshes cached mixed values without a document edit.
#[test]
fn type_path_mixed_stroke_cache_tracks_the_active_row() {
    let mut app = app_with_rect();
    let mut ids = vec![];
    for x in [10, 100] {
        let reply = run(&mut app, "text.create", json!({"x": x, "y": 20, "area": {"width": 80, "height": 60}, "text": "Hi"}));
        ids.push(reply["id"].as_u64().unwrap());
    }
    run(&mut app, "select.typePath", json!({"ids": ids}));
    run(&mut app, "stroke.set", json!({"weight": 2}));
    app.session
        .edit("Prepare lower stroke rows", |d, _| {
            for id in &ids {
                let NodeKind::Text(t) = &mut d.node_mut(NodeId(*id)).unwrap().kind else { panic!("not text") };
                let ap = t.type_path_paint.as_deref_mut().unwrap();
                ap.items.push(ap.items[0].clone());
            }
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(ids[1])).unwrap().kind else { panic!("not text") };
            t.type_path_paint.as_deref_mut().unwrap().stroke_at_mut(Some(0)).unwrap().width = 6.0;
            Ok(())
        })
        .unwrap();
    let ctx = crate::testing::ui_context();
    assert!(!stroke_mixed(&app, &ctx).weight, "top strokes match");
    run(&mut app, "appearance.setActiveItem", json!({"index": 0}));
    assert!(stroke_mixed(&app, &ctx).weight, "the cached top strokes must not hide the differing lower rows");
    run(&mut app, "appearance.setActiveItem", json!({"index": 1}));
    assert!(!stroke_mixed(&app, &ctx).weight, "the matching top strokes are shown again");
}

#[test]
fn stroke_style_choices_cross_the_editor_bridge_in_both_directions() {
    use craft::draw::ui::stroke::{self as draw, StrokeField};
    use vectorcraft_doc::{LineCap, LineJoin, StrokeAlign};

    let mut app = app_with_rect();
    run(&mut app, "paint.setStroke", json!({"color": "#222222"}));
    let mut document = current_stroke(&app).unwrap();
    let rows = [
        (LineCap::Butt, draw::LineCap::Butt, "butt"),
        (LineCap::Round, draw::LineCap::Round, "round"),
        (LineCap::Square, draw::LineCap::Square, "square"),
    ];
    for (choice, shown, keyword) in rows {
        document.cap = choice;
        let style = stroke::style_of(Some(&document));
        assert_eq!(style.cap, shown);
        let params = stroke::params_of(&draw::StrokeStyle::default(), &style, StrokeField::Cap);
        run(&mut app, "stroke.set", params.clone());
        assert_eq!(params, json!({"cap": keyword}));
        assert_eq!(current_stroke(&app).unwrap().cap, choice);
    }
    let rows = [
        (LineJoin::Miter, draw::LineJoin::Miter, "miter"),
        (LineJoin::Round, draw::LineJoin::Round, "round"),
        (LineJoin::Bevel, draw::LineJoin::Bevel, "bevel"),
    ];
    for (choice, shown, keyword) in rows {
        document.join = choice;
        let style = stroke::style_of(Some(&document));
        assert_eq!(style.join, shown);
        let params = stroke::params_of(&draw::StrokeStyle::default(), &style, StrokeField::Join);
        run(&mut app, "stroke.set", params.clone());
        assert_eq!(params, json!({"join": keyword}));
        assert_eq!(current_stroke(&app).unwrap().join, choice);
    }
    let rows = [
        (StrokeAlign::Center, draw::StrokeAlign::Center, "center"),
        (StrokeAlign::Inside, draw::StrokeAlign::Inside, "inside"),
        (StrokeAlign::Outside, draw::StrokeAlign::Outside, "outside"),
    ];
    for (choice, shown, keyword) in rows {
        document.align = choice;
        let style = stroke::style_of(Some(&document));
        assert_eq!(style.align, shown);
        let params = stroke::params_of(&draw::StrokeStyle::default(), &style, StrokeField::Align);
        run(&mut app, "stroke.set", params.clone());
        assert_eq!(params, json!({"align": keyword}));
        assert_eq!(current_stroke(&app).unwrap().align, choice);
    }
}

#[test]
fn compact_stroke_miter_limit_only_applies_to_miter_joins() {
    use craft::ui::contract::Role;
    use egui::{Key, Pos2, Rect};
    use vectorcraft_doc::LineJoin;

    for (join, width) in [("round", crate::panel_docking::PANEL_MIN_WIDTH), ("bevel", 320.0)] {
        let mut app = app_with_rect();
        app.session.prefs.interface_language = "en".into();
        run(&mut app, "paint.setStroke", json!({"color": "#222222"}));
        run(&mut app, "stroke.set", json!({"join": join, "miterLimit": 4}));
        let original = current_stroke(&app).unwrap();
        let room = egui::vec2(width, 500.0);
        let mut panel = Panel::new(app, stroke::show);
        panel.room(room).frame();
        let baseline = panel.app().session.active().unwrap().history.undo.len();
        let edit = |panel: &mut Panel| {
            let field = panel.rect_role("Miter limit", Role::SPIN_BUTTON);
            assert!(Rect::from_min_size(Pos2::ZERO, room).contains_rect(field));
            let value = panel.app().host.i18n().unwrap().format().number(8.5, 1);
            panel.click_at(field.center());
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(&value);
            panel.key(Key::Enter, Modifiers::NONE);
        };
        edit(&mut panel);
        assert_eq!(current_stroke(&panel.app()).unwrap(), original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), baseline);
        panel.click("Miter");
        let miter = current_stroke(&panel.app()).unwrap();
        assert_eq!(miter.join, LineJoin::Miter);
        edit(&mut panel);
        let mut expected = miter.clone();
        expected.miter_limit = 8.5;
        assert_eq!(current_stroke(&panel.app()).unwrap(), expected);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), baseline + 2);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(current_stroke(&panel.app()).unwrap(), miter);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(current_stroke(&panel.app()).unwrap(), original);
    }
}

#[test]
fn inside_and_outside_are_off_for_open_paths_and_on_for_type() {
    let mut panel = Panel::new(app_with_rect(), stroke::show);
    let align = |p: &Panel| current_stroke(&p.app()).unwrap().align;
    panel.click("Inside");
    assert_eq!(align(&panel), vectorcraft_doc::StrokeAlign::Inside, "a closed path takes an inside stroke");
    run(&mut panel.app(), "shape.line", json!({"x1": 10, "y1": 150, "x2": 150, "y2": 150}));
    panel.frame();
    assert!(!panel.enabled("Inside"));
    assert_eq!(align(&panel), vectorcraft_doc::StrokeAlign::Center, "an open path doesn't");
    let id = run(&mut panel.app(), "text.create", json!({"x": 10, "y": 190, "text": "Hi"}))["id"].as_u64().unwrap();
    run(&mut panel.app(), "select.set", json!({ "ids": [id] }));
    run(&mut panel.app(), "paint.setStroke", json!({"color": "#000000"}));
    panel.frame();
    panel.click("Inside");
    assert_eq!(align(&panel), vectorcraft_doc::StrokeAlign::Inside, "type's characters do, around their glyphs");
}

/// A closed path without dashes still shows its cap and takes a new one, ready for when dashes are turned on.
#[test]
fn caps_stay_on_for_a_solid_closed_path() {
    use craft::behavior::Mixed;
    use vectorcraft_doc::LineCap;

    let mut app = app_with_rect();
    run(&mut app, "paint.setStroke", json!({"color": "#222222"}));
    run(&mut app, "stroke.set", json!({"cap": "square"}));
    let mut panel = Panel::new(app, stroke::show);
    panel.frame();
    let stroke = |p: &Panel| current_stroke(&p.app()).unwrap();
    assert!(stroke(&panel).dash.is_none(), "the rectangle's stroke is solid");
    assert!(panel.enabled("Butt / Flat"));
    assert!(panel.enabled("Square"));
    assert_eq!(panel.toggled("Square"), Some(Mixed::Same(true)), "the current cap is lit");
    let baseline = panel.app().session.active().unwrap().history.undo.len();
    panel.click("Butt / Flat");
    assert_eq!(stroke(&panel).cap, LineCap::Butt);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), baseline + 1);
}

/// While the Type tool edits text, Align Stroke styles the selected characters' stroke.
#[test]
fn align_stroke_styles_the_characters_the_type_tool_selects() {
    let mut app = app_with_rect();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = run(&mut app, "text.create", json!({"x": 10, "y": 190, "text": "Hello"}))["id"].as_u64().unwrap();
    run(&mut app, "paint.setStroke", json!({"color": "#000000"}));
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    assert!(character::text_editing(&app).is_some());
    assert!(stroke_mixed(&app, &crate::testing::ui_context()).can_align, "the buttons are on");
    let mut panel = Panel::new(app, stroke::show);
    panel.click("Outside");
    let app = panel.app();
    let vectorcraft_doc::NodeKind::Text(t) = &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else {
        panic!("not type")
    };
    let aligns: Vec<_> = t.runs.iter().map(|r| r.style.stroke_align).collect();
    assert_eq!(aligns, [vectorcraft_doc::StrokeAlign::Outside, vectorcraft_doc::StrokeAlign::Center], "only the selected characters");
}

/// While the Live Paint Bucket is active, the Stroke panel shows the one stroke the bucket paints
/// with, even when the selected objects' strokes differ, as it does with nothing selected.
#[test]
fn the_stroke_panel_shows_the_live_paint_bucket_stroke_as_one_stroke() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = run(&mut app, "shape.rectangle", json!({"x": 200, "y": 200, "width": 40, "height": 40}))["id"].as_u64().unwrap();
    run(&mut app, "stroke.set", json!({"weight": 1, "ids": [a]}));
    run(&mut app, "stroke.set", json!({"weight": 7, "ids": [b]}));
    run(&mut app, "select.set", json!({ "ids": [] }));
    let none_selected = stroke_mixed(&app, &crate::testing::ui_context());
    assert!(none_selected.can_align, "Align Stroke applies with nothing selected");
    run(&mut app, "select.set", json!({ "ids": [a, b] }));
    let mixed = stroke_mixed(&app, &crate::testing::ui_context());
    assert!(mixed.weight, "the selection's weights differ");
    app.session.select_tool("livePaintBucket", Default::default()).unwrap();
    let mixed = stroke_mixed(&app, &crate::testing::ui_context());
    assert_eq!(mixed, none_selected, "one stroke that Align Stroke applies to, as with nothing selected");
    assert_eq!(stroke::shown_weight(&app, current_stroke(&app).as_ref(), &mixed), Some(app.session.paint.stroke_width));
}

#[test]
fn compact_stroke_miter_limit_uses_the_interface_language() {
    use crate::i18n::{Lang, LangExt as _, tr};
    use craft::ui::contract::Role;
    use egui::{Key, Pos2, Rect};

    for lang in ["en", "fr", "de", "el"] {
        let name = if lang == "en" {
            "Miter limit"
        } else {
            let name = tr(Lang::from_code(lang).unwrap(), "Miter Limit");
            assert_ne!(name, "Miter Limit", "{lang} has a catalog entry");
            name
        };
        for width in [crate::panel_docking::PANEL_MIN_WIDTH, 320.0] {
            let mut app = app_with_rect();
            app.session.prefs.interface_language = lang.into();
            run(&mut app, "paint.setStroke", json!({"color": "#222222"}));
            run(&mut app, "stroke.set", json!({"join": "miter", "miterLimit": 4}));
            let original = current_stroke(&app).unwrap();
            let baseline = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, stroke::show);
            let room = egui::vec2(width, 500.0);
            panel.room(room).frame();

            let field = panel.rect_role(name, Role::SPIN_BUTTON);
            assert!(Rect::from_min_size(Pos2::ZERO, room).contains_rect(field), "{lang} {width}: {field:?}");
            let value = panel.app().host.i18n().unwrap().format().number(8.5, 1);
            panel.click_at(field.center());
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(&value);
            panel.key(Key::Enter, Modifiers::NONE);

            let mut expected = original.clone();
            expected.miter_limit = 8.5;
            assert_eq!(current_stroke(&panel.app()).unwrap(), expected, "{lang} {width}: {name}");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), baseline + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            panel.frame();
            assert_eq!(current_stroke(&panel.app()).unwrap(), original);
        }
    }
}
