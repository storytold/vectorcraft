//! Data Recovery in the app: the timer that keeps recovery copies of modified documents every
//! Preferences → File Handling → Data Recovery interval (written in the background like Background
//! Save, the status bar showing it), and the dialog the first frame shows when the last session
//! left copies behind (a crash). The copies themselves are the engine's
//! ([`vectorcraft_engine::cmd::recovery`]).

use std::sync::Arc;
use std::time::Duration;

use craft::ui::dialog::{DialogResult, PromptChoice, RecoveredDocument, RecoveryAnswer, RecoveryDialog, StandardPrompt, StartupStage};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{self, HeartbeatDone, RecoveryStore};

use crate::VectorcraftApp;
use crate::background::{self, Writer};

/// The shared recovery dialog always offers Discard. Never show that action for a read-only
/// draft. Keep a distinct result type so another prompt can't answer this one.
pub(crate) struct CopyPrompt(StandardPrompt);
crate::dialogs::confirm::wrapped_dialog!(CopyPrompt, StandardPrompt, "recoveryCopy");

/// The timer's state.
#[derive(Default)]
pub struct Timer {
    /// The first frame looked for copies left behind.
    checked: bool,
    /// When copies were last written (app time, s); the interval runs from there.
    last: Option<f64>,
    /// When the heartbeat was last refreshed (app time, s).
    beat: f64,
    /// The documents (by uid) whose copies another app removed, to write again.
    lost: Vec<u64>,
    /// The documents (by uid) a round left out while the installed fonts were still being read, to
    /// copy before the next round, or once they are no longer being written.
    pub(crate) left_out: Vec<u64>,
    /// The documents (by uid) of `left_out` whose copy no longer waits for the fonts: they waited a
    /// round, and were being written when the next one was due.
    overdue: Vec<u64>,
    /// The documents (by uid) that a round has left out so: the rounds after it don't.
    waited: Vec<u64>,
    /// The recovery folders that failure messages named, latest last, at most [`NAMED`]: replies to
    /// automation clients hide those outside their read roots.
    pub named: Vec<String>,
    /// The restored documents whose linked files are still to be asked about, next first
    /// ([`ask_next`]).
    links: Vec<LinkQuestions>,
    /// The copies the Recover Documents dialog still asks about, the one open now first; each is a
    /// `file.recovery.list` row (`{file, title, saved}`).
    pub(crate) offered: Vec<Value>,
    /// The documents restored so far in this question round, with their notes ([`finish`]).
    restored: Vec<(String, Vec<String>)>,
    /// Nonfatal housekeeping notes from listing and acting on the copies.
    warnings: Vec<String>,
    /// The errors of the copies that failed so far in this round.
    errors: Vec<String>,
    /// How many copies were discarded so far in this round.
    discarded: usize,
    /// How long the interface waits for the recovery folder ([`store_wait`]), when a test sets it.
    pub store_wait: Option<Duration>,
    /// What is left of [`store_wait`] until the end of the next [`frame`]; `None`: all of it.
    store_left: Option<Duration>,
}

/// The questions about the linked files of a restored document (by uid): the missing files, then
/// the modified images (ids) to offer for update ([`crate::dialogs::missing_links::ask_next`]).
struct LinkQuestions {
    uid: u64,
    missing: Vec<Value>,
    modified: Vec<Value>,
}

/// How many recovery folders [`Timer::named`] keeps.
const NAMED: usize = 8;

/// Each frame: the startup question once no other dialog or popup is open (a panel in an icon column's flyout does not
/// count, [`VectorcraftApp::dialog_has_keys`]), the timer, the heartbeat and the work on copies that are not needed any
/// more (`now`: app time in seconds) → in how many seconds they want the next frame (none while Data Recovery is off and
/// no such work is left).
pub fn frame(app: &mut VectorcraftApp, now: f64) -> Option<f64> {
    let next = steps(app, now);
    app.recovery.store_left = None;
    next
}

/// The steps of [`frame`].
fn steps(app: &mut VectorcraftApp, now: f64) -> Option<f64> {
    // A modal already open at launch (the Safe Mode choice) is answered first.
    if !app.recovery.checked && !app.dialog_has_keys() {
        app.recovery.checked = true;
        offer(app);
    }
    tick(app, now);
    let mut asks = false;
    if !(0.0..recovery::HEARTBEAT_EVERY).contains(&(now - app.recovery.beat)) {
        app.recovery.beat = now;
        asks = beat(app, recovery::HEARTBEAT_ROUNDS);
    }
    if !(app.recovery.lost.is_empty() && app.recovery.left_out.is_empty()) && !app.session.plugin_calls_open() {
        let waiting = waiting_for_fonts(app);
        // One whose save or last copy is still being written stays listed until that ends: [`write`]
        // starts no copy of it meanwhile.
        let writable = |uid: &mut u64| !app.background.running_for(*uid);
        // A copy that is gone was made already: writing it again doesn't wait for the fonts, and
        // neither does an overdue one.
        let mut ready: Vec<u64> = app.recovery.lost.extract_if(.., writable).collect();
        let overdue = &app.recovery.overdue;
        ready.extend(app.recovery.left_out.extract_if(.., |uid| (!waiting.contains(uid) || overdue.contains(uid)) && writable(uid)));
        if !ready.is_empty()
            && let Some(store) = recovery::store(&app.session)
        {
            write(app, &store, |uid| ready.contains(&uid), &ready);
        }
    }
    if clean_up(app) || asks {
        return Some(APART_LOOK);
    }
    let interval = f64::from(app.session.prefs.autosave_interval.max(1)) * 60.0;
    let round = app.recovery.last.map(|t| t + interval - now);
    // Work that failed is tried again at the heartbeat.
    if round.is_none() && !recovery::copy_work_is_left(&app.session) {
        return None;
    }
    let beat = app.recovery.beat + recovery::HEARTBEAT_EVERY - now;
    Some(round.map_or(beat, |round| round.min(beat)).max(1.0))
}

/// In how many seconds the next frame looks whether the work that [`clean_up`] or [`beat`] started is done.
const APART_LOOK: f64 = 0.1;

/// How long the interface waits for a recovery folder that does not answer, for all the copies that it makes at once. A
/// test on a busy computer gets longer.
pub(crate) fn store_wait(app: &VectorcraftApp) -> Duration {
    app.recovery.store_wait.unwrap_or(Duration::from_secs(if crate::under_test() { 60 } else { 2 }))
}

/// Does `work`, whose calls to the recovery folder wait for [`store_wait`] at most, together with those of all the other
/// work that the same frame does so: the results that arrived ([`background::poll`]) and the steps of [`frame`].
pub(crate) fn in_time<T>(app: &mut VectorcraftApp, work: impl FnOnce(&mut Session) -> T) -> T {
    let wait = store_wait(app);
    let mut left = app.recovery.store_left.map_or(wait, |left| left.min(wait));
    let done = recovery::limited(&mut left, || work(&mut app.session));
    app.recovery.store_left = Some(left);
    done
}

/// Removes this app's copies as it closes with nothing unsaved ([`recovery::forget_all`]).
pub(crate) fn forget_all(app: &mut VectorcraftApp) {
    in_time(app, recovery::forget_all);
}

/// Makes the next [`frame`] start a round of copies as if the interval were over ([`tick`]). With Data Recovery off, and
/// before the timer started, it does nothing.
pub(crate) fn round_soon(app: &mut VectorcraftApp) {
    if let Some(last) = &mut app.recovery.last {
        *last = f64::NEG_INFINITY;
    }
}

/// Starts a heartbeat ([`recovery::heartbeat_work`]), on a thread of its own in an app that has one for such work, unless
/// the one before has no answer yet → whether that thread runs. At most `rounds` heartbeats follow each other. The
/// session takes over the copies that were stored after it stopped waiting for them, also with Data Recovery off.
fn beat(app: &mut VectorcraftApp, rounds: usize) -> bool {
    if rounds == 0 {
        return false;
    }
    let work = in_time(app, |s| {
        if !s.plugin_calls_open() {
            recovery::finish_written(s);
        }
        recovery::heartbeat_work(s)
    });
    let Some(work) = work else { return false };
    if !work.runs_apart() {
        return beaten(app, work.run(), rounds);
    }
    // A heartbeat that is lost leaves the session its area, and the next one starts as usual.
    background::look_up(app, "recovery-heartbeat", Box::new(|_| {}), move || {
        let done = work.run();
        Box::new(move |app: &mut VectorcraftApp| {
            beaten(app, done, rounds);
        })
    });
    true
}

/// What the heartbeat `done` found. Copies that another app removed while this one's timers were paused (it took this
/// one for gone) are written again, once copies can be made → as [`beat`], for the one that follows at once.
fn beaten(app: &mut VectorcraftApp, done: HeartbeatDone, rounds: usize) -> bool {
    let (lost, again) = in_time(app, |s| done.finish(s));
    app.recovery.lost.extend(lost);
    again && beat(app, rounds - 1)
}

/// Starts the work on copies that no document needs any more ([`recovery::copy_work`]) on threads of its own, so that
/// a recovery folder that does not answer holds neither a save nor a close → whether it started any.
fn clean_up(app: &mut VectorcraftApp) -> bool {
    let all = recovery::copy_work(&mut app.session);
    let starts = !all.is_empty();
    for work in all {
        // Work that is lost is due again at the next heartbeat.
        background::look_up(app, "recovery-cleanup", Box::new(|_| {}), move || {
            let done = work.run();
            Box::new(move |app: &mut VectorcraftApp| done.finish(&mut app.session))
        });
    }
    starts
}

/// Sets whether the launch has looked for copies left behind, so a test can hold the look back while it sets the
/// window up and let the next [`frame`] look then.
#[cfg(test)]
pub(crate) fn set_checked(app: &mut VectorcraftApp, checked: bool) {
    app.recovery.checked = checked;
}

/// Ask about the copies a crash left behind, if any, one Recover Documents dialog per copy. → whether it
/// asked.
pub fn offer(app: &mut VectorcraftApp) -> bool {
    if recovery::store(&app.session).is_none() {
        return false;
    }
    let r = match app.session.execute("file.recovery.list", &json!({})) {
        Ok(r) => r,
        Err(e) => {
            log::warn!("Could not check for recovered documents: {e}");
            app.status(crate::i18n::msg("Could not check for recovered documents. Check the Data Recovery folder in Preferences."));
            return false;
        }
    };
    app.recovery.warnings = warnings(&r).collect();
    if let Some(first) = app.recovery.warnings.first() {
        app.status(first.clone());
    }
    // Neither this app's own nor kept by another VectorCraft that is running.
    let left: Vec<Value> = r["copies"].as_array().into_iter().flatten().filter(|c| c["open"] == false && c["running"] == false).cloned().collect();
    if left.is_empty() {
        return false;
    }
    app.recovery.offered = left;
    ask(app)
}

/// Start a recovery copy of every document that needs one when the interval has passed since the
/// last (the first call only starts the clock) → how many were started. While a plug-in run holds
/// the documents ([`vectorcraft_engine::cmd::plugin::FilterRun::begin_calls`]) the round waits for
/// it to end, since its edits are undone when it fails or is canceled. A document with type laid out
/// while the installed fonts are still being read ([`recovery::waits_for_fonts`]) is copied once they
/// have been ([`frame`]), or by the next round if they still have not; the others don't wait for it.
pub fn tick(app: &mut VectorcraftApp, now: f64) -> usize {
    let prefs = &app.session.prefs;
    let Some(store) = recovery::store(&app.session).filter(|_| prefs.autosave_recovery) else {
        app.recovery.last = None;
        app.recovery.left_out.clear();
        app.recovery.overdue.clear();
        return 0;
    };
    let interval = f64::from(prefs.autosave_interval.max(1)) * 60.0;
    match app.recovery.last {
        Some(t) if now >= t && now - t < interval => return 0,
        Some(t) if now >= t && app.session.plugin_calls_open() => return 0,
        Some(t) if now >= t => app.recovery.last = Some(now),
        // First call, or a clock that went back: the interval starts now.
        _ => {
            app.recovery.last = Some(now);
            return 0;
        }
    }
    // One that a round has left out doesn't wait again: reading the fonts may never end.
    let (overdue, waiting): (Vec<u64>, Vec<u64>) = waiting_for_fonts(app).into_iter().partition(|uid| app.recovery.waited.contains(uid));
    app.recovery.waited.extend(&waiting);
    // One left out before whose save or last copy is still being written gets no copy in this round
    // either: it stays listed for [`frame`].
    app.recovery.left_out.retain(|uid| app.background.running_for(*uid));
    app.recovery.overdue = app.recovery.left_out.iter().copied().filter(|uid| overdue.contains(uid)).collect();
    app.recovery.left_out.extend(waiting);
    write(app, &store, |_| true, &overdue)
}

/// The documents (by uid) that need a copy and wait for the installed fonts to get it.
fn waiting_for_fonts(app: &VectorcraftApp) -> Vec<u64> {
    app.session.documents().iter().filter(|st| recovery::waits_for_fonts(&app.session, st)).map(|st| st.uid).collect()
}

/// Start a recovery copy of every document that needs one and `pick` picks (by uid) → how many
/// were started. None while a plug-in run holds the documents ([`tick`]). The `overdue` ones don't
/// wait for the installed fonts ([`recovery::round_jobs`]).
fn write(app: &mut VectorcraftApp, store: &Arc<dyn RecoveryStore>, pick: impl Fn(u64) -> bool, overdue: &[u64]) -> usize {
    if app.session.plugin_calls_open() {
        return 0;
    }
    // The folder `store` writes to, named in a failure even when the preference changes meanwhile.
    let place = recovery::folder(&app.session);
    let jobs = in_time(app, |s| {
        recovery::finish_written(s);
        recovery::forget_clean(s);
        recovery::round_jobs(s, store, overdue)
    });
    let (jobs, without) = jobs.unwrap_or_else(|e| (vec![], Some(e)));
    // A document whose save or last copy is still being written waits for the next round. One whose save
    // is only queued does not: a dialog or a drag can hold that save back.
    let jobs: Vec<_> = jobs.into_iter().filter(|j| pick(j.uid) && !app.background.running_for(j.uid)).collect();
    let mut started = 0;
    for job in jobs {
        let (uid, label, title) = (job.uid, format!("Saving recovery data for {}", job.title), job.title.clone());
        let (done, at, saving) = (job.clone(), place.clone(), label.clone());
        // The status line before the job starts: on the worker, the job sets one line ("<label>…")
        // right after this; written right away, it sets none before `then` runs.
        let (sets, started_line) = (app.ui.status_sets, format!("{label}…"));
        let work = move |_: Writer| job.write();
        // A failure is reported here, so the job's result is not an error: that would show as
        // "<label> failed: <error>" over this line, or as the round's message when it ran here.
        let then = move |app: &mut VectorcraftApp, r: Result<Value, String>| {
            // The result goes to the status bar only while it still shows this job's own line: a
            // message set since then (another job's, a restore's with its notes) stays.
            let show = app.ui.status_sets == sets || (app.ui.status_sets == sets.wrapping_add(1) && app.ui.status == started_line);
            match (r, at) {
                (Ok(r), _) => {
                    in_time(app, |s| done.finish(s));
                    if show {
                        app.status(format!("Saved recovery data for {title}"));
                    }
                    Ok(r)
                }
                (Err(e), Some(at)) => {
                    copy_failed(app, &title, &at, &e, show);
                    Ok(Value::Null)
                }
                // A store the host installed has no folder to name: the job's own line.
                (Err(e), None) => {
                    let line = format!("{saving} failed: {e}");
                    log::warn!("vectorcraft: {line}");
                    if show {
                        app.status(line);
                    }
                    Ok(Value::Null)
                }
            }
        };
        // Its own store, not the file writer: this only decides whether it runs on the worker.
        if let Err(e) = background::run(app, true, label, Some(uid), work, then) {
            failed(app, place.as_ref(), &e);
        }
        started += 1;
    }
    // Last, so that the status bar keeps this line instead of those of the copies.
    if let Some(e) = without {
        failed(app, place.as_ref(), &e.to_string());
    }
    started
}

/// Report a recovery round that couldn't start (error `e`) in the status bar and the log, with
/// the recovery folder in use (`place`, from [`recovery::folder`]) and whether the preference or
/// the app set it.
fn failed(app: &mut VectorcraftApp, place: Option<&(String, bool)>, e: &str) {
    match place {
        Some((folder, true)) => app.status(format!(
            "Couldn't save recovery data: {e}. Copies go to {folder}, the folder set in Preferences; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)"
        )),
        Some((folder, false)) => app.status(format!(
            "Couldn't save recovery data: {e}. Copies go to {folder}, the default recovery folder; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)"
        )),
        None => app.status(format!("Couldn't save recovery data: {e}")),
    }
    if let Some((folder, _)) = place {
        named(app, folder);
    }
    log::warn!("vectorcraft: {}", app.ui.status);
}

/// [`failed`] for the copy of document `title` that couldn't be written to folder `place`, shown
/// in the status bar only when `show` holds. The log always has it, and the folder is recorded
/// in [`Timer::named`] either way.
fn copy_failed(app: &mut VectorcraftApp, title: &str, place: &(String, bool), e: &str, show: bool) {
    let line = match place {
        (folder, true) => format!(
            "Couldn't save recovery data for {title}: {e}. Copies go to {folder}, the folder set in Preferences; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)"
        ),
        (folder, false) => format!(
            "Couldn't save recovery data for {title}: {e}. Copies go to {folder}, the default recovery folder; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)"
        ),
    };
    named(app, &place.0);
    log::warn!("vectorcraft: {line}");
    if show {
        app.status(line);
    }
}

/// Record that the status text named recovery folder `folder` ([`Timer::named`]).
fn named(app: &mut VectorcraftApp, folder: &str) {
    let named = &mut app.recovery.named;
    named.retain(|f| f != folder);
    named.push(folder.to_string());
    if named.len() > NAMED {
        named.remove(0);
    }
}

fn warnings(reply: &Value) -> impl Iterator<Item = String> + '_ {
    reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(crate::i18n::msg)
}

enum Action {
    Recover,
    Discard,
    Skip,
    Cancel,
}

/// Skip advances one copy without touching it. Escape or closing keeps all remaining copies.
fn answered(app: &mut VectorcraftApp, answer: Action) {
    if app.recovery.offered.is_empty() {
        return;
    }
    let copy = app.recovery.offered.remove(0);
    let discard = match answer {
        Action::Recover => false,
        Action::Discard if copy["copyOnly"] != true => true,
        Action::Skip | Action::Discard => {
            if !ask(app) {
                finish(app);
            }
            return;
        }
        Action::Cancel => {
            app.recovery.offered.clear();
            return finish(app);
        }
    };
    let id = if discard { "file.recovery.discard" } else { "file.recovery.restore" };
    match app.run(id, json!({ "file": copy["file"] })) {
        Ok(r) => {
            // Each reply repeats the warning about an area that can't be checked.
            for warning in warnings(&r) {
                if !app.recovery.warnings.contains(&warning) {
                    app.recovery.warnings.push(warning);
                }
            }
            if discard {
                app.recovery.discarded += 1;
            }
            for restored in r["restored"].as_array().into_iter().flatten() {
                let opened = restored_notes(app, restored);
                app.recovery.restored.push(opened);
            }
            let failed = r["failed"].as_array().into_iter().flatten();
            app.recovery.errors.extend(failed.filter_map(|f| f["error"].as_str()).map(str::to_string));
        }
        Err(e) => app.recovery.errors.push(e),
    }
    if !ask(app) {
        finish(app);
    }
}

/// The status line after the last copy was answered.
///
/// After Recover the status bar shows how many documents were restored, followed by the first of the restored
/// documents' notes: for each document in the dialog's order, the lines about its linked files, then what reading
/// the copy left out, then its other warnings, each named with its document's title when more than one was
/// restored. Hovering the message lists them all. The questions about the documents' linked files are asked one
/// document at a time ([`ask_next`]). When a copy can't be restored, the status bar shows the error, and its hover
/// lists the count and the notes of the documents that were restored. After copies were only discarded, it shows how
/// many were, followed by the first warning. The hover also lists the warnings from looking for the copies and
/// cleaning up after them.
fn finish(app: &mut VectorcraftApp) {
    let (opened, errors, discarded) =
        (std::mem::take(&mut app.recovery.restored), std::mem::take(&mut app.recovery.errors), std::mem::take(&mut app.recovery.discarded));
    let warnings = std::mem::take(&mut app.recovery.warnings);
    if opened.is_empty() && errors.is_empty() {
        if discarded > 0 {
            let summary = recovered_status(true, discarded);
            let status = match warnings.first() {
                Some(first) => crate::i18n::fmt("{path}: {e}", &[("path", &summary), ("e", first)]),
                None => summary,
            };
            crate::io::show_with_notes(app, status, warnings);
        } else if let Some(first) = warnings.first() {
            app.status(first.clone());
        }
        return ask_next(app);
    }
    let summary = recovered_status(false, opened.len());
    let titled = opened.len() > 1;
    let restored = !opened.is_empty();
    let notes: Vec<String> = warnings
        .into_iter()
        .chain(opened.into_iter().flat_map(|(title, notes)| {
            notes.into_iter().map(move |n| if titled { crate::i18n::fmt("{path}: {e}", &[("path", &title), ("e", &n)]) } else { n })
        }))
        .collect();
    if errors.is_empty() {
        let status = match notes.first() {
            Some(first) => crate::io::opened_after_notice(&summary, notes.len(), first),
            None => summary,
        };
        crate::io::show_with_notes(app, status, notes);
    } else {
        let e = errors.join("; ");
        if restored {
            crate::io::show_with_notes(app, e, std::iter::once(summary).chain(notes).collect());
        } else {
            let listed = std::iter::once(e.clone()).chain(notes).collect();
            crate::io::show_with_notes(app, e, listed);
        }
    }
    ask_next(app);
}

/// Each pass: takes the answer of the Recover Documents dialog, then asks the linked-file questions that wait.
pub(crate) fn pump(app: &mut VectorcraftApp, _: &egui::Context) {
    // Taken before acting: answering runs commands, which must not run inside the host.
    let answer = app.dialogs().and_then(|d| {
        d.with(|h| {
            if let Some(result) = h.take::<CopyPrompt>() {
                return Some(match result {
                    DialogResult::Ok(a) if a.choice == PromptChoice::Proceed => Action::Recover,
                    DialogResult::Ok(a) if a.choice == PromptChoice::Alternate => Action::Skip,
                    _ => Action::Cancel,
                });
            }
            h.take::<RecoveryDialog>().map(|r| match r {
                DialogResult::Ok(a) if a.answer == RecoveryAnswer::Recover => Action::Recover,
                DialogResult::Ok(a) if a.answer == RecoveryAnswer::Discard => Action::Discard,
                _ => Action::Cancel,
            })
        })
    });
    if let Some(answer) = answer {
        answered(app, answer);
    }
    ask_next(app);
}

/// Enqueues the dialog for the first copy still to ask about → whether there was one and a window to show it.
fn ask(app: &VectorcraftApp) -> bool {
    let (Some(copy), Some(dialogs)) = (app.recovery.offered.first(), app.dialogs()) else { return false };
    if copy["copyOnly"] == true {
        let title = copy["title"].as_str().unwrap_or_default();
        let question = crate::i18n::fmt("Open a recovered copy of “{title}”?", &[("title", title)]);
        let prompt = StandardPrompt::custom(question)
            .paragraph(tl!("The original will stay in place and may be offered again. Use Save As to keep your changes."))
            .button(PromptChoice::Proceed, tl!("Open a Copy"))
            .button(PromptChoice::Alternate, tl!("Skip"))
            .button(PromptChoice::Cancel, tl!("Cancel"));
        dialogs.with(|h| h.enqueue(StartupStage::Recovery, CopyPrompt(prompt)));
        return true;
    }
    // The store's clock stamped the copy: the page's on the web, where the document clock reads none.
    let now = recovery::store(&app.session).and_then(|store| store.now()).and_then(|t| u64::try_from(t).ok()).unwrap_or(0);
    let age = copy["saved"].as_u64().map_or(Duration::ZERO, |saved| Duration::from_secs(now.saturating_sub(saved)));
    let document = RecoveredDocument::new(copy["file"].as_str().unwrap_or_default(), copy["title"].as_str().unwrap_or_default(), age);
    dialogs.with(|h| h.enqueue(StartupStage::Recovery, RecoveryDialog::new(document)));
    true
}

/// A document Restore just opened (`file.recovery.restore`'s entry `r`, the current document) →
/// its title and notes ([`confirm`]). Its Missing Fonts dialog and the questions about its linked
/// files wait for their turn.
fn restored_notes(app: &mut VectorcraftApp, r: &Value) -> (String, Vec<String>) {
    crate::dialogs::missing_fonts::after_open(app, r);
    let (mut notes, missing, modified) = crate::dialogs::missing_links::questions(app, r);
    let uid = r["index"].as_u64().and_then(|i| usize::try_from(i).ok()).and_then(|i| app.session.documents().get(i)).map(|st| st.uid);
    if let Some(uid) = uid.filter(|_| !missing.is_empty() || !modified.is_empty()) {
        app.recovery.links.push(LinkQuestions { uid, missing, modified });
    }
    notes.extend(crate::io::open_notes(app, r));
    (r["title"].as_str().unwrap_or_default().to_string(), notes)
}

/// With no dialog or popup open (a panel in an icon column's flyout does not count) and no copy left to ask about: the
/// questions about the linked files of the next restored document that is still open, with that document made the
/// current one (the answers change it).
pub(crate) fn ask_next(app: &mut VectorcraftApp) {
    while app.recovery.offered.is_empty() && !app.dialog_has_keys() && !app.recovery.links.is_empty() {
        let q = app.recovery.links.remove(0);
        let Some(i) = app.session.documents().iter().position(|st| st.uid == q.uid) else { continue };
        crate::chrome::show_document(app, i);
        crate::dialogs::missing_links::ask_next(app, q.missing, q.modified, Vec::new());
    }
}

/// The status bar's line for `n` recovered documents discarded or restored.
pub(crate) fn recovered_status(discarded: bool, n: usize) -> String {
    let (one, other) = if discarded {
        ("Discarded {n} recovered document", "Discarded {n} recovered documents")
    } else {
        ("Restored {n} recovered document: save it to keep it", "Restored {n} recovered documents: save them to keep them")
    };
    crate::i18n::msg_n(n as u64, one, other, &[])
}
