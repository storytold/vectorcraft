use serde_json::json;
use vectorcraft_tools::curvature_circle::ID as TOOL;

use crate::VectorcraftApp;
use vectorcraft_engine::Session;

/// `tool.setOption` takes only the values the options take, and an invalid one changes none.
#[test]
fn invalid_values_are_errors_and_change_nothing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    for values in [
        json!({"annotateRadius": false, "constantRadius": "no"}),
        json!({"annotateRadius": false, "snapTolerance": 0}),
        json!({"annotateRadius": false, "size": 3}),
    ] {
        assert!(app.run("tool.setOption", json!({"tool": TOOL, "values": values})).is_err(), "{values}");
        assert_eq!(app.session.tool_options_of(TOOL)["annotateRadius"], json!(true));
    }
}

/// Without a window the dialog cannot open, and `tool.options` says so instead of reporting it open.
#[test]
fn without_a_window_opening_the_options_is_an_error() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert!(app.run("tool.options", json!({"tool": TOOL})).is_err());
}
