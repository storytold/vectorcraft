//! Parse the control flags and automation roots before starting any desktop services. A malformed
//! flag must not silently remove a root and leave the control channel with other folders than the
//! ones named, or leave the app running without the control channel that was asked for.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use craft::automation::args::{ControlOptions, OptionsError, Source, control_port};
use vectorcraft_engine::session_files::{FolderCommand, Program, SessionFiles};

pub struct AutomationArgs {
    pub read_roots: Vec<PathBuf>,
    pub write_roots: Vec<PathBuf>,
    read_given: bool,
    write_given: bool,
}

impl AutomationArgs {
    /// The roots the environment gives (`VECTORCRAFT_AUTOMATION_READ_ROOT` / `_WRITE_ROOT`), until
    /// the command line gives its own.
    pub fn new(read_root: Option<PathBuf>, write_root: Option<PathBuf>) -> Self {
        Self { read_roots: read_root.into_iter().collect(), write_roots: write_root.into_iter().collect(), read_given: false, write_given: false }
    }

    /// Returns whether this argument is a root flag. Each flag may be given more than once (#3546),
    /// in either spelling: the first replaces the environment's root of its kind, the others add
    /// folders.
    pub fn consume(&mut self, arg: &str, args: &mut impl Iterator<Item = String>) -> Result<bool, String> {
        let (flag, inline) = arg.split_once('=').map_or((arg, None), |(flag, value)| (flag, Some(value)));
        let (roots, given) = match flag {
            "--automation-read-root" => (&mut self.read_roots, &mut self.read_given),
            "--automation-write-root" => (&mut self.write_roots, &mut self.write_given),
            _ => return Ok(false),
        };
        let value = match inline {
            Some(value) => value.to_owned(),
            None => {
                let value = args.next().ok_or_else(|| format!("{flag} needs a folder"))?;
                if value.starts_with('-') {
                    return Err(format!("{flag} needs a folder; use {flag}=<dir> for a folder starting with '-'"));
                }
                value
            }
        };
        if value.is_empty() {
            return Err(format!("{flag} needs a non-empty folder"));
        }
        if !std::mem::replace(given, true) {
            roots.clear();
        }
        roots.push(value.into());
        Ok(true)
    }

    /// The files that control requests may use when the app listens on `port` ([`SessionFiles::new`]): `any_file` says
    /// whether “Let agents use files outside their folders” is on. `Err`, which the app prints instead of starting, when
    /// a kind of folder is missing or one isn't an existing folder.
    pub fn files(&self, port: u16, any_file: impl FnOnce() -> bool) -> Result<SessionFiles, String> {
        SessionFiles::new(&self.read_roots, &self.write_roots, any_file, |missing| {
            let folder = vectorcraft_ui_egui::agents::default_folder().unwrap_or_else(|| "agent-files".into());
            let exe = std::env::current_exe().unwrap_or_else(|_| "vectorcraft".into());
            needs_folders(missing, self.example(port, &exe, |key| std::env::var_os(key), &folder))
        })
    }

    /// A command line for this install with the folders given, and `default` for a missing kind. A folder whose name isn't
    /// Unicode has `�` for what can't be written. `Err` when a Flatpak can't be given one of the folders.
    fn example(&self, port: u16, exe: &Path, env: impl Fn(&str) -> Option<OsString>, default: &Path) -> Result<String, String> {
        let text = |folders: &[PathBuf]| folders.iter().map(|folder| folder.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let (read, write) = (text(&self.read_roots), text(&self.write_roots));
        let options = vec!["--control".to_owned(), port.to_string()];
        FolderCommand { program: Program::App, options, read: &read, write: &write }.line(exe, env, default)
    }
}

/// The message for a control port without its folders: what is `missing`, and `example`, a whole command line or why there
/// is none for the folders given.
fn needs_folders(missing: &str, example: Result<String, String>) -> String {
    let hint = example.map_or_else(
        |why| why,
        |line| format!("For example (make the folders first if they aren't there, and add your other options, such as --safe-mode):\n  {line}"),
    );
    format!(
        "--control (or VECTORCRAFT_CONTROL_PORT) needs --automation-read-root, a folder control requests may open files from, and --automation-write-root, a folder they may save files to: {missing}.\n\
         {hint}\n\
         Without either folder, --control works only while “Let agents use files outside their folders” is on in Preferences › AI Integrations: control requests can then open, change and replace any file that you can."
    )
}

/// `--control <port>`, `--control-token <token>` and `--control-token-file <file>`, each in either
/// spelling (`--control=<port>`) and given at most once.
#[derive(Default)]
pub struct ControlArg {
    options: ControlOptions,
}

impl ControlArg {
    /// What the command line gave, each value marked as a flag's, for
    /// [`ControlOptions::resolve`] to put over the environment.
    pub fn options(&self) -> ControlOptions {
        self.options.clone()
    }

    /// Returns whether this argument is one of the control flags. The next argument is the value
    /// whatever it is, so `--control --automation-read-root` reports the flag rather than reading
    /// it as a root.
    pub fn consume(&mut self, arg: &str, args: &mut impl Iterator<Item = String>) -> Result<bool, String> {
        let (flag, inline) = arg.split_once('=').map_or((arg, None), |(flag, value)| (flag, Some(value)));
        let given = match flag {
            "--control" => self.options.port.is_some(),
            "--control-token" => self.options.token.is_some(),
            "--control-token-file" => self.options.token_file.is_some(),
            _ => return Ok(false),
        };
        let value = match inline {
            Some(value) => value.to_owned(),
            None => args.next().ok_or_else(|| format!("a value is required for '{flag}' but none was supplied"))?,
        };
        if given {
            return Err(format!("the argument '{flag}' cannot be used multiple times"));
        }
        let options = &mut self.options;
        let from_flag = Some(Source::Flag);
        match flag {
            "--control" => {
                let not_a_port = || OptionsError::NotAPort { value: value.clone(), shown: "--control <PORT>".into() }.to_string();
                options.port = Some(control_port(&value).map_err(|_| not_a_port())?);
                options.sources.port = from_flag;
            }
            // A blank token or path would leave the channel open to anyone or name no file.
            _ if value.trim().is_empty() => return Err(format!("a value is required for '{flag}' but none was supplied")),
            "--control-token" => {
                options.token = Some(value);
                options.sources.token = from_flag;
            }
            _ => {
                options.token_file = Some(PathBuf::from(value));
                options.sources.token_file = from_flag;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use vectorcraft_engine::shell::{Shell, flatpak_folder};

    use super::*;

    #[test]
    fn roots_override_environment_and_add_up() {
        let mut roots = AutomationArgs::new(Some("environment".into()), Some("environment out".into()));
        let mut args = ["a folder".to_owned(), "drawing.svg".to_owned()].into_iter();
        assert!(roots.consume("--automation-read-root", &mut args).unwrap());
        assert!(roots.consume("--automation-write-root=out", &mut args).unwrap());
        assert!(!roots.consume("--in-window-menus", &mut args).unwrap());
        assert_eq!(roots.read_roots, [PathBuf::from("a folder")]);
        assert_eq!(roots.write_roots, [PathBuf::from("out")]);
        assert_eq!(args.next().as_deref(), Some("drawing.svg"));
        // #3546: a flag given again adds a folder, in either spelling.
        assert!(roots.consume("--automation-read-root=other", &mut args).unwrap());
        assert!(roots.consume("--automation-write-root", &mut ["out2".to_owned()].into_iter()).unwrap());
        assert_eq!(roots.read_roots, [PathBuf::from("a folder"), PathBuf::from("other")]);
        assert_eq!(roots.write_roots, [PathBuf::from("out"), PathBuf::from("out2")]);
        // A kind the command line leaves alone keeps the environment's root.
        let mut roots = AutomationArgs::new(Some("environment".into()), Some("environment out".into()));
        assert!(roots.consume("--automation-read-root=a", &mut std::iter::empty()).unwrap());
        assert_eq!(roots.write_roots, [PathBuf::from("environment out")]);
    }

    #[test]
    fn invalid_operands_preserve_environment_roots() {
        for flag in ["--automation-read-root", "--automation-write-root"] {
            for operand in [None, Some(""), Some("--version"), Some("--control"), Some("-folder")] {
                let mut roots = AutomationArgs::new(Some("read".into()), Some("write".into()));
                let mut args = operand.map(str::to_owned).into_iter();
                assert!(roots.consume(flag, &mut args).is_err(), "{flag} {operand:?}");
                assert_eq!(roots.read_roots, [PathBuf::from("read")]);
                assert_eq!(roots.write_roots, [PathBuf::from("write")]);
            }
            let mut roots = AutomationArgs::new(None, None);
            assert!(roots.consume(&format!("{flag}="), &mut std::iter::empty()).is_err());
            // A bad second folder is an error too, and keeps the first.
            assert!(roots.consume(&format!("{flag}=first"), &mut std::iter::empty()).unwrap());
            assert!(roots.consume(flag, &mut std::iter::empty()).is_err());
            assert_eq!([roots.read_roots.len(), roots.write_roots.len()].iter().sum::<usize>(), 1);
        }
    }

    #[test]
    fn explicit_dash_folder_and_relative_dash_folder_are_valid() {
        let mut roots = AutomationArgs::new(None, None);
        assert!(roots.consume("--automation-read-root=-folder", &mut std::iter::empty()).unwrap());
        assert!(roots.consume("--automation-write-root", &mut ["./-folder".to_owned()].into_iter()).unwrap());
        assert_eq!(roots.read_roots, [PathBuf::from("-folder")]);
        assert_eq!(roots.write_roots, [PathBuf::from("./-folder")]);
    }

    fn control(args: &[&str]) -> Result<ControlOptions, String> {
        let mut control = ControlArg::default();
        let mut args = args.iter().map(|a| a.to_string());
        while let Some(a) = args.next() {
            assert!(control.consume(&a, &mut args)?, "{a}");
        }
        Ok(control.options())
    }

    /// A control port needs a folder of both kinds, on the command line or from the environment. The setting for any file
    /// counts only without either.
    #[test]
    fn a_control_port_needs_both_folders() {
        let dir = Some(std::env::temp_dir());
        for (read, write, why) in [
            (None, None, "neither was given"),
            (dir.clone(), None, "--automation-write-root is missing"),
            (None, dir.clone(), "--automation-read-root is missing"),
        ] {
            let neither = read.is_none() && write.is_none();
            let args = AutomationArgs::new(read, write);
            let error = args.files(7979, || false).map(drop).unwrap_err();
            for part in ["--automation-read-root", "--automation-write-root", why, " --control 7979 ", "Preferences › AI Integrations"] {
                assert!(error.contains(part), "{part}: {error}");
            }
            assert_eq!(matches!(args.files(7979, || true), Ok(SessionFiles::Any)), neither, "{why}");
        }
        for on in [false, true] {
            let files = AutomationArgs::new(dir.clone(), dir.clone()).files(7979, || on);
            assert!(matches!(files, Ok(SessionFiles::Folders(roots)) if !roots.is_any_file()), "{on}");
        }
    }

    #[test]
    fn the_example_keeps_the_port_and_the_folder_given() {
        let args = AutomationArgs::new(Some("/work/in".into()), None);
        let line = args.example(7979, Path::new("/usr/bin/vectorcraft"), |_| None, Path::new("/work/agents")).unwrap();
        assert_eq!(line, "/usr/bin/vectorcraft --control 7979 --automation-read-root /work/in --automation-write-root /work/agents");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            let args = AutomationArgs::new(Some(OsString::from_vec(b"/work/\xff".to_vec()).into()), None);
            let line = args.example(7979, Path::new("/usr/bin/vectorcraft"), |_| None, Path::new("/work/agents")).unwrap();
            assert_eq!(line.matches("/work/agents").count(), 1, "the default folder does not replace the one given: {line}");
            assert!(line.contains("/work/\u{fffd}"), "{line}");
        }
    }

    /// In a Flatpak the example names a folder that Flatpak can open, and the message says why where there is none.
    #[cfg(unix)]
    #[test]
    fn the_flatpak_example_names_folders_that_flatpak_can_open() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(base.join("far/sub")).unwrap();
        std::fs::create_dir(base.join("far/in")).unwrap();
        std::fs::create_dir(base.join("in")).unwrap();
        std::os::unix::fs::symlink(base.join("far/sub"), base.join("link")).unwrap();
        std::fs::write(base.join("file"), "").unwrap();
        let env = |key: &str| (key == "FLATPAK_ID").then(|| "ai.storyteller.vectorcraft".into());
        let example = |folder: PathBuf| {
            let args = AutomationArgs::new(Some(folder), None);
            args.example(7979, Path::new("/app/bin/vectorcraft"), env, Path::new("/work/out"))
        };
        let read = base.join("far/in").to_str().unwrap().to_owned();
        let words = [
            "flatpak",
            "run",
            &flatpak_folder(&read).unwrap(),
            "--filesystem=/work/out:create",
            "ai.storyteller.vectorcraft",
            "--control",
            "7979",
            "--automation-read-root",
            &read,
            "--automation-write-root",
            "/work/out",
        ]
        .map(str::to_owned);
        assert_eq!(example(base.join("link/../in")), Ok(Shell::HERE.line(&words)));
        for refused in [base.join("missing/../in"), base.join("file"), PathBuf::from("/")] {
            let why = example(refused.clone()).unwrap_err();
            assert!(why.starts_with(&format!("Flatpak can't open `{}` to the app.", refused.display())), "{why}");
            let error = needs_folders("--automation-write-root is missing", Err(why.clone()));
            assert_eq!(error.lines().nth(1), Some(why.as_str()));
        }
    }

    #[test]
    fn a_control_flag_takes_the_next_argument_whatever_it_is() {
        assert!(control(&["--control"]).is_err(), "a flag with no value");
        let err = control(&["--control", "--automation-read-root"]).unwrap_err();
        assert!(err.contains("--automation-read-root"), "the next argument is the port, not a root flag: {err}");
        for bad in ["abc", "70000", "-1", ""] {
            assert!(control(&["--control", bad]).is_err(), "{bad}");
            assert!(control(&[&format!("--control={bad}")]).is_err(), "{bad}");
        }
        for twice in [
            ["--control", "7979", "--control=7980"],
            ["--control-token", "a", "--control-token=b"],
            ["--control-token-file", "a", "--control-token-file=b"],
        ] {
            assert!(control(&twice).is_err(), "{twice:?}");
        }
        assert!(control(&["--control-token="]).is_err(), "an empty token");
        let port = control(&["--control", "7979"]).unwrap();
        assert_eq!(port, control(&["--control=7979"]).unwrap(), "both spellings agree");
        assert_eq!((port.port, port.sources.port), (Some(7979), Some(Source::Flag)));
        assert_eq!(control(&["--control=0"]).unwrap().port, Some(0), "port 0 picks a free port");
        let secret = control(&["--control-token", "--odd", "--control-token-file=key.txt"]).unwrap();
        assert_eq!((secret.token.as_deref(), secret.token_file), (Some("--odd"), Some(PathBuf::from("key.txt"))));
    }

    #[test]
    fn other_arguments_are_not_control() {
        let mut control = ControlArg::default();
        let mut args = ["7979".to_owned()].into_iter();
        for other in ["--controls", "--control-port", "drawing.svg", "--in-window-menus"] {
            assert!(!control.consume(other, &mut args).unwrap(), "{other}");
        }
        assert_eq!(args.next().as_deref(), Some("7979"));
        assert_eq!(control.options(), ControlOptions::default());
        for token_flag in ["--control-token", "--control-token-file"] {
            assert!(ControlArg::default().consume(token_flag, &mut ["x".to_owned()].into_iter()).unwrap(), "{token_flag}");
        }
    }
}
