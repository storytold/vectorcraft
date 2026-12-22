//! The docked tool rail while the Properties panel's font menu is open, and while a menu the rail opened is.

use super::*;
use crate::toolbar::RAIL_RUNS;

/// How many times `frames` showed a tool rail.
fn rail_runs_in(h: &mut Harness, frames: impl FnOnce(&mut Harness)) -> usize {
    let before = RAIL_RUNS.with(std::cell::Cell::get);
    frames(h);
    RAIL_RUNS.with(std::cell::Cell::get) - before
}

/// The font family of the selected type, with the font menu's preview.
fn family(h: &Harness) -> Option<String> {
    crate::panels::character::first_selected_text(&h.app).map(|text| text.first_style().font_family)
}

/// Presses and releases `key` in one frame with `modifiers` held.
fn press(h: &mut Harness, key: egui::Key, modifiers: egui::Modifiers) {
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    h.frame(vec![Event::ModifiersChanged(modifiers), event(true), event(false), Event::ModifiersChanged(egui::Modifiers::NONE)]);
}

/// A popup the Properties panel opened leaves the Tools column to replay: no frame of the open font menu runs it, whether
/// the pointer rests, the keys or the pointer move to another font or the wheel scrolls the list, also when the last
/// press was in the rail. A menu the rail opened runs it in every pass. The test adds fonts, so it runs in a process of
/// its own.
#[test]
fn the_tool_rail_replays_while_the_font_menu_is_open() {
    if !crate::testing::in_own_process("panel_docking::tests::font_menu::the_tool_rail_replays_while_the_font_menu_is_open") {
        return;
    }
    let _faces = crate::testing::add_menu_faces();
    let mut h = settled();
    let text = h.app.run("text.create", json!({"x": 40, "y": 140, "text": "HHHH", "size": 36, "font": "Menu Face 10"})).unwrap();
    h.app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
    h.frames(12);
    let canvas = h.canvas();
    // The last press is in the rail, and the keyboard focus goes to the field without another.
    let tool = h.named("Selection Tool", egui::accesskit::Role::Button).expect("the Tools panel shows the Selection tool").center();
    h.click(tool);
    h.frame(vec![Event::PointerMoved(canvas.center())]);
    let field = h.nodes.iter().find(|(_, node)| node.label() == Some("Font family")).expect("the Properties panel shows the font of the type");
    let (target_node, bounds) = (field.0, field.1.bounds().expect("the field has a place"));
    assert!(bounds.x0 > f64::from(canvas.right()), "the field is in the dock right of the canvas: {bounds:?}");
    let (action, target_tree) = (egui::accesskit::Action::Focus, egui::accesskit::TreeId::ROOT);
    h.frame(vec![Event::AccessKitActionRequest(egui::accesskit::ActionRequest { action, target_tree, target_node, data: None })]);
    h.frames(2);
    press(&mut h, egui::Key::ArrowDown, egui::Modifiers::ALT);
    h.frames(10);
    let popups = craft::ui::runtime::overlay::open_popups(&h.ctx);
    assert_eq!(popups.len(), 1, "the font menu is the one open popup: {popups:?}");

    let opened = rail_runs_in(&mut h, |h| h.frames(10));
    assert_eq!(column_runs(&h)[..2], [false, true], "the open menu runs the Properties column and not the Tools column");
    let walked = rail_runs_in(&mut h, |h| {
        // Three rows down, which brings the rows after the type's font into view.
        for _ in 0..3 {
            press(h, egui::Key::ArrowDown, egui::Modifiers::NONE);
            h.frames(3);
        }
    });
    assert_eq!(family(&h).as_deref(), Some("Menu Face 13"), "the row the keys reach previews its font");
    let row = h.labeled("Menu Face 11").expect("the menu shows the row two above").center();
    let report = |h: &Harness| {
        let names = ["Menu Face 05", "Menu Face 11", "Menu Face 13"];
        let access = names.map(|name| h.labeled(name));
        let painted = names.map(|name| painted_text(h, |text| text == name));
        let pointer = h.ctx.input(|input| input.pointer.latest_pos());
        let popups = craft::ui::runtime::overlay::open_popups(&h.ctx);
        format!("pointer {pointer:?}, family {:?}, {names:?} access {access:?}, painted {painted:?}, popups {popups:?}", family(h))
    };
    let before = report(&h);
    let mut after_move = None;
    let hovered = rail_runs_in(&mut h, |h| {
        h.frame(vec![Event::PointerMoved(row)]);
        after_move = Some(report(h));
        h.frames(9);
    });
    assert_eq!(
        family(&h).as_deref(),
        Some("Menu Face 11"),
        "the row under the pointer previews its font; moved to {row:?}; before: {before}; after move: {after_move:?}; settled: {}",
        report(&h)
    );
    let scrolled = rail_runs_in(&mut h, |h| {
        for _ in 0..10 {
            h.frame(vec![craft::ui::testing::pointer::wheel(-0.5)]);
        }
    });
    assert_eq!((opened, walked, hovered, scrolled), (0, 0, 0, 0), "no frame of the open font menu runs the rail");

    press(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    h.frames(12);
    assert!(craft::ui::runtime::overlay::open_popups(&h.ctx).is_empty(), "Escape closes the menu");
    assert_eq!(family(&h).as_deref(), Some("Menu Face 10"), "Escape brings the font back");

    let pen = h.named("Pen Tool", egui::accesskit::Role::Button).expect("the Tools panel shows the Pen tool").center();
    let secondary = |pressed| Event::PointerButton { pos: pen, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(pen), secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frame(vec![Event::PointerMoved(canvas.center())]);
    h.frames(3);
    assert!(!craft::ui::runtime::overlay::open_popups(&h.ctx).is_empty(), "a secondary click opens a menu of the Pen group");
    assert!(rail_runs_in(&mut h, |h| h.frames(5)) >= 5, "the rail runs in every pass of a menu it opened");
}
