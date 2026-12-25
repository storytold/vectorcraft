use egui::accesskit::{Action, Live, Node, Role};
use egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, RawInput};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::xform::BLUE;

use super::{TINT, runs_on_canvas, scanning};
use crate::VectorcraftApp;
use crate::panels::retype::show;
use crate::tests::panel_harness::Panel;

/// `text` at `x`, `y`, 30 points, outlined: the outlines' group.
fn outlined(app: &mut VectorcraftApp, x: f64, y: f64, text: &str, font: &str) -> Value {
    let p = json!({"x": x, "y": y, "text": text, "size": 30, "font": font, "style": "Regular"});
    let id = app.run("text.create", p).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app.run("type.createOutlines", json!({})).unwrap()["ids"][0].clone()
}

/// Selects, in `app`, "Ranking" and, apart from it, "Find" in Source Sans 3 and "Wxy" in Source Serif 4, outlined, with
/// the Selection tool.
fn select_words(app: &mut VectorcraftApp) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let words = [(40.0, 100.0, "Ranking", "Source Sans 3"), (400.0, 300.0, "Find", "Source Sans 3"), (40.0, 200.0, "Wxy", "Source Serif 4")];
    let ids = words.map(|(x, y, text, font)| outlined(app, x, y, text, font));
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.select_tool("selection");
}

/// An app with those words, once Find Matching Fonts has searched them.
fn found() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    select_words(&mut app);
    find(&mut app);
    app
}

/// A search that compares the loaded fonts only.
fn find(app: &mut VectorcraftApp) -> Value {
    app.run("retype.find", json!({"installed": false})).unwrap()
}

fn state(app: &mut VectorcraftApp) -> Value {
    app.run("retype.scan", json!({})).unwrap()
}

fn list(app: &mut VectorcraftApp) -> Value {
    app.run("retype.list", json!({})).unwrap()
}

/// The middle of border `area` of group `group`.
fn middle(state: &Value, group: usize, area: usize) -> [f64; 2] {
    let side = |i: usize| state["groups"][group]["areas"][area][i].as_f64().unwrap();
    [(side(0) + side(2)) / 2.0, (side(1) + side(3)) / 2.0]
}

/// How many shapes the first font listed matches, once `family` is found among the listed fonts and those after them.
fn first_matched(app: &VectorcraftApp, family: &str) -> u64 {
    // Other tests load renamed copies of the bundled fonts, which tie with their originals.
    let v = &app.ui.retype;
    assert!(v.fonts.iter().chain(&v.rest).any(|f| f.family == family && f.matched == v.fonts[0].matched), "{family}: {:?} {:?}", v.fonts, v.rest);
    v.fonts[0].matched
}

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

/// The app in a window with the words searched, and a driver that draws a frame with each list of events, then two more.
fn on_canvas() -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp, Vec<Vec<Event>>) -> egui::FullOutput) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    select_words(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 850.0));
    let mut time = 0.0;
    let mut draw = move |app: &mut VectorcraftApp, frames: Vec<Vec<Event>>| {
        let mut frame = |events| {
            time += 0.25;
            crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
        };
        for events in frames {
            frame(events);
        }
        frame(vec![]);
        frame(vec![])
    };
    draw(&mut app, vec![vec![]]);
    // The search shows the panel, which would open floating over the words.
    app.run("window.panel.dock", json!({"panel": "retype"})).unwrap();
    find(&mut app);
    draw(&mut app, vec![vec![], vec![]]);
    (app, draw)
}

fn on_screen(app: &VectorcraftApp, [x, y]: [f64; 2]) -> Pos2 {
    app.canvas_view().unwrap().to_screen(craft_geom::Point::new(x, y))
}

fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]
}

/// The arrow keys pick the borders in turn, and assistive technology reads the borders and hears each pick.
#[test]
fn the_arrow_keys_pick_the_borders_in_turn_and_say_which() {
    let (mut app, _) = on_canvas();
    let s = state(&mut app);
    let before = app.session.doc().unwrap().doc.clone();
    let ctx = app.ui_ctx.clone().unwrap();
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
