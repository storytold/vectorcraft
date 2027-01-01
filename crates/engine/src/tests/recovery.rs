//! Data Recovery: `file.recovery.save/list/restore/discard`, copies removed on save, revert and
//! close, complex documents skipped, each app's own area (another running app's copies are never
//! offered: locks, heartbeats, announcements; a paused app repairs its copies), and the folder
//! store with real file locks.

use std::sync::Arc;

use serde_json::json;

use crate::cmd::recovery::{FolderStore, MemoryStore, RecoveryStore};
use crate::*;

include!("support/recovery.rs");

/// The damage check accepts a read only when it matches the expected length.
#[test]
fn a_damage_check_reads_only_a_file_of_the_expected_length() {
    let scratch = crate::tests_links::Folder::new("recovery-read-length");
    let path = scratch.0.join("copy");
    let bytes = b"draft";
    std::fs::write(&path, bytes).unwrap();
    for (len, expected) in [(4, None), (5, Some(bytes.as_slice())), (6, None)] {
        let file = std::fs::File::open(&path).unwrap();
        assert_eq!(FolderStore::read_if_length(&file, len).unwrap().as_deref(), expected, "{len}");
    }
}

/// A copy written before the installed fonts had been read has the names its file gave the fonts.
#[test]
fn a_restored_copy_looks_up_the_font_names_still_as_its_file_gave_them() {
    const AS_IN_THE_FILE: &str = "SourceSans3-Regular";
    let (family, _) = vectorcraft_text::FontDb::global().by_postscript_name(AS_IN_THE_FILE).expect("the bundled font");
    let (mut s, store) = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let style = vectorcraft_doc::CharStyle { font_family: AS_IN_THE_FILE.into(), ..Default::default() };
    let unresolved = json!([[AS_IN_THE_FILE, style.font_style]]);
    let (layer, id) = (doc.layers[0].id, doc.alloc_id());
    let text = vectorcraft_doc::TextObject::point((20.0, 60.0).into(), "Words", style);
    doc.insert(Some(layer), usize::MAX, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Text(Box::new(text)))).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let details = store.list().unwrap().into_iter().find(|name| name.ends_with(".json")).unwrap();
    let mut meta: serde_json::Value = serde_json::from_slice(&store.read(&details).unwrap()).unwrap();
    meta["unresolved_fonts"] = unresolved;
    store.write(&details, &serde_json::to_vec(&meta).unwrap()).unwrap();

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let doc = &s.doc().unwrap().doc;
    let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node(id).map(|n| &n.kind) else { panic!("the type is restored") };
    assert_eq!(text.runs[0].style.font_family, family);
    assert!(doc.unresolved_fonts.is_empty());
}

/// A copy the fonts change under while it is restored is not marked as laid out in the new ones, so
/// it is laid out again.
#[test]
fn a_copy_the_fonts_change_under_as_it_is_restored_is_laid_out_again() {
    use crate::cmd::fonts::{fonts_changed, generation};

    /// The fonts change each time a copy is written to it.
    struct FontsChange(Arc<MemoryStore>);

    impl RecoveryStore for FontsChange {
        fn list(&self) -> std::result::Result<Vec<String>, String> {
            self.0.list()
        }
        fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
            self.0.read(name)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
            fonts_changed();
            self.0.write(name, bytes)
        }
        fn remove(&self, name: &str) -> std::result::Result<(), String> {
            self.0.remove(name)
        }
        fn location(&self) -> String {
            self.0.location()
        }
        fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
            self.0.lock(area)
        }
    }

    if !crate::tests::in_own_process("tests::recovery::a_copy_the_fonts_change_under_as_it_is_restored_is_laid_out_again") {
        return;
    }
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(Arc::new(FontsChange(store)));
    // Not through `execute`, which lays the document out again right after the command.
    assert_eq!(restored(crate::cmd::recovery::restore(&mut s, &json!({})).unwrap()), 1);
    assert_ne!(s.doc().unwrap().doc.type_measured.get(), generation());
}

/// A copy made before the installed fonts had been read is laid out again as it is restored: the
/// Repeater backdrops in it may have been sampled from type in other fonts.
#[test]
fn a_copy_made_before_the_installed_fonts_were_read_is_laid_out_again() {
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let details = store.list().unwrap().into_iter().find(|name| name.ends_with(".json")).unwrap();
    let mut meta: serde_json::Value = serde_json::from_slice(&store.read(&details).unwrap()).unwrap();
    assert!(meta.get("before_installed_fonts").is_none(), "the fonts had been read, or it has no type");
    meta["before_installed_fonts"] = json!(true);
    store.write(&details, &serde_json::to_vec(&meta).unwrap()).unwrap();

    let mut s = relaunch(&store);
    assert_eq!(restored(crate::cmd::recovery::restore(&mut s, &json!({})).unwrap()), 1);
    assert_eq!(s.doc().unwrap().doc.type_measured.get(), u64::MAX, "measured in no fonts there are now");
    s.execute("select.all", &json!({})).unwrap();
    assert_ne!(s.doc().unwrap().doc.type_measured.get(), u64::MAX, "laid out by the next command");
}

/// A removal that finds the copy missing because a file is on the way to it (how Windows reports a
/// file in the way) names that file. A copy that is just not there still counts as removed.
#[test]
fn a_removal_reported_missing_names_a_file_in_the_way() {
    let base = std::env::temp_dir().join(format!("vc-recovery-remove-in-way-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("file");
    std::fs::write(&file, b"").unwrap();
    let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let behind = FolderStore::removed(&file.join("recovery").join("1-1").join("Untitled-1-1.vectorcraft"), Err(missing()));
    let gone = FolderStore::removed(&base.join("recovery").join("1-1").join("Untitled-1-1.vectorcraft"), Err(missing()));
    let _ = std::fs::remove_dir_all(&base);
    let named = format!("{} is not a folder: ", file.display());
    assert!(behind.as_ref().is_err_and(|e| e.starts_with(&named)), "{behind:?}");
    assert_eq!(gone, Ok(()));
}

/// Another app tidied an empty area away between this app making it and locking it: the area is
/// busy, not held and not an error.
#[test]
fn an_area_tidied_away_before_it_is_locked_is_busy() {
    use cmd::recovery::Lock;
    let base = std::env::temp_dir().join(format!("vc-recovery-tidied-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let store = FolderStore::new(&base);
    drop(store.lock("5-1").unwrap());
    let area = base.join("5-1");
    let path = area.join(".lock");
    let open = |create: bool| std::fs::OpenOptions::new().read(true).write(true).create(create).truncate(false).open(&path).unwrap();
    // The lock file was opened, then removed before it was locked.
    let opened = open(false);
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(FolderStore::take(opened, &path), Ok(Lock::Busy)));
    // The folder went before it was checked or its lock file opened.
    std::fs::remove_dir_all(&area).unwrap();
    assert!(matches!(FolderStore::lock_area(&area), Ok(Lock::Busy)));
    // A lock file made again under the same name is not the one opened, also where it keeps the
    // removed one's creation time (NTFS does within 15 seconds).
    #[cfg(any(unix, windows))]
    {
        std::fs::create_dir_all(&area).unwrap();
        let opened = open(true);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(FolderStore::take(opened, &path), Ok(Lock::Busy)));
        assert!(matches!(FolderStore::take(open(false), &path), Ok(Lock::Held(_))));
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A dropped hold frees its area while a copy of the lock file's handle is open, as a child
/// process that is starting holds one: the area can be locked again.
#[test]
fn a_dropped_hold_frees_the_area_while_a_copy_of_its_handle_is_open() {
    use cmd::recovery::Lock;
    let base = std::env::temp_dir().join(format!("vc-recovery-copied-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let store = FolderStore::new(&base);
    let Ok(Lock::Held(hold)) = store.lock("6-1") else { panic!("the area is locked") };
    let copy = hold.downcast_ref::<crate::store::LockedFile>().map(|locked| locked.file().try_clone().unwrap());
    assert!(copy.is_some(), "the hold is the locked file");
    drop(hold);
    assert!(matches!(store.lock("6-1"), Ok(Lock::Held(_))), "a dropped hold frees the area");
    drop(copy);
    let _ = std::fs::remove_dir_all(&base);
}

/// Opening an area's lock file failed. When the folder went after it was checked, or the lock file
/// is there but can't be opened (a removed lock file that another app still has open, on file
/// systems that keep it until it is closed), the area is busy. A lock file that can't be made is an
/// error.
#[test]
fn a_lock_file_that_is_gone_or_cannot_be_opened_is_busy() {
    use cmd::recovery::Lock;
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    let base = std::env::temp_dir().join(format!("vc-recovery-unopened-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join(".lock");
    let failed = |kind: std::io::ErrorKind| FolderStore::open_failed(kind.into(), &path);
    assert!(matches!(failed(NotFound), Ok(Lock::Busy)));
    assert!(failed(PermissionDenied).is_err());
    std::fs::write(&path, b"").unwrap();
    assert!(matches!(failed(PermissionDenied), Ok(Lock::Busy)));
    #[cfg(unix)]
    if !rustix::process::geteuid().is_root() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        // A lock file that is there but can't be opened.
        let area = base.join("5-1");
        std::fs::create_dir(&area).unwrap();
        std::fs::write(area.join(".lock"), b"").unwrap();
        mode(&area.join(".lock"), 0o400);
        assert!(matches!(FolderStore::lock_area(&area), Ok(Lock::Busy)));
        // A folder in which no lock file can be made.
        let area = base.join("5-2");
        std::fs::create_dir(&area).unwrap();
        mode(&area, 0o500);
        let r = FolderStore::lock_area(&area);
        mode(&area, 0o700);
        assert!(r.is_err());
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A folder store in which another app tidies the first area away as soon as it is made.
struct TidiedFirst {
    inner: FolderStore,
    dir: std::path::PathBuf,
    first: std::sync::atomic::AtomicBool,
}

impl RecoveryStore for TidiedFirst {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.inner.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.inner.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.inner.remove(name)
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn areas(&self) -> std::result::Result<Vec<String>, String> {
        self.inner.areas()
    }
    fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
        if !self.first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return self.inner.lock(area);
        }
        let dir = self.dir.join(area);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        FolderStore::lock_area(&dir)
    }
    fn remove_area(&self, area: &str) {
        self.inner.remove_area(area)
    }
}

#[test]
fn a_recovery_save_takes_the_next_area_when_the_first_is_tidied_away() {
    let dir = std::env::temp_dir().join(format!("vc-recovery-next-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(TidiedFirst { inner: FolderStore::new(&dir), dir: dir.clone(), first: true.into() });
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    let area = s.recovery.own_area().unwrap().to_string();
    assert!(area.ends_with("-2"), "{area}");
    assert_eq!(r["saved"][0]["file"], format!("{area}/Untitled-1-1").as_str(), "{r}");
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Type laid out again after a font change replaces the document on show and the saved one, not the
/// one a dialog's preview started from: that still counts as saved.
#[test]
fn a_change_that_is_no_edit_during_a_dialog_preview_needs_no_copy() {
    let (mut s, store) = session();
    s.doc_mut().unwrap().mark_saved();
    s.begin_interaction("Move").unwrap();
    let st = s.doc_mut().unwrap();
    st.interaction.as_mut().unwrap().dialog_preview = true;
    let next = st.doc.peek_next_id() + 10;
    st.change_unsaved(|d| Arc::make_mut(d).raise_next_id(next));
    assert!(!Arc::ptr_eq(st.confirmed_doc(), &st.doc));
    assert!(!st.has_unsaved_work());
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(r["saved"].as_array().unwrap().is_empty(), "{r}");
    assert!(copies(store.as_ref()).is_empty());
}

/// A crash between writing a copy's document and its details, after a script's command changed
/// the document since the last copy, restores the document as one a script opened.
#[test]
fn a_crash_between_a_copys_document_and_its_details_keeps_a_scripts_change() {
    let store = Arc::new(MemoryStore::default());
    let mut s = session_in(&store);
    s.execute("file.recovery.save", &json!({})).unwrap();
    let source = "vc.run('shape.ellipse', {x: 80, y: 20, width: 20, height: 20});";
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    assert!(s.doc().unwrap().by_script.is_some(), "the script's command changed the document");
    let doc = vectorcraft_doc::Document::clone(&s.doc().unwrap().doc);
    s.recovery.set_store(Arc::new(DiesAfterDocument { inner: store.clone(), dead: Default::default() }));
    assert!(s.execute("file.recovery.save", &json!({})).is_err(), "the details weren't written");
    drop(s);
    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let count = |d: &vectorcraft_doc::Document| d.layers.iter().map(|l| l.count()).sum::<usize>();
    assert_eq!(count(&s.doc().unwrap().doc), count(&doc), "the new document is in");
    assert!(s.doc().unwrap().by_script.is_some(), "restored as a document a script opened");
}

/// A crash while a restore moves a copy into the app's own area leaves no copy that a later
/// restore opens without its details: a script's change is kept.
#[test]
fn a_crash_while_a_copy_is_restored_keeps_a_scripts_change() {
    let store = Arc::new(MemoryStore::default());
    let mut s = session_in(&store);
    let source = "vc.run('shape.ellipse', {x: 80, y: 20, width: 20, height: 20});";
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(Arc::new(DiesAfterDocument { inner: store.clone(), dead: Default::default() }));
    let _ = s.execute("file.recovery.restore", &json!({}));
    drop(s);
    let mut s = relaunch(&store);
    assert!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()) >= 1);
    for st in s.documents().iter().filter(|st| st.recovered) {
        assert!(st.by_script.is_some(), "every restored copy keeps the script's change: {}", st.title());
    }
}

/// A copy whose details entry is missing or can't be parsed restores as a document a script
/// opened, and so does the copy that restore writes, after a later crash; a valid details entry
/// without the script's mark restores as the person left it.
#[test]
fn a_copy_without_readable_details_restores_as_a_scripts_document() {
    let cases: [Option<&[u8]>; 3] = [Some(b"{ not json"), None, Some(b"{}")];
    for details in cases {
        let store = Arc::new(MemoryStore::default());
        let mut s = session_in(&store);
        let r = s.execute("file.recovery.save", &json!({})).unwrap();
        let entry = format!("{}.json", r["saved"][0]["file"].as_str().unwrap());
        drop(s);
        match details {
            Some(bytes) => store.write(&entry, bytes).unwrap(),
            None => store.remove(&entry).unwrap(),
        }
        let by_script = details != Some(b"{}".as_slice());
        for round in 1..=2 {
            let mut s = relaunch(&store);
            assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1, "{details:?}, restore {round}");
            assert_eq!(s.doc().unwrap().by_script.is_some(), by_script, "{details:?}, restore {round}");
        }
    }
}

/// Work canceled once a copy is started, between a file and its receipt, still finishes the copy:
/// a restore opens it, a save records it, and every file of it is the store's own.
#[test]
fn a_copy_that_was_started_is_finished_when_the_work_is_canceled() {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let scratch = crate::tests_links::Folder::new("recovery-cancel-receipt");
    let root = &scratch.0;
    let store = FolderStore::new(root);
    let token_at_receipt = || {
        let token = CancelToken::new();
        let raised = token.clone();
        cmd::recovery::BEFORE_RECEIPT.set(Some(Box::new(move || raised.cancel())));
        token
    };
    let owned = |file: &str| [".vectorcraft", ".json"].iter().all(|ext| store.owns(&format!("{file}{ext}")));

    // A single entry.
    let cmd::recovery::Lock::Held(hold) = store.lock("7-1").unwrap() else { panic!("expected a held area") };
    let token = token_at_receipt();
    scope(&token, None, || store.write("7-1/note-1.json", b"{}")).unwrap();
    assert!(token.is_cancelled() && store.owns("7-1/note-1.json"));
    assert!(scope(&token, None, || store.write("7-1/note-2.json", b"{}")).is_err(), "canceled work starts no entry");
    assert!(!root.join("7-1/note-2.json").exists());
    drop(hold);

    // A save.
    let mut current = other_app(root);
    current.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    current.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let token = token_at_receipt();
    let r = scope(&token, None, || current.execute("file.recovery.save", &json!({}))).unwrap();
    assert!(token.is_cancelled());
    let file = r["saved"][0]["file"].as_str().unwrap().to_string();
    assert!(owned(&file));
    drop(current);

    // A restore.
    let mut next = other_app(root);
    let token = token_at_receipt();
    let r = scope(&token, None, || next.execute("file.recovery.restore", &json!({ "file": file }))).unwrap();
    assert!(token.is_cancelled());
    assert_eq!(next.documents().len(), 1);
    assert!(owned(r["restored"][0]["file"].as_str().unwrap()), "{r}");
    assert!(!root.join(format!("{file}.vectorcraft")).exists(), "the copy moved");
}

/// Two apps can both find that a marked area has no lock file. The one whose lock file comes second
/// locks the one that is there.
#[test]
fn an_area_whose_lock_file_another_app_just_made_can_be_locked() {
    use cmd::recovery::Lock;
    let scratch = crate::tests_links::Folder::new("recovery-lock-made-meanwhile");
    let root = &scratch.0;
    let Ok(Lock::Held(hold)) = FolderStore::new(root).lock("8-1") else { panic!("expected a held area") };
    let dir = root.join("8-1");
    assert!(matches!(FolderStore::lock_area(&dir), Ok(Lock::Busy)));
    drop(hold);
    assert!(matches!(FolderStore::lock_area(&dir), Ok(Lock::Held(_))));
}

/// A draft stays available to List and Restore All when replaced details name a saved file.
#[test]
fn replaced_details_cannot_hide_a_recovery_copy() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-saved-details");
    let root = scratch.0.join("recovery");
    let saved = scratch.0.join("saved.vectorcraft");
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    other.execute("document.save", &json!({"path": saved})).unwrap();
    let version = cmd::recovery::FileVersion::holding(saved.to_str().unwrap(), &std::fs::read(&saved).unwrap());

    let mut current = other_app(&root);
    current.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    current.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let r = current.execute("file.recovery.save", &json!({})).unwrap();
    let file = r["saved"][0]["file"].as_str().unwrap();
    drop(current);

    let details = format!("{file}.json");
    let store = FolderStore::new(&root);
    std::fs::write(root.join(&details), serde_json::to_vec(&json!({"title": "Saved", "saved_files": [version]})).unwrap()).unwrap();
    assert!(!store.owns(&details));
    let listed = other_app(&root).execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!(listed["copies"][0]["file"], file, "{listed}");
    assert_eq!(listed["copies"][0]["copyOnly"], true, "{listed}");
    assert_eq!(restored(other_app(&root).execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert!(store.owns(&format!("{file}.vectorcraft")));
}

/// Two drafts of documents that embed the same image, with their shared image entry.
fn drafts_with_shared_image(scratch: &crate::tests_links::Folder) -> (std::path::PathBuf, [String; 2], String) {
    let root = scratch.0.join("recovery");
    let source = scratch.file("image.png");
    std::fs::write(&source, crate::tests_links::png(2, 2, crate::tests_links::RED)).unwrap();
    let mut s = other_app(&root);
    for _ in 0..2 {
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        s.execute("file.place", &json!({"path": source, "link": false})).unwrap();
    }
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    let drafts: Vec<_> = r["saved"].as_array().unwrap().iter().map(|copy| copy["file"].as_str().unwrap().to_string()).collect();
    let drafts = drafts.try_into().unwrap();
    let blobs: Vec<_> = FolderStore::new(&root).list().unwrap().into_iter().filter(|name| name.ends_with(".blob")).collect();
    let [blob] = blobs.try_into().unwrap();
    (root, drafts, blob)
}

#[test]
fn named_discard_warns_about_a_replaced_image_while_another_copy_remains() {
    let scratch = crate::tests_links::Folder::new("recovery-discard-replaced-image");
    let (root, [discarded, remaining], blob) = drafts_with_shared_image(&scratch);
    let store = FolderStore::new(&root);
    let path = root.join(&blob);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert!(store.recorded(&blob) && !store.owns(&blob));

    let mut s = other_app(&root);
    let r = s.execute("file.recovery.discard", &json!({"file": discarded})).unwrap();
    assert_eq!(r["discarded"], json!([discarded]), "{r}");
    assert!(!r["warnings"].as_array().unwrap().is_empty(), "{r}");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(store.owns(&format!("{remaining}.vectorcraft")));
}

#[test]
fn named_discard_keeps_the_receipt_for_a_missing_image_another_copy_uses() {
    let scratch = crate::tests_links::Folder::new("recovery-discard-shared-image");
    let (root, [discarded, remaining], blob) = drafts_with_shared_image(&scratch);
    let store = FolderStore::new(&root);
    let image = root.join(&blob);
    let moved = scratch.0.join("moved.blob");
    std::fs::rename(&image, &moved).unwrap();
    let mut s = other_app(&root);
    let r = s.execute("file.recovery.discard", &json!({"file": discarded})).unwrap();
    assert_eq!(r["discarded"], json!([discarded]), "{r}");
    assert_eq!(r["warnings"], json!([]), "{r}");

    std::fs::rename(&moved, &image).unwrap();
    let listed = s.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!(listed["copies"][0]["file"], remaining, "{listed}");
    assert_eq!(listed["copies"][0]["copyOnly"], false, "{listed}");
    assert!(store.owns(&blob));

    std::fs::rename(&image, &moved).unwrap();
    let r = s.execute("file.recovery.discard", &json!({"file": remaining})).unwrap();
    assert_eq!(r["discarded"], json!([remaining]), "{r}");
    assert_eq!(r["warnings"], json!([]), "{r}");
    assert!(!store.wrote(&blob));
}
