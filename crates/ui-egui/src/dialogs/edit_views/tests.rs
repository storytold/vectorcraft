use serde_json::json;

use crate::VectorcraftApp;

#[test]
fn it_needs_a_saved_view() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    assert!(super::open(&mut app).is_err());
    assert!(!app.any_dialog_open());
}
