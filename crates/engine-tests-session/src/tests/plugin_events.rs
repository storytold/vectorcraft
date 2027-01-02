//! Events plug-ins react to (`events`, `vc_event`): each event reaches the plug-ins that name it,
//! once, after the change; a burst of selection changes in one frame is one event; a handler only
//! reads; and a handler that keeps failing stops being called.

use serde_json::json;
use vectorcraft_plugins::wat as tpl;

#[test]
fn lifecycle_subscriptions_require_events_permission_and_unique_names() {
    for event in ["document.activated", "document.closed"] {
        for (permissions, events, expected) in
            [(r#"["progress"]"#, json!([event]), "needs the permission"), (r#"["progress","events"]"#, json!([event, event]), "twice")]
        {
            let manifest = format!(
                r#"{{"id":"test.events.lifecycle_admission","name":"Test","kind":"filter","api":2,"permissions":{permissions},"events":{events}}}"#
            );
            let wasm = wat::parse_str(tpl::reacting(&manifest, tpl::HOST_IMPORTS, tpl::LOG_EVENT)).unwrap();
            let error = match vectorcraft_plugins::Plugin::load(&wasm, vectorcraft_plugins::Limits::default()) {
                Ok(_) => panic!("invalid subscription accepted"),
                Err(error) => error,
            };
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
