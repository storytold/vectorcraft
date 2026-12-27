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
