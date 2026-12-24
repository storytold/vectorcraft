//! Work on many files at once, with the results in the order of the files.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// The most threads one run uses.
const MAX_THREADS: usize = 16;

/// The stack of each thread: the rules follow nested code by recursion.
const STACK: usize = 16 * 1024 * 1024;

/// `work` on each of `items`, on several threads, in the order of `items`. A panic in `work` is
/// raised again here.
pub(super) fn map<'a, T: Sync, R: Send>(items: &'a [T], work: impl Fn(&'a T) -> R + Sync) -> Vec<R> {
    let threads = thread::available_parallelism().map_or(1, usize::from).min(MAX_THREADS).min(items.len());
    let next = AtomicUsize::new(0);
    let run = || {
        let mut done = vec![];
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else { return done };
            done.push((at, work(item)));
        }
    };
    let mut done = thread::scope(|scope| {
        // The threads that start share the items; this one does the work when none starts.
        let workers: Vec<_> = (0..threads).filter_map(|_| thread::Builder::new().stack_size(STACK).spawn_scoped(scope, run).ok()).collect();
        let mut done = if workers.is_empty() { run() } else { vec![] };
        for worker in workers {
            done.extend(worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        }
        done
    });
    done.sort_unstable_by_key(|&(at, _)| at);
    done.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn results_keep_the_order_of_the_items() {
        let items: Vec<usize> = (0..100).collect();
        assert_eq!(super::map(&items, |n| n * 2), items.iter().map(|n| n * 2).collect::<Vec<_>>());
        assert!(super::map(&[] as &[usize], |n| n * 2).is_empty());
    }
}
