//! Plain `mcp` in front of the open window (`crate::agents`): the window gets the calls only while
//! agents are allowed and it proves it holds the token; otherwise the closed-app choice applies.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use craft::automation::agents::{AgentSettings, Connection, TOKEN_FILE, WhenAppClosed, write_connection};
use craft::automation::security::{AuthStep, ServerHandshake};
use serde_json::{Value, json};

use super::TempFolder;
use crate::Backend;
use crate::agents::{FOLDERS_METHOD, LiveBackend, LiveConfig};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A stand-in for the window's control server holding `token`: it authenticates as the shared
/// server does and answers every request with `{"window": true, "method"}`. The count is of the
/// requests it got after authentication. It doesn't know `agent.folders`, as a window from before it.
fn fake_window(token: &'static str) -> (u16, Arc<AtomicUsize>) {
    fake_window_with_folders(token, None)
}

/// [`fake_window`], answering `agent.folders` with `folders` when given.
fn fake_window_with_folders(token: &'static str, folders: Option<Value>) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = Arc::new(AtomicUsize::new(0));
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let count = count.clone();
            let folders = folders.clone();
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut handshake = ServerHandshake::new();
                let mut signed_in = false;
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { return };
                    let reply = if signed_in {
                        count.fetch_add(1, Ordering::SeqCst);
                        let req: Value = serde_json::from_str(&line).unwrap();
                        match (&folders, req["method"] == FOLDERS_METHOD) {
                            (Some(f), true) => json!({"id": req["id"], "ok": true, "result": f}),
                            (None, true) => json!({"id": req["id"], "ok": false, "error": format!("unknown method `{FOLDERS_METHOD}`")}),
                            _ => json!({"id": req["id"], "ok": true, "result": {"window": true, "method": req["method"]}}),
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
    let backend = |read_agents: fn(&Path) -> (AgentSettings, bool)| {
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
// only the command's folders: the closed-app choice (an error here) is for agents the person let in.
#[test]
fn with_agents_off_plain_mcp_runs_headless() {
    let dir = TempFolder::new("agents-off");
    let mut b = live(&dir, |_| false, settings_error, dir.file("Agents"));
    assert!(!b.has_ui());
    let r = b.call("document.inspect", json!({}));
    assert!(r.as_ref().is_ok_and(|r| r["window"] != true), "{r:?}");
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap()["unrestricted"], true);
    assert!(!dir.file("Agents").exists(), "the agent folder is made only for agents the person let in");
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
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_ne!(folders["unrestricted"], true, "{folders}");
    let outside = dir.file("outside.svg");
    std::fs::write(&outside, r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="3"/>"#).unwrap();
    let e = b.call("app.open", json!({"path": outside.to_string_lossy()})).unwrap_err();
    assert!(e.contains("read authority is absent"), "{e}");
    let saved = dir.file("saved.svg");
    let e = b.call("app.save", json!({"path": saved.to_string_lossy()})).unwrap_err();
    assert!(e.contains("write authority is absent"), "{e}");
    assert!(!saved.exists(), "the refused save must not write the file");

    // With Allow Agent Control off, the session is the ordinary headless fallback, as before.
    fn control_off(dir: &Path) -> AgentSettings {
        let mut s = settings_headless(dir);
        s.allow_agent_control = false;
        s
    }
    let mut b = live(&dir, |_| true, control_off, dir.file("blocker").join("Agents"));
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap()["unrestricted"], true);
}

/// A canonical path as the automation roots show it: without Windows' `\\?\` prefix.
fn shown(p: PathBuf) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map_or(s.clone(), str::to_owned)
}
