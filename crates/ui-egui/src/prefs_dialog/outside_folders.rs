//! Preferences › AI Integrations › Let agents use files outside their folders, with the question that turning it on
//! asks. The setting is saved at once and is no part of the window's draft: Cancel, Reset and an imported preferences
//! file leave it alone. Only a person can turn it on: a press by automation's injected input counts for nothing, and in
//! a window that automation has used, turning it on is refused until the window is opened again.

use std::sync::atomic::{AtomicU64, Ordering};

use craft::theme::variant::Tone;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, Prompt, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::{DialogRole, FooterButton};

use super::PrefsWindow;
use crate::VectorcraftApp;
use crate::dialogs::plugin::APPROVAL_DELAY;

/// The question's key in `ui.inspect`.
pub(super) const KIND: &str = "agentFilesOutsideFolders";

/// What the setting lets an agent do, under the checkbox and in the question.
fn effect() -> &'static str {
    tl!("An agent can then open, change and replace any file that you can.")
}

/// The setting's place in the open window: the question while it is asked, and why the last press did nothing.
#[derive(Default)]
pub(super) struct Asked {
    question: Option<DialogId>,
    refused: Option<String>,
}

/// The question that turning the setting on asks. Allow waits [`APPROVAL_DELAY`] and takes no Enter, and no press by
/// injected input; Cancel and Escape never wait. It takes no programmatic answer and sets no fields.
struct OutsideFoldersPrompt {
    /// A new id for every question, so that Allow waits again for each.
    id: DialogId,
}

impl StackDialog for OutsideFoldersPrompt {
    type Result = ();

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let injected = WindowHost::of(ui.ctx()).injected_pass();
        // `Other`: Enter answers only an accepting or destructive answer.
        let shown = Prompt::new(tl!("Let Agents Use Files Outside Their Folders"), tl!("Let agents use files outside their folders?"))
            .paragraph(effect())
            .answers([
                FooterButton::new(tl!("Allow"), DialogRole::Other).armed_after(APPROVAL_DELAY).stays_open(injected),
                FooterButton::new(tl!("Cancel"), DialogRole::Cancel),
            ])
            .show(ui);
        match shown.picked {
            Some(0) if !injected => Some(DialogResult::Ok(())),
            Some(1) => Some(DialogResult::Cancel),
            _ => None,
        }
    }
}

/// Shows the checkbox with its line. Turning it off counts at once; turning it on asks first.
pub(super) fn show(app: &mut VectorcraftApp, w: &mut PrefsWindow, ui: &mut egui::Ui) {
    let on = app.files_outside_folders();
    let pressed = Checkbox::new(Bind::given(on)).label(tl!("Let agents use files outside their folders")).show(ui).value().copied();
    Text::new(effect()).shade(Shade::Muted).show(ui);
    if on {
        Text::new(tl!("This is on for agents that are set up without folders. An agent whose setup names folders can only use files in them."))
            .show(ui);
    }
    if let Some(next) = pressed.filter(|next| *next != on) {
        press(app, w, next);
    }
    if let Some(refused) = &w.outside_folders.refused {
        Notice::new(Tone::Bad, refused.clone()).announce(Politeness::Assertive).layout(NoticeLayout::Inline).show(ui);
    }
}

/// A press of the checkbox, toward `on`.
fn press(app: &mut VectorcraftApp, w: &mut PrefsWindow, on: bool) {
    w.outside_folders.refused = None;
    if app.automation_is_acting() {
        return;
    }
    if !on {
        w.outside_folders.refused = crate::agents::set_files_outside_folders(app, false).err();
        return;
    }
    if w.automated {
        w.outside_folders.refused = Some(used_by_automation());
        return;
    }
    if w.outside_folders.question.is_some_and(|id| w.nested.stack().contains(id)) {
        return;
    }
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let id = dialog_id((KIND, SERIAL.fetch_add(1, Ordering::Relaxed)));
    w.outside_folders.question = Some(w.nested.open(OutsideFoldersPrompt { id }));
}

fn used_by_automation() -> String {
    tl!("An agent has used this Preferences window. Close it and open it again to turn this setting on.").to_owned()
}

/// Takes the question's answer: Allow turns the setting on, unless automation has used the window meanwhile.
pub(super) fn take_answer(app: &mut VectorcraftApp, w: &mut PrefsWindow) {
    let Some(id) = w.outside_folders.question else { return };
    let Some(answer) = w.nested.take_by_id::<OutsideFoldersPrompt>(id) else { return };
    w.outside_folders.question = None;
    if answer.ok().is_none() {
        return;
    }
    w.outside_folders.refused = if w.automated { Some(used_by_automation()) } else { crate::agents::set_files_outside_folders(app, true).err() };
}

#[cfg(test)]
mod tests;
