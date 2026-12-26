use super::*;
use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, TEXT};
use craft_geom::Point;
use egui::{Modifiers, PointerButton, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/canvas/value_box/tests.rs");

/// Paste keeps its place among the keys of one frame: a digit typed before it stays in front of the pasted text, and
/// Enter after it draws the pasted size, with no objects pasted.
#[test]
fn paste_keeps_its_order_in_one_frame() {
    let (mut app, ctx) = with_clipboard("mm");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, [key(Key::Num4, "4"), vec![Event::Paste("mm".into())], key(Key::Enter, "")].concat());
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(4.0)).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1, "the circle and no pasted objects");
}

/// A paste chord that brings no paste event, with Enter in the same frame, pastes the clipboard's text before Enter
/// draws the circle, and pastes no objects.
#[test]
fn a_paste_chord_without_a_paste_event_pastes_before_enter() {
    let (mut app, ctx) = with_clipboard("12mm");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, [chord(Key::V), key(Key::Enter, "")].concat());
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(12.0)).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1, "the circle and no pasted objects");
}

/// A picture or file the host read from a paste pastes nothing while the box is open, as a text field takes none;
/// Paste in Place still pastes it.
#[test]
fn a_host_paste_of_art_pastes_nothing_while_the_box_is_open() {
    let (mut app, ctx) = with_clipboard("");
    let svg = vectorcraft_engine::cmd::clipboard::Flavour {
        mime: vectorcraft_engine::cmd::clipboard::SVG,
        data: br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#.to_vec(),
    };
    let closed = VectorcraftApp::paste_origin(&ctx);
    assert!(!closed.value_box);
    place_first_point(&mut app, &ctx);
    let open = VectorcraftApp::paste_origin(&ctx);
    assert!(open.value_box);
    let before = objects(&app);
    app.paste_from_host(&ctx, svg.clone(), Modifiers::COMMAND, open);
    assert_eq!(objects(&app), before);
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    // A paste that came before the pass that opened the box, read once the box has the keys, pastes no art either.
    app.status("");
    app.paste_from_host(&ctx, svg.clone(), Modifiers::COMMAND, closed);
    assert_eq!(objects(&app), before);
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    // Paste in Place is not a text paste: it pastes the art with the box open, as its key does.
    app.paste_from_host(&ctx, svg.clone(), Modifiers { shift: true, ..Modifiers::COMMAND }, open);
    assert!(objects(&app) > before, "Paste in Place pastes the art");
    let before = objects(&app);
    step(&mut app, &ctx, key(Key::Escape, ""));
    step(&mut app, &ctx, key(Key::Escape, ""));
    let closed = VectorcraftApp::paste_origin(&ctx);
    assert!(!closed.value_box);
    app.paste_from_host(&ctx, svg, Modifiers::COMMAND, closed);
    assert!(objects(&app) > before, "the box closed, the art is pasted");
}

/// A paste the host is still reading when Enter closes the box goes where the keys were when it came: it pastes no art.
#[test]
fn a_host_paste_read_after_the_box_closed_still_pastes_no_art() {
    let (mut app, ctx) = with_clipboard("");
    let svg = vectorcraft_engine::cmd::clipboard::Flavour {
        mime: vectorcraft_engine::cmd::clipboard::SVG,
        data: br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#.to_vec(),
    };
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    // The page's paste event comes while the box has the keys, and its file is read after Enter.
    let origin = VectorcraftApp::paste_origin(&ctx);
    step(&mut app, &ctx, key(Key::Enter, ""));
    assert!(circle(&app).is_some(), "Enter draws the circle");
    let before = objects(&app);
    app.paste_from_host(&ctx, svg, Modifiers::COMMAND, origin);
    assert_eq!(objects(&app), before, "the late read pastes no art");
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
}

/// Desktop automation invoking an edit from the open menu uses the same value-box ownership rule.
#[test]
fn automation_edits_with_the_menu_open_act_on_the_value_box() {
    for (title, command) in [("Select", "select.all"), ("Edit", "edit.copy"), ("Edit", "edit.cut")] {
        let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num2, "2")]);
        let art = selected(&app);
        let before = objects(&app);
        click_menu(&mut app, &ctx, title);
        assert!(craft::ui::menu::bar::is_open(&ctx));
        let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": command}));
        assert_eq!(reply["result"]["handledBy"], "valueBox", "{command}: {reply}");
        assert_eq!(objects(&app), before);
        assert_eq!(selected(&app), art);
    }
}
