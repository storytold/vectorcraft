//! Agents in the open window: the link follows the launcher's switch, agent requests stay inside
//! the agent folders, and agents can't change the agent settings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use craft::automation::ControlRequest;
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

// Once agents can use the window, the color profiles installed in the operating system are no longer listed.
#[test]
fn a_window_that_agents_use_lists_no_installed_profiles() {
    use vectorcraft_color::cms::installed;
    if !crate::testing::in_own_process("agents::tests::a_window_that_agents_use_lists_no_installed_profiles") {
        return;
    }
    let base = folders("profiles");
    std::fs::write(base.join("in/press.icc"), crate::testing::named_cmyk_profile("Agent Press")).unwrap();
    installed::use_folders(vec![base.join("in")]);
    for (allowed, listed) in [(false, 1), (true, 0)] {
        let (mut app, _) = app_with_agents(&base, AgentSwitch::fixed(true, allowed));
        let ctx = app.ui_ctx.clone().unwrap_or_default();
        super::sync(&mut app, &ctx);
        assert_eq!(app.agents.as_ref().is_some_and(|a| a.status().port.is_some()), allowed);
        assert_eq!((installed::folders().len(), installed::list().len()), (listed, listed), "allowed: {allowed}");
    }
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

/// `method` with `params` as a session started without folders sends it.
fn any_file(app: &mut VectorcraftApp, client: &mut Option<ControlClient>, method: &str, params: Value) -> Result<Value, String> {
    agent_request(app, client, file_access::ANY_FILE_METHOD, json!({"method": method, "params": params}))
}

/// [`app_with_agents`] whose window serves agents, with a client signed in to it.
fn serving(base: &Path) -> (VectorcraftApp, Option<ControlClient>) {
    let (mut app, _) = app_with_agents(base, AgentSwitch::fixed(true, true));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    let connection = read_connection(&base.join("settings")).unwrap().expect("the connection file is published");
    let token = std::fs::read_to_string(&connection.token_file).unwrap();
    let client = ControlClient::connect(([127, 0, 0, 1], connection.port).into(), token.trim()).unwrap();
    (app, Some(client))
}

/// Runs the command `id` as an agent's request.
fn run_as_agent(app: &mut VectorcraftApp, client: &mut Option<ControlClient>, id: &str, params: Value) {
    agent_request(app, client, "engine.execute", json!({"command": id, "params": params})).unwrap();
}

/// One frame of the whole app.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

/// Advances the running script until `done`.
fn run_until(app: &mut VectorcraftApp, done: impl Fn(&Session) -> bool) {
    for _ in 0..1000 {
        if done(&app.session) {
            return;
        }
        crate::script_runs::poll(app);
    }
    panic!("the script did not get there");
}

/// A script that runs until it is stopped.
const ENDLESS: &str = "while (true) $.sleep(1000);";

// Turning Allow Agent Control off stops the scripts that an agent started: with a command, with the Startup Scripts folder
// or with a click on a palette. A script that the person started goes on, and so does an agent's after a change of
// another setting.
#[test]
fn turning_agent_control_off_stops_the_scripts_that_an_agent_started() {
    type Start = fn(&mut VectorcraftApp, &mut Option<ControlClient>, &Path);
    let by_command: Start = |app, client, _| run_as_agent(app, client, "script.run", json!({"source": ENDLESS}));
    let by_person: Start = |app, _, _| drop(app.run("script.run", json!({"source": ENDLESS})).unwrap());
    let startup_scripts: Start = |app, client, base| {
        let scripts = base.join("in/Startup Scripts");
        std::fs::create_dir(&scripts).unwrap();
        for name in ["a.jsx", "b.jsx"] {
            std::fs::write(scripts.join(name), ENDLESS).unwrap();
        }
        app.session.attach_startup_scripts_dir(scripts);
        app.session.prefs.run_startup_scripts = true;
        run_as_agent(app, client, "script.startup.run", json!({"reason": "menu"}));
    };
    let palette_click: Start = |app, client, _| {
        let source = format!(
            "#targetengine tools\nvar p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go'); \
             go.onClick = function () {{ {ENDLESS} }}; p.show();"
        );
        app.run("script.run", json!({"source": source})).unwrap();
        run_until(app, |s| !s.script_running());
        let palette = app.session.script_palettes()[0].id;
        run_as_agent(app, client, "script.palette.event", json!({"palette": palette, "event": "click", "control": "Go"}));
        run_until(app, Session::script_running);
    };
    let off = json!({"allowAgentControl": false});
    let other = json!({"whenAppClosed": "error"});
    let cases = [
        ("an agent's command", by_command, &off, false),
        ("the startup scripts an agent runs", startup_scripts, &off, false),
        ("an agent's click on a palette", palette_click, &off, false),
        ("the person's script", by_person, &off, true),
        ("an agent's command and another setting", by_command, &other, true),
    ];
    for (what, start, change, goes_on) in cases {
        let base = folders("script-stops");
        let (mut app, mut client) = serving(&base);
        start(&mut app, &mut client, &base);
        assert!(app.session.script_running(), "{what}");
        app.run("prefs.agents", change.clone()).unwrap();
        for _ in 0..5 {
            frame(&mut app);
        }
        assert_eq!(app.session.script_running(), goes_on, "{what}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

// Turning Allow Agent Control off between two startup scripts that an agent runs stops the next one before it edits the
// document.
#[test]
fn turning_agent_control_off_between_startup_scripts_stops_the_next_run() {
    let base = folders("between-startup-scripts");
    let (mut app, mut client) = serving(&base);
    let scripts = base.join("in/Startup Scripts");
    std::fs::create_dir(&scripts).unwrap();
    std::fs::write(scripts.join("a.jsx"), "1;").unwrap();
    std::fs::write(scripts.join("b.jsx"), "vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5});").unwrap();
    app.session.attach_startup_scripts_dir(scripts);
    app.session.prefs.run_startup_scripts = true;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let objects = |app: &VectorcraftApp| app.session.active().unwrap().doc.node_count();
    let before = objects(&app);

    run_as_agent(&mut app, &mut client, "script.startup.run", json!({"reason": "menu"}));
    run_until(&mut app, |s| s.script_report().is_some() && s.script_name().is_none());
    assert!(app.session.script_running(), "the next startup script is still queued");
    app.run("prefs.agents", json!({"allowAgentControl": false})).unwrap();
    crate::script_runs::poll(&mut app);
    assert!(app.session.script_interrupt().is_set(), "the queued run gets the stop before its first slice");
    frame(&mut app);
    run_until(&mut app, |s| !s.script_running());
    assert_eq!(objects(&app), before);
    let _ = std::fs::remove_dir_all(&base);
}

// The settings are read again before each slice of an agent's script. The slice that would end the script undoes it once
// another window has saved that agents may no longer control the window.
#[test]
fn a_script_about_to_end_is_undone_once_agents_may_no_longer_control_the_window() {
    let base = folders("script-ends");
    let (mut app, mut client) = serving(&base);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let objects = |app: &VectorcraftApp| app.session.active().unwrap().doc.node_count();
    let before = objects(&app);
    let source = "vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5}); alert('drawn');";
    run_as_agent(&mut app, &mut client, "script.run", json!({"source": source}));
    run_until(&mut app, |s| s.script_dialog().is_some());
    assert!(app.session.script_answer(vectorcraft_engine::script::DialogAnswer::Ok));
    let Some(agents) = app.agents.as_mut() else { panic!("the app has its agents link") };
    let mut settings = agents.settings().clone();
    settings.allow_agent_control = false;
    let saved_elsewhere = std::cell::Cell::new(Some((settings, true)));
    agents.reload = Some(Box::new(move || saved_elsewhere.take()));
    frame(&mut app);
    assert!(!app.session.script_running());
    assert_eq!(objects(&app), before, "what the script drew is undone");
    let _ = std::fs::remove_dir_all(&base);
}

// A window started with `--control` serves requests whatever Allow Agent Control is set to, so turning it off leaves the
// script that a request started there running.
#[test]
fn a_script_goes_on_in_a_window_started_with_control() {
    let base = folders("script-control");
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let save: super::SaveFn = Box::new(|_, _| Ok(()));
    let agents = Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, true), AgentSettings::default(), save);
    let app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx).with_automation_roots(roots);
    let mut app = crate::testing::windowed(app.with_agents(agents.launched_with_control(Some(1))));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let params = json!({"command": "script.run", "params": {"source": ENDLESS}});
    let (req, reply) = craft::automation::ControlRequest::new("engine.execute", params);
    tx.send(req).unwrap();
    app.run_control(&ctx);
    assert_eq!(reply.try_recv().unwrap()["ok"], true);
    assert!(app.session.script_started_confined());
    app.run("prefs.agents", json!({"allowAgentControl": false})).unwrap();
    for _ in 0..5 {
        frame(&mut app);
    }
    assert!(app.session.script_running());
    let _ = std::fs::remove_dir_all(&base);
}

fn refused(answer: &Result<Value, String>, why: &str) -> bool {
    answer.as_ref().is_err_and(|e| e.contains(why))
}

fn app_with_control_queue(base: &Path) -> (VectorcraftApp, egui::Context, Sender<ControlRequest>) {
    let (mut app, _) = app_with_agents(base, AgentSwitch::fixed(true, false));
    let ctx = app.ui_ctx.clone().unwrap();
    super::sync(&mut app, &ctx);
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    (app.with_control(rx).with_automation_roots(roots), ctx, tx)
}

// While “Let agents use files outside their folders” is on, a session without folders opens and saves any file and one
// with folders stays in the agent folders. Turning it off ends the wider access at once; a batch still ends.
#[test]
fn the_setting_lets_only_sessions_without_folders_use_any_file() {
    let base = folders("any-file");
    let (mut app, mut client) = serving(&base);
    let outside = json!({"path": s(base.join("outside/b.svg"))});
    let off = any_file(&mut app, &mut client, "app.open", outside.clone());
    assert!(refused(&off, file_access::ANY_FILE_OFF), "{off:?}");

    super::set_files_outside_folders(&mut app, true).unwrap();
    assert!(any_file(&mut app, &mut client, "app.open", outside.clone()).is_ok());
    let saved = base.join("outside/a.svg");
    let export = any_file(&mut app, &mut client, "app.export", json!({"path": s(saved.clone()), "format": "svg"}));
    assert!(export.is_ok() && saved.exists(), "{export:?}");
    assert_eq!(any_file(&mut app, &mut client, "agent.folders", json!({})).unwrap()["unrestricted"], true);

    let within = agent_request(&mut app, &mut client, "app.open", outside.clone());
    assert!(refused(&within, "outside the read root"), "{within:?}");
    assert!(agent_request(&mut app, &mut client, "agent.folders", json!({})).unwrap()["read_folder"].is_string());

    super::set_files_outside_folders(&mut app, false).unwrap();
    let off = any_file(&mut app, &mut client, "app.open", outside);
    assert!(refused(&off, file_access::ANY_FILE_OFF), "{off:?}");
    let end = any_file(&mut app, &mut client, "engine.execute", json!({"command": "edit.undoGroup.end", "params": {}}));
    assert!(!refused(&end, file_access::ANY_FILE_OFF), "{end:?}");
    let _ = std::fs::remove_dir_all(&base);
}

// Work that a session without folders started loses its access when the setting is turned off, not only its next request.
#[test]
fn turning_the_setting_off_ends_the_access_of_running_work() {
    let base = folders("any-file-running");
    let (mut app, mut client) = serving(&base);
    super::set_files_outside_folders(&mut app, true).unwrap();
    any_file(&mut app, &mut client, "agent.folders", json!({})).unwrap();
    let folders = app.agent_folders().unwrap();
    assert!(!folders.grants_any_file() && folders.folders(file_access::Access::Read).next().is_some(), "an Apple event keeps the folders");
    let running = file_access::confine(app.automation_roots.as_ref(), file_access::ScopeHandle::capture);
    let file = s(base.join("outside/b.svg"));
    assert_eq!(running.clone().run(|| file_access::check_read(&file)), Ok(()));
    super::set_files_outside_folders(&mut app, false).unwrap();
    assert_eq!(running.run(|| file_access::check_read(&file)), Err(file_access::ANY_FILE_TURNED_OFF.into()));
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    super::sync(&mut app, &ctx);
    assert!(app.automation_roots.as_ref().is_some_and(|roots| roots.check(&s(base.join("in/a.svg")), file_access::Access::Read).is_ok()));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn turning_the_setting_off_keeps_files_blocked_until_preferences_close() {
    let base = folders("any-file-open-prefs");
    let (mut app, ctx, tx) = app_with_control_queue(&base);
    super::set_files_outside_folders(&mut app, true).unwrap();
    let (request, reply) = ControlRequest::new(file_access::ANY_FILE_METHOD, json!({"method": "agent.folders", "params": {}}));
    tx.send(request).unwrap();
    app.run_control(&ctx);
    assert_eq!(reply.try_recv().unwrap()["result"]["unrestricted"], true);
    crate::prefs_dialog::open(&mut app, None);
    assert!(app.prefs.is_some());

    super::set_files_outside_folders(&mut app, false).unwrap();
    super::sync(&mut app, &ctx);
    let (request, reply) = ControlRequest::new(
        file_access::ANY_FILE_METHOD,
        json!({"method": "engine.execute", "params": {"command": "edit.undoGroup.end", "params": {}}}),
    );
    tx.send(request).unwrap();
    app.run_control(&ctx);
    let end = reply.try_recv().unwrap();
    assert_ne!(end["error"], file_access::ANY_FILE_OFF, "{end}");
    let path = s(base.join("in/a.svg"));
    assert_eq!(app.automation_roots.as_ref().unwrap().check(&path, file_access::Access::Read), Err(file_access::ANY_FILE_TURNED_OFF.into()));

    crate::prefs_dialog::cancel(&mut app);
    super::sync(&mut app, &ctx);
    assert_eq!(app.automation_roots.as_ref().unwrap().check(&path, file_access::Access::Read), Ok(()));
    let _ = std::fs::remove_dir_all(&base);
}

// A folder that a session without folders left in Preferences stays refused after the setting was turned off, also when a
// request with folders or an Apple event comes in between: that one runs without waiting, in the agent folders. The
// refusal ends when Preferences closes, and not when the person lets agents in again before that.
#[test]
fn another_request_gives_an_open_dialog_no_access_back() {
    use crate::testing::synthetic::key_frame;

    for between in ["a request", "an Apple event", "agents let in again"] {
        let base = folders("any-file-left-open");
        let (mut app, ctx, tx) = app_with_control_queue(&base);
        super::set_files_outside_folders(&mut app, true).unwrap();
        key_frame(&mut app, &ctx, vec![]);
        crate::prefs_dialog::open(&mut app, Some("File Handling"));
        let before = app.session.prefs.to_json()["templatesFolder"].clone();
        // The answer to a request, which comes within a few frames while Preferences stays open.
        let ask = |app: &mut VectorcraftApp, method: &str, params: Value| {
            let (request, reply) = ControlRequest::new(method, params);
            tx.send(request).unwrap();
            let answer = (0..8).find_map(|_| {
                key_frame(app, &ctx, vec![]);
                reply.try_recv().ok()
            });
            answer.unwrap_or_else(|| panic!("{between}: {method} was not answered"))
        };
        let folder = json!({"dialog": "preferences", "field": "templatesFolder", "value": s(base.join("out"))});
        let set = ask(&mut app, file_access::ANY_FILE_METHOD, json!({"method": "ui.dialog.set", "params": folder}));
        assert_eq!(set["ok"], true, "{between}: {set}");
        key_frame(&mut app, &ctx, vec![]);
        super::set_files_outside_folders(&mut app, false).unwrap();

        let path = s(base.join("in/a.svg"));
        let read = |roots: Option<Arc<AutomationRoots>>| roots.unwrap().check(&path, file_access::Access::Read);
        match between {
            "a request" => {
                let opened = ask(&mut app, "app.open", json!({"path": path}));
                assert_eq!(opened["ok"], true, "{opened}");
            }
            "an Apple event" => app.use_agent_folders(),
            _ => {
                let own = app.agent_folders();
                app.set_agent_folders(None);
                app.set_agent_folders(own);
            }
        }
        let off = || Err(file_access::ANY_FILE_TURNED_OFF.to_string());
        assert_eq!(read(app.agent_folders()), Ok(()), "{between}");
        assert_eq!(read(app.dialog_roots()), off(), "{between}");
        let applied = crate::prefs_dialog::apply(&mut app);
        assert!(applied.as_ref().is_err_and(|e| e.contains(file_access::ANY_FILE_TURNED_OFF)), "{between}: {applied:?}");
        assert_eq!(app.session.prefs.to_json()["templatesFolder"], before, "{between}");

        crate::prefs_dialog::cancel(&mut app);
        app.run_control(&ctx);
        assert_eq!(read(app.dialog_roots()), Ok(()), "{between}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

// The access ends as soon as another window has saved the setting as off, before this window's next pass reads it, and
// when turning it off here couldn't be saved. The setting then still shows as on, so it can be turned off again.
#[test]
fn the_access_ends_with_the_saved_setting_and_when_off_is_not_saved() {
    let (saved, fails) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
    let (file, failing) = (Arc::clone(&saved), Arc::clone(&fails));
    let read = Arc::clone(&saved);
    let save: super::SaveOutsideFn = Box::new(move |on| {
        if failing.load(Ordering::SeqCst) {
            return Err("the disk is full".into());
        }
        file.store(on, Ordering::SeqCst);
        Ok(on)
    });
    let agents = Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, true), AgentSettings::default(), Box::new(|_, _| Ok(())))
        .with_files_outside_folders(true, save, Box::new(|| None), move || read.load(Ordering::SeqCst));
    let any = agents.any_file();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_agents(agents);
    assert!(any.grants_any_file());
    saved.store(false, Ordering::SeqCst);
    assert!(!any.grants_any_file(), "another window turned it off");

    super::set_files_outside_folders(&mut app, true).unwrap();
    assert!(any.grants_any_file());
    fails.store(true, Ordering::SeqCst);
    let off = super::set_files_outside_folders(&mut app, false);
    assert_eq!(off, Err(format!("the disk is full. {}", super::STILL_ON_ELSEWHERE)));
    assert!(!any.grants_any_file() && app.files_outside_folders());
    fails.store(false, Ordering::SeqCst);
    super::set_files_outside_folders(&mut app, false).unwrap();
    assert!(!any.grants_any_file() && !app.files_outside_folders());
}

// No request changes the setting, also while it is on, and an agent without folders changes no agent setting.
#[test]
fn no_request_turns_the_setting_on() {
    let base = folders("any-file-set");
    let (mut app, mut client) = serving(&base);
    let on = json!({"command": "prefs.agents", "params": {"filesOutsideFolders": true}});
    let asked = agent_request(&mut app, &mut client, "engine.execute", on);
    assert!(refused(&asked, super::ONLY_A_PERSON), "{asked:?}");
    assert_eq!(app.run("prefs.agents", json!({"filesOutsideFolders": true})), Err(super::ONLY_A_PERSON.into()), "a script or a plug-in");
    assert!(!app.files_outside_folders());
    super::set_files_outside_folders(&mut app, true).unwrap();
    assert_eq!(app.run("prefs.agents", json!({})).unwrap()["filesOutsideFolders"], true);
    let widened = any_file(&mut app, &mut client, "engine.execute", json!({"command": "prefs.agents", "params": {"readRoot": s(base.clone())}}));
    assert!(refused(&widened, "can't change the agent settings"), "{widened:?}");
    let _ = std::fs::remove_dir_all(&base);
}

// What an agent with folders left in an open dialog is not used with any file: the session without folders waits for
// the person to close it.
#[test]
fn a_dialog_from_an_agent_with_folders_keeps_any_file_out() {
    let base = folders("any-file-dialog");
    let (mut app, mut client) = serving(&base);
    super::set_files_outside_folders(&mut app, true).unwrap();
    crate::prefs_dialog::open(&mut app, None);
    agent_request(&mut app, &mut client, "agent.folders", json!({})).unwrap();
    let held = any_file(&mut app, &mut client, "agent.folders", json!({}));
    assert!(refused(&held, crate::control::ANY_FILE_HELD), "{held:?}");
    crate::prefs_dialog::cancel(&mut app);
    assert!(any_file(&mut app, &mut client, "agent.folders", json!({})).is_ok());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn folder_access_used_before_preferences_open_keeps_any_file_out() {
    let base = folders("folder-access-open-prefs");
    let (mut app, ctx, tx) = app_with_control_queue(&base);
    super::set_files_outside_folders(&mut app, true).unwrap();
    app.run_control(&ctx);
    app.use_agent_folders();
    crate::prefs_dialog::open(&mut app, None);
    assert!(app.prefs.is_some());

    let (request, reply) = ControlRequest::new(file_access::ANY_FILE_METHOD, json!({"method": "agent.folders", "params": {}}));
    tx.send(request).unwrap();
    app.run_control(&ctx);
    assert_eq!(reply.try_recv().unwrap()["error"], crate::control::ANY_FILE_HELD);
    let _ = std::fs::remove_dir_all(&base);
}

// A request that isn't wrapped as `{method, params?}` runs nothing.
#[test]
fn a_wrong_any_file_request_stays_wrapped() {
    for (params, taken) in [
        (json!({"method": "agent.folders", "params": {}}), true),
        (json!({"method": "agent.folders"}), true),
        (json!({"method": "agent.folders", "params": "all"}), false),
        (json!({"method": "agent.folders", "other": 1}), false),
        (json!({"method": file_access::ANY_FILE_METHOD, "params": {}}), false),
        (json!({"params": {}}), false),
        (json!([]), false),
    ] {
        let (mut request, _reply) = ControlRequest::new(file_access::ANY_FILE_METHOD, params.clone());
        assert_eq!(crate::control::take_any_file(&mut request), taken, "{params}");
        let (method, inner) = if taken { ("agent.folders", json!({})) } else { (file_access::ANY_FILE_METHOD, params) };
        assert_eq!((request.method.as_str(), &request.params), (method, &inner));
    }
}

#[test]
fn switching_file_access_waits_for_queued_input() {
    use crate::testing::synthetic::key_frame;

    let base = folders("access-switch-queued-input");
    let (mut app, ctx, tx) = app_with_control_queue(&base);
    super::set_files_outside_folders(&mut app, true).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    let path = s(base.join("outside/b.svg"));
    let (key, key_reply) = ControlRequest::new("ui.key", json!({"key": "c"}));
    let (request, reply) = ControlRequest::new(file_access::ANY_FILE_METHOD, json!({"method": "agent.folders", "params": {}}));
    tx.send(key).unwrap();
    tx.send(request).unwrap();
    app.run_control(&ctx);

    assert_eq!(app.deferred_control.as_ref().map(|req| req.method.as_str()), Some("agent.folders"));
    assert!(matches!(key_reply.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(reply.try_recv(), Err(TryRecvError::Empty)));
    assert!(app.automation_roots.as_ref().unwrap().check(&path, file_access::Access::Read).is_err());

    let answer = (0..8).find_map(|_| {
        key_frame(&mut app, &ctx, vec![]);
        reply.try_recv().ok()
    });
    assert_eq!(key_reply.try_recv().unwrap()["ok"], true);
    assert_eq!(answer.expect("the second request ran")["result"]["unrestricted"], true);
    assert_eq!(app.automation_roots.as_ref().unwrap().check(&path, file_access::Access::Read), Ok(()));
    let _ = std::fs::remove_dir_all(&base);
}

// An app started with `--control` keeps the folders it was started with for a session without folders too, and serves it
// only while the setting is on. One started without folders has any file while the setting is on, for every request, and
// none once it is off.
#[test]
fn an_app_started_with_control_keeps_its_own_folders() {
    let base = folders("any-file-control");
    let own = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap();
    for (own, opens) in [(None, true), (own, false)] {
        let (tx, rx) = std::sync::mpsc::channel();
        let save: super::SaveFn = Box::new(|_, _| Ok(()));
        let agents = Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, true), AgentSettings::default(), save);
        let app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
        let app = app.with_agents(agents.launched_with_control(Some(1)));
        let roots = own.unwrap_or_else(|| app.any_file_roots());
        let mut app = crate::testing::windowed(app.with_automation_roots(Some(roots)));
        let ctx = app.ui_ctx.clone().unwrap_or_default();
        let plain = |app: &mut VectorcraftApp| {
            let (req, reply) = craft::automation::ControlRequest::new("agent.folders", json!({}));
            tx.send(req).unwrap();
            app.run_control(&ctx);
            reply.try_recv().unwrap()["result"].take()
        };
        let request = |app: &mut VectorcraftApp| {
            let params = json!({"method": "agent.folders", "params": {}});
            let (req, reply) = craft::automation::ControlRequest::new(file_access::ANY_FILE_METHOD, params);
            tx.send(req).unwrap();
            app.run_control(&ctx);
            reply.try_recv().unwrap()
        };
        assert_eq!(request(&mut app)["error"], file_access::ANY_FILE_OFF);
        super::set_files_outside_folders(&mut app, true).unwrap();
        let answer = request(&mut app);
        assert_eq!(answer["result"]["unrestricted"] == true, opens, "{answer}");
        assert_eq!(answer["result"]["read_folder"].is_null(), opens, "{answer}");
        assert_eq!(plain(&mut app)["unrestricted"] == true, opens);
        assert_eq!(request(&mut app)["ok"], true);
        // Work it started ends with the setting, and another request has the folders of the launch options again.
        let running = file_access::confine(app.automation_roots.as_ref(), file_access::ScopeHandle::capture);
        super::set_files_outside_folders(&mut app, false).unwrap();
        let refused = Err(file_access::ANY_FILE_TURNED_OFF.into());
        assert_eq!(running.run(|| file_access::check_read(&s(base.join("in/a.svg")))), refused);
        let after = plain(&mut app);
        assert_ne!(after["unrestricted"], true, "{after}");
        assert_eq!(after["read_folder"].is_null(), opens, "{after}");
    }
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
