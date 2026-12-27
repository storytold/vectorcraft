//! Fixtures the Actions panel's test files share. The sets live in one [`ActionList`]: set `i` is
//! `i` in [`ActionList::sets`] and its actions are its members in list order ([`model::members`]),
//! the order of the indices the commands take.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use craft::automation::actions::{Action, ActionList, ActionStep};
use craft::host::{PickKind, Picked, ScriptedFiles};
use craft::ui::dialog::{DialogHost, HeldOk, StackDialog};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::edits::ActionsQuestion;
use super::{INSERT_MENU_ITEM, INSERT_STOP, files, model, playback_drawn, tick_playback};
use crate::VectorcraftApp;

include!("../../tests/support/panels/actions/tests_support.rs");

/// The text of set `set` as Save Actions… writes it.
pub(crate) fn set_file(app: &VectorcraftApp, set: usize) -> String {
    files::write_set(&name_of(app, set), &set_actions(app, set))
}

/// The sets Delete Selection's open question asks about, which its OK deletes.
pub(crate) fn asked(app: &VectorcraftApp) -> Option<Vec<String>> {
    app.dialogs()?.with(|h| h.get::<ActionsQuestion>().and_then(|q| q.0.tag_as::<Vec<String>>().cloned()))
}

/// The sets as the preferences save them.
pub(crate) fn saved_sets(app: &VectorcraftApp) -> Value {
    model::prefs::serialize(&app.ui.actions, serde_json::value::Serializer).expect("the sets save")
}

/// Puts `picks` in place of the file service of `app`'s window.
fn install_picks(app: &mut VectorcraftApp, picks: ScriptedFiles) {
    crate::tests::picks::install_files(app, Arc::new(picks));
}

/// Every file dialog of `app` is cancelled from now on.
pub(crate) fn cancel_picks(app: &mut VectorcraftApp) {
    ANSWERING.set(None);
    install_picks(app, ScriptedFiles::new());
}

/// Runs what a frame runs for the file dialogs that answered: the commands that waited for them.
pub(crate) fn poll_picks(app: &mut VectorcraftApp) {
    ANSWERING.with_borrow(|answering| {
        let Some((files, path)) = answering else { return };
        // Each poll answers every open dialog, so the open ones are the latest asked; the newest is answered first.
        for request in files.requests().iter().rev().take(files.open()) {
            files.answer(match request.kind {
                PickKind::Save => Picked::Saved { path: path.into(), file_type: None },
                _ => Picked::Paths(vec![path.into()]),
            });
        }
    });
    let ctx = app.ui_ctx.clone().expect("a test app has a window");
    crate::tests::picks::poll(app, &ctx);
}
