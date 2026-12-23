//! The art of placed documents in graph designs, kept within the objects a design holds when
//! [`Document::placed_as_groups`] turns it into plain art.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;

use super::{RESOURCE_PREFIX, each_mut};
use crate::{Document, GraphDesign, Node, NodeKind, SYMBOL_HALF, SYMBOL_SIZES, Symbol};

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
        // A later save drops the symbols whose names start with the prefix.
        let name = if was.name.is_empty() || was.name.starts_with(RESOURCE_PREFIX) { "Design" } else { &was.name };
        let names = names.get_or_insert_with(|| FreeNames::of(d));
        placements_as_symbols(&mut art, &was.art, d, names, name);
        d.graph_designs[i].art = art;
    }
}

/// The names [`Document::unique_symbol_name`] gives to one new symbol after another, found without
/// looking at every symbol and every number for each of them.
struct FreeNames {
    taken: HashSet<String>,
    /// The next number to try after each name.
    next: HashMap<String, usize>,
}

impl FreeNames {
    fn of(d: &Document) -> Self {
        Self { taken: d.symbols.iter().map(|s| s.name.clone()).collect(), next: HashMap::new() }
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

/// Show the art of each placed document of `was` in `n`, the same art with a group in place of each
/// of them, as an instance of a new symbol of `d` named after `name`.
fn placements_as_symbols(n: &mut Arc<Node>, was: &Arc<Node>, d: &mut Document, names: &mut FreeNames, name: &str) {
    // Art without a placed document is shared with `was`.
    if Arc::ptr_eq(n, was) {
        return;
    }
    let n = Arc::make_mut(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && let Some(w) = &was.extras().mask
    {
        placements_as_symbols(&mut m.art, &w.art, d, names, name);
    }
    if let NodeKind::PlacedDocument(p) = &was.kind {
        if let Some(children) = n.children_mut().filter(|c| !c.is_empty()) {
            let mut art = Node::group(d.alloc_id(), std::mem::take(children));
            // A group's own fills and strokes paint its paths but not the instances in it, so they
            // go into the symbol with the art.
            art.appearance = std::mem::take(&mut n.appearance);
            n.kind = symbol_instance(&art, p.bounds(), d, names.take(name));
        }
        return;
    }
    let old = was.children().into_iter().flatten();
    for (c, w) in n.children_mut().into_iter().flatten().zip(old) {
        placements_as_symbols(c, w, d, names, name);
    }
}

/// An instance, where `art` is, of a new symbol of `d` holding `art`, called `name`. As in symbols
/// made in the app, the art's box `b` is the 20 × 20 square around the origin that instances are
/// measured by, and strokes keep their weight.
fn symbol_instance(art: &Node, b: Rect, d: &mut Document, name: String) -> NodeKind {
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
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
    use crate::{Appearance, ImageBlob, LinkInfo, NodeId, OpacityMask, PlacedDocument};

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
}
