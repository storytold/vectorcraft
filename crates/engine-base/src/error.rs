use vectorcraft_doc::source::SourceError;
use vectorcraft_doc::{NodeId, cancel};

/// The text of [`EngineError::Busy`], which ends every error a frontend reports for it.
pub const SCRIPT_BUSY: &str = "a script is running: stop it or wait for it to finish";

/// The text of [`EngineError::PluginBusy`].
pub const PLUGIN_BUSY: &str = "a plug-in is running: cancel it or wait for it to finish";

/// Stable prefix for a save refused by the filesystem: choose another destination.
pub const READ_ONLY_LOCATION: &str = "READ_ONLY_LOCATION";

/// Stable prefix of [`EngineError::ChangedOnDisk`].
pub const CHANGED_ON_DISK: &str = "CHANGED_ON_DISK";

/// Why a command, or the code it runs, failed. The text is what frontends show.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    /// An unknown command id, with the command id it most likely misspells.
    #[error("unknown command `{0}`; did you mean `{1}`?")]
    UnknownCommandNear(String, String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("no active document")]
    NoDocument,
    #[error("no such object {0}")]
    NoNode(NodeId),
    #[error("{0}")]
    Other(String),
    /// The save's terminal filesystem error refuses writes here. The reason keeps the path and
    /// system message. This never means an automation-root refusal or a recovery-copy failure.
    #[error("{code}: {0}", code = READ_ONLY_LOCATION)]
    ReadOnlyLocation(String),
    /// Another program changed the document's own file since the app last read or wrote it, and nobody
    /// can be asked whether to replace that version. The file was left as it is.
    #[error("{code}: not written, because another program changed the file since VectorCraft read or wrote it. Write to another file", code = CHANGED_ON_DISK)]
    ChangedOnDisk,
    /// The caller asked for the command to stop ([`cancel`]). It changed nothing.
    #[error("cancelled; nothing was changed")]
    Cancelled,
    /// A running script holds the documents until it ends. Nothing was changed.
    #[error("{}", SCRIPT_BUSY)]
    Busy,
    /// A plug-in run that calls commands holds the documents until it ends
    /// (`FilterRun::begin_calls` of vectorcraft-engine). Nothing was changed.
    #[error("{}", PLUGIN_BUSY)]
    PluginBusy,
    /// A bug: the command panicked. The document was rolled back to its state before the command.
    #[error("internal error in `{cmd}`: {msg} (the document was left as it was before; please report this bug)")]
    Internal { cmd: String, msg: String },
}

impl From<cancel::Cancelled> for EngineError {
    fn from(_: cancel::Cancelled) -> Self {
        EngineError::Cancelled
    }
}

impl From<SourceError> for EngineError {
    fn from(e: SourceError) -> Self {
        match e {
            SourceError::Cancelled => EngineError::Cancelled,
            e => EngineError::Other(e.to_string()),
        }
    }
}

impl From<vectorcraft_doc::DocError> for EngineError {
    fn from(e: vectorcraft_doc::DocError) -> Self {
        EngineError::Other(e.to_string())
    }
}

/// What the engine's fallible functions give.
pub type Result<T> = std::result::Result<T, EngineError>;
