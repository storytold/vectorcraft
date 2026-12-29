use super::*;
use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, TEXT};
use craft_geom::Point;
use egui::{Modifiers, PointerButton, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/canvas/value_box/tests.rs");

/// After the first click, digits and a unit typed with no other click size the circle toward the pointer, and Enter
/// draws it. The letters of the unit choose no tool.
#[test]
fn a_size_typed_after_the_first_point_draws_that_circle() {
    let (mut app, ctx) = first_point();
    for (k, text) in [(Key::Num3, "3"), (Key::Num0, "0"), (Key::M, "m"), (Key::M, "m")] {
        step(&mut app, &ctx, key(k, text));
    }
    assert_eq!(app.session.tool_id(), "circle");
    assert_eq!(shown(&mut app).unwrap()[0].text, "30mm");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let d = Unit::Millimeters.to_pt(30.0);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - d).abs() < 1e-6 && (r.x0 - 100.0).abs() < 1e-6 && (r.center().y - 100.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Keys of one frame keep their order: Backspace takes off the character before it, Tab goes to the angle after the
/// size, and what follows types the angle. The box still shows after Escape empties it, until the next one.
#[test]
fn the_keys_of_one_frame_reach_the_box_in_order() {
    let (mut app, ctx) = first_point();
    let events = [key(Key::Num5, "5"), key(Key::Backspace, ""), key(Key::Num7, "7"), key(Key::Tab, ""), key(Key::Num9, "9"), key(Key::Num0, "0")];
    step(&mut app, &ctx, events.concat());
    step(&mut app, &ctx, vec![]);
    let cells = shown(&mut app).unwrap();
    assert_eq!(cells.iter().map(|c| (c.text.as_str(), c.typed, c.active)).collect::<Vec<_>>(), [("7", true, false), ("90", true, true)]);
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed), "the first Escape empties the box");
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).is_none() && circle(&app).is_none(), "the second drops the first point");
    // What follows an Escape or an Enter that leaves the box open is typed in it.
    for stays in [Key::Escape, Key::Enter] {
        let (mut app, ctx) = first_point();
        step(&mut app, &ctx, [key(Key::Num5, "5"), key(Key::Plus, "+"), key(stays, ""), key(Key::Num8, "8")].concat());
        let text = if stays == Key::Escape { "8" } else { "5+8" };
        assert_eq!(shown(&mut app).unwrap()[0].text, text, "{stays:?}");
    }
}

/// A press and release delivered before the frame's Enter leave no barriers blocking the text after them.
#[test]
fn text_after_enter_and_a_click_in_one_frame_reaches_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("5+".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(
        &mut app,
        &ctx,
        vec![
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            button(true),
            button(false),
            Event::Text("8".into()),
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+8");
    assert!(circle(&app).is_none());
}

/// Text after the first press in the same frame reaches the new box once; text before the press stays out.
#[test]
fn text_in_the_frame_of_the_first_point_reaches_the_box() {
    let (mut app, ctx) = circle_tool();
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(&mut app, &ctx, vec![Event::Text("8".into())]);
    assert!(shown(&mut app).is_none());
    step(&mut app, &ctx, vec![Event::Text("9".into()), button(true), button(false), Event::Text("30".into())]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the first click reaches the new box before Enter from the same frame draws the circle.
#[test]
fn enter_in_the_frame_of_the_first_point_follows_its_text() {
    let (mut app, ctx) = circle_tool();
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(
        &mut app,
        &ctx,
        vec![
            button(true),
            button(false),
            Event::Text("30".into()),
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the second click in the same frame does not change the circle the click draws from the typed size.
#[test]
fn text_after_the_second_click_does_not_change_the_circle() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("30".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![button(true), button(false), Event::Text("5".into())]);
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// A key the box does not take keeps its meaning: Space types nothing in it, and a shifted digit's symbol types no
/// digit.
#[test]
fn other_keys_stay_out_of_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, key(Key::Space, " "));
    let hash = |pressed| Event::Key { key: Key::Num3, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT };
    step(&mut app, &ctx, vec![hash(true), Event::Text("#".into()), hash(false)]);
    step(&mut app, &ctx, key(Key::V, "v"));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed));
    assert_eq!(app.session.tool_id(), "circle");
}

/// Paste with the box open types the first line of the clipboard's text in the active value, leaving out what a value
/// does not take, and pastes no objects; Enter then draws that circle. With the box closed, Paste pastes objects.
#[test]
fn paste_with_the_box_open_types_the_value_and_pastes_no_objects() {
    let (mut app, ctx) = with_clipboard("  50 mm\n7");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("  50 mm\n7".into())]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "50mm");
    assert_eq!(objects(&app), before, "nothing is pasted on the artboard");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(50.0)).abs() < 1e-6, "{r:?}");
    // The box is closed: Paste pastes the copied rectangle.
    let drawn = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("  50 mm\n7".into())]);
    step(&mut app, &ctx, vec![]);
    assert!(objects(&app) > drawn, "the box closed, Paste pastes objects");
}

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

/// A paste that waits behind the first point's click types once; with Enter after it, the circle takes the pasted size
/// and no objects are pasted, and a later paste with the box closed pastes objects.
#[test]
fn a_deferred_paste_runs_once_even_if_enter_closes_the_box() {
    for submit in [false, true] {
        let (mut app, ctx) = with_clipboard("30");
        let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let before = objects(&app);
        step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
        // The first press defers the release and the keys that follow it.
        let mut events = vec![button(true), button(false), Event::Paste("30".into())];
        if submit {
            events.extend(key(Key::Enter, ""));
        }
        step(&mut app, &ctx, events);
        step(&mut app, &ctx, vec![]);
        if submit {
            let r = circle(&app).expect("a circle is drawn");
            assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
            assert_eq!(objects(&app), before + 1);
            assert!(shown(&mut app).is_none());
            step(&mut app, &ctx, vec![Event::Paste("30".into())]);
            assert_eq!(objects(&app), before + 2, "a new paste reaches the artboard");
        } else {
            assert_eq!(shown(&mut app).unwrap()[0].text, "30");
            assert_eq!(objects(&app), before);
        }
    }
}

/// A Paste Without Formatting press with no paste event and a Paste press with its event each type at their own place
/// among the keys.
#[test]
fn each_paste_stays_with_its_own_press() {
    let (mut app, ctx) = with_clipboard("1");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    let plain = Modifiers { alt: true, ..Modifiers::COMMAND };
    let press = |modifiers, pressed| Event::Key { key: Key::V, physical_key: None, pressed, repeat: false, modifiers };
    step(
        &mut app,
        &ctx,
        [
            vec![Event::ModifiersChanged(plain), press(plain, true), press(plain, false), Event::ModifiersChanged(Modifiers::NONE)],
            key(Key::Num2, "2"),
            vec![
                Event::ModifiersChanged(Modifiers::COMMAND),
                press(Modifiers::COMMAND, true),
                Event::Paste("3".into()),
                press(Modifiers::COMMAND, false),
                Event::ModifiersChanged(Modifiers::NONE),
            ],
        ]
        .concat(),
    );
    assert_eq!(shown(&mut app).unwrap()[0].text, "123");
    assert_eq!(objects(&app), before);
}

/// A picture or empty text pasted in the open box leaves its value, says so and pastes no objects, even with Enter in
/// the same frame.
#[test]
fn image_and_empty_text_pastes_leave_the_value_alone() {
    let image = || Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::BLACK)));
    for event in [image(), Event::Paste(String::new())] {
        let (mut app, ctx) = with_clipboard("99");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        let before = objects(&app);
        step(&mut app, &ctx, vec![event]);
        assert_eq!(shown(&mut app).unwrap()[0].text, "3");
        assert_eq!(app.ui.status, "The clipboard holds no text to paste");
        assert_eq!(objects(&app), before);
    }

    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    step(&mut app, &ctx, [vec![image()], key(Key::Enter, "")].concat());
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 3.0).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1);
}

/// A paste event that brings the clipboard's text, as the paste keys do on macOS and Linux, types the text of a Copy
/// whose formats could not be written when it brings the text the clipboard kept, as a paste into a text field does.
/// Other text it brings drops that copy.
#[test]
fn a_paste_event_takes_a_failed_copy_s_text() {
    let (mut app, ctx) = after_a_failed_copy();
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    let before = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("99".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "125", "after a failed Copy");
    // Other text the event brought is typed even while the clipboard holds the earlier text, and drops that copy.
    step(&mut app, &ctx, vec![Event::Paste("42".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "12542", "another app's copy");
    step(&mut app, &ctx, vec![Event::Paste("99".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1254299", "the failed Copy was dropped");
    assert_eq!(objects(&app), before);
}

/// While another app holds the clipboard open, a paste event after a failed Copy types nothing and says so when it
/// brings the text the clipboard held, or no text: whether another app has copied since can't be told. The failed Copy
/// is kept, so a paste once the clipboard is free types its text. Other text is another app's copy, and is typed.
#[test]
fn a_paste_event_from_a_busy_clipboard_keeps_a_failed_copy() {
    let image = || Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::BLACK)));
    let text = |text: &str| Event::Paste(text.into());
    for (emptied, event, refused, free, expected) in [
        (false, text("99"), true, text("99"), "125"),
        (false, image(), true, text("99"), "125"),
        (true, image(), true, image(), "125"),
        (false, text("42"), false, text("99"), "14299"),
    ] {
        let clipboard: Box<dyn ClipboardBackend> =
            if emptied { Box::new(crate::tests::sysclip::write_emptying_clipboard("99")) } else { Box::new(HeldOpen("99".into())) };
        let (mut app, ctx) = after_a_failed_copy_with(crate::Services { clipboard: Some(clipboard), ..Default::default() });
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num1, "1"));
        let free_clipboard = std::mem::replace(&mut app.clipboard, craft::platform::clipboard::Clipboard::new(Occupied));
        app.status("");
        let case = format!("emptied {emptied}, {event:?}");
        step(&mut app, &ctx, vec![event]);
        assert_eq!(shown(&mut app).unwrap()[0].text, if refused { "1" } else { "142" }, "{case}");
        assert_eq!(app.ui.status, if refused { BUSY_PASTE } else { "" }, "{case}");
        app.clipboard = free_clipboard;
        step(&mut app, &ctx, vec![free]);
        assert_eq!(shown(&mut app).unwrap()[0].text, expected, "{case}, then free");
    }
}

/// A menu's Paste while another app holds the clipboard open says so, not that the clipboard holds no text, and leaves
/// the value alone; from the Edit menu and from an automation client alike.
#[test]
fn a_menu_paste_from_a_busy_clipboard_says_so() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for automation in [false, true] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        app.clipboard = craft::platform::clipboard::Clipboard::new(Occupied);
        if automation {
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(BUSY)), "{r}");
        } else {
            let menu = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
            crate::shortcuts::run_fired(&mut app, &ctx, &menu);
        }
        assert_eq!(app.ui.status, BUSY, "automation {automation}");
        assert_eq!(shown(&mut app).unwrap()[0].text, "3", "automation {automation}");
    }
}

/// A Paste with no text on the clipboard types nothing, pastes no objects and says so.
#[test]
fn a_paste_with_no_text_says_so() {
    let (mut app, ctx) = with_clipboard("");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    step(&mut app, &ctx, chord(Key::V));
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    assert_eq!(objects(&app), before);
}

/// Edit › Paste and Paste Without Formatting from the menu type in the open box and paste no objects.
#[test]
fn the_edit_menu_s_paste_types_in_the_open_box() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let menu = |id: &str| Fired::new(craft::keymap::CommandRef::new(id), FireSource::Menu, FirePhase::Press, 0.0);
    let before = objects(&app);
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.paste"));
    assert_eq!(shown(&mut app).unwrap()[0].text, "25");
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.pasteWithoutFormatting"));
    assert_eq!(shown(&mut app).unwrap()[0].text, "2525");
    assert_eq!(objects(&app), before);
}

/// An automation client's `ui.menu.invoke` of Paste and Paste Without Formatting with no params types in the open box
/// as the menu items do; with params, and from `engine.execute`, they paste objects.
#[test]
fn an_automation_menu_paste_types_in_the_open_box() {
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    for (command, expected) in [("edit.paste", "25"), ("edit.pasteWithoutFormatting", "2525")] {
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": command}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["handledBy"], "valueBox", "{r}");
        assert_eq!(shown(&mut app).unwrap()[0].text, expected);
    }
    assert_eq!(objects(&app), before, "nothing is pasted on the artboard");
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste", "params": {"dx": 5, "dy": 5}}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"]["handledBy"].is_null(), "{r}");
    let pasted = objects(&app);
    assert!(pasted > before, "Paste with params pastes objects");
    let r = crate::testing::control_reply(&mut app, "engine.execute", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(objects(&app) > pasted, "engine.execute pastes objects");
}

/// An automation client's menu Paste with no text on the clipboard fails, leaves the value alone and pastes no objects.
#[test]
fn an_automation_menu_paste_with_no_text_fails() {
    let (mut app, ctx) = with_clipboard("");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "The clipboard holds no text to paste", "{r}");
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
    assert_eq!(objects(&app), before);

    // Text the value takes none of fails too.
    let (mut app, ctx) = with_clipboard("#");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "The value box took none of the pasted text", "{r}");
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
}

/// Automation invoking the same menu row while Edit is open also types in the canvas value box.
#[test]
fn automation_menu_paste_with_the_edit_menu_open_reaches_the_value_box() {
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    click_edit_menu(&mut app, &ctx);
    assert!(craft::ui::menu::bar::is_open(&ctx), "the Edit menu is open");
    let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["handledBy"], "valueBox", "{reply}");
    assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "25");
    assert_eq!(objects(&app), before);
}

/// While a panel control that takes no text has the keys, Paste from its key or from an automation client types nothing
/// in the open box: the canvas does not have the keys.
#[test]
fn paste_leaves_the_box_alone_while_a_panel_control_has_the_keys() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    for automation in [false, true] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a panel's button")));
        if automation {
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
            assert!(r["result"]["handledBy"].is_null(), "{r}");
        } else {
            let pressed = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Key, FirePhase::Press, 0.0);
            crate::shortcuts::run_fired(&mut app, &ctx, &pressed);
        }
        let typed = shown(&mut app).map(|cells| cells[0].text.clone());
        assert!(typed.as_deref().is_none_or(|text| text == "3"), "automation {automation}: {typed:?}");
    }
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

/// Cmd+A with the box open selects the typed value, so a digit typed after it in the same frame replaces it; the
/// selected art stays selected and nothing else is selected.
#[test]
fn select_all_in_the_box_selects_its_value_and_not_the_art() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num0, "0")]);
    let art = selected(&app);
    step(&mut app, &ctx, [chord(Key::A), key(Key::Num5, "5")].concat());
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "5");
    assert_eq!(selected(&app), art, "the document's Select All did not run");
}

/// Copy with the box open puts the active value's text on the clipboard; Cut does too and empties it, and Enter in the
/// same frame then draws the circle the pointer sizes. The art stays, and the app's own clipboard keeps the earlier copy.
#[test]
fn copy_and_cut_in_the_box_copy_its_value_and_leave_the_art() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num0, "0")]);
    let before = objects(&app);
    let clipboard = app.session.clipboard.clone();
    let outs = [step(&mut app, &ctx, vec![Event::Copy]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["30"]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30", "Copy leaves the value");
    let outs = [step(&mut app, &ctx, [vec![Event::Cut], key(Key::Enter, "")].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["30"]);
    assert_eq!(objects(&app), before + 1, "the rectangle stays and the circle is drawn");
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 40.0).abs() < 1e-6, "Cut emptied the value, so the pointer sized it: {r:?}");
    assert_eq!(app.session.clipboard, clipboard, "the document's Copy and Cut did not run");
}

/// [`clip_chord`] with the clipboard event sent before the press.
fn clip_chord_event_first(key: Key, event: Event) -> Vec<Event> {
    let mut events = clip_chord(key, event);
    events.swap(1, 2);
    events
}

/// With nothing typed, Copy and Cut take the value the pointer gives and leave it. Cut of a typed angle empties that value
/// only: the typed diameter stays.
#[test]
fn copy_and_cut_take_the_active_value_as_the_box_shows_it() {
    let (mut app, ctx) = typed_with_art_selected(&[]);
    let pointer = shown(&mut app).unwrap();
    let outs = [step(&mut app, &ctx, vec![Event::Copy]), step(&mut app, &ctx, vec![Event::Cut]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), [pointer[0].text.clone(), pointer[0].text.clone()]);
    assert_eq!(shown(&mut app), Some(pointer), "nothing typed to empty");

    step(&mut app, &ctx, key(Key::Num3, "3"));
    step(&mut app, &ctx, [key(Key::Tab, ""), key(Key::Num4, "4"), key(Key::Num5, "5")].concat());
    let outs = [step(&mut app, &ctx, vec![Event::Cut]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["45"]);
    let cells = shown(&mut app).unwrap();
    assert_eq!((cells[0].text.as_str(), cells[0].typed, cells[1].typed), ("3", true, false));
}

/// A Paste in the frame of a Cut types the value just cut, not the text the clipboard held before the frame. A Paste in
/// a later frame types what the clipboard holds then.
#[test]
fn a_paste_after_a_cut_in_one_frame_types_the_cut_value() {
    let (mut app, ctx) = with_clipboard("5");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, [key(Key::Num3, "3"), key(Key::Num0, "0")].concat());
    step(&mut app, &ctx, [clip_chord(Key::X, Event::Cut), clip_chord(Key::V, Event::Paste("5".into()))].concat());
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    step(&mut app, &ctx, vec![Event::Paste("5".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "305");
}

/// A Copy key and the Copy event sent with it are one copy, two Copy chords in one frame are two, also when the platform
/// sends only the press of one and only the event of the other, and a Cut key with its Cut event, in either order,
/// empties the value once: a second Cut would copy the value the pointer gives.
#[test]
fn a_chord_and_its_clipboard_event_are_one_edit() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num7, "7")]);
    let outs = [step(&mut app, &ctx, clip_chord(Key::C, Event::Copy)), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7"]);
    let twice = [clip_chord(Key::C, Event::Copy), clip_chord_event_first(Key::C, Event::Copy)].concat();
    let outs = [step(&mut app, &ctx, twice), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7", "7"]);
    let outs = [step(&mut app, &ctx, [chord(Key::C), key(Key::Num8, "8"), vec![Event::Copy]].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7", "78"]);
    let outs = [step(&mut app, &ctx, clip_chord_event_first(Key::X, Event::Cut)), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["78"]);
    assert!(!shown(&mut app).unwrap()[0].typed);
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

/// A Cut key pressed while the box shows no value does not take the digit typed after it in the same frame. As other
/// shortcuts between the tool's clicks, it runs no document command either.
#[test]
fn a_cut_key_with_no_value_shown_leaves_the_digit_typed_after_it() {
    let (mut app, ctx) = typed_with_art_selected(&[]);
    app.session.prefs.measurement_labels = false;
    step(&mut app, &ctx, vec![]);
    let before = objects(&app);
    let outs = [step(&mut app, &ctx, [chord(Key::X), key(Key::Num7, "7")].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), Vec::<String>::new());
    assert_eq!(shown(&mut app).unwrap()[0].text, "7");
    assert_eq!(objects(&app), before);
}

/// An automation client's `ui.menu.invoke` of Select All, Copy and Cut with no params acts on the open box. With params, or
/// while a panel control has the keys, it acts on the document.
#[test]
fn an_automation_menu_edit_acts_on_the_open_box() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num9, "9")]);
    let art = selected(&app);
    let clipboard = app.session.clipboard.clone();
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.copy", "params": {"art": false}}));
    assert_eq!((&r["ok"], r["result"]["handledBy"].is_null()), (&json!(true), true), "{r}");
    assert_ne!(app.session.clipboard, clipboard, "the selected art was copied");
    let requests = [json!({"command": "select.all"}), json!({"command": "edit.copy", "params": null}), json!({"command": "edit.cut", "params": {}})];
    for request in requests {
        let command = &request["command"];
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", request.clone());
        assert_eq!(r["result"]["handledBy"], "valueBox", "{command}: {r}");
    }
    let outs = [step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["9", "9"]);
    assert!(!shown(&mut app).unwrap()[0].typed);
    assert_eq!(selected(&app), art);

    ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a panel's button")));
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "select.all"}));
    assert!(r["result"]["handledBy"].is_null(), "{r}");
    assert_eq!(selected(&app).len(), objects(&app), "the document's Select All ran");
}
