fn big(i: usize) -> JournalEntry {
    ("select.set".into(), json!({"ids": (0..50_000u64).collect::<Vec<_>>(), "n": i}))
}
