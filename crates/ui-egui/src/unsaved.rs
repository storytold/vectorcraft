//! Closing documents with unsaved changes. File → Close / Close All, a tab's ×, Quit and the
//! window's close button first ask Save / Don't Save / Cancel for each document with unsaved edits (one
//! question per document); Cancel stops the whole operation and a cancelled Save As keeps the
//! document open.
//!
//! The question is the framework's `HostedUnsavedChangesDialog` on the dialog host, and a `CloseGuard`
//! (`VectorcraftApp::closing`) decides what comes next. Agents answer it like any other dialog:
//! `ui.dialog.set {field: "choice", value: "dontSave"}` then `ui.dialog.confirm`, or
//! `ui.dialog.cancel`. [`pump`] reads the answer each frame.

use craft::quit::{CloseAnswer, CloseGuard, CloseScope, GuardStep};
use craft::ui::dialog::{HostedUnsavedChangesDialog, UnsavedChangesDialog};
use serde_json::{Value, json};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::SaveMode;

use crate::{VectorcraftApp, io};

/// The `pending` value of the reply to a close that asks first (`{"pending": "saveChanges"}`); it
/// is not a dialog kind.
pub const KIND: &str = "saveChanges";

/// What continues after the asked document is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    /// File → Close or a tab's ×: only the asked document.
    Close,
    /// File → Close All.
    CloseAll,
    /// Quit or the window's close button.
    Quit,
}

impl Then {
    fn scope(self) -> CloseScope {
        if self == Then::Quit { CloseScope::Quit } else { CloseScope::Close }
    }

    /// The name [`close_all`] takes.
    fn name(self) -> &'static str {
        match self {
            Then::Close => "close",
            Then::CloseAll => "closeAll",
            Then::Quit => "quit",
        }
    }
}

/// A close operation that is asking: the guard over documents with unsaved edits (by [`DocState::uid`])
/// and what the operation does once they are answered.
pub(crate) struct Closing {
    guard: CloseGuard<u64>,
    /// For [`Then::Close`], the uid of the document that was in front before the question showed
    /// the asked one: once the asked document closes, that document is in front again while it is
    /// still open.
    front: Option<u64>,
    then: Then,
    /// The document whose save waits on a later frame (its Save As or a replace question).
    saving: Option<u64>,
}

/// Nothing closes while a file dialog's sheet is on the window (macOS): what asked for it runs
/// again when it answers. (Elsewhere the dialog is a window of its own, and closing goes on.)
pub(crate) fn refuse_while_picking(app: &VectorcraftApp) -> Result<(), String> {
    if app.file_sheet_open() { Err(crate::file_asks::busy().into()) } else { Ok(()) }
}

/// Finishes the work that decides whether there is anything left to save: the saves running in
/// the background, and an edit the active tool is computing on another thread (a Shape Builder
/// merge), which is applied.
pub fn finish_pending(app: &mut VectorcraftApp) {
    crate::background::wait_all(app);
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
}

/// The drawing or its SVG Source editor has edits that still need saving.
pub(crate) fn has_unsaved_changes(app: &VectorcraftApp, doc: &DocState) -> bool {
    doc.is_dirty() || app.ui.svg_source_editor.dirty_for(doc.uid)
}

/// File → Close (or a tab's ×) for document `i`.
pub fn close(app: &mut VectorcraftApp, i: usize) -> Result<Value, String> {
    refuse_while_picking(app)?;
    finish_pending(app);
    let doc = app.session.documents().get(i).ok_or("no such document")?;
    if has_unsaved_changes(app, doc) { ask(app, i, Then::Close) } else { close_now(app, i, None) }
}

/// File → Close All (`then` = `closeAll`) or Quit (`quit`): ask about documents with unsaved edits, or
/// finish once none is left.
pub fn close_all(app: &mut VectorcraftApp, then: &str) -> Result<Value, String> {
    refuse_while_picking(app)?;
    finish_pending(app);
    let then = if then == "quit" { Then::Quit } else { Then::CloseAll };
    if let Some(i) = app.session.documents().iter().position(|d| has_unsaved_changes(app, d)) {
        return ask(app, i, then);
    }
    if then == Then::Quit {
        // Nothing unsaved is left: no recovery copies either.
        vectorcraft_engine::cmd::recovery::forget_all(&mut app.session);
        // The host closes the window.
        app.ui.status = "quit".into();
        return Ok(Value::Null);
    }
    if app.session.documents().is_empty() {
        return Ok(json!({ "closed": 0 }));
    }
    let r = app.session.execute("file.closeAll", &json!({})).map_err(|e| e.to_string());
    app.sync_views();
    r
}

/// Does any open document have unsaved edits, including SVG Source drafts?
pub fn any_dirty(app: &VectorcraftApp) -> bool {
    app.session.documents().iter().any(|d| has_unsaved_changes(app, d))
}

/// The index of the open document with `uid`: documents may close while a question is open.
fn position(app: &VectorcraftApp, uid: u64) -> Option<usize> {
    app.session.documents().iter().position(|d| d.uid == uid)
}

/// Starts the operation at document `i` and asks about it. A single close asks only about `i`;
/// Close All and Quit ask about every document with unsaved edits from `i` on.
fn ask(app: &mut VectorcraftApp, i: usize, then: Then) -> Result<Value, String> {
    let docs = app.session.documents();
    let uid = docs.get(i).ok_or("no such document")?.uid;
    let uids = if then == Then::Close { vec![uid] } else { docs.iter().skip(i).filter(|d| has_unsaved_changes(app, d)).map(|d| d.uid).collect() };
    let front = app.session.active().map(|d| d.uid).filter(|f| then == Then::Close && *f != uid);
    let guard = CloseGuard::new(then.scope(), uids);
    show_question(app, &guard, uid)?;
    app.closing = Some(Closing { guard, front, then, saving: None });
    Ok(json!({ "pending": KIND }))
}

/// Shows document `uid` and opens the question about it on the dialog host.
fn show_question(app: &mut VectorcraftApp, guard: &CloseGuard<u64>, uid: u64) -> Result<(), String> {
    let i = position(app, uid).ok_or("no such document")?;
    app.session.set_active(i);
    let name = app.session.documents().get(i).map(|d| d.title()).ok_or("no such document")?;
    let (scope, remaining) = (guard.scope(), guard.remaining());
    // PLAN: assumed `VectorcraftApp::dialogs() -> Option<handle>` whose `with(|host: &mut DialogHost| ..)` runs on the host (wg.S1).
    let dialogs = app.dialogs().ok_or("no window")?;
    dialogs.with(|h| {
        h.open(HostedUnsavedChangesDialog::new(UnsavedChangesDialog::new(scope, name).remaining(remaining)));
    });
    Ok(())
}

/// Close document `i` through the engine command; [`VectorcraftApp::sync_views`] drops its view.
/// When `front` names a document that is still open, that document is in front afterwards.
fn close_now(app: &mut VectorcraftApp, i: usize, front: Option<u64>) -> Result<Value, String> {
    let r = app.session.execute("file.close", &json!({ "index": i })).map_err(|e| e.to_string())?;
    if let Some(j) = front.and_then(|uid| position(app, uid)) {
        app.session.set_active(j);
    }
    app.sync_views();
    if app.session.tool_id() == "artboard"
        && let Some(n) = app.session.active().map(|d| d.doc.artboards.len())
    {
        // Closing recreates the tool; restore the surviving document's displayed board.
        let selected = crate::panels::artboards::selected(app, n);
        crate::panels::artboards::select(app, selected);
    }
    Ok(r)
}

/// Saves document `i` and closes it. `false` when the save asked first (replacing a file that
/// would lose what opening it left out): the document stays open and the guard waits.
fn save_then_close(app: &mut VectorcraftApp, i: usize, front: Option<u64>) -> Result<bool, String> {
    app.session.set_active(i);
    let r = io::save(app, SaveMode::Save, &json!({}), false)?;
    close_if_saved(app, i, front, &r)
}

/// Closes document `i` after the save that replied `r`, once its file is written. `false` while the
/// save waits on a dialog. A background save is waited for first. If drawing edits or a source
/// draft remain unsaved, the document stays open and this returns an error.
fn close_if_saved(app: &mut VectorcraftApp, i: usize, front: Option<u64>, r: &Value) -> Result<bool, String> {
    if r.get("pending").is_some() {
        return Ok(false);
    }
    if r["background"] == true {
        crate::background::wait_all(app);
    }
    if let Some(doc) = app.session.documents().get(i).filter(|d| has_unsaved_changes(app, d)) {
        return Err(unsaved_close_status(app, doc));
    }
    close_now(app, i, front)?;
    Ok(true)
}

fn unsaved_close_status(app: &VectorcraftApp, doc: &DocState) -> String {
    if app.ui.svg_source_editor.dirty_for(doc.uid) {
        return tl!("The document is still open because its SVG Source draft is unsaved. Open SVG Source to review the draft.").to_owned();
    }
    format!("{}: not saved, so not closed", doc.title())
}

/// Reads the answer to the open question and carries the operation on. An error stops the
/// operation (the document stays open) and is reported in the status line.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.closing.is_none() {
        return;
    }
    if let Some(uid) = app.closing.as_ref().and_then(|c| c.saving) {
        finish_save(app, uid);
        ctx.request_repaint();
        return;
    }
    let Some(result) = app.dialogs().and_then(|d| d.with(|h| h.take::<HostedUnsavedChangesDialog>())) else { return };
    let Some(mut closing) = app.closing.take() else { return };
    // Closed from outside: the same as Cancel.
    let (answer, all) = result.ok().map_or((CloseAnswer::Cancel, false), |a| (a.answer, a.apply_to_all));
    let step = if all { closing.guard.answer_all(answer) } else { closing.guard.answer(answer) };
    advance(app, closing, step);
    ctx.request_repaint();
}

/// The save of document `uid` that a Save answer started and that waited on a later frame: once the
/// document is saved it closes and the operation goes on; while its dialog, the comparison of its
/// file or its write is still running it waits; given up (its Save As cancelled) the document stays
/// open and the operation stops.
fn finish_save(app: &mut VectorcraftApp, uid: u64) {
    let doc = app.session.documents().iter().find(|d| d.uid == uid);
    let unsaved = doc.filter(|d| has_unsaved_changes(app, d));
    let asking = app.dialogs().is_some_and(|d| d.with(|h| !h.open_dialogs().is_empty()));
    if unsaved.is_some() && (app.file_dialog_open() || asking || app.background.busy_with(uid) || io::save::checking(app, uid)) {
        return;
    }
    let failure = unsaved.map(|d| unsaved_close_status(app, d));
    let Some(mut closing) = app.closing.take() else { return };
    closing.saving = None;
    let step = match (position(app, uid), failure) {
        (Some(i), None) => match close_now(app, i, closing.front) {
            Ok(_) => closing.guard.saved(),
            Err(e) => {
                app.status(e);
                return;
            }
        },
        (None, _) => closing.guard.saved(),
        (Some(_), Some(status)) => {
            app.status(status);
            closing.guard.save_failed()
        }
    };
    advance(app, closing, step);
}

/// Acts on `step` until the guard asks a question again, waits, or stops.
fn advance(app: &mut VectorcraftApp, mut closing: Closing, mut step: GuardStep<u64>) {
    loop {
        step = match step {
            GuardStep::Cancelled => return,
            GuardStep::Finished => {
                if closing.then != Then::Close
                    && let Err(e) = close_all(app, closing.then.name())
                {
                    app.status(e);
                }
                return;
            }
            GuardStep::Ask(uid) => match position(app, uid) {
                // Closed meanwhile: there is nothing to ask about.
                None => closing.guard.discarded(),
                Some(_) => {
                    if let Err(e) = show_question(app, &closing.guard, uid) {
                        app.status(e);
                        return;
                    }
                    app.closing = Some(closing);
                    return;
                }
            },
            GuardStep::Discard(uid) => {
                if let Some(i) = position(app, uid)
                    && let Err(e) = close_now(app, i, closing.front)
                {
                    app.status(e);
                    return;
                }
                closing.guard.discarded()
            }
            GuardStep::Save(uid) => match position(app, uid) {
                None => closing.guard.saved(),
                Some(i) => match save_then_close(app, i, closing.front) {
                    Ok(true) => closing.guard.saved(),
                    // Save As or the replace-file question is open: the guard stays in `saving`.
                    Ok(false) => {
                        closing.saving = Some(uid);
                        app.closing = Some(closing);
                        return;
                    }
                    Err(e) => {
                        app.status(e);
                        return;
                    }
                },
            },
        };
    }
}

/// One frame of the app, so it has its dialog host.
#[cfg(test)]
pub(crate) fn ready_for_test(app: &mut VectorcraftApp) -> egui::Context {
    let ctx = crate::testing::ui_context();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
    ctx
}

/// Close of document `uid` answered with Save, and the save already started on its own (as the OK
/// of the import-loss question starts it): the operation waits for that save.
#[cfg(test)]
pub(crate) fn saving_for_test(app: &mut VectorcraftApp, uid: u64) {
    let mut guard = CloseGuard::new(Then::Close.scope(), vec![uid]);
    let _ = guard.answer(CloseAnswer::Save);
    app.closing = Some(Closing { guard, front: None, then: Then::Close, saving: Some(uid) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::svg_source::stage_draft_for_test;
    use crate::tests_picks::{Picker, poll, scripted};
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        VectorcraftApp::new(Session::new(), crate::Services::default())
    }

    /// The window's first frame, then a file service whose picks the test answers and a writer that
    /// records the paths written.
    fn ready_with_picks(app: &mut VectorcraftApp) -> (egui::Context, Picker) {
        let ctx = ready_for_test(app);
        let picker = scripted(app);
        (ctx, picker)
    }

    /// Save As picks `out.vectorcraft`, and what it asked runs.
    fn save_as_out(app: &mut VectorcraftApp, ctx: &egui::Context, picker: &Picker) {
        picker.answer_saved("out.vectorcraft", None);
        poll(app, ctx);
        pump(app, ctx);
    }

    fn new_doc(app: &mut VectorcraftApp, dirty: bool) {
        app.run("file.new", json!({ "width": 100, "height": 100 })).unwrap();
        if dirty {
            app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 10, "height": 10 })).unwrap();
        }
    }

    fn docs(app: &VectorcraftApp) -> usize {
        app.session.documents().len()
    }

    /// The index of the document the open question asks about.
    fn pending(app: &VectorcraftApp) -> Option<usize> {
        let uid = *app.closing.as_ref()?.guard.current()?;
        position(app, uid)
    }

    fn question_open(app: &VectorcraftApp) -> bool {
        app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<HostedUnsavedChangesDialog>()))
    }

    /// Answers the open question on the host as its button would, then runs the pump.
    fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, answer: CloseAnswer) {
        app.dialogs().unwrap().with(|h| {
            h.get_mut::<HostedUnsavedChangesDialog>().unwrap().set_answer(answer);
            assert!(h.confirm::<HostedUnsavedChangesDialog>(ctx), "a question is open");
        });
        pump(app, ctx);
    }

    /// Three documents, A clean, B modified and C clean, with A in front: their uids.
    fn front_and_modified_background_tab(app: &mut VectorcraftApp) -> [u64; 3] {
        new_doc(app, false);
        new_doc(app, true);
        new_doc(app, false);
        app.session.set_active(0);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        [uids[0], uids[1], uids[2]]
    }

    fn front_uid(app: &VectorcraftApp) -> Option<u64> {
        app.session.active().map(|d| d.uid)
    }

    /// Closing a changed document that `library.editGraphic` opened asks, and Save puts the art back
    /// into the library without asking for a file.
    #[test]
    fn save_in_the_close_question_puts_a_library_graphic_back() {
        let mut app = app();
        new_doc(&mut app, true);
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("library.add", json!({"kind": "graphic", "name": "Logo"})).unwrap();
        let width = |app: &VectorcraftApp| app.session.libraries.get("Brand").unwrap().graphics[0].width;
        let before = width(&app);
        app.run("library.editGraphic", json!({"item": "Logo"})).unwrap();
        app.run("shape.rectangle", json!({ "x": 60, "y": 0, "width": 10, "height": 10 })).unwrap();
        let (ctx, picker) = ready_with_picks(&mut app);
        assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending": KIND}));
        answer(&mut app, &ctx, CloseAnswer::Save);
        assert!(picker.requests().is_empty(), "no save panel");
        assert_eq!(docs(&app), 1, "the saved document is closed");
        assert!(width(&app) > before, "the library has the edited art");
    }

    #[test]
    fn svg_source_close_guards_clean_documents_with_current_and_parked_drafts() {
        for command in ["file.close", "file.closeAll", "app.quit", "window close"] {
            let mut app = app();
            new_doc(&mut app, false);
            let ctx = ready_for_test(&mut app);
            let uid = front_uid(&app).unwrap();
            stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            new_doc(&mut app, false);
            let other = front_uid(&app).unwrap();
            if command != "file.close" {
                // The second draft parks the first. Close All and Quit must queue both.
                stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            }
            assert!(app.session.documents().iter().all(|d| !d.is_dirty()));
            if command == "window close" {
                assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold));
            } else {
                let params = if command == "file.close" { json!({"index":0}) } else { json!({}) };
                assert_eq!(app.run(command, params).unwrap(), json!({"pending":KIND}), "{command}");
            }
            assert_eq!(front_uid(&app), Some(uid), "{command}");
            answer(&mut app, &ctx, CloseAnswer::Cancel);
            assert_eq!(docs(&app), 2);
            assert!(app.ui.svg_source_editor.dirty_for(uid));
            if command != "file.close" {
                close_all(&mut app, if command == "file.closeAll" { "closeAll" } else { "quit" }).unwrap();
                answer(&mut app, &ctx, CloseAnswer::DontSave);
                assert_eq!(front_uid(&app), Some(other));
                assert!(question_open(&app), "{command} must ask about the second draft");
                answer(&mut app, &ctx, CloseAnswer::DontSave);
                assert_eq!(docs(&app), 0);
            }
        }
    }

    #[test]
    fn svg_source_close_releases_only_the_closed_documents_draft() {
        let mut app = app();
        new_doc(&mut app, false);
        let ctx = ready_for_test(&mut app);
        let first = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<first"));
        new_doc(&mut app, false);
        let second = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<second"));
        new_doc(&mut app, false);
        let third = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<third"));
        assert!(close_now(&mut app, 3, None).is_err());
        assert!(app.ui.svg_source_editor.dirty_for(first));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        assert!(app.ui.svg_source_editor.dirty_for(third));

        app.run("file.close", json!({"index":0})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!(front_uid(&app), Some(third));
        assert!(!app.ui.svg_source_editor.dirty_for(first));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        app.run("file.close", json!({})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert!(!app.ui.svg_source_editor.dirty_for(third));
        assert_eq!(front_uid(&app), Some(second));
        let saved = app.run("document.save", json!({"pdfCompatible":false})).unwrap();
        assert!(crate::io::notes_of(&saved).iter().any(|note| note.contains("SVG Source draft")));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        app.run("file.close", json!({})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!(docs(&app), 0);
        assert!(!app.ui.svg_source_editor.dirty_for(second));
    }

    #[test]
    fn svg_source_close_after_synchronous_and_deferred_saves_keeps_omitted_drafts() {
        for named in [true, false] {
            let mut app = app();
            new_doc(&mut app, true);
            let (ctx, picker) = ready_with_picks(&mut app);
            app.session.prefs.background_save = false;
            if named {
                app.run("file.saveAs", json!({"path":"named.vectorcraft"})).unwrap();
                app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
            }
            stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            let uid = front_uid(&app).unwrap();
            assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending":KIND}));
            answer(&mut app, &ctx, CloseAnswer::Save);
            if !named {
                save_as_out(&mut app, &ctx, &picker);
            }
            assert_eq!(docs(&app), 1, "the omitted draft must keep the tab open after Save");
            assert!(!app.session.active().unwrap().is_dirty());
            assert!(app.ui.svg_source_editor.dirty_for(uid));
            assert!(app.closing.is_none());
            assert!(app.ui.status.contains("SVG Source draft"), "{}", app.ui.status);
            assert!(picker.written().iter().any(|path| path == if named { "named.vectorcraft" } else { "out.vectorcraft" }));
        }
    }

    #[test]
    fn svg_source_close_saves_a_valid_pending_draft() {
        let mut app = app();
        new_doc(&mut app, false);
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let (ctx, picker) = ready_with_picks(&mut app);
        app.run("file.saveAs", json!({"path":"named.vectorcraft"})).unwrap();
        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));

        assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending":KIND}));
        answer(&mut app, &ctx, CloseAnswer::Save);
        assert_eq!(docs(&app), 0);
        assert_eq!(picker.written().iter().filter(|p| p.as_str() == "named.vectorcraft").count(), 2);
    }

    #[test]
    fn clean_documents_close_at_once_keeping_views_aligned() {
        let mut app = app();
        for _ in 0..3 {
            new_doc(&mut app, false);
        }
        let _ctx = ready_for_test(&mut app);
        assert!(!any_dirty(&app));
        app.views[0].zoom = 2.0;
        app.views[2].zoom = 3.0;
        close(&mut app, 1).unwrap();
        assert_eq!(docs(&app), 2);
        assert_eq!(app.views.iter().map(|v| v.zoom).collect::<Vec<_>>(), vec![2.0, 3.0]);
        assert_eq!(app.run("file.close", json!({})).unwrap(), Value::Null);
        assert_eq!(docs(&app), 1);
        assert!(!question_open(&app));
    }

    #[test]
    fn closing_a_modified_document_asks_and_cancel_keeps_it() {
        let mut app = app();
        new_doc(&mut app, true);
        new_doc(&mut app, false);
        let (ctx, picker) = ready_with_picks(&mut app);
        assert!(any_dirty(&app));
        assert_eq!(app.run("file.close", json!({ "index": 0 })).unwrap(), json!({ "pending": KIND }));
        assert_eq!((docs(&app), pending(&app), app.session.active_index()), (2, Some(0), Some(0)));
        assert!(question_open(&app));
        answer(&mut app, &ctx, CloseAnswer::Cancel);
        assert_eq!(docs(&app), 2);
        assert!(app.closing.is_none() && !question_open(&app));
        // Save writes the file (Save As for an untitled document), then closes it.
        app.run("file.close", json!({ "index": 0 })).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(picker.written(), vec!["out.vectorcraft".to_string()]);
        assert_eq!((docs(&app), app.views.len()), (1, 1));
    }

    const CONTROL_DONT_SAVE: &str = r#"`ui.dialog.set {field: "choice", value: "dontSave"}` then confirm"#;
    const CONTROL_APPLY_TO_ALL: &str = r#"`ui.dialog.set {field: "applyToAll", value: true}` before confirm"#;
    const CONTROL_ONE_REQUEST: &str = r#"`ui.dialog.set {fields: [{field: "choice", value: "dontSave"}], action: "confirm"}`"#;
    const MCP_DONT_SAVE: &str = r#"`{set: [{field: "choice", value: "dontSave"}]}` followed by a second call with `{action: "confirm"}`"#;
    const MCP_APPLY_TO_ALL: &str = r#"adding `{field: "applyToAll", value: true}` to `set`"#;

    /// Each documented Don't Save sequence closes the requested documents without writing a file,
    /// including Apply to All for multiple modified documents. The documented requests are read
    /// from the lines describing the `{"pending": "saveChanges"}` reply.
    #[test]
    fn the_documented_dont_save_answer_closes_without_saving() {
        for (name, text, snippets) in [
            (
                "docs/control-protocol.md",
                include_str!("../../../docs/control-protocol.md"),
                &[CONTROL_DONT_SAVE, CONTROL_APPLY_TO_ALL, CONTROL_ONE_REQUEST][..],
            ),
            ("docs/mcp.md", include_str!("../../../docs/mcp.md"), &[MCP_DONT_SAVE, MCP_APPLY_TO_ALL][..]),
        ] {
            // Check the requests on every line describing the pending Save Changes reply.
            let lines: Vec<_> = text.lines().filter(|line| line.contains(r#"{"pending": "saveChanges"}"#)).collect();
            assert!(!lines.is_empty(), "{name}: missing a line describing the pending Save Changes reply");
            for line in lines {
                for snippet in snippets {
                    assert!(line.contains(snippet), "{name}: missing {snippet}; the test's requests must be updated with the docs");
                }
                assert!(!line.contains("\"discard\""), "{name}: saveChanges must use choice instead of discard: {line}");
            }
        }

        let control = |app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value| {
            let (req, _) = craft::automation::ControlRequest::new(method, params);
            let craft::automation::Reply::Done(r) = crate::control::handle(app, ctx, &req) else { panic!("{method} answers at once") };
            r
        };
        for (name, apply_to_all, requests) in [
            (
                "control protocol Don't Save",
                false,
                vec![("ui.dialog.set", json!({ "field": "choice", "value": "dontSave" })), ("ui.dialog.confirm", json!({}))],
            ),
            (
                "control protocol applyToAll",
                true,
                vec![
                    ("ui.dialog.set", json!({ "field": "choice", "value": "dontSave" })),
                    ("ui.dialog.set", json!({ "field": "applyToAll", "value": true })),
                    ("ui.dialog.confirm", json!({})),
                ],
            ),
            (
                "control protocol one request",
                false,
                vec![("ui.dialog.set", json!({ "fields": [{ "field": "choice", "value": "dontSave" }], "action": "confirm" }))],
            ),
            (
                "control protocol one request applyToAll",
                true,
                vec![(
                    "ui.dialog.set",
                    json!({ "fields": [{ "field": "choice", "value": "dontSave" }, { "field": "applyToAll", "value": true }], "action": "confirm" }),
                )],
            ),
            (
                "MCP Don't Save",
                false,
                vec![("ui.dialog.set", json!({ "fields": [{ "field": "choice", "value": "dontSave" }] })), ("ui.dialog.confirm", json!({}))],
            ),
            (
                "MCP applyToAll",
                true,
                vec![
                    ("ui.dialog.set", json!({ "fields": [{ "field": "choice", "value": "dontSave" }, { "field": "applyToAll", "value": true }] })),
                    ("ui.dialog.confirm", json!({})),
                ],
            ),
        ] {
            let mut app = app();
            new_doc(&mut app, true);
            new_doc(&mut app, apply_to_all);
            let (ctx, picker) = ready_with_picks(&mut app);
            let (method, params) = if apply_to_all { ("file.closeAll", json!({})) } else { ("file.close", json!({ "index": 0 })) };
            assert_eq!(app.run(method, params).unwrap(), json!({ "pending": KIND }), "{name}: closing asks first");
            for (method, params) in requests {
                let r = control(&mut app, &ctx, method, params.clone());
                assert!(r.get("error").is_none_or(Value::is_null), "{name}: {method} {params} is refused: {r}");
            }
            pump(&mut app, &ctx);
            assert_eq!(docs(&app), if apply_to_all { 0 } else { 1 }, "{name}: the requested documents close");
            assert!(picker.written().is_empty(), "{name}: no file is written");
            assert!(app.closing.is_none() && !question_open(&app), "{name}: no question remains open");
        }
    }

    #[test]
    fn closing_a_modified_background_tab_keeps_the_front_document_after_dont_save() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let (ctx, picker) = ready_with_picks(&mut app);
        assert_eq!(app.run("file.close", json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }));
        // The question shows the document it asks about.
        assert_eq!((pending(&app), app.session.active_index()), (Some(1), Some(1)));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        assert_eq!((uids, front_uid(&app), app.views.len()), (vec![a, c], Some(a), 2));
        assert!(picker.written().is_empty());
    }

    #[test]
    fn closing_a_modified_background_tab_keeps_the_front_document_after_save() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let (ctx, picker) = ready_with_picks(&mut app);
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(picker.written(), vec!["out.vectorcraft".to_string()]);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        assert_eq!((uids, front_uid(&app)), (vec![a, c], Some(a)));
    }

    /// Showing the question about a background tab switches to it, which ends Draw Inside. Once the
    /// tab closes, after Don't Save or Save, the document in front before comes back with Draw
    /// Inside drawing into the same object, and new art goes inside it. Draw Inside stays off when
    /// the object was deleted meanwhile.
    #[test]
    fn closing_a_modified_background_tab_keeps_draw_inside_in_the_front_document() {
        use vectorcraft_doc::{NodeId, NodeKind};
        use vectorcraft_engine::DrawMode;
        for (name, answer_with, delete) in
            [("don't save", CloseAnswer::DontSave, false), ("save", CloseAnswer::Save, false), ("object deleted", CloseAnswer::DontSave, true)]
        {
            let mut app = app();
            let [a, _, c] = front_and_modified_background_tab(&mut app);
            let (ctx, picker) = ready_with_picks(&mut app);
            let target =
                app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            app.session.execute("select.set", &json!({"ids": [target]})).unwrap();
            app.session.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
            if delete {
                // The object goes from the document while Draw Inside still names it.
                app.session.execute("edit.clear", &json!({})).unwrap();
                assert_eq!(app.session.draw_inside, Some(NodeId(target)));
            }
            close(&mut app, 1).unwrap();
            assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Normal, None), "{name}: the question's tab draws normally");
            answer(&mut app, &ctx, answer_with);
            if answer_with == CloseAnswer::Save {
                save_as_out(&mut app, &ctx, &picker);
            }
            let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
            assert_eq!((uids, front_uid(&app)), (vec![a, c], Some(a)), "{name}");
            if delete {
                assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Normal, None), "{name}");
                continue;
            }
            assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Inside, Some(NodeId(target))), "{name}");
            let e = app.session.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let d = &app.session.doc().unwrap().doc;
            let parent = d.parent_of(NodeId(e)).unwrap();
            assert_eq!(d.parent_of(NodeId(target)), Some(parent), "{name}: the new art and target share a parent");
            assert!(matches!(d.node(parent).unwrap().kind, NodeKind::Group { clip: true, .. }), "{name}: the parent is a clip group");
        }
    }

    #[test]
    fn cancel_keeps_the_asked_background_tab_in_front() {
        let mut app = app();
        let [_, b, _] = front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Cancel);
        assert_eq!((docs(&app), front_uid(&app)), (3, Some(b)));
        // A later close of the tab in front brings its neighbor to the front.
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.session.active_index()), (2, Some(1)));
    }

    /// The document in front before the question is remembered by its uid: when it closed while
    /// the question was open, the closed document's neighbor comes to the front as before.
    #[test]
    fn a_front_document_closed_meanwhile_is_not_brought_back() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        close(&mut app, 1).unwrap();
        assert_eq!(app.closing.as_ref().and_then(|c| c.front), Some(a));
        close(&mut app, 0).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), front_uid(&app)), (1, Some(c)));
    }

    #[test]
    fn close_all_does_not_remember_a_front_document() {
        let mut app = app();
        front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        app.run("file.closeAll", json!({})).unwrap();
        assert!(question_open(&app) && app.closing.as_ref().is_some_and(|c| c.front.is_none()));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.views.len()), (0, 0));
        assert!(app.closing.is_none());
    }

    #[test]
    fn a_cancelled_save_as_keeps_the_document_open() {
        let mut app = app();
        new_doc(&mut app, true);
        let (ctx, picker) = ready_with_picks(&mut app);
        close(&mut app, 0).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        picker.cancel();
        poll(&mut app, &ctx);
        pump(&mut app, &ctx);
        assert_eq!(docs(&app), 1);
        assert!(app.closing.is_none() && !question_open(&app));
        assert!(!app.ui.status.is_empty(), "the failure is reported");
    }

    #[test]
    fn close_all_and_quit_ask_once_per_modified_document() {
        let mut app = app();
        new_doc(&mut app, false);
        new_doc(&mut app, true);
        new_doc(&mut app, true);
        let (ctx, picker) = ready_with_picks(&mut app);
        // Close All: asks about each modified document in turn, then closes the rest.
        app.run("file.closeAll", json!({})).unwrap();
        assert_eq!(pending(&app), Some(1));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), pending(&app)), (2, Some(1)));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.views.len(), question_open(&app)), (0, 0, false));
        assert!(picker.written().is_empty());
        // Quit: nothing modified quits at once; otherwise only after every answer.
        new_doc(&mut app, true);
        app.run("app.quit", json!({})).unwrap();
        assert_ne!(app.ui.status, "quit");
        assert_eq!(pending(&app), Some(0));
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(app.ui.status, "quit");
        app.ui.status.clear();
        app.run("app.quit", json!({})).unwrap();
        assert_eq!(app.ui.status, "quit");
    }

    #[test]
    fn the_control_channels_quit_says_when_it_asks_first() {
        // #830: it answered null at once, before the question.
        let mut app = app();
        new_doc(&mut app, true);
        let (ctx, _picker) = ready_with_picks(&mut app);
        let quit = |app: &mut VectorcraftApp| {
            let (req, _rx) = craft::automation::ControlRequest::new("app.quit", json!({}));
            let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("not done") };
            r
        };
        assert_eq!(quit(&mut app), json!({"ok": true, "result": {"pending": KIND}}));
        assert_eq!((pending(&app), app.ui.status.as_str()), (Some(0), ""));
        app.closing = None;
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        assert_eq!(quit(&mut app), json!({"ok": true, "result": null}));
        assert_eq!(app.ui.status, "quit");
    }

    /// #11305: a Save that replied as written but left the document modified closed it, and closing
    /// removed its recovery copy.
    #[test]
    fn a_save_that_leaves_the_document_modified_keeps_it_open_with_its_recovery_copy() {
        use std::sync::Arc;
        use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
        let store = Arc::new(MemoryStore::default());
        let services = crate::Services {
            recovery_store: Some(store.clone()),
            write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))),
            write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))),
            ..Default::default()
        };
        let mut app = VectorcraftApp::new(Session::new(), services);
        new_doc(&mut app, true);
        app.run("file.recovery.save", json!({})).unwrap();
        let copies = |store: &MemoryStore| store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count();
        assert_eq!(copies(&store), 1);
        let written = json!({ "path": "/docs/a.vectorcraft", "format": "vectorcraft" });
        let e = close_if_saved(&mut app, 0, None, &written).unwrap_err();
        assert_eq!(e, "Untitled-1: not saved, so not closed");
        assert_eq!((docs(&app), copies(&store)), (1, 1));
        // Once the file is written, the same reply closes it.
        app.run("file.save", json!({ "path": "/docs/a.vectorcraft" })).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(close_if_saved(&mut app, 0, None, &written), Ok(true));
        assert_eq!(docs(&app), 0);
    }

    /// Quit answered with Save: a save that fails keeps the document open with its recovery copy,
    /// and the quit stops with the other modified document still open.
    #[test]
    fn quit_stops_when_the_save_answer_leaves_the_document_modified() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
        for background in [false, true] {
            let store = Arc::new(MemoryStore::default());
            let failing = Arc::new(AtomicBool::new(false));
            let fail = failing.clone();
            let write = move |_: &str, _: &[u8]| if fail.load(Ordering::SeqCst) { Err("disk full".to_string()) } else { Ok(()) };
            let services = crate::Services {
                recovery_store: Some(store.clone()),
                write: Some(Box::new(write.clone())),
                write_shared: Some(Arc::new(write)),
                ..Default::default()
            };
            let mut app = VectorcraftApp::new(Session::new(), services);
            app.session.prefs.background_save = background;
            for path in ["/docs/a.vectorcraft", "/docs/b.vectorcraft"] {
                new_doc(&mut app, false);
                app.run("file.save", json!({ "path": path })).unwrap();
                crate::background::wait_all(&mut app);
                app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 10, "height": 10 })).unwrap();
            }
            app.run("file.recovery.save", json!({})).unwrap();
            let copies = |store: &MemoryStore| store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count();
            assert_eq!(copies(&store), 2);
            let ctx = ready_for_test(&mut app);
            failing.store(true, Ordering::SeqCst);
            assert_eq!(app.run("app.quit", json!({})).unwrap(), json!({ "pending": KIND }));
            answer(&mut app, &ctx, CloseAnswer::Save);
            assert_eq!((docs(&app), copies(&store)), (2, 2));
            let dirty: Vec<bool> = app.session.documents().iter().map(|d| d.is_dirty()).collect();
            assert_eq!(dirty, vec![true, true]);
            assert!(app.closing.is_none() && !question_open(&app));
            if background {
                assert!(app.ui.status.ends_with(": not saved, so not closed"), "{}", app.ui.status);
            } else {
                assert_eq!(app.ui.status, "disk full");
            }
        }
    }
}
