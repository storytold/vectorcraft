//! The preferences commands under automation roots: a confined request sees a folder preference and
//! an export preset's folder only inside its read roots.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::file_access::{AutomationRoots, confine};
use crate::*;

include!("support/prefs_roots.rs");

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

/// A folder kept to roots of its own in a confined save has to lie inside both sets of roots, and a refused one leaves
/// every preference of the save as it was.
#[test]
fn a_folder_with_roots_of_its_own_keeps_to_the_callers_too() {
    let base = folder("two-scopes");
    let dirs = ["callers", "own", "both"].map(|name| base.join("in").join(name));
    for dir in &dirs {
        std::fs::create_dir_all(dir).unwrap();
    }
    let [callers, own, both] = &dirs;
    let caller_roots = AutomationRoots::new(&[callers, both], &[]).unwrap();
    let own_roots = AutomationRoots::new(&[own, both], &[]).unwrap().unwrap();
    let mut s = Session::new();
    let before = s.prefs.to_json();
    let mut save = |dir: &Path| {
        let params = json!({"values": {"fontsFolder": text(dir), "showToolTips": false}});
        let saved = confine(caller_roots.as_ref(), || {
            crate::cmd::prefscmds::with_folder_roots(own_roots.clone(), vec!["fontsFolder"], || s.execute("prefs.set", &params))
        });
        (saved.is_ok(), s.prefs.to_json())
    };
    for dir in [callers, own] {
        assert_eq!(save(dir), (false, before.clone()), "{}", dir.display());
    }
    let (saved, prefs) = save(both);
    assert_eq!((saved, &prefs["fontsFolder"], &prefs["showToolTips"]), (true, &json!(text(both)), &json!(false)));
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
