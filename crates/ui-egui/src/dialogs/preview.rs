//! The live preview of a dialog that previews its command on the canvas: the dialog's values run as one interaction
//! that Cancel rolls back and OK keeps as one undo step.

use std::sync::{Arc, Weak};

use serde_json::Value;
use vectorcraft_doc::Selection;

use crate::VectorcraftApp;

/// What a dialog's live preview has shown: the command and parameters it last ran inside the interaction, and which
/// interaction that was.
#[derive(Clone, Default)]
pub(crate) struct LivePreview {
    previewed: Option<(String, Value)>,
    /// The last preview ran without an error, so its result is on show.
    shown: bool,
    /// The baseline revision the last preview ran on. An edit to it or a change to the owner's selection snapshot
    /// reruns the preview, including one that failed. Save dates leave the baseline revision alone.
    baseline_revision: u64,
    owner: Option<Owner>,
}

/// The interaction a preview ran in: its document's `uid` and `reverts`, and the selection snapshot the interaction
/// began with, which no other interaction shares. A marked interaction ([`LivePreview::keep_outside_edits`]) is
/// known by its mark instead, since a command from outside the dialog can give it a new selection.
#[derive(Clone)]
struct Owner {
    document: (u64, u64),
    selection: Weak<Selection>,
    marked: bool,
    /// What the interaction previewed after this preview ran: nothing when it failed.
    preview: Option<Box<(String, Value)>>,
}

impl LivePreview {
    /// Whether this preview still owns the active interaction, with its last values on show or with the confirmed art
    /// on show after a failure or an outside command. Another edit that previews in the same interaction owns it from then on.
    pub(crate) fn owns(&self, app: &VectorcraftApp) -> bool {
        let Some(owner) = &self.owner else { return false };
        app.session.active().is_some_and(|state| {
            (state.uid, state.reverts) == owner.document
                && state.interaction.as_ref().is_some_and(|interaction| {
                    interaction.dialog_preview
                        && (owner.selection.as_ptr() == Arc::as_ptr(&interaction.selection) || (owner.marked && interaction.dialog))
                        && (interaction.preview.is_none() || interaction.preview.as_ref() == owner.preview.as_deref())
                })
        })
    }

    /// Forgets a preview whose interaction has ended (an undo, a switch of document), that another edit's preview has
    /// replaced, or whose interaction was never this one's.
    fn forget_if_gone(&mut self, app: &VectorcraftApp) {
        if !self.owns(app) {
            self.previewed = None;
            self.owner = None;
        }
    }

    /// While `on`, runs `cmd` with `params` on the interaction's snapshot whenever they differ from the last preview
    /// or its interaction has ended or changed its baseline revision or selection snapshot; `label` names the undo step.
    /// Returns the command's answer when this call ran a preview, and `None` when nothing ran:
    /// the same values and snapshots again, a preview that could not begin, a gesture that took the preview off,
    /// another edit in progress, or `on` off. Turning `on` off ends this preview's interaction after a successful
    /// or failed preview. Typing in progress is kept as its own step first. If typing began by canceling
    /// a dialog preview ([`vectorcraft_engine::Interaction::over_dialog_preview`]), the dialog waits until typing ends.
    /// A refusal's text is written for the user, without the command's id.
    pub(crate) fn run(&mut self, app: &mut VectorcraftApp, on: bool, label: &str, cmd: &str, params: &Value) -> Option<Result<Value, String>> {
        if !self.due(app, on, cmd, params) {
            return None;
        }
        // A failure to begin (typing that can't be kept) shows, and nothing previews on the interaction still in
        // progress.
        if let Err(e) = app.begin_interaction(label) {
            app.status(e);
            return None;
        }
        if let Some(interaction) = app.session.active_mut().and_then(|state| state.interaction.as_mut()) {
            interaction.dialog_preview = true;
        }
        let answer = match crate::addons::dialogs::with_opening_artboard(app, cmd, |app| app.session.preview(cmd, params)) {
            Ok(v) => Ok(v),
            Err(e) => {
                app.status(e.to_string());
                Err(match e {
                    vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
                    other => other.to_string(),
                })
            }
        };
        self.previewed = Some((cmd.to_string(), params.clone()));
        self.shown = answer.is_ok();
        self.owner = app.session.active().and_then(|state| {
            let interaction = state.interaction.as_ref()?;
            self.baseline_revision = interaction.revision;
            Some(Owner {
                document: (state.uid, state.reverts),
                selection: Arc::downgrade(&interaction.selection),
                marked: interaction.dialog,
                preview: interaction.preview.clone().map(Box::new),
            })
        });
        Some(answer)
    }

    /// Whether [`LivePreview::run`] with the same arguments would run the command now, after the steps it takes before
    /// that: turning `on` off ends this preview's interaction, and typing in progress is kept as its own step.
    pub(crate) fn due(&mut self, app: &mut VectorcraftApp, on: bool, cmd: &str, params: &Value) -> bool {
        self.forget_if_gone(app);
        if !on {
            if self.previewed.take().is_some() {
                let _ = app.session.cancel_interaction();
            }
            self.owner = None;
            return false;
        }
        if app.session.dialog_preview_suspended() {
            return false;
        }
        // A command from outside the dialog took a shown preview off its interaction: it runs again.
        let taken_off = app.session.active().and_then(|state| state.interaction.as_ref()).is_some_and(|it| {
            (self.shown && it.preview.is_none())
                || self.baseline_revision != it.revision
                || self.owner.as_ref().is_some_and(|owner| owner.selection.as_ptr() != Arc::as_ptr(&it.selection))
        });
        if self.ran_last(cmd, params) && !taken_off {
            return false;
        }
        // Another dialog's, a panel's or a tool's edit in progress gets no preview of this one. Typing
        // in progress when the dialog opened is kept first.
        if self.owner.is_none() && app.session.in_interaction() {
            if let Err(e) = app.keep_typing() {
                app.status(e);
                return false;
            }
            if app.session.in_interaction() {
                return false;
            }
        }
        true
    }

    /// Did this preview last run `cmd` with `params`?
    fn ran_last(&self, cmd: &str, params: &Value) -> bool {
        self.previewed.as_ref().is_some_and(|(c, p)| c == cmd && p == params)
    }

    /// After [`LivePreview::due`] found nothing to run: whether that is because `cmd` refused `params` the last time it
    /// ran, on the same art.
    pub(crate) fn refused(&self, app: &VectorcraftApp, cmd: &str, params: &Value) -> bool {
        !self.shown && self.ran_last(cmd, params) && !app.session.dialog_preview_suspended()
    }

    /// OK: keeps the previewed `cmd` as one undo step, or, when its preview is not running, keeps typing in progress
    /// and runs `cmd` as a step of its own; the command's warning, or a plug-in run's notice, shows in the status bar
    /// either way. OK is refused during a gesture that suspended the preview or while another edit is in progress.
    /// On an error the dialog stays open.
    pub(crate) fn commit(self, app: &mut VectorcraftApp, cmd: &str, params: Value) -> Result<Value, String> {
        if app.session.dialog_preview_suspended() {
            return Err(tl!("Finish the active edit first.").to_owned());
        }
        if !self.owns(app) {
            if app.session.in_interaction() {
                app.keep_typing()?;
            }
            if app.session.in_interaction() {
                return Err(tl!("Finish the active edit first.").to_owned());
            }
            return crate::addons::dialogs::with_opening_artboard(app, cmd, |app| app.run(cmd, params));
        }
        let result = crate::addons::dialogs::with_opening_artboard(app, cmd, |app| app.session.preview(cmd, &params)).and_then(|answer| {
            app.session.commit_interaction()?;
            Ok(answer)
        });
        let answer = match result {
            Ok(answer) => answer,
            Err(error) => {
                self.cancel(app);
                return Err(error.to_string());
            }
        };
        let warnings = crate::panels::primary_warnings(&answer);
        if !warnings.is_empty() {
            app.status_with_command_warnings(&warnings);
        }
        crate::plugin_runs::show_notice(app, cmd, &answer);
        Ok(Value::Null)
    }

    /// OK for a selection command: rolls its preview back and runs the command without an interaction.
    pub(crate) fn commit_selection(self, app: &mut VectorcraftApp, cmd: &str, params: Value) -> Result<Value, String> {
        self.cancel(app);
        Self::default().commit(app, cmd, params)
    }

    /// Has a command from outside the dialog (a panel's Delete) run as an undo step of its own while this preview
    /// shows, so that the next preview, OK and Cancel keep its edit.
    pub(crate) fn keep_outside_edits(&mut self, app: &mut VectorcraftApp) {
        if self.owns(app)
            && let Some(interaction) = app.session.active_mut().and_then(|state| state.interaction.as_mut())
            && let Some(owner) = &mut self.owner
        {
            interaction.dialog = true;
            owner.marked = true;
        }
    }

    /// Cancel: ends this preview's interaction, rolling back what it shows, after a preview that showed or failed. Any
    /// other edit in progress, including one that previews in this preview's interaction, is left as it is.
    pub(crate) fn cancel(self, app: &mut VectorcraftApp) {
        if self.previewed.is_some() && self.owns(app) {
            let _ = app.session.cancel_interaction();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::{Session, ViewInfo};
    use vectorcraft_tools::{PointerEvent, PointerKind};

    use super::*;

    /// An app with Real-time Drawing off and " world" typed after "Hello", the typing in progress →
    /// the type's id.
    fn typing(app: &mut crate::VectorcraftApp) -> u64 {
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        let b = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(k, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        app.session.tool_text(" world", v).unwrap();
        id
    }

    fn plain(app: &crate::VectorcraftApp, id: u64) -> String {
        match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        }
    }

    #[test]
    fn refused_confirmation_restores_the_art_and_ends_the_preview() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let undo = app.session.doc().unwrap().history.undo.len();

        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));
        assert_ne!(app.session.doc().unwrap().doc, original);
        assert!(preview.commit(&mut app, "paint.setFill", json!({"color": true})).is_err());
        assert!(!app.session.in_interaction(), "the refused edit left no open interaction");
        assert_eq!(app.session.doc().unwrap().doc, original);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);

        let mut next = LivePreview::default();
        assert!(matches!(next.run(&mut app, true, "Next Fill", "paint.setFill", &fill), Some(Ok(_))));
        next.commit(&mut app, "paint.setFill", fill).unwrap();
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), undo + 1);
        assert_eq!(history.undo.last().unwrap().label, "Next Fill");
    }

    /// Once the preview's interaction has ended, another edit that begins in the same document is left alone: a new
    /// preview does not run inside it, Cancel does not roll it back, and OK is refused instead of keeping the dialog's
    /// command in that edit's place.
    #[test]
    fn another_edit_in_progress_is_not_previewed_canceled_or_committed() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": "#00a000"})), Some(Ok(_))));
        app.session.cancel_interaction().unwrap();

        app.session.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
        let other = app.session.doc().unwrap().doc.clone();
        let undo = app.session.doc().unwrap().history.undo.len();
        let other_edit = |app: &crate::VectorcraftApp| app.session.active().and_then(|st| st.interaction.as_ref()).map(|it| it.label.clone());

        preview.clone().cancel(&mut app);
        assert_eq!(other_edit(&app).as_deref(), Some("Other edit"), "Cancel leaves the other edit running");
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": "#a00000"})).is_none());
        assert_eq!(app.session.doc().unwrap().doc, other, "the other edit's preview stays");
        assert!(preview.commit(&mut app, "paint.setFill", json!({"color": "#a00000"})).is_err());
        assert_eq!(other_edit(&app).as_deref(), Some("Other edit"), "a refused OK leaves the other edit running");
        assert_eq!(app.session.doc().unwrap().doc, other);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    }

    /// Another edit that previews in the dialog's own interaction, after the dialog's preview ran or failed, takes the
    /// interaction over: the dialog previews nothing over it, turning Preview off and Cancel leave it, OK is refused,
    /// and the dialog previews again once that edit is kept.
    #[test]
    fn an_edit_that_replaces_the_preview_in_its_interaction_is_left_alone() {
        let (good, other_fill) = (json!({"color": "#00a000"}), json!({"color": "#a00000"}));
        for (first, marked) in [(good.clone(), false), (good.clone(), true), (json!({"color": true}), false), (json!({"color": true}), true)] {
            let case = format!("first preview {first}, outside edits kept: {marked}");
            let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
            let mut preview = LivePreview::default();
            let answer = preview.run(&mut app, true, "Fill Color", "paint.setFill", &first).expect("the preview ran");
            assert_eq!(answer.is_ok(), first == good, "{case}");
            if marked {
                preview.keep_outside_edits(&mut app);
            }

            app.session.preview("paint.setStroke", &json!({"color": "#0000ff", "width": 3})).unwrap();
            let other = app.session.doc().unwrap().doc.clone();
            let undo = app.session.doc().unwrap().history.undo.len();
            let left_alone = |app: &crate::VectorcraftApp, what: &str| {
                assert!(app.session.in_interaction(), "{case}: {what} ended the other edit");
                assert_eq!(app.session.doc().unwrap().doc, other, "{case}: {what} changed the other edit's art");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{case}: {what} recorded a step");
            };

            preview.clone().cancel(&mut app);
            left_alone(&app, "Cancel");
            assert!(preview.clone().commit(&mut app, "paint.setFill", good.clone()).is_err(), "{case}: OK waits for the other edit");
            left_alone(&app, "OK");
            assert!(preview.clone().run(&mut app, false, "Fill Color", "paint.setFill", &first).is_none());
            left_alone(&app, "turning Preview off");
            assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &other_fill).is_none());
            left_alone(&app, "a new value");

            app.session.commit_interaction().unwrap();
            assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &good), Some(Ok(_))), "{case}: the dialog previews again");
            preview.cancel(&mut app);
            assert!(!app.session.in_interaction(), "{case}");
            assert_eq!(app.session.doc().unwrap().doc, other, "{case}: Cancel keeps the other edit's own step");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{case}");
        }
    }

    /// An edit that previews the dialog's own command with other values in its interaction takes it over too: Cancel
    /// leaves that edit's art.
    #[test]
    fn an_edit_of_the_same_command_with_other_values_is_left_alone() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": "#00a000"})), Some(Ok(_))));
        app.session.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        let other = app.session.doc().unwrap().doc.clone();

        preview.cancel(&mut app);
        assert!(app.session.in_interaction(), "Cancel ended the other edit");
        assert_eq!(app.session.doc().unwrap().doc, other, "Cancel rolled the other edit back");
    }

    /// OK without a running preview keeps typing in progress as its own step and then runs the command, instead of
    /// running it on the snapshot from before the typing.
    #[test]
    fn ok_without_a_preview_keeps_the_typing() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        let id = typing(&mut app);
        LivePreview::default().commit(&mut app, "paint.setFill", json!({"color": "#00a000"})).unwrap();
        assert_eq!(plain(&app, id), "Hello world");
        assert!(!app.session.in_interaction());
    }

    /// A dialog's preview while typing is in progress keeps the typing as its own step and starts
    /// from it; the status bar shows the warning of the typing's preview that keeping it applied.
    #[test]
    fn a_dialog_preview_keeps_the_typing_and_shows_its_warning() {
        let fill = json!({"color": "#00a000"});
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        let id = typing(&mut app);
        let steps = app.session.active().unwrap().history.undo.len();
        let answer = LivePreview::default().run(&mut app, true, "Fill Color", "paint.setFill", &fill);
        assert!(matches!(answer, Some(Ok(_))), "{answer:?}");
        assert_eq!(plain(&app, id), "Hello world");
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), steps + 1, "the typing is a step of its own");
        assert_eq!(st.interaction.as_ref().map(|it| it.label.as_str()), Some("Fill Color"));

        // A preview not in the document yet warns that type is skipped (as Bloat does with type selected).
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
        let text = app.run("text.create", json!({"x": 300, "y": 200, "text": "Hi"})).unwrap();
        app.run("select.set", json!({"ids": [rect["id"], text["id"]]})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        app.session.begin_interaction("Typing").unwrap();
        let p = json!({"tool": "bloat", "points": [[290.0, 200.0]], "width": 200.0, "height": 200.0});
        app.session.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("object.liquify".into(), p));
        app.ui.status.clear();
        let answer = LivePreview::default().run(&mut app, true, "Fill Color", "paint.setFill", &fill);
        assert!(matches!(answer, Some(Ok(_))), "{answer:?}");
        assert!(app.ui.status.contains("type"), "{:?}", app.ui.status);
    }

    /// Undo while a dialog previews takes back the step before the dialog, not the preview: the preview is canceled,
    /// never recorded, so Redo brings back that step and not the dialog's values; the dialog then previews again from
    /// the result. The same holds when the dialog keeps outside edits as their own steps.
    #[test]
    fn undo_and_redo_during_a_preview_leave_its_values_unrecorded() {
        let green = json!({"color": "#00a000"});
        for marked in [false, true] {
            let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
            let one = app.session.doc().unwrap().doc.clone();
            app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
            let two = app.session.doc().unwrap().doc.clone();
            let mut preview = LivePreview::default();
            assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))));
            if marked {
                preview.keep_outside_edits(&mut app);
            }

            app.session.execute("edit.undo", &json!({})).unwrap();
            assert!(!app.session.in_interaction(), "marked {marked}: Undo canceled the preview");
            let st = app.session.doc().unwrap();
            assert_eq!(st.doc, one, "marked {marked}: Undo took back the second rectangle");
            assert_ne!(st.history.redo.last().map(|h| h.label.as_str()), Some("Fill Color"), "marked {marked}");

            app.session.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(app.session.doc().unwrap().doc, two, "marked {marked}: Redo brought back the rectangle without the fill");

            assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))), "marked {marked}");
            assert_ne!(app.session.doc().unwrap().doc, two, "marked {marked}: the dialog previews again");
            preview.cancel(&mut app);
            assert_eq!(app.session.doc().unwrap().doc, two, "marked {marked}");
        }
    }

    /// An engine save writes the confirmed document and leaves tentative edits on show on the dialog's next pass.
    /// Cancel restores the saved document and keeps its dates.
    #[test]
    fn a_save_during_a_preview_writes_the_confirmed_document() {
        let folder = vectorcraft_testkit::TempDir::new("dialog-preview-save");
        let path = folder.join("drawing.svg");
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"color": "#123456"})).unwrap();
        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));
        app.session.execute("object.move", &json!({"ids": [rect], "dx": 37, "dy": 0})).unwrap();
        let node = |app: &crate::VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(rect)).cloned();
        let shown = node(&app);

        app.session.execute("file.saveAs", &json!({"path": path.to_string_lossy(), "modified": 1_700_000_000})).unwrap();
        let written = std::fs::read_to_string(&path).unwrap().to_ascii_lowercase();
        assert!(written.contains("123456"), "the confirmed fill is written");
        assert!(!written.contains("00a000"), "the previewed fill is not written");
        assert!(app.session.in_interaction(), "the preview goes on");
        assert_eq!(node(&app), shown, "the preview stays on show");
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill).is_none(), "save dates do not rerun the preview");
        assert_eq!(node(&app), shown, "the next pass keeps the tentative move");
        assert!(app.session.doc().unwrap().is_dirty(), "the preview is not saved");

        assert_eq!(app.session.doc().unwrap().doc.metadata.modified, Some(1_700_000_000), "the preview on show has the written date");

        preview.cancel(&mut app);
        let st = app.session.doc().unwrap();
        assert!(!st.is_dirty(), "without the preview, the document is the one saved");
        assert_eq!(st.doc.metadata.modified, Some(1_700_000_000), "the document keeps the written date");
    }

    /// File › Save As through the app during a dialog's preview takes the preview off first, so the file holds the
    /// confirmed values; the dialog previews again on its next frame.
    #[test]
    fn the_apps_save_during_a_preview_writes_the_confirmed_document() {
        let folder = vectorcraft_testkit::TempDir::new("dialog-preview-app-save");
        let path = folder.join("drawing.svg");
        let services =
            crate::Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        app.run("paint.setFill", json!({"color": "#123456"})).unwrap();
        let green = json!({"color": "#00a000"});
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))));

        app.run("file.saveAs", json!({"path": path.to_string_lossy(), "options": {}})).unwrap();
        crate::background::wait_all(&mut app);
        let written = std::fs::read_to_string(&path).unwrap().to_ascii_lowercase();
        assert!(written.contains("123456"), "the confirmed fill is written");
        assert!(!written.contains("00a000"), "the previewed fill is not written");
        assert!(!app.session.doc().unwrap().is_dirty(), "the document is the one saved");
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))), "the dialog previews again");
        assert!(app.session.doc().unwrap().is_dirty(), "the preview is not saved");
    }

    /// A save that names an artboard added only by the preview is refused and leaves the preview and its edits on show.
    #[test]
    fn a_save_refused_against_the_confirmed_artboards_keeps_the_preview() {
        let folder = vectorcraft_testkit::TempDir::new("dialog-preview-refused-save");
        let path = folder.join("drawing.svg");
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let confirmed = app.session.doc().unwrap().doc.clone();
        let mut preview = LivePreview::default();
        let artboard = json!({"x": 500, "y": 0, "width": 100, "height": 100});
        assert!(matches!(preview.run(&mut app, true, "New Artboard", "artboard.new", &artboard), Some(Ok(_))));
        app.session.execute("object.move", &json!({"dx": 25})).unwrap();
        let shown = app.session.doc().unwrap().doc.clone();
        assert_eq!(shown.artboards.len(), 2);

        let error = app.run("file.saveAs", json!({"path": path, "options": {"artboard": 1}})).unwrap_err();
        assert!(error.contains("no artboard 1"), "{error}");
        assert!(!path.exists());
        assert!(preview.owns(&app));
        assert_eq!(app.session.doc().unwrap().doc, shown);
        preview.cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, confirmed);
    }

    /// File Save As keeps the copy made on a dialog preview in the journal so a later Paste replays with that art.
    #[test]
    fn a_copy_from_a_dialog_preview_replays_after_file_save_as() {
        let folder = vectorcraft_testkit::TempDir::new("dialog-preview-copy-save");
        let path = folder.join("drawing.svg");
        let services =
            crate::Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        app.run("paint.setFill", json!({"color": "#123456"})).unwrap();
        app.session.execute("edit.copy", &json!({})).unwrap();
        let previous = app.session.execute("clipboard.exportSvg", &json!({})).unwrap();
        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));
        app.session.execute("edit.copy", &json!({})).unwrap();
        let copied = app.session.execute("clipboard.exportSvg", &json!({})).unwrap();
        assert_ne!(copied, previous, "the copy holds the previewed fill");

        app.run("file.saveAs", json!({"path": path.to_string_lossy(), "options": {}, "modified": 1_700_000_000})).unwrap();
        crate::background::wait_all(&mut app);
        std::fs::remove_file(&path).unwrap();
        app.session.execute("edit.pasteInPlace", &json!({})).unwrap();

        let mut replayed = Session::new();
        for (id, p) in app.session.journal.iter() {
            replayed.replay(id, p).unwrap();
        }
        assert_eq!(replayed.execute("clipboard.exportSvg", &json!({})).unwrap(), copied);
        assert_eq!(replayed.doc().unwrap().doc, app.session.doc().unwrap().doc);
    }

    /// Canceling a preview restarted during a background save keeps the dates that were written and leaves the document saved.
    #[test]
    fn canceling_a_restarted_preview_keeps_the_background_saves_dates() {
        check_background_save_dates(false);
    }

    /// Canceling a preview begun after a confirmed edit during a background write keeps the written dates and the unsaved edit.
    #[test]
    fn canceling_a_later_preview_keeps_the_background_saves_dates_and_unsaved_edit() {
        check_background_save_dates(true);
    }

    fn check_background_save_dates(edit_during_write: bool) {
        use std::sync::{Mutex, mpsc};

        let folder = vectorcraft_testkit::TempDir::new("dialog-preview-background-save");
        let path = folder.join("drawing.vectorcraft");
        let (release, held) = mpsc::channel();
        let (started, writing) = mpsc::channel();
        let held = Mutex::new(held);
        let services = crate::Services {
            write: Some(Box::new(|_: &str, _: &[u8]| Err("the UI thread must not write here".into()))),
            write_shared: Some(Arc::new(move |p: &str, b: &[u8]| {
                started.send(()).map_err(|e| e.to_string())?;
                held.lock().unwrap().recv().map_err(|e| e.to_string())?;
                std::fs::write(p, b).map_err(|e| e.to_string())
            })),
            ..Default::default()
        };
        let mut app = crate::VectorcraftApp::new(Session::new(), services);
        crate::tests::background::threaded(&mut app);
        app.session.prefs.background_save = true;
        app.run("file.new", json!({"width": 400, "height": 400, "created": null})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let add_bookmark =
            |session: &mut Session, name: &str| session.execute("history.addBookmark", &json!({"name": name})).unwrap()["id"].as_u64().unwrap();
        let mut bookmarks = vec![add_bookmark(&mut app.session, "Drawn")];
        // The History panel's rows for the bookmarks, read without running a command during the preview.
        let bookmarked = |session: &Session, bookmarks: &[u64]| {
            let st = session.doc().unwrap();
            bookmarks.iter().all(|&id| st.history.bookmark(id).is_some_and(|b| st.history.bookmark_row(st.history_document(), b).is_some()))
        };
        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));

        let date = 1_700_000_000;
        let save = json!({"path": path.to_string_lossy(), "modified": date, "options": {"pdfCompatible": false, "preview": false}});
        assert_eq!(app.run("file.saveAs", save).unwrap()["background"], true);
        writing.recv().unwrap();
        if edit_during_write {
            app.run("object.move", json!({"dx": 25})).unwrap();
            // The restarted preview's baseline is this newer state, which the save then stamps.
            bookmarks.push(add_bookmark(&mut app.session, "Moved"));
        }
        let target = app.session.doc().unwrap().selection.objects[0];
        let confirmed = app.session.doc().unwrap().doc.node(target).cloned();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));
        release.send(()).unwrap();
        crate::background::wait_all(&mut app);

        let mut saved = Session::new();
        saved.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
        let dates = |session: &Session| {
            let metadata = &session.doc().unwrap().doc.metadata;
            (metadata.created, metadata.modified)
        };
        assert_eq!(dates(&saved), (Some(date), Some(date)));
        assert_eq!(dates(&app.session), dates(&saved));
        assert!(app.session.doc().unwrap().is_dirty(), "the live fill is still a preview");
        assert!(bookmarked(&app.session, &bookmarks), "the bookmarks stay on the stamped states during the preview");
        preview.cancel(&mut app);
        assert!(bookmarked(&app.session, &bookmarks));
        assert_eq!(dates(&app.session), dates(&saved));
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.node(target).cloned(), confirmed);
        assert_eq!(st.is_dirty(), edit_during_write);
    }

    /// Swatch Options' preview is a dialog live preview too: File › Save As writes the confirmed swatch color, and
    /// Undo and Redo during the preview move the history without recording the draft color.
    #[test]
    fn swatch_options_preview_is_excluded_from_file_menu_saves_and_history() {
        let folder = vectorcraft_testkit::TempDir::new("swatch-preview-save");
        let path = folder.join("drawing.vectorcraft");
        let services =
            crate::Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::VectorcraftApp::new(Session::new(), services);
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("swatch.new", json!({"name": "Source", "color": "#123456"})).unwrap();
        let rectangle = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let id = vectorcraft_doc::NodeId(rectangle["id"].as_u64().unwrap());
        let color = |session: &Session| session.doc().unwrap().doc.swatch("Source").unwrap().paint.color();
        let confirmed = color(&app.session);
        let draft = vectorcraft_color::Color::rgb8(0x33, 0x66, 0x99);
        crate::dialogs::swatch_options::open(&mut app, "Source").unwrap();
        let dialog = craft::ui::dialog::dialog_id(crate::dialogs::swatch_options::KIND);
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "color", json!(draft))).unwrap();
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "preview", json!(true))).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(color(&app.session), Some(draft));

        app.run("file.saveAs", json!({"path": path.to_string_lossy(), "options": {}})).unwrap();
        crate::background::wait_all(&mut app);
        let mut saved = Session::new();
        saved.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
        assert_eq!(color(&saved), confirmed);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(color(&app.session), Some(draft));

        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(color(&app.session), confirmed);
        assert!(app.session.doc().unwrap().doc.node(id).is_none());
        app.session.execute("edit.redo", &json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.node(id).is_some());
        assert_eq!(color(&app.session), confirmed);
    }

    /// A Knife press takes the dialog's preview off, and the dialog does not preview again until the release has
    /// made the cut as a step of its own.
    #[test]
    fn a_dialog_preview_waits_until_a_knife_gesture_finishes() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let undo = app.session.doc().unwrap().history.undo.len();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        app.session.select_tool("knife", v).unwrap();
        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));

        app.session.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 50.0), v).unwrap();
        assert!(!app.session.in_interaction());
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill).is_none());
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 150.0), v).unwrap();
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill).is_none());
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 250.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 250.0), v).unwrap();
        app.session.finish_tool_edit().unwrap();

        let cut = app.session.doc().unwrap().doc.clone();
        assert_ne!(cut, original);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
        app.run("select.all", json!({})).unwrap();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));
        assert_ne!(app.session.doc().unwrap().doc, cut);
        preview.cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, cut);
    }

    /// Confirming a suspended preview leaves the document alone until the Knife finishes its cut.
    #[test]
    fn dialog_confirmation_waits_until_a_knife_gesture_finishes() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        app.session.select_tool("knife", v).unwrap();
        let mut preview = LivePreview::default();
        let fill = json!({"color": "#00a000"});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Ok(_))));

        app.session.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 50.0), v).unwrap();
        assert!(!app.session.in_interaction());
        assert!(preview.clone().commit(&mut app, "paint.setFill", fill.clone()).is_err());
        assert_eq!(app.session.doc().unwrap().doc, original);

        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 150.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 250.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 250.0), v).unwrap();
        app.session.finish_tool_edit().unwrap();
        let cut = app.session.doc().unwrap().doc.clone();
        assert_ne!(cut, original);
        app.run("select.all", json!({})).unwrap();
        preview.commit(&mut app, "paint.setFill", fill).unwrap();
        assert_ne!(app.session.doc().unwrap().doc, cut);
    }

    /// A Knife release gets its own undo step when a failed dialog preview was open at the press.
    #[test]
    fn undo_after_a_knife_cut_over_a_failed_preview_keeps_the_confirmed_art() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        app.session.select_tool("knife", v).unwrap();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": true})), Some(Err(_))));

        app.session.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 50.0), v).unwrap();
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": "#00a000"})).is_none());
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 150.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 250.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 250.0), v).unwrap();
        app.session.finish_tool_edit().unwrap();
        assert_ne!(app.session.doc().unwrap().doc, original);

        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, original);
    }

    /// A press on another object while a dialog previews drags that object: the preview is canceled and the press's
    /// selection stays, so the drag neither moves the dialog's object nor keeps the dialog's values.
    #[test]
    fn a_drag_begun_during_a_preview_moves_the_pressed_object() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let b = app.run("shape.rectangle", json!({"x": 250, "y": 250, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
        let a = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": "#00a000"})), Some(Ok(_))));

        let v = ViewInfo::default();
        app.session.select_tool("selection", v).unwrap();
        for (k, x) in [(PointerKind::Down, 280.0), (PointerKind::Drag, 300.0), (PointerKind::Up, 300.0)] {
            app.session.pointer(&PointerEvent::new(k, x, 280.0), v).unwrap();
        }
        let node = |app: &crate::VectorcraftApp, id: u64| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).cloned();
        assert_eq!(node(&app, a), original.node(vectorcraft_doc::NodeId(a)).cloned(), "the dialog's object is left as it was");
        assert_ne!(node(&app, b), original.node(vectorcraft_doc::NodeId(b)).cloned(), "the pressed object moved");

        let mut replayed = Session::new();
        for (id, p) in app.session.journal.iter() {
            replayed.replay(id, p).unwrap();
        }
        assert_eq!(replayed.doc().unwrap().doc, app.session.doc().unwrap().doc, "the journal replays the drag on the pressed object");
    }

    /// A drag opens its own interaction after canceling a failed dialog preview. Undo during the drag keeps and undoes
    /// the drag as a step.
    #[test]
    fn a_drag_over_a_failed_preview_is_the_tools_own_edit() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &json!({"color": true})), Some(Err(_))));

        let failed_selection = app.session.doc().unwrap().interaction.as_ref().unwrap().selection.clone();
        let v = ViewInfo::default();
        app.session.select_tool("selection", v).unwrap();
        for (k, x) in [(PointerKind::Down, 130.0), (PointerKind::Drag, 160.0)] {
            app.session.pointer(&PointerEvent::new(k, x, 130.0), v).unwrap();
        }
        let drag = app.session.doc().unwrap().interaction.as_ref().unwrap();
        assert!(drag.over_dialog_preview);
        assert!(!Arc::ptr_eq(&drag.selection, &failed_selection));
        assert_ne!(app.session.doc().unwrap().doc, before, "the drag previews");
        app.session.execute("edit.undo", &json!({})).unwrap();
        let st = app.session.doc().unwrap();
        assert!(st.doc.node(vectorcraft_doc::NodeId(id)).is_some(), "Undo did not take back the rectangle");
        assert_eq!(st.doc, before, "Undo took back the drag");
        assert_ne!(st.history.redo.last().map(|h| h.label.as_str()), Some("Fill Color"), "the drag's step has the drag's name");
    }

    /// Typing begun while a dialog previews, with Real-time Drawing off, does not join the dialog's interaction: it
    /// starts from the document without the preview, the dialog waits while it goes on, keeping it makes the typed
    /// text its own step, and the dialog then previews again.
    #[test]
    fn typing_begun_during_a_preview_is_its_own_edit() {
        let green = json!({"color": "#00a000"});
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let original = app.session.doc().unwrap().doc.clone();
        let steps = app.session.doc().unwrap().history.undo.len();
        let mut preview = LivePreview::default();
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))));

        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        let b = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(k, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        app.session.tool_text(" world", v).unwrap();
        let label = app.session.active().and_then(|st| st.interaction.as_ref()).map(|it| it.label.clone());
        assert_eq!(label.as_deref(), Some("Typing"), "the typing has its own interaction");
        assert_eq!(plain(&app, id), "Hello world", "the text changes as it is typed");
        let st = app.session.doc().unwrap();
        let node = |doc: &vectorcraft_doc::Document| doc.node(vectorcraft_doc::NodeId(rect)).cloned();
        assert_eq!(node(&st.doc), node(&original), "the dialog's preview is off the document");
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green).is_none(), "the dialog waits for the typing");
        let mut reset = LivePreview::default();
        assert!(reset.run(&mut app, true, "Fill Color", "paint.setFill", &green).is_none(), "a dialog that reset its preview waits too");
        assert_eq!(app.session.active().and_then(|st| st.interaction.as_ref()).map(|it| it.label.as_str()), Some("Typing"));

        app.keep_typing().unwrap();
        assert_eq!(plain(&app, id), "Hello world", "the typed text is kept");
        let st = app.session.doc().unwrap();
        assert_eq!(st.history.undo.len(), steps + 1, "the typing is one step");
        assert_ne!(st.history.undo.last().map(|h| h.label.as_str()), Some("Fill Color"));
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &green), Some(Ok(_))), "the dialog previews again");
    }

    /// A press cancels a failed preview before typing, which continues across a dialog frame and applies both inputs in one undo step.
    #[test]
    fn typing_continues_after_canceling_a_failed_preview() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let steps = app.session.doc().unwrap().history.undo.len();
        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        let mut preview = LivePreview::default();
        let fill = json!({"color": true});
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Err(_))));

        let b = app.session.doc().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, b.x1 - 1.0, b.center().y), v).unwrap();
        assert!(!preview.owns(&app), "the press cancels the failed preview");
        app.session.pointer(&PointerEvent::new(PointerKind::Up, b.x1 - 1.0, b.center().y), v).unwrap();
        app.session.tool_text(" world", v).unwrap();
        assert!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill).is_none(), "the dialog waits for typing");
        assert_eq!(plain(&app, id), "Hello world", "the typing is still in the document");
        app.session.tool_text("!", v).unwrap();

        app.keep_typing().unwrap();
        assert_eq!(plain(&app, id), "Hello world!");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
        assert!(matches!(preview.run(&mut app, true, "Fill Color", "paint.setFill", &fill), Some(Err(_))), "the dialog previews again");
        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(plain(&app, id), "Hello");
    }

    /// Opens the dialog `command` on type being edited, sets `fields` so that its preview shows, and types with no press
    /// before it: first the selected character again, which leaves the preview on show, and then text at the caret. The
    /// typed text takes none of the previewed formatting and is one undo step, which Cancel keeps. OK keeps the typing as
    /// well: it then applies the dialog's values as a step of their own, or is refused (`ok_refused`) when the dialog's
    /// range no longer holds the text it opened on.
    fn typing_takes_no_previewed_formatting(command: &str, params: Value, fields: &[(&str, Value)], ok_refused: bool) {
        let open = |app: &crate::VectorcraftApp| app.dialogs().expect("a window").with(|h| h.open_dialogs().last().map(|d| d.id));
        let text = |app: &crate::VectorcraftApp, id: u64| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        let editing = || {
            let mut app = crate::testing::windowed(crate::VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let area = json!({"x": 10, "y": 10, "text": "One\nTwo", "size": 20, "area": {"width": 200, "height": 100}});
            let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
            app.run("charStyle.new", json!({"name": "Body", "attrs": {"size": 20}})).unwrap();
            app.run("charStyle.apply", json!({"name": "Body", "id": id})).unwrap();
            app.session.select_tool("type", ViewInfo::default()).unwrap();
            app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
            (app, id)
        };
        let type_at_caret = |app: &mut crate::VectorcraftApp, text: &str| drop(app.session.tool_text(text, ViewInfo::default()).unwrap());
        let (mut plain_app, plain_id) = editing();
        plain_app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
        type_at_caret(&mut plain_app, "ab");
        let typed = text(&plain_app, plain_id);

        for ok in [false, true] {
            let case = format!("{command}, {}", if ok { "OK" } else { "Cancel" });
            let (mut app, id) = editing();
            let ctx = app.ui_ctx.clone().unwrap();
            let (before, steps) = (text(&app, id), app.session.doc().unwrap().history.undo.len());
            app.run(command, params.clone()).unwrap();
            let dialog = open(&app).expect("the dialog is open");
            for (field, value) in fields {
                app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, field, value.clone())).unwrap();
            }
            crate::dialogs::host::pump(&mut app, &ctx);
            let shown = text(&app, id);
            assert_ne!(shown, before, "{case}: the preview shows");

            // Retyping the selected character edits nothing and leaves the caret after it.
            app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
            type_at_caret(&mut app, "O");
            assert!(!app.session.dialog_preview_suspended(), "{case}: the same character leaves the preview on show");
            assert_eq!(text(&app, id), shown, "{case}: the same character leaves the preview on show");
            crate::dialogs::host::pump(&mut app, &ctx);
            for input in ["a", "b"] {
                type_at_caret(&mut app, input);
                crate::dialogs::host::pump(&mut app, &ctx);
            }
            assert_eq!(text(&app, id), typed, "{case}: the typing takes none of the preview");
            if ok {
                app.keep_typing().unwrap();
                crate::dialogs::host::pump(&mut app, &ctx);
                let confirmed = app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
                if !confirmed {
                    crate::dialogs::host::pump(&mut app, &ctx);
                    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
                }
                crate::dialogs::host::pump(&mut app, &ctx);
                assert_eq!(open(&app).is_some(), ok_refused, "{case}");
                if !ok_refused {
                    assert_ne!(text(&app, id), typed, "{case}: the dialog's values are applied");
                    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 2, "{case}");
                    app.run("edit.undo", json!({})).unwrap();
                }
            } else {
                app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, dialog));
                crate::dialogs::host::pump(&mut app, &ctx);
                assert!(open(&app).is_none(), "{case}");
                app.keep_typing().unwrap();
            }
            assert!(!app.session.in_interaction(), "{case}");
            assert_eq!(text(&app, id), typed, "{case}: the typing is kept");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{case}: the typing is one step");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(text(&app, id), before, "{case}: Undo takes back the typing alone");
        }
    }

    #[test]
    fn typing_during_a_justification_preview_takes_none_of_it() {
        typing_takes_no_previewed_formatting("ui.justification", json!({}), &[("preview", json!(true)), ("wordMax", json!(150))], false);
    }

    #[test]
    fn typing_during_a_bullets_and_numbering_preview_takes_none_of_it() {
        let fields = [("list", json!("bullet")), ("bullet", json!("square")), ("leftIndent", json!(20))];
        typing_takes_no_previewed_formatting("ui.bulletsAndNumbering", json!({}), &fields, false);
    }

    #[test]
    fn typing_during_a_character_style_preview_takes_none_of_it() {
        typing_takes_no_previewed_formatting("ui.charStyleOptions", json!({"name": "Body"}), &[("size", json!(31))], false);
    }

    /// The typing is inside the characters the dialog opened on, so OK is refused.
    #[test]
    fn typing_during_a_warichu_preview_takes_none_of_it() {
        typing_takes_no_previewed_formatting("ui.warichuSettings", json!({}), &[("preview", json!(true)), ("warichuLines", json!(4))], true);
    }

    /// The font menus end the typing session before their preview: the typing is kept as a step of
    /// its own.
    #[test]
    fn ending_typing_for_the_font_menus_keeps_the_typing() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        let id = typing(&mut app);
        let steps = app.session.active().unwrap().history.undo.len();
        crate::panels::character::end_typing(&mut app);
        assert_eq!(plain(&app, id), "Hello world");
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), steps + 1);
        assert!(st.interaction.is_none());
        assert_ne!(app.session.tool_options().get("typing").and_then(Value::as_bool), Some(true), "the typing session is over");
    }

    /// A Character panel change keeps the typing first and acts on the characters the Type tool
    /// selected in the typed text.
    #[test]
    fn a_character_change_acts_on_characters_selected_in_the_typing() {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        let id = typing(&mut app);
        app.session.set_tool_option("select", &json!({"start": 6, "end": 11}));
        crate::panels::character::range_style(&mut app, json!({"underline": true}));
        assert_eq!(plain(&app, id), "Hello world");
        let vectorcraft_doc::NodeKind::Text(t) = &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else {
            panic!("not text")
        };
        let underlined: String = t.runs.iter().filter(|r| r.style.underline).map(|r| r.text.as_str()).collect();
        assert_eq!(underlined, "world");
    }
}
