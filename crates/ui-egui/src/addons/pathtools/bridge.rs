//! Smooth Bridge in the interface: its dialog (the arcs' radius as a percentage of the smaller
//! circle's radius, or with Constant Gap that radius plus a gap; the reach, unavailable with two
//! circles selected; Keep Originals), which previews on the canvas and runs
//! `addon.pathtools.bridge` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

/// The command.
pub const COMMAND: &str = "addon.pathtools.bridge";
/// The radius the command takes (%), and its default.
const RADII: std::ops::RangeInclusive<f64> = 1.0..=1000.0;
const RADIUS: f64 = 100.0;
/// The gap the command takes (pt), and the dialog's first one.
const GAPS: std::ops::RangeInclusive<f64> = 0.0..=1000.0;
const GAP: f64 = 4.0;
/// The reach the command takes (pt), and its default.
const REACHES: std::ops::RangeInclusive<f64> = 0.0..=10000.0;
const REACH: f64 = 10.0;

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The command's parameters from the dialog's fields: the radius, or with Constant Gap the gap.
fn params(fields: &DialogFields) -> Value {
    let (reach, keep) = (fields.number("reach").unwrap_or(REACH), fields.bool("keepOriginals").unwrap_or(false));
    if fields.bool("constantGap").unwrap_or(false) {
        json!({ "gap": fields.number("gap").unwrap_or(GAP), "reach": reach, "keepOriginals": keep })
    } else {
        json!({ "radius": fields.number("radius").unwrap_or(RADIUS), "reach": reach, "keepOriginals": keep })
    }
}

/// Opens Smooth Bridge's dialog on the command's defaults.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The reach applies to three or more circles; two are bridged at any distance. Counted once, before a preview
    // replaces the selection with its result, with a selected group counting the objects inside it.
    let many = app.session.doc().map(|doc| members(&doc.doc, &doc.selection.objects) > 2).unwrap_or(true);
    let fields = DialogFields::from_pairs([
        ("radius", FieldValue::Number(RADIUS)),
        ("constantGap", FieldValue::Bool(false)),
        ("gap", FieldValue::Number(GAP)),
        ("reach", FieldValue::Number(REACH)),
        ("keepOriginals", FieldValue::Bool(false)),
        ("many", FieldValue::Bool(many)),
    ]);
    let lengths = general_lengths(app);
    dialogs::open(app, &SPEC, fields, move |fields| {
        let rows = vec![
            Param::new("constantGap", tl!("Constant Gap"), ParamKind::bool(false)),
            Param::number("gap", tl!("Gap:"), GAP, 1.0, 2)
                .length(lengths)
                .bounds(Some(*GAPS.start()), Some(*GAPS.end()))
                .visible_when("constantGap", FieldValue::Bool(true)),
            Param::number("radius", tl!("Radius:"), RADIUS, 1.0, 0)
                .unit(UnitKind::Percent)
                .bounds(Some(*RADII.start()), Some(*RADII.end()))
                .visible_when("constantGap", FieldValue::Bool(false)),
            Param::number("reach", tl!("Reach:"), REACH, 1.0, 2)
                .length(lengths)
                .bounds(Some(*REACHES.start()), Some(*REACHES.end()))
                .enabled_when("many", FieldValue::Bool(true)),
            Param::new("keepOriginals", tl!("Keep Originals"), ParamKind::bool(false)),
        ];
        ParamDialog::new(COMMAND, tl!("Smooth Bridge"), rows).previews(true).values(Bind::bound(fields))
    })
}

/// How many objects the command bridges for objects `ids`: each one, or for a group (a clipping group excepted) the
/// objects inside it, at any depth; an object given twice, or with its group, counts once.
fn members(doc: &vectorcraft_doc::Document, ids: &[vectorcraft_doc::NodeId]) -> usize {
    fn visit(n: &vectorcraft_doc::Node, out: &mut std::collections::BTreeSet<vectorcraft_doc::NodeId>) {
        match &n.kind {
            vectorcraft_doc::NodeKind::Group { children, clip: false } => children.iter().for_each(|c| visit(c, out)),
            _ => {
                out.insert(n.id);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for n in ids.iter().filter_map(|&id| doc.node(id)) {
        visit(n, &mut out);
    }
    out.len()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_engine::Session;

    use crate::addons::dialogs::tests::{confirm, dialog_id, frame, read, set};
    use crate::{VectorcraftApp, menus};

    fn circle(app: &mut VectorcraftApp, x: f64, r: f64) -> u64 {
        app.run("shape.ellipse", json!({"x": x - r, "y": 100.0 - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].as_u64().unwrap()
    }

    fn bridge_app(xs: &[f64]) -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = xs.iter().map(|&x| circle(&mut app, x, 10.0)).collect();
        app.run("select.set", json!({"ids": ids})).unwrap();
        app
    }

    fn geometry(app: &VectorcraftApp) -> Vec<vectorcraft_doc::NodeKind> {
        app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|node| node.kind.clone()).collect()
    }

    fn type_number(panel: &mut crate::tests::panel_harness::Panel, label: &str, text: &str) {
        panel.click(label);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
    }

    #[test]
    fn real_bridge_controls_change_the_preview_and_confirmed_geometry() {
        use crate::tests::panel_harness::Panel;

        let mut panel = Panel::new(bridge_app(&[100.0, 124.0]), crate::tests::picks::dialogs);
        let before = panel.app().session.doc().unwrap().history.undo.len();
        menus::invoke(&mut panel.app(), super::COMMAND, Value::Null);
        panel.frame();
        assert!(!panel.enabled("Reach"), "two circles can be bridged at any distance");
        panel.click("Keep Originals");
        type_number(&mut panel, "Radius", "150");
        let id = dialog_id(&panel.app());
        assert_eq!(read(&panel.app(), id, |f| f.number("radius")), Some(150.0));
        let mut expected = bridge_app(&[100.0, 124.0]);
        expected.session.execute(super::COMMAND, &json!({"radius": 150, "keepOriginals": true})).unwrap();
        assert_eq!(geometry(&panel.app()), geometry(&expected));
        assert_eq!(geometry(&panel.app()).len(), 3, "both circles stay beside the bridge");

        panel.click("Constant Gap");
        type_number(&mut panel, "Gap", "6");
        let params = read(&panel.app(), id, super::params);
        assert_eq!(params, json!({"gap": 6.0, "reach": 10.0, "keepOriginals": true}));
        let mut expected = bridge_app(&[100.0, 124.0]);
        expected.session.execute(super::COMMAND, &params).unwrap();
        let preview = geometry(&panel.app());
        assert_eq!(preview, geometry(&expected));
        panel.click("OK");
        panel.frame();
        assert_eq!(geometry(&panel.app()), preview);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), before + 1);
        assert!(!panel.app().any_dialog_open());
    }

    #[test]
    fn real_bridge_reach_edit_reaches_the_command_and_cancel_restores_the_originals() {
        use crate::tests::panel_harness::Panel;

        let mut panel = Panel::new(bridge_app(&[100.0, 124.0, 148.0, 300.0]), crate::tests::picks::dialogs);
        let original = geometry(&panel.app());
        menus::invoke(&mut panel.app(), super::COMMAND, Value::Null);
        panel.frame();
        assert!(panel.enabled("Reach"));
        type_number(&mut panel, "Reach", "5");
        let id = dialog_id(&panel.app());
        let params = read(&panel.app(), id, super::params);
        assert_eq!(params["reach"], 5.0);
        let mut expected = bridge_app(&[100.0, 124.0, 148.0, 300.0]);
        expected.session.execute(super::COMMAND, &params).unwrap();
        assert_eq!(geometry(&panel.app()), geometry(&expected));
        panel.click("Cancel");
        panel.frame();
        assert_eq!(geometry(&panel.app()), original);
    }

    #[test]
    fn reach_counts_the_circles_inside_a_selected_group() {
        use crate::tests::panel_harness::Panel;

        for (xs, many) in [(&[100.0, 124.0][..], false), (&[100.0, 124.0, 148.0][..], true)] {
            let mut app = bridge_app(xs);
            let ids: Vec<u64> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
            let group = app.run("object.group", json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [group]})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            menus::invoke(&mut panel.app(), super::COMMAND, Value::Null);
            panel.frame();
            assert_eq!(panel.enabled("Reach"), many, "{} circles in the group", xs.len());
            panel.click("OK");
            panel.frame();
            let inside = panel.app().session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap().len();
            assert_eq!(inside, 1, "the circles in the group became one shape");
        }
        // A group of two circles selected together with one of them: still two circles.
        let mut app = bridge_app(&[100.0, 124.0]);
        let ids: Vec<u64> = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let group = app.run("object.group", json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [group, ids[0]]})).unwrap();
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 2);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        menus::invoke(&mut panel.app(), super::COMMAND, Value::Null);
        panel.frame();
        assert!(!panel.enabled("Reach"), "a circle selected with its group counts once");
    }

    #[test]
    fn constant_gap_shows_the_gap_and_bridges_many_circles_within_reach() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        // Three circles 4 apart in a row and one far off.
        let ids: Vec<u64> = [100.0, 124.0, 148.0, 300.0].iter().map(|&x| circle(&mut app, x, 10.0)).collect();
        app.run("select.set", json!({ "ids": ids })).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        set(&app, dialog, "constantGap", json!(true));
        // A preview leaves two objects selected (one shape and the far circle); Reach stays available for the
        // four circles the command still bridges.
        frame(&mut app);
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 2, "previewed");
        let (many, params) = read(&app, dialog, |fields| (fields.bool("many"), (super::SPEC.params)(fields)));
        assert_eq!(many, Some(true), "Reach available for four circles");
        assert_eq!(params, json!({"gap": 4.0, "reach": 10.0, "keepOriginals": false}), "the gap, not the radius");
        assert!(confirm(&app, dialog), "OK is on");
        frame(&mut app);
        let top: Vec<u64> = app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
        assert_eq!(top, [ids[2], ids[3]], "one shape in the topmost joined circle's place, and the far circle");
    }

    #[test]
    fn the_status_line_says_why_an_ellipse_is_refused() {
        use crate::tests::panel_harness::Panel;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let a = circle(&mut app, 100.0, 10.0);
        let oval = app.run("shape.ellipse", json!({"x": 130, "y": 90, "width": 20, "height": 21})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a, oval]})).unwrap();
        let original = geometry(&app);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        let before = panel.app().session.doc().unwrap().history.undo.len();
        menus::invoke(&mut panel.app(), super::COMMAND, Value::Null);
        panel.frame();
        let why = "an ellipse whose width and height differ is not a circle";
        assert!(panel.app().ui.status.contains(why), "the preview's refusal: {}", panel.app().ui.status);
        panel.click("OK");
        panel.frame();
        assert!(panel.app().ui.status.contains(why), "OK's refusal: {}", panel.app().ui.status);
        assert_eq!(geometry(&panel.app()), original);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), before, "no undo step");
    }
}
