use super::tests_support::*;
use super::*;
use craft::automation::actions::ActionList;
use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;

include!("../../tests/support/panels/actions/tests_playback.rs");

#[test]
fn automatic_align_reaches_the_align_steps_of_a_recorded_batch_run() {
    let key = json!({"command": "object.align", "params": {"horizontal": "center", "to": "key", "artboard": 1}});
    let moved = json!({"command": "object.move", "params": {"dx": 5, "dy": 0}});
    let batch = json!({"commands": [key, moved], "label": "Center", "source": "datasets", "destination": "none"});
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui.actions.replace(ActionList::new());
    let mut aligned = action("Batch Center Auto", &[("action.batch", batch.clone())]);
    model::set_automatic_align_to(&mut aligned, true);
    push_set(&mut app, "Test", vec![action("Batch Center", &[("action.batch", batch.clone())]), aligned]);
    let actions = set_actions(&app, 0);
    assert_eq!(playback::included_commands(&actions[0]), [json!({"command": "action.batch", "params": batch})], "without the option");
    let auto = json!({"command": "object.align", "params": {"horizontal": "center", "to": "auto"}});
    let played = json!({"commands": [auto, moved], "label": "Center", "source": "datasets", "destination": "none"});
    assert_eq!(playback::included_commands(&actions[1]), [json!({"command": "action.batch", "params": played})]);
    assert_eq!(actions[1].steps[0].params, batch, "the stored Batch run keeps its recorded Align target");
}
