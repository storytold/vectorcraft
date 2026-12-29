use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Lane;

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

/// A save queued behind a task that panicked runs only once another task is pushed: a wait for its
/// result ends at once, with the save failed, instead of waiting for a result no job sends.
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
