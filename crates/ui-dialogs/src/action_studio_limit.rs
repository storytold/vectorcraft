//! Action Studio panel menu › History Limit…: how many entries the list keeps
//! (`actionStudio.setLimit`). The oldest removable entries go first when the limit is
//! reached. Locked entries and entries that pause their command type stay, even at 0.

use craft::behavior::NumberCodec;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, HeldOk, StackDialog, dialog_id};
use craft::ui::form::FieldGroup;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::text::NumberField;
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vectorcraft_doc::ActionStudio;

use super::actions::{ActionDialog, Form, label, open as open_dialog};
use crate::VectorcraftApp;

/// The key the dialog answers for.
const KEY: &str = "actionStudioLimit";

/// The values the dialog edits.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitFields {
    /// Entries kept at most.
    pub limit: u32,
    /// The `(uid, reverts)` identity of the document the dialog opened for.
    #[serde(skip)]
    pub document: Option<(u64, u64)>,
}

/// OK is always on; the command refuses a limit that is not a count.
fn check(_: &LimitFields) -> Option<Label> {
    None
}

/// The History Limit dialog on the dialog host.
pub struct LiveLimitDialog {
    id: DialogId,
    form: Form<LimitFields>,
}

/// Open History Limit with the active document's limit now.
pub fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let active = app.session().active();
    let limit = active.map_or(0, |st| u32::try_from(st.action_studio.limit).unwrap_or(ActionStudio::MAX_LIMIT as u32));
    let document = active.map(|st| (st.uid, st.reverts));
    let dialog = LiveLimitDialog { id: dialog_id(KEY), form: Form::new(LimitFields { limit, document }, check) };
    open_dialog(app, dialog)
}

impl ActionDialog for LiveLimitDialog {
    type Answer = LimitFields;

    fn take_ok(&mut self) -> Option<LimitFields> {
        self.form.take()
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.form.answer(answer);
    }

    fn run(app: &mut VectorcraftApp, fields: LimitFields) -> Result<(), String> {
        let now = app.session().active().map(|st| (st.uid, st.reverts));
        if now != fields.document {
            return Err("The document changed while History Limit was open".to_string());
        }
        app.run("actionStudio.setLimit", serde_json::json!({ "limit": fields.limit })).map(|_| ())
    }
}

impl StackDialog for LiveLimitDialog {
    type Result = LimitFields;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<LimitFields>> {
        let units = Env::of(ui).units();
        self.form.show(ui, label("History Limit"), None, |ui, fields| {
            FieldGroup::new(label("History Limit")).show(ui, |ui, _| {
                let limit = NumberField::new(label("Entries Kept"), Bind::given(Some(f64::from(fields.limit))))
                    .codec(NumberCodec::new(units.reader(None), 0))
                    .range(0.0..=ActionStudio::MAX_LIMIT as f64)
                    .id_salt("limit")
                    .show(ui)
                    .edit
                    .value()
                    .copied()
                    .flatten();
                if let Some(limit) = limit.filter(|limit| limit.is_finite()) {
                    fields.limit = limit.round().clamp(0.0, ActionStudio::MAX_LIMIT as f64) as u32;
                }
            });
        })
    }

    fn confirm(&mut self, _: &Context) -> Option<LimitFields> {
        self.form.confirm()
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.form.held_state()
    }

    fn json_fields(&self) -> Option<Value> {
        self.form.json_fields()
    }

    fn set_json_field(&mut self, ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        self.form.set_field(ctx, field, value)
    }
}
