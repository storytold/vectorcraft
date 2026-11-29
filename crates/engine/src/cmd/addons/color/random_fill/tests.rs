//! Randomize Fill Colors: the colors each scheme gives, which objects take them, one undo step, and
//! bad params refused without a change.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

const C: &str = "addon.color.randomFill";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap())
}

fn rects(s: &mut Session, n: usize) -> Vec<NodeId> {
    (0..n).map(|i| rect(s, i as f64 * 10.0)).collect()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn fill(s: &Session, id: NodeId) -> Paint {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint()
}

fn fills(s: &Session, ids: &[NodeId]) -> Vec<Paint> {
    ids.iter().map(|id| fill(s, *id)).collect()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn enabled(s: &Session, cmd: &str) -> bool {
    s.commands().into_iter().find(|c| c.id == cmd).unwrap().enabled
}

#[test]
fn each_object_gets_its_own_color_from_the_seed() {
    let mut s = session();
    let ids = rects(&mut s, 12);
    select(&mut s, &ids);
    let before = fills(&s, &ids);
    let n = steps(&s);
    let r = s.execute(C, &json!({"seed": 7})).unwrap();
    assert_eq!(r["count"], json!(12));
    assert_eq!(steps(&s), n + 1, "one undo step");
    let first = fills(&s, &ids);
    assert!(first.iter().all(|p| matches!(p, Paint::Solid { color: Color::Rgb { .. }, swatch: None, .. })), "{first:?}");
    assert!(first.windows(2).all(|w| w[0] != w[1]), "each its own: {first:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fills(&s, &ids), before, "undone");
    // The same seed repeats them; another seed doesn't.
    s.execute(C, &json!({"seed": 7})).unwrap();
    assert_eq!(fills(&s, &ids), first);
    s.execute(C, &json!({"seed": 8})).unwrap();
    assert_ne!(fills(&s, &ids), first);
}

#[test]
fn repeated_ids_take_one_color_from_the_seed() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 7})).unwrap()["count"], json!(1));
    let once = fill(&s, a);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute(C, &json!({"ids": [a.0, a.0], "seed": 7})).unwrap()["count"], json!(1));
    assert_eq!(fill(&s, a), once);
}

#[test]
fn a_cmyk_document_gets_cmyk_colors() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    let ids = rects(&mut s, 3);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "color"})).unwrap();
    assert!(fills(&s, &ids).iter().all(|p| matches!(p, Paint::Solid { color: Color::Cmyk { .. }, .. })), "{:?}", fills(&s, &ids));
}

#[test]
fn grays_and_tints_stay_within_the_range() {
    let mut s = session();
    let ids = rects(&mut s, 20);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "gray", "min": 20, "max": 40, "seed": 3})).unwrap();
    let grays: Vec<f32> = fills(&s, &ids)
        .into_iter()
        .map(|p| match p {
            Paint::Solid { color: Color::Gray { k }, swatch: None, .. } => k,
            other => panic!("not a gray: {other:?}"),
        })
        .collect();
    assert!(grays.iter().all(|k| (0.2..=0.4).contains(k)), "{grays:?}");
    assert!(grays.windows(2).any(|w| w[0] != w[1]), "{grays:?}");
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    s.execute(C, &json!({"scheme": "tint", "swatch": "Ink", "min": 10, "max": 50, "seed": 3})).unwrap();
    for p in fills(&s, &ids) {
        let Paint::Solid { swatch: Some(name), tint, .. } = p else { panic!("not linked: {p:?}") };
        assert_eq!(name, "Ink");
        assert!((0.1..=0.5).contains(&tint), "{tint}");
    }
    // min = max gives every object that gray.
    s.execute(C, &json!({"scheme": "gray", "min": 45, "max": 45})).unwrap();
    assert!(fills(&s, &ids).iter().all(|p| *p == Paint::solid(Color::gray(0.45))));
}

#[test]
fn groups_are_entered_and_unfilled_hidden_and_locked_objects_left_alone() {
    let mut s = session();
    let [a, b, c, hidden, locked] = [0.0, 10.0, 20.0, 30.0, 40.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b, c, hidden, locked]);
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [c.0], "none": true})).unwrap();
    s.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    select(&mut s, &[g]);
    let (before_hidden, before_locked) = (fill(&s, hidden), fill(&s, locked));
    assert!(!before_hidden.is_none() && !before_locked.is_none());
    let r = s.execute(C, &json!({"scheme": "gray", "min": 50, "max": 50})).unwrap();
    assert_eq!(r["count"], json!(2));
    let gray = Paint::solid(Color::gray(0.5));
    assert_eq!((fill(&s, a), fill(&s, b), fill(&s, c)), (gray.clone(), gray.clone(), Paint::None), "the unfilled one keeps None");
    assert_eq!(fill(&s, g), Paint::None, "the group gets no fill of its own");
    assert_eq!((fill(&s, hidden), fill(&s, locked)), (before_hidden, before_locked));
    // `ids` stand in for the selection; with nothing selected the menu item is off.
    s.execute("select.none", &json!({})).unwrap();
    assert!(!enabled(&s, C));
    let d = rect(&mut s, 50.0);
    s.execute("paint.setFill", &json!({"ids": [d.0], "color": "#336699"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute(C, &json!({"ids": [d.0], "scheme": "gray", "min": 10, "max": 10})).unwrap();
    assert_eq!(fill(&s, d), Paint::solid(Color::gray(0.1)));
    assert_eq!(fill(&s, a), gray, "not among ids");
    // An object given by id inside a hidden or locked group keeps its fill.
    for hide in [true, false] {
        let e = rect(&mut s, 60.0);
        s.execute("paint.setFill", &json!({"ids": [e.0], "color": "#336699"})).unwrap();
        select(&mut s, &[e]);
        let outer = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute(if hide { "object.hide" } else { "object.lock" }, &json!({"ids": [outer.0]})).unwrap();
        let kept = fill(&s, e);
        assert_eq!(s.execute(C, &json!({"ids": [e.0], "scheme": "gray"})).unwrap()["count"], json!(0), "hidden group: {hide}");
        assert_eq!(fill(&s, e), kept);
    }
}

#[test]
fn a_compound_path_takes_one_color_and_a_clipping_path_none() {
    let mut s = session();
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    // The topmost becomes the clipping path.
    let [art, mask] = [100.0, 102.0].map(|x| rect(&mut s, x));
    select(&mut s, &[art, mask]);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let is_clipping = |s: &Session, id: NodeId| matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Path { clipping: true, .. });
    assert!(is_clipping(&s, mask) && !is_clipping(&s, art));
    // A clipping path given a fill still keeps it.
    s.execute("paint.setFill", &json!({"ids": [mask.0], "color": "#00ff00"})).unwrap();
    let mask_fill = fill(&s, mask);
    assert!(!mask_fill.is_none());
    select(&mut s, &[compound, clip]);
    let r = s.execute(C, &json!({"scheme": "gray", "min": 30, "max": 30})).unwrap();
    assert_eq!(r["count"], json!(2), "the compound path and the clipped art");
    assert_eq!(fill(&s, compound), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, art), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, mask), mask_fill, "the clipping path keeps its fill");
    // Given by id, the clipping path keeps it too.
    assert_eq!(s.execute(C, &json!({"ids": [mask.0], "scheme": "gray"})).unwrap()["count"], json!(0));
    assert_eq!(fill(&s, mask), mask_fill);
}

#[test]
fn a_compound_member_given_by_id_colors_the_compound() {
    let mut s = session();
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let before = fill(&s, compound);
    let members = fills(&s, &[a, b]);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 7})).unwrap()["count"], json!(1));
    assert_ne!(fill(&s, compound), before);
    assert_eq!(fills(&s, &[a, b]), members);
}

#[test]
fn a_compound_clipping_path_keeps_its_fill() {
    let mut s = session();
    let art = rect(&mut s, 0.0);
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[art, compound]);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.node(clip).unwrap().children().unwrap()[0].id, compound, "the compound path clips");
    s.execute("paint.setFill", &json!({"ids": [compound.0], "color": "#00ff00"})).unwrap();
    let mask_fill = fill(&s, compound);
    assert!(!mask_fill.is_none());
    select(&mut s, &[clip]);
    assert_eq!(s.execute(C, &json!({"scheme": "gray", "min": 30, "max": 30})).unwrap()["count"], json!(1), "the clipped art only");
    assert_eq!(fill(&s, art), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, compound), mask_fill);
}

#[test]
fn no_undo_step_when_no_fill_changes() {
    let mut s = session();
    let ids = rects(&mut s, 2);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
    let n = steps(&s);
    let r = s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
    assert_eq!((r["count"].clone(), steps(&s)), (json!(0), n), "the same grays again");
    // Only unfilled objects: nothing to color.
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    let n = steps(&s);
    assert_eq!(s.execute(C, &json!({})).unwrap()["count"], json!(0));
    assert_eq!(steps(&s), n);
}

#[test]
fn bad_params_are_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    select(&mut s, &[a]);
    s.execute("swatch.new", &json!({"name": "Process", "color": "#336699"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let bad: [(Value, &str); 14] = [
        (json!({"scheme": "rainbow"}), "`scheme` must be color, tint or gray"),
        (json!({"scheme": 3}), "`scheme` must be a string"),
        (json!({"min": 10}), "`min` and `max` go with scheme tint or gray"),
        (json!({"scheme": "gray", "swatch": "Ink"}), "`swatch` goes with scheme tint"),
        (json!({"scheme": "gray", "min": -1}), "`min` must be from 0 to 100"),
        (json!({"scheme": "gray", "max": 101}), "`max` must be from 0 to 100"),
        (json!({"scheme": "gray", "min": 80, "max": 20}), "`min` is greater than `max`"),
        (json!({"scheme": "gray", "max": "50"}), "`max` must be a number"),
        (json!({"scheme": "tint"}), "scheme tint needs a `swatch`"),
        (json!({"scheme": "tint", "swatch": "Nope"}), "no swatch `Nope`"),
        (json!({"scheme": "tint", "swatch": "Process"}), "is a process colour"),
        (json!({"seed": -1}), "`seed` must be a whole number"),
        (json!({"seed": 1.5}), "`seed` must be a whole number"),
        (json!({"ids": [999_999]}), "no such object id"),
    ];
    for (p, want) in bad {
        let e = s.execute(C, &p).unwrap_err().to_string();
        assert!(e.contains(want), "{p}: {e}");
    }
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before, "the document is unchanged");
}

#[test]
fn art_on_a_locked_artboard_given_by_id_keeps_its_fill() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let before = fill(&s, a);
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let n = steps(&s);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 3})).unwrap()["count"], json!(0));
    assert_eq!(fill(&s, a), before);
    assert_eq!(steps(&s), n);
}
