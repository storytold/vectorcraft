//! Actions panel menu › Insert Menu Item… (`ui.action.insertMenuItem`): the menu items that can be
//! steps of an action, to pick one from the list or find it by name.
//!
//! Its fields: `find` (the words the list is narrowed to), `command` and `params` (the item picked;
//! `command` is empty until one is), `note` (`none` or `several` when Find picked nothing), and
//! `set`, `action` and `step`, the place of the new step (no `set` and `action`: the recording in
//! progress). Picking an item runs nothing. OK inserts it; an invalid place is an error, and the
//! dialog stays open.

use std::borrow::Cow;

use craft::behavior::{DisplayOrder, ItemSource, Selection};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, clicked};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row as Line;
use craft::ui::list::{List, ListRow};
use craft::ui::primitives::Revision;
use craft::ui::runtime::env::Label;
use craft::ui::text::TextField;
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::actions::{ActionDialog, Form, Target, label, merged, open_or_say};
use crate::VectorcraftApp;
use crate::panels::actions::INSERT_MENU_ITEM;

/// The key the dialog answers for.
const KEY: &str = "actionInsertMenuItem";

/// The most rows the list shows at once; Find narrows it.
const MAX_LISTED: usize = 200;

/// Why Find picked nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FindNote {
    /// Nothing to say.
    #[default]
    #[serde(rename = "")]
    Clear,
    /// No menu item matches.
    #[serde(rename = "none")]
    NoMatch,
    /// Several match: the user picks one from the list.
    #[serde(rename = "several")]
    Several,
}

/// What Insert Menu Item edits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertMenuItemFields {
    /// The words the list is narrowed to.
    pub find: String,
    /// The command of the item picked; empty until one is.
    pub command: String,
    /// The params of the item picked.
    pub params: Value,
    /// Why the last Find picked nothing.
    pub note: FindNote,
}

impl Default for InsertMenuItemFields {
    fn default() -> Self {
        InsertMenuItemFields { find: String::new(), command: String::new(), params: json!({}), note: FindNote::Clear }
    }
}

/// Why OK is off: no item picked.
fn check(fields: &InsertMenuItemFields) -> Option<Label> {
    fields.command.is_empty().then(|| label("Pick a menu item"))
}

/// A row of the list: an item of [`menus::insertable_items`], with what it shows and what Find
/// matches worked out once.
pub struct Row {
    /// The item's command.
    pub command: String,
    /// The item's params.
    pub params: Value,
    /// The menu path and label in the UI language (`Object › Group`).
    pub shown: String,
    /// The English path and label, the shown one and the command id, lowercased, one per line.
    pub haystack: String,
}

impl Row {
    /// The row of the menu item that runs `command` with `params`, whose path and label are `english`, and `shown` in the UI language.
    pub fn new(command: String, params: Value, english: &str, shown: String) -> Self {
        let haystack = format!("{}\n{}\n{}", english.to_lowercase(), shown.to_lowercase(), command.to_lowercase());
        Row { command, params, shown, haystack }
    }
}

/// What the rows were built from: the language, the installed plug-ins, the font name setting, the
/// loaded fonts, whether the installed fonts are cataloged, the saved proof setups and the names the
/// menus list ([`menus::Listed`]).
pub type RowsKey = (&'static str, u64, bool, u64, bool, u64, u64);

/// The indices of rows that every word of `find` matches, in menu order.
fn matches<'a>(rows: &'a [Row], find: &str) -> impl Iterator<Item = usize> + 'a {
    let words: Vec<String> = find.to_lowercase().split_whitespace().map(str::to_string).collect();
    rows.iter().enumerate().filter_map(move |(at, row)| words.iter().all(|word| row.haystack.contains(word.as_str())).then_some(at))
}

/// Picks `row`.
fn pick(fields: &mut InsertMenuItemFields, row: &Row) {
    fields.command.clone_from(&row.command);
    fields.params.clone_from(&row.params);
    fields.note = FindNote::Clear;
}

/// Find: picks the one row that `find` matches; with none or several, picks nothing and notes it.
fn find(rows: &[Row], fields: &mut InsertMenuItemFields) {
    let found: Vec<&Row> = matches(rows, &fields.find).take(2).map(|at| &rows[at]).collect();
    match found[..] {
        [row] => pick(fields, row),
        [] => fields.note = FindNote::NoMatch,
        _ => fields.note = FindNote::Several,
    }
}

/// Whether `row` is the item picked.
fn picked(fields: &InsertMenuItemFields, row: &Row) -> bool {
    fields.command == row.command && fields.params == row.params
}

/// The texts of the list's rows as a collection source.
struct Listed<'a> {
    rows: &'a [Row],
    indices: &'a [usize],
}

impl<'a> Listed<'a> {
    fn row(&self, at: usize) -> Option<&'a Row> {
        self.rows.get(*self.indices.get(at)?)
    }
}

impl DisplayOrder<usize> for Listed<'_> {
    fn len(&self) -> usize {
        self.indices.len()
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    fn index_of(&self, key: &usize) -> Option<usize> {
        (*key < self.indices.len()).then_some(*key)
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.row(at).map(|row| Cow::Borrowed(row.shown.as_str()))
    }
}

impl ItemSource<usize> for Listed<'_> {}

/// The Insert Menu Item dialog on the dialog host.
pub struct InsertMenuItemDialog {
    /// The dialog on the host.
    pub id: DialogId,
    /// Where the step goes.
    pub target: Target,
    /// The Find text and the picked row.
    pub form: Form<InsertMenuItemFields>,
    /// Every command the list can show.
    pub rows: Vec<Row>,
    /// The Find text and indices of the rows it lists. Rebuilt when the text or source changes.
    pub listed: Option<(String, Vec<usize>)>,
    /// What `rows` were built from; the pump builds them again when it changes.
    pub key: Option<RowsKey>,
}

impl InsertMenuItemDialog {
    /// What the rows were built from.
    pub(crate) fn built_from(&self) -> Option<RowsKey> {
        self.key
    }

    /// Replaces the rows with `rows`, built from `key`.
    pub(crate) fn set_rows(&mut self, key: RowsKey, rows: Vec<Row>) {
        self.key = Some(key);
        self.rows = rows;
        self.listed = None;
    }

    /// The items the list offers before Find narrows them.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
}

/// Opens Insert Menu Item for action `target` as (set, action), after `step`, else for the recording
/// in progress.
pub fn open(app: &mut VectorcraftApp, target: Option<(usize, usize)>, step: Option<usize>) {
    let key = app.insertable_rows_key();
    let rows = app.insertable_rows();
    let dialog = InsertMenuItemDialog {
        id: dialog_id(KEY),
        target: Target::new(target, step),
        form: Form::new(InsertMenuItemFields::default(), check),
        rows,
        listed: None,
        key: Some(key),
    };
    open_or_say(app, dialog);
}

impl ActionDialog for InsertMenuItemDialog {
    type Answer = (Target, InsertMenuItemFields);

    fn take_ok(&mut self) -> Option<Self::Answer> {
        self.form.take().map(|fields| (self.target, fields))
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.form.answer(answer);
    }

    fn run(app: &mut VectorcraftApp, (target, fields): Self::Answer) -> Result<(), String> {
        let mut params = json!({"command": fields.command, "params": fields.params});
        target.add_to(&mut params);
        app.run(INSERT_MENU_ITEM, params).map(|_| ())
    }
}

impl StackDialog for InsertMenuItemDialog {
    type Result = InsertMenuItemFields;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<InsertMenuItemFields>> {
        let rows = &self.rows;
        let rows_key = self.key;
        let listed = &mut self.listed;
        self.form.show(ui, label("Insert Menu Item"), None, |ui, fields| {
            FieldGroup::new(label("Insert Menu Item")).show(ui, |ui, _| {
                let before = fields.find.clone();
                let mut find_now = false;
                Field::new(label("Find:")).show(ui, |ui, _| {
                    Line::new().show(ui, |ui, _| {
                        TextField::search(label("Find"), Bind::bound(&mut fields.find)).show(ui);
                        find_now = clicked(&Button::new(label("Find")).id_salt("find").show(ui));
                    });
                });
                if fields.find != before {
                    fields.note = FindNote::Clear;
                }
                if find_now {
                    find(rows, fields);
                }
                let note = match fields.note {
                    FindNote::Clear => None,
                    FindNote::NoMatch => Some("No menu item matches."),
                    FindNote::Several => Some("Several menu items match. Choose one from the list."),
                };
                if let Some(note) = note {
                    Text::new(label(note)).shade(Shade::Muted).show(ui);
                }
                if listed.as_ref().is_some_and(|(query, _)| query != &fields.find) {
                    *listed = None;
                }
                let (_, indices) = listed.get_or_insert_with(|| (fields.find.clone(), matches(rows, &fields.find).take(MAX_LISTED).collect()));
                let listed = Listed { rows, indices };
                let selected = indices.iter().position(|&at| picked(fields, &rows[at]));
                let mut selection = selected.map_or_else(Selection::default, Selection::single);
                List::<usize>::new(label("Menu Items"))
                    .select(SelectMode::Single)
                    .rows_stamp(Revision::of(&(rows_key, &fields.find, selected)).get())
                    .selection(Bind::bound(&mut selection))
                    .sizing(Sizing::FillWidth)
                    .max_rows(8)
                    .show_items(ui, &listed, &mut |key, _| ListRow::new(listed.row(*key).map(|row| row.shown.clone()).unwrap_or_default()));
                let chosen = selection.items.first().copied();
                if chosen != selected
                    && let Some(row) = chosen.and_then(|at| listed.row(at))
                {
                    pick(fields, row);
                }
                let current = Label::from(rows.iter().find(|row| picked(fields, row)).map_or_else(
                    || if fields.command.is_empty() { crate::i18n::t("None").to_owned() } else { fields.command.clone() },
                    |row| row.shown.clone(),
                ));
                Field::new(label("Menu Item:")).show(ui, |ui, _| {
                    Text::new(current.clone()).show(ui);
                });
                Text::new(label("Items that open a dialog, and File and Help menu items, are not listed.")).shade(Shade::Muted).show(ui);
            });
        })
    }

    fn confirm(&mut self, _: &Context) -> Option<InsertMenuItemFields> {
        self.form.confirm()
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.form.held_state()
    }

    /// The fields and the place; the params of an item the request may not read are left out.
    fn json_fields(&self) -> Option<Value> {
        let mut fields = self.form.json_fields()?;
        if let Some(Value::Object(params)) = fields.get_mut("params") {
            crate::control::leave_out_unreadable_step(&self.form.values.command, params);
        }
        Some(merged(fields, self.target.json()))
    }

    super::batch::sets_all_or_none!(form.values, target);

    fn set_json_field(&mut self, ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        match self.target.set_field(field, &value) {
            Some(done) => done,
            None => self.form.set_field(ctx, field, value),
        }
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{InsertMenuItemFields, Label, Row};

    /// `KEY` of this module.
    pub const KEY: &str = super::KEY;

    /// `check` of this module.
    pub fn check(fields: &InsertMenuItemFields) -> Option<Label> {
        super::check(fields)
    }

    /// `find` of this module.
    pub fn find(rows: &[Row], fields: &mut InsertMenuItemFields) {
        super::find(rows, fields)
    }

    /// `matches` of this module.
    pub fn matches<'a>(rows: &'a [Row], find: &str) -> impl Iterator<Item = usize> + 'a {
        super::matches(rows, find)
    }
}
