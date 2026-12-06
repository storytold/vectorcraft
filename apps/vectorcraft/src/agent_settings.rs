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
/// ([`read_connect_agents`]).
pub const SETTINGS_FILE: &str = "agents.json";

/// The largest settings file read; the settings are a few short strings.
const MAX_SETTINGS_FILE: u64 = 64 * 1024;

/// The agent settings saved in `dir`; the defaults when nothing is saved or the file can't be read,
/// so neither the app nor the CLI fails over them. One bad value resets only itself.
pub fn read_settings(dir: &Path) -> AgentSettings {
    let Some(saved) = read_saved(dir) else { return AgentSettings::default() };
    let mut settings = AgentSettings::default();
    for (key, value) in saved {
        let Ok(Value::Object(mut one)) = serde_json::to_value(&settings) else { continue };
        if one.contains_key(&key) {
            one.insert(key, value);
            if let Ok(next) = serde_json::from_value(Value::Object(one)) {
                settings = next;
            }
        }
    }
    settings
}

/// The key of “Let AI agents use this window”: without the suite's `AI-MCP` flag, agents may use the open window.
const CONNECT_AGENTS: &str = "connectAgents";

/// “Let AI agents use this window” saved in `dir`: off by default and for a value that isn't true or false. A file
/// from before the setting with a usable Control Port (1 to 65535) reads as on, as PhotoCraft
/// migrates it; a saved value wins.
pub fn read_connect_agents(dir: &Path) -> bool {
    let Some(saved) = read_saved(dir) else { return false };
    match saved.get(CONNECT_AGENTS) {
        Some(value) => value.as_bool().unwrap_or(false),
        None => saved.get("controlPort").and_then(Value::as_u64).is_some_and(|port| (1..=65535).contains(&port)),
    }
}

/// The saved JSON object in `dir`; `None` when there is none or it can't be read.
fn read_saved(dir: &Path) -> Option<serde_json::Map<String, Value>> {
    let file = std::fs::File::open(dir.join(SETTINGS_FILE)).ok()?;
    let mut text = String::new();
    if file.take(MAX_SETTINGS_FILE + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_SETTINGS_FILE {
        return None;
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(saved)) => Some(saved),
        _ => None,
    }
}

/// Saves `settings` and “Let AI agents use this window” (`connect_agents`) in `dir` (created when missing), replacing the file in one step, so a
/// `vectorcraft-cli mcp` reading it at the same time sees the old or the new settings, never half.
// The desktop writes the settings; `vectorcraft-cli` includes this file and only reads them.
#[allow(dead_code)]
pub fn write_settings(dir: &Path, settings: &AgentSettings, connect_agents: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut value = serde_json::to_value(settings).map_err(std::io::Error::other)?;
    if let Some(o) = value.as_object_mut() {
        o.insert(CONNECT_AGENTS.into(), Value::Bool(connect_agents));
    }
    let text = serde_json::to_vec_pretty(&value).map_err(std::io::Error::other)?;
    let partial = dir.join(format!("{SETTINGS_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, dir.join(SETTINGS_FILE)).inspect_err(|_| {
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
        assert_eq!(read_settings(dir.path()), AgentSettings::default());
        let mut settings = AgentSettings::default();
        settings.read_root = "/in".into();
        settings.when_app_closed = WhenAppClosed::Headless;
        write_settings(dir.path(), &settings, true).unwrap();
        assert_eq!(read_settings(dir.path()), settings);
        assert!(read_connect_agents(dir.path()));
        std::fs::write(dir.path().join(SETTINGS_FILE), "not json").unwrap();
        assert_eq!(read_settings(dir.path()), AgentSettings::default());
        std::fs::write(dir.path().join(SETTINGS_FILE), r#"{"whenAppClosed": "error", "readRoot": 5, "unknown": true}"#).unwrap();
        let read = read_settings(dir.path());
        assert_eq!(read.when_app_closed, WhenAppClosed::Error);
        assert_eq!(read.read_root, "");
    }

    // “Let AI agents use this window” is off by default; a file from before it with a usable Control Port reads as
    // on, and a saved value wins over the port.
    #[test]
    fn connect_agents_is_off_by_default_and_migrates_a_saved_control_port() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!read_connect_agents(dir.path()));
        let file = dir.path().join(SETTINGS_FILE);
        std::fs::write(&file, r#"{"controlPort": 0}"#).unwrap();
        assert!(!read_connect_agents(dir.path()));
        std::fs::write(&file, r#"{"controlPort": 7979}"#).unwrap();
        assert!(read_connect_agents(dir.path()));
        std::fs::write(&file, r#"{"controlPort": 70000}"#).unwrap();
        assert!(!read_connect_agents(dir.path()), "not a usable port");
        std::fs::write(&file, r#"{"controlPort": 7979, "connectAgents": false}"#).unwrap();
        assert!(!read_connect_agents(dir.path()), "a saved choice wins");
    }
}
