//! A run as its host functions see it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_js::{Data, HostError};

use super::limits::{
    GROWTH_BYTES, GROWTH_OBJECTS, KEPT_MAP_BYTES, MAX_BRIDGE_BYTES, MAX_CONTINUES, MAX_ENGINE_CODE, MAX_HOST_CALLS, MAX_WRITTEN, SLICE_HOST_CALLS,
    SLOWEST_COMMANDS, UPDATE_INTERVAL,
};
use super::{actions, console, dialogs, dollar, files, include, palettes};

/// The counters and the state a script's host functions share, without the session and the object
/// model, which the engine keeps beside it.
pub struct Host {
    /// Adds a line, cut or not, to the console of the run's session.
    pub session_console: Box<dyn Fn(console::ConsoleLine, bool)>,
    /// Set to end the slice.
    pub pause: Rc<Cell<bool>>,
    /// The run is sliced by frames, so the person at the computer can be asked to continue.
    pub framed: bool,
    /// The host calls of the run, at most [`MAX_HOST_CALLS`].
    pub calls: Cell<u64>,
    /// The host calls since the slice started.
    pub calls_this_slice: Cell<u32>,
    /// The objects the run's commands added to the documents.
    pub objects: Cell<u64>,
    /// The bytes the run's commands added to the documents.
    pub bytes_kept: Cell<u64>,
    /// The bytes that crossed between the script and its host functions.
    pub bridge: Cell<u64>,
    /// The objects the run may add before the person is asked or the run ends.
    pub allowance_objects: Cell<u64>,
    /// The same for the bytes.
    pub allowance_bytes: Cell<u64>,
    /// How often the person let the run go on past its allowance.
    pub continues: Cell<u32>,
    /// Past the growth allowance, waiting for the person's answer.
    pub waiting: Cell<bool>,
    /// The entries of `vc.log`.
    pub log: RefCell<Vec<Value>>,
    /// Their size in bytes.
    pub log_bytes: Cell<usize>,
    /// The files the run wrote.
    pub written: RefCell<Written>,
    /// A command ran a Copy or Cut (the session's count of copies), also inside a batch or an
    /// action, and the run kept it.
    pub copied: Cell<bool>,
    /// The SVG of what the run's last kept Copy or Cut put on the clipboard would name a linked
    /// image's file outside the read roots the run came in, decided when the Copy or Cut ran.
    pub copy_svg_refused: Cell<bool>,
    /// The run's number in its session, and the script's name, which its console lines carry.
    pub run: u64,
    pub name: Arc<str>,
    /// The run's own output and error, for its report.
    pub console: RefCell<console::Console>,
    /// The line `$.write` has not ended yet.
    pub pending: RefCell<console::Pending>,
    pub counts: Counts,
    /// Each command `vc.run` ran: its calls, its total time and its longest call, in nanoseconds.
    pub commands: RefCell<HashMap<&'static str, (u64, u128, u128)>>,
    /// The time the run's slices took, in nanoseconds.
    pub run_nanos: Cell<u128>,
    /// `alert`, `confirm` and `prompt`: their answers and the list the report gives.
    pub dialogs: dialogs::Dialogs,
    /// The files the run reads: its includes and `$.evalFile`'s.
    pub files: RefCell<include::Files>,
    /// What `File` and `Folder` have open and have read.
    pub disk: RefCell<files::Disk>,
    /// Where the lines of the script's expanded source came from.
    pub script_map: RefCell<include::SourceMap>,
    /// The same for each source `$.evalFile` gave, in order.
    pub eval_maps: RefCell<Vec<include::SourceMap>>,
    /// The module key ([`include::Files::module`]) of each of [`Host::eval_maps`] that is a
    /// module's, by its index there.
    pub module_maps: RefCell<HashMap<usize, String>>,
    /// The file, line and column of each error `$.evalFile` raised for a file it could not run, in
    /// order: the error's mark ([`HostError::Marked`]) is its index.
    pub eval_failures: RefCell<Vec<(Arc<str>, u32, u32)>>,
    /// The realm's tag for the script ([`vectorcraft_js::Realm::script_tag`]) once the run has
    /// started it, and [`vectorcraft_js::UNKNOWN_SOURCE`] before or when the script did not compile.
    pub script_tag: Cell<u32>,
    /// The run's name as its report gives it, which [`Host::name`] shortens for console lines.
    pub report_name: Arc<str>,
    /// The source maps the engine of the code running now kept from its earlier runs; `None` for a
    /// realm that is not a named engine's.
    pub kept_maps: RefCell<Option<Rc<RefCell<KeptMaps>>>>,
    /// When the run started, where the platform has a clock.
    pub started: Option<std::time::Instant>,
    /// The time since [`Host::started`] at which a `$.sleep` ends.
    pub wake_at: Cell<Option<std::time::Duration>>,
    /// The time since [`Host::started`] at which a ScriptUI `update()` last ended the slice.
    pub drawn_at: Cell<Option<std::time::Duration>>,
    /// Set while a host function runs where the run can stop at the call
    /// ([`vectorcraft_js::Realm::wait_flag`]).
    pub can_wait: Rc<Cell<bool>>,
    /// What the last `#strict` line of the file `$.evalFile` last gave set (`None` without one).
    pub eval_strict: Cell<Option<bool>>,
    /// The values of `$` that belong to the run.
    pub dollar: dollar::RunState,
    /// The run's `args`, which `vc.args` gives, and their size as `vc.args` charges it.
    pub args: RefCell<(Data, u64)>,
    /// The named engine of the code running now: the run's own, or the one a call to an imported
    /// function runs in ([`Host::enter_engine`]). `None` for a new realm.
    pub engine: RefCell<Option<String>>,
    /// The script file the run was read from; `None` for a script given as text.
    pub file: Option<String>,
    /// For the run of a palette's handler, the palette's id and the event, until the palette takes
    /// it ([`palettes`]).
    pub palette_event: RefCell<Option<palettes::Queued>>,
    /// The actions `app.doScript` can play.
    pub actions: Vec<actions::Playable>,
    /// While a palette's `update()` gives a waiting event to its palette, the actions of the run
    /// that showed that palette, which `app.doScript` plays in place of [`Host::actions`]. A
    /// palette's `paletteTake` sets them and its `palettePending` clears them. An engine that an
    /// imported function runs in starts with its caller's, which the caller has back after the call.
    pub palette_actions: RefCell<Option<Rc<Vec<actions::Playable>>>>,
}

/// What [`Host::enter_engine`] put aside: the engine whose code ran before the call, the source
/// maps of that code and the actions of the palette event it handles.
pub struct EngineView {
    engine: Option<String>,
    kept_maps: Option<Rc<RefCell<KeptMaps>>>,
    script_map: include::SourceMap,
    eval_maps: Vec<include::SourceMap>,
    module_maps: HashMap<usize, String>,
    script_tag: u32,
    palette_actions: Option<Rc<Vec<actions::Playable>>>,
}

/// The files a run wrote, as its report names them: at most [`MAX_WRITTEN`], each once, in the
/// order they were first written, and whether it wrote more.
#[derive(Default)]
pub struct Written {
    pub paths: Vec<String>,
    pub seen: std::collections::HashSet<String>,
    pub more: bool,
}

impl Written {
    pub fn add(&mut self, path: String) {
        if self.seen.contains(&path) {
            return;
        }
        if self.paths.len() >= MAX_WRITTEN {
            self.more = true;
            return;
        }
        self.seen.insert(path.clone());
        self.paths.push(path);
    }
}

/// The run a script's host functions act for. A named engine keeps its functions between runs, so
/// they find the run through this link, which holds the run's [`Host`] only while the run goes on.
pub type Link = Rc<RefCell<Option<Rc<Host>>>>;

/// The host of the run `link` holds, or an error when no run holds it.
pub fn current(link: &Link) -> std::result::Result<Rc<Host>, HostError> {
    link.borrow().clone().ok_or_else(|| HostError::Error(NO_RUN.to_string()))
}

/// A source map an engine kept from an earlier run: the realm's tag for the source
/// ([`vectorcraft_js::Realm::error_tag`]), the map, and for the run's own script, that run's name, which stands for
/// a script given as text.
pub struct KeptMap {
    pub tag: u32,
    pub map: include::SourceMap,
    pub script: Option<Arc<str>>,
    pub bytes: usize,
}

/// The source maps a named engine kept from its earlier runs, by tag, oldest first, in at most
/// [`KEPT_MAP_BYTES`]: the oldest go first to make room, and a map larger than that is not kept.
#[derive(Default)]
pub struct KeptMaps {
    pub maps: std::collections::VecDeque<KeptMap>,
    pub bytes: usize,
    /// The SHA-256 of each source the engine's runs compiled (their scripts and what they
    /// evaluated), at most [`MAX_ENGINE_CODE`], and whether there were more: a later run's kept file
    /// grants are in force only for code they were kept for ([`files::Disk`]).
    pub code: std::collections::BTreeSet<String>,
    pub code_full: bool,
}

impl KeptMaps {
    /// Adds the sources `code` (and whether a run had more than it counted) to the engine's code.
    pub fn keep_code(&mut self, (code, more): (Vec<String>, bool)) {
        self.code_full |= more;
        for hash in code {
            if self.code.len() >= MAX_ENGINE_CODE && !self.code.contains(&hash) {
                self.code_full = true;
            } else {
                self.code.insert(hash);
            }
        }
    }

    pub fn keep(&mut self, tag: u32, map: include::SourceMap, script: Option<Arc<str>>) {
        let bytes = map.bytes() + script.as_ref().map_or(0, |s| s.len());
        let limit = kept_map_bytes();
        if bytes > limit || self.maps.back().is_some_and(|m| m.tag >= tag) {
            return;
        }
        while self.bytes + bytes > limit {
            let Some(old) = self.maps.pop_front() else { break };
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.maps.push_back(KeptMap { tag, map, script, bytes });
    }

    pub fn get(&self, tag: u32) -> Option<&KeptMap> {
        self.maps.binary_search_by_key(&tag, |m| m.tag).ok().and_then(|i| self.maps.get(i))
    }
}

/// The bytes of source maps a named engine keeps.
pub fn kept_map_bytes() -> usize {
    #[cfg(any(test, feature = "test-access"))]
    if let Some(n) = TEST_KEPT_MAP_BYTES.with(Cell::get) {
        return n;
    }
    KEPT_MAP_BYTES
}

/// A run's host calls by kind, as its report gives them in `hostCallCounts`.
#[derive(Default)]
pub struct Counts {
    pub vc_run: Cell<u64>,
    pub document_reads: Cell<u64>,
    pub command_list_reads: Cell<u64>,
    pub vc_log: Cell<u64>,
    pub console_writes: Cell<u64>,
    /// Calls of `File` and `Folder` that reach the host ([`files`]).
    pub file_calls: Cell<u64>,
    /// `execute` calls, which open nothing.
    pub file_executes: Cell<u64>,
}

impl Counts {
    pub fn json(&self) -> Value {
        json!({
            "vcRun": self.vc_run.get(),
            "documentReads": self.document_reads.get(),
            "commandListReads": self.command_list_reads.get(),
            "vcLog": self.vc_log.get(),
            "consoleWrites": self.console_writes.get(),
            "fileCalls": self.file_calls.get(),
            "fileExecutes": self.file_executes.get(),
        })
    }
}

pub fn bump(c: &Cell<u64>) {
    c.set(c.get().saturating_add(1));
}

/// Now, where the platform has a clock (not in a wasm build).
pub fn clock() -> Option<std::time::Instant> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(std::time::Instant::now())
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// Whole milliseconds, rounded down.
pub fn millis(nanos: u128) -> u64 {
    u64::try_from(nanos / 1_000_000).unwrap_or(u64::MAX)
}

/// The [`SLOWEST_COMMANDS`] commands of `times` that took longest in all, longest first and then by
/// id.
pub fn slowest(times: &HashMap<&'static str, (u64, u128, u128)>) -> Vec<console::Slow> {
    let mut all: Vec<(&&str, &(u64, u128, u128))> = times.iter().collect();
    all.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(b.0)));
    all.into_iter()
        .take(SLOWEST_COMMANDS)
        .map(|(id, &(calls, total, max))| console::Slow { id: (*id).to_string(), calls, total_ms: millis(total), max_ms: millis(max) })
        .collect()
}

impl Host {
    /// Gives the named engine of the run the source maps of the code the run compiled: its script
    /// and each file `$.evalFile` gave. A run that never started its script compiled nothing.
    pub fn keep_maps(&self) {
        let (Some(kept), tag) = (&*self.kept_maps.borrow(), self.script_tag.get()) else { return };
        if tag == vectorcraft_js::UNKNOWN_SOURCE {
            return;
        }
        let mut kept = kept.borrow_mut();
        kept.keep_code(self.disk.borrow().code());
        kept.keep(tag, std::mem::take(&mut *self.script_map.borrow_mut()), Some(self.report_name.clone()));
        self.keep_eval_maps(&mut kept, tag);
    }

    /// Has the host functions act for the code of the named engine `engine`, whose earlier code has
    /// the source maps `maps`, until [`Host::leave_engine`] gets what this gives.
    pub fn enter_engine(&self, engine: &str, maps: Rc<RefCell<KeptMaps>>) -> EngineView {
        EngineView {
            engine: self.engine.replace(Some(engine.to_string())),
            kept_maps: self.kept_maps.replace(Some(maps)),
            script_map: self.script_map.take(),
            eval_maps: self.eval_maps.take(),
            module_maps: self.module_maps.take(),
            script_tag: self.script_tag.replace(vectorcraft_js::UNKNOWN_SOURCE),
            palette_actions: self.palette_actions.borrow().clone(),
        }
    }

    /// Ends what [`Host::enter_engine`] began. The engine keeps the source maps of the files
    /// `$.evalFile` gave its code meanwhile.
    pub fn leave_engine(&self, view: EngineView) {
        let tag = self.script_tag.replace(view.script_tag);
        if let Some(kept) = self.kept_maps.replace(view.kept_maps)
            && tag != vectorcraft_js::UNKNOWN_SOURCE
        {
            self.keep_eval_maps(&mut kept.borrow_mut(), tag);
        }
        self.engine.replace(view.engine);
        self.script_map.replace(view.script_map);
        self.eval_maps.replace(view.eval_maps);
        self.module_maps.replace(view.module_maps);
        self.palette_actions.replace(view.palette_actions);
    }

    /// Gives `kept` the source maps of the files `$.evalFile` gave the code whose script has `tag`.
    fn keep_eval_maps(&self, kept: &mut KeptMaps, tag: u32) {
        for (n, map) in std::mem::take(&mut *self.eval_maps.borrow_mut()).into_iter().enumerate() {
            match u32::try_from(n + 1).ok().and_then(|n| tag.checked_add(n)).filter(|t| *t != vectorcraft_js::UNKNOWN_SOURCE) {
                Some(t) => kept.keep(t, map, None),
                None => break,
            }
        }
    }

    /// The file and line that line `line` of the source with tag `tag` came from, as `$.line` and
    /// `$.stack` give them: the run's script, a file it included or a file `$.evalFile` gave, in
    /// this run or in an earlier run of its named engine, with the run's name standing for a script
    /// given as text. Code that `eval` or `Function` compiled has no map and keeps its own line,
    /// named `[eval]`; code whose map is gone, such as one the named engine let go to stay within
    /// [`KEPT_MAP_BYTES`], is at line 0 of `[unknown]`.
    pub fn source_place(&self, tag: u32, line: u32) -> (String, u32) {
        if tag == vectorcraft_js::UNKNOWN_SOURCE {
            return ("[eval]".to_string(), line);
        }
        let named = |map: &include::SourceMap, script: Option<&Arc<str>>| {
            let (index, file, line, _) = map.locate(line, 1);
            match script {
                Some(name) if index == 0 && file.is_empty() => (name.to_string(), line),
                _ => (file.to_string(), line),
            }
        };
        let script = self.script_tag.get();
        let placed = match tag.checked_sub(script).filter(|_| script != vectorcraft_js::UNKNOWN_SOURCE) {
            Some(0) => self.script_map.try_borrow().ok().map(|m| named(&m, Some(&self.report_name))),
            Some(n) => self.eval_maps.try_borrow().ok().and_then(|maps| maps.get(n as usize - 1).map(|m| named(m, None))),
            None => {
                let kept = self.kept_maps.borrow();
                kept.as_ref().and_then(|k| k.try_borrow().ok()).and_then(|k| k.get(tag).map(|kept| named(&kept.map, kept.script.as_ref())))
            }
        };
        placed.unwrap_or_else(|| ("[unknown]".to_string(), 0))
    }

    /// `$.fileName` read by the code at `site`: the file that code is in, by the source map of the
    /// source it came from (this run's script, a file `$.evalFile` gave, or code an earlier run of
    /// the named engine compiled), so a function keeps the file it was defined in. Code from a file
    /// `#include` inserted is in that file. A script given as text has no name, and neither has
    /// code whose map the named engine no longer keeps. Code that `eval` or `Function` compiled has
    /// no map, and is given the file being run now.
    pub fn file_name_at(&self, site: vectorcraft_js::CallSite) -> String {
        let name = |m: &include::SourceMap| m.locate(site.line, site.column).1.to_string();
        let tag = site.source;
        if tag == vectorcraft_js::UNKNOWN_SOURCE {
            return self.files.borrow().file_name();
        }
        let script = self.script_tag.get();
        match tag.checked_sub(script).filter(|_| script != vectorcraft_js::UNKNOWN_SOURCE) {
            Some(0) => name(&self.script_map.borrow()),
            Some(n) => self.eval_maps.borrow().get(n as usize - 1).map(name).unwrap_or_default(),
            None => {
                let maps = self.kept_maps.borrow();
                let kept = maps.as_ref().map(|k| k.borrow());
                kept.as_ref().and_then(|k| k.get(tag)).map(|k| name(&k.map)).unwrap_or_default()
            }
        }
    }

    /// The folder of the module whose source has `tag`, when it is a module of a module run: the
    /// script itself or a module it imported (not a file `$.evalFile` gave, or code from another
    /// run).
    pub fn module_dir_at(&self, tag: u32) -> Option<std::path::PathBuf> {
        let script = self.script_tag.get();
        if tag == vectorcraft_js::UNKNOWN_SOURCE || script == vectorcraft_js::UNKNOWN_SOURCE {
            return None;
        }
        let n = tag.checked_sub(script)?;
        if n == 0 {
            return self.files.borrow().entry_module_dir();
        }
        let key = self.module_maps.borrow().get(&(n as usize - 1)).cloned()?;
        self.files.borrow().module_dir(&key)
    }

    /// Adds a line to the run's console and, during a slice, to the session's.
    pub fn line(&self, entry: console::Entry, cut: bool) {
        let line = console::ConsoleLine { run: self.run, name: self.name.clone(), entry };
        (self.session_console)(line.clone(), cut);
        self.console.borrow_mut().push(line, cut);
    }

    /// `$.write` and `$.writeln`: `text`, then with `end` a line break.
    pub fn write(&self, text: &str, end: bool) {
        let mut pending = self.pending.borrow_mut();
        pending.write(text, |line, cut| self.line(console::Entry::Output(line), cut));
        if end {
            pending.end_line(|line, cut| self.line(console::Entry::Output(line), cut));
        }
    }

    /// The time since the run started; none without a clock.
    pub fn elapsed(&self) -> Option<std::time::Duration> {
        #[cfg(any(test, feature = "test-access"))]
        if TEST_NO_CLOCK.with(Cell::get) {
            return None;
        }
        #[cfg(any(test, feature = "test-access"))]
        if let Some(d) = TEST_ELAPSED.with(Cell::get) {
            return Some(d);
        }
        self.started.map(|s| s.elapsed())
    }

    /// `$.sleep`: ends the slice, and the run does not go on until `d` has passed. Without a clock
    /// it does not wait. A getter, a conversion, a built-in's callback or a file `$.evalFile` runs
    /// cannot stop at the call, so a wait there is an error, with or without a clock.
    pub fn sleep(&self, d: std::time::Duration) -> std::result::Result<(), HostError> {
        if d.is_zero() {
            return Ok(());
        }
        if !self.can_wait.get() {
            return Err(HostError::Error(
                "$.sleep: a run cannot wait inside a callback of a built-in function, a getter, a conversion or a file $.evalFile runs; call it from the script's own code"
                    .into(),
            ));
        }
        if let Some(now) = self.elapsed() {
            self.wake_at.set(Some(now.saturating_add(d)));
            self.pause.set(true);
        }
        Ok(())
    }

    /// A palette's `update()` in the script's own code: in the app, ends the slice so the palette is
    /// drawn as the script left it, at most once per [`UPDATE_INTERVAL`] of the run's time. →
    /// whether it does, and the palette's controls are to be given now. Without a clock (the web
    /// build), and in a run with nobody to draw for, the palette is drawn when the slice or the run
    /// ends for another reason.
    pub fn update_drawn(&self) -> bool {
        if !self.framed {
            return false;
        }
        let Some(now) = self.elapsed() else { return false };
        if self.drawn_at.get().is_some_and(|t| now.saturating_sub(t) < UPDATE_INTERVAL) {
            return false;
        }
        self.drawn_at.set(Some(now));
        self.pause.set(true);
        true
    }

    /// The time left of a `$.sleep`, or none when the run is not asleep.
    pub fn asleep(&self) -> Option<std::time::Duration> {
        let wake = self.wake_at.get()?;
        let left = self.elapsed().map_or(std::time::Duration::ZERO, |now| wake.saturating_sub(now));
        if left.is_zero() {
            self.wake_at.set(None);
            return None;
        }
        Some(left)
    }

    /// Adds `paths`, files the script's `File` and `Folder` objects wrote, to the report's `written`.
    pub fn note_written(&self, paths: Vec<String>) {
        let mut written = self.written.borrow_mut();
        for path in paths {
            written.add(path);
        }
    }

    /// Adds `writtenMore: true` to `report` when the run wrote more files than its `written` names.
    pub fn more_written(&self, report: &mut Value) {
        if self.written.borrow().more
            && let Some(o) = report.as_object_mut()
        {
            o.insert("writtenMore".into(), json!(true));
        }
    }

    /// Writes the files the script left open and adds every file written to the report's `written`.
    /// → the files it could not write.
    pub fn flush_files(&self) -> Vec<String> {
        let mut disk = self.disk.borrow_mut();
        let failed = disk.flush_all();
        disk.record_code();
        let paths = disk.take_written();
        drop(disk);
        self.note_written(paths);
        failed
    }

    /// Ends the file writes of a run that failed or was stopped: the files it left open are written,
    /// and the getters read to show its palettes write none ([`files::Disk::end_all_writes`]). The
    /// run fails already, so a file it could not write is left out of `written`.
    pub fn end_files(&self) {
        let _ = self.flush_files();
        self.disk.borrow_mut().end_all_writes();
    }

    pub fn over(&self, limit: &str) -> HostError {
        HostError::Abort(limit.to_string())
    }

    /// `error`, marked as an error at `file`, `line` and `column`, the place [`super::located`] gives when
    /// the run ends with it uncaught.
    pub fn placed(&self, error: HostError, file: Arc<str>, line: u32, column: u32) -> HostError {
        let mut places = self.eval_failures.borrow_mut();
        let Ok(mark) = u32::try_from(places.len()) else { return error };
        places.push((file, line, column));
        HostError::Marked { error: Box::new(error), mark }
    }

    pub fn charge_call(&self, bytes: u64) -> std::result::Result<(), HostError> {
        let calls = self.calls.get() + 1;
        self.calls.set(calls);
        if calls > MAX_HOST_CALLS {
            return Err(self.over(OVER_CALLS));
        }
        let bridge = self.bridge.get().saturating_add(bytes);
        self.bridge.set(bridge);
        if bridge > bridge_bytes() {
            return Err(self.over(OVER_BRIDGE));
        }
        let n = self.calls_this_slice.get() + 1;
        self.calls_this_slice.set(n);
        if n >= SLICE_HOST_CALLS {
            self.pause.set(true);
        }
        Ok(())
    }

    /// Counts what a command added to the documents, past which the person is asked or, without
    /// anyone to ask, the run ends. A run that goes on past twice its allowance within one slice
    /// ends too.
    pub fn charge_growth(&self, objects: u64, bytes: u64) -> std::result::Result<(), HostError> {
        self.objects.set(self.objects.get().saturating_add(objects));
        self.bytes_kept.set(self.bytes_kept.get().saturating_add(bytes));
        let (o, b) = (self.objects.get(), self.bytes_kept.get());
        let (limit_o, limit_b) = (self.allowance_objects.get(), self.allowance_bytes.get());
        if o <= limit_o && b <= limit_b {
            return Ok(());
        }
        let may_ask = self.framed && self.continues.get() < MAX_CONTINUES;
        if !may_ask || o > limit_o.saturating_mul(2) || b > limit_b.saturating_mul(2) {
            return Err(self.over(OVER_GROWTH));
        }
        self.waiting.set(true);
        self.pause.set(true);
        Ok(())
    }

    /// The growth [`Host::charge_growth`] has counted, and whether the run waits for an answer about
    /// it, for [`Host::put_growth_back`].
    pub fn growth_mark(&self) -> (u64, u64, bool) {
        (self.objects.get(), self.bytes_kept.get(), self.waiting.get())
    }

    /// Puts back the growth counted after [`Host::growth_mark`] gave `mark`: the commands that added
    /// it were put back.
    pub fn put_growth_back(&self, (objects, bytes, waiting): (u64, u64, bool)) {
        self.objects.set(objects);
        self.bytes_kept.set(bytes);
        self.waiting.set(waiting);
    }
}

// Text a script reads from the errors it catches, or that ends its run with its name and place.
pub const OVER_CALLS: &str = "the script made more host calls than one run may make";

pub const OVER_BRIDGE: &str = "the script passed more data to and from commands than one run may pass";

pub const OVER_GROWTH: &str = "the script added more objects and data to the documents than one run may add";

pub const NO_RUN: &str = "this function's script run has ended";

/// The objects a run may add before it is asked to continue or stop.
pub fn growth_objects() -> u64 {
    #[cfg(any(test, feature = "test-access"))]
    if let Some(n) = TEST_GROWTH.with(Cell::get) {
        return n;
    }
    GROWTH_OBJECTS
}

/// The bytes of new document data a run may keep before it is asked to continue or stop.
pub fn growth_bytes() -> u64 {
    #[cfg(any(test, feature = "test-access"))]
    if let Some(n) = TEST_GROWTH_BYTES.with(Cell::get) {
        return n;
    }
    GROWTH_BYTES
}

/// The data a run may pass to and from commands.
pub fn bridge_bytes() -> u64 {
    #[cfg(any(test, feature = "test-access"))]
    if let Some(n) = TEST_BRIDGE_BYTES.with(Cell::get) {
        return n;
    }
    MAX_BRIDGE_BYTES
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// Tests: the bytes a command's result may hold on its way to the script.
    pub static TEST_RESULT_BYTES: Cell<Option<usize>> = const { Cell::new(None) };
    /// Tests: the objects a run may add in place of [`GROWTH_OBJECTS`].
    pub static TEST_GROWTH: Cell<Option<u64>> = const { Cell::new(None) };
    /// Tests: the bytes a run may keep in place of [`GROWTH_BYTES`].
    pub static TEST_GROWTH_BYTES: Cell<Option<u64>> = const { Cell::new(None) };
    /// Tests: the data a run may pass to and from commands in place of [`MAX_BRIDGE_BYTES`].
    pub static TEST_BRIDGE_BYTES: Cell<Option<u64>> = const { Cell::new(None) };
    /// Tests: the bytes of source maps a named engine keeps, in place of [`KEPT_MAP_BYTES`].
    pub static TEST_KEPT_MAP_BYTES: Cell<Option<usize>> = const { Cell::new(None) };
    /// Tests: the `JSINCLUDE` folders in place of the environment's.
    pub static TEST_JSINCLUDE: RefCell<Option<Vec<std::path::PathBuf>>> = const { RefCell::new(None) };
    /// Tests: the time since a run started, in place of its clock's.
    pub static TEST_ELAPSED: Cell<Option<std::time::Duration>> = const { Cell::new(None) };
    /// Tests: runs have no clock, as in a wasm build.
    pub static TEST_NO_CLOCK: Cell<bool> = const { Cell::new(false) };
}
