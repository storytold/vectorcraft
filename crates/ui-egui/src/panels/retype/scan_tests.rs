use egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, RawInput};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::xform::BLUE;

use super::{TINT, runs_on_canvas, scanning};
use crate::VectorcraftApp;
use crate::panels::retype::show;
use crate::tests::panel_harness::Panel;

include!("../../tests/support/panels/retype/scan/tests.rs");

#[test]
fn exit_ends_the_mode_and_shows_the_favorites_listed() {
    let app = found();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Exit"));
    panel.click("Exit");
    assert!(!panel.shows("Exit"), "the button goes with the mode");
    assert!(!scanning(&panel.app()));
    assert!(!panel.app().ui.retype.favorites_only, "no font listed is a favorite, so all stay");
    let e = panel.app().run("retype.pick", json!({"at": [50, 90]})).unwrap_err();
    assert!(e.contains("not in scan mode"), "{e}");

    let mut app = found();
    let listed = list(&mut app);
    app.ui.favorite_fonts.push(listed["fonts"][0]["family"].as_str().unwrap().to_owned());
    assert_eq!(app.run("retype.exitScan", json!({})).unwrap(), listed, "the list stays");
    assert!(app.ui.retype.favorites_only, "a listed font is a favorite");
    find(&mut app);
    assert!(!app.ui.retype.favorites_only, "a new search lists every font");
    // A filter the user set stays.
    let mut panel = Panel::new(app, show);
    panel.click("Show Favorites");
    panel.click("Exit");
    find(&mut panel.app());
    assert!(panel.app().ui.retype.favorites_only);
}

#[test]
fn the_mode_ends_when_its_words_or_its_tool_change() {
    type Change = (&'static str, fn(&mut VectorcraftApp));
    let ends: [Change; 5] = [
        ("the selection", |app| app.run("select.set", json!({"ids": []})).map(drop).unwrap()),
        ("the document", |app| app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 9, "height": 9})).map(drop).unwrap()),
        ("another document", |app| app.run("file.new", json!({})).map(drop).unwrap()),
        ("the tool", |app| app.select_tool("rectangle")),
        ("a reset", |app| app.run("retype.reset", json!({})).map(drop).unwrap()),
    ];
    for (what, change) in ends {
        let mut app = found();
        assert!(runs_on_canvas(&app), "{what}");
        change(&mut app);
        app.poll_finished_work();
        assert_eq!(state(&mut app), json!({"scanning": false, "groups": [], "picked": null}), "{what}");
    }
    // The Hand works while the mode waits for its tool.
    let mut app = found();
    app.select_tool("hand");
    app.poll_finished_work();
    assert!(scanning(&app) && !runs_on_canvas(&app));
    app.select_tool("directSelection");
    app.poll_finished_work();
    assert!(runs_on_canvas(&app), "the next tool chosen need not be the one before the Hand");
}

/// A search can end while the Zoom tool is chosen: that tool goes on, and the next one is the one the mode replaces.
#[test]
fn a_search_that_ends_with_a_view_tool_waits_for_another_tool() {
    for view in ["hand", "zoom", "rotateView"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        select_words(&mut app);
        app.select_tool(view);
        find(&mut app);
        app.poll_finished_work();
        assert!(scanning(&app) && !runs_on_canvas(&app), "{view} still moves the view");
        app.select_tool("selection");
        app.poll_finished_work();
        assert!(runs_on_canvas(&app), "{view}");
        app.select_tool("rectangle");
        app.poll_finished_work();
        assert!(!scanning(&app), "{view}");
    }
}

/// Is a word tinted as the one picked?
fn tinted(out: &egui::FullOutput) -> bool {
    let [r, g, b] = BLUE;
    let tint = Color32::from_rgba_unmultiplied(r, g, b, TINT);
    let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
    shapes.iter().any(|shape| matches!(shape, egui::Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color == tint)))
}

#[test]
fn a_click_picks_a_word_a_drag_draws_a_marquee_and_escape_leaves() {
    let (mut app, mut draw) = on_canvas();
    let before = app.session.doc().unwrap().doc.clone();
    let selection = app.session.doc().unwrap().selection.clone();
    let s = state(&mut app);
    assert_eq!(s["picked"]["group"], json!(0), "{s}");
    assert!(tinted(&draw(&mut app, vec![])), "the words picked are tinted");

    let at = on_screen(&app, middle(&s, 1, 0));
    draw(&mut app, vec![vec![Event::PointerMoved(at)], button(at, true), button(at, false)]);
    assert_eq!(state(&mut app)["picked"]["group"], json!(1), "the click picks the word under it; status: {}", app.ui.status);
    assert_eq!(first_matched(&app, "Source Serif 4"), 3);

    let area = [20.0, 150.0, 300.0, 250.0];
    let [from, to] = [[area[0], area[1]], [area[2], area[3]]].map(|p| on_screen(&app, p));
    let moved = |p: Pos2| vec![Event::PointerMoved(p)];
    // A tool key does not take the drag over.
    let m = |pressed| vec![Event::Key { key: Key::M, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }];
    let middle = from.lerp(to, 0.5);
    draw(&mut app, vec![moved(from), button(from, true), moved(middle), m(true), m(false), moved(to), button(to, false)]);
    assert_eq!(app.session.tool_id(), "selection");
    let picked = state(&mut app)["picked"].clone();
    assert_eq!(picked["group"], json!(null), "the drag is a marquee: {picked}");
    let sides: Vec<f64> = picked["area"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
    assert_eq!(sides.len(), 4);
    for (side, drawn) in sides.iter().zip(area) {
        assert!((side - drawn).abs() < 1.0, "{picked}");
    }
    assert_eq!(list(&mut app)["shapes"], json!(3));

    // A click beside every word picks nothing and does not reach the Selection tool, which would deselect.
    let beside = on_screen(&app, [300.0, 380.0]);
    draw(&mut app, vec![moved(beside), button(beside, true), button(beside, false)]);
    assert!(app.ui.status.contains("No word with a border is there"), "{}", app.ui.status);
    assert_eq!(state(&mut app)["picked"], picked);

    // Escape ends the mode alone, and the tool has the canvas again.
    let escape = |pressed| vec![Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }];
    let out = draw(&mut app, vec![escape(true), escape(false)]);
    assert!(!scanning(&app) && !tinted(&out));
    assert_eq!(app.session.doc().unwrap().selection, selection, "nothing in the mode changes the selection");
    assert!(app.session.doc().unwrap().doc == before, "nor the document");
    draw(&mut app, vec![moved(beside), button(beside, true), button(beside, false)]);
    assert!(app.session.doc().unwrap().selection.objects.is_empty(), "the Selection tool takes the click");
}
