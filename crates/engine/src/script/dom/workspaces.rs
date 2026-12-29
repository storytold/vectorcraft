//! The workspace methods of `app` in the script object model, as the help page
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Application/> lists them: `saveWorkspace`,
//! `switchWorkspace` and `deleteWorkspace` take a workspace's name, `resetWorkspace` takes nothing,
//! and each gives a boolean.
//!
//! VectorCraft's own rules, which the help page does not state:
//! - The methods run on a copy of the app's workspaces. The app makes the changes in order once the
//!   run ends without an error, and a run that fails or is stopped changes no workspace.
//! - They give `true` when the change can be made and `false`, with nothing changed, when it
//!   cannot: no workspace has the name to switch to or delete, the name to save is a built-in
//!   workspace's or another workspace's id, the id the new workspace would get is another
//!   workspace's name, or the workspace to delete is built in or current.
//! - A name is read as Window › Workspace's commands read it: in any case, without the spaces
//!   around it, and a workspace's id names it too. Saving under the name of a saved workspace
//!   replaces it, and the workspace saved becomes the current one.
//! - A name that is not a string, is empty or is longer than [`MAX_TEXT_BYTES`] throws, and so does
//!   a call after the first [`MAX_WORKSPACE_CALLS`] of a run. A call that throws for its name counts
//!   as one of them.
//! - Where there are no workspaces (`vectorcraft-cli`, the headless server and a script run inside
//!   `command.batch`), each method throws [`NO_WORKSPACES`].

use std::cell::{Cell, RefCell};

use vectorcraft_js::{Data, HostError};

use super::super::workspaces::{MAX_WORKSPACE_CALLS, ScriptWorkspaces, WorkspaceCall, WorkspaceChange};
use super::{Answer, Described, MAX_TEXT_BYTES, arg, method, named, returns};
use crate::script::{Host, Link};

/// The error of the workspace methods where the frontend gives a run no workspaces.
pub const NO_WORKSPACES: &str = "Workspaces are not available here";

/// The run's copy of the frontend's workspaces, the changes it made to it, and how many calls of
/// the workspace methods it made.
#[derive(Default)]
pub(in crate::script) struct State {
    copy: RefCell<Option<Box<dyn ScriptWorkspaces>>>,
    changes: RefCell<Vec<WorkspaceChange>>,
    calls: Cell<usize>,
}

impl State {
    pub(in crate::script) fn start(&self, copy: Option<Box<dyn ScriptWorkspaces>>) {
        *self.copy.borrow_mut() = copy;
    }

    pub(in crate::script) fn take_changes(&self) -> Vec<WorkspaceChange> {
        std::mem::take(&mut *self.changes.borrow_mut())
    }

    /// Counts the method call, then makes the change `call` reads from its arguments to the run's
    /// copy and keeps it for the frontend. → whether it can be made.
    fn change(&self, call: impl FnOnce() -> Result<WorkspaceCall, HostError>) -> Answer {
        let mut copy = self.copy.borrow_mut();
        let copy = copy.as_mut().ok_or_else(|| HostError::Error(NO_WORKSPACES.into()))?;
        if self.calls.get() >= MAX_WORKSPACE_CALLS {
            return Err(HostError::Range(format!("a script calls the workspace methods at most {MAX_WORKSPACE_CALLS} times")));
        }
        self.calls.set(self.calls.get() + 1);
        let change = copy.change(call()?);
        let made = change.is_some();
        self.changes.borrow_mut().extend(change);
        Ok(Data::Bool(made))
    }
}

/// The workspace name `call` was given.
fn name(a: &[Data], call: &str) -> Result<String, HostError> {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type(format!("{call} needs a workspace name, as a string"))) };
    if name.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the workspace name is too long".into()));
    }
    if name.trim().is_empty() {
        return Err(HostError::Error(format!("{call}: the workspace name is empty")));
    }
    Ok(name.clone())
}

/// `app.saveWorkspace(workspaceName)`.
fn save(h: &Host, a: &[Data]) -> Answer {
    h.dom.workspaces.change(|| name(a, "saveWorkspace").map(WorkspaceCall::Save))
}

/// `app.switchWorkspace(workspaceName)`.
fn switch(h: &Host, a: &[Data]) -> Answer {
    h.dom.workspaces.change(|| name(a, "switchWorkspace").map(WorkspaceCall::Switch))
}

/// `app.deleteWorkspace(workspaceName)`.
fn delete(h: &Host, a: &[Data]) -> Answer {
    h.dom.workspaces.change(|| name(a, "deleteWorkspace").map(WorkspaceCall::Delete))
}

/// `app.resetWorkspace()`.
fn reset(h: &Host, _: &[Data]) -> Answer {
    h.dom.workspaces.change(|| Ok(WorkspaceCall::Reset))
}

/// The members this module adds to `Application`'s.
pub(super) fn application_members(l: &Link) -> Vec<Described> {
    let by_name = || returns("boolean", &[("workspaceName", "string")]);
    named(vec![
        ("saveWorkspace", method(l, save), by_name()),
        ("switchWorkspace", method(l, switch), by_name()),
        ("deleteWorkspace", method(l, delete), by_name()),
        ("resetWorkspace", method(l, reset), returns("boolean", &[])),
    ])
}
