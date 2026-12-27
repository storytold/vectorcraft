use crate::Session;
use serde_json::json;

#[test]
fn plain_shapes_alone_start_no_run_away_from_the_command() {
    // A rectangle and a bar are plain: the search reads no installed font for them, so the
    // command runs at once.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let bar = s.execute("shape.rectangle", &json!({"x": 10, "y": 100, "width": 4, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [rect, bar]})).unwrap();
    for (cmd, p) in [("type.retype", json!({})), ("type.retype", json!({"tolerance": 0.05})), ("type.retypeFonts", json!({}))] {
        assert!(super::RetypeRun::prepare(&s, cmd, &p).unwrap().is_none(), "{cmd} {p}");
    }
}

#[test]
fn installed_must_be_a_bool_or_null() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for cmd in ["type.retype", "type.retypeFonts"] {
        for bad in [json!(1), json!("yes"), json!([])] {
            let e = s.execute(cmd, &json!({"installed": bad})).unwrap_err().to_string();
            assert!(e.contains("`installed` must be true, false or null"), "{cmd} {bad}: {e}");
        }
    }
    // false: no installed font is read, and the result says so.
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["installed"], json!({"read": 0, "skipped": 0}), "{r}");
}
