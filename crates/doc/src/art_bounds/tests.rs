use craft_geom::{Affine, Point, shapes};
use vectorcraft_color::{Color, Paint};

use super::*;
use crate::{Appearance, Effect, LineCap, NodeKind, RepeatSpec, SYMBOL_NINE_SLICE, SYMBOL_SIZES, Symbol, SymbolNineSlice};

/// How many objects `f` measures.
fn measured<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let before = visual_boxes_measured();
    let r = f();
    (r, visual_boxes_measured() - before)
}

/// The box `kept` measures for `d`, which is [`Document::art_bounds`], and how many objects it measured.
fn measure(kept: &mut KeptArtBounds, d: &Document, what: &str) -> usize {
    let (rect, count) = measured(|| kept.measure(d, 0));
    assert_eq!(rect, d.art_bounds(), "{what}");
    count
}

fn rect(d: &mut Document, x: f64, y: f64) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 10.0, y + 8.0)), Appearance::default_art())
}

/// A triangle, whose turned box is smaller than its box turned.
fn triangle(d: &mut Document) -> Node {
    let points = [Point::ZERO, Point::new(60.0, 0.0), Point::new(0.0, 60.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    Node::path(d.alloc_id(), path, Appearance::default_art())
}

/// Adds `n` rectangles in a row from `x` on to `parent`, and returns their ids.
fn row(d: &mut Document, parent: NodeId, n: usize, x: f64) -> Vec<NodeId> {
    (0..n)
        .map(|i| {
            let r = rect(d, x + 12.0 * i as f64, 0.0);
            let at = d.node(parent).unwrap().children().unwrap().len();
            d.insert(Some(parent), at, r).unwrap()
        })
        .collect()
}

fn group(d: &mut Document, n: usize, x: f64) -> (NodeId, Vec<NodeId>) {
    let (layer, g) = (d.layers[0].id, Node::group(d.alloc_id(), vec![]));
    let at = d.layers[0].children().unwrap().len();
    let g = d.insert(Some(layer), at, g).unwrap();
    (g, row(d, g, n, x))
}

fn move_by(d: &mut Document, id: NodeId, by: (f64, f64)) {
    d.node_mut(id).unwrap().transform(Affine::translate(by), true);
}

/// Moving one of 5,000 objects 20 times measures the object 20 times. Deleting an object, changing
/// the order and going back to an earlier version measure nothing that stayed the same.
#[test]
fn an_edit_measures_the_changed_objects_only() {
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let ids = row(&mut d, layer, 5_000, 0.0);
    let mut kept = KeptArtBounds::default();
    assert_eq!(measure(&mut kept, &d, "first"), 5_000);
    assert_eq!(measure(&mut kept, &d, "unchanged"), 0);

    let mut count = 0;
    let before = d.clone();
    for _ in 0..20 {
        move_by(&mut d, ids[4_999], (9.0, 7.0));
        count += measure(&mut kept, &d, "one move");
    }
    assert_eq!(count, 20);

    for id in [ids[0], ids[1_200], ids[4_900]] {
        move_by(&mut d, id, (0.0, -30.0));
    }
    assert_eq!(measure(&mut kept, &d, "three moves"), 3);
    d.remove(ids[0]).unwrap();
    d.remove(ids[4_999]).unwrap();
    assert_eq!(measure(&mut kept, &d, "two objects deleted"), 0);
    d.move_node(ids[10], Some(layer), 3_000).unwrap();
    d.move_node(ids[4_000], Some(layer), 2).unwrap();
    assert_eq!(measure(&mut kept, &d, "the order changed"), 0);
    // The first version shares all but the objects moved and the two deleted since.
    assert_eq!(measure(&mut kept, &before, "an earlier version"), 4);
}

/// A changed object in a nested group is measured alone, not with its group. In a group or layer
/// with a stroke or a clipping path of its own, the whole group or layer is measured.
#[test]
fn a_change_in_a_group_measures_the_group_only_when_it_paints_or_clips() {
    let mut d = Document::new(500.0, 500.0);
    let (a, in_a) = group(&mut d, 100, 0.0);
    let (b, in_b) = group(&mut d, 100, 2_000.0);
    group(&mut d, 1_000, 4_000.0);
    d.move_node(b, Some(a), 50).unwrap();
    let mut kept = KeptArtBounds::default();
    assert_eq!(measure(&mut kept, &d, "first"), 1_200);
    move_by(&mut d, in_b[60], (0.0, 50.0));
    assert_eq!(measure(&mut kept, &d, "nested"), 1);

    d.node_mut(b).unwrap().appearance = crate::Shared::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 30.0));
    let full = measured(|| d.node(b).unwrap().visual_bounds()).1;
    assert_eq!(measure(&mut kept, &d, "a stroke round the nested group"), full);
    move_by(&mut d, in_b[60], (0.0, 50.0));
    assert_eq!(measure(&mut kept, &d, "in the stroked group"), full);
    move_by(&mut d, in_a[70], (0.0, -50.0));
    assert_eq!(measure(&mut kept, &d, "beside the stroked group"), 1);

    let NodeKind::Group { clip, .. } = &mut d.node_mut(a).unwrap().kind else { panic!("a group") };
    *clip = true;
    let full = measured(|| d.node(a).unwrap().visual_bounds()).1;
    assert_eq!(measure(&mut kept, &d, "clipped"), full);
    move_by(&mut d, in_a[0], (0.0, 90.0));
    assert_eq!(measure(&mut kept, &d, "the clipping path moved"), full);
}

/// Another font number measures every object again.
#[test]
fn a_font_change_measures_everything() {
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    row(&mut d, layer, 40, 0.0);
    let mut kept = KeptArtBounds::default();
    for (fonts, count) in [(1, 40), (1, 0), (2, 40), (2, 0)] {
        assert_eq!(measured(|| kept.measure(&d, fonts)).1, count, "font number {fonts}");
    }
}

fn instance(d: &mut Document, symbol: &str, xf: Affine) -> NodeId {
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap()
}

/// Symbol instances are measured again when a symbol's art, 9-slice guides or natural size change,
/// and not when other objects do. The objects that show no symbol keep their boxes.
#[test]
fn a_symbol_change_measures_its_instances() {
    let mut d = Document::new(500.0, 500.0);
    let (g, in_g) = group(&mut d, 100, 0.0);
    let art = rect(&mut d, -5.0, -5.0);
    d.symbols.push(Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
    for i in 0..3 {
        let id = instance(&mut d, "S", Affine::translate((3_000.0 * f64::from(i), 0.0)));
        d.move_node(id, Some(g), 40).unwrap();
    }
    let wide = instance(&mut d, "S", Affine::scale_non_uniform(900.0, 3.0));
    let mut kept = KeptArtBounds::default();
    assert!(measure(&mut kept, &d, "first") >= 104);
    move_by(&mut d, in_g[0], (0.0, 5.0));
    assert_eq!(measure(&mut kept, &d, "another object"), 1);

    let among_instances = 4..50;
    Arc::make_mut(&mut d.symbols[0].art).transform(Affine::scale(4.0), true);
    let before = kept.measure(&before_symbol(&d), 0);
    let count = measure(&mut kept, &d, "the art changed");
    assert!(among_instances.contains(&count), "{count} objects");
    assert_ne!(kept.measure(&d, 0), before, "the art is part of the box");
    d.set_symbol_nine_slice("S", Some(SymbolNineSlice { left: 0.2, top: 0.2, right: 0.2, bottom: 0.2 }));
    assert!(d.unknown.contains_key(SYMBOL_NINE_SLICE));
    let count = measure(&mut kept, &d, "9-slice guides");
    assert!(among_instances.contains(&count), "{count} objects");
    d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "S": [400.0, 20.0] }));
    let count = measure(&mut kept, &d, "the natural size");
    assert!(among_instances.contains(&count), "{count} objects");
    d.symbols[0].name = "T".into();
    let count = measure(&mut kept, &d, "no symbol of that name");
    assert!(among_instances.contains(&count), "{count} objects");
    d.remove(wide).unwrap();
    assert_eq!(measure(&mut kept, &d, "an instance deleted"), 0);
}

/// `d` with the art of its first symbol scaled to a quarter.
fn before_symbol(d: &Document) -> Document {
    let mut d = d.clone();
    Arc::make_mut(&mut d.symbols[0].art).transform(Affine::scale(0.25), true);
    d
}

/// Turned instances share a limited amount of measuring work. Where one leaves too little for the
/// next, both measure as they do in a document measured whole, also once the first is gone.
#[test]
fn instances_past_the_work_limit_measure_as_in_the_whole_document() {
    let mut d = Document::new(500.0, 500.0);
    // Two placements of 40 grids of 250,000 copies pass the limit of 16 million. The grids in an
    // opacity mask count toward it and add nothing to the box.
    let grids: Vec<Arc<Node>> = (0..40)
        .map(|_| {
            let dot = rect(&mut d, 0.0, 0.0);
            let mut grid = RepeatSpec::grid(vec![Arc::new(dot)], 2.0, 2.0);
            let crate::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
            (*rows, *cols) = (500, 500);
            Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(grid)))
        })
        .collect();
    let mut art = triangle(&mut d);
    art.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Node::group(d.alloc_id(), grids), true)));
    d.symbols.push(Symbol { name: "Grids".into(), art: Arc::new(art), dynamic: false });
    // A Repeat measures the turned art of the instance it copies.
    let mut turned = |angle| {
        let source = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Grids".into(), xf: Affine::rotate(angle) });
        let copies = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0)));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, copies).unwrap()
    };
    let (second, first) = (turned(0.5), turned(0.3));
    // Past the limit, the stroke of a scaled instance is measured by the farthest it can reach.
    let art = triangle(&mut d);
    d.symbols.push(Symbol { name: "Triangle".into(), art: Arc::new(art), dynamic: false });
    let scaled = instance(&mut d, "Triangle", Affine::scale(50.0));
    let layer = d.layers[0].id;
    d.move_node(scaled, Some(layer), 3).unwrap();
    let order: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order, [first, second, scaled], "the scaled instance is measured last");
    row(&mut d, layer, KEPT_OBJECTS, 0.0);
    let mut kept = KeptArtBounds::default();
    let boxes = d.symbol_boxes();
    d.layers[0].visual_bounds_with(&boxes);
    assert!(boxes.geometric_work_limit_hit(), "the two pass the limit");
    drop(boxes);
    measure(&mut kept, &d, "both");
    let both = d.clone();
    d.remove(first).unwrap();
    measure(&mut kept, &d, "the second alone");
    measure(&mut kept, &both, "both again");
    move_by(&mut d, second, (5.0, 5.0));
    measure(&mut kept, &d, "the second moved");
}

/// Deterministic xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn within(&mut self, reach: f64) -> f64 {
        (self.below(2_001) as f64 / 1_000.0 - 1.0) * reach
    }
}

/// The ids of every object under the layers, and of the layers when `layers`.
fn all_ids(d: &Document, layers: bool) -> Vec<NodeId> {
    let mut ids = vec![];
    for l in &d.layers {
        l.walk(&mut |n| ids.push(n.id));
    }
    if !layers {
        ids.retain(|id| d.layers.iter().all(|l| l.id != *id));
    }
    ids
}

/// The groups and layers of `d`.
fn containers(d: &Document) -> Vec<NodeId> {
    let holds = |id: &NodeId| matches!(d.node(*id).map(|n| &n.kind), Some(NodeKind::Group { .. } | NodeKind::Layer { .. }));
    all_ids(d, true).into_iter().filter(holds).collect()
}

/// One random edit of `d`, and its name.
fn edit(d: &mut Document, rng: &mut Rng) -> &'static str {
    let ids = all_ids(d, false);
    let id = ids.get(rng.below(ids.len())).copied();
    let boxes = containers(d);
    let parent = boxes[rng.below(boxes.len())];
    let at = rng.below(d.node(parent).unwrap().children().unwrap().len() + 1);
    let (x, y) = (rng.within(900.0), rng.within(900.0));
    let Some(id) = id else {
        row(d, parent, 3, x);
        return "start over";
    };
    match rng.below(22) {
        0..=2 => {
            let mut r = rect(d, x, y);
            r.appearance = crate::Shared::new(Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), rng.within(9.0).abs()));
            d.insert(Some(parent), at, r).unwrap();
            "add"
        }
        3 => {
            d.remove(id).unwrap();
            "delete"
        }
        4 => {
            // An object can't go into itself.
            let _ = d.move_node(id, Some(parent), at);
            "reorder"
        }
        5 | 6 => {
            let mut members = vec![];
            for _ in 0..4 {
                let ids = all_ids(d, false);
                if let Some(id) = ids.get(rng.below(ids.len())) {
                    members.push(d.remove(*id).unwrap());
                }
            }
            let g = Node::group(d.alloc_id(), members);
            let layer = d.layers[rng.below(d.layers.len())].id;
            d.insert(Some(layer), 0, g).unwrap();
            "group"
        }
        7 => {
            if matches!(d.node(id).unwrap().kind, NodeKind::Group { .. }) {
                let members = d.remove(id).unwrap().children().unwrap().clone();
                let layer = d.layers[0].id;
                for m in members {
                    d.insert(Some(layer), 0, Arc::unwrap_or_clone(m)).unwrap();
                }
            }
            "ungroup"
        }
        8 => {
            let i = rng.below(d.symbols.len());
            Arc::make_mut(&mut d.symbols[i].art).transform(Affine::scale(1.0 + rng.within(0.5)), true);
            "symbol edit"
        }
        9 => {
            let guides = SymbolNineSlice { left: 0.2, top: 0.3, right: rng.within(0.3).abs(), bottom: 0.2 };
            let on = d.symbol_nine_slice("A").is_none();
            d.set_symbol_nine_slice("A", on.then_some(guides));
            "9-slice guides"
        }
        10 => {
            d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "A": [20.0 + rng.within(15.0), 30.0] }));
            "symbol size"
        }
        11..=13 => {
            let name = ["A", "B", "missing"][rng.below(3)];
            let place = [
                Affine::IDENTITY,
                Affine::scale_non_uniform(3.0, 0.5),
                Affine::rotate(rng.within(3.0)),
                Affine::new([1.0, 0.4, -0.2, 1.5, 0.0, 0.0]),
            ][rng.below(4)];
            let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, y)) * place });
            d.insert(Some(parent), at, n).unwrap();
            "instance"
        }
        14 => {
            let n = d.node_mut(id).unwrap();
            n.visible = !n.visible;
            "hide or show"
        }
        15 => {
            let l = rng.below(d.layers.len());
            let l = Arc::make_mut(&mut d.layers[l]);
            (l.visible, l.locked) = (!l.visible, !l.locked);
            "hide and lock a layer"
        }
        16 | 17 => {
            if let NodeKind::Group { clip, .. } | NodeKind::Layer { clip, .. } = &mut d.node_mut(parent).unwrap().kind {
                *clip = !*clip;
            }
            "clip"
        }
        18 => {
            let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), rng.within(40.0).abs());
            stroke.stroke_mut().unwrap().cap = LineCap::Square;
            let bare = d.node(parent).unwrap().appearance.painted_strokes().next().is_some();
            d.node_mut(parent).unwrap().appearance = crate::Shared::new(if bare { Appearance::default() } else { stroke });
            "a stroke round a container"
        }
        19 => {
            let effect = Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({ "x": 40.0, "y": 40.0 }), visible: true };
            d.node_mut(id).unwrap().appearance.effects.push(effect);
            "effect"
        }
        20 => {
            let source = vec![d.remove(id).unwrap()];
            let n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(source, 30.0, 20.0)));
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n).unwrap();
            "repeat"
        }
        _ => {
            let turn = Affine::translate((x / 9.0, y / 9.0)) * Affine::rotate(rng.within(1.0)) * Affine::scale(1.0 + rng.within(0.2));
            d.node_mut(id).unwrap().transform(turn, true);
            "transform"
        }
    }
}

/// The kept box is the box of the whole document after random edits, undos and redos, also when
/// several of them pass between two measurements.
#[test]
fn the_kept_box_is_the_box_of_the_whole_document_after_any_edits() {
    for seed in 1..=12_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        row(&mut d, layer, 120, -700.0);
        group(&mut d, 50, 100.0);
        let second = Node::layer(d.alloc_id(), "Second", crate::LayerColor::Preset(1));
        let second = d.insert(None, 1, second).unwrap();
        row(&mut d, second, 6, 0.0);
        let a = rect(&mut d, -5.0, -5.0);
        d.symbols.push(Symbol { name: "A".into(), art: Arc::new(a), dynamic: false });
        // The art of B shows A, which can have 9-slice guides.
        let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "A".into(), xf: Affine::scale_non_uniform(2.0, 5.0) });
        let beside = triangle(&mut d);
        let b = Node::group(d.alloc_id(), vec![Arc::new(nested), Arc::new(beside)]);
        d.symbols.push(Symbol { name: "B".into(), art: Arc::new(b), dynamic: false });

        let mut kept = KeptArtBounds::default();
        let mut versions = vec![d.clone()];
        let mut at = 0;
        let mut trail = vec![];
        for step in 0..250 {
            trail.push(match rng.below(8) {
                0 if at > 0 => {
                    at -= 1 + rng.below(at.min(5));
                    "undo"
                }
                1 if at + 1 < versions.len() => {
                    at += 1;
                    "redo"
                }
                _ => {
                    let mut next = versions[at].clone();
                    let name = edit(&mut next, &mut rng);
                    versions.truncate(at + 1);
                    versions.push(next);
                    at += 1;
                    name
                }
            });
            if rng.below(3) > 0 {
                let last = &trail[trail.len().saturating_sub(6)..];
                measure(&mut kept, &versions[at], &format!("seed {seed}, step {step}: {last:?}"));
            }
        }
    }
}
