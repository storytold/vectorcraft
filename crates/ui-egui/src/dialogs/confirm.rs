//! Questions and messages on the dialog host: a question answered with OK or Cancel, where OK runs
//! a command ([`ask`]); a message with a Close button ([`tell`]); the question whether a save or
//! export may replace files ([`ask_replace_files_noting`]); the Type tool's missing-fonts question
//! ([`ask_missing_font_edit`]); File › Revert's question, answered with Revert or Cancel
//! ([`ask_revert`]). Both texts are shown as given: callers translate their template
//! before filling in a name, so the name is never translated.

use craft::quit::{CloseAnswer, CloseScope};
use craft::ui::dialog::{
    Alert, DialogHost, DialogId, DialogResult, DialogStack, FieldRefusal, HostedAlert, HostedUnsavedChangesDialog, PromptAnswer, PromptChoice,
    StackDialog, StandardPrompt, StartupStage, UnsavedChangesDialog, dialog_id,
};
use craft::ui::shell::WindowDialogs;
use egui::Context;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::ScopeHandle;

use crate::VectorcraftApp;
use crate::io::own_file::{AskedFiles, PickedOwn};
use crate::io::save::{SaveQuestion, drop_asked, run_answered};

/// The key of a confirmation, and what the reply of a command that opened one says is pending.
pub const KIND: &str = "confirm";

/// The key of a message with a Close button only ([`tell`]).
pub const MESSAGE: &str = "message";

/// The key of the question about replacing files ([`ask_replace_files_noting`]), and what the reply of a save or export
/// says is pending while it asks.
pub const REPLACE_FILES: &str = "replaceFiles";

/// The key of the question a click or double-click asks before it edits type set in fonts that
/// aren't available ([`ask_missing_font_edit`]).
pub const MISSING_FONT_EDIT: &str = vectorcraft_tools::text::MISSING_FONT_EDIT;

pub(crate) use vectorcraft_ui_dialogs::confirm::wrapped_dialog;

/// A confirmation, with what its OK or Revert runs. The two kinds are one dialog type, so a question of either kind
/// replaces an open one of the other.
pub(crate) struct Question {
    prompt: QuestionPrompt,
    /// `None` once the question is answered.
    asked: Option<Asked>,
}

/// What a [`Question`] shows.
enum QuestionPrompt {
    /// OK or Cancel; OK is the default button.
    Ok(Box<StandardPrompt>),
    /// Cancel or Revert ([`ask_revert`]), the framework's unsaved-changes question for reverting.
    Revert(Box<HostedUnsavedChangesDialog>),
}

/// What OK does: writes bytes taken when the question was asked, for one.
pub(crate) type Then = Box<dyn FnOnce(&mut VectorcraftApp) -> Result<Value, String> + Send>;

/// What a confirmation ([`ask`]) runs: the command of OK or Revert, and the access it runs under.
pub(crate) struct Asked {
    command: String,
    params: Value,
    /// Run on OK instead of `command` ([`ask_then`]).
    then: Option<Then>,
    /// The document that must still be active for a document-specific confirmation.
    document: Option<DocumentOwner>,
    /// The automation roots in force when asked: the command runs under them.
    scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]): the command runs as automation.
    automated: bool,
    /// What a save panel's answer allows the save or export that asked to replace: the command keeps it.
    picked: PickedOwn,
}

struct DocumentOwner {
    uid: u64,
    reverts: Option<u64>,
}

impl Question {
    /// The result of an answer: what to run when it is `accepted`, `None` for Cancel.
    fn answered(&mut self, accepted: bool) -> Option<Asked> {
        self.asked.take().filter(|_| accepted)
    }
}

impl StackDialog for Question {
    type Result = Option<Asked>;

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut egui::Ui, stack: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let accepted = match &mut self.prompt {
            QuestionPrompt::Ok(prompt) => StackDialog::show(&mut **prompt, ui, stack)?.ok().is_some_and(|a| a.choice == PromptChoice::Proceed),
            QuestionPrompt::Revert(dialog) => StackDialog::show(&mut **dialog, ui, stack)?.ok().is_some_and(|a| a.answer == CloseAnswer::DontSave),
        };
        Some(DialogResult::Ok(self.answered(accepted)))
    }

    fn confirm(&mut self, ctx: &Context) -> Option<Self::Result> {
        let accepted = match &mut self.prompt {
            QuestionPrompt::Ok(prompt) => StackDialog::confirm(&mut **prompt, ctx)?.choice == PromptChoice::Proceed,
            QuestionPrompt::Revert(dialog) => StackDialog::confirm(&mut **dialog, ctx)?.answer == CloseAnswer::DontSave,
        };
        Some(self.answered(accepted))
    }

    /// `choice`, `proceed` or `cancel` for either kind: Revert is `proceed`, as OK is.
    fn json_fields(&self) -> Option<Value> {
        match &self.prompt {
            QuestionPrompt::Ok(prompt) => prompt.json_fields(),
            QuestionPrompt::Revert(dialog) => {
                let mut fields = dialog.json_fields()?;
                if fields["choice"] == "dontSave" {
                    fields["choice"] = json!("proceed");
                }
                Some(fields)
            }
        }
    }

    fn set_json_field(&mut self, ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        match &mut self.prompt {
            QuestionPrompt::Ok(prompt) => prompt.set_json_field(ctx, field, value),
            QuestionPrompt::Revert(dialog) if field == "choice" => match value.as_str() {
                Some("proceed") => dialog.set_json_field(ctx, field, json!("dontSave")),
                Some("cancel") => dialog.set_json_field(ctx, field, value),
                _ => Err(FieldRefusal::Rejects(&value).message(field)),
            },
            QuestionPrompt::Revert(dialog) => dialog.set_json_field(ctx, field, value),
        }
    }
}

/// A message with a Close button.
pub(crate) struct Message(HostedAlert);
wrapped_dialog!(Message, HostedAlert, MESSAGE);

/// The Type tool's question whether to edit type set in fonts that aren't available.
pub(crate) struct MissingFontQuestion(StandardPrompt);
wrapped_dialog!(MissingFontQuestion, StandardPrompt, MISSING_FONT_EDIT);

/// The answer of a [`ReplacePrompt`], and what it allows the write to replace.
pub(crate) type ReplaceAnswer = (PromptAnswer, PickedOwn);

/// A question whether to replace files. Its answer carries the versions of them that are there as it is given: the app
/// goes on with the answer later, when another program can have written the files again.
pub(crate) struct ReplacePrompt {
    prompt: StandardPrompt,
    files: AskedFiles,
}

impl ReplacePrompt {
    /// `prompt`, which asks about `files`.
    pub(crate) fn new(prompt: StandardPrompt, files: AskedFiles) -> Self {
        Self { prompt, files }
    }

    /// What the question shows.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn prompt(&self) -> &StandardPrompt {
        &self.prompt
    }

    /// `answer` with what it allows now. `by_request`: a control request gives it.
    fn answered(&self, answer: PromptAnswer, by_request: bool) -> ReplaceAnswer {
        let allowed = if answer.choice == PromptChoice::Proceed { self.files.now(by_request) } else { PickedOwn::default() };
        (answer, allowed)
    }
}

impl StackDialog for ReplacePrompt {
    type Result = ReplaceAnswer;

    fn id(&self) -> DialogId {
        StackDialog::id(&self.prompt)
    }

    fn instance(&self) -> Option<DialogId> {
        StackDialog::instance(&self.prompt)
    }

    fn key(&self) -> Option<&str> {
        StackDialog::key(&self.prompt)
    }

    fn show(&mut self, ui: &mut egui::Ui, stack: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let answer = StackDialog::show(&mut self.prompt, ui, stack)?.ok();
        Some(answer.map_or(DialogResult::Cancel, |answer| DialogResult::Ok(self.answered(answer, false))))
    }

    fn confirm(&mut self, ctx: &Context) -> Option<Self::Result> {
        let answer = StackDialog::confirm(&mut self.prompt, ctx)?;
        Some(self.answered(answer, true))
    }

    fn json_fields(&self) -> Option<Value> {
        StackDialog::json_fields(&self.prompt)
    }

    fn set_json_field(&mut self, ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        StackDialog::set_json_field(&mut self.prompt, ctx, field, value)
    }
}

/// The question whether a save or export may replace files; its tag is a [`ReplaceFiles`]. Its second field is its
/// number in [`crate::io::save::Saves::replace_unanswered`]: later questions have higher ones.
pub(crate) struct ReplaceFilesPrompt(ReplacePrompt, u64);
wrapped_dialog!(ReplaceFilesPrompt, ReplacePrompt, REPLACE_FILES, |question| ReplaceFilesPrompt::id_of(question.1));

impl ReplaceFilesPrompt {
    /// The question's number.
    pub(crate) fn number(&self) -> u64 {
        self.1
    }

    /// The dialog id of question `number`: an answer, Cancel included, is stored under its own question.
    pub(crate) fn id_of(number: u64) -> DialogId {
        dialog_id((REPLACE_FILES, number))
    }
}

/// The tag of the question whether a save or export may replace files ([`ask_replace_files_noting`]).
pub(crate) struct ReplaceFiles {
    /// The uid of the document that asked.
    pub(crate) doc: u64,
    /// The files that are there and which the question names.
    pub(crate) files: Vec<String>,
    /// The files an earlier OK allowed.
    pub(crate) allowed: Vec<String>,
    /// The write OK runs again on that document.
    pub(crate) then: Then,
    /// The automation roots in force when asked: the command runs again under them.
    pub(crate) scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]): the command runs again as automation.
    pub(crate) automated: bool,
    /// What a save panel's answer allows the save or export to replace: the command that runs again keeps it.
    pub(crate) picked: PickedOwn,
}

/// Ask `message` (with an optional `detail` line), both in the UI language; OK runs `command`
/// with `params`.
pub fn ask(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: Value) {
    ask_for(app, None, message, detail, command, params);
}

/// Ask about the active document. OK is valid only while that document is active.
pub(crate) fn ask_in_document(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: Value) {
    if let Some(document) = app.session.active().map(|st| DocumentOwner { uid: st.uid, reverts: None }) {
        ask_for(app, Some(document), message, detail, command, params);
    }
}

/// Ask about the active document. OK runs `then` only while that document is active.
pub(crate) fn ask_in_document_then(app: &mut VectorcraftApp, message: &str, detail: &str, then: Then) {
    ask_in_document_to(app, message, detail, tl!("OK"), then);
}

/// [`ask_in_document_then`] with a button that says what it does, `yes`, in place of OK.
pub(crate) fn ask_in_document_to(app: &mut VectorcraftApp, message: &str, detail: &str, yes: &str, then: Then) {
    if let Some(document) = app.session.active().map(|st| DocumentOwner { uid: st.uid, reverts: None }) {
        ask_with(app, Some(document), message, detail, yes, Default::default(), Some(then));
    }
}

/// Whether a question waits for its answer.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn asking(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.is_open::<Question>()))
}

/// Ask about items in the active document. Reverting its contents invalidates the approval.
pub(crate) fn ask_in_document_contents(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: Value) {
    if let Some(document) = app.session.active().map(|st| DocumentOwner { uid: st.uid, reverts: Some(st.reverts) }) {
        ask_for(app, Some(document), message, detail, command, params);
    }
}

/// Ask `message` (with an optional `detail` line); OK runs `then`.
pub(crate) fn ask_then(app: &mut VectorcraftApp, message: &str, detail: &str, then: Then) {
    ask_with(app, None, message, detail, tl!("OK"), Default::default(), Some(then));
}

fn ask_for(app: &mut VectorcraftApp, document: Option<DocumentOwner>, message: &str, detail: &str, command: &str, params: Value) {
    ask_with(app, document, message, detail, tl!("OK"), (command.to_string(), params), None);
}

/// The button `yes` runs `then`, or the command with its params.
fn ask_with(
    app: &mut VectorcraftApp,
    document: Option<DocumentOwner>,
    message: &str,
    detail: &str,
    yes: &str,
    (command, params): (String, Value),
    then: Option<Then>,
) {
    let Some(dialogs) = app.dialogs() else {
        app.status(format!("{message} (no window to ask in)"));
        return;
    };
    let mut prompt = StandardPrompt::custom(message.to_string());
    if !detail.is_empty() {
        prompt = prompt.paragraph(detail.to_string());
    }
    let (scope, automated, picked) = (ScopeHandle::capture(), app.automation_asked(), PickedOwn::of(app));
    let asked = Asked { command, params, then, document, scope, automated, picked };
    let prompt = prompt.button(PromptChoice::Proceed, yes.to_string()).button(PromptChoice::Cancel, tl!("Cancel"));
    open_question_on(app, &dialogs, Question { prompt: QuestionPrompt::Ok(Box::new(prompt)), asked: Some(asked) });
}

/// Opens `question` in place of the one open now, whose answer nothing waits for any more.
fn open_question_on(app: &mut VectorcraftApp, dialogs: &WindowDialogs, question: Question) {
    drop_asked(app, SaveQuestion::Losing);
    dialogs.with(|host| host.open(question));
}

/// Ask File › Revert's question about the active document with the framework's unsaved-changes question: `message` and,
/// under it, `detail`, both in the UI language. Revert runs `file.revert` with `confirmed` while that document is
/// active; Cancel has the focus first and keeps the changes, and Enter answers nothing. A programmatic OK
/// (`ui.dialog.confirm`) answers Revert.
pub(crate) fn ask_revert(app: &mut VectorcraftApp, message: &str, detail: &str) {
    let Some((uid, name)) = app.session.active().map(|st| (st.uid, st.title())) else {
        return;
    };
    let Some(dialogs) = app.dialogs() else {
        app.status(format!("{message} (no window to ask in)"));
        return;
    };
    let dialog = HostedUnsavedChangesDialog::new(UnsavedChangesDialog::new(CloseScope::Revert, name).message(format!("{message}\n\n{detail}")));
    let asked = Asked {
        command: "file.revert".to_string(),
        params: json!({ "confirmed": true }),
        then: None,
        document: Some(DocumentOwner { uid, reverts: None }),
        scope: ScopeHandle::capture(),
        automated: app.automation_asked(),
        picked: PickedOwn::default(),
    };
    open_question_on(app, &dialogs, Question { prompt: QuestionPrompt::Revert(Box::new(dialog)), asked: Some(asked) });
}

/// Tell the user `message` (with an optional `detail` line), both in the UI language, in a dialog
/// they close. While another dialog is open (the message comes from work in the background) it
/// waits its turn instead of replacing it: neither what the user was doing there nor the message
/// is lost.
pub fn tell(app: &mut VectorcraftApp, message: &str, detail: &str) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    // A message already waiting is not queued twice, and at most `MAX_WAITING` wait.
    let told = &mut app.told.0;
    if told.len() >= super::host::MAX_WAITING || told.iter().any(|(m, d)| m == message && d == detail) {
        return;
    }
    told.push((message.to_string(), detail.to_string()));
    dialogs.with(|host| open_or_wait(host, message_dialog(message, detail)));
}

/// [`tell`] over the open dialog `parent`, at once: the message shows above it, and `parent` shows again when the
/// message closes.
pub(crate) fn tell_over(app: &mut VectorcraftApp, parent: DialogId, message: &str, detail: &str) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    // Shown before the messages waiting their turn, so it is the first the host closes.
    app.told.0.insert(0, (message.to_string(), detail.to_string()));
    dialogs.with(|host| host.open_child(message_dialog(message, detail), parent));
}

fn message_dialog(message: &str, detail: &str) -> Message {
    Message(HostedAlert::new(Alert::new(message.to_string(), detail.to_string()).ok_label(tl!("Close"))))
}

/// Opens `dialog` at once when no other dialog is open or waiting, else queues it to open after them.
fn open_or_wait<D: StackDialog>(host: &mut DialogHost, dialog: D) {
    if host.is_empty() {
        host.open(dialog);
    } else {
        host.enqueue(StartupStage::Warning, dialog);
    }
}

/// [`ask_replace_files_noting`], whose OK runs `command` with `params` ([`run_again`]).
#[cfg(test)]
pub(crate) fn ask_replace_files(app: &mut VectorcraftApp, doc: u64, files: &[String], allowed: &[String], note: &str, command: &str, params: Value) {
    ask_replace_files_noting(app, doc, files, allowed, note, run_again(command, params));
}

/// Runs the save or export `command` with `params`, and opens a PDF saved with View PDF after Saving.
pub(crate) fn run_again(command: &str, params: Value) -> Then {
    let command = command.to_string();
    let view = params["options"]["viewAfterSaving"] == true;
    Box::new(move |app: &mut VectorcraftApp| {
        let r = app.run(&command, params)?;
        if view {
            crate::io::save::view_written(app, &r);
        }
        Ok(r)
    })
}

/// Ask whether to replace `files`, files that are there beside the one a save or export of the
/// document `doc` (its uid) writes, which the save panel did not ask about (a file per artboard, a
/// linked image). OK runs `then` on that document, now replacing those files and `allowed` (those an
/// earlier OK allowed); Cancel writes nothing.
/// A late collision can follow completed output files: `note` explains what Cancel still skips.
pub(crate) fn ask_replace_files_noting(app: &mut VectorcraftApp, doc: u64, files: &[String], allowed: &[String], note: &str, then: Then) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    let name = |f: &String| vectorcraft_engine::cmd::fileio::file_name(f);
    let first = files.first().map(name).unwrap_or_default();
    app.saves.replace_count += 1;
    let number = app.saves.replace_count;
    // The host keeps the answer of each question apart, so the next one, which opens once this one closes, leaves it.
    let prompt = StandardPrompt::replace_file(first, None)
        .instance((REPLACE_FILES, number))
        .paragraph(note.to_string())
        .lines(files.iter().skip(1).map(|f| name(f).into()))
        .tag(ReplaceFiles {
            doc,
            files: files.to_vec(),
            allowed: allowed.to_vec(),
            then,
            scope: ScopeHandle::capture(),
            automated: app.automation_asked(),
            picked: PickedOwn::of(app),
        });
    let prompt = ReplacePrompt::new(prompt, AskedFiles::of(app, files));
    // Asked when a Background Save or Export ends: a dialog open then stays, and this waits its turn
    // (however many messages wait: the save or export needs the answer).
    dialogs.with(|host| open_or_wait(host, ReplaceFilesPrompt(prompt, number)));
    app.saves.replace_unanswered.push((doc, number));
    app.saves.replace_asked = true;
}

/// Ask whether to edit type whose story is drawn in fonts that aren't available, which the Type
/// tool names in `p` (`token`, `missing` and `style`: "family style" names, `more`: how many more
/// there are). The detail names each font (family and style, the family's own names, which are
/// not translated). OK starts the edit where the type was clicked; Cancel and Escape start nothing.
/// While another dialog or a popup is open (a press sent with `ui.pointer` reaches the tool then),
/// it stays and the Type tool forgets the edit, as Cancel would. A panel in an icon column's flyout
/// does not count, and the question asks over it ([`VectorcraftApp::dialog_has_keys`]).
pub(crate) fn ask_missing_font_edit(app: &mut VectorcraftApp, p: &Value) {
    let Some(token) = p.get("token").and_then(Value::as_u64) else {
        return;
    };
    let Some(dialogs) = app.dialogs() else {
        answer_missing_font_edit(app, token, false);
        return;
    };
    if app.dialog_has_keys() && !dialogs.with(|host| host.is_open::<MissingFontQuestion>()) {
        answer_missing_font_edit(app, token, false);
        return;
    }
    let names = |k: &str| p.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    let mut fonts = names("missing");
    fonts.extend(names("style"));
    if p.get("more").and_then(Value::as_u64).is_some_and(|n| n > 0) {
        fonts.push("…".to_string());
    }
    let detail = format!("{}\n{}", fonts.join(", "), tl!("These fonts aren't available. Their text shows in another font."));
    let prompt = StandardPrompt::custom(tl!("Edit type set in fonts that aren't available?"))
        .paragraph(detail)
        .button(PromptChoice::Proceed, tl!("OK"))
        .button(PromptChoice::Cancel, tl!("Cancel"));
    dialogs.with(|host| {
        host.open(MissingFontQuestion(prompt));
        // Replacing a prompt leaves its Cancel in the host. The tool is already waiting on the new token.
        let _ = host.take::<MissingFontQuestion>();
    });
    app.missing_font_edit_token = Some(token);
}

/// Give the Type tool the answer to [`ask_missing_font_edit`]'s question about the edit `token`
/// names: with `ok` the edit starts at once; without, the tool forgets it.
fn answer_missing_font_edit(app: &mut VectorcraftApp, token: u64, ok: bool) {
    app.session.set_tool_option("missingFontEdit", &json!({"token": token, "ok": ok}));
    if ok {
        let r = app.session.tool_poll(app.view_info(), false);
        crate::canvas::apply_requests(app, r);
    }
}

/// Each frame: runs the command of a confirmation answered OK or Revert, and forgets the messages
/// the user closed. The command runs after the host's lock is released and the question is closed,
/// so a dialog the command opens stays open.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &Context) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    if let Some(DialogResult::Ok(Some(asked))) = dialogs.with(|host| host.take::<Question>()) {
        let Asked { command, params, then, document, scope, automated, picked } = asked;
        let refusal = document.and_then(|owner| match app.session.active() {
            Some(st) if st.uid == owner.uid => {
                owner.reverts.filter(|reverts| *reverts != st.reverts).map(|_| tl!("The document was reverted. Reopen this dialog to continue."))
            }
            _ => Some(tl!("This dialog was opened in a different document.")),
        });
        if let Some(reason) = refusal {
            app.status(reason);
        } else if let Err(e) = crate::file_asks::as_answered(app, scope, automated, |app| {
            // What follows a save that asked waits for the save that OK runs.
            run_answered(app, SaveQuestion::Losing, false, |app| {
                picked.run(app, |app| match then {
                    Some(then) => then(app),
                    // The question about modified links: their files are read off the UI thread.
                    None if command == "links.update" => crate::panels::links::update_from_menu(app, params).map(|()| Value::Null),
                    None => app.run(&command, params),
                })
            })
        }) {
            app.status(e);
        }
    }
    if !dialogs.with(|host| host.is_open::<Question>()) {
        drop_asked(app, SaveQuestion::Losing);
    }
    // The host opens queued messages in `enqueue` order, so the one closed is the oldest.
    while dialogs.with(|host| host.take::<Message>()).is_some() {
        if !app.told.0.is_empty() {
            app.told.0.remove(0);
        }
    }
}

/// Each frame: the Type tool's answer to the missing-fonts question. OK starts the edit; Cancel
/// and every other way it closed make the tool forget it.
pub(crate) fn pump_missing_font(app: &mut VectorcraftApp, _ctx: &Context) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    if let Some(result) = dialogs.with(|host| host.take::<MissingFontQuestion>())
        && let Some(token) = app.missing_font_edit_token.take()
    {
        let ok = matches!(result, DialogResult::Ok(answer) if answer.choice == PromptChoice::Proceed);
        answer_missing_font_edit(app, token, ok);
    }
}

/// The OK or Cancel confirmation open now, if one is: its message and detail as shown, and the command OK runs.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn open_question(app: &VectorcraftApp) -> Option<(String, String, String)> {
    app.dialogs()?.with(|host| {
        let question = host.get::<Question>()?;
        let QuestionPrompt::Ok(prompt) = &question.prompt else { return None };
        let asked = question.asked.as_ref()?;
        Some((prompt.shown_message(&app.host), prompt.shown_paragraphs(&app.host).join("\n"), asked.command.clone()))
    })
}

/// Whether File › Revert's question is open.
#[cfg(test)]
pub(crate) fn revert_question_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|host| host.get::<Question>().is_some_and(|q| matches!(q.prompt, QuestionPrompt::Revert(_)))))
}

/// The message open now, if one is: its message and detail.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn open_message(app: &VectorcraftApp) -> Option<(String, String)> {
    // The host opens queued messages in `enqueue` order, so the one open is the oldest told.
    app.dialogs()?.with(|host| host.is_open::<Message>()).then(|| app.told.0.first().cloned()).flatten()
}

/// The files the question about replacing files names, while it is open.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn open_replace_files(app: &VectorcraftApp) -> Option<Vec<String>> {
    app.dialogs()?.with(|host| host.get::<ReplaceFilesPrompt>().and_then(|q| q.0.prompt.tag_as::<ReplaceFiles>().map(|tag| tag.files.clone())))
}

/// The text under the question about replacing files as shown, while it is open.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn open_replace_note(app: &VectorcraftApp) -> Option<String> {
    app.dialogs()?.with(|host| Some(host.get::<ReplaceFilesPrompt>()?.0.prompt.shown_paragraphs(&app.host).join("\n")))
}

/// Whether the open question about replacing files runs its command confined to automation roots,
/// and whether as automation, while it is open.
#[cfg(test)]
pub(crate) fn open_replace_files_access(app: &VectorcraftApp) -> Option<(bool, bool)> {
    app.dialogs()?.with(|host| {
        let tag = host.get::<ReplaceFilesPrompt>()?.0.prompt.tag_as::<ReplaceFiles>()?;
        Some((tag.scope.clone().run(vectorcraft_engine::file_access::current).is_some(), tag.automated))
    })
}
