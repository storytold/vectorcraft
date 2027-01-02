//! The rustc wrapper of the builds of `cargo xtask ci group`, `ci archive` and `ci libraries`: a
//! compile starts only while the memory it needs fits the hosted runner beside the compiles already
//! running. With [`stop_after`], no compile starts after a time limit, so the build ends without a
//! compile being cut off, and a later build goes on from there.
//!
//! Cargo runs as many compiles at the same time as the runner has cores, whatever memory they take,
//! and the library test harnesses of the largest crates together need more than the 16 GB hosted runner has. With [`LOCK_ENV`] set, the build's
//! `RUSTC_WRAPPER` is xtask itself, and [`wrap`] reserves a share of [`LIMIT`] GiB for each compile:
//! what [`LARGE`] gives for it, or [`DEFAULT`]. A compile whose share is not free waits until others
//! end. A `RUSTC_WRAPPER` set before (sccache, say) still runs, with the share reserved. Cargo's
//! fingerprints leave the wrapper out, so the archive commands and later builds find the units
//! fresh without it.
//!
//! The reservation is one locked file per GiB in the folder [`LOCK_ENV`] names, so it ends with the
//! process that holds it, however that process ends. Only the holder of the lock on [`QUEUE`] takes
//! shares, so small compiles do not pass a large one that waits.
//!
//! Cargo gives each compile it starts one job token, and rustc builds codegen units on several
//! threads only with further tokens. A compile that waits here returns its token until it starts
//! ([`JobServer`]): Cargo can start another compile with it, or a running rustc another thread.
//!
//! `packaging/freebsd/rustc-wrapper.py` does the same for the FreeBSD build, with a copy of [`LIMIT`],
//! [`DEFAULT`], [`TEST_CRATE`] and [`LARGE`]. `packaging/freebsd/rustc-wrapper-tests.py` fails when the
//! numbers of the two files differ.

use std::ffi::{OsStr, OsString};
use std::fs::{File, TryLockError};
use std::path::Path;
use std::process::{Command, ExitCode, ExitStatus};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The folder of the lock files of a build that runs through [`wrap`]; set only on that build's
/// commands.
pub const LOCK_ENV: &str = "XTASK_RUSTC_LOCK";

/// The `RUSTC_WRAPPER` that was set before the build, which [`wrap`] runs rustc through.
const INNER_ENV: &str = "XTASK_RUSTC_INNER_WRAPPER";

/// The memory in GiB that the running compiles reserve together at most.
const LIMIT: usize = 14;

/// The memory in GiB a compile that [`LARGE`] does not name reserves. Four of them, one for each core
/// of the hosted runner, fit [`LIMIT`].
const DEFAULT: usize = 3;

/// What the test harness of a crate made only of another crate's tests reserves, such as
/// `vectorcraft_engine_tests_draw` or `vectorcraft_ui_egui_tests_panels`: `_tests_` in its name, or
/// `_tests` at its end, tells it, so a new one needs no edit here.
const TEST_CRATE: usize = 4;

/// The file whose lock a compile holds while it reserves its memory.
const QUEUE: &str = "queue";

/// What rustc compiles of a crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// The library, for the crates that depend on it.
    Library,
    /// A test harness (`--test`).
    Tests,
}

/// The compiles that reserve more than [`DEFAULT`]: rustc's `--crate-name`, what it compiles, and
/// the memory in GiB it reserves.
///
/// Measured on 2026-12-26 with the CI job's profile, four cores and 16 GB, as the peak of rustc's
/// resident and swapped memory: the test harnesses of vectorcraft-ui-egui 14.6 GiB, vectorcraft-engine
/// 10.0, vectorcraft-eps 4.0, vectorcraft-engine-tests-files 3.9, -draw 3.3, -session 3.0, -paint 2.8
/// and vectorcraft-doc 3.1, and the libraries of vectorcraft-ui-egui 6.7 and vectorcraft-engine 5.2. No
/// other compile took more than 2.7. The one that needs more than [`LIMIT`] reserves all of it.
///
/// With 4,444 of the interface's tests in one crate of their own, that harness took 4.3 GiB and
/// vectorcraft-ui-egui's own 12.8, on a machine with more memory, where the same compile of the
/// library of vectorcraft-engine took 6.7 and that of vectorcraft-ui-egui 7.7. Those tests are now in
/// the three vectorcraft-ui-egui-tests crates.
const LARGE: &[(&str, Unit, usize)] = &[
    ("vectorcraft_doc", Unit::Tests, 4),
    ("vectorcraft_engine", Unit::Library, 6),
    ("vectorcraft_engine", Unit::Tests, 10),
    ("vectorcraft_eps", Unit::Tests, 4),
    ("vectorcraft_ui_egui", Unit::Library, 7),
    ("vectorcraft_ui_egui", Unit::Tests, LIMIT),
];

/// The time after which [`wrap`] starts no compile, in seconds since the Unix epoch.
const DEADLINE_ENV: &str = "XTASK_RUSTC_DEADLINE";

/// The file in the lock folder that [`wrap`] writes when it leaves a compile out.
const STOPPED: &str = "stopped";

/// The file in the lock folder that [`wrap`] writes when a compile failed.
const FAILED: &str = "failed";

/// Sets `cmd`, a cargo command that [`locked`] prepared, to start no compile once `limit` has passed.
/// Cargo then fails after the running compiles have ended, and [`stopped`] tells that apart from a
/// build that failed.
pub fn stop_after(cmd: &mut Command, limit: Duration) -> Result<(), String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| format!("rustc lock: the clock: {e}"))?;
    cmd.env(DEADLINE_ENV, (now + limit).as_secs().to_string());
    Ok(())
}

/// Whether a build with its lock files in the folder `lock` left out a compile after its time limit,
/// and no compile of it failed.
pub fn stopped(lock: &Path) -> bool {
    lock.join(STOPPED).exists() && !lock.join(FAILED).exists()
}

/// Writes the file `name`, [`STOPPED`] or [`FAILED`], in the folder `lock`, for [`stopped`].
fn note(lock: &Path, name: &str) {
    if let Err(e) = std::fs::write(lock.join(name), "") {
        eprintln!("xtask: rustc locks in {}: {e}", lock.display());
    }
}

/// Whether `now` is past the time `deadline` names ([`DEADLINE_ENV`]).
fn past(deadline: Option<&OsStr>, now: SystemTime) -> Result<bool, String> {
    let Some(deadline) = deadline else { return Ok(false) };
    let seconds = deadline
        .to_str()
        .and_then(|d| d.parse().ok())
        .ok_or_else(|| format!("invalid {DEADLINE_ENV} value {deadline:?}. Expected seconds since the Unix epoch"))?;
    Ok(now.duration_since(UNIX_EPOCH).is_ok_and(|now| now >= Duration::from_secs(seconds)))
}

/// Whether a build script started this compile, as a probe for a compiler feature. It runs after the
/// deadline too, because the script would take its failure for a missing feature, and its failure is
/// none of the build's. Cargo sets `NUM_JOBS` only for build scripts.
fn in_build_script() -> bool {
    std::env::var_os("NUM_JOBS").is_some()
}

/// Sets `cmd`, a cargo command of `ci group`, `ci archive` or `ci libraries`, to run its compiles
/// through [`wrap`] with the lock files in the folder `lock`; a `RUSTC_WRAPPER` already in the
/// environment runs inside it.
pub fn locked(cmd: &mut Command, lock: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("rustc lock: the path of xtask, for RUSTC_WRAPPER: {e}"))?;
    if let Some(inner) = std::env::var_os("RUSTC_WRAPPER").filter(|w| !w.is_empty()) {
        cmd.env(INNER_ENV, inner);
    }
    cmd.env("RUSTC_WRAPPER", exe).env(LOCK_ENV, lock);
    Ok(())
}

/// The folder for the lock files of this command, in the temporary directory. Dropping it
/// deletes the folder.
pub fn lock_folder() -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new().prefix("xtask-rustc-").tempdir().map_err(|e| format!("rustc lock: a folder for the lock files: {e}"))
}

/// The memory in GiB the rustc invocation `args` (without the rustc path) reserves, or `None` for
/// one that compiles no crate (`-vV`, `--print`).
fn weight(args: &[OsString]) -> Option<usize> {
    let name = crate_name(args)?;
    let unit = if args.iter().any(|a| a == "--test") { Unit::Tests } else { Unit::Library };
    if let Some((_, _, gib)) = LARGE.iter().find(|(n, u, _)| name == OsStr::new(n) && *u == unit) {
        return Some(*gib);
    }
    let test_crate = unit == Unit::Tests && name.to_str().is_some_and(|n| n.contains("_tests_") || n.ends_with("_tests"));
    Some(if test_crate { TEST_CRATE } else { DEFAULT })
}

/// rustc's `--crate-name`, or `None` for an invocation that compiles no crate (`-vV`, `--print`).
/// Cargo asks rustc for the target's file names and settings with a crate name of its own, `___`.
fn crate_name(args: &[OsString]) -> Option<&OsString> {
    args.windows(2).find(|w| w[0] == "--crate-name").map(|w| &w[1]).filter(|name| *name != "___")
}

/// Cargo runs `xtask <rustc> <args>...` as `RUSTC_WRAPPER`: runs rustc (through the wrapper that
/// was set before, if any) with its memory reserved in the folder `lock`, and exits with its status.
/// After the deadline, it fails without running the build's compile. Build script probes still run.
pub fn wrap(lock: &Path, argv: &[OsString]) -> ExitCode {
    let cargo = parent();
    let Some((rustc, args)) = argv.split_first() else {
        eprintln!("xtask: {LOCK_ENV} is set, and cargo passed no rustc to wrap");
        return ExitCode::from(2);
    };
    let weight = weight(args);
    let own = weight.is_some() && !in_build_script();
    // The reservation ends when `_held` drops, after rustc exits.
    let _held = match weight.map(|gib| reserve(lock, gib, LIMIT, || JobServer::from_env(cargo))) {
        Some(Err(e)) => {
            eprintln!("xtask: rustc locks in {}: {e}", lock.display());
            if own {
                note(lock, FAILED);
            }
            return ExitCode::from(2);
        }
        Some(Ok(held)) => held,
        None => Vec::new(),
    };
    let mut c = match std::env::var_os(INNER_ENV).filter(|w| !w.is_empty()) {
        Some(inner) => {
            let mut c = Command::new(inner);
            c.arg(rustc);
            c
        }
        None => Command::new(rustc),
    };
    c.args(args).env_remove(LOCK_ENV).env_remove(INNER_ENV);
    run_compile(lock, c, own, std::env::var_os(DEADLINE_ENV).as_deref())
}

/// Runs `c`, a rustc command, and exits with its status. When it is the build's `own` compile and
/// `deadline` ([`DEADLINE_ENV`]) has passed, it fails without running it. Notes both in `lock`.
fn run_compile(lock: &Path, mut c: Command, own: bool, deadline: Option<&OsStr>) -> ExitCode {
    // Check the deadline after waiting for memory.
    match past(deadline, SystemTime::now()) {
        Ok(true) if own => {
            eprintln!("xtask: the time for this build is over, so a later build compiles this crate");
            note(lock, STOPPED);
            return ExitCode::FAILURE;
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!("xtask: {e}");
            note(lock, FAILED);
            return ExitCode::from(2);
        }
    }
    let status = c.status();
    if own && !status.as_ref().is_ok_and(ExitStatus::success) {
        note(lock, FAILED);
    }
    match status {
        Ok(status) => status.code().and_then(|code| u8::try_from(code).ok()).map_or(ExitCode::FAILURE, ExitCode::from),
        Err(e) => {
            eprintln!("xtask: failed to run {}: {e}", c.get_program().to_string_lossy());
            ExitCode::FAILURE
        }
    }
}

/// A locked file; dropping it unlocks the file.
///
/// On Unix, closing the file alone releases the lock only when no other copy of its descriptor is
/// open: a process forked by another thread holds a copy until it runs its program. Unlocking
/// releases the lock for every copy.
#[derive(Debug)]
struct Held(File);

impl Held {
    /// Locks `file`, or gives it back when another process holds its lock.
    fn try_lock(file: File) -> std::io::Result<Result<Held, File>> {
        match file.try_lock() {
            Ok(()) => Ok(Ok(Held(file))),
            Err(TryLockError::WouldBlock) => Ok(Err(file)),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // When unlocking fails, the lock is released when the last copy of the descriptor closes.
        let _ = self.0.unlock();
    }
}

/// Reserves `gib` of the `limit` GiB that the lock files in `folder` stand for (all of them when
/// `gib` is more) and waits until enough are free. While it waits, the token of this compile is back
/// with the job server that `jobs` finds; it takes a token again before it returns.
fn reserve(folder: &Path, gib: usize, limit: usize, jobs: impl FnOnce() -> Option<JobServer>) -> std::io::Result<Vec<Held>> {
    let open = |name: &str| File::options().read(true).write(true).create(true).truncate(false).open(folder.join(name));
    let gib = gib.min(limit);
    let mut jobs = Some(jobs);
    let mut returned = None;
    // Returns the token the first time this compile has to wait.
    let mut waits = || {
        if let Some(server) = jobs.take().and_then(|jobs| jobs()) {
            returned = server.release().then(|| Returned(server));
        }
    };
    let queue = match Held::try_lock(open(QUEUE)?)? {
        Ok(queue) => queue,
        Err(file) => {
            waits();
            file.lock()?;
            Held(file)
        }
    };
    let mut shares = (1..=limit).map(|k| open(&format!("gib-{k}"))).collect::<std::io::Result<Vec<File>>>()?;
    let mut held = Vec::new();
    loop {
        let mut taken = Vec::new();
        for file in shares {
            if held.len() == gib {
                break;
            }
            match Held::try_lock(file)? {
                Ok(share) => held.push(share),
                Err(file) => taken.push(file),
            }
        }
        if held.len() == gib {
            break;
        }
        shares = taken;
        waits();
        // No call waits for whichever of several locks is free first.
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(queue);
    drop(returned);
    Ok(held)
}

/// A token that this compile returned to its job server; dropping this takes one again, also when the
/// reservation fails.
struct Returned(JobServer);

impl Drop for Returned {
    fn drop(&mut self) {
        self.0.acquire();
    }
}

/// The job server that Cargo names in its compiles' environment: a pipe with one byte for each job
/// token that is free. Each process Cargo starts also has one token that it does not read from the
/// pipe.
struct JobServer {
    read: File,
    write: File,
    /// The id of the Cargo process that started this one.
    cargo: u32,
}

impl JobServer {
    /// The job server rustc finds in the environment; `None` when there is none, or when it is not a
    /// pipe (it is a semaphore on Windows). `cargo` is the [`parent`] this process started with.
    fn from_env(cargo: u32) -> Option<JobServer> {
        let flags = ["CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS"].iter().find_map(std::env::var_os)?;
        JobServer::from_flags(flags.to_str()?, cargo)
    }

    /// The job server that the last `--jobserver-auth=` of `flags` names: `fifo:<path>`, or the
    /// numbers of the pipe's two descriptors, which this process inherited.
    fn from_flags(flags: &str, cargo: u32) -> Option<JobServer> {
        let auth = flags.split_whitespace().filter_map(|f| f.strip_prefix("--jobserver-auth=")).next_back()?;
        if let Some(path) = auth.strip_prefix("fifo:") {
            // Opening a fifo only to read or only to write waits for the other side.
            let open = || File::options().read(true).write(true).open(path).ok();
            return Some(JobServer { read: open()?, write: open()?, cargo });
        }
        let (read, write) = auth.split_once(',')?;
        let path = |fd: &str| fd.parse::<u32>().ok().map(|fd| format!("/dev/fd/{fd}"));
        let write = File::options().write(true).open(path(write)?).ok()?;
        Some(JobServer { read: File::open(path(read)?).ok()?, write, cargo })
    }

    /// Returns this process's token to the pipe; `false` when the pipe does not take it.
    fn release(&self) -> bool {
        use std::io::Write;
        (&self.write).write_all(b"|").is_ok()
    }

    /// Waits for a token. The compile goes on without one when the pipe fails or has ended, and when
    /// Cargo has ended: the tokens it held are then lost, and this process keeps the pipe open. The
    /// pipe serves only that Cargo, which xtask starts outside any other build, so a token
    /// that the thread below reads after that is missed by nobody.
    fn acquire(&self) {
        use std::io::{ErrorKind, Read};
        let Ok(mut read) = self.read.try_clone() else { return };
        let (done, token) = std::sync::mpsc::channel();
        // The read has no time limit, so a thread waits in it.
        let reader = std::thread::Builder::new().spawn(move || {
            // The pipe is in non-blocking mode when a process that shares it has set that.
            while read.read_exact(&mut [0]).is_err_and(|e| e.kind() == ErrorKind::WouldBlock) {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = done.send(());
        });
        while reader.is_ok() && token.recv_timeout(Duration::from_millis(200)) == Err(RecvTimeoutError::Timeout) {
            if parent() != self.cargo {
                return;
            }
        }
    }
}

/// The id of the process that started this one, which another process takes over when that one ends;
/// 0 on Windows, where there is no pipe to wait for.
fn parent() -> u32 {
    #[cfg(unix)]
    let id = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let id = 0;
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::sync::mpsc::{self, Receiver, TryRecvError};

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// The memory reserved for `name`'s compile of `unit`, by the list.
    fn listed(name: &str, unit: Unit) -> usize {
        LARGE.iter().find(|(n, u, _)| *n == name && *u == unit).map(|(_, _, gib)| *gib).unwrap()
    }

    #[test]
    fn a_deadline_passes_at_its_time_and_a_build_without_one_has_none() {
        let at = |secs: u64| UNIX_EPOCH + Duration::from_secs(secs);
        let deadline = Some(OsStr::new("100"));
        assert_eq!([at(99), at(100)].map(|now| past(deadline, now)), [Ok(false), Ok(true)]);
        assert_eq!(past(None, at(100)), Ok(false));
        // The value that a build gets is one that its compiles read.
        let mut build = Command::new("cargo");
        stop_after(&mut build, Duration::from_secs(3600)).unwrap();
        let deadline = build.get_envs().find(|(k, _)| *k == DEADLINE_ENV).and_then(|(_, v)| v);
        assert_eq!([at(0), at(u32::MAX.into())].map(|now| past(deadline, now)), [Ok(false), Ok(true)]);
    }

    fn compile(lock: &Path, flag: &str, own: bool, deadline: &str) -> ExitCode {
        let mut cmd = crate::cargo();
        cmd.arg(flag).stdout(Stdio::null()).stderr(Stdio::null());
        run_compile(lock, cmd, own, Some(OsStr::new(deadline)))
    }

    #[test]
    fn a_compile_before_the_deadline_leaves_no_notes() {
        let lock = tempfile::tempdir().unwrap();
        assert_eq!(compile(lock.path(), "--version", true, &u64::MAX.to_string()), ExitCode::SUCCESS);
        assert_eq!(lock.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn a_compile_after_the_deadline_is_skipped() {
        let lock = tempfile::tempdir().unwrap();
        assert_eq!(compile(lock.path(), "--version", true, "0"), ExitCode::FAILURE);
        assert!(stopped(lock.path()));
    }

    #[test]
    fn build_script_probes_run_after_the_deadline_and_leave_no_notes() {
        let lock = tempfile::tempdir().unwrap();
        assert_eq!(compile(lock.path(), "--version", false, "0"), ExitCode::SUCCESS);
        assert_ne!(compile(lock.path(), "--unknown-flag", false, "0"), ExitCode::SUCCESS);
        assert_eq!(lock.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn a_build_that_left_out_a_compile_is_told_apart_from_one_that_failed() {
        let lock = tempfile::tempdir().unwrap();
        assert!(!stopped(lock.path()));
        note(lock.path(), STOPPED);
        assert!(stopped(lock.path()));
        assert_ne!(compile(lock.path(), "--unknown-flag", true, &u64::MAX.to_string()), ExitCode::SUCCESS);
        assert!(!stopped(lock.path()));
    }

    #[test]
    fn a_malformed_deadline_fails_the_build() {
        let lock = tempfile::tempdir().unwrap();
        note(lock.path(), STOPPED);
        assert_eq!(compile(lock.path(), "--version", true, "soon"), ExitCode::from(2));
        assert!(!stopped(lock.path()));
    }

    #[test]
    fn a_large_crate_s_test_harness_reserves_its_own_memory_and_others_the_default() {
        let ui = listed("vectorcraft_ui_egui", Unit::Tests);
        assert!(ui > DEFAULT);
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_ui_egui", "--edition=2024", "--test", "src/lib.rs"])), Some(ui));
        // Another crate's harness, a crate whose name only starts the same, and a crate no list names.
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_cad", "--test", "src/lib.rs"])), Some(DEFAULT));
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_ui_egui_extra", "--test", "src/lib.rs"])), Some(DEFAULT));
        assert_eq!(weight(&args(&["--crate-name", "serde", "--crate-type", "lib", "src/lib.rs"])), Some(DEFAULT));
        // A crate's name elsewhere on the command line is not its `--crate-name`.
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_cad", "--cfg", "vectorcraft_ui_egui", "--test"])), Some(DEFAULT));
        // A crate of tests that no list names, as a harness and as a library.
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_ui_egui_tests_new", "--test", "src/lib.rs"])), Some(TEST_CRATE));
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_ui_egui_tests_new", "src/lib.rs"])), Some(DEFAULT));
        assert_eq!(weight(&args(&["--crate-name", "vectorcraft_ui_egui_tests", "--test", "src/lib.rs"])), Some(TEST_CRATE));
        assert_eq!(weight(&args(&["-vV"])), None);
        assert_eq!(weight(&args(&["-", "--crate-name", "___", "--print=file-names", "--crate-type", "lib"])), None);
    }

    #[test]
    fn every_large_compile_is_of_a_workspace_library_and_fits_the_limit() {
        let meta = crate::metadata().unwrap();
        let members = crate::shards::members(&meta).unwrap();
        let libraries: Vec<String> = members.iter().filter(|m| m.doctests).map(|m| m.name.replace('-', "_")).collect();
        for (i, (name, unit, gib)) in LARGE.iter().enumerate() {
            assert!(libraries.iter().any(|l| l == name), "LARGE names `{name}`, which is no library of the workspace");
            assert!((DEFAULT + 1..=LIMIT).contains(gib), "{name} ({unit:?}) reserves {gib} GiB");
            assert!(LARGE[..i].iter().all(|(n, u, _)| (n, u) != (name, unit)), "LARGE names {name} ({unit:?}) twice");
        }
    }

    /// Reserves `gib` of 3 GiB in `folder` on a thread. The first channel gets a message when the
    /// reservation has to wait, the second the reservation.
    fn on_a_thread(folder: &Path, gib: usize, server: Option<JobServer>) -> (Receiver<()>, Receiver<Vec<Held>>) {
        let ((waits, waiting), (done, reserved)) = (mpsc::channel(), mpsc::channel());
        let folder = folder.to_path_buf();
        std::thread::spawn(move || {
            let held = reserve(&folder, gib, 3, || {
                waits.send(()).unwrap();
                server
            });
            done.send(held.unwrap()).unwrap();
        });
        (waiting, reserved)
    }

    /// Reserves `gib` of 3 GiB in `folder`, which must be free.
    fn at_once(folder: &Path, gib: usize) -> Vec<Held> {
        reserve(folder, gib, 3, || panic!("the memory is free, so the compile keeps its token")).unwrap()
    }

    #[test]
    fn compiles_share_the_memory_and_one_that_does_not_fit_waits() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (at_once(dir.path(), 1), at_once(dir.path(), 2));
        assert_eq!((one.len(), two.len()), (1, 2));
        let (waiting, reserved) = on_a_thread(dir.path(), 2, None);
        waiting.recv().unwrap();
        // One free GiB is not enough for it.
        drop(one);
        assert_eq!(reserved.try_recv().map(|held| held.len()), Err(TryRecvError::Empty));
        drop(two);
        assert_eq!(reserved.recv().unwrap().len(), 2);
    }

    #[test]
    fn a_small_compile_does_not_pass_a_large_one_that_waits() {
        let dir = tempfile::tempdir().unwrap();
        let first = at_once(dir.path(), 2);
        let (large_waits, large) = on_a_thread(dir.path(), 2, None);
        large_waits.recv().unwrap();
        // It would fit beside `first`, and it waits.
        let (small_waits, small) = on_a_thread(dir.path(), 1, None);
        small_waits.recv().unwrap();
        drop(first);
        assert_eq!((large.recv().unwrap().len(), small.recv().unwrap().len()), (2, 1));
    }

    #[test]
    fn a_compile_larger_than_the_limit_takes_all_of_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(at_once(dir.path(), 9).len(), 3);
    }

    /// The job server of the two ends of a pipe, as a process that inherited them finds it. FreeBSD
    /// has no `/dev/fd` file for them.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn server((read, write): &(std::io::PipeReader, std::io::PipeWriter)) -> JobServer {
        use std::os::fd::AsRawFd;
        let (read, write) = (read.as_raw_fd(), write.as_raw_fd());
        JobServer::from_flags(&format!("-j --jobserver-fds={read},{write} --jobserver-auth={read},{write}"), parent()).unwrap()
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn a_compile_that_waits_returns_its_token_and_takes_one_before_it_starts() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let mut pipe = std::io::pipe().unwrap();
        let first = at_once(dir.path(), 3);
        let (waiting, reserved) = on_a_thread(dir.path(), 1, Some(server(&pipe)));
        waiting.recv().unwrap();
        // The pipe was empty, so this token is the one the waiting compile returned.
        let ((read, token), mut free) = (mpsc::channel(), pipe.0.try_clone().unwrap());
        std::thread::spawn(move || {
            let mut token = [0];
            read.send(free.read_exact(&mut token).map(|()| token)).unwrap();
        });
        // The limit only ends the test when no token comes back.
        let token = token.recv_timeout(Duration::from_secs(60)).unwrap().unwrap();
        drop(first);
        assert_eq!(reserved.try_recv().map(|held| held.len()), Err(TryRecvError::Empty), "it starts only with a token");
        pipe.1.write_all(&token).unwrap();
        assert_eq!(reserved.recv().unwrap().len(), 1);
        drop(pipe.1);
        assert_eq!(pipe.0.read_to_end(&mut Vec::new()).unwrap(), 0, "it took the token");
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn a_compile_whose_cargo_has_ended_stops_waiting_for_a_token() {
        // No token is free, and the open write end keeps the pipe from ending.
        let pipe = std::io::pipe().unwrap();
        let mut orphan = server(&pipe);
        // Another process is the parent now, as after the end of Cargo.
        orphan.cargo += 1;
        let (done, went_on) = mpsc::channel();
        std::thread::spawn(move || {
            orphan.acquire();
            done.send(()).unwrap();
        });
        // The limit only ends the test when it still waits for a token.
        assert_eq!(went_on.recv_timeout(Duration::from_secs(60)), Ok(()));
        drop(pipe);
    }

    #[test]
    #[cfg(unix)]
    fn a_fifo_job_server_gives_and_takes_tokens() {
        // The flags are split at spaces, which a `TMPDIR` can hold.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let fifo = dir.path().join("jobs");
        assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let server = JobServer::from_flags(&format!("-j --jobserver-auth=3,4 --jobserver-auth=fifo:{}", fifo.display()), parent()).unwrap();
        assert!(server.release());
        server.acquire();
    }

    #[test]
    fn flags_that_name_no_pipe_give_no_job_server() {
        for flags in ["", "-j", "--jobserver-auth=__rust_jobserver_semaphore_1", "--jobserver-auth=-2,-2", "--jobserver-auth=fifo:/no/such/fifo"] {
            assert!(JobServer::from_flags(flags, parent()).is_none(), "{flags}");
        }
    }

    #[test]
    fn a_released_lock_is_free_while_a_copy_of_its_descriptor_is_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let all = at_once(dir.path(), 3);
        // A process that another test thread forks holds copies like these until it runs its program.
        let copies: Vec<File> = all.iter().map(|share| share.0.try_clone().unwrap()).collect();
        drop(all);
        assert_eq!(at_once(dir.path(), 3).len(), 3);
        drop(copies);
    }
}
