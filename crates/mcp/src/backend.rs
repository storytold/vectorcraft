//! Where MCP tool calls end up: a control-channel method call.

use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use craft::automation::args::{ControlOptions, EnvNames};
use craft::automation::client::{CALL_TIMEOUT, ConnectError, ControlClient};
use serde_json::{Value, json};
use vectorcraft_engine::cancel::{self, CancelToken};
use vectorcraft_engine::file_access::{ANY_FILE_OFF, Access, AutomationRoots};

use crate::agents::{ANY_FILE_NOTE, CANCEL_POLL, FOLDERS_METHOD, SIGN_IN_CANCELED, SIGN_IN_TIMEOUT, any_file_error, in_any_file};

/// Something that answers control-channel methods (`engine.execute`, `document.inspect`,
/// `ui.pointer`, `ui.render`, `app.export`, …). See `vectorcraft_ui_egui::control` for the list.
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// True when a real UI is attached (`ui.*` methods like `ui.key` / `ui.inspect` work).
    fn has_ui(&self) -> bool;
    /// Whether a real UI is attached, as [`Self::has_ui`], or why the backend could not reach the
    /// window (a launch that timed out, a failed handshake).
    fn ui(&self) -> Result<bool, String> {
        Ok(self.has_ui())
    }
    /// Short human description ("headless", "remote 127.0.0.1:7979").
    fn describe(&self) -> String;
}

/// The control token a running app was started with: `VECTORCRAFT_CONTROL_TOKEN`, else the
/// trimmed content of the file `VECTORCRAFT_CONTROL_TOKEN_FILE` names. One place reads it, for
/// MCP and the CLI alike.
pub fn control_token() -> Result<String, String> {
    let names = EnvNames::for_app("VECTORCRAFT");
    let options = ControlOptions::from_env(&names).map_err(|e| e.to_string())?;
    let missing = || format!("no control token: set {} (or {} to a file that holds it)", names.token, names.token_file);
    if let Some(token) = options.token {
        return Ok(token);
    }
    let file = options.token_file.ok_or_else(missing)?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("cannot read the control token file {}: {e}", file.display()))?;
    match text.trim() {
        "" => Err(missing()),
        token => Ok(token.to_owned()),
    }
}

/// Opens and signs in one control connection; [`ControlClient::connect`] outside tests.
pub(crate) type Connect = fn(SocketAddr, &str) -> Result<ControlClient, ConnectError>;

/// A running VectorCraft app, reached through its loopback control port.
pub struct Remote {
    addr: String,
    sock: SocketAddr,
    token: String,
    client: Option<ControlClient>,
    connect: Connect,
    sign_in_timeout: Duration,
    /// A sign-in its call stopped waiting for. The lock keeps `Remote` shareable between threads.
    signing_in: Mutex<Option<SigningIn>>,
    /// What the app's folders must be, checked on every connection; `None`: they aren't checked.
    limit: Option<Limit>,
    /// The app at the other end lets this client use any file ([`Remote::any_file`]).
    uses_any_file: bool,
    /// The connection was opened only to close an undo group, without a check of the app's folders.
    unchecked: bool,
}

/// What a client asks of the folders of the app it connects to.
enum Limit {
    /// The app has a folder of each kind, and all of them lie in these ([`Remote::within`]).
    Within(Arc<AutomationRoots>),
    /// The session was started without folders: “Let agents use files outside their folders” is on in the app, which has
    /// no folders of its own or both kinds ([`Remote::any_file`]).
    AnyFile,
}

/// How to start an app that a client with folders may use.
pub(crate) const START: &str =
    "start it with `vectorcraft --control <port> --automation-read-root <dir> --automation-write-root <dir>` and folders inside those given to `mcp`";
/// How to start an app that a client without folders may use.
const START_ANY_FILE: &str =
    "start it with `vectorcraft --control <port>`, and with both or neither of --automation-read-root <dir> and --automation-write-root <dir>";

/// Asks the app at the other end of `client` which folders its control requests may use
/// (`agent.folders`), and returns whether it may use any file. `Err` when they aren't what `limit` needs, or when the
/// app doesn't say.
fn check_folders(client: &mut ControlClient, limit: &Limit) -> Result<bool, String> {
    let start = match limit {
        Limit::Within(_) => START,
        Limit::AnyFile => START_ANY_FILE,
    };
    let unknown = || format!("the app didn't say which folders it uses: {start}");
    let (method, params) = match limit {
        Limit::Within(_) => (FOLDERS_METHOD, json!({})),
        Limit::AnyFile => in_any_file(FOLDERS_METHOD, json!({})),
    };
    let answer = if cancel::is_cancellable() { client.call_until(method, params, &cancel::is_cancelled) } else { client.call(method, params) };
    let answer = answer.map_err(|e| match limit {
        Limit::Within(_) => format!("the app didn't say which folders it uses ({e}): {start}"),
        Limit::AnyFile => any_file_error(e),
    })?;
    match (answer.get("unrestricted"), limit) {
        (None | Some(Value::Bool(false)), _) => {}
        (Some(Value::Bool(true)), Limit::AnyFile) => return Ok(true),
        (Some(Value::Bool(true)), Limit::Within(_)) => return Err(format!("the app was started without folders of its own: {start}")),
        _ => return Err(unknown()),
    }
    let kinds = [
        ("read_folder", "read_folders", Access::Read, "--automation-read-root"),
        ("write_folder", "write_folders", Access::Write, "--automation-write-root"),
    ];
    for (one, several, access, option) in kinds {
        let folders = folders_named(&answer, one, several).ok_or_else(unknown)?;
        if folders.is_empty() {
            return Err(format!("the app has no {option}: {start}"));
        }
        if let Limit::Within(roots) = limit {
            for folder in folders {
                roots.check(folder, access).map_err(|e| format!("the app uses other folders ({e}): {start}"))?;
            }
        }
    }
    Ok(false)
}

/// The folders of one kind in an `agent.folders` answer: the first under `one`, and all of them under `several` when
/// there is more than one. `None` when the two don't fit together or aren't text.
fn folders_named<'a>(answer: &'a Value, one: &str, several: &str) -> Option<Vec<&'a str>> {
    match (answer.get(several), answer.get(one)) {
        (Some(Value::Array(folders)), singular)
            if singular.is_none_or(|folder| if folder.is_null() { folders.is_empty() } else { folders.contains(folder) }) =>
        {
            folders.iter().map(Value::as_str).collect()
        }
        (None, Some(Value::Null)) => Some(vec![]),
        (None, Some(folder)) => folder.as_str().map(|folder| vec![folder]),
        _ => None,
    }
}

/// Where a sign-in on its own thread sends its result.
pub(crate) type SigningIn = Receiver<Result<ControlClient, ConnectError>>;

/// Whether the call closes an undo group, as the last one of an atomic batch does. A canceled step
/// drops the connection, and without this call the app would keep the group open: it signs in although
/// the MCP call was canceled ([`for_call`]), and waits [`CALL_TIMEOUT`] for that. It also waits for the
/// app's reply, which says whether the group ended.
pub(crate) fn closes_undo_group(method: &str, params: &Value) -> bool {
    method == "engine.execute" && params.get("command").and_then(Value::as_str) == Some("edit.undoGroup.end")
}

/// Whether the error of a call says that the app did not run it: it was not sent, the app or its control channel refused
/// it first, or the command refused its parameters. Any other error can come after the app ran the call.
pub(crate) fn never_ran(error: &str) -> bool {
    ["nothing was sent", "nothing was run", "timeout: not run", "invalid parameters for"].iter().any(|text| error.contains(text))
}

/// Runs `sign_in` for a call of `method`; the cancel of the MCP call doesn't reach it when the call
/// [closes an undo group](closes_undo_group).
pub(crate) fn for_call<T>(method: &str, params: &Value, sign_in: impl FnOnce() -> T) -> T {
    unless_closing(closes_undo_group(method, params), sign_in)
}

/// Runs `part`, a part of a call; the cancel of the MCP call doesn't reach it when the call `closes` an undo group
/// ([`closes_undo_group`]).
pub(crate) fn unless_closing<T>(closes: bool, part: impl FnOnce() -> T) -> T {
    if closes { cancel::scope(&CancelToken::new(), None, part) } else { part() }
}

impl Remote {
    /// Connect to `addr` (e.g. `127.0.0.1:7979`) with the app's control `token`, failing fast when
    /// nothing is listening.
    pub fn connect(addr: &str, token: &str) -> std::io::Result<Self> {
        Self::connect_with(addr, token, ControlClient::connect)
    }

    /// [`Remote::connect`], opening this connection and every reconnect with `connect`, one attempt each.
    pub(crate) fn connect_with(addr: &str, token: &str, connect: Connect) -> std::io::Result<Self> {
        let sock =
            addr.to_socket_addrs()?.next().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {addr}")))?;
        let client = connect(sock, token).map_err(std::io::Error::other)?;
        Ok(Self {
            addr: addr.to_string(),
            sock,
            token: token.to_string(),
            client: Some(client),
            connect,
            sign_in_timeout: SIGN_IN_TIMEOUT,
            signing_in: Mutex::new(None),
            limit: None,
            uses_any_file: false,
            unchecked: false,
        })
    }

    /// Keeps this client to an app that has a folder of each kind, all inside `roots`: `Err` when the
    /// connected app doesn't. Every reconnect asks again, since another app may listen there by then,
    /// and no call reaches an app with other folders.
    pub fn within(self, roots: Arc<AutomationRoots>) -> Result<Self, String> {
        self.limited(Limit::Within(roots))
    }

    /// Asks the app for any file, for a session started without folders: `Err` when “Let agents use files outside their
    /// folders” is off in the connected app, or when it has only one of its two folders. Every call asks, so turning the
    /// setting off there ends this client's access; every reconnect checks the folders again.
    pub fn any_file(self) -> Result<Self, String> {
        self.limited(Limit::AnyFile)
    }

    fn limited(mut self, limit: Limit) -> Result<Self, String> {
        if let Some(client) = self.client.as_mut() {
            self.uses_any_file = check_folders(client, &limit)?;
        }
        self.limit = Some(limit);
        Ok(self)
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    #[cfg(test)]
    pub(crate) fn is_usable(&self) -> bool {
        self.client.as_ref().is_some_and(ControlClient::is_usable)
    }

    /// Loses the connection, so the next call opens a new one.
    #[cfg(test)]
    pub(crate) fn lose_connection(&mut self) {
        self.client = None;
    }

    /// Gives the sign-in of a call that can be canceled `timeout` instead of [`SIGN_IN_TIMEOUT`].
    #[cfg(test)]
    pub(crate) fn set_sign_in_timeout(&mut self, timeout: Duration) {
        self.sign_in_timeout = timeout;
    }

    /// Opens and signs in a new connection. [`ControlClient`]'s own sign-in can't be stopped, so an
    /// MCP call that can be canceled runs it on a thread of its own and waits for it until the cancel,
    /// for at most `timeout`. A sign-in left behind is the next call's, so a client that keeps canceling
    /// calls to an app that doesn't answer has one connection open.
    fn sign_in(&mut self, timeout: Duration) -> Result<ControlClient, String> {
        if !cancel::is_cancellable() {
            return (self.connect)(self.sock, &self.token).map_err(|e| e.to_string());
        }
        if cancel::is_cancelled() {
            return Err(SIGN_IN_CANCELED.into());
        }
        let deadline = Instant::now() + timeout;
        let left_behind = self.left_behind().take();
        let mut own = left_behind.is_none();
        let mut signed_in = match left_behind {
            Some(signed_in) => signed_in,
            None => self.start_sign_in()?,
        };
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match signed_in.recv_timeout(left.min(CANCEL_POLL)) {
                Ok(Ok(client)) if own || client.is_usable() => return Ok(client),
                Ok(Err(e)) if own => return Err(e.to_string()),
                Err(RecvTimeoutError::Disconnected) if own => return Err("the sign-in failed".into()),
                Err(RecvTimeoutError::Timeout) => {}
                // The one left behind failed, or the app closed its connection since.
                _ => {
                    own = true;
                    signed_in = self.start_sign_in()?;
                    continue;
                }
            }
            let why = if cancel::is_cancelled() {
                SIGN_IN_CANCELED
            } else if left.is_zero() {
                "the app did not answer the sign-in in time"
            } else {
                continue;
            };
            *self.left_behind() = Some(signed_in);
            return Err(why.into());
        }
    }

    /// The sign-in its call stopped waiting for, if any.
    fn left_behind(&mut self) -> &mut Option<SigningIn> {
        self.signing_in.get_mut().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a sign-in on a thread of its own, which sends its result. A canceled call starts none.
    pub(crate) fn start_sign_in(&self) -> Result<SigningIn, String> {
        if cancel::is_cancelled() {
            return Err(SIGN_IN_CANCELED.into());
        }
        let (connect, sock, token) = (self.connect, self.sock, self.token.clone());
        let (done, signed_in) = mpsc::channel();
        std::thread::Builder::new()
            .name("control sign-in".into())
            .spawn(move || {
                let _ = done.send(connect(sock, &token));
            })
            .map_err(|e| e.to_string())?;
        Ok(signed_in)
    }

    /// The open connection; a new one when the app closed the last (an idle connection, a restart)
    /// or it holds a line nobody asked for.
    fn open_client(&mut self, method: &str, params: &Value) -> Result<&mut ControlClient, String> {
        if std::mem::take(&mut self.unchecked) || !self.client.as_ref().is_some_and(ControlClient::is_usable) {
            self.client = None;
            let timeout = if closes_undo_group(method, params) { CALL_TIMEOUT } else { self.sign_in_timeout };
            let mut client = for_call(method, params, || self.sign_in(timeout))
                .map_err(|e| format!("VectorCraft app at {} is not reachable: {e}; `{method}`: nothing was sent", self.addr))?;
            if let Some(limit) = &self.limit {
                match for_call(method, params, || check_folders(&mut client, limit)) {
                    Ok(any_file) => self.uses_any_file = any_file,
                    // The setting was turned off during an atomic batch: its undo group still closes.
                    Err(e) if e == ANY_FILE_OFF && closes_undo_group(method, params) => self.unchecked = true,
                    Err(e) => return Err(format!("VectorCraft app at {}: {e}; `{method}`: nothing was sent", self.addr)),
                }
            }
            // A cancel that came as the sign-in ended: the connection stays for the next call.
            let canceled = for_call(method, params, cancel::is_cancelled);
            self.client = Some(client);
            if canceled {
                return Err(format!("VectorCraft app at {}: {SIGN_IN_CANCELED}; `{method}`: nothing was sent", self.addr));
            }
        }
        self.client.as_mut().ok_or_else(|| format!("VectorCraft app at {} is not reachable; `{method}`: nothing was sent", self.addr))
    }
}

impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // An app checked against this client's folders names its own.
        if method == FOLDERS_METHOD && self.limit.is_none() {
            return Err(format!(
                "the app at {} was started with --control, so agent folders don't apply: its own --automation-read-root and --automation-write-root, if given, confine it",
                self.addr
            ));
        }
        let addr = self.addr.clone();
        let any_file = matches!(self.limit, Some(Limit::AnyFile));
        let client = self.open_client(method, &params)?;
        let closes = closes_undo_group(method, &params);
        let (sent, params) = if any_file { in_any_file(method, params) } else { (method, params) };
        // The app can't stop what it runs, but a cancelled call stops waiting for it, unless it closes an undo group.
        let cancellable = !closes && cancel::is_cancellable();
        let result = if cancellable { client.call_until(sent, params, &cancel::is_cancelled) } else { client.call(sent, params) };
        match result {
            Ok(value) => Ok(value),
            // The connection survived: the app answered with this error.
            Err(e) if !client.is_broken() => Err(if any_file { any_file_error(e) } else { e }),
            Err(_) if cancellable && cancel::is_cancelled() => Err(format!(
                "VectorCraft app at {addr}: `{method}` cancelled; the app may still finish what it was asked, which can't be stopped from here"
            )),
            Err(e) => Err(format!("VectorCraft app at {addr}: `{method}` failed: {e}; operation may have completed; inspect state before retrying")),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        let note = if self.uses_any_file { format!("; {ANY_FILE_NOTE}") } else { String::new() };
        format!("remote {}{note}", self.addr)
    }
}
