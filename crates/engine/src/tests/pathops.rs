//! Tests for Pathfinder, Object → Path and Type commands.

/// Offset Path works out the offsets of several paths on more than one thread, and gives the
/// results in the paths' order.
#[test]
fn offset_path_works_on_several_threads_in_order() {
    let seen = std::sync::Mutex::new(vec![]);
    let items: Vec<usize> = (0..8).collect();
    let work = |i: &usize| {
        if let Ok(mut seen) = seen.lock() {
            seen.push(std::thread::current().id());
        }
        i * 2
    };
    let (out, used) = crate::cmd::pathops::ordered_map(&items, 4, work, |_| false);
    assert_eq!(out, (0..8).map(|i| Some(i * 2)).collect::<Vec<_>>());
    assert_eq!(used, 4);
    let threads: std::collections::HashSet<_> = seen.into_inner().unwrap().into_iter().collect();
    assert_eq!(threads.len(), 4);
    // A count just past the threads still uses every thread.
    let (out, used) = crate::cmd::pathops::ordered_map(&items[..5], 4, |i| i * 2, |_| false);
    assert_eq!(out, (0..5).map(|i| Some(i * 2)).collect::<Vec<_>>());
    assert_eq!(used, 4);
    // One item, or one thread, is worked on here.
    let (out, used) = crate::cmd::pathops::ordered_map(&items[..1], 4, |i| i * 2, |_| false);
    assert_eq!((out, used), (vec![Some(0)], 1));
    let (out, used) = crate::cmd::pathops::ordered_map(&items, 1, |i| i * 2, |_| false);
    assert_eq!(used, 1);
    assert_eq!(out.len(), 8);
}

/// Once a result stops the work (an offset that fails), the paths after it are left out, and every
/// path before it has its result, so the first failure in the paths' order is the one reported.
#[test]
fn offset_path_stops_after_the_first_failure() {
    let items: Vec<usize> = (0..8).collect();
    let (out, _) = crate::cmd::pathops::ordered_map(&items, 1, |i| *i, |r| *r == 2 || *r == 5);
    assert_eq!(out, [Some(0), Some(1), Some(2), None, None, None, None, None]);
    for threads in [2, 4, 8] {
        let (out, _) = crate::cmd::pathops::ordered_map(&items, threads, |i| *i, |r| *r == 2 || *r == 5);
        assert_eq!(out[..3], [Some(0), Some(1), Some(2)], "{threads} threads");
        let first = out.iter().position(|r| r.is_some_and(|r| r == 2 || r == 5));
        assert_eq!(first, Some(2), "{threads} threads");
    }
}
