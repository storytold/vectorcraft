//! A command that opens a panel to work in brings the panel into view: in front of an open flyout and of other floating
//! panels, out of a minimized group, and while Tab or Shift+Tab hides the panels.

use egui::accesskit::Role;

use super::*;

const INSPECTOR: &str = crate::addons::pathtools::ID;
const LEARN: &str = crate::panels::learn::ID;
const RETYPE: &str = crate::panels::retype::ID;

/// A point that the windows of [`float_over_point`] lie over.
const POINT: Pos2 = pos2(700.0, 400.0);

/// Floats `panel` over [`POINT`] and returns the layer that its window is drawn in.
fn float_over_point(h: &mut Harness, panel: &str) -> egui::LayerId {
    h.app.run("window.panel.float", json!({"panel": panel, "x": 500, "y": 200, "width": 300, "height": 500})).unwrap();
    h.frames(3);
    h.ctx.layer_id_at(POINT).expect("a window lies over the point")
}

/// Opens the flyout of `panel`, which is in a column collapsed to icons.
fn open_flyout(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.activate", json!({"panel": panel})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some(panel), "the flyout is open");
}

/// Docks `panel` in front of Layers in the expanded column.
fn dock_in_front(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.dock", json!({"panel": panel, "anchor": "layers"})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": panel})).unwrap();
    h.frames(3);
}

/// Hides the panels as Tab does and shows the ones docked on the right as the pointer at that edge does.
fn hide_and_peek(h: &mut Harness) {
    h.hide_panels(ChromeToggle::Panels);
    h.app.run("window.panels.peek", json!({"side": "right"})).unwrap();
    h.frames(3);
}

/// Runs `commands` as a bar or a panel runs them while the shell of the main window draws.
fn in_pass<T>(h: &mut Harness, commands: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    begin_shell_pass(&mut h.app, &h.ctx);
    let answer = commands(&mut h.app);
    end_shell_pass(&mut h.app);
    answer
}

/// Runs `command` as a panel runs it while the dock draws, and then applies the changes to the layout that it asked for, as
/// the dock does at the end of its pass.
fn in_dock_pass(h: &mut Harness, command: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>) -> Result<Vec<String>, String> {
    craft::ui::docking::open_requests::<String>(&h.ctx);
    let answer = command(&mut h.app);
    let requested = craft::ui::docking::close_requests::<String>(&h.ctx);
    assert!(answer.is_ok() && !requested.is_empty(), "the change waits for the pass to end: {answer:?}");
    let reveal = h.app.dock_rt.reveal.take();
    apply_requested(&mut h.app, requested, reveal)
}

/// A harness with a selected rectangle.
fn with_selection() -> Harness {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap();
    h.frames(3);
    h
}

/// Docks `panel` in a column collapsed to icons and closes it.
fn close_from_icons(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.dock", json!({"panel": panel, "icon": true})).unwrap();
    h.app.run("window.panel.close", json!({"panel": panel})).unwrap();
    h.frames(3);
}

/// `window.focusSelectionProperties`, which gives the Rotate field of Properties the keyboard.
fn focus_properties(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.run("window.focusSelectionProperties", json!({}))
}

fn rotate_focused(h: &Harness) -> bool {
    h.focused_node().and_then(|node| node.label()) == Some("Rotate")
}

/// A panel that floats already comes in front of the panel that covers it, and the open flyout, which can lie over it,
/// closes.
#[test]
fn a_command_shows_its_floating_panel_over_an_open_flyout() {
    for (command, params, panel) in [
        ("ui.retype", json!({}), RETYPE),
        (crate::addons::pathtools::corner::COMMAND, json!({}), INSPECTOR),
        ("window.learn", json!({"show": true}), LEARN),
    ] {
        let mut h = Harness::new();
        let window = float_over_point(&mut h, panel);
        assert_ne!(float_over_point(&mut h, "swatches"), window, "Swatches covers {panel}");
        open_flyout(&mut h, "color");
        assert!(visible(&h.app, panel), "{panel} is open");
        h.app.run(command, params).unwrap();
        assert_eq!(h.app.ui.open_panel, None, "{command} closes the flyout");
        h.frames(3);
        assert_eq!(h.ctx.layer_id_at(POINT), Some(window), "{command} brings {panel} to the front");
    }
}

/// Where the last frame drew the open flyout, or `None` when it drew none.
fn flyout_rect(h: &Harness) -> Option<Rect> {
    open_flyout_rect(&h.app, &h.ctx)
}

/// Gives the window the width at which the flyout of Color reaches `over` points past the inner edge of the column that
/// holds `panel`, across the canvas, and returns a point 5 points inside that edge at the height of the flyout. The flyout
/// is closed then.
fn narrow_window(h: &mut Harness, panel: &str, over: f32) -> Pos2 {
    open_flyout(h, "color");
    let flyout = flyout_rect(h).expect("the flyout is drawn");
    let column = column_rect(&h.app, panel).expect("the column is drawn");
    let gap = (flyout.left() - column.right()).max(column.left() - flyout.right());
    assert!(gap > 100.0, "the canvas of the wide window keeps {panel} and the flyout apart");
    h.app.ui.open_panel = None;
    h.screen.max.x -= gap + over;
    h.frames(3);
    let column = column_rect(&h.app, panel).expect("the column is drawn in the narrow window");
    let edge = if column.center().x < h.canvas().center().x { column.right() - 5.0 } else { column.left() + 5.0 };
    pos2(edge, flyout.center().y)
}

/// Whether an open flyout is on top at `point`: the flyout reaches the point, and the layer on top there is the one that the
/// middle of the flyout shows. The id of that egui layer is not the flyout's own id, which [`panel_layers`] holds.
fn flyout_at(h: &Harness, point: Pos2) -> bool {
    let top = |at: Pos2| h.ctx.layer_id_at(at).filter(|layer| layer.order != egui::Order::Background);
    flyout_rect(h).is_some_and(|flyout| flyout.contains(point) && top(point).is_some() && top(point) == top(flyout.center()))
}

/// Draws frames without input for as long as the window asks for them, and at most 20.
fn draw_while_asked(h: &mut Harness) {
    for _ in 0..20 {
        if !h.ctx.has_requested_repaint() {
            break;
        }
        h.frame(vec![]);
    }
}

/// In a window too narrow for both, a flyout that reaches over a panel docked on the other side of the canvas closes when a
/// command shows that panel, and opens again from its icon. One that ends before the panel stays open. Both hold with the
/// icons on either side.
#[test]
fn a_flyout_over_the_dock_across_a_narrow_canvas_closes() {
    for (icons, panel, over, closes) in [
        (DockEdge::End, "brushes", 40.0, true),
        (DockEdge::End, "brushes", -10.0, false),
        (DockEdge::Start, "properties", 40.0, true),
        (DockEdge::Start, "properties", -10.0, false),
    ] {
        let mut h = Harness::new();
        let at_start = if icons == DockEdge::Start { "color" } else { panel };
        h.app.run("window.panel.dock", json!({"panel": at_start, "side": "Start"})).unwrap();
        let ctx = h.ctx.clone();
        apply(&mut h.app, Some(&ctx), vec![Action::set_iconic("color".to_owned(), true)]).unwrap();
        h.frames(3);
        let side = |panel: &str| column_of(&h.layout(), panel).and_then(|(slot, _)| slot).map(|(edge, _)| edge);
        assert_eq!(side("color"), Some(icons), "the side of the icons");
        assert!(side(panel).is_some_and(|edge| edge != icons), "{panel} is docked across the canvas");
        let point = narrow_window(&mut h, panel, over);
        open_flyout(&mut h, "color");
        assert_eq!(flyout_at(&h, point), closes, "{panel} under the flyout at {over}");
        reveal_panel(&mut h.app, panel).unwrap();
        h.frames(10);
        assert_eq!(h.app.ui.open_panel.as_deref(), (!closes).then_some("color"), "{panel} at {over}");
        assert!(!flyout_at(&h, point), "{panel} is in view at {over}");
        open_flyout(&mut h, "color");
    }
}

/// Across a narrow canvas, a flyout that reaches over the upper of two groups in a column closes for a panel of that group
/// and stays open for one of the group below it, which it leaves in view.
#[test]
fn a_flyout_over_another_group_of_the_column_stays_open() {
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": "brushes", "side": "Start"})).unwrap();
    h.app.run("window.panel.dock", json!({"panel": "swatches", "below": "brushes"})).unwrap();
    let ctx = h.ctx.clone();
    apply(&mut h.app, Some(&ctx), vec![Action::resize_group("brushes".to_owned(), Some(600.0))]).unwrap();
    h.frames(3);
    let point = narrow_window(&mut h, "brushes", 40.0);
    for (panel, closes) in [("brushes", true), ("swatches", false)] {
        open_flyout(&mut h, "color");
        let flyout = flyout_rect(&h).expect("the flyout is drawn");
        let [upper, lower] = ["brushes", "swatches"].map(|panel| h.tab(panel).expect("the tab is drawn").top());
        assert!(upper < flyout.bottom() && flyout.bottom() < lower, "{flyout:?} ends between the headers at {upper} and {lower}");
        assert!(flyout_at(&h, point), "the flyout reaches over the column");
        reveal_panel(&mut h.app, panel).unwrap();
        h.frames(10);
        assert_eq!(h.app.ui.open_panel.as_deref(), (!closes).then_some("color"), "{panel}");
    }
}

/// The room of a group is the part of its column from its own header to the next group's, whichever of its tabs names it.
/// The last group reaches the bottom of the column, and a group scrolled out of the column has no room. The divider above a
/// group whose tabs are hidden, or the header of a minimized group above it, stands in for its header.
#[test]
fn a_group_takes_its_part_of_the_column() {
    let names = |panels: &[&str]| panels.iter().map(|panel| (*panel).to_owned()).collect::<Vec<_>>();
    let groups = [["a", "b"].as_slice(), &["c"], &["d"], &["e"]].map(|panels| Group::new(names(panels), 0));
    let layout_with = |groups: Vec<Group<String>>| Layout::new(Some(Node::dock(DockEdge::Start, vec![Column::new(groups)])), Vec::new());
    let layout = layout_with(groups.to_vec());
    let column = Rect::from_min_max(pos2(10.0, 50.0), pos2(210.0, 650.0));
    let columns = [("a".to_owned(), column)];
    let source = |kind: SourceKind<String>, top: f32| {
        let rect = Rect::from_min_size(pos2(20.0, top), vec2(60.0, 20.0));
        DockSource::new(kind, rect, egui::Id::NULL)
    };
    let sources = [
        source(SourceKind::Tab("a".to_owned()), 54.0),
        source(SourceKind::Tab("b".to_owned()), 54.0),
        source(SourceKind::GroupBar("a".to_owned()), 50.0),
        source(SourceKind::Tab("c".to_owned()), 250.0),
        source(SourceKind::GroupBar("d".to_owned()), 450.0),
        source(SourceKind::Tab("e".to_owned()), 700.0),
    ];
    let room = |panel: &str| group_rect_in(&layout, &columns, &sources, panel);
    let part = |top: f32, bottom: f32| Some(Rect::from_min_max(pos2(10.0, top), pos2(210.0, bottom)));
    assert_eq!(room("a"), part(50.0, 250.0));
    assert_eq!(room("b"), part(50.0, 250.0), "behind another tab");
    assert_eq!(room("c"), part(250.0, 450.0));
    assert_eq!(room("d"), part(450.0, 650.0), "the next header is under the column");
    assert_eq!(room("e").map(|rect| rect.is_positive()), Some(false), "scrolled out of the column");
    assert_eq!(room("x"), None, "not in the layout");

    let hidden_tabs = [
        source(SourceKind::Tab("a".to_owned()), 54.0),
        source(SourceKind::Divider(DividerKind::Groups("a".to_owned())), 240.0),
        source(SourceKind::Tab("d".to_owned()), 450.0),
    ];
    let room = |panel: &str| group_rect_in(&layout, &columns, &hidden_tabs, panel);
    assert_eq!(room("a"), part(54.0, 250.0), "above a group with hidden tabs");
    assert_eq!(room("c"), part(250.0, 450.0), "with hidden tabs");

    let mut folded = groups.to_vec();
    folded[1].minimized = true;
    let sources = [source(SourceKind::Tab("a".to_owned()), 54.0), source(SourceKind::Tab("c".to_owned()), 250.0)];
    let room = group_rect_in(&layout_with(folded), &columns, &sources, "d");
    assert_eq!(room, part(270.0, 650.0), "with hidden tabs, under a minimized group");
}

/// A reset of the workspace opens the flyout that the workspace was saved with. The flyout stays open also when a command
/// showed a panel under the flyout just before the reset.
#[test]
fn a_reset_keeps_the_flyout_it_opens() {
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": "brushes", "side": "Start"})).unwrap();
    h.frames(3);
    let point = narrow_window(&mut h, "brushes", 40.0);
    open_flyout(&mut h, "color");
    h.app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
    reveal_panel(&mut h.app, "brushes").unwrap();
    assert!(h.app.dock_rt.beside_flyout.is_some(), "the flyout waits for the next frame to close");
    h.app.run("window.workspace.reset", json!({})).unwrap();
    h.frames(10);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"));
    assert!(flyout_at(&h, point), "the flyout is drawn over Brushes, as it was saved");
}

/// A click on a tab of an open flyout shows that panel and leaves the keyboard with the field that has it. It gives the
/// keyboard to no control of the panel that it shows: when nothing had the keyboard, or a control of the panel that goes,
/// nothing has it after the click. The flyout stays open, also with Auto-Collapse Iconic Panels.
#[test]
fn a_click_on_a_tab_of_a_flyout_leaves_the_keyboard_alone() {
    let mut h = with_selection();
    open_flyout(&mut h, "appearance");
    focus_properties(&mut h.app).unwrap();
    h.frames(4);
    assert!(rotate_focused(&h), "the Rotate field of Properties has the keyboard");
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "the flyout beside Properties is open");
    let tab = h.tab("graphicStyles").expect("the Graphic Styles tab is drawn").center();
    assert!(flyout_on_top(&h.app, &h.ctx, tab), "the tab is in the flyout");
    assert!(!flyout_on_top(&h.app, &h.ctx, h.canvas().left_center()), "the far side of the canvas is not");
    h.click(tab);
    h.frames(2);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("graphicStyles"), "the click shows the panel of the tab");
    assert!(rotate_focused(&h), "the field keeps the keyboard: {:?}", h.focused_node());

    for (auto_collapse, in_flyout) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("auto-collapse {auto_collapse}, a control of the flyout focused {in_flyout}");
        let mut h = with_selection();
        h.app.session.prefs.auto_collapse_icon_panels = auto_collapse;
        h.frames(2);
        if in_flyout {
            open_flyout(&mut h, "appearance");
        } else {
            h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
            h.frames(2);
        }
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "{case}: the flyout is open");
        assert_eq!(focus::has_any(&h.ctx), in_flyout, "{case}: before the click, {:?}", h.focused_node());
        h.click(h.tab("graphicStyles").expect("the Graphic Styles tab is drawn").center());
        h.frames(2);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("graphicStyles"), "{case}: the click shows the panel of the tab");
        assert!(!focus::has_any(&h.ctx), "{case}: after the click, {:?}", h.focused_node());
    }

    // A command that opens another flyout before the next frame gives the keyboard to that panel.
    let mut h = with_selection();
    h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
    h.frames(2);
    let tab = h.tab("graphicStyles").expect("the Graphic Styles tab is drawn").center();
    h.frame(vec![Event::PointerMoved(tab), button(tab, true)]);
    h.frame(vec![button(tab, false)]);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("graphicStyles"), "the click picks the tab");
    open_flyout(&mut h, "color");
    assert!(focus::has_any(&h.ctx), "a control of Color has the keyboard");
}

/// The dock compares the flyout with the panel once it has drawn both, and asks for the frames that this takes: for a
/// flyout that opened or got wider just before the command, a closed panel that comes back to its column and a panel that
/// Tab hides. A flyout that a later command asks for stays open.
#[test]
fn a_flyout_across_the_canvas_closes_once_both_are_drawn() {
    type Step = fn(&mut Harness);
    let show_brushes: Step = |h| {
        reveal_panel(&mut h.app, "brushes").unwrap();
    };
    // The Control bar takes its height in the pass that draws the change, so that pass draws the dock more than once.
    let show_bar_and_brushes: Step = |h| {
        h.app.ui.control_bar = !h.app.ui.control_bar;
        reveal_panel(&mut h.app, "brushes").unwrap();
    };
    let show_color: Step = |h| {
        h.app.run("window.panel.activate", json!({"panel": "color"})).unwrap();
    };
    let close_brushes: Step = |h| {
        h.app.run("window.panel.close", json!({"panel": "brushes"})).unwrap();
        h.frames(3);
        assert!(!h.layout().contains(&"brushes".to_owned()), "Brushes is closed");
        open_flyout(h, "color");
    };
    let hide_panels: Step = |h| {
        open_flyout(h, "color");
        h.hide_panels(ChromeToggle::Panels);
    };
    let widen_color: Step = |h| {
        open_flyout(h, "color");
        let width = flyout_rect(h).expect("the flyout is drawn").width() + 60.0;
        let ctx = h.ctx.clone();
        apply(&mut h.app, Some(&ctx), vec![Action::resize_flyout_width("color".to_owned(), Some(width))]).unwrap();
    };
    let cases: [(&str, f32, [Step; 2], Option<&str>); 6] = [
        ("a flyout not drawn yet", 40.0, [show_color, show_brushes], None),
        ("a flyout not drawn at its new width yet", -10.0, [widen_color, show_brushes], None),
        ("a flyout that gets wider as the Control bar changes", -10.0, [widen_color, show_bar_and_brushes], None),
        ("a closed panel", 40.0, [close_brushes, show_brushes], None),
        ("hidden panels", 40.0, [hide_panels, show_brushes], None),
        ("a flyout asked for last", 40.0, [show_brushes, show_color], Some("color")),
    ];
    for (case, over, steps, flyout) in cases {
        let mut h = Harness::new();
        h.app.run("window.panel.dock", json!({"panel": "brushes", "side": "Start"})).unwrap();
        h.frames(3);
        let point = narrow_window(&mut h, "brushes", over);
        for step in steps {
            step(&mut h);
        }
        draw_while_asked(&mut h);
        assert!(panels_shown(&h.app), "{case}: the panels show");
        assert_eq!(h.app.ui.open_panel.as_deref(), flyout, "{case}");
        assert_eq!(flyout_at(&h, point), flyout.is_some(), "{case}: what lies over Brushes");
    }
}

/// A flyout opens towards the canvas, over the columns on that side of its icons. It closes for a panel in such a column. It
/// stays open for one between the icons and the window edge. In a window with room for both, it also stays open for one
/// docked on the other side of the canvas, however far in.
#[test]
fn the_flyout_closes_for_a_docked_panel_under_it() {
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": "layers", "column": true})).unwrap();
    for panel in ["swatches", "brushes"] {
        h.app.run("window.panel.dock", json!({"panel": panel, "side": "Start"})).unwrap();
    }
    h.frames(3);
    let layout = h.layout();
    let columns: Vec<bool> = end_columns(&layout).iter().map(|column| column.iconic).collect();
    assert_eq!(columns, [false, true, false], "Layers is in a column between the icons and the canvas");
    assert_eq!(column_of(&layout, "brushes").and_then(|(slot, _)| slot), Some((DockEdge::Start, 2)), "Tools and Swatches are further out");
    for (panel, flyout) in [("properties", Some("color")), ("brushes", Some("color")), ("layers", None)] {
        open_flyout(&mut h, "color");
        reveal_panel(&mut h.app, panel).unwrap();
        assert_eq!(h.app.ui.open_panel.as_deref(), flyout, "{panel}");
    }
}

/// A panel that is in front of a group minimized to its title bar shows its content.
#[test]
fn a_command_opens_the_minimized_group_of_its_panel() {
    let mut h = Harness::new();
    dock_in_front(&mut h, RETYPE);
    h.app.run("window.panel.minimize", json!({"panel": RETYPE, "minimized": true})).unwrap();
    h.frames(3);
    assert!(!visible(&h.app, RETYPE));
    h.app.run("ui.retype", json!({})).unwrap();
    h.frames(3);
    assert!(panel_body_shown(&h.app, RETYPE), "the panel shows its content");
}

/// Flattener Preview, which was never opened, floats, and Pattern Options, which was closed, comes back to its column of
/// icons with its flyout open. Make, Edit Pattern, and Swatch Options all open Pattern Options.
#[test]
fn flattener_preview_and_pattern_options_open_when_they_are_closed() {
    let flattener = crate::panels::flattener_preview::ID;
    let options = "patternOptions";
    let close_options = |h: &mut Harness| {
        h.app.run("window.panel.close", json!({"panel": options})).unwrap();
        h.frames(3);
        assert!(h.hidden(options) && !visible(&h.app, options), "Pattern Options is closed");
    };
    let mut h = with_selection();
    assert!(!h.layout().contains(&flattener.to_owned()), "Flattener Preview was never opened");
    h.app.run("ui.flattenerPreview", json!({})).unwrap();
    assert!(visible(&h.app, flattener), "Flattener Preview shows");

    close_options(&mut h);
    crate::menus::invoke(&mut h.app, "object.pattern.make", json!({"name": "Dots"}));
    assert!(visible(&h.app, options), "the menu command shows Pattern Options");
    h.app.run("object.pattern.done", json!({})).unwrap();
    close_options(&mut h);
    crate::menus::invoke(&mut h.app, "object.pattern.edit", json!({"name": "Dots"}));
    assert!(visible(&h.app, options), "Edit Pattern shows Pattern Options");
    h.app.run("object.pattern.done", json!({})).unwrap();
    close_options(&mut h);
    crate::dialogs::swatch_options::open(&mut h.app, "Dots").unwrap();
    assert!(visible(&h.app, options), "Swatch Options shows Pattern Options");
}

/// The Control bar draws before the dock and stays while Shift+Tab hides the panels. A click on its label of a placed image
/// shows the panels again with Links in view: its flyout open, or its floating window in front of the one that covered it.
/// So does a click whose release comes in the pass in which the key hides them.
#[test]
fn a_control_bar_link_shows_its_panel_while_shift_tab_hides_the_panels() {
    let links = crate::panels::links::ID;
    let with_image = || {
        let mut h = Harness::new();
        h.app.ui.control_bar = true;
        let data = vectorcraft_format::base64_encode(&crate::tests_sysclip::blue_png());
        h.app.run("file.place", json!({"name": "blue.png", "dataBase64": data, "link": false})).unwrap();
        h.app.select_tool("selection");
        h.frames(3);
        h
    };
    let label = |h: &Harness| h.named("Embedded", Role::Link).expect("the Control bar labels the image").center();

    for hides_during_the_click in [false, true] {
        let mut h = with_image();
        h.app.run("window.panel.dock", json!({"panel": links, "icon": true})).unwrap();
        h.app.ui.open_panel = None;
        h.frames(3);
        if hides_during_the_click {
            let at = label(&h);
            h.frame(vec![Event::PointerMoved(at), button(at, true)]);
            request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
            h.frame(vec![button(at, false)]);
        } else {
            h.hide_panels(ChromeToggle::PanelsKeepTools);
            let at = label(&h);
            h.click(at);
        }
        h.frames(3);
        assert!(panels_shown(&h.app), "the panels show again");
        assert_eq!(h.app.ui.open_panel.as_deref(), Some(links), "the flyout is open");
    }

    let mut h = with_image();
    let window = float_over_point(&mut h, links);
    assert_ne!(float_over_point(&mut h, "swatches"), window, "Swatches covers Links");
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    let at = label(&h);
    h.click(at);
    h.frames(3);
    assert!(panels_shown(&h.app), "the panels show again");
    assert_eq!(h.ctx.layer_id_at(POINT), Some(window), "Links is in front");
}

/// A request to show Properties keeps it visible when Tab or Shift+Tab is about to hide it.
#[test]
fn revealing_a_panel_cancels_a_queued_hide() {
    for command in ["window.dock", "window.panels"] {
        let mut h = Harness::new();
        assert!(visible(&h.app, "properties"));
        assert_eq!(h.app.run(command, json!({})).unwrap(), json!(false));
        reveal_panel(&mut h.app, "properties").unwrap();
        h.frames(3);
        assert!(panel_body_shown(&h.app, "properties"), "Properties stays visible after {command}");
    }
}

/// In Full Screen Mode Tab shows the bars and the panels, and Shift+Tab then hides the panels beside the bars. No window edge
/// shows them there. A command shows them again with its own in view, and Window › Learn takes a floating panel hidden this
/// way for hidden.
#[test]
fn a_command_shows_the_panels_that_shift_tab_hides_in_full_screen() {
    let mut h = Harness::new();
    float_over_point(&mut h, LEARN);
    h.app.run("view.screenMode", json!({"mode": 2})).unwrap();
    h.frames(3);
    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Panels);
    h.frames(3);
    for (command, params, panel) in [
        ("window.focusSelectionProperties", json!({}), "properties"),
        ("window.panel.activate", json!({"panel": "color"}), "color"),
        ("window.learn", json!({}), LEARN),
    ] {
        h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap();
        request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
        h.frames(3);
        assert!(!visible(&h.app, panel) && visible(&h.app, crate::toolbar::TOOLS), "Shift+Tab hides {panel} and keeps the tools");
        assert_eq!(inspect(&h.app, &h.ctx)["panelsShown"], json!(false));
        assert_eq!(h.app.run("window.panels.peek", json!({"side": "right"})), Err(peek::BARS_SHOW.to_owned()));
        h.app.run(command, params).unwrap();
        h.frames(3);
        assert!(visible(&h.app, panel) && panel_body_shown(&h.app, panel), "{command} shows {panel}");
        assert_eq!(inspect(&h.app, &h.ctx)["panelsShown"], json!(true));
    }
}

/// Presentation Mode and Full Screen Mode stay on when a command shows a panel. The panel is drawn once Presentation Mode
/// ends, and in Full Screen Mode once Tab shows the panels. A floating panel is then in front of the one that covered it.
#[test]
fn a_panel_shown_in_a_full_screen_mode_is_drawn_once_the_panels_are() {
    type Place = (&'static str, fn(&mut Harness) -> Option<egui::LayerId>);
    let places: [Place; _] = [
        ("never opened", |_| None),
        ("behind another tab", |h| {
            dock_in_front(h, LEARN);
            h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
            None
        }),
        ("in a column collapsed to icons", |h| {
            h.app.run("window.panel.dock", json!({"panel": LEARN, "icon": true})).unwrap();
            h.app.ui.open_panel = None;
            None
        }),
        ("floating under Swatches", |h| {
            let window = float_over_point(h, LEARN);
            assert_ne!(float_over_point(h, "swatches"), window, "Swatches covers Learn");
            Some(window)
        }),
    ];
    let drawn = |h: &Harness| h.named(LEARN, Role::TabPanel).is_some();
    for (place, arrange) in places {
        for mode in [2, 3] {
            let mut h = Harness::new();
            let window = arrange(&mut h);
            h.app.run("view.screenMode", json!({"mode": mode})).unwrap();
            h.frames(3);
            let answer = h.app.run("window.learn", json!({"show": true}));
            assert_eq!(answer, Ok(json!(mode == 2)), "{place}, mode {mode}");
            h.frames(3);
            assert_eq!((h.app.ui.screen_mode, drawn(&h)), (mode, false), "{place}: the mode stays on and hides the panel");
            if mode == 2 {
                request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Panels);
            } else {
                h.app.run("view.screenMode", json!({"mode": 0})).unwrap();
            }
            h.frames(3);
            assert!(drawn(&h), "{place}: the panel is drawn after mode {mode}");
            if window.is_some() {
                assert_eq!(h.ctx.layer_id_at(POINT), window, "the floating panel is in front after mode {mode}");
            }
        }
    }
}

/// A floating window that waits for the end of Presentation Mode to come forward no longer does once another workspace, which
/// has windows of its own, is in use.
#[test]
fn another_workspace_ends_the_wait_of_a_floating_panel() {
    let mut h = Harness::new();
    float_over_point(&mut h, LEARN);
    h.app.run("view.presentation", json!({})).unwrap();
    h.frames(3);
    h.app.run("window.learn", json!({"show": true})).unwrap();
    h.frames(3);
    assert_eq!(h.app.dock_rt.raise.as_deref(), Some(LEARN), "the window waits");
    h.app.run("window.workspace", json!({"name": "Layout"})).unwrap();
    assert_eq!(h.app.dock_rt.raise, None);
}

/// What a command takes to be in view while the window draws and Shift+Tab hides the panels: the tool rails, which stay, and
/// the panels of a revealed edge. Showing one of those leaves the other panels hidden.
#[test]
fn tool_rails_and_panels_at_a_revealed_edge_are_in_view_during_the_pass() {
    let mut h = Harness::new();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    let show_properties = |h: &mut Harness| {
        let seen = in_pass(h, |app| {
            let seen = (visible(app, crate::toolbar::TOOLS), visible(app, "properties"));
            reveal_panel(app, "properties").unwrap();
            seen
        });
        h.frames(3);
        (seen, panels_shown(&h.app))
    };
    h.app.run("window.panels.peek", json!({"side": "right"})).unwrap();
    h.frames(3);
    assert_eq!(show_properties(&mut h), ((true, true), false), "the edge shows Properties");
    h.app.run("window.panels.peek", json!({"side": null})).unwrap();
    h.frames(3);
    assert_eq!(show_properties(&mut h), ((true, false), true), "Properties is hidden with the other panels");
}

/// While Tab hides the panels and the window edge shows a dock, a command run from it leaves the other panels hidden when
/// its panel is behind another tab of that dock or in its column of icons. One that shows a floating panel ends the hide.
#[test]
fn showing_a_panel_of_the_revealed_edge_leaves_the_others_hidden() {
    let mut h = Harness::new();
    dock_in_front(&mut h, INSPECTOR);
    h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
    float_over_point(&mut h, "swatches");
    hide_and_peek(&mut h);
    for (panel, all_shown) in [(INSPECTOR, false), ("color", false), ("swatches", true)] {
        in_pass(&mut h, |app| reveal_panel(app, panel)).unwrap();
        h.frames(3);
        assert!(showing(&h.app.ui, panel), "{panel} is in front of its group or in the open flyout");
        assert_eq!(panels_shown(&h.app), all_shown, "{panel}");
    }
}

/// A click in Learn at a revealed window edge leaves the other panels hidden. Running `window.learn {}` while the window
/// draws puts Learn away.
#[test]
fn learn_works_at_the_revealed_edge() {
    let mut h = Harness::new();
    dock_in_front(&mut h, LEARN);
    hide_and_peek(&mut h);
    let skills = h.tab("Skills").expect("the edge shows Learn with its Skills tab").center();
    h.click(skills);
    h.frames(2);
    assert_eq!(h.app.ui.learn.tab, crate::panels::learn::Tab::Skills, "the click chooses the tab");
    assert!(!panels_shown(&h.app), "Tab still hides the panels");
    assert_eq!(in_pass(&mut h, |app| app.run("window.learn", json!({}))), Ok(json!(false)));
    assert!(!showing(&h.app.ui, LEARN), "the panel is put away");
}

/// The command of Shift+Tab, run while the shell of the window draws a pass, knows that the panels are hidden and answers
/// that it shows them. The shell stands in an env scope, as the app shows it: the scope is part of the shell's egui id,
/// and the shell keeps what it hides under that id.
#[test]
fn shift_tab_run_during_the_pass_shows_the_panels_it_hid() {
    use craft::ui::{
        runtime::env::{WindowKey, with_env},
        shell::AppShell,
    };

    let mut h = Harness::new();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    h.time += 0.05;
    let input = egui::RawInput { time: Some(h.time), screen_rect: Some(h.screen), ..Default::default() };
    let mut answer = None;
    crate::testing::part_frame(&mut h.app, &h.ctx, input, |app, ui| {
        begin_shell_pass(app, ui.ctx());
        let shell = AppShell::new(WindowKey::main()).body(|_, cx, app: &mut VectorcraftApp| {
            note_shell(app, cx.shell().as_ref());
            answer.get_or_insert_with(|| app.run("window.panels", json!({})));
        });
        with_env(ui, |_| {}, |ui| shell.show(ui, app));
        end_shell_pass(app);
    });
    assert_eq!(answer, Some(Ok(json!(true))));
    h.frames(3);
    assert!(panels_shown(&h.app), "the panels show again");
}

/// Focus Selection Properties gives the Rotate field the keyboard once Properties is in view: after the pass that shows the
/// hidden panels, after the change that opens the panel again from a column collapsed to icons, and after the one that
/// brings it to the front at a revealed edge, where the other panels stay hidden.
#[test]
fn a_focus_request_waits_for_the_panel_its_command_shows() {
    use crate::panels::properties::cancel_hidden_focus;

    let mut h = with_selection();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    in_pass(&mut h, focus_properties).unwrap();
    cancel_hidden_focus(&mut h.app);
    h.frames(3);
    assert!(rotate_focused(&h), "hidden with the other panels");

    let mut h = with_selection();
    close_from_icons(&mut h, "properties");
    in_dock_pass(&mut h, focus_properties).unwrap();
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"), "the flyout opens");
    h.frames(4);
    assert!(rotate_focused(&h), "closed from a column of icons");

    let mut h = with_selection();
    dock_in_front(&mut h, INSPECTOR);
    hide_and_peek(&mut h);
    begin_shell_pass(&mut h.app, &h.ctx);
    in_dock_pass(&mut h, focus_properties).unwrap();
    end_shell_pass(&mut h.app);
    cancel_hidden_focus(&mut h.app);
    h.frames(3);
    assert!(rotate_focused(&h) && !panels_shown(&h.app), "behind a tab of the revealed edge");
}

/// Of two commands that run in one pass of the dock, the last has its panel in front, also when that panel was in front
/// before the pass and the first command asked for another tab of its group, closed the panel or minimized the group. The
/// field that it highlights takes the keyboard then.
#[test]
fn the_last_command_of_a_pass_has_its_tab_in_front() {
    let close = || ("window.panel.close", json!({"panel": "character"}));
    for (other, in_flyout, (first, params)) in [
        ("layers", false, ("window.panel.activate", json!({"panel": "layers"}))),
        ("color", true, ("window.panel.activate", json!({"panel": "color"}))),
        ("layers", false, close()),
        ("color", true, close()),
        ("layers", false, ("window.panel.minimize", json!({"panel": "character", "minimized": true}))),
    ] {
        let mut h = Harness::new();
        h.app.run("window.panel.dock", json!({"panel": "character", "anchor": other})).unwrap();
        h.app.run("window.panel.activate", json!({"panel": "character"})).unwrap();
        h.frames(3);
        assert_eq!(h.app.ui.open_panel.as_deref(), in_flyout.then_some("character"), "where {other} is");
        assert!(visible(&h.app, "character"), "Character is in front of {other}");
        in_dock_pass(&mut h, |app| {
            app.run(first, params)?;
            app.run("type.highlightFontSize", json!({}))
        })
        .unwrap();
        h.frames(4);
        let case = format!("beside {other} after {first}");
        assert_eq!(front_of_group(&h.layout(), "character").as_deref(), Some("character"), "the tab {case}");
        assert!(h.named("character", Role::TabPanel).is_some(), "Character is drawn {case}");
        let focused = h.focused_node().and_then(|node| node.label()).map(str::to_lowercase);
        assert_eq!(focused.as_deref(), Some("font size"), "the field takes the keyboard {case}");
    }
}

/// A change that the layout refuses shows no panel: the flyout stays closed, and the field that was to take the keyboard
/// leaves it alone when the panel opens later.
#[test]
fn a_refused_change_shows_no_panel() {
    let unknown = || vec![Action::activate("no such panel".to_owned())];
    let mut h = with_selection();
    close_from_icons(&mut h, "properties");
    let layout = h.layout();
    let refusal = apply(&mut h.app, None, unknown()).unwrap_err();
    let refused = in_dock_pass(&mut h, |app| {
        let answer = focus_properties(app);
        let ctx = app.ui_ctx.clone();
        apply(app, ctx.as_ref(), unknown())?;
        answer
    });
    assert_eq!(refused, Err(refusal), "the unknown panel refuses the whole change");
    h.frames(3);
    assert_eq!((h.layout(), h.app.ui.open_panel.clone()), (layout, None));
    open_flyout(&mut h, "properties");
    assert!(!rotate_focused(&h));
}
