use vectorcraft_engine::Session;

mod tests {
    use serde_json::json;

    /// The last journal entry is taken back when its command made it, also after entries the
    /// command journaled before it (a pending tool edit it committed first), which stay; an entry
    /// before `at` or of another command is not.
    #[test]
    fn take_back_journaled_takes_the_last_entry_after_earlier_ones() {
        let mut s = super::Session::new();
        let at = s.journal.len();
        s.journal.push(("object.group".into(), json!({})));
        s.journal.push(("document.exportPdf".into(), json!({"preset": "a"})));
        assert_eq!(s.take_back_journaled(at, "document.export"), None);
        assert_eq!(s.take_back_journaled(at, "document.exportPdf"), Some(json!({"preset": "a"})));
        assert_eq!(s.journal.since(at), [("object.group".to_string(), json!({}))]);
        assert_eq!(s.take_back_journaled(at + 1, "object.group"), None, "an entry before at stays");
    }
}
