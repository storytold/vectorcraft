//! The split command modules (`cmd/{appearance,gradient,stroke,style,swatch}.rs`) and the shared
//! helpers in `cmd/mod.rs` (`leaf_targets`, `paint_targets`, `unique_name`).

use serde_json::json;

use crate::cmd::{leaf_targets, paint_targets, unique_name};
use crate::*;

include!("support/cmdsplit.rs");

fn id_of(v: &serde_json::Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

#[test]
fn unique_name_appends_the_first_free_number() {
    let taken = ["A", "A 2", "A 3"];
    assert_eq!(unique_name("B", |n| taken.contains(&n)), "B");
    assert_eq!(unique_name("A", |n| taken.contains(&n)), "A 4");
    assert_eq!(unique_name("A 2", |n| taken.contains(&n)), "A 2 2");
}

#[test]
fn unique_name_from_counts_on_for_a_run_of_one_name() {
    let mut taken = vec!["A".to_string(), "a 3".to_string()];
    let mut next = std::collections::HashMap::new();
    for want in ["A 2", "A 4", "A 5"] {
        let is_taken = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
        let n = crate::cmd::unique_name_from("A", &mut next, str::to_ascii_lowercase, is_taken);
        assert_eq!(n, want);
        taken.push(n);
    }
    assert_eq!(crate::cmd::unique_name_from("B", &mut next, str::to_ascii_lowercase, |_| false), "B");
}

/// Two names that the list tells apart have numbers of their own, and those it doesn't share them.
#[test]
fn unique_name_from_counts_names_together_as_the_list_compares_them() {
    use std::cell::Cell;

    let numbered = |fold: fn(&str) -> String| {
        let mut taken: Vec<String> = vec![];
        let mut checks = vec![];
        let mut next = std::collections::HashMap::new();
        for base in ["É", "É", "é", "é"] {
            let calls = Cell::new(0);
            let name = crate::cmd::unique_name_from(base, &mut next, fold, |n| {
                calls.set(calls.get() + 1);
                taken.iter().any(|t| fold(t) == fold(n))
            });
            taken.push(name);
            checks.push(calls.get());
        }
        (taken, checks)
    };
    let (names, checks) = numbered(str::to_ascii_lowercase);
    assert_eq!(names, ["É", "É 2", "é", "é 2"]);
    assert_eq!(checks, [1, 2, 1, 2]);
    let (names, checks) = numbered(str::to_lowercase);
    assert_eq!(names, ["É", "É 2", "é 3", "é 4"]);
    assert_eq!(checks, [1, 2, 2, 2]);
}

#[test]
fn a_presets_file_with_too_many_presets_is_refused() {
    let mut s = Session::new();
    let presets: Vec<_> = (0..=crate::cmd::MAX_IMPORTED_PRESETS).map(|_| serde_json::json!({"name": "P"})).collect();
    let file = serde_json::json!({"format": crate::cmd::printpresets::PRESET_FORMAT, "presets": presets}).to_string();
    let e = s.execute("print.presets.import", &serde_json::json!({"data": file})).unwrap_err().to_string();
    assert!(e.contains("over"), "{e}");
}

#[test]
fn leaf_targets_expand_groups_and_stop_at_compound_paths() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 30.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(leaf_targets(&s, &[g]).unwrap(), vec![a, b]);
    let (c, d) = (rect(&mut s, 60.0), rect(&mut s, 90.0));
    s.execute("select.set", &json!({"ids": [c.0, d.0]})).unwrap();
    let comp = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    assert_eq!(leaf_targets(&s, &[comp]).unwrap(), vec![comp]);
    // A member stands for its compound path, listed once (#3692).
    let members: Vec<NodeId> = s.doc().unwrap().doc.node(comp).unwrap().children().into_iter().flatten().map(|m| m.id).collect();
    assert_eq!(members.len(), 2);
    assert_eq!(leaf_targets(&s, &[members[0]]).unwrap(), vec![comp]);
    assert_eq!(leaf_targets(&s, &[members[0], comp, members[1]]).unwrap(), vec![comp]);
    assert_eq!(leaf_targets(&s, &[members[1], members[0]]).unwrap(), vec![comp]);
    // `paint_targets` reads `ids`, then `id`, then the selection.
    assert_eq!(paint_targets(&s, &json!({"ids": [g.0]})).unwrap(), vec![a, b]);
    assert_eq!(paint_targets(&s, &json!({"id": comp.0})).unwrap(), vec![comp]);
    s.execute("select.set", &json!({"ids": [g.0, comp.0]})).unwrap();
    assert_eq!(paint_targets(&s, &json!({})).unwrap(), vec![a, b, comp]);
}
