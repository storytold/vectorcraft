//! A filter run that is asked for before its document is laid out in the fonts it is drawn with.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::FilterRun;
use crate::cmd::Result;
use crate::{DocState, Session};

/// Whether a [`WaitingRun`] can start ([`WaitingRun::prepare`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    /// Its document is laid out in the fonts it is drawn with, and the run is on it ([`WaitingRun::into_run`]).
    Now,
    /// The type of its document cannot be laid out yet.
    NotYet,
    /// Its document, the selection there or its plug-in is no longer as it was when it was asked for, or
    /// an object it was asked for is gone since type was laid out.
    Never,
}

/// A run of `plugin.run` that starts once [`Session::try_finish_fonts`] has laid its document out. The
/// plug-in is then given the document as it is at that time ([`WaitingRun::prepare`]).
pub struct WaitingRun {
    /// The run as last prepared, with the files that a person picked for it.
    run: FilterRun,
    /// The params it was asked for with.
    params: Value,
    /// The objects selected when it was asked for. Laying type out can select another frame of a thread.
    selected: Vec<NodeId>,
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
        let run = FilterRun::prepare(s, &params)?;
        let st = s.doc()?;
        Ok(WaitingRun { run, params, selected: st.selection.objects.clone(), document: asked_on(st) })
    }

    /// The run as last prepared.
    pub fn run(&self) -> &FilterRun {
        &self.run
    }

    /// Can it still start: is the active document the one it was asked for on, its art and its
    /// selection unchanged, and the plug-in still installed as it was? Type laid out again meanwhile
    /// is no change.
    pub fn current(&self, s: &Session) -> bool {
        self.run.installed() && s.active().is_some_and(|st| asked_on(st) == self.document && self.run.same_scope(st))
    }

    /// Lays the document out in the fonts it is drawn with, unless work under way holds its type, and
    /// prepares the run on it again when that changed the document. The run is given the files that a
    /// person picked for it and, without `ids`, the objects that were selected when it was asked for.
    pub fn prepare(&mut self, s: &mut Session) -> Result<Ready> {
        if !self.current(s) {
            return Ok(Ready::Never);
        }
        if !s.try_finish_fonts()? {
            return Ok(Ready::NotYet);
        }
        // Layout can move the Type tool's caret to a frame outside the requested scope.
        if !self.run.same_scope(s.doc()?) {
            return Ok(Ready::Never);
        }
        if self.run.current(s) {
            return Ok(Ready::Now);
        }

        let mut params = self.params.clone();
        if !self.run.has_scoped_input() && params.get("ids").is_none_or(Value::is_null) {
            params["ids"] = json!(self.selected.iter().map(|id| id.0).collect::<Vec<_>>());
        }
        self.run.hand_files(s);
        let run = FilterRun::prepare(s, &params);
        s.clear_plugin_files();
        let run = run?;
        if run.inputs().len() < self.run.inputs().len() {
            return Ok(Ready::Never);
        }
        self.run = run;
        Ok(Ready::Now)
    }

    /// Takes the run as last prepared.
    pub fn into_run(self) -> FilterRun {
        self.run
    }
}
