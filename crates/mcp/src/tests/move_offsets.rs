use serde_json::{Value, json};

use super::{Server, call, id_of, server, text_of};

fn inspect(s: &mut Server, id: u64) -> Value {
    serde_json::from_str(&text_of(&call(s, id, "doc_inspect", json!({})))).unwrap()
}

fn path(s: &mut Server, id: u64, d: &str) -> u64 {
    id_of(&call(s, id, "draw_path", json!({"d": d})))
}

fn child(doc: &Value, id: u64) -> Value {
    doc["layers"][0]["children"].as_array().unwrap().iter().find(|node| node["id"] == id).unwrap().clone()
}

#[test]
fn transform_rejects_malformed_move_offsets_before_selection_or_copy() {
    let mut s = server();
    let first = path(&mut s, 1, "M40 40 L60 40 L60 60 L40 60 Z");
    let second = path(&mut s, 2, "M100 100 L130 100 L130 140 L100 140 Z");
    let before = inspect(&mut s, 3);
    assert_eq!(before["selection"], json!([second]));

    let cases = [("dx", json!({"ids": [first], "dx": "bad", "copy": true})), ("dy", json!({"ids": [first], "dx": 10, "dy": "bad", "copy": true}))];
    for (index, (field, args)) in cases.into_iter().enumerate() {
        let request_id = 4 + index as u64 * 2;
        let result = call(&mut s, request_id, "transform", args);
        assert_eq!(result["isError"], true, "{field}: {result}");
        assert!(text_of(&result).contains(field), "{field}: {result}");
        assert_eq!(inspect(&mut s, request_id + 1), before, "{field}");
    }

    // The recorded request omits dx and must still move a copy down by 10 points.
    let result = call(&mut s, 8, "transform", json!({"ids": [first], "dy": 10, "copy": true}));
    assert_eq!(result["isError"], false, "{result}");
    let reply: Value = serde_json::from_str(&text_of(&result)).unwrap();
    assert_eq!(reply["applied"], json!(["move"]));
    let after = inspect(&mut s, 9);
    assert_eq!(reply["ids"], after["selection"]);
    let copied = reply["ids"][0].as_u64().unwrap();
    assert_ne!(copied, first);
    assert_ne!(copied, second);
    let original_before = child(&before, first);
    let original_after = child(&after, first);
    let second_after = child(&after, second);
    let copy_after = child(&after, copied);
    assert_eq!(original_after["bounds"], original_before["bounds"]);
    assert_eq!(second_after["bounds"], child(&before, second)["bounds"]);
    assert_eq!(copy_after["bounds"]["x"], original_before["bounds"]["x"]);
    assert_eq!(copy_after["bounds"]["y"], original_before["bounds"]["y"].as_f64().unwrap() + 10.0);
    assert_eq!(copy_after["bounds"]["width"], original_before["bounds"]["width"]);
    assert_eq!(copy_after["bounds"]["height"], original_before["bounds"]["height"]);
    let before_history = before["history"].as_array().unwrap();
    let after_history = after["history"].as_array().unwrap();
    assert_eq!(after_history.len(), before_history.len() + 1);
    assert_eq!(after_history.last(), Some(&json!("Move")));

    // Null keeps the engine's optional-number default while a negative numeric offset is applied.
    let result = call(&mut s, 10, "transform", json!({"ids": [second], "dx": null, "dy": -7}));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(serde_json::from_str::<Value>(&text_of(&result)).unwrap(), json!({"applied": ["move"]}));
    let after_null = inspect(&mut s, 11);
    let moved = child(&after_null, second);
    let second_before = child(&before, second);
    assert_eq!(moved["bounds"]["x"], second_before["bounds"]["x"]);
    assert_eq!(moved["bounds"]["y"], second_before["bounds"]["y"].as_f64().unwrap() - 7.0);
    assert_eq!(after_null["history"].as_array().unwrap().last(), Some(&json!("Move")));
}

#[test]
fn transform_returns_copy_ids_for_each_first_operation_and_in_place() {
    for (applied, mut args) in [
        (json!(["rotate"]), json!({"rotate": 25})),
        (json!(["scale"]), json!({"scale": 150})),
        (json!(["reflect"]), json!({"reflect": "vertical"})),
        (json!(["shear"]), json!({"shear": 20})),
        (json!([]), json!({})),
    ] {
        let mut s = server();
        let original = path(&mut s, 1, "M40 40 L70 40 L40 60 Z");
        let before = child(&inspect(&mut s, 2), original);
        args["copy"] = json!(true);
        let result = call(&mut s, 3, "transform", args);
        assert_eq!(result["isError"], false, "{result}");
        let reply: Value = serde_json::from_str(&text_of(&result)).unwrap();
        assert_eq!(reply["applied"], applied);
        let after = inspect(&mut s, 4);
        assert_eq!(reply["ids"], after["selection"]);
        let copied = reply["ids"].as_array().unwrap();
        assert_eq!(copied.len(), 1);
        let copied = copied[0].as_u64().unwrap();
        assert_ne!(copied, original);
        assert_eq!(child(&after, original)["bounds"], before["bounds"]);
        if applied == json!([]) {
            assert_eq!(child(&after, copied)["bounds"], before["bounds"]);
        }
    }
}

#[test]
fn transform_copies_the_explicit_selection_once_for_combined_steps() {
    let mut s = server();
    let first = path(&mut s, 1, "M40 40 L60 40 L60 60 L40 60 Z");
    let second = path(&mut s, 2, "M100 100 L130 100 L130 140 L100 140 Z");
    let before = inspect(&mut s, 3);
    let invalid = call(&mut s, 4, "transform", json!({"ids": [first], "copy": true, "dx": 10, "scale": 0}));
    assert_eq!(invalid["isError"], true, "{invalid}");
    assert_eq!(inspect(&mut s, 5), before);

    let result = call(&mut s, 6, "transform", json!({"ids": [first, second], "copy": true, "dx": 10, "scale": 200, "origin": [0, 0]}));
    assert_eq!(result["isError"], false, "{result}");
    let reply: Value = serde_json::from_str(&text_of(&result)).unwrap();
    assert_eq!(reply["applied"], json!(["move", "scale"]));
    let after = inspect(&mut s, 7);
    let copied = reply["ids"].as_array().unwrap();
    assert_eq!(copied.len(), 2);
    let selected = after["selection"].as_array().unwrap();
    assert_eq!(selected.len(), copied.len());
    assert!(selected.iter().all(|id| copied.contains(id)));
    let children = |doc: &Value| doc["layers"][0]["children"].as_array().unwrap().len();
    assert_eq!(children(&after), children(&before) + copied.len());
    let center_x = |bounds: &Value| bounds["x"].as_f64().unwrap() + bounds["width"].as_f64().unwrap() / 2.0;
    for id in [first, second] {
        let bounds = child(&before, id)["bounds"].clone();
        assert_eq!(child(&after, id)["bounds"], bounds);
        assert!(copied.iter().any(|copied_id| {
            let copy_bounds = child(&after, copied_id.as_u64().unwrap())["bounds"].clone();
            center_x(&copy_bounds) == (center_x(&bounds) + 10.0) * 2.0 && copy_bounds["width"].as_f64().unwrap() > bounds["width"].as_f64().unwrap()
        }));
    }
}
