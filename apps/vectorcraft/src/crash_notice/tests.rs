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

/// The place in the mark of an older version, or the start of a day.
fn at(day: u64, offset: u64) -> Cursor {
    Cursor { day, offset, entry: None }
}

/// The place after `text`, whose entries are in the file for the day of `secs`.
fn after(text: &str, secs: u64) -> Cursor {
    let last = entries(text, false).pop().unwrap();
    Cursor { day: secs / DAY, offset: text.len() as u64, entry: Some(fingerprint(last.as_bytes())) }
}

/// Rename the file of the day of `secs` as the panic hook does when it is full.
fn move_aside(dir: &Path, secs: u64) {
    let day = secs / DAY;
    std::fs::rename(dir.join(format!("crash-{day}.log")), dir.join(format!("crash-{day}.1.log"))).unwrap();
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
    let new = entry(now - 50, "boom");
    write(dir.path(), now - 50, &(old.clone() + &new));
    std::fs::write(dir.path().join(MARK_FILE), format!("99 {}\n", old.len())).unwrap();
    let previous = launch(dir.path(), now);
    assert_eq!(previous.since, at(99, old.len() as u64));
    assert_eq!(previous.text.as_deref(), Some(new.as_str()));
    let len = std::fs::metadata(dir.path().join("crash-99.log")).unwrap().len();
    let hash = fingerprint(new.as_bytes());
    assert_eq!(std::fs::read_to_string(dir.path().join(MARK_FILE)).unwrap(), format!("99 {len} {hash}\n"));
    // The next launch has nothing new to report.
    let next = launch(dir.path(), now + 10);
    assert_eq!((next.since, next.text), (Cursor { day: 99, offset: len, entry: Some(hash) }, None));
}

#[test]
fn a_renamed_file_is_read_from_the_last_reported_entry_on_and_the_new_file_whole() {
    let now = 100 * DAY;
    let reported = entry(now - 60, "first") + &entry(now - 50, "reported");
    // The new file starts in the second of the last reported entry, and is longer than the mark.
    let unread = entry(now - 50, "same second") + &entry(now - 40, "before the rename");
    let current = entry(now - 50, "after the rename") + &entry(now - 30, &"x".repeat(reported.len()));
    // The mark this version writes, and the one of an older version.
    for mark in [after(&reported, now - 50), at(99, reported.len() as u64)] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), now - 60, &reported);
        mark_reported(dir.path(), &Previous { newest: mark, ..Previous::default() });
        assert_eq!(read_mark(dir.path()), Some(mark));
        append(dir.path(), now - 40, &unread);
        move_aside(dir.path(), now - 40);
        append(dir.path(), now - 30, &current);

        assert_eq!(launch(dir.path(), now).text, Some(format!("{unread}{current}")), "{mark:?}");
        assert_eq!(read_mark(dir.path()), Some(after(&current, now - 30)), "{mark:?}");
        assert_eq!(launch(dir.path(), now + 1).text, None, "{mark:?}");
    }
}

#[test]
fn both_files_of_a_day_are_new_when_neither_has_the_last_reported_entry() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let reported = entry(now - 60, "reported");
    write(dir.path(), now - 60, &reported);
    assert_eq!(launch(dir.path(), now).text, Some(reported));
    let earlier = entry(now - 40, "earlier");
    write(dir.path(), now - 40, &earlier);
    move_aside(dir.path(), now - 40);
    let current = entry(now - 30, "current");
    append(dir.path(), now - 30, &current);
    assert_eq!(launch(dir.path(), now + 1).text, Some(earlier + &current));
}

#[test]
fn an_incomplete_header_keeps_the_mark_in_the_rotated_file() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let earlier = entry(now - 60, "earlier");
    write(dir.path(), now - 60, &earlier);
    move_aside(dir.path(), now - 60);

    let secs = now - 50;
    let current = entry(secs, "current");
    let incomplete = format!("=== VectorCraft 1.0.0 (unix {secs}");
    write(dir.path(), secs, &incomplete);

    assert_eq!(launch(dir.path(), now).text.as_deref(), Some(earlier.as_str()));
    let mark = after(&earlier, now - 60);
    assert_eq!(read_mark(dir.path()), Some(mark));
    assert_eq!(launch(dir.path(), now + 1).text, None);
    assert_eq!(read_mark(dir.path()), Some(mark));

    append(dir.path(), secs, current.strip_prefix(incomplete.as_str()).unwrap());
    assert_eq!(launch(dir.path(), now + 2).text.as_deref(), Some(current.as_str()));
}

#[test]
fn a_file_cut_to_its_latest_entries_reports_only_the_new_ones() {
    let now = 100 * DAY;
    let first = entry(now - 60, &"x".repeat(1000));
    let reported = entry(now - 50, "reported");
    let new = entry(now - 40, "new");
    // The cut leaves the last reported entry, or only the new one.
    for kept in [reported.clone() + &new, new.clone()] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), now - 50, &(first.clone() + &reported));
        assert_eq!(launch(dir.path(), now).text, Some(first.clone() + &reported));
        write(dir.path(), now - 40, &kept);
        assert_eq!(launch(dir.path(), now + 1).text.as_deref(), Some(new.as_str()));
        // The file is renamed as well.
        move_aside(dir.path(), now - 40);
        assert_eq!(launch(dir.path(), now + 2).text, None);
    }
}

#[test]
fn a_cut_that_removes_the_marked_entry_keeps_an_unread_entry_from_the_same_second() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let secs = now - 5;
    let reported = entry(secs, "reported");
    write(dir.path(), secs, &reported);
    assert_eq!(launch(dir.path(), now).text, Some(reported));

    let unread = entry(secs, "unread");
    write(dir.path(), secs, &unread);
    assert_eq!(launch(dir.path(), now + 1).text, Some(unread));
    assert_eq!(launch(dir.path(), now + 2).text, None);
}

#[test]
fn a_moved_mark_matches_the_last_identical_entry() {
    let reported = entry(40, "reported");
    let mark = after(&reported, 40);
    let repeated = Tail::new(reported.repeat(2).into_bytes(), 0);
    assert_eq!(repeated.end_after_cut(mark), Some(repeated.len()));
}

#[test]
fn entries_are_reported_twice_rather_than_never_when_the_mark_fits_two_places() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let (reported, unread) = (entry(now - 60, "reported"), entry(now - 50, "unread"));
    let current = entry(now - 40, "replaced") + &entry(now - 30, "new");
    // An older version's mark is the end of the first entry in both files.
    write(dir.path(), now, &(reported.clone() + &unread));
    move_aside(dir.path(), now);
    write(dir.path(), now, &current);
    let mark = at(100, reported.len() as u64);
    assert_eq!(entries_since(dir.path(), mark), Some(unread + &current));
}

#[test]
fn a_two_number_mark_before_the_rotated_tail_reports_both_files_once() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let secs = now - 5;
    let reported = entry(secs, "reported");
    let unread = entry(secs, "unread in the rotated file");
    let large = entry(secs, &"x".repeat(MAX_TAIL_BYTES as usize));
    write(dir.path(), secs, &format!("{reported}{large}{unread}"));
    move_aside(dir.path(), secs);

    // The old offset is a header start in the current file.
    let current = entry(secs, "replaced") + &entry(secs, "unread in the current file");
    write(dir.path(), secs, &current);
    std::fs::write(dir.path().join(MARK_FILE), format!("99 {}\n", reported.len())).unwrap();
    assert_eq!(launch(dir.path(), now).text, Some(unread + &current));
    assert_eq!(launch(dir.path(), now + 1).text, None);
}

#[test]
fn the_rotated_tail_can_supersede_the_current_snapshot() {
    let first = entry(40, "first");
    let second = entry(50, "second");
    let current = Tail::new(format!("{first}{second}").into_bytes(), 100);
    let unchanged = Tail::new(second.clone().into_bytes(), 100 + first.len() as u64);
    let appended = Tail::new(format!("{second}{}", entry(60, "appended")).into_bytes(), unchanged.start);
    let different = Tail::new(entry(50, "different").into_bytes(), unchanged.start);

    assert!(superseded(&current, Some(&unchanged)));
    assert!(superseded(&current, Some(&appended)));
    assert!(!superseded(&current, Some(&different)));
    assert!(!superseded(&current, Some(&Tail::new(second.into_bytes(), current.len()))));
    assert!(superseded(&Tail::new(Vec::new(), 0), None));
}

#[test]
fn the_last_reported_entry_can_start_before_the_part_that_is_read() {
    let end = "   0: frame\n\n";
    let new = entry(50, "new");
    let reported = after(&entry(40, "reported"), 40);
    let place = |offset| Cursor { offset, ..reported };
    let tail = Tail::new(format!("{end}{new}").into_bytes(), 1000);
    let offset = 1000 + end.len() as u64;
    assert!(tail.ends_at(place(offset)));
    assert_eq!(tail.entries_from(offset).concat(), new);
    // Not where no entry ends, nor before the part that is read.
    assert!(!tail.ends_at(place(offset + 1)));
    assert!(!tail.ends_at(place(999)));
    // In a whole file there is no header before it, so the entry is another one.
    assert!(!Tail::new(format!("{end}{new}").into_bytes(), 0).ends_at(place(end.len() as u64)));
}

#[test]
fn an_unreadable_file_of_the_marked_day_holds_back_what_it_leaves_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let earlier = entry(now - 60, "earlier");
    write(dir.path(), now - 60, &earlier);
    move_aside(dir.path(), now - 60);
    let current = entry(now - 50, "current");
    append(dir.path(), now - 50, &current);
    assert_eq!(launch(dir.path(), now).text, Some(earlier + &current));

    // The last reported entry can be in the unreadable file, so the other one waits.
    let (file, aside) = (dir.path().join("crash-99.log"), dir.path().join("aside"));
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(launch(dir.path(), now + 1).text, None);
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();

    // It is in the file that can be read.
    let older = dir.path().join("crash-99.1.log");
    std::fs::remove_file(&older).unwrap();
    std::fs::create_dir(&older).unwrap();
    append(dir.path(), now - 40, &entry(now - 40, "new"));
    assert_eq!(launch(dir.path(), now + 2).text, Some(entry(now - 40, "new")));
}

#[test]
fn an_unreadable_current_file_leaves_the_rotated_entries_reported() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let earlier = entry(now - 60, "first rotated entry") + &entry(now - 50, "second rotated entry");
    write(dir.path(), now - 50, &earlier);
    move_aside(dir.path(), now - 50);
    let current = entry(now - 40, "first current entry") + &entry(now - 30, "second current entry");
    write(dir.path(), now - 30, &current);
    let file = dir.path().join("crash-99.log");
    let aside = dir.path().join("aside");
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    let later = entry(now, "later day");
    write(dir.path(), now, &later);

    assert_eq!(launch(dir.path(), now).text.as_deref(), Some(earlier.as_str()));
    assert_eq!(read_mark(dir.path()), Some(after(&earlier, now - 50)));

    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    assert_eq!(launch(dir.path(), now + 1).text, Some(current + &later));
    assert_eq!(read_mark(dir.path()), Some(after(&later, now)));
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
    assert!(read_tail(&unreadable).is_err());
    write(dir.path(), now, &later);

    let previous = launch(dir.path(), now);
    assert_eq!(read_mark(dir.path()), Some(after(&earlier, now - 2 * DAY)));
    assert_eq!(previous.text.as_deref(), Some(earlier.as_str()));

    std::fs::remove_dir(&unreadable).unwrap();
    let recovered = entry(now - DAY, "recovered");
    write(dir.path(), now - DAY, &recovered);
    let next = launch(dir.path(), now);
    assert_eq!(next.text.unwrap(), recovered + &later);
    assert_eq!(read_mark(dir.path()), Some(after(&later, now)));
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
    let old = old.trim_end();
    write(dir.path(), now - 5, &format!("{old} continued without a new header\n{new}"));

    assert_eq!(entries_since(dir.path(), after(old, now - 20)).as_deref(), Some(new.as_str()));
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
fn the_day_limit_keeps_both_files_of_each_included_day() {
    let dir = tempfile::tempdir().unwrap();
    let mut expected = String::new();
    for day in (1..=MAX_DAYS + 1).rev() {
        let secs = day as u64 * DAY;
        let earlier = entry(secs, "rotated");
        let current = entry(secs + 1, "current");
        write(dir.path(), secs, &earlier);
        move_aside(dir.path(), secs);
        write(dir.path(), secs + 1, &current);
        if day > 1 {
            expected.insert_str(0, &(earlier + &current));
        }
    }

    assert_eq!(entries_since(dir.path(), at(0, 0)), Some(expected));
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
fn a_mark_that_is_not_two_or_three_numbers_counts_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let now = 100 * DAY;
    let crash = entry(now - 5, "boom");
    write(dir.path(), now - 5, &crash);
    let len = crash.len();
    let hash = fingerprint(crash.as_bytes());
    for mark in ["soon\n", "42\n", "42 x\n", "42 1 x\n", "42 1 2 3\n"] {
        std::fs::write(dir.path().join(MARK_FILE), mark).unwrap();
        let previous = launch(dir.path(), now);
        assert_eq!(previous.since, at(100 - FIRST_LOOK_DAYS, 0), "{mark}");
        assert!(previous.text.is_some(), "{mark}");
        assert_eq!(std::fs::read_to_string(dir.path().join(MARK_FILE)).unwrap(), format!("99 {len} {hash}\n"));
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
    assert_eq!(day_of("crash-20000.1.log"), Some(20_000));
    assert_eq!(day_of("crash-20000.2.log"), None);
    assert_eq!(day_of("crash-.1.log"), None);
    assert_eq!(day_of("crash-.log"), None);
    assert_eq!(day_of("crash-2x.log"), None);
}

#[test]
fn an_entry_fingerprint_uses_fnv1a_64() {
    assert_eq!(fingerprint(b"a"), 0xaf63_dc4c_8601_ec8c);
}
