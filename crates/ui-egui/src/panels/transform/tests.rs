use vectorcraft_doc::Unit;

use super::*;
use crate::panels::tests_units::{cancel_dialog, confirm_dialog, set_dialog_field};
use crate::tests::panel_harness::Panel;

fn panel(app: VectorcraftApp) -> Panel {
    Panel::new(app, show)
}

/// The Control bar's X, Y, W and H.
fn bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    object_bar_fields(app, ui);
}

/// A length in points as a length field reads it: its number and the unit painted after it.
fn pt(v: f64) -> String {
    Unit::Points.format(v)
}

/// A shown angle, in degrees.
fn degrees(p: &Panel, name: &str) -> Option<f64> {
    vectorcraft_doc::parse_number(&vectorcraft_doc::decimal_point(p.value(name)?.trim_end_matches('°').trim_end()))
}

/// The state of panel-menu row `id`, as the panel menus' states give it.
fn row_state(app: &VectorcraftApp, id: &str) -> Option<CommandState> {
    let mut states = CommandStates::new();
    crate::panels::panel_menu_states(app, &mut states);
    states.get(&CommandRef::new(id)).cloned()
}

/// The check of panel-menu row `id`.
fn checked(app: &VectorcraftApp, id: &str) -> Option<bool> {
    row_state(app, id)?.is_checked()
}

/// Whether panel-menu row `id` is on.
fn enabled(app: &VectorcraftApp, id: &str) -> bool {
    row_state(app, id).is_some_and(|s| s.is_enabled())
}

fn blank(v: Option<String>) -> bool {
    v.is_none_or(|s| s.is_empty())
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

#[test]
fn use_preview_bounds_shows_the_visual_size_and_checks_the_align_flyout() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    app.run("stroke.set", json!({"weight": 10})).unwrap();
    let mut p = panel(app);
    assert_eq!(p.value("Width"), Some(pt(100.0)));
    assert_ne!(checked(&p.app(), "ui.align.usePreviewBounds"), Some(true));
    p.app().run("ui.align.usePreviewBounds", json!({})).unwrap();
    p.frame();
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(110.0)), Some(pt(60.0))));
    assert_eq!(checked(&p.app(), "ui.align.usePreviewBounds"), Some(true));
}

/// Measure Type by Glyph Bounds is checked while `typeGlyphBounds` is on, and the bounding box of
/// selected point type then measures its glyphs without a change to the document.
#[test]
fn measure_type_by_glyph_bounds_is_checked_and_resizes_the_box() {
    let mut app = new_app();
    app.run("text.create", json!({"x": 20, "y": 200, "size": 100, "text": "Hg"})).unwrap();
    assert_ne!(checked(&app, "ui.transform.typeGlyphBounds"), Some(true));
    let em = app.selection_box().unwrap().rect;
    let revision = app.session.active().unwrap().revision;
    set_pref(&mut app, "typeGlyphBounds", true);
    assert!(app.session.prefs.type_glyph_bounds);
    assert_eq!(checked(&app, "ui.transform.typeGlyphBounds"), Some(true));
    assert_eq!(app.session.active().unwrap().revision, revision);
    let glyphs = app.selection_box().unwrap().rect;
    assert!(glyphs.height() < em.height() - 10.0, "{glyphs:?} inside {em:?}");
    set_pref(&mut app, "typeGlyphBounds", false);
    assert_eq!(app.selection_box().unwrap().rect, em);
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
    // The angle stays, and W/H are the rectangle's own sides.
    let bx = p.app().selection_box().unwrap();
    assert!((degrees(&p, "Rotate").unwrap() - bx.angle).abs() < 0.05);
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(bx.rect.width())), Some(pt(bx.rect.height()))));
    p.app().run("object.resetBoundingBox", json!({})).unwrap();
    p.frame();
    assert_eq!(degrees(&p, "Rotate"), Some(0.0));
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
/// Radius is linked, blank when the corners' kinds differ, and one per corner when it is unlinked.
#[test]
fn a_rectangle_shows_linked_and_unlinked_corner_types() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap();
    set_pref(&mut app, "singleCornerRadius", true);
    let mut p = panel(app);
    assert!(p.shows("Corner") && !p.shows("Top Left Corner"));
    assert_eq!(p.value("Corner").map(|s| s.is_empty()), Some(false), "one kind: the menu reads it");
    // Kinds that differ leave the linked menu blank.
    p.app().run("object.setLiveShape", json!({"kind": "chamfer", "corners": [2]})).unwrap();
    p.frame();
    assert!(p.shows("Corner") && blank(p.value("Corner")));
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
    use egui::{Key, Modifiers};
    use vectorcraft_doc::{LiveCorners, NodeId};
    use vectorcraft_geom::shapes::CornerKind;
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

/// An app with a live rectangle selected whose Corner Radius is linked.
fn linked_rectangle_app() -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap();
    set_pref(&mut app, "singleCornerRadius", true);
    app
}

/// An app with the Direct Selection tool chosen and corner 2 of a star selected.
fn star_corner_app() -> VectorcraftApp {
    let mut app = new_app();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    app
}

/// A Corner select in a column of number fields is one number cell wide, as the Corner Radius field of its column
/// is: a live rectangle's linked Corner and a live polygon's Corner, in the Transform panel and the Properties panel's
/// Transform section, and the Corner of a path's Direct-Selected corners in the Properties panel. Each still opens,
/// and Enter sets the kind highlighted in its list on the corner it reads.
#[test]
fn corner_selects_are_as_wide_as_the_corner_radius_field() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::LiveCorners;
    use vectorcraft_geom::shapes::CornerKind;
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    /// A case's name, the app it starts from, the panel it draws and the corner whose kind it reads.
    type Case = (&'static str, fn() -> VectorcraftApp, Draw, usize);
    let transform = show as Draw;
    let properties = crate::panels::properties::transform_section as Draw;
    let cases: [Case; 5] = [
        ("Transform panel, linked rectangle", linked_rectangle_app, transform, 0),
        ("Properties panel, linked rectangle", linked_rectangle_app, properties, 0),
        ("Transform panel, polygon", || polygon_app(6), transform, 0),
        ("Properties panel, polygon", || polygon_app(6), properties, 0),
        ("Properties panel, Direct-Selected corner", star_corner_app, crate::panels::properties::show, 2),
    ];
    for (case, app, draw, corner) in cases {
        let mut p = Panel::new(app(), draw);
        let select = p.rect_role("Corner", Role::COMBO_BOX);
        let field = p.rect_role("Corner Radius", Role::SPIN_BUTTON);
        assert!(
            (select.width() - field.width()).abs() < 0.5,
            "{case}: the Corner select is {} wide, the Corner Radius field {}",
            select.width(),
            field.width()
        );
        let kind = |p: &Panel| LiveCorners::of(&first_selected(&p.app()).unwrap()).unwrap().kind(corner);
        assert_eq!(kind(&p), CornerKind::ALL[0], "{case}");
        let undo = undo_depth(&p.app());
        p.click_role("Corner", Role::COMBO_BOX);
        p.key(Key::ArrowDown, Modifiers::NONE);
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(kind(&p), CornerKind::ALL[1], "{case}: Enter sets the highlighted kind");
        assert_eq!(undo_depth(&p.app()), undo + 1, "{case}: the kind is one undo step");
    }
}

/// A corner kind set with no live rectangle selected leaves the selected polygon, the document and
/// its undo history as they are.
#[test]
fn a_rectangle_corner_kind_without_a_selected_rectangle_changes_nothing() {
    use vectorcraft_geom::shapes::CornerKind::Chamfer;
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.polygon", json!({"cx": 150, "cy": 150, "radius": 40, "sides": 6})).unwrap();
    let st = app.session.active().unwrap();
    let (before, steps) = (st.doc.clone(), st.history.undo.len());
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, None);
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, Some(2));
    let st = app.session.active().unwrap();
    assert!(st.doc == before, "the document changed");
    assert_eq!(st.history.undo.len(), steps);
}

/// A corner kind picked while a Shape Builder merge is computed on another thread applies the
/// merge first, and sets the kind on the live rectangles selected after it.
#[test]
fn a_rectangle_corner_kind_applies_a_merge_on_another_thread_first() {
    use vectorcraft_geom::shapes::CornerKind::Chamfer;
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let view = app.view_info();
    let at = |kind| PointerEvent {
        kind,
        pos: vectorcraft_geom::Point::new(15.0, 10.0),
        mods: Mods::default(),
        pressure: 1.0,
        backquote: false,
        pen: None,
    };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
    assert!(app.session.tool_editing());
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, None);
    assert!(!app.session.tool_editing());
    let st = app.session.active().unwrap();
    let labels: Vec<_> = st.history.undo.iter().rev().take(2).map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["Live Shape", "Shape Builder"]);
    let kinds: Vec<_> = st
        .selection
        .objects
        .iter()
        .filter_map(|id| match &st.doc.node(*id)?.kind {
            NodeKind::Path { live: Some(l), .. } => match &**l {
                LiveShape::Rectangle { kinds, .. } => Some(*kinds),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(!kinds.is_empty() && kinds.iter().all(|k| *k == [Chamfer; 4]), "{kinds:?}");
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
        let key = p.app().canvas.shape_angle;
        assert!(key.is_some(), "{shape}: the angle is kept");
        p.frame();
        assert_eq!(p.app().canvas.shape_angle, key, "{shape}: not measured again");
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

/// #1597: with only ruler guides selected the panel shows their X or Y, and nothing of the art.
#[test]
fn selected_guides_show_their_position() {
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(selected_guides(&app), Some((Some(120.0), None)));
    let mut p = panel(app);
    assert_eq!(p.value("X"), Some(pt(120.0)));
    assert!(p.enabled("X") && !p.enabled("Y"));
    p.app().run("guide.select", json!({"indexes": [0, 1]})).unwrap();
    p.frame();
    assert_eq!((p.value("X"), p.value("Y")), (Some(pt(120.0)), Some(pt(45.0))));
    // The field's edit: the vertical guide moves, the horizontal one stays.
    p.app().run("guide.move", json!({"dx": 30})).unwrap();
    assert_eq!(selected_guides(&p.app()), Some((Some(150.0), Some(45.0))));
    // Art selected with them: the art's box, as before.
    p.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap();
    assert_eq!(selected_guides(&p.app()), None);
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

/// A rectangle filled with a pattern, selected, in a new document.
fn pattern_app() -> (VectorcraftApp, u64) {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 40, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

/// The matrix coefficients of the tiles of the pattern fill of node `id`.
fn tiles(app: &VectorcraftApp, id: u64) -> [f64; 6] {
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let vectorcraft_color::Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("a pattern fill") };
    xf.as_coeffs()
}

const PATTERN_MODES: [&str; 3] = ["ui.transform.objectOnly", "ui.transform.patternOnly", "ui.transform.both"];

/// The Transform Object Only, Transform Pattern Only and Transform Both commands, one checked: a new
/// X typed in the panel (or the Control bar) moves the pattern-filled rectangle and leaves its
/// tiles, moves its tiles alone, or moves both. Until one is chosen the panels do as General ›
/// Transform Pattern Tiles says; a choice overrides it, and resetting the preferences returns to it.
#[test]
fn the_menu_chooses_whether_the_object_its_pattern_or_both_transform() {
    let checked_modes = |app: &VectorcraftApp| -> Vec<usize> { (0..3).filter(|i| checked(app, PATTERN_MODES[*i]) == Some(true)).collect() };
    let modes = ["object", "pattern", "both"];
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), bar] {
        for general in [false, true] {
            for pick in [None, Some(0), Some(1), Some(2)] {
                let case = format!("General › Transform Pattern Tiles {general}, menu choice {pick:?}");
                let (mut app, id) = pattern_app();
                app.run("prefs.set", json!({"key": "transformPatternTiles", "value": general})).unwrap();
                let following = if general { 2 } else { 0 };
                assert_eq!(checked_modes(&app), [following], "{case}: before a choice");
                if let Some(item) = pick {
                    app.run(PATTERN_MODES[item], json!({})).unwrap();
                }
                let item = pick.unwrap_or(following);
                assert_eq!(app.session.prefs.transform_panel_patterns, pick.map_or("default", |i| modes[i]), "{case}");
                assert_eq!(checked_modes(&app), [item], "{case}");
                // The centre reference point: X 150 becomes 170.
                let mut p = Panel::new(app, draw);
                p.type_into("X position", "170");
                let mut guard = p.app();
                let app = &mut *guard;
                let x0 = app.selection_box().unwrap().rect.x0;
                assert_eq!(x0, if item == 1 { 100.0 } else { 120.0 }, "{case}: the object");
                assert_eq!(tiles(app, id), [1.0, 0.0, 0.0, 1.0, if item == 0 { 0.0 } else { 20.0 }, 0.0], "{case}: the tiles");
                // Reset (the General category): the choice follows General › Transform Pattern Tiles again.
                app.run("prefs.reset", json!({"category": "General"})).unwrap();
                assert_eq!(app.session.prefs.transform_panel_patterns, "default", "{case}: reset");
                let following = if app.session.prefs.transform_pattern_tiles { 2 } else { 0 };
                assert_eq!(checked_modes(app), [following], "{case}: reset");
            }
        }
    }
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

/// Use Registration Point for Symbol: with one symbol instance selected, the panel and the Control
/// bar show and set X and Y at its symbol's registration point (here the top-left one) instead of
/// the reference point (the center).
#[test]
fn use_registration_point_for_symbol_measures_an_instance_from_its_registration_point() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), bar] {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut p = Panel::new(app, draw);
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(140.0)), Some(pt(70.0))), "the centre");
        assert_ne!(checked(&p.app(), "ui.transform.registrationPoint"), Some(true));
        p.app().run("ui.transform.registrationPoint", json!({})).unwrap();
        assert!(p.app().session.prefs.use_registration_point_for_symbol);
        assert_eq!(checked(&p.app(), "ui.transform.registrationPoint"), Some(true));
        p.frame();
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(100.0)), Some(pt(50.0))), "the top-left");
        p.type_into("X position", "30");
        assert_eq!(p.app().selection_box().unwrap().rect, Rect::new(30.0, 50.0, 110.0, 90.0));
        // Any other selection: the reference point.
        p.app().run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        p.frame();
        assert_eq!(p.value("X position"), Some(pt(210.0)), "the centre");
    }
}

/// The Control bar's X, Y, W and H use the reference point the Transform panel's locator chose:
/// X and Y show that point of the selection's box and a new X or Y moves it there, a new W or H
/// keeps it in place, and choosing another point changes what the fields show without editing the
/// art. Each field edit is one undo step.
#[test]
fn the_control_bar_fields_use_the_shared_reference_point() {
    // The reference point (top-left, center, bottom-right): X/Y shown for the rectangle at
    // (10, 20), 100 × 50; the box after X becomes `new_x`, and after W becomes 200 and H 100.
    let cases = [
        (0usize, (10.0, 20.0), "30", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(30.0, 20.0, 230.0, 120.0)),
        (4, (60.0, 45.0), "80", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(-20.0, -5.0, 180.0, 95.0)),
        (8, (110.0, 70.0), "130", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(-70.0, -30.0, 130.0, 70.0)),
    ];
    let revision = |p: &Panel| p.app().session.active().unwrap().revision;
    let steps = |p: &Panel| p.app().session.active().unwrap().history.undo.len();
    for (refi, (x, y), new_x, moved, sized) in cases {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 100, "height": 50})).unwrap();
        app.ui.transform_panel.reference_point = refi;
        let mut p = Panel::new(app, bar);
        // The Control bar spans the window.
        p.room(egui::vec2(1600.0, 200.0));
        let (before, undo) = (revision(&p), steps(&p));
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(x)), Some(pt(y))), "reference {refi}");
        assert_eq!(revision(&p), before, "reference {refi}: choosing the point leaves the art");
        p.type_into("X position", new_x);
        assert_eq!(p.app().selection_box().unwrap().rect, moved, "reference {refi}: X");
        // A typed value previews as it is typed (contract: a plain number applies as typed); the edit is one step.
        assert_eq!(steps(&p), undo + 1, "reference {refi}: one undo step");
        p.type_into("Width", "200");
        p.type_into("Height", "100");
        assert_eq!(p.app().selection_box().unwrap().rect, sized, "reference {refi}: W and H");
        p.app().run("edit.undo", json!({})).unwrap();
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(p.app().selection_box().unwrap().rect, moved, "reference {refi}: undo");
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
        NodeKind::SymbolInstance { xf, .. } => *xf * vectorcraft_geom::Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF),
        k => panic!("not an instance: {k:?}"),
    };
    let near = |a: vectorcraft_geom::Point, b: vectorcraft_geom::Point| (a - b).hypot() < 1e-6;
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
        let q = vectorcraft_geom::Point::new(q.x - 40.0, q.y);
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

#[test]
fn artboard_fields_keep_the_reference_point() {
    let r = Rect::new(0.0, 0.0, 300.0, 200.0);
    // Centre: a new X centres it there, a new W grows it both ways.
    assert_eq!(artboard_rect(r, 4, Some(200.0), None, None, None, false), Rect::new(50.0, 0.0, 350.0, 200.0));
    assert_eq!(artboard_rect(r, 4, None, None, Some(400.0), None, false), Rect::new(-50.0, 0.0, 350.0, 200.0));
    // Top-left: a new W keeps the left edge; linked, H follows.
    assert_eq!(artboard_rect(r, 0, None, None, Some(600.0), None, true), Rect::new(0.0, 0.0, 600.0, 400.0));
    // Bottom-right: a new Y puts the bottom edge there.
    assert_eq!(artboard_rect(r, 8, None, Some(500.0), None, None, false), Rect::new(0.0, 300.0, 300.0, 500.0));
}

/// A 100 × 60 rectangle at (100, 40), selected, in a new app.
fn shear_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 40, "width": 100, "height": 60})).unwrap();
    app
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
    for typed in ["90", "-90", "270", "-270", "360", "400", "-400"] {
        let (before, revision) = (shear_app().selection_box().unwrap(), 0);
        let _ = revision;
        let mut p = panel(shear_app());
        let (rev, undo) = {
            let app = p.app();
            (app.session.active().unwrap().revision, app.session.doc().unwrap().history.undo.len())
        };
        p.type_into("Shear", typed);
        let mut app = p.app();
        assert!(!app.ui.status.is_empty(), "{typed}: an error shows");
        assert_eq!(app.selection_box().unwrap(), before, "{typed}: nothing moved");
        assert_eq!(app.session.active().unwrap().revision, rev, "{typed}: unchanged");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{typed}: no undo step");
    }
}

/// The Align to Pixel Grid checkbox turns the selected paths' pixel-aligned property on, shows a
/// dash when they differ (a click then turns it on for both), turns it off when it is on for all,
/// and is unavailable with type selected.
#[test]
fn align_to_pixel_grid_shows_and_sets_the_property() {
    const BOX: &str = "Align to Pixel Grid";
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 60.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let aligned = |app: &VectorcraftApp, id: u64| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().extras().pixel_aligned;
    let mut p = panel(app);
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| (s.0, s.1)), Some((Some(false), true)));
    assert!(p.enabled(BOX));
    p.click(BOX);
    {
        let app = p.app();
        assert!(aligned(&app, a) && aligned(&app, b));
    }
    let x0 = p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().x0;
    // The default 1 pt stroke is odd and centered: the edges go to half points.
    assert_eq!(x0, 10.5);
    p.app().run("object.setPixelAligned", json!({"ids": [b], "on": false})).unwrap();
    p.frame();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.0), Some(None));
    p.click(BOX);
    {
        let app = p.app();
        assert!(aligned(&app, a) && aligned(&app, b));
    }
    p.click(BOX);
    {
        let app = p.app();
        assert!(!aligned(&app, a) && !aligned(&app, b));
    }
    let t = p.app().run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    p.app().run("select.set", json!({"ids": [a, t]})).unwrap();
    p.frame();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(false));
    assert!(!p.enabled(BOX));
    // A path inside a compound path snaps with the compound path, so it cannot be aligned alone.
    p.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    let c = p.app().run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(true));
    let member = p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).unwrap().children().unwrap()[0].id.0;
    p.app().run("select.set", json!({"ids": [member]})).unwrap();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(false));
}

/// The Align to Pixel Grid state measured from scratch in one pass over the selection, with the ids
/// a click sends: what [`pixel_aligned_shown`] and [`pixel_aligned_ids`] are compared with.
fn full_pixel_aligned_state(app: &VectorcraftApp) -> Option<(Option<bool>, bool, Vec<u64>)> {
    let st = app.session.active()?;
    let nodes: Vec<&Node> = st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).collect();
    let first = nodes.first()?.extras().pixel_aligned;
    let value = nodes.iter().all(|n| n.extras().pixel_aligned == first).then_some(first);
    let in_compound = |n: &Node| st.doc.parent_of(n.id).and_then(|p| st.doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
    let alignable = nodes.iter().all(|n| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) && !in_compound(n));
    Some((value, alignable, nodes.iter().map(|n| n.id.0).collect()))
}

/// The Align to Pixel Grid state the panel shows, and the ids a click sends, equal a full measure
/// of the selection: with no document, nothing selected, mixed values, a guide, a compound path,
/// a path inside a compound path and a selection that holds both.
#[test]
fn align_to_pixel_grid_kept_state_equals_a_full_measure() {
    fn same(app: &mut VectorcraftApp, why: &str) -> Option<PixelAligned> {
        let full = full_pixel_aligned_state(app);
        let shown = pixel_aligned_shown(app);
        assert_eq!(shown, full.as_ref().map(|f| (f.0, f.1)), "{why}");
        assert_eq!(pixel_aligned_ids(app), full.map_or(vec![], |f| f.2), "{why}");
        shown
    }
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    assert_eq!(same(&mut app, "no document"), None);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    assert_eq!(same(&mut app, "nothing selected"), None);
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b, g) = (rect(&mut app, 10.0), rect(&mut app, 60.0), rect(&mut app, 110.0));
    app.run("object.setPixelAligned", json!({"ids": [a], "on": true})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(same(&mut app, "mixed"), Some((None, true)));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(same(&mut app, "on"), Some((Some(true), true)));
    app.run("select.set", json!({"ids": [g]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [g, b]})).unwrap();
    assert_eq!(same(&mut app, "a guide"), Some((Some(false), false)));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let c = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(same(&mut app, "a compound path").map(|s| s.1), Some(true));
    let member = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).unwrap().children().unwrap()[0].id.0;
    app.run("select.set", json!({"ids": [member]})).unwrap();
    assert_eq!(same(&mut app, "a path inside a compound path").map(|s| s.1), Some(false));
    app.run("select.set", json!({"ids": [c, member]})).unwrap();
    assert_eq!(same(&mut app, "a compound path and its member").map(|s| s.1), Some(false));
    app.run("select.none", json!({})).unwrap();
    assert_eq!(same(&mut app, "deselected"), None);
}

/// A frame of the panel measures the Align to Pixel Grid state once and keeps it for the document's
/// revision: later frames read it. An edit, Undo, Redo, a new selection, another document and a
/// document read back from its file measure it again.
#[test]
fn align_to_pixel_grid_state_is_measured_once_per_revision() {
    const PLANTED: Option<PixelAligned> = Some((None, false));
    fn key(app: &VectorcraftApp) -> (u64, u64) {
        app.session.active().map(|st| (st.uid, st.revision)).unwrap()
    }
    fn measured_again(app: &mut VectorcraftApp, why: &str, change: impl FnOnce(&mut VectorcraftApp)) {
        app.canvas.pixel_aligned = Some((key(app), PLANTED));
        change(app);
        let shown = pixel_aligned_shown(app);
        assert_ne!(shown, PLANTED, "{why}");
        assert_eq!(shown, pixel_aligned_state(app), "{why}");
    }
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 60, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let saved = (*app.session.active().unwrap().doc).clone();
    let mut p = panel(app);
    p.frame();
    let k = key(&p.app());
    assert_eq!(p.app().canvas.pixel_aligned, Some((k, Some((Some(false), true)))));
    // A wrong answer planted for this revision shows: the state is not measured again.
    p.app().canvas.pixel_aligned = Some((k, PLANTED));
    assert_eq!(pixel_aligned_shown(&mut p.app()), PLANTED);
    p.frame();
    assert_eq!(p.app().canvas.pixel_aligned, Some((k, PLANTED)));
    measured_again(&mut p.app(), "an edit", |app| {
        app.run("object.setPixelAligned", json!({"ids": [a], "on": true})).unwrap();
    });
    measured_again(&mut p.app(), "Undo", |app| {
        app.run("edit.undo", json!({})).unwrap();
    });
    measured_again(&mut p.app(), "Redo", |app| {
        app.run("edit.redo", json!({})).unwrap();
    });
    measured_again(&mut p.app(), "a new selection", |app| {
        app.run("select.set", json!({"ids": [a]})).unwrap();
    });
    measured_again(&mut p.app(), "a new document", |app| {
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 10})).unwrap();
    });
    measured_again(&mut p.app(), "back to the first document", |app| {
        app.session.set_active(0);
    });
    assert_eq!(pixel_aligned_shown(&mut p.app()), Some((Some(true), true)));
    measured_again(&mut p.app(), "the document read back", |app| {
        assert!(app.session.replace_document(0, saved));
    });
}

/// Align New Objects to Pixel Grid shows and toggles the active document's setting, follows a
/// switch to another document, and is unavailable with no document open.
#[test]
fn align_new_objects_menu_item_toggles_the_active_document() {
    const ID: &str = "ui.transform.alignNewObjects";
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    assert!(!enabled(&app, ID), "no document");
    // The command refuses with no document; the refusal is what is checked next.
    let _ = app.run(ID, json!({}));
    assert!(app.session.active().is_none());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("file.new", json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(enabled(&app, ID));
    let on = |app: &VectorcraftApp, i: usize| app.session.documents()[i].doc.setup.align_new_objects_to_pixel_grid;
    assert_eq!((on(&app, 0), on(&app, 1)), (false, true));
    assert_eq!(checked(&app, ID), Some(true), "the Web document");
    app.session.set_active(0);
    assert_ne!(checked(&app, ID), Some(true), "the Letter-sized document");
    app.run(ID, json!({})).unwrap();
    assert_eq!((on(&app, 0), on(&app, 1)), (true, true));
    assert_eq!(checked(&app, ID), Some(true));
    let r = app.run("shape.rectangle", json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    assert!(app.session.active().unwrap().doc.node(id).unwrap().extras().pixel_aligned);
    app.session.set_active(1);
    app.run(ID, json!({})).unwrap();
    assert_eq!((on(&app, 0), on(&app, 1)), (true, false));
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

/// The selected live polygon's side count.
fn polygon_sides(app: &VectorcraftApp) -> u32 {
    match &first_selected(app).unwrap().kind {
        NodeKind::Path { live: Some(l), .. } => match **l {
            LiveShape::Polygon { sides, .. } => sides,
            ref k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    }
}

/// An app with a live polygon of `sides` sides selected.
fn polygon_app(sides: u32) -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.polygon", json!({"cx": 150, "cy": 150, "radius": 50, "sides": 6})).unwrap();
    if sides != 6 {
        app.run("object.setLiveShape", json!({ "sides": sides })).unwrap();
    }
    app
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

fn undo_depth(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// Polygon Properties' Sides row has a slider after its field, in the Transform panel and the Properties panel's
/// Transform section; screen readers read the side count from it.
#[test]
fn polygon_sides_slider_is_shared_by_transform_and_properties() {
    use craft::ui::contract::Role;
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::transform_section] {
        let p = Panel::new(polygon_app(6), draw);
        assert_eq!(p.value_role("Sides", Role::SLIDER).as_deref(), Some("6"));
        assert!(p.rect_role("Sides", Role::SLIDER).left() >= p.rect_role("Sides", Role::SPIN_BUTTON).right(), "the slider follows the field");
    }
}

/// A count past the slider's 20 stays as it is while the panel is drawn, and the field and screen readers show it.
/// A click on the rail then sets a count from 3 to 20 in one undo step, and an arrow key steps it by one in one
/// undo step.
#[test]
fn polygon_sides_above_slider_range_remain_editable() {
    use craft::ui::contract::Role;
    let mut p = Panel::new(polygon_app(50), show);
    let depth = undo_depth(&p.app());
    let revision = p.app().session.active().unwrap().revision;
    p.frame();
    assert_eq!(polygon_sides(&p.app()), 50);
    assert_eq!(p.app().session.active().unwrap().revision, revision, "drawing the slider leaves the document as it is");
    assert_eq!(p.value_role("Sides", Role::SLIDER).as_deref(), Some("50"));
    assert_eq!(p.value_role("Sides", Role::SPIN_BUTTON).as_deref(), Some("50"));
    p.click_role("Sides", Role::SLIDER);
    let clicked = polygon_sides(&p.app());
    assert!((3..=20).contains(&clicked), "{clicked}");
    assert_eq!(undo_depth(&p.app()), depth + 1, "a click on the rail is one undo step");
    p.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(polygon_sides(&p.app()), clicked + 1);
    assert_eq!(undo_depth(&p.app()), depth + 2, "a key step is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_sides(&p.app()), clicked);
}

/// A drag on the Sides slider previews the side count and its release records one undo step, which Undo takes
/// back. Escape during a drag puts the polygon back, and its release then records nothing.
#[test]
fn polygon_sides_slider_drag_is_one_undo_step() {
    use craft::ui::contract::Role;
    let mut p = Panel::new(polygon_app(6), show);
    let depth = undo_depth(&p.app());
    p.drag_hold_role("Sides", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(p.app().session.in_interaction(), "the drag is in progress");
    let dragged = polygon_sides(&p.app());
    assert!(dragged > 6, "the drag previews the count: {dragged}");
    assert_eq!(undo_depth(&p.app()), depth);
    p.release();
    assert!(!p.app().session.in_interaction(), "the release ends the drag");
    assert_eq!(polygon_sides(&p.app()), dragged);
    assert_eq!(undo_depth(&p.app()), depth + 1, "the whole drag is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_sides(&p.app()), 6);
    p.drag_hold_role("Sides", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(polygon_sides(&p.app()) > 6);
    p.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!p.app().session.in_interaction(), "Escape ends the drag");
    assert_eq!(polygon_sides(&p.app()), 6, "Escape puts the count back");
    p.release();
    assert_eq!(polygon_sides(&p.app()), 6);
    assert_eq!(undo_depth(&p.app()), depth, "a canceled drag records no undo step");
}

/// The selected live polygon's corner kind and fill.
fn polygon_corner_and_fill(app: &VectorcraftApp) -> (Option<vectorcraft_geom::shapes::CornerKind>, String) {
    let n = first_selected(app).unwrap();
    (crate::panels::corner_style(app, &n).1, format!("{:?}", n.appearance.fill()))
}

/// Escape in the polygon's open Corner list puts back the kind a highlighted row previewed and records no undo
/// step. A fill set through automation while the list is open stays after Escape, as its own undo step, which Undo
/// then takes back.
#[test]
fn escape_in_the_corner_list_keeps_an_edit_made_by_automation_meanwhile() {
    use craft::automation::{ControlRequest, Reply};
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let mut p = Panel::new(polygon_app(6), show);
    let (kind, fill) = polygon_corner_and_fill(&p.app());
    let depth = undo_depth(&p.app());

    p.click_role("Corner", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    assert_ne!(polygon_corner_and_fill(&p.app()).0, kind, "the highlighted row previews its kind");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, fill.clone()), "Escape puts the kind back");
    assert_eq!(undo_depth(&p.app()), depth, "Escape records no undo step");

    p.click_role("Corner", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    let (req, _) = ControlRequest::new("engine.execute", json!({"command": "paint.setFill", "params": {"color": "#ff0000"}}));
    let Reply::Done(reply) = crate::control::handle(&mut p.app(), p.ctx(), &req) else { panic!("expected an immediate reply") };
    assert_eq!(reply["ok"], true, "{reply}");
    let red = polygon_corner_and_fill(&p.app()).1;
    assert_ne!(red, fill, "automation sets the fill");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, red), "Escape puts the kind back and keeps the fill");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the fill is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, fill), "Undo takes back the fill");
}

/// Two 30 pt squares in a new document, `a` at (0, 0) and `b` at (`x`, `y`), with `a` selected.
fn two_squares(x: f64, y: f64) -> (VectorcraftApp, u64, u64) {
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": x, "y": y, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    (app, a, b)
}

/// Types `3+` into the field `name`, runs `switch` before the value is finished, then types `1` and presses Enter.
fn finish_after(p: &mut Panel, name: &str, switch: impl FnOnce(&mut VectorcraftApp)) {
    finish_typing_after(p, name, ["3+", "1"], switch);
}

/// Types a value in two parts, runs `between` and draws a frame between them, then presses Enter.
fn finish_typing_after(p: &mut Panel, name: &str, parts: [&str; 2], between: impl FnOnce(&mut VectorcraftApp)) {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    p.click_role(name, Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text(parts[0]);
    between(&mut p.app());
    p.frame();
    p.type_text(parts[1]);
    p.key(Key::Enter, Modifiers::NONE);
}

/// Clicks the field `name` again, types `1` and presses Enter. An X, Y, W or H field loses its focus with the value it
/// drops, so a new value is typed after a new click.
fn retype(p: &mut Panel, name: &str) {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    p.click_role(name, Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
}

/// The box of object `id`, selected on its own.
fn box_of(app: &mut VectorcraftApp, id: u64) -> OrientedBox {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.selection_box().unwrap()
}

#[test]
fn an_unfinished_rotate_value_does_not_reach_another_object() {
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        // Both squares are at 0°: the field shows the same angle for each.
        let (app, a, b) = two_squares(100.0, 0.0);
        let mut p = Panel::new(app, draw);
        finish_after(&mut p, "Rotate", |app| {
            app.run("select.set", json!({"ids": [b]})).unwrap();
        });
        let at_a = box_of(&mut p.app(), a).angle;
        let at_b = box_of(&mut p.app(), b).angle;
        assert!(at_a.abs() < 1e-9 && (at_b - 1.0).abs() < 1e-9, "{name}: a stays at 0°, b turns to 1°, not 3+1: {at_a} {at_b}");
        // With the selection unchanged, the value typed so far is kept.
        let (app, a, _) = two_squares(100.0, 0.0);
        let mut p = Panel::new(app, draw);
        finish_after(&mut p, "Rotate", |_| {});
        let at_a = box_of(&mut p.app(), a).angle;
        assert!((at_a - 4.0).abs() < 1e-9, "{name}: a turns to 3+1: {at_a}");
    }
}

#[test]
fn a_previewed_rotate_value_does_not_reach_another_object_at_the_same_angle() {
    // `b` already stands at 3°; `3` previews a turn of `a` to 3°, and `b` is selected before the value is finished.
    let (mut app, a, b) = two_squares(100.0, 0.0);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.rotate", json!({"angle": 3, "absolute": true})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    finish_typing_after(&mut p, "Rotate", ["3", "1"], |app| {
        assert!(app.session.in_interaction(), "the typed value previews");
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    assert!(!p.app().session.in_interaction(), "Enter ends the gesture");
    let at_a = box_of(&mut p.app(), a).angle;
    let at_b = box_of(&mut p.app(), b).angle;
    assert!((at_b - 1.0).abs() < 1e-9, "b turns to 1°, not 31°: a {at_a}, b {at_b}");
    assert!((at_a - 31.0).abs() > 1e-9, "a does not take 31°: {at_a}");
}

#[test]
fn a_previewed_shear_value_does_not_reach_another_object() {
    // `3` previews a shear of `a`; `b` is selected before the value is finished.
    let (app, a, b) = two_squares(100.0, 0.0);
    let mut p = panel(app);
    finish_typing_after(&mut p, "Shear", ["3", "1"], |app| {
        assert!(app.session.in_interaction(), "the typed value previews");
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    assert!(!p.app().session.in_interaction(), "Enter ends the gesture");
    let (mut want, wa, wb) = two_squares(100.0, 0.0);
    want.run("select.set", json!({"ids": [wb]})).unwrap();
    want.run("object.shear", json!({"angle": 1, "axis": "horizontal", "origin": [115, 15]})).unwrap();
    assert_eq!(box_of(&mut p.app(), b), box_of(&mut want, wb), "b is sheared by 1°, not 31°");
    want.run("select.set", json!({"ids": [wa]})).unwrap();
    want.run("object.shear", json!({"angle": 31, "axis": "horizontal", "origin": [15, 15]})).unwrap();
    assert_ne!(box_of(&mut p.app(), a), box_of(&mut want, wa), "a does not take a 31° shear");
}

#[test]
fn an_unfinished_rotate_value_keeps_its_preview_converted_guide_in_one_gesture() {
    let selected = || {
        let (mut app, a, b) = two_squares(100.0, 0.0);
        app.run("guide.add", json!({"vertical": true, "pos": 60})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
        let st = app.session.active().unwrap();
        assert!(st.doc.guide_editable(&st.doc.ruler_guides()[0]));
        (app, a, b)
    };
    let guide_path = |app: &VectorcraftApp, a: u64| {
        let st = app.session.active().unwrap();
        assert!(st.selection.guides.is_empty());
        assert!(st.doc.ruler_guides().is_empty());
        assert_eq!(st.selection.objects.len(), 2, "the square and converted guide stay selected");
        let id = *st.selection.objects.iter().find(|id| id.0 != a).unwrap();
        match &st.doc.node(id).unwrap().kind {
            NodeKind::Path { guide: true, path, .. } => path.clone(),
            kind => panic!("expected a guide path, got {kind:?}"),
        }
    };
    let (app, a, b) = selected();
    let mut p = panel(app);
    let depth = undo_depth(&p.app());
    finish_typing_after(&mut p, "Rotate", ["30", ".5"], |app| {
        assert!(app.session.in_interaction(), "the oblique preview keeps the gesture active");
        assert_eq!(undo_depth(app), depth, "the preview records no undo step");
        guide_path(app, a);
    });
    assert!(!p.app().session.in_interaction(), "Enter ends the gesture");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the entire rotation records one undo step");
    let (mut want, wa, wb) = selected();
    let origin = reference_origin(&mut want);
    want.run("object.rotate", json!({"angle": 30.5, "absolute": true, "origin": origin})).unwrap();
    assert_eq!(guide_path(&p.app(), a), guide_path(&want, wa), "the guide receives one rotation by the final angle");
    assert_eq!(box_of(&mut p.app(), a), box_of(&mut want, wa), "the square receives one rotation by the final angle");
    assert_eq!(box_of(&mut p.app(), b), box_of(&mut want, wb), "the unselected square stays in place");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 1, "Undo restores the ruler guide");
    assert_eq!(box_of(&mut p.app(), a).rect, Rect::new(0.0, 0.0, 30.0, 30.0), "Undo restores the square");
}

#[test]
fn a_preview_converted_target_ends_when_another_interaction_opens() {
    let (mut app, a, _) = two_squares(100.0, 0.0);
    app.run("guide.add", json!({"vertical": true, "pos": 60})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut p = panel(app);
    finish_typing_after(&mut p, "Rotate", ["30", ".5"], |app| {
        assert!(app.session.active().unwrap().selection.guides.is_empty(), "the oblique preview turns the guide into a path");
        // The preview ends elsewhere, and another interaction opens on the same selection.
        app.session.commit_interaction().unwrap();
        app.session.begin_interaction("Opacity").unwrap();
    });
    let angle = box_of(&mut p.app(), a).angle;
    assert!((angle - 30.5).abs() < 1e-9, "the square turns to 30.5°, not by the old gesture's 30.5° again on top of the committed 30°: {angle}");
}

#[test]
fn an_unfinished_shear_value_does_not_reach_another_object() {
    let (app, a, b) = two_squares(100.0, 0.0);
    let mut p = panel(app);
    finish_after(&mut p, "Shear", |app| {
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    let (mut want, _, wb) = two_squares(100.0, 0.0);
    want.run("select.set", json!({"ids": [wb]})).unwrap();
    want.run("object.shear", json!({"angle": 1, "axis": "horizontal", "origin": [115, 15]})).unwrap();
    assert_eq!(box_of(&mut p.app(), b), box_of(&mut want, wb), "b is sheared by 1°, not 3+1");
    assert_eq!(box_of(&mut p.app(), a), box_of(&mut want, a), "a is not sheared");
}

#[test]
fn an_unfinished_rotate_value_for_a_symbol_part_does_not_reach_the_whole_instance() {
    // A dynamic symbol of two squares, with its second square picked; the whole instance is selected before the value is
    // finished, which leaves the same object selected.
    let (mut app, a, b) = two_squares(100.0, 0.0);
    let inst = app.run("symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    app.run("symbol.instance.selectPart", json!({"id": inst, "path": [1]})).unwrap();
    let mut p = panel(app);
    finish_after(&mut p, "Rotate", |app| {
        app.run("select.set", json!({"ids": [inst]})).unwrap();
    });
    let angle = box_of(&mut p.app(), inst).angle;
    assert!((angle - 1.0).abs() < 1e-9, "the instance turns to 1°, not 3+1: {angle}");
}

#[test]
fn an_unfinished_guide_position_does_not_reach_another_guide() {
    for (name, vertical) in [("X", true), ("Y", false)] {
        // Two guides at 120 pt: the field shows the same position for each.
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": vertical, "pos": 120})).unwrap();
        app.run("guide.add", json!({"vertical": vertical, "pos": 120})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = panel(app);
        finish_after(&mut p, name, |app| {
            app.run("guide.select", json!({"indexes": [1]})).unwrap();
        });
        let at = |p: &Panel, i: usize| {
            let app = p.app();
            app.session.active().unwrap().doc.ruler_guides()[i].pos
        };
        assert_eq!((at(&p, 0), at(&p, 1)), (120.0, 1.0), "{name}: the second guide moves to 1 pt, not 3+1");
    }
}

/// After Undo removes the guide a value was typed for, a new guide can take its place in the list.
#[test]
fn an_unfinished_guide_position_does_not_reach_a_guide_added_after_an_undo() {
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let mut p = panel(app);
    finish_after(&mut p, "X", |app| {
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.ruler_guides().is_empty(), "Undo removes the guide");
        app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
    });
    let at = p.app().session.active().unwrap().doc.ruler_guides()[0].pos;
    assert_eq!(at, 1.0, "the new guide moves to 1 pt, not 3+1");
}

#[test]
fn an_unfinished_guide_position_does_not_reach_a_guide_that_turns_to_its_axis() {
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
    app.run("guide.select", json!({"indexes": [0, 1]})).unwrap();
    let guides = app.session.active().unwrap().selection.guides.clone();
    let mut p = panel(app);
    assert_eq!(p.value("X"), Some(pt(120.0)));
    finish_after(&mut p, "X", |app| {
        app.run("object.rotate", json!({"angle": 90, "origin": [120, 45]})).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.guides, guides, "the same guides stay selected");
        assert!(!st.doc.ruler_guides()[0].vertical && st.doc.ruler_guides()[1].vertical);
        assert_eq!(selected_guides(app).unwrap().0.map(pt), Some(pt(120.0)), "X shows the same position after the turn");
    });
    let at = p.app().session.active().unwrap().doc.ruler_guides()[1].pos;
    assert_eq!(at, 1.0, "the guide now on the X axis moves to 1 pt, not 3+1");
}

#[test]
fn an_unfinished_position_or_size_does_not_reach_another_object() {
    // `b` has the same Y, W and H as `a` in the first pair, and the same X in the second.
    for (name, x, y) in [("Y position", 100.0, 0.0), ("Width", 100.0, 0.0), ("Height", 100.0, 0.0), ("X position", 0.0, 100.0)] {
        let (app, a, b) = two_squares(x, y);
        let mut p = panel(app);
        finish_after(&mut p, name, |app| {
            app.run("select.set", json!({"ids": [b]})).unwrap();
        });
        let rect = |p: &Panel, id: u64| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
        let (ra, rb) = (rect(&p, a), rect(&p, b));
        assert_eq!(ra, Rect::new(0.0, 0.0, 30.0, 30.0), "{name}: a stays");
        assert_eq!(rb, Rect::new(x, y, x + 30.0, y + 30.0), "{name}: b does not take 3+1 or anything typed after it");
        retype(&mut p, name);
        let rb = rect(&p, b);
        let got = match name {
            "Y position" => rb.center().y,
            "Width" => rb.width(),
            "Height" => rb.height(),
            _ => rb.center().x,
        };
        assert!((got - 1.0).abs() < 1e-9, "{name}: b takes 1 pt, not 3+1: {rb:?}");
    }
}

/// A new selection, or none, drops the keyboard focus of a position or size field with the value typed in it, and the
/// change is announced. A new selection while no field has the focus is not announced.
#[test]
fn a_new_selection_that_drops_a_focused_position_field_is_announced() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    const RESET: &str = "The position and size fields were reset";
    for deselect in [false, true] {
        let (app, a, b) = two_squares(100.0, 0.0);
        let mut p = panel(app);
        p.frame();
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        p.frame();
        assert!(!p.announces(RESET), "a new selection with no field focused is not announced");
        p.click_role("X position", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
        if deselect {
            p.app().run("select.none", json!({})).unwrap();
        } else {
            p.app().run("select.set", json!({"ids": [a]})).unwrap();
        }
        p.frame();
        assert!(p.announces(RESET), "deselect {deselect}: the change that drops the focused X position field is announced");
    }
}

/// After Undo removes the object a value was typed for, a new object can take its node ID. The value is dropped when
/// that object is selected, so it does not reach an object it was not typed for.
#[test]
fn an_unfinished_size_does_not_reach_an_object_that_takes_an_undone_objects_id() {
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    let mut b = None;
    finish_after(&mut p, "Width", |app| {
        app.run("edit.undo", json!({})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        b = Some(id);
    });
    assert_eq!(b, Some(a), "the new square takes the undone square's node ID");
    let width = |p: &Panel| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().width();
    assert_eq!(width(&p), 30.0, "the new square does not take 3+1 or anything typed after it");
    retype(&mut p, "Width");
    let width = width(&p);
    assert!((width - 1.0).abs() < 1e-9, "the new square takes 1 pt, not 3+1: {width}");
}

#[test]
fn an_unfinished_position_does_not_move_a_guide_selected_after_it() {
    // A square at X 15 and a vertical guide at 200 pt; the guide joins the selection before the value is finished.
    let (mut app, a, _) = two_squares(100.0, 0.0);
    app.run("guide.add", json!({"vertical": true, "pos": 200})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    finish_after(&mut p, "X position", |app| {
        app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    });
    let at = |p: &Panel| {
        let app = p.app();
        let doc = &app.session.active().unwrap().doc;
        (doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().center().x, doc.ruler_guides()[0].pos)
    };
    assert_eq!(at(&p), (15.0, 200.0), "the square and the guide do not move by 3+1 - 15 or by anything typed after it");
    retype(&mut p, "X position");
    assert_eq!(at(&p), (1.0, 186.0), "the square and the guide move by 1 - 15");
}

#[test]
fn an_unfinished_position_does_not_reach_a_selected_guide_that_turns_to_another_axis() {
    // A square at X 15 and a horizontal guide, both selected; a quarter turn about the square's center keeps its X and
    // makes the guide vertical before the value is finished.
    let (mut app, a, _) = two_squares(100.0, 0.0);
    app.run("guide.add", json!({"vertical": false, "pos": 200})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut p = panel(app);
    finish_after(&mut p, "X position", |app| {
        app.run("object.rotate", json!({"angle": 90, "origin": [15, 15]})).unwrap();
        assert!(app.session.active().unwrap().doc.ruler_guides()[0].vertical, "the guide turns vertical");
    });
    let at = |p: &Panel| {
        let app = p.app();
        let doc = &app.session.active().unwrap().doc;
        (doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().center().x, doc.ruler_guides()[0].pos)
    };
    let (x, guide) = at(&p);
    assert!((x - 15.0).abs() < 1e-9, "the square does not take 3+1 or anything typed after it: {x} (guide at {guide})");
}

#[test]
fn an_unfinished_artboard_size_does_not_reach_another_artboard() {
    // A second 300 × 300 artboard: W shows the same width for each.
    let mut app = new_app();
    app.run("artboard.new", json!({"x": 400, "y": 0, "width": 300, "height": 300})).unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.session.set_tool_option("active", &json!(0));
    let mut p = panel(app);
    finish_after(&mut p, "Width", |app| {
        app.session.set_tool_option("active", &json!(1));
    });
    let widths = |p: &Panel| -> Vec<f64> { p.app().session.active().unwrap().doc.artboards.iter().map(|a| a.rect.width()).collect() };
    assert_eq!(widths(&p), [300.0, 300.0], "the second artboard does not take 3+1 or anything typed after it");
    retype(&mut p, "Width");
    assert_eq!(widths(&p), [300.0, 1.0], "the second artboard takes 1 pt");

    // The first artboard active, and the second added to the artboards a new width goes to before the value is finished.
    p.app().run("artboard.setProps", json!({"index": 1, "x": 400, "y": 0, "width": 300, "height": 300})).unwrap();
    p.app().session.set_tool_option("active", &json!(0));
    finish_after(&mut p, "Width", |app| {
        app.session.set_tool_option("selected", &json!([0, 1]));
    });
    assert_eq!(widths(&p), [300.0, 300.0], "neither artboard takes 3+1 or anything typed after it");
    retype(&mut p, "Width");
    assert_eq!(widths(&p), [1.0, 1.0], "both artboards take 1 pt");
}

#[test]
fn a_previewed_position_ends_its_gesture_when_another_object_is_selected() {
    // `3` previews a move of `a`; `b` is selected before the value is finished.
    let (app, a, b) = two_squares(100.0, 0.0);
    let mut p = panel(app);
    let bounds = |p: &Panel, id: u64| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let b_before = bounds(&p, b);
    finish_typing_after(&mut p, "Y position", ["3", "1"], |app| {
        assert!(app.session.in_interaction(), "the typed value previews");
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    assert!(!p.app().session.in_interaction(), "the preview's gesture ends with the new selection");
    assert_eq!(bounds(&p, a).center().y, 3.0, "a keeps the value it previewed");
    assert_eq!(bounds(&p, b), b_before, "b does not move");
}

#[test]
fn a_control_bar_with_a_stale_target_keeps_the_transform_panels_preview_running() {
    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        ui.push_id("transform-panel", |ui| show(app, ui));
        if ui.data(|d| d.get_temp::<bool>(egui::Id::unique("show-control-bar"))).unwrap_or(true) {
            ui.push_id("control-bar", |ui| bar(app, ui));
        }
    }

    let (app, a, b) = two_squares(100.0, 0.0);
    let mut p = Panel::new(app, draw);
    p.room(egui::vec2(1600.0, 1600.0));
    p.frame();
    // The Control bar keeps its last target while hidden; the panel follows the selection to b.
    p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-control-bar"), false));
    p.frame();
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    p.frame();
    let depth = undo_depth(&p.app());
    finish_typing_after(&mut p, "Shear", ["3", "1"], |app| {
        assert!(app.session.in_interaction(), "the typed value previews on b");
        assert_eq!(undo_depth(app), depth, "the preview records no undo step");
        app.ui_ctx.as_ref().unwrap().data_mut(|d| d.insert_temp(egui::Id::unique("show-control-bar"), true));
    });
    assert!(!p.app().session.in_interaction(), "Enter ends the gesture");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the entire shear records one undo step");
    let (mut want, wa, wb) = two_squares(100.0, 0.0);
    let before = box_of(&mut want, wb);
    want.run("object.shear", json!({"angle": 31, "axis": "horizontal", "origin": [115, 15]})).unwrap();
    assert_eq!(box_of(&mut p.app(), b), box_of(&mut want, wb), "b receives the finished shear once");
    assert_eq!(box_of(&mut p.app(), a), box_of(&mut want, wa), "a stays in place");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(box_of(&mut p.app(), b), before, "one Undo restores b before the preview");
}

#[test]
fn a_control_bar_with_a_stale_target_commits_a_hidden_transform_panels_preview_for_another_target() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        if ui.data(|d| d.get_temp::<bool>(egui::Id::unique("show-transform-panel"))).unwrap_or(true) {
            ui.push_id("transform-panel", |ui| show(app, ui));
        }
        if ui.data(|d| d.get_temp::<bool>(egui::Id::unique("show-control-bar"))).unwrap_or(true) {
            ui.push_id("control-bar", |ui| bar(app, ui));
        }
    }

    let (mut app, a, b) = two_squares(100.0, 0.0);
    let c = app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let before_a = box_of(&mut app, a);
    let before_b = box_of(&mut app, b);
    let before_c = box_of(&mut app, c);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, draw);
    p.room(egui::vec2(1600.0, 1600.0));
    p.frame();
    // The hidden Control bar keeps a as its last target while the Transform panel previews b.
    p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-control-bar"), false));
    p.frame();
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    p.frame();
    let depth = undo_depth(&p.app());
    p.click_role("Shear", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3");
    assert!(p.app().session.in_interaction(), "the unfinished value previews on b");
    assert_eq!(undo_depth(&p.app()), depth, "the preview records no undo step");
    p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-transform-panel"), false));
    p.frame();
    assert!(!p.shows("Shear"), "the Transform panel is hidden");
    assert!(p.app().session.in_interaction(), "hiding the panel leaves the preview running");
    p.app().run("select.set", json!({"ids": [c]})).unwrap();
    p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-control-bar"), true));
    p.frame();
    assert!(p.shows("X position"), "the Control bar is shown for c");
    assert!(!p.app().session.in_interaction(), "showing c commits b's preview");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the preview records one undo step");

    let (mut want, _, wb) = two_squares(100.0, 0.0);
    want.run("select.set", json!({"ids": [wb]})).unwrap();
    want.run("object.shear", json!({"angle": 3, "axis": "horizontal", "origin": [115, 15]})).unwrap();
    let sheared_b = box_of(&mut want, wb);
    assert_ne!(sheared_b, before_b, "the preview changes b");
    assert_eq!(box_of(&mut p.app(), b), sheared_b, "b keeps the shear previewed so far");
    assert_eq!(box_of(&mut p.app(), a), before_a, "a stays in place");
    assert_eq!(box_of(&mut p.app(), c), before_c, "c is neither moved nor sheared");
    retype(&mut p, "X position");
    assert_eq!(undo_depth(&p.app()), depth + 2, "c's move records a separate undo step");
    let mut moved_c = before_c;
    moved_c.rect = Rect::new(-14.0, 0.0, 16.0, 30.0);
    assert_eq!(box_of(&mut p.app(), c), moved_c, "the Control bar moves c's X to 1 pt without shearing it");
    assert_eq!(box_of(&mut p.app(), b), sheared_b, "editing c leaves b's shear and position unchanged");
    assert_eq!(box_of(&mut p.app(), a), before_a, "editing c leaves a unchanged");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(box_of(&mut p.app(), c), before_c, "one Undo restores c before its move");
    assert_eq!(box_of(&mut p.app(), b), sheared_b, "undoing c's move keeps b's shear");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(box_of(&mut p.app(), b), before_b, "one more Undo restores b before its preview");
    assert_eq!(box_of(&mut p.app(), c), before_c, "undoing b's shear leaves c unchanged");
    assert_eq!(undo_depth(&p.app()), depth, "both edits undo as separate steps");
}

#[test]
fn a_hidden_transform_panels_stale_preview_does_not_commit_another_panels_live_edit() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        if ui.data(|d| d.get_temp::<bool>(egui::Id::unique("show-transform-panel"))).unwrap_or(true) {
            ui.push_id("transform-panel", |ui| show(app, ui));
        }
    }

    for (field, switch_documents) in
        [("X position", false), ("X position", true), ("Rotate", false), ("Rotate", true), ("Shear", false), ("Shear", true)]
    {
        let (app, _, b) = two_squares(100.0, 0.0);
        let mut p = Panel::new(app, draw);
        p.click_role(field, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3");
        assert!(p.app().session.in_interaction(), "the unfinished Transform value previews");
        let transform_interaction = p.app().session.active().unwrap().interaction.as_ref().unwrap().id;
        p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-transform-panel"), false));
        p.frame();
        assert!(!p.shows("Shear"), "the Transform panel is hidden");
        assert!(p.app().session.in_interaction(), "hiding Transform leaves its preview running");
        let target = if switch_documents {
            p.app().run("file.new", json!({"width": 300, "height": 300})).unwrap();
            assert!(!p.app().session.in_interaction(), "switching documents ends the Transform preview");
            p.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap()
        } else {
            p.app().session.cancel_interaction().unwrap();
            b
        };
        p.app().run("select.set", json!({"ids": [target]})).unwrap();
        let opacity = |p: &Panel| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(target)).unwrap().opacity;
        let before = opacity(&p);
        let depth = undo_depth(&p.app());
        // The Transparency panel's live edit keeps its previews on a document switch too.
        super::super::live_run(&mut p.app(), "Opacity", "transparency.set", json!({"opacity": 40}), Live::Dragging);
        let interaction = p.app().session.active().unwrap().interaction.as_ref().unwrap().id;
        assert_ne!(interaction, transform_interaction, "the live edit owns a different interaction");
        assert!(p.app().session.active().unwrap().interaction.as_ref().unwrap().keep_on_switch);
        assert_ne!(opacity(&p), before, "the other panel's edit previews a change");
        assert_eq!(undo_depth(&p.app()), depth, "the other panel's preview records no undo step");
        p.frame();
        assert_eq!(
            p.app().session.active().unwrap().interaction.as_ref().unwrap().id,
            interaction,
            "the other panel's edit survives a frame with Transform hidden"
        );
        assert_eq!(undo_depth(&p.app()), depth, "the hidden frame commits nothing");
        p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("show-transform-panel"), true));
        p.frame();
        assert!(p.shows("Shear"), "Transform is shown for the other target");
        assert!(p.app().session.in_interaction(), "showing Transform keeps the other panel's edit running");
        assert_eq!(p.app().session.active().unwrap().interaction.as_ref().unwrap().id, interaction);
        assert_eq!(undo_depth(&p.app()), depth, "showing Transform commits nothing");
        assert!(p.app().ui.transform_panel.preview_target.is_none(), "Transform clears its stale preview owner");
        p.app().session.cancel_interaction().unwrap();
        assert_eq!(opacity(&p), before, "canceling restores the entire other panel's preview");
        assert_eq!(undo_depth(&p.app()), depth, "canceling records no undo step");
    }
}

#[test]
fn a_mounted_angle_fields_stale_cancel_does_not_end_another_panels_live_edit() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    for (field, switch_documents) in [("Rotate", false), ("Rotate", true), ("Shear", false), ("Shear", true)] {
        let (app, _, b) = two_squares(100.0, 0.0);
        let mut p = panel(app);
        p.click_role(field, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3");
        assert!(p.app().session.in_interaction(), "the unfinished angle previews");
        let transform_interaction = p.app().session.active().unwrap().interaction.as_ref().unwrap().id;
        let transform_target = selection_key(&p.app());
        // End the preview through the session while the angle field keeps its unfinished gesture.
        let target = if switch_documents {
            p.app().run("file.new", json!({"width": 300, "height": 300})).unwrap();
            p.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap()
        } else {
            p.app().session.cancel_interaction().unwrap();
            b
        };
        assert!(!p.app().session.in_interaction(), "the session ended the Transform preview");
        p.app().run("select.set", json!({"ids": [target]})).unwrap();
        assert_ne!(selection_key(&p.app()), transform_target, "the mounted angle field will receive a different target");
        let opacity = |p: &Panel| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(target)).unwrap().opacity;
        let before = opacity(&p);
        let depth = undo_depth(&p.app());
        super::super::live_run(&mut p.app(), "Opacity", "transparency.set", json!({"opacity": 40}), Live::Dragging);
        let interaction = p.app().session.active().unwrap().interaction.as_ref().unwrap().id;
        assert_ne!(interaction, transform_interaction, "the live edit owns a different interaction");
        assert!(p.app().session.active().unwrap().interaction.as_ref().unwrap().keep_on_switch);
        let preview = opacity(&p);
        assert_ne!(preview, before, "the other panel's edit previews a change");
        assert_eq!(undo_depth(&p.app()), depth, "the replacement preview records no undo step");
        // Draw the same mounted field with its new target so it cancels its old gesture.
        p.frame();
        assert!(p.shows(field), "the angle field stays mounted");
        assert!(p.app().session.in_interaction(), "the stale angle cancellation leaves the replacement preview active");
        assert_eq!(p.app().session.active().unwrap().interaction.as_ref().unwrap().id, interaction);
        assert_eq!(opacity(&p), preview, "the stale cancellation keeps the replacement preview's value");
        assert_eq!(undo_depth(&p.app()), depth, "the stale cancellation does not commit the replacement preview");
        p.app().session.cancel_interaction().unwrap();
        assert_eq!(opacity(&p), before, "the replacement preview can still be canceled in full");
        assert_eq!(undo_depth(&p.app()), depth, "canceling records no undo step");
    }
}

#[test]
fn a_position_entered_to_a_copy_keeps_the_field_for_the_copy() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (app, a, _) = two_squares(100.0, 0.0);
    let mut p = panel(app);
    p.click_role("Y position", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("50");
    p.key(Key::Enter, Modifiers::ALT);
    let copy = {
        let app = p.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 1, "the copy is selected");
        let copy = st.selection.objects.first().unwrap().0;
        assert_ne!(copy, a, "Alt+Enter selects the copy");
        copy
    };
    // The field keeps its focus: the next value goes to the copy.
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("70");
    p.key(Key::Enter, Modifiers::NONE);
    let y =
        |p: &Panel, id: u64| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().center().y;
    assert_eq!((y(&p, a), y(&p, copy)), (15.0, 70.0), "the copy moves to 70 pt and a stays");
}

#[test]
fn an_unfinished_value_for_a_copy_does_not_reach_the_original() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (app, a, _) = two_squares(100.0, 0.0);
    let mut p = panel(app);
    p.click_role("Y position", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("50");
    p.key(Key::Enter, Modifiers::ALT);
    // The copy has the original's width; `a` is selected again before the copy's width is finished.
    finish_after(&mut p, "Width", |app| {
        app.run("select.set", json!({"ids": [a]})).unwrap();
    });
    let width = p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().width();
    assert_eq!(width, 30.0, "a does not take the width typed for the copy");
}

/// How the document is replaced while a value is typed and not yet entered.
#[derive(Clone, Copy, Debug)]
enum Replaced {
    /// File › New opens another document of the same size, which numbers its objects, guides and artboards from the
    /// start again.
    New,
    /// The document is edited and File › Revert restores its saved copy, with the same node IDs.
    Revert,
}

impl Replaced {
    const ALL: [Replaced; 2] = [Replaced::New, Replaced::Revert];

    fn run(self, app: &mut VectorcraftApp) {
        match self {
            Replaced::New => {
                app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
            }
            Replaced::Revert => {
                app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap();
                app.run("file.revert", json!({"confirmed": true})).unwrap();
            }
        }
    }
}

/// Saves `app`'s document to a file in the returned directory, so File › Revert has a copy to restore.
fn saved(app: &mut VectorcraftApp, tag: &str) -> vectorcraft_testkit::TempDir {
    let dir = vectorcraft_testkit::TempDir::new(tag);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    dir
}

#[test]
fn an_unfinished_rotate_value_does_not_reach_a_new_or_reverted_document() {
    for how in Replaced::ALL {
        let mut app = new_app();
        let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let _dir = saved(&mut app, "transform-rotate-replaced");
        let mut p = panel(app);
        let mut b = None;
        finish_after(&mut p, "Rotate", |app| {
            how.run(app);
            let id = match how {
                Replaced::New => app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap(),
                Replaced::Revert => a,
            };
            app.run("select.set", json!({"ids": [id]})).unwrap();
            b = Some(id);
        });
        assert_eq!(b, Some(a), "{how:?}: the square selected has the first square's node ID");
        let angle = box_of(&mut p.app(), a).angle;
        assert!((angle - 1.0).abs() < 1e-9, "{how:?}: the square turns to 1°, not 3+1: {angle}");
    }
}

#[test]
fn an_unfinished_guide_position_does_not_reach_a_new_or_reverted_document() {
    for how in Replaced::ALL {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let _dir = saved(&mut app, "transform-guide-replaced");
        let mut p = panel(app);
        finish_after(&mut p, "X", |app| {
            how.run(app);
            if let Replaced::New = how {
                app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
            }
            app.run("guide.select", json!({"indexes": [0]})).unwrap();
        });
        let at = p.app().session.active().unwrap().doc.ruler_guides()[0].pos;
        assert_eq!(at, 1.0, "{how:?}: the guide moves to 1 pt, not 3+1");
    }
}

#[test]
fn an_unfinished_artboard_size_does_not_reach_a_new_or_reverted_document() {
    for how in Replaced::ALL {
        let mut app = new_app();
        let _dir = saved(&mut app, "transform-artboard-replaced");
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app.session.set_tool_option("active", &json!(0));
        let mut p = panel(app);
        finish_after(&mut p, "Width", |app| {
            how.run(app);
            app.run("tool.select", json!({"tool": "artboard"})).unwrap();
            app.session.set_tool_option("active", &json!(0));
        });
        let width = |p: &Panel| p.app().session.active().unwrap().doc.artboards[0].rect.width();
        assert_eq!(width(&p), 300.0, "{how:?}: the artboard does not take 3+1 or anything typed after it");
        retype(&mut p, "Width");
        assert_eq!(width(&p), 1.0, "{how:?}: the artboard takes 1 pt");
    }
}

#[test]
fn an_unfinished_artboard_width_does_not_survive_an_undo() {
    let mut app = new_app();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.session.set_tool_option("active", &json!(0));
    app.run("artboard.setProps", json!({"index": 0, "x": 0, "y": 0, "width": 300, "height": 200})).unwrap();
    let mut p = panel(app);
    // Undo restores the artboard's height; its width and the active artboard stay the same.
    finish_after(&mut p, "Width", |app| {
        app.run("edit.undo", json!({})).unwrap();
    });
    let width = |p: &Panel| p.app().session.active().unwrap().doc.artboards[0].rect.width();
    assert_eq!(width(&p), 300.0, "the artboard does not take 3+1 or anything typed after it");
    retype(&mut p, "Width");
    assert_eq!(width(&p), 1.0, "the artboard takes 1 pt");
}

#[test]
fn a_previewed_position_ends_its_gesture_when_only_a_guide_is_selected() {
    let (mut app, a, _) = two_squares(100.0, 0.0);
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    let y = |p: &Panel| p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().center().y;
    finish_typing_after(&mut p, "Y position", ["3", "1"], |app| {
        assert!(app.session.in_interaction(), "the typed value previews");
        app.run("select.set", json!({"ids": []})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
    });
    assert!(!p.app().session.in_interaction(), "the preview's gesture ends when the panel shows the guide's fields");
    assert_eq!(y(&p), 3.0, "a keeps the value it previewed");
}
