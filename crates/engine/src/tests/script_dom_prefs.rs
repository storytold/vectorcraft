//! The script object model: `app.preferences`, the matrix functions of `app` and `app.copy`,
//! `app.cut` and `app.paste`.

use serde_json::{Value, json};

use crate::*;

include!("support/script_dom_prefs.rs");

#[test]
fn only_copies_that_fill_the_clipboard_and_are_kept_are_counted() {
    let mut s = Session::new();
    s.clipboard_copied = true;
    s.note_copy();
    assert_eq!(s.copies, 0);
    assert!(!s.clipboard_copied);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(s.copies, 1);
    assert!(s.clipboard_copied);
    // A batch that copies and then fails puts the count back with the clipboard.
    s.execute("clipboard.importSvg", &json!({"svg": "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"5\" height=\"5\"/></svg>"})).unwrap();
    assert!(!s.clipboard_copied);
    let batch = json!({"commands": [{"command": "edit.copy", "params": {}}, {"command": "no.such", "params": {}}]});
    assert!(s.execute("command.batch", &batch).is_err());
    assert_eq!(s.copies, 1);
    assert!(!s.clipboard_copied);
}

#[test]
fn a_copy_or_cut_the_run_puts_back_is_not_reported() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    // The clipboard holds a copy from before the run.
    s.execute("edit.copy", &json!({})).unwrap();
    let copies = s.copies;
    let boundary = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [boundary, art]})).unwrap();
    s.execute("object.repeater.make", &json!({})).unwrap();
    s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    let geometry = s.repeater_geometry_clipboard.clone();
    assert!(geometry.is_some());
    s.execute("object.repeater.options", &json!({"spaceX": 3})).unwrap();
    // No command result reaches the script, so each command below is put back.
    crate::script::TEST_RESULT_BYTES.with(|b| b.set(Some(1)));
    let r = run(
        &mut s,
        "try { vc.run('object.repeater.geometry.copy'); } catch (e) { vc.log(e.name); }\
         try { vc.run('command.batch', {commands: [{command: 'edit.copy', params: {}}]}); } catch (e) { vc.log(e.name); }\
         try { vc.run('edit.cut'); } catch (e) { vc.log(e.name); }\
         try { vc.run('edit.copy'); } catch (e) { vc.log(e.name); }\
         try { vc.run('artboard.copy', {indices: [0]}); } catch (e) { vc.log(e.name); }\
         try { vc.run('clipboard.importSvg', {svg: '<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"5\" height=\"5\"/></svg>'}); }\
         catch (e) { vc.log(e.name); }",
    );
    crate::script::TEST_RESULT_BYTES.with(|b| b.set(None));
    let r = r.unwrap();
    assert_eq!(r["log"], json!(["RangeError", "RangeError", "RangeError", "RangeError", "RangeError", "RangeError"]), "{r}");
    assert_eq!(s.repeater_geometry_clipboard, geometry);
    assert_eq!(r.get("copied"), None, "{r}");
    assert_eq!(s.copies, copies);
    assert!(s.clipboard_copied);
    assert!(s.active().unwrap().doc.node(NodeId(a)).is_some());
}
