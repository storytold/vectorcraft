//! The gradient stop popover opened from a popover: the Fill and Stroke chips' popovers and an Appearance row's
//! Gradient popover stay open under it, and the Color Picker it opens recolors the stop.

use craft::color_ui::ui::ColorPickerDialog;
use craft::ui::dialog::StackDialog;
use egui::accesskit::Role;
use vectorcraft_color::Paint;

use super::*;

/// The bounds of the node of `role` named `label` that sits highest on the screen in the last frame.
fn node_rect(h: &Harness, label: &str, role: Role) -> Option<Rect> {
    h.nodes
        .iter()
        .filter(|(_, node)| node.role() == role && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
        .min_by(|a, b| a.min.y.total_cmp(&b.min.y))
}

/// A selected rectangle whose fill and stroke are two-stop linear gradients.
fn gradient_rectangle() -> Harness {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 120, "height": 100})).unwrap();
    let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]});
    h.app.run("paint.setFill", json!({"keepModel": true, "gradient": gradient})).unwrap();
    h.app.run("paint.setStroke", json!({"keepModel": true, "gradient": gradient})).unwrap();
    h.app.select_tool("selection");
    h
}

fn stop_popover_open(h: &Harness) -> bool {
    let popover = craft::ui::dialog::dialog_id(crate::dialogs::gradient_stop::KIND);
    h.app.dialogs().is_some_and(|d| d.with(|host| host.stack().contains(popover)))
}

/// Selects the first stop of the Gradient view on screen and clicks its row's Color chip, which opens the stop popover.
fn open_stop_popover(h: &mut Harness) {
    let first_stop = node_rect(h, "Color stop 1 of 2", Role::GraphicsObject).expect("the first stop is drawn");
    h.click(first_stop.center());
    h.frames(2);
    let edit = node_rect(h, "Edit the stop", Role::ColorWell).expect("the stop row's Color chip is drawn");
    h.click(edit.center());
    assert!(stop_popover_open(h), "the stop row's Color chip opens the stop popover");
}

/// The Fill and Stroke chips of the Control bar and of the Properties panel open a popover on the gradient; the stop
/// popover opened from it is no modal window, and both stay open.
#[test]
fn every_paint_popover_stays_open_under_the_stop_popover() {
    for (chip, control_bar) in [("Fill", true), ("Stroke", true), ("Fill", false), ("Stroke", false)] {
        let host = if control_bar { "Control bar" } else { "Properties" };
        let mut h = gradient_rectangle();
        h.app.ui.control_bar = control_bar;
        if !control_bar {
            h.app.run("window.panel", json!({"panel": "properties"})).unwrap();
        }
        h.frames(3);
        let well = node_rect(&h, chip, Role::ColorWell).unwrap_or_else(|| panic!("{host}: the {chip} chip is drawn"));
        h.click(well.center());
        h.frames(2);
        let opened = h.app.ui.paint_popover;
        assert!(opened.is_some(), "{host}: the {chip} chip opens its popover");
        open_stop_popover(&mut h);
        h.frames(4);
        assert!(stop_popover_open(&h), "{host} {chip}: the stop popover stays open");
        assert_eq!(h.app.ui.paint_popover, opened, "{host} {chip}: the same paint popover stays open under it");
        assert!(!modal_window_up(&h.app), "{host} {chip}: the stop popover is no modal window");
    }
}

/// The stop colors of the selected object's fill and stroke gradients, as hex.
fn stop_colors(h: &Harness) -> [Vec<String>; 2] {
    let (fill, stroke) = crate::panels::current_paints(&h.app);
    [fill, stroke].map(|paint| match paint {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect(),
        other => panic!("the paint is no gradient: {other:?}"),
    })
}

/// Appearance › Fill: opens the Gradient panel as the row's popover. The stop popover opened from it leaves it open,
/// and the stop popover's Color Picker... opens the Color Picker on the stop, which stays open and recolors the stop.
#[test]
fn the_stop_color_picker_opened_from_the_appearance_gradient_popover_recolors_the_stop() {
    let mut h = gradient_rectangle();
    h.frames(2);
    h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
    h.frames(2);
    let link = node_rect(&h, "Fill:", Role::Link).expect("the Fill row's link is drawn");
    h.click(link.center());
    h.frames(3);
    let opened = h.app.ui.appearance_panel.popup_row;
    assert!(opened.is_some(), "the Fill link opens the Gradient popover");
    assert_eq!(h.app.ui.transient_panel.as_deref(), Some("gradient"), "the Fill row's popover shows the Gradient panel");
    open_stop_popover(&mut h);
    h.frames(2);
    assert_eq!(h.app.ui.appearance_panel.popup_row, opened, "the Fill row's popover stays open under the stop popover");
    assert_eq!(h.app.ui.transient_panel.as_deref(), Some("gradient"), "the popover still shows the Gradient panel");
    let picker = node_rect(&h, "Color Picker...", Role::Button).expect("the stop popover's Color Picker... button");
    h.click(picker.center());
    h.frames(4);
    let picker = |h: &Harness| h.app.dialogs().and_then(|d| d.with(|host| host.get::<ColorPickerDialog>().map(StackDialog::id)));
    let id = picker(&h).unwrap_or_else(|| panic!("the Color Picker opens on the stop: {}", h.app.ui.status));
    let white_to_black = vec!["#ffffff".to_string(), "#000000".to_string()];
    assert_eq!(stop_colors(&h), [white_to_black.clone(), white_to_black.clone()]);
    let ctx = h.ctx.clone();
    h.app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "color", json!("#ff0000"))).unwrap();
    h.frames(2);
    assert!(picker(&h).is_some(), "the Color Picker stays open: {}", h.app.ui.status);
    h.app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    h.frames(3);
    assert!(picker(&h).is_none(), "OK closes the Color Picker");
    let red_to_black = vec!["#ff0000".to_string(), "#000000".to_string()];
    assert_eq!(stop_colors(&h), [red_to_black, white_to_black], "OK recolors the fill's first stop only: {}", h.app.ui.status);
}
