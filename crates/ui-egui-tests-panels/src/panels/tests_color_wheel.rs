//! The Color Wheel panel drawn headless through the framework's `Fixture`: what a wheel edit stores,
//! the remembered hue, the color model of a pick, the OKLCH and HSL rows and the saved settings.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::vec2;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::color_wheel::show;
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/panels/tests_color_wheel.rs");

/// An app with a selected rectangle filled with `fill`.
fn app(fill: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": fill})).unwrap();
    app
}

/// A hue given to a gray is remembered only until the document's next undo step: after the paint
/// changes and the same gray comes back while the rows are hidden, the rows show the gray's own hue.
#[test]
fn a_remembered_hue_is_dropped_after_the_paint_changes_while_the_rows_are_hidden() {
    for (rows, hue) in [("hsl", "HSL Hue"), ("oklch", "Hue")] {
        let mut a = app("#808080");
        a.run("ui.colorWheel", json!({"sliders": rows})).unwrap();
        let mut p = Panel::new(a);
        p.set(hue, 240.0);
        assert_eq!(p.number(hue), Some(240.0), "{rows}: the gray keeps the hue it was given");
        p.run("ui.colorWheel", json!({"sliders": "none"}));
        p.run("paint.setFill", json!({"color": "#ff0000"}));
        p.run("paint.setFill", json!({"color": "#808080"}));
        p.run("ui.colorWheel", json!({"sliders": rows}));
        assert_ne!(p.number(hue), Some(240.0), "{rows}: the remembered hue is dropped");
    }
}

/// On an object with no fill, a click on the wheel's hue ring fills it with the color under the pointer, and the box's
/// hue strip with the hue it is set to, each as one undo step (#15511).
#[test]
fn a_hue_picked_with_no_fill_is_that_color_and_not_black() {
    let unfilled = |view: &str| {
        let mut a = app("#808080");
        a.run("paint.setFill", json!({"none": true})).unwrap();
        a.run("ui.colorWheel", json!({"view": view, "channel": "hue"})).unwrap();
        Panel::new(a)
    };
    let filled = |p: &Panel| super::current_paints(&p.app()).0.color().map(|c| c.to_hex());
    let undo_len = |p: &Panel| p.app().session.doc().unwrap().history.undo.len();

    let mut p = unfilled("wheel");
    let undo = undo_len(&p);
    let wheel = p.node("Color wheel").rect;
    // Straight up from the center, a few points inside the ring's outer edge: a yellow green (90°).
    let up = wheel.center() - vec2(0.0, wheel.width().min(wheel.height()) / 2.0 - 8.0);
    p.fx.click_at(up).idle(2);
    let [hue, saturation, brightness] =
        super::color_wheel::display_hsb(&vectorcraft_color::cms::active(), &super::current_paints(&p.app()).0.color().expect("a solid fill"));
    assert!((hue - 90.0).abs() < 2.0 && saturation > 0.99 && brightness > 0.99, "{hue}, {saturation}, {brightness}");
    assert_eq!(undo_len(&p), undo + 1, "one undo step");

    let mut p = unfilled("box");
    let undo = undo_len(&p);
    p.set("Hue", 120.0);
    assert_eq!(filled(&p).as_deref(), Some("#00ff00"));
    assert_eq!(undo_len(&p), undo + 1, "one undo step");
}

/// The fill the panel edits, as the HSB it displays.
fn fill_hsb(p: &Panel) -> [f32; 3] {
    super::color_wheel::display_hsb(&vectorcraft_color::cms::active(), &super::current_paints(&p.app()).0.color().expect("a solid fill"))
}

fn fill_hex(p: &Panel) -> Option<String> {
    super::current_paints(&p.app()).0.color().map(|c| c.to_hex())
}

fn undo_len(p: &Panel) -> usize {
    p.app().session.doc().unwrap().history.undo.len()
}

/// The point on the hue ring from the wheel's center along `dir` (a unit vector, y down), and the ring's radius there.
fn on_ring(p: &Panel, dir: egui::Vec2) -> (egui::Pos2, f32) {
    let wheel = p.node("Color wheel").rect;
    let radius = wheel.width().min(wheel.height()) / 2.0 - 8.0;
    (wheel.center() + dir * radius, radius)
}

/// Straight up from the center of the wheel: hue 90°.
const UP: egui::Vec2 = vec2(0.0, -1.0);

#[track_caller]
fn assert_hsb([h, s, b]: [f32; 3], [hue, saturation, brightness]: [f32; 3], what: &str) {
    assert!((h - hue).abs() < 2.0 && (s - saturation).abs() < 0.01 && (b - brightness).abs() < 0.01, "{what}: {h}, {s}, {b}");
}

/// A click on the ring gives a black, white or gray fill the full color of the hue clicked, as one undo step. A
/// color with a hue keeps its saturation and brightness.
#[test]
fn a_ring_click_gives_a_color_without_a_hue_the_full_color() {
    let cases = [("#000000", [1.0, 1.0]), ("#ffffff", [1.0, 1.0]), ("#808080", [1.0, 1.0]), ("#400000", [1.0, 0.251])];
    for (fill, [saturation, brightness]) in cases {
        let mut p = Panel::new(app(fill));
        let undo = undo_len(&p);
        let (up, _) = on_ring(&p, UP);
        p.fx.click_at(up).idle(2);
        assert_hsb(fill_hsb(&p), [90.0, saturation, brightness], fill);
        assert_eq!(undo_len(&p), undo + 1, "{fill}: one undo step");
        // Straight down: hue 270°.
        let (down, _) = on_ring(&p, -UP);
        p.fx.click_at(down).idle(2);
        assert_hsb(fill_hsb(&p), [270.0, saturation, brightness], fill);
    }
}

/// The hue shown for black is red. A click on red gives red, although the hue does not change, and so does the Home
/// key on the ring. The same key on the square keeps black.
#[test]
fn a_ring_pick_of_the_hue_shown_for_black_gives_that_color() {
    let mut p = Panel::new(app("#000000"));
    let (right, _) = on_ring(&p, vec2(1.0, 0.0));
    p.fx.click_at(right).idle(2);
    assert_eq!(fill_hex(&p).as_deref(), Some("#ff0000"));

    for (node, want) in [("Hue", "#ff0000"), ("Saturation and brightness", "#000000")] {
        let mut p = Panel::new(app("#000000"));
        let t = p.node(node);
        p.fx.access(AccessActionKind::Focus, &t).key(egui::Key::Home, egui::Modifiers::NONE).idle(2);
        assert_eq!(fill_hex(&p).as_deref(), Some(want), "Home on {node}");
    }
}

/// A drag on the ring that begins on black gives full colors while it is held and at its end, as one undo step.
/// Escape brings the black back.
#[test]
fn a_ring_drag_from_black_gives_full_colors_to_its_end() {
    let mut p = Panel::new(app("#000000"));
    let undo = undo_len(&p);
    let (up, radius) = on_ring(&p, UP);
    // To the left of the center: hue 180°.
    let by = vec2(-radius, radius);
    let square = |p: &Panel| p.value("Saturation and brightness");
    let black = square(&p);
    p.fx.drag_hold_at(up, by);
    assert_hsb(fill_hsb(&p), [180.0, 1.0, 1.0], "held");
    let held = square(&p);
    assert_ne!(held, black, "the square shows the color during the drag");
    p.fx.release_at(up + by).idle(2);
    assert_hsb(fill_hsb(&p), [180.0, 1.0, 1.0], "released");
    assert_eq!(square(&p), held, "the square shows the same color after it");
    assert_eq!(undo_len(&p), undo + 1, "one undo step");

    let mut p = Panel::new(app("#000000"));
    p.fx.drag_hold_at(up, by);
    assert_ne!(fill_hex(&p).as_deref(), Some("#000000"), "the drag previews its color");
    p.fx.key(egui::Key::Escape, egui::Modifiers::NONE).release_at(up + by).idle(2);
    assert_eq!(fill_hex(&p).as_deref(), Some("#000000"), "Escape brings the black back");
    assert_eq!(undo_len(&p), undo, "no undo step");
}

/// The ring takes a press a little inside its inner edge. A click there, at the red shown for black, gives red, and a
/// drag from there gives full colors.
#[test]
fn a_press_at_the_inner_edge_of_the_ring_gives_black_full_colors() {
    let mut p = Panel::new(app("#000000"));
    let (up, _) = on_ring(&p, UP);
    let square = p.node("Saturation and brightness").rect;
    let from = square.center() + vec2(square.size().length() / 2.0 - 0.5, 0.0);
    p.fx.click_at(from).idle(2);
    assert_eq!(fill_hex(&p).as_deref(), Some("#ff0000"), "a click");

    let mut p = Panel::new(app("#000000"));
    p.fx.drag_at(from, up - from).idle(2);
    assert_hsb(fill_hsb(&p), [90.0, 1.0, 1.0], "the end of the drag");
}

/// A click just left of the square picks the gray at its edge, even at the angle of the remembered hue.
#[test]
fn a_click_just_left_of_the_square_keeps_its_gray() {
    let mut p = Panel::new(app("#00ffff"));
    let square = p.node("Saturation and brightness").rect;
    let left = egui::pos2(square.left(), square.center().y);
    p.fx.click_at(left).idle(2);
    let gray = fill_hex(&p);
    assert_eq!(gray.as_deref(), Some("#808080"));

    p.fx.click_at(left - vec2(4.0, 0.0)).idle(2);
    assert_eq!(fill_hex(&p), gray);
}

/// A Shift drag from the ring's inner edge gives black full colors when the press snaps to the hue already shown.
#[test]
fn a_shift_drag_at_the_inner_edge_of_the_ring_gives_black_full_colors() {
    let mut p = Panel::new(app("#000000"));
    let (up, _) = on_ring(&p, UP);
    let square = p.node("Saturation and brightness").rect;
    let radius = square.size().length() / 2.0 - 0.5;
    // A press at 15 degrees snaps to the red shown for black.
    let angle = 15.0_f32.to_radians();
    let from = square.center() + vec2(angle.cos(), -angle.sin()) * radius;
    p.fx.hold(egui::Modifiers::SHIFT).drag_at(from, up - from).hold(egui::Modifiers::NONE).idle(2);
    assert_hsb(fill_hsb(&p), [90.0, 1.0, 1.0], "the end of the Shift drag");
}

/// With nothing selected a ring click sets the default fill, also from black. With Alt a drag on the ring sets the
/// other proxy to its end, as one undo step.
#[test]
fn a_ring_click_from_black_reaches_the_default_fill_and_the_other_proxy() {
    let mut a = app("#ff0000");
    a.run("select.none", json!({})).unwrap();
    a.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    let mut p = Panel::new(a);
    let (up, _) = on_ring(&p, UP);
    p.fx.click_at(up).idle(2);
    assert_hsb(fill_hsb(&p), [90.0, 1.0, 1.0], "the default fill");

    let mut p = Panel::new(app("#000000"));
    let undo = undo_len(&p);
    let (_, radius) = on_ring(&p, UP);
    // To the left of the center: hue 180°.
    p.fx.hold(egui::Modifiers::ALT).drag_at(up, vec2(-radius, radius)).hold(egui::Modifiers::NONE).idle(2);
    assert_eq!(fill_hex(&p).as_deref(), Some("#000000"), "the active fill stays");
    let stroke = super::current_paints(&p.app()).1.color().expect("a solid stroke");
    assert_hsb(super::color_wheel::display_hsb(&vectorcraft_color::cms::active(), &stroke), [180.0, 1.0, 1.0], "the stroke");
    assert_eq!(undo_len(&p), undo + 1, "one undo step");
}

/// The box's hue strip gives black the full color too, with the pointer and from a screen reader.
#[test]
fn a_hue_strip_pick_gives_black_the_full_color() {
    let boxed = || {
        let mut a = app("#000000");
        a.run("ui.colorWheel", json!({"view": "box", "channel": "hue"})).unwrap();
        Panel::new(a)
    };
    let mut p = boxed();
    p.set("Hue", 120.0);
    assert_eq!(fill_hex(&p).as_deref(), Some("#00ff00"));

    let mut p = boxed();
    let undo = undo_len(&p);
    let strip = p.node("Hue").rect;
    // From the middle of the strip (hue 180°) up to three quarters (270°).
    p.fx.drag_at(strip.center(), vec2(0.0, -strip.height() / 4.0)).idle(2);
    let [hue, saturation, brightness] = fill_hsb(&p);
    assert!((hue - 270.0).abs() < 6.0 && saturation > 0.99 && brightness > 0.99, "{hue}, {saturation}, {brightness}");
    assert_eq!(undo_len(&p), undo + 1, "one undo step");
}

#[test]
fn switching_to_the_wheel_during_a_hue_strip_drag_shows_the_preview() {
    let mut a = app("#000000");
    a.run("ui.colorWheel", json!({"view": "box", "channel": "hue"})).unwrap();
    let mut p = Panel::new(a);
    let strip = p.node("Hue").rect;
    let by = vec2(0.0, -strip.height() / 4.0);
    p.fx.drag_hold_at(strip.center(), by);
    let [hue, _, _] = fill_hsb(&p);
    assert!((hue - 270.0).abs() < 6.0, "the strip previews hue {hue}");
    p.run("ui.colorWheel", json!({"view": "wheel"}));
    let shown = p.number("Hue").expect("the wheel shows a hue");
    assert!((shown - f64::from(hue)).abs() < 2.0, "the wheel shows {shown} during the drag");
    p.fx.release_at(strip.center() + by);
}

#[test]
fn a_saturation_strip_pick_leaves_black() {
    let mut a = app("#000000");
    a.run("ui.colorWheel", json!({"view": "box", "channel": "saturation"})).unwrap();
    let mut p = Panel::new(a);
    let strip = p.node("Saturation").rect;
    p.fx.click_at(strip.center()).idle(2);
    let saturation = p.number("Saturation").expect("the strip shows saturation");
    assert!((saturation - 50.0).abs() < 2.0, "the strip shows {saturation}%");
    assert_eq!(fill_hex(&p).as_deref(), Some("#000000"));
}

/// A CMYK black or gray takes the full hue in CMYK, although a profile displays its black ink with a tint.
#[test]
fn a_ring_click_on_a_cmyk_gray_gives_a_full_cmyk_color() {
    for k in [1.0, 0.5] {
        let mut a = app("#ff0000");
        a.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        a.run("paint.setFill", json!({"color": {"model": "cmyk", "c": 0.0, "m": 0.0, "y": 0.0, "k": k}})).unwrap();
        let mut p = Panel::new(a);
        let (up, _) = on_ring(&p, UP);
        p.fx.click_at(up).idle(2);
        let color = super::current_paints(&p.app()).0.color().expect("a solid fill");
        assert!(matches!(color, vectorcraft_color::Color::Cmyk { .. }), "K {k}: {color:?}");
        let [hue, saturation, brightness] = fill_hsb(&p);
        assert!((hue - 90.0).abs() < 20.0 && saturation > 0.5 && brightness > 0.5, "K {k}: {hue}, {saturation}, {brightness}");
    }
}

/// The event of a primary button press or release at `pos`.
fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
}

/// A second press in the frame after the release starts from the full color the first one gave.
#[test]
fn a_hue_strip_press_right_after_another_keeps_the_full_color() {
    let mut a = app("#000000");
    a.run("ui.colorWheel", json!({"view": "box", "channel": "hue"})).unwrap();
    let mut p = Panel::new(a);
    let strip = p.node("Hue").rect;
    let next = strip.center() - vec2(0.0, strip.height() / 4.0);
    p.fx.drag_hold_at(strip.center(), vec2(0.0, 0.0));
    p.fx.frame(vec![primary(strip.center(), false)]);
    p.fx.frame(vec![egui::Event::PointerMoved(next), primary(next, true)]);
    p.fx.release_at(next).idle(2);
    let [hue, s, b] = fill_hsb(&p);
    assert!((hue - 270.0).abs() < 6.0, "hue {hue}");
    assert_eq!((s, b), (1.0, 1.0));
}

/// A press in the square whose first frame already ends on the ring picks from the square: white keeps its hue.
#[test]
fn a_press_in_the_square_that_reaches_the_ring_in_one_frame_is_the_squares() {
    let mut p = Panel::new(app("#ffffff"));
    p.run("ui.colorWheel", json!({"view": "wheel"}));
    let (up, _) = on_ring(&p, UP);
    let from = p.node("Saturation and brightness").rect.center();
    p.fx.frame(vec![egui::Event::PointerMoved(from)]);
    p.fx.frame(vec![primary(from, true), egui::Event::PointerMoved(up)]);
    p.fx.release_at(up).idle(2);
    let [hue, s, _] = fill_hsb(&p);
    assert!(hue.abs() < 1.0 && (s - 0.5).abs() < 0.05, "the square's column at its top, not the ring's hue: {hue} {s}");
}

/// A press on the black corner of the square keeps black, also when the pointer then crosses the ring.
#[test]
fn a_drag_from_the_black_corner_of_the_square_stays_black() {
    let mut p = Panel::new(app("#000000"));
    let undo = undo_len(&p);
    let corner = p.node("Saturation and brightness").rect.left_bottom() + vec2(0.1, -0.1);
    p.fx.drag_at(corner, vec2(-20.0, 20.0)).idle(2);
    assert_eq!(fill_hex(&p).as_deref(), Some("#000000"));
    assert_eq!(undo_len(&p), undo, "no undo step");
}

/// `sliders: "oklch"` follows the active document's RGB space: it is an error in a document assigned
/// Display P3 while the working RGB space is sRGB, and is taken in a document without a profile.
#[test]
fn oklch_sliders_follow_the_active_documents_rgb_space() {
    const CHILD: &str = "VECTORCRAFT_TEST_COLOR_WHEEL_DOC_PROFILE";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: assign the profile in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "panels::tests_color_wheel::oklch_sliders_follow_the_active_documents_rgb_space", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated document profile test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    use vectorcraft_color::cms;
    let mut a = app("#339966");
    a.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    a.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let mut p = Panel::new(a);
    assert!(cms::working_settings().rgb != cms::DISPLAY_P3, "the working RGB space is not Display P3");
    let refused = p.app_mut().run("ui.colorWheel", json!({"sliders": "oklch"}));
    assert!(refused.is_err(), "{refused:?}");
    p.run("document.activate", json!({"index": 0}));
    p.run("ui.colorWheel", json!({"sliders": "oklch"}));
    assert_eq!(p.app().ui.color_wheel.sliders, super::color_wheel::Sliders::Oklch);
}

/// With no document open the panel has nothing to paint, so its wheel is dimmed; a new document turns it on.
#[test]
fn with_no_document_the_color_wheel_is_dimmed() {
    let mut panel = crate::tests::panel_harness::Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
    panel.frame();
    assert!(!panel.enabled("Color wheel"), "no document: the wheel is dimmed");
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.frame();
    assert!(panel.enabled("Color wheel"), "a document: the wheel takes input");
}

impl Panel {
    /// Clicks the node named `label` with the pointer.
    pub(super) fn point(&mut self, label: &str) {
        let t = self.node(label);
        self.fx.click(&t).idle(2);
    }
}
