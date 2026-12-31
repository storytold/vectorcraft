pub(crate) use vectorcraft_engine::journal::*;

mod tests {
    use super::*;
    use serde_json::json;

    include!("../../engine/src/tests/support/journal/tests.rs");

    #[test]
    fn numbers_survive_letting_entries_go() {
        let mut j = Journal::default();
        for i in 0..200 {
            j.push(big(i));
        }
        assert_eq!(j.len(), 200, "every entry counts");
        assert!(j.first_kept() > 0, "big entries were let go");
        assert!(j.iter().count() >= Journal::MIN_ENTRIES);
        assert_eq!(j.get(199).map(|e| e.1["n"].clone()), Some(json!(199)));
        assert_eq!(j.since(150).len(), 50);
        assert!(j.get(0).is_none());
    }

    #[test]
    fn a_hold_keeps_a_recording_whole() {
        let mut j = Journal::default();
        j.push(("file.new".into(), json!({})));
        let start = j.len();
        j.hold(Some(start));
        for i in 0..200 {
            j.push(big(i));
        }
        assert_eq!(j.since(start).len(), 200, "nothing recorded was let go");
        assert_eq!(j.first_kept(), 1, "only what came before the recording may go");
        j.hold(None);
        j.push(big(200));
        assert!(j.first_kept() > start);
    }

    #[test]
    fn many_small_entries_are_bounded_too() {
        let mut j = Journal::default();
        for i in 0..30_000 {
            j.push(("object.move".into(), json!({"dx": i})));
        }
        assert_eq!(j.len(), 30_000);
        assert!(j.iter().count() <= Journal::MAX_ENTRIES + Journal::MAX_ENTRIES / 4);
        j.truncate(29_990);
        assert_eq!((j.len(), j.last().map(|e| e.1["dx"].clone())), (29_990, Some(json!(29_989))));
    }

    #[test]
    fn rewrites_count_changes_to_kept_entries_but_not_new_ones() {
        let mut j = Journal::default();
        j.hold(Some(0));
        for i in 0..100 {
            j.push(("object.move".into(), json!({"dx": i})));
        }
        assert_eq!(j.rewrites(), 0, "pushes add entries after the counted ones");
        let changes: [fn(&mut Journal); 5] = [
            |j| j.truncate(90),
            |j| j.remove(&[3]),
            |j| j.replace(4, ("object.group".into(), json!({}))),
            |j| {
                let _ = j.get_mut(5);
            },
            |j| {
                let _ = j.last_mut();
            },
        ];
        for (i, change) in changes.into_iter().enumerate() {
            change(&mut j);
            assert_eq!(j.rewrites(), i as u64 + 1);
        }
    }

    /// A reader that noted the count of changes finds the first entry it has to read again.
    #[test]
    fn a_reader_finds_the_first_entry_changed_since_it_read() {
        let entry = |i: usize| ("object.move".to_string(), json!({"dx": i}));
        let mut j = Journal::default();
        j.hold(Some(0));
        for i in 0..100 {
            j.push(entry(i));
        }
        assert_eq!(j.changed_since(0), 100);
        j.replace(40, entry(0));
        let after_first = j.rewrites();
        j.remove(&[60, 70]);
        let after_second = j.rewrites();
        for i in 0..5 {
            j.push(entry(i));
        }
        assert_eq!([0, after_first, after_second].map(|read| j.changed_since(read)), [40, 60, 103]);
        // A change before the others takes their place, and one behind the end counts no further than the end.
        j.truncate(20);
        assert_eq!([0, after_first, after_second].map(|read| j.changed_since(read)), [20; 3]);
        assert_eq!(j.changed_since(j.rewrites()), 20);
    }

    #[test]
    fn changes_to_entries_let_go_start_at_the_oldest_kept_one() {
        let mut j = Journal::default();
        for i in 0..200 {
            j.push(big(i));
            let _ = j.last_mut();
        }
        let first = j.first_kept();
        assert!(first > 0, "big entries were let go");
        assert!(j.changed_since(0) <= first);
        assert_eq!(j.since(j.changed_since(0)).len(), j.iter().count());
    }
}
