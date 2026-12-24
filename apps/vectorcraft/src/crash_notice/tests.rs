use super::*;

const DAY: u64 = DAY_SECS;

fn entry(secs: u64, message: &str) -> String {
    format!("=== VectorCraft 1.0.0 (unix {secs})\n{message} (at src/x.rs:1, thread main)\n   0: frame\n\n")
}

fn write(dir: &Path, secs: u64, text: &str) {
    std::fs::write(dir.join(format!("crash-{}.log", secs / DAY)), text).unwrap();
}

fn append(dir: &Path, secs: u64, text: &str) {
    use std::io::Write as _;
    let path = dir.join(format!("crash-{}.log", secs / DAY));
    std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

fn at(day: u64, offset: u64) -> Cursor {
    Cursor { day, offset }
}

/// Launch at `now`: find the entries, then mark them reported as the window does.
fn launch(dir: &Path, now: u64) -> Previous {
    let previous = find_previous(dir, now);
    mark_reported(dir, &previous);
    previous
}

#[test]
fn entries_newer_than_the_last_launch_are_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let old = entry(now - 60, "old");
    write(dir.path(), now - 50, &(old.clone() + &entry(now - 50, "boom")));
    std::fs::write(dir.path().join(MARK_FILE), format!("99 {}\n", old.len())).unwrap();
    let previous = launch(dir.path(), now);
    assert_eq!(previous.since, at(99, old.len() as u64));
    assert_eq!(previous.text.as_deref(), Some(entry(now - 50, "boom").as_str()));
    let len = std::fs::metadata(dir.path().join("crash-99.log")).unwrap().len();
    assert_eq!(std::fs::read_to_string(dir.path().join(MARK_FILE)).unwrap(), format!("99 {len}\n"));
    // The next launch has nothing new to report.
    let next = launch(dir.path(), now + 10);
    assert_eq!((next.since, next.text), (at(99, len), None));
}

#[test]
fn an_unreadable_day_leaves_that_day_and_later_days_for_the_next_launch() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let earlier = entry(now - 2 * DAY, "earlier");
    let later = entry(now, "later");
    write(dir.path(), now - 2 * DAY, &earlier);
    let unreadable = dir.path().join("crash-99.log");
    std::fs::create_dir(&unreadable).unwrap();
    assert!(read_from(&unreadable, 0).is_none());
    write(dir.path(), now, &later);

    let previous = launch(dir.path(), now);
    assert_eq!(read_mark(dir.path()), Some(at(98, earlier.len() as u64)));
    assert_eq!(previous.text.as_deref(), Some(earlier.as_str()));

    std::fs::remove_dir(&unreadable).unwrap();
    let recovered = entry(now - DAY, "recovered");
    write(dir.path(), now - DAY, &recovered);
    let next = launch(dir.path(), now);
    assert_eq!(next.text.unwrap(), recovered + &later);
    assert_eq!(read_mark(dir.path()), Some(at(100, later.len() as u64)));
}

#[test]
fn entries_found_but_not_marked_are_reported_again() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now - 5, &entry(now - 5, "boom"));
    // A launch that ended before its window was up marks nothing.
    assert!(find_previous(dir.path(), now).text.is_some());
    assert!(!dir.path().join(MARK_FILE).exists());
    assert!(launch(dir.path(), now + 1).text.is_some());
    assert_eq!(launch(dir.path(), now + 2).text, None);
}

#[test]
fn a_new_entry_in_the_same_second_as_the_last_reported_one_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now - 5, &entry(now - 5, "first"));
    assert!(launch(dir.path(), now).text.is_some());
    append(dir.path(), now - 5, &entry(now - 5, "second"));
    assert_eq!(launch(dir.path(), now + 1).text.as_deref(), Some(entry(now - 5, "second").as_str()));
}

#[test]
fn a_new_entry_after_a_file_larger_than_the_tail_is_reported_alone() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let big = "x".repeat(20 * 1024);
    for _ in 0..20 {
        append(dir.path(), now - 5, &entry(now - 5, &big));
    }
    assert!(launch(dir.path(), now).text.is_some());
    // The new entry moves the tail past the first ones, all written in the same second.
    append(dir.path(), now - 5, &entry(now - 5, "new"));
    assert_eq!(launch(dir.path(), now + 1).text.as_deref(), Some(entry(now - 5, "new").as_str()));
}

#[test]
fn an_entry_larger_than_the_read_tail_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let crash = entry(now - 5, &"x".repeat(MAX_TAIL_BYTES as usize));
    write(dir.path(), now - 5, &crash);

    let previous = launch(dir.path(), now);
    let found = previous.text.as_deref().unwrap();
    let marker = "[start cut: crash log read limit]\n";
    let end_marker = format!("\n[cut at {MAX_TEXT_BYTES} bytes]\n");
    assert!(found.starts_with(marker));
    assert!(found[marker.len()..].starts_with('x'));
    assert!(found.ends_with(&end_marker));
    assert!(found.len() <= MAX_TEXT_BYTES + end_marker.len());
    assert!(troubleshooting(Some(dir.path()), previous.since).ends_with(found));
    assert_eq!(launch(dir.path(), now + 1).text, None);
}

#[test]
fn text_before_a_header_is_skipped_when_the_read_starts_at_the_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let old = entry(now - 20, "seen before");
    let new = entry(now - 5, "new");
    write(dir.path(), now - 5, &format!("{old}headerless text\n{new}"));

    assert_eq!(entries_since(dir.path(), at(99, old.len() as u64)).as_deref(), Some(new.as_str()));
}

#[test]
fn a_replaced_file_shorter_than_the_mark_is_read_from_its_start() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    std::fs::write(dir.path().join(MARK_FILE), "99 100000\n").unwrap();
    write(dir.path(), now - 5, &entry(now - 5, "boom"));
    assert_eq!(launch(dir.path(), now).text.as_deref(), Some(entry(now - 5, "boom").as_str()));
}

#[test]
fn without_a_mark_only_the_last_week_counts() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now - (FIRST_LOOK_DAYS + 1) * DAY, &entry(now - (FIRST_LOOK_DAYS + 1) * DAY, "long ago"));
    write(dir.path(), now - DAY, &entry(now - DAY, "yesterday"));
    let previous = find_previous(dir.path(), now);
    assert_eq!(previous.since, at(100 - FIRST_LOOK_DAYS, 0));
    assert_eq!(previous.text.as_deref(), Some(entry(now - DAY, "yesterday").as_str()));
}

#[test]
fn a_folder_without_crash_logs_reports_nothing_and_keeps_the_mark_from_then() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let first = launch(dir.path(), now);
    assert_eq!((first.since, first.text), (at(100 - FIRST_LOOK_DAYS, 0), None));
    assert_eq!(std::fs::read_to_string(dir.path().join(MARK_FILE)).unwrap(), format!("{} 0\n", 100 - FIRST_LOOK_DAYS));
    // An entry written after that launch looked is the next launch's.
    write(dir.path(), now + 5, &entry(now + 5, "this session"));
    assert_eq!(launch(dir.path(), now + 10).text.as_deref(), Some(entry(now + 5, "this session").as_str()));
}

#[test]
fn entries_from_several_days_come_oldest_first_and_other_files_are_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now - 2 * DAY, &entry(now - 2 * DAY, "first"));
    write(dir.path(), now + 5, &entry(now + 5, "second"));
    std::fs::write(dir.path().join("crash-x.log"), entry(now - 3, "not a crash log")).unwrap();
    std::fs::write(dir.path().join("vectorcraft.log"), entry(now - 2, "the log")).unwrap();
    let text = entries_since(dir.path(), at(0, 0)).unwrap();
    assert_eq!(text, entry(now - 2 * DAY, "first") + &entry(now + 5, "second"));
}

#[test]
fn a_large_file_is_read_from_its_last_entries_and_the_text_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let big = "x".repeat(20 * 1024);
    let mut text = String::new();
    for i in 0..40 {
        text.push_str(&entry(now - 100 + i, &big));
    }
    assert!(text.len() as u64 > MAX_TAIL_BYTES);
    write(dir.path(), now, &text);
    let found = entries_since(dir.path(), at(0, 0)).unwrap();
    assert!(found.len() <= MAX_TEXT_BYTES, "{}", found.len());
    assert!(found.starts_with("=== VectorCraft"), "the newest complete entries fill the report");
    assert!(found.ends_with(&entry(now - 61, &big)), "the newest entry is kept");
}

#[test]
fn one_entry_larger_than_the_limit_is_cut() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now, &entry(now, &"é".repeat(MAX_TEXT_BYTES)));
    let found = entries_since(dir.path(), at(0, 0)).unwrap();
    assert!(found.starts_with(&format!("=== VectorCraft 1.0.0 (unix {now})\n")));
    assert!(found.ends_with(&format!("\n[cut at {MAX_TEXT_BYTES} bytes]\n")));
}

#[test]
fn a_mark_that_is_not_two_numbers_counts_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    write(dir.path(), now - 5, &entry(now - 5, "boom"));
    let len = entry(now - 5, "boom").len();
    for mark in ["soon\n", "42\n", "42 x\n"] {
        std::fs::write(dir.path().join(MARK_FILE), mark).unwrap();
        let previous = launch(dir.path(), now);
        assert_eq!(previous.since, at(100 - FIRST_LOOK_DAYS, 0), "{mark}");
        assert!(previous.text.is_some(), "{mark}");
        assert_eq!(std::fs::read_to_string(dir.path().join(MARK_FILE)).unwrap(), format!("99 {len}\n"));
    }
}

#[test]
fn the_troubleshooting_text_holds_the_entries_or_says_there_are_none() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    assert!(troubleshooting(Some(dir.path()), at(99, 0)).ends_with(":\nnone\n"));
    assert!(troubleshooting(None, at(0, 0)).ends_with(":\nnone\n"));
    let seen = entry(now - 20, "seen before");
    write(dir.path(), now - 20, &(seen.clone() + &entry(now - 5, "boom")));
    let text = troubleshooting(Some(dir.path()), at(99, seen.len() as u64));
    assert!(text.ends_with(&format!(":\n{}", entry(now - 5, "boom"))), "{text}");
    assert!(!text.contains("seen before"));
}

#[test]
fn a_launch_without_a_log_folder_reads_nothing() {
    let when = UNIX_EPOCH + std::time::Duration::from_secs(100 * DAY);
    let previous = at_launch(None, when);
    assert_eq!((previous.since, previous.text), (at(100, 0), None));
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), 100 * DAY - 5, &entry(100 * DAY - 5, "boom"));
    assert!(at_launch(Some(dir.path()), when).text.is_some());
    assert!(!dir.path().join(MARK_FILE).exists(), "the launch marks nothing before its window is up");
}

#[test]
fn header_lines_are_read_strictly() {
    assert_eq!(header_secs("=== VectorCraft 1.0.0 (unix 42)\n"), Some(42));
    assert_eq!(header_secs("=== VectorCraft  (unix 42)"), Some(42));
    assert_eq!(header_secs("== VectorCraft 1.0.0 (unix 42)"), None);
    assert_eq!(header_secs("=== VectorCraft 1.0.0 (unix )"), None);
    assert_eq!(header_secs("=== VectorCraft 1.0.0 (unix -4)"), None);
    assert_eq!(day_of("crash-20000.log"), Some(20_000));
    assert_eq!(day_of("crash-.log"), None);
    assert_eq!(day_of("crash-2x.log"), None);
}
