//! Object › Plug-ins › Apply Last Filter and Last Filter…: the object filter that last ran in the
//! session runs again with the same parameters, or opens its dialog with them, and each filter's
//! dialog opens with the parameters it last ran with. Both items are off before a filter ran and
//! once that filter was removed or installed again.

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use crate::dialogs::plugin::{APPLY_LAST, LAST};
use crate::{VectorcraftApp, dialogs, menus};

include!("../tests/support/tests/last_filter.rs");

/// A filter that runs in the background becomes the last filter only when its result is applied:
/// starting it or canceling it doesn't. Apply Last Filter starts it in the background as its menu
/// item does. With no document open both items are off.
#[test]
fn a_background_run_becomes_the_last_filter_only_when_applied() {
    let mut app = app();
    let id = "test.ui.last.heavy";
    let manifest = format!(r#"{{"id":"{id}","name":"Heavy Last","version":"1","kind":"filter","budget":"heavy"}}"#);
    let wasm = wat::parse_str(tpl::spinning(&manifest, 1_000_000_000, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "allowHeavy": true})).unwrap();
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    assert_eq!(app.last_filters.last_id(), None, "started");
    crate::plugin_runs::cancel_all(&mut app);
    crate::plugin_runs::poll(&mut app);
    assert_eq!(app.last_filters.last_id(), None, "canceled");

    // As its result would be applied: `plugin.run` with its parameters.
    dialogs::plugin::record(&mut app, &json!({"id": id, "params": {}}));
    assert_eq!(app.run(APPLY_LAST, json!({})).unwrap()["background"], true, "in the background, as its menu item runs it");
    crate::plugin_runs::cancel_all(&mut app);

    // A filter with parameters, so Last Filter… would open its dialog.
    let with_params = "test.ui.last.nodoc";
    install(&mut app, &filter(with_params, "No Document", N));
    let mut empty = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    dialogs::plugin::record(&mut empty, &json!({"id": with_params, "params": {"n": 7}}));
    assert_eq!(empty.last_filters.last_id(), Some(with_params));
    assert!(!menus::enabled(&empty, APPLY_LAST) && !menus::enabled(&empty, LAST), "no document");
    assert_eq!(dialogs::plugin::apply_last(&mut empty), Err("no document open".into()));
    assert_eq!(dialogs::plugin::open_last(&mut empty), Err("no document open".into()));
    assert!(top(&empty).is_none(), "no dialog opens without a document");
}

/// The native menu reads its rows again when the filter that ran last changes, also when nothing
/// else changed.
#[test]
fn the_native_menu_follows_the_last_filter() {
    let mut app = app();
    let (a, b) = ("test.ui.last.native.a", "test.ui.last.native.b");
    install(&mut app, &filter(a, "Native A", N));
    install(&mut app, &filter(b, "Native B", N));
    dialogs::plugin::record(&mut app, &json!({"id": a, "params": {}}));
    let before = crate::menus::model::state_key(&app, None);
    dialogs::plugin::record(&mut app, &json!({"id": b, "params": {}}));
    assert_ne!(crate::menus::model::state_key(&app, None), before);
}
