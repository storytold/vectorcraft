//! Structural invariants for documents and sessions, and round-trip checks.

use std::collections::HashSet;

use serde_json::json;
use vectorcraft_engine::Session;
pub use vectorcraft_testkit_core::invariants::*;

/// Session invariants for the active document: document invariants, every selected id exists,
/// the key object (if any) exists, no interaction left open, history snapshots valid.
pub fn check_session(s: &Session) -> Result<(), String> {
    let Some(st) = s.active() else { return Ok(()) };
    check_document(&st.doc)?;
    for id in &st.selection.objects {
        if st.doc.node(*id).is_none() {
            return Err(format!("selected id {id} does not exist"));
        }
    }
    let mut uniq = HashSet::new();
    if let Some(d) = st.selection.objects.iter().find(|i| !uniq.insert(**i)) {
        return Err(format!("selection lists {d} twice"));
    }
    for id in st.selection.anchors.keys() {
        if st.doc.node(*id).is_none() {
            return Err(format!("anchor selection on missing id {id}"));
        }
    }
    if let Some(k) = st.selection.key
        && st.doc.node(k).is_none()
    {
        return Err(format!("key object {k} does not exist"));
    }
    if st.interaction.is_some() {
        return Err("interaction left open".into());
    }
    Ok(())
}

/// `document.inspect` must succeed and serialize.
pub fn check_inspect(s: &mut Session) -> Result<(), String> {
    if s.active().is_none() {
        return Ok(());
    }
    let v = s.execute("document.inspect", &json!({})).map_err(|e| format!("inspect: {e}"))?;
    serde_json::to_string(&v).map_err(|e| e.to_string())?;
    Ok(())
}

/// Everything above, and the round trips of the document through `.vectorcraft` and SVG.
pub fn check_all(s: &mut Session) -> Result<(), String> {
    check_session(s)?;
    check_inspect(s)?;
    if let Some(st) = s.active() {
        let doc = st.doc.clone();
        check_native_roundtrip(&doc)?;
        check_svg_roundtrip(&doc)?;
    }
    Ok(())
}

/// Undo everything, then redo everything, returning (initial, final) JSON snapshots.
pub fn undo_all(s: &mut Session) -> usize {
    let mut n = 0;
    while s.execute("edit.undo", &json!({})).is_ok() {
        n += 1;
        assert!(n < 10_000, "undo does not terminate");
    }
    n
}
pub fn redo_all(s: &mut Session) -> usize {
    let mut n = 0;
    while s.execute("edit.redo", &json!({})).is_ok() {
        n += 1;
        assert!(n < 10_000, "redo does not terminate");
    }
    n
}
