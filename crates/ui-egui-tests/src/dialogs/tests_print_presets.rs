//! Print presets in the UI: the Print dialog's preset list and Save Preset…, and Edit → Print
//! Presets (New…, Edit…, Delete, Import…, Export…) with its preset editor, and `file.print` with
//! a preset's name.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

#[test]
fn file_print_with_params_prints_a_preset_by_name() {
    let written: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
    let w = written.clone();
    let write = move |_: &str, b: &[u8]| {
        w.borrow_mut().push(b.to_vec());
        Ok(())
    };
    let mut app = VectorcraftApp::new(Session::new(), Services { write: Some(Box::new(write)), ..Default::default() });
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 4})).unwrap();
    app.run("print.presets.save", json!({"name": "Sheet", "settings": {"artboards": "range", "range": "4"}})).unwrap();
    let r = app.run("file.print", json!({"path": "/tmp/sheet.pdf", "preset": "Sheet"})).unwrap();
    assert_eq!(r["pages"], 1, "{r}");
    assert_eq!(vectorcraft_pdf::info(&written.borrow()[0], None).unwrap().pages.len(), 1);
}
