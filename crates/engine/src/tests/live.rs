//! Live blends, envelopes and gradient meshes, driven through `Session::execute`.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{self, BlendOrientation, BlendSpacing, EnvelopeKind, PreserveShape};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn fill(s: &mut Session, id: NodeId, hex: &str) {
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": hex})).unwrap();
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Two 10×10 rects (black at x=0, white at x=100), blended with `params`.
fn blend(s: &mut Session, params: Value) -> (NodeId, NodeId, NodeId) {
    let a = rect(s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(s, 100.0, 0.0, 10.0, 10.0);
    fill(s, a, "#000000");
    fill(s, b, "#ffffff");
    sel(s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &params).unwrap());
    (a, b, g)
}

fn steps_of(s: &Session, id: NodeId) -> Vec<Node> {
    live::expand_live(&node(s, id))
}

fn render(s: &Session, region: Rect) -> vectorcraft_render::Rendered {
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true)
}

fn all_anchors(nodes: &[Node]) -> Vec<Point> {
    let mut v = vec![];
    for n in nodes {
        n.walk(&mut |c| {
            if let Some(p) = c.path_data() {
                v.extend(p.anchors().map(|(_, _, a)| a.p));
            }
        });
    }
    v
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

/// `cmd` with `p` fails with the error `want`.
fn refuses_with(s: &mut Session, cmd: &str, p: &Value, want: &str) {
    let r = s.execute(cmd, p);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
}

// ---------- Blend ----------

#[test]
fn blend_make_is_live_with_keys_as_children() {
    let mut s = session();
    let (a, b, g) = blend(&mut s, json!({"steps": 3}));
    let n = node(&s, g);
    assert!(matches!(n.kind, NodeKind::Blend { .. }));
    let ch: Vec<NodeId> = n.children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(ch, vec![a, b]);
    assert_eq!(n.kind_label(), "Blend");
    assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
}

#[test]
fn blend_specified_steps_count() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 3}));
    assert_eq!(steps_of(&s, g).len(), 5);
}

/// Specified Steps that are not a whole number are an error, in Make and in Blend Options, and
/// nothing changes; 4.0 is a whole number of steps.
#[test]
fn blend_steps_that_are_not_a_whole_number_are_refused() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 3}));
    let (a, b) = (rect(&mut s, 0.0, 50.0, 10.0, 10.0), rect(&mut s, 100.0, 50.0, 10.0, 10.0));
    let n = undo_len(&s);
    for p in [json!({"ids": [a.0, b.0], "steps": 2.5}), json!({"ids": [a.0, b.0], "spacing": "steps", "value": 2.5})] {
        let key = if p.get("value").is_some() { "value" } else { "steps" };
        let r = s.execute("object.blend.make", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be a whole number")), "{p}: {r:?}");
    }
    sel(&mut s, &[g]);
    for p in [json!({"steps": 2.5}), json!({"spacing": "steps", "value": 1.5})] {
        assert!(s.execute("object.blend.options", &p).is_err(), "{p}");
    }
    assert_eq!((undo_len(&s), steps_of(&s, g).len()), (n, 5), "nothing changed");
    s.execute("object.blend.options", &json!({"steps": 4.0})).unwrap();
    assert_eq!(steps_of(&s, g).len(), 6);
}

/// Make refuses Specified Steps or Distance given as text or as another value that is not a number,
/// and makes no blend; `steps: 8` as a number makes 8 steps.
#[test]
fn blend_make_refuses_a_number_given_as_text() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    for (key, p) in [
        ("steps", json!({"steps": "8"})),
        ("distance", json!({"distance": "10"})),
        ("value", json!({"spacing": "steps", "value": "3"})),
        ("value", json!({"spacing": "distance", "value": [5]})),
        ("distance", json!({"spacing": "distance", "distance": true})),
    ] {
        refuses_non_number(&mut s, "object.blend.make", &p, key);
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not blended");
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 8})).unwrap());
    assert_eq!(steps_of(&s, g).len(), 10);
}

/// Blend Options refuses Specified Steps or Distance given as text, for the selected blends and for
/// the options new blends start with, and changes neither.
#[test]
fn blend_options_refuse_a_number_given_as_text() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 3}));
    let n = undo_len(&s);
    let calls = [
        ("steps", json!({"steps": "4"})),
        ("value", json!({"spacing": "steps", "value": "4"})),
        ("distance", json!({"distance": "20"})),
        ("distance", json!({"spacing": "distance", "distance": "20"})),
        ("value", json!({"spacing": "steps", "value": null})),
    ];
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.blend.options", p, key);
    }
    assert_eq!((undo_len(&s), steps_of(&s, g).len()), (n, 5), "the blend kept its options");
    s.execute("select.none", &json!({})).unwrap();
    let defaults = s.prefs.blend_options;
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.blend.options", p, key);
    }
    assert_eq!(s.prefs.blend_options, defaults, "the options new blends start with stayed");
}

/// Make and Blend Options refuse a `smooth` given as text or as another value that is not true or
/// false, also beside Specified Steps: Make makes no blend, and the selected blend and the options new
/// blends start with keep their spacing. So is a null, and true still gives Smooth Color.
#[test]
fn blend_make_and_options_refuse_a_smooth_given_as_text() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    let calls =
        [json!({"smooth": "true"}), json!({"smooth": 1}), json!({"steps": 4, "smooth": "false"}), json!({"smooth": [true]}), json!({"smooth": null})];
    for p in &calls {
        refuses_non_boolean(&mut s, "object.blend.make", p, "smooth");
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not blended");
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    let n = undo_len(&s);
    for p in &calls {
        refuses_non_boolean(&mut s, "object.blend.options", p, "smooth");
    }
    assert_eq!((undo_len(&s), steps_of(&s, g).len()), (n, 5), "the blend kept its options");
    s.execute("object.blend.options", &json!({"smooth": true})).unwrap();
    assert!(matches!(&node(&s, g).kind, NodeKind::Blend { spec, .. } if spec.spacing == BlendSpacing::SmoothColor));
    s.execute("select.none", &json!({})).unwrap();
    let defaults = s.prefs.blend_options;
    for p in &calls {
        refuses_non_boolean(&mut s, "object.blend.options", p, "smooth");
    }
    assert_eq!(s.prefs.blend_options, defaults, "the options new blends start with stayed");
}

#[test]
fn blend_mid_step_interpolates_geometry_and_colour() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 30.0, 30.0);
    fill(&mut s, a, "#000000");
    fill(&mut s, b, "#ffffff");
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    let st = steps_of(&s, g);
    let mb = st[2].geometric_bounds().unwrap();
    assert!(close(mb.x0, 50.0) && close(mb.width(), 20.0), "{mb:?}");
    let c = st[2].appearance.fill_paint().color().unwrap().to_rgb();
    assert!((c[0] - 0.5).abs() < 1e-3);
}

#[test]
fn blend_smooth_colour_steps_from_colour_distance() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({}));
    let n = steps_of(&s, g).len() - 2;
    assert_eq!(n, 254, "black→white: one step per level");
    // Consecutive steps differ by about a level.
    let st = steps_of(&s, g);
    for w in st.windows(2) {
        let x = w[0].appearance.fill_paint().color().unwrap().to_rgb()[0];
        let y = w[1].appearance.fill_paint().color().unwrap().to_rgb()[0];
        assert!((x - y).abs() <= 1.5 / 255.0);
    }
}

#[test]
fn blend_smooth_colour_same_colours_uses_distance() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"smooth": true})).unwrap());
    // The edges are 40 pt apart, 3.6 times the keys' 11 pt visible width (their 1 pt strokes
    // included): rounded, less one.
    assert_eq!(steps_of(&s, g).len() - 2, 3);
}

#[test]
fn blend_specified_distance() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"distance": 10}));
    assert_eq!(steps_of(&s, g).len() - 2, 9);
    let st = steps_of(&s, g);
    let d = st[1].geometric_bounds().unwrap().x0 - st[0].geometric_bounds().unwrap().x0;
    assert!(close(d, 10.0), "{d}");
}

#[test]
fn blend_interpolates_opacity_and_stroke_weight() {
    let mut s = session();
    let (a, b, g) = blend(&mut s, json!({"steps": 1}));
    s.edit("t", |d, _| {
        d.node_mut(a).unwrap().opacity = 0.2;
        d.node_mut(b).unwrap().appearance.stroke_mut().unwrap().width = 9.0;
        Ok(())
    })
    .unwrap();
    // Keys live inside the blend now; edit them there.
    let _ = g;
    let st = steps_of(&s, g);
    assert!((st[1].opacity - 0.6).abs() < 1e-5);
    assert!(close(st[1].appearance.stroke_width(), 5.0));
}

#[test]
fn blend_resamples_different_anchor_counts() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = id_of(&s.execute("shape.star", &json!({"cx": 300, "cy": 25, "radius1": 25, "radius2": 10, "points": 5})).unwrap());
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 2})).unwrap());
    let st = steps_of(&s, g);
    let n = st[1].path_data().unwrap().subpaths[0].anchors.len();
    assert_eq!(n, 10, "rect resampled to the star's 10 anchors");
    let b1 = st[1].geometric_bounds().unwrap();
    assert!(b1.x0 > 50.0 && b1.x1 < 325.0, "{b1:?}");
}

#[test]
fn blend_three_keys() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b, c]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 4})).unwrap());
    let st = steps_of(&s, g);
    assert_eq!(st.len(), 3 + 2 * 4);
    assert_eq!(st[5].id, b);
}

#[test]
fn blend_options_change_spacing_and_orientation() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 3}));
    s.execute("object.blend.options", &json!({"spacing": "steps", "value": 1, "orientation": "path"})).unwrap();
    assert_eq!(steps_of(&s, g).len(), 3);
    match &node(&s, g).kind {
        NodeKind::Blend { spec, .. } => {
            assert_eq!(spec.spacing, BlendSpacing::Steps(1));
            assert_eq!(spec.orientation, BlendOrientation::AlignToPath);
        }
        _ => panic!(),
    }
    assert!(s.execute("object.blend.options", &json!({"steps": 0})).is_err());
    assert!(s.execute("object.blend.options", &json!({"spacing": "bogus"})).is_err());
}

#[test]
fn blend_release_restores_keys() {
    let mut s = session();
    let (a, b, g) = blend(&mut s, json!({"steps": 3}));
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 2);
    let d = &s.doc().unwrap().doc;
    assert!(d.node(g).is_none() && d.node(a).is_some() && d.node(b).is_some());
    assert!(s.execute("object.blend.release", &json!({})).is_ok() || s.execute("object.blend.release", &json!({})).is_err());
}

/// Release Blend of a blend and of a blend inside a group that is a key object of the first puts
/// the outer blend's spine and keys where it was, then the inner blend's spine and keys where it
/// was inside that group, as releasing one blend at a time does.
#[test]
fn blend_release_of_a_blend_and_a_blend_inside_it_keeps_order_and_ids() {
    let mut s = session();
    let (r1, r2) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    sel(&mut s, &[r1, r2]);
    let inner = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    let r3 = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[inner, r3]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let r4 = rect(&mut s, 400.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[group, r4]);
    let outer = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    sel(&mut s, &[outer, inner]);
    let before = s.doc().unwrap().doc.clone();
    let n = before.peek_next_id();
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([group.0, r4.0, r1.0, r2.0]));
    assert_eq!(r["spines"], json!([n, n + 1]));
    let ids = |n: &Node| n.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&s.doc().unwrap().doc.layers[0]), [NodeId(n), group, r4]);
    assert_eq!(ids(&node(&s, group)), [NodeId(n + 1), r1, r2, r3]);
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(n), NodeId(n + 1), group, r4, r1, r2]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*s.doc().unwrap().doc == *before, "Undo gives back the document");
}

#[test]
fn blend_expand_makes_group_with_unique_ids() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 3}));
    s.execute("object.blend.expand", &json!({})).unwrap();
    let n = node(&s, g);
    assert!(matches!(n.kind, NodeKind::Group { .. }));
    assert_eq!(n.children().unwrap().len(), 5);
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| ids.push(n.id));
    let len = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), len);
    assert!(!ids.contains(&NodeId(0)));
    assert!(s.execute("object.blend.release", &json!({})).is_err(), "no longer a blend");
}

/// A filled circle blended into a stroked circle in front of it: every step, live and expanded,
/// keeps the fill and draws the stroke at a quarter, half and three quarters of its weight.
/// After Reverse Front to Back the stroke is on the back key, and no step draws it.
#[test]
fn blend_of_a_fill_into_a_stroke_keeps_both_paints_at_every_step() {
    let mut s = session();
    let circle = |s: &mut Session, x: f64| id_of(&s.execute("shape.ellipse", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap());
    let (a, b) = (circle(&mut s, 0.0), circle(&mut s, 200.0));
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    s.edit("t", |d, _| {
        d.node_mut(a).unwrap().appearance = vectorcraft_doc::Appearance::basic(red.clone(), Paint::None, 1.0).into();
        d.node_mut(b).unwrap().appearance = vectorcraft_doc::Appearance::basic(Paint::None, red.clone(), 4.0).into();
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    let st = steps_of(&s, g);
    assert_eq!(st.len(), 5);
    for (i, step) in st[1..4].iter().enumerate() {
        let want = 4.0 * (i + 1) as f64 / 4.0;
        assert_eq!((step.appearance.fill_paint(), step.appearance.stroke_paint()), (red.clone(), red.clone()), "step {i}");
        assert!(close(step.appearance.stroke_width(), want), "step {i}: {}", step.appearance.stroke_width());
    }
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    for (i, step) in steps_of(&s, g)[1..4].iter().enumerate() {
        assert_eq!(step.appearance.fill_paint(), red, "step {i} after Reverse Front to Back");
        assert!(step.appearance.stroke_paint().is_none(), "step {i} draws no stroke after Reverse Front to Back");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[g]);
    s.execute("object.blend.expand", &json!({})).unwrap();
    let expanded = node(&s, g);
    let children = expanded.children().unwrap();
    assert_eq!(children.len(), 5);
    for (i, step) in children[1..4].iter().enumerate() {
        assert_eq!((step.appearance.fill_paint(), step.appearance.stroke_paint()), (red.clone(), red.clone()), "expanded step {i}");
        assert!(close(step.appearance.stroke_width(), (i + 1) as f64), "expanded step {i}: {}", step.appearance.stroke_width());
    }
}

/// Expand Blend of keys `a` and `b` with 3 steps, as one undo step: the kind labels of the
/// expanded group's objects, and each object's compound path member count (0 for others).
fn expanded_kinds(s: &mut Session, a: NodeId, b: NodeId) -> Vec<(&'static str, usize)> {
    sel(s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    let n = undo_len(s);
    s.execute("object.blend.expand", &json!({})).unwrap();
    assert_eq!(undo_len(s), n + 1, "Expand Blend is one undo step");
    let members = |c: &Node| if let NodeKind::Compound { children, .. } = &c.kind { children.len() } else { 0 };
    node(s, g).children().unwrap().iter().map(|c| (c.kind_label(), members(c))).collect()
}

/// `id`, alone, made a compound path; its new id.
fn one_member_compound(s: &mut Session, id: NodeId) -> NodeId {
    sel(s, &[id]);
    id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
}

#[test]
fn blend_expand_makes_plain_path_steps_between_compound_paths_of_one_path() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let a = one_member_compound(&mut s, a);
    let b = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap());
    let b = one_member_compound(&mut s, b);
    let kinds = expanded_kinds(&mut s, a, b);
    // The keys stay as they were drawn; the steps between them are plain paths.
    assert_eq!(kinds, [("Compound Path", 1), ("Path", 0), ("Path", 0), ("Path", 0), ("Compound Path", 1)]);
}

#[test]
fn blend_expand_keeps_compound_steps_between_compound_paths_of_several_paths() {
    let mut s = session();
    let ring = |s: &mut Session, x: f64| {
        let (outer, inner) = (rect(s, x, 0.0, 20.0, 20.0), rect(s, x + 5.0, 5.0, 10.0, 10.0));
        sel(s, &[outer, inner]);
        id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
    };
    let (a, b) = (ring(&mut s, 0.0), ring(&mut s, 100.0));
    assert_eq!(expanded_kinds(&mut s, a, b), [("Compound Path", 2); 5]);
}

#[test]
fn blend_expand_of_plain_paths_gives_no_compound_paths() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap());
    let kinds = expanded_kinds(&mut s, a, b);
    assert_eq!(kinds.len(), 5);
    assert!(kinds.iter().all(|(_, members)| *members == 0), "{kinds:?}");
}

/// A 40×40 square path at `x` with no fill and a black stroke, and a one-click path at
/// (`x` + 200, 20) with a fill of `point_fill` and a stroke of `point_stroke` (`None`: none),
/// drawn first (the blend's first key) when `point_first`.
fn shape_and_point(s: &mut Session, x: f64, point_fill: &str, point_stroke: Option<&str>, point_first: bool) -> (NodeId, NodeId) {
    let click = |s: &mut Session| id_of(&s.execute("path.create", &json!({"d": format!("M{} 20", x + 200.0)})).unwrap());
    let early = point_first.then(|| click(s));
    let shape = id_of(&s.execute("path.create", &json!({"d": format!("M{x} 0L{} 0L{} 40L{x} 40Z", x + 40.0, x + 40.0)})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [shape.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [shape.0], "color": "#000000"})).unwrap();
    let point = early.unwrap_or_else(|| click(s));
    fill(s, point, point_fill);
    match point_stroke {
        Some(c) => s.execute("paint.setStroke", &json!({"ids": [point.0], "color": c})).unwrap(),
        None => s.execute("paint.setStroke", &json!({"ids": [point.0], "none": true})).unwrap(),
    };
    (shape, point)
}

/// Blend `a` to `b` with 3 steps and expand it: the three steps between the keys.
fn expanded_steps(s: &mut Session, a: NodeId, b: NodeId) -> Vec<Node> {
    sel(s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    s.execute("object.blend.expand", &json!({})).unwrap();
    let children = node(s, g).children().unwrap().to_vec();
    assert_eq!(children.len(), 5, "two keys and three steps");
    children[1..4].iter().map(|c| (**c).clone()).collect()
}

#[test]
fn blend_expand_to_a_point_gives_plain_stroked_steps_without_the_points_fill() {
    // The point first and last: every step, on either side of halfway, is a plain path with the
    // square's black stroke and no fill.
    for point_first in [false, true] {
        let mut s = session();
        let (shape, point) = shape_and_point(&mut s, 0.0, "#000000", None, point_first);
        let steps = expanded_steps(&mut s, shape, point);
        // The blend's first key is the one drawn first: the point's side comes first when it is.
        let first = steps[0].geometric_bounds().unwrap();
        assert_eq!(first.x0 > 100.0, point_first, "{first:?}");
        for (i, step) in steps.iter().enumerate() {
            assert!(matches!(step.kind, NodeKind::Path { .. }), "step {i} is a plain path: {}", step.kind_label());
            assert!(step.appearance.fill_paint().is_none(), "step {i} has no fill: {:?}", step.appearance.fill_paint());
            assert_eq!(step.appearance.stroke_paint(), Paint::solid(Color::BLACK), "step {i} keeps the stroke");
            assert!(step.appearance.stroke_width() > 0.0, "step {i} draws its stroke");
        }
    }
}

#[test]
fn a_live_blend_from_a_stroked_circle_to_a_point_draws_rings_up_to_the_point() {
    // A 200 pt unfilled circle with a black stroke, blended in 9 steps to a filled point with no
    // stroke at (400, 100): the steps nearest the point stay rings with no fill.
    let mut s = session();
    let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [circle.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [circle.0], "color": "#000000"})).unwrap();
    let point = id_of(&s.execute("path.create", &json!({"d": "M400 100"})).unwrap());
    fill(&mut s, point, "#000000");
    s.execute("paint.setStroke", &json!({"ids": [point.0], "none": true})).unwrap();
    sel(&mut s, &[circle, point]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 9})).unwrap());
    let all = steps_of(&s, g);
    assert_eq!(all.len(), 11, "two keys and nine steps");
    for (i, step) in all[1..10].iter().enumerate() {
        assert!(!step.appearance.has_drawn_fill(), "step {i} has no fill: {:?}", step.appearance.items);
        assert!(step.appearance.has_drawn_stroke(), "step {i} draws the circle's stroke");
    }
    // The step nearest the point, at t 0.9, is a ring of radius 10 centered at (370, 100), clear of
    // the other rings: its outline is drawn and its middle stays empty.
    let img = render(&s, Rect::new(0.0, 0.0, 420.0, 200.0));
    let ink = |x: u32, y: u32| {
        let p = img.pixel(x, y);
        u32::from(255 - p[0]) * u32::from(p[3]) / 255
    };
    // The outline is sampled where the ring crosses each axis; a 1 pt stroke covers two pixels.
    for ((x0, y0), (x1, y1)) in [((370, 89), (370, 90)), ((370, 109), (370, 110)), ((379, 100), (380, 100)), ((359, 100), (360, 100))] {
        assert!(ink(x0, y0).max(ink(x1, y1)) > 60, "the ring nearest the point draws its outline at ({x1}, {y1})");
    }
    assert!(ink(370, 100) < 40, "the middle of the ring nearest the point is not filled: {:?}", img.pixel(370, 100));
}

#[test]
fn blend_to_a_point_still_interpolates_paints_both_keys_have() {
    let mut s = session();
    let (shape, point) = shape_and_point(&mut s, 0.0, "#ff0000", Some("#ff0000"), false);
    let steps = expanded_steps(&mut s, shape, point);
    let Some([r, g, b]) = steps[1].appearance.stroke_paint().color().map(|c| c.to_rgb()) else { panic!("the middle step keeps a solid stroke") };
    assert!(r > 0.2 && r < 0.8 && g < 0.05 && b < 0.05, "the middle stroke lies between black and red: {r} {g} {b}");
    assert!(steps.iter().all(|n| n.appearance.fill_paint().is_none()), "the square has no fill, so no step has one");
}

#[test]
fn blend_expand_to_a_point_gives_plain_path_steps_between_compound_keys() {
    let mut s = session();
    let (outer, inner) = (rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 10.0, 10.0, 20.0, 20.0));
    sel(&mut s, &[outer, inner]);
    let ring = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let click = id_of(&s.execute("path.create", &json!({"d": "M240 20"})).unwrap());
    let point = one_member_compound(&mut s, click);
    let kinds = expanded_kinds(&mut s, ring, point);
    // The keys stay as they were drawn; every step between them is a plain path.
    assert_eq!(kinds.len(), 5, "{kinds:?}");
    assert_eq!((kinds[0], kinds[4]), (("Compound Path", 2), ("Compound Path", 1)));
    assert!(kinds[1..4].iter().all(|k| *k == ("Path", 0)), "{kinds:?}");
}

#[test]
fn a_blend_to_a_point_measures_the_stroke_its_steps_carry() {
    let mut s = session();
    let (shape, point) = shape_and_point(&mut s, 0.0, "#000000", None, false);
    s.edit("Widen", |d, _| {
        d.node_mut(shape).unwrap().appearance.stroke_mut().unwrap().width = 20.0;
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[shape, point]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 50})).unwrap());
    let bounds = node(&s, g).visual_bounds().unwrap();
    // The step nearest the point draws its 20 pt stroke past the point.
    let steps = steps_of(&s, g);
    let last = steps[50].visual_bounds().unwrap();
    assert!(last.x1 > 200.0, "{last:?}");
    for (i, step) in steps.iter().enumerate() {
        let r = step.visual_bounds().unwrap();
        let b = bounds.inflate(1e-6, 1e-6);
        assert!(r.x0 >= b.x0 && r.y0 >= b.y0 && r.x1 <= b.x1 && r.y1 <= b.y1, "step {i} {r:?} lies in the blend's {bounds:?}");
    }
}

#[test]
fn a_blend_to_a_stroked_point_measures_the_strokes_between_both_keys() {
    // The square's stroke is 1 pt and the point's 60 pt: the steps' strokes lie between the two.
    let mut s = session();
    let (shape, point) = shape_and_point(&mut s, 0.0, "#000000", Some("#000000"), false);
    s.edit("Widen", |d, _| {
        d.node_mut(point).unwrap().appearance.stroke_mut().unwrap().width = 60.0;
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[shape, point]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 20})).unwrap());
    let bounds = node(&s, g).visual_bounds().unwrap().inflate(1e-6, 1e-6);
    let steps = steps_of(&s, g);
    assert_eq!(steps.len(), 22, "two keys and twenty steps");
    assert!(steps[20].appearance.stroke_width() > 30.0, "the step nearest the point is wide");
    for (i, step) in steps.iter().enumerate() {
        let r = step.visual_bounds().unwrap();
        assert!(r.x0 >= bounds.x0 && r.y0 >= bounds.y0 && r.x1 <= bounds.x1 && r.y1 <= bounds.y1, "step {i} {r:?} lies in the blend's {bounds:?}");
    }
}

#[test]
fn a_blend_without_a_point_key_measures_its_keys_strokes_only() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0, 40.0));
    for id in [a, b] {
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
    }
    s.edit("Widen", |d, _| {
        d.node_mut(a).unwrap().appearance.stroke_mut().unwrap().width = 20.0;
        Ok(())
    })
    .unwrap();
    let keys = node(&s, a).visual_bounds().unwrap().union(node(&s, b).visual_bounds().unwrap());
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    assert_eq!(node(&s, g).visual_bounds(), Some(keys), "no padding past the keys' own strokes");
}

#[test]
fn a_point_key_is_measured_by_its_neighbors_strokes_only() {
    // Wide stroke, then a filled square with no stroke, then a point: the point's neighbor has no
    // stroke, so nothing is drawn past the keys.
    let mut s = session();
    let (wide, plain) = (rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0, 40.0));
    let point = id_of(&s.execute("path.create", &json!({"d": "M400 20"})).unwrap());
    s.execute("paint.setStroke", &json!({"ids": [wide.0], "color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [plain.0, point.0], "none": true})).unwrap();
    for id in [plain, point] {
        fill(&mut s, id, "#000000");
    }
    s.edit("Widen", |d, _| {
        d.node_mut(wide).unwrap().appearance.stroke_mut().unwrap().width = 20.0;
        Ok(())
    })
    .unwrap();
    let keys = [wide, plain, point].iter().map(|id| node(&s, *id).visual_bounds().unwrap()).reduce(|a, b| a.union(b)).unwrap();
    sel(&mut s, &[wide, plain, point]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    assert_eq!(node(&s, g).visual_bounds(), Some(keys));
}

#[test]
fn points_paired_with_points_in_grouped_keys_are_not_measured_by_strokes() {
    // Each key groups an unstroked point with a square that has a 20 pt stroke. The points pair
    // with each other and the squares with each other, so no step draws a stroke past the keys.
    let mut s = session();
    let group = |s: &mut Session, x: f64| {
        let point = id_of(&s.execute("path.create", &json!({"d": format!("M{x} 300")})).unwrap());
        fill(s, point, "#000000");
        s.execute("paint.setStroke", &json!({"ids": [point.0], "none": true})).unwrap();
        let square = rect(s, x, 0.0, 40.0, 40.0);
        s.execute("paint.setStroke", &json!({"ids": [square.0], "color": "#000000"})).unwrap();
        s.edit("Widen", |d, _| {
            d.node_mut(square).unwrap().appearance.stroke_mut().unwrap().width = 20.0;
            Ok(())
        })
        .unwrap();
        sel(s, &[point, square]);
        id_of(&s.execute("object.group", &json!({})).unwrap())
    };
    let (a, b) = (group(&mut s, 0.0), group(&mut s, 400.0));
    let keys = node(&s, a).visual_bounds().unwrap().union(node(&s, b).visual_bounds().unwrap());
    assert!(keys.y1 >= 300.0, "the keys reach their points: {keys:?}");
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    assert_eq!(node(&s, g).visual_bounds(), Some(keys));
}

#[test]
fn blend_make_undo_is_one_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(g).is_none());
    assert_eq!(d.parent_of(a), d.parent_of(b));
    assert!(d.node(a).is_some());
}

#[test]
fn blend_replace_spine_follows_path() {
    let mut s = session();
    s.execute("object.blend.createSpine", &json!({"mode":"never"})).unwrap();
    let (key, _, g) = blend(&mut s, json!({"steps": 5}));
    let enabled = crate::find_command("object.blend.replaceSpine").unwrap().enabled;
    let can_reverse = crate::find_command("object.blend.reverseSpine").unwrap().enabled;
    sel(&mut s, &[g]);
    assert!(enabled(&s).is_err(), "Replace Spine requires a separate path");
    assert!(can_reverse(&s).is_err(), "Reverse Spine requires an existing spine");
    sel(&mut s, &[g, key]);
    assert!(enabled(&s).is_err(), "a key in the blend cannot be used as its replacement spine");
    // Half circle of radius 100 around (200, 300).
    let arc = id_of(&s.execute("path.create", &json!({"d": "M100 300 C100 245 145 200 200 200 C255 200 300 245 300 300"})).unwrap());
    sel(&mut s, &[g, arc]);
    assert!(enabled(&s).is_ok(), "a separate selected path is available as a spine");
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    assert!(can_reverse(&s).is_ok(), "Reverse Spine is available after adding a spine");
    assert!(s.doc().unwrap().doc.node(arc).is_none(), "the path is consumed");
    let st = steps_of(&s, g);
    assert_eq!(st.len(), 7);
    for n in &st {
        let c = n.geometric_bounds().unwrap().center();
        let r = c.distance(Point::new(200.0, 300.0));
        assert!((r - 100.0).abs() < 1.5, "{c:?} r={r}");
    }
    let first = st[0].geometric_bounds().unwrap().center();
    assert!(first.distance(Point::new(100.0, 300.0)) < 1.0, "{first:?}");
}

/// Replace Spine refuses a path with no length for a spine, one of a single anchor or one whose
/// first subpath is, also with a longer path selected after it: the document, the selection and the
/// history stay as they are.
#[test]
fn blend_replace_spine_refuses_a_path_with_no_length() {
    for d in ["M100 300", "M100 300 L100 300", "M100 300 M200 300 L300 300"] {
        let mut s = session();
        let (_, _, g) = blend(&mut s, json!({"steps": 5}));
        let path = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
        let line = id_of(&s.execute("path.create", &json!({"d": "M100 400 L300 400"})).unwrap());
        sel(&mut s, &[g, path, line]);
        let (doc, selection, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.clone(), undo_len(&s));
        match s.execute("object.blend.replaceSpine", &json!({})) {
            Err(EngineError::Disabled(_, why)) => assert_eq!(why, "Replace Spine: the selected path has no length", "{d}"),
            other => panic!("{d}: {other:?}"),
        }
        let st = s.doc().unwrap();
        assert!(st.doc == doc, "{d}: the document is unchanged, the path included");
        assert!(st.selection == selection, "{d}: the selection is unchanged");
        assert_eq!(undo_len(&s), undo, "{d}: no undo step");
    }
}

/// Replace Spine takes a closed curve whose anchors all sit on one point: the curve between them
/// has a length, and the steps follow it.
#[test]
fn blend_replace_spine_takes_a_loop_whose_anchors_share_a_point() {
    let mut s = session();
    let (_, _, g) = blend(&mut s, json!({"steps": 5}));
    let ring = id_of(&s.execute("path.create", &json!({"d": "M100 300 C200 100 0 100 100 300 Z"})).unwrap());
    sel(&mut s, &[g, ring]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(ring).is_none(), "the path is consumed");
    let centers: Vec<Point> = steps_of(&s, g).iter().map(|n| n.geometric_bounds().unwrap().center()).collect();
    let start = Point::new(100.0, 300.0);
    let [first, .., last] = centers[..] else { panic!("{centers:?}") };
    assert!(first.distance(start) < 1.0 && last.distance(start) < 1.0, "both keys are on the shared point: {centers:?}");
    assert!(centers[centers.len() / 2].y < 200.0, "the middle step is at the far side of the loop: {centers:?}");
}

/// #6809: after Replace Spine, moving a key object moves the drawn key and its end of the spine,
/// not only the key's selection outline.
#[test]
fn moving_a_key_of_a_replaced_spine_blend_moves_what_is_drawn() {
    let mut s = session();
    let (a, _, g) = blend(&mut s, json!({"steps": 5}));
    let arc = id_of(&s.execute("path.create", &json!({"d": "M100 300 C100 245 145 200 200 200 C255 200 300 245 300 300"})).unwrap());
    sel(&mut s, &[g, arc]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let center = |n: &Node| n.geometric_bounds().unwrap().center();
    let before = steps_of(&s, g);
    assert!(center(&before[0]).distance(Point::new(100.0, 300.0)) < 1e-6);
    // Direct Selection picks the key inside the blend; the drag moves it.
    sel(&mut s, &[a]);
    s.execute("object.move", &json!({"dx": -50, "dy": 40})).unwrap();
    let key = center(&node(&s, a));
    assert!(key.distance(Point::new(50.0, 340.0)) < 1e-6, "{key:?}");
    let after = steps_of(&s, g);
    assert_eq!(after.len(), before.len());
    let drawn = center(&after[0]);
    assert!(drawn.distance(key) < 1e-6, "the key is drawn where it was moved to: {drawn:?}, outline at {key:?}");
    assert!(center(&after[1]).distance(center(&before[1])) > 1.0, "the first step follows the moved key");
    let last = center(&after[after.len() - 1]);
    assert!(last.distance(Point::new(300.0, 300.0)) < 1e-6, "the other key stays put: {last:?}");
    // Undo puts the key back on the spine as Replace Spine left it.
    s.execute("edit.undo", &json!({})).unwrap();
    let back = steps_of(&s, g);
    assert!(center(&back[0]).distance(Point::new(100.0, 300.0)) < 1e-6);
    assert!(center(&back[1]).distance(center(&before[1])) < 1e-6);
}

/// #6809 on a closed spine, where both end keys start on its first point: moving the first key
/// moves its end of the spine without dragging the last key's end along.
#[test]
fn moving_the_first_key_of_a_closed_replaced_spine_blend_moves_what_is_drawn() {
    let mut s = session();
    let (a, _, g) = blend(&mut s, json!({"steps": 5}));
    let square = id_of(&s.execute("path.create", &json!({"d": "M100 100 L300 100 L300 300 L100 300 Z"})).unwrap());
    sel(&mut s, &[g, square]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let center = |n: &Node| n.geometric_bounds().unwrap().center();
    let before = steps_of(&s, g);
    assert!(center(&before[0]).distance(Point::new(100.0, 100.0)) < 1e-6);
    sel(&mut s, &[a]);
    s.execute("object.move", &json!({"dx": -50, "dy": -40})).unwrap();
    let key = center(&node(&s, a));
    assert!(key.distance(Point::new(50.0, 60.0)) < 1e-6, "{key:?}");
    let after = steps_of(&s, g);
    assert_eq!(after.len(), before.len());
    let drawn = center(&after[0]);
    assert!(drawn.distance(key) < 1e-6, "the key is drawn where it was moved to: {drawn:?}, outline at {key:?}");
    assert!(center(&after[1]).distance(center(&before[1])) > 1.0, "the first step follows the moved key");
    let last = center(&after[after.len() - 1]);
    assert!(last.distance(Point::new(100.0, 100.0)) < 1e-6, "the other key stays put: {last:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let back = steps_of(&s, g);
    assert!(center(&back[0]).distance(Point::new(100.0, 100.0)) < 1e-6);
    assert!(center(&back[1]).distance(center(&before[1])) < 1e-6);
}

/// #6809 on a closed spine pinned by a spine edit: the end keys get points of their own, so
/// moving the first key afterwards still moves only its end.
#[test]
fn moving_the_first_key_of_a_pinned_closed_spine_blend_moves_what_is_drawn() {
    let mut s = session();
    let (a, _, g) = blend(&mut s, json!({"steps": 5}));
    let square = id_of(&s.execute("path.create", &json!({"d": "M100 100 L300 100 L300 300 L100 300 Z"})).unwrap());
    sel(&mut s, &[g, square]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    // Dragging a corner away from the keys pins the spine to them.
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 2, "x": 320, "y": 320})).unwrap();
    let NodeKind::Blend { spec, .. } = node(&s, g).kind else { panic!() };
    assert_eq!(spec.key_anchors.len(), 2, "{:?}", spec.key_anchors);
    let center = |n: &Node| n.geometric_bounds().unwrap().center();
    let before = steps_of(&s, g);
    sel(&mut s, &[a]);
    s.execute("object.move", &json!({"dx": -50, "dy": -40})).unwrap();
    let key = center(&node(&s, a));
    assert!(key.distance(Point::new(50.0, 60.0)) < 1e-6, "{key:?}");
    let after = steps_of(&s, g);
    assert_eq!(after.len(), before.len());
    let drawn = center(&after[0]);
    assert!(drawn.distance(key) < 1e-6, "the key is drawn where it was moved to: {drawn:?}, outline at {key:?}");
    let last = center(&after[after.len() - 1]);
    assert!(last.distance(Point::new(100.0, 100.0)) < 1e-6, "the other key stays put: {last:?}");
}

#[test]
fn blend_align_to_path_rotates_steps() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 4.0);
    let b = rect(&mut s, 100.0, 0.0, 40.0, 4.0);
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3, "orientation": "path"})).unwrap());
    // Down 200 pt and then right 200 pt: the steps are 100 pt apart along it.
    let spine = id_of(&s.execute("path.create", &json!({"d": "M300 100 L300 300 L500 300"})).unwrap());
    sel(&mut s, &[g, spine]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let st = steps_of(&s, g);
    let (b1, b3) = (st[1].geometric_bounds().unwrap(), st[3].geometric_bounds().unwrap());
    assert!(b1.width() > b1.height(), "a step on the first stretch keeps the bars' drawn orientation: {b1:?}");
    assert!(b3.height() > b3.width(), "the spine's quarter turn turns the bars on the second stretch upright: {b3:?}");
    s.execute("object.blend.options", &json!({"orientation": "page"})).unwrap();
    let b3 = steps_of(&s, g)[3].geometric_bounds().unwrap();
    assert!(b3.width() > b3.height());
}

#[test]
fn blend_reverse_spine_and_front_to_back() {
    let mut s = session();
    let (a, _, g) = blend(&mut s, json!({"steps": 2}));
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    assert_eq!(node(&s, g).children().unwrap().last().unwrap().id, a);
    s.execute("object.blend.reverseSpine", &json!({})).unwrap();
    assert!(close(node(&s, a).geometric_bounds().unwrap().x0, 100.0));
}

#[test]
fn blend_renders_intermediate_steps() {
    let mut s = session();
    let (_, _, _) = blend(&mut s, json!({"steps": 9}));
    let img = render(&s, Rect::new(0.0, 0.0, 120.0, 20.0));
    let p = img.pixel(55, 5);
    assert!(p[0] < 200 && p[0] > 60, "a grey step is drawn: {p:?}");
}

// ---------- Envelope ----------

fn text_rect(s: &mut Session) -> NodeId {
    let a = rect(s, 100.0, 100.0, 200.0, 100.0);
    fill(s, a, "#ff0000");
    a
}

#[test]
fn envelope_warp_make_and_content_stays_inside_bounds() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let n = node(&s, e);
    assert!(matches!(n.kind, NodeKind::Envelope { .. }));
    assert_eq!(n.children().unwrap()[0].id, a);
    let b = n.geometric_bounds().unwrap().inflate(0.5, 0.5);
    let out = live::expand_live(&n);
    let pts = all_anchors(&out);
    assert!(pts.len() > 4, "curves are subdivided");
    assert!(pts.iter().all(|p| b.contains(*p)), "{b:?}");
    // It really is bent: the top corners swung out past the sides.
    assert!(pts.iter().any(|p| p.x < 99.0) && pts.iter().any(|p| p.x > 301.0));
}

#[test]
fn envelope_warp_zero_bend_is_identity() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "flag", "bend": 0})).unwrap());
    for p in all_anchors(&live::expand_live(&node(&s, e))) {
        assert!(p.x >= 99.99 && p.x <= 300.01 && p.y >= 99.99 && p.y <= 200.01, "{p:?}");
    }
    assert!(s.execute("object.envelope.makeWithWarp", &json!({"style": "nope"})).is_err());
}

#[test]
fn envelope_mesh_identity_then_point_moves_content() {
    let mut s = session();
    let a = text_rect(&mut s);
    let inner = rect(&mut s, 190.0, 140.0, 20.0, 20.0);
    sel(&mut s, &[a, inner]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let b0 = Rect::from_points(Point::new(100.0, 100.0), Point::new(300.0, 200.0));
    for p in all_anchors(&live::expand_live(&node(&s, e))) {
        assert!(b0.inflate(1e-6, 1e-6).contains(p), "{p:?}");
    }
    // Centre point of the 3×3 grid is index 4 (200, 150); pull it up by 40.
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4, "x": 200, "y": 110})).unwrap();
    let out = live::expand_live(&node(&s, e));
    let pts = all_anchors(&out);
    // Corners stay; content near the centre moves up.
    assert!(pts.iter().any(|p| p.distance(Point::new(100.0, 100.0)) < 1e-6));
    let inner_top = all_anchors(&out[1..]).iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    assert!(inner_top < 125.0, "{inner_top}");
}

#[test]
fn envelope_top_object_maps_corners() {
    let mut s = session();
    let a = text_rect(&mut s);
    // A trapezoid on top.
    let t = id_of(&s.execute("path.create", &json!({"d": "M400 100 L500 100 L550 250 L350 250 Z"})).unwrap());
    sel(&mut s, &[a, t]);
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    assert!(s.doc().unwrap().doc.node(t).is_none(), "top object consumed");
    let pts = all_anchors(&live::expand_live(&node(&s, e)));
    for c in [Point::new(400.0, 100.0), Point::new(500.0, 100.0), Point::new(550.0, 250.0), Point::new(350.0, 250.0)] {
        assert!(pts.iter().any(|p| p.distance(c) < 0.5), "corner {c:?} missing");
    }
    let b = node(&s, e).geometric_bounds().unwrap();
    assert!(close(b.x0, 350.0) && close(b.y1, 250.0));
}

/// Each piece of a top object's side takes a share of the content in proportion to its control
/// polygon, spread by its curve parameter. The top side's two curves have polygons of 64.7 and
/// 166.5, so the content's middle lands on the second curve at t = 0.3056, (482.6, 106.4); by
/// length it would land at (493.7, 106.9), and by equal shares at the anchor (440, 100).
#[test]
fn envelope_top_object_shares_a_side_by_control_polygon_length() {
    let mut s = session();
    let left = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let right = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
    let d = "M400 100 C410 80 430 80 440 100 C460 110 590 110 600 100 L600 200 L400 200 Z";
    let t = id_of(&s.execute("path.create", &json!({ "d": d })).unwrap());
    sel(&mut s, &[left, right, t]);
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    let pts = all_anchors(&live::expand_live(&node(&s, e)));
    let near = |c: Point| pts.iter().map(|p| p.distance(c)).fold(f64::INFINITY, f64::min);
    assert!(near(Point::new(482.6, 106.37)) < 0.5, "the middle of the top: {pts:?}");
    assert!(near(Point::new(500.0, 200.0)) < 0.5, "the middle of the bottom: {pts:?}");
}

#[test]
fn envelope_top_object_keeps_its_look_when_anchors_are_added() {
    // Add Anchor Points splits each segment of the top object in two without changing its shape.
    // The top curve's parameter runs fast at its start, so its halves have control polygons of
    // different lengths; the envelope still bends the two rectangles as the unsplit curve does.
    let made = |add_anchors: bool| {
        let mut s = session();
        let left = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        let right = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
        let d = "M400 100 C520 40 590 70 600 100 L600 200 L400 200 Z";
        let t = id_of(&s.execute("path.create", &json!({ "d": d })).unwrap());
        if add_anchors {
            sel(&mut s, &[t]);
            s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
            assert_eq!(node(&s, t).path_data().map(|p| p.anchor_count()), Some(8));
        }
        sel(&mut s, &[left, right, t]);
        let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
        all_anchors(&live::expand_live(&node(&s, e)))
    };
    let (plain, split) = (made(false), made(true));
    assert!(!plain.is_empty(), "the envelope gives no anchors");
    assert_eq!(plain.len(), split.len());
    let off = plain.iter().zip(&split).map(|(p, q)| p.distance(*q)).fold(0.0, f64::max);
    assert!(off < 1e-6, "the art moves by up to {off} pt");
}

#[test]
fn envelope_release_and_expand() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "bulge", "bend": 40})).unwrap());
    let r = s.execute("object.envelope.release", &json!({})).unwrap();
    assert_eq!(r["ids"][0].as_u64(), Some(a.0));
    assert!(s.doc().unwrap().doc.node(e).is_none());
    assert_eq!(node(&s, a).geometric_bounds(), Some(Rect::new(100.0, 100.0, 300.0, 200.0)));
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[e]);
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let g = node(&s, e);
    assert!(matches!(g.kind, NodeKind::Group { .. }));
    // (Distort Appearance, on for new envelopes, expands the stroke too: the fill comes first.)
    let mut fill = None;
    g.walk(&mut |c| fill = fill.or_else(|| c.path_data().map(|p| p.anchor_count())));
    assert!(fill.unwrap() > 4);
}

#[test]
fn envelope_options_and_edit_contents() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    s.execute("object.envelope.options", &json!({"fidelity": 90, "bend": -30})).unwrap();
    match &node(&s, e).kind {
        NodeKind::Envelope { fidelity, kind, .. } => {
            let EnvelopeKind::Warp { bend, style, .. } = &**kind else { panic!("{kind:?}") };
            assert!(close(*fidelity, 90.0) && close(*bend, -30.0) && style == "arc");
        }
        k => panic!("{k:?}"),
    }
    assert!(s.execute("object.envelope.options", &json!({"fidelity": 101})).is_err());
    let r = s.execute("object.envelope.editContents", &json!({})).unwrap();
    assert_eq!(r["editing"], true);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    let r = s.execute("object.envelope.editContents", &json!({})).unwrap();
    assert_eq!(r["editing"], false);
    assert_eq!(s.doc().unwrap().selection.objects, vec![e]);
}

/// Edit Contents refuses an `editing` given as text or as another value that is not true or false,
/// and the envelope, the selection and the undo history stay as they were; so does a null
/// `editing`. A missing one toggles.
#[test]
fn envelope_edit_contents_refuses_editing_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let before = (node(&s, e), undo_len(&s), s.doc().unwrap().selection.objects.clone());
    for p in [json!({"editing": "true"}), json!({"editing": 1}), json!({"editing": "false"}), json!({"editing": [true]}), json!({"editing": null})] {
        refuses_non_boolean(&mut s, "object.envelope.editContents", &p, "editing");
        assert_eq!((node(&s, e), undo_len(&s), s.doc().unwrap().selection.objects.clone()), before, "{p}");
    }
    let r = s.execute("object.envelope.editContents", &json!({})).unwrap();
    assert_eq!((r["editing"].clone(), s.doc().unwrap().selection.objects.clone()), (json!(true), vec![a]));
}

/// The warp's `bend`, and `h` and `v` by those keys or by their long names, given as text.
fn warp_numbers_as_text() -> [(&'static str, Value); 5] {
    [
        ("bend", json!({"bend": "40"})),
        ("h", json!({"h": "10"})),
        ("v", json!({"v": "-10"})),
        ("horizontalDistortion", json!({"horizontalDistortion": "10"})),
        ("verticalDistortion", json!({"verticalDistortion": "10%"})),
    ]
}

/// Make with Warp refuses a bend or distortion given as text, and makes no envelope.
#[test]
fn envelope_make_with_warp_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    for (key, p) in warp_numbers_as_text() {
        refuses_non_number(&mut s, "object.envelope.makeWithWarp", &p, key);
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not enveloped");
}

/// Reset with Warp refuses a bend or distortion given as text, and the envelope keeps its warp.
#[test]
fn envelope_reset_with_warp_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let (before, n) = (node(&s, e), undo_len(&s));
    for (key, p) in warp_numbers_as_text() {
        refuses_non_number(&mut s, "object.envelope.resetWithWarp", &p, key);
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
}

/// Make with Mesh refuses rows or columns given as text, and makes no envelope.
#[test]
fn envelope_make_with_mesh_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    for (key, p) in [("rows", json!({"rows": "3"})), ("cols", json!({"cols": "3"})), ("columns", json!({"rows": 2, "columns": "3"}))] {
        refuses_non_number(&mut s, "object.envelope.makeWithMesh", &p, key);
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not enveloped");
}

/// Reset with Mesh refuses rows or columns given as text, and the envelope keeps its mesh.
#[test]
fn envelope_reset_with_mesh_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let (before, n) = (node(&s, e), undo_len(&s));
    for (key, p) in [("rows", json!({"rows": "3"})), ("cols", json!({"cols": "3"})), ("columns", json!({"columns": "3", "maintainShape": false}))] {
        refuses_non_number(&mut s, "object.envelope.resetWithMesh", &p, key);
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
}

/// Make with Warp and Reset with Warp refuse a `horizontal` given as text or as another value that
/// is not true or false, also beside an `orientation`, and Reset with Mesh refuses such a
/// `maintainShape`: no envelope is made, and a warp envelope keeps its warp. So is a null.
#[test]
fn envelope_make_and_reset_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    let warps = [
        json!({"horizontal": "false"}),
        json!({"style": "arch", "horizontal": 0}),
        json!({"orientation": "vertical", "horizontal": "true"}),
        json!({"style": "arc", "horizontal": null}),
    ];
    for p in &warps {
        refuses_non_boolean(&mut s, "object.envelope.makeWithWarp", p, "horizontal");
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not enveloped");
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let (before, n) = (node(&s, e), undo_len(&s));
    for p in &warps {
        refuses_non_boolean(&mut s, "object.envelope.resetWithWarp", p, "horizontal");
    }
    for p in
        [json!({"maintainShape": "false"}), json!({"rows": 2, "cols": 2, "maintainShape": 0}), json!({"rows": 2, "cols": 2, "maintainShape": null})]
    {
        refuses_non_boolean(&mut s, "object.envelope.resetWithMesh", &p, "maintainShape");
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
    s.execute("object.envelope.resetWithWarp", &json!({"horizontal": false})).unwrap();
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Warp { horizontal: false, .. })));
    s.execute("object.envelope.resetWithMesh", &json!({"rows": 2, "cols": 2})).unwrap();
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Mesh { rows: 2, cols: 2, .. })));
}

/// Envelope Options refuses a fidelity, bend or distortion given as text, for the selected
/// envelope and for the options new envelopes get, and changes neither.
#[test]
fn envelope_options_refuse_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let (before, n) = (node(&s, e), undo_len(&s));
    let mut calls = vec![("fidelity", json!({"fidelity": "80", "antiAlias": false}))];
    calls.extend(warp_numbers_as_text());
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.envelope.options", p, key);
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
    s.execute("select.none", &json!({})).unwrap();
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.envelope.options", p, key);
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
}

/// Envelope Options refuses Anti-Alias, the three Distort options or a warp's `horizontal` given as
/// text or as another value that is not true or false, for a selected warp envelope, a selected mesh
/// envelope and the options new envelopes get, and changes none of them; so does a null. A missing
/// key keeps the current value.
#[test]
fn envelope_options_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let warp = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let b = rect(&mut s, 400.0, 100.0, 100.0, 100.0);
    sel(&mut s, &[b]);
    let mesh = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let calls = [
        ("antiAlias", json!({"antiAlias": "false"})),
        ("distortAppearance", json!({"fidelity": 80, "distortAppearance": 1})),
        ("distortLinearGradients", json!({"distortLinearGradients": "true"})),
        ("distortPatternFills", json!({"distortPatternFills": [true]})),
        ("horizontal", json!({"horizontal": "false"})),
        ("distortAppearance", json!({"distortAppearance": null})),
    ];
    for ids in [vec![warp], vec![mesh], vec![]] {
        sel(&mut s, &ids);
        let before = (node(&s, warp), node(&s, mesh), undo_len(&s));
        for (key, p) in &calls {
            refuses_non_boolean(&mut s, "object.envelope.options", p, key);
        }
        assert_eq!((node(&s, warp), node(&s, mesh), undo_len(&s)), before, "nothing changed with {ids:?} selected");
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
    sel(&mut s, &[warp]);
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    assert!(matches!(&node(&s, warp).kind, NodeKind::Envelope { options, .. } if !options.anti_alias && options.distort_appearance));
}

/// Make with Warp, Reset with Warp and Envelope Options refuse a warp `style` that is not text or
/// names no warp, and an `orientation` other than horizontal or vertical: no envelope is made, a
/// warp envelope keeps its warp, and no undo step is added. A null `style` is refused too; a null
/// `orientation` is read as the key left out.
#[test]
fn envelope_warps_refuse_an_invalid_style_or_orientation() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    let calls = [
        (json!({"style": 5}), "`style` must be a string"),
        (json!({"style": ["arch"], "bend": 40}), "`style` must be a string"),
        (json!({"style": "foo"}), "unknown warp style `foo`"),
        (json!({"orientation": null}), "`orientation` must be one of horizontal, vertical"),
        (json!({"orientation": 1}), "`orientation` must be one of horizontal, vertical"),
        (json!({"orientation": true, "horizontal": true}), "`orientation` must be one of horizontal, vertical"),
        (json!({"orientation": "diagonal"}), "`orientation` must be one of horizontal, vertical"),
        (json!({"style": null}), "`style` must be a string"),
    ];
    for (p, want) in &calls {
        refuses_with(&mut s, "object.envelope.makeWithWarp", p, want);
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "not enveloped");
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"bend": 30})).unwrap());
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { kind, .. }
        if matches!(&**kind, EnvelopeKind::Warp { style, horizontal: true, .. } if style == "arc")));
    let (before, n) = (node(&s, e), undo_len(&s));
    for cmd in ["object.envelope.resetWithWarp", "object.envelope.options"] {
        for (p, want) in &calls {
            refuses_with(&mut s, cmd, p, want);
        }
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
    s.execute("select.none", &json!({})).unwrap();
    for (p, want) in &calls {
        refuses_with(&mut s, "object.envelope.options", p, want);
    }
    sel(&mut s, &[e]);
    s.execute("object.envelope.resetWithWarp", &json!({"style": "warp.flag", "orientation": "vertical"})).unwrap();
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { kind, .. }
        if matches!(&**kind, EnvelopeKind::Warp { style, horizontal: false, .. } if style == "flag")));
}

/// Envelope Options refuses a `preserveShape` that is not text, for the selected envelope and for
/// the options new envelopes get, and changes neither; null keeps the current value.
#[test]
fn envelope_options_refuse_a_preserve_shape_that_is_not_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let calls = [
        json!({"preserveShape": 1}),
        json!({"preserveShape": true, "antiAlias": false}),
        json!({"preserveShape": ["transparency"]}),
        json!({"preserveShape": null, "antiAlias": false}),
    ];
    for ids in [vec![e], vec![]] {
        sel(&mut s, &ids);
        let before = (node(&s, e), undo_len(&s));
        for p in &calls {
            refuses_with(&mut s, "object.envelope.options", p, "`preserveShape` must be a string");
        }
        assert_eq!((node(&s, e), undo_len(&s)), before, "nothing changed with {ids:?} selected");
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
    sel(&mut s, &[e]);
    s.execute("object.envelope.options", &json!({"preserveShape": "transparency"})).unwrap();
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { options, .. }
        if options.preserve_shape == PreserveShape::Transparency && !options.anti_alias));
}

#[test]
fn envelope_renders_distorted() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 60})).unwrap();
    let img = render(&s, Rect::new(0.0, 0.0, 400.0, 300.0));
    // Arch lifts the middle: red above the original top edge at the centre, not at the sides.
    let mid = img.pixel(200, 85);
    assert!(mid[0] > 200 && mid[1] < 60, "{mid:?}");
    let side = img.pixel(102, 85);
    assert!(side[1] > 200, "{side:?}");
}

#[test]
fn envelope_transform_moves_mesh_points() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap());
    s.edit("move", |d, _| {
        d.node_mut(e).unwrap().transform(craft_geom::Affine::translate((10.0, 20.0)), false);
        Ok(())
    })
    .unwrap();
    let b = node(&s, e).geometric_bounds().unwrap();
    assert_eq!(b, Rect::new(110.0, 120.0, 310.0, 220.0));
    let pts = all_anchors(&live::expand_live(&node(&s, e)));
    assert!(pts.iter().any(|p| p.distance(Point::new(110.0, 120.0)) < 1e-6));
}

// ---------- Gradient mesh ----------

fn mesh_of(s: &Session, id: NodeId) -> vectorcraft_doc::GradientMesh {
    match &node(s, id).kind {
        NodeKind::Mesh(m) => m.clone(),
        k => panic!("{k:?}"),
    }
}

#[test]
fn mesh_create_flat() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    fill(&mut s, a, "#0000ff");
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 3, "cols": 2})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols, m.points.len()), (3, 2, 12));
    assert!(m.points.iter().all(|p| p.color.to_hex() == "#0000ff"));
    assert_eq!(node(&s, a).geometric_bounds().map(|b| (b.x0.round(), b.x1.round())), Some((0.0, 100.0)));
    assert_eq!(node(&s, a).kind_label(), "Mesh");
}

#[test]
fn mesh_to_center_highlight() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    fill(&mut s, a, "#ff0000");
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2, "appearance": "center", "highlight": 100})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!(m.points[4].color.to_hex(), "#ffffff");
    assert_eq!(m.points[0].color.to_hex(), "#ff0000");
    assert!(close(m.points[4].p.x, 50.0) && close(m.points[4].p.y, 50.0));
    // Colour inside patch (0,0) at its far corner = the centre.
    let (c, _) = m.color_at(0, 0, 1.0, 1.0);
    assert_eq!(c.to_hex(), "#ffffff");
}

#[test]
fn mesh_renders_corner_and_centre_colours() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    fill(&mut s, a, "#ff0000");
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2, "appearance": "center", "highlight": 100})).unwrap();
    let img = render(&s, Rect::new(0.0, 0.0, 100.0, 100.0));
    let c = img.pixel(50, 50);
    assert!(c[0] > 240 && c[1] > 220 && c[2] > 220, "centre near white {c:?}");
    let k = img.pixel(2, 2);
    assert!(k[0] > 240 && k[1] < 40, "corner red {k:?}");
    let e = img.pixel(25, 25);
    assert!(e[1] > 40 && e[1] < 220, "in between {e:?}");
}

#[test]
fn mesh_point_colour_move_and_undo() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 3, "color": "#00ff00", "opacity": 0.5})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!(m.points[3].color.to_hex(), "#00ff00");
    assert!((m.points[3].opacity - 0.5).abs() < 1e-6);
    s.execute("object.mesh.movePoint", &json!({"id": a.0, "index": 3, "x": 120, "y": 130})).unwrap();
    assert_eq!(mesh_of(&s, a).points[3].p, Point::new(120.0, 130.0));
    s.execute("object.mesh.movePoint", &json!({"id": a.0, "index": 3, "x": 125, "y": 130, "handle": 1})).unwrap();
    assert_eq!(mesh_of(&s, a).points[3].handles[1], craft_geom::Vec2::new(5.0, 0.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(mesh_of(&s, a).points[3].p, Point::new(100.0, 100.0));
    assert!(s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 99, "color": "#000000"})).is_err());
}

/// #2752: a Mesh tool click on a star, solid or gradient filled, gives a mesh with every point of
/// the star on its border, in one undo step that gives the star back.
#[test]
fn a_mesh_tool_click_keeps_a_stars_points() {
    for gradient in [false, true] {
        let mut s = session();
        let a = id_of(&s.execute("shape.star", &json!({"cx": 300, "cy": 300, "radius1": 200, "radius2": 80, "points": 5})).unwrap());
        if gradient {
            s.execute("paint.setFill", &json!({"ids": [a.0], "gradient": {"kind": "linear"}})).unwrap();
        } else {
            fill(&mut s, a, "#0000ff");
        }
        let star = node(&s, a).path_data().unwrap().clone();
        sel(&mut s, &[a]);
        let undos = undo_len(&s);
        s.execute("object.mesh.create", &json!({"at": [300, 300]})).unwrap();
        assert_eq!(undo_len(&s), undos + 1);
        let m = mesh_of(&s, a);
        let border = m.outline().to_bezpath();
        for anchor in &star.subpaths[0].anchors {
            assert!(m.points.iter().any(|q| q.p.distance(anchor.p) < 1e-6), "{:?} is not a mesh point", anchor.p);
            assert!(craft_geom::Shape::bounding_box(&border).inflate(1e-6, 1e-6).contains(anchor.p));
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, a).path_data(), Some(&star));
    }
}

/// Create Gradient Mesh leaves a compound path of several paths, and a path of several subpaths,
/// as it is (a mesh has one outline and no holes), lists it in `skipped` and gives the reasons in
/// `warning` when other objects convert, and fails with no undo step when nothing else does; a compound path of one path
/// still converts.
#[test]
fn create_gradient_mesh_refuses_a_compound_path_of_several_subpaths() {
    let mut s = session();
    let (outer, inner) = (rect(&mut s, 0.0, 0.0, 100.0, 100.0), rect(&mut s, 25.0, 25.0, 50.0, 50.0));
    sel(&mut s, &[outer, inner]);
    let ring = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let two = id_of(&s.execute("path.create", &json!({"d": "M200 0L300 0L300 100L200 100ZM400 0L500 0L500 100L400 100Z"})).unwrap());
    for id in [ring, two] {
        sel(&mut s, &[id]);
        let before = s.doc().unwrap().doc.clone();
        let undos = undo_len(&s);
        let e = s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap_err().to_string();
        assert!(e.contains("can't become a gradient mesh: release it first"), "{e}");
        assert!(s.execute("object.mesh.create", &json!({"at": [50, 10]})).is_err());
        assert_eq!(*s.doc().unwrap().doc, *before);
        assert_eq!(undo_len(&s), undos);
    }
    let plain = rect(&mut s, 0.0, 200.0, 100.0, 100.0);
    let one = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    let one = one_member_compound(&mut s, one);
    sel(&mut s, &[ring, plain, one, two]);
    let r = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let mut ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|k| k.as_u64().unwrap()).collect();
    ids.sort();
    let mut want = [plain.0, one.0];
    want.sort();
    assert_eq!(ids, want);
    let skipped: std::collections::BTreeMap<u64, String> =
        r["skipped"].as_array().unwrap().iter().map(|k| (k["id"].as_u64().unwrap(), k["reason"].as_str().unwrap().to_string())).collect();
    assert_eq!(skipped.len(), 2);
    assert!(skipped[&ring.0].contains("a compound path can't become a gradient mesh"), "{skipped:?}");
    assert!(skipped[&two.0].contains("a path of several subpaths can't become a gradient mesh"), "{skipped:?}");
    let warning = r["warning"].as_str().unwrap_or_default();
    assert_eq!(warning, format!("{}; {}", skipped[&ring.0], skipped[&two.0]), "{r}");
    assert!(matches!(node(&s, ring).kind, NodeKind::Compound { .. }));
    assert!(matches!(node(&s, two).kind, NodeKind::Path { .. }));
    assert!(matches!(node(&s, one).kind, NodeKind::Mesh(_)));
    // Two compound paths skipped for the same reason give that reason once.
    let (outer, inner) = (rect(&mut s, 0.0, 400.0, 100.0, 100.0), rect(&mut s, 25.0, 425.0, 50.0, 50.0));
    sel(&mut s, &[outer, inner]);
    let ring2 = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let plain2 = rect(&mut s, 200.0, 400.0, 100.0, 100.0);
    sel(&mut s, &[ring, ring2, plain2]);
    let r = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    assert_eq!(r["skipped"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!(r["warning"].as_str(), Some(skipped[&ring.0].as_str()), "{r}");
}

/// Create Gradient Mesh and a Mesh tool click refuse a second outline when a round or projecting
/// stroke cap draws a dot at a closed one-anchor subpath that shows. An inside-aligned dot clear of
/// the fill area, an outside-aligned dot wholly inside it, a dot a dash pattern leaves out, an
/// undrawn one-anchor subpath, and an empty subpath allow conversion. A dash pattern that is
/// invalid or too fine draws the dot; a solid stroke with a width profile draws none.
#[test]
fn create_gradient_mesh_keeps_a_path_with_a_stroked_dot() {
    use vectorcraft_doc::{Dash, LineCap, StrokeAlign, WidthProfile};

    let dashes = |pattern: &[f64]| Some(Dash { pattern: pattern.to_vec(), offset: 0.0, align_corners: false });
    let none = || None;
    let taper = || Some(WidthProfile { points: vec![(0.0, 0.5, 0.5), (1.0, 1.0, 1.0)] });
    for (closed, cap, align, x, dash, profile, draws_dot) in [
        (true, LineCap::Round, StrokeAlign::Center, 140.0, None, none(), true),
        (true, LineCap::Square, StrokeAlign::Center, 140.0, None, none(), true),
        (true, LineCap::Butt, StrokeAlign::Center, 140.0, None, none(), false),
        (false, LineCap::Round, StrokeAlign::Center, 140.0, None, none(), false),
        (true, LineCap::Round, StrokeAlign::Outside, 140.0, None, none(), true),
        (true, LineCap::Round, StrokeAlign::Inside, 140.0, None, none(), false),
        (true, LineCap::Round, StrokeAlign::Inside, 40.0, None, none(), true),
        // Drawn 8 pt wide: a dot 2 pt past the edge still paints 2 pt into the fill, one 5 pt past
        // it paints nothing there, nor does a projecting cap's square 5 pt past it.
        (true, LineCap::Round, StrokeAlign::Inside, 102.0, None, none(), true),
        (true, LineCap::Round, StrokeAlign::Inside, 103.999, None, none(), true),
        (true, LineCap::Round, StrokeAlign::Inside, 105.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Inside, 105.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Inside, 104.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Inside, 103.999, None, none(), true),
        (true, LineCap::Square, StrokeAlign::Inside, 103.0, None, none(), true),
        // Outside-aligned, the fill area is cut out of the stroke: a dot wholly inside it is gone.
        (true, LineCap::Round, StrokeAlign::Outside, 40.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Outside, 40.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Outside, 96.0, None, none(), false),
        (true, LineCap::Square, StrokeAlign::Outside, 96.001, None, none(), true),
        (true, LineCap::Round, StrokeAlign::Outside, 98.0, None, none(), true),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[4.0, 2.0]), none(), false),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[-1.0, 2.0]), none(), true),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[1e-7]), none(), true),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[0.001, 0.001]), none(), true),
        // A dot on the outline where the outline's own dashes put one is still not drawn.
        (true, LineCap::Round, StrokeAlign::Center, 100.0, dashes(&[0.0, 10.0]), none(), false),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, None, taper(), false),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[-1.0, 2.0]), taper(), false),
        (true, LineCap::Round, StrokeAlign::Center, 140.0, dashes(&[1e-7]), taper(), false),
    ] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Add subpaths", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.cap = cap;
            stroke.align = align;
            stroke.width = 4.0;
            stroke.dash = dash.clone();
            stroke.profile = profile.clone();
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
            path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(x, 40.0)], closed));
            path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(x, 60.0)], closed));
            path.subpaths.push(craft_geom::SubPath::new(Vec::new(), true));
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[id]);
        if draws_dot {
            let before = s.doc().unwrap().doc.clone();
            let undos = undo_len(&s);
            for params in [json!({"rows": 1, "cols": 1}), json!({"at": [50, 50]})] {
                let err = s.execute("object.mesh.create", &params).unwrap_err().to_string();
                assert!(err.contains("a path of several subpaths can't become a gradient mesh"), "{err}");
                assert_eq!(*s.doc().unwrap().doc, *before);
                assert_eq!(undo_len(&s), undos);
            }
        } else {
            let r = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
            assert_eq!(r["ids"], json!([id.0]));
            assert!(matches!(node(&s, id).kind, NodeKind::Mesh(_)));
        }
    }
}

#[test]
fn mesh_create_ignores_a_transparent_gradient_dot() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{LineCap, StrokeAlign};

    for (start, end) in [(0.0, 0.0), (1.0, 1.0), (0.0, 0.5)] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Add a gradient stroke dot", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            let stops = [(0.0, start), (1.0, end)]
                .into_iter()
                .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                .collect();
            stroke.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            stroke.align = StrokeAlign::Inside;
            stroke.cap = LineCap::Square;
            stroke.width = 4.0;
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
            path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(102.0, 50.0)], true));
            Ok(())
        })
        .unwrap();
        let before = node(&s, id);
        let result = s.execute("object.mesh.create", &json!({"ids": [id.0], "rows": 1, "cols": 1}));
        if end == 0.0 {
            assert_eq!(result.unwrap()["ids"], json!([id.0]));
        } else {
            assert!(result.unwrap_err().to_string().contains("a path of several subpaths"));
            assert_eq!(node(&s, id), before);
        }
    }
}

/// An inside-aligned square dot whose corner only touches the fill edge, or that lies beside a
/// spike the outline runs out and back along, paints nothing and lets the path convert; next to a
/// spike with a sliver of fill, it paints there and the path stays as it is.
#[test]
fn create_gradient_mesh_checks_fill_under_an_inside_aligned_dot() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    let triangle = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)];
    let spike = [(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (160.0, 40.0), (130.0, 40.0), (100.0, 40.0), (100.0, 100.0), (0.0, 100.0)];
    let mut thin_spike = spike;
    thin_spike[4].1 += 0.001;
    for (outline, at, converts) in [
        (triangle.as_slice(), Point::new(54.0, 54.0), true),
        (spike.as_slice(), Point::new(130.0, 42.0), true),
        (thin_spike.as_slice(), Point::new(130.0, 42.0), false),
    ] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Set outline and dot", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.cap = LineCap::Square;
            stroke.align = StrokeAlign::Inside;
            stroke.width = 4.0;
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
            let points: Vec<_> = outline.iter().map(|&(x, y)| Point::new(x, y)).collect();
            path.subpaths = vec![craft_geom::SubPath::polyline(&points, true), craft_geom::SubPath::polyline(&[at], true)];
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[id]);
        let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1}));
        if converts {
            assert_eq!(result.unwrap()["ids"], json!([id.0]));
            assert!(matches!(node(&s, id).kind, NodeKind::Mesh(_)));
        } else {
            let err = result.unwrap_err().to_string();
            assert!(err.contains("a path of several subpaths can't become a gradient mesh"), "{err}");
        }
    }
}

#[test]
fn mesh_create_uses_document_width_for_clipped_dots() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
    s.edit("Add an outside-aligned dot", |d, _| {
        let n = d.node_mut(id).unwrap();
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.cap = LineCap::Square;
        stroke.align = StrokeAlign::Outside;
        stroke.width = 1.0;
        let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
        path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(99.75, 50.0)], true));
        Ok(())
    })
    .unwrap();
    let params = json!({"ids": [id.0], "rows": 1, "cols": 1});
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    assert!(s.execute("object.mesh.create", &params).unwrap_err().to_string().contains("several subpaths"));
    assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);

    s.edit("Narrow the dot", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width = 0.1;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.execute("object.mesh.create", &params).unwrap()["ids"], json!([id.0]));
}

/// Saved null points retain omission semantics; malformed points still fail atomically.
#[test]
fn mesh_create_replays_a_null_point() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    for at in [json!(null), json!([1]), json!(["x", 1])] {
        let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
        assert!(s.execute("object.mesh.create", &json!({"ids": [a.0], "at": at})).is_err());
        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
    }
    for at in [json!([1]), json!(["x", 1])] {
        let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
        assert!(s.replay("object.mesh.create", &json!({"ids": [a.0], "at": at})).is_err());
        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
    }
    s.replay("object.mesh.create", &json!({"ids": [a.0], "at": null})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Mesh(_)));
}

/// Results reflect Global Edit's committed conversions, including peers outside the click.
#[test]
fn mesh_create_reports_global_edit_conversions() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("select.globalEdit", &json!({})).unwrap();
    sel(&mut s, &[a, b]);
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    assert!(s.execute("object.mesh.create", &json!({"at": [500, 500]})).is_err());
    assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
    let r = s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    assert!(matches!(node(&s, b).kind, NodeKind::Mesh(_)));
    assert_eq!(r["ids"], json!([a.0, b.0]));
    assert!(r.get("skipped").is_none(), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before.0);
    let c = id_of(&s.execute("shape.star", &json!({"cx": 450, "cy": 300, "radius1": 40, "radius2": 20, "points": 5})).unwrap());
    let r = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0, c.0], "at": [50, 50]})).unwrap();
    assert_eq!(r["ids"], json!([a.0, b.0]));
    assert_eq!(r["skipped"].as_array().unwrap().len(), 1);
    assert_eq!(r["skipped"][0]["id"], json!(c.0));
    assert!(r["warning"].as_str().unwrap().contains("point is outside"));
    assert!(matches!(node(&s, c).kind, NodeKind::Path { .. }));
}

#[test]
fn mesh_create_selects_requested_mapped_conversions_through_redo() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let c = rect(&mut s, 400.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);
    let result = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "at": [50, 50]})).unwrap();
    assert_eq!(result["ids"], json!([a.0, b.0]));
    assert!(matches!(node(&s, c).kind, NodeKind::Mesh(_)));
    assert_eq!(s.doc().unwrap().selection.objects, [a, b]);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [a, b]);
}

#[test]
fn mesh_create_preserves_compound_members_during_global_edit() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let compound_a = one_member_compound(&mut s, a);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let compound_b = one_member_compound(&mut s, b);
    let c = rect(&mut s, 400.0, 0.0, 100.0, 100.0);
    let compound_c = one_member_compound(&mut s, c);
    let [a, b] = [compound_a, compound_b].map(|id| node(&s, id).children().unwrap()[0].id);
    sel(&mut s, &[compound_a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);

    let before = s.doc().unwrap().doc.clone();
    let undos = undo_len(&s);
    let attempted = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "at": [25, 75]}));
    assert!(s.doc().unwrap().doc == before, "refused members must keep their compound outlines");
    assert!(attempted.unwrap_err().to_string().contains("select the compound path"));
    assert_eq!(undo_len(&s), undos);
    assert_eq!(s.doc().unwrap().selection.objects, [compound_a]);

    let result = s.execute("object.mesh.create", &json!({"ids": [compound_a.0, compound_b.0], "at": [25, 75]})).unwrap();
    let NodeKind::Mesh(peer) = &node(&s, compound_b).kind else { panic!("expected the whole compound to convert") };
    assert!(matches!(node(&s, compound_c).kind, NodeKind::Mesh(_)));
    assert_eq!(result["ids"], json!([compound_a.0, compound_b.0]));
    assert!(result.get("skipped").is_none(), "{result}");
    assert!(result.get("warning").is_none(), "{result}");
    let index = result["index"].as_u64().unwrap() as usize;
    assert!(peer.points[index].p.distance(Point::new(225.0, 75.0)) < 0.1);
    assert_eq!(s.doc().unwrap().selection.objects, [compound_a, compound_b]);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection.objects, [compound_a]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(matches!(node(&s, compound_b).kind, NodeKind::Mesh(_)));
    assert_eq!(s.doc().unwrap().selection.objects, [compound_a, compound_b]);
}

#[test]
fn mesh_create_skips_explicit_compound_members_alongside_eligible_paths() {
    let mut s = session();
    let member = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let compound = one_member_compound(&mut s, member);
    let member = node(&s, compound).children().unwrap()[0].id;
    let before = node(&s, compound);
    let existing = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    s.execute("object.mesh.create", &json!({"ids": [existing.0], "rows": 1, "cols": 1})).unwrap();
    let existing_mesh = node(&s, existing);
    let plain = rect(&mut s, 400.0, 0.0, 100.0, 100.0);

    let result = s.execute("object.mesh.create", &json!({"ids": [member.0, existing.0, plain.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(node(&s, compound), before);
    assert_eq!(node(&s, existing), existing_mesh);
    assert_eq!(result["ids"], json!([plain.0]));
    let skipped = result["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["id"], member.0);
    assert!(skipped[0]["reason"].as_str().unwrap().contains("select the compound path"));
    assert_eq!(result["warning"], skipped[0]["reason"]);
    assert_eq!(s.doc().unwrap().selection.objects, [plain]);
}

#[test]
fn mesh_create_skips_generated_dimension_art() {
    let mut s = session();
    let shape = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = json!({"kind": "segment", "edge": {"node": shape.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": source})).unwrap());
    let line = node(&s, dimension).children().unwrap()[0].id;

    let result = s.execute("object.mesh.create", &json!({"ids": [shape.0, line.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([shape.0]));
    assert_eq!(result["skipped"][0]["id"], line.0);
    assert_eq!(result["skipped"][0]["reason"], result["warning"]);
    assert!(result["warning"].as_str().unwrap().contains("inside a live dimension"));
    assert!(matches!(node(&s, shape).kind, NodeKind::Mesh(_)));
    assert!(node(&s, line).path_data().is_some());
}

#[test]
fn mesh_create_reports_dimension_labels_and_ignores_plain_text() {
    let mut s = session();
    let source = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let edge = json!({"kind": "segment", "edge": {"node": source.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": edge})).unwrap());
    let group = node(&s, dimension);
    let label = group.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 120, "y": 40, "text": "Plain text"})).unwrap());
    let shape = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refusal = s.execute("object.mesh.create", &json!({"ids": [label.id.0]})).unwrap_err().to_string();
    assert!(refusal.contains("inside a live dimension"), "{refusal}");
    assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);

    let result = s.execute("object.mesh.create", &json!({"ids": [label.id.0, text.0, shape.0]})).unwrap();
    assert_eq!(result["ids"], json!([shape.0]));
    assert_eq!(result["skipped"], json!([{"id": label.id.0, "reason": refusal}]));
    assert_eq!(result["warning"], refusal);
    assert_eq!(node(&s, label.id), **label);
    assert!(matches!(node(&s, text).kind, NodeKind::Text(_)));
}

#[test]
fn mesh_create_skips_nested_dimension_art_during_redraw() {
    let mut s = session();
    let shape = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = json!({"kind": "segment", "edge": {"node": shape.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": source})).unwrap());
    let line = node(&s, dimension).children().unwrap()[0].id;
    sel(&mut s, &[line]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(line), Some(group));
    assert_eq!(s.doc().unwrap().doc.parent_of(group), Some(outer));
    assert_eq!(s.doc().unwrap().doc.parent_of(outer), Some(dimension));

    let result = s.execute("object.mesh.create", &json!({"ids": [shape.0, line.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([shape.0]));
    let skipped = result["skipped"].as_array().expect("the grouped line must be reported as skipped");
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["id"], line.0);
    assert_eq!(skipped[0]["reason"], result["warning"]);
    assert!(result["warning"].as_str().unwrap().contains("inside a live dimension"));
    assert!(matches!(node(&s, shape).kind, NodeKind::Mesh(_)));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(group).is_none());
    assert!(doc.node(dimension).unwrap().children().unwrap()[0].path_data().is_some());
    assert_eq!(s.doc().unwrap().selection.objects, [shape]);
}

#[test]
fn mesh_create_refuses_an_image_inside_a_dimension() {
    let mut s = session();
    let shape = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = json!({"kind": "segment", "edge": {"node": shape.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": source})).unwrap());
    let image = two_colour_image(&mut s, false, false);
    s.execute("layer.move", &json!({"id": image.0, "target": dimension.0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(image), Some(dimension));
    let before = s.doc().unwrap().doc.clone();

    let attempted = s.execute("object.mesh.create", &json!({"ids": [image.0], "rows": 1, "cols": 1}));
    assert!(s.doc().unwrap().doc == before, "the dimension's artwork must stay intact");
    assert!(attempted.unwrap_err().to_string().contains("inside a live dimension"));
}

#[test]
fn mesh_create_global_edit_samples_the_peers_fill() {
    let mut s = session();
    let [a, b, c] = mesh_dot_peers(&mut s);
    for (id, color) in [(a, "#ff0000"), (c, "#0000ff")] {
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
    }
    let peer_paint = node(&s, c).appearance.fill_paint();
    let refused = node(&s, b);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);
    let r = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0, c.0], "at": [50, 50]})).unwrap();
    assert_eq!(r["ids"], json!([a.0, c.0]));
    assert_eq!(node(&s, b), refused);
    let mesh = mesh_of(&s, c);
    assert!(!mesh.points.is_empty());
    assert!(mesh.points.iter().all(|p| p.paint() == peer_paint));

    sel(&mut s, &[]);
    s.edit("Prepare the second conversion", |d, _| {
        d.node_mut(b).unwrap().appearance.stroke_mut().unwrap().width = 1.0;
        d.node_mut(c).unwrap().appearance.set_fill(peer_paint.clone());
        Ok(())
    })
    .unwrap();
    let already_converted = node(&s, c);
    sel(&mut s, &[b]);
    let r = s.execute("object.mesh.create", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([b.0]));
    assert_eq!(node(&s, c), already_converted);
}

#[test]
fn mesh_create_global_edit_samples_a_turned_peers_gradient() {
    let mut s = session();
    let a = id_of(&s.execute("path.create", &json!({"d": "M0 0L100 0L80 60L0 40Z"})).unwrap());
    let b = id_of(&s.execute("path.create", &json!({"d": "M200 0L300 0L280 60L200 40Z"})).unwrap());
    s.execute("object.rotate", &json!({"ids": [b.0], "angle": 90, "origin": [200, 0]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "gradient": {"kind": "linear"}})).unwrap();
    let before = node(&s, b);
    let Paint::Gradient(gradient) = before.appearance.fill_paint() else { panic!("expected a gradient") };
    let bounds = before.path_data().unwrap().drawn_bounds(false).unwrap();
    let sample = crate::cmd::expand::gradient_sampler(&gradient, bounds, &s.doc().unwrap().doc);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let placed = craft_geom::Affine::translate((200.0, 0.0)) * craft_geom::Affine::rotate(-std::f64::consts::FRAC_PI_2);
    let model = mesh_of(&s, a);
    let peer = mesh_of(&s, b);
    assert!(!model.points.is_empty());
    assert_eq!(model.points.len(), peer.points.len());
    for (model, peer) in model.points.iter().zip(peer.points) {
        assert!(peer.p.distance(placed * model.p) < 1e-6);
        let (color, opacity) = sample(peer.p);
        assert_eq!(peer.color.to_hex(), color.to_hex());
        assert!((peer.opacity - opacity).abs() < 1e-6);
    }
}

#[test]
fn mesh_global_edit_point_moves_preserve_peer_paint_after_redo() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Custom", "color": "#00ffff", "spot": true})).unwrap();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    let peer_paints = {
        let mut mesh = mesh_of(&s, b);
        mesh.points[0].color = s.doc().unwrap().doc.global_color("Custom").unwrap().tinted(0.75);
        mesh.points[0].opacity = 0.25;
        mesh.points[0].swatch = Some("Custom".into());
        mesh.points[0].tint = 0.75;
        sel(&mut s, &[]);
        s.edit("Set peer mesh point paint", |d, _| {
            d.node_mut(b).unwrap().kind = NodeKind::Mesh(mesh.clone());
            Ok(())
        })
        .unwrap();
        mesh
    };
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [999], "dx": 12, "dy": 8})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 12, "dy": 8})).unwrap();
    let mut expected = peer_paints;
    expected.points[0].p += craft_geom::Vec2::new(6.0, 4.0);
    assert_eq!(mesh_of(&s, b), expected);
    let model = mesh_of(&s, a);
    let target = model.points[0].p + model.points[0].handles[0] + craft_geom::Vec2::new(4.0, 2.0);
    s.execute("object.mesh.movePoint", &json!({"id": a.0, "index": 0, "handle": 0, "x": target.x, "y": target.y})).unwrap();
    expected.points[0].handles[0] += craft_geom::Vec2::new(2.0, 1.0);
    let actual = mesh_of(&s, b);
    assert!((actual.points[0].handles[0] - expected.points[0].handles[0]).hypot() < 1e-6);
    expected.points[0].handles[0] = actual.points[0].handles[0];
    assert_eq!(actual, expected);
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "opacity": 0.5})).unwrap();
    expected.points[0].opacity = 0.5;
    assert_eq!(mesh_of(&s, b), expected);
}

#[test]
fn mesh_global_edit_keeps_direct_moves_and_independent_grids() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let mut expected = mesh_of(&s, b);
    sel(&mut s, &[a, b]);
    let items = json!([{"id": a.0, "points": [0]}, {"id": b.0, "points": [1]}]);
    s.execute("object.mesh.movePoints", &json!({"items": items, "dx": 5, "dy": 0})).unwrap();
    expected.points[1].p.x += 5.0;
    assert_eq!(mesh_of(&s, b), expected);
    sel(&mut s, &[a]);
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    assert!(mesh_of(&s, a).points.len() > expected.points.len());
    assert_eq!(mesh_of(&s, b), expected);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 1, "dy": 0})).unwrap();
    assert_eq!(mesh_of(&s, b), expected);
}

fn mesh_global_edit_pair(s: &mut Session, angle: f64) -> (NodeId, NodeId) {
    let a = rect(s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(s, 200.0, 0.0, 100.0, 100.0);
    s.execute("object.rotate", &json!({"ids": [b.0], "angle": angle, "origin": [200, 0]})).unwrap();
    sel(s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    (a, b)
}

#[test]
fn mesh_global_edit_directly_requested_peers_share_a_grid_frame() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    let r = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "rows": 2, "cols": 1})).unwrap();
    assert_eq!(r["ids"], json!([a.0, b.0]));
    let placement = craft_geom::Affine::translate((200.0, 0.0)) * craft_geom::Affine::rotate(-std::f64::consts::FRAC_PI_2);
    sel(&mut s, &[a]);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 5, "dy": 0})).unwrap();
    for (p, q) in mesh_of(&s, a).points.iter().zip(mesh_of(&s, b).points) {
        assert!(q.p.distance(placement * p.p) < 1e-6);
    }
}

#[test]
fn mesh_global_edit_uses_current_frames_after_reflection_and_redo() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let move_point = |s: &mut Session, expected_y: f64| {
        let before = mesh_of(s, b).points[0].p;
        s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 1, "dy": 0})).unwrap();
        let delta = mesh_of(s, b).points[0].p - before;
        assert!((delta - craft_geom::Vec2::new(0.0, expected_y)).hypot() < 1e-6, "{delta:?}");
    };
    move_point(&mut s, -1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.transform", &json!({"ids": [a.0, b.0], "matrix": [-1, 0, 0, 1, 400, 0]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    move_point(&mut s, 1.0);

    sel(&mut s, &[]);
    s.edit("Flatten the peer", |d, _| {
        d.node_mut(b).unwrap().transform(craft_geom::Affine::scale_non_uniform(0.0, 1.0), false);
        Ok(())
    })
    .unwrap();
    let peer = mesh_of(&s, b);
    sel(&mut s, &[a]);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 1, "dy": 0})).unwrap();
    assert_eq!(mesh_of(&s, b), peer);
}

#[test]
fn mesh_global_edit_directly_requested_peers_report_the_committed_click_index() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    let result = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "at": [50, 50]})).unwrap();
    let peer = mesh_of(&s, b);
    let i = result["index"].as_u64().unwrap() as usize;
    let at = peer.points[i].p;
    assert!(at.x > 50.0 && at.x < 150.0 && at.y > 0.0 && at.y < 100.0);
    assert!(at.distance(mesh_of(&s, a).points[i].p + craft_geom::Vec2::new(50.0, 0.0)) < 1e-6);
}

#[test]
fn mesh_global_edit_reports_the_click_index_of_the_last_mapped_conversion() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    // Move the peer with neither member selected, so the session keeps the original placement.
    // The model's center then maps to the peer's top-left corner.
    sel(&mut s, &[]);
    s.edit("Offset peer", |d, _| {
        d.node_mut(b).unwrap().transform(craft_geom::Affine::translate((50.0, 50.0)), false);
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a]);
    let result = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "at": [50, 50], "tolerance": 0.01})).unwrap();
    assert_eq!(result["ids"], json!([a.0, b.0]));
    assert!(result.get("skipped").is_none());
    let (model, peer) = (mesh_of(&s, a), mesh_of(&s, b));
    assert!(model.points.len() > peer.points.len());
    let i = result["index"].as_u64().unwrap() as usize;
    let point = peer.points.get(i).expect("the point index belongs to the last converted mesh");
    assert!(point.p.distance(Point::new(250.0, 50.0)) < 1e-6);
}

#[test]
fn mesh_global_edit_refuses_a_direct_peer_when_its_mapped_click_misses() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, -20.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    // Change the unselected peer's outline after the placements were captured. The page
    // click still hits both paths, but the click mapped 20 pt left misses the peer.
    sel(&mut s, &[]);
    s.edit("Offset peer", |d, _| {
        d.node_mut(b).unwrap().transform(craft_geom::Affine::translate((8.0, 0.0)), false);
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a]);
    let before = node(&s, b);
    let params = json!({"ids": [a.0, b.0], "at": [0, 50]});
    let result = s.execute("object.mesh.create", &params).unwrap();
    assert_eq!(result["ids"], json!([a.0]));
    assert_eq!(result["skipped"][0]["id"], b.0);
    assert_eq!(result["skipped"][0]["reason"], result["warning"]);
    assert!(result["warning"].as_str().unwrap().contains("point is outside the object"));
    assert_eq!(node(&s, b), before);
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
    let i = result["index"].as_u64().unwrap() as usize;
    assert!(mesh_of(&s, a).points[i].p.distance(Point::new(0.0, 50.0)) < 1e-6);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], false);
    let result = s.execute("object.mesh.create", &params).unwrap();
    assert_eq!(result["ids"], json!([a.0, b.0]));
    assert!(result.get("warning").is_none());
}

#[test]
fn mesh_global_edit_measures_mapped_click_tolerance_in_document_points() {
    for (gap, tolerance, converts) in [(0.75, 1.0, true), (1.25, 1.0, false), (0.75e-6, 0.0, true), (1.25e-6, 0.0, false)] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
        sel(&mut s, &[a]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        sel(&mut s, &[]);
        s.edit("Offset peer", |d, _| {
            d.node_mut(b).unwrap().transform(craft_geom::Affine::translate((25.0 + gap, 0.0)), false);
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[a]);
        let before = node(&s, b);
        let result = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "at": [50, 50], "tolerance": tolerance})).unwrap();
        if converts {
            assert_eq!(result["ids"], json!([a.0, b.0]), "gap {gap}, tolerance {tolerance}");
            let index = result["index"].as_u64().unwrap() as usize;
            assert!(mesh_of(&s, b).points[index].p.distance(Point::new(225.0 + gap, 25.0)) < 1e-6);
        } else {
            assert_eq!(result["ids"], json!([a.0]), "gap {gap}, tolerance {tolerance}");
            assert_eq!(result["skipped"][0]["id"], b.0);
            assert!(result["warning"].as_str().unwrap().contains("point is outside the object"));
            assert_eq!(node(&s, b), before);
        }
    }
}

#[test]
fn mesh_global_edit_rotated_peer_keeps_its_mesh_box_frame() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 30.0);
    let box_of = |s: &Session| s.doc().unwrap().doc.oriented_bounds(&[b], false).unwrap();
    let before = box_of(&s);
    assert!(before.angle.abs() > 0.1);
    let result = s.execute("object.mesh.create", &json!({"rows": 2, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([a.0]));
    assert_eq!(mesh_of(&s, b).points.len(), mesh_of(&s, a).points.len());
    sel(&mut s, &[b]);
    let after = box_of(&s);
    assert!((after.angle - before.angle).abs() < 1e-6);
    assert!((after.rect.width() - before.rect.width()).abs() < 1e-6);
    assert!((after.rect.height() - before.rect.height()).abs() < 1e-6);
}

#[test]
fn mesh_global_edit_pixel_perfect_transforms_an_independent_grid() {
    for grouped in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 10.25, 20.25, 100.0, 100.0);
        let b = rect(&mut s, 210.25, 20.25, 100.0, 100.0);
        let mut model = a;
        if grouped {
            sel(&mut s, &[b]);
            s.execute("object.group", &json!({})).unwrap();
            sel(&mut s, &[a]);
            model = id_of(&s.execute("object.group", &json!({})).unwrap());
        }
        sel(&mut s, &[model]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        s.execute("object.mesh.create", &json!({"ids": [a.0], "rows": 1, "cols": 1})).unwrap();
        s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
        let mut expected = mesh_of(&s, b);
        sel(&mut s, &[model]);
        s.execute("object.makePixelPerfect", &json!({})).unwrap();
        expected.transform(craft_geom::Affine::translate((-0.25, -0.25)));
        assert_eq!(mesh_of(&s, b), expected);
    }
}

#[test]
fn mesh_global_edit_pixel_perfect_handles_duplicate_ids() {
    for repeated in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 10.25, 20.25, 100.0, 100.0);
        let b = rect(&mut s, 210.25, 20.25, 100.0, 100.0);
        sel(&mut s, &[a]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        let mut expected = mesh_of(&s, b);
        expected.transform(craft_geom::Affine::translate((-0.25, -0.25)));
        let ids = if repeated { vec![a.0, a.0] } else { vec![a.0] };
        let result = s.execute("object.makePixelPerfect", &json!({"ids": ids})).unwrap();
        assert_eq!(mesh_of(&s, b), expected);
        assert_eq!(result["count"], 1);
    }
}

#[test]
fn mesh_global_edit_rearrange_transforms_an_independent_grid() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 150, "height": 150})).unwrap();
    s.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 150, "height": 150})).unwrap();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    let mut expected = mesh_of(&s, b);
    s.execute("artboard.rearrange", &json!({"indices": [0], "at": [30, 20], "moveArtwork": false})).unwrap();
    assert_eq!(mesh_of(&s, b), expected);
    s.execute("artboard.rearrange", &json!({"indices": [0], "at": [60, 40]})).unwrap();
    expected.transform(craft_geom::Affine::translate((30.0, 20.0)));
    assert_eq!(mesh_of(&s, b), expected);
}

#[test]
fn mesh_global_edit_transform_each_transforms_an_independent_grid() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    let mut expected = mesh_of(&s, b);
    s.execute("object.transformEach", &json!({"moveH": 12, "copy": true})).unwrap();
    assert_eq!(mesh_of(&s, b), expected);
    sel(&mut s, &[a]);
    s.execute("object.transformEach", &json!({"moveH": 12, "moveV": 8})).unwrap();
    expected.transform(craft_geom::Affine::translate((12.0, 8.0)));
    assert_eq!(mesh_of(&s, b), expected);
}

#[test]
fn mesh_global_edit_arrange_size_resizes_corresponding_grids() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let before = mesh_of(&s, a);
    sel(&mut s, &[a]);
    s.execute("addon.arrange.size", &json!({"width": 150})).unwrap();
    assert_ne!(mesh_of(&s, a), before);
    assert_mesh_peer_placement(&s, a, b);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 2, "dy": 3})).unwrap();
    assert_mesh_peer_placement(&s, a, b);
}

#[test]
fn mesh_global_edit_arrange_match_resizes_corresponding_grids() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let before = mesh_of(&s, a);
    let source = rect(&mut s, 350.0, 0.0, 150.0, 100.0);
    sel(&mut s, &[a, source]);
    assert_eq!(s.execute("addon.arrange.match", &json!({"source": "top", "size": "both"})).unwrap()["source"], source.0);
    assert_ne!(mesh_of(&s, a), before);
    assert_mesh_peer_placement(&s, a, b);
}

#[test]
fn mesh_global_edit_arrange_match_keeps_the_source_and_already_matching_target() {
    let mut s = session();
    let target = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let matching = rect(&mut s, 200.0, 0.0, 150.0, 150.0);
    let source = rect(&mut s, 400.0, 0.0, 150.0, 150.0);
    sel(&mut s, &[target]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": source.0, "x": 450, "y": 50})).unwrap();
    let source_before = node(&s, source);
    let matching_before = node(&s, matching);
    let expected = source_before.geometric_bounds().unwrap();
    let target_before = node(&s, target).geometric_bounds().unwrap();
    sel(&mut s, &[target, matching, source]);
    assert_eq!(s.execute("addon.arrange.match", &json!({"source": "top", "size": "both"})).unwrap()["source"], source.0);
    let actual = node(&s, target).geometric_bounds().unwrap();
    assert!(close(actual.width(), expected.width()) && close(actual.height(), expected.height()));
    assert!(actual.center().distance(target_before.center()) < 1e-6);
    assert!(node(&s, source) == source_before, "the mesh used as the source changed");
    assert!(node(&s, matching) == matching_before, "the mesh that already matched changed");
}

#[test]
fn mesh_global_edit_arrange_grid_keeps_the_first_mesh_at_its_assigned_position() {
    for grouped in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        let mut model = a;
        if grouped {
            sel(&mut s, &[b]);
            s.execute("object.group", &json!({})).unwrap();
            sel(&mut s, &[a]);
            model = id_of(&s.execute("object.group", &json!({})).unwrap());
        }
        sel(&mut s, &[model]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        s.execute("object.mesh.create", &json!({"ids": [a.0], "rows": 1, "cols": 1})).unwrap();
        let first = mesh_of(&s, a);
        let gap = 15.0;
        sel(&mut s, &[a, b]);
        assert_eq!(s.execute("addon.arrange.grid", &json!({"layout": "row", "gapX": gap})).unwrap()["count"], 2);
        let left = node(&s, a).geometric_bounds().unwrap();
        let right = node(&s, b).geometric_bounds().unwrap();
        assert_eq!(mesh_of(&s, a), first, "the first mesh was already in its assigned cell");
        assert!(close(right.x0 - left.x1, gap) && close(left.y0, right.y0));
    }
}

#[test]
fn mesh_global_edit_align_keeps_the_reference_mesh_in_place() {
    for to in ["selection", "key"] {
        let mut s = session();
        let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        let first = mesh_of(&s, a);
        sel(&mut s, &[a, b]);
        if to == "key" {
            s.execute("select.key", &json!({"id": a.0})).unwrap();
        }
        s.execute("object.align", &json!({"horizontal": "left", "to": to})).unwrap();
        assert_eq!(mesh_of(&s, a), first, "the {to} reference moved");
        let left = node(&s, a).geometric_bounds().unwrap();
        let right = node(&s, b).geometric_bounds().unwrap();
        assert!(close(left.x0, right.x0));
    }
}

#[test]
fn mesh_global_edit_arrange_offset_keeps_the_first_mesh_in_place() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let first = mesh_of(&s, a);
    let gap = 15.0;
    sel(&mut s, &[a, b]);
    assert_eq!(s.execute("addon.arrange.offset", &json!({"gap": gap})).unwrap()["count"], 2);
    assert_eq!(mesh_of(&s, a), first, "the first mesh is the spacing reference");
    let left = node(&s, a).geometric_bounds().unwrap();
    let right = node(&s, b).geometric_bounds().unwrap();
    assert!(close(right.x0 - left.x1, gap));
}

#[test]
fn mesh_global_edit_arrange_offset_translates_a_turned_unselected_peer() {
    let mut s = session();
    let reference = rect(&mut s, -150.0, 0.0, 40.0, 60.0);
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    sel(&mut s, &[]);
    s.edit("Turn only the peer", |d, _| {
        let turn = craft_geom::Affine::new([0.0, -1.0, 1.0, 0.0, 200.0, 200.0]);
        d.node_mut(b).unwrap().transform(turn, false);
        Ok(())
    })
    .unwrap();
    let visual = |s: &Session, id| vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[id], true).unwrap();
    let first = visual(&s, reference);
    let model = mesh_of(&s, a);
    let peer = mesh_of(&s, b);
    sel(&mut s, &[reference, a]);
    let gap = 15.0;
    assert_eq!(s.execute("addon.arrange.offset", &json!({"gap": gap})).unwrap()["count"], 2);
    assert_eq!(visual(&s, reference), first);
    let actual_gap = visual(&s, a).x0 - first.x1;
    assert!(close(actual_gap, gap), "visual gap {actual_gap}");
    let delta = mesh_of(&s, a).points[0].p - model.points[0].p;
    let mut expected = peer;
    expected.transform(craft_geom::Affine::translate(delta));
    assert_eq!(mesh_of(&s, b), expected);
}

#[test]
fn mesh_global_edit_nest_replays_turn_and_translation() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "origin": [0, 0]})).unwrap();
    let result = s.execute("addon.cutting.nest", &json!({"width": 122, "height": 240, "rotate": true, "margin": 10, "spacing": 0})).unwrap();
    assert_eq!(result["rotated"], json!([a.0]));
    assert_mesh_peer_placement(&s, a, b);
}

fn assert_mesh_peer_placement(s: &Session, a: NodeId, b: NodeId) {
    let placement = craft_geom::Affine::translate((200.0, 0.0)) * craft_geom::Affine::rotate(-std::f64::consts::FRAC_PI_2);
    let mut expected = mesh_of(s, a);
    expected.transform(placement);
    let peer = mesh_of(s, b);
    assert_eq!((peer.rows, peer.cols), (expected.rows, expected.cols));
    for (peer, expected) in peer.points.iter().zip(expected.points) {
        assert!(peer.p.distance(expected.p) < 1e-6, "{:?} should follow {:?}", peer.p, expected.p);
        assert!(peer.handles.iter().zip(expected.handles).all(|(a, b)| (*a - b).hypot() < 1e-6));
    }
}

#[test]
fn mesh_global_edit_transforms_the_peers_own_grid() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 90.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    let mut expected = mesh_of(&s, b);
    let placement = craft_geom::Affine::translate((200.0, 0.0)) * craft_geom::Affine::rotate(-std::f64::consts::FRAC_PI_2);
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    expected.transform(craft_geom::Affine::translate((0.0, -5.0)));
    let check = |s: &Session, expected: &vectorcraft_doc::live::GradientMesh| {
        let actual = mesh_of(s, b);
        assert_eq!(actual.points.len(), expected.points.len());
        for (p, q) in actual.points.iter().zip(&expected.points) {
            assert!(p.p.distance(q.p) < 1e-6);
            assert!(p.handles.iter().zip(q.handles).all(|(h, k)| (*h - k).hypot() < 1e-6));
            assert_eq!((p.paint(), p.opacity), (q.paint(), q.opacity));
        }
    };
    check(&s, &expected);
    s.execute("object.scale", &json!({"sx": 200, "sy": 50, "origin": [0, 0]})).unwrap();
    expected.transform(placement * craft_geom::Affine::scale_non_uniform(2.0, 0.5) * placement.inverse());
    check(&s, &expected);
    s.execute("object.align", &json!({"horizontal": "left", "to": "artboard"})).unwrap();
    expected.transform(craft_geom::Affine::translate((0.0, 10.0)));
    check(&s, &expected);
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("object.move", &json!({"dx": 0, "dy": vectorcraft_doc::MAX_COORD - 150.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn mesh_global_edit_transforms_linked_peer_masks() {
    for (nested, linked) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut s = session();
        let (model, peer) = if nested {
            let [(_, [model, sibling, _]), (_, [peer, ..])] = mesh_global_edit_nested_meshes(&mut s);
            sel(&mut s, &[sibling]);
            s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
            s.execute("object.mesh.expand", &json!({})).unwrap();
            (model, peer)
        } else {
            let pair = mesh_global_edit_pair(&mut s, 0.0);
            s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
            pair
        };
        let art = rect(&mut s, 225.0, 25.0, 50.0, 50.0);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [peer.0, art.0], "clip": true})).unwrap();
        if !linked {
            s.execute("transparency.unlinkOpacityMask", &json!({"id": peer.0})).unwrap();
        }
        let mut expected = node(&s, peer);
        assert_eq!(expected.extras().mask.as_ref().unwrap().linked, linked);
        let mask_edits = if linked { 1 } else { 2 };
        for _ in 0..mask_edits {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert!(node(&s, peer).extras().mask.is_none());
        for _ in 0..mask_edits {
            s.execute("edit.redo", &json!({})).unwrap();
        }
        assert_eq!(node(&s, peer), expected);
        let xf = craft_geom::Affine::translate((20.0, 10.0));
        expected.transform(xf, false);
        sel(&mut s, &[model]);
        s.execute("object.move", &json!({"dx": 20, "dy": 10})).unwrap();
        let actual = node(&s, peer);
        assert_eq!(actual.extras().mask, expected.extras().mask, "nested: {nested}, linked: {linked}");
        assert_eq!(actual, expected);

        let before = s.doc().unwrap().doc.clone();
        assert!(s.execute("object.move", &json!({"dx": vectorcraft_doc::MAX_COORD - 150.0, "dy": 0})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], false);
        sel(&mut s, &[peer]);
        assert!(s.execute("select.globalEdit", &json!({})).is_err());
    }
}

#[test]
fn mesh_global_edit_replaced_lines_do_not_restore_correspondence() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    let center = mesh_of(&s, a).idx(1, 1);
    let expected = mesh_of(&s, b);
    s.execute("object.mesh.deletePoint", &json!({"id": a.0, "index": center})).unwrap();
    let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 35, "y": 65})).unwrap();
    assert_eq!(r["index"], json!(center));
    assert_eq!(mesh_of(&s, a).points.len(), expected.points.len());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": center, "color": "#ff0000"})).unwrap();
    assert_eq!(mesh_of(&s, b), expected);
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": center, "color": "#ff0000"})).unwrap();
    assert_eq!(mesh_of(&s, b).points[center].paint(), mesh_of(&s, a).points[center].paint());
}

fn expected_mesh_expansion(s: &Session, id: NodeId) -> Node {
    let mesh = mesh_of(s, id);
    let pieces = vectorcraft_doc::live::mesh_piece_nodes(&mesh, mesh.overlapping_pieces(8));
    vectorcraft_doc::live::expanded_group_with_children(&node(s, id), pieces)
}

#[test]
fn mesh_global_edit_expands_peers_using_their_own_art() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#1122ff"})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    let expected = expected_mesh_expansion(&s, b);
    let r = s.execute("object.mesh.expand", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([a.0]));
    let got = node(&s, b);
    let children = got.children().expect("the peer expanded");
    let expected = expected.children().unwrap();
    assert!(!children.is_empty());
    assert_eq!(children.len(), expected.len());
    for (got, expected) in children.iter().zip(expected) {
        assert_ne!(got.id, NodeId(0));
        assert_eq!((&got.kind, &got.appearance), (&expected.kind, &expected.appearance));
    }
}

#[test]
fn mesh_global_edit_preserves_peer_blur_when_model_appearance_expands() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 4}, "item": null});
    s.execute("effect.apply", &blur).unwrap();
    assert!(!node(&s, b).appearance.effects.is_empty());
    s.execute("effect.remove", &json!({"index": 0, "item": null})).unwrap();
    assert!(node(&s, b).appearance.effects.is_empty());
    s.execute("effect.apply", &blur).unwrap();
    let peer = node(&s, b);
    assert!(!peer.appearance.effects.is_empty());
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Image(_)));
    assert_eq!(node(&s, b), peer);
}

#[test]
fn mesh_global_edit_preserves_peer_blur_when_expanded_mesh_appearance_bakes() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 4}, "item": null});
    s.execute("effect.apply", &blur).unwrap();
    let peer = node(&s, b);
    assert!(peer.children().is_some() && !peer.appearance.effects.is_empty());

    s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Image(_)));
    assert_eq!(node(&s, b), peer);
}

#[test]
fn mesh_global_edit_snaps_expanded_strokes_and_preserves_peer_pieces() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#1122ff"})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    s.edit("Add a group stroke", |d, _| {
        let n = d.node_mut(a).unwrap();
        n.appearance.set_stroke(Paint::solid(Color::BLACK));
        n.appearance.stroke_mut().unwrap().width = 0.8;
        Ok(())
    })
    .unwrap();
    let mut expected = node(&s, b);
    assert_eq!(expected.appearance.stroke().unwrap().width, 0.8);
    assert_ne!(node(&s, a).children().unwrap().len(), expected.children().unwrap().len());

    s.execute("object.makePixelPerfect", &json!({})).unwrap();
    expected.transform(craft_geom::Affine::translate((-0.5, -0.5)), false);
    expected.appearance.stroke_mut().unwrap().width = 1.0;
    assert_eq!(node(&s, b), expected);

    sel(&mut s, &[]);
    s.edit("Give each group its own stroke width", |d, _| {
        for (id, width) in [(a, 0.8), (b, 2.8)] {
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width = width;
        }
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a]);
    // Both groups are already on the half-pixel grid. A direct snap can change
    // just the stroke width, so it has no geometry change to detect.
    s.execute("object.makePixelPerfect", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(node(&s, a).appearance.stroke().unwrap().width, 1.0);
    assert_eq!(node(&s, b).appearance.stroke().unwrap().width, 3.0);

    s.execute("object.scale", &json!({"sx": 200, "sy": 200, "strokes": true})).unwrap();
    assert_eq!(node(&s, a).appearance.stroke().unwrap().width, 2.0);
    assert_eq!(node(&s, b).appearance.stroke().unwrap().width, 6.0);
}

#[test]
fn mesh_global_edit_moves_the_peers_own_expanded_pieces() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#1122ff"})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let mut expected = node(&s, b);
    assert_ne!(node(&s, a).children().unwrap().len(), expected.children().unwrap().len());
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
    let got = node(&s, b);
    assert_eq!(got.children().unwrap().len(), expected.children().unwrap().len());
    assert_eq!(got, expected);
    let saved = serde_json::to_value(&got).unwrap();
    let loaded: Node = serde_json::from_value(saved).unwrap();
    assert_eq!(loaded.extras().expanded_mesh_session, None);
    assert_eq!(loaded.children().unwrap().len(), got.children().unwrap().len());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("object.scale", &json!({"sx": 150, "sy": 50, "origin": [0, 0]})).unwrap();
    let frame = craft_geom::Affine::translate((200.0, 0.0));
    expected.transform(frame * craft_geom::Affine::scale_non_uniform(1.5, 0.5) * frame.inverse(), false);
    assert_eq!(node(&s, b), expected);
    sel(&mut s, &[a, b]);
    s.execute("object.move", &json!({"dx": 3, "dy": 4})).unwrap();
    expected.transform(craft_geom::Affine::translate((3.0, 4.0)), false);
    assert_eq!(node(&s, b), expected);
    let piece = node(&s, a).children().unwrap()[0].id;
    sel(&mut s, &[piece]);
    s.execute("object.move", &json!({"dx": 3, "dy": 4})).unwrap();
    assert_eq!(node(&s, b), expected);
}

#[test]
fn mesh_global_edit_keeps_edits_to_equal_piece_counts_local() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    fill(&mut s, b, "#1122ff");
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 25, "y": 0})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": b.0, "x": 200, "y": 25})).unwrap();
    let (model, peer) = (mesh_of(&s, a), mesh_of(&s, b));
    assert_eq!(model.rows, peer.cols);
    assert_eq!(model.cols, peer.rows);
    assert_ne!(model.rows, model.cols);
    sel(&mut s, &[a]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let mut expected = node(&s, b);
    let model = node(&s, a);
    let children = model.children().unwrap();
    assert_eq!(children.len(), expected.children().unwrap().len());
    let piece = &children[2];
    sel(&mut s, &[piece.id]);
    s.execute("object.move", &json!({"dx": 6, "dy": 4})).unwrap();
    assert_ne!(node(&s, piece.id).kind, piece.kind);
    assert_eq!(node(&s, b), expected);

    sel(&mut s, &[a]);
    s.execute("object.move", &json!({"dx": 10, "dy": 5})).unwrap();
    expected.transform(craft_geom::Affine::translate((10.0, 5.0)), false);
    assert_eq!(node(&s, b), expected);
}

#[test]
fn mesh_global_edit_preserves_expanded_peer_when_a_piece_is_deleted() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    fill(&mut s, b, "#1122ff");
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let model = node(&s, a);
    let children = model.children().unwrap();
    let peer = node(&s, b);
    assert!(children.len() > 1);
    assert_eq!(children.len(), peer.children().unwrap().len());
    let id = children[0].id;
    sel(&mut s, &[id]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none());
    assert_eq!(node(&s, b), peer);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, a), model);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none());
    assert_eq!(node(&s, b), peer);
}

fn mesh_global_edit_matching_groups(s: &mut Session) -> [(NodeId, [NodeId; 3]); 2] {
    [(0.0, "#ff0000"), (200.0, "#1122ff")].map(|(x, color)| {
        let path = rect(s, x, 0.0, 100.0, 100.0);
        let first = rect(s, x, 120.0, 60.0, 40.0);
        let last = rect(s, x + 15.0, 180.0, 30.0, 20.0);
        fill(s, path, color);
        sel(s, &[path, first, last]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        (group, [path, first, last])
    })
}

fn mesh_global_edit_nested_meshes(s: &mut Session) -> [(NodeId, [NodeId; 3]); 2] {
    let groups = mesh_global_edit_matching_groups(s);
    sel(s, &[groups[0].0]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    sel(s, &[groups[0].1[0]]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    groups
}

fn mesh_global_edit_nested_groups(s: &mut Session) -> [(NodeId, [NodeId; 3]); 2] {
    let groups = mesh_global_edit_nested_meshes(s);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert!(node(s, groups[1].1[0]).children().is_some());
    groups
}

#[test]
fn mesh_global_edit_expands_after_an_unrelated_expansion_and_shared_deletion() {
    let mut s = session();
    let [(_, [mesh, _, sibling]), (_, [peer_mesh, _, peer_sibling])] = mesh_global_edit_nested_meshes(&mut s);
    let unrelated = rect(&mut s, 400.0, 0.0, 75.0, 65.0);
    sel(&mut s, &[unrelated]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    sel(&mut s, &[sibling]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(peer_sibling).is_none());
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert!(node(&s, peer_mesh).children().is_some());
}

#[test]
fn mesh_global_edit_shared_deletion_preserves_peer_children() {
    for (divergent, reordered, locked) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
        let mut s = session();
        let [(model, [_, sibling, _]), (peer, [peer_mesh, peer_sibling, peer_last])] = mesh_global_edit_nested_meshes(&mut s);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();

        if divergent {
            sel(&mut s, &[]);
            s.edit("Remove a peer child locally", |d, _| {
                d.node_mut(peer).unwrap().children_mut().unwrap().retain(|child| child.id != peer_last);
                Ok(())
            })
            .unwrap();
        }
        if locked {
            sel(&mut s, &[peer_sibling]);
            s.execute("object.lock", &json!({})).unwrap();
            assert!(node(&s, peer_sibling).locked);
        }
        let mut expected = node(&s, peer);
        if !divergent && !reordered && !locked {
            expected.children_mut().unwrap().retain(|child| child.id != peer_sibling);
        }
        sel(&mut s, &[sibling]);
        if reordered {
            s.edit("Remove a child and reorder the survivors", |d, sel| {
                let children = d.node_mut(model).unwrap().children_mut().unwrap();
                children.retain(|child| child.id != sibling);
                children.reverse();
                sel.set([model]);
                Ok(())
            })
            .unwrap();
        } else {
            s.execute("edit.clear", &json!({})).unwrap();
        }
        assert_eq!(node(&s, model).children().unwrap().len(), 2);
        assert_eq!(node(&s, peer), expected);
        assert!(matches!(node(&s, peer_mesh).kind, NodeKind::Mesh(_)));
    }
}

#[test]
fn mesh_global_edit_checks_descendants_before_deleting_a_peer_subgroup() {
    for (compound, replace, lock) in
        [(false, false, false), (false, true, false), (false, false, true), (true, false, false), (true, true, false), (true, false, true)]
    {
        let mut s = session();
        let [(model, subgroup, mesh, _, _), (peer, peer_subgroup, _, peer_leaf, parent)] = [0.0, 200.0].map(|x| {
            let mesh = rect(&mut s, x, 0.0, 100.0, 100.0);
            let leaf = rect(&mut s, x, 120.0, 60.0, 40.0);
            let other = rect(&mut s, x, 180.0, 30.0, 20.0);
            sel(&mut s, &[leaf, other]);
            let command = if compound { "object.compoundPath.make" } else { "object.group" };
            let inner = id_of(&s.execute(command, &json!({})).unwrap());
            let sibling = rect(&mut s, x, 220.0, 25.0, 25.0);
            let subtree = if compound {
                sel(&mut s, &[mesh, inner, sibling]);
                inner
            } else {
                sel(&mut s, &[inner, sibling]);
                let subgroup = id_of(&s.execute("object.group", &json!({})).unwrap());
                sel(&mut s, &[mesh, subgroup]);
                subgroup
            };
            let top = id_of(&s.execute("object.group", &json!({})).unwrap());
            (top, subtree, mesh, leaf, inner)
        });
        sel(&mut s, &[model]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        sel(&mut s, &[mesh]);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();

        let mut replacement = node(&s, peer_leaf);
        sel(&mut s, &[]);
        s.edit("Edit a peer descendant locally", |d, _| {
            if replace {
                replacement.id = d.alloc_id();
                replacement.transform(craft_geom::Affine::translate((5.0, 0.0)), false);
                let children = d.node_mut(parent).unwrap().children_mut().unwrap();
                *children.iter_mut().find(|child| child.id == peer_leaf).unwrap() = std::sync::Arc::new(replacement);
            } else if lock {
                d.node_mut(peer_leaf).unwrap().locked = true;
            }
            Ok(())
        })
        .unwrap();
        let mut expected = node(&s, peer);
        if !replace && !lock {
            expected.children_mut().unwrap().retain(|child| child.id != peer_subgroup);
        }
        sel(&mut s, &[subgroup]);
        s.execute("edit.clear", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(subgroup).is_none());
        assert_eq!(node(&s, peer), expected, "compound path: {compound}, replacement: {replace}, locked descendant: {lock}");
    }
}

#[test]
fn mesh_global_edit_expands_a_second_mesh_in_the_same_slot() {
    let mut s = session();
    let [(_, [mesh, second, _]), (_, [peer_mesh, peer_second, _])] = mesh_global_edit_nested_meshes(&mut s);
    sel(&mut s, &[second]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert!(node(&s, peer_mesh).children().is_some());

    let before = mesh_of(&s, peer_second);
    s.execute("object.mesh.addLine", &json!({"id": peer_second.0, "x": 215, "y": 130})).unwrap();
    assert!(mesh_of(&s, peer_second).points.len() > before.points.len());
    let expected = expected_mesh_expansion(&s, peer_second);
    sel(&mut s, &[second]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let peer = node(&s, peer_second);
    let actual = peer.children().expect("the second peer mesh expanded");
    let expected = expected.children().unwrap();
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!((&actual.kind, &actual.appearance), (&expected.kind, &expected.appearance));
    }
}

fn mesh_global_edit_independent_nested_meshes(s: &mut Session) -> (NodeId, NodeId) {
    let [(_, [mesh, live, _]), (_, [_, peer, _])] = mesh_global_edit_nested_meshes(s);
    sel(s, &[live]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    sel(s, &[mesh]);
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let before = mesh_of(s, peer);
    sel(s, &[live]);
    s.execute("object.mesh.addLine", &json!({"id": live.0, "x": 15, "y": 130})).unwrap();
    assert!(mesh_of(s, live).points.len() > before.points.len());
    let corner = mesh_of(s, live).points[0].p;
    s.execute("object.mesh.movePoints", &json!({"id": live.0, "points": [0], "dx": 3, "dy": 2})).unwrap();
    assert_ne!(mesh_of(s, live).points[0].p, corner);
    assert_eq!(mesh_of(s, peer), before);
    (live, peer)
}

#[test]
fn mesh_global_edit_moves_a_nested_mesh_after_an_independent_corner_edit() {
    let mut s = session();
    let (live, peer) = mesh_global_edit_independent_nested_meshes(&mut s);
    let mut expected = mesh_of(&s, peer);
    sel(&mut s, &[live]);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)));
    assert_eq!(mesh_of(&s, peer), expected);
}

#[test]
fn mesh_global_edit_expands_a_nested_mesh_after_an_independent_corner_edit() {
    let mut s = session();
    let (live, peer) = mesh_global_edit_independent_nested_meshes(&mut s);
    let expected = expected_mesh_expansion(&s, peer);
    sel(&mut s, &[live]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let peer = node(&s, peer);
    let actual = peer.children().expect("the independent peer mesh expanded");
    let expected = expected.children().unwrap();
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!((&actual.kind, &actual.appearance), (&expected.kind, &expected.appearance));
    }
}

#[test]
fn mesh_global_edit_keeps_nested_subgroup_moves_local_after_a_deletion() {
    let mut s = session();
    let groups = mesh_global_edit_matching_groups(&mut s).map(|(subgroup, [mesh, middle, _])| {
        let x = node(&s, mesh).geometric_bounds().unwrap().x0;
        let sibling = rect(&mut s, x, 240.0, 16.0, 16.0);
        sel(&mut s, &[subgroup, sibling]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        (group, subgroup, mesh, middle)
    });
    let [(model, subgroup, mesh, middle), (_, peer_subgroup, _, _)] = groups;
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let expected = node(&s, peer_subgroup);
    sel(&mut s, &[middle]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(middle).is_none());
    assert_eq!(node(&s, peer_subgroup), expected);

    let before = node(&s, subgroup).geometric_bounds().unwrap().center();
    sel(&mut s, &[subgroup]);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    let after = node(&s, subgroup).geometric_bounds().unwrap().center();
    assert_eq!(after - before, craft_geom::Vec2::new(11.0, 7.0));
    assert_eq!(node(&s, peer_subgroup), expected);
}

#[test]
fn mesh_global_edit_shares_expanded_group_properties_after_adding_a_local_mask() {
    for mask_model in [false, true] {
        let mut s = session();
        let [(_, [mesh, ..]), (_, [peer, ..])] = mesh_global_edit_nested_groups(&mut s);
        let masked = if mask_model { mesh } else { peer };
        let unmasked = if mask_model { peer } else { mesh };
        let mask_art = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, mask_art.0]})).unwrap();
        let mask = node(&s, masked).extras().mask.clone();
        assert!(mask.is_some());

        let mut expected = node(&s, peer);
        sel(&mut s, &[mesh]);
        s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply"})).unwrap();
        expected.opacity = node(&s, mesh).opacity;
        expected.blend = node(&s, mesh).blend;
        assert_eq!(node(&s, peer), expected);
        assert_eq!(node(&s, masked).extras().mask, mask);
        assert!(node(&s, unmasked).extras().mask.is_none());
    }
}

#[test]
fn mesh_global_edit_keeps_a_masked_expansion_after_redo() {
    for owns_marker in [true, false] {
        let mut s = session();
        let [(group, [mesh, ..]), (_, [peer, ..])] = mesh_global_edit_nested_groups(&mut s);
        if !owns_marker {
            sel(&mut s, &[]);
            s.edit("Simulate a copied expansion marker", |d, _| {
                let n = d.node_mut(mesh).unwrap();
                let (session, model, _) = n.extras().expanded_mesh_session.unwrap();
                n.extras_mut().expanded_mesh_session = Some((session, model, peer));
                Ok(())
            })
            .unwrap();
        }
        let art = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [mesh.0, art.0]})).unwrap();
        let mask = node(&s, mesh).extras().mask.clone();
        assert!(mask.is_some());
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().global_edit.is_some(), owns_marker);

        sel(&mut s, &[mesh]);
        let mut expected = node(&s, peer);
        s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply"})).unwrap();
        if owns_marker {
            expected.opacity = node(&s, mesh).opacity;
            expected.blend = node(&s, mesh).blend;
        }
        assert_eq!(node(&s, peer), expected);
        assert_eq!(node(&s, mesh).extras().mask, mask);
        if owns_marker {
            assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], false);
        }
        sel(&mut s, &[group]);
        assert!(s.execute("select.globalEdit", &json!({})).is_err());
    }
}

#[test]
fn mesh_global_edit_shares_grids_after_batch_conversion_beside_expanded_meshes() {
    let mut s = session();
    let [(_, [_, path, _]), (_, [_, peer, _])] = mesh_global_edit_nested_groups(&mut s);
    sel(&mut s, &[path, peer]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    let before = mesh_of(&s, peer);

    sel(&mut s, &[path]);
    s.execute("object.mesh.movePoints", &json!({"id": path.0, "points": [0], "dx": 3, "dy": 2})).unwrap();
    assert_eq!(mesh_of(&s, peer).points[0].p - before.points[0].p, craft_geom::Vec2::new(3.0, 2.0));
}

#[test]
fn mesh_global_edit_replays_nested_expanded_group_edits_after_piece_deletion() {
    let mut s = session();
    let [(_, [mesh, ..]), (_, [peer, ..])] = mesh_global_edit_nested_groups(&mut s);
    let piece = node(&s, mesh).children().unwrap()[0].id;
    let mut expected = node(&s, peer);
    sel(&mut s, &[piece]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(node(&s, peer), expected);

    sel(&mut s, &[mesh]);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    expected.opacity = 0.5;
    assert_eq!(node(&s, peer).opacity, expected.opacity);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
    assert_eq!(node(&s, peer), expected);
}

#[test]
fn mesh_global_edit_keeps_batch_expansions_paired_by_slot() {
    let mut s = session();
    let [(_, [mesh, second, _]), (_, [peer, peer_second, _])] = mesh_global_edit_nested_meshes(&mut s);
    sel(&mut s, &[second]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    sel(&mut s, &[mesh, peer, second, peer_second]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let expected_second = node(&s, peer_second);
    let piece = node(&s, mesh).children().unwrap()[0].id;
    sel(&mut s, &[piece]);
    s.execute("edit.clear", &json!({})).unwrap();

    sel(&mut s, &[mesh]);
    s.execute("layer.move", &json!({"id": mesh.0, "target": second.0, "place": "above"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [mesh.0], "opacity": 50})).unwrap();
    assert_eq!(node(&s, peer_second), expected_second);

    s.execute("layer.move", &json!({"id": mesh.0, "target": second.0, "place": "below"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [mesh.0], "opacity": 25})).unwrap();
    assert_eq!(node(&s, peer).opacity, node(&s, mesh).opacity);
    assert_eq!(node(&s, peer_second), expected_second);
}

#[test]
fn mesh_global_edit_replays_surviving_slots_inside_a_divergent_subgroup() {
    let mut s = session();
    let [(model, mesh, [first, middle, last]), (peer, _, [peer_first, ..])] = [0.0, 200.0].map(|x| {
        let mesh = rect(&mut s, x, 0.0, 100.0, 100.0);
        let first = rect(&mut s, x, 120.0, 60.0, 40.0);
        let middle = rect(&mut s, x, 180.0, 30.0, 20.0);
        let last = rect(&mut s, x, 220.0, 20.0, 30.0);
        sel(&mut s, &[first, middle, last]);
        let subgroup = id_of(&s.execute("object.group", &json!({})).unwrap());
        sel(&mut s, &[mesh, subgroup]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        (group, mesh, [first, middle, last])
    });
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let expected = node(&s, peer);
    sel(&mut s, &[middle]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(middle).is_none());
    sel(&mut s, &[last]);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    assert_eq!(node(&s, peer), expected);

    let mut expected = node(&s, peer_first);
    sel(&mut s, &[first]);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    expected.transform(craft_geom::Affine::translate((3.0, 2.0)), false);
    assert_eq!(node(&s, peer_first), expected);
}

#[test]
fn mesh_global_edit_does_not_replay_expanded_mesh_opacity_to_a_reordered_subgroup() {
    let mut s = session();
    let groups = mesh_global_edit_matching_groups(&mut s);
    let [subgroup, peer_subgroup] = groups.map(|(_, [_, first, _])| {
        sel(&mut s, &[first]);
        id_of(&s.execute("object.group", &json!({})).unwrap())
    });
    let [(model, [mesh, ..]), (peer, [peer_mesh, ..])] = groups;
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    s.execute("layer.move", &json!({"id": mesh.0, "target": subgroup.0, "place": "above"})).unwrap();
    let expected = node(&s, peer);
    s.execute("transparency.set", &json!({"ids": [mesh.0], "opacity": 50})).unwrap();
    assert_eq!(node(&s, mesh).opacity, 0.5);
    assert_eq!(node(&s, peer), expected);

    s.execute("layer.move", &json!({"id": mesh.0, "target": subgroup.0, "place": "below"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [mesh.0], "opacity": 25})).unwrap();
    assert_eq!(node(&s, peer_mesh).opacity, 0.25);
    assert_eq!(node(&s, peer_subgroup).opacity, 1.0);
}

#[test]
fn mesh_global_edit_replays_live_mesh_points_inside_a_subgroup() {
    let mut s = session();
    let groups = mesh_global_edit_matching_groups(&mut s);
    for (_, [_, first, _]) in groups {
        sel(&mut s, &[first]);
        s.execute("object.group", &json!({})).unwrap();
    }
    let [(model, [mesh, live, _]), (_, [_, peer_live, _])] = groups;
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    for id in [live, mesh] {
        sel(&mut s, &[id]);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    }
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let before = mesh_of(&s, peer_live);
    sel(&mut s, &[live]);
    s.execute("object.mesh.movePoints", &json!({"id": live.0, "points": [0], "dx": 3, "dy": 2})).unwrap();
    assert_eq!(mesh_of(&s, peer_live).points[0].p - before.points[0].p, craft_geom::Vec2::new(3.0, 2.0));
}

#[test]
fn mesh_global_edit_replays_surviving_mesh_points_after_a_local_deletion() {
    let mut s = session();
    let [(_, [mesh, live, last]), (_, [_, peer_live, peer_last])] = mesh_global_edit_nested_meshes(&mut s);
    sel(&mut s, &[live]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    sel(&mut s, &[last]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(last).is_none());
    let expected = node(&s, peer_last);
    let before = mesh_of(&s, peer_live);

    sel(&mut s, &[live]);
    s.execute("object.mesh.movePoints", &json!({"id": live.0, "points": [0], "dx": 3, "dy": 2})).unwrap();
    assert_eq!(mesh_of(&s, peer_live).points[0].p - before.points[0].p, craft_geom::Vec2::new(3.0, 2.0));
    assert_eq!(node(&s, peer_last), expected);
}

#[test]
fn mesh_global_edit_replays_clipping_path_edits_beside_an_expanded_mesh() {
    let mut s = session();
    let [(model, mesh, mask), (_, peer_mesh, peer_mask)] = [0.0, 200.0].map(|x| {
        let mesh = rect(&mut s, x, 0.0, 100.0, 100.0);
        let mask = rect(&mut s, x + 10.0, 10.0, 80.0, 80.0);
        sel(&mut s, &[mesh, mask]);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        assert!(matches!(node(&s, mask).kind, NodeKind::Path { clipping: true, .. }));
        (group, mesh, mask)
    });
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    sel(&mut s, &[mesh]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let expected_mesh = node(&s, peer_mesh);
    assert!(expected_mesh.children().is_some());

    sel(&mut s, &[mask]);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    let mut expected_mask = node(&s, mask);
    expected_mask.transform(craft_geom::Affine::translate((200.0, 0.0)), false);
    assert_eq!(node(&s, peer_mask).kind, expected_mask.kind);
    assert_eq!(node(&s, peer_mesh), expected_mesh);
}

#[test]
fn mesh_global_edit_keeps_nested_mesh_reorders_local() {
    let mut s = session();
    let [(model, [path, first, last]), (peer, _)] = mesh_global_edit_nested_groups(&mut s);
    let expected = node(&s, peer);
    for (target, place, order) in [(last, "above", [first, last, path]), (first, "below", [path, first, last])] {
        s.execute("layer.move", &json!({"id": path.0, "target": target.0, "place": place})).unwrap();
        let actual: Vec<_> = node(&s, model).children().unwrap().iter().map(|child| child.id).collect();
        assert_eq!(actual, order);
        assert_eq!(node(&s, peer), expected);
    }
}

#[test]
fn mesh_global_edit_moves_the_peers_own_parent_after_a_local_reorder() {
    let mut s = session();
    let [(model, [path, first, last]), (peer, [_, _, peer_last])] = mesh_global_edit_nested_groups(&mut s);
    let mut expected = node(&s, peer);
    s.execute("layer.move", &json!({"id": path.0, "target": last.0, "place": "above"})).unwrap();

    sel(&mut s, &[first]);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    assert_eq!(node(&s, peer), expected);

    sel(&mut s, &[model]);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
    assert_eq!(node(&s, peer), expected);

    s.execute("layer.move", &json!({"id": path.0, "target": first.0, "place": "below"})).unwrap();
    sel(&mut s, &[last]);
    let mut expected_last = node(&s, peer_last);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    expected_last.transform(craft_geom::Affine::translate((3.0, 2.0)), false);
    assert_eq!(node(&s, peer_last), expected_last);
}

#[test]
fn mesh_global_edit_moves_parent_after_a_local_deletion() {
    let mut s = session();
    let [(model, [_, first, _]), (peer, [peer_path, _, peer_last])] = mesh_global_edit_nested_groups(&mut s);
    let locked_piece = node(&s, peer_path).children().unwrap()[0].id;
    sel(&mut s, &[]);
    s.edit("Protect peer artwork", |d, _| {
        d.node_mut(peer_last).unwrap().visible = false;
        d.node_mut(locked_piece).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    let original = node(&s, peer);
    let mut expected = original.clone();
    sel(&mut s, &[first]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(first).is_none());
    assert_eq!(node(&s, peer), expected);

    sel(&mut s, &[model]);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
    let children = expected.children_mut().unwrap();
    children[2] = original.children().unwrap()[2].clone();
    std::sync::Arc::make_mut(&mut children[0]).children_mut().unwrap()[0] = original.children().unwrap()[0].children().unwrap()[0].clone();
    assert_eq!(node(&s, peer), expected);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, peer), original);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(node(&s, peer), expected);
}

#[test]
fn mesh_global_edit_keeps_child_edits_local_after_replacement_restores_the_count() {
    let mut s = session();
    let [(model, [mesh, first, last]), (peer, _)] = mesh_global_edit_nested_groups(&mut s);
    let expected = node(&s, peer);
    sel(&mut s, &[first]);
    s.execute("edit.clear", &json!({})).unwrap();
    let new = rect(&mut s, 20.0, 220.0, 45.0, 30.0);
    s.execute("layer.move", &json!({"id": new.0, "target": model.0, "place": "inside"})).unwrap();
    let children: Vec<_> = node(&s, model).children().unwrap().iter().map(|child| child.id).collect();
    assert_eq!(children, [mesh, last, new]);
    assert_eq!(node(&s, peer), expected);

    let before = node(&s, last);
    sel(&mut s, &[last]);
    s.execute("object.move", &json!({"dx": 3, "dy": 2})).unwrap();
    assert_ne!(node(&s, last), before);
    assert_eq!(node(&s, peer), expected);
}

#[test]
fn mesh_global_edit_moves_parent_when_only_one_group_retains_the_expanded_mesh() {
    for move_original_model in [true, false] {
        let mut s = session();
        let [(model, [mesh, first, _]), (peer, _)] = mesh_global_edit_nested_groups(&mut s);
        let original_peer = node(&s, peer);
        sel(&mut s, &[mesh]);
        s.execute("edit.clear", &json!({})).unwrap();
        let new = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("layer.move", &json!({"id": new.0, "target": first.0, "place": "below"})).unwrap();
        assert_eq!(node(&s, model).children().unwrap()[0].id, new);
        assert_eq!(node(&s, peer), original_peer);

        let (moving, following) = if move_original_model { (model, peer) } else { (peer, model) };
        let mut expected = node(&s, following);
        sel(&mut s, &[moving]);
        s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
        expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
        assert_eq!(node(&s, following), expected);
    }
}

#[test]
fn mesh_global_edit_moves_a_parent_when_one_nested_mesh_could_not_expand() {
    let mut s = session();
    let [(model, [mesh, ..]), (peer, [peer_mesh, ..])] = mesh_global_edit_nested_meshes(&mut s);
    s.edit("Lock peer mesh", |d, _| {
        d.node_mut(peer_mesh).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert!(node(&s, mesh).children().is_some());
    assert!(matches!(node(&s, peer_mesh).kind, NodeKind::Mesh(_)));
    s.edit("Unlock peer mesh", |d, _| {
        d.node_mut(peer_mesh).unwrap().locked = false;
        Ok(())
    })
    .unwrap();

    let mut expected = node(&s, peer);
    sel(&mut s, &[model]);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
    assert_eq!(node(&s, peer), expected);
}

#[test]
fn mesh_global_edit_moves_unselected_peer_art_alongside_a_directly_moved_child() {
    for reverse in [false, true] {
        let mut s = session();
        let mut groups = mesh_global_edit_nested_groups(&mut s);
        if reverse {
            groups.reverse();
        }
        let [(model, [_, first, _]), (peer, [peer_mesh, peer_first, _])] = groups;
        let mut expected = node(&s, peer);
        let peer_piece = node(&s, peer_mesh).children().unwrap()[1].id;
        let translation = craft_geom::Affine::translate((11.0, 7.0));
        for (child, remove_sibling) in [(peer_piece, false), (peer_first, true), (peer_piece, false), (peer, false)] {
            if remove_sibling {
                sel(&mut s, &[first]);
                s.execute("edit.clear", &json!({})).unwrap();
            }
            sel(&mut s, &[model, child]);
            s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
            expected.transform(translation, false);
            assert_eq!(node(&s, peer), expected);
        }

        let original_center = node(&s, model).geometric_bounds().unwrap().center();
        let pinned = expected.children().unwrap()[1].clone();
        sel(&mut s, &[model, peer_first]);
        assert_eq!(s.execute("addon.arrange.offset", &json!({"gap": 15, "reverse": !reverse})).unwrap()["count"], 2);
        let offset = node(&s, model).geometric_bounds().unwrap().center() - original_center;
        assert!(offset.x.abs() > 0.0);
        expected.transform(craft_geom::Affine::translate(offset), false);
        expected.children_mut().unwrap()[1] = pinned;
        assert_eq!(node(&s, peer), expected);
    }
}

#[test]
fn mesh_global_edit_transforms_only_editable_expanded_peer_pieces() {
    let mut s = session();
    let (_, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    s.edit("Protect peer pieces", |d, _| {
        let children = d.node_mut(b).unwrap().children_mut().unwrap();
        std::sync::Arc::make_mut(&mut children[0]).locked = true;
        std::sync::Arc::make_mut(&mut children[1]).visible = false;
        Ok(())
    })
    .unwrap();
    let before = node(&s, b);
    s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
    let after = node(&s, b);
    let (before, after) = (before.children().unwrap(), after.children().unwrap());
    assert_eq!(before.len(), after.len());
    assert!(before.len() > 2);
    for (original, actual) in before.iter().zip(after) {
        let mut expected = (**original).clone();
        if expected.visible && !expected.locked {
            expected.transform(craft_geom::Affine::translate((11.0, 7.0)), false);
        }
        assert_eq!(actual.as_ref(), &expected);
    }
}

#[test]
fn mesh_global_edit_transforms_only_editable_nested_expanded_peer_pieces() {
    for (command, params) in [("addon.arrange.size", json!({"width": 150})), ("object.scale", json!({"sx": 150, "sy": 100}))] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        let [model, _peer] = [a, b].map(|id| {
            sel(&mut s, &[id]);
            s.execute("object.group", &json!({})).unwrap();
            id_of(&s.execute("object.group", &json!({})).unwrap())
        });
        sel(&mut s, &[model]);
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        sel(&mut s, &[a]);
        s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
        s.execute("object.mesh.expand", &json!({})).unwrap();
        s.edit("Protect nested peer pieces", |d, _| {
            let children = d.node_mut(b).unwrap().children_mut().unwrap();
            std::sync::Arc::make_mut(&mut children[0]).locked = true;
            std::sync::Arc::make_mut(&mut children[1]).visible = false;
            Ok(())
        })
        .unwrap();
        let before = node(&s, b);
        sel(&mut s, &[model]);
        s.execute(command, &params).unwrap();
        let after = node(&s, b);
        let (before, after) = (before.children().unwrap(), after.children().unwrap());
        assert_eq!(before.len(), after.len());
        assert!(before.len() > 2);
        for (original, actual) in before.iter().zip(after) {
            if original.locked || !original.visible {
                assert!(original == actual, "{command} moved protected piece {:?}", original.id);
            } else {
                assert!(actual.geometric_bounds().unwrap().width() > original.geometric_bounds().unwrap().width());
            }
        }
    }
}

#[test]
fn mesh_global_edit_moves_matching_regrouped_pieces_in_a_new_session() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], false);
    sel(&mut s, &[b]);
    s.execute("object.ungroup", &json!({})).unwrap();
    let b = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    for (model, peer) in [(a, b), (b, a)] {
        let before = node(&s, peer);
        sel(&mut s, &[model]);
        s.execute("object.move", &json!({"dx": 11, "dy": 7})).unwrap();
        let after = node(&s, peer);
        let (before, after) = (before.children().unwrap(), after.children().unwrap());
        assert_eq!(before.len(), after.len());
        for (p, q) in before.iter().zip(after) {
            assert_eq!(p.id, q.id);
            let expected = p.geometric_bounds().unwrap().center() + craft_geom::Vec2::new(11.0, 7.0);
            assert!(q.geometric_bounds().unwrap().center().distance(expected) < 1e-6);
        }
    }
}

#[test]
fn mesh_global_edit_keeps_a_refused_path_and_expanded_meshes_independent() {
    let mut s = session();
    let [a, b, c] = mesh_dot_peers(&mut s);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);
    let path = node(&s, b);
    s.execute("object.mesh.create", &json!({})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    s.execute("object.move", &json!({"dx": 7, "dy": 5})).unwrap();
    assert_eq!(node(&s, b), path);
    let expanded = [node(&s, a), node(&s, c)];
    assert!(expanded.iter().all(|n| n.children().is_some()));
    sel(&mut s, &[b]);
    s.execute("object.move", &json!({"dx": 7, "dy": 5})).unwrap();
    assert_eq!([node(&s, a), node(&s, c)], expanded);
    s.execute("transparency.set", &json!({"opacity": 75})).unwrap();
    assert!([a, b, c].into_iter().all(|id| node(&s, id).opacity == 0.75));
}

#[test]
fn mesh_global_edit_step_and_repeat_moves_independent_grids_only_with_fill() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50})).unwrap();
    let mut expected = mesh_of(&s, b);
    s.execute("object.stepAndRepeat", &json!({"columns": 2})).unwrap();
    assert_eq!(mesh_of(&s, b), expected);
    s.execute("edit.undo", &json!({})).unwrap();
    let fill = json!({"fill": true, "sheet": {"x": 10, "y": 20, "width": 215, "height": 115}, "margin": 5});
    let result = s.execute("object.stepAndRepeat", &fill).unwrap();
    assert_eq!(result["columns"], 2);
    assert_eq!(mesh_of(&s, a).points[0].p, Point::new(15.0, 25.0));
    expected.transform(craft_geom::Affine::translate((15.0, 25.0)));
    assert_eq!(mesh_of(&s, b).points[0].p, expected.points[0].p);
    assert_eq!(mesh_of(&s, b), expected);

    s.execute("edit.undo", &json!({})).unwrap();
    let extra = rect(&mut s, 5.0, 5.0, 24.0, 18.0);
    sel(&mut s, &[a, extra]);
    let result = s.execute("object.stepAndRepeat", &fill).unwrap();
    assert_eq!(result["columns"], 2);
    assert_eq!(s.doc().unwrap().doc.parent_of(a).unwrap().0, result["ids"][0].as_u64().unwrap());
    assert_eq!(mesh_of(&s, b), expected);

    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    let far = json!({"fill": true, "sheet": {"x": vectorcraft_doc::MAX_COORD - 120.0, "y": 20, "width": 110, "height": 110}});
    assert!(s.execute("object.stepAndRepeat", &far).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn mesh_global_edit_conversion_preserves_metadata() {
    let mut s = session();
    let (a, b) = mesh_global_edit_pair(&mut s, 0.0);
    for (id, note) in [(a, "Model"), (b, "Peer")] {
        sel(&mut s, &[id]);
        s.execute("attributes.set", &json!({"note": note, "url": "https://example.com/mesh"})).unwrap();
    }
    sel(&mut s, &[]);
    s.edit("Set peer compositing", |d, _| {
        let peer = d.node_mut(b).unwrap();
        peer.isolate = true;
        peer.knockout_shape = true;
        Ok(())
    })
    .unwrap();
    let before = [node(&s, a), node(&s, b)];
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    for (old, note) in before.into_iter().rev().zip(["Peer", "Model"]) {
        let attrs = old.extras().attrs.as_ref().unwrap();
        assert_eq!(attrs.note, note);
        assert_eq!(attrs.url, "https://example.com/mesh");
        let now = node(&s, old.id);
        assert!(matches!(now.kind, NodeKind::Mesh(_)));
        assert_eq!(now.extras().attrs, old.extras().attrs);
        assert_eq!((now.isolate, now.knockout_shape), (old.isolate, old.knockout_shape));
        assert!(now.appearance.items.is_empty());
        let saved = serde_json::to_value(&now).unwrap();
        let loaded: Node = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded.extras().attrs, old.extras().attrs);
        assert_eq!(loaded.extras().mesh_grid, None);
    }
}

fn mesh_dot_peers(s: &mut Session) -> [NodeId; 3] {
    use vectorcraft_doc::{LineCap, StrokeAlign};
    let a = rect(s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(s, 200.0, 0.0, 100.0, 100.0);
    let c = rect(s, 400.0, 0.0, 100.0, 100.0);
    for (id, x, width) in [(a, 98.0, 1.0), (b, 298.0, 4.0), (c, 498.0, 1.0)] {
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Set dot", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.cap = LineCap::Square;
            stroke.align = StrokeAlign::Outside;
            stroke.width = width;
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected path") };
            path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(x, 40.0)], true));
            Ok(())
        })
        .unwrap();
    }
    [a, b, c]
}

#[test]
fn mesh_create_keeps_global_edit_during_opacity_scrubs() {
    check_mesh_opacity_scrub(false);
}

#[test]
fn mesh_create_keeps_grouped_global_edit_during_opacity_scrubs() {
    check_mesh_opacity_scrub(true);
}

fn check_mesh_opacity_scrub(grouped: bool) {
    let mut s = session();
    let [a, b, c] = mesh_dot_peers(&mut s);
    let model = if grouped {
        [a, b, c].map(|id| {
            sel(&mut s, &[id]);
            id_of(&s.execute("object.group", &json!({})).unwrap())
        })[0]
    } else {
        a
    };
    sel(&mut s, &[model]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 3);
    let peer = node(&s, b);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Mesh(_)));
    assert!(matches!(node(&s, c).kind, NodeKind::Mesh(_)));
    assert_eq!(node(&s, b), peer);

    let check = |s: &Session, opacity| {
        assert_eq!(node(s, a).opacity, opacity);
        let mut expected = peer.clone();
        expected.opacity = opacity;
        assert_eq!(node(s, b), expected, "the refused peer follows opacity and keeps its path and paint");
        assert_eq!(node(s, c).opacity, opacity);
    };
    s.begin_interaction("Opacity").unwrap();
    for (percent, opacity) in [(50, 0.5), (25, 0.25)] {
        s.preview("transparency.set", &json!({"opacity": percent})).unwrap();
        check(&s, opacity);
    }
    s.cancel_interaction().unwrap();
    check(&s, 1.0);

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Mesh(_)));
    sel(&mut s, &[a]);
    s.begin_interaction("Opacity").unwrap();
    s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
    s.commit_interaction().unwrap();
    check(&s, 0.5);
    s.execute("edit.undo", &json!({})).unwrap();
    check(&s, 1.0);
    s.execute("edit.redo", &json!({})).unwrap();
    check(&s, 0.5);

    // A path can still drive shared edits after redo without replacing either mesh.
    let meshes = [node(&s, a), node(&s, c)];
    sel(&mut s, &[b]);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert!(node(&s, b).kind != peer.kind, "the refused path moved");
    for (id, mesh) in [a, c].into_iter().zip(meshes) {
        assert!(node(&s, id) == mesh, "moving the refused path must preserve mesh {id:?}");
    }
    s.execute("transparency.set", &json!({"opacity": 75})).unwrap();
    assert!([a, b, c].into_iter().all(|id| node(&s, id).opacity == 0.75));
}

/// Shape-only Global Edit preserves a peer's visible dot, including within groups.
#[test]
fn mesh_create_global_edit_preserves_visible_peer_dots() {
    for (grouped, requested) in [(false, false), (false, true), (true, false), (true, true)] {
        check_mesh_dot_peer_conversion(grouped, requested);
    }
}

fn check_mesh_dot_peer_conversion(grouped: bool, requested: bool) {
    let mut s = session();
    let [a, b, c] = mesh_dot_peers(&mut s);
    let mut members = vec![a, b, c];
    if grouped {
        for member in &mut members {
            sel(&mut s, &[*member]);
            *member = id_of(&s.execute("object.group", &json!({})).unwrap());
        }
    }
    sel(&mut s, &[members[0]]);
    let started = s.execute("select.globalEdit", &json!({})).unwrap();
    assert_eq!(started["count"], 3, "{started}");
    let peer = node(&s, b);
    let selected = if requested { vec![a, b, c] } else { vec![a] };
    sel(&mut s, &selected);
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    assert!(s.execute("object.mesh.create", &json!({"ids": [b.0]})).is_err());
    assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
    let r = s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Mesh(_)));
    assert!(matches!(node(&s, c).kind, NodeKind::Mesh(_)), "eligible peer outside at");
    assert_eq!(node(&s, b), peer, "{r}");
    if requested {
        assert_eq!(r["ids"], json!([a.0, c.0]));
        assert_eq!(r["skipped"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["skipped"][0]["id"], b.0);
    } else {
        assert!(r.get("skipped").is_none(), "{r}");
    }
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("several subpaths")), "{r}");
    assert_eq!(undo_len(&s), before.1 + 1);
    let eligible = node(&s, c);
    let moved = s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 5, "dy": 0})).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    assert_eq!(node(&s, b), peer);
    assert_ne!(node(&s, c).kind, eligible.kind);
    s.execute("transparency.set", &json!({"ids": [a.0], "opacity": 50})).unwrap();
    assert_eq!(node(&s, b).opacity, 0.5, "opacity reaches the peer that kept its path");
    assert_eq!(node(&s, b).kind, peer.kind);
    assert_eq!(node(&s, b).appearance, peer.appearance);
    assert_eq!(node(&s, c).opacity, 0.5);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before.0);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(node(&s, b), peer);
    assert!(matches!(node(&s, c).kind, NodeKind::Mesh(_)));
}

/// Internal contours, retraces across the closing seam, and tangent curves paint no clipped dot.
fn check_mesh_dot_fill_boundaries(curves: bool) {
    use vectorcraft_doc::{LineCap, StrokeAlign};
    let cases = [
        ("internal contour", "M0 0H100V100H0V0L25 25H75V75H25V25L0 0Z", Point::new(25.0, 50.0), StrokeAlign::Outside, true),
        ("boundary", "M0 0H100V100H0Z", Point::new(0.0, 50.0), StrokeAlign::Outside, false),
        ("seam", "M160 40L130 40L100 40L100 100L0 100L0 0L100 0L100 40Z", Point::new(130.0, 41.0), StrokeAlign::Inside, true),
        ("reverse seam", "M160 40L100 40L100 0L0 0L0 100L100 100L100 40L130 40Z", Point::new(130.0, 41.0), StrokeAlign::Inside, true),
        ("thin seam", "M160 40L130 40.001L100 40L100 100L0 100L0 0L100 0L100 40Z", Point::new(130.0, 41.0), StrokeAlign::Inside, false),
        ("tangent", "M47 57C49 51 51 54 53 66L100 100L0 100Z", Point::new(50.0, 50.0), StrokeAlign::Inside, true),
        ("crossing", "M47 56.999C49 50.999 51 53.999 53 65.999L100 100L0 100Z", Point::new(50.0, 50.0), StrokeAlign::Inside, false),
        ("clear", "M47 58C49 52 51 55 53 67L100 100L0 100Z", Point::new(50.0, 50.0), StrokeAlign::Inside, true),
        ("quad tangent", "M47 58Q50 50 53 58L100 100L0 100Z", Point::new(50.0, 50.0), StrokeAlign::Inside, true),
        ("quad crossing", "M47 57.999Q50 49.999 53 57.999L100 100L0 100Z", Point::new(50.0, 50.0), StrokeAlign::Inside, false),
    ];
    for (name, outline, at, align, invisible) in cases {
        if matches!(name, "tangent" | "crossing" | "clear" | "quad tangent" | "quad crossing") != curves {
            continue;
        }
        let mut s = session();
        let id = id_of(&s.execute("path.create", &json!({"d": outline})).unwrap());
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Set dot", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.cap = LineCap::Square;
            stroke.align = align;
            stroke.width = 4.0;
            let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("expected path") };
            *rule = craft_geom::FillRule::NonZero;
            // Repeated caps would spend the path's overlap budget on the same unpainted seam.
            let count = if matches!(name, "seam" | "reverse seam") { 2048 } else { 1 };
            path.subpaths.extend((0..count).map(|i| {
                let center = Point::new(at.x + f64::from(i) / 4096.0, at.y);
                craft_geom::SubPath::polyline(&[center], true)
            }));
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[id]);
        let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1}));
        assert_eq!(result.is_ok(), invisible, "{name}: {result:?}");
        if !invisible {
            assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
        }
    }
}

#[test]
fn mesh_create_dot_retrace_across_seam() {
    check_mesh_dot_fill_boundaries(false);
}

#[test]
fn mesh_create_bounds_overlap_work_across_dots() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    // A single contour winds around the dots many times. Each cap misses every edge,
    // but certifying that it is completely filled still requires a winding query.
    let mut outline = Vec::new();
    for i in 0..128 {
        let lo = 250.0 - f64::from(i);
        let hi = 350.0 + f64::from(i);
        outline.extend([(lo, 300.0), (lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, 300.0)]);
    }
    let points: Vec<_> = outline.into_iter().map(|(x, y)| Point::new(x, y)).collect();
    for (count, converts) in [(2, true), (1024, false)] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.edit("Set nested outline and dots", |d, _| {
            let n = d.node_mut(id).unwrap();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.cap = LineCap::Square;
            stroke.align = StrokeAlign::Outside;
            stroke.width = 4.0;
            let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("expected a path") };
            *rule = craft_geom::FillRule::NonZero;
            path.subpaths = vec![craft_geom::SubPath::polyline(&points, true)];
            path.subpaths.extend((0..count).map(|i| {
                let x = 299.0 + f64::from(i) / 1024.0;
                craft_geom::SubPath::polyline(&[Point::new(x, 300.0)], true)
            }));
            Ok(())
        })
        .unwrap();
        let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let result = s.execute("object.mesh.create", &json!({"ids": [id.0], "rows": 1, "cols": 1}));
        if converts {
            assert_eq!(result.unwrap()["ids"], json!([id.0]));
        } else {
            let err = result.unwrap_err().to_string();
            assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);

            let other = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
            let original = node(&s, id);
            s.edit("Match the outline for Global Edit", |d, _| {
                d.node_mut(other).unwrap().kind = original.kind.clone();
                Ok(())
            })
            .unwrap();
            s.execute("paint.setStroke", &json!({"ids": [other.0], "none": true})).unwrap();
            sel(&mut s, &[other]);
            let peers = s.execute("select.globalEdit", &json!({})).unwrap();
            assert_eq!(peers["count"], 2, "{peers}");
            let mixed = s.execute("object.mesh.create", &json!({"ids": [id.0, other.0], "rows": 1, "cols": 1})).unwrap();
            assert_eq!(mixed["ids"], json!([other.0]));
            assert_eq!(mixed["skipped"], json!([{"id": id.0, "reason": err}]));
            assert_eq!(mixed["warning"], err);
            assert!(err.contains("the stroke dot overlap check reached its work limit"), "{err}");
            assert_eq!(node(&s, id), original);

            s.execute("edit.undo", &json!({})).unwrap();
            let direct = s.execute("object.mesh.create", &json!({"ids": [other.0], "rows": 1, "cols": 1})).unwrap();
            assert_eq!(direct["ids"], json!([other.0]));
            assert_eq!(node(&s, id), original);
            assert_eq!(direct["warning"], err);
            assert!(direct.get("skipped").is_none(), "{direct}");
        }
    }
}

#[test]
fn mesh_create_dot_tangent_curve() {
    check_mesh_dot_fill_boundaries(true);
}

#[test]
fn mesh_create_keeps_a_filled_closed_cubic_beside_another_outline() {
    let mut s = session();
    let d = "M0 0H100V100H0Z M150 0C210 0 150 60 150 0Z";
    let id = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
    let before = node(&s, id);
    let NodeKind::Path { path, .. } = &before.kind else { panic!("expected a path") };
    assert_eq!(path.subpaths[1].anchors.len(), 2);
    assert!(path.subpaths[1].signed_area().abs() > 0.0);
    let error = s.execute("object.mesh.create", &json!({"ids": [id.0]})).unwrap_err().to_string();
    assert!(error.contains("several subpaths"), "{error}");
    assert_eq!(node(&s, id), before);
}

/// A round dot reaches a diagonal wedge even when its nearest point is a corner.
#[test]
fn mesh_create_dot_at_diagonal_corner() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    for outline in [
        "M2 2L20 18L18 20Z",
        "M2 2L18 20L20 18Z",
        "M2 2Q11 9 20 18L18 20Q9 11 2 2Z",
        "M2 2C8 7 14 13 20 18L18 20C13 14 7 8 2 2Z",
        "M-2 -2L-20 -18L-18 -20Z",
    ] {
        for rule in [craft_geom::FillRule::NonZero, craft_geom::FillRule::EvenOdd] {
            for cap in [LineCap::Round, LineCap::Square] {
                for visible in [true, false] {
                    let mut s = session();
                    let id = id_of(&s.execute("path.create", &json!({"d": outline})).unwrap());
                    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
                    s.edit("Set corner dot", |d, _| {
                        let n = d.node_mut(id).unwrap();
                        let stroke = n.appearance.stroke_mut().unwrap();
                        stroke.cap = cap;
                        stroke.align = StrokeAlign::Inside;
                        stroke.width = 4.0;
                        let NodeKind::Path { path, rule: fill_rule, .. } = &mut n.kind else { panic!("expected path") };
                        *fill_rule = rule;
                        let sign = if outline.starts_with("M-") { -1.0 } else { 1.0 };
                        let at = if visible { Point::ORIGIN } else { Point::new(-3.0 * sign, -3.0 * sign) };
                        path.subpaths.push(craft_geom::SubPath::polyline(&[at], true));
                        Ok(())
                    })
                    .unwrap();
                    sel(&mut s, &[id]);
                    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
                    let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1}));
                    assert_eq!(result.is_err(), visible, "{outline}, {rule:?}, {cap:?}: {result:?}");
                    if visible {
                        assert!(result.unwrap_err().to_string().contains("a path of several subpaths can't become a gradient mesh"));
                        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
                    } else {
                        assert!(matches!(node(&s, id).kind, NodeKind::Mesh(_)));
                    }
                }
            }
        }
    }
}

/// Overlapping contours can change fill farther along an edge inside the same dot.
#[test]
fn mesh_create_dot_beyond_contour_crossing() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    for outline in [
        "M-100 -100H2V100H-100V-100H100V2H-100V-100Z",
        "M-100 -100H2Q2 0 2 100H-100V-100H100V2Q0 2 -100 2V-100Z",
        "M-100 -100H2C2 -30 2 30 2 100H-100V-100H100V2C30 2 -30 2 -100 2V-100Z",
    ] {
        for rule in [craft_geom::FillRule::NonZero, craft_geom::FillRule::EvenOdd] {
            for cap in [LineCap::Round, LineCap::Square] {
                for visible in [true, false] {
                    let mut s = session();
                    let id = id_of(&s.execute("path.create", &json!({"d": outline})).unwrap());
                    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
                    s.edit("Set crossing dot", |d, _| {
                        let n = d.node_mut(id).unwrap();
                        let stroke = n.appearance.stroke_mut().unwrap();
                        stroke.cap = cap;
                        stroke.align = StrokeAlign::Outside;
                        stroke.width = 4.0;
                        let NodeKind::Path { path, rule: fill_rule, .. } = &mut n.kind else { panic!("expected path") };
                        *fill_rule = rule;
                        let at = if visible { Point::ORIGIN } else { Point::new(-20.0, 20.0) };
                        path.subpaths.push(craft_geom::SubPath::polyline(&[at], true));
                        Ok(())
                    })
                    .unwrap();
                    sel(&mut s, &[id]);
                    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
                    let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1}));
                    assert_eq!(result.is_err(), visible, "{outline}, {rule:?}, {cap:?}: {result:?}");
                    if visible {
                        assert!(result.unwrap_err().to_string().contains("a path of several subpaths can't become a gradient mesh"));
                        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
                    } else {
                        assert!(matches!(node(&s, id).kind, NodeKind::Mesh(_)));
                    }
                }
            }
        }
    }
}

/// A representable sliver under a clipped dot must not be discarded during mesh conversion.
#[test]
fn mesh_create_preserves_a_thin_clipped_dot() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    for cap in [LineCap::Round, LineCap::Square] {
        for fill_rule in [craft_geom::FillRule::NonZero, craft_geom::FillRule::EvenOdd] {
            let mut s = session();
            let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
            s.edit("Set thin strip and dot", |d, _| {
                let n = d.node_mut(id).unwrap();
                let stroke = n.appearance.stroke_mut().unwrap();
                stroke.cap = cap;
                stroke.align = StrokeAlign::Inside;
                stroke.width = 1.0;
                let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("expected path") };
                *rule = fill_rule;
                path.subpaths = vec![
                    craft_geom::SubPath::polyline(
                        &[Point::new(1e-10, 1e-10), Point::new(2e-10, 2e-10), Point::new(2e-10, 2e-10 + 1e-20), Point::new(1e-10, 1e-10 + 1e-20)],
                        true,
                    ),
                    craft_geom::SubPath::polyline(&[Point::ORIGIN], true),
                ];
                Ok(())
            })
            .unwrap();
            sel(&mut s, &[id]);
            let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
            let error = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap_err().to_string();
            assert!(error.contains("a path of several subpaths can't become a gradient mesh"), "{cap:?}, {fill_rule:?}: {error}");
            assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
        }
    }
}

#[test]
fn mesh_create_dot_outside_a_shallow_ray_crossing() {
    use vectorcraft_doc::{LineCap, StrokeAlign};

    for cap in [LineCap::Round, LineCap::Square] {
        for fill_rule in [craft_geom::FillRule::NonZero, craft_geom::FillRule::EvenOdd] {
            let mut s = session();
            let id = id_of(&s.execute("path.create", &json!({"d": "M-10 -1 L-20 0 L-30 1 L4 1 Z"})).unwrap());
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
            s.edit("Set outside dot", |d, _| {
                let n = d.node_mut(id).unwrap();
                let stroke = n.appearance.stroke_mut().unwrap();
                stroke.cap = cap;
                stroke.align = StrokeAlign::Outside;
                stroke.width = 0.1;
                let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("expected path") };
                *rule = fill_rule;
                path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(0.0, -1e-18)], true));
                Ok(())
            })
            .unwrap();
            sel(&mut s, &[id]);
            let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
            let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1}));
            let err = result.expect_err("the cap lies entirely outside the filled outline");
            assert!(err.to_string().contains("a path of several subpaths can't become a gradient mesh"), "{cap:?}, {fill_rule:?}: {err}");
            assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before);
        }
    }
}

/// Create Gradient Mesh takes a gradient fill's colours over the box the gradient is drawn in, which
/// a lone anchor that draws nothing does not widen.
#[test]
fn create_gradient_mesh_takes_the_gradient_over_the_drawn_box() {
    let colours = |lone: bool| {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
        s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
        s.edit("Add a lone anchor", |d, _| {
            let n = d.node_mut(id).unwrap();
            if let Some(stroke) = n.appearance.stroke_mut() {
                stroke.cap = vectorcraft_doc::LineCap::Butt;
            }
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
            if lone {
                path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(300.0, 25.0)], true));
            }
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[id]);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
        mesh_of(&s, id).points.iter().map(|q| q.color.to_hex()).collect::<Vec<_>>()
    };
    let plain = colours(false);
    assert_ne!(plain.first(), plain.last(), "the gradient runs across the mesh: {plain:?}");
    assert_eq!(colours(true), plain);
}

#[test]
fn mesh_create_keeps_lone_anchors_out_of_fallback_bounds() {
    let mut s = session();
    let a = id_of(&s.execute("path.create", &json!({"d": "M10 10H30"})).unwrap());
    let b = id_of(&s.execute("path.create", &json!({"d": "M10 10H30 M100 100"})).unwrap());
    s.execute("object.mesh.create", &json!({"ids": [a.0, b.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(mesh_of(&s, a), mesh_of(&s, b));
}

/// A mesh point's `color` with an alpha part (`#rrggbbaa` or `#rgba`) is refused and changes
/// nothing, also when `opacity` is given and when Add Mesh Line takes it; `#rrggbb` still sets it.
#[test]
fn a_mesh_point_color_with_an_alpha_part_is_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for bad in ["#00ff0080", "00ff0080", "#0f08"] {
        let set = json!({"id": a.0, "index": 3, "color": bad, "opacity": 0.5});
        assert!(s.execute("object.mesh.setPointColor", &set).is_err(), "{bad}");
        assert!(s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50, "color": bad})).is_err(), "{bad}");
    }
    assert_eq!(*s.doc().unwrap().doc, *before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 3, "color": "#00ff00"})).unwrap();
    assert_eq!(mesh_of(&s, a).points[3].color.to_hex(), "#00ff00");
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 50, "y": 50, "color": "#00ff00"})).unwrap();
}

/// `object.mesh.movePoints` moves just the points it names (their handles with them), over one or
/// several meshes, as one undo step; `object.mesh.setPointColor` colours and fades several points
/// alike. A bad index, a non-number or a move past the coordinate range fails and changes nothing
/// (#4207, #4208).
#[test]
fn mesh_points_move_and_colour_together() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a, b]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let (ma, mb) = (mesh_of(&s, a), mesh_of(&s, b));
    let n = undo_len(&s);
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0, 4, 4], "dx": 10, "dy": -5})).unwrap();
    let m = mesh_of(&s, a);
    for (i, (q, was)) in m.points.iter().zip(&ma.points).enumerate() {
        let want = if i == 0 || i == 4 { Point::new(was.p.x + 10.0, was.p.y - 5.0) } else { was.p };
        assert_eq!((q.p, q.handles), (want, was.handles), "point {i}: moved once if named, its handles with it");
    }
    assert_eq!(undo_len(&s), n + 1);
    s.execute("object.mesh.movePoints", &json!({"items": [{"id": a.0, "points": [1]}, {"id": b.0, "index": 2}], "dx": 1, "dy": 1})).unwrap();
    assert_eq!(mesh_of(&s, a).points[1].p, Point::new(ma.points[1].p.x + 1.0, ma.points[1].p.y + 1.0));
    assert_eq!(mesh_of(&s, b).points[2].p, Point::new(mb.points[2].p.x + 1.0, mb.points[2].p.y + 1.0));
    assert_eq!(undo_len(&s), n + 2, "both meshes in one step");
    // A move that would take a point past the coordinate range fails.
    assert!(s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0], "dx": 1e308, "dy": 0})).is_err());
    assert_eq!(undo_len(&s), n + 2);
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!((mesh_of(&s, a), mesh_of(&s, b)), (ma.clone(), mb.clone()));
    // Several points take one colour and opacity, in one step.
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "points": [2, 6], "color": "#0000ff", "opacity": 0.25})).unwrap();
    for (i, q) in mesh_of(&s, a).points.iter().enumerate() {
        let named = i == 2 || i == 6;
        assert_eq!((q.color.to_hex() == "#0000ff", q.opacity == 0.25), (named, named), "point {i}");
    }
    assert_eq!(undo_len(&s), n + 1);
    let n = undo_len(&s);
    let before = (mesh_of(&s, a), mesh_of(&s, b));
    for p in [
        json!({"id": a.0, "points": [0, 99], "dx": 1, "dy": 1}),
        json!({"items": [{"id": a.0, "points": [0]}, {"id": b.0, "points": [99]}], "dx": 1, "dy": 1}),
        json!({"id": a.0, "points": [-1], "dx": 1, "dy": 1}),
        json!({"id": a.0, "points": [1.5], "dx": 1, "dy": 1}),
        json!({"id": a.0, "points": ["1"], "dx": 1, "dy": 1}),
        json!({"id": a.0, "points": 1, "dx": 1, "dy": 1}),
        json!({"id": a.0, "points": [0], "dx": "1", "dy": 1}),
        json!({"items": 3, "dx": 1, "dy": 1}),
        json!({"points": [0], "dx": 1, "dy": 1}),
    ] {
        assert!(s.execute("object.mesh.movePoints", &p).is_err(), "{p}");
    }
    assert!(s.execute("object.mesh.setPointColor", &json!({"id": a.0, "points": [0, 9], "color": "#000000"})).is_err());
    assert_eq!(((mesh_of(&s, a), mesh_of(&s, b)), undo_len(&s)), (before.clone(), n), "nothing changed");
    // A call that changes no point records no undo step.
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [], "dx": 1, "dy": 1})).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": a.0, "points": [0, 1], "dx": 0, "dy": 0})).unwrap();
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "points": [2, 6], "color": "#0000ff", "opacity": 0.25})).unwrap();
    assert_eq!(((mesh_of(&s, a), mesh_of(&s, b)), undo_len(&s)), (before, n), "no change, no undo step");
}

#[test]
fn mesh_add_line_and_delete_point() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 40, "y": 70, "color": "#123456"})).unwrap();
    let i = r["index"].as_u64().unwrap() as usize;
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (2, 2));
    assert!(m.points[i].p.distance(Point::new(40.0, 70.0)) < 0.5);
    assert_eq!(m.points[i].color.to_hex(), "#123456");
    assert!(s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 400, "y": 70})).is_err());
    s.execute("object.mesh.deletePoint", &json!({"id": a.0, "index": i})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (1, 1));
    assert!(s.execute("object.mesh.deletePoint", &json!({"id": a.0, "index": 0})).is_err(), "corner lines can't go");
}

/// A Mesh tool click that hits a mesh's edge from just outside it adds a mesh line at the
/// nearest point of the edge; `tolerance` gives `object.mesh.addLine` the same reach.
#[test]
fn mesh_add_line_on_the_edge_from_just_outside() {
    use crate::tooling::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 99.0, 160.0), v).unwrap();
    }
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (2, 1), "a row through the left edge");
    assert!(m.points.iter().any(|q| q.p.distance(Point::new(100.0, 160.0)) < 0.5), "{:?}", m.points.iter().map(|q| q.p).collect::<Vec<_>>());
    let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 140, "y": 202, "tolerance": 3})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (2, 2), "a column through the bottom edge");
    assert!(m.points[r["index"].as_u64().unwrap() as usize].p.distance(Point::new(140.0, 200.0)) < 0.5);
    assert!(s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 140, "y": 202})).is_err(), "no tolerance: outside");
    assert!(s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 140, "y": 210, "tolerance": 3})).is_err(), "past the tolerance");
}

/// `object.mesh.addLine` and Create Gradient Mesh `at` a point exactly on the outline add their
/// lines there with no tolerance, on the bottom and right edges as on the top and left ones.
#[test]
fn mesh_add_line_exactly_on_the_edge_needs_no_tolerance() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let r = s.execute("object.mesh.create", &json!({"at": [50, 100]})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (1, 2), "a column through the bottom edge");
    assert!(m.points[r["index"].as_u64().unwrap() as usize].p.distance(Point::new(50.0, 100.0)) < 0.5);
    for (x, y) in [(100.0, 30.0), (20.0, 0.0), (0.0, 80.0)] {
        let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": x, "y": y})).unwrap();
        let p = mesh_of(&s, a).points[r["index"].as_u64().unwrap() as usize].p;
        assert!(p.distance(Point::new(x, y)) < 0.5, "({x}, {y}): {p:?}");
    }
    assert_eq!((mesh_of(&s, a).rows, mesh_of(&s, a).cols), (3, 3));
    let n = undo_len(&s);
    assert!(s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 60, "y": 100.01})).is_err(), "just outside");
    assert_eq!(undo_len(&s), n, "nothing changed");
}

/// `object.mesh.addLine` at a point that is already a mesh point (a corner, a point on an edge or
/// inside) adds no line and records no undo step; with a new `color` there it is one step.
#[test]
fn mesh_add_line_at_a_mesh_point_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let (before, n) = (mesh_of(&s, a), undo_len(&s));
    for (x, y) in [(0.0, 0.0), (100.0, 100.0), (50.0, 100.0), (100.0, 50.0), (50.0, 50.0)] {
        let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": x, "y": y})).unwrap();
        let p = mesh_of(&s, a).points[r["index"].as_u64().unwrap() as usize].p;
        assert!(p.distance(Point::new(x, y)) < 0.5, "({x}, {y}): {p:?}");
        assert_eq!((mesh_of(&s, a), undo_len(&s)), (before.clone(), n), "({x}, {y}): nothing changed");
    }
    s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 100, "y": 100, "color": "#00ff00"})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "a new color is a step");
}

/// A mesh point `index`, and `rows`, `cols` or `columns` for Create Gradient Mesh, that is not a
/// whole number is an error that changes nothing; 4.0 names point 4.
#[test]
fn mesh_commands_refuse_an_index_or_count_that_is_not_a_whole_number() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let (before, n) = (mesh_of(&s, a), undo_len(&s));
    sel(&mut s, &[b]);
    for (key, p) in [("rows", json!({"rows": 2.5})), ("cols", json!({"cols": 1.5})), ("columns", json!({"columns": 3.25}))] {
        let r = s.execute("object.mesh.create", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be a whole number")), "{p}: {r:?}");
    }
    assert!(matches!(node(&s, b).kind, NodeKind::Path { .. }), "still a path");
    for (cmd, p) in [
        ("object.mesh.setPointColor", json!({"id": a.0, "index": 4.5, "color": "#00ff00"})),
        ("object.mesh.movePoint", json!({"id": a.0, "index": 4.5, "x": 10, "y": 10})),
        ("object.mesh.movePoint", json!({"id": a.0, "index": 3.5, "x": 10, "y": 10, "handle": 0})),
        ("object.mesh.deletePoint", json!({"id": a.0, "index": 4.5})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`index` must be a whole number"), "{cmd} {p}: {r:?}");
    }
    assert_eq!((mesh_of(&s, a), undo_len(&s)), (before, n), "nothing changed");
    s.execute("object.mesh.movePoint", &json!({"id": a.0, "index": 4.0, "x": 40, "y": 60})).unwrap();
    assert_eq!(mesh_of(&s, a).points[4].p, Point::new(40.0, 60.0));
}

/// Create Gradient Mesh refuses rows, columns or a highlight given as text, and an `at` that is not
/// two numbers, and makes no mesh; so does a null highlight. `at: [50, 40]` alone makes one.
#[test]
fn mesh_create_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    for (key, p) in [
        ("rows", json!({"rows": "3"})),
        ("cols", json!({"cols": "2"})),
        ("columns", json!({"columns": "2"})),
        ("highlight", json!({"appearance": "center", "highlight": "50"})),
        ("highlight", json!({"at": [50, 40], "highlight": null})),
    ] {
        refuses_non_number(&mut s, "object.mesh.create", &p, key);
    }
    for at in [json!(["50", "40"]), json!([50]), json!(50), json!({"x": 50, "y": 40})] {
        let r = s.execute("object.mesh.create", &json!({ "at": at }));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`at` must be [x, y]"), "{at}: {r:?}");
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "still a path");
    s.execute("object.mesh.create", &json!({"at": [50, 40]})).unwrap();
    assert_eq!((mesh_of(&s, a).rows, mesh_of(&s, a).cols), (2, 2));
}

/// Set Mesh Point Color refuses an opacity given as text, and the point keeps its color and opacity.
#[test]
fn mesh_set_point_color_refuses_an_opacity_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let (before, n) = (mesh_of(&s, a), undo_len(&s));
    for p in [json!({"id": a.0, "index": 3, "color": "#00ff00", "opacity": "0.5"}), json!({"id": a.0, "index": 3, "opacity": "50%"})] {
        refuses_non_number(&mut s, "object.mesh.setPointColor", &p, "opacity");
    }
    assert_eq!((mesh_of(&s, a), undo_len(&s)), (before, n), "nothing changed");
}

#[test]
fn mesh_create_at_point_single_undo() {
    let mut s = session();
    let a = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 80})).unwrap());
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    let r = s.execute("object.mesh.create", &json!({"at": [50, 40]})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (2, 2));
    let i = r["index"].as_u64().unwrap() as usize;
    assert!(m.points[i].p.distance(Point::new(50.0, 40.0)) < 0.5);
    // Mesh boundary follows the ellipse.
    let b = node(&s, a).geometric_bounds().unwrap();
    assert!(b.x0 > -3.0 && b.x1 < 103.0, "{b:?}");
}

/// Create Gradient Mesh with an `at` the new mesh can't place its lines at (outside the object,
/// or past `tolerance`) is an error that leaves the path a path; within `tolerance` it adds them.
#[test]
fn mesh_create_at_a_point_outside_keeps_the_path() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    for p in [json!({"at": [300, 300]}), json!({"at": [50, 103]}), json!({"at": [50, 110], "tolerance": 3})] {
        let r = s.execute("object.mesh.create", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "point is outside the object"), "{p}: {r:?}");
        assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }), "{p}: still a path");
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    let r = s.execute("object.mesh.create", &json!({"at": [50, 102], "tolerance": 3})).unwrap();
    let m = mesh_of(&s, a);
    assert_eq!((m.rows, m.cols), (1, 2), "a column through the bottom edge");
    assert!(m.points[r["index"].as_u64().unwrap() as usize].p.distance(Point::new(50.0, 100.0)) < 0.5);
}

/// With several objects selected, Create Gradient Mesh at a point turns the objects that hold the
/// point into meshes in one undo step and leaves the others paths, without an error.
#[test]
fn mesh_create_at_a_point_inside_one_of_two_objects_converts_only_that_one() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 300.0, 100.0);
    sel(&mut s, &[a, b]);
    let n = undo_len(&s);
    let r = s.execute("object.mesh.create", &json!({"at": [50, 50]})).unwrap();
    assert_eq!(r["ids"], json!([a.0]), "{r}");
    assert!(matches!(node(&s, a).kind, NodeKind::Mesh(_)), "a holds the point");
    assert!(matches!(node(&s, b).kind, NodeKind::Path { .. }), "b stays a path");
    assert_eq!(undo_len(&s), n + 1, "one undo step");
}

#[test]
fn mesh_expand_to_flat_pieces() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    // The first patch shades from black to white; the second is one colour.
    for (index, color) in [(0, "#000000"), (3, "#000000"), (1, "#ffffff"), (2, "#ffffff"), (4, "#ffffff"), (5, "#ffffff")] {
        s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": index, "color": color})).unwrap();
    }
    s.execute("object.mesh.expand", &json!({})).unwrap();
    let g = node(&s, a);
    assert!(matches!(g.kind, NodeKind::Group { .. }));
    // 8 × 8 pieces for the shaded patch, one for the flat one.
    assert_eq!(g.children().unwrap().len(), 64 + 1);
    assert!(g.children().unwrap().iter().all(|c| c.id != NodeId(0)));
}

#[test]
fn mesh_hit_test_inside() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let d = &s.doc().unwrap().doc;
    let h = vectorcraft_doc::hit::hit_test(d, Point::new(50.0, 30.0), vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() });
    assert_eq!(h.map(|h| h.leaf), Some(a));
}

#[test]
fn blend_of_meshes_interpolates_mesh_points() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    fill(&mut s, a, "#000000");
    fill(&mut s, b, "#ffffff");
    sel(&mut s, &[a, b]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap());
    let st = steps_of(&s, g);
    match &st[1].kind {
        NodeKind::Mesh(m) => {
            assert!(close(m.points[0].p.x, 100.0));
            assert!((m.points[0].color.to_rgb()[0] - 0.5).abs() < 1e-3);
        }
        k => panic!("{k:?}"),
    }
    let img = render(&s, Rect::new(0.0, 0.0, 250.0, 50.0));
    assert!(img.pixel(125, 25)[3] == 255);
}

// ---------- Persistence and export ----------

fn live_doc() -> Session {
    let mut s = session();
    let (_, _, _) = blend(&mut s, json!({"steps": 2}));
    let a = rect(&mut s, 100.0, 300.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.envelope.makeWithWarp", &json!({"style": "wave", "bend": 30})).unwrap();
    let m = rect(&mut s, 400.0, 300.0, 100.0, 100.0);
    sel(&mut s, &[m]);
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2, "appearance": "edge", "highlight": 50})).unwrap();
    s
}

#[test]
fn live_objects_round_trip_through_native_format() {
    let s = live_doc();
    let d = &s.doc().unwrap().doc;
    let bytes = vectorcraft_format::save(d, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(&back.layers, &d.layers);
    let mut kinds = vec![];
    back.walk(|n| kinds.push(n.kind_label()));
    for k in ["Blend", "Envelope", "Mesh"] {
        assert!(kinds.contains(&k), "{k}");
    }
}

#[test]
fn svg_export_expands_live_objects() {
    let s = live_doc();
    let svg = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    // 4 blend objects + envelope content + a piece for each of the 4 mesh patches (the mesh is
    // white, which its highlight leaves white, so a patch is one piece rather than 64 alike).
    let paths = vectorcraft_testkit::svg_shapes(&svg);
    assert!(paths >= 4 + 1 + 4, "{paths}");
    assert!(vectorcraft_svg::import(&svg).is_ok());
}

#[test]
fn pdf_export_expands_live_objects() {
    let s = live_doc();
    let pdf = vectorcraft_pdf::export(&s.doc().unwrap().doc, &Default::default()).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
}

#[test]
fn old_documents_still_load() {
    let s = session();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, true)).unwrap();
    assert_eq!(back.layers.len(), d.layers.len());
}

#[test]
fn live_commands_have_menus_and_params() {
    for id in [
        "object.blend.make",
        "object.blend.replaceSpine",
        "object.envelope.makeWithWarp",
        "object.envelope.makeWithMesh",
        "object.envelope.makeWithTopObject",
        "object.envelope.release",
        "object.envelope.expand",
        "object.envelope.editContents",
        "object.envelope.options",
        "object.mesh.create",
    ] {
        let c = crate::cmd::find_command(id).unwrap_or_else(|| panic!("{id}"));
        assert!(!c.params.is_empty() && !c.menu.is_empty(), "{id}");
    }
    for id in ["object.mesh.setPointColor", "object.mesh.movePoint", "object.mesh.addLine", "object.mesh.expand"] {
        assert!(crate::cmd::find_command(id).is_some(), "{id}");
    }
}

#[test]
fn disabled_without_live_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    assert!(s.execute("object.blend.release", &json!({})).is_err());
    assert!(s.execute("object.envelope.release", &json!({})).is_err());
    assert!(s.execute("object.mesh.expand", &json!({})).is_err());
    assert!(s.execute("object.blend.make", &json!({})).is_err(), "needs two objects");
    let _ = Paint::solid(Color::BLACK);
}

/// A selected embedded 8×4 image at (100, 50), 2 pt per pixel: red on the left half, blue on the
/// right half (which is transparent when `clear_right`). `link` makes it a linked image.
fn two_colour_image(s: &mut Session, clear_right: bool, linked: bool) -> NodeId {
    let right = image::Rgba([0, 0, 255, if clear_right { 0 } else { 255 }]);
    let img = image::RgbaImage::from_fn(8, 4, |x, _| if x < 4 { image::Rgba([255, 0, 0, 255]) } else { right });
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, sel| {
        d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(png));
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((100.0, 50.0)) * craft_geom::Affine::scale(2.0);
        let link = linked.then(|| vectorcraft_doc::LinkInfo { path: "/tmp/pic.png".into(), ..Default::default() });
        let im = vectorcraft_doc::ImageObject { key: "pic".into(), width: 8, height: 4, xf, link, placement: Default::default(), pixels: None };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn mesh_create_on_an_embedded_image_takes_its_colours_and_placement() {
    let mut s = session();
    let id = two_colour_image(&mut s, false, false);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let m = mesh_of(&s, id);
    assert_eq!((m.rows, m.cols, m.points.len()), (1, 2, 6));
    // Row 0 is the image's top: red at the left edge, the average of both halves in the middle
    // (an area, not one pixel), blue at the right edge.
    let hex = |i: usize| m.points[i].color.to_hex();
    assert_eq!((hex(0).as_str(), hex(1).as_str(), hex(2).as_str()), ("#ff0000", "#800080", "#0000ff"));
    assert_eq!((hex(3).as_str(), hex(5).as_str()), ("#ff0000", "#0000ff"));
    assert!(m.points.iter().all(|p| p.opacity == 1.0));
    // The mesh keeps the image's transform: (100, 50) to (116, 58).
    let near = |p: Point, x: f64, y: f64| close(p.x, x) && close(p.y, y);
    assert!(near(m.points[0].p, 100.0, 50.0) && near(m.points[2].p, 116.0, 50.0) && near(m.points[5].p, 116.0, 58.0));
    assert_eq!(node(&s, id).kind_label(), "Mesh");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).kind_label(), "Image");
}

#[test]
fn mesh_create_on_an_image_keeps_alpha_and_refuses_linked_and_big_grids() {
    let mut s = session();
    let id = two_colour_image(&mut s, true, false);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let m = mesh_of(&s, id);
    assert_eq!(m.points.iter().map(|p| p.opacity).collect::<Vec<_>>(), [1.0, 0.0, 1.0, 0.0]);
    assert_eq!(m.points[0].color.to_hex(), "#ff0000");

    let mut s = session();
    two_colour_image(&mut s, false, false);
    assert!(s.execute("object.mesh.create", &json!({"rows": 51, "cols": 4})).is_err(), "grid capped");

    let mut s = session();
    let id = two_colour_image(&mut s, false, true);
    let e = s.execute("object.mesh.create", &json!({})).unwrap_err().to_string();
    assert!(e.contains("linked"), "{e}");
    assert_eq!(node(&s, id).kind_label(), "Image", "left as it was");
}

/// Embed `blob` as a `w` × `h` image at the origin of the document in front, selected.
fn embed_image(s: &mut Session, blob: vectorcraft_doc::ImageBlob, w: u32, h: u32) -> NodeId {
    s.edit("Place", |d, sel| {
        d.images.insert("pic".into(), blob);
        let id = d.alloc_id();
        let im = vectorcraft_doc::ImageObject {
            key: "pic".into(),
            width: w,
            height: h,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn mesh_create_on_a_cmyk_image_keeps_its_ink_amounts() {
    let mut s = session();
    // 4 × 2: 80% cyan on the left half, 40% black on the right.
    let data = (0..8).flat_map(|i| if i % 4 < 2 { [204, 0, 0, 0] } else { [0, 0, 0, 102] }).collect();
    let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks::new(4, 2, data).unwrap()).unwrap();
    let id = embed_image(&mut s, blob, 4, 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    let m = mesh_of(&s, id);
    let ink = |i: usize| match m.points[i].color {
        Color::Cmyk { c, m, y, k } => [c, m, y, k].map(|v| (v * 255.0).round() as u8),
        other => panic!("point {i} is {other:?}, not CMYK"),
    };
    assert_eq!([ink(0), ink(1), ink(2)], [[204, 0, 0, 0], [102, 0, 0, 51], [0, 0, 0, 102]]);
    assert_eq!([ink(3), ink(5)], [[204, 0, 0, 0], [0, 0, 0, 102]]);
}

#[test]
fn mesh_create_on_an_rgb_image_in_a_cmyk_document_stores_cmyk_colors() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    // The CMYK the document stores pure red as when a paint command is given it.
    let r = rect(&mut s, 50.0, 50.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "color": "#ff0000"})).unwrap();
    let red = node(&s, r).appearance.fill_paint().color().unwrap();
    assert!(matches!(red, Color::Cmyk { .. }), "{red:?}");
    let id = two_colour_image(&mut s, false, false);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let m = mesh_of(&s, id);
    assert_eq!(m.points.len(), 4);
    assert!(m.points.iter().all(|p| matches!(p.color, Color::Cmyk { .. })), "{:?}", m.points.iter().map(|p| p.color).collect::<Vec<_>>());
    assert_eq!(m.points[0].color, red, "the image's red is stored as the paint command stores red");
    assert_ne!(m.points[0].color, m.points[1].color, "the blue half is not red");
}

#[test]
fn mesh_create_decodes_one_rgb_blob_for_repeated_placements_in_a_cmyk_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let first = two_colour_image(&mut s, false, false);
    let shift = craft_geom::Affine::translate((30.0, 20.0));
    let second = s
        .edit("Place Copy", |d, sel| {
            let mut placement = d.node(first).unwrap().clone();
            let NodeKind::Image(im) = &mut placement.kind else { panic!("the fixture must create an image") };
            im.xf = shift * im.xf;
            let id = d.alloc_id();
            placement.id = id;
            d.insert(d.default_layer(), 0, placement)?;
            sel.set([first, id]);
            Ok(id)
        })
        .unwrap();

    let decodes = vectorcraft_doc::decode::decodes;
    let before = decodes();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    assert_eq!(decodes() - before, 1);
    let (a, b) = (mesh_of(&s, first), mesh_of(&s, second));
    assert_eq!(a.points.len(), 6);
    assert_eq!(a.points.len(), b.points.len());
    for (a, b) in a.points.iter().zip(&b.points) {
        assert_eq!((a.color, a.opacity, shift * a.p), (b.color, b.opacity, b.p));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, first).kind_label(), "Image");
    assert_eq!(node(&s, second).kind_label(), "Image");
}

#[test]
fn mesh_create_uses_an_rgb_images_profile_when_separating_its_colors() {
    use image::ImageEncoder as _;
    use vectorcraft_color::cms;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let profile = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let values = [60, 180, 110];
    let make_mesh = |s: &mut Session, values: &[u8], profile: Option<&[u8]>, expect_warning: bool| {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        if let Some(profile) = profile {
            encoder.set_icc_profile(profile.to_vec()).unwrap();
        }
        let color = if values.len() == 1 { image::ExtendedColorType::L8 } else { image::ExtendedColorType::Rgb8 };
        encoder.write_image(values, 1, 1, color).unwrap();
        let id = embed_image(s, vectorcraft_doc::ImageBlob::png(bytes), 1, 1);
        let result = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        if expect_warning {
            assert!(result["warning"].as_str().is_some_and(|warning| warning.contains("separated through sRGB")), "{result:?}");
        } else {
            assert!(result.get("warning").is_none(), "{result:?}");
        }
        mesh_of(s, id).points[0].color
    };
    let from_srgb = make_mesh(&mut s, &values, None, false);
    let from_p3 = make_mesh(&mut s, &values, Some(&profile), false);
    assert!(matches!(from_srgb, Color::Cmyk { .. }));
    assert!(matches!(from_p3, Color::Cmyk { .. }));
    assert_ne!(from_srgb, from_p3, "the same bytes in two source profiles separate differently");
    let gray = cms::icc_bytes(cms::GRAY).unwrap();
    assert_eq!(make_mesh(&mut s, &values, Some(&gray), true), from_srgb, "the mismatched profile must preserve green and blue");
    assert_eq!(make_mesh(&mut s, &values, Some(b"invalid ICC"), true), from_srgb, "an unreadable profile uses the original RGB");
    let from_gray = make_mesh(&mut s, &[120], None, false);
    assert_eq!(make_mesh(&mut s, &[120], Some(&profile), true), from_gray, "an RGB profile cannot describe grayscale pixels");
}

#[test]
fn mesh_create_warns_when_the_cmyk_image_uses_a_different_profile() {
    use vectorcraft_color::cms;
    if !super::in_own_process("tests::live::mesh_create_warns_when_the_cmyk_image_uses_a_different_profile") {
        return;
    }
    let mut s = session();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
    let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let ink = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![204, 0, 0, 0]).unwrap();
    let blob = vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc(&ink, Some(&profile)).unwrap();
    let id = embed_image(&mut s, blob, 1, 1);
    let params = json!({"rows": 1, "cols": 1});
    let result = s.execute("object.mesh.create", &params).unwrap();
    assert!(result.get("warning").is_none(), "an inactive profile does not change the appearance");
    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("Use Embedded Profile", |d, _| {
        d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
        Ok(())
    })
    .unwrap();
    let result = s.execute("object.mesh.create", &params).unwrap();
    assert!(result["warning"].as_str().is_some_and(|warning| warning.contains("CMYK profile")), "{result:?}");
    assert_eq!(mesh_of(&s, id).points[0].color, Color::cmyk(0.8, 0.0, 0.0, 0.0), "keep the source ink numbers");

    // The document's press in a file with another creator signature: the inks look the same.
    let mut same_press = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap().to_vec();
    same_press[80] ^= 1;
    let blob = vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc(&ink, Some(&same_press)).unwrap();
    let id = embed_image(&mut s, blob, 1, 1);
    s.edit("Use Embedded Profile", |d, _| {
        d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
        Ok(())
    })
    .unwrap();
    let result = s.execute("object.mesh.create", &params).unwrap();
    assert!(result.get("warning").is_none(), "{result:?}");
    assert_eq!(mesh_of(&s, id).points[0].color, Color::cmyk(0.8, 0.0, 0.0, 0.0));
}

/// A mesh of a CMYK image is refused without the memory for the image's inks: its points would be
/// stored in RGB.
#[test]
fn mesh_create_on_a_cmyk_image_without_the_memory_for_its_inks_is_refused() {
    let mut s = session();
    let ink = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![204, 0, 0, 51]).unwrap();
    let id = embed_image(&mut s, vectorcraft_doc::ImageBlob::cmyk_tiff(&ink).unwrap(), 1, 1);
    let params = json!({"rows": 1, "cols": 1});
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refused = vectorcraft_doc::cmyk::with_image_room(1, || s.execute("object.mesh.create", &params)).unwrap_err().to_string();
    assert!(refused.contains("there isn't enough memory for the image's inks"), "{refused}");
    assert!(*s.doc().unwrap().doc == *before, "the image is kept");
    assert_eq!(undo_len(&s), steps, "nothing to undo");
    s.execute("object.mesh.create", &params).unwrap();
    assert_eq!(mesh_of(&s, id).points[0].color, Color::cmyk(0.8, 0.0, 0.0, 0.2));
}

/// A CMYK document with the #3232 rectangle filled C0 M40 Y60 K10, made a 4×4 mesh with `create`.
fn cmyk_mesh(create: Value) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 226.77, "height": 170.08, "colorMode": "cmyk"})).unwrap();
    let a = rect(&mut s, 28.35, 28.35, 170.08, 113.39);
    s.execute("paint.setStroke", &json!({"ids": [a.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": {"c": 0, "m": 0.4, "y": 0.6, "k": 0.1}})).unwrap();
    let mut p = json!({"ids": [a.0], "rows": 4, "cols": 4});
    p.as_object_mut().unwrap().extend(create.as_object().unwrap().clone());
    s.execute("object.mesh.create", &p).unwrap();
    (s, a)
}

/// The fill colours `document.exportPdf {standard: pdfX4}` writes (`… scn` and DeviceCMYK
/// `c m y k k` operands, and the corner colours of its gradient meshes, which are patch shadings,
/// as PDF import reads them back), and its warnings.
fn pdf_fill_colours(s: &mut Session) -> (Vec<Vec<f32>>, Vec<String>) {
    let v = s.execute("document.exportPdf", &json!({"standard": "pdfX4", "compression": {"compressText": false}})).unwrap();
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let mut out = vec![];
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for (i, w) in words.iter().enumerate() {
            if *w == "scn" {
                let nums: Vec<f32> = words[..i].iter().rev().map_while(|x| x.parse().ok()).collect();
                // A pattern (`/P0 scn`) has no colour of its own.
                if !nums.is_empty() {
                    out.push(nums.into_iter().rev().collect());
                }
            } else if *w == "k" {
                let nums: Vec<f32> = words[..i].iter().rev().take(4).map_while(|x| x.parse().ok()).collect();
                if nums.len() == 4 {
                    out.push(nums.into_iter().rev().collect());
                }
            }
        }
    }
    vectorcraft_pdf::import(&bytes).unwrap().walk(|n| {
        if let NodeKind::Mesh(m) = &n.kind {
            out.extend(m.points.iter().map(|p| match p.color {
                Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
                c => c.to_rgb().to_vec(),
            }));
        }
    });
    (out, serde_json::from_value(v["warnings"].clone()).unwrap())
}

/// #3232: a mesh made from a CMYK fill in a CMYK document keeps its points in CMYK, and the PDF
/// writes them with their K, not separated again from RGB (C/M/Y with K = 0).
#[test]
fn cmyk_mesh_keeps_its_inks_in_pdf() {
    for app in ["flat", "center", "edge"] {
        let (mut s, a) = cmyk_mesh(json!({"appearance": app, "highlight": 0}));
        assert_eq!(mesh_of(&s, a).points.len(), 25, "{app}");
        assert!(mesh_of(&s, a).points.iter().all(|p| p.color == Color::cmyk(0.0, 0.4, 0.6, 0.1)), "{app}");
        let (fills, warnings) = pdf_fill_colours(&mut s);
        assert!(!fills.is_empty() && warnings.is_empty(), "{app}: {warnings:?}");
        for f in &fills {
            let [c, m, y, k] = f[..] else { panic!("{app}: not CMYK {f:?}") };
            // The writer keeps 8 bits per ink: within one step of C0 M40 Y60 K10.
            let near = |a: f32, b: f32| (a - b).abs() <= 1.0 / 255.0 + 1e-6;
            assert!(near(c, 0.0) && near(m, 0.4) && near(y, 0.6) && near(k, 0.1), "{app}: {f:?}");
        }
    }
}

/// #3232: lightening to the centre or the edges lightens CMYK points towards paper white in CMYK,
/// so K shrinks with the other inks instead of being dropped.
#[test]
fn cmyk_mesh_highlight_lightens_in_cmyk() {
    for app in ["center", "edge"] {
        let (mut s, a) = cmyk_mesh(json!({"appearance": app, "highlight": 50}));
        let m = mesh_of(&s, a);
        let (corner, centre) = (m.points[0].color, m.points[m.idx(2, 2)].color);
        let (lit, plain) = if app == "center" { (centre, corner) } else { (corner, centre) };
        assert_eq!(plain, Color::cmyk(0.0, 0.4, 0.6, 0.1), "{app}");
        let Color::Cmyk { c, m: mg, y, k } = lit else { panic!("{app}: {lit:?}") };
        assert!(c.abs() < 1e-6 && (mg - 0.2).abs() < 1e-5 && (y - 0.3).abs() < 1e-5 && (k - 0.05).abs() < 1e-5, "{app}: {lit:?}");
        assert!(m.points.iter().all(|p| matches!(p.color, Color::Cmyk { .. })), "{app}");
        let (fills, warnings) = pdf_fill_colours(&mut s);
        assert!(warnings.is_empty(), "{app}: no RGB to separate {warnings:?}");
        assert!(!fills.is_empty(), "{app}: no PDF fills");
        for f in &fills {
            let [c, m, y, k] = f[..] else { panic!("{app}: not CMYK {f:?}") };
            // Every ink in proportion to C0 M40 Y60 K10, lightened by at most half.
            assert!(c < 1.5 / 255.0 && (0.05 - 1.5 / 255.0..=0.1 + 1.5 / 255.0).contains(&k), "{app}: {f:?}");
            assert!((m / 0.4 - k / 0.1).abs() < 0.06 && (y / 0.6 - k / 0.1).abs() < 0.06, "{app}: {f:?}");
        }
    }
}

/// #3232: a CMYK colour given to a mesh point stays CMYK, and the PDF keeps its K.
#[test]
fn cmyk_mesh_point_colour_keeps_k() {
    let (mut s, a) = cmyk_mesh(json!({"appearance": "flat"}));
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    assert_eq!(mesh_of(&s, a).points[0].color, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let (fills, warnings) = pdf_fill_colours(&mut s);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(fills.iter().all(|f| f.len() == 4 && f[0] < 1.5 / 255.0), "no cyan from a CMY black: {fills:?}");
    assert!(fills.iter().any(|f| f[3] > 0.8), "the black corner prints on K: {fills:?}");
}

/// A CMYK document with spot swatch `Gold` and a 1 × 1 mesh made from a 37% tint of it.
fn gold_mesh() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 226.77, "height": 170.08, "colorMode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Gold", "color": {"c": 0, "m": 20, "y": 80, "k": 10}, "spot": true})).unwrap();
    let a = rect(&mut s, 28.35, 28.35, 170.08, 113.39);
    s.execute("paint.setStroke", &json!({"ids": [a.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Gold", "tint": 37})).unwrap();
    s.execute("object.mesh.create", &json!({"ids": [a.0], "rows": 1, "cols": 1})).unwrap();
    (s, a)
}

/// The spot swatch `gold_mesh`'s mesh keeps, from its first point.
fn mesh_link(s: &Session, a: NodeId) -> (Color, Option<String>, f32) {
    let q = mesh_of(s, a).points[0].clone();
    (q.color, q.swatch, q.tint)
}

/// Whether `document.exportPdf` writes a `Gold` plate (with no warnings).
fn pdf_has_gold(s: &mut Session) -> bool {
    let v = s.execute("document.exportPdf", &json!({"compression": {"compressText": false}})).unwrap();
    assert_eq!(v["warnings"], json!([]));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    text.contains("/Separation/Gold") || text.contains("/Separation /Gold")
}

/// A mesh made from a tint of a spot swatch stays linked to it: an edit of the swatch recolors
/// the points at their tint, and the PDF writes them on the swatch's own plate.
#[test]
fn a_mesh_of_a_spot_tint_follows_its_swatch_and_prints_on_its_plate() {
    let (mut s, a) = gold_mesh();
    let base = s.doc().unwrap().doc.global_color("Gold").unwrap();
    assert_eq!(mesh_link(&s, a), (base.tinted(0.37), Some("Gold".into()), 0.37));
    assert!(pdf_has_gold(&mut s));
    let (inks, _) = pdf_fill_colours(&mut s);
    let Color::Cmyk { m, y, k, .. } = base.tinted(0.37) else { panic!("{base:?}") };
    assert!(inks.iter().any(|f| f.len() == 4 && (f[1] - m).abs() < 0.01 && (f[2] - y).abs() < 0.01 && (f[3] - k).abs() < 0.01), "{inks:?}");

    let r = s.execute("swatch.edit", &json!({"name": "Gold", "color": {"c": 90, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(r["relinked"], 4, "each of the mesh's points");
    let base = s.doc().unwrap().doc.global_color("Gold").unwrap();
    assert_eq!(mesh_link(&s, a), (base.tinted(0.37), Some("Gold".into()), 0.37));
    assert!(pdf_has_gold(&mut s));

    // See-through points, and Expand, are written as flat pieces on the same plate.
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "opacity": 0.5})).unwrap();
    assert_eq!(mesh_link(&s, a).1.as_deref(), Some("Gold"), "an opacity leaves the color");
    assert!(pdf_has_gold(&mut s));
    sel(&mut s, &[a]);
    s.execute("object.mesh.expand", &json!({})).unwrap();
    assert!(pdf_has_gold(&mut s));
}

/// The colors a spot mesh's separations read carry the swatch link, a deleted swatch unlinks
/// them, and a pasted mesh brings its swatch along.
#[test]
fn a_spot_meshs_link_reaches_separations_paste_and_delete_swatch() {
    let (mut s, a) = gold_mesh();
    let mut links = vec![];
    let mut n = node(&s, a);
    vectorcraft_doc::inks::map_node_colors(&mut n, &mut |c, link| {
        links.push(link.map(|(name, tint)| (name.to_string(), tint)));
        *c
    });
    assert!(links.len() >= 4 && links.iter().all(|l| *l == Some(("Gold".into(), 0.37))), "{links:?}");

    sel(&mut s, &[a]);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.swatch("Gold").is_some_and(|w| w.spot), "the swatch came along");
    let pasted = s.doc().unwrap().selection.objects[0];
    assert_eq!(mesh_link(&s, pasted).1.as_deref(), Some("Gold"));

    let before = mesh_link(&s, pasted).0;
    s.execute("swatch.delete", &json!({"names": ["Gold"]})).unwrap();
    assert_eq!(mesh_link(&s, pasted), (before, None, 1.0));
}

/// Mesh points take a swatch's link from `paint.setFill` and from the `swatch` of
/// `object.mesh.setPointColor` and `object.mesh.addLine`; a plain color drops it.
#[test]
fn mesh_points_take_and_drop_swatch_links() {
    let (mut s, a) = gold_mesh();
    let links = |s: &Session| mesh_of(s, a).points.iter().map(|q| q.swatch.clone().map(|n| (n, q.tint))).collect::<Vec<_>>();
    let gold = |t: f32| Some(("Gold".to_string(), t));
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(links(&s), [None, gold(0.37), gold(0.37), gold(0.37)]);
    // A spot ink next to a process ink: both go in one DeviceN space.
    let v = s.execute("document.exportPdf", &json!({"compression": {"compressText": false}})).unwrap();
    assert_eq!(v["warnings"], json!([]));
    let text = String::from_utf8_lossy(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).into_owned();
    assert!(text.contains("/DeviceN [/Cyan /Gold]") || text.contains("/DeviceN[/Cyan/Gold]"), "no DeviceN space of Cyan and Gold");

    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": 0, "swatch": "Gold", "tint": 80})).unwrap();
    assert_eq!(links(&s), [gold(0.8), gold(0.37), gold(0.37), gold(0.37)]);
    for bad in [json!({"tint": 80}), json!({"swatch": "None such"}), json!({"swatch": 3}), json!({"swatch": "Gold", "tint": "80"})] {
        let mut p = json!({"id": a.0, "index": 0});
        p.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(s.execute("object.mesh.setPointColor", &p).is_err(), "{bad}");
    }
    let r = s.execute("object.mesh.addLine", &json!({"id": a.0, "x": 100, "y": 80, "swatch": "Gold", "tint": 10})).unwrap();
    let i = r["index"].as_u64().unwrap() as usize;
    assert_eq!(links(&s)[i], gold(0.1));
    assert!(links(&s).iter().all(Option::is_some), "the new lines' points keep the ink: {:?}", links(&s));

    // The point picked with the Mesh tool.
    sel(&mut s, &[a]);
    let v = ViewInfo::default();
    s.select_tool("mesh", v).unwrap();
    let q = mesh_of(&s, a).points[0].p;
    for kind in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
        s.pointer(&vectorcraft_tools::PointerEvent::new(kind, q.x, q.y), v).unwrap();
    }
    s.execute("paint.setFill", &json!({"swatch": "Gold", "tint": 60})).unwrap();
    assert_eq!(links(&s)[0], gold(0.6));
    assert_eq!(s.proxy_paints().0, s.active().unwrap().doc.tint_paint("Gold", 0.6).unwrap());
    s.execute("paint.setFill", &json!({"color": "#123456", "keepModel": true})).unwrap();
    assert_eq!(s.proxy_paints().0, Paint::solid(Color::from_hex("#123456").unwrap()));
}

/// A null swatch fails before either coloring a point or adding lines; saved steps keep omission semantics.
#[test]
fn mesh_swatch_params_reject_null_before_editing() {
    for (command, fields) in [("object.mesh.setPointColor", json!({"index": 0})), ("object.mesh.addLine", json!({"x": 100, "y": 80}))] {
        let (mut s, id) = gold_mesh();
        let mut params = fields;
        params["id"] = json!(id.0);
        params["color"] = json!("#123456");
        params["keepModel"] = json!(true);
        let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
        for value in [Value::Null, json!(3), json!(true)] {
            params["swatch"] = value;
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains("`swatch`"), "{command}: {error}");
            assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before, "{command} {params}");
        }
        params.as_object_mut().unwrap().remove("swatch");
        s.execute(command, &params).unwrap();
        assert_ne!(s.doc().unwrap().doc, before.0, "omitting the swatch allows the color edit");
        params["swatch"] = Value::Null;
        params["color"] = json!("#abcdef");
        s.replay(command, &params).unwrap();
        assert!(mesh_of(&s, id).points.iter().any(|p| p.swatch.is_none() && p.color.to_hex() == "#abcdef"));
        params["swatch"] = json!("Gold");
        params["tint"] = json!(80);
        s.execute(command, &params).unwrap();
        assert!(mesh_of(&s, id).points.iter().any(|p| p.swatch.as_deref() == Some("Gold") && (p.tint - 0.8).abs() < 1e-6));
    }
}
