//! `File` and `Folder` in a script: their classes and names, reading inside the script's own folder,
//! the paths refused before anything is looked up, the read limits, writing in the run's temporary
//! folder, the script's data folder and what a person allowed in a file dialog, and the grants kept
//! for a script.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::file_access::script_probes;
use crate::*;

include!("support/script_io.rs");

#[test]
fn script_file_without_scope_cannot_probe_home() {
    let base = folder("home");
    let source = "var f = File('~/.ssh/id_test'); var g = new Folder('~');\n\
                  vc.log([f instanceof File, f.exists, f.open('r'), f.error, g.getFiles(), g.error, f.modified, f.length]);";
    let denied = json!([[true, false, false, "Script file access denied", null, "Script file access denied", null, 0]]);
    let before = script_probes();
    let r = Session::new().execute("script.run", &json!({"source": source})).unwrap();
    assert_eq!(r["log"], denied, "a script given as text reads nothing");
    assert_eq!(script_probes(), before, "nothing was looked up");
    // A script run from a file is held to its folder.
    let before = script_probes();
    assert_eq!(logged(&base, source), denied);
    assert_eq!(script_probes(), before, "the home folder lies outside the script's folder by its names alone");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn script_file_unc_rejected_before_lookup() {
    let base = folder("unc");
    let before = script_probes();
    let log = logged(
        &base,
        "var out = [];\n\
         var paths = ['\\\\\\\\host\\\\s\\\\x.txt', '//host/s/x.txt', '\\\\\\\\?\\\\C:\\\\x.txt', '\\\\\\\\.\\\\pipe\\\\x'];\n\
         for (var i = 0; i < paths.length; i++) { var f = new File(paths[i]); out.push(f.exists, f.open('r'), new Folder(paths[i]).getFiles()); }\n\
         vc.log(out);",
    );
    assert_eq!(log, json!([[false, false, null, false, false, null, false, false, null, false, false, null]]));
    if cfg!(windows) {
        assert_eq!(script_probes(), before, "no network or device path was looked up");
    } else {
        // Outside Windows the backslash forms are relative file names in the script's folder, and
        // `//host/s/x.txt` is an absolute path outside it.
        let before = script_probes();
        let log = logged(&base, "var f = new File('//host/s/x.txt'); vc.log([f.exists, f.open('r'), new Folder('//host/s/x.txt').getFiles()]);");
        assert_eq!(log, json!([[false, false, null]]));
        assert_eq!(script_probes(), before, "a path outside the script's folder was not looked up");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A file whose bytes fail to be written after it was opened for them has lost its old bytes, so the
/// failed run names it among the files that stay written.
#[test]
fn script_file_whose_write_fails_partway_is_named_as_written() {
    let base = folder("flushfails");
    let mut s = with_data(&base);
    let r = run_in(&mut s, &base, "var f = new File(Folder.userData.fsName + '/f.txt'); f.open('w'); f.write('old'); f.close(); vc.log(f.fsName);")
        .unwrap();
    let path = r["log"][0].as_str().unwrap().to_string();
    crate::script::files::FLUSH_WRITE_FAILS.set(u32::MAX);
    let r = run_in(&mut s, &base, "var f = new File(Folder.userData.fsName + '/f.txt'); f.open('e'); f.write('new'); f.close();");
    crate::script::files::FLUSH_WRITE_FAILS.set(0);
    let e = format!("{}", r.unwrap_err());
    assert!(e.split("these files stay written:").nth(1).is_some_and(|w| w.contains(&path)), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

/// `copy` reads its source under the rules for reading: a source that a link to a file outside the
/// script's places replaced after it was looked up is refused, and nothing is copied.
#[cfg(unix)]
#[test]
fn a_copy_whose_source_becomes_a_link_outside_copies_nothing() {
    let base = folder("copy-link");
    let mut s = with_data(&base);
    let secret = base.join("secret.txt");
    write(&secret, b"secret");
    crate::script::files::BEFORE_COPY_READ.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |_: &Path, source: &Path| {
            std::fs::remove_file(source).unwrap();
            std::os::unix::fs::symlink(&secret, source).unwrap();
        }));
    });
    let r = run_in(
        &mut s,
        &base,
        "var d = Folder.userData.fsName, a = new File(d + '/a.txt'); a.open('w'); a.write('mine'); a.close();\n\
         vc.log([a.copy(d + '/b.txt'), a.error, new File(d + '/b.txt').exists]);",
    )
    .unwrap();
    crate::script::files::BEFORE_COPY_READ.with(|h| h.borrow_mut().take());
    assert_eq!(r["log"], json!([[false, "Script file access denied", false]]));
    let _ = std::fs::remove_dir_all(base);
}

/// `copy` of a link whose target changes after it was looked up is refused, also when both files
/// are in the script's places.
#[cfg(unix)]
#[test]
fn a_copy_of_a_link_that_leads_elsewhere_after_it_was_looked_up_copies_nothing() {
    let base = folder("copy-relink");
    let mut s = with_data(&base);
    let first = run_in(
        &mut s,
        &base,
        "var d = Folder.userData.fsName;\n\
         ['a', 'c'].forEach(function (n) { var f = new File(d + '/' + n + '.txt'); f.open('w'); f.write(n); f.close(); });\n\
         vc.log(d);",
    )
    .unwrap();
    let data = PathBuf::from(first["log"][0].as_str().unwrap());
    std::os::unix::fs::symlink(data.join("a.txt"), data.join("link.txt")).unwrap();
    let other = data.join("c.txt");
    crate::script::files::BEFORE_COPY_READ.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |given: &Path, _: &Path| {
            std::fs::remove_file(given).unwrap();
            std::os::unix::fs::symlink(&other, given).unwrap();
        }));
    });
    let r = run_in(
        &mut s,
        &base,
        "var d = Folder.userData.fsName, l = new File(d + '/link.txt');\n\
         vc.log([l.copy(d + '/b.txt'), l.error, new File(d + '/b.txt').exists]);",
    )
    .unwrap();
    crate::script::files::BEFORE_COPY_READ.with(|h| h.borrow_mut().take());
    assert_eq!(r["log"], json!([[false, "Script file access denied", false]]));
    let _ = std::fs::remove_dir_all(base);
}

/// The grants file is written through a temporary file of its own, so a temporary file another
/// process left beside it, or one an earlier write left under the name this write takes first,
/// does not stop a change and is left where it is.
#[test]
fn a_grants_change_does_not_use_another_writers_temporary_file() {
    let base = folder("grants-part");
    let data = base.join("settings/Script Data");
    let grant = json!({"script": "/s.jsx", "sha256": "0", "code": [], "path": "/p", "write": false, "folder": false});
    write(&base.join("settings/Script Grants.json"), json!({"version": 1, "grants": [grant]}).to_string().as_bytes());
    std::fs::create_dir_all(base.join("settings/Script Grants.json.part/held")).unwrap();
    let next = crate::script::files::NEXT_PART.load(std::sync::atomic::Ordering::Relaxed);
    let left_behind: Vec<PathBuf> =
        (next..next + 8).map(|n| base.join(format!("settings/Script Grants.json.{}-{n}.part", std::process::id()))).collect();
    for p in &left_behind {
        write(p, b"earlier");
    }
    assert_eq!(crate::script::files::revoke_grants(&data, None, None).unwrap(), 1);
    let left: Value = serde_json::from_slice(&std::fs::read(base.join("settings/Script Grants.json")).unwrap()).unwrap();
    assert_eq!(left["grants"], json!([]));
    assert_eq!(left_behind.len(), 8);
    assert!(left_behind.iter().all(|p| std::fs::read(p).is_ok_and(|b| b == b"earlier")), "files this write did not make stay");
    let _ = std::fs::remove_dir_all(base);
}

/// A change to the grants file is not made when its lock cannot be taken.
#[test]
fn a_grants_change_without_its_lock_changes_nothing() {
    let base = folder("grants-lock");
    let data = base.join("settings/Script Data");
    let grant = json!({"script": "/s.jsx", "sha256": "0", "code": [], "path": "/p", "write": false, "folder": false});
    let text = json!({"version": 1, "grants": [grant]}).to_string();
    write(&base.join("settings/Script Grants.json"), text.as_bytes());
    std::fs::create_dir_all(base.join("settings/Script Grants.lock/held")).unwrap();
    assert!(crate::script::files::revoke_grants(&data, None, None).is_err());
    assert_eq!(std::fs::read_to_string(base.join("settings/Script Grants.json")).unwrap(), text);
    let _ = std::fs::remove_dir_all(base);
}

/// Reading and changing the grants file wait for a lock another handle holds only for a bounded
/// number of tries: then a listing and a change fail, with the file unchanged. A lock
/// released while it waits is taken.
#[test]
fn a_grants_change_waits_for_a_held_lock_a_bounded_number_of_tries() {
    use crate::script::files::{LOCK_TRIES, WHILE_GRANTS_LOCKED, revoke_grants, stored_grants};
    let base = folder("grants-lock-held");
    let data = base.join("settings/Script Data");
    let grant = json!({"script": "/s.jsx", "sha256": "0", "code": [], "path": "/p", "write": false, "folder": false});
    let text = json!({"version": 1, "grants": [grant]}).to_string();
    write(&base.join("settings/Script Grants.json"), text.as_bytes());
    let held = std::fs::File::options().create(true).truncate(false).read(true).write(true).open(base.join("settings/Script Grants.lock")).unwrap();
    held.lock().unwrap();
    let waits = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = waits.clone();
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || counted.set(counted.get() + 1))));
    let listed = stored_grants(&data);
    assert_eq!(listed.map_err(|e| e.kind()), Err(std::io::ErrorKind::TimedOut), "grants are not listed without the lock");
    assert_eq!(waits.get(), LOCK_TRIES - 1);
    waits.set(0);
    let refused = revoke_grants(&data, None, None);
    assert_eq!(refused.map_err(|e| e.kind()), Err(std::io::ErrorKind::TimedOut));
    assert_eq!(waits.get(), LOCK_TRIES - 1, "it waits between tries and gives up after the last");
    assert_eq!(std::fs::read_to_string(base.join("settings/Script Grants.json")).unwrap(), text);
    let mut released = Some(held);
    let counted = waits.clone();
    waits.set(0);
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || {
        counted.set(counted.get() + 1);
        drop(released.take());
    })));
    assert_eq!(revoke_grants(&data, None, None).unwrap(), 1, "a lock released while it waits is taken");
    assert_eq!(waits.get(), 1);
    WHILE_GRANTS_LOCKED.set(None);
    let _ = std::fs::remove_dir_all(base);
}

/// A grants lock that is dropped frees the grants file while a copy of its handle is open, as a
/// child process that is starting holds one: the next change takes the lock without waiting.
#[test]
fn a_dropped_grants_lock_frees_the_file_while_a_copy_of_its_handle_is_open() {
    use crate::script::files::{GRANTS_FILE, WHILE_GRANTS_LOCKED, lock_store, revoke_grants};
    let base = folder("grants-lock-copied");
    let data = base.join("settings/Script Data");
    let grant = json!({"script": "/s.jsx", "sha256": "0", "code": [], "path": "/p", "write": false, "folder": false});
    write(&base.join("settings").join(GRANTS_FILE), json!({"version": 1, "grants": [grant]}).to_string().as_bytes());
    let lock = lock_store(&base.join("settings").join(GRANTS_FILE)).unwrap();
    let copy = lock.file().try_clone().unwrap();
    drop(lock);
    let waits = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = waits.clone();
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || counted.set(counted.get() + 1))));
    let revoked = revoke_grants(&data, None, None);
    WHILE_GRANTS_LOCKED.set(None);
    assert_eq!(revoked.map_err(|e| e.kind()), Ok(1), "a dropped lock is free");
    assert_eq!(waits.get(), 0, "it is taken without waiting");
    drop(copy);
    let _ = std::fs::remove_dir_all(base);
}

/// A link put in place of the folder an alias goes in, after the alias's place was looked up, does
/// not leave a new link where it leads.
#[cfg(unix)]
#[test]
fn script_file_alias_is_not_left_behind_a_folder_replaced_by_a_link() {
    let base = folder("aliasrace");
    write(&base.join("main/keep.txt"), b"keep");
    let outside = base.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let mut s = with_data(&base);
    let to = outside.clone();
    crate::script::files::BEFORE_ALIAS_LINK.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |at: &Path| {
            let sub = at.parent().unwrap();
            std::fs::rename(sub, sub.with_file_name("moved")).unwrap();
            std::os::unix::fs::symlink(&to, sub).unwrap();
        }));
    });
    let r = run_in(
        &mut s,
        &base,
        "var d = Folder.userData.fsName; new Folder(d + '/sub').create(); var l = new File(d + '/sub/l'); vc.log([l.createAlias('keep.txt'), l.error]);",
    );
    crate::script::files::BEFORE_ALIAS_LINK.with(|h| h.borrow_mut().take());
    assert_eq!(r.unwrap()["log"], json!([[false, DENIED]]));
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "no link is left outside the script's places");
    let _ = std::fs::remove_dir_all(base);
}

/// A script's change to a file makes a batch forget the contents it noted for that file, also when
/// the file keeps its length, a renamed folder brings it, the file or its folder is renamed and given
/// its name back, or the script writes it by another name (hard link) or removes it. The notes of
/// other files stay.
#[test]
fn script_file_changes_forget_the_noted_contents() {
    use crate::file_access::{note_contents, with_written_contents, wrote_contents};

    let base = folder("noted");
    let mut s = with_data(&base);
    let r = run_in(&mut s, &base, "vc.log(Folder.userData.fsName);").unwrap();
    let d = PathBuf::from(r["log"][0].as_str().unwrap());
    for (what, script) in [
        ("copy", "vc.log(new File(d + '/other/image').copy(d + '/set/image'));"),
        ("write", "var f = new File(d + '/set/image'); vc.log(f.open('w') && f.write('two') && f.close());"),
        ("rename", "vc.log(new File(d + '/set/image').remove() && new File(d + '/set/second').rename('image'));"),
        ("length", "var f = new File(d + '/set/image'); f.length = 1; f.length = 3; vc.log(f.length === 3);"),
        ("folder rename", "vc.log(new Folder(d + '/set').rename('old') && new Folder(d + '/other').rename('set'));"),
        ("rename and back", "var f = new File(d + '/set/image'); vc.log(f.rename('away') && f.rename('image'));"),
        ("folder rename and back", "var f = new Folder(d + '/set'); vc.log(f.rename('old') && f.rename('set'));"),
        ("hard link", "var f = new File(d + '/linked/alias'); vc.log(f.open('w') && f.write('two') && f.close());"),
    ] {
        for name in ["set", "other", "old", "linked"] {
            let _ = std::fs::remove_dir_all(d.join(name));
        }
        write(&d.join("set/image"), b"one");
        std::fs::create_dir(d.join("linked")).unwrap();
        std::fs::hard_link(d.join("set/image"), d.join("linked/alias")).unwrap();
        write(&d.join("set/second"), b"two");
        write(&d.join("other/image"), b"two");
        write(&d.join("kept"), b"one");
        let (image, kept) = (d.join("set/image"), d.join("kept"));
        let (image_path, kept_path) = (image.to_str().unwrap(), kept.to_str().unwrap());
        with_written_contents(|| {
            note_contents(image_path, b"one");
            note_contents(kept_path, b"one");
            let r = run_in(&mut s, &base, &format!("var d = Folder.userData.fsName; {script}")).unwrap();
            assert_eq!(r["log"], json!([true]), "{what}: {r}");
            assert_eq!(std::fs::metadata(&image).unwrap().len(), 3, "{what}");
            assert!(!wrote_contents(image_path, b"one"), "{what}");
            assert!(wrote_contents(kept_path, b"one"), "{what}");
        });
    }
    // A file or folder that the script removes or renames is gone when its notes are dropped.
    for (what, script) in [
        ("remove", "vc.log(new File(d + '/set/image').remove());"),
        ("rename away", "vc.log(new File(d + '/set/image').rename('gone'));"),
        ("folder rename away", "vc.log(new Folder(d + '/set').rename('gone'));"),
    ] {
        for name in ["set", "gone"] {
            let _ = std::fs::remove_dir_all(d.join(name));
        }
        let image = d.join("set/image");
        write(&image, b"one");
        with_written_contents(|| {
            note_contents(image.to_str().unwrap(), b"one");
            let r = run_in(&mut s, &base, &format!("var d = Folder.userData.fsName; {script}")).unwrap();
            assert_eq!(r["log"], json!([true]), "{what}: {r}");
            assert!(!image.exists(), "{what}");
            assert!(!wrote_contents(image.to_str().unwrap(), b"one"), "{what}");
        });
    }
    // Renaming and removing another name (hard link) of a noted file leaves its contents as they were.
    let _ = std::fs::remove_file(d.join("alias"));
    std::fs::hard_link(d.join("kept"), d.join("alias")).unwrap();
    with_written_contents(|| {
        note_contents(d.join("kept").to_str().unwrap(), b"one");
        let script = "var f = new File(Folder.userData.fsName + '/alias'); vc.log(f.rename('alias2') && f.remove());";
        let r = run_in(&mut s, &base, script).unwrap();
        assert_eq!(r["log"], json!([true]), "{r}");
        assert!(!d.join("alias").exists() && !d.join("alias2").exists(), "{r}");
        assert!(wrote_contents(d.join("kept").to_str().unwrap(), b"one"), "another name renamed and removed");
    });
    // Setting `readonly` leaves the file's contents as they were.
    let image = d.join("kept");
    with_written_contents(|| {
        note_contents(image.to_str().unwrap(), b"one");
        let script = "var f = new File(Folder.userData.fsName + '/kept'); f.readonly = true; f.readonly = false; vc.log(f.readonly);";
        let r = run_in(&mut s, &base, script).unwrap();
        assert_eq!(r["log"], json!([false]), "{r}");
        assert!(wrote_contents(image.to_str().unwrap(), b"one"), "readonly");
    });
    // A link to a noted file that a script makes or renames leaves that file as it was.
    #[cfg(unix)]
    {
        let kept = d.join("kept");
        let path = kept.to_str().unwrap();
        let script = "var d = Folder.userData.fsName, l = new File(d + '/link');\n\
                      vc.log(l.createAlias(d + '/kept') && l.rename('moved'));";
        with_written_contents(|| {
            note_contents(path, b"one");
            let r = run_in(&mut s, &base, script).unwrap();
            assert_eq!(r["log"], json!([true]), "{r}");
            assert!(wrote_contents(path, b"one"), "the note of the file the link leads to");
        });
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A folder granted in a file dialog cannot have a folder in it renamed when that folder holds the
/// settings folder.
#[test]
fn script_file_rename_does_not_move_the_settings_folder() {
    let base = folder("moveup");
    let mut s = Session::new();
    s.attach_script_data(base.join("cfg/settings/Script Data"));
    std::fs::create_dir_all(base.join("cfg/settings")).unwrap();
    start_framed(&mut s, &base, "var p = Folder.selectDialog('p'); var c = new Folder(p.fsName + '/cfg'); vc.log([c.rename('cfg2'), c.error]);");
    assert!(pump_to_picker(&mut s).is_none());
    assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths: vec![base.to_string_lossy().into_owned()], always: false }));
    let r = pump_to_picker(&mut s).unwrap().unwrap();
    assert_eq!(r["log"], json!([[false, DENIED]]));
    assert!(base.join("cfg/settings").is_dir());
    let _ = std::fs::remove_dir_all(base);
}

/// The filter of an open or save dialog gives the file types the dialog shows; an open dialog with
/// `multiSelect` takes every file picked and gives them as a list.
#[test]
fn script_file_dialogs_show_the_filters_file_types_and_open_several_files() {
    use crate::script::files::dialog_filters;
    let f = |types: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
        types.iter().map(|(n, e)| (n.to_string(), e.iter().map(|e| e.to_string()).collect())).collect()
    };
    assert_eq!(dialog_filters("JavaScript files:*.jsx;All files:*.*"), f(&[("JavaScript files", &["jsx"]), ("All files", &["*"])]));
    assert_eq!(dialog_filters("Images:*.png,*.JPG , Text:*.txt"), f(&[("Images", &["png", "JPG"]), ("Text", &["txt"])]));
    assert_eq!(dialog_filters("*.svg;*.ai"), f(&[("*.svg;*.ai", &["svg", "ai"])]));
    assert_eq!(dialog_filters("All files:*.*"), f(&[]), "every file");
    assert_eq!(dialog_filters("Odd:a*b.txt;Bad:*.a/b;Text:*.txt"), f(&[("Text", &["txt"])]), "patterns that are not *.ext are left out");
    assert_eq!(dialog_filters(""), f(&[]));

    let base = folder("pickfilter");
    for name in ["a.txt", "b.txt"] {
        write(&base.join("picked").join(name), b"x");
    }
    let mut s = with_data(&base);
    start_framed(&mut s, &base, "var f = File.openDialog('Pick', 'Text:*.txt;All files:*.*', true); vc.log([f.length, f[0].name, f[1].name]);");
    assert!(pump_to_picker(&mut s).is_none());
    let picker = s.script_picker().unwrap();
    assert!(picker.multiple);
    assert_eq!(picker.filters, f(&[("Text", &["txt"]), ("All files", &["*"])]));
    let paths = ["a.txt", "b.txt"].iter().map(|n| base.join("picked").join(n).to_string_lossy().into_owned()).collect();
    assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths, always: false }));
    let r = pump_to_picker(&mut s).unwrap().unwrap();
    assert_eq!(r["log"], json!([[2, "a.txt", "b.txt"]]));
    let _ = std::fs::remove_dir_all(base);
}
