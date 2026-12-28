use crate::Session;
use serde_json::{Value, json};

include!("../../../engine/src/tests/support/cmd/retype/fonts/tests.rs");

#[test]
fn a_count_that_is_not_a_whole_number_from_1_to_96_is_an_error() {
    let mut s = session();
    let a = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 30}));
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    for bad in [json!(0), json!(97), json!(-1), json!(2.5), json!("10"), json!(true)] {
        let e = s.execute("type.retypeFonts", &json!({"count": bad})).unwrap_err().to_string();
        assert!(e.contains("`count` must be a whole number from 1 to 96"), "{bad}: {e}");
    }
}

#[test]
fn a_script_that_is_not_all_roman_or_japanese_is_an_error() {
    let mut s = session();
    let a = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 30}));
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    for bad in [json!("latin"), json!("Roman"), json!(""), json!(1), json!(true), json!(["roman"])] {
        let params = json!({"script": bad});
        let e = s.execute("type.retypeFonts", &params).unwrap_err().to_string();
        assert!(e.contains("`script` must be all, roman or japanese"), "{bad}: {e}");
        // The search the panel runs away from the command refuses it before it starts.
        let e = crate::cmd::RetypeRun::prepare(&s, "type.retypeFonts", &params).err().expect("refused").to_string();
        assert!(e.contains("`script` must be all, roman or japanese"), "{bad}: {e}");
    }
}

#[test]
fn matching_enablement_requires_a_closed_outline_in_the_selection() {
    let mut s = session();
    let enabled = crate::cmd::find_command("type.retypeFonts").unwrap().enabled;
    let open = s.execute("path.create", &json!({"d": "M10 10 L50 10 L50 60"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [open]})).unwrap();
    assert!(enabled(&s).is_err(), "open-only paths are not searchable");

    let closed = s.execute("path.create", &json!({"d": "M10 100 L50 100 L50 140 Z"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [closed]})).unwrap();
    assert!(enabled(&s).is_ok(), "a closed path is searchable");
    s.execute("select.set", &json!({"ids": [open, closed]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    assert!(enabled(&s).is_ok(), "a group with a closed path is searchable");
}
