use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use craft::automation::{ControlRequest, Reply};

use super::{handle, inspect};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/control/tests.rs");

/// `ui.inspect` and `ui.docking` show a hidden library whose file is at the top of the file system
/// (`/b.svg`) as `loaded/b.svg`, with its separator.
#[test]
fn a_hidden_library_at_the_top_of_the_file_system_keeps_its_shown_id() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let panel = "library:swatches:loaded//b.svg".to_string();
    app.ui.color_guide_limit = "loaded//b.svg".to_string();
    app.ui.open_panel = Some(panel);
    let root = crate::tests_folder::Folder::new("top-level-library");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let (inspected, docking) = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        (input_request(&mut app, "ui.inspect", json!({})), input_request(&mut app, "ui.docking", json!({})))
    });
    assert_eq!(inspected["result"]["ui"]["color_guide_limit"], "loaded/b.svg", "{inspected}");
    assert_eq!(inspected["result"]["ui"]["open_panel"], "library:swatches:loaded/b.svg", "{inspected}");
    assert_eq!(docking["result"]["flyout"], "library:swatches:loaded/b.svg", "{docking}");
}

/// `ui.inspect` shows a recovery folder outside the read root that the status text names (a failed
/// recovery copy) by its folder name, also in the paths under it: the folder in use, and one a
/// failure named before the preference moved on. A readable one stays.
#[test]
fn a_recovery_folder_outside_the_read_root_is_hidden_in_the_status() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.recovery.set_default_folder(Some("/outside/recovery".into()));
    let root = crate::tests_folder::Folder::new("recovery-status");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let inspect = |app: &mut VectorcraftApp, status: String| {
        app.ui.status = status;
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || input_request(app, "ui.inspect", json!({})));
        reply["result"]["ui"]["status"].clone()
    };
    let status = "Couldn't save recovery data: /outside/recovery/a-1 is not a folder. Copies go to /outside/recovery".to_string();
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: recovery/a-1 is not a folder. Copies go to recovery");
    let inside = root.as_path().join("copies").to_string_lossy().into_owned();
    app.session.prefs.recovery_folder = inside.clone();
    app.recovery.named = vec!["/outside/earlier".into()];
    assert_eq!(inspect(&mut app, "Copies go to /outside/earlier".into()), "Copies go to earlier");
    assert_eq!(inspect(&mut app, format!("Copies go to {inside}")), json!(format!("Copies go to {inside}")));
}

/// `ui.inspect` shows a file on the way to a recovery folder outside the read root, which a failed
/// recovery copy names, by its name, and a missing folder on the way too. A path that only begins or
/// only ends with a folder on the way stays.
#[test]
fn a_file_on_the_way_to_a_recovery_folder_outside_the_read_root_is_hidden_in_the_status() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let outside = crate::tests_folder::Folder::new("recovery-in-the-way");
    let file = outside.file("private", b"a file");
    let folder = std::path::Path::new(&file).join("recovery").to_string_lossy().into_owned();
    app.session.recovery.set_default_folder(Some(folder));
    let root = crate::tests_folder::Folder::new("recovery-in-the-way-root");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let inspect = |app: &mut VectorcraftApp, status: String| {
        app.ui.status = status;
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || input_request(app, "ui.inspect", json!({})));
        reply["result"]["ui"]["status"].clone()
    };
    let status = format!("Couldn't save recovery data: {file} is not a folder");
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: private is not a folder");
    let missing = outside.join("gone");
    let folder = missing.join("recovery").to_string_lossy().into_owned();
    app.session.recovery.set_default_folder(Some(folder));
    let status = format!("Couldn't save recovery data: couldn't make {}", missing.display());
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: couldn't make gone");
    let under = format!("Copies go near {}", outside.join("other.svg").display());
    assert_eq!(inspect(&mut app, under.clone()), json!(under));
    let longer = format!("Copies go near /work{}", missing.display());
    assert_eq!(inspect(&mut app, longer.clone()), json!(longer));
}

/// A request whose params are not an object is refused with the kind of value they are, and none of
/// their content, for the app's own commands, the engine's, and a save or an export; null params
/// stay none given.
#[test]
fn requests_refuse_params_that_are_not_an_object() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let preview = app.ui.image_trace_preview;
    for method in ["engine.execute", "ui.menu.invoke"] {
        for (id, params, got) in [("imageTrace.preview", json!("off"), "a string"), ("prefs.reset", json!(["General"]), "an array")] {
            let r = input_request(&mut app, method, json!({"command": id, "params": params}));
            let refused = format!("invalid parameters for `{id}`: the params must be an object, not {got}");
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method}");
        }
    }
    assert_eq!(app.ui.image_trace_preview, preview, "the preview does not toggle");
    assert_eq!(app.session.execute("prefs.get", &json!({"key": "usePreviewBounds"})).unwrap(), json!(true), "nothing is reset");
    for (method, id) in [("app.save", "document.save"), ("app.export", "document.export")] {
        let r = input_request(&mut app, method, json!([1]));
        let refused = format!("invalid parameters for `{id}`: the params must be an object, not an array");
        assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method}");
    }
    let r = input_request(&mut app, "engine.execute", json!({"command": "imageTrace.preview", "params": null}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(app.ui.image_trace_preview, !preview);
}

/// `ui.inspect` gives the measured density of the main window's display and the points an inch
/// takes at 100% while Display Print Size at 100% Zoom is on, and neither with it off (#9051).
#[test]
fn inspect_reports_the_display_density() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let ctx = egui::Context::default();
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].clone(), got["printPpi"].as_f64()), (Value::Null, Some(96.0)), "nothing measured: an inch is 96 points");
    app.set_screen_ppi(Some(127.0));
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].as_f64(), got["printPpi"].as_f64()), (Some(127.0), Some(127.0)));
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].clone(), got["printPpi"].clone()), (Value::Null, Value::Null));
}

#[test]
fn synthetic_pointer_backquote_keeps_solid_object_in_place() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    let solid = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [solid], "color": "#3366cc"})).unwrap();
    app.run("select.set", json!({"ids": [id, solid]})).unwrap();
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let before_solid = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(solid)).unwrap().clone();
    let r = input_request(
        &mut app,
        "ui.pointer",
        json!({"events": [
        {"kind": "down", "x": 125, "y": 125},
        {"kind": "drag", "x": 145, "y": 125},
        {"kind": "up", "x": 145, "y": 125}
    ], "backquote": true}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let after = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    assert_eq!(after.geometric_bounds(), before.geometric_bounds());
    assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(solid)).unwrap(), &before_solid);
    let vectorcraft_color::Paint::Pattern { xf, .. } = after.appearance.fill_paint() else { panic!("pattern fill expected") };
    assert_eq!(xf.as_coeffs()[4], 20.0, "synthetic backquote drag changes pattern paint");
}

/// `ui.pointer` rejects a `backquote` that is not a boolean, given for the request or for any
/// event, before any of the events runs.
#[test]
fn synthetic_pointer_rejects_a_backquote_that_is_not_a_boolean() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let down = json!({"kind": "down", "x": 125, "y": 125});
    let drag = json!({"kind": "drag", "x": 145, "y": 125});
    for params in [
        json!({"events": [down, drag, {"kind": "up", "x": 145, "y": 125}], "backquote": "true"}),
        json!({"events": [down, drag, {"kind": "up", "x": 145, "y": 125, "backquote": 1}]}),
    ] {
        let r = input_request(&mut app, "ui.pointer", params.clone());
        assert_eq!(r["ok"], false, "{params}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("`backquote` must be a boolean")), "{r}");
        assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap(), &before, "{params}");
    }
}

/// `ui.pointer` refuses a release without coordinates and leaves the drag as it was, so a release
/// with them ends it where one sent alone would.
#[test]
fn synthetic_pointer_refuses_a_release_without_coordinates_and_keeps_the_drag() {
    let left_after_drag = |refused_release: bool| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
        let drag = json!({"events": [{"kind": "down", "x": 125, "y": 125}, {"kind": "drag", "x": 145, "y": 125}]});
        let r = input_request(&mut app, "ui.pointer", drag);
        assert_eq!(r["ok"], true, "{r}");
        if refused_release {
            let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "up"}]}));
            assert_eq!(r["ok"], false, "{r}");
            assert!(r["error"].as_str().is_some_and(|e| e.contains("pointer event needs numeric `x`")), "{r}");
        }
        let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "up", "x": 145, "y": 125}]}));
        assert_eq!(r["ok"], true, "{r}");
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0
    };
    let moved = left_after_drag(false);
    assert!(moved > 100.0, "the drag moves the rectangle to the right: {moved}");
    assert_eq!(left_after_drag(true), moved);
}

/// `ui.pointer` refuses an unknown event kind, a missing or malformed coordinate, a pen value or
/// `space` of the wrong type, or a screen-space event with no canvas, before any of the packet's
/// events runs.
#[test]
fn synthetic_pointer_rejects_an_unknown_kind_before_any_event_runs() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let moves = [json!({"kind": "down", "x": 125, "y": 125}), json!({"kind": "drag", "x": 145, "y": 125}), json!({"kind": "up", "x": 145, "y": 125})];
    for (last, error) in [
        (json!({"kind": "wiggle", "x": 145, "y": 125}), "unknown pointer kind `wiggle`"),
        (json!({"kind": "move", "y": 125}), "pointer event needs numeric `x`"),
        (json!({"kind": "move", "x": 145, "y": null}), "pointer event needs numeric `y`"),
        (json!({"kind": "move", "x": "145", "y": 125}), "pointer event needs numeric `x`"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": "screen"}), "no canvas yet"),
        (json!({"kind": "move", "x": 145, "y": 125, "pressure": "bad"}), "`pressure` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "holdMs": "800"}), "`holdMs` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "tiltY": true}), "`tiltY` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "rotation": "90"}), "`rotation` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": "screeen"}), "`space` must be doc or screen"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": true}), "`space` must be doc or screen"),
    ] {
        let events = moves.iter().cloned().chain([last]).collect::<Vec<_>>();
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], false, "{error}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains(error)), "{r}");
        assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap(), &before, "{error}: the drag does not run");
    }
}

/// `ui.pointer` replies with the key object: a click on one of two selected objects makes it
/// the key, and a click on the key again lets it go.
#[test]
fn pointer_replies_name_the_key_object() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let ctx = crate::testing::ui_context();
    let click = |app: &mut VectorcraftApp| {
        let events = json!([{"kind": "down", "x": 110, "y": 20}, {"kind": "up", "x": 110, "y": 20}]);
        let (req, _) = ControlRequest::new("ui.pointer", json!({"events": events}));
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("not done") };
        assert_eq!(r["ok"], true, "{r}");
        r["result"].get("key").cloned()
    };
    assert_eq!(click(&mut app), Some(b), "a click on a selected object makes it the key");
    assert_eq!(click(&mut app), Some(Value::Null), "a click on the key again lets it go");
}

/// One `ui.pointer` request that clicks off the selected object and then on it again ends the Color panel's picked mode,
/// as two requests do. A click on the object alone keeps the selection and the mode.
#[test]
fn a_pointer_request_that_leaves_and_restores_the_selection_ends_the_picked_color_mode() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    let click = |at: f64| [json!({"kind": "down", "x": at, "y": at}), json!({"kind": "up", "x": at, "y": at})];
    for (events, shown) in [(click(30.0).to_vec(), "cmyk"), ([click(150.0), click(30.0)].concat(), "rgb")] {
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(id)]);
        assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], shown, "{events:?}");
    }
}

/// A Cmd-click held while a Shape Builder merge is computed on another thread makes the artboard
/// it lands in active once it is made, as a Cmd-click made at once does: by the frames' checks,
/// by choosing another tool first, or before a command that acts on the active artboard takes
/// it.
#[test]
fn a_held_cmd_click_makes_its_artboard_active() {
    for then in ["frames", "another tool", "All on Active Artboard", "another document"] {
        held_cmd_click(then);
    }
}

fn held_cmd_click(then: &str) {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    if then == "another document" {
        // A document with an artboard where the press is, whose view keeps its own.
        app.run("file.new", json!({"width": 1400, "height": 200})).unwrap();
        app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().artboard = 0;
    }
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 300, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    app.view_mut().unwrap().artboard = 0;
    let view = app.view_info();
    let at = |kind, x, mods| PointerEvent { kind, pos: craft_geom::Point::new(x, 10.0), mods, pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Move, 15.0, Mods::default()), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down, 15.0, Mods::default()), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up, 15.0, Mods::default()), view);
    let cmd = Mods { cmd: true, ..Default::default() };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down, 1100.0, cmd), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up, 1100.0, cmd), view);
    assert_eq!(app.view().unwrap().artboard, 0, "{then}: the Cmd-click is held");
    if then == "another tool" {
        app.select_tool("rectangle");
        assert!(!app.session.tool_editing(), "{then}");
    }
    if then == "All on Active Artboard" {
        app.run("select.allOnArtboard", json!({})).unwrap();
        assert!(app.session.doc().unwrap().selection.is_empty(), "{then}: the second artboard, which holds no art");
    }
    let doc = app.session.active_index().unwrap();
    if then == "another document" {
        // A document tab chosen.
        app.session.set_active(0);
    }
    while app.session.tool_waiting() {
        let r = app.session.tool_poll(view, true);
        crate::canvas::apply_requests(&mut app, r);
    }
    app.sync_views();
    assert_eq!(app.views[doc].artboard, 1, "{then}: the Cmd-click made the artboard it landed in active");
    if then == "another document" {
        assert_eq!(app.views[0].artboard, 0, "{then}: the other document's view keeps its artboard");
    }
}

/// The Separations panel's checkboxes and a preference set while a Shape Builder merge is
/// computed on another thread apply the merge first, and the document keeps it. The checkboxes
/// leave the view off, so they apply it by command id without giving the documents new revisions.
#[test]
fn panels_that_redraw_apply_a_merge_on_another_thread_first() {
    // The proof view the checkboxes leave off is the whole process's.
    let _view = crate::testing::DefaultProofView::new();
    let cases = [
        ("view.separationsPreview", json!({"on": false})),
        ("view.overprintPreview", json!({"on": false})),
        ("prefs.set", json!({"values": {"gridlineEvery": 90}})),
    ];
    for (id, params) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing(), "{id}");
        app.run(id, params).unwrap();
        assert!(!app.session.tool_editing(), "{id}");
        for _ in 0..3 {
            app.session.tool_poll(view, false).unwrap();
        }
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{id}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 41, "{id}");
    }
}

/// Saving, exporting or closing while a Shape Builder merge is computed on another thread
/// applies the merge first: the file holds it, and closing asks to save it.
#[test]
fn save_and_close_apply_a_merge_on_another_thread_first() {
    let dir = crate::tests_folder::Folder::adopt(vectorcraft_testkit::temp_dir("control-merge-save"));
    for then in ["file.saveAs", "file.exportAs", "file.close"] {
        let services = Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        // As if just saved: only the merge modifies it.
        app.session.doc_mut().unwrap().mark_saved();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing() && !app.session.doc().unwrap().is_dirty(), "{then}");
        let path = dir.join(if then == "file.exportAs" { "a.svg" } else { "a.vectorcraft" });
        let p = if then == "file.close" { json!({}) } else { json!({"path": path.to_string_lossy()}) };
        let r = app.run(then, p).unwrap();
        assert!(!app.session.tool_editing(), "{then}");
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{then}");
        match then {
            "file.saveAs" => assert!(!app.session.doc().unwrap().is_dirty(), "the file holds the merge"),
            "file.exportAs" => assert!(app.session.doc().unwrap().is_dirty(), "an export leaves the document modified"),
            _ => assert_eq!(r["pending"], "saveChanges", "closing asks to save the merge"),
        }
    }
}

#[test]
fn engine_commands_filters_the_ui_catalogue_without_changing_the_default() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let call = |app: &mut VectorcraftApp, options| input_request(app, "engine.commands", options)["result"].clone();
    let full = call(&mut app, json!({}));
    assert_eq!(full, super::all_commands(&app));
    assert_eq!(call(&mut app, Value::Null), full);
    assert!(full.as_array().unwrap().iter().any(|row| row["inputSchema"].is_object()));

    let filtered = call(&mut app, json!({"filter": "TOOL.SELECTLASTSELECTION", "brief": true}));
    let rows = filtered.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "tool.selectLastSelection");
    assert_eq!(rows[0]["ui"], true);
    assert!(rows[0].get("params").is_none());
    assert_eq!(call(&mut app, json!({"filter": "vc-11818-no-such-command"})), json!([]));
}
