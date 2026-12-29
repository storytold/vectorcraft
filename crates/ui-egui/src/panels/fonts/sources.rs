//! Font Sources (Fonts panel menu › Font Sources…): the built-in font sources with their number of families, the sources
//! the person added, a field to add one by the address of its index, and Update, in craft-libs' [`FontSources`]. It
//! works on the Fonts panel's own model, so both show the same list. Only the person's own input adds, removes or
//! updates a source: a click or a key an agent sends is refused, and the dialog has no fields for automation.

use std::time::Duration;

use craft::font_manager::FontSources;
use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::sections::{DialogRole, FooterButton};
use egui::{Context, Ui};
use serde_json::Value;

use super::{SharedPanel, lock, opened};
use crate::VectorcraftApp;

/// The command that opens the dialog; the dialog's key.
pub(crate) const CMD: &str = "ui.fonts.sources";

/// How soon the dialog looks again for the end of an update.
const POLL: Duration = Duration::from_millis(100);

/// Shows and manages font sources through the Fonts panel's model once its list is ready.
pub(super) struct FontSourcesDialog {
    open: bool,
    /// The Fonts panel's model, once its font list was read.
    panel: Option<SharedPanel>,
}

impl StackDialog for FontSourcesDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(CMD)
    }

    fn key(&self) -> Option<&str> {
        Some(CMD)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let Self { open, panel } = self;
        let shown = Dialog::new(tl!("Font Sources"))
            .buttons(vec![FooterButton::new(tl!("Close"), DialogRole::Cancel)])
            .opened(Bind::bound(open))
            .show(ui, |ui, _| {
                let Some(panel) = panel else {
                    Text::new(tl!("Reading the font list…")).shade(Shade::Muted).show(ui);
                    return;
                };
                let mut panel = lock(panel);
                FontSources::new(&mut panel).show(ui);
                if panel.fetching_sources() {
                    ui.ctx().request_repaint_after(POLL);
                }
            });
        shown.output.closed.map(|_| DialogResult::Ok(()))
    }
}

/// Opens the dialog, with the sources at once when the Fonts panel has read its list; one that is open stays as it is.
pub(super) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or(tl!("No window is open"))?;
    let panel = app.ui_ctx.clone().and_then(|ctx| opened(app, &ctx));
    let _ = dialogs.with(|host| host.open_unless_open(FontSourcesDialog { open: true, panel }));
    Ok(Value::Null)
}

/// Is the dialog open? The Fonts panel's model stays while it is.
pub(super) fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.is_open::<FontSourcesDialog>()))
}

/// Gives the open dialog the Fonts panel's model once the font list was read, and drops a closed dialog's answer.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let waits = dialogs.with(|host| {
        let _ = host.take::<FontSourcesDialog>();
        host.get::<FontSourcesDialog>().is_some_and(|dialog| dialog.panel.is_none())
    });
    if !waits {
        return;
    }
    let Some(panel) = opened(app, ctx) else { return };
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut::<FontSourcesDialog>() {
            dialog.panel = Some(panel);
        }
    });
    ctx.request_repaint();
}
