use super::super::tests_rectangular_grid::{field_of, set_of, try_confirm};
use super::*;
use crate::VectorcraftApp;
use serde_json::json;
use vectorcraft_engine::Session;

#[test]
fn the_trees_set_the_options() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    open(&mut app);
    // A branch's box sets the flags under it; a mixed branch shows a dash.
    let mut apply = field_of(&app, KIND, "apply");
    set_all(apply.pointer_mut("/appearance/stroke").unwrap(), false);
    assert_eq!(state(&apply["appearance"]["stroke"]), Some(false));
    assert_eq!(state(&apply["appearance"]), None);
    set_of(&mut app, KIND, "apply", apply).unwrap();
    set_of(&mut app, KIND, "sampleSize", json!("5")).unwrap();
    try_confirm(&mut app, KIND).unwrap();
    let o = app.session.prefs.eyedropper;
    assert_eq!(
        (o.sample_size, o.apply.appearance.stroke.dash, o.apply.appearance.fill.color, o.pick_up.appearance.stroke.dash),
        (5, false, true, true)
    );
}
