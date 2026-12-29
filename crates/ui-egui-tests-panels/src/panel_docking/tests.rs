//! The dock area as the user sees it: whole-window frames driven by pointer and key events.

use egui::{Event, PointerButton, Pos2, Rect, pos2, vec2};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::keymap::Trigger;
use craft::ui::runtime::commands;

use super::*;
use crate::tests_synthetic::key_frame;

mod color_flyout;
mod layers_keys;
mod layers_locate;
mod typing_focus;

include!("../../../ui-egui/src/tests/support/panel_docking/tests.rs");

impl Harness {
    /// Click `at` the way [`Self::click`] does, and discard the first pass of the release frame.
    /// That is the pass the Stroke link click is handled in, and the release is not replayed.
    /// The harness keeps the rerun pass's output, so a check right after reads that frame.
    fn click_in_discarded_pass(&mut self, at: Pos2) -> usize {
        let flag = egui::Id::unique("panel_docking_discard_next_pass");
        let hook = egui::Id::unique("panel_docking_discard_hook");
        if !self.ctx.data(|d| d.get_temp::<bool>(hook).unwrap_or(false)) {
            self.ctx.data_mut(|d| d.insert_temp(hook, true));
            self.ctx.on_begin_pass(
                "panel docking test discard",
                std::sync::Arc::new(move |ui: &mut egui::Ui| {
                    let ctx = ui.ctx();
                    let armed = ctx.data(|d| d.get_temp::<bool>(flag).unwrap_or(false));
                    if armed && ctx.current_pass_index() == 0 {
                        ctx.request_discard("stroke link click");
                        ctx.data_mut(|d| d.insert_temp(flag, false));
                    }
                }),
            );
        }
        self.frame(vec![Event::PointerMoved(at), button(at, true)]);
        self.ctx.data_mut(|d| d.insert_temp(flag, true));
        self.time += 0.05;
        let input = egui::RawInput { time: Some(self.time), events: vec![button(at, false)], screen_rect: Some(SCREEN), ..Default::default() };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        let passes = out.platform_output.num_completed_passes;
        let update = out.platform_output.accesskit_update;
        self.focus = update.as_ref().map(|update| update.focus);
        self.nodes = update.map_or_else(Vec::new, |update| update.nodes);
        self.shapes = out.shapes;
        passes
    }
}

/// Answers the topmost open dialog with OK or Cancel, then runs the frame's dialog pump. A held OK is answered
/// through the pump.
fn answer(app: &mut VectorcraftApp, ok: bool) {
    let ctx = app.ui_ctx().clone().expect("a frame ran");
    let id = app.dialogs().expect("a window").with(|host| host.open_dialogs().last().map(|d| d.id)).expect("a dialog is open");
    if ok {
        crate::tests::picks::answer_dialog(app, id, &[], true);
    } else {
        assert!(app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id)), "the dialog took the answer");
        crate::dialogs::host::pump(app, &ctx);
    }
    let still = app.dialogs().expect("a window").with(|host| host.open_dialogs().iter().any(|d| d.id == id));
    assert!(!still, "the dialog took the answer");
}

/// In a window too short for every icon, the icon column scrolls: the Variables icon at its foot comes into the
/// window and opens its panel.
#[test]
fn the_icon_column_scrolls_its_last_icon_into_a_short_window() {
    let mut h = Harness::new();
    h.screen = Rect::from_min_max(Pos2::ZERO, pos2(960.0, 600.0));
    h.frames(3);
    // An icon clipped away keeps an accessibility node with an empty rectangle.
    let hidden = h.icon("variables");
    assert!(hidden.is_none_or(|icon| icon.height() <= 0.0), "the Variables icon starts out of sight: {hidden:?}");
    let first = h.icon("color").expect("the icon column is drawn");
    let wheel = Event::MouseWheel {
        unit: craft::egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -200.0),
        phase: craft::egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: craft::egui::MouseWheelSource::Unknown,
    };
    h.frame(vec![Event::PointerMoved(first.center())]);
    for _ in 0..12 {
        h.frame(vec![wheel.clone()]);
    }
    h.frames(3);
    let variables = h.icon("variables").expect("the Variables icon is drawn after scrolling");
    assert!(
        variables.height() >= first.height() - 1.0 && h.screen.contains_rect(variables),
        "scrolling brings the whole Variables icon into the window: {variables:?}"
    );
    h.click(variables.center());
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("variables"), "the scrolled icon opens its panel");
}

#[test]
fn invalid_docking_parameters_change_nothing() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    let before = h.layout();
    for (id, params) in [
        ("window.panel.float", json!({"panel": "layers", "onto": "nope"})),
        ("window.panel.float", json!({"panel": "layers", "onto": "swatches", "below": "swatches"})),
        ("window.panel.float", json!({"panel": "layers", "onto": "swatches", "x": 10, "y": 10})),
        ("window.panel.float", json!({"panel": "swatches", "onto": "swatches"})),
        ("window.panel.float", json!({"panel": "layers", "icon": true})),
        ("window.panel.float", json!({"panel": "layers", "collapsed": "yes"})),
        ("window.panel.dock", json!({"panel": "layers", "icon": true, "anchor": "swatches"})),
        ("window.panel.dock", json!({"panel": "layers", "column": 0})),
        ("window.panel.dock", json!({"panel": "layers", "column": "left"})),
        ("window.panel.dock", json!({"panel": "layers", "icon": "yes"})),
    ] {
        assert!(h.app.run(id, params.clone()).is_err(), "{id} {params}");
        assert_eq!(h.layout(), before, "{id} {params} changed the layout");
    }
}

/// The Tabs, Paragraph and Links flyouts are tall enough for their empty states. In German, whose messages
/// wrap onto more lines than the English ones, at the default flyout width and at a narrow one, every line of the
/// message shows inside the flyout, and the Links message ends above the Link Information section.
#[test]
fn an_empty_state_flyout_shows_its_whole_message() {
    for width in [None, Some(259.0)] {
        for (panel, needle) in [("tabs", "Tabstopps"), ("paragraph", "Absatzattribute"), ("links", "Platzieren")] {
            let mut h = Harness::new();
            h.app.session.prefs.interface_language = "de".into();
            let mut layout = h.layout();
            for p in ["tabs", "links"] {
                let _ = layout.apply(Action::close(p.into()));
            }
            let columns = end_dock_mut(&mut layout).expect("the end dock");
            let column = columns.iter_mut().find(|c| c.iconic).expect("the icon column");
            for p in ["tabs", "links"] {
                column.groups.push(Group::new(vec![p.to_string()], 0));
            }
            for group in &mut column.groups {
                group.flyout_width = width;
            }
            h.set_layout(layout);
            h.frames(3);
            h.app.ui.open_panel = Some(panel.to_string());
            h.frames(8);
            let (message, clip) = painted_text(&h, |text| text.contains(needle)).unwrap_or_else(|| panic!("{panel}: the message is painted"));
            assert!(message.bottom() <= clip.bottom() + 0.5, "{panel} at {width:?}: the message {message:?} is cut off at {clip:?}");
            if panel == "links" {
                let (info, _) = painted_text(&h, |text| text == "Verknüpfungsinformationen").expect("the Link Information heading is painted");
                assert!(message.bottom() <= info.top(), "links at {width:?}: the message {message:?} runs into the heading {info:?}");
            }
        }
    }
}

#[test]
fn f7_restores_only_tabs_hidden_with_the_group() {
    let mut h = Harness::new();
    h.app.run("window.panel.close", json!({"panel": "libraries"})).unwrap();
    assert!(h.hidden("libraries"));
    h.f7();
    h.f7();
    assert!(["properties", "layers"].iter().all(|panel| h.hidden(panel)));
    h.f7();
    assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers"]);
    assert!(!h.layout().contains(&"libraries".to_string()));
    assert!(showing(&h.app.ui, "layers"));
}

#[test]
fn independently_reopened_tab_is_not_restored_by_the_group_key() {
    let mut h = Harness::new();
    h.f7();
    assert!(showing(&h.app.ui, "layers"));
    h.f7();
    assert!(["properties", "layers", "libraries"].iter().all(|panel| h.hidden(panel)));
    assert!(group_hidden_all(&h));
    h.app.run("window.panel.activate", json!({"panel": "libraries"})).unwrap();
    assert!(h.layout().contains(&"libraries".to_string()));
    assert!(!h.hidden("libraries"));
    assert!(["properties", "layers"].iter().all(|panel| h.hidden(panel)));
    h.app.run("window.panel.close", json!({"panel": "libraries"})).unwrap();
    assert!(h.hidden("libraries"));
    assert!(!h.layout().contains(&"libraries".to_string()));
    h.f7();
    assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers"]);
    assert!(!h.layout().contains(&"libraries".to_string()));
    assert!(showing(&h.app.ui, "layers"));
}

#[test]
fn other_function_keys_and_keyboard_guards_keep_their_routes() {
    let mut h = Harness::new();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    let platform = crate::keymap::platform();
    let keymap = commands::keymap(&h.ctx).expect("a frame ran");
    for (chord, command) in [("F8", "ui.symbolOptions"), ("F12", "file.revert")] {
        let want = Trigger::parse(chord).expect("a trigger").effective(platform);
        assert!(keymap.bindings(&CommandRef::new(command)).iter().any(|b| b.trigger.effective(platform) == want), "{chord} runs {command}");
    }
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    h.press(egui::Key::F8, egui::Modifiers::NONE);
    assert!(h.app.any_dialog_open(), "F8 opens the Symbol Options dialog");
    answer(&mut h.app, true);
    assert_eq!(h.app.session.doc().unwrap().doc.symbols.len(), 1);
    crate::menus::invoke(&mut h.app, "view.rotate", json!({}));
    assert!(h.app.any_dialog_open());
    h.f7();
    assert!(showing(&h.app.ui, "layers"), "F7 does nothing while a dialog is open");
    answer(&mut h.app, false);

    // The Layers panel's search field, clicked once the dialog has gone: it has the keys until a click on the canvas
    // takes them.
    h.frames(2);
    let field = h.text_field("Search layers").expect("the Layers panel's search field");
    h.click(field);
    h.f7();
    assert!(showing(&h.app.ui, "layers"), "F7 does nothing while a text field has focus");
    let canvas = h.canvas();
    h.click(canvas.right_bottom() - vec2(20.0, 20.0));
    h.f7();
    assert!(!showing(&h.app.ui, "layers"), "F7 toggles when the field releases focus");

    let dir = vectorcraft_testkit::temp_dir("panel-shortcut-revert");
    let path = dir.join(format!("panel-shortcut-revert-{}.vectorcraft", std::process::id()));
    let services = crate::Services {
        read: Some(Box::new(|p| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p, data| std::fs::write(p, data).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut saved = VectorcraftApp::new(Session::new(), services);
    saved.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    saved.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    saved.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    saved.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap();
    assert_eq!(saved.session.doc().unwrap().doc.node_count(), 3);
    let ctx = crate::testing::ui_context();
    let key = Event::Key { key: egui::Key::F12, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    // The first frame builds the keymap the press goes through.
    key_frame(&mut saved, &ctx, vec![]);
    key_frame(&mut saved, &ctx, vec![key]);
    assert!(saved.any_dialog_open(), "F12 asks before reverting");
    answer(&mut saved, true);
    assert_eq!(saved.session.doc().unwrap().doc.node_count(), 2, "F12 reloads the saved document");
    std::fs::remove_dir_all(dir).unwrap();
}

/// #14310: Align has display sizes and Pathfinder has none. Bringing either to the front of a group they share, docked,
/// floating or in an icon column's flyout, leaves both tabs where they were, with the button after them.
#[test]
fn tabs_keep_their_places_when_only_some_panels_have_display_sizes() {
    let onto_align = || json!({"panel": "pathfinder", "onto": "align"});
    let docks = vec![("window.panel.dock", json!({"panel": "align", "below": "layers"})), ("window.panel.dock", onto_align())];
    let floats = vec![("window.panel.float", json!({"panel": "align"})), ("window.panel.float", onto_align())];
    // The default icon column holds Transform, Align and Pathfinder in one group.
    let flyout = vec![("window.panel.close", json!({"panel": "transform"}))];
    for (place, setup) in [("docked", docks), ("floating", floats), ("flyout", flyout)] {
        let mut h = Harness::new();
        for (command, params) in setup {
            h.app.run(command, params).unwrap_or_else(|error| panic!("{place}: {error}"));
        }
        h.frames(3);
        let mut tabs_with = |front: &str| {
            h.app.run("window.panel.activate", json!({"panel": front})).unwrap();
            h.frames(3);
            let button = h.node_named("Cycle Display Sizes").filter(|_| front == "align").and_then(|node| node.bounds());
            let tabs =
                ["align", "pathfinder"].map(|panel| h.tab(panel).unwrap_or_else(|| panic!("{place}: the {panel} tab shows with {front} in front")));
            (tabs, button)
        };
        let (with_align, button) = tabs_with("align");
        let button = button.unwrap_or_else(|| panic!("{place}: Align in front shows its display-size button"));
        for tab in with_align {
            assert!(tab.right() <= button.x0 as f32 + 0.5, "{place}: the tab {tab:?} is before the button {button:?}");
        }
        let (with_pathfinder, _) = tabs_with("pathfinder");
        for (before, after) in with_align.into_iter().zip(with_pathfinder) {
            assert!((before.left() - after.left()).abs() < 0.5, "{place}: the tab moved from {before:?} to {after:?}");
            assert!((before.right() - after.right()).abs() < 0.5, "{place}: the tab was resized from {before:?} to {after:?}");
        }
    }
}

/// The tab strip's Cycle Display Sizes button is named by its label, and no button of a panel's tab
/// strip is named by a command id.
#[test]
fn tab_strip_buttons_are_named_by_their_labels() {
    let mut h = Harness::new();
    h.app.run("window.panel.activate", json!({"panel": "stroke"})).unwrap();
    h.frames(3);
    let buttons: Vec<&str> = h.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).filter_map(|(_, n)| n.label()).collect();
    assert!(buttons.contains(&"Cycle Display Sizes"), "{buttons:?}");
    let ids: Vec<&&str> = buttons.iter().filter(|l| !l.contains(' ') && l.contains('.') && l.starts_with(|c: char| c.is_ascii_lowercase())).collect();
    assert!(ids.is_empty(), "buttons named by a command id: {ids:?}");
}

/// F7 opens the Layers flyout with the key focus on a control of the panel, not in its search field, so a second F7
/// still closes it.
#[test]
fn a_key_opened_flyout_leaves_its_search_field_unfocused() {
    let mut h = Harness::new();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    h.frames(1);
    assert!(in_iconic_column(&h.layout(), "layers"));
    h.f7();
    h.frames(2);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "F7 opens the Layers flyout");
    let focused = h.focused_node().map(|node| (node.role(), node.label()));
    assert_eq!(focused, Some((egui::accesskit::Role::Button, Some("Filter"))), "the control after the search field takes the focus");
    h.f7();
    assert_eq!(h.app.ui.open_panel, None, "a second F7 closes the flyout");
}

#[test]
fn selection_properties_focus_reaches_rotate_in_a_collapsed_dock() {
    let mut h = Harness::new();
    let shape = h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap()["id"].clone();
    h.app.run("select.set", json!({"ids": [shape.clone()]})).unwrap();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    h.frames(1);
    h.app.run("window.focusSelectionProperties", json!({})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"));
    h.frame(vec![Event::Text("90".into())]);
    h.frame(vec![Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
    let bounds = h.app.run("document.node", json!({"id": shape, "summary": true})).unwrap()["bounds"].clone();
    assert!((bounds["width"].as_f64().unwrap() - 40.0).abs() < 0.01, "{bounds}");
}

/// A click on the icon of a panel with display sizes opens its flyout and leaves the key focus nowhere, so the canvas has
/// the keys: not on the icon, on the Cycle Display Sizes button at the start of the group's tab strip or on a control of
/// the panel's body. A click whose press and release come in one frame leaves it nowhere too.
#[test]
fn an_icon_flyout_opened_by_a_click_leaves_the_keys_to_the_canvas() {
    for one_frame in [false, true] {
        let mut h = Harness::new();
        h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
        h.frames(1);
        assert!(in_iconic_column(&h.layout(), "transform"));
        let at = h.icon("transform").expect("the Transform icon").center();
        if one_frame {
            h.frame(vec![Event::PointerMoved(at)]);
            h.frame(vec![button(at, true), button(at, false)]);
        } else {
            h.click(at);
        }
        h.frames(3);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("transform"), "one frame {one_frame}: the icon opens its flyout");
        assert!(h.node_named("Cycle Display Sizes").is_some(), "the flyout's tab strip shows Cycle Display Sizes");
        let focused = h.ctx.memory(|memory| memory.focused());
        assert_eq!(focused, None, "one frame {one_frame}: no control has the focus: {:?}", h.focused_node());
    }
}

/// An unknown panel, a panel without display sizes or a missing `panel` is an error, and the
/// panels keep their sizes.
#[test]
fn cycle_options_rejects_panels_without_sizes() {
    let mut h = Harness::new();
    let before = h.layout();
    for (params, error) in [
        (json!({"panel": "nope"}), "unknown panel `nope`"),
        (json!({}), "unknown panel ``"),
        (json!({"panel": 3}), "unknown panel ``"),
        (json!({"panel": "layers"}), "`layers` has no display sizes to cycle"),
        (json!({"panel": "swatches"}), "`swatches` has no display sizes to cycle"),
    ] {
        assert_eq!(h.app.run("window.panel.cycleOptions", params.clone()).unwrap_err(), error, "{params}");
    }
    assert_eq!(h.layout(), before, "a refusal changes nothing");
}

/// A short docked Repeater form scrolls its last buttons into the visible panel body.
#[test]
fn a_short_repeater_panel_scrolls_its_last_controls_into_view() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    h.app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    h.app.run("object.repeater.make", json!({})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "repeater"})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "transparency", "below": "repeater"})).unwrap();
    h.app.run("window.panel.dock", json!({"panel": "repeater", "column": 1})).unwrap();
    let mut layout = h.layout();
    layout.apply(Action::resize_group("repeater".into(), Some(150.0))).unwrap();
    h.set_layout(layout);
    h.frames(3);
    let body = h.named("Repeater", egui::accesskit::Role::TabPanel).expect("the Repeater body is drawn");
    let footer_visible = |h: &Harness| {
        ["Expand", "Release"]
            .iter()
            .all(|label| h.named(label, egui::accesskit::Role::Button).is_some_and(|rect| rect.is_positive() && body.contains_rect(rect)))
    };
    assert!(!footer_visible(&h), "the form is taller than its visible body {body:?}");
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..10 {
        h.frame(vec![Event::PointerMoved(body.center()), wheel.clone()]);
    }
    h.frames(10);
    assert!(footer_visible(&h), "scrolling brings Expand and Release inside the visible panel body");
}

/// #8307: Swatches with more swatches than fit, floating or docked above Transparency and sized
/// short, keeps its footer buttons inside the panel, and scrolled to its end shows nothing from its
/// list in the strip between those buttons and the panel's bottom edge.
#[test]
fn a_short_swatches_panel_keeps_its_footer_inside_and_its_rows_out_of_the_strip_under_it() {
    for (docked, below, height) in
        [(false, false, None), (false, true, None), (true, false, None), (true, true, None), (true, true, Some(200.0)), (true, true, Some(150.0))]
    {
        let case = format!("docked {docked}, above Transparency {below}, height {height:?}");
        let mut h = Harness::new();
        h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
        if below {
            h.app.run("window.panel.float", json!({"panel": "transparency", "below": "swatches"})).unwrap();
        }
        if docked {
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
        }
        if height.is_some() {
            let mut layout = h.layout();
            layout.apply(Action::resize_group("swatches".into(), height)).unwrap();
            h.set_layout(layout);
        }
        h.frames(3);
        footer_strip_shows_no_rows(&mut h, &case);
    }
}

/// Scrolls the Swatches list to its end and checks its footer and the strip under the footer.
fn footer_strip_shows_no_rows(h: &mut Harness, case: &str) {
    let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    // The wheel turns over the list, or over the panel when it is too short to show any row.
    let named =
        |h: &Harness, role| h.nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some("Swatches")).and_then(|(_, n)| n.bounds()).map(rect);
    let over = named(h, egui::accesskit::Role::ListBox)
        .or_else(|| named(h, egui::accesskit::Role::TabPanel))
        .unwrap_or_else(|| panic!("{case}: the panel is drawn"));
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..10 {
        h.frame(vec![Event::PointerMoved(over.center()), wheel.clone()]);
    }
    h.frames(10);
    let footer = ["Swatch Libraries Menu", "Show Swatch Kinds", "Swatch Options", "Delete Swatch", "New Swatch", "New Color Group"]
        .iter()
        .map(|label| {
            let found = h.nodes.iter().find(|(_, n)| n.label() == Some(*label)).and_then(|(_, n)| n.bounds()).map(rect);
            found.unwrap_or_else(|| panic!("{case}: the footer's {label} button is drawn"))
        })
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::NOTHING);
    let body = named(h, egui::accesskit::Role::TabPanel).unwrap_or_else(|| panic!("{case}: the panel body is drawn"));
    assert!(body.contains_rect(footer), "{case}: the footer buttons {footer:?} lie outside the panel {body:?}");
    // A shape of the list starts above the footer; any part of it seen in the strip is a row showing through.
    let strip = Rect::from_min_max(pos2(body.left(), footer.bottom()), body.right_bottom());
    let transparent = |shape: &egui::Shape| match shape {
        egui::Shape::Noop => true,
        egui::Shape::Rect(r) => r.fill.a() == 0,
        egui::Shape::Mesh(m) => m.vertices.iter().all(|v| v.color.a() == 0),
        _ => false,
    };
    let showing: Vec<Rect> = crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter(|(shape, ..)| !transparent(shape))
        .map(|(shape, transform, clip)| (transform * shape.visual_bounding_rect(), clip))
        .filter(|(bounds, clip)| {
            let seen = clip.intersect(*bounds).intersect(strip);
            bounds.height() < 60.0 && bounds.top() < footer.top() && seen.is_positive() && seen.height() > 0.5
        })
        .map(|(bounds, _)| bounds)
        .collect();
    assert!(showing.is_empty(), "{case}: list shapes show in the strip {strip:?} under the footer: {showing:?}");
}

/// A docked column saved narrower than `PANEL_MIN_WIDTH` is drawn at the minimum.
#[test]
fn a_docked_column_is_never_narrower_than_the_panel_minimum() {
    let mut h = Harness::new();
    let mut layout = h.layout();
    let columns = end_dock_mut(&mut layout).expect("the default layout has an end dock");
    for column in columns.iter_mut().filter(|column| !column.iconic) {
        column.width = Some(100.0);
    }
    h.set_layout(layout);
    h.frames(3);
    assert!(body_width(&h, "Properties") >= PANEL_MIN_WIDTH - 0.5, "saved 100 pt wide: {}", body_width(&h, "Properties"));
}

/// The flyout of a panel taller than the room above the help bar paints nothing over the bar: the window at 150% of a
/// 1440 by 900 screen, where the Gradient panel reaches the foot of the dock.
#[test]
fn a_flyout_at_the_foot_of_the_dock_paints_nothing_over_the_help_bar() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 600.0));
    let frames = |h: &mut Harness| {
        for _ in 0..4 {
            h.time += 0.5;
            h.run(egui::RawInput { time: Some(h.time), screen_rect: Some(screen), ..Default::default() });
        }
    };
    for panel in ["gradient", "swatches"] {
        let mut h = Harness::new();
        h.app.ui.help_bar = true;
        frames(&mut h);
        let bar = h.nodes.iter().find(|(_, n)| n.label() == Some("Help Bar")).and_then(|(_, n)| n.bounds()).expect("the help bar shows");
        let bar = Rect::from_min_max(pos2(bar.x0 as f32, bar.y0 as f32), pos2(bar.x1 as f32, bar.y1 as f32));
        // What the frame paints inside the bar, clear of its edges.
        let over_bar = |h: &Harness| -> Vec<Rect> {
            crate::tests_labels::painted_shapes(&h.shapes)
                .into_iter()
                .map(|(shape, transform, clip)| (transform * shape.visual_bounding_rect()).intersect(clip).intersect(bar.shrink(1.0)))
                .filter(|shown| shown.is_positive())
                .collect()
        };
        let closed = over_bar(&h);
        assert!(!closed.is_empty(), "{panel}: the help bar paints its text");
        h.app.ui.open_panel = Some(panel.to_owned());
        frames(&mut h);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some(panel), "the flyout is open");
        assert_eq!(over_bar(&h), closed, "{panel}: the flyout paints nothing over the help bar {bar:?}");
    }
}

impl Harness {
    /// Whether key focus is on the tab strip of a panel group: the strip or one of its tabs.
    fn strip_has_focus(&self) -> bool {
        use egui::accesskit::Role;
        self.focused_node().is_some_and(|node| node.role() == Role::Tab && !node.label().is_some_and(|l| l.starts_with("Untitled")))
            || self.focused_node().is_some_and(|node| node.role() == Role::TabList && node.label() == Some("Panels"))
    }

    /// A point on the empty part of the body of the group whose tab strip is `strip`: halfway between the lowest
    /// control the body shows and the body's bottom edge, where a press reaches the group and no control.
    fn empty_body_point(&self, strip: Rect) -> Pos2 {
        use egui::accesskit::Role;
        let bounds =
            |node: &egui::accesskit::Node| node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        let under_strip = |r: &Rect| r.top() >= strip.bottom() - 0.5 && r.left() < strip.right() && r.right() > strip.left();
        let groups: Vec<Rect> =
            self.nodes.iter().filter(|(_, n)| n.role() == Role::Group).filter_map(|(_, n)| bounds(n)).filter(under_strip).collect();
        let top = groups.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
        let body = groups.iter().filter(|r| r.top() - top < 0.5).copied().max_by(|a, b| a.height().total_cmp(&b.height())).expect("the group's body");
        let lowest = self
            .nodes
            .iter()
            .filter_map(|(_, n)| bounds(n))
            .filter(|r| body.contains_rect(*r) && r.height() < body.height() - 1.0)
            .map(|r| r.bottom())
            .fold(body.top(), f32::max);
        assert!(lowest < body.bottom() - 1.0, "the group's body has room under its controls: {body:?}, lowest control ends at {lowest}");
        pos2(body.center().x, (lowest + body.bottom()) / 2.0)
    }
}

/// The tabs of a docked group that does not fit them are reached from the keyboard through the strip's More tabs menu:
/// Tab moves key focus onto the strip, Alt+Down opens the menu with the focus on its first row, the arrow keys move
/// through its rows, Escape closes it and gives the focus back to the strip, and Enter shows the picked panel, with
/// the focus still on the strip. More tabs is announced as a button that opens a menu, expanded only while the menu is
/// open, and Alt+Down opens this menu and not the group's other menus.
#[test]
fn the_overflow_menu_of_a_docked_group_is_reached_and_used_from_the_keyboard() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};

    let mut h = Harness::new();
    let panels =
        "swatches stroke color gradient character paragraph appearance align pathfinder brushes symbols transparency graphicStyles transform";
    for panel in panels.split(' ') {
        h.app.run("window.panel.dock", json!({"panel": panel, "onto": "layers"})).unwrap();
    }
    h.frames(3);
    assert!(showing(&h.app.ui, "transform"), "the last panel docked onto the group shows");
    let more = h.node_named("More tabs").expect("the group's tabs do not fit, so the strip has a More tabs button");
    assert_eq!(more.role(), Role::Button, "More tabs is a button");
    assert_eq!(more.has_popup(), Some(egui::accesskit::HasPopup::Menu), "More tabs announces the menu it opens");
    assert_eq!(more.is_expanded(), Some(false), "More tabs starts collapsed");
    assert!(h.tab("swatches").is_none(), "Swatches is one of the tabs that do not fit");
    let expanded = |h: &Harness| h.node_named("More tabs").and_then(|node| node.is_expanded());
    let menu_focus = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::MenuItem).and_then(|node| node.label()).map(str::to_owned);

    // A press inside the group gives its strip key focus; Shift+Tab leaves the strip and Tab comes back to it.
    let strip = h.named("Panels", Role::TabList).expect("the group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip: {:?}", h.focused_node().map(|n| (n.role(), n.label())));
    h.press(Key::Tab, Modifiers::SHIFT);
    assert!(!h.strip_has_focus(), "Shift+Tab moves the focus off the strip");
    h.press(Key::Tab, Modifiers::NONE);
    assert!(h.strip_has_focus(), "Tab moves the focus back onto the strip");

    // Alt+Down opens the overflow menu, listing the tabs that do not fit, with the focus on a row.
    h.press(Key::ArrowDown, Modifiers::ALT);
    assert_eq!(expanded(&h), Some(true), "More tabs is expanded while its menu is open");
    let first = menu_focus(&h).expect("the focus enters the overflow menu");
    let rows: Vec<&str> = h.nodes.iter().filter(|(_, n)| n.role() == Role::MenuItem).filter_map(|(_, n)| n.label()).collect();
    assert!(rows.contains(&"Swatches"), "the menu lists a tab that does not fit: {rows:?}");
    assert!(first != "Transform" && h.tab(&first).is_none(), "the focused row names a panel whose tab does not fit: {first}");
    h.press(Key::ArrowDown, Modifiers::NONE);
    let second = menu_focus(&h).expect("the focus stays in the menu");
    assert_ne!(second, first, "Down moves the focus to the next row");
    h.press(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(menu_focus(&h).as_deref(), Some(first.as_str()), "Up moves it back");

    // Escape closes the menu and gives the focus back to the strip, with the shown panel unchanged.
    h.press(Key::Escape, Modifiers::NONE);
    assert_eq!(expanded(&h), Some(false), "Escape closes the overflow menu");
    assert!(h.strip_has_focus(), "Escape gives the focus back to the strip");
    assert!(showing(&h.app.ui, "transform"), "Escape picks nothing");

    // Enter on a row shows that panel; its tab is drawn and selected, and the focus stays on the strip.
    h.press(Key::ArrowDown, Modifiers::ALT);
    h.press(Key::ArrowDown, Modifiers::NONE);
    let picked = menu_focus(&h).expect("a row has the focus");
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(1);
    assert_eq!(expanded(&h), Some(false), "Enter closes the overflow menu");
    assert!(!showing(&h.app.ui, "transform"), "the picked panel replaces Transform");
    let tab = h.nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::Tab && n.label() == Some(picked.as_str()));
    assert_eq!(tab.and_then(|n| n.is_selected()), Some(true), "the picked panel's tab, {picked}, is drawn and selected");
    assert!(h.strip_has_focus(), "the focus stays on the strip after the pick");
}

/// A panel picked from a docked group's More tabs menu takes the strip's keyboard focus: the picked tab is the focused
/// node, Space on the strip keeps that panel shown, and Escape from the menu leaves the focus on the picked tab. A tab
/// a command shows takes the focus the same way.
#[test]
fn a_panel_picked_from_more_tabs_takes_the_strips_keyboard_focus() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};

    let mut h = Harness::new();
    let panels =
        "swatches stroke color gradient character paragraph appearance align pathfinder brushes symbols transparency graphicStyles transform";
    for panel in panels.split(' ') {
        h.app.run("window.panel.dock", json!({"panel": panel, "onto": "layers"})).unwrap();
    }
    h.frames(3);
    assert!(showing(&h.app.ui, "transform"), "the last panel docked onto the group shows");
    let focused_tab = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::Tab).and_then(|node| node.label()).map(str::to_owned);
    let menu_focus = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::MenuItem).and_then(|node| node.label()).map(str::to_owned);
    let strip = h.named("Panels", Role::TabList).expect("the group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip");

    h.press(Key::ArrowDown, Modifiers::ALT);
    h.press(Key::ArrowDown, Modifiers::NONE);
    let picked = menu_focus(&h).expect("a row has the focus");
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(1);
    assert!(!showing(&h.app.ui, "transform"), "the picked panel replaces Transform");
    assert_eq!(focused_tab(&h), Some(picked.clone()), "the picked panel's tab has the focus");
    h.press(Key::Space, Modifiers::NONE);
    h.frames(1);
    assert!(!showing(&h.app.ui, "transform"), "Space on the strip does not show Transform again");
    let tab = h.nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::Tab && n.label() == Some(picked.as_str()));
    assert_eq!(tab.and_then(|n| n.is_selected()), Some(true), "Space on the strip keeps {picked} selected");

    h.press(Key::ArrowDown, Modifiers::ALT);
    assert!(menu_focus(&h).is_some(), "a More tabs menu row has the focus before Escape");
    h.press(Key::Escape, Modifiers::NONE);
    h.frames(1);
    assert_eq!(focused_tab(&h), Some(picked), "Escape leaves the focus on the picked tab");

    h.app.run("window.panel.activate", json!({"panel": "transform"})).unwrap();
    h.frames(1);
    assert!(showing(&h.app.ui, "transform"), "the command shows Transform");
    h.press(Key::ArrowDown, Modifiers::ALT);
    assert!(menu_focus(&h).is_some(), "a More tabs menu row has the focus before Escape");
    h.press(Key::Escape, Modifiers::NONE);
    h.frames(1);
    assert_eq!(focused_tab(&h).as_deref(), Some("Transform"), "Escape leaves the focus on the tab a command showed");
}

/// A key that a panel's control takes builds the menus' states again: the control can change what a panel menu row
/// reads without running a command.
#[test]
fn a_key_a_panel_control_takes_rebuilds_the_menus() {
    let mut h = Harness::new();
    // The end of the installed-font scan would build the menus again without the key.
    vectorcraft_text::FontDb::global().family_list();
    h.frames(2);
    let strip = h.named("Panels", egui::accesskit::Role::TabList).expect("a group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip");
    let before = h.app.menu_rebuilds();
    h.press(egui::Key::F20, egui::Modifiers::NONE);
    h.frames(2);
    assert!(h.app.menu_rebuilds() > before, "the key the strip took rebuilds the menus");
}

/// "Opacity:" and "Characters" in the Appearance panel's flyout open their panel's popover and it stays open: the
/// flyout also draws its body in a pass that shows no rows, which must not put the popover away.
#[test]
fn the_appearance_flyout_links_keep_their_popover_open() {
    for (link, panel) in [("Opacity:", "transparency"), ("Characters", "character")] {
        let mut h = Harness::new();
        let text = h.app.run("text.create", json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].clone();
        h.app.run("select.set", json!({"ids": [text]})).unwrap();
        h.frames(2);
        h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
        h.frames(2);
        let at = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Link && node.label() == Some(link))
            .find_map(|(_, node)| node.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .unwrap_or_else(|| panic!("{link} is drawn"));
        h.click(at);
        h.frames(5);
        assert_eq!(h.app.ui.transient_panel.as_deref(), Some(panel), "{link}: the popover stays open");
    }
}

/// Right-click `panel`'s tab and return the label of each menu row drawn with the x of its first
/// glyph, on the screen and within the row's bounds.
fn tab_menu_texts(h: &mut Harness, panel: &str) -> Vec<(String, f32, f32)> {
    let tab = h.tab(panel).expect("the tab is drawn").center();
    let secondary = |pressed| Event::PointerButton { pos: tab, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(tab), secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frames(2);
    // Each menu row's label with the x of its first glyph, and that x within the row's bounds.
    let shown = crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter_map(|(shape, transform, _)| {
            let egui::Shape::Text(t) = shape else { return None };
            let text = t.galley.text().to_string();
            let first = t.galley.rows.first().and_then(|r| Some(r.pos.x + r.row.glyphs.first()?.pos.x))?;
            let x = (transform * t.pos).x + first * transform.scaling;
            let row = h
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == Some(text.as_str()))
                .find_map(|(_, n)| n.bounds())?;
            Some((text, x, x - row.x0 as f32))
        })
        .collect();
    h.press(egui::Key::Escape, Default::default());
    shown
}

#[test]
fn a_tab_menus_stock_items_start_at_the_panel_items_check_column() {
    let mut h = Harness::new();
    let find = |shown: &[(String, f32, f32)], label: &str| {
        shown.iter().find(|(t, ..)| t == label).map(|(_, x, within)| (*x, *within)).unwrap_or_else(|| panic!("{label} missing from {shown:?}"))
    };
    let shown = tab_menu_texts(&mut h, "layers");
    let (panel_item, stock) = (find(&shown, "New Layer…"), find(&shown, "Float"));
    assert!((panel_item.0 - stock.0).abs() < 0.5, "\"Float\" starts at {}, the panel's \"New Layer…\" at {}", stock.0, panel_item.0);
    // With no document the Layers menu has no rows of its own, so nothing is indented for them.
    h.app.run("file.close", json!({})).unwrap();
    h.frame(vec![]);
    let shown = tab_menu_texts(&mut h, "layers");
    assert!(!shown.iter().any(|(t, ..)| t == "New Layer…"), "no Layers rows without a document");
    let within = find(&shown, "Float").1;
    assert!(within < stock.1 - 0.5, "\"Float\" starts {within} into its row with no rows before it, as far as {} after them", stock.1);
}

/// In an icon-column flyout short of room, a tab whose name does not fit ends its name in an ellipsis inside the tab,
/// and hovering it shows the whole name.
#[test]
fn a_cut_flyout_tab_name_ends_in_an_ellipsis_and_shows_whole_on_hover() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    const NAME: &str = "Transform";
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    // A fourth tab leaves the Transform, Align and Pathfinder flyout short of room.
    app.run("window.panel.dock", json!({"panel": "navigator", "onto": "align"})).unwrap();
    let mut window = Panel::new(app, |app, ui| app.ui(ui));
    window.room(SCREEN.size());
    window.app().ui.open_panel = Some("align".to_owned());
    for _ in 0..3 {
        window.frame();
    }
    let tab = window.rect_role(NAME, Role::TAB);
    let (shapes, _) = window.paint_at(1.0);
    let shown: Vec<String> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if tab.expand(0.5).contains_rect(text.visual_bounding_rect()) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        shown.iter().any(|text| text.strip_suffix('\u{2026}').is_some_and(|kept| !kept.is_empty() && NAME.starts_with(kept))),
        "the {NAME} tab {tab:?} shows the start of its name and an ellipsis: {shown:?}"
    );
    // The tab's name is painted at two widths until time passes after the flyout opens.
    window.advance(craft::ui::contract::tooltip::DELAY);
    window.frame();
    let before = window.painted(NAME).len();
    assert_eq!(before, 1, "only the tab shows the name before the pointer comes: {:?}", window.painted_runs(NAME));
    window.frame_with(vec![Event::PointerMoved(tab.center())]);
    window.advance(craft::ui::contract::tooltip::DELAY);
    window.frame();
    window.frame();
    let after = window.painted(NAME);
    assert_eq!(after.len(), before + 1, "hovering the tab shows its whole name once more: {after:?}");
}

/// A Stroke link click in a pass egui discards still opens Stroke Options. The click is not
/// replayed, so the rerun reads the open state saved on the discarded pass; the save runs on
/// every pass. A closed popover's body still runs through its exit fade, so the last check is
/// made a second later, after any fade has ended.
#[test]
fn a_discarded_stroke_link_click_opens_stroke_options() {
    for (control_bar, label) in [(true, "Stroke:"), (false, "Stroke")] {
        let mut h = Harness::new();
        h.app.ui.control_bar = control_bar;
        h.app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap();
        h.app.select_tool("selection");
        h.frames(3);
        let link = h
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::accesskit::Role::Link && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label} link is shown"));
        let pos = pos2(((link.x0 + link.x1) / 2.0) as f32, ((link.y0 + link.y1) / 2.0) as f32);
        let has_stroke_options = |h: &Harness| h.nodes.iter().any(|(_, n)| n.label() == Some("Stroke Options"));
        let passes = h.click_in_discarded_pass(pos);
        assert!(passes > 1, "{label}: the click's pass was discarded and run again");
        assert!(has_stroke_options(&h), "{label}: Stroke Options opens after the discarded click");
        h.time += 1.0;
        h.frames(2);
        assert!(has_stroke_options(&h), "{label}: Stroke Options is still open once any exit fade has ended");
    }
}

#[test]
fn the_glyphs_flyout_has_room_for_the_grid() {
    let mut h = Harness::new();
    h.app.run("text.create", json!({"x": 10, "y": 40, "text": "A", "font": "Source Sans 3"})).unwrap();
    h.app.ui.open_panel = Some("glyphs".into());
    h.frames(8);
    let grid = h.named("Glyphs", egui::accesskit::Role::ListBox).expect("the glyph grid is shown");
    assert!(grid.height() >= 32.0, "the glyph grid has at least a row of space: {grid:?}");
}

/// A right click on an icon of the closed icon column opens the icon's menu in the passes after it, with no further
/// input, while the column otherwise replays.
#[test]
fn a_right_click_on_a_replayed_icon_column_opens_the_icon_menu() {
    let mut h = settled();
    h.frames(5);
    assert_eq!(column_runs(&h), [false; 3], "the three docked columns replay before the click");
    let icon = h.icon("color").expect("the Color icon is drawn").center();
    let secondary = |pressed| Event::PointerButton { pos: icon, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(icon), secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frames(2);
    let rows = h.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::MenuItem).count();
    assert!(rows > 0, "the icon's menu is open");
}

/// How many times `frames` runs the body of the Properties panel, the panel in front of the default workspace.
fn properties_runs_in(h: &mut Harness, frames: impl FnOnce(&mut Harness)) -> u64 {
    let before = crate::dock::counts::runs();
    frames(h);
    crate::dock::counts::runs() - before
}

/// Text typed on the canvas runs the docked Properties panel once for each character, in the frame that shows it: the
/// frame after it replays the body.
#[test]
fn a_character_typed_on_the_canvas_runs_the_docked_properties_panel_once() {
    let mut h = settled();
    let text = h.app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
    let text = text["id"].as_u64().expect("text.create answers the new type's id");
    h.app.run("select.set", json!({"ids": [text]})).unwrap();
    h.app.select_tool("type");
    h.app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    h.frames(12);
    // The first character also publishes the states the menus have while typing.
    h.frame(vec![Event::Text("x".into())]);
    h.frames(5);
    let (mut on_keys, mut after_keys) = (0, 0);
    for _ in 0..20 {
        on_keys += properties_runs_in(&mut h, |h| h.frame(vec![Event::Text("x".into())]));
        after_keys += properties_runs_in(&mut h, |h| h.frames(1));
    }
    let typed = match &h.app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    assert_eq!(typed, format!("HHHH{}", "x".repeat(21)), "the canvas took the keys");
    assert!(on_keys >= 20, "each character runs the Properties body: {on_keys}");
    assert_eq!(after_keys, 0, "the frames after a character replay it");
}
