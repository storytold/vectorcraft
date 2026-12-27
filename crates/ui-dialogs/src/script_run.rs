//! What the dialogs and panels of this crate use of the app's `dialogs::script_run`.

use crate::VectorcraftApp;
use craft::ui::dialog::{DialogHost, PromptChoice, StackDialog, StandardPrompt};

/// The dialog kind of the question quitting asks while a script runs.
pub const CLOSE_KIND: &str = "scriptClose";

/// The question quitting asks while a script runs.
pub struct CloseQuestion(pub StandardPrompt);

crate::confirm::wrapped_dialog!(CloseQuestion, StandardPrompt, CLOSE_KIND);

/// Runs `f` on the window's dialog host; `None` without a window, where nothing can be asked.
pub fn with_host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost, &egui::Context) -> R) -> Option<R> {
    let ctx = app.ui_ctx()?;
    Some(app.dialogs()?.with(|host| f(host, &ctx)))
}

/// Closes the open `D` the run no longer waits at, and drops its result: only answers the person
/// or automation gave reach [`pump`]. A quit question asked over it stays, now over nothing, so
/// its Cancel does not show the dialog again.
pub fn forget<D: StackDialog>(app: &VectorcraftApp) {
    with_host(app, |host, ctx| {
        if !host.is_open::<D>() {
            return;
        }
        let asking = host.is_open::<CloseQuestion>();
        host.cancel::<D>(ctx);
        let _ = host.take::<D>();
        if asking {
            let _ = host.take::<CloseQuestion>();
            host.open(close_question());
        }
    });
}

/// The question a quit asks while a script runs.
pub fn close_question() -> CloseQuestion {
    CloseQuestion(
        StandardPrompt::custom(tl!("Stop the script and undo what it did? Then quit again."))
            .title(tl!("A Script Is Running"))
            .button(PromptChoice::Proceed, tl!("Stop"))
            .button(PromptChoice::Cancel, tl!("Cancel")),
    )
}

/// Whether a dialog or popup is open or a dialog waits to open: a script's dialog opens only over
/// nothing. A script's palettes ([`crate::script_palettes`]) stay open beside the documents and a
/// panel in an icon column's flyout shows beside them ([`VectorcraftApp::dialog_has_keys`]), so
/// neither is counted.
pub(crate) fn busy(app: &VectorcraftApp) -> bool {
    app.script_run_busy()
}
