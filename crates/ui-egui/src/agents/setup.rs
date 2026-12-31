//! How an MCP client starts the `vectorcraft-cli mcp` of this install: the command that registers it, and the JSON for
//! clients that read their servers from a file (Preferences › AI Integrations). Neither holds a port or the control
//! token: plain `mcp` finds the open window by itself. Both name the agent folders of Preferences, since `mcp` starts only
//! with folders.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::json;
use vectorcraft_engine::shell::{Shell, flatpak_folder};

/// The name the server is registered under, as `docs/mcp.md` has it.
const SERVER_NAME: &str = "vectorcraft";
/// The command-line tool's file name, without `.exe`.
const CLI: &str = "vectorcraft-cli";
/// The environment variable that moves the settings folder, where the tool finds the open window.
const CONFIG_DIR: &str = "VECTORCRAFT_CONFIG_DIR";

/// The program and arguments that start this install's `vectorcraft-cli mcp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSetup {
    program: String,
    args: Vec<String>,
    /// The settings folder the window was started with ([`CONFIG_DIR`]), which the tool must be given too.
    config_dir: Option<String>,
}

/// Why there is no command for this install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupProblem {
    /// Let AI agents use this window or Allow Agent Control is off. Plain `mcp` then runs without a window.
    AgentsOff,
    /// With the suite's `AI-MCP` flag, the ArtCraft Launcher's switch is off.
    LauncherOff,
    /// With the flag, Allow Agent Control is saved as off, which Preferences then doesn't show.
    ControlOff,
    /// The window was started with `--control`, and plain `mcp` doesn't find such a window.
    StartedWithControl,
    /// No command-line tool is beside the app.
    NoCli,
    /// The app runs from a place that goes away: a disk image, or the temporary copy macOS makes of a download not moved
    /// out of its folder yet.
    TemporaryCopy,
    /// A path that isn't Unicode text, which neither the command nor the JSON can hold.
    NotText,
    /// The folder agents may open files from, or the one they may save to, isn't there, and `mcp` starts only with both.
    NoFolders,
}

impl SetupProblem {
    /// What Preferences says, in the interface's language.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::AgentsOff => {
                tl!("To get the setup command, turn on Let AI agents use this window and Allow Agent Control, then choose Apply.")
            }
            Self::LauncherOff => tl!("To get the setup command, let AI agents use VectorCraft in the ArtCraft Launcher's settings."),
            Self::ControlOff => tl!("Allow Agent Control is off in the preferences file, so there is no setup command to copy."),
            Self::StartedWithControl => {
                tl!("vectorcraft-cli mcp doesn't find a window started with --control. Open VectorCraft without it to get the setup command.")
            }
            Self::NoCli => tl!("vectorcraft-cli was not found beside VectorCraft, so there is no setup command to copy."),
            Self::TemporaryCopy => tl!("Move VectorCraft to the Applications folder and open it again to get the setup command."),
            Self::NotText => tl!("The setup command needs a path that can't be written as text, so there is no command to copy."),
            Self::NoFolders => tl!("An agent folder can't be opened, so there is no setup command to copy."),
        }
    }
}

/// `path` as the command and the JSON write it.
fn text(path: PathBuf) -> Result<String, SetupProblem> {
    let path = path.into_os_string().into_string().map_err(|_| SetupProblem::NotText)?;
    // A path Windows resolved has a prefix that shells and other apps don't all take.
    Ok(match path.strip_prefix(r"\\?\") {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => plain.to_owned(),
        _ => path,
    })
}

impl AgentSetup {
    /// The setup of this install. Complete it with [`Self::with_folders`] before running it.
    pub(crate) fn of_this_install() -> Result<Self, SetupProblem> {
        let exe = std::env::current_exe().map_err(|e| {
            log::warn!("agents: couldn't find the running program: {e}");
            SetupProblem::NoCli
        })?;
        Self::of(&exe, |key| std::env::var_os(key), Path::is_file)
    }

    /// The setup of the install whose desktop app is `exe`, started with the environment `env`; `is_file` says whether
    /// a file exists. In a Flatpak the tool runs through `flatpak run`, in an AppImage through the `.AppImage` file,
    /// and otherwise it is the program beside the app.
    pub(crate) fn of(exe: &Path, env: impl Fn(&str) -> Option<OsString>, is_file: impl Fn(&Path) -> bool) -> Result<Self, SetupProblem> {
        let env = |key: &str| env(key).filter(|value| !value.is_empty());
        let resolved = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // The client starts the tool in another folder, so a relative one is resolved here. Collecting the components
        // drops a trailing separator.
        let config_dir =
            env(CONFIG_DIR).map(|dir| text(std::path::absolute(&dir).unwrap_or_else(|_| PathBuf::from(&dir)).components().collect())).transpose()?;
        // Where the app is itself, when it was started through a link to it.
        let real = resolved(exe);
        // The release's disk image has a link to the Applications folder beside the app.
        let bundle = real.ancestors().find(|dir| dir.extension().is_some_and(|e| e == "app"));
        let on_image = bundle.is_some_and(|app| app.with_file_name("Applications").is_symlink());
        if on_image || real.iter().any(|part| part == "AppTranslocation") {
            return Err(SetupProblem::TemporaryCopy);
        }
        // Not every package has the tool.
        let name = format!("{CLI}{}", std::env::consts::EXE_SUFFIX);
        let cli = [exe, real.as_path()].into_iter().map(|app| app.with_file_name(&name)).find(|cli| is_file(cli)).ok_or(SetupProblem::NoCli)?;
        // Both variables are inherited by the programs a sandboxed app or an AppImage starts, so each counts only for a
        // program inside it.
        if let Some(id) = env("FLATPAK_ID").filter(|_| exe.starts_with("/app")) {
            let mut args = vec!["run".to_owned(), format!("--command={CLI}")];
            args.extend(config_dir.map(|dir| format!("--env={CONFIG_DIR}={dir}")));
            args.extend([text(id.into())?, "mcp".to_owned()]);
            return Ok(Self { program: "flatpak".into(), args, config_dir: None });
        }
        if let (Some(image), Some(mount)) = (env("APPIMAGE"), env("APPDIR"))
            // Both resolved, so a mount reached through a link (`$TMPDIR`) still matches.
            && real.starts_with(resolved(Path::new(&mount)))
        {
            return Ok(Self { program: text(image.into())?, args: vec!["--cli".into(), "mcp".into()], config_dir });
        }
        Ok(Self { program: text(cli)?, args: vec!["mcp".into()], config_dir })
    }

    /// This setup with the folders `mcp` needs to start: `read` and `write`, which agents may open files from and save
    /// them to. `flatpak run` also gets the option that lets the tool see them.
    pub(crate) fn with_folders(mut self, read: &Path, write: &Path) -> Result<Self, SetupProblem> {
        let (read, write) = (text(read.to_path_buf())?, text(write.to_path_buf())?);
        if self.in_flatpak() {
            // Options of `flatpak run` come before the app's id.
            let tool = self.args.split_off(1);
            self.args.extend(flatpak_folder(&read));
            self.args.extend(flatpak_folder(&write).filter(|_| read != write));
            self.args.extend(tool);
        }
        self.args.extend(["--automation-read-root".to_owned(), read, "--automation-write-root".to_owned(), write]);
        Ok(self)
    }

    /// Whether the tool runs through `flatpak run`.
    pub(crate) fn in_flatpak(&self) -> bool {
        self.args.first().is_some_and(|arg| arg == "run")
    }

    /// Whether the tool runs through the `.AppImage` file, whose name has the version in it: an update renames it.
    pub fn in_app_image(&self) -> bool {
        self.args.first().is_some_and(|arg| arg == "--cli")
    }

    /// The command that registers the server for every folder the person works in, to run in a terminal.
    pub fn command(&self) -> String {
        self.command_for(Shell::HERE)
    }

    /// [`Self::command`], quoted for `shell`.
    fn command_for(&self, shell: Shell) -> String {
        let mut command = String::from("claude mcp add ");
        // Before another option: `-e` takes every word up to the next one.
        if let Some(dir) = &self.config_dir {
            command += &format!("-e {} ", shell.quoted(&format!("{CONFIG_DIR}={dir}")));
        }
        command += &format!("--scope user {SERVER_NAME} --");
        for word in std::iter::once(&self.program).chain(&self.args) {
            command.push(' ');
            command += &shell.quoted(word);
        }
        command
    }

    /// The `mcpServers` JSON for a client that reads its servers from a file.
    pub fn json(&self) -> String {
        let mut server = json!({"command": self.program, "args": self.args});
        if let Some(dir) = &self.config_dir {
            server["env"] = json!({CONFIG_DIR: dir});
        }
        format!("{:#}", json!({"mcpServers": {SERVER_NAME: server}}))
    }
}

#[cfg(test)]
mod tests;
