//! The preferences commands under automation roots: a confined request sees a folder preference and
//! an export preset's folder only inside its read roots.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cmd::fileio::ScreenExportPreset;
use crate::file_access::{AutomationRoots, confine};
use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn text(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

/// A fresh scratch folder for one test, with the folders `in` and `out`.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-prefs-roots-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["in", "out"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    dir
}

/// The folder preferences that name the folder outside the read root.
const OUTSIDE: [&str; 3] = ["pluginsFolder", "scratchPrimary", "templatesFolder"];

/// A session whose folder preferences name `inside` (fonts, and the Data Recovery folder with
/// spaces around it) and `outside` (the [`OUTSIDE`] ones, the Templates folder with spaces around
/// it), with a scratch disk choice and an export preset kept with each folder.
fn session(inside: &str, outside: &str) -> Session {
    let mut s = Session::new();
    s.prefs.fonts_folder = inside.to_string();
    s.prefs.recovery_folder = format!(" {inside} ");
    s.prefs.plugins_folder = outside.to_string();
    s.prefs.scratch_primary = outside.to_string();
    s.prefs.scratch_secondary = "None".to_string();
    s.prefs.templates_folder = format!(" {outside} ");
    for (name, folder) in [("Inside", inside), ("Outside", outside)] {
        let settings = json!({"formats": [{"format": "svg"}], "folder": folder});
        s.prefs.screen_export_presets.push(ScreenExportPreset { name: name.into(), settings: settings.as_object().cloned().unwrap_or_default() });
    }
    s
}

/// Does a string anywhere in `v` hold `path`?
fn holds(v: &Value, path: &str) -> bool {
    v.to_string().contains(&path.replace('\\', "\\\\"))
}

/// The place recorded with a folder a confined caller sets is the one its roots allowed, also when
/// a link has taken the folder's place since they were asked.
#[cfg(unix)]
#[test]
fn the_recorded_place_of_a_folder_is_the_one_the_roots_allowed() {
    let base = folder("recorded");
    let shared = base.join("in").join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let real = std::fs::canonicalize(&shared).unwrap();
    let roots = AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let before = Prefs::default();
    let mut next = Prefs { fonts_folder: text(&shared), plugins_folder: text(&shared), ..Prefs::default() };
    confine(roots.as_ref(), || {
        let (refused, allowed) = before.keep_folders(&mut next);
        assert!(refused.is_empty(), "{refused:?}");
        std::fs::remove_dir(&shared).unwrap();
        std::os::unix::fs::symlink(base.join("out"), &shared).unwrap();
        before.note_confined_folders(&mut next, &allowed);
    });
    let saved = next.to_json();
    for record in crate::cmd::prefscmds::CONFINED_FOLDERS {
        assert_eq!(saved[record]["real"], json!(real), "{record}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A confined caller that loads another plug-in folder has the folder saved in the preferences
/// looked up only where its roots allow it.
#[test]
fn a_confined_plugin_reload_looks_up_no_saved_folder_outside_its_roots() {
    let _folder = super::plugins::PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let base = folder("lookups");
    let (mine, saved) = (base.join("in").join("mine"), base.join("out").join("saved"));
    for dir in [&mine, &saved] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let narrow = AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let wide = AutomationRoots::new(&[&base], &[]).unwrap();
    let mut s = Session::new();
    // Whether a reload of `mine` under `roots` looks up the saved folder, or a path in it.
    let mut looked_up = |place: &Path, real: &Path, roots| {
        s.prefs.plugins_folder = text(place);
        s.prefs.plugins_folder_confined = Some(ConfinedFolder::chosen(&text(place), Some(real)));
        crate::file_access::take_lookups();
        confine(roots, || run(&mut s, "plugin.reload", json!({"path": text(&mine)})));
        crate::file_access::take_lookups().iter().any(|p| p.components().any(|c| c.as_os_str() == "saved"))
    };
    let real = std::fs::canonicalize(&saved).unwrap();
    assert!(!looked_up(&saved, &real, narrow.as_ref()), "a saved folder outside the roots is not looked up");
    assert!(looked_up(&saved, &real, wide.as_ref()), "one inside them is");
    assert!(looked_up(&saved, &real, None), "and any one is without roots");

    // A path inside the roots that a link now leads out of them.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(base.join("out"), base.join("in").join("door")).unwrap();
        let through = std::fs::canonicalize(base.join("in")).unwrap().join("door").join("saved");
        assert!(!looked_up(&through, &through, narrow.as_ref()), "a saved path is not followed out of the roots");
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn prefs_commands_leave_out_folders_outside_the_read_root() {
    // `prefs.set` and `prefs.reset` load the Additional Plug-ins Folder this session names.
    let _folder = super::plugins::PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let base = folder("get");
    let (inside, outside) = (text(&base.join("in").join("fonts")), text(&base.join("out")));
    let roots = AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let mut s = session(&inside, &outside);

    let all = confine(roots.as_ref(), || run(&mut s, "prefs.get", json!({})));
    let prefs = &all["prefs"];
    assert_eq!(prefs["fontsFolder"], json!(inside), "a folder inside the root is shown");
    assert_eq!(prefs["recoveryFolder"], json!(format!(" {inside} ")), "checked without the spaces, shown as kept");
    assert_eq!(prefs["scratchSecondary"], json!("None"), "a scratch disk choice is shown");
    for key in OUTSIDE {
        assert_eq!(prefs[key], Value::Null, "{key}: {all}");
    }
    let presets = prefs["screenExportPresets"].as_array().unwrap();
    assert_eq!(presets[0]["settings"]["folder"], json!(inside));
    assert_eq!(presets[1]["name"], json!("Outside"), "the preset stays");
    assert!(presets[1]["settings"].get("folder").is_none(), "{all}");
    assert!(!holds(&all, &outside), "{all}");

    for key in OUTSIDE {
        let one = confine(roots.as_ref(), || run(&mut s, "prefs.get", json!({"key": key})));
        assert_eq!(one, Value::Null, "{key}");
    }
    assert_eq!(confine(roots.as_ref(), || run(&mut s, "prefs.get", json!({"key": "fontsFolder"}))), json!(inside));

    let list = confine(roots.as_ref(), || run(&mut s, "prefs.list", json!({})));
    assert!(!holds(&list, &outside), "{list}");
    let row = |key: &str| list.as_array().unwrap().iter().find(|r| r["key"] == key).cloned().unwrap();
    assert_eq!(row("fontsFolder")["value"], json!(inside));
    assert_eq!(row("pluginsFolder")["value"], Value::Null);
    assert_eq!(row("pluginsFolder")["kind"], json!("text"), "the row stays");

    // A request that sets another preference, or resets a category without folders.
    let set = confine(roots.as_ref(), || run(&mut s, "prefs.set", json!({"values": {"keyboardIncrement": 2, "pluginsFolder": outside}})));
    assert_eq!(set, json!({"keyboardIncrement": 2.0, "pluginsFolder": null}), "a folder kept as it was is left out too");
    let reset = confine(roots.as_ref(), || run(&mut s, "prefs.reset", json!({"category": "General"})));
    assert!(!holds(&reset, &outside), "{reset}");
    assert_eq!(reset["prefs"]["fontsFolder"], json!(inside));

    // Unconfined and with only a write root.
    let all = run(&mut s, "prefs.get", json!({}));
    assert_eq!(all["prefs"]["pluginsFolder"], json!(outside), "unconfined, the folder is shown");
    assert_eq!(all["prefs"]["screenExportPresets"][1]["settings"]["folder"], json!(outside));
    let write_only = AutomationRoots::new(&[], &[&base.join("in")]).unwrap();
    let all = confine(write_only.as_ref(), || run(&mut s, "prefs.get", json!({})));
    assert_eq!(all["prefs"]["fontsFolder"], Value::Null, "without a read root no folder is shown");
    assert_eq!(all["prefs"]["recoveryFolder"], Value::Null);
    assert_eq!(s.prefs.plugins_folder, outside, "the preferences are unchanged");
    let _ = std::fs::remove_dir_all(&base);
}
