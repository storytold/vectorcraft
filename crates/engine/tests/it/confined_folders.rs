//! A folder preference that a caller confined to automation roots set stays confined in later
//! sessions, which read the saved preferences without roots in force.

use std::path::Path;
use std::sync::Mutex;

use serde_json::{Value, json};
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_engine::{Prefs, Session};
use vectorcraft_plugins::{registry, wat as tpl};
use vectorcraft_testkit::TempDir;

/// The font folders and the plug-in folder last loaded are kept for the whole process.
static LOCK: Mutex<()> = Mutex::new(());

fn set(s: &mut Session, key: &str, value: &str) {
    s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
}

/// Sets `key` to `folder` as a client confined to `root` does.
fn set_confined(s: &mut Session, root: &Path, key: &str, folder: &str) {
    let roots = AutomationRoots::new(&[root], &[]).unwrap();
    confine(roots.as_ref(), || set(s, key, folder));
}

/// The session after a restart with the preferences saved as `saved`: the folders the session
/// before it used are forgotten first, as they are when its process ends.
fn restarted(saved: Value) -> Session {
    let saved = Prefs::from_saved(saved.as_object().unwrap()).0;
    let mut last = Session::new();
    last.apply_prefs(saved.clone());
    for key in ["fontsFolder", "pluginsFolder"] {
        set(&mut last, key, "");
    }
    for plugin in registry::list().iter().filter(|p| p.id().starts_with("test.confined.")) {
        registry::remove(plugin.id());
    }
    let mut next = Session::new();
    next.apply_prefs(saved);
    next
}

fn plugin(id: &str) -> Vec<u8> {
    wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()
}

/// After a restart, links in a fonts folder that a confined client set still give no font from
/// outside it. A folder set without roots follows them, as before.
#[cfg(unix)]
#[test]
fn a_fonts_folder_a_confined_client_set_follows_no_link_out_after_a_restart() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-fonts-restart");
    let (root, fonts, outside) = (dir.join("in"), dir.join("in").join("fonts"), dir.join("out"));
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(fonts.join("Own.ttf"), vectorcraft_testkit::fonts::renamed("Inside Sans 3")).unwrap();
    std::fs::write(outside.join("Other.ttf"), vectorcraft_testkit::fonts::renamed("Elsewhere S 3")).unwrap();
    std::os::unix::fs::symlink(outside.join("Other.ttf"), fonts.join("Link.ttf")).unwrap();
    let folder = fonts.to_string_lossy().into_owned();
    // Whether the font in the folder and the one a link in it leads to are listed.
    let listed = || {
        let families = vectorcraft_text::FontDb::global().family_list();
        ["Inside Sans 3", "Elsewhere S 3"].map(|f| families.iter().any(|x| x == f))
    };

    let mut s = Session::new();
    set_confined(&mut s, &root, "fontsFolder", &folder);
    assert_eq!(listed(), [true, false], "confined when it is set");
    // The person changes another preference: the folder stays the client's.
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 3})).unwrap();
    let mut next = restarted(s.prefs.to_json());
    assert_eq!(listed(), [true, false], "confined after a restart");
    let again = restarted(next.prefs.to_json());
    assert_eq!(listed(), [true, false], "and after the next one");
    assert_eq!(again.prefs.fonts_folder, folder);

    // The person's batch sets the folder again, then fails: the folder is the client's, as before it.
    next.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "fontsFolder", "value": ""}},
        {"command": "prefs.set", "params": {"key": "fontsFolder", "value": folder}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    next.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(listed(), [true, false], "confined after a failed batch");

    // The person clears the folder and sets it again: it is theirs, now and after a restart.
    set(&mut next, "fontsFolder", "");
    set(&mut next, "fontsFolder", &folder);
    assert_eq!(listed(), [true, true], "a folder set without roots follows its links");
    let mut last = restarted(next.prefs.to_json());
    assert_eq!(listed(), [true, true], "after a restart too");
    set(&mut last, "fontsFolder", "");
}

/// The font folders are the whole process's, so another session can set the same folder: a confined
/// client's stops its links out of it from being followed, and the person's follows them again.
#[cfg(unix)]
#[test]
fn the_same_fonts_folder_set_by_another_session_follows_its_links_as_that_session_may() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-fonts-same");
    let (root, fonts, outside) = (dir.join("in"), dir.join("in").join("fonts"), dir.join("out"));
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("Other.ttf"), vectorcraft_testkit::fonts::renamed("Shared Face 3")).unwrap();
    std::os::unix::fs::symlink(outside.join("Other.ttf"), fonts.join("Link.ttf")).unwrap();
    let folder = fonts.to_string_lossy().into_owned();
    let listed = || vectorcraft_text::FontDb::global().family_list().iter().any(|family| family == "Shared Face 3");

    let (mut person, mut client, mut other) = (Session::new(), Session::new(), Session::new());
    set(&mut person, "fontsFolder", &folder);
    assert!(listed(), "the person's folder follows its links");
    set_confined(&mut client, &root, "fontsFolder", &folder);
    assert!(!listed(), "the client's does not");
    set(&mut other, "fontsFolder", &folder);
    assert!(listed(), "the person set it again in another window");
    set(&mut other, "fontsFolder", "");
}

/// After a restart, a link in a plug-in folder that a confined client set still loads no plug-in
/// from outside it, at startup and when the person reloads the folder. A folder set without roots
/// follows it, as before.
#[cfg(unix)]
#[test]
fn a_plugins_folder_a_confined_client_set_follows_no_link_out_after_a_restart() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-plugins-restart");
    let (root, folder, outside) = (dir.join("in"), dir.join("in").join("plugins"), dir.join("out"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let (own, other) = ("test.confined.own", "test.confined.other");
    std::fs::write(folder.join("own.wasm"), plugin(own)).unwrap();
    std::fs::write(outside.join("other.wasm"), plugin(other)).unwrap();
    std::os::unix::fs::symlink(outside.join("other.wasm"), folder.join("link.wasm")).unwrap();
    let folder = folder.to_string_lossy().into_owned();
    let installed = || [own, other].map(|id| registry::get(id).is_some());

    let mut s = Session::new();
    set_confined(&mut s, &root, "pluginsFolder", &folder);
    assert_eq!(installed(), [true, false], "confined when it is set");
    let mut next = restarted(s.prefs.to_json());
    assert_eq!(installed(), [true, false], "confined after a restart");
    next.execute("plugin.reload", &json!({})).unwrap();
    assert_eq!(installed(), [true, false], "and when the person reloads it");
    let wider = AutomationRoots::new(&[&dir], &[]).unwrap();
    confine(wider.as_ref(), || next.execute("plugin.reload", &json!({}))).unwrap();
    assert_eq!(installed(), [true, false], "and under roots that hold the file the link leads to");
    // The same folder under other names, loaded by the person and under the wider roots, then its
    // failed file on its own.
    let alias = dir.join("alias");
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    for name in [root.join("..").join("in").join("plugins"), alias] {
        for roots in [None, wider.as_ref()] {
            confine(roots, || next.execute("plugin.reload", &json!({"path": name}))).unwrap();
            assert_eq!(installed(), [true, false], "loaded as {}", name.display());
            confine(roots, || next.execute("plugin.retry", &json!({}))).unwrap();
            assert_eq!(installed(), [true, false], "retried in {}", name.display());
        }
    }

    set(&mut next, "pluginsFolder", "");
    set(&mut next, "pluginsFolder", &folder);
    assert_eq!(installed(), [true, true], "a folder set without roots follows its links");
    let mut last = restarted(next.prefs.to_json());
    assert_eq!(installed(), [true, true], "after a restart too");
    set(&mut last, "pluginsFolder", "");
    for id in [own, other] {
        registry::remove(id);
    }
}

/// The saved plug-in folder's path is a link that now leads to another folder: a confined client
/// can't load that folder under its own name either, as the preference leads to it.
#[cfg(unix)]
#[test]
fn a_confined_client_does_not_load_the_folder_a_saved_link_now_leads_to() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-link-moved");
    let base = std::fs::canonicalize(&*dir).unwrap();
    let (first, second, link) = (base.join("first"), base.join("second"), base.join("link"));
    for folder in [&first, &second] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let id = "test.confined.relinked";
    std::fs::write(second.join("relinked.wasm"), plugin(id)).unwrap();
    std::os::unix::fs::symlink(&first, &link).unwrap();

    let mut s = Session::new();
    set_confined(&mut s, &base, "pluginsFolder", &link.to_string_lossy());
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&second, &link).unwrap();
    let roots = AutomationRoots::new(&[&base], &[]).unwrap();
    for name in [&link, &second] {
        let loaded = confine(roots.as_ref(), || s.execute("plugin.reload", &json!({"path": name})));
        assert!(loaded.is_err(), "loaded as {}", name.display());
        assert!(registry::get(id).is_none(), "{}", name.display());
    }
    set(&mut s, "pluginsFolder", "");
}

/// A confined client that loads a plug-in folder while the saved one is outside its roots can't have
/// the two compared: links in the folder are not followed out of it. Under roots that hold both
/// folders they are compared, and a link to a file inside the roots is followed.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_compared_with_the_saved_one_follows_no_link_out() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-folder-uncompared");
    let base = std::fs::canonicalize(&*dir).unwrap();
    let (root, saved_root) = (base.join("in"), base.join("out"));
    let (mine, shelf, saved) = (root.join("mine"), root.join("shelf"), saved_root.join("saved"));
    for folder in [&mine, &shelf, &saved] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let (own, other) = ("test.confined.mine", "test.confined.shelf");
    std::fs::write(mine.join("own.wasm"), plugin(own)).unwrap();
    std::fs::write(shelf.join("other.wasm"), plugin(other)).unwrap();
    std::os::unix::fs::symlink(shelf.join("other.wasm"), mine.join("link.wasm")).unwrap();
    let installed = || [own, other].map(|id| registry::get(id).is_some());

    let mut s = Session::new();
    set_confined(&mut s, &saved_root, "pluginsFolder", &saved.to_string_lossy());
    let mut reload = |root: &Path| {
        let roots = AutomationRoots::new(&[root], &[]).unwrap();
        confine(roots.as_ref(), || s.execute("plugin.reload", &json!({"path": mine}))).unwrap();
    };
    reload(&root);
    assert_eq!(installed(), [true, false], "the saved folder is outside the roots");
    reload(&base);
    assert_eq!(installed(), [true, true], "the saved folder is another one inside the roots");
    set(&mut s, "pluginsFolder", "");
    for id in [own, other] {
        registry::remove(id);
    }
}

/// A folder a confined client set is not read in a later session once its path leads to another
/// place than when it was set. Preferences saved without the record of who set a folder, as earlier
/// versions saved them, load and read it.
#[test]
fn a_folder_a_confined_client_set_is_not_read_once_it_is_elsewhere() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-folder-moved");
    let (root, folder, outside) = (dir.join("in"), dir.join("in").join("shared"), dir.join("out"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let id = "test.confined.moved";
    std::fs::write(folder.join("moved.wasm"), plugin(id)).unwrap();
    let text = folder.to_string_lossy().into_owned();
    let read = || (vectorcraft_text::user_font_dirs() == [folder.clone()], registry::get(id).is_some());

    let mut s = Session::new();
    for key in ["fontsFolder", "pluginsFolder"] {
        set_confined(&mut s, &root, key, &text);
    }
    let saved = s.prefs.to_json();
    restarted(saved.clone());
    assert_eq!(read(), (true, true), "where it was, it is read");

    // The folder was found elsewhere when it was set, as when a link has taken its place since.
    let mut moved = saved.clone();
    for record in ["fontsFolderConfined", "pluginsFolderConfined"] {
        moved[record]["real"] = json!(std::fs::canonicalize(&outside).unwrap());
    }
    let mut kept = restarted(moved);
    assert_eq!(read(), (false, false), "elsewhere, it is not read");
    let mut names = vec![root.join("..").join("in").join("shared").to_string_lossy().into_owned()];
    if cfg!(windows) {
        names.extend([text.to_uppercase(), text.replace('\\', "/")]);
    }
    for name in names {
        assert!(kept.execute("plugin.reload", &json!({"path": name})).is_err(), "nor when it is loaded as {name}");
        assert_eq!(read(), (false, false), "{name}");
    }
    assert_eq!((kept.prefs.fonts_folder.as_str(), kept.prefs.plugins_folder.as_str()), (text.as_str(), text.as_str()), "the preferences stay");

    let mut older = saved;
    for record in ["fontsFolderConfined", "pluginsFolderConfined"] {
        assert!(older.as_object_mut().unwrap().remove(record).is_some(), "{record} is saved");
    }
    let mut last = restarted(older);
    assert_eq!(read(), (true, true), "without the record, it is read as before");
    for key in ["fontsFolder", "pluginsFolder"] {
        set(&mut last, key, "");
    }
    registry::remove(id);
}

/// `prefs.get` leaves out the record of who set a folder, and `prefs.set` can't set it.
#[test]
fn no_request_sees_or_sets_the_record_of_who_set_a_folder() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-folder-record");
    let folder = dir.join("fonts");
    std::fs::create_dir_all(&folder).unwrap();
    let mut s = Session::new();
    set_confined(&mut s, &dir, "fontsFolder", &folder.to_string_lossy());
    assert!(s.prefs.fonts_folder_confined.is_some());
    let prefs = s.execute("prefs.get", &json!({})).unwrap()["prefs"].clone();
    assert_eq!((prefs.get("fontsFolder"), prefs.get("fontsFolderConfined")), (Some(&json!(folder)), None));
    let e = s.execute("prefs.set", &json!({"key": "fontsFolderConfined", "value": null})).unwrap_err().to_string();
    assert!(e.contains("fontsFolderConfined"), "{e}");
    assert!(s.prefs.fonts_folder_confined.is_some());
    set(&mut s, "fontsFolder", "");
    assert_eq!(s.prefs.to_json()["fontsFolderConfined"], json!({"folder": "", "real": "", "lifted": true}), "lifted with the folder");
}

/// A saved record about another folder than the saved preference, as when two windows saved one
/// each, does not say who chose the folder, and neither does a record that can't be read: the folder
/// isn't read until it is set again.
#[test]
fn a_folder_saved_with_another_folders_record_is_not_read() {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("confined-folder-other-record");
    let folder = dir.join("shared");
    std::fs::create_dir_all(&folder).unwrap();
    let id = "test.confined.record";
    std::fs::write(folder.join("record.wasm"), plugin(id)).unwrap();
    let text = folder.to_string_lossy().into_owned();
    let read = || (vectorcraft_text::user_font_dirs() == [folder.clone()], registry::get(id).is_some());

    let mut s = Session::new();
    for key in ["fontsFolder", "pluginsFolder"] {
        set_confined(&mut s, &dir, key, &text);
    }
    let saved = s.prefs.to_json();
    let with_record = |record: Value| {
        let mut saved = saved.clone();
        for key in ["fontsFolderConfined", "pluginsFolderConfined"] {
            saved[key] = record.clone();
        }
        restarted(saved)
    };
    for damaged in [json!("own"), json!({"folder": text, "real": 5})] {
        let kept = with_record(damaged.clone());
        assert_eq!(read(), (false, false), "a record that can't be read: {damaged}");
        assert_eq!(kept.prefs.fonts_folder, text, "{damaged}");
        assert_eq!(kept.prefs.plugins_folder, text, "{damaged}");
    }
    let next = with_record(json!({"folder": dir.join("own"), "real": "", "lifted": true}));
    assert_eq!(read(), (false, false), "a record about another folder");
    let mut next = restarted(next.prefs.to_json());
    assert_eq!(read(), (false, false), "and after the next start");

    for key in ["fontsFolder", "pluginsFolder"] {
        set(&mut next, key, "");
        set(&mut next, key, &text);
    }
    assert_eq!(read(), (true, true), "set again, it is read");
    let mut last = restarted(next.prefs.to_json());
    assert_eq!(read(), (true, true), "after a restart too");
    for key in ["fontsFolder", "pluginsFolder"] {
        set(&mut last, key, "");
    }
    registry::remove(id);
}
