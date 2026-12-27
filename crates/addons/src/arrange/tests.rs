//! The rows that Group Rows makes.

#[test]
fn group_rows_sorts_many_objects_into_rows() {
    // 20000 objects in pairs up the page, the front one of each pair starting higher: each pair overlaps,
    // neighboring pairs only touch.
    let items: Vec<(u8, (f64, f64))> = (0..20_000)
        .map(|i| {
            let top = (10_000 - i / 2) as f64 * 10.0;
            (0, (if i % 2 == 0 { top + 1.0 } else { top }, top + 10.0))
        })
        .collect();
    let rows = super::rows_of(&items);
    assert_eq!(rows.len(), 10_000);
    assert!(rows.iter().all(|r| r.len() == 2 && r[1] == r[0] + 1), "pairs, in the order given");
    assert_eq!(rows.first(), Some(&vec![19_998, 19_999]), "the top row first");
}

#[test]
fn group_rows_keeps_a_flat_object_on_a_row_edge_apart_in_either_order() {
    // An extent with no height at the top edge of another only touches it, whichever is in front.
    let flat_behind: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 0.0)), (0, (0.0, 10.0))];
    let flat_in_front: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 10.0)), (0, (0.0, 0.0))];
    assert!(super::rows_of(&flat_behind).is_empty());
    assert!(super::rows_of(&flat_in_front).is_empty(), "{:?}", super::rows_of(&flat_in_front));
    // Inside the row, it joins.
    assert_eq!(super::rows_of(&[(0u8, (0.0, 10.0)), (0, (5.0, 5.0))]), vec![vec![0, 1]]);
    // A start of -0.0 is the same edge as 0.0, so the flat extent there still only touches.
    let negative_zero: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 0.0)), (0, (-0.0, 10.0))];
    assert!(super::rows_of(&negative_zero).is_empty(), "{:?}", super::rows_of(&negative_zero));
}
