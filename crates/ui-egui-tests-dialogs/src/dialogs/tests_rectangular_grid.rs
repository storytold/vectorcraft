//! Rectangular Grid click-to-size flow, from canvas dispatch through the hosted dialog.
//! All geometry here is original, synthetic test data. The host helpers below are shared by the
//! other Tool Options dialogs' tests.

use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::{HeldOk, OpenDialog, dialog_id};
use craft::ui::shell::WindowDialogs;
use craft_geom::{PathData, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/dialogs/tests_rectangular_grid.rs");

/// Press Cancel on the dialog of `kind`.
fn cancel_of(app: &mut VectorcraftApp, kind: &str) {
    let (host, ctx) = host(app);
    host.with(|h| h.cancel_by_id(&ctx, dialog_id(kind)));
    super::host::pump(app, &ctx);
}

fn field(app: &mut VectorcraftApp, key: &str) -> Value {
    field_of(app, KIND, key)
}

fn values(app: &mut VectorcraftApp, width: Value, height: Value, rows: Value, columns: Value) {
    for (key, value) in [("width", width), ("height", height), ("rows", rows), ("columns", columns)] {
        set(app, key, value);
    }
}

fn confirm(app: &mut VectorcraftApp) -> NodeId {
    confirm_of(app, KIND)
}

/// Independent coordinate oracle: one closed outer frame at the bottom, then the interior
/// dividers the counts mean.
fn assert_grid(app: &VectorcraftApp, id: NodeId, bounds: Rect, rows: u32, columns: u32) {
    let paths = paths(app, id);
    assert_eq!(paths.len(), (rows + columns + 1) as usize);
    let mut remaining = paths.iter();
    assert_path(
        remaining.next().unwrap(),
        &[Point::new(bounds.x0, bounds.y0), Point::new(bounds.x1, bounds.y0), Point::new(bounds.x1, bounds.y1), Point::new(bounds.x0, bounds.y1)],
        true,
    );
    for i in 1..=rows {
        let y = bounds.y0 + bounds.height() * f64::from(i) / f64::from(rows + 1);
        assert_path(remaining.next().unwrap(), &[Point::new(bounds.x0, y), Point::new(bounds.x1, y)], false);
    }
    for i in 1..=columns {
        let x = bounds.x0 + bounds.width() * f64::from(i) / f64::from(columns + 1);
        assert_path(remaining.next().unwrap(), &[Point::new(x, bounds.y0), Point::new(x, bounds.y1)], false);
    }
    assert!(remaining.next().is_none());
}

struct Snapshot {
    doc: Arc<Document>,
    selected: Vec<NodeId>,
    prefs: Value,
    options: Value,
    undo: usize,
    redo: usize,
    journal: vectorcraft_engine::Journal,
    dirty: bool,
}

impl Snapshot {
    fn take(app: &VectorcraftApp) -> Self {
        let state = app.session.doc().unwrap();
        Self {
            doc: state.doc.clone(),
            selected: state.selection.objects.clone(),
            prefs: app.session.prefs.to_json(),
            options: app.session.tool_options_of(KIND),
            undo: state.history.undo.len(),
            redo: state.history.redo.len(),
            journal: app.session.journal.clone(),
            dirty: state.is_dirty(),
        }
    }

    fn assert_unchanged(&self, app: &VectorcraftApp) {
        let state = app.session.doc().unwrap();
        assert_eq!(state.doc, self.doc, "the document, including allocated ids, stays unchanged");
        assert_eq!(state.selection.objects, self.selected);
        assert_eq!(app.session.prefs.to_json(), self.prefs);
        assert_eq!(app.session.tool_options_of(KIND), self.options);
        assert_eq!((state.history.undo.len(), state.history.redo.len()), (self.undo, self.redo));
        assert_eq!(app.session.journal, self.journal);
        assert_eq!(state.is_dirty(), self.dirty);
        assert!(!app.session.in_interaction());
    }
}

/// The box's reference point sits on the click: the center for 4, so a wider box grows both ways.
#[test]
fn rectangular_grid_reference_locator_reanchors_to_the_click() {
    for (width, height, expected) in [(100, 100, Rect::new(50.0, 50.0, 150.0, 150.0)), (200, 100, Rect::new(0.0, 50.0, 200.0, 150.0))] {
        let mut app = app();
        click(&mut app, Point::new(100.0, 100.0));
        assert_eq!(field(&mut app, "reference"), json!(0));
        set(&mut app, "reference", json!(4));
        values(&mut app, json!(width), json!(height), json!(5), json!(5));
        let id = confirm(&mut app);
        assert_grid(&app, id, expected, 5, 5);
    }
}

#[test]
fn rectangular_grid_canvas_click_opens_the_dialog_with_saved_counts_and_point_defaults() {
    let mut app = app();
    saved_counts(&mut app, 7, 3);
    app.run("document.setUnits", json!({"units": "mm"})).unwrap();
    let before = Snapshot::take(&app);
    click(&mut app, Point::new(137.25, 86.5));
    before.assert_unchanged(&app);
    assert_eq!((field(&mut app, "x"), field(&mut app, "y")), (json!(137.25), json!(86.5)));
    assert_eq!((field(&mut app, "width"), field(&mut app, "height")), (json!(100.0), json!(100.0)));
    assert_eq!((field(&mut app, "rows"), field(&mut app, "columns")), (json!(7), json!(3)));
    let id = confirm(&mut app);
    assert_grid(&app, id, Rect::new(137.25, 86.5, 237.25, 186.5), 7, 3);
}

#[test]
fn rectangular_grid_creates_exact_dividers_as_one_undo_redo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 12, "y": 18, "width": 9, "height": 11})).unwrap();
    let before = Snapshot::take(&app);
    click(&mut app, Point::new(125.0, 75.0));
    values(&mut app, json!(120), json!(60), json!(2), json!(3));
    let id = confirm(&mut app);
    assert_grid(&app, id, Rect::new(125.0, 75.0, 245.0, 135.0), 2, 3);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![id]);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before.undo + 1);
    assert_eq!(app.session.journal.last().unwrap().0, "shape.rectangularGrid");
    assert_eq!(app.session.journal.len(), before.journal.len() + 1);
    let created = app.session.doc().unwrap().doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before.doc);
    assert_eq!(app.session.doc().unwrap().selection.objects, before.selected);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before.undo);
    let saved = json!({"rows": 2, "columns": 3, "rowSkew": 0.0, "columnSkew": 0.0, "frame": true, "fill": false, "width": 120.0, "height": 60.0, "reference": 0});
    assert_eq!(app.session.tool_options_of(KIND), saved, "undo does not undo the saved tool settings");
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, created);
    assert_grid(&app, id, Rect::new(125.0, 75.0, 245.0, 135.0), 2, 3);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before.undo + 1);
}

#[test]
fn rectangular_grid_cancel_discards_edits_and_reopens_from_saved_values() {
    let mut app = app();
    saved_counts(&mut app, 2, 8);
    // A pending redo must survive opening, editing and cancelling the size dialog.
    app.run("shape.rectangle", json!({"x": 5, "y": 6, "width": 7, "height": 8})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let before = Snapshot::take(&app);
    click(&mut app, Point::new(111.0, 147.0));
    values(&mut app, json!(18), json!(30), json!(9), json!(1));
    cancel_of(&mut app, KIND);
    assert!(!is_open(&app, KIND));
    before.assert_unchanged(&app);
    click(&mut app, Point::new(209.0, 173.0));
    assert_eq!((field(&mut app, "x"), field(&mut app, "y")), (json!(209.0), json!(173.0)));
    assert_eq!((field(&mut app, "width"), field(&mut app, "height")), (json!(100.0), json!(100.0)));
    assert_eq!((field(&mut app, "rows"), field(&mut app, "columns")), (json!(2), json!(8)));
    cancel_of(&mut app, KIND);
    before.assert_unchanged(&app);
}

#[test]
fn rectangular_grid_perspective_click_projects_each_anchor_and_is_one_undo_step() {
    let mut app = app();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    app.run("perspective.grid.set", json!({"snap": false})).unwrap();
    app.run("perspective.plane.set", json!({"plane": "right"})).unwrap();
    let grid = PerspectiveGrid::effective(&app.session.doc().unwrap().doc);
    let at = grid.to_page(Plane::Right, Point::new(65.0, 85.0)).unwrap();
    let map = grid.size_homography(Plane::Right, at, false).unwrap();
    let before = Snapshot::take(&app);
    click(&mut app, at);
    values(&mut app, json!(96), json!(54), json!(1), json!(2));
    let id = confirm(&mut app);
    let expected = [
        vec![at, Point::new(at.x + 96.0, at.y), Point::new(at.x + 96.0, at.y + 54.0), Point::new(at.x, at.y + 54.0)],
        vec![Point::new(at.x, at.y + 27.0), Point::new(at.x + 96.0, at.y + 27.0)],
        vec![Point::new(at.x + 32.0, at.y), Point::new(at.x + 32.0, at.y + 54.0)],
        vec![Point::new(at.x + 64.0, at.y), Point::new(at.x + 64.0, at.y + 54.0)],
    ];
    let actual = paths(&app, id);
    assert_eq!(actual.len(), expected.len());
    for (index, (path, points)) in actual.iter().zip(expected).enumerate() {
        let projected: Vec<Point> = points.into_iter().map(|p| map.apply(p).unwrap()).collect();
        assert_path(path, &projected, index == 0);
    }
    let state = app.session.doc().unwrap();
    assert_eq!(PerspectiveGrid::effective(&state.doc).attachment_of(&state.doc, id), Some((Plane::Right, 0.0)));
    assert_eq!(state.history.undo.len(), before.undo + 1);
    let (command, params) = app.session.journal.last().unwrap();
    assert_eq!(command, "perspective.draw");
    assert_eq!(params["command"], json!("shape.rectangularGrid"));
    assert_eq!(app.session.journal.len(), before.journal.len() + 1);
    let created = state.doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before.doc);
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, created);
}

/// A refused creation saves no options and keeps the dialog open with the reason.
#[test]
fn rectangular_grid_failed_creation_does_not_save_counts() {
    let mut app = app();
    saved_counts(&mut app, 2, 3);
    let layer = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.setProps", json!({"ids": [layer.0], "locked": true})).unwrap();
    let before = Snapshot::take(&app);
    click(&mut app, Point::new(30.0, 40.0));
    values(&mut app, json!(120), json!(60), json!(7), json!(8));
    assert!(try_confirm(&mut app, KIND).is_err());
    assert!(is_open(&app, KIND), "a refusal keeps the dialog open");
    assert_eq!(app.session.tool_options_of(KIND), before.options);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before.undo);
}

/// The Tool Options requests in docs/control-protocol.md that the test sends.
const CONTROL_TOOL_OPTIONS: [&str; 2] =
    ["the dialog its click opens (kind = the tool id) without `x` and `y`", "whose `ui.dialog.confirm` runs `tool.setOption {tool, values}`"];

/// The Tool Options of the Line Segment, Arc and grid tools as docs/control-protocol.md describes them, answered
/// with requests sent as an agent sends them: the dialog's key is the tool id, it lists no `x` and `y`, and confirm
/// sets the tool's options.
#[test]
fn the_documented_tool_options_requests_set_the_tool_options() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_TOOL_OPTIONS);
    for (tool, field, value) in
        [("lineSegment", "length", json!(42.0)), ("arc", "lengthX", json!(30.0)), (KIND, "rows", json!(7)), ("polarGrid", "concentric", json!(3))]
    {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        app.run("tool.options", json!({"tool": tool})).unwrap();
        super::tests::frame(&mut app, vec![]);
        let ctx = app.ui_ctx().clone().expect("the app has a window");
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("Tool Options is listed");
        assert_eq!(listed["key"], tool, "{listed}");
        for absent in ["x", "y", "__toolOptions"] {
            assert!(listed["fields"].get(absent).is_none(), "{tool} Tool Options lists no `{absent}`: {listed}");
        }
        for (method, params) in [("ui.dialog.set", json!({"field": field, "value": value})), ("ui.dialog.confirm", json!({}))] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{tool}: {method} {params} is refused: {r}");
        }
        assert!(!is_open(&app, tool), "{tool} Tool Options closes");
        assert_eq!(app.session.tool_options_of(tool)[field].as_f64(), value.as_f64(), "{tool}: confirm sets `{field}`");
    }
}

/// The reference point of the Arc and grid tools' Tool Options in docs/control-protocol.md.
const CONTROL_TOOL_REFERENCE: [&str; 1] = ["the arc's and the grids' `reference` is an index from 0 to 8, row by row from the top left"];

/// The Arc and grid Tool Options list `reference` as the documented index, and confirm keeps the index set.
#[test]
fn the_documented_tool_options_reference_is_an_index() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_TOOL_REFERENCE);
    for tool in ["arc", KIND, "polarGrid"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        app.run("tool.setOption", json!({"tool": tool, "values": {"reference": 2}})).unwrap();
        app.run("tool.options", json!({"tool": tool})).unwrap();
        super::tests::frame(&mut app, vec![]);
        let ctx = app.ui_ctx().clone().expect("the app has a window");
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("Tool Options is listed");
        assert_eq!(listed["fields"]["reference"], json!(2), "{tool} Tool Options lists the saved reference index: {listed}");
        for (method, params) in [("ui.dialog.set", json!({"field": "reference", "value": 8})), ("ui.dialog.confirm", json!({}))] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{tool}: {method} {params} is refused: {r}");
        }
        assert_eq!(app.session.tool_options_of(tool)["reference"], json!(8), "{tool}: confirm keeps the bottom right");
    }
}

/// The Arc and grid Tool Options refuse a `reference` that is not an index from 0 to 8, and confirm keeps the one before.
#[test]
fn tool_options_refuse_a_reference_that_is_not_an_index() {
    for tool in ["arc", KIND, "polarGrid"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        app.run("tool.setOption", json!({"tool": tool, "values": {"reference": 2}})).unwrap();
        app.run("tool.options", json!({"tool": tool})).unwrap();
        super::tests::frame(&mut app, vec![]);
        for value in [json!("bottomRight"), json!(9), json!(-1), json!(4.5), json!(null)] {
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "reference", "value": value}));
            assert_eq!(r["error"], format!("`reference` can't take {value}"), "{tool}: {r}");
            assert_eq!(super::tests::num(&app, "reference"), 2.0, "{tool}: {value} leaves the reference as it was");
        }
        let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
        assert_eq!(r["ok"], true, "{tool}: {r}");
        assert_eq!(app.session.tool_options_of(tool)["reference"], json!(2), "{tool}: confirm keeps the top right");
    }
}
