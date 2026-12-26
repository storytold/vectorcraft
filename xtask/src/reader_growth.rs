//! `cargo xtask reader-growth`: every file reader takes time and memory in proportion to the file.
//!
//! The engine's `reader_growth` test holds a table of files made of repeated parts, for each reader
//! (`crates/engine/tests/reader_growth/cases.rs`). This command builds it in release mode and reads
//! each file with a number of parts and with four times as many, raising the number until the
//! larger file takes [`ENOUGH_MS`]. Each read runs in a process of its own, which is stopped after
//! [`STOP`]. The time of a size is the best of [`RUNS`] reads; it is the time the process spent on
//! the processor, so other programs on the machine change it little. A case fails when
//!
//! - the larger file takes more than [`MOST_GROWTH`] times as long, what a file of one part takes
//!   left out: in proportion is 4, a square 16;
//! - a read is stopped or its process ends without a result;
//! - the larger file's reader asks for more than [`MOST_GROWTH`] times the memory in all, counted
//!   the same way, or holds more at once for each byte of the file than the case allows;
//! - the file of one part or the smallest file isn't read, so the case measures nothing;
//! - a larger file is refused for another reason than the limit the case names.
//!
//! A larger file that takes less than [`FLOOR_MS`] is too quick for its growth to count: only its
//! memory is compared, and the table says so.
//!
//! A reader may refuse the larger file at the limit its case names, or read the start of it. The time
//! it takes to do that is compared the same way, and so are the sizes read on the way there. Cases run
//! side by side, and one that fails runs again by itself before it counts. Times depend on the
//! machine, so this isn't part of `cargo xtask ci`; `.github/workflows/reader-growth.yml` runs it on
//! a schedule.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::cargo;

/// How many times the time, and the memory asked for, four times the parts may take.
const MOST_GROWTH: f64 = 8.0;
/// The shortest time of the larger file whose growth counts.
const FLOOR_MS: f64 = 100.0;
/// The time of the larger file at which the number of parts isn't raised any more.
const ENOUGH_MS: f64 = 1000.0;
/// The largest file the number of parts is raised for.
const MOST_BYTES: u64 = 64 << 20;
/// How many reads give a size's time.
const RUNS: usize = 3;
/// How long one process may run.
const STOP: Duration = Duration::from_secs(60);
/// The most cases run at once.
const MOST_AT_ONCE: usize = 16;
/// What the test writes before its JSON.
const ROW_PREFIX: &str = "reader-growth-row ";
const BUILD: [&str; 8] = ["test", "-p", "vectorcraft-engine", "--release", "--test", "reader_growth", "--no-run", "--message-format=json"];

/// A row of the test's table.
#[derive(Clone, Debug, PartialEq)]
struct Case {
    name: String,
    /// The fewest and the most parts of its files.
    start: u64,
    most: u64,
    /// The most bytes held for each byte of the file.
    memory: u64,
    /// Words of the error a larger file is refused with at the reader's own limit.
    limit: Option<String>,
}

impl Case {
    /// Whether no larger pair is read after `pair`.
    fn ends_at(&self, pair: &Pair) -> bool {
        let Pair { parts, large, .. } = pair;
        large.ms >= ENOUGH_MS || parts * 16 > self.most || large.bytes > MOST_BYTES || large.error.is_some()
    }
}

/// One read of a file.
#[derive(Clone, Debug, PartialEq)]
struct Read {
    /// The time on the processor.
    ms: f64,
    bytes: u64,
    /// The most bytes held at once.
    peak: u64,
    /// All the bytes asked for.
    total: u64,
    /// Why the reader refused the file.
    error: Option<String>,
}

/// The two sizes a case compares.
#[derive(Clone, Debug, PartialEq)]
struct Pair {
    parts: u64,
    /// A file of one part: the time and memory that don't grow.
    once: Read,
    small: Read,
    large: Read,
}

impl Pair {
    fn growth(&self) -> f64 {
        // The rest of the smaller file's time counts for a tenth of it at least: a time that is
        // all steady cost says nothing about growth.
        let small = (self.small.ms - self.once.ms).max(self.small.ms / 10.0).max(f64::MIN_POSITIVE);
        (self.large.ms - self.once.ms).max(0.0) / small
    }

    /// The bytes held for each byte of the larger file.
    fn memory(&self) -> f64 {
        self.large.peak.saturating_sub(self.once.peak) as f64 / self.large.bytes.max(1) as f64
    }

    /// How many times the bytes the larger file asks for.
    fn asked(&self) -> f64 {
        let small = self.small.total.saturating_sub(self.once.total).max(1);
        self.large.total.saturating_sub(self.once.total) as f64 / small as f64
    }

    /// Whether the larger file takes too little time for its growth to count.
    fn too_quick(&self) -> bool {
        self.large.ms < FLOOR_MS
    }

    /// What the table says after the numbers of a case that passed.
    fn note(&self) -> String {
        match &self.large.error {
            Some(e) => format!("  refused at 4×: {e}"),
            None if self.too_quick() => "  too quick to compare".into(),
            None => String::new(),
        }
    }

    /// Why `case` fails with these reads, if it does.
    fn problem(&self, case: &Case) -> Option<String> {
        let Self { small, large, .. } = self;
        if let Some(e) = &large.error
            && case.limit.as_ref().is_none_or(|limit| !e.contains(limit.as_str()))
        {
            return Some(format!("{} bytes were refused, not at a limit the case names: {e}", large.bytes));
        }
        if self.asked() > MOST_GROWTH {
            return Some(format!("{} bytes asked for {:.1} times the memory that {} bytes did", large.bytes, self.asked(), small.bytes));
        }
        if !self.too_quick() && self.growth() > MOST_GROWTH {
            let growth = self.growth();
            return Some(format!(
                "{} bytes took {:.0} ms and {} bytes {:.0} ms, {growth:.1} times as long",
                small.bytes, small.ms, large.bytes, large.ms
            ));
        }
        (self.memory() > case.memory as f64)
            .then(|| format!("{} bytes held {:.1} times their size in memory; {} is the most", large.bytes, self.memory(), case.memory))
    }
}

/// `cargo xtask reader-growth [<words in a case's name>]`.
pub fn run(args: &[&str]) -> Result<(), String> {
    if let Some(option) = args.iter().find(|a| a.starts_with('-')) {
        return Err(format!("unknown option `{option}`: cargo xtask reader-growth [<words in a case's name>]"));
    }
    let exe = build()?;
    let cases = cases(&row(&exe, &[])?.ok_or("the list of cases took too long")?)?;
    let cases = chosen(cases, &args.join(" "))?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let first = side_by_side(&cases, (cores / 2).clamp(1, MOST_AT_ONCE), &|case| check(case, &mut |parts| read(&exe, case, parts)));
    let mut failed = 0;
    println!("{:<46} {:>9} {:>10} {:>10} {:>8} {:>8}", "reader and file", "parts", "ms", "ms at 4×", "growth", "memory");
    for (case, result) in cases.iter().zip(first) {
        let result = result.or_else(|_| check(case, &mut |parts| read(&exe, case, parts)));
        match result {
            Ok(p) => println!(
                "{:<46} {:>9} {:>10.1} {:>10.1} {:>7.1}× {:>7.1}×{}",
                case.name,
                p.parts,
                p.small.ms,
                p.large.ms,
                p.growth(),
                p.memory(),
                p.note()
            ),
            Err(why) => {
                failed += 1;
                println!("{:<46} FAILED: {why}", case.name);
            }
        }
    }
    if failed > 0 {
        return Err(format!("{failed} of {} cases failed", cases.len()));
    }
    println!("OK: no reader of {} cases takes time or memory out of proportion to the file.", cases.len());
    Ok(())
}

/// The cases whose name holds `words`; all of them for no words.
fn chosen(cases: Vec<Case>, words: &str) -> Result<Vec<Case>, String> {
    let names = cases.iter().map(|c| c.name.clone()).collect::<Vec<_>>().join("\n  ");
    let kept: Vec<Case> = cases.into_iter().filter(|c| c.name.contains(words)).collect();
    if kept.is_empty() { Err(format!("no case is named `{words}`; the cases are\n  {names}")) } else { Ok(kept) }
}

/// Compares two sizes of `case`, each read with `read`: the pair, or why the case fails.
fn check(case: &Case, read: &mut dyn FnMut(u64) -> Result<Read, String>) -> Result<Pair, String> {
    let first = read(1)?;
    let once = best(1, first, read)?;
    if let Some(e) = &once.error {
        return Err(format!("the file of one part isn't read: {e}"));
    }
    let mut parts = case.start;
    let mut small = read(parts)?;
    if let Some(e) = &small.error {
        return Err(format!("the smallest file isn't read: {e}"));
    }
    loop {
        let mut pair = Pair { parts, once: once.clone(), small, large: read(parts * 4)? };
        // A pair on the way that fails is read again too: a reader that stops at a limit of its own
        // would hide it at the next size.
        if case.ends_at(&pair) || pair.problem(case).is_some() {
            pair = settle(pair, read)?;
            if let Some(why) = pair.problem(case) {
                return Err(why);
            }
            // One slow read doesn't end the sizes: the best times decide.
            if case.ends_at(&pair) {
                return Ok(pair);
            }
        }
        (parts, small) = (parts * 4, pair.large);
    }
}

/// `first`, a read of the file with `parts` parts, with the best time of [`RUNS`] reads.
fn best(parts: u64, first: Read, read: &mut dyn FnMut(u64) -> Result<Read, String>) -> Result<Read, String> {
    let mut best = first;
    for _ in 1..RUNS {
        best.ms = best.ms.min(read(parts)?.ms);
    }
    Ok(best)
}

/// `pair` with the best times of its two sizes.
fn settle(pair: Pair, read: &mut dyn FnMut(u64) -> Result<Read, String>) -> Result<Pair, String> {
    let small = best(pair.parts, pair.small, read)?;
    let large = best(pair.parts * 4, pair.large, read)?;
    Ok(Pair { small, large, ..pair })
}

/// `work` on each of `items`, at most `at_once` at a time, with the results in their order.
fn side_by_side<T: Sync, R: Send>(items: &[T], at_once: usize, work: &(dyn Fn(&T) -> R + Sync)) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..at_once {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let result = work(item);
                    done.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((i, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

/// Builds the engine's `reader_growth` test and returns its program.
fn build() -> Result<PathBuf, String> {
    let what = format!("cargo {}", BUILD.join(" "));
    eprintln!("$ {what}");
    let out = cargo().args(BUILD).stderr(Stdio::inherit()).output().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!("{what}: exited with {}", out.status));
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["target"]["name"] == "reader_growth")
        .find_map(|v| v["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| format!("{what} named no reader_growth test program"))
}

/// The table the test lists.
fn cases(list: &Value) -> Result<Vec<Case>, String> {
    let case = |v: &Value| {
        let case = Case {
            name: v["name"].as_str()?.to_owned(),
            start: v["start"].as_u64()?,
            most: v["most"].as_u64()?,
            memory: v["memory"].as_u64()?,
            limit: v["limit"].as_str().map(str::to_owned),
        };
        // Two sizes must fit under the most parts, or there is nothing to compare.
        (case.start > 0 && case.start * 4 <= case.most).then_some(case)
    };
    let list = list.as_array().ok_or("the test gave no list of cases")?;
    list.iter().map(|v| case(v).ok_or_else(|| format!("not a case: {v}"))).collect()
}

/// Reads the file of `case` with `parts` parts in a process of its own.
fn read(exe: &Path, case: &Case, parts: u64) -> Result<Read, String> {
    let count = parts.to_string();
    let env = [("VECTORCRAFT_READER_GROWTH_CASE", case.name.as_str()), ("VECTORCRAFT_READER_GROWTH_PARTS", &count)];
    let v = row(exe, &env)?.ok_or_else(|| format!("stopped after {} seconds with {parts} parts", STOP.as_secs()))?;
    let (Some(ms), Some(bytes), Some(peak), Some(total)) = (v["ms"].as_f64(), v["bytes"].as_u64(), v["peak"].as_u64(), v["total"].as_u64()) else {
        return Err(format!("not a result: {v}"));
    };
    Ok(Read { ms, bytes, peak, total, error: v["error"].as_str().map(str::to_owned) })
}

/// Runs the test's `row` with `env` and gives its JSON; `None` when it was stopped after [`STOP`].
fn row(exe: &Path, env: &[(&str, &str)]) -> Result<Option<Value>, String> {
    let mut child = Command::new(exe)
        .args(["row", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env_remove("VECTORCRAFT_READER_GROWTH_CASE")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("start {}: {e}", exe.display()))?;
    let pipe = child.stdout.take();
    let output = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut text);
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| format!("wait for the reading process: {e}"))? {
            Some(status) => break Some(status),
            None if start.elapsed() < STOP => std::thread::sleep(Duration::from_millis(5)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = output.join().unwrap_or_default();
    let Some(status) = status else { return Ok(None) };
    result(&text).map(Some).ok_or_else(|| format!("the reading process ended without a result ({status})"))
}

/// The JSON after [`ROW_PREFIX`]: the test harness can write on the same line before it.
fn result(text: &str) -> Option<Value> {
    text.lines().find_map(|l| l.split_once(ROW_PREFIX)).and_then(|(_, json)| serde_json::from_str(json).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case() -> Case {
        Case { name: "svg: paths".into(), start: 10, most: 10 << 20, memory: 50, limit: Some("too many parts".into()) }
    }

    /// A reader of files of 100 bytes a part that takes `ms(parts)` and holds `held` bytes a byte.
    fn reader(ms: impl Fn(f64) -> f64, held: u64) -> impl FnMut(u64) -> Result<Read, String> {
        move |parts| Ok(Read { ms: ms(parts as f64), bytes: parts * 100, peak: parts * 100 * held, total: parts * 100 * held, error: None })
    }

    #[test]
    fn a_time_in_proportion_passes_and_a_square_fails() {
        let p = check(&case(), &mut reader(|n| n / 100.0, 3)).unwrap();
        // 10, 40, 160 … parts: the larger file is the first to take a second.
        assert_eq!((p.parts, p.growth().round(), p.memory().round()), (40_960, 4.0, 3.0));
        let e = check(&case(), &mut reader(|n| n * n / 10_000.0, 3)).unwrap_err();
        assert!(e.contains("16.0 times as long"), "{e}");
    }

    #[test]
    fn a_steady_cost_hides_no_square() {
        // Every file takes 150 ms at least: 640 parts take 218 ms and 2560 take 1242 ms, 5.7 times
        // as long, but 16 times without the steady cost.
        let e = check(&case(), &mut reader(|n| 150.0 + n * n / 6000.0, 3)).unwrap_err();
        assert!(e.contains("16.0 times as long"), "{e}");
        assert_eq!(check(&case(), &mut reader(|n| 150.0 + n / 10.0, 3)).unwrap().growth().round(), 4.0);
    }

    #[test]
    fn the_best_of_three_reads_counts() {
        let mut larger = 0;
        let mut slow_once = |parts: u64| {
            larger += usize::from(parts == 160);
            // The first read of the larger size is slowed by something else on the machine.
            let ms = if parts == 160 && larger == 1 { 50_000.0 } else { parts as f64 * 10.0 };
            Ok(Read { ms, bytes: parts, peak: 1, total: 1, error: None })
        };
        assert_eq!(check(&case(), &mut slow_once).unwrap().large.ms, 1600.0);
        assert_eq!(larger, 3);
    }

    #[test]
    fn a_slow_first_read_does_not_end_the_sizes() {
        // 2560 parts take 7 ms, too quick to compare; their first read takes a second longer.
        let mut reads = 0;
        let mut slow_once = |parts: u64| {
            reads += usize::from(parts == 2560);
            let late = if parts == 2560 && reads == 1 { 1000.0 } else { 0.0 };
            reader(|n| n * n / 1_000_000.0 + late, 1)(parts)
        };
        let e = check(&case(), &mut slow_once).unwrap_err();
        assert!(e.contains("256000 bytes took 7 ms and 1024000 bytes 105 ms, 16.0 times as long"), "{e}");
    }

    #[test]
    fn a_file_that_holds_too_much_memory_fails() {
        let e = check(&case(), &mut reader(|n| n, 51)).unwrap_err();
        assert!(e.contains("times their size in memory; 50 is the most"), "{e}");
        // What a file of one part holds isn't counted for the others.
        let steady = |parts: u64| Ok(Read { ms: 1.0, bytes: parts, peak: 9_000_000 + parts * 50, total: 1, error: None });
        assert_eq!(check(&case(), &mut { steady }).unwrap().memory().round(), 50.0);
    }

    #[test]
    fn a_reader_that_asks_for_a_square_of_memory_fails_past_the_smallest_sizes() {
        // It holds little at once, and up to 640 parts the total grows in proportion.
        let copies = |parts: u64| Ok(Read { ms: 1.0, bytes: parts, peak: 1, total: 9000 + parts.max(parts * parts / 640), error: None });
        let e = check(&case(), &mut { copies }).unwrap_err();
        assert!(e.contains("2560 bytes asked for 16.0 times the memory that 640 bytes did"), "{e}");
        let steady = |parts: u64| Ok(Read { ms: 1.0, bytes: parts, peak: 1, total: 9000 + parts * 50, error: None });
        assert_eq!(check(&case(), &mut { steady }).unwrap().asked().round(), 4.0);
    }

    #[test]
    fn a_larger_file_refused_for_another_reason_than_the_limit_fails() {
        let refuses =
            |why: &'static str| move |parts: u64| Ok(Read { ms: 1.0, bytes: parts, peak: 1, total: 1, error: (parts > 40).then(|| why.to_owned()) });
        assert!(check(&case(), &mut refuses("too many parts (at most 40)")).is_ok());
        let e = check(&case(), &mut refuses("damaged file")).unwrap_err();
        assert_eq!(e, "160 bytes were refused, not at a limit the case names: damaged file");
        let e = check(&Case { limit: None, ..case() }, &mut refuses("too many parts")).unwrap_err();
        assert!(e.ends_with("too many parts"), "{e}");
    }

    #[test]
    fn a_smallest_file_that_is_refused_fails() {
        let refuse = |refused: u64| {
            move |parts: u64| Ok(Read { ms: 1.0, bytes: parts, peak: 1, total: 1, error: (parts == refused).then(|| "not a drawing".into()) })
        };
        assert_eq!(check(&case(), &mut refuse(10)).unwrap_err(), "the smallest file isn't read: not a drawing");
        // What refusing a file takes says nothing about the steady cost of reading one.
        assert_eq!(check(&case(), &mut refuse(1)).unwrap_err(), "the file of one part isn't read: not a drawing");
    }

    #[test]
    fn a_larger_file_read_in_no_time_is_marked() {
        let quick = check(&Case { most: 40, ..case() }, &mut reader(|n| n * n / 100.0, 1)).unwrap();
        assert_eq!((quick.large.ms, quick.note().as_str()), (16.0, "  too quick to compare"));
        assert_eq!(check(&case(), &mut reader(|n| n / 100.0, 1)).unwrap().note(), "");
        let refused = Pair { large: Read { error: Some("too many parts".into()), ..quick.large.clone() }, ..quick };
        assert_eq!(refused.note(), "  refused at 4×: too many parts");
    }

    #[test]
    fn a_larger_file_refused_at_a_limit_is_compared_by_the_time_it_took() {
        let limited = |ms: f64| {
            move |parts: u64| {
                let past = parts > 40;
                let ms = if past { ms } else { parts as f64 };
                Ok(Read { ms, bytes: parts, peak: 1, total: 1, error: past.then(|| "too many parts".into()) })
            }
        };
        let p = check(&case(), &mut limited(90.0)).unwrap();
        assert_eq!((p.parts, p.large.error.as_deref()), (40, Some("too many parts")));
        assert!(check(&case(), &mut limited(500.0)).unwrap_err().contains("160 bytes 500 ms"));
    }

    #[test]
    fn a_refusal_hides_no_square_below_the_limit() {
        // 40 parts take 16 ms and 160 take 256 ms; 640 are refused at once.
        let mut limited = |parts: u64| {
            let past = parts > 160;
            let ms = if past { 1.0 } else { (parts * parts) as f64 / 100.0 };
            Ok(Read { ms, bytes: parts, peak: 1, total: 1, error: past.then(|| "too many parts".into()) })
        };
        assert!(check(&case(), &mut limited).unwrap_err().contains("160 bytes 256 ms, 16.0 times as long"));
    }

    #[test]
    fn a_reader_that_stops_at_a_limit_hides_no_square_below_it() {
        // 160 parts take 128 ms and 640 take 2048; a file of more parts than 400 is read up to there.
        let e = check(&case(), &mut reader(|n| n.min(400.0).powi(2) / 200.0, 1)).unwrap_err();
        assert!(e.contains("16000 bytes 128 ms, 16.0 times as long"), "{e}");
    }

    #[test]
    fn a_stopped_read_fails_the_case() {
        let mut stops = |parts: u64| if parts > 40 { Err("stopped".into()) } else { reader(|_| 1.0, 1)(parts) };
        assert_eq!(check(&case(), &mut stops).unwrap_err(), "stopped");
    }

    #[test]
    fn sizes_stay_within_the_cases_most_parts() {
        let mut largest = 0;
        let mut quick = |parts: u64| {
            largest = largest.max(parts);
            reader(|_| 0.1, 1)(parts)
        };
        check(&Case { most: 700, ..case() }, &mut quick).unwrap();
        assert_eq!(largest, 640);
    }

    #[test]
    fn cases_without_two_sizes_are_refused() {
        let list = |most: u64| serde_json::json!([{"name": "svg: paths", "start": 10, "most": most, "memory": 50}]);
        assert_eq!(cases(&list(40)).unwrap(), [Case { most: 40, limit: None, ..case() }]);
        assert!(cases(&list(39)).unwrap_err().contains("svg: paths"));
        assert!(cases(&serde_json::json!({})).is_err());
    }

    #[test]
    fn words_choose_cases_and_must_match_one() {
        let all = vec![case(), Case { name: "pdf: pages".into(), ..case() }];
        assert_eq!(chosen(all.clone(), "").unwrap().len(), 2);
        assert_eq!(chosen(all.clone(), "pdf").unwrap()[0].name, "pdf: pages");
        assert!(chosen(all, "docx").unwrap_err().contains("svg: paths"));
        assert!(run(&["--fast"]).unwrap_err().contains("unknown option `--fast`"));
    }

    #[test]
    fn results_keep_the_order_of_the_items() {
        let items: Vec<u64> = (0..50).collect();
        assert_eq!(side_by_side(&items, 4, &|i| i * 2), items.iter().map(|i| i * 2).collect::<Vec<_>>());
    }

    #[test]
    fn a_result_after_the_harness_text_is_found() {
        assert_eq!(result("running 1 test\ntest row ... reader-growth-row {\"ms\":2}\nok").unwrap()["ms"], 2);
        assert_eq!(result("running 1 test\n"), None);
    }
}
