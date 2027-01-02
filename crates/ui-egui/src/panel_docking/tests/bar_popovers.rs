//! The Control bar's popovers while the bar shows and hides the controls that open them: one left open closes with its
//! control, and one whose control stays in view stays open.

use egui::accesskit::Role;

use super::*;

/// A control of the bar: its name, its role, its group in the bar's panel menu and whether its popover is open.
type Opener = (&'static str, Role, &'static str, fn(&Harness) -> bool);

const FILL: Opener = ("Fill", Role::ColorWell, "fillStroke", |h| h.app.ui.paint_popover.is_some());
const STROKE_CHIP: Opener = ("Stroke", Role::ColorWell, "fillStroke", |h| h.app.ui.paint_popover.is_some());
const STROKE: Opener = ("Stroke:", Role::Link, "fillStroke", |h| h.app.ui.bar_popovers.stroke);
const OPACITY: Opener = ("Opacity:", Role::Link, "opacity", |h| h.app.ui.bar_popovers.transparency);
const GLOBAL_EDIT: Opener = ("Global Edit Options", Role::Button, "graphicStyle", |h| h.app.ui.bar_popovers.global_edit);
const TRANSFORM: Opener = ("Transform", Role::Link, "transform", |h| h.app.ui.transform_panel.popover);

/// A window that shows the bar and is wide enough for every control of it, without the Properties panel, which has some
/// of the same ones, and with two rectangles, the second one selected.
fn wide_window() -> Harness {
    let mut h = Harness::new();
    h.app.ui.control_bar = true;
    h.screen = Rect::from_min_size(Pos2::ZERO, vec2(2600.0, 1000.0));
    h.app.run("window.panel.close", json!({"panel": "properties"})).unwrap();
    for x in [20, 200] {
        h.app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 80, "height": 80})).unwrap();
    }
    h.app.select_tool("selection");
    h.frames(3);
    h
}

/// Where the control of `role` named `label` is in the last frame. The Tools panel has a Fill chip below the bar's.
fn control(h: &Harness, label: &str, role: Role) -> Option<Pos2> {
    let named = h.nodes.iter().filter(|(_, node)| node.role() == role && node.label() == Some(label));
    let bounds = named.filter_map(|(_, node)| node.bounds()).min_by(|a, b| a.y0.total_cmp(&b.y0))?;
    Some(pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32))
}

/// Draws frames until a closed popover has faded out.
fn settle(h: &mut Harness) {
    h.frames(3);
    h.time += 1.0;
    h.frames(2);
}

fn open(h: &mut Harness, (label, role, _, is_open): Opener) {
    let at = control(h, label, role).unwrap_or_else(|| panic!("the bar shows {label}"));
    h.click(at);
    settle(h);
    assert!(is_open(h), "a click on {label} opens its popover, and it stays open");
}

/// A popover left open closes when the bar is hidden and when its group is turned off in the bar's panel menu, and it
/// does not open by itself when the control shows again.
#[test]
fn a_bar_popover_stays_closed_after_its_control_was_hidden() {
    for opener in [FILL, STROKE_CHIP, STROKE, OPACITY, GLOBAL_EDIT, TRANSFORM] {
        let (label, _, group, is_open) = opener;
        for (command, params) in [("window.control", json!({})), ("window.control.options", json!({"group": group}))] {
            let mut h = wide_window();
            open(&mut h, opener);
            h.app.run(command, params.clone()).unwrap();
            settle(&mut h);
            assert!(!is_open(&h), "{label}: {command} hides the control and closes its popover");
            h.app.run(command, params).unwrap();
            settle(&mut h);
            assert!(!is_open(&h), "{label}: the popover does not open with the control after {command}");
            open(&mut h, opener);
        }
    }
}

/// With the Selection tool, Transform and the Global Edit Options need a selection: clearing it closes their popovers,
/// and a new selection does not open them.
#[test]
fn a_bar_popover_closes_when_the_selection_takes_its_control_away() {
    for opener in [GLOBAL_EDIT, TRANSFORM] {
        let (label, role, _, is_open) = opener;
        let mut h = wide_window();
        let selected: Vec<u64> = h.app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        open(&mut h, opener);
        h.app.run("select.set", json!({"ids": []})).unwrap();
        settle(&mut h);
        assert!(control(&h, label, role).is_none() && !is_open(&h), "{label} leaves the bar and its popover closes");
        h.app.run("select.set", json!({"ids": selected})).unwrap();
        settle(&mut h);
        assert!(control(&h, label, role).is_some() && !is_open(&h), "{label} shows again without its popover");
    }
}

/// The arrow in the Opacity field opens the field's slider and closes the Transparency popover of its link, and a click
/// on the link closes the slider and opens the popover.
#[test]
fn the_opacity_slider_and_the_transparency_popover_are_not_open_together() {
    let (label, _, _, popover_open) = OPACITY;
    let shown = |h: &Harness| (control(h, label, Role::Slider).is_some(), popover_open(h));
    let mut h = wide_window();
    assert_eq!(shown(&h), (false, false), "both start closed");
    open(&mut h, OPACITY);
    assert_eq!(shown(&h), (false, true));

    let fields = h.nodes.iter().filter(|(_, node)| node.role() == Role::SpinButton && node.label() == Some(label));
    let field = fields.filter_map(|(_, node)| node.bounds()).min_by(|a, b| a.y0.total_cmp(&b.y0)).expect("the bar shows the field");
    let buttons = h.nodes.iter().filter(|(_, node)| node.role() == Role::Button).filter_map(|(_, node)| node.bounds());
    let (x, y) = buttons
        .map(|b| ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
        .find(|(x, y)| (field.x0..field.x1).contains(x) && (field.y0..field.y1).contains(y))
        .expect("the field shows its arrow");
    h.click(pos2(x as f32, y as f32));
    settle(&mut h);
    assert_eq!(shown(&h), (true, false), "the slider closes the popover");

    let link = control(&h, label, Role::Link).expect("the bar shows the link");
    h.click(link);
    settle(&mut h);
    assert_eq!(shown(&h), (false, true), "the link closes the slider");
}

/// A window made too narrow for Global Edit Options leaves the control out of the bar and closes its popover.
#[test]
fn a_bar_popover_closes_when_the_bar_is_too_narrow_for_its_control() {
    let (label, role, _, is_open) = GLOBAL_EDIT;
    let mut h = wide_window();
    open(&mut h, GLOBAL_EDIT);
    let wide = h.screen;
    h.screen = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 1000.0));
    settle(&mut h);
    assert!(control(&h, label, role).is_none() && !is_open(&h), "the narrow bar leaves the control out and closes its popover");
    h.screen = wide;
    settle(&mut h);
    assert!(control(&h, label, role).is_some() && !is_open(&h), "the wide bar shows it again without its popover");
}

/// The Artboard tool shows the artboard's controls in place of the object's, whose popovers close with them.
#[test]
fn a_bar_popover_closes_when_the_tool_takes_its_control_away() {
    for opener in [FILL, STROKE_CHIP, STROKE, OPACITY] {
        let (label, _, _, is_open) = opener;
        let mut h = wide_window();
        open(&mut h, opener);
        h.app.select_tool("artboard");
        settle(&mut h);
        assert!(!is_open(&h), "{label}: the Artboard tool closes the popover");
        h.app.select_tool("selection");
        settle(&mut h);
        assert!(!is_open(&h), "{label}: the popover does not open with the Selection tool");
    }
}

/// A bar that leaves the window's edge to float closes its open popover, and docking it does not open the popover again.
#[test]
fn a_bar_popover_closes_when_the_bar_starts_to_float() {
    for opener in [FILL, STROKE, OPACITY, GLOBAL_EDIT, TRANSFORM] {
        let (label, _, _, is_open) = opener;
        let mut h = wide_window();
        open(&mut h, opener);
        for edge in ["float", "top"] {
            h.app.run("window.control.dock", json!({"edge": edge})).unwrap();
            settle(&mut h);
            assert!(!is_open(&h), "{label}: closed after a move to {edge}");
        }
    }
}

/// A pass that only measures the bar leaves an open popover alone, and one without the bar closes it. The Stroke link's
/// group is off, so only the end of the pass can change the link's state.
#[test]
fn measuring_the_bar_closes_no_popover() {
    let mut h = wide_window();
    h.app.run("window.control.options", json!({"group": "fillStroke", "visible": false})).unwrap();
    h.app.ui.bar_popovers.stroke = true;
    let input = || egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2600.0, 1000.0))), ..Default::default() };
    crate::testing::part_frame(&mut h.app, &h.ctx, input(), |app, ui| {
        crate::chrome::control_bar(app, &mut ui.new_child(egui::UiBuilder::new().sizing_pass().invisible()));
        crate::chrome::close_hidden_bar_popovers(app);
    });
    assert!(h.app.ui.bar_popovers.stroke, "the measuring pass keeps the popover");
    crate::testing::part_frame(&mut h.app, &h.ctx, input(), |app, _| crate::chrome::close_hidden_bar_popovers(app));
    assert!(!h.app.ui.bar_popovers.stroke, "a pass without the bar closes it");
}

/// With nothing selected the bar's slot can replay the last pass instead of running. Its popovers stay open there while
/// the pointer is elsewhere, on a docked bar and on a floating one.
#[test]
fn a_bar_popover_stays_open_while_its_control_shows() {
    for edge in ["top", "float"] {
        for opener in [FILL, STROKE] {
            let (label, _, _, is_open) = opener;
            let mut h = wide_window();
            h.app.run("select.set", json!({"ids": []})).unwrap();
            h.app.run("window.control.dock", json!({"edge": edge})).unwrap();
            settle(&mut h);
            assert!(crate::chrome::control_version(&h.app, &h.ctx).is_some(), "{label}: the bar can replay");
            open(&mut h, opener);
            let away = h.canvas().right_bottom() - vec2(20.0, 20.0);
            h.frame(vec![Event::PointerMoved(away)]);
            h.frames(10);
            assert!(is_open(&h), "{label}: still open on the bar at {edge}");
        }
    }
}
