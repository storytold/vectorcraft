//! Canceled saves and exports whose write does not end. The app gives up on them: later work goes on, and nothing else
//! writes the file that such a write can still replace.

use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use vectorcraft_engine::CHANGED_ON_DISK;
use vectorcraft_engine::cmd::fileio::{self, UNENDED_WRITE};
use vectorcraft_testkit::TempDir;

use super::*;
use crate::dialogs::confirm;
use crate::testing::background::{LaterAtOnce, threaded, with_jobs};
use crate::testing::picks;
use crate::tests::lossy_exports::{self, JOINT};
use crate::{autosave, file_asks, io};

/// The file of the document in front.
const OWN: &str = "a.vectorcraft";

/// That file by another path, through the folder that [`Stuck::with`] makes. Paths that differ in a `.` alone are equal.
const OWN_ELSEWHERE: &str = "sub/../a.vectorcraft";

/// Another file that the document is saved to or exported as.
const NEW: &str = "new.vectorcraft";

/// Where a write stops until the gate opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    /// The content is written, and the file is not replaced yet.
    Filled,
    /// The file is replaced, and the writer has not returned yet.
    Replaced,
}

/// Writers of real files. A test can stop one of their writes.
#[derive(Clone)]
struct Hold {
    /// Where the next write stops.
    next: Arc<Mutex<Option<At>>>,
    gate: Gate,
    stopped: SyncSender<()>,
    /// The names of the files that were written, in order.
    written: Arc<Mutex<Vec<String>>>,
    /// Whether the writer that replaces a file fails once it has done so, as when the folder can't be flushed.
    fails: Arc<std::sync::atomic::AtomicBool>,
}

impl Hold {
    /// Runs `write`, which writes the file at `path` and calls what it is given right before it replaces that file.
    fn run<E>(&self, path: &str, write: impl FnOnce(&dyn Fn()) -> Result<(), E>) -> Result<(), E> {
        let at = self.next.lock().unwrap().take();
        let stop = |here| {
            if at == Some(here) {
                let _ = self.stopped.send(());
                self.gate.wait();
            }
        };
        write(&|| stop(At::Filled))?;
        self.written.lock().unwrap().push(fileio::file_name(path));
        stop(At::Replaced);
        Ok(())
    }
}

/// An app whose writes a test can stop, and the folder of its files.
struct Stuck {
    app: VectorcraftApp,
    dir: TempDir,
    hold: Hold,
    stops: Receiver<()>,
}

impl Stuck {
    /// An app with a modified document whose file is [`OWN`].
    fn new() -> Self {
        let mut stuck = Self::with(app(Gate::default()).0);
        stuck.app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        rect(&mut stuck.app);
        let own = stuck.path(OWN);
        stuck.app.run("file.save", json!({"path": own})).unwrap();
        background::wait_all(&mut stuck.app);
        let _ = io::save::wait_for_contents(&stuck.app);
        stuck.hold.written.lock().unwrap().clear();
        rect(&mut stuck.app);
        stuck
    }

    /// `app` with the writers of [`Hold`].
    fn with(mut app: VectorcraftApp) -> Self {
        let (stopped, stops) = sync_channel(1);
        let hold = Hold { next: Arc::default(), gate: Gate::default(), stopped, written: Arc::default(), fails: Arc::default() };
        let (replaces, creates, writes) = (hold.clone(), hold.clone(), hold.clone());
        app.services.write_shared = Some(Arc::new(move |path: &str, bytes: &[u8]| {
            let written = replaces.run(path, |stop| {
                fileio::write_save_file_with(path, &mut |file| {
                    file.write_all(bytes)?;
                    stop();
                    Ok(())
                })
            });
            written.map_err(|e| e.to_string())?;
            if replaces.fails.load(SeqCst) { Err("the folder was not flushed".into()) } else { Ok(()) }
        }));
        app.services.write_new = Some(Arc::new(move |path: &str, bytes: &[u8]| {
            let created = creates.run(path, |stop| {
                fileio::write_new_file_with(path, |file| {
                    file.write_all(bytes)?;
                    stop();
                    Ok(())
                })
            });
            created.map(|()| true).map_err(|e| e.to_string())
        }));
        // Writes at once, where the test itself would wait.
        app.services.write =
            Some(Box::new(move |path: &str, bytes: &[u8]| writes.run(path, |_| fileio::write_save_file(path, bytes)).map_err(|e| e.to_string())));
        threaded(&mut app);
        app.now_override = Some(0.0);
        let dir = TempDir::new("unended-write");
        std::fs::create_dir(dir.join("sub")).unwrap();
        Self { app, dir, hold, stops }
    }

    /// The path of the file `name` in the folder.
    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Runs `command` until its write has started: `file.save` for the document's own file, any other for the file `name`.
    fn run(&mut self, command: &str, name: &str) -> Result<Value, String> {
        let params = if command == "file.save" { json!({}) } else { json!({"path": self.path(name)}) };
        let r = self.app.run(command, params);
        io::save::wait_for_checks(&mut self.app);
        r
    }

    /// Runs `start`, the start of a save or an export, cancels it once its write has stopped at `at`, and has the app see
    /// that.
    fn cancel<T>(&mut self, at: At, start: impl FnOnce(&mut Self) -> Result<T, String>) {
        *self.hold.next.lock().unwrap() = Some(at);
        start(self).unwrap();
        self.stops.recv().unwrap();
        let canceled = ["file.cancelSave", "file.cancelExport"].map(|command| self.app.run(command, json!({})).unwrap()["cancelled"].as_u64());
        assert_eq!(canceled.iter().flatten().sum::<u64>(), 1, "{canceled:?}");
        background::poll(&mut self.app);
    }

    /// [`Self::cancel`], and lets the time pass after which the app gives up on the write.
    fn give_up_on<T>(&mut self, at: At, start: impl FnOnce(&mut Self) -> Result<T, String>) {
        self.cancel(at, start);
        self.poll_at(background::CANCEL_WAIT);
    }

    fn poll_at(&mut self, now: f64) {
        self.app.now_override = Some(now);
        background::poll(&mut self.app);
    }

    /// Lets the write end, and the app take its late result in.
    fn end(&mut self) {
        self.hold.gate.open();
        background::wait_given_up(&mut self.app);
    }

    fn written(&self) -> Vec<String> {
        self.hold.written.lock().unwrap().clone()
    }

    fn is_dirty(&self) -> bool {
        self.app.session.active().unwrap().is_dirty()
    }

    /// The reasons that the app's messages gave.
    fn told(&self) -> Vec<&str> {
        self.app.told.0.iter().map(|(_, reason)| reason.as_str()).collect()
    }
}

/// The work behind a canceled write that does not end goes on after [`background::CANCEL_WAIT`] seconds. The file of that
/// write stays as it is, also once the write ends.
#[test]
fn work_behind_a_canceled_write_that_does_not_end_goes_on() {
    let (later, other) = ("later.vectorcraft", "other.vectorcraft");
    let rows = [
        // The later save waits in the queue for the one of its document, and starts behind the save of the other document.
        ("file.save", OWN, [other, later]),
        ("file.saveAs", NEW, [other, later]),
        ("file.saveCopy", NEW, [other, later]),
        ("file.exportAs", NEW, [later, other]),
    ];
    for (command, name, order) in rows {
        let mut stuck = Stuck::new();
        let before = std::fs::read(stuck.path(OWN)).unwrap();
        stuck.cancel(At::Filled, |stuck| stuck.run(command, name));
        stuck.run("file.saveAs", later).unwrap();
        stuck.app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        stuck.run("file.saveAs", other).unwrap();
        stuck.poll_at(background::CANCEL_WAIT - 1.0);
        assert_eq!(stuck.written(), [""; 0], "{command}");
        stuck.poll_at(background::CANCEL_WAIT);
        background::wait_all(&mut stuck.app);
        assert_eq!(stuck.written(), order, "{command}: {}", stuck.app.ui.status);
        assert!(!stuck.app.background.idle(), "{command}: the canceled write still runs");
        stuck.end();
        assert!(stuck.app.background.idle(), "{command}");
        assert_eq!(std::fs::read(stuck.path(OWN)).unwrap(), before, "{command}");
        assert!(!Path::new(&stuck.path(NEW)).exists(), "{command}");
        assert_eq!(stuck.told(), [""; 0], "{command}");
    }
}

/// No command writes the file of a write given up on until that write ends, however the command spells the path. A message
/// says why.
#[test]
fn the_file_of_a_write_given_up_on_is_refused_until_it_ends() {
    /// Writes its file before it returns.
    const AT_ONCE: &str = "document.exportSelection";
    let rows = [
        ("file.save", OWN, "file.save"),
        ("file.save", OWN, "file.saveCopy"),
        ("file.saveAs", NEW, "file.saveAs"),
        ("file.saveCopy", NEW, "file.exportAs"),
        ("file.exportAs", NEW, "file.saveAs"),
        ("file.exportAs", NEW, "file.exportAs"),
        ("file.exportAs", NEW, AT_ONCE),
    ];
    for (first, name, later) in rows {
        let case = format!("{later} after {first}");
        let mut stuck = Stuck::new();
        let before = std::fs::read(stuck.path(name)).ok();
        stuck.give_up_on(At::Filled, |stuck| stuck.run(first, name));
        let refused = stuck.run(later, name).unwrap_err();
        // The writer, which is not asked here, names the file in its refusal.
        assert!(refused.contains(UNENDED_WRITE) && !refused.contains(name), "{case}: {refused}");
        let title = if matches!(later, "file.exportAs" | AT_ONCE) { "Can't export" } else { "Can't save" };
        assert!(stuck.app.told.0[0].0.starts_with(title), "{case}: {:?}", stuck.app.told.0);
        let mut messages = 1;
        if later != "file.save" {
            // The writer looks up what file this path leads to.
            let folder = stuck.dir.file_name().unwrap().to_string_lossy().into_owned();
            let started = stuck.run(later, &format!("../{folder}/{name}"));
            assert_eq!(started.is_err(), later == AT_ONCE, "{case}: {started:?}");
            background::wait_all(&mut stuck.app);
            messages += 1;
        }
        let told = stuck.told();
        assert_eq!(told.iter().filter(|reason| reason.contains(UNENDED_WRITE)).count(), messages, "{case}: {told:?}");
        assert_eq!(std::fs::read(stuck.path(name)).ok(), before, "{case}");
        assert_eq!(stuck.written(), [""; 0], "{case}");
        stuck.end();
        stuck.run(later, name).unwrap();
        background::wait_all(&mut stuck.app);
        assert_eq!(stuck.written(), [name], "{case}: {}", stuck.app.ui.status);
        assert_ne!(std::fs::read(stuck.path(name)).ok(), before, "{case}");
        assert_eq!(stuck.told().len(), messages, "{case}: {:?}", stuck.told());
    }
}

/// Save As of another document to that file is refused as well, without the question about the file that is open.
#[test]
fn a_save_as_to_the_file_of_a_write_given_up_on_asks_nothing() {
    let mut stuck = Stuck::new();
    stuck.give_up_on(At::Filled, |stuck| stuck.run("file.save", OWN));
    stuck.app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let refused = stuck.run("file.saveAs", OWN);
    stuck.end();
    assert_eq!(refused, Err(UNENDED_WRITE.into()));
    assert_eq!(stuck.run("file.saveAs", OWN).unwrap()["pending"], confirm::KIND);
}

/// The Save of a document and the one before its close ask about import losses only while the document's file can be written.
#[test]
fn a_save_of_the_file_of_a_write_given_up_on_asks_nothing() {
    type Save = fn(&mut VectorcraftApp) -> Result<Value, String>;
    let saves: [(&str, Save); _] = [("Save", |app| app.run("file.save", json!({}))), ("Save before a close", io::save::save_before_close)];
    for (name, save) in saves {
        let mut stuck = Stuck::new();
        let own = stuck.path(OWN);
        let st = stuck.app.session.doc_mut().unwrap();
        st.imported_from = Some(own);
        st.import_losses = vec!["hidden layers".into()];

        assert_eq!(save(&mut stuck.app).unwrap()["pending"], confirm::KIND, "{name}");
        let question = picks::open_dialogs(&stuck.app).pop().unwrap();
        picks::cancel_dialog(&mut stuck.app, question.id);

        stuck.give_up_on(At::Filled, |stuck| {
            let r = stuck.app.run("file.save", json!({"acknowledgeLoss": true}));
            io::save::wait_for_checks(&mut stuck.app);
            r
        });
        let refused = save(&mut stuck.app);
        stuck.end();
        assert_eq!(refused, Err(UNENDED_WRITE.into()), "{name}");
        assert_eq!(stuck.written(), [""; 0], "{name}");
    }
}

/// A file that is picked for an export is refused without the questions whether to replace it and about what that loses.
/// Once the write has ended, they are asked.
#[test]
fn an_export_to_the_picked_file_of_a_write_given_up_on_asks_nothing() {
    let name = "new.pdf";
    // The save panel asks about the file that it answers, and the app about the one that a completed name leads to.
    for (picked, losses) in [("new", false), (name, true)] {
        let mut stuck = Stuck::new();
        let file = stuck.path(name);
        std::fs::write(&file, b"old").unwrap();
        stuck.give_up_on(At::Filled, |stuck| stuck.run("file.exportAs", name));
        stuck.app.services.exists = Some(Arc::new(|path: &str| Path::new(path).exists()));
        if losses {
            let st = stuck.app.session.doc_mut().unwrap();
            st.imported_from = Some(file.clone());
            st.import_losses = vec!["hidden layers".into()];
        }
        let picker = picks::scripted(&mut stuck.app);
        let ctx = stuck.app.ui_ctx.clone().unwrap();
        for ended in [false, true] {
            if ended {
                stuck.end();
            }
            io::export_pdf(&mut stuck.app, json!({})).unwrap();
            picker.answer_saved(&stuck.path(picked), None);
            picks::poll(&mut stuck.app, &ctx);
            let asks = (picks::replace_asked(&stuck.app).is_some(), confirm::asking(&stuck.app));
            assert_eq!(asks, (ended && !losses, ended && losses), "{picked}: {}", stuck.app.ui.status);
            let told = stuck.told();
            assert!(matches!(told[..], [reason] if reason.contains(UNENDED_WRITE)), "{picked}: {told:?}");
            assert!(stuck.app.told.0[0].0.starts_with("Can't export"), "{picked}: {:?}", stuck.app.told.0);
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"old", "{picked}");
    }
}

/// The refusal of a picked file says whether it was a save or an export, and comes before the file is looked up.
#[test]
fn the_picked_file_of_a_write_given_up_on_is_refused_without_a_lookup() {
    for (export, title) in [(false, "Can't save"), (true, "Can't export")] {
        let mut stuck = Stuck::new();
        stuck.give_up_on(At::Filled, |stuck| stuck.run("file.saveCopy", NEW));
        let (picked, file) = (stuck.path("new"), stuck.path(NEW));
        let mut looked = false;
        let there = || {
            looked = true;
            true
        };
        let refused = io::save::replaces_found(&mut stuck.app, &picked, &file, export, there, |_, path| Ok(path.into()));
        stuck.end();
        assert_eq!((refused, looked), (Err(UNENDED_WRITE.into()), false), "export: {export}");
        let told = &stuck.app.told.0;
        assert!(matches!(&told[..], [(message, _)] if message.starts_with(title)), "export: {export}: {told:?}");
    }
}

/// The refusal of a file picked in the Variables panel calls Export Data Sets an export and Save Variable Library a save.
#[test]
fn the_variables_panel_says_what_a_write_given_up_on_refuses() {
    for (row, title) in [("ui.variables.exportDataSets", "Can't export"), ("ui.variables.saveLibrary", "Can't save")] {
        let mut stuck = Stuck::new();
        stuck.give_up_on(At::Filled, |stuck| stuck.run("file.saveCopy", NEW));
        stuck.app.services.exists = Some(Arc::new(|path: &str| Path::new(path).exists()));
        let picker = picks::scripted(&mut stuck.app);
        let ctx = stuck.app.ui_ctx.clone().unwrap();
        crate::panels::variables::run(&mut stuck.app, row, &json!({})).unwrap().unwrap();
        picker.answer_saved(&stuck.path(NEW), None);
        picks::poll(&mut stuck.app, &ctx);
        stuck.end();
        let told = &stuck.app.told.0;
        assert!(matches!(&told[..], [(message, why)] if message.starts_with(title) && why.contains(UNENDED_WRITE)), "{row}: {told:?}");
    }
}

/// A request's export over the document's own file waits for the canceled save of that file, and is refused once the app
/// gives up on that save.
#[test]
fn an_export_is_refused_when_the_save_it_waits_for_is_given_up_on() {
    for command in ["file.exportAs", "document.exportSelection", "file.export.pdf"] {
        let mut stuck = Stuck::new();
        stuck.cancel(At::Filled, |stuck| stuck.run("file.save", OWN));
        stuck.app.now_override = Some(background::CANCEL_WAIT);
        let own = stuck.path(OWN);
        let export = |app: &mut VectorcraftApp| file_asks::as_automated(app, true, |app| app.run(command, json!({"path": own})));
        let refused = at_once(&mut stuck.app, &stuck.hold.gate, export);
        stuck.end();
        assert_eq!(refused, Err(UNENDED_WRITE.into()), "{command}");
    }
}

/// An automatic save of that file says in the status bar alone why it wrote nothing, also when the write given up on had
/// another path to the file, and when the app gives up on it while the automatic save compares the file. A later one saves
/// the document once that write has ended.
#[test]
fn an_automatic_save_follows_the_end_of_a_write_given_up_on() {
    // The canceled write and its path, whether the automatic save starts before the app gives up on that write, and whether
    // it starts.
    let rows = [("file.save", OWN, false, false), ("file.saveCopy", OWN_ELSEWHERE, false, true), ("file.exportAs", OWN, true, true)];
    for (command, name, before, starts) in rows {
        let mut stuck = Stuck::new();
        stuck.app.session.prefs.save_to_file_automatically = true;
        stuck.cancel(At::Filled, |stuck| stuck.run(command, name));
        let started = before.then(|| autosave::save_front(&mut stuck.app));
        stuck.poll_at(background::CANCEL_WAIT);
        let started = started.unwrap_or_else(|| autosave::save_front(&mut stuck.app));
        assert_eq!(started, starts, "{command}");
        io::save::wait_for_checks(&mut stuck.app);
        background::wait_all(&mut stuck.app);
        assert!(stuck.app.ui.status.contains(UNENDED_WRITE), "{command}: {}", stuck.app.ui.status);
        assert_eq!((stuck.told(), stuck.is_dirty()), (vec![], true), "{command}");
        stuck.end();
        assert!(autosave::save_front(&mut stuck.app), "{command}: {}", stuck.app.ui.status);
        io::save::wait_for_checks(&mut stuck.app);
        background::wait_all(&mut stuck.app);
        assert_eq!((stuck.written(), stuck.is_dirty()), (vec![OWN.to_string()], false), "{command}: {}", stuck.app.ui.status);
    }
}

/// The app knows the version that a write given up on left in the document's file, unless the file was written again before
/// that write ended. A person's save asks about a version that the app does not know, and a request's save refuses it. The
/// late result changes neither the document nor the status bar.
#[test]
fn a_late_write_is_not_taken_for_a_later_version_of_the_file() {
    #[derive(Clone, Copy, Debug)]
    enum Meanwhile {
        Nothing,
        SavedAgain,
        WrittenByAnotherProgram,
        Reverted,
    }
    const OTHER: &[u8] = b"another program's file";
    // The canceled write and its path, what happens before it ends, whether a request saves then, and whether that save
    // meets a version that the app does not know.
    let rows: [(&str, &str, Meanwhile, bool, bool); _] = [
        ("file.save", OWN, Meanwhile::Nothing, false, false),
        ("file.save", OWN, Meanwhile::Nothing, true, false),
        ("file.saveCopy", OWN_ELSEWHERE, Meanwhile::Nothing, false, false),
        ("file.exportAs", OWN, Meanwhile::Nothing, true, false),
        ("file.save", OWN, Meanwhile::SavedAgain, false, false),
        ("file.save", OWN, Meanwhile::SavedAgain, true, false),
        ("file.save", OWN, Meanwhile::WrittenByAnotherProgram, false, true),
        ("file.save", OWN, Meanwhile::WrittenByAnotherProgram, true, true),
        ("file.exportAs", OWN, Meanwhile::WrittenByAnotherProgram, true, true),
        ("file.save", OWN, Meanwhile::Reverted, true, false),
    ];
    for (command, name, meanwhile, automated, unknown) in rows {
        let case = format!("{command}, {meanwhile:?}, by a request: {automated}");
        let mut stuck = Stuck::new();
        let own = stuck.path(OWN);
        let first = std::fs::read(&own).unwrap();
        stuck.give_up_on(At::Replaced, |stuck| stuck.run(command, name));
        assert_ne!(std::fs::read(&own).unwrap(), first, "{case}: the write replaced the file");
        match meanwhile {
            Meanwhile::Nothing => {}
            Meanwhile::SavedAgain => {
                rect(&mut stuck.app);
                stuck.run("file.saveAs", OWN).unwrap();
                background::wait_all(&mut stuck.app);
            }
            Meanwhile::WrittenByAnotherProgram => std::fs::write(&own, OTHER).unwrap(),
            Meanwhile::Reverted => {
                std::fs::write(&own, &first).unwrap();
                stuck.app.run("file.revert", json!({"confirmed": true})).unwrap();
            }
        }
        let before = (stuck.is_dirty(), stuck.app.ui.status.clone());
        stuck.end();
        assert_eq!((stuck.is_dirty(), stuck.app.ui.status.clone()), before, "{case}");
        rect(&mut stuck.app);
        let uid = stuck.app.session.active().unwrap().uid;
        let saved = file_asks::as_automated(&mut stuck.app, automated, |app| app.run("file.save", json!({})));
        io::save::wait_for_checks(&mut stuck.app);
        background::wait_all(&mut stuck.app);
        let found = if automated { saved.is_err_and(|e| e.contains(CHANGED_ON_DISK)) } else { io::save::asks(&stuck.app, uid) };
        let keeps_other = std::fs::read(&own).unwrap() == OTHER;
        assert_eq!((found, keeps_other, stuck.is_dirty()), (unknown, unknown, unknown), "{case}: {}", stuck.app.ui.status);
    }
}

/// The app knows that version too when the save could only write in the folder and not read there, and when the writer fails
/// after it replaced the file. A late copy that took the place of another name of the document's file is not that file.
#[test]
fn a_late_write_leaves_the_app_the_version_of_the_documents_file() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    type Link = fn(&str, &str) -> std::io::Result<()>;
    /// The canceled write and its path, what makes that path another name of the document's file, whether the write replaces
    /// that file, whether it may only write, and whether its writer fails.
    type Row = (&'static str, &'static str, Option<Link>, bool, bool, bool);
    let rows: &[Row] = &[
        ("file.save", OWN, None, true, true, false),
        ("file.save", OWN, None, true, false, true),
        ("file.saveCopy", NEW, Some(|own, path| std::fs::hard_link(own, path)), false, false, false),
        #[cfg(unix)]
        ("file.saveCopy", NEW, Some(|own, path| std::os::unix::fs::symlink(own, path)), true, false, false),
    ];
    for &(command, name, link, replaces_own, write_only, fails) in rows {
        let case = format!("{command}, replaces the document's file: {replaces_own}, write only: {write_only}, fails: {fails}");
        let mut stuck = Stuck::new();
        let (own, path) = (stuck.path(OWN), stuck.path(name));
        if let Some(link) = link {
            link(&own, &path).unwrap();
        }
        let first = std::fs::read(&own).unwrap();
        let roots = AutomationRoots::new(&[], &[&stuck.dir]).unwrap().filter(|_| write_only);
        stuck.hold.fails.store(fails, SeqCst);
        stuck.give_up_on(At::Replaced, |stuck| confine(roots.as_ref(), || stuck.run(command, name)));
        assert_ne!(std::fs::read(&path).unwrap(), first, "{case}: the write replaced the file");
        assert_eq!(std::fs::read(&own).unwrap() != first, replaces_own, "{case}");
        stuck.end();
        stuck.hold.fails.store(false, SeqCst);
        rect(&mut stuck.app);
        let uid = stuck.app.session.active().unwrap().uid;
        stuck.run("file.save", OWN).unwrap();
        background::wait_all(&mut stuck.app);
        assert_eq!((io::save::asks(&stuck.app, uid), stuck.is_dirty()), (false, false), "{case}: {}", stuck.app.ui.status);
    }
}

/// A copy over the document's file with a file for each artboard, which may only write, replaced the document's file before
/// the app gave up on it. When it comes to its next file after the document was saved again, the app keeps the version of
/// that save.
#[test]
fn a_late_copy_of_several_files_leaves_the_version_of_a_later_save() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let name = "own.eps";
    let mut stuck = Stuck::with(app(Gate::default()).0);
    let own = stuck.path(name);
    stuck.app.session.execute("file.new", &json!({"width": 50, "height": 50, "artboards": 2})).unwrap();
    let save = |stuck: &mut Stuck| {
        rect(&mut stuck.app);
        stuck.app.session.execute("document.save", &json!({"path": own})).unwrap();
        io::save::engine_saves(&mut stuck.app);
        assert!(io::save::wait_for_contents(&stuck.app).is_some(), "the app knows the saved version");
        std::fs::read(&own).unwrap()
    };
    let first = save(&mut stuck);
    rect(&mut stuck.app);
    let roots = AutomationRoots::new(&[], &[&stuck.dir]).unwrap();
    let copy = json!({"path": own, "options": {"useArtboards": true}});
    stuck.give_up_on(At::Replaced, |stuck| confine(roots.as_ref(), || stuck.app.run("file.saveCopy", copy)));
    let copied = std::fs::read(&own).unwrap();
    assert_ne!(copied, first, "the copy replaced the file");
    let later = save(&mut stuck);
    assert_ne!(later, copied);
    stuck.end();
    assert_eq!(stuck.written(), [name], "the copy wrote none of its other files");
    assert_eq!(std::fs::read(&own).unwrap(), later);
    assert!(io::save::wait_for_contents(&stuck.app).is_some(), "the app knows the version of the later save");
}

/// Work that has to be done at once waits for a canceled write no longer than the app gives it.
#[test]
fn work_done_at_once_gives_up_on_a_canceled_write() {
    let mut stuck = Stuck::new();
    stuck.cancel(At::Filled, |stuck| stuck.run("file.save", OWN));
    stuck.app.now_override = Some(background::CANCEL_WAIT);
    let later = stuck.path("later.vectorcraft");
    let save = |app: &mut VectorcraftApp| background::in_foreground(app, |app| app.run("file.saveAs", json!({"path": later})));
    let saved = at_once(&mut stuck.app, &stuck.hold.gate, save).unwrap();
    assert!(saved.get("background").is_none(), "{saved}");
    assert!(Path::new(&later).is_file(), "{}", stuck.app.ui.status);
    stuck.end();
    assert!(stuck.app.background.idle());
}

/// The close of a document goes on once the app gives up on the canceled save of the document, and asks about the changes.
/// A Quit, which would cut the write short, waits until it has ended or quits without waiting.
#[test]
fn a_close_goes_on_without_a_write_given_up_on_and_a_quit_waits_for_it() {
    for (at, ends) in [At::Filled, At::Replaced].into_iter().flat_map(|at| [(at, true), (at, false)]) {
        let case = format!("{at:?}, the write ends: {ends}");
        let mut stuck = Stuck::new();
        stuck.cancel(at, |stuck| stuck.run("file.save", OWN));
        stuck.app.run("file.close", json!({})).unwrap();
        frame(&mut stuck.app);
        assert!(!asks_to_save(&stuck.app), "{case}");
        stuck.app.now_override = Some(background::CANCEL_WAIT);
        frame(&mut stuck.app);
        frame(&mut stuck.app);
        assert!(asks_to_save(&stuck.app), "{case}: {}", stuck.app.ui.status);
        answer(&mut stuck.app, CloseAnswer::DontSave);
        assert!(uids(&stuck.app).is_empty(), "{case}");
        stuck.app.run("app.quit", json!({})).unwrap();
        frame(&mut stuck.app);
        assert_eq!((prompt_message(&stuck.app).as_str(), stuck.app.quits()), ("Files are still being written.", false), "{case}");
        if ends {
            stuck.end();
            frame(&mut stuck.app);
            frame(&mut stuck.app);
        } else {
            press(&mut stuck.app, PromptChoice::Alternate);
        }
        assert!(stuck.app.quits(), "{case}");
        assert_eq!(stuck.told(), [""; 0], "{case}");
        stuck.hold.gate.open();
    }
}

/// The exports of several files.
const SEVERAL: [&str; 2] = ["file.exportForScreens", JOINT];

/// Starts the export `id`, one of [`SEVERAL`], into `folder`.
fn export_into(app: &mut VectorcraftApp, id: &str, folder: &Path) -> Result<(), String> {
    let mut params = json!({"folder": folder.to_string_lossy().replace('\\', "/")});
    if id != JOINT {
        params["formats"] = json!([{"format": "png", "scale": "1x", "suffix": ""}]);
    }
    lossy_exports::start(app, id, &params)
}

/// An export of several files that the app gives up on shows as canceled and does not hold up the next one. Once its write
/// ends, it has put none of its files in the folder.
#[test]
fn an_export_of_several_files_given_up_on_writes_none_of_them() {
    for id in SEVERAL {
        let mut stuck = Stuck::with(lossy_exports::app(true));
        let [canceled, later] = ["canceled", "later"].map(|name| stuck.dir.join(name));
        for folder in [&canceled, &later] {
            std::fs::create_dir(folder).unwrap();
        }
        stuck.give_up_on(At::Filled, |stuck| export_into(&mut stuck.app, id, &canceled));
        assert_eq!(stuck.app.ui.status, io::EXPORT_CANCELLED, "{id}");
        export_into(&mut stuck.app, id, &later).unwrap();
        background::wait_all(&mut stuck.app);
        let files = lossy_exports::files_under(&later);
        assert!(files.len() > 1, "{id}: {}", stuck.app.ui.status);
        stuck.end();
        assert_eq!(stuck.written().len(), files.len(), "{id}: {:?}", stuck.written());
        let written = lossy_exports::files_under(&canceled);
        assert!(written.is_empty(), "{id}: {written:?}");
        assert_eq!(stuck.told(), [""; 0], "{id}");
    }
}

/// Such an export writes none of its files while a write given up on can still create or replace the last one.
#[test]
fn an_export_of_several_files_is_refused_before_the_first_one() {
    for (id, at) in SEVERAL.into_iter().flat_map(|id| [(id, At::Filled), (id, At::Replaced)]) {
        let case = format!("{id}, {at:?}");
        let mut stuck = Stuck::with(lossy_exports::app(true));
        let [before, refused] = ["before", "refused"].map(|name| stuck.dir.join(name));
        std::fs::create_dir(&before).unwrap();
        export_into(&mut stuck.app, id, &before).unwrap();
        background::wait_all(&mut stuck.app);
        let mut written = stuck.written();
        assert!(written.len() > 1, "{case}: {}", stuck.app.ui.status);
        let last = lossy_exports::files_under(&before).into_iter().find(|file| file.ends_with(&written[written.len() - 1])).unwrap();
        let held = refused.join(last.strip_prefix(&before).unwrap());
        std::fs::create_dir_all(held.parent().unwrap()).unwrap();
        let mut files = Vec::new();
        if at == At::Replaced {
            let bytes = std::fs::read(last).unwrap();
            let path = held.to_string_lossy().into_owned();
            written.push(fileio::file_name(&path));
            files.push(held.clone());
            let hold = stuck.hold.clone();
            let work = move |_: background::Writer| {
                // The outer write holds the destination while the inner write puts the file in place.
                fileio::write_file_with(&path, &mut |file| {
                    hold.run(&path, |_| fileio::write_atomic(Path::new(&path), &bytes))?;
                    file.write_all(&bytes)
                })
                .map_err(|e| e.to_string())?;
                Ok(Value::Null)
            };
            stuck.give_up_on(at, |stuck| {
                let progress = fileio::progress::Progress::of_files();
                background::run_with_progress(&mut stuck.app, true, String::new(), None, Some(progress), work, |_, r| r)
            });
        } else {
            stuck.give_up_on(at, |stuck| stuck.app.run("file.exportAs", json!({"path": held})));
        }
        let path = held.to_string_lossy();
        assert!(fileio::is_unended(&path), "{case}");
        let before = std::fs::read(&held).ok();
        let questions = stuck.app.saves.replace_count;
        let started = export_into(&mut stuck.app, id, &refused);
        background::wait_all(&mut stuck.app);
        // The files of the joint export are known only once its work runs. The other export knows them before it starts.
        assert_eq!(started.is_ok(), id == JOINT, "{case}: {started:?}");
        let reasons: Vec<String> = started.err().into_iter().chain(stuck.told().into_iter().map(str::to_owned)).collect();
        assert!(matches!(&reasons[..], [reason] if reason.contains(UNENDED_WRITE)), "{case}: {reasons:?}");
        assert_eq!(stuck.app.saves.replace_count, questions, "{case}");
        assert!(confirm::open_replace_files(&stuck.app).is_none(), "{case}");
        stuck.end();
        assert_eq!(stuck.written(), written, "{case}");
        assert_eq!(lossy_exports::files_under(&refused), files, "{case}");
        assert_eq!(std::fs::read(&held).ok(), before, "{case}");
    }
}

/// An export of each artboard is refused while a write given up on can still create one of its files. The file at its path
/// only names them: a write of that one does not hold the export up.
#[test]
fn an_export_by_artboard_is_refused_for_its_own_files() {
    let export = |stuck: &mut Stuck, folder: &Path| {
        stuck.app.run("file.exportAs", json!({"path": folder.join("Art.png"), "useArtboards": true})).unwrap();
        background::wait_all(&mut stuck.app);
    };
    for refused in [false, true] {
        let mut stuck = Stuck::with(lossy_exports::app(true));
        let [before, out] = ["before", "out"].map(|name| stuck.dir.join(name));
        for folder in [&before, &out] {
            std::fs::create_dir(folder).unwrap();
        }
        export(&mut stuck, &before);
        let written = stuck.written();
        assert!(written.len() > 1 && !written.iter().any(|name| name == "Art.png"), "{written:?}, {}", stuck.app.ui.status);
        let held = out.join(if refused { written[1].as_str() } else { "Art.png" });
        stuck.give_up_on(At::Filled, |stuck| stuck.app.run("file.exportAs", json!({"path": held})));
        export(&mut stuck, &out);
        let told = stuck.told();
        assert_eq!(told.iter().filter(|reason| reason.contains(UNENDED_WRITE)).count(), usize::from(refused), "{told:?}");
        assert_eq!(told.len(), usize::from(refused), "{told:?}");
        stuck.end();
        assert_eq!(lossy_exports::files_under(&out).len(), if refused { 0 } else { written.len() }, "refused: {refused}");
    }
}

/// A recovery copy that does not end holds up no save. It holds none of the changes made after that save, which get a copy
/// of their own once it has ended.
#[test]
fn a_recovery_copy_that_does_not_end_holds_up_no_save() {
    let (open, gate) = (Gate::default(), Gate::default());
    open.open();
    let (mut app, files) = app(open);
    let (entered, stores) = sync_channel(1);
    let store = Arc::new(HeldStore { memory: MemoryStore::default(), gate: gate.clone(), entered, listed: false.into(), waiting: false.into() });
    app.session.recovery.set_store(store.clone());
    crate::recovery::set_checked(&mut app, true);
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    crate::recovery::tick(&mut app, 0.0);
    // The copy runs on a thread, and the save at once unless it waits for the copy.
    with_jobs(&mut app, Arc::new(LaterAtOnce::default()));
    assert_eq!(crate::recovery::tick(&mut app, 1e6), 1);
    stores.recv().unwrap();
    app.run("file.save", json!({"path": A})).unwrap();
    background::poll(&mut app);
    assert_eq!(written(&files), [A], "{}", app.ui.status);
    assert!(!app.session.active().unwrap().is_dirty());
    assert!(!store.listed.load(SeqCst), "the save does not look into the recovery folder");
    rect(&mut app);
    assert_eq!(crate::recovery::tick(&mut app, 2e6), 0, "the document has a copy under way");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(copies(&store.memory), 0, "{}", app.ui.status);
    assert_eq!(crate::recovery::tick(&mut app, 3e6), 1);
    background::wait_all(&mut app);
    assert_eq!(copies(&store.memory), 1, "{}", app.ui.status);
}
