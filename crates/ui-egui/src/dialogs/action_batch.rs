//! Actions panel menu › Batch…: play the selected action on every file in a
//! folder, or on every data set of the open document (`action.batch`).
//!
//! Fields: `set` and `action` (the action's place), `actionName`, `source` (`folder` or
//! `datasets`), `datasetFileNaming`, `folder`, `includeSubdirs`, `placeInSameDocument` (with a
//! Folder source, it takes the place of the destination), `destination` (`none`,
//! `saveAndClose` or `folder`), `destinationFolder`, `overrideOpen`, `overrideSave`,
//! `overrideExport`, `stopOnError`, `logErrors` and `errorLogPath` (the file the errors are logged to
//! with `logErrors`). OK plays the action; a source or destination folder or an error log left
//! empty, or Data Sets or Place Object in Same Document without a document, is an error and the
//! dialog stays open. After the batch the status bar gives the counts, and when a file or data set
//! failed, a file to place gave warnings or the log could not be written, a message lists each failed
//! one with its error, why the log was not written, and the warnings of the files to place.

use std::hash::Hash;
use std::sync::Arc;

use craft::automation::actions::Action;
use craft::host::PickRequest;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::patterns::form_dialogs::PathRow;
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::actions::{ActionDialog, Form, label, merged, set_index};
use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};
use crate::panels::actions::{has_stop, is_ui_step, model};
// PLAN: assumed `playback::included_commands(&Action) -> Vec<Value>` (menus-w15) is reachable from here (`pub(crate) mod playback` or a re-export).
use crate::panels::actions::playback::included_commands;

/// The key the dialog answers for.
const KEY: &str = "actionBatch";

/// What Batch plays on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BatchSource {
    /// Every file of a folder.
    #[default]
    #[serde(rename = "folder")]
    Folder,
    /// Every data set of the open document.
    #[serde(rename = "datasets")]
    DataSets,
}

/// What Batch does with each file or data set when the action is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchDestination {
    /// Leaves it open.
    None,
    /// Saves it and closes it.
    SaveAndClose,
    /// Saves a copy in a folder.
    #[default]
    Folder,
}

/// How the files of a data set batch into a folder are named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DatasetNaming {
    /// The document's name and a number.
    #[default]
    FileNumber,
    /// The document's name and the data set's.
    FileDataSetName,
    /// The data set's name.
    DataSetName,
}

/// What Batch edits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchFields {
    /// What the action plays on.
    pub source: BatchSource,
    /// The names of the files a data set batch saves into a folder.
    pub dataset_file_naming: DatasetNaming,
    /// The source folder.
    pub folder: String,
    /// Whether the source folder's subfolders play too.
    pub include_subdirs: bool,
    /// Whether the files of a folder all go into the open document, in place of `destination`.
    pub place_in_same_document: bool,
    /// What happens to each file or data set afterwards.
    pub destination: BatchDestination,
    /// The destination folder.
    pub destination_folder: String,
    /// Whether the action's Open steps open the batch's file instead of their own.
    pub override_open: bool,
    /// Whether the action's Save steps save into the destination folder.
    pub override_save: bool,
    /// Whether the action's Export steps export into the destination folder.
    pub override_export: bool,
    /// Whether an error ends the batch.
    pub stop_on_error: bool,
    /// Whether the errors are logged to `error_log_path`.
    pub log_errors: bool,
    /// The file the errors are logged to.
    pub error_log_path: String,
}

impl Default for BatchFields {
    fn default() -> Self {
        BatchFields {
            source: BatchSource::default(),
            dataset_file_naming: DatasetNaming::default(),
            folder: String::new(),
            include_subdirs: false,
            place_in_same_document: false,
            destination: BatchDestination::default(),
            destination_folder: String::new(),
            override_open: true,
            override_save: true,
            override_export: true,
            stop_on_error: true,
            log_errors: false,
            error_log_path: String::new(),
        }
    }
}

impl BatchFields {
    /// Whether the batch places its files in the open document: the choice counts for a Folder source.
    fn places(&self) -> bool {
        self.source == BatchSource::Folder && self.place_in_same_document
    }

    /// The destination the batch runs with: None while it places its files in the open document.
    fn destination_in_use(&self) -> BatchDestination {
        if self.places() { BatchDestination::None } else { self.destination }
    }
}

/// Batch asks for no check of its own: its refusals come with OK, from the command.
fn check(_: &BatchFields) -> Option<Label> {
    None
}

/// A path row of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchPath {
    /// The source folder.
    Source,
    /// The destination folder.
    Destination,
    /// The file the errors are logged to.
    ErrorLog,
}

/// The Batch dialog on the dialog host.
pub struct BatchDialog {
    id: DialogId,
    /// Identifies this opening even when another Batch dialog reuses `id`.
    folder_owner: Arc<()>,
    /// The index of the action's set.
    pub set: usize,
    /// The index of the action in its set.
    pub action: usize,
    action_name: String,
    form: Form<BatchFields>,
    /// Whether the batch would save every data set over the same file; the pump reads the action's
    /// steps and gives the answer.
    pub(crate) warn: bool,
    /// The Browse presses the pump has not filed yet.
    asked: Vec<BatchPath>,
}

impl BatchDialog {
    /// The values the controls edit.
    pub(crate) fn fields(&self) -> &BatchFields {
        &self.form.values
    }

    /// The Browse presses since the last call and the opening that made them.
    pub(crate) fn take_asked(&mut self) -> (Arc<()>, Vec<BatchPath>) {
        (self.folder_owner.clone(), std::mem::take(&mut self.asked))
    }

    /// Writes the path the picker answered into its row.
    fn set_path(&mut self, which: BatchPath, path: String) {
        match which {
            BatchPath::Source => self.form.values.folder = path,
            BatchPath::Destination => self.form.values.destination_folder = path,
            BatchPath::ErrorLog => self.form.values.error_log_path = path,
        }
    }
}

/// Open the Batch dialog for the selected action (`set`, `action` index the sets and the set's actions).
pub fn open(app: &mut VectorcraftApp, set: usize, action: usize) -> Result<Value, String> {
    let a = model::flat(&app.ui.actions, set, action).and_then(|flat| app.ui.actions.action(flat)).ok_or("no such action")?;
    if a.steps.is_empty() {
        return Err("the action has no steps".into());
    }
    if a.enabled_steps().next().is_none() {
        return Err("the action has no included steps".into());
    }
    refuse_steps(&included_commands(a))?;
    let dialog = BatchDialog {
        id: dialog_id(KEY),
        folder_owner: Arc::new(()),
        set,
        action,
        action_name: a.name.clone(),
        form: Form::new(BatchFields::default(), check),
        warn: false,
        asked: Vec::new(),
    };
    super::actions::open(app, dialog)?;
    Ok(Value::Null)
}

/// Err when the included steps `commands` hold a step that Batch does not play: a stop, or a View
/// or Window menu step, which acts on the app's windows ([`is_ui_step`]).
fn refuse_steps(commands: &[Value]) -> Result<(), String> {
    if has_stop(commands) {
        return Err("Batch cannot play an action with a stop".into());
    }
    match commands.iter().find(|step| is_ui_step(step)) {
        Some(step) if step.get("command").and_then(Value::as_str).is_some_and(crate::menus::plays_from_window_menu) => {
            Err("Batch cannot play an action with a Window menu step".into())
        }
        Some(_) => Err("Batch cannot play an action with a View menu step".into()),
        None => Ok(()),
    }
}

/// Whether the batch the dialog would run saves every data set over the same file
/// ([`vectorcraft_engine::cmd::fileio::batch_overwrites_one_file`]).
pub(crate) fn overwrites_one_file(app: &VectorcraftApp, set: usize, action: usize, fields: &BatchFields) -> bool {
    let steps = model::flat(&app.ui.actions, set, action).and_then(|flat| app.ui.actions.action(flat)).map_or(&[][..], |a| a.steps.as_slice());
    let commands = steps.iter().map(|step| json!({"command": step.command, "params": step.params})).collect();
    vectorcraft_engine::cmd::fileio::batch_overwrites_one_file(&app.session, &params(fields, "", commands))
}

/// Files the request for `which`; the answer goes to the row of the Batch dialog that asked.
// PLAN: PathRow shows Browse whether or not the host offers pickers; `file_asks::ask` says so when it cannot ask.
pub(crate) fn ask_path(app: &mut VectorcraftApp, owner: Arc<()>, which: BatchPath) {
    let request = match which {
        BatchPath::Source => PickRequest::folder("batch").title(crate::i18n::t("Source Folder")),
        BatchPath::Destination => PickRequest::folder("batch").title(crate::i18n::t("Destination Folder")),
        BatchPath::ErrorLog => PickRequest::save("batch error log")
            .title(crate::i18n::t("Error Log"))
            .file_name("batch-errors.txt")
            .suggested_extension("txt")
            .filter(crate::i18n::t("Text File"), &["txt"]),
    };
    file_asks::ask(app, request, Owner::Free, move |app, picked| {
        if let Some(path) = picked.paths().first()
            && let Some(dialogs) = app.dialogs()
        {
            dialogs.with(|host| {
                if let Some(dialog) = host.get_mut::<BatchDialog>().filter(|d| Arc::ptr_eq(&d.folder_owner, &owner)) {
                    dialog.set_path(which, path.to_string_lossy().into_owned());
                }
            });
        }
        Ok(Value::Null)
    });
}

/// The params of `action.batch` for the choices made: the folder, the file naming, the
/// destination folder and the error log only where the choices use them.
fn params(fields: &BatchFields, action_name: &str, commands: Vec<Value>) -> Value {
    let destination = fields.destination_in_use();
    let mut params = json!({
        "commands": commands,
        "label": action_name,
        "source": fields.source,
        "destination": destination,
        "overrideOpen": fields.override_open,
        "overrideSave": fields.override_save,
        "overrideExport": fields.override_export,
        "stopOnError": fields.stop_on_error,
        "includeSubdirs": fields.include_subdirs,
    });
    if fields.source == BatchSource::Folder {
        params["folder"] = json!(fields.folder);
        params["placeInSameDocument"] = json!(fields.place_in_same_document);
    }
    if names_data_set_files(fields) {
        params["datasetFileNaming"] = json!(fields.dataset_file_naming);
    }
    if destination == BatchDestination::Folder {
        params["destinationFolder"] = json!(fields.destination_folder);
    }
    if fields.log_errors {
        params["errorLogPath"] = json!(fields.error_log_path);
    }
    params
}

/// Whether the File Name choice names the batch's output: a Data Sets source with a
/// destination folder. With None or Save and Close the dialog sends no folder, so no file
/// takes the data set's name.
fn names_data_set_files(fields: &BatchFields) -> bool {
    fields.source == BatchSource::DataSets && fields.destination == BatchDestination::Folder
}

impl ActionDialog for BatchDialog {
    type Answer = (usize, usize, BatchFields);

    fn take_ok(&mut self) -> Option<Self::Answer> {
        self.form.take().map(|fields| (self.set, self.action, fields))
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.form.answer(answer);
    }

    fn run(app: &mut VectorcraftApp, (set, action, fields): Self::Answer) -> Result<(), String> {
        let a: Action = model::flat(&app.ui.actions, set, action).and_then(|flat| app.ui.actions.action(flat)).ok_or("no such action")?.clone();
        let commands = included_commands(&a);
        if commands.is_empty() {
            return Err("the action has no included steps".into());
        }
        refuse_steps(&commands)?;
        if fields.source == BatchSource::Folder && fields.folder.trim().is_empty() {
            return Err("choose a source folder".into());
        }
        if fields.destination_in_use() == BatchDestination::Folder && fields.destination_folder.trim().is_empty() {
            return Err("choose a destination folder".into());
        }
        if fields.log_errors && fields.error_log_path.trim().is_empty() {
            return Err("choose an error log file".into());
        }
        if fields.places() && app.session.active().is_none() {
            return Err("open a document to place the files in".into());
        }
        if fields.source == BatchSource::DataSets && app.session.active().is_none() {
            return Err("open a document with data sets".into());
        }
        let result = app.replay("action.batch", params(&fields, &a.name, commands))?;
        report(app, &result);
        Ok(())
    }
}

/// How many failed files or data sets the message after a batch lists; the rest are counted.
const LISTED_FAILURES: usize = 10;

/// How many characters of a failed file's or data set's error the message shows; a longer error
/// ends in "…".
const ERROR_CHARS: usize = 300;

/// Says in the status bar how many files or data sets the batch `result` processed and how many
/// failed. When any failed, a file to place gave warnings, or the error log could not be written, a
/// message lists each failed one with its error ([`failure_lines`]) and then the warnings
/// ([`warning_lines`]).
fn report(app: &mut VectorcraftApp, result: &Value) {
    let count = result["count"].as_u64().unwrap_or(0);
    let failed = result["failed"].as_u64().unwrap_or(0);
    let summary = if failed == 0 { format!("Batch: {count} processed") } else { format!("Batch: {count} processed, {failed} failed") };
    app.status(summary.clone());
    let lines = [failure_lines(result), warning_lines(result)].concat();
    if !lines.is_empty() {
        super::confirm::tell(app, &crate::i18n::msg(&summary), &lines.join("\n"));
    }
}

/// One line for each warning of a file that the batch `result` placed in the open document, or
/// failed to: the file's path and the warning in the interface language. A warning that the line
/// with the file's error shows is left out; an error past the first [`LISTED_FAILURES`] has no line
/// ([`failure_lines`]). The first [`LISTED_FAILURES`] warnings are listed and a line counts the rest.
fn warning_lines(result: &Value) -> Vec<String> {
    let rows = result["processed"].as_array().into_iter().flatten();
    let mut failures = 0;
    let warnings: Vec<(&str, &str)> = rows
        .flat_map(|row| {
            let path = row["path"].as_str().unwrap_or_default();
            let error = row["error"].as_str();
            failures += usize::from(error.is_some());
            let error = shortened(error.filter(|_| failures <= LISTED_FAILURES).unwrap_or_default());
            let given = row["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str);
            given.filter(move |warning| !error.contains(warning)).map(move |warning| (path, warning))
        })
        .collect();
    listed(&warnings)
}

/// A line for each of the first [`LISTED_FAILURES`] of `messages`, each a source and what is said
/// about it, and a line that counts the rest.
fn listed(messages: &[(&str, &str)]) -> Vec<String> {
    let mut lines: Vec<String> =
        messages.iter().take(LISTED_FAILURES).map(|(source, text)| format!("{source}: {}", shortened(&crate::i18n::msg(text)))).collect();
    let more = messages.len().saturating_sub(LISTED_FAILURES);
    if more > 0 {
        lines.push(crate::i18n::tn(more as u64, "and {n} more", "and {n} more"));
    }
    lines
}

/// One line for each failed file or data set of the batch `result`, in the order the batch ran
/// them: its path or data set name, as it is, and its error in the interface language. The first
/// [`LISTED_FAILURES`] are listed and a line counts the rest; a line says when Stop on Errors
/// ended the batch, and one why the error log could not be written.
fn failure_lines(result: &Value) -> Vec<String> {
    let failures: Vec<(&str, &str)> = result["processed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let error = row["error"].as_str()?;
            Some((row["path"].as_str().or_else(|| row["dataset"].as_str()).unwrap_or_default(), error))
        })
        .collect();
    let mut lines = listed(&failures);
    if result["stopped"] == true {
        lines.push(crate::i18n::t("Stop on Errors ended the batch at this error.").to_owned());
    }
    if let Some(error) = result["errorLogError"].as_str() {
        lines.push(crate::i18n::msg(&format!("The error log was not written: {error}")));
    }
    lines
}

/// `text` cut to [`ERROR_CHARS`] characters, with "…" at the end when it was cut.
fn shortened(text: &str) -> String {
    match text.char_indices().nth(ERROR_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// A row that picks one of `entries` for `value`.
fn select_row<T: Copy + Eq + Hash + std::fmt::Debug + Send + Sync + 'static>(ui: &mut Ui, name: &str, value: &mut T, entries: &[Entry<T>]) {
    Field::new(label(name)).show(ui, |ui, _| {
        Select::new(label(name), Bind::bound(value), entries).show(ui);
    });
}

/// A row with a path field and its Browse button; `asked` takes the press.
fn path_row(ui: &mut Ui, name: &str, value: &mut String, which: BatchPath, asked: &mut Vec<BatchPath>) {
    Field::new(label(name)).show(ui, |ui, _| {
        if PathRow::new(label(name), Bind::bound(value)).show(ui).browse {
            asked.push(which);
        }
    });
}

impl StackDialog for BatchDialog {
    type Result = BatchFields;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<BatchFields>> {
        let sources = [Entry::new(BatchSource::Folder, label("Folder")), Entry::new(BatchSource::DataSets, label("Data Sets"))];
        let destinations = [
            Entry::new(BatchDestination::None, label("None")),
            Entry::new(BatchDestination::SaveAndClose, label("Save and Close")),
            Entry::new(BatchDestination::Folder, label("Folder")),
        ];
        let namings = [
            Entry::new(DatasetNaming::FileNumber, label("File + Number")),
            Entry::new(DatasetNaming::FileDataSetName, label("File + Data Set Name")),
            Entry::new(DatasetNaming::DataSetName, label("Data Set Name")),
        ];
        let (name, warn) = (&self.action_name, self.warn);
        let mut asked = Vec::new();
        let shown = self.form.show(ui, label("Batch"), None, |ui, fields| {
            FieldGroup::new(label("Batch")).show(ui, |ui, _| {
                Text::new(Label::from(name.clone())).show(ui);
                select_row(ui, tl_later!("Play:"), &mut fields.source, &sources);
                if fields.source == BatchSource::Folder {
                    path_row(ui, tl_later!("Source Folder:"), &mut fields.folder, BatchPath::Source, &mut asked);
                    Checkbox::new(Bind::bound(&mut fields.include_subdirs)).label(label(tl_later!("Include All Subdirectories"))).show(ui);
                    Checkbox::new(Bind::bound(&mut fields.place_in_same_document)).label(label(tl_later!("Place Object in Same Document"))).show(ui);
                } else {
                    Text::new(label("Uses every data set of the open document.")).shade(Shade::Muted).show(ui);
                }
                if !fields.places() {
                    select_row(ui, tl_later!("Destination:"), &mut fields.destination, &destinations);
                }
                if fields.destination_in_use() == BatchDestination::Folder {
                    path_row(ui, tl_later!("Destination Folder:"), &mut fields.destination_folder, BatchPath::Destination, &mut asked);
                }
                if names_data_set_files(fields) {
                    select_row(ui, "File Name:", &mut fields.dataset_file_naming, &namings);
                }
            });
            FieldGroup::new(label("Overrides")).show(ui, |ui, _| {
                Checkbox::new(Bind::bound(&mut fields.override_open)).label(label(tl_later!("Override Action \"Open\" Commands"))).show(ui);
                Checkbox::new(Bind::bound(&mut fields.override_save)).label(label(tl_later!("Override Action \"Save\" Commands"))).show(ui);
                Checkbox::new(Bind::bound(&mut fields.override_export)).label(label(tl_later!("Override Action \"Export\" Commands"))).show(ui);
                Checkbox::new(Bind::bound(&mut fields.stop_on_error)).label(label(tl_later!("Stop on Errors"))).show(ui);
                Checkbox::new(Bind::bound(&mut fields.log_errors)).label(label(tl_later!("Log Errors to File"))).show(ui);
                if fields.log_errors {
                    path_row(ui, tl_later!("Error Log:"), &mut fields.error_log_path, BatchPath::ErrorLog, &mut asked);
                }
            });
            if warn {
                Text::new(label("Each data set saves over the same file, which keeps only the last data set.")).shade(Shade::Muted).show(ui);
            }
        });
        self.asked.extend(asked);
        shown
    }

    fn confirm(&mut self, _: &Context) -> Option<BatchFields> {
        self.form.confirm()
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.form.held_state()
    }

    fn json_fields(&self) -> Option<Value> {
        Some(merged(self.form.json_fields()?, json!({"set": self.set, "action": self.action, "actionName": self.action_name})))
    }

    fn set_json_field(&mut self, ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        let rejected = || FieldRefusal::Rejects(&value).message(field);
        match field {
            "set" | "action" => {
                let mut index = None;
                set_index(&mut index, field, &value)?;
                let index = index.ok_or_else(rejected)?;
                if field == "set" {
                    self.set = index
                } else {
                    self.action = index
                }
                Ok(())
            }
            "actionName" => {
                self.action_name = value.as_str().ok_or_else(rejected)?.to_owned();
                Ok(())
            }
            _ => self.form.set_field(ctx, field, value),
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::automation::actions::{Action, ActionStep};
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::Session;

    use super::*;
    use crate::dialogs::actions::pump;
    use crate::tests::panel_harness::Panel;

    /// An app with one set holding `steps` as the action "Draw", and a window to show dialogs in.
    fn app_with(steps: Vec<ActionStep>) -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.ui.actions = Default::default();
        app.ui.actions.push(Action { set: Some("Test".into()), ..Action::new("Draw", steps) }).unwrap();
        app
    }

    /// Sets the open dialog's fields as `ui.dialog.set` does.
    fn set_fields(app: &VectorcraftApp, fields: &[(&str, Value)]) {
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|host| {
            for (field, value) in fields {
                host.get_mut::<BatchDialog>().unwrap().set_json_field(&ctx, field, value.clone()).unwrap();
            }
        });
    }

    #[test]
    fn batch_folder_answers_belong_to_the_dialog_that_asked() {
        let step = ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        let mut app = app_with(vec![step]);
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let request_folders = |app: &mut VectorcraftApp| {
            dialogs.with(|host| host.get_mut::<BatchDialog>().unwrap().asked.extend([BatchPath::Source, BatchPath::Destination]));
            pump(app, &ctx);
        };
        let folders = || {
            dialogs.with(|host| {
                let fields = host.get::<BatchDialog>().unwrap().fields();
                (fields.folder.clone(), fields.destination_folder.clone())
            })
        };
        let answer = |app: &mut VectorcraftApp, source: &str, destination: &str| {
            picker.answer(&[destination]);
            picker.answer(&[source]);
            file_asks::poll(app);
        };

        open(&mut app, 0, 0).unwrap();
        request_folders(&mut app);
        assert_eq!(picker.requests().len(), 2);
        dialogs.with(|host| host.cancel::<BatchDialog>(&ctx));
        open(&mut app, 0, 0).unwrap();
        set_fields(&app, &[("folder", json!("new-source")), ("destinationFolder", json!("new-destination"))]);
        answer(&mut app, "old-source", "old-destination");
        assert_eq!(folders(), ("new-source".into(), "new-destination".into()));

        request_folders(&mut app);
        assert_eq!(picker.requests().len(), 4);
        answer(&mut app, "picked-source", "picked-destination");
        assert_eq!(folders(), ("picked-source".into(), "picked-destination".into()));
    }

    /// Batch plays an action recorded with a key its command no longer reads, as Play does.
    #[test]
    fn an_action_with_a_key_no_longer_read_still_plays_in_a_batch() {
        let old = json!({"x": 10, "y": 10, "width": 20, "height": 20, "cornerStyle": "round"});
        let mut app = app_with(vec![ActionStep::new("shape.rectangle", old.clone())]);
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("dataset.new", json!({"name": "a"})).unwrap();
        assert!(app.run("shape.rectangle", old).is_err());
        open(&mut app, 0, 0).unwrap();
        set_fields(&app, &[("source", json!("datasets")), ("destination", json!("none"))]);
        let ctx = app.ui_ctx.clone().unwrap();
        // OK files the choices, the pump answers them, and the next OK closes the dialog with them.
        assert!(!app.dialogs().unwrap().with(|host| host.confirm::<BatchDialog>(&ctx)));
        pump(&mut app, &ctx);
        assert!(app.dialogs().unwrap().with(|host| host.confirm::<BatchDialog>(&ctx)));
        assert!(!app.dialogs().unwrap().with(|host| host.is_open::<BatchDialog>()));
        assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
        assert!(!app.session.replaying());
    }

    #[test]
    fn canceled_choices_keep_the_batch_source_destination_and_file_name() {
        let mut app = app_with(vec![ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))]);
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("dataset.new", json!({"name": "a"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), 0, 0).unwrap();
        set_fields(&panel.app(), &[("source", json!("datasets"))]);
        panel.frame();
        let fields = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<BatchDialog>().unwrap().fields().clone());
        let is_open = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
        let original = fields(&panel);
        for (name, key) in [("Play", Key::ArrowUp), ("Destination", Key::ArrowUp), ("File Name", Key::ArrowDown)] {
            panel.click_role(name, Role::COMBO_BOX);
            panel.key(key, Modifiers::NONE);
            assert_ne!(fields(&panel), original, "the popup previews {name}");
            panel.key(Key::Escape, Modifiers::NONE);
            panel.frame();
            assert!(is_open(&panel), "Escape closes only the {name} popup");
            assert_eq!(fields(&panel), original, "Escape restores {name}");
        }
        panel.click_role("Destination", Role::COMBO_BOX);
        panel.key(Key::Home, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let chosen = fields(&panel);
        assert_eq!((chosen.source, chosen.destination), (BatchSource::DataSets, BatchDestination::None));
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel));
        let app = panel.app();
        assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
        assert!(!app.session.replaying());
    }

    /// Runs the action "Draw" as a batch from the dialog with `fields`, pressing OK in a panel, and
    /// gives the panel after the frames that close the dialog and show what follows it.
    fn batch_in_panel(app: VectorcraftApp, fields: &[(&str, Value)]) -> Panel {
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), 0, 0).unwrap();
        set_fields(&panel.app(), fields);
        panel.frame();
        panel.click("OK");
        for _ in 0..4 {
            panel.frame();
        }
        assert!(!panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>()));
        panel
    }

    /// The message the batch left: its text and its lines, one for each failed source.
    fn told(panel: &Panel) -> Option<(String, Vec<String>)> {
        panel.app().told.0.last().map(|(message, detail)| (message.clone(), detail.lines().map(str::to_owned).collect()))
    }

    /// An app holding the action "Draw" with `steps` and a document with the data sets `names`.
    fn with_data_sets(steps: Vec<ActionStep>, names: &[String]) -> VectorcraftApp {
        let mut app = app_with(steps);
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        for name in names {
            app.run("dataset.new", json!({"name": name})).unwrap();
        }
        app
    }

    /// A step that fails on every document: Align with nothing selected.
    fn failing_align() -> ActionStep {
        ActionStep::new("object.align", json!({}))
    }

    #[test]
    fn a_file_that_fails_is_listed_with_its_error() {
        let folder = std::env::temp_dir().join(format!("vc-ui-batch-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="40" height="30"/></svg>"#;
        std::fs::write(folder.join("a.svg"), svg).unwrap();
        std::fs::write(folder.join("b.svg"), "not an svg").unwrap();
        let app = app_with(vec![ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))]);
        let fields = [("folder", json!(folder.to_string_lossy())), ("destination", json!("none")), ("stopOnError", json!(false))];
        let panel = batch_in_panel(app, &fields);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(panel.app().ui.status, "Batch: 2 processed, 1 failed");
        let (message, lines) = told(&panel).expect("a message lists the failed file");
        assert_eq!(message, "Batch: 2 processed, 1 failed");
        let bad = folder.join("b.svg").to_string_lossy().into_owned();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let error = lines[0].strip_prefix(&format!("{bad}: ")).unwrap_or_else(|| panic!("{lines:?}"));
        assert!(!error.is_empty() && !error.contains("action step"), "the open's own error: {lines:?}");
        assert!(panel.texts().iter().any(|(text, _)| text.contains(&lines[0])), "the message shows the line");
    }

    /// Place Object in Same Document shows for a Folder source and takes the place of Destination,
    /// whose choice is kept.
    #[test]
    fn place_in_same_document_replaces_the_destination() {
        const PLACE: &str = "Place Object in Same Document";
        let app = with_data_sets(vec![failing_align()], &["Alpha".to_string()]);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), 0, 0).unwrap();
        set_fields(&panel.app(), &[("source", json!("folder")), ("destination", json!("folder")), ("destinationFolder", json!("/out"))]);
        panel.frame();
        let fields = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<BatchDialog>().unwrap().fields().clone());
        assert!(panel.shows_role("Destination", Role::COMBO_BOX));
        assert_eq!(params(&fields(&panel), "Draw", vec![])["placeInSameDocument"], false);
        panel.click(PLACE);
        panel.frame();
        assert!(fields(&panel).place_in_same_document);
        assert!(!panel.shows_role("Destination", Role::COMBO_BOX));
        assert!(panel.painted("Destination Folder:").is_empty());
        let sent = params(&fields(&panel), "Draw", vec![]);
        assert_eq!((&sent["placeInSameDocument"], &sent["destination"]), (&json!(true), &json!("none")));
        assert!(sent.get("destinationFolder").is_none(), "{sent}");

        set_fields(&panel.app(), &[("source", json!("datasets"))]);
        panel.frame();
        assert!(!panel.shows_role(PLACE, Role::CHECK_BOX));
        assert!(panel.shows_role("Destination", Role::COMBO_BOX));
        let sent = params(&fields(&panel), "Draw", vec![]);
        assert!(sent.get("placeInSameDocument").is_none(), "{sent}");
        assert_eq!((&sent["destination"], &sent["destinationFolder"]), (&json!("folder"), &json!("/out")));
    }

    #[test]
    fn place_in_same_document_puts_the_files_in_the_open_document() {
        let folder = vectorcraft_testkit::TempDir::new("ui-batch-place");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="40" height="30"/></svg>"#;
        for name in ["a.svg", "b.svg"] {
            std::fs::write(folder.join(name), svg).unwrap();
        }
        let step = || ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        let fields = [("folder", json!(folder.to_string_lossy())), ("placeInSameDocument", json!(true))];
        let panel = batch_in_panel(with_data_sets(vec![step()], &[]), &fields);
        assert_eq!(panel.app().ui.status, "Batch: 2 processed");
        assert_eq!(panel.app().session.documents().len(), 1);
        assert_eq!(panel.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), 2);

        assert!(told(&panel).is_none());

        let linked = svg.replace("</svg>", r#"<image href="gone.png" x="60" width="20" height="20"/></svg>"#);
        std::fs::write(folder.join("b.svg"), linked).unwrap();
        let panel = batch_in_panel(with_data_sets(vec![step()], &[]), &fields);
        let (message, lines) = told(&panel).expect("a message gives the warnings of the placed file");
        assert_eq!(message, "Batch: 2 processed");
        assert!(!lines.is_empty());
        for line in &lines {
            assert!(line.contains("b.svg: "), "{lines:?}");
        }
        assert!(lines.iter().any(|line| line.contains("gone.png")), "{lines:?}");

        let mut panel = Panel::new(app_with(vec![step()]), crate::tests::picks::dialogs);
        open(&mut panel.app(), 0, 0).unwrap();
        set_fields(&panel.app(), &fields);
        panel.frame();
        panel.click("OK");
        for _ in 0..4 {
            panel.frame();
        }
        let is_open = panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
        assert!(is_open, "without a document the dialog stays open");
        assert!(panel.app().session.active().is_none());
    }

    /// The warnings of a file that failed are listed, without those its error gives.
    #[test]
    fn the_warnings_of_a_failed_file_are_listed_once() {
        let row = json!({"path": "a.dxf", "error": "`a.dxf` has no art to place: no reference", "warnings": ["no reference", "no font"]});
        assert_eq!(warning_lines(&json!({"processed": [row]})), ["a.dxf: no font"]);
    }

    /// A warning is left out for the error that gives it only when the message lists that error.
    #[test]
    fn the_warnings_of_a_failure_that_is_only_counted_are_listed() {
        let row = |n: usize| json!({"path": format!("{n}.dxf"), "error": "no art to place: no reference", "warnings": ["no reference"]});
        let placed = json!({"path": "placed.svg", "result": {}});
        let rows: Vec<Value> = std::iter::once(placed).chain((1..=LISTED_FAILURES + 1).map(row)).collect();
        let result = json!({"processed": rows});
        let last = LISTED_FAILURES + 1;
        assert!(!failure_lines(&result).iter().any(|line| line.starts_with(&format!("{last}.dxf"))));
        assert_eq!(warning_lines(&result), [format!("{last}.dxf: no reference")]);
    }

    #[test]
    fn a_data_set_that_fails_is_listed_with_its_step_error() {
        let names = ["Alpha".to_string(), "Beta".to_string()];
        for (stop, listed) in [(false, vec!["Alpha", "Beta"]), (true, vec!["Alpha"])] {
            let app = with_data_sets(vec![failing_align()], &names);
            let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none")), ("stopOnError", json!(stop))]);
            let (message, lines) = told(&panel).expect("a message lists the failed data sets");
            assert_eq!(message, format!("Batch: {} processed, {} failed", listed.len(), listed.len()));
            for (line, name) in lines.iter().zip(&listed) {
                assert!(line.starts_with(&format!("{name}: action step 1 (`object.align`) failed: ")), "{lines:?}");
            }
            let stopped = lines.last().is_some_and(|line| line == "Stop on Errors ended the batch at this error.");
            assert_eq!(lines.len(), listed.len() + usize::from(stop), "{lines:?}");
            assert_eq!(stopped, stop, "{lines:?}");
        }
    }

    #[test]
    fn many_failures_list_the_first_and_count_the_rest() {
        let names: Vec<String> = (1..=25).map(|n| format!("Set {n}")).collect();
        let app = with_data_sets(vec![failing_align()], &names);
        let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none")), ("stopOnError", json!(false))]);
        let (message, lines) = told(&panel).expect("a message lists the failed data sets");
        assert_eq!(message, "Batch: 25 processed, 25 failed");
        assert_eq!(lines.len(), LISTED_FAILURES + 1, "{lines:?}");
        for (line, name) in lines[..LISTED_FAILURES].iter().zip(&names) {
            assert!(line.starts_with(&format!("{name}: action step 1")), "{lines:?}");
        }
        assert_eq!(lines[LISTED_FAILURES], "and 15 more");
    }

    #[test]
    fn a_batch_without_failures_shows_only_the_counts() {
        let step = ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        let app = with_data_sets(vec![step], &["Alpha".to_string()]);
        let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none"))]);
        assert_eq!(panel.app().ui.status, "Batch: 1 processed");
        assert!(told(&panel).is_none());
        assert!(!panel.app().any_dialog_open());
    }

    /// Log Errors to File shows the Error Log row, whose Browse… asks where to save the log; OK
    /// without a file keeps the dialog open.
    #[test]
    fn the_dialog_logs_errors_to_the_chosen_file() {
        let folder = std::env::temp_dir().join(format!("vc-ui-batch-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let log = folder.join("errors.txt");
        let mut app = with_data_sets(vec![failing_align()], &["Alpha".to_string()]);
        let picker = crate::tests::picks::scripted(&mut app);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), 0, 0).unwrap();
        set_fields(&panel.app(), &[("source", json!("datasets")), ("destination", json!("none"))]);
        panel.frame();
        let is_open = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
        let browses = |panel: &Panel| panel.texts().iter().filter(|(text, _)| text == "Browse…").count();
        assert_eq!(browses(&panel), 0, "the row waits for the checkbox");
        panel.click_role("Log Errors to File", Role::CHECK_BOX);
        assert_eq!(browses(&panel), 1);
        panel.click("OK");
        panel.frame();
        assert!(is_open(&panel), "a log needs a file");
        assert!(told(&panel).is_none(), "nothing played");

        panel.click("Browse…");
        panel.frame();
        let requests = picker.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].kind, craft::host::PickKind::Save);
        picker.answer_saved(&log.to_string_lossy(), None);
        file_asks::poll(&mut panel.app());
        panel.frame();
        panel.click("OK");
        for _ in 0..4 {
            panel.frame();
        }
        assert!(!is_open(&panel));
        let text = std::fs::read_to_string(&log);
        let _ = std::fs::remove_dir_all(&folder);
        let text = text.unwrap();
        assert!(text.starts_with("Batch: Draw\nAlpha: action step 1 (`object.align`) failed: "), "{text}");
    }

    #[test]
    fn the_error_log_is_sent_only_with_its_checkbox() {
        let mut fields = BatchFields { error_log_path: "/x/errors.txt".into(), ..BatchFields::default() };
        assert!(params(&fields, "Test", vec![]).get("errorLogPath").is_none());
        fields.log_errors = true;
        assert_eq!(params(&fields, "Test", vec![])["errorLogPath"], "/x/errors.txt");
    }

    /// A log that could not be written is told even when every file played.
    #[test]
    fn a_log_that_was_not_written_is_told() {
        let mut app = app_with(vec![failing_align()]);
        let result = json!({"processed": [{"dataset": "Alpha"}], "count": 1, "failed": 0, "stopped": false, "errorLogError": "/x/errors.txt: full"});
        report(&mut app, &result);
        assert_eq!(app.ui.status, "Batch: 1 processed");
        let (message, detail) = app.told.0.last().expect("a message tells about the log");
        assert_eq!((message.as_str(), detail.as_str()), ("Batch: 1 processed", "The error log was not written: /x/errors.txt: full"));
    }

    #[test]
    fn a_long_error_is_cut_short() {
        let long = "é".repeat(ERROR_CHARS + 50);
        let result = json!({
            "processed": [{"path": "/in/a.svg", "error": long}, {"path": "/in/b.svg"}, {"dataset": "Alpha", "error": "short"}],
            "count": 3, "failed": 2, "stopped": false,
        });
        let lines = failure_lines(&result);
        assert_eq!(lines, [format!("/in/a.svg: {}…", "é".repeat(ERROR_CHARS)), "Alpha: short".to_string()]);
        assert_eq!(shortened(&"é".repeat(ERROR_CHARS)), "é".repeat(ERROR_CHARS), "an error of the length is kept whole");
    }

    #[test]
    fn data_set_naming_params_follow_dialog_choice() {
        let mut fields = BatchFields::default();
        assert_eq!(fields.dataset_file_naming, DatasetNaming::FileNumber);
        fields.source = BatchSource::DataSets;
        for (choice, name) in [
            (DatasetNaming::FileNumber, "fileNumber"),
            (DatasetNaming::FileDataSetName, "fileDataSetName"),
            (DatasetNaming::DataSetName, "dataSetName"),
        ] {
            fields.dataset_file_naming = choice;
            assert_eq!(params(&fields, "Test", vec![])["datasetFileNaming"], name);
        }
        fields.dataset_file_naming = DatasetNaming::DataSetName;
        for destination in [BatchDestination::None, BatchDestination::SaveAndClose] {
            fields.destination = destination;
            let p = params(&fields, "Test", vec![]);
            assert!(p.get("datasetFileNaming").is_none(), "{destination:?}: {p}");
            assert!(p.get("destinationFolder").is_none(), "{destination:?}: {p}");
        }
        fields.destination = BatchDestination::Folder;
        fields.source = BatchSource::Folder;
        assert!(params(&fields, "Test", vec![]).get("datasetFileNaming").is_none());
    }

    #[test]
    fn data_sets_warn_about_a_recorded_save_left_in_place() {
        let save = ActionStep::new("document.save", json!({"path": "/x/a.vectorcraft"}));
        let app = app_with(vec![save]);
        let warns = |source, destination, override_save| {
            let fields = BatchFields { source, destination, override_save, destination_folder: "/out".into(), ..BatchFields::default() };
            overwrites_one_file(&app, 0, 0, &fields)
        };
        let (folder, data_sets) = (BatchSource::Folder, BatchSource::DataSets);
        assert!(!warns(folder, BatchDestination::None, true), "a folder source opens a file per pass");
        assert!(warns(data_sets, BatchDestination::None, true));
        assert!(warns(data_sets, BatchDestination::SaveAndClose, true));
        assert!(!warns(data_sets, BatchDestination::Folder, true), "Override Save points the save into the folder");
        assert!(warns(data_sets, BatchDestination::Folder, false));
    }
}
