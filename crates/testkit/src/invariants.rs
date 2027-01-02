//! Structural invariants for documents and sessions, and round-trip checks.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::Document;
use vectorcraft_engine::{ProcessInputs, Session};
pub use vectorcraft_testkit_core::invariants::*;

use crate::fixtures::StartDocument;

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
    s.active().map_or(Ok(()), |st| check_formats(&st.doc))
}

/// The round trips of `doc` through `.vectorcraft` and SVG.
fn check_formats(doc: &Document) -> Result<(), String> {
    check_native_roundtrip(doc)?;
    check_svg_roundtrip(doc)?;
    Ok(())
}

/// [`check_all`] for many calls that start with copies of the same document: the round trips of that
/// document run once, and again only when something outside it that they depend on has changed
/// ([`ProcessInputs`]). Every other document makes its round trips each time.
#[derive(Default)]
pub struct StartChecked {
    /// The fixture's document whose copy passed.
    passed: Option<(Arc<Document>, ProcessInputs)>,
    checks: usize,
}

impl StartChecked {
    /// How many documents made the round trips.
    pub fn checks(&self) -> usize {
        self.checks
    }

    /// [`check_all`] of `s`, which started a call with the document `start`.
    pub fn check_all(&mut self, s: &mut Session, start: Option<&StartDocument>) -> Result<(), String> {
        check_session(s)?;
        check_inspect(s)?;
        s.active().map_or(Ok(()), |st| self.check(&st.doc, start, ProcessInputs::now(), check_formats))
    }

    /// Run `check` on `doc`, unless it is the start document that passed it with the same `inputs`.
    fn check(
        &mut self,
        doc: &Arc<Document>,
        start: Option<&StartDocument>,
        inputs: ProcessInputs,
        check: impl FnOnce(&Document) -> Result<(), String>,
    ) -> Result<(), String> {
        let fixture = start.filter(|start| Arc::ptr_eq(&start.own, doc)).map(|start| &start.fixture);
        if fixture.is_some_and(|fixture| self.passed.as_ref().is_some_and(|(passed, at)| Arc::ptr_eq(passed, fixture) && *at == inputs)) {
            return Ok(());
        }
        self.checks += 1;
        check(doc)?;
        if let Some(fixture) = fixture {
            self.passed = Some((fixture.clone(), inputs));
        }
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fixture, FixtureStart, rect};

    /// `own` as the document that a call starts with, a copy of `fixture`.
    fn start_document(own: &Arc<Document>, fixture: &Arc<Document>) -> StartDocument {
        StartDocument { own: own.clone(), fixture: fixture.clone() }
    }

    /// Calls that leave the start document in place have it checked once. An edited document is
    /// checked each time, and the start document is not checked again after it.
    #[test]
    fn the_start_document_makes_its_round_trips_once() {
        let mut start = FixtureStart::new(Fixture::Single);
        let mut checked = StartChecked::default();
        let inputs = ProcessInputs::now();
        let mut ran = vec![];
        for edits in [false, false, true, true, false] {
            let mut s = start.session_at(inputs.clone());
            let document = start.document(&s);
            if edits {
                rect(&mut s, 1.0, 2.0, 3.0, 4.0);
            }
            let before = checked.checks();
            checked.check(&s.active().unwrap().doc, document.as_ref(), inputs.clone(), check_formats).unwrap();
            ran.push(checked.checks() > before);
        }
        assert_eq!(ran, [true, false, true, true, false]);
        assert_eq!(checked.checks(), 3);
    }

    /// A start document that fails fails for each call, and one that passed is checked again once
    /// what it depends on outside the document has changed.
    #[test]
    fn a_failure_is_not_kept_and_changed_inputs_check_again() {
        use vectorcraft_doc::stroke_geometry::{trims_inner_lobes, with_trim_inner_lobes};
        let s = Fixture::Single.session();
        let doc = &s.active().unwrap().doc;
        let now = ProcessInputs::now();
        let other = with_trim_inner_lobes(!trims_inner_lobes(), ProcessInputs::now);
        assert_ne!(now, other);
        let mut checked = StartChecked::default();
        let mut results = vec![];
        for (inputs, result) in [
            (&now, Err("broken".to_string())),
            (&now, Err("broken".to_string())),
            (&now, Ok(())),
            (&now, Err("not run".to_string())),
            (&other, Err("changed".to_string())),
        ] {
            results.push(checked.check(doc, Some(&start_document(doc, doc)), inputs.clone(), |_| result));
        }
        assert_eq!(results, [Err("broken".into()), Err("broken".into()), Ok(()), Ok(()), Err("changed".into())]);
    }

    /// A document that passed as the start of one call is checked in a call that started with another
    /// document, with none, or with a copy of a fixture that was built again.
    #[test]
    fn a_pass_counts_only_for_calls_that_start_with_that_document() {
        let (s, other) = (Fixture::Single.session(), Fixture::Single.session());
        let (doc, other) = (&s.active().unwrap().doc, &other.active().unwrap().doc);
        let inputs = ProcessInputs::now();
        let mut checked = StartChecked::default();
        let mut counts = vec![];
        for start in [Some((doc, doc)), Some((doc, doc)), None, Some((other, doc)), Some((doc, other)), Some((doc, other))] {
            let start = start.map(|(own, fixture)| start_document(own, fixture));
            checked.check(doc, start.as_ref(), inputs.clone(), |_| Ok(())).unwrap();
            counts.push(checked.checks());
        }
        assert_eq!(counts, [1, 1, 2, 3, 4, 4]);
    }
}
