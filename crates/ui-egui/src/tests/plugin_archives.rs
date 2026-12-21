//! Install Plug-in… with the Look Inside .zip Archives preference (#13034): the picker offers `.zip` files only
//! while the preference is on, and an archive with several plug-ins asks which one to install
//! (dialog `pluginArchive`).

use craft::ui::dialog::{StackDialog as _, dialog_id};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::{permissions, registry, wat as tpl};

use crate::VectorcraftApp;
use crate::dialogs::plugin_archive::{KEY, PluginArchive};
use crate::tests::panel_harness::Panel;

/// A filter plug-in module with id `id`.
fn module(id: &str) -> Vec<u8> {
    wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()
}

/// Writes a `.zip` archive of the plug-ins `ids`, as `<id>.wasm` in folder `sub/`, beside a text file → its path.
fn archive(name: &str, ids: &[&str]) -> String {
    let mut zip = craft_zip::Writer::new();
    zip.add("readme.txt", b"notes", craft_zip::Compression::Stored).unwrap();
    for id in ids {
        zip.add(&format!("sub/{id}.wasm"), &module(id), craft_zip::Compression::Stored).unwrap();
    }
    let path = std::env::temp_dir().join(format!("vc-ui-plugin-zip-{}-{name}", std::process::id()));
    std::fs::write(&path, zip.finish().unwrap()).unwrap();
    path.display().to_string()
}

/// The window's dialog host and the pump, as a frame of the app runs them.
fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    crate::dialogs::plugin_archive::pump(app, ui.ctx());
}

/// An app with a document and the Look Inside .zip Archives preference set to `on`.
fn app(on: bool) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("prefs.set", json!({"key": "pluginZipArchives", "value": on})).unwrap();
    app
}

fn archive_open(panel: &Panel) -> bool {
    panel.app().dialogs().is_some_and(|d| d.with(|host| host.is_open::<PluginArchive>()))
}

#[test]
fn the_install_picker_offers_zip_files_only_while_the_preference_is_on() {
    assert!(!crate::io::plugin_exts(&app(false)).contains(&"zip"));
    let on = crate::io::plugin_exts(&app(true));
    assert!(on.contains(&"zip") && on.contains(&"wasm") && on.contains(&"vcplugin"), "{on:?}");
}

/// An archive with two plug-ins opens the dialog listing both and not its other files; Install installs only the
/// plug-in picked.
#[test]
fn an_archive_with_several_plugins_asks_which_and_installs_the_one_picked() {
    let (a, b) = ("test.ui.zip.first", "test.ui.zip.second");
    let path = archive("pick.zip", &[a, b]);
    let mut panel = Panel::new(app(true), draw);
    let r = panel.app().run("ui.installPlugin", json!({ "path": path }));
    assert_eq!(r, Ok(json!({ "pending": KEY })));
    panel.frame();
    panel.frame();
    let (first, second) = (format!("{a}.wasm (sub)"), format!("{b}.wasm (sub)"));
    assert!(panel.shows(&first) && panel.shows(&second) && !panel.shows("readme.txt"));
    panel.click(&second);
    panel.click(tl!("Install"));
    panel.frame();
    std::fs::remove_file(&path).unwrap();
    assert!(!archive_open(&panel));
    assert!(registry::get(b).is_some() && registry::get(a).is_none(), "only the plug-in picked is installed");
    registry::remove(b);
}

/// The archive list escapes a bidirectional character while a click selects the original entry name.
#[test]
fn the_archive_list_escapes_bidirectional_characters_in_entry_labels() {
    let name = "sub\u{202E}/plug\u{202E}in.wasm";
    let label = r"plug\u{202E}in.wasm (sub\u{202E})";
    let mut panel = Panel::new(app(true), draw);
    crate::dialogs::plugin_archive::open(&mut panel.app(), json!({}), vec![name.into(), "other.wasm".into()], false).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows(label) && !panel.shows(name));
    panel.click(label);
    let fields = panel.app().dialogs().unwrap().with(|host| host.get::<PluginArchive>().and_then(|d| d.json_fields())).unwrap();
    assert_eq!(fields["entry"], name);
}

/// Long paths show distinct file names before the end of their shared folder.
#[test]
fn the_archive_list_shows_file_names_before_the_end_of_long_folders() {
    let max = permissions::MAX_SHOWN_FIELD;
    let folder = "é".repeat(max + 1);
    let entries = vec![format!("{folder}/first.wasm"), format!("{folder}/other.wasm")];
    let mut panel = Panel::new(app(true), draw);
    crate::dialogs::plugin_archive::open(&mut panel.app(), json!({}), entries, false).unwrap();
    panel.frame();
    panel.frame();
    for file in ["first.wasm", "other.wasm"] {
        let label = format!("{file} (…{})", "é".repeat(max - 1));
        assert!(panel.shows(&label), "{label}");
    }
}

/// A long root entry keeps the start of its file name and has no folder label.
#[test]
fn the_archive_list_shortens_a_long_root_file_name() {
    let prefix = "a".repeat(permissions::MAX_SHOWN_FIELD - 1);
    let mut panel = Panel::new(app(true), draw);
    let entries = vec![format!("{prefix}-plugin.wasm"), "other.wasm".into()];
    crate::dialogs::plugin_archive::open(&mut panel.app(), json!({}), entries, false).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows(&format!("{prefix}…")));
}

/// A shortened row exposes its full escaped path to screen readers.
#[test]
fn a_shortened_archive_row_describes_its_full_escaped_path() {
    let folder = "x".repeat(permissions::MAX_SHOWN_FIELD);
    let name = format!("sub\u{202E}/{folder}/plugin.wasm");
    let label = format!("plugin.wasm (…{})", "x".repeat(permissions::MAX_SHOWN_FIELD - 1));
    let expected = format!(r"sub\u{{202E}}/{folder}/plugin.wasm");
    let mut panel = Panel::new(app(true), draw);
    crate::dialogs::plugin_archive::open(&mut panel.app(), json!({}), vec![name, "other.wasm".into()], false).unwrap();
    panel.frame();
    panel.frame();
    let description = panel.description(&label).unwrap_or_default();
    assert!(description.contains(&expected), "{description}");
}

/// Repeated labels put the number after the file name and select the original entries in list order.
#[test]
fn the_archive_list_numbers_repeated_entry_labels() {
    let folder = "i".repeat(permissions::MAX_SHOWN_FIELD);
    let entries: Vec<_> = ["first", "second", "third"].map(|prefix| format!("{prefix}/{folder}/plugin.wasm")).into();
    let folder_label = format!("(…{})", "i".repeat(permissions::MAX_SHOWN_FIELD - 1));
    let mut panel = Panel::new(app(true), draw);
    crate::dialogs::plugin_archive::open(&mut panel.app(), json!({}), entries.clone(), false).unwrap();
    panel.frame();
    panel.frame();
    for (suffix, entry) in ["", " [2]", " [3]"].into_iter().zip(entries) {
        panel.click(&format!("plugin.wasm{suffix} {folder_label}"));
        let fields = panel.app().dialogs().unwrap().with(|host| host.get::<PluginArchive>().and_then(|d| d.json_fields())).unwrap();
        assert_eq!(fields["entry"], entry);
    }
}

/// A mismatched archive hash stops Install Plug-in before it opens the chooser or installs a plug-in.
#[test]
fn an_archive_with_a_mismatched_hash_installs_nothing_without_asking() {
    let (a, b) = ("test.ui.zip.hash.a", "test.ui.zip.hash.b");
    let path = archive("hash.zip", &[a, b]);
    let mut panel = Panel::new(app(true), draw);
    let r = panel.app().run("ui.installPlugin", json!({ "path": path, "archiveHash": "0".repeat(64) }));
    panel.frame();
    panel.frame();
    std::fs::remove_file(&path).unwrap();
    let error = r.unwrap_err();
    assert!(error.contains("does not have the SHA-256 `archiveHash` gives: nothing was installed"), "{error}");
    assert!(!archive_open(&panel));
    assert!(registry::get(a).is_none() && registry::get(b).is_none());
}

/// Install reads the archive again in the read roots of the request that opened the dialog: an archive replaced by a
/// link to one outside them while the dialog was open installs nothing.
#[cfg(unix)]
#[test]
fn install_keeps_the_read_roots_of_the_request_that_asked() {
    let (a, b) = ("test.ui.zip.roots.a", "test.ui.zip.roots.b");
    let base = std::env::temp_dir().join(format!("vc-ui-plugin-zip-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let inside = base.join("in").join("pick.zip");
    std::fs::rename(archive("roots-in.zip", &[a, b]), &inside).unwrap();
    let outside = archive("roots-out.zip", &[a, b]);
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let mut panel = Panel::new(app(true), draw);
    let path = inside.display().to_string();
    let r = vectorcraft_engine::file_access::confine(roots.as_ref(), || panel.app().run("ui.installPlugin", json!({ "path": path })));
    assert_eq!(r, Ok(json!({ "pending": KEY })));
    std::fs::remove_file(&inside).unwrap();
    std::os::unix::fs::symlink(&outside, &inside).unwrap();
    panel.frame();
    panel.frame();
    panel.click(&format!("{a}.wasm (sub)"));
    panel.click(tl!("Install"));
    panel.frame();
    std::fs::remove_dir_all(&base).unwrap();
    std::fs::remove_file(&outside).unwrap();
    assert!(!archive_open(&panel));
    assert!(registry::get(a).is_none(), "the archive outside the read roots is not read");
}

/// An archive rewritten while the dialog is open installs nothing, even when it still lists the plug-in picked.
#[test]
fn an_archive_changed_while_the_dialog_is_open_installs_nothing() {
    let (a, b, c) = ("test.ui.zip.changed.a", "test.ui.zip.changed.b", "test.ui.zip.changed.c");
    let path = archive("changed.zip", &[a, b]);
    let mut panel = Panel::new(app(true), draw);
    panel.app().run("ui.installPlugin", json!({ "path": path })).unwrap();
    std::fs::rename(archive("changed-new.zip", &[a, b, c]), &path).unwrap();
    panel.frame();
    panel.frame();
    panel.click(&format!("{a}.wasm (sub)"));
    panel.click(tl!("Install"));
    panel.frame();
    std::fs::remove_file(&path).unwrap();
    assert!(!archive_open(&panel));
    assert!(registry::get(a).is_none(), "the archive picked from is not the one now at the path");
}

/// A one-plug-in archive changed after listing is refused on the direct install path.
#[test]
fn a_single_plugin_archive_changed_since_listing_installs_nothing() {
    let original = "test.ui.zip.listed";
    let replacement = "test.ui.zip.replacement";
    let path = archive("listed-single.zip", &[original]);
    let (entries, hash) = vectorcraft_engine::cmd::plugin::archive_plugins(&path).unwrap();
    archive("listed-single.zip", &[replacement]);
    let result = crate::io::install_listed_archive(&mut app(true), json!({ "path": path }), entries, hash);
    std::fs::remove_file(&path).unwrap();
    let installed = registry::get(replacement).is_some();
    registry::remove(replacement);
    assert!(result.is_err_and(|e| e.contains("`archiveHash`")));
    assert!(!installed);
}

/// An archive listed with no plug-ins cannot install a plug-in added before the direct install reads it again.
#[test]
fn an_empty_plugin_listing_cannot_install_a_replacement() {
    let added = "test.ui.zip.added";
    let path = archive("listed-empty.zip", &[]);
    let (entries, hash) = vectorcraft_engine::cmd::plugin::archive_plugins(&path).unwrap();
    assert!(entries.is_empty());
    archive("listed-empty.zip", &[added]);
    let result = crate::io::install_listed_archive(&mut app(true), json!({ "path": path }), entries, hash);
    std::fs::remove_file(&path).unwrap();
    let installed = registry::get(added).is_some();
    registry::remove(added);
    assert!(result.is_err_and(|e| e.contains("`archiveHash`")));
    assert!(!installed);
}

/// Cancel installs nothing, `entry` takes only a plug-in the archive lists, and an archive with one plug-in installs
/// it without asking.
#[test]
fn cancel_installs_nothing_and_one_plugin_installs_without_asking() {
    let (a, b, only) = ("test.ui.zip.cancel.a", "test.ui.zip.cancel.b", "test.ui.zip.only");
    let path = archive("cancel.zip", &[a, b]);
    let mut panel = Panel::new(app(true), draw);
    panel.app().run("ui.installPlugin", json!({ "path": path })).unwrap();
    panel.frame();
    let set = |panel: &Panel, value: Value| {
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(panel.ctx(), dialog_id(KEY), "entry", value))
    };
    assert!(set(&panel, json!("readme.txt")).is_err(), "not a plug-in of the archive");
    set(&panel, json!(format!("sub/{a}.wasm"))).unwrap();
    let fields = panel.app().dialogs().unwrap().with(|host| host.get::<PluginArchive>().and_then(|d| d.json_fields())).unwrap();
    assert_eq!(fields["entry"], format!("sub/{a}.wasm"));
    panel.click(tl!("Cancel"));
    panel.frame();
    std::fs::remove_file(&path).unwrap();
    assert!(!archive_open(&panel));
    assert!(registry::get(a).is_none() && registry::get(b).is_none(), "Cancel installs nothing");

    let single = archive("only.zip", &[only]);
    let r = panel.app().run("ui.installPlugin", json!({ "path": single }));
    std::fs::remove_file(&single).unwrap();
    assert_eq!(r.ok().and_then(|v| v["id"].as_str().map(str::to_string)).as_deref(), Some(only));
    assert!(!archive_open(&panel), "one plug-in is installed without asking");
    registry::remove(only);
}
