//! A filter run that is asked for before its document is laid out in the fonts it is drawn with.

use serde_json::{Value, json};

use super::FilterRun;
use crate::cmd::Result;
use crate::{DocState, Session};

/// A run of `plugin.run` that starts once [`Session::try_finish_fonts`] has laid its document out. The
/// plug-in is then given the document as it is at that time ([`WaitingRun::prepare`]).
pub struct WaitingRun {
    /// The run as it was asked for, with the files that a person picked for it.
    run: FilterRun,
    params: Value,
    /// The document it was asked for on ([`asked_on`]).
    document: (u64, u64),
}

/// What tells whether `st` is the document that a run was asked for on, unchanged since but for type
/// laid out again.
fn asked_on(st: &DocState) -> (u64, u64) {
    (st.uid, st.revision_but_for_type())
}

impl WaitingRun {
    /// Makes `run`, prepared on the active document from `plugin.run`'s params `params`, wait.
    pub fn new(s: &Session, run: FilterRun, params: Value) -> Result<WaitingRun> {
        Ok(WaitingRun { run, params, document: asked_on(s.doc()?) })
    }

    /// Can it still start: is the active document the one it was asked for on, its art and its
    /// selection unchanged, and the plug-in still installed as it was? Type laid out again meanwhile
    /// is no change.
    pub fn current(&self, s: &Session) -> bool {
        self.run.installed() && s.active().is_some_and(|st| asked_on(st) == self.document && self.run.same_scope(st))
    }

    /// The same run on the active document as it is laid out now, with the files that a person picked
    /// for it. It is given the objects that it was asked for: laying type out again can move the
    /// selection, when the characters selected with the Type tool flow to another frame of their thread.
    pub fn prepare(&self, s: &mut Session) -> Result<FilterRun> {
        let mut params = self.params.clone();
        if !self.run.has_scoped_input() {
            params["ids"] = json!(self.run.inputs().iter().map(|id| id.0).collect::<Vec<_>>());
        }
        self.run.hand_files(s);
        let run = FilterRun::prepare(s, &params);
        s.clear_plugin_files();
        run
    }

    /// [`WaitingRun::prepare`] for a run that did not wait: the run as it was made, when the document
    /// is still as it was given.
    pub fn into_run(self, s: &mut Session) -> Result<FilterRun> {
        if self.run.current(s) {
            return Ok(self.run);
        }
        self.prepare(s)
    }
}
