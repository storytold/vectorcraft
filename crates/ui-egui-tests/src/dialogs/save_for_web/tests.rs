//! Save for Web (Legacy), driven through the hosted dialog and its pump as an agent drives it.

use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::{Services, VectorcraftApp};

/// A request before a window is ready must fail explicitly rather than lose its continuation.
#[test]
fn an_early_web_export_refuses_a_replacement_without_a_window() {
    for exists in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("sfw-early-request");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({})).unwrap();
        app.services.exists = Some(Arc::new(move |_| exists));
        let path = dir.join("page.gif");
        let result = app.run("file.saveForWeb", json!({"path": path.to_string_lossy(), "format": "gif"}));
        if exists {
            assert!(result.unwrap_err().contains("window is not ready"));
            assert!(!path.exists());
        } else {
            result.unwrap();
            assert!(std::fs::read(path).unwrap().starts_with(b"GIF89a"));
        }
    }
}
