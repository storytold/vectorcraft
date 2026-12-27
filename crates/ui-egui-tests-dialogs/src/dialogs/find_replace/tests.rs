use craft::text::ui::find::FindReplaceDialog;
use craft::ui::dialog::DialogHost;
use serde_json::{Value, json};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/dialogs/find_replace/tests.rs");

/// The Edit menu's rows for Find and Replace, Check Spelling (in its Spelling submenu) and Edit Custom Dictionary
/// are enabled, and invoking each puts that dialog on the host.
#[test]
fn the_edit_menu_rows_open_their_dialogs() {
    type Shown = fn(&DialogHost) -> bool;
    let rows: [(&str, &[&str], &str, Shown); 3] = [
        ("Find and Replace…", &["Edit"], super::COMMAND, |h| h.get::<FindReplaceDialog>().is_some()),
        ("Check Spelling…", &["Edit", "Spelling"], crate::dialogs::check_spelling::COMMAND, |h| !h.open_dialogs().is_empty()),
        ("Edit Custom Dictionary…", &["Edit"], crate::dialogs::custom_dictionary::COMMAND, |h| {
            h.get::<craft::ui::patterns::form_dialogs::HostedListManager>().is_some()
        }),
    ];
    for (label, path, command, shown) in rows {
        let (app, _) = app_with(&["Hello zqvmisspelt world"]);
        let p = Panel::new(app, draw);
        let e = crate::menus::menu_entries(&p.app()).into_iter().find(|e| e.label == label).unwrap_or_else(|| panic!("{label} is in the Edit menu"));
        let shown_path: Vec<&str> = e.path.iter().map(String::as_str).collect();
        assert_eq!((shown_path.as_slice(), e.command.as_deref(), e.enabled), (path, Some(command), true), "{label}");
        // A click on the row: Check Spelling and Edit Custom Dictionary carry no params.
        let (id, params) = crate::menus::click_target(&e.label, command, &e.params);
        crate::menus::invoke(&mut p.app(), &id, params);
        assert!(p.app().dialogs().expect("a window").with(|host| shown(host)), "{label} opens its dialog");
    }
}

/// `ui.findAndReplace` and `ui.paramDialog` with edit.findReplace open the dialog that `ui.inspect` lists with key null
/// and the fields the params text names, as both params texts say.
#[test]
fn params_texts_match_what_ui_inspect_lists() {
    let expected = ["find", "replace", "matchCase", "wholeWord", "backwards", "hiddenLayers", "lockedLayers", "action"];
    let doc = |command: &str| crate::menus::UI_COMMANDS.iter().find(|c| c.0 == command).expect("registered").3;
    for (command, params) in [("ui.findAndReplace", json!({})), ("ui.paramDialog", json!({"command": super::COMMAND, "params": {}}))] {
        let mut app = crate::testing::windowed(app_with(&["alpha"]).0);
        app.run(command, params).unwrap();
        let ctx = app.ui_ctx().clone().unwrap();
        let ui = crate::control::inspect(&app, &ctx);
        let entry = ui["dialogs"].as_array().and_then(|d| d.last()).cloned().expect("a dialog");
        assert_eq!(entry.get("key"), Some(&Value::Null), "{command}: {entry}");
        assert!(doc(command).contains("with key null"), "{command} opens a dialog with key null, which its params text does not say");
        let missing: Vec<&str> = expected.iter().copied().filter(|f| entry["fields"].get(*f).is_none()).collect();
        assert!(missing.is_empty(), "{command}: ui.inspect does not list {missing:?}");
    }
    let named = doc("ui.paramDialog");
    let unnamed: Vec<&str> = expected.iter().copied().filter(|f| !named.contains(*f)).collect();
    assert!(unnamed.is_empty(), "the params text of ui.paramDialog does not name {unnamed:?}");
}
