//! File → File Info: the document title, author, description, rating, keywords (chips) and
//! copyright, with the created and modified dates.
//!
//! Fields: what `file.info` reports (and takes back) plus `__keyword`, the keyword being typed
//! (OK keeps it too). OK writes the edited fields over the document's current fields and adds the
//! keyword being typed to the keywords, in one `file.info` undo step. Setting a field through
//! automation counts as an edit even if the value stays the same. On an error the dialog stays open
//! and says why.
//!
//! The ≡ menu at the top saves the fields as a metadata template (`file.info.saveTemplate`), imports
//! one (`file.info.applyTemplate`, after a choice of how to merge it into the fields), lists the
//! templates of the metadata templates folder and shows that folder. Before merging a template,
//! the dialog refreshes unedited fields from its document when that document is active. It also
//! adds the keyword being typed to the keywords, which counts as an edit of them.
//! The dialog files requests for listing, saving, merging and showing the folder for [`pump`] to run.

use std::path::PathBuf;

use craft::behavior::IconId;
use craft::host::{Host, PickId, PickKind, PickRequest, Picked};
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::{Radio, RadioGroup, Rating};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing, Trigger, clicked};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id};
use craft::ui::display::Divider;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{FormCx, FormDialog};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::measure;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::sections::GroupBox;
use craft::ui::text::{ChipField, SelectableText, TextField};
use serde_json::{Map, Value, json};
use vectorcraft_doc::CopyrightStatus;
use vectorcraft_doc::metadata::MAX_RATING;

use crate::{VectorcraftApp, file_asks};

/// The key of the File Info dialog on the host.
const KEY: &str = "fileInfo";
/// The keyword being typed, as automation sets and reads it.
const PENDING: &str = "__keyword";
/// The merge choices, as `file.info.applyTemplate` names them.
const MODES: [&str; 3] = ["replace", "keep", "append"];
/// The extension of a metadata template file.
const XMP_EXT: &str = "xmp";
/// What the host remembers the folder of a template pick under.
const PURPOSE: &str = "metadata-template";

/// What `file.info` reports and takes back: field name to value.
type Info = Map<String, Value>;
/// What OK files for the app to write: the edited fields and the keyword being typed.
type Filed = (Info, String);

/// Open File Info on the active document's.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let fields = document_fields(app)?;
    let source = app.session.active().ok_or("no document")?;
    let document = (source.uid, source.reverts);
    let ok = |app: &mut VectorcraftApp, ((uid, generation), fields, typed): &((u64, u64), Info, String)| {
        let source = app.session.active().filter(|st| st.uid == *uid).ok_or(tl!("File Info can only change the document it was opened for."))?;
        if source.reverts != *generation {
            return Err(tl!("Reopen File Info after reverting the drawing").into());
        }
        let mut filed = document_fields(app)?;
        filed.extend(fields.clone());
        app.run("file.info", Value::Object(with_keywords(&filed, typed))).map(|_| ())
    };
    crate::dialogs::host::open_held(app, FileInfoDialog::new(document, fields), ok).ok_or("no window")?;
    Ok(Value::Null)
}

/// The active document's File Info.
fn document_fields(app: &mut VectorcraftApp) -> Result<Info, String> {
    let fields = app.session.execute("file.info", &json!({})).map_err(|e| e.to_string())?;
    fields.as_object().cloned().ok_or_else(|| "file.info gave no fields".into())
}

/// The entries of `fields` that were edited in the dialog: those that differ from `opened`
/// ([`FileInfoDialog::opened`]).
fn edits(opened: &Info, fields: &Info) -> Info {
    fields.iter().filter(|(key, value)| opened.get(*key) != Some(*value)).map(|(key, value)| (key.clone(), value.clone())).collect()
}

/// The keywords in `fields`.
fn keywords(fields: &Info) -> Vec<String> {
    fields.get("keywords").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// `list` with each of `typed` appended unless the list holds it already, ignoring case: the one rule for
/// the chips the field commits and the draft OK keeps.
fn merge_keywords<'a>(mut list: Vec<String>, typed: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    for k in typed {
        if !list.iter().any(|o| o.to_lowercase() == k.to_lowercase()) {
            list.push(k.to_string());
        }
    }
    list
}

/// The keywords typed in `draft`, which commas or semicolons separate.
fn typed_keywords(draft: &str) -> impl Iterator<Item = &str> {
    draft.split([',', ';']).map(str::trim).filter(|k| !k.is_empty())
}

/// `fields` with the keywords typed in `draft` added to the list.
fn with_keywords(fields: &Info, draft: &str) -> Info {
    let mut fields = fields.clone();
    let list = merge_keywords(keywords(&fields), typed_keywords(draft));
    fields.insert("keywords".into(), json!(list));
    fields
}

/// The text under `key`, empty when there is none.
fn text_of(fields: &Info, key: &str) -> String {
    fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// A source for `applyTemplate`: `{key: value}`.
fn source(key: &str, value: String) -> Info {
    let mut source = Info::new();
    source.insert(key.into(), json!(value));
    source
}

/// What the dialog asks the session for, run by [`pump`].
enum Request {
    /// List the templates of the metadata templates folder.
    List,
    /// Show the metadata templates folder.
    Folder,
    /// Save the fields as a template at the path the save pick answered. `unasked`: no file was there when it answered
    /// ([`file_asks::as_picked`]).
    SaveTo { path: PathBuf, unasked: bool },
    /// A browser picker returned a template larger than the import limit.
    TemplateTooLarge,
    /// Download the current draft as a template, without requiring a filesystem path.
    Download,
    /// Merge the template `source` into the fields as `mode` says.
    Import { source: Info, mode: &'static str },
}

/// The kind of file pick the Templates menu asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Save,
    Open,
}

/// What a click in the Templates menu chose.
enum Chosen {
    Pick(Pick),
    Template(String),
    Folder,
}

/// The Templates menu's state: what the app told the dialog about templates, the pick in flight and the requests for
/// [`pump`].
#[derive(Default)]
struct Templates {
    can_save: bool,
    web_save: bool,
    can_open: bool,
    has_folder: bool,
    /// The metadata templates folder, where the save pick starts, once listed.
    folder: Option<String>,
    /// The listed templates: `(label, file)`, the label being the name, or the file name where two templates share a name.
    listed: Vec<(String, String)>,
    ticket: Option<(PickId, Pick)>,
    requests: Vec<Request>,
}

impl Templates {
    /// Takes the answer of the pick in flight: an imported template waits for its merge choice, a save path goes to the pump.
    fn answer(&mut self, ctx: &egui::Context, cx: &FormCx<'_, '_>, import: &mut Option<Info>) {
        // A measuring run leaves the answer for the real run of the body.
        if let Some((id, kind)) = self.ticket
            && !measure::active(ctx)
            && let Some((answer, unasked)) = cx.env.host().and_then(|host| host.files().take_answer_unasked(id))
        {
            self.ticket = None;
            if let (Pick::Open, Picked::Contents(files)) = (kind, &answer) {
                let Some((_, bytes)) = files.first() else { return };
                if bytes.len() > vectorcraft_pdf::MAX_TEMPLATE_BYTES {
                    self.requests.push(Request::TemplateTooLarge);
                } else {
                    *import = Some(source("dataBase64", vectorcraft_format::base64_encode(bytes)));
                }
                return;
            }
            let Some(path) = answer.first_path() else { return };
            match kind {
                Pick::Open => *import = Some(source("path", path.to_string_lossy().into_owned())),
                Pick::Save => self.requests.push(Request::SaveTo { path, unasked }),
            }
        }
    }

    /// Files a pick of `kind`; a save suggests `title` as the name.
    fn pick(&mut self, cx: &FormCx<'_, '_>, kind: Pick, title: &str) {
        let Some(host) = cx.env.host().cloned() else { return };
        if let Some((old, _)) = self.ticket.take() {
            host.files().forget(old);
        }
        let request = match (kind, &self.folder) {
            (Pick::Open, _) => PickRequest::open(PURPOSE),
            (Pick::Save, folder) => {
                let request = PickRequest::save(PURPOSE).file_name(format!("{}.{XMP_EXT}", title.trim())).suggested_extension(XMP_EXT);
                match folder {
                    Some(folder) => request.directory(folder),
                    None => request,
                }
            }
        };
        let request = request.filter(tl!("XMP metadata templates"), &[XMP_EXT]);
        self.ticket = Some((host.files().pick(request), kind));
    }

    /// The ≡ menu at the top: Save Metadata Template…, Import…, the listed templates and Templates Folder.
    fn menu(&mut self, ui: &mut egui::Ui, cx: &FormCx<'_, '_>, title: &str, import: &mut Option<Info>) {
        let button = IconButton::new(IconId::new("menu")).label(tl!("Templates")).show(ui);
        // Listed once as the menu opens, not on every frame it shows.
        if clicked(&button) {
            self.requests.push(Request::List);
        }
        let mut chosen = None;
        let _ = Menu::new(tl!("Templates")).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
            if self.can_save && MenuItem::new(tl!("Save Metadata Template…")).show(ui).ran {
                chosen = Some(Chosen::Pick(Pick::Save));
            }
            if self.can_open && MenuItem::new(tl!("Import…")).show(ui).ran {
                chosen = Some(Chosen::Pick(Pick::Open));
            }
            if !self.listed.is_empty() {
                Divider::horizontal().show(ui);
                for (label, file) in &self.listed {
                    if MenuItem::new(label.clone()).show(ui).ran {
                        chosen = Some(Chosen::Template(file.clone()));
                    }
                }
            }
            if self.has_folder {
                Divider::horizontal().show(ui);
                if MenuItem::new(tl!("Templates Folder")).show(ui).ran {
                    chosen = Some(Chosen::Folder);
                }
            }
        });
        match chosen {
            Some(Chosen::Pick(Pick::Save)) if self.web_save => self.requests.push(Request::Download),
            Some(Chosen::Pick(kind)) => self.pick(cx, kind, title),
            Some(Chosen::Template(file)) => wait_for_template(import, file),
            Some(Chosen::Folder) => self.requests.push(Request::Folder),
            None => {}
        }
    }
}

/// The File Info dialog: a form over the fields `file.info` reports, whose OK is held for the app.
pub(crate) struct FileInfoDialog {
    id: DialogId,
    document: (u64, u64),
    open: bool,
    /// OK files its answer for the app instead of closing ([`HoldsOk::held_ok`]).
    hold: bool,
    value: Info,
    /// The document's fields as the dialog last read them. It leaves out the fields that count as edited whatever their
    /// value is: those set through automation, and those already edited when a template was imported.
    opened: Info,
    /// The keyword being typed that automation set; OK keeps it with the chips.
    keyword: String,
    /// The template waiting for a merge choice: `{path}` or `{name}`.
    import: Option<Info>,
    /// The merge choice for [`import`](Self::import).
    import_mode: &'static str,
    templates: Templates,
    held: HeldAnswer<Filed>,
}

impl FileInfoDialog {
    fn new(document: (u64, u64), value: Info) -> Self {
        FileInfoDialog {
            id: dialog_id(KEY),
            document,
            open: true,
            hold: false,
            opened: value.clone(),
            value,
            keyword: String::new(),
            import: None,
            import_mode: "keep",
            templates: Templates::default(),
            held: HeldAnswer::new(),
        }
    }

    /// The form's fields with the typed keyword added.
    fn filed_fields(&self) -> Info {
        with_keywords(&self.value, &self.keyword)
    }

    /// The requests filed since the last call.
    fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.templates.requests)
    }

    /// The rows of the form. The rows above the boxes, and the rows in each box, share one label column, so their
    /// controls start at one x. The text fields, Keywords and Copyright Status fill their rows; Rating and the dates
    /// keep their own width.
    fn rows(ui: &mut egui::Ui, fields: &mut Info) {
        FieldGroup::new(tl!("File Info")).show(ui, |ui, _| {
            for (key, label) in [("title", tl!("Document Title:")), ("author", tl!("Author:")), ("authorTitle", tl!("Author Title:"))] {
                text_row(ui, fields, key, label, 1);
            }
            text_row(ui, fields, "description", tl!("Description:"), 3);
            let mut stars = fields.get("rating").and_then(Value::as_u64).and_then(|r| u8::try_from(r).ok()).unwrap_or(0);
            let shown = stars;
            Field::new(tl!("Rating:")).show(ui, |ui, _| {
                Rating::new(Bind::bound(&mut stars), MAX_RATING).show(ui);
            });
            if stars != shown {
                fields.insert("rating".into(), json!(stars));
            }
            let mut list = keywords(fields);
            Field::new(tl!("Keywords:")).show(ui, |ui, _| {
                ChipField::new(tl!("Keywords:"), Bind::bound(&mut list)).show(ui);
            });
            let list = merge_keywords(Vec::new(), list.iter().map(String::as_str));
            if list != keywords(fields) {
                fields.insert("keywords".into(), json!(list));
            }
        });
        GroupBox::new(tl!("Copyright"), None).show(ui, |ui, _| {
            FieldGroup::new(tl!("Copyright")).show(ui, |ui, _| {
                let entries: Vec<Entry<String>> = CopyrightStatus::ALL.iter().map(|c| Entry::new(c.id().to_string(), tl!(c.label()))).collect();
                let mut status = text_of(fields, "copyrightStatus");
                let shown = status.clone();
                Field::new(tl!("Copyright Status:")).show(ui, |ui, _| {
                    Select::new(tl!("Copyright Status:"), Bind::bound(&mut status), &entries).sizing(Sizing::FillWidth).show(ui);
                });
                if status != shown {
                    fields.insert("copyrightStatus".into(), json!(status));
                }
                text_row(ui, fields, "copyrightNotice", tl!("Copyright Notice:"), 2);
                text_row(ui, fields, "copyrightUrl", tl!("Copyright Info URL:"), 1);
            });
        });
        GroupBox::new(tl!("Dates"), None).show(ui, |ui, _| {
            FieldGroup::new(tl!("Dates")).show(ui, |ui, _| {
                for (key, label) in [("created", tl!("Created:")), ("modified", tl!("Modified:"))] {
                    // ISO 8601 UTC from the engine, shown as "2026-10-05 14:03:00 UTC".
                    let shown = fields
                        .get(key)
                        .and_then(Value::as_str)
                        .map_or_else(|| "—".to_string(), |s| format!("{} UTC", s.replace('T', " ").trim_end_matches('Z')));
                    Field::new(label).show(ui, |ui, _| {
                        SelectableText::new(label, &shown).show(ui);
                    });
                }
            });
        });
    }
}

/// Waits for the merge choice of the listed template `file`; `file.info.applyTemplate` takes a listed template's
/// file name as its `name`.
fn wait_for_template(import: &mut Option<Info>, file: String) {
    *import = Some(source("name", file));
}

/// Picks the merge choice `name` names into `mode`; `false` when it is none of [`MODES`].
fn choose_mode(mode: &mut &'static str, name: &str) -> bool {
    let Some(chosen) = MODES.into_iter().find(|m| *m == name) else { return false };
    *mode = chosen;
    true
}

/// The merge choice's OK: asks [`pump`] to merge the waiting template into the fields.
fn ask_import(templates: &mut Templates, import: &Option<Info>, mode: &'static str) {
    if let Some(source) = import.clone() {
        templates.requests.push(Request::Import { source, mode });
    }
}

/// A text row `label` over the string under `key`, `lines` lines tall. The field ends at the end edge of the form.
fn text_row(ui: &mut egui::Ui, fields: &mut Info, key: &str, label: &'static str, lines: usize) {
    let mut text = text_of(fields, key);
    let shown = text.clone();
    Field::new(label).show(ui, |ui, _| {
        let field = TextField::new(label, Bind::bound(&mut text)).sizing(Sizing::FillWidth);
        if lines > 1 {
            field.lines(lines).show(ui)
        } else {
            field.show(ui)
        };
    });
    if text != shown {
        fields.insert(key.into(), json!(text));
    }
}

/// The merge choice for a template waiting to be imported: `Some(true)` for OK, which merges it into the dialog's
/// fields (nothing changes in the document until the dialog's own OK), `Some(false)` for Cancel, which drops it.
fn import_options(ui: &mut egui::Ui, mode: &mut &'static str) -> Option<bool> {
    let labels = [
        tl!("Clear existing fields and use the template's"),
        tl!("Keep existing fields, but replace those the template has"),
        tl!("Keep existing fields, but append those the template has"),
    ];
    let mut picked = mode.to_string();
    let mut answer = None;
    GroupBox::new(tl!("Import Options"), None).show(ui, |ui, _| {
        RadioGroup::new(tl!("Import Options"), Bind::bound(&mut picked)).show(ui, |ui, _| {
            Stack::new().show(ui, |ui, _| {
                for (value, label) in MODES.into_iter().zip(labels) {
                    Radio::new(value.to_string()).label(label).show(ui);
                }
            });
        });
        if clicked(&Button::new(tl!("OK")).id_salt("import-ok").show(ui)) {
            answer = Some(true);
        }
        if clicked(&Button::new(tl!("Cancel")).id_salt("import-cancel").show(ui)) {
            answer = Some(false);
        }
    });
    choose_mode(mode, &picked);
    answer
}

impl HoldsOk for FileInfoDialog {
    /// The document the dialog was opened for, the edited fields and the keyword being typed.
    type Answer = ((u64, u64), Info, String);

    fn held_ok(mut self) -> Self {
        self.hold = true;
        self
    }

    fn take_ok(&mut self) -> Option<Self::Answer> {
        let (edited, typed) = self.held.take()?;
        Some((self.document, edited, typed))
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

impl StackDialog for FileInfoDialog {
    type Result = Info;

    fn id(&self) -> DialogId {
        self.id
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<Info>> {
        let FileInfoDialog { open, hold, value, opened, keyword, import, import_mode, templates, held, .. } = self;
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = held.is_accepted() && !measure::active(ui.ctx());
        let refusal = held.refusal().map(|(reason, refused)| (reason.clone(), refused.clone()));
        let waiting = import.is_some();
        let mut form = FormDialog::new(tl!("File Info"), Bind::bound(&mut *value))
            .opened(Bind::bound(open))
            .accept_stays_open(*hold)
            // OK and Enter wait while the app judges the last OK and while a template waits for its merge choice.
            .ok_enabled(!held.is_waiting() && !waiting);
        if waiting {
            form = form.ok_reason(tl!("Choose how to merge the template first."));
        }
        let mut answered = None;
        let shown = form.show(ui, |ui, cx, fields| {
            templates.answer(ui.ctx(), cx, import);
            templates.menu(ui, cx, &text_of(fields, "title"), import);
            Self::rows(ui, fields);
            if import.is_some() {
                answered = import_options(ui, import_mode);
            }
            let filed = (edits(opened, fields), keyword.clone());
            if let Some((reason, _)) = refusal.as_ref().filter(|(_, refused)| *refused == filed) {
                Notice::new(Tone::Bad, reason.clone()).layout(NoticeLayout::Inline).show(ui);
            }
            if finish {
                cx.request_close_as(CloseReason::Activated);
            }
            true
        });
        match answered {
            Some(true) => ask_import(templates, import, import_mode),
            Some(false) => *import = None,
            None => {}
        }
        let filed = (edits(opened, value), keyword.clone());
        if held.refusal().is_some_and(|(_, refused)| *refused != filed) {
            held.clear_refusal();
        }
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if *hold && shown.picked == Some(0) && !held.is_waiting() && import.is_none() {
            held.file(filed);
        }
        if finish && shown.closed == Some(CloseReason::Activated) {
            return Some(held.finish().map_or(DialogResult::Cancel, |_| DialogResult::Ok(with_keywords(value, keyword))));
        }
        let accepted = shown.accepted.filter(|_| !*hold).map(|fields| DialogResult::Ok(with_keywords(&fields, keyword)));
        accepted.or(shown.closed.map(|_| DialogResult::Cancel))
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    /// OK as the button: a held dialog files its edits and answers none, and answers the form's fields once the app
    /// accepted the edits. None while a template waits for its merge choice.
    fn confirm(&mut self, _: &egui::Context) -> Option<Info> {
        if self.held.is_accepted() {
            return self.held.finish().map(|_| self.filed_fields());
        }
        if self.held.is_waiting() || self.import.is_some() {
            return None;
        }
        if self.hold {
            self.held.file((edits(&self.opened, &self.value), self.keyword.clone()));
            return None;
        }
        Some(self.filed_fields())
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = self.value.clone();
        fields.insert(PENDING.into(), json!(self.keyword));
        Some(Value::Object(fields))
    }

    super::batch::sets_all_or_none!(value, keyword, opened);

    /// Sets a form field or the keyword being typed. Dates are read only. Keywords must be a list of texts.
    /// `file.info` validates the other values at OK.
    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        if field == PENDING {
            self.keyword = value.as_str().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?.to_string();
            return Ok(());
        }
        if field.starts_with("__") {
            return Err(FieldRefusal::Unknown.message(field));
        }
        if matches!(field, "created" | "modified") {
            return Err(FieldRefusal::ReadOnly.message(field));
        }
        if field == "keywords" && !value.as_array().is_some_and(|list| list.iter().all(Value::is_string)) {
            return Err(FieldRefusal::Rejects(&value).message(field));
        }
        self.opened.remove(field);
        self.value.insert(field.to_string(), value);
        Ok(())
    }

    fn cancelled(&mut self, ctx: &egui::Context) {
        if let Some((id, _)) = self.templates.ticket.take()
            && let Some(host) = Host::try_of_ctx(ctx)
        {
            host.files().forget(id);
        }
    }
}

/// Whether the session has a metadata templates folder for Templates Folder to show (the web build
/// has none).
fn has_templates_folder(app: &VectorcraftApp) -> bool {
    app.session.metadata_templates_dir().is_some()
}

/// Templates Folder: the metadata templates folder (made when it is missing) in the file manager.
fn show_folder(app: &mut VectorcraftApp) -> Result<(), String> {
    let r = app.session.execute("file.info.templates", &json!({ "create": true })).map_err(|e| e.to_string())?;
    let folder = r["folder"].as_str().ok_or("no metadata templates folder here")?.to_string();
    crate::io::open_in_app(app, "Templates Folder", &folder)
}

/// The templates `file.info.templates` lists as `(label, file)`, and the folder they are in.
fn list_templates(app: &mut VectorcraftApp) -> (Vec<(String, String)>, Option<String>) {
    let r = app.session.execute("file.info.templates", &json!({})).unwrap_or_default();
    let listed: Vec<(&str, &str)> =
        r["templates"].as_array().into_iter().flatten().filter_map(|t| Some((t.get("name")?.as_str()?, t.get("file")?.as_str()?))).collect();
    let entries = listed
        .iter()
        .map(|&(name, file)| {
            let shared = listed.iter().filter(|(n, _)| *n == name).count() > 1;
            ((if shared { file } else { name }).to_string(), file.to_string())
        })
        .collect();
    (entries, r["folder"].as_str().map(str::to_string))
}

/// Save Metadata Template…: the fields as they are in the dialog, at the path a save pick answered. A name
/// typed without `.xmp` takes it, so the templates list shows the file; a file already there under the
/// completed name is replaced only after a question. In the document portal, which takes only the name
/// answered, the save pick opens again with the completed name in the answer's folder.
fn save_template(app: &mut VectorcraftApp, picked: PathBuf, fields: Info) -> Result<(), String> {
    let picked = picked.to_string_lossy().into_owned();
    let path = if picked.to_ascii_lowercase().ends_with(&format!(".{XMP_EXT}")) { picked.clone() } else { format!("{picked}.{XMP_EXT}") };
    if let Some((name, folder)) = crate::io::save::portal_ask_again(app, &picked, &path) {
        let mut request = template_request(name);
        if let Some(folder) = folder {
            request = request.directory(folder);
        }
        file_asks::ask(app, request, file_asks::Owner::Free, move |app, picked| {
            if let Some(path) = picked.first_path() {
                save_template(app, path, fields)?;
            }
            Ok(Value::Null)
        });
        return Ok(());
    }
    // The save pick does not ask about the completed name.
    app.session.execute("file.info.templates", &json!({ "create": true })).map_err(|e| e.to_string())?;
    let there = std::path::Path::new(&path).exists();
    crate::io::save::replaces_found(app, &picked, &path, there, move |app, path| {
        let asked_in = app.session.active().map(|st| (st.uid, st.reverts));
        let source = app.session.active().and_then(|st| vectorcraft_engine::cmd::fileio::lossy_source(st, &Value::Null));
        let write = move |app: &mut VectorcraftApp, path: &str| {
            if let Some(drawing) = asked_in {
                file_asks::return_to(app, drawing).map_err(|why| tl!(&why).to_owned())?;
            }
            app.run("file.info.saveTemplate", json!({ "path": path, "fields": fields }))
        };
        crate::io::save::write_asking_for_source(app, path, source, write, |_, _, saved| Ok(saved))
    })
    .map(|_| ())
}

/// A save pick for a metadata template, suggesting `name`.
fn template_request(name: String) -> PickRequest {
    PickRequest::save(PURPOSE).file_name(name).suggested_extension(XMP_EXT).filter(tl!("XMP metadata templates"), &[XMP_EXT])
}

/// Save the draft through the browser's file service. Serializing it changes neither drawing nor draft.
fn download_template(app: &mut VectorcraftApp, fields: Info) -> Result<(), String> {
    let title = text_of(&fields, "title");
    let stem = vectorcraft_engine::cmd::library::file_stem_for(if title.trim().is_empty() { "Metadata" } else { &title });
    let name = format!("{stem}.{XMP_EXT}");
    let result = app.run("file.info.saveTemplate", json!({"fields": fields}))?;
    let data = result["data"].as_str().ok_or("the metadata template contains no data")?.as_bytes().to_vec();
    file_asks::save(app, template_request(name), data, file_asks::Owner::Free, |app, picked| {
        match picked {
            Picked::Downloaded(name) => app.status(format!("Saved {name}")),
            Picked::Saved { path, .. } => app.status(format!("Saved {}", path.display())),
            Picked::Failed(error) => return Err(error),
            _ => {}
        }
        Ok(Value::Null)
    });
    Ok(())
}

/// Merges the template into the draft using the requested mode. Unedited fields follow the active source document.
/// The keyword being typed joins the keywords and counts as an edit of them, also when they have it already. Edited
/// fields stay marked as edits, also when the document has the same value by now.
fn import(app: &mut VectorcraftApp, d: &mut FileInfoDialog, source: Info, mode: &str) -> Result<(), String> {
    let (mut opened, mut fields) = (d.opened.clone(), d.value.clone());
    if app.session.active().is_some_and(|st| (st.uid, st.reverts) == d.document) {
        let edited = edits(&d.opened, &d.value);
        opened = document_fields(app)?;
        fields = opened.clone();
        opened.retain(|key, _| !edited.contains_key(key));
        fields.extend(edited);
    }
    if typed_keywords(&d.keyword).next().is_some() {
        opened.remove("keywords");
    }
    let mut p = Value::Object(source);
    p["mode"] = json!(mode);
    p["apply"] = json!(false);
    p["base"] = Value::Object(with_keywords(&fields, &d.keyword));
    let merged = app.session.execute("file.info.applyTemplate", &p).map_err(|e| e.to_string())?;
    for (k, v) in merged.as_object().into_iter().flatten() {
        fields.insert(k.clone(), v.clone());
    }
    (d.opened, d.value) = (opened, fields);
    d.keyword.clear();
    d.import = None;
    Ok(())
}

/// Runs what the open File Info dialog asked the session for, and tells it what the app can do with templates.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    // PLAN: fl.A9 lists no `file_info::pump`; the Templates menu needs the session, so hub-w2 adds this line to `dialogs::host::pump`.
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KEY);
    let web_save = app.ui_ctx.as_ref().and_then(Host::try_of_ctx).is_some_and(|host| host.files().browser_saves());
    let (can_save, can_open, has_folder) =
        (web_save || file_asks::can(app, PickKind::Save), file_asks::can(app, PickKind::Open), has_templates_folder(app));
    let requests = dialogs.with(|host| {
        host.get_mut_by_id::<FileInfoDialog>(id).map(|d| {
            d.templates.can_save = can_save;
            d.templates.web_save = web_save;
            d.templates.can_open = can_open;
            d.templates.has_folder = has_folder;
            d.take_requests()
        })
    });
    for request in requests.into_iter().flatten() {
        let done = match request {
            Request::List => {
                let (listed, folder) = list_templates(app);
                dialogs.with(|host| {
                    if let Some(d) = host.get_mut_by_id::<FileInfoDialog>(id) {
                        d.templates.listed = listed;
                        d.templates.folder = folder;
                    }
                });
                Ok(())
            }
            Request::Folder => show_folder(app),
            Request::SaveTo { path, unasked } => match dialogs.with(|host| host.get_by_id::<FileInfoDialog>(id).map(FileInfoDialog::filed_fields)) {
                Some(fields) => file_asks::as_picked(app, unasked, |app| save_template(app, path, fields)),
                None => Ok(()),
            },
            Request::TemplateTooLarge => Err(tl!("The metadata template is larger than 8 MB.").to_owned()),
            Request::Download => match dialogs.with(|host| host.get_by_id::<FileInfoDialog>(id).map(FileInfoDialog::filed_fields)) {
                Some(fields) => download_template(app, fields),
                None => Ok(()),
            },
            Request::Import { source, mode } => {
                dialogs.with(|host| host.get_mut_by_id::<FileInfoDialog>(id).map(|d| import(app, d, source, mode))).unwrap_or(Ok(()))
            }
        };
        if let Err(e) = done {
            app.status(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::dialog::{FieldRefusal, HeldOk, dialog_id};
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::{FileInfoDialog, KEY, PENDING};
    use crate::VectorcraftApp;

    /// An app with a window, so its dialogs have a host.
    fn windowed() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        // PLAN: files-w7's `scripted` gives the app its window context (`ui_ctx`) and a held file service.
        let _ = crate::tests::picks::scripted(&mut app);
        app
    }

    /// Runs `f` on the open File Info dialog.
    fn with_dialog<R>(app: &VectorcraftApp, f: impl FnOnce(&mut FileInfoDialog) -> R) -> Option<R> {
        app.dialogs()?.with(|host| host.get_mut_by_id::<FileInfoDialog>(dialog_id(KEY)).map(f))
    }

    /// Sets the dialog's field `field`, as automation does.
    fn set(app: &VectorcraftApp, field: &str, value: serde_json::Value) -> Result<(), String> {
        let ctx = app.ui_ctx.clone().unwrap_or_default();
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog_id(KEY), field, value))
    }

    /// A refused batch restores the fields and their starting values.
    #[test]
    fn a_refused_batch_adds_no_field() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        let before = with_dialog(&app, |d| (d.value.clone(), d.opened.clone())).unwrap();
        crate::dialogs::batch::refused_in::<FileInfoDialog>(&app, &[("author", json!("")), ("note", json!("Draft")), ("created", json!("now"))]);
        assert_eq!(with_dialog(&app, |d| (d.value.clone(), d.opened.clone())), Some(before));
    }

    #[test]
    fn stale_file_info_cannot_replace_metadata_restored_by_revert() {
        let mut app = windowed();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let dir = vectorcraft_testkit::TempDir::new("file-info-metadata-revert");
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.info", json!({"title": "Saved Title"})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("metadata.vectorcraft")})).unwrap();
        let saved = &app.session.active().unwrap().doc;
        let (saved_title, saved_metadata) = (saved.info_title().to_owned(), saved.metadata.clone());
        app.run("file.info", json!({"title": "Unsaved Title"})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, "title", json!("Old Draft")).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reverted = app.session.active().unwrap();
        assert_eq!(reverted.uid, uid);
        assert_ne!(reverted.reverts, generation);
        assert_eq!(reverted.doc.info_title(), saved_title);
        assert_eq!(reverted.doc.metadata, saved_metadata);
        let undo = reverted.history.undo.len();
        crate::tests::picks::answer_dialog(&mut app, dialog_id(KEY), &[], true);
        let reverted = app.session.active().unwrap();
        assert_eq!(reverted.doc.info_title(), saved_title);
        assert_eq!(reverted.doc.metadata, saved_metadata);
        assert_eq!(reverted.history.undo.len(), undo);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog_id(KEY))), Some(HeldOk::Refused(_))));

        app.run("ui.fileInfoDialog", json!({})).unwrap();
        crate::tests::picks::answer_dialog(&mut app, dialog_id(KEY), &[("title", json!("Fresh Title"))], true);
        assert_eq!(app.run("file.info", json!({})).unwrap()["title"], json!("Fresh Title"));
    }

    /// Presses OK: the dialog files its fields, and the frames after it run the app's OK and close an accepted dialog
    /// (a second OK would file a refused answer again). Whether it closed.
    fn press_ok(app: &mut VectorcraftApp) -> bool {
        crate::dialogs::tests::confirm(app)
    }

    fn held_state(app: &VectorcraftApp) -> Option<HeldOk> {
        app.dialogs().unwrap().with(|host| host.held_state(dialog_id(KEY)))
    }

    #[test]
    fn browser_template_saves_export_the_draft_and_preserve_it_on_cancel_or_failure() {
        use std::cell::RefCell;
        use std::path::Path;
        use std::rc::Rc;
        use std::sync::Arc;

        use craft::host::{Picked, ScriptedFiles};
        use craft::ui::testing::{Fixture, Room};

        let mut app = windowed();
        let files = Arc::new(ScriptedFiles::held().in_browser());
        crate::tests::picks::install_files(&mut app, files.clone());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let original = app.session.active().unwrap().doc.metadata.clone();
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| crate::tests::picks::dialogs(&mut shown.borrow_mut(), ui));
        fixture.in_room(Room::Window);
        let ctx = fixture.ctx().clone();
        {
            let mut app = app.borrow_mut();
            app.ui_ctx = Some(ctx.clone());
            craft::host::Host::clone(&app.host).install(&ctx);
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            set(&app, "title", json!("Draft Template")).unwrap();
            set(&app, "author", json!("Ada")).unwrap();
            set(&app, PENDING, json!("print")).unwrap();
        }
        fixture.settle();
        let draft = with_dialog(&app.borrow(), |d| d.filed_fields()).unwrap();
        for answer in [
            Picked::Saved { path: "draft.xmp".into(), file_type: None },
            Picked::Downloaded("draft.xmp".into()),
            Picked::Cancelled,
            Picked::Failed("download refused".into()),
        ] {
            let before = files.requests().len();
            let menu = fixture.by_label("Templates").expect("the Templates menu");
            fixture.click(&menu).settle();
            let save = fixture.by_label("Save Metadata Template…").expect("browser hosts can save the draft");
            fixture.click(&save).settle();
            assert_eq!(files.requests().len(), before + 1, "one save per action");
            let request = files.requests().pop().unwrap();
            assert_eq!(request.kind, craft::host::PickKind::Save);
            assert!(request.file_name.as_deref().is_some_and(|name| name.ends_with(".xmp")));
            app.borrow_mut().ui.status = "before the answer".into();
            assert!(files.answer(answer.clone()).is_some());
            crate::file_asks::poll(&mut app.borrow_mut());
            fixture.settle();
            let app = app.borrow();
            match answer {
                Picked::Cancelled => assert_eq!(app.ui.status, "before the answer"),
                Picked::Failed(_) => assert_eq!(app.ui.status, "download refused"),
                _ => assert!(app.ui.status.starts_with("Saved ")),
            }
            assert_eq!(with_dialog(&app, |d| d.filed_fields()).unwrap(), draft);
            let document = app.session.active().unwrap();
            assert_eq!(document.doc.metadata, original);
            assert!(document.history.undo.is_empty());
            assert!(document.path.is_none(), "saving a template does not save the drawing");
        }
        let xmp = files.file(Path::new("draft.xmp")).expect("the service received the XMP bytes");
        let template = vectorcraft_pdf::read_template(&xmp).expect("the saved draft is a metadata template");
        assert_eq!(template.title.as_deref(), Some("Draft Template"));
        assert_eq!(template.author.as_deref(), Some("Ada"));
        assert_eq!(template.keywords, Some(vec!["print".into()]));
    }

    #[test]
    fn file_info_draws_and_ok_is_one_undo_step() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        // The menu item and its shortcut open the dialog; agents use ui.fileInfoDialog.
        crate::menus::invoke(&mut app, "file.info", json!({}));
        assert!(with_dialog(&app, |d| d.value["created"].is_string()).unwrap(), "a new document has its creation date");
        for (k, v) in [
            ("author", json!("Ada")),
            ("keywords", json!(["poster"])),
            ("rating", json!(4)),
            ("copyrightStatus", json!("copyrighted")),
            (PENDING, json!("print, Poster; blue")),
        ] {
            set(&app, k, v).unwrap();
        }
        assert!(set(&app, "__import", json!({})).is_err(), "the template wait is not an automation field");
        assert!(press_ok(&mut app));
        assert!(with_dialog(&app, |_| ()).is_none(), "OK closes the dialog");
        let st = app.session.active().unwrap();
        let m = &st.doc.metadata;
        assert_eq!((m.author.as_str(), m.rating, m.copyright_status), ("Ada", 4, vectorcraft_doc::CopyrightStatus::Copyrighted));
        assert_eq!(m.keywords, ["poster", "print", "blue"], "typed keywords join the chips, each once");
        assert_eq!(st.history.undo.len(), 1);
        // A bad value keeps the dialog open and says why.
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, "rating", json!(9)).unwrap();
        assert!(!press_ok(&mut app));
        assert!(matches!(held_state(&app), Some(HeldOk::Refused(_))), "{:?}", held_state(&app));
        assert!(with_dialog(&app, |_| ()).is_some());
    }

    /// OK writes the fields edited in the dialog. The others keep what the document got while it was open, and an OK
    /// with no field edited changes nothing. A field that automation sets to the value it had already counts as edited.
    #[test]
    fn ok_keeps_fields_changed_in_the_document_while_the_dialog_was_open() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.info", json!({"title": "Card", "author": "Ada", "keywords": ["draft"]})).unwrap();
        for (title, author) in [(Some("Poster"), "Grace"), (None, "Hedy")] {
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            if let Some(title) = title {
                set(&app, "title", json!(title)).unwrap();
            }
            app.run("file.info", json!({"author": author, "keywords": ["print", author]})).unwrap();
            let undo = app.session.active().unwrap().history.undo.len();
            assert!(press_ok(&mut app), "{title:?}");
            let st = app.session.active().unwrap();
            assert_eq!((st.doc.info_title(), st.doc.metadata.author.as_str()), ("Poster", author), "{title:?}");
            assert_eq!(st.doc.metadata.keywords, ["print", author], "{title:?}");
            assert_eq!(st.history.undo.len(), undo + usize::from(title.is_some()), "{title:?}");
        }

        app.run("ui.fileInfoDialog", json!({})).unwrap();
        app.run("file.info", json!({"author": "Grace"})).unwrap();
        set(&app, "author", json!("Hedy")).unwrap();
        assert!(press_ok(&mut app));
        assert_eq!(app.session.active().unwrap().doc.metadata.author, "Hedy", "setting the opening value replaces the command's value");
    }

    /// OK adds a typed keyword to the keywords the document has then, also when the dialog opened with that keyword.
    /// Keywords edited in the form replace the document's, with the typed one added.
    #[test]
    fn ok_adds_a_typed_keyword_to_the_keywords_the_document_has() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        for (edited, typed, written) in [
            (None, "print", json!(["draft", "print"])),
            (None, "poster", json!(["draft", "poster"])),
            (Some(json!(["blue"])), "print", json!(["blue", "print"])),
        ] {
            app.run("file.info", json!({"keywords": ["poster"]})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            if let Some(list) = &edited {
                with_dialog(&app, |d| d.value.insert("keywords".into(), list.clone())).unwrap();
            }
            set(&app, PENDING, json!(typed)).unwrap();
            app.run("file.info", json!({"keywords": ["draft"]})).unwrap();
            assert!(press_ok(&mut app), "typed {typed:?}, edited {edited:?}");
            let metadata = &app.session.active().unwrap().doc.metadata;
            assert_eq!(json!(metadata.keywords), written, "typed {typed:?}, edited {edited:?}");
        }
    }

    /// OK writes the edits and the typed keyword that the dialog has when OK is pressed. Fields that automation sets
    /// before the app takes the answer change nothing in it.
    #[test]
    fn ok_writes_what_the_dialog_held_when_it_was_pressed() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.info", json!({"author": "Ada", "keywords": ["poster"]})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, PENDING, json!("print")).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        assert!(!app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KEY))), "the edit waits for the application");

        app.run("file.info", json!({"author": "Grace", "keywords": ["draft"]})).unwrap();
        for (field, value) in [("author", json!("Hedy")), ("keywords", json!(["late"])), (PENDING, json!("later"))] {
            set(&app, field, value).unwrap();
        }
        crate::dialogs::host::pump(&mut app, &ctx);
        let metadata = &app.session.active().unwrap().doc.metadata;
        assert_eq!(metadata.author, "Grace");
        assert_eq!(metadata.keywords, ["draft", "print"]);
    }

    /// A template merges with the fields the document has when it is imported.
    #[test]
    fn a_template_import_uses_the_documents_current_fields() {
        for (mode, template_fields, author, keywords) in [
            ("replace", json!({"rating": 3}), "", json!([])),
            ("keep", json!({"author": "Grace", "keywords": ["print"]}), "Grace", json!(["print"])),
            ("append", json!({"author": "Grace", "keywords": ["print"]}), "Ada", json!(["poster", "print"])),
        ] {
            let dir = vectorcraft_testkit::TempDir::new("ui-file-info-template-merge");
            let mut app = windowed();
            app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("file.info.saveTemplate", json!({"name": "Studio", "fields": template_fields})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            app.run("file.info", json!({"author": "Ada", "keywords": ["poster"]})).unwrap();

            with_dialog(&app, |d| {
                super::wait_for_template(&mut d.import, "Studio".into());
                assert!(super::choose_mode(&mut d.import_mode, mode), "{mode}: the merge mode is accepted");
                super::ask_import(&mut d.templates, &d.import, d.import_mode);
            })
            .unwrap();
            let ctx = app.ui_ctx.clone().unwrap_or_default();
            super::pump(&mut app, &ctx);
            assert!(press_ok(&mut app), "{mode}: OK writes the merged fields");
            let metadata = &app.session.active().unwrap().doc.metadata;
            assert_eq!(metadata.author, author, "{mode}: the merged author");
            assert_eq!(json!(metadata.keywords), keywords, "{mode}: the merged keywords");
        }
    }

    /// A template import keeps an edited author as an edit when the document has the same author at the import: one set
    /// through automation to the opening value, and one typed in the form that the document took later. OK writes it
    /// although the document's author changed again.
    #[test]
    fn a_template_import_keeps_an_edited_author_that_matches_the_document() {
        for typed in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("ui-file-info-template-author");
            let mut app = windowed();
            app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            // A template holds the document's fields: this one is saved before there is an author.
            app.run("file.info.saveTemplate", json!({"name": "Studio", "fields": {"rating": 3}})).unwrap();
            app.run("file.info", json!({"author": if typed { "Hedy" } else { "Ada" }})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            if typed {
                with_dialog(&app, |d| d.value.insert("author".into(), json!("Ada"))).unwrap();
                app.run("file.info", json!({"author": "Ada"})).unwrap();
            } else {
                set(&app, "author", json!("Ada")).unwrap();
            }
            with_dialog(&app, |d| {
                super::wait_for_template(&mut d.import, "Studio".into());
                super::ask_import(&mut d.templates, &d.import, "keep");
            })
            .unwrap();
            let ctx = app.ui_ctx.clone().unwrap_or_default();
            super::pump(&mut app, &ctx);
            assert_eq!(with_dialog(&app, |d| d.value["rating"].clone()), Some(json!(3)), "typed {typed}");

            app.run("file.info", json!({"author": "Grace"})).unwrap();
            assert!(press_ok(&mut app), "typed {typed}");
            let metadata = &app.session.active().unwrap().doc.metadata;
            assert_eq!(metadata.author, "Ada", "typed {typed}");
        }
    }

    /// A template import counts a typed keyword as an edit of the keywords, also when the document has it at the import or
    /// the dialog opened with it. It joins the keywords the document has then, and OK writes them although the document's
    /// keywords changed again. With no keyword typed, OK leaves the document's keywords as they are.
    #[test]
    fn a_template_import_keeps_a_typed_keyword_that_the_document_has() {
        let merged = json!(["poster", "print", "blue"]);
        for (typed, written) in [("print", merged.clone()), ("poster", merged.clone()), (", ", json!(["draft"]))] {
            let dir = vectorcraft_testkit::TempDir::new("ui-file-info-template-keyword");
            let mut app = windowed();
            app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            // A template holds the document's fields: this one is saved before there are keywords.
            app.run("file.info.saveTemplate", json!({"name": "Studio", "fields": {"rating": 3}})).unwrap();
            app.run("file.info", json!({"keywords": ["poster"]})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            set(&app, PENDING, json!(typed)).unwrap();
            app.run("file.info", json!({"keywords": merged})).unwrap();
            with_dialog(&app, |d| {
                super::wait_for_template(&mut d.import, "Studio".into());
                super::ask_import(&mut d.templates, &d.import, "keep");
            })
            .unwrap();
            let ctx = app.ui_ctx.clone().unwrap_or_default();
            super::pump(&mut app, &ctx);
            let imported = with_dialog(&app, |d| (d.value["keywords"].clone(), d.keyword.clone())).unwrap();
            assert_eq!(imported, (merged.clone(), String::new()), "typed {typed:?}");

            app.run("file.info", json!({"keywords": ["draft"]})).unwrap();
            assert!(press_ok(&mut app), "typed {typed:?}");
            let metadata = &app.session.active().unwrap().doc.metadata;
            assert_eq!((json!(metadata.keywords), metadata.rating), (written, 3), "typed {typed:?}");
        }
    }

    /// Malformed keyword lists leave the draft, its opening fields and the document's keywords intact.
    #[test]
    fn malformed_keyword_lists_are_refused_without_changing_file_info() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.info", json!({"keywords": ["draft", "print"]})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        let snapshot = |app: &VectorcraftApp| with_dialog(app, |d| (d.value.clone(), d.opened.clone())).unwrap();
        let before = snapshot(&app);
        for value in [json!("poster"), json!(3), json!(null), json!(["poster", 3])] {
            let refusal = FieldRefusal::Rejects(&value).message("keywords");
            assert_eq!(set(&app, "keywords", value), Err(refusal));
            assert_eq!(snapshot(&app), before);
        }
        assert!(press_ok(&mut app));
        assert_eq!(app.session.active().unwrap().doc.metadata.keywords, ["draft", "print"]);
    }

    #[test]
    fn a_file_info_confirmation_stays_with_its_document() {
        let mut app = windowed();
        for (title, author) in [("Source", "Ada"), ("Destination", "Grace")] {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("file.info", json!({"title": title, "author": author})).unwrap();
        }
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        activate(&mut app, 0);
        let a_undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, "title", json!("Revised Source")).unwrap();
        set(&app, PENDING, json!("print")).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        assert!(!app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KEY))), "the edit waits for the application");

        activate(&mut app, 1);
        let before = app.session.active().unwrap();
        let document = before.doc.clone();
        let b_undo = before.history.undo.len();
        crate::dialogs::host::pump(&mut app, &ctx);
        let after = app.session.active().unwrap();
        assert_eq!(after.doc.info_title(), document.info_title(), "the destination's title stays untouched");
        assert_eq!(after.doc.metadata, document.metadata, "the destination's metadata stays untouched");
        assert_eq!(after.history.undo.len(), b_undo);
        assert!(matches!(held_state(&app), Some(HeldOk::Refused(_))));

        activate(&mut app, 0);
        assert!(press_ok(&mut app), "a fresh confirmation can apply the original draft");
        let source = app.session.active().unwrap();
        assert_eq!(source.doc.info_title(), "Revised Source");
        assert_eq!(source.doc.metadata.author, "Ada");
        assert_eq!(source.doc.metadata.keywords, ["print"]);
        assert_eq!(source.history.undo.len(), a_undo + 1);
    }

    #[test]
    fn a_reopened_file_info_confirmation_uses_the_new_drafts_document() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, "title", json!("Revised Destination")).unwrap();
        assert!(press_ok(&mut app));
        assert_eq!(app.session.active().unwrap().doc.info_title(), "Revised Destination");
        app.run("document.activate", json!({"index": 0})).unwrap();
        assert!(app.session.active().unwrap().history.undo.is_empty());
    }

    /// In the document portal, which takes only the name the save pick answered, Save Metadata
    /// Template… writes nothing under the completed name (`Card` for `Card.xmp`): the save pick opens
    /// again in the answer's folder suggesting `Card.xmp`, and its answer is written.
    #[test]
    fn a_template_save_asks_again_for_a_name_the_document_portal_did_not_grant() {
        let dir = vectorcraft_testkit::TempDir::new("ui-file-info-portal");
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let picker = crate::tests::picks::scripted(&mut app);
        app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let portal = "/run/user/1000/doc/a1b2c3d4";
        let fields = json!({"author": "Ada"}).as_object().cloned().unwrap_or_default();
        super::save_template(&mut app, format!("{portal}/Card").into(), fields).unwrap();
        let requests = picker.requests();
        let [again] = requests.as_slice() else { panic!("the save pick opens again: {requests:?}") };
        assert_eq!(again.file_name.as_deref(), Some("Card.xmp"));
        assert_eq!(again.directory.as_deref(), Some(std::path::Path::new(portal)));
        assert!(app.ui.status.contains("Card.xmp"), "{}", app.ui.status);
        let granted = dir.join("Card.xmp");
        picker.answer_saved(&granted.to_string_lossy(), None);
        let ctx = app.ui_ctx.clone().unwrap_or_default();
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(std::fs::read_to_string(&granted).is_ok_and(|xmp| xmp.contains("Ada")), "the granted name is written");
        assert_eq!(picker.requests().len(), 1, "a granted name is written without asking again");
    }

    /// Save Metadata Template… asks about a file created after its save pick closed: Cancel keeps the file, and OK
    /// writes the template.
    #[test]
    fn a_template_save_asks_about_a_file_created_after_its_save_pick_closed() {
        use std::sync::Arc;

        use craft::host::{Files as _, PickRequest, Picked, ScriptedFiles};

        for proceed in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("ui-file-info-late");
            let mut app = windowed();
            let files = Arc::new(ScriptedFiles::held().saving_unasked());
            crate::tests::picks::install_files(&mut app, files.clone());
            app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            set(&app, "author", json!("Ada")).unwrap();
            let ticket = files.pick(PickRequest::save(super::PURPOSE));
            with_dialog(&app, |d| d.templates.ticket = Some((ticket, super::Pick::Save))).unwrap();
            let late = dir.join("Late.xmp");
            assert!(files.answer(Picked::Saved { path: late.clone(), file_type: None }).is_some());
            std::fs::write(&late, b"another program's file").unwrap();
            let ctx = app.ui_ctx.clone().unwrap();
            for _ in 0..3 {
                crate::tests::synthetic::key_frame(&mut app, &ctx, Vec::new());
            }
            super::pump(&mut app, &ctx);
            assert_eq!(crate::tests::picks::replace_asked(&app).as_deref(), Some("Late.xmp"), "{}", app.ui.status);
            assert_eq!(std::fs::read(&late).unwrap(), b"another program's file", "nothing replaces it while it asks");
            crate::tests::picks::answer_replace(&mut app, proceed);
            assert_eq!(std::fs::read_to_string(&late).unwrap().contains("Ada"), proceed);
        }
    }

    #[test]
    fn an_imported_template_fills_the_fields_and_ok_is_one_undo_step() {
        let dir = vectorcraft_testkit::TempDir::new("ui-file-info-template");
        let mut app = windowed();
        app.session.attach_metadata_templates_dir(dir.join("Metadata Templates"));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("file.info.saveTemplate", json!({"name": "Studio", "fields": {"author": "Grace", "keywords": ["print"], "rating": 3}})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        set(&app, "author", json!("Ada")).unwrap();
        set(&app, PENDING, json!("fair")).unwrap();
        // A listed template waits for its merge choice; its OK asks the pump to merge it.
        with_dialog(&app, |d| {
            super::wait_for_template(&mut d.import, "Studio".into());
            assert!(super::choose_mode(&mut d.import_mode, "append"));
            super::ask_import(&mut d.templates, &d.import, d.import_mode);
        })
        .unwrap();
        let ctx = app.ui_ctx.clone().unwrap_or_default();
        super::pump(&mut app, &ctx);
        let (import_left, fields) = with_dialog(&app, |d| (d.import.is_some(), d.filed_fields())).unwrap();
        assert!(!import_left);
        // Appended: the typed author stays, the typed keyword is kept and the template's added.
        assert_eq!(
            (fields["author"].clone(), fields["keywords"].clone(), fields["rating"].clone()),
            (json!("Ada"), json!(["fair", "print"]), json!(3))
        );
        assert_eq!(app.session.active().unwrap().history.undo.len(), 0, "nothing changes before OK");
        assert!(press_ok(&mut app));
        let st = app.session.active().unwrap();
        assert_eq!((st.doc.metadata.author.as_str(), st.doc.metadata.rating), ("Ada", 3));
        assert_eq!(st.history.undo.len(), 1);
    }

    #[test]
    fn browser_picked_templates_enter_the_merge_choice_and_edit_only_the_draft() {
        use std::sync::Arc;

        use craft::host::{Files, PickRequest, Picked, ScriptedFiles};

        let template = vectorcraft_pdf::metadata_template(&vectorcraft_pdf::FileInfo {
            description: Some("À l’affiche 版".into()),
            rating: Some(3),
            ..Default::default()
        });
        let utf16 = std::iter::once(0xfeff).chain(template.encode_utf16()).flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        for bytes in [template.into_bytes(), utf16] {
            let mut app = windowed();
            let files = Arc::new(ScriptedFiles::held());
            crate::tests::picks::install_files(&mut app, files.clone());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("ui.fileInfoDialog", json!({})).unwrap();
            set(&app, "author", json!("Ada")).unwrap();
            let ticket = files.pick(PickRequest::open(super::PURPOSE));
            with_dialog(&app, |d| d.templates.ticket = Some((ticket, super::Pick::Open))).unwrap();
            assert!(files.answer(Picked::Contents(vec![("Studio.xmp".into(), bytes)])).is_some());
            let ctx = app.ui_ctx.clone().unwrap();
            for _ in 0..3 {
                crate::tests::synthetic::key_frame(&mut app, &ctx, Vec::new());
            }
            with_dialog(&app, |d| {
                assert!(d.templates.ticket.is_none(), "the File Info form consumed the picker answer");
                assert!(d.import.is_some(), "a browser-selected template reaches the merge choice");
                assert!(super::choose_mode(&mut d.import_mode, "append"));
                super::ask_import(&mut d.templates, &d.import, d.import_mode);
            })
            .unwrap();

            super::pump(&mut app, &ctx);
            let fields = with_dialog(&app, |d| d.filed_fields()).unwrap();
            assert_eq!(
                (fields["author"].clone(), fields["description"].clone(), fields["rating"].clone()),
                (json!("Ada"), json!("À l’affiche 版"), json!(3))
            );
            assert_eq!(app.session.active().unwrap().history.undo.len(), 0, "the template updates the draft before OK");
            assert!(press_ok(&mut app));
            let st = app.session.active().unwrap();
            assert_eq!(st.doc.metadata.description, "À l’affiche 版");
            assert_eq!(st.history.undo.len(), 1);
        }
    }

    #[test]
    fn ok_waits_for_the_merge_choice_of_a_template_being_imported() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("ui.fileInfoDialog", json!({})).unwrap();
        with_dialog(&app, |d| super::wait_for_template(&mut d.import, "Studio".into())).unwrap();
        assert!(!press_ok(&mut app));
        assert_eq!(held_state(&app), None, "OK and Enter wait while the merge choice is shown");
        with_dialog(&app, |d| d.import = None).unwrap();
        assert!(press_ok(&mut app), "OK files once the choice is answered");
    }
}
