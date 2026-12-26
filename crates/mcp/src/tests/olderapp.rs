//! `transform` on connected apps from before `pivot` and `basis`.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};

use super::{Server, call, id_of, server, text_of};
use crate::{Backend, Headless};

/// The scales and reflections an [`Older`] app was asked for: each one's params.
type Asked = Rc<RefCell<Vec<Value>>>;

/// An app that refuses `pivot` and uses the turned box center by default. Before `basis`, it also
/// refuses that key and always uses the page axes.
struct Older {
    app: Headless,
    asked: Asked,
    before_basis: bool,
    /// The app is an open window.
    window: bool,
    dialog_open: bool,
    failed_probe: Option<&'static str>,
    malformed_guides: bool,
}

impl Backend for Older {
    fn call(&mut self, method: &str, mut request: Value) -> Result<Value, String> {
        let command = request["command"].as_str().unwrap_or_default();
        // The test reads bounds through run_command, independently of the direct inspect probe.
        let probe = if method == "engine.execute" && command != "document.inspect" { command } else { method };
        if self.failed_probe == Some(probe) {
            return Err(format!("unknown command `{probe}`"));
        }
        if self.malformed_guides && probe == "guide.list" {
            return Ok(json!({}));
        }
        if self.has_ui() && method == "ui.inspect" {
            return Ok(if self.dialog_open { json!({"dialogs": [{"key": "addon.arrange.offset"}]}) } else { json!({"dialogs": []}) });
        }
        if self.dialog_open && method == "document.inspect" {
            let mut doc = self.app.call(method, request)?;
            doc["selectionRotation"] = json!(0.0);
            return Ok(doc);
        }
        if method == "engine.execute" && matches!(command, "object.scale" | "object.reflect") {
            self.asked.borrow_mut().push(request["params"].clone());
            // Exercise both refusal orders across the two commands.
            let keys = if command == "object.scale" { ["basis", "pivot"] } else { ["pivot", "basis"] };
            for key in keys {
                if (key == "pivot" || self.before_basis) && request["params"].get(key).is_some() {
                    return Err(format!("invalid parameters for `{command}`: unknown parameter `{key}`"));
                }
            }
            if self.before_basis {
                request["params"]["basis"] = json!("page");
                request["params"]["pivot"] = json!("box");
            } else if request["params"].get("origin").is_none_or(Value::is_null) {
                request["params"]["pivot"] = json!("box");
            }
        }
        self.app.call(method, request)
    }
    fn has_ui(&self) -> bool {
        self.window || self.dialog_open || self.failed_probe == Some("ui.inspect")
    }
    fn describe(&self) -> String {
        "older app".into()
    }
}

fn older() -> (Server, Asked) {
    older_with(|_| {})
}

fn older_with(configure: impl FnOnce(&mut Older)) -> (Server, Asked) {
    let asked = Asked::default();
    let mut backend = Older {
        app: Headless::with_document(),
        asked: asked.clone(),
        before_basis: false,
        window: false,
        dialog_open: false,
        failed_probe: None,
        malformed_guides: false,
    };
    configure(&mut backend);
    (Server::new(Box::new(backend)), asked)
}

fn run(s: &mut Server, command: &str, params: Value) {
    let r = call(s, 50, "run_command", json!({"command": command, "params": params}));
    assert_eq!(r["isError"], false, "{command}: {r}");
}

/// Draws a selected triangle turned by `angle` degrees. → its id
fn triangle(s: &mut Server, angle: f64) -> u64 {
    let id = id_of(&call(s, 60, "draw_path", json!({"d": "M100 40 L200 40 L100 90 Z", "fill": "#ff0000", "stroke": "#000000", "strokeWidth": 10})));
    if angle != 0.0 {
        run(s, "object.rotate", json!({"angle": angle}));
    }
    id
}

/// Runs `transform`. → its warnings
fn transform(s: &mut Server, args: &Value) -> Vec<String> {
    let r = call(s, 70, "transform", args.clone());
    assert_eq!(r["isError"], false, "{args}: {r}");
    let made: Value = serde_json::from_str(&text_of(&r)).unwrap();
    made["warnings"].as_array().into_iter().flatten().map(|w| w.as_str().unwrap().to_owned()).collect()
}

/// The page bounds of the selection: left, top, width, height.
fn bounds(s: &mut Server) -> [f64; 4] {
    let reply = call(s, 80, "run_command", json!({"command": "document.inspect", "params": {"depth": 0}}));
    let doc: Value = serde_json::from_str(&text_of(&reply)).unwrap();
    ["x", "y", "width", "height"].map(|k| doc["selectionBounds"][k].as_f64().unwrap())
}

fn near(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// A turned triangle comes out of a scale or a flip where it does without a window, copies and a
/// rotation earlier in the same call included, and a flip leaves its page bounds in place. The older
/// app's answer warns of the fixed point of each scale and flip.
#[test]
fn a_transform_in_an_older_app_acts_about_the_page_center() {
    for (args, in_place, sent) in [
        (json!({"reflect": "vertical"}), true, vec!["object.reflect"]),
        (json!({"reflect": "horizontal", "origin": null}), true, vec!["object.reflect"]),
        (json!({"reflect": "vertical", "copy": true}), true, vec!["object.reflect"]),
        (json!({"scaleX": 200}), false, vec!["object.scale"]),
        (json!({"rotate": 20, "scale": 50, "reflect": "horizontal"}), false, vec!["object.scale", "object.reflect"]),
    ] {
        let (mut old, asked) = older_with(|app| app.window = true);
        let mut new = server();
        triangle(&mut old, 30.0);
        triangle(&mut new, 30.0);
        let before = bounds(&mut old);
        let warnings = transform(&mut old, &args);
        if args.get("origin").is_some_and(Value::is_null) {
            assert!(asked.borrow()[0].get("origin").is_none(), "{args}");
        }
        assert_eq!(warnings.len(), sent.len(), "{args}: {warnings:?}");
        for (warning, command) in warnings.iter().zip(sent) {
            assert!(warning.contains(command) && warning.contains("fixed `origin`"), "{args}: {warning}");
        }
        assert!(transform(&mut new, &args).is_empty(), "{args}");
        let (got, want) = (bounds(&mut old), bounds(&mut new));
        assert!(near(got, want), "{args}: {got:?}, want {want:?}");
        assert_eq!(near(got, before), in_place, "{args}: {before:?} became {got:?}");
    }
}

/// An app from before `basis` scales and flips a turned triangle as this one does, about the page
/// center or a given `origin`.
#[test]
fn an_app_from_before_basis_scales_and_flips_along_the_page_axes() {
    for operation in [json!({"scaleX": 200}), json!({"reflect": "vertical"})] {
        for origin in [None, Some(json!([10, 20]))] {
            let (mut old, asked) = older_with(|app| app.before_basis = true);
            let mut new = server();
            let mut args = operation.clone();
            let explicit = origin.is_some();
            if let Some(origin) = origin {
                args["origin"] = origin;
            }
            triangle(&mut old, 30.0);
            triangle(&mut new, 30.0);
            let warnings = transform(&mut old, &args);
            assert_eq!(warnings.len(), usize::from(!explicit), "{args}: {warnings:?}");
            assert!(warnings.iter().all(|w| w.contains("fixed `origin`")), "{args}: {warnings:?}");
            assert!(transform(&mut new, &args).is_empty(), "{args}");
            assert!(near(bounds(&mut old), bounds(&mut new)), "{args}");
            if explicit {
                assert!(asked.borrow().iter().all(|p| p.get("pivot").is_none() && p["origin"] == args["origin"]), "{args}");
            }
        }
    }
}

/// A turned group named together with an object in it, which stands at another angle: the pair reports
/// no turn, and the group alone flips, about the center of its page bounds.
#[test]
fn a_group_named_with_its_member_flips_about_the_page_center_in_an_older_app() {
    let flipped = |s: &mut Server| {
        let member = triangle(s, 20.0);
        let other = id_of(&call(s, 61, "draw_path", json!({"d": "M150 90 L170 90 L170 160 Z"})));
        run(s, "select.set", json!({"ids": [member, other]}));
        run(s, "object.group", json!({}));
        let doc: Value = serde_json::from_str(&text_of(&call(s, 62, "doc_inspect", json!({"depth": 0})))).unwrap();
        let group = doc["selection"][0].as_u64().unwrap();
        run(s, "object.rotate", json!({"angle": 30}));
        let before = bounds(s);
        transform(s, &json!({"ids": [group, member], "reflect": "vertical"}));
        run(s, "select.set", json!({"ids": [group]}));
        (before, bounds(s))
    };
    let (before, after) = flipped(&mut older().0);
    assert!(near(before, after), "{before:?} became {after:?}");
    assert!(near(after, flipped(&mut server()).1), "{after:?}");
}

/// The older app keeps its own center where that is the page center already, or where the bounds it
/// reports are not what it transforms about: a box that is not turned, a guide, an anchor or a
/// blend selected, Use Preview Bounds or Measure Type by Glyph Bounds, a drag in progress, or Free
/// Transform, whose drags cannot be told. The scale runs once after the refusal, with no `origin`, and
/// the answer warns of the center unless the box is not turned.
#[test]
fn an_older_app_keeps_its_own_center_when_the_reported_bounds_do_not_give_it() {
    type Prepare = fn(&mut Server, u64);
    let cases: [(&str, f64, Prepare); _] = [
        ("not turned", 0.0, |_, _| {}),
        ("a guide", 30.0, |s, id| {
            run(s, "guide.add", json!({"vertical": true, "pos": 300}));
            run(s, "select.set", json!({"ids": [id]}));
            run(s, "guide.select", json!({"indexes": [0], "toggle": true}));
        }),
        ("an anchor", 30.0, |s, id| run(s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}))),
        ("a blend", 30.0, |s, id| {
            let other = id_of(&call(s, 61, "draw_path", json!({"d": "M150 200 L170 200 L170 270 Z"})));
            run(s, "object.blend.make", json!({"ids": [id, other]}));
            run(s, "object.rotate", json!({"angle": 30}));
        }),
        ("preview bounds", 30.0, |s, _| run(s, "prefs.set", json!({"key": "usePreviewBounds", "value": true}))),
        ("glyph bounds", 30.0, |s, _| run(s, "prefs.set", json!({"key": "typeGlyphBounds", "value": true}))),
        ("a drag", 30.0, |s, _| {
            let events = json!([{"kind": "down", "x": 128, "y": 66}, {"kind": "drag", "x": 148, "y": 66}, {"kind": "drag", "x": 168, "y": 66}]);
            let r = call(s, 51, "pointer_gesture", json!({"events": events}));
            assert_eq!(r["isError"], false, "{r}");
            let shown = call(s, 52, "run_command", json!({"command": "info.readout"}));
            assert!(text_of(&shown).contains("\"drag\""), "the triangle is being dragged: {shown}");
        }),
        ("Free Transform", 30.0, |s, _| {
            let r = call(s, 51, "select_tool", json!({"tool": "freeTransform"}));
            assert_eq!(r["isError"], false, "{r}");
        }),
    ];
    for (case, angle, prepare) in cases {
        let (mut s, asked) = older();
        let id = triangle(&mut s, angle);
        prepare(&mut s, id);
        let warnings = transform(&mut s, &json!({"scale": 50}));
        assert_eq!(warnings.len(), usize::from(angle != 0.0), "{case}: {warnings:?}");
        assert!(warnings.iter().all(|w| w.contains("that app's own center")), "{case}: {warnings:?}");
        let step = json!({"sx": 50.0, "sy": 50.0, "basis": "page", "copy": false});
        let mut named = step.clone();
        named["pivot"] = json!("page");
        assert_eq!(*asked.borrow(), [named, step], "{case}");
    }
}

/// An upright dialog preview of a turned box does not establish its center.
#[test]
fn an_older_app_keeps_its_own_center_with_a_dialog_open() {
    let (mut s, asked) = older_with(|app| app.dialog_open = true);
    triangle(&mut s, 30.0);
    let warnings = transform(&mut s, &json!({"scale": 50}));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("that app's own center"));
    let step = json!({"sx": 50.0, "sy": 50.0, "basis": "page", "copy": false});
    let mut named = step.clone();
    named["pivot"] = json!("page");
    assert_eq!(*asked.borrow(), [named, step]);
}

/// When a query for the center fails, or lists no guides array, the move and the scale still run once
/// each, and the answer warns of the center.
#[test]
fn an_older_app_scales_once_when_the_center_probe_fails() {
    let mut app = server();
    triangle(&mut app, 30.0);
    run(&mut app, "object.move", json!({"dx": 20, "dy": 0}));
    run(&mut app, "object.scale", json!({"sx": 50, "sy": 50, "basis": "page", "pivot": "box"}));
    let want = bounds(&mut app);
    for probe in [Some("document.inspect"), Some("guide.list"), Some("prefs.get"), Some("info.readout"), Some("ui.inspect"), None] {
        let (mut s, _) = older_with(|app| {
            app.failed_probe = probe;
            app.malformed_guides = probe.is_none();
        });
        triangle(&mut s, 30.0);
        let warnings = transform(&mut s, &json!({"dx": 20, "scale": 50}));
        assert_eq!(warnings.len(), 1, "{probe:?}: {warnings:?}");
        assert!(warnings[0].contains("that app's own center"), "{probe:?}: {warnings:?}");
        let got = bounds(&mut s);
        assert!(near(got, want), "{probe:?}: {got:?}, want {want:?}");
    }
}

/// A given `origin` is sent as it is, in one request without a `pivot`.
#[test]
fn a_transform_with_an_origin_names_no_center() {
    let (mut s, asked) = older();
    triangle(&mut s, 30.0);
    assert!(transform(&mut s, &json!({"reflect": "vertical", "origin": [10, 20]})).is_empty());
    assert_eq!(*asked.borrow(), [json!({"axis": "vertical", "basis": "page", "origin": [10, 20], "copy": false})]);
}

/// An error other than a refusal of `pivot` or `basis` is returned after one request.
#[test]
fn another_refusal_of_a_transform_is_reported_and_not_tried_again() {
    struct Busy(Asked);
    impl Backend for Busy {
        fn call(&mut self, _: &str, request: Value) -> Result<Value, String> {
            self.0.borrow_mut().push(request);
            Err("a drag is in progress".into())
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "busy app".into()
        }
    }

    let asked = Asked::default();
    let mut s = Server::new(Box::new(Busy(asked.clone())));
    let r = call(&mut s, 71, "transform", json!({"scale": 50}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(text_of(&r).contains("a drag is in progress"), "{r}");
    assert_eq!(asked.borrow().len(), 1);
}
