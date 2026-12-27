use egui::accesskit::{Action, Live, Node, Role};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/panels/retype/scan/tests.rs");

#[test]
fn a_search_borders_the_words_and_lists_the_fonts_of_the_largest() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    select_words(&mut app);
    assert_eq!(state(&mut app), json!({"scanning": false, "groups": [], "picked": null}));
    let before = app.session.doc().unwrap().doc.clone();
    find(&mut app);
    let s = state(&mut app);
    assert_eq!(s["scanning"], json!(true));
    let borders: Vec<(usize, Value)> =
        s["groups"].as_array().unwrap().iter().map(|g| (g["areas"].as_array().unwrap().len(), g["shapes"].clone())).collect();
    assert_eq!(borders, vec![(2, json!(11)), (1, json!(3))], "two borders in the sans, one in the serif: {s}");
    assert_eq!(s["picked"], json!({"group": 0, "area": s["groups"][0]["areas"][0]}), "{s}");
    assert_eq!(first_matched(&app, "Source Sans 3"), 11, "the fonts of the words picked, not of all of them");
    assert_eq!(list(&mut app)["shapes"], json!(11), "so a font can match every shape");
    assert!(app.session.doc().unwrap().doc == before, "the document does not change");
}

#[test]
fn a_pick_lists_the_fonts_of_the_word_it_is_in() {
    let mut app = found();
    let s = state(&mut app);
    app.run("retype.pick", json!({"at": middle(&s, 1, 0)})).unwrap();
    assert_eq!(first_matched(&app, "Source Serif 4"), 3);
    assert_eq!(state(&mut app)["picked"]["group"], json!(1));
    app.run("retype.pick", json!({"at": middle(&s, 0, 1)})).unwrap();
    assert_eq!(first_matched(&app, "Source Sans 3"), 11, "every word in the font counts");
    assert_eq!(state(&mut app)["picked"], json!({"group": 0, "area": s["groups"][0]["areas"][1]}));
    // A pick that is none leaves the list and the word picked.
    let (listed, picked) = (list(&mut app), state(&mut app));
    let area = json!([20.0, 150.0, 300.0, 250.0]);
    let bad = [
        (json!({"at": [590, 10]}), "No word with a border is there"),
        (json!({"at": [1]}), "`at` must be [x, y]"),
        (json!({}), "takes `at` or `area`"),
        (json!({"at": [50, 90], "area": area}), "takes `at` or `area`"),
        (json!({"at": [50, 90], "installed": false}), "`installed` goes with `area`"),
        (json!({"area": area, "installed": 1}), "`installed` must be true or false"),
        (json!({"area": [300, 150, 20, 250]}), "`area` must be [x0, y0, x1, y1]"),
    ];
    for (p, why) in bad {
        let e = app.run("retype.pick", p.clone()).unwrap_err();
        assert!(e.contains(why), "{p}: {e}");
        assert_eq!((list(&mut app), state(&mut app)), (listed.clone(), picked.clone()), "{p}");
    }
}

#[test]
fn a_marquee_searches_the_shapes_in_it() {
    let mut app = found();
    let words = state(&mut app);
    let area = json!([20.0, 150.0, 300.0, 250.0]);
    let r = app.run("retype.pick", json!({"area": area, "installed": false})).unwrap();
    assert_eq!(r["shapes"], json!(3), "{r}");
    assert_eq!(first_matched(&app, "Source Serif 4"), 3);
    let s = state(&mut app);
    assert_eq!(s["picked"], json!({"group": null, "area": area}));
    assert_eq!(s["groups"], words["groups"], "the borders stay");
    // A word picked then lists its group again.
    let r = app.run("retype.pick", json!({"at": middle(&s, 0, 0)})).unwrap();
    assert_eq!(r["shapes"], json!(11), "{r}");
    assert_eq!(first_matched(&app, "Source Sans 3"), 11);
    let r = app.run("retype.pick", json!({"area": [300.0, 10.0, 390.0, 60.0], "installed": false})).unwrap();
    assert_eq!((r["shapes"].clone(), r["fonts"].clone()), (json!(0), json!([])), "a marquee around nothing lists no font: {r}");
}

/// The arrow keys pick the borders in turn, and assistive technology reads the borders and hears each pick.
#[test]
fn the_arrow_keys_pick_the_borders_in_turn_and_say_which() {
    let (mut app, _) = on_canvas();
    let s = state(&mut app);
    let before = app.session.doc().unwrap().doc.clone();
    let ctx = app.ui_ctx().clone().unwrap();
    let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 850.0));
    let mut time = 100.0;
    let mut frame = |app: &mut VectorcraftApp, key, pressed| {
        time += 1.0;
        let events = vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }];
        let input = RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() };
        crate::testing::app_frame(app, &ctx, input).platform_output.accesskit_update.expect("the frame publishes accessibility nodes").nodes
    };
    // The two borders in the sans come before the one in the serif, and the last leads to the first.
    let turns = [
        (Key::ArrowRight, 0, 1, "Word area 2 of 3, "),
        (Key::ArrowDown, 1, 0, "Word area 3 of 3, Source Serif 4 "),
        (Key::ArrowRight, 0, 0, "Word area 1 of 3, "),
        (Key::ArrowLeft, 1, 0, "Word area 3 of 3, Source Serif 4 "),
        (Key::ArrowUp, 0, 1, "Word area 2 of 3, "),
    ];
    for (key, group, area, said) in turns {
        let nodes = frame(&mut app, key, true);
        assert_eq!(state(&mut app)["picked"], json!({"group": group, "area": s["groups"][group]["areas"][area]}), "{key:?}");
        let announced = nodes.iter().any(|(_, node)| {
            node.role() == Role::Status && node.live() == Some(Live::Polite) && node.label().is_some_and(|label| label.contains(said))
        });
        assert!(announced, "{key:?}: the pick is announced");
        let nodes = frame(&mut app, key, false);
        let mode = nodes.iter().find(|(_, node)| node.label() == Some("Retype scan mode")).map(|(_, node)| node);
        let mode = mode.unwrap_or_else(|| panic!("{key:?}: the mode is in the tree"));
        assert!(mode.value().is_some_and(|value| value.starts_with(said)), "{key:?}: {:?}", mode.value());
        assert!(mode.supports_action(Action::Increment) && mode.supports_action(Action::Decrement), "{key:?}");
        let border = |node: &Node| node.role() == Role::GraphicsObject && node.label().is_some_and(|label| label.starts_with("Word area "));
        assert_eq!(nodes.iter().filter(|(_, node)| border(node)).count(), 3, "{key:?}: a node for each border");
    }
    assert!(app.session.doc().unwrap().doc == before, "the arrows move nothing");
}

/// A press on a border of one search, let go once another search has replaced the borders, picks none of the new ones.
#[test]
fn a_press_does_not_outlast_the_borders_it_was_made_on() {
    let (mut app, mut draw) = on_canvas();
    let s = state(&mut app);
    let at = on_screen(&app, middle(&s, 1, 0));
    draw(&mut app, vec![vec![Event::PointerMoved(at)], button(at, true)]);
    find(&mut app);
    draw(&mut app, vec![button(at, false)]);
    assert_eq!(state(&mut app)["picked"]["group"], json!(0), "the words with the largest border stay picked");
}
