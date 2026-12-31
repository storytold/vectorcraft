//! What a script of VectorCraft runs with, apart from the documents: its limits, its request, the
//! console, the files it reads and writes, its dialogs and ScriptUI windows, the source maps of its
//! includes, and the parts of the object model that need no document.
//!
//! Nothing here knows a session. `vectorcraft-engine` starts and steps the runs, runs their commands
//! and holds the object model's documents, and gives each item of this crate under its own name.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod actions;
pub mod console;
mod data;
pub mod dialogs;
pub mod dollar;
pub mod dom;
pub mod files;
pub mod folder;
pub mod include;
mod limits;
pub mod local_time;
pub mod palettes;
pub mod printing;
mod report;
mod run;
pub mod scriptui;
pub mod startup;
pub mod workspaces;

pub use data::{data_size, result_limits, to_data, to_json, too_deep};
pub use dialogs::{DialogAnswer, DialogKind, ScriptDialog};
pub use limits::{
    API_FEATURES, API_VERSION, DEFAULT_FUEL, GROWTH_BYTES, GROWTH_OBJECTS, HEAP_BYTES, KEPT_MAP_BYTES, MAX_ARGS_BYTES, MAX_BRIDGE_BYTES,
    MAX_CONTINUES, MAX_ENGINE_CODE, MAX_FUEL, MAX_HOST_CALLS, MAX_LOG_BYTES, MAX_LOG_LINES, MAX_SOURCE_BYTES, MAX_WRITTEN, SLICE_FUEL,
    SLICE_HOST_CALLS, SLOWEST_COMMANDS, UPDATE_INTERVAL,
};
pub use palettes::{ScriptPalette, Waiting};
pub use report::{
    dollar_object, each_line, end_flush_error, ending, error_lines, error_text, eval_file, explained, failure_frame, failure_report, failure_text,
    function, kind_id, load_module, located, preprocessor_error, rejections_report, vc_log,
};
pub use run::{
    Counts, EngineView, Host, KeptMaps, Link, NO_RUN, OVER_GROWTH, Written, bridge_bytes, bump, clock, current, growth_bytes, growth_objects, millis,
    slowest,
};
#[cfg(any(test, feature = "test-access"))]
pub use run::{
    TEST_BRIDGE_BYTES, TEST_ELAPSED, TEST_GROWTH, TEST_GROWTH_BYTES, TEST_JSINCLUDE, TEST_KEPT_MAP_BYTES, TEST_NO_CLOCK, TEST_RESULT_BYTES,
};
pub use scriptui::{ScriptUiDialog, UiEvent, UiKind, UiValue};

use serde_json::{Map, Value};
use vectorcraft_engine_base::{LockedFile, file_access, paths};

/// `id`, as `vc.run` is given it, is one a script may not run: a command that would leave the run's
/// transaction, change something outside the documents that a rollback could not put back, send a
/// network request, which only a person can agree to, or clear the undo steps from before the run,
/// which the run keeps. Of the `plugin.*` commands a script may
/// run only `plugin.run`, an installed filter's run on the documents; the commands plug-ins add
/// (`plugin.<id>.<command>`) are refused with the ones that install, approve and remove plug-ins.
/// What a filter writes to its own settings and cache, with the permissions a person granted it, is
/// the one change of `plugin.run` that a rollback leaves in place, as an undo does.
pub fn refused_to_scripts(id: &str) -> bool {
    const ALLOWED: &[&str] = &["script.check", "stroke.widthProfile.setStart", "plugin.run"];
    const PREFIXES: &[&str] = &[
        "script.",
        "plugin.",
        "prefs.",
        "actionSet.",
        "shortcutSet.",
        "help.",
        "print.",
        "library.",
        "importMatches.",
        "edit.undoGroup.",
        "file.recovery.",
        "stroke.widthProfile.",
        "proof.",
        "history.",
    ];
    const IDS: &[&str] = &[
        "text.addFontFiles",
        "text.findFontFiles",
        "text.rescanFonts",
        "text.retryHostFont",
        "text.useDocumentFonts",
        "text.spelling.addWord",
        "text.spelling.removeWord",
        "text.spelling.changeWord",
        "text.spelling.editDictionary",
        "material.library.save",
        "material.library.remove",
        "material.source.search",
        "material.source.preview",
        "material.source.install",
        "document.installFont",
        "document.removeInstalledFont",
        "links.findFiles",
        "file.place.queue",
        "color.loadProfile",
        "color.removeProfile",
        "file.print",
        "view.proofSetup",
        "view.proofSetup.save",
        "view.proofSetup.load",
        "view.proofColors",
        "view.overprintPreview",
        "view.separationsPreview",
        "edit.clearHistory",
    ];
    let saved_preset = (id.contains("resets.") || id.contains(".preset.")) && !id.ends_with(".list") && !id.ends_with(".apply");
    !ALLOWED.contains(&id) && (saved_preset || PREFIXES.iter().any(|p| id.starts_with(p)) || IDS.contains(&id))
}

/// The error for the command `id` when a script may not run it.
pub fn refused_text(id: &str) -> String {
    format!("a script cannot run `{id}`")
}

/// A request to run a script.
#[derive(Clone)]
pub struct Request {
    /// The run's name; unless `name_given`, a `#script` line in the script replaces it.
    pub name: String,
    /// The caller named the run, so the script's own name does not replace `name`.
    pub name_given: bool,
    /// The file the script was read from, which its included files are read beside.
    pub file: Option<String>,
    /// The real path of `file` as the read of `source` found it, which the included files are then
    /// read beside instead of looking `file` up again.
    pub checked_real: Option<std::path::PathBuf>,
    /// The script's text.
    pub source: String,
    /// What `vc.args` gives the script.
    pub args: Map<String, Value>,
    /// The fuel the run may spend, at most [`MAX_FUEL`].
    pub fuel: u64,
    /// The locale the run starts with (`$.locale`).
    pub locale: String,
    /// The answers to the dialogs of a run with nobody to ask, in order.
    pub answers: Vec<DialogAnswer>,
    /// The script runs as an ECMAScript 2015 module, as a `.mjs` file does ([`include::module_script`]).
    pub module: bool,
    /// The actions `app.doScript` can play.
    pub actions: Vec<actions::Playable>,
}

/// The extensions of the scripts `script.run` takes as a file, in any case.
pub const RUN_EXTS: &[&str] = &["js", "mjs", "jsx"];

/// Does `path` name a file `script.run` takes?
pub fn runs(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| RUN_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}
