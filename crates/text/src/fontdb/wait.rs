//! Whether a thread's font lookups wait for the first scan of the installed fonts.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::RecvTimeoutError;

use vectorcraft_doc::cancel::{self, Cancelled};

use super::{Catalog, FontDb};

/// How often a lookup that waits for the scan looks whether the work around it was canceled.
#[cfg(not(target_arch = "wasm32"))]
const CANCEL_CHECK: std::time::Duration = std::time::Duration::from_millis(50);
/// How many scans that fail a lookup that can be canceled waits for. After them it scans on its own
/// thread, which reports the failure as in work that can't be canceled.
#[cfg(not(target_arch = "wasm32"))]
const SCAN_TRIES: usize = 3;

thread_local! {
    /// What the guards of this thread ask for ([`FontWait::enter`]), the latest one's.
    static CURRENT: RefCell<FontWait> = const { RefCell::new(FontWait { skips: false, loading: None }) };
}

/// How font lookups on a thread treat the first scan of the installed fonts. They wait for it unless
/// a guard says otherwise ([`FontWait::enter`]). With [`FontWait::not_waiting`] they answer from the
/// fonts loaded so far until it ends, and [`FontDb::generation`] changes when it ends, so type laid
/// out meanwhile is laid out again.
#[derive(Clone, Debug, Default)]
pub struct FontWait {
    skips: bool,
    /// Set while a lookup waits for the scan.
    loading: Option<Arc<AtomicBool>>,
}

impl FontWait {
    /// What is in effect on this thread, to carry to a thread that does part of its work.
    pub fn current() -> Self {
        CURRENT.try_with(|c| c.borrow().clone()).unwrap_or_default()
    }

    /// Lookups wait for the scan.
    #[must_use]
    pub fn waiting(self) -> Self {
        Self { skips: false, ..self }
    }

    /// Lookups answer from the fonts loaded so far until the scan ends.
    #[must_use]
    pub fn not_waiting(self) -> Self {
        Self { skips: true, ..self }
    }

    /// `loading` is true while a lookup waits for the scan.
    #[must_use]
    pub fn noting(self, loading: Arc<AtomicBool>) -> Self {
        Self { loading: Some(loading), ..self }
    }

    /// Put this in effect on this thread until the guard is dropped.
    #[must_use]
    pub fn enter(self) -> FontWaitGuard {
        FontWaitGuard { before: CURRENT.with(|c| c.replace(self)), _thread: std::marker::PhantomData }
    }

    /// Run `f` with this in effect on this thread.
    pub fn run<T>(self, f: impl FnOnce() -> T) -> T {
        let _guard = self.enter();
        f()
    }
}

/// Puts back what was in effect before [`FontWait::enter`] when dropped.
pub struct FontWaitGuard {
    before: FontWait,
    /// Dropped on the thread that made it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Drop for FontWaitGuard {
    fn drop(&mut self) {
        let before = std::mem::take(&mut self.before);
        // Late in a thread's end there is nothing to put back.
        let _ = CURRENT.try_with(|c| c.replace(before));
    }
}

/// Keeps a [`FontWait`]'s `loading` true until dropped.
struct Loading(Option<Arc<AtomicBool>>);

impl Loading {
    fn begin() -> Self {
        let loading = FontWait::current().loading;
        if let Some(l) = &loading {
            l.store(true, Ordering::Release);
        }
        Self(loading)
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        if let Some(l) = &self.0 {
            l.store(false, Ordering::Release);
        }
    }
}

impl FontDb {
    /// Whether lookups on this thread answer without the installed fonts now: the thread does not
    /// wait for their first scan ([`FontWait::not_waiting`]), or its work was canceled
    /// ([`vectorcraft_doc::cancel`]), and the scan has not ended. What is made from
    /// such an answer is out of date once the scan ends ([`FontDb::generation`] changes then). The
    /// first one starts the scan unless it was started before; a scan that failed is not started
    /// again here, whoever wants the fonts then asks the catalog.
    pub fn answers_without_installed(&self) -> bool {
        if self.installed_fonts_ready() || !(CURRENT.try_with(|c| c.borrow().skips).unwrap_or(false) || cancel::is_cancelled()) {
            return false;
        }
        self.stood_in.store(true, Ordering::Release);
        self.start_first_scan();
        true
    }

    /// Start the installed fonts' first scan on a background thread, unless this did before. Does
    /// nothing on wasm.
    pub(super) fn start_first_scan(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.scan_asked.swap(true, Ordering::AcqRel) {
            self.catalog().scan_in_background();
        }
    }

    /// Whether the first scan was asked for on a background thread ([`FontDb::start_first_scan`]).
    #[cfg(all(any(test, feature = "test-fonts"), not(target_arch = "wasm32")))]
    pub(crate) fn first_scan_started(&self) -> bool {
        self.scan_asked.load(Ordering::Acquire)
    }

    /// Whether some lookup was answered without the installed fonts
    /// ([`FontDb::answers_without_installed`]) and their scan has not ended yet.
    pub fn stands_in(&self) -> bool {
        self.stood_in.load(Ordering::Acquire) && !self.installed_fonts_ready()
    }

    /// 1 once the scan that lookups did not wait for has ended, else 0: added to a count of font
    /// changes, it moves the count when the installed fonts are there. The catalog's own generation
    /// moves a moment before its fonts can be looked up.
    pub fn late_scans(&self) -> u64 {
        u64::from(self.stood_in.load(Ordering::Acquire) && self.installed_fonts_ready())
    }

    /// The catalog a lookup on this thread reads: [`FontDb::catalog`], its first scan done, or a
    /// catalog without fonts while [`FontDb::answers_without_installed`] (the loaded faces answer
    /// for the bundled fonts then).
    pub(super) fn lookup_catalog(&self) -> &Arc<Catalog> {
        if self.lacks_installed() {
            return self.no_installed.get_or_init(|| Arc::new(super::db::font_dirs_catalog(Vec::new())));
        }
        self.catalog()
    }

    /// Whether a lookup on this thread has to do without the installed fonts, once it has waited for
    /// their first scan as the thread does: [`FontDb::answers_without_installed`] now, or after its
    /// work was canceled while it waited. A lookup that keeps what it finds asks this first.
    pub(super) fn lacks_installed(&self) -> bool {
        self.answers_without_installed() || (self.wait_for_installed_or_cancel().is_err() && self.answers_without_installed())
    }

    /// [`FontDb::wait_for_installed`] until the work on this thread is canceled
    /// ([`vectorcraft_doc::cancel`]): an error then, unless the scan had ended before the call.
    pub fn wait_for_installed_or_cancel(&self) -> Result<(), Cancelled> {
        if self.installed_fonts_ready() {
            return Ok(());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if cancel::is_cancellable() {
            let _loading = Loading::begin();
            for _ in 0..SCAN_TRIES {
                if self.installed_fonts_ready() {
                    break;
                }
                self.wait_for_scan_or_cancel()?;
            }
        }
        self.wait_for_installed();
        Ok(())
    }

    /// Wait until the first scan ends, on a thread of its own, or fails.
    #[cfg(not(target_arch = "wasm32"))]
    fn wait_for_scan_or_cancel(&self) -> Result<(), Cancelled> {
        cancel::check()?;
        let (ended, end) = std::sync::mpsc::channel();
        let failed = ended.clone();
        let catalog = self.catalog();
        // Asked for before the scan starts, so that its end is not missed. A caller that was
        // canceled no longer listens.
        catalog.notify_when_ready(move || {
            let _ = ended.send(());
        });
        catalog.notify_scan_failure(move || {
            let _ = failed.send(());
        });
        // The first scan, or another one after a scan that failed.
        self.start_first_scan();
        catalog.scan_in_background();
        while end.recv_timeout(CANCEL_CHECK) == Err(RecvTimeoutError::Timeout) {
            cancel::check()?;
        }
        cancel::check()
    }

    /// Wait for the installed fonts' first scan, whatever this thread's [`FontWait`] says of its
    /// lookups. Returns at once when it has ended, and on wasm.
    pub fn wait_for_installed(&self) {
        if !self.installed_fonts_ready() {
            let _loading = Loading::begin();
            let _ = self.catalog().families();
        }
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::super::with_deep_stack;
    use super::*;
    use crate::test_fonts::{HeldScan, held_scan_telling, named_copy};

    const FAMILY: &str = "Heldscan Sans";
    const POSTSCRIPT: &str = "HeldscanSans-Regular";

    /// A database whose one installed font, [`FAMILY`], is found when the scan is let go.
    fn held(name: &str) -> (FontDb, HeldScan) {
        held_telling(name, || {})
    }

    /// [`held`], which calls `started` when a scan starts.
    fn held_telling(name: &str, started: impl Fn() + Send + Sync + 'static) -> (FontDb, HeldScan) {
        let dir = std::env::temp_dir().join(format!("vc-font-wait-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Held.ttf"), named_copy(true, (FAMILY, "Regular", "Version 1.000", POSTSCRIPT)).unwrap()).unwrap();
        held_scan_telling(vec![dir], started)
    }

    /// What lookups answer before the scan ends is not kept as the answer after it. A lookup that
    /// waited would find the installed font here.
    #[test]
    fn lookups_that_do_not_wait_answer_from_the_loaded_fonts_until_the_scan_ends() {
        let (db, held) = held("answers");
        let canonical = |db: &FontDb| db.canonical(POSTSCRIPT, "Regular");
        let generation = db.generation();
        FontWait::default().not_waiting().run(|| {
            assert!(db.answers_without_installed() && db.stands_in());
            assert!(!db.has_family(FAMILY));
            assert_eq!(canonical(&db), (POSTSCRIPT.to_string(), "Regular".to_string()), "an unknown name stays as it is");
            assert_eq!(db.by_postscript_name(POSTSCRIPT), None);
            let face = db.face_version(FAMILY, "Regular", Some("Version 2.000")).expect("a loaded font stands in");
            assert_ne!(face.family, FAMILY);
            assert!(db.fallback_for('\u{10FFF0}', 0).is_none());
            assert_eq!(db.generation(), generation, "nothing has changed yet");
        });
        assert_ne!(db.generation(), generation, "a thread that waits doesn't take what was made without the installed fonts");
        assert!(db.version_scanned.read().unwrap().is_empty() && db.sys.lock().unwrap().misses.is_empty(), "no family or character is given up");
        drop(held);
        db.ensure_catalog();
        FontWait::default().not_waiting().run(|| {
            assert!(!db.answers_without_installed() && !db.stands_in());
            assert_ne!(db.generation(), generation, "type laid out before is laid out again");
            assert_eq!(canonical(&db), (FAMILY.to_string(), "Regular".to_string()));
            assert_eq!(db.face(FAMILY, "Regular").unwrap().family, FAMILY);
        });
    }

    /// An installed font can have the name too, which isn't known before the scan ends.
    #[test]
    fn faces_found_without_the_installed_fonts_are_not_all_the_faces_of_a_name() {
        let (db, held) = held("candidates");
        assert_eq!(db.add_font(named_copy(false, ("Heldscan Copy", "Regular", "Version 1.000", POSTSCRIPT)).unwrap()), 1);
        let found = || FontWait::default().not_waiting().run(|| db.postscript_candidates(POSTSCRIPT));
        let families = |found: &super::super::PostscriptCandidates| found.faces().iter().map(|f| f.family.clone()).collect::<Vec<_>>();
        let early = found();
        assert_eq!(families(&early), ["Heldscan Copy"]);
        assert!(!early.is_complete(&db));
        drop(held);
        db.ensure_catalog();
        let late = found();
        assert_eq!(families(&late), ["Heldscan Copy", FAMILY]);
        assert!(late.is_complete(&db));
    }

    /// Drawing type looks fonts up all the time: that must not run a scan that keeps failing over and
    /// over.
    #[test]
    fn lookups_that_do_not_wait_leave_a_failed_scan_alone() {
        let (_release, held) = std::sync::mpsc::channel::<()>();
        let (first, held) = (AtomicBool::new(true), std::sync::Mutex::new(held));
        let db: &'static FontDb = Box::leak(Box::new(FontDb::with_font_dirs_and_lister(
            Vec::new(),
            Arc::new(move || {
                // A second scan stays under way until the test ends.
                if !first.swap(false, Ordering::AcqRel) {
                    let _ = held.lock().unwrap().recv();
                }
                panic!("this scan fails, as the test wants")
            }),
        )));
        let look_up = move || FontWait::default().not_waiting().run(|| db.answers_without_installed());
        // Each scan under way holds the catalog, from before its thread starts.
        let holders = Arc::strong_count(db.catalog());
        let (tell, told) = std::sync::mpsc::channel();
        db.catalog().notify_scan_failure(move || {
            // The scan that failed holds the catalog here, and another could start.
            let answers = look_up() && look_up();
            let _ = tell.send((answers, Arc::strong_count(db.catalog())));
        });
        assert!(look_up(), "the first lookup starts the scan");
        assert_eq!(told.recv(), Ok((true, holders + 1)), "a lookup started another scan");
    }

    /// A font a document uses from a file of its own is there whether or not the installed ones are.
    #[test]
    fn lookups_that_do_not_wait_find_the_fonts_documents_use_from_their_own_files() {
        const OWN: &str = "Heldscan Own Sans";
        const OWN_POSTSCRIPT: &str = "HeldscanOwnSans-Regular";
        let (db, _held) = held("documents");
        let file = std::env::temp_dir().join(format!("vc-font-wait-{}-own.ttf", std::process::id()));
        std::fs::write(&file, named_copy(true, (OWN, "Regular", "Version 1.000", OWN_POSTSCRIPT)).unwrap()).unwrap();
        FontWait::default().not_waiting().run(|| {
            assert!(!db.has_family(OWN));
            assert!(db.use_document_fonts(1, db.read_unloaded_file(&file, u64::MAX).faces));
            assert!(db.has_family(OWN));
            assert_eq!(db.canonical(OWN_POSTSCRIPT, "Regular"), (OWN.to_string(), "Regular".to_string()));
            assert_eq!(db.face(OWN, "Regular").unwrap().family, OWN);
            assert!(db.answers_without_installed(), "a lookup waited for the scan");
        });
        let _ = std::fs::remove_file(&file);
    }

    /// Tells the test that the lookup's thread ended, when it panicked too.
    struct Ended(std::sync::mpsc::Sender<&'static str>);

    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.send("the lookup ended");
        }
    }

    #[test]
    fn a_lookup_that_waits_says_so_while_it_does() {
        let (tell, told) = std::sync::mpsc::channel();
        let scan = tell.clone();
        let (db, held) = held_telling("waits", move || {
            let _ = scan.send("the scan started");
        });
        let loading = Arc::new(AtomicBool::new(false));
        std::thread::scope(|threads| {
            let wait = FontWait::default().noting(loading.clone());
            let db = &db;
            let found = threads.spawn(move || {
                let _ended = Ended(tell);
                wait.run(|| db.has_family(FAMILY))
            });
            // The lookup starts the scan, once it has said that it waits.
            assert_eq!(told.recv(), Ok("the scan started"), "the lookup didn't wait for the scan");
            assert!(loading.load(Ordering::Acquire), "the lookup doesn't say that it waits");
            drop(held);
            assert!(found.join().unwrap());
        });
        assert!(!loading.load(Ordering::Acquire));
    }

    /// Work canceled while a lookup waits for the scan goes on without the installed fonts, and
    /// nothing it finds that way is kept. Each lookup here is the one that waits, on a database of its
    /// own, so that what it does after the cancel is seen.
    #[test]
    fn a_canceled_lookup_stops_waiting_and_keeps_nothing() {
        type Lookup = fn(&FontDb);
        let lookups: [(&str, Lookup); 6] = [
            ("canceled-name", |db| assert_eq!(db.canonical(POSTSCRIPT, "Regular").0, POSTSCRIPT)),
            ("canceled-family", |db| assert!(!db.has_family(FAMILY))),
            ("canceled-versions", |db| db.load_family_files(FAMILY)),
            ("canceled-character", |db| assert!(!db.system_fallback('\u{10FFF0}'))),
            ("canceled-shaping", |db| assert!(!db.search_installed('\u{915}', &|_| true, Some(unicode_script::Script::Devanagari)))),
            ("canceled-candidates", |db| assert!(!db.postscript_candidates(POSTSCRIPT).is_complete(db))),
        ];
        for (name, look_up) in lookups {
            let (tell, told) = std::sync::mpsc::channel();
            let scan = tell.clone();
            let (db, held) = held_telling(name, move || {
                let _ = scan.send("the scan started");
            });
            let before = db.generation();
            let token = cancel::CancelToken::new();
            let loading = Arc::new(AtomicBool::new(false));
            let held = std::thread::scope(|threads| {
                // A timeout drops the scan hold before the scope joins the lookup.
                let held = held;
                let wait = FontWait::default().noting(loading.clone());
                let (db, token) = (&db, &token);
                let found = threads.spawn(move || {
                    let _ended = Ended(tell);
                    wait.run(|| cancel::scope(token, None, || look_up(db)));
                });
                assert_eq!(told.recv(), Ok("the scan started"), "{name}");
                assert!(loading.load(Ordering::Acquire), "{name} doesn't say that it waits");
                token.cancel();
                assert_eq!(told.recv_timeout(std::time::Duration::from_secs(10)), Ok("the lookup ended"), "{name}");
                found.join().unwrap();
                held
            });
            assert!(!db.installed_fonts_ready() && !loading.load(Ordering::Acquire), "{name}");
            assert!(db.version_scanned.read().unwrap().is_empty() && db.sys.lock().unwrap().misses.is_empty(), "{name}: a font is given up");
            let unshaped = {
                let sys = db.sys.lock().unwrap();
                (sys.unshaped_scripts.len(), sys.unshaped.len(), sys.shaping_searches)
            };
            assert_eq!(unshaped, (0, 0, 0), "{name}: a shaping face is given up");
            assert!(db.canonical_cache.lock().unwrap().is_empty(), "{name}: a name is kept");
            drop(held);
            assert_eq!(db.canonical(POSTSCRIPT, "Regular"), (FAMILY.to_string(), "Regular".to_string()), "{name}");
            assert_ne!(db.generation(), before, "{name}: type laid out before is laid out again");
        }
    }

    /// Work that can be canceled, and is not, finds the installed fonts, also when the scan it waits
    /// for fails.
    #[test]
    fn a_lookup_that_can_be_canceled_finds_the_installed_fonts() {
        for fails in [false, true] {
            let dir = std::env::temp_dir().join(format!("vc-font-wait-{}-cancelable-{fails}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("Held.ttf"), named_copy(true, (FAMILY, "Regular", "Version 1.000", POSTSCRIPT)).unwrap()).unwrap();
            let first = AtomicBool::new(fails);
            let db = FontDb::with_font_dirs_and_lister(
                vec![dir.clone()],
                Arc::new(move || {
                    assert!(!first.swap(false, Ordering::AcqRel), "this scan fails, as the test wants");
                    Vec::new()
                }),
            );
            let found = cancel::scope(&cancel::CancelToken::new(), None, || db.has_family(FAMILY));
            assert!(found, "the first scan fails: {fails}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_guard_reaches_the_deep_stack_thread_and_ends_when_dropped() {
        let (db, _held) = held("guards");
        let skips = || db.answers_without_installed();
        FontWait::default().not_waiting().run(|| {
            assert!(with_deep_stack(skips), "carried to the thread with the deep stack");
            assert!(!FontWait::current().waiting().run(skips), "the inner guard's");
            assert!(skips(), "the outer guard's again");
        });
        assert!(!skips(), "threads wait unless a guard says otherwise");
    }
}
