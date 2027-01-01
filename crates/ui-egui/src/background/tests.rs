use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use vectorcraft_engine::cmd::fileio::{self, progress::Progress};

use super::{CANCEL_WAIT, Lane, Track, Writer};
use crate::tests::background::{Gate, LaterAtOnce, with_jobs};

/// A host that drops every job without running it, as `ThreadJobs` does when a thread can't be started.
struct Dropping;

impl craft::host::Jobs for Dropping {
    fn spawn(&self, _name: &str, _job: Box<dyn FnOnce() + Send>) {}
}

/// A task that counts its runs in `runs`.
fn counted(runs: &Arc<AtomicUsize>) -> super::Task {
    let runs = runs.clone();
    Box::new(move |_| {
        runs.fetch_add(1, Ordering::SeqCst);
    })
}

#[test]
fn a_lane_whose_job_is_dropped_still_runs_its_tasks() {
    let (lane, runs) = (Lane::default(), Arc::new(AtomicUsize::new(0)));
    lane.push(&Dropping, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the task ran when its job was dropped");
    lane.push(&Dropping, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 2, "a later task runs too");
}

#[test]
fn a_lane_runs_tasks_pushed_after_one_panicked() {
    let (lane, runs) = (Lane::default(), Arc::new(AtomicUsize::new(0)));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lane.push(&craft::host::InlineJobs, "test-lane", Box::new(|_| panic!("the task failed")));
    }));
    assert!(panicked.is_err(), "the task panicked");
    lane.push(&craft::host::InlineJobs, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the next task runs");
}

fn settled_context() -> egui::Context {
    let ctx = egui::Context::default();
    for _ in 0..3 {
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint());
    ctx
}

/// A job dropped without a result closes its channel and asks for a frame, which finds it closed.
#[test]
fn a_job_reply_dropped_without_a_result_wakes_the_interface() {
    let ctx = settled_context();
    let (sender, result) = std::sync::mpsc::channel::<u8>();
    drop(super::JobReply::new(sender, Some(ctx.clone())));
    assert_eq!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    assert!(ctx.has_requested_repaint());
}

#[test]
fn a_job_reply_delivers_the_result_and_wakes_the_interface() {
    let ctx = settled_context();
    let (sender, result) = std::sync::mpsc::channel();
    super::JobReply::new(sender, Some(ctx.clone())).send(1_u8);
    assert_eq!(result.try_recv(), Ok(1));
    assert!(ctx.has_requested_repaint());
}

#[test]
fn a_job_reply_sent_after_its_receiver_is_dropped_wakes_the_interface() {
    let ctx = settled_context();
    let (sender, result) = std::sync::mpsc::channel();
    drop(result);
    super::JobReply::new(sender, Some(ctx.clone())).send(1_u8);
    assert!(ctx.has_requested_repaint());
}

/// A host that keeps each job for the test to run.
#[derive(Default)]
struct Held(std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl craft::host::Jobs for Held {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

/// A save queued behind a task that panicked never runs: a wait for its result ends at once, with the
/// save failed, instead of waiting for a result no job sends.
#[test]
fn a_wait_for_a_job_no_task_runs_ends_at_once() {
    let held = Arc::new(Held::default());
    let services = crate::Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    crate::tests::background::with_jobs(&mut app, held.clone());
    app.background.lane.push(&*held, "test-lane", Box::new(|_| panic!("the task failed")));
    let applied = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = applied.clone();
    let worked = Arc::new(AtomicUsize::new(0));
    let work = worked.clone();
    let out = super::run(
        &mut app,
        true,
        String::new(),
        None,
        move |_| {
            work.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!(1))
        },
        move |_, r| {
            *seen.borrow_mut() = Some(r.clone());
            r
        },
    );
    let drain = held.0.lock().unwrap().pop().expect("the lane's job");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(drain));
    super::wait_all(&mut app);
    let failed = applied.borrow_mut().take();
    let left = app.background.jobs.len();
    // The next save runs alone: the failed one's work never runs.
    let next = super::run(&mut app, true, String::new(), None, |_| Ok(serde_json::json!(2)), |_, r| r);
    let drain = held.0.lock().unwrap().pop().expect("the next save's job");
    drain();
    super::wait_all(&mut app);
    assert_eq!(out.unwrap()["background"], true, "the save runs as a job");
    assert!(panicked.is_err(), "the task ahead of the save panicked");
    assert_eq!(left, 0, "no job is left");
    assert_eq!(failed, Some(Err("the background worker stopped".to_string())), "the save failed");
    assert_eq!(next.unwrap()["background"], true, "the next save runs as a job");
    assert_eq!(worked.load(Ordering::SeqCst), 0, "the failed save's work never runs");
    assert!(app.background.jobs.is_empty(), "the next save finished");
}

#[test]
fn a_wait_for_a_job_ends_when_the_drainer_panics() {
    let held = Arc::new(Held::default());
    let services = crate::Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    crate::tests::background::with_jobs(&mut app, held.clone());
    app.background.lane.push(&*held, "test-lane", Box::new(|_| panic!("the task failed")));
    let applied = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = applied.clone();
    super::run(
        &mut app,
        true,
        String::new(),
        None,
        |_| Ok(serde_json::json!(1)),
        move |_, result| {
            *seen.borrow_mut() = Some(result.clone());
            result
        },
    )
    .unwrap();
    let drain = held.0.lock().unwrap().pop().expect("the lane's job");
    let (start, waiting) = std::sync::mpsc::channel();
    super::ON_WAIT.with_borrow_mut(|hook| *hook = Some(Box::new(move || start.send(()).unwrap())));
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            waiting.recv().unwrap();
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(drain)).is_err()
        });
        super::wait_all(&mut app);
        super::ON_WAIT.with_borrow_mut(|hook| *hook = None);
        assert!(worker.join().unwrap(), "the task ahead of the save panicked");
    });
    assert_eq!(applied.borrow_mut().take(), Some(Err("the background worker stopped".to_string())));
    assert!(app.background.jobs.is_empty(), "the stopped worker's save was removed");
}

/// A job that does not end holds up no job of another kind, and the later ones of its own kind wait for it.
#[test]
fn the_jobs_of_one_kind_wait_for_no_other_kind() {
    let tracks = [Track::Files, Track::Recovery, Track::Clipboard, Track::Print];
    for (held, later) in tracks.into_iter().flat_map(|held| tracks.map(|later| (held, later))) {
        let gate = Gate::default();
        let mut app = crate::tests::background::app(Gate::default()).0;
        with_jobs(&mut app, Arc::new(LaterAtOnce::default()));
        let waits = gate.clone();
        let holding = move |_: Writer| {
            waits.wait();
            Ok(json!(1))
        };
        super::run_on(&mut app, held, true, "Held".into(), None, holding, |_, r| r).unwrap();
        super::run_on(&mut app, later, true, "Later".into(), None, |_| Ok(json!(2)), |_, r| r).unwrap();
        super::poll(&mut app);
        let left: Vec<&str> = app.background.jobs.iter().map(|job| job.label.as_str()).collect();
        let expected: &[&str] = if held == later { &["Held", "Later"] } else { &["Held"] };
        assert_eq!(left, expected, "{later:?} after {held:?}");
        gate.open();
        super::wait_all(&mut app);
        assert!(app.background.idle(), "{later:?} after {held:?}");
    }
}

/// A wait starts the queued save of a document once the save before it has ended, while a recovery copy of another document
/// still runs. Only the wait for everything waits for that copy.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_wait_starts_the_queued_save_while_a_recovery_copy_runs() {
    type Wait = fn(&mut crate::VectorcraftApp, u64);
    // The wait, and whether the queued save has run when the wait first blocks. `None`: it does not block.
    let rows: [(&str, Wait, Option<bool>); _] = [
        ("to close", super::wait_to_close, None),
        ("for the files", super::wait_for_files_of, None),
        ("for everything", |app, _| super::wait_all(app), Some(true)),
    ];
    for (name, wait, expected) in rows {
        let mut app = crate::tests::background::app(Gate::default()).0;
        let [other, uid] = [(); 2].map(|()| {
            app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
            app.session.active().unwrap().uid
        });
        with_jobs(&mut app, Arc::new(LaterAtOnce::default()));
        let gate = Gate::default();
        let holds = gate.clone();
        let copy = move |_: Writer| {
            holds.wait();
            Ok(json!(1))
        };
        super::run_on(&mut app, Track::Recovery, true, "Copy".into(), Some(other), copy, |_, r| r).unwrap();
        super::run_on(&mut app, Track::Files, true, "Save".into(), Some(uid), |_| Ok(json!(2)), |_, r| r).unwrap();
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        let (runs, seen) = (ran.clone(), ran.clone());
        let queued = move |_: &mut crate::VectorcraftApp| {
            runs.set(true);
            Ok(json!(3))
        };
        super::queue_for(&mut app, uid, super::Waits::Document, super::Kind::Save, "Queued".into(), queued);
        assert!(app.background.busy_with(uid) && !ran.get(), "{name}");
        let blocked = std::rc::Rc::new(std::cell::Cell::new(None));
        let (blocks, opens) = (blocked.clone(), gate.clone());
        super::ON_WAIT.set(Some(Box::new(move || {
            blocks.set(Some(seen.get()));
            opens.open();
        })));
        wait(&mut app, uid);
        super::ON_WAIT.set(None);
        assert_eq!((blocked.get(), ran.get()), (expected, true), "{name}");
        gate.open();
        super::wait_all(&mut app);
        assert!(app.background.idle(), "{name}");
    }
}

/// A print that is made at once is sent after the ones in the background.
#[test]
fn a_print_made_at_once_follows_the_ones_in_the_background() {
    let gate = Gate::default();
    let mut app = crate::tests::background::app(Gate::default()).0;
    let sent = Arc::new(Mutex::new(vec![]));
    let sends = |name: &'static str, gate: Option<Gate>| {
        let sent = sent.clone();
        move |_: Writer| {
            if let Some(gate) = gate {
                gate.wait();
            }
            sent.lock().unwrap().push(name);
            Ok(json!(name))
        }
    };
    super::run_on(&mut app, Track::Print, true, "First".into(), None, sends("first", Some(gate.clone())), |_, r| r).unwrap();
    let waited = gate.open_on_wait();
    let printed =
        super::in_foreground(&mut app, |app| super::run_on(app, Track::Print, true, "Second".into(), None, sends("second", None), |_, r| r));
    super::ON_WAIT.set(None);
    assert_eq!(printed, Ok(json!("second")));
    assert!(waited.get(), "it waited for the first print");
    assert_eq!(*sent.lock().unwrap(), ["first", "second"]);
}

/// The time that a canceled export gets to end starts when its cancel is seen, and again with each file that it begins to
/// write.
#[test]
fn a_canceled_export_gets_its_time_again_with_each_file() {
    let dir = vectorcraft_testkit::TempDir::new("canceled-files");
    let paths = ["a.svg", "b.svg"].map(|name| dir.join(name).to_string_lossy().into_owned());
    let mut app = crate::tests::background::app(Gate::default()).0;
    let (go_on, goes_on) = std::sync::mpsc::channel::<()>();
    let (begun, begins) = std::sync::mpsc::channel();
    let work = move |_: Writer| {
        for path in &paths {
            let written = fileio::write_file_with(path, &mut |_| {
                let _ = begun.send(());
                let _ = goes_on.recv();
                Ok(())
            });
            written.map_err(|e| e.to_string())?;
        }
        Ok(json!({}))
    };
    let progress = Progress::of_files();
    super::run_with_progress(&mut app, true, "Exporting".into(), None, Some(progress.clone()), work, |_, r| r).unwrap();
    begins.recv().unwrap();
    assert!(app.background.canceled(1.0).is_none(), "nothing is canceled");
    progress.cancel();
    let left = |app: &mut crate::VectorcraftApp, now: f64| app.background.canceled(now).map(|(_, left)| left);
    assert_eq!(left(&mut app, 5.0), Some(CANCEL_WAIT));
    assert_eq!(left(&mut app, 9.0), Some(CANCEL_WAIT - 4.0));
    let (expired, time_left) = app.background.canceled(20.0).unwrap();
    assert!(time_left <= 0.0);
    go_on.send(()).unwrap();
    begins.recv().unwrap();
    super::give_up(&mut app, expired.id, expired.begun);
    assert!(app.background.given_up.is_empty(), "the second write has begun");
    assert_eq!(left(&mut app, 20.0), Some(CANCEL_WAIT), "it writes the second file");
    assert_eq!(left(&mut app, 21.0), Some(CANCEL_WAIT - 1.0));
    drop(go_on);
    app.now_override = Some(21.0);
    super::wait_all(&mut app);
    assert!(app.background.canceled(22.0).is_none(), "it has ended");
}

/// A wait that begins before the time of a canceled job is over ends when it is, though no result arrives.
#[test]
fn a_wait_ends_with_the_time_of_a_canceled_job() {
    let gate = Gate::default();
    let mut app = crate::tests::background::app(Gate::default()).0;
    let (waits, progress) = (gate.clone(), Progress::new());
    let work = move |_: Writer| {
        waits.wait();
        Ok(json!({}))
    };
    super::run_with_progress(&mut app, true, "Exporting".into(), None, Some(progress.clone()), work, |_, r| r).unwrap();
    progress.cancel();
    super::poll(&mut app);
    // The last part of its time passes on the computer's clock.
    app.background.ending.as_mut().unwrap().since -= CANCEL_WAIT - 0.01;
    super::wait_until(&mut app, |_| false);
    assert_eq!((app.background.jobs.len(), app.background.given_up.len()), (0, 1));
    gate.open();
    super::wait_given_up(&mut app);
    assert!(app.background.idle());
}

/// A canceled job whose result has arrived ends with that result: the app does not give up on it.
#[test]
fn a_job_whose_result_arrived_is_not_given_up_on() {
    let mut app = crate::tests::background::app(Gate::default()).0;
    with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    let applied = std::rc::Rc::new(std::cell::RefCell::new(None));
    let (seen, progress) = (applied.clone(), Progress::new());
    let then = move |_: &mut crate::VectorcraftApp, r: Result<serde_json::Value, String>| {
        *seen.borrow_mut() = Some(r.clone());
        r
    };
    super::run_with_progress(&mut app, true, "Exporting".into(), None, Some(progress.clone()), |_| Ok(json!("written")), then).unwrap();
    progress.cancel();
    let id = app.background.jobs[0].id();
    super::give_up(&mut app, id, 0);
    assert_eq!((app.background.jobs.len(), applied.borrow().clone()), (1, None));
    super::poll(&mut app);
    assert!(app.background.idle());
    assert_eq!(applied.borrow_mut().take(), Some(Ok(json!("written"))));
}

#[test]
fn a_lane_whose_job_is_dropped_runs_tasks_pushed_after_one_panicked() {
    let (lane, runs) = (Lane::default(), Arc::new(AtomicUsize::new(0)));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lane.push(&Dropping, "test-lane", Box::new(|_| panic!("the task failed")));
    }));
    assert!(panicked.is_err(), "the task panicked");
    lane.push(&Dropping, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the next task runs");
}
