use crate::ByRun;

/// Items come by run with their indices, in the items' order, when the runs alternate (as in
/// bidirectional type). A run with no items and a run past the last have none, and an item of a run
/// past the last is left out.
#[test]
fn items_come_by_run_in_their_order() {
    let items = [(2, 'a'), (0, 'b'), (2, 'c'), (7, 'd'), (0, 'e')];
    let by_run = ByRun::new(&items, 3, |(run, _)| *run);
    let of = |run: usize| by_run.of(run).map(|(i, (_, c))| (i, *c)).collect::<Vec<_>>();
    assert_eq!(of(0), [(1, 'b'), (4, 'e')]);
    assert_eq!(of(1), []);
    assert_eq!(of(2), [(0, 'a'), (2, 'c')]);
    assert_eq!(of(7), []);
}
