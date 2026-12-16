//! Preferences → File Handling → Saving → Save Changes to File Automatically: while it is on, the
//! desktop app saves the document in front to its own file every
//! `saveToFileInterval` minutes when it has unsaved changes, through the same path as File → Save
//! ([`io::save::save_in_place_unasked`]), so the file's comparison with what is on disk,
//! background save and the status bar all work as they do for a save the user asks for.
//!
//! Only a save that can't ask anything is made: the document has a file, is a native
//! `.vectorcraft` document saved in the format it was read in (not converted from an older
//! version, not restored by Data Recovery), and nothing is under way that the save would cut into
//! (a drag or another uncommitted preview, an undo group, a dialog, a Close or Quit, an action
//! recording, a plug-in run, another save or file comparison of the same document); text being
//! typed is saved, as by File → Save. A round that finds the app busy tries again a second later.
//! The one question a save can still ask is the one File → Save asks too: whether to replace a file
//! another app changed since VectorCraft read or wrote it. A location that refuses the write is
//! reported as any failed save is, without File → Save's Save As offer. While the file of a save
//! started here is compared, anything that would make the save wait (another document in front, a
//! Close or Quit, a dialog or file picker, a recording, script, plug-in run or undo group) cancels
//! it instead, as does turning the preference off: an automatic save never changes the document
//! in front, and never writes on a comparison made before the wait. Other documents are still
//! saved automatically meanwhile. Data Recovery's copies are made as
//! before, whatever this preference says. The web version saves by downloading, so it makes no
//! automatic saves.

use crate::VectorcraftApp;
use crate::io;

/// The automatic saves' timer.
#[derive(Default)]
pub struct Timer {
    /// When the interval last started (app time, s).
    last: Option<f64>,
    /// The documents (uids) whose save this timer started and whose files are still being compared.
    started: Vec<u64>,
}

/// Whether document `uid`'s automatic save waits for the comparison of its file. Each document's
/// save is tracked on its own, so another document's automatic save can go on meanwhile.
pub(crate) fn started(app: &VectorcraftApp, uid: u64) -> bool {
    app.autosave.started.contains(&uid) && io::save::checking(app, uid)
}

/// A save the user or an agent asks for takes document `uid` over: its pending automatic save is
/// cancelled and the document is no longer the timer's, so the new save's comparison is never
/// taken for an automatic one.
pub(crate) fn hand_over(app: &mut VectorcraftApp, uid: u64) {
    if started(app, uid) {
        io::save::cancel_unasked(app, uid);
    }
    app.autosave.started.retain(|u| *u != uid);
}

/// Whether document `uid`'s automatic save, started while nothing was under way, has been
/// overtaken since: the preference is off, agents can control the window, another document is in front, or a drag, recording, undo group, plug-in run, script,
/// dialog, file picker, Close or Quit has begun. The save flow holds such a save ([`io::save`]) and
/// the next [`frame`] cancels it, so it never resumes on a comparison of the file that has gone stale.
pub(crate) fn overtaken(app: &VectorcraftApp, uid: u64) -> bool {
    !app.session.prefs.save_to_file_automatically
        || agents_can_act(app)
        || app.session.active().map(|d| d.uid) != Some(uid)
        || app.ui.recording.is_some()
        || app.closing.is_some()
        || app.dialog_has_keys()
        || app.file_dialog_open()
        || app.session.script_running()
        || crate::plugin_runs::any_running(app)
        || app
            .session
            .documents()
            .iter()
            .any(|d| d.uid == uid && (d.undo_group.is_some() || d.interaction.as_ref().is_some_and(|it| it.label != "Typing")))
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
    let pending = std::mem::take(&mut app.autosave.started);
    for uid in pending {
        if !io::save::checking(app, uid) {
            continue;
        }
        if overtaken(app, uid) {
            // Turned off, or overtaken: nothing is written. A Close or Quit's Save answer starts a
            // save of its own, and the next round compares the file again.
            io::save::cancel_unasked(app, uid);
        } else {
            app.autosave.started.push(uid);
        }
    }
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

/// Whether something under way would be cut into by a save now. Typing (the Type tool's open
/// interaction) is not: File → Save saves it too.
fn busy(app: &VectorcraftApp) -> bool {
    agents_can_act(app)
        || app.closing.is_some()
        || app.ui.recording.is_some()
        || app.session.plugin_calls_open()
        || crate::plugin_runs::any_running(app)
        || app.dialog_has_keys()
        || app.file_dialog_open()
        || app.session.script_running()
        || app.session.active().is_some_and(|st| {
            st.interaction.as_ref().is_some_and(|it| it.label != "Typing")
                || st.undo_group.is_some()
                || app.background.busy_with(st.uid)
                || io::save::checking(app, st.uid)
        })
}

/// Whether agents can control this window (the control channel is open). Automatic saves pause
/// then: a save the timer starts runs with the window's own file access, not inside the agent
/// folders, so it could write an agent's edits, or let an agent answer the changed-on-disk question,
/// where the agent may not save. Saves the user or an agent asks for are unchanged.
fn agents_can_act(app: &VectorcraftApp) -> bool {
    app.channel.is_some()
}

/// Whether the document in front has unsaved changes and a file it can be saved to without
/// asking where or how.
fn saves_quietly(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.is_dirty() && st.path.is_some() && st.format == NATIVE && !st.converted && !st.recovered)
}

/// Saves the document in front as File → Save does, when [`saves_quietly`] allows it → whether a
/// save started. A failure is shown in the status bar; the next round tries again.
pub(crate) fn save_front(app: &mut VectorcraftApp) -> bool {
    if !saves_quietly(app) {
        return false;
    }
    let (uid, title) = app.session.active().map(|st| (st.uid, st.title())).unwrap_or_default();
    match io::save::save_in_place_unasked(app) {
        Ok(_) => {
            if io::save::checking(app, uid) {
                app.autosave.started.push(uid);
            }
            true
        }
        Err(e) => {
            let line = format!("Couldn't save {title} automatically: {e}");
            log::warn!("vectorcraft: {line}");
            app.status(line);
            false
        }
    }
}
