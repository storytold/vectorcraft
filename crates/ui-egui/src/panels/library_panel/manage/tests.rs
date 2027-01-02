use std::path::{Path, PathBuf};

use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::HostedListManager;
use egui::{Key, Modifiers};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::super::{MenuEntry, is_open, kind, menu_entries, panel_id, restore, settings};
use super::{entries, knows};
use crate::VectorcraftApp;
use crate::testing::draw_dialogs as draw;
use crate::tests::panel_harness::Panel;
use crate::tests::picks::{answer_dialog, open_dialogs, scripted};

/// A kind of library: how to make one of its libraries in the user library folder.
struct Row {
    kind: &'static str,
    save: &'static str,
    ext: &'static str,
    set_user_dir: fn(&mut Session, Option<String>),
}

const ROWS: [Row; 4] = [
    Row { kind: "swatches", save: "swatch.library.save", ext: "vcswatches", set_user_dir: |s, dir| s.swatch_libraries.set_user_dir(dir) },
    Row { kind: "brushes", save: "brush.saveLibrary", ext: "vectorcraft", set_user_dir: |s, dir| s.brush_libraries.set_user_dir(dir) },
    Row { kind: "symbols", save: "symbol.saveLibrary", ext: "vectorcraft", set_user_dir: |s, dir| s.symbol_libraries.set_user_dir(dir) },
    Row { kind: "graphicStyles", save: "graphicStyle.saveLibrary", ext: "vcstyles", set_user_dir: |s, dir| s.style_libraries.set_user_dir(dir) },
];

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// An app in a window with User Defined libraries One and Two of `row`'s kind, and their folder.
fn one_and_two(row: &Row, test: &str) -> (VectorcraftApp, PathBuf) {
    let dir = vectorcraft_testkit::temp_dir(&format!("manage-libraries-{test}-{}", row.kind));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), crate::Services::default()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("graphicStyle.new", json!({"name": "Plain", "id": id})).unwrap();
    app.run("symbol.new", json!({"name": "Box", "ids": [id]})).unwrap();
    (row.set_user_dir)(&mut app.session, Some(text(&dir)));
    for name in ["One", "Two"] {
        app.run(row.save, json!({"user": true, "name": name})).unwrap();
    }
    (app, dir)
}

fn open_panel(app: &mut VectorcraftApp, kind_name: &str, id: &str) -> String {
    let opens = kind(kind_name).unwrap().open;
    app.run(opens, json!({"library": id})).unwrap()["panel"].as_str().unwrap().to_string()
}

/// Everything that refers to a library by its id follows its new name, and lets it go when it is
/// deleted: the open panel, its settings, a saved workspace and the next start.
#[test]
fn panels_settings_and_workspaces_follow_a_rename_and_a_deletion() {
    for row in &ROWS {
        let (mut app, dir) = one_and_two(row, "follow");
        let k = kind(row.kind).unwrap();
        let (one, two, brand) = (format!("user/One.{}", row.ext), format!("user/Two.{}", row.ext), format!("user/Brand.{}", row.ext));
        let [first, second] = [&one, &two].map(|id| open_panel(&mut app, row.kind, id));
        for panel in [&first, &second] {
            app.run("ui.libraryPanel", json!({"panel": panel, "persistent": true, "view": "smallList"})).unwrap();
        }
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        let in_saved = |app: &VectorcraftApp, panel: &String| app.ui.workspaces.set.saved.iter().any(|w| w.layout.layout().contains(panel));
        assert!(in_saved(&app, &first) && in_saved(&app, &second), "{}", row.kind);

        app.run(k.rename, json!({"library": one, "name": "Brand"})).unwrap();
        let renamed = panel_id(row.kind, &brand);
        assert!(is_open(&app.ui, &renamed) && !is_open(&app.ui, &first), "{}", row.kind);
        assert!(in_saved(&app, &renamed) && !in_saved(&app, &first), "{}", row.kind);
        assert!(settings(&app.ui, row.kind, &one).is_none());
        let kept = settings(&app.ui, row.kind, &brand).unwrap();
        assert!(kept.persistent && kept.view.is_some(), "{}: the panel keeps its settings", row.kind);

        app.run(k.delete, json!({"library": two})).unwrap();
        assert!(!is_open(&app.ui, &second) && is_open(&app.ui, &renamed), "{}", row.kind);
        assert!(settings(&app.ui, row.kind, &two).is_none(), "{}", row.kind);
        let known = |app: &VectorcraftApp, panel: &String| {
            let set = &app.ui.workspaces.set;
            let layouts = set.saved.iter().map(|w| &w.layout).chain(set.edited.values());
            layouts.chain([&*app.ui.dock_workspace]).any(|layout| knows(layout, panel))
        };
        assert!(!known(&app, &second), "{}: no workspace goes back to the deleted library", row.kind);

        // The next start opens the renamed library and misses none.
        let saved: crate::UiState = serde_json::from_slice(&serde_json::to_vec(&app.ui).unwrap()).unwrap();
        let mut next = VectorcraftApp::new(Session::new(), crate::Services::default());
        (row.set_user_dir)(&mut next.session, Some(text(&dir)));
        next.ui = saved.sanitized();
        next.ui.status.clear();
        restore(&mut next);
        assert!(is_open(&next.ui, &renamed), "{}", row.kind);
        assert!(!next.ui.status.contains("not found"), "{}: {}", row.kind, next.ui.status);

        // A new library of the deleted one's name is a library of its own.
        app.run(row.save, json!({"user": true, "name": "Two"})).unwrap();
        let again = open_panel(&mut app, row.kind, &two);
        super::super::tidy(&mut app);
        assert!(is_open(&app.ui, &again), "{}", row.kind);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Runs `steps` in one batch.
fn batch(app: &mut VectorcraftApp, steps: &[(&str, Value)]) {
    let commands: Vec<Value> = steps.iter().map(|(command, params)| json!({"command": command, "params": params})).collect();
    app.run("command.batch", json!({"commands": commands})).unwrap();
}

/// Libraries One and Two of `row`'s kind swap their names in one batch.
fn swap(app: &mut VectorcraftApp, row: &Row) {
    let rename = kind(row.kind).unwrap().rename;
    let step = |from: &str, to: &str| (rename, json!({"library": format!("user/{from}.{}", row.ext), "name": to}));
    batch(app, &[step("One", "Temp"), step("Two", "One"), step("Temp", "Two")]);
}

/// After a batch gives the id of a library to another one, what referred to the first library still does.
#[test]
fn panels_stay_with_their_library_when_a_batch_reuses_its_id() {
    for row in &ROWS {
        let (mut app, dir) = one_and_two(row, "swap");
        let k = kind(row.kind).unwrap();
        let [one, two] = ["One", "Two"].map(|name| format!("user/{name}.{}", row.ext));
        let [first, second] = [&one, &two].map(|id| panel_id(row.kind, id));
        assert_eq!(open_panel(&mut app, row.kind, &one), first);
        app.run("ui.libraryPanel", json!({"panel": first, "persistent": true})).unwrap();
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        let places = |app: &VectorcraftApp| {
            let saved = |panel: &String| app.ui.workspaces.set.saved.iter().any(|w| knows(&w.layout, panel));
            [&first, &second].map(|panel| (is_open(&app.ui, panel), saved(panel)))
        };
        let persistent = |app: &VectorcraftApp| [&one, &two].map(|id| settings(&app.ui, row.kind, id).map(|s| s.persistent));
        assert_eq!(places(&app), [(true, true), (false, false)], "{}", row.kind);

        swap(&mut app, row);
        assert_eq!(places(&app), [(false, false), (true, true)], "{}", row.kind);
        assert_eq!(persistent(&app), [None, Some(true)], "{}", row.kind);

        // An imported workspace has only the ids followed that no library has now.
        app.ui.library_changes_followed = None;
        super::follow(&mut app);
        assert_eq!(places(&app), [(false, false), (true, true)], "{}: nothing moves back", row.kind);

        // A library renamed to the name of a deleted one doesn't take over its panel.
        batch(&mut app, &[(k.delete, json!({"library": two})), (k.rename, json!({"library": one, "name": "Two"}))]);
        assert_eq!(places(&app), [(false, false), (false, false)], "{}", row.kind);
        assert_eq!(persistent(&app), [None, None], "{}", row.kind);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The flyout of a column collapsed to icons shows a library panel under its new id, and a panel hidden with its
/// group stays in the group.
#[test]
fn an_open_flyout_and_a_hidden_group_follow_a_rename() {
    let (mut app, dir) = one_and_two(&ROWS[0], "flyout");
    let first = open_panel(&mut app, "swatches", "user/One.vcswatches");
    app.run("window.panel.dock", json!({"panel": first, "anchor": "layers"})).unwrap();
    app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    app.ui.open_panel = Some(first.clone());
    assert!(crate::panel_docking::showing(&app.ui, &first));
    let second = open_panel(&mut app, "swatches", "user/Two.vcswatches");
    crate::panel_docking::hide_group(&mut app, &second).unwrap();
    assert_eq!(app.ui.docking_hidden_groups, [[second]]);
    // Opening the second panel put the flyout away.
    app.ui.open_panel = Some(first.clone());
    app.run("window.workspace.new", json!({"name": "Icons"})).unwrap();

    app.run("swatch.library.rename", json!({"library": "One", "name": "Brand"})).unwrap();
    app.run("swatch.library.rename", json!({"library": "Two", "name": "Kit"})).unwrap();
    let [brand, kit] = ["Brand", "Kit"].map(|name| panel_id("swatches", &format!("user/{name}.vcswatches")));
    assert!(crate::panel_docking::showing(&app.ui, &brand), "the flyout is {:?}", app.ui.open_panel);
    assert_eq!(app.ui.docking_hidden_groups, [[kit.clone()]]);
    let saved: Vec<_> = app.ui.workspaces.records.values().map(|w| (w.open_panel.clone(), w.docking_hidden_groups.clone())).collect();
    assert_eq!(saved, [(Some(brand), vec![vec![kit]])], "the saved workspace opens them again");
    let _ = std::fs::remove_dir_all(dir);
}

/// A hidden panel that takes the id of another hidden one keeps its own group, and the other one leaves its group.
#[test]
fn a_hidden_panel_with_a_new_id_is_in_its_own_group_only() {
    let [layers, one, two] = ["layers", "one", "two"].map(str::to_string);
    for (hidden, want) in [
        (vec![vec![layers.clone(), two.clone()], vec![one.clone()]], vec![vec![layers.clone()], vec![two.clone()]]),
        (vec![vec![two.clone()], vec![one.clone(), layers.clone()]], vec![vec![two.clone(), layers.clone()]]),
        (vec![vec![two.clone(), layers.clone()]], vec![vec![two.clone(), layers.clone()]]),
    ] {
        let mut groups = hidden.clone();
        super::rename_shown(&mut None, &mut groups, &one, &two);
        assert_eq!(groups, want, "{hidden:?}");
    }
}

/// A batch that a panel runs while the dock draws is followed in the next frame, when closing a panel takes effect at
/// once: the panel of a library that takes the id of a deleted one stays open.
#[test]
fn a_batch_run_while_the_dock_draws_is_followed_after_it() {
    use craft::ui::docking::{close_requests, open_requests};
    let (mut app, dir) = one_and_two(&ROWS[0], "pass");
    let [one, two] = ["One", "Two"].map(|name| format!("user/{name}.vcswatches"));
    let [first, second] = [&one, &two].map(|id| open_panel(&mut app, "swatches", id));
    app.run("ui.libraryPanel", json!({"panel": second, "persistent": true})).unwrap();
    let window = app.ui_ctx.clone().unwrap();
    open_requests::<String>(&window);
    let steps = [("swatch.library.delete", json!({"library": one})), ("swatch.library.rename", json!({"library": two, "name": "One"}))];
    batch(&mut app, &steps);
    let requested = close_requests::<String>(&window);
    assert!(requested.is_empty(), "the dock is asked for no change");
    assert!(is_open(&app.ui, &first) && is_open(&app.ui, &second));

    super::super::tidy(&mut app);
    assert!(is_open(&app.ui, &first) && !is_open(&app.ui, &second));
    assert_eq!(settings(&app.ui, "swatches", &one).map(|s| s.persistent), Some(true), "it is the panel of the renamed library");
    let _ = std::fs::remove_dir_all(dir);
}

/// A library renamed to the name of a missing one keeps its panel where it is, and the panel that showed the missing
/// library goes.
#[test]
fn a_renamed_librarys_panel_replaces_the_panel_of_a_missing_library() {
    let (mut app, dir) = one_and_two(&ROWS[0], "missing");
    let first = open_panel(&mut app, "swatches", "user/One.vcswatches");
    app.run("window.panel.dock", json!({"panel": first, "anchor": "layers"})).unwrap();
    let second = open_panel(&mut app, "swatches", "user/Two.vcswatches");
    app.run("ui.libraryPanel", json!({"panel": second, "persistent": true})).unwrap();
    std::fs::remove_file(dir.join("Two.vcswatches")).unwrap();
    app.run("swatch.library.list", json!({})).unwrap();
    super::super::tidy(&mut app);
    let floats = |app: &VectorcraftApp, panel: &str| crate::panel_docking::floating_window(app.ui.dock_workspace.layout(), panel).is_some();
    assert!(is_open(&app.ui, &first) && !floats(&app, &first));
    assert!(is_open(&app.ui, &second) && floats(&app, &second), "the persistent panel shows its library as missing");

    app.run("swatch.library.rename", json!({"library": "One", "name": "Two"})).unwrap();
    assert!(!is_open(&app.ui, &first));
    assert!(is_open(&app.ui, &second) && !floats(&app, &second), "the library's panel stays docked");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_color_guide_limit_stays_with_its_library_when_a_batch_reuses_its_id() {
    let (mut app, dir) = one_and_two(&ROWS[0], "limit-swap");
    app.run("ui.colorGuideLimit", json!({"library": "One"})).unwrap();
    swap(&mut app, &ROWS[0]);
    assert_eq!(app.ui.color_guide_limit, "user/Two.vcswatches");
    let steps = [
        ("swatch.library.delete", json!({"library": "user/Two.vcswatches"})),
        ("swatch.library.rename", json!({"library": "user/One.vcswatches", "name": "Two"})),
    ];
    batch(&mut app, &steps);
    assert_eq!(app.ui.color_guide_limit, "", "the library is deleted, and another one has its id");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_color_guide_limit_follows_its_library() {
    let (mut app, dir) = one_and_two(&ROWS[0], "limit");
    app.run("ui.colorGuideLimit", json!({"library": "One"})).unwrap();
    assert_eq!(app.ui.color_guide_limit, "user/One.vcswatches");
    app.run("swatch.library.rename", json!({"library": "One", "name": "Brand"})).unwrap();
    assert_eq!(app.ui.color_guide_limit, "user/Brand.vcswatches");
    app.run("swatch.library.delete", json!({"library": "Two"})).unwrap();
    assert_eq!(app.ui.color_guide_limit, "user/Brand.vcswatches", "another library was deleted");
    app.run("swatch.library.delete", json!({"library": "Brand"})).unwrap();
    assert_eq!(app.ui.color_guide_limit, "");
    let _ = std::fs::remove_dir_all(dir);
}

/// The names the open dialog of `row`'s kind lists.
fn listed(app: &VectorcraftApp, row: &Row) -> Vec<String> {
    entries(app, kind(row.kind).unwrap()).into_iter().map(|e| e.name).collect()
}

/// Selects library `id` in the open dialog.
fn select(panel: &mut Panel, row: &Row, id: &str) {
    let manage = kind(row.kind).unwrap().manage;
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.get_mut_by_id::<HostedListManager>(dialog_id(manage)).expect("Manage Libraries is open").select(id));
    panel.frame();
}

#[test]
fn manage_libraries_imports_renames_deletes_and_opens() {
    for row in &ROWS {
        let (mut app, dir) = one_and_two(row, "dialog");
        let k = kind(row.kind).unwrap();
        // A library file from somewhere else, with other contents than the two.
        app.run("swatch.new", json!({"name": "Extra", "color": "#3366cc"})).unwrap();
        app.run("brush.new", json!({"type": "calligraphic", "name": "Extra", "params": {"size": 7}})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("graphicStyle.new", json!({"name": "Extra", "id": id})).unwrap();
        app.run("symbol.new", json!({"name": "Extra", "ids": [id]})).unwrap();
        let elsewhere = vectorcraft_testkit::temp_dir(&format!("manage-libraries-file-{}", row.kind));
        std::fs::create_dir_all(&elsewhere).unwrap();
        let file = elsewhere.join(format!("Kit.{}", row.ext));
        app.run(row.save, json!({"path": text(&file), "name": "Kit"})).unwrap();
        let picker = scripted(&mut app);

        let mut panel = Panel::new(app, draw);
        panel.app().run(k.manage, json!({})).unwrap();
        panel.frame();
        assert_eq!(listed(&panel.app(), row), ["One", "Two"], "{}", row.kind);

        panel.click("Import…");
        picker.answer(&[&text(&file)]);
        crate::file_asks::poll(&mut panel.app());
        panel.frame();
        assert_eq!(listed(&panel.app(), row), ["Kit", "One", "Two"], "{}", row.kind);
        assert!(file.exists() && dir.join(format!("Kit.{}", row.ext)).exists(), "{}", row.kind);

        select(&mut panel, row, &format!("user/One.{}", row.ext));
        panel.click("Rename");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("Brand");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!(listed(&panel.app(), row), ["Brand", "Kit", "Two"], "{}", row.kind);

        // Delete asks first, naming the library.
        select(&mut panel, row, &format!("user/Two.{}", row.ext));
        panel.click("Delete");
        panel.frame();
        assert!(panel.texts().iter().any(|(text, _)| text.contains("Delete the library “Two”?")), "{}", row.kind);
        assert_eq!(listed(&panel.app(), row).len(), 3, "{}: nothing is deleted yet", row.kind);
        panel.click("OK");
        panel.frame();
        assert_eq!(listed(&panel.app(), row), ["Brand", "Kit"], "{}", row.kind);
        assert!(!dir.join(format!("Two.{}", row.ext)).exists(), "{}", row.kind);

        // Open closes the dialog and shows the library.
        let brand = format!("user/Brand.{}", row.ext);
        select(&mut panel, row, &brand);
        panel.click("Open");
        panel.frame();
        assert!(is_open(&panel.app().ui, &panel_id(row.kind, &brand)), "{}", row.kind);
        assert!(open_dialogs(&panel.app()).is_empty(), "{}", row.kind);
        for folder in [dir, elsewhere] {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// The rows of `panel`'s menu that change or show its library, with whether each is enabled.
fn library_rows(app: &VectorcraftApp, panel: &str) -> Vec<(&'static str, bool)> {
    menu_entries(app, panel)
        .into_iter()
        .filter_map(|e| match e {
            MenuEntry::Row { label, enabled, .. } if ["Rename Library…", "Delete Library…", "Show in Folder"].contains(&label) => {
                Some((label, enabled))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_menu_of_a_user_defined_librarys_panel_renames_and_deletes_it() {
    let (mut app, dir) = one_and_two(&ROWS[0], "menu");
    let built_in = open_panel(&mut app, "swatches", "pastels");
    assert!(library_rows(&app, &built_in).is_empty());
    for command in ["ui.libraryPanel.rename", "ui.libraryPanel.delete", "ui.libraryPanel.reveal"] {
        let error = app.run(command, json!({"panel": built_in})).unwrap_err();
        assert!(error.contains("isn't a User Defined library"), "{command}: {error}");
    }
    let closed = panel_id("swatches", "user/One.vcswatches");
    let error = app.run("ui.libraryPanel.delete", json!({"panel": closed})).unwrap_err();
    assert!(error.contains("isn't open"), "{error}");
    let one = open_panel(&mut app, "swatches", "user/One.vcswatches");
    // This app has no file manager.
    assert_eq!(library_rows(&app, &one), [("Rename Library…", true), ("Delete Library…", true), ("Show in Folder", false)]);

    app.run("ui.libraryPanel.rename", json!({"panel": one})).unwrap();
    let asked = open_dialogs(&app).pop().unwrap();
    assert_eq!(asked.fields.as_ref().map(|f| f["name"].clone()), Some(json!("One")));
    answer_dialog(&mut app, asked.id, &[("name", json!("two"))], true);
    assert_eq!(listed(&app, &ROWS[0]), ["One", "Two"], "a taken name is refused");
    answer_dialog(&mut app, asked.id, &[("name", json!("Brand"))], true);
    assert_eq!(listed(&app, &ROWS[0]), ["Brand", "Two"]);

    let brand = panel_id("swatches", "user/Brand.vcswatches");
    let brand_bytes = std::fs::read(dir.join("Brand.vcswatches")).unwrap();
    let mut panel = Panel::new(app, draw);
    panel.app().run("ui.libraryPanel.delete", json!({"panel": brand})).unwrap();
    panel.frame();
    panel.click("OK");
    assert_eq!(listed(&panel.app(), &ROWS[0]), ["Two"]);
    assert!(!is_open(&panel.app().ui, &brand));

    // Another program saves other contents under the name while the question is open, and they are listed
    // before OK: the question was about the earlier ones.
    let two = open_panel(&mut panel.app(), "swatches", "user/Two.vcswatches");
    panel.app().run("ui.libraryPanel.delete", json!({"panel": two})).unwrap();
    panel.frame();
    std::fs::write(dir.join("Two.vcswatches"), &brand_bytes).unwrap();
    panel.app().run("swatch.library.list", json!({})).unwrap();
    panel.click("OK");
    assert_eq!(std::fs::read(dir.join("Two.vcswatches")).unwrap(), brand_bytes);
    assert!(is_open(&panel.app().ui, &two));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn managing_libraries_needs_a_user_library_folder() {
    for row in &ROWS {
        let (mut app, dir) = one_and_two(row, "folder");
        let k = kind(row.kind).unwrap();
        let under = |app: &VectorcraftApp| crate::menus::enabled(app, k.manage);
        assert!(under(&app), "{}", row.kind);
        (row.set_user_dir)(&mut app.session, None);
        assert!(!under(&app), "{}", row.kind);
        assert_eq!(app.run(k.manage, json!({})), Err::<Value, _>("no user library folder here".to_string()), "{}", row.kind);
        assert!(open_dialogs(&app).is_empty(), "{}", row.kind);
        let _ = std::fs::remove_dir_all(dir);
    }
}
