//! `transform` on a connected app from before the `pivot` of `object.scale` and `object.reflect`.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};

use super::{Server, call, id_of, server, text_of};
use crate::{Backend, Headless};

/// The scales and reflections an [`Older`] app was asked for: each one's params.
type Asked = Rc<RefCell<Vec<Value>>>;

/// An app that refuses a scale or a reflection with a `pivot`, and without an `origin` acts about the
/// center of the turned bounding box.
struct Older {
    app: Headless,
    asked: Asked,
    dialog_open: bool,
}

impl Backend for Older {
    fn call(&mut self, method: &str, mut request: Value) -> Result<Value, String> {
        if self.dialog_open && method == "ui.inspect" {
            return Ok(json!({"dialogs": [{"key": "addon.arrange.offset"}]}));
        }
        if method == "engine.execute" && matches!(request["command"].as_str(), Some("object.scale" | "object.reflect")) {
            self.asked.borrow_mut().push(request["params"].clone());
            if request["params"].get("pivot").is_some() {
                return Err(format!(
                    "invalid parameters for `{}`: unknown parameter `pivot`; the command takes: ids, origin, basis, copy",
                    request["command"].as_str().unwrap()
                ));
            }
            if request["params"].get("origin").is_none_or(Value::is_null) {
                request["params"]["pivot"] = json!("box");
            }
        }
        self.app.call(method, request)
    }
    fn has_ui(&self) -> bool {
        self.dialog_open
    }
    fn describe(&self) -> String {
        "older app".into()
    }
}

fn older() -> (Server, Asked) {
    older_with_dialog(false)
}

fn older_with_dialog(dialog_open: bool) -> (Server, Asked) {
    let asked = Asked::default();
    (Server::new(Box::new(Older { app: Headless::with_document(), asked: asked.clone(), dialog_open })), asked)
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
    let doc: Value = serde_json::from_str(&text_of(&call(s, 80, "doc_inspect", json!({"depth": 0})))).unwrap();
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
        let (mut old, _) = older();
        let mut new = server();
        triangle(&mut old, 30.0);
        triangle(&mut new, 30.0);
        let before = bounds(&mut old);
        let warnings = transform(&mut old, &args);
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
/// reports are not what it transforms about: a box that is not turned, a guide or an anchor selected,
/// Use Preview Bounds or Measure Type by Glyph Bounds, or a drag in progress. The scale runs once after the refusal, with no
/// `origin`, and the answer warns of the center unless the box is not turned.
#[test]
fn an_older_app_keeps_its_own_center_when_the_reported_bounds_do_not_give_it() {
    type Prepare = fn(&mut Server, u64);
    let cases: [(&str, f64, Prepare); 6] = [
        ("not turned", 0.0, |_, _| {}),
        ("a guide", 30.0, |s, id| {
            run(s, "guide.add", json!({"vertical": true, "pos": 300}));
            run(s, "select.set", json!({"ids": [id]}));
            run(s, "guide.select", json!({"indexes": [0], "toggle": true}));
        }),
        ("an anchor", 30.0, |s, id| run(s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}))),
        ("preview bounds", 30.0, |s, _| run(s, "prefs.set", json!({"key": "usePreviewBounds", "value": true}))),
        ("glyph bounds", 30.0, |s, _| run(s, "prefs.set", json!({"key": "typeGlyphBounds", "value": true}))),
        ("a drag", 30.0, |s, _| {
            let events = json!([{"kind": "down", "x": 128, "y": 66}, {"kind": "drag", "x": 148, "y": 66}, {"kind": "drag", "x": 168, "y": 66}]);
            let r = call(s, 51, "pointer_gesture", json!({"events": events}));
            assert_eq!(r["isError"], false, "{r}");
            let shown = call(s, 52, "run_command", json!({"command": "info.readout"}));
            assert!(text_of(&shown).contains("\"drag\""), "the triangle is being dragged: {shown}");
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

/// With a dialog open in the window, whose preview the reported bounds may show, the older app keeps
/// its own center and the answer warns of it.
#[test]
fn an_older_app_keeps_its_own_center_with_a_dialog_open() {
    let (mut s, asked) = older_with_dialog(true);
    triangle(&mut s, 30.0);
    let warnings = transform(&mut s, &json!({"scale": 50}));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("that app's own center"));
    let step = json!({"sx": 50.0, "sy": 50.0, "basis": "page", "copy": false});
    let mut named = step.clone();
    named["pivot"] = json!("page");
    assert_eq!(*asked.borrow(), [named, step]);
}

/// A given `origin` is sent as it is, in one request without a `pivot`.
#[test]
fn a_transform_with_an_origin_names_no_center() {
    let (mut s, asked) = older();
    triangle(&mut s, 30.0);
    assert!(transform(&mut s, &json!({"reflect": "vertical", "origin": [10, 20]})).is_empty());
    assert_eq!(*asked.borrow(), [json!({"axis": "vertical", "basis": "page", "origin": [10, 20], "copy": false})]);
}

/// Only the refusal of `pivot` is tried again: any other error is the answer after one request.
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
