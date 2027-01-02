//! The Layers panel's commands: rows at every depth (layers, sublayers, groups, objects) are
//! clickable, highlighted and targeted; their art is selected through the selection column; rows
//! move, copy and reparent with validation; and the panel menu's operations (merge, flatten,
//! release to layers, reverse, template, others/all) are single undo steps.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::*;

include!("support/layers.rs");

/// `layer.highlight`'s rule as a search of the highlighted rows for each id in `p`. The tests
/// compare the command with it.
fn highlight_by_search(st: &mut DocState, p: &Value) -> Value {
    let mut ids: Vec<NodeId> = p["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    ids.truncate(crate::cmd::layer::MAX_ROWS);
    let mode = p["mode"].as_str().unwrap_or("set");
    ids.retain(|id| st.doc.node(*id).is_some());
    let mut rows = st.highlighted_rows();
    if mode == "set" {
        rows.clear();
    }
    let mut last = None;
    for id in ids {
        if mode == "toggle" && rows.contains(&id) {
            rows.retain(|r| *r != id);
        } else if !rows.contains(&id) {
            rows.push(id);
            last = Some(id);
        }
    }
    if let Some(layer) = last.or(rows.last().copied()).and_then(|id| st.doc.layer_containing(id)) {
        st.active_layer = Some(layer);
    }
    st.layer_rows = rows;
    json!({ "rows": st.layer_rows.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// Two sessions with `n` squares on a layer and a sublayer after them, and the squares' ids.
fn highlight_pair(n: usize) -> (Session, Session, Vec<NodeId>, NodeId) {
    let make = || {
        let mut s = super::large_edits::session(n, super::large_edits::square);
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"name": "Sub"})));
        (s, sub)
    };
    let ((cmd, sub), (search, other)) = (make(), make());
    assert_eq!(sub, other);
    let squares = super::large_edits::layer(&cmd, 0).into_iter().filter(|i| *i != sub).collect();
    (cmd, search, squares, sub)
}

/// On 3,000 rows `layer.highlight` gives what [`highlight_by_search`] gives: the same rows in the
/// same order, the same current layer and the same returned rows, with repeated, unknown and
/// toggled ids, and when type is measured again before a call. The command itself gives the
/// document one new revision each time.
#[test]
fn layer_highlight_matches_a_search_of_the_rows_for_each_id() {
    let (mut cmd, mut search, sq, sub) = highlight_pair(3_000);
    let unknown = NodeId(u64::MAX);
    let steps = [
        highlight_params(sq[..2_000].iter().copied(), "set"),
        highlight_params(sq[1_000..].iter().copied().chain([sub, sq[0]]), "add"),
        highlight_params([sq[5], sq[5], sub, sq[2_999], unknown, sub, sub], "toggle"),
        highlight_params(sq[500..520].iter().chain(&sq[510..515]).copied(), "toggle"),
        highlight_params(sq.iter().rev().step_by(7).copied(), "add"),
        highlight_params(sq.iter().step_by(3).copied().chain([sub]), "toggle"),
        highlight_params(Vec::new(), "add"),
        highlight_params(sq.iter().rev().step_by(2).chain(&sq[..10]).copied(), "set"),
        highlight_params(Vec::new(), "set"),
    ];
    for (i, p) in steps.iter().enumerate() {
        if i == 4 {
            // Not measured yet: as after a font change, type is measured before the next command.
            cmd.doc().unwrap().doc.type_measured.set(0);
        }
        // The revisions the command itself gives: measuring type before it gives one too.
        let mut revisions = 0;
        let highlight = |s: &mut Session, spec: &CommandSpec, p: &Value| -> Result<Value> {
            assert_ne!(s.doc()?.doc.type_measured.get(), 0, "type is measured before the command");
            let before = s.doc()?.revision;
            let r = crate::cmd::run_spec(s, spec, p)?;
            revisions = s.doc()?.revision - before;
            Ok(r)
        };
        let r = cmd.execute_with("layer.highlight", p, highlight).unwrap();
        let expected = highlight_by_search(search.doc_mut().unwrap(), p);
        let (a, b) = (cmd.doc().unwrap(), search.doc().unwrap());
        assert_eq!(r, expected, "{}", p["mode"]);
        assert_eq!((&a.layer_rows, a.active_layer), (&b.layer_rows, b.active_layer), "{}", p["mode"]);
        assert_eq!(revisions, 1, "{}", p["mode"]);
    }
}

/// Time `layer.highlight` against [`highlight_by_search`] on one layer of 20,000 paths: `set` of
/// all of them, `add` of 10,000 already highlighted and `toggle` of one, 7 runs each, both checked
/// to give the same rows and current layer.
/// Run with `cargo test --release -p vectorcraft-engine --lib layer_highlight_timing -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn layer_highlight_timing() {
    let (mut cmd, mut search, sq, _) = highlight_pair(20_000);
    let steps = [
        ("set of 20,000", highlight_params(sq.iter().copied(), "set")),
        ("add of 10,000", highlight_params(sq[5_000..15_000].iter().copied(), "add")),
        ("toggle of 1", highlight_params([sq[10_000]], "toggle")),
    ];
    let mut ms = vec![(Vec::new(), Vec::new()); steps.len()];
    for run_no in 0..7 {
        for (i, (_, p)) in steps.iter().enumerate() {
            let mut time_cmd = || {
                let start = std::time::Instant::now();
                let r = cmd.execute("layer.highlight", p).unwrap();
                (start.elapsed().as_secs_f64() * 1000.0, r)
            };
            let mut time_search = || {
                let start = std::time::Instant::now();
                let r = highlight_by_search(search.doc_mut().unwrap(), p);
                (start.elapsed().as_secs_f64() * 1000.0, r)
            };
            // Alternate which goes first.
            let ((tc, rc), (ts, rs)) = if run_no % 2 == 0 {
                let c = time_cmd();
                (c, time_search())
            } else {
                let s = time_search();
                (time_cmd(), s)
            };
            assert_eq!(rc, rs);
            let (a, b) = (cmd.doc().unwrap(), search.doc().unwrap());
            assert_eq!((&a.layer_rows, a.active_layer), (&b.layer_rows, b.active_layer));
            ms[i].0.push(ts);
            ms[i].1.push(tc);
        }
    }
    let median = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    for ((name, _), (search_ms, cmd_ms)) in steps.iter().zip(&ms) {
        println!(
            "{name}: search {:.3} ms, command {:.3} ms (median of 7); search runs {search_ms:.3?}, command runs {cmd_ms:.3?}",
            median(search_ms),
            median(cmd_ms)
        );
    }
}
