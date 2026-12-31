//! The Color Wheel panel drawn headless through the framework's `Fixture`: what a wheel edit stores,
//! the remembered hue, the color model of a pick, the OKLCH and HSL rows and the saved settings.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::focus::AccessActionKind;
use craft::ui::testing::{Fixture, Target};
use egui::{Key, Modifiers, vec2};
use serde_json::{Value, json};
use vectorcraft_color::Color;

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

/// Even RGB channels, black ink alone and a Lab color on the L axis are a gray, whatever tint a profile displays them
/// with, and so is a CMYK or Lab color that displays as one within the rounding of a conversion. The faintest 8-bit RGB
/// tint has a hue, and so have equal colored inks that display with one.
#[test]
fn a_color_without_a_hue_is_told_by_its_model_and_its_display() {
    let tinted = [350.0, 0.11, 0.14];
    let cases = [
        ("black", Color::BLACK, [0.0, 0.0, 0.0], true),
        ("white with a remembered hue", Color::WHITE, [120.0, 0.0, 1.0], true),
        ("RGB gray", Color::rgb8(128, 128, 128), [0.0, 0.0, 0.5], true),
        ("RGB gray one level blue", Color::rgb8(128, 128, 129), [240.0, 1.0 / 129.0, 129.0 / 255.0], false),
        ("RGB black with a tint under half an 8-bit level", Color::rgb(0.0019, 0.0, 0.0), [0.0, 1.0, 0.0019], true),
        ("RGB black with a tint over half an 8-bit level", Color::rgb(0.002, 0.0, 0.0), [0.0, 1.0, 0.002], false),
        ("dark red", Color::rgb8(64, 0, 0), [0.0, 1.0, 0.25], false),
        ("CMYK black ink", Color::cmyk(0.0, 0.0, 0.0, 1.0), tinted, true),
        ("CMYK gray of four inks", Color::cmyk(0.52, 0.43, 0.43, 0.08), [30.0, 2.0 / 128.0, 0.5], true),
        ("CMYK equal inks with a tint", Color::cmyk(0.5, 0.5, 0.5, 0.0), [10.0, 0.13, 0.55], false),
        ("CMYK dark red", Color::cmyk(0.3, 1.0, 1.0, 0.5), [0.0, 1.0, 0.3], false),
        ("Gray", Color::Gray { k: 0.4 }, tinted, true),
        ("Lab gray", Color::lab(50.0, 0.0, 0.0), tinted, true),
        ("Lab tint that displays as a gray", Color::lab(50.0, 0.6, 0.0), [340.0, 0.018, 0.47], true),
        ("Lab tint that displays with a hue", Color::lab(50.0, 0.6, 0.0), [340.0, 0.022, 0.47], false),
        ("Lab blue", Color::lab(50.0, 0.0, -40.0), [220.0, 0.6, 0.7], false),
    ];
    for (name, color, shown, want) in cases {
        assert_eq!(super::color_wheel::has_no_hue(&color, shown), want, "{name}");
    }
}

impl Panel {
    /// Gives the node named `label` the keyboard focus, then presses `key`.
    pub(super) fn key(&mut self, label: &str, key: Key, modifiers: Modifiers) {
        let t = self.node(label);
        self.fx.access(AccessActionKind::Focus, &t).key(key, modifiers);
    }
}
