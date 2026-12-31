//! The arguments of `vectorcraft-cli mcp`, all checked before a session starts or anything is connected.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft::automation::agents::WhenAppClosed;
use vectorcraft_engine::file_access::AutomationRoots;
use vectorcraft_engine::shell::{Shell, flatpak_folder};

const READ_ROOT: &str = "--automation-read-root";
const WRITE_ROOT: &str = "--automation-write-root";

/// The options that take a value, for `help_requested`.
pub const VALUED: [&str; 4] = ["--connect", "--when-closed", READ_ROOT, WRITE_ROOT];

/// Where `mcp` runs its tool calls.
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    /// In the open window, otherwise in a session without one; `--when-closed` in it.
    Live(Option<WhenAppClosed>),
    /// In a session without a window (`--headless`, `--safe-mode`).
    Headless,
    /// In the app at this address (`--connect`).
    Connect(String),
}

/// The arguments of one `mcp` server.
#[derive(Debug)]
pub struct McpArgs {
    pub mode: Mode,
    /// The folders the agent may open files from and save them to; both kinds have at least one.
    pub roots: Arc<AutomationRoots>,
}

/// The arguments as written, before they are checked against each other.
#[derive(Default)]
struct Given {
    connect: Option<String>,
    headless: bool,
    when_closed: Option<String>,
    allow_grants: bool,
    read_roots: Vec<String>,
    write_roots: Vec<String>,
}

impl Given {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut given = Self::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            // The roots also come as `--flag=DIR`, as the other Craft apps take them.
            let (flag, inline) = match a.split_once('=') {
                Some((f, v)) if f.starts_with("--automation-") || f == "--when-closed" => (f, Some(v.to_string())),
                _ => (a.as_str(), None),
            };
            match flag {
                "--connect" => given.connect = Some(it.next().cloned().ok_or("--connect needs an address")?),
                "--headless" => given.headless = true,
                "--when-closed" => {
                    given.when_closed = Some(inline.or_else(|| it.next().cloned()).ok_or("--when-closed needs launch, headless or error")?);
                }
                "--allow-plugin-grants" => given.allow_grants = true,
                READ_ROOT | WRITE_ROOT => {
                    let dir = inline.or_else(|| it.next().cloned()).ok_or_else(|| format!("{flag} needs a folder"))?;
                    if flag == READ_ROOT { given.read_roots.push(dir) } else { given.write_roots.push(dir) }
                }
                other => return Err(format!("unknown mcp option `{other}`")),
            }
        }
        Ok(given)
    }

    /// Where the calls run; `Err` for options that exclude each other.
    fn mode(self, safe_mode: bool) -> Result<Mode, String> {
        if self.allow_grants {
            return Err("--allow-plugin-grants can't be used with mcp: its server is confined to folders and has no plug-in store to record a grant in. Install the plug-in in VectorCraft, where a person approves it, or with `vectorcraft-cli run --allow-plugin-grants`".into());
        }
        if self.headless && self.connect.is_some() {
            return Err("use either --connect or --headless".into());
        }
        if safe_mode && self.connect.is_some() {
            return Err("--safe-mode runs a headless session without plug-ins; a running app loads its own: start it with `vectorcraft --safe-mode --control <port>`".into());
        }
        let when_closed = self
            .when_closed
            .as_deref()
            .map(|choice| WhenAppClosed::parse(choice).ok_or_else(|| format!("--when-closed must be launch, headless or error, not `{choice}`")));
        let when_closed = when_closed.transpose()?;
        if when_closed.is_some() && (self.connect.is_some() || self.headless || safe_mode) {
            return Err("--when-closed is for the open window of plain `mcp`; --connect, --headless and --safe-mode never use it".into());
        }
        Ok(match self.connect {
            Some(addr) => Mode::Connect(addr),
            None if self.headless || safe_mode => Mode::Headless,
            None => Mode::Live(when_closed),
        })
    }

    /// The folders given, opened. `Err` when a kind has none, with `example` (a whole command line), or
    /// when one isn't an existing folder.
    fn roots(&self, example: impl FnOnce() -> String) -> Result<Arc<AutomationRoots>, String> {
        let missing = match (self.read_roots.is_empty(), self.write_roots.is_empty()) {
            (false, false) => None,
            (true, true) => Some("neither was given"),
            (true, false) => Some("--automation-read-root is missing"),
            (false, true) => Some("--automation-write-root is missing"),
        };
        if let Some(missing) = missing {
            return Err(format!(
                "mcp needs --automation-read-root, a folder the agent may open files from, and --automation-write-root, a folder it may save files to: {missing}.\n\
                 For example (make the folders first if they aren't there):\n  {}\n\
                 VectorCraft has this setup ready to copy in Preferences › AI Integrations, while Let AI agents use this window and Allow Agent Control are on.",
                example()
            ));
        }
        let paths = |dirs: &[String]| dirs.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (read, write) = (paths(&self.read_roots), paths(&self.write_roots));
        let (read, write): (Vec<&Path>, Vec<&Path>) = (read.iter().map(PathBuf::as_path).collect(), write.iter().map(PathBuf::as_path).collect());
        Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
    }
}

/// Checks `args`, those after `mcp`; `safe_mode` when `--safe-mode` came before it. `example` makes the
/// command line that the error for a missing folder shows.
pub fn parse(args: &[String], safe_mode: bool, example: impl FnOnce() -> String) -> Result<McpArgs, String> {
    let given = Given::parse(args)?;
    let roots = given.roots(example);
    // Options that exclude each other are reported first: folders don't make them fit.
    let mode = given.mode(safe_mode)?;
    Ok(McpArgs { mode, roots: roots? })
}

/// A command line that starts this install's `mcp` with the folders `read` and `write`, for the shells
/// of this system. `exe` is this program, started with the environment `env`: in a Flatpak it runs
/// through `flatpak run`, which also lets it see the folders, and in an AppImage through the `.AppImage` file.
pub fn example(exe: &Path, env: impl Fn(&str) -> Option<OsString>, read: &Path, write: &Path) -> String {
    let env = |key: &str| env(key).filter(|value| !value.is_empty()).map(|value| value.to_string_lossy().into_owned());
    // Programs that a Flatpak or an AppImage starts inherit these, so each counts only for a program inside it.
    let flatpak = env("FLATPAK_ID").filter(|_| exe.starts_with("/app"));
    let image = env("APPIMAGE").filter(|_| env("APPDIR").is_some_and(|mount| exe.starts_with(mount)));
    let (read, write) = (read.to_string_lossy().into_owned(), write.to_string_lossy().into_owned());
    let mut words: Vec<String> = match (flatpak, image) {
        (Some(id), _) => {
            let mut words = vec!["flatpak".into(), "run".into()];
            words.extend(flatpak_folder(&read));
            words.extend(flatpak_folder(&write).filter(|_| read != write));
            words.extend(["--command=vectorcraft-cli".into(), id]);
            words
        }
        (None, Some(image)) => vec![image, "--cli".into()],
        (None, None) => vec![exe.to_string_lossy().into_owned()],
    };
    words.extend(["mcp".into(), READ_ROOT.into(), read, WRITE_ROOT.into(), write]);
    line(&words, Shell::HERE)
}

/// `words` as a command line for `shell`.
fn line(words: &[String], shell: Shell) -> String {
    let quoted: Vec<String> = words.iter().map(|word| shell.quoted(word)).collect();
    // PowerShell runs a quoted program only after `&`, and prints its name otherwise.
    let call = shell == Shell::Windows && quoted.first().is_some_and(|program| program.starts_with(['"', '\'']));
    format!("{}{}", if call { "& " } else { "" }, quoted.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    /// Every way to start `mcp` needs a folder of both kinds, and says which one is missing.
    #[test]
    fn every_mode_needs_both_folders() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let missing = format!("{READ_ROOT}={}", dir.path().join("missing").display());
        let dir = dir.path().to_string_lossy().into_owned();
        let read = format!("{READ_ROOT}={dir}");
        let write = format!("{WRITE_ROOT}={dir}");
        let modes: [(&[&str], bool, Mode); _] = [
            (&[], false, Mode::Live(None)),
            (&["--when-closed", "headless"], false, Mode::Live(Some(WhenAppClosed::Headless))),
            (&["--headless"], false, Mode::Headless),
            (&[], true, Mode::Headless),
            (&["--connect", "127.0.0.1:1"], false, Mode::Connect("127.0.0.1:1".into())),
        ];
        let incomplete: [(&[&str], &str); _] = [
            (&[], "neither was given"),
            (&[write.as_str()], "--automation-read-root is missing"),
            (&[read.as_str()], "--automation-write-root is missing"),
        ];
        for (mode, safe_mode, runs) in modes {
            for (folders, why) in incomplete {
                let error = parse(&words(&[mode, folders].concat()), safe_mode, || "EXAMPLE LINE".into()).map(drop);
                let error = error.err().unwrap_or_default();
                assert!([READ_ROOT, WRITE_ROOT, why, "EXAMPLE LINE", "AI Integrations"].iter().all(|part| error.contains(part)), "{mode:?}: {error}");
            }
            let error = parse(&words(&[mode, &[missing.as_str(), write.as_str()]].concat()), safe_mode, String::new).map(drop);
            assert!(error.as_ref().is_err_and(|e| e.contains("cannot open the automation read root")), "{mode:?}: {error:?}");
            let started = parse(&words(&[mode, &[read.as_str(), write.as_str()]].concat()), safe_mode, String::new);
            assert_eq!(started.map(|args| args.mode), Ok(runs), "{mode:?}");
        }
    }

    /// Each path is one word, and PowerShell runs a quoted program instead of printing it.
    #[test]
    fn a_program_with_a_space_in_its_path_runs() {
        let command = words(&["/My Apps/vectorcraft-cli", "mcp"]);
        assert_eq!(line(&command, Shell::Posix), "'/My Apps/vectorcraft-cli' mcp");
        assert_eq!(line(&command, Shell::Windows), r#"& "/My Apps/vectorcraft-cli" mcp"#);
        assert_eq!(line(&words(&["flatpak", "run"]), Shell::Windows), "flatpak run");
    }

    /// The example runs the tool as this install does.
    #[test]
    fn the_example_fits_the_install() {
        let line = |exe: &str, vars: &[(&str, &str)]| {
            let env = |key: &str| vars.iter().find(|(name, _)| *name == key).map(|(_, value)| OsString::from(value));
            example(Path::new(exe), env, Path::new("/work/in"), Path::new("/work/out"))
        };
        let folders = "mcp --automation-read-root /work/in --automation-write-root /work/out";
        assert_eq!(line("/usr/bin/vectorcraft-cli", &[]), format!("/usr/bin/vectorcraft-cli {folders}"));
        let flatpak = [("FLATPAK_ID", "ai.storyteller.vectorcraft")];
        let sandboxed = "flatpak run --filesystem=/work/in:create --filesystem=/work/out:create --command=vectorcraft-cli ai.storyteller.vectorcraft";
        assert_eq!(line("/app/bin/vectorcraft-cli", &flatpak), format!("{sandboxed} {folders}"));
        let image = [("APPIMAGE", "/home/ann/VectorCraft.AppImage"), ("APPDIR", "/tmp/.mount_Vector")];
        assert_eq!(line("/tmp/.mount_Vector/usr/bin/vectorcraft-cli", &image), format!("/home/ann/VectorCraft.AppImage --cli {folders}"));
        assert_eq!(line("/usr/bin/vectorcraft-cli", &[flatpak[0], image[0], image[1]]), format!("/usr/bin/vectorcraft-cli {folders}"));
    }
}
