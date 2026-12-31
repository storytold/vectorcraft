//! The one rule for which files automation may use when it is started from a command line: `vectorcraft-cli mcp` and
//! `vectorcraft --control`. Both need a folder to read from and one to write to. Without either, they start only while a
//! person has “Let agents use files outside their folders” on.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use crate::file_access::AutomationRoots;
use crate::shell::{Shell, flatpak_folder, flatpak_path};

/// The flag that names a folder automation may open files from.
pub const READ_ROOT: &str = "--automation-read-root";
/// The flag that names a folder automation may save files to.
pub const WRITE_ROOT: &str = "--automation-write-root";

/// The files automation may use.
#[derive(Debug)]
pub enum SessionFiles {
    /// Those in the folders given, to open files from and to save them to; both kinds have at least one.
    Folders(Arc<AutomationRoots>),
    /// Any file, as long as “Let agents use files outside their folders” is on: no folder was given. The setting was on
    /// when the caller of [`Self::new`] looked; `mcp --connect` leaves that to the app it connects to, which can also
    /// answer with its own folders.
    Any,
}

impl SessionFiles {
    /// The files for the folders `read` and `write`. `any_file` says whether the setting is on; it is asked only when no
    /// folder is given at all. `Err` when a kind has no folder, with the text `missing` makes of what is missing, or when
    /// one isn't an existing folder.
    pub fn new<P: AsRef<Path>>(
        read: &[P],
        write: &[P],
        any_file: impl FnOnce() -> bool,
        missing: impl FnOnce(&'static str) -> String,
    ) -> Result<Self, String> {
        let why = match (read.is_empty(), write.is_empty()) {
            (false, false) => {
                let [read, write] = [read, write].map(|folders| folders.iter().map(AsRef::as_ref).collect::<Vec<&Path>>());
                return Ok(Self::Folders(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none)));
            }
            (true, true) if any_file() => return Ok(Self::Any),
            (true, true) => "neither was given",
            (true, false) => "--automation-read-root is missing",
            (false, true) => "--automation-write-root is missing",
        };
        Err(missing(why))
    }
}

/// The programs of an install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// The desktop app, `vectorcraft`.
    App,
    /// The command-line tool, `vectorcraft-cli`.
    Cli,
}

/// A command that starts a program of this install with folders for automation.
pub struct FolderCommand<'a> {
    /// The program it starts.
    pub program: Program,
    /// The options and subcommand before the folders.
    pub options: Vec<String>,
    /// The folders given to read from; the default folder takes the place of none.
    pub read: &'a [String],
    /// The folders given to write to; the default folder takes the place of none.
    pub write: &'a [String],
}

impl FolderCommand<'_> {
    /// The command line for the shells of this platform, as the program at `exe` with the environment `env` was started:
    /// from a Flatpak, an AppImage or its own path. `default` stands for a kind without a folder. `Err` says why a Flatpak
    /// can't be given one of the folders.
    pub fn line(self, exe: &Path, env: impl Fn(&str) -> Option<OsString>, default: &Path) -> Result<String, String> {
        let env = |key: &str| env(key).filter(|value| !value.is_empty());
        let resolved = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // Child processes inherit these variables, so check where this program runs.
        let flatpak = env("FLATPAK_ID").filter(|_| exe.starts_with("/app")).and_then(|id| id.into_string().ok());
        let image = env("APPIMAGE").filter(|_| env("APPDIR").is_some_and(|mount| resolved(exe).starts_with(resolved(Path::new(&mount)))));
        let default = [default.to_str().unwrap_or("agent-files").to_owned()];
        let folders = [self.read, self.write].map(|roots| if roots.is_empty() { default.as_slice() } else { roots });
        let program = self.program;
        let named = |roots: &[String]| roots.iter().map(|folder| flatpak_name(folder, program)).collect::<Result<Vec<_>, _>>();
        let flatpak_folders = if flatpak.is_some() { Some([named(folders[0])?, named(folders[1])?]) } else { None };
        let [read, write] = flatpak_folders.as_ref().map_or(folders, |roots| roots.each_ref().map(Vec::as_slice));
        let cli = program == Program::Cli;
        let name = if cli { "vectorcraft-cli" } else { "vectorcraft" };
        let mut words: Vec<String> = match (flatpak, image) {
            (Some(id), _) => {
                let mut words = vec!["flatpak".into(), "run".into()];
                let mut seen = std::collections::BTreeSet::new();
                words.extend(read.iter().chain(write).filter(|folder| seen.insert(*folder)).filter_map(|folder| flatpak_folder(folder)));
                words.extend(cli.then(|| format!("--command={name}")));
                words.push(id);
                words
            }
            (None, Some(image)) => match image.to_str() {
                Some(image) => std::iter::once(image.to_owned()).chain(cli.then(|| "--cli".into())).collect(),
                None => vec![name.into()],
            },
            (None, None) => vec![exe.to_str().unwrap_or(name).to_owned()],
        };
        words.extend(self.options);
        for (flag, folders) in [(READ_ROOT, read), (WRITE_ROOT, write)] {
            for folder in folders {
                if folder.starts_with('-') {
                    words.push(format!("{flag}={folder}"));
                } else {
                    words.extend([flag.into(), folder.clone()]);
                }
            }
        }
        Ok(Shell::HERE.line(&words))
    }
}

/// `folder` as the command for a Flatpak names it. `Err` says why Flatpak can't open it to `program`.
fn flatpak_name(folder: &str, program: Program) -> Result<String, String> {
    flatpak_path(Path::new(folder)).and_then(|path| path.into_os_string().into_string().ok()).ok_or_else(|| {
        let program = match program {
            Program::App => "app",
            Program::Cli => "tool",
        };
        format!("Flatpak can't open `{folder}` to the {program}. Give the path of a folder, without `..` if it isn't there yet; it can't be `/`.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The setting is asked only when no folder is given, and stands for folders only then.
    #[test]
    fn the_setting_counts_only_without_any_folder() {
        let dir = std::env::temp_dir();
        let folder = [dir.as_path()];
        let files = |read: &[&Path], write: &[&Path], on: bool| {
            let asked = std::cell::Cell::new(false);
            let ask = || {
                asked.set(true);
                on
            };
            (SessionFiles::new(read, write, ask, str::to_owned), asked.get())
        };
        assert!(matches!(files(&[], &[], true), (Ok(SessionFiles::Any), true)));
        for on in [false, true] {
            let none: &[&Path] = &[];
            for (read, write, why) in
                [(&folder[..], none, "--automation-write-root is missing"), (none, &folder[..], "--automation-read-root is missing")]
            {
                let (refused, asked) = files(read, write, on);
                assert_eq!((refused.err().as_deref(), asked), (Some(why), false));
            }
            let (given, asked) = files(&folder, &folder, on);
            assert!(matches!(given, Ok(SessionFiles::Folders(roots)) if !roots.is_any_file()) && !asked);
        }
        assert_eq!(files(&[], &[], false).0.err().as_deref(), Some("neither was given"));
        let missing = dir.join(format!("vc-session-files-missing-{}", std::process::id()));
        assert!(files(&folder, &[&missing], true).0.is_err_and(|e| e.contains("cannot open the automation write root")));
    }

    /// The command starts the app as this install does.
    #[test]
    fn the_command_for_the_app_fits_the_install() {
        let line = |exe: &str, vars: &[(&str, &str)]| {
            let env = |key: &str| vars.iter().find(|(name, _)| *name == key).map(|(_, value)| OsString::from(value));
            let read = ["/work/in".to_owned()];
            let command = FolderCommand { program: Program::App, options: vec!["--control".into(), "7979".into()], read: &read, write: &[] };
            command.line(Path::new(exe), env, Path::new("/work/out")).unwrap()
        };
        let folders = "--control 7979 --automation-read-root /work/in --automation-write-root /work/out";
        assert_eq!(line("/usr/bin/vectorcraft", &[]), format!("/usr/bin/vectorcraft {folders}"));
        #[cfg(unix)]
        assert_eq!(
            line("/app/bin/vectorcraft", &[("FLATPAK_ID", "ai.storyteller.vectorcraft")]),
            format!("flatpak run --filesystem=/work/in:create --filesystem=/work/out:create ai.storyteller.vectorcraft {folders}")
        );
        let image = [("APPIMAGE", "/home/ann/VectorCraft.AppImage"), ("APPDIR", "/tmp/.mount_Vector")];
        assert_eq!(line("/tmp/.mount_Vector/usr/bin/vectorcraft", &image), format!("/home/ann/VectorCraft.AppImage {folders}"));
    }
}
