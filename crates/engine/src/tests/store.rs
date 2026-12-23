//! The stores of PDF presets and ICC profiles (#2168, #2174): what one session saves, the next one
//! finds; damaged or oversized files are skipped, never fatal.

use serde_json::{Value, json};
use vectorcraft_color::cms;

use crate::Session;
use crate::script::files::{LOCK_TRIES, WHILE_GRANTS_LOCKED, lock_store};
use crate::store::{MAX_PRESET_FILE, file_stem, holds};

fn fresh_dir(tag: &str) -> vectorcraft_testkit::TempDir {
    vectorcraft_testkit::TempDir::new(&format!("store-{tag}"))
}

fn saved_names(s: &mut Session) -> Vec<String> {
    let v = s.execute("pdf.preset.list", &json!({})).unwrap();
    v["presets"].as_array().unwrap().iter().filter(|p| p["builtIn"] == false).map(|p| p["name"].as_str().unwrap().to_string()).collect()
}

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
    // The file of a name that is gone is gone.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    assert!(!dir.join(format!("{}.vcpdfpresets", file_stem("Old"))).exists());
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
    let revision = a.export_presets_revision();
    let e = a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"})).unwrap_err().to_string();
    assert!(e.contains("`Screen` could not be saved"), "{e}");
    assert_eq!(saved_names(&mut a), ["Web"], "the session keeps the name the store has");
    assert_eq!(a.export_presets_revision(), revision, "a refused rename is no change");

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["Web"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "for screens");
    assert!(dir.join(format!("{}.vcpdfpresets", file_stem("Web"))).is_file());
}

/// A save, a delete, an import and a rename whose store change fails report it, and the session's
/// presets stay as they were. The test puts folders where the preset files go.
#[test]
fn a_preset_change_the_store_refuses_fails_and_changes_no_preset() {
    let root = fresh_dir("refused");
    let dir = root.join("PDF Presets");
    let path = |name: &str| dir.join(format!("{}.vcpdfpresets", file_stem(name)));
    let mut s = Session::new();
    s.attach_pdf_preset_store(dir.clone());
    s.execute("pdf.preset.save", &json!({"name": "Web", "description": "for screens"})).unwrap();
    s.execute("pdf.preset.save", &json!({"name": "Press"})).unwrap();
    let presets = s.execute("pdf.preset.export", &json!({"names": ["Press", "Web"]})).unwrap()["data"].clone();
    std::fs::remove_file(path("Web")).unwrap();
    std::fs::create_dir(path("Web")).unwrap();
    std::fs::create_dir(path("New")).unwrap();

    let (before, revision) = (s.prefs.pdf_presets.clone(), s.export_presets_revision());
    for (command, params, message) in [
        ("pdf.preset.save", json!({"name": "New"}), "`New` could not be saved"),
        ("pdf.preset.save", json!({"name": "Web", "description": "changed"}), "`Web` could not be saved"),
        ("pdf.preset.save", json!({"name": "Web", "newName": "Screen"}), "`Screen` could not be saved"),
        ("pdf.preset.delete", json!({"name": "Web"}), "`Web` could not be deleted"),
        ("pdf.preset.import", json!({"data": presets, "replace": true}), "can't be written: `Web` (others imported: 1)"),
    ] {
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(message), "{command} {params}: {e}");
        assert_eq!(s.prefs.pdf_presets, before, "{command} {params}");
        assert_eq!(s.export_presets_revision(), revision, "{command} {params}");
    }
    assert!(!path("Screen").exists(), "a rename whose old file can't be removed leaves no second file");

    // Another session of the folder saved a preset of the new name: the refused rename leaves it.
    let mut other = Session::new();
    other.attach_pdf_preset_store(dir.clone());
    other.execute("pdf.preset.save", &json!({"name": "Screen", "description": "from the other session"})).unwrap();
    let saved = std::fs::read(path("Screen")).unwrap();
    s.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"})).unwrap_err();
    assert_eq!(std::fs::read(path("Screen")).unwrap(), saved);
    // A file there that is too large to put back is not replaced either.
    let mut oversized = saved;
    oversized.resize(usize::try_from(MAX_PRESET_FILE).unwrap() + 1, b' ');
    std::fs::write(path("Screen"), &oversized).unwrap();
    s.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"})).unwrap_err();
    assert_eq!(std::fs::read(path("Screen")).unwrap().len(), oversized.len());
}

/// A rename waits while another process holds the preset folder, and so sees what that process
/// saved under the new name: when the old file can't be removed, that preset comes back.
#[test]
fn a_refused_rename_keeps_what_another_process_saved_while_it_waited() {
    let root = fresh_dir("rename-waits");
    let dir = root.join("PDF Presets");
    let path = |name: &str| dir.join(format!("{}.vcpdfpresets", file_stem(name)));
    let mut s = Session::new();
    s.attach_pdf_preset_store(dir.clone());
    s.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    // A folder in the place of the old file makes its removal fail.
    std::fs::remove_file(path("Web")).unwrap();
    std::fs::create_dir(path("Web")).unwrap();

    let mut held = Some(lock_store(&dir).unwrap());
    let screen = path("Screen");
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || {
        if let Some(lock) = held.take() {
            std::fs::write(&screen, b"from the other process").unwrap();
            drop(lock);
        }
    })));
    let renamed = s.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Screen"}));
    WHILE_GRANTS_LOCKED.set(None);
    let e = renamed.unwrap_err().to_string();
    assert!(e.contains("`Screen` could not be saved"), "{e}");
    assert_eq!(std::fs::read(path("Screen")).ok().as_deref(), Some(&b"from the other process"[..]));
}

/// Two processes start before the preset folder exists: the one that waits for its turn takes the
/// presets the other stored, does not write its own over them, and adds the ones they lack.
#[test]
fn a_session_that_waited_to_fill_the_folder_adds_to_the_presets_that_are_there_by_then() {
    let root = fresh_dir("seed-waits");
    let made = root.join("Made");
    let mut other = Session::new();
    other.attach_pdf_preset_store(made.clone());
    other.execute("pdf.preset.save", &json!({"name": "Web", "description": "from the other process"})).unwrap();

    let dir = root.join("PDF Presets");
    let mut s = Session::new();
    s.execute("pdf.preset.save", &json!({"name": "Web", "description": "from the preferences"})).unwrap();
    s.execute("pdf.preset.save", &json!({"name": "Press"})).unwrap();
    let mut held = Some(lock_store(&dir).unwrap());
    let moved = dir.clone();
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || {
        if let Some(lock) = held.take() {
            std::fs::rename(&made, &moved).unwrap();
            drop(lock);
        }
    })));
    s.attach_pdf_preset_store(dir.clone());
    WHILE_GRANTS_LOCKED.set(None);
    let mut next = Session::new();
    next.attach_pdf_preset_store(dir);
    for (session, name) in [(&mut s, "waited"), (&mut next, "next")] {
        let mut names = saved_names(session);
        names.sort();
        assert_eq!(names, ["Press", "Web"], "{name}");
        let web = session.prefs.pdf_presets.iter().find(|p| p.name == "Web").unwrap();
        assert_eq!(web.description, "from the other process", "{name}");
    }
}

/// While another process keeps the preset folder locked, each command that changes presets gives up
/// after one round of tries and changes neither the session's presets nor the files.
#[test]
fn preset_changes_are_refused_while_another_process_keeps_the_folder_locked() {
    let root = fresh_dir("locked");
    let dir = root.join("PDF Presets");
    let mut s = Session::new();
    s.attach_pdf_preset_store(dir.clone());
    s.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    s.execute("pdf.preset.save", &json!({"name": "Press"})).unwrap();
    let presets = s.execute("pdf.preset.export", &json!({})).unwrap()["data"].clone();
    let files = || {
        let mut names = file_names(&dir);
        names.sort();
        names
    };
    let (before, stored) = (s.prefs.pdf_presets.clone(), files());

    let lock = lock_store(&dir).unwrap();
    let waits = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = waits.clone();
    WHILE_GRANTS_LOCKED.set(Some(Box::new(move || counted.set(counted.get() + 1))));
    for (command, params) in [
        ("pdf.preset.save", json!({"name": "New"})),
        ("pdf.preset.save", json!({"name": "Web", "newName": "Screen"})),
        ("pdf.preset.delete", json!({"name": "Web"})),
        ("pdf.preset.import", json!({"data": presets})),
    ] {
        waits.set(0);
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains("another window or process is changing them"), "{command} {params}: {e}");
        assert_eq!(waits.get(), LOCK_TRIES - 1, "{command} {params}: one turn for all its presets");
        assert_eq!(s.prefs.pdf_presets, before, "{command} {params}");
        assert_eq!(files(), stored, "{command} {params}");
    }
    WHILE_GRANTS_LOCKED.set(None);
    drop(lock);
    s.execute("pdf.preset.delete", &json!({"name": "Web"})).unwrap();
    assert_eq!(saved_names(&mut s), ["Press"]);
}

/// An import leaves out the preset the store refuses and names it; the others are there in this
/// session and the next.
#[test]
fn an_import_names_the_preset_the_store_refuses_and_keeps_the_others() {
    let root = fresh_dir("import-refused");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    for name in ["First", "Second", "Third"] {
        a.execute("pdf.preset.save", &json!({"name": name})).unwrap();
    }
    let presets = a.execute("pdf.preset.export", &json!({})).unwrap()["data"].clone();

    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(dir.join(format!("{}.vcpdfpresets", file_stem("Second")))).unwrap();
    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    let revision = b.export_presets_revision();
    let e = b.execute("pdf.preset.import", &json!({"data": presets})).unwrap_err().to_string();
    assert!(e.contains("can't be written: `Second` (others imported: 2)"), "{e}");
    assert_eq!(saved_names(&mut b), ["First", "Third"]);
    assert_eq!(b.export_presets_revision(), revision + 1, "the presets that were imported count as a change");

    let mut c = Session::new();
    c.attach_pdf_preset_store(dir);
    assert_eq!(saved_names(&mut c), ["First", "Third"]);
}

#[test]
fn a_rename_that_only_changes_case_keeps_one_file() {
    let root = fresh_dir("rename-case");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.attach_pdf_preset_store(dir.clone());
    a.execute("pdf.preset.save", &json!({"name": "Web"})).unwrap();
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB", "description": "renamed"})).unwrap();

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["WEB"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "renamed");
    assert_eq!(file_names(&dir), [format!("{}.vcpdfpresets", file_stem("WEB"))]);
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
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB"})).unwrap_err();
    std::fs::set_permissions(&old, writable).unwrap();
    assert_eq!(saved_names(&mut a), ["Web"]);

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
    a.execute("pdf.preset.save", &json!({"name": "Web", "newName": "WEB", "description": "renamed"})).unwrap_err();
    assert_eq!(saved_names(&mut a), ["Web"]);

    let mut b = Session::new();
    b.attach_pdf_preset_store(dir.clone());
    assert_eq!(saved_names(&mut b), ["Web"]);
    assert_eq!(b.prefs.pdf_presets[0].description, "for screens");
}

#[test]
fn a_folder_that_does_not_exist_yet_takes_the_presets_the_preferences_held() {
    let root = fresh_dir("seed");
    let dir = root.join("PDF Presets");
    let mut a = Session::new();
    a.execute("pdf.preset.save", &json!({"name": "From Preferences"})).unwrap();
    a.attach_pdf_preset_store(dir.clone());
    assert!(dir.is_dir(), "written at once");
    let mut b = Session::new();
    b.attach_pdf_preset_store(dir);
    assert_eq!(saved_names(&mut b), ["From Preferences"]);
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
