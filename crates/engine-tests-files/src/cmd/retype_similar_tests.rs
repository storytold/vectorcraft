use super::*;
use serde_json::json;

include!("../../../engine/src/tests/support/cmd/retype/similar/tests.rs");

#[test]
fn the_command_lists_fonts_of_the_built_in_table_and_changes_nothing() {
    let mut s = session();
    outlined(&mut s, "Handgloves", "Source Serif 4", "Regular");
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("type.retypeSimilar", &json!({"count": 3})).unwrap();
    assert_eq!(r["truncated"], false);
    let fonts = r["fonts"].as_array().unwrap();
    assert!((1..=3).contains(&fonts.len()), "{r}");
    for f in fonts {
        assert!(!FontDb::global().has_family(f["family"].as_str().unwrap()), "{r}");
        assert!((0.0..=1.0).contains(&f["likeness"].as_f64().unwrap()), "{r}");
    }
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn a_count_that_is_not_a_whole_number_from_1_to_50_is_an_error() {
    let mut s = session();
    outlined(&mut s, "Hand", "Source Sans 3", "Regular");
    for bad in [json!(0), json!(51), json!(-1), json!(2.5), json!("10"), json!(true)] {
        let e = s.execute("type.retypeSimilar", &json!({"count": bad})).unwrap_err().to_string();
        assert!(e.contains("`count` must be a whole number from 1 to 50"), "{bad}: {e}");
    }
}
