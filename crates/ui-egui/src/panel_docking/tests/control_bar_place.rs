//! The place of the Control bar when it changes while the window draws: from the bar's own panel menu, by a workspace
//! picked in the app bar and by a drag of the bar's grip.

use super::*;

/// A window that shows the Control bar at `edge`.
fn window_with_bar(edge: &str) -> Harness {
    let mut h = Harness::new();
    h.app.ui.control_bar = true;
    h.app.run("window.control.dock", json!({ "edge": edge })).unwrap();
    settle(&mut h);
    assert_eq!(place(&h), edge);
    h
}

/// Draws frames until a menu has opened or faded out.
fn settle(h: &mut Harness) {
    h.frames(3);
    h.time += 1.0;
    h.frames(2);
}

fn place(h: &Harness) -> &'static str {
    crate::chrome::control_bar_placement(&h.app.ui)
}

/// The centers of the nodes named `label` in the last frame.
fn centers(h: &Harness, label: &str) -> Vec<Pos2> {
    let named = h.nodes.iter().filter(|(_, node)| node.label() == Some(label));
    named.filter_map(|(_, node)| node.bounds()).map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).collect()
}

fn center(h: &Harness, label: &str) -> Pos2 {
    *centers(h, label).first().unwrap_or_else(|| panic!("{label} shows"))
}

/// The grip at the start of the Control bar.
fn grip(h: &Harness) -> Pos2 {
    center(h, "Move bar")
}

/// Clicks `row` in the bar's panel menu. Panels have a button of the same name; the bar's is level with its grip.
fn pick(h: &mut Harness, row: &str) {
    let level = grip(h).y;
    let menus = centers(h, "Panel menu");
    let menu = menus.into_iter().min_by(|a, b| (a.y - level).abs().total_cmp(&(b.y - level).abs())).expect("the bar has its panel menu");
    h.click(menu);
    settle(h);
    let row = center(h, row);
    h.click(row);
    settle(h);
}

/// Dock to Bottom and Dock to Top in the bar's panel menu move the bar to that edge, from the other edge and from a
/// floating bar, and it stays there.
#[test]
fn the_panel_menu_docks_the_control_bar() {
    for (from, row, to) in [
        ("top", "Dock to Bottom", "bottom"),
        ("bottom", "Dock to Top", "top"),
        ("float", "Dock to Bottom", "bottom"),
        ("float", "Dock to Top", "top"),
    ] {
        let mut h = window_with_bar(from);
        pick(&mut h, row);
        assert_eq!(place(&h), to, "{row} from {from}");
        let (grip, canvas) = (grip(&h), h.canvas());
        let at_edge = if to == "bottom" { grip.y > canvas.bottom() } else { grip.y < canvas.top() };
        assert!(at_edge, "{row} from {from}: the bar is drawn at {grip:?}, outside the canvas {canvas:?}");
    }
}

/// A workspace picked in the app bar puts the Control bar where the workspace has it: the built-in ones dock it at the
/// top.
#[test]
fn a_workspace_picked_in_the_app_bar_places_the_control_bar() {
    for from in ["bottom", "float"] {
        let mut h = window_with_bar(from);
        let switcher = center(&h, "Choose a workspace");
        h.click(switcher);
        settle(&mut h);
        let options = h.nodes.iter().filter(|(_, node)| node.role() == egui::accesskit::Role::ListBoxOption && node.label() == Some("Layout"));
        let row = options.filter_map(|(_, node)| node.bounds()).next().expect("the switcher lists Layout");
        h.click(pos2(((row.x0 + row.x1) / 2.0) as f32, ((row.y0 + row.y1) / 2.0) as f32));
        settle(&mut h);
        assert_eq!(place(&h), "top", "from {from}");
    }
}

/// A drag of the grip into the window floats the bar where it is let go, and a second drag moves it.
#[test]
fn a_drag_of_its_grip_moves_the_control_bar() {
    let mut h = window_with_bar("top");
    let to = h.canvas().center();
    let from = grip(&h);
    h.drag(from, to);
    settle(&mut h);
    assert_eq!(place(&h), "float");
    let first = h.app.ui.control_bar_float_pos.expect("the bar has a floating position");
    let from = grip(&h);
    h.drag(from, from + vec2(0.0, 60.0));
    settle(&mut h);
    assert_eq!(place(&h), "float");
    let second = h.app.ui.control_bar_float_pos.expect("the bar has a floating position");
    assert!(second[1] > first[1], "the bar moved down: {first:?} to {second:?}");
}
