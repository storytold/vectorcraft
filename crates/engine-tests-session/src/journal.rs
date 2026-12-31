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
}
