//! The live preview of a dialog that previews its command on the canvas: the dialog's values run as one interaction
//! that Cancel rolls back and OK keeps as one undo step.

use std::sync::{Arc, Weak};

use serde_json::Value;
use vectorcraft_doc::Selection;

use crate::VectorcraftApp;

/// What a dialog's live preview has shown: the command and parameters it last ran inside the interaction, and which
/// interaction that was.
#[derive(Clone, Default)]
pub struct LivePreview {
    previewed: Option<(String, Value)>,
    /// The last preview ran without an error, so its result is on show.
    shown: bool,
    /// The baseline revision the last preview ran on. An edit to it or a change to the owner's selection snapshot
    /// reruns the preview, including one that failed. Save dates leave the baseline revision alone.
    baseline_revision: Option<u64>,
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
    pub fn owns(&self, app: &VectorcraftApp) -> bool {
        let Some(owner) = &self.owner else { return false };
        app.session().active().is_some_and(|state| {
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
    pub fn run(&mut self, app: &mut VectorcraftApp, on: bool, label: &str, cmd: &str, params: &Value) -> Option<Result<Value, String>> {
        if !self.due(app, on, cmd, params) {
            return None;
        }
        // A failure to begin (typing that can't be kept) shows, and nothing previews on the interaction still in
        // progress.
        if let Err(e) = app.begin_interaction(label) {
            app.status(e);
            return None;
        }
        if let Some(interaction) = app.session_mut().active_mut().and_then(|state| state.interaction.as_mut()) {
            interaction.dialog_preview = true;
        }
        let answer = match app.preview_on_opening_artboard(cmd, params) {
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
        self.owner = app.session().active().and_then(|state| {
            let interaction = state.interaction.as_ref()?;
            self.baseline_revision = Some(interaction.revision);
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
    pub fn due(&mut self, app: &mut VectorcraftApp, on: bool, cmd: &str, params: &Value) -> bool {
        self.forget_if_gone(app);
        if !on {
            if self.previewed.take().is_some() {
                let _ = app.session_mut().cancel_interaction();
            }
            self.owner = None;
            return false;
        }
        if app.session().dialog_preview_suspended() {
            return false;
        }
        // A command from outside the dialog took a shown preview off its interaction: it runs again.
        let taken_off = app.session().active().and_then(|state| state.interaction.as_ref()).is_some_and(|it| {
            (self.shown && it.preview.is_none())
                || self.baseline_revision != Some(it.revision)
                || self.owner.as_ref().is_some_and(|owner| owner.selection.as_ptr() != Arc::as_ptr(&it.selection))
        });
        if self.ran_last(cmd, params) && !taken_off {
            return false;
        }
        // Another dialog's, a panel's or a tool's edit in progress gets no preview of this one. Typing
        // in progress when the dialog opened is kept first.
        if self.owner.is_none() && app.session().in_interaction() {
            if let Err(e) = app.keep_typing() {
                app.status(e);
                return false;
            }
            if app.session().in_interaction() {
                return false;
            }
        }
        true
    }

    /// Did this preview last run `cmd` with `params`?
    fn ran_last(&self, cmd: &str, params: &Value) -> bool {
        self.previewed.as_ref().is_some_and(|(c, p)| c == cmd && p == params)
    }

    /// Reruns the preview on its next pass while keeping ownership of the interaction.
    pub(crate) fn invalidate(&mut self) {
        self.baseline_revision = None;
    }

    /// After [`LivePreview::due`] found nothing to run: whether that is because `cmd` refused `params` the last time it
    /// ran, on the same art.
    pub fn refused(&self, app: &VectorcraftApp, cmd: &str, params: &Value) -> bool {
        !self.shown && self.ran_last(cmd, params) && !app.session().dialog_preview_suspended()
    }

    /// OK: keeps the previewed `cmd` as one undo step, or, when its preview is not running, keeps typing in progress
    /// and runs `cmd` as a step of its own; the command's warning, or a plug-in run's notice, shows in the status bar
    /// either way. OK is refused during a gesture that suspended the preview or while another edit is in progress.
    /// On an error the dialog stays open.
    pub fn commit(self, app: &mut VectorcraftApp, cmd: &str, params: Value) -> Result<Value, String> {
        self.end_other_edit(app)?;
        if !self.owns(app) {
            return app.run_on_opening_artboard(cmd, params);
        }
        let result = app.preview_on_opening_artboard(cmd, &params).and_then(|answer| {
            app.session_mut().commit_interaction()?;
            Ok(answer)
        });
        let answer = match result {
            Ok(answer) => answer,
            Err(error) => {
                self.cancel(app);
                return Err(error.to_string());
            }
        };
        app.show_answer(cmd, &answer);
        Ok(Value::Null)
    }

    /// OK for a command that the caller then starts in the background: rolls this preview back, so that the command is given
    /// the document without it. OK is refused when [`LivePreview::commit`] refuses it, and typing in progress is kept first
    /// too.
    pub fn clear_for_run(self, app: &mut VectorcraftApp) -> Result<(), String> {
        self.end_other_edit(app)?;
        self.cancel(app);
        Ok(())
    }

    /// Keeps typing in progress as an undo step of its own, unless it is in this preview's interaction. An error during a
    /// gesture that suspended the preview and while another edit is in progress.
    fn end_other_edit(&self, app: &mut VectorcraftApp) -> Result<(), String> {
        if !app.session().dialog_preview_suspended() {
            if self.owns(app) || !app.session().in_interaction() {
                return Ok(());
            }
            app.keep_typing()?;
            if !app.session().in_interaction() {
                return Ok(());
            }
        }
        Err(tl!("Finish the active edit first.").to_owned())
    }

    /// OK for a selection command: rolls its preview back and runs the command without an interaction.
    pub fn commit_selection(self, app: &mut VectorcraftApp, cmd: &str, params: Value) -> Result<Value, String> {
        self.cancel(app);
        Self::default().commit(app, cmd, params)
    }

    /// Has a command from outside the dialog (a panel's Delete) run as an undo step of its own while this preview
    /// shows, so that the next preview, OK and Cancel keep its edit.
    pub fn keep_outside_edits(&mut self, app: &mut VectorcraftApp) {
        if self.owns(app)
            && let Some(interaction) = app.session_mut().active_mut().and_then(|state| state.interaction.as_mut())
            && let Some(owner) = &mut self.owner
        {
            interaction.dialog = true;
            owner.marked = true;
        }
    }

    /// Cancel: ends this preview's interaction, rolling back what it shows, after a preview that showed or failed. Any
    /// other edit in progress, including one that previews in this preview's interaction, is left as it is.
    pub fn cancel(self, app: &mut VectorcraftApp) {
        if self.previewed.is_some() && self.owns(app) {
            let _ = app.session_mut().cancel_interaction();
        }
    }
}
