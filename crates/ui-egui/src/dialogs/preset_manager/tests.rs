use serde_json::json;

use super::*;
use crate::VectorcraftApp;
use crate::dialogs::flattener_presets;

/// A refused batch queues no Rename, so the saved preset keeps its name and nothing is saved.
#[test]
fn a_refused_batch_queues_nothing() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("flattener.presets.save", json!({"name": "Mine"})).unwrap();
    flattener_presets::open(&mut app, Some("Mine"));
    crate::dialogs::batch::refused_in::<PresetManager>(&app, &[("name", json!("Renamed")), ("noSuchField", json!(1))]);
    let (name, events) = app.dialogs().unwrap().with(|h| h.get_mut::<PresetManager>().map(|m| (m.name.clone(), m.take_events()))).unwrap();
    assert_eq!(name.as_deref(), Some("Mine"));
    assert!(events.is_empty(), "{events:?}");
}
