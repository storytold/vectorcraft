//! The workspaces a script changes: the ones the frontend gives a run ([`ScriptWorkspaces`]), which
//! `app.saveWorkspace`, `switchWorkspace`, `deleteWorkspace` and `resetWorkspace` change, and the
//! changes the frontend then makes ([`WorkspaceChange`]).
//!
//! A run changes only its own copy, so its later calls see its earlier ones. When the run fails or
//! is stopped, its changes are dropped. When it ends and its changes are kept, the session holds
//! them ([`crate::Session::take_script_workspace_changes`]) for the frontend, which makes them in
//! order.
//!
//! The limit [`MAX_WORKSPACE_CALLS`] is VectorCraft's own.

/// The most calls of the workspace methods one run makes.
pub const MAX_WORKSPACE_CALLS: usize = 100;

/// What a script asks for. A name is a workspace's name in any case, or its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceCall {
    /// Save the panels and bars as the workspace of this name, and make it current.
    Save(String),
    /// Make the workspace of this name current.
    Switch(String),
    /// Delete the saved workspace of this name.
    Delete(String),
    /// Put the current workspace back as it was saved.
    Reset,
}

/// A change a run made to its copy, for the frontend to make to its own workspaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceChange {
    pub call: WorkspaceCall,
    /// The id of the workspace the call replaced, chose, deleted or reset in the copy; `None` when
    /// it saved a new one. The frontend leaves the change out when the call would act on another
    /// workspace, since the person can change the workspaces while the script runs.
    pub id: Option<String>,
    /// The id the copy gave the new workspace a save made; `None` for every other change. The person
    /// can take or free an id while the script runs. The new workspace would then get another id, and
    /// a later call by the id could act on another workspace, so the frontend leaves the change out.
    pub new_id: Option<String>,
    /// The frontend's number for the last save or rename of that workspace, or change of its units,
    /// when the run started; a switch keeps the units, so their change does not count for it. A
    /// workspace changed so later keeps its id and gets another number, so the frontend also leaves
    /// the change out when the numbers differ. `None` when the call saved a new workspace, and for a
    /// workspace the run itself saved earlier.
    pub saved: Option<u64>,
}

/// A run's own copy of the frontend's workspaces.
pub trait ScriptWorkspaces: Send + Sync {
    /// Makes the change `call` asks for to the copy. → the change, or `None` when it cannot be made
    /// and the copy stays as it is.
    fn change(&mut self, call: WorkspaceCall) -> Option<WorkspaceChange>;
}
