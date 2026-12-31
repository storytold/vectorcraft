//! Agents in the open window: the link follows the launcher's switch, agent requests stay inside
//! the agent folders, and agents can't change the agent settings.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use craft::automation::agents::{AgentSettings, AgentSwitch, CONNECTION_FILE, read_connection};
use craft::automation::client::ControlClient;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{self, AutomationRoots};

use super::Agents;
use crate::{Services, VectorcraftApp};

/// A test's folder with `settings` (the app's settings folder), `in` (the read folder, with
/// `a.svg`), `out` (the write folder) and `outside` (with `b.svg`).
fn folders(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-ui-agents-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["settings", "in", "out", "outside"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;
    std::fs::write(base.join("in/a.svg"), svg).unwrap();
    std::fs::write(base.join("outside/b.svg"), svg).unwrap();
    base
}

fn s(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

/// An app with the desktop's file services whose agents link follows `switch`, with `in` and `out`
/// as the agent folders; the settings it saves land in the returned list.
fn app_with_agents(base: &Path, switch: AgentSwitch) -> (VectorcraftApp, Arc<Mutex<Vec<AgentSettings>>>) {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut settings = AgentSettings::default();
    settings.read_root = s(base.join("in"));
    settings.write_root = s(base.join("out"));
    let saved = Arc::new(Mutex::new(Vec::new()));
    let into = saved.clone();
    let save: super::SaveFn = Box::new(move |settings, _| {
        into.lock().unwrap().push(settings.clone());
        Ok(())
    });
    let agents =
        Agents::new(Some(base.join("settings")), "VectorCraft test".into(), switch, settings, save).with_default_folder(None).with_inline_jobs();
    let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services).with_agents(agents));
    (app, saved)
}

/// One request from an agent's client through the link's server, answered by the app's frames: the client
/// thread hands its reply back over a channel, and the app runs passes until that reply arrives. The
/// client's own call timeout ends a call the app never answers with an error, so the reply always comes.
fn agent_request(app: &mut VectorcraftApp, client: &mut Option<ControlClient>, method: &str, params: Value) -> Result<Value, String> {
    use std::sync::mpsc::TryRecvError;
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let mut c = client.take().expect("a connected client");
    let sent = method.to_owned();
    let (done, reply) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = c.call(&sent, params);
        let _ = done.send((c, r));
    });
    let mut got = Err(TryRecvError::Empty);
    vectorcraft_testkit::wait_until("the client's reply", || {
        app.run_control(&ctx);
        app.poll_input(&ctx);
        got = reply.try_recv();
        !matches!(got, Err(TryRecvError::Empty))
    });
    let (c, r) = got.unwrap_or_else(|_| panic!("the client thread for {method:?} stopped without a reply"));
    *client = Some(c);
    r
}

// With the launcher's switch naming VectorCraft, the window serves agents on loopback and publishes
// where; their requests open and save only inside the agent folders, while the person is not confined.
#[test]
fn agents_reach_the_window_only_inside_the_agent_folders() {
    let base = folders("on");
    let (mut app, _) = app_with_agents(&base, AgentSwitch::fixed(true, true));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    let port = app.agents.as_ref().and_then(|a| a.status().port).expect("the link listens while the switch allows it");
    let connection = read_connection(&base.join("settings")).unwrap().expect("the connection file is published");
    assert_eq!(connection.port, port);
    let token = std::fs::read_to_string(&connection.token_file).unwrap();
    let mut client = Some(ControlClient::connect(([127, 0, 0, 1], port).into(), token.trim()).unwrap());

    let inside = agent_request(&mut app, &mut client, "app.open", json!({"path": s(base.join("in/a.svg"))}));
    assert!(inside.is_ok(), "{inside:?}");
    let outside = agent_request(&mut app, &mut client, "app.open", json!({"path": s(base.join("outside/b.svg"))}));
    assert!(outside.as_ref().is_err_and(|e| e.contains("outside the read root")), "{outside:?}");
    let saved = agent_request(&mut app, &mut client, "app.export", json!({"path": s(base.join("outside/a.png")), "format": "png"}));
    assert!(saved.as_ref().is_err_and(|e| e.contains("outside the write root")), "{saved:?}");
    assert!(!base.join("outside/a.png").exists());
    // The person at the keyboard opens what they like.
    assert!(app.run("file.open", json!({"path": s(base.join("outside/b.svg"))})).is_ok());
    let _ = std::fs::remove_dir_all(&base);
}

// With the switch off, nothing listens and no connection file is published.
#[test]
fn with_the_switch_off_nothing_listens() {
    let base = folders("off");
    let (mut app, _) = app_with_agents(&base, AgentSwitch::fixed(true, false));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    assert!(app.channel.is_none());
    assert_eq!(app.agents.as_ref().and_then(|a| a.status().port), None);
    assert!(!base.join("settings").join(CONNECTION_FILE).exists());
    let _ = std::fs::remove_dir_all(&base);
}

// Without the suite's `AI-MCP` flag the launcher's switch means nothing, and VectorCraft's own
// consent lets agents in: “Let AI agents use this window” starts the link (on any free port for Control Port 0) and
// publishes it for plain `vectorcraft-cli mcp`; Allow Agent Control off stops it again.
#[test]
fn without_the_flag_connect_agents_lets_agents_into_the_window() {
    let base = folders("no-flag");
    let (mut app, saved) = app_with_agents(&base, AgentSwitch::fixed(false, true));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    assert_eq!(app.agents.as_ref().and_then(|a| a.status().port), None, "the launcher's switch needs the flag");
    let r = app.run("prefs.agents", json!({"connectAgents": true})).unwrap();
    assert_eq!(r["settings"]["connectAgents"], true);
    assert_eq!(saved.lock().unwrap().len(), 1);
    super::sync(&mut app, &ctx);
    let port = app.agents.as_ref().and_then(|a| a.status().port).expect("Let AI agents use this window starts the link");
    assert!(app.channel.is_some());
    let connection = read_connection(&base.join("settings")).unwrap().expect("the connection file is published");
    assert_eq!(connection.port, port);
    assert!(app.run("prefs.agents", json!({"connectAgents": "yes"})).is_err());
    app.run("prefs.agents", json!({"allowAgentControl": false})).unwrap();
    super::sync(&mut app, &ctx);
    assert!(app.channel.is_none());
    assert_eq!(app.agents.as_ref().and_then(|a| a.status().port), None);
    let _ = std::fs::remove_dir_all(&base);
}

// AI Integrations run with no settings, as the Command Palette and a toolbar button run it, opens
// Preferences on its page; with settings it sets them and opens nothing.
#[test]
fn ai_integrations_without_settings_opens_its_preferences_page() {
    let base = folders("page");
    let (mut app, saved) = app_with_agents(&base, AgentSwitch::fixed(false, true));
    crate::menus::invoke(&mut app, "prefs.agents", json!({"allowAgentControl": false}));
    assert_eq!(saved.lock().unwrap().len(), 1, "{}", app.ui.status);
    assert_eq!(crate::prefs_dialog::page(&app), None);
    for params in [json!([]), json!(false), json!(7), json!("settings")] {
        let error = super::command(&mut app, &params).unwrap_err();
        crate::menus::invoke(&mut app, "prefs.agents", params);
        assert_eq!(app.ui.status, error);
        assert_eq!(crate::prefs_dialog::page(&app), None);
    }
    crate::menus::invoke(&mut app, "prefs.agents", json!({}));
    assert_eq!(crate::prefs_dialog::page(&app), Some(super::PAGE_TITLE));
    assert_eq!(saved.lock().unwrap().len(), 1, "opening the page saves nothing");
    crate::prefs_dialog::set_field(&mut app, "__category", json!("General")).unwrap();
    crate::prefs_dialog::set_field(&mut app, "alignPushTogether", json!(true)).unwrap();
    crate::menus::invoke(&mut app, "prefs.agents", Value::Null);
    assert_eq!(crate::prefs_dialog::page(&app), Some(super::PAGE_TITLE));
    let fields = crate::prefs_dialog::fields(&app).expect("Preferences is open");
    assert_eq!(fields.get("alignPushTogether"), Some(&json!(true)), "an open window keeps its edits");
    let _ = std::fs::remove_dir_all(&base);
}

// Turning agents off in another window on the same settings folder stops this window's link on its
// next pass, before it serves another request.
#[test]
fn a_revoke_saved_by_another_window_stops_the_link() {
    let base = folders("revoked-elsewhere");
    let (mut app, _) = app_with_agents(&base, AgentSwitch::fixed(false, true));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    app.run("prefs.agents", json!({"connectAgents": true})).unwrap();
    super::sync(&mut app, &ctx);
    assert!(app.agents.as_ref().and_then(|a| a.status().port).is_some(), "the link starts");
    let Some(agents) = app.agents.as_mut() else { panic!("the app has its agents link") };
    let saved_elsewhere = std::cell::Cell::new(Some((agents.settings().clone(), false)));
    agents.reload = Some(Box::new(move || saved_elsewhere.take()));
    super::sync(&mut app, &ctx);
    assert!(app.channel.is_none());
    assert_eq!(app.agents.as_ref().and_then(|a| a.status().port), None, "the revoke stops the link");
    let now = app.run("prefs.agents", json!({})).unwrap();
    assert_eq!(now["settings"]["connectAgents"], false);
    let _ = std::fs::remove_dir_all(&base);
}

// An agent can't grant or keep its own access: a request over the agent link that sets “Let AI
// agents use this window”, Allow Agent Control or Control Port is refused, and nothing is saved or changed.
#[test]
fn an_agent_cannot_set_its_own_consent() {
    let base = folders("own-consent");
    let (mut app, saved) = app_with_agents(&base, AgentSwitch::fixed(true, true));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    let connection = read_connection(&base.join("settings")).unwrap().expect("the connection file is published");
    let token = std::fs::read_to_string(&connection.token_file).unwrap();
    let mut client = Some(ControlClient::connect(([127, 0, 0, 1], connection.port).into(), token.trim()).unwrap());
    for params in [json!({"connectAgents": true}), json!({"allowAgentControl": true}), json!({"controlPort": 7979})] {
        let r = agent_request(&mut app, &mut client, "engine.execute", json!({"command": "prefs.agents", "params": params}));
        let refused = match &r {
            Err(e) => e.contains("can't change the agent settings"),
            Ok(v) => v["ok"] == false && v["error"].as_str().is_some_and(|e| e.contains("can't change the agent settings")),
        };
        assert!(refused, "{params}: {r:?}");
    }
    assert!(saved.lock().unwrap().is_empty(), "nothing was saved");
    let now = app.run("prefs.agents", json!({})).unwrap();
    assert_eq!((&now["settings"]["connectAgents"], &now["settings"]["controlPort"]), (&json!(false), &json!(0)));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn agent_folders_reaches_the_window_with_unusable_saved_roots() {
    let base = folders("agent-folders-window");
    let (mut app, _) = app_with_agents(&base, AgentSwitch::fixed(true, true));
    app.run("prefs.agents", json!({"readRoot": s(base.join("in/a.svg"))})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    let connection = read_connection(&base.join("settings")).unwrap().expect("the connection file is published");
    let token = std::fs::read_to_string(&connection.token_file).unwrap();
    let mut client = Some(ControlClient::connect(([127, 0, 0, 1], connection.port).into(), token.trim()).unwrap());

    for params in [json!({}), Value::Null] {
        let answer = agent_request(&mut app, &mut client, "agent.folders", params).unwrap();
        assert_eq!(answer.get("read_folder"), Some(&Value::Null), "{answer}");
        assert_eq!(answer.get("write_folder"), Some(&Value::Null), "{answer}");
        assert_ne!(answer.get("unrestricted"), Some(&Value::Bool(true)), "{answer}");
    }
    let unexpected = agent_request(&mut app, &mut client, "agent.folders", json!({"unexpected": true}));
    assert!(unexpected.as_ref().is_err_and(|e| e.contains("takes no parameters")), "{unexpected:?}");
    let _ = std::fs::remove_dir_all(&base);
}

// `prefs.agents` saves the person's settings, refuses unknown keys, and refuses every change from a
// confined request: agents can't widen their own folders.
#[test]
fn prefs_agents_saves_and_agents_cannot_change_it() {
    let base = folders("prefs");
    let (mut app, saved) = app_with_agents(&base, AgentSwitch::fixed(true, false));
    let r = app.run("prefs.agents", json!({"whenAppClosed": "headless"})).unwrap();
    assert_eq!(r["settings"]["whenAppClosed"], "headless");
    assert_eq!(saved.lock().unwrap().len(), 1);
    assert!(app.run("prefs.agents", json!({"port": 7})).is_err());
    assert!(app.run("prefs.agents", json!({"controlPort": 70000})).is_err());
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap().unwrap();
    let widened = file_access::confine(Some(&roots), || app.run("prefs.agents", json!({"readRoot": s(base.clone())})));
    assert!(widened.is_err_and(|e| e.contains("can't change the agent settings")));
    assert_eq!(saved.lock().unwrap().len(), 1, "nothing more was saved");
    // Reading them is fine.
    assert!(file_access::confine(Some(&roots), || app.run("prefs.agents", json!({}))).is_ok());
    let _ = std::fs::remove_dir_all(&base);
}

// `agent.folders` answers with the roots the request runs inside: roots that grant nothing (a saved
// folder the window can't use) list no folder.
#[test]
fn agent_folders_reports_the_roots_a_request_runs_inside() {
    let base = folders("agent-folders");
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap().unwrap();
    let answer = super::folders(Some(&roots));
    assert!(answer["read_folder"].as_str().is_some_and(|f| f.ends_with("in")), "{answer}");
    assert!(answer["write_folder"].as_str().is_some_and(|f| f.ends_with("out")), "{answer}");
    assert!(answer.get("read_folders").is_none(), "{answer}");
    let two = AutomationRoots::new(&[&base.join("in"), &base.join("outside")], &[&base.join("out")]).unwrap().unwrap();
    let answer = super::folders(Some(&two));
    assert_eq!(answer["read_folders"].as_array().map(Vec::len), Some(2), "{answer}");
    assert!(answer.get("write_folders").is_none(), "{answer}");
    let none = super::folders(Some(&AutomationRoots::none()));
    assert_eq!((&none["read_folder"], &none["write_folder"]), (&Value::Null, &Value::Null), "{none}");
    assert_eq!(super::folders(None)["unrestricted"], true);
    let _ = std::fs::remove_dir_all(&base);
}

// A control client started without automation roots runs unconfined, and it still can't change the
// agent settings: only the person sets them.
#[test]
fn prefs_agents_refuses_changes_from_an_unconfined_control_client() {
    let base = folders("prefs-unconfined");
    let (app, saved) = app_with_agents(&base, AgentSwitch::fixed(true, false));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = app.with_control(rx);
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let mut request = |params: Value| {
        let (req, reply) = craft::automation::ControlRequest::new("engine.execute", json!({"command": "prefs.agents", "params": params}));
        tx.send(req).unwrap();
        app.run_control(&ctx);
        reply.try_recv().unwrap()
    };
    let widened = request(json!({"readRoot": s(base.clone())}));
    assert_eq!(widened["ok"], false, "{widened}");
    assert!(widened["error"].as_str().is_some_and(|e| e.contains("can't change the agent settings")), "{widened}");
    assert!(saved.lock().unwrap().is_empty(), "nothing was saved");
    let read = request(json!({}));
    assert_ne!(read["ok"], false, "{read}");
    let _ = std::fs::remove_dir_all(&base);
}
