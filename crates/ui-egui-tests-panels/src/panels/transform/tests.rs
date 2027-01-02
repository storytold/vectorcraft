use vectorcraft_doc::Unit;

use super::*;
use crate::panels::tests_units::{cancel_dialog, confirm_dialog, set_dialog_field};
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/transform/tests.rs");

fn blank(v: Option<String>) -> bool {
    v.is_none_or(|s| s.is_empty())
}

#[test]
fn use_preview_bounds_shows_the_size_after_geometry_effects() {
    let offset = 10.0;
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 50})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": offset}, "item": null})).unwrap();
    let mut p = panel(app);
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(100.0)), Some(pt(50.0))));
    set_pref(&mut p.app(), "usePreviewBounds", true);
    p.frame();
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(100.0 + 2.0 * offset)), Some(pt(50.0 + 2.0 * offset))));
}

#[test]
fn rotation_field_shows_the_angle_the_box_keeps() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    app.run("object.rotate", json!({"angle": 45, "absolute": true})).unwrap();
    let mut p = panel(app);
    // The angle stays, and W/H are the size the rectangle takes on the page, wider than either of its sides.
    let bx = p.app().selection_box().unwrap();
    assert!((degrees(&p, "Rotate").unwrap() - bx.angle).abs() < 0.05);
    let page = 150.0 / 2f64.sqrt();
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(page)), Some(pt(page))));
    p.app().run("object.resetBoundingBox", json!({})).unwrap();
    p.frame();
    assert_eq!(degrees(&p, "Rotate"), Some(0.0));
}

/// With Keep Bounding Box Square to the Page on, the box is the bounds on the page as soon as the preference
/// changes, and the Rotate field still shows the angle the object keeps: 0 turns the object upright about the
/// panel's reference point on that box.
#[test]
fn the_rotate_field_shows_the_kept_angle_of_a_box_kept_square() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let revision = app.session.active().unwrap().revision;
    let turned = app.selection_box().unwrap();
    assert!((turned.angle - 30.0).abs() < 1e-9, "{turned:?}");
    set_pref(&mut app, "boundingBoxStaysSquare", true);
    let (square, page) = (app.selection_box().unwrap(), app.selection_page_box().unwrap());
    assert!(square.angle == 0.0 && (square.rect.width() - page.rect.width()).abs() < 1e-6, "{square:?}");
    set_pref(&mut app, "boundingBoxStaysSquare", false);
    assert_eq!(app.selection_box(), Some(turned));
    set_pref(&mut app, "boundingBoxStaysSquare", true);
    assert_eq!(app.session.active().unwrap().revision, revision);

    app.ui.transform_panel.reference_point = 0;
    let mut p = panel(app);
    assert_eq!(degrees(&p, "Rotate"), Some(30.0));
    p.type_into("Rotate", "0");
    p.frame();
    assert_eq!(degrees(&p, "Rotate"), Some(0.0));
    // The rectangle is 100 × 50 again, turned about the top-left corner of the box it had on the page.
    let about = square.rect.origin();
    let center = about + (craft_geom::Affine::rotate(30f64.to_radians()) * (Point::new(150.0, 125.0) - about).to_point()).to_vec2();
    let now = p.app().selection_page_box().unwrap().rect;
    assert!((now.width() - 100.0).abs() < 1e-6 && (now.height() - 50.0).abs() < 1e-6, "{now:?}");
    assert!(now.center().distance(center) < 1e-6, "{now:?}, not about {center:?}");
}

/// Object › Transform › Rotate Bounding Box… asks for an angle and turns the box, not the art, in
/// one undo step: the panel then shows the box's angle.
#[test]
fn rotate_bounding_box_menu_item_turns_the_box_by_the_dialog_angle() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    // The menu item as a click runs it: its params ask for the angle in a dialog.
    let entry = crate::menus::menu_entries(&app)
        .into_iter()
        .find(|e| e.path == ["Object", "Transform"] && e.label == "Rotate Bounding Box…")
        .expect("menu item");
    let (id, p) = crate::menus::click_target(&entry.label, entry.command.as_deref().unwrap(), &entry.params);
    app.adopt_context(&crate::testing::ui_context());
    crate::menus::invoke(&mut app, &id, p);
    set_dialog_field(&mut app, "angle", json!(90));
    let bounds = |app: &VectorcraftApp| {
        let st = app.session.doc().unwrap();
        st.doc.bounds_of(&st.selection.objects, false)
    };
    let art = bounds(&app);
    let undo = app.session.doc().unwrap().history.undo.len();
    confirm_dialog(&mut app);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(bounds(&app), art, "the art stays where it is");
    assert_eq!(degrees(&panel(app), "Rotate"), Some(90.0));
}

/// A live rectangle's Rectangle Properties show one Corner menu for all four corners while Corner
/// Radius is linked, mixed when the corners' kinds differ, and one per corner when it is unlinked.
#[test]
fn a_rectangle_shows_linked_and_unlinked_corner_types() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap();
    set_pref(&mut app, "singleCornerRadius", true);
    let mut p = panel(app);
    assert!(p.shows("Corner") && !p.shows("Top Left Corner"));
    assert!(p.value("Corner").is_some_and(|s| !s.is_empty() && s != "Mixed"), "one kind: the menu reads it");
    // Kinds that differ leave the linked menu with no kind: it reads as mixed.
    p.app().run("object.setLiveShape", json!({"kind": "chamfer", "corners": [2]})).unwrap();
    p.frame();
    assert!(p.shows("Corner"));
    assert_eq!(p.value("Corner").as_deref(), Some("Mixed"));
    set_pref(&mut p.app(), "singleCornerRadius", false);
    p.frame();
    assert!(!p.shows("Corner") && p.shows("Top Left Corner") && p.shows("Bottom Left Corner"));
}

/// Checks a live rectangle's Corner menu `menu` drawn by `draw`, with Corner Radius linked
/// (`single`) or not: a kind highlighted in the open menu leaves the rectangle as it is, Escape
/// closes the menu with the kind and the undo history unchanged, and Enter sets the highlighted
/// kind, on the corners `changed` marks, as one undo step.
fn check_corner_kind_menu(draw: fn(&mut VectorcraftApp, &mut Ui), single: bool, menu: &str, changed: [bool; 4]) {
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::{LiveCorners, NodeId};
    let mut app = new_app();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap()["id"].as_u64().unwrap();
    set_pref(&mut app, "singleCornerRadius", single);
    let mut p = Panel::new(app, draw);
    let kinds = |p: &Panel| {
        let app = p.app();
        let corners = LiveCorners::of(app.session.active().unwrap().doc.node(NodeId(id)).unwrap()).unwrap();
        [0, 1, 2, 3].map(|k| corners.kind(k))
    };
    let original = p.app().session.active().unwrap().doc.clone();
    assert_eq!(kinds(&p), [CornerKind::ALL[0]; 4]);
    let undo = undo_depth(&p.app());

    p.click_role(menu, Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    assert!(p.app().session.active().unwrap().doc == original, "{menu}: highlighting a kind leaves the rectangle as it was");
    p.key(Key::Escape, Modifiers::NONE);
    assert!(p.shows(menu), "{menu}: the panel still shows the menu after Escape");
    assert!(p.app().session.active().unwrap().doc == original, "{menu}: Escape leaves the rectangle as it was");
    assert_eq!(undo_depth(&p.app()), undo, "{menu}: Escape records no undo step");

    p.click_role(menu, Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    p.key(Key::Enter, Modifiers::NONE);
    let expected = changed.map(|c| if c { CornerKind::ALL[1] } else { CornerKind::ALL[0] });
    assert_eq!(kinds(&p), expected, "{menu}: Enter sets the highlighted kind");
    assert_eq!(undo_depth(&p.app()), undo + 1, "{menu}: the kind is one undo step");
}

/// The Transform panel's Corner menu for all four corners of a live rectangle applies only the
/// kind chosen.
#[test]
fn transform_panel_rectangle_corner_kind_applies_only_when_chosen() {
    check_corner_kind_menu(show, true, "Corner", [true; 4]);
}

/// The Transform panel's Corner menu for one corner of a live rectangle applies only the kind
/// chosen.
#[test]
fn transform_panel_single_rectangle_corner_kind_applies_only_when_chosen() {
    check_corner_kind_menu(show, false, "Top Right Corner", [false, true, false, false]);
}

/// The Properties panel's Corner menu for all four corners of a live rectangle applies only the
/// kind chosen.
#[test]
fn properties_panel_rectangle_corner_kind_applies_only_when_chosen() {
    check_corner_kind_menu(crate::panels::properties::transform_section, true, "Corner", [true; 4]);
}

/// The Properties panel's Corner menu for one corner of a live rectangle applies only the kind
/// chosen.
#[test]
fn properties_panel_single_rectangle_corner_kind_applies_only_when_chosen() {
    check_corner_kind_menu(crate::panels::properties::transform_section, false, "Top Right Corner", [false, true, false, false]);
}

/// Text that is no radius at the press is refused before it, as the field refuses it at its end: the
/// corners go back to their radius and the tool keeps its own. Text corrected by then is taken. A
/// field cleared at the press is back at the radius it opened on, which the tool takes.
#[test]
fn a_canvas_press_refuses_text_that_is_no_radius() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for (case, unreadable, erased, corner, expected) in
        [("no radius", "24 zz", 0, 5.0, None), ("corrected", "24 zz", 2, 24.0, Some(24.0)), ("cleared", "24", 2, 5.0, Some(5.0))]
    {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 5})).unwrap();
        corner_tool_with_last_radius(&mut app, true);
        let own = app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap();
        assert!(own != 5.0 && own != 24.0);
        let mut p = panel(app);
        p.click_role("Corner Radius", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("24");
        p.type_text(unreadable.strip_prefix("24").unwrap());
        for _ in 0..erased {
            p.key(Key::Backspace, Modifiers::NONE);
        }
        crate::canvas::dispatch(&mut p.app(), &PointerEvent::new(PointerKind::Down, 400.0, 400.0), Default::default());
        p.key(Key::Tab, Modifiers::NONE);
        let app = p.app();
        let node = first_selected(&app).unwrap();
        let shown = vectorcraft_doc::LiveCorners::of(&node).unwrap().drawn_radius(0);
        let radius = app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap();
        assert_eq!((shown, radius), (corner, expected.unwrap_or(own)), "{case}");
    }
}

/// The four corner labels of an unlinked Corner Radius, in the Transform panel and in the
/// Properties panel, start at one edge of their column whatever their widths, and the radius
/// fields after them line up.
#[test]
fn unlinked_corner_labels_start_in_one_column() {
    use craft::ui::contract::Role;
    let corners = ["Top Left", "Top Right", "Bottom Right", "Bottom Left"];
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::transform_section] {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap();
        set_pref(&mut app, "singleCornerRadius", false);
        let p = Panel::new(app, draw);
        let labels = corners.map(|name| p.rect_role(name, Role::LABEL));
        let fields = corners.map(|name| p.rect_role(name, Role::SPIN_BUTTON));
        assert!(labels[2].width() > labels[0].width() + 1.0, "Bottom Right {:?} is wider than Top Left {:?}", labels[2], labels[0]);
        for (name, (label, field)) in corners.iter().zip(labels.iter().zip(&fields)) {
            assert!((label.left() - labels[0].left()).abs() < 0.5, "{name} starts at {}, Top Left at {}", label.left(), labels[0].left());
            assert!((field.left() - fields[0].left()).abs() < 0.5, "{name}'s field starts at {}, Top Left's at {}", field.left(), fields[0].left());
        }
    }
}

/// A live rectangle and a live ellipse show their own angle apart from the Rotate field's box
/// angle, which Reset Bounding Box squares to the page. Selected shapes of one kind at different
/// angles show a blank angle. The shared angle is kept for the revision.
#[test]
fn a_rectangle_and_an_ellipse_show_their_angle() {
    let mut p = panel(new_app());
    for shape in ["shape.rectangle", "shape.ellipse"] {
        let mut ids = vec![];
        for (y, angle) in [(20, 30), (200, 60)] {
            let mut app = p.app();
            let id = app.run(shape, json!({"x": 50, "y": y, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
            app.run("object.rotate", json!({"angle": angle, "absolute": true})).unwrap();
            app.run("object.resetBoundingBox", json!({})).unwrap();
            ids.push(id);
        }
        p.app().run("select.set", json!({"ids": [ids[0]]})).unwrap();
        p.frame();
        assert_eq!((degrees(&p, "Rotate"), degrees(&p, "Angle")), (Some(0.0), Some(30.0)), "{shape}");
        let key = p.app().canvas.shape_numbers;
        assert!(key.is_some(), "{shape}: the angle is kept");
        p.frame();
        assert_eq!(p.app().canvas.shape_numbers, key, "{shape}: not measured again");
        p.app().run("select.set", json!({"ids": ids})).unwrap();
        p.frame();
        assert!(blank(p.value("Angle")), "{shape}: mixed angles");
        p.app().run("select.set", json!({"ids": [ids[1]]})).unwrap();
        p.frame();
        assert_eq!(degrees(&p, "Angle"), Some(60.0), "{shape}");
    }
}

/// Ellipse Properties' Constrain Pie Angle link: off at first, a click or Space on it toggles it, and
/// while it is on a typed Pie Start or End Angle moves the other angle by as much, keeping the span,
/// in one undo step. Off, each angle changes on its own.
#[test]
fn the_constrain_pie_angle_link_keeps_the_span() {
    const LINK: &str = "Constrain Pie Angle";
    let pie = |app: &VectorcraftApp| match &first_selected(app).unwrap().kind {
        NodeKind::Path { live: Some(l), .. } => match **l {
            LiveShape::Ellipse { pie, .. } => pie,
            ref k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    };
    let undo = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let mut app = new_app();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 80})).unwrap();
    app.run("object.setLiveShape", json!({"pieStart": 30, "pieEnd": 120})).unwrap();
    assert!(!app.ui.constrain_pie_angle, "off at first");
    let mut p = panel(app);
    p.click(LINK);
    assert!(p.app().ui.constrain_pie_angle, "a click turns it on");
    // A click leaves the focus where it was, so the link takes it first, as production's test gave it.
    p.focus(LINK);
    p.key(egui::Key::Space, egui::Modifiers::NONE);
    assert!(!p.app().ui.constrain_pie_angle, "Space turns it off");
    p.click(LINK);
    assert!(p.app().ui.constrain_pie_angle);
    let n = undo(&p.app());
    p.type_into("Pie Start Angle", "60");
    assert_eq!(pie(&p.app()), (60.0, 150.0));
    assert_eq!(undo(&p.app()), n + 1, "one undo step");
    p.type_into("Pie End Angle", "200");
    assert_eq!(pie(&p.app()), (110.0, 200.0));
    p.click(LINK);
    assert!(!p.app().ui.constrain_pie_angle);
    p.type_into("Pie Start Angle", "100");
    assert_eq!(pie(&p.app()), (100.0, 200.0), "off, the end stays");
}

/// A live line shows its Line Properties: a typed length keeps its first end in place and a typed
/// angle turns it about its midpoint, each one undo step. A line with other objects selected, and a
/// line after Expand Shape, show none.
#[test]
fn a_line_shows_and_takes_its_line_properties() {
    let ends = |app: &VectorcraftApp| match &first_selected(app).unwrap().kind {
        NodeKind::Path { live: Some(l), .. } => match **l {
            LiveShape::Line { a, b } => (a, b),
            ref k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    };
    let near = |p: Point, x: f64, y: f64| (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6;
    let undo = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let mut app = new_app();
    // 100 pt long, going down the page to the right: 53.13° clockwise, 306.87° counterclockwise.
    let id = app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 110, "y2": 130})).unwrap()["id"].as_u64().unwrap();
    let mut p = panel(app);
    assert_eq!(p.value("Line Length"), Some(pt(100.0)));
    assert!((degrees(&p, "Line Angle").unwrap() - 306.87).abs() < 0.05);
    let n = undo(&p.app());
    p.type_into("Line Length", "50");
    let (a, b) = ends(&p.app());
    assert!(near(a, 50.0, 50.0) && near(b, 80.0, 90.0), "{a:?} {b:?}");
    assert_eq!(undo(&p.app()), n + 1, "one undo step per edit");
    p.type_into("Line Angle", "90");
    let (a, b) = ends(&p.app());
    assert!(near(a, 65.0, 95.0) && near(b, 65.0, 45.0), "{a:?} {b:?}");
    assert_eq!(undo(&p.app()), n + 2, "one undo step per edit");
    assert_eq!(degrees(&p, "Line Angle"), Some(90.0));
    p.app().run("edit.undo", json!({})).unwrap();
    let (a, b) = ends(&p.app());
    assert!(near(a, 50.0, 50.0) && near(b, 80.0, 90.0), "one undo step: {a:?} {b:?}");
    // With a rectangle selected too, the fields would set the line alone: they don't show.
    let rect = p.app().run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    p.app().run("select.set", json!({"ids": [id, rect]})).unwrap();
    p.frame();
    assert!(!p.shows("Line Length"));
    p.app().run("select.set", json!({"ids": [id]})).unwrap();
    p.frame();
    assert!(p.shows("Line Length"));
    p.app().run("object.expandShape", json!({})).unwrap();
    p.frame();
    assert!(!p.shows("Line Length"));
}

#[test]
fn the_artboard_tool_shows_the_active_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap();
    let mut p = panel(app);
    assert_eq!(p.value("Width"), Some(pt(40.0)), "the selection first");
    p.app().run("tool.select", json!({"tool": "artboard"})).unwrap();
    p.frame();
    // Centre reference point: X 150, Y 100, W 300, H 200; no rotate/shear for artboards.
    let r = p.app().session.active().unwrap().doc.artboards[0].rect;
    assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(r.center().x)), Some(pt(r.center().y))));
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(r.width())), Some(pt(r.height()))));
    assert!(!p.shows("Rotate"));
}

/// Two Rotate increments in one frame turn a ruler guide to the final angle in one undo step.
#[test]
fn a_selected_guide_uses_the_final_angle_in_one_frame() {
    use craft::ui::contract::Role;
    use egui::{Event, Key, Modifiers};
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    let depth = undo_depth(&p.app());
    p.frame_with(
        [true, false, true, false]
            .into_iter()
            .map(|pressed| Event::Key { key: Key::ArrowUp, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE })
            .collect(),
    );
    let app = p.app();
    let st = app.session.active().unwrap();
    let [g] = &st.doc.ruler_guides()[..] else { panic!("the guide stays one ruler guide") };
    assert!(g.slant().is_some_and(|a| (a - 2.0).abs() < 0.01), "the guide runs at 2°: {g:?}");
    assert_eq!(undo_depth(&app), depth + 1, "one undo step for both increments");
}

#[test]
fn a_selected_guide_shows_and_sets_its_absolute_angle() {
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        assert_eq!(degrees(&p, "Angle"), Some(90.0), "{name}: an upright guide is at 90° from horizontal");
        assert_eq!(degrees(&p, "Rotate"), Some(0.0), "{name}: Rotate remains a relative increment");
        let depth = undo_depth(&p.app());
        p.type_into("Angle", "30");
        p.frame();
        assert_eq!(degrees(&p, "Angle"), Some(30.0), "{name}: the field reads the new orientation");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{name}: setting an orientation is one undo step");
        p.type_into("Angle", "210");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{name}: the same undirected line needs no edit");
        p.type_into("Angle", "-15");
        p.frame();
        assert_eq!(degrees(&p, "Angle"), Some(-15.0), "{name}: the new value is absolute, not incremental");
        p.app().run("guide.add", json!({"pos": 200, "vertical": false})).unwrap();
        p.app().run("guide.select", json!({"indexes": [0, 1]})).unwrap();
        p.frame();
        assert!(!p.enabled("Angle"), "{name}: multiple guides have no single angle property");
        assert!(p.enabled("Rotate"), "{name}: relative rotation of several guides is still available");
    }
}

/// A guide Rotate edit applies only to the guides selected when the edit begins.
#[test]
fn a_selection_change_during_a_guide_rotate_edit_drops_the_value() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.app().run("guide.select", json!({"indexes": [1]})).unwrap();
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 2, "{name}: neither guide becomes a path");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
    }
}

/// An X typed for one ruler guide and not entered is dropped when another guide with the same X is selected.
#[test]
fn an_unfinished_guide_position_does_not_reach_another_guide() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        p.click_role("X", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("20+");
        p.app().run("guide.select", json!({"indexes": [1]})).unwrap();
        p.frame();
        p.type_text("30");
        p.key(Key::Enter, Modifiers::NONE);
        let second = p.app().session.active().unwrap().doc.ruler_guides()[1].pos;
        assert!((second - 30.0).abs() < 1e-6, "{name}: the second guide takes 30, not 20+30: {second}");
    }
}

/// #1824: with an anchor selected with Direct Selection the panel shows that anchor's position,
/// and a new X moves it alone.
#[test]
fn an_anchor_selection_shows_and_moves_its_own_box() {
    let mut app = new_app();
    let square = json!({"anchors": [{"x": 20, "y": 30}, {"x": 120, "y": 30}, {"x": 120, "y": 130}, {"x": 20, "y": 130}], "closed": true});
    let id = app.run("path.create", square).unwrap()["id"].as_u64().unwrap();
    let mut p = panel(app);
    assert_eq!((p.value("X position"), p.value("Width")), (Some(pt(70.0)), Some(pt(100.0))), "the whole path");
    p.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]]})).unwrap();
    p.frame();
    assert_eq!((p.value("X position"), p.value("Y position"), p.value("Width")), (Some(pt(120.0)), Some(pt(30.0)), Some(pt(0.0))));
    p.type_into("X position", "150");
    let n = first_selected(&p.app()).unwrap();
    let Some(path) = n.path_data() else { panic!("a path") };
    let xs: Vec<f64> = path.subpaths[0].anchors.iter().map(|a| a.p.x).collect();
    assert_eq!(xs, [20.0, 150.0, 120.0, 20.0]);
}

/// #2398: the panel menu's Flip Horizontal and Flip Vertical mirror the selection across the
/// reference point, not across its centre.
#[test]
fn menu_flips_keep_the_reference_point() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    // Top-right reference point: (120, 30).
    app.ui.transform_panel.reference_point = 2;
    app.run("ui.transform.flipHorizontal", json!({})).unwrap();
    assert_eq!(app.selection_box().unwrap().rect, Rect::new(120.0, 30.0, 220.0, 80.0));
    app.run("ui.transform.flipVertical", json!({})).unwrap();
    assert_eq!(app.selection_box().unwrap().rect, Rect::new(120.0, -20.0, 220.0, 30.0));
}

/// The three commands act on the rotation field and on the Transform panel's shear field as they do
/// on X: the pattern-filled rectangle turns or shears with its tiles left as they are, its tiles
/// alone, or both.
#[test]
fn the_menu_choice_also_applies_to_rotation_and_shear() {
    for field in ["Rotate", "Shear"] {
        for (item, command) in PATTERN_MODES.iter().enumerate() {
            let case = format!("{command}, {field}");
            let (mut app, id) = pattern_app();
            app.run(command, json!({})).unwrap();
            let before = (app.selection_box().unwrap(), tiles(&app, id));
            let mut p = panel(app);
            p.type_into(field, "30");
            let after = {
                let mut app = p.app();
                (app.selection_box().unwrap(), tiles(&app, id))
            };
            assert_eq!(after.0 != before.0, item != 1, "{case}: the object {:?} → {:?}", before.0, after.0);
            // Turned or sheared tiles change their matrix's linear part; moved ones only its offset.
            assert_eq!(after.1[..4] != before.1[..4], item != 0, "{case}: the tiles {:?} → {:?}", before.1, after.1);
        }
    }
}

/// Use Registration Point for Symbol on a reflected, a rotated and a sheared symbol instance:
/// the panel shows X and Y at the registration point where the instance's transform put it (not at
/// the box's point of the same index), a new X moves it there, and the rotation field and the flip
/// commands turn and mirror the instance about it.
#[test]
fn use_registration_point_for_symbol_follows_a_transformed_instance() {
    // How each instance is transformed after it is made: (command, params).
    let shapes = [
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.rotate", json!({"angle": 90})),
        // About the registration point (the top-left corner), which then lies on the box's
        // top edge but on none of its nine reference points.
        ("object.shear", json!({"angle": 30, "axis": "horizontal", "origin": [100, 50]})),
    ];
    // The registration point (the art's top-left) where the instance's transform puts it.
    let registration = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::SymbolInstance { xf, .. } => *xf * craft_geom::Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF),
        k => panic!("not an instance: {k:?}"),
    };
    let near = |a: craft_geom::Point, b: craft_geom::Point| (a - b).hypot() < 1e-6;
    for (cmd, params) in &shapes {
        let case = format!("{cmd} {params}");
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run(cmd, params.clone()).unwrap();
        app.run("prefs.set", json!({"key": "useRegistrationPointForSymbol", "value": true})).unwrap();
        let q = registration(&app, id);
        let mut p = panel(app);
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(q.x)), Some(pt(q.y))), "{case}: X/Y at {q:?}");
        // A new X moves the registration point there.
        p.type_into("X position", &format!("{}", q.x - 40.0));
        let q = craft_geom::Point::new(q.x - 40.0, q.y);
        assert!(near(registration(&p.app(), id), q), "{case}: moved to {q:?}, now {:?}", registration(&p.app(), id));
        // The rotation field turns it about the registration point.
        let angle = p.app().selection_box().unwrap().angle;
        let before = p.app().session.active().unwrap().revision;
        p.type_into("Rotate", &format!("{}", angle + 30.0));
        assert_ne!(p.app().session.active().unwrap().revision, before, "{case}: turned");
        assert!(near(registration(&p.app(), id), q), "{case}: rotated about {q:?}, now {:?}", registration(&p.app(), id));
        // The flips mirror it about the registration point.
        for flip in ["ui.transform.flipHorizontal", "ui.transform.flipVertical"] {
            let before = p.app().session.active().unwrap().revision;
            p.app().run(flip, json!({})).unwrap();
            assert_ne!(p.app().session.active().unwrap().revision, before, "{case}: {flip} flipped");
            assert!(near(registration(&p.app(), id), q), "{case}: {flip} about {q:?}, now {:?}", registration(&p.app(), id));
        }
    }
}

/// Projected symbol registration is the displayed and edited page point, including while sizing
/// and turning the instance. The existing flat box measurements still decide the W/H values.
#[test]
fn a_projected_symbol_uses_its_drawn_registration_point_for_transforms() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let st = app.session.active_mut().unwrap();
    let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(vectorcraft_doc::NodeId(id)).unwrap();
    let h = craft_geom::Homography::from_array([1.0, 0.0, 44.0, 0.0, 1.0, 22.0, 0.002, 0.0, 1.0]).unwrap();
    node.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
        projection: Some(h.to_array()),
        ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)
    }));
    app.run("prefs.set", json!({"key": "useRegistrationPointForSymbol", "value": true})).unwrap();
    let registration = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        let NodeKind::SymbolInstance { xf, .. } = &node.kind else { panic!("symbol instance") };
        let flat = *xf * craft_geom::Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF);
        node.projection().unwrap().apply(flat).unwrap()
    };
    let near = |a: craft_geom::Point, b: craft_geom::Point| (a - b).hypot() < 1e-6;
    let q = registration(&app);
    assert!(near(q, craft_geom::Point::new(120.0, 60.0)), "the projection moves the original registration point");
    let mut p = panel(app);
    assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(q.x)), Some(pt(q.y))));
    p.type_into("X position", "180");
    assert!(near(registration(&p.app()), craft_geom::Point::new(180.0, q.y)), "X moves the projected point");
    p.type_into("Y position", "90");
    let q = craft_geom::Point::new(180.0, 90.0);
    assert!(near(registration(&p.app()), q), "Y moves the projected point");
    let before = p.app().session.active().unwrap().revision;
    let angle = p.app().selection_box().unwrap().angle;
    p.type_into("Rotate", &format!("{}", angle + 30.0));
    assert_ne!(p.app().session.active().unwrap().revision, before);
    assert!(near(registration(&p.app()), q), "rotation keeps the projected registration point");
    let before = p.app().session.active().unwrap().revision;
    let width = p.app().selection_page_box().unwrap().rect.width();
    p.type_into("Width", &format!("{}", width + 30.0));
    assert_ne!(p.app().session.active().unwrap().revision, before);
    assert!(near(registration(&p.app()), q), "sizing keeps the projected registration point");
}

/// A zero-size request is an edit; even when it collapses a projected symbol, its registration
/// point should stay in place during the live edit and after Enter.
#[test]
fn a_zero_size_keeps_a_projected_symbol_registration_point_in_place() {
    use egui::{Key, Modifiers};

    let mut all_kept = true;
    let mut reports = Vec::new();
    for preview in [false, true] {
        for linked in [false, true] {
            for field in ["Width", "Height"] {
                let mut app = new_app();
                app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
                app.run("stroke.set", json!({"weight": 10})).unwrap();
                let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
                app.run("select.set", json!({"ids": [id]})).unwrap();
                let st = app.session.active_mut().unwrap();
                let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(vectorcraft_doc::NodeId(id)).unwrap();
                let h = craft_geom::Homography::from_array([1.0, 0.0, 10.0, 0.0, 1.0, 5.0, 0.0, 0.0, 1.0]).unwrap();
                node.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
                    projection: Some(h.to_array()),
                    ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)
                }));
                set_pref(&mut app, "useRegistrationPointForSymbol", true);
                set_pref(&mut app, "usePreviewBounds", preview);
                set_pref(&mut app, "constrainProportions", linked);
                set_pref(&mut app, "scaleStrokes", false);
                set_pref(&mut app, "scaleSymbolArtStrokes", false);
                let mut p = panel(app);
                let snapshot = |p: &Panel, phase: &str| {
                    let mut app = p.app();
                    let measured = app.selection_page_box().map(|b| (b.rect.width(), b.rect.height()));
                    let interaction = app.session.in_interaction();
                    let undo = undo_depth(&app);
                    let st = app.session.active().unwrap();
                    let node = st.doc.node(vectorcraft_doc::NodeId(id));
                    let symbol = node.and_then(|n| {
                        let NodeKind::SymbolInstance { xf, .. } = &n.kind else { return None };
                        let flat = *xf * craft_geom::Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF);
                        let projection = n.projection();
                        Some((
                            *xf,
                            craft_geom::Homography::affine_is_invertible(*xf),
                            flat,
                            projection.as_ref().map(|h| h.to_array()),
                            projection.and_then(|h| h.apply(flat)).unwrap_or(flat),
                        ))
                    });
                    let point = symbol.as_ref().map(|(_, _, _, _, projected)| *projected);
                    let report = format!(
                        "PROJECTED_ZERO field={field} preview_bounds={preview} linked={linked} phase={phase} measured={measured:?} interaction={interaction} undo={undo} symbol_affine_invertible_flat_projection_projected={symbol:?}"
                    );
                    (point, undo, interaction, report)
                };
                let (before, depth, _, start_report) = snapshot(&p, "before");
                p.click_role(field, craft::ui::contract::Role::SPIN_BUTTON);
                p.key(Key::A, Modifiers::COMMAND);
                p.type_text("0");
                let (live, _, _, live_report) = snapshot(&p, "live");
                p.key(Key::Enter, Modifiers::NONE);
                let (committed, final_depth, interaction, commit_report) = snapshot(&p, "committed");
                let kept = |point: Option<craft_geom::Point>| before.zip(point).is_some_and(|(a, b)| (a - b).hypot() < 1e-6);
                all_kept &= kept(live) && kept(committed) && final_depth == depth + 1 && !interaction;
                reports.extend([start_report, live_report, commit_report]);
            }
        }
    }
    assert!(all_kept, "zero-size edits keep the registration point and commit one undo step:\n{}", reports.join("\n"));
}

/// Use Registration Point for Symbol: a W typed for an instance, square to the page or turned by 30°, keeps its
/// registration point in place and gives the width on the page, also with Use Preview Bounds measuring a stroke that
/// does not scale.
#[test]
fn a_typed_size_keeps_the_registration_point_in_place() {
    let registration = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::SymbolInstance { xf, .. } => *xf * craft_geom::Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF),
        k => panic!("not an instance: {k:?}"),
    };
    for (turn, preview, aligned) in [(0.0, true, false), (30.0, false, false), (30.0, true, false), (0.0, false, true)] {
        let case = format!("{turn}°, preview bounds {preview}, pixel-aligned {aligned}");
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        app.run("stroke.set", json!({"weight": 10})).unwrap();
        let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0, "alignToPixelGrid": aligned})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("object.rotate", json!({"angle": turn})).unwrap();
        app.run("prefs.set", json!({"key": "useRegistrationPointForSymbol", "value": true})).unwrap();
        set_pref(&mut app, "usePreviewBounds", preview);
        let q = registration(&app, id);
        let mut p = panel(app);
        let before = p.app().session.active().unwrap().revision;
        p.type_into("Width", "150");
        assert_ne!(p.app().session.active().unwrap().revision, before, "{case}: sized");
        let now = registration(&p.app(), id);
        assert!((now - q).hypot() < 1e-6, "{case}: kept {q:?}, now {now:?}");
        assert_eq!(p.value("Width"), Some(pt(150.0)), "{case}: the width on the page");
        assert!(!p.app().ui.status.contains("Pixel alignment takes precedence"), "{case}: {}", p.app().ui.status);
    }
}

#[test]
fn a_typed_width_can_be_smaller_than_the_bounding_box_drag_floor() {
    let mut app = new_app();
    // Its middle is on the page, so that turned it is still on the drawing area.
    app.run("shape.rectangle", json!({"x": 100, "y": -9900, "width": 100, "height": 20000})).unwrap();
    set_pref(&mut app, "usePreviewBounds", false);
    set_pref(&mut app, "constrainProportions", false);
    app.run("object.rotate", json!({"angle": 90})).unwrap();
    let mut p = panel(app);
    p.type_into("Width", "1");
    let after = p.app().selection_page_box().unwrap().rect;
    assert!((after.width() - 1.0).abs() < 1e-6 && (after.height() - 100.0).abs() < 1e-6, "{after:?}");
}

/// Turning Smaller Steps for X, Y, W and H in Large Units on while the Properties panel is open changes what the next
/// wheel notch over W does.
#[test]
fn the_wheel_follows_the_step_preference_while_the_panel_is_open() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    app.run("document.setUnits", json!({"units": "Centimeters"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    let mut p = Panel::new(app, crate::panels::properties::show);
    p.room(egui::vec2(400.0, 900.0));
    let width = |p: &Panel| p.numeric_role("Width", Role::SPIN_BUTTON).and_then(|n| n.value).unwrap();
    p.type_into("Width", "5");
    p.wheel_field("Width", 1);
    p.end_wheel();
    assert!((width(&p) - 6.0).abs() < 1e-6, "a whole centimeter: {}", width(&p));
    set_pref(&mut p.app(), "transformUnitSteps", true);
    p.frame();
    p.wheel_field("Width", 1);
    p.end_wheel();
    assert!((width(&p) - 6.1).abs() < 1e-6, "a tenth of a centimeter: {}", width(&p));
}

/// The wheel over W takes it down to 0 in one gesture and back up in the next.
#[test]
fn a_width_turned_to_zero_with_the_wheel_goes_back_up() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 2, "height": 10})).unwrap();
    set_pref(&mut app, "usePreviewBounds", false);
    set_pref(&mut app, "constrainProportions", false);
    let mut p = panel(app);
    let width = |p: &Panel| p.app().selection_page_box().unwrap().rect.width();
    p.wheel_field("Width", -2);
    p.end_wheel();
    let small = width(&p);
    assert!(small > 0.0 && small < 0.01, "{small}");
    p.wheel_on("Width", 3);
    p.end_wheel();
    assert!(width(&p) > 1.0, "{}", width(&p));
}

/// Shows a panel's content.
type Draw = fn(&mut VectorcraftApp, &mut Ui);

/// The Transform panel and the Properties panel, each with its name.
const PANELS: [(&str, Draw); 2] = [("Transform", show), ("Properties", crate::panels::properties::show)];

/// A 100 × 50 rectangle at (80, 90), selected, in a 300 × 300 document.
fn rectangle_app() -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 80, "y": 90, "width": 100, "height": 50})).unwrap();
    app
}

/// The Artboard tool on a 300 × 200 artboard.
fn artboard_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app
}

/// Turns the wheel over the number field named `name` by two notches up, without a click.
fn hover_wheel(p: &mut Panel, name: &str) {
    let at = p.rect(name).center();
    p.frame_with(vec![egui::Event::PointerMoved(at)]);
    p.wheel_on(name, 2);
    p.end_wheel();
}

/// The wheel over X, Y, W or H steps that value alone while no field has the focus, for the selected object and for the
/// active artboard, and the turn is one undo step. The artboard's rulers count from its corner, which its X and Y move.
#[test]
fn the_wheel_over_an_unfocused_transform_field_steps_it() {
    let object = |app: &mut VectorcraftApp| app.selection_page_box().unwrap().rect;
    let artboard = |app: &mut VectorcraftApp| app.session.active().unwrap().doc.artboards[0].rect;
    type Case = (&'static str, fn() -> VectorcraftApp, fn(&mut VectorcraftApp) -> Rect, [f64; 4]);
    let cases: [Case; _] =
        [("object", rectangle_app, object, [130.0, 115.0, 100.0, 50.0]), ("artboard", artboard_app, artboard, [150.0, 100.0, 300.0, 200.0])];
    for (panel_name, draw) in PANELS {
        for (kind, new, rect, start) in cases {
            for (index, field) in ["X position", "Y position", "Width", "Height"].into_iter().enumerate() {
                let mut app = new();
                set_pref(&mut app, "constrainProportions", false);
                let mut p = Panel::new(app, draw);
                p.room(egui::vec2(400.0, 900.0));
                p.frame();
                let depth = undo_depth(&p.app());
                hover_wheel(&mut p, field);
                let mut expected = start;
                expected[index] += 2.0;
                let r = rect(&mut p.app());
                let left = [r.center().x, r.center().y, r.width(), r.height()];
                let off = left.iter().zip(expected).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                assert!(off < 1e-6, "{panel_name}, {kind}, {field}: {left:?}, not {expected:?}");
                assert_eq!(undo_depth(&p.app()), depth + 1, "{panel_name}, {kind}, {field}: one undo step");
            }
        }
    }
}

/// The wheel over an artboard's X moves the artboard by the notches turned, also when the turn begins while a typed
/// width, which moved the corner the rulers count from, is not entered yet.
#[test]
fn the_wheel_over_artboard_x_after_a_typed_width_moves_by_its_notches() {
    use egui::{Key, Modifiers};
    for (panel_name, draw) in PANELS {
        let mut app = artboard_app();
        set_pref(&mut app, "constrainProportions", false);
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(400.0, 900.0));
        p.click("Width");
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("400");
        hover_wheel(&mut p, "X position");
        let r = p.app().session.active().unwrap().doc.artboards[0].rect;
        assert!((r.width() - 400.0).abs() < 1e-6, "{panel_name}: the typed width stays: {r:?}");
        assert!((r.center().x - 152.0).abs() < 1e-6, "{panel_name}: two notches to the right: {r:?}");
    }
}

/// The wheel over X leaves a locked artboard where it is, and moves it by the notches turned once it is unlocked.
#[test]
fn the_wheel_over_artboard_x_moves_it_only_after_unlocking() {
    let mut app = artboard_app();
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    let mut p = panel(app);
    let rect = |p: &Panel| p.app().session.active().unwrap().doc.artboards[0].rect;
    let before = rect(&p);
    let depth = undo_depth(&p.app());
    hover_wheel(&mut p, "X position");
    assert_eq!(rect(&p), before);
    assert_eq!(undo_depth(&p.app()), depth);
    assert!(p.app().ui.status.contains("locked"), "the status line says why: {:?}", p.app().ui.status);

    p.app().run("artboard.setProps", json!({"index": 0, "locked": false})).unwrap();
    p.frame();
    let depth = undo_depth(&p.app());
    hover_wheel(&mut p, "X position");
    assert_eq!(rect(&p), Rect::new(before.x0 + 2.0, before.y0, before.x1 + 2.0, before.y1));
    assert_eq!(undo_depth(&p.app()), depth + 1);
}

/// A trackpad scroll over a field that has no focus leaves the object as it is.
#[test]
fn a_trackpad_over_an_unfocused_transform_field_changes_nothing() {
    let mut p = panel(rectangle_app());
    let before = p.app().selection_page_box().unwrap();
    let depth = undo_depth(&p.app());
    let at = p.rect("Width").center();
    p.frame_with(vec![egui::Event::PointerMoved(at)]);
    assert!(!p.focused("Width"));
    p.frame_with(vec![craft::ui::testing::pointer::trackpad(120.0)]);
    p.end_wheel();
    assert_eq!(p.app().selection_page_box(), Some(before));
    assert_eq!(undo_depth(&p.app()), depth);
}

/// The wheel over the X of a selected vertical ruler guide, and the Y of a horizontal one, moves the guide while the
/// field has no focus.
#[test]
fn the_wheel_over_an_unfocused_guide_position_moves_the_guide() {
    for (panel_name, draw) in PANELS {
        for (field, vertical) in [("X", true), ("Y", false)] {
            let mut app = new_app();
            app.run("guide.add", json!({"vertical": vertical, "pos": 120})).unwrap();
            app.run("guide.select", json!({"indexes": [0]})).unwrap();
            let mut p = Panel::new(app, draw);
            p.room(egui::vec2(400.0, 900.0));
            p.frame();
            hover_wheel(&mut p, field);
            let pos = p.app().session.active().unwrap().doc.ruler_guides()[0].pos;
            assert!((pos - 122.0).abs() < 1e-6, "{panel_name}, {field}: {pos}");
        }
    }
}

/// Tab goes X, Y, W, H and then to the link between W and H, and Shift+Tab goes back, for the selected object and for the
/// active artboard. X and W stay on the first row, Y and H on the second.
#[test]
fn tab_goes_down_the_position_column_and_then_the_size_column() {
    use egui::{Key, Modifiers};
    const STOPS: [&str; 5] = ["X position", "Y position", "Width", "Height", "Maintain aspect ratio"];
    for (panel_name, draw) in PANELS {
        for (kind, new) in [("object", rectangle_app as fn() -> VectorcraftApp), ("artboard", artboard_app)] {
            let mut p = Panel::new(new(), draw);
            p.room(egui::vec2(400.0, 900.0));
            p.focus(STOPS[0]);
            for stop in &STOPS[1..] {
                p.key(Key::Tab, Modifiers::NONE);
                assert!(p.focused(stop), "{panel_name}, {kind}: Tab goes to {stop}, not {}", p.focus_stop());
            }
            for stop in STOPS[..4].iter().rev() {
                p.key(Key::Tab, Modifiers::SHIFT);
                assert!(p.focused(stop), "{panel_name}, {kind}: Shift+Tab goes to {stop}, not {}", p.focus_stop());
            }
            let [x, y, w, h] = ["X position", "Y position", "Width", "Height"].map(|name| p.rect(name));
            let same_row = |a: egui::Rect, b: egui::Rect| (a.center().y - b.center().y).abs() < 1.0;
            assert!(same_row(x, w) && same_row(y, h), "{panel_name}, {kind}: X and W, then Y and H: {x:?} {w:?} {y:?} {h:?}");
            assert!(x.bottom() <= y.top() && x.right() <= w.left() && y.right() <= h.left(), "{panel_name}, {kind}: {x:?} {y:?} {w:?} {h:?}");
        }
    }
}

/// A height typed for a horizontal line leaves the line as it is, and the status bar says why.
#[test]
fn a_height_typed_for_a_flat_line_is_reported() {
    let mut app = new_app();
    app.run("shape.line", json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap();
    set_pref(&mut app, "usePreviewBounds", false);
    set_pref(&mut app, "constrainProportions", false);
    let mut p = panel(app);
    let depth = undo_depth(&p.app());
    p.type_into("Height", "30");
    let app = p.app();
    assert!(app.ui.status.contains("no height to scale"), "{}", app.ui.status);
    assert_eq!(undo_depth(&app), depth);
}

#[test]
fn page_readouts_agree_after_resizing_nested_rotated_symbol_art() {
    use std::sync::Arc;

    use craft_geom::{Affine, PathData, SubPath};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Symbol};

    let mut doc = Document::new(400.0, 400.0);
    let points = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let triangle = Node::path(
        doc.alloc_id(),
        PathData::single(SubPath::polyline(&points, true)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: Arc::new(triangle) });
    let turned = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: Affine::rotate(std::f64::consts::FRAC_PI_4) });
    doc.symbols.push(Symbol { dynamic: false, name: "Turned".into(), art: Arc::new(turned) });
    let aligned = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Turned".into(), xf: Affine::IDENTITY });
    doc.symbols.push(Symbol { dynamic: false, name: "Wrapped".into(), art: Arc::new(aligned) });
    let outer = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wrapped".into(), xf: Affine::IDENTITY });
    let id = outer.id;
    doc.insert(Some(doc.layers[0].id), 0, outer).unwrap();

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.add_document(doc, None);
    set_pref(&mut app, "usePreviewBounds", false);
    set_pref(&mut app, "constrainProportions", false);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut p = panel(app);
    let placement = |p: &Panel| {
        let app = p.app();
        let n = app.session.doc().unwrap().doc.node(id).unwrap();
        let NodeKind::SymbolInstance { xf, .. } = &n.kind else { panic!("the resized object is a symbol instance") };
        xf.as_coeffs()
    };
    let heights = |p: &mut Panel, expected: f64| {
        let shown = p.value("Height").unwrap();
        let shown = Unit::Points.parse_with_decimal_comma(&shown).unwrap();
        let info = p.app().run("info.readout", json!({})).unwrap();
        let units = p.app().run("addon.units.selectionSize", json!({})).unwrap();
        assert!((shown - expected).abs() < 0.01, "Inspector {shown}; expected {expected}");
        let exact = info["height"].as_f64().unwrap();
        assert!((exact - expected).abs() < 1e-6, "{info}");
        assert!((units["height"]["points"].as_f64().unwrap() - expected).abs() < 1e-6, "{units}");
        assert!(info.get("boundsApproximate").is_none() && units.get("boundsApproximate").is_none());
        exact
    };
    let original_height = heights(&mut p, 100.0 / 2.0_f64.sqrt());
    let original_placement = placement(&p);
    for basis in ["box", "page"] {
        p.app().run("object.setBounds", json!({"height": original_height, "basis": basis})).unwrap();
        assert_eq!(placement(&p), original_placement, "the exact {basis} measurement should round-trip");
    }
    p.type_into("Height", "100");
    heights(&mut p, 100.0);
    p.frame();
    heights(&mut p, 100.0);

    let before = placement(&p);
    let shown = p.value("Height").unwrap();
    p.type_into("Height", &shown);
    let after = placement(&p);
    let mut pairs = before.into_iter().zip(after);
    assert_eq!(pairs.len(), 6);
    assert!(pairs.all(|(a, b)| (a - b).abs() < 1e-9), "{before:?} changed to {after:?}");
    heights(&mut p, 100.0);
}

#[test]
fn page_bounds_cache_follows_measurement_and_selection_changes() {
    let mut app = new_app();
    let id = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 80, "height": 40})).unwrap()["id"].clone();
    app.run("stroke.set", json!({"weight": 10})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let geometric = app.selection_page_box().unwrap();
    assert_eq!(app.selection_page_box(), Some(geometric));
    set_pref(&mut app, "usePreviewBounds", true);
    let visual = app.selection_page_box().unwrap();
    assert!(visual.rect.width() > geometric.rect.width());
    app.run("select.none", json!({})).unwrap();
    assert_eq!(app.selection_page_box(), None);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(app.selection_page_box(), Some(visual));
    set_pref(&mut app, "usePreviewBounds", false);
    assert_eq!(app.selection_page_box(), Some(geometric));
}

#[test]
fn artboard_fields_keep_the_reference_point() {
    let r = Rect::new(0.0, 0.0, 300.0, 200.0);
    // Centre: a new X centres it there, a new W grows it both ways.
    assert_eq!(artboard_rect(r, 4, Some(200.0), None, None, None, false), Rect::new(50.0, 0.0, 350.0, 200.0));
    assert_eq!(artboard_rect(r, 4, None, None, Some(400.0), None, false), Rect::new(-50.0, 0.0, 350.0, 200.0));
    // Top-left: a new W keeps the left edge; linked, H follows.
    assert_eq!(artboard_rect(r, 0, None, None, Some(600.0), None, true), Rect::new(0.0, 0.0, 600.0, 400.0));
    // A new side is at least 1 pt; one the artboard has already stays.
    assert_eq!(artboard_rect(r, 0, None, None, Some(0.5), None, false), Rect::new(0.0, 0.0, 1.0, 200.0));
    let thin = Rect::new(0.0, 0.0, 0.5, 200.0);
    assert_eq!(artboard_rect(thin, 0, None, None, None, Some(50.0), false), Rect::new(0.0, 0.0, 0.5, 50.0));
    // Bottom-right: a new Y puts the bottom edge there.
    assert_eq!(artboard_rect(r, 8, None, Some(500.0), None, None, false), Rect::new(0.0, 300.0, 300.0, 500.0));
}

/// Types `value` into the panel's Shear field of a [`shear_app`] and returns the panel.
fn type_shear(value: &str) -> Panel {
    let mut p = panel(shear_app());
    p.type_into("Shear", value);
    p
}

/// The Shear field takes -359° to 359°: a typed 120, 359 and -359 shear about the reference point
/// (the centre) as `object.shear` does with that angle, and 120 slants as -60 does.
#[test]
fn the_shear_field_takes_angles_from_minus_359_to_359() {
    for (typed, angle, like) in [("120", 120.0, Some(-60.0)), ("359", 359.0, None), ("-359", -359.0, None), ("45", 45.0, None)] {
        let before = shear_app().selection_box().unwrap();
        let p = type_shear(typed);
        let mut app = p.app();
        assert_eq!(app.ui.status, "", "{typed}: no error");
        let got = app.selection_box().unwrap();
        assert_ne!(got, before, "{typed}: sheared");
        let mut want = shear_app();
        want.run("object.shear", json!({"angle": angle, "axis": "horizontal", "origin": [150, 70]})).unwrap();
        assert_eq!(got, want.selection_box().unwrap(), "{typed}");
        if let Some(like) = like {
            let mut same = shear_app();
            same.run("object.shear", json!({"angle": like, "axis": "horizontal", "origin": [150, 70]})).unwrap();
            let (a, b) = (got.rect, same.selection_box().unwrap().rect);
            assert!(
                (a.x0 - b.x0).abs() < 1e-6 && (a.x1 - b.x1).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6,
                "{typed}: {a:?} like {b:?}"
            );
        }
    }
}

/// A typed ±90 or ±270, which have no shear, and a typed 360 or ±400, outside -359 to 359, leave the
/// rectangle as it is, record no undo step and put an error in the status bar.
#[test]
fn the_shear_field_shows_the_error_for_an_angle_with_no_shear() {
    for field in ["Shear", "Vertical Shear"] {
        for typed in ["90", "-90", "270", "-270", "360", "400", "-400"] {
            let mut app = shear_app();
            let before = app.selection_box().unwrap();
            let (revision, undo) = (app.session.active().unwrap().revision, undo_depth(&app));
            let mut p = panel(app);
            p.type_into(field, typed);
            let mut app = p.app();
            assert!(!app.ui.status.is_empty(), "{field} {typed}: an error shows");
            assert_eq!(app.selection_box().unwrap(), before, "{field} {typed}: nothing moved");
            assert_eq!(app.session.active().unwrap().revision, revision, "{field} {typed}: unchanged");
            assert_eq!(undo_depth(&app), undo, "{field} {typed}: no undo step");
        }
    }
}

/// Types `first` into the number field `name`, checks that it shows in the document, then empties the field, types
/// `then` (nothing when empty) and presses Enter: the document is as it was, with no preview open and no undo step.
fn a_field_puts_back(app: VectorcraftApp, name: &str, first: &str, then: &str) {
    use egui::{Key, Modifiers};
    let before = app.session.doc().unwrap().doc.clone();
    let steps = undo_depth(&app);
    let mut p = panel(app);
    p.click_role(name, craft::ui::contract::Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text(first);
    assert_ne!(*p.app().session.doc().unwrap().doc, *before, "{name}: {first} shows as it is typed");
    p.key(Key::A, Modifiers::COMMAND);
    p.key(Key::Backspace, Modifiers::NONE);
    assert_eq!(*p.app().session.doc().unwrap().doc, *before, "{name}: blank restores before commit");
    p.type_text(then);
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    assert!(!app.session.in_interaction(), "{name}: {first}, then {then:?}: no preview is open");
    assert_eq!(*app.session.doc().unwrap().doc, *before, "{name}: {first}, then {then:?}: the document is as it was");
    assert_eq!(undo_depth(&app), steps, "{name}: {first}, then {then:?}: no undo step");
}

/// Rotate and the two Shear fields put the art back when a value that showed is replaced by a blank field, and Shear also
/// when it is replaced by 0°.
#[test]
fn rotate_and_shear_put_the_art_back_when_left_blank_or_at_0() {
    for (name, then) in [("Rotate", ""), ("Shear", ""), ("Shear", "0"), ("Vertical Shear", ""), ("Vertical Shear", "0")] {
        a_field_puts_back(shear_app(), name, "5", then);
    }
}

/// An asymmetric path selected with the top-left reference point at (30, 40).
fn vertical_shear_app() -> (VectorcraftApp, vectorcraft_doc::NodeId) {
    let mut app = new_app();
    let id = app.run("path.create", json!({"anchors": [{"x": 30, "y": 40}, {"x": 90, "y": 60}, {"x": 65, "y": 115}], "closed": true})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.ui.transform_panel.reference_point = 0;
    (app, vectorcraft_doc::NodeId(id))
}

fn shear_vertices(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> Vec<Point> {
    let node = app.session.doc().unwrap().doc.node(id).unwrap();
    node.path_data().unwrap().subpaths[0].anchors.iter().map(|anchor| anchor.p).collect()
}

fn assert_vertical_shear(app: &VectorcraftApp, id: vectorcraft_doc::NodeId, before: &[Point], angle: f64) {
    let after = shear_vertices(app, id);
    let tangent = angle.to_radians().tan();
    assert_eq!(after.len(), before.len());
    for (got, start) in after.iter().zip(before) {
        assert!((got.x - start.x).abs() < 1e-9);
        assert!((got.y - start.y - (start.x - 30.0) * tangent).abs() < 1e-9);
    }
}

/// Previews use the original reference even when a negative shear moves the bounding box's top.
#[test]
fn vertical_shear_previews_and_commits_about_the_selected_reference_point() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    for (typed, sign) in [("30", 1.0), ("-30", -1.0)] {
        let (app, id) = vertical_shear_app();
        let original = shear_vertices(&app, id);
        let depth = undo_depth(&app);
        let mut p = panel(app);
        p.click_role("Vertical Shear", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text(typed);
        p.frame();
        {
            let app = p.app();
            assert_vertical_shear(&app, id, &original, 30.0 * sign);
            assert_eq!(undo_depth(&app), depth);
        }
        p.type_text(".5");
        p.key(Key::Enter, Modifiers::NONE);
        let mut app = p.app();
        assert_vertical_shear(&app, id, &original, 30.5 * sign);
        assert!(!app.session.in_interaction());
        assert_eq!(undo_depth(&app), depth + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(shear_vertices(&app, id), original);
    }
}

#[test]
fn vertical_shear_alt_enter_copies_the_path_once() {
    let (app, id) = vertical_shear_app();
    let original = shear_vertices(&app, id);
    let depth = undo_depth(&app);
    let mut p = panel(app);
    p.type_into_with("Vertical Shear", "-30", egui::Modifiers::ALT);
    let mut app = p.app();
    let [copy] = app.session.doc().unwrap().selection.objects.as_slice() else { panic!("expected one selected copy") };
    let copy = *copy;
    assert_ne!(copy, id);
    assert_eq!(shear_vertices(&app, id), original);
    assert_vertical_shear(&app, copy, &original, -30.0);
    assert_eq!(undo_depth(&app), depth + 1);
    app.run("edit.undo", json!({})).unwrap();
    let st = app.session.doc().unwrap();
    assert!(st.doc.node(copy).is_none());
    assert_eq!(st.selection.objects, [id]);
    assert_eq!(shear_vertices(&app, id), original);
}

/// An app with a document and the Transform panel closed.
fn app_without_transform_panel() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    if crate::panel_docking::visible(&app, "transform") {
        app.run("window.panel.close", json!({"panel": "transform"})).unwrap();
    }
    assert!(!crate::panel_docking::visible(&app, "transform"));
    app.session.take_shape_drawn();
    app
}

/// With Show on Shape Creation on, a shape drawn by a command or with OK in a shape tool's dialog
/// shows the closed Transform panel; with it off, after a canceled dialog, for other edits, for
/// saved steps and in Presentation Mode the panel stays closed.
#[test]
fn show_on_shape_creation_shows_the_transform_panel_after_a_shape() {
    let ctx = crate::testing::ui_context();
    let visible = |app: &VectorcraftApp| crate::panel_docking::visible(app, "transform");
    let rect = json!({"x": 10, "y": 10, "width": 40, "height": 30});

    let mut app = app_without_transform_panel();
    app.run("shape.rectangle", rect.clone()).unwrap();
    show_on_shape_creation(&mut app, &ctx);
    assert!(!visible(&app), "off: the panel stays closed");

    let mut app = app_without_transform_panel();
    // A selected rectangle to move, drawn while the preference is off.
    let id = app.run("shape.rectangle", rect.clone()).unwrap()["id"].as_u64().unwrap();
    app.session.take_shape_drawn();
    set_pref(&mut app, "showOnShapeCreation", true);
    let x0 = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    let before = x0(&app);
    app.run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(x0(&app), before + 5.0, "the move moved the rectangle");
    show_on_shape_creation(&mut app, &ctx);
    assert!(!visible(&app), "an edit that draws no shape");
    app.replay("shape.rectangle", rect.clone()).unwrap();
    show_on_shape_creation(&mut app, &ctx);
    assert!(!visible(&app), "saved steps");
    // A dialog that is canceled draws nothing; OK draws the shape. The dialogs open in the window.
    app.adopt_context(&ctx);
    app.run("tool.select", json!({"tool": "ellipse"})).unwrap();
    crate::dialogs::open_tool_dialog(&mut app, "ellipse", json!({"x": 10.0, "y": 10.0}));
    cancel_dialog(&mut app);
    show_on_shape_creation(&mut app, &ctx);
    assert!(!visible(&app), "a canceled dialog");
    crate::dialogs::open_tool_dialog(&mut app, "ellipse", json!({"x": 10.0, "y": 10.0}));
    confirm_dialog(&mut app);
    show_on_shape_creation(&mut app, &ctx);
    assert!(visible(&app), "OK in the Ellipse dialog");
    // Shown already: another shape leaves it showing.
    app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 30})).unwrap();
    show_on_shape_creation(&mut app, &ctx);
    assert!(visible(&app), "a shape with the panel showing");

    // Presentation Mode keeps the panels hidden, also once it ends.
    let mut app = app_without_transform_panel();
    set_pref(&mut app, "showOnShapeCreation", true);
    app.ui.screen_mode = 3;
    app.run("shape.star", json!({"cx": 100, "cy": 100, "radius1": 30, "radius2": 15, "points": 5})).unwrap();
    show_on_shape_creation(&mut app, &ctx);
    app.ui.screen_mode = 0;
    show_on_shape_creation(&mut app, &ctx);
    assert!(!visible(&app), "Presentation Mode");

    // A floating Transform panel in front stays showing (Window › Transform would close it).
    let mut app = app_without_transform_panel();
    set_pref(&mut app, "showOnShapeCreation", true);
    app.run("window.panel.float", json!({"panel": "transform"})).unwrap();
    assert!(visible(&app));
    app.run("shape.line", json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50})).unwrap();
    show_on_shape_creation(&mut app, &ctx);
    assert!(visible(&app), "a floating panel");
}

/// The app's frame shows the Transform panel after a shape is drawn, with Show on Shape Creation
/// on, and leaves it closed with it off.
#[test]
fn a_frame_after_a_shape_shows_the_transform_panel() {
    let ctx = crate::testing::ui_context();
    let rect = json!({"x": 10, "y": 10, "width": 40, "height": 30});
    for on in [false, true] {
        let mut app = app_without_transform_panel();
        set_pref(&mut app, "showOnShapeCreation", on);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        assert!(!crate::panel_docking::visible(&app, "transform"));
        app.run("shape.rectangle", rect.clone()).unwrap();
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        assert_eq!(crate::panel_docking::visible(&app, "transform"), on, "on: {on}");
    }
}

/// The selected live star's point count and ratio.
fn star_points(app: &VectorcraftApp) -> (u32, f64) {
    let l = first_selected(app).unwrap().live_shape().cloned();
    match l {
        Some(l @ LiveShape::Star { points, .. }) => (points, l.star_ratio().unwrap()),
        k => panic!("{k:?}"),
    }
}

/// Star Properties' Points field sets a live star's point count past the slider's 20, and its Ratio field sets the
/// inner radius against the outer one, each in one undo step.
#[test]
fn star_points_and_ratio_fields_edit_a_live_star() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    app.run("shape.star", json!({"cx": 150, "cy": 150, "radius1": 50, "radius2": 25, "points": 5})).unwrap();
    let mut p = Panel::new(app, show);
    assert_eq!(p.value_role("Points", Role::SLIDER).as_deref(), Some("5"));
    let depth = undo_depth(&p.app());
    p.type_into("Points", "12");
    assert_eq!(star_points(&p.app()).0, 12);
    assert_eq!(undo_depth(&p.app()), depth + 1);
    p.type_into("Ratio", "0.3");
    let (points, ratio) = star_points(&p.app());
    assert_eq!(points, 12);
    assert!((ratio - 0.3).abs() < 1e-9, "{ratio}");
    assert_eq!(undo_depth(&p.app()), depth + 2);
}

/// The angle of object `id`'s box, with `id` selected on its own.
fn angle_of(app: &mut VectorcraftApp, id: u64) -> f64 {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.selection_box().unwrap().angle
}

/// Checks that `count` ruler guides are selected in `app`'s document, each at `expected` degrees.
fn assert_selected_guide_slants(app: &VectorcraftApp, count: usize, expected: f64, case: &str) {
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.guides.len(), count, "{case}: the ruler guides stay selected");
    for id in &st.selection.guides {
        let slant = st.doc.ruler_guide(*id).and_then(|guide| guide.slant());
        assert!(slant.is_some_and(|angle| (angle - expected).abs() < 1e-9), "{case}: expected a guide slant of {expected}°, got {slant:?}");
    }
}

/// Types a Rotate value in two parts and checks the guide's angle during the preview and after Enter.
/// Undo restores the vertical guide and the square's original angle.
fn finish_rotate_preview_with_ruler_guide(name: &str, draw: fn(&mut VectorcraftApp, &mut Ui), key_guide: bool) {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, a) = turned_square_and_guide();
    if key_guide {
        app.run("select.key", json!({"guide": 0})).unwrap();
    }
    let mut p = Panel::new(app, draw);
    let depth = undo_depth(&p.app());
    let original_guides = p.app().session.active().unwrap().doc.ruler_guides();
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    p.frame();
    {
        let app = p.app();
        assert_selected_guide_slants(&app, 1, -80.0, name);
        let selection = &app.session.active().unwrap().selection;
        assert_eq!(selection.objects, [vectorcraft_doc::NodeId(a)]);
        assert_eq!(selection.key_guide, if key_guide { original_guides[0].id } else { None });
        assert!(app.session.in_interaction(), "{name}: the preview keeps the gesture running");
        assert_eq!(undo_depth(&app), depth, "{name}: the preview records no undo step");
    }
    p.type_text(".5");
    p.key(Key::Enter, Modifiers::NONE);
    assert!(!p.app().session.in_interaction(), "{name}: Enter ends the gesture");
    assert_eq!(undo_depth(&p.app()), depth + 1, "{name}: the whole edit records one undo step");
    assert_selected_guide_slants(&p.app(), 1, -79.5, name);
    let angle = p.app().session.transform_box(&[vectorcraft_doc::NodeId(a)]).unwrap().angle;
    assert!((angle - 30.5).abs() < 1e-9, "{name}: the square turns to 30.5°, the finished value: {angle}");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc.ruler_guides(), original_guides, "{name}: Undo restores the vertical ruler guide");
    let angle = angle_of(&mut p.app(), a);
    assert!((angle - 20.0).abs() < 1e-9, "{name}: Undo puts the square back at 20°: {angle}");
}

/// A typed Rotate value previews on a turned square and a selected vertical ruler guide without recording an undo step.
/// The guide stays selected at its previewed angle. Enter applies the finished value in one undo step, and Undo
/// restores the vertical guide.
#[test]
fn a_rotate_preview_on_a_turned_square_and_ruler_guide_keeps_its_gesture() {
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        finish_rotate_preview_with_ruler_guide(name, draw, false);
    }
}

/// The Rotate preview keeps the angled ruler guide selected as the key object for Align and records no undo step.
/// Enter applies the finished value in one undo step, and Undo restores the vertical guide.
#[test]
fn a_rotate_preview_on_a_key_ruler_guide_keeps_its_gesture() {
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        finish_rotate_preview_with_ruler_guide(name, draw, true);
    }
}

/// Changing the selection during a Rotate preview keeps the previewed rotation as one undo step and ends the gesture.
/// Typing the rest of the value leaves the rotation unchanged, and Undo restores the vertical ruler guides.
#[test]
fn a_selection_change_during_a_rotate_preview_ends_its_gesture() {
    use craft::automation::{ControlRequest, Reply};
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for case in ["b", "a and b", "b and the previewed guide", "a and an existing guide path", "a and one of two guides", "another ruler guide"] {
        let (mut app, a) = turned_square_and_guide();
        let b = app.run("shape.rectangle", json!({"x": 100, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        let existing_path = if case == "a and an existing guide path" {
            app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
            app.run("guide.select", json!({"indexes": [1]})).unwrap();
            // At another angle than the 30° typed below: the guide path's box turns with it, and a selection whose box
            // measured the typed angle would show no change.
            app.run("object.rotate", json!({"angle": 45, "guideLines": false})).unwrap();
            Some(app.session.active().unwrap().selection.objects[0].0)
        } else {
            None
        };
        if matches!(case, "a and one of two guides" | "another ruler guide") {
            app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
        }
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let indexes = if case == "a and one of two guides" { vec![0, 1] } else { vec![0] };
        app.run("guide.select", json!({"indexes": indexes, "toggle": true})).unwrap();
        let mut p = panel(app);
        let depth = undo_depth(&p.app());
        let original_guides = p.app().session.active().unwrap().doc.ruler_guides();
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.frame();
        assert!(p.app().session.in_interaction(), "{case}: the typed value previews");
        assert_selected_guide_slants(&p.app(), indexes.len(), -80.0, case);
        assert_eq!(undo_depth(&p.app()), depth, "{case}: the preview records no undo step");
        let (command, params, objects, guides) = match case {
            "b" => ("select.set", json!({"ids": [b]}), vec![b], vec![]),
            "a and b" => ("select.set", json!({"ids": [a, b]}), vec![a, b], vec![]),
            "b and the previewed guide" => ("select.toggle", json!({"ids": [a, b]}), vec![b], vec![0]),
            "a and an existing guide path" => {
                let path = existing_path.unwrap();
                ("select.set", json!({"ids": [a, path]}), vec![a, path], vec![])
            }
            "a and one of two guides" => ("guide.select", json!({"indexes": [1], "toggle": true}), vec![a], vec![0]),
            "another ruler guide" => ("guide.select", json!({"indexes": [1], "toggle": true}), vec![a], vec![0, 1]),
            _ => panic!("unexpected selection case: {case}"),
        };
        let (req, _) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
        let Reply::Done(reply) = crate::control::handle(&mut p.app(), p.ctx(), &req) else { panic!("expected an immediate reply") };
        assert_eq!(reply["ok"], true, "{reply}");
        {
            let app = p.app();
            let selection = &app.session.active().unwrap().selection;
            assert_eq!(selection.objects.iter().map(|id| id.0).collect::<Vec<_>>(), objects, "{case}: automation selects the objects");
            let expected: Vec<_> = guides.into_iter().map(|index: usize| original_guides[index].id.unwrap()).collect();
            assert_eq!(selection.guides, expected, "{case}: automation selects the ruler guides");
        }
        p.frame();
        assert!(!p.app().session.in_interaction(), "{case}: selecting {case} ends the preview's gesture");
        let at_a = p.app().session.transform_box(&[vectorcraft_doc::NodeId(a)]).unwrap().angle;
        assert!((at_a - 30.0).abs() < 1e-6, "{case}: a keeps the 30° its preview gave after {case} was selected: {at_a}");
        p.type_text(".5");
        p.key(Key::Enter, Modifiers::NONE);
        let at_a = p.app().session.transform_box(&[vectorcraft_doc::NodeId(a)]).unwrap().angle;
        assert!((at_a - 30.0).abs() < 1e-6, "{case}: further typing keeps a at the previewed 30°: {at_a}");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{case}: only the preview records an undo step");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides(), original_guides, "{case}: Undo restores the vertical ruler guides");
    }
}

/// An automation edit on the same selection ends the Rotate field's gesture, so further typing keeps the edit.
#[test]
fn an_edit_during_a_rotate_preview_ends_its_gesture() {
    use craft::automation::{ControlRequest, Reply};
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (app, a) = turned_square_and_guide();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    assert!(p.app().session.in_interaction(), "the typed value previews");
    let selection = p.app().session.active().unwrap().selection.clone();
    let (req, _) = ControlRequest::new("engine.execute", json!({"command": "object.rotate", "params": {"angle": 15}}));
    let Reply::Done(reply) = crate::control::handle(&mut p.app(), p.ctx(), &req) else { panic!("expected an immediate reply") };
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(p.app().session.active().unwrap().selection, selection, "automation keeps the selection");
    let automated = p.app().session.transform_box(&[vectorcraft_doc::NodeId(a)]).unwrap().angle;
    assert!((automated - 45.0).abs() < 1e-6, "automation turns the previewed square by 15°: {automated}");
    p.frame();
    assert!(!p.app().session.in_interaction(), "the edit ends the preview's gesture");
    p.type_text(".5");
    p.key(Key::Enter, Modifiers::NONE);
    let angle = angle_of(&mut p.app(), a);
    assert!((angle - automated).abs() < 1e-6, "further typing keeps the automated rotation: {angle}");
}

#[test]
fn rotate_preview_cleanup_survives_rebasing_and_preserves_replacements() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for replace in [false, true] {
        let (app, _) = turned_square_and_guide();
        let mut p = panel(app);
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.frame();
        assert!(p.app().session.in_interaction());
        p.frame();
        assert!(p.app().session.in_interaction(), "an uninterrupted preview stays open");
        p.app().run("perspective.grid.show", json!({})).unwrap();
        if replace {
            p.app().session.commit_interaction().unwrap();
            p.app().session.begin_interaction("Replacement").unwrap();
        }
        p.frame();
        assert_eq!(p.app().session.in_interaction(), replace, "only the owned interaction ends");
        p.type_text(".5");
        p.key(Key::Escape, Modifiers::NONE);
        assert_eq!(p.app().session.in_interaction(), replace, "stale field cleanup preserves a replacement");
    }
}

#[test]
fn guide_position_fields_move_only_their_axis_aligned_targets() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::show] {
        let mut app = new_app();
        for (vertical, pos) in [(true, 100), (true, 130), (false, 80), (false, 60)] {
            app.run("guide.add", json!({"vertical": vertical, "pos": pos})).unwrap();
        }
        app.run("guide.select", json!({"indexes": [3]})).unwrap();
        app.run("object.rotate", json!({"angle": 30})).unwrap();
        app.run("guide.select", json!({"indexes": [0, 1, 2, 3]})).unwrap();
        let angled = app.session.active().unwrap().doc.ruler_guides()[3].clone();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        p.type_into("X", "120");
        p.type_into("Y", "90");
        let guides = p.app().session.active().unwrap().doc.ruler_guides();
        assert_eq!(guides[3], angled, "the angled guide stays in place");
        assert_eq!((guides[0].pos, guides[1].pos, guides[2].pos), (120.0, 150.0, 90.0));
        assert_eq!(undo_depth(&p.app()), depth + 2, "one undo step per field");
        p.type_into("X", "invalid");
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides(), guides, "invalid input moves no guide");
        p.key(egui::Key::Escape, egui::Modifiers::NONE);
        p.app().run("edit.undo", json!({})).unwrap();
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides()[0].pos, 100.0);
        p.app().run("guide.select", json!({"indexes": [3]})).unwrap();
        p.frame();
        assert!(!p.enabled("X") && !p.enabled("Y"), "an angled guide alone has no position field");
        p.app().run("guide.move", json!({"dx": 10})).unwrap();
        let moved = p.app().session.active().unwrap().doc.ruler_guides()[3].clone();
        assert!((moved.pos - angled.pos - angled.normal().x * 10.0).abs() < 1e-8, "general movement still moves angled guides");
        // A move refused for the second target also restores the first target.
        let mut app = new_app();
        for pos in [vectorcraft_doc::MAX_COORD - 100.0, vectorcraft_doc::MAX_COORD - 10.0] {
            app.run("guide.add", json!({"vertical": true, "pos": pos})).unwrap();
        }
        app.run("guide.select", json!({"indexes": [0, 1]})).unwrap();
        let before = app.session.active().unwrap().doc.ruler_guides();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        p.type_into("X", &(vectorcraft_doc::MAX_COORD - 80.0).to_string());
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides(), before, "a refused move changes no target");
        assert_eq!(undo_depth(&p.app()), depth, "a refused move adds no undo step");
    }
}
