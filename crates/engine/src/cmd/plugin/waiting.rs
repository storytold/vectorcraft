//! A filter run that is asked for before its document is laid out in the fonts it is drawn with.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::{FilterJob, FilterRun};
use crate::cmd::{Result, ids_param};
use crate::{DocState, Session};

/// Whether a [`WaitingRun`] can start ([`WaitingRun::prepare`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    /// Its document is laid out in the fonts it is drawn with, and the run is on it ([`WaitingRun::into_run`]).
    Now,
    /// The type of its document cannot be laid out yet.
    NotYet,
    /// Its document, the selection there, its scope or its plug-in changed since it was asked for, or an
    /// object it was asked for is gone after type was laid out.
    Never,
}

/// A filter run that starts once [`Session::try_finish_fonts`] has laid its document out. The plug-in
/// is then given the requested objects or scope in the new layout ([`WaitingRun::prepare`]).
pub struct WaitingRun {
    /// The run as last prepared, with the files that a person picked for it.
    run: FilterRun,
    /// The command it was asked for with, and its params.
    command: String,
    params: Value,
    /// The objects it was asked for that the document had: those that `ids` names, or else the
    /// selected ones.
    asked: Vec<NodeId>,
    /// The document it was asked for on ([`asked_on`]).
    document: (u64, u64),
}

/// Identifies document `st` and its changes other than type laid out again.
fn asked_on(st: &DocState) -> (u64, u64) {
    (st.uid, st.revision_but_for_type())
}

impl WaitingRun {
    /// Prepares the run that `plugin.run`'s params `params` ask for on the active document.
    pub fn new(s: &Session, params: Value) -> Result<WaitingRun> {
        WaitingRun::new_for(s, "plugin.run", params)
    }

    /// Prepares the run that the params `params` of command `c` (`plugin.run`, or a plug-in command) ask
    /// for on the active document.
    pub fn new_for(s: &Session, c: &str, params: Value) -> Result<WaitingRun> {
        let run = FilterRun::prepare_for(s, c, &params)?;
        let st = s.doc()?;
        let mut asked = ids_param(&params, "ids", c)?.unwrap_or_else(|| st.selection.objects.clone());
        // An ID that names nothing now could name an object added when type is laid out.
        asked.retain(|id| st.doc.node(*id).is_some());
        Ok(WaitingRun { run, command: c.into(), params, asked, document: asked_on(st) })
    }

    /// The run as last prepared.
    pub fn run(&self) -> &FilterRun {
        &self.run
    }

    /// Can it still start: is the active document the one it was asked for on, its art, its selection
    /// and its scope unchanged, and the plug-in still installed as it was? Type laid out again
    /// meanwhile is no change.
    pub fn current(&self, s: &Session) -> bool {
        self.run.installed() && s.active().is_some_and(|st| asked_on(st) == self.document && self.run.same_scope(st))
    }

    /// Lays the document out in the fonts it is drawn with, unless work under way holds its type, and
    /// prepares the run on it again when that changed the document. The run is given the files that a
    /// person picked for it. An unscoped run keeps the objects it was asked for and stops if any are gone.
    pub fn prepare(&mut self, s: &mut Session) -> Result<Ready> {
        if !self.current(s) {
            return Ok(Ready::Never);
        }
        if !s.try_finish_fonts()? {
            return Ok(Ready::NotYet);
        }
        // Layout can move the Type tool's caret to a frame outside the requested scope.
        let st = s.doc()?;
        if !self.run.same_scope(st) {
            return Ok(Ready::Never);
        }
        if !self.run.has_scoped_input() && self.asked.iter().any(|id| st.doc.node(*id).is_none()) {
            return Ok(Ready::Never);
        }
        if self.run.current(s) {
            return Ok(Ready::Now);
        }

        let mut params = self.params.clone();
        if !self.run.has_scoped_input() {
            params["ids"] = json!(self.asked.iter().map(|id| id.0).collect::<Vec<_>>());
        }
        self.run.hand_files(s);
        let run = FilterRun::prepare_for(s, &self.command, &params);
        s.clear_plugin_files();
        self.run = run?;
        Ok(Ready::Now)
    }

    /// Takes the run as last prepared.
    pub fn into_run(self) -> FilterRun {
        self.run
    }

    /// Starts the run of a filter that calls commands as [`FilterRun::begin_calls`] does, with the files
    /// that a person picked for it. Its command applies the output when it is given `params`. They name the
    /// objects the run was last prepared on ([`FilterRun::inputs`]), as `ids` or as
    /// [`super::RESOLVED_SELECTION_IDS`], unless its input is scoped.
    pub fn begin_calls(self, s: &mut Session, params: &Value) -> Result<FilterJob> {
        self.run.hand_files(s);
        let job = FilterRun::begin_calls(s, &self.command, params);
        s.clear_plugin_files();
        job
    }
}
