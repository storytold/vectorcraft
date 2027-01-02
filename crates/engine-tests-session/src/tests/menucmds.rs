//! Menu long-tail commands (Object/Edit/Select/Type/View/File), driven through `Session::execute`.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ColorMode, LiveShape, Node, NodeKind, TextKind};

use crate::tests_large_edits::{layer, run_soon, square, undo_gives_back};
use crate::*;

pub(crate) use vectorcraft_engine_test_support::menucmds::{place_undecodable_png, warns_undecoded};

include!("../../../engine/src/tests/support/menucmds.rs");

fn text(s: &mut Session, t: &str) -> NodeId {
    id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": t})).unwrap())
}

fn fill(s: &mut Session, id: NodeId, hex: &str) {
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": hex})).unwrap();
}

fn fill_of(s: &Session, id: NodeId) -> Color {
    node(s, id).appearance.fill_paint().color().unwrap()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// `cmd` with `p` fails with the error for `key`, which `p` gives as something other than a number.
fn refuses_non_number(s: &mut Session, cmd: &str, p: &Value, key: &str) {
    let r = s.execute(cmd, p);
    let want = format!("`{key}` must be a number, not {}", p[key]);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
}

/// `cmd` with `p` fails with the error for `key`, which `p` gives as something other than true or false.
fn refuses_non_boolean(s: &mut Session, cmd: &str, p: &Value, key: &str) {
    let r = s.execute(cmd, p);
    let want = format!("`{key}` must be true or false");
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
}

// ---------- Object → Lock / Hide ----------

#[test]
fn lock_all_artwork_above_only_overlapping_objects_above() {
    let mut s = session();
    let below = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let over = rect(&mut s, 30.0, 30.0, 50.0, 50.0);
    let far = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    let r = s.execute("object.lock.above", &json!({})).unwrap();
    assert_eq!(r["count"], 1);
    assert!(node(&s, over).locked);
    assert!(!node(&s, below).locked && !node(&s, far).locked && !node(&s, a).locked);
    assert_eq!(undo_len(&s), n + 1);
}

#[test]
fn hide_all_artwork_above() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let over = rect(&mut s, 30.0, 30.0, 50.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.hide.above", &json!({})).unwrap();
    assert!(!node(&s, over).visible);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, over).visible);
}

fn key(s: &Session) -> Option<NodeId> {
    s.doc().unwrap().selection.key
}

/// Lock › All Artwork Above deselects the selected objects it locks: here the key object, in a
/// group above the other selected object. Undo selects it again as the key object.
#[test]
fn lock_all_artwork_above_deselects_the_objects_it_locks() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    sel(&mut s, &[b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[a, b]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    s.execute("object.lock.above", &json!({})).unwrap();
    assert!(node(&s, g).locked);
    assert_eq!((selected(&s), key(&s)), (vec![a], None));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!node(&s, g).locked);
    assert_eq!((selected(&s), key(&s)), (vec![a, b], Some(b)));
}

/// Hide › All Artwork Above deselects the selected objects it hides (here one in a sublayer above)
/// and selected objects that were hidden before. The one object left can't be the key object, so
/// the key goes too; undo brings both back.
#[test]
fn hide_all_artwork_above_deselects_the_objects_it_hides() {
    let mut s = session();
    let hidden = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
    s.execute("layer.setProps", &json!({"id": hidden.0, "visible": false})).unwrap();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let sub = id_of(&s.execute("layer.newSublayer", &json!({})).unwrap());
    let b = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    sel(&mut s, &[hidden, a, b]);
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    s.execute("object.hide.above", &json!({})).unwrap();
    assert!(!node(&s, sub).visible);
    assert_eq!((selected(&s), key(&s)), (vec![a], None));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((selected(&s), key(&s)), (vec![hidden, a, b], Some(a)));
}

/// Lock › All Artwork Above and Hide › All Artwork Above take each object that overlaps a selected
/// object below it in the same layer, once, whether it is locked or hidden already or not. An object
/// that overlaps only a selected object above it, the group around a selected object, the selected
/// objects and an object that lies over a selected object of another layer stay as they are.
#[test]
fn lock_and_hide_all_artwork_above_take_what_overlaps_a_selected_object_below_in_its_layer() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    // `b` overlaps only `c`, which lies above it.
    let b = rect(&mut s, 250.0, 0.0, 100.0, 100.0);
    let c = rect(&mut s, 90.0, 0.0, 200.0, 100.0);
    // `d` overlaps `a`, `e` overlaps `c`, `f` overlaps both, `g` overlaps neither, and `k` overlaps `a` and is locked.
    let d = rect(&mut s, 20.0, 50.0, 30.0, 30.0);
    let e = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
    let f = rect(&mut s, 60.0, 10.0, 50.0, 20.0);
    let g = rect(&mut s, 500.0, 500.0, 20.0, 20.0);
    let k = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": k.0, "locked": true})).unwrap();
    // `m` is in a group, and `n` overlaps it.
    let m = rect(&mut s, 800.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[m]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let n = rect(&mut s, 820.0, 20.0, 50.0, 50.0);
    // In another layer, `h` lies where `a` lies, and `j` overlaps `i`.
    s.execute("layer.new", &json!({})).unwrap();
    let h = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let i = rect(&mut s, 600.0, 0.0, 100.0, 100.0);
    let j = rect(&mut s, 650.0, 50.0, 100.0, 100.0);
    let (taken, kept) = ([d, e, f, k, n, j], [a, b, c, g, group, m, h, i]);
    for (cmd, lock) in [("object.lock.above", true), ("object.hide.above", false)] {
        let done = |s: &Session, id: NodeId| if lock { node(s, id).locked } else { !node(s, id).visible };
        sel(&mut s, &[a, c, m, i]);
        let steps = undo_len(&s);
        assert_eq!(s.execute(cmd, &json!({})).unwrap(), json!({"count": 6}), "{cmd}");
        // test-lint: allow all-unguarded `taken` is an array of six ids
        assert!(taken.iter().all(|id| done(&s, *id)), "{cmd}");
        assert!(!kept.iter().any(|id| done(&s, *id)), "{cmd}");
        assert_eq!((undo_len(&s), selected(&s)), (steps + 1, vec![a, c, m, i]), "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A session with 1,000 tiles of 100 x 200 pt in rows of 40 under the 50,000 squares of [`square`],
/// 50 on each tile, all of it selected; and the ids of the tiles and of the squares.
fn tiles_under_squares() -> (Session, Vec<NodeId>, Vec<NodeId>) {
    let tile = |t: usize| {
        let (x, y) = ((t % 40) as f64 * 100.0, (t / 40) as f64 * 200.0);
        Rect::new(x, y, x + 100.0, y + 200.0)
    };
    let s = crate::tests_large_edits::session(51_000, |d, k| {
        if k < 1000 { Node::path(d.alloc_id(), shapes::rectangle(tile(k)), Appearance::default_art()) } else { square(d, k - 1000) }
    });
    let mut tiles = layer(&s, 0);
    let squares = tiles.split_off(1000);
    (s, tiles, squares)
}

/// With 1,000 tiles selected under 50,000 squares, Lock › All Artwork Above locks every square in one
/// undo step and Hide › All Artwork Above hides every square, each in a few walks of the tree, and
/// the tiles stay selected.
#[test]
fn lock_and_hide_all_artwork_above_1000_tiles_under_50000_objects_take_few_tree_walks() {
    let (mut s, tiles, squares) = tiles_under_squares();
    assert_eq!(tiles.len(), 1000);
    assert_eq!(squares.len(), 50_000);
    sel(&mut s, &tiles);
    let before = s.doc().unwrap().doc.clone();
    let (mut s, r) = run_soon(s, "object.lock.above", json!({}));
    assert_eq!(r, json!({"count": 50_000}));
    let d = &s.doc().unwrap().doc;
    assert!(squares.iter().all(|id| d.node(*id).is_some_and(|n| n.locked)), "every square is locked");
    assert!(tiles.iter().all(|id| d.node(*id).is_some_and(|n| !n.locked)), "no tile is locked");
    assert!(selected(&s) == tiles, "the tiles stay selected");
    undo_gives_back(&mut s, &before);
    let (s, r) = run_soon(s, "object.hide.above", json!({}));
    assert_eq!(r, json!({"count": 50_000}));
    let d = &s.doc().unwrap().doc;
    assert!(squares.iter().all(|id| d.node(*id).is_some_and(|n| !n.visible)), "every square is hidden");
    assert!(tiles.iter().all(|id| d.node(*id).is_some_and(|n| n.visible)), "no tile is hidden");
    assert!(selected(&s) == tiles, "the tiles stay selected");
}

/// With all 51,000 objects of [`tiles_under_squares`] selected, Lock › All Artwork Above and Hide ›
/// All Artwork Above each find nothing to lock or hide in a few walks of the tree and record no undo
/// step.
#[test]
fn lock_and_hide_all_artwork_above_with_51000_objects_selected_take_few_tree_walks() {
    let (s, tiles, squares) = tiles_under_squares();
    let (steps, all) = (undo_len(&s), [tiles, squares].concat());
    assert!(selected(&s) == all, "everything is selected");
    let (s, r) = run_soon(s, "object.lock.above", json!({}));
    assert_eq!(r, json!({"count": 0}));
    let (s, r) = run_soon(s, "object.hide.above", json!({}));
    assert_eq!(r, json!({"count": 0}));
    assert_eq!(undo_len(&s), steps);
    assert!(selected(&s) == all, "everything stays selected");
}

#[test]
fn lock_and_hide_other_layers() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let l2 = id_of(&s.execute("layer.new", &json!({})).unwrap_or(json!({"id": 0})));
    let l1 = s.doc().unwrap().doc.layers[0].id;
    assert_ne!(l1, l2);
    sel(&mut s, &[a]);
    s.execute("object.lock.otherLayers", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(l2).unwrap().locked);
    assert!(!d.node(l1).unwrap().locked);
    s.execute("object.hide.otherLayers", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.node(l2).unwrap().visible);
}

/// Whether `id` is visible and whether it is locked.
fn shown_and_locked(s: &Session, id: NodeId) -> (bool, bool) {
    let n = node(s, id);
    (n.visible, n.locked)
}

/// Check command enablement, targets, selection and history inside an isolated group.
fn check_group_isolation_command(command: &str, lock: bool, a_changed: bool, b_changed: bool) {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let out = rect(&mut s, 30.0, 30.0, 100.0, 100.0);
    let l2 = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let p = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[out]);
    assert!(!find_command(command).unwrap().info(&s).enabled, "{command}: outside selection");
    sel(&mut s, &[a]);
    assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
    let before = history(&s).0;
    s.execute(command, &json!({})).unwrap();
    let changed = |s: &Session, id| if lock { node(s, id).locked } else { !node(s, id).visible };
    assert_eq!(changed(&s, a), a_changed, "{command}: A");
    assert_eq!(changed(&s, b), b_changed, "{command}: B");
    assert!(!changed(&s, out) && !changed(&s, p) && !changed(&s, l2), "{command}: outside");
    assert_eq!(selected(&s), if a_changed { vec![] } else { vec![a] }, "{command}: selection");
    let steps = usize::from(a_changed || b_changed);
    assert_eq!(history(&s).0, before + steps, "{command}: history");
    if steps != 0 {
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!changed(&s, a) && !changed(&s, b), "{command}: undo");
        assert_eq!(selected(&s), [a], "{command}: undo selection");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!((changed(&s, a), changed(&s, b)), (a_changed, b_changed), "{command}: redo");
        assert_eq!(selected(&s), if a_changed { vec![] } else { vec![a] }, "{command}: redo selection");
    }
    if !a_changed && b_changed {
        let restore = if lock { "object.unlockAll" } else { "object.showAll" };
        let params = if lock { json!({"id": out.0, "locked": true}) } else { json!({"id": out.0, "visible": false}) };
        s.execute("layer.setProps", &params).unwrap();
        assert_eq!(s.execute(restore, &json!({})).unwrap(), json!({"count": 1}));
        assert!(!changed(&s, b) && changed(&s, out), "{command}: scoped restore");
    }
}

/// Generate the focused group isolation checks for each Lock and Hide command.
macro_rules! group_isolation_command_test {
    ($name:ident, $command:literal, $lock:literal, $a:literal, $b:literal) => {
        #[doc = concat!("Checks ", $command, " targets and history in group isolation.")]
        #[test]
        fn $name() {
            check_group_isolation_command($command, $lock, $a, $b);
        }
    };
}

group_isolation_command_test!(lock_selection_in_group_isolation, "object.lock", true, true, false);
group_isolation_command_test!(lock_above_in_group_isolation, "object.lock.above", true, true, true);
group_isolation_command_test!(lock_other_layers_in_group_isolation, "object.lock.otherLayers", true, false, false);
group_isolation_command_test!(lock_unselected_in_group_isolation, "object.lock.unselected", true, false, true);
group_isolation_command_test!(hide_selection_in_group_isolation, "object.hide", false, true, false);
group_isolation_command_test!(hide_above_in_group_isolation, "object.hide.above", false, true, true);
group_isolation_command_test!(hide_other_layers_in_group_isolation, "object.hide.otherLayers", false, false, false);
group_isolation_command_test!(hide_unselected_in_group_isolation, "object.hide.unselected", false, false, true);

/// Lock › Selection, Hide › Selection and All Artwork Above change only the selected path inside
/// an isolated compound path, with the other path below it.
#[test]
fn lock_and_hide_selection_in_isolated_compound_path() {
    for command in ["object.lock", "object.hide", "object.lock.above", "object.hide.above"] {
        let mut s = session();
        let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let hole = rect(&mut s, 20.0, 20.0, 20.0, 20.0);
        sel(&mut s, &[outer, hole]);
        let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        let outside = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
        s.execute("object.isolate", &json!({"id": compound.0})).unwrap();
        sel(&mut s, &[hole]);
        assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
        let before = history(&s).0;
        let want = if command.ends_with(".above") { json!({"count": 1}) } else { serde_json::Value::Null };
        assert_eq!(s.execute(command, &json!({})).unwrap(), want, "{command}");
        assert_eq!(history(&s).0, before + 1, "{command}");
        assert_eq!(selected(&s), [], "{command}");
        let expected = if command.starts_with("object.lock") { (true, true) } else { (false, false) };
        assert_eq!(shown_and_locked(&s, hole), expected, "{command}");
        for id in [outer, compound, outside] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: {id:?}");
        }
    }
}

/// Lock › Selection, Hide › Selection and All Artwork Above change the whole compound path when
/// one of its paths is selected inside an isolated group that holds it.
#[test]
fn lock_and_hide_a_compound_path_member_in_an_isolated_group() {
    for command in ["object.lock", "object.hide", "object.lock.above", "object.hide.above"] {
        let mut s = session();
        let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let hole = rect(&mut s, 20.0, 20.0, 20.0, 20.0);
        sel(&mut s, &[outer, hole]);
        let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        let b = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
        sel(&mut s, &[compound, b]);
        let g = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("object.isolate", &json!({"id": g.0})).unwrap();
        sel(&mut s, &[hole]);
        assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
        let before = history(&s).0;
        s.execute(command, &json!({})).unwrap();
        assert_eq!(history(&s).0, before + 1, "{command}");
        assert_eq!(selected(&s), [], "{command}");
        let expected = if command.starts_with("object.lock") { (true, true) } else { (false, false) };
        assert_eq!(shown_and_locked(&s, compound), expected, "{command}");
        for id in [outer, hole, b, g] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: {id:?}");
        }
    }
}

/// Check that restore commands affect only isolated art and preserve undo and selection.
fn check_restore_in_group_isolation(change: &str, restore: &str, lock: bool) {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let out = rect(&mut s, 30.0, 30.0, 100.0, 100.0);
    let l2 = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let p = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for id in [out, p] {
        let params = if lock { json!({"id": id.0, "locked": true}) } else { json!({"id": id.0, "visible": false}) };
        s.execute("layer.setProps", &params).unwrap();
    }
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[a]);
    s.execute(change, &json!({})).unwrap();
    assert!(selected(&s).is_empty());
    assert!(find_command(restore).unwrap().info(&s).enabled);
    let before = history(&s).0;
    assert_eq!(s.execute(restore, &json!({})).unwrap(), json!({"count": 1}));
    assert_eq!(history(&s).0, before + 1);
    assert_eq!(selected(&s), [a]);
    let changed = |s: &Session, id| if lock { node(s, id).locked } else { !node(s, id).visible };
    assert!(!changed(&s, a) && !changed(&s, b));
    assert!(changed(&s, out) && changed(&s, p));
    let no_op = history(&s).0;
    assert_eq!(s.execute(restore, &json!({})).unwrap(), json!({"count": 0}));
    assert_eq!(history(&s).0, no_op);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(changed(&s, a));
    assert!(selected(&s).is_empty());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(!changed(&s, a) && changed(&s, out) && changed(&s, p) && !changed(&s, l2));
    assert_eq!(selected(&s), [a]);
}

/// Unlock All restores locked art inside the group after Lock Selection clears selection.
#[test]
fn unlock_all_in_group_isolation_without_selection() {
    check_restore_in_group_isolation("object.lock", "object.unlockAll", true);
}

/// Show All restores hidden art inside the group after Hide Selection clears selection.
#[test]
fn show_all_in_group_isolation_without_selection() {
    check_restore_in_group_isolation("object.hide", "object.showAll", false);
}

/// With `scope: "group"`, Unlock All and Show All in an isolated compound path inside a group
/// change only the compound path's paths, not the group's other objects or a group outside it
/// that holds a selected object.
#[test]
fn group_scope_restore_stays_inside_isolated_compound_path() {
    for (restore, lock) in [("object.unlockAll", true), ("object.showAll", false)] {
        let mut s = session();
        let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let hole = rect(&mut s, 20.0, 20.0, 20.0, 20.0);
        sel(&mut s, &[outer, hole]);
        let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        let sibling = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
        sel(&mut s, &[compound, sibling]);
        s.execute("object.group", &json!({})).unwrap();
        let away = rect(&mut s, 300.0, 0.0, 20.0, 20.0);
        let away_mate = rect(&mut s, 350.0, 0.0, 20.0, 20.0);
        sel(&mut s, &[away, away_mate]);
        s.execute("object.group", &json!({})).unwrap();
        for id in [hole, sibling, away_mate] {
            let params = if lock { json!({"id": id.0, "locked": true}) } else { json!({"id": id.0, "visible": false}) };
            s.execute("layer.setProps", &params).unwrap();
        }
        s.execute("object.isolate", &json!({"id": compound.0})).unwrap();
        let changed = |s: &Session, id| if lock { node(s, id).locked } else { !node(s, id).visible };
        sel(&mut s, &[away]);
        assert_eq!(s.execute(restore, &json!({"scope": "group"})).unwrap(), json!({"count": 0}), "{restore}: outside selection");
        assert!(changed(&s, away_mate) && changed(&s, hole) && changed(&s, sibling), "{restore}: outside selection");
        sel(&mut s, &[outer]);
        assert_eq!(s.execute(restore, &json!({"scope": "group"})).unwrap(), json!({"count": 1}), "{restore}");
        assert!(!changed(&s, hole), "{restore}: hole");
        assert!(changed(&s, sibling) && changed(&s, away_mate), "{restore}: outside");
        assert_eq!(selected(&s), [hole], "{restore}: selection");
    }
}

/// Lock › Selection, Hide › Selection and All Artwork Above, with the isolated group and one of
/// its members both selected, change the member.
#[test]
fn lock_and_hide_with_the_isolated_group_selected_change_its_member() {
    for command in ["object.lock", "object.hide", "object.lock.above", "object.hide.above"] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        sel(&mut s, &[a, b]);
        let g = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("object.isolate", &json!({"id": g.0})).unwrap();
        sel(&mut s, &[g, a]);
        assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
        let before = history(&s).0;
        let want = if command.ends_with(".above") { json!({"count": 1}) } else { serde_json::Value::Null };
        assert_eq!(s.execute(command, &json!({})).unwrap(), want, "{command}");
        assert_eq!(history(&s).0, before + 1, "{command}");
        let expected = if command.starts_with("object.lock") { (true, true) } else { (false, false) };
        assert_eq!(shown_and_locked(&s, a), expected, "{command}: A");
        for id in [b, g] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: {id:?}");
        }
    }
}

/// Lock and Hide Unselected with the isolated group and one of its members selected change only its other members.
#[test]
fn lock_and_hide_unselected_with_the_isolated_group_selected_keep_its_member() {
    for command in ["object.lock.unselected", "object.hide.unselected"] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        sel(&mut s, &[a, b]);
        let g = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("object.isolate", &json!({"id": g.0})).unwrap();
        sel(&mut s, &[g, a]);
        assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
        assert_eq!(s.execute(command, &json!({})).unwrap(), json!({"count": 1}), "{command}");
        let changed = if command == "object.lock.unselected" { (true, true) } else { (false, false) };
        assert_eq!(shown_and_locked(&s, b), changed, "{command}: B");
        for id in [a, g] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: {id:?}");
        }
    }
}

/// Lock and Hide Unselected with the isolated layer and one of its objects selected change the layer's other objects,
/// and a selected sublayer inside the isolated layer keeps its art.
#[test]
fn lock_and_hide_unselected_with_the_isolated_layer_selected_keep_its_object() {
    for command in ["object.lock.unselected", "object.hide.unselected"] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
        s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
        let c = rect(&mut s, 400.0, 0.0, 100.0, 100.0);
        s.execute("object.isolate", &json!({"id": layer.0})).unwrap();
        let changed = if command == "object.lock.unselected" { (true, true) } else { (false, false) };
        sel(&mut s, &[layer, a]);
        assert!(find_command(command).unwrap().info(&s).enabled, "{command}");
        assert_eq!(s.execute(command, &json!({})).unwrap(), json!({"count": 2}), "{command}");
        for id in [b, c] {
            assert_eq!(shown_and_locked(&s, id), changed, "{command}: {id:?}");
        }
        for id in [a, sub, layer] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: {id:?}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        sel(&mut s, &[layer, sub]);
        assert_eq!(s.execute(command, &json!({})).unwrap(), json!({"count": 2}), "{command}: sublayer");
        for id in [a, b] {
            assert_eq!(shown_and_locked(&s, id), changed, "{command}: sublayer, {id:?}");
        }
        for id in [c, sub, layer] {
            assert_eq!(shown_and_locked(&s, id), (true, false), "{command}: sublayer, {id:?}");
        }
    }
}

/// Pattern editing keeps Lock Selection and Unlock All available for its tile art.
#[test]
fn pattern_editing_keeps_lock_and_unlock_available() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let tile = selected(&s)[0];
    assert!(find_command("object.lock").unwrap().info(&s).enabled);
    s.execute("object.lock", &json!({})).unwrap();
    assert!(node(&s, tile).locked);
    assert!(find_command("object.unlockAll").unwrap().info(&s).enabled);
    s.execute("object.unlockAll", &json!({})).unwrap();
    assert!(!node(&s, tile).locked);
    assert_eq!(selected(&s), [tile]);
}

/// Opacity mask editing lets Lock and Hide Selection change mask art and restores it with Unlock All and Show All.
#[test]
fn opacity_mask_editing_keeps_lock_hide_and_restore_available() {
    let mut s = session();
    let artwork = rect(&mut s, 0.0, 0.0, 200.0, 200.0);
    let mask_source = rect(&mut s, 0.0, 0.0, 100.0, 200.0);
    sel(&mut s, &[artwork, mask_source]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    let mask = selected(&s)[0];
    for (change, restore) in [("object.lock", "object.unlockAll"), ("object.hide", "object.showAll")] {
        assert!(find_command(change).unwrap().info(&s).enabled, "{change}");
        s.execute(change, &json!({})).unwrap();
        assert!(selected(&s).is_empty(), "{change}");
        assert_eq!(shown_and_locked(&s, mask), if change == "object.lock" { (true, true) } else { (false, false) });
        assert!(find_command(restore).unwrap().info(&s).enabled, "{restore}");
        assert_eq!(s.execute(restore, &json!({})).unwrap(), json!({"count": 1}), "{restore}");
        assert_eq!(shown_and_locked(&s, mask), (true, false), "{restore}");
        assert_eq!(selected(&s), [mask], "{restore}");
    }
}

/// Other Layers changes nothing in an isolated layer or sublayer.
#[test]
fn other_layers_has_no_target_in_isolated_layers_or_sublayers() {
    for sublayer in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let root = if sublayer { id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap()) } else { layer };
        s.execute("layer.setCurrent", &json!({"id": root.0})).unwrap();
        let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let other = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
        s.execute("object.isolate", &json!({"id": root.0})).unwrap();
        sel(&mut s, &[a]);
        for command in ["object.lock.otherLayers", "object.hide.otherLayers"] {
            assert!(find_command(command).unwrap().info(&s).enabled);
            let before = history(&s).0;
            assert_eq!(s.execute(command, &json!({})).unwrap(), json!({"count": 0}));
            assert_eq!(history(&s).0, before);
            assert_eq!(selected(&s), [a]);
            assert_eq!(shown_and_locked(&s, other), (true, false));
        }
    }
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// Select `ids` with a move of them left to redo, and mark the document saved.
fn select_with_a_step_to_redo(s: &mut Session, ids: &[NodeId]) {
    sel(s, ids);
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}

/// Lock › All Artwork Above and Hide › All Artwork Above with no object above the selection, or with
/// every one locked (Lock) or hidden (Hide) already, and Lock › Other Layers and Hide › Other Layers
/// with no other layer, or with every one locked or hidden already, record no undo step: the step to
/// redo stays and the document stays unmodified. All Artwork Above still deselects a selected object
/// that is hidden.
#[test]
fn lock_and_hide_with_nothing_to_lock_or_hide_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let over = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    // Nothing is above `over`, and the document has one layer.
    select_with_a_step_to_redo(&mut s, &[over]);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    for c in ["object.lock.above", "object.hide.above", "object.lock.otherLayers", "object.hide.otherLayers"] {
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 0}), "{c}");
        assert_eq!(history(&s), before, "{c}");
        assert_eq!(selected(&s), [over], "{c}");
    }
    // Lock › All Artwork Above locks `over` above `a` in one undo step, and then it has nothing left
    // to lock. Hide › All Artwork Above then hides `over`, and then it has nothing left to hide.
    for c in ["object.lock.above", "object.hide.above"] {
        select_with_a_step_to_redo(&mut s, &[a]);
        let undo = history(&s).0;
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 1}), "{c}");
        assert_eq!(history(&s), (undo + 1, 0, true), "{c}");
        select_with_a_step_to_redo(&mut s, &[a]);
        let before = history(&s);
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 1}), "{c} again");
        assert_eq!(history(&s), before, "{c} again");
    }
    // A hidden object selected beside `a` is deselected, still without an undo step.
    let hidden = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
    s.execute("layer.setProps", &json!({"id": hidden.0, "visible": false})).unwrap();
    select_with_a_step_to_redo(&mut s, &[hidden, a]);
    let before = history(&s);
    assert_eq!(s.execute("object.hide.above", &json!({})).unwrap(), json!({"count": 1}));
    assert_eq!((history(&s), selected(&s)), (before, vec![a]));
    // Other Layers locks, then hides, a second layer in one undo step each, and then it has nothing
    // left to lock or hide.
    s.execute("layer.new", &json!({})).unwrap();
    for c in ["object.lock.otherLayers", "object.hide.otherLayers"] {
        select_with_a_step_to_redo(&mut s, &[a]);
        let undo = history(&s).0;
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 1}), "{c}");
        assert_eq!(history(&s), (undo + 1, 0, true), "{c}");
        select_with_a_step_to_redo(&mut s, &[a]);
        let before = history(&s);
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 1}), "{c} again");
        assert_eq!(history(&s), before, "{c} again");
    }
}

/// Hide › Unselected Artwork hides, in one undo step, each object that is not selected and holds no selected object:
/// here `b`, the member `n` of the group that holds the selected `m`, and `p` on another layer. The selected objects,
/// that group, the clip group that holds the selected `c2` with all its members, the compound path that holds the
/// selected `hole` with both paths, a guide under Lock Guides, a locked object, the art on a locked layer and an
/// object hidden before stay as they are, and so does the selection. Show All shows them again.
#[test]
fn hide_unselected_artwork_hides_every_object_that_is_not_selected() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let m = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let n = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[m, n]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let c1 = rect(&mut s, 80.0, 0.0, 10.0, 10.0);
    let c2 = rect(&mut s, 85.0, 5.0, 10.0, 10.0);
    let c3 = rect(&mut s, 80.0, 0.0, 30.0, 30.0);
    sel(&mut s, &[c1, c2, c3]);
    let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let outer = rect(&mut s, 0.0, 200.0, 100.0, 100.0);
    let hole = rect(&mut s, 40.0, 240.0, 20.0, 20.0);
    sel(&mut s, &[outer, hole]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let guide = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let k = rect(&mut s, 120.0, 0.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": k.0, "locked": true})).unwrap();
    let h = rect(&mut s, 140.0, 0.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": h.0, "visible": false})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    let p = rect(&mut s, 0.0, 100.0, 10.0, 10.0);
    let locked_layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let q = rect(&mut s, 20.0, 100.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": locked_layer.0, "locked": true})).unwrap();
    let shown = |s: &Session, ids: &[NodeId]| ids.iter().map(|id| node(s, *id).visible).collect::<Vec<_>>();
    sel(&mut s, &[a, m, c2, hole]);
    let steps = undo_len(&s);
    assert_eq!(s.execute("object.hide.unselected", &json!({})).unwrap(), json!({"count": 3}));
    assert_eq!(shown(&s, &[b, n, p, h]), [false; 4]);
    assert_eq!(shown(&s, &[a, m, g, c1, c2, c3, clip, compound, outer, hole, guide, k, q]), [true; 13]);
    assert!(node(&s, k).locked);
    assert_eq!((undo_len(&s), selected(&s)), (steps + 1, vec![a, m, c2, hole]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shown(&s, &[b, n, p]), [true; 3]);
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("object.showAll", &json!({})).unwrap();
    assert_eq!(shown(&s, &[b, n, p, h]), [true; 4]);
}

/// Hide › Unselected Artwork leaves the art on a locked artboard as it is, as Select All leaves it unselected.
#[test]
fn hide_unselected_artwork_leaves_the_art_on_a_locked_artboard() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0));
    let on_locked = rect(&mut s, 2050.0, 50.0, 10.0, 10.0);
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("object.hide.unselected", &json!({})).unwrap(), json!({"count": 1}));
    assert_eq!([a, b, on_locked].map(|id| node(&s, id).visible), [true, false, true]);
}

/// Hide Unselected affects only isolated art, keeps locked guides, records no step for a no-op, and
/// preserves a compound path that holds the selected path.
#[test]
fn hide_unselected_artwork_keeps_locked_guides_and_scopes_isolation() {
    let mut s = session();
    let guide = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let out = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let m = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let n = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[m, n]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let hide = |s: &mut Session| s.execute("object.hide.unselected", &json!({})).unwrap();
    let shown = |s: &Session, ids: &[NodeId]| ids.iter().map(|id| node(s, *id).visible).collect::<Vec<_>>();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    select_with_a_step_to_redo(&mut s, &[m]);
    let before = history(&s).0;
    assert!(find_command("object.hide.unselected").unwrap().info(&s).enabled);
    assert_eq!(hide(&mut s), json!({"count": 1}));
    assert_eq!(history(&s).0, before + 1);
    assert_eq!(shown(&s, &[m, n, out, guide]), [true, false, true, true]);
    assert_eq!(selected(&s), [m]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    sel(&mut s, &[m]);
    assert_eq!(hide(&mut s), json!({"count": 1}));
    assert_eq!(shown(&s, &[n, out, guide]), [false, false, true]);
    select_with_a_step_to_redo(&mut s, &[m]);
    let before = history(&s);
    assert_eq!(hide(&mut s), json!({"count": 0}));
    assert_eq!(history(&s), before);
    // With Lock Guides off, the guide path is hidden like other art.
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    sel(&mut s, &[m]);
    assert_eq!(hide(&mut s), json!({"count": 1}));
    assert_eq!(shown(&s, &[guide]), [false]);
    // The compound path and its paths stay visible when one path is selected.
    let outer = rect(&mut s, 0.0, 200.0, 100.0, 100.0);
    let hole = rect(&mut s, 40.0, 240.0, 20.0, 20.0);
    sel(&mut s, &[outer, hole]);
    let c = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    sel(&mut s, &[hole]);
    assert_eq!(hide(&mut s), json!({"count": 1}));
    assert_eq!(shown(&s, &[g, c, outer, hole]), [false, true, true, true]);
}

/// While Lock Guides is on, Hide › Unselected Artwork keeps a group that holds a guide path visible and hides its other
/// members one by one. With a layer selected, the objects on that layer stay visible and the rest are hidden.
#[test]
fn hide_unselected_artwork_keeps_groups_with_locked_guides_and_the_selected_layers_art() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let guide = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let x = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[guide, x]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let other = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let p = rect(&mut s, 0.0, 100.0, 10.0, 10.0);
    let hide = |s: &mut Session| s.execute("object.hide.unselected", &json!({})).unwrap();
    let shown = |s: &Session, ids: &[NodeId]| ids.iter().map(|id| node(s, *id).visible).collect::<Vec<_>>();
    sel(&mut s, &[a]);
    assert_eq!(hide(&mut s), json!({"count": 3}));
    assert_eq!(shown(&s, &[a, b, g, guide, x, p]), [true, false, true, true, false, false]);
    s.execute("object.showAll", &json!({})).unwrap();
    sel(&mut s, &[other]);
    assert_eq!(hide(&mut s), json!({"count": 3}));
    assert_eq!(shown(&s, &[a, b, g, guide, x, p]), [false, false, true, true, false, true]);
    assert_eq!(selected(&s), [other]);
}

/// While Lock Guides is on, Hide › Unselected Artwork keeps a group visible when it holds a guide path that is locked
/// itself, and hides the group's other members one by one.
#[test]
fn hide_unselected_artwork_keeps_groups_with_a_locked_guide_path() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let guide = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let x = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[guide, x]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("layer.setProps", &json!({"id": guide.0, "locked": true})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("object.hide.unselected", &json!({})).unwrap(), json!({"count": 1}));
    assert_eq!([a, g, guide, x].map(|id| node(&s, id).visible), [true, true, true, false]);
}

/// Hide › Unselected Artwork keeps a group visible when it holds a selected layer whose art is all locked, and hides the
/// group's other members one by one.
#[test]
fn hide_unselected_artwork_keeps_a_group_that_holds_a_selected_layer() {
    let mut s = session();
    let b = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let y = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let z = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[y]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let sub = s
        .edit("nest", |d, _| {
            let id = d.alloc_id();
            d.insert(Some(g), usize::MAX, Node::layer(id, "Sub", vectorcraft_doc::LayerColor::Preset(1)))
                .map_err(|e| EngineError::Other(e.to_string()))?;
            let art = d.remove(z).map_err(|e| EngineError::Other(e.to_string()))?;
            d.insert(Some(id), 0, (*art).clone()).map_err(|e| EngineError::Other(e.to_string()))?;
            Ok(id)
        })
        .unwrap();
    s.execute("layer.setProps", &json!({"id": z.0, "locked": true})).unwrap();
    sel(&mut s, &[sub]);
    assert_eq!(s.execute("object.hide.unselected", &json!({})).unwrap(), json!({"count": 2}));
    assert_eq!([b, g, y, sub, z].map(|id| node(&s, id).visible), [false, true, false, true, true]);
}

/// Lock Unselected Artwork locks `b`, `n` in the group that holds selected `m`, `p` on another layer, and the clip
/// group's unselected members `c1` and clipping path `c3` in one undo step labeled "Lock". The clip group container,
/// `c2`, the selected objects, group `g`, hidden object `h` and art `q` on a locked layer stay unlocked. `k` was locked
/// before. The selection stays as it is. Unlock All unlocks all six locked objects and selects them.
#[test]
fn lock_unselected_artwork_locks_every_object_that_is_not_selected() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let m = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let n = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[m, n]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let c1 = rect(&mut s, 80.0, 0.0, 10.0, 10.0);
    let c2 = rect(&mut s, 85.0, 5.0, 10.0, 10.0);
    let c3 = rect(&mut s, 80.0, 0.0, 30.0, 30.0);
    sel(&mut s, &[c1, c2, c3]);
    let clip = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let k = rect(&mut s, 120.0, 0.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": k.0, "locked": true})).unwrap();
    let h = rect(&mut s, 140.0, 0.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": h.0, "visible": false})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    let p = rect(&mut s, 0.0, 100.0, 10.0, 10.0);
    let locked_layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let q = rect(&mut s, 20.0, 100.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": locked_layer.0, "locked": true})).unwrap();
    let locked = |s: &Session, ids: &[NodeId]| ids.iter().map(|id| node(s, *id).locked).collect::<Vec<_>>();
    sel(&mut s, &[a, m, c2]);
    let steps = undo_len(&s);
    assert_eq!(s.execute("object.lock.unselected", &json!({})).unwrap(), json!({"count": 5}));
    assert_eq!(locked(&s, &[b, n, p, c1, c3, k]), [true; 6]);
    assert_eq!(locked(&s, &[a, m, g, c2, clip, h, q]), [false; 7]);
    assert_eq!((undo_len(&s), selected(&s)), (steps + 1, vec![a, m, c2]));
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Lock");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(locked(&s, &[b, n, p]), [false; 3]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(locked(&s, &[b, n, p]), [true; 3]);
    assert_eq!(s.execute("object.unlockAll", &json!({})).unwrap(), json!({"count": 6}));
    assert_eq!(locked(&s, &[b, n, p, c1, c3, k]), [false; 6]);
    let mut unlocked = selected(&s);
    unlocked.sort();
    let mut want = vec![b, n, p, c1, c3, k];
    want.sort();
    assert_eq!(unlocked, want);
}

/// Lock Unselected Artwork affects only the isolated group's other members. Lock Guides does not protect an unselected
/// guide from this command. With nothing left to lock it records no undo step.
#[test]
fn lock_unselected_artwork_scopes_isolation_and_locks_guides() {
    let mut s = session();
    let guide = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let out = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let m = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let n = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[m, n]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let lock = |s: &mut Session| s.execute("object.lock.unselected", &json!({})).unwrap();
    let locked = |s: &Session, ids: &[NodeId]| ids.iter().map(|id| node(s, *id).locked).collect::<Vec<_>>();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    select_with_a_step_to_redo(&mut s, &[m]);
    let info = find_command("object.lock.unselected").unwrap().info(&s);
    assert!(info.enabled, "{info:?}");
    let before = undo_len(&s);
    assert_eq!(lock(&mut s), json!({"count": 1}));
    assert_eq!(locked(&s, &[m, n, out, guide]), [false, true, false, false]);
    assert_eq!((undo_len(&s), selected(&s)), (before + 1, vec![m]));
    s.execute("object.exitIsolation", &json!({})).unwrap();
    sel(&mut s, &[m]);
    assert!(find_command("object.lock.unselected").unwrap().info(&s).enabled);
    assert_eq!(lock(&mut s), json!({"count": 2}));
    assert_eq!(locked(&s, &[n, out, guide, g, m]), [true, true, true, false, false]);
    select_with_a_step_to_redo(&mut s, &[m]);
    let before = history(&s);
    assert_eq!(lock(&mut s), json!({"count": 0}));
    assert_eq!(history(&s), before);
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
}

/// Lock Unselected Artwork locks the unselected path of a partly selected compound path, but needs a selection.
#[test]
fn lock_unselected_artwork_descends_into_compound_and_needs_selection() {
    let mut s = session();
    let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let hole = rect(&mut s, 40.0, 40.0, 20.0, 20.0);
    sel(&mut s, &[outer, hole]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let before = history(&s);
    assert!(!find_command("object.lock.unselected").unwrap().info(&s).enabled);
    assert!(matches!(s.execute("object.lock.unselected", &json!({})), Err(EngineError::Disabled(..))));
    assert_eq!(history(&s), before);
    sel(&mut s, &[hole]);
    assert_eq!(s.execute("object.lock.unselected", &json!({})).unwrap(), json!({"count": 1}));
    assert!(node(&s, outer).locked);
    assert!(!node(&s, hole).locked);
    assert!(!node(&s, compound).locked);
    assert_eq!(selected(&s), [hole]);
}

/// Lock Unselected Artwork leaves all art on a selected layer unlocked and locks unselected art on another layer.
#[test]
fn lock_unselected_artwork_keeps_a_selected_layers_art() {
    let mut s = session();
    let selected_layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    s.execute("layer.new", &json!({})).unwrap();
    let other = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[selected_layer]);
    assert_eq!(s.execute("object.lock.unselected", &json!({})).unwrap(), json!({"count": 1}));
    assert_eq!([a, b, other].map(|id| node(&s, id).locked), [false, false, true]);
    assert_eq!(selected(&s), [selected_layer]);
}

/// In a plain group, Lock and Hide Unselected Artwork affect the same members of identical documents.
#[test]
fn lock_and_hide_unselected_artwork_choose_the_same_objects() {
    let prepare = || {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
        let m = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
        let n = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[m, n]);
        let g = id_of(&s.execute("object.group", &json!({})).unwrap());
        sel(&mut s, &[a, m]);
        (s, [a, b, m, n, g])
    };
    let (mut locked, lock_ids) = prepare();
    let (mut hidden, hide_ids) = prepare();
    assert_eq!(lock_ids, hide_ids);
    assert_eq!(locked.execute("object.lock.unselected", &json!({})).unwrap(), json!({"count": 2}));
    assert_eq!(hidden.execute("object.hide.unselected", &json!({})).unwrap(), json!({"count": 2}));
    let changed_by_lock: Vec<_> = lock_ids.into_iter().filter(|id| node(&locked, *id).locked).collect();
    let changed_by_hide: Vec<_> = hide_ids.into_iter().filter(|id| !node(&hidden, *id).visible).collect();
    assert_eq!(changed_by_lock, changed_by_hide);
    assert_eq!(changed_by_lock, [lock_ids[1], lock_ids[3]]);
}

// ---------- Transform Each ----------

#[test]
fn transform_each_scales_each_about_its_own_center() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    s.execute("object.transformEach", &json!({"scaleH": 50, "scaleV": 50})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(25.0, 25.0, 75.0, 75.0));
    assert_eq!(bounds(&s, b), Rect::new(225.0, 25.0, 275.0, 75.0));
    assert_eq!(undo_len(&s), n + 1);
}

/// The dialog's Absolute (`relative: false`): `scaleH` and `scaleV` are the width and height each
/// object becomes, measured on its own bounds, so objects of different sizes come out alike about
/// their own reference points. A side left out keeps its size, a side of 0 (a line) stays 0, and
/// Absolute already at the size the objects have changes nothing and records no undo step.
#[test]
fn transform_each_absolute_takes_each_object_to_the_size_given() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    let b = rect(&mut s, 200.0, 0.0, 40.0, 80.0);
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 60, "scaleV": 20})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(20.0, 15.0, 80.0, 35.0));
    assert_eq!(bounds(&s, b), Rect::new(190.0, 30.0, 250.0, 50.0));
    assert_eq!(undo_len(&s), n + 1);
    // A side left out keeps its size, and the reference point still holds the new size in place.
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 30, "reference": 0})).unwrap();
    assert_eq!((bounds(&s, a), bounds(&s, b)), (Rect::new(20.0, 15.0, 50.0, 35.0), Rect::new(190.0, 30.0, 220.0, 50.0)));
    let before = (undo_len(&s), bounds(&s, a), bounds(&s, b));
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 30, "scaleV": 20})).unwrap();
    assert_eq!((undo_len(&s), bounds(&s, a), bounds(&s, b)), before, "already the size given");
    // A line has no height to take: its side stays as it is.
    let line = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 10}, {"x": 100, "y": 10}], "closed": false})).unwrap());
    sel(&mut s, &[line]);
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 50, "scaleV": 80})).unwrap();
    assert_eq!(bounds(&s, line), Rect::new(25.0, 10.0, 75.0, 10.0));
    // A scale of 0 is refused in either mode, as it collapses the object.
    for p in [json!({"relative": false, "scaleH": 0}), json!({"scaleH": 0})] {
        let r = s.execute("object.transformEach", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == "scale must be non-zero"), "{p}: {r:?}");
    }
}

/// Absolute measures each object's own box, rotated with it: a
/// square turned 45° keeps its size when the size it shows is applied, and a width applied is the
/// square's own width, not its bounding box's.
#[test]
fn transform_each_absolute_measures_a_rotated_object_its_own_way() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    let own = |s: &Session| s.doc().unwrap().doc.oriented_bounds(&[a], false).unwrap().rect;
    let bbox = |s: &Session| bounds(s, a);
    assert!((own(&s).width() - 100.0).abs() < 1e-6 && (bbox(&s).width() - 141.421).abs() < 0.01, "turned 45°");
    // The size it shows, applied, changes nothing and records no undo step.
    let before = (undo_len(&s), bbox(&s));
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 100, "scaleV": 100})).unwrap();
    assert_eq!((undo_len(&s), bbox(&s)), before, "already the size it shows");
    // A width is the square's own width.
    s.execute("object.transformEach", &json!({"relative": false, "scaleH": 200})).unwrap();
    assert!((own(&s).width() - 200.0).abs() < 1e-6, "200 wide: {:?}", own(&s));
    assert!((own(&s).height() - 100.0).abs() < 1e-6, "its height kept: {:?}", own(&s));
}

#[test]
fn transform_each_move_reference_and_copy() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    // Top-left reference: scaling keeps the top-left corner.
    let r = s.execute("object.transformEach", &json!({"scaleH": 50, "scaleV": 50, "moveH": 10, "moveV": 5, "reference": 0, "copy": true})).unwrap();
    let copy = NodeId(r["ids"][0].as_u64().unwrap());
    assert_ne!(copy, a);
    assert_eq!(bounds(&s, a), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(bounds(&s, copy), Rect::new(10.0, 5.0, 60.0, 55.0));
}

#[test]
fn transform_each_random_is_deterministic_with_seed() {
    let run = || {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        sel(&mut s, &[a]);
        s.execute("object.transformEach", &json!({"moveH": 50, "random": true, "seed": 7})).unwrap();
        bounds(&s, a)
    };
    let (x, y) = (run(), run());
    assert_eq!(x, y);
    assert!(x.x0.abs() <= 50.0 && x.width() == 100.0);
}

/// Random with the same horizontal and vertical scale scales each object evenly, Relative and
/// Absolute alike: one random share takes both sides toward the value, so squares stay square, each
/// by its own share (#9320).
#[test]
fn transform_each_random_with_equal_scales_keeps_proportions() {
    for p in [
        json!({"scaleH": 40, "scaleV": 40, "random": true, "seed": 7}),
        json!({"scaleH": 40, "scaleV": 40, "relative": false, "random": true, "seed": 7}),
    ] {
        let mut s = session();
        let ids: Vec<NodeId> = (0..8).map(|i| rect(&mut s, f64::from(i) * 150.0, 0.0, 100.0, 100.0)).collect();
        sel(&mut s, &ids);
        s.execute("object.transformEach", &p).unwrap();
        let sizes: Vec<(f64, f64)> = ids.iter().map(|id| bounds(&s, *id)).map(|b| (b.width(), b.height())).collect();
        for (w, h) in &sizes {
            assert!(close(*w, *h), "{p}: a square came out {w} × {h}");
            assert!(*w < 100.0, "{p}: a square didn't shrink: {w}");
        }
        assert!(sizes.iter().any(|(w, _)| !close(*w, sizes[0].0)), "{p}: every square took the same share: {sizes:?}");
    }
}

/// A `reference` or `seed` that is not a whole number (a fraction, a negative number or a string) is an error naming
/// the key, and the object stays as it was; a `reference` of 0.0 is the top-left point.
#[test]
fn transform_each_refuses_a_reference_or_seed_that_is_not_a_whole_number() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let before = (undo_len(&s), bounds(&s, a));
    for (p, msg) in [
        (json!({"scaleH": 50, "reference": 2.5}), "`reference` must be a whole number"),
        (json!({"scaleH": 50, "reference": -1}), "`reference` must be a whole number"),
        (json!({"scaleH": 50, "reference": "0"}), "`reference` must be a number, not \"0\""),
        (json!({"moveH": 50, "random": true, "seed": 7.5}), "`seed` must be a whole number"),
        (json!({"moveH": 50, "random": true, "seed": -7}), "`seed` must be a whole number"),
        (json!({"moveH": 50, "random": true, "seed": "7"}), "`seed` must be a number, not \"7\""),
    ] {
        let r = s.execute("object.transformEach", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!((undo_len(&s), bounds(&s, a)), before, "{p}");
    }
    s.execute("object.transformEach", &json!({"scaleH": 50, "scaleV": 50, "reference": 0.0})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(0.0, 0.0, 50.0, 50.0));
}

/// Transform Each refuses a scale, move or rotation given as text or as another value that is not a
/// number, and the object stays as it was; numbers for the scales and the horizontal move transform it.
#[test]
fn transform_each_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let before = (undo_len(&s), bounds(&s, a));
    for (key, p) in [
        ("scaleH", json!({"scaleH": "50"})),
        ("scaleV", json!({"scaleH": 50, "scaleV": "50%"})),
        ("moveH", json!({"moveH": "10"})),
        ("moveV", json!({"moveH": 10, "moveV": [5]})),
        ("rotate", json!({"rotate": "45"})),
        ("rotate", json!({"moveH": 10, "rotate": true})),
    ] {
        refuses_non_number(&mut s, "object.transformEach", &p, key);
        assert_eq!((undo_len(&s), bounds(&s, a)), before, "{p}");
    }
    refuses_non_number(&mut s, "object.transformEach", &json!({"moveH": 10, "moveV": null}), "moveV");
    s.execute("object.transformEach", &json!({"scaleH": 50, "scaleV": 50, "moveH": 10})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(35.0, 25.0, 85.0, 75.0));
}

/// Transform Each refuses Reflect X, Reflect Y, Random, Copy, Relative, Scale Strokes & Effects,
/// Scale Corners, Transform Objects or Transform Patterns given as text or as another value that is
/// not true or false, null included, and the object stays as it was and is not copied; true and
/// false still work.
#[test]
fn transform_each_refuses_a_boolean_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    let before = (undo_len(&s), bounds(&s, a), count(&s));
    for (key, p) in [
        ("reflectX", json!({"reflectX": "true"})),
        ("reflectY", json!({"moveH": 10, "reflectY": 1})),
        ("random", json!({"moveH": 10, "random": "false"})),
        ("copy", json!({"copy": "true"})),
        ("copy", json!({"moveH": 10, "copy": [true]})),
        ("relative", json!({"relative": "false"})),
        ("relative", json!({"relative": 0})),
        ("strokes", json!({"scaleH": 50, "scaleV": 50, "strokes": "false"})),
        ("corners", json!({"scaleH": 50, "corners": 1})),
        ("objects", json!({"moveH": 10, "objects": "false"})),
        ("patterns", json!({"moveH": 10, "patterns": [true]})),
        ("copy", json!({"moveH": 10, "copy": null})),
    ] {
        refuses_non_boolean(&mut s, "object.transformEach", &p, key);
        assert_eq!((undo_len(&s), bounds(&s, a), count(&s)), before, "{p}");
    }
    let p = json!({"moveH": 10, "reflectX": true, "random": false, "patterns": false});
    s.execute("object.transformEach", &p).unwrap();
    assert_eq!((bounds(&s, a), count(&s)), (Rect::new(10.0, 0.0, 110.0, 100.0), before.2));
}

/// With Scale Strokes & Effects on, Transform Each asked to scale a stroked rectangle with
/// `strokes` given as text, such as "false", fails: the saved document, the undo history and what
/// Transform Again repeats stay as they were, and Transform Again still repeats the Transform Each
/// before it. `strokes: false` scales the rectangle and keeps its stroke weight; `strokes: true`
/// and `strokes` left out (the preference) scale both.
#[test]
fn transform_each_refuses_strokes_given_as_text_and_keeps_transform_again() {
    let mut s = session();
    s.prefs.scale_strokes = true;
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    s.execute("object.transformEach", &json!({"moveH": 10})).unwrap();
    let saved = |s: &Session| vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let repeat = |s: &Session| s.doc().unwrap().last_transform.clone();
    let before = (saved(&s), history(&s), repeat(&s));
    for strokes in [json!("false"), json!("true"), json!(0)] {
        let p = json!({"scaleH": 200, "scaleV": 200, "strokes": strokes});
        refuses_non_boolean(&mut s, "object.transformEach", &p, "strokes");
        assert!((saved(&s), history(&s), repeat(&s)) == before, "{p}");
    }
    let weight = |s: &Session| node(s, a).appearance.stroke_width();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!((bounds(&s, a), weight(&s)), (Rect::new(20.0, 0.0, 120.0, 100.0), 4.0), "the move before it repeats");
    for (strokes, w) in [(Some(json!(false)), 4.0), (Some(json!(true)), 8.0), (None, 8.0)] {
        let mut p = json!({"scaleH": 200, "scaleV": 200});
        if let Some(strokes) = strokes {
            p["strokes"] = strokes;
        }
        s.execute("object.transformEach", &p).unwrap();
        assert_eq!((bounds(&s, a), weight(&s)), (Rect::new(-30.0, -50.0, 170.0, 150.0), w), "{p}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// #1910: Transform Each's Reflect X flips left-right; Reflect Y flips top-bottom (same as
/// Effect › Distort › Transform and Illustrator's Transform Each checkboxes).
#[test]
fn transform_each_reflect_x_flips_left_right_reflect_y_flips_top_bottom() {
    let mut s = session();
    // A right-pointing triangle: tip at x=100, base on the left.
    let id =
        id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 50}, {"x": 0, "y": 100}], "closed": true})).unwrap());
    sel(&mut s, &[id]);
    s.execute("object.transformEach", &json!({"reflectX": true})).unwrap();
    let tip_x = match &node(&s, id).kind {
        // The tip is the only vertex at y=50; Reflect X about the centre maps (100, 50) → (0, 50).
        NodeKind::Path { path, .. } => path.subpaths[0].anchors.iter().find(|a| (a.p.y - 50.0).abs() < 1e-6).map(|a| a.p.x).unwrap_or(f64::NAN),
        _ => panic!("expected a path"),
    };
    assert!((tip_x - 0.0).abs() < 1e-6, "reflectX must move the tip from x=100 to x=0, got {tip_x}");

    s.execute("edit.undo", &json!({})).unwrap();
    // A down-pointing tip at (50, 100); Reflect Y about the centre (50, 50) maps it to (50, 0).
    let id2 =
        id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 50, "y": 100}], "closed": true})).unwrap());
    sel(&mut s, &[id2]);
    s.execute("object.transformEach", &json!({"reflectY": true})).unwrap();
    let tip_y = match &node(&s, id2).kind {
        NodeKind::Path { path, .. } => path.subpaths[0].anchors.iter().find(|a| (a.p.x - 50.0).abs() < 1e-6).map(|a| a.p.y).unwrap_or(f64::NAN),
        _ => panic!("expected a path"),
    };
    assert!((tip_y - 0.0).abs() < 1e-6, "reflectY must move the tip from y=100 to y=0, got {tip_y}");
}

/// Transform Each with its default values, or with any values that move nothing (both scales 100%,
/// no move, rotation or reflection, Random or not), records no undo step and replies with the
/// objects. With only a layer selected there is no object to transform: with Copy or without, it
/// records no undo step and keeps the selection. With Copy and objects selected, the default values
/// copy them in one undo step.
#[test]
fn transform_each_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let before = history(&s);
    let still = json!({"scaleH": 100, "scaleV": 100, "moveH": 0, "moveV": 0, "rotate": 0, "reflectX": false, "reflectY": false, "random": true});
    for p in [json!({}), still, json!({"reference": 0, "strokes": true, "corners": true, "patterns": true})] {
        assert_eq!(s.execute("object.transformEach", &p).unwrap(), json!({"ids": [a.0, b.0]}), "{p}");
        assert_eq!(history(&s), before, "{p}");
        assert_eq!(s.journal.last().unwrap().0, "object.transformEach");
    }
    let layer = s.doc().unwrap().doc.layers[0].id;
    sel(&mut s, &[layer]);
    for p in [json!({"moveH": 10}), json!({"moveH": 10, "copy": true})] {
        assert_eq!(s.execute("object.transformEach", &p).unwrap(), json!({"ids": []}), "{p}");
        assert_eq!(history(&s), before, "{p}");
        assert_eq!(selected(&s), [layer], "{p}");
    }
    sel(&mut s, &[a, b]);
    let r = s.execute("object.transformEach", &json!({"copy": true})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 2);
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

/// #1732: Transform Again (⌘D) repeats a Transform Each — the same transform on the objects
/// again, another copy when the Transform Each made copies — rather than an earlier transform.
#[test]
fn transform_again_repeats_transform_each() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    // An earlier Transform must not be what Transform Again repeats.
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 5]})).unwrap();
    s.execute("object.transformEach", &json!({"moveH": 50})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(55.0, 5.0, 155.0, 105.0));
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(105.0, 5.0, 205.0, 105.0), "50 pt more, not 5");
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(155.0, 5.0, 255.0, 105.0), "again and again");
    // With Copy, every Transform Again makes another copy, further on each time.
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let r = s.execute("object.transformEach", &json!({"moveH": 50, "copy": true})).unwrap();
    let first = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(bounds(&s, first), Rect::new(50.0, 0.0, 150.0, 100.0));
    let r = s.execute("object.transformAgain", &json!({})).unwrap();
    let second = NodeId(r["ids"][0].as_u64().unwrap());
    assert_ne!(second, first);
    assert_eq!(bounds(&s, second), Rect::new(100.0, 0.0, 200.0, 100.0), "another copy, 50 pt further");
    assert_eq!(bounds(&s, a), Rect::new(0.0, 0.0, 100.0, 100.0), "the original stays");
    assert_eq!(bounds(&s, first), Rect::new(50.0, 0.0, 150.0, 100.0), "and the first copy too");
}

/// #1732: the Transform Each dialog previews through an interaction; OK commits it, and
/// Transform Again repeats what the commit recorded. A preview that changed nothing doesn't take
/// the record over (it records no undo step either).
#[test]
fn transform_again_repeats_a_committed_transform_each_preview() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.begin_interaction("Transform Each").unwrap();
    s.preview("object.transformEach", &json!({"moveH": 50})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(bounds(&s, a), Rect::new(50.0, 0.0, 150.0, 100.0));
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(100.0, 0.0, 200.0, 100.0), "the dialog's Transform Each repeats");
    s.begin_interaction("Transform Each").unwrap();
    s.preview("object.transformEach", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(bounds(&s, a), Rect::new(150.0, 0.0, 250.0, 100.0), "still the one that changed something");
}

#[test]
fn reset_bounding_box_is_a_noop() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0);
    assert_eq!(undo_len(&s), n);
}

// ---------- Expand / Rasterize / Crop / Trim marks ----------

#[test]
fn expand_live_shape_and_text_in_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let t = text(&mut s, "Hi");
    sel(&mut s, &[a, t]);
    let n = undo_len(&s);
    // Stroke off: the rectangle stays one path (its stroke isn't outlined).
    s.execute("object.expand", &json!({"stroke": false})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Path { live: None, .. }));
    assert!(s.doc().unwrap().doc.node(t).is_none(), "text became outlines");
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Expand");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Path { live: Some(_), .. }));
    assert!(s.doc().unwrap().doc.node(t).is_some());
}

#[test]
fn expand_text_outlines_its_stroke_too() {
    let mut s = session();
    let t = text(&mut s, "Hi");
    sel(&mut s, &[t]);
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!(info["stroke"], json!(true), "stroked type has a stroke to expand");
    let n = undo_len(&s);
    s.execute("object.expand", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let d = &s.doc().unwrap().doc;
    let (mut paths, mut stroked) = (0, 0);
    for id in &s.doc().unwrap().selection.objects {
        d.node(*id).unwrap().walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                paths += 1;
                stroked += usize::from(!c.appearance.stroke_paint().is_none());
            }
        });
    }
    assert!(paths > 0);
    assert_eq!(stroked, 0, "every glyph's stroke became a filled outline ({paths} paths)");
}

#[test]
fn expand_nothing_errors() {
    let mut s = session();
    let p = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 10, "y": 10}]})).unwrap());
    sel(&mut s, &[p]);
    // A plain path: nothing to expand for object/fill.
    let r = s.execute("object.expand", &json!({"stroke": false}));
    assert!(r.is_err());
}

#[test]
fn rasterize_replaces_selection_with_image() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    fill(&mut s, a, "#ff0000");
    sel(&mut s, &[a]);
    let vb = s.doc().unwrap().doc.bounds_of(&[a], true).unwrap();
    let r = s.execute("object.rasterize", &json!({"ppi": 144, "padding": 0})).unwrap();
    let img = id_of(&r);
    assert!(s.doc().unwrap().doc.node(a).is_none());
    let n = node(&s, img);
    let NodeKind::Image(im) = &n.kind else { panic!() };
    // Visual bounds (stroke included) at 2 px/pt.
    assert_eq!((im.width as f64, im.height as f64), ((vb.width() * 2.0).ceil(), (vb.height() * 2.0).ceil()));
    assert!(s.doc().unwrap().doc.images.contains_key(&im.key));
    let b = n.geometric_bounds().unwrap();
    assert!(close(b.x0, vb.x0) && close(b.y0, vb.y0) && b.width() >= vb.width());
    assert_eq!(selected(&s), vec![img]);
}

/// The image Object › Rasterize makes of type holds the miter spikes of the characters' strokes, which
/// draw past the type's visual bounds, and ends less than a pixel past them.
#[test]
fn rasterize_holds_the_miter_spikes_of_type() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 100, "y": 200, "text": "V", "size": 100})).unwrap());
    s.edit("Fixture", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(t).unwrap().kind else { panic!("type") };
        for r in &mut t.runs {
            (r.style.stroke, r.style.stroke_width, r.style.stroke_miter_limit) = (Paint::solid(Color::BLACK), 16.0, 10.0);
        }
        Ok(())
    })
    .unwrap();
    let visual = s.doc().unwrap().doc.bounds_of(&[t], true).unwrap();
    let letters = vectorcraft_render::effects::outline_text(&node(&s, t)).unwrap().visual_bounds().unwrap();
    assert!(letters.x0 < visual.x0 - 2.0, "the spikes {letters:?} pass {visual:?}");
    sel(&mut s, &[t]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72, "padding": 0})).unwrap());
    let (image, want) = (node(&s, img).geometric_bounds().unwrap(), visual.union(letters));
    assert!(image.inflate(1e-6, 1e-6).contains_rect(want), "{image:?} holds {want:?}");
    assert!(want.inflate(1.0, 1.0).contains_rect(image), "{image:?} is no larger than {want:?} in whole pixels");
}

/// Object › Rasterize draws no guides, so the image of a group ends at the group's other art.
#[test]
fn rasterize_leaves_the_guides_of_a_group_out_of_its_image() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0, 20.0, 40.0, 30.0), rect(&mut s, 400.0, 20.0, 40.0, 30.0));
    let shown = s.doc().unwrap().doc.bounds_of(&[a], true).unwrap();
    sel(&mut s, &[a, b]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.edit("Fixture", |d, _| {
        let NodeKind::Path { guide, .. } = &mut d.node_mut(b).unwrap().kind else { panic!("a path") };
        *guide = true;
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[group]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72, "background": "white"})).unwrap());
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    assert_eq!((im.width as f64, im.height as f64), (shown.width().ceil(), shown.height().ceil()));
}

/// Expand Appearance of a white Rasterize effect makes no image of a group that holds only a guide, as
/// the canvas and exports draw none. It makes one of the dots that an inverted Vector Halftone fills
/// the blank paper with.
#[test]
fn expanding_rasterize_makes_no_image_of_a_guide_alone() {
    for (inverted, expected) in [(false, 0), (true, 1)] {
        let mut s = session();
        let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
        sel(&mut s, &[a]);
        if inverted {
            let group = id_of(&s.execute("object.group", &json!({})).unwrap());
            let dots = json!({"effect": "addon.color.halftone","params": {"invert": true, "clip": false}});
            s.execute("effect.apply", &dots).unwrap();
            sel(&mut s, &[group]);
        }
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": {"background": "white"}})).unwrap();
        s.edit("Fixture", |d, _| {
            let NodeKind::Path { guide, .. } = &mut d.node_mut(a).unwrap().kind else { panic!("a path") };
            *guide = true;
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(group).unwrap().appearance.effects.iter().any(|e| e.id == "rasterize"), "the group has the effect");
        let flat = crate::cmd::rasterfx::flatten_raster_effects(doc).unwrap();
        let mut images = 0;
        flat.layers.iter().for_each(|l| l.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_)))));
        assert_eq!(images, expected, "inverted dots: {inverted}");
    }
}

/// Rasterize refuses art that would be longer than the renderer draws (32,768 pixels a side), and
/// the art stays as it was; at a resolution that fits, the image covers all of it.
#[test]
fn rasterize_refuses_an_image_longer_than_the_renderer_draws() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 100.0, 5569.0);
    sel(&mut s, &[a]);
    let vb = s.doc().unwrap().doc.bounds_of(&[a], true).unwrap();
    let before = (undo_len(&s), node(&s, a));
    let e = s.execute("object.rasterize", &json!({"ppi": 600, "padding": 0})).unwrap_err().to_string();
    assert!(e.contains("too large"), "{e}");
    assert_eq!((undo_len(&s), node(&s, a)), before);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 400, "padding": 0})).unwrap());
    let n = node(&s, img);
    let NodeKind::Image(im) = &n.kind else { panic!() };
    assert!(im.height <= vectorcraft_render::MAX_RASTER_SIDE, "{} pixels", im.height);
    let b = n.geometric_bounds().unwrap();
    assert!(close(b.y0, vb.y0) && b.y1 >= vb.y1, "{b:?} covers {vb:?}");
}

/// Art that snaps to exactly 32,768 pixels a side is rasterized, wherever it is on the canvas.
#[test]
fn rasterize_takes_art_that_snaps_to_32768_pixels_a_side() {
    let scale = 400.0 / 72.0;
    for y in [100_000.0, 250_000.0, 333_333.3, 777_777.7] {
        let mut s = session();
        let probe = rect(&mut s, 10.0, y, 100.0, 5898.0);
        let vb = s.doc().unwrap().doc.bounds_of(&[probe], true).unwrap();
        let h = 5898.0 + (32_767.8 / scale - vb.height());
        let a = rect(&mut s, 200.0, y, 100.0, h);
        sel(&mut s, &[a]);
        let r = s.execute("object.rasterize", &json!({"ppi": 400, "padding": 0})).unwrap_or_else(|e| panic!("at y = {y}: {e}"));
        assert_eq!(r["height"].as_u64(), Some(u64::from(vectorcraft_render::MAX_RASTER_SIDE)), "at y = {y}: {r}");
    }
}

/// Rasterize refuses a resolution given as text or as another value that is not a number, and the
/// selected art stays as it was.
#[test]
fn rasterize_refuses_a_ppi_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    sel(&mut s, &[a]);
    let before = (undo_len(&s), node(&s, a));
    for p in [json!({"ppi": "144"}), json!({"ppi": "300 ppi", "padding": 0}), json!({"ppi": [72]})] {
        refuses_non_number(&mut s, "object.rasterize", &p, "ppi");
        assert_eq!((undo_len(&s), node(&s, a)), before, "{p}");
    }
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 144, "padding": 0})).unwrap());
    assert!(matches!(node(&s, img).kind, NodeKind::Image(_)));
}

#[test]
fn rasterize_says_when_an_image_could_not_be_decoded() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    let cut = place_undecodable_png(&mut s);
    sel(&mut s, &[a, cut]);
    let r = s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    assert!(warns_undecoded(&r), "{r}");
    assert_eq!(r["warningDetails"], json!([r["warning"]]), "Rasterize returns each warning as a separate string");
    // The image still replaces the selection.
    assert!(matches!(node(&s, id_of(&r)).kind, NodeKind::Image(_)));
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(cut).is_none());
}

#[test]
fn crop_image_says_when_the_image_could_not_be_decoded() {
    let mut s = session();
    let cut = place_undecodable_png(&mut s);
    sel(&mut s, &[cut]);
    let b = bounds(&s, cut);
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0, b.y0, b.width() / 2.0, b.height()]})).unwrap();
    assert!(warns_undecoded(&r), "{r}");
}

/// An SVG or EMF file whose effects are written as pictures says that a CMYK image is missing from
/// one, for want of memory for its inks.
#[test]
fn vector_files_say_when_an_effect_lacks_a_cmyk_image() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    for (format, key) in [("svg", 71), ("emf", 72)] {
        let mut s = session();
        // Each file draws an image that nothing has decoded.
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [199, 95, 41, key].repeat(16)).unwrap()).unwrap();
        s.edit("Place", |d, _| {
            d.images.insert("inks".into(), blob);
            let (id, xf) = (d.alloc_id(), craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::scale(10.0));
            let im =
                vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
            let mut n = Node::new(id, NodeKind::Image(Box::new(im)));
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.radial".into(), params: json!({"amount": 10}), visible: true });
            d.insert(d.default_layer(), usize::MAX, n)?;
            Ok(())
        })
        .unwrap();
        let warnings = |s: &mut Session| s.execute("document.serialize", &json!({"format": format})).unwrap()["warnings"].to_string();
        let lacks = |w: &str| w.matches("an image couldn't be decoded and is missing from the picture").count();
        let short = with_image_room(1, || warnings(&mut s));
        assert_eq!(lacks(&short), 1, "{format}: {short}");
        let whole = warnings(&mut s);
        assert_eq!(lacks(&whole), 0, "{format}: {whole}");
    }
}

/// The commands that replace art with a picture of it are refused without the memory for the inks of
/// a CMYK image in it: the picture would lack the image. With the memory they replace the art.
#[test]
fn a_picture_does_not_replace_a_cmyk_image_without_the_memory_for_its_inks() {
    use vectorcraft_doc::ImageObject;
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let blur = ("effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 3}}));
    let see_through = ("transparency.set", json!({"opacity": 50}));
    let commands = [
        ("object.rasterize", json!({"ppi": 72}), None),
        ("object.cropImage", json!({"rect": [100, 100, 20, 20]}), None),
        ("object.vectorHalftone", json!({"frequency": 18}), None),
        ("effect.expandAppearance", json!({}), Some(blur)),
        ("object.flattenTransparency", json!({}), Some(see_through)),
    ];
    for (i, (cmd, params, first)) in (0u8..).zip(commands) {
        let mut s = session();
        let below = rect(&mut s, 90.0, 90.0, 60.0, 60.0);
        // Each command draws an image that nothing has decoded.
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [201, 97, 43, 60 + i].repeat(16)).unwrap()).unwrap();
        let id = s
            .edit("Place", |d, _| {
                d.images.insert("inks".into(), blob);
                let (id, xf) = (d.alloc_id(), craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::scale(10.0));
                let im = ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
                d.insert(d.default_layer(), usize::MAX, Node::new(id, NodeKind::Image(Box::new(im))))?;
                Ok(id)
            })
            .unwrap();
        sel(&mut s, &[id]);
        if let Some((prepare, params)) = first {
            s.execute(prepare, &params).unwrap();
        }
        // Flatten Transparency flattens the image with what shows through it.
        if cmd == "object.flattenTransparency" {
            sel(&mut s, &[below, id]);
        }
        let (before, steps) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let refused = with_image_room(1, || s.execute(cmd, &params)).unwrap_err().to_string();
        assert!(refused.contains("there isn't enough memory for the inks of a CMYK image in the art"), "{cmd}: {refused}");
        assert!(*s.doc().unwrap().doc == *before, "{cmd}: the art is kept");
        assert_eq!(undo_len(&s), steps, "{cmd}: nothing to undo");
        s.execute(cmd, &params).unwrap();
        assert_eq!(undo_len(&s), steps + 1, "{cmd}");
    }
}

#[test]
fn crop_image_to_rect() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    let r = s.execute("object.cropImage", &json!({"rect": [10, 10, 50, 40]})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (50, 40));
    let b = bounds(&s, img);
    assert!(close(b.x0, 10.0) && close(b.y0, 10.0) && close(b.width(), 50.0) && close(b.height(), 40.0), "{b:?}");
    // Image fully inside the artboard: default crop has nothing to do.
    assert!(s.execute("object.cropImage", &json!({})).is_err());
}

/// 100 × 80 px of a busy pattern, opened as an image and scaled to 2 pt a pixel; returns the session, the image and its pixels.
fn busy_image_at_two_points_a_pixel() -> (Session, NodeId, image::RgbaImage) {
    let mut px = image::RgbaImage::new(100, 80);
    for (x, y, p) in px.enumerate_pixels_mut() {
        *p = image::Rgba([(x * 37 % 256) as u8, (y * 91 % 256) as u8, ((x ^ y) * 13 % 256) as u8, 255]);
    }
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let img = selected(&s)[0];
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    (s, img, px)
}

#[test]
fn crop_image_to_rect_copies_the_pixels_without_resampling() {
    let (mut s, img, px) = busy_image_at_two_points_a_pixel();
    // Pixels (10, 5) to (40, 25), as points: on the pixel grid, so the cut copies them as they are.
    let r = s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40]})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (30, 20), "{r}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 20.0) && close(b.y0, 10.0) && close(b.width(), 60.0) && close(b.height(), 40.0), "{b:?}");
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    assert_eq!(out, image::imageops::crop_imm(&px, 10, 5, 30, 20).to_image());
}

#[test]
fn crop_image_to_a_rect_between_pixels_keeps_the_rect() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    // Pixels (10.5, 5.5) to (40.5, 25.5): off the pixel grid, so the cut is drawn and lands on the rect, not on whole pixels.
    s.execute("object.cropImage", &json!({"rect": [21, 11, 60, 40]})).unwrap();
    let b = bounds(&s, img);
    assert!(close(b.x0, 21.0) && close(b.y0, 11.0) && close(b.width(), 60.0) && close(b.height(), 40.0), "{b:?}");
}

/// A crop that draws the image (off the pixel grid, or turned) cuts its own pixels: an opacity
/// mask and a colorize color apply once to the cropped image, and taking them off shows the pixels
/// as they were.
#[test]
fn a_drawn_crop_leaves_an_opacity_mask_and_a_colorize_color_out_of_the_pixels() {
    let px = image::GrayImage::from_pixel(100, 80, image::Luma([128]));
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let shown = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        vectorcraft_render::Renderer::new().render_region(doc, Rect::new(0.0, 0.0, 100.0, 80.0), 1.0, false).pixel(50, 40)
    };
    let alike = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
    for turned in [false, true] {
        for masked in [false, true] {
            let case = format!("turned: {turned}, masked: {masked}");
            let mut s = Session::new();
            s.execute("document.open", &json!({"name": "gray.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
            s.execute("select.all", &json!({})).unwrap();
            let img = selected(&s)[0];
            if turned {
                s.execute("object.rotate", &json!({"angle": 30})).unwrap();
            }
            let plain = shown(&s);
            assert!(alike(plain, [128, 128, 128, 255]), "{case}: {plain:?}");
            if masked {
                let m = rect(&mut s, -100.0, -100.0, 300.0, 300.0);
                s.execute("paint.setFill", &json!({"color": "#808080", "ids": [m.0]})).unwrap();
                let r = s.execute("transparency.makeOpacityMask", &json!({"ids": [img.0, m.0]})).unwrap();
                assert_eq!(r["id"], img.0, "{case}");
            } else {
                s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [img.0]})).unwrap();
                assert!(node(&s, img).extras().colorize.is_some(), "{case}");
            }
            let before = shown(&s);
            assert!((120..=136).contains(&before[3]), "{case}: half covered: {before:?}");
            sel(&mut s, &[img]);
            s.execute("object.cropImage", &json!({"rect": [20.5, 10.5, 60, 60]})).unwrap();
            let after = shown(&s);
            assert!(alike(after, before), "{case}: {before:?} before the crop, {after:?} after");
            if masked {
                s.execute("transparency.disableOpacityMask", &json!({"ids": [img.0]})).unwrap();
            } else {
                s.execute("paint.setFill", &json!({"none": true, "ids": [img.0]})).unwrap();
            }
            let own = shown(&s);
            assert!(alike(own, plain), "{case}: {plain:?} in the image, {own:?} cut");
        }
    }
}

/// Crop Image's `ppi` resamples the cut pixels to that resolution; the image keeps the box's size.
#[test]
fn crop_image_resamples_the_cut_to_the_resolution_asked_for() {
    let (mut s, img, px) = busy_image_at_two_points_a_pixel();
    // The image is 36 ppi (2 pt a pixel); 18 ppi halves the cut's 30 × 20 pixels.
    let r = s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40], "ppi": 18})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (15, 10), "{r}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 20.0) && close(b.y0, 10.0) && close(b.width(), 60.0) && close(b.height(), 40.0), "{b:?}");
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    let cut = image::imageops::crop_imm(&px, 10, 5, 30, 20).to_image();
    // Resampled in 16 bits a channel: within a level of the 8-bit resampling.
    let want = image::imageops::resize(&cut, 15, 10, image::imageops::FilterType::Lanczos3);
    assert_eq!(out.dimensions(), want.dimensions());
    // test-lint: allow all-unguarded the dimensions asserted above give 15 by 10 pixels
    assert!(out.as_raw().iter().zip(want.as_raw()).all(|(a, b)| a.abs_diff(*b) <= 1));
}

/// Resampling weights colors by their alpha: the color hidden in fully transparent pixels does not
/// tint the partly transparent edge of what is opaque.
#[test]
fn crop_image_resampling_keeps_hidden_colors_out_of_the_edges() {
    // Opaque white on the left half, fully transparent red on the right.
    let px = image::RgbaImage::from_fn(40, 20, |x, _| if x < 20 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([255, 0, 0, 0]) });
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "edge.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let img = selected(&s)[0];
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    // 36 ppi to 15 ppi over pixels 5 to 35 across: the edge pixels mix white and clear.
    s.execute("object.cropImage", &json!({"rect": [10, 0, 60, 40], "ppi": 15})).unwrap();
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    assert!(out.pixels().any(|p| p[3] > 0 && p[3] < 255), "the edge is partly transparent");
    for p in out.pixels().filter(|p| p[3] > 0) {
        assert!(p[1] >= 250 && p[2] >= 250, "white, not tinted red: {p:?}");
    }
}

/// Resampling keeps the color of pixels that are nearly transparent: a uniform color at the lowest
/// alpha comes out as that color, not black.
#[test]
fn crop_image_resampling_keeps_the_color_of_nearly_transparent_pixels() {
    let px = image::RgbaImage::from_pixel(100, 80, image::Rgba([100, 50, 25, 1]));
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "faint.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let img = selected(&s)[0];
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40], "ppi": 18})).unwrap();
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    for p in out.pixels() {
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(p[3] == 1 && near(p[0], 100) && near(p[1], 50) && near(p[2], 25), "{p:?}");
    }
}

/// A box between pixels drawn at a resolution asked for holds what is inside the box only, at its
/// place: the edge of the image's content lands where it was in the box.
#[test]
fn crop_image_between_pixels_keeps_the_content_at_its_place() {
    // White pixels 0 to 49 across, black from 50: at 2 pt a pixel, the edge is at x = 100 pt.
    let px = image::RgbaImage::from_fn(100, 80, |x, _| if x < 50 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) });
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "edge.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let img = selected(&s)[0];
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    // 101 × 31 pt from (21, 11), off the pixel grid, at 35 ppi: 49 × 15 px. The edge is 79 pt into
    // the 101 pt box, so each row holds 49 × 79 / 101 pixels' worth of white.
    let r = s.execute("object.cropImage", &json!({"rect": [21, 11, 101, 31], "ppi": 35})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (49, 15), "{r}");
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    let white: f64 = out.pixels().map(|p| f64::from(p[1]) / 255.0).sum::<f64>() / f64::from(out.height());
    let want = 49.0 * 79.0 / 101.0;
    assert!((white - want).abs() < 0.1, "{white} pixels of white a row, want {want}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 21.0) && close(b.y0, 11.0) && close(b.width(), 101.0) && close(b.height(), 31.0), "{b:?}");
}

/// A box between pixels is drawn at the resolution asked for, and lands on the box.
#[test]
fn crop_image_between_pixels_draws_at_the_resolution_asked_for() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    let r = s.execute("object.cropImage", &json!({"rect": [21, 11, 60, 40], "ppi": 18})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (15, 10), "{r}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 21.0) && close(b.y0, 11.0) && close(b.width(), 60.0) && close(b.height(), 40.0), "{b:?}");
    // 100 × 30 pt at 20 ppi is 27.8 × 8.3 px: the 28 × 8 px drawn are fitted to the box.
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    let r = s.execute("object.cropImage", &json!({"rect": [21, 11, 100, 30], "ppi": 20})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (28, 8), "{r}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 21.0) && close(b.y0, 11.0) && close(b.width(), 100.0) && close(b.height(), 30.0), "{b:?}");
}

/// A box over the whole image with a new resolution resamples it; with the image's own there is
/// nothing to do.
#[test]
fn crop_image_over_the_whole_image_only_resamples_it() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    let before = undo_len(&s);
    let r = s.execute("object.cropImage", &json!({"rect": [0, 0, 200, 160], "ppi": 36}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "nothing to crop"), "{r:?}");
    assert_eq!(undo_len(&s), before);
    let r = s.execute("object.cropImage", &json!({"rect": [0, 0, 200, 160], "ppi": 9})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (25, 20), "{r}");
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    let b = bounds(&s, img);
    assert!(close(b.x0, 0.0) && close(b.y0, 0.0) && close(b.width(), 200.0) && close(b.height(), 160.0), "{b:?}");
}

/// An image scaled more down than across is resampled on both sides at the resolution of its denser
/// side, so its pixels come out square.
#[test]
fn crop_image_resamples_pixels_that_are_not_square() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    // 2 pt a pixel across (36 ppi) and 1 pt a pixel down (72 ppi), 200 × 80 pt.
    s.execute("object.scale", &json!({"sx": 100, "sy": 50, "origin": [0, 0]})).unwrap();
    let r = s.execute("object.cropImage", &json!({"rect": [0, 0, 200, 80], "ppi": 72})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (200, 80), "{r}");
    let b = bounds(&s, img);
    assert!(close(b.x0, 0.0) && close(b.y0, 0.0) && close(b.width(), 200.0) && close(b.height(), 80.0), "{b:?}");
}

/// Crop Image refuses a resolution that isn't a positive number, one above the image's own, and one
/// with trim; the image stays as it was.
#[test]
fn crop_image_refuses_a_resolution_it_cannot_give() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    let before = (undo_len(&s), node(&s, img));
    let refused = |s: &mut Session, p: Value, want: &str| {
        let r = s.execute("object.cropImage", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{p}: {r:?}");
    };
    for v in [json!(0), json!(-72), json!("high"), json!(true)] {
        refused(&mut s, json!({"rect": [20, 10, 60, 40], "ppi": v}), &format!("ppi must be a positive number, not {v}"));
    }
    for v in [0.5, 1e-310, 2401.0] {
        refused(&mut s, json!({"rect": [20, 10, 60, 40], "ppi": v}), "ppi must be between 1 and 2400");
    }
    refused(&mut s, json!({"rect": [20, 10, 60, 40], "ppi": 72}), "ppi can't be more than 36 for this image");
    refused(&mut s, json!({"trim": true, "ppi": 18}), "trim keeps the image's pixels as they are: leave out ppi");
    assert_eq!((undo_len(&s), node(&s, img)), before);
    // A null ppi keeps the image's own, as a missing one does.
    let r = s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40], "ppi": null})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (30, 20), "{r}");
}

/// A turned image keeps its own resolution as the limit (not the density across its bounding box),
/// and its drawn cut is resampled to the box's size at the resolution asked for.
#[test]
fn crop_image_of_a_turned_image_resamples_its_drawing() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let b = bounds(&s, img);
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0 + 40.0, b.y0 + 40.0, 72, 36], "ppi": 37}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "ppi can't be more than 36 for this image"), "{r:?}");
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0 + 40.0, b.y0 + 40.0, 72, 36], "ppi": 18})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (18, 9), "{r}");
    let c = bounds(&s, img);
    assert!(close(c.x0, b.x0 + 40.0) && close(c.y0, b.y0 + 40.0) && close(c.width(), 72.0) && close(c.height(), 36.0), "{c:?}");
}

/// A turned image cropped at its own resolution, asked for, gets that resolution, not the lower
/// density of the box around it.
#[test]
fn crop_image_of_a_turned_image_at_its_own_resolution_keeps_it() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    let b = bounds(&s, img);
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0 + 40.0, b.y0 + 40.0, 72, 36], "ppi": 36})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (36, 18), "{r}");
    // Over the whole box around it, its own resolution draws it square to the page.
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    let b = bounds(&s, img);
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0, b.y0, b.width(), b.height()], "ppi": 36})).unwrap();
    assert_eq!(r["width"].as_u64().unwrap(), (b.width() / 2.0).round() as u64, "{r}");
    let r = s.execute("object.cropImage", &json!({"rect": [b.x0, b.y0, b.width(), b.height()]}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "nothing to crop"), "{r:?}");
}

/// A linked image can be cropped to up to 300 ppi, even above its own; the crop embeds it.
#[test]
fn crop_image_takes_a_linked_image_up_to_300_ppi() {
    let (mut s, img, _) = busy_image_at_two_points_a_pixel();
    s.edit("Link", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(img).unwrap().kind else { panic!("not an image") };
        im.link = Some(vectorcraft_doc::LinkInfo::new("art.png"));
        Ok(())
    })
    .unwrap();
    let r = s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40], "ppi": 301}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "ppi can't be more than 300 for this image"), "{r:?}");
    // 72 ppi: a pixel a point.
    let r = s.execute("object.cropImage", &json!({"rect": [20, 10, 60, 40], "ppi": 72})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (60, 40), "{r}");
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    assert!(im.link.is_none());
}

/// `tool.setOption` refuses a Crop Image resolution, reference point or link it can't use, and
/// changes nothing.
#[test]
fn crop_image_tool_options_refuse_values_they_cannot_use() {
    let (mut s, _, _) = busy_image_at_two_points_a_pixel();
    s.select_tool("cropImage", ViewInfo::default()).unwrap();
    s.set_tool_option_cmd(&json!({"values": {"ppi": 18, "reference": 0, "linked": true}})).unwrap();
    // 72 ppi is above the selected 36 ppi image's own.
    for (key, value) in
        [("ppi", json!("high")), ("ppi", json!(-1)), ("ppi", json!(0.5)), ("ppi", json!(72)), ("reference", json!(9)), ("linked", json!(1))]
    {
        assert!(s.set_tool_option_cmd(&json!({"key": key, "value": value})).is_err(), "{key}: {value}");
    }
    let o = s.tool_options();
    assert_eq!((o["ppi"].clone(), o["reference"].clone(), o["linked"].clone()), (json!(18.0), json!(0), json!(true)), "{o}");
    s.set_tool_option_cmd(&json!({"key": "ppi", "value": null})).unwrap();
    assert!(s.tool_options().get("ppi").is_none());
}

/// A crop box set for the selected image stays that image's: another image selected next reports none and Apply leaves
/// it whole, and the first image has its box again when it is selected again.
#[test]
fn a_crop_box_set_for_one_image_is_not_used_for_the_next() {
    use vectorcraft_tools::{Mods, ToolKey};
    let (mut s, a, _) = busy_image_at_two_points_a_pixel();
    s.execute("edit.duplicate", &json!({"dx": 300, "dy": 0})).unwrap();
    let b = selected(&s)[0];
    assert_ne!(a, b);
    let whole = (bounds(&s, a), bounds(&s, b));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("cropImage", ViewInfo::default()).unwrap();
    let set = json!([20.0, 10.0, 60.0, 40.0]);
    let options = s.set_tool_option_cmd(&json!({"key": "rect", "value": set})).unwrap();
    assert_eq!(options["rect"], set, "{options}");
    assert!(options.get("rectImage").is_none(), "{options}");
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert!(s.tool_options().get("rect").is_none());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(s.tool_options()["rect"], set);
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.tool_key(ToolKey::Enter, Mods::default(), ViewInfo::default()).unwrap();
    assert_eq!((bounds(&s, a), bounds(&s, b)), whole);
    // Set with no image selected, the box is that of the image selected next, by a command or a kept preview, and no
    // other's. Set straight on the tool with an image selected, it is that image's.
    for how in ["command", "preview", "canceled", "direct"] {
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("cropImage", ViewInfo::default()).unwrap();
        let select_a = json!({"ids": [a.0]});
        if how == "direct" {
            s.execute("select.set", &select_a).unwrap();
        }
        s.set_tool_option("rect", &set);
        match how {
            "command" => drop(s.execute("select.set", &select_a).unwrap()),
            "preview" | "canceled" => {
                s.begin_interaction("Select").unwrap();
                s.preview("select.set", &select_a).unwrap();
                let ended = if how == "preview" { s.commit_interaction() } else { s.cancel_interaction() };
                ended.unwrap();
            }
            _ => {}
        }
        assert_eq!(s.tool_options()["rect"], set, "{how}");
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        // A canceled selection of the first image leaves the box for the second.
        assert_eq!(s.tool_options().get("rect").is_some(), how == "canceled", "{how}");
    }
    // A null clears the box for good.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.set_tool_option_cmd(&json!({"key": "rect", "value": set})).unwrap();
    s.set_tool_option_cmd(&json!({"key": "rect", "value": null})).unwrap();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert!(s.tool_options().get("rect").is_none());
}

/// Crop Image refuses a `rect` that is not an array, such as text, and the image stays as it was; a
/// null `rect` crops to the artboard as a missing one does.
#[test]
fn crop_image_refuses_a_rect_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, -20.0, -20.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    let before = (undo_len(&s), node(&s, img));
    for p in [json!({"rect": "0, 0, 20, 20"}), json!({"rect": {"x": 0, "y": 0, "width": 20, "height": 20}}), json!({"rect": 20})] {
        let r = s.execute("object.cropImage", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "rect must be [x, y, width, height]"), "{p}: {r:?}");
        assert_eq!((undo_len(&s), node(&s, img)), before, "{p}");
    }
    s.execute("object.cropImage", &json!({"rect": null})).unwrap();
    let b = bounds(&s, img);
    assert!(close(b.x0, 0.0) && close(b.y0, 0.0), "{b:?}");
}

/// Crop Image refuses a `trim` given as text or as another value that is not true or false, and the
/// image stays as it was; so does a null `trim`. Left out, it crops to `rect`.
#[test]
fn crop_image_refuses_a_trim_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, -20.0, -20.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    let before = (undo_len(&s), node(&s, img));
    for p in [
        json!({"trim": "true"}),
        json!({"trim": "false", "rect": [10, 10, 50, 40]}),
        json!({"trim": 1}),
        json!({"trim": null, "rect": [10, 10, 50, 40]}),
    ] {
        refuses_non_boolean(&mut s, "object.cropImage", &p, "trim");
        assert_eq!((undo_len(&s), node(&s, img)), before, "{p}");
    }
    s.execute("object.cropImage", &json!({"rect": [10, 10, 50, 40]})).unwrap();
    let b = bounds(&s, img);
    assert!(close(b.x0, 10.0) && close(b.y0, 10.0) && close(b.width(), 50.0) && close(b.height(), 40.0), "{b:?}");
}

#[test]
fn crop_image_disabled_without_image() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    assert!(matches!(s.execute("object.cropImage", &json!({})), Err(EngineError::Disabled(..))));
}

#[test]
fn mask_image_clips_it_to_its_outline_and_selects_the_clipping_path() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    let img = id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let ib = bounds(&s, img);
    let r = s.execute("object.maskImage", &json!({})).unwrap();
    let (g, p) = (id_of(&r), NodeId(r["path"].as_u64().unwrap()));
    let group = node(&s, g);
    assert!(matches!(group.kind, NodeKind::Group { clip: true, .. }));
    assert_eq!(group.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [img, p]);
    // The clipping path follows the rotated image's outline, so nothing is cut off yet.
    assert!(matches!(node(&s, p).kind, NodeKind::Path { clipping: true, .. }));
    let pb = bounds(&s, p);
    assert!(close(pb.x0, ib.x0) && close(pb.y0, ib.y0) && close(pb.x1, ib.x1) && close(pb.y1, ib.y1), "{pb:?} {ib:?}");
    assert_eq!(s.doc().unwrap().selection.objects, [p]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none() && s.doc().unwrap().doc.node(img).is_some());
    sel(&mut s, &[]);
    assert!(matches!(s.execute("object.maskImage", &json!({})), Err(EngineError::Disabled(..))));
}

#[test]
fn trim_marks_around_selection() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    fill(&mut s, a, "#00ff00");
    s.execute("stroke.set", &json!({"ids": [a.0], "weight": 0})).unwrap();
    sel(&mut s, &[a]);
    let g = id_of(&s.execute("object.createTrimMarks", &json!({"offset": 10, "length": 20})).unwrap());
    let n = node(&s, g);
    assert_eq!(n.children().unwrap().len(), 8);
    assert_eq!(n.name.as_deref(), Some("Trim Marks"));
    let b = n.geometric_bounds().unwrap();
    let vb = s.doc().unwrap().doc.bounds_of(&[a], true).unwrap();
    assert!(close(b.x0, vb.x0 - 30.0) && close(b.y1, vb.y1 + 30.0), "{b:?} {vb:?}");
}

/// Create Trim Marks refuses an offset, length, bleed or weight given as text or as another value
/// that is not a number, around the selection and around the artboards, and makes no marks.
#[test]
fn trim_marks_refuse_a_number_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let calls = [
        ("offset", json!({"offset": "10"})),
        ("length", json!({"length": "20 pt"})),
        ("bleed", json!({"style": "japanese", "bleed": "3"})),
        ("weight", json!({"weight": true})),
        ("offset", json!({"allArtboards": true, "offset": {"value": 10}})),
        ("bleed", json!({"offset": 10, "length": 20, "bleed": null})),
    ];
    for ids in [vec![a], vec![]] {
        sel(&mut s, &ids);
        let before = (undo_len(&s), s.doc().unwrap().doc.layers[0].children().unwrap().len());
        for (key, p) in &calls {
            refuses_non_number(&mut s, "object.createTrimMarks", p, key);
            assert_eq!((undo_len(&s), s.doc().unwrap().doc.layers[0].children().unwrap().len()), before, "{p}");
        }
    }
    s.execute("object.createTrimMarks", &json!({"offset": 10, "length": 20})).unwrap();
}

/// Create Trim Marks refuses an `allArtboards` that is not true or false and a `style` that is not
/// text, around the selection and around the artboards, and makes no marks; a key left out takes the
/// default.
#[test]
fn trim_marks_refuse_a_boolean_or_style_of_the_wrong_kind() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let style = "`style` must be roman or japanese";
    let calls = [
        (json!({"allArtboards": "true"}), "`allArtboards` must be true or false"),
        (json!({"allArtboards": 0}), "`allArtboards` must be true or false"),
        (json!({"style": 5}), style),
        (json!({"allArtboards": true, "style": true}), style),
        (json!({"style": ["roman"]}), style),
        (json!({"allArtboards": null}), "`allArtboards` must be true or false"),
    ];
    for ids in [vec![a], vec![]] {
        sel(&mut s, &ids);
        let before = (undo_len(&s), s.doc().unwrap().doc.layers[0].children().unwrap().len());
        for (p, msg) in &calls {
            let r = s.execute("object.createTrimMarks", p);
            assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
            assert_eq!((undo_len(&s), s.doc().unwrap().doc.layers[0].children().unwrap().len()), before, "{p}");
        }
    }
    s.execute("object.createTrimMarks", &json!({})).unwrap();
}

// ---------- Convert to Shape ----------

#[test]
fn convert_rectangle_path_to_live_shape() {
    let mut s = session();
    let p = id_of(
        &s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 40, "y": 0}, {"x": 40, "y": 20}, {"x": 0, "y": 20}], "closed": true}))
            .unwrap(),
    );
    sel(&mut s, &[p]);
    assert_eq!(s.execute("object.shape.convertToShape", &json!({})).unwrap()["converted"], 1);
    let n = node(&s, p);
    let (Some(LiveShape::Rectangle { w, h, .. }), NodeKind::Path { path, .. }) = (n.live_shape(), &n.kind) else { panic!() };
    assert!(close(*w, 40.0) && close(*h, 20.0));
    assert_eq!(path.bounds(), Some(Rect::new(0.0, 0.0, 40.0, 20.0)));
}

#[test]
fn convert_rotated_rectangle_and_ellipse() {
    let mut s = session();
    let p = id_of(
        &s.execute(
            "path.create",
            &json!({"anchors": [{"x": 50, "y": 0}, {"x": 100, "y": 50}, {"x": 50, "y": 100}, {"x": 0, "y": 50}], "closed": true}),
        )
        .unwrap(),
    );
    let e = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 200, "width": 80, "height": 40})).unwrap());
    sel(&mut s, &[e]);
    s.execute("object.expandShape", &json!({})).unwrap();
    sel(&mut s, &[p, e]);
    assert_eq!(s.execute("object.shape.convertToShape", &json!({})).unwrap()["converted"], 2);
    let b = bounds(&s, p);
    assert!(close(b.x0, 0.0) && close(b.x1, 100.0) && close(b.y1, 100.0), "{b:?}");
    assert!(matches!(node(&s, e).live_shape(), Some(LiveShape::Ellipse { .. })));
}

#[test]
fn convert_to_shape_rejects_other_paths() {
    let mut s = session();
    let p = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 40, "y": 0}, {"x": 10, "y": 20}], "closed": true})).unwrap());
    sel(&mut s, &[p]);
    assert!(s.execute("object.shape.convertToShape", &json!({})).is_err());
}

// ---------- Blend ----------

#[test]
fn blend_make_release_options() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 30.0, 30.0);
    fill(&mut s, a, "#000000");
    fill(&mut s, b, "#ffffff");
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    assert_eq!(undo_len(&s), n + 1);
    let gn = node(&s, g);
    assert!(matches!(gn.kind, NodeKind::Blend { .. }), "live blend");
    let ch = vectorcraft_doc::live::expand_live(&gn);
    assert_eq!(ch.len(), 5);
    // Middle step: halfway in position, size and colour.
    let mid = &ch[2];
    let mb = mid.geometric_bounds().unwrap();
    assert!(close(mb.x0, 50.0) && close(mb.width(), 20.0), "{mb:?}");
    let c = mid.appearance.fill_paint().color().unwrap().to_rgb();
    assert!((c[0] - 0.5).abs() < 1e-3);
    // Options: 1 step.
    s.execute("object.blend.options", &json!({"steps": 1})).unwrap();
    assert_eq!(vectorcraft_doc::live::expand_live(&node(&s, g)).len(), 3);
    // Release: keys only, back in the layer.
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 2);
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert!(s.doc().unwrap().doc.node(a).is_some() && s.doc().unwrap().doc.node(b).is_some());
}

#[test]
fn blend_expand_and_reverse() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 2})).unwrap());
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    assert_eq!(node(&s, g).children().unwrap().last().unwrap().id, a);
    s.execute("object.blend.reverseSpine", &json!({})).unwrap();
    assert!(close(bounds(&s, a).x0, 100.0));
    s.execute("object.blend.expand", &json!({})).unwrap();
    assert!(matches!(node(&s, g).kind, NodeKind::Group { .. }));
    assert!(s.execute("object.blend.release", &json!({})).is_err(), "no longer a blend");
}

// ---------- Artboards ----------

#[test]
fn convert_to_artboards_and_rearrange() {
    let mut s = session();
    let a = rect(&mut s, 900.0, 0.0, 200.0, 100.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("artboard.convertToArtboards", &json!({})).unwrap()["artboards"], 1);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards.len(), 2);
    assert_eq!(d.artboards[1].rect, Rect::new(900.0, 0.0, 1100.0, 100.0));
    assert!(d.node(a).is_none());
    // Art on artboard 2 moves with it.
    let b = rect(&mut s, 950.0, 25.0, 10.0, 10.0);
    s.execute("artboard.rearrange", &json!({"columns": 1, "spacing": 50})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards[1].rect, Rect::new(0.0, 650.0, 200.0, 750.0));
    assert_eq!(bounds(&s, b), Rect::new(50.0, 675.0, 60.0, 685.0));
}

/// Rearrange moves art partly on an artboard, its center on none, with the artboard that owns it,
/// as Move Artboard takes it (#1295); art on no artboard stays.
#[test]
fn rearrange_moves_art_partly_on_an_artboard_with_it() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 200, "height": 100})).unwrap();
    // 50 pt on artboard 2, its center past the artboard's right edge.
    let hanging = rect(&mut s, 1050.0, 20.0, 250.0, 20.0);
    let away = rect(&mut s, 1500.0, 20.0, 50.0, 20.0);
    s.execute("artboard.rearrange", &json!({"columns": 1, "spacing": 50, "moveArtwork": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[1].rect, Rect::new(0.0, 650.0, 200.0, 750.0));
    assert_eq!(bounds(&s, hanging), Rect::new(150.0, 670.0, 400.0, 690.0));
    assert_eq!(bounds(&s, away), Rect::new(1500.0, 20.0, 1550.0, 40.0));
}

/// Convert to Artboards names an artboard one past the highest artboard id the document has, also
/// after a delete of the last artboard or an undo of a new one.
#[test]
fn convert_to_artboards_names_by_the_artboards_the_document_has() {
    let name_after = |change: &dyn Fn(&mut Session)| {
        let mut s = session();
        s.execute("artboard.new", &json!({})).unwrap();
        s.execute("artboard.new", &json!({})).unwrap();
        change(&mut s);
        let a = rect(&mut s, 3000.0, 0.0, 200.0, 100.0);
        sel(&mut s, &[a]);
        s.execute("artboard.convertToArtboards", &json!({})).unwrap();
        s.doc().unwrap().doc.artboards.last().map(|b| b.name.clone()).unwrap()
    };
    assert_eq!(name_after(&|s| _ = s.execute("artboard.delete", &json!({"index": 2})).unwrap()), "Artboard 3");
    assert_eq!(name_after(&|s| _ = s.execute("edit.undo", &json!({})).unwrap()), "Artboard 3");
}

/// Convert to Artboards on several objects gives each new artboard an id above the ids given out
/// before and the deleted artboard's, and names it one past the highest id the artboards have,
/// counting the artboards it has just added. With an artboard whose id is `u32::MAX` (a damaged
/// file), each new artboard takes the smallest free id and the name stays at `u32::MAX`.
#[test]
fn convert_to_artboards_gives_each_object_the_next_id_and_name() {
    let convert = |s: &mut Session| {
        let ids: Vec<NodeId> = (0..3).map(|i| rect(s, 3000.0 + 300.0 * f64::from(i), 0.0, 200.0, 100.0)).collect();
        sel(s, &ids);
        assert_eq!(s.execute("artboard.convertToArtboards", &json!({})).unwrap()["artboards"], 3);
        let d = &s.doc().unwrap().doc;
        d.artboards.iter().map(|a| (a.id, a.name.clone())).collect::<Vec<_>>()
    };
    let named = |pairs: &[(u32, &str)]| pairs.iter().map(|&(id, n)| (id, n.to_string())).collect::<Vec<_>>();

    // Artboards 1 and 2 are left after artboard 3 is deleted, so its id stays given out.
    let mut s = session();
    s.execute("artboard.new", &json!({})).unwrap();
    s.execute("artboard.new", &json!({})).unwrap();
    s.execute("artboard.delete", &json!({"index": 2})).unwrap();
    let ids: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    assert_eq!(ids, [1, 2]);
    let got = convert(&mut s);
    assert_eq!(got, named(&[(1, "Artboard 1"), (2, "Artboard 2"), (4, "Artboard 3"), (5, "Artboard 5"), (6, "Artboard 6")]));

    let mut s = session();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].id = u32::MAX;
    let got = convert(&mut s);
    let top = format!("Artboard {}", u32::MAX);
    assert_eq!(got, named(&[(u32::MAX, "Artboard 1"), (1, &top), (2, &top), (3, &top)]));
}

/// The rectangles of the artboards after the first.
fn added_boards(s: &Session) -> Vec<Rect> {
    s.doc().unwrap().doc.artboards.iter().skip(1).map(|a| a.rect).collect()
}

/// Convert to Artboards moves every edge of each artboard out by the Convert to Artboards Offset, in when it is
/// negative, for several objects in one undo step; `offset` wins over the preference.
#[test]
fn convert_to_artboards_grows_or_shrinks_by_the_offset() {
    for (pref, params, by) in
        [(0.0, json!({}), 0.0), (9.0, json!({}), 9.0), (-9.0, json!({}), -9.0), (9.0, json!({"offset": 4.5}), 4.5), (9.0, json!({"offset": 0}), 0.0)]
    {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "convertToArtboardsOffset", "value": pref})).unwrap();
        let ids = [rect(&mut s, 900.0, 0.0, 200.0, 100.0), rect(&mut s, 1200.0, 50.0, 40.0, 60.0)];
        sel(&mut s, &ids);
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        assert_eq!(s.execute("artboard.convertToArtboards", &params).unwrap()["artboards"], 2);
        let want = [Rect::new(900.0, 0.0, 1100.0, 100.0), Rect::new(1200.0, 50.0, 1240.0, 110.0)].map(|r| r.inflate(by, by));
        assert_eq!(added_boards(&s), want, "preference {pref}, {params}");
        assert!(ids.iter().all(|id| s.doc().unwrap().doc.node(*id).is_none()), "the objects are removed");
        assert_eq!(undo_len(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(*s.doc().unwrap().doc, *before, "one undo step");
    }
}

/// An object that a negative offset leaves no width or height stays and makes no artboard. When that is every object, the
/// command fails and changes nothing, with another message than for objects that have no area.
#[test]
fn convert_to_artboards_keeps_the_objects_a_negative_offset_would_empty() {
    let mut s = session();
    let (large, small) = (rect(&mut s, 900.0, 0.0, 200.0, 100.0), rect(&mut s, 1200.0, 0.0, 200.0, 20.0));
    sel(&mut s, &[large, small]);
    // Exactly half the small object's height leaves it no height.
    let reply = s.execute("artboard.convertToArtboards", &json!({"offset": -10})).unwrap();
    assert_eq!(reply["artboards"], 1);
    assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("1 selected object(s)")), "{reply}");
    assert_eq!(selected(&s), [small], "the object kept stays selected");
    assert_eq!(added_boards(&s), [Rect::new(910.0, 10.0, 1090.0, 90.0)]);
    let d = &s.doc().unwrap().doc;
    assert!(d.node(large).is_none() && d.node(small).is_some());

    let line = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 50, "y2": 0})).unwrap());
    // 30 mm high and 15 mm down: an offset of -15 mm leaves a height of 1.4e-14 pt.
    let mm = 72.0 / 25.4;
    let metric = rect(&mut s, 1500.0, 15.0 * mm, 200.0, 30.0 * mm);
    for (id, params, reason) in [
        (metric, json!({"offset": -15.0 * mm}), "offset is too large"),
        (small, json!({"offset": -10}), "offset is too large"),
        (small, json!({"offset": -1000}), "offset is too large"),
        (line, json!({"offset": -10}), "selection has no area"),
        (line, json!({"offset": 10}), "selection has no area"),
    ] {
        sel(&mut s, &[id]);
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let error = s.execute("artboard.convertToArtboards", &params).unwrap_err().to_string();
        assert!(error.contains(reason), "{params}: {error}");
        assert_eq!(*s.doc().unwrap().doc, *before, "{params}");
        assert_eq!((undo_len(&s), selected(&s)), (undo, vec![id]), "{params}");
    }
}

/// An `offset` that is not a number, and one that makes an artboard larger than `artboard.new` takes, are refused and
/// change nothing.
#[test]
fn convert_to_artboards_refuses_a_bad_offset() {
    let mut s = session();
    let ids = [rect(&mut s, 900.0, 0.0, 200.0, 100.0), rect(&mut s, 1200.0, 0.0, 200.0, 100.0)];
    sel(&mut s, &ids);
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    for (offset, reason) in [
        (json!("9"), "`offset` must be a number"),
        (json!(null), "`offset` must be a number"),
        (json!(true), "`offset` must be a number"),
        (json!(1e300), "width and height must be more than 0 and at most"),
    ] {
        let error = s.execute("artboard.convertToArtboards", &json!({"offset": offset})).unwrap_err().to_string();
        assert!(error.contains(reason), "{offset}: {error}");
        assert_eq!(*s.doc().unwrap().doc, *before, "{offset}");
        assert_eq!(undo_len(&s), undo, "{offset}");
    }
}

/// Rearrange All Artboards refuses `columns` that are not a whole number (a fraction, a negative number or a string),
/// and the artboards stay where they were; 1.0, as the Rearrange All Artboards dialog sends a count, is one column.
#[test]
fn rearrange_refuses_columns_that_are_not_a_whole_number() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let before = (boards(&s), undo_len(&s));
    for (p, msg) in [
        (json!({"columns": 1.5}), "`columns` must be a whole number"),
        (json!({"columns": -1}), "`columns` must be a whole number"),
        (json!({"columns": "1"}), "`columns` must be a number, not \"1\""),
    ] {
        let r = s.execute("artboard.rearrange", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!((boards(&s), undo_len(&s)), before, "{p}");
    }
    let r = s.execute("artboard.rearrange", &json!({"columns": 1.0, "spacing": 50})).unwrap();
    assert_eq!((r["rows"].clone(), r["columns"].clone()), (json!(2), json!(1)));
}

/// Rearrange All Artboards refuses a spacing given as text or as another value that is not a number,
/// and the artboards stay where they were.
#[test]
fn rearrange_refuses_a_spacing_given_as_text() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let before = (boards(&s), undo_len(&s));
    for p in [json!({"spacing": "50"}), json!({"columns": 1, "spacing": "50 pt"}), json!({"layout": "row", "spacing": false})] {
        refuses_non_number(&mut s, "artboard.rearrange", &p, "spacing");
        assert_eq!((boards(&s), undo_len(&s)), before, "{p}");
    }
    s.execute("artboard.rearrange", &json!({"columns": 1, "spacing": 50})).unwrap();
    assert_eq!(boards(&s)[1], Rect::new(0.0, 650.0, 400.0, 950.0));
}

/// Rearrange All Artboards refuses `byColumn`, `moveArtwork` or `patterns` given as text or as
/// another value that is not true or false, and the artboards and the art stay where they were;
/// `moveArtwork: false` leaves the art in place.
#[test]
fn rearrange_refuses_a_boolean_given_as_text() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    let b = rect(&mut s, 1050.0, 25.0, 10.0, 10.0);
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let before = (boards(&s), undo_len(&s), bounds(&s, b));
    for (key, p) in [
        ("byColumn", json!({"byColumn": "true"})),
        ("byColumn", json!({"layout": "row", "byColumn": 1})),
        ("moveArtwork", json!({"moveArtwork": "false"})),
        ("moveArtwork", json!({"columns": 1, "moveArtwork": 0})),
        ("patterns", json!({"patterns": "true"})),
        ("byColumn", json!({"byColumn": null})),
    ] {
        refuses_non_boolean(&mut s, "artboard.rearrange", &p, key);
        assert_eq!((boards(&s), undo_len(&s), bounds(&s, b)), before, "{p}");
    }
    s.execute("artboard.rearrange", &json!({"columns": 1, "spacing": 50, "moveArtwork": false})).unwrap();
    assert_eq!((boards(&s)[1], bounds(&s, b)), (Rect::new(0.0, 650.0, 400.0, 950.0), before.2));
}

/// Fit to Artwork Bounds fits each artboard it is given to the art on it, in one undo step: an
/// object partly on an artboard counts for each artboard it overlaps, art flush with an edge from
/// outside or on no artboard doesn't count, and an artboard with no art stays as it is.
#[test]
fn fit_to_artwork_bounds_fits_each_artboard_to_its_own_art() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    s.execute("artboard.new", &json!({"x": 0, "y": 1000, "width": 300, "height": 300})).unwrap();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    rect(&mut s, 1100.0, 50.0, 100.0, 100.0);
    // Across the gap between artboards 1 and 2.
    rect(&mut s, 700.0, 250.0, 350.0, 30.0);
    // Flush with artboard 1's right edge, and on no artboard.
    rect(&mut s, 800.0, 500.0, 100.0, 50.0);
    rect(&mut s, 3000.0, 3000.0, 10.0, 10.0);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let was = boards(&s);
    let n = undo_len(&s);
    s.execute("artboard.fitToArt", &json!({"indices": [0, 1, 2]})).unwrap();
    assert_eq!(boards(&s), [Rect::new(100.0, 100.0, 1050.0, 280.0), Rect::new(700.0, 50.0, 1200.0, 280.0), was[2]]);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(boards(&s), was);
    assert!(s.execute("artboard.fitToArt", &json!({"index": 2})).is_err(), "no art on artboard 3");
    assert_eq!(boards(&s), was);
    s.execute("artboard.fitToArt", &json!({})).unwrap();
    assert_eq!(boards(&s), [Rect::new(100.0, 100.0, 1050.0, 280.0), was[1], was[2]], "the first artboard by default");
}

/// Artboard Options and Fit to Selected Art fail with `no such artboard` on a whole-number `index`
/// past the last artboard, with "`index` must be a whole number" on one that is negative,
/// fractional or a string, and with `missing index` on a null one, and the artboards stay as they
/// were. Artboard Options needs an `index`; Fit to Selected Art without one fits the first
/// artboard.
#[test]
fn artboard_options_and_fit_to_selected_art_refuse_an_index_that_names_no_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let (was, n) = (boards(&s), undo_len(&s));
    for (index, error) in [
        (json!(99), None),
        (json!(-1), Some("`index` must be a whole number")),
        (json!(1.5), Some("`index` must be a whole number")),
        (json!("1"), Some("`index` must be a whole number")),
        (Value::Null, Some("`index` must be a whole number")),
    ] {
        for (cmd, p) in [("artboard.setProps", json!({"index": index, "width": 300})), ("artboard.fitToSelection", json!({"index": index}))] {
            let want = error.map_or_else(|| "no such artboard".to_string(), |e| format!("invalid parameters for `{cmd}`: {e}"));
            assert_eq!(s.execute(cmd, &p).unwrap_err().to_string(), want, "{cmd} {p}");
        }
    }
    let e = s.execute("artboard.setProps", &json!({"width": 300})).unwrap_err().to_string();
    assert_eq!(e, "invalid parameters for `artboard.setProps`: missing index");
    assert_eq!((boards(&s), undo_len(&s)), (was.clone(), n), "the artboards and the undo steps as they were");
    s.execute("artboard.fitToSelection", &json!({})).unwrap();
    assert_eq!(boards(&s), [Rect::new(100.0, 100.0, 150.0, 150.0), was[1]], "the first artboard by default");
}

// ---------- Edit Colors ----------

#[test]
fn invert_and_convert_colors() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    fill(&mut s, a, "#ff0000");
    sel(&mut s, &[a]);
    s.execute("edit.colors.invert", &json!({"stroke": false})).unwrap();
    assert_eq!(fill_of(&s, a).to_hex(), "#00ffff");
    s.execute("edit.colors.toCMYK", &json!({})).unwrap();
    assert!(matches!(fill_of(&s, a), Color::Cmyk { .. }));
    s.execute("edit.colors.toGrayscale", &json!({})).unwrap();
    assert!(matches!(fill_of(&s, a), Color::Gray { .. }));
    s.execute("edit.colors.toRGB", &json!({})).unwrap();
    assert!(matches!(fill_of(&s, a), Color::Rgb { .. }));
}

#[test]
fn saturate_and_adjust_balance() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": [0.8, 0.4, 0.4]})).unwrap();
    sel(&mut s, &[a]);
    s.execute("edit.colors.saturate", &json!({"intensity": -100})).unwrap();
    let [_, sat, _] = fill_of(&s, a).to_hsb();
    assert!(sat < 1e-4);
    s.execute("edit.colors.adjustBalance", &json!({"r": 10, "g": -10})).unwrap();
    let [r, g, _] = fill_of(&s, a).to_rgb();
    assert!((r - 0.9).abs() < 1e-3 && (g - 0.7).abs() < 1e-3, "{r} {g}");
    assert!(s.execute("edit.colors.adjustBalance", &json!({})).is_err());
}

#[test]
fn blend_colors_horizontally() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|i| rect(&mut s, 200.0 - i as f64 * 100.0, 0.0, 10.0, 10.0)).collect();
    fill(&mut s, ids[2], "#000000"); // leftmost
    fill(&mut s, ids[0], "#ffffff"); // rightmost
    fill(&mut s, ids[1], "#ff0000");
    sel(&mut s, &ids);
    s.execute("edit.colors.blendHorizontally", &json!({})).unwrap();
    assert_eq!(fill_of(&s, ids[1]).to_hex(), "#808080");
    sel(&mut s, &ids[..2]);
    assert!(s.execute("edit.colors.blendVertically", &json!({})).is_err(), "needs three");
}

#[test]
fn blend_front_to_back_uses_stacking() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|_| rect(&mut s, 0.0, 0.0, 10.0, 10.0)).collect();
    fill(&mut s, ids[0], "#000000");
    fill(&mut s, ids[2], "#ffffff");
    sel(&mut s, &ids);
    s.execute("edit.colors.blendFrontToBack", &json!({})).unwrap();
    assert_eq!(fill_of(&s, ids[1]).to_hex(), "#808080");
}

// ---------- Paste without formatting / Find ----------

#[test]
fn paste_without_formatting_resets_text_style() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Bold", "size": 40})).unwrap());
    sel(&mut s, &[t]);
    s.execute("edit.copy", &json!({})).unwrap();
    let n = undo_len(&s);
    let r = s.execute("edit.pasteWithoutFormatting", &json!({})).unwrap();
    let p = NodeId(r["ids"][0].as_u64().unwrap());
    let NodeKind::Text(tt) = &node(&s, p).kind else { panic!() };
    assert_eq!(tt.plain_text(), "Bold");
    assert_eq!(tt.first_style().size, 12.0);
    assert_eq!(undo_len(&s), n + 1);
    // Clipboard keeps its formatting.
    let NodeKind::Text(ct) = &s.clipboard.nodes[0].kind else { panic!() };
    assert_eq!(ct.first_style().size, 40.0);
}

#[test]
fn find_and_replace_options() {
    let mut s = session();
    let a = text(&mut s, "Cat cat catalog");
    let b = text(&mut s, "the CAT");
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog", "wholeWord": true})).unwrap();
    assert_eq!(r["count"], 3);
    assert_eq!(plain(&s, a), "dog dog catalog");
    assert_eq!(plain(&s, b), "the dog");
    let r = s.execute("edit.findReplace", &json!({"find": "Dog", "replace": "x", "matchCase": true})).unwrap();
    assert_eq!(r["count"], 0);
    assert!(s.execute("edit.findReplace", &json!({"find": ""})).is_err());
}

/// Whole Word looks past a change of style: `cat` coloured red inside `catfish`, or at the end of
/// `bobcat`, is part of a word, not a word of its own (#5901). A real word next to a run's end
/// still matches, and without Whole Word the part is replaced as before.
#[test]
fn find_whole_word_is_not_fooled_by_a_style_change_inside_a_word() {
    let styled = |s: &mut Session, t: &str, a: usize, b: usize| {
        let id = text(s, t);
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": a, "end": b, "fill": "#ff0000"})).unwrap();
        let NodeKind::Text(tt) = &node(s, id).kind else { panic!() };
        assert!(tt.runs.len() >= 2, "{t}: two runs");
        id
    };
    let mut s = session();
    let fish = styled(&mut s, "catfish", 0, 3);
    let bob = styled(&mut s, "bobcat", 3, 6);
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "DOG", "wholeWord": true})).unwrap();
    assert_eq!((r["count"].as_u64(), plain(&s, fish), plain(&s, bob)), (Some(0), "catfish".to_string(), "bobcat".to_string()));
    // A word that ends where its run does, at a space or the text's end, is still a word.
    let mut s = session();
    let spaced = styled(&mut s, "cat fish", 0, 3);
    let tail = styled(&mut s, "a cat", 2, 5);
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "DOG", "wholeWord": true})).unwrap();
    assert_eq!((r["count"].as_u64(), plain(&s, spaced), plain(&s, tail)), (Some(2), "DOG fish".to_string(), "a DOG".to_string()));
    // Without Whole Word, the part inside the word is found as before.
    let mut s = session();
    let fish = styled(&mut s, "catfish", 0, 3);
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "DOG"})).unwrap();
    assert_eq!((r["count"].as_u64(), plain(&s, fish)), (Some(1), "DOGfish".to_string()));
}

/// Find and Replace with no ids leaves the type on a locked artboard as it is.
#[test]
fn find_and_replace_leaves_type_on_a_locked_artboard() {
    let mut s = session();
    let a = text(&mut s, "cat");
    let b = id_of(&s.execute("text.create", &json!({"x": 2050, "y": 50, "text": "cat"})).unwrap());
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog"})).unwrap();
    assert_eq!((r["count"].as_u64(), plain(&s, a), plain(&s, b)), (Some(1), "dog".to_string(), "cat".to_string()));
}

/// Find and Replace that replaces each match with the text it is (`CAT` found in `cat`, ignoring
/// case, and replaced by `cat`) records no undo step: the step to redo stays and the document stays
/// unmodified. It still replies with the count, and with no match replaced. A replacement that
/// changes the text is one undo step.
#[test]
fn find_and_replace_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let a = text(&mut s, "cat cat");
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    assert_eq!(s.execute("edit.findReplace", &json!({"find": "CAT", "replace": "cat"})).unwrap(), json!({"count": 2, "replaced": 0}));
    assert_eq!((history(&s), plain(&s, a)), (before, "cat cat".to_string()));
    assert_eq!(s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog"})).unwrap(), json!({"count": 2, "replaced": 2}));
    assert_eq!((history(&s), plain(&s, a)), ((before.0 + 1, 0, true), "dog dog".to_string()));
}

/// Find and Replace with no ids leaves the type inside a locked or hidden group as it is, however
/// deep, as it does for type locked or hidden itself or by its layer (#5900). Find Next skips it
/// too. Unlocked and shown again, the group's type is found and replaced.
#[test]
fn find_and_replace_leaves_type_in_a_locked_or_hidden_group() {
    for prop in ["locked", "hidden"] {
        let mut s = session();
        let free = text(&mut s, "Audit cat");
        let inner = text(&mut s, "Audit cat");
        sel(&mut s, &[inner]);
        let g = id_of(&s.execute("object.group", &json!({})).unwrap());
        sel(&mut s, &[g]);
        let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
        let props = |on: bool| if prop == "locked" { json!({"id": outer.0, "locked": on}) } else { json!({"id": outer.0, "visible": !on}) };
        s.execute("object.setProps", &props(true)).unwrap();
        assert!(node(&s, inner).visible && !node(&s, inner).locked, "{prop}: the type itself is shown and unlocked");
        let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog"})).unwrap();
        assert_eq!((r["count"].as_u64(), plain(&s, free), plain(&s, inner)), (Some(1), "Audit dog".to_string(), "Audit cat".to_string()), "{prop}");
        s.execute("select.none", &json!({})).unwrap();
        assert!(s.execute("edit.findNext", &json!({"find": "cat"})).unwrap()["id"].is_null(), "{prop}: Find Next skips it");
        s.execute("object.setProps", &props(false)).unwrap();
        let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog"})).unwrap();
        assert_eq!((r["count"].as_u64(), plain(&s, inner)), (Some(1), "Audit dog".to_string()), "{prop}: once the group is {prop} no more");
    }
}

#[test]
fn find_next_cycles_through_text_objects() {
    let mut s = session();
    let a = text(&mut s, "apple");
    let _ = text(&mut s, "banana");
    let c = text(&mut s, "pineapple");
    s.execute("select.none", &json!({})).unwrap();
    // From the top of the stacking order down, then round again.
    assert_eq!(id_of(&s.execute("edit.findNext", &json!({"find": "APPLE"})).unwrap()), c);
    assert_eq!(id_of(&s.execute("edit.findNext", &json!({"find": "apple"})).unwrap()), a);
    assert_eq!(id_of(&s.execute("edit.findNext", &json!({"find": "apple"})).unwrap()), c);
    // A selection that starts with a shape goes on after its first type object.
    let shape = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
    sel(&mut s, &[shape, c]);
    assert_eq!(id_of(&s.execute("edit.findNext", &json!({"find": "apple"})).unwrap()), a);
    assert!(s.execute("edit.findNext", &json!({"find": "zzz"})).unwrap()["id"].is_null());
}

/// The match `r` (an `edit.findNext` result) as (object, start, end, index, count).
fn found(r: &Value) -> (u64, u64, u64, u64, u64) {
    let n = |k: &str| r[k].as_u64().unwrap_or_else(|| panic!("no `{k}` in {r}"));
    (n("id"), n("start"), n("end"), n("index"), n("count"))
}

/// Find Next steps through the matches one by one when each call is given the match before it:
/// the objects from the top of the stacking order down, each object's matches in reading order,
/// and round again after the last. Search Backwards visits them the other way. Each match is
/// returned with its bytes and its object is selected; nothing is recorded for undo.
#[test]
fn find_next_steps_through_the_matches_in_both_directions() {
    let mut s = session();
    let bottom = text(&mut s, "cat éa cat");
    let _ = text(&mut s, "dog");
    let top = text(&mut s, "a cat");
    s.execute("select.none", &json!({})).unwrap();
    let before = history(&s);
    let step = |s: &mut Session, from: &Value, backwards: bool| {
        let from = if from.is_null() { Value::Null } else { json!({"id": from["id"], "start": from["start"], "end": from["end"]}) };
        s.execute("edit.findNext", &json!({"find": "cat", "from": from, "backwards": backwards})).unwrap()
    };
    // "é" is two bytes, so the second match of the bottom object is at bytes 8..11.
    let forward = [(top.0, 2, 5, 1, 3), (bottom.0, 0, 3, 2, 3), (bottom.0, 8, 11, 3, 3), (top.0, 2, 5, 1, 3)];
    let mut at = Value::Null;
    for want in forward {
        at = step(&mut s, &at, false);
        assert_eq!((found(&at), selected(&s), at["selected"].clone()), (want, vec![NodeId(want.0)], json!(true)));
    }
    let backward = [(bottom.0, 8, 11, 3, 3), (bottom.0, 0, 3, 2, 3), (top.0, 2, 5, 1, 3), (bottom.0, 8, 11, 3, 3)];
    s.execute("select.none", &json!({})).unwrap();
    let mut at = Value::Null;
    for want in backward {
        at = step(&mut s, &at, true);
        assert_eq!((found(&at), selected(&s)), (want, vec![NodeId(want.0)]));
    }
    assert_eq!(history(&s), before, "finding is no undo step");
    // A `from` in an object the search does not visit starts at the first match.
    let r = s.execute("edit.findNext", &json!({"find": "cat", "from": {"id": 999_999, "start": 0, "end": 0}})).unwrap();
    assert_eq!(found(&r), (top.0, 2, 5, 1, 3));
    // So does a null `from`, with a type object selected.
    sel(&mut s, &[top]);
    let r = s.execute("edit.findNext", &json!({"find": "cat", "from": null})).unwrap();
    assert_eq!(found(&r), (top.0, 2, 5, 1, 3));
    // Nothing found: no match, and the selection stays.
    let r = s.execute("edit.findNext", &json!({"find": "zebra"})).unwrap();
    assert_eq!((r, selected(&s)), (json!({"id": null, "count": 0}), vec![top]));
}

/// Check Hidden Layers and Check Locked Layers: Find Next and Find and Replace leave the type of
/// a hidden layer and of a locked layer alone unless the switch for it is on. A match on such a
/// layer is returned without being selected. A hidden or locked object keeps its type out with
/// the switches on.
#[test]
fn find_and_replace_reach_hidden_and_locked_layers_only_when_asked() {
    for (prop, switch, other) in [("visible", "hiddenLayers", "lockedLayers"), ("locked", "lockedLayers", "hiddenLayers")] {
        let mut s = session();
        let open = text(&mut s, "cat one");
        let layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
        let closed = text(&mut s, "cat two");
        let object = text(&mut s, "cat three");
        let off = |id: NodeId| if prop == "visible" { json!({"id": id.0, "visible": false}) } else { json!({"id": id.0, "locked": true}) };
        s.execute("object.setProps", &off(object)).unwrap();
        s.execute("layer.setProps", &off(layer)).unwrap();
        sel(&mut s, &[open]);
        // Without the switch, and with only the other one, the one reachable match is found.
        for p in [json!({"find": "cat"}), json!({"find": "cat", other: true})] {
            let r = s.execute("edit.findNext", &p).unwrap();
            assert_eq!(found(&r), (open.0, 0, 3, 1, 1), "{prop} {p}");
        }
        // With it, the layer's type is searched (it is above, so it comes first) and not selected.
        s.execute("select.none", &json!({})).unwrap();
        let r = s.execute("edit.findNext", &json!({"find": "cat", switch: true})).unwrap();
        assert_eq!((found(&r), r["selected"].clone(), selected(&s)), ((closed.0, 0, 3, 1, 2), json!(false), vec![]), "{prop}");
        let r = s.execute("edit.findNext", &json!({"find": "cat", switch: true, "from": {"id": closed.0, "start": 0, "end": 3}})).unwrap();
        assert_eq!((found(&r), r["selected"].clone(), selected(&s)), ((open.0, 0, 3, 2, 2), json!(true), vec![open]), "{prop}");
        // Replace All: the same reach.
        let n = undo_len(&s);
        assert_eq!(
            s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog", other: true})).unwrap(),
            json!({"count": 1, "replaced": 1}),
            "{prop}"
        );
        assert_eq!((plain(&s, open), plain(&s, closed), plain(&s, object)), ("dog one".into(), "cat two".into(), "cat three".into()), "{prop}");
        assert_eq!(
            s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog", switch: true})).unwrap(),
            json!({"count": 1, "replaced": 1}),
            "{prop}"
        );
        assert_eq!((plain(&s, closed), plain(&s, object), undo_len(&s)), ("dog two".into(), "cat three".into(), n + 2), "{prop}");
    }
}

/// Replace changes one match, the bytes Find Next returned, as one undo step, and returns the
/// replacement's bytes to go on from. Bytes that are no match are refused, and a match that
/// already reads as the replacement is left with no undo step.
#[test]
fn replace_match_replaces_the_one_match_found() {
    let mut s = session();
    let t = text(&mut s, "cat cat Cat");
    s.execute("select.none", &json!({})).unwrap();
    let first = s.execute("edit.findNext", &json!({"find": "cat"})).unwrap();
    assert_eq!(found(&first), (t.0, 0, 3, 1, 3));
    let n = undo_len(&s);
    let r = s.execute("edit.replaceMatch", &json!({"find": "cat", "replace": "horse", "id": t.0, "start": 0, "end": 3})).unwrap();
    assert_eq!(r, json!({"id": t.0, "start": 0, "end": 5, "replaced": true}));
    assert_eq!((plain(&s, t), undo_len(&s)), ("horse cat Cat".to_string(), n + 1));
    // Replace & Find: on from the replacement, so text put in is not searched again.
    let r = s.execute("edit.replaceMatch", &json!({"find": "cat", "replace": "a cat", "id": t.0, "start": 6, "end": 9})).unwrap();
    let next = s.execute("edit.findNext", &json!({"find": "cat", "from": {"id": r["id"], "start": r["start"], "end": r["end"]}})).unwrap();
    assert_eq!((plain(&s, t), found(&next)), ("horse a cat Cat".to_string(), (t.0, 12, 15, 2, 2)));
    // Match Case decides what a match is.
    let shape = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
    s.execute("select.none", &json!({})).unwrap();
    let before = (history(&s), plain(&s, t));
    for (p, want) in [
        (json!({"find": "cat", "replace": "x", "matchCase": true, "id": t.0, "start": 12, "end": 15}), "at bytes 12..15 of object"),
        (json!({"find": "cat", "replace": "x", "id": t.0, "start": 1, "end": 4}), "at bytes 1..4 of object"),
        (json!({"find": "cat", "replace": "x", "id": t.0, "start": 4, "end": 1}), "at bytes 1..4 of object"),
        (json!({"find": "cat", "replace": "x", "id": t.0, "start": 0}), "missing `end`"),
        (json!({"find": "cat", "replace": "x", "start": 0, "end": 3}), "missing `id`"),
        (json!({"find": "cat", "replace": "x", "id": t.0, "start": "0", "end": 3}), "`start` must be a whole number"),
        (json!({"find": "", "replace": "x", "id": t.0, "start": 0, "end": 3}), "missing `find`"),
        (json!({"find": "cat", "replace": 5, "id": t.0, "start": 8, "end": 11}), "`replace` must be a string"),
        (json!({"find": "cat", "replace": "x", "id": shape.0, "start": 0, "end": 3}), "is not text"),
    ] {
        let r = s.execute("edit.replaceMatch", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains(want)), "{p}: {r:?}");
        assert_eq!((history(&s), plain(&s, t)), before, "{p}");
    }
    let r = s.execute("edit.replaceMatch", &json!({"find": "cat", "replace": "x", "id": 999_999, "start": 0, "end": 3}));
    assert!(matches!(r, Err(EngineError::NoNode(NodeId(999_999)))), "{r:?}");
    // A match that already reads as the replacement: nothing to undo.
    let r = s.execute("edit.replaceMatch", &json!({"find": "CAT", "replace": "Cat", "id": t.0, "start": 12, "end": 15})).unwrap();
    assert_eq!((r, history(&s)), (json!({"id": t.0, "start": 12, "end": 15, "replaced": false}), before.0));
    // Find Next refuses a `from` that is not a match.
    for (from, want) in [
        (json!(5), "missing `id`"),
        (json!({"id": t.0, "start": 2}), "missing `end`"),
        (json!({"id": "x", "start": 0, "end": 1}), "`id` must be a whole number"),
    ] {
        let r = s.execute("edit.findNext", &json!({"find": "cat", "from": from}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains(want)), "{from}: {r:?}");
    }
    for key in ["backwards", "hiddenLayers", "lockedLayers"] {
        let r = s.execute("edit.findNext", &json!({"find": "cat", key: "yes"}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be true or false")), "{key}: {r:?}");
    }
    for key in ["hiddenLayers", "lockedLayers"] {
        let r = s.execute("edit.findReplace", &json!({"find": "cat", key: 1}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be true or false")), "{key}: {r:?}");
    }
}

/// Ruby over text after a replaced match moves with the text, for Replace and for Replace All, as
/// it does when the text is typed.
#[test]
fn find_and_replace_moves_the_ruby_after_a_match() {
    for all in [false, true] {
        let mut s = session();
        let t = text(&mut s, "ab 漢字");
        sel(&mut s, &[t]);
        s.execute("type.ruby", &json!({"text": "かんじ", "start": 3, "end": 9})).unwrap();
        if all {
            s.execute("edit.findReplace", &json!({"find": "ab", "replace": "abcd"})).unwrap();
        } else {
            s.execute("edit.replaceMatch", &json!({"find": "ab", "replace": "abcd", "id": t.0, "start": 0, "end": 2})).unwrap();
        }
        let NodeKind::Text(tt) = &node(&s, t).kind else { panic!() };
        assert_eq!((tt.plain_text().as_str(), tt.ruby.first().map(|r| (r.start, r.end))), ("abcd 漢字", Some((5, 11))), "all: {all}");
    }
}

/// The Type menu's commands and Find and Replace and Find Next refuse a param of the wrong type, or
/// `ids` that name no object, with an error naming the param, and leave the text, the selection and
/// the undo history as they were, even when Insert Character is also given a source it would use
/// first. Only omitted params keep their defaults.
#[test]
fn type_menu_and_find_commands_refuse_a_param_of_the_wrong_type() {
    let mut s = session();
    let t = text(&mut s, "\"cat\" -- cat catalog...");
    let pid = s.execute("path.create", &json!({"d": "M100 300 L500 300"})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("text.createInPath", &json!({"path": pid, "mode": "onPath", "text": "cat", "size": 12, "at": [300, 310]})).unwrap();
    let on_path = id_of(&r);
    select_with_a_step_to_redo(&mut s, &[t, on_path]);
    let before = (history(&s), plain(&s, t), plain(&s, on_path), selected(&s));
    let string = |k: &str| format!("`{k}` must be a string");
    let switch = |k: &str| format!("`{k}` must be true or false");
    let scope = "`scope` must be one of selection, document".to_string();
    let not_a_list = "ids must be an array of non-negative integer object ids".to_string();
    let not_an_id = |entry: usize| format!("`ids` entry {entry} is \"x\", not a non-negative integer object id");
    for (cmd, p, want) in [
        ("edit.findReplace", json!({"find": "cat", "replace": 5}), string("replace")),
        ("edit.findReplace", json!({"find": 5, "replace": "dog"}), string("find")),
        ("edit.findReplace", json!({"find": "CAT", "replace": "dog", "matchCase": "true"}), switch("matchCase")),
        ("edit.findReplace", json!({"find": "cat", "replace": "dog", "wholeWord": "yes"}), switch("wholeWord")),
        ("edit.findReplace", json!({"find": "cat", "replace": "dog", "ids": t.0}), not_a_list),
        ("edit.findReplace", json!({"find": "cat", "replace": "dog", "ids": [t.0, 999_999]}), "no such object id 999999".to_string()),
        ("edit.findReplace", json!({"find": "cat", "replace": "dog", "ids": ["x"]}), not_an_id(0)),
        ("edit.findReplace", json!({"find": "cat", "replace": "dog", "ids": [t.0, "x"]}), not_an_id(1)),
        ("edit.findNext", json!({"find": ["cat"]}), string("find")),
        ("edit.findNext", json!({"find": "cat", "matchCase": 1}), switch("matchCase")),
        ("edit.findNext", json!({"find": "cat", "wholeWord": "false"}), switch("wholeWord")),
        ("type.smartPunctuation", json!({"dashes": "false"}), switch("dashes")),
        ("type.smartPunctuation", json!({"ellipsis": 0}), switch("ellipsis")),
        ("type.smartPunctuation", json!({"quotes": "no"}), switch("quotes")),
        ("type.smartPunctuation", json!({"fiLigatures": 1}), switch("fiLigatures")),
        ("type.smartPunctuation", json!({"flLigatures": "true"}), switch("flLigatures")),
        ("type.smartPunctuation", json!({"spaces": "on"}), switch("spaces")),
        ("type.smartPunctuation", json!({"fractions": [true]}), switch("fractions")),
        ("type.smartPunctuation", json!({"scope": 5}), scope.clone()),
        ("type.smartPunctuation", json!({"scope": "page"}), scope),
        ("type.changeCase", json!({"case": 5}), string("case")),
        ("type.insert", json!({"char": 5}), string("char")),
        ("type.insert", json!({"text": 5}), string("text")),
        ("type.insert", json!({"unicode": 176}), string("unicode")),
        ("type.insert", json!({"char": "bullet", "unicode": 176}), string("unicode")),
        ("type.insert", json!({"code": null, "unicode": "00B0"}), "`code` must be a whole number".to_string()),
        ("type.insert", json!({"text": "x", "code": "a"}), "`code` must be a whole number".to_string()),
        ("type.insert", json!({"text": "x", "code": 1.5}), "`code` must be a whole number".to_string()),
        ("type.pathOptions", json!({"flip": "true"}), switch("flip")),
        ("type.pathOptions", json!({"effect": 1}), string("effect")),
        ("type.pathOptions", json!({"alignToPath": true}), string("alignToPath")),
        ("type.pathOptions", json!({"spacing": "4"}), "`spacing` must be a number, not \"4\"".to_string()),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
        assert_eq!((history(&s), plain(&s, t), plain(&s, on_path), selected(&s)), before, "{cmd} {p}");
    }
    // Omitted sources, switches and ids take their defaults.
    s.execute("type.insert", &json!({"unicode": "00B0", "ids": [on_path.0]})).unwrap();
    assert_eq!(plain(&s, on_path), "cat°");
    let r = s.execute("edit.findReplace", &json!({"find": "cat", "replace": "dog"})).unwrap();
    assert_eq!((r["count"].as_u64(), plain(&s, t), plain(&s, on_path)), (Some(4), "\"dog\" -- dog dogalog...".to_string(), "dog°".to_string()));
}

// ---------- Select ----------

#[test]
fn select_same_font_size_and_fill() {
    let mut s = session();
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 20, "text": "a", "size": 20})).unwrap());
    let b = id_of(&s.execute("text.create", &json!({"x": 0, "y": 60, "text": "b", "size": 20})).unwrap());
    let c = id_of(&s.execute("text.create", &json!({"x": 0, "y": 90, "text": "c", "size": 30, "font": "Inter"})).unwrap());
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.same.fontSize", &json!({})).unwrap()["count"], 2);
    assert_eq!(selected(&s), vec![a, b]);
    sel(&mut s, &[c]);
    assert_eq!(s.execute("select.same.fontFamily", &json!({})).unwrap()["count"], 1);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.same.textFillColor", &json!({})).unwrap()["count"], 3);
    assert_eq!(s.execute("select.same.fontFamilyStyle", &json!({})).unwrap()["count"], 2);
    let r = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    sel(&mut s, &[r]);
    assert!(s.execute("select.same.fontSize", &json!({})).is_err());
}

/// The font Same commands take their reference from the first selected type that can be selected:
/// type that is hidden or locked inside a selected group, on a template layer, or outside the
/// isolated group is passed over.
#[test]
fn select_same_font_skips_type_that_cannot_be_selected() {
    let mut s = session();
    let typed =
        |s: &mut Session, y: f64, font: &str| id_of(&s.execute("text.create", &json!({"x": 0, "y": y, "text": "type", "font": font})).unwrap());
    let hid = typed(&mut s, 20.0, "Arial");
    let courier = typed(&mut s, 60.0, "Courier");
    let arial = typed(&mut s, 100.0, "Arial");
    let other_courier = typed(&mut s, 140.0, "Courier");
    sel(&mut s, &[hid, courier]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let on_template = typed(&mut s, 180.0, "Courier");
    s.execute("layer.setProps", &json!({"id": l2.0, "template": true})).unwrap();
    // Hidden or locked type inside the selected group is not the reference.
    for (on, off) in [
        (json!({"id": hid.0, "visible": false}), json!({"id": hid.0, "visible": true})),
        (json!({"id": hid.0, "locked": true}), json!({"id": hid.0, "locked": false})),
    ] {
        s.execute("layer.setProps", &on).unwrap();
        sel(&mut s, &[g]);
        assert_eq!(s.execute("select.same.fontFamily", &json!({})).unwrap()["count"], 2, "{on}");
        assert_eq!(selected(&s), vec![courier, other_courier], "{on}");
        s.execute("layer.setProps", &off).unwrap();
    }
    // Type on a template layer, selected by id, is not the reference.
    sel(&mut s, &[on_template, arial]);
    s.execute("select.same.fontFamily", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![hid, arial]);
    // Type outside the isolated group is not the reference.
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[arial, courier]);
    s.execute("select.same.fontFamily", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![courier]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // A selection whose only type cannot be selected has no reference.
    for id in [hid, courier] {
        s.execute("layer.setProps", &json!({"id": id.0, "visible": false})).unwrap();
    }
    sel(&mut s, &[g]);
    assert!(s.execute("select.same.fontFamily", &json!({})).is_err());
    assert_eq!(selected(&s), vec![g]);
}

/// A selected layer gives the type on it that can be selected as the reference of the font Same
/// commands: a hidden or locked layer gives none.
#[test]
fn select_same_font_takes_its_reference_from_the_type_on_a_selected_layer() {
    let mut s = session();
    let typed =
        |s: &mut Session, y: f64, font: &str| id_of(&s.execute("text.create", &json!({"x": 0, "y": y, "text": "type", "font": font})).unwrap());
    let arial = typed(&mut s, 20.0, "Arial");
    let courier = typed(&mut s, 60.0, "Courier");
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let on_layer = typed(&mut s, 100.0, "Courier");
    sel(&mut s, &[l2]);
    assert_eq!(s.execute("select.same.fontFamily", &json!({})).unwrap()["count"], 2);
    let mut got = selected(&s);
    got.sort();
    let mut want = vec![courier, on_layer];
    want.sort();
    assert_eq!(got, want);
    assert!(!selected(&s).contains(&arial));
    for (off, on) in [
        (json!({"id": l2.0, "visible": false}), json!({"id": l2.0, "visible": true})),
        (json!({"id": l2.0, "locked": true}), json!({"id": l2.0, "locked": false})),
    ] {
        s.execute("layer.setProps", &off).unwrap();
        sel(&mut s, &[l2]);
        assert!(s.execute("select.same.fontFamily", &json!({})).is_err(), "{off}");
        s.execute("layer.setProps", &on).unwrap();
    }
}

/// A selected layer that holds the isolated group gives the type inside that group as the
/// reference of the font Same commands, and not the type on the layer outside it.
#[test]
fn select_same_font_takes_its_reference_from_the_isolated_group_on_a_selected_layer() {
    let mut s = session();
    let typed =
        |s: &mut Session, y: f64, font: &str| id_of(&s.execute("text.create", &json!({"x": 0, "y": y, "text": "type", "font": font})).unwrap());
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let outside = typed(&mut s, 20.0, "Arial");
    let courier = typed(&mut s, 60.0, "Courier");
    let other_courier = typed(&mut s, 100.0, "Courier");
    sel(&mut s, &[courier, other_courier]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[l2]);
    assert_eq!(s.execute("select.same.fontFamily", &json!({})).unwrap()["count"], 2);
    let mut got = selected(&s);
    got.sort();
    let mut want = vec![courier, other_courier];
    want.sort();
    assert_eq!(got, want);
    assert!(!got.contains(&outside));
}

/// A template sublayer inside a selected sublayer of the isolated layer gives no type for the
/// reference of the font Same commands, so the reference is the first type that can be selected.
#[test]
fn select_same_font_ignores_type_on_a_template_sublayer_inside_the_isolated_layer() {
    let mut s = session();
    let typed =
        |s: &mut Session, y: f64, font: &str| id_of(&s.execute("text.create", &json!({"x": 0, "y": y, "text": "type", "font": font})).unwrap());
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": l2.0})).unwrap());
    let template = id_of(&s.execute("layer.newSublayer", &json!({"parent": sub.0, "bottom": true})).unwrap());
    s.execute("layer.setCurrent", &json!({"id": template.0})).unwrap();
    let on_template = typed(&mut s, 20.0, "Arial");
    s.execute("layer.setProps", &json!({"id": template.0, "template": true})).unwrap();
    s.execute("layer.setProps", &json!({"id": template.0, "locked": false})).unwrap();
    assert!(s.doc().unwrap().doc.node(template).is_some_and(|n| n.is_template() && !n.locked));
    s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
    let courier = typed(&mut s, 60.0, "Courier");
    let other_courier = typed(&mut s, 100.0, "Courier");
    let arial = typed(&mut s, 140.0, "Arial");
    let doc = &s.doc().unwrap().doc;
    let order: Vec<NodeId> = doc.node(sub).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(order, vec![template, courier, other_courier, arial]);
    assert!(doc.ancestry(on_template).unwrap().contains(&template), "{:?}", doc.ancestry(on_template));
    s.execute("object.isolate", &json!({"id": l2.0})).unwrap();
    sel(&mut s, &[sub]);
    assert_eq!(s.doc().unwrap().isolation, Some(l2));
    assert_eq!(s.execute("select.same.fontFamily", &json!({})).unwrap()["count"], 2);
    let mut got = selected(&s);
    got.sort();
    let mut want = vec![courier, other_courier];
    want.sort();
    assert_eq!(got, want);
    assert!(!got.contains(&arial) && !got.contains(&on_template));
}

/// Select › Same › Symbol Instance takes its reference from the first selected object that can be
/// selected: an instance that is hidden, locked, on a template layer or outside the isolated group
/// is passed over.
#[test]
fn select_same_symbol_instance_skips_objects_that_cannot_be_selected() {
    const C: &str = "select.same.symbolInstance";
    let mut s = session();
    let place = |s: &mut Session, name: &str, x: f64| id_of(&s.execute("symbol.place", &json!({"name": name, "x": x, "y": 200})).unwrap());
    rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let a1 = id_of(&s.execute("symbol.new", &json!({"name": "A"})).unwrap());
    rect(&mut s, 50.0, 0.0, 20.0, 20.0);
    let b1 = id_of(&s.execute("symbol.new", &json!({"name": "B"})).unwrap());
    let a2 = place(&mut s, "A", 100.0);
    let b2 = place(&mut s, "B", 200.0);
    // A hidden or locked instance of A, selected first, is not the reference.
    for (on, off) in [
        (json!({"id": a1.0, "visible": false}), json!({"id": a1.0, "visible": true})),
        (json!({"id": a1.0, "locked": true}), json!({"id": a1.0, "locked": false})),
    ] {
        s.execute("layer.setProps", &on).unwrap();
        sel(&mut s, &[a1, b1]);
        assert_eq!(s.execute(C, &json!({})).unwrap()["count"], 2, "{on}");
        assert_eq!(selected(&s), vec![b1, b2], "{on}");
        s.execute("layer.setProps", &off).unwrap();
    }
    // An instance on a template layer, selected by id, is not the reference.
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let on_template = place(&mut s, "A", 300.0);
    s.execute("layer.setProps", &json!({"id": l2.0, "template": true})).unwrap();
    sel(&mut s, &[on_template, b1]);
    s.execute(C, &json!({})).unwrap();
    assert_eq!(selected(&s), vec![b1, b2]);
    // An instance outside the isolated group is not the reference.
    sel(&mut s, &[b1, b2]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[a2, b1]);
    s.execute(C, &json!({})).unwrap();
    assert_eq!(selected(&s), vec![b1, b2]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // A selection whose only objects cannot be selected has no reference.
    s.execute("layer.setProps", &json!({"id": a1.0, "visible": false})).unwrap();
    sel(&mut s, &[a1, on_template]);
    assert!(s.execute(C, &json!({})).is_err());
    assert_eq!(selected(&s), vec![a1, on_template]);
}

/// Select › Same › Symbol Instance takes as its reference the first selected object that can be
/// selected, whatever its kind: an instance inside a selected group, and an instance just placed
/// on a locked artboard while it stays selected. A first object that is not an instance matches
/// nothing, so the selection is cleared.
#[test]
fn select_same_symbol_instance_reference_can_be_any_selectable_object() {
    const C: &str = "select.same.symbolInstance";
    let mut s = session();
    let place = |s: &mut Session, name: &str, x: f64| id_of(&s.execute("symbol.place", &json!({"name": name, "x": x, "y": 200})).unwrap());
    rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let a1 = id_of(&s.execute("symbol.new", &json!({"name": "A"})).unwrap());
    rect(&mut s, 50.0, 0.0, 20.0, 20.0);
    let b1 = id_of(&s.execute("symbol.new", &json!({"name": "B"})).unwrap());
    let b2 = place(&mut s, "B", 200.0);
    let plain = rect(&mut s, 0.0, 100.0, 20.0, 20.0);
    // A path selected before an instance is the reference, and no instance matches it.
    sel(&mut s, &[plain, b1]);
    assert_eq!(s.execute(C, &json!({})).unwrap()["count"], 0);
    assert!(selected(&s).is_empty());
    // An instance inside a group, selected on its own, is the reference.
    sel(&mut s, &[b1, plain]);
    s.execute("object.group", &json!({})).unwrap();
    sel(&mut s, &[b1]);
    assert_eq!(s.execute(C, &json!({})).unwrap()["count"], 2);
    let mut got = selected(&s);
    got.sort();
    let mut want = vec![b1, b2];
    want.sort();
    assert_eq!(got, want);
    // An instance placed on a locked artboard is the reference while it stays selected.
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let a2 = place(&mut s, "A", 1100.0);
    assert_eq!(selected(&s), vec![a2]);
    assert_eq!(s.execute(C, &json!({})).unwrap()["count"], 2);
    assert_eq!(selected(&s), vec![a1, a2]);
}

/// Select › Same › Text Fill & Stroke Color selects the type with characters whose fill and stroke
/// both match the first character of the selected type: the same fill with another stroke, or the
/// same stroke with another fill, is left out, and in type with several runs one run has to match
/// both.
#[test]
fn select_same_text_fill_and_stroke_color_needs_both_to_match() {
    let mut s = session();
    let typed = |s: &mut Session, y: f64, fill: &str, stroke: &str| {
        let id = id_of(&s.execute("text.create", &json!({"x": 0, "y": y, "text": "type"})).unwrap());
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 4, "fill": fill, "stroke": stroke})).unwrap();
        id
    };
    let (red, blue, green) = ("#ff0000", "#0000ff", "#00ff00");
    let a = typed(&mut s, 20.0, red, blue);
    let both = typed(&mut s, 60.0, red, blue);
    let same_fill = typed(&mut s, 100.0, red, green);
    let same_stroke = typed(&mut s, 140.0, green, blue);
    // Mixed runs: "ty" matches both; the other runs do not.
    let mixed = typed(&mut s, 180.0, green, green);
    s.execute("text.setRangeStyle", &json!({"id": mixed.0, "start": 0, "end": 2, "fill": red, "stroke": blue})).unwrap();
    // Mixed runs where one run has the fill and another the stroke: no run matches both.
    let split = typed(&mut s, 220.0, green, green);
    s.execute("text.setRangeStyle", &json!({"id": split.0, "start": 0, "end": 2, "fill": red})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": split.0, "start": 2, "end": 4, "stroke": blue})).unwrap();
    let r = rect(&mut s, 300.0, 0.0, 5.0, 5.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "color": red})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.same.textFillAndStrokeColor", &json!({})).unwrap()["count"], 3);
    assert_eq!(selected(&s), vec![a, both, mixed]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "selecting adds no undo step");
    // The single-attribute commands take the type that matches one of the two.
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.same.textFillColor", &json!({})).unwrap()["count"], 5);
    assert_eq!(selected(&s), vec![a, both, same_fill, mixed, split]);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.same.textStrokeColor", &json!({})).unwrap()["count"], 5);
    assert_eq!(selected(&s), vec![a, both, same_stroke, mixed, split]);
    // With no type selected the command reports it.
    sel(&mut s, &[r]);
    assert!(s.execute("select.same.textFillAndStrokeColor", &json!({})).is_err());
}

#[test]
fn select_same_character_colors_ignore_empty_text() {
    let mut s = session();
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 20, "text": "a"})).unwrap());
    let b = id_of(&s.execute("text.create", &json!({"x": 0, "y": 40, "text": "b"})).unwrap());
    let empty = id_of(&s.execute("text.create", &json!({"x": 0, "y": 60, "text": ""})).unwrap());
    for cmd in ["select.same.textFillColor", "select.same.textStrokeColor", "select.same.textFillAndStrokeColor"] {
        sel(&mut s, &[a]);
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(selected(&s), vec![a, b], "{cmd}: empty object {empty:?}");
    }
}

#[test]
fn select_same_link_block_series_selects_the_frames_of_a_thread() {
    let mut s = session();
    let frame = |s: &mut Session, x: f64, y: f64| {
        id_of(&s.execute("text.create", &json!({"x": x, "y": y, "text": "words ".repeat(40), "area": {"width": 80, "height": 30}})).unwrap())
    };
    let (a, b, c) = (frame(&mut s, 10.0, 10.0), frame(&mut s, 110.0, 10.0), frame(&mut s, 210.0, 10.0));
    sel(&mut s, &[a, b, c]);
    s.execute("text.thread.create", &json!({})).unwrap();
    let (d, e) = (frame(&mut s, 10.0, 200.0), frame(&mut s, 110.0, 200.0));
    sel(&mut s, &[d, e]);
    s.execute("text.thread.create", &json!({})).unwrap();
    let lone = text(&mut s, "alone");
    let r = rect(&mut s, 300.0, 300.0, 10.0, 10.0);
    let undo = s.doc().unwrap().history.undo.len();
    // The middle frame of the first thread selects that thread's three frames, in thread order.
    sel(&mut s, &[b]);
    assert_eq!(s.execute("select.same.linkBlockSeries", &json!({})).unwrap()["count"], 3);
    assert_eq!(selected(&s), vec![a, b, c]);
    // Frames of two threads select both threads.
    sel(&mut s, &[c, e]);
    assert_eq!(s.execute("select.same.linkBlockSeries", &json!({})).unwrap()["count"], 5);
    // Type in no thread selects itself; a path beside it is left out.
    sel(&mut s, &[lone, r]);
    assert_eq!(s.execute("select.same.linkBlockSeries", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![lone]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "selecting adds no undo step");
    // With no type selected the command is not available.
    sel(&mut s, &[r]);
    assert!(s.execute("select.same.linkBlockSeries", &json!({})).is_err());
    // A selected group counts the type inside it, but not hidden or locked type.
    let box_ = rect(&mut s, 400.0, 400.0, 10.0, 10.0);
    sel(&mut s, &[d, box_]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[g]);
    assert!(find_command("select.same.linkBlockSeries").unwrap().info(&s).enabled);
    assert_eq!(s.execute("select.same.linkBlockSeries", &json!({})).unwrap()["count"], 2);
    assert_eq!(selected(&s), vec![d, e]);
    for props in [json!({"id": d.0, "visible": false}), json!({"id": d.0, "visible": true, "locked": true})] {
        s.execute("layer.setProps", &props).unwrap();
        sel(&mut s, &[g]);
        assert!(!find_command("select.same.linkBlockSeries").unwrap().info(&s).enabled, "{props}");
        assert!(s.execute("select.same.linkBlockSeries", &json!({})).is_err(), "{props}");
        assert_eq!(selected(&s), vec![g], "{props}");
    }
    s.execute("layer.setProps", &json!({"id": d.0, "locked": false})).unwrap();
    // A frame on a hidden layer, selected by id, is not type to start from.
    let l1 = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": l1.0, "visible": false})).unwrap();
    sel(&mut s, &[a]);
    assert!(!find_command("select.same.linkBlockSeries").unwrap().info(&s).enabled);
    assert!(s.execute("select.same.linkBlockSeries", &json!({})).is_err());
    s.execute("layer.setProps", &json!({"id": l1.0, "visible": true})).unwrap();
    // In an isolated group, only the frames inside it count and are selected.
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[d]);
    assert_eq!(s.execute("select.same.linkBlockSeries", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![d]);
    sel(&mut s, &[a]);
    assert!(!find_command("select.same.linkBlockSeries").unwrap().info(&s).enabled);
    assert!(s.execute("select.same.linkBlockSeries", &json!({})).is_err());
}

/// #1737: Select > Same reads type's fill and stroke from its characters (the first run), so type
/// matches type and paths both ways.
#[test]
fn select_same_paint_reads_type_characters() {
    let mut s = session();
    let t1 = text(&mut s, "a");
    let t2 = text(&mut s, "b");
    let t3 = text(&mut s, "c");
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let q = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[t1, t2, r]);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    sel(&mut s, &[t3, q]);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    sel(&mut s, &[t1, r]);
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    sel(&mut s, &[t3]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let q_stroke = node(&s, q).appearance;
    assert_eq!((q_stroke.stroke_paint(), q_stroke.stroke_width()), (Paint::solid(Color::BLACK), 1.0));

    let same = |s: &mut Session, from: NodeId, cmd: &str| {
        sel(s, &[from]);
        s.execute(cmd, &json!({})).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    assert_eq!(same(&mut s, t1, "select.same.fillColor"), vec![t1, t2, r]);
    assert_eq!(same(&mut s, q, "select.same.fillColor"), vec![t3, q]);
    assert_eq!(same(&mut s, r, "select.same.strokeColor"), vec![t1, r]);
    assert_eq!(same(&mut s, t3, "select.same.strokeColor"), vec![t3, q]);
    assert_eq!(same(&mut s, q, "select.same.strokeWeight"), vec![t3, q]);
    assert_eq!(same(&mut s, t1, "select.same.fillAndStroke"), vec![t1, r]);
}

/// Select > Same matches a compound path on its own paint, as a whole: never its member paths.
/// When a member path is selected first, the other objects are compared with its compound path.
#[test]
fn select_same_matches_compound_paths_on_their_own_paint() {
    let mut s = session();
    let [a, b] = [0.0, 20.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    let outer = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    let inner = rect(&mut s, 110.0, 10.0, 20.0, 20.0);
    let r = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    for id in [a, b, outer, inner] {
        fill(&mut s, id, "#000000");
    }
    fill(&mut s, r, "#ff0000");
    sel(&mut s, &[outer, inner]);
    let c = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let same = |s: &mut Session, from: NodeId, cmd: &str| {
        sel(s, &[from]);
        s.execute(cmd, &json!({})).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    for from in [a, c, outer] {
        assert_eq!(same(&mut s, from, "select.same.fillColor"), vec![a, b, c], "from {from:?}");
    }
    assert_eq!(same(&mut s, inner, "select.same.shapeType"), vec![c]);
    fill(&mut s, c, "#ff0000");
    assert_eq!(same(&mut s, a, "select.same.fillColor"), vec![a, b]);
    assert_eq!(same(&mut s, r, "select.same.fillColor"), vec![r, c]);
    // Isolated in the compound path, its member paths are the objects to match.
    s.execute("object.isolate", &json!({"id": c.0})).unwrap();
    assert_eq!(same(&mut s, outer, "select.same.shapeType"), vec![outer, inner]);
}

/// Select > Same compares the other objects with the first selected object that can be selected:
/// one that is hidden or locked, on a template layer, or outside the isolated group is passed
/// over. A selection that holds no such object has nothing to compare with.
#[test]
fn select_same_skips_a_reference_that_cannot_be_selected() {
    let mut s = session();
    let [red, blue, other_blue, other_red, grouped_red] = [0.0, 20.0, 40.0, 60.0, 80.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    for id in [red, other_red, grouped_red] {
        fill(&mut s, id, "#ff0000");
    }
    for id in [blue, other_blue] {
        fill(&mut s, id, "#0000ff");
    }
    let same = |s: &mut Session, from: &[NodeId], cmd: &str| {
        sel(s, from);
        assert_eq!(selected(s), from, "select.set keeps {from:?}");
        s.execute(cmd, &json!({})).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    // A hidden or locked red path selected first is not the reference.
    for (on, off) in [
        (json!({"id": red.0, "visible": false}), json!({"id": red.0, "visible": true})),
        (json!({"id": red.0, "locked": true}), json!({"id": red.0, "locked": false})),
    ] {
        s.execute("layer.setProps", &on).unwrap();
        for cmd in ["select.same.fillColor", "select.same.fillAndStroke"] {
            assert_eq!(same(&mut s, &[red, blue], cmd), vec![blue, other_blue], "{cmd} {on}");
        }
        s.execute("layer.setProps", &off).unwrap();
    }
    // A red path on a template layer is not the reference.
    let l2 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let on_template = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    fill(&mut s, on_template, "#ff0000");
    s.execute("layer.setProps", &json!({"id": l2.0, "template": true})).unwrap();
    assert_eq!(same(&mut s, &[on_template, blue], "select.same.fillColor"), vec![blue, other_blue]);
    // A red path outside the isolated group is not the reference.
    sel(&mut s, &[blue, grouped_red]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert_eq!(same(&mut s, &[other_red, blue], "select.same.fillColor"), vec![blue]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // With no object that can be selected, there is nothing to compare with, and the selection stays.
    s.execute("layer.setProps", &json!({"id": red.0, "visible": false})).unwrap();
    sel(&mut s, &[red, on_template]);
    let r = s.execute("select.same.fillColor", &json!({}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == "nothing selected"), "{r:?}");
    assert_eq!(selected(&s), vec![red, on_template]);
}

/// Select > Same > Fill Color and Fill & Stroke from a Live Paint face select the faces of that
/// Live Paint group with the same fill, and nothing outside it. From an object outside every Live
/// Paint group, they select no face.
#[test]
fn select_same_fill_keeps_live_paint_faces_to_their_group() {
    let mut s = session();
    let live = |s: &mut Session, y: f64| {
        let a = rect(s, 0.0, y, 100.0, 100.0);
        let b = rect(s, 50.0, y, 100.0, 100.0);
        sel(s, &[a, b]);
        id_of(&s.execute("livePaint.make", &json!({})).unwrap())
    };
    let paint = |s: &mut Session, g: NodeId, x: f64, y: f64, hex: &str| {
        NodeId(s.execute("livePaint.fill", &json!({"group": g.0, "point": [x, y], "color": hex})).unwrap()["face"].as_u64().unwrap())
    };
    let g1 = live(&mut s, 0.0);
    let g2 = live(&mut s, 300.0);
    let [left, right] = [25.0, 125.0].map(|x| paint(&mut s, g1, x, 50.0, "#ff0000"));
    let middle = paint(&mut s, g1, 75.0, 50.0, "#0000ff");
    let other = paint(&mut s, g2, 25.0, 350.0, "#ff0000");
    let [r1, r2] = [400.0, 450.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    for r in [r1, r2] {
        fill(&mut s, r, "#ff0000");
        s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
    }
    let same = |s: &mut Session, from: NodeId, cmd: &str| {
        sel(s, &[from]);
        s.execute(cmd, &json!({})).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    for cmd in ["select.same.fillColor", "select.same.fillAndStroke"] {
        let mut faces = vec![left, right];
        faces.sort();
        assert_eq!(same(&mut s, left, cmd), faces, "{cmd} from a face");
        assert_eq!(same(&mut s, middle, cmd), vec![middle], "{cmd} from the blue face");
        assert_eq!(same(&mut s, other, cmd), vec![other], "{cmd} from the other group's face");
        assert_eq!(same(&mut s, r1, cmd), vec![r1, r2], "{cmd} from a path outside");
    }
}

/// Select Similar Objects (`select.similar`) runs the Select > Same command of the attribute it is
/// given and keeps that attribute for its next run without one; `all`, the attribute until one is
/// given, matches the fill and stroke colours, the stroke weight, the opacity and the blending mode
/// together. An unknown attribute is an error that keeps the selection and the kept attribute.
#[test]
fn select_similar_selects_by_the_kept_attribute() {
    let mut s = session();
    let [a, b, faded, heavy, multiplied, blue] = [0.0, 20.0, 40.0, 60.0, 80.0, 100.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    for id in [a, b, faded, heavy, multiplied] {
        fill(&mut s, id, "#ff0000");
    }
    fill(&mut s, blue, "#0000ff");
    s.execute("transparency.set", &json!({"ids": [faded.0], "opacity": 50, "item": null})).unwrap();
    s.execute("transparency.set", &json!({"ids": [multiplied.0], "blend": "multiply", "item": null})).unwrap();
    sel(&mut s, &[heavy]);
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let similar = |s: &mut Session, p: Value| {
        sel(s, &[a]);
        let r = s.execute("select.similar", &p).unwrap();
        let mut v = selected(s);
        v.sort();
        assert_eq!(r["count"], v.len(), "{p}");
        (r["by"].as_str().unwrap().to_string(), v)
    };
    assert_eq!(s.select_similar, "all");
    assert_eq!(similar(&mut s, json!({})), ("all".into(), vec![a, b]));
    assert_eq!(similar(&mut s, json!({"by": "fillColor"})), ("fillColor".into(), vec![a, b, faded, heavy, multiplied]));
    assert_eq!(similar(&mut s, json!({})), ("fillColor".into(), vec![a, b, faded, heavy, multiplied]));
    // The journal, and an action recorded around it, keep the attribute used.
    let last = s.journal.last().unwrap();
    assert_eq!((last.0.as_str(), &last.1), ("select.similar", &json!({"by": "fillColor"})));
    assert_eq!(similar(&mut s, json!({"by": "opacity"})), ("opacity".into(), vec![a, b, heavy, multiplied, blue]));
    assert_eq!(similar(&mut s, json!({"by": "blendingMode"})), ("blendingMode".into(), vec![a, b, faded, heavy, blue]));
    assert_eq!(similar(&mut s, json!({"by": "strokeWeight"})), ("strokeWeight".into(), vec![a, b, faded, multiplied, blue]));
    assert_eq!(similar(&mut s, json!({"by": "all"})).1, vec![a, b]);
    // Select > Reselect repeats `all`, whichever attribute is kept by then.
    s.select_similar = "fillColor";
    s.execute("select.reselect", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    // Every attribute names a command that runs. A path with no graphic style has none to match,
    // which is an error that keeps the attribute as it was.
    for (by, _) in crate::cmd::SIMILAR {
        sel(&mut s, &[a]);
        let was = s.select_similar;
        let r = s.execute("select.similar", &json!({ "by": by }));
        if by == "graphicStyle" {
            assert!(r.is_err(), "{r:?}");
            assert_eq!(s.select_similar, was);
        } else {
            r.unwrap_or_else(|e| panic!("{by}: {e:?}"));
            assert_eq!(s.select_similar, by);
        }
    }
    // An unknown or malformed attribute changes nothing.
    s.select_similar = "opacity";
    for bad in [json!("color"), json!(""), json!("FillColor"), json!(3), json!(true), json!(["all"])] {
        sel(&mut s, &[a]);
        let r = s.execute("select.similar", &json!({ "by": bad }));
        assert!(matches!(r, Err(EngineError::BadParams { .. })), "{bad}: {r:?}");
        assert_eq!((selected(&s), s.select_similar), (vec![a], "opacity"), "{bad}");
    }
    // With nothing selected it does not run, and keeps the attribute.
    sel(&mut s, &[]);
    assert!(s.execute("select.similar", &json!({"by": "fillColor"})).is_err());
    assert_eq!(s.select_similar, "opacity");
}

/// Select by Color needs no object to start from: it matches fills and strokes as
/// `document.inspect` reports them, `#rrggbb`.
#[test]
fn select_color_matches_fill_and_stroke_without_a_selection() {
    let mut s = session();
    let [a, b, c] = [0.0, 20.0, 40.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    let t = text(&mut s, "a");
    fill(&mut s, a, "#000000");
    fill(&mut s, t, "#000000");
    // A grey as a PDF stores it reads as #fefefe.
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": [0.996, 0.996, 0.996]})).unwrap();
    fill(&mut s, c, "#ff0000");
    s.execute("paint.setStroke", &json!({"ids": [a.0, c.0], "color": "#0000ff"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let pick = |s: &mut Session, p: Value| {
        s.execute("select.color", &p).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    assert_eq!(pick(&mut s, json!({"fill": "#000000"})), vec![a, t]);
    assert_eq!(pick(&mut s, json!({"fill": "#fefefe"})), vec![b]);
    assert_eq!(pick(&mut s, json!({"stroke": "#0000ff"})), vec![a, c]);
    assert_eq!(pick(&mut s, json!({"fill": "#000000", "stroke": "#0000ff"})), vec![a]);
    // Select > Reselect repeats it.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.reselect", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a]);
    // A compound path reads as its own paint, never its members'.
    let outer = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    let inner = rect(&mut s, 110.0, 10.0, 20.0, 20.0);
    fill(&mut s, outer, "#000000");
    fill(&mut s, inner, "#000000");
    sel(&mut s, &[outer, inner]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    assert_eq!(pick(&mut s, json!({"fill": "#000000"})), vec![a, t, compound]);
    fill(&mut s, compound, "#ff0000");
    assert_eq!(pick(&mut s, json!({"fill": "#000000"})), vec![a, t]);
    assert_eq!(pick(&mut s, json!({"fill": "#ff0000"})), vec![c, compound]);
    // Type without characters reads as the default character fill, black.
    let empty = text(&mut s, "x");
    if let Some(NodeKind::Text(t)) = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(empty).map(|n| &mut n.kind) {
        t.runs.clear();
    }
    assert_eq!(pick(&mut s, json!({"fill": "#000000"})), vec![a, t, empty]);
    assert!(s.execute("select.color", &json!({})).is_err());
    assert!(s.execute("select.color", &json!({"fill": "not a colour"})).is_err());
    assert!(s.execute("select.color", &json!({"fill": "#00000080"})).is_err(), "a hex color with an alpha part");
    assert!(s.execute("select.color", &json!({"stroke": "#ff000080"})).is_err(), "a hex color with an alpha part");
}

#[test]
fn select_direction_handles_selects_all_anchors() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.object.directionHandles", &json!({})).unwrap()["anchors"], 4);
    assert_eq!(s.doc().unwrap().selection.anchors.get(&a).unwrap().len(), 4);
}

/// `select.anchorsMany` keeps the handles that Direction Handles shows while the same anchors stay selected.
#[test]
fn direction_handles_stay_when_a_selected_anchor_is_added_again() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0));
    let mut pick = |mode: &str, id: vectorcraft_doc::NodeId| {
        sel(&mut s, &[a]);
        s.execute("select.object.directionHandles", &json!({})).unwrap();
        s.execute("select.anchorsMany", &json!({"mode": mode, "items": [{"id": id.0, "anchors": [[0, 0]]}]})).unwrap();
        let selection = &s.doc().unwrap().selection;
        (selection.direction_handles, selection.anchors.get(&a).map(|picked| picked.len()))
    };
    assert_eq!(pick("add", a), (true, Some(4)));
    assert_eq!(pick("subtract", a), (false, Some(3)));
    // Another path's anchor joins, and this one is selected as it was.
    assert!(!pick("add", b).0);
    let show = |mode: &str| json!({"mode": mode, "directionHandles": true, "items": [{"id": b.0, "anchors": [[0, 1]]}]});
    assert!(s.execute("select.anchorsMany", &show("add")).is_err());
    s.execute("select.anchorsMany", &show("set")).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert_eq!((selection.direction_handles, &selection.objects, selection.anchors[&b].len()), (true, &vec![b], 1));
    s.execute("select.anchorsMany", &show("replace")).unwrap();
    assert!(s.doc().unwrap().selection.direction_handles);
    let with_segment = json!({"mode": "replace", "directionHandles": true, "items": [{"id": b.0, "anchors": [], "segments": [[0, 1]]}]});
    assert!(s.execute("select.anchorsMany", &with_segment).unwrap_err().to_string().contains("not both"));
    // A listed path that is not selected stays so, and the other one shows its handles.
    let beside = json!({"mode": "replace", "directionHandles": true, "items": [{"id": a.0, "anchors": [[0, 0]]}, {"id": b.0, "anchors": [[0, 2]]}]});
    s.execute("select.anchorsMany", &beside).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert_eq!((selection.direction_handles, &selection.objects), (true, &vec![b]));
    // A group beside the path keeps the option from changing the selection.
    let (c, d) = (rect(&mut s, 40.0, 0.0, 10.0, 10.0), rect(&mut s, 60.0, 0.0, 10.0, 10.0));
    let group = id_of(&s.execute("object.group", &json!({"ids": [c.0, d.0]})).unwrap());
    let items = json!([{"id": b.0, "anchors": [[0, 0], [0, 1], [0, 2], [0, 3]]}, {"id": group.0, "anchors": []}]);
    // So it does when it is listed and not selected, and so does a hidden path.
    let hidden = rect(&mut s, 80.0, 0.0, 10.0, 10.0);
    s.execute("object.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    for other in [group, hidden] {
        sel(&mut s, &[b]);
        let beside =
            json!({"mode": "replace", "directionHandles": true, "items": [{"id": b.0, "anchors": [[0, 2]]}, {"id": other.0, "anchors": []}]});
        s.execute("select.anchorsMany", &beside).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!((selection.direction_handles, &selection.objects), (false, &vec![b]));
    }
    s.execute("select.anchorsMany", &json!({"items": items, "directionHandles": true})).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert_eq!((selection.direction_handles, &selection.objects, selection.anchors.len()), (false, &vec![b, group], 0));
}

#[test]
fn direction_handles_drag_with_the_default_preference_until_the_selection_is_replaced() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = session();
    let anchors = json!([{"x": 100, "y": 300, "out": [100, 200]}, {"x": 300, "y": 300, "in": [300, 200]}]);
    let id = id_of(&s.execute("path.create", &json!({"anchors": anchors})).unwrap());
    let view = ViewInfo { smart_guides: false, snap_to_point: false, ..Default::default() };
    s.select_tool("directSelection", view).unwrap();
    assert!(!s.prefs.show_handles_multiple_anchors);

    let drag = |s: &mut Session, x| {
        for (kind, x) in [(PointerKind::Down, x), (PointerKind::Drag, x + 40.0), (PointerKind::Up, x + 40.0)] {
            s.pointer(&PointerEvent::new(kind, x, 200.0), view).unwrap();
        }
        node(s, id).path_data().unwrap().subpaths[0].anchors[0].h_out.x
    };

    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})).unwrap();
    s.execute("select.object.directionHandles", &json!({})).unwrap();
    let moved = drag(&mut s, 100.0);
    assert!(moved > 120.0);
    sel(&mut s, &[id]);
    assert_eq!(drag(&mut s, moved), moved);
}

/// Removing an anchor of one path leaves that path selected whole, so the handles of both paths hide
/// again, also while the other path keeps its selected anchors.
#[test]
fn direction_handles_end_when_an_edit_drops_the_selected_anchors_of_one_path() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0));
    sel(&mut s, &[a, b]);
    s.execute("select.object.directionHandles", &json!({})).unwrap();
    assert!(s.doc().unwrap().selection.direction_handles);
    s.execute("path.removeAnchor", &json!({"id": a.0, "anchor": 0})).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.objects, [a, b]);
    assert_eq!(selection.anchors.keys().copied().collect::<Vec<_>>(), [b]);
    assert!(!selection.direction_handles);
}

#[test]
fn direction_handles_leave_out_hidden_and_locked_paths() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let hidden = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let locked = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, hidden, locked]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    s.execute("object.setProps", &json!({"ids": [locked.0], "locked": true})).unwrap();
    sel(&mut s, &[g]);
    assert_eq!(s.execute("select.object.directionHandles", &json!({})).unwrap()["anchors"], 4);
    assert_eq!(selected(&s), vec![a]);
}

#[test]
fn direction_handles_select_many_paths_in_groups_and_layers_in_paint_order() {
    let mut s = session();
    let mut paths: Vec<NodeId> = (0..60).map(|i| rect(&mut s, (i % 20) as f64 * 12.0, (i / 20) as f64 * 12.0, 10.0, 10.0)).collect();
    sel(&mut s, &paths[10..40]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    paths.extend((0..60).map(|i| rect(&mut s, (i % 20) as f64 * 12.0, 100.0 + (i / 20) as f64 * 12.0, 10.0, 10.0)));
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.execute("select.object.directionHandles", &json!({})).unwrap()["anchors"], 4 * paths.len());
    let st = s.doc().unwrap();
    let mut want = vectorcraft_doc::Selection::default();
    for id in st.doc.paint_order(paths.iter().copied()) {
        want.add(id);
        want.anchors.insert(id, (0..4).map(|i| (0, i)).collect());
    }
    want.direction_handles = true;
    want.new_art = st.selection.new_art.clone();
    assert_eq!(st.selection.objects.len(), paths.len());
    assert_eq!(st.selection, want);
}

#[test]
fn select_point_and_area_text() {
    let mut s = session();
    let p = text(&mut s, "point");
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": "area", "area": {"width": 100, "height": 50}})).unwrap());
    let _ = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    assert_eq!(s.execute("select.object.pointText", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![p]);
    s.execute("select.object.areaText", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a]);
    assert_eq!(s.execute("select.object.brushStrokes", &json!({})).unwrap()["count"], 0);
}

/// Select › Object › Bristle Brush Strokes goes by the brush's type: a bristle brush counts
/// whatever it is named, and a brush of another type with "Bristle" in its name does not.
#[test]
fn bristle_brush_strokes_select_by_brush_type() {
    let mut s = session();
    let round = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let soft = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let nib = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let _plain = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    s.execute("brush.apply", &json!({"name": "Bristle Round", "ids": [round.0]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Bristle Flat Fan", "ids": [soft.0]})).unwrap();
    s.execute("brush.options", &json!({"name": "Bristle Flat Fan", "newName": "Soft"})).unwrap();
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Bristle-like"})).unwrap();
    s.execute("brush.apply", &json!({"name": "Bristle-like", "ids": [nib.0]})).unwrap();
    let brush = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.stroke()).and_then(|st| st.brush.clone());
    assert_eq!(brush(&s, soft).as_deref(), Some("Soft"));
    assert_eq!(brush(&s, nib).as_deref(), Some("Bristle-like"));
    assert_eq!(s.execute("select.object.bristleBrushStrokes", &json!({})).unwrap()["count"], 2);
    assert_eq!(selected(&s), vec![round, soft]);
}

/// Select › Object and Select › Same leave out hidden and locked objects, and the objects in hidden
/// or locked groups and sublayers, as Select All does.
#[test]
fn select_menu_commands_leave_out_hidden_and_locked_art() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let shown = text(&mut s, "shown");
    let hidden = text(&mut s, "hidden");
    let locked = text(&mut s, "locked");
    let in_hidden_group = text(&mut s, "in a hidden group");
    let in_locked_group = text(&mut s, "in a locked group");
    let open = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 10, "y2": 10})).unwrap());
    let hidden_open = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 20, "x2": 10, "y2": 30})).unwrap());
    sel(&mut s, &[in_hidden_group]);
    let hidden_group = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[in_locked_group]);
    let locked_group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let hidden_sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
    let in_hidden_sub = text(&mut s, "in a hidden sublayer");
    let locked_sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
    let in_locked_sub = text(&mut s, "in a locked sublayer");
    assert_eq!(s.doc().unwrap().doc.parent_of(in_hidden_sub), Some(hidden_sub));
    assert_eq!(s.doc().unwrap().doc.parent_of(in_locked_sub), Some(locked_sub));
    s.execute("object.setProps", &json!({"ids": [hidden.0, hidden_open.0, hidden_group.0], "visible": false})).unwrap();
    s.execute("object.setProps", &json!({"ids": [locked.0, locked_group.0], "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [hidden_sub.0], "visible": false})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [locked_sub.0], "locked": true})).unwrap();
    assert_eq!(s.execute("select.object.textObjects", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![shown]);
    assert_eq!(s.execute("select.object.pointText", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![shown]);
    assert_eq!(s.execute("select.same.fontSize", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![shown]);
    s.execute("select.object.openPaths", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![open]);
}

/// Next Object Above and Below pass over the hidden and locked objects and the sublayers beside the
/// selected object.
#[test]
fn next_object_above_and_below_pass_over_what_cant_be_selected() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let hidden = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let locked = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
    s.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
    let b = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    let order: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order, vec![a, hidden, locked, sub, b]);
    s.execute("object.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    s.execute("object.setProps", &json!({"ids": [locked.0], "locked": true})).unwrap();
    sel(&mut s, &[a]);
    s.execute("select.nextAbove", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![b]);
    s.execute("select.nextBelow", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a]);
    // Nothing that can be selected below it: the selection stays.
    s.execute("select.nextBelow", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a]);
}

/// A keyboard shortcut runs `object.isolate` with no params; the first selected object is isolated (#2991).
#[test]
fn object_isolate_without_id_uses_the_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let _b = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.isolate", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(a));
}

/// With the default-off `isolateActiveLayerWhenNothingSelected` preference on, `object.isolate`
/// with no id and no selection isolates the active layer, but only with more than one layer.
#[test]
fn object_isolate_without_id_isolates_the_active_layer_only_when_the_preference_is_on() {
    let two_layers = |s: &mut Session| {
        let first = s.doc().unwrap().doc.layers[0].id;
        let _second = id_of(&s.execute("layer.new", &json!({})).unwrap());
        s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        first
    };

    // Off by default: nothing selected still fails, even with two layers.
    let mut s = session();
    assert!(!s.prefs.isolate_active_layer_when_nothing_selected);
    assert_eq!(s.execute("prefs.get", &json!({"key": "isolateActiveLayerWhenNothingSelected"})).unwrap(), json!(false));
    let _first = two_layers(&mut s);
    assert!(s.execute("object.isolate", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().isolation, None);

    // On, with two layers: the active layer is isolated.
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "isolateActiveLayerWhenNothingSelected", "value": true})).unwrap();
    assert!(s.prefs.isolate_active_layer_when_nothing_selected);
    let first = two_layers(&mut s);
    assert_eq!(s.doc().unwrap().current_layer(), Some(first));
    s.execute("object.isolate", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(first));

    // On, with a single layer: nothing to isolate against, so it still fails.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("object.isolate", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().isolation, None);

    // On, but a selection exists: the selected object wins over the active layer.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    let _first = two_layers(&mut s);
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.isolate", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(a));

    // On, but already in isolation mode: the active layer is not isolated, isolation stays put.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    let _first = two_layers(&mut s);
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("object.isolate", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().isolation, Some(g));

    // On, but only a ruler guide is selected: that is still a selection, so it fails and the
    // guide stays selected.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    let _first = two_layers(&mut s);
    s.execute("guide.add", &json!({"vertical": true, "pos": 120})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    assert!(s.doc().unwrap().selection.objects.is_empty() && s.doc().unwrap().selection.guides.len() == 1);
    assert!(s.execute("object.isolate", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().isolation, None);
    assert_eq!(s.doc().unwrap().selection.guides.len(), 1);

    // On, but the active layer is hidden: isolating it is refused as for an explicit id.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    let first = two_layers(&mut s);
    s.execute("layer.setProps", &json!({"ids": [first.0], "visible": false})).unwrap();
    assert!(s.execute("object.isolate", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().isolation, None);
}

/// Entering isolation mode on a layer queues a toast naming it; isolating anything else, or the
/// same layer again, queues none.
#[test]
fn isolating_a_layer_toasts_its_name() {
    use vectorcraft_engine::cmd::toast::{Level, Toast};

    // An explicitly isolated layer.
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("object.isolate", &json!({"id": layer.0})).unwrap();
    assert_eq!(s.take_toasts(), vec![Toast::own("Layer [Layer 1] entered isolation mode.", Level::Info)]);
    // The layer that is already isolated is not entered again.
    s.execute("object.isolate", &json!({"id": layer.0})).unwrap();
    assert_eq!(s.take_toasts(), vec![]);

    // A group is not a layer: no toast.
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert_eq!(s.take_toasts(), vec![]);

    // The active layer isolated by the nothing-selected preference toasts too.
    let mut s = session();
    s.prefs.isolate_active_layer_when_nothing_selected = true;
    let first = s.doc().unwrap().doc.layers[0].id;
    let _second = id_of(&s.execute("layer.new", &json!({})).unwrap());
    s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let _ = s.take_toasts();
    s.execute("object.isolate", &json!({})).unwrap();
    assert_eq!(s.take_toasts(), vec![Toast::own("Layer [Layer 1] entered isolation mode.", Level::Info)]);
}

/// In isolation mode Select › Same and Select › Object select only objects in the isolated group.
#[test]
fn select_menu_commands_stay_inside_the_isolated_group() {
    let mut s = session();
    let outside = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let _text_outside = text(&mut s, "outside");
    let a = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let text_inside = text(&mut s, "inside");
    for id in [outside, a, b] {
        fill(&mut s, id, "#ff0000");
    }
    sel(&mut s, &[a, b, text_inside]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[a]);
    s.execute("select.same.fillColor", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    s.execute("select.object.textObjects", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![text_inside]);
    s.execute("select.object.pointText", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![text_inside]);
    s.execute("select.same.fontSize", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![text_inside]);
    // All on Same Layers takes the objects of the isolated group.
    sel(&mut s, &[a]);
    s.execute("select.object.allOnSameLayers", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a, b, text_inside]);
}

/// In isolation mode the Layers panel's target circle and selection column can't select an object
/// outside the isolated group, so it can't be moved either (#2286).
#[test]
fn layers_panel_selects_nothing_outside_the_isolated_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    let outside = rect(&mut s, 300.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    let before = bounds(&s, outside);
    let _ = s.execute("layer.target", &json!({"id": outside.0}));
    assert!(!selected(&s).contains(&outside));
    let _ = s.execute("layer.target", &json!({"id": outside.0, "add": true}));
    assert!(!selected(&s).contains(&outside));
    let _ = s.execute("layer.selectAll", &json!({"id": outside.0}));
    assert!(!selected(&s).contains(&outside));
    let _ = s.execute("layer.selectAll", &json!({"id": outside.0, "add": true}));
    assert!(!selected(&s).contains(&outside));
    let _ = s.execute("object.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(bounds(&s, outside), before);
    // Objects inside the group can still be targeted and selected.
    s.execute("layer.target", &json!({"id": a.0})).unwrap();
    assert_eq!(selected(&s), vec![a]);
    s.execute("layer.selectAll", &json!({"id": b.0})).unwrap();
    assert_eq!(selected(&s), vec![b]);
}

/// In isolation mode the selection column of the isolated layer's own row selects the art on it.
#[test]
fn layers_panel_selects_the_art_of_the_isolated_layer() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 100.0, 0.0, 50.0, 50.0);
    let layer = s.active().unwrap().doc.layers[0].id;
    s.execute("object.isolate", &json!({"id": layer.0})).unwrap();
    s.execute("layer.selectAll", &json!({"id": layer.0})).unwrap();
    let mut got = selected(&s);
    got.sort_by_key(|i| i.0);
    assert_eq!(got, vec![a, b]);
}

/// In isolation mode a recalled selection leaves out the objects outside the isolated group, and
/// Next Object Above selects nothing outside it.
#[test]
fn recalled_selections_and_next_object_stay_inside_the_isolated_group() {
    let mut s = session();
    let outside = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let _above_outside = rect(&mut s, 0.0, 20.0, 10.0, 10.0);
    let a = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[outside, a]);
    s.execute("select.save", &json!({"name": "Both"})).unwrap();
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.recall", &json!({"name": "Both"})).unwrap();
    assert_eq!(selected(&s), vec![a]);
    // An object outside the group (selected by id) has no neighbor in it: the selection stays.
    sel(&mut s, &[outside]);
    s.execute("select.nextAbove", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![outside]);
}

/// In isolation mode Open Paths and All on Same Layers select nothing when the isolated group, or
/// the layer it is on, is hidden or locked.
#[test]
fn select_menu_commands_leave_out_an_isolated_group_hidden_or_locked_since() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let a = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 10, "y2": 10})).unwrap());
    let b = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 20, "x2": 10, "y2": 30})).unwrap());
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.object.openPaths", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    s.execute("layer.setProps", &json!({"ids": [layer.0], "visible": false})).unwrap();
    s.execute("select.object.openPaths", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![]);
    sel(&mut s, &[a]);
    s.execute("select.object.allOnSameLayers", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![]);
    s.execute("layer.setProps", &json!({"ids": [layer.0], "visible": true})).unwrap();
    s.execute("object.setProps", &json!({"ids": [g.0], "locked": true})).unwrap();
    s.execute("select.object.openPaths", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![]);
}

/// All on Same Layers takes the layers only of the selected objects that can be selected: an
/// object that is hidden or locked, on a template layer, or outside the isolated group adds no
/// layer. When the selection holds no such object, the command selects nothing.
#[test]
fn select_all_on_same_layers_skips_objects_that_cannot_be_selected() {
    let mut s = session();
    let [hidden, a] = [0.0, 20.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let [b, c, d] = [0.0, 20.0, 40.0].map(|x| rect(&mut s, x, 40.0, 10.0, 10.0));
    let same = |s: &mut Session, from: &[NodeId]| {
        sel(s, from);
        assert_eq!(selected(s), from, "select.set keeps {from:?}");
        s.execute("select.object.allOnSameLayers", &json!({})).unwrap();
        let mut v = selected(s);
        v.sort();
        v
    };
    assert_eq!(same(&mut s, &[a, b]), vec![hidden, a, b, c, d]);
    // A hidden or locked object on the first layer adds no layer.
    for (on, off) in [
        (json!({"id": hidden.0, "visible": false}), json!({"id": hidden.0, "visible": true})),
        (json!({"id": hidden.0, "locked": true}), json!({"id": hidden.0, "locked": false})),
    ] {
        s.execute("layer.setProps", &on).unwrap();
        assert_eq!(same(&mut s, &[hidden, b]), vec![b, c, d], "{on}");
        s.execute("layer.setProps", &off).unwrap();
    }
    // An object on a template layer adds no layer.
    let l3 = id_of(&s.execute("layer.new", &json!({"top": true})).unwrap());
    let on_template = rect(&mut s, 0.0, 80.0, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": l3.0, "template": true})).unwrap();
    assert_eq!(same(&mut s, &[on_template, b]), vec![b, c, d]);
    // An object outside the isolated group adds no layer, even though its layer holds the group.
    sel(&mut s, &[c, d]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert_eq!(same(&mut s, &[b]), vec![]);
    assert_eq!(same(&mut s, &[c]), vec![c, d]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // With no object that can be selected, nothing is selected.
    s.execute("layer.setProps", &json!({"id": hidden.0, "visible": false})).unwrap();
    assert_eq!(same(&mut s, &[hidden, on_template]), vec![]);
}

/// The selection after command `c` runs with nothing selected.
fn select_from_none(s: &mut Session, c: &str) -> Vec<NodeId> {
    s.execute("select.none", &json!({})).unwrap();
    s.execute(c, &json!({})).unwrap();
    selected(s)
}

/// In isolation mode Select All, All on Active Artboard and Inverse select nothing while the
/// isolated group is hidden or locked, or the layer it is on is hidden or a template.
#[test]
fn select_all_leaves_out_an_isolated_group_hidden_or_locked_since() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    let commands = ["select.all", "select.allOnArtboard", "select.inverse"];
    for c in commands {
        assert_eq!(select_from_none(&mut s, c), vec![a, b], "{c}");
    }
    let changes = [
        ("object.setProps", json!({"ids": [g.0], "visible": false}), json!({"ids": [g.0], "visible": true})),
        ("object.setProps", json!({"ids": [g.0], "locked": true}), json!({"ids": [g.0], "locked": false})),
        ("layer.setProps", json!({"ids": [layer.0], "visible": false}), json!({"ids": [layer.0], "visible": true})),
        // A template layer that has been unlocked again.
        ("layer.setProps", json!({"ids": [layer.0], "template": true, "locked": false}), json!({"ids": [layer.0], "template": false})),
    ];
    for (cmd, on, off) in changes {
        s.execute(cmd, &on).unwrap();
        for c in commands {
            assert_eq!(select_from_none(&mut s, c), vec![], "{c} after {cmd} {on}");
        }
        s.execute(cmd, &off).unwrap();
        for c in commands {
            assert_eq!(select_from_none(&mut s, c), vec![a, b], "{c} after {cmd} {off}");
        }
    }
}

/// Pattern editing and opacity mask editing isolate a new layer: Select All, All on Active
/// Artboard and Inverse select the art on it.
#[test]
fn select_all_in_pattern_and_mask_editing_selects_the_art_being_edited() {
    let mut s = session();
    let commands = ["select.all", "select.allOnArtboard", "select.inverse"];
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let tile = selected(&s);
    assert_eq!(tile.len(), 1);
    for c in commands {
        assert_eq!(select_from_none(&mut s, c), tile, "{c} in pattern editing");
    }
    s.execute("object.pattern.done", &json!({})).unwrap();
    let obj = rect(&mut s, 0.0, 0.0, 200.0, 200.0);
    let m = rect(&mut s, 0.0, 0.0, 100.0, 200.0);
    sel(&mut s, &[obj, m]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    let mask = selected(&s);
    assert_eq!(mask.len(), 1);
    for c in commands {
        assert_eq!(select_from_none(&mut s, c), mask, "{c} in opacity mask editing");
    }
}

/// All on Active Artboard takes a line on the artboard's right or bottom edge, as it takes one on
/// the left or top edge. A line on the edge two artboards share is on both.
#[test]
fn select_all_on_artboard_takes_lines_on_its_right_and_bottom_edges() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2, "artboardLayout": {"layout": "row", "spacing": 0}})).unwrap();
    let mut line = |x1: f64, y1: f64, x2: f64, y2: f64| id_of(&s.execute("shape.line", &json!({"x1": x1, "y1": y1, "x2": x2, "y2": y2})).unwrap());
    let (bottom, right, shared) = (line(10.0, 50.0, 40.0, 50.0), line(200.0, 10.0, 200.0, 40.0), line(100.0, 10.0, 100.0, 40.0));
    line(200.5, 10.0, 200.5, 40.0);
    let mut on = |i: u64| {
        s.execute("select.allOnArtboard", &json!({"artboard": i})).unwrap();
        selected(&s)
    };
    assert_eq!(on(0), vec![bottom, shared]);
    assert_eq!(on(1), vec![right, shared]);
}

/// All on Active Artboard refuses artboard 2^32 and selects nothing. A 32-bit build read it as
/// artboard 0.
#[test]
fn select_all_on_artboard_refuses_an_artboard_past_u32() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("select.allOnArtboard", &json!({"artboard": 1u64 << 32})).is_err());
    assert!(selected(&s).is_empty());
}

/// All on Active Artboard refuses an `artboard` that is not a whole number, naming the parameter,
/// and leaves the selection as it was; a whole number past the last artboard is `no such
/// artboard`. Left out or null, it takes the first artboard.
#[test]
fn select_all_on_artboard_refuses_an_artboard_that_is_not_a_whole_number() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2, "artboardLayout": {"layout": "row", "spacing": 0}})).unwrap();
    let (first, second) = (rect(&mut s, 10.0, 10.0, 20.0, 20.0), rect(&mut s, 110.0, 10.0, 20.0, 20.0));
    for bad in [json!("1"), json!(-1), json!(1.5), json!(true), json!([1]), json!({}), json!(null)] {
        s.execute("select.none", &json!({})).unwrap();
        let err = s.execute("select.allOnArtboard", &json!({"artboard": bad})).unwrap_err().to_string();
        assert_eq!(err, "invalid parameters for `select.allOnArtboard`: `artboard` must be a whole number", "{bad}");
        assert!(selected(&s).is_empty(), "{bad}");
    }
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("select.allOnArtboard", &json!({"artboard": 9})).unwrap_err().to_string(), "no such artboard");
    assert!(selected(&s).is_empty());
    for p in [json!({}), json!({"artboard": 0})] {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.allOnArtboard", &p).unwrap();
        assert_eq!(selected(&s), vec![first], "{p}");
    }
    s.execute("select.allOnArtboard", &json!({"artboard": 1})).unwrap();
    assert_eq!(selected(&s), vec![second]);
}

#[test]
fn save_and_recall_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    assert_eq!(s.execute("select.save", &json!({})).unwrap()["name"], "Selection 1");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("select.recall", &json!({"name": "Selection 1"})).unwrap()["count"], 2);
    s.execute("select.editSaved", &json!({"name": "Selection 1", "newName": "Pair"})).unwrap();
    assert_eq!(s.execute("select.savedList", &json!({})).unwrap(), json!(["Pair"]));
    s.execute("select.editSaved", &json!({"name": "Pair", "delete": true})).unwrap();
    assert!(s.execute("select.recall", &json!({"name": "Pair"})).is_err());
}

#[test]
fn update_selection_replaces_the_recalled_saved_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let c = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    s.execute("select.save", &json!({"name": "A"})).unwrap();
    s.execute("select.save", &json!({"name": "Other"})).unwrap();
    // Nothing recalled yet: Update Selection is off.
    assert!(s.execute("select.update", &json!({})).is_err());
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.recall", &json!({"name": "A"})).unwrap();
    s.execute("select.add", &json!({"ids": [c.0]})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
    assert!(s.doc().unwrap().is_dirty());
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("select.recall", &json!({"name": "A"})).unwrap()["count"], 3);
    assert_eq!(selected(&s), vec![a, b, c]);
    // Only the recalled one changes.
    s.execute("select.recall", &json!({"name": "Other"})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    // It travels with the file.
    let loaded = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert_eq!(loaded.saved_selections.iter().map(|x| x.objects.len()).collect::<Vec<_>>(), [3, 2]);
    // It is one undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.recall", &json!({"name": "A"})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    // Nothing selected: Update Selection is off.
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("select.update", &json!({})).is_err());
    // It can run again without another recall.
    sel(&mut s, &[c]);
    s.execute("select.update", &json!({})).unwrap();
    sel(&mut s, &[b]);
    s.execute("select.update", &json!({})).unwrap();
    s.execute("select.recall", &json!({"name": "A"})).unwrap();
    assert_eq!(selected(&s), vec![b]);
}

#[test]
fn update_selection_follows_a_rename_and_stops_after_a_delete() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    s.execute("select.save", &json!({"name": "One"})).unwrap();
    s.execute("select.recall", &json!({"name": "One"})).unwrap();
    s.execute("select.editSaved", &json!({"name": "One", "newName": "Uno"})).unwrap();
    sel(&mut s, &[a, b]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "Uno");
    s.execute("select.recall", &json!({"name": "Uno"})).unwrap();
    assert_eq!(selected(&s), vec![a, b]);
    // A saved selection of the same name saved after the delete is not the recalled one.
    s.execute("select.editSaved", &json!({"name": "Uno", "delete": true})).unwrap();
    s.execute("select.save", &json!({"name": "Uno"})).unwrap();
    assert!(s.execute("select.update", &json!({})).is_err());
}

#[test]
fn update_selection_changes_the_recalled_saved_selection_after_undo_and_redo() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let c = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let recall = |s: &mut Session, name: &str| {
        s.execute("select.recall", &json!({"name": name})).unwrap();
        selected(s)
    };
    sel(&mut s, &[a]);
    s.execute("select.save", &json!({"name": "A"})).unwrap();
    sel(&mut s, &[b]);
    s.execute("select.save", &json!({"name": "B"})).unwrap();
    recall(&mut s, "A");
    // Swap the two names, then undo the swap: Update Selection still changes the one recalled.
    let swap = json!({"edits": [{"name": "A", "newName": "B"}, {"name": "B", "newName": "A"}]});
    s.execute("select.editSaved", &swap).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[a, c]);
    s.execute("select.update", &json!({})).unwrap();
    assert_eq!((recall(&mut s, "A"), recall(&mut s, "B")), (vec![a, c], vec![b]));
    // Undo and redo a rename of the recalled one.
    recall(&mut s, "A");
    s.execute("select.editSaved", &json!({"name": "A", "newName": "First"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    sel(&mut s, &[c]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "First");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[c]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
    assert_eq!(recall(&mut s, "A"), vec![c]);
    // Undo and redo an Edit Selection… that renamed it and deleted the other one.
    recall(&mut s, "A");
    let edits = json!({"edits": [{"name": "A", "newName": "First"}, {"name": "B", "delete": true}]});
    s.execute("select.editSaved", &edits).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "First");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
    assert_eq!((recall(&mut s, "A"), recall(&mut s, "B")), (vec![a], vec![b]));
    // A cancelled undo group that renamed it.
    recall(&mut s, "B");
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("select.editSaved", &json!({"name": "B", "newName": "Second"})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    sel(&mut s, &[a, b]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "B");
    assert_eq!(recall(&mut s, "B"), vec![a, b]);
    // Undo an Update Selection that gave it the other one's objects.
    recall(&mut s, "A");
    sel(&mut s, &[a, b]);
    s.execute("select.update", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[c]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
    assert_eq!((recall(&mut s, "A"), recall(&mut s, "B")), (vec![c], vec![a, b]));
    // Save Selection made after the recall, and undone.
    recall(&mut s, "A");
    s.execute("select.save", &json!({"name": "C"})).unwrap();
    sel(&mut s, &[b]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.update", &json!({})).unwrap()["name"], "A");
}

#[test]
fn edit_selection_needs_a_saved_selection_and_a_free_name() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    // Edit Selection… is off until something is saved.
    assert!(s.execute("select.editSaved", &json!({"name": "Selection 1", "newName": "A"})).is_err());
    s.execute("select.save", &json!({"name": "One"})).unwrap();
    s.execute("select.save", &json!({"name": "Two"})).unwrap();
    // A name already saved can't be taken; both selections keep theirs.
    assert!(s.execute("select.editSaved", &json!({"name": "One", "newName": " Two "})).is_err());
    assert_eq!(s.execute("select.savedList", &json!({})).unwrap(), json!(["One", "Two"]));
    // Renaming to its own name, or a blank name, changes nothing; a free name renames.
    s.execute("select.editSaved", &json!({"name": "One", "newName": "One"})).unwrap();
    s.execute("select.editSaved", &json!({"name": "One", "newName": "  "})).unwrap();
    s.execute("select.editSaved", &json!({"name": "One", "newName": " Uno "})).unwrap();
    assert_eq!(s.execute("select.savedList", &json!({})).unwrap(), json!(["Uno", "Two"]));
}

#[test]
fn saved_selections_live_in_the_document() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let list = |s: &mut Session| s.execute("select.savedList", &json!({})).unwrap();
    sel(&mut s, &[a]);
    s.execute("select.save", &json!({"name": "A"})).unwrap();
    sel(&mut s, &[a, b]);
    s.execute("select.save", &json!({"name": "Both"})).unwrap();
    // They travel with the file.
    let loaded = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert_eq!(loaded.saved_selections.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["A", "Both"]);
    // Saving is an undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(list(&mut s), json!(["A"]));
    // An existing name is replaced by the current selection.
    sel(&mut s, &[b]);
    s.execute("select.save", &json!({"name": "A"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("select.recall", &json!({"name": "A"})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![b]);
    // Objects deleted since are left out of a recall.
    sel(&mut s, &[a, b]);
    s.execute("select.save", &json!({"name": "Pair"})).unwrap();
    sel(&mut s, &[a]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(s.execute("select.recall", &json!({"name": "Pair"})).unwrap()["count"], 1);
}

/// A recall leaves out the objects hidden or locked since the save, themselves or through their
/// group or sublayer.
#[test]
fn recalled_selections_leave_out_objects_hidden_or_locked_since() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let hidden = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let locked = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let in_group = rect(&mut s, 60.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[in_group]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
    let in_sub = rect(&mut s, 80.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, hidden, locked, in_group, in_sub]);
    s.execute("select.save", &json!({"name": "All"})).unwrap();
    s.execute("object.setProps", &json!({"ids": [hidden.0, g.0], "visible": false})).unwrap();
    s.execute("object.setProps", &json!({"ids": [locked.0], "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [sub.0], "locked": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("select.recall", &json!({"name": "All"})).unwrap()["count"], 1);
    assert_eq!(selected(&s), vec![a]);
}

#[test]
fn edit_selection_applies_several_edits_as_one_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    for n in ["A", "B", "C"] {
        s.execute("select.save", &json!({ "name": n })).unwrap();
    }
    let list = |s: &mut Session| s.execute("select.savedList", &json!({})).unwrap();
    // Edits name the selections as they are, so two can swap names; a delete goes with them.
    s.execute("select.editSaved", &json!({"edits": [{"name": "A", "newName": "B"}, {"name": "B", "newName": "A"}, {"name": "C", "delete": true}]}))
        .unwrap();
    assert_eq!(list(&mut s), json!(["B", "A"]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(list(&mut s), json!(["A", "B", "C"]));
    // Two ending with one name, or an unknown name, change nothing.
    assert!(s.execute("select.editSaved", &json!({"edits": [{"name": "A", "newName": "B"}]})).is_err());
    assert!(s.execute("select.editSaved", &json!({"edits": [{"name": "Z", "delete": true}]})).is_err());
    assert_eq!(list(&mut s), json!(["A", "B", "C"]));
}

#[test]
fn a_document_keeps_at_most_25_saved_selections() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    for i in 0..25 {
        s.execute("select.save", &json!({ "name": format!("S{i}") })).unwrap();
    }
    assert!(s.execute("select.save", &json!({"name": "One too many"})).is_err());
    // A name already saved is replaced even when the list is full.
    s.execute("select.save", &json!({"name": "S3"})).unwrap();
    // Unnamed saves take the first free "Selection N".
    s.execute("select.editSaved", &json!({"name": "S0", "delete": true})).unwrap();
    assert_eq!(s.execute("select.save", &json!({})).unwrap()["name"], "Selection 1");
}

// ---------- Type ----------

#[test]
fn change_case_variants() {
    let mut s = session();
    let t = text(&mut s, "hello wORLD. again here");
    sel(&mut s, &[t]);
    s.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    assert_eq!(plain(&s, t), "HELLO WORLD. AGAIN HERE");
    s.execute("type.changeCase", &json!({"case": "lower"})).unwrap();
    assert_eq!(plain(&s, t), "hello world. again here");
    s.execute("type.changeCase", &json!({"case": "title"})).unwrap();
    assert_eq!(plain(&s, t), "Hello World. Again Here");
    s.execute("type.changeCase", &json!({"case": "sentence"})).unwrap();
    assert_eq!(plain(&s, t), "Hello world. Again here");
    assert!(s.execute("type.changeCase", &json!({"case": "weird"})).is_err());
}

/// #8521: with a range (the characters the Type tool has selected) Change Case changes those
/// characters only, and title and sentence case still read the words and sentences around them.
#[test]
fn change_case_changes_only_the_selected_characters() {
    let mut s = session();
    let t = text(&mut s, "hello wORLD. again here");
    // "wORL": bytes 6 to 10.
    let done = s.execute("type.changeCase", &json!({"case": "upper", "id": t.0, "start": 0, "end": 3})).unwrap();
    assert_eq!(plain(&s, t), "HELlo wORLD. again here");
    assert_eq!(done["end"], json!(3), "where the changed characters end");
    s.execute("type.changeCase", &json!({"case": "lower", "id": t.0, "start": 6, "end": 10})).unwrap();
    assert_eq!(plain(&s, t), "HELlo worlD. again here");
    s.execute("type.changeCase", &json!({"case": "title", "id": t.0, "start": 7, "end": 18})).unwrap();
    assert_eq!(plain(&s, t), "HELlo world. Again here", "a word's first letter outside the range stays");
    s.execute("type.changeCase", &json!({"case": "sentence", "id": t.0, "start": 0, "end": 23})).unwrap();
    assert_eq!(plain(&s, t), "Hello world. Again here");
    // A range takes one text object.
    let u = text(&mut s, "other");
    sel(&mut s, &[t, u]);
    assert!(s.execute("type.changeCase", &json!({"case": "upper", "start": 0, "end": 2})).is_err());
    assert_eq!(plain(&s, u), "other");
}

/// A `start` or `end` inside a character is refused, and the text and its undo history stay as they
/// are: `ſ` takes two bytes, and upper case would replace all of it with `S`.
#[test]
fn change_case_refuses_a_range_that_splits_a_character() {
    let mut s = session();
    let t = text(&mut s, "ſtop");
    let undo = history(&s);
    for (start, end) in [(0, 1), (1, 3), (1, 1)] {
        let err = s.execute("type.changeCase", &json!({"case": "upper", "id": t.0, "start": start, "end": end})).unwrap_err().to_string();
        assert!(err.contains("inside a character"), "{start}..{end}: {err}");
        assert_eq!((plain(&s, t), history(&s)), ("ſtop".to_string(), undo), "{start}..{end}");
    }
    let done = s.execute("type.changeCase", &json!({"case": "upper", "id": t.0, "start": 0, "end": 2})).unwrap();
    assert_eq!(plain(&s, t), "Stop");
    assert_eq!(done["end"], json!(1), "where the changed characters end");
}

/// Ruby stays over its characters when a case takes more or fewer bytes than the text had, in one
/// run or several, and when only some characters change.
#[test]
fn change_case_keeps_ruby_over_its_characters() {
    let spans = |s: &Session, t: NodeId| match node(s, t).kind {
        NodeKind::Text(o) => o.ruby.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(),
        _ => panic!("not text"),
    };
    for (params, want, ruby) in [
        (json!({"case": "upper"}), "SX SY", [(1, 2), (3, 5)]),
        (json!({"case": "title"}), "Sx Sy", [(1, 2), (3, 5)]),
        (json!({"case": "lower"}), "ſx ſy", [(2, 3), (4, 7)]),
        (json!({"case": "upper", "start": 0, "end": 2}), "Sx ſy", [(1, 2), (3, 6)]),
        (json!({"case": "upper", "start": 4, "end": 7}), "ſx SY", [(2, 3), (4, 6)]),
    ] {
        for split in [false, true] {
            let mut s = session();
            let t = text(&mut s, "ſx ſy");
            for (start, end) in [(2, 3), (4, 7)] {
                s.execute("type.ruby", &json!({"id": t.0, "text": "r", "start": start, "end": end})).unwrap();
            }
            if split {
                s.execute("text.setRangeStyle", &json!({"id": t.0, "start": 2, "end": 4, "size": 30})).unwrap();
            }
            let mut params = params.clone();
            params["id"] = json!(t.0);
            s.execute("type.changeCase", &params).unwrap();
            assert_eq!((plain(&s, t).as_str(), spans(&s, t)), (want, ruby.to_vec()), "{params} split: {split}");
        }
    }
}

/// #8521: the frames of a threaded story, given in thread order, change case as one text: sentence
/// case leaves the first word of a frame that starts mid-sentence in lower case.
#[test]
fn change_case_reads_the_frames_of_a_threaded_story_as_one_text() {
    let mut s = session();
    let story = "the quick brown fox jumps over the lazy dog and keeps running far beyond the first frame ".repeat(4);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &area).unwrap());
    let b = rect(&mut s, 200.0, 10.0, 150.0, 200.0);
    sel(&mut s, &[a, b]);
    s.execute("text.thread.create", &json!({})).unwrap();
    assert!(!plain(&s, b).trim().is_empty(), "the story runs on into the second frame");
    s.execute("type.changeCase", &json!({"case": "sentence", "ids": [a.0, b.0]})).unwrap();
    let mut expected = story.clone();
    expected[..1].make_ascii_uppercase();
    assert_eq!(plain(&s, a) + &plain(&s, b), expected);
    s.execute("type.changeCase", &json!({"case": "title", "ids": [a.0, b.0]})).unwrap();
    let words: Vec<String> = story.split(' ').map(|w| w.chars().take(1).flat_map(char::to_uppercase).chain(w.chars().skip(1)).collect()).collect();
    assert_eq!(plain(&s, a) + &plain(&s, b), words.join(" "));
    // Characters selected in the second frame read the frame before them: the sentence began there,
    // so sentence case leaves the second frame's first word in lower case.
    s.execute("type.changeCase", &json!({"case": "lower", "ids": [a.0, b.0]})).unwrap();
    let second = plain(&s, b);
    let first = second.len() - second.trim_start().len();
    let word = first + second[first..].find(' ').unwrap_or(second.len() - first);
    s.execute("type.changeCase", &json!({"case": "sentence", "id": b.0, "start": first, "end": word})).unwrap();
    assert_eq!(plain(&s, b), second, "the sentence started in the first frame");
}

/// Georgian has no word capitals: title and sentence case leave Mkhedruli lower case (and bring
/// Mtavruli back to it) instead of capitalizing it; upper case still gives Mtavruli.
#[test]
fn change_case_leaves_georgian_uncapitalized() {
    let mut s = session();
    let t = text(&mut s, "ფენის სახელი. ახალი Layer");
    sel(&mut s, &[t]);
    s.execute("type.changeCase", &json!({"case": "title"})).unwrap();
    assert_eq!(plain(&s, t), "ფენის სახელი. ახალი Layer");
    s.execute("type.changeCase", &json!({"case": "sentence"})).unwrap();
    assert_eq!(plain(&s, t), "ფენის სახელი. ახალი layer");
    s.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    assert_eq!(plain(&s, t), "ᲤᲔᲜᲘᲡ ᲡᲐᲮᲔᲚᲘ. ᲐᲮᲐᲚᲘ LAYER");
    s.execute("type.changeCase", &json!({"case": "title"})).unwrap();
    assert_eq!(plain(&s, t), "ფენის სახელი. ახალი Layer");
}

/// Change Case is one undo step, and Change Case to the case the text has already records no undo
/// step: the step to redo stays and the document stays unmodified. It still replies with the
/// objects.
#[test]
fn change_case_to_the_case_the_text_has_records_no_undo_step() {
    let mut s = session();
    let t = text(&mut s, "hello wORLD. again here");
    for case in ["upper", "lower", "title", "sentence"] {
        sel(&mut s, &[t]);
        let undo = history(&s).0;
        s.execute("type.changeCase", &json!({"case": case})).unwrap();
        assert_eq!(history(&s), (undo + 1, 0, true), "{case}");
        select_with_a_step_to_redo(&mut s, &[t]);
        let before = (history(&s), plain(&s, t));
        assert_eq!(s.execute("type.changeCase", &json!({"case": case})).unwrap(), json!({"ids": [t.0]}), "{case} again");
        assert_eq!((history(&s), plain(&s, t)), before, "{case} again");
    }
}

#[test]
fn smart_punctuation_quotes_dashes_ellipsis() {
    let mut s = session();
    let t = text(&mut s, "\"Hi\" it's 1--2 and 3---4...");
    sel(&mut s, &[t]);
    assert_eq!(s.execute("type.smartPunctuation", &json!({})).unwrap()["changed"], 1);
    assert_eq!(plain(&s, t), "“Hi” it’s 1–2 and 3—4…");
}

/// Smart Punctuation on type with nothing left to change, or on a selection with no type in it,
/// records no undo step and replies `changed: 0`.
#[test]
fn smart_punctuation_with_nothing_to_change_records_no_undo_step() {
    let mut s = session();
    let t = text(&mut s, "\"Hi\" it's 1--2 and 3---4...");
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[t]);
    assert_eq!(s.execute("type.smartPunctuation", &json!({})).unwrap()["changed"], 1);
    for id in [t, r] {
        select_with_a_step_to_redo(&mut s, &[id]);
        let before = history(&s);
        let r = s.execute("type.smartPunctuation", &json!({})).unwrap();
        assert_eq!(r["changed"], 0, "{id:?}");
        let none = json!({"fiLigatures": 0, "flLigatures": 0, "quotes": 0, "spaces": 0, "dashes": 0, "ellipses": 0, "fractions": 0});
        assert_eq!(r["replaced"], none, "{id:?}: {r}");
        assert_eq!(history(&s), before, "{id:?}");
    }
    assert_eq!(plain(&s, t), "“Hi” it’s 1–2 and 3—4…");
}

/// Does the face text `font` draws with have a glyph for every character of `chars`?
fn font_covers(font: &str, chars: &str) -> bool {
    let face = vectorcraft_text::FontDb::global().face(font, "Regular");
    face.is_some_and(|f| chars.chars().all(|c| f.covers(c)))
}

/// Every option on: the ligatures, Smart Spaces and Expert Fractions, each counted on its own, in
/// one undo step. Fractions next to a digit, a slash or a decimal part are left as they are.
#[test]
fn smart_punctuation_ligatures_spaces_and_fractions_are_counted() {
    let mut s = session();
    assert!(font_covers("Source Sans 3", "\u{FB00}\u{FB01}\u{FB02}\u{FB03}\u{FB04}½¾"), "Source Sans 3 draws the ligatures and fractions");
    let words = "An office's fluffy flow.  Then 1/2 and 3/4, not 1/25, 1/2/26 or 1/2.5.";
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": words, "font": "Source Sans 3"})).unwrap());
    sel(&mut s, &[t]);
    let undo = history(&s).0;
    let all = json!({"fiLigatures": true, "flLigatures": true, "quotes": true, "spaces": true, "dashes": true, "ellipsis": true, "fractions": true});
    let r = s.execute("type.smartPunctuation", &all).unwrap();
    assert_eq!(plain(&s, t), "An o\u{FB03}ce’s \u{FB02}u\u{FB00}y \u{FB02}ow. Then ½ and ¾, not 1/25, 1/2/26 or 1/2.5.");
    let replaced = json!({"fiLigatures": 2, "flLigatures": 2, "quotes": 1, "spaces": 1, "dashes": 0, "ellipses": 0, "fractions": 2});
    assert_eq!(r, json!({"changed": 1, "replaced": replaced}));
    assert_eq!(history(&s).0, undo + 1);
}

/// The ff, fl, ffl option alone leaves fi and ffi as letters (ffi keeps its ff ligature, counted
/// with this option), and the other options are off unless asked for.
#[test]
fn smart_punctuation_fl_ligatures_alone() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "office fit baffle.  1/2", "font": "Source Sans 3"})).unwrap());
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"flLigatures": true})).unwrap();
    assert_eq!(plain(&s, t), "o\u{FB00}ice fit ba\u{FB04}e.  1/2");
    assert_eq!(r["replaced"], json!({"fiLigatures": 0, "flLigatures": 2, "quotes": 0, "spaces": 0, "dashes": 0, "ellipses": 0, "fractions": 0}));
}

/// A ligature or a fraction the run's font has no glyph for stays as its letters, while the run's
/// other replacements still happen.
#[test]
fn smart_punctuation_skips_ligatures_and_fractions_the_font_lacks() {
    let mut s = session();
    let mono = "JetBrains Mono";
    assert!(!font_covers(mono, "\u{FB01}") && !font_covers(mono, "⅐"), "{mono} has no fi ligature or one-seventh");
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "fit 1/7 a--b", "font": mono})).unwrap());
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"fiLigatures": true, "fractions": true})).unwrap();
    assert_eq!(plain(&s, t), "fit 1/7 a–b");
    let counts = (&r["replaced"]["fiLigatures"], &r["replaced"]["fractions"], &r["replaced"]["dashes"]);
    assert_eq!(counts, (&json!(0), &json!(0), &json!(1)));
}

/// A fraction at the end of a run is checked against the start of the next run: 1/25 and 1/2.5
/// split after their 1/2 stay as they are, and a 1/2 the next run's space ends is replaced.
#[test]
fn expert_fractions_look_past_the_end_of_a_run() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "1/25 1/2.5 1/2 x", "font": "Source Sans 3"})).unwrap());
    for (start, end) in [(0, 3), (5, 8), (11, 14)] {
        s.execute("text.setRangeStyle", &json!({"id": t.0, "start": start, "end": end, "size": 30})).unwrap();
    }
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"fractions": true})).unwrap();
    assert_eq!(plain(&s, t), "1/25 1/2.5 ½ x");
    assert_eq!(r["replaced"]["fractions"], 1);
}

/// An inline graphic separates the text on either side of it: the space after it is not a second
/// space after the period before it, and the digit before it does not stop a fraction after it.
#[test]
fn an_inline_graphic_separates_smart_spaces_and_fractions() {
    let mut s = session();
    let r = rect(&mut s, 600.0, 500.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "A.  B 71/2", "font": "Source Sans 3"})).unwrap());
    s.execute("text.insertInline", &json!({"id": t.0, "at": 7, "symbol": "Mark"})).unwrap();
    s.execute("text.insertInline", &json!({"id": t.0, "at": 3, "symbol": "Mark"})).unwrap();
    let texts = |s: &Session| match node(s, t).kind {
        NodeKind::Text(o) => o.runs.iter().map(|r| if r.inline.is_some() { "[g]".to_string() } else { r.text.clone() }).collect::<String>(),
        _ => String::new(),
    };
    assert_eq!(texts(&s), "A. [g] B 7[g]1/2");
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"spaces": true, "fractions": true})).unwrap();
    assert_eq!(texts(&s), "A. [g] B 7[g]½");
    assert_eq!((&r["replaced"]["spaces"], &r["replaced"]["fractions"]), (&json!(0), &json!(1)));
}

/// A `'` after an inline graphic is not between two letters, so it is no apostrophe. It closes, by the
/// letter before the graphic, and one with a letter on each side stays an apostrophe.
#[test]
fn a_quote_after_an_inline_graphic_is_no_apostrophe() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let r = rect(&mut s, 600.0, 500.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let t = text(&mut s, "l'a'b");
    s.execute("text.insertInline", &json!({"id": t.0, "at": 3, "symbol": "Mark"})).unwrap();
    sel(&mut s, &[t]);
    s.execute("type.smartPunctuation", &json!({})).unwrap();
    let NodeKind::Text(o) = node(&s, t).kind else { panic!("not text") };
    let pieces: Vec<&str> = o.runs.iter().map(|r| if r.inline.is_some() { "[g]" } else { r.text.as_str() }).collect();
    assert_eq!(pieces, ["l’a", "[g]", "›b"]);
}

/// Smart Spaces keeps one space after each period, also when the spaces start in the next run,
/// and leaves single spaces and spaces after other characters alone.
#[test]
fn smart_spaces_keeps_one_space_after_a_period() {
    let mut s = session();
    let t = text(&mut s, "A.   B. C.  D  E");
    // "C." is in a run of its own, and the spaces after it start the next one.
    s.execute("text.setRangeStyle", &json!({"id": t.0, "start": 8, "end": 10, "size": 30})).unwrap();
    assert!(matches!(node(&s, t).kind, NodeKind::Text(ref o) if o.runs.len() > 1));
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"spaces": true, "quotes": false, "dashes": false, "ellipsis": false})).unwrap();
    assert_eq!(plain(&s, t), "A. B. C. D  E");
    assert_eq!(r["replaced"]["spaces"], 2);
}

/// Ruby stays on the characters it was set on when Smart Punctuation makes the text before them
/// longer (curly quotes) or shorter (Smart Spaces), and no replacement takes in characters on both
/// sides of a ruby span's end: the fi with ruby on its i stays as letters, and a second space after
/// a period with ruby of its own stays.
#[test]
fn smart_punctuation_keeps_ruby_on_its_characters() {
    let mut s = session();
    let spans = |s: &Session, t| match node(s, t).kind {
        NodeKind::Text(o) => o.ruby.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(),
        _ => vec![],
    };
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "'A'.  base fit X.  Y", "font": "Source Sans 3"})).unwrap());
    sel(&mut s, &[t]);
    for (start, end) in [(1, 2), (6, 10), (12, 13), (18, 19)] {
        s.execute("type.ruby", &json!({"text": "r", "start": start, "end": end})).unwrap();
    }
    let r = s.execute("type.smartPunctuation", &json!({"spaces": true, "fiLigatures": true})).unwrap();
    assert_eq!(plain(&s, t), "‘A’. base fit X.  Y");
    assert_eq!((&r["replaced"]["spaces"], &r["replaced"]["fiLigatures"]), (&json!(1), &json!(0)));
    let text = plain(&s, t);
    let on: Vec<&str> = spans(&s, t).into_iter().map(|(a, b)| &text[a..b]).collect();
    assert_eq!(on, ["A", "base", "i", " "]);
}

/// Ruby stays on the characters it was set on when Change Case makes the characters before them, or
/// the ones it is on, longer (`İ`, `ŉ`) or shorter (`ſ`) in bytes, for a whole object, for a range
/// and for a script's `changeCaseTo`, and Undo puts it back.
#[test]
fn change_case_keeps_ruby_on_its_characters() {
    let ruby_on = |s: &Session, t| match node(s, t).kind {
        NodeKind::Text(o) => o.ruby.iter().map(|r| o.plain_text().get(r.start..r.end).map(str::to_string)).collect::<Vec<_>>(),
        _ => vec![],
    };
    let on = |text: &str| vec![Some(text.to_string())];
    let script = |case: &str| {
        let source = format!("app.activeDocument.textFrames[0].characters[0].changeCaseTo(CaseChangeType.{case});");
        ("script.run", json!({"source": source, "name": "t.js"}))
    };
    // The text, the characters with ruby, the change, and the text and those characters after it.
    let cases = [
        ("İ漢x", "漢", ("type.changeCase", json!({"case": "lower"})), "i\u{307}漢x", "漢"),
        ("ſ漢x", "漢", ("type.changeCase", json!({"case": "upper"})), "S漢X", "漢"),
        ("ŉ漢x", "ŉ", ("type.changeCase", json!({"case": "upper"})), "\u{2BC}N漢X", "\u{2BC}N"),
        ("İ漢x", "漢", ("type.changeCase", json!({"case": "lower", "start": 0, "end": 2})), "i\u{307}漢x", "漢"),
        ("İ漢x", "漢", script("LOWERCASE"), "i\u{307}漢x", "漢"),
        ("ſ漢x", "漢", script("UPPERCASE"), "S漢x", "漢"),
    ];
    for (before, base, (command, params), after, kept) in cases {
        let mut s = session();
        let t = text(&mut s, before);
        sel(&mut s, &[t]);
        let start = before.find(base).unwrap();
        s.execute("type.ruby", &json!({"text": "r", "start": start, "end": start + base.len()})).unwrap();
        assert_eq!(ruby_on(&s, t), on(base), "{before}");
        s.execute(command, &params).unwrap();
        assert_eq!(plain(&s, t), after, "{command} {params}");
        assert_eq!(ruby_on(&s, t), on(kept), "{command} {params}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((plain(&s, t).as_str(), ruby_on(&s, t)), (before, on(base)), "{command} {params}");
    }
}

/// Expert Fractions leaves a fraction next to a digit of another script as it is.
#[test]
fn expert_fractions_skip_fractions_next_to_digits_of_any_script() {
    let mut s = session();
    let words = "\u{662}1/2 1/2\u{662} 1/2.\u{662} 1/2";
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": words, "font": "Source Sans 3"})).unwrap());
    sel(&mut s, &[t]);
    let r = s.execute("type.smartPunctuation", &json!({"fractions": true})).unwrap();
    assert_eq!(plain(&s, t), "\u{662}1/2 1/2\u{662} 1/2.\u{662} ½");
    assert_eq!(r["replaced"]["fractions"], 1);
}

#[test]
fn convert_point_area_roundtrip() {
    let mut s = session();
    let t = text(&mut s, "Some words");
    sel(&mut s, &[t]);
    s.execute("type.convertToAreaType", &json!({})).unwrap();
    let NodeKind::Text(tt) = &node(&s, t).kind else { panic!() };
    assert!(matches!(tt.kind, TextKind::Area { .. }));
    assert_eq!(tt.plain_text(), "Some words");
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let NodeKind::Text(tt) = &node(&s, t).kind else { panic!() };
    assert!(matches!(tt.kind, TextKind::Point));
    assert_eq!(tt.plain_text(), "Some words");
}

/// Convert To Point Type keeps each line of area type where it was when the frame had room for
/// only some of the spaces typed at its end: point type counts them all, so the type moves by what
/// the frame left out, or, when its lines differ, each paragraph's right indent takes it. A line
/// with no typed spaces stays where it was too.
#[test]
fn area_type_whose_frame_cut_its_typed_spaces_short_converts_to_point_type_in_place() {
    // Where each line's first glyph is, by line.
    let starts = |s: &Session, id: NodeId| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("type") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        lay.lines.iter().map(|l| (t.xf * lay.glyphs[l.glyph_start].origin).x).collect::<Vec<_>>()
    };
    let spaced = format!("Zorbin{}", " ".repeat(20));
    for words in [spaced.clone(), format!("{spaced}\nNext"), format!("Next\n{spaced}"), format!("Next\u{2028}Wave\n{spaced}")] {
        for justify in ["center", "right"] {
            let case = format!("{words:?} {justify}");
            let mut s = session();
            let t = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": words, "area": {"width": 80, "height": 80}})).unwrap());
            s.execute("text.setStyle", &json!({"ids": [t.0], "justify": justify})).unwrap();
            let before = starts(&s, t);
            let cut = words.split(['\n', '\u{2028}']).position(|p| p.ends_with(' ')).unwrap();
            assert!(before[cut].abs() < 0.05, "{case}: the spaces take their line to the frame's left edge, at {}", before[cut]);
            sel(&mut s, &[t]);
            s.execute("type.convertToPointType", &json!({})).unwrap();
            let NodeKind::Text(tt) = &node(&s, t).kind else { panic!("type") };
            assert!(matches!(tt.kind, TextKind::Point), "{case}");
            let after = starts(&s, t);
            assert_eq!(after.len(), before.len(), "{case}");
            for (k, (a, b)) in after.iter().zip(&before).enumerate() {
                assert!((a - b).abs() < 1e-3, "{case}: line {k} moved from {b} to {a}");
            }
        }
    }
    // A wrapped paragraph: its wrap becomes a forced line break, so its lines differ, and the last
    // one moves by its share of the spaces the frame had no room for.
    let words = format!("Wavewave Zorbin{}", " ".repeat(40));
    for justify in ["center", "right"] {
        let mut s = session();
        let t = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": words, "area": {"width": 80, "height": 80}})).unwrap());
        s.execute("text.setStyle", &json!({"ids": [t.0], "justify": justify})).unwrap();
        let before = starts(&s, t);
        assert_eq!(before.len(), 2, "{justify}: it wraps");
        sel(&mut s, &[t]);
        s.execute("type.convertToPointType", &json!({})).unwrap();
        let after = starts(&s, t);
        assert_eq!(after.len(), 2, "{justify}");
        assert!((after[0] - before[0]).abs() < 1e-3, "{justify}: {before:?} → {after:?}");
        assert!(after[1] < before[1] - 1.0, "{justify}: {before:?} → {after:?}");
    }
}

#[test]
fn type_conversion_availability_requires_its_source_kind() {
    let mut s = session();
    let point = text(&mut s, "Point");
    let area = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": "Area", "area": {"width": 100, "height": 50}})).unwrap());
    let rectangle = rect(&mut s, 200.0, 50.0, 20.0, 20.0);
    let to_area = find_command("type.convertToAreaType").unwrap();
    let to_point = find_command("type.convertToPointType").unwrap();
    for (selection, can_convert_to_area, can_convert_to_point) in
        [(&[point][..], true, false), (&[area][..], false, true), (&[rectangle][..], false, false), (&[area, point][..], true, true)]
    {
        sel(&mut s, selection);
        for (spec, can_convert) in [(to_area, can_convert_to_area), (to_point, can_convert_to_point)] {
            let info = spec.info(&s);
            assert_eq!(info.enabled, can_convert, "{} on {selection:?}", info.id);
            assert_eq!(info.disabled_reason.is_some(), !can_convert, "{} on {selection:?}", info.id);
        }
    }

    sel(&mut s, &[rectangle, point]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    sel(&mut s, &[group]);
    assert!(to_area.info(&s).enabled);
    assert!(!to_point.info(&s).enabled);
}

/// An inapplicable conversion is disabled and leaves undo history intact. With point type and
/// area type selected, Convert To Area Type converts the point type in one undo step, and
/// Convert To Point Type then converts both in another.
#[test]
fn inapplicable_type_conversions_record_no_undo_step() {
    let mut s = session();
    let p = text(&mut s, "Point");
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": "Area", "area": {"width": 100, "height": 50}})).unwrap());
    for (c, id) in [("type.convertToAreaType", a), ("type.convertToPointType", p)] {
        select_with_a_step_to_redo(&mut s, &[id]);
        let before = history(&s);
        assert!(matches!(s.execute(c, &json!({})), Err(EngineError::Disabled(..))), "{c}");
        assert_eq!(history(&s), before, "{c}");
    }
    for c in ["type.convertToAreaType", "type.convertToPointType"] {
        select_with_a_step_to_redo(&mut s, &[p, a]);
        let undo = history(&s).0;
        s.execute(c, &json!({})).unwrap();
        assert_eq!(history(&s), (undo + 1, 0, true), "{c}");
    }
}

#[test]
fn area_to_point_turns_wraps_into_breaks() {
    let mut s = session();
    let a = id_of(
        &s.execute("text.create", &json!({"x": 0, "y": 0, "text": "one two three four five six", "area": {"width": 40, "height": 200}})).unwrap(),
    );
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let txt = plain(&s, a);
    assert!(txt.contains('\u{2028}') && !txt.contains('\n'), "{txt:?}");
    assert_eq!(txt.replace('\u{2028}', " "), "one two three four five six");
}

/// Convert To Point Type keeps a wrapped line in its paragraph: a numbered list keeps its two
/// items, and each line stays where it was, with the paragraph space only between the items.
#[test]
fn area_to_point_keeps_the_paragraphs_of_a_wrapped_list() {
    let starts = |s: &Session, id: NodeId| {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("type") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        lay.lines.iter().map(|l| t.xf * lay.glyphs[l.glyph_start].origin).collect::<Vec<_>>()
    };
    let mut s = session();
    let words = "Mix the flour and the water and knead the dough\nLet the dough rest for an hour";
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": words, "size": 16, "area": {"width": 170, "height": 300}})).unwrap());
    s.execute("text.setFormat", &json!({"ids": [a.0], "list": "number", "spaceAfter": 8})).unwrap();
    let before = starts(&s, a);
    assert!(before.len() > 2, "the items wrap: {before:?}");
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let NodeKind::Text(t) = &node(&s, a).kind else { panic!("type") };
    assert_eq!(t.paragraph_count(), 2, "{:?}", t.plain_text());
    let after = starts(&s, a);
    assert_eq!(after.len(), before.len());
    for (a, b) in after.iter().zip(&before) {
        assert!((*a - *b).hypot() < 0.01, "{before:?} → {after:?}");
    }
}

/// Ruby on a word after a wrap stays on that word, though the forced line break takes more bytes
/// than the space it replaces.
#[test]
fn area_to_point_moves_ruby_with_its_word() {
    let mut s = session();
    let words = "alpha bravo delta gamma kappa omega";
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": words, "area": {"width": 80, "height": 200}})).unwrap());
    let NodeKind::Text(t) = &node(&s, a).kind else { panic!("type") };
    let lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines;
    assert!(lines.len() > 1, "it wraps");
    let (start, end) = (lines[1].start, lines[1].start + 5);
    let word = &words[start..end];
    let ruby = json!([{"start": start, "end": end, "text": "up"}]);
    s.execute("text.editRange", &json!({"id": a.0, "start": start, "end": end, "insert": word, "ruby": ruby})).unwrap();
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let NodeKind::Text(t) = &node(&s, a).kind else { panic!("type") };
    let plain = t.plain_text();
    assert_eq!(t.ruby.iter().map(|r| plain.get(r.start..r.end)).collect::<Vec<_>>(), [Some(word)], "{plain:?}");
}

/// A space at the end of a warichu block is set with the block, so only the space after the block
/// gives way to the forced line break.
#[test]
fn area_to_point_keeps_the_spaces_of_a_warichu_block() {
    let mut s = session();
    let words = "ab\u{3000} 00000000000000000000";
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": words, "size": 12, "area": {"width": 60, "height": 400}})).unwrap());
    s.execute("text.setRangeStyle", &json!({"id": a.0, "start": 0, "end": "ab\u{3000}".len(), "warichu": true})).unwrap();
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let txt = plain(&s, a);
    assert!(txt.starts_with("ab\u{3000}\u{2028}0"), "{txt:?}");
}

/// In vertical type a space at the end of a tate-chu-yoko block is set with the block, so only the
/// space after the block gives way to the forced line break.
#[test]
fn area_to_point_keeps_the_spaces_of_a_tate_chu_yoko_block() {
    let mut s = session();
    let words = "ab\u{3000} 00000000000000000000";
    let area = json!({"width": 400, "height": 60});
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": words, "size": 12, "vertical": true, "area": area})).unwrap());
    s.execute("text.setRangeStyle", &json!({"id": a.0, "start": 0, "end": "ab\u{3000}".len(), "tateChuYoko": true})).unwrap();
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let txt = plain(&s, a);
    assert!(txt.starts_with("ab\u{3000}\u{2028}0"), "{txt:?}");
}

/// Convert To Point Type keeps the lines that a paragraph return or a forced line break (U+2028)
/// starts as they are: neither gets a paragraph return added after it.
#[test]
fn area_to_point_keeps_forced_line_breaks() {
    let mut s = session();
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": "ab\u{2028}c\nd", "area": {"width": 300, "height": 200}})).unwrap());
    sel(&mut s, &[a]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    assert_eq!(plain(&s, a), "ab\u{2028}c\nd");
}

#[test]
fn placeholder_and_insert_characters() {
    let mut s = session();
    let t = text(&mut s, "x");
    sel(&mut s, &[t]);
    s.execute("type.fillPlaceholder", &json!({})).unwrap();
    assert!(plain(&s, t).len() > 10);
    s.execute("text.setText", &json!({"text": "A"})).unwrap();
    s.execute("type.insert", &json!({"char": "emDash"})).unwrap();
    s.execute("type.insert", &json!({"char": "copyright"})).unwrap();
    s.execute("type.insert", &json!({"text": "z"})).unwrap();
    assert_eq!(plain(&s, t), "A—©z");
    assert!(s.execute("type.insert", &json!({"char": "nope"})).is_err());
}

/// Type › Insert Break Character › Forced Line Break (`type.insert {char: "forcedLineBreak"}`)
/// starts a new line in the same paragraph (U+2028, as Shift+Enter types it), so the paragraph's
/// space before does not come between the two lines; `paragraphReturn` starts a new paragraph.
/// Each insert is one undo step.
#[test]
fn insert_forced_line_break_differs_from_paragraph_return() {
    fn second_line_gap(s: &Session, id: NodeId) -> f64 {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("not text") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        assert_eq!(lay.lines.len(), 2, "{:?}", t.plain_text());
        lay.lines[1].baseline - lay.lines[0].baseline
    }
    let mut s = session();
    let mut gaps = Vec::new();
    for (c, want) in [("forcedLineBreak", "ab\u{2028}c"), ("paragraphReturn", "ab\nc")] {
        let t = text(&mut s, "ab");
        sel(&mut s, &[t]);
        s.execute("text.setFormat", &json!({"ids": [t.0], "spaceBefore": 30})).unwrap();
        let steps = undo_len(&s);
        s.execute("type.insert", &json!({"char": c})).unwrap();
        assert_eq!(undo_len(&s), steps + 1, "{c}");
        s.execute("type.insert", &json!({"text": "c"})).unwrap();
        assert_eq!(plain(&s, t), want, "{c}");
        gaps.push(second_line_gap(&s, t));
    }
    assert!(gaps[1] - gaps[0] > 29.0, "space before only at the paragraph return: {gaps:?}");
    // The same character by `unicode` and by `text`.
    let t = text(&mut s, "");
    sel(&mut s, &[t]);
    s.execute("type.insert", &json!({"unicode": "2028"})).unwrap();
    s.execute("type.insert", &json!({"text": "\u{2028}"})).unwrap();
    assert_eq!(plain(&s, t), "\u{2028}\u{2028}");
}

/// While the Type tool edits text, the Insert Special, Whitespace and Break menu items
/// (`type.insert` without `ids`) insert at its caret or replace its selection, as one undo step,
/// and the caret goes after the insertion; `ids` still appends to those objects.
#[test]
fn insert_character_goes_to_the_type_tool_caret() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 300.0), v).unwrap();
    }
    let t = s.doc().unwrap().selection.objects[0];
    s.tool_text("abcd", v).unwrap();
    for _ in 0..2 {
        s.tool_key(ToolKey::Left, Mods::default(), v).unwrap();
    }
    let steps = undo_len(&s);
    s.execute("type.insert", &json!({"text": ""})).unwrap();
    assert_eq!(undo_len(&s), steps, "an empty insert changes nothing");
    s.execute("type.insert", &json!({"char": "forcedLineBreak"})).unwrap();
    assert_eq!(plain(&s, t), "ab\u{2028}cd");
    assert_eq!(s.tool_options()["caret"], json!(5));
    s.tool_text("X", v).unwrap();
    assert_eq!(plain(&s, t), "ab\u{2028}Xcd");
    s.tool_key(ToolKey::Left, Mods { shift: true, ..Mods::default() }, v).unwrap();
    s.execute("type.insert", &json!({"char": "paragraphReturn"})).unwrap();
    assert_eq!(plain(&s, t), "ab\u{2028}\ncd");
    s.execute("type.insert", &json!({"ids": [t.0], "text": "!"})).unwrap();
    assert_eq!(plain(&s, t), "ab\u{2028}\ncd!");
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "ab\u{2028}Xcd", "the replacement is one undo step");
}

/// `type.insert {font?, style?}` sets the inserted text alone in that font: the rest of its
/// formatting, a glyph choice aside, is that of the text it goes into. Text in that font already
/// keeps its Variable Font settings, and a font that isn't available comes with a warning.
#[test]
fn inserted_characters_take_the_given_font() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, variable_font};
    vectorcraft_text::FontDb::global().add_font(variable_font().expect("the test font builds"));
    let own = vectorcraft_text::FALLBACK_FAMILY;
    let runs = |s: &Session, id: NodeId| match &node(s, id).kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.font_family.clone(), r.style.font_style.clone(), r.style.size)).collect(),
        _ => Vec::new(),
    };
    let run = |text: &str, font: &str, style: &str| (text.to_string(), font.to_string(), style.to_string(), 30.0);
    let mut s = session();
    let (a, b) = (text(&mut s, "ab"), text(&mut s, "cd"));
    s.execute("text.setStyle", &json!({"ids": [a.0, b.0], "font": own, "style": "Regular", "size": 30})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": b.0, "start": 1, "end": 2, "font": VARIABLE_FAMILY, "fontAxes": {"wght": 650}})).unwrap();
    let steps = undo_len(&s);
    let r = s.execute("type.insert", &json!({"text": "l", "font": VARIABLE_FAMILY, "ids": [a.0, b.0]})).unwrap();
    assert_eq!(r, json!({"ids": [a.0, b.0]}));
    assert_eq!(undo_len(&s), steps + 1);
    assert_eq!(runs(&s, a), [run("ab", own, "Regular"), run("l", VARIABLE_FAMILY, "Regular")]);
    // The same font by its PostScript name is no other font.
    s.execute("type.insert", &json!({"text": "n", "font": "VaritestSans-Regular", "ids": [b.0]})).unwrap();
    assert_eq!(runs(&s, b), [run("c", own, "Regular"), run("dln", VARIABLE_FAMILY, "Regular")]);
    let NodeKind::Text(t) = &node(&s, b).kind else { panic!("not text") };
    assert_eq!(t.runs[1].style.font_axes.get("wght"), Some(&650.0), "its own font keeps the axes");

    // A style alone, and empty text, which takes the font without an empty run left over.
    s.execute("type.insert", &json!({"text": "n", "style": "Bold", "ids": [a.0]})).unwrap();
    assert_eq!(runs(&s, a).last(), Some(&run("n", VARIABLE_FAMILY, "Bold")));
    s.execute("text.setText", &json!({"ids": [a.0], "text": ""})).unwrap();
    s.execute("type.insert", &json!({"text": "x", "font": own, "style": "Regular", "ids": [a.0]})).unwrap();
    assert_eq!(runs(&s, a), [run("x", own, "Regular")]);

    // A missing font, and then the text is in it already; and a value that is no font.
    for _ in 0..2 {
        let r = s.execute("type.insert", &json!({"text": "y", "font": "No Such Family 4711", "ids": [a.0]})).unwrap();
        assert!(r["warning"].as_str().is_some_and(|w| w.contains("No Such Family 4711")), "{r}");
    }
    let before = (undo_len(&s), runs(&s, a));
    for p in [json!({"text": "z", "font": 5, "ids": [a.0]}), json!({"text": "z", "style": true, "ids": [a.0]})] {
        assert!(s.execute("type.insert", &p).is_err(), "{p}");
    }
    assert_eq!((undo_len(&s), runs(&s, a)), before, "a refused value changes nothing");

    // At the Type tool's caret: deleting the selected text leaves the surrounding font alone.
    // The next nonempty insertion can choose its own font.
    sel(&mut s, &[b]);
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b.0, "anchor": 0, "caret": 4}));
    s.execute("type.insert", &json!({"text": "", "font": VARIABLE_FAMILY})).unwrap();
    assert_eq!(runs(&s, b), [run("", own, "Regular")]);
    s.execute("type.insert", &json!({"text": "n", "font": VARIABLE_FAMILY})).unwrap();
    assert_eq!(runs(&s, b), [run("n", VARIABLE_FAMILY, "Regular")]);
}

/// A character inserted while typing keeps the typing first, as a step of its own, and goes in at
/// the caret after it, with Performance › Real-time Drawing and Editing off too.
#[test]
fn inserting_a_character_while_typing_keeps_the_typing() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    s.prefs.real_time_drawing = false;
    s.prefs.placeholder_text = false;
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 300.0), v).unwrap();
    }
    let t = s.doc().unwrap().selection.objects[0];
    s.tool_text("ab", v).unwrap();
    s.execute("type.insert", &json!({"text": "c"})).unwrap();
    assert_eq!(plain(&s, t), "abc");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "ab", "the insertion is a step of its own");
}

/// `type.insert` by code (#5108): `code` as a Windows Alt+0 code types (Windows-1252 for
/// 128–159, the code point otherwise), `unicode` as a hex code point.
#[test]
fn insert_a_character_by_its_code() {
    let mut s = session();
    let t = text(&mut s, "");
    sel(&mut s, &[t]);
    for p in [
        json!({"code": 176}),
        json!({"code": 177}),
        json!({"code": 151}),
        json!({"code": 215}),
        json!({"code": 8364}),
        json!({"unicode": "00B0"}),
        json!({"unicode": "U+2014"}),
    ] {
        s.execute("type.insert", &p).unwrap();
    }
    assert_eq!(plain(&s, t), "°±—×€°—");
    for p in [
        json!({"code": 129}),
        json!({"code": 7}),
        json!({"code": -1}),
        json!({"code": 1_114_112}),
        json!({"unicode": "D800"}),
        json!({"unicode": "zz"}),
        json!({}),
    ] {
        assert!(s.execute("type.insert", &p).is_err(), "{p}");
    }
    assert_eq!(plain(&s, t), "°±—×€°—");
}

#[test]
fn area_placeholder_fills_frame() {
    let mut s = session();
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 0, "text": "", "area": {"width": 300, "height": 300}})).unwrap());
    sel(&mut s, &[a]);
    s.execute("type.fillPlaceholder", &json!({})).unwrap();
    assert!(plain(&s, a).len() > 400);
}

/// Fill with Placeholder Text on type that holds its placeholder text already (point type, and area
/// type filled to its frame), and `type.insert` with an empty `text`, record no undo step and reply
/// with the objects. Inserting text is one undo step.
#[test]
fn placeholder_and_insert_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let t = text(&mut s, "x");
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": "", "area": {"width": 300, "height": 300}})).unwrap());
    sel(&mut s, &[t, a]);
    s.execute("type.fillPlaceholder", &json!({})).unwrap();
    select_with_a_step_to_redo(&mut s, &[t, a]);
    let before = (history(&s), plain(&s, t), plain(&s, a));
    for (c, p) in [("type.fillPlaceholder", json!({})), ("type.insert", json!({"text": ""}))] {
        assert_eq!(s.execute(c, &p).unwrap(), json!({"ids": [t.0, a.0]}), "{c}");
        assert_eq!((history(&s), plain(&s, t), plain(&s, a)), before, "{c}");
    }
    s.execute("type.insert", &json!({"text": "z"})).unwrap();
    assert_eq!(history(&s), (before.0.0 + 1, 0, true));
}

#[test]
fn font_and_size_menu_items_use_set_style() {
    let mut s = session();
    let t = text(&mut s, "x");
    sel(&mut s, &[t]);
    s.execute("text.setStyle", &json!({"size": 36})).unwrap();
    s.execute("text.setStyle", &json!({"font": "Inter"})).unwrap();
    let NodeKind::Text(tt) = &node(&s, t).kind else { panic!() };
    assert_eq!(tt.first_style().size, 36.0);
    assert_eq!(tt.first_style().font_family, "Inter");
}

// ---------- View → Guides ----------

#[test]
fn make_release_clear_guides() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 1);
    assert!(matches!(node(&s, a).kind, NodeKind::Path { guide: true, .. }));
    assert!(selected(&s).is_empty());
    assert_eq!(s.execute("view.guides.release", &json!({})).unwrap()["count"], 1);
    assert!(matches!(node(&s, a).kind, NodeKind::Path { guide: false, .. }));
    sel(&mut s, &[a]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let n = undo_len(&s);
    assert_eq!(s.execute("view.guides.clear", &json!({})).unwrap()["count"], 2);
    assert!(s.doc().unwrap().doc.ruler_guides().is_empty());
    assert!(s.doc().unwrap().doc.node(a).is_none());
    assert_eq!(undo_len(&s), n + 1);
}

/// The anchor positions of `id`, which must be a path of one open subpath, and whether it is still a guide.
fn line_ends(s: &Session, id: NodeId) -> (Vec<(f64, f64)>, bool) {
    let NodeKind::Path { path, guide, .. } = &node(s, id).kind else { panic!("not a path") };
    let [sub] = &path.subpaths[..] else { panic!("not one subpath") };
    assert!(!sub.closed);
    (sub.anchors.iter().map(|a| (a.p.x, a.p.y)).collect(), *guide)
}

/// Release Guides turns ruler guides into paths with no fill or stroke, each in one undo step. An
/// artboard guide becomes a line across its artboard, and a canvas guide becomes a line across the
/// document's 16,383 pt drawing area.
#[test]
fn release_guides_turns_ruler_guides_into_paths() {
    let mut s = session();
    s.execute("artboard.new", &json!({})).unwrap();
    let g = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[g]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 50, "artboard": 0})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (ab, da) = (d.artboards[0].rect, d.drawing_area());
    assert!(da.x1 > ab.x1);
    let layer = s.doc().unwrap().current_layer();
    // The selected artboard guide goes, and a selected path across its artboard takes its place.
    s.execute("guide.select", &json!({"indexes": [1]})).unwrap();
    let n = undo_len(&s);
    assert_eq!(s.execute("view.guides.release", &json!({})).unwrap()["count"], 1);
    assert_eq!((guides(&s), undo_len(&s)), (vec![(false, 300.0)], n + 1));
    let [line] = selected(&s)[..] else { panic!("one path selected") };
    assert_eq!(line_ends(&s, line), (vec![(ab.x0, 50.0), (ab.x1, 50.0)], false));
    assert_eq!(node(&s, line).appearance, Appearance::basic(Paint::None, Paint::None, 0.0));
    assert_eq!(s.doc().unwrap().doc.parent_of(line), layer);
    assert!(matches!(node(&s, g).kind, NodeKind::Path { guide: true, .. }), "the guide path stays a guide");
    // Undo brings the guide back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s), vec![(false, 300.0), (false, 50.0)]);
    assert!(s.doc().unwrap().doc.node(line).is_none());
    // index releases the canvas guide as a 16,383 pt line across the drawing area.
    assert_eq!(s.execute("view.guides.release", &json!({"index": 0})).unwrap()["count"], 1);
    assert_eq!(guides(&s), vec![(false, 50.0)]);
    let [line] = selected(&s)[..] else { panic!("one path selected") };
    let (ends, is_guide) = line_ends(&s, line);
    assert_eq!((ends.clone(), is_guide), (vec![(da.x0, 300.0), (da.x1, 300.0)], false));
    assert!((ends[1].0 - ends[0].0 - vectorcraft_doc::DRAWING_AREA_SIDE).abs() < 1e-6);
    // ids releases those guide paths.
    assert_eq!(s.execute("view.guides.release", &json!({"ids": [g.0]})).unwrap()["count"], 1);
    assert!(matches!(node(&s, g).kind, NodeKind::Path { guide: false, .. }));
    assert_eq!(selected(&s), vec![g]);
    // Locked guides are not released: by index or ids, or with no guide selected.
    let still = guide_path(&mut s, 50.0);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    for p in [json!({"index": 0}), json!({"ids": [g.0]}), json!({})] {
        assert!(matches!(s.execute("view.guides.release", &p), Err(EngineError::Other(m)) if m == "guides are locked"), "{p}");
    }
    assert_eq!(guides(&s).len(), 1);
    assert!(matches!(node(&s, still).kind, NodeKind::Path { guide: true, .. }));
}

/// Release Guides releases every guide in isolation mode too, and selects only the paths in the isolated group.
#[test]
fn release_guides_selects_only_the_paths_in_the_isolated_group() {
    let mut s = session();
    let (outside, a, b) = (guide_path(&mut s, 0.0), guide_path(&mut s, 50.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("view.guides.release", &json!({})).unwrap()["count"], 2);
    let is_guide = |s: &Session, id: NodeId| matches!(node(s, id).kind, NodeKind::Path { guide: true, .. });
    assert_eq!((is_guide(&s, outside), is_guide(&s, a)), (false, false));
    assert_eq!((s.doc().unwrap().isolation, selected(&s)), (Some(g), vec![a]));
    // A ruler guide becomes a path on its layer, outside the group.
    assert_eq!(s.execute("view.guides.release", &json!({"index": 0})).unwrap()["count"], 1);
    assert!(guides(&s).is_empty());
    assert_eq!((s.doc().unwrap().isolation, selected(&s)), (Some(g), vec![]));
}

/// Release Guides leaves an angled artboard guide that touches only a corner of its artboard as a ruler guide: it has
/// no line of any length to make a path of, also where rounding leaves the ends of its line a hair apart (an artboard
/// off the origin). Released with a guide that does have one, only that one becomes a path.
#[test]
fn release_guides_keeps_a_guide_that_touches_only_a_corner() {
    let no_line = "Release Guides: the selected guides have no line on their artboards to release";
    for (x0, angle) in [(0.0, 45.0), (1.0, 15.0)] {
        let mut s = session();
        assert!(matches!(s.execute("view.guides.release", &json!({})), Err(EngineError::Other(m)) if m == "Release Guides: no guides"));
        s.edit("Move", |d, _| {
            d.artboards[0].rect = Rect::new(x0, 0.0, x0 + 800.0, 600.0);
            Ok(())
        })
        .unwrap();
        let board = s.doc().unwrap().doc.artboards[0].clone();
        let corner = vectorcraft_doc::Guide { angle, artboard: Some(board.id), ..vectorcraft_doc::Guide::new(false, 0.0) };
        let corner = vectorcraft_doc::Guide { pos: corner.normal().dot(craft_geom::Vec2::new(board.rect.x0, board.rect.y0)), ..corner };
        s.edit("Add", |d, _| Ok(d.add_ruler_guide(&corner))).unwrap();
        s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
        let n = undo_len(&s);
        for p in [json!({}), json!({"index": 0})] {
            let err = s.execute("view.guides.release", &p).unwrap_err();
            assert!(matches!(&err, EngineError::Other(m) if m == no_line), "{angle}°, {p}: {err}");
        }
        assert_eq!((guides(&s).len(), undo_len(&s), selected_guides(&s)), (1, n, vec![0]), "{angle}°");
        s.execute("guide.add", &json!({"vertical": false, "pos": 50, "artboard": 0})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0, 1]})).unwrap();
        assert_eq!(s.execute("view.guides.release", &json!({})).unwrap(), json!({"count": 1, "skipped": 1}), "{angle}°");
        let [line] = selected(&s)[..] else { panic!("{angle}°: one path selected") };
        assert_eq!(line_ends(&s, line), (vec![(board.rect.x0, 50.0), (board.rect.x1, 50.0)], false), "{angle}°");
        let d = &s.doc().unwrap().doc;
        let [kept] = &d.ruler_guides()[..] else { panic!("{angle}°: one ruler guide: {:?}", d.ruler_guides()) };
        assert_eq!((kept.slant(), kept.artboard), (Some(angle), Some(board.id)), "the corner guide stays");
    }
}

/// The direction of a two-anchor line, in degrees from the page's x axis (y down), from 0 to 180.
fn line_angle(ends: &[(f64, f64)]) -> f64 {
    let [(x0, y0), (x1, y1)] = ends[..] else { panic!("not a line of two anchors") };
    (y1 - y0).atan2(x1 - x0).to_degrees().rem_euclid(180.0)
}

/// A selected ruler guide rotates with `object.rotate` on its own, in one undo step, about the
/// middle of the line Release Guides makes of it. At 30° it stays a selected ruler guide at that
/// angle through the same middle, running edge to edge; Transform Again turns it on, a third turn
/// makes it horizontal, and undo gives the first guide back. `guide.list` reports the angle.
#[test]
fn rotating_a_ruler_guide_keeps_an_angled_ruler_guide() {
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let line = s.doc().unwrap().doc.guide_line(&s.doc().unwrap().doc.ruler_guides()[0]).unwrap();
    let mid = line.0.midpoint(line.1);
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let n = undo_len(&s);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert!(selected(&s).is_empty(), "no guide path is made");
    assert_eq!(selected_guides(&s), vec![0], "the guide stays selected");
    let one = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let [g] = &d.ruler_guides()[..] else { panic!("one ruler guide: {:?}", d.ruler_guides()) };
        assert_eq!(d.guide_span(g), None, "a canvas guide runs edge to edge");
        g.clone()
    };
    let g = one(&s);
    // Counter-clockwise on the page: the vertical line now runs at 120°, which is -60°.
    assert!(!g.vertical && g.slant().is_some_and(|a| close(a, -60.0)), "{g:?}");
    assert!(g.offset(mid).abs() < 1e-6, "it turns about its middle: {g:?}");
    let listed = s.execute("guide.list", &json!({})).unwrap();
    assert!(close(listed[0]["angle"].as_f64().unwrap(), -60.0), "{listed}");
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert!(one(&s).slant().is_some_and(|a| close(a, -30.0)), "{:?}", one(&s));
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let [(vertical, _)] = guides(&s)[..] else { panic!("one ruler guide") };
    assert!(!vertical && one(&s).slant().is_none(), "a quarter turn in all makes it horizontal: {:?}", one(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s), vec![(true, 100.0)]);
    assert!(s.execute("guide.list", &json!({})).unwrap()[0].get("angle").is_none(), "a vertical guide lists no angle");
}

/// With `guideLines: false`, a selected ruler guide rotated to 30° becomes a selected guide path
/// along the turned line; Transform Again turns that path on, and undo gives the ruler guide back.
#[test]
fn rotating_a_ruler_guide_without_guide_lines_makes_a_guide_path() {
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let line = s.doc().unwrap().doc.guide_line(&s.doc().unwrap().doc.ruler_guides()[0]).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let n = undo_len(&s);
    s.execute("object.rotate", &json!({"angle": 30, "guideLines": false})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert!(guides(&s).is_empty(), "the ruler guide is replaced");
    let [path] = selected(&s)[..] else { panic!("one guide path selected") };
    assert!(selected_guides(&s).is_empty());
    let (ends, guide) = line_ends(&s, path);
    assert!(guide, "the path is a guide");
    let (mid, len) = (line.0.midpoint(line.1), line.0.distance(line.1));
    let (a, b) = (craft_geom::Point::new(ends[0].0, ends[0].1), craft_geom::Point::new(ends[1].0, ends[1].1));
    assert!(a.midpoint(b).distance(mid) < 1e-6 && close(a.distance(b), len), "it turns about its middle");
    // Counter-clockwise on the page: the downward vertical line now points 30° toward the right.
    assert!(close(line_angle(&ends), 60.0), "{ends:?}");
    // Its bounding box turned with it: the box angle is the turn, which `absolute` reads.
    assert!(close(node(&s, path).bbox_angle, 30.0), "{}", node(&s, path).bbox_angle);
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert!(close(line_angle(&line_ends(&s, path).0), 30.0));
    assert!(close(node(&s, path).bbox_angle, 60.0), "{}", node(&s, path).bbox_angle);
    // An absolute 0° stands it upright again, about its middle.
    s.execute("object.rotate", &json!({"angle": 0, "absolute": true})).unwrap();
    let (ends, _) = line_ends(&s, path);
    assert!(close(line_angle(&ends), 90.0), "{ends:?}");
    assert!(close(ends[0].0, 100.0) && close(ends[1].0, 100.0), "{ends:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s), vec![(true, 100.0)]);
    assert!(s.doc().unwrap().doc.node(path).is_none());
}

/// A horizontal and a vertical ruler guide reflected with art across a slanted axis with `guideLines: false` become
/// guide paths whose boxes turn as the art's box does, so the selection box keeps that angle.
#[test]
fn reflecting_ruler_guides_keeps_their_box_axes_together() {
    let mut s = session();
    let a = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    s.execute("guide.add", &json!({"vertical": false, "pos": 45})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0, 1], "toggle": true})).unwrap();
    s.execute("object.reflect", &json!({"axis": 75, "guideLines": false})).unwrap();
    assert!(guides(&s).is_empty(), "both ruler guides become paths");
    let paths: Vec<NodeId> = selected(&s).into_iter().filter(|id| *id != a).collect();
    assert_eq!(paths.len(), 2, "both guide paths are selected with the art");
    for id in &paths {
        assert!(matches!(node(&s, *id).kind, NodeKind::Path { guide: true, .. }), "the path is a guide");
    }
    let angle = node(&s, a).bbox_angle;
    assert!(!close(angle, 0.0), "the art's box turns: {angle}");
    for id in &paths {
        assert!(close(node(&s, *id).bbox_angle, angle), "each guide path's box turns as the art's: {}", node(&s, *id).bbox_angle);
    }
    let all = selected(&s);
    assert!(close(s.doc().unwrap().doc.bbox_angle(&all), angle), "the selection box keeps that angle");
}

/// A rotation notes `guideBox` in the journal, whatever is selected, and its replay turns a guide path's box as the
/// command did; `guideBox: false` leaves the box square, is kept in the journal and is repeated by Transform Again. A
/// move notes nothing. A saved step without `guideBox`
/// (recorded before guide paths' boxes turned) leaves the box square to the page, so an absolute 45° recorded after it
/// turns the line as far as when it was recorded.
#[test]
fn a_saved_rotate_without_guide_box_keeps_the_guide_path_square() {
    let turned = |s: &mut Session, guide_box: Option<bool>| {
        s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
        let mut p = json!({"angle": 30});
        if let Some(on) = guide_box {
            p["guideBox"] = json!(on);
        }
        s.replay("object.rotate", &p).unwrap();
        let [path] = selected(s)[..] else { panic!("one guide path selected") };
        path
    };
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["guideBox"], true, "{:?}", s.journal.last());
    assert_eq!(s.journal.last().unwrap().1["guideLines"], true, "{:?}", s.journal.last());
    // Transforms of art alone note it too, even when the resolved matrix is axis-aligned, so replaying on another
    // selection turns the guide path's box. A move always translates and notes nothing.
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["guideBox"], true, "{:?}", s.journal.last());
    // This resolves to a quarter turn here, but replaying on unrotated art would turn by 120 degrees.
    s.execute("object.rotate", &json!({"angle": 120, "absolute": true})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["guideBox"], true, "{:?}", s.journal.last());
    s.execute("object.scale", &json!({"sx": 150, "basis": "page"})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["guideBox"], true, "{:?}", s.journal.last());
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert!(s.journal.last().unwrap().1.get("guideBox").is_none(), "{:?}", s.journal.last());
    assert!(s.journal.last().unwrap().1.get("guideLines").is_none(), "{:?}", s.journal.last());
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    assert!(s.journal.last().unwrap().1.get("guideBox").is_none(), "{:?}", s.journal.last());
    // guideBox: false leaves the box square, the journal keeps the false, and Transform Again repeats it.
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30, "guideBox": false, "guideLines": false})).unwrap();
    let [path] = selected(&s)[..] else { panic!("one guide path selected") };
    assert!(close(node(&s, path).bbox_angle, 0.0), "guideBox false: {}", node(&s, path).bbox_angle);
    assert_eq!(s.journal.last().unwrap().1["guideBox"], false, "{:?}", s.journal.last());
    assert_eq!(s.journal.last().unwrap().1["guideLines"], false, "{:?}", s.journal.last());
    sel(&mut s, &[]);
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let [again] = selected(&s)[..] else { panic!("the second guide path selected") };
    assert!(again != path && close(node(&s, again).bbox_angle, 0.0), "Transform Again: {}", node(&s, again).bbox_angle);
    assert_eq!(s.journal.last().unwrap().1["guideBox"], false, "{:?}", s.journal.last());
    assert!(s.execute("object.rotate", &json!({"angle": 30, "guideBox": 1})).is_err(), "guideBox must be a bool");
    assert!(s.execute("object.rotate", &json!({"angle": 30, "guideLines": 1})).is_err(), "guideLines must be a bool");
    // An old saved repeat leaves the new guide path's box square even after a live rotation stored true.
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30, "guideLines": false})).unwrap();
    let [path] = selected(&s)[..] else { panic!("one guide path selected") };
    assert!(close(node(&s, path).bbox_angle, 30.0), "default rotation: {}", node(&s, path).bbox_angle);
    sel(&mut s, &[]);
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.replay("object.transformAgain", &json!({})).unwrap();
    let [again] = selected(&s)[..] else { panic!("the second guide path selected") };
    assert!(again != path && close(node(&s, again).bbox_angle, 0.0), "an old saved repeat: {}", node(&s, again).bbox_angle);
    // Store true again so a null option must apply the same legacy fallback as an omitted key.
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    sel(&mut s, &[]);
    s.execute("guide.add", &json!({"vertical": false, "pos": 500})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.replay("object.transformAgain", &json!({"guideBox": null})).unwrap();
    let [null_again] = selected(&s)[..] else { panic!("the third guide path selected") };
    assert!(null_again != again && close(node(&s, null_again).bbox_angle, 0.0), "a null saved repeat: {}", node(&s, null_again).bbox_angle);
    let mut s = session();
    let path = turned(&mut s, Some(true));
    assert!(close(node(&s, path).bbox_angle, 30.0), "a replay noted with guideBox: {}", node(&s, path).bbox_angle);
    let mut s = session();
    let path = turned(&mut s, None);
    assert!(close(node(&s, path).bbox_angle, 0.0), "an old saved step: {}", node(&s, path).bbox_angle);
    s.replay("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    assert!(close(line_angle(&line_ends(&s, path).0), 180.0 - 75.0), "{:?}", line_ends(&s, path).0);
}

/// A ruler guide turned by a quarter turn stays a ruler guide, horizontal now, through the same
/// middle; a turn of 0 changes nothing and records no undo step; a copy leaves the guide where it
/// was; and locked guides cannot be rotated.
#[test]
fn ruler_guides_turned_square_stay_ruler_guides() {
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let mid = {
        let d = &s.doc().unwrap().doc;
        let (a, b) = d.guide_line(&d.ruler_guides()[0]).unwrap();
        a.midpoint(b)
    };
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let n = undo_len(&s);
    s.execute("object.rotate", &json!({"angle": 0})).unwrap();
    assert_eq!((guides(&s), undo_len(&s)), (vec![(true, 100.0)], n));
    // Guides alone have no bounding box angle for `absolute` to set.
    assert!(s.execute("object.rotate", &json!({"angle": 90, "absolute": true})).is_err());
    assert_eq!((guides(&s), undo_len(&s)), (vec![(true, 100.0)], n));
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let [(vertical, pos)] = guides(&s)[..] else { panic!("one ruler guide") };
    assert!(!vertical && close(pos, mid.y), "{pos}");
    assert_eq!((selected_guides(&s), undo_len(&s)), (vec![0], n + 1));
    // A copy at 45° adds an angled ruler guide, selected, and keeps the first one.
    s.execute("object.rotate", &json!({"angle": 45, "copy": true})).unwrap();
    assert_eq!(guides(&s).len(), 2);
    assert!(selected(&s).is_empty());
    assert_eq!(selected_guides(&s), vec![1], "the copy is selected");
    let copy = s.doc().unwrap().doc.ruler_guides()[1].clone();
    assert!(copy.slant().is_some_and(|a| close(a.abs(), 45.0)), "{copy:?}");
    // Locked guides are deselected, and nothing is left to rotate.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert!(s.execute("object.rotate", &json!({"angle": 30})).is_err());
    assert_eq!(guides(&s).len(), 2);
}

/// Art and a ruler guide selected together rotate about the center of the art's box and the
/// guide's line together, and the angled guide survives a save and reopen as an angled ruler guide.
#[test]
fn a_ruler_guide_rotates_with_the_selected_art() {
    let mut s = session();
    let a = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![a], vec![0]));
    let center = {
        let d = &s.doc().unwrap().doc;
        let (p, q) = d.guide_line(&d.ruler_guides()[0]).unwrap();
        Rect::from_points(p, q).union(bounds(&s, a)).center()
    };
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let [(vertical, pos)] = guides(&s)[..] else { panic!("one ruler guide") };
    assert!(vertical && close(pos, center.x + (50.0 - center.y)), "{pos}");
    let turned = bounds(&s, a);
    assert!(close(turned.center().x, center.x + (150.0 - center.y)), "{turned:?}");
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![a], vec![0]), "the guide stays a selected ruler guide");
    let turned = s.doc().unwrap().doc.ruler_guides()[0].clone();
    // The vertical guide turned 20° more runs at 110°, which is -70°.
    assert!(turned.slant().is_some_and(|angle| close(angle, -70.0)), "{turned:?}");
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let [saved] = &back.ruler_guides()[..] else { panic!("one ruler guide reopened") };
    assert_eq!((saved.vertical, saved.pos, saved.angle, saved.id), (turned.vertical, turned.pos, turned.angle, turned.id), "it reopens as it was");
    // With anchors selected with Direct Selection, the selected guide turns with them.
    s.execute("guide.add", &json!({"vertical": true, "pos": 600})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    s.execute("guide.select", &json!({"indexes": [1], "toggle": true})).unwrap();
    assert!(!s.doc().unwrap().selection.anchors.is_empty());
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    assert!(!guides(&s)[1].0, "the vertical guide is horizontal now: {:?}", guides(&s));
    // With guideLines false, an oblique turn of direct-selected anchors turns the guide path's box unless guideBox is
    // false.
    for (params, angle) in [(json!({"angle": 30, "guideLines": false}), 30.0), (json!({"angle": 30, "guideBox": false, "guideLines": false}), 0.0)] {
        let mut s = session();
        let a = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
        s.execute("guide.add", &json!({"vertical": true, "pos": 600})).unwrap();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
        assert!(!s.doc().unwrap().selection.anchors.is_empty());
        s.execute("object.rotate", &params).unwrap();
        assert!(guides(&s).is_empty(), "the ruler guide becomes a guide path");
        let paths: Vec<NodeId> = selected(&s).into_iter().filter(|id| *id != a).collect();
        let [path] = paths[..] else { panic!("the guide path is selected with the anchors") };
        assert!(close(node(&s, path).bbox_angle, angle), "{}: {}", params, node(&s, path).bbox_angle);
    }
}

/// The reply to a transform with `guideLines: false` lists the guide paths it makes of ruler guides: for a guide
/// alone, with a copy, beside selected art and beside direct-selected anchors.
#[test]
fn a_transform_replies_with_the_guide_paths_it_makes() {
    fn reply_ids(r: &Value) -> Vec<NodeId> {
        r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect()
    }
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    // A copy keeps the ruler guide and adds a guide path, the only new object.
    let r = s.execute("object.rotate", &json!({"angle": 45, "copy": true, "guideLines": false})).unwrap();
    let [copy] = selected(&s)[..] else { panic!("the copy is selected") };
    assert_eq!(reply_ids(&r), vec![copy]);
    // Without a copy the guide becomes a guide path.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let r = s.execute("object.rotate", &json!({"angle": 30, "guideLines": false})).unwrap();
    let [path] = selected(&s)[..] else { panic!("one guide path selected") };
    assert_ne!(path, copy);
    assert_eq!(reply_ids(&r), vec![path]);
    // With art selected, the reply lists the art and then the guide path.
    let a = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    let r = s.execute("object.rotate", &json!({"angle": 20, "guideLines": false})).unwrap();
    let paths: Vec<NodeId> = selected(&s).into_iter().filter(|id| *id != a).collect();
    let [mixed] = paths[..] else { panic!("the guide path is selected with the art") };
    assert_eq!(reply_ids(&r), vec![a, mixed]);
    // With direct-selected anchors, the guide path joins the reply too.
    s.execute("guide.add", &json!({"vertical": true, "pos": 600})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    assert!(!s.doc().unwrap().selection.anchors.is_empty());
    let r = s.execute("object.rotate", &json!({"angle": 30, "guideLines": false})).unwrap();
    let anchored: Vec<NodeId> = selected(&s).into_iter().filter(|id| *id != a).collect();
    let [made] = anchored[..] else { panic!("the guide path is selected with the path") };
    assert!(line_ends(&s, made).1, "it is a guide path");
    assert!(reply_ids(&r).contains(&made), "{r}");
}

#[test]
fn ruler_guides_and_lock() {
    let mut s = session();
    assert_eq!(s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap()["index"], 0);
    s.execute("guide.move", &json!({"index": 0, "pos": 70})).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[0].pos, 70.0);
    assert_eq!(s.execute("view.guides.lock", &json!({})).unwrap()["locked"], true);
    assert!(s.guides_locked());
    assert!(matches!(s.execute("guide.remove", &json!({"index": 0})), Err(EngineError::Disabled(..))));
    s.execute("view.guides.lock", &json!({})).unwrap();
    s.execute("guide.remove", &json!({"index": 0})).unwrap();
    assert!(s.doc().unwrap().doc.ruler_guides().is_empty());
    assert!(s.execute("guide.remove", &json!({"index": 0})).is_err());
}

/// While guides are locked, a guide dragged out of a ruler and `guide.add` still make new guides,
/// each in one undo step and not selected. The ruler guides and guide paths in the document, the
/// new guides included, can't be selected, moved or deleted.
#[test]
fn new_guides_can_be_made_while_guides_are_locked() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let path = guide_path(&mut s, 300.0);
    s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let n = undo_len(&s);
    s.ruler_guide(true, &PointerEvent::new(PointerKind::Drag, 153.0, 30.0), true, v).unwrap();
    s.ruler_guide(true, &PointerEvent::new(PointerKind::Up, 153.0, 30.0), true, v).unwrap();
    assert_eq!(guides(&s), [(false, 50.0), (true, 153.0)]);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "New Guide");
    assert_eq!(s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap()["index"], 2);
    assert_eq!(guides(&s).len(), 3);
    assert_eq!(selected_guides(&s), Vec::<usize>::new());
    for (id, params) in [
        ("guide.select", json!({"indexes": [1]})),
        ("guide.move", json!({"index": 1, "pos": 170})),
        ("guide.remove", json!({"index": 1})),
        ("guide.setLayer", json!({"index": 1, "layer": s.doc().unwrap().current_layer().unwrap().0})),
    ] {
        assert!(matches!(s.execute(id, &params), Err(EngineError::Disabled(..))), "{id}");
    }
    assert_eq!(guides(&s).len(), 3);
    sel(&mut s, &[path]);
    assert!(selected(&s).is_empty(), "a guide path can't be selected");
}

#[test]
fn invalid_guide_lock_parameters_keep_guides_selected() {
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let before_undo = s.doc().unwrap().history.undo.len();
    for params in [json!({"locked": "false"}), json!({"locked": 1})] {
        assert!(s.execute("view.guides.lock", &params).is_err(), "accepted {params}");
        assert!(!s.guides_locked(), "locked guides for {params}");
        assert_eq!(selected_guides(&s), vec![0], "cleared selection for {params}");
        assert_eq!(s.doc().unwrap().history.undo.len(), before_undo, "recorded undo for {params}");
    }
    // Left out, it toggles; a null is refused.
    assert!(s.execute("view.guides.lock", &json!({"locked": null})).is_err());
    assert_eq!(s.execute("view.guides.lock", &json!(null)).unwrap(), json!({"locked": true}));
    assert_eq!(s.execute("view.guides.lock", &json!({})).unwrap(), json!({"locked": false}));
}

/// #1534: Lock Guides locks the paths made into guides too: they can't be selected (so neither
/// moved, reshaped nor deleted), by a click, a marquee or Select All, and locking lets them go.
#[test]
fn locked_guides_lock_guide_paths() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 20.0, 10.0, 10.0));
    sel(&mut s, &[a]);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    sel(&mut s, &[a, b]);
    assert_eq!(selected(&s), vec![b]);
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![b]);
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    sel(&mut s, &[a, b]);
    assert_eq!(selected(&s), vec![a, b]);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert_eq!(selected(&s), vec![b]);
}

/// A guide path added to the selection after another object stays unselected while Lock Guides is
/// on, and is selected once it is off.
#[test]
fn a_guide_path_added_after_another_object_stays_unselected_while_guides_are_locked() {
    let mut s = session();
    let b = rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    let g = guide_path(&mut s, 0.0);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    for id in [b, g] {
        s.execute("select.add", &json!({"ids": [id.0]})).unwrap();
    }
    assert_eq!(selected(&s), vec![b]);
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    s.execute("select.add", &json!({"ids": [g.0]})).unwrap();
    assert_eq!(selected(&s), vec![b, g]);
}

/// An id that names no object and a ruler guide's id, added to a selection after another object,
/// leave the selection as a whole new selection of the same ids would.
#[test]
fn a_missing_object_and_a_ruler_guide_added_after_another_object_stay_unselected() {
    let mut s = session();
    let (b, c) = (rect(&mut s, 20.0, 20.0, 10.0, 10.0), rect(&mut s, 40.0, 20.0, 10.0, 10.0));
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.add", &json!({"ids": [b.0]})).unwrap();
    let missing = NodeId(u64::MAX);
    s.select(|_, sel| sel.objects.extend([missing, guide, c])).unwrap();
    assert_eq!(selected(&s), vec![b, c]);
}

/// Exit Isolation Mode selects the isolated art, except a guide path while Lock Guides is on, so
/// a move after it leaves the guide where it is.
#[test]
fn exit_isolation_leaves_a_locked_guide_path_deselected() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    // A locked guide path can't be isolated; one isolated before Lock Guides went on stays isolated.
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert!(s.execute("object.isolate", &json!({"id": g.0})).is_err());
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    assert!(selected(&s).is_empty());
    let _ = s.execute("object.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(bounds(&s, g).x0, 0.0);
    // Lock Guides off: the guide is selected.
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    assert_eq!(selected(&s), vec![g]);
}

/// A ruler guide is not isolated, and isolation mode stays as it was.
#[test]
fn ruler_guides_are_not_isolated() {
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
    let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
    let err = s.execute("object.isolate", &json!({"id": guide.0})).unwrap_err();
    assert!(err.to_string().contains("ruler guides can't be isolated"), "{err}");
    assert_eq!(s.doc().unwrap().isolation, None);
}

/// Exit Isolation Mode on an isolated sublayer isolates its parent layer and selects the sublayer, one
/// layer per call, without an undo step; from the top-level layer it leaves isolation mode. `all: true`
/// leaves from any depth, a hidden parent layer is not isolated (the call leaves), and a group in a
/// sublayer still leaves in one call.
#[test]
fn exit_isolation_goes_up_one_layer_from_a_sublayer() {
    let mut s = session();
    let top = s.doc().unwrap().doc.layers[0].id;
    let mid = id_of(&s.execute("layer.newSublayer", &json!({"parent": top.0})).unwrap());
    let deep = id_of(&s.execute("layer.newSublayer", &json!({"parent": mid.0})).unwrap());
    s.execute("layer.setCurrent", &json!({"id": deep.0})).unwrap();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let isolation = |s: &Session| s.doc().unwrap().isolation;
    let exit = |s: &mut Session, p: Value| s.execute("object.exitIsolation", &p).unwrap();

    s.execute("object.isolate", &json!({"id": deep.0})).unwrap();
    let before = history(&s);
    exit(&mut s, json!({}));
    assert_eq!((isolation(&s), selected(&s)), (Some(mid), vec![deep]), "up from the deepest sublayer");
    exit(&mut s, json!({}));
    assert_eq!((isolation(&s), selected(&s)), (Some(top), vec![mid]), "up from the middle sublayer");
    exit(&mut s, json!({}));
    assert_eq!((isolation(&s), selected(&s)), (None, vec![top]), "out from the top-level layer");
    assert_eq!(history(&s), before, "no undo step");

    s.execute("object.isolate", &json!({"id": deep.0})).unwrap();
    exit(&mut s, json!({"all": true}));
    assert_eq!((isolation(&s), selected(&s)), (None, vec![deep]), "all: true");
    s.execute("object.isolate", &json!({"id": deep.0})).unwrap();
    exit(&mut s, json!({"all": false}));
    assert_eq!(isolation(&s), Some(mid), "all: false");
    for bad in [json!({"all": 1}), json!({"all": "yes"}), json!({"all": null})] {
        let e = s.execute("object.exitIsolation", &bad).unwrap_err().to_string();
        assert!(e.contains("`all` must be true or false"), "{bad}: {e}");
        assert_eq!(isolation(&s), Some(mid), "{bad}: still isolated");
    }

    // A parent layer hidden while its sublayer is isolated isn't isolated: the call leaves.
    s.execute("object.isolate", &json!({"id": deep.0})).unwrap();
    s.execute("layer.setProps", &json!({"id": mid.0, "visible": false})).unwrap();
    exit(&mut s, json!({}));
    assert_eq!(isolation(&s), None, "hidden parent layer");
    s.execute("layer.setProps", &json!({"id": mid.0, "visible": true})).unwrap();

    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    exit(&mut s, json!({}));
    assert_eq!((isolation(&s), selected(&s)), (None, vec![g]), "a group in a sublayer");
}

/// Undo and Redo bring back a selection without the guides, ruler guides or guide paths, that
/// Lock Guides has locked since, so a move after them leaves the guides where they are.
#[test]
fn undo_and_redo_leave_locked_guides_deselected() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let select_both = |s: &mut Session| {
        sel(s, &[g]);
        s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    };
    select_both(&mut s);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!((bounds(&s, g).x0, guides(&s)), (10.0, vec![(true, 110.0)]));
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![], vec![]), "after Undo");
    let _ = s.execute("object.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!((bounds(&s, g).x0, guides(&s)), (0.0, vec![(true, 100.0)]));
    // Undone with both selected, redone once they are locked.
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    select_both(&mut s);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![], vec![]), "after Redo");
    let _ = s.execute("object.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!((bounds(&s, g).x0, guides(&s)), (10.0, vec![(true, 110.0)]));
}

/// Lock Guides deselects the guides of every open document, not only the active one's.
#[test]
fn lock_guides_deselects_the_guides_of_every_open_document() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    sel(&mut s, &[g]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![], vec![]));
}

/// Canceling a drag or a dialog's preview brings back the selection from before it, without the
/// guide paths that Lock Guides locked during it.
#[test]
fn a_canceled_interaction_leaves_locked_guides_deselected() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    sel(&mut s, &[g]);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(bounds(&s, g).x0, 0.0);
    assert!(selected(&s).is_empty());
}

/// A drag preview that fails puts back the selection from before the drag, without the guide
/// paths that Lock Guides locked during it, so a move after the drag moves nothing.
#[test]
fn a_failed_preview_leaves_locked_guides_deselected() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    sel(&mut s, &[g]);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert!(s.preview("object.move", &json!({"dx": "far", "dy": 0})).is_err());
    assert!(selected(&s).is_empty());
    s.commit_interaction().unwrap();
    let _ = s.execute("object.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(bounds(&s, g).x0, 0.0);
}

fn guides(s: &Session) -> Vec<(bool, f64)> {
    s.doc().unwrap().doc.ruler_guides().iter().map(|g| (g.vertical, g.pos)).collect()
}

fn selected_guides(s: &Session) -> Vec<usize> {
    super::selected_guides(s)
}

/// #414: ruler guides are selected, moved, copied, nudged and deleted like art, over commands.
#[test]
fn ruler_guides_select_move_and_delete() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for (vertical, pos) in [(true, 100.0), (false, 50.0), (true, 300.0)] {
        s.execute("guide.add", &json!({"vertical": vertical, "pos": pos})).unwrap();
    }
    sel(&mut s, &[a]);
    // Selecting guides deselects the art; toggle adds and removes.
    assert_eq!(s.execute("guide.select", &json!({"indexes": [0]})).unwrap()["selected"], json!([0]));
    assert!(selected(&s).is_empty());
    assert_eq!(s.execute("guide.select", &json!({"indexes": [1], "toggle": true})).unwrap()["selected"], json!([0, 1]));
    let layer = s.doc().unwrap().current_layer().unwrap().0;
    let id = s.doc().unwrap().doc.ruler_guides()[1].id.unwrap().0;
    assert_eq!(
        s.execute("guide.list", &json!({})).unwrap()[1],
        json!({"index": 1, "id": id, "vertical": false, "pos": 50.0, "selected": true, "layer": layer,
               "hidden": false, "locked": false, "shown": true, "editable": true})
    );
    assert!(s.execute("guide.select", &json!({"indexes": [7]})).is_err());
    // A move takes each selected guide along its own axis, in one undo step.
    let n = undo_len(&s);
    s.execute("guide.move", &json!({"dx": 10, "dy": -5})).unwrap();
    assert_eq!(guides(&s), [(true, 110.0), (false, 45.0), (true, 300.0)]);
    assert_eq!(undo_len(&s), n + 1);
    // Alt: copies, which are then the selection.
    s.execute("guide.move", &json!({"dx": 20, "copy": true})).unwrap();
    assert_eq!(guides(&s).len(), 5);
    assert_eq!(&guides(&s)[3..], [(true, 130.0), (false, 45.0)]);
    assert_eq!(selected_guides(&s), [3, 4]);
    // The arrow keys nudge them.
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "big": true})).unwrap();
    assert_eq!(guides(&s)[3], (true, 140.0));
    // Delete (edit.clear) deletes the selected guides; the others keep their places.
    s.execute("guide.select", &json!({"indexes": [1, 3]})).unwrap();
    assert_eq!(s.execute("guide.list", &json!({})).unwrap().as_array().unwrap().len(), 5);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(guides(&s), [(true, 110.0), (true, 300.0), (false, 45.0)]);
    assert!(selected_guides(&s).is_empty());
    assert!(s.doc().unwrap().doc.node(a).is_some(), "the art stays");
    // Removing one keeps the rest of the selection pointing at the same guides.
    s.execute("guide.select", &json!({"indexes": [1, 2]})).unwrap();
    assert_eq!(s.execute("guide.remove", &json!({"index": 0})).unwrap()["count"], 1);
    assert_eq!((guides(&s), selected_guides(&s)), (vec![(true, 300.0), (false, 45.0)], vec![0, 1]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((guides(&s).len(), selected_guides(&s)), (3, vec![1, 2]));
    // Out of range positions are refused.
    assert!(s.execute("guide.move", &json!({"index": 0, "pos": 1e300})).is_err());
    assert!(s.execute("guide.add", &json!({"vertical": true, "pos": -1e300})).is_err());
    // Locking deselects them, and they can't be picked again until unlocked.
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert!(selected_guides(&s).is_empty());
    assert!(matches!(s.execute("guide.select", &json!({"indexes": [0]})), Err(EngineError::Disabled(..))));
    assert!(matches!(s.execute("edit.clear", &json!({})), Err(EngineError::Disabled(..))));
}

/// Shift selects ruler guides and art together, in either order; Delete takes both in one step.
#[test]
fn guides_and_art_are_shift_selected_together() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    let b = rect(&mut s, 70.0, 50.0, 60.0, 30.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    // Art first, then a Shift-click on a guide: the art stays selected.
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![a], vec![0]));
    // A guide first, then Shift-added art: the guide stays selected.
    s.execute("guide.select", &json!({"indexes": [1]})).unwrap();
    s.execute("select.add", &json!({"ids": [b.0]})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![b], vec![1]));
    // A new selection drops them.
    sel(&mut s, &[a]);
    assert!(selected_guides(&s).is_empty());
    // Delete takes the art and the guides, in one step; undo brings both back.
    s.execute("guide.select", &json!({"indexes": [1], "toggle": true})).unwrap();
    let n = undo_len(&s);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!((guides(&s), undo_len(&s)), (vec![(true, 200.0)], n + 1));
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_some());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 2);
    // Ids given: only those go, the guides stay.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("select.add", &json!({"ids": [b.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(guides(&s).len(), 2);
}

#[test]
fn invalid_clear_guides_parameters_delete_nothing() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    let n = undo_len(&s);
    for params in [json!({"ids": [a.0], "guides": "true"}), json!({"guides": 1})] {
        assert!(s.execute("edit.clear", &params).is_err(), "accepted {params}");
        assert!(s.doc().unwrap().doc.node(a).is_some(), "deleted the art for {params}");
        assert_eq!((guides(&s).len(), undo_len(&s)), (1, n), "changed the document for {params}");
    }
    // Direct-selected anchors take the same check.
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    assert!(s.execute("edit.clear", &json!({"guides": "false"})).is_err());
    assert!(!s.doc().unwrap().selection.anchors.is_empty());
    assert_eq!(undo_len(&s), n);
    // A null `guides` is refused; with ids and `guides` left out, the guides stay.
    assert!(s.execute("edit.clear", &json!({"ids": [a.0], "guides": null})).is_err());
    assert!(s.doc().unwrap().doc.node(a).is_some());
    s.execute("edit.clear", &json!({"ids": [a.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).is_none());
    assert_eq!(guides(&s).len(), 1);
}

/// Run `cmd` with `params`, expect an error naming `msg`, and check that the documents, the undo
/// history, the guides, the saved selections and the selection are as they were.
fn refuses_wrong_type(s: &mut Session, cmd: &str, params: Value, msg: &str) {
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (s.documents().len(), undo_len(s), guides(s), st.doc.saved_selections.clone(), st.selection.clone())
    };
    let before = state(s);
    match s.execute(cmd, &params) {
        Ok(v) => panic!("{cmd} accepted {params}: {v}"),
        Err(e) => assert!(e.to_string().contains(msg), "{cmd} {params}: {e}"),
    }
    assert!(state(s) == before, "{cmd} changed something for {params}");
}

#[test]
fn edit_guide_and_slice_commands_refuse_params_of_the_wrong_type() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    let slice = s.execute("object.slice.fromSelection", &json!({"ids": [a.0]})).unwrap()["id"].as_u64().unwrap();
    sel(&mut s, &[a]);
    s.execute("select.save", &json!({"name": "A"})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    for (cmd, params, msg) in [
        ("edit.duplicate", json!({"dx": "5"}), "`dx` must be a number, not \"5\""),
        ("edit.duplicate", json!({"dy": true}), "`dy` must be a number, not true"),
        ("edit.paste", json!({"dx": "5"}), "`dx` must be a number, not \"5\""),
        ("edit.paste", json!({"dy": [1]}), "`dy` must be a number, not [1]"),
        ("document.node", json!({"id": a.0, "summary": "yes"}), "`summary` must be true or false"),
        ("file.close", json!({"index": "0"}), "`index` must be a non-negative integer"),
        ("file.close", json!({"index": null}), "`index` must be a non-negative integer"),
        ("guide.add", json!({"pos": 50, "vertical": "true"}), "`vertical` must be true or false"),
        ("guide.select", json!({"indexes": [0], "toggle": 1}), "`toggle` must be true or false"),
        ("select.save", json!({"name": 5}), "`name` must be a string"),
        ("select.editSaved", json!({"name": "A", "delete": "yes"}), "`delete` must be true or false"),
        ("select.editSaved", json!({"name": "A", "newName": 5}), "`newName` must be a string"),
    ] {
        refuses_wrong_type(&mut s, cmd, params, msg);
    }
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    refuses_wrong_type(&mut s, "guide.move", json!({"dx": "10"}), "`dx` must be a number, not \"10\"");
    refuses_wrong_type(&mut s, "guide.move", json!({"dy": 5, "copy": "yes"}), "`copy` must be true or false");
    s.execute("object.slice.select", &json!({"slices": [slice]})).unwrap();
    refuses_wrong_type(&mut s, "object.slice.duplicate", json!({"dx": "10"}), "`dx` must be a number, not \"10\"");
    refuses_wrong_type(&mut s, "object.slice.select", json!({"slices": [slice], "toggle": "no"}), "`toggle` must be true or false");
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    refuses_wrong_type(&mut s, "edit.undoGroup.end", json!({"cancel": "yes"}), "`cancel` must be true or false");
    refuses_wrong_type(&mut s, "edit.undoGroup.end", json!({"cancel": null}), "`cancel` must be true or false");
    // A key left out takes its default.
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("guide.move", &json!({"dx": 10})).unwrap();
    assert_eq!(guides(&s), vec![(true, 210.0)]);
}

/// When ruler guides and art are selected together, moving the art moves the guides as well;
/// copy leaves both in place and moves the copies; single undo reverts both.
#[test]
fn guides_and_art_move_together_when_selected() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();

    // Select art and both guides.
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0, 1], "toggle": true})).unwrap();
    assert_eq!((selected(&s), selected_guides(&s)), (vec![a], vec![0, 1]));

    // 1. Moving via object.transform moves both art and guides in one step.
    let n = undo_len(&s);
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 25, 35]})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (35.0, 45.0));
    assert_eq!(guides(&s), vec![(true, 225.0), (false, 335.0)]);
    assert_eq!(undo_len(&s), n + 1);

    // Undo restores both in one step.
    s.execute("edit.undo", &json!({})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (10.0, 10.0));
    assert_eq!(guides(&s), vec![(true, 200.0), (false, 300.0)]);

    // Redo reapplies both.
    s.execute("edit.redo", &json!({})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (35.0, 45.0));
    assert_eq!(guides(&s), vec![(true, 225.0), (false, 335.0)]);

    // Undo back to start.
    s.execute("edit.undo", &json!({})).unwrap();

    // 2. object.move also moves both.
    s.execute("object.move", &json!({"dx": 15, "dy": 20})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (25.0, 30.0));
    assert_eq!(guides(&s), vec![(true, 215.0), (false, 320.0)]);
    s.execute("edit.undo", &json!({})).unwrap();

    // 3. Arrow-key nudge moves both.
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    let k = s.prefs.keyboard_increment;
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!(b.x0, 10.0 + k);
    assert_eq!(guides(&s)[0], (true, 200.0 + k));
    assert_eq!(guides(&s)[1], (false, 300.0));
    s.execute("edit.undo", &json!({})).unwrap();

    // 4. Copy (e.g. Alt-drag) duplicates both art and guides, leaving originals in place.
    let res = s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 50, 60], "copy": true})).unwrap();
    let copied_id = NodeId(res["ids"][0].as_u64().unwrap());
    assert_ne!(copied_id, a);
    let b_orig = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let b_copy = s.doc().unwrap().doc.bounds_of(&[copied_id], false).unwrap();
    assert_eq!((b_orig.x0, b_orig.y0), (10.0, 10.0));
    assert_eq!((b_copy.x0, b_copy.y0), (60.0, 70.0));
    assert_eq!(guides(&s), vec![(true, 200.0), (false, 300.0), (true, 250.0), (false, 360.0)]);
    assert_eq!((selected(&s), selected_guides(&s)), (vec![copied_id], vec![2, 3]));

    // Undo takes back both copies in one step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s), vec![(true, 200.0), (false, 300.0)]);
    assert!(s.doc().unwrap().doc.node(copied_id).is_none());
    assert!(s.doc().unwrap().doc.node(a).is_some());

    guides_and_art_later_cases(&mut s, a);
}

/// Cases 5 to 8 of [`guides_and_art_move_together_when_selected`]: explicit ids, preview copies and moving a guide.
fn guides_and_art_later_cases(s: &mut Session, a: NodeId) {
    // 5. Explicit ids: only the specified art moves, guides stay put.
    sel(s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0, 1], "toggle": true})).unwrap();
    s.execute("object.transform", &json!({"ids": [a.0], "matrix": [1, 0, 0, 1, 40, 50]})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (50.0, 60.0));
    assert_eq!(guides(s), vec![(true, 200.0), (false, 300.0)]);
    s.execute("edit.undo", &json!({})).unwrap();

    // 6. Interactive preview copies: dragging with Alt previews the copies and commit keeps them.
    s.begin_interaction("Move").unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 10, 20], "copy": true})).unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 40], "copy": true})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(guides(s).len(), 4);
    assert_eq!(guides(s)[2], (true, 230.0));
    assert_eq!(guides(s)[3], (false, 340.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(s), vec![(true, 200.0), (false, 300.0)]);

    // 7. Dragging a guide (guide.move) when art is also selected moves both art and guides.
    sel(s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0, 1], "toggle": true})).unwrap();
    s.execute("guide.move", &json!({"dx": 10, "dy": 20})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (20.0, 30.0));
    assert_eq!(guides(s), vec![(true, 210.0), (false, 320.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert_eq!((b.x0, b.y0), (10.0, 10.0));
    assert_eq!(guides(s), vec![(true, 200.0), (false, 300.0)]);

    // 8. Copy-dragging a guide (guide.move { copy: true }) when art is also selected duplicates both.
    s.execute("guide.move", &json!({"dx": 10, "dy": 20, "copy": true})).unwrap();
    assert_eq!(guides(s).len(), 4);
    assert_eq!(guides(s)[2], (true, 210.0));
    assert_eq!(guides(s)[3], (false, 320.0));
    // The layer's art (its ruler guides are listed after it).
    let art = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().iter().filter(|c| !c.is_ruler_guide()).count();
    assert_eq!(art(s), 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(s).len(), 2);
    assert_eq!(art(s), 1);
}

/// #451: an artboard guide (`guide.add {artboard}`) runs across its artboard only, and is moved,
/// copied and deleted with it; canvas guides stay put.
#[test]
fn artboard_guides_go_with_their_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 400, "height": 300})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 1000, "artboard": 1})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
    let list = |s: &mut Session| s.execute("guide.list", &json!({})).unwrap();
    let layer = s.doc().unwrap().current_layer().unwrap().0;
    let ids: Vec<u64> = s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.id.unwrap().0).collect();
    assert_eq!(
        list(&mut s),
        json!([
            {"index": 0, "id": ids[0], "vertical": true, "pos": 1000.0, "selected": false, "artboard": 1, "layer": layer,
             "hidden": false, "locked": false, "shown": true, "editable": true},
            {"index": 1, "id": ids[1], "vertical": false, "pos": 100.0, "selected": false, "layer": layer,
             "hidden": false, "locked": false, "shown": true, "editable": true},
        ])
    );
    let spans = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        d.ruler_guides().iter().map(|g| d.guide_span(g)).collect::<Vec<_>>()
    };
    assert_eq!(spans(&s), [Some((0.0, 300.0)), None]);
    for bad in [json!(5), json!("x"), json!(-1)] {
        assert!(s.execute("guide.add", &json!({"vertical": true, "pos": 10, "artboard": bad})).is_err(), "{bad}");
    }
    // Moved, the artboard takes its guides along; in Artboard Options too, unless resized.
    s.execute("artboard.move", &json!({"index": 1, "dx": 50, "dy": 20})).unwrap();
    assert_eq!(guides(&s), [(true, 1050.0), (false, 100.0)]);
    s.execute("artboard.setProps", &json!({"index": 1, "x": 960.5})).unwrap();
    assert_eq!(guides(&s)[0], (true, 1060.5));
    s.execute("artboard.setProps", &json!({"index": 1, "x": 900, "width": 500})).unwrap();
    assert_eq!((guides(&s)[0], spans(&s)[0]), ((true, 1060.5), Some((20.0, 320.0))));
    // Renumbered, it keeps them.
    s.execute("artboard.reorder", &json!({"index": 1, "to": 0})).unwrap();
    assert_eq!(list(&mut s)[0]["artboard"], 0);
    // Duplicated (or Alt-dragged), the copy gets copies of them.
    let dup = s.execute("artboard.duplicate", &json!({"index": 0})).unwrap()["index"].as_u64().unwrap();
    let dx = s.doc().unwrap().doc.artboards[dup as usize].rect.x0 - 900.0;
    assert_eq!(guides(&s), [(true, 1060.5), (false, 100.0), (true, 1060.5 + dx)]);
    assert_eq!(list(&mut s)[2]["artboard"], dup);
    s.execute("artboard.move", &json!({"index": 0, "dx": 0, "dy": 400, "copy": true})).unwrap();
    assert_eq!((guides(&s).len(), list(&mut s)[3]["artboard"].clone()), (4, json!(3)));
    // Rearranged, they follow their artboards.
    s.execute("artboard.rearrange", &json!({"columns": 4})).unwrap();
    let d = &s.doc().unwrap().doc;
    for (g, ab) in d.ruler_guides().iter().filter_map(|g| Some((g, d.artboards.iter().find(|a| Some(a.id) == g.artboard)?))) {
        assert_eq!(g.pos - ab.rect.x0, 160.5, "{g:?} on {ab:?}");
    }
    // Deleted, the artboard takes its guides; the selected ones left stay selected.
    s.execute("guide.select", &json!({"indexes": [1, 2]})).unwrap();
    let n = undo_len(&s);
    s.execute("artboard.delete", &json!({"index": 0})).unwrap();
    assert_eq!((guides(&s).len(), selected_guides(&s)), (3, vec![0, 1]));
    assert_eq!(
        list(&mut s)[0],
        json!({"index": 0, "id": ids[1], "vertical": false, "pos": 100.0, "selected": true, "layer": layer,
               "hidden": false, "locked": false, "shown": true, "editable": true})
    );
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((guides(&s).len(), selected_guides(&s)), (4, vec![1, 2]));
    // Cut, too.
    s.execute("artboard.cut", &json!({"index": 0})).unwrap();
    assert_eq!((guides(&s).len(), selected_guides(&s)), (3, vec![0, 1]));
}

/// `guide.add` refuses an `artboard` that is not a whole number, naming the parameter, and adds no
/// guide, null included; a whole number past the last artboard is `no such artboard`. Left out, it
/// makes a canvas guide, and a whole number an artboard guide.
#[test]
fn guide_add_refuses_an_artboard_that_is_not_a_whole_number() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 400, "height": 300})).unwrap();
    let add = |s: &mut Session, artboard: Value| s.execute("guide.add", &json!({"vertical": true, "pos": 10, "artboard": artboard}));
    for bad in [json!("1"), json!(-1), json!(1.5), json!(true), json!([1]), json!({}), json!(null)] {
        let err = add(&mut s, bad.clone()).unwrap_err().to_string();
        assert_eq!(err, "invalid parameters for `guide.add`: `artboard` must be a whole number", "{bad}");
    }
    assert_eq!(add(&mut s, json!(9)).unwrap_err().to_string(), "no such artboard");
    assert!(s.doc().unwrap().doc.ruler_guides().is_empty());
    s.execute("guide.add", &json!({"vertical": true, "pos": 10})).unwrap();
    add(&mut s, json!(1)).unwrap();
    let d = &s.doc().unwrap().doc;
    let boards: Vec<_> = d.ruler_guides().iter().map(|g| g.artboard).collect();
    assert_eq!(boards, [None, Some(d.artboards[1].id)]);
}

/// #451: a guide dragged out of a ruler snaps (to the art's corners, side midpoints and anchors,
/// the artboards' edges and centres) and is made in one undo step where it is released over the
/// canvas; with the Artboard tool it is an artboard guide of the active artboard.
#[test]
fn guides_dragged_out_of_a_ruler_snap_and_take_the_artboard_tool_s_artboard() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let v = ViewInfo::default();
    let ev = |kind, x, y| PointerEvent::new(kind, x, y);
    let n = undo_len(&s);
    s.ruler_guide(true, &ev(PointerKind::Drag, -10.0, 30.0), false, v).unwrap();
    assert!(guides(&s).is_empty(), "still over the ruler");
    s.ruler_guide(true, &ev(PointerKind::Drag, 153.0, 30.0), true, v).unwrap();
    assert_eq!(guides(&s), [(true, 150.0)], "onto the line through the top and bottom midpoints");
    assert!(s.overlays(v).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "center")));
    s.ruler_guide(true, &ev(PointerKind::Drag, 797.0, 30.0), true, v).unwrap();
    assert_eq!(guides(&s), [(true, 800.0)], "the artboard's edge");
    s.ruler_guide(true, &ev(PointerKind::Up, 797.0, 30.0), true, v).unwrap();
    assert_eq!(guides(&s), [(true, 800.0)]);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "New Guide");
    assert!(s.overlays(v).is_empty());
    // Released off the canvas: none.
    s.ruler_guide(false, &ev(PointerKind::Drag, 30.0, 250.0), true, v).unwrap();
    s.ruler_guide(false, &ev(PointerKind::Up, 30.0, -10.0), false, v).unwrap();
    assert_eq!((guides(&s).len(), undo_len(&s)), (1, n + 1));
    // The Artboard tool: an artboard guide of its active artboard.
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 400, "height": 300})).unwrap();
    s.select_tool("artboard", v).unwrap();
    s.set_tool_option("active", &json!(1));
    s.ruler_guide(false, &ev(PointerKind::Drag, 1000.0, 50.0), true, v).unwrap();
    s.ruler_guide(false, &ev(PointerKind::Up, 1000.0, 50.0), true, v).unwrap();
    let layer = s.doc().unwrap().current_layer().unwrap().0;
    let id = s.doc().unwrap().doc.ruler_guides()[1].id.unwrap().0;
    assert_eq!(
        s.execute("guide.list", &json!({})).unwrap()[1],
        json!({"index": 1, "id": id, "vertical": false, "pos": 50.0, "selected": false, "artboard": 1, "layer": layer,
               "hidden": false, "locked": false, "shown": true, "editable": true})
    );
}

/// With Preferences › Guides & Grid › Artboard Guides with Cmd/Ctrl + Ruler Drag on, Cmd/Ctrl held
/// when a guide is dragged out of a ruler makes a guide of the view's active artboard (one undo
/// step), shown and made only where it lies within that artboard; with the Artboard tool it makes
/// a canvas guide instead. The key counts on the drag's first event only. With the preference off,
/// Cmd/Ctrl changes nothing.
#[test]
fn cmd_ruler_drags_make_guides_of_the_active_artboard_when_the_preference_is_on() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 400, "height": 300})).unwrap();
    let v = ViewInfo { artboard: 1, ..ViewInfo::default() };
    let cmd = Mods { cmd: true, ..Mods::default() };
    let ev = |kind, x, y, mods| PointerEvent::new(kind, x, y).with_mods(mods);
    let owners = |s: &mut Session| -> Vec<Value> {
        let list = s.execute("guide.list", &json!({})).unwrap();
        list.as_array().unwrap().iter().map(|g| g.get("artboard").cloned().unwrap_or(Value::Null)).collect()
    };
    let drag = |s: &mut Session, view: ViewInfo, vertical: bool, at: f64, first: Mods| {
        let (x, y) = if vertical { (at, 30.0) } else { (1000.0, at) };
        s.ruler_guide(vertical, &ev(PointerKind::Drag, x, y, first), true, view).unwrap();
        // Letting go of the key during the drag keeps the kind of guide.
        s.ruler_guide(vertical, &ev(PointerKind::Up, x, y, Mods::default()), true, view).unwrap();
    };

    // Off by default: a Cmd/Ctrl drag makes a canvas guide.
    assert!(!s.prefs.cmd_ruler_drag_artboard_guides);
    drag(&mut s, v, true, 1010.0, cmd);
    assert_eq!(owners(&mut s), [Value::Null]);

    s.execute("prefs.set", &json!({"key": "cmdRulerDragArtboardGuides", "value": true})).unwrap();
    let n = undo_len(&s);
    drag(&mut s, v, true, 1020.0, cmd);
    drag(&mut s, v, false, 120.0, cmd);
    assert_eq!(guides(&s)[1..], [(true, 1020.0), (false, 120.0)]);
    assert_eq!(owners(&mut s)[1..], [json!(1), json!(1)]);
    assert_eq!(undo_len(&s), n + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(owners(&mut s)[1..], [json!(1), json!(1)], "redo keeps the artboard");

    // Outside the active artboard (left of it, and below it): no preview, no guide, no undo step.
    let n = undo_len(&s);
    s.ruler_guide(true, &ev(PointerKind::Drag, 500.0, 30.0, cmd), true, v).unwrap();
    assert_eq!(guides(&s).len(), 3, "no preview");
    s.ruler_guide(true, &ev(PointerKind::Up, 500.0, 30.0, cmd), true, v).unwrap();
    drag(&mut s, v, false, 450.0, cmd);
    assert_eq!((guides(&s).len(), undo_len(&s)), (3, n));
    // Dragged in and out again: the preview goes and nothing is made.
    s.ruler_guide(true, &ev(PointerKind::Drag, 1100.0, 30.0, cmd), true, v).unwrap();
    assert_eq!(guides(&s).len(), 4, "the preview within the artboard");
    s.ruler_guide(true, &ev(PointerKind::Drag, 700.0, 30.0, Mods::default()), true, v).unwrap();
    s.ruler_guide(true, &ev(PointerKind::Up, 700.0, 30.0, Mods::default()), true, v).unwrap();
    assert_eq!((guides(&s).len(), undo_len(&s)), (3, n));

    // An active artboard the document doesn't have: nothing is made.
    drag(&mut s, ViewInfo { artboard: 7, ..v }, true, 1030.0, cmd);
    assert_eq!((guides(&s).len(), undo_len(&s)), (3, n));

    // Without the key: a canvas guide, as before.
    drag(&mut s, v, true, 1040.0, Mods::default());
    assert_eq!(owners(&mut s)[3], Value::Null);

    // The Artboard tool: Cmd/Ctrl makes a canvas guide, and a plain drag an artboard guide.
    s.select_tool("artboard", v).unwrap();
    s.set_tool_option("active", &json!(1));
    drag(&mut s, v, true, 400.0, cmd);
    drag(&mut s, v, true, 1050.0, Mods::default());
    assert_eq!(guides(&s)[4..], [(true, 400.0), (true, 1050.0)]);
    assert_eq!(owners(&mut s)[4..], [Value::Null, json!(1)]);
}

/// The rulers' origin dragged out of their corner snaps as a drawn point does: onto a shape's
/// corner and edge, the artboard's centre, and with Snap to Point along a ruler guide; with
/// nothing on it stays at the pointer. The drag changes nothing, and its guides go when it ends.
#[test]
fn the_ruler_origin_dragged_from_the_corner_snaps_as_a_drawn_point() {
    use craft_geom::Point;
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
    let (n, doc) = (undo_len(&s), s.doc().unwrap().doc.clone());
    let v = ViewInfo::default();
    let at = |s: &mut Session, x, y| s.ruler_origin_drag(Some(Point::new(x, y)), v).unwrap();
    assert_eq!(at(&mut s, 101.5, 98.5), Point::new(100.0, 100.0), "the corner");
    assert!(!s.overlays(v).is_empty(), "the guide showing it");
    assert_eq!(at(&mut s, 130.0, 202.0), Point::new(130.0, 200.0), "the bottom edge");
    assert_eq!(at(&mut s, 398.0, 301.5), Point::new(400.0, 300.0), "the artboard's centre");
    assert_eq!(at(&mut s, 302.0, 50.0).x, 300.0, "along the ruler guide");
    assert_eq!(s.ruler_origin_drag(None, v), None, "off the canvas");
    assert!(s.overlays(v).is_empty());
    assert_eq!(at(&mut s, 101.5, 98.5), Point::new(100.0, 100.0));
    s.end_ruler_origin_drag();
    assert!(s.overlays(v).is_empty());
    assert_eq!((undo_len(&s), &*s.doc().unwrap().doc), (n, &*doc), "nothing changed");
    // Nothing on: it stays at the pointer.
    let off = ViewInfo { smart_guides: false, snap_to_point: false, ..v };
    assert_eq!(s.ruler_origin_drag(Some(Point::new(101.5, 98.5)), off), Some(Point::new(101.5, 98.5)));
    s.end_ruler_origin_drag();
    // Snap to Grid: onto a gridline crossing.
    let grid = ViewInfo { snap_to_grid: true, ..v };
    let p = s.ruler_origin_drag(Some(Point::new(101.5, 98.5)), grid).unwrap();
    s.end_ruler_origin_drag();
    assert_eq!(p, Point::new(p.x.round(), p.y.round()), "{p:?}");
    assert_ne!(p, Point::new(101.5, 98.5));
}

/// Guides saved before guides had layers are put on a layer when the document opens.
#[test]
fn guides_from_older_files_are_put_on_a_layer() {
    let mut s = Session::new();
    // A document read with its guides on no layer, as such a file holds them.
    let mut v = serde_json::to_value(vectorcraft_doc::Document::new(400.0, 300.0)).unwrap();
    v["guides"] = json!([{"vertical": true, "pos": 50.0}, {"vertical": false, "pos": 80.0}]);
    let d: vectorcraft_doc::Document = serde_json::from_value(v).unwrap();
    s.add_document(d, None);
    let st = s.doc().unwrap();
    let top = st.doc.default_layer();
    let guides = st.doc.ruler_guides();
    assert_eq!(guides.len(), 2);
    assert!(top.is_some() && guides.iter().all(|g| g.layer == top), "{guides:?}");
}

/// Ruler guides are layer objects: made on the current layer, hidden, locked and deleted with it,
/// and moved to another layer.
#[test]
fn ruler_guides_live_on_layers() {
    let mut s = session();
    let first = s.doc().unwrap().current_layer().unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[0].layer, Some(first), "on the current layer");
    let second = id_of(&s.execute("layer.new", &json!({"name": "Guides"})).unwrap());
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[1].layer, Some(second), "the new layer is current");
    assert!(s.execute("guide.add", &json!({"vertical": true, "pos": 1, "layer": 99999})).is_err());
    // Hidden or locked with its layer.
    s.execute("layer.setProps", &json!({"ids": [second.0], "visible": false})).unwrap();
    assert_eq!(s.execute("guide.list", &json!({})).unwrap()[1]["shown"], false);
    s.execute("layer.setProps", &json!({"ids": [second.0], "visible": true, "locked": true})).unwrap();
    let row = s.execute("guide.list", &json!({})).unwrap()[1].clone();
    assert_eq!((row["shown"].clone(), row["editable"].clone()), (json!(true), json!(false)));
    s.execute("layer.setProps", &json!({"ids": [second.0], "locked": false})).unwrap();
    // Moved to the first layer, then back.
    s.execute("guide.setLayer", &json!({"index": 1, "layer": first.0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[1].layer, Some(first));
    s.execute("guide.setLayer", &json!({"index": 1, "layer": second.0})).unwrap();
    assert!(s.execute("guide.setLayer", &json!({"index": 1, "layer": 99999})).is_err());
    // Several at once, as dragging their rows onto a layer's row does.
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("guide.setLayer", &json!({"indexes": [0, 1], "layer": first.0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert!(s.doc().unwrap().doc.ruler_guides().iter().all(|g| g.layer == Some(first)));
    s.execute("guide.setLayer", &json!({"indexes": [1], "layer": second.0})).unwrap();
    assert!(s.execute("guide.setLayer", &json!({"indexes": [], "layer": first.0})).is_err());
    assert!(s.execute("guide.setLayer", &json!({"indexes": [7], "layer": first.0})).is_err());
    // `indexes` that is not a list, or given with `index`, is an error; an index given twice counts once.
    assert!(s.execute("guide.setLayer", &json!({"indexes": 0, "layer": first.0})).is_err());
    assert!(s.execute("guide.setLayer", &json!({"index": 0, "indexes": [1], "layer": first.0})).is_err());
    assert!(s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.layer).eq([Some(first), Some(second)]));
    assert_eq!(s.execute("guide.setLayer", &json!({"indexes": [1, 1], "layer": first.0})).unwrap()["count"], 1);
    s.execute("guide.setLayer", &json!({"indexes": [1], "layer": second.0})).unwrap();
    // Deleting a layer deletes its guides; undo brings them back.
    s.execute("layer.delete", &json!({"ids": [second.0]})).unwrap();
    assert_eq!(guides(&s), [(true, 200.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 2);
}

/// Guides on a hidden or locked layer leave the selection and can't be moved, deleted or moved to
/// another layer; new guides skip a locked current layer as new art does; no guide goes onto a
/// locked layer.
#[test]
fn guides_on_hidden_or_locked_layers_are_left_alone() {
    let mut s = session();
    let first = s.doc().unwrap().current_layer().unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    let second = id_of(&s.execute("layer.new", &json!({})).unwrap());
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0, 1]})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [first.0], "locked": true})).unwrap();
    assert_eq!(selected_guides(&s), [1], "the locked layer's guide is deselected");
    assert_eq!(s.execute("guide.select", &json!({"indexes": [0]})).unwrap()["selected"], json!([]), "and can't be selected");
    assert!(s.execute("guide.move", &json!({"index": 0, "pos": 50})).is_err());
    assert!(s.execute("guide.remove", &json!({"index": 0})).is_err());
    assert!(s.execute("guide.setLayer", &json!({"index": 0, "layer": second.0})).is_err());
    assert!(s.execute("guide.setLayer", &json!({"index": 1, "layer": first.0})).is_err(), "not onto a locked layer");
    s.execute("layer.setProps", &json!({"ids": [second.0], "visible": false})).unwrap();
    assert!(selected_guides(&s).is_empty(), "the hidden layer's guide is deselected");
    // Both layers hidden or locked: a new guide is refused, as new art is.
    assert!(s.execute("guide.add", &json!({"vertical": true, "pos": 10})).is_err());
    s.execute("layer.setProps", &json!({"ids": [second.0], "visible": true, "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [first.0], "locked": false})).unwrap();
    // The current layer locked: the new guide goes on the top shown, unlocked layer.
    s.execute("guide.add", &json!({"vertical": true, "pos": 20})).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[2].layer, Some(first));
    assert_eq!(guides(&s).len(), 3);
}

/// A guide hidden or locked on its own can't be moved, deleted or moved to another layer, and the
/// error names the guide, not its layer; a guide on a hidden or locked layer names the layer.
#[test]
fn a_guide_hidden_or_locked_on_its_own_is_named_in_the_error() {
    let mut s = session();
    let first = s.doc().unwrap().current_layer().unwrap();
    for pos in [100.0, 200.0] {
        s.execute("guide.add", &json!({"vertical": true, "pos": pos})).unwrap();
    }
    let second = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let ids: Vec<u64> = s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.id.unwrap().0).collect();
    s.execute("layer.setProps", &json!({"ids": [ids[0]], "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [ids[1]], "visible": false})).unwrap();
    let own = "the guide is hidden or locked";
    for i in [0, 1] {
        assert_eq!(s.execute("guide.move", &json!({"index": i, "pos": 50})).unwrap_err().to_string(), own, "{i}");
        assert_eq!(s.execute("guide.remove", &json!({"index": i})).unwrap_err().to_string(), own, "{i}");
        assert_eq!(s.execute("guide.remove", &json!({"indexes": [i]})).unwrap_err().to_string(), own, "{i}");
        let p = json!({"index": i, "layer": second.0});
        assert_eq!(s.execute("guide.setLayer", &p).unwrap_err().to_string(), own, "{i}");
    }
    // Shown and unlocked, but on a locked layer: the error names the layer.
    s.execute("layer.setProps", &json!({"ids": [ids[0]], "locked": false})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [first.0], "locked": true})).unwrap();
    let e = s.execute("guide.move", &json!({"index": 0, "pos": 50})).unwrap_err().to_string();
    assert_eq!(e, "the guide is on a hidden or locked layer");
}

/// Object › Lock › Selection and Hide › Selection lock and hide a selected ruler guide on its own,
/// with the selected art, in one undo step; Unlock All and Show All unlock and show it again and
/// select it as a guide. While Lock Guides is on nothing selects it, and in isolation mode Lock
/// leaves it alone.
#[test]
fn lock_hide_unlock_and_show_all_reach_ruler_guides() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for pos in [100.0, 200.0] {
        s.execute("guide.add", &json!({"vertical": true, "pos": pos})).unwrap();
    }
    let flags = |s: &Session| s.doc().unwrap().doc.ruler_guides().iter().map(|g| (g.hidden, g.locked)).collect::<Vec<_>>();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let clear = (false, false);
    // A guide selected on its own: Lock locks it alone and deselects it.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let n = undo(&s);
    s.execute("object.lock", &json!({})).unwrap();
    assert_eq!((flags(&s), undo(&s)), (vec![(false, true), clear], n + 1));
    assert!(selected_guides(&s).is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((flags(&s), selected_guides(&s)), (vec![clear, clear], vec![0]));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(flags(&s)[0], (false, true));
    // A guide and art selected together: Hide hides both, in one step.
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [1], "toggle": true})).unwrap();
    let n = undo(&s);
    s.execute("object.hide", &json!({})).unwrap();
    assert_eq!((flags(&s), undo(&s)), (vec![(false, true), (true, false)], n + 1));
    assert!(!s.doc().unwrap().doc.node(a).unwrap().visible);
    // Unlock All and Show All reach the guides and select them as guides.
    assert_eq!(s.execute("object.unlockAll", &json!({})).unwrap()["count"], 1);
    assert_eq!((flags(&s)[0], selected_guides(&s), selected(&s)), (clear, vec![0], vec![]));
    assert_eq!(s.execute("object.showAll", &json!({})).unwrap()["count"], 2);
    assert_eq!((flags(&s), selected_guides(&s), selected(&s)), (vec![clear, clear], vec![1], vec![a]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(flags(&s)[1], (true, false), "Show All is one undo step");
    s.execute("edit.redo", &json!({})).unwrap();
    // With Lock Guides on, Unlock All unlocks a guide but leaves it unselected.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("object.unlockAll", &json!({})).unwrap();
    assert_eq!((flags(&s)[0], selected_guides(&s)), (clear, vec![]));
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    // In isolation mode Lock takes only the objects inside the isolated group.
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    sel(&mut s, &[a]);
    let _ = s.execute("guide.select", &json!({"indexes": [0], "toggle": true}));
    s.execute("object.lock", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).unwrap().locked);
    assert_eq!(flags(&s)[0], clear);
}

/// `guide.remove` with `indexes` deletes those guides in one undo step, an index given twice
/// once; a locked guide among them, or an unknown index, deletes nothing.
#[test]
fn guide_remove_takes_several_indexes() {
    let mut s = session();
    for pos in [100.0, 200.0, 300.0] {
        s.execute("guide.add", &json!({"vertical": true, "pos": pos})).unwrap();
    }
    let id = s.doc().unwrap().doc.ruler_guides()[2].id.unwrap();
    s.execute("layer.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
    assert!(s.execute("guide.remove", &json!({"indexes": [0, 2]})).is_err());
    assert!(s.execute("guide.remove", &json!({"indexes": [0, 7]})).is_err());
    assert!(s.execute("guide.remove", &json!({"indexes": 0})).is_err());
    assert!(s.execute("guide.remove", &json!({"index": 0, "indexes": [1]})).is_err());
    // A list longer than 10,000 entries is refused by every guide command that takes one.
    let long = json!(vec![0; 10_001]);
    assert!(s.execute("guide.remove", &json!({"indexes": long})).is_err());
    assert!(s.execute("guide.select", &json!({"indexes": long})).is_err());
    let layer = s.doc().unwrap().doc.layers[0].id;
    assert!(s.execute("guide.setLayer", &json!({"indexes": long, "layer": layer.0})).is_err());
    assert_eq!(s.execute("guide.select", &json!({"indexes": vec![0; 10_000]})).unwrap()["selected"], json!([0]));
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 3);
    let n = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("guide.remove", &json!({"indexes": [1, 0, 1]})).unwrap()["count"], 2);
    assert_eq!((guides(&s), s.doc().unwrap().history.undo.len()), (vec![(true, 300.0)], n + 1));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 3);
}

/// Guides follow their layers through Duplicate, Merge Selected and Flatten Artwork, in one undo
/// step each.
#[test]
fn guides_go_with_their_layers_when_duplicated_merged_and_flattened() {
    let mut s = session();
    let first = s.doc().unwrap().current_layer().unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
    let second = id_of(&s.execute("layer.new", &json!({})).unwrap());
    s.execute("guide.add", &json!({"vertical": false, "pos": 300})).unwrap();
    let on = |s: &Session, l: NodeId| s.doc().unwrap().doc.guides_on(l).iter().map(|g| (g.vertical, g.pos)).collect::<Vec<_>>();
    // Duplicate Layer copies its guides onto the copy.
    let copy = s.execute("layer.duplicate", &json!({"ids": [second.0]})).unwrap()["ids"][0].as_u64().map(NodeId).unwrap();
    assert_eq!((on(&s, second), on(&s, copy)), (vec![(false, 300.0)], vec![(false, 300.0)]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 2);
    // Merged into the first layer, the second layer's guide goes with its art.
    s.execute("layer.merge", &json!({"ids": [second.0, first.0]})).unwrap();
    assert_eq!(on(&s, first), [(true, 200.0), (false, 300.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((on(&s, first), on(&s, second)), (vec![(true, 200.0)], vec![(false, 300.0)]));
    // Flattened into the first layer, a hidden layer is discarded with its guides.
    s.execute("layer.setProps", &json!({"ids": [second.0], "visible": false})).unwrap();
    s.execute("layer.flatten", &json!({"id": first.0})).unwrap();
    assert_eq!(guides(&s), [(true, 200.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(guides(&s).len(), 2);
}

/// #451: art moved with the Selection tool lands flush on the artboard's edges and centre (Smart
/// Guides).
#[test]
fn moved_art_snaps_to_the_artboard_edges_and_centre() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let mut drag = |from: (f64, f64), to: (f64, f64)| {
        for (kind, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
        let b = bounds(&s, a);
        (b.x0, b.y0)
    };
    assert_eq!(drag((150.0, 150.0), (53.0, 147.0)), (0.0, 97.0), "3 pt off the left edge: flush with it");
    assert_eq!(drag((50.0, 147.0), (402.0, 298.0)), (350.0, 250.0), "its centre on the artboard's");
}

/// #414: the Selection tool picks a ruler guide over the art and drags it in one undo step; with
/// guides hidden or locked the press goes to the art.
#[test]
fn selection_tool_drags_a_ruler_guide() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 150})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("selection", v).unwrap();
    let drag = |s: &mut Session, v: ViewInfo, from: (f64, f64), to: (f64, f64)| {
        s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
    };
    let n = undo_len(&s);
    drag(&mut s, v, (151.0, 120.0), (171.0, 140.0));
    assert_eq!(guides(&s), [(true, 170.0)]);
    assert_eq!(selected_guides(&s), [0]);
    assert!(selected(&s).is_empty());
    assert_eq!(bounds(&s, a).x0, 100.0, "the art stays");
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Move Guide");
    // Hidden guides: the press takes the art.
    let hidden = ViewInfo { guides: false, ..v };
    drag(&mut s, hidden, (170.0, 120.0), (180.0, 120.0));
    assert_eq!((guides(&s), bounds(&s, a).x0), (vec![(true, 170.0)], 110.0));
    // Locked guides too.
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    drag(&mut s, v, (170.0, 120.0), (180.0, 120.0));
    assert_eq!((guides(&s), bounds(&s, a).x0), (vec![(true, 170.0)], 120.0));
}

/// A guide drag ends where the button is released, as a copy when Alt is down then, in one undo step
/// named for the copy or the move it made.
#[test]
fn a_ruler_guide_goes_where_it_is_released_with_the_alt_of_the_release() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    for (held, released, after, label) in
        [(false, true, vec![(true, 150.0), (true, 180.0)], "Copy Guide"), (true, false, vec![(true, 180.0)], "Move Guide")]
    {
        let mut s = session();
        s.execute("guide.add", &json!({"vertical": true, "pos": 150})).unwrap();
        s.select_tool("selection", v).unwrap();
        let n = undo_len(&s);
        for (kind, x, alt) in [(PointerKind::Down, 150.0, held), (PointerKind::Drag, 170.0, held), (PointerKind::Up, 180.0, released)] {
            s.pointer(&PointerEvent::new(kind, x, 120.0).with_mods(Mods { alt, ..Default::default() }), v).unwrap();
        }
        assert_eq!(guides(&s), after);
        assert_eq!((undo_len(&s), s.doc().unwrap().history.undo.last().unwrap().label.as_str()), (n + 1, label));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(guides(&s), [(true, 150.0)]);
    }
}

// ---------- File ----------

#[test]
fn close_all_documents() {
    let mut s = session();
    s.execute("file.new", &json!({})).unwrap();
    assert_eq!(s.execute("file.closeAll", &json!({})).unwrap()["closed"], 2);
    assert!(s.active().is_none());
    assert!(s.execute("file.closeAll", &json!({})).is_err());
}

/// Close, Close Others, Close to the Right and Activate refuse a document index of 2^32, and both documents stay open
/// with the second one active. A 32-bit build read the index as 0.
#[test]
fn close_and_activate_refuse_a_document_index_past_u32() {
    let mut s = session();
    s.execute("file.new", &json!({})).unwrap();
    for cmd in ["document.activate", "file.close", "file.closeOthers", "file.closeToTheRight"] {
        assert!(s.execute(cmd, &json!({"index": 1u64 << 32})).is_err(), "{cmd}");
        assert_eq!((s.documents().len(), s.active_index()), (2, Some(1)), "{cmd}");
    }
}

#[test]
fn document_color_mode_converts_colours() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    fill(&mut s, a, "#ff0000");
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    // Converted through the colour settings: a press red, mostly magenta and yellow.
    let Some(Color::Cmyk { c, m, y, k }) = node(&s, a).appearance.fill_paint().color() else { panic!("not CMYK") };
    assert!(m > 0.8 && y > 0.8 && c < 0.05 && k < 0.05, "{c} {m} {y} {k}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Rgb);
    assert!(s.execute("file.documentColorMode", &json!({"mode": "lab"})).is_err());
}

/// Four RGB greys (#000000, #333333, #808080, #e6e6e6, as in issue #421) and a red, a 40% tint of a
/// grey global swatch, a gradient to grey and a pattern of a grey tile → (session, the five
/// rectangles, the tinted one, the gradient one).
fn greys_document() -> (Session, Vec<NodeId>, NodeId, NodeId) {
    let mut s = session();
    let ids: Vec<NodeId> = ["#000000", "#333333", "#808080", "#e6e6e6", "#ff0000"]
        .iter()
        .map(|hex| {
            let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
            fill(&mut s, id, hex);
            id
        })
        .collect();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#808080", "global": true})).unwrap();
    let tint = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [tint.0], "swatch": "Ink", "tint": 40})).unwrap();
    let grad = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#333333"}]);
    s.execute("paint.setFill", &json!({"ids": [grad.0], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    fill(&mut s, tile, "#808080");
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Grey Tile", "edit": false})).unwrap();
    (s, ids, tint, grad)
}

/// The colour of pattern `name`'s first tile object.
fn pattern_fill(s: &Session, name: &str) -> Color {
    s.doc().unwrap().doc.pattern(name).unwrap().art[0].appearance.fill_paint().color().unwrap()
}

/// K of a colour that prints on the black plate only.
fn k_only(c: Color) -> f32 {
    match c {
        Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k } => k,
        other => panic!("not K only: {other:?}"),
    }
}

#[test]
fn document_color_mode_separates_rgb_greys_through_the_profile() {
    let (mut s, ids, _, _) = greys_document();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    // Through the profile: a mid gray in four inks and a rich black.
    let Color::Cmyk { c, m, y, k } = fill_of(&s, ids[2]) else { panic!("not CMYK") };
    assert!(c > 0.05 && m > 0.05 && y > 0.05 && k > 0.0, "a four-colour mid grey: {c} {m} {y} {k}");
    let Color::Cmyk { c, k, .. } = fill_of(&s, ids[0]) else { panic!("not CMYK") };
    assert!(k > 0.9 && c > 0.3, "rich black: {c} {k}");
    // Pattern tiles are swatches too: their art converts with the rest.
    assert!(matches!(pattern_fill(&s, "Grey Tile"), Color::Cmyk { .. }), "{:?}", pattern_fill(&s, "Grey Tile"));
    // Gray colours stay Gray.
    let mut g = session();
    let a = rect(&mut g, 0.0, 0.0, 10.0, 10.0);
    g.execute("paint.setFill", &json!({"ids": [a.0], "color": {"gray": 0.3}})).unwrap();
    g.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(fill_of(&g, a), Color::gray(0.3));
}

#[test]
fn document_color_mode_can_put_rgb_greys_on_the_black_plate() {
    let (mut profile, pids, ..) = greys_document();
    profile.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    let (mut s, ids, tint, grad) = greys_document();
    let e = s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "rich"})).unwrap_err().to_string();
    assert!(e.contains("grays"), "{e}");
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
    let close = |a: f32, b: f32| (a - b).abs() < 0.005;
    for (id, want) in ids.iter().zip([1.0, 0.8, 0.498, 0.098]) {
        let k = k_only(fill_of(&s, *id));
        assert!(close(k, want), "K {k}, want {want}");
    }
    // Other colours convert through the profile as before.
    assert_eq!(fill_of(&s, ids[4]), fill_of(&profile, pids[4]));
    // Swatches, their tints, gradient stops and pattern tiles follow the same rule.
    let d = &s.doc().unwrap().doc;
    assert!(close(k_only(d.swatch("Ink").unwrap().paint.color().unwrap()), 0.498));
    let Paint::Solid { color, swatch, tint: t } = node(&s, tint).appearance.fill_paint() else { panic!("not solid") };
    assert!(close(k_only(color), 0.498 * 0.4) && swatch.as_deref() == Some("Ink") && t == 0.4, "{color:?} {swatch:?} {t}");
    let Paint::Gradient(g) = node(&s, grad).appearance.fill_paint() else { panic!("not a gradient") };
    let ks: Vec<f32> = g.gradient.stops.iter().map(|st| k_only(st.color)).collect();
    assert!(close(ks[0], 0.0) && close(ks[1], 0.8), "{ks:?}");
    assert!(close(k_only(pattern_fill(&s, "Grey Tile")), 0.498));
    // To RGB, `grays` changes nothing.
    s.execute("file.documentColorMode", &json!({"mode": "rgb", "grays": "black"})).unwrap();
    let rgb = s.doc().unwrap().doc.layers.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "rgb"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, rgb);
}

#[test]
fn opening_in_cmyk_can_put_rgb_greys_on_the_black_plate() {
    let mut s = session();
    for hex in ["#000000", "#333333", "#808080", "#e6e6e6", "#ff0000"] {
        let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        fill(&mut s, id, hex);
    }
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "greys.svg", "dataBase64": data, "colorMode": "cmyk", "grays": "black"})).unwrap();
    let d = &o.doc().unwrap().doc;
    assert_eq!(d.color_mode, ColorMode::Cmyk);
    let mut fills = vec![];
    for l in &d.layers {
        l.walk(&mut |n| fills.extend(n.children().is_none().then(|| n.appearance.fill_paint().color()).flatten()));
    }
    assert_eq!(fills.len(), 5, "{fills:?}");
    for (c, want) in fills.iter().zip([1.0, 0.8, 0.498, 0.098]) {
        let k = k_only(*c);
        assert!((k - want).abs() < 0.005, "K {k}, want {want}");
    }
    assert!(matches!(fills[4], Color::Cmyk { m, y, .. } if m > 0.8 && y > 0.8), "red separates as usual: {:?}", fills[4]);
    let e = Session::new().execute("document.open", &json!({"name": "greys.svg", "dataBase64": data, "grays": "k"})).unwrap_err().to_string();
    assert!(e.contains("grays"), "{e}");
}

#[test]
fn file_info_sets_title() {
    let mut s = session();
    let r = s.execute("file.info", &json!({"title": "Poster"})).unwrap();
    assert_eq!(r["title"], "Poster");
    assert_eq!(s.doc().unwrap().doc.title, "Poster");
    assert_eq!(s.execute("file.info", &json!({})).unwrap()["colorMode"], "rgb");
}

#[test]
fn every_new_command_has_params_doc_and_menu() {
    for id in [
        "object.lock.above",
        "object.transformEach",
        "object.rasterize",
        "object.blend.make",
        "edit.colors.invert",
        "edit.findReplace",
        "select.same.fontSize",
        "type.changeCase",
        "view.guides.make",
        "file.closeAll",
    ] {
        let c = find_command(id).unwrap_or_else(|| panic!("{id}"));
        assert!(!c.params.is_empty() && !c.menu.is_empty(), "{id}");
    }
}

#[test]
fn saved_selection_names_are_trimmed_and_capped() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    let long = "n".repeat(1000);
    let name = s.execute("select.save", &json!({ "name": format!(" {long} ") })).unwrap()["name"].clone();
    assert_eq!(name.as_str().map(|n| n.chars().count()), Some(vectorcraft_doc::SavedSelection::MAX_NAME));
    s.execute("select.editSaved", &json!({"name": name, "newName": format!("{long}é")})).unwrap();
    let list = s.execute("select.savedList", &json!({})).unwrap();
    assert_eq!(list[0].as_str().map(|n| n.chars().count()), Some(vectorcraft_doc::SavedSelection::MAX_NAME));
}

#[test]
fn crop_image_trim_cuts_to_the_opaque_pixels_as_they_are() {
    // 100 × 80 px, transparent but for a block at (20, 10)–(50, 40) px; placed at 2 pt a pixel.
    let mut px = image::RgbaImage::new(100, 80);
    for y in 10..40 {
        for x in 20..50 {
            px.put_pixel(x, y, image::Rgba([x as u8, y as u8, 7, if x == 20 { 1 } else { 255 }]));
        }
    }
    let mut png = Vec::new();
    px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let img = selected(&s)[0];
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    let r = s.execute("object.cropImage", &json!({"trim": true})).unwrap();
    assert_eq!((r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()), (30, 30), "{r}");
    // Placed where those pixels were: (40, 20) pt, 60 × 60 pt at 2 pt a pixel.
    let b = bounds(&s, img);
    assert!(close(b.x0, 40.0) && close(b.y0, 20.0) && close(b.width(), 60.0) && close(b.height(), 60.0), "{b:?}");
    // Pixel for pixel, a barely visible (alpha 1) edge included.
    let NodeKind::Image(im) = &node(&s, img).kind else { panic!("an image") };
    let out = image::load_from_memory(&s.doc().unwrap().doc.images[&im.key].bytes).unwrap().to_rgba8();
    assert_eq!(out, image::imageops::crop_imm(&px, 20, 10, 30, 30).to_image());
    assert_eq!(r["trimmed"], true);
    // Nothing transparent left to cut: left as it is, and not an error (scripts trim every image).
    let r = s.execute("object.cropImage", &json!({"trim": true})).unwrap();
    assert_eq!((r["trimmed"].as_bool(), r["width"].as_u64()), (Some(false), Some(30)), "{r}");
    assert_eq!(bounds(&s, img), b);
}

/// Trimming an image without transparent borders changes nothing, and a fully transparent
/// image is refused without an edit, for both sample depths and both alpha layouts.
#[test]
fn crop_image_trim_no_op_and_transparent_failure_keep_the_original() {
    use image::DynamicImage as D;
    let opaque = [
        D::ImageLuma8(image::GrayImage::from_pixel(4, 3, image::Luma([9]))),
        D::ImageLuma16(image::ImageBuffer::from_pixel(4, 3, image::Luma([0x1234]))),
        D::ImageRgb8(image::RgbImage::from_pixel(4, 3, image::Rgb([9, 20, 30]))),
        D::ImageRgb16(image::ImageBuffer::from_pixel(4, 3, image::Rgb([0x1234, 20, 30]))),
    ];
    let alpha = [0, 1].into_iter().flat_map(|a| {
        [
            D::ImageLumaA8(image::GrayAlphaImage::from_pixel(4, 3, image::LumaA([9, a]))),
            D::ImageLumaA16(image::ImageBuffer::from_pixel(4, 3, image::LumaA([0x1234, u16::from(a)]))),
            D::ImageRgba8(image::RgbaImage::from_pixel(4, 3, image::Rgba([9, 20, 30, a]))),
            D::ImageRgba16(image::ImageBuffer::from_pixel(4, 3, image::Rgba([0x1234, 20, 30, u16::from(a)]))),
        ]
        .into_iter()
        .map(move |px| (px, a == 0))
    });
    for (px, transparent) in opaque.into_iter().map(|px| (px, false)).chain(alpha) {
        let mut png = Vec::new();
        px.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let img = selected(&s)[0];
        let original = node(&s, img);
        let before = s.doc().unwrap().history.undo.len();
        let result = s.execute("object.cropImage", &json!({"trim": true}));
        if transparent {
            assert!(result.unwrap_err().to_string().contains("the image is fully transparent"));
        } else {
            assert_eq!(result.unwrap()["trimmed"], false);
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), before);
        let NodeKind::Image(im) = node(&s, img).kind else { panic!("an image") };
        assert_eq!(node(&s, img), original);
        assert_eq!(s.doc().unwrap().doc.images[&im.key].bytes.as_slice(), png.as_slice());
    }
}

#[test]
fn crop_image_trim_checks_the_rgba_size_before_decoding() {
    // 1-bit gray PNGs, header only: their samples are within the decoder's limit, and as RGBA
    // (4 bytes a pixel) they are just over or just within the 2 GB allowance.
    let trim_file = |png: &[u8]| {
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "wall.png", "dataBase64": vectorcraft_format::base64_encode(png)})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        s.execute("object.cropImage", &json!({"trim": true})).unwrap_err().to_string()
    };
    let trim = |w: u32, h: u32| trim_file(&crate::tests_linkspanel::png_header(w, h));
    let over = trim(23_171, 23_170);
    assert!(over.contains("an image of 23171 × 23170 pixels is too large to draw"), "{over}");
    // One column fewer is within the allowance: it is decoded, and its missing rows can't be read.
    let within = trim(23_170, 23_170);
    assert!(within.contains("the image's pixels can't be read"), "{within}");
    // 16-bit RGBA samples take eight bytes a pixel: past the allowance, though the RGBA pixels fit.
    let deep = trim_file(&crate::tests_linkspanel::png_header_as(20_000, 20_000, [16, 6, 0, 0, 0]));
    assert!(deep.contains("an image of 20000 × 20000 pixels is too large to draw: it needs 3 GB of memory"), "{deep}");
}

#[test]
fn crop_image_trim_leaves_a_cmyk_image_alone() {
    // CMYK images keep their ink amounts and have no alpha: nothing to cut, and not an error.
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 2, [255, 0, 0, 0].repeat(8)).unwrap();
    let tiff = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "inks.tif", "dataBase64": vectorcraft_format::base64_encode(&tiff.bytes)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("object.cropImage", &json!({"trim": true})).unwrap();
    assert_eq!((r["trimmed"].as_bool(), r["width"].as_u64(), r["height"].as_u64()), (Some(false), Some(4), Some(2)), "{r}");
}

/// Lock Guides is not an undo step: it adds none, and undo and redo of the steps before it leave
/// the guides locked.
#[test]
fn lock_guides_is_not_an_undo_step() {
    let mut s = session();
    let g = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[g]);
    s.execute("view.guides.make", &json!({})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.guides_locked());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.guides_locked());
}
