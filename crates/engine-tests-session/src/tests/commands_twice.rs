//! Each command run twice with the same parameters, which come from its params text
//! ([`vectorcraft_testkit::examples`]). A run that leaves the document as it was records no undo step and keeps the step
//! that Redo brings back, and a second run does not move numbers by a rounding error.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::{CommandSpec, Session, command_specs};
use vectorcraft_testkit::examples::described_params;
use vectorcraft_testkit::fixtures::{Fixture, exec, select, top_level_ids};
use vectorcraft_testkit::invariants::doc_json;

use super::history_document::steps;

/// The commands that the tests do not run, by how their IDs begin, and why.
const LEFT_OUT: &[(&str, &[&str])] = &[
    ("they work on the undo steps themselves", &["edit.undo", "edit.redo", "edit.clearHistory", "edit.newDocumentFromState", "history."]),
    ("they run other commands", &["command.batch", "action.batch", "actionStudio.", "script.", "plugin."]),
    (
        "they read or write files",
        &[
            "file.",
            "document.open",
            "document.save",
            "document.export",
            "document.installFont",
            "document.removeInstalledFont",
            "print.",
            "links.goTo",
            "links.findFiles",
            "proof.installPack",
            "proof.removePack",
            "text.addFontFiles",
            "text.findFontFiles",
            "text.rescanFonts",
            "text.useDocumentFonts",
            "addon.document.batchTraceFolder",
            "cut.export",
        ],
    ),
    ("they change which document is open or whether it is saved", &["document.activate", "document.move", "document.setSaved"]),
    (
        "they use the network, a device or another program",
        &["help.", "material.source.", "conceptVector.", "addon.image.removeBackground", "cut.machines"],
    ),
    ("they read every font of the computer", &["type.retype", "addon.type.fontSheet"]),
    ("it leaves a rest of less than 0.00001 pt at the end of a curve, which the next run divides again", &["addon.pathtools.divideDashes"]),
];

/// Commands that take a tenth of a second or more on the small document. They run with the first two of their parameter
/// objects only: the empty one and the one with the values that they need.
const SLOW: &[&str] = &["addon.pathtools.parallelOffset", "document.serialize", "library.add", "object.vectorHalftone"];

/// A difference between two numbers that is smaller than this comes from rounding.
const ROUNDING: f64 = 1e-5;

/// What a run did.
enum Run {
    /// It left the document as it was, or was refused.
    Unchanged,
    /// It changed the document, which was this one before.
    Changed(Arc<Document>),
    /// It made another document active or closed this one.
    OtherDocument,
}

/// A session with the small document, in which the objects at the places `picked` from the bottom are selected, and their
/// IDs.
fn small_document(picked: &[usize]) -> (Session, Vec<u64>) {
    let mut s = Fixture::Multi.session();
    let objects = top_level_ids(&s.doc().unwrap().doc);
    let ids: Vec<NodeId> = picked.iter().map(|&place| objects[place]).collect();
    select(&mut s, &ids);
    (s, ids.iter().map(|id| id.0).collect())
}

/// Runs the command `id` while there is one step to redo, and adds to `faults` when it is refused or changes nothing and
/// does not leave the document and the steps as they were.
fn run_once(s: &mut Session, id: &str, params: &Value, faults: &mut Vec<String>) -> Run {
    exec(s, "artboard.rename", json!({"index": 0, "name": "Renamed"}));
    exec(s, "edit.undo", json!({}));
    let (uid, before, count) = (s.doc().unwrap().uid, s.doc().unwrap().doc.clone(), steps(s));
    assert_eq!(count.1, 1, "{id} {params}: the new name can be redone");
    let refused = s.execute(id, params).is_err();
    let Some(now) = s.active().filter(|st| st.uid == uid).map(|st| st.doc.clone()) else { return Run::OtherDocument };
    if *now != *before {
        if refused {
            faults.push(format!("{id} {params}: refused, but it changed the document"));
        }
        return Run::Changed(before);
    }
    if steps(s) != count {
        faults.push(format!("{id} {params}: changed nothing, but {count:?} undo and redo steps became {:?}", steps(s)));
    }
    Run::Unchanged
}

/// The greatest difference between the numbers of `a` and `b`, or `None` when they differ in anything else.
fn greatest_difference(a: &Value, b: &Value) -> Option<f64> {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => Some((a.as_f64()? - b.as_f64()?).abs()),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).try_fold(0.0, |most: f64, (a, b)| Some(most.max(greatest_difference(a, b)?)))
        }
        (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
            a.iter().try_fold(0.0, |most: f64, (key, a)| Some(most.max(greatest_difference(a, b.get(key)?)?)))
        }
        _ => (a == b).then_some(0.0),
    }
}

/// Runs `spec` with each of its parameter objects on the small document with the objects at `picked` selected, and again
/// with the same object after a run that changed the document. Returns whether a run did.
fn runs_again_on(spec: &CommandSpec, picked: &[usize], faults: &mut Vec<String>) -> bool {
    let (mut s, ids) = small_document(picked);
    let most = if SLOW.contains(&spec.id) { 2 } else { usize::MAX };
    let mut again = false;
    for params in described_params(spec, &ids).iter().take(most) {
        match run_once(&mut s, spec.id, params, faults) {
            Run::Unchanged => continue,
            Run::OtherDocument => {}
            Run::Changed(_) => {
                again = true;
                if let Run::Changed(before) = run_once(&mut s, spec.id, params, faults)
                    && let Some(moved) = greatest_difference(&doc_json(&before), &doc_json(&s.doc().unwrap().doc))
                    && moved < ROUNDING
                {
                    faults.push(format!("{} {params}: the second run moved numbers by {moved:e} at most and recorded a step", spec.id));
                }
            }
        }
        s = small_document(picked).0;
    }
    again
}

/// Runs the commands that `family` takes, each with the three shapes of the small document selected. One that edits and
/// has changed nothing there runs with the text selected as well, and then with the open path. At least `least` of the
/// commands have to change the document, so that they run again. Every command in `required` has to do so.
fn check_commands(least: usize, required: &[&str], family: impl Fn(&str) -> bool) {
    let left_out = |id: &str| LEFT_OUT.iter().any(|(_, starts)| starts.iter().any(|start| id.starts_with(start)));
    let (mut again, mut faults) = (0, vec![]);
    let mut missing = required.to_vec();
    for spec in command_specs().iter().filter(|spec| family(spec.id) && !left_out(spec.id)) {
        let selections: &[&[usize]] = if spec.journal { &[&[0, 1, 2], &[3], &[4]] } else { &[&[0, 1, 2]] };
        if selections.iter().any(|picked| runs_again_on(spec, picked, &mut faults)) {
            again += 1;
            missing.retain(|id| *id != spec.id);
        }
    }
    faults.extend(missing.into_iter().map(|id| format!("{id} did not change the document and was not run again")));
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
    assert!(again >= least, "only {again} commands changed the document");
}

#[test]
fn add_on_commands_run_again_record_only_changes() {
    check_commands(50, &[], |id| id.starts_with("addon."));
}

#[test]
fn object_commands_run_again_record_only_changes() {
    check_commands(60, &[], |id| id.starts_with("object."));
}

#[test]
fn text_commands_run_again_record_only_changes() {
    check_commands(19, &[], |id| id.starts_with("text.") || id.starts_with("type."));
}

#[test]
fn other_commands_run_again_record_only_changes() {
    check_commands(115, &["path.lineCut", "path.rectCut", "path.mirrorCut"], |id| {
        !["addon.", "object.", "text.", "type."].iter().any(|start| id.starts_with(start))
    });
}

/// Each entry of the two lists names a command of the app.
#[test]
fn the_commands_that_are_left_out_exist() {
    let starts = LEFT_OUT.iter().flat_map(|(_, starts)| starts.iter()).chain(SLOW);
    let unknown: Vec<&&str> = starts.filter(|start| !command_specs().iter().any(|spec| spec.id.starts_with(**start))).collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}
