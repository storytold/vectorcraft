//! Plain `mcp` in front of the open window (`crate::agents`): the window gets the calls only while
//! agents are allowed and it proves it holds the token; otherwise the closed-app choice applies.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use craft::automation::agents::{AgentSettings, Connection, TOKEN_FILE, WhenAppClosed, write_connection};
use craft::automation::security::{AuthStep, CHALLENGE_METHOD, ServerHandshake};
use serde_json::{Value, json};
use vectorcraft_engine::cancel::{self, CancelToken};
use vectorcraft_engine::file_access::{ANY_FILE_METHOD, ANY_FILE_OFF, ANY_FILE_TURNED_OFF, AutomationRoots};

use super::{TempFolder, WAIT, wait_while_usable};
use crate::agents::{
    ANY_FILE_NOTE, AnyFileSession, CANCEL_POLL, FOLDERS_METHOD, LiveBackend, LiveConfig, ReadAgents, SIGN_IN_CANCELED, WINDOW_FOLDERS_NOTE, Window,
};
use crate::{Backend, Headless, Remote, Server};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A stand-in for the window's control server holding `token`: it authenticates as the shared
/// server does and answers every request with `{"window": true, "method"}`. The count is of the
/// requests it got after authentication. It doesn't know `agent.folders`, as a window from before it.
fn fake_window(token: &'static str) -> (u16, Arc<AtomicUsize>) {
    fake_window_with_folders(token, None)
}

/// [`fake_window`], answering `agent.folders` with `folders` when given.
fn fake_window_with_folders(token: &'static str, folders: Option<Value>) -> (u16, Arc<AtomicUsize>) {
    fake_window_answering(token, move |method, _| match (&folders, method == FOLDERS_METHOD) {
        (Some(f), true) => Ok(f.clone()),
        (None, true) => Err(format!("unknown method `{FOLDERS_METHOD}`")),
        _ => Ok(json!({"window": true, "method": method})),
    })
}

/// A stand-in for an app with “Let agents use files outside their folders” as `on` says: it answers `agent.folders` with
/// `folders`, and only the requests of a session started without folders.
fn fake_any_file_app(on: Arc<AtomicBool>, folders: Value) -> (u16, Arc<AtomicUsize>) {
    fake_window_answering(TOKEN, move |method, params| {
        assert_eq!(method, ANY_FILE_METHOD, "every request asks for any file");
        let closes = params["params"]["command"] == "edit.undoGroup.end";
        match params["method"].as_str() {
            _ if !on.load(Ordering::SeqCst) && !closes => Err(ANY_FILE_OFF.into()),
            Some(FOLDERS_METHOD) => Ok(folders.clone()),
            method => Ok(json!({"window": true, "method": method})),
        }
    })
}

/// A stand-in for the window's control server holding `token`, which answers each request with what `answer` makes of
/// its method and params.
fn fake_window_answering(
    token: &'static str,
    answer: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static,
) -> (u16, Arc<AtomicUsize>) {
    let answer = Arc::new(answer);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = Arc::new(AtomicUsize::new(0));
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let count = count.clone();
            let answer = Arc::clone(&answer);
            std::thread::spawn(move || {
                let mut writer = &stream;
                let mut handshake = ServerHandshake::new();
                let mut signed_in = false;
                for line in BufReader::new(&stream).lines() {
                    let Ok(line) = line else { return };
                    let reply = if signed_in {
                        count.fetch_add(1, Ordering::SeqCst);
                        let req: Value = serde_json::from_str(&line).unwrap();
                        match answer(req["method"].as_str().unwrap(), &req["params"]) {
                            Ok(result) => json!({"id": req["id"], "ok": true, "result": result}),
                            Err(error) => json!({"id": req["id"], "ok": false, "error": error}),
                        }
                    } else {
                        let (reply, step) = handshake.reply(&line, token);
                        signed_in = matches!(step, AuthStep::Authenticated);
                        reply
                    };
                    if writeln!(writer, "{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, served)
}

/// The app's end of one connection from a [`Window`], signed in with [`TOKEN`].
struct AppEnd {
    reader: BufReader<TcpStream>,
}

impl AppEnd {
    /// Takes the next connection on `listener` and answers its sign-in.
    fn accept(listener: &TcpListener) -> Self {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut end = Self { reader: BufReader::new(stream) };
        let mut handshake = ServerHandshake::new();
        loop {
            let mut line = String::new();
            assert_ne!(end.reader.read_line(&mut line).unwrap(), 0, "the client left before it signed in");
            let (reply, step) = handshake.reply(line.trim_end(), TOKEN);
            writeln!(end.out(), "{reply}").unwrap();
            if matches!(step, AuthStep::Authenticated) {
                return end;
            }
        }
    }

    /// The connection, to write to it.
    fn out(&self) -> &TcpStream {
        self.reader.get_ref()
    }

    /// The next request.
    fn request(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// Answers `request` with its own params, followed in the same write by `after`.
    fn answer(&mut self, request: &Value, after: &str) {
        let reply = json!({"id": request["id"], "ok": true, "result": request["params"]});
        self.out().write_all(format!("{reply}\n{after}").as_bytes()).unwrap();
    }

    /// Whether the client goes on waiting for a reply although its call was canceled: it does not close the connection
    /// while it could look several times whether the call was.
    fn still_waited_for(&mut self) -> bool {
        self.out().set_read_timeout(Some(CANCEL_POLL * 5)).unwrap();
        let waits = self.reader.fill_buf().is_err_and(|e| matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut));
        self.out().set_read_timeout(Some(WAIT)).unwrap();
        waits
    }

    /// The bytes the client still sends before it closes the connection (or resets it, when it left
    /// a line unread).
    fn rest(mut self) -> String {
        let mut rest = String::new();
        let _ = self.reader.read_line(&mut rest);
        rest
    }
}

/// An edit with `width`, told apart from another by it.
fn edit(width: u32) -> Value {
    json!({"command": "shape.rectangle", "params": {"width": width}})
}

/// Publishes a window on `port` in the settings folder `dir`, as the app's agents link does, with
/// [`TOKEN`] in its token file.
fn publish(dir: &Path, port: u16) {
    let token_file = dir.join(TOKEN_FILE);
    std::fs::write(&token_file, TOKEN).unwrap();
    // The client reads only a token its owner alone can read, as the app writes it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    write_connection(dir, &Connection::new(port, token_file, "VectorCraft test")).unwrap();
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn settings_headless(_: &Path) -> AgentSettings {
    let mut s = AgentSettings::default();
    s.when_app_closed = WhenAppClosed::Headless;
    s
}

fn settings_error(_: &Path) -> AgentSettings {
    let mut s = AgentSettings::default();
    s.when_app_closed = WhenAppClosed::Error;
    s
}

fn live(dir: &Path, allowed: fn(bool) -> bool, read_settings: fn(&Path) -> AgentSettings, default_folder: PathBuf) -> LiveBackend {
    let mut cfg = LiveConfig::new(dir.to_path_buf(), read_settings);
    cfg.allowed = allowed;
    cfg.default_folder = Some(default_folder);
    LiveBackend::new(cfg)
}

#[test]
fn plain_mcp_reaches_the_window_while_agents_are_allowed() {
    let dir = TempFolder::new("agents-window");
    let (port, served) = fake_window(TOKEN);
    publish(&dir, port);
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    assert!(b.has_ui());
    let r = b.call("document.inspect", json!({})).unwrap();
    assert_eq!(r["window"], true, "{r}");
    assert!(served.load(Ordering::SeqCst) >= 1);
    // A window without `agent.folders`: the saved agent folders, the default one here.
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], json!(dir.file("Agents").to_string_lossy()));
    assert_eq!(folders["write_folder"], folders["read_folder"]);
}

// #14517: the app closes a connection left idle. The next call goes out once, on a new connection.
#[test]
fn a_call_after_the_window_closed_the_connection_runs_once_on_a_new_one() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut idle = AppEnd::accept(&listener);
        let first = idle.request();
        idle.answer(&first, "");
        drop(idle);
        let mut next = AppEnd::accept(&listener);
        let second = next.request();
        next.answer(&second, "");
        (first["params"].clone(), second["params"].clone(), next.rest())
    });
    assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
    wait_while_usable(|| window.is_usable());
    assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)));
    drop(window);
    assert_eq!(app.join().unwrap(), (edit(1), edit(2), String::new()));
}

// A line nobody asked for (an app that says why it closes the connection), whether it came with the
// last reply or later: nothing more is sent on that connection, and the next call opens a new one.
#[test]
fn a_window_connection_with_a_stray_line_is_not_used() {
    let stray = format!("{}\n", json!({"id": null, "ok": false, "error": "idle"}));
    for with_the_reply in [true, false] {
        let stray = stray.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
        let (answered, first_call_done) = mpsc::channel();
        let app = std::thread::spawn(move || {
            let mut stale = AppEnd::accept(&listener);
            let first = stale.request();
            if with_the_reply {
                stale.answer(&first, &stray);
            } else {
                stale.answer(&first, "");
                first_call_done.recv_timeout(WAIT).unwrap();
                stale.out().write_all(stray.as_bytes()).unwrap();
            }
            let mut next = AppEnd::accept(&listener);
            let second = next.request();
            next.answer(&second, "");
            (second["params"].clone(), stale.rest())
        });
        assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
        answered.send(()).unwrap();
        wait_while_usable(|| window.is_usable());
        assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)), "with the reply: {with_the_reply}");
        assert_eq!(app.join().unwrap(), (edit(2), String::new()), "with the reply: {with_the_reply}");
    }
}

// A connection the app keeps open carries every call: the check before each one opens no other.
#[test]
fn calls_share_the_connection_the_window_keeps_open() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    assert!(!window.is_usable(), "not connected yet");
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        for _ in 0..2 {
            let request = end.request();
            end.answer(&request, "");
        }
        end
    });
    assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
    assert!(window.is_usable());
    assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)));
    drop(window);
    assert_eq!(app.join().unwrap().rest(), "");
}

// The app closed the connection and takes no new one: the call says nothing was sent, not that it may
// have run. (The listener stays, so nothing else can be given its port meanwhile.)
#[test]
fn a_call_that_cannot_reconnect_to_the_window_says_nothing_was_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let request = end.request();
        end.answer(&request, "");
        drop(end);
        let (refused, _) = listener.accept().unwrap();
        refused.set_read_timeout(Some(WAIT)).unwrap();
        let mut sent = String::new();
        BufReader::new(refused).read_line(&mut sent).unwrap();
        sent
    });
    assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
    wait_while_usable(|| window.is_usable());
    let e = window.call("engine.execute", edit(2)).unwrap_err();
    assert!(e.contains("not reachable") && e.contains("nothing was sent"), "{e}");
    assert!(!e.contains("may or may not have run"), "{e}");
    let sent = app.join().unwrap();
    assert!(sent.contains(CHALLENGE_METHOD) && !sent.contains("engine.execute"), "{sent}");
}

/// Takes the next connection on `listener`, answers the first `answered` lines of its sign-in and
/// tells `waiting` once it read the next one, which it leaves unanswered. Returns what the client
/// sent before it closed the connection.
fn leave_sign_in_unanswered(listener: &TcpListener, answered: usize, waiting: &mpsc::Sender<()>) -> String {
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let (mut out, mut reader) = (&stream, BufReader::new(&stream));
    let mut handshake = ServerHandshake::new();
    let mut sent = String::new();
    for _ in 0..answered {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(out, "{}", handshake.reply(line.trim_end(), TOKEN).0).unwrap();
        sent.push_str(&line);
    }
    reader.read_line(&mut sent).unwrap();
    waiting.send(()).ok();
    while reader.read_line(&mut sent).is_ok_and(|n| n > 0) {}
    sent
}

/// A token canceled once `when` has a message (or its sender is gone).
fn canceled_after(when: mpsc::Receiver<()>) -> CancelToken {
    let token = CancelToken::new();
    let raise = token.clone();
    std::thread::spawn(move || {
        let _ = when.recv();
        raise.cancel();
    });
    token
}

// The app takes the connection and answers nothing (it is suspended), or stops after the challenge:
// a canceled call stops waiting for the sign-in, and its request is not sent.
#[test]
fn a_call_canceled_during_the_sign_in_stops_and_sends_nothing() {
    for answered in [0, 1] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
        let (waiting, asked) = mpsc::channel();
        let app = std::thread::spawn(move || leave_sign_in_unanswered(&listener, answered, &waiting));
        let e = cancel::scope(&canceled_after(asked), None, || window.call("engine.execute", edit(1))).unwrap_err();
        assert!(e.contains("canceled") && e.contains("nothing was sent"), "answered {answered}: {e}");
        assert!(!window.is_usable(), "answered {answered}");
        let sent = app.join().unwrap();
        assert_eq!(sent.lines().count(), answered + 1, "{sent}");
        assert!(sent.contains(CHALLENGE_METHOD) && !sent.contains("engine.execute"), "{sent}");
    }
}

// An app that doesn't answer the sign-in in the time given for it is reported, without a cancel.
#[test]
fn a_sign_in_the_window_does_not_answer_ends_in_time() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    window.set_sign_in_timeout(Duration::ZERO);
    let (waiting, _asked) = mpsc::channel();
    let app = std::thread::spawn(move || leave_sign_in_unanswered(&listener, 0, &waiting));
    let e = window.call("engine.execute", edit(1)).unwrap_err();
    assert!(e.contains("did not answer in time") && e.contains("nothing was sent"), "{e}");
    let sent = app.join().unwrap();
    assert!(sent.contains(CHALLENGE_METHOD) && !sent.contains("engine.execute"), "{sent}");
}

// The app sends its answer to the sign-in without a pause and without an end: the cancel, or the end of
// the time for the sign-in, stops the call between two parts of it.
#[test]
fn a_sign_in_answer_that_never_ends_stops_with_the_call() {
    for canceled in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
        window.set_sign_in_timeout(if canceled { WAIT } else { Duration::from_millis(50) });
        let (waiting, asked) = mpsc::channel();
        let app = std::thread::spawn(move || {
            let (mut out, _) = listener.accept().unwrap();
            // Until the client closes the connection.
            while out.write_all(b" ").is_ok() {
                waiting.send(()).ok();
            }
        });
        let token = if canceled { canceled_after(asked) } else { CancelToken::new() };
        let e = cancel::scope(&token, None, || window.call("engine.execute", edit(1))).unwrap_err();
        let why = if canceled { SIGN_IN_CANCELED } else { "did not answer in time" };
        assert!(e.contains(why) && e.contains("nothing was sent"), "canceled {canceled}: {e}");
        app.join().unwrap();
    }
}

// A canceled step drops the connection of an atomic batch. The batch still signs in again to close
// its undo group, so later edits don't join it, and a call canceled before it signs in opens nothing.
#[test]
fn a_canceled_atomic_batch_still_closes_its_undo_group() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let (waiting, asked) = mpsc::channel();
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let begin = end.request();
        end.answer(&begin, "");
        let step = end.request();
        waiting.send(()).unwrap();
        // Until the canceled step closed the connection.
        let after_step = end.rest();
        let close = AppEnd::accept(&listener).request();
        listener.set_nonblocking(true).unwrap();
        let commands = [begin, step, close].map(|r| r["params"]["command"].clone());
        (commands, after_step, listener)
    });
    window.connect().unwrap();
    // The call that closes the group has longer to sign in than the others.
    window.set_sign_in_timeout(Duration::ZERO);
    let token = canceled_after(asked);
    let steps = json!({"atomic": true, "steps": [{"id": "shape.rectangle", "params": {"width": 1}}]});
    let r = cancel::scope(&token, None, || crate::tools::call_tool(&mut window, "command_batch", &steps));
    assert!(r.is_error, "{:?}", r.content);
    let (commands, after_step, listener) = app.join().unwrap();
    assert_eq!(commands, ["edit.undoGroup.begin", "shape.rectangle", "edit.undoGroup.end"]);
    assert_eq!(after_step, "");

    let e = cancel::scope(&token, None, || window.call("engine.execute", edit(2))).unwrap_err();
    assert!(e.contains("canceled") && e.contains("nothing was sent"), "{e}");
    assert!(listener.accept().is_err_and(|e| e.kind() == ErrorKind::WouldBlock), "a canceled call connected");
}

// The cancel comes while the app opens the undo group of an atomic batch, so the client can't tell whether the group is
// open. The batch signs in again, ends the group by its owner and runs no step. It waits for the answer to that end, so
// its error does not say that the group may still be open.
#[test]
fn an_atomic_batch_canceled_while_its_undo_group_opens_ends_that_group() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut window = Window::new(port, TOKEN.into());
    let (waiting, asked) = mpsc::channel();
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let begin = end.request();
        waiting.send(()).unwrap();
        // Until the canceled begin closed the connection.
        let after_begin = end.rest();
        let mut end = AppEnd::accept(&listener);
        let close = end.request();
        let waited_for = end.still_waited_for();
        if waited_for {
            end.answer(&close, "");
        }
        (begin, after_begin, close, waited_for)
    });
    window.connect().unwrap();
    window.set_sign_in_timeout(Duration::ZERO);
    let steps = json!({"atomic": true, "steps": [{"id": "shape.rectangle", "params": {"width": 1}}]});
    let r = cancel::scope(&canceled_after(asked), None, || crate::tools::call_tool(&mut window, "command_batch", &steps));
    assert!(r.is_error, "{:?}", r.content);
    // A batch that did not sign in again leaves the app waiting for a client.
    drop(TcpStream::connect(("127.0.0.1", port)));
    let (begin, after_begin, close, waited_for) = app.join().unwrap();
    assert!(waited_for, "the batch left before the app answered the end");
    let error = r.content[0]["text"].as_str().unwrap();
    assert!(error.contains("`engine.execute` cancelled") && !error.contains("may still be open"), "{error}");
    assert_eq!((&begin["params"]["command"], after_begin.as_str()), (&json!("edit.undoGroup.begin"), ""));
    let owner = &begin["params"]["params"]["owner"];
    assert!(owner.is_string(), "{begin}");
    assert_eq!(close["params"], json!({"command": "edit.undoGroup.end", "params": {"owner": owner}}));
}

// The same through plain `mcp`, which connects to a window to find it, and signs in to one it has not
// used yet.
#[test]
fn a_canceled_call_looks_for_the_window_only_to_close_an_undo_group() {
    let dir = TempFolder::new("agents-canceled");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    publish(&dir, listener.local_addr().unwrap().port());
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    let token = CancelToken::new();
    token.cancel();
    let mut canceled_call = |params| cancel::scope(&token, None, || b.call("engine.execute", params));
    let e = canceled_call(edit(1)).unwrap_err();
    assert!(e.contains(SIGN_IN_CANCELED) && e.contains("nothing was sent"), "{e}");
    assert!(listener.accept().is_err_and(|e| e.kind() == ErrorKind::WouldBlock), "a canceled call connected");

    publish(&dir, fake_window(TOKEN).0);
    let closed = canceled_call(json!({"command": "edit.undoGroup.end", "params": {}}));
    assert_eq!(closed, Ok(json!({"window": true, "method": "engine.execute"})));
}

// A cancel while plain `mcp` signs in to a window it has not used yet: the call says nothing was sent.
#[test]
fn a_call_canceled_while_it_first_signs_in_to_the_window_says_nothing_was_sent() {
    let dir = TempFolder::new("agents-canceled-first-sign-in");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    publish(&dir, listener.local_addr().unwrap().port());
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    let (waiting, asked) = mpsc::channel();
    let app = std::thread::spawn(move || {
        // The look whether anything listens there.
        drop(listener.accept().unwrap());
        leave_sign_in_unanswered(&listener, 0, &waiting)
    });
    let e = cancel::scope(&canceled_after(asked), None, || b.call("engine.execute", edit(1))).unwrap_err();
    assert!(e.contains(SIGN_IN_CANCELED) && e.contains("nothing was sent"), "{e}");
    let sent = app.join().unwrap();
    assert!(sent.contains(CHALLENGE_METHOD) && !sent.contains("engine.execute"), "{sent}");
}

// The call that closes an undo group has longer to sign in, also to a window plain `mcp` has not used
// yet; the calls before and after it don't.
#[test]
fn closing_an_undo_group_has_longer_to_sign_in_to_a_new_window() {
    let dir = TempFolder::new("agents-group-new-window");
    let mut cfg = LiveConfig::new(dir.to_path_buf(), settings_headless);
    cfg.allowed = |_| true;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.sign_in_timeout = Duration::ZERO;
    let mut b = LiveBackend::new(cfg);
    for _ in 0..2 {
        publish(&dir, fake_window(TOKEN).0);
        let e = b.call("engine.execute", edit(1)).unwrap_err();
        assert!(e.contains("did not answer in time") && e.contains("nothing was sent"), "{e}");
        let closed = b.call("engine.execute", json!({"command": "edit.undoGroup.end", "params": {}}));
        assert!(closed.as_ref().is_ok_and(|r| r["window"] == true), "{closed:?}");
    }
}

// A tool that asks whether the window is open before its call stops when the window can't be reached,
// rather than send the request it would make for a session without one.
#[test]
fn a_tool_stops_when_its_look_for_the_window_fails() {
    for (tool, args) in [
        ("invoke_menu", json!({"command": "select.all"})),
        ("open_file", json!({"path": "drawing.svg"})),
        ("save_file", json!({"path": "drawing.svg"})),
        ("save_file", json!({})),
    ] {
        let dir = TempFolder::new("agents-lookup-fails");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        publish(&dir, listener.local_addr().unwrap().port());
        let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
        let app = std::thread::spawn(move || {
            // The look whether anything listens there, then the sign-in, which fails. After it the app
            // is gone, and a second look would find no window.
            drop(listener.accept().unwrap());
            let (sign_in, _) = listener.accept().unwrap();
            drop(listener);
            drop(sign_in);
        });
        let r = crate::tools::call_tool(&mut b, tool, &args);
        app.join().unwrap();
        let text = r.content[0]["text"].as_str().unwrap_or_default();
        assert!(r.is_error && text.contains("couldn't reach") && text.contains("nothing was sent"), "{tool} {args}: {text}");
    }
}

// A session without a window has none to look for: a canceled call runs to its next checkpoint there.
#[test]
fn a_canceled_call_still_reaches_the_headless_session() {
    let dir = TempFolder::new("agents-canceled-headless");
    let mut b = live(&dir, |_| false, settings_error, dir.file("Agents"));
    let before = b.call("document.inspect", json!({})).unwrap()["objects"].as_u64().unwrap();
    let token = CancelToken::new();
    token.cancel();
    let rectangle = json!({"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}});
    cancel::scope(&token, None, || b.call("engine.execute", rectangle)).unwrap();
    assert_eq!(b.call("document.inspect", json!({})).unwrap()["objects"], before + 1);
}

/// An edit longer than the buffers between the two ends of a connection hold.
fn long_edit() -> Value {
    json!({"command": "shape.rectangle", "params": {"name": "x".repeat(32 << 20)}})
}

// The app reads nothing after the sign-in: a canceled call stops waiting for it to take the rest of a
// long request.
#[test]
fn a_call_canceled_while_the_window_does_not_read_it_stops() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let (done, held) = mpsc::channel::<()>();
    let app = std::thread::spawn(move || {
        let end = AppEnd::accept(&listener);
        let _ = held.recv_timeout(WAIT);
        drop(end);
    });
    window.connect().unwrap();
    let token = CancelToken::new();
    token.cancel();
    let e = cancel::scope(&token, None, || window.call("engine.execute", long_edit())).unwrap_err();
    assert!(e.contains("cancelled"), "{e}");
    assert!(!window.is_usable(), "the rest of the request can't follow on this connection");
    done.send(()).ok();
    app.join().unwrap();
}

// A request the app takes in parts arrives whole, and the connection goes on.
#[test]
fn a_long_request_reaches_the_window_whole() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let long = end.request();
        writeln!(end.out(), "{}", json!({"id": long["id"], "ok": true, "result": "long"})).unwrap();
        let next = end.request();
        end.answer(&next, "");
        long["params"] == long_edit()
    });
    assert_eq!(window.call("engine.execute", long_edit()), Ok(json!("long")));
    assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)));
    assert!(app.join().unwrap(), "the long request changed on the way");
}

// The app refuses a too long request after its first part and closes the connection, so the client's
// write fails: the call still reports the app's reason. (Windows drops what a reset connection held.)
#[cfg(unix)]
#[test]
fn a_refusal_that_ends_the_write_reports_the_reason() {
    let why = "request exceeds 1048576 bytes";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        assert!(!end.reader.fill_buf().unwrap().is_empty());
        // In one write: the reset drops a part the system still holds back.
        end.out().write_all(format!("{}\n", json!({"id": null, "ok": false, "error": why})).as_bytes()).unwrap();
    });
    let e = window.call("engine.execute", long_edit()).unwrap_err();
    assert!(e.contains(why) && e.contains("nothing was run"), "{e}");
    assert!(!e.contains("may or may not have run"), "{e}");
    app.join().unwrap();
}

// A request the app read and never answered may have run: it is reported and not sent again, and the
// next call opens a new connection with only its own request.
#[test]
fn a_request_the_window_never_answered_is_not_sent_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut lost = AppEnd::accept(&listener);
        let first = lost.request();
        drop(lost);
        let mut next = AppEnd::accept(&listener);
        let second = next.request();
        next.answer(&second, "");
        (first["params"].clone(), second["params"].clone())
    });
    let e = window.call("engine.execute", edit(1)).unwrap_err();
    assert!(e.contains("may or may not have run"), "{e}");
    assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)));
    assert_eq!(app.join().unwrap(), (edit(1), edit(2)));
}

// The app refuses a request it would not read (one over its size limit) with a null id, or none: the
// call reports the app's reason and that nothing was run. The refused connection carries nothing
// more, even while the app holds it open, and the next call opens a new one.
#[test]
fn a_request_the_window_refuses_without_an_id_reports_the_reason() {
    let why = "request exceeds 1048576 bytes";
    for refusal in [json!({"id": null, "ok": false, "error": why}), json!({"ok": false, "error": why})] {
        let line = refusal.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
        let app = std::thread::spawn(move || {
            let mut refused = AppEnd::accept(&listener);
            let first = refused.request();
            writeln!(refused.out(), "{line}").unwrap();
            // This end stays open until the client drops the connection, or for `WAIT`.
            let sent_after = refused.rest();
            let mut next = AppEnd::accept(&listener);
            let second = next.request();
            next.answer(&second, "");
            (first["params"].clone(), sent_after, second["params"].clone())
        });
        let e = window.call("engine.execute", edit(1)).unwrap_err();
        assert!(e.contains(why) && e.contains("nothing was run"), "{refusal}: {e}");
        assert!(!e.contains("may or may not have run"), "{refusal}: {e}");
        assert_eq!(window.call("engine.execute", edit(2)), Ok(edit(2)), "{refusal}");
        assert_eq!(app.join().unwrap(), (edit(1), String::new(), edit(2)), "{refusal}");
    }
}

// An app at its connection limit refuses the connection with a null id, whether it says so instead
// of the challenge or of the sign-in: the call reports the reason and that nothing was sent.
#[test]
fn a_connection_the_window_refuses_without_an_id_reports_the_reason() {
    for challenge_answered in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let (mut out, mut reader) = (&stream, BufReader::new(&stream));
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if challenge_answered {
                let (reply, _) = ServerHandshake::new().reply(line.trim_end(), TOKEN);
                writeln!(out, "{reply}").unwrap();
                reader.read_line(&mut line).unwrap();
            }
            writeln!(out, "{}", json!({"id": null, "ok": false, "error": "connection limit reached"})).unwrap();
            // Whatever the client still sends on the refused connection.
            let _ = reader.read_line(&mut line);
            line
        });
        let e = window.call("engine.execute", edit(1)).unwrap_err();
        assert!(e.contains("refused the connection: connection limit reached"), "challenge answered: {challenge_answered}: {e}");
        assert!(e.contains("nothing was sent"), "challenge answered: {challenge_answered}: {e}");
        assert!(!window.is_usable(), "challenge answered: {challenge_answered}");
        let sent = app.join().unwrap();
        assert!(sent.contains(CHALLENGE_METHOD) && !sent.contains("engine.execute"), "{sent}");
    }
}

// Only a refusal answers a call without its id. A success or a notification that carries none is
// skipped, and the call takes its own reply.
#[test]
fn a_line_without_an_id_that_refuses_nothing_is_skipped() {
    let strays = [json!({"id": null, "ok": true, "result": "stray"}), json!({"ok": true, "result": "stray"}), json!({"event": "changed"})];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let request = end.request();
        for stray in strays {
            writeln!(end.out(), "{stray}").unwrap();
        }
        end.answer(&request, "");
        end
    });
    assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
    assert!(window.is_usable(), "the connection stays open");
    drop(window);
    assert_eq!(app.join().unwrap().rest(), "");
}

// A child process that starts while the client is connected does not keep the connection open: the
// app sees it end when the client drops it. (Only Windows passes a copy of a socket on.)
#[cfg(windows)]
#[test]
fn a_child_process_does_not_keep_a_dropped_connection_open() {
    use std::process::{Command, Stdio};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut window = Window::new(listener.local_addr().unwrap().port(), TOKEN.into());
    let (client_left, left) = mpsc::channel();
    let app = std::thread::spawn(move || {
        let mut end = AppEnd::accept(&listener);
        let request = end.request();
        end.answer(&request, "");
        let _ = left.recv();
        let mut rest = String::new();
        // Fails after `WAIT` when the connection stays open.
        end.reader.read_line(&mut rest).map(|_| rest).map_err(|e| e.kind())
    });
    assert_eq!(window.call("engine.execute", edit(1)), Ok(edit(1)));
    // It runs until its input closes.
    let mut child = Command::new("sort").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    drop(window);
    client_left.send(()).unwrap();
    let ended = app.join().unwrap();
    let running = child.try_wait().unwrap().is_none();
    drop(child.stdin.take());
    child.wait().unwrap();
    assert!(running, "the child process ended first");
    assert_eq!(ended, Ok(String::new()), "the connection stayed open while a child process ran");
}

// Without the `AI-MCP` flag, VectorCraft's own consent decides, read from the settings folder on each
// call: with it off and the app closed, plain `mcp` runs headless as before; with it on, the
// closed-app choice applies (an error asking to open VectorCraft here). The open window is found
// through its connection file either way: the app only publishes one while agents may use it.
#[test]
fn without_the_flag_connect_agents_decides_what_plain_mcp_does() {
    fn no_flag(connect_agents: bool) -> bool {
        craft::automation::agents::agents_allowed(false, true, connect_agents)
    }
    let dir = TempFolder::new("agents-connect");
    let backend = |read_agents: ReadAgents| {
        let mut cfg = LiveConfig::new(dir.to_path_buf(), settings_error);
        cfg.allowed = no_flag;
        cfg.read_agents = Some(read_agents);
        cfg.default_folder = Some(dir.file("Agents"));
        LiveBackend::new(cfg)
    };
    let mut off = backend(|dir| (settings_error(dir), false));
    assert!(off.call("document.inspect", json!({})).is_ok(), "off: headless, the closed-app choice doesn't apply");
    let mut on = backend(|dir| (settings_error(dir), true));
    let r = on.call("document.inspect", json!({}));
    assert!(r.as_ref().is_err_and(|e| e.contains("isn't running")), "{r:?}");
}

// `agent_folders` shows the folders the window enforces, not the saved ones: none here, as when a
// saved folder can't be used and the window refuses every file.
#[test]
fn the_window_reports_the_folders_it_enforces() {
    let dir = TempFolder::new("agents-window-enforced");
    let (port, served) = fake_window_with_folders(TOKEN, Some(json!({"read_folder": null, "write_folder": null})));
    publish(&dir, port);
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders, json!({"read_folder": null, "write_folder": null}));
    assert!(served.load(Ordering::SeqCst) >= 1);
}

// With agents off the app doesn't listen (its link is the gate), and plain `mcp` runs headless with
// only the command's folders, none here: the closed-app choice (an error here) is for agents the person let in.
#[test]
fn with_agents_off_plain_mcp_runs_headless() {
    let dir = TempFolder::new("agents-off");
    let mut b = live(&dir, |_| false, settings_error, dir.file("Agents"));
    assert!(!b.has_ui());
    let r = b.call("document.inspect", json!({}));
    assert!(r.as_ref().is_ok_and(|r| r["window"] != true), "{r:?}");
    assert_no_file_access(&mut b, &dir);
    assert!(!dir.file("Agents").exists(), "the agent folder is made only for agents the person let in");
}

/// `b` runs without a window and may open and save nothing.
fn assert_no_file_access(b: &mut LiveBackend, dir: &TempFolder) {
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap(), json!({"read_folder": null, "write_folder": null}));
    let outside = drawing(dir, "outside.svg");
    let e = b.call("app.open", json!({"path": outside})).unwrap_err();
    assert!(e.contains("read authority is absent"), "{e}");
    let saved = dir.file("saved.svg");
    let e = b.call("app.save", json!({"path": saved.to_string_lossy()})).unwrap_err();
    assert!(e.contains("write authority is absent"), "{e}");
    assert!(!saved.exists(), "the refused save must not write the file");
}

/// The path of a small drawing written to `name` in `dir`.
fn drawing(dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="3"/>"#).unwrap();
    path.to_string_lossy().into_owned()
}

thread_local! {
    /// Whether the person lets agents in, for [`switched`].
    static AGENTS_IN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

fn switched(_: bool) -> bool {
    AGENTS_IN.get()
}

/// [`live`] with the folder `given` in `dir` as the command's own folder of both kinds, while the
/// person lets agents in as [`AGENTS_IN`] says.
fn live_with_folder(dir: &TempFolder, given: &str) -> LiveBackend {
    let folder = dir.file(given);
    std::fs::create_dir(&folder).unwrap();
    let mut cfg = LiveConfig::new(dir.to_path_buf(), settings_headless);
    cfg.allowed = switched;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.roots = AutomationRoots::new(&[&folder], &[&folder]).unwrap();
    LiveBackend::new(cfg)
}

/// `b` runs without a window in the folder `given` of `dir`, and nowhere else, the app's agent folder included.
fn assert_only_in(b: &mut LiveBackend, dir: &TempFolder, given: &str) {
    let folder = shown(std::fs::canonicalize(dir.file(given)).unwrap());
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap(), json!({"read_folder": folder, "write_folder": folder}));
    let inside = drawing(&dir.file(given), "inside.svg");
    b.call("app.open", json!({"path": inside})).unwrap();
    std::fs::create_dir_all(dir.file("Agents")).unwrap();
    for outside in [drawing(dir, "outside.svg"), drawing(&dir.file("Agents"), "agents.svg")] {
        let e = b.call("app.open", json!({"path": outside})).unwrap_err();
        assert!(e.contains("outside the read root"), "{outside}: {e}");
    }
}

// The command's folders don't keep plain `mcp` from the window, which uses its own agent folders and
// says so. Once the window is closed, the session without one has the command's folders and no more,
// also after the person stopped letting agents in.
#[test]
fn the_commands_folders_hold_after_the_window_closed() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-given-folders");
    let own = json!({"read_folder": "/agents", "write_folder": "/agents"});
    let (port, served) = fake_window_with_folders(TOKEN, Some(own));
    publish(&dir, port);
    let mut b = live_with_folder(&dir, "given");
    assert_eq!(b.call("document.inspect", json!({})).unwrap()["window"], true);
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], "/agents");
    assert_eq!(folders["note"], WINDOW_FOLDERS_NOTE);
    let answered = served.load(Ordering::SeqCst);

    publish(&dir, closed_port());
    assert_only_in(&mut b, &dir, "given");
    AGENTS_IN.set(false);
    assert_only_in(&mut b, &dir, "given");
    assert_eq!(served.load(Ordering::SeqCst), answered, "nothing more went to the window");
}

#[test]
fn a_second_write_folder_works_after_the_window_closed() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-second-write-folder");
    let (first, second) = (dir.file("first"), dir.file("second"));
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let mut cfg = LiveConfig::new(dir.to_path_buf(), settings_headless);
    cfg.allowed = switched;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.roots = AutomationRoots::new(&[&first], &[&first, &second]).unwrap();
    let mut b = LiveBackend::new(cfg);
    let (port, _) = fake_window(TOKEN);
    publish(&dir, port);
    assert_eq!(b.call("document.inspect", json!({})).unwrap()["window"], true);

    publish(&dir, closed_port());
    let input = drawing(&first, "input.svg");
    b.call("app.open", json!({"path": input})).unwrap();
    assert!(!b.has_ui());
    let output = second.join("output.vectorcraft");
    b.call("app.save", json!({"path": output.to_str().unwrap()})).unwrap();
    assert!(output.is_file());
}

// An agent the person doesn't let in gets a session with the command's folders only.
#[test]
fn the_commands_folders_hold_while_agents_may_not_use_the_window() {
    AGENTS_IN.set(false);
    let dir = TempFolder::new("agents-off-given-folders");
    let mut b = live_with_folder(&dir, "given");
    assert_only_in(&mut b, &dir, "given");
    AGENTS_IN.set(true);
    assert_only_in(&mut b, &dir, "given");
}

// The window's answer has no note when its folders are the command's.
#[test]
fn a_window_with_the_commands_folders_answers_without_a_note() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-same-folders");
    let mut b = live_with_folder(&dir, "given");
    let folder = shown(std::fs::canonicalize(dir.file("given")).unwrap());
    let same = json!({"read_folder": folder, "write_folder": folder});
    let (port, _served) = fake_window_with_folders(TOKEN, Some(same.clone()));
    publish(&dir, port);
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap(), same);
}

// A session with folders never asks the window for any file, also while the window's setting would grant it: each of its
// requests goes out as it is, and the window answers it in the agent folders.
#[test]
fn a_session_with_folders_never_asks_the_window_for_any_file() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-folders-setting-on");
    let mut b = live_with_folder(&dir, "given");
    let (port, served) = fake_window_answering(TOKEN, |method, params| Ok(json!({"method": method, "params": params})));
    publish(&dir, port);
    let calls = [
        ("app.open", json!({"path": "/elsewhere/b.svg"})),
        ("engine.execute", json!({"command": "edit.undoGroup.end", "params": {}})),
        ("document.inspect", json!({})),
    ];
    for (method, params) in calls {
        assert_eq!(b.call(method, params.clone()), Ok(json!({"method": method, "params": params})));
    }
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap()["method"], FOLDERS_METHOD);
    assert_eq!(served.load(Ordering::SeqCst), 4);
}

// `--connect` keeps to an app whose own folders lie inside the command's.
#[test]
fn a_remote_app_needs_folders_inside_the_commands() {
    let dir = TempFolder::new("remote-folders");
    let (given, inner) = (dir.file("given"), dir.file("given").join("inner"));
    std::fs::create_dir_all(&inner).unwrap();
    let roots = AutomationRoots::new(&[&given], &[&given]).unwrap().unwrap();
    let connect = |folders: Option<Value>| {
        let (port, _served) = fake_window_with_folders(TOKEN, folders);
        crate::Remote::connect(&format!("127.0.0.1:{port}"), TOKEN).map_err(|e| e.to_string()).and_then(|app| app.within(Arc::clone(&roots)))
    };
    let (inner, outside) = (inner.to_string_lossy(), dir.to_string_lossy());
    let own = json!({"read_folder": inner, "write_folder": inner});
    let mut app = connect(Some(own.clone())).unwrap();
    assert_eq!(app.call(FOLDERS_METHOD, json!({})).unwrap(), own);
    assert_eq!(app.call("document.inspect", json!({})).unwrap()["window"], true);
    let several = json!({"read_folder": inner, "read_folders": [given.to_str().unwrap(), inner], "write_folder": inner});
    let mut app = connect(Some(several.clone())).unwrap();
    assert_eq!(app.call(FOLDERS_METHOD, json!({})).unwrap(), several);
    for (folders, why) in [
        (Some(json!({"read_folder": null, "write_folder": null, "unrestricted": true})), "started without folders"),
        (Some(json!({"read_folder": inner, "write_folder": inner, "unrestricted": "no"})), "didn't say which folders"),
        (Some(json!({"read_folder": inner, "write_folder": null})), "has no --automation-write-root"),
        (Some(json!({"read_folder": null, "write_folder": inner})), "has no --automation-read-root"),
        (Some(json!({"read_folder": inner, "write_folder": null, "write_folders": []})), "has no --automation-write-root"),
        (Some(json!({"read_folder": null, "write_folder": null})), "has no --automation-read-root"),
        (Some(json!({"read_folder": inner, "write_folder": outside})), "uses other folders"),
        (Some(json!({"read_folder": inner, "read_folders": [inner, outside], "write_folder": inner})), "uses other folders"),
        (Some(json!({"read_folder": inner, "read_folders": [given.to_str().unwrap()], "write_folder": inner})), "didn't say which folders"),
        (Some(json!({"read_folder": inner, "write_folder": null, "write_folders": [inner]})), "didn't say which folders"),
        (Some(json!({"read_folder": 1, "write_folder": inner})), "didn't say which folders"),
        (Some(json!({})), "didn't say which folders"),
        (None, "didn't say which folders"),
    ] {
        let refused = connect(folders.clone()).map(drop);
        assert!(refused.as_ref().is_err_and(|e| e.contains(why) && e.contains(crate::backend::START)), "{folders:?}: {refused:?}");
    }
}

// With `--connect` and no folders, the setting of the app that is connected counts: it is on there, and the app has no
// folders of its own or both kinds. Each call asks for any file, so turning it off there ends the access.
#[test]
fn a_remote_client_without_folders_follows_the_apps_setting() {
    let connect = |on: bool, folders: Value| {
        let on = Arc::new(AtomicBool::new(on));
        let (port, _served) = fake_any_file_app(Arc::clone(&on), folders);
        let app = Remote::connect(&format!("127.0.0.1:{port}"), TOKEN).map_err(|e| e.to_string()).and_then(Remote::any_file);
        (app, on)
    };
    let none = json!({"read_folder": null, "write_folder": null, "unrestricted": true});
    for folders in [none.clone(), json!({"read_folder": "/in", "write_folder": "/out"})] {
        let (app, on) = connect(true, folders.clone());
        let mut app = app.unwrap();
        assert_eq!(app.describe().contains(ANY_FILE_NOTE), folders == none, "an app with folders grants only those: {}", app.describe());
        assert_eq!(app.call(FOLDERS_METHOD, json!({})), Ok(folders));
        assert_eq!(app.call("document.inspect", json!({})).unwrap()["method"], "document.inspect");
        on.store(false, Ordering::SeqCst);
        assert_eq!(app.call("document.inspect", json!({})), Err(ANY_FILE_OFF.into()));
        for reconnects in [false, true] {
            if reconnects {
                app.lose_connection();
            }
            let end = app.call("engine.execute", json!({"command": "edit.undoGroup.end", "params": {}}));
            assert!(end.is_ok(), "an open batch still ends, reconnecting {reconnects}: {end:?}");
        }
        let after = app.call("document.inspect", json!({}));
        assert!(after.as_ref().is_err_and(|e| e.contains(ANY_FILE_OFF)), "{after:?}");
    }
    for (on, folders, why) in [
        (false, none, ANY_FILE_OFF),
        (true, json!({"read_folder": "/in", "write_folder": null}), "has no --automation-write-root"),
        (true, json!({"read_folder": null, "write_folder": "/out"}), "has no --automation-read-root"),
        (true, json!({}), "didn't say which folders"),
    ] {
        let refused = connect(on, folders.clone()).0.map(drop);
        assert!(refused.as_ref().is_err_and(|e| e.contains(why)), "{folders}: {refused:?}");
    }
    let (port, _served) = fake_window_answering(TOKEN, |method, _| Err(format!("unknown method `{method}`")));
    let old = Remote::connect(&format!("127.0.0.1:{port}"), TOKEN).unwrap().any_file().map(drop);
    assert!(old.as_ref().is_err_and(|e| e.contains("update VectorCraft")), "{old:?}");
}

/// Plain `mcp` started without folders while “Let agents use files outside their folders” is `on`, as the CLI makes it.
fn live_without_folders(dir: &TempFolder, on: &Arc<AtomicBool>) -> AnyFileSession {
    let setting = Arc::clone(on);
    let roots = AutomationRoots::any_file(move || setting.load(Ordering::SeqCst));
    let mut cfg = LiveConfig::new(dir.to_path_buf(), settings_headless);
    cfg.allowed = switched;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.roots = Some(Arc::clone(&roots));
    AnyFileSession::new(Box::new(LiveBackend::new(cfg)), roots)
}

// Without folders, a session without a window opens and saves any file while the setting is on, and none once it is off:
// its calls are refused then, also those that use no file. The app's agent folder isn't made for it.
#[test]
fn a_session_without_folders_uses_any_file_until_the_setting_is_off() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-any-file");
    let on = Arc::new(AtomicBool::new(true));
    let mut b = live_without_folders(&dir, &on);
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!((&folders["unrestricted"], &folders["note"]), (&json!(true), &json!(ANY_FILE_NOTE)));
    b.call("app.open", json!({"path": drawing(&dir, "any.svg")})).unwrap();
    let saved = dir.file("saved.svg");
    b.call("app.export", json!({"path": saved, "format": "svg"})).unwrap();
    assert!(saved.exists() && !dir.file("Agents").exists());
    on.store(false, Ordering::SeqCst);
    let description = b.describe();
    assert!(description.contains(ANY_FILE_OFF), "{description}");
    assert!(!description.contains(ANY_FILE_NOTE), "{description}");
    for (method, params) in [("app.open", json!({"path": saved})), ("document.inspect", json!({}))] {
        assert_eq!(b.call(method, params), Err(ANY_FILE_OFF.into()), "{method}");
    }
    assert_eq!(b.ui(), Err(ANY_FILE_OFF.into()), "nothing starts the app for it");
}

// The setting ends the access of the files themselves, whatever asks for them.
#[test]
fn a_headless_session_without_folders_opens_nothing_once_the_setting_is_off() {
    let dir = TempFolder::new("agents-any-file-off");
    let mut h = Headless::with_document().with_automation_roots(Some(AutomationRoots::any_file(|| false)));
    let refused = h.call("app.open", json!({"path": drawing(&dir, "any.svg")}));
    assert!(refused.as_ref().is_err_and(|e| e.contains(ANY_FILE_TURNED_OFF)), "{refused:?}");
}

// Every call to the window asks for any file, and a window from before the setting is told apart.
#[test]
fn a_session_without_folders_asks_the_window_for_any_file() {
    AGENTS_IN.set(true);
    let dir = TempFolder::new("agents-any-file-window");
    let on = Arc::new(AtomicBool::new(true));
    let (port, _served) = fake_any_file_app(Arc::clone(&on), json!({"read_folder": null, "write_folder": null, "unrestricted": true}));
    publish(&dir, port);
    let mut b = live_without_folders(&dir, &on);
    assert_eq!(b.call("document.inspect", json!({})).unwrap()["window"], true);
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap()["unrestricted"], true);
    assert!(b.has_ui());
    on.store(false, Ordering::SeqCst);
    assert!(!b.has_ui());
    on.store(true, Ordering::SeqCst);

    let (port, _served) = fake_window_answering(TOKEN, |method, _| Err(format!("unknown method `{method}`")));
    publish(&dir, port);
    let old = b.call("document.inspect", json!({}));
    assert!(old.as_ref().is_err_and(|e| e.contains("update VectorCraft")), "{old:?}");
}

// The MCP server's instructions say what an agent without folders may use, and why.
#[test]
fn the_instructions_name_the_wider_access() {
    let instructions = |backend: Box<dyn Backend>| {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
        Server::new(backend).handle(request).unwrap()["result"]["instructions"].as_str().unwrap().to_owned()
    };
    let roots = AutomationRoots::any_file(|| true);
    assert!(instructions(Box::new(AnyFileSession::new(Box::new(Headless::new()), roots))).contains(ANY_FILE_NOTE));
    let roots = AutomationRoots::any_file(|| false);
    let off = instructions(Box::new(AnyFileSession::new(Box::new(Headless::new()), roots)));
    assert!(off.contains(ANY_FILE_OFF), "{off}");
    assert!(!off.contains(ANY_FILE_NOTE), "{off}");
    assert!(!instructions(Box::<Headless>::default()).contains(ANY_FILE_NOTE));
}

#[test]
fn a_window_that_cannot_prove_the_token_gets_nothing() {
    let dir = TempFolder::new("agents-bad-token");
    let (port, served) = fake_window("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210");
    publish(&dir, port);
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    let e = b.call("document.inspect", json!({})).unwrap_err();
    assert!(e.contains("could not prove"), "{e}");
    assert_eq!(served.load(Ordering::SeqCst), 0);
}

// A tool that needs the window reports why the window could not be reached, not that it is closed.
#[test]
fn a_ui_tool_reports_why_the_window_could_not_be_reached() {
    let dir = TempFolder::new("agents-ui-bad-token");
    let (port, served) = fake_window("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210");
    publish(&dir, port);
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    let r = crate::tools::call_tool(&mut b, "inspect_ui", &json!({}));
    assert!(r.is_error);
    let text = r.content[0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("could not prove"), "{text}");
    assert!(!text.contains(crate::agents::NEEDS_WINDOW), "{text}");
    assert_eq!(served.load(Ordering::SeqCst), 0);
}

#[test]
fn a_connection_file_with_nothing_listening_follows_the_closed_app_choice() {
    let dir = TempFolder::new("agents-stale");
    publish(&dir, closed_port());
    let mut b = live(&dir, |_| true, settings_error, dir.file("Agents"));
    let e = b.call("document.inspect", json!({})).unwrap_err();
    assert!(e.contains("isn't running"), "{e}");

    // Headless: a session without a window, confined to the agent folders.
    let mut b = live(&dir, |_| true, settings_headless, dir.file("Agents"));
    assert!(!b.has_ui());
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], json!(std::fs::canonicalize(dir.file("Agents")).map(shown).unwrap()));
    let outside = dir.file("outside.svg");
    std::fs::write(&outside, r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="3"/>"#).unwrap();
    let e = b.call("app.open", json!({"path": outside.to_string_lossy()})).unwrap_err();
    assert!(e.contains("outside the read root"), "{e}");
}

// The agent folder can't be made (its parent is a file): the headless session the person chose for
// a closed app gets no file access, rather than access to everything.
#[test]
fn a_headless_agent_session_without_usable_folders_reads_and_writes_nothing() {
    let dir = TempFolder::new("agents-no-folder");
    std::fs::write(dir.file("blocker"), b"").unwrap();
    let mut b = live(&dir, |_| true, settings_headless, dir.file("blocker").join("Agents"));
    assert!(!b.has_ui());
    assert_no_file_access(&mut b, &dir);

    // With Allow Agent Control off, the session has no agent folder to use either.
    fn control_off(dir: &Path) -> AgentSettings {
        let mut s = settings_headless(dir);
        s.allow_agent_control = false;
        s
    }
    let mut b = live(&dir, |_| true, control_off, dir.file("blocker").join("Agents"));
    assert_no_file_access(&mut b, &dir);
}

/// A canonical path as the automation roots show it: without Windows' `\\?\` prefix.
fn shown(p: PathBuf) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map_or(s.clone(), str::to_owned)
}
