//! The stores of PDF presets and ICC profiles (#2168, #2174): what one session saves, the next one
//! finds; damaged or oversized files are skipped, never fatal.

use serde_json::{Value, json};
use vectorcraft_color::cms;

use crate::Session;
use crate::store::{MAX_PRESET_FILE, file_stem, holds};

include!("support/store.rs");

#[test]
fn saved_presets_come_back_in_the_next_session_and_renames_and_deletes_follow() {
    let root = fresh_dir("presets");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Press", "description": "for the printer", "preset": "Press Quality"})).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"})).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Old"})).unwrap();
    a.execute("pdf.preset.delete", &json!({"name": "Old"})).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    let read = b.export_presets_revision();
    assert_eq!(read, 1, "presets read from the store count as a change");
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(b.export_presets_revision(), read, "the same presets read again do not");
    assert_eq!(saved_names(&mut b), ["Press", "Screen"]);
    let press = b.prefs.pdf_presets.iter().find(|p| p.name == "Press").unwrap();
    assert_eq!(press.description, "for the printer");
    assert_eq!(press.settings, b.pdf_presets().into_iter().find(|p| p.name == "Press Quality").unwrap().settings);
    // A file holds the settings as `pdf.preset.save` takes them, without `tagged`.
    let file: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{}.vcpdfpresets", file_stem("Press")))).unwrap()).unwrap();
    let mut settings = file["presets"][0]["settings"].clone();
    settings["name"] = json!("Copy");
    assert_eq!(Session::new().execute("pdf.preset.save", &settings).unwrap()["settings"], file["presets"][0]["settings"]);
    // The file of a name that is gone is gone.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    assert!(!dir.join(format!("{}.vcpdfpresets", file_stem("Old"))).exists());
}

/// A failed batch puts the preset files back with the presets: the ones its steps deleted, renamed or changed are
/// there again as they were, and the ones they added are gone.
#[test]
fn a_failed_batch_puts_the_preset_files_back() {
    let root = fresh_dir("failed-batch");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for name in ["Press", "Web", "Proof"] {
        a.execute("pdf.preset.save", &json!({"name": name, "description": "before"})).unwrap();
    }
    let files = || -> std::collections::BTreeMap<String, Vec<u8>> {
        file_names(&dir).into_iter().map(|name| (name.clone(), std::fs::read(dir.join(name)).unwrap())).collect()
    };
    let (presets, before) = (a.prefs.pdf_presets.clone(), files());
    assert_eq!(before.len(), 3);
    let steps = json!([
        {"command": "pdf.preset.delete", "params": {"name": "Press"}},
        {"command": "pdf.preset.save", "params": {"name": "Web", "newName": "WEB"}},
        {"command": "pdf.preset.save", "params": {"name": "Proof", "description": "after"}},
        {"command": "pdf.preset.save", "params": {"name": "Added"}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    a.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(a.prefs.pdf_presets, presets);
    assert_eq!(files(), before);
}

/// Presets whose files were written, though flushing their folder failed, are taken back too.
#[test]
fn a_failed_batch_puts_back_presets_written_before_a_flush_error() {
    let root = fresh_dir("rollback-preset-flush");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let file = |name: &str| format!("{}.vcpdfpresets", file_stem(name));
    let original = file("Proof");
    let added = file("Added");
    let before = std::fs::read(dir.join(&original)).unwrap();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);

    crate::store::PRESET_FLUSH_FAILS.set(true);
    a.execute("pdf.preset.save", &json!({"name": "Added"})).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Proof", "newName": "PROOF", "description": "renamed"})).unwrap();
    let mut changed = file_names(&dir);
    changed.sort();
    saved.restore(&mut a);
    crate::store::PRESET_FLUSH_FAILS.set(false);

    assert_eq!(std::fs::read(dir.join(&original)).unwrap(), before);
    assert_eq!(file_names(&dir), [original]);
    assert_eq!(changed, [added, file("PROOF")]);
}

/// A preset renamed while flushing the folder fails keeps its old file beside the new one, and only that one
/// when its batch is taken back.
#[test]
fn a_preset_rename_keeps_the_old_file_when_the_folder_flush_fails() {
    let root = fresh_dir("rename-preset-flush");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let original = format!("{}.vcpdfpresets", file_stem("Proof"));
    let renamed = format!("{}.vcpdfpresets", file_stem("Other"));
    let before = std::fs::read(dir.join(&original)).unwrap();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);

    crate::store::PRESET_FLUSH_FAILS.set(true);
    let result = a.execute("pdf.preset.save", &json!({"name": "Proof", "newName": "Other"}));
    crate::store::PRESET_FLUSH_FAILS.set(false);
    result.unwrap();
    let mut changed = file_names(&dir);
    changed.sort();
    assert_eq!(changed, [renamed, original.clone()]);

    saved.restore(&mut a);
    assert_eq!(std::fs::read(dir.join(&original)).unwrap(), before);
    assert_eq!(file_names(&dir), [original]);
}

/// Presets put back leave the files that another session on the same folder saved or deleted after the commands that are
/// taken back.
#[test]
fn preset_files_another_session_changed_since_are_not_put_back() {
    let root = fresh_dir("put-back-others");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    for name in ["Press", "Web", "Proof", "Own", "Screen"] {
        a.execute("pdf.preset.save", &json!({"name": name, "description": "before"})).unwrap();
    }
    let read = |name: &str| std::fs::read(dir.join(format!("{}.vcpdfpresets", file_stem(name)))).ok();
    let (own, press) = (read("Own"), read("Press"));
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.delete", &json!({"name": "Press"})).unwrap();
    for name in ["Web", "Proof", "Own", "Added"] {
        a.execute("pdf.preset.save", &json!({"name": name, "description": "after"})).unwrap();
    }
    a.execute("pdf.preset.save", &json!({"name": "Screen", "newName": "SCREEN"})).unwrap();
    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    for name in ["Press", "Web", "Added", "SCREEN"] {
        b.execute("pdf.preset.save", &json!({"name": name, "description": "theirs"})).unwrap();
    }
    b.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    let theirs = ["Press", "Web", "Added", "SCREEN", "Proof"].map(&read);
    assert!(theirs[0] != press && theirs[0].is_some() && theirs[4].is_none());
    let count = file_names(&dir).len();
    saved.restore(&mut a);
    assert_eq!(["Press", "Web", "Added", "SCREEN", "Proof"].map(&read), theirs);
    assert_eq!(file_names(&dir).len(), count, "no second file for the preset whose name only changed its case");
    assert_eq!(read("Own"), own, "no one else changed it, so it is as it was");
}

fn save_proof(s: &mut Session, description: &str) {
    s.execute("pdf.preset.save", &json!({"name": "Proof", "description": description})).unwrap();
}

#[test]
fn a_failed_batch_restores_the_newer_preset_file_from_another_session() {
    let root = fresh_dir("rollback-newer-preset");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    save_proof(&mut a, "original");
    b.attach_pdf_preset_store(dir.clone());
    save_proof(&mut b, "newer");
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let mut newer = std::fs::read(&path).unwrap();
    newer.push(b'\n');
    std::fs::write(&path, &newer).unwrap();

    let steps = json!([
        {"command": "pdf.preset.save", "params": {"name": "Proof", "description": "after"}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    a.execute("command.batch", &json!({"commands": steps})).unwrap_err();
    assert_eq!(a.prefs.pdf_presets[0].description, "original");
    assert_eq!(std::fs::read(path).unwrap(), newer);
}

/// Overlapping snapshots restore the file from before either session wrote it, in either order.
#[test]
fn overlapping_preset_rollbacks_restore_the_original_file() {
    for first_rolls_back_first in [true, false] {
        let root = fresh_dir("rollback-overlapping-presets");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        save_proof(&mut a, "original");
        b.attach_pdf_preset_store(dir.clone());
        let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
        let original = std::fs::read(&path).unwrap();
        let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
        let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
        save_proof(&mut a, "first");
        let first = std::fs::read(&path).unwrap();
        save_proof(&mut b, "second");
        let second = std::fs::read(&path).unwrap();

        if first_rolls_back_first {
            saved_a.restore(&mut a);
            assert_eq!(std::fs::read(&path).unwrap(), second);
            saved_b.restore(&mut b);
        } else {
            saved_b.restore(&mut b);
            assert_eq!(std::fs::read(&path).unwrap(), first);
            saved_a.restore(&mut a);
        }
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}

#[test]
fn preset_rollback_keeps_a_write_between_two_of_its_own() {
    let root = fresh_dir("rollback-between-preset-writes");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    b.attach_pdf_preset_store(dir.clone());
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "first");
    let committed = crate::cmd::prefscmds::SavedPrefs::of(&b);
    save_proof(&mut b, "theirs");
    drop(committed);
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let theirs = std::fs::read(&path).unwrap();
    save_proof(&mut a, "last");

    saved.restore(&mut a);
    assert_eq!(std::fs::read(path).unwrap(), theirs);
}

/// A preset that another session deleted too stays deleted when the first delete is taken back, whether
/// the other one ran on its own or in a batch that succeeded.
#[test]
fn preset_rollback_keeps_the_same_delete_of_another_session() {
    for in_batch in [false, true] {
        let root = fresh_dir("rollback-same-delete");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        save_proof(&mut a, "original");
        b.attach_pdf_preset_store(dir.clone());
        let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
        a.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
        let theirs = in_batch.then(|| crate::cmd::prefscmds::SavedPrefs::of(&b));
        b.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
        drop(theirs);

        saved.restore(&mut a);
        assert!(file_names(&dir).is_empty(), "in a batch: {in_batch}");
    }
}

/// Both sessions delete the preset and both take it back: the preset is there again.
#[test]
fn preset_rollbacks_of_the_same_delete_bring_the_preset_back() {
    let root = fresh_dir("rollback-both-delete");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    b.attach_pdf_preset_store(dir.clone());
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let original = std::fs::read(&path).unwrap();
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    a.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    b.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();

    saved_a.restore(&mut a);
    assert!(!path.exists());
    saved_b.restore(&mut b);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

/// A batch that succeeds keeps the last content it gave a file. Another session's later change that left
/// the content the batch gave it first can still be taken back.
#[test]
fn preset_rollback_after_a_kept_batch_goes_back_to_its_last_save() {
    let root = fresh_dir("rollback-after-kept");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    b.attach_pdf_preset_store(dir.clone());
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let kept = crate::cmd::prefscmds::SavedPrefs::of(&b);
    save_proof(&mut b, "first");
    save_proof(&mut b, "second");
    let second = std::fs::read(&path).unwrap();
    save_proof(&mut a, "first");
    drop(kept);

    saved.restore(&mut a);
    assert_eq!(std::fs::read(path).unwrap(), second);
}

/// Taking back saves that repeat an earlier content does not touch the file once another session saved it
/// since, whatever it holds, and that session's own save goes back to the last one that was kept.
#[test]
fn preset_rollback_tells_equal_saves_apart() {
    let root = fresh_dir("rollback-equal-saves");
    let dir = root.join("PDF Presets");
    let (mut a, mut b, mut c) = (Session::new(), Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    b.attach_pdf_preset_store(dir.clone());
    c.attach_pdf_preset_store(dir.clone());
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    save_proof(&mut a, "first");
    let first = std::fs::read(&path).unwrap();
    save_proof(&mut c, "second");
    let second = std::fs::read(&path).unwrap();
    save_proof(&mut a, "first");
    save_proof(&mut b, "first");

    saved_a.restore(&mut a);
    assert_eq!(std::fs::read(&path).unwrap(), first);
    saved_b.restore(&mut b);
    assert_eq!(std::fs::read(path).unwrap(), second);
}

/// A preset at the store's size limit is imported under its own name. When the number its taken name
/// gets takes it over the limit, it is refused, and nothing of the file is imported.
#[test]
fn an_import_checks_the_size_under_the_name_a_preset_gets() {
    let root = fresh_dir("import-size");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let mut preset = a.prefs.pdf_presets[0].clone();
    let limit = usize::try_from(MAX_PRESET_FILE).unwrap();
    // Measured with a letter in it: a file leaves out an empty description.
    preset.description = "x".into();
    preset.description = "x".repeat(limit - crate::store::preset_file(&preset).unwrap().1.len() + 1);
    assert_eq!(crate::store::preset_file(&preset).unwrap().1.len(), limit);
    let mut other = preset.clone();
    (other.name, other.description) = ("Other".into(), String::new());
    let data = json!({"format": "vcpdfpresets", "presets": [other, preset]}).to_string();

    a.execute("pdf.preset.import", &json!({ "data": data })).unwrap_err();
    assert_eq!(saved_names(&mut a), ["Proof"]);
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("Proof"))]);
    let mut fresh = Session::new();
    fresh.execute("pdf.preset.import", &json!({ "data": data })).unwrap();
    assert_eq!(saved_names(&mut fresh), ["Other", "Proof"]);
}

#[test]
fn dropping_a_nested_snapshot_keeps_its_writes_for_outer_rollback() {
    let root = fresh_dir("rollback-nested-presets");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let original = std::fs::read(&path).unwrap();
    let outer = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "outer");
    let inner = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "inner");
    drop(inner);

    outer.restore(&mut a);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn preset_rollback_holds_the_file_lock_between_checking_and_writing() {
    let root = fresh_dir("rollback-preset-lock");
    let mut a = Session::new();
    a.attach_pdf_preset_store(root.join("PDF Presets"));
    save_proof(&mut a, "original");
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "changed");

    // Another thread tries the lock, as another window's session would.
    crate::store::BEFORE_PRESET_RESTORE.set(Some(Box::new(|| {
        let free = std::thread::spawn(|| crate::store::PDF_PRESET_FILES.try_lock().is_ok()).join().unwrap();
        assert!(!free, "another session can save the preset between the check and the write");
    })));
    saved.restore(&mut a);
    assert!(crate::store::BEFORE_PRESET_RESTORE.take().is_none());
}

#[test]
fn a_rename_that_cannot_be_written_keeps_the_preset_under_its_old_name() {
    let root = fresh_dir("rename-fails");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web", "description": "for screens"})).unwrap();
    // The test puts a folder where the new name's file goes, so the write fails as it would on a full disk.
    std::fs::create_dir(dir.join(format!("{}.vcpdfpresets", file_stem("Screen")))).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"})).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["Web"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "for screens");
    assert!(dir.join(format!("{}.vcpdfpresets", file_stem("Web"))).is_file());
}

#[test]
fn a_rename_that_only_changes_case_keeps_one_file() {
    let root = fresh_dir("rename-case");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let old = format!("{}.vcpdfpresets", file_stem("Web"));
    let before = std::fs::read(dir.join(&old)).unwrap();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB", "description": "renamed"})).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["WEB"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "renamed");
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("WEB"))]);

    saved.restore(&mut a);
    assert_eq!(std::fs::read(dir.join(&old)).unwrap(), before);
    assert_eq!(file_names(&dir), [old]);
}

/// Two sessions that each changed only the case of a preset's name, and take that back in either
/// order, leave the file under its first name.
#[test]
fn overlapping_case_renames_go_back_to_the_first_name() {
    for first_rolls_back_first in [true, false] {
        let root = fresh_dir("rollback-overlapping-case");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
        let first = format!("{}.vcpdfpresets", file_stem("Web"));
        let before = std::fs::read(dir.join(&first)).unwrap();
        let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
        a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
        b.attach_pdf_preset_store(dir.clone());
        let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
        b.execute("pdf.preset.save", &json!({"name": "WEB", "newName": "web"})).unwrap();

        if first_rolls_back_first {
            saved_a.restore(&mut a);
            assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("web"))]);
            saved_b.restore(&mut b);
        } else {
            saved_b.restore(&mut b);
            assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("WEB"))]);
            saved_a.restore(&mut a);
        }
        assert_eq!(file_names(&dir), [first.as_str()]);
        assert_eq!(std::fs::read(dir.join(first)).unwrap(), before);
    }
}

/// A session deletes a preset under the name it had before another session changed its case: taking
/// both back leaves the preset as it was, also where the two names are one file.
#[test]
fn a_delete_under_the_old_case_goes_back_to_the_first_preset() {
    let root = fresh_dir("rollback-case-delete");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    let first = format!("{}.vcpdfpresets", file_stem("Web"));
    let before = std::fs::read(dir.join(&first)).unwrap();
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.execute("pdf.preset.delete", &json!({"name": "Web"})).unwrap();

    saved_a.restore(&mut a);
    saved_b.restore(&mut b);
    assert_eq!(file_names(&dir), [first.as_str()]);
    assert_eq!(std::fs::read(dir.join(first)).unwrap(), before);
}

/// When only the change of case is taken back, the preset the other session deleted stays deleted.
#[test]
fn a_kept_delete_under_the_old_case_stays_when_the_rename_is_taken_back() {
    let root = fresh_dir("rollback-case-kept-delete");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.execute("pdf.preset.delete", &json!({"name": "Web"})).unwrap();

    saved.restore(&mut a);
    assert!(file_names(&dir).is_empty());
}

/// Where file names keep case apart, a rename that replaced a file another session added and took back
/// does not bring that file back.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_case_rename_taken_back_does_not_bring_a_canceled_file_back() {
    let root = fresh_dir("rollback-case-replaced");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    b.attach_pdf_preset_store(dir.clone());
    b.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let first = format!("{}.vcpdfpresets", file_stem("Web"));
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    a.execute("pdf.preset.save", &json!({"name": "WEB", "description": "theirs"})).unwrap();
    b.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();

    saved_a.restore(&mut a);
    saved_b.restore(&mut b);
    assert_eq!(file_names(&dir), [first]);
}

/// Where file names keep case apart, a preset another session saved under the old name meanwhile stays
/// when the rename is taken back, and the renamed file goes. Taking back that save too brings back the
/// preset from before both.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_case_rename_taken_back_leaves_a_file_saved_under_the_old_name() {
    let root = fresh_dir("rollback-case-both");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    let old = format!("{}.vcpdfpresets", file_stem("Web"));
    let before = std::fs::read(dir.join(&old)).unwrap();
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.execute("pdf.preset.save", &json!({"name": "Web", "description": "theirs"})).unwrap();
    let theirs = std::fs::read(dir.join(&old)).unwrap();

    saved_a.restore(&mut a);
    assert_eq!(file_names(&dir), [old.as_str()]);
    assert_eq!(std::fs::read(dir.join(&old)).unwrap(), theirs);
    saved_b.restore(&mut b);
    assert_eq!(file_names(&dir), [old.as_str()]);
    assert_eq!(std::fs::read(dir.join(old)).unwrap(), before);
}

/// A preset deleted for good after a case rename stays deleted when a later save and the rename are
/// both taken back.
#[test]
fn preset_rollbacks_keep_a_delete_made_after_a_case_rename() {
    let root = fresh_dir("rollback-case-delete-between");
    let dir = root.join("PDF Presets");
    let (mut a, mut b, mut c) = (Session::new(), Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    c.attach_pdf_preset_store(dir.clone());
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_c = crate::cmd::prefscmds::SavedPrefs::of(&c);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    b.execute("pdf.preset.delete", &json!({"name": "WEB"})).unwrap();
    c.execute("pdf.preset.save", &json!({"name": "Web", "description": "theirs"})).unwrap();

    saved_a.restore(&mut a);
    saved_c.restore(&mut c);
    assert!(file_names(&dir).is_empty());
}

/// Where file names keep case apart, the delete can also come after the save that is taken back.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn preset_rollbacks_keep_a_delete_of_the_renamed_file_beside_a_later_save() {
    let root = fresh_dir("rollback-case-late-delete");
    let dir = root.join("PDF Presets");
    let (mut a, mut b, mut c) = (Session::new(), Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    c.attach_pdf_preset_store(dir.clone());
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_c = crate::cmd::prefscmds::SavedPrefs::of(&c);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    c.execute("pdf.preset.save", &json!({"name": "Web", "description": "theirs"})).unwrap();
    b.execute("pdf.preset.delete", &json!({"name": "WEB"})).unwrap();

    saved_a.restore(&mut a);
    saved_c.restore(&mut c);
    assert!(file_names(&dir).is_empty());
}

/// A preset that one session deleted and another saved again in another case goes back to its file under
/// its first name once both are taken back, in either order.
#[test]
fn a_deleted_preset_saved_again_in_another_case_goes_back_to_its_first_name() {
    for delete_first in [true, false] {
        let root = fresh_dir("rollback-case-saved-again");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        b.attach_pdf_preset_store(dir.clone());
        a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
        let first = format!("{}.vcpdfpresets", file_stem("Web"));
        let before = std::fs::read(dir.join(&first)).unwrap();
        let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
        let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
        a.execute("pdf.preset.delete", &json!({"name": "Web"})).unwrap();
        b.execute("pdf.preset.save", &json!({"name": "WEB", "description": "theirs"})).unwrap();

        if delete_first {
            saved_a.restore(&mut a);
            assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("WEB"))], "the later save stays");
            saved_b.restore(&mut b);
        } else {
            saved_b.restore(&mut b);
            saved_a.restore(&mut a);
        }
        assert_eq!(file_names(&dir), [first.as_str()]);
        assert_eq!(std::fs::read(dir.join(first)).unwrap(), before);
    }
}

/// A delete, a save in another case, and a rename over a second file can be taken back in any order.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_rename_over_another_preset_keeps_both_original_files_on_rollback() {
    use crate::cmd::prefscmds::SavedPrefs;

    for order in [[1, 0, 2], [0, 1, 2], [0, 2, 1], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let root = fresh_dir("rollback-case-save-over");
        let dir = root.join("PDF Presets");
        let (mut a, mut b, mut c) = (Session::new(), Session::new(), Session::new());
        for session in [&mut a, &mut b, &mut c] {
            session.attach_pdf_preset_store(dir.clone());
        }
        a.execute("pdf.preset.save", &json!({"name": "Web", "description": "first"})).unwrap();
        c.execute("pdf.preset.save", &json!({"name": "web", "description": "second"})).unwrap();
        let files = ["Web", "web"].map(|name| dir.join(format!("{}.vcpdfpresets", file_stem(name))));
        let before = files.each_ref().map(|path| std::fs::read(path).unwrap());

        let saved_a = SavedPrefs::of(&a);
        a.execute("pdf.preset.delete", &json!({"name": "Web"})).unwrap();
        let saved_b = SavedPrefs::of(&b);
        b.execute("pdf.preset.save", &json!({"name": "WEB", "description": "new"})).unwrap();
        let saved_c = SavedPrefs::of(&c);
        let mut preset = b.prefs.pdf_presets[0].clone();
        preset.name = "web".into();
        c.store_pdf_preset(Some("WEB"), &preset);
        assert_eq!(file_names(&dir).len(), 1);

        let mut batches = [Some((saved_a, a)), Some((saved_b, b)), Some((saved_c, c))];
        for i in order {
            let (saved, mut session) = batches[i].take().unwrap();
            saved.restore(&mut session);
        }
        assert_eq!(file_names(&dir).len(), 2, "rollback order {order:?}");
        assert_eq!(files.map(|path| std::fs::read(path).unwrap()), before, "rollback order {order:?}");
    }
}

/// Both rollbacks restore the first file, whether the folder shares the two spellings or keeps them apart.
#[test]
fn a_delete_and_save_in_different_unicode_case_can_both_be_taken_back() {
    use crate::cmd::prefscmds::SavedPrefs;

    for delete_first in [true, false] {
        let root = fresh_dir("rollback-unicode-case");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        b.attach_pdf_preset_store(dir.clone());
        let [upper, lower] = ["Étage", "étage"].map(|name| dir.join(format!("{}.vcpdfpresets", file_stem(name))));
        a.execute("pdf.preset.save", &json!({"name": "Étage"})).unwrap();
        let first = file_names(&dir);
        assert_eq!(first.len(), 1);
        let before = std::fs::read(&upper).unwrap();

        let saved_a = SavedPrefs::of(&a);
        let saved_b = SavedPrefs::of(&b);
        a.execute("pdf.preset.delete", &json!({"name": "Étage"})).unwrap();
        b.execute("pdf.preset.save", &json!({"name": "étage"})).unwrap();

        if delete_first {
            let shared = upper.exists();
            let added = std::fs::read(&lower).unwrap();
            saved_a.restore(&mut a);
            assert_eq!(std::fs::read(&lower).unwrap(), added);
            if !shared {
                assert_eq!(std::fs::read(&upper).unwrap(), before);
            }
            saved_b.restore(&mut b);
        } else {
            saved_b.restore(&mut b);
            saved_a.restore(&mut a);
        }
        assert_eq!(file_names(&dir), first);
        assert_eq!(std::fs::read(&upper).unwrap(), before);
    }
}

/// Where file names keep case apart, a file that a case rename replaced is back once that rename and a
/// later one of the same file are both taken back, in either order.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_file_a_case_rename_replaced_is_back_after_two_renames_are_taken_back() {
    for first_rolls_back_first in [true, false] {
        let root = fresh_dir("rollback-case-replaced-twice");
        let dir = root.join("PDF Presets");
        let (mut a, mut b) = (Session::new(), Session::new());
        a.attach_pdf_preset_store(dir.clone());
        b.attach_pdf_preset_store(dir.clone());
        a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
        b.execute("pdf.preset.save", &json!({"name": "WEB", "description": "theirs"})).unwrap();
        let files = ["Web", "WEB"].map(|name| format!("{}.vcpdfpresets", file_stem(name)));
        let before = files.clone().map(|file| std::fs::read(dir.join(file)).unwrap());
        let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
        let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
        a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
        b.execute("pdf.preset.save", &json!({"name": "WEB", "newName": "web"})).unwrap();
        assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("web"))]);

        if first_rolls_back_first {
            saved_a.restore(&mut a);
            assert_eq!(std::fs::read(dir.join(&files[1])).unwrap(), before[1], "the replaced file is back under the later rename");
            assert_eq!(file_names(&dir).len(), 2);
            saved_b.restore(&mut b);
        } else {
            saved_b.restore(&mut b);
            saved_a.restore(&mut a);
        }
        assert_eq!(file_names(&dir).len(), 2);
        assert_eq!(files.map(|file| std::fs::read(dir.join(file)).unwrap()), before);
    }
}

/// A file created by another program just before rollback restores a freed name keeps its bytes.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn restoring_a_freed_preset_name_leaves_a_file_created_in_between() {
    use crate::cmd::prefscmds::SavedPrefs;

    let root = fresh_dir("rollback-case-outside-create");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    b.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    b.execute("pdf.preset.save", &json!({"name": "WEB"})).unwrap();
    let saved_a = SavedPrefs::of(&a);
    let saved_b = SavedPrefs::of(&b);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.execute("pdf.preset.save", &json!({"name": "WEB", "newName": "web"})).unwrap();

    let freed = dir.join(format!("{}.vcpdfpresets", file_stem("WEB")));
    let created = freed.clone();
    crate::store::BEFORE_PRESET_RESTORE.set(Some(Box::new(move || {
        assert!(!created.exists());
        std::fs::write(created, b"another program").unwrap();
    })));
    saved_a.restore(&mut a);
    assert_eq!(std::fs::read(&freed).unwrap(), b"another program");
    saved_b.restore(&mut b);
    assert_eq!(std::fs::read(freed).unwrap(), b"another program");
}

#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_file_the_middle_case_rename_replaced_is_back_while_the_last_rename_stays() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        check_case_rename_rollbacks("web", &order, true);
    }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_case_rename_back_to_the_first_name_keeps_the_save_under_it() {
    for order in [[0, 1], [1, 0]] {
        check_case_rename_rollbacks("Web", &order, true);
    }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_case_rename_back_to_the_first_name_keeps_the_delete_under_it() {
    for order in [[0, 1], [1, 0]] {
        check_case_rename_rollbacks("Web", &order, false);
    }
}

/// `Web` is renamed over `WEB`, then to `destination`, and with three `renames` to `wEb`, each by a session of
/// its own, after another one saved or deleted `destination` between the first two. The renames are taken back
/// in the order of `renames`.
#[cfg(not(any(windows, target_vendor = "apple")))]
fn check_case_rename_rollbacks(destination: &str, renames: &[usize], save_between: bool) {
    use crate::cmd::prefscmds::SavedPrefs;

    // Take the intervening change back at each position, or keep it.
    for at in 0..=renames.len() + 1 {
        let mut order = renames.to_vec();
        let keep = at > order.len();
        if !keep {
            order.insert(at, renames.len());
        }
        let root = fresh_dir("rollback-case-rename-chain");
        let dir = root.join("PDF Presets");
        let (mut a, mut b, mut c, mut between) = (Session::new(), Session::new(), Session::new(), Session::new());
        for session in [&mut a, &mut c, &mut between] {
            session.attach_pdf_preset_store(dir.clone());
        }
        a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
        if destination == "Web" {
            between.attach_pdf_preset_store(dir.clone());
        }
        c.execute("pdf.preset.save", &json!({"name": "WEB", "description": "first destination"})).unwrap();
        let file = |name| format!("{}.vcpdfpresets", file_stem(name));
        let [first, upper, target, last] = ["Web", "WEB", destination, "wEb"].map(file);
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
        let (original, displaced) = (read(&first), read(&upper));

        let saved_a = SavedPrefs::of(&a);
        a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
        assert_eq!(file_names(&dir), [upper.as_str()]);
        b.attach_pdf_preset_store(dir.clone());
        let saved_between = (!keep).then(|| SavedPrefs::of(&between));
        let intervening = if save_between {
            between.execute("pdf.preset.save", &json!({"name": destination, "description": "intervening save"})).unwrap();
            Some(read(&target))
        } else {
            between.execute("pdf.preset.delete", &json!({"name": destination})).unwrap();
            None
        };
        let saved_b = SavedPrefs::of(&b);
        b.execute("pdf.preset.save", &json!({"name": "WEB", "newName": destination, "description": "second rename"})).unwrap();
        assert_eq!(file_names(&dir), [target.as_str()]);
        let second = read(&target);
        let mut batches = vec![Some((saved_a, a)), Some((saved_b, b))];
        let last_bytes = if renames.len() == 3 {
            c.attach_pdf_preset_store(dir.clone());
            let saved_c = SavedPrefs::of(&c);
            c.execute("pdf.preset.save", &json!({"name": destination, "newName": "wEb"})).unwrap();
            assert_eq!(file_names(&dir), [last.as_str()]);
            batches.push(Some((saved_c, c)));
            Some(read(&last))
        } else {
            None
        };
        batches.push(saved_between.map(|saved| (saved, between)));
        let assert_files = |expected: &[(&String, &[u8])]| {
            let mut names = file_names(&dir);
            names.sort();
            let mut expected_names: Vec<_> = expected.iter().map(|(name, _)| name.as_str()).collect();
            expected_names.sort();
            assert_eq!(names, expected_names, "{order:?}");
            for (name, bytes) in expected {
                assert_eq!(read(name), *bytes, "{order:?}, {name}");
            }
        };
        for (step, &i) in order.iter().enumerate() {
            let (saved, mut session) = batches[i].take().unwrap();
            saved.restore(&mut session);
            if let Some(last_bytes) = &last_bytes {
                if order[..=step] == [0, 1] {
                    assert_files(&[(&upper, &displaced), (&target, intervening.as_deref().unwrap()), (&last, last_bytes)]);
                }
            } else if order[..=step] == [0] {
                assert_files(&[(&upper, &displaced), (&target, &second)]);
            }
        }
        let mut expected = vec![(&upper, displaced.as_slice())];
        if !keep || destination != "Web" {
            expected.push((&first, &original));
        }
        if keep && let Some(bytes) = &intervening {
            expected.push((&target, bytes));
        }
        assert_files(&expected);
    }
}

/// Where file names keep case apart, the preset is back once a case rename, a save under the old name after
/// it and a later delete of the renamed file are all taken back, in any order. The save can hold the same
/// bytes as the preset did.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_case_rename_a_save_and_a_late_delete_all_taken_back_bring_the_preset_back() {
    for description in ["", "theirs"] {
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let root = fresh_dir("rollback-case-late-delete-taken-back");
            let dir = root.join("PDF Presets");
            let (mut a, mut b, mut c) = (Session::new(), Session::new(), Session::new());
            a.attach_pdf_preset_store(dir.clone());
            a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
            c.attach_pdf_preset_store(dir.clone());
            let first = format!("{}.vcpdfpresets", file_stem("Web"));
            let before = std::fs::read(dir.join(&first)).unwrap();
            let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
            a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
            b.attach_pdf_preset_store(dir.clone());
            let (saved_b, saved_c) = (crate::cmd::prefscmds::SavedPrefs::of(&b), crate::cmd::prefscmds::SavedPrefs::of(&c));
            c.execute("pdf.preset.save", &json!({"name": "Web", "description": description})).unwrap();
            b.execute("pdf.preset.delete", &json!({"name": "WEB"})).unwrap();

            let mut batches = [Some((saved_a, a)), Some((saved_b, b)), Some((saved_c, c))];
            for i in order {
                let (saved, mut session) = batches[i].take().unwrap();
                saved.restore(&mut session);
            }
            assert_eq!(file_names(&dir), [first.as_str()], "{order:?}, {description:?}");
            assert_eq!(std::fs::read(dir.join(first)).unwrap(), before, "{order:?}, {description:?}");
        }
    }
}

/// The same when another program deletes the renamed file: the rename has nothing to take back then.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn preset_rollbacks_keep_the_renamed_file_deleted_by_another_program() {
    let root = fresh_dir("rollback-case-outside-delete");
    let dir = root.join("PDF Presets");
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    b.attach_pdf_preset_store(dir.clone());
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    b.execute("pdf.preset.save", &json!({"name": "Web", "description": "theirs"})).unwrap();
    std::fs::remove_file(dir.join(format!("{}.vcpdfpresets", file_stem("WEB")))).unwrap();

    saved_a.restore(&mut a);
    saved_b.restore(&mut b);
    assert!(file_names(&dir).is_empty());
}

/// A folder that another program removed after a batch deleted a preset from it is not made again.
#[test]
fn preset_rollback_does_not_make_a_removed_folder_again() {
    let root = fresh_dir("rollback-removed-folder");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    saved.restore(&mut a);
    assert!(!dir.exists());
}

/// Deleting a preset of a store whose folder is gone does not keep another store's batch from taking
/// its save back.
#[cfg(unix)]
#[test]
fn a_delete_in_a_missing_preset_folder_leaves_other_stores_to_their_rollback() {
    let root = fresh_dir("rollback-missing-folder");
    std::fs::create_dir_all(root.join("real/child")).unwrap();
    std::os::unix::fs::symlink(root.join("real/child"), root.join("link")).unwrap();
    let (mut a, mut b) = (Session::new(), Session::new());
    b.attach_pdf_preset_store(root.join("link/../PDF Presets"));
    save_proof(&mut b, "gone");
    std::fs::remove_dir_all(root.join("real/PDF Presets")).unwrap();
    let dir = root.join("PDF Presets");
    std::fs::create_dir(&dir).unwrap();
    a.attach_pdf_preset_store(dir.clone());
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "first");
    b.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();

    saved.restore(&mut a);
    assert!(file_names(&dir).is_empty());
}

/// The first save of a batch makes the store's folder. Taking it back finds that folder also through a
/// link followed by `..`.
#[cfg(unix)]
#[test]
fn preset_rollback_finds_the_folder_its_first_save_made() {
    let root = fresh_dir("rollback-new-folder");
    std::fs::create_dir_all(root.join("real/child")).unwrap();
    std::os::unix::fs::symlink(root.join("real/child"), root.join("link")).unwrap();
    let mut a = Session::new();
    a.attach_pdf_preset_store(root.join("link/../PDF Presets"));
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "first");
    let made = root.join("real/PDF Presets");
    assert_eq!(file_names(&made), [format!("{}.vcpdfpresets", file_stem("Proof"))]);

    saved.restore(&mut a);
    assert!(file_names(&made).is_empty());
}

/// Two sessions that reach the store's folder by different paths change the same files.
#[cfg(unix)]
#[test]
fn preset_rollbacks_through_a_link_to_the_folder_restore_the_original_file() {
    let root = fresh_dir("rollback-linked-folder");
    let (dir, link) = (root.join("PDF Presets"), root.join("linked"));
    let (mut a, mut b) = (Session::new(), Session::new());
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    b.attach_pdf_preset_store(link);
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let original = std::fs::read(&path).unwrap();
    let saved_a = crate::cmd::prefscmds::SavedPrefs::of(&a);
    let saved_b = crate::cmd::prefscmds::SavedPrefs::of(&b);
    save_proof(&mut a, "first");
    save_proof(&mut b, "second");

    saved_a.restore(&mut a);
    saved_b.restore(&mut b);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

fn file_names(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
}

/// Windows does not allow replacing a read-only file or writing into it, so the write fails.
#[cfg(windows)]
// test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
#[test]
fn a_rename_that_only_changes_case_and_cannot_be_written_keeps_the_old_file() {
    let root = fresh_dir("rename-case-fails");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web", "description": "for screens"})).unwrap();
    let old = dir.join(format!("{}.vcpdfpresets", file_stem("Web")));
    let writable = std::fs::metadata(&old).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&old, read_only).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    std::fs::set_permissions(&old, writable).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["Web"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "for screens");
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("Web"))]);
}

/// Where file names keep case apart, a folder named like the new file makes the rename fail.
#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn a_rename_that_only_changes_case_and_cannot_be_moved_keeps_the_old_preset() {
    let root = fresh_dir("rename-case-blocked");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web", "description": "for screens"})).unwrap();
    std::fs::create_dir(dir.join(format!("{}.vcpdfpresets", file_stem("WEB")))).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB", "description": "renamed"})).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["Web"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "for screens");
}

/// Serves `0` bytes without end and counts how many were read.
struct Endless(u64);

impl std::io::Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0 > 1 << 24 {
            return Err(std::io::Error::other("read too far"));
        }
        buf.fill(0);
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
}

#[test]
fn a_write_reads_the_file_it_replaces_only_one_byte_past_the_new_length() {
    let mut old = Endless(0);
    assert!(!holds(&mut old, &[0; 10]));
    assert_eq!(old.0, 11);
    assert!(holds(&[1, 2, 3][..], &[1, 2, 3]));
    assert!(!holds(&[1, 2, 3, 4][..], &[1, 2, 3]));
    assert!(!holds(&[1, 2][..], &[1, 2, 3]));
    assert!(holds(&[][..], &[]));
}

#[cfg(unix)]
#[test]
fn a_plain_capped_read_refuses_a_link_and_reads_a_plain_file() {
    use crate::store::{NOT_PLAIN, read_capped_plain};
    let root = fresh_dir("plain-read");
    let target = root.join("target.bin");
    std::fs::write(&target, b"outside").unwrap();
    let link = root.join("profile.vectorcraft");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert_eq!(read_capped_plain(&link, 100), Err(NOT_PLAIN.to_string()));
    let folder = root.join("folder");
    std::fs::create_dir(&folder).unwrap();
    assert_eq!(read_capped_plain(&folder, 100), Err(NOT_PLAIN.to_string()));
    assert_eq!(read_capped_plain(&target, 100), Ok(b"outside".to_vec()));
    assert_eq!(read_capped_plain(&target, 7), Ok(b"outside".to_vec()));
    assert!(read_capped_plain(&target, 6).is_err());
}

#[test]
fn a_saved_preset_replaces_an_oversized_file_in_its_place() {
    let root = fresh_dir("oversized-put");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let file = dir.join(format!("{}.vcpdfpresets", file_stem("Web")));
    let saved = std::fs::read(&file).unwrap();
    let mut oversized = saved.clone();
    oversized.resize(usize::try_from(MAX_PRESET_FILE).unwrap() * 2, b' ');
    std::fs::write(&file, &oversized).unwrap();

    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), saved);
}

/// The store does not read a preset file over the limit, so saving or importing such a preset is an
/// error, and the saved one stays.
#[test]
fn a_preset_too_large_for_the_store_is_refused() {
    let root = fresh_dir("oversized-save");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let original = std::fs::read(&path).unwrap();
    let exported = a.execute("pdf.preset.export", &json!({"names": ["Proof"]})).unwrap();
    let oversized = "x".repeat(usize::try_from(MAX_PRESET_FILE).unwrap());
    let large = exported["data"].as_str().unwrap().replace("original", &oversized);

    a.execute("pdf.preset.save", &json!({"name": "Proof", "description": oversized})).unwrap_err();
    a.execute("pdf.preset.import", &json!({"data": large, "replace": true})).unwrap_err();
    assert_eq!(a.prefs.pdf_presets[0].description, "original");
    assert_eq!(std::fs::read(path).unwrap(), original);
}

/// A batch that failed because it was canceled still has its preset files put back.
#[test]
fn a_canceled_batch_puts_the_preset_files_back() {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let root = fresh_dir("rollback-canceled");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    let original = std::fs::read(&path).unwrap();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "changed");
    assert_ne!(std::fs::read(&path).unwrap(), original);

    let token = CancelToken::new();
    token.cancel();
    scope(&token, None, || saved.restore(&mut a));
    assert_eq!(std::fs::read(path).unwrap(), original);
}

/// A preset kept in the store as a link to its file is there again after a batch that saved and deleted
/// it fails.
#[cfg(unix)]
#[test]
fn a_linked_preset_comes_back_with_its_batch() {
    let root = fresh_dir("rollback-linked-preset");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let (path, target) = (dir.join(format!("{}.vcpdfpresets", file_stem("Proof"))), root.join("proof.json"));
    let original = std::fs::read(&path).unwrap();
    std::fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();

    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "changed");
    a.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    assert!(!path.exists());
    saved.restore(&mut a);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

/// A batch that saves the same preset again keeps the file's bytes for its rollback once.
#[test]
fn a_repeated_save_of_a_batch_is_recorded_once() {
    let root = fresh_dir("rollback-repeated-save");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    save_proof(&mut a, "original");
    let _saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    for _ in 0..3 {
        save_proof(&mut a, "changed");
    }
    assert_eq!(crate::store::PDF_PRESET_FILES.lock().unwrap_or_else(|e| e.into_inner()).changes_in(&dir), 1);
}

/// A linked preset renamed only in case keeps one entry, under the new name, and under the old one when
/// its batch fails.
#[cfg(unix)]
#[test]
fn a_linked_preset_renamed_in_case_keeps_one_entry() {
    let root = fresh_dir("linked-preset-case");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let (path, target) = (dir.join(format!("{}.vcpdfpresets", file_stem("Web"))), root.join("web.json"));
    std::fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let before = std::fs::read(&target).unwrap();

    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    saved.restore(&mut a);
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("Web"))]);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read(&target).unwrap(), before);

    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("WEB"))]);
}

/// Renaming a linked preset in case leaves a file of another program beside it alone, also one with the name
/// that the new file is first written under.
#[cfg(unix)]
#[test]
fn a_linked_preset_renamed_in_case_leaves_other_files_alone() {
    let root = fresh_dir("linked-preset-case-beside");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let (path, target) = (dir.join(format!("{}.vcpdfpresets", file_stem("Web"))), root.join("web.json"));
    std::fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let renamed = format!("{}.vcpdfpresets", file_stem("WEB"));
    let other = dir.join(format!("{renamed}.new"));
    std::fs::write(&other, b"other").unwrap();

    let _saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    assert_eq!(std::fs::read(&other).unwrap(), b"other");
    let mut names = file_names(&dir);
    names.sort();
    assert_eq!(names, [renamed.clone(), format!("{renamed}.new")]);
}

/// A directory in the way of a case rename leaves the linked preset as it was.
#[cfg(unix)]
#[test]
fn a_linked_preset_keeps_its_link_when_a_case_rename_fails() {
    let root = fresh_dir("linked-preset-case-blocked");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    let [path, renamed] = ["Web", "WEB"].map(|name| dir.join(format!("{}.vcpdfpresets", file_stem(name))));
    if renamed.exists() {
        return;
    }
    let target = root.join("web.json");
    std::fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    std::fs::create_dir(&renamed).unwrap();
    let before = std::fs::read(&target).unwrap();

    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap();
    saved.restore(&mut a);

    assert_eq!(std::fs::read_link(path).unwrap(), target);
    assert_eq!(std::fs::read(target).unwrap(), before);
    assert!(renamed.is_dir());
    assert_eq!(file_names(&dir).len(), 2);
}

/// A failed batch that saved a preset over a file the store can't read leaves no preset there.
#[test]
fn a_preset_saved_over_an_unreadable_file_goes_with_its_batch() {
    let root = fresh_dir("rollback-unreadable-preset");
    let dir = root.join("PDF Presets");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}.vcpdfpresets", file_stem("Proof")));
    std::fs::write(&path, vec![b' '; usize::try_from(MAX_PRESET_FILE).unwrap() + 1]).unwrap();
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&a);
    save_proof(&mut a, "added");
    assert!(std::fs::read(&path).unwrap().len() < usize::try_from(MAX_PRESET_FILE).unwrap());

    saved.restore(&mut a);
    assert_eq!(saved_names(&mut a), [""; 0]);
    assert!(file_names(&dir).is_empty());
}

#[test]
fn damaged_unsafe_and_oversized_preset_files_are_skipped() {
    let root = fresh_dir("damaged");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Good"})).unwrap();
    let write = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
    write("a-not-json.vcpdfpresets", b"{ not json");
    write("b-other-format.vcpdfpresets", br#"{"format": "something else", "presets": []}"#);
    let huge = vec![b' '; MAX_PRESET_FILE as usize + 1];
    write("c-huge.vcpdfpresets", &huge);
    write("d-readme.txt", b"ignored");
    let good = std::fs::read_to_string(dir.join(format!("{}.vcpdfpresets", file_stem("Good")))).unwrap();
    // A built-in name, an empty name, a second "good" in another case, and values no export accepts.
    let mut file: Value = serde_json::from_str(&good).unwrap();
    let mut preset = file["presets"][0].clone();
    for name in ["High Quality Print", "  ", "GOOD"] {
        preset["name"] = json!(name);
        file["presets"].as_array_mut().unwrap().push(preset.clone());
    }
    preset["name"] = json!("Bad Values");
    preset["settings"]["advanced"]["fontSubsetPercent"] = json!(500);
    file["presets"].as_array_mut().unwrap().push(preset);
    write("e-mixed.vcpdfpresets", file.to_string().as_bytes());

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir);
    assert_eq!(saved_names(&mut b), ["Good"]);
}

/// An ICC file of an RGB profile named `name` (a built-in one with its description replaced by a
/// name of the same length).
fn icc_named(name: &str) -> Vec<u8> {
    let builtin = cms::DISPLAY_P3;
    assert_eq!(builtin.len(), name.len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
    let (from, to) = (utf16(builtin), utf16(name));
    let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
    bytes[at..at + to.len()].copy_from_slice(&to);
    bytes
}

#[test]
fn stored_profiles_register_again_and_removing_one_removes_its_copy() {
    if !super::in_own_process("tests::store::stored_profiles_register_again_and_removing_one_removes_its_copy") {
        return;
    }
    let root = fresh_dir("profiles");
    let dir = root.join("Color Profiles");
    std::fs::create_dir_all(&dir).unwrap();
    let name = "StoreRGB-1";
    let file = format!("{}.icc", file_stem(name));
    std::fs::write(dir.join("junk.icc"), b"not a profile").unwrap();
    std::fs::write(dir.join("empty.icc"), b"").unwrap();
    std::fs::write(dir.join(&file), icc_named(name)).unwrap();
    assert!(cms::profile(name).is_none());

    let mut s = Session::new();
    s.attach_profile_store(dir.clone());
    assert!(cms::profile(name).is_some_and(|p| !p.builtin), "registered from the store");

    // A profile loaded from elsewhere is copied in, whatever the file is called.
    let other = "StoreRGB-2";
    let loose_dir = vectorcraft_testkit::TempDir::new("store-loose");
    let loose = loose_dir.join("whatever.icm");
    std::fs::write(&loose, icc_named(other)).unwrap();
    let r = s.execute("color.loadProfile", &json!({"path": loose.to_str().unwrap()})).unwrap();
    assert_eq!((r["name"].as_str(), r["remembered"].as_bool()), (Some(other), Some(true)));
    std::fs::remove_file(&loose).unwrap();
    assert_eq!(std::fs::read(dir.join(format!("{}.icc", file_stem(other)))).unwrap(), icc_named(other));

    let r = s.execute("color.removeProfile", &json!({"name": name})).unwrap();
    assert_eq!(r["removed"], name);
    assert!(cms::profile(name).is_none() && !dir.join(&file).exists());
    assert!(s.execute("color.removeProfile", &json!({"name": name})).is_err(), "already gone");
    assert!(s.execute("color.removeProfile", &json!({"name": cms::SRGB})).is_err(), "built-in profiles stay");
    s.execute("color.removeProfile", &json!({"name": other})).unwrap();
}

#[test]
fn stored_profiles_preserve_parent_registry_generation() {
    let before = cms::profiles_generation();
    stored_profiles_register_again_and_removing_one_removes_its_copy();
    assert_eq!(cms::profiles_generation(), before, "profile store tests must not mutate the parent registry");
}
