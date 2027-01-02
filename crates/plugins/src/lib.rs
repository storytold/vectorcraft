//! Sandboxed WebAssembly plug-ins for VectorCraft.
//!
//! A plug-in is a WebAssembly module that implements the VectorCraft plug-in ABI (v1, documented
//! in `docs/plugins.md`). It runs in [`wasmi`], a pure-Rust interpreter, with:
//!
//! - **no host imports but those of [`host`]**: progress, Cancel and log lines with
//!   the `progress` permission, settings and a cache of its own with the `settings` and `cache`
//!   permissions ([`storage`]), the commands its `commandAllowlist` names with the `commands`
//!   permission, and the files a person picked for the run with the `files.read` permission
//!   ([`picked`]): no WASI, file system, network, clock or randomness. A module that
//!   imports anything else is rejected;
//! - an **instruction budget** (fuel) per call, metered in slices. Fuel stops infinite loops
//!   even without a clock. When a clock is available the host also checks a deadline between
//!   slices. A filter or an exporter may request a larger budget ([`Budget::Heavy`]),
//!   which the user can approve before installing it;
//! - a **linear-memory cap**, a **recursion-depth cap** and wasmi's strict module limits;
//! - a **fresh instance per run**, so no state leaks between calls; what a plug-in keeps is only
//!   what it writes to its settings and cache.
//!
//! Every failure (malformed module, trap, exhausted budget, bad output) is an [`Error`]; nothing
//! a module does can panic or hang the host.
//!
//! Plug-ins see the document as JSON ([`objects`]): the selected paths and compound paths with
//! their geometry, fills, strokes (gradients included) and opacity, and, for a filter that asks
//! for them ([`InputKind`]), type, images and symbol instances to read. An **object filter** returns
//! the objects to keep, change or add, applied to the document as one edit
//! ([`objects::apply_output`]); a **live effect** ([`effect`]) rewrites one object's geometry each
//! time it is drawn, from an appearance stack, may show lines on the canvas beside it ([`overlay`]),
//! and at `api` 2 may paint what it returns ([`painted`]); an **exporter** ([`export`]) writes the whole
//! document in a file format of its own; an **importer** ([`import`]) reads a file in a format of
//! its own into a new document, and at `api` 4 may also return type, embedded images, layers and
//! artboards ([`OutputKind`]); a **generator** ([`generate`]) draws art from its parameters alone,
//! which the document keeps with them so the art can be drawn again; a **panel** ([`panel`]) has a
//! panel of its own, whose events it answers with new contents and host commands to run; a **tool**
//! ([`tool`]) is a tool in the toolbar, which answers the presses and drags made with it on the
//! canvas with guides and with new or changed paths. The process-wide [`registry`] holds the installed
//! plug-ins; in [`safe_mode`] none of them loads or runs. A plug-in's parameters ([`manifest`]) come with what the host's dialogs need to show
//! them well: labels, units, groups, help and conditions ([`dialog`]). What a plug-in may do is
//! the set of [`permissions`] its manifest lists, which the user approves when it is installed. A
//! filter or a live effect may also add menu commands of its own ([`Command`]), which the host
//! runs through `vc_run` with the command's id in `_context`. Its name, command labels and
//! parameter text may come in other languages too ([`translations`]). Any kind may also react to the
//! [`events`] its manifest names, through `vc_event`, without changing the document. The web
//! build checks modules and runs filters in a worker of its own ([`worker`]).
//!
//! An object filter may also be written in JavaScript ([`js`]): its manifest gives
//! `"runtime": "js"` and names a `.js` file, which runs in a fresh `vectorcraft-js` realm for each
//! run, with the same input, output, permissions and budgets.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod clock;
pub mod deferred;
pub mod dialog;
pub mod effect;
pub mod events;
pub mod export;
pub mod generate;
pub mod gradients;
pub mod host;
pub mod import;
pub mod js;
pub mod loader;
pub mod manifest;
pub mod objects;
pub mod overlay;
pub mod painted;
pub mod panel;
pub mod permissions;
pub mod picked;
pub mod registry;
mod runtime;
pub mod safe_mode;
#[cfg(any(test, feature = "test-steady"))]
pub mod steady;
pub mod storage;
pub mod tool;
pub mod tool_icon;
pub mod translations;
pub mod wat;
pub mod worker;

pub use dialog::ParamUi;
pub use events::Event;
pub use host::{INSTRUCTION_BUDGET, LogLevel, LogLine, Report, TIME_BUDGET};
pub use manifest::{
    Budget, Command, ContextMenu, ContextPlace, ContextSection, ContextWhen, InputKind, InputScope, Kind, Manifest, MenuPlace, OutputKind,
    PanelEvent, Param, ParamSpec, Runtime,
};
pub use runtime::{ABI_VERSION, HEAVY_FUEL, HEAVY_WALL_TIME_MS, LARGE_FUEL, Limits, Plugin, RunJob, Step, heavy_terms, keep_modules};
#[doc(hidden)]
pub use runtime::{BYTES_COPIED_PER_FUEL, FUEL_SLICE};

/// What the host puts before a plug-in's id to name what it adds: its live effect
/// (`plugin.<id>`, [`effect`]) or its file format ([`export`], [`import`]).
pub const PREFIX: &str = "plugin.";

/// A plug-in error. Every way a module can misbehave ends here, never in a panic.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not a valid plug-in module: {0}")]
    Module(String),
    #[error("plug-in ABI: {0}")]
    Abi(String),
    #[error("plug-in manifest: {0}")]
    Manifest(String),
    #[error("plug-in trapped: {0}")]
    Trap(String),
    #[error("plug-in exceeded its {0}")]
    Limit(String),
    #[error("plug-in parameters: {0}")]
    Params(String),
    #[error("plug-in output: {0}")]
    Output(String),
    #[error("plug-in failed: {0}")]
    Failed(String),
    #[error("no plug-in {0:?} is installed")]
    NotFound(String),
    /// The caller asked the run to stop ([`vectorcraft_doc::cancel`]), between two slices of
    /// its instruction budget.
    #[error("cancelled")]
    Cancelled,
    /// Safe Mode is on ([`safe_mode`]): no plug-in loads or runs.
    #[error("Safe Mode is on: plug-ins don't load or run until VectorCraft starts normally")]
    SafeMode,
    /// The module lists permissions that no recorded grant gives this very module
    /// ([`registry::approved`]): it names them, comma-separated.
    #[error("needs approval: it asks for {0}, which the user grants when installing it on its own")]
    NeedsApproval(String),
    #[error("{0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, Error>;
