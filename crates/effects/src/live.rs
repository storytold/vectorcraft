//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`]), except type's strokes, which paint
//! along its bent outlines at their own weight ([`bake_type_appearance`], #6644); with Distort
//! Pattern Fills the pattern tiles do.

use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::live::{self, Hooks, Outliner};
use vectorcraft_doc::placed_document::rebase_materialized_art;
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::{bake_appearance, bake_type_appearance, outline_text};

/// The text outliner live evaluation uses: type as its glyph outlines, one path per run in the
/// run's paint ([`outline_text`]).
pub fn text_outliner() -> Outliner<'static> {
    Some(&outline_text)
}

/// Type outlined, or a symbol instance as its painted symbol art (from `doc`) placed by the instance,
/// through the symbol's 9-slice guides when it has them ([`Document::place_symbol_art`], `None`
/// past its object limit). As an [`OutlineHook`](crate::OutlineHook), it gives compound shapes and
/// Pathfinder operations the symbol instances among their members. The group around the art takes
/// the instance's box angle, and the art's boxes turn with it, as Break Link turns them.
pub fn outline_object(doc: Option<&Document>, n: &Node) -> Option<Node> {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            let doc = doc?;
            let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
            let mut source_count = 0;
            if !live::reserve_placement_work(|| {
                source_count = sym.art.count_with_masks();
                source_count.saturating_add(1)
            }) {
                return None;
            }
            let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
            let mut art = doc.place_symbol_art_reserving(symbol, &art, *xf, |most| {
                live::reserve_placement_work(|| most.saturating_sub(source_count as u64) as usize)
            })?;
            // The instance draws the definition's root even when the definition is hidden.
            art.visible = true;
            let turn = vectorcraft_doc::orient::placed_turn(n.bbox_angle, *xf);
            if turn != 0.0 {
                art.turn_boxes(turn);
            }
            let mut out = Node::group(n.id, vec![Arc::new(art)]);
            out.bbox_angle = n.bbox_angle;
            Some(out)
        }
        _ => outline_text(n),
    }
}

/// Bake the geometry effects of a clipping member, marked as a clipping path or not, while keeping
/// its paints and clipping geometry.
pub(crate) fn bake_clip_appearance(n: &Node) -> Option<Node> {
    match n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => crate::clip::with_clip_effects_applied(n),
        _ => None,
    }
}

/// Run `f` with the hooks live evaluation needs; symbols and patterns come from `doc` (without a
/// document, symbol instances and pattern tiles stay as they are).
fn with_hooks<R>(doc: Option<&Document>, origin: Vec2, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let outline = |n: &Node| {
        let mut placed = outline_object(doc, n)?;
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            rebase_materialized_art(&mut placed, origin);
        }
        Some(placed)
    };
    let tiles = |name: &str, xf: Affine, region: Rect| doc?.pattern(name)?.instances_in_for_warp(xf, region);
    let appearance = |n: &Node| bake_appearance(doc, n);
    let type_appearance = |n: &Node| bake_type_appearance(doc, n);
    f(Hooks {
        outline: Some(&outline),
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        clip_appearance: Some(&bake_clip_appearance),
        pattern: Some(&tiles),
        symbols: doc,
        ..Default::default()
    })
}

fn with_drawing_hooks<R>(doc: Option<&Document>, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks(doc, Vec2::ZERO, |h| f(Hooks { visible_appearance_only: crate::requires_complete_outlines(), ..h }))
}

/// One level of evaluation of live object `n` ([`live::expand_live_hooks`]).
pub fn expand_live(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    with_hooks(doc, Vec2::ZERO, |h| live::expand_live_hooks(n, h))
}

/// One level of live evaluation for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_for_drawing(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    with_drawing_hooks(doc, |h| live::expand_live_hooks(n, h))
}

/// Live object `n` evaluated into a plain group ([`live::expanded_group_hooks`]): Expand.
pub fn expanded_live_group(doc: Option<&Document>, n: &Node) -> Node {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_hooks(n, h))
}

/// [`expanded_live_group`] of an envelope that supplies a clipping region, where symbol instances add
/// nothing ([`Node::clip_shapes`]): they stay instances, undistorted, and no effect turns their art
/// into art of its own. The graphics that effects map onto other objects are drawn as elsewhere.
/// Linked opacity masks do not supply the region, so their art bends as in any other envelope.
pub fn expanded_clipping_live_group(doc: &Document, n: &Node) -> Node {
    fn rename_instances(n: &mut Node, rename: &impl Fn(&mut String)) {
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            rename(symbol);
        }
        for c in n.children_mut().into_iter().flatten() {
            rename_instances(Arc::make_mut(c), rename);
        }
    }
    /// Starts the name an instance has while a 3D effect around it is baked, before a number that
    /// no symbol has after it. An effect that would build from the instance then gives no art.
    const KEPT: &str = "\0kept instance ";
    let number = |s: &vectorcraft_doc::Symbol| s.name.strip_prefix(KEPT)?.split(':').next()?.parse::<usize>().ok();
    let used: std::collections::HashSet<usize> = doc.symbols.iter().filter_map(number).collect();
    let free = (0..=used.len()).find(|i| !used.contains(i)).unwrap_or_default();
    let prefix = format!("{KEPT}{free}:");
    let appearance = |n: &Node| {
        let mut instances = false;
        // Only 3D effects draw the art of the instances in their object.
        if crate::has_solid(n) || crate::has_revolve(n) {
            n.walk(&mut |c| instances |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
        }
        if !instances {
            return bake_appearance(Some(doc), n);
        }
        let mut kept = n.clone();
        rename_instances(&mut kept, &|symbol| symbol.insert_str(0, &prefix));
        let mut art = bake_appearance(Some(doc), &kept)?;
        rename_instances(&mut art, &|symbol| {
            if let Some(name) = symbol.strip_prefix(&prefix) {
                *symbol = name.to_owned();
            }
        });
        Some(art)
    };
    with_hooks(Some(doc), Vec2::ZERO, |h| {
        let painted_hooks = Some((h.appearance, h.pattern));
        live::expanded_group_hooks(n, Hooks { clipping: true, appearance: Some(&appearance), painted_hooks, ..h })
    })
}

/// Expand for placement, charging generated copies and image pieces before allocating them.
pub fn expanded_live_group_bounded(doc: Option<&Document>, n: &Node, limit: usize) -> Option<(Node, usize)> {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_bounded(n, h, limit))
}

/// Expand for placement and debit generation work even if the expansion is refused.
pub fn expanded_live_group_charged(doc: Option<&Document>, n: &Node, left: &mut usize) -> Option<(Node, usize)> {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_charged(n, h, left))
}

/// [`expanded_live_group_charged`] with `appearance` in place of [`bake_appearance`] for the paths
/// that an envelope with Distort Appearance bends, retaining hidden members without expanding their art.
pub fn expanded_live_group_charged_with(
    doc: Option<&Document>,
    n: &Node,
    appearance: &dyn Fn(&Node) -> Option<Node>,
    left: &mut usize,
) -> Option<(Node, usize)> {
    with_hooks(doc, Vec2::ZERO, |h| {
        let hooks = Hooks { appearance: Some(appearance), visible_appearance_only: true, ..h };
        live::expanded_group_charged(n, hooks, left)
    })
}

/// Evaluate a live object for drawing into a plain group.
pub fn expanded_live_group_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expanded_group_hooks(n, h))
}

/// `n` with every live object in it replaced by its evaluated art ([`live::expand_deep_hooks`]):
/// what the exporters write for live objects.
pub fn expand_live_deep(doc: Option<&Document>, n: &Node) -> Node {
    with_hooks(doc, Vec2::ZERO, |h| live::expand_deep_hooks(n, h))
}

/// [`expand_live_deep`], with the groups that hold the copies of distorted Repeaters marked
/// ([`vectorcraft_doc::NodeExtras::repeater_copies`]).
pub(crate) fn expand_live_deep_marked(doc: &Document, n: &Node) -> Node {
    with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { mark_repeater_copies: true, ..h }))
}

/// Recursively evaluate live objects for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_deep_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expand_deep_hooks(n, h))
}

/// Evaluate live objects for a writer that draws mounted placements rebased to `origin`.
pub fn expand_live_deep_mounted(doc: &Document, n: &Node, origin: Vec2) -> Node {
    with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, ImageObject, NodeId, PatternDef, Symbol};

    /// An envelope of an instance draws its symbol's art whatever the visibility of the art's
    /// root, as the canvas draws the instance, and a hidden object inside the art stays out.
    #[test]
    fn an_envelope_draws_symbol_art_whose_root_is_hidden() {
        fn drawn(n: &Node) -> usize {
            if !n.visible {
                return 0;
            }
            n.children().map_or(1, |ch| ch.iter().map(|c| drawn(c)).sum())
        }
        let square = |id: u64, x: f64, visible: bool| {
            let fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            let look = Appearance::basic(fill, vectorcraft_doc::color::Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
            n.visible = visible;
            Arc::new(n)
        };
        let doc = |root_visible: bool| {
            let mut root = Node::group(NodeId(1), vec![square(2, 0.0, true), square(3, 20.0, false)]);
            root.visible = root_visible;
            let mut doc = Document::new(100.0, 100.0);
            doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(root) });
            doc
        };
        let instance = Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY }));
        let warp = |content| {
            Node::new(
                NodeId(5),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions::default(),
                    fidelity: 0.0,
                    editing: false,
                },
            )
        };
        let (hidden, visible) = (doc(false), doc(true));
        assert_eq!(outline_object(Some(&hidden), &instance).map(|n| drawn(&n)), Some(1));
        // The square beside the instance gives the envelope its box.
        let (alone, both) = (warp(vec![square(6, 40.0, true)]), warp(vec![square(6, 40.0, true), instance.clone()]));
        let art = expand_live_deep(Some(&hidden), &both);
        assert!(drawn(&art) > drawn(&expand_live_deep(Some(&hidden), &alone)), "{art:?}");
        assert_eq!(art, expand_live_deep(Some(&visible), &both));
        // A hidden instance stays hidden, whatever the visibility of the art's root.
        let mut off = Node::clone(&instance);
        off.visible = false;
        let off = warp(vec![square(6, 40.0, true), Arc::new(off)]);
        for doc in [&hidden, &visible] {
            let art = expand_live_deep(Some(doc), &off);
            assert_eq!(drawn(&art), drawn(&expand_live_deep(Some(doc), &alone)), "{art:?}");
        }
    }

    /// In an envelope that supplies a clipping region, a 3D effect on a group keeps the graphic it
    /// maps beside a hidden instance, and a linked opacity mask bends as elsewhere, an instance with
    /// a 3D effect in it included. A visible instance stays an instance.
    #[test]
    fn a_clipping_envelope_keeps_mapped_graphics_and_mask_art() {
        let square = |id: u64, x: f64, size: f64| {
            let fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            let look = Appearance::basic(fill, vectorcraft_doc::color::Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + size, size)), look)
        };
        let mut doc = Document::new(400.0, 400.0);
        doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(square(1, 0.0, 10.0)) });
        let instance = || Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let extrude = |graphics: serde_json::Value| {
            let params = serde_json::json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": graphics});
            crate::new_effect(crate::EXTRUDE, &params).unwrap()
        };
        let warp = |content: Node| {
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(content)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                fidelity: 0.0,
                editing: false,
            };
            Node::new(NodeId(3), kind)
        };
        let group = |visible: bool, graphics: serde_json::Value| {
            let mut member = instance();
            member.visible = visible;
            let mut group = Node::group(NodeId(4), vec![Arc::new(square(5, 0.0, 100.0)), Arc::new(member)]);
            group.appearance.effects.push(extrude(graphics));
            warp(group)
        };
        let mark = || serde_json::json!([{"symbol": "S"}]);
        let mapped = expanded_clipping_live_group(&doc, &group(false, mark()));
        assert!(mapped.count() > expanded_clipping_live_group(&doc, &group(false, serde_json::json!([]))).count(), "{mapped:?}");
        assert_eq!(mapped, expanded_live_group(Some(&doc), &group(false, mark())));

        let kept = |doc: &Document| {
            let mut kept = vec![];
            expanded_clipping_live_group(doc, &group(true, mark())).walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    kept.push(symbol.clone());
                }
            });
            kept
        };
        assert_eq!(kept(&doc), ["S"]);
        // Symbols named like the instances' temporary names are not built in their place.
        let mut named = doc.clone();
        for name in ["\0kept instance 0:S", "\0kept instance 1:S"] {
            named.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(square(1, 0.0, 10.0)) });
        }
        assert_eq!(kept(&named), ["S"]);

        let mut solid = instance();
        solid.appearance.effects.push(extrude(serde_json::json!([])));
        let mut masked = square(6, 0.0, 100.0);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(solid, true)));
        let masked = warp(masked);
        assert_eq!(expanded_clipping_live_group(&doc, &masked), expanded_live_group(Some(&doc), &masked));
    }

    #[test]
    fn review_refused_warp_charges_symbol_art() {
        assert_refused_warp_charges_art(false);
    }

    #[test]
    fn review_refused_warp_charges_pattern_art() {
        assert_refused_warp_charges_art(true);
    }

    fn assert_refused_warp_charges_art(use_pattern: bool) {
        let mut doc = Document::new(100.0, 100.0);
        let shape = || {
            Node::path(
                NodeId(1),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(
                    vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
                    vectorcraft_doc::color::Paint::None,
                    0.0,
                ),
            )
        };
        let art = Arc::new(Node::group(NodeId(2), (0..12).map(|_| Arc::new(shape())).collect()));
        doc.symbols.push(Symbol { name: "Source".into(), dynamic: true, art: art.clone() });
        let mut pattern = PatternDef::new("Tiles", vec![art]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(pattern);
        let mut symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Source".into(), xf: Affine::IDENTITY });
        symbol.extras_mut().repeater_color = Some(Box::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK)));
        let mut patterned = shape();
        patterned.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tiles"));
        let image = Node::new(
            NodeId(4),
            NodeKind::Image(Box::new(ImageObject {
                key: "fixture".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        let warp = |content| {
            Node::new(
                NodeId(5),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                    fidelity: 0.0,
                    editing: false,
                },
            )
        };
        let (_, image_cost) = expanded_live_group_bounded(Some(&doc), &warp(vec![Arc::new(image.clone())]), 1000).unwrap();
        let node = Arc::new(if use_pattern { patterned } else { symbol });
        // Supply a geometric frame even when the symbol instance has no bounds of its own.
        let mark = Arc::new(shape());
        let (_, art_cost) = expanded_live_group_bounded(Some(&doc), &warp(vec![mark.clone(), node.clone()]), 1000).unwrap();
        let mut left = image_cost - 2;
        let start = left;
        assert!(left >= art_cost && left < image_cost);
        assert!(expanded_live_group_charged(Some(&doc), &warp(vec![mark.clone(), node.clone(), Arc::new(image)]), &mut left).is_none());
        assert!(start - left >= art_cost - 1, "the earlier warp hook's discarded art spent generation capacity");
        let mut insufficient = art_cost / 2;
        assert!(expanded_live_group_charged(Some(&doc), &warp(vec![mark, node]), &mut insufficient).is_none(), "the outlined art cannot fit");
        assert!(insufficient > 0, "refusing the hook before cloning leaves capacity for another branch");
    }
}
