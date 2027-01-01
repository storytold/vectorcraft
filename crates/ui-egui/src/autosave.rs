//! Preferences → File Handling → Saving → Save Changes to File Automatically: while it is on, the
//! desktop app saves the document in front to its own file every
//! `saveToFileInterval` minutes when it has unsaved changes, through the same path as File → Save
//! ([`io::save::save_in_place_unasked`]), so the file's comparison with what is on disk,
//! background save and the status bar all work as they do for a save the user asks for.
//!
//! Only a save that can't ask anything is made: the document has a file, is a native
//! `.vectorcraft` document saved in the format it was read in (not converted from an older
//! version, not restored by Data Recovery, not a mail attachment's temporary copy), and nothing is under way that the save would cut into
//! (a drag or another uncommitted preview, an undo group, a dialog, a Close or Quit, an action
//! recording, a plug-in run, another save or file comparison of the same document); text being
//! typed is saved, as by File → Save. A round that finds the app busy tries again a second later.
//! The one question a save can still ask is the one File → Save asks too: whether to replace a file
//! another app changed since VectorCraft read or wrote it. Once that question is canceled, for an
//! automatic save or for File → Save, the document is not saved automatically while the file stays
//! the version it was asked about; a newer change to the file is asked about again. A location
//! that refuses the write is reported once, as any failed save is but without File → Save's Save As
//! offer, and that document is not saved automatically to that file again until a save the user or
//! an agent asks for writes that file, or File → Save or a save panel starts a save of it. A round waits
//! while an agent's request runs, and says so once on the status bar. While the file of a save
//! started here is compared, anything that would make the save wait (another document in front, a
//! Close or Quit, a dialog or file picker, a recording, script, plug-in run or undo group) cancels
//! it instead, as does turning the preference off: an automatic save never changes the document
//! in front, and never writes on a comparison made before the wait. Other documents are still
//! saved automatically meanwhile. Data Recovery's copies are made as
//! before, whatever this preference says. The web version saves by downloading, so it makes no
//! automatic saves.

use std::path::{Path, PathBuf};

use craft::platform::watch::FileStamp;
use vectorcraft_engine::cmd::fileio;

use crate::VectorcraftApp;
use crate::io;

/// The automatic saves' timer.
#[derive(Default)]
pub struct Timer {
    /// When the interval last started (app time, s).
    last: Option<f64>,
    /// The documents (uids) whose save this timer started and whose files are still being compared.
    started: Vec<u64>,
    /// The documents (uids) whose automatic save has started and not yet ended, written or not.
    saving: Vec<u64>,
    /// The documents and files whose automatic save was refused: reported once, and not saved
    /// automatically again until a save the user asks for.
    refused: Vec<(u64, String)>,
    /// The documents whose changed-on-disk question was canceled, with the file and its stamp when
    /// asked: not saved automatically while the file stays that version ([`declined`]).
    declined: Vec<(u64, PathBuf, FileStamp)>,
    /// A round was put off for an agent's request, and the status bar said so.
    waited_for_agent: bool,
    /// The timer's own save is starting: it is not a save the user asked for ([`hand_over`]).
    starting: bool,
}

/// Whether document `uid`'s automatic save waits for the comparison of its file. Each document's
/// save is tracked on its own, so another document's automatic save can go on meanwhile.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn started(app: &VectorcraftApp, uid: u64) -> bool {
    app.autosave.started.contains(&uid) && io::save::checking(app, uid)
}

/// Whether document `uid`'s automatic save has started and not yet ended.
pub(crate) fn saving(app: &VectorcraftApp, uid: u64) -> bool {
    app.autosave.saving.contains(&uid)
}

/// Whether the save that starts now is the timer's own.
pub(crate) fn starts(app: &VectorcraftApp) -> bool {
    app.autosave.starting
}

/// Document `uid`'s save compares its file again, because another version is there than the one it compared first. What
/// would have canceled its automatic save then, if it is one, cancels it now too ([`overtaken`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn compares_again(app: &mut VectorcraftApp, uid: u64) {
    if saving(app, uid) && !app.autosave.started.contains(&uid) {
        app.autosave.started.push(uid);
    }
}

/// Document `uid`'s save was canceled before it wrote: its automatic save, if it was one, has ended. A later save
/// is not taken for it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn flow_ended(app: &mut VectorcraftApp, uid: u64) {
    app.autosave.saving.retain(|u| *u != uid);
}

/// A save the user or an agent asks for takes document `uid` over: its pending automatic save is
/// cancelled and the document is no longer the timer's, so the new save's comparison is never
/// taken for an automatic one, and a document whose automatic save was refused is saved
/// automatically again.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn hand_over(app: &mut VectorcraftApp, uid: u64) {
    if app.autosave.starting {
        return;
    }
    if started(app, uid) {
        io::save::cancel_unasked(app, uid);
    }
    let timer = &mut app.autosave;
    timer.started.retain(|u| *u != uid);
    timer.saving.retain(|u| *u != uid);
    timer.refused.retain(|(u, _)| *u != uid);
}

/// The save of document `uid` to `path` ended, with `failure` when it wrote nothing → whether the
/// failure is left unreported: an automatic save that was refused before, for this document and
/// file, says nothing again, and the timer skips the document until a save the user asks for. A file
/// that a canceled save or export can still replace refuses the automatic save only until that write
/// ends ([`fileio::UNENDED_WRITE`]): the status bar alone says so, and the next round tries again.
pub(crate) fn save_ended(app: &mut VectorcraftApp, uid: u64, path: &str, failure: Option<&str>) -> bool {
    let timer = &mut app.autosave;
    let automatic = timer.saving.contains(&uid);
    timer.saving.retain(|u| *u != uid);
    let Some(reason) = failure.filter(|_| automatic) else { return false };
    if reason.contains(fileio::UNENDED_WRITE) {
        let title = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.title()).unwrap_or_default();
        show_failure(app, &title, reason);
        return true;
    }
    let refused = (uid, path.to_string());
    if timer.refused.contains(&refused) {
        return true;
    }
    timer.refused.push(refused);
    false
}

/// Says in the status bar why the document `title` was not saved automatically.
fn show_failure(app: &mut VectorcraftApp, title: &str, reason: &str) {
    let line = crate::i18n::fmt("Couldn't save {title} automatically: {error}", &[("title", title), ("error", reason)]);
    log::warn!("vectorcraft: {line}");
    app.status(line);
}

/// A save of document `uid` wrote the file at `path`: when its automatic save to that file was
/// refused, the document is saved automatically to it again. Every save that the app's save plan
/// writes ends here, so this covers the ones that do not start through [`hand_over`]: an agent's
/// `file.save`, a save to a given path, and the saves of Close, Quit and Package. A copy written to
/// another file leaves the refusal in place. The engine's `document.save` ends at
/// [`io::save::engine_saves`].
pub(crate) fn save_written(app: &mut VectorcraftApp, uid: u64, path: &str) {
    app.autosave.refused.retain(|(u, f)| *u != uid || !same_file(f, path));
}

/// Whether `a` and `b` name the same file, also through a relative path, `..` or a link.
#[cfg(not(target_arch = "wasm32"))]
fn same_file(a: &str, b: &str) -> bool {
    io::save::same_file(Path::new(a), Path::new(b))
}

/// The web version makes no automatic saves, so it refuses none.
#[cfg(target_arch = "wasm32")]
fn same_file(a: &str, b: &str) -> bool {
    a == b
}

/// The changed-on-disk question about document `uid`'s file at `path` was canceled, asked when the
/// file had `stamp`: the save ended without writing, and the document is not saved automatically
/// while the file keeps that stamp. A file that could not be stamped is not remembered.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn declined(app: &mut VectorcraftApp, uid: u64, path: &Path, stamp: Option<FileStamp>) {
    let timer = &mut app.autosave;
    timer.saving.retain(|u| *u != uid);
    timer.declined.retain(|(u, ..)| *u != uid);
    if let Some(stamp) = stamp {
        timer.declined.push((uid, path.to_path_buf(), stamp));
    }
}

/// Whether document `uid`'s file at `path` is still the version whose changed-on-disk question
/// was canceled ([`declined`]): the same stamp, or one whose change time alone differs, as when
/// the file's permissions or tags change. A file that keeps its length and modification time
/// counts as the same version; File → Save still compares its bytes.
fn still_declined(app: &VectorcraftApp, uid: u64, path: &str) -> bool {
    let path = Path::new(path);
    app.autosave
        .declined
        .iter()
        .any(|(u, p, stamp)| *u == uid && p == path && FileStamp::at(path).is_some_and(|now| now == *stamp || stamp.metadata_only_change(now)))
}

/// Whether document `uid`'s automatic save, started while nothing was under way, has been
/// overtaken since: the preference is off, agents can control the window, another document is in
/// front, the save would wait for fonts or end typing ([`fonts_hold`]), or a drag, recording, undo
/// group, plug-in run, script, dialog, file picker, Close or Quit has begun. The save flow holds
/// such a save ([`io::save`]) and the next [`frame`] cancels it, so it never resumes on a comparison
/// of the file that has gone stale.
pub(crate) fn overtaken(app: &VectorcraftApp, uid: u64) -> bool {
    !app.session.prefs.save_to_file_automatically
        || agents_can_act(app)
        || fonts_hold(app)
        || app.session.active().map(|d| d.uid) != Some(uid)
        || app.ui.recording.is_some()
        || app.closing.is_some()
        || app.close_waits.any()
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
    io::save::engine_saves(app);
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
    if !saves_quietly(app) {
        // Nothing to save: the next round is a whole interval away, with no frames meanwhile.
        app.autosave.last = Some(now);
        return Some(interval);
    }
    if busy(app) {
        if agents_can_act(app) && !app.autosave.waited_for_agent {
            app.autosave.waited_for_agent = true;
            app.status("Saving changes to the file automatically waits until the agent's request ends.");
        }
        return Some(RETRY);
    }
    app.autosave.waited_for_agent = false;
    app.autosave.last = Some(now);
    save_front(app);
    Some(interval)
}

/// Whether a save now would wait for the installed fonts' first scan, or end typing to lay the
/// document out again in changed fonts ([`vectorcraft_engine::Session::finish_fonts`]).
fn fonts_hold(app: &VectorcraftApp) -> bool {
    app.session.awaits_fonts() || (app.session.typing_in_progress() && app.session.type_out_of_date())
}

/// Whether something under way would be cut into by a save now. Typing (the Type tool's open
/// interaction) is not, unless the save would end it ([`fonts_hold`]): File → Save saves it too.
fn busy(app: &VectorcraftApp) -> bool {
    agents_can_act(app)
        || app.closing.is_some()
        || app.close_waits.any()
        || app.ui.recording.is_some()
        || app.session.plugin_calls_open()
        || fonts_hold(app)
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

/// Whether an agent's request is being handled (a control request, input it injected, or a
/// request put off to a later frame). Automatic saves wait then: a save the timer starts runs with
/// the window's own file access, not inside the agent folders, so it must not start or go on in
/// the middle of a request. Saves the user or an agent asks for are unchanged.
fn agents_can_act(app: &VectorcraftApp) -> bool {
    app.automation_is_acting() || app.deferred_control.is_some()
}

/// Whether `path` is a mail attachment's temporary copy, which File › Save asks about.
#[cfg(not(target_arch = "wasm32"))]
fn is_mail_temp_copy(path: &str) -> bool {
    craft::dialogs::save::is_mail_temp_copy(std::path::Path::new(path))
}

/// The web version has no mail attachment copies: it makes no automatic saves.
#[cfg(target_arch = "wasm32")]
fn is_mail_temp_copy(_path: &str) -> bool {
    true
}

/// Whether the document in front has unsaved changes and a file it can be saved to without
/// asking where or how. An SVG Source draft that has not been tried yet counts as a change, even
/// while the panel is hidden ([`save_front`]); a draft whose apply failed does not count, so it
/// does not start a save each round.
/// A mail attachment's temporary copy is left for File › Save, which asks where to save it, and
/// so is a document whose automatic save to the same file was refused, or whose file is still the
/// version a canceled changed-on-disk question was about.
fn saves_quietly(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        (st.is_dirty() || app.ui.svg_source_editor.pending_for(st.uid))
            && st.format == NATIVE
            && !st.converted
            && !st.recovered
            && st.path.as_deref().is_some_and(|p| {
                !is_mail_temp_copy(p) && !app.autosave.refused.iter().any(|(u, f)| *u == st.uid && f == p) && !still_declined(app, st.uid, p)
            })
    })
}

/// Saves the document in front as File → Save does, when [`saves_quietly`] allows it → whether a
/// save started. A failure is shown in the status bar; the next round tries again. When a pending
/// SVG Source draft is the document's only unsaved change, it is applied first, as the panel
/// applies it: when it fails or changes nothing, nothing is compared or written, and the panel
/// keeps the draft and its error. Otherwise the save applies the draft as File → Save does, once
/// the file has been compared.
pub(crate) fn save_front(app: &mut VectorcraftApp) -> bool {
    if !saves_quietly(app) {
        return false;
    }
    let (uid, title) = app.session.active().map(|st| (st.uid, st.title())).unwrap_or_default();
    if !app.session.active().is_some_and(|st| st.is_dirty()) {
        // `saves_quietly` allowed the save for the pending draft alone. Nothing to validate: the
        // save that follows is File → Save's in-place one, which `saves_quietly` has checked.
        let _ = crate::panels::svg_source::prepare_for_save(app, |_| Ok(()));
        if !app.session.active().is_some_and(|st| st.is_dirty()) {
            return false;
        }
    }
    app.autosave.saving.retain(|u| *u != uid);
    app.autosave.saving.push(uid);
    app.autosave.starting = true;
    let r = io::save::save_in_place_unasked(app);
    app.autosave.starting = false;
    match r {
        Ok(_) => {
            if io::save::checking(app, uid) {
                app.autosave.started.push(uid);
            }
            true
        }
        Err(e) => {
            app.autosave.saving.retain(|u| *u != uid);
            show_failure(app, &title, &e);
            false
        }
    }
}
