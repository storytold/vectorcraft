use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
use vectorcraft_ui_egui::testing::steps::AppSteps;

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

#[test]
fn preferences_keep_their_draft_when_a_field_is_refused() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    crate::prefs_dialog::open(&mut app, Some("General"));
    let before = crate::prefs_dialog::fields(&app).unwrap();
    let tips = before["showToolTips"].as_bool().unwrap();
    for (field, error) in [("unknownPreference", "unknown preference"), ("invertTextSelection", "cannot invert")] {
        let reply = input_request(
            &mut app,
            "ui.dialog.set",
            json!({"dialog": "preferences", "fields": [
                {"field": "showToolTips", "value": !tips},
                {"field": "__category", "value": "Type"},
                {"field": "__search", "value": "text"},
                {"field": field, "value": true}
            ]}),
        );
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains(error), "{reply}");
        assert_eq!(crate::prefs_dialog::fields(&app).unwrap(), before);
    }
}

/// `ui.dialog.set {fields, action}` confirms or cancels the dialog it set the fields in, within the
/// same request. A bad `action` or a refused field sets nothing and leaves the dialog open.
#[test]
fn dialog_set_with_an_action_answers_the_same_dialog() {
    use craft::ui::dialog::{DialogId, DialogResult};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let ctx = crate::testing::ui_context();
    *app.ui_ctx_mut() = Some(ctx.clone());
    let open = |app: &mut VectorcraftApp| -> DialogId {
        let dialog = HostedParamDialog::new(&ctx, "note", DialogFields::from_pairs([("text", "a")]), |_| {
            ParamDialog::new("note", "Note", vec![Param::new("text", "Text:", ParamKind::text(""))])
        });
        app.dialogs().expect("a window").with(|h| h.open(dialog))
    };
    let text = |app: &VectorcraftApp, id: DialogId| {
        app.dialogs().expect("a window").with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text("text").map(str::to_owned)))
    };
    let taken = |app: &VectorcraftApp, id: DialogId| app.dialogs().expect("a window").with(|h| h.take_by_id::<HostedParamDialog>(id));
    let request = |app: &mut VectorcraftApp, params: Value| {
        let (req, _) = ControlRequest::new("ui.dialog.set", params);
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("expected immediate reply") };
        r
    };
    let id = open(&mut app);
    for params in [
        json!({"fields": [{"field": "text", "value": "b"}], "action": "ok"}),
        json!({"fields": [{"field": "text", "value": "b"}], "action": true}),
        json!({"fields": [{"field": "text", "value": "b"}], "action": null}),
        json!({"fields": [{"field": "text", "value": "b"}, {"field": "nope", "value": 1}], "action": "confirm"}),
    ] {
        let r = request(&mut app, params.clone());
        assert_eq!(r["ok"], false, "{params}: {r}");
        assert_eq!(text(&app, id).as_deref(), Some("a"), "{params}: the dialog stays open as it was");
    }
    let r = request(&mut app, json!({"fields": [{"field": "text", "value": "b"}], "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    // The reply is `{dialog, result}`: the dialog as the set left it, and the reply to confirm.
    assert_eq!(r["result"]["dialog"]["id"], id.value().to_string(), "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "b", "{r}");
    assert_eq!(r["result"].get("result"), Some(&Value::Null), "{r}");
    let Some(DialogResult::Ok(answer)) = taken(&app, id) else { panic!("confirmed in the same request") };
    assert_eq!(answer.fields.text("text"), Some("b"), "the answer holds the field set with it");
    let id = open(&mut app);
    let r = request(&mut app, json!({"fields": [{"field": "text", "value": "c"}], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "c", "{r}");
    assert_eq!(r["result"].get("result"), Some(&Value::Null), "{r}");
    assert!(matches!(taken(&app, id), Some(DialogResult::Cancel)), "canceled in the same request");
    // A dialog named by its id as a number replies with that dialog too, with an `action` and without one.
    let id = open(&mut app);
    let r = request(&mut app, json!({"dialog": id.value(), "field": "text", "value": "d"}));
    assert_eq!(r["result"]["id"], id.value().to_string(), "{r}");
    let r = request(&mut app, json!({"dialog": id.value(), "field": "text", "value": "e", "action": "cancel"}));
    assert_eq!(r["result"]["dialog"]["id"], id.value().to_string(), "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "e", "{r}");
    assert!(matches!(taken(&app, id), Some(DialogResult::Cancel)), "canceled in the same request");
    let r = request(&mut app, json!({"fields": [], "action": "confirm"}));
    assert_eq!(r["ok"], false, "no dialog open: {r}");
}

/// While a dialog whose held OK the app accepted waits for the next pass to close it, `ui.dialog.set {action}` treats
/// it as automation does: `"top"` names the dialog under it, Preferences takes a request for the top dialog when no
/// other hosted dialog is open, and an answer to its parent is refused before any field of the parent is set.
#[test]
fn dialog_set_with_an_action_skips_a_dialog_whose_ok_was_accepted() {
    use craft::ui::dialog::{DialogId, DialogResult};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let ctx = crate::testing::ui_context();
    *app.ui_ctx_mut() = Some(ctx.clone());
    let note = |key: &'static str, held: bool| {
        let dialog = HostedParamDialog::new(&ctx, key, DialogFields::from_pairs([("text", "a")]), move |_| {
            ParamDialog::new(key, "Note", vec![Param::new("text", "Text:", ParamKind::text(""))])
        });
        if held { dialog.held_ok() } else { dialog }
    };
    let text = |app: &VectorcraftApp, id: DialogId| {
        app.dialogs().expect("a window").with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text("text").map(str::to_owned)))
    };
    let request = |app: &mut VectorcraftApp, params: Value| {
        let (req, _) = ControlRequest::new("ui.dialog.set", params);
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("expected immediate reply") };
        r
    };
    // The app accepts the held OK of `over`; the host closes it at its next run.
    let accept = |app: &mut VectorcraftApp, over: DialogId| {
        app.dialogs().expect("a window").with(|h| {
            assert!(craft::automation::dialogs::dialog_method(h, &ctx, "ui.dialog.confirm", &json!({"dialog": over.value()})).is_some());
            let held = h.get_dyn_mut(over).and_then(|d| d.downcast_mut::<HostedParamDialog>()).expect("the held dialog is open");
            assert!(held.take_ok().is_some(), "OK filed the answer for the app");
            held.answer_ok(Ok(()));
        });
    };

    let under = app.dialogs().expect("a window").with(|h| h.open(note("under", false)));
    let over = app.dialogs().expect("a window").with(|h| h.open(note("over", true)));
    accept(&mut app, over);
    for dialog in [json!(over.value()), json!(over.value().to_string())] {
        let r = request(&mut app, json!({"dialog": dialog, "field": "text", "value": "b"}));
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(text(&app, over).as_deref(), Some("a"), "the unreachable dialog keeps its fields");
    }
    let r = request(&mut app, json!({"dialog": "top", "fields": [{"field": "text", "value": "b"}], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["id"], under.value().to_string(), "`top` is the dialog under the accepted one: {r}");
    assert!(app.dialogs().expect("a window").with(|h| matches!(h.take_by_id::<HostedParamDialog>(under), Some(DialogResult::Cancel))));
    assert_eq!(text(&app, over).as_deref(), Some("a"), "the accepted dialog keeps its fields");
    // With only the accepted dialog left, Preferences takes a request for the top dialog.
    crate::prefs_dialog::open(&mut app, None);
    let r = request(&mut app, json!({"field": "__search", "value": "grid"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(crate::prefs_dialog::fields(&app).map(|f| f["__search"].clone()), Some(json!("grid")), "{r}");
    let r = request(&mut app, json!({"dialog": "preferences", "fields": [], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");

    let parent = app.dialogs().expect("a window").with(|h| h.open(note("parent", false)));
    let child = app.dialogs().expect("a window").with(|h| h.open_child(note("child", true), parent));
    accept(&mut app, child);
    for action in ["cancel", "confirm"] {
        let r = request(&mut app, json!({"dialog": parent.value(), "fields": [{"field": "text", "value": "c"}], "action": action}));
        assert_eq!(r["ok"], false, "{action}: {r}");
        assert_eq!(text(&app, parent).as_deref(), Some("a"), "{action}: the refused answer sets no field");
    }
}

/// #1004: `ui.render` (the MCP `screenshot` of a connected app) renders the artboard asked
/// for, at the scale asked for; the first without one.
#[test]
fn render_takes_the_artboard_asked_for() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    let mut request = |method: &str, params: Value| {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        reply.try_recv().unwrap()
    };
    let new = json!({"width": 64, "height": 64, "units": "Points", "artboards": 2});
    request("engine.execute", json!({"command": "file.new", "params": new}));
    let board = json!({"index": 1, "x": 100, "y": 0, "width": 96, "height": 48});
    let r = request("engine.execute", json!({"command": "artboard.setProps", "params": board}));
    assert_eq!(r["ok"], true, "{r}");
    for (params, size) in [
        (json!({}), [64, 64]),
        (json!({"artboard": 0}), [64, 64]),
        (json!({"artboard": 1}), [96, 48]),
        (json!({"artboard": 1, "scale": 0.5}), [48, 24]),
    ] {
        let r = request("ui.render", params.clone());
        let got = [&r["result"]["width"], &r["result"]["height"]].map(Value::as_u64);
        assert_eq!(got, size.map(Some), "{params}: {r}");
    }
    assert!(request("ui.render", json!({"artboard": 2}))["error"].is_string());
    for (params, key) in [
        (json!({"artboard": "1"}), "artboard"),
        (json!({"artboard": -1}), "artboard"),
        (json!({"scale": "0.5"}), "scale"),
        (json!({"traceViews": 1}), "traceViews"),
        (json!({"data": "yes"}), "data"),
    ] {
        let r = request("ui.render", params.clone());
        assert!(r["error"].as_str().is_some_and(|e| e.contains(&format!("`{key}`"))), "{params}: {r}");
    }
    let r = request("ui.render", json!({"artboard": null, "scale": null}));
    assert_eq!([&r["result"]["width"], &r["result"]["height"]].map(Value::as_u64), [Some(64), Some(64)], "null keeps the default: {r}");
}

/// `ui.render` warns as a PNG export does when an image couldn't be decoded and when a Rasterize
/// image was made at the resolution of the drawing around it, also when it writes a file, and says
/// nothing when neither happened.
#[test]
fn render_warns_of_an_undecodable_image_and_a_rasterize_band_fallback() {
    let (tx, rx) = std::sync::mpsc::channel();
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = written.clone();
    let services = Services {
        write: Some(Box::new(move |path: &str, _: &[u8]| {
            sink.lock().unwrap().push(path.to_string());
            Ok(())
        })),
        ..Services::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services).with_control(rx);
    let request = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        reply.try_recv().unwrap()
    };
    let new = json!({"width": 1100, "height": 80, "units": "Points"});
    request(&mut app, "engine.execute", json!({"command": "file.new", "params": new}));
    let r = request(&mut app, "ui.render", json!({}));
    assert_eq!(r["result"].get("warnings"), None, "{r}");

    // A red PNG whose pixel data is cut short after the first `IDAT` chunk's type, as a document
    // saved with a damaged image holds it: the renderer can't decode it, so it draws nothing.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let placed = app.session.execute("file.place", &json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let mut bytes = doc.images[&im.key].bytes.to_vec();
    let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
    bytes.truncate(idat + 8);
    let cut = vectorcraft_doc::ImageBlob::new("image/png", bytes);
    let key = cut.content_key();
    doc.images.insert(key.clone(), cut);
    if let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) {
        im.key = key;
    }
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    app.session.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap();
    // At 2400 ppi the image is wider than the band limit, so it is made at the drawing's resolution.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    app.session.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let warnings = json!([
        "an image couldn't be decoded and is missing from the picture",
        "a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it",
    ]);
    let exported = app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap();
    assert_eq!(exported["warnings"], warnings, "a PNG export's warnings: {}", exported["warnings"]);
    let r = request(&mut app, "ui.render", json!({}));
    assert_eq!(r["result"]["warnings"], warnings, "ui.render warns as a PNG export does: {}", r["result"]["warnings"]);
    let r = request(&mut app, "ui.render", json!({"path": "shot.png"}));
    assert_eq!(r["result"]["warnings"], warnings, "ui.render with a path: {}", r["result"]["warnings"]);
    assert_eq!(*written.lock().unwrap(), ["shot.png"]);
}

/// `ui.render` draws the artboard's background color behind its art, without the color of another
/// artboard that overlaps it, and leaves out the temporary layer of symbol editing: every pixel is
/// a PNG export's.
#[test]
fn render_draws_artboard_colors_and_leaves_out_the_editing_layer() {
    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    for (command, params) in [
        ("file.new", json!({"width": 60, "height": 40, "units": "Points", "artboards": 2})),
        ("artboard.setProps", json!({"index": 0, "color": "#ff0000"})),
        ("artboard.setProps", json!({"index": 1, "x": 30, "y": 0, "width": 60, "height": 40, "color": "#0000ff"})),
        ("paint.setFill", json!({"color": "#000000"})),
        ("paint.setStroke", json!({"none": true})),
        ("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})),
        ("symbol.new", json!({"name": "Box"})),
        // The editing layer holds a copy of the symbol's art around (45, 30), where no instance is.
        ("symbol.edit", json!({"name": "Box", "x": 45, "y": 30})),
    ] {
        app.session.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    let pixels = |v: &Value| image::load_from_memory(&vectorcraft_format::base64_decode(v.as_str().unwrap()).unwrap()).unwrap().to_rgb8();
    let render = |app: &mut VectorcraftApp, board: u32| {
        let (req, reply) = ControlRequest::new("ui.render", json!({"artboard": board}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        pixels(&reply.try_recv().unwrap()["result"]["pngBase64"])
    };
    let first = render(&mut app, 0);
    assert_eq!(first.get_pixel(2, 2).0, RED, "the first artboard's color");
    assert_eq!(first.get_pixel(10, 10).0, [0, 0, 0], "the instance over it");
    assert_eq!(first.get_pixel(45, 30).0, RED, "neither the editing layer nor the second artboard's color");
    let second = render(&mut app, 1);
    assert_eq!(second.get_pixel(2, 2).0, BLUE, "the second artboard's color");
    for (board, drawn) in [(0, &first), (1, &second)] {
        let p = json!({"format": "png", "background": "white", "artboard": board});
        let exported = pixels(&app.session.execute("document.export", &p).unwrap()["dataBase64"]);
        assert!(*drawn == exported, "artboard {board}: the pixels of a PNG export");
    }
}

/// `ui.render` draws pure CMYK black as Appearance of Black › Printing / Exporting (`blackOutput`)
/// sets it, whatever the canvas shows (`blackOnScreen`): every pixel is a PNG export's.
#[test]
fn render_draws_pure_cmyk_black_as_the_black_output_preference_sets_it() {
    // Other tests draw previews with `blackOnScreen`.
    if !crate::testing::in_own_process("control::tests::render_draws_pure_cmyk_black_as_the_black_output_preference_sets_it") {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    for (command, params) in [
        ("file.new", json!({"width": 20, "height": 20, "units": "Points", "colorMode": "cmyk"})),
        ("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})),
        ("paint.setStroke", json!({"none": true})),
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 20})),
    ] {
        app.session.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    let pixels = |v: &Value| image::load_from_memory(&vectorcraft_format::base64_decode(v.as_str().unwrap()).unwrap()).unwrap().to_rgb8();
    for (output, screen) in [("accurate", "rich"), ("rich", "accurate")] {
        app.session.execute("prefs.set", &json!({"key": "blackOutput", "value": output})).unwrap();
        app.session.execute("prefs.set", &json!({"key": "blackOnScreen", "value": screen})).unwrap();
        let (req, reply) = ControlRequest::new("ui.render", json!({}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        let drawn = pixels(&reply.try_recv().unwrap()["result"]["pngBase64"]);
        assert_eq!(drawn.get_pixel(5, 10).0 == [0, 0, 0], output == "rich", "{output}: {:?}", drawn.get_pixel(5, 10));
        let exported = pixels(&app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap()["dataBase64"]);
        assert!(drawn == exported, "{output}: the pixels of a PNG export");
    }
}

/// `ui.render` draws a linked image from its file, as a PNG export does, and its preview when the
/// file can't be read, and gives the export's warnings in its order: type that doesn't fit its
/// frame, a stroke outline drawn with its inner lobes, type in a missing font, and a linked file
/// drawn from its preview.
#[test]
fn render_draws_linked_files_and_warns_of_type_as_a_png_export_does() {
    const RED: [u8; 3] = [230, 20, 20];
    const BLUE: [u8; 3] = [20, 20, 230];
    // An image this large is saved as a preview, not as its pixels.
    let one_color_png = |rgb: [u8; 3]| {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(600, 300, image::Rgb(rgb)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    };
    let dir = vectorcraft_testkit::TempDir::new("control-render-linked");
    let pic = dir.join("photo.png").to_string_lossy().into_owned();
    let saved = dir.join("poster.vectorcraft").to_string_lossy().into_owned();
    std::fs::write(&pic, one_color_png(RED)).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    let centre = |app: &mut VectorcraftApp| {
        let (req, reply) = ControlRequest::new("ui.render", json!({}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        let r = reply.try_recv().unwrap()["result"].clone();
        let png = vectorcraft_format::base64_decode(r["pngBase64"].as_str().unwrap_or_else(|| panic!("no image in {r}"))).unwrap();
        let rgb = image::load_from_memory(&png).unwrap().to_rgb8().get_pixel(200, 150).0;
        (rgb, r)
    };
    app.session.execute("file.new", &json!({"width": 400, "height": 300, "units": "Points"})).unwrap();
    let placed = app.session.execute("file.place", &json!({"path": pic, "at": [200, 150]})).unwrap();
    assert_eq!(placed["linked"], true, "{placed}");
    app.session.execute("document.save", &json!({"path": saved})).unwrap();
    // The file changes after the save: the reopened document holds the red preview saved for it,
    // and a PNG export reads the blue file.
    std::fs::write(&pic, one_color_png(BLUE)).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6);
    let (rgb, r) = centre(&mut app);
    assert!(near(rgb, BLUE), "ui.render draws the linked file, not its preview: {rgb:?}");
    assert_eq!(r.get("warnings"), None, "{}", r["warnings"]);

    std::fs::remove_file(&pic).unwrap();
    app.session.execute("text.create", &json!({"x": 2, "y": 290, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let overset =
        app.session.execute("text.create", &json!({"x": 300, "y": 2, "text": "Ab\nCd\nEf", "size": 6, "area": {"width": 15, "height": 8}})).unwrap();
    assert_eq!(overset["overflow"], json!([overset["id"]]), "{overset}");
    // A path whose stroke outline kept its inner lobes when it was baked.
    let baked = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 20, "height": 20})).unwrap();
    let id = vectorcraft_doc::NodeId(baked["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().extras_mut().baked_stroke_lobes = true;
    let exported = app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap();
    let (rgb, r) = centre(&mut app);
    assert!(near(rgb, RED), "without the file ui.render draws its preview: {rgb:?}");
    assert_eq!(r["warnings"], exported["warnings"], "ui.render warns as a PNG export does: {}", r["warnings"]);
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(warnings.len() == 4, "{warnings:?}");
    assert!(warnings[0].contains("doesn't fit its frame"), "{warnings:?}");
    assert!(warnings[1].contains("inner lobes may be visible"), "{warnings:?}");
    assert!(warnings[2].contains("Nonexistent Sans Probe"), "{warnings:?}");
    assert!(warnings[3].contains("1 linked image output as its preview"), "{warnings:?}");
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
        for (id, params, refused) in [
            ("imageTrace.preview", json!("off"), "the params must be an object, not a string"),
            ("prefs.reset", json!(["General"]), "invalid parameters for `prefs.reset`: the params must be an object, not an array"),
        ] {
            let r = input_request(&mut app, method, json!({"command": id, "params": params}));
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

/// A request whose `command` or `id` is not a string runs nothing. A null counts as left out.
#[test]
fn requests_refuse_a_command_of_another_type() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    for method in ["engine.execute", "ui.menu.invoke"] {
        for (params, refused) in [
            (json!({"command": 5, "id": "file.new"}), "`command` must be a string"),
            (json!({"command": "file.new", "id": []}), "`id` must be a string"),
            (json!({"id": ["file.new"]}), "`id` must be a string"),
            (json!({"command": null}), "missing `command`"),
        ] {
            let r = input_request(&mut app, method, params.clone());
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method} {params}");
            assert!(app.session.active().is_none(), "no document opens: {method} {params}");
        }
    }
    let r = input_request(&mut app, "engine.execute", json!({"command": null, "id": "file.new"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(app.session.active().is_some(), "the command in `id` runs");
}

/// `app.export` refuses a `format` of another type, with and without a file to write.
#[test]
fn an_export_request_refuses_a_format_of_another_type() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for params in [json!({"path": "no-such-folder/art.svg", "format": 5}), json!({"format": ["svg"]})] {
        let r = input_request(&mut app, "app.export", params.clone());
        assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!("`format` must be a string")), "{params}");
    }
}

/// A request with a parameter that the command's description does not name is refused and changes nothing, for the app's own
/// commands too. An empty object and null params run the command.
#[test]
fn requests_refuse_a_parameter_that_an_interface_command_does_not_take() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    let state = |app: &VectorcraftApp| {
        let artboards = app.session.active().unwrap().doc.artboards.len();
        (app.session.prefs.use_precise_cursors, app.view().unwrap().rotation, app.ui.screen_mode, artboards)
    };
    let before = state(&app);
    for method in ["engine.execute", "ui.menu.invoke"] {
        for (id, params, refused) in [
            ("view.preciseCursors", json!({"enabled": true}), "unknown parameter `enabled`; the command takes no parameters"),
            ("view.rotateReset", json!({"angle": 0}), "unknown parameter `angle`; the command takes no parameters"),
            ("view.rotate", json!({"angle": 10, "center": [0, 0]}), "unknown parameter `center`; the command takes: angle"),
            ("view.screenMode", json!({"mod": 2}), "unknown parameter `mod`; did you mean `mode`?"),
            // Options that the command passes on to an export.
            ("file.exportAs", json!({"format": "png", "useArtboard": true}), "unknown parameter `useArtboard`; did you mean `useArtboards`?"),
            ("file.export.svg", json!({"svg": {"minfy": true}}), "unknown parameter `svg.minfy`; did you mean `svg.minify`?"),
            ("ui.savePdfDialog", json!({"marks": {"trimm": true}}), "unknown parameter `marks.trimm`; did you mean `marks.trim`?"),
            ("ui.savePdfDialog", json!({"presett": null}), "unknown parameter `presett`; did you mean `preset`?"),
            // Options of the PDF export that the dialog does not use, and one that it can't read.
            ("ui.savePdfDialog", json!({"artboard": 1}), "the Save PDF dialog has no field for `artboard`: give `range`"),
            ("ui.savePdfDialog", json!({"format": "pdf"}), "the Save PDF dialog has no field for `format`"),
            ("ui.savePdfDialog", json!({"range": 2}), "`range` must be a string"),
            (
                "ui.dxfOptionsDialog",
                json!({"exportSelection": true, "ppi": 72}),
                "unknown parameter `ppi`; DXF doesn't take it (see document.formats)",
            ),
            ("file.saveForWeb", json!({"formt": "gif"}), "unknown parameter `formt`; did you mean `format`?"),
            ("css.copy", json!({"scop": "all"}), "unknown parameter `scop`; did you mean `scope`?"),
            // Parameters of the command whose form opens.
            (
                "ui.paramDialog",
                json!({"command": "view.rotate", "params": {"__doc": 1, "angl": 10}}),
                "unknown parameter `angl`; did you mean `angle`?",
            ),
            (
                "ui.paramDialog",
                json!({"command": "view.rotate", "params": {"angle": 10, "__params": {"angl": 10}}}),
                "unknown parameter `angl`; did you mean `angle`?",
            ),
            (
                "ui.paramDialog",
                json!({"command": "view.rotate", "params": {"angle": 10, "__dco": 1}}),
                "unknown parameter `__dco`; did you mean `__doc`?",
            ),
            ("ui.paramDialog", json!({"command": "text.areaOptions", "params": {"__rowGutterLinked": "12"}}), "`__rowGutterLinked` must be a number"),
            (
                "ui.paramDialog",
                json!({"command": "view.rotate", "params": {"angle": 10, "__rowGutterLinked": 12}}),
                "unknown parameter `__rowGutterLinked`; the command takes: __doc, __params",
            ),
            // Parameters of the command that its dialog has no field for.
            (
                "ui.paramDialog",
                json!({"command": "object.rotate", "params": {"angle": 10, "ids": [1]}}),
                "the dialog has no field for `ids`: give it in `__params`",
            ),
            (
                "ui.paramDialog",
                json!({"command": "edit.findReplace", "params": {"find": "a", "ids": [1]}}),
                "unknown parameter `ids`; the command takes: find, replace, backwards, matchCase, wholeWord, hiddenLayers, lockedLayers",
            ),
            (
                "file.exportAs",
                json!({"format": "png", "ppi": 300}),
                "`ppi` needs a `path`. Without one, Export As opens, which takes only: format, useArtboards, range",
            ),
            // Commands of panel menus.
            ("ui.layers.showOpacity", json!({"onn": true}), "unknown parameter `onn`; did you mean `on`?"),
            ("ui.actionStudio.playEntry", json!({"id": 1, "twice": true}), "unknown parameter `twice`; the command takes: id"),
            ("ui.artboards.new", json!({"name": "Back"}), "unknown parameter `name`; the command takes no parameters"),
            ("ui.links.show", json!({"shw": "missing"}), "unknown parameter `shw`; did you mean `show`?"),
            (
                "window.panel.minimize",
                json!({"panel": "layers", "collapsed": true}),
                "unknown parameter `collapsed`; the command takes: panel, minimized",
            ),
            ("colorPanel.toggle_options", json!({"options": true}), "unknown parameter `options`; the command takes: popup"),
            ("ui.colorWheel.gamut", json!({"on": true}), "unknown parameter `on`; the command takes no parameters"),
        ] {
            let r = input_request(&mut app, method, json!({"command": id, "params": params}));
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method} {id}");
            assert!(!dialog_open(&app), "{method} {id} opens no dialog");
        }
    }
    assert_eq!(state(&app), before, "a refused request changes nothing");
    for (id, params) in [("view.preciseCursors", Value::Null), ("view.rotateReset", json!({})), ("ui.artboards.new", json!({}))] {
        let r = input_request(&mut app, "engine.execute", json!({"command": id, "params": params}));
        assert_eq!(r["ok"], true, "{id}: {r}");
    }
    assert_eq!(state(&app), (!before.0, 0.0, before.2, before.3 + 1));
}

/// An interface command that passes its options on to an engine command takes every option that the engine command's
/// description names.
#[test]
fn interface_commands_take_the_options_of_the_engine_command_they_run() {
    use vectorcraft_engine::cmd::params::doc_keys;
    let session = Session::new();
    for (id, engine) in [
        ("css.copy", "css.selection"),
        ("css.exportFile", "css.export"),
        ("file.saveForWeb", "document.exportForWeb"),
        ("file.exportAs", "document.exportDxf"),
        ("ui.epsOptionsDialog", "document.exportEps"),
    ] {
        let options = doc_keys(vectorcraft_engine::find_command(engine).unwrap().params).unwrap().keys;
        assert!(options.len() > 3, "{engine} names its options: {options:?}");
        for option in options {
            assert_eq!(crate::menus::check_params(&session, id, &json!({ option: null })), Ok(()), "{id} {option}");
        }
    }
    for (id, params) in [
        ("file.export.svg", json!({"path": "out.svg", "exportSelection": true, "range": "1", "svg": {"minify": true}})),
        ("file.exportAs", json!({"format": "png", "range": "1", "useArtboards": true})),
        (
            "ui.savePdfDialog",
            json!({"path": "out.pdf", "preset": "VectorCraft Default", "range": "1", "useArtboards": true, "tagged": false, "artboard": null}),
        ),
    ] {
        assert_eq!(crate::menus::check_params(&session, id, &params), Ok(()), "{id} {params}");
    }
}

/// A step of a saved action runs an interface command also with a parameter that the command does not take. Params that are
/// not an object are refused.
#[test]
fn a_saved_step_runs_an_interface_command_with_a_parameter_it_does_not_take() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let before = app.session.prefs.use_precise_cursors;
    app.replay("view.preciseCursors", json!({"enabled": true})).unwrap();
    assert_eq!(app.session.prefs.use_precise_cursors, !before);
    let refused = app.replay("view.preciseCursors", json!(["enabled"]));
    assert_eq!(refused, Err("the params must be an object, not an array".to_string()));
    assert_eq!(app.session.prefs.use_precise_cursors, !before);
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
        (json!({"kind": "move", "x": 145, "y": 125, "mods": {"shfit": true}}), "not `shfit`"),
    ] {
        let events = moves.iter().cloned().chain([last]).collect::<Vec<_>>();
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], false, "{error}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains(error)), "{r}");
        assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap(), &before, "{error}: the drag does not run");
    }
}

/// `ui.pointer` refuses a screen position too large for the screen's 32-bit coordinates before any of the packet's
/// events runs, and takes the same number as a document position. A `leave` needs no position and ends the hover.
#[test]
fn synthetic_pointer_refuses_a_far_screen_position_and_leaves_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert!(app.canvas_view().is_none());
    let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "leave", "space": "screen"}]}));
    assert_eq!(r["ok"], true, "{r}");
    let ctx = crate::testing::ui_context();
    crate::testing::synthetic::key_frame(&mut app, &ctx, vec![]);
    let center = app.canvas_view().unwrap().rect.center();
    assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "anchorEraserBrush"}))["ok"], true);
    let has_circle = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.tool_pointer_circle(view).is_some()
    };
    let near = json!({"kind": "move", "x": center.x, "y": center.y, "space": "screen"});
    for (axis, far) in [("x", 1e300), ("y", -1e39), ("x", 1_000_001.0)] {
        let mut event = near.clone();
        event[axis] = json!(far);
        let r = input_request(&mut app, "ui.pointer", json!({"events": [near, event]}));
        assert_eq!(r["ok"], false, "{event}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.starts_with(&format!("`{axis}` must be from"))), "{r}");
        assert!(!has_circle(&mut app), "{event}: the first move does not run");
    }
    let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "leave", "x": 1e300, "space": "screen"}]}));
    assert_eq!(r["ok"], false, "{r}");
    for (events, shown) in [
        (json!([near]), true),
        (json!([{"kind": "leave"}]), false),
        (json!([{"kind": "move", "x": 1_000_001, "y": 5}]), true),
        (json!([{"kind": "leave", "space": "screen"}]), false),
    ] {
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], true, "{events}: {r}");
        assert_eq!(has_circle(&mut app), shown, "{events}");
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

/// A Shape Builder click on a large selection merges on another thread: the frames go on, and
/// the `ui.pointer` reply comes once the merge is applied, with the selection after it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pointer_reply_waits_for_a_merge_on_another_thread() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let ctx = crate::testing::ui_context();
    let send = |app: &mut VectorcraftApp, events: Value| {
        let (req, reply) = ControlRequest::new("ui.pointer", json!({"events": events}));
        tx.send(req).unwrap();
        app.run_control(&ctx);
        reply
    };
    let hover = send(&mut app, json!([{"kind": "move", "x": 15, "y": 10}]));
    assert_eq!(hover.try_recv().unwrap()["ok"], true, "a hover is answered at once");
    app.session.tool_poll(app.view_info(), true).unwrap();
    let revision = app.session.active().unwrap().revision;
    let mut merge = vectorcraft_tools::builder::testing::pause_next_merge().unwrap();
    let click = send(&mut app, json!([{"kind": "down", "x": 15, "y": 10}, {"kind": "up", "x": 15, "y": 10}]));
    assert!(click.try_recv().is_err() && app.session.tool_editing(), "the click is not answered before the merge is applied");
    merge.wait_started().unwrap();
    // A hover sent meanwhile is answered at once; a click is made after the merge, and its
    // reply waits until then.
    let hover = send(&mut app, json!([{"kind": "move", "x": 35, "y": 10}]));
    assert_eq!(hover.try_recv().map(|r| r["ok"].clone()), Ok(json!(true)), "a hover during the merge");
    let cmd = json!({"cmd": true});
    let press = send(&mut app, json!([{"kind": "down", "x": 500, "y": 150, "mods": cmd}, {"kind": "up", "x": 500, "y": 150, "mods": cmd}]));
    assert!(press.try_recv().is_err(), "a Cmd-click during the merge waits for it");
    let hover = send(&mut app, json!([{"kind": "move", "x": 45, "y": 10}]));
    assert_eq!(hover.try_recv().map(|r| r["ok"].clone()), Ok(json!(true)), "a hover after the held Cmd-click");
    assert!(app.session.tool_editing(), "the merge is being computed until the reply goes");
    assert_eq!(app.session.active().unwrap().revision, revision);
    merge.release();
    let r = app.session.tool_poll(app.view_info(), true);
    crate::canvas::apply_requests(&mut app, r);
    app.run_control(&ctx);
    let reply = click.try_recv().expect("the merge was applied before answering the click");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["selection"].as_array().map(Vec::len), Some(41), "{reply}: the selection after the merge");
    assert_ne!(app.session.active().unwrap().revision, revision);
    let r = app.session.tool_poll(app.view_info(), true);
    crate::canvas::apply_requests(&mut app, r);
    app.run_control(&ctx);
    let press = press.try_recv().expect("the held Cmd-click was applied after the merge");
    assert_eq!(press["result"]["selection"].as_array().map(Vec::len), Some(0), "{press}: the lent selection tool deselected after the merge");
    assert_eq!(press["result"]["tool"], "shapeBuilder", "{press}");
}

/// An owned undo group expires once a pending gesture finishes after the control channel closes.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_undo_group_expires_after_a_pointer_wait_and_channel_close() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let ctx = crate::testing::ui_context();
    let send = |app: &mut VectorcraftApp, method, params| {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&ctx);
        reply
    };
    let begin = send(&mut app, "engine.execute", json!({"command": "edit.undoGroup.begin", "params": {"owner": "client"}}));
    assert_eq!(begin.try_recv().unwrap()["result"]["began"], true);
    let hover = send(&mut app, "ui.pointer", json!({"events": [{"kind": "move", "x": 15, "y": 10}]}));
    assert_eq!(hover.try_recv().unwrap()["ok"], true);
    app.session.tool_poll(app.view_info(), true).unwrap();
    let mut merge = vectorcraft_tools::builder::testing::pause_next_merge().unwrap();
    let click = send(&mut app, "ui.pointer", json!({"events": [{"kind": "down", "x": 15, "y": 10}, {"kind": "up", "x": 15, "y": 10}]}));
    assert!(click.try_recv().is_err() && app.session.tool_editing());
    merge.wait_started().unwrap();
    app.drop_control_channel();
    merge.release();
    let requests = app.session.tool_poll(app.view_info(), true);
    crate::canvas::apply_requests(&mut app, requests);
    app.run_control(&ctx);
    assert_eq!(app.session.undo_group_owner(), Some("client"));
    app.now_override = Some(60.0);
    app.run_control(&ctx);
    assert_eq!(app.session.undo_group_owner(), None);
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

/// A dialog chosen from the menu, or with `ui.menuDialog`, while a Shape Builder merge is
/// computed on another thread opens after the merge is applied, on the merged art. So do the
/// app's own dialogs (Recolor Artwork), from the menu or a panel's button.
#[test]
fn menu_dialogs_open_after_a_merge_on_another_thread() {
    for route in ["menu", "ui.menuDialog", "app dialog from the menu", "app dialog from a panel"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        start_shape_builder_merge(&mut app);
        assert!(app.session.tool_editing(), "{route}");
        match route {
            "menu" => crate::menus::invoke(&mut app, "object.move", json!({})),
            "ui.menuDialog" => {
                app.run("ui.menuDialog", json!({"command": "object.move"})).unwrap();
            }
            "app dialog from the menu" => crate::menus::invoke(&mut app, "ui.recolorDialog", json!({})),
            _ => {
                app.run("ui.recolorDialog", json!({})).unwrap();
            }
        }
        assert!(dialog_open(&app), "{route}: the dialog is open");
        assert!(!app.session.tool_editing(), "{route}");
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{route}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 41, "{route}: the dialog acts on the merged art");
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

/// A frame with a key records one sample of the work before its UI pass (`perf.inputRuns`), which
/// `frameMs` leaves out. After a key that runs no command (F13 has no shortcut), the next frame's input
/// reports a frame of one pass with no discards. After a key whose command runs in its frame (A chooses
/// the Direct Selection tool), it reports the pass egui ran again to show it, with its reason.
#[test]
fn a_frame_with_a_key_records_one_input_span() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let ctx = app.ui_ctx().clone().unwrap();
    host_frame(&mut app, &ctx, egui::RawInput::default(), |_| {});
    let before = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let raw = egui::RawInput { events: vec![key(egui::Key::F13, true), key(egui::Key::F13, false)], ..Default::default() };
    host_frame(&mut app, &ctx, raw, |_| {});
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    let runs = |perf: &Value| perf["inputRuns"].as_u64().unwrap_or_else(|| panic!("inputRuns is a count: {perf}"));
    assert_eq!(runs(&perf), runs(&before) + 1, "{before} then {perf}");
    next_input(&mut app, &ctx);
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(perf["passes"], 1, "{perf}");
    assert_eq!(perf["discardReasons"], json!([]), "{perf}");
    assert_eq!(perf["accesskit"], true, "the test window has the access tree on: {perf}");
    for key in ["frameMs", "inputMs", "dockMs", "canvasMs", "passesMs"] {
        assert!(perf[key].is_number(), "{key}: {perf}");
    }
    let before = perf;
    let raw = egui::RawInput { events: vec![key(egui::Key::A, true), key(egui::Key::A, false)], ..Default::default() };
    host_frame(&mut app, &ctx, raw, |_| {});
    assert_eq!(app.session.tool_id(), "directSelection", "A chose the Direct Selection tool in its frame");
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(runs(&perf), runs(&before) + 1, "one sample for the frame, not one per pass: {before} then {perf}");
    next_input(&mut app, &ctx);
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(perf["passes"], 2, "{perf}");
    let reasons = perf["discardReasons"].as_array().unwrap_or_else(|| panic!("discardReasons is a list: {perf}"));
    assert!(reasons.len() == 1 && reasons[0].as_str().is_some_and(|r| r.ends_with(" app commands ran")), "{perf}");
}
