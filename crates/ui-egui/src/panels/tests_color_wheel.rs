//! The Color Wheel panel drawn headless through the framework's `Fixture`: what a wheel edit stores,
//! the remembered hue, the color model of a pick, the OKLCH and HSL rows and the saved settings.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, vec2};
use serde_json::{Value, json};

use super::Live;
use super::color_wheel::show;
use crate::VectorcraftApp;

include!("../tests/support/panels/tests_color_wheel.rs");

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

impl Panel {
    /// Gives the node named `label` the keyboard focus, then presses `key`.
    pub(super) fn key(&mut self, label: &str, key: Key, modifiers: Modifiers) {
        let t = self.node(label);
        self.fx.access(AccessActionKind::Focus, &t).key(key, modifiers);
    }
}
