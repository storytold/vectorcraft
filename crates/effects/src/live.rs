//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`]), except type's strokes, which paint
//! along its bent outlines at their own weight ([`bake_type_appearance`], #6644); with Distort
//! Pattern Fills the pattern tiles do.

use std::cell::Cell;
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::image_quad::{Density, max_stretch};
use vectorcraft_doc::live::{self, Hooks, Outliner, TileArt};
use vectorcraft_doc::placed_document::rebase_materialized_art;
use vectorcraft_doc::{Document, Node, NodeKind, Scaling};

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
    // Is the art of a pattern's tile being evaluated? The fill that places the tile is rebased already.
    let in_tile = Cell::new(false);
    let outline = |n: &Node| {
        let mut placed = outline_object(doc, n)?;
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) && !in_tile.get() {
            rebase_materialized_art(&mut placed, origin);
        }
        Some(placed)
    };
    // Everything in a tile scales with the pattern, as the canvas draws it.
    let scaling = Scaling { strokes: true, effects: Some(crate::scale_effect), symbol_art_strokes: true, patterns: true, ..Default::default() };
    let tiles = |name: &str, xf: Affine, region: Rect, art: TileArt| {
        let art = |n: &Node| {
            let outer = in_tile.replace(true);
            let art = crate::geometry::with_outlines_placed(xf, || art(n));
            in_tile.set(outer);
            art
        };
        doc?.pattern(name)?.instances_in_for_warp(xf, region, scaling, &art)
    };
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
/// caller set is then charged for that art only.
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
    if live::generation_refusals() == refused { coarse } else { art }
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

    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, Dash, StrokeLayer};

    /// A document whose pattern "Tiles" has a 10 by 10 pt tile of `art`.
    fn tiled_doc(art: Node) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let mut pattern = PatternDef::new("Tiles", vec![Arc::new(art)]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(pattern);
        doc
    }

    /// A 40 by 40 pt square that "Tiles" placed by `xf` fills, in an envelope that keeps its shape,
    /// with Distort Appearance and Distort Pattern Fills.
    fn enveloped(xf: Affine) -> Node {
        let look = Appearance::basic(Paint::Pattern { pattern: "Tiles".into(), xf }, Paint::None, 0.0);
        let square = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| craft_geom::Point::new(x, y)).to_vec();
        Node::new(
            NodeId(3),
            NodeKind::Envelope {
                content: vec![Arc::new(square)],
                kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                fidelity: 0.0,
                editing: false,
            },
        )
    }

    /// A 6 by 0 pt line with a 1 pt stroke that `change` changes.
    fn stroked_line(change: impl FnOnce(&mut StrokeLayer)) -> Node {
        let line = shapes::line(craft_geom::Point::new(2.0, 5.0), craft_geom::Point::new(8.0, 5.0));
        let mut n = Node::path(NodeId(1), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        change(n.appearance.stroke_mut().unwrap());
        n
    }

    /// The shapes with a solid fill in `n`, and the widths of the strokes left in it.
    fn painted(n: &Node) -> (Vec<Node>, Vec<f64>) {
        let (mut filled, mut widths) = (vec![], vec![]);
        n.walk(&mut |n| {
            for item in &n.appearance.items {
                match item {
                    AppearanceItem::Fill(f) if matches!(f.paint, Paint::Solid { .. }) => filled.push(n.clone()),
                    AppearanceItem::Stroke(s) if !matches!(s.paint, Paint::None) => widths.push(s.width),
                    _ => {}
                }
            }
        });
        (filled, widths)
    }

    /// The strokes in a pattern's tile that an envelope bends are as wide as the pattern's placement
    /// draws them, their dashes as long, and a stretched tile stretches them.
    #[test]
    fn an_envelope_scales_the_strokes_in_a_pattern_with_the_pattern() {
        let dashes = |st: &mut StrokeLayer| st.dash = Some(Dash { pattern: vec![2.0, 2.0], offset: 0.0, align_corners: false });
        for (xf, line, parts, size) in [
            (Affine::IDENTITY, stroked_line(|_| {}), 1, (6.0, 1.0)),
            (Affine::scale(4.0), stroked_line(|_| {}), 1, (24.0, 4.0)),
            (Affine::scale(4.0), stroked_line(dashes), 2, (24.0, 4.0)),
            (Affine::scale_non_uniform(4.0, 1.0), stroked_line(|_| {}), 1, (24.0, 1.0)),
            (Affine::scale_non_uniform(2.0, 4.0), stroked_line(|_| {}), 1, (12.0, 4.0)),
        ] {
            let (outlines, strokes) = painted(&expand_live_deep(Some(&tiled_doc(line)), &enveloped(xf)));
            assert!(!outlines.is_empty() && strokes.is_empty(), "{xf:?}: {} outlines, {strokes:?}", outlines.len());
            for outline in outlines {
                let b = outline.geometric_bounds().unwrap();
                assert!((b.width() - size.0).abs() < 0.01 && (b.height() - size.1).abs() < 0.01, "{xf:?}: {b:?}, not {size:?}");
                assert_eq!(outline.path_data().unwrap().subpaths.len(), parts, "{xf:?}");
            }
        }
    }

    /// The outline of a stroke in a much enlarged tile is as close to the stroke as on the page.
    #[test]
    fn an_envelope_outlines_the_strokes_of_an_enlarged_pattern_for_the_page() {
        let circle = shapes::ellipse(Rect::new(0.02, 0.02, 0.06, 0.06));
        let mut art = Node::path(NodeId(1), circle, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01));
        // A width profile, so that the outline is one of its own.
        art.appearance.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let mut doc = tiled_doc(art);
        doc.patterns[0].tile = Rect::new(0.0, 0.0, 0.08, 0.08);
        let (outlines, _) = painted(&expand_live_deep(Some(&doc), &enveloped(Affine::scale(500.0))));
        assert!(!outlines.is_empty());
        for outline in outlines {
            let middle = outline.geometric_bounds().unwrap().center();
            for anchor in outline.path_data().unwrap().subpaths.iter().flat_map(|s| &s.anchors) {
                let r = anchor.p.distance(middle);
                assert!((r - 7.5).abs().min((r - 12.5).abs()) < 0.1, "{r} pt from the middle");
            }
        }
    }

    /// The mesh of a gradient across a stroke in a much enlarged tile reaches past the stroke by as
    /// little as on the page.
    #[test]
    fn an_envelope_cuts_the_stroke_gradients_of_an_enlarged_pattern_for_the_page() {
        let circle = shapes::ellipse(Rect::new(0.02, 0.02, 0.06, 0.06));
        let ramp = Paint::Gradient(Box::new(vectorcraft_doc::color::GradientPaint::new(vectorcraft_doc::color::Gradient::default())));
        let mut art = Node::path(NodeId(1), circle, Appearance::basic(Paint::None, ramp, 0.01));
        art.appearance.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Across;
        let mut doc = tiled_doc(art);
        doc.patterns[0].tile = Rect::new(0.0, 0.0, 0.08, 0.08);
        let mut points = 0;
        expand_live_deep(Some(&doc), &enveloped(Affine::scale(500.0))).walk(&mut |n| {
            let NodeKind::Mesh(mesh) = &n.kind else { return };
            for p in &mesh.points {
                // The stroke is from 7.5 to 12.5 pt from the middle.
                let r = p.p.distance(craft_geom::Point::new(20.0, 20.0));
                assert!((5.0..15.0).contains(&r), "{r} pt from the middle");
                points += 1;
            }
        });
        assert!(points > 0, "no mesh");
    }

    /// Bending the evaluated tiles does not go on into a symbol that shows itself, past the depth at
    /// which evaluating them stopped.
    #[test]
    fn an_envelope_expands_a_symbol_in_a_pattern_to_one_depth() {
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY });
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = Node::path(NodeId(5), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), look);
        let mut doc = tiled_doc(Node::group(NodeId(6), vec![Arc::new(square.clone()), Arc::new(instance.clone())]));
        let art = Node::group(NodeId(7), vec![Arc::new(square), Arc::new(instance)]);
        doc.symbols.push(Symbol { name: "Loop".into(), dynamic: false, art: Arc::new(art) });
        // Four times the size, one tile covers the square.
        let (squares, _) = painted(&expand_live_deep(Some(&doc), &enveloped(Affine::scale(4.0))));
        let depth = live::MAX_HOOK_DEPTH as usize;
        assert!(squares.len() > 1 && squares.len() <= depth + 1, "{} squares", squares.len());
    }

    /// A brushed stroke and the strokes of type stay strokes, as wide as the pattern's placement draws
    /// them. In a stretched tile, type's strokes are outlines, which stretch.
    #[test]
    fn an_envelope_scales_the_strokes_it_keeps_in_a_pattern() {
        let brushed = stroked_line(|st| st.brush = Some("Pen".into()));
        let style = vectorcraft_doc::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(1.0, 9.0), "A", style);
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let strokes = |art: &Node, xf| painted(&expand_live_deep(Some(&tiled_doc(art.clone())), &enveloped(xf))).1;
        for art in [&brushed, &text] {
            let widths = strokes(art, Affine::scale(4.0));
            assert!(!widths.is_empty() && widths.iter().all(|w| (w - 4.0).abs() < 1e-6), "{widths:?}");
        }
        assert_eq!(strokes(&text, Affine::scale_non_uniform(4.0, 2.0)), Vec::<f64>::new());
    }

    /// The round corners of a live rectangle in a stretched tile stretch with it.
    #[test]
    fn an_envelope_stretches_the_corners_in_a_pattern() {
        let live = vectorcraft_doc::LiveShape::Rectangle {
            w: 8.0,
            h: 8.0,
            radii: [2.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((1.0, 1.0)),
        };
        let mut art = Node::path(NodeId(1), live.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let NodeKind::Path { live: shape, .. } = &mut art.kind else { panic!("a path") };
        *shape = Some(Box::new(live));
        let (rects, _) = painted(&expand_live_deep(Some(&tiled_doc(art)), &enveloped(Affine::scale_non_uniform(4.0, 2.0))));
        assert!(!rects.is_empty());
        for rect in rects {
            let b = rect.geometric_bounds().unwrap();
            let top = rect.path_data().unwrap().subpaths.iter().flat_map(|s| &s.anchors).filter(|a| (a.p.y - b.y0).abs() < 1e-3);
            let start = top.map(|a| a.p.x - b.x0).fold(f64::INFINITY, f64::min);
            assert!((start - 8.0).abs() < 0.1, "the top edge starts {start} pt from the left");
        }
    }

    /// A pattern in a pattern's tile, painted directly or by a symbol's art, is placed with the tile,
    /// also for a writer of a mounted placement, whose fills are rebased already.
    #[test]
    fn an_envelope_places_the_patterns_in_a_pattern_with_the_pattern() {
        let look = Appearance::basic(Paint::Pattern { pattern: "Inner".into(), xf: Affine::translate((1.0, 0.0)) }, Paint::None, 0.0);
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), look);
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        for art in [square.clone(), instance] {
            let mut doc = tiled_doc(art);
            doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(square.clone()) });
            doc.patterns.push(PatternDef::new("Inner", vec![Arc::new(stroked_line(|_| {}))]));
            for origin in [Vec2::ZERO, Vec2::new(100.0, 0.0)] {
                let mut placed = vec![];
                expand_live_deep_mounted(&doc, &enveloped(Affine::scale(4.0)), origin, Affine::IDENTITY).walk(&mut |n| {
                    if let Paint::Pattern { xf, .. } = n.appearance.fill_paint() {
                        placed.push(xf.as_coeffs());
                    }
                });
                let with_tile = |xf: &[f64; 6]| *xf == [4.0, 0.0, 0.0, 4.0, 4.0, 0.0];
                assert!(!placed.is_empty() && placed.iter().all(with_tile), "rebased by {origin:?}: {placed:?}");
            }
        }
    }

    /// The strokes in an unlinked opacity mask in a pattern's tile scale with the pattern too.
    #[test]
    fn an_envelope_scales_the_strokes_in_the_masks_of_a_pattern() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(5), shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), look);
        for linked in [false, true] {
            let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(stroked_line(|_| {}), true) };
            art.extras_mut().mask = Some(Box::new(mask));
            let (masked, _) = painted(&expand_live_deep(Some(&tiled_doc(art.clone())), &enveloped(Affine::scale_non_uniform(4.0, 2.0))));
            assert!(!masked.is_empty());
            for n in masked {
                let (outlines, strokes) = painted(&n.extras().mask.as_ref().unwrap().art);
                assert!(outlines.len() == 1 && strokes.is_empty(), "linked: {linked}, {} outlines, {strokes:?}", outlines.len());
                let b = outlines[0].geometric_bounds().unwrap();
                assert!((b.width() - 24.0).abs() < 0.01 && (b.height() - 2.0).abs() < 0.01, "linked: {linked}, {b:?}");
            }
        }
    }

    /// The strokes of type that is outlines already, in the mask of the object a pattern fills, bend as
    /// the strokes of other art do: only type in the pattern keeps its strokes.
    #[test]
    fn an_envelope_outlines_the_mask_strokes_of_an_object_that_a_pattern_fills() {
        let mut outlines = Node::group(NodeId(5), vec![Arc::new(stroked_line(|_| {}))]);
        outlines.extras_mut().type_outlines = true;
        let mut envelope = enveloped(Affine::IDENTITY);
        let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope") };
        let mask = vectorcraft_doc::OpacityMask { linked: true, ..vectorcraft_doc::OpacityMask::new(outlines, true) };
        Arc::make_mut(&mut content[0]).extras_mut().mask = Some(Box::new(mask));
        let mut masks = vec![];
        expand_live_deep(Some(&tiled_doc(stroked_line(|_| {}))), &envelope).walk(&mut |n| {
            if let Some(mask) = &n.extras().mask {
                let (outlines, strokes) = painted(&mask.art);
                masks.push((outlines.len(), strokes));
            }
        });
        assert_eq!(masks, [(1, vec![])]);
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
