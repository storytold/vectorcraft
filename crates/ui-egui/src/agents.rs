//! Agents in the open window: while the person lets agents use VectorCraft, the window serves its
//! control channel to agents on loopback. Without the suite's `AI-MCP` flag that is VectorCraft's
//! own consent, “Let AI agents use this window” in Preferences › AI Integrations ([`CONNECT_AGENTS`]); with the flag,
//! the ArtCraft Launcher's *Settings › AI agents* switch naming VectorCraft. Allow Agent Control off
//! refuses agents either way.
//!
//! The switch, the control server, its token and the connection file `vectorcraft-cli mcp` finds
//! the window by are the framework's (`craft::automation::agents::AgentSwitch` and `AgentLink`).
//! VectorCraft supplies its agent settings (saved by `prefs.agents`), answers the requests with its
//! own control methods ([`crate::control`]) and confines every file they open or save to the agent
//! folders: those set in Preferences › AI Integrations, or `Documents/ArtCraft/Agents/VectorCraft`
//! for an empty one. Without a folder of a kind, that kind of access is refused.
//!
//! While the person has “Let agents use files outside their folders” on, a session started without
//! folders may use any file. It sends each request in [`crate::control::ANY_FILE_METHOD`]; every
//! other request keeps to the agent folders. Only the page turns the setting on
//! ([`set_files_outside_folders`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craft::automation::ControlChannel;
use craft::automation::agents::{AgentLink, AgentLinkStatus, AgentSettings, AgentSwitch, LinkProblem};
use craft::control::agents::{AgentFolders, folders_answer};
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::{self, Access, AutomationRoots};
use vectorcraft_engine::shell::flatpak_path;

use crate::VectorcraftApp;

mod setup;

pub use setup::{AgentSetup, SetupProblem};

/// The id the ArtCraft Launcher's app list names VectorCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "vectorcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/VectorCraft`).
pub const APP_NAME: &str = "VectorCraft";
/// The Preferences page of the agent settings, and the key they sit under in its draft.
pub const PAGE: &str = "integrations";
/// The page's title in Preferences, as PhotoCraft names it.
pub const PAGE_TITLE: &str = "AI Integrations";

/// The key of “Let AI agents use this window” in the saved agent settings and in `prefs.agents`: without the suite's
/// `AI-MCP` flag, agents may use the open window (off by default). With the flag the launcher's
/// switch decides instead. `vectorcraft-cli mcp` reads the same key, so both agree.
pub const CONNECT_AGENTS: &str = "connectAgents";

/// Saves the agent settings and “Let AI agents use this window” ([`CONNECT_AGENTS`]) where `vectorcraft-cli mcp`
/// reads them; `Err` says why it couldn't.
pub type SaveFn = Box<dyn Fn(&AgentSettings, bool) -> Result<(), String>>;

/// Reads the saved agent settings and “Let AI agents use this window” again when they changed
/// since the last read (another VectorCraft window on the same settings folder may have saved
/// them); `None` when nothing changed.
pub type ReloadFn = Box<dyn Fn() -> Option<(AgentSettings, bool)>>;

/// Saves “Let agents use files outside their folders” where `vectorcraft-cli mcp` reads it, and returns what is
/// saved there afterwards (another window may have saved it since); `Err` says why it couldn't.
pub type SaveOutsideFn = Box<dyn Fn(bool) -> Result<bool, String>>;

/// Reads “Let agents use files outside their folders” again when it changed since the last read; `None` when it didn't.
pub type ReloadOutsideFn = Box<dyn Fn() -> Option<bool>>;

/// The agents link of the open window.
pub struct Agents {
    /// The link; `None` while the launch options (`--control`) manage the control channel.
    link: Option<AgentLink>,
    /// The status shown while the launch options manage the control channel.
    launch: AgentLinkStatus,
    switch: AgentSwitch,
    settings: AgentSettings,
    /// “Let AI agents use this window” ([`CONNECT_AGENTS`]).
    connect_agents: bool,
    save: SaveFn,
    /// Follows what another window saves ([`Self::with_reload`]).
    reload: Option<ReloadFn>,
    /// The saved “Let agents use files outside their folders”, as this window last read or saved it.
    files_outside_folders: Arc<AtomicBool>,
    /// The person turned the setting off here and it couldn't be saved: this window's sessions have no wider access,
    /// while the setting still shows as on, so it can be turned off again.
    ended: Arc<AtomicBool>,
    /// Any file, while the setting is on.
    any_file: Arc<AutomationRoots>,
    save_outside: Option<SaveOutsideFn>,
    /// Follows what another window saves ([`Self::with_files_outside_folders`]).
    reload_outside: Option<ReloadOutsideFn>,
    default_folder: Option<PathBuf>,
    /// How a client starts this install's `vectorcraft-cli mcp`, looked up when Preferences first shows it.
    setup: Option<Result<AgentSetup, SetupProblem>>,
    /// The folders the setup names, to read and to write, with the settings they were opened for.
    setup_folders: Option<(AgentSettings, PathBuf, PathBuf)>,
}

/// Roots for any file while the setting is `on` in the window and in what `saved` reads, and the person has not `ended` it.
fn any_file_while_on(on: &Arc<AtomicBool>, ended: &Arc<AtomicBool>, saved: impl Fn() -> bool + Send + Sync + 'static) -> Arc<AutomationRoots> {
    let (on, ended) = (Arc::clone(on), Arc::clone(ended));
    AutomationRoots::any_file(move || on.load(Ordering::SeqCst) && !ended.load(Ordering::SeqCst) && saved())
}

impl Agents {
    /// The link for the window, keeping its token and connection file in `settings_dir` and naming
    /// `app` (the version string) in the connection file, following `switch` with the saved
    /// `settings`; `save` stores the settings when `prefs.agents` changes them.
    pub fn new(settings_dir: Option<PathBuf>, app: String, switch: AgentSwitch, settings: AgentSettings, save: SaveFn) -> Self {
        let (files_outside_folders, ended) = (Arc::default(), Arc::default());
        Self {
            any_file: any_file_while_on(&files_outside_folders, &ended, || true),
            files_outside_folders,
            ended,
            save_outside: None,
            reload_outside: None,
            link: Some(AgentLink::new(settings_dir, app)),
            launch: AgentLinkStatus::default(),
            switch,
            settings,
            connect_agents: false,
            save,
            reload: None,
            default_folder: default_folder(),
            setup: None,
            setup_folders: None,
        }
    }

    /// How an MCP client starts this install's `vectorcraft-cli mcp`, or why there is no command for it. None is given
    /// while the saved settings keep agents out: plain `mcp` then runs without a window. The setup names the agent
    /// folders of the saved settings. The install is looked up once, since it stays where it is while the app runs.
    pub fn setup(&mut self) -> Result<AgentSetup, SetupProblem> {
        if self.status().launch_flags {
            return Err(SetupProblem::StartedWithControl);
        }
        match (self.mcp_flag(), self.allowed(), self.settings.allow_agent_control) {
            (_, true, true) => {}
            (true, false, _) => return Err(SetupProblem::LauncherOff),
            (true, true, false) => return Err(SetupProblem::ControlOff),
            (false, ..) => return Err(SetupProblem::AgentsOff),
        }
        let setup = self.setup.get_or_insert_with(AgentSetup::of_this_install).clone()?;
        let (read, write) = self.setup_folders(setup.in_flatpak())?;
        setup.with_folders(read, write)
    }

    /// [`Self::setup`] for a copy: opens the agent folders again, since one may have been moved or deleted since the page
    /// first showed them.
    pub(crate) fn checked_setup(&mut self) -> Result<AgentSetup, SetupProblem> {
        self.setup_folders = None;
        self.setup()
    }

    /// The folder agents may open files from and the one they may save to, by the saved settings. They are opened again
    /// when the settings change, and on each call while one can't be used. For a setup `in_flatpak` they may be missing:
    /// the window can't see each one, and Flatpak can create it.
    fn setup_folders(&mut self, in_flatpak: bool) -> Result<(&std::path::Path, &std::path::Path), SetupProblem> {
        if self.setup_folders.as_ref().is_none_or(|(settings, ..)| *settings != self.settings) {
            let (read, write) = if in_flatpak {
                let named = |folder: Option<PathBuf>| {
                    let folder = folder.or_else(|| self.default_folder.clone()).filter(|folder| folder.is_absolute());
                    folder.and_then(|folder| flatpak_path(&folder)).ok_or(SetupProblem::NoFolders)
                };
                (named(self.settings.read_folder())?, named(self.settings.write_folder())?)
            } else {
                let roots = roots_for(&self.settings, self.default_folder.as_deref()).map_err(|_| SetupProblem::NoFolders)?;
                let folder = |access| roots.folders(access).next().map(std::path::Path::to_path_buf).ok_or(SetupProblem::NoFolders);
                (folder(Access::Read)?, folder(Access::Write)?)
            };
            self.setup_folders = Some((self.settings.clone(), read, write));
        }
        self.setup_folders.as_ref().map(|(_, read, write)| (read.as_path(), write.as_path())).ok_or(SetupProblem::NoFolders)
    }

    /// `setup` replaces the one of the running program (tests).
    #[cfg(test)]
    pub(crate) fn with_setup(mut self, setup: Result<AgentSetup, SetupProblem>) -> Self {
        self.setup = Some(setup);
        self
    }

    /// `on` is the saved “Let AI agents use this window” ([`CONNECT_AGENTS`]).
    pub fn with_connect_agents(mut self, on: bool) -> Self {
        self.connect_agents = on;
        self
    }

    /// Each pass first takes the settings `reload` read when they were saved elsewhere, so turning
    /// agents off in one window stops them in every window on the same settings folder.
    pub fn with_reload(mut self, reload: ReloadFn) -> Self {
        self.reload = Some(reload);
        self
    }

    /// `on` is the saved “Let agents use files outside their folders”; `save` stores it when the person changes it, and
    /// each pass first takes what `reload` read when another window saved it. `saved` reads it for each file that work on
    /// another thread uses, which doesn't wait for a pass of this window.
    pub fn with_files_outside_folders(
        mut self,
        on: bool,
        save: SaveOutsideFn,
        reload: ReloadOutsideFn,
        saved: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.files_outside_folders.store(on, Ordering::SeqCst);
        self.any_file = any_file_while_on(&self.files_outside_folders, &self.ended, saved);
        self.save_outside = Some(save);
        self.reload_outside = Some(reload);
        self
    }

    /// Whether “Let agents use files outside their folders” is saved as on.
    pub fn files_outside_folders(&self) -> bool {
        self.files_outside_folders.load(Ordering::SeqCst)
    }

    /// Any file while the setting is on, none once it is off.
    pub(crate) fn any_file(&self) -> Arc<AutomationRoots> {
        Arc::clone(&self.any_file)
    }

    /// The window was started with `--control`, listening on `port` (none when it couldn't): that
    /// channel serves the whole run, the link stays off and Preferences says the launch options
    /// manage it.
    pub fn launched_with_control(mut self, port: Option<u16>) -> Self {
        self.link = None;
        self.launch.port = port;
        self.launch.launch_flags = true;
        self
    }

    /// Runs the link's file work inside each [`sync`], so a test reads the port and the connection file right after it.
    #[cfg(test)]
    fn with_inline_jobs(mut self) -> Self {
        self.link = self.link.map(|link| link.jobs(Arc::new(craft::host::InlineJobs)));
        self
    }

    /// `default` replaces the default agent folder (tests).
    pub fn with_default_folder(mut self, default: Option<PathBuf>) -> Self {
        self.default_folder = default;
        self
    }

    /// The saved agent settings.
    pub fn settings(&self) -> &AgentSettings {
        &self.settings
    }

    /// Where the link stands, for Preferences and `ui.inspect`.
    pub fn status(&self) -> &AgentLinkStatus {
        self.link.as_ref().map_or(&self.launch, AgentLink::status)
    }

    /// The suite's `AI-MCP` flag: the launcher's switch decides, and Preferences shows its state.
    pub fn mcp_flag(&self) -> bool {
        self.switch.mcp_flag()
    }

    /// Whether agents may use VectorCraft now: with the `AI-MCP` flag the launcher's switch,
    /// without it “Let AI agents use this window” ([`CONNECT_AGENTS`]). Allow Agent Control off still refuses them
    /// either way.
    pub fn allowed(&self) -> bool {
        self.switch.allows(self.connect_agents)
    }

    /// Whether the settings let automation control the window: agents may use VectorCraft ([`Self::allowed`]) and Allow
    /// Agent Control is on.
    pub(crate) fn lets_control(&self) -> bool {
        self.allowed() && self.settings.allow_agent_control
    }

    /// The saved settings with “Let AI agents use this window”, as `prefs.agents` answers and Preferences edits them.
    fn saved(&self) -> Value {
        let mut value = serde_json::to_value(&self.settings).unwrap_or_else(|_| json!({}));
        if let Some(o) = value.as_object_mut() {
            o.insert(CONNECT_AGENTS.into(), json!(self.connect_agents));
        }
        value
    }

    /// Saves `settings` and “Let AI agents use this window”; the link applies them on the next pass.
    fn set(&mut self, settings: AgentSettings, connect_agents: bool) -> Result<(), String> {
        (self.save)(&settings, connect_agents)?;
        self.settings = settings;
        self.connect_agents = connect_agents;
        Ok(())
    }

    /// Takes the settings that another window saved since the last read ([`Self::with_reload`]).
    fn follow_settings(&mut self) {
        if let Some((settings, connect_agents)) = self.reload.as_ref().and_then(|reload| reload()) {
            self.settings = settings;
            self.connect_agents = connect_agents;
        }
    }
}

/// The agent folder of an empty setting (`Documents/ArtCraft/Agents/VectorCraft`), `None` without a home folder. It is not
/// created here.
pub fn default_folder() -> Option<PathBuf> {
    craft::control::agents::default_folder(APP_NAME)
}

/// What agent requests may open and save with `settings`: the agent folders (`default` for an empty
/// setting), or nothing. `Err` says why a folder can't be used.
fn roots_for(settings: &AgentSettings, default: Option<&std::path::Path>) -> Result<Arc<AutomationRoots>, String> {
    let folders = settings.folders_with(default);
    let read: Vec<&std::path::Path> = folders.read.as_deref().into_iter().collect();
    let write: Vec<&std::path::Path> = folders.write.as_deref().into_iter().collect();
    Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
}

/// `agent.folders`: the folders the request's own automation roots let it open and save in, as the
/// `agent_folders` tool shows them, with `read_folders` / `write_folders` listing every folder of a
/// kind that has several (`--automation-read-root` given twice). Roots that grant nothing (a saved
/// folder the window can't use) list no folder; a request that isn't confined says so.
pub(crate) fn folders(roots: Option<&AutomationRoots>) -> Value {
    let Some(roots) = roots else {
        return json!({"read_folder": null, "write_folder": null, "unrestricted": true});
    };
    if roots.grants_any_file() {
        return json!({
            "read_folder": null,
            "write_folder": null,
            "unrestricted": true,
            "note": "“Let agents use files outside their folders” is on in Preferences › AI Integrations: this session can open, change and replace any file that the person can",
        });
    }
    let (read, write): (Vec<&std::path::Path>, Vec<&std::path::Path>) =
        (roots.folders(Access::Read).collect(), roots.folders(Access::Write).collect());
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

/// Once per pass: brings the link in line with the agents' consent and the saved settings. The
/// control server starts, moves or stops; while it runs, its requests are the app's control channel
/// and run inside the agent folders ([`VectorcraftApp::run_control`]).
pub(crate) fn sync(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(agents) = app.agents.as_mut() else { return };
    let outside = agents.reload_outside.as_ref().and_then(|reload| reload());
    if let Some(on) = outside {
        agents.files_outside_folders.store(on, Ordering::SeqCst);
    }
    app.end_any_file(ctx);
    let Some(agents) = app.agents.as_mut() else { return };
    agents.follow_settings();
    let allowed = agents.allowed();
    let Some(link) = agents.link.as_mut() else { return };
    let update = link.sync(allowed.then_some(&agents.settings), &WindowHost::of(ctx));
    if update.stopped {
        app.channel = None;
        app.deferred_control = None;
        // The next frame stops a script that automation started ([`stop_refused_script`]), also one that waits for an answer.
        ctx.request_repaint();
    }
    if update.changed && link.status().port.is_some() {
        // Before the first request: agents don't see the color profiles installed in the operating system, and the
        // window lists none until the next start.
        vectorcraft_engine::store::configure_os_color_profiles(false);
    }
    if let Some(requests) = update.requests {
        app.channel = Some(ControlChannel::new(requests));
    }
    if !update.changed {
        return;
    }
    let folders = link.status().port.is_some().then(|| {
        // Opened only when something changed: the default folder is created on the way.
        roots_for(&agents.settings, agents.default_folder.as_deref()).unwrap_or_else(|e| {
            link.note(LinkProblem::App(format!("Agents can't open or save files: {e}")));
            AutomationRoots::none()
        })
    });
    app.set_agent_folders(folders);
}

/// Before each slice of a script: stops a script that automation started once the saved settings no longer let automation
/// control the window, and the slice ends the run with its changes undone. While the link manages the control channel,
/// every request of automation runs under automation roots, so the scripts that automation started are the ones that
/// started under them ([`vectorcraft_engine::Session::script_started_confined`]). A window started with `--control` keeps
/// its scripts.
pub(crate) fn stop_refused_script(app: &mut VectorcraftApp) {
    if !app.session.script_started_confined() {
        return;
    }
    let Some(agents) = app.agents.as_mut().filter(|agents| agents.link.is_some()) else { return };
    agents.follow_settings();
    if !agents.lets_control() {
        app.session.script_request_stop();
    }
}

/// Turns “Let agents use files outside their folders” on or off and saves it: Preferences calls this for what a person
/// pressed. Automation can't turn it on. Off ends the wider access of running sessions at once, also when it couldn't
/// be saved.
pub(crate) fn set_files_outside_folders(app: &mut VectorcraftApp, on: bool) -> Result<(), String> {
    if on && (app.automation_is_acting() || file_access::current().is_some()) {
        return Err(ONLY_A_PERSON.into());
    }
    let agents = app.agents.as_mut().ok_or("this window keeps no agent settings")?;
    if !on {
        agents.ended.store(true, Ordering::SeqCst);
    }
    let saved = agents.save_outside.as_ref().map_or(Ok(on), |save| save(on));
    let saved = saved.map_err(|e| if on { e } else { format!("{e}. {STILL_ON_ELSEWHERE}") })?;
    agents.files_outside_folders.store(saved, Ordering::SeqCst);
    agents.ended.store(false, Ordering::SeqCst);
    Ok(())
}

/// What turning the setting off reports when it couldn't be saved.
const STILL_ON_ELSEWHERE: &str = "Agents in this window keep to their folders now. Other windows and sessions without a window can still use all your files: turn the setting off again.";

/// The key of “Let agents use files outside their folders” in the answer of `prefs.agents`, which does not take it.
pub(crate) const FILES_OUTSIDE_FOLDERS: &str = "filesOutsideFolders";

/// Why “Let agents use files outside their folders” was not turned on.
pub(crate) const ONLY_A_PERSON: &str =
    "only a person can turn on “Let agents use files outside their folders”, in the VectorCraft window: Preferences › AI Integrations";

/// The keys `prefs.agents` takes.
const KEYS: [&str; 6] = [CONNECT_AGENTS, "allowAgentControl", "controlPort", "readRoot", "writeRoot", "whenAppClosed"];

/// `prefs.agents`: the agent settings of Preferences › AI Integrations, the link's status and the
/// launcher's switch. `{connectAgents?, allowAgentControl?, controlPort?, readRoot?, writeRoot?, whenAppClosed?}` changes and saves those
/// settings first. Agents can't change them: their requests run confined to the agent folders, and
/// widening those is the person's choice. A control client started without automation roots can't
/// change them either. “Let agents use files outside their folders” is only in the answer: the command never changes it
/// ([`set_files_outside_folders`]).
pub(crate) fn command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let given = match p {
        Value::Null => None,
        Value::Object(given) => Some(given).filter(|o| !o.is_empty()),
        got => return Err(format!("the params must be an object, not {got}")),
    };
    let automated = app.automation_is_acting() || file_access::current().is_some();
    let Some(agents) = app.agents.as_mut() else {
        return Err("agents can't use this window: it keeps no preferences (VECTORCRAFT_NO_PREFS), or it is a nightly".into());
    };
    if let Some(given) = given {
        if given.contains_key(FILES_OUTSIDE_FOLDERS) {
            return Err(ONLY_A_PERSON.into());
        }
        if let Some(unknown) = given.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("unknown agent setting `{unknown}` ({})", KEYS.join(", ")));
        }
        if automated {
            return Err("agents can't change the agent settings: the person sets them in Preferences › AI Integrations".into());
        }
        let mut given = given.clone();
        let connect = match given.remove(CONNECT_AGENTS) {
            None => agents.connect_agents,
            Some(Value::Bool(on)) => on,
            Some(other) => return Err(format!("{CONNECT_AGENTS} must be true or false, not {other}")),
        };
        let mut next = serde_json::to_value(agents.settings()).map_err(|e| e.to_string())?;
        if let Some(next) = next.as_object_mut() {
            next.extend(given);
        }
        let next: AgentSettings = serde_json::from_value(next).map_err(|e| format!("bad agent setting: {e}"))?;
        if next.control_port > u32::from(u16::MAX) {
            return Err(format!("controlPort must be 0 to {}, not {}", u16::MAX, next.control_port));
        }
        agents.set(next, connect)?;
    }
    Ok(json!({
        "settings": agents.saved(),
        FILES_OUTSIDE_FOLDERS: agents.files_outside_folders(),
        "status": agents.status(),
        "allowed": agents.allowed(),
        "mcpFlag": agents.mcp_flag(),
    }))
}

/// The agent settings as Preferences shows them: under [`PAGE`] in its draft.
pub(crate) fn draft_value(app: &VectorcraftApp) -> Option<Value> {
    Some(app.agents.as_ref()?.saved())
}

/// What Preferences' Agents page needs each pass: the link's status and the suite's `AI-MCP` flag.
pub(crate) fn page_state(app: &VectorcraftApp) -> Option<(AgentLinkStatus, bool)> {
    let agents = app.agents.as_ref()?;
    Some((agents.status().clone(), agents.mcp_flag()))
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod flatpak_tests {
    use super::*;
    use std::path::Path;

    fn setup(read_root: &str, write_root: &str) -> Result<AgentSetup, SetupProblem> {
        let install =
            AgentSetup::of(Path::new("/app/bin/vectorcraft"), |key| (key == "FLATPAK_ID").then(|| "ai.storyteller.vectorcraft".into()), |_| true);
        let mut settings = AgentSettings::default();
        (settings.read_root, settings.write_root) = (read_root.into(), write_root.into());
        Agents::new(None, APP_NAME.into(), AgentSwitch::fixed(false, false), settings, Box::new(|_, _| Ok(())))
            .with_connect_agents(true)
            .with_setup(install)
            .setup()
    }

    #[test]
    fn flatpak_setup_trims_folders_and_refuses_relative_paths() {
        let command = setup(" /work/in\t", "\t/work/out ").unwrap().command();
        assert!(command.contains("--filesystem=/work/in:create --filesystem=/work/out:create"), "{command}");
        assert!(command.ends_with("--automation-read-root /work/in --automation-write-root /work/out"), "{command}");
        assert_eq!(setup(" relative/in ", "/work/out"), Err(SetupProblem::NoFolders));
    }

    #[test]
    fn flatpak_setup_needs_an_existing_document_portal_folder() {
        let folder = format!("/run/flatpak/doc/vectorcraft-test-{}/missing", std::process::id());
        assert!(!Path::new(&folder).exists());
        assert_eq!(setup("/work/in", &folder), Err(SetupProblem::NoFolders));
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(setup("/work/in", missing.to_str().unwrap()).is_ok());
    }
}
