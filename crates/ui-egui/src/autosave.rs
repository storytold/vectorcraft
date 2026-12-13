//! Preferences → File Handling → Files → Save Changes to File Automatically: while it is on, the
//! desktop app saves the document in front to its own file every
//! `saveToFileInterval` minutes when it has unsaved changes, through the same path as File → Save
//! ([`io::save::save_current`]), so the file's comparison with what is on disk, background save
//! and the status bar all work as they do for a save the user asks for.
//!
//! Only a save that can't ask anything is made: the document has a file, is a native
//! `.vectorcraft` document saved in the format it was read in (not converted from an older
//! version, not restored by Data Recovery), and nothing is under way that the save would cut into
//! (a drag, an undo group, a dialog, a Close or Quit, an action recording, a plug-in run, another
//! save of the same document). A round that finds the app busy tries again a second later. The
//! one question a save can still ask is the one File → Save asks too: whether to replace a file
//! another app changed since VectorCraft read or wrote it. Data Recovery's copies are made as
//! before, whatever this preference says. The web version saves by downloading, so it makes no
//! automatic saves.

use serde_json::json;

use crate::VectorcraftApp;
use crate::io;

/// The automatic saves' timer.
#[derive(Default)]
pub struct Timer {
    /// When the interval last started (app time, s).
    last: Option<f64>,
}

/// The native format's id ([`vectorcraft_engine::cmd::fileio`]): the only one saved automatically,
/// since it keeps everything the document holds.
const NATIVE: &str = "vectorcraft";

/// How long a round that found the app busy waits before it looks again (s).
const RETRY: f64 = 1.0;

/// Each frame (`now`: app time in seconds): saves the document in front when the interval has
/// passed and it can be saved without asking → in how many seconds the timer wants the next frame
/// (none while the preference is off).
pub fn frame(app: &mut VectorcraftApp, now: f64) -> Option<f64> {
    if !app.session.prefs.save_to_file_automatically || io::save::is_web(app) {
        app.autosave.last = None;
        return None;
    }
    let interval = f64::from(app.session.prefs.save_to_file_interval.max(1)) * 60.0;
    let last = match app.autosave.last {
        Some(t) if now >= t => t,
        // Turned on just now, or a clock that went back: the interval starts now.
        _ => {
            app.autosave.last = Some(now);
            return Some(interval);
        }
    };
    let due = last + interval - now;
    if due > 0.0 {
        return Some(due);
    }
    if busy(app) {
        return Some(RETRY);
    }
    app.autosave.last = Some(now);
    save_front(app);
    Some(interval)
}

/// Whether something under way would be cut into by a save now.
fn busy(app: &VectorcraftApp) -> bool {
    app.closing.is_some()
        || app.ui.recording.is_some()
        || app.session.plugin_calls_open()
        || app.dialog_has_keys()
        || app.session.active().is_some_and(|st| st.interaction.is_some() || st.undo_group.is_some())
}

/// Whether the document in front has unsaved changes and a file it can be saved to without
/// asking where or how.
fn saves_quietly(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        st.is_dirty()
            && st.path.is_some()
            && st.format == NATIVE
            && !st.converted
            && !st.recovered
            && !app.background.busy_with(st.uid)
            && !io::save::checking(app, st.uid)
    })
}

/// Saves the document in front as File → Save does, when [`saves_quietly`] allows it → whether a
/// save started. A failure is shown in the status bar; the next round tries again.
pub(crate) fn save_front(app: &mut VectorcraftApp) -> bool {
    if !saves_quietly(app) {
        return false;
    }
    let title = app.session.active().map(|st| st.title()).unwrap_or_default();
    match io::save::save_current(app, &json!({})) {
        Ok(_) => true,
        Err(e) => {
            let line = format!("Couldn't save {title} automatically: {e}");
            log::warn!("vectorcraft: {line}");
            app.status(line);
            false
        }
    }
}
