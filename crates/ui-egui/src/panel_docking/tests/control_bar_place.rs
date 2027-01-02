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

/// The bounds of the node with `role` named `name` in the last frame.
fn bounds(h: &Harness, role: egui::accesskit::Role, name: &str) -> Rect {
    let node = h.nodes.iter().find(|(_, node)| node.role() == role && node.label() == Some(name));
    let b = node.and_then(|(_, node)| node.bounds()).unwrap_or_else(|| panic!("{name} shows"));
    Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
}

fn bar(h: &Harness) -> Rect {
    bounds(h, egui::accesskit::Role::Toolbar, "Control")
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

/// The first time the Control bar floats, its corner is at 60, 80 of the window, so the document tabs stay in reach. It
/// floats there again after it was docked in between, and has no position of its own until it is moved.
#[test]
fn the_control_bar_first_floats_below_the_document_tabs() {
    let mut h = window_with_bar("float");
    let (first, tabs) = (bar(&h), bounds(&h, egui::accesskit::Role::TabList, "Documents"));
    // The bar's frame may keep a few points around its row of controls.
    assert!((first.min - pos2(60.0, 80.0)).abs().max_elem() < 12.0, "the bar is at {first:?}");
    assert!(first.top() >= tabs.bottom(), "the bar at {first:?} leaves the tabs at {tabs:?} free");
    for edge in ["bottom", "float"] {
        h.app.run("window.control.dock", json!({ "edge": edge })).unwrap();
        settle(&mut h);
        assert_eq!(h.app.ui.control_bar_float_pos, None, "{edge}");
    }
    assert_eq!(bar(&h), first, "it floats where it floated first");
}

/// A bar that was never moved keeps its place in the window when the window's body starts elsewhere: at the top of the
/// window under the bars that Tab shows in Full Screen Mode, or that the top edge shows after Tab in Full Screen Mode with
/// Menu Bar, and past the strip for the hidden panels at the left edge of an interface that runs from right to left.
#[test]
fn the_control_bar_first_floats_at_one_place_wherever_the_body_starts() {
    let body_start = |h: &Harness| h.app.dock_rt.shell.as_ref().expect("the shell shows its body").regions().body.min;
    let top_edge = ChromeToggle::Reveal(Some(RevealEdge::Top));
    for (direction, mode, toggles) in
        [("ltr", 2, vec![ChromeToggle::Panels]), ("ltr", 1, vec![ChromeToggle::Panels, top_edge]), ("rtl", 0, vec![ChromeToggle::PanelsKeepTools])]
    {
        let mut h = window_with_bar("float");
        h.app.session.prefs.ui_direction = direction.to_owned();
        settle(&mut h);
        let (first, start) = (bar(&h).min, body_start(&h));
        h.app.run("view.screenMode", json!({ "mode": mode })).unwrap();
        h.frames(3);
        for toggle in toggles {
            request_chrome_toggle(&h.ctx, ViewportId::ROOT, toggle);
        }
        settle(&mut h);
        assert_ne!(body_start(&h), start, "{direction}, mode {mode}: the body starts elsewhere");
        assert_eq!(bar(&h).min, first, "{direction}, mode {mode}");
    }
}

/// A floating Control bar that was never moved asks for a redraw on the frame that reports a system exit from full screen.
#[test]
fn a_system_exit_from_full_screen_redraws_the_floating_control_bar() {
    let mut h = window_with_bar("float");
    h.app.run("view.screenMode", json!({ "mode": 2 })).unwrap();
    let mut input = egui::RawInput { screen_rect: Some(h.screen), ..Default::default() };
    input.viewports.entry(ViewportId::ROOT).or_default().fullscreen = Some(true);
    h.run(input.clone());
    assert_eq!(h.app.ui.screen_mode, 2);
    assert_eq!(h.app.ui.control_bar_float_pos, None);

    h.ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
    input.viewports.entry(ViewportId::ROOT).or_default().fullscreen = Some(false);
    h.run(input.clone());
    assert_eq!(h.app.ui.screen_mode, 0);

    // An empty pass reads the exit frame's repaint causes without drawing the app again.
    let mut causes = Vec::new();
    h.ctx.run_ui(input, |ui| causes = ui.ctx().repaint_causes()).drop_without_applying_deltas();
    assert!(
        causes.iter().any(|cause| std::path::Path::new(cause.file).ends_with("control_bar.rs")),
        "the floating Control bar asks for a redraw on exit: {causes:?}"
    );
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
