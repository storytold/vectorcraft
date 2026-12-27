//! The extended options of Export for Screens (More Options, kept in the preference
//! `exportForScreensExtended`), driven through the dialog with the panel harness: hidden while the
//! preference is off, and with it on Export Preset with Save and Delete, Folders, Insert, Start at,
//! the example file name and the format rows' Preset list.

use std::time::Duration;

use craft::ui::dialog::dialog_id;
use serde_json::{Value, json};

use super::export_for_screens::{ExportForScreensDialog, KIND};
use super::tests_export;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../tests/support/dialogs/tests_screens_extended.rs");

/// How many times the dialog computed its example.
fn example_computations(panel: &Panel) -> usize {
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.get_mut_by_id::<ExportForScreensDialog>(dialog_id(KIND)).unwrap().example_computations)
}

#[test]
fn the_example_reuses_its_result_until_the_settings_change() {
    // Keep other tests' plug-in and profile changes out of the computation count.
    if !crate::testing::in_own_process("dialogs::tests_screens_extended::the_example_reuses_its_result_until_the_settings_change") {
        return;
    }
    let mut panel = panel(true);
    set(&panel, "name", json!("<filename>-####"));
    panel.frame();
    panel.frame();
    let before = example(&panel).unwrap();
    let computed = example_computations(&panel);

    panel.frame();
    panel.frame();
    assert_eq!(example_computations(&panel), computed, "unchanged inputs reuse the example");

    set(&panel, "prefix", json!("Proof-"));
    panel.frame();
    panel.frame();
    assert_ne!(example(&panel).unwrap(), before);
    assert!(example_computations(&panel) > computed, "changed settings refresh the example");
}

#[test]
fn the_idle_example_wakes_for_installed_profiles_and_filename_time() {
    let panel = panel(true);
    set(&panel, "name", json!("<filename>-####"));
    let ctx = panel.ctx();
    let (repaint, repaints) = std::sync::mpsc::channel();
    ctx.set_repaint_observer(move |request| {
        if !request.delay.is_zero() {
            let _ = repaint.send(request.delay);
        }
    });
    // Pump the dialog without drawing widgets, whose own repaint requests are unrelated to the example.
    let frame = || {
        ctx.run_ui(egui::RawInput::default(), |ui| super::export_for_screens::pump(&mut panel.app(), ui.ctx())).textures_delta.clear();
        repaints.try_iter().min()
    };

    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": ""}]));
    let _ = frame();
    let delay = frame();
    assert!(delay.is_some_and(|delay| delay <= Duration::from_secs(1)), "the PDF example wakes an idle window: {delay:?}");

    set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]));
    let _ = frame();
    assert_eq!(frame(), None, "the PNG example leaves the window idle");

    set(&panel, "name", json!("<filename>-<time>"));
    let _ = frame();
    let delay = frame();
    assert!(delay.is_some_and(|delay| delay <= Duration::from_secs(1)), "the time pattern wakes an idle window: {delay:?}");
}

#[test]
fn the_example_refreshes_when_its_cache_expires() {
    // Keep other tests' plug-in and profile changes out of the computation count.
    if !crate::testing::in_own_process("dialogs::tests_screens_extended::the_example_refreshes_when_its_cache_expires") {
        return;
    }
    let mut panel = panel(true);
    panel.frame();
    let before = example(&panel).unwrap();
    let computed = example_computations(&panel);

    panel.advance(0.5);
    panel.frame();
    assert_eq!(example_computations(&panel), computed, "a fresh example is reused");

    panel.advance(0.75);
    panel.frame();
    assert_eq!(example_computations(&panel), computed + 1, "expiry refreshes the example with the same inputs");
    assert!(!announced(&panel, &before), "expiry alone is silent");

    panel.advance(0.5);
    panel.frame();
    assert_eq!(example_computations(&panel), computed + 1, "the refreshed example is reused");
    assert_eq!(example(&panel).as_deref(), Some(before.as_str()));
    assert!(!announced(&panel, &before), "an unchanged example is silent after a refresh");
}

/// A press of More Options sets the preference, and has it saved, when the dialog closes in the pass of the press.
#[test]
fn more_options_is_remembered_when_the_dialog_closes_in_the_same_pass() {
    /// Draws the dialogs as the window does, and cancels Export for Screens in the pass that clicks in it.
    fn closing_on_a_click(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.dialogs().unwrap().with(|host| {
            host.run(ui);
            if ui.input(|input| input.pointer.primary_clicked()) {
                assert!(host.cancel_by_id(ui.ctx(), dialog_id(KIND)), "the click finds the dialog open");
            }
        });
        super::host::pump(app, ui.ctx());
    }
    for before in [false, true] {
        let mut panel = panel_drawn(before, 2, crate::Services::default(), closing_on_a_click);
        // The setup sets the preference too.
        panel.app().take_prefs_changed();
        panel.click("More Options");
        assert!(!panel.shows("More Options"), "{before}: the dialog closed");
        assert_eq!(panel.app().session.prefs.export_for_screens_extended, !before, "{before}: the press is kept");
        assert!(panel.app().take_prefs_changed(), "{before}: the host saves the preference now");
    }
}
