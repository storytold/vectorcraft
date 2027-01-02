//! The docked tool rails replay while nothing they show changed, and run when something did.

use craft::ui::testing::audit_replays;

use super::*;
use crate::toolbar::{RAIL_RUNS, slot_id};

/// How many times `frames` showed a rail.
fn rail_runs_in(h: &mut Harness, frames: impl FnOnce(&mut Harness)) -> usize {
    let before = RAIL_RUNS.with(std::cell::Cell::get);
    frames(h);
    RAIL_RUNS.with(std::cell::Cell::get) - before
}

/// Where the dock column of `panel` was placed in the last frame.
fn column_rect(h: &Harness, panel: &str) -> Rect {
    h.app.dock_rt.columns.iter().find(|(first, _)| first == panel).map(|(_, rect)| *rect).expect("the rail's column is placed")
}

/// What the last frame showed in the column of `panel`: each accessibility node (role, name, pressed state, whether it
/// is dimmed, place) and each shape.
fn picture(h: &Harness, panel: &str) -> (Vec<String>, Vec<egui::Shape>) {
    let column = column_rect(h, panel).expand(1.0);
    let nodes = h.nodes.iter().filter_map(|(_, node)| {
        let b = node.bounds()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
        column.contains_rect(rect).then(|| format!("{:?} {:?} {:?} {} {rect:?}", node.role(), node.label(), node.toggled(), node.is_disabled()))
    });
    let shapes = crate::tests_labels::flat_painted_shapes(&h.shapes).into_iter().filter(|shape| column.contains_rect(shape.visual_bounding_rect()));
    (nodes.collect(), shapes.collect())
}

/// Shows a frame in which every rail that would replay runs instead, and compares the two: the replay audit panics at
/// the first difference.
fn compare_with_a_fresh_run(h: &mut Harness) {
    audit_replays(&h.ctx, true);
    let runs = rail_runs_in(h, |h| h.frames(1));
    audit_replays(&h.ctx, false);
    assert!(runs > 0, "the audit runs the rail");
}

/// The names of the pressed tool buttons in the column of `panel`.
fn pressed_tools(h: &Harness, panel: &str) -> Vec<String> {
    let column = column_rect(h, panel);
    let pressed = h.nodes.iter().filter(|(_, node)| {
        let inside = node.bounds().is_some_and(|b| column.contains(pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)));
        // The active well under the tools is pressed too.
        let tool = vectorcraft_tools::catalog::all_tools().any(|tool| node.label() == Some(tl!(tool.label)));
        inside && tool && node.toggled() == Some(egui::accesskit::Toggled::True)
    });
    pressed.filter_map(|(_, node)| node.label().map(str::to_owned)).collect()
}

/// A key going down or up with `modifiers` held.
fn key_event(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

/// Runs command `id`, which works in these tests.
fn run(h: &mut Harness, id: &str, params: Value) {
    h.app.run(id, params).unwrap();
}

/// Sets preference `key`.
fn pref(h: &mut Harness, key: &str, value: Value) {
    run(h, "prefs.set", json!({"key": key, "value": value}));
}

/// Draws two rectangles of different fills and leaves the second one selected.
fn two_fills(h: &mut Harness) {
    for (x, color) in [(20, "#ff8010"), (90, "#1080ff")] {
        run(h, "select.none", json!({}));
        run(h, "paint.setFill", json!({"color": color}));
        run(h, "shape.rectangle", json!({"x": x, "y": 30, "width": 40, "height": 40}));
    }
}

/// A change of one thing the Tools rail shows.
struct Change {
    name: &'static str,
    make: fn(&mut Harness),
    /// The rail's column gets another width or place, for which a frame can take more than one pass.
    moves: bool,
    /// The rail goes on running while the change lasts: a palette is open, the located tool's mark moves or no canvas
    /// is laid out.
    live: bool,
    /// The rail looks different after it. A tool card shows only while the pointer rests on its tool.
    seen: bool,
}

/// A change that the next frame's single run of the rail shows.
const fn once(name: &'static str, make: fn(&mut Harness)) -> Change {
    Change { name, make, moves: false, live: false, seen: true }
}

/// A change of the place or width of the rail's column.
const fn moving(name: &'static str, make: fn(&mut Harness)) -> Change {
    Change { moves: true, ..once(name, make) }
}

/// A change that keeps the rail running while it lasts.
const fn live(name: &'static str, make: fn(&mut Harness)) -> Change {
    Change { live: true, ..once(name, make) }
}

/// What the Tools rail shows that can change with no input at the dock, one thing at a time.
const CHANGES: [Change; 37] = [
    once("the tool", |h| h.app.select_tool("pencil")),
    once("a tool of a group that shows another", |h| h.app.select_tool("star")),
    once("the tool a slot showed last", |h| h.app.ui.tools_last_used.set(slot_id("pen"), "addAnchor".into())),
    once("the fill", |h| run(h, "paint.setFill", json!({"color": "#20c040"}))),
    once("the stroke", |h| run(h, "paint.setStroke", json!({"color": "#c02080"}))),
    once("the active well", |h| run(h, "paint.toggleActive", json!({}))),
    once("the last color", |h| h.app.session.last_solid = vectorcraft_color::Color::rgb(0.2, 0.6, 0.9)),
    once("the last gradient", |h| h.app.session.last_gradient.angle += 40.0),
    once("the selection", two_fills),
    once("fills that differ", |h| run(h, "select.all", json!({}))),
    once("the drawing mode", |h| run(h, "view.drawMode", json!({"mode": "behind"}))),
    moving("two columns", |h| run(h, "window.toolbarColumns", json!({"double": true}))),
    once("the drawing mode in two columns", |h| run(h, "view.drawMode", json!({"mode": "normal"}))),
    live("the open palette", |h| h.app.ui.palette_open = true),
    once("the closed palette", |h| h.app.ui.palette_open = false),
    Change { seen: false, ..once("the tool cards", |h| pref(h, "showToolCards", json!(true))) },
    live("a located tool", |h| run(h, "learn.locateTool", json!({"tool": "zoom"}))),
    once("the end of the located tool's mark", |h| h.app.ui.learn_locate = None),
    once("the group labels", |h| pref(h, "toolGroupLabels", json!(true))),
    once("the density", |h| run(h, "window.toolbarCompact", json!({"on": true}))),
    once("the tool icons", |h| pref(h, "uiToolIcons", json!("current"))),
    moving("the tool icon size", |h| pref(h, "toolIconSize", json!("large"))),
    moving("the tool icon size set back", |h| pref(h, "toolIconSize", json!("regular"))),
    once("the language", |h| pref(h, "interfaceLanguage", json!("de"))),
    once("the language set back", |h| pref(h, "interfaceLanguage", json!("en"))),
    once("a tool taken off the toolbar", |h| run(h, "toolbar.removeTool", json!({"tool": "curvature"}))),
    once("a tool taken out of its group", |h| run(h, "toolbar.removeTool", json!({"tool": "curvatureCircle"}))),
    once("the Advanced toolbar", |h| run(h, "window.toolbarAdvanced", json!({"advanced": true}))),
    once("the Basic toolbar", |h| run(h, "window.toolbarAdvanced", json!({"advanced": false}))),
    once("no Fill and Stroke", |h| run(h, "toolbar.show", json!({"control": "fillStroke", "on": false}))),
    once("no coloring controls", |h| run(h, "toolbar.show", json!({"control": "coloring", "on": false}))),
    once("no drawing modes", |h| run(h, "toolbar.show", json!({"control": "drawMode", "on": false}))),
    once("no screen mode", |h| run(h, "toolbar.show", json!({"control": "screenMode", "on": false}))),
    once("every control again", |h| h.app.ui.toolbar_show = Default::default()),
    moving("the other side of the window", |h| run(h, "window.panel.dock", json!({"panel": "tools", "side": "End"}))),
    once("Home over the document", |h| run(h, "app.home", json!({}))),
    live("no document", |h| {
        h.app.ui.home = None;
        h.app.session.execute("file.close", &json!({})).unwrap();
    }),
];

/// While nothing the Tools rail shows changes, idle passes and pointer moves over the canvas replay its column.
#[test]
fn idle_passes_and_canvas_moves_replay_the_tool_rail() {
    let mut h = settled();
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(10)), 0, "idle passes");
    let canvas = h.canvas();
    let moves = rail_runs_in(&mut h, |h| {
        for k in 0..10 {
            h.frame(vec![Event::PointerMoved(canvas.center() + vec2(k as f32 * 7.0, k as f32 * 3.0))]);
        }
    });
    assert_eq!(moves, 0, "pointer moves over the canvas");
    compare_with_a_fresh_run(&mut h);
}

/// A plug-in another test installs while the rail's runs are counted does not run it: the install waits until the window
/// is dropped.
#[test]
fn a_plugin_another_test_installs_waits_for_the_counted_window() {
    use vectorcraft_plugins::{registry, steady, wat as tpl};
    let id = "test.ui.rail.steady";
    let mut h = settled();
    let revision = registry::revision();
    let installing = std::thread::spawn(move || {
        let module = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
        registry::install_bytes(&wat::parse_str(module).unwrap()).map(|_| ()).unwrap();
    });
    let asked = || steady::change_asked(installing.thread().id()) || installing.is_finished();
    vectorcraft_testkit::wait_until("the install to ask for its change", asked);
    // A thread's first guard waits for a change that can start, so an install the window did not hold back has ended
    // here.
    let guard = steady::steady_plugins();
    let runs = rail_runs_in(&mut h, |h| h.frames(5));
    let during = registry::revision();
    drop(guard);
    drop(h);
    installing.join().unwrap();
    assert!(registry::remove(id), "the plug-in is installed once the window is dropped");
    assert_eq!((runs, during), (0, revision), "the rail replays, and the plug-ins hold still");
}

/// Each change of what the rail shows runs it in the next frame and changes its picture, and the rail then replays,
/// showing what a fresh run shows. Every change that fails is reported.
#[test]
fn each_change_of_what_the_rail_shows_runs_it() {
    let mut h = settled();
    // The Properties panel shows the option rows of the active tool, and rows shown for the first time take a second pass
    // of the frame to be laid out. With the panel closed, each frame has the one pass whose runs count here.
    run(&mut h, "window.panel.close", json!({"panel": "properties"}));
    h.frames(12);
    let mut wrong = Vec::new();
    for change in CHANGES {
        let before = picture(&h, "tools");
        (change.make)(&mut h);
        let runs = rail_runs_in(&mut h, |h| h.frames(1));
        h.frames(12);
        let later = rail_runs_in(&mut h, |h| h.frames(3));
        let changed = picture(&h, "tools") != before;
        let ran = runs == 1 || (change.moves && runs > 1);
        if (ran, later > 0, changed) != (true, change.live, change.seen) {
            wrong.push(format!("{}: {runs} runs in the next frame, {later} in three later ones, picture changed: {changed}", change.name));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// At each Tool Icon Size, in one and two columns, a rail that ran for new colors replays as a fresh run shows it. The
/// run lays the wells and the color chips out anew and the fresh run replays them, and the enlarged buttons under them
/// keep their ids in both.
#[test]
fn a_replayed_rail_of_enlarged_tools_shows_what_a_fresh_run_shows() {
    let mut h = settled();
    for double in [false, true] {
        run(&mut h, "window.toolbarColumns", json!({"double": double}));
        for (size, color) in [("large", "#20c040"), ("extraLarge", "#c02080"), ("regular", "#3050f0")] {
            pref(&mut h, "toolIconSize", json!(size));
            h.frames(12);
            run(&mut h, "paint.setFill", json!({"color": color}));
            assert!(rail_runs_in(&mut h, |h| h.frames(1)) > 0, "{size}, double {double}: the new fill runs the rail");
            h.frames(12);
            assert_eq!(rail_runs_in(&mut h, |h| h.frames(3)), 0, "{size}, double {double}: the rail replays");
            compare_with_a_fresh_run(&mut h);
        }
    }
}

/// Holding Space or Cmd/Ctrl over the canvas borrows a tool for the canvas only: the rail goes on marking the active
/// tool, as a fresh run does.
#[test]
fn a_held_modifier_leaves_the_active_tool_marked() {
    let mut h = settled();
    h.app.select_tool("pencil");
    h.frames(12);
    assert_eq!(pressed_tools(&h, "tools"), ["Pencil Tool"]);
    let over = h.canvas().center();
    h.frame(vec![Event::PointerMoved(over)]);
    let command = egui::Modifiers::COMMAND;
    for (name, down, up) in [
        ("Space", vec![key_event(egui::Key::Space, true, Default::default())], vec![key_event(egui::Key::Space, false, Default::default())]),
        ("Cmd/Ctrl", vec![Event::ModifiersChanged(command)], vec![Event::ModifiersChanged(Default::default())]),
    ] {
        for events in [down, up] {
            h.frame(events);
            h.frames(2);
            assert_eq!(h.app.session.tool_id(), "pencil", "{name} leaves the active tool");
            assert_eq!(pressed_tools(&h, "tools"), ["Pencil Tool"], "{name}");
            compare_with_a_fresh_run(&mut h);
        }
    }
}

/// A tool's shortcut held down chooses the tool, which the rail marks at once, and its release marks the tool before it
/// again.
#[test]
fn a_held_tool_shortcut_marks_its_tool_until_the_release() {
    let mut h = settled();
    pref(&mut h, "holdToolKeys", json!(true));
    h.app.select_tool("pencil");
    h.frames(12);
    let over = h.canvas().center();
    h.frame(vec![Event::PointerMoved(over)]);
    h.frame(vec![key_event(egui::Key::M, true, Default::default())]);
    assert!(rail_runs_in(&mut h, |h| h.frames(1)) > 0, "the chosen tool runs the rail");
    assert_eq!(h.app.session.tool_id(), "rectangle");
    assert_eq!(pressed_tools(&h, "tools"), ["Rectangle Tool"]);
    h.frames(12);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(3)), 0, "the rail replays while the key is held");
    h.frame(vec![key_event(egui::Key::M, false, Default::default())]);
    assert!(rail_runs_in(&mut h, |h| h.frames(1)) > 0, "the tool that comes back runs the rail");
    assert_eq!(h.app.session.tool_id(), "pencil");
    assert_eq!(pressed_tools(&h, "tools"), ["Pencil Tool"]);
}

/// A click on a control of the replayed rail runs its command once: one click steps the drawing mode by one, and one
/// click on Swap exchanges the fill and the stroke.
#[test]
fn a_click_on_the_replayed_rail_runs_its_command_once() {
    let mut h = settled();
    run(&mut h, "paint.setFill", json!({"color": "#20c040"}));
    run(&mut h, "paint.setStroke", json!({"color": "#c02080"}));
    h.frames(12);
    let control = |h: &Harness, label: &str| {
        let column = column_rect(h, "tools");
        let rects = h.nodes.iter().filter(|(_, node)| node.label() == Some(label)).filter_map(|(_, node)| node.bounds());
        let mut centers = rects.map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32));
        centers.find(|at| column.contains(*at)).unwrap_or_else(|| panic!("{label} is in the rail"))
    };
    let mode = control(&h, "Draw Normal");
    h.click(mode);
    assert_eq!(h.app.session.draw_mode, vectorcraft_engine::DrawMode::Behind);
    let (fill, stroke) = crate::panels::current_paints(&h.app);
    assert_ne!(fill, stroke);
    let [_, _, swap, _] = crate::panels::proxy_names(&h.ctx);
    let swap = control(&h, &swap);
    h.click(swap);
    assert_eq!(crate::panels::current_paints(&h.app), (stroke, fill));
}

/// The rail draws the All Tools drawer, so it runs in every pass while the drawer is open on it, and replays again once
/// the drawer has closed.
#[test]
fn the_open_drawer_runs_the_rail_in_every_pass() {
    let mut h = settled();
    run(&mut h, "window.editToolbar", json!({}));
    h.frames(12);
    assert!(h.app.ui.tools_drawer, "the drawer is open");
    assert!(rail_runs_in(&mut h, |h| h.frames(5)) >= 5, "every pass runs the rail");
    h.app.ui.tools_drawer = false;
    assert!(rail_runs_in(&mut h, |h| h.frames(1)) > 0, "the closed drawer runs the rail");
    h.frames(12);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(5)), 0, "the rail replays again");
    compare_with_a_fresh_run(&mut h);
}

/// Floating a bottom-docked toolbar by command gives its new column grid steps.
#[test]
fn a_command_floating_a_bottom_toolbar_restores_resize_steps() {
    let mut h = settled();
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"}));
    let panel = Owner::Toolbar(h.app.ui.custom_toolbars.first().unwrap().id).panel();
    let bottom = Action::move_beside(panel.clone(), CANVAS.to_owned(), DockPlacement::Edge(DockSide::Bottom));
    run(&mut h, "window.panel.layout", json!({"action": bottom}));
    let layout = layout_of(&h.app.ui);
    assert!(floating_window(layout, &panel).is_none());
    assert!(column_of(layout, &panel).is_none());

    run(&mut h, "window.toolbar.float", json!({"name": "Mine"}));
    let layout = layout_of(&h.app.ui);
    assert!(floating_window(layout, &panel).is_some());
    let steps = column_of(layout, &panel).expect("a floating toolbar has a column").1.steps;
    assert!(steps.is_some_and(|steps| steps >= 1), "the floating column snaps to whole toolbar steps");
}

/// A docked toolbar made with New Toolbar and a docked strip torn off the Tools panel replay too, and run when the tool
/// changes. A toolbar with a command button runs in every pass, as the button shows its command's state.
#[test]
fn docked_toolbars_and_strips_replay_until_the_tool_changes() {
    let mut h = settled();
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    for tool in ["pen", "zoom"] {
        run(&mut h, "toolbar.addTool", json!({"tool": tool, "toolbar": "Mine"}));
    }
    run(&mut h, "window.toolbar.dock", json!({"name": "Mine"}));
    let id = h.app.ui.custom_toolbars.first().expect("the toolbar is made").id;
    let mine = format!("toolbar:{id}");
    h.frames(15);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(5)), 0, "the toolbar and the Tools panel replay");
    h.app.select_tool("zoom");
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(1)), 2, "a new tool runs the toolbar and the Tools panel");
    assert_eq!(pressed_tools(&h, &mine), ["Zoom Tool"]);
    h.frames(12);
    compare_with_a_fresh_run(&mut h);
    run(&mut h, "toolbar.addCommand", json!({"command": "edit.undo", "toolbar": "Mine"}));
    h.frames(12);
    assert!(rail_runs_in(&mut h, |h| h.frames(5)) >= 5, "a command button runs the toolbar in every pass");
    run(&mut h, "window.toolbar.custom", json!({"name": "Mine", "show": false}));

    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, "rectangle");
    run(&mut h, "window.floatTools", json!({"tool": "rectangle", "floating": true}));
    run(&mut h, "window.panel.dock", json!({"panel": strip, "side": "start"}));
    h.frames(15);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(5)), 0, "the strip and the Tools panel replay");
    h.app.select_tool("star");
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(1)), 2, "a new tool runs the strip and the Tools panel");
    assert_eq!(pressed_tools(&h, &strip), ["Star Tool"]);
    h.frames(12);
    compare_with_a_fresh_run(&mut h);
}

/// The best contrast against the panel of an edge the last frame drew around the button named `name`; `None` when the
/// button has no edge. A stroke in the color of the button's own fill is no edge: a look without one paints it.
fn edge_contrast(h: &Harness, name: &str) -> Option<f64> {
    use craft::theme::{ColorToken, Rgba, contrast_ratio};
    let cell = h.icon(name).unwrap_or_else(|| panic!("{name} is drawn"));
    let panel = Env::of_root(&h.ctx).tokens.tokens().color(ColorToken::SurfacePanel);
    let plates: Vec<_> = crate::tests_labels::flat_painted_shapes(&h.shapes)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(r) => Some(r),
            _ => None,
        })
        .filter(|r| cell.expand(1.0).contains_rect(r.rect) && r.rect.contains_rect(cell.shrink(cell.width() / 4.0)))
        .collect();
    plates
        .iter()
        .filter(|r| r.stroke.width > 0.0 && r.stroke.color.a() > 0)
        .filter(|r| plates.iter().all(|plate| plate.fill != r.stroke.color))
        .map(|r| contrast_ratio(Rgba::rgb(r.stroke.color.r(), r.stroke.color.g(), r.stroke.color.b()), panel))
        .max_by(f64::total_cmp)
}

/// With User Interface › Contrast at High the active tool, and a toggle that is on in a panel, have an edge that stands
/// apart from the panel on a light and on a dark interface, and the other tools have none. At Standard, before High and
/// after it, neither has one (#14214).
#[test]
fn high_contrast_puts_an_edge_around_the_active_tool() {
    use craft::theme::{Contrast, non_text_contrast_min};
    let least = non_text_contrast_min(Contrast::High);
    let mut h = settled();
    h.app.ui.view.guides = true;
    h.app.select_tool("pencil");
    for brightness in ["mediumLight", "dark"] {
        pref(&mut h, "uiBrightness", json!(brightness));
        pref(&mut h, "uiContrast", json!("standard"));
        h.frames(12);
        for on in ["Pencil Tool", "Hide Guides"] {
            assert_eq!(edge_contrast(&h, on), None, "{brightness}: {on} at Standard");
        }

        pref(&mut h, "uiContrast", json!("high"));
        h.frames(12);
        assert_eq!(pressed_tools(&h, "tools"), ["Pencil Tool"]);
        for on in ["Pencil Tool", "Hide Guides"] {
            let ratio = edge_contrast(&h, on).unwrap_or_else(|| panic!("{brightness}: {on} has an edge at High"));
            assert!(ratio >= least, "{brightness}: the edge of {on} is {ratio:.2}:1 against the panel, below {least}:1");
        }
        assert_eq!(edge_contrast(&h, "Rectangle Tool"), None, "{brightness}: a tool that is not active at High");
    }
}

/// In a column collapsed to icons, High contrast puts the same edge around the icon of the open panel, and none around
/// the others.
#[test]
fn high_contrast_puts_an_edge_around_the_open_panels_icon() {
    use craft::theme::{Contrast, non_text_contrast_min};
    let mut h = settled();
    pref(&mut h, "uiBrightness", json!("mediumLight"));
    run(&mut h, "window.collapseDock", json!({"collapsed": true}));
    h.frames(1);
    h.f7();
    h.frames(12);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "the Layers flyout is open");
    assert_eq!(edge_contrast(&h, "layers"), None, "the open panel's icon at Standard");

    pref(&mut h, "uiContrast", json!("high"));
    h.frames(12);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "the flyout stays open");
    let ratio = edge_contrast(&h, "layers").expect("the open panel's icon has an edge at High");
    assert!(ratio >= non_text_contrast_min(Contrast::High), "the icon's edge is {ratio:.2}:1 against the panel");
    assert_eq!(edge_contrast(&h, "swatches"), None, "the icon of a closed panel at High");
}

/// With Contrast at System the interface takes the system's contrast and follows it as it changes, with no preference
/// changed: the edges of the active tool, of a toggle that is on in a panel and of the open panel's icon come and go
/// with it. Standard and High keep their look whatever the system asks for.
#[test]
fn system_contrast_follows_the_systems_setting() {
    use craft::theme::{Contrast, non_text_contrast_min};
    use craft::ui::testing::style::report_os_contrast;
    let least = non_text_contrast_min(Contrast::High);
    let edged = |h: &Harness, on: &str| edge_contrast(h, on).is_some_and(|ratio| ratio >= least);
    let mut h = settled();
    h.app.ui.view.guides = true;
    h.app.select_tool("pencil");
    pref(&mut h, "uiBrightness", json!("mediumLight"));
    pref(&mut h, "uiContrast", json!("system"));
    h.frames(12);
    for on in ["Pencil Tool", "Hide Guides"] {
        assert_eq!(edge_contrast(&h, on), None, "{on} while the system gives no answer");
    }
    for (asked, high) in [(Contrast::High, true), (Contrast::Standard, false), (Contrast::High, true)] {
        report_os_contrast(&h.ctx, asked);
        h.frames(12);
        assert_eq!(h.app.session.prefs.ui_contrast, "system");
        for on in ["Pencil Tool", "Hide Guides"] {
            if high {
                assert!(edged(&h, on), "{on} with the system at {asked:?}");
            } else {
                assert_eq!(edge_contrast(&h, on), None, "{on} with the system at {asked:?}");
            }
        }
        assert_eq!(edge_contrast(&h, "Rectangle Tool"), None, "a tool that is not active with the system at {asked:?}");
    }

    pref(&mut h, "uiContrast", json!("standard"));
    h.frames(12);
    assert_eq!(edge_contrast(&h, "Pencil Tool"), None, "Standard with the system at High");
    report_os_contrast(&h.ctx, Contrast::Standard);
    pref(&mut h, "uiContrast", json!("high"));
    h.frames(12);
    assert!(edged(&h, "Pencil Tool"), "High with the system at Standard");

    pref(&mut h, "uiContrast", json!("system"));
    run(&mut h, "window.collapseDock", json!({"collapsed": true}));
    h.frames(1);
    h.f7();
    h.frames(12);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "the Layers flyout is open");
    assert_eq!(edge_contrast(&h, "layers"), None, "the open panel's icon with the system at Standard");
    report_os_contrast(&h.ctx, Contrast::High);
    h.frames(12);
    assert!(edged(&h, "layers"), "the open panel's icon with the system at High");
}

/// The names screen readers read for the toolbars that hold a button named `tool` in the last frame, sorted.
fn rails_with(h: &Harness, tool: &str) -> Vec<String> {
    use egui::accesskit::{Node, NodeId, Role};
    let nodes: std::collections::HashMap<NodeId, &Node> = h.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let holds = |rail: &Node| {
        let mut open = rail.children().to_vec();
        while let Some(id) = open.pop() {
            let Some(node) = nodes.get(&id) else { continue };
            if node.role() == Role::Button && node.label() == Some(tool) {
                return true;
            }
            open.extend_from_slice(node.children());
        }
        false
    };
    let rails = nodes.values().filter(|node| node.role() == Role::Toolbar && holds(node));
    let mut names: Vec<String> = rails.map(|node| node.label().unwrap_or_default().to_owned()).collect();
    names.sort();
    names
}

/// The Tools panel, a toolbar made with New Toolbar and a strip torn off either of them each have a name of their own
/// for screen readers: the toolbar the one the user gave it, a strip its group's, after the group's first tool. The dock
/// names their panels the same.
#[test]
fn each_rail_has_its_own_name() {
    use crate::toolbar::strip_id;
    let mut h = settled();
    // The Tools panel has neither the Artboard tool nor the Slice tool.
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "slice", "toolbar": "Mine", "slot": 0, "place": "group"}));
    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": true}));
    run(&mut h, "window.floatTools", json!({"tool": "artboard", "floating": true, "toolbar": "Mine"}));
    h.frames(15);
    assert_eq!(rails_with(&h, "Selection Tool"), ["Tools"]);
    assert_eq!(rails_with(&h, "Add Anchor Point Tool"), ["Pen Tool Group"], "only the Pen strip shows the group's other tools");
    assert_eq!(rails_with(&h, "Slice Tool"), ["Artboard Tool Group"], "only the Artboard strip shows the group's other tool");
    assert_eq!(rails_with(&h, "Artboard Tool"), ["Artboard Tool Group", "Mine"], "the toolbar and its strip");

    let mine = Owner::Toolbar(h.app.ui.custom_toolbars.first().expect("the toolbar is made").id);
    let specs = Specs::of(&h.app, false);
    let panels = [Owner::Tools.panel(), mine.panel(), strip_id(&Owner::Tools, "pen"), strip_id(&mine, "artboard")];
    assert_eq!(panels.map(|panel| specs.label(&panel)), ["Tools", "Mine", "Pen Tool Group", "Artboard Tool Group"]);
}

/// A strip's name holds its first tool's name in the UI language, as the tool's button does, and differs from the
/// button's name.
#[test]
fn a_strip_is_named_in_the_ui_language() {
    use crate::i18n::{Lang, LangExt as _, set_current};
    let strip = Owner::Strip(Box::new(Owner::Tools), "pen".into());
    let name = |lang| {
        set_current(lang);
        strip.name(&|_| None).expect("the Pen tool has a name")
    };
    let german = name(Lang::from_code("de").expect("German is offered"));
    let button = tl!("Pen Tool").to_string();
    assert_ne!(button, "Pen Tool");
    assert!(german.contains(&button), "{german} names {button}");
    assert_ne!(german, button, "the strip and its tool button have different names");
    assert_eq!(name(Lang::EN), "Pen Tool Group");
}

/// A docked toolbar, which replays while nothing it shows changed, takes its new name when it is renamed. The version
/// the dock replays it by holds the name.
#[test]
fn a_renamed_docked_toolbar_is_read_by_its_new_name() {
    let mut h = settled();
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"}));
    run(&mut h, "window.toolbar.dock", json!({"name": "Mine"}));
    h.frames(15);
    assert_eq!(rails_with(&h, "Pen Tool"), ["Mine", "Tools"]);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(5)), 0, "the toolbar and the Tools panel replay");
    let mine = Owner::Toolbar(h.app.ui.custom_toolbars.first().expect("the toolbar is made").id);
    let version = |h: &Harness| crate::toolbar::rail_version(&h.app, &h.ctx, &mine).expect("a toolbar with no commands replays");
    let before = version(&h);
    run(&mut h, "window.toolbar.rename", json!({"name": "Mine", "to": "Pens"}));
    assert_ne!(version(&h), before, "the rail's version holds its name");
    h.frames(2);
    assert_eq!(rails_with(&h, "Pen Tool"), ["Pens", "Tools"]);
}

/// A toolbar that is gone has no name, and a strip whose key names no tool has the name of the toolbar it was torn off.
#[test]
fn a_rail_with_no_name_of_its_own_falls_back_to_its_toolbar() {
    let toolbar = |id: u32| (id == 1).then(|| "Mine".to_owned());
    assert_eq!(Owner::Toolbar(2).name(&toolbar), None);
    let strip = |owner| Owner::Strip(Box::new(owner), "noSuchTool".into());
    assert_eq!(strip(Owner::Tools).name(&toolbar).as_deref(), Some("Tools"));
    assert_eq!(strip(Owner::Toolbar(1)).name(&toolbar).as_deref(), Some("Mine"));
    assert_eq!(strip(Owner::Toolbar(2)).name(&toolbar), None);
}

/// The floating window of the Pen group's strip and the rects of the tool buttons drawn inside it in the last frame,
/// top to bottom and left to right.
fn pen_strip(h: &Harness) -> (Rect, Vec<Rect>) {
    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, "pen");
    let window = crate::panel_docking::layout_of(&h.app.ui).location(&strip).ok().and_then(|l| l.floating).expect("the Pen strip floats");
    let buttons = h.nodes.iter().filter_map(|(_, node)| {
        let b = node.bounds()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
        let tool = vectorcraft_tools::catalog::all_tools().any(|tool| node.label() == Some(tl!(tool.label)));
        (tool && node.role() == egui::accesskit::Role::Button && window.contains(rect.center())).then_some(rect)
    });
    let mut buttons: Vec<Rect> = buttons.collect();
    buttons.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    (window, buttons)
}

/// How many tools the Tools panel's Pen group has.
fn pen_tools(h: &Harness) -> usize {
    crate::toolbar::slots(&h.app).iter().find(|(_, tools)| tools.first() == Some(&"pen")).expect("the toolbar has a Pen group").1.len()
}

/// Whether `buttons` lie side by side in one row, left to right, without overlapping, inside `window`.
fn in_one_row(window: Rect, buttons: &[Rect]) -> bool {
    buttons.windows(2).all(|pair| (pair[0].top() - pair[1].top()).abs() < 0.5 && pair[0].right() <= pair[1].left())
        && buttons.iter().all(|b| window.contains_rect(*b))
}

/// Whether `buttons` lie one under another in one column, top to bottom, without overlapping, inside `window`.
fn in_one_column(window: Rect, buttons: &[Rect]) -> bool {
    buttons.windows(2).all(|pair| (pair[0].left() - pair[1].left()).abs() < 0.5 && pair[0].bottom() <= pair[1].top())
        && buttons.iter().all(|b| window.contains_rect(*b))
}

/// The floating window of the toolbar called Mine at `steps` columns, and the rects and ids of its buttons `names`.
fn mine_at(h: &mut Harness, steps: u16, names: &[&str]) -> (Rect, Vec<Rect>, Vec<egui::accesskit::NodeId>) {
    let panel = crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&h.app.ui, "Mine").expect("the toolbar is made").id);
    let ctx = h.app.ui_ctx.clone();
    let widen = Action::set_column_steps(panel.clone(), steps);
    crate::panel_docking::apply(&mut h.app, ctx.as_ref(), vec![widen]).expect("the toolbar takes the columns");
    h.frames(15);
    let window = crate::panel_docking::layout_of(&h.app.ui).location(&panel).ok().and_then(|l| l.floating).expect("the toolbar floats");
    let button = |name: &str| {
        let shown = h.nodes.iter().find_map(|(id, node)| {
            let b = node.bounds()?;
            let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
            (node.label() == Some(name) && node.role() == egui::accesskit::Role::Button && window.contains(rect.center())).then_some((rect, *id))
        });
        shown.unwrap_or_else(|| panic!("{name} shows in {window:?}"))
    };
    let (rects, ids) = names.iter().map(|name| button(name)).unzip();
    (window, rects, ids)
}

/// A toolbar made with New Toolbar that holds icon buttons widens until its tools, the Edit Toolbar button, its command
/// buttons and the + button are one row, with tools and without; narrow, the command buttons and the + button stand
/// under the rail's own. The buttons are the same size and keep their ids, and with them the keyboard focus, at every
/// width. A command button that shows a label keeps a line of its own.
#[test]
fn a_toolbar_of_commands_widens_to_one_row() {
    let mut h = settled();
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    for command in ["object.group", "object.ungroup"] {
        run(&mut h, "toolbar.addCommand", json!({"command": command, "toolbar": "Mine"}));
    }
    let commands = ["Edit Toolbar", "Group", "Ungroup", "Add Tool…"];
    let (window, row, wide) = mine_at(&mut h, 4, &commands);
    assert!(in_one_row(window, &row), "commands alone are one row: {window:?} {row:?}");
    let sizes: Vec<_> = row.iter().map(|button| button.size()).collect();
    assert_eq!(sizes, vec![row[0].size(); commands.len()], "the buttons are the same size");
    let (window, square, two) = mine_at(&mut h, 2, &commands);
    assert!(in_one_row(window, &square[1..3]), "in two columns the commands share a line: {window:?} {square:?}");
    assert!(square[3].top() >= square[2].bottom(), "and the + button follows them on the next: {square:?}");
    let (window, column, narrow) = mine_at(&mut h, 1, &commands);
    assert!(in_one_column(window, &column), "narrow, they are one column: {window:?} {column:?}");
    assert!(wide == two && two == narrow, "the buttons keep their ids at every width: {wide:?} {two:?} {narrow:?}");

    run(&mut h, "toolbar.addTool", json!({"tool": "zoom", "toolbar": "Mine"}));
    let all = ["Zoom Tool", "Edit Toolbar", "Group", "Ungroup", "Add Tool…"];
    let (window, row, _) = mine_at(&mut h, 5, &all);
    assert!(in_one_row(window, &row), "the commands follow the tool in one row: {window:?} {row:?}");

    run(&mut h, "toolbar.renameCommand", json!({"command": "object.group", "toolbar": "Mine", "label": "Group"}));
    let (_, labeled, _) = mine_at(&mut h, 5, &all);
    assert!(labeled[2].top() >= labeled[1].bottom(), "a button with a label stands under the tools: {labeled:?}");
    assert!((labeled[3].top() - labeled[4].top()).abs() < 0.5, "the + button shares the line of the icon before it: {labeled:?}");
}

/// With User Interface › Torn-Off Tool Groups in a Row on, a group torn off the Tools panel opens as one row of its
/// tools in a window wider than it is tall; off, as one column. A strip already open keeps its layout when the
/// preference changes, and the next tear-off follows the preference.
#[test]
fn a_torn_off_group_opens_in_a_row_under_the_preference() {
    let mut h = settled();
    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": true}));
    h.frames(15);
    let (window, column) = pen_strip(&h);
    assert_eq!(column.len(), pen_tools(&h), "the Pen strip shows its group's tools: {column:?}");
    assert!(in_one_column(window, &column), "off, the strip is a column: {window:?} {column:?}");
    let last = column[column.len() - 1];
    assert!(window.bottom() - last.bottom() < last.height(), "the window ends under the last tool, with no empty room: {window:?} {last:?}");

    pref(&mut h, "toolStripsInRow", json!(true));
    h.frames(15);
    let (window, kept) = pen_strip(&h);
    assert_eq!(kept.len(), column.len(), "the open strip keeps its tools");
    assert!(in_one_column(window, &kept), "the open strip keeps its column: {kept:?}");

    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": false}));
    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": true}));
    h.frames(15);
    let (window, row) = pen_strip(&h);
    assert_eq!(row.len(), column.len(), "the row shows every tool of the group");
    assert!(in_one_row(window, &row), "on, the strip is a row: {window:?} {row:?}");
    assert!(window.width() > window.height(), "the window fits the row: {window:?}");

    // Off again, the row stays, also when it hides and shows with the Tools panel; a new tear-off is a column.
    pref(&mut h, "toolStripsInRow", json!(false));
    for shown in [false, true] {
        crate::toolbar::set_shown(&mut h.app, shown);
        h.frames(15);
    }
    let (window, kept) = pen_strip(&h);
    assert_eq!(kept.len(), row.len(), "the row keeps its tools");
    assert!(in_one_row(window, &kept), "the open strip keeps its row: {window:?} {kept:?}");
    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": false}));
    run(&mut h, "window.floatTools", json!({"tool": "pen", "floating": true}));
    h.frames(15);
    let (window, column) = pen_strip(&h);
    assert_eq!(column.len(), row.len(), "the column shows every tool of the group");
    assert!(in_one_column(window, &column), "off again, a new strip is a column: {window:?} {column:?}");
}

/// A group dragged off its flyout by the tear-off bar follows the preference too, and the strip follows the held press.
#[test]
fn a_group_dragged_off_its_flyout_opens_in_a_row_under_the_preference() {
    let mut h = settled();
    pref(&mut h, "toolStripsInRow", json!(true));
    h.frames(2);
    let pen = h.named("Pen Tool", egui::accesskit::Role::Button).expect("the Tools panel shows the Pen tool").center();
    h.frame(vec![Event::PointerMoved(pen), button(pen, true)]);
    h.frames(20);
    h.frame(vec![button(pen, false)]);
    h.frames(2);
    let bar = h.named("Tear Off Group", egui::accesskit::Role::Button).expect("the held press opens the flyout").center();
    let drop = h.canvas().center();
    h.drag(bar, drop);
    h.frames(15);
    let (window, row) = pen_strip(&h);
    assert_eq!(row.len(), pen_tools(&h), "the strip shows its group's tools: {row:?}");
    assert!(in_one_row(window, &row), "the strip is a row: {window:?} {row:?}");
    assert!(window.distance_to_pos(drop) < row[0].height(), "the strip follows the press to {drop:?}: {window:?}");
}

/// Every drawing of one frame gives the held press to the window of a group just dragged off, and a later frame does not.
#[test]
fn each_drawing_of_a_frame_hands_the_held_press_over() {
    let handed = ("strip".to_owned(), vec2(3.0, 4.0));
    let mut runtime = Runtime { hand_over: Some(handed.clone()), ..Runtime::default() };
    let taken = [7, 7, 7, 8].map(|frame| take_hand_over(&mut runtime, frame));
    assert_eq!(taken, [Some(handed.clone()), Some(handed.clone()), Some(handed), None]);
}

/// Tools grouped on a toolbar made with New Toolbar share a button there, and holding it opens the group's flyout, where a
/// click picks the tool behind.
#[test]
fn a_group_on_a_new_toolbar_opens_its_flyout() {
    use egui::accesskit::Role;
    let mut h = settled();
    run(&mut h, "window.toolbar.new", json!({"name": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "ellipse", "toolbar": "Mine"}));
    run(&mut h, "toolbar.addTool", json!({"tool": "slice", "toolbar": "Mine", "slot": 0, "place": "group"}));
    assert_eq!(crate::custom_toolbars::find(&h.app.ui, "Mine").expect("the toolbar is made").slots, [["ellipse", "slice"]]);
    let (_, buttons, _) = mine_at(&mut h, 1, &["Ellipse Tool"]);
    let group = buttons[0].center();
    h.frame(vec![Event::PointerMoved(group), button(group, true)]);
    h.frames(20);
    h.frame(vec![button(group, false)]);
    h.frames(2);
    assert!(h.named("Tear Off Group", Role::Button).is_some(), "the held press opens the flyout");
    let slice = [Role::MenuItemRadio, Role::MenuItemCheckBox, Role::MenuItem].into_iter().find_map(|role| h.named("Slice Tool", role));
    let slice = slice.expect("the flyout lists the tool behind").center();
    h.frame(vec![Event::PointerMoved(slice), button(slice, true)]);
    h.frame(vec![button(slice, false)]);
    h.frames(2);
    assert_eq!(h.app.session.tool_id(), "slice", "a click in the flyout picks the tool");
}

/// After each of a long series of changes in a mixed order, the replayed rail is what a fresh run shows, in every frame:
/// with the replay audit on, a frame that would replay the rail runs it too and compares the two.
#[test]
fn a_replayed_rail_shows_what_a_fresh_run_shows_after_mixed_changes() {
    let mut h = settled();
    // A fixed sequence, so that a failure repeats (a linear congruential generator).
    let mut seed = 0x2545_f491_u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    two_fills(&mut h);
    h.frames(12);
    audit_replays(&h.ctx, true);
    for step in 0..80 {
        for _ in 0..=pick(2) {
            let on = pick(2) == 1;
            let change = pick(17);
            match change {
                0 | 1 => h.app.select_tool(["pencil", "star", "rectangle", "pen", "zoom", "selection", "eyedropper"][pick(7)]),
                2 => run(&mut h, "paint.setFill", json!({"color": (["#20c040", "#c02080", "#3050f0"][pick(3)])})),
                3 => run(&mut h, "paint.setStroke", json!({"color": (["#204060", "#a0c020", "#f03050"][pick(3)])})),
                4 => run(&mut h, "paint.toggleActive", json!({})),
                5 => run(&mut h, if on { "select.all" } else { "select.none" }, json!({})),
                6 => run(&mut h, "view.drawMode", json!({"mode": (["normal", "behind"][pick(2)])})),
                7 => run(&mut h, "toolbar.show", json!({"control": (["fillStroke", "coloring", "drawMode", "screenMode"][pick(4)]), "on": on})),
                8 => run(&mut h, "window.toolbarCompact", json!({"on": on})),
                9 => pref(&mut h, "toolGroupLabels", json!(on)),
                10 => run(&mut h, "window.toolbarColumns", json!({"double": on})),
                11 => run(&mut h, "window.toolbarAdvanced", json!({"advanced": on})),
                12 => pref(&mut h, "interfaceLanguage", json!(["de", "en", "fr"][pick(3)])),
                13 => h.app.session.last_solid = vectorcraft_color::Color::rgb(pick(10) as f32 / 10.0, 0.6, 0.9),
                14 => pref(&mut h, "uiToolIcons", json!(["current", "classic"][pick(2)])),
                15 => pref(&mut h, "toolIconSize", json!(["regular", "large", "extraLarge"][pick(3)])),
                _ => h.app.ui.tools_last_used.set(slot_id("pen"), ["pen", "addAnchor", "deleteAnchor"][pick(3)].into()),
            }
        }
        let over = h.canvas().center() + vec2(pick(200) as f32, pick(100) as f32);
        h.frame(vec![Event::PointerMoved(over)]);
        h.frames(4);
        if step == 79 {
            h.frames(12);
        }
    }
    // The last frames replay but for the audit, which runs the rail once in each.
    assert!(rail_runs_in(&mut h, |h| h.frames(3)) >= 3, "the audit ran the rail");
    audit_replays(&h.ctx, false);
    assert_eq!(rail_runs_in(&mut h, |h| h.frames(3)), 0, "without the audit the rail replays");
}
