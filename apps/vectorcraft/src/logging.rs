//! The desktop app's logger: `craft_platform::logs` with VectorCraft's file names.
//!
//! `log::` records go to standard error and to `<settings dir>/logs/vectorcraft.log`, next to the
//! preferences (`prefs_path` in `main.rs`). Each start moves the previous log to
//! `vectorcraft.1.log` (and that one to `.2`). A start while another instance still writes
//! `vectorcraft.log` writes `vectorcraft-<pid>.log` instead and leaves the others alone. Runs
//! without preferences (`VECTORCRAFT_NO_PREFS`) log to standard error only.
//!
//! Levels: `info` for VectorCraft's own crates, `warn` for everything else. `RUST_LOG` replaces that
//! with env_logger-style directives: `debug`, `warn,vectorcraft_render=trace`, `wgpu_core=info`. A
//! directive ending in `*` matches every target that starts with it (`vectorcraft*=debug`).
//!
//! This is the desktop app's logger only. `vectorcraft-cli mcp` installs its own
//! (`vectorcraft_mcp::logging`, MCP `notifications/message`); the two never share a process.

use std::sync::OnceLock;

use craft::platform::logs::{self, AppLogger, LogNames};

pub use craft::platform::logs::timestamp;

/// VectorCraft's log file names: `vectorcraft.log`, `vectorcraft.1.log`, and the filter
/// `warn,vectorcraft*=info` when `RUST_LOG` is unset or blank.
pub const NAMES: LogNames = LogNames::new("vectorcraft");

/// The logger [`install`] installed, for [`hand_over`].
static INSTALLED: OnceLock<&'static AppLogger> = OnceLock::new();

/// Install the logger; `None` when another logger was installed first. Call
/// [`AppLogger::attach_dir`] once the settings directory is known, or [`AppLogger::stderr_only`]
/// when there is none.
pub fn install() -> Option<&'static AppLogger> {
    let logger = logs::install(NAMES)?;
    let _ = INSTALLED.set(logger);
    Some(logger)
}

/// Before the app starts again in this one's place (`gpu::restart`): the new instance moves this
/// run's log to `vectorcraft.1.log` instead of writing `vectorcraft-<pid>.log` beside it, which on
/// Windows, where it starts beside this one, it would otherwise do. No-op without a logger.
pub fn hand_over() {
    if let Some(logger) = INSTALLED.get() {
        hand_over_from(logger);
    }
}

/// [`hand_over`] for `logger`.
fn hand_over_from(logger: &AppLogger) {
    logger.hand_over();
}

/// Starting the app again after [`hand_over`] failed: lock `vectorcraft.log` again, so the next
/// start writes `vectorcraft-<pid>.log` instead of moving this run's live log away. No-op without
/// a logger.
pub fn take_back() {
    if let Some(logger) = INSTALLED.get() {
        take_back_from(logger);
    }
}

/// [`take_back`] for `logger`.
fn take_back_from(logger: &AppLogger) {
    if !logger.take_back() {
        log::warn!("another instance took the log over; the next start moves this run's log to vectorcraft.1.log");
    }
}

#[cfg(test)]
mod tests;
