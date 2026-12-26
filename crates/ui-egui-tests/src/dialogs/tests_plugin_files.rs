//! The file rows of a plug-in filter's dialog: a person chooses files in the app's file dialog, the
//! run OK starts reads them, and no other run does. The test filters return the contents of their
//! first file, so a file holding a filter's output shows in the document that the run read it. The
//! automation tests are in `crate::tests::automation`.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use crate::tests_picks::{self, Picker};

include!("../../../ui-egui/src/tests/support/dialogs/tests_plugin_files.rs");

/// A run in the background reads the files too, and applies as one undo step.
#[test]
fn a_background_run_reads_the_chosen_file() {
    let files = Files::new("background");
    let id = "test.ui.files.background";
    let (mut panel, picker) = opened(id, ONE, &["progress"]);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let before = steps(&panel);
    panel.click("OK");
    vectorcraft_testkit::wait_until("the run to end", || {
        let mut app = panel.app();
        crate::plugin_runs::poll(&mut app);
        app.plugin_runs.running.is_empty()
    });
    let status = panel.app().ui.status.clone();
    assert_eq!(steps(&panel), before + 1, "{status}");
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// On the web a file row says that plug-ins read no files there, and no file dialog opens.
#[test]
fn the_web_says_that_plugins_read_no_files() {
    let id = "test.ui.files.web";
    let (mut panel, picker) = opened(id, ONE, &[]);
    panel.app().services.download = Some(Box::new(|_, _| Ok(())));
    panel.click("Choose File…");
    panel.frame();
    assert!(panel.read_out().iter().any(|text| text.contains("Plug-ins can't read files here")), "{:?}", panel.read_out());
    assert!(picker.requests().is_empty());
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}
