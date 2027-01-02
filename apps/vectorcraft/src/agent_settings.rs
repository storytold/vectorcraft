//! The agent settings of Preferences › AI Integrations, in `agents.json` in the settings folder
//! (`prefs_dir.rs`). The desktop app writes them when they change (`prefs.agents`); `vectorcraft-cli`
//! (which shares this file) reads them on every tool call of plain `mcp`, for the closed-app choice
//! and the agent folders.

use std::io::Read as _;
use std::path::Path;

use craft::automation::agents::AgentSettings;
use serde_json::Value;

/// The file in the settings folder: `{"controlPort", "readRoot", "writeRoot", "whenAppClosed",
/// "allowAgentControl"}`, the framework's `AgentSettings`, and VectorCraft's `"connectAgents"`
/// ([`read_agents`]).
pub const SETTINGS_FILE: &str = "agents.json";

/// The file in the settings folder that holds only `"filesOutsideFolders"` ([`files_outside_folders`]): a window that
/// saves the other settings never writes it, so it can't undo what another window just saved there.
pub const FILE_ACCESS_FILE: &str = "agent-file-access.json";

/// The largest settings file read; the settings are a few short strings.
const MAX_SETTINGS_FILE: u64 = 64 * 1024;

/// The agent settings saved in `dir` and “Let AI agents use this window” (`connectAgents`), both
/// from one read of the file, so a save from another window between two reads can't mix them. The
/// defaults when nothing is saved or the file can't be read, so neither the app nor the CLI fails
/// over them; one bad value resets only itself. “Let AI agents use this window” is off unless it is
/// saved as true: off by default, for a file from before the setting and for a value that isn't
/// true or false.
pub fn read_agents(dir: &Path) -> (AgentSettings, bool) {
    let Some(saved) = read_saved(&dir.join(SETTINGS_FILE)) else { return (AgentSettings::default(), false) };
    let connect_agents = saved.get(CONNECT_AGENTS).and_then(Value::as_bool).unwrap_or(false);
    let mut settings = AgentSettings::default();
    for (key, value) in saved {
        let mut one = match serde_json::to_value(&settings) {
            Ok(Value::Object(one)) => one,
            Ok(_) => continue,
            Err(e) => {
                log::warn!("agent settings: couldn't read the current values while merging {key}: {e}");
                continue;
            }
        };
        if one.contains_key(&key) {
            one.insert(key, value);
            if let Ok(next) = serde_json::from_value(Value::Object(one)) {
                settings = next;
            }
        }
    }
    (settings, connect_agents)
}

/// The key of “Let AI agents use this window”: without the suite's `AI-MCP` flag, agents may use the open window.
const CONNECT_AGENTS: &str = "connectAgents";

/// The key of “Let agents use files outside their folders”.
const FILES_OUTSIDE_FOLDERS: &str = "filesOutsideFolders";

/// Whether “Let agents use files outside their folders” is on in `dir`: only when it is saved as true. A file that is
/// missing or can't be read, and any other value, count as off.
pub fn files_outside_folders(dir: &Path) -> bool {
    read_saved(&dir.join(FILE_ACCESS_FILE)).is_some_and(|saved| saved.get(FILES_OUTSIDE_FOLDERS) == Some(&Value::Bool(true)))
}

/// Whether “Let agents use files outside their folders” is on now in the settings folder of this computer. A run without
/// preferences (`VECTORCRAFT_NO_PREFS`) reads none.
pub fn any_file_is_on() -> bool {
    std::env::var_os("VECTORCRAFT_NO_PREFS").is_none() && crate::prefs_dir::prefs_dir().is_some_and(|dir| files_outside_folders(&dir))
}

/// The JSON object saved in `file`; `None` when there is none or it can't be read.
fn read_saved(file: &Path) -> Option<serde_json::Map<String, Value>> {
    let file = std::fs::File::open(file).ok()?;
    let mut text = String::new();
    if file.take(MAX_SETTINGS_FILE + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_SETTINGS_FILE {
        return None;
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(saved)) => Some(saved),
        _ => None,
    }
}

/// [`Follow`] for the agent settings and “Let AI agents use this window”: what `dir` holds now, and its
/// [`Follow::changed`].
// The desktop follows saves of other windows; `vectorcraft-cli` reads the file on every call.
#[allow(dead_code)]
pub fn read_and_follow(dir: &Path) -> ((AgentSettings, bool), impl Fn() -> Option<(AgentSettings, bool)> + use<>) {
    let follow = Follow::new(dir, SETTINGS_FILE, read_agents);
    (follow.last(), move || follow.changed())
}

/// What a settings file held at its last read, read again when another window saved it. The time stamp
/// is taken before the file is read, so a save in between is read on the next call.
#[allow(dead_code)]
pub struct Follow<T> {
    dir: std::path::PathBuf,
    file: &'static str,
    read: fn(&Path) -> T,
    seen: std::cell::RefCell<(Option<std::time::SystemTime>, T)>,
}

#[allow(dead_code)]
impl<T: Clone + PartialEq> Follow<T> {
    /// Follows `file` in `dir`, which `read` reads.
    pub fn new(dir: &Path, file: &'static str, read: fn(&Path) -> T) -> Self {
        let seen = std::cell::RefCell::new((Self::modified(dir, file), read(dir)));
        Self { dir: dir.to_path_buf(), file, read, seen }
    }

    fn modified(dir: &Path, file: &str) -> Option<std::time::SystemTime> {
        std::fs::metadata(dir.join(file)).and_then(|m| m.modified()).ok()
    }

    /// What the last read found.
    pub fn last(&self) -> T {
        self.seen.borrow().1.clone()
    }

    /// Reads the file now, for the window that has just saved it: what another window saved in between counts.
    pub fn read_again(&self) -> T {
        let stamp = Self::modified(&self.dir, self.file);
        let found = (self.read)(&self.dir);
        *self.seen.borrow_mut() = (stamp, found.clone());
        found
    }

    /// What the file holds when that changed since the last read, `None` otherwise.
    pub fn changed(&self) -> Option<T> {
        // A save shows as a new time stamp, so the file is read only then, not on every pass. On a file
        // system with coarse time stamps (1 s or 2 s), a second save within the same tick keeps the
        // stamp, also with the same length (a revoke that shortens a folder): while the file is younger
        // than a few such ticks, it is read and its settings compared on every call too.
        const COARSE_TICKS: std::time::Duration = std::time::Duration::from_secs(5);
        let stamp = Self::modified(&self.dir, self.file);
        // A time stamp in the future counts as young.
        let young = stamp.is_some_and(|at| !matches!(at.elapsed(), Ok(age) if age >= COARSE_TICKS));
        if stamp == self.seen.borrow().0 && !young {
            return None;
        }
        let last = self.last();
        Some(self.read_again()).filter(|found| *found != last)
    }
}

/// Saves `settings` and “Let AI agents use this window” (`connect_agents`) in `dir` (created when missing), replacing the file in one step, so a
/// `vectorcraft-cli mcp` reading it at the same time sees the old or the new settings, never half.
// The desktop writes the settings; `vectorcraft-cli` includes this file and only reads them.
#[allow(dead_code)]
pub fn write_settings(dir: &Path, settings: &AgentSettings, connect_agents: bool) -> std::io::Result<()> {
    let mut value = serde_json::to_value(settings).map_err(std::io::Error::other)?;
    if let Some(o) = value.as_object_mut() {
        o.insert(CONNECT_AGENTS.into(), Value::Bool(connect_agents));
    }
    write(dir, SETTINGS_FILE, &value)
}

/// Saves “Let agents use files outside their folders” in `dir`, as [`write_settings`] saves the others.
#[allow(dead_code)]
pub fn write_files_outside_folders(dir: &Path, on: bool) -> std::io::Result<()> {
    write(dir, FILE_ACCESS_FILE, &serde_json::json!({ FILES_OUTSIDE_FOLDERS: on }))
}

/// Replaces `file` in `dir` with `value` in one step.
#[allow(dead_code)]
fn write(dir: &Path, file: &str, value: &Value) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let partial = dir.join(format!("{file}.{}.tmp", std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, dir.join(file)).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::automation::agents::WhenAppClosed;

    // Settings saved by the app read back in the CLI, and a damaged file or value never fails it.
    #[test]
    fn saved_settings_read_back_and_bad_values_reset_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_agents(dir.path()), (AgentSettings::default(), false));
        let mut settings = AgentSettings::default();
        settings.read_root = "/in".into();
        settings.when_app_closed = WhenAppClosed::Headless;
        write_settings(dir.path(), &settings, true).unwrap();
        assert_eq!(read_agents(dir.path()), (settings, true));
        std::fs::write(dir.path().join(SETTINGS_FILE), "not json").unwrap();
        assert_eq!(read_agents(dir.path()), (AgentSettings::default(), false));
        std::fs::write(dir.path().join(SETTINGS_FILE), r#"{"whenAppClosed": "error", "readRoot": 5, "unknown": true}"#).unwrap();
        let (read, _) = read_agents(dir.path());
        assert_eq!(read.when_app_closed, WhenAppClosed::Error);
        assert_eq!(read.read_root, "");
    }

    // “Let AI agents use this window” is on only when saved as true: a file from before the setting
    // reads as off, whatever Control Port it saved.
    #[test]
    fn connect_agents_is_on_only_when_saved_as_true() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        for (text, on) in [
            (r#"{"controlPort": 7979}"#, false),
            (r#"{"controlPort": 7979, "connectAgents": "yes"}"#, false),
            (r#"{"controlPort": 0, "connectAgents": true}"#, true),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(read_agents(dir.path()).1, on, "{text}");
        }
    }

    // “Let agents use files outside their folders” is on only when saved as a plain true, in a file that can be read.
    #[test]
    fn files_outside_folders_is_on_only_when_saved_as_true() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!files_outside_folders(dir.path()), "no file");
        for (text, on) in [
            ("{}", false),
            (r#"{"filesOutsideFolders": 1}"#, false),
            (r#"{"filesOutsideFolders": "true"}"#, false),
            (r#"{"filesOutsideFolders": [true]}"#, false),
            (r#"{"filesOutsideFolders": true"#, false),
            (r#"{"filesOutsideFolders": true}"#, true),
        ] {
            std::fs::write(dir.path().join(FILE_ACCESS_FILE), text).unwrap();
            assert_eq!(files_outside_folders(dir.path()), on, "{text}");
        }
        std::fs::remove_file(dir.path().join(FILE_ACCESS_FILE)).unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), r#"{"filesOutsideFolders": true}"#).unwrap();
        assert!(!files_outside_folders(dir.path()), "the file of the other settings doesn't hold it");
    }

    // Each of “Let agents use files outside their folders” and the other settings is saved without writing the other.
    #[test]
    fn files_outside_folders_and_the_other_settings_are_saved_apart() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = AgentSettings::default();
        settings.read_root = "/in".into();
        write_settings(dir.path(), &settings, true).unwrap();
        assert!(!files_outside_folders(dir.path()));
        write_files_outside_folders(dir.path(), true).unwrap();
        assert_eq!(read_agents(dir.path()), (settings.clone(), true));
        settings.read_root = "/other".into();
        write_settings(dir.path(), &settings, true).unwrap();
        assert!(files_outside_folders(dir.path()));
    }

    // A window that turns the setting on follows what the file holds after its own save: off, when another window saved
    // that in between, or when it saves it later.
    #[test]
    fn a_window_that_saved_the_setting_sees_another_window_turn_it_off() {
        let dir = tempfile::tempdir().unwrap();
        let follow = Follow::new(dir.path(), FILE_ACCESS_FILE, files_outside_folders);
        write_files_outside_folders(dir.path(), true).unwrap();
        assert!(follow.read_again());
        assert_eq!(follow.changed(), None);
        write_files_outside_folders(dir.path(), false).unwrap();
        assert_eq!(follow.changed(), Some(false));
        write_files_outside_folders(dir.path(), true).unwrap();
        write_files_outside_folders(dir.path(), false).unwrap();
        assert!(!follow.read_again(), "another window's save came last");
    }

    // A revoke saved by another window right after a grant is read on the next call, also when the
    // file system gives both saves the same time stamp, with a longer file or one as long (the
    // revoke shortens the read folder by the character `false` adds); a call with no save between
    // reads nothing.
    #[test]
    fn a_revoke_saved_after_a_grant_is_read_again() {
        for revoked_root in ["/in/out", "/i"] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(SETTINGS_FILE);
            let mut settings = AgentSettings::default();
            settings.read_root = "/in".into();
            write_settings(dir.path(), &settings, true).unwrap();
            let ((_, granted), reload) = read_and_follow(dir.path());
            assert!(granted);
            assert!(reload().is_none());
            let granted_at = std::fs::metadata(&file).unwrap().modified().unwrap();
            settings.read_root = revoked_root.into();
            write_settings(dir.path(), &settings, false).unwrap();
            // As a file system with 1 s or 2 s time stamps would record it: within the grant's tick.
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(granted_at).unwrap();
            assert!(matches!(reload(), Some((_, false))), "{revoked_root}");
            assert!(reload().is_none(), "{revoked_root}");
        }
    }
}
