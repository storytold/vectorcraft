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

    /// The first unread entry keeps its place when entries before and after it are taken out.
    #[test]
    fn a_reader_goes_on_at_the_first_entry_it_has_not_read() {
        let mut j = Journal::default();
        let push = |j: &mut Journal, count: usize| {
            for i in 0..count {
                j.push(("object.move".into(), json!({"dx": i})));
            }
        };
        push(&mut j, 100);
        assert_eq!([j.mark_read(), j.mark_read()], [0, 100]);
        push(&mut j, 5);
        // Three entries that were read, one of them given twice, and one that was not.
        j.remove(&[10, 60, 60, 70, 101]);
        let unread = j.mark_read();
        assert_eq!((unread, j.since(unread).len()), (97, 4));
        assert_eq!(j.since(unread)[1].1["dx"], json!(2));
        j.truncate(20);
        push(&mut j, 2);
        assert_eq!((j.mark_read(), j.len()), (20, 22));
    }
}
