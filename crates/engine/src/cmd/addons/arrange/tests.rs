//! Arrange Tools' commands: the geometry each one leaves, one undo step each, when they are off,
//! and bad params refused without a change.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../tests/support/cmd/addons/arrange/tests.rs");

#[test]
fn match_keeps_the_proportion_of_a_very_thin_target() {
    let b = Rect::new(0.0, 0.0, 1e-10, 1.0);
    let [w, h] = super::match_goal("width", (1.0, 5.0), b);
    assert_eq!(w, 1.0);
    assert!((h - 1e10).abs() <= 1.0, "{h}");
    let [w, h] = super::match_goal("height", (5.0, 1.0), Rect::new(0.0, 0.0, 1.0, 1e-10));
    assert!((w - 1e10).abs() <= 1.0, "{w}");
    assert_eq!(h, 1.0);
    // A target with no width keeps its height.
    assert_eq!(super::match_goal("width", (1.0, 5.0), Rect::new(0.0, 0.0, 0.0, 3.0)), [1.0, 3.0]);
}

/// Each command that moves or sizes objects takes Transform Patterns as `patterns`, over the
/// preference, and refuses a value that is not true or false.
#[test]
fn transform_patterns_is_a_param_of_each_command_that_moves_objects() {
    for (cmd, p) in [
        ("addon.arrange.grid", json!({"layout": "row", "gapX": 30})),
        ("addon.arrange.offset", json!({"gap": 30})),
        ("addon.arrange.swap", json!({})),
        ("addon.arrange.replace", json!({"fit": "bounds"})),
        ("addon.arrange.size", json!({"width": 30})),
        ("addon.arrange.sort", json!({"by": "width", "apply": "width", "order": "descending"})),
    ] {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        select(&mut s, &[tile]);
        s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
        s.execute("object.pattern.done", &json!({})).unwrap();
        let a = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
        let b = rect(&mut s, 200.0, 100.0, 40.0, 20.0);
        s.execute("paint.setFill", &json!({"ids": [a.0, b.0], "swatch": "Dots"})).unwrap();
        s.execute("prefs.set", &json!({"key": "transformPatternTiles", "value": true})).unwrap();
        select(&mut s, &[a, b]);
        let with = |patterns: Value| {
            let mut given = p.clone();
            given["patterns"] = patterns;
            given
        };
        refuses(&mut s, cmd, &[with(json!(0)), with(json!("no"))]);
        let given = with(json!(false));
        s.execute(cmd, &given).unwrap();
        let (id, q) = s.journal.last().unwrap().clone();
        assert_eq!((id.as_str(), &q["patterns"]), (cmd, &json!(false)), "the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        select(&mut s, &[a, b]);
        s.execute(cmd, &p).unwrap();
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "{cmd} follows the preference without it");
    }
}

#[test]
fn group_overlapping_is_off_with_one_object_and_scales_to_many() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.groupOverlapping"));
    // A long row of pairs: each pair overlaps, neighbouring pairs don't.
    let rects: Vec<(usize, Rect)> =
        (0..4000).map(|i| (0, Rect::new(i as f64 * 10.0, 0.0, i as f64 * 10.0 + if i % 2 == 0 { 12.0 } else { 3.0 }, 5.0))).collect();
    let sets = super::overlapping(&rects);
    assert_eq!(sets.len(), 2000);
    assert!(sets.iter().all(|s| s.len() == 2 && s[1] == s[0] + 1));
}

#[test]
fn group_rows_documents_and_excludes_raster_effects_from_bounds() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {"x": 0, "y": 5, "blur": 0}})).unwrap();
    let b = rect(&mut s, 0.0, 21.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n));
    assert_eq!(layer_children(&s), [a, b]);
    let spec = super::specs().into_iter().find(|c| c.id == "addon.arrange.groupRows").unwrap();
    assert!(spec.params.contains("excludes raster effects"));
}

#[test]
fn group_rows_sorts_many_objects_into_rows() {
    // 20000 objects in pairs up the page, the front one of each pair starting higher: each pair overlaps,
    // neighboring pairs only touch.
    let items: Vec<(u8, (f64, f64))> = (0..20_000)
        .map(|i| {
            let top = (10_000 - i / 2) as f64 * 10.0;
            (0, (if i % 2 == 0 { top + 1.0 } else { top }, top + 10.0))
        })
        .collect();
    let rows = super::rows_of(&items);
    assert_eq!(rows.len(), 10_000);
    assert!(rows.iter().all(|r| r.len() == 2 && r[1] == r[0] + 1), "pairs, in the order given");
    assert_eq!(rows.first(), Some(&vec![19_998, 19_999]), "the top row first");
}

#[test]
fn group_rows_keeps_a_flat_object_on_a_row_edge_apart_in_either_order() {
    // An extent with no height at the top edge of another only touches it, whichever is in front.
    let flat_behind: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 0.0)), (0, (0.0, 10.0))];
    let flat_in_front: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 10.0)), (0, (0.0, 0.0))];
    assert!(super::rows_of(&flat_behind).is_empty());
    assert!(super::rows_of(&flat_in_front).is_empty(), "{:?}", super::rows_of(&flat_in_front));
    // Inside the row, it joins.
    assert_eq!(super::rows_of(&[(0u8, (0.0, 10.0)), (0, (5.0, 5.0))]), vec![vec![0, 1]]);
    // A start of -0.0 is the same edge as 0.0, so the flat extent there still only touches.
    let negative_zero: Vec<(u8, (f64, f64))> = vec![(0, (0.0, 0.0)), (0, (-0.0, 10.0))];
    assert!(super::rows_of(&negative_zero).is_empty(), "{:?}", super::rows_of(&negative_zero));
}
