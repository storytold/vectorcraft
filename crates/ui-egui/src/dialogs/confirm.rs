//! Questions and messages on the dialog host: a question answered with OK or Cancel, where OK runs
//! a command ([`ask`]); a message with a Close button ([`tell`]); the question whether a save or
//! export may replace files ([`ask_replace_files`]); the Type tool's missing-fonts question
//! ([`ask_missing_font_edit`]). Both texts are shown as given: callers translate their template
//! before filling in a name, so the name is never translated.

use craft::ui::dialog::{Alert, DialogHost, DialogId, DialogResult, HostedAlert, PromptChoice, StackDialog, StandardPrompt, StartupStage};
use egui::Context;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::ScopeHandle;

use crate::VectorcraftApp;

/// The key of a confirmation, and what the reply of a command that opened one says is pending.
pub const KIND: &str = "confirm";

/// The key of a message with a Close button only ([`tell`]).
pub const MESSAGE: &str = "message";

/// The key of the question about replacing files ([`ask_replace_files`]), and what the reply of a save or export
/// says is pending while it asks.
pub const REPLACE_FILES: &str = "replaceFiles";

/// The key of the question a click or double-click asks before it edits type set in fonts that
/// aren't available ([`ask_missing_font_edit`]).
pub const MISSING_FONT_EDIT: &str = vectorcraft_tools::text::MISSING_FONT_EDIT;

/// Writes the `StackDialog` impl of a wrapper around `$inner` that forwards everything to it and
/// answers `$key` as its id and key. `StandardPrompt` derives its id from the kind of question and
/// the host keeps results per type, so each family of questions is a type of its own: taking one
/// family's answer never takes another's.
macro_rules! wrapped_dialog {
    ($wrapper:ident, $inner:ty, $key:expr) => {
        impl ::craft::ui::dialog::StackDialog for $wrapper {
            type Result = <$inner as ::craft::ui::dialog::StackDialog>::Result;

            fn id(&self) -> ::craft::ui::dialog::DialogId {
                ::craft::ui::dialog::dialog_id($key)
            }

            fn instance(&self) -> Option<::craft::ui::dialog::DialogId> {
                <$inner as ::craft::ui::dialog::StackDialog>::instance(&self.0)
            }

            fn key(&self) -> Option<&str> {
                Some($key)
            }

            fn show(
                &mut self,
                ui: &mut ::egui::Ui,
                stack: &::craft::ui::dialog::DialogStack,
            ) -> Option<::craft::ui::dialog::DialogResult<Self::Result>> {
                <$inner as ::craft::ui::dialog::StackDialog>::show(&mut self.0, ui, stack)
            }

            fn confirm(&mut self, ctx: &::egui::Context) -> Option<Self::Result> {
                <$inner as ::craft::ui::dialog::StackDialog>::confirm(&mut self.0, ctx)
            }

            fn held_state(&self) -> Option<::craft::ui::dialog::HeldOk> {
                <$inner as ::craft::ui::dialog::StackDialog>::held_state(&self.0)
            }

            fn json_fields(&self) -> Option<::serde_json::Value> {
                <$inner as ::craft::ui::dialog::StackDialog>::json_fields(&self.0)
            }

            fn set_json_field(&mut self, ctx: &::egui::Context, field: &str, value: ::serde_json::Value) -> Result<(), String> {
                <$inner as ::craft::ui::dialog::StackDialog>::set_json_field(&mut self.0, ctx, field, value)
            }

            fn cancelled(&mut self, ctx: &::egui::Context) {
                <$inner as ::craft::ui::dialog::StackDialog>::cancelled(&mut self.0, ctx)
            }

            fn preview_color(&mut self, key: &str, color: Option<::craft::theme::Srgba>) {
                <$inner as ::craft::ui::dialog::StackDialog>::preview_color(&mut self.0, key, color)
            }
        }
    };
}
pub(crate) use wrapped_dialog;

/// A confirmation: its tag is an [`Asked`].
pub(crate) struct Question(StandardPrompt);

/// What an approved confirmation runs. Raster Options carries its accepted resolution
/// through the retry without exposing that intent as a command option.
#[derive(Clone)]
pub(crate) enum Followup {
    Command(String),
    RasterExport(f64),
}

impl From<&str> for Followup {
    fn from(command: &str) -> Self {
        Self::Command(command.to_string())
    }
}

impl Followup {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Command(command) => command,
            Self::RasterExport(_) => "file.exportAs",
        }
    }

    pub(crate) fn run(self, app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
        match self {
            Self::Command(command) => app.run(&command, params),
            Self::RasterExport(ppi) => {
                // As `file.exportAs` through [`VectorcraftApp::run`]: refused while a plug-in run
                // holds the documents, and counted by the hang beacon.
                if crate::plugin_runs::holds_documents(app) {
                    return Err(vectorcraft_engine::EngineError::PluginBusy.to_string());
                }
                app.beacon.command("file.exportAs");
                crate::prefs_dialog::apply_prefs_resets(app);
                let result = crate::io::export_remembering_resolution(
                    app,
                    params["format"].as_str(),
                    params["path"].as_str().map(str::to_string),
                    &params,
                    Some(ppi),
                );
                crate::prefs_dialog::apply_prefs_resets(app);
                result
            }
        }
    }
}

/// What OK does: writes bytes taken when the question was asked, for one.
pub(crate) type Then = Box<dyn FnOnce(&mut VectorcraftApp) -> Result<Value, String> + Send>;

/// The tag of a confirmation ([`ask`]): what OK runs, and the access it runs under.
struct Asked {
    command: Followup,
    params: Value,
    /// Run on OK instead of `command` ([`ask_then`]).
    then: Option<Then>,
    /// The document that must still be active for a document-specific confirmation.
    document: Option<DocumentOwner>,
    /// The automation roots in force when asked: the command runs under them.
    scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]): the command runs as automation.
    automated: bool,
}

struct DocumentOwner {
    uid: u64,
    reverts: Option<u64>,
}

wrapped_dialog!(Question, StandardPrompt, KIND);

/// A message with a Close button.
pub(crate) struct Message(HostedAlert);
wrapped_dialog!(Message, HostedAlert, MESSAGE);

/// The Type tool's question whether to edit type set in fonts that aren't available.
pub(crate) struct MissingFontQuestion(StandardPrompt);
wrapped_dialog!(MissingFontQuestion, StandardPrompt, MISSING_FONT_EDIT);

/// The question whether a save or export may replace files; its tag is a [`ReplaceFiles`].
pub(crate) struct ReplaceFilesPrompt(StandardPrompt);
wrapped_dialog!(ReplaceFilesPrompt, StandardPrompt, REPLACE_FILES);

/// The tag of the question whether a save or export may replace files ([`ask_replace_files`]).
pub(crate) struct ReplaceFiles {
    /// The uid of the document that asked.
    pub(crate) doc: u64,
    /// The files that are there and which the question names.
    pub(crate) files: Vec<String>,
    /// The files an earlier OK allowed.
    pub(crate) allowed: Vec<String>,
    /// The command OK runs again on that document.
    pub(crate) command: Followup,
    /// Its params.
    pub(crate) params: Value,
    /// The automation roots in force when asked: the command runs again under them.
    pub(crate) scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]): the command runs again as automation.
    pub(crate) automated: bool,
}

/// Ask `message` (with an optional `detail` line), both in the UI language; OK runs `command`
/// with `params`.
pub fn ask(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: Value) {
    ask_for(app, None, message, detail, command, params);
}

/// Ask about the active document. OK is valid only while that document is active.
pub(crate) fn ask_in_document(app: &mut VectorcraftApp, message: &str, detail: &str, command: impl Into<Followup>, params: Value) {
    if let Some(document) = app.session.active().map(|st| DocumentOwner { uid: st.uid, reverts: None }) {
        ask_for(app, Some(document), message, detail, command, params);
    }
}

/// Ask about items in the active document. Reverting its contents invalidates the approval.
pub(crate) fn ask_in_document_contents(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: Value) {
    if let Some(document) = app.session.active().map(|st| DocumentOwner { uid: st.uid, reverts: Some(st.reverts) }) {
        ask_for(app, Some(document), message, detail, command, params);
    }
}

/// Ask `message` (with an optional `detail` line); OK runs `then`.
pub(crate) fn ask_then(app: &mut VectorcraftApp, message: &str, detail: &str, then: Then) {
    ask_with(app, None, message, detail, Followup::Command(String::new()), Value::Null, Some(then));
}

fn ask_for(app: &mut VectorcraftApp, document: Option<DocumentOwner>, message: &str, detail: &str, command: impl Into<Followup>, params: Value) {
    ask_with(app, document, message, detail, command.into(), params, None);
}

fn ask_with(
    app: &mut VectorcraftApp,
    document: Option<DocumentOwner>,
    message: &str,
    detail: &str,
    command: Followup,
    params: Value,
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
    let asked = Asked { command, params, then, document, scope: ScopeHandle::capture(), automated: app.automation_asked() };
    let prompt = prompt.button(PromptChoice::Proceed, tl!("OK")).button(PromptChoice::Cancel, tl!("Cancel")).tag(asked);
    dialogs.with(|host| host.open(Question(prompt)));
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

/// Ask whether to replace `files`, files that are there beside the one a save or export of the
/// document `doc` (its uid) writes, which the save panel did not ask about (a file per artboard, a
/// linked image). OK runs `command` with `params` again on that document, now replacing those
/// files and `allowed` (those an earlier OK allowed); Cancel writes nothing.
pub(crate) fn ask_replace_files(
    app: &mut VectorcraftApp,
    doc: u64,
    files: &[String],
    allowed: &[String],
    command: impl Into<Followup>,
    params: Value,
) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    let name = |f: &String| vectorcraft_engine::cmd::fileio::file_name(f);
    let first = files.first().map(name).unwrap_or_default();
    let prompt = StandardPrompt::replace_file(first, None).lines(files.iter().skip(1).map(|f| name(f).into())).tag(ReplaceFiles {
        doc,
        files: files.to_vec(),
        allowed: allowed.to_vec(),
        command: command.into(),
        params,
        scope: ScopeHandle::capture(),
        automated: app.automation_asked(),
    });
    // Asked when a Background Save or Export ends: a dialog open then stays, and this waits its turn
    // (however many messages wait: the save or export needs the answer).
    dialogs.with(|host| open_or_wait(host, ReplaceFilesPrompt(prompt)));
}

/// Ask whether to edit type whose story is drawn in fonts that aren't available, which the Type
/// tool names in `p` (`token`, `missing` and `style`: "family style" names, `more`: how many more
/// there are). The detail names each font (family and style, the family's own names, which are
/// not translated). OK starts the edit where the type was clicked; Cancel and Escape start nothing.
/// While another dialog is open (a press sent with `ui.pointer` reaches the tool then), that dialog
/// stays and the Type tool forgets the edit, as Cancel would.
pub(crate) fn ask_missing_font_edit(app: &mut VectorcraftApp, p: &Value) {
    let Some(token) = p.get("token").and_then(Value::as_u64) else {
        return;
    };
    let Some(dialogs) = app.dialogs() else {
        answer_missing_font_edit(app, token, false);
        return;
    };
    if app.any_dialog_open() && !dialogs.with(|host| host.is_open::<MissingFontQuestion>()) {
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

/// Each frame: runs the command of a confirmation answered OK, and forgets the messages the user
/// closed. The command runs after the host's lock is released and the question is closed, so a
/// dialog the command opens stays open.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &Context) {
    let Some(dialogs) = app.dialogs() else {
        return;
    };
    if let Some(DialogResult::Ok(mut answer)) = dialogs.with(|host| host.take::<Question>())
        && answer.choice == PromptChoice::Proceed
        && let Some(Asked { command, params, then, document, scope, automated }) = answer.take_tag::<Asked>()
    {
        let refusal = document.and_then(|owner| match app.session.active() {
            Some(st) if st.uid == owner.uid => {
                owner.reverts.filter(|reverts| *reverts != st.reverts).map(|_| tl!("The document was reverted. Reopen this dialog to continue."))
            }
            _ => Some(tl!("This dialog was opened in a different document.")),
        });
        if let Some(reason) = refusal {
            app.status(reason);
        } else if let Err(e) = scope.run(|| {
            crate::file_asks::as_automated(app, automated, |app| match then {
                Some(then) => then(app),
                None => command.run(app, params),
            })
        }) {
            app.status(e);
        }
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

/// The confirmation open now, if one is: its message and detail as shown, and the command OK runs.
#[cfg(test)]
pub(crate) fn open_question(app: &VectorcraftApp) -> Option<(String, String, String)> {
    app.dialogs()?.with(|host| {
        let prompt = &host.get::<Question>()?.0;
        let asked = prompt.tag_as::<Asked>()?;
        Some((prompt.shown_message(&app.host), prompt.shown_paragraphs(&app.host).join("\n"), asked.command.name().to_string()))
    })
}

/// The message open now, if one is: its message and detail.
#[cfg(test)]
pub(crate) fn open_message(app: &VectorcraftApp) -> Option<(String, String)> {
    // The host opens queued messages in `enqueue` order, so the one open is the oldest told.
    app.dialogs()?.with(|host| host.is_open::<Message>()).then(|| app.told.0.first().cloned()).flatten()
}

/// The files the question about replacing files names, while it is open.
#[cfg(test)]
pub(crate) fn open_replace_files(app: &VectorcraftApp) -> Option<Vec<String>> {
    app.dialogs()?.with(|host| host.get::<ReplaceFilesPrompt>().and_then(|q| q.0.tag_as::<ReplaceFiles>().map(|tag| tag.files.clone())))
}

/// Whether the open question about replacing files runs its command confined to automation roots,
/// and whether as automation, while it is open.
#[cfg(test)]
pub(crate) fn open_replace_files_access(app: &VectorcraftApp) -> Option<(bool, bool)> {
    app.dialogs()?.with(|host| {
        let tag = host.get::<ReplaceFilesPrompt>()?.0.tag_as::<ReplaceFiles>()?;
        Some((tag.scope.clone().run(vectorcraft_engine::file_access::current).is_some(), tag.automated))
    })
}
