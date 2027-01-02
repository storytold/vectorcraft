//! The Contextual Task Bar's offer for each kind of selection and tool, and what its controls do.
//! The offer rule is asserted on `task_bar::offered`, in three tables (selection kinds, type, tools);
//! the controls are driven by name through the framework's `Fixture`: open paths offer Join and Edit
//! Path, compound paths and clipping masks their Release, type converts between point and area type,
//! a basic shape shows its properties in place of Lock, the Smooth tool its Fidelity, and Type and
//! the Type tools the font controls.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::layout::measure_slot;
use craft::ui::runtime::measure;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, Pos2, Rect, Ui, Vec2, vec2};
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, canvas};

mod replay;

include!("../../../ui-egui/src/tests/support/tests/taskbar.rs");

#[test]
fn task_bar_connect_follows_join_availability() {
    let mut app = app();
    let closed = id(app.run("path.create", json!({"d": "M100 100 L200 100 L200 180 L100 180 Z"})).unwrap());
    app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
    app.run("select.anchors", json!({"id": closed, "anchors": [[0, 0]]})).unwrap();

    driven(&mut app, CANVAS_ROOM, canvas::show, |rig| {
        let connect = rig.target("Connect").unwrap();
        assert!(rig.fx.tree().is_disabled_key(connect.node), "a closed path with one picked anchor cannot join");

        let open = id(rig.app().run("path.create", json!({"d": "M100 100 L200 100 L200 180"})).unwrap());
        rig.app().run("select.anchors", json!({"id": open, "anchors": [[0, 0]]})).unwrap();
        let connect = rig.target("Connect").unwrap();
        assert!(!rig.fx.tree().is_disabled_key(connect.node), "an open path with one picked end can close");
        rig.click("Connect");
        assert!(rig.app().session.active().unwrap().doc.node(NodeId(open)).unwrap().path_data().unwrap().is_closed());
    });
}

impl Rig {
    fn count_text(&mut self, text: &str) -> usize {
        self.painted(text).len()
    }

    /// Clicks the first painted run of `text`, or with `last` the last: an open list is painted after the
    /// closed menu that shows the same name.
    fn click_text(&mut self, text: &str, last: bool) {
        let centers: Vec<Pos2> = self.painted(text).iter().map(Rect::center).collect();
        let at = if last { centers.last() } else { centers.first() };
        let at = *at.unwrap_or_else(|| panic!("no `{text}` painted"));
        self.fx.click_at(at);
        self.settle();
    }

    /// Where the field painted right of `label`, on its row, centers.
    fn field_after(&mut self, label: &str) -> Pos2 {
        let texts = self.texts();
        let l = texts.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("no `{label}` in {texts:?}")).1;
        texts
            .iter()
            // Tops, not centres: a label's painted rect can reach below its row.
            .filter(|(_, r)| r.left() > l.right() && (r.top() - l.top()).abs() < 8.0)
            .min_by(|a, b| a.1.left().total_cmp(&b.1.left()))
            .unwrap_or_else(|| panic!("no field after `{label}` in {texts:?}"))
            .1
            .center()
    }
}

#[test]
fn clicking_an_action_runs_it() {
    let mut app = app();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    click(&mut app, "Join");
    assert!(matches!(kind(&app, line), NodeKind::Path { path, .. } if path.is_closed()));
    click(&mut app, "Edit Path");
    assert_eq!(app.session.tool_id(), "directSelection");
    assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(line)]);

    let mut app = self::app();
    compound(&mut app);
    click(&mut app, "Release Compound Path");
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 2, "the paths come apart, selected");
    assert!(st.selection.objects.iter().all(|i| matches!(st.doc.node(*i).unwrap().kind, NodeKind::Path { .. })));

    let mut app = self::app();
    let g = clipping_group(&mut app);
    click(&mut app, "Release Clipping Mask");
    assert!(app.session.active().unwrap().doc.node(NodeId(g)).is_none(), "the generated wrapper is removed");
    app.run("edit.undo", json!({})).unwrap();
    assert!(matches!(kind(&app, g), NodeKind::Group { clip: true, .. }));

    let mut app = self::app();
    image_with_art(&mut app);
    click(&mut app, "Make Clipping Mask");
    let st = app.session.active().unwrap();
    assert!(matches!(st.doc.node(st.selection.objects[0]).unwrap().kind, NodeKind::Group { clip: true, .. }));
}

/// A selected placed document's Edit Original opens its file as a document of its own, and Embed embeds it with the
/// Links panel's report; a linked image's Embed embeds its pixels.
#[test]
fn the_link_actions_run_on_the_selected_file() {
    let dir = crate::tests_folder::Folder::new("ui-taskbar-link-actions");
    let mut app = app();
    let placed = place_document(&mut app, &dir);
    let tabs = app.session.documents().len();
    click(&mut app, "Edit Original");
    assert_eq!(app.session.documents().len(), tabs + 1, "the placed file opens in a tab of its own");
    app.run("file.close", json!({})).unwrap();
    select(&mut app, &[placed]);
    click(&mut app, "Embed");
    assert!(app.session.active().unwrap().doc.node(NodeId(placed)).is_none_or(|n| !matches!(n.kind, NodeKind::PlacedDocument(_))));
    assert!(app.ui.status.starts_with("Embedded 1 linked file"), "the Links panel's report: {}", app.ui.status);

    let mut app = self::app();
    let img = place_tile(&mut app, &dir, true);
    click(&mut app, "Embed");
    assert!(matches!(kind(&app, img), NodeKind::Image(im) if im.link.is_none()));
    assert_eq!(app.ui.status, "Embedded 1 image");
}

/// Relink… opens the Links panel's Relink dialog on the selected image, linked or embedded, or placed document.
#[test]
fn relink_opens_the_relink_dialog_on_the_selected_file() {
    let dir = crate::tests_folder::Folder::new("ui-taskbar-relink");
    let relink_ids = |app: &VectorcraftApp| {
        crate::tests::picks::open_dialogs(app)
            .into_iter()
            .find(|d| d.key.as_deref() == Some("relink"))
            .and_then(|d| d.fields)
            .map(|f| f["ids"].clone())
    };
    for (case, linked) in [("a linked image", Some(true)), ("an embedded image", Some(false)), ("a placed document", None)] {
        let mut app = app();
        can_pick(&mut app);
        let id = match linked {
            Some(link) => place_tile(&mut app, &dir, link),
            None => place_document(&mut app, &dir),
        };
        assert_eq!(relink_ids(&app), None, "{case}: no Relink dialog before the click");
        click(&mut app, "Relink…");
        assert_eq!(relink_ids(&app), Some(json!([id])), "{case}: Relink opens on the selected object");
    }
}

/// A basic shape shows Shape Properties in place of Lock, under its own heading; the button doesn't
/// lock the shape.
#[test]
fn a_basic_shape_shows_its_properties_in_place_of_lock() {
    let mut app = app();
    let shapes = [
        (id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap()), "Rectangle Properties:"),
        (id(app.run("shape.ellipse", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap()), "Ellipse Properties:"),
        (id(app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 6})).unwrap()), "Polygon Properties:"),
        (id(app.run("shape.star", json!({"cx": 100, "cy": 100, "radius1": 40})).unwrap()), "Star Properties:"),
    ];
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    for (shape, heading) in shapes {
        select(&mut app, &[shape]);
        on_canvas(&mut app, |rig| {
            assert!(!rig.has_text(heading), "the popup starts closed");
            rig.click("Shape Properties");
            assert!(rig.has_text(heading), "{heading}");
        });
        assert!(!locked(&app, shape), "the button doesn't lock the shape");
    }
}

/// The popup's fields edit the shape through `object.setLiveShape`, and Undo restores it.
#[test]
fn the_shape_properties_popup_edits_the_shape() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let corners = |app: &VectorcraftApp, id: u64| match live(app, id) {
        vectorcraft_doc::LiveShape::Rectangle { radii, .. } => radii,
        l => panic!("{l:?}"),
    };
    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60, "radius": 10})).unwrap());
    select(&mut app, &[rect]);
    let edit = |app: &mut VectorcraftApp, field: &str, value: &str| {
        on_canvas(app, |rig| {
            rig.click("Shape Properties");
            rig.type_into(field, value);
        })
    };
    edit(&mut app, "10 pt", "20");
    assert_eq!(corners(&app, rect), [20.0; 4]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(corners(&app, rect), [10.0; 4]);

    let ellipse = id(app.run("shape.ellipse", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[ellipse]);
    let pie = |app: &VectorcraftApp| match live(app, ellipse) {
        vectorcraft_doc::LiveShape::Ellipse { pie, .. } => pie,
        l => panic!("{l:?}"),
    };
    edit(&mut app, "360°", "180");
    assert_eq!(pie(&app), (0.0, 180.0));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(pie(&app), (0.0, 360.0));

    let polygon = id(app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 6})).unwrap());
    select(&mut app, &[polygon]);
    let sides = |app: &VectorcraftApp| match live(app, polygon) {
        vectorcraft_doc::LiveShape::Polygon { sides, .. } => sides,
        l => panic!("{l:?}"),
    };
    edit(&mut app, "6", "5");
    assert_eq!(sides(&app), 5);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(sides(&app), 6);

    let star = id(app.run("shape.star", json!({"cx": 100, "cy": 100, "radius1": 40, "radius2": 20, "points": 7})).unwrap());
    select(&mut app, &[star]);
    let star_shape = |app: &VectorcraftApp| match live(app, star) {
        vectorcraft_doc::LiveShape::Star { r1, r2, points, .. } => (points, r1, r2),
        l => panic!("{l:?}"),
    };
    let undo = app.session.active().unwrap().history.undo.len();
    edit(&mut app, "7", "9");
    assert_eq!(star_shape(&app), (9, 40.0, 20.0), "Points");
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        let ratio = rig.field_after("Ratio");
        rig.enter_value(ratio, "0.25");
    });
    assert_eq!(star_shape(&app), (9, 40.0, 10.0), "Ratio");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 2, "one undo step each");
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(star_shape(&app), (7, 40.0, 20.0));
}

/// The popup stays open while a polygon's Corner dropdown is open, so a corner type can be picked from it.
#[test]
fn the_shape_properties_popup_keeps_its_corner_dropdown() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let polygon = id(app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 6})).unwrap());
    select(&mut app, &[polygon]);
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        rig.click_text("Round", false);
        assert!(rig.has_text("Polygon Properties:") && rig.has_text("Chamfer"), "the popup and its dropdown");
        rig.click_text("Chamfer", false);
    });
    let vectorcraft_doc::LiveShape::Polygon { kinds, .. } = live(&app, polygon) else { panic!("not a polygon") };
    assert!(!kinds.is_empty() && kinds.iter().all(|k| *k == craft_geom::shapes::CornerKind::Chamfer), "{kinds:?}");
}

/// A rectangle's Corner menu in the popup sets the kind of all four corners in one undo step while
/// Corner Radius is linked; picking the kind they already have adds no step. Unlinked, each corner's
/// menu sets that corner alone.
#[test]
fn the_shape_properties_popup_changes_a_rectangle_corner_type() {
    use craft_geom::shapes::CornerKind::{Chamfer, Round};
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    app.run("prefs.set", json!({"key": "singleCornerRadius", "value": true})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60, "radius": 10})).unwrap());
    select(&mut app, &[rect]);
    let kinds = |app: &VectorcraftApp| match live(app, rect) {
        vectorcraft_doc::LiveShape::Rectangle { kinds, radii, .. } => (kinds, radii),
        l => panic!("{l:?}"),
    };
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        let before = steps(&rig.app());
        rig.click_text("Round", false);
        rig.click_text("Chamfer", true);
        assert_eq!(kinds(&rig.app()), ([Chamfer; 4], [10.0; 4]), "all four corners, radii kept");
        assert_eq!(steps(&rig.app()), before + 1, "one undo step");
        // The list is open: its Chamfer row shows as well as the closed menu's, and the pick closes it.
        rig.click_text("Chamfer", false);
        assert_eq!(rig.count_text("Chamfer"), 2);
        assert!(rig.has_text("Inverted Round"));
        rig.click_text("Chamfer", true);
        // The closed list fades out on the clock.
        rig.fx.advance(1.0);
        assert!(!rig.has_text("Inverted Round"), "the pick closes the list");
        assert_eq!(steps(&rig.app()), before + 1, "the same kind adds no undo step");

        rig.app().run("prefs.set", json!({"key": "singleCornerRadius", "value": false})).unwrap();
        assert_eq!(rig.count_text("Chamfer"), 4);
        // The first menu is the top left corner's.
        rig.click_text("Chamfer", false);
        rig.click_text("Round", true);
        assert_eq!(kinds(&rig.app()), ([Round, Chamfer, Chamfer, Chamfer], [10.0; 4]));
        assert_eq!(steps(&rig.app()), before + 2);
        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(kinds(&rig.app()).0, [Chamfer; 4]);
    });
}

/// The Transform panel in a room `width` points wide.
fn on_transform<R>(app: &mut VectorcraftApp, width: f32, f: impl FnOnce(&mut Rig) -> R) -> R {
    driven(
        app,
        vec2(width, 700.0),
        |app, ui| {
            crate::panels::transform::show(app, ui);
        },
        f,
    )
}

/// With several rectangles selected, the linked Corner menu sets the kind on every corner of each of
/// them, also when the rectangle the panel shows already has it, and leaves a selected polygon as it is.
#[test]
fn the_linked_corner_menu_sets_every_selected_rectangle() {
    use craft_geom::shapes::CornerKind::{Chamfer, Round};
    let mut app = app();
    app.run("prefs.set", json!({"key": "singleCornerRadius", "value": true})).unwrap();
    let a = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 60, "radius": 8})).unwrap());
    let b = id(app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 80, "height": 60, "radius": 8})).unwrap());
    let polygon = id(app.run("shape.polygon", json!({"cx": 200, "cy": 200, "radius": 40, "sides": 6})).unwrap());
    app.run("object.setLiveShape", json!({"ids": [a], "kind": "chamfer"})).unwrap();
    select(&mut app, &[a, b, polygon]);
    let kinds = |app: &VectorcraftApp, id: u64| match live(app, id) {
        vectorcraft_doc::LiveShape::Rectangle { kinds, .. } => kinds,
        l => panic!("{l:?}"),
    };
    let steps = app.session.active().unwrap().history.undo.len();
    on_transform(&mut app, 300.0, |rig| {
        rig.click_text("Chamfer", false);
        rig.click_text("Chamfer", true);
    });
    assert_eq!((kinds(&app, a), kinds(&app, b)), ([Chamfer; 4], [Chamfer; 4]));
    let vectorcraft_doc::LiveShape::Polygon { kinds: sides, .. } = live(&app, polygon) else { panic!("not a polygon") };
    assert!(sides.iter().all(|k| *k == Round), "the polygon keeps its corners: {sides:?}");
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1, "one undo step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(kinds(&app, b), [Round; 4]);
}

/// Unlinked, a corner's radius field rounds that corner of each selected rectangle and leaves a
/// selected polygon as it is.
#[test]
fn an_unlinked_corner_radius_leaves_other_selected_shapes() {
    let mut app = app();
    app.run("prefs.set", json!({"key": "singleCornerRadius", "value": false})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 60, "radius": 7})).unwrap());
    let polygon = id(app.run("shape.polygon", json!({"cx": 200, "cy": 200, "radius": 40, "sides": 6})).unwrap());
    select(&mut app, &[rect, polygon]);
    // The top left corner's field is the first that shows the radius.
    on_transform(&mut app, 300.0, |rig| rig.type_into("7 pt", "15"));
    let vectorcraft_doc::LiveShape::Rectangle { radii, .. } = live(&app, rect) else { panic!("not a rectangle") };
    assert_eq!(radii, [15.0, 7.0, 7.0, 7.0]);
    let vectorcraft_doc::LiveShape::Polygon { radii, .. } = live(&app, polygon) else { panic!("not a polygon") };
    assert!(radii.iter().all(|r| *r == 0.0), "the polygon keeps its corners: {radii:?}");
}

/// Unlinked, the four corner rows keep their Corner menus inside a panel at its narrowest.
#[test]
fn the_unlinked_corner_menus_fit_a_narrow_panel() {
    let mut app = app();
    app.run("prefs.set", json!({"key": "singleCornerRadius", "value": false})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 60, "radius": 8})).unwrap());
    app.run("object.setLiveShape", json!({"ids": [rect], "kind": "invertedRound"})).unwrap();
    select(&mut app, &[rect]);
    let width = 220.0;
    let texts = on_transform(&mut app, width, |rig| rig.texts());
    let menus: Vec<_> = texts.iter().filter(|(t, _)| t.starts_with("Inverted")).collect();
    assert_eq!(menus.len(), 4, "{texts:?}");
    assert!(menus.iter().all(|(_, r)| r.right() <= width), "{menus:?}");
}

/// The Smooth tool's Fidelity field sets the tool's Fidelity, and Tool Options… opens the tool's
/// options.
#[test]
fn the_smooth_tool_shows_fidelity_and_tool_options_for_a_path() {
    let mut app = app();
    let path = id(app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 120, "height": 80})).unwrap());
    select(&mut app, &[path]);
    app.run("tool.select", json!({"tool": "smooth"})).unwrap();
    on_canvas(&mut app, |rig| {
        assert!(rig.target("Tool Options…").is_some() && rig.target("More Options").is_some());
        let field = rig.field_after("Fidelity:");
        rig.enter_value(field, "7");
    });
    assert_eq!(app.session.tool_options()["fidelity"].as_f64(), Some(7.0));
    assert_eq!(app.session.tool_id(), "smooth");
    assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(path)], "the selection is kept");
    on_canvas(&mut app, |rig| {
        rig.click("Tool Options…");
        let open = rig.app().dialogs().map(|d| d.with(|host| host.open_dialogs())).unwrap_or_default();
        assert!(open.iter().any(|d| d.key.as_deref() == Some(crate::dialogs::freehand::KIND)), "the Smooth tool's options");
    });
}

/// The Free Transform tool's Constrain and mode buttons in the bar set the tool's options without an undo step.
/// Constrain is dimmed in Perspective Distort, which it does not change.
#[test]
fn the_free_transform_bar_sets_constrain_and_the_mode() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[r]);
    app.run("tool.select", json!({"tool": "freeTransform"})).unwrap();
    app.run("tool.setOption", json!({"tool": "freeTransform", "values": {"mode": "free", "constrain": false}})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    on_canvas(&mut app, |rig| {
        let options = |rig: &mut Rig| {
            let o = rig.app().session.tool_options();
            (o["mode"].as_str().map(str::to_owned), o["constrain"].as_bool())
        };
        click_in_bar(rig, "Constrain");
        assert_eq!(options(rig), (Some("free".into()), Some(true)));
        click_in_bar(rig, "Free Distort");
        assert_eq!(options(rig), (Some("distort".into()), Some(true)));
        click_in_bar(rig, "Perspective Distort");
        assert_eq!(options(rig), (Some("perspective".into()), Some(true)));
        let constrain = in_bar(rig, "Constrain").expect("Constrain stays in the bar");
        assert!(rig.fx.tree().is_disabled_key(constrain.node), "Constrain is dimmed in Perspective Distort");
        // The mode that is on stays on when clicked.
        click_in_bar(rig, "Perspective Distort");
        assert_eq!(options(rig).0.as_deref(), Some("perspective"));
        click_in_bar(rig, "Free Transform");
        assert_eq!(options(rig).0.as_deref(), Some("free"));
        click_in_bar(rig, "Constrain");
        assert_eq!(options(rig).1, Some(false));
    });
    assert_eq!(app.session.tool_id(), "freeTransform");
    let st = app.session.active().unwrap();
    assert_eq!((st.selection.objects.as_slice(), st.history.undo.len()), ([NodeId(r)].as_slice(), undo), "the selection and the history stay");
}

/// The Dimension tool's bar switches the kind of dimension, keeping the tool and the selection, and its Tool Options…
/// opens the tool's options.
#[test]
fn the_dimension_bar_switches_the_kind_and_opens_tool_options() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[r]);
    app.run("tool.select", json!({"tool": "dimension"})).unwrap();
    app.run("tool.setOption", json!({"tool": "dimension", "values": {"mode": "linear"}})).unwrap();
    on_canvas(&mut app, |rig| {
        for (name, mode) in [("Radial", "radial"), ("Angular", "angular"), ("Linear", "linear")] {
            click_in_bar(rig, name);
            assert_eq!(rig.app().session.tool_options()["mode"].as_str(), Some(mode), "{name}");
        }
        assert_eq!(rig.app().session.tool_id(), "dimension");
        assert_eq!(rig.app().session.active().unwrap().selection.objects, [NodeId(r)], "the selection is kept");
        click_in_bar(rig, "Tool Options…");
        assert!(dialog_open(rig, crate::dialogs::dimension::KIND), "the Dimension tool's options");
    });
}

/// The Smooth tool's Fidelity field sets the tool's Fidelity only once a typed value is committed: while it is typed
/// and after Escape the tool keeps its Fidelity, and Enter sets it without an undo step.
#[test]
fn the_smooth_tools_fidelity_is_set_only_when_the_typed_value_is_committed() {
    let mut app = app();
    let path = id(app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 120, "height": 80})).unwrap());
    select(&mut app, &[path]);
    app.run("tool.select", json!({"tool": "smooth"})).unwrap();
    app.run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 2.5}})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    on_canvas(&mut app, |rig| {
        let field = rig.field_after("Fidelity:");
        rig.fx.click_at(field);
        rig.fx.key(Key::A, Modifiers::COMMAND);
        rig.fx.type_text("7");
        rig.settle();
        assert_eq!(rig.app().session.tool_options()["fidelity"].as_f64(), Some(2.5), "a value being typed leaves the tool");
        rig.fx.key(Key::Escape, Modifiers::NONE);
        rig.settle();
        assert_eq!(rig.app().session.tool_options()["fidelity"].as_f64(), Some(2.5), "Escape leaves the tool's Fidelity");
        rig.enter_value(field, "7");
    });
    assert_eq!(app.session.tool_options()["fidelity"].as_f64(), Some(7.0), "Enter sets it");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// The Smooth tool's "Fidelity:" label is a framework text in the bar: a label node in the access tree, drawn on one
/// line with its baseline on the Fidelity field's.
#[test]
fn the_smooth_tools_fidelity_label_is_one_line_beside_its_field() {
    let mut app = app();
    let path = id(app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 120, "height": 80})).unwrap());
    select(&mut app, &[path]);
    app.run("tool.select", json!({"tool": "smooth"})).unwrap();
    on_canvas(&mut app, |rig| {
        let fx = rig.settle();
        let tree = fx.tree();
        let labels = tree.with_role(craft::ui::contract::Role::LABEL);
        assert!(labels.iter().any(|key| tree.name_of(*key) == Some("Fidelity:")), "the label is in the access tree");
        let run = |text: &str| fx.texts().iter().find(|t| t.text == text).cloned().unwrap_or_else(|| panic!("no `{text}` painted"));
        let (label, value) = (run("Fidelity:"), run(&crate::tests::regional_text("2.50 px")));
        assert!(label.rect.height() < 2.0 * value.rect.height(), "the label is one line: {:?}", label.rect);
        assert!((label.baseline - value.baseline).abs() <= 1.0, "the label sits on the field's baseline: {label:?} {value:?}");
    });
}

/// `ui.inspect` gives the rectangle of each bar over the canvas while the bar shows, and null while it does not. A bar over
/// one document is not reported for another, and a bar that the last frame did not draw is not reported before the next frame.
#[test]
fn inspect_gives_the_rectangle_of_each_bar_that_shows() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    on_canvas(&mut app, |rig| {
        // Of the task bar, the Quick Pen toolbar and the Free Transform widget, after the last frame.
        let noted = |rig: &Rig| -> [Option<Rect>; 3] {
            let ctx = rig.fx.ctx().clone();
            let seen = crate::control::inspect(&rig.app(), &ctx);
            [&seen["taskBar"]["rect"], &seen["quickPenToolbar"]["rect"], &seen["freeTransformWidget"]].map(|at| {
                let at: Option<[f32; 4]> = serde_json::from_value(at.clone()).expect("null or [x, y, w, h]");
                at.map(|[x, y, w, h]| Rect::from_min_size(Pos2::new(x, y), vec2(w, h)))
            })
        };
        let reported = |rig: &mut Rig| {
            rig.settle();
            noted(rig)
        };
        // A bar's rectangle is rounded to whole points.
        let same = |a: Rect, b: Rect| (a.min - b.min).length() < 2.0 && (a.max - b.max).length() < 2.0;
        let task_bar = rig.target(BAR).expect("the task bar shows").rect;
        let [task, pen, widget] = reported(rig);
        let task = task.expect("the task bar's rectangle");
        assert!(same(task, task_bar), "{task:?} is not where the task bar shows, {task_bar:?}");
        assert_eq!((pen, widget), (None, None), "their tools are not active");

        rig.app().select_tool("quickPen");
        let toolbar = rig.target("Quick Pen").expect("the toolbar shows").rect;
        let [_, pen, widget] = reported(rig);
        let pen = pen.expect("the toolbar's rectangle");
        assert!(same(pen, toolbar), "{pen:?} is not where the toolbar shows, {toolbar:?}");
        assert_eq!(widget, None, "the Free Transform tool is not active");

        // With nothing selected the button is the widget's, not the task bar's.
        select(&mut rig.app(), &[]);
        rig.app().select_tool("freeTransform");
        let button = rig.target("Perspective Distort").expect("the widget shows").rect;
        let [_, pen, widget] = reported(rig);
        let widget = widget.expect("the widget's rectangle");
        assert!(widget.expand(1.0).contains_rect(button), "{widget:?} does not hold its button, {button:?}");
        assert!(widget.width() < CANVAS_ROOM.x / 2.0, "{widget:?} is the widget and not the canvas");
        assert_eq!(pen, None, "the Quick Pen tool is not active");

        rig.app().run("file.new", json!({"width": 400, "height": 300})).unwrap();
        assert_eq!(noted(rig), [None; 3], "no frame has drawn the new document");
        assert!(reported(rig)[2].is_some(), "the widget shows over the new document");

        for (tool, bar) in [("quickPen", 1), ("freeTransform", 2)] {
            rig.app().select_tool(tool);
            assert!(reported(rig)[bar].is_some(), "{tool}: its bar shows");
            rig.app().ui.screen_mode = 3;
            assert_eq!(reported(rig), [None; 3], "{tool}: Presentation Mode shows no bar");
            rig.app().ui.screen_mode = 0;
            assert_eq!(noted(rig), [None; 3], "{tool}: no frame has drawn a bar since Presentation Mode");
            assert!(reported(rig)[bar].is_some(), "{tool}: its bar shows again after Presentation Mode");
            rig.app().run("app.home", json!({})).unwrap();
            assert_eq!(reported(rig), [None; 3], "{tool}: the Home screen shows no bar");
            rig.app().ui.home = None;
            assert_eq!(noted(rig), [None; 3], "{tool}: no frame has drawn a bar since the Home screen");
            assert!(reported(rig)[bar].is_some(), "{tool}: its bar shows again after the Home screen");
        }
    });
}

/// A bar that comes back when the canvas grows goes below the floating windows, as a bar that first appears does.
#[test]
fn the_task_bar_returns_below_the_windows_when_the_canvas_grows() {
    // One room has no space for floating bars. The other has some space between the scroll bar and the gaps at the
    // canvas's edges, which is less than the bar's height.
    for no_space in [true, false] {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
        let show = |app: &mut VectorcraftApp, ui: &mut Ui| {
            canvas::show(app, ui);
            egui::Area::new(egui::Id::unique("Floating window")).fixed_pos(egui::pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(vec2(6.0, 6.0), egui::Sense::click());
            });
        };
        driven(&mut app, CANVAS_ROOM, show, |rig| {
            let bar = rig.target(BAR).expect("the bar initially shows").rect;
            let short = if no_space { vec2(8.0, 8.0) } else { vec2(CANVAS_ROOM.x, bar.height() + 24.0) };
            rig.fx.room(short);
            assert!(rig.target(BAR).is_none(), "{short:?}: no room for the bar");
            rig.fx.room(CANVAS_ROOM);
            assert!(rig.target(BAR).is_some(), "{short:?}: the bar shows once there is room");
            let floating: Vec<egui::Id> = rig.fx.ctx().memory(|m| {
                m.layer_ids()
                    .filter(|layer| layer.order == egui::Order::Middle && m.areas().visible_last_frame(layer))
                    .map(|layer| layer.id)
                    .collect()
            });
            assert!(floating.len() > 1, "{short:?}: the bar and the window share an order");
            assert_eq!(floating.last(), Some(&egui::Id::unique("Floating window")), "{short:?}: the window is in front");
        });
    }
}

/// A bar brought to the front stays there while a container measures the canvas before each run that shows it: a
/// measuring run does not make the bar count as one that appears again.
#[test]
fn the_task_bar_keeps_its_place_when_the_canvas_is_measured() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    let show = |app: &mut VectorcraftApp, ui: &mut Ui| {
        let (ctx, room) = (ui.ctx().clone(), ui.available_size());
        measure::run(&ctx, || {
            measure_slot(ui, room.x, |unseen| {
                unseen.set_max_height(room.y);
                canvas::show(app, unseen);
            })
        });
        canvas::show(app, ui);
        egui::Area::new(egui::Id::unique("Floating window")).fixed_pos(egui::pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
            ui.allocate_exact_size(vec2(6.0, 6.0), egui::Sense::click());
        });
    };
    driven(&mut app, CANVAS_ROOM, show, |rig| {
        let at = rig.target(BAR).expect("the bar shows").rect.center();
        let bar = rig.fx.ctx().layer_id_at(at).expect("the bar has a layer");
        assert_eq!(bar.order, egui::Order::Middle, "the bar and the window share an order");
        rig.fx.ctx().move_to_top(bar);
        assert!(rig.target(BAR).is_some(), "the bar still shows");
        let front = rig.fx.ctx().memory(|m| m.layer_ids().filter(|layer| layer.order == bar.order && m.areas().visible_last_frame(layer)).last());
        assert_eq!(front, Some(bar), "the bar stays in front of the window");
    });
}

/// The bar's Font Size sets the characters a Type tool selects, one undo step; with type selected it
/// sets every selected type object, as the Character panel's does.
#[test]
fn the_task_bars_font_size_sets_what_the_character_panel_would() {
    let mut app = app();
    let t = edited_type(&mut app, "type");
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    on_canvas(&mut app, |rig| rig.type_into("20 pt", "30"));
    assert_eq!(sizes(&app, t), [("He".to_string(), 30.0), ("llo".to_string(), 20.0)]);
    // Mixed sizes leave the field blank, as in the Character panel.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 5}));
    let blank = on_canvas(&mut app, |rig| !rig.has_text("20 pt") && !rig.has_text("30 pt"));
    assert!(blank, "mixed sizes leave the field blank");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(sizes(&app, t), [("Hello".to_string(), 20.0)]);

    let mut app = self::app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let a = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap());
    let b = id(app.run("text.create", json!({"x": 60, "y": 160, "text": "World", "size": 20})).unwrap());
    select(&mut app, &[a, b]);
    on_canvas(&mut app, |rig| rig.type_into("20 pt", "14"));
    assert_eq!(sizes(&app, a), [("Hello".to_string(), 14.0)]);
    assert_eq!(sizes(&app, b), [("World".to_string(), 14.0)]);
}

/// At a caret, with no characters selected, the bar's Font Size sets the edited type as the Character
/// panel's does, and the characters typed next take it.
#[test]
fn the_task_bars_font_size_at_a_caret_sets_what_is_typed_next() {
    let mut app = app();
    let t = edited_type(&mut app, "type");
    app.session.set_tool_option("select", &json!({"start": 5, "end": 5}));
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(t), 5, 5)), "a caret after the type");
    on_canvas(&mut app, |rig| rig.type_into("20 pt", "30"));
    app.session.tool_typed_text("!", app.view_info()).unwrap();
    assert_eq!(sizes(&app, t), [("Hello!".to_string(), 30.0)]);
}

/// The Type tool's Fill chip makes the Fill active and keeps the type in edit.
#[test]
fn the_type_tools_fill_chip_activates_the_fill() {
    let mut app = app();
    edited_type(&mut app, "type");
    app.session.fill_active = false;
    click(&mut app, "Fill");
    assert!(app.session.fill_active, "the Fill is active");
    assert!(crate::panels::character::text_editing(&app).is_some(), "the type is still edited");
}

/// A click on the Stroke chip brings the Stroke proxy forward and shows Swatches, as a click on the
/// Fill chip does for the Fill proxy.
#[test]
fn the_task_bar_shows_a_stroke_chip_beside_fill() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    app.run("paint.setFill", json!({"ids": [r], "color": "#cc3322"})).unwrap();
    app.run("paint.setStroke", json!({"ids": [r], "color": "#2244cc"})).unwrap();
    app.select_tool("selection");
    select(&mut app, &[r]);
    for (chip, fill_active) in [("Stroke", false), ("Fill", true)] {
        app.run("window.panel.close", json!({"panel": "swatches"})).unwrap();
        assert!(!crate::panel_docking::showing(&app.ui, "swatches"));
        app.session.fill_active = !fill_active;
        click(&mut app, chip);
        assert_eq!(app.session.fill_active, fill_active, "the {chip} proxy is in front");
        assert!(crate::panel_docking::showing(&app.ui, "swatches"), "{chip} shows Swatches");
    }
}

/// An opted-in Task Bar opens the floating palette for the chosen proxy and leaves a closed Swatches panel closed.
#[test]
fn the_task_bar_paint_palette_opens_at_its_chip_when_enabled() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    app.run("paint.setFill", json!({"ids": [r], "color": "#334455"})).unwrap();
    app.run("paint.setStroke", json!({"ids": [r], "color": "#2244cc"})).unwrap();
    app.select_tool("selection");
    select(&mut app, &[r]);
    app.run("window.panel.close", json!({"panel": "swatches"})).unwrap();
    let old: vectorcraft_engine::Prefs = serde_json::from_value(json!({})).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap()["taskBarPaintPopover"], json!(false));
    let old_file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyboardIncrement": 2}}).to_string();
    app.run("prefs.import", json!({"data": old_file})).unwrap();
    assert_eq!(app.run("prefs.get", json!({"key": "keyboardIncrement"})).unwrap(), json!(2.0));
    assert_eq!(app.run("prefs.get", json!({"key": "taskBarPaintPopover"})).unwrap(), json!(false));
    let saved = app.run("prefs.export", json!({})).unwrap()["data"].clone();
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    app.run("prefs.import", json!({"data": saved})).unwrap();
    assert_eq!(app.run("prefs.get", json!({"key": "taskBarPaintPopover"})).unwrap(), json!(false));
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    let restored: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::to_value(&app.session.prefs).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap()["taskBarPaintPopover"], json!(true));
    on_canvas(&mut app, |rig| {
        rig.click("Stroke");
        assert!(!rig.app().session.fill_active);
        assert!(rig.app().ui.paint_popover.is_some());
        assert!(!crate::panel_docking::showing(&rig.app().ui, "swatches"));
        rig.click("Stroke");
        assert!(rig.app().ui.paint_popover.is_none(), "a second click closes the same palette");
        rig.click("Fill");
        assert!(rig.app().session.fill_active);
        assert!(rig.app().ui.paint_popover.is_some());
        rig.click("Red, #ed1c24");
        let (fill, stroke) = crate::panels::current_paints(&rig.app());
        assert_eq!(fill.color().unwrap().to_hex(), "#ed1c24", "the palette recolors the Fill");
        assert_eq!(stroke.color().unwrap().to_hex(), "#2244cc", "the other proxy is unchanged");
    });
}

/// Gradient and Shift-click use the same views as the other Fill and Stroke chips.
#[test]
fn the_task_bar_paint_palette_follows_gradient_and_mixer_choices() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]});
    app.run("paint.setFill", json!({"ids": [r], "gradient": gradient})).unwrap();
    app.select_tool("selection");
    select(&mut app, &[r]);
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        assert!(rig.target("Color stop 1 of 2").is_some(), "the gradient's stop editor opens");
        rig.click_with("Fill", Modifiers::SHIFT);
        assert!(rig.app().ui.paint_popover.is_some(), "the palette stays open in the mixer");
        assert!(rig.target("Color stop 1 of 2").is_none(), "the mixer replaces the stop editor");
        let mixer = rig.target("Color Mixer (Shift-click the chip)").expect("the mixer toggle is shown");
        assert_eq!(rig.fx.tree().toggled_of(mixer.node), Some(craft::behavior::Mixed::Same(true)), "the Color Mixer is selected");
        rig.click("Fill");
        assert!(rig.target("Color stop 1 of 2").is_some(), "a plain click returns to the gradient");
    });
}

/// The floating palette changes the selected characters, keeping both the Type edit and the other characters' color.
#[test]
fn the_task_bar_paint_palette_recolors_only_the_edited_characters() {
    let mut app = app();
    let t = edited_type(&mut app, "type");
    app.session.set_tool_option("select", &json!({"start": 2, "end": 5}));
    let NodeKind::Text(before) = kind(&app, t) else { panic!("text expected") };
    let before = before.runs[0].style.fill.clone();
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        rig.click("Red, #ed1c24");
    });
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(t), 2, 5)));
    let NodeKind::Text(after) = kind(&app, t) else { panic!("text expected") };
    assert_eq!(after.runs.len(), 2);
    assert_eq!(after.runs[0].text, "He");
    assert_eq!(after.runs[0].style.fill, before);
    assert_eq!(after.runs[1].text, "llo");
    assert_eq!(after.runs[1].style.fill.color().unwrap().to_hex(), "#ed1c24");
}

/// Hiding the bar or turning its palette preference off dismisses an open palette instead of reopening it later.
#[test]
fn the_task_bar_paint_palette_closes_when_its_host_goes_away() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    app.select_tool("selection");
    select(&mut app, &[r]);
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("window.taskBar", json!({})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none());
        rig.app().run("window.taskBar", json!({})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none(), "showing the bar does not reopen its palette");
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("app.home", json!({})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none(), "Home dismisses the palette");
        rig.app().ui.home = None;
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none(), "returning to the document does not reopen its palette");
        rig.click("Stroke");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("window.taskBar.actions", json!({"action": "stroke", "visible": false})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none(), "hiding a chip dismisses its own palette");
        rig.app().run("window.taskBar.actions", json!({"action": "stroke", "visible": true})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none());
        rig.click("Stroke");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("prefs.set", json!({"key": "taskBarPaintPopover", "value": false})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none());
        rig.app().run("window.panel.close", json!({"panel": "swatches"})).unwrap();
        rig.click("Stroke");
        assert!(crate::panel_docking::showing(&rig.app().ui, "swatches"), "the normal docked route returns");
    });
}

/// Another document with a visible bar has no palette carried over from the previous document.
#[test]
fn the_task_bar_paint_palette_does_not_follow_other_documents() {
    let mut app = app();
    for index in 0..2 {
        if index != 0 {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        }
        let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
        app.select_tool("selection");
        select(&mut app, &[r]);
    }
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("document.activate", json!({"index": 0})).unwrap();
        assert!(rig.target("Fill").is_some(), "the other document has a visible bar");
        assert!(rig.app().ui.paint_popover.is_none());
        rig.app().run("document.activate", json!({"index": 1})).unwrap();
        assert!(rig.target("Fill").is_some(), "the original bar returns");
        assert!(rig.app().ui.paint_popover.is_none());
    });
}

/// A command that changes the active proxy dismisses a palette hanging from the previous proxy.
#[test]
fn the_task_bar_paint_palette_dismisses_when_the_active_proxy_changes() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    app.run("paint.setFill", json!({"ids": [r], "color": "#334455"})).unwrap();
    app.run("paint.setStroke", json!({"ids": [r], "color": "#2244cc"})).unwrap();
    app.select_tool("selection");
    select(&mut app, &[r]);
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some());
        rig.app().run("paint.toggleActive", json!({"fill": false})).unwrap();
        rig.settle();
        assert!(rig.app().ui.paint_popover.is_none(), "a Fill palette must not edit Stroke");
        rig.click("Stroke");
        rig.click("Red, #ed1c24");
        let (fill, stroke) = crate::panels::current_paints(&rig.app());
        assert_eq!(fill.color().unwrap().to_hex(), "#334455");
        assert_eq!(stroke.color().unwrap().to_hex(), "#ed1c24");
    });
}

/// With two objects selected whose fills and strokes both differ, the Fill and the Stroke chip each show "?" and the
/// Stroke chip keeps its ring, whether or not the chips open their color palette. When only the strokes differ, only the
/// Stroke chip shows "?".
#[test]
fn the_task_bars_mixed_chips_show_a_question_mark_and_the_stroke_keeps_its_ring() {
    use super::panel_harness::{assert_mixed_fill_and_ring, assert_only_the_stroke_mixed};
    let painted = |palettes: bool, second_fill: &str| -> Vec<_> {
        let mut app = app();
        app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": palettes})).unwrap();
        let shapes = two_shapes(&mut app);
        for (shape, fill, stroke) in [(shapes[0], "#cc3322", "#2244cc"), (shapes[1], second_fill, "#22cc44")] {
            app.run("paint.setFill", json!({"ids": [shape], "color": fill})).unwrap();
            app.run("paint.setStroke", json!({"ids": [shape], "color": stroke})).unwrap();
        }
        app.select_tool("selection");
        select(&mut app, &shapes);
        on_canvas(&mut app, |rig| {
            let bar = rig.target(BAR).expect("the bar shows").rect;
            rig.fx.frame_shapes().into_iter().filter(|shape| bar.contains(shape.visual_bounding_rect().center())).collect()
        })
    };
    for palettes in [false, true] {
        let case = format!("palettes {palettes}");
        let both = painted(palettes, "#ffcc00");
        assert_mixed_fill_and_ring(&both, &case);
        assert_only_the_stroke_mixed(&painted(palettes, "#cc3322"), &both, &case);
    }
}

/// An action the bar does not have, a missing one, or a `visible` that is not true, false or null is an
/// error and changes nothing.
#[test]
fn bar_actions_refuse_bad_params() {
    let mut app = app();
    show_action(&mut app, "group", false);
    for p in [json!({"action": "teleport"}), json!({}), json!({"action": 3}), json!({"action": "unite", "visible": "yes"})] {
        assert!(app.run("window.taskBar.actions", p.clone()).is_err(), "{p}");
    }
    let err = app.run("window.taskBar.actions", json!({"action": "teleport"})).unwrap_err();
    assert!(err.contains("imageTrace") && err.contains("shapeProperties"), "{err}");
    assert_eq!(app.ui.task_bar_hidden_actions.iter().map(String::as_str).collect::<Vec<_>>(), ["group"]);
    assert_eq!(crate::menus::checked(&app, "window.taskBar.actions", &json!({"action": "teleport"})), Some(false));
}

/// The actions that are off are kept with the preferences. Ids the bar does not have are dropped, a
/// value that is not a list turns none off, and older preferences without it show every action.
#[test]
fn bar_actions_are_kept_with_the_preferences() {
    let mut app = app();
    show_action(&mut app, "unite", false);
    show_action(&mut app, "recolor", false);
    let mut prefs = serde_json::to_value(&app.ui).unwrap();
    let back: crate::state::UiState = serde_json::from_value(prefs.clone()).unwrap();
    let ids = |ui: &crate::state::UiState| ui.task_bar_hidden_actions.iter().cloned().collect::<Vec<_>>();
    assert_eq!(ids(&back), ["recolor", "unite"]);
    prefs["task_bar_hidden_actions"] = json!(["unite", "teleport", 7, "fill"]);
    assert_eq!(ids(&serde_json::from_value(prefs.clone()).unwrap()), ["fill", "unite"], "ids the bar does not have are dropped");
    prefs["task_bar_hidden_actions"] = json!("unite");
    assert!(ids(&serde_json::from_value(prefs.clone()).unwrap()).is_empty(), "a value that is not a list turns none off");
    prefs.as_object_mut().unwrap().remove("task_bar_hidden_actions");
    assert!(ids(&serde_json::from_value(prefs).unwrap()).is_empty(), "older preferences show every action");
    app.run("window.taskBar.resetActions", json!({})).unwrap();
    assert_eq!(serde_json::to_value(&app.ui).unwrap()["task_bar_hidden_actions"], json!([]), "none off");
}

/// The bar's More Options button, its grip and its menu's rows read in title case, as the rows of the
/// bar's own Bar Actions and the commands Pin and Reset run do, and Pin Bar Position pins the bar.
#[test]
fn more_options_rows_read_as_their_commands() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    on_canvas(&mut app, |rig| {
        assert!(rig.target("Move Bar").is_some(), "the grip");
        rig.click("More Options");
        let (pin, reset) = (command_title("window.taskBar.pin"), command_title("window.taskBar.reset"));
        for row in ["Hide Bar", pin, reset] {
            assert!(rig.target(row).is_some(), "More Options lists {row}");
        }
        rig.click(pin);
    });
    assert!(app.ui.task_bar_place.place.pinned, "Pin Bar Position pins the bar");
}

/// The bar's edge is the framework's accent edge: one outline in the accent border color on the floating surface's
/// corners, in place of the surface's own border.
#[test]
fn the_bar_is_outlined_in_the_accent_on_its_surface() {
    use craft::theme::Tokens;
    use craft::ui::runtime::env::Env;
    use craft::ui::style::{UiTokens, rgba_color};

    let mut tokens = None;
    crate::testing::ui_context().run_ui(Default::default(), |ui| tokens = Some(Tokens::clone(Env::of(ui).tokens.tokens()))).textures_delta.clear();
    let tokens = tokens.expect("the frame ran");
    let accent = rgba_color(tokens.color.accent.border);
    let corners = UiTokens::corner(tokens.shape.radius.window);
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let ids = two_shapes(&mut app);
    select(&mut app, &ids);
    let (bar, outlines) = on_canvas(&mut app, |rig| {
        let bar = rig.target(BAR).expect("the bar shows").rect;
        let around = |r: Rect| r.expand(1.0).contains_rect(bar) && bar.expand(1.0).contains_rect(r);
        let outlines: Vec<_> = rig
            .fx
            .frame_shapes()
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(drawn) if drawn.stroke.width > 0.0 && around(drawn.rect) => {
                    Some((drawn.rect, drawn.stroke.color, drawn.corner_radius))
                }
                _ => None,
            })
            .collect();
        (bar, outlines)
    });
    assert!(corners.nw > 0, "the floating surface has rounded corners: {corners:?}");
    let edged = outlines.iter().find(|o| o.1 == accent).unwrap_or_else(|| panic!("the bar at {bar:?} has an accent outline: {outlines:?}"));
    assert_eq!(edged.2, corners, "the accent outline takes the floating surface's corners");
    // The outline lies on the bar's surface rect, which the surface rounds to whole pixels.
    let off = (edged.0.min - bar.min).abs().max_elem().max((edged.0.max - bar.max).abs().max_elem());
    assert!(off <= 0.5, "the accent outline {:?} lies on the bar's surface {bar:?}, off by {off}", edged.0);
    assert_eq!(outlines.len(), 1, "the accent outline replaces the surface's own border, so the bar has one edge: {outlines:?}");
}

/// The Contextual Task Bar's Shape Properties popover anchors to its Shape Properties button rather than opening
/// on the left side of the window.
#[test]
fn the_task_bar_shape_properties_popover_anchors_to_its_button() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 240, "y": 120, "width": 120, "height": 80, "radius": 10})).unwrap());
    select(&mut app, &[rect]);
    on_canvas(&mut app, |rig| {
        let button = rig.target("Shape Properties").expect("Shape Properties button");
        assert!(button.rect.left() > 100.0, "taskbar button {:?} sits past the left edge", button.rect);
        rig.click("Shape Properties");
        let headings = rig.painted("Rectangle Properties:");
        assert_eq!(headings.len(), 1, "Rectangle Properties heading appears once: {headings:?}");
        let heading = headings[0];
        assert!(
            heading.bottom() <= button.rect.top() + 2.0 || heading.top() >= button.rect.bottom() - 2.0,
            "popover {heading:?} opens above or below {:?}",
            button.rect
        );
        assert!(
            (heading.center().x - button.rect.center().x).abs() < 200.0 && heading.left() > 40.0,
            "popover {heading:?} anchors horizontally near {:?}, not on the left side",
            button.rect
        );
    });
}

/// On a canvas too narrow for its row, the bar for selected point type wraps inside the canvas: it stays clear of
/// both scroll bars and keeps a gap from the canvas's left edge. The bar for a selection larger than the view, at
/// the bottom of the canvas, stays above the horizontal scroll bar.
#[test]
fn the_task_bar_stays_clear_of_the_scroll_bars_and_the_canvas_edge() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let t = id(app.run("text.create", json!({"x": 60, "y": 120, "text": "Hello", "size": 20})).unwrap());
    let large = id(app.run("shape.rectangle", json!({"x": -3000, "y": -3000, "width": 6000, "height": 6000})).unwrap());
    for (case, selected) in [("point type", t), ("a rectangle larger than the view", large)] {
        select(&mut app, &[selected]);
        let (bar, vertical, horizontal) = driven(
            &mut app,
            vec2(520.0, 600.0),
            |app, ui| {
                canvas::show(app, ui);
            },
            |rig| {
                let bar = rig.target(BAR).expect("the bar shows").rect;
                let vertical = rig.target("Vertical scroll bar").expect("the vertical scroll bar shows").rect;
                let horizontal = rig.target("Horizontal scroll bar").expect("the horizontal scroll bar shows").rect;
                (bar, vertical, horizontal)
            },
        );
        assert!(bar.right() <= vertical.left(), "{case}: the bar {bar:?} reaches over the vertical scroll bar {vertical:?}");
        assert!(bar.bottom() <= horizontal.top(), "{case}: the bar {bar:?} reaches over the horizontal scroll bar {horizontal:?}");
        assert!(bar.left() > horizontal.left(), "{case}: the bar {bar:?} touches the canvas's left edge at {}", horizontal.left());
    }
}

/// Floating controls disappear when the scroll bars leave no canvas area and return after the canvas grows.
#[test]
fn floating_controls_return_after_the_canvas_has_no_usable_area() {
    for (tool, control) in
        [("selection", BAR), ("quickPen", "Quick Pen"), ("contour", "Bake"), ("freeTransform", "Perspective Distort"), ("dimension", "Tool Options…")]
    {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
        app.select_tool(tool);
        // With nothing selected these controls are the widget's and the strip's own, not the Contextual Task Bar's.
        if matches!(tool, "freeTransform" | "dimension") {
            select(&mut app, &[]);
        }
        on_canvas(&mut app, |rig| {
            assert!(rig.target(control).is_some(), "{tool}: the control initially shows");
            rig.fx.room(vec2(8.0, 8.0));
            assert!(rig.target(control).is_none(), "{tool}: no control reaches into the scroll bar strips");
            rig.fx.room(CANVAS_ROOM);
            assert!(rig.target(control).is_some(), "{tool}: the control returns when there is room again");
        });
    }
}
