//! Agents in the open window: while the person lets agents use VectorCraft, the window serves its
//! control channel to agents on loopback. Without the suite's `AI-MCP` flag that is VectorCraft's
//! own consent in Preferences › AI Integrations (Allow Agent Control on and a Control Port other than
//! 0, [`connects_without_flag`]); with the flag, the ArtCraft Launcher's *Settings › AI agents* switch
//! naming VectorCraft.
//!
//! The switch, the control server, its token and the connection file `vectorcraft-cli mcp` finds
//! the window by are the framework's (`craft::automation::agents::AgentSwitch` and `AgentLink`).
//! VectorCraft supplies its agent settings (saved by `prefs.agents`), answers the requests with its
//! own control methods ([`crate::control`]) and confines every file they open or save to the agent
//! folders: those set in Preferences › AI Integrations, or `Documents/ArtCraft/Agents/VectorCraft`
//! for an empty one. Without a folder of a kind, that kind of access is refused.

use std::path::PathBuf;
use std::sync::Arc;

use craft::automation::ControlChannel;
use craft::automation::agents::{AgentLink, AgentLinkStatus, AgentSettings, AgentSwitch, LinkProblem};
use craft::control::agents::{AgentFolders, folders_answer};
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::{self, Access, AutomationRoots};

use crate::VectorcraftApp;

/// The id the ArtCraft Launcher's app list names VectorCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "vectorcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/VectorCraft`).
pub const APP_NAME: &str = "VectorCraft";
/// The Preferences page of the agent settings, and the key they sit under in its draft.
pub const PAGE: &str = "integrations";
/// The page's title in Preferences, as PhotoCraft names it.
pub const PAGE_TITLE: &str = "AI Integrations";

/// Saves the agent settings where `vectorcraft-cli mcp` reads them; `Err` says why it couldn't.
pub type SaveFn = Box<dyn Fn(&AgentSettings) -> Result<(), String>>;

/// The agents link of the open window.
pub struct Agents {
    /// The link; `None` while the launch options (`--control`) manage the control channel.
    link: Option<AgentLink>,
    /// The status shown while the launch options manage the control channel.
    launch: AgentLinkStatus,
    switch: AgentSwitch,
    settings: AgentSettings,
    save: SaveFn,
    default_folder: Option<PathBuf>,
}

impl Agents {
    /// The link for the window, keeping its token and connection file in `settings_dir` and naming
    /// `app` (the version string) in the connection file, following `switch` with the saved
    /// `settings`; `save` stores the settings when `prefs.agents` changes them.
    pub fn new(settings_dir: Option<PathBuf>, app: String, switch: AgentSwitch, settings: AgentSettings, save: SaveFn) -> Self {
        Self {
            link: Some(AgentLink::new(settings_dir, app)),
            launch: AgentLinkStatus::default(),
            switch,
            settings,
            save,
            default_folder: craft::control::agents::default_folder(APP_NAME),
        }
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
    /// without it the saved Control Port ([`connects_without_flag`]). Allow Agent Control off still
    /// refuses them either way.
    pub fn allowed(&self) -> bool {
        self.switch.allows(connects_without_flag(&self.settings))
    }

    /// Saves `settings`; the link applies them on the next pass.
    fn set(&mut self, settings: AgentSettings) -> Result<(), String> {
        (self.save)(&settings)?;
        self.settings = settings;
        Ok(())
    }
}

/// VectorCraft's own consent, which counts only without the suite's `AI-MCP` flag: a Control Port
/// other than 0 in Preferences › AI Integrations lets agents into the open window on that port (the
/// Control Port setting Craft apps had before the launcher's switch). `vectorcraft_mcp::agents::allowed_now`
/// applies the same rule to the settings `vectorcraft-cli mcp` reads, so both agree.
pub fn connects_without_flag(settings: &AgentSettings) -> bool {
    settings.control_port != 0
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
    let allowed = agents.allowed();
    let Some(link) = agents.link.as_mut() else { return };
    let update = link.sync(allowed.then_some(&agents.settings), &WindowHost::of(ctx));
    if update.stopped {
        app.channel = None;
        app.deferred_control = None;
    }
    if let Some(requests) = update.requests {
        app.channel = Some(ControlChannel::new(requests));
    }
    if !update.changed {
        return;
    }
    app.automation_roots = Some(if link.status().port.is_none() {
        AutomationRoots::none()
    } else {
        // Opened only when something changed: the default folder is created on the way.
        roots_for(&agents.settings, agents.default_folder.as_deref()).unwrap_or_else(|e| {
            link.note(LinkProblem::App(format!("Agents can't open or save files: {e}")));
            AutomationRoots::none()
        })
    });
}

/// The keys `prefs.agents` takes.
const KEYS: [&str; 5] = ["allowAgentControl", "controlPort", "readRoot", "writeRoot", "whenAppClosed"];

/// `prefs.agents`: the agent settings of Preferences › AI Integrations, the link's status and the
/// launcher's switch. `{allowAgentControl?, controlPort?, readRoot?, writeRoot?, whenAppClosed?}` changes and saves those
/// settings first. Agents can't change them: their requests run confined to the agent folders, and
/// widening those is the person's choice. A control client started without automation roots can't
/// change them either.
pub(crate) fn command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let automated = app.automation_is_acting() || file_access::current().is_some();
    let Some(agents) = app.agents.as_mut() else {
        return Err("agents can't use this window: it keeps no preferences (VECTORCRAFT_NO_PREFS), or it is a nightly".into());
    };
    let given = p.as_object().filter(|o| !o.is_empty());
    if let Some(given) = given {
        if let Some(unknown) = given.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("unknown agent setting `{unknown}` ({})", KEYS.join(", ")));
        }
        if automated {
            return Err("agents can't change the agent settings: the person sets them in Preferences › AI Integrations".into());
        }
        let mut next = serde_json::to_value(agents.settings()).map_err(|e| e.to_string())?;
        if let Some(next) = next.as_object_mut() {
            next.extend(given.clone());
        }
        let next: AgentSettings = serde_json::from_value(next).map_err(|e| format!("bad agent setting: {e}"))?;
        if next.control_port > u32::from(u16::MAX) {
            return Err(format!("controlPort must be 0 to {}, not {}", u16::MAX, next.control_port));
        }
        agents.set(next)?;
    }
    Ok(json!({"settings": agents.settings(), "status": agents.status(), "allowed": agents.allowed(), "mcpFlag": agents.mcp_flag()}))
}

/// The agent settings as Preferences shows them: under [`PAGE`] in its draft.
pub(crate) fn draft_value(app: &VectorcraftApp) -> Option<Value> {
    serde_json::to_value(app.agents.as_ref()?.settings()).ok()
}

/// What Preferences' Agents page needs each pass: the link's status and the suite's `AI-MCP` flag.
pub(crate) fn page_state(app: &VectorcraftApp) -> Option<(AgentLinkStatus, bool)> {
    let agents = app.agents.as_ref()?;
    Some((agents.status().clone(), agents.mcp_flag()))
}

#[cfg(test)]
mod tests;
