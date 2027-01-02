//! One app per user (#4892): a file opened from the file manager (double-click, Open With, a drop
//! on the executable) while VectorCraft runs opens as a new document tab in the running app, which
//! comes to the front, instead of in a second app.
//!
//! The running app (the primary) listens on a loopback port and records the port and two random
//! tokens in `instance.json` next to the preferences (owner-only on Unix; on Windows the settings
//! folder is the user's own). A later launch with files connects; the primary greets it with
//! `hello`, which only a process that could read the file (or talk to the primary) knows; only then
//! does the launch send `token` and the absolute paths of its files, one JSON line. The primary
//! checks the token, keeps the paths that are existing files, acknowledges and opens them; the
//! launch exits. Anything else (no file, no listener, a wrong greeting, no answer) starts the launch
//! as its own app, which replaces a stale file. Nothing received is ever run.
//!
//! Launches take turns: each one holds a lock ([`Turn`]) from its look for a running app until it
//! has handed its files over or is the primary itself. Of several launches at the same moment (a
//! selection of files opened together), one becomes the primary and the others find it. The system
//! frees the lock when its holder ends. A launch whose turn does not come in time looks without it.
//!
//! Runs that start many apps side by side (`--control`, `VECTORCRAFT_NO_PREFS`) neither forward
//! nor listen, and neither does a `--safe-mode` launch, which opens its files in an app of its own
//! and leaves later launches to start theirs with plug-ins. `--new-instance` opens a launch's files
//! in an app of its own. An app that stays in Safe Mode after the choice about a stopped plug-in
//! stops listening ([`resign`]), and files later launches handed it before then open in a new app
//! with plug-ins ([`take_for_frame`]). macOS hands files opened from Finder to the running app itself
//! (`open_documents`), so this is off there.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::prefs::prefs_enabled;
use super::prefs_dir::prefs_dir;
// The endpoint file, next to the preferences, and the lock file of a `Turn` beside it.
use super::prefs_dir::profile::{INSTANCE_FILE as FILE_NAME, INSTANCE_LOCK as LOCK_NAME};

/// The longest message either side reads, and the longest endpoint file.
const MAX_MESSAGE: u64 = 64 * 1024;
/// The most files one launch hands over.
const MAX_FILES: usize = 256;
/// A live primary's kernel accepts at once, even while its window is busy; a stale port on Windows
/// would otherwise retry for about two seconds.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
/// How long the primary waits on one launch; it serves launches one at a time.
const SERVER_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a launch waits on the primary: longer than a launch served before it can take.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a launch waits for its [`Turn`]. A turn takes a few milliseconds, and [`CONNECT_TIMEOUT`]
/// longer when the endpoint file is stale.
const TURN_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a launch that waits for its [`Turn`] sleeps before it tries again.
const TURN_RETRY: Duration = Duration::from_millis(10);

/// How long each side of a hand-over waits on the other, and a launch for its turn.
#[derive(Clone, Copy)]
struct Timeouts {
    connect: Duration,
    server: Duration,
    client: Duration,
    turn: Duration,
}

/// The waits a launch and the running app use.
const TIMEOUTS: Timeouts = Timeouts { connect: CONNECT_TIMEOUT, server: SERVER_TIMEOUT, client: CLIENT_TIMEOUT, turn: TURN_TIMEOUT };

/// The right to look for a running app and to become the primary: the [`LOCK_NAME`] file, open and
/// locked. The file is never removed: two launches could each lock a file of this name if one
/// removed it.
struct Turn(fs::File);

impl Turn {
    /// Waits at most `timeout` for the turn in the folder of the endpoint file `path`. `None` when
    /// it did not come in time or the file can't be locked: the launch then goes on without it.
    /// `waiting` is called each time another launch has the turn.
    fn take(path: &Path, timeout: Duration, waiting: impl Fn()) -> Option<Self> {
        let started = Instant::now();
        let file = Self::open(path).inspect_err(|e| log::debug!("single instance: opening the lock file failed: {:?}", e.kind())).ok()?;
        loop {
            match file.try_lock() {
                Ok(()) => return Some(Self(file)),
                Err(fs::TryLockError::WouldBlock) if started.elapsed() < timeout => {
                    waiting();
                    std::thread::sleep(TURN_RETRY);
                }
                Err(fs::TryLockError::WouldBlock) => {
                    log::warn!("another launch of VectorCraft is still looking for the running app; this one goes on without waiting for it");
                    return None;
                }
                Err(fs::TryLockError::Error(e)) => {
                    log::debug!("single instance: locking failed: {:?}", e.kind());
                    return None;
                }
            }
        }
    }

    fn open(path: &Path) -> io::Result<fs::File> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path.with_file_name(LOCK_NAME))
    }
}

impl Drop for Turn {
    /// Unlocks also when a child process that is just starting still has a copy of the file's handle.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A later launch's open requests and the display names it rejected before forwarding.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OpenRequest {
    pub files: Vec<String>,
    pub rejected_names: Vec<String>,
}

impl OpenRequest {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.rejected_names.is_empty()
    }
}

/// Open requests the UI hasn't processed yet.
static PENDING: Mutex<OpenRequest> = Mutex::new(OpenRequest { files: Vec::new(), rejected_names: Vec::new() });
/// This app while it is the one later launches hand their files to ([`hold`]).
static HELD: Mutex<Option<Primary>> = Mutex::new(None);
/// The UI to wake when files arrive (unset until the window exists; the first frame opens them).
static UI: OnceLock<egui::Context> = OnceLock::new();

/// What this launch does about an app already running.
pub enum Start {
    /// The running app took the files: this launch exits.
    Forwarded,
    /// This launch runs; `Some` while it is the app later launches hand their files to.
    Running(Option<Primary>),
}

/// Hand `files` to the app already running, or become the app later launches hand theirs to.
/// `automation`: started with `--control`.
pub fn start(automation: bool, new_instance: bool, safe_mode: bool, files: &[String], rejected_names: &[String]) -> Start {
    if automation || !prefs_enabled() {
        return Start::Running(None);
    }
    let Some(path) = prefs_dir().map(|dir| dir.join(FILE_NAME)) else { return Start::Running(None) };
    start_at(&path, TIMEOUTS, new_instance, safe_mode, files, rejected_names)
}

/// [`start`] with the endpoint file `path` and the waits `timeouts`. A launch with `--new-instance` or `--safe-mode` keeps
/// its files and runs as its own app: a running app would open them with its plug-ins loaded. A
/// `--safe-mode` launch never becomes the app later launches hand their files to, which would open
/// them without plug-ins.
fn start_at(path: &Path, timeouts: Timeouts, new_instance: bool, safe_mode: bool, files: &[String], rejected_names: &[String]) -> Start {
    start_in_turn(path, timeouts, new_instance, safe_mode, files, rejected_names, || {})
}

/// [`start_at`], which calls `waiting` each time it finds that another launch has the [`Turn`].
fn start_in_turn(
    path: &Path,
    timeouts: Timeouts,
    new_instance: bool,
    safe_mode: bool,
    files: &[String],
    rejected_names: &[String],
    waiting: impl Fn(),
) -> Start {
    if safe_mode {
        return Start::Running(None);
    }
    // Held until this launch has handed its files over or has written the endpoint file.
    let _turn = Turn::take(path, timeouts.turn, waiting);
    // With nothing to hand over, the same exchange only asks whether an app is running.
    let (files, rejected_names) = if new_instance { (&[][..], &[][..]) } else { (files, rejected_names) };
    match forward(path, timeouts, files, rejected_names) {
        Ok(includes_rejections) if files.is_empty() && (rejected_names.is_empty() || !includes_rejections) => Start::Running(None),
        Ok(_) => Start::Forwarded,
        Err(e) => {
            log::debug!("no running VectorCraft to hand files to ({e})");
            Start::Running(listen(path, timeouts, queue))
        }
    }
}

/// Keep `primary` ([`start`]'s) until [`resign`].
pub fn hold(primary: Option<Primary>) {
    *HELD.lock().unwrap_or_else(PoisonError::into_inner) = primary;
}

/// Later launches start their own app from now on: the endpoint file goes. The app calls it when
/// its window is gone, and when it stays in Safe Mode after the choice about a stopped plug-in.
pub fn resign() {
    let primary = HELD.lock().unwrap_or_else(PoisonError::into_inner).take();
    drop(primary);
}

/// Wake `ctx` when files arrive from later launches.
pub fn set_ui(ctx: &egui::Context) {
    // Set once; a second call would hand over the same context.
    let _ = UI.set(ctx.clone());
}

/// Open requests later launches handed over since the last call.
fn take() -> OpenRequest {
    std::mem::take(&mut *PENDING.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The paths later launches handed over since the last call, to open in this app. An app that
/// stays in Safe Mode (`safe_mode`) resigns and hands them to a new app with plug-ins (`launch`,
/// [`launch_with_plug_ins`] in the app) instead: they arrived while it was the primary, before the
/// choice about a stopped plug-in ended in Safe Mode, or just before it resigned. When `launch`
/// fails (logged), they open here.
pub fn take_for_frame(safe_mode: bool, launch: impl FnOnce(&[String]) -> io::Result<()>) -> OpenRequest {
    let mut request = take();
    if safe_mode {
        // The new app must become primary instead of handing the files back.
        resign();
        if !request.files.is_empty() {
            match launch(&request.files) {
                Ok(()) => request.files.clear(),
                Err(e) => log::warn!("couldn't start VectorCraft with plug-ins for the files another launch opened: {e}"),
            }
        }
    }
    request
}

/// Start this program again, with plug-ins, on `files`.
pub fn launch_with_plug_ins(files: &[String]) -> io::Result<()> {
    app_with_plug_ins(&std::env::current_exe()?, files).spawn().map(drop)
}

/// The command [`launch_with_plug_ins`] runs: `exe -- files…`, so a file whose name starts with '-'
/// stays a file. A nightly launch hands its profile on first (`launch_profile::child_args`), so the
/// child opens the same private profile.
fn app_with_plug_ins(exe: &Path, files: &[String]) -> std::process::Command {
    let mut command = std::process::Command::new(exe);
    command.args(super::launch_profile::child_args(files));
    command
}

fn queue(request: OpenRequest) {
    {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        pending.files.extend(request.files);
        pending.rejected_names.extend(request.rejected_names);
    }
    if let Some(ctx) = UI.get() {
        ctx.request_repaint();
    }
}

/// This app is the one recorded in the endpoint file; dropping it removes the file, unless a later
/// app has replaced it since.
pub struct Primary {
    path: PathBuf,
    token: String,
}

impl Drop for Primary {
    fn drop(&mut self) {
        if read_endpoint(&self.path).is_some_and(|e| e.token == self.token) {
            // Best effort: a file left behind is stale, and the next launch replaces it.
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct Endpoint {
    port: u16,
    token: String,
    hello: String,
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn read_endpoint(path: &Path) -> Option<Endpoint> {
    let mut text = String::new();
    if let Err(e) = fs::File::open(path).and_then(|f| f.take(MAX_MESSAGE).read_to_string(&mut text)) {
        log::debug!("single instance: reading the endpoint file failed: {:?}", e.kind());
        return None;
    }
    let v: Value = serde_json::from_str(&text).ok()?;
    let port = u16::try_from(v.get("port")?.as_u64()?).ok().filter(|p| *p != 0)?;
    Some(Endpoint { port, token: v.get("token")?.as_str()?.to_owned(), hello: v.get("hello")?.as_str()?.to_owned() })
}

/// Hand `files` (made absolute against this launch's folder) to the app recorded at `path`; `Ok`
/// once it acknowledged them. The boolean reports whether it handles rejected names.
fn forward(path: &Path, timeouts: Timeouts, files: &[String], rejected_names: &[String]) -> io::Result<bool> {
    let endpoint = read_endpoint(path).ok_or_else(|| invalid("no endpoint file"))?;
    let files = files.iter().map(|f| std::path::absolute(f).map(|p| p.to_string_lossy().into_owned())).collect::<io::Result<Vec<_>>>()?;
    let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, endpoint.port).into(), timeouts.connect)?;
    stream.set_read_timeout(Some(timeouts.client))?;
    stream.set_write_timeout(Some(timeouts.client))?;
    // The token and the paths go only to a listener that knows the greeting.
    if !same(read_message(&stream)?.get("hello"), &endpoint.hello) {
        return Err(invalid("the listener isn't VectorCraft"));
    }
    write_message(&stream, &json!({ "token": endpoint.token, "files": files, "rejected_names": rejected_names }))?;
    let reply = read_message(&stream)?;
    match reply.get("ok") {
        Some(Value::Bool(true)) => Ok(reply.get("reports_rejected_names").and_then(Value::as_bool).unwrap_or(false)),
        _ => Err(invalid("refused")),
    }
}

/// Listen for later launches and record this app at `path`; each launch's files go to `deliver`.
/// `None` when that fails (logged): the app then runs on its own, as before.
fn listen(path: &Path, timeouts: Timeouts, deliver: impl Fn(OpenRequest) + Send + 'static) -> Option<Primary> {
    try_listen(path, timeouts, random_tokens(), deliver)
        .inspect_err(|e| log::warn!("files opened while VectorCraft runs will open in another window: {e}"))
        .ok()
}

fn try_listen(
    path: &Path,
    timeouts: Timeouts,
    tokens: io::Result<(String, String)>,
    deliver: impl Fn(OpenRequest) + Send + 'static,
) -> io::Result<Primary> {
    let (token, hello) = tokens?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    write_endpoint(path, &json!({ "port": port, "token": token, "hello": hello }))?;
    // From here on a failure removes the file again.
    let primary = Primary { path: path.to_path_buf(), token: token.clone() };
    std::thread::Builder::new().name("open-files-listener".into()).spawn(move || {
        for stream in listener.incoming() {
            match stream.and_then(|s| receive(&s, timeouts.server, &hello, &token)) {
                Ok(request) if request.is_empty() => {}
                Ok(request) => deliver(request),
                Err(e) => {
                    log::warn!("refused files from another launch: {e}");
                    // An accept that keeps failing (out of handles) doesn't spin.
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    })?;
    Ok(primary)
}

/// Serve one launch, waiting on it at most `timeout`: greet it, check its token, keep the paths
/// that are existing files.
fn receive(stream: &TcpStream, timeout: Duration, hello: &str, token: &str) -> io::Result<OpenRequest> {
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write_message(stream, &json!({ "hello": hello }))?;
    let message = read_message(stream)?;
    if !same(message.get("token"), token) {
        return Err(invalid("wrong token"));
    }
    let files = message.get("files").and_then(Value::as_array).ok_or_else(|| invalid("no file list"))?;
    let rejected = match message.get("rejected_names") {
        Some(Value::Array(names)) => names.as_slice(),
        Some(_) => return Err(invalid("invalid rejected name list")),
        None => &[],
    };
    if files.len().saturating_add(rejected.len()) > MAX_FILES {
        return Err(invalid("too many files"));
    }
    let files = files
        .iter()
        .filter_map(Value::as_str)
        .filter(|f| {
            let p = Path::new(f);
            let ok = p.is_absolute() && p.is_file();
            if !ok {
                log::warn!("another launch named {f}, which isn't a file");
            }
            ok
        })
        .map(str::to_owned)
        .collect();
    let rejected_names =
        rejected.iter().map(|name| name.as_str().map(str::to_owned).ok_or_else(|| invalid("invalid rejected name"))).collect::<io::Result<_>>()?;
    write_message(stream, &json!({ "ok": true, "reports_rejected_names": true }))?;
    Ok(OpenRequest { files, rejected_names })
}

/// One JSON line of at most [`MAX_MESSAGE`] bytes. Each side sends one line and waits for the
/// other's, so nothing read past it is lost.
fn read_message(stream: &TcpStream) -> io::Result<Value> {
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_MESSAGE)).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(invalid("message too long or cut short"));
    }
    serde_json::from_slice(&line).map_err(|e| invalid(&e.to_string()))
}

fn write_message(mut stream: &TcpStream, message: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// `given` is the string `expected`, compared in constant time.
fn same(given: Option<&Value>, expected: &str) -> bool {
    given
        .and_then(Value::as_str)
        .is_some_and(|g| g.len() == expected.len() && g.bytes().zip(expected.bytes()).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0)
}

/// Two unrelated 128-bit hex tokens from the system's random source.
fn random_tokens() -> io::Result<(String, String)> {
    let token = || -> io::Result<String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(format!("no random numbers ({e})")))?;
        Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
    };
    Ok((token()?, token()?))
}

/// Replace `path` with `endpoint` at once (a temporary file renamed over it), readable only by the
/// user on Unix.
fn write_endpoint(path: &Path, endpoint: &Value) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    // A leftover of an earlier app with the same process id; `create_new` sets the mode below.
    let _ = fs::remove_file(&tmp);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let bytes = serde_json::to_vec(endpoint).map_err(io::Error::other)?;
    let written = options.open(&tmp).and_then(|mut f| f.write_all(&bytes)).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        // Best effort: the temporary file is all there is to clean up.
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// Held by the tests that use the process-wide [`HELD`] and [`PENDING`], one at a time.
    static GLOBALS: Mutex<()> = Mutex::new(());

    fn globals() -> std::sync::MutexGuard<'static, ()> {
        GLOBALS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct TestDir(tempfile::TempDir);

    impl std::ops::Deref for TestDir {
        type Target = Path;

        fn deref(&self) -> &Self::Target {
            self.0.path()
        }
    }

    /// A fresh folder for one test, with an existing file in it.
    fn folder(name: &str) -> (PathBuf, TestDir, String) {
        let dir = tempfile::Builder::new().prefix(&format!("vc-single-instance-{name}-")).tempdir().unwrap();
        let file = dir.path().join("a b.svg");
        fs::write(&file, "<svg/>").unwrap();
        let file = file.to_string_lossy().into_owned();
        (dir.path().join(FILE_NAME), TestDir(dir), file)
    }

    /// Stops a test that hangs. A hand-over on a busy machine still ends long before it, so no
    /// result depends on how long a step takes.
    const HANG_GUARD: Duration = Duration::from_secs(60);
    /// The waits both sides get in the tests.
    const PATIENT: Timeouts = Timeouts { connect: HANG_GUARD, server: HANG_GUARD, client: HANG_GUARD, turn: HANG_GUARD };

    fn primary(path: &Path) -> (Primary, mpsc::Receiver<OpenRequest>) {
        let (tx, rx) = mpsc::channel();
        let primary = listen(path, PATIENT, move |files| tx.send(files).unwrap()).unwrap();
        (primary, rx)
    }

    /// The next files the app delivered. The app delivers them after it acknowledges the launch,
    /// so this waits for them.
    fn delivered(rx: &mpsc::Receiver<OpenRequest>) -> Vec<String> {
        rx.recv_timeout(HANG_GUARD).unwrap_or_else(|e| panic!("the app delivered no files: {e}")).files
    }

    /// `result` is an error from the other side, not a wait that ran out.
    fn refused<T>(result: io::Result<T>) -> bool {
        result.is_err_and(|e| {
            assert!(!matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut), "a wait ran out instead: {e}");
            true
        })
    }

    /// Connects as a launch would and sends `message` after the greeting; what came back.
    fn send_raw(path: &Path, message: &[u8]) -> io::Result<Value> {
        let endpoint = read_endpoint(path).unwrap();
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, endpoint.port)).unwrap();
        stream.set_read_timeout(Some(HANG_GUARD)).unwrap();
        stream.set_write_timeout(Some(HANG_GUARD)).unwrap();
        assert!(same(read_message(&stream).unwrap().get("hello"), &endpoint.hello));
        (&stream).write_all(message)?;
        read_message(&stream)
    }

    #[test]
    fn token_failure_preserves_the_existing_endpoint() {
        let (path, _dir, _) = folder("token-failure");
        let endpoint = b"existing endpoint";
        fs::write(&path, endpoint).unwrap();
        let tokens = Err(io::Error::other("No random numbers."));
        let result = try_listen(&path, PATIENT, tokens, |_| {});
        assert!(result.is_err_and(|error| error.to_string() == "No random numbers."));
        assert_eq!(fs::read(path).unwrap(), endpoint);
    }

    #[test]
    fn a_launch_hands_its_files_to_the_running_app() {
        let (path, dir, file) = folder("forward");
        let (primary, rx) = primary(&path);
        let missing = dir.join("missing.svg").to_string_lossy().into_owned();
        forward(&path, PATIENT, &[file.clone(), missing], &[]).unwrap();
        assert_eq!(delivered(&rx), std::slice::from_ref(&file), "the missing file is left out");
        // An empty list only asks whether the app runs: nothing is delivered.
        forward(&path, PATIENT, &[], &[]).unwrap();
        forward(&path, PATIENT, std::slice::from_ref(&file), &[]).unwrap();
        assert_eq!(delivered(&rx), [file]);
        drop(primary);
        assert!(!path.exists(), "the endpoint file goes with the app");
    }

    #[test]
    fn existing_window_receives_rejected_names_with_or_without_valid_files() {
        let (path, _dir, file) = folder("rejected-names");
        let (_primary, rx) = primary(&path);
        let rejected_names = vec!["bad\u{FFFD}.svg".to_owned()];
        for files in [vec![file], Vec::new()] {
            assert!(matches!(start_at(&path, PATIENT, false, false, &files, &rejected_names), Start::Forwarded));
            assert_eq!(rx.recv_timeout(HANG_GUARD).unwrap(), OpenRequest { files, rejected_names: rejected_names.clone() });
        }
    }

    #[test]
    fn a_new_instance_or_safe_mode_launch_keeps_its_files() {
        let (path, _dir, file) = folder("own");
        let (primary, rx) = primary(&path);
        for (new_instance, safe_mode) in [(true, false), (false, true)] {
            let start = start_at(&path, PATIENT, new_instance, safe_mode, std::slice::from_ref(&file), &[]);
            assert!(matches!(start, Start::Running(None)), "runs as its own app (new instance {new_instance}, Safe Mode {safe_mode})");
        }
        assert!(matches!(start_at(&path, PATIENT, false, false, std::slice::from_ref(&file), &[]), Start::Forwarded));
        assert_eq!(delivered(&rx), std::slice::from_ref(&file));
        assert!(rx.try_recv().is_err(), "only the plain launch handed its file over");
        drop(primary);
    }

    #[test]
    fn a_launch_waits_for_one_that_is_becoming_the_running_app() {
        let (path, _dir, file) = folder("turn");
        let turn = Turn::take(&path, HANG_GUARD, || {}).unwrap();
        let (waits, waiting) = mpsc::channel();
        let later = std::thread::spawn({
            let (path, file) = (path.clone(), file.clone());
            move || {
                let waits = move || {
                    let _ = waits.send(());
                };
                matches!(start_in_turn(&path, PATIENT, false, false, &[file], &[], waits), Start::Forwarded)
            }
        });
        // The later launch has found the turn taken before this one is the running app.
        waiting.recv_timeout(HANG_GUARD).expect("the later launch waits for its turn");
        let (_primary, rx) = primary(&path);
        drop(turn);
        assert!(later.join().unwrap(), "the later launch hands its file over");
        assert_eq!(delivered(&rx), [file]);
    }

    #[test]
    fn launches_at_the_same_moment_share_one_app() {
        let _globals = globals();
        drop(take());
        let (path, dir, _) = folder("same-moment");
        let files: Vec<String> = (0..4)
            .map(|i| {
                let file = dir.join(format!("{i}.svg"));
                fs::write(&file, "<svg/>").unwrap();
                file.to_string_lossy().into_owned()
            })
            .collect();
        let together = std::sync::Barrier::new(files.len());
        let starts: Vec<Start> = std::thread::scope(|scope| {
            let launch = |file: &String| {
                let (path, together, file) = (&path, &together, file.clone());
                scope.spawn(move || {
                    together.wait();
                    start_at(path, PATIENT, false, false, &[file], &[])
                })
            };
            let launches: Vec<_> = files.iter().map(launch).collect();
            launches.into_iter().map(|launch| launch.join().unwrap()).collect()
        });
        let own = starts.iter().position(|start| matches!(start, Start::Running(Some(_)))).expect("one launch is the running app");
        let forwarded = starts.iter().filter(|start| matches!(start, Start::Forwarded)).count();
        assert_eq!(forwarded, files.len() - 1, "every other launch hands its file over");
        // The app serves launches in turn: once this one is answered, the files before it are queued.
        forward(&path, PATIENT, &[], &[]).unwrap();
        let mut queued = take().files;
        queued.sort();
        let handed_over: Vec<String> = files.iter().enumerate().filter(|(i, _)| *i != own).map(|(_, file)| file.clone()).collect();
        assert_eq!(queued, handed_over);
    }

    #[test]
    fn a_launch_goes_on_when_its_turn_does_not_come() {
        let (path, dir, file) = folder("no-turn");
        let turn = Turn::take(&path, HANG_GUARD, || {}).unwrap();
        let at_once = Timeouts { turn: Duration::ZERO, ..PATIENT };
        let Start::Running(Some(first)) = start_at(&path, at_once, false, false, std::slice::from_ref(&file), &[]) else {
            panic!("the launch becomes the running app without the turn")
        };
        drop((first, turn));
        // The lock file can't be opened: a folder has its name.
        fs::remove_file(dir.join(LOCK_NAME)).unwrap();
        fs::create_dir(dir.join(LOCK_NAME)).unwrap();
        assert!(matches!(start_at(&path, PATIENT, false, false, std::slice::from_ref(&file), &[]), Start::Running(Some(_))));
    }

    #[test]
    fn a_safe_mode_launch_leaves_later_launches_their_own_app() {
        let _globals = globals();
        let (path, _dir, file) = folder("safe-mode-alone");
        // With no app running, a Safe Mode launch runs without listening.
        assert!(matches!(start_at(&path, PATIENT, false, true, std::slice::from_ref(&file), &[]), Start::Running(None)));
        assert!(!path.exists(), "a Safe Mode launch records no endpoint");
        // A plain launch after it starts its own app and takes later launches' files.
        let Start::Running(Some(primary)) = start_at(&path, PATIENT, false, false, std::slice::from_ref(&file), &[]) else {
            panic!("the plain launch runs and listens")
        };
        assert!(path.exists());
        // An app that stays in Safe Mode after the choice gives that up.
        hold(Some(primary));
        resign();
        assert!(!path.exists(), "the endpoint file goes with resign");
    }

    #[test]
    fn files_handed_to_an_app_staying_in_safe_mode_go_to_a_new_app_with_plug_ins() {
        let _globals = globals();
        // Nothing left over from a test that failed.
        resign();
        drop(take());
        let (path, _dir, file) = folder("safe-mode-later");
        let Start::Running(Some(primary)) = start_at(&path, PATIENT, false, false, &[], &[]) else { panic!("the first launch listens") };
        hold(Some(primary));
        // A later launch handed its file over while the choice about a stopped plug-in was up.
        queue(OpenRequest { files: vec![file.clone()], ..Default::default() });
        let mut launched = Vec::new();
        let here = take_for_frame(true, |files| {
            launched = files.to_vec();
            Ok(())
        });
        assert!(here.files.is_empty(), "nothing opens in the Safe Mode app");
        assert_eq!(launched, std::slice::from_ref(&file), "a new app with plug-ins opens it");
        assert!(!path.exists(), "the app resigned before starting the new one");
        // When the new app can't start, the file opens here rather than being lost.
        queue(OpenRequest { files: vec![file.clone()], ..Default::default() });
        assert_eq!(take_for_frame(true, |_| Err(io::Error::other("no program"))).files, std::slice::from_ref(&file));
        // An app with plug-ins opens what it is handed.
        queue(OpenRequest { files: vec![file.clone()], ..Default::default() });
        assert_eq!(take_for_frame(false, |_| panic!("no new app")).files, [file]);
    }

    #[test]
    fn the_new_app_takes_every_name_as_a_file() {
        let command = app_with_plug_ins(Path::new("vectorcraft"), &["-a.svg".to_owned(), "b.svg".to_owned()]);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["--", "-a.svg", "b.svg"]);
    }

    #[test]
    fn a_wrong_token_garbage_and_oversized_messages_are_refused() {
        let (path, _dir, file) = folder("refused");
        let (_primary, rx) = primary(&path);
        let token = read_endpoint(&path).unwrap().token;
        let wrong = format!("{}\n", json!({ "token": "0".repeat(token.len()), "files": [file] }));
        assert!(refused(send_raw(&path, wrong.as_bytes())));
        assert!(refused(send_raw(&path, b"not json\n")));
        assert!(refused(send_raw(&path, &vec![b'a'; MAX_MESSAGE as usize + 10])));
        let many = format!("{}\n", json!({ "token": token, "files": vec![file.clone(); MAX_FILES + 1] }));
        assert!(refused(send_raw(&path, many.as_bytes())));
        let relative = format!("{}\n", json!({ "token": token, "files": ["a b.svg", 7] }));
        assert_eq!(send_raw(&path, relative.as_bytes()).unwrap()["ok"], true);
        assert!(rx.try_recv().is_err(), "nothing was delivered");
        // The listener still serves a launch with the right token. It serves launches in turn, so
        // anything delivered for the messages above would come before this file.
        forward(&path, PATIENT, std::slice::from_ref(&file), &[]).unwrap();
        assert_eq!(delivered(&rx), [file]);
    }

    #[test]
    fn a_stale_endpoint_file_is_ignored_and_replaced() {
        let (path, _dir, file) = folder("stale");
        // The recorded app is gone: whatever holds the port closes without a greeting. (A freed
        // port can be taken by another test's listener meanwhile, which would then accept this
        // connection in place of its own client's.)
        let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = gone.local_addr().unwrap().port();
        write_endpoint(&path, &json!({ "port": port, "token": "t", "hello": "h" })).unwrap();
        let closed = std::thread::spawn(move || drop(gone.accept()));
        assert!(refused(forward(&path, PATIENT, std::slice::from_ref(&file), &[])));
        closed.join().unwrap();
        // A listener that doesn't know the greeting gets neither the token nor the paths: the
        // launch closes the connection instead.
        let impostor = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = impostor.local_addr().unwrap().port();
        write_endpoint(&path, &json!({ "port": port, "token": "t", "hello": "h" })).unwrap();
        let heard = std::thread::spawn(move || {
            let (stream, _) = impostor.accept().unwrap();
            write_message(&stream, &json!({ "hello": "x" })).unwrap();
            stream.set_read_timeout(Some(HANG_GUARD)).unwrap();
            read_message(&stream)
        });
        assert!(refused(forward(&path, PATIENT, std::slice::from_ref(&file), &[])));
        assert!(refused(heard.join().unwrap()));
        // Garbage in the file is no endpoint either.
        fs::write(&path, b"\xff not json").unwrap();
        assert!(refused(forward(&path, PATIENT, std::slice::from_ref(&file), &[])));
        // A new primary replaces the stale file.
        let (_primary, rx) = primary(&path);
        forward(&path, PATIENT, std::slice::from_ref(&file), &[]).unwrap();
        assert_eq!(delivered(&rx), [file]);
    }

    #[test]
    fn a_replaced_endpoint_file_stays_when_the_earlier_app_ends() {
        let (path, _dir, _) = folder("replaced");
        let (first, _rx1) = primary(&path);
        let (_second, _rx2) = primary(&path);
        let second_token = read_endpoint(&path).unwrap().token;
        drop(first);
        assert_eq!(read_endpoint(&path).map(|e| e.token), Some(second_token));
    }

    #[test]
    fn tokens_are_random_and_distinct() {
        let (a, b) = random_tokens().unwrap();
        let (c, _) = random_tokens().unwrap();
        assert_eq!([a.len(), b.len()], [32, 32]);
        assert!(a != b && a != c);
    }

    #[cfg(unix)]
    #[test]
    fn the_endpoint_file_is_the_users_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let (path, _dir, _) = folder("mode");
        let _primary = primary(&path);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
