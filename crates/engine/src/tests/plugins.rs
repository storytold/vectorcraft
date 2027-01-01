//! WebAssembly plug-ins (#121): object filters through `plugin.run` (one undo step,
//! transactional), live-effect plug-ins in appearance stacks, and the `plugin.*` management
//! commands.

use craft_geom::{PathData, Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_plugins::wat as tpl;

use crate::*;

mod geometry_limit;

include!("support/shared/plugins.rs");
include!("support/plugins.rs");

/// A command a script runs loads a plug-in folder's files through the script's read gate also
/// without automation roots: a link in a folder the script may read, to a module outside it, is
/// refused whether or not its name is valid text.
#[cfg(unix)]
#[test]
fn a_script_loads_no_plugin_from_outside_its_folder_through_a_name_that_is_not_text() {
    use crate::file_access::{ScriptGate, ScriptScope, with_script_gate};
    use std::os::unix::ffi::OsStrExt;
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::tests_links::Folder::new("plugin-script-name-not-text");
    let (inside, outside) = (base.0.join("in"), base.0.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let (text_id, bytes_id) = ("test.engine.script.textname", "test.engine.script.bytesname");
    let mut links = 0;
    for (id, file, link) in [(text_id, "text.wasm", &b"a.wasm"[..]), (bytes_id, "bytes.wasm", &b"b\xff.wasm"[..])] {
        let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
        std::fs::write(outside.join(file), wat::parse_str(src).unwrap()).unwrap();
        match std::os::unix::fs::symlink(outside.join(file), inside.join(std::ffi::OsStr::from_bytes(link))) {
            Ok(()) => links += 1,
            // APFS refuses a name that isn't valid UTF-8 with EILSEQ (92 on macOS), so on macOS only the text name is made.
            Err(e) if cfg!(target_os = "macos") && std::str::from_utf8(link).is_err() && e.raw_os_error() == Some(92) => {
                eprintln!("{link:?} not made: {e}")
            }
            Err(e) => panic!("{e}"),
        }
    }
    let gate = ScriptGate {
        read: ScriptScope::of_folder(&inside),
        write: ScriptScope::default(),
        documents: vec![],
        held: vec![],
        linked: Default::default(),
        also: None,
    };
    let mut s = session();
    let folder = inside.to_string_lossy().to_string();
    let r = with_script_gate(gate, || s.execute("plugin.reload", &json!({"path": folder})));
    let installed = [text_id, bytes_id].map(vectorcraft_plugins::registry::remove);
    assert_eq!(installed, [false, false], "a script loaded a module from outside its folder: {r:?}");
    let r = r.unwrap();
    assert_eq!(r["loaded"], json!([]), "{r}");
    assert_eq!(r["failed"].as_array().map(Vec::len), Some(links), "{r}");
}

/// A plug-in file in a folder that may be read loads also when its name is not valid text: for a caller that is
/// confined to read roots, and for a command that a script runs.
#[cfg(any(unix, windows))]
#[test]
fn a_plugin_whose_file_name_is_not_text_loads_from_a_folder_that_may_be_read() {
    use crate::file_access::{AutomationRoots, ScriptGate, ScriptScope, confine, with_script_gate};
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let folder = crate::tests_links::Folder::new("plugin-own-name-not-text");
    let id = "test.engine.own.bytesname";
    #[cfg(unix)]
    let mut name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
    #[cfg(windows)]
    let mut name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    name.push(".wasm");
    let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
    match std::fs::write(folder.0.join(name), wat::parse_str(src).unwrap()) {
        Ok(()) => {}
        // APFS refuses a name that isn't valid UTF-8 with EILSEQ (92 on macOS).
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => {
            eprintln!("skipped: no file with such a name can be made here: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    }
    let roots = AutomationRoots::new(&[&folder.0], &[]).unwrap();
    let gate = ScriptGate {
        read: ScriptScope::of_folder(&folder.0),
        write: ScriptScope::default(),
        documents: vec![],
        held: vec![],
        linked: Default::default(),
        also: None,
    };
    let mut s = session();
    let path = json!({"path": folder.0.to_string_lossy()});
    let confined = confine(roots.as_ref(), || s.execute("plugin.reload", &path));
    let installed = vectorcraft_plugins::registry::remove(id);
    let scripted = with_script_gate(gate, || s.execute("plugin.reload", &path));
    let installed = [installed, vectorcraft_plugins::registry::remove(id)];
    assert_eq!(installed, [true, true], "{confined:?} {scripted:?}");
    for r in [confined.unwrap(), scripted.unwrap()] {
        assert_eq!((&r["loaded"], &r["failed"]), (&json!([id]), &json!([])), "{r}");
    }
}

/// A plug-in file a load has opened is checked by its real path in the scope the load began in,
/// also on another thread: inside the read root it passes, outside it is refused, and so is a file
/// the system failed to name. The refusal names a file outside the root by its file name alone.
/// Without roots a file the system failed to name passes.
#[cfg(any(unix, windows))]
#[test]
fn an_opened_plugin_file_is_checked_in_the_scope_the_load_began_in() {
    use crate::file_access::{AutomationRoots, ScopeHandle, confine};
    let base = crate::tests_links::Folder::new("plugin-opened-check");
    // A path of a file in the folder outside the read root holds this name.
    let away = "out-of-root";
    let (inside, outside) = (base.0.join("in"), base.0.join(away));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let (inside, outside) = (std::fs::canonicalize(&inside).unwrap(), std::fs::canonicalize(&outside).unwrap());
    let roots = AutomationRoots::new(&[&inside], &[]).unwrap();
    let check = confine(roots.as_ref(), || crate::cmd::plugin::opened_check(ScopeHandle::capture_now()));
    let (a, b) = (inside.join("a.wasm"), outside.join("b.wasm"));
    let (a, b, unnamed) = std::thread::spawn(move || (check(Some(&a)), check(Some(&b)), check(None))).join().unwrap();
    assert_eq!(a, Ok(()));
    assert!(b.as_ref().is_err_and(|e| e.ends_with(": b.wasm") && !e.contains(away)), "{b:?}");
    assert!(unnamed.as_ref().is_err_and(|e| e.starts_with("automation path rejected")), "{unnamed:?}");
    let unconfined = crate::cmd::plugin::opened_check(ScopeHandle::capture_now());
    assert_eq!(std::thread::spawn(move || unconfined(None)).join().unwrap(), Ok(()));
}

/// The files and folders in the plug-in store `dir`, without the file windows lock while they
/// change it.
fn store_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().filter(|e| e.as_ref().is_ok_and(|e| e.file_name() != crate::store::DISABLED_LOCK)).count()
}

/// #2541: a plug-in installed in a session with a plug-in store is installed again in the next
/// session that attaches the store, and Remove Plug-in takes it out of the store.
#[test]
fn installed_plugins_are_kept_in_the_store() {
    let folder = crate::tests_links::Folder::new("plugin-store");
    let id = "test.engine.stored";
    let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_wat(&mut s, &src);
    assert_eq!(store_files(&folder.0), 1, "one file in the store");
    vectorcraft_plugins::registry::remove(id);

    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "installed again from the store");
    run(&mut next, "plugin.remove", json!({"id": id}));
    assert_eq!(store_files(&folder.0), 0, "removed from the store");

    // A file that isn't a plug-in is skipped; the store still attaches.
    std::fs::write(folder.0.join("broken.wasm"), b"\0asm?").unwrap();
    let mut third = session();
    third.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_none());
}

/// Held by the tests that set [`crate::store::BEFORE_STORED_LOAD`].
static STORED_HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A stored module's load waits on its worker thread until the test lets it go
/// ([`crate::store::BEFORE_STORED_LOAD`]). The hook is cleared when this is dropped.
struct HeldLoad {
    _lock: std::sync::MutexGuard<'static, ()>,
    entered: std::sync::Arc<std::sync::atomic::AtomicBool>,
    go: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    gave_up: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl HeldLoad {
    /// Holds the load of the file at `path` until [`HeldLoad::release`] or the drop. A load that
    /// runs on the thread that made this one is not held, since nothing could let it go: it goes
    /// ahead at once and says so in `gave_up`.
    fn new(path: std::path::PathBuf) -> HeldLoad {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Condvar, Mutex};
        let lock = STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner());
        let (entered, gave_up) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let go = Arc::new((Mutex::new(false), Condvar::new()));
        let (e, g, q) = (entered.clone(), go.clone(), gave_up.clone());
        let test_thread = std::thread::current().id();
        *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move |p: &std::path::Path| {
            if p != path {
                return;
            }
            e.store(true, Ordering::SeqCst);
            if std::thread::current().id() == test_thread {
                q.store(true, Ordering::SeqCst);
                return;
            }
            let (open, opened) = &*g;
            let mut open = open.lock().unwrap_or_else(|e| e.into_inner());
            while !*open {
                open = opened.wait(open).unwrap_or_else(|e| e.into_inner());
            }
        }));
        HeldLoad { _lock: lock, entered, go, gave_up }
    }

    fn entered(&self) -> bool {
        self.entered.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn release(&self) {
        let (open, opened) = &*self.go;
        *open.lock().unwrap_or_else(|e| e.into_inner()) = true;
        opened.notify_all();
    }

    fn gave_up(&self) -> bool {
        self.gave_up.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for HeldLoad {
    fn drop(&mut self) {
        self.release();
        *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The rows of `plugin.list`'s `failed` as (file, from).
fn failed_rows(s: &mut Session) -> Vec<(String, String)> {
    let list = run(s, "plugin.list", json!({}));
    list["failed"].as_array().unwrap().iter().map(|r| (r["file"].as_str().unwrap().to_string(), r["from"].as_str().unwrap().to_string())).collect()
}

/// A stored module whose load panics is listed as failed while the store's other plug-in installs,
/// and `plugin.retry` installs it once its load no longer panics.
#[test]
fn a_stored_plugin_whose_load_panicked_is_listed_and_loads_on_retry() {
    let (folder, broken) = store_with("plugin-store-retry", "test.engine.retrypanics");
    let good = folder.0.join("test.engine.retryloads.wasm");
    std::fs::write(&good, wat::parse_str(tpl::returning(&tpl::manifest("test.engine.retryloads", "filter", "{}"), r#"{"objects":[]}"#)).unwrap())
        .unwrap();
    let file = broken.display().to_string();
    let mut s = session();
    {
        let _lock = STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner());
        let target = broken.clone();
        *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
            if p == target {
                panic!("a load that panics");
            }
        }));
        s.attach_plugin_store(folder.0.clone());
        *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    assert!(vectorcraft_plugins::registry::get("test.engine.retryloads").is_some(), "the other stored plug-in installs");
    assert!(vectorcraft_plugins::registry::get("test.engine.retrypanics").is_none());
    let list = run(&mut s, "plugin.list", json!({}));
    let row = list["failed"].as_array().unwrap().iter().find(|r| r["file"] == json!(file)).cloned();
    assert!(row.as_ref().is_some_and(|r| r["from"] == "store" && r["error"].as_str().unwrap().contains("panicked")), "{list}");

    // Under read roots that leave the store out, the client names it by its file name and its file
    // isn't read again.
    let elsewhere = crate::tests_links::Folder::new("plugin-store-retry-roots");
    let roots = crate::file_access::AutomationRoots::new(&[&elsewhere.0], &[]).unwrap();
    let name = "test.engine.retrypanics.wasm";
    let r = crate::file_access::confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": name}))).unwrap();
    assert_eq!((&r["retried"][0]["file"], &r["retried"][0]["loaded"]), (&json!(name), &json!(false)), "{r}");
    assert!(vectorcraft_plugins::registry::get("test.engine.retrypanics").is_none(), "not loaded outside the roots");

    let r = run(&mut s, "plugin.retry", json!({"file": file}));
    assert_eq!(r["retried"], json!([{"file": file, "loaded": true, "id": "test.engine.retrypanics"}]), "{r}");
    assert!(vectorcraft_plugins::registry::get("test.engine.retrypanics").is_some(), "installed on retry");
    assert!(!failed_rows(&mut s).iter().any(|(f, _)| *f == file), "no longer listed as failed");
    assert!(s.execute("plugin.retry", &json!({"file": file})).is_err(), "a file that didn't fail is refused");
    run(&mut s, "plugin.remove", json!({"id": "test.engine.retrypanics"}));
    run(&mut s, "plugin.remove", json!({"id": "test.engine.retryloads"}));
}

/// Under automation read roots that hold the plug-in store, `plugin.retry` reads a stored file only
/// when its real path, once open, is inside them: a link to a file elsewhere put in the file's place
/// after its path was checked is refused, both when it is there as the file is opened to load and
/// when it is put there before the file is read again to compare. The failure the store keeps for
/// the file names no path or read root, also when the link changed the file's stamp. When the file
/// goes away after its module loaded, the retry reports that it changed or went away, not a
/// refusal. The file itself installs.
#[cfg(unix)]
#[test]
fn a_retried_stored_plugin_is_checked_where_a_link_put_in_its_place_leads() {
    use crate::file_access::{AutomationRoots, confine};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Unhook {
        _lock: std::sync::MutexGuard<'static, ()>,
    }
    impl Drop for Unhook {
        fn drop(&mut self) {
            *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *crate::store::AFTER_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    let id = "test.engine.retrylinked";
    let base = crate::tests_links::Folder::new("plugin-store-retry-linked");
    // A path of a file in the folder outside the read root holds this name.
    let away = "out-of-root";
    let (store, outside) = (base.0.join("store"), base.0.join(away));
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let stored = store.join(format!("{}.wasm", crate::store::file_stem(id)));
    // Not a module, so the store lists it as failed.
    std::fs::write(&stored, b"\0asm?").unwrap();
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.clone());
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())));

    // The file elsewhere has the module's length and modified time, so a link to it keeps the stored
    // file's stamp. It holds other bytes: a read of it fails to load or to compare, and only the
    // check of the open file gives the read root's refusal.
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let write = |path: &std::path::Path, bytes: &[u8]| {
        std::fs::write(path, bytes).unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
    };
    let elsewhere = outside.join("elsewhere.wasm");
    let newer = outside.join("newer.wasm");
    let other_bytes: Vec<u8> = module.iter().rev().copied().collect();
    write(&elsewhere, &other_bytes);
    write(&newer, &other_bytes);
    std::fs::File::options().write(true).open(&newer).unwrap().set_modified(modified + std::time::Duration::from_secs(60)).unwrap();
    let roots = AutomationRoots::new(&[&store], &[]).unwrap();
    let _unhook = Unhook { _lock: STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner()) };
    // A link with the same stamp is put in place before each open, then one with a newer stamp before the first open.
    for (hook, to, name) in [
        (&crate::store::BEFORE_STORED_LOAD, &elsewhere, "elsewhere.wasm"),
        (&crate::store::AFTER_STORED_LOAD, &elsewhere, "elsewhere.wasm"),
        (&crate::store::BEFORE_STORED_LOAD, &newer, "newer.wasm"),
    ] {
        std::fs::remove_file(&stored).unwrap();
        write(&stored, &module);
        let linked = std::sync::Arc::new(AtomicBool::new(false));
        let (target, to, done) = (stored.clone(), to.clone(), linked.clone());
        *hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
            if p == target {
                std::fs::remove_file(p).unwrap();
                std::os::unix::fs::symlink(&to, p).unwrap();
                done.store(true, Ordering::SeqCst);
            }
        }));
        let r = confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": file}))).unwrap();
        *hook.lock().unwrap_or_else(|e| e.into_inner()) = None;
        assert!(linked.load(Ordering::SeqCst), "the link was not put in place while the file loaded");
        let why = r["retried"][0]["error"].as_str().unwrap_or_default();
        assert!(why.starts_with("automation path rejected") && why.ends_with(&format!(": {name}")), "{r}");
        assert!(!r.to_string().contains(away), "no path outside the root: {r}");
        assert!(vectorcraft_plugins::registry::get(id).is_none(), "installed through a link to a file outside the read root");
        let list = s.execute("plugin.list", &json!({})).unwrap();
        let failed = list["failed"].as_array().unwrap().iter().find(|row| row["file"] == file && row["from"] == "store").unwrap();
        assert_eq!(failed["error"], "a retry's read check refused the file it opened", "{list}");
    }

    // A load that fails after the check refused its file, here by a panic, keeps the refusal: the
    // reply and the store don't give the failure of the load instead.
    std::fs::remove_file(&stored).unwrap();
    write(&stored, &module);
    let (target, to) = (stored.clone(), elsewhere.clone());
    *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
        if p == target {
            std::fs::remove_file(p).unwrap();
            std::os::unix::fs::symlink(&to, p).unwrap();
        }
    }));
    let panicked = std::sync::Arc::new(AtomicBool::new(false));
    let (target, done) = (stored.clone(), panicked.clone());
    *crate::store::AFTER_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
        if p == target {
            done.store(true, Ordering::SeqCst);
            panic!("a load that panics once its file was refused");
        }
    }));
    let r = confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": file}))).unwrap();
    *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *crate::store::AFTER_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    assert!(panicked.load(Ordering::SeqCst), "the load did not panic");
    let why = r["retried"][0]["error"].as_str().unwrap_or_default();
    assert!(why.starts_with("automation path rejected") && why.ends_with(": elsewhere.wasm"), "{r}");
    let list = s.execute("plugin.list", &json!({})).unwrap();
    let failed = list["failed"].as_array().unwrap().iter().find(|row| row["file"] == file && row["from"] == "store").unwrap();
    assert_eq!(failed["error"], "a retry's read check refused the file it opened", "{list}");

    std::fs::remove_file(&stored).unwrap();
    write(&stored, &module);
    let removed = std::sync::Arc::new(AtomicBool::new(false));
    let (target, done) = (stored.clone(), removed.clone());
    let hook = &crate::store::AFTER_STORED_LOAD;
    *hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
        if p == target {
            std::fs::remove_file(p).unwrap();
            done.store(true, Ordering::SeqCst);
        }
    }));
    let r = confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": file}))).unwrap();
    *hook.lock().unwrap_or_else(|e| e.into_inner()) = None;
    assert!(removed.load(Ordering::SeqCst), "the file was not removed while it loaded");
    assert_eq!(r["retried"][0]["error"], "it changed or went away while it loaded", "{r}");
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "installed after the stored file was removed");

    write(&stored, &module);
    let r = confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": file}))).unwrap();
    assert_eq!(r["retried"], json!([{"file": file, "loaded": true, "id": id}]), "{r}");
    assert!(vectorcraft_plugins::registry::remove(id), "the stored file itself installs");
}

/// A retry reads no byte of a stored file that its check refuses, neither before nor after the
/// check, at either open. The check keeps a copy of each file handle it is given; a copy shares the
/// read position of the handle the load reads, so a position of 0 shows that nothing was read.
#[cfg(any(unix, windows))]
#[test]
fn a_retry_reads_nothing_of_a_stored_file_its_check_refuses() {
    use std::io::Seek;
    use std::sync::{Arc, Mutex};
    let id = "test.engine.retryunread";
    let (folder, stored) = store_with("plugin-store-retry-unread", id);
    let module = std::fs::read(&stored).unwrap();
    std::fs::write(&stored, b"\0asm?").unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    std::fs::write(&stored, &module).unwrap();
    for refused_open in [1, 2] {
        // Each open's position at the check, and a copy of its handle.
        let opens = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&opens);
        let check = Arc::new(move |f: &std::fs::File, _: &std::path::Path| {
            let mut copy = f.try_clone().unwrap();
            let at = copy.stream_position().unwrap();
            let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.push((at, copy));
            if seen.len() == refused_open { Err(("listed by the store".to_string(), "returned by the retry".to_string())) } else { Ok(()) }
        });
        assert_eq!(s.retry_stored_plugin(&stored, check), Err("returned by the retry".to_string()));
        assert_eq!(crate::store::stored_failure(&stored).as_deref(), Some("listed by the store"));
        let mut opens = opens.lock().unwrap_or_else(|e| e.into_inner());
        let read: Vec<(u64, u64)> = opens.iter_mut().map(|(at, copy)| (*at, copy.stream_position().unwrap())).collect();
        // Only the file accepted at the first open is read, to its end.
        let expected = if refused_open == 1 { vec![(0, 0)] } else { vec![(0, module.len() as u64), (0, 0)] };
        assert_eq!(read, expected, "the positions at the check and after the load, refused at open {refused_open}");
    }
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing refused installs");
}

/// A retry doesn't wait for a writer when a named pipe takes a stored file's place while it loads,
/// before the first open or before the file is opened again to compare: the check is given the open
/// pipe, and the file is listed as changed.
#[cfg(unix)]
#[test]
fn a_retry_opens_a_named_pipe_put_in_a_stored_files_place_without_waiting() {
    use std::sync::{Arc, Mutex};
    let id = "test.engine.retrypiped";
    let (folder, stored) = store_with("plugin-store-retry-piped", id);
    let module = std::fs::read(&stored).unwrap();
    std::fs::write(&stored, b"\0asm?").unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let _lock = STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    // Each open given to the check, as whether it is a plain file.
    for (hook, expected) in [(&crate::store::BEFORE_STORED_LOAD, vec![false]), (&crate::store::AFTER_STORED_LOAD, vec![true, false])] {
        std::fs::remove_file(&stored).unwrap();
        std::fs::write(&stored, &module).unwrap();
        let target = stored.clone();
        *hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move |p: &std::path::Path| {
            if p == target {
                std::fs::remove_file(p).unwrap();
                assert!(std::process::Command::new("mkfifo").arg(p).status().unwrap().success());
            }
        }));
        let opens = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&opens);
        let check = Arc::new(move |f: &std::fs::File, _: &std::path::Path| {
            seen.lock().unwrap_or_else(|e| e.into_inner()).push(f.metadata().unwrap().is_file());
            Ok(())
        });
        let installed = s.retry_stored_plugin(&stored, check);
        *hook.lock().unwrap_or_else(|e| e.into_inner()) = None;
        assert_eq!(installed, Ok(None));
        assert_eq!(*opens.lock().unwrap_or_else(|e| e.into_inner()), expected, "the files opened, as whether each is plain");
        assert_eq!(crate::store::stored_failure(&stored).as_deref(), Some("it changed or went away while it loaded"));
    }
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing installs through a pipe");
}

/// The module an install reads back from the store is read only from a regular file: a link to a
/// device in the stored file's place is refused, and a named pipe there is refused without waiting
/// for a writer. The new module then replaces the pipe.
#[cfg(unix)]
#[test]
fn an_install_reads_a_stored_module_back_only_from_a_regular_file() {
    let id = "test.engine.storedback";
    let folder = crate::tests_links::Folder::new("plugin-store-read-back");
    std::fs::create_dir_all(&folder.0).unwrap();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let stored = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let refused = Err("not a plain file".to_string());

    std::os::unix::fs::symlink("/dev/null", &stored).unwrap();
    assert_eq!(s.stored_plugin_bytes(id), refused, "a device, which reads as an empty file");
    std::fs::remove_file(&stored).unwrap();

    assert!(std::process::Command::new("mkfifo").arg(&stored).status().unwrap().success());
    assert_eq!(s.stored_plugin_bytes(id), refused, "a named pipe");
    let turn = s.plugin_store_turn().unwrap();
    assert!(s.store_plugin(&turn, id, &module), "the module is stored");
    assert_eq!(s.stored_plugin_bytes(id), Ok(Some(module)), "in place of the pipe");
}

/// A folder file that didn't load stays listed as failed until a retry loads it, which also moves
/// it to the folder report's loaded ids; `plugin.reload` replaces the folder's failed files with its
/// own and leaves the plug-in store's alone.
#[test]
fn a_folder_plugin_loads_on_retry_and_reload_replaces_only_the_folder_s_failures() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    // The file the store keeps the module of plug-in `test.engine.retrystored` in, which isn't a module.
    let store = crate::tests_links::Folder::new("plugin-store-retry-reload");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem("test.engine.retrystored")));
    std::fs::write(&stored, b"\0asm?").unwrap();
    let dir = crate::tests_links::Folder::new("plugin-folder-retry");
    let id = "test.engine.retryfolder";
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    let broken = dir.0.join("later.wasm");
    std::fs::write(&broken, b"\0asm?").unwrap();
    let (file, stored_file) = (broken.display().to_string(), stored.display().to_string());
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    let path = dir.0.display().to_string();
    run(&mut s, "plugin.reload", json!({"path": path}));
    let both = failed_rows(&mut s);
    assert!(both.contains(&(stored_file.clone(), "store".into())) && both.contains(&(file.clone(), "folder".into())), "{both:?}");

    // Under read roots that leave the folder out, it isn't read and stays listed.
    let elsewhere = crate::tests_links::Folder::new("plugin-folder-retry-roots");
    let roots = crate::file_access::AutomationRoots::new(&[&elsewhere.0], &[]).unwrap();
    let r = crate::file_access::confine(roots.as_ref(), || s.execute("plugin.retry", &json!({"file": "later.wasm"}))).unwrap();
    assert_eq!(r["retried"][0]["loaded"], json!(false), "{r}");
    let why = r["retried"][0]["error"].as_str().unwrap();
    assert!(!why.is_empty() && !why.contains(path.as_str()), "the folder outside the roots isn't named: {r}");
    assert!(failed_rows(&mut s).contains(&(file.clone(), "folder".into())), "still listed after a retry that couldn't read it");

    // Still broken: it is listed with the new error.
    let r = run(&mut s, "plugin.retry", json!({"file": file}));
    assert_eq!((r["retried"][0]["loaded"].clone(), r["retried"].as_array().unwrap().len()), (json!(false), 1), "{r}");
    assert!(failed_rows(&mut s).contains(&(file.clone(), "folder".into())));

    std::fs::write(&broken, &module).unwrap();
    let r = run(&mut s, "plugin.retry", json!({"file": file}));
    assert_eq!(r["retried"], json!([{"file": file, "loaded": true, "id": id}]), "{r}");
    let list = run(&mut s, "plugin.list", json!({}));
    assert_eq!(list["folder"]["loaded"], json!([id]), "{list}");
    assert!(list["folder"]["failed"].as_array().unwrap().is_empty(), "{list}");
    assert_eq!(failed_rows(&mut s), vec![(stored_file.clone(), "store".into())]);

    // A reload that finds it broken again lists it again, and the stored file stays listed.
    run(&mut s, "plugin.remove", json!({"id": id}));
    std::fs::write(&broken, b"\0asm?").unwrap();
    run(&mut s, "plugin.reload", json!({"path": path}));
    let again = failed_rows(&mut s);
    assert!(again.contains(&(stored_file.clone(), "store".into())) && again.contains(&(file, "folder".into())), "{again:?}");

    // Removing the stored module that didn't load takes it off the list.
    run(&mut s, "plugin.remove", json!({"id": "test.engine.retrystored"}));
    assert!(!failed_rows(&mut s).iter().any(|(f, _)| *f == stored_file), "a removed file is no longer listed");
}

/// A stored file that also fails in a `plugin.reload` of the store's own folder is listed once, and a
/// retry by its name installs it and takes it out of the folder report's failed files too.
#[test]
fn a_reload_of_the_store_folder_lists_a_failed_stored_file_once() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.retryboth";
    let store = crate::tests_links::Folder::new("plugin-store-retry-both");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    std::fs::write(&stored, b"\0asm?").unwrap();
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    run(&mut s, "plugin.reload", json!({"path": store.0.display().to_string()}));
    let rows = failed_rows(&mut s);
    assert_eq!(rows.iter().filter(|(f, _)| std::path::Path::new(f) == stored).count(), 1, "{rows:?}");

    std::fs::write(&stored, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let r = run(&mut s, "plugin.retry", json!({"file": file}));
    assert_eq!(r["retried"][0]["loaded"], json!(true), "{r}");
    let list = run(&mut s, "plugin.list", json!({}));
    assert!(!list["failed"].as_array().unwrap().iter().any(|r| std::path::Path::new(r["file"].as_str().unwrap()) == stored), "{list}");
    assert!(list["folder"]["failed"].as_array().unwrap().is_empty(), "{list}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Removing or replacing a stored module also clears a failure recorded by a reload of the store
/// folder, without clearing another file's failure.
#[test]
fn removing_or_replacing_a_stored_plugin_clears_its_folder_failure() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.retryreplaced";
    let store = crate::tests_links::Folder::new("plugin-store-retry-replaced");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    let other = store.0.join("other.wasm");
    std::fs::write(&other, b"\0asm?").unwrap();
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    for replace in [false, true] {
        std::fs::write(&stored, b"\0asm?").unwrap();
        s.load_stored_plugins();
        run(&mut s, "plugin.reload", json!({"path": store.0.display().to_string()}));
        assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())));
        if replace {
            install_wat(&mut s, &tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#));
            assert!(vectorcraft_plugins::registry::get(id).is_some());
        } else {
            run(&mut s, "plugin.remove", json!({"id": id}));
            assert!(!stored.exists(), "the broken module was removed");
        }
        let list = run(&mut s, "plugin.list", json!({}));
        assert!(!list["failed"].as_array().unwrap().iter().any(|row| row["file"] == file), "{list}");
        let rows = list["folder"]["failed"].as_array().unwrap();
        assert!(!rows.iter().any(|row| row["file"] == file), "{list}");
        assert!(rows.iter().any(|row| row["file"] == other.display().to_string()), "the other failure stays: {list}");
        let retry = run(&mut s, "plugin.retry", json!({}));
        assert!(!retry["retried"].as_array().unwrap().iter().any(|row| row["file"] == file), "{retry}");
    }
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An older installed module doesn't make a retry succeed when the failed stored file is gone.
#[test]
fn retrying_a_missing_stored_plugin_does_not_count_its_old_installation() {
    let id = "test.engine.retrymissing";
    let (store, stored) = store_with("plugin-store-retry-missing", id);
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    let installed = vectorcraft_plugins::registry::get(id).unwrap();
    assert_eq!(installed.source(), Some(file.as_str()));
    std::fs::write(&stored, b"\0asm?").unwrap();
    s.load_stored_plugins();
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())));
    std::fs::remove_file(&stored).unwrap();
    // A retry still waits for its own load when startup loads run in the background.
    s.load_plugins_in_background(true);
    let retry = run(&mut s, "plugin.retry", json!({"file": file}));
    let row = &retry["retried"][0];
    assert_eq!(row["loaded"], json!(false), "{retry}");
    assert!(row.get("id").is_none() && row["error"].as_str().is_some_and(|e| !e.is_empty()), "{retry}");
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().serial(), installed.serial(), "the old installation stays");
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())), "still listed, so a later retry can load it");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A stored file that also failed in a `plugin.reload` of the store's folder is taken out of the
/// folder report once a store load installs it, here another session attaching the store.
#[test]
fn a_store_load_that_installs_a_failed_file_clears_its_folder_row() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.retrystoreload";
    let store = crate::tests_links::Folder::new("plugin-store-retry-storeload");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    std::fs::write(&stored, b"\0asm?").unwrap();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    run(&mut s, "plugin.reload", json!({"path": store.0.display().to_string()}));
    std::fs::write(&stored, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let mut other = session();
    other.attach_plugin_store(store.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the other session's store load installed it");
    let list = run(&mut s, "plugin.list", json!({}));
    assert!(!list["folder"]["failed"].as_array().unwrap().iter().any(|r| std::path::Path::new(r["file"].as_str().unwrap()) == stored), "{list}");
    assert!(!list["failed"].as_array().unwrap().iter().any(|r| std::path::Path::new(r["file"].as_str().unwrap()) == stored), "{list}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A stored file that failed and is then repaired is no longer listed once a `plugin.reload` of the
/// store's own folder installs it.
#[test]
fn a_reload_that_installs_a_failed_stored_file_takes_it_off_the_list() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.retryreloaded";
    let store = crate::tests_links::Folder::new("plugin-store-retry-reloaded");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    std::fs::write(&stored, b"\0asm?").unwrap();
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())));

    std::fs::write(&stored, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    run(&mut s, "plugin.reload", json!({"path": store.0.display().to_string()}));
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the reload installed it");
    let rows = failed_rows(&mut s);
    assert!(!rows.iter().any(|(f, _)| std::path::Path::new(f) == stored), "{rows:?}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A file turned off after it failed to load is no longer listed as failed, also when it is turned
/// off by the name `failed` gives a file outside the read roots; turned on again, it is listed.
#[test]
fn a_failed_file_turned_off_is_no_longer_listed() {
    // Another test's store load replaces the process's list of disabled plug-ins.
    if !in_own_process("a_failed_file_turned_off_is_no_longer_listed") {
        return;
    }
    let store = crate::tests_links::Folder::new("plugin-store-retry-off");
    let stored = store.0.join(format!("{}.wasm", crate::store::file_stem("test.engine.retryoff")));
    std::fs::write(&stored, b"\0asm?").unwrap();
    let file = stored.display().to_string();
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())));

    let elsewhere = crate::tests_links::Folder::new("plugin-store-retry-off-roots");
    let roots = crate::file_access::AutomationRoots::new(&[&elsewhere.0], &[]).unwrap();
    let name = stored.file_name().unwrap().to_string_lossy().to_string();
    crate::file_access::confine(roots.as_ref(), || s.execute("plugin.setEnabled", &json!({"file": name, "enabled": false}))).unwrap();
    assert!(!failed_rows(&mut s).iter().any(|(f, _)| *f == file), "a file turned off isn't listed");
    assert!(run(&mut s, "plugin.retry", json!({}))["retried"].as_array().unwrap().is_empty());

    run(&mut s, "plugin.setEnabled", json!({"file": file, "enabled": true}));
    assert!(failed_rows(&mut s).contains(&(file.clone(), "store".into())), "listed again once on");
}

/// With loads in the background, attaching a plug-in store returns while a stored module is
/// still loading: the plug-in installs once its load is done, at the next plug-in command.
#[test]
fn a_store_attached_with_background_loads_returns_before_its_plugins_load() {
    let id = "test.engine.background";
    let (folder, path) = store_with("plugin-background", id);
    let held = HeldLoad::new(path);
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    let returned_while_loading = !held.gave_up();
    vectorcraft_testkit::wait_until("the module's load to start", || held.entered());
    assert!(returned_while_loading, "attaching the store waited for the module to load");
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing installs before its load is done");
    assert!(s.poll_plugin_loads(), "still loading");
    held.release();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(listed.to_string().contains(id), "plugin.list waits for the load and lists it: {listed}");
    assert!(!s.poll_plugin_loads());
    assert!(vectorcraft_plugins::registry::remove(id));
}

/// Stored files that can't be opened take nothing from the bytes the stored plug-ins may read
/// together: a module after 512 MiB of them still installs.
#[cfg(unix)]
#[test]
fn unreadable_stored_files_leave_the_store_budget_to_the_others() {
    use std::os::unix::fs::PermissionsExt;
    let id = "test.engine.budget.after";
    let (folder, _) = store_with("plugin-budget-unreadable", id);
    let per_file = vectorcraft_plugins::Limits::default().max_module_bytes as u64;
    let locked: Vec<_> = (0..crate::store::MAX_PLUGIN_STORE.div_ceil(per_file))
        .map(|n| {
            // Sparse files sorted before the module, each as long as a module may be.
            let path = folder.0.join(format!("a{n:03}.wasm"));
            std::fs::File::create(&path).unwrap().set_len(per_file).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            path
        })
        .collect();
    // A process that may read any file (root) opens them all: nothing to check.
    if std::fs::File::open(&locked[0]).is_ok() {
        return;
    }
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let installed = vectorcraft_plugins::registry::get(id).is_some();
    for path in &locked {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(installed, "the files that couldn't be opened used up the store's bytes");
    assert!(vectorcraft_plugins::registry::remove(id));
}

/// A stored file whose read fails on the worker thread gives back what it took of the bytes the
/// stored plug-ins may read together, so a module after files that use them all up still installs.
#[test]
fn stored_files_whose_reads_fail_leave_the_store_budget_to_the_others() {
    struct Unhook {
        _lock: std::sync::MutexGuard<'static, ()>,
    }
    impl Drop for Unhook {
        fn drop(&mut self) {
            *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    let id = "test.engine.budget.failed";
    let (folder, module) = store_with("plugin-budget-failed", id);
    let len = std::fs::metadata(&module).unwrap().len();
    // Files sorted before the module, as long as it, that use up the bytes this test's store may read.
    for n in 0..4 {
        std::fs::write(folder.0.join(format!("a{n:03}.wasm")), vec![0; len as usize]).unwrap();
    }
    crate::store::PLUGIN_STORE_BUDGET.with(|b| b.set(4 * len));
    let _unhook = Unhook { _lock: STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner()) };
    // Each of those files goes away as its load starts, so its read fails.
    let dir = folder.0.clone();
    *crate::store::BEFORE_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
        if p.parent() == Some(dir.as_path()) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('a')) {
            let _ = std::fs::remove_file(p);
        }
    }));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let installed = vectorcraft_plugins::registry::get(id).is_some();
    crate::store::PLUGIN_STORE_BUDGET.with(|b| b.set(crate::store::MAX_PLUGIN_STORE));
    assert!(installed, "the files whose reads failed used up the store's bytes");
    assert!(vectorcraft_plugins::registry::remove(id));
}

/// Sets the bytes the stored plug-ins of this thread's stores may read together, and puts the
/// usual budget back when dropped, a failed assertion included.
struct StoreBudget;

impl StoreBudget {
    fn set(bytes: u64) -> Self {
        crate::store::PLUGIN_STORE_BUDGET.with(|b| b.set(bytes));
        StoreBudget
    }
}

impl Drop for StoreBudget {
    fn drop(&mut self) {
        crate::store::PLUGIN_STORE_BUDGET.with(|b| b.set(crate::store::MAX_PLUGIN_STORE));
    }
}

/// The failure listed for each stored file of `folder`, as (file name, reason), sorted.
fn stored_failures_in(folder: &std::path::Path) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = crate::store::failed_stored_plugins(folder)
        .into_iter()
        .map(|(p, why)| (p.file_name().unwrap().to_string_lossy().into_owned(), why))
        .collect();
    rows.sort();
    rows
}

/// Once the stored plug-ins have used up the bytes a store may read, the stored files after them
/// are listed as failed and are not installed.
#[test]
fn stored_plugins_past_the_store_budget_are_listed_as_failed() {
    let (folder, first) = store_with("plugin-budget-used-up", "test.engine.budgetused.a");
    for id in ["test.engine.budgetused.b", "test.engine.budgetused.c"] {
        let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
        std::fs::write(folder.0.join(format!("{id}.wasm")), module).unwrap();
    }
    let len = std::fs::metadata(&first).unwrap().len();
    let mut s = session();
    {
        let _budget = StoreBudget::set(len);
        s.attach_plugin_store(folder.0.clone());
    }
    let installed: Vec<bool> =
        ["a", "b", "c"].iter().map(|n| vectorcraft_plugins::registry::get(&format!("test.engine.budgetused.{n}")).is_some()).collect();
    let failed = stored_failures_in(&folder.0);
    for n in ["a", "b", "c"] {
        vectorcraft_plugins::registry::remove(&format!("test.engine.budgetused.{n}"));
    }
    assert_eq!(installed, [true, false, false], "only the first file fits the budget");
    let why = format!("the stored plug-ins hold more than {} bytes together", crate::store::MAX_PLUGIN_STORE);
    let expected: Vec<(String, String)> = ["b", "c"].iter().map(|n| (format!("test.engine.budgetused.{n}.wasm"), why.clone())).collect();
    assert_eq!(failed, expected);
}

/// A stored file longer than the bytes the store may still read is skipped and listed as failed.
#[test]
fn a_stored_plugin_larger_than_the_store_budget_is_skipped() {
    let id = "test.engine.budgetsmall";
    let (folder, module) = store_with("plugin-budget-small", id);
    let len = std::fs::metadata(&module).unwrap().len();
    let mut s = session();
    {
        let _budget = StoreBudget::set(len - 1);
        s.attach_plugin_store(folder.0.clone());
    }
    let installed = vectorcraft_plugins::registry::remove(id);
    assert!(!installed, "a file over the budget is not read");
    let failed = stored_failures_in(&folder.0);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].1.contains(&format!("larger than {} bytes", len - 1)), "{failed:?}");
}

/// A stored file replaced after its module loaded, by one of the same length with the same modified
/// time, is skipped: its content no longer holds the module. That holds for a file modified moments
/// ago and for one modified an hour ago.
#[test]
fn a_stored_file_replaced_with_the_same_stamp_while_it_loaded_is_skipped() {
    struct Unhook {
        _lock: std::sync::MutexGuard<'static, ()>,
    }
    impl Drop for Unhook {
        fn drop(&mut self) {
            *crate::store::AFTER_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    let _unhook = Unhook { _lock: STORED_HOOK.lock().unwrap_or_else(|e| e.into_inner()) };
    let hour = std::time::Duration::from_secs(3600);
    // A modified time ahead of the clock counts as moments ago however long the test takes.
    for (n, modified) in [std::time::SystemTime::now() + hour, std::time::SystemTime::now() - hour].into_iter().enumerate() {
        let id = format!("test.engine.background.replaced{n}");
        let (folder, path) = store_with(&format!("plugin-background-replaced{n}"), &id);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        let replaced = path.clone();
        // Set once the file holds other bytes with the old stamp, so the case reaches the check.
        let rewritten = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = rewritten.clone();
        *crate::store::AFTER_STORED_LOAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::new(move |p: &std::path::Path| {
            if p == replaced {
                let mut bytes = std::fs::read(p).unwrap();
                bytes.reverse();
                std::fs::write(p, &bytes).unwrap();
                std::fs::File::options().write(true).open(p).unwrap().set_modified(modified).unwrap();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }));
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        let installed = vectorcraft_plugins::registry::remove(&id);
        assert!(rewritten.load(std::sync::atomic::Ordering::SeqCst), "the file was not replaced while it loaded ({n})");
        assert!(!installed, "the module installed from a file that no longer holds it ({n})");
    }
}

/// Another session's folder load that ends while a batch's step has set another folder is reported
/// with what it installed, not as loading, once the batch's preferences are taken back.
#[test]
fn a_folder_load_that_ended_meanwhile_is_not_put_back_as_loading() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_folder_load_that_ended_meanwhile_is_not_put_back_as_loading") {
        return;
    }
    let (loading, set) = ("test.engine.batchended.loading", "test.engine.batchended.set");
    let (loading_folder, _) = store_with("plugin-batch-ended-loading", loading);
    let (set_folder, _) = store_with("plugin-batch-ended-set", set);
    let mut background = session();
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": loading_folder.0.display().to_string()}}));
    let mut s = session();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": set_folder.0.display().to_string()}}));
    background.finish_plugin_loads();
    saved.restore(&mut s);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(loading) && vectorcraft_plugins::registry::remove(set));
    assert_eq!((&listed["folder"]["loading"], &listed["folder"]["loaded"]), (&Value::Null, &json!([loading])), "{listed}");
}

#[test]
fn folder_rollback_does_not_wait_for_the_plugin_store() {
    if !in_own_process("folder_rollback_does_not_wait_for_the_plugin_store") {
        return;
    }
    let (before, canceled) = ("test.engine.rollbacklock.before", "test.engine.rollbacklock.canceled");
    let (before_folder, _) = store_with("plugin-rollback-lock-before", before);
    let (canceled_folder, _) = store_with("plugin-rollback-lock-canceled", canceled);
    let store = crate::tests_links::Folder::new("plugin-rollback-locked-store");
    let mut s = other_process(store.0.clone());
    s.load_plugins_in_background(true);
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": before_folder.0.display().to_string()}}));
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    s.prefs.plugins_folder = canceled_folder.0.display().to_string();
    crate::cmd::plugin::sync_prefs(&mut s);
    assert_eq!(s.plugin_loads.len(), 2);

    let holder = other_process(store.0.clone());
    let turn = holder.plugin_store_turn().unwrap();
    crate::store::WHILE_STORE_LOCKED.set(Some(Box::new(move || drop(turn))));
    saved.restore(&mut s);
    assert!(crate::store::WHILE_STORE_LOCKED.take().is_some(), "folder rollback waited for the plug-in store");

    assert_eq!(s.plugin_loads.len(), 1);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert_eq!(listed["folder"]["loaded"], json!([before]), "{listed}");
    assert!(vectorcraft_plugins::registry::get(canceled).is_none());
    assert!(vectorcraft_plugins::registry::remove(before));
}

/// Two sessions that both set the plug-ins folder and both take their preferences back leave no folder
/// reported, whichever goes back first: the one that goes back last doesn't bring the other's back.
#[test]
fn plugin_folders_taken_back_by_two_sessions_leave_none_reported() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("plugin_folders_taken_back_by_two_sessions_leave_none_reported") {
        return;
    }
    let ids = ["test.engine.batchoverlap.first", "test.engine.batchoverlap.second"];
    let folders = [store_with("plugin-batch-overlap-first", ids[0]).0, store_with("plugin-batch-overlap-second", ids[1]).0];
    for goes_first in [0, 1] {
        let mut kept = vec![];
        for folder in &folders {
            let mut s = session();
            let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
            run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": folder.0.display().to_string()}}));
            kept.push((s, saved));
        }
        let (mut s, saved) = kept.remove(goes_first);
        saved.restore(&mut s);
        let listed = run(&mut s, "plugin.list", json!({}));
        assert_eq!(listed["folder"]["loaded"], json!([ids[1 - goes_first]]), "{listed}");
        let (mut s, saved) = kept.remove(0);
        saved.restore(&mut s);
        let listed = run(&mut s, "plugin.list", json!({}));
        assert!(ids.iter().all(|id| vectorcraft_plugins::registry::remove(id)), "both stay installed");
        assert_eq!(listed["folder"], Value::Null, "{listed}");
    }
}

/// A file that another session loads with `plugin.retry` after a batch began stays loaded in the folder's
/// report when the batch, whose step set another folder, is taken back.
#[test]
fn preferences_taken_back_keep_what_a_retry_loaded_since() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("preferences_taken_back_keep_what_a_retry_loaded_since") {
        return;
    }
    let (retried, set) = ("test.engine.batchretry.retried", "test.engine.batchretry.set");
    let (their_folder, file) = store_with("plugin-batch-retry-retried", retried);
    let (set_folder, _) = store_with("plugin-batch-retry-set", set);
    let module = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"\0asm?").unwrap();
    let (mut other, mut s) = (session(), session());
    run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": their_folder.0.display().to_string()}}));
    assert_eq!(failed_rows(&mut other).len(), 1);
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    std::fs::write(&file, module).unwrap();
    let r = run(&mut other, "plugin.retry", json!({}));
    assert_eq!(r["retried"][0]["loaded"], json!(true), "{r}");
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": set_folder.0.display().to_string()}}));
    saved.restore(&mut s);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(retried) && vectorcraft_plugins::registry::remove(set));
    assert_eq!((&listed["folder"]["loaded"], &listed["folder"]["failed"]), (&json!([retried]), &json!([])), "{listed}");
}

/// A retry updates a covered report for the same folder spelled with a dot component.
#[test]
fn a_retry_updates_the_report_a_batch_covers() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_retry_updates_the_report_a_batch_covers") {
        return;
    }
    let id = "test.engine.retrycovered";
    let (folder, file) = store_with("plugin-retry-covered", id);
    let module = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"\0asm?").unwrap();
    let set = json!({"values": {"pluginsFolder": folder.0.display().to_string()}});
    let (mut background, mut s) = (session(), session());
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": folder.0.join(".").display().to_string()}}));
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    run(&mut s, "prefs.set", set);
    background.finish_plugin_loads();
    assert_eq!(failed_rows(&mut s).len(), 1);
    std::fs::write(&file, module).unwrap();
    let r = run(&mut s, "plugin.retry", json!({}));
    assert_eq!(r["retried"][0]["loaded"], json!(true), "{r}");
    saved.restore(&mut s);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(id));
    assert_eq!((&listed["folder"]["loaded"], &listed["folder"]["failed"]), (&json!([id]), &json!([])), "{listed}");
}

/// A pending folder load applies clears and keeps a successful retry when a batch covers its report.
#[test]
fn a_retry_updates_a_pending_report_a_batch_covers() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_retry_updates_a_pending_report_a_batch_covers") {
        return;
    }
    let id = "test.engine.retrypendingcovered";
    let (folder, file) = store_with("plugin-retry-pending-covered", id);
    let module = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"broken").unwrap();
    let cleared = folder.0.join("z-cleared.wasm");
    std::fs::write(&cleared, b"broken").unwrap();
    let path = folder.0.display().to_string();
    let set = json!({"values": {"pluginsFolder": path}});
    let (mut background, mut s) = (session(), session());
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", set.clone());
    let Some(crate::store::PluginLoad::Folder(load)) = background.plugin_loads.front_mut() else {
        panic!("the folder load is pending");
    };
    load.wait();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert_eq!(listed["folder"], json!({"folder": path, "loading": true}), "{listed}");
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    run(&mut s, "prefs.set", set);
    assert_eq!(failed_rows(&mut s).len(), 2);
    std::fs::write(&file, module).unwrap();
    let r = run(&mut s, "plugin.retry", json!({"file": file.display().to_string()}));
    assert_eq!(r["retried"][0]["loaded"], json!(true), "{r}");
    crate::cmd::plugin::clear_folder_failure(&cleared);
    crate::cmd::plugin::clear_folder_failure(&file);
    let pending = background.plugin_loads.pop_front().unwrap();
    let original = background.finish_plugin_load(pending);
    let failures = original["failed"].as_array().unwrap();
    assert_eq!(failures.len(), 2, "{original}");
    assert!(failures.iter().all(|row| row["error"].as_str().unwrap().contains(r"missing \0asm header")), "{original}");
    saved.restore(&mut s);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(id));
    assert_eq!(listed["folder"], json!({"folder": path, "loaded": [id], "failed": [], "leftOut": 0}), "{listed}");
}

/// When another session reloads the folder while a `plugin.retry` loads one of its files, the reload's report lists the
/// file as loaded once either of them installed it.
#[test]
fn a_retry_updates_the_report_of_a_reload_that_ended_meanwhile() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_retry_updates_the_report_of_a_reload_that_ended_meanwhile") {
        return;
    }
    let id = "test.engine.retrymeanwhile";
    let (folder, file) = store_with("plugin-retry-meanwhile", id);
    let module = std::fs::read(&file).unwrap();
    let broken = b"\0asm?".to_vec();
    let path = folder.0.display().to_string();
    let mut s = session();
    for (retried, reloaded, loaded) in [(&broken, &module, false), (&module, &broken, true)] {
        std::fs::write(&file, &broken).unwrap();
        run(&mut s, "plugin.reload", json!({"path": path}));
        assert_eq!(failed_rows(&mut s).len(), 1);
        std::fs::write(&file, retried).unwrap();
        let (file, reloaded, path) = (file.clone(), reloaded.clone(), path.clone());
        crate::cmd::plugin::AFTER_FILE_RETRIED.set(Some(Box::new(move || {
            std::fs::write(&file, reloaded).unwrap();
            run(&mut session(), "plugin.reload", json!({"path": path}));
        })));
        let r = run(&mut s, "plugin.retry", json!({}));
        assert_eq!(r["retried"][0]["loaded"], json!(loaded), "{r}");
        let listed = run(&mut s, "plugin.list", json!({}));
        assert!(vectorcraft_plugins::registry::remove(id), "one of them installed it: {listed}");
        assert_eq!((&listed["folder"]["loaded"], &listed["folder"]["failed"]), (&json!([id]), &json!([])), "{listed}");
    }
}

/// A folder that another session starts loading after a batch's step set one stays reported when the
/// batch's preferences are taken back, and its report is kept once it ends.
#[test]
fn preferences_taken_back_leave_a_folder_load_another_session_started_since() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("preferences_taken_back_leave_a_folder_load_another_session_started_since") {
        return;
    }
    let (loading, set) = ("test.engine.batchsince.loading", "test.engine.batchsince.set");
    let (loading_folder, _) = store_with("plugin-batch-since-loading", loading);
    let (set_folder, _) = store_with("plugin-batch-since-set", set);
    let mut s = session();
    let saved = crate::cmd::prefscmds::SavedPrefs::of(&s);
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": set_folder.0.display().to_string()}}));
    let mut background = session();
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": loading_folder.0.display().to_string()}}));
    saved.restore(&mut s);
    assert_eq!(s.prefs.plugins_folder, "");
    let listed = run(&mut s, "plugin.list", json!({}));
    assert_eq!(listed["folder"]["loading"], true, "{listed}");
    background.finish_plugin_loads();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(loading) && vectorcraft_plugins::registry::remove(set));
    assert_eq!(listed["folder"]["loaded"], json!([loading]), "{listed}");
}

/// A `plugin.reload` doesn't replace the record of a folder load that started after it: once that
/// load installs, `plugin.list` reports its folder.
#[test]
fn a_reload_keeps_the_record_of_a_folder_load_started_after_it() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_reload_keeps_the_record_of_a_folder_load_started_after_it") {
        return;
    }
    let (reloaded, later) = ("test.engine.reloadorder.reloaded", "test.engine.reloadorder.later");
    let (reload_folder, _) = store_with("plugin-reload-order-reloaded", reloaded);
    let (later_folder, _) = store_with("plugin-reload-order-later", later);
    let other = std::rc::Rc::new(std::cell::RefCell::new(None));
    let started = other.clone();
    let path = later_folder.0.display().to_string();
    // Another session sets the plug-ins folder while the reload loads.
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        let mut background = session();
        background.load_plugins_in_background(true);
        run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": path}}));
        *started.borrow_mut() = Some(background);
    })));
    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let mut background = other.borrow_mut().take().expect("the other session's load started while the reload loaded");
    background.finish_plugin_loads();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(reloaded) && vectorcraft_plugins::registry::remove(later));
    assert_eq!(listed["folder"]["loaded"], json!([later]), "{listed}");
}

/// A folder load that started after a `plugin.reload` and was taken back with its batch doesn't keep
/// the reload's report from being the one listed.
#[test]
fn a_reload_replaces_the_record_after_a_later_load_is_taken_back() {
    if !in_own_process("a_reload_replaces_the_record_after_a_later_load_is_taken_back") {
        return;
    }
    let (reloaded, later) = ("test.engine.reloadback.reloaded", "test.engine.reloadback.later");
    let (reload_folder, _) = store_with("plugin-reload-back-reloaded", reloaded);
    let (later_folder, _) = store_with("plugin-reload-back-later", later);
    let path = later_folder.0.display().to_string();
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        let mut background = session();
        background.load_plugins_in_background(true);
        let saved = crate::cmd::prefscmds::SavedPrefs::of(&background);
        run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": path}}));
        saved.restore(&mut background);
    })));
    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let listed = run(&mut s, "plugin.list", json!({}));
    vectorcraft_plugins::registry::remove(later);
    assert!(vectorcraft_plugins::registry::remove(reloaded));
    assert_eq!(listed["folder"]["loaded"], json!([reloaded]), "{listed}");
}

/// A session that sets the plug-ins folder and clears it again while a `plugin.reload` loads leaves no folder
/// listed: the reload is older than both.
#[test]
fn a_reload_older_than_a_folder_set_and_cleared_is_not_listed() {
    if !in_own_process("a_reload_older_than_a_folder_set_and_cleared_is_not_listed") {
        return;
    }
    let (reloaded, later) = ("test.engine.reloadcleared.reloaded", "test.engine.reloadcleared.later");
    let (reload_folder, _) = store_with("plugin-reload-cleared-reloaded", reloaded);
    let (later_folder, _) = store_with("plugin-reload-cleared-later", later);
    let path = later_folder.0.display().to_string();
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        let mut other = session();
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": path}}));
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": ""}}));
    })));
    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(reloaded) && vectorcraft_plugins::registry::remove(later));
    assert_eq!(listed["folder"], json!(null), "{listed}");
}

/// A failed reload leaves nothing that can hide a pending reload when an older folder record is cleared.
#[test]
fn a_failed_reload_does_not_keep_an_earlier_pending_reload_from_being_listed() {
    if !in_own_process("a_failed_reload_does_not_keep_an_earlier_pending_reload_from_being_listed") {
        return;
    }
    let (old, reloaded) = ("test.engine.reloadfailed.old", "test.engine.reloadfailed.reloaded");
    let (old_folder, _) = store_with("plugin-reload-failed-old", old);
    let (reload_folder, _) = store_with("plugin-reload-failed-reloaded", reloaded);
    let missing = old_folder.0.join("missing");
    let mut other = session();
    run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": old_folder.0.display().to_string()}}));
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        other.execute("plugin.reload", &json!({"path": missing})).unwrap_err();
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": ""}}));
    })));

    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(old) && vectorcraft_plugins::registry::remove(reloaded));
    assert_eq!(listed["folder"]["loaded"], json!([reloaded]), "{listed}");
}

/// A folder set by a batch that is taken back only after the reload ended: until then its own folder is the one
/// listed.
#[test]
fn a_reload_that_ended_under_a_later_load_is_listed_once_that_is_taken_back() {
    if !in_own_process("a_reload_that_ended_under_a_later_load_is_listed_once_that_is_taken_back") {
        return;
    }
    let (reloaded, later) = ("test.engine.reloadunder.reloaded", "test.engine.reloadunder.later");
    let (reload_folder, _) = store_with("plugin-reload-under-reloaded", reloaded);
    let (later_folder, _) = store_with("plugin-reload-under-later", later);
    let kept = std::rc::Rc::new(std::cell::RefCell::new(None));
    let started = kept.clone();
    let path = later_folder.0.display().to_string();
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        let mut other = session();
        let saved = crate::cmd::prefscmds::SavedPrefs::of(&other);
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": path}}));
        *started.borrow_mut() = Some((other, saved));
    })));
    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let (mut other, saved) = kept.borrow_mut().take().expect("the other session set its folder while the reload loaded");
    let during = run(&mut s, "plugin.list", json!({}));
    saved.restore(&mut other);
    let after = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(reloaded) && vectorcraft_plugins::registry::remove(later));
    assert_eq!(during["folder"]["loaded"], json!([later]), "{during}");
    assert_eq!(after["folder"]["loaded"], json!([reloaded]), "{after}");
}

/// A batch that clears the plug-ins folder and is taken back has the later load's report listed again,
/// also when an older `plugin.reload` ended in between.
#[test]
fn a_reload_leaves_the_record_a_batch_can_list_again() {
    if !in_own_process("a_reload_leaves_the_record_a_batch_can_list_again") {
        return;
    }
    let (reloaded, later) = ("test.engine.reloadclear.reloaded", "test.engine.reloadclear.later");
    let (reload_folder, _) = store_with("plugin-reload-clear-reloaded", reloaded);
    let (later_folder, _) = store_with("plugin-reload-clear-later", later);
    let kept = std::rc::Rc::new(std::cell::RefCell::new(None));
    let cleared = kept.clone();
    let path = later_folder.0.display().to_string();
    crate::cmd::plugin::BEFORE_RELOAD_INSTALLS.set(Some(Box::new(move || {
        let mut other = session();
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": path}}));
        let saved = crate::cmd::prefscmds::SavedPrefs::of(&other);
        run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": ""}}));
        *cleared.borrow_mut() = Some((other, saved));
    })));
    let mut s = session();
    run(&mut s, "plugin.reload", json!({"path": reload_folder.0.display().to_string()}));
    let (mut other, saved) = kept.borrow_mut().take().expect("the other session cleared its folder while the reload loaded");
    saved.restore(&mut other);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(reloaded) && vectorcraft_plugins::registry::remove(later));
    assert_eq!(listed["folder"]["loaded"], json!([later]), "{listed}");
}

/// The plug-ins folder already loaded isn't loaded again when the preferences are applied, unless
/// a file in it found no loader thread to load it: then it is.
#[test]
fn a_folder_in_which_a_file_found_no_thread_is_loaded_again() {
    if !in_own_process("a_folder_in_which_a_file_found_no_thread_is_loaded_again") {
        return;
    }
    let id = "test.engine.nothread";
    let (folder, _) = store_with("plugin-no-thread", id);
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": folder.0.display().to_string()}}));
    assert!(vectorcraft_plugins::registry::remove(id), "installed from the folder");
    crate::cmd::plugin::sync_prefs(&mut s);
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "a folder already loaded was loaded again");
    crate::cmd::plugin::folder_found_no_thread();
    crate::cmd::plugin::sync_prefs(&mut s);
    assert!(vectorcraft_plugins::registry::remove(id), "the folder wasn't loaded again");
}

/// A folder listed while the stored plug-ins still load, in the same session, replaces a stored
/// plug-in with a module of the same id once it loads, as it does when the loads run one after the
/// other: what an earlier load of the session installed doesn't count as a change made elsewhere.
#[test]
fn a_folder_queued_behind_the_stored_plugins_replaces_one_with_its_id() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.queued.same";
    let (store, stored) = store_with("plugin-queued-store", id);
    let (folder, from_folder) = store_with("plugin-queued-folder", id);
    let held = HeldLoad::new(stored);
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(store.0.clone());
    vectorcraft_testkit::wait_until("the module's load to start", || held.entered());
    s.prefs.plugins_folder = folder.0.display().to_string();
    crate::cmd::plugin::sync_prefs(&mut s);
    held.release();
    s.finish_plugin_loads();
    let source = vectorcraft_plugins::registry::get(id).and_then(|p| p.source().map(str::to_string));
    assert!(vectorcraft_plugins::registry::remove(id));
    assert_eq!(source.as_deref(), Some(from_folder.display().to_string().as_str()), "the folder's module replaces the stored one");
}

/// A query that only reads runs while the stored plug-ins load in the background, and doesn't
/// wait for them; a plug-in command does.
#[test]
fn a_query_runs_while_the_plugins_load() {
    let id = "test.engine.background.query";
    assert!(crate::waits_for_plugin_loads("plugin.list") && !crate::waits_for_plugin_loads("document.info"));
    assert!(!crate::waits_for_plugin_loads("plugin.capabilities"));
    let (folder, path) = store_with("plugin-background-query", id);
    let held = HeldLoad::new(path);
    let mut s = session();
    run(&mut s, "file.new", json!({}));
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    vectorcraft_testkit::wait_until("the module's load to start", || held.entered());
    run(&mut s, "document.info", json!({}));
    run(&mut s, "art.find", json!({}));
    let waited = held.gave_up() || !s.plugins_loading();
    held.release();
    assert!(!waited, "document.info or art.find waited for the plug-ins to load");
    s.finish_plugin_loads();
    assert!(vectorcraft_plugins::registry::remove(id));
}

/// The stored plug-ins load without holding the lock that `plugin.install` and `plugin.remove`
/// take, so another session's plug-in changes don't wait for them.
#[test]
fn stored_plugins_load_without_holding_the_plugin_changes_lock() {
    let id = "test.engine.unlocked";
    let (folder, path) = store_with("plugin-unlocked", id);
    let held = HeldLoad::new(path);
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    vectorcraft_testkit::wait_until("the module's load to start", || held.entered() || held.gave_up());
    // A load run on this thread isn't held, so a free lock then shows nothing.
    assert!(!held.gave_up(), "the module loaded on the test's thread");
    // Other tests take the lock for a moment; the held load holding it would hold it until it is let go.
    vectorcraft_testkit::wait_until("the plug-in changes lock while a module loads", crate::cmd::plugin::plugin_changes_free);
    held.release();
    s.finish_plugin_loads();
    assert!(vectorcraft_plugins::registry::remove(id));
}

/// Loads canceled as the app quits still end for what they installed: a stored module listing no
/// permissions that installed before a later one finished loading has its id's grant forgotten,
/// in the process and in `grants.json`, and the module still loading doesn't install.
#[test]
fn canceled_loads_forget_the_grants_of_what_they_installed() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let (first, later) = ("test.engine.cancel.a", "test.engine.cancel.b");
    let (folder, _) = store_with("plugin-cancel", first);
    let held_path = folder.0.join(format!("{later}.wasm"));
    std::fs::write(&held_path, wat::parse_str(tpl::returning(&tpl::manifest(later, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let empty = json!({"objects": []});
    let approved = asking(first, r#"["doc.read"]"#, &empty);
    let grants = folder.0.join("grants.json");
    let entry = json!([{"id": first, "hash": sha256_hex(&approved), "permissions": ["doc.read"]}]);
    std::fs::write(&grants, serde_json::to_vec(&entry).unwrap()).unwrap();
    let held = HeldLoad::new(held_path);
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    vectorcraft_testkit::wait_until("the first module to install", || {
        s.poll_plugin_loads();
        vectorcraft_plugins::registry::get(first).is_some() || held.gave_up()
    });
    assert!(vectorcraft_plugins::registry::get(first).is_some(), "the first module installed while the second loads");
    assert!(s.plugins_loading(), "the second module is still loading");
    // Canceling waits for a running load until its deadline; the second module, let go, loads
    // while the cancel runs or before it, and doesn't install either way.
    held.release();
    s.cancel_plugin_loads();
    // The file goes once it holds no grant.
    let listed: Vec<Value> = std::fs::read(&grants).map(|b| serde_json::from_slice(&b).unwrap()).unwrap_or_default();
    assert!(listed.iter().all(|e| e["id"] != first), "{listed:?}");
    assert!(vectorcraft_plugins::registry::granted(first).is_none());
    assert!(vectorcraft_plugins::registry::get(later).is_none(), "the module still loading doesn't install");
    assert!(!s.plugins_loading());
    drop(held);
    assert!(vectorcraft_plugins::registry::remove(first));
}

/// The grants for a stored module that lists no permissions stop counting when it installs, in the
/// same turn, while a later module of the load is still loading.
#[test]
fn a_stored_module_without_permissions_ends_its_grant_when_it_installs() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let (first, later) = ("test.engine.retire.a", "test.engine.retire.b");
    let (folder, _) = store_with("plugin-retire", first);
    let held_path = folder.0.join(format!("{later}.wasm"));
    std::fs::write(&held_path, wat::parse_str(tpl::returning(&tpl::manifest(later, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let empty = json!({"objects": []});
    let approved = asking(first, r#"["doc.read"]"#, &empty);
    let grants = folder.0.join("grants.json");
    let entry = json!([{"id": first, "hash": sha256_hex(&approved), "permissions": ["doc.read"]}]);
    std::fs::write(&grants, serde_json::to_vec(&entry).unwrap()).unwrap();
    let held = HeldLoad::new(held_path);
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    vectorcraft_testkit::wait_until("the first module to install", || {
        s.poll_plugin_loads();
        vectorcraft_plugins::registry::get(first).is_some() || held.gave_up()
    });
    assert!(vectorcraft_plugins::registry::get(first).is_some(), "the first module installed while the second loads");
    assert!(s.plugins_loading(), "the second module is still loading");
    let listed: Vec<Value> = std::fs::read(&grants).map(|b| serde_json::from_slice(&b).unwrap()).unwrap_or_default();
    assert!(listed.iter().all(|e| e["id"] != first), "{listed:?}");
    assert!(vectorcraft_plugins::registry::granted(first).is_none());
    drop(held);
    s.finish_plugin_loads();
    assert!(vectorcraft_plugins::registry::remove(first));
    assert!(vectorcraft_plugins::registry::remove(later));
}

/// A grant the load removed for a stored module without permissions doesn't go back for a later
/// file with the same id when another window or process granted the id since: that grant stays, and
/// the later module, which it doesn't cover, is skipped.
#[test]
fn a_grant_given_elsewhere_since_the_load_removed_one_is_kept() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let id = "test.engine.retire.kept";
    let folder = crate::tests_links::Folder::new("plugin-retire-kept");
    std::fs::create_dir_all(&folder.0).unwrap();
    let empty = json!({"objects": []});
    let (first, later) = (folder.0.join("a.wasm"), folder.0.join("b.wasm"));
    std::fs::write(&first, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    std::fs::write(&later, &approved).unwrap();
    let grants = folder.0.join("grants.json");
    let entry =
        |hash: String| crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": hash, "permissions": ["doc.read"]}]).to_string());
    std::fs::write(&grants, entry(sha256_hex(&approved))).unwrap();
    let held = HeldLoad::new(later.clone());
    let mut s = session();
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    vectorcraft_testkit::wait_until("the first module to install", || {
        s.poll_plugin_loads();
        vectorcraft_plugins::registry::get(id).is_some() || held.gave_up()
    });
    // Another process grants the id for another module while the later file loads.
    let other = asking(id, r#"["doc.read"]"#, &json!({"objects": [{"path": triangle()}]}));
    std::fs::write(&grants, entry(sha256_hex(&other))).unwrap();
    drop(held);
    s.finish_plugin_loads();
    let source = vectorcraft_plugins::registry::get(id).and_then(|p| p.source().map(str::to_string));
    assert!(vectorcraft_plugins::registry::remove(id));
    let listed = crate::store::grant_entries(&std::fs::read(&grants).unwrap());
    assert_eq!(source.as_deref(), Some(first.display().to_string().as_str()), "the later module installed");
    assert_eq!(listed.iter().map(|e| e["hash"].clone()).collect::<Vec<_>>(), [json!(sha256_hex(&other))], "{listed:?}");
}

/// A grant the load removed for a stored module without permissions that can't be written back for
/// a later file with the same id leaves that file's module uninstalled: the store doesn't grant it.
#[test]
fn a_grant_that_cannot_be_put_back_leaves_the_later_module_uninstalled() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let id = "test.engine.retire.unwritten";
    let folder = crate::tests_links::Folder::new("plugin-retire-unwritten");
    std::fs::create_dir_all(&folder.0).unwrap();
    let empty = json!({"objects": []});
    let (first, later) = (folder.0.join("a.wasm"), folder.0.join("b.wasm"));
    std::fs::write(&first, wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()).unwrap();
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    std::fs::write(&later, &approved).unwrap();
    let grants = folder.0.join("grants.json");
    std::fs::write(
        &grants,
        crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]}]).to_string()),
    )
    .unwrap();
    // The first write removes the grant; the second, which puts it back, finds a folder where the
    // file goes and fails.
    let blocked = grants.clone();
    crate::store::AFTER_GRANTS_READ.set(Some(Box::new(move || {
        crate::store::AFTER_GRANTS_READ.set(Some(Box::new(move || {
            let _ = std::fs::remove_file(&blocked);
            std::fs::create_dir_all(&blocked).unwrap();
        })));
    })));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    crate::store::AFTER_GRANTS_READ.set(None);
    let source = vectorcraft_plugins::registry::get(id).and_then(|p| p.source().map(str::to_string));
    let _ = std::fs::remove_dir(&grants);
    assert!(vectorcraft_plugins::registry::remove(id));
    assert_eq!(source.as_deref(), Some(first.display().to_string().as_str()), "the later module installed without its grant in the store");
}

/// A grant the load put back for a later stored file with the same id is removed again when that
/// file's module doesn't install because the id was installed elsewhere meanwhile: the store doesn't
/// grant bytes that weren't installed.
#[test]
fn a_grant_put_back_for_a_module_that_did_not_install_is_removed_again() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let id = "test.engine.retire.superseded";
    let folder = crate::tests_links::Folder::new("plugin-retire-superseded");
    std::fs::create_dir_all(&folder.0).unwrap();
    let empty = json!({"objects": []});
    let (first, later) = (folder.0.join("a.wasm"), folder.0.join("b.wasm"));
    let plain = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    std::fs::write(&first, &plain).unwrap();
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    std::fs::write(&later, &approved).unwrap();
    let grants = folder.0.join("grants.json");
    std::fs::write(
        &grants,
        crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]}]).to_string()),
    )
    .unwrap();
    // The first write removes the grant; while the second puts it back, the id is installed
    // elsewhere.
    crate::store::AFTER_GRANTS_READ.set(Some(Box::new(move || {
        crate::store::AFTER_GRANTS_READ.set(Some(Box::new(move || {
            vectorcraft_plugins::registry::install_bytes(&plain).unwrap();
        })));
    })));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    crate::store::AFTER_GRANTS_READ.set(None);
    let source = vectorcraft_plugins::registry::get(id).and_then(|p| p.source().map(str::to_string));
    assert!(vectorcraft_plugins::registry::remove(id));
    // A grants file that went away holds no grant; one still there must read as a list.
    let listed: Vec<Value> = match std::fs::read(&grants) {
        Ok(b) => match serde_json::from_slice::<Value>(&b).unwrap() {
            Value::Array(entries) => entries,
            Value::Object(mut file) => match file.remove("grants") {
                Some(Value::Array(entries)) => entries,
                other => panic!("the grants file holds no list: {other:?}"),
            },
            other => panic!("the grants file holds no list: {other:?}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => panic!("the grants file could not be read: {e}"),
    };
    assert_eq!(source, None, "the later module replaced the one installed elsewhere");
    assert!(listed.iter().all(|e| e["id"] != id), "the grant put back stayed in the store: {listed:?}");
}

/// In a plug-in store, a module that lists no permissions removes only its own id's entry from
/// `grants.json`, and the formerly approved bytes need a new approval after a restart. A store
/// that holds such a module and a grant for its id has that grant forgotten when it is attached.
#[test]
fn a_module_without_permissions_ends_the_grant_kept_in_the_store() {
    use vectorcraft_plugins::permissions::{Grant, GrantToken, Permission, sha256_hex};
    let folder = crate::tests_links::Folder::new("plugin-store-stale-grant");
    let id = "test.engine.permissions.storedstale";
    let other = "test.engine.permissions.storedother";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let other_wasm = asking(other, r#"["doc.read"]"#, &empty);
    let grants = folder.0.join("grants.json");
    let ids = || -> Vec<String> {
        crate::store::grant_entries(&std::fs::read(&grants).unwrap()).iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
    };
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&other_wasm), "grant": ["doc.read"]}));
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    assert_eq!(ids().len(), 2);
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    assert_eq!(ids(), vec![other.to_string()], "only this id's entry goes");
    assert!(vectorcraft_plugins::registry::granted(id).is_none());
    assert!(vectorcraft_plugins::registry::granted(other).is_some(), "the other plug-in's grant stays");

    vectorcraft_plugins::registry::remove(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert_eq!(run(&mut next, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true);

    // A grant the store already holds for an id whose stored module lists no permissions.
    let entry = json!({"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]});
    let other_entry = json!({"id": other, "hash": sha256_hex(&other_wasm), "permissions": ["doc.read"]});
    std::fs::write(&grants, crate::store::signed_grants_file(&folder.0, &json!([entry, other_entry]).to_string())).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let mut third = session();
    third.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the module that lists nothing still loads");
    assert_eq!(ids(), vec![other.to_string()]);
    assert!(vectorcraft_plugins::registry::get(other).is_some());

    // So does an entry this version can't read, and a grant held only by the process.
    let future = json!({"id": id, "hash": "00", "permissions": ["doc.read", "ui.future"]});
    std::fs::write(&grants, crate::store::signed_grants_file(&folder.0, &json!([future, other_entry]).to_string())).unwrap();
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::grant(GrantToken::after_engine_approval(Grant {
        id: id.into(),
        hash: sha256_hex(&approved),
        permissions: vec![Permission::DocRead],
    }));
    let mut fourth = session();
    fourth.attach_plugin_store(folder.0.clone());
    assert_eq!(ids(), vec![other.to_string()]);
    assert!(vectorcraft_plugins::registry::granted(id).is_none());
    run(&mut fourth, "plugin.remove", json!({"id": id}));
    run(&mut fourth, "plugin.remove", json!({"id": other}));
}

/// A module listing no permissions that can't be written to the plug-in store leaves the stored
/// module in place, so `grants.json` keeps the grant that module needs at the next launch.
#[test]
fn a_failed_store_write_of_a_module_without_permissions_keeps_the_stored_grant() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-write-plain");
    let id = "test.engine.permissions.storefail";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    let before = std::fs::read(&grants).unwrap();
    let file = s.stored_plugin_file(id).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    assert_eq!(std::fs::read(&grants).unwrap(), before, "the grant stays with the module left in the store");
    assert!(vectorcraft_plugins::registry::granted(id).is_none(), "the process runs the module that lists nothing");

    std::fs::remove_dir(&file).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A module listing no permissions whose id's grant can't be removed from `grants.json` doesn't stay
/// in the store, so the grant and the module it covers stay together. It does stay when the module
/// before it can't be read back, and when the grants file is too large or doesn't hold a list and so
/// approves nothing.
#[test]
fn a_grant_that_cannot_be_removed_keeps_the_stored_module() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-forget");
    let id = "test.engine.permissions.forgetfail";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let plain = asking(id, "null", &empty);
    let replace = json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true});
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    // An entry this version can't use is written back as it was read: `1e9` as `1000000000.0`, which
    // makes the rewritten file larger than the 1 MiB that is read.
    let entry = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();

    run(&mut s, "plugin.install", replace.clone());
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store gets the module the grant covers back");
    assert_eq!(std::fs::read(&grants).unwrap(), full);
    assert!(vectorcraft_plugins::registry::granted(id).is_none(), "the process runs the module that lists nothing");

    let oversized = vectorcraft_plugins::Limits::default().max_module_bytes as u64 + 1;
    std::fs::File::options().write(true).open(&file).unwrap().set_len(oversized).unwrap();
    run(&mut s, "plugin.install", replace.clone());
    assert_eq!(std::fs::read(&file).unwrap(), plain, "a module that can't be read back can't be put back");
    assert_eq!(std::fs::read(&grants).unwrap(), full);
    let inspect = json!({"dataBase64": vectorcraft_format::base64_encode(&approved)});
    assert_eq!(run(&mut s, "plugin.inspect", inspect)["needsApproval"], true, "the grant left behind stops counting");

    std::fs::write(&file, &approved).unwrap();
    std::fs::write(&grants, b"not a list").unwrap();
    run(&mut s, "plugin.install", replace.clone());
    assert_eq!(std::fs::read(&file).unwrap(), plain, "a grants file that isn't a list approves nothing");

    std::fs::write(&file, &approved).unwrap();
    std::fs::write(&grants, vec![b' '; (1 << 20) + 1]).unwrap();
    run(&mut s, "plugin.install", replace);
    assert_eq!(std::fs::read(&file).unwrap(), plain, "a grants file over its size limit approves nothing");

    std::fs::remove_file(&grants).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A grant that can't be removed stops counting for the session when the module it covers can't be
/// written back either: the store holds the new module, and the old bytes would otherwise install
/// without approval.
#[test]
fn a_grant_left_behind_when_its_module_cannot_go_back_stops_counting() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-put-back");
    let id = "test.engine.permissions.failedputback";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let entry = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();

    crate::store::PUT_BACK_FAILS.set(true);
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    crate::store::PUT_BACK_FAILS.set(false);
    assert_eq!(std::fs::read(&file).unwrap(), plain, "the store keeps the new module");
    assert_eq!(std::fs::read(&grants).unwrap(), full);
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true, "the grant left behind stops counting");
    let refused = s.execute("plugin.install", &json!({"dataBase64": approved_data, "replace": true})).unwrap_err().to_string();
    assert!(refused.contains("doc.read"), "{refused}");

    std::fs::remove_file(&grants).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An entry of `grants.json` that this version can't use is kept for a version that can, so when it
/// can't be removed, neither `plugin.remove` nor a replacing module gets past it.
#[test]
fn an_unusable_entry_that_cannot_be_removed_stops_plugin_remove() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-remove-other");
    let id = "test.engine.permissions.removeother";
    let empty = json!({"objects": []});
    let first = asking(id, "null", &empty);
    let second = asking(id, "[]", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first)}));
    let file = s.stored_plugin_file(id).unwrap();
    let entry = json!({"id": id, "hash": "0".repeat(64), "permissions": ["no.such.permission"]});
    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();

    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "{refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in stays installed");
    assert_eq!(std::fs::read(&file).unwrap(), first, "the store keeps the module");
    assert_eq!(std::fs::read(&grants).unwrap(), full);

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&second), "replace": true}));
    assert_eq!(std::fs::read(&file).unwrap(), first, "the store gets its module back");

    std::fs::write(&grants, serde_json::to_vec(&json!([entry])).unwrap()).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert!(!grants.exists(), "the removal takes the entry out of the file");
}

/// A grant that can't be removed when no module is stored for its id has no module to go with, so
/// it stops counting for the session.
#[test]
fn a_grant_that_cannot_be_removed_and_has_no_stored_module_stops_counting() {
    let folder = crate::tests_links::Folder::new("plugin-store-grant-no-module");
    let id = "test.engine.permissions.forgetnomodule";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    let entry = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();
    std::fs::remove_file(&file).unwrap();

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    assert!(!std::path::Path::new(&file).exists(), "the store keeps no module");
    assert_eq!(std::fs::read(&grants).unwrap(), full);
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true);

    std::fs::remove_file(&grants).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A grant that a load of the plug-in store should forget and can't stays out of the approvals in
/// the process: both when `grants.json` can't be rewritten and when it can't be read at the load.
/// A grant recorded later counts again, and another store's grant for the id counts.
#[test]
fn a_grant_the_load_cannot_remove_stops_counting_in_the_process() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-load-forget");
    let elsewhere = crate::tests_links::Folder::new("plugin-store-load-forget-other");
    let id = "test.engine.permissions.loadforget";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let needs_approval = json!({"dataBase64": approved_data});
    let grants = folder.0.join("grants.json");
    let entry = json!({"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]});
    let list = json!([entry]).to_string();
    let recorded = |dir: &std::path::Path| crate::store::signed_grants_file(dir, &list);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain)}));

    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert_eq!(std::fs::read(&grants).unwrap(), full, "the load can't rewrite the file");
    assert_eq!(run(&mut next, "plugin.inspect", needs_approval.clone())["needsApproval"], true);
    let refused = next.execute("plugin.install", &json!({"dataBase64": approved_data, "replace": true})).unwrap_err().to_string();
    assert!(refused.contains("doc.read"), "{refused}");

    std::fs::write(elsewhere.0.join("grants.json"), recorded(&elsewhere.0)).unwrap();
    next.attach_plugin_store(elsewhere.0.clone());
    assert_eq!(run(&mut next, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "that store's grant counts");

    // A load that can rewrite the file forgets the grant, and the store has nothing ignored again.
    std::fs::write(&grants, recorded(&folder.0)).unwrap();
    next.attach_plugin_store(folder.0.clone());
    assert!(!grants.exists(), "the load removes the grant");

    // A directory at the file's path gives a read error on every platform.
    std::fs::create_dir(&grants).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let mut third = session();
    third.attach_plugin_store(folder.0.clone());
    std::fs::remove_dir(&grants).unwrap();
    std::fs::write(&grants, recorded(&folder.0)).unwrap();
    assert_eq!(run(&mut third, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "the file reads again, and the grant doesn't count");

    // Attaching the same store again, with no stored module to try the removal for, keeps it out.
    let file = third.stored_plugin_file(id).unwrap();
    std::fs::remove_file(&file).unwrap();
    third.attach_plugin_store(folder.0.clone());
    assert_eq!(run(&mut third, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "the same store's grant stays out");

    // A later load in the session doesn't count it either, for the bytes it covers.
    std::fs::write(&file, &approved).unwrap();
    vectorcraft_plugins::registry::remove(id);
    third.load_stored_plugins();
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "the formerly approved module isn't loaded");

    run(&mut third, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"], "replace": true}));
    assert_eq!(run(&mut third, "plugin.inspect", needs_approval)["needsApproval"], false, "the user granted it again");
    run(&mut third, "plugin.remove", json!({"id": id}));
}

/// A grant one session stops counting stops counting for every session in the process attached to
/// the same folder, by any path to it: one attached before, one attached after with no stored module
/// to try the removal for, and one that comes back from another folder. A successful write of the
/// grant in any of them makes it count in all of them again.
#[test]
fn an_ignored_stored_grant_is_shared_by_sessions_on_the_same_folder() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-shared-ignore");
    let elsewhere = crate::tests_links::Folder::new("plugin-store-shared-ignore-other");
    let id = "test.engine.permissions.sharedignore";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let needs_approval = json!({"dataBase64": approved_data});
    let grants = folder.0.join("grants.json");
    let entry = json!({"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]});
    let list = json!([entry]).to_string();
    let recorded = |dir: &std::path::Path| crate::store::signed_grants_file(dir, &list);
    std::fs::write(&grants, recorded(&folder.0)).unwrap();
    let mut first = session();
    first.attach_plugin_store(folder.0.clone());
    let inside = folder.0.join("inside");
    std::fs::create_dir(&inside).unwrap();
    let mut other = session();
    other.attach_plugin_store(inside.join(".."));
    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "the recorded grant counts");

    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();
    run(&mut first, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain)}));
    let file = first.stored_plugin_file(id).unwrap();
    assert!(!std::path::Path::new(&file).exists(), "the store keeps no module");
    assert_eq!(std::fs::read(&grants).unwrap(), full);

    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "the other session doesn't count it");
    let refused = other.execute("plugin.install", &json!({"dataBase64": approved_data, "replace": true})).unwrap_err().to_string();
    assert!(refused.contains("doc.read"), "{refused}");
    std::fs::write(&file, &approved).unwrap();
    vectorcraft_plugins::registry::remove(id);
    other.load_stored_plugins();
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "the formerly approved module isn't loaded");
    std::fs::remove_file(&file).unwrap();

    let mut later = session();
    later.attach_plugin_store(folder.0.clone());
    assert_eq!(run(&mut later, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "a session attached later doesn't count it");

    std::fs::write(elsewhere.0.join("grants.json"), recorded(&elsewhere.0)).unwrap();
    other.attach_plugin_store(elsewhere.0.clone());
    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "that store's grant counts");
    other.attach_plugin_store(folder.0.clone());
    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "back on the folder, it doesn't");

    std::fs::write(&grants, recorded(&folder.0)).unwrap();
    assert!(later.store_grant(id, Some(serde_json::from_value(entry).unwrap())), "the file can be written");
    for s in [&mut first, &mut other, &mut later] {
        assert_eq!(run(s, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "it counts again");
    }
    std::fs::remove_file(&grants).unwrap();
}

/// A plug-in folder that doesn't exist yet gets the key it gets once it is made, and every path to a
/// folder gets the same key.
#[test]
fn a_plugin_folder_has_one_key_for_every_path_to_it() {
    use crate::store::plugin_store_key;
    let folder = crate::tests_links::Folder::new("plugin-store-key");
    let dir = folder.0.join("Plug-ins");
    let before = plugin_store_key(&dir);
    assert_eq!(plugin_store_key(&dir.join("sub").join("..")), before);
    assert_eq!(plugin_store_key(&folder.0.join(".").join("Plug-ins")), before);
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(plugin_store_key(&dir), before, "the key stays when the folder is made");
    assert_eq!(plugin_store_key(&dir.join(".")), before);
    #[cfg(windows)]
    {
        let plain = std::path::absolute(&dir).unwrap();
        let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", plain.display()));
        assert_eq!(plugin_store_key(&verbatim), before, "a verbatim path names the same folder");
    }
}

/// Sessions attached to a plug-in folder before it exists, by paths that only name the same folder
/// once it is made, share the grants the process doesn't count for it. A grant that one session
/// writes while another fails to remove it keeps counting.
#[test]
fn sessions_attached_before_the_folder_exists_share_its_ignored_grants() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-late-folder");
    let id = "test.engine.permissions.latefolder";
    let approved = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let needs_approval = json!({"dataBase64": vectorcraft_format::base64_encode(&approved)});
    let entry = json!({"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]});
    std::fs::create_dir_all(folder.0.join("a").join("b")).unwrap();
    let dir = folder.0.join("a").join("Plug-ins");
    // On disk `link/..` is `a`, so `link/../Plug-ins` is the folder; by name it is a `Plug-ins` beside `a`.
    // On Windows the folder is named in other letter case.
    #[cfg(unix)]
    let alias = {
        std::os::unix::fs::symlink(folder.0.join("a").join("b"), folder.0.join("link")).unwrap();
        folder.0.join("link").join("..").join("Plug-ins")
    };
    #[cfg(windows)]
    let alias = folder.0.join("A").join("PLUG-INS");
    #[cfg(not(any(unix, windows)))]
    let alias = dir.clone();
    let mut first = session();
    first.attach_plugin_store(dir.clone());
    let mut other = session();
    other.attach_plugin_store(alias);
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("grants.json"), crate::store::signed_grants_file(&dir, &json!([entry]).to_string())).unwrap();
    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "the recorded grant counts");

    first.ignore_stored_grant(id, first.grant_writes());
    assert_eq!(run(&mut other, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "the other session doesn't count it");
    assert!(other.store_grant(id, Some(serde_json::from_value(entry.clone()).unwrap())), "the file can be written");
    assert_eq!(run(&mut first, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "it counts again");

    // A write that fails in one session while another writes the grant for the id leaves the grant
    // counting.
    let before = first.grant_writes();
    assert!(other.store_grant(id, Some(serde_json::from_value(entry).unwrap())), "the other session writes the grant");
    first.ignore_stored_grant(id, before);
    assert_eq!(run(&mut first, "plugin.inspect", needs_approval)["needsApproval"], false, "the written grant counts");
    std::fs::remove_file(dir.join("grants.json")).unwrap();
}

/// Grant writes that change nothing, each for another id, don't grow what the process keeps past its
/// limit.
#[test]
fn the_process_keeps_a_bounded_number_of_grant_writes() {
    let folder = crate::tests_links::Folder::new("plugin-store-writes-kept");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    for n in 0..300 {
        assert!(s.store_grant(&format!("test.engine.permissions.unknown{n}"), None), "nothing to remove is a success");
    }
    assert!(Session::grant_writes_kept() <= 256, "{}", Session::grant_writes_kept());
}

/// A session attached by a link to a plug-in folder matches the grants the process doesn't count
/// with the folder the link leads to now, not the one it led to when the session was attached.
#[cfg(unix)]
#[test]
fn a_linked_plugin_folder_uses_the_ignored_grants_of_where_the_link_leads() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-relinked");
    let id = "test.engine.permissions.relinked";
    let approved = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let needs_approval = json!({"dataBase64": vectorcraft_format::base64_encode(&approved)});
    let entry = json!({"id": id, "hash": sha256_hex(&approved), "permissions": ["doc.read"]});
    let (old, new, link) = (folder.0.join("old"), folder.0.join("new"), folder.0.join("Plug-ins"));
    for dir in [&old, &new] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("grants.json"), crate::store::signed_grants_file(dir, &json!([entry]).to_string())).unwrap();
    }
    std::os::unix::fs::symlink(&old, &link).unwrap();
    let mut linked = session();
    linked.attach_plugin_store(link.clone());
    assert_eq!(run(&mut linked, "plugin.inspect", needs_approval.clone())["needsApproval"], false, "the recorded grant counts");

    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&new, &link).unwrap();
    let mut direct = session();
    direct.attach_plugin_store(new.clone());
    direct.ignore_stored_grant(id, direct.grant_writes());
    assert_eq!(run(&mut linked, "plugin.inspect", needs_approval.clone())["needsApproval"], true, "the link leads to the ignored grant");
    assert!(linked.store_grant(id, Some(serde_json::from_value(entry).unwrap())), "the file can be written");
    assert_eq!(run(&mut direct, "plugin.inspect", needs_approval)["needsApproval"], false, "it counts again");
}

/// A grants file that can't be opened or read may name the old module once it reads again, so
/// neither a module listing no permissions nor `plugin.remove` gets past it. A directory at the
/// file's path gives a read error on every platform.
#[test]
fn a_grants_file_that_cannot_be_read_keeps_the_grant_and_the_module_it_covers() {
    let folder = crate::tests_links::Folder::new("plugin-store-unread-grants");
    let id = "test.engine.permissions.unreadgrants";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    let recorded = std::fs::read(&grants).unwrap();
    std::fs::remove_file(&grants).unwrap();
    std::fs::create_dir(&grants).unwrap();

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store gets the module the grant covers back");

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"], "replace": true}));
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "{refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in stays installed");
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store keeps the module");

    std::fs::remove_dir(&grants).unwrap();
    std::fs::write(&grants, &recorded).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert!(!grants.exists(), "the file reads again and the grant goes");
}

/// `plugin.remove` returns an error and keeps the plug-in when its grant can't be removed from
/// `grants.json`; a second one tries again. A grants file that doesn't hold a list doesn't stop it.
#[test]
fn a_grant_that_cannot_be_removed_stops_plugin_remove() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-remove");
    let id = "test.engine.permissions.removefail";
    let approved = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    let recorded = std::fs::read(&grants).unwrap();
    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let entry = crate::store::grant_entries(&recorded).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();
    let data = crate::store::plugin_data_dir(&folder.0, id);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), b"{}").unwrap();

    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in stays installed");
    assert!(vectorcraft_plugins::registry::granted(id).is_some(), "it keeps its grant");
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store keeps the module the grant covers");
    assert_eq!(std::fs::read(&grants).unwrap(), full);
    assert!(data.join("settings.json").is_file(), "it keeps its settings");

    // Settings that can't be moved aside leave the grant recorded. A file at the aside path stops
    // the move on Unix, and a file held open in the folder stops it on Windows.
    std::fs::write(&grants, &recorded).unwrap();
    let mut aside = data.clone().into_os_string();
    aside.push(".removed");
    let aside = std::path::PathBuf::from(aside);
    std::fs::write(&aside, b"in the way").unwrap();
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::File::options().read(true).share_mode(1).open(data.join("settings.json")).unwrap()
    };
    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err());
    #[cfg(windows)]
    drop(held);
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the grant stays while the settings do");
    assert!(vectorcraft_plugins::registry::get(id).is_some());
    let _ = std::fs::remove_file(&aside);

    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert!(!grants.exists(), "the second removal forgets the grant");

    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    std::fs::write(&grants, b"not a list").unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "a grants file that isn't a list approves nothing");
    assert!(!std::path::Path::new(&file).exists());
}

/// When `plugin.remove` can't remove the grant and can't move the settings back either, its error
/// says where the settings are, and the plug-in gets no storage until they are back. A second
/// removal that can't remove the grant moves them back rather than deleting them, and so does the
/// next load of the plug-in.
#[test]
fn settings_that_cannot_be_moved_back_are_reported_and_moved_back_later() {
    let folder = crate::tests_links::Folder::new("plugin-store-failed-move-back");
    let id = "test.engine.permissions.movebackfail";
    let approved = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    let recorded = std::fs::read(&grants).unwrap();
    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let entry = crate::store::grant_entries(&recorded).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();
    let data = crate::store::plugin_data_dir(&folder.0, id);
    let settings = br#"{"zoom":"aGVsbG8="}"#;
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), settings).unwrap();
    let mut aside = data.clone().into_os_string();
    aside.push(".removed");
    let aside = std::path::PathBuf::from(aside);

    crate::store::MOVE_BACK_FAILS.set(true);
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    crate::store::MOVE_BACK_FAILS.set(false);
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "{refused}");
    assert!(refused.contains(&aside.display().to_string()) && refused.contains("the folder is in use"), "{refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in stays installed");
    assert!(!data.exists());
    assert_eq!(std::fs::read(aside.join("settings.json")).unwrap(), settings);
    assert!(vectorcraft_plugins::registry::storage(id).is_none(), "no empty settings take their place");

    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert_eq!(refused, crate::store::GRANT_NOT_REMOVED);
    assert_eq!(std::fs::read(data.join("settings.json")).unwrap(), settings, "the second removal moves the settings back");
    assert!(!aside.exists());

    crate::store::MOVE_BACK_FAILS.set(true);
    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err());
    crate::store::MOVE_BACK_FAILS.set(false);
    assert!(!data.exists());

    // A folder of the plug-in's own made meanwhile is used, and a removal that can't remove the
    // grant leaves both.
    let newer = br#"{"zoom":"bmV3"}"#;
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), newer).unwrap();
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert_eq!(refused, crate::store::GRANT_NOT_REMOVED);
    assert_eq!(std::fs::read(data.join("settings.json")).unwrap(), newer);
    assert_eq!(std::fs::read(aside.join("settings.json")).unwrap(), settings, "the kept settings stay");
    std::fs::remove_dir_all(&data).unwrap();

    // A restart loads the plug-in again with its settings.
    std::fs::write(&grants, &recorded).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in loads");
    assert_eq!(std::fs::read(data.join("settings.json")).unwrap(), settings, "the load moves the settings back");
    assert!(!aside.exists());

    run(&mut next, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert!(!data.exists() && !aside.exists(), "the removal deletes the settings");
    assert_eq!(std::fs::read_dir(data.parent().unwrap()).unwrap().count(), 0, "nothing is left beside them");
}

/// What a deletion left in a plug-in's renamed settings folder, marked by the `.delete` file beside
/// it, isn't moved back. When that file can't be written, nothing is deleted, so the folder stays
/// whole and counts as kept settings.
#[test]
fn a_removal_deletes_only_folders_it_marked() {
    let folder = crate::tests_links::Folder::new("plugin-store-delete-mark");
    let id = "test.engine.permissions.deletemark";
    let approved = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let install = json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]});
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    let data = crate::store::plugin_data_dir(&folder.0, id);
    let settings = br#"{"zoom":"aGVsbG8="}"#;
    let mut aside = data.clone().into_os_string();
    aside.push(".removed");
    let aside = std::path::PathBuf::from(aside);
    let mut marker = aside.clone().into_os_string();
    marker.push(".delete");

    // The next install starts with no settings, and its removal deletes the leftover and the mark.
    std::fs::create_dir_all(&aside).unwrap();
    std::fs::write(aside.join("settings.json"), settings).unwrap();
    std::fs::write(&marker, b"").unwrap();
    run(&mut next, "plugin.install", install.clone());
    assert!(!data.exists(), "a leftover of a deletion isn't moved back");
    run(&mut next, "plugin.remove", json!({"id": id}));
    assert_eq!(std::fs::read_dir(data.parent().unwrap()).unwrap().count(), 0, "the leftover and its mark are deleted");

    // When the mark can't be written, the removal deletes nothing: installing the id again needs
    // `replace`, and a removal of the id that isn't installed deletes the folder.
    run(&mut next, "plugin.install", install.clone());
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), settings).unwrap();
    crate::store::MARKER_WRITE_FAILS.set(true);
    let removed = next.execute("plugin.remove", &json!({"id": id}));
    crate::store::MARKER_WRITE_FAILS.set(false);
    assert_eq!(removed.unwrap(), json!({"removed": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(std::fs::read(aside.join("settings.json")).unwrap(), settings, "nothing is deleted without the mark");
    assert!(!std::path::Path::new(&marker).exists());
    assert!(next.execute("plugin.install", &install).is_err(), "the kept settings go to a new install only with `replace`");
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(std::fs::read(aside.join("settings.json")).unwrap(), settings);
    run(&mut next, "plugin.remove", json!({"id": id}));
    assert_eq!(std::fs::read_dir(data.parent().unwrap()).unwrap().count(), 0, "the removal of the id deletes the kept folder");
}

/// Windows keeps a file another program holds open without delete sharing, so the last grant can't
/// be removed by deleting `grants.json`.
#[cfg(windows)]
// test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
#[test]
fn a_grants_file_that_cannot_be_deleted_keeps_the_stored_module() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let folder = crate::tests_links::Folder::new("plugin-store-held-grants");
    let id = "test.engine.permissions.heldgrants";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();

    let held = std::fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(&grants).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    drop(held);
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store gets the module the grant covers back");
    assert!(grants.exists());

    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// When the last grant can't be removed because `grants.json` can't be deleted, a replacing module
/// that asks for no permissions doesn't stay in the store: the store gets back the earlier module,
/// and the file is left as it was. The generation was raised before the removal and stays raised, so
/// the file left in place grants nothing and the module asks again.
#[test]
fn a_grants_file_whose_deletion_fails_keeps_the_stored_module() {
    let folder = crate::tests_links::Folder::new("plugin-store-undeletable-grants");
    let id = "test.engine.permissions.undeletablegrants";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    let file = s.stored_plugin_file(id).unwrap();
    let recorded = std::fs::read(&grants).unwrap();

    crate::store::GRANTS_DELETE_FAILS.set(true);
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    crate::store::GRANTS_DELETE_FAILS.set(false);
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store gets the module the grant covers back");
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the file stays as it was");
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true, "the file left in place grants nothing");

    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists(), "a removal that can delete the file forgets the grant");
}

/// A plug-in folder that leaves a module listing no permissions under an id forgets the process's
/// grant for it, unless a later file in the folder leaves a granted module there. A grant kept in
/// the plug-in store stays, with the stored module it covers.
#[test]
fn a_plugin_folder_ends_the_process_grant_of_an_id_it_replaces() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let id = "test.engine.permissions.folderstale";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let plain = asking(id, "null", &empty);
    let dir = crate::tests_links::Folder::new("plugin-folder-stale-grant");
    std::fs::write(dir.0.join("a-plain.wasm"), &plain).unwrap();
    std::fs::write(dir.0.join("b-approved.wasm"), &approved).unwrap();
    let path = json!({"path": dir.0.display().to_string()});
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));

    let r = run(&mut s, "plugin.reload", path.clone());
    assert_eq!(r["failed"], json!([]), "{r}");
    assert!(vectorcraft_plugins::registry::granted(id).is_some(), "the granted module is the one left");

    std::fs::remove_file(dir.0.join("b-approved.wasm")).unwrap();
    let r = run(&mut s, "plugin.reload", path.clone());
    assert_eq!(r["loaded"], json!([id]), "{r}");
    assert!(vectorcraft_plugins::registry::granted(id).is_none());
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true);
    run(&mut s, "plugin.remove", json!({"id": id}));

    let store = crate::tests_links::Folder::new("plugin-folder-stale-grant-store");
    let mut stored = session();
    stored.attach_plugin_store(store.0.clone());
    run(&mut stored, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"]}));
    let grants = store.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    run(&mut stored, "plugin.reload", path);
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the store still holds the module its grant covers");
    assert_eq!(run(&mut stored, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], false);
    run(&mut stored, "plugin.remove", json!({"id": id}));
}

/// A stored module whose bytes changed is skipped at the next start and stays in the store with its
/// grant, and the original bytes load again. A stored grant whose hash is malformed covers nothing.
/// With a store attached, a matching grant held only by the process doesn't count.
#[test]
fn a_stored_grant_covers_only_the_stored_module_it_recorded() {
    use vectorcraft_plugins::permissions::{Grant, GrantToken, Permission, sha256_hex};
    let folder = crate::tests_links::Folder::new("plugin-store-recorded-module");
    let id = "test.engine.permissions.storedbytes";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "error": null}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    let grants = folder.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    let module = std::fs::read_dir(&folder.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "wasm"))
        .expect("the stored module");
    let forget = || {
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
    };
    let starts = || {
        forget();
        let mut next = session();
        next.attach_plugin_store(folder.0.clone());
        vectorcraft_plugins::registry::get(id).is_some()
    };
    assert!(starts(), "the module that was approved loads");
    std::fs::write(&module, &changed).unwrap();
    assert!(!starts(), "other bytes under the old grant are skipped");
    assert_eq!(std::fs::read(&module).unwrap(), changed, "the module stays in the store");
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "its grant stays");
    std::fs::write(&module, &first).unwrap();
    assert!(starts(), "the approved bytes load again");

    // A malformed hash is no wildcard, even for the module on disk.
    let upper = sha256_hex(&first).to_uppercase();
    for hash in ["", "00", upper.as_str()] {
        std::fs::write(
            &grants,
            crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": hash, "permissions": ["doc.read"]}]).to_string()),
        )
        .unwrap();
        assert!(!starts(), "hash {hash:?}");
    }

    // The store's grants are the ones that count, even when the process holds one for these bytes.
    std::fs::write(&grants, &recorded).unwrap();
    assert!(starts());
    let mut attached = session();
    attached.attach_plugin_store(folder.0.clone());
    vectorcraft_plugins::registry::grant(GrantToken::after_engine_approval(Grant {
        id: id.into(),
        hash: sha256_hex(&changed),
        permissions: vec![Permission::DocRead],
    }));
    let inspected = run(&mut attached, "plugin.inspect", json!({"dataBase64": vectorcraft_format::base64_encode(&changed)}));
    assert_eq!(inspected["needsApproval"], true, "a grant held only by the process doesn't count with a store attached");
    run(&mut attached, "plugin.remove", json!({"id": id}));
}

/// A write to the plug-in store that fails leaves the store's module beside the grant that approved
/// it, so the old module loads at the next start: a module that can't be written doesn't update the
/// grant, and a grant that can't be written puts the old module back. On a first install, it takes
/// the new module out again.
#[test]
fn a_failed_store_write_keeps_the_stored_module_with_its_grant() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-failed-write");
    let id = "test.engine.permissions.failedwrite";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read","doc.write"]"#, &json!({"objects": []}));
    let first_data = vectorcraft_format::base64_encode(&first);
    let update = json!({"dataBase64": vectorcraft_format::base64_encode(&changed), "grant": ["doc.read", "doc.write"], "replace": true});
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": first_data, "grant": ["doc.read"]}));
    let grants = folder.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let starts = || {
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
        let mut next = session();
        next.attach_plugin_store(folder.0.clone());
        vectorcraft_plugins::registry::get(id).map(|p| p.hash().to_string())
    };
    let block = |path: &std::path::Path| {
        std::fs::remove_file(path).unwrap();
        std::fs::create_dir_all(path.join("block")).unwrap();
    };

    // The module can't be written: the grant stays the old module's.
    block(&module);
    run(&mut s, "plugin.install", update.clone());
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the grant isn't updated for a module that wasn't stored");
    std::fs::remove_dir_all(&module).unwrap();
    std::fs::write(&module, &first).unwrap();
    assert_eq!(starts(), Some(sha256_hex(&first)), "the old module loads after a failed module write");

    // The grants file is full: the new grant, which is longer, doesn't fit.
    let cap = 1 << 20;
    let mut entries: Vec<Value> = crate::store::grant_entries(&recorded);
    entries.push(json!({"id": "", "pad": ""}));
    let room = cap - crate::store::signed_grants_file(&folder.0, &serde_json::to_string(&entries).unwrap()).len();
    *entries.last_mut().unwrap() = json!({"id": "", "pad": "x".repeat(room)});
    let full = crate::store::signed_grants_file(&folder.0, &serde_json::to_string(&entries).unwrap());
    assert_eq!(full.len(), cap);
    std::fs::write(&grants, &full).unwrap();
    run(&mut s, "plugin.install", update.clone());
    assert_eq!(std::fs::read(&grants).unwrap(), full, "not written past the cap");
    assert_eq!(std::fs::read(&module).unwrap(), first, "the old module is put back");
    assert_eq!(starts(), Some(sha256_hex(&first)), "the old module loads after a failed grant write");

    // The grants file can't be read, so nothing can be recorded in it.
    block(&grants);
    run(&mut s, "plugin.install", update.clone());
    assert_eq!(std::fs::read(&module).unwrap(), first, "the old module is put back");
    std::fs::remove_dir_all(&grants).unwrap();
    std::fs::write(&grants, &recorded).unwrap();
    assert_eq!(starts(), Some(sha256_hex(&first)), "the old module loads once the grants are readable");

    // A stored module that can't be read back isn't replaced, so a failed grant write can't lose it.
    let oversized = vectorcraft_plugins::Limits::default().max_module_bytes as u64 + 1;
    std::fs::File::options().write(true).open(&module).unwrap().set_len(oversized).unwrap();
    block(&grants);
    run(&mut s, "plugin.install", update);
    assert_eq!(std::fs::metadata(&module).unwrap().len(), oversized, "the stored module stays");
    std::fs::remove_dir_all(&grants).unwrap();
    std::fs::write(&grants, &recorded).unwrap();
    std::fs::write(&module, &first).unwrap();

    // A first install whose grant can't be written leaves no module without a grant in the store.
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!module.exists() && !grants.exists());
    std::fs::create_dir_all(grants.join("block")).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": first_data, "grant": ["doc.read"]}));
    assert!(!module.exists(), "the store holds no module its grants don't cover");
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
}

/// An install refused because another session revoked the grant its checks relied on writes
/// nothing: a store that kept the grant and lost the module gets no module back, its grants stay as
/// they were, and the plug-in installed with the id and the other session's revoke stand. `grant`
/// approves the module by itself.
#[test]
fn a_grant_revoked_while_installing_leaves_the_store_as_it_was() {
    use vectorcraft_plugins::permissions::sha256_hex;
    use vectorcraft_plugins::registry;
    let folder = crate::tests_links::Folder::new("plugin-store-revoked-while-installing");
    let id = "test.engine.permissions.revokedwhileinstalling";
    let bytes = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&bytes);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let grants = folder.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    std::fs::remove_file(&module).unwrap();

    crate::cmd::plugin::BEFORE_INSTALL.set(Some(Box::new(move || {
        registry::revoke(id);
    })));
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("asks for the permissions doc.read"), "{e}");
    assert!(!module.exists(), "no module is stored");
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the grants stay as they were");
    assert!(registry::granted(id).is_none(), "the other session's revoke stands");
    assert_eq!(registry::get(id).map(|p| p.hash().to_string()), Some(sha256_hex(&bytes)), "the installed plug-in stays");

    crate::cmd::plugin::BEFORE_INSTALL.set(Some(Box::new(move || {
        registry::revoke(id);
    })));
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert_eq!(std::fs::read(&module).unwrap(), bytes, "a module `grant` approves is stored");
    assert!(registry::granted(id).is_some_and(|g| g.hash == sha256_hex(&bytes)));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A plug-in another session installs with the id while a module is checked takes the place the
/// checks found free. Without `replace`, or with `replace: false`, the install is refused, writes no
/// module and leaves that plug-in installed; with `replace: true` the module takes its place.
#[test]
fn a_plug_in_installed_while_installing_needs_replace() {
    use vectorcraft_plugins::permissions::sha256_hex;
    use vectorcraft_plugins::registry;
    let folder = crate::tests_links::Folder::new("plugin-store-installed-while-installing");
    let id = "test.engine.installedwhileinstalling";
    let ours = asking(id, "[]", &json!({"objects": []}));
    let theirs = asking(id, "[]", &json!({"objects": [], "documentData": null}));
    let data = vectorcraft_format::base64_encode(&ours);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let installed = || registry::get(id).map(|p| p.hash().to_string());
    let meanwhile = |theirs: Vec<u8>| -> Option<Box<dyn FnOnce()>> {
        Some(Box::new(move || {
            registry::install_bytes(&theirs).unwrap();
        }))
    };

    for (replace, why) in [(Value::Null, "is another module than"), (json!(false), "is already installed")] {
        crate::cmd::plugin::BEFORE_INSTALL.set(meanwhile(theirs.clone()));
        let mut params = json!({"dataBase64": data});
        if !replace.is_null() {
            params["replace"] = replace.clone();
        }
        let e = s.execute("plugin.install", &params).unwrap_err().to_string();
        assert!(e.contains(why), "{replace}: {e}");
        assert!(!module.exists(), "{replace}: no module is stored");
        assert_eq!(installed(), Some(sha256_hex(&theirs)), "{replace}: the other plug-in stays installed");
        registry::remove(id);
    }

    crate::cmd::plugin::BEFORE_INSTALL.set(meanwhile(theirs));
    run(&mut s, "plugin.install", json!({"dataBase64": data, "replace": true}));
    assert_eq!(std::fs::read(&module).unwrap(), ours);
    assert_eq!(installed(), Some(sha256_hex(&ours)));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Without a plug-in store, the install's approval comes from the grant it read first, the one it
/// checks again before it installs: a grant another session records after that read approves
/// nothing, so a revoke that follows it can't be undone by the install recording it again.
#[test]
fn a_grant_recorded_and_revoked_while_installing_approves_nothing() {
    use vectorcraft_plugins::permissions::{Grant, GrantToken, Permission, sha256_hex};
    use vectorcraft_plugins::registry;
    let id = "test.engine.permissions.recordedwhileinstalling";
    let bytes = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&bytes);
    let mut s = session();
    let g = Grant { id: id.into(), hash: sha256_hex(&bytes), permissions: vec![Permission::DocRead] };
    crate::cmd::plugin::AFTER_GRANT_READ.set(Some(Box::new(move || {
        registry::grant(GrantToken::after_engine_approval(g));
    })));
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("asks for the permissions doc.read"), "{e}");
    assert!(registry::get(id).is_none(), "nothing is installed");
    registry::revoke(id);
}

/// A `plugin.remove` in another session while a module is installed waits until the install has
/// written the store, then removes the module, its grant and the plug-in: nothing of it stays in
/// the store for the next launch.
#[test]
fn a_removal_while_installing_leaves_nothing_in_the_store() {
    use vectorcraft_plugins::registry;
    let folder = crate::tests_links::Folder::new("plugin-store-removed-while-installing");
    let id = "test.engine.permissions.removedwhileinstalling";
    let bytes = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&bytes);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let grants = folder.0.join("grants.json");

    let (said, heard) = std::sync::mpsc::channel::<&'static str>();
    let (handed, remover) = std::sync::mpsc::channel();
    let dir = folder.0.clone();
    crate::cmd::plugin::BEFORE_STORE.set(Some(Box::new(move || {
        let thread = std::thread::spawn(move || {
            let tell = said.clone();
            crate::cmd::plugin::WHILE_WAITING.set(Some(Box::new(move || {
                let _ = tell.send("waiting");
            })));
            let mut other = session();
            other.attach_plugin_store(dir);
            let removed = other.execute("plugin.remove", &json!({"id": id})).map(|_| ()).map_err(|e| e.to_string());
            let _ = said.send("removed");
            removed
        });
        // The removal has finished, or waits for this install.
        let first = heard.recv().unwrap_or("gone");
        let _ = handed.send((first, thread));
    })));
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let (first, thread) = remover.recv().unwrap();
    assert_eq!(thread.join().unwrap(), Ok(()));
    assert!(registry::get(id).is_none() && registry::granted(id).is_none(), "the plug-in and its grant are gone");
    assert!(!module.exists(), "no module stays in the store");
    assert!(!std::fs::read_to_string(&grants).is_ok_and(|g| g.contains(id)), "no grant stays in the store");
    assert_eq!(first, "waiting", "the removal waits for the install");
}

/// Another session that attaches the plug-in store while a new version is installed loads the
/// stored plug-ins once the install has written the store: the version that runs is the one the
/// store keeps for the next launch.
#[test]
fn a_store_loaded_while_installing_loads_the_new_version() {
    use vectorcraft_plugins::permissions::sha256_hex;
    use vectorcraft_plugins::registry;
    let folder = crate::tests_links::Folder::new("plugin-store-loaded-while-installing");
    let id = "test.engine.permissions.loadedwhileinstalling";
    let old = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let new = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "documentData": null}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&old), "grant": ["doc.read"]}));

    let (said, heard) = std::sync::mpsc::channel::<&'static str>();
    let (handed, loader) = std::sync::mpsc::channel();
    let dir = folder.0.clone();
    crate::cmd::plugin::BEFORE_STORE.set(Some(Box::new(move || {
        let thread = std::thread::spawn(move || {
            let tell = said.clone();
            crate::cmd::plugin::WHILE_WAITING.set(Some(Box::new(move || {
                let _ = tell.send("waiting");
            })));
            session().attach_plugin_store(dir);
            let _ = said.send("loaded");
        });
        // The load has finished, or waits for this install.
        let first = heard.recv().unwrap_or("gone");
        let _ = handed.send((first, thread));
    })));
    let data = vectorcraft_format::base64_encode(&new);
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"], "replace": true}));
    let (first, thread) = loader.recv().unwrap();
    thread.join().unwrap();
    assert_eq!(registry::get(id).map(|p| p.hash().to_string()), Some(sha256_hex(&new)), "the new version runs");
    assert_eq!(std::fs::read(s.stored_plugin_file(id).unwrap()).unwrap(), new, "the store keeps the new version");
    assert_eq!(first, "waiting", "the load waits for the install");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A grant of `doc.read` to plug-in `id`, the module with the SHA-256 `hash`.
fn doc_read_grant(id: &str, hash: &str) -> vectorcraft_plugins::permissions::Grant {
    serde_json::from_value(json!({"id": id, "hash": hash, "permissions": ["doc.read"]})).unwrap()
}

/// A session that uses the plug-in store `dir` without loading it, as another process using the
/// same folder does: it doesn't wait for the installs and removals of this process's sessions.
fn other_process(dir: std::path::PathBuf) -> Session {
    let mut s = Session::new();
    s.plugin_dir = Some(dir);
    s
}

/// Waits on this thread for a turn on a plug-in store, telling `waiting` before it waits.
fn tell_when_waiting(waiting: std::sync::mpsc::Sender<&'static str>) {
    crate::store::WHILE_STORE_LOCKED.set(Some(Box::new(move || {
        let _ = waiting.send("waiting");
    })));
}

/// The ids `grants.json` in `dir` holds grants for, and the hash of each.
fn stored_grant_hashes(dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    let entries = crate::store::grant_entries(&std::fs::read(dir.join("grants.json")).unwrap());
    entries.iter().map(|e| (e["id"].as_str().unwrap().to_string(), e["hash"].as_str().unwrap().to_string())).collect()
}

/// An install into a `Plug-ins` folder that another process also installs the same id into keeps a
/// module with its own grant: the other process's install waits for this one's turn on the folder,
/// between this install's module and its grant, and then writes both of its own.
#[test]
fn installs_from_two_processes_into_one_store_keep_each_module_with_its_grant() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-installs-take-turns");
    let id = "test.engine.permissions.installsturns";
    let ours = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let theirs = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "documentData": null}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());

    let (said, heard) = std::sync::mpsc::channel::<&'static str>();
    let (handed, other) = std::sync::mpsc::channel();
    let (dir, module) = (folder.0.clone(), theirs.clone());
    crate::cmd::plugin::BEFORE_GRANT_STORED.set(Some(Box::new(move || {
        let thread = std::thread::spawn(move || {
            tell_when_waiting(said.clone());
            let other = other_process(dir);
            let turn = other.plugin_store_turn().unwrap();
            let stored = crate::cmd::plugin::keep_installed(&other, &turn, id, &module, Some(doc_read_grant(id, &sha256_hex(&module))));
            let _ = said.send(if stored { "stored" } else { "not stored" });
        });
        // The other install has written the store, or waits for this one.
        let first = heard.recv().unwrap_or("gone");
        let _ = handed.send((first, thread));
    })));
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&ours), "grant": ["doc.read"]}));
    let (first, thread) = other.recv().unwrap();
    thread.join().unwrap();

    let module = std::fs::read(s.stored_plugin_file(id).unwrap()).unwrap();
    assert_eq!(stored_grant_hashes(&folder.0).get(id), Some(&sha256_hex(&module)), "the stored grant covers the stored module");
    assert_eq!(module, theirs, "the install that waited wrote last");
    assert_eq!(first, "waiting", "the other install waits for this one");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A turn on a plug-in store that ends frees the store while a copy of the lock file's handle is
/// open, as a child process that is starting holds one: another process can take a turn.
#[test]
fn an_ended_store_turn_frees_the_store_while_a_copy_of_its_handle_is_open() {
    let folder = crate::tests_links::Folder::new("plugin-store-turn-copied");
    let s = other_process(folder.0.clone());
    let turn = s.plugin_store_turn().unwrap();
    let copy = turn.lock_file().map(|file| file.try_clone().unwrap());
    assert!(copy.is_some(), "the turn is held");
    drop(turn);
    let other = std::fs::File::options().read(true).write(true).open(folder.0.join(crate::store::DISABLED_LOCK)).unwrap();
    assert!(other.try_lock().is_ok(), "an ended turn frees the store");
    drop(copy);
}

/// Grants written for two plug-ins into one `Plug-ins` folder by two processes are both kept: the
/// second write reads `grants.json` only once the first has written it.
#[test]
fn grants_written_by_two_processes_into_one_store_keep_both() {
    let folder = crate::tests_links::Folder::new("plugin-store-grants-take-turns");
    let (ours, theirs) = ("test.engine.permissions.grantturnsa", "test.engine.permissions.grantturnsb");
    let hash = vectorcraft_plugins::permissions::sha256_hex(b"module");
    let s = other_process(folder.0.clone());

    let (said, heard) = std::sync::mpsc::channel::<&'static str>();
    let (handed, other) = std::sync::mpsc::channel();
    let (dir, other_hash) = (folder.0.clone(), hash.clone());
    crate::store::AFTER_GRANTS_READ.set(Some(Box::new(move || {
        let thread = std::thread::spawn(move || {
            tell_when_waiting(said.clone());
            let written = other_process(dir).store_grant(theirs, Some(doc_read_grant(theirs, &other_hash)));
            let _ = said.send(if written { "written" } else { "not written" });
        });
        // The other write has written the file, or waits for this one.
        let first = heard.recv().unwrap_or("gone");
        let _ = handed.send((first, thread));
    })));
    assert!(s.store_grant(ours, Some(doc_read_grant(ours, &hash))), "the grant is written");
    let (first, thread) = other.recv().unwrap();
    thread.join().unwrap();

    let kept = stored_grant_hashes(&folder.0);
    assert_eq!(kept.keys().map(String::as_str).collect::<Vec<_>>(), [ours, theirs], "both grants are kept");
    assert_eq!(first, "waiting", "the other write waits for this one");
}

/// A setting a plug-in changes in one process and another setting it changes in a second process
/// using the same `Plug-ins` folder are both kept: the second process waits for the first's turn on
/// the folder and reads what it wrote. The second process is this test run again with
/// `VECTORCRAFT_TEST_PLUGIN_SETTINGS_STORE` naming the folder; it prints when it waits and when it
/// is done.
#[test]
fn settings_changed_by_two_processes_keep_both() {
    use std::io::{BufRead, Write};
    use vectorcraft_plugins::storage::Meter;
    const CHILD: &str = "VECTORCRAFT_TEST_PLUGIN_SETTINGS_STORE";
    const NAME: &str = "tests::plugins::settings_changed_by_two_processes_keep_both";
    let id = "test.engine.storagetwoprocesses";
    // Nothing a removal kept is moved back, so the storage is made without a turn on the folder.
    let attached = |s: &Session| {
        s.attach_plugin_storage(&crate::store::StoreTurn::unheld(), id);
        vectorcraft_plugins::registry::storage(id).unwrap()
    };
    if let Some(dir) = std::env::var_os(CHILD) {
        let st = attached(&other_process(std::path::PathBuf::from(dir)));
        crate::store::WHILE_STORE_LOCKED.set(Some(Box::new(|| {
            println!("settings-child-waiting");
            let _ = std::io::stdout().flush();
        })));
        st.set_setting("theirs", b"2", &mut Meter::unlimited()).unwrap();
        println!("settings-child-done");
        let _ = std::io::stdout().flush();
        return;
    }
    let folder = crate::tests_links::Folder::new("plugin-settings-two-processes");
    let st = attached(&other_process(folder.0.clone()));

    let (handed, child) = std::sync::mpsc::channel();
    let dir = folder.0.clone();
    crate::store::AFTER_SETTINGS_READ.set(Some(Box::new(move || {
        let mut process = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD, &dir)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(process.stdout.take().unwrap()).lines();
        // The other process has written the settings, or waits for this change.
        let first = lines
            .by_ref()
            .map_while(std::io::Result::ok)
            .find_map(|l| ["waiting", "done"].into_iter().find(|said| l.contains(&format!("settings-child-{said}"))));
        let _ = handed.send((first, process, lines));
    })));
    st.set_setting("ours", b"1", &mut Meter::unlimited()).unwrap();
    let (first, mut process, lines) = child.recv().unwrap();
    let rest: Vec<String> = lines.map_while(std::io::Result::ok).collect();
    assert!(process.wait().unwrap().success(), "the other process failed: {rest:?}");

    let file: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(crate::store::plugin_data_dir(&folder.0, id).join("settings.json")).unwrap()).unwrap();
    assert_eq!(file.keys().map(String::as_str).collect::<Vec<_>>(), ["ours", "theirs"], "both settings are kept");
    assert_eq!(first, Some("waiting"), "the other process waits for this change");
    vectorcraft_plugins::registry::set_storage(id, None);
}

/// When the `Plug-ins` folder can't be locked (here `disabled.lock` is a folder), `plugin.install`
/// and `plugin.remove` change nothing and say why: the plug-in installed with the id, its grant and
/// the stored module stay as they were.
#[test]
fn a_store_that_cant_be_locked_refuses_installs_and_removals() {
    use vectorcraft_plugins::{permissions::sha256_hex, registry};
    let folder = crate::tests_links::Folder::new("plugin-store-not-locked");
    let id = "test.engine.permissions.notlocked";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let second = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "documentData": null}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    let lock = folder.0.join(crate::store::DISABLED_LOCK);
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let grants = std::fs::read(folder.0.join("grants.json")).unwrap();

    let update = json!({"dataBase64": vectorcraft_format::base64_encode(&second), "grant": ["doc.read"], "replace": true});
    let refused = s.execute("plugin.install", &update).unwrap_err().to_string();
    assert!(refused.contains(crate::store::STORE_NOT_LOCKED) && refused.contains("nothing was installed"), "{refused}");
    assert_eq!(registry::get(id).map(|p| p.hash().to_string()), Some(sha256_hex(&first)), "the installed plug-in stays");
    assert_eq!(registry::granted(id).map(|g| g.hash), Some(sha256_hex(&first)), "its grant stays");
    assert_eq!(std::fs::read(s.stored_plugin_file(id).unwrap()).unwrap(), first, "the store keeps its module");
    assert_eq!(std::fs::read(folder.0.join("grants.json")).unwrap(), grants, "and its grant");

    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::STORE_NOT_LOCKED) && refused.contains("nothing was removed"), "{refused}");
    assert!(registry::get(id).is_some(), "the plug-in stays installed");
    assert!(std::path::Path::new(&s.stored_plugin_file(id).unwrap()).exists(), "and stored");

    std::fs::remove_dir(&lock).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(registry::get(id).is_none());
}

/// An update whose grant can't be written, and whose old module can't be put back either, stays in
/// the store: a disabled plug-in is turned on, as for any update the store holds. The old grant
/// doesn't cover the new module, so the next start skips it until it is approved.
#[test]
fn an_update_left_in_the_store_by_a_failed_put_back_turns_a_disabled_plugin_on() {
    if !in_own_process("an_update_left_in_the_store_by_a_failed_put_back_turns_a_disabled_plugin_on") {
        return;
    }
    use vectorcraft_plugins::{permissions::sha256_hex, registry, safe_mode};
    let folder = crate::tests_links::Folder::new("plugin-store-failed-put-back-update");
    let id = "test.engine.permissions.putbackupdate";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read","doc.write"]"#, &json!({"objects": []}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    run(&mut s, "plugin.setEnabled", json!({"id": id, "enabled": false}));
    let grants = folder.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    std::fs::remove_file(&grants).unwrap();
    std::fs::create_dir_all(grants.join("block")).unwrap();

    crate::store::PUT_BACK_FAILS.set(true);
    let update = json!({"dataBase64": vectorcraft_format::base64_encode(&changed), "grant": ["doc.read", "doc.write"], "replace": true});
    let installed = s.execute("plugin.install", &update);
    crate::store::PUT_BACK_FAILS.set(false);
    assert_eq!(installed.unwrap()["hash"], sha256_hex(&changed), "the new module runs in this session");
    assert_eq!(registry::get(id).map(|p| p.hash().to_string()), Some(sha256_hex(&changed)));
    assert_eq!(std::fs::read(s.stored_plugin_file(id).unwrap()).unwrap(), changed, "the store holds the new module");
    assert!(safe_mode::disabled().is_empty(), "the module the store holds is turned on");
    let saved = std::fs::read(folder.0.join(crate::store::DISABLED_FILE)).unwrap();
    assert!(safe_mode::parse_disabled_file(&saved).is_empty(), "nothing disabled is saved");

    std::fs::remove_dir_all(&grants).unwrap();
    std::fs::write(&grants, &recorded).unwrap();
    registry::remove(id);
    registry::revoke(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(registry::get(id).is_none(), "the old grant doesn't cover the new module");
    safe_mode::set_disabled(vec![]);
}

/// An update whose grant can't be written, and whose put-back writes the old module and then
/// reports a failure, leaves the old module in the store: a disabled plug-in stays disabled, and the
/// next start doesn't load it.
#[test]
fn an_update_put_back_that_fails_after_writing_keeps_a_disabled_plugin_off() {
    if !in_own_process("an_update_put_back_that_fails_after_writing_keeps_a_disabled_plugin_off") {
        return;
    }
    use vectorcraft_plugins::{registry, safe_mode};
    let folder = crate::tests_links::Folder::new("plugin-store-put-back-fails-after-write");
    let id = "test.engine.permissions.putbacklate";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read","doc.write"]"#, &json!({"objects": []}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    run(&mut s, "plugin.setEnabled", json!({"id": id, "enabled": false}));
    let disabled = safe_mode::disabled();
    assert!(!disabled.is_empty());
    let grants = folder.0.join("grants.json");
    let recorded = std::fs::read(&grants).unwrap();
    std::fs::remove_file(&grants).unwrap();
    std::fs::create_dir_all(grants.join("block")).unwrap();

    crate::store::PUT_BACK_FAILS_AFTER_WRITE.set(true);
    let update = json!({"dataBase64": vectorcraft_format::base64_encode(&changed), "grant": ["doc.read", "doc.write"], "replace": true});
    let installed = s.execute("plugin.install", &update);
    crate::store::PUT_BACK_FAILS_AFTER_WRITE.set(false);
    installed.unwrap();
    assert_eq!(std::fs::read(s.stored_plugin_file(id).unwrap()).unwrap(), first, "the store holds the old module");
    assert_eq!(safe_mode::disabled(), disabled, "the plug-in stays disabled");
    let saved = std::fs::read(folder.0.join(crate::store::DISABLED_FILE)).unwrap();
    assert!(!safe_mode::parse_disabled_file(&saved).is_empty(), "the disabled list on disk is kept");

    std::fs::remove_dir_all(&grants).unwrap();
    std::fs::write(&grants, &recorded).unwrap();
    registry::remove(id);
    registry::revoke(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(registry::get(id).is_none(), "the disabled old module doesn't load");
    safe_mode::set_disabled(vec![]);
}

/// A module without permissions whose install can't remove the old grant, and whose put-back writes
/// the old module and then reports a failure, leaves the old module in the store: a disabled plug-in
/// stays disabled.
#[test]
fn a_plain_update_put_back_that_fails_after_writing_keeps_a_disabled_plugin_off() {
    if !in_own_process("a_plain_update_put_back_that_fails_after_writing_keeps_a_disabled_plugin_off") {
        return;
    }
    use vectorcraft_plugins::safe_mode;
    let folder = crate::tests_links::Folder::new("plugin-store-plain-put-back-fails-after-write");
    let id = "test.engine.permissions.plainputbacklate";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let plain = asking(id, "null", &empty);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&approved), "grant": ["doc.read"]}));
    run(&mut s, "plugin.setEnabled", json!({"id": id, "enabled": false}));
    let disabled = safe_mode::disabled();
    assert!(!disabled.is_empty());
    let file = s.stored_plugin_file(id).unwrap();
    // `1e9` is written back as `1000000000.0`, which makes the rewritten file larger than the 1 MiB that is read.
    let entry = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).remove(0);
    let full = crate::store::signed_grants_file(&folder.0, &format!(r#"[{entry},{{"n":[{}]}}]"#, vec!["1e9"; 200_000].join(",")));
    std::fs::write(&grants, &full).unwrap();

    crate::store::PUT_BACK_FAILS_AFTER_WRITE.set(true);
    let installed = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&plain), "replace": true}));
    crate::store::PUT_BACK_FAILS_AFTER_WRITE.set(false);
    installed.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), approved, "the store holds the old module");
    assert_eq!(safe_mode::disabled(), disabled, "the plug-in stays disabled");
    let saved = std::fs::read(folder.0.join(crate::store::DISABLED_FILE)).unwrap();
    assert!(!safe_mode::parse_disabled_file(&saved).is_empty(), "the disabled list on disk is kept");

    std::fs::remove_file(&grants).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    safe_mode::set_disabled(vec![]);
}

/// A first install whose grant can't be written, and whose module can't be taken out of the store
/// again, stays in the store: the plug-in's file is turned on. No grant covers the module, so the
/// next start skips it until it is approved.
#[test]
fn a_first_install_left_in_the_store_by_a_failed_put_back_turns_its_file_on() {
    if !in_own_process("a_first_install_left_in_the_store_by_a_failed_put_back_turns_its_file_on") {
        return;
    }
    use vectorcraft_plugins::{registry, safe_mode};
    let folder = crate::tests_links::Folder::new("plugin-store-failed-put-back-first");
    let id = "test.engine.permissions.putbackfirst";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let module = s.stored_plugin_file(id).unwrap();
    run(&mut s, "plugin.setEnabled", json!({"file": module, "enabled": false}));
    let grants = folder.0.join("grants.json");
    std::fs::create_dir_all(grants.join("block")).unwrap();

    crate::store::PUT_BACK_FAILS.set(true);
    let installed = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    crate::store::PUT_BACK_FAILS.set(false);
    installed.unwrap();
    assert!(registry::get(id).is_some(), "the module runs in this session");
    assert_eq!(std::fs::read(&module).unwrap(), first, "the store holds the module");
    assert!(safe_mode::disabled().is_empty(), "the file the store holds is turned on");
    let saved = std::fs::read(folder.0.join(crate::store::DISABLED_FILE)).unwrap();
    assert!(safe_mode::parse_disabled_file(&saved).is_empty(), "nothing disabled is saved");

    std::fs::remove_dir_all(&grants).unwrap();
    registry::remove(id);
    registry::revoke(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(registry::get(id).is_none(), "no grant covers the module");
    safe_mode::set_disabled(vec![]);
}

/// The manifest of a filter at `api` 3 with id `id` that asks for the document information
/// `context` (a JSON list), with `doc.read` and `doc.write`, and `rest` (keys after a comma, or
/// nothing).
fn context_manifest(id: &str, context: &str, rest: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":3,"permissions":["doc.read","doc.write"],"context":{context}{rest}}}"#)
}

/// Installs `src` granted `doc.read` and `doc.write`, in place of any module with its id.
fn install_reading(s: &mut Session, src: &str) -> Value {
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    run(s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"], "replace": true}))
}

/// A filter at `api` 3 whose manifest lists `context` is given the document's settings, artboards,
/// layers and swatches in `_context.document` with nothing selected: plain values, hidden and
/// locked layers with their flags, the active artboard and the current layer marked, and the
/// document's name without its folder. A filter that doesn't list `context` is given none, and one
/// that lists it without `doc.read` or below `api` 3 doesn't install.
#[test]
fn an_unselected_filter_reads_the_document_context_it_asks_for() {
    use cmd::plugin::FilterRun;
    if !in_own_process("an_unselected_filter_reads_the_document_context_it_asks_for") {
        return;
    }
    let mut s = session();
    run(&mut s, "artboard.new", json!({"x": 500, "y": 0, "width": 100, "height": 50}));
    let hidden = run(&mut s, "layer.new", json!({"name": "Hidden", "visible": false}))["id"].as_u64().unwrap();
    let locked = run(&mut s, "layer.newSublayer", json!({"parent": hidden, "name": "Locked", "locked": true}))["id"].as_u64().unwrap();
    run(&mut s, "layer.setCurrent", json!({"id": locked}));
    run(&mut s, "swatch.new", json!({"name": "Tone", "color": "#ff0000", "global": true}));
    run(&mut s, "select.none", json!({}));
    s.doc_mut().unwrap().path = Some("/private/folder/Poster.vectorcraft".into());
    let second = s.doc().unwrap().doc.artboards[1].id;
    s.doc_mut().unwrap().active_artboard = Some(second);
    let id = "test.engine.context";
    let all = r#"["settings","artboards","layers","swatches"]"#;
    let installed = install_reading(&mut s, &tpl::returning(&context_manifest(id, all, ""), r#"{"objects":[]}"#));
    assert_eq!(installed["context"], json!(["settings", "artboards", "layers", "swatches"]));
    let swatches = run(&mut s, "swatch.list", json!({}))["swatches"].clone();
    assert!(s.doc().unwrap().selection.objects.is_empty());
    let assigned = run(&mut s, "edit.assignProfile", json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB}));
    let with_profile = FilterRun::prepare(&s, &json!({"id": id})).unwrap().params_json()["_context"]["document"]["settings"]["colorProfiles"].clone();
    assert_eq!(with_profile, assigned);
    run(&mut s, "edit.assignProfile", json!({"rgb": null}));
    let given = FilterRun::prepare(&s, &json!({"id": id})).unwrap().params_json()["_context"]["document"].clone();
    let st = s.doc().unwrap();
    let d = &st.doc;
    assert_eq!(given["revision"], json!(st.revision));
    let board = &d.artboards[1];
    let settings = json!({
        "name": "Poster.vectorcraft", "colorMode": "rgb", "units": d.units.label(), "width": board.rect.width(),
        "height": board.rect.height(), "bleed": d.setup.bleed, "rasterEffectsPpi": d.raster_ppi(), "activeArtboard": second,
    });
    assert_eq!(given["settings"], settings);
    let boards: Vec<Value> = d
        .artboards
        .iter()
        .enumerate()
        .map(|(i, a)| json!({"id": a.id, "index": i, "name": a.name, "rect": [a.rect.x0, a.rect.y0, a.rect.x1, a.rect.y1], "active": i == 1}))
        .collect();
    assert_eq!((boards.len(), &given["artboards"]), (2, &json!(boards)));
    let layers = given["layers"].as_array().unwrap();
    let rows: Vec<(String, u64, bool, bool, bool)> = layers
        .iter()
        .map(|l| {
            (l["name"].as_str().unwrap().to_string(), l["depth"].as_u64().unwrap(), l["visible"] == true, l["locked"] == true, l["current"] == true)
        })
        .collect();
    let bottom = d.layers[0].display_name();
    assert_eq!(rows, [(bottom, 0, true, false, false), ("Hidden".into(), 0, false, false, false), ("Locked".into(), 1, true, true, true)]);
    assert_eq!((&layers[0]["parentId"], &layers[1]["sublayers"], &layers[2]["parentId"]), (&Value::Null, &json!(1), &json!(hidden)));
    assert_eq!((&layers[1]["id"], &layers[2]["id"]), (&json!(hidden), &json!(locked)));
    assert_eq!(given["swatches"], swatches, "as swatch.list lists them");
    assert!(given["swatches"].as_array().unwrap().iter().any(|w| w["name"] == "Tone" && w["global"] == true));
    assert!(!given.to_string().contains("/private/folder"), "no path: {given}");
    // Only the sections asked for.
    let some = "test.engine.context.some";
    install_reading(&mut s, &tpl::returning(&context_manifest(some, r#"["layers"]"#, ""), r#"{"objects":[]}"#));
    let given = FilterRun::prepare(&s, &json!({"id": some})).unwrap().params_json()["_context"]["document"].clone();
    let keys: Vec<&String> = given.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(given.get("layers").is_some() && given.get("revision").is_some());
    // A filter without `context` is given none.
    let legacy = "test.engine.context.legacy";
    install_reading(&mut s, &tpl::returning(&tpl::manifest(legacy, "filter", "{}"), r#"{"objects":[]}"#));
    assert!(FilterRun::prepare(&s, &json!({"id": legacy})).unwrap().params_json()["_context"].get("document").is_none());
    // Without `doc.read`, or below `api` 3, it doesn't install.
    let needs = "`context` is for a filter, or a live effect with `commands`, at `api` 3 or later with the permission `doc.read`";
    for manifest in [
        format!(r#"{{"id":"{some}","name":"x","kind":"filter","api":3,"permissions":["doc.write"],"context":["layers"]}}"#),
        format!(r#"{{"id":"{some}","name":"x","kind":"filter","api":2,"permissions":["doc.read"],"context":["layers"]}}"#),
    ] {
        let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap());
        let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read", "doc.write"], "replace": true})).unwrap_err();
        assert!(e.to_string().contains(needs), "{manifest}: {e}");
    }
}

/// A document context holds at most [`cmd::plugin::MAX_CONTEXT_ITEMS`] rows in
/// [`cmd::plugin::MAX_CONTEXT_BYTES`] bytes: past either, the run fails before the plug-in starts,
/// with the document and undo history as they were. Each row comes off the run's instruction
/// budget.
#[test]
fn the_document_context_is_capped_and_its_rows_cost_instructions() {
    use cmd::plugin::{CONTEXT_FUEL_PER_ITEM, FilterRun, MAX_CONTEXT_BYTES, MAX_CONTEXT_ITEMS};
    let mut s = session();
    let id = "test.engine.context.cap";
    install_reading(&mut s, &tpl::returning(&context_manifest(id, r#"["swatches"]"#, ""), r#"{"objects":[]}"#));
    let p = json!({"id": id});
    let listed = run(&mut s, "swatch.list", json!({}))["swatches"].as_array().unwrap().len();
    let add = |s: &mut Session, n: usize| {
        s.edit("Set up", |d, _| {
            let base = d.swatches.last().unwrap().clone();
            let at = d.swatches.len();
            d.swatches.extend((at..at + n).map(|i| vectorcraft_color::Swatch { name: format!("Many {i}"), ..base.clone() }));
            Ok(())
        })
        .unwrap();
    };
    add(&mut s, MAX_CONTEXT_ITEMS - listed);
    let full = FilterRun::prepare(&s, &p).unwrap();
    assert_eq!(full.params_json()["_context"]["document"]["swatches"].as_array().map(Vec::len), Some(MAX_CONTEXT_ITEMS));
    assert_eq!(full.limits().fuel_base, full.plugin().limits().fuel_base - MAX_CONTEXT_ITEMS as u64 * CONTEXT_FUEL_PER_ITEM);
    let too_large = "the document information the plug-in asks for is too large to hand over";
    add(&mut s, 1);
    let refused = |s: &mut Session| {
        let Err(e) = FilterRun::prepare(s, &p) else { panic!("prepared past the cap") };
        assert!(e.to_string().contains(too_large), "{e}");
        let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("plugin.run", &p).unwrap_err().to_string();
        assert!(e.contains(too_large), "{e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&doc, undo));
    };
    refused(&mut s);
    // A few rows past the byte cap are refused as well.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    s.edit("Set up", |d, _| {
        d.swatches.last_mut().unwrap().name = "n".repeat(MAX_CONTEXT_BYTES);
        Ok(())
    })
    .unwrap();
    refused(&mut s);
}

/// What the user granted is kept in the plug-in store with the module: the next session installs
/// the plug-in again without asking. A stored plug-in that lists permissions nobody granted it is
/// skipped, even when another store granted it, and so is one in the Additional Plug-ins Folder
/// until it is granted on its own.
#[test]
fn granted_permissions_are_kept_and_folders_skip_the_rest() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let folder = crate::tests_links::Folder::new("plugin-store-grants");
    let id = "test.engine.permissions.stored";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]}));
    assert!(folder.0.join("grants.json").is_file());
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "installed again from the store, as granted");
    // Only a store's own grants count: the same module in another store without a grant is
    // skipped, and a grant given elsewhere is not written to that store.
    let other = crate::tests_links::Folder::new("plugin-store-grants-other");
    std::fs::write(other.0.join("copy.wasm"), &wasm).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let mut elsewhere = session();
    elsewhere.attach_plugin_store(other.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "granted in another store only");
    let e = elsewhere.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap_err().to_string();
    assert!(e.contains("`grant`"), "a grant kept in another store doesn't count here: {e}");
    let lone = "test.engine.permissions.lone";
    let lone_wasm = asking(lone, r#"["doc.read"]"#, &json!({"objects": []}));
    run(&mut elsewhere, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&lone_wasm), "grant": ["doc.read"]}));
    let kept = std::fs::read_to_string(other.0.join("grants.json")).unwrap();
    assert!(kept.contains(lone) && !kept.contains(id), "{kept}");
    run(&mut elsewhere, "plugin.remove", json!({"id": lone}));
    assert!(!other.0.join("grants.json").exists(), "the last grant removed takes the file with it");
    // Without the grant it is skipped, and the file stays.
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    std::fs::remove_file(folder.0.join("grants.json")).unwrap();
    let mut third = session();
    third.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nobody granted it");
    assert_eq!(store_files(&folder.0), 1, "the module stays in the store");

    // The Additional Plug-ins Folder skips it with a note until it is granted.
    let dir = crate::tests_links::Folder::new("plugin-folder-grants");
    std::fs::write(dir.0.join("asks.wasm"), &wasm).unwrap();
    let r = run(&mut third, "plugin.reload", json!({"path": dir.0.display().to_string()}));
    assert_eq!(r["loaded"], json!([]));
    let why = r["failed"][0]["error"].as_str().unwrap();
    assert!(why.contains("needs approval") && why.contains("doc.read"), "{why}");
    run(&mut third, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]}));
    let r = run(&mut third, "plugin.reload", json!({"path": dir.0.display().to_string()}));
    assert_eq!(r["loaded"], json!([id]));
    run(&mut third, "plugin.remove", json!({"id": id}));
    // With a store attached, only that store's grants load it from the folder: a grant given in a
    // session without a store doesn't count.
    let mut storeless = session();
    run(&mut storeless, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]}));
    vectorcraft_plugins::registry::remove(id);
    assert!(vectorcraft_plugins::registry::granted(id).is_some(), "granted in the process");
    let empty = crate::tests_links::Folder::new("plugin-store-grants-empty");
    let mut scoped = session();
    scoped.attach_plugin_store(empty.0.clone());
    let r = run(&mut scoped, "plugin.reload", json!({"path": dir.0.display().to_string()}));
    vectorcraft_plugins::registry::revoke(id);
    assert_eq!(r["loaded"], json!([]), "a grant outside this store doesn't load it");
    let why = r["failed"][0]["error"].as_str().unwrap();
    assert!(why.contains("needs approval"), "{why}");
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "not installed");
    // The preference's folder is loaded again for a session whose store holds other grants.
    let pref_dir = crate::tests_links::Folder::new("plugin-folder-pref-grants");
    std::fs::write(pref_dir.0.join("asks.wasm"), &wasm).unwrap();
    let pref = json!({"key": "pluginsFolder", "value": pref_dir.0.display().to_string()});
    run(&mut scoped, "prefs.set", pref.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing granted in this store");
    let granting = crate::tests_links::Folder::new("plugin-store-grants-pref");
    let mut granted = session();
    granted.attach_plugin_store(granting.0.clone());
    run(&mut granted, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]}));
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    run(&mut granted, "prefs.set", pref);
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "loaded under this store's grant");
    run(&mut granted, "plugin.remove", json!({"id": id}));
}

/// The registry installs a module that lists permissions only under a grant the process holds, so
/// a start and a `plugin.reload` record the store's grant for the module they load. A module in the
/// folder that nobody granted is reported and skipped, and records nothing.
#[test]
fn stored_and_reload_grants_still_install() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let store = crate::tests_links::Folder::new("plugin-store-grants-reload");
    let id = "test.engine.permissions.reload";
    let lone = "test.engine.permissions.reload.lone";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let mut s = session();
    s.attach_plugin_store(store.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]}));
    let forget = || {
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
    };
    forget();
    let mut next = session();
    next.attach_plugin_store(store.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "installed again from the store");
    assert_eq!(vectorcraft_plugins::registry::granted(id).map(|g| g.hash), Some(vectorcraft_plugins::permissions::sha256_hex(&wasm)));
    forget();
    let dir = crate::tests_links::Folder::new("plugin-folder-grants-reload");
    std::fs::write(dir.0.join("granted.wasm"), &wasm).unwrap();
    std::fs::write(dir.0.join("lone.wasm"), asking(lone, r#"["doc.read"]"#, &json!({"objects": []}))).unwrap();
    let r = run(&mut next, "plugin.reload", json!({"path": dir.0.display().to_string()}));
    assert_eq!(r["loaded"], json!([id]), "{r}");
    assert!(vectorcraft_plugins::registry::granted(id).is_some(), "the store's grant is the process's too");
    let why = r["failed"][0]["error"].as_str().unwrap();
    assert!(why.contains("needs approval") && r["failed"][0]["file"].as_str().unwrap().ends_with("lone.wasm"), "{r}");
    assert!(vectorcraft_plugins::registry::get(lone).is_none() && vectorcraft_plugins::registry::granted(lone).is_none());
    run(&mut next, "plugin.remove", json!({"id": id}));
}

/// A grant covers the module it was given to: another module under the id, listing the same
/// permissions, isn't installed from the store at the next start, a folder load reports it as
/// needing approval, and `plugin.install` asks for `grant` again, even with `replace: true`. It
/// doesn't get the settings kept for the id until the user grants it. A kept grant without a hash
/// covers no module.
#[test]
fn a_grant_covers_only_the_module_it_was_given_to() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let folder = crate::tests_links::Folder::new("plugin-store-grant-hash");
    let id = "test.engine.granthash";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, WRITES);
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    // The stored module is replaced on disk by one that reads the settings.
    let other = storing(id, READS);
    let stored: Vec<_> =
        std::fs::read_dir(&folder.0).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "wasm")).collect();
    assert_eq!(stored.len(), 1, "{stored:?}");
    std::fs::write(&stored[0], &other).unwrap();
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    vectorcraft_plugins::registry::set_storage(id, None);
    let no_storage = |how: &str| {
        assert!(vectorcraft_plugins::registry::storage(id).is_none(), "{how} gives another module the id's settings and cache");
    };
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "another module isn't loaded under the grant");
    no_storage("the next start");
    let dir = crate::tests_links::Folder::new("plugin-folder-grant-hash");
    std::fs::write(dir.0.join("other.wasm"), &other).unwrap();
    let r = run(&mut next, "plugin.reload", json!({"path": dir.0.display().to_string()}));
    assert_eq!(r["loaded"], json!([]));
    let why = r["failed"][0]["error"].as_str().unwrap();
    assert!(why.contains("needs approval"), "{why}");
    no_storage("a folder load");
    let data = vectorcraft_format::base64_encode(&other);
    let e = next.execute("plugin.install", &json!({"dataBase64": data, "replace": true})).unwrap_err().to_string();
    assert!(e.contains("`grant`"), "{e}");
    no_storage("a refused install");
    // Granted, it reads the settings the first module set.
    run(&mut next, "plugin.install", json!({"dataBase64": data, "grant": ["settings", "cache"], "replace": true}));
    run(&mut next, "plugin.run", json!({"id": id, "ids": []}));

    // A kept grant that records no hash, or an empty one, covers no module: the stored module isn't
    // installed at the next start and `plugin.inspect` asks for approval.
    for entry in [json!({"id": id, "permissions": ["settings", "cache"]}), json!({"id": id, "hash": "", "permissions": ["settings", "cache"]})] {
        std::fs::write(folder.0.join("grants.json"), crate::store::signed_grants_file(&folder.0, &json!([entry]).to_string())).unwrap();
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
        let mut again = session();
        again.attach_plugin_store(folder.0.clone());
        assert!(vectorcraft_plugins::registry::get(id).is_none(), "a grant without a hash doesn't load the module: {entry}");
        assert_eq!(run(&mut again, "plugin.inspect", json!({"dataBase64": data}))["needsApproval"], json!(true), "{entry}");
        next = again;
    }
    run(&mut next, "plugin.install", json!({"dataBase64": data, "grant": ["settings", "cache"], "replace": true}));
    run(&mut next, "plugin.remove", json!({"id": id}));
}

/// A grants file entry this version can't use (a permission it doesn't know, an invalid id) is
/// skipped without dropping the other grants, and recording a grant writes it back as it was,
/// except an entry for the plug-in being granted or removed. A grants file that doesn't parse as a
/// list is never overwritten.
#[test]
fn grants_this_version_cant_read_are_kept() {
    let folder = crate::tests_links::Folder::new("plugin-store-grants-unknown");
    let kept = "test.engine.permissions.kept";
    let added = "test.engine.permissions.added";
    let later = "test.engine.permissions.later";
    let empty = json!({"objects": []});
    let kept_wasm = asking(kept, r#"["doc.read"]"#, &empty);
    let added_wasm = asking(added, r#"["doc.read"]"#, &empty);
    let later_wasm = asking(later, r#"["doc.read"]"#, &empty);
    let future = json!({"id": later, "hash": "00", "permissions": ["doc.read", "ui.future"]});
    let invalid = json!({"id": "bad id/", "hash": "00", "permissions": ["doc.read"]});
    let grant = json!({"id": kept, "hash": vectorcraft_plugins::permissions::sha256_hex(&kept_wasm), "permissions": ["doc.read"]});
    let grants = folder.0.join("grants.json");
    std::fs::write(&grants, crate::store::signed_grants_file(&folder.0, &json!([future, grant, invalid]).to_string())).unwrap();
    std::fs::write(folder.0.join("kept.wasm"), &kept_wasm).unwrap();
    let entries = || crate::store::grant_entries(&std::fs::read(&grants).unwrap());
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(vectorcraft_plugins::registry::get(kept).is_some(), "the entries this version can't read don't drop the grant next to them");
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&added_wasm), "grant": ["doc.read"]}));
    let now = entries();
    assert_eq!(now.len(), 4, "{now:?}");
    assert!(now.contains(&future) && now.contains(&invalid), "written back as they were: {now:?}");
    assert!(now.iter().any(|e| e["id"] == added), "{now:?}");
    run(&mut s, "plugin.remove", json!({"id": added}));
    assert_eq!(entries().len(), 3);
    // Granting the plug-in an entry names replaces that entry.
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&later_wasm), "grant": ["doc.read"]}));
    let now = entries();
    assert!(!now.contains(&future), "{now:?}");
    assert_eq!(now.iter().filter(|e| e["id"] == later).count(), 1, "{now:?}");
    run(&mut s, "plugin.remove", json!({"id": later}));
    run(&mut s, "plugin.remove", json!({"id": kept}));
    assert_eq!(entries(), vec![invalid.clone()], "the last usable grant removed leaves the entry it can't read");

    // A file that doesn't hold a list is left as it is: installing still works in this session.
    for broken in [&b"[{\"id\": "[..], &b"{\"id\": \"x\"}"[..]] {
        std::fs::write(&grants, broken).unwrap();
        run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&added_wasm), "grant": ["doc.read"]}));
        assert!(vectorcraft_plugins::registry::get(added).is_some());
        assert_eq!(std::fs::read(&grants).unwrap(), broken, "not overwritten");
        run(&mut s, "plugin.remove", json!({"id": added}));
        assert_eq!(std::fs::read(&grants).unwrap(), broken, "not overwritten by a removal either");
    }

    // The file stays within the 1 MiB it is read up to: compact when pretty-printing would pass it,
    // and left as it is when even compact would.
    let cap = 1 << 20;
    let many: Vec<Value> = (0..14_000).map(|i| json!({"id": format!("x.{i}"), "hash": "00", "permissions": ["ui.future"]})).collect();
    let compact = crate::store::signed_grants_file(&folder.0, &serde_json::to_string(&many).unwrap());
    assert!(compact.len() < cap && serde_json::to_vec_pretty(&many).unwrap().len() > cap);
    std::fs::write(&grants, &compact).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&added_wasm), "grant": ["doc.read"]}));
    let written = std::fs::read(&grants).unwrap();
    assert!(written.len() <= cap, "{}", written.len());
    assert_eq!(entries().len(), many.len() + 1);
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": vectorcraft_format::base64_encode(&added_wasm)}));
    assert_eq!(inspected["needsApproval"], json!(false), "the compact file is read back");
    run(&mut s, "plugin.remove", json!({"id": added}));
    let full = crate::store::signed_grants_file(
        &folder.0,
        &json!([{"id": "x.full", "hash": "0".repeat(cap - 250), "permissions": ["ui.future"]}]).to_string(),
    );
    assert!(full.len() < cap);
    std::fs::write(&grants, &full).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&added_wasm), "grant": ["doc.read"]}));
    assert_eq!(std::fs::read(&grants).unwrap(), full, "not written past the cap");
    run(&mut s, "plugin.remove", json!({"id": added}));
}

/// Tests: the key store `store` on this thread until the guard is dropped.
struct ThreadKeys;

impl ThreadKeys {
    fn using(store: impl crate::store::grant_keys::GrantKeyStore + 'static) -> Self {
        crate::store::grant_keys::THREAD_STORE.set(Some(std::sync::Arc::new(store)));
        ThreadKeys
    }
}

impl Drop for ThreadKeys {
    fn drop(&mut self) {
        crate::store::grant_keys::THREAD_STORE.set(None);
    }
}

/// The error of [`UnreachableKeys`].
const UNREACHABLE_KEYS: &str = "the key store is locked";

/// A key store that is locked or can't be reached.
struct UnreachableKeys;

impl crate::store::grant_keys::GrantKeyStore for UnreachableKeys {
    fn key(&self) -> std::result::Result<Option<crate::store::grant_keys::GrantKey>, crate::store::grant_keys::KeyStoreError> {
        Err(crate::store::grant_keys::KeyStoreError(UNREACHABLE_KEYS.into()))
    }

    fn set_key(&self, _: &crate::store::grant_keys::GrantKey) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        Err(crate::store::grant_keys::KeyStoreError(UNREACHABLE_KEYS.into()))
    }

    fn generation(&self, _: &std::path::Path) -> std::result::Result<Option<u64>, crate::store::grant_keys::KeyStoreError> {
        Err(crate::store::grant_keys::KeyStoreError(UNREACHABLE_KEYS.into()))
    }

    fn set_generation(&self, _: &std::path::Path, _: u64) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        Err(crate::store::grant_keys::KeyStoreError(UNREACHABLE_KEYS.into()))
    }
}

/// The error of [`SharedKeys`] while `file_generations_fail` is set.
const GENERATION_NOT_KEPT: &str = "the key store can't keep it";

/// The error of [`SharedKeys`] while `generation_writes_fail` is set.
const GENERATION_WRITE_REFUSED: &str = "the key store refuses generation writes";

/// A memory key store the test keeps a handle on. It can refuse all generation writes or just the
/// one that keeps the grants file's generation.
struct SharedKeys {
    keys: std::sync::Arc<crate::store::grant_keys::MemoryGrantKeys>,
    file_generations_fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
    generation_writes_fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SharedKeys {
    fn new(keys: &std::sync::Arc<crate::store::grant_keys::MemoryGrantKeys>) -> Self {
        SharedKeys { keys: keys.clone(), file_generations_fail: std::sync::Arc::default(), generation_writes_fail: std::sync::Arc::default() }
    }
}

impl crate::store::grant_keys::GrantKeyStore for SharedKeys {
    fn key(&self) -> std::result::Result<Option<crate::store::grant_keys::GrantKey>, crate::store::grant_keys::KeyStoreError> {
        crate::store::grant_keys::GrantKeyStore::key(self.keys.as_ref())
    }

    fn set_key(&self, key: &crate::store::grant_keys::GrantKey) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        crate::store::grant_keys::GrantKeyStore::set_key(self.keys.as_ref(), key)
    }

    fn generation(&self, folder: &std::path::Path) -> std::result::Result<Option<u64>, crate::store::grant_keys::KeyStoreError> {
        crate::store::grant_keys::GrantKeyStore::generation(self.keys.as_ref(), folder)
    }

    fn set_generation(&self, folder: &std::path::Path, generation: u64) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        if self.generation_writes_fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::store::grant_keys::KeyStoreError(GENERATION_WRITE_REFUSED.into()));
        }
        if self.file_generations_fail.load(std::sync::atomic::Ordering::SeqCst)
            && std::fs::read(folder.join("grants.json")).ok().and_then(|bytes| generation_of(&bytes)) == Some(generation)
        {
            return Err(crate::store::grant_keys::KeyStoreError(GENERATION_NOT_KEPT.into()));
        }
        crate::store::grant_keys::GrantKeyStore::set_generation(self.keys.as_ref(), folder, generation)
    }
}

/// The generation the grants file `bytes` is at.
fn generation_of(bytes: &[u8]) -> Option<u64> {
    serde_json::from_slice::<Value>(bytes).ok()?["generation"].as_u64()
}

/// The generation `keys` keeps for the plug-in store `dir`.
fn kept_generation(keys: &crate::store::grant_keys::MemoryGrantKeys, dir: &std::path::Path) -> Option<u64> {
    crate::store::grant_keys::GrantKeyStore::generation(keys, &crate::store::plugin_store_key(dir)).unwrap()
}

/// Whether the stored plug-in `id` loads from the plug-in store `dir` at a new start, and whether
/// `plugin.inspect` of `data` (its module) then asks for approval.
fn starts_from(dir: &std::path::Path, id: &str, data: &str) -> (bool, bool) {
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    let mut next = session();
    next.attach_plugin_store(dir.to_path_buf());
    let asks = run(&mut next, "plugin.inspect", json!({"dataBase64": data}))["needsApproval"] == json!(true);
    (vectorcraft_plugins::registry::get(id).is_some(), asks)
}

/// The grants file as VectorCraft wrote it keeps its grants; once it is changed outside VectorCraft
/// it grants nothing, and its plug-ins ask again: a grant given more permissions, a grant added, the
/// MAC taken out or cut short, a MAC made with another key, the file cut short, and the file copied
/// into another plug-in folder.
#[test]
fn a_grants_file_changed_outside_vectorcraft_grants_nothing() {
    use crate::store::grant_keys::{GrantKey, MemoryGrantKeys};
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-signed");
    let copy = crate::tests_links::Folder::new("plugin-store-signed-copy");
    let id = "test.engine.permissions.signed";
    let added = "test.engine.permissions.signedadded";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let added_wasm = asking(added, r#"["doc.read"]"#, &json!({"objects": []}));
    let (data, added_data) = (vectorcraft_format::base64_encode(&wasm), vectorcraft_format::base64_encode(&added_wasm));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let added_file = folder.0.join(format!("{}.wasm", crate::store::file_stem(added)));
    std::fs::write(&added_file, &added_wasm).unwrap();
    let written = std::fs::read(&grants).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the file as written keeps its grant");

    let file: Value = serde_json::from_slice(&written).unwrap();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut file = file.clone();
        change(&mut file);
        serde_json::to_vec(&file).unwrap()
    };
    // At the generation kept for the folder, so that only the MAC tells the file apart.
    let generation = file["generation"].as_u64().unwrap();
    let other_key = {
        let keys = MemoryGrantKeys::with_key(GrantKey::from_bytes([7; 32]));
        crate::store::grant_keys::GrantKeyStore::set_generation(&keys, &crate::store::plugin_store_key(&folder.0), generation).unwrap();
        let _other = ThreadKeys::using(keys);
        crate::store::signed_grants_file(&folder.0, &file["grants"].to_string())
    };
    let tag = file["mac"].as_str().unwrap().to_string();
    let changed: [(&str, Vec<u8>); 6] = [
        ("a permission added", with(&|f| f["grants"][0]["permissions"] = json!(["doc.read", "doc.write"]))),
        (
            "a grant added",
            with(&|f| f["grants"].as_array_mut().unwrap().push(json!({"id": added, "hash": sha256_hex(&added_wasm), "permissions": ["doc.read"]}))),
        ),
        ("the MAC taken out", with(&|f| _ = f.as_object_mut().unwrap().remove("mac"))),
        ("the MAC cut short", with(&|f| f["mac"] = json!(tag[..32]))),
        ("a MAC made with another key", other_key),
        ("the file cut short", written[..written.len() - 2].to_vec()),
    ];
    for (what, bytes) in changed {
        std::fs::write(&grants, &bytes).unwrap();
        assert_eq!(starts_from(&folder.0, id, &data), (false, true), "{what}");
        assert_eq!(starts_from(&folder.0, added, &added_data), (false, true), "{what}");
        assert_eq!(std::fs::read(&grants).unwrap(), bytes, "{what}: the file is left as it is");
    }

    std::fs::write(&grants, &written).unwrap();
    std::fs::write(copy.0.join("copied.wasm"), &wasm).unwrap();
    std::fs::write(copy.0.join("grants.json"), &written).unwrap();
    crate::store::grant_keys::set_current_generation(&crate::store::plugin_store_key(&copy.0), generation).unwrap();
    assert_eq!(starts_from(&copy.0, id, &data), (false, true), "copied into another folder");
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the file left as written keeps its grant");
    std::fs::remove_file(&added_file).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A grants file in the form an older version wrote, a plain list, grants nothing. Approving a
/// plug-in again replaces it with a signed file that holds that grant alone; removing a plug-in takes
/// its entry out and leaves the rest unsigned.
#[test]
fn an_unsigned_grants_file_is_replaced_by_the_next_approval() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-unsigned");
    let id = "test.engine.permissions.unsigned";
    let other = "test.engine.permissions.unsignedother";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let other_wasm = asking(other, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let entry = |id: &str, wasm: &[u8]| json!({"id": id, "hash": sha256_hex(wasm), "permissions": ["doc.read"]});
    let unsigned = serde_json::to_vec(&json!([entry(id, &wasm), entry(other, &other_wasm)])).unwrap();
    std::fs::write(&grants, &unsigned).unwrap();
    std::fs::write(folder.0.join(format!("{}.wasm", crate::store::file_stem(id))), &wasm).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "an unsigned list grants nothing");
    assert_eq!(std::fs::read(&grants).unwrap(), unsigned, "and is left as it is");

    // `other` isn't installed, so the removal reports it as not found after removing its entry.
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.execute("plugin.remove", &json!({"id": other})).is_err());
    assert_eq!(crate::store::grant_entries(&std::fs::read(&grants).unwrap()), vec![entry(id, &wasm)], "the removal takes its entry out");
    assert!(std::fs::read(&grants).unwrap().starts_with(b"["), "and leaves the rest unsigned");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true));

    std::fs::write(&grants, &unsigned).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"], "replace": true}));
    assert_eq!(crate::store::grant_entries(&std::fs::read(&grants).unwrap()), vec![entry(id, &wasm)], "only the new grant is kept");
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the approval counts at the next start");
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists());
}

/// With no key in the key store, a signed grants file grants nothing; the next approval makes a key
/// and signs a file that holds that grant alone.
#[test]
fn a_grants_file_without_its_key_is_replaced_by_the_next_approval() {
    use crate::store::grant_keys::{GrantKey, GrantKeyStore, MemoryGrantKeys};
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-no-key");
    let id = "test.engine.permissions.nokey";
    let other = "test.engine.permissions.nokeyother";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let list = json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}, {"id": other, "hash": "0".repeat(64), "permissions": ["doc.read"]}]);
    let signed = {
        let _old = ThreadKeys::using(MemoryGrantKeys::with_key(GrantKey::from_bytes([3; 32])));
        crate::store::signed_grants_file(&folder.0, &list.to_string())
    };
    std::fs::write(&grants, &signed).unwrap();
    std::fs::write(folder.0.join(format!("{}.wasm", crate::store::file_stem(id))), &wasm).unwrap();
    let keys = std::sync::Arc::new(MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "no key, no grant");
    assert!(keys.key().unwrap().is_none(), "reading makes no key");
    assert_eq!(std::fs::read(&grants).unwrap(), signed, "the file is left as it is");

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"], "replace": true}));
    assert!(keys.key().unwrap().is_some(), "the approval makes a key");
    let ids: Vec<Value> = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).iter().map(|e| e["id"].clone()).collect();
    assert_eq!(ids, vec![json!(id)], "only the new grant is kept");
    assert_eq!(starts_from(&folder.0, id, &data), (true, false));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// When the key store can't be reached, no grants file grants anything and none is written: an
/// approval holds for the session only, the stored module isn't replaced, and a grant the file may
/// hold can't be removed.
#[test]
fn an_unreachable_key_store_keeps_approvals_in_the_session() {
    let folder = crate::tests_links::Folder::new("plugin-store-unreachable-keys");
    let id = "test.engine.permissions.unreachable";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let written = std::fs::read(&grants).unwrap();
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());

    let locked = ThreadKeys::using(UnreachableKeys);
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the stored grant can't be checked");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let changed = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "error": null}));
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&changed), "grant": ["doc.read"], "replace": true}));
    assert_eq!(
        vectorcraft_plugins::registry::get(id).map(|p| p.hash().to_string()),
        Some(vectorcraft_plugins::permissions::sha256_hex(&changed)),
        "it runs in this session"
    );
    assert_eq!(std::fs::read(&grants).unwrap(), written, "the grants file is left as it is");
    assert_eq!(std::fs::read(&module).unwrap(), wasm, "the store keeps the module its grant covers");
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "{refused}");
    assert!(refused.contains(UNREACHABLE_KEYS) && refused.contains(crate::store::START_KEY_STORE), "it says why: {refused}");
    assert_eq!(std::fs::read(&grants).unwrap(), written);

    drop(locked);
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the grant counts once the key store can be reached");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists());
}

/// While the key store can't be reached, removing a plug-in fails and leaves it installed when no
/// earlier signed copy of the grants file can be kept from granting it again: with the grants file
/// gone, and with a grants file that doesn't name the plug-in. Once the key store can be reached, the
/// removal raises the generation, and the copy put back grants nothing.
#[test]
fn a_removal_the_key_store_cannot_make_last_fails() {
    let folder = crate::tests_links::Folder::new("plugin-store-unreachable-remove");
    let id = "test.engine.permissions.unreachableremove";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let written = std::fs::read(&grants).unwrap();
    std::fs::remove_file(&grants).unwrap();

    let locked = ThreadKeys::using(UnreachableKeys);
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "with the grants file gone: {refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some() && module.exists(), "the plug-in stays installed");
    drop(locked);
    run(&mut s, "plugin.remove", json!({"id": id}));
    std::fs::write(&grants, &written).unwrap();
    std::fs::write(&module, &wasm).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the copy put back grants nothing");
    std::fs::remove_file(&grants).unwrap();
    std::fs::remove_file(&module).unwrap();

    let other = "test.engine.permissions.unreachableremoveother";
    let plain = vectorcraft_format::base64_encode(&asking(id, "[]", &json!({"objects": []})));
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    run(&mut s, "plugin.install", json!({"dataBase64": plain}));
    let names: Vec<Value> = crate::store::grant_entries(&std::fs::read(&grants).unwrap()).iter().map(|e| e["id"].clone()).collect();
    assert_eq!(names, vec![json!(other)], "the grants file doesn't name the plug-in");
    let locked = ThreadKeys::using(UnreachableKeys);
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains(crate::store::GRANT_NOT_REMOVED), "with a grants file that can't be checked: {refused}");
    assert!(refused.contains(UNREACHABLE_KEYS) && refused.contains(crate::store::START_KEY_STORE), "it says why: {refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some() && module.exists(), "the plug-in stays installed");
    drop(locked);
    run(&mut s, "plugin.remove", json!({"id": id}));
    run(&mut s, "plugin.remove", json!({"id": other}));
}

/// Where the key store can't be reached (a server without one), removing a plug-in that lists no
/// permissions fails while no grants file was ever written, installed or only stored, and the error
/// says why and what to do. The removal goes through once the key store can be reached.
#[test]
fn a_removal_without_a_key_store_says_why_it_fails() {
    let folder = crate::tests_links::Folder::new("plugin-store-no-key-store-remove");
    let id = "test.engine.permissions.nokeystoreremove";
    let data = vectorcraft_format::base64_encode(&asking(id, "null", &json!({"objects": []})));
    let expected = format!("{}: {UNREACHABLE_KEYS}. {}", crate::store::GRANT_NOT_REMOVED, crate::store::START_KEY_STORE);
    let unreachable = ThreadKeys::using(UnreachableKeys);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data}));
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    assert!(module.is_file() && !folder.0.join("grants.json").exists(), "the module is stored without a grants file");

    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert_eq!(refused, expected);
    assert!(vectorcraft_plugins::registry::get(id).is_some() && module.is_file(), "the plug-in stays installed");

    vectorcraft_plugins::registry::remove(id);
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert_eq!(refused, expected, "the same for a stored module that isn't installed");
    assert!(module.is_file());

    drop(unreachable);
    assert_eq!(s.execute("plugin.remove", &json!({"id": id})).ok(), Some(json!({"removed": id})));
    assert!(!module.exists());
}

/// A removal also says why it fails when the key store can be read and can't keep the generation of
/// the grants file that still holds another plug-in's grant.
#[test]
fn a_removal_whose_generation_is_not_kept_says_why_it_fails() {
    let folder = crate::tests_links::Folder::new("plugin-store-remove-not-kept");
    let keys = SharedKeys::new(&std::sync::Arc::default());
    let fails = keys.file_generations_fail.clone();
    let _keys = ThreadKeys::using(keys);
    let ids = ["test.engine.permissions.removenotkept", "test.engine.permissions.removenotkeptother"];
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    for id in ids {
        let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    }
    fails.store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = s.execute("plugin.remove", &json!({"id": ids[0]})).unwrap_err().to_string();
    fails.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refused, format!("{}: {GENERATION_NOT_KEPT}. {}", crate::store::GRANT_NOT_REMOVED, crate::store::START_KEY_STORE));
    assert!(vectorcraft_plugins::registry::get(ids[0]).is_some(), "the plug-in stays installed");
    for id in ids {
        run(&mut s, "plugin.remove", json!({"id": id}));
    }
}

/// Removing a plug-in leaves the grants file and module intact when the key store refuses to raise the generation.
#[test]
fn a_removal_whose_generation_cannot_be_raised_says_why_it_fails() {
    let folder = crate::tests_links::Folder::new("plugin-store-remove-cannot-raise");
    let id = "test.engine.permissions.removecannotraise";
    let keys = SharedKeys::new(&std::sync::Arc::default());
    let fails = keys.generation_writes_fail.clone();
    let _keys = ThreadKeys::using(keys);
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let module = std::path::PathBuf::from(s.stored_plugin_file(id).unwrap());
    let grants = folder.0.join("grants.json");
    let written = std::fs::read(&grants).unwrap();

    fails.store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert_eq!(refused, format!("{}: {GENERATION_WRITE_REFUSED}. {}", crate::store::GRANT_NOT_REMOVED, crate::store::START_KEY_STORE));
    assert_eq!(std::fs::read(&grants).unwrap(), written);
    assert_eq!(std::fs::read(&module).unwrap(), wasm);
    assert!(vectorcraft_plugins::registry::get(id).is_some());

    fails.store(false, std::sync::atomic::Ordering::SeqCst);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A stored plug-in that didn't load, because the grants file of an older version doesn't count, and
/// that keeps no settings or cache, is removed with its module and its entry, and the removal
/// reports it removed. A removal whose stored module can't be deleted fails and keeps its settings.
/// Removing an invalid id leaves the kept generation as it is.
#[test]
fn removing_a_stored_plugin_that_did_not_load_reports_it_removed() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let folder = crate::tests_links::Folder::new("plugin-store-unloaded-remove");
    let id = "test.engine.permissions.unloadedremove";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let module = folder.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    std::fs::write(&grants, serde_json::to_vec(&json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}])).unwrap()).unwrap();
    std::fs::write(&module, &wasm).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the unsigned list grants nothing");

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert_eq!(s.execute("plugin.remove", &json!({"id": id})).ok(), Some(json!({"removed": id})));
    assert!(!module.exists(), "the module is removed");
    assert!(!grants.exists(), "and its entry");
    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err(), "a second removal finds nothing");

    // A stored module that can't be deleted (here a folder in its place), of a plug-in that keeps
    // settings, fails the removal, and the settings stay for the next try.
    std::fs::create_dir_all(module.join("held")).unwrap();
    let data_dir = crate::store::plugin_data_dir(&folder.0, id);
    std::fs::create_dir_all(&data_dir).unwrap();
    let setting = data_dir.join("settings.json");
    std::fs::write(&setting, b"{}").unwrap();
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains("can't delete"), "{refused}");
    assert!(module.exists());
    assert_eq!(std::fs::read(&setting).ok().as_deref(), Some(&b"{}"[..]), "the settings are moved back");
    std::fs::remove_dir_all(&module).unwrap();
    assert_eq!(s.execute("plugin.remove", &json!({"id": id})).ok(), Some(json!({"removed": id})), "a second removal deletes them");
    assert!(!data_dir.exists());

    // An invalid id names no grant: its removal doesn't raise the generation.
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::with_key(crate::store::grant_keys::GrantKey::from_bytes([3; 32])));
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    for invalid in ["", "not an id"] {
        assert!(s.execute("plugin.remove", &json!({"id": invalid})).is_err(), "{invalid:?} isn't found");
        assert_eq!(kept_generation(&keys, &folder.0), None, "{invalid:?}: the generation is left as it is");
    }
    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err());
    assert_eq!(kept_generation(&keys, &folder.0), Some(2), "a valid id's removal still retires signed copies");
}

/// Removing an installed plug-in whose stored module can't be deleted fails, and the plug-in stays
/// installed with its settings and its stored grant; a second removal, once the module can be
/// deleted, removes it.
#[test]
fn removing_an_installed_plugin_whose_module_cant_be_deleted_keeps_it_installed() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::with_key(crate::store::grant_keys::GrantKey::from_bytes([5; 32])));
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let folder = crate::tests_links::Folder::new("plugin-store-installed-remove-held");
    let id = "test.engine.permissions.installedremoveheld";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let module = folder.0.join(format!("{}.wasm", crate::store::file_stem(id)));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert!(module.is_file(), "the module is stored");
    assert!(s.holds_plugin_grant(id), "and its grant");
    let stored_grant = s.stored_plugin_grant(id);
    assert!(stored_grant.is_some(), "in the signed grants file");
    let data_dir = crate::store::plugin_data_dir(&folder.0, id);
    std::fs::create_dir_all(&data_dir).unwrap();
    let setting = data_dir.join("settings.json");
    std::fs::write(&setting, b"{}").unwrap();

    // A folder in the module's place can't be deleted as a file.
    std::fs::remove_file(&module).unwrap();
    std::fs::create_dir_all(module.join("held")).unwrap();
    let refused = s.execute("plugin.remove", &json!({"id": id})).unwrap_err().to_string();
    assert!(refused.contains("can't delete"), "{refused}");
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "the plug-in stays installed");
    assert!(module.exists());
    assert!(s.stored_plugin_grant(id) == stored_grant, "the stored grant is kept for the next launch");
    assert_eq!(std::fs::read(&setting).ok().as_deref(), Some(&b"{}"[..]), "the settings are moved back");

    std::fs::remove_dir_all(&module).unwrap();
    assert_eq!(s.execute("plugin.remove", &json!({"id": id})).ok(), Some(json!({"removed": id})), "a second removal removes it");
    assert!(vectorcraft_plugins::registry::get(id).is_none() && !module.exists() && !data_dir.exists());
    assert!(!s.holds_plugin_grant(id), "and its grant");
}

/// A MAC is made over the generation, the grants and the folder, and only the whole MAC of the same
/// key, generation, grants and folder verifies. A key's bytes are never printed.
#[test]
fn a_grants_mac_verifies_only_for_its_key_grants_and_folder() {
    use crate::store::grant_keys::{GrantKey, sign, verify};
    let (key, other) = (GrantKey::from_bytes([1; 32]), GrantKey::from_bytes([2; 32]));
    let folder = std::path::Path::new("/plug-ins");
    let tag = sign(&key, folder, 4, b"[]").unwrap();
    assert_eq!(tag.len(), 64);
    assert!(verify(&key, folder, 4, b"[]", &tag));
    assert!(!verify(&other, folder, 4, b"[]", &tag), "another key");
    assert!(!verify(&key, std::path::Path::new("/other"), 4, b"[]", &tag), "another folder");
    assert!(!verify(&key, folder, 3, b"[]", &tag), "another generation");
    assert!(!verify(&key, folder, 4, b"[ ]", &tag), "other grants");
    assert!(!verify(&key, folder, 4, b"[]", &tag[..62]), "a MAC cut short");
    assert!(!verify(&key, folder, 4, b"[]", &tag.to_uppercase()), "upper case");
    assert!(!verify(&key, folder, 4, b"[]", ""));
    assert_eq!(format!("{key:?}"), "GrantKey(..)");
}

/// A key store where another process keeps its key between this one's read and its write, and
/// that write does not replace it.
struct KeptFirstElsewhere {
    reads: std::sync::Mutex<u32>,
}

impl crate::store::grant_keys::GrantKeyStore for KeptFirstElsewhere {
    fn key(&self) -> std::result::Result<Option<crate::store::grant_keys::GrantKey>, crate::store::grant_keys::KeyStoreError> {
        let mut reads = self.reads.lock().unwrap();
        *reads += 1;
        // signing_key and create_key each read once before the write.
        Ok((*reads > 2).then(|| crate::store::grant_keys::GrantKey::from_bytes([7; 32])))
    }

    fn set_key(&self, _: &crate::store::grant_keys::GrantKey) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        Ok(())
    }

    fn generation(&self, _: &std::path::Path) -> std::result::Result<Option<u64>, crate::store::grant_keys::KeyStoreError> {
        Ok(None)
    }

    fn set_generation(&self, _: &std::path::Path, _: u64) -> std::result::Result<(), crate::store::grant_keys::KeyStoreError> {
        Ok(())
    }
}

#[test]
fn a_new_grants_key_is_the_one_the_key_store_kept() {
    use crate::store::grant_keys::{GrantKey, sign, verify};
    let _keys = ThreadKeys::using(KeptFirstElsewhere { reads: std::sync::Mutex::new(0) });
    let key = crate::store::grant_keys::signing_key().unwrap();
    assert_eq!(key, GrantKey::from_bytes([7; 32]), "the key kept first signs");
    let folder = std::path::Path::new("/plug-ins");
    assert!(verify(&GrantKey::from_bytes([7; 32]), folder, 1, b"[]", &sign(&key, folder, 1, b"[]").unwrap()));
}

/// An earlier copy of the grants file put back over the current one grants nothing: after one
/// plug-in's grant is revoked while another's stays, and after the last grant is revoked and the
/// file removed.
#[test]
fn an_earlier_grants_file_put_back_grants_nothing() {
    let folder = crate::tests_links::Folder::new("plugin-store-earlier-copy");
    let id = "test.engine.permissions.earlier";
    let other = "test.engine.permissions.earlierother";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let other_wasm = asking(other, r#"["doc.read"]"#, &json!({"objects": []}));
    let (data, other_data) = (vectorcraft_format::base64_encode(&wasm), vectorcraft_format::base64_encode(&other_wasm));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    run(&mut s, "plugin.install", json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    let both = std::fs::read(&grants).unwrap();
    run(&mut s, "plugin.remove", json!({"id": other}));
    let one = std::fs::read(&grants).unwrap();

    std::fs::write(&grants, &both).unwrap();
    assert_eq!(starts_from(&folder.0, other, &other_data), (false, true), "the revoked grant doesn't come back");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the earlier copy grants nothing");
    std::fs::write(&grants, &one).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the current file keeps its grant");

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists());
    std::fs::write(&grants, &one).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the last revoked grant doesn't come back");

    // A grant revoked from a file edited outside VectorCraft doesn't come back with a signed copy
    // made before the edit either.
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let signed = std::fs::read(&grants).unwrap();
    let mut edited: Value = serde_json::from_slice(&signed).unwrap();
    edited["mac"] = json!("0".repeat(64));
    std::fs::write(&grants, serde_json::to_vec(&edited).unwrap()).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists());
    std::fs::write(&grants, &signed).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the grant revoked from the edited file doesn't come back");
}

/// A grant revoked while the grants file is gone, or while another file that grants nothing (one
/// without a MAC, or one that doesn't hold a list) is in its place, doesn't come back with the last
/// signed file put back: the revoke raises the generation. A revoke that a signed file without an
/// entry for the plug-in already covers, or one while the key store holds no key, leaves the
/// generation as it is.
#[test]
fn a_grant_revoked_without_a_signed_file_doesnt_come_back_with_one() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let folder = crate::tests_links::Folder::new("plugin-store-revoke-without-file");
    let id = "test.engine.permissions.revokedgone";
    let other = "test.engine.permissions.revokedgoneother";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant(other, None), "nothing to revoke in an empty folder");
    assert_eq!(kept(&folder.0), None, "without a key nothing is signed, so no generation is kept");
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let signed = std::fs::read(&grants).unwrap();
    assert_eq!(kept(&folder.0), Some(3));
    assert!(s.store_grant(other, None));
    assert_eq!(kept(&folder.0), Some(3), "the signed file names no grant for it, so nothing is raised");
    assert_eq!(starts_from(&folder.0, id, &data), (true, false));

    // The file is gone when the grant is revoked.
    std::fs::remove_file(&grants).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant(id, None));
    assert_eq!(kept(&folder.0), Some(5));
    std::fs::write(&grants, &signed).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the grant revoked while the file was gone doesn't come back");

    // A file without a MAC that names no grant for it is in place.
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let signed = std::fs::read(&grants).unwrap();
    std::fs::write(&grants, b"[]").unwrap();
    assert!(s.store_grant(id, None));
    assert_eq!(std::fs::read(&grants).unwrap(), b"[]", "the unsigned file is left as it is");
    std::fs::write(&grants, &signed).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the grant revoked over an unsigned file doesn't come back");

    // A file that doesn't hold a list is in place: it is left as it is, and the revoke holds once it
    // raises the generation.
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let signed = std::fs::read(&grants).unwrap();
    std::fs::write(&grants, br#""not a list""#).unwrap();
    assert!(s.store_grant(id, None));
    assert_eq!(std::fs::read(&grants).unwrap(), br#""not a list""#, "the file is left as it is");
    std::fs::write(&grants, &signed).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the grant revoked over a file without a list doesn't come back");
}

/// Every signed write of the grants file raises the generation by two and is at the generation after
/// that, which the key store then keeps, and the file stays signed; removing the last grant raises
/// the generation too.
#[test]
fn a_signed_grants_write_raises_the_generation_and_stays_signed() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let folder = crate::tests_links::Folder::new("plugin-store-generation");
    let id = "test.engine.permissions.generation";
    let other = "test.engine.permissions.generationother";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert_eq!((generation_of(&std::fs::read(&grants).unwrap()), kept(&folder.0)), (Some(3), Some(3)));
    assert_eq!(starts_from(&folder.0, id, &data), (true, false));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    assert_eq!((generation_of(&std::fs::read(&grants).unwrap()), kept(&folder.0)), (Some(6), Some(6)));
    run(&mut s, "plugin.remove", json!({"id": other}));
    assert_eq!((generation_of(&std::fs::read(&grants).unwrap()), kept(&folder.0)), (Some(9), Some(9)));
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the file stays signed");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(!grants.exists());
    assert_eq!(kept(&folder.0), Some(11), "removing the file raises the generation");
}

/// Each plug-in folder has a generation of its own.
#[test]
fn two_plugin_folders_keep_their_own_generations() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let first = crate::tests_links::Folder::new("plugin-store-generation-a");
    let second = crate::tests_links::Folder::new("plugin-store-generation-b");
    let ids = ["test.engine.permissions.foldera", "test.engine.permissions.folderaother", "test.engine.permissions.folderb"];
    let data: Vec<String> = ids.iter().map(|id| vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})))).collect();
    let mut a = session();
    a.attach_plugin_store(first.0.clone());
    run(&mut a, "plugin.install", json!({"dataBase64": data[0], "grant": ["doc.read"]}));
    run(&mut a, "plugin.install", json!({"dataBase64": data[1], "grant": ["doc.read"]}));
    let mut b = session();
    b.attach_plugin_store(second.0.clone());
    run(&mut b, "plugin.install", json!({"dataBase64": data[2], "grant": ["doc.read"]}));
    assert_eq!((kept(&first.0), kept(&second.0)), (Some(6), Some(3)));
    assert_eq!(starts_from(&first.0, ids[0], &data[0]), (true, false));
    assert_eq!(starts_from(&second.0, ids[2], &data[2]), (true, false));
    let (mut a, mut b) = (session(), session());
    a.attach_plugin_store(first.0.clone());
    b.attach_plugin_store(second.0.clone());
    run(&mut a, "plugin.remove", json!({"id": ids[0]}));
    run(&mut a, "plugin.remove", json!({"id": ids[1]}));
    run(&mut b, "plugin.remove", json!({"id": ids[2]}));
}

/// A key store that holds a key and no generation for the folder, as one does the first time this
/// version runs, reads generation 0: a file signed at 0 keeps its grants, and the next write is at 3.
#[test]
fn a_key_without_a_generation_reads_generation_zero() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::with_key(crate::store::grant_keys::GrantKey::from_bytes([5; 32])));
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let folder = crate::tests_links::Folder::new("plugin-store-generation-zero");
    let id = "test.engine.permissions.generationzero";
    let other = "test.engine.permissions.generationzeroother";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    assert_eq!(crate::store::grant_keys::current_generation(&crate::store::plugin_store_key(&folder.0)), Ok(0));
    let file = crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}]).to_string());
    assert_eq!(generation_of(&file), Some(0));
    std::fs::write(&grants, &file).unwrap();
    std::fs::write(folder.0.join(format!("{}.wasm", crate::store::file_stem(id))), &wasm).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the file at generation 0 keeps its grant");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    run(&mut s, "plugin.install", json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    assert_eq!(generation_of(&std::fs::read(&grants).unwrap()), Some(3));
    assert_eq!(starts_from(&folder.0, id, &data), (true, false));
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.remove", json!({"id": other}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A grant revoked while the file signed at generation 0 is gone doesn't come back with that file
/// put back: with a key kept, the revoke raises the generation from 0.
#[test]
fn a_grant_revoked_while_a_generation_zero_file_is_gone_doesnt_come_back() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::with_key(crate::store::grant_keys::GrantKey::from_bytes([6; 32])));
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let folder = crate::tests_links::Folder::new("plugin-store-generation-zero-revoke");
    let id = "test.engine.permissions.generationzerorevoke";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let grants = folder.0.join("grants.json");
    let file = crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}]).to_string());
    assert_eq!(generation_of(&file), Some(0));
    std::fs::write(folder.0.join(format!("{}.wasm", crate::store::file_stem(id))), &wasm).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant(id, None));
    assert_eq!(kept_generation(&keys, &folder.0), Some(2));
    std::fs::write(&grants, &file).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the file at generation 0 grants nothing");
}

/// When the key store can't keep the generation of a write, the file written is one generation ahead
/// of the kept one and grants nothing, so its plug-ins ask again; so does the earlier file, since
/// the generation was raised past it before the write, and a file behind the kept generation.
#[test]
fn a_grants_file_whose_generation_was_not_kept_grants_nothing() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let shared = SharedKeys::new(&keys);
    let fail = shared.file_generations_fail.clone();
    let _keys = ThreadKeys::using(shared);
    let folder = crate::tests_links::Folder::new("plugin-store-generation-unkept");
    let store = crate::store::plugin_store_key(&folder.0);
    let id = "test.engine.permissions.generationunkept";
    let other = "test.engine.permissions.generationunkeptother";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let written = std::fs::read(&grants).unwrap();

    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    _ = s.execute("plugin.install", &json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let ahead = std::fs::read(&grants).unwrap();
    let kept = crate::store::grant_keys::GrantKeyStore::generation(keys.as_ref(), &store).unwrap();
    assert_eq!((generation_of(&ahead), kept), (Some(6), Some(5)), "the file is one generation ahead");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "and grants nothing");
    assert_eq!(starts_from(&folder.0, other, &other_data), (false, true));

    std::fs::write(&grants, &written).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the earlier file grants nothing");
    crate::store::grant_keys::GrantKeyStore::set_generation(keys.as_ref(), &store, 3).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (true, false), "the file at the kept generation keeps its grant");
    crate::store::grant_keys::GrantKeyStore::set_generation(keys.as_ref(), &store, 4).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "a file one generation behind grants nothing");
}

/// A revoke over a signed file whose generation wasn't kept raises the generation past the file's,
/// so the file left in place still grants nothing.
#[test]
fn a_revoke_over_a_file_ahead_of_its_generation_leaves_it_granting_nothing() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let shared = SharedKeys::new(&keys);
    let fail = shared.file_generations_fail.clone();
    let _keys = ThreadKeys::using(shared);
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let folder = crate::tests_links::Folder::new("plugin-store-revoke-ahead");
    let id = "test.engine.permissions.revokeahead";
    let other = "test.engine.permissions.revokeaheadother";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    _ = s.execute("plugin.install", &json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let ahead = std::fs::read(&grants).unwrap();
    assert_eq!((generation_of(&ahead), kept(&folder.0)), (Some(6), Some(5)));

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant("test.engine.permissions.revokeaheadnone", None));
    assert_eq!(std::fs::read(&grants).unwrap(), ahead, "the file is left as it is");
    assert_eq!(kept(&folder.0), Some(7), "the generation is past the file's");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the file still grants nothing");
    assert_eq!(starts_from(&folder.0, other, &other_data), (false, true));
}

/// A signed write raises the generation before it writes the file, so a signed write whose generation
/// wasn't kept also leaves the earlier file granting nothing; a revoke over that earlier file put back
/// is then not at the generation of the unkept write, and a copy of that write put back after the
/// revoke grants nothing.
#[test]
fn a_revoke_after_a_write_whose_generation_wasnt_kept_keeps_that_write_granting_nothing() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let shared = SharedKeys::new(&keys);
    let fail = shared.file_generations_fail.clone();
    let _keys = ThreadKeys::using(shared);
    let folder = crate::tests_links::Folder::new("plugin-store-revoke-after-unkept");
    let ids = ["test.engine.permissions.afterunkept", "test.engine.permissions.afterunkeptother", "test.engine.permissions.afterunkeptthird"];
    let data: Vec<String> = ids.iter().map(|id| vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})))).collect();
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data[0], "grant": ["doc.read"]}));
    run(&mut s, "plugin.install", json!({"dataBase64": data[1], "grant": ["doc.read"]}));
    let earlier = std::fs::read(&grants).unwrap();
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    _ = s.execute("plugin.install", &json!({"dataBase64": data[2], "grant": ["doc.read"]}));
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let unkept = std::fs::read(&grants).unwrap();

    std::fs::write(&grants, &earlier).unwrap();
    assert_eq!(starts_from(&folder.0, ids[0], &data[0]), (false, true), "the earlier file grants nothing");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant(ids[1], None));
    std::fs::write(&grants, &unkept).unwrap();
    assert_eq!(starts_from(&folder.0, ids[1], &data[1]), (false, true), "the revoked grant doesn't come back");
    assert_eq!(starts_from(&folder.0, ids[2], &data[2]), (false, true), "the unkept write grants nothing");
    std::fs::remove_file(&grants).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    for id in ids {
        _ = s.execute("plugin.remove", &json!({"id": id}));
    }
}

/// A grant whose signed file fits the 1 MiB limit at the generation it is written at is kept, also
/// when the file would not fit with a longer generation number.
#[test]
fn a_grants_file_that_fits_at_its_generation_is_written() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let folder = crate::tests_links::Folder::new("plugin-store-grants-fit");
    let id = "test.engine.permissions.grantsfit";
    let grant = doc_read_grant(id, &sha256_hex(b"module"));
    let grants = folder.0.join("grants.json");
    // The file as it is written: compact, since pretty-printed it is larger than the limit.
    let size = |pad: &str| serde_json::to_vec(&json!({"version": 1, "generation": 3, "grants": [grant, pad], "mac": "0".repeat(64)})).unwrap().len();
    let pad = "a".repeat((1 << 20) - size(""));
    assert_eq!(size(&pad), 1 << 20);
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    std::fs::write(&grants, crate::store::signed_grants_file(&folder.0, &json!([pad]).to_string())).unwrap();
    assert!(s.store_grant(id, Some(grant)), "the grant is kept");
    let written = std::fs::read(&grants).unwrap();
    assert_eq!((written.len(), generation_of(&written)), (1 << 20, Some(3)));
    assert_eq!(kept_generation(&keys, &folder.0), Some(3));
}

/// A grants file edited to carry the largest generations doesn't stop a revoke and doesn't move the
/// generation the key store keeps near the limit, so later grants are still kept: the generation
/// comes from the key store alone.
#[test]
fn a_grants_file_at_the_largest_generations_doesnt_stop_a_revoke() {
    use vectorcraft_plugins::permissions::sha256_hex;
    for carried in [u64::MAX, u64::MAX - 1] {
        let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
        let _keys = ThreadKeys::using(SharedKeys::new(&keys));
        let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
        let folder = crate::tests_links::Folder::new(&format!("plugin-store-largest-generation-{}", u64::MAX - carried));
        let id = "test.engine.permissions.largestgeneration";
        let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
        let data = vectorcraft_format::base64_encode(&wasm);
        let grants = folder.0.join("grants.json");
        let edited = |entries: Value| json!({"version": 1, "generation": carried, "grants": entries, "mac": "0".repeat(64)}).to_string();
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
        assert_eq!(kept(&folder.0), Some(3));

        // The edited file names the grant, which the revoke takes out.
        std::fs::write(&grants, edited(json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}]))).unwrap();
        run(&mut s, "plugin.remove", json!({"id": id}));
        assert!(!grants.exists(), "generation {carried}: the entry is taken out");
        assert_eq!(kept(&folder.0), Some(5), "generation {carried}: the kept generation is raised from its own value");

        // The edited file names no grant for it.
        std::fs::write(&grants, edited(json!([]))).unwrap();
        assert!(s.store_grant(id, None), "generation {carried}: the revoke is recorded");
        assert_eq!(kept(&folder.0), Some(7), "generation {carried}: the kept generation is raised from its own value");

        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
        assert_eq!((generation_of(&std::fs::read(&grants).unwrap()), kept(&folder.0)), (Some(10), Some(10)), "generation {carried}");
        assert_eq!(starts_from(&folder.0, id, &data), (true, false), "generation {carried}: a later grant is kept");
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        run(&mut s, "plugin.remove", json!({"id": id}));
    }
}

/// A signed write whose generation wasn't kept leaves a file one generation past the kept one. A
/// revoke raises the generation past that file too, so a copy of it put back grants nothing: a revoke
/// from a file without a MAC, one while the file is gone, one over a file that doesn't hold a list,
/// and one that removes the last grant of a signed file.
#[test]
fn a_write_whose_generation_wasnt_kept_grants_nothing_after_a_revoke() {
    use vectorcraft_plugins::permissions::sha256_hex;
    for path in ["unsigned", "gone", "not-a-list", "signed"] {
        let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
        let shared = SharedKeys::new(&keys);
        let fail = shared.file_generations_fail.clone();
        let _keys = ThreadKeys::using(shared);
        let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
        let folder = crate::tests_links::Folder::new(&format!("plugin-store-unkept-copy-{path}"));
        let id = "test.engine.permissions.unkeptcopy";
        let other = "test.engine.permissions.unkeptcopyother";
        let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
        let other_wasm = asking(other, r#"["doc.read"]"#, &json!({"objects": []}));
        let (data, other_data) = (vectorcraft_format::base64_encode(&wasm), vectorcraft_format::base64_encode(&other_wasm));
        let grants = folder.0.join("grants.json");
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        _ = s.execute("plugin.install", &json!({"dataBase64": other_data, "grant": ["doc.read"]}));
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        let unkept = std::fs::read(&grants).unwrap();
        let before = kept(&folder.0).unwrap();
        assert_eq!(generation_of(&unkept), Some(before + 1), "{path}: the file is one generation past the kept one");

        let other_grant = json!([{"id": other, "hash": sha256_hex(&other_wasm), "permissions": ["doc.read"]}]).to_string();
        match path {
            "unsigned" => std::fs::write(&grants, &other_grant).unwrap(),
            "gone" => std::fs::remove_file(&grants).unwrap(),
            "not-a-list" => std::fs::write(&grants, br#""not a list""#).unwrap(),
            _ => std::fs::write(&grants, crate::store::signed_grants_file(&folder.0, &other_grant)).unwrap(),
        }
        assert!(s.store_grant(other, None), "{path}");
        std::fs::write(&grants, &unkept).unwrap();
        assert_eq!(starts_from(&folder.0, other, &other_data), (false, true), "{path}: the revoked grant doesn't come back");
        assert_eq!(starts_from(&folder.0, id, &data), (false, true), "{path}: the copy grants nothing");
        assert_eq!(kept(&folder.0), Some(before + 2), "{path}: the generation is past the file whose generation wasn't kept");
        std::fs::remove_file(&grants).unwrap();
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        _ = s.execute("plugin.remove", &json!({"id": id}));
        _ = s.execute("plugin.remove", &json!({"id": other}));
    }
}

/// A signed write that fails after raising the generation leaves the generation raised: the file
/// left in place, signed at the generation before the raise, grants nothing and its plug-ins ask
/// again, and so does a copy of it put back after a later write.
#[test]
fn a_grants_write_that_fails_leaves_the_generation_raised() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let folder = crate::tests_links::Folder::new("plugin-store-write-fails");
    let id = "test.engine.permissions.writefails";
    let other = "test.engine.permissions.writefailsother";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let other_data = vectorcraft_format::base64_encode(&asking(other, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let earlier = std::fs::read(&grants).unwrap();
    assert_eq!((generation_of(&earlier), kept(&folder.0)), (Some(3), Some(3)));

    crate::store::GRANTS_WRITE_FAILS.set(true);
    let grant = vectorcraft_plugins::permissions::Grant {
        id: other.into(),
        hash: vectorcraft_plugins::permissions::sha256_hex(b"module"),
        permissions: vec![vectorcraft_plugins::permissions::Permission::DocRead],
    };
    let written = s.store_grant(other, Some(grant));
    crate::store::GRANTS_WRITE_FAILS.set(false);
    assert!(!written, "the write reports a failure");
    assert_eq!(std::fs::read(&grants).unwrap(), earlier, "the file is left as it was");
    assert_eq!(kept(&folder.0), Some(5), "the generation stays raised");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the file left in place grants nothing");

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": other_data, "grant": ["doc.read"]}));
    assert_eq!((generation_of(&std::fs::read(&grants).unwrap()), kept(&folder.0)), (Some(8), Some(8)), "the next write is past the raise");
    assert_eq!(starts_from(&folder.0, other, &other_data), (true, false), "the next write keeps its grant");
    std::fs::write(&grants, &earlier).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the copy from before the raise grants nothing");
    std::fs::remove_file(&grants).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    _ = s.execute("plugin.remove", &json!({"id": id}));
    _ = s.execute("plugin.remove", &json!({"id": other}));
}

/// A revoke whose signed grants file can't be removed leaves the generation raised: the grant left in
/// the file doesn't come back, and a later removal takes the file away.
#[test]
fn a_revoke_whose_grants_file_cant_be_removed_doesnt_bring_the_grant_back() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let kept = |dir: &std::path::Path| kept_generation(&keys, dir);
    let folder = crate::tests_links::Folder::new("plugin-store-remove-fails");
    let id = "test.engine.permissions.removefails";
    let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, &json!({"objects": []})));
    let grants = folder.0.join("grants.json");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    let recorded = std::fs::read(&grants).unwrap();

    crate::store::GRANTS_DELETE_FAILS.set(true);
    let revoked = s.store_grant(id, None);
    crate::store::GRANTS_DELETE_FAILS.set(false);
    assert!(!revoked, "the removal reports a failure");
    assert_eq!(std::fs::read(&grants).unwrap(), recorded, "the file is left as it was");
    assert_eq!(kept(&folder.0), Some(5), "the generation stays raised");
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the revoked grant doesn't come back");

    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    assert!(s.store_grant(id, None), "a later removal is recorded");
    assert!(!grants.exists(), "and takes the file away");
    std::fs::write(&grants, &recorded).unwrap();
    assert_eq!(starts_from(&folder.0, id, &data), (false, true), "the copy put back grants nothing");
    std::fs::remove_file(&grants).unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    _ = s.execute("plugin.remove", &json!({"id": id}));
}

/// The key store's generation for a folder only goes up: a lower one is refused and the kept one
/// stays, while the same one and a higher one are kept.
#[test]
fn the_kept_grants_generation_is_never_lowered() {
    let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
    let _keys = ThreadKeys::using(SharedKeys::new(&keys));
    let folder = crate::tests_links::Folder::new("plugin-store-generation-lowered");
    let store = crate::store::plugin_store_key(&folder.0);
    assert!(crate::store::grant_keys::set_current_generation(&store, 5).is_ok());
    assert!(crate::store::grant_keys::set_current_generation(&store, 3).is_err(), "a lower generation is refused");
    assert_eq!(crate::store::grant_keys::current_generation(&store), Ok(5), "the kept one stays");
    assert!(crate::store::grant_keys::set_current_generation(&store, 5).is_ok(), "the same one is kept");
    assert!(crate::store::grant_keys::set_current_generation(&store, 6).is_ok());
    assert_eq!(crate::store::grant_keys::current_generation(&store), Ok(6));
}

/// A kept generation within two of the largest 64-bit value isn't raised: a signed write leaves the
/// file and the generation as they are, and the file keeps its grant. Three below it, the write goes
/// to the largest value.
#[test]
fn a_kept_generation_near_the_largest_value_isnt_raised() {
    use vectorcraft_plugins::permissions::{Grant, Permission, sha256_hex};
    for (kept_before, written) in [(u64::MAX - 2, None), (u64::MAX - 3, Some(u64::MAX))] {
        let keys = std::sync::Arc::new(crate::store::grant_keys::MemoryGrantKeys::default());
        let _keys = ThreadKeys::using(SharedKeys::new(&keys));
        let folder = crate::tests_links::Folder::new(&format!("plugin-store-generation-near-max-{}", u64::MAX - kept_before));
        let store = crate::store::plugin_store_key(&folder.0);
        let id = "test.engine.permissions.nearmax";
        let other = "test.engine.permissions.nearmaxother";
        let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
        let data = vectorcraft_format::base64_encode(&wasm);
        let grants = folder.0.join("grants.json");
        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
        crate::store::grant_keys::GrantKeyStore::set_generation(keys.as_ref(), &store, kept_before).unwrap();
        let file =
            crate::store::signed_grants_file(&folder.0, &json!([{"id": id, "hash": sha256_hex(&wasm), "permissions": ["doc.read"]}]).to_string());
        std::fs::write(&grants, &file).unwrap();
        assert_eq!(starts_from(&folder.0, id, &data), (true, false), "{kept_before}: the file grants");

        let mut s = session();
        s.attach_plugin_store(folder.0.clone());
        let grant = Grant { id: other.into(), hash: sha256_hex(b"module"), permissions: vec![Permission::DocRead] };
        assert_eq!(s.store_grant(other, Some(grant)), written.is_some(), "{kept_before}");
        match written {
            None => {
                assert_eq!(std::fs::read(&grants).unwrap(), file, "{kept_before}: the file is left as it is");
                assert_eq!(kept_generation(&keys, &folder.0), Some(kept_before), "{kept_before}: the generation too");
                assert_eq!(starts_from(&folder.0, id, &data), (true, false), "{kept_before}: the file keeps its grant");
            }
            Some(generation) => {
                assert_eq!(
                    (generation_of(&std::fs::read(&grants).unwrap()), kept_generation(&keys, &folder.0)),
                    (Some(generation), Some(generation))
                );
                assert_eq!(starts_from(&folder.0, id, &data), (true, false), "{kept_before}: the new file keeps the grant");
            }
        }
        std::fs::remove_file(&grants).unwrap();
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
    }
}

/// The user agreed once: a heavy filter kept in the plug-in store is installed again at the next
/// start without asking, with its budget.
#[test]
fn a_stored_heavy_filter_keeps_its_budget() {
    let folder = crate::tests_links::Folder::new("plugin-store-heavy");
    let id = "test.engine.storedheavy";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&heavy(id, 1)), "allowHeavy": true}));
    vectorcraft_plugins::registry::remove(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    let plugin = vectorcraft_plugins::registry::get(id).expect("installed again from the store");
    assert_eq!(plugin.limits().fuel_base, vectorcraft_plugins::HEAVY_FUEL);
    run(&mut next, "plugin.remove", json!({"id": id}));
}

/// A module a person approved in the desktop app, recorded in the store's `grants.json`, installs
/// from another session with that store and no flag and no `grant`. Other bytes under its id are
/// refused there, with or without `grant`.
#[test]
fn a_module_approved_in_the_app_installs_from_a_strict_session_with_its_store() {
    let folder = crate::tests_links::Folder::new("plugin-approval-store");
    let id = "test.engine.approval.store";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let mut desktop = strict_session();
    desktop.attach_plugin_store(folder.0.clone());
    desktop.approve_plugin_install(approval(id, &wasm, &["doc.read"], false));
    run(&mut desktop, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert!(std::fs::read_to_string(folder.0.join("grants.json")).unwrap().contains(id), "recorded in the store");

    // Another process starts with an empty registry and the store's grants.
    let forget = || {
        vectorcraft_plugins::registry::remove(id);
        vectorcraft_plugins::registry::revoke(id);
    };
    forget();
    let mut headless = strict_session();
    headless.attach_plugin_store(folder.0.clone());
    forget();
    run(&mut headless, "plugin.install", json!({"dataBase64": data}));
    assert_eq!(vectorcraft_plugins::registry::get(id).map(|p| p.hash().to_string()), Some(vectorcraft_plugins::permissions::sha256_hex(&wasm)));

    let other = asking(id, r#"["doc.read"]"#, &json!({"objects": [{"name": "x"}]}));
    let other_data = vectorcraft_format::base64_encode(&other);
    let e = headless.execute("plugin.install", &json!({"dataBase64": other_data, "replace": true})).unwrap_err().to_string();
    assert!(e.contains("approve them in the desktop app"), "{e}");
    let e = headless.execute("plugin.install", &json!({"dataBase64": other_data, "replace": true, "grant": ["doc.read"]})).unwrap_err().to_string();
    assert!(e.contains("take effect only in a session started with --allow-plugin-grants"), "{e}");
    assert_eq!(vectorcraft_plugins::registry::get(id).map(|p| p.hash().to_string()), Some(vectorcraft_plugins::permissions::sha256_hex(&wasm)));
    run(&mut headless, "plugin.remove", json!({"id": id}));
}

/// A filter `id` of API level 2 that lists `settings` and `cache`, whose `vc_run` runs `first`
/// (instructions that trap unless each storage call returns what it should), with the keys "zoom"
/// at 0x2000 and "tile" at 0x2004 and the value "hello" at 0x2100.
fn storing(id: &str, first: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["settings","cache"]}}"#);
    let data = format!(r#"{} (data (i32.const 0x2000) "zoomtile") (data (i32.const 0x2100) "hello")"#, tpl::STORAGE_IMPORTS);
    wat::parse_str(tpl::with_imports(&manifest, &data, first, r#"{"objects":[]}"#)).unwrap()
}

/// Sets "zoom" to "hello" and writes "hel" to the cache entry "tile".
const WRITES: &str = "(if (call $vc_settings_set (i32.const 0x2000) (i32.const 4) (i32.const 0x2100) (i32.const 5)) (then unreachable))
    (if (call $vc_cache_write (i32.const 0x2004) (i32.const 4) (i32.const 0x2100) (i32.const 3)) (then unreachable))";

/// Traps unless "zoom" is "hello".
const READS: &str =
    "(if (i32.ne (call $vc_settings_get (i32.const 0x2000) (i32.const 4) (i32.const 0x3000) (i32.const 16)) (i32.const 5)) (then unreachable))
    (if (i32.ne (i32.load (i32.const 0x3000)) (i32.load (i32.const 0x2100))) (then unreachable))";

fn install_storing(s: &mut Session, id: &str, first: &str) -> Value {
    let data = vectorcraft_format::base64_encode(&storing(id, first));
    run(s, "plugin.install", json!({"dataBase64": data, "grant": ["settings", "cache"]}))
}

/// [`install_storing`] in place of another module with the same id (`replace: true`).
fn replace_storing(s: &mut Session, id: &str, first: &str) -> Value {
    let data = vectorcraft_format::base64_encode(&storing(id, first));
    run(s, "plugin.install", json!({"dataBase64": data, "grant": ["settings", "cache"], "replace": true}))
}

/// A plug-in's settings and cache are kept in the plug-in store under its id: the next session
/// has them, replacing the plug-in keeps them, another plug-in can't read them, `plugin.clearCache`
/// with its id empties its cache alone and `plugin.remove` deletes both. The caps and the bytes
/// each call is charged follow ([`plugin_storage_is_capped_and_survives_a_damaged_settings_file`],
/// [`plugin_storage_calls_are_charged_the_files_they_read_and_write`]) in the same test.
/// `plugin.clearCache` without an id empties the cache of every plug-in installed in the process,
/// so it is tested in a binary of its own (`tests/plugin_clear_cache.rs`).
#[test]
fn plugins_keep_settings_and_a_cache_of_their_own_in_the_store() {
    let folder = crate::tests_links::Folder::new("plugin-storage");
    let (id, other) = ("test.engine.storing", "test.engine.storing.other");
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, WRITES);
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    let dir = crate::store::plugin_data_dir(&folder.0, id);
    assert!(dir.join("settings.json").is_file());
    assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["cacheBytes"], json!(3));

    // A restart: installed again from the store, and replaced by a module that reads.
    vectorcraft_plugins::registry::remove(id);
    let mut next = session();
    next.attach_plugin_store(folder.0.clone());
    let listed = run(&mut next, "plugin.list", json!({}));
    let entry = listed["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap();
    assert_eq!(entry["cacheBytes"], json!(3));
    assert_eq!(replace_storing(&mut next, id, READS)["cacheBytes"], json!(3));
    run(&mut next, "plugin.run", json!({"id": id, "ids": []}));

    // Another plug-in has settings of its own: "zoom" isn't set there.
    install_storing(&mut next, other, READS);
    assert!(next.execute("plugin.run", &json!({"id": other, "ids": []})).is_err());

    // Clearing the cache leaves the settings, and the other plug-in's cache.
    replace_storing(&mut next, other, WRITES);
    run(&mut next, "plugin.run", json!({"id": other, "ids": []}));
    assert_eq!(run(&mut next, "plugin.clearCache", json!({"id": id})), json!({"cleared": [id], "bytesFreed": 3}));
    assert_eq!(run(&mut next, "plugin.info", json!({"id": id}))["cacheBytes"], json!(0));
    assert_eq!(run(&mut next, "plugin.info", json!({"id": other}))["cacheBytes"], json!(3));
    run(&mut next, "plugin.run", json!({"id": id, "ids": []}));
    assert!(next.execute("plugin.clearCache", &json!({"id": "test.engine.storing.missing"})).is_err());

    run(&mut next, "plugin.remove", json!({"id": id}));
    assert!(!dir.exists(), "removed with the plug-in");
    run(&mut next, "plugin.remove", json!({"id": other}));
    plugin_storage_is_capped_and_survives_a_damaged_settings_file();
    plugin_storage_calls_are_charged_the_files_they_read_and_write();
}

/// What a filter a script ran wrote to its settings and cache stays when the script fails, as it
/// does when a `plugin.run` is undone; the documents are put back.
#[test]
fn storage_a_filter_wrote_in_a_script_stays_when_the_script_fails() {
    let folder = crate::tests_links::Folder::new("plugin-storage-script");
    let id = "test.engine.storing.script";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, WRITES);
    let undo = s.doc().unwrap().history.undo.len();
    let source =
        format!("vc.run('shape.rectangle', {{x: 0, y: 0, width: 5, height: 5}}); vc.run('plugin.run', {{id: '{id}', ids: []}}); throw 'after';");
    let e = s.execute("script.run", &json!({"source": source})).unwrap_err().to_string();
    assert!(e.contains("after"), "the filter ran: {e}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["cacheBytes"], json!(3));
    replace_storing(&mut s, id, READS);
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A `storage` folder in the plug-in store that is a link leads out of the store: the plug-in
/// installs without `replace` although a folder for its id is there, its storage calls fail as
/// unavailable, and removing the plug-in deletes nothing the link leads to.
#[test]
fn plugin_storage_behind_a_link_is_left_alone() {
    let folder = crate::tests_links::Folder::new("plugin-storage-link");
    let outside = crate::tests_links::Folder::new("plugin-storage-outside");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside.0, folder.0.join("storage")).is_ok();
    // Without Developer Mode or elevation Windows makes no symbolic link, but a junction.
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&outside.0, folder.0.join("storage")).is_ok()
        || std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(folder.0.join("storage"))
            .arg(&outside.0)
            .output()
            .is_ok_and(|o| o.status.success());
    #[cfg(not(any(unix, windows)))]
    let made = false;
    if !made {
        eprintln!("skipped: symbolic links can't be made here");
        return;
    }
    let id = "test.engine.storagelink";
    let kept = crate::store::plugin_data_dir(&folder.0, id).join("settings.json");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, b"{}").unwrap();
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, "");
    let st = vectorcraft_plugins::registry::storage(id).unwrap();
    let m = &mut vectorcraft_plugins::storage::Meter::unlimited();
    assert_eq!(st.set_setting("zoom", b"hello", m), Err(vectorcraft_plugins::storage::StorageError::Unavailable));
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(kept.is_file(), "left where the link leads");
}

/// `plugin.remove` with the id of a plug-in that isn't installed deletes the settings and cache the
/// plug-in store still keeps for it; with neither, it fails as before.
#[test]
fn removing_an_id_that_is_not_installed_deletes_its_storage() {
    let folder = crate::tests_links::Folder::new("plugin-storage-orphan");
    let id = "test.engine.storageorphan";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    let dir = crate::store::plugin_data_dir(&folder.0, id);
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    std::fs::write(dir.join("settings.json"), b"{}").unwrap();
    std::fs::write(dir.join("cache").join("tile.bin"), b"abc").unwrap();
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(run(&mut s, "plugin.remove", json!({"id": id})), json!({"removed": id}));
    assert!(!dir.exists(), "the storage of an id that isn't installed is deleted");
    assert!(s.execute("plugin.remove", &json!({"id": id})).is_err(), "nothing left to remove");
}

/// The `plugin.*` commands that the tests running every command with `{}` run
/// ([`crate::runs_with_empty_params`]) leave the cache of an installed plug-in as it is, so
/// those tests can run beside the ones here that check a cache. Each command runs with `{}` in a
/// document with two rectangles, one or both selected, as `every_command_survives_empty_params`
/// runs it.
#[test]
fn plugin_commands_run_with_empty_params_keep_other_plugins_caches() {
    let folder = crate::tests_links::Folder::new("plugin-storage-empty-params");
    let id = "test.engine.storageemptyparams";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, WRITES);
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["cacheBytes"], json!(3));
    let mut ran = vec![];
    for all in [false, true] {
        for c in crate::cmd::command_specs().iter().filter(|c| c.id.starts_with("plugin.") && crate::runs_with_empty_params(c.id)) {
            let mut other = session();
            let a = rect(&mut other, 10.0, "#ff0000");
            rect(&mut other, 40.0, "#0000ff");
            if all {
                run(&mut other, "select.all", json!({}));
            } else {
                run(&mut other, "select.set", json!({"ids": [a.0]}));
            }
            let _ = other.execute(c.id, &json!({}));
            ran.push(c.id);
            assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["cacheBytes"], json!(3), "after {}", c.id);
        }
    }
    assert!(ran.contains(&"plugin.list"), "{ran:?}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// The settings file and the cache are checked: a file that doesn't read is moved aside and the
/// settings start empty; a write past a cap fails and changes nothing; cache entries whose names
/// differ only in case are two files; a removed plug-in's storage takes no more writes.
fn plugin_storage_is_capped_and_survives_a_damaged_settings_file() {
    use vectorcraft_plugins::storage::{self, Meter, StorageError};
    let folder = crate::tests_links::Folder::new("plugin-storage-caps");
    let id = "test.engine.storagecaps";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, "");
    let st = vectorcraft_plugins::registry::storage(id).unwrap();
    let dir = crate::store::plugin_data_dir(&folder.0, id);
    std::fs::create_dir_all(&dir).unwrap();
    let m = &mut Meter::unlimited();

    // A truncated settings file.
    std::fs::write(dir.join("settings.json"), br#"{"zoom": "aGVsbG"#).unwrap();
    assert_eq!(st.setting("zoom", m).unwrap(), None);
    assert!(dir.join("settings.unreadable.json").is_file() && !dir.join("settings.json").exists());
    st.set_setting("zoom", b"hello", m).unwrap();
    assert_eq!(st.setting("zoom", m).unwrap(), Some(b"hello".to_vec()));
    // Damaged again, it replaces the file moved aside before.
    std::fs::write(dir.join("settings.json"), b"[").unwrap();
    assert_eq!(st.setting("zoom", m).unwrap(), None);
    assert_eq!(std::fs::read(dir.join("settings.unreadable.json")).unwrap(), b"[");
    st.set_setting("zoom", b"hello", m).unwrap();
    plugin_storage_writes_are_atomic(&*st, &dir, &folder.0);

    // At most 256 keys: a new one is refused, an existing one still changes.
    let keys: std::collections::BTreeMap<String, String> = (0..storage::MAX_SETTINGS).map(|i| (format!("k{i}"), "eA==".to_string())).collect();
    std::fs::write(dir.join("settings.json"), serde_json::to_vec(&keys).unwrap()).unwrap();
    assert_eq!(st.set_setting("one-more", b"x", m), Err(StorageError::Full));
    st.set_setting("k0", b"y", m).unwrap();
    assert_eq!(st.setting("k0", m).unwrap(), Some(b"y".to_vec()));
    plugin_storage_skips_oversize_files(&*st, &dir);

    // At most 1 MiB in all: eleven values of 64 KiB fit, a twelfth doesn't, and nothing changes.
    let big = vec![7_u8; storage::MAX_SETTING_BYTES];
    let keys: std::collections::BTreeMap<String, String> = (0..11).map(|i| (format!("k{i}"), vectorcraft_format::base64_encode(&big))).collect();
    std::fs::write(dir.join("settings.json"), serde_json::to_vec(&keys).unwrap()).unwrap();
    assert_eq!(st.set_setting("k11", &big, m), Err(StorageError::Full));
    assert_eq!((st.setting("k11", m).unwrap(), st.setting("k0", m).unwrap()), (None, Some(big.clone())));

    // The cache: entry size, then the total, here nearly reached by a file already there.
    assert_eq!(st.set_cache_entry("big", &vec![0; storage::MAX_CACHE_ENTRY + 1], m), Err(StorageError::Full));
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    std::fs::File::create(dir.join("cache").join("filler.bin")).unwrap().set_len(storage::MAX_CACHE_BYTES - 2).unwrap();
    // A temporary file a failed write left behind counts toward no cap, and clearing removes it.
    let leftover = dir.join("cache").join(".tile.bin.1-0.tmp");
    std::fs::write(&leftover, b"tmp").unwrap();
    assert_eq!(st.set_cache_entry("tile", b"abc", m), Err(StorageError::Full));
    assert_eq!(st.cache_entry("tile", m).unwrap(), None);
    st.set_cache_entry("tile", b"ab", m).unwrap();
    assert_eq!(st.cache_bytes(), storage::MAX_CACHE_BYTES);
    assert_eq!(st.clear_cache().unwrap(), storage::MAX_CACHE_BYTES + 3);
    assert!(!leftover.exists());

    // Names differing in case are two entries.
    st.set_cache_entry("Tile", b"1", m).unwrap();
    st.set_cache_entry("tile", b"22", m).unwrap();
    assert_eq!((st.cache_entry("Tile", m).unwrap(), st.cache_entry("tile", m).unwrap()), (Some(b"1".to_vec()), Some(b"22".to_vec())));
    assert_eq!(st.cache_bytes(), 3);

    // More items in the cache folder than a write looks at: the write is refused whatever the
    // items it looked at hold, and clearing still reaches every entry.
    let cache = dir.join("cache");
    for i in 0..crate::store::MAX_CACHE_SCAN {
        std::fs::create_dir(cache.join(format!("d{i:05}"))).unwrap();
    }
    std::fs::File::create(cache.join("z.bin")).unwrap().set_len(storage::MAX_CACHE_BYTES).unwrap();
    assert_eq!(st.set_cache_entry("more", b"1", m), Err(StorageError::Full));
    assert_eq!(st.clear_cache().unwrap(), storage::MAX_CACHE_BYTES + 3);
    assert!(!cache.join("z.bin").exists());

    // An id that differs only in case has storage of its own, which removing this one leaves.
    let upper_id = "test.engine.StorageCaps";
    s.attach_plugin_storage(&s.plugin_store_turn().unwrap(), upper_id);
    let upper = vectorcraft_plugins::registry::storage(upper_id).unwrap();
    assert_eq!(upper.setting("k0", m).unwrap(), None);
    upper.set_setting("k0", b"upper", m).unwrap();
    assert_eq!(st.setting("k0", m).unwrap(), Some(big));
    // So do ids whose `_` and `.` could be read as each other's escapes.
    let folders: std::collections::BTreeSet<_> =
        ["a.b", "a_0b", "a_b", "A.b", "a__b", "a._b", "a_.b"].iter().map(|id| crate::store::plugin_data_dir(&folder.0, id)).collect();
    assert_eq!(folders.len(), 7, "{folders:?}");

    // Removing the plug-in closes the storage a run still holds, even one from before the plug-in
    // was replaced, so nothing is written back.
    s.attach_plugin_storage(&s.plugin_store_turn().unwrap(), id);
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert_eq!(st.set_setting("zoom", b"again", m), Err(StorageError::Unavailable));
    assert_eq!(st.set_cache_entry("tile", b"again", m), Err(StorageError::Unavailable));
    assert!(!dir.exists());
    assert_eq!(upper.setting("k0", m).unwrap(), Some(b"upper".to_vec()));
    s.remove_plugin_storage(&s.plugin_store_turn().unwrap(), upper_id, || true).unwrap();
}

/// Files larger than the storage reads are not read: a settings file larger than 1 MiB, although
/// each of its values would fit, is moved aside and the settings start empty; a cache entry file
/// larger than an entry may be fails as unavailable. `st` is the storage in `dir`.
fn plugin_storage_skips_oversize_files(st: &dyn vectorcraft_plugins::storage::Storage, dir: &std::path::Path) {
    use vectorcraft_plugins::storage::{self, Meter, StorageError};
    let m = &mut Meter::unlimited();
    let value = vectorcraft_format::base64_encode(&vec![7_u8; storage::MAX_SETTING_BYTES]);
    let keys: std::collections::BTreeMap<String, String> = (0..13).map(|i| (format!("k{i}"), value.clone())).collect();
    let oversize = serde_json::to_vec(&keys).unwrap();
    assert!(oversize.len() > storage::MAX_SETTINGS_BYTES);
    std::fs::write(dir.join("settings.json"), &oversize).unwrap();
    assert_eq!(st.setting("k0", m).unwrap(), None);
    assert!(dir.join("settings.unreadable.json").is_file() && !dir.join("settings.json").exists());
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    let huge = dir.join("cache").join("huge.bin");
    std::fs::File::create(&huge).unwrap().set_len(storage::MAX_CACHE_ENTRY as u64 + 1).unwrap();
    assert_eq!(st.cache_entry("huge", m), Err(StorageError::Unavailable));
    std::fs::remove_file(&huge).unwrap();
}

/// Writes are atomic: a new file takes the old one's name, so another name for the old file (a hard
/// link) keeps its content. `st` is the storage in `dir` and holds the setting "zoom"; `outside` is
/// a folder outside it.
fn plugin_storage_writes_are_atomic(st: &dyn vectorcraft_plugins::storage::Storage, dir: &std::path::Path, outside: &std::path::Path) {
    let m = &mut vectorcraft_plugins::storage::Meter::unlimited();
    let settings_copy = outside.join("settings-copy.json");
    let before = std::fs::read(dir.join("settings.json")).unwrap();
    std::fs::hard_link(dir.join("settings.json"), &settings_copy).unwrap();
    st.set_setting("zoom", b"world", m).unwrap();
    assert_eq!(std::fs::read(&settings_copy).unwrap(), before);
    assert_eq!(st.setting("zoom", m).unwrap(), Some(b"world".to_vec()));
    st.set_cache_entry("tile", b"abc", m).unwrap();
    let entry_copy = outside.join("tile-copy.bin");
    let entry = std::fs::read_dir(dir.join("cache")).unwrap().map(|e| e.unwrap().path()).find(|p| p.is_file()).unwrap();
    std::fs::hard_link(&entry, &entry_copy).unwrap();
    st.set_cache_entry("tile", b"xyz", m).unwrap();
    assert_eq!(std::fs::read(&entry_copy).unwrap(), b"abc");
    assert_eq!(st.cache_entry("tile", m).unwrap(), Some(b"xyz".to_vec()));
    assert!(st.remove_cache_entry("tile").unwrap());
    std::fs::remove_file(&settings_copy).unwrap();
    std::fs::remove_file(&entry_copy).unwrap();
}

/// Gives the file at `path` the modified time `when`, whatever the file system's clock says.
fn set_modified(path: &std::path::Path, when: std::time::SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
}

/// Each storage call is charged the bytes it reads and writes, before it does: a settings call the
/// whole settings file when it reads the file and the whole file when it writes it, a cache call the
/// entry it reads or writes. A call that would pass what its meter has left fails and changes nothing.
fn plugin_storage_calls_are_charged_the_files_they_read_and_write() {
    use vectorcraft_plugins::storage::{Meter, StorageError};
    let folder = crate::tests_links::Folder::new("plugin-storage-meter");
    let id = "test.engine.storagemeter";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, "");
    let st = vectorcraft_plugins::registry::storage(id).unwrap();
    let file = crate::store::plugin_data_dir(&folder.0, id).join("settings.json");
    let size = || std::fs::metadata(&file).unwrap().len();
    st.set_setting("big", &[7; 60_000], &mut Meter::unlimited()).unwrap();
    st.set_setting("small", b"x", &mut Meter::unlimited()).unwrap();

    // A file another window changed is read whole, even for a one-byte setting.
    let touch = || set_modified(&file, std::fs::metadata(&file).unwrap().modified().unwrap() + std::time::Duration::from_secs(1));
    touch();
    let before = size();
    let mut m = Meter::unlimited();
    assert_eq!(st.setting("small", &mut m).unwrap(), Some(b"x".to_vec()));
    assert_eq!(m.used(), before);
    // Setting it writes the file again, and so does deleting one.
    let mut m = Meter::unlimited();
    st.set_setting("small", b"yz", &mut m).unwrap();
    assert_eq!(m.used(), size());
    let mut m = Meter::unlimited();
    assert!(st.delete_setting("small", &mut m).unwrap());
    assert_eq!(m.used(), size());
    st.set_setting("small", b"y", &mut Meter::unlimited()).unwrap();

    // Less left than the file: nothing is read. Enough to read it but not to write it again:
    // nothing changes.
    touch();
    let mut m = Meter::new(size() - 1);
    assert_eq!(st.setting("small", &mut m), Err(StorageError::Budget));
    assert_eq!(m.used(), 0);
    assert_eq!(st.set_setting("small", b"z", &mut Meter::new(size())), Err(StorageError::Budget));
    assert_eq!(st.setting("small", &mut Meter::unlimited()).unwrap(), Some(b"y".to_vec()));

    // A cache write is charged the entry it writes, a read the entry it reads.
    let mut m = Meter::unlimited();
    st.set_cache_entry("tile", &[1; 1000], &mut m).unwrap();
    assert_eq!(m.used(), 1000);
    let mut m = Meter::unlimited();
    assert_eq!(st.cache_entry("tile", &mut m).unwrap().map(|v| v.len()), Some(1000));
    assert_eq!(m.used(), 1000);
    assert_eq!(st.cache_entry("tile", &mut Meter::new(999)), Err(StorageError::Budget));
    assert_eq!(st.set_cache_entry("tile", &[2; 10], &mut Meter::new(9)), Err(StorageError::Budget));
    assert_eq!(st.cache_entry("tile", &mut Meter::unlimited()).unwrap().map(|v| v.len()), Some(1000));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A session with the plug-in `id` installed in a new store → its storage and the path of its
/// settings file.
fn storage_in(
    s: &mut Session,
    folder: &crate::tests_links::Folder,
    id: &str,
) -> (std::sync::Arc<dyn vectorcraft_plugins::storage::Storage>, std::path::PathBuf) {
    s.attach_plugin_store(folder.0.clone());
    install_storing(s, id, "");
    (vectorcraft_plugins::registry::storage(id).unwrap(), crate::store::plugin_data_dir(&folder.0, id).join("settings.json"))
}

/// The settings stay in memory while the file keeps its size and modified time: a read doesn't open
/// the file, a set to the value already there doesn't write it, a real change is in the file when
/// the call returns, and a file with another time is read again.
#[test]
fn plugin_settings_are_read_from_memory_until_the_file_changes() {
    use vectorcraft_plugins::storage::{Meter, StorageError};
    let folder = crate::tests_links::Folder::new("plugin-storage-kept");
    let id = "test.engine.storagekept";
    let mut s = session();
    let (st, file) = storage_in(&mut s, &folder, id);
    st.set_setting("zoom", b"hello", &mut Meter::unlimited()).unwrap();
    let written = std::fs::metadata(&file).unwrap().modified().unwrap();

    // Other bytes of the same size and the same time: the storage can't tell, so what it answers
    // shows that it did not read the file.
    let other =
        std::fs::read_to_string(&file).unwrap().replace(&vectorcraft_format::base64_encode(b"hello"), &vectorcraft_format::base64_encode(b"world"));
    std::fs::write(&file, &other).unwrap();
    set_modified(&file, written);
    let mut m = Meter::unlimited();
    assert_eq!(st.setting("zoom", &mut m).unwrap(), Some(b"hello".to_vec()));
    assert_eq!(m.used(), 0, "answered from memory");

    // Setting the value it has writes nothing: the file still holds the other bytes.
    let mut m = Meter::unlimited();
    st.set_setting("zoom", b"hello", &mut m).unwrap();
    assert_eq!(m.used(), 0, "nothing to write");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), other);

    // Another time: read again.
    set_modified(&file, written + std::time::Duration::from_secs(1));
    let mut m = Meter::unlimited();
    assert_eq!(st.setting("zoom", &mut m).unwrap(), Some(b"world".to_vec()));
    assert_eq!(m.used(), other.len() as u64);

    // A change reaches the file before the call returns, and a failed one is not kept.
    st.set_setting("tile", b"x", &mut Meter::unlimited()).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"tile\""));
    assert_eq!(st.set_setting("tile", b"y", &mut Meter::new(0)), Err(StorageError::Budget));
    assert_eq!(st.setting("tile", &mut Meter::unlimited()).unwrap(), Some(b"x".to_vec()));
    assert!(st.delete_setting("tile", &mut Meter::unlimited()).unwrap());
    assert!(!std::fs::read_to_string(&file).unwrap().contains("\"tile\""));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// `plugin.remove` drops what was kept: a file put back with the removed settings' size and time is
/// read from disk by the storage of the id installed again.
#[test]
fn removing_a_plugin_drops_its_settings_from_memory() {
    use vectorcraft_plugins::storage::Meter;
    let folder = crate::tests_links::Folder::new("plugin-storage-kept-removed");
    let id = "test.engine.storagekeptremoved";
    let mut s = session();
    let (st, file) = storage_in(&mut s, &folder, id);
    st.set_setting("zoom", b"hello", &mut Meter::unlimited()).unwrap();
    let (bytes, written) = (std::fs::read(&file).unwrap(), std::fs::metadata(&file).unwrap().modified().unwrap());
    run(&mut s, "plugin.remove", json!({"id": id}));

    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, &bytes).unwrap();
    set_modified(&file, written);
    s.attach_plugin_storage(&s.plugin_store_turn().unwrap(), id);
    let st = vectorcraft_plugins::registry::storage(id).unwrap();
    let mut m = Meter::unlimited();
    assert_eq!(st.setting("zoom", &mut m).unwrap(), Some(b"hello".to_vec()));
    assert_eq!(m.used(), bytes.len() as u64, "read from the file");
    s.remove_plugin_storage(&s.plugin_store_turn().unwrap(), id, || true).unwrap();
}

/// The cache's total stays in memory while the cache folder keeps its time; a write and a clear
/// update it, and removing an entry drops it. A file whose length changes behind the storage leaves
/// the folder's time alone, so the total it reports shows that it did not list the folder.
#[test]
fn plugin_cache_total_is_kept_and_follows_writes_removals_and_clears() {
    use vectorcraft_plugins::storage::Meter;
    let folder = crate::tests_links::Folder::new("plugin-storage-kept-cache");
    let id = "test.engine.storagekeptcache";
    let mut s = session();
    let (st, file) = storage_in(&mut s, &folder, id);
    let cache = file.parent().unwrap().join("cache");
    let m = &mut Meter::unlimited();
    let grow = |name: &str, len: u64| std::fs::File::options().write(true).open(cache.join(name)).unwrap().set_len(len).unwrap();

    st.set_cache_entry("tile", b"abc", m).unwrap();
    grow("tile.bin", 10);
    assert_eq!(st.cache_bytes(), 3, "the write set the total");
    // A write lists the folder for its caps, and starts from what it finds.
    st.set_cache_entry("more", b"12345", m).unwrap();
    grow("more.bin", 5);
    assert_eq!(st.cache_bytes(), 15);
    assert!(st.remove_cache_entry("more").unwrap());
    assert_eq!(st.cache_bytes(), 10, "after a removal the total comes from the folder");
    grow("tile.bin", 20);
    assert_eq!(st.cache_bytes(), 10, "and is kept again");
    assert_eq!(st.clear_cache().unwrap(), 20);
    assert_eq!(st.cache_bytes(), 0);

    // A folder deleted behind the storage is noticed.
    st.set_cache_entry("tile", b"abc", m).unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    assert_eq!(st.cache_bytes(), 0);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A module with other bytes than the plug-in installed with its id, or, with none installed, one
/// whose id has settings and a cache in the plug-in store, installs only with `replace: true`, and
/// then keeps them; the same module installs again without it, and `replace` must be true or false.
#[test]
fn another_module_under_an_id_with_settings_needs_replace() {
    let folder = crate::tests_links::Folder::new("plugin-storage-replace");
    let id = "test.engine.storingreplace";
    let mut s = session();
    s.attach_plugin_store(folder.0.clone());
    install_storing(&mut s, id, WRITES);
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    let hash = run(&mut s, "plugin.info", json!({"id": id}))["hash"].clone();
    // The same module again.
    install_storing(&mut s, id, WRITES);

    let reads = vectorcraft_format::base64_encode(&storing(id, READS));
    let install = |s: &mut Session, extra: Value| {
        let mut p = json!({"dataBase64": reads, "grant": ["settings", "cache"]});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s.execute("plugin.install", &p)
    };
    let Err(e) = install(&mut s, json!({})) else { panic!("another module took the plug-in's place") };
    assert!(e.to_string().contains(&format!("“Test {id}” is another module than the plug-in with id \"{id}\"")), "{e}");
    assert!(e.to_string().contains("`replace: true`"), "{e}");
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": reads}))["needsReplace"], json!(true));
    assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["hash"], hash);
    for bad in [json!({"replace": "yes"}), json!({"replace": 1})] {
        let Err(e) = install(&mut s, bad) else { panic!("a bad `replace` was taken") };
        assert!(e.to_string().contains("`replace` must be true or false"), "{e}");
    }
    assert!(install(&mut s, json!({"replace": false})).is_err());
    install(&mut s, json!({"replace": true})).unwrap();
    // It reads what the one it replaced set.
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    assert_eq!(run(&mut s, "plugin.info", json!({"id": id}))["cacheBytes"], json!(3));

    // Not installed, but with settings in the store: another module needs `replace` too.
    vectorcraft_plugins::registry::remove(id);
    let writes = vectorcraft_format::base64_encode(&storing(id, WRITES));
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": writes}))["needsReplace"], json!(true));
    assert!(s.execute("plugin.install", &json!({"dataBase64": writes, "grant": ["settings", "cache"]})).is_err());
    run(&mut s, "plugin.install", json!({"dataBase64": writes, "grant": ["settings", "cache"], "replace": true}));
    run(&mut s, "plugin.remove", json!({"id": id}));
    // Once removed, with its settings and cache, it installs as a first install does.
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": reads}))["needsReplace"], json!(false));
    install(&mut s, json!({})).unwrap();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A panel's answer whose commands fail puts back what they changed in the session outside the
/// documents (here the options new envelopes get), as a filter's run does; one that succeeds keeps it.
#[test]
fn a_failing_panel_answer_puts_back_the_session_state_its_commands_changed() {
    let id = "test.engine.panel.session";
    let mut s = session();
    let answer = |commands: Value| {
        let manifest = tpl::panel(id, r#"["object.envelope.options","shape.rectangle"]"#, "[]");
        let wasm = wat::parse_str(tpl::returning(&manifest, &json!({"panel": {}, "commands": commands}).to_string())).unwrap();
        let grant: Value = serde_json::from_str(tpl::PANEL_PERMISSIONS).unwrap();
        json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true})
    };
    let options = json!({"command": "object.envelope.options", "params": {"fidelity": 80}});
    let bad = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": "wide", "height": 20}});
    let click = json!({"id": id, "event": {"type": "click", "target": "go"}});
    let fidelity = |s: &Session| s.envelope_defaults.map(|(_, f)| f);
    let before = fidelity(&s);
    assert_ne!(before, Some(80.0));
    run(&mut s, "plugin.install", answer(json!([options, bad])));
    assert!(s.execute("plugin.panelEvent", &click).is_err());
    assert_eq!(fidelity(&s), before, "the failed answer's options were kept");
    run(&mut s, "plugin.install", answer(json!([options])));
    run(&mut s, "plugin.panelEvent", click);
    assert_eq!(fidelity(&s), Some(80.0));
    vectorcraft_plugins::registry::remove(id);
}

/// A layer with eligible paths in a group and a sublayer, alongside ineligible art; another
/// layer holds the selection. Scope tests need to distinguish all three sets.
struct ScopedInputScene {
    other: NodeId,
    on_layer: Vec<u64>,
    selected: u64,
}

fn scoped_input_scene(s: &mut Session) -> ScopedInputScene {
    let layer = s.doc().unwrap().current_layer().unwrap();
    let shown = rect(s, 0.0, "#ff0000");
    let hidden = rect(s, 15.0, "#ff0000");
    let locked = rect(s, 30.0, "#ff0000");
    let guide = rect(s, 40.0, "#ff0000");
    run(s, "layer.setProps", json!({"ids": [hidden.0], "visible": false}));
    run(s, "layer.setProps", json!({"ids": [locked.0], "locked": true}));
    s.edit("Make guide", |doc, _| {
        if let Some(NodeKind::Path { guide, .. }) = doc.node_mut(guide).map(|node| &mut node.kind) {
            *guide = true;
        }
        Ok(())
    })
    .unwrap();
    let (a, b) = (rect(s, 45.0, "#00ff00"), rect(s, 60.0, "#00ff00"));
    run(s, "select.set", json!({"ids": [a.0, b.0]}));
    run(s, "object.group", json!({}));
    let sub = run(s, "layer.newSublayer", json!({"parent": layer.0}))["id"].as_u64().unwrap();
    run(s, "layer.setCurrent", json!({"id": sub}));
    let in_sub = rect(s, 75.0, "#0000ff");
    let hidden_sub = run(s, "layer.newSublayer", json!({"parent": layer.0}))["id"].as_u64().unwrap();
    run(s, "layer.setCurrent", json!({"id": hidden_sub}));
    rect(s, 90.0, "#0000ff");
    run(s, "layer.setProps", json!({"ids": [hidden_sub], "visible": false}));
    let template = run(s, "layer.newSublayer", json!({"parent": layer.0}))["id"].as_u64().unwrap();
    run(s, "layer.setCurrent", json!({"id": template}));
    rect(s, 95.0, "#0000ff");
    run(s, "layer.setProps", json!({"ids": [template], "template": true, "locked": false}));
    let other = NodeId(run(s, "layer.new", json!({"name": "Other Scope Layer", "top": true}))["id"].as_u64().unwrap());
    run(s, "layer.setCurrent", json!({"id": other.0}));
    let selected = rect(s, 105.0, "#000000");
    run(s, "layer.setCurrent", json!({"id": layer.0}));
    run(s, "select.set", json!({"ids": [selected.0]}));
    ScopedInputScene { other, on_layer: vec![shown.0, a.0, b.0, in_sub.0], selected: selected.0 }
}

#[test]
fn a_filter_reads_the_active_layer_without_selecting_its_objects() {
    let mut s = session();
    let scene = scoped_input_scene(&mut s);
    let id = "test.engine.scope.active-layer";
    install_scoped_echo(&mut s, id, "activeLayer");
    let read = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    assert_eq!(read.inputs().iter().map(|id| id.0).collect::<Vec<_>>(), scene.on_layer, "the other layer's selection does not set the input");
    run(&mut s, "select.none", json!({}));
    let before = s.doc().unwrap();
    let (document, undo) = (before.doc.clone(), before.history.undo.len());
    let result = run(&mut s, "plugin.run", json!({"id": id}));
    assert_eq!(result["ids"], json!(scene.on_layer), "empty selection still reads the active layer's eligible objects");
    let after = s.doc().unwrap();
    assert!(after.doc == document, "an identity filter does not change the document");
    assert_eq!(after.history.undo.len(), undo, "an unchanged output adds no undo step");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn a_filter_reads_eligible_objects_from_all_layers_without_a_selection() {
    let mut s = session();
    let scene = scoped_input_scene(&mut s);
    let id = "test.engine.scope.whole-document";
    install_scoped_echo(&mut s, id, "document");
    run(&mut s, "select.none", json!({}));
    let read = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    let mut wanted = scene.on_layer;
    wanted.push(scene.selected);
    assert_eq!(read.inputs().iter().map(|id| id.0).collect::<Vec<_>>(), wanted, "both layers are read in paint order, without protected art");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn recorded_filter_selection_uses_current_ids() {
    let mut s = session();
    let scene = scoped_input_scene(&mut s);
    let id = "test.engine.scope.recorded-selection";
    install_scoped_echo(&mut s, id, "document");
    assert!(s.execute("plugin.run", &json!({"id": id, "useSelection": true})).is_err());
    let journal = json!({"id": id, "params": {}, "useSelection": true, "_resolvedSelectionIds": [scene.selected]});
    let selected = json!({"ids": [scene.on_layer[0]]});
    run(&mut s, "select.set", selected.clone());
    assert_eq!(s.replay("plugin.run", &journal).unwrap()["ids"], json!([scene.selected]));
    let mut action = journal;
    crate::command_sets::strip_replay_only("plugin.run", &mut action);
    run(&mut s, "select.set", selected);
    assert_eq!(s.replay("plugin.run", &json!({"id": id, "ids": null})).unwrap()["ids"], json!([scene.on_layer[0]]));
    let command = cmd::plugin::command_id(id, "filter");
    assert_eq!(s.replay(&command, &json!({"ids": null})).unwrap()["ids"], json!([scene.on_layer[0]]));
    assert_eq!(s.replay(&command, &json!({})).unwrap()["ids"], json!([scene.on_layer[0]]));
    assert_eq!(s.replay("plugin.run", &action).unwrap()["ids"], json!([scene.on_layer[0]]));

    let start = s.journal.len();
    let broad = run(&mut s, "plugin.run", json!({"id": id}));
    let (_, recorded) = s.journal_for_action(start).into_iter().find(|(command, _)| command == "plugin.run").unwrap();
    run(&mut s, "select.none", json!({}));
    assert_eq!(s.replay("plugin.run", &recorded).unwrap()["ids"], broad["ids"]);

    let mut flat = json!({"id": id, "_resolvedSelectionIds": [scene.selected]});
    crate::command_sets::strip_replay_only("plugin.run", &mut flat);
    assert_eq!(flat["_resolvedSelectionIds"], json!([scene.selected]));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn explicit_ids_restrict_a_filter_that_declares_a_broader_input_scope() {
    let mut s = session();
    let scene = scoped_input_scene(&mut s);
    let id = "test.engine.scope.explicit-ids";
    install_scoped_echo(&mut s, id, "document");
    let one = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id, "ids": [scene.selected]})).unwrap();
    assert_eq!(one.inputs(), &[NodeId(scene.selected)]);
    let empty = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id, "ids": []})).unwrap();
    assert!(empty.inputs().is_empty(), "an explicit empty list never expands to a scope");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn an_active_layer_scope_run_is_stale_after_the_current_layer_changes_without_an_edit() {
    let mut s = session();
    let scene = scoped_input_scene(&mut s);
    let id = "test.engine.scope.layer-freshness";
    install_scoped_echo(&mut s, id, "activeLayer");
    run(&mut s, "select.set", json!({"ids": scene.on_layer}));
    let read = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    let document_id = "test.engine.scope.document-freshness";
    install_scoped_echo(&mut s, document_id, "document");
    let document_read = cmd::plugin::FilterRun::prepare(&s, &json!({"id": document_id})).unwrap();
    let revision = s.doc().unwrap().revision;
    let prepared_layer = s.doc().unwrap().active_layer;
    assert_ne!(prepared_layer, Some(scene.other));
    assert!(read.current(&s));
    s.doc_mut().unwrap().active_layer = Some(scene.other);
    assert_eq!(s.doc().unwrap().revision, revision, "only the active layer changed");
    assert!(!read.current(&s), "a background run must not be applied on another current layer");
    assert!(!document_read.current(&s), "a document-scoped result must keep its insertion parent");
    s.doc_mut().unwrap().active_layer = prepared_layer;
    assert!(read.current(&s));
    assert!(document_read.current(&s));
    run(&mut s, "plugin.remove", json!({"id": document_id}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}
