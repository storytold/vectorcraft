use craft::ui::contract::Role;
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Props as _;
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};

include!("../../tests/support/dialogs/repeater_style/tests.rs");

/// The selected Repeater's sources, in order.
fn sources(panel: &Panel) -> Vec<NodeId> {
    let app = panel.app();
    let state = app.session.active().unwrap();
    repeated_art(&state.doc, state.selection.objects[0]).unwrap().iter().map(|source| source.id).collect()
}

/// Each source button acts on the selected source, and changes nothing while it is dimmed.
#[test]
fn the_source_buttons_act_only_where_they_can() {
    let mut panel = dialog();
    let order = sources(&panel);
    let reversed = [order[1], order[0]];
    let press = |panel: &mut Panel, name: &str, on: bool| {
        let undo = steps(panel);
        assert_eq!(panel.enabled_role(name, Role::BUTTON), on, "{name}");
        panel.click_role(name, Role::BUTTON);
        panel.frame();
        assert_eq!(steps(panel), undo + usize::from(on), "{name}");
        sources(panel)
    };
    for name in ["Replace", "Remove", "Move Earlier", "Move Later"] {
        assert_eq!(press(&mut panel, name, false), order, "no source is selected");
    }
    panel.click("First");
    assert_eq!(press(&mut panel, "Replace", false), order);
    assert_eq!(press(&mut panel, "Add Symbol", false), order);
    assert_eq!(press(&mut panel, "Move Earlier", false), order);
    assert_eq!(press(&mut panel, "Move Later", true), reversed);
    assert_eq!(press(&mut panel, "Move Later", false), reversed);
    assert_eq!(press(&mut panel, "Move Earlier", true), order);
    assert_eq!(press(&mut panel, "Remove", true), [order[1]]);
    panel.click("Second");
    assert_eq!(press(&mut panel, "Remove", false), [order[1]], "a Repeater keeps its only source");
}

/// Add Symbol needs a symbol and puts it last. Replace needs a source too and puts the symbol where the source was.
#[test]
fn add_and_replace_use_the_chosen_symbol() {
    let mut panel = dialog();
    let repeater = panel.app().session.active().unwrap().selection.objects[0];
    let extra = panel.app().run("shape.rectangle", json!({"x": 185, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    panel.app().run("symbol.new", json!({"name": "Dot", "ids": [extra]})).unwrap();
    panel.app().run("select.set", json!({"ids": [repeater.0]})).unwrap();
    panel.frame();
    /// Which of the Repeater's sources are instances of Dot.
    fn dots(panel: &Panel) -> Vec<bool> {
        let ids = sources(panel);
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        ids.iter().map(|id| matches!(&doc.node(*id).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot")).collect()
    }
    assert!(!panel.enabled_role("Add Symbol", Role::BUTTON), "no symbol is chosen");
    panel.click("Symbol");
    panel.click("Dot");
    assert_eq!(source_buttons(&panel), [false; 4], "a symbol alone");
    panel.click("First");
    assert_eq!(source_buttons(&panel), [true, true, false, true], "a symbol and the first source");
    panel.click_role("Replace", Role::BUTTON);
    panel.frame();
    assert_eq!(dots(&panel), [true, false]);
    panel.click_role("Add Symbol", Role::BUTTON);
    panel.frame();
    assert_eq!(dots(&panel), [true, false, true]);
}
