//! What a run shares between named engines with `export` and `import`: `import library.random;`
//! gives a script a value or a function that a script in the engine `library` exported
//! ([`vectorcraft_js::EngineLinks`]).
//!
//! An imported function runs in the engine that exports it, inside the run that calls it: it uses
//! that run's fuel, host calls, working copy, dialogs, file grants and console. Its palettes and
//! `$.engineName` are those of its own engine. A call the script's own code makes puts the calling
//! realm aside ([`Caller`]) and is advanced slice by slice ([`advance`]), so the called function may
//! open a dialog or wait. A call made where the run cannot stop, such as in a `sort` callback, runs
//! to its end inside the host function ([`run_nested`]).
//!
//! An engine that is running already, because it made the call or is further up the calls, cannot
//! be called or imported from.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use serde_json::Value;
use vectorcraft_js::{
    CallMeter, Data, DataLimits, EngineCall, EngineLinks, Exported, HostError, LimitKind, Limits, Progress, Realm, RunError, RunErrorKind,
};
use vectorcraft_script::files::code_hash;
use vectorcraft_script::{EngineView, SLICE_HOST_CALLS, bridge_bytes, data_size, dollar, located, rejections_report};

use super::{EnginesKey, Host, Job, Link, NO_ENGINES_ON_WEB, current, engine_heap, with_engines};
use crate::{Session, guard};

/// The most unhandled rejections a run's report lists.
const MAX_REJECTIONS: usize = 20;
const MAX_ALIAS_HOPS: usize = 1_000;

const EXPORT_NEEDS_ENGINE: &str = "export: only a script in a named engine exports names; name the engine with #targetengine";

/// The run's state of the calls between engines.
#[derive(Default)]
pub(super) struct State {
    /// The fuel the run started with.
    pub(super) fuel: u64,
    /// The call the script's own code made, which [`advance`] enters.
    pending: RefCell<Option<EngineCall>>,
    /// The engines the run called.
    called: RefCell<Vec<Called>>,
}

impl State {
    pub(super) fn new(fuel: u64) -> Self {
        Self { fuel, ..Self::default() }
    }

    /// Whether the run called a function of the engine `name`.
    pub(super) fn called(&self, name: &str) -> bool {
        self.called.borrow().iter().any(|c| c.engine == name)
    }
}

/// The unhandled rejections of the ended run of `host`, whose own realm is `own`: those of the
/// engines it called and then its own. → the first [`MAX_REJECTIONS`] of them, as the run's report
/// gives them, and how many there are.
pub(super) fn all_rejections(engines: &EnginesKey, host: &Host, own: &Realm) -> (Vec<Value>, usize) {
    let (mut list, mut count) = (Vec::new(), 0);
    for Called { engine, .. } in &*host.engine_calls.called.borrow() {
        with_engines(engines, |engines| {
            let Some(found) = engines.iter_mut().find(|e| e.name == *engine) else { return };
            let Some(realm) = &mut found.realm else { return };
            realm.report_rejections();
            let view = host.enter_engine(engine, found.maps.clone());
            list.extend(rejections_report(host, realm));
            host.leave_engine(view);
            count += realm.unhandled_rejection_count();
        });
    }
    list.extend(rejections_report(host, own));
    list.truncate(MAX_REJECTIONS);
    (list, count + own.unhandled_rejection_count())
}

/// An engine the run called.
struct Called {
    engine: String,
    link: Link,
}

/// A realm that waits for the result of a function of another engine.
pub(super) struct Caller {
    realm: Realm,
    view: EngineView,
    /// The engine and the function it waits for.
    engine: Rc<str>,
    name: Rc<str>,
}

/// How a call fails.
enum Failed {
    /// The caller gets this error thrown.
    Thrown(HostError),
    /// The run ends with this error, raised in the called engine.
    Ended(RunError),
}

fn no_engine(name: &str) -> HostError {
    HostError::Error(format!("there is no script engine named {name:?}; a script with `#targetengine {name}` makes it"))
}

fn in_use(name: &str) -> HostError {
    HostError::Error(format!("the script engine {name:?} is running already, so its names cannot be imported or called now"))
}

/// The links of a realm whose host functions use `link`.
pub(super) fn links(link: &Link) -> EngineLinks {
    let (export, import, call) = (link.clone(), link.clone(), link.clone());
    EngineLinks {
        export: Rc::new(move || {
            let host = current(&export)?;
            host.charge_call(0)?;
            if host.engine.borrow().is_some() { Ok(()) } else { Err(HostError::Error(EXPORT_NEEDS_ENGINE.to_string())) }
        }),
        import: Rc::new(move |engine, name| import_names(&*current(&import)?, engine, name)),
        call: Rc::new(move |c| {
            let host = current(&call)?;
            host.charge_call(c.args.iter().map(data_size).sum())?;
            if host.can_wait.get() {
                host.engine_calls.pending.replace(Some(c));
                return Err(HostError::Wait);
            }
            run_nested(&host, c)
        }),
    }
}

/// What `engine` exports as `name`, or as each of its names that has a value for `None`. It copies
/// values only until they exceed the bridge budget or, for a wildcard, the engine heap.
fn import_names(host: &Host, engine: &str, name: Option<&str>) -> Result<Vec<(String, Exported)>, HostError> {
    if cfg!(target_arch = "wasm32") {
        return Err(HostError::Error(NO_ENGINES_ON_WEB.to_string()));
    }
    let left = bridge_bytes().saturating_sub(host.bridge.get());
    let heap = engine_heap() as u64;
    let mut bytes = 0u64;
    let list = with_engines(&host.session.borrow().script_engines, |engines| {
        let found = engines.iter().find(|e| e.name == engine).ok_or_else(|| no_engine(engine))?;
        let realm = found.realm.as_ref().ok_or_else(|| in_use(engine))?;
        let names = name.map_or_else(|| realm.exports(), |n| vec![n.to_string()]);
        let mut list = Vec::new();
        for n in names {
            if bytes > left {
                break;
            }
            if let Some(x) = realm.exported(&n) {
                let size = if let Exported::Value(d) = &x { data_size(d) } else { 0 };
                bytes = bytes.saturating_add(n.len() as u64).saturating_add(size);
                if name.is_none() && heap < left && bytes > heap {
                    return Err(HostError::Limit(LimitKind::Heap));
                }
                list.push((n, x));
            }
        }
        match name {
            Some(n) if list.is_empty() => Err(HostError::Error(format!("the script engine {engine:?} exports no value named {n}"))),
            _ => Ok(list),
        }
    })?;
    host.charge_call(bytes)?;
    Ok(list)
}

/// The engine and the name of the function that `name` of `engine` calls: a function an engine
/// imported and exports again is called where it was made, so it can wait there. The code of the
/// engines passed through counts for the run's kept grants.
fn resolve(host: &Host, engine: Rc<str>, name: Rc<str>) -> Result<(Rc<str>, Rc<str>), HostError> {
    with_engines(&host.session.borrow().script_engines, |engines| {
        let (mut engine, mut name) = (engine, name);
        let mut visited = HashSet::new();
        loop {
            let Some(found) = engines.iter().find(|e| *e.name == *engine) else { return Ok((engine, name)) };
            let Some(next) = found.realm.as_ref().and_then(|r| r.imported_from(&name)) else { return Ok((engine, name)) };
            if visited.len() == MAX_ALIAS_HOPS {
                return Err(HostError::Error(format!("a script engine's exported function follows too many aliases (limit {MAX_ALIAS_HOPS})")));
            }
            if !visited.insert((engine, name)) {
                return Err(HostError::Error("a script engine's exported function refers back to itself".into()));
            }
            let maps = found.maps.borrow();
            host.disk.borrow_mut().saw_engine_code(&maps.code, maps.code_full);
            (engine, name) = next;
        }
    })
}

/// Takes the realm of `engine` for a call of the run of `host`, whose host functions act for that
/// engine until [`leave`]. The first call to an engine readies its realm for the run.
fn enter(host: &Rc<Host>, engine: &str) -> Result<(Realm, EngineView), HostError> {
    let (mut realm, link, maps) = with_engines(&host.session.borrow().script_engines, |engines| {
        let found = engines.iter_mut().find(|e| e.name == engine).ok_or_else(|| no_engine(engine))?;
        let realm = found.realm.take().ok_or_else(|| in_use(engine))?;
        Ok((realm, found.link.clone(), found.maps.clone()))
    })?;
    link.replace(Some(host.clone()));
    let view = host.enter_engine(engine, maps.clone());
    if host.engine_calls.called(engine) {
        return Ok((realm, view));
    }
    {
        let maps = maps.borrow();
        host.disk.borrow_mut().saw_engine_code(&maps.code, maps.code_full);
    }
    host.engine_calls.called.borrow_mut().push(Called { engine: engine.to_string(), link });
    // A panic there loses the called engine only: the caller's realm gets an error, as for a panic
    // in [`run_nested`].
    let (kept, error) = match guard::catch_panic(|| ready(host, &mut realm)) {
        Ok(Ok(())) => return Ok((realm, view)),
        Ok(Err(e)) => (Some(realm), ending_error(host, e, None)),
        Err(message) => (None, HostError::Abort(message)),
    };
    leave(&host.session.borrow().script_engines, host, engine, view, kept);
    Err(error)
}

/// Readies the realm of an engine for the calls of the run of `host`, as the start of a run readies
/// its own.
fn ready(host: &Host, realm: &mut Realm) -> Result<(), RunError> {
    #[cfg(test)]
    panic_at(Step::Ready);
    let es2015 = host.files.borrow().options().es2015;
    realm.set_limits(Limits { fuel: host.engine_calls.fuel, heap_bytes: engine_heap(), ..Limits::default() });
    realm.set_es2015(es2015);
    realm.set_es2017(es2015);
    if es2015 {
        realm.add_es2015();
    }
    {
        let session = host.session.borrow();
        realm.share_interrupt(&session.script_stop);
        realm.set_time_zone(session.script_local_offset);
    }
    realm.join_run(&host.pause, &host.can_wait);
    realm.set_data_limits(DataLimits::default());
    realm.set_script_name(Some(host.name.to_string()));
    dollar::start_run(&realm.localization(), host.dollar.locale());
    realm.reset_folder_current()
}

/// Ends what [`enter`] began: `engine` has its realm back, or none when its realm is lost.
fn leave(engines: &EnginesKey, host: &Host, engine: &str, view: EngineView, realm: Option<Realm>) {
    host.leave_engine(view);
    if let Some(c) = host.engine_calls.called.borrow().iter().find(|c| c.engine == engine) {
        drop(c.link.replace(None));
    }
    let left = with_engines(engines, |engines| match engines.iter_mut().find(|e| e.name == engine) {
        Some(found) => std::mem::replace(&mut found.realm, realm),
        None => realm,
    });
    drop(left);
}

/// What the ended call `r` to `name` of `engine`, in `realm`, gives its caller. The engine's
/// palettes show their controls as the call left them.
fn finish(host: &Host, realm: &mut Realm, (engine, name): (&str, &str), r: Result<(), RunError>) -> Result<Data, Failed> {
    #[cfg(test)]
    panic_at(Step::Finish);
    let returned = realm.returned();
    let r = match r {
        Ok(()) => realm.refresh_script_ui(),
        Err(e) => {
            if e.kind == RunErrorKind::Thrown {
                realm.refresh_script_ui_after_error();
            }
            Err(e)
        }
    };
    match r {
        Ok(()) => {
            let d = returned.ok_or_else(|| {
                let message = format!("{engine}.{name} returned an object, and objects cannot pass between script engines; return its source text");
                Failed::Thrown(HostError::Type(message))
            })?;
            host.charge_call(data_size(&d)).map_err(Failed::Thrown)?;
            Ok(d)
        }
        Err(e) if e.kind == RunErrorKind::Thrown => {
            let error = realm.thrown_error();
            host.charge_call(error_size(&error)).map_err(Failed::Thrown)?;
            Err(Failed::Thrown(at_place(host, realm, &e, error)))
        }
        Err(e) => Err(Failed::Ended(e)),
    }
}

/// Estimated bytes of the error a called function threw.
fn error_size(e: &HostError) -> u64 {
    match e {
        HostError::Thrown(d) => data_size(d),
        HostError::Authored(e) => error_size(e),
        HostError::Error(m) | HostError::Type(m) | HostError::Range(m) | HostError::Syntax(m) => m.len() as u64,
        _ => 0,
    }
}

/// Whether the slice of the run of `host` ends at its next pause: it made its share of host calls,
/// sleeps, or waits for the person.
fn slice_ends(host: &Host) -> bool {
    host.waiting.get() || host.wake_at.get().is_some() || host.calls_this_slice.get() >= SLICE_HOST_CALLS
}

/// `error`, placed where `e` was raised in `realm` when that is known.
fn at_place(host: &Host, realm: &Realm, e: &RunError, error: HostError) -> HostError {
    match located(host, realm, e) {
        (at, Some(file)) if at.line > 0 => host.placed(error, file, at.line, at.column),
        _ => error,
    }
}

/// The host error that ends the caller's run as `e` ended the run in `realm`.
fn ending_error(host: &Host, e: RunError, realm: Option<&Realm>) -> HostError {
    let error = match e.kind {
        RunErrorKind::Limit(LimitKind::Interrupted) => return HostError::Limit(LimitKind::Interrupted),
        RunErrorKind::Limit(LimitKind::Host) => HostError::Abort(e.message.clone()),
        RunErrorKind::Limit(kind) => HostError::Limit(kind),
        RunErrorKind::Syntax | RunErrorKind::Thrown | RunErrorKind::Internal => return HostError::Abort(e.message),
    };
    match realm {
        Some(realm) => at_place(host, realm, &e, error),
        None => error,
    }
}

/// Tests: where [`super::PANIC_IN_CALL`] makes a call panic.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    /// The called engine's realm is readied for the run.
    Ready,
    /// The call has ended and its result is read.
    Finish,
}

#[cfg(test)]
fn panic_at(step: Step) {
    if super::PANIC_IN_CALL.get() == Some(step) {
        super::PANIC_IN_CALL.set(None);
        panic!("the called engine failed");
    }
}

/// Runs the call `c` to its end where the run cannot stop at it. A panic there ends the run and
/// loses the called engine, as an internal error does: it does not reach the realm of the caller,
/// whose native code runs this, so the caller's engine keeps its globals.
fn run_nested(host: &Rc<Host>, c: EngineCall) -> Result<Data, HostError> {
    let EngineCall { engine, name, args, meter } = c;
    let (engine, name) = resolve(host, engine, name)?;
    let (mut realm, view) = enter(host, &engine)?;
    let ran = guard::catch_panic(|| run_entered(host, &mut realm, (&engine, &name), args, &meter));
    let (r, lost) = ran.unwrap_or_else(|message| {
        // A panic in a member that opened the fence for one command skips its own reset.
        host.session.borrow_mut().script_unfenced = None;
        settle(&meter, &realm);
        (Err(HostError::Abort(message)), true)
    });
    leave(&host.session.borrow().script_engines, host, &engine, view, (!lost).then_some(realm));
    r
}

/// Gives `meter` the fuel the call in `realm` left and the source it parsed.
fn settle(meter: &CallMeter, realm: &Realm) {
    meter.fuel.set(realm.fuel_left());
    meter.parsed.set(realm.source_parsed());
}

/// Runs `name` of `engine` in `realm`, which [`enter`] gave, to its end. The run's fuel goes through
/// `meter`. → the result, and whether an internal error lost the realm.
fn run_entered(host: &Host, realm: &mut Realm, (engine, name): (&str, &str), args: Vec<Data>, meter: &CallMeter) -> (Result<Data, HostError>, bool) {
    realm.set_source_parsed(meter.parsed.get());
    let started = realm.start_call(name, args, meter.fuel.get(), meter.depth.get());
    host.script_tag.set(realm.script_tag());
    let mut paused = false;
    let ended = started.and_then(|()| {
        while realm.advance(u64::MAX)? == Progress::Paused {
            paused = true;
        }
        Ok(())
    });
    let r = finish(host, realm, (engine, name), ended);
    // The caller pauses where the call could not.
    if paused || slice_ends(host) {
        host.pause.set(true);
    }
    settle(meter, realm);
    let mut lost = false;
    let r = r.map_err(|failed| match failed {
        Failed::Thrown(e) => e,
        Failed::Ended(e) => {
            lost = e.kind == RunErrorKind::Internal;
            if !lost && e.kind != RunErrorKind::Limit(LimitKind::Interrupted) {
                host.end_files();
                realm.refresh_script_ui_after_error();
            }
            ending_error(host, e, Some(realm))
        }
    });
    (r, lost)
}

/// Advances the run of `host` by about `slice` fuel, as [`Realm::advance`] does. `realm` is the
/// realm that runs, and `callers` hold the ones that wait for it. A call to another engine puts its
/// realm in `realm` and the calling one on `callers`, until the call ends. An error that ends the
/// run leaves the realm that raised it in `realm`.
pub(super) fn advance(host: &Rc<Host>, realm: &mut Realm, callers: &mut Vec<Caller>, slice: u64) -> Result<Progress, RunError> {
    let mut left = slice;
    loop {
        let before = realm.fuel_left();
        let progress = realm.advance(left);
        let ended = match progress {
            Ok(Progress::Paused) => match host.engine_calls.pending.take() {
                None => return Ok(Progress::Paused),
                Some(call) => begin(host, realm, callers, call)?.err().map(Err),
            },
            Ok(Progress::Done(v)) if callers.is_empty() => return Ok(Progress::Done(v)),
            Ok(Progress::Done(_)) => Some(Ok(())),
            Err(e) => Some(Err(e)),
        };
        match ended {
            Some(Err(e)) if callers.is_empty() || e.kind != RunErrorKind::Thrown => return Err(e),
            Some(r) => give_back(host, realm, callers, r)?,
            None => {}
        }
        left = left.saturating_sub(before.saturating_sub(realm.fuel_left()));
        if left == 0 || slice_ends(host) {
            return Ok(Progress::Paused);
        }
    }
}

/// Puts the realm of the engine `call` names in place of `realm` and starts the call there. An
/// engine that cannot be called is an error thrown at the call. → the error that ended the call as
/// it started, inside.
fn begin(host: &Rc<Host>, realm: &mut Realm, callers: &mut Vec<Caller>, call: EngineCall) -> Result<Result<(), RunError>, RunError> {
    let EngineCall { engine, name, args, .. } = call;
    let (engine, name) = match resolve(host, engine, name) {
        Ok(target) => target,
        Err(e) => return realm.answer_error(e).map(Ok),
    };
    match enter(host, &engine) {
        Err(e) => realm.answer_error(e).map(Ok),
        Ok((callee, view)) => {
            let fuel = realm.fuel_left();
            let parsed = realm.source_parsed();
            let caller = std::mem::replace(realm, callee);
            realm.set_source_parsed(parsed);
            callers.push(Caller { realm: caller, view, engine, name: name.clone() });
            let started = realm.start_call(&name, args, fuel, 0);
            host.script_tag.set(realm.script_tag());
            Ok(started)
        }
    }
}

/// Gives the last of `callers` the result `r` of the call that ended in `realm`, and puts its realm
/// back in `realm`. An error is that of the run, which ends.
fn give_back(host: &Host, realm: &mut Realm, callers: &mut Vec<Caller>, r: Result<(), RunError>) -> Result<(), RunError> {
    let Some(caller) = callers.last() else { return Ok(()) };
    let r = match finish(host, realm, (&caller.engine, &caller.name), r) {
        Ok(d) => Ok(d),
        Err(Failed::Thrown(e)) => Err(e),
        Err(Failed::Ended(e)) => return Err(e),
    };
    let (fuel, parsed) = (realm.fuel_left(), realm.source_parsed());
    pop(&host.session.borrow().script_engines, host, realm, callers, true);
    realm.set_fuel_left(fuel);
    realm.set_source_parsed(parsed);
    match r {
        Ok(d) => realm.answer(d),
        Err(e) => realm.answer_error(e),
    }
}

/// Puts the realm of the last of `callers` back in `realm`, and gives the engine it called its own
/// back, unless `keep` is false. → false when none waits.
fn pop(engines: &EnginesKey, host: &Host, realm: &mut Realm, callers: &mut Vec<Caller>, keep: bool) -> bool {
    let Some(Caller { realm: caller, view, engine, .. }) = callers.pop() else { return false };
    let callee = std::mem::replace(realm, caller);
    leave(engines, host, &engine, view, keep.then_some(callee));
    true
}

/// Ends the call that runs in `job`, whose run has ended, so that the realm that made it is the
/// job's again. `keep` is whether the called engine keeps its realm. → false when no call runs.
pub(super) fn end_call(s: &Session, job: &mut Job, keep: bool) -> bool {
    if job.callers.is_empty() {
        return false;
    }
    job.realm.end();
    pop(&s.script_engines, &job.host, &mut job.realm, &mut job.callers, keep)
}

/// Notes that the code of the run of `host` evaluates the source `units`, before it runs. An engine
/// the run called keeps the source's SHA-256 as its own code, as a run's own engine does at its end.
pub(super) fn saw_code(host: &Host, units: &[u16]) {
    let called = host.engine.borrow().as_deref().is_some_and(|e| host.engine_calls.called(e));
    if !called {
        host.disk.borrow_mut().saw_code(units);
        return;
    }
    let hash = code_hash(units);
    host.disk.borrow_mut().saw_engine_code([&hash], false);
    if let Some(kept) = &*host.kept_maps.borrow() {
        kept.borrow_mut().keep_code((vec![hash], false));
    }
}

/// The end of the run of `host`: the engines it called no longer act for it, and one whose realm was
/// lost is dropped.
pub(super) fn end_calls(s: &Session, host: &Host) {
    for Called { engine, link } in host.engine_calls.called.take() {
        drop(link.replace(None));
        let lost = with_engines(&s.script_engines, |engines| {
            let at = engines.iter().position(|e| e.name == engine)?;
            let found = engines.get_mut(at)?;
            match &mut found.realm {
                Some(realm) => {
                    found.heap = realm.collect_garbage();
                    None
                }
                None => Some(engines.remove(at)),
            }
        });
        drop(lost);
    }
}
