//! The Color Wheel panel drawn headless through the framework's `Fixture`: what a wheel edit stores,
//! the remembered hue, the color model of a pick, the OKLCH and HSL rows and the saved settings.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::Live;
use super::color_wheel::show;
use crate::VectorcraftApp;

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

/// Apps whose filter run holds the documents, each with a selected rectangle and the Ink swatch, with the panel's
/// target in each: the solid fill, the second stop of a linear gradient and the first point of a freeform one.
fn held_targets() -> Vec<(&'static str, VectorcraftApp, super::color::Target)> {
    let fills = [
        ("fill", json!({"color": "#336699"})),
        ("stop", json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}})),
        ("point", json!({"gradient": {"kind": "freeform"}})),
    ];
    fills
        .into_iter()
        .map(|(case, fill)| {
            let app = crate::tests::plugin_runs::held_by_a_run(|app| {
                app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true})).unwrap();
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
                app.run("paint.setFill", fill).unwrap();
                if case != "fill" {
                    app.select_tool("gradient");
                }
                if case == "stop" {
                    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
                }
            });
            let tgt = super::color::target_now(&app);
            let expected = match &tgt {
                super::color::Target::Stop { index: 1, .. } => "stop",
                super::color::Target::Point { index: 0, .. } => "point",
                super::color::Target::Paint(Some(_), None) => "fill",
                _ => panic!("{case}: the panel edits something else"),
            };
            assert_eq!(expected, case, "the panel's target");
            (case, app, tgt)
        })
        .collect()
}

/// Runs `edit` on each of [`held_targets`] and checks that the refusal shows in the status line and the fill and the
/// stroke keep their paints and opacities.
fn refused_edits_show_their_error(what: &str, edit: impl Fn(&mut VectorcraftApp, &super::color::Target)) {
    let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
    let painted = |app: &VectorcraftApp| (crate::panels::current_paints(app), app.session.proxy_opacity(false), app.session.proxy_opacity(true));
    for (case, mut app, tgt) in held_targets() {
        let before = painted(&app);
        app.status("");
        edit(&mut app, &tgt);
        assert_eq!(app.ui.status, busy, "{case}: the refused {what} shows why");
        assert_eq!(painted(&app), before, "{case}: the fill and the stroke keep their paints and opacities");
    }
}

/// While a plug-in run holds the documents, a color picked on the wheel, the box, the slider rows or the contrast
/// row is refused, and the refusal shows in the status line, while dragging and on release.
#[test]
fn a_wheel_pick_refused_while_a_run_holds_the_documents_shows_its_error() {
    for phase in [Live::Dragging, Live::Released] {
        refused_edits_show_their_error(&format!("{phase:?} pick"), |app, tgt| {
            super::color::apply(app, tgt, vectorcraft_color::Color::rgb8(255, 0, 0), phase, false);
        });
    }
    refused_edits_show_their_error("Alt pick", |app, tgt| {
        super::color::apply(app, tgt, vectorcraft_color::Color::rgb8(255, 0, 0), Live::Released, true);
    });
}

/// While a plug-in run holds the documents, an opacity set with the Show Opacity row is refused, and the refusal
/// shows in the status line, while dragging and on release.
#[test]
fn an_opacity_refused_while_a_run_holds_the_documents_shows_its_error() {
    for phase in [Live::Dragging, Live::Released] {
        refused_edits_show_their_error(&format!("{phase:?} opacity"), |app, tgt| super::color_wheel::apply_opacity(app, tgt, 0.4, phase));
    }
}

/// While a plug-in run holds the documents, a value typed into the hex field is refused, and the refusal shows in
/// the status line.
#[test]
fn a_typed_hex_refused_while_a_run_holds_the_documents_shows_its_error() {
    refused_edits_show_their_error("typed hex", |app, tgt| {
        super::color_wheel::apply_typed(app, tgt, vectorcraft_color::Color::rgb8(255, 0, 0), Some(0.5));
    });
}

/// While a plug-in run holds the documents, a color of the Show Document Colors row is refused, linked to a swatch
/// or not, and the refusal shows in the status line.
#[test]
fn a_document_color_refused_while_a_run_holds_the_documents_shows_its_error() {
    let red = vectorcraft_color::Color::rgb8(255, 0, 0);
    for link in [None, Some(("Ink".to_string(), 0.5))] {
        let used = super::color_wheel::Used { color: red, hex: "#FF0000".into(), count: 1, link };
        for behind in [false, true] {
            let what = format!("document color (linked {}, behind {behind})", used.link.is_some());
            refused_edits_show_their_error(&what, |app, tgt| super::color_wheel::apply_used(app, tgt, &used, behind));
        }
    }
}

/// The app shown through the panel's `show`, driven by the parts' names and keys.
// PLAN: sh.SH4 `crate::testing::ui_context()` has no entry point on `Fixture` here, so the app's fonts are not installed.
pub(super) struct Panel {
    app: Rc<RefCell<VectorcraftApp>>,
    pub(super) fx: Fixture,
}

impl Panel {
    /// The panel of `app` in a flyout tall enough for the rows, settled.
    pub(super) fn new(app: VectorcraftApp) -> Self {
        let app = Rc::new(RefCell::new(app));
        let shown = app.clone();
        let mut fx = Fixture::new(move |ui| show(&mut shown.borrow_mut(), ui));
        fx.room(vec2(260.0, 420.0)).settle();
        Panel { app, fx }
    }

    pub(super) fn app(&self) -> Ref<'_, VectorcraftApp> {
        self.app.borrow()
    }

    pub(super) fn app_mut(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// Runs a command, then two frames so the panel shows its result.
    pub(super) fn run(&mut self, id: &str, params: Value) {
        self.app.borrow_mut().run(id, params).unwrap();
        self.fx.idle(2);
    }

    /// The node named `label`.
    pub(super) fn node(&self, label: &str) -> Target {
        self.fx.by_label(label).unwrap_or_else(|| panic!("no node named {label}"))
    }

    /// The numeric value of the node named `label`.
    pub(super) fn number(&self, label: &str) -> Option<f64> {
        self.fx.tree().numeric_of(self.node(label).node)?.value
    }

    /// The text value of the node named `label`.
    pub(super) fn value(&self, label: &str) -> Option<String> {
        self.fx.tree().value_of(self.node(label).node).map(str::to_owned)
    }

    /// Sets the row named `label` as a screen reader does.
    pub(super) fn set(&mut self, label: &str, v: f64) {
        let t = self.node(label);
        self.fx.access(AccessActionKind::SetValue(v), &t).idle(2);
    }

    /// Gives the node named `label` the keyboard focus, then presses `key`.
    pub(super) fn key(&mut self, label: &str, key: Key, modifiers: Modifiers) {
        let t = self.node(label);
        self.fx.access(AccessActionKind::Focus, &t).key(key, modifiers);
    }

    /// Activates the node named `label` as a screen reader's click does.
    pub(super) fn click(&mut self, label: &str) {
        let t = self.node(label);
        self.fx.access(AccessActionKind::Click, &t).idle(2);
    }

    /// Clicks the node named `label` with the pointer.
    pub(super) fn point(&mut self, label: &str) {
        let t = self.node(label);
        self.fx.click(&t).idle(2);
    }
}
