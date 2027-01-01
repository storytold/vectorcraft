//! The art of placed documents in graph designs, kept within the objects a design holds when
//! [`Document::placed_as_groups`] turns it into plain art.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::{Value, json};

use super::{RESOURCE_PREFIX, each_mut, walk_all};
use crate::{Appearance, Document, GraphDesign, Node, NodeKind, SYMBOL_HALF, SYMBOL_SIZES, Symbol};

/// In each graph design of `d` past [`GraphDesign::MAX_NODES`] objects, put the art of each placed
/// document into a symbol of its own and show an instance of that symbol, which counts as one
/// object: opening a file drops a design past the limit. `before` is `d` with its placed documents
/// still in place. The design then has as many objects as in `before`, so one already past the limit
/// there gets no symbols.
pub(super) fn fit_designs(d: &mut Document, before: &Document) {
    let past = |g: &GraphDesign| g.art.count_with_masks() > GraphDesign::MAX_NODES;
    let mut names = None;
    for (i, was) in before.graph_designs.iter().enumerate() {
        let Some(design) = d.graph_designs.get(i).filter(|g| past(g) && !past(was)) else { continue };
        let mut art = design.art.clone();
        // Names that start with the prefix are those of the resources of placed files.
        let name = if was.name.is_empty() || was.name.starts_with(RESOURCE_PREFIX) { "Design" } else { &was.name };
        let names = names.get_or_insert_with(|| FreeNames::of(d));
        placements_as_symbols(&mut art, &was.art, d, names, name, false);
        d.graph_designs[i].art = art;
    }
}

/// The names [`Document::unique_symbol_name`] gives to one new symbol after another, found without
/// looking at every symbol and every number for each of them. A name by which art, a graphic style
/// or a stored brush shows a symbol counts as taken without a symbol of that name too: these must
/// not show the new symbol.
struct FreeNames {
    taken: HashSet<String>,
    /// The next number to try after each name.
    next: HashMap<String, usize>,
}

impl FreeNames {
    fn of(d: &Document) -> Self {
        let mut taken: HashSet<String> = d.symbols.iter().map(|s| s.name.clone()).collect();
        let mut take = |symbol: &str| {
            if !taken.contains(symbol) {
                taken.insert(symbol.into());
            }
        };
        for root in d.art_roots() {
            walk_all(root, &mut |n| {
                match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } => take(symbol),
                    NodeKind::Text(t) => {
                        t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| take(&i.symbol));
                        if let Some(a) = &t.type_path_paint {
                            effect_symbols(a, &mut take);
                        }
                    }
                    _ => {}
                }
                effect_symbols(&n.appearance, &mut take);
            });
        }
        d.graphic_styles.iter().for_each(|s| effect_symbols(&s.appearance, &mut take));
        // The brushes, whose art names its symbols the same way.
        d.unknown.values().for_each(|v| symbols_in(v, &mut take));
        Self { taken, next: HashMap::new() }
    }

    fn take(&mut self, base: &str) -> String {
        let mut name = base.to_string();
        if self.taken.contains(&name) {
            let next = self.next.entry(name.clone()).or_insert(2);
            while self.taken.contains(&name) {
                name = format!("{base} {next}");
                *next += 1;
            }
        }
        self.taken.insert(name.clone());
        name
    }
}

/// Give `f` the name of each symbol that the 3D effects of `a` show on their surfaces.
fn effect_symbols(a: &Appearance, f: &mut impl FnMut(&str)) {
    a.effects.iter().chain(a.items.iter().flat_map(|i| i.effects())).for_each(|e| symbols_in(&e.params, f));
}

/// Give `f` each string that an object at any depth of `v` holds as its `symbol`.
fn symbols_in(v: &Value, f: &mut impl FnMut(&str)) {
    let mut todo = vec![v];
    while let Some(v) = todo.pop() {
        match v {
            Value::Array(a) => todo.extend(a),
            Value::Object(o) => {
                if let Some(symbol) = o.get("symbol").and_then(Value::as_str) {
                    f(symbol);
                }
                todo.extend(o.values());
            }
            _ => {}
        }
    }
}

/// Show the art of each placed document of `was` in `n`, the same art with a group in place of each
/// of them, as an instance of a new symbol of `d` named after `name`. With `clips`, where `n` is a
/// clipping path, it holds their frames instead, which stay: an instance has no shape to clip with.
fn placements_as_symbols(n: &mut Arc<Node>, was: &Arc<Node>, d: &mut Document, names: &mut FreeNames, name: &str, clips: bool) {
    // Art without a placed document is shared with `was`.
    if Arc::ptr_eq(n, was) {
        return;
    }
    let n = Arc::make_mut(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && let Some(w) = &was.extras().mask
    {
        placements_as_symbols(&mut m.art, &w.art, d, names, name, false);
    }
    if let NodeKind::PlacedDocument(p) = &was.kind {
        if !clips && let Some(children) = n.children_mut().filter(|c| !c.is_empty()) {
            let mut art = Node::group(d.alloc_id(), std::mem::take(children));
            // A group's own fills and strokes paint its paths but not the instances in it, so they
            // go into the symbol with the art. A Transform with Random on draws its shares from the
            // object's id, so its values are set before the group of another id takes it.
            crate::random_transform::settle_own(n);
            art.appearance = std::mem::take(&mut n.appearance);
            // The art now waits for the faces of the effects it has.
            if let Some(extras) = n.extras_if_any().filter(|extras| extras.object_pieces) {
                extras.object_pieces = false;
                art.extras_mut().object_pieces = true;
            }
            n.kind = symbol_instance(&art, p.bounds(), d, names.take(name));
        }
        return;
    }
    // A blend in a clipping path can have its steps as keys, all of them frames.
    if n.children().map(Vec::len) != was.children().map(Vec::len) {
        return;
    }
    let old = was.children().into_iter().flatten();
    let clip_at = was.clipping_path_index();
    for (i, (c, w)) in n.children_mut().into_iter().flatten().zip(old).enumerate() {
        // Of a clipping group, only its clipping path gives a shape.
        let clips = clip_at.map_or(clips, |at| at == i);
        placements_as_symbols(c, w, d, names, name, clips);
    }
}

/// An instance, where `art` is, of a new symbol of `d` holding `art`, called `name`. As in symbols
/// made in the app, the art's box `b` is the 20 × 20 square around the origin that instances are
/// measured by, and strokes keep their weight.
fn symbol_instance(art: &Node, b: Rect, d: &mut Document, name: String) -> NodeKind {
    // A graph fits a design by its box, so a thin one keeps its size. One without a size that
    // `GraphDesign::frame` takes gets 1 pt.
    let side_of = |v: f64| if v > 1e-9 { v } else { 1.0 };
    let (w, h) = (side_of(b.width()), side_of(b.height()));
    let side = 2.0 * SYMBOL_HALF;
    let center = b.center().to_vec2();
    let mut art = GraphDesign::plain_art(art);
    // A placed document's art and masks are drawn together, but an instance leaves the unlinked
    // masks in its symbol's art in place.
    each_mut(&mut art, &mut |n| {
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            m.linked = true;
        }
    });
    art.transform(Affine::scale_non_uniform(side / w, side / h) * Affine::translate(-center), false);
    let sizes = d.unknown.entry(SYMBOL_SIZES).or_insert_with(|| json!({}));
    if let Some(sizes) = sizes.as_object_mut() {
        sizes.insert(name.clone(), json!([w, h]));
    }
    d.symbols.push(Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
    let xf = Affine::translate(center) * Affine::scale_non_uniform(w / side, h / side);
    NodeKind::SymbolInstance { symbol: name, xf }
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::placed_document::PageBox;
    use crate::{ImageBlob, LinkInfo, LiveShape, NodeId, OpacityMask, PlacedDocument};

    fn square(id: u64, r: Rect) -> Node {
        Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0))
    }

    /// A placement of id `id` in an 80 × 40 box at (10, 10), of a file of `d` whose 40 × 20 artboard
    /// holds `objects` rectangles, the first with an unlinked opacity mask over its left half.
    fn placement(d: &mut Document, id: u64, objects: usize) -> Node {
        placement_of(d, id, vec![square(0, Rect::new(0.0, 0.0, 40.0, 20.0)); objects])
    }

    /// [`placement`], of a file whose artboard holds `squares`.
    fn placement_of(d: &mut Document, id: u64, mut squares: Vec<Node>) -> Node {
        let key = format!("design-art-{}", squares.len());
        let p = PlacedDocument {
            link: LinkInfo::new("/art/logo.vectorcraft"),
            key: key.clone(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 80.0,
            height: 40.0,
            xf: Affine::translate((10.0, 10.0)),
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", key.clone().into_bytes());
        let mut mask = OpacityMask::new(square(0, Rect::new(0.0, 0.0, 20.0, 20.0)), true);
        mask.linked = false;
        squares[0].extras_mut().mask = Some(Box::new(mask));
        let art = Node::group(NodeId(0), squares.into_iter().map(Arc::new).collect());
        d.keep_placed_read(&p, blob.bytes.clone(), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        d.images.insert(key, blob);
        Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
    }

    /// `d` as a save for older apps writes its art, opened again.
    fn saved_for_older_apps(d: &Document) -> Document {
        let _reads = d.use_prepared_placed_reads();
        let mut older = d.with_placed_art().into_owned();
        older.placed_as_groups();
        assert!(!older.has_placed());
        older.tidy_graph_designs();
        older
    }

    fn design(d: &mut Document, name: &str, art: Node) {
        d.graph_designs.push(GraphDesign { name: name.into(), art: Arc::new(art) });
    }

    fn instance_of(n: &Node) -> (&str, Affine) {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { panic!("not an instance: {n:?}") };
        (symbol, *xf)
    }

    #[test]
    fn a_design_whose_placed_art_passes_the_limit_stays_in_a_save_for_older_apps() {
        let mut d = Document::new(200.0, 200.0);
        d.symbols.push(Symbol { dynamic: false, name: "Coin".into(), art: Arc::new(square(60, Rect::new(0.0, 0.0, 5.0, 5.0))) });
        let mut n = placement(&mut d, 7, GraphDesign::MAX_NODES + 1);
        n.name = Some("Logo".into());
        n.opacity = 0.5;
        let frame = n.geometric_bounds().unwrap();
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));

        let older = saved_for_older_apps(&d);
        assert_eq!(older.graph_designs.len(), 1, "the design is not dropped");
        let art = &older.graph_designs[0].art;
        let shown = &art.children().unwrap()[0];
        assert_eq!((shown.id, shown.name.as_deref(), shown.opacity), (NodeId(7), Some("Logo"), 0.5));
        let (name, xf) = instance_of(shown);
        assert_eq!(name, "Coin 2", "the document's own symbol keeps its name");
        assert_eq!(shown.geometric_bounds(), Some(frame), "graphs fit the design by the same box");

        // The symbol holds the art, which its instance puts where the placed document shows it.
        let symbol = older.symbols.iter().find(|s| s.name == name).unwrap();
        assert!(symbol.art.count_with_masks() > GraphDesign::MAX_NODES);
        assert_eq!(xf.transform_rect_bbox(symbol.art.geometric_bounds().unwrap()), frame);
        assert_eq!(older.symbol_natural_xf(name), Affine::scale_non_uniform(4.0, 2.0));
        let mut widths = vec![];
        symbol.art.walk(&mut |n| widths.extend(n.appearance.stroke().map(|s| s.width)));
        assert_eq!(widths.first(), Some(&4.0), "the weight the placed document draws at twice the size");
        let mut masks = vec![];
        symbol.art.walk(&mut |n| masks.extend(n.extras().mask.as_ref().map(|m| (m.linked, m.art.geometric_bounds().unwrap()))));
        let [(linked, mask)] = masks[..] else { panic!("one mask: {masks:?}") };
        assert!(linked, "the mask moves with the instance");
        assert_eq!(xf.transform_rect_bbox(mask), Rect::new(10.0, 10.0, 50.0, 50.0));

        // A later save keeps it.
        let mut again = older.clone();
        again.drop_placed_resources();
        assert!(again.symbols.iter().any(|s| s.name == name));
    }

    /// The group that waits for the faces of a 3D effect is the one with the effects: the symbol's art,
    /// where the placed document became an instance.
    #[test]
    fn a_symbol_of_a_designs_placed_art_waits_for_the_faces_of_its_effects() {
        let mut d = Document::new(200.0, 200.0);
        let mut n = placement(&mut d, 7, GraphDesign::MAX_NODES + 1);
        let ids = ["threeD.extrude", "pathfinder.add"];
        n.appearance.effects = ids.map(|id| crate::Effect { id: id.into(), params: json!({}), visible: true }).to_vec();
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));
        let _reads = d.use_prepared_placed_reads();
        let mut older = d.with_placed_art().into_owned();
        older.placed_as_groups_awaiting_faces();
        let shown = &older.graph_designs[0].art.children().unwrap()[0];
        let (name, _) = instance_of(shown);
        let art = &older.symbols.iter().find(|s| s.name == name).unwrap().art;
        let effects = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!((effects(shown).len(), shown.extras().object_pieces), (0, false));
        assert_eq!(effects(art), ids);
        assert!(art.awaits_faces());
    }

    /// The art is kept in a 20 × 20 square, but a save at a precision rounds it at the size the
    /// placed document shows it.
    #[test]
    fn a_precision_rounds_the_symbols_art_at_the_placed_documents_size() {
        let mut d = Document::new(200.0, 200.0);
        let mut squares = vec![square(0, Rect::new(0.0, 0.0, 40.0, 20.0)); GraphDesign::MAX_NODES + 1];
        // 1 pt wide in the 40000 pt wide placed document.
        squares[1] = square(0, Rect::new(20.0, 0.0, 20.001, 20.0));
        let mut n = placement_of(&mut d, 7, squares);
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
        (p.width, p.height) = (40000.0, 20000.0);
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));

        // The boxes of the paths the design's instance shows.
        let boxes = |d: &Document| {
            let (name, xf) = instance_of(&d.graph_designs[0].art.children().unwrap()[0]);
            let symbol = d.symbols.iter().find(|s| s.name == name).unwrap();
            let mut boxes = vec![];
            symbol.art.walk(&mut |n| {
                if let NodeKind::Path { .. } = n.kind {
                    boxes.push(xf.transform_rect_bbox(n.geometric_bounds().unwrap()));
                }
            });
            boxes
        };
        let mut older = saved_for_older_apps(&d);
        let exact = boxes(&older);
        assert!(exact.iter().any(|b| (b.width() - 1.0).abs() < 1e-6), "the narrow rectangle is there");
        older.round_geometry(2);
        let rounded = boxes(&older);
        assert_eq!(rounded.len(), exact.len());
        for (r, e) in rounded.iter().zip(&exact) {
            let off = [r.x0 - e.x0, r.y0 - e.y0, r.x1 - e.x1, r.y1 - e.y1];
            assert!(off.iter().all(|v| v.abs() <= 0.005 + 1e-9), "{e:?} saved as {r:?}");
        }
    }

    /// Each placed document stays one object, one with a fill of its own too, so a design as full as
    /// it can be is kept.
    #[test]
    fn a_design_full_of_placed_documents_stays_within_the_limit() {
        let mut d = Document::new(200.0, 200.0);
        let mut filled = placement(&mut d, 7, 1);
        filled.appearance.set_fill(Paint::solid(Color::WHITE));
        let filled = Arc::new(filled);
        design(&mut d, "Coin", Node::group(NodeId(8), vec![filled; GraphDesign::MAX_NODES - 1]));
        let older = saved_for_older_apps(&d);
        assert_eq!(older.graph_designs.len(), 1, "the design is not dropped");
        assert_eq!(older.graph_designs[0].art.count_with_masks(), GraphDesign::MAX_NODES);
        assert_eq!(older.symbols.len(), GraphDesign::MAX_NODES - 1);
    }

    /// Opening a file drops a design that was past the limit before, so it leaves no symbols that
    /// nothing shows.
    #[test]
    fn a_design_already_past_the_limit_gets_no_symbols() {
        let mut d = Document::new(200.0, 200.0);
        let placed = Arc::new(placement(&mut d, 7, 3));
        let plain = Arc::new(square(9, Rect::new(0.0, 0.0, 5.0, 5.0)));
        let mut art = vec![plain; GraphDesign::MAX_NODES - 1];
        art.push(placed);
        design(&mut d, "Coin", Node::group(NodeId(8), art));
        let older = saved_for_older_apps(&d);
        assert_eq!((older.graph_designs.len(), older.symbols.len()), (0, 0));
    }

    /// The names are the ones the document gives, and the numbers already tried after a name are
    /// not tried again for the next symbol.
    #[test]
    fn new_symbols_take_the_free_names_in_order() {
        let mut d = Document::new(200.0, 200.0);
        let add = |d: &mut Document, name: &str| {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(square(0, Rect::new(0.0, 0.0, 5.0, 5.0))) });
        };
        add(&mut d, "Coin 3");
        let mut names = FreeNames::of(&d);
        let mut taken = vec![];
        for base in ["Coin", "Coin", "Coin", "Coin 3", "Coin"] {
            let name = names.take(base);
            assert_eq!(name, d.unique_symbol_name(base));
            add(&mut d, &name);
            taken.push(name);
        }
        assert_eq!(taken, ["Coin", "Coin 2", "Coin 4", "Coin 3 2", "Coin 5"]);
        assert_eq!(names.next["Coin"], 6, "the search goes on after the last number");
    }

    #[test]
    fn placed_art_within_the_limit_of_a_design_becomes_a_plain_group() {
        let mut d = Document::new(200.0, 200.0);
        let n = placement(&mut d, 7, 3);
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));
        let older = saved_for_older_apps(&d);
        assert!(older.symbols.is_empty());
        let art = &older.graph_designs[0].art;
        assert!(matches!(art.children().unwrap()[0].kind, NodeKind::Group { .. }));
        assert_eq!(art.count_with_masks(), 7);
    }

    #[test]
    fn placed_art_in_masks_and_under_effects_of_a_large_design_becomes_symbols_too() {
        let mut d = Document::new(200.0, 200.0);
        let mask = placement(&mut d, 7, GraphDesign::MAX_NODES);
        let mut masked = square(9, Rect::new(10.0, 10.0, 90.0, 50.0));
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let mut filled = placement(&mut d, 10, GraphDesign::MAX_NODES);
        filled.appearance.set_fill(Paint::solid(Color::WHITE));
        let look = filled.appearance.clone();
        design(&mut d, "placed:Coin", Node::group(NodeId(8), vec![Arc::new(masked), Arc::new(filled)]));

        let older = saved_for_older_apps(&d);
        assert_eq!(older.graph_designs.len(), 1);
        let [masked, filled] = &older.graph_designs[0].art.children().unwrap()[..] else { panic!("two objects") };
        assert_eq!(instance_of(&masked.extras().mask.as_ref().unwrap().art).0, "Design");
        // The placed document's own fill is on the art in the symbol, whose paths it paints.
        assert_eq!((filled.id, &*filled.appearance), (NodeId(10), &Appearance::default()));
        let symbol = older.symbols.iter().find(|s| s.name == instance_of(filled).0).unwrap();
        assert_eq!((symbol.name.as_str(), &symbol.art.appearance), ("Design 2", &look));
    }

    /// The art in the symbol has another id than the placed document, whose random shares its Transform
    /// effects keep, on the object and on a fill.
    #[test]
    fn a_random_transform_keeps_the_shares_of_the_placed_document_in_the_symbol() {
        let random = json!({"scaleH": 200, "moveH": 30, "rotate": 90, "random": true});
        let transform = crate::Effect { id: "distort.transform".into(), params: random, visible: true };
        let mut d = Document::new(200.0, 200.0);
        let mut n = placement(&mut d, 7, GraphDesign::MAX_NODES);
        n.appearance.set_fill(Paint::solid(Color::WHITE));
        n.appearance.items[0].effects_mut().push(transform.clone());
        n.appearance.effects.push(transform);
        let mut settled = n.clone();
        crate::random_transform::settle_own(&mut settled);
        assert_ne!(settled.appearance, n.appearance);
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));

        let older = saved_for_older_apps(&d);
        let (name, _) = instance_of(&older.graph_designs[0].art.children().unwrap()[0]);
        let art = &older.symbols.iter().find(|s| s.name == name).unwrap().art;
        assert_ne!(art.id, NodeId(7));
        let effects = |a: &Appearance| [&a.effects[0], &a.items[0].effects()[0]].map(|e| e.params.clone());
        assert_eq!(effects(&art.appearance), effects(&settled.appearance));
    }

    /// An instance has no shape to clip with, so a placed document that is a clipping path becomes
    /// its frame, which it clips to. One in the clipping path's opacity mask becomes a symbol.
    #[test]
    fn a_placed_clipping_path_becomes_its_frame() {
        let mut d = Document::new(200.0, 200.0);
        let mut clip = placement(&mut d, 7, GraphDesign::MAX_NODES);
        clip.appearance.set_fill(Paint::solid(Color::WHITE));
        clip.extras_mut().mask = Some(Box::new(OpacityMask::new(placement(&mut d, 9, GraphDesign::MAX_NODES), true)));
        let region = clip.clip_shapes(None);
        let path = Node::group(NodeId(11), vec![Arc::new(clip)]);
        let children = vec![Arc::new(path), Arc::new(placement(&mut d, 10, GraphDesign::MAX_NODES))];
        design(&mut d, "Coin", Node::new(NodeId(8), NodeKind::Group { children, clip: true }));

        let older = saved_for_older_apps(&d);
        let [path, art] = &older.graph_designs[0].art.children().unwrap()[..] else { panic!("two objects") };
        let clip = &path.children().unwrap()[0];
        assert_eq!((clip.id, clip.clip_shapes(None)), (NodeId(7), region));
        assert!(clip.appearance.items.is_empty(), "the placed document's paint did not show there");
        assert_eq!(instance_of(&clip.extras().mask.as_ref().unwrap().art).0, "Coin");
        assert_eq!(instance_of(art).0, "Coin 2");
    }

    /// A blend of placed documents in a clipping path is saved with its steps as keys, under ids that
    /// the art of the new symbols does not get, while the design has room for them. Past that it keeps
    /// its own keys, so the design is not dropped.
    #[test]
    fn a_blend_of_placed_clipping_paths_keeps_its_steps_while_the_design_has_room() {
        // Without the plain objects, the design holds 9 objects and a step has 3.
        for (steps, plain, keys) in [(1, 0, 3), (1, 1988, 3), (1, 1989, 2), (1000, 0, 2)] {
            let mut d = Document::new(200.0, 200.0);
            // Two groups of two placed documents each, the second group 100 pt to the right.
            let group = |d: &mut Document, id: u64, right: f64| {
                let mut members = [placement(d, id + 1, 1), placement(d, id + 2, 1)];
                for n in &mut members {
                    let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
                    p.xf = Affine::translate((right, 0.0)) * p.xf;
                }
                Arc::new(Node::group(NodeId(id), members.into_iter().map(Arc::new).collect()))
            };
            let children = vec![group(&mut d, 20, 0.0), group(&mut d, 30, 100.0)];
            let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(steps), ..Default::default() };
            let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec: Box::new(spec) });
            let mut children = vec![Arc::new(blend), Arc::new(placement(&mut d, 10, GraphDesign::MAX_NODES))];
            children.extend((0..plain).map(|_| Arc::new(square(9, Rect::new(0.0, 0.0, 5.0, 5.0)))));
            design(&mut d, "Coin", Node::new(NodeId(8), NodeKind::Group { children, clip: true }));
            d.fix_next_id();

            let older = saved_for_older_apps(&d);
            assert_eq!(older.graph_designs.len(), 1, "{steps} steps, {plain} plain: the design is not dropped");
            let [clip, art, ..] = &older.graph_designs[0].art.children().unwrap()[..] else { panic!("two objects") };
            assert_eq!(clip.children().unwrap().len(), keys, "{steps} steps, {plain} plain");
            clip.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "an instance does not clip"));
            assert_eq!(clip.clip_shapes(None).len(), 2 * (steps as usize + 2), "{steps} steps: the frames of the keys and steps");
            let name = instance_of(art).0;
            let symbol = older.symbols.iter().find(|s| s.name == name).unwrap();
            let mut ids = vec![];
            clip.walk(&mut |n| ids.push(n.id));
            assert!(!ids.contains(&symbol.art.id), "{steps} steps: the symbol's art has an id of its own");
        }
    }

    /// Art that names a symbol that is gone, for example after a rename, keeps showing nothing.
    #[test]
    fn a_name_that_the_art_shows_is_not_given_to_a_new_symbol() {
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Coin".into(), xf: Affine::IDENTITY });
        let mut text = crate::TextObject::point(craft_geom::Point::new(0.0, 0.0), "a", Default::default());
        text.runs[0].inline = Some(crate::InlineArt { symbol: "Coin".into(), scale: 1.0, baseline_shift: 0.0, bounds: None });
        let text = Node::new(NodeId(5), NodeKind::Text(Box::new(text)));
        let graphics = json!({"graphics": [{"symbol": "Coin", "face": "front"}]});
        let extrude = crate::Effect { id: "threeD.extrude".into(), params: graphics, visible: true };
        let mut solid = square(5, Rect::new(0.0, 0.0, 5.0, 5.0));
        solid.appearance.effects.push(extrude.clone());
        let mut on_path = crate::TextObject::point(craft_geom::Point::new(0.0, 0.0), "a", Default::default());
        on_path.type_path_paint = Some(Box::new(Appearance { effects: vec![extrude], ..Default::default() }));
        let on_path = Node::new(NodeId(5), NodeKind::Text(Box::new(on_path)));
        for gone in [instance.clone(), text, solid, on_path] {
            let mut d = Document::new(200.0, 200.0);
            design(&mut d, "Bar", gone);
            let placed = placement(&mut d, 7, GraphDesign::MAX_NODES);
            design(&mut d, "Coin", placed);
            let older = saved_for_older_apps(&d);
            let names: Vec<_> = older.symbols.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["Coin 2"], "{:?}", d.graph_designs[0].art);
        }
        // The tile that canceling pattern editing puts back.
        let mut d = Document::new(200.0, 200.0);
        let original = Some(crate::PatternDef::new("Tile", vec![Arc::new(instance)]));
        d.pattern_edit = Some(crate::PatternEdit { pattern: "Tile".into(), layer: NodeId(0), original });
        assert_eq!(FreeNames::of(&d).take("Coin"), "Coin 2");
        // A graphic style's 3D effect, and a brush's art.
        let mut d = Document::new(200.0, 200.0);
        let effect = crate::Effect { id: "threeD.extrude".into(), params: json!({"graphics": [{"symbol": "Coin"}]}), visible: true };
        let appearance = Appearance { effects: vec![effect], ..Default::default() };
        d.graphic_styles.push(crate::GraphicStyle::new("Solid", appearance));
        d.unknown.insert("brushes".into(), json!([{"art": [{"kind": {"symbolInstance": {"symbol": "Coin 2"}}}]}]));
        assert_eq!(FreeNames::of(&d).take("Coin"), "Coin 3");
    }

    /// An instance cuts the live corners of its symbol's art again as it stretches the art out of the
    /// square, so they stay as round as the placed document shows them.
    #[test]
    fn live_corners_stay_circular_in_a_box_that_is_not_square() {
        let mut d = Document::new(200.0, 200.0);
        // Its corners have a radius of 5, shown at twice the size.
        let live = LiveShape::Rectangle {
            w: 30.0,
            h: 15.0,
            radii: [5.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((4.0, 3.0)),
        };
        let mut rounded = Node::path(NodeId(0), live.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let NodeKind::Path { live: slot, .. } = &mut rounded.kind else { panic!("a path") };
        *slot = Some(Box::new(live));
        let mut squares = vec![square(0, Rect::new(0.0, 0.0, 40.0, 20.0)); GraphDesign::MAX_NODES + 1];
        squares[1] = rounded;
        let n = placement_of(&mut d, 7, squares);
        design(&mut d, "Coin", Node::group(NodeId(8), vec![Arc::new(n)]));

        let older = saved_for_older_apps(&d);
        let (name, xf) = instance_of(&older.graph_designs[0].art.children().unwrap()[0]);
        let symbol = older.symbols.iter().find(|s| s.name == name).unwrap();
        let shown = older.place_symbol_art(name, &symbol.art, xf).unwrap();
        let mut paths = vec![];
        shown.walk(&mut |n| paths.extend(n.live_shape().and(n.path_data()).filter(|p| p.subpaths[0].anchors.len() == 8)));
        let [path] = paths[..] else { panic!("one rounded rectangle: {}", paths.len()) };
        // The placed document's box starts at (10, 10).
        let expected = shapes::rounded_rectangle(Rect::new(18.0, 16.0, 78.0, 46.0), 10.0);
        for (a, e) in path.subpaths[0].anchors.iter().zip(expected.subpaths[0].anchors.iter()) {
            for (p, q) in [(a.p, e.p), (a.h_in, e.h_in), (a.h_out, e.h_out)] {
                assert!((p - q).hypot() < 1e-6, "{p:?} for {q:?}");
            }
        }
    }

    /// A graph fits the design by the instance's box, so a thin placed document keeps its size.
    #[test]
    fn a_thin_placed_document_keeps_its_box() {
        for height in [0.25, 1e-7] {
            let mut d = Document::new(200.0, 200.0);
            let mut n = placement(&mut d, 7, GraphDesign::MAX_NODES);
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
            p.height = height;
            let frame = n.geometric_bounds().unwrap();
            design(&mut d, "Coin", n);
            let older = saved_for_older_apps(&d);
            let shown = older.graph_designs[0].art.geometric_bounds().unwrap();
            assert!((shown.height() - height).abs() < 1e-9 && (shown.y0 - frame.y0).abs() < 1e-9, "{shown:?} for {frame:?}");
        }
    }
}
