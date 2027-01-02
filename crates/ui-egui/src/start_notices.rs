//! The start's notices (saved preferences that could not be read, other graphics than the last start's, Safe Mode) while
//! the start opens files and runs scripts. Each of those writes its own message to the status bar, so the desktop app
//! keeps the notices ([`keep`]) and the status bar draws them before those messages ([`before_message`]). The first
//! message after the start's work has ended ([`poll`]) replaces them, except for a warning that the app gives by itself
//! ([`beside`]).
//!
//! The status text itself stays the later message: a save or a Copy that goes on in the background replaces its own
//! line only while the status bar still holds it.

use crate::VectorcraftApp;
use crate::state::UiState;

/// The notices [`keep`] took from the status bar.
#[derive(Clone, Debug)]
pub(crate) struct Kept {
    notices: Vec<String>,
    /// The status text and write count when the notices were taken.
    taken: (String, u64),
    /// The start's files have been asked for ([`files_asked`]).
    files_asked: bool,
    /// The status text and write count when the start's work ended, or after the last warning shown [`beside`] the
    /// notices since.
    settled: Option<(String, u64)>,
}

/// Keeps the notices the status bar shows now, before the start opens files and runs scripts.
pub fn keep(app: &mut VectorcraftApp) {
    let notices = app.status_parts();
    app.ui.start_notices =
        (!notices.is_empty()).then(|| Kept { notices, taken: (app.ui.status.clone(), app.ui.status_sets), files_asked: false, settled: None });
}

/// Only marks that the start's files were asked for, including those held back for a choice or for plug-ins.
/// The notices give way to the first message after [`poll`] has seen the start's work end.
pub fn files_asked(app: &mut VectorcraftApp) {
    if let Some(kept) = &mut app.ui.start_notices {
        kept.files_asked = true;
    }
}

/// Once a frame: notes that the start's work has ended when its files have opened or failed to, the questions they ask
/// are answered, and no script or background work goes on. Drops the notices once a later message has replaced them.
pub(crate) fn poll(app: &mut VectorcraftApp) {
    let Some(kept) = app.ui.start_notices.as_ref().filter(|kept| kept.files_asked) else { return };
    if replaced_since_settling(kept, &app.ui) {
        app.ui.start_notices = None;
    } else if kept.settled.is_none()
        && !at_work(app)
        && let Some(kept) = &mut app.ui.start_notices
    {
        kept.settled = Some((app.ui.status.clone(), app.ui.status_sets));
    }
}

/// Runs `show`, which may set a warning that the app gives by itself, such as one about the font folder. The notices that
/// the status bar still shows stay before it, also after the start's work, and when it is the error of a command that
/// `show` runs ([`error_shown`]).
pub fn beside(app: &mut VectorcraftApp, show: impl FnOnce(&mut VectorcraftApp)) {
    let standing = app.ui.start_notices.clone().filter(|kept| !replaced_since_settling(kept, &app.ui));
    show(app);
    let Some(mut kept) = standing else { return };
    if let Some(settled) = &mut kept.settled {
        *settled = (app.ui.status.clone(), app.ui.status_sets);
    }
    app.ui.start_notices = Some(kept);
}

/// Whether the status text is the start's notices themselves, with no other message after them. The status bar draws them
/// before a warning shown [`beside`] them, so the warning takes the place of that text and does not go before it.
pub fn are_the_message(app: &VectorcraftApp) -> bool {
    app.ui.start_notices.as_ref().is_some_and(|kept| matches_status(&kept.taken, &app.ui))
}

/// Replaces `old` by `new` in the notices and in the status text, and says whether one of them held it. The notices stay
/// where they are, also before a later message.
pub fn reword(app: &mut VectorcraftApp, old: &str, new: &str) -> bool {
    let mut held = app.ui.status.contains(old);
    let before = (app.ui.status.clone(), app.ui.status_sets);
    if held {
        let parts: Vec<String> = app.status_parts().iter().map(|part| part.replace(old, new)).collect();
        app.status_with_command_warnings(&parts.iter().map(String::as_str).collect::<Vec<_>>());
    }
    let after = (app.ui.status.clone(), app.ui.status_sets);
    let Some(kept) = &mut app.ui.start_notices else { return held };
    for noted in [Some(&mut kept.taken), kept.settled.as_mut()].into_iter().flatten().filter(|noted| **noted == before) {
        *noted = after.clone();
    }
    for notice in kept.notices.iter_mut().filter(|notice| notice.contains(old)) {
        *notice = notice.replace(old, new);
        held = true;
    }
    held
}

/// Whether the status bar still holds the text and has the write count of an earlier moment. A command's error changes
/// the text alone.
fn matches_status((text, sets): &(String, u64), ui: &UiState) -> bool {
    *sets == ui.status_sets && *text == ui.status
}

/// Whether a message replaced the one the start's work ended with.
fn replaced_since_settling(kept: &Kept, ui: &UiState) -> bool {
    kept.settled.as_ref().is_some_and(|settled| !matches_status(settled, ui))
}

/// Drops the notices for a command's error after the start's work, also when it repeats the error shown before it.
pub(crate) fn error_shown(ui: &mut UiState) {
    ui.start_notices.take_if(|kept| kept.settled.is_some());
}

/// Whether files being opened, scripts or background work may still set a message.
pub fn at_work(app: &mut VectorcraftApp) -> bool {
    app.session.script_running()
        || app.clipboard_publishing.is_pending()
        || !app.background.idle()
        || !app.document_fonts.is_empty()
        || crate::opening::under_way(app)
}

/// The start's notices to draw before the status text; none when the text is the notices themselves or a message set
/// after the start's work.
pub(crate) fn before_message(ui: &UiState) -> &[String] {
    match &ui.start_notices {
        Some(kept) if !matches_status(&kept.taken, ui) && !replaced_since_settling(kept, ui) => &kept.notices,
        _ => &[],
    }
}

/// Returns the start's notices while progress hides the status text, until a message replaces them after the work ends.
/// None after a start that set no message: its notices are the status text that the progress hides.
pub(crate) fn beside_progress(ui: &UiState) -> &[String] {
    match &ui.start_notices {
        Some(kept) if !replaced_since_settling(kept, ui) && kept.settled.as_ref() != Some(&kept.taken) => &kept.notices,
        _ => &[],
    }
}

#[cfg(test)]
mod tests;
