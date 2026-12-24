//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`]), except type's strokes, which paint
//! along its bent outlines at their own weight ([`bake_type_appearance`], #6644); with Distort
//! Pattern Fills the pattern tiles do.

use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::image_quad::{Density, max_stretch};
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
            let mut art = doc.place_symbol_art_reserving_for_angle(symbol, &art, *xf, n.bbox_angle, |most| {
                live::reserve_placement_work(|| most.saturating_sub(source_count as u64) as usize)
            })?;
            // The instance draws the definition's root even when the definition is hidden.
            art.visible = true;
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

/// [`expand_live_deep`] for a writer that draws the art under `placed` (in an instance or a
/// pattern's tile that scales it): the distorted images in it are cut as finely on the page as
/// ones placed directly.
pub fn expand_live_deep_placed(doc: &Document, n: &Node, placed: Affine) -> Node {
    for_page(placed, |density| with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { density, ..h })))
}

/// [`expand_live_deep_placed`], with the groups that hold the copies of distorted Repeaters marked
/// ([`vectorcraft_doc::NodeExtras::repeater_copies`]).
pub(crate) fn expand_live_deep_marked(doc: &Document, n: &Node, placed: Affine) -> Node {
    for_page(placed, |density| with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { mark_repeater_copies: true, density, ..h })))
}

/// The art `expand` makes, with images cut as finely as art drawn on the page under `placed` needs.
/// When that many pieces do not fit the budget of an evaluation, which then leaves art out, the
/// images are cut as in art of its own size instead, where that leaves nothing out. A budget the
/// caller set is then charged for that art only, and what the finer cut left out is not counted
/// ([`live::generation_refusals`]).
fn for_page(placed: Affine, expand: impl Fn(Option<Density>) -> Node) -> Node {
    let density = Density::page_at(max_stretch(placed));
    let (before, left) = (live::generation_refusals(), live::generation_left());
    let art = expand(Some(density));
    let refused = live::generation_refusals();
    if refused == before || density.tolerance >= Density::PAGE.tolerance {
        return art;
    }
    live::restore_generation(left);
    let coarse = expand(Some(Density::PAGE));
    if live::generation_refusals() != refused {
        return art;
    }
    live::forget_generation_refusals(before);
    coarse
}

/// Recursively evaluate live objects for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_deep_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expand_deep_hooks(n, h))
}

/// Evaluate live objects for a writer that draws mounted placements rebased to `origin`, under
/// `placed` as [`expand_live_deep_placed`] does.
pub fn expand_live_deep_mounted(doc: &Document, n: &Node, origin: Vec2, placed: Affine) -> Node {
    for_page(placed, |density| with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, Hooks { density, ..h })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, ImageObject, NodeId, PatternDef, Symbol};

    /// In art drawn ten times its size, the pieces of a distorted image overlap by as much on the
    /// page as those of an image placed directly, so by a tenth of it in the art, and an image in
    /// a group does too.
    #[test]
    fn a_distorted_image_in_enlarged_art_is_cut_for_the_page() {
        let image = ImageObject {
            key: "photo".into(),
            width: 100,
            height: 100,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let corners = [(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        image.set_image_corners(corners).unwrap();
        let group = Node::group(NodeId(2), vec![Arc::new(image.clone())]);
        let doc = Document::new(100.0, 100.0);
        // How far the clips of the pieces reach past the image's top edge, at y = 0.
        let past = |n: &Node, placed: Affine| {
            let mut top = 0.0_f64;
            expand_live_deep_placed(&doc, n, placed).walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { clipping: true, .. }) {
                    top = top.min(c.geometric_bounds().unwrap().y0);
                }
            });
            -top
        };
        for n in [&image, &group] {
            let (page, enlarged) = (past(n, Affine::IDENTITY), past(n, Affine::scale(10.0)));
            assert!(page > 0.3 && enlarged > 0.0 && enlarged < page / 5.0, "{page} pt, and {enlarged} pt in the art");
        }
    }

    /// Images whose pieces do not all fit an evaluation at the size on the page are cut as in art
    /// of its own size, unless that leaves art out too.
    #[test]
    fn art_too_fine_for_one_evaluation_is_cut_coarser() {
        // Art of one object for each cut whose evaluation leaves art out, and of two for the others.
        let expanded = |scale: f64, refused: &dyn Fn(Density) -> bool| {
            let before = live::generation_refusals();
            let art = for_page(Affine::scale(scale), |density| {
                let density = density.unwrap();
                let partial = refused(density);
                if partial {
                    live::with_generation_budget(0, || assert!(!live::charge_generated(1)));
                }
                let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, density.min_cell)), Appearance::default());
                Node::group(NodeId(2), (0..if partial { 1 } else { 2 }).map(|_| Arc::new(square.clone())).collect())
            });
            let children = art.children().unwrap();
            assert_eq!(live::generation_refusals() == before, children.len() == 2, "only art that is left out counts, at {scale}");
            (children.len(), children[0].geometric_bounds().unwrap().height())
        };
        let fine = |d: Density| d.tolerance < Density::PAGE.tolerance;
        assert_eq!(expanded(4.0, &|_| false), (2, 0.5), "cut for the page");
        assert_eq!(expanded(4.0, &fine), (2, 2.0), "cut as in art of its own size");
        assert_eq!(expanded(4.0, &|_| true), (1, 0.5), "no cut fits");
        assert_eq!(expanded(1.0, &|_| true), (1, 2.0), "no finer cut to give up");
    }

    /// The coarser cut has all of the budget around it that the finer one started with, as in a PDF,
    /// which evaluates live art inside a budget of its own.
    #[test]
    fn the_coarser_cut_fits_the_budget_the_finer_one_used_up() {
        live::with_generation_budget(10, || {
            let made = |pieces: usize| {
                let art = for_page(Affine::scale(4.0), |density| {
                    let pieces = if density.unwrap().tolerance < Density::PAGE.tolerance { 20 } else { pieces };
                    let kept = if live::charge_generated(pieces) { pieces } else { 1 };
                    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
                    Node::group(NodeId(2), (0..kept).map(|_| Arc::new(square.clone())).collect())
                });
                art.children().unwrap().len()
            };
            assert_eq!((made(6), live::generation_left()), (6, Some(4)));
            assert_eq!((made(5), live::generation_left()), (1, Some(0)), "neither cut fits what is left");
        });
    }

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

    /// With Distort Pattern Fills, a pattern fill that needs too many tiles stays a pattern fill of
    /// the bent shape, as without the option. One whose tiles fit bends as its tiles.
    #[test]
    fn an_envelope_keeps_a_pattern_fill_that_needs_too_many_tiles() {
        use vectorcraft_doc::color::{Color, Paint};
        let square = |id: u64, size: f64, fill: Paint| {
            let look = Appearance::basic(fill, Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look))
        };
        let mut doc = Document::new(100.0, 100.0);
        doc.patterns.push(PatternDef::new("Tiles", vec![square(1, 10.0, Paint::solid(Color::BLACK))]));
        // The bent paths that each kind of fill gives.
        let bent = |scale: f64, distort_pattern_fills: bool| {
            let tiled = Paint::Pattern { pattern: "Tiles".into(), xf: Affine::scale(scale) };
            let envelope = Node::new(
                NodeId(3),
                NodeKind::Envelope {
                    content: vec![square(2, 100.0, tiled)],
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills, ..Default::default() },
                    fidelity: 0.0,
                    editing: false,
                },
            );
            let (mut patterned, mut solid) = (vec![], 0);
            expand_live_deep(Some(&doc), &envelope).walk(&mut |n| match n.appearance.fill_paint() {
                Paint::Pattern { .. } => patterned.push(n.path_data().cloned()),
                Paint::Solid { .. } => solid += 1,
                _ => {}
            });
            (patterned, solid)
        };
        let (patterned, solid) = bent(1e-3, true);
        assert_eq!((patterned.len(), solid), (1, 0));
        assert_eq!(patterned, bent(1e-3, false).0);
        let (patterned, solid) = bent(1.0, true);
        assert!(patterned.is_empty() && solid > 0, "{patterned:?}, {solid}");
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
