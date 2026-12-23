//! The art of placed documents in graph designs, kept within the objects a design holds when
//! [`Document::placed_as_groups`] turns it into plain art.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;

use super::{RESOURCE_PREFIX, each_mut};
use crate::{Appearance, Document, GraphDesign, Node, NodeKind, SYMBOL_HALF, SYMBOL_SIZES, Symbol};

/// In each graph design of `d` past [`GraphDesign::MAX_NODES`] objects, put the art of each placed
/// document into a symbol of its own and show an instance of that symbol, which counts as one
/// object: opening a file drops a design past the limit. `before` is `d` with its placed documents
/// still in place.
pub(super) fn fit_designs(d: &mut Document, before: &Document) {
    for (i, was) in before.graph_designs.iter().enumerate() {
        let Some(design) = d.graph_designs.get(i).filter(|g| g.art.count_with_masks() > GraphDesign::MAX_NODES) else { continue };
        let mut art = design.art.clone();
        // A later save drops the symbols whose names start with the prefix.
        let name = if was.name.is_empty() || was.name.starts_with(RESOURCE_PREFIX) { "Design" } else { &was.name };
        placements_as_symbols(&mut art, &was.art, d, name);
        d.graph_designs[i].art = art;
    }
}

/// Show the art of each placed document of `was` in `n`, the same art with a group in place of each
/// of them, as an instance of a new symbol of `d` named after `name`.
fn placements_as_symbols(n: &mut Arc<Node>, was: &Arc<Node>, d: &mut Document, name: &str) {
    // Art without a placed document is shared with `was`.
    if Arc::ptr_eq(n, was) {
        return;
    }
    let n = Arc::make_mut(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && let Some(w) = &was.extras().mask
    {
        placements_as_symbols(&mut m.art, &w.art, d, name);
    }
    if let NodeKind::PlacedDocument(p) = &was.kind {
        let plain = n.appearance == Appearance::default();
        if let Some(children) = n.children_mut()
            && children.iter().map(|c| c.count_with_masks()).sum::<usize>() > 1
        {
            let instance = symbol_instance(std::mem::take(children), p.bounds(), d, name);
            if plain {
                n.kind = instance;
            } else {
                // The group's own fills, strokes and effects apply to the instance in it.
                children.push(Arc::new(Node::new(d.alloc_id(), instance)));
            }
        }
        return;
    }
    let old = was.children().into_iter().flatten();
    for (c, w) in n.children_mut().into_iter().flatten().zip(old) {
        placements_as_symbols(c, w, d, name);
    }
}

/// An instance, where `art` is, of a new symbol of `d` holding `art`. As in symbols made in the
/// app, the art's box `b` is the 20 × 20 square around the origin that instances are measured by,
/// and strokes keep their weight.
fn symbol_instance(art: Vec<Arc<Node>>, b: Rect, d: &mut Document, name: &str) -> NodeKind {
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
    let side = 2.0 * SYMBOL_HALF;
    let center = b.center().to_vec2();
    let mut art = GraphDesign::plain_art(&Node::group(d.alloc_id(), art));
    // A placed document's art and masks are drawn together, but an instance leaves the unlinked
    // masks in its symbol's art in place.
    each_mut(&mut art, &mut |n| {
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            m.linked = true;
        }
    });
    art.transform(Affine::scale_non_uniform(side / w, side / h) * Affine::translate(-center), false);
    let name = d.unique_symbol_name(name);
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
    use crate::{ImageBlob, LinkInfo, NodeId, OpacityMask, PlacedDocument};

    fn square(id: u64, r: Rect) -> Node {
        Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0))
    }

    /// A placement of id `id` in an 80 × 40 box at (10, 10), of a file of `d` whose 40 × 20 artboard
    /// holds `objects` rectangles, the first with an unlinked opacity mask over its left half.
    fn placement(d: &mut Document, id: u64, objects: usize) -> Node {
        let key = format!("design-art-{objects}");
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
        let mut squares = vec![square(0, Rect::new(0.0, 0.0, 40.0, 20.0)); objects];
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
        // The placed document's own fill stays on a group around the instance.
        assert_eq!((filled.id, &filled.appearance), (NodeId(10), &look));
        assert_eq!(instance_of(&filled.children().unwrap()[0]).0, "Design 2");
    }
}
