//! The arguments of `vectorcraft-cli mcp`, all checked before a session starts or anything is connected.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft::automation::agents::WhenAppClosed;
use vectorcraft_engine::file_access::AutomationRoots;
use vectorcraft_engine::shell::{Shell, flatpak_folder, flatpak_path};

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
    /// Where the server runs tool calls.
    pub mode: Mode,
    /// The files the agent may use.
    pub files: Files,
}

/// The files the agent may use.
#[derive(Debug)]
pub enum Files {
    /// Those in the folders given, to open files from and to save them to; both kinds have at least one.
    Folders(Arc<AutomationRoots>),
    /// Any file: no folder was given, and “Let agents use files outside their folders” is on. With `--connect` the
    /// setting is the one of the app, which has not been asked yet.
    Any,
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
            let mut separate = || it.next().filter(|value| !value.starts_with('-')).cloned();
            match flag {
                "--connect" => {
                    if given.connect.is_some() {
                        return Err("--connect was given twice".into());
                    }
                    given.connect = Some(separate().ok_or("--connect needs an address")?);
                }
                "--headless" => given.headless = true,
                "--when-closed" => {
                    if given.when_closed.is_some() {
                        return Err("--when-closed was given twice".into());
                    }
                    given.when_closed = Some(inline.or_else(separate).ok_or("--when-closed needs launch, headless or error")?);
                }
                "--allow-plugin-grants" => given.allow_grants = true,
                READ_ROOT | WRITE_ROOT => {
                    let dir = match inline {
                        Some(dir) => dir,
                        None => {
                            let dir = it.next().ok_or_else(|| format!("{flag} needs a folder"))?;
                            if dir.starts_with('-') {
                                return Err(format!("{flag} needs a folder; use {flag}=<dir> for a folder starting with '-'"));
                            }
                            dir.clone()
                        }
                    };
                    if flag == READ_ROOT { given.read_roots.push(dir) } else { given.write_roots.push(dir) }
                }
                other => return Err(format!("unknown mcp option `{other}`")),
            }
        }
        Ok(given)
    }

    /// Where the calls run; `Err` for options that exclude each other.
    fn mode(&self, safe_mode: bool) -> Result<Mode, String> {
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
        Ok(match &self.connect {
            Some(addr) => Mode::Connect(addr.clone()),
            None if self.headless || safe_mode => Mode::Headless,
            None => Mode::Live(when_closed),
        })
    }

    /// The folders given, opened. `Err` when a kind has none, with `example` (a whole command line, or why there is
    /// none for the folders given), or when one isn't an existing folder.
    fn roots(&self, example: impl FnOnce() -> Result<String, String>) -> Result<Arc<AutomationRoots>, String> {
        let missing = match (self.read_roots.is_empty(), self.write_roots.is_empty()) {
            (false, false) => None,
            (true, true) => Some("neither was given"),
            (true, false) => Some("--automation-read-root is missing"),
            (false, true) => Some("--automation-write-root is missing"),
        };
        if let Some(missing) = missing {
            let hint = example().map_or_else(|why| why, |line| format!("For example (make the folders first if they aren't there):\n  {line}"));
            return Err(format!(
                "mcp needs --automation-read-root, a folder the agent may open files from, and --automation-write-root, a folder it may save files to: {missing}.\n\
                 {hint}\n\
                 VectorCraft has this setup ready to copy in Preferences › AI Integrations, while Let AI agents use this window and Allow Agent Control are on.\n\
                 Without either folder, mcp starts only while “Let agents use files outside their folders” is on in that page: an agent can then open, change and replace any file that you can."
            ));
        }
        let paths = |dirs: &[String]| dirs.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (read, write) = (paths(&self.read_roots), paths(&self.write_roots));
        let (read, write): (Vec<&Path>, Vec<&Path>) = (read.iter().map(PathBuf::as_path).collect(), write.iter().map(PathBuf::as_path).collect());
        Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
    }
}

/// Checks the arguments after `mcp` and whether `--safe-mode` came before it. `any_file` says whether “Let agents use files
/// outside their folders” is on, on this computer; it counts only when no folder is given at all.
pub fn parse(args: &[String], safe_mode: bool, any_file: impl FnOnce() -> bool) -> Result<McpArgs, String> {
    let given = Given::parse(args)?;
    let mode = given.mode(safe_mode)?;
    if given.read_roots.is_empty() && given.write_roots.is_empty() && (matches!(mode, Mode::Connect(_)) || any_file()) {
        return Ok(McpArgs { mode, files: Files::Any });
    }
    let roots = given.roots(|| {
        let folder = vectorcraft_mcp::agents::default_folder().unwrap_or_else(|| "agent-files".into());
        let exe = std::env::current_exe().unwrap_or_else(|_| "vectorcraft-cli".into());
        example(&exe, |key| std::env::var_os(key), &given, safe_mode, &folder)
    })?;
    Ok(McpArgs { mode, files: Files::Folders(roots) })
}

/// `folder` as the example for a Flatpak names it. `Err` says why Flatpak can't open it to the tool.
fn flatpak_name(folder: &str) -> Result<String, String> {
    flatpak_path(Path::new(folder)).and_then(|path| path.into_os_string().into_string().ok()).ok_or_else(|| {
        format!("Flatpak can't open `{folder}` to the tool. Give the path of a folder, without `..` if it isn't there yet; it can't be `/`.")
    })
}

/// A command line for this install with defaults for the missing kinds of folders. `Err` when a Flatpak can't be given
/// one of the folders.
fn example(exe: &Path, env: impl Fn(&str) -> Option<OsString>, given: &Given, safe_mode: bool, default: &Path) -> Result<String, String> {
    let env = |key: &str| env(key).filter(|value| !value.is_empty());
    let resolved = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // Child processes inherit these variables, so check where this program runs.
    let flatpak = env("FLATPAK_ID").filter(|_| exe.starts_with("/app")).and_then(|id| id.into_string().ok());
    let image = env("APPIMAGE").filter(|_| env("APPDIR").is_some_and(|mount| resolved(exe).starts_with(resolved(Path::new(&mount)))));
    let default = [default.to_str().unwrap_or("agent-files").to_owned()];
    let folders = [&given.read_roots, &given.write_roots].map(|roots| if roots.is_empty() { default.as_slice() } else { roots.as_slice() });
    let named = |roots: &[String]| roots.iter().map(|folder| flatpak_name(folder)).collect::<Result<Vec<_>, _>>();
    let flatpak_folders = if flatpak.is_some() { Some([named(folders[0])?, named(folders[1])?]) } else { None };
    let [read, write] = flatpak_folders.as_ref().map_or(folders, |roots| roots.each_ref().map(Vec::as_slice));
    let mut words: Vec<String> = match (flatpak, image) {
        (Some(id), _) => {
            let mut words = vec!["flatpak".into(), "run".into()];
            let mut seen = std::collections::BTreeSet::new();
            words.extend(read.iter().chain(write).filter(|folder| seen.insert(*folder)).filter_map(|folder| flatpak_folder(folder)));
            words.extend(["--command=vectorcraft-cli".into(), id]);
            words
        }
        (None, Some(image)) => match image.into_string() {
            Ok(image) => vec![image, "--cli".into()],
            Err(_) => vec!["vectorcraft-cli".into()],
        },
        (None, None) => vec![exe.to_str().unwrap_or("vectorcraft-cli").to_owned()],
    };
    if safe_mode {
        words.push("--safe-mode".into());
    }
    words.push("mcp".into());
    if given.headless {
        words.push("--headless".into());
    }
    for (flag, value) in [("--when-closed", &given.when_closed), ("--connect", &given.connect)] {
        if let Some(value) = value {
            words.extend([flag.into(), value.clone()]);
        }
    }
    for (flag, folders) in [(READ_ROOT, read), (WRITE_ROOT, write)] {
        for folder in folders {
            if folder.starts_with('-') {
                words.push(format!("{flag}={folder}"));
            } else {
                words.extend([flag.into(), folder.clone()]);
            }
        }
    }
    Ok(line(&words, Shell::HERE))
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
        let missing_read = format!("{READ_ROOT}={}", dir.path().join("missing").display());
        let missing_write = format!("{WRITE_ROOT}={}", dir.path().join("missing").display());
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
                // Without a folder, the app that --connect names is asked.
                if folders.is_empty() && matches!(runs, Mode::Connect(_)) {
                    continue;
                }
                let error = parse(&words(&[mode, folders].concat()), safe_mode, || false).map(drop);
                let error = error.err().unwrap_or_default();
                let parts = [READ_ROOT, WRITE_ROOT, why, "AI Integrations", "“Let agents use files outside their folders”"];
                assert!(parts.iter().all(|part| error.contains(part)), "{mode:?}: {error}");
                let hint = error.lines().nth(2).unwrap_or_default();
                assert!([" mcp ", READ_ROOT, WRITE_ROOT].iter().all(|part| hint.contains(part)), "{mode:?}: {error}");
            }
            let error = parse(&words(&[mode, &[missing_read.as_str(), write.as_str()]].concat()), safe_mode, || false).map(drop);
            assert!(error.as_ref().is_err_and(|e| e.contains("cannot open the automation read root")), "{mode:?}: {error:?}");
            let error = parse(&words(&[mode, &[read.as_str(), missing_write.as_str()]].concat()), safe_mode, || false).map(drop);
            assert!(error.as_ref().is_err_and(|e| e.contains("cannot open the automation write root")), "{mode:?}: {error:?}");
            let started = parse(&words(&[mode, &[read.as_str(), write.as_str()]].concat()), safe_mode, || false);
            assert_eq!(started.map(|args| args.mode), Ok(runs), "{mode:?}");
        }
    }

    /// With “Let agents use files outside their folders” on, `mcp` starts without folders, a start that names only one
    /// is refused as before, and folders that are given stay the limit.
    #[test]
    fn the_setting_counts_only_when_no_folder_is_given() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let dir = dir.path().to_string_lossy().into_owned();
        let (read, write) = (format!("{READ_ROOT}={dir}"), format!("{WRITE_ROOT}={dir}"));
        let modes: [(&[&str], bool); _] = [(&[], false), (&["--headless"], false), (&[], true), (&["--connect", "127.0.0.1:1"], false)];
        for (mode, safe_mode) in modes {
            let start = |folders: &[&str]| parse(&words(&[mode, folders].concat()), safe_mode, || true).map(|args| args.files);
            assert!(matches!(start(&[]), Ok(Files::Any)), "{mode:?}");
            for (folder, missing) in [(&read, "--automation-write-root is missing"), (&write, "--automation-read-root is missing")] {
                assert!(start(&[folder.as_str()]).is_err_and(|e| e.contains(missing)), "{mode:?}: {folder}");
            }
            assert!(matches!(start(&[read.as_str(), write.as_str()]), Ok(Files::Folders(roots)) if !roots.grants_any_file()), "{mode:?}");
        }
        // The setting of this computer says nothing about the app that --connect names.
        assert!(matches!(parse(&words(&["--connect", "127.0.0.1:1"]), false, || false), Ok(McpArgs { files: Files::Any, .. })));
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
            let given = Given { read_roots: words(&["/work/in"]), write_roots: words(&["/work/out"]), ..Given::default() };
            example(Path::new(exe), env, &given, false, Path::new("/work/default")).unwrap()
        };
        let folders = "mcp --automation-read-root /work/in --automation-write-root /work/out";
        assert_eq!(line("/usr/bin/vectorcraft-cli", &[]), format!("/usr/bin/vectorcraft-cli {folders}"));
        let flatpak = [("FLATPAK_ID", "ai.storyteller.vectorcraft")];
        #[cfg(unix)]
        {
            let sandboxed =
                "flatpak run --filesystem=/work/in:create --filesystem=/work/out:create --command=vectorcraft-cli ai.storyteller.vectorcraft";
            assert_eq!(line("/app/bin/vectorcraft-cli", &flatpak), format!("{sandboxed} {folders}"));
        }
        let image = [("APPIMAGE", "/home/ann/VectorCraft.AppImage"), ("APPDIR", "/tmp/.mount_Vector")];
        assert_eq!(line("/tmp/.mount_Vector/usr/bin/vectorcraft-cli", &image), format!("/home/ann/VectorCraft.AppImage --cli {folders}"));
        assert_eq!(line("/usr/bin/vectorcraft-cli", &[flatpak[0], image[0], image[1]]), format!("/usr/bin/vectorcraft-cli {folders}"));
    }

    #[cfg(unix)]
    #[test]
    fn the_flatpak_example_uses_absolute_folders() {
        let given = Given { read_roots: words(&["project"]), ..Given::default() };
        let env = |key: &str| (key == "FLATPAK_ID").then(|| "ai.storyteller.vectorcraft".into());
        let hint = example(Path::new("/app/bin/vectorcraft-cli"), env, &given, false, Path::new("/work/out")).unwrap();
        let read = std::env::current_dir().unwrap().join("project");
        let read = read.to_str().unwrap();
        let grant = flatpak_folder(read).unwrap();
        assert!(hint.contains(&Shell::HERE.quoted(&grant)));
        assert!(hint.contains(&format!("{READ_ROOT} {}", Shell::HERE.quoted(read))));
    }

    /// Flatpak refuses `..`, and what it leads to after a link isn't what the path reads like.
    #[cfg(unix)]
    #[test]
    fn the_flatpak_example_follows_links_and_parent_folders() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(base.join("far/sub")).unwrap();
        std::fs::create_dir(base.join("far/in")).unwrap();
        std::fs::create_dir(base.join("in")).unwrap();
        std::os::unix::fs::symlink(base.join("far/sub"), base.join("link")).unwrap();
        std::fs::write(base.join("file"), "").unwrap();
        let env = |key: &str| (key == "FLATPAK_ID").then(|| "ai.storyteller.vectorcraft".into());
        let hint = |folder: &str| {
            let given = Given { read_roots: vec![folder.to_owned()], ..Given::default() };
            example(Path::new("/app/bin/vectorcraft-cli"), env, &given, false, Path::new("/work/out"))
        };
        let path = |rest: &str| format!("{}/{rest}", base.display());
        let read = path("far/in");
        let words = [
            "flatpak",
            "run",
            &flatpak_folder(&read).unwrap(),
            "--filesystem=/work/out:create",
            "--command=vectorcraft-cli",
            "ai.storyteller.vectorcraft",
            "mcp",
            READ_ROOT,
            &read,
            WRITE_ROOT,
            "/work/out",
        ]
        .map(str::to_owned);
        assert_eq!(hint(&path("link/../in")), Ok(line(&words, Shell::HERE)));
        for refused in [path("missing/../in"), path("file"), "/".to_owned()] {
            let why = hint(&refused).unwrap_err();
            assert!(why.starts_with(&format!("Flatpak can't open `{refused}` to the tool.")), "{why}");
            let given = Given { read_roots: vec![refused.clone()], ..Given::default() };
            let error = given.roots(|| hint(&refused)).unwrap_err();
            assert_eq!(error.lines().nth(1), Some(why.as_str()));
        }
    }

    #[test]
    fn the_missing_folder_example_keeps_the_options_and_given_folders() {
        let cases: [(&[&str], bool, &str); _] = [
            (&[], false, "mcp"),
            (&[], true, "--safe-mode mcp"),
            (&["--headless"], false, "mcp --headless"),
            (&["--when-closed=error"], false, "mcp --when-closed error"),
            (&["--connect", "127.0.0.1:1"], false, "mcp --connect 127.0.0.1:1"),
            (&["--headless"], true, "--safe-mode mcp --headless"),
        ];
        let folders: [(&[&str], &str); _] = [
            (&[], "--automation-read-root DEFAULT --automation-write-root DEFAULT"),
            (
                &[READ_ROOT, "One", "--automation-read-root=Two"],
                "--automation-read-root One --automation-read-root Two --automation-write-root DEFAULT",
            ),
            (&[WRITE_ROOT, "Out"], "--automation-read-root DEFAULT --automation-write-root Out"),
        ];
        for (options, safe_mode, command) in cases {
            for (roots, expected) in folders {
                let given = Given::parse(&words(&[options, roots].concat())).unwrap();
                let error = given.roots(|| example(Path::new("vectorcraft-cli"), |_| None, &given, safe_mode, Path::new("DEFAULT"))).unwrap_err();
                assert_eq!(error.lines().nth(2), Some(format!("  vectorcraft-cli {command} {expected}").as_str()));
            }
        }
    }

    #[test]
    fn repeated_options_and_conflicting_modes_are_reported_first() {
        let cases: [(&[&str], &str); _] = [
            (&["--when-closed=error", "--when-closed"], "--when-closed was given twice"),
            (&["--connect", "127.0.0.1:1", "--connect"], "--connect was given twice"),
            (&["--headless", "--connect", "127.0.0.1:1"], "use either --connect or --headless"),
        ];
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let roots = [READ_ROOT, missing.to_str().unwrap(), WRITE_ROOT, missing.to_str().unwrap()];
        for (options, expected) in cases {
            assert_eq!(parse(&words(&[options, &roots].concat()), false, || false).unwrap_err(), expected);
        }
    }

    #[test]
    fn a_separate_value_cannot_start_with_a_dash() {
        for (flag, expected) in [
            ("--connect", "--connect needs an address".to_owned()),
            ("--when-closed", "--when-closed needs launch, headless or error".to_owned()),
            (READ_ROOT, format!("{READ_ROOT} needs a folder; use {READ_ROOT}=<dir> for a folder starting with '-'")),
            (WRITE_ROOT, format!("{WRITE_ROOT} needs a folder; use {WRITE_ROOT}=<dir> for a folder starting with '-'")),
        ] {
            assert_eq!(parse(&words(&[flag, "--headless"]), false, || false).unwrap_err(), expected);
        }
        let given = Given::parse(&words(&["--automation-read-root=-in", "--automation-write-root=-out"])).unwrap();
        assert_eq!(given.read_roots, ["-in"]);
        assert_eq!(given.write_roots, ["-out"]);
        let hint = example(Path::new("vectorcraft-cli"), |_| None, &given, false, Path::new("DEFAULT")).unwrap();
        assert_eq!(hint, "vectorcraft-cli mcp --automation-read-root=-in --automation-write-root=-out");
    }

    #[test]
    fn safe_mode_refuses_a_closed_app_choice() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap();
        let args = words(&["--when-closed", "headless", READ_ROOT, folder, WRITE_ROOT, folder]);
        assert!(parse(&args, true, || false).unwrap_err().starts_with("--when-closed is for the open window"));
    }

    #[cfg(unix)]
    #[test]
    fn the_example_uses_defaults_for_paths_that_are_not_unicode() {
        use std::os::unix::ffi::OsStringExt;

        let path = OsString::from_vec(vec![0xff]);
        let default = Path::new(&path);
        let given = Given::default();
        let expected = "vectorcraft-cli mcp --automation-read-root agent-files --automation-write-root agent-files";
        assert_eq!(example(Path::new(&path), |_| None, &given, false, default).unwrap(), expected);
        let env = |key: &str| match key {
            "APPIMAGE" => Some(path.clone()),
            "APPDIR" => Some("/tmp/.mount_Vector".into()),
            _ => None,
        };
        assert_eq!(example(Path::new("/tmp/.mount_Vector/bin/vectorcraft-cli"), env, &given, false, default).unwrap(), expected);
    }

    #[cfg(unix)]
    #[test]
    fn the_example_resolves_app_image_mount_links() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().join("mount");
        std::fs::create_dir(&mount).unwrap();
        let exe = mount.join("vectorcraft-cli");
        std::fs::File::create(&exe).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&mount, &link).unwrap();
        for (exe, appdir) in [(&exe, &link), (&link.join("vectorcraft-cli"), &mount)] {
            let env = |key: &str| match key {
                "APPIMAGE" => Some("VectorCraft.AppImage".into()),
                "APPDIR" => Some(appdir.as_os_str().to_owned()),
                _ => None,
            };
            let hint = example(exe, env, &Given::default(), false, Path::new("DEFAULT")).unwrap();
            assert_eq!(hint, "VectorCraft.AppImage --cli mcp --automation-read-root DEFAULT --automation-write-root DEFAULT");
        }
    }
}
