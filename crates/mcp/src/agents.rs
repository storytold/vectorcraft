//! Agents in the open window: the CLI's side of the person's consent.
//!
//! While agents may use VectorCraft (“Let AI agents use this window” in Preferences › AI
//! Integrations, or with the suite's `AI-MCP` flag the launcher's *Settings › AI agents* switch
//! naming VectorCraft; [`allowed_now`]), the desktop app serves its control channel on loopback and publishes where in its
//! settings folder (`craft::automation::agents::AgentLink`, `vectorcraft_ui_egui::agents`). Plain
//! `vectorcraft-cli mcp` reads that file on every tool call ([`LiveBackend`], over the shared
//! `craft::automation::agents::Live`), so an MCP client's configuration holds no port and no token,
//! and the app may start, quit or move to another port while the client stays connected. Adding
//! VectorCraft to MCP clients is the launcher's job (one entry for every Craft app); VectorCraft
//! writes no client configuration.
//!
//! What is VectorCraft's here: its launcher id, its window client ([`Window`], which makes the app
//! prove it holds the token before it proves it holds it too) and its headless session
//! ([`Headless`] with the agent folders as automation roots).

use std::cell::RefCell;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use craft::automation::agents::{self as shared, AgentSettings, Consent, HeadlessFolders, Route, WhenAppClosed};
use craft::automation::client::{CALL_TIMEOUT, CONNECT_TIMEOUT, MAX_REPLY_BYTES};
use craft::automation::security::{self, ProofRole};
use craft::control::agents::{AgentFolders, folders_answer};
use serde_json::{Value, json};
use vectorcraft_engine::cancel;
use vectorcraft_engine::file_access::{ANY_FILE_METHOD, ANY_FILE_OFF, Access, AutomationRoots};

use crate::backend::{Backend, closes_undo_group, for_call};
use crate::headless::Headless;

/// The id the ArtCraft Launcher's app list names VectorCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "vectorcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/VectorCraft`).
pub const APP_NAME: &str = "VectorCraft";
/// The desktop app's file name beside the CLI (without `.exe`).
pub const APP_EXE: &str = "vectorcraft";
/// The method the `agent_folders` tool calls: the folders this session's file commands may use.
pub const FOLDERS_METHOD: &str = "agent.folders";
/// What a tool that needs the window says in a session without one.
pub const NEEDS_WINDOW: &str = "needs the open VectorCraft window: open VectorCraft, let agents use it (Let AI agents use this window in Preferences › AI Integrations, or with the suite's AI-MCP flag the ArtCraft Launcher's Settings › AI agents switch) and run `vectorcraft-cli mcp` without --headless";
/// The `note` of the `agent_folders` answer when the open window lets agents use other folders than
/// those the command was started with.
pub const WINDOW_FOLDERS_NOTE: &str = "The open VectorCraft window uses the agent folders set in its Preferences › AI Integrations, not the folders this command was started with. Those apply when a call runs without the window.";

/// Whether the person lets agents use VectorCraft now: with the suite's `AI-MCP` flag, the
/// launcher's switch; without it, VectorCraft's own consent, “Let AI agents use this window” in Preferences › AI
/// Integrations (`connect_agents`, as the window reads it). Allow Agent Control off still refuses
/// them either way.
pub fn allowed_now(connect_agents: bool) -> bool {
    shared::agents_allowed(shared::mcp_flag(), shared::launcher_allows(LAUNCHER_APP_ID), connect_agents)
}

/// The automation roots for `folders`: what a session with these folders may open and save. A kind
/// without a folder is refused, and so is everything when there is no folder at all.
pub fn roots_for(folders: &AgentFolders) -> Result<Arc<AutomationRoots>, String> {
    let read: Vec<&Path> = folders.read.as_deref().into_iter().collect();
    let write: Vec<&Path> = folders.write.as_deref().into_iter().collect();
    Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
}

/// The agent folder of a setting left empty (`Documents/ArtCraft/Agents/VectorCraft`), whether or not
/// it exists; `None` without a home folder.
pub fn default_folder() -> Option<PathBuf> {
    craft::control::agents::default_folder(APP_NAME)
}

/// The `agent_folders` answer of a headless session confined to `roots` (`None`: not confined).
/// With more than one folder of a kind (`--automation-read-root` given twice), `read_folders` /
/// `write_folders` list them all.
pub(crate) fn headless_folders(roots: Option<&AutomationRoots>) -> Value {
    let Some(roots) = roots else {
        // A program that uses this library may serve a session without automation roots, which isn't
        // confined: say so rather than claim it has no folders. `vectorcraft-cli mcp` always has them.
        return json!({
            "read_folder": null,
            "write_folder": null,
            "unrestricted": true,
            "note": "This session was started without automation roots: its file commands open and save wherever the user can.",
        });
    };
    if roots.grants_any_file() {
        return json!({"read_folder": null, "write_folder": null, "unrestricted": true, "note": ANY_FILE_NOTE});
    }
    let (read, write): (Vec<&Path>, Vec<&Path>) = (roots.folders(Access::Read).collect(), roots.folders(Access::Write).collect());
    let mut folders = AgentFolders::default();
    folders.read = read.first().map(|p| p.to_path_buf());
    folders.write = write.first().map(|p| p.to_path_buf());
    let mut answer = folders_answer(&folders);
    for (key, all) in [("read_folders", &read), ("write_folders", &write)] {
        if all.len() > 1
            && let Some(o) = answer.as_object_mut()
        {
            o.insert(key.into(), json!(all.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>()));
        }
    }
    answer
}

// ---- A session started without folders ---------------------------------------------------------

/// What a session started without folders may use, and why: in the MCP server's `instructions`, on stderr and in the
/// `agent_folders` answer.
pub const ANY_FILE_NOTE: &str = "the agent can open, change and replace any file that the person can, because “Let agents use files outside their folders” is on in VectorCraft's Preferences › AI Integrations";

/// `method` with `params` as a session started without folders sends it to the app.
pub(crate) fn in_any_file(method: &str, params: Value) -> (&'static str, Value) {
    (ANY_FILE_METHOD, json!({"method": method, "params": params}))
}

/// The app's error `e` for a call in [`ANY_FILE_METHOD`]: an app from before the setting doesn't know the method.
pub(crate) fn any_file_error(e: String) -> String {
    if e.contains(&format!("unknown method `{ANY_FILE_METHOD}`")) {
        return "this session was started without folders, and the open VectorCraft is a version that has no “Let agents use files outside their folders”: update VectorCraft, or start `mcp` with --automation-read-root and --automation-write-root; nothing was run".into();
    }
    e
}

/// A session started without folders, by “Let agents use files outside their folders”. Once the setting is off its
/// calls are refused, except the one that closes an undo group, which leaves no batch half open.
pub struct AnyFileSession {
    inner: Box<dyn Backend>,
    roots: Arc<AutomationRoots>,
}

impl AnyFileSession {
    /// `inner` while `roots` ([`AutomationRoots::any_file`]) grant any file.
    pub fn new(inner: Box<dyn Backend>, roots: Arc<AutomationRoots>) -> Self {
        Self { inner, roots }
    }
}

impl Backend for AnyFileSession {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !self.roots.grants_any_file() && !closes_undo_group(method, &params) {
            return Err(ANY_FILE_OFF.into());
        }
        self.inner.call(method, params)
    }

    fn has_ui(&self) -> bool {
        self.inner.has_ui()
    }

    /// `Err` once the setting is off, before the answer could start the app.
    fn ui(&self) -> Result<bool, String> {
        if self.roots.grants_any_file() { self.inner.ui() } else { Err(ANY_FILE_OFF.into()) }
    }

    fn describe(&self) -> String {
        format!("{}; {ANY_FILE_NOTE}", self.inner.describe())
    }
}

// ---- The open window ---------------------------------------------------------------------------

/// How often a call waiting for the app looks whether it was canceled.
pub(crate) const CANCEL_POLL: Duration = Duration::from_millis(100);
/// How long a request the app is slow to read waits before it writes more.
const WRITE_POLL: Duration = Duration::from_millis(5);
/// How long a connection's sign-in may take: the time the app itself gives a connection to sign in.
pub(crate) const SIGN_IN_TIMEOUT: Duration = security::AUTH_DEADLINE;
/// Why a call canceled before its connection was signed in sent nothing.
pub(crate) const SIGN_IN_CANCELED: &str = "the call was canceled before it was signed in";

/// One authenticated connection to the open window. The app proves it holds the token first
/// (`auth.challenge`), then the client answers with its own proof: the token never crosses the
/// wire, and a program that took a stale port learns nothing derived from it.
pub struct Window {
    addr: SocketAddr,
    token: String,
    /// Requests are written through the reader's own socket: on Windows, child processes inherit a
    /// `try_clone` of it (rust-lang/rust#70719) and would hold the connection open after it is closed.
    conn: Option<BufReader<TcpStream>>,
    next_id: u64,
    sign_in_timeout: Duration,
    /// The session was started without folders: each call is sent in [`ANY_FILE_METHOD`].
    any_file: bool,
}

impl Window {
    /// A client for the window on `127.0.0.1:port` with `token`; connects on the first call.
    pub fn new(port: u16, token: String) -> Self {
        Self { addr: SocketAddr::from(([127, 0, 0, 1], port)), token, conn: None, next_id: 1, sign_in_timeout: SIGN_IN_TIMEOUT, any_file: false }
    }

    /// Gives a sign-in `timeout` instead of [`SIGN_IN_TIMEOUT`].
    #[cfg(test)]
    pub(crate) fn set_sign_in_timeout(&mut self, timeout: Duration) {
        self.sign_in_timeout = timeout;
    }

    /// Connects and runs the challenge handshake, for at most the time the app gives a connection to
    /// sign in. A canceled MCP call stops it, also when the cancel came before it or as it ended.
    pub fn connect(&mut self) -> Result<(), String> {
        self.sign_in(self.sign_in_timeout)
    }

    /// [`Self::connect`], for at most `timeout`.
    fn sign_in(&mut self, timeout: Duration) -> Result<(), String> {
        self.conn = None;
        if cancel::is_cancelled() {
            return Err(SIGN_IN_CANCELED.into());
        }
        let stream = TcpStream::connect_timeout(&self.addr, CONNECT_TIMEOUT).map_err(|e| e.to_string())?;
        stream.set_nodelay(true).ok();
        let deadline = Some(Instant::now() + timeout);
        let mut conn = BufReader::new(stream);
        let client_nonce = security::generate_nonce().map_err(|e| e.to_string())?;
        let unanswered = |e| match e {
            NoAnswer::Canceled => SIGN_IN_CANCELED.to_owned(),
            NoAnswer::Lost(why) => why,
            NoAnswer::Refused(why) => format!("the window refused the connection: {why}"),
        };
        let challenge = round_trip(&mut conn, 0, security::CHALLENGE_METHOD, json!({"clientNonce": client_nonce}), deadline)
            .map_err(unanswered)?
            .map_err(|e| format!("{} refused challenge authentication ({e}); the agent token was not used", self.addr))?;
        let field = |key: &str| challenge.get(key).and_then(Value::as_str).filter(|v| security::is_hex256(v)).map(str::to_owned);
        let (Some(server_nonce), Some(server_proof)) = (field("serverNonce"), field("serverProof")) else {
            return Err(format!("{} answered the challenge without a proof; the agent token was not used", self.addr));
        };
        if !security::proof_matches(&self.token, ProofRole::Server, &client_nonce, &server_nonce, &server_proof) {
            return Err(format!("{} could not prove it holds VectorCraft's agent token; nothing was sent to it", self.addr));
        }
        let proof = security::handshake_proof(&self.token, ProofRole::Client, &client_nonce, &server_nonce).map_err(|e| e.to_string())?;
        round_trip(&mut conn, 0, security::AUTH_METHOD, json!({"proof": proof}), deadline)
            .map_err(unanswered)?
            .map_err(|e| format!("VectorCraft refused the agent token: {e}"))?;
        if cancel::is_cancelled() {
            return Err(SIGN_IN_CANCELED.into());
        }
        self.conn = Some(conn);
        Ok(())
    }

    /// Whether a request can be sent now: false before the first connection, once the app closed it
    /// (one left idle, a restart), and while it holds bytes no request asked for.
    pub(crate) fn is_usable(&self) -> bool {
        let Some(reader) = &self.conn else { return false };
        let stream = reader.get_ref();
        if !reader.buffer().is_empty() || stream.set_nonblocking(true).is_err() {
            return false;
        }
        let probe = stream.peek(&mut [0]);
        stream.set_nonblocking(false).is_ok() && probe.is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
    }
}

/// Why [`round_trip`] has no answer with its request's `id`.
enum NoAnswer {
    /// The call was canceled while it waited: the app may still run the request.
    Canceled,
    /// The connection failed: the app may have run the request.
    Lost(String),
    /// The app refused the request (a line over its size limit, one it can't parse) or the
    /// connection (over its connection limit) without an `id`, for the reason given: it ran nothing.
    Refused(String),
}

impl From<String> for NoAnswer {
    fn from(why: String) -> Self {
        Self::Lost(why)
    }
}

/// The app's reason when `reply` is a refusal without an `id` (`ok` is false, and `id` is null or
/// absent). A success or any other line without an `id` is no refusal.
fn refusal_without_id(reply: &Value) -> Option<String> {
    let no_id = reply.get("id").is_none_or(Value::is_null);
    (no_id && reply.get("ok") == Some(&Value::Bool(false))).then(|| error_text(reply))
}

/// The `error` of a reply that isn't `ok`.
fn error_text(reply: &Value) -> String {
    reply.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_owned()
}

/// Sends one request and reads the reply with its `id`, or a refusal without one (every other line
/// is skipped), both by `deadline`, or each within [`CALL_TIMEOUT`] without one: `Err` when the
/// connection failed, the call was canceled while it waited or the app refused it without an `id`,
/// `Ok(Err)` when the app answered with an error.
fn round_trip(
    reader: &mut BufReader<TcpStream>,
    id: u64,
    method: &str,
    params: Value,
    deadline: Option<Instant>,
) -> Result<Result<Value, String>, NoAnswer> {
    let by = || deadline.unwrap_or_else(|| Instant::now() + CALL_TIMEOUT);
    let line = format!("{}\n", json!({"id": id, "method": method, "params": params}));
    write_line(reader.get_ref(), line.as_bytes(), by()).map_err(|e| match e {
        // An app that refuses a request it has not read to the end says why, then closes the connection.
        NoAnswer::Lost(why) => refusal_waiting(reader).map_or(NoAnswer::Lost(why), NoAnswer::Refused),
        other => other,
    })?;
    // From here, as the app's own time for a reply starts once it read the request.
    let reply_by = by();
    loop {
        let reply = read_line(reader, reply_by)?;
        let v: Value = serde_json::from_slice(&reply).map_err(|e| format!("bad reply from the window: {e}"))?;
        if let Some(why) = refusal_without_id(&v) {
            return Err(NoAnswer::Refused(why));
        }
        if v.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        return Ok(if v.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(error_text(&v))
        });
    }
}

/// Writes `line` by `deadline`. A canceled MCP call stops when the app doesn't take the rest of it.
fn write_line(mut writer: &TcpStream, line: &[u8], deadline: Instant) -> Result<(), NoAnswer> {
    writer.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut left = line;
    let written = loop {
        if left.is_empty() {
            break Ok(());
        }
        match writer.write(left) {
            Ok(0) => break Err(NoAnswer::Lost("the window closed the connection".into())),
            Ok(n) => left = left.get(n..).unwrap_or_default(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if cancel::is_cancelled() {
                    break Err(NoAnswer::Canceled);
                }
                if Instant::now() >= deadline {
                    break Err(NoAnswer::Lost("the window did not read the request in time".into()));
                }
                std::thread::sleep(WRITE_POLL);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => break Err(NoAnswer::Lost(e.to_string())),
        }
    };
    // The reader shares the socket and waits with a timeout, which needs it blocking.
    let blocking = writer.set_nonblocking(false).map_err(|e| NoAnswer::Lost(e.to_string()));
    written.and(blocking)
}

/// The app's reason when a refusal without an `id` is among the lines it sent before the
/// connection failed.
fn refusal_waiting(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let deadline = Instant::now() + CANCEL_POLL;
    while let Ok(line) = read_line(reader, deadline) {
        if let Some(why) = serde_json::from_slice(&line).ok().as_ref().and_then(refusal_without_id) {
            return Some(why);
        }
    }
    None
}

/// One reply line, at most [`MAX_REPLY_BYTES`], read by `deadline`. A canceled MCP call stops waiting.
fn read_line(reader: &mut BufReader<TcpStream>, deadline: Instant) -> Result<Vec<u8>, NoAnswer> {
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(NoAnswer::Lost("the window did not answer in time".into()));
        }
        // macOS refuses a timeout on a connection the app reset, whose last lines can still be read: a
        // read there has nothing to wait for.
        if reader.get_ref().set_read_timeout(Some(left.min(CANCEL_POLL))).is_err() {
            reader.get_ref().set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        let room = (MAX_REPLY_BYTES + 1).saturating_sub(line.len() as u64);
        // At most one read of the socket, so a line that comes in small parts can't outlast the
        // deadline or a cancel.
        match reader.fill_buf().and_then(|buffered| buffered.take(room).read_until(b'\n', &mut line)) {
            Ok(0) => return Err(NoAnswer::Lost("the window closed the connection".into())),
            Ok(n) => {
                reader.consume(n);
                if line.ends_with(b"\n") {
                    return Ok(line);
                }
                if line.len() as u64 > MAX_REPLY_BYTES {
                    return Err(NoAnswer::Lost("the window's reply is too long".into()));
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(NoAnswer::Lost(e.to_string())),
        }
        if cancel::is_cancelled() {
            return Err(NoAnswer::Canceled);
        }
    }
}

impl Backend for Window {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // Checked before anything is sent: a request written to a connection the app closed can't be
        // told from one that ran.
        if !self.is_usable() {
            let timeout = if closes_undo_group(method, &params) { CALL_TIMEOUT } else { self.sign_in_timeout };
            for_call(method, &params, || self.sign_in(timeout))
                .map_err(|e| format!("the VectorCraft window is not reachable: {e}; `{method}`: nothing was sent"))?;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let any_file = self.any_file;
        let (sent, params) = if any_file { in_any_file(method, params) } else { (method, params) };
        let Some(conn) = self.conn.as_mut() else { return Err("not connected".into()) };
        match round_trip(conn, id, sent, params, None) {
            Ok(Err(e)) if any_file => Err(any_file_error(e)),
            Ok(answer) => answer,
            // The app closes a connection after most refusals: the next call reconnects.
            Err(NoAnswer::Refused(why)) => {
                self.conn = None;
                Err(format!("the VectorCraft window refused `{method}`: {why}; nothing was run"))
            }
            // Never sent again: the request may have run. The next call reconnects.
            Err(NoAnswer::Canceled) => {
                self.conn = None;
                Err(format!(
                    "the VectorCraft window: `{method}` cancelled; the app may still finish what it was asked, which can't be stopped from here"
                ))
            }
            Err(NoAnswer::Lost(e)) => {
                self.conn = None;
                Err(format!("lost the connection to the VectorCraft window ({e}); `{method}` may or may not have run: inspect state before retrying"))
            }
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("the open VectorCraft window ({})", self.addr)
    }
}

// ---- The live backend --------------------------------------------------------------------------

type SharedWindow = Arc<Mutex<Window>>;
/// The headless session stays on the server's thread, as the backend does.
type SharedHeadless = Rc<RefCell<Headless>>;

/// Makes each new headless session, confined to its automation roots. There always are some: a session
/// without a folder has roots that grant nothing.
pub type HeadlessMaker = Box<dyn Fn(Arc<AutomationRoots>) -> Headless + Send + Sync>;

/// Reads the agent settings and “Let AI agents use this window” saved in a settings folder, both from one read.
pub type ReadAgents = fn(&Path) -> (AgentSettings, bool);

/// What plain `vectorcraft-cli mcp` needs to find the window.
pub struct LiveConfig {
    /// The app's settings folder: connection file, token file and agent settings.
    pub config_dir: PathBuf,
    /// Reads the agent settings saved in a settings folder (`agents.json`).
    pub read_settings: fn(&Path) -> AgentSettings,
    /// Overrides the app's closed-app choice (`--when-closed`).
    pub when_closed: Option<WhenAppClosed>,
    /// The command's folders (`--automation-read-root`, `--automation-write-root`): all that a headless
    /// session may use. `None`: such a session has the app's agent folders while agents may use the
    /// app, and no file access while they may not.
    pub roots: Option<Arc<AutomationRoots>>,
    /// The command was started without folders, by “Let agents use files outside their folders”: `roots` are
    /// [`AutomationRoots::any_file`], and the window is asked for any file ([`ANY_FILE_METHOD`]).
    pub any_file: bool,
    /// Starts the app; `None` when this install can't.
    pub launch: Option<shared::LaunchFn>,
    pub launch_timeout: Duration,
    /// Reads the agent settings and “Let AI agents use this window” (VectorCraft's own consent
    /// without the `AI-MCP` flag) saved in the settings folder, both from one read, so a save in
    /// between can't mix them; `None` reads the settings with `read_settings` and the consent as off.
    pub read_agents: Option<ReadAgents>,
    /// Whether agents may use the app now, given “Let AI agents use this window” ([`allowed_now`]); tests replace it.
    pub allowed: fn(bool) -> bool,
    /// The default agent folder for an empty folder setting; tests replace it.
    pub default_folder: Option<PathBuf>,
    /// Makes each new headless session.
    pub headless: HeadlessMaker,
    /// How long signing in to a window may take, except for a call that closes an undo group
    /// ([`CALL_TIMEOUT`]); tests replace it.
    pub(crate) sign_in_timeout: Duration,
}

impl LiveConfig {
    /// The settings in `config_dir` as `read_settings` reads them, the launcher's switch, the
    /// default agent folder, and a plain headless session with a document.
    pub fn new(config_dir: PathBuf, read_settings: fn(&Path) -> AgentSettings) -> Self {
        Self {
            config_dir,
            read_settings,
            when_closed: None,
            roots: None,
            any_file: false,
            launch: None,
            launch_timeout: shared::LAUNCH_TIMEOUT,
            read_agents: None,
            allowed: allowed_now,
            default_folder: default_folder(),
            headless: Box::new(|roots| Headless::with_document().with_automation_roots(Some(roots))),
            sign_in_timeout: SIGN_IN_TIMEOUT,
        }
    }
}

/// Plain `vectorcraft-cli mcp`: every call goes to the open window while the person lets agents
/// use it, otherwise to a headless session; a closed app follows the closed-app choice. The lookup
/// is the shared `craft::automation::agents::Live`; a session that went headless stays headless.
pub struct LiveBackend {
    live: shared::Live<SharedWindow, SharedHeadless>,
    config_dir: PathBuf,
    read_settings: fn(&Path) -> AgentSettings,
    default_folder: Option<PathBuf>,
    /// The command's folders ([`LiveConfig::roots`]).
    roots: Option<Arc<AutomationRoots>>,
    /// Whether the call looking for the window closes an undo group, which has longer to sign in.
    closing_group: Arc<AtomicBool>,
}

impl LiveBackend {
    pub fn new(cfg: LiveConfig) -> Self {
        let LiveConfig {
            config_dir,
            read_settings,
            when_closed,
            roots,
            any_file,
            launch,
            launch_timeout,
            read_agents,
            allowed,
            default_folder,
            headless,
            sign_in_timeout,
        } = cfg;
        let consent = move |dir: &Path| {
            let (settings, connect_agents) = match read_agents {
                Some(read) => read(dir),
                None => (read_settings(dir), false),
            };
            Consent::new(allowed(connect_agents), settings)
        };
        let closing_group = Arc::new(AtomicBool::new(false));
        let closing = Arc::clone(&closing_group);
        let connect = move |w: &shared::Window| -> Result<SharedWindow, String> {
            let mut window = Window::new(w.port, w.token.clone());
            window.sign_in_timeout = sign_in_timeout;
            window.any_file = any_file;
            let timeout = if closing.load(Ordering::SeqCst) { CALL_TIMEOUT } else { sign_in_timeout };
            window.sign_in(timeout).map_err(|e| format!("{e}; nothing was sent"))?;
            Ok(Arc::new(Mutex::new(window)))
        };
        let given = roots.clone();
        let make_headless = move |wanted: &HeadlessFolders| -> Result<SharedHeadless, String> {
            let roots = match &given {
                // As they were opened at the start, however many there are, also after the window closed.
                Some(roots) => Arc::clone(roots),
                // Without a usable folder (agents may not use the app, or its default folder can't be
                // made), the session gets no file access.
                None => {
                    let read: Vec<&Path> = wanted.read.iter().map(PathBuf::as_path).collect();
                    let write: Vec<&Path> = wanted.write.as_deref().into_iter().collect();
                    AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none)
                }
            };
            Ok(Rc::new(RefCell::new(headless(roots))))
        };
        let mut shared_cfg = shared::LiveConfig::new(APP_NAME, config_dir.clone(), consent, connect, make_headless);
        shared_cfg.when_closed = when_closed;
        // With both kinds given, the app's own folders aren't looked up, nor its default one made.
        if let Some(roots) = &roots {
            shared_cfg.read_roots = roots.folders(Access::Read).map(Path::to_path_buf).collect();
            shared_cfg.write_root = roots.folders(Access::Write).next().map(Path::to_path_buf);
        }
        if any_file {
            // `make_headless` takes `roots`; a folder named here only keeps the app's own from being looked up.
            shared_cfg.read_roots = vec![config_dir.clone()];
            shared_cfg.write_root = Some(config_dir.clone());
        }
        shared_cfg.launch = launch;
        shared_cfg.launch_timeout = launch_timeout;
        shared_cfg.default_folder = default_folder.clone();
        Self { live: shared::Live::new(shared_cfg), config_dir, read_settings, default_folder, roots, closing_group }
    }

    /// `answer`, the folders the open window lets agents use, with a note when they aren't the
    /// command's folders, which only count in a session without a window.
    fn noting_other_folders(&self, mut answer: Value) -> Value {
        let Some(given) = self.roots.as_deref().map(|roots| headless_folders(Some(roots))) else { return answer };
        if ["read_folder", "write_folder", "read_folders", "write_folders"].iter().all(|key| answer.get(key) == given.get(key)) {
            return answer;
        }
        if let Some(fields) = answer.as_object_mut() {
            fields.insert("note".into(), json!(WINDOW_FOLDERS_NOTE));
        }
        answer
    }

    /// The folders the open window lets agents use, read from the saved settings: the answer for a
    /// window that doesn't report the folders it enforces itself.
    fn window_folders(&self) -> Value {
        folders_answer(&(self.read_settings)(&self.config_dir).folders_with(self.default_folder.as_deref()))
    }
}

impl Backend for LiveBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // Looking for the window connects to it. A suspended app takes none of these connections, and
        // once the system holds no more of them it seems closed: a canceled call doesn't look.
        if !matches!(self.live.current(), Some(Route::Headless(_))) && for_call(method, &params, cancel::is_cancelled) {
            return Err(format!("the VectorCraft window: {SIGN_IN_CANCELED}; `{method}`: nothing was sent"));
        }
        // A window published since the last call is signed in to here.
        self.closing_group.store(closes_undo_group(method, &params), Ordering::SeqCst);
        let route = for_call(method, &params, || self.live.resolve());
        self.closing_group.store(false, Ordering::SeqCst);
        match route? {
            // The window answers with the folders it enforces, which are none when a saved folder
            // can't be used; a window without the method gets the saved settings.
            Route::Window(w) if method == FOLDERS_METHOD => {
                let answer = match w.lock().unwrap_or_else(PoisonError::into_inner).call(method, params) {
                    Err(e) if e.contains(&format!("unknown method `{FOLDERS_METHOD}`")) => self.window_folders(),
                    answer => answer?,
                };
                Ok(self.noting_other_folders(answer))
            }
            Route::Window(w) => w.lock().unwrap_or_else(PoisonError::into_inner).call(method, params),
            Route::Headless(h) => h.borrow_mut().call(method, params),
        }
    }

    fn has_ui(&self) -> bool {
        matches!(self.live.resolve(), Ok(Route::Window(_)))
    }

    fn ui(&self) -> Result<bool, String> {
        Ok(matches!(self.live.resolve()?, Route::Window(_)))
    }

    fn describe(&self) -> String {
        "the open VectorCraft window while AI agents may use it (Let AI agents use this window in Preferences › AI Integrations, or with the AI-MCP flag ArtCraft Launcher › Settings › AI agents), otherwise a session without a window"
            .into()
    }
}
