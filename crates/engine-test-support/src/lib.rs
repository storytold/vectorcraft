//! The helpers that vectorcraft-engine's test crates share: `vectorcraft-engine-tests-draw`,
//! `-paint`, `-files` and `-session`.
//!
//! Each module has the name of the test module it serves, but for `pages`, which serves several. A helper that the engine's own tests use
//! too is in `crates/engine/src/tests/support/shared`, and both sides include it. A helper that one
//! test crate uses stays in that crate.
//!
//! This crate may only be used as a dev-dependency (enforced by `cargo xtask layers`).
// Test support only: a failed setup or assertion must panic, like `assert!`, so the shipped-code
// ban on panicking (AGENTS.md › Robustness) doesn't apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![forbid(unsafe_code)]

pub mod clip;
pub mod colormgmt;
pub mod expand;
pub mod links;
pub mod linkspanel;
pub mod menucmds;
pub mod pages;
pub mod persp_select;
pub mod plugins;
pub mod symbol_nine_slice;
pub mod tagged_ink;

use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{EngineError, Session};

/// The names the engine's own tests reach through its private module `tooling`.
pub mod tooling {
    pub use vectorcraft_engine::{TEXT_EDIT_OUTSIDE_ONE_FRAME, UiRequest, ViewInfo};
}

include!("../../engine/src/tests/support/shared/tests.rs");

/// Held by the tests that add fonts to the shared `vectorcraft_text::FontDb::global` for as long as
/// they run: adding a font clears the database's caches, which would change how another such
/// test's type resolves between its layout and its export.
pub fn adding_fonts() -> std::sync::MutexGuard<'static, ()> {
    static FONTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    FONTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the tests that run every command with `{}` run command `id`. `plugin.clearCache` is
/// left out: without an id it empties the cache of every plug-in installed in the process, which
/// includes the caches that the plug-in storage tests check while they run.
/// `tests/plugin_clear_cache.rs` in vectorcraft-engine runs it with `{}` in a test binary of its own.
/// So is `text.rescanFonts`: a document of any session in the process gets a new revision when its
/// type is next measured after it, and the tests that run beside it compare revisions. Tests of its
/// own run it with `{}`, each in a process of its own.
pub fn runs_with_empty_params(id: &str) -> bool {
    !["plugin.clearCache", "text.rescanFonts"].contains(&id)
}

/// The active document's selected ruler guides, by their `guide.list` indexes.
pub fn selected_guides(s: &Session) -> Vec<usize> {
    let st = s.doc().unwrap();
    vectorcraft_engine::cmd::guide_indexes(&st.doc, &st.selection.guides)
}

/// The active document's key guide, by its `guide.list` index.
pub fn key_guide(s: &Session) -> Option<usize> {
    let st = s.doc().unwrap();
    st.selection.key_guide.and_then(|k| vectorcraft_engine::cmd::guide_indexes(&st.doc, &[k]).first().copied())
}

/// Stop the clock of this thread's searches for the fonts next to a document, so a busy machine
/// doesn't cut them short.
pub fn stop_font_search_clock() {
    use vectorcraft_engine::cmd::documentfonts::{SearchClock, set_search_clock};
    set_search_clock(SearchClock::Fixed(std::time::Duration::ZERO));
}

/// A call to `cmd` with `p` that must fail with "`key` must be true or false".
pub fn not_a_switch(cmd: &str, p: serde_json::Value, key: &str) -> (String, serde_json::Value, String) {
    (cmd.to_string(), p, format!("`{key}` must be true or false"))
}

/// A call to `cmd` with `p` that must fail with "`key` must be a number, not <value>", the value
/// `p` gives for `key`.
pub fn not_a_number(cmd: &str, p: serde_json::Value, key: &str) -> (String, serde_json::Value, String) {
    let msg = format!("`{key}` must be a number, not {}", p[key]);
    (cmd.to_string(), p, msg)
}

/// The calls among `calls` (a command, its params and the error it must give) that do not fail
/// with that error, or that change the document or its history, as "command params".
pub fn not_refused(s: &mut Session, calls: &[(String, serde_json::Value, String)]) -> Vec<String> {
    calls
        .iter()
        .filter(|(cmd, p, want)| {
            let (before, h) = (s.doc().unwrap().doc.clone(), history(s));
            let r = s.execute(cmd, p);
            !(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want) && s.doc().unwrap().doc == before && history(s) == h)
        })
        .map(|(cmd, p, _)| format!("{cmd} {p}"))
        .collect()
}

/// Select `ids` with a move of them left to redo, and mark the document saved.
pub fn select_with_a_step_to_redo(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}
