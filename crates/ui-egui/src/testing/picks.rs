//! A scripted file service for the file picks, and the answers to the dialogs a test opens.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

// PLAN: assumed ui-egui depends on craft-host, craft-ui-panels and craft-ui (hub-w1/hub-w2 add them).
use craft::host::{Host, PickRequest, Picked, ScriptedFiles};
use craft::ui::dialog::{DialogId, HeldOk, OpenDialog, PromptKind};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::dialogs::confirm::{REPLACE_FILES, ReplacePrompt};
use crate::{Services, VectorcraftApp, file_asks};

/// The drawing [`scripted`]'s reader finds at every path.
pub const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="10" height="10"/></svg>"#;

/// The scripted file service of one test: picks stay open until the test answers them.
pub struct Picker {
    files: Arc<ScriptedFiles>,
    written: Rc<RefCell<Vec<String>>>,
}

impl Picker {
    /// The requests of every pick asked so far.
    pub fn requests(&self) -> Vec<PickRequest> {
        self.files.requests()
    }
    /// The newest open pick answers `paths`.
    pub fn answer(&self, paths: &[&str]) {
        self.files.answer(Picked::Paths(paths.iter().map(PathBuf::from).collect()));
    }
    /// The newest open pick answers `files` by name and contents, as the web's picker does.
    pub fn answer_contents(&self, files: &[(&str, &[u8])]) {
        self.files.answer(Picked::Contents(files.iter().map(|(name, bytes)| ((*name).to_string(), bytes.to_vec())).collect()));
    }
    /// The newest open Save pick answers `path`, with the index of the file type picked in the panel.
    pub fn answer_saved(&self, path: &str, file_type: Option<usize>) {
        self.files.answer(Picked::Saved { path: PathBuf::from(path), file_type });
    }
    /// The newest open pick is cancelled.
    pub fn cancel(&self) {
        self.files.answer(Picked::Cancelled);
    }
    /// The newest open pick fails with `why`, as the browser's picker does when it cannot read the file.
    pub fn fail(&self, why: &str) {
        self.files.answer(Picked::Failed(why.into()));
    }
    /// The bytes a save through the service (`Files::save`) wrote to `path`.
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.files.file(std::path::Path::new(path))
    }
    /// The paths files were written to.
    pub fn written(&self) -> Vec<String> {
        self.written.borrow().clone()
    }
}

/// Give `app` a scripted file service, a reader of [`SVG`] at any path (unless it has a reader) and
/// a writer that lists the paths written.
pub fn scripted(app: &mut VectorcraftApp) -> Picker {
    scripted_files(app, ScriptedFiles::held())
}

/// [`scripted`] whose save panels found no file at the name they answer, so they asked about none.
pub fn scripted_unasked(app: &mut VectorcraftApp) -> Picker {
    scripted_files(app, ScriptedFiles::held().saving_unasked())
}

/// [`scripted`] with picks that report whether they are sheets on the window (macOS).
pub fn scripted_sheets(app: &mut VectorcraftApp, on: bool) -> Picker {
    scripted_files(app, ScriptedFiles::held().sheets(on))
}

/// [`scripted`] with a browser's file service: picks answer names and contents, not paths.
pub fn scripted_browser(app: &mut VectorcraftApp) -> Picker {
    scripted_files(app, ScriptedFiles::held().in_browser())
}

/// [`scripted`] with `files` as the app's file service: the app's host carries it, and so does the
/// window's context, as a frame installs the app's host there.
fn scripted_files(app: &mut VectorcraftApp, files: ScriptedFiles) -> Picker {
    let files = Arc::new(files);
    install_files(app, files.clone());
    picker(app, files)
}

/// [`scripted_browser`] installed as the web shell installs its file service: in the window's context only, while
/// the app's own host keeps its default service, which has no picker.
pub fn scripted_web(app: &mut VectorcraftApp) -> Picker {
    let files = Arc::new(ScriptedFiles::held().in_browser());
    install_window_files(app, files.clone());
    picker(app, files)
}

/// Makes `files` the file service of `app`'s window's context only, as the web shell installs its browser service;
/// the app's own host keeps its service. An app without a window gets one.
pub fn install_window_files(app: &mut VectorcraftApp, files: Arc<ScriptedFiles>) {
    let ctx = app.ui_ctx.get_or_insert_with(crate::testing::ui_context).clone();
    app.host.with_files(files).install(&ctx);
}

/// The [`Picker`] of `files`, with the reader and writer [`scripted`] describes.
pub fn picker(app: &mut VectorcraftApp, files: Arc<ScriptedFiles>) -> Picker {
    let written = Rc::new(RefCell::new(Vec::new()));
    let w = written.clone();
    app.services.read.get_or_insert_with(|| Box::new(|_: &str| Ok(SVG.to_vec())));
    // A writer the test gave goes on getting the bytes.
    let mut given = app.services.write.take();
    app.services.write = Some(Box::new(move |path: &str, bytes: &[u8]| {
        w.borrow_mut().push(path.to_string());
        given.as_mut().map_or(Ok(()), |write| write(path, bytes))
    }));
    Picker { files, written }
}

/// Makes `files` the file service of `app`'s host and of its window's context, as a frame installs the app's host
/// there; an app without a window gets one.
pub fn install_files(app: &mut VectorcraftApp, files: Arc<ScriptedFiles>) {
    let ctx = app.ui_ctx.get_or_insert_with(crate::testing::ui_context).clone();
    app.host = Arc::new(app.host.with_files(files));
    Host::clone(&app.host).install(&ctx);
}

/// Runs `command` with no path: it asks for a file and replies that it waits for the pick (fl.A3).
pub fn asks(app: &mut VectorcraftApp, command: &str) {
    assert_eq!(app.run(command, json!({})), Ok(json!({"pending": "fileDialog"})), "{command} waits for its pick");
}

/// Run what the frame runs for the picks: their continuations, then the saves.
pub fn poll(app: &mut VectorcraftApp, ctx: &egui::Context) {
    file_asks::poll(app);
    crate::io::save::pump(app, ctx);
}

/// The dialogs the window has open, in opening order (the top one last).
pub fn open_dialogs(app: &VectorcraftApp) -> Vec<OpenDialog> {
    app.dialogs().map(|d| d.with(|h| h.open_dialogs())).unwrap_or_default()
}

/// Sets `fields` of dialog `id` as a person editing them would, presses OK when `ok`, and runs the
/// app's pump over the answer. A disabled OK does nothing, so the caller checks what the press did.
/// A dialog that holds its OK files the answer for the app; once the pump accepted it the dialog
/// closes, as its next pass would close it.
pub fn answer_dialog(app: &mut VectorcraftApp, id: DialogId, fields: &[(&str, Value)], ok: bool) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| {
        for (field, value) in fields {
            h.set_json_field(&ctx, id, field, value.clone()).unwrap_or_else(|e| panic!("{field}: {e}"));
        }
        if ok {
            h.confirm_by_id(&ctx, id);
        }
    });
    crate::dialogs::host::pump(app, &ctx);
    if host.with(|h| h.held_state(id) == Some(HeldOk::Accepted) && h.confirm_by_id(&ctx, id)) {
        crate::dialogs::host::pump(app, &ctx);
    }
}

/// The open question whether to replace a file: [`file_asks::ask_replace`]'s, with the file name it
/// names, or the replace-files question of a save or export, which names a list.
fn replace_question(app: &VectorcraftApp) -> Option<(DialogId, Option<String>)> {
    app.dialogs()?.with(|h| {
        h.open_dialogs().into_iter().rev().find_map(|d| {
            if d.key.as_deref() == Some(REPLACE_FILES) {
                return Some((d.id, None));
            }
            match h.get_by_id::<ReplacePrompt>(d.id)?.prompt().kind() {
                PromptKind::ReplaceFile { name, .. } => Some((d.id, Some(name.clone()))),
                _ => None,
            }
        })
    })
}

/// The file name the open replace question ([`file_asks::ask_replace`]) names.
pub fn replace_asked(app: &VectorcraftApp) -> Option<String> {
    replace_question(app).and_then(|(_, name)| name)
}

/// Proceeds with (`proceed`) or cancels the open replace question, then runs the app's pump over
/// the answer, where what it allows is written.
pub fn answer_replace(app: &mut VectorcraftApp, proceed: bool) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let (id, _) = replace_question(app).expect("a replace question is open");
    let host = app.dialogs().expect("the window's dialog host");
    let answered = host.with(|h| if proceed { h.confirm_by_id(&ctx, id) } else { h.cancel_by_id(&ctx, id) });
    assert!(answered, "the replace question took the answer");
    crate::dialogs::host::pump(app, &ctx);
}

/// Opens a question on the window and draws one frame, so the app counts a dialog open → its id.
pub fn show_question(app: &mut VectorcraftApp) -> DialogId {
    let ctx = app.ui_ctx.get_or_insert_with(crate::testing::ui_context).clone();
    crate::dialogs::confirm::ask(app, "Go on?", "", "edit.undo", json!({}));
    draw_dialogs(app, &ctx);
    open_dialogs(app).last().map(|d| d.id).expect("the question is open")
}

/// Closes dialog `id` and draws one frame, so the app no longer counts it open.
pub fn close_shown(app: &mut VectorcraftApp, id: DialogId) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    app.dialogs().expect("the window's dialog host").with(|h| h.cancel_by_id(&ctx, id));
    draw_dialogs(app, &ctx);
}

/// One frame that draws the open dialogs and runs the app's pump over their answers.
pub fn draw_dialogs(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| dialogs(app, ui));
    out.textures_delta.clear();
}

/// Presses Cancel on dialog `id` and runs the app's pump over the answer.
pub fn cancel_dialog(app: &mut VectorcraftApp, id: DialogId) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let host = app.dialogs().expect("the window's dialog host");
    assert!(host.with(|h| h.cancel_by_id(&ctx, id)), "Cancel was refused");
    crate::dialogs::host::pump(app, &ctx);
}

/// An app with no document and no services.
pub fn app() -> VectorcraftApp {
    VectorcraftApp::new(Session::new(), Services::default())
}

/// The open dialogs, drawn as the shell draws them, then the app's pump over their answers.
pub fn dialogs(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    crate::dialogs::color_picker::follow_owners(app);
    if let Some(host) = app.dialogs() {
        host.with(|h| h.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
}
