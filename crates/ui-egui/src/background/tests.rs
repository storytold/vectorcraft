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
    Box::new(move || {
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
        lane.push(&craft::host::InlineJobs, "test-lane", Box::new(|| panic!("the task failed")));
    }));
    assert!(panicked.is_err(), "the task panicked");
    lane.push(&craft::host::InlineJobs, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the next task runs");
}

#[test]
fn a_lane_whose_job_is_dropped_runs_tasks_pushed_after_one_panicked() {
    let (lane, runs) = (Lane::default(), Arc::new(AtomicUsize::new(0)));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lane.push(&Dropping, "test-lane", Box::new(|| panic!("the task failed")));
    }));
    assert!(panicked.is_err(), "the task panicked");
    lane.push(&Dropping, "test-lane", counted(&runs));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the next task runs");
}
