//! Character and paragraph styles in the script object model.

use serde_json::{Value, json};

use crate::script::TEST_RESULT_BYTES;
use crate::*;

include!("support/script_styles.rs");

/// The steps of one batch a script runs keep one copy of a document's style lists, however many of
/// them change the lists.
#[test]
fn the_steps_of_a_batch_keep_one_copy_of_the_style_lists() {
    let (mut s, _) = doc_with("Hello");
    let commands: Vec<Value> = (0..20).map(|i| json!({"command": "charStyle.new", "params": {"name": format!("S{i}"), "attrs": {}}})).collect();
    s.script_in_run = true;
    let r = s.execute("command.batch", &json!({"commands": commands}));
    s.script_in_run = false;
    r.unwrap();
    assert_eq!(char_names(&s).len(), 20);
    assert_eq!(crate::script::retained_style_lists(&s), 1);
}

/// A removal or rename whose result cannot cross to the script is put back, and the style's object
/// still names the style after it.
#[test]
fn a_style_change_that_is_put_back_keeps_the_style_object() {
    let (mut s, _) = doc_with("Hello");
    s.execute("charStyle.new", &json!({"name": "B", "attrs": {}})).unwrap();
    TEST_RESULT_BYTES.with(|b| b.set(Some(1)));
    let r = run(
        &mut s,
        &format!(
            "{DOC} var a = cs.getByName('B');\
             try {{ a.remove(); }} catch (e) {{ vc.log(e.name); }}\
             try {{ vc.run('charStyle.delete', {{name: 'B'}}); }} catch (e) {{ vc.log(e.name); }}\
             try {{ a.name = 'C'; }} catch (e) {{ vc.log(e.name); }}\
             vc.log([a.name, a === cs.getByName('B'), cs.length]);"
        ),
    );
    TEST_RESULT_BYTES.with(|b| b.set(None));
    let r = r.unwrap();
    assert_eq!(r["log"], json!(["RangeError", "RangeError", "RangeError", ["B", true, 2]]), "{r}");
    assert!(char_names(&s).contains(&"B".to_string()), "{:?}", char_names(&s));
}
