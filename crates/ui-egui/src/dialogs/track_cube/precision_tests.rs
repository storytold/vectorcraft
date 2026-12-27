use super::*;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::{Remember as _, Role};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use egui::{Key, Modifiers};
use serde_json::Value;
use serde_json::json;
use vectorcraft_effects::CLASSIC_ROTATE;

fn fields(panel: &Panel) -> DialogFields {
    panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().fields().clone())
}

fn stored(panel: &Panel, node: u64) -> Value {
    panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params.clone()
}

#[test]
fn screen_plane_keys_preserve_the_untouched_rotation_axes_through_preview_and_ok() {
    let initial = [17.234567, 23.456789, 9.06];
    for (key, z) in [(Key::PageDown, 10.06), (Key::PageUp, 8.06)] {
        for save in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let node = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run(
                "effect.apply",
                json!({"effect": CLASSIC_ROTATE, "ids": [node], "item": null,
                "params": {"rotationX": initial[0], "rotationY": initial[1], "rotationZ": initial[2]}}),
            )
            .unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            panel.app().run("effect.dialog", json!({"effect": CLASSIC_ROTATE, "index": 0, "item": null})).unwrap();
            panel.frame();
            panel.frame();
            assert!(panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().is_previewing()));
            let read = |value: &DialogFields| ROTATION_KEYS.map(|key| value.number(key).unwrap());
            assert_eq!(read(&fields(&panel)), initial, "the real dialog opens on the exact fractional rotations");
            panel.click_role("Track cube", Role::SLIDER);
            assert_eq!(read(&fields(&panel)), initial, "a click without a drag moves no axis");
            panel.key(key, Modifiers::NONE);
            let expected = [initial[0], initial[1], z];
            assert_eq!(read(&fields(&panel)), expected, "a screen-plane turn changes only Euler Z");
            let preview = stored(&panel, node);
            assert_eq!(ROTATION_KEYS.map(|key| preview[key].as_f64().unwrap()), expected);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            panel.click(if save { "OK" } else { "Cancel" });
            panel.frame();
            panel.frame();
            assert!(!panel.app().dialogs().unwrap().with(|host| host.is_open::<HostedParamDialog>()));
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + usize::from(save));
            if save {
                let applied = stored(&panel, node);
                assert_eq!(ROTATION_KEYS.map(|key| applied[key].as_f64().unwrap()), expected);
                panel.app().run("edit.undo", json!({})).unwrap();
            }
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}
