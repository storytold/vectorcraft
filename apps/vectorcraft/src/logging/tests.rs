use super::*;
use craft::platform::logs::{KEEP, LogFile, MAX_FILE_BYTES, MAX_PENDING, Sink, format_line, rotate};
use log::LevelFilter;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

struct TestPath {
    _parent: tempfile::TempDir,
    path: PathBuf,
}

impl std::ops::Deref for TestPath {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for TestPath {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

fn temp_dir(tag: &str) -> TestPath {
    let parent = tempfile::Builder::new().prefix(&format!("vectorcraft-logging-{tag}-")).tempdir().unwrap();
    let path = parent.path().join("log");
    TestPath { _parent: parent, path }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read log")
}

/// The HTTP client asks `enabled` before it writes, and a record can come without asking, so both are refused, however
/// `RUST_LOG` names the target.
#[test]
fn no_filter_logs_what_the_http_client_sends_and_receives() {
    use log::{Level, Log as _, Metadata, Record};
    let dir = temp_dir("secrets");
    for spec in ["trace", "ureq_proto::util=trace,ureq::util=trace,ureq::run=trace", "ureq_proto*=trace,ureq*=trace"] {
        let logger = SafeLogger(AppLogger::new(NAMES, Filter::parse(spec), false));
        let path = logger.0.attach_dir(&dir).unwrap();
        let log = |target: &str, level: Level, text: &str| {
            logger.log(&Record::builder().target(target).level(level).args(format_args!("{text}")).build());
            logger.enabled(&Metadata::builder().target(target).level(level).build())
        };
        assert!(!log("ureq_proto::util", Level::Trace, "raw-bytes"), "{spec}");
        assert!(!log("ureq_proto::util", Level::Debug, "raw-bytes"), "{spec}");
        assert!(!log("ureq::util", Level::Trace, "whole-address"), "{spec}");
        assert!(!log("ureq::util", Level::Debug, "short-address"), "{spec}");
        assert!(log("ureq::run", Level::Debug, "client-state"), "{spec}");
        let written = read(&path);
        assert!(written.contains("client-state"), "{written}");
        assert!(!written.contains("raw-bytes") && !written.contains("address"), "{written}");
    }
}

#[test]
fn the_default_filter_shows_vectorcraft_info_and_other_crates_warnings() {
    assert_eq!(NAMES.default_filter(), "warn,vectorcraft*=info");
    let f = Filter::parse(&NAMES.default_filter());
    assert_eq!(f.level_for("vectorcraft"), LevelFilter::Info);
    assert_eq!(f.level_for("vectorcraft::window"), LevelFilter::Info);
    assert_eq!(f.level_for("vectorcraft_engine::guard"), LevelFilter::Info);
    assert_eq!(f.level_for("vectorcraft_ui_egui::io"), LevelFilter::Info);
    assert_eq!(f.level_for("wgpu_core::device"), LevelFilter::Warn);
    assert_eq!(f.level_for("naga"), LevelFilter::Warn);
    assert_eq!(f.max(), LevelFilter::Info);
}

#[test]
fn directives_follow_env_logger_and_the_most_specific_one_wins() {
    let f = Filter::parse("info,wgpu_core=error,vectorcraft_render=trace,vectorcraft_render::tiles=off");
    assert_eq!(f.level_for("eframe"), LevelFilter::Info);
    assert_eq!(f.level_for("wgpu_core::instance"), LevelFilter::Error);
    assert_eq!(f.level_for("vectorcraft_render::canvas"), LevelFilter::Trace);
    assert_eq!(f.level_for("vectorcraft_render::tiles"), LevelFilter::Off);
    assert_eq!(f.max(), LevelFilter::Trace);
    // A module name is matched at `::` boundaries, not as a bare prefix.
    assert_eq!(f.level_for("wgpu_core_extra"), LevelFilter::Info);
    // A trailing `*` is a prefix.
    assert_eq!(Filter::parse("vectorcraft*=debug").level_for("vectorcraft_text::shape"), LevelFilter::Debug);
    assert_eq!(Filter::parse("vectorcraft*=debug").level_for("eframe"), LevelFilter::Error);
    // A bare target name sets that target to the most verbose level, as env_logger does.
    assert_eq!(Filter::parse("naga").level_for("naga::front"), LevelFilter::Trace);
    assert_eq!(Filter::parse("naga").level_for("eframe"), LevelFilter::Error);
    // Levels are case-insensitive and surrounding blanks are ignored.
    assert_eq!(Filter::parse(" WARN , vectorcraft = Debug ").level_for("vectorcraft"), LevelFilter::Debug);
    assert_eq!(Filter::parse(" WARN , vectorcraft = Debug ").level_for("eframe"), LevelFilter::Warn);
}

#[test]
fn hostile_specs_never_panic_and_fall_back_sensibly() {
    let long = "x".repeat(100_000);
    let many = "a=info,".repeat(10_000);
    for spec in [
        "",
        ",,,",
        "=",
        "==",
        "=debug",
        "vectorcraft=",
        "nonsense=loud",
        "🦀=info",
        "*",
        "*=",
        "=*",
        "a=b=c",
        "warn,,vectorcraft=DEBUG",
        "\0",
        "é::ü=trace",
        &long,
        &many,
    ] {
        let f = Filter::parse(spec);
        for target in ["", "vectorcraft", "🦀", "a::b", "*"] {
            let _ = f.level_for(target);
        }
        let _ = f.max();
    }
    assert_eq!(Filter::parse("warn,,vectorcraft=DEBUG").level_for("vectorcraft"), LevelFilter::Debug);
    // An unknown level is skipped: that target keeps the default.
    assert_eq!(Filter::parse("nonsense=loud").level_for("nonsense"), LevelFilter::Error);
    assert_eq!(Filter::parse("vectorcraft=").level_for("vectorcraft"), LevelFilter::Error);
    assert_eq!(Filter::parse("=debug").max(), LevelFilter::Error);
    assert_eq!(Filter::parse("🦀=info").level_for("🦀::claw"), LevelFilter::Info);
}

#[test]
fn timestamps_are_utc_with_milliseconds() {
    assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_millis(1_791_446_357_728)), "2026-10-08T07:59:17.728Z");
    // Leap day, and the day after it.
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_709_164_800)), "2024-02-29T00:00:00.000Z");
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_709_251_199)), "2024-02-29T23:59:59.000Z");
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_709_251_200)), "2024-03-01T00:00:00.000Z");
    // 2000 is a leap year (divisible by 400), 2100 is not.
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(4_107_542_400)), "2100-03-01T00:00:00.000Z");
    // Before the epoch (a clock set wrong) clamps instead of panicking.
    assert_eq!(timestamp(UNIX_EPOCH - Duration::from_secs(5)), "1970-01-01T00:00:00.000Z");
    // Far-future instants keep their full year through the 400-year cycle. Windows' SystemTime
    // can't hold these instants, so they are only checked where they exist.
    // `u64::MAX / 2` seconds == `i64::MAX` seconds.
    if let Some(far) = UNIX_EPOCH.checked_add(Duration::from_secs(u64::MAX / 2)) {
        assert_eq!(timestamp(far), "292277026596-12-04T15:30:07.000Z");
    }
    // Years past 9999 keep the plain zero-padded year (no `+`).
    assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(253_402_300_800)), "10000-01-01T00:00:00.000Z");
    if let Some(far) = UNIX_EPOCH.checked_add(Duration::from_secs(10_000_000_000_000)) {
        assert_eq!(timestamp(far), "318857-05-20T17:46:40.000Z");
    }
}

#[test]
fn a_line_carries_time_level_thread_target_and_message() {
    assert_eq!(
        format_line("2026-10-08T07:59:17.728Z", log::Level::Info, "main", "vectorcraft", "rendering with Mesa (Vulkan, IntegratedGpu)"),
        "2026-10-08T07:59:17.728Z INFO  [main] vectorcraft: rendering with Mesa (Vulkan, IntegratedGpu)\n"
    );
    // The line breaks of a message are written as escapes, so a record is one line.
    assert!(format_line("t", log::Level::Error, "w", "x", "a\nb\n").ends_with("x: a\\nb\n"));
}

#[test]
fn rotation_keeps_the_previous_logs_and_starts_an_empty_file() {
    let dir = temp_dir("rotate");
    for run in 1..=4 {
        let LogFile { path, .. } = rotate(&dir, NAMES).expect("rotate");
        assert_eq!(path, dir.join("vectorcraft.log"));
        assert_eq!(read(&path), "");
        std::fs::write(&path, format!("run {run}")).expect("write");
    }
    assert_eq!(read(&dir.join("vectorcraft.log")), "run 4");
    assert_eq!(read(&dir.join("vectorcraft.1.log")), "run 3");
    assert_eq!(read(&dir.join("vectorcraft.2.log")), "run 2");
    assert!(!dir.join("vectorcraft.3.log").exists(), "only {KEEP} old logs are kept");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rotation_into_an_unusable_directory_is_an_error_not_a_panic() {
    let dir = temp_dir("blocked");
    std::fs::create_dir_all(dir.parent().expect("parent")).expect("tmp");
    std::fs::write(&dir, "a file where the directory should be").expect("block");
    assert!(rotate(&dir, NAMES).is_err());
    let _ = std::fs::remove_file(&dir);
}

#[test]
fn lines_logged_before_the_file_exists_are_written_when_it_is_attached() {
    let dir = temp_dir("pending");
    let LogFile { path, file, .. } = rotate(&dir, NAMES).expect("rotate");
    let mut sink = Sink::new(MAX_FILE_BYTES);
    sink.write("early 1\n");
    sink.write("early 2\n");
    sink.attach(file);
    sink.write("late\n");
    assert_eq!(read(&path), "early 1\nearly 2\nlate\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_pending_buffer_is_bounded_and_says_how_much_it_dropped() {
    let dir = temp_dir("bounded");
    let LogFile { path, file, .. } = rotate(&dir, NAMES).expect("rotate");
    let mut sink = Sink::new(MAX_FILE_BYTES);
    for i in 0..MAX_PENDING + 5 {
        sink.write(&format!("line {i}\n"));
    }
    sink.attach(file);
    let text = read(&path);
    assert_eq!(text.lines().filter(|l| l.starts_with("line ")).count(), MAX_PENDING);
    assert!(text.contains("5 earlier log lines were dropped"), "{text}");
    assert!(text.contains("line 0\n") && !text.contains(&format!("line {MAX_PENDING}\n")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exactly_a_full_pending_buffer_drops_nothing() {
    let dir = temp_dir("full");
    let LogFile { path, file, .. } = rotate(&dir, NAMES).expect("rotate");
    let mut sink = Sink::new(MAX_FILE_BYTES);
    for i in 0..MAX_PENDING {
        sink.write(&format!("line {i}\n"));
    }
    sink.attach(file);
    let text = read(&path);
    assert_eq!(text.lines().count(), MAX_PENDING);
    assert!(!text.contains("dropped"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_file_stops_at_its_size_cap_with_one_note() {
    let dir = temp_dir("cap");
    let LogFile { path, file, .. } = rotate(&dir, NAMES).expect("rotate");
    let mut sink = Sink::new(100);
    sink.attach(file);
    for i in 0..50 {
        sink.write(&format!("line {i:02} with some padding\n"));
    }
    let text = read(&path);
    assert_eq!(text.lines().filter(|l| l.starts_with("line ")).count(), 3, "{text}");
    assert_eq!(text.matches("log file reached").count(), 1, "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_logger_filters_records_and_writes_them_to_the_attached_file() {
    use log::Log;
    let dir = temp_dir("logger");
    let logger = AppLogger::new(NAMES, Filter::parse(&NAMES.default_filter()), false);
    let record = |level, target: &'static str, msg: &'static str| {
        logger.log(&log::Record::builder().level(level).target(target).args(format_args!("{msg}")).build());
    };
    record(log::Level::Info, "vectorcraft", "before the settings directory");
    record(log::Level::Info, "wgpu_core::device", "too chatty");
    let path = logger.attach_dir(&dir).expect("attach");
    assert_eq!(path, dir.join("vectorcraft.log"));
    record(log::Level::Warn, "wgpu_hal::vulkan", "a real warning");
    record(log::Level::Error, "vectorcraft_engine::guard", "recovered from a panic: boom");
    record(log::Level::Debug, "vectorcraft", "below info");
    let text = read(&path);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].contains(" INFO  [") && lines[0].ends_with("vectorcraft: before the settings directory"), "{text}");
    assert!(lines[1].ends_with("wgpu_hal::vulkan: a real warning"), "{text}");
    assert!(lines[2].contains(" ERROR [") && lines[2].ends_with("vectorcraft_engine::guard: recovered from a panic: boom"), "{text}");
    assert!(logger.enabled(&log::Metadata::builder().level(log::Level::Info).target("vectorcraft_ui_egui").build()));
    assert!(!logger.enabled(&log::Metadata::builder().level(log::Level::Info).target("naga").build()));
    // The next start rotates: the first run's log becomes `.1`.
    drop(logger);
    let next = AppLogger::new(NAMES, Filter::parse("info"), false);
    assert_eq!(next.attach_dir(&dir).expect("attach again"), dir.join("vectorcraft.log"));
    assert_eq!(read(&dir.join("vectorcraft.1.log")), text);
    let _ = std::fs::remove_dir_all(&dir);
}

/// After a graphics fallback restart, the run that failed keeps its log as `vectorcraft.1.log`
/// (`docs/development.md`), even while it still runs beside the new one (Windows).
#[cfg(feature = "wgpu")]
#[test]
fn a_restart_moves_the_failed_runs_log_to_the_first_previous_log() {
    use log::Log;
    let dir = temp_dir("restart");
    let failed = AppLogger::new(NAMES, Filter::parse("info"), false);
    failed.attach_dir(&dir).expect("attach");
    failed.log(&log::Record::builder().level(log::Level::Warn).target("vectorcraft::gpu").args(format_args!("the window failed")).build());
    // The replacement starts from inside the launch, while the failed run still holds its log.
    let next = AppLogger::new(NAMES, Filter::parse("info"), false);
    let started = crate::gpu::restart_with("", false, Some(&failed), |_| {
        assert_eq!(next.attach_dir(&dir).expect("attach again"), dir.join("vectorcraft.log"));
        Ok(())
    });
    assert!(started.is_ok(), "{started:?}");
    let previous = read(&dir.join("vectorcraft.1.log"));
    assert!(previous.contains("vectorcraft::gpu: the window failed"), "{previous}");
    drop((failed, next));
    let _ = std::fs::remove_dir_all(&dir);
}

/// When the restart fails to start, the run that goes on keeps `vectorcraft.log`: the next start
/// writes `vectorcraft-<pid>.log` beside it.
#[cfg(feature = "wgpu")]
#[test]
fn a_failed_restart_keeps_the_live_log() {
    let dir = temp_dir("failed-restart");
    let failed = AppLogger::new(NAMES, Filter::parse("info"), false);
    failed.attach_dir(&dir).expect("attach");
    let started = crate::gpu::restart_with("", false, Some(&failed), |_| Err(std::io::Error::other("no executable")));
    assert!(started.is_err());
    let next = AppLogger::new(NAMES, Filter::parse("info"), false);
    assert_eq!(next.attach_dir(&dir).expect("attach again"), dir.join(format!("vectorcraft-{}.log", std::process::id())));
    assert!(!dir.join("vectorcraft.1.log").exists(), "the live log stays in place");
    drop((failed, next));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn records_from_many_threads_are_whole_lines() {
    use log::Log;
    let dir = temp_dir("threads");
    let logger = std::sync::Arc::new(AppLogger::new(NAMES, Filter::parse("info"), false));
    let path = logger.attach_dir(&dir).expect("attach");
    let workers: Vec<_> = (0..8)
        .map(|t| {
            let l = std::sync::Arc::clone(&logger);
            std::thread::spawn(move || {
                for i in 0..100 {
                    l.log(&log::Record::builder().level(log::Level::Info).target("vectorcraft").args(format_args!("thread {t} record {i}")).build());
                }
            })
        })
        .collect();
    for w in workers {
        w.join().expect("worker");
    }
    let text = read(&path);
    assert_eq!(text.lines().count(), 800);
    assert!(text.lines().all(|l| l.contains(" vectorcraft: thread ")), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn attaching_to_an_unusable_directory_reports_an_error_and_keeps_logging() {
    use log::Log;
    let dir = temp_dir("unusable");
    std::fs::create_dir_all(dir.parent().expect("parent")).expect("tmp");
    std::fs::write(&dir, "not a directory").expect("block");
    let logger = AppLogger::new(NAMES, Filter::parse("info"), false);
    assert!(logger.attach_dir(&dir).is_err());
    logger.log(&log::Record::builder().level(log::Level::Error).target("x").args(format_args!("still fine")).build());
    let _ = std::fs::remove_file(&dir);
}

/// The Windows release build has no standard error: a panic must reach the log file, and its
/// backtrace the crash log beside it.
#[test]
fn a_panic_on_a_thread_is_written_to_the_log_and_the_crash_log() {
    // `install` reads `RUST_LOG` and sets the process-wide logger and panic hook: run in a child
    // process with its own filter, so the caller's `RUST_LOG` and other tests do not affect it.
    const CHILD: &str = "VECTORCRAFT_PANIC_LOG_TEST_CHILD";
    if std::env::var(CHILD).as_deref() != Ok("1") {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "logging::tests::a_panic_on_a_thread_is_written_to_the_log_and_the_crash_log", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("RUST_LOG", "info")
            .output()
            .expect("run the child test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated panic log test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let panic_on_a_thread = |name: &str, message: &'static str| {
        let worker = std::thread::Builder::new().name(name.into()).spawn(move || panic!("{message}")).expect("spawn");
        assert!(worker.join().is_err(), "the worker panicked");
    };
    let dir = temp_dir("panic");
    let logger = install().expect("the first logger in this process");
    // Before the settings directory is known: the line waits for the file.
    panic_on_a_thread("early-worker", "boom before the file");
    let path = attach(logger, &dir).expect("attach");
    panic_on_a_thread("render-worker", "boom in a worker");
    let text = read(&path);
    assert!(text.lines().any(|l| l.contains("VectorCraft internal error: boom before the file (at ")), "{text}");
    let line = text.lines().find(|l| l.contains("boom in a worker")).unwrap_or_else(|| panic!("no panic line in the log:\n{text}"));
    assert!(line.contains(" ERROR ["), "{line}");
    assert!(line.contains("VectorCraft internal error: boom in a worker (at "), "{line}");
    assert!(line.contains("logging/tests.rs:") || line.contains("logging\\tests.rs:"), "the location is logged: {line}");
    assert!(line.ends_with("thread render-worker)"), "{line}");
    let crash_logs: Vec<String> = std::fs::read_dir(&dir)
        .expect("list")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log")))
        .map(|p| read(&p))
        .collect();
    assert_eq!(crash_logs.len(), 1, "one crash log in {}", dir.display());
    assert!(crash_logs[0].starts_with("=== VectorCraft ") && crash_logs[0].contains("boom in a worker (at "), "{}", crash_logs[0]);
    assert!(!crash_logs[0].contains("boom before the file"), "no crash log folder before the file is attached: {}", crash_logs[0]);
    logger.stderr_only();
    let _ = std::fs::remove_dir_all(&dir);
}
