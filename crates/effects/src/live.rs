//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`], and [`bake_container_appearance`] for
//! groups and for the art of type, symbol instances, live objects and placed documents), except
//! type's strokes, which paint along its bent outlines at their own weight
//! ([`bake_type_appearance`], #6644); with Distort Pattern Fills the pattern tiles do.

use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::live::{self, Hooks, Outliner};
use vectorcraft_doc::placed_document::rebase_materialized_art;
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::bake::bake_appearance_for_effects;
use crate::{bake_appearance, bake_container_appearance, bake_type_appearance, clipping_text_runs, outline_text, separate_clipping_text_paint};

/// Most objects that baking the appearance of one group may generate, the art of the live objects in
/// it included, before that art is charged to the limit of the caller, such as print's.
const MAX_ROW_GROUP_WORK: usize = 200_000;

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
    outline_placed(doc, n, true)
}

/// [`outline_object`], which clips the cells of 9-slice guides or, without `clip_slices`, places
/// each object once by them ([`Document::place_symbol_art_unclipped`]).
fn outline_placed(doc: Option<&Document>, n: &Node, clip_slices: bool) -> Option<Node> {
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
            let reserve = |most: u64| live::reserve_placement_work(|| most.saturating_sub(source_count as u64) as usize);
            let unclipped = if clip_slices { None } else { doc.symbol_slice_map(symbol, *xf) };
            let mut art = match unclipped {
                None => doc.place_symbol_art_reserving_for_angle(symbol, &art, *xf, n.bbox_angle, reserve)?,
                Some(map) => {
                    if !reserve(map.most_placed_unclipped(&art, doc)) {
                        return None;
                    }
                    doc.place_symbol_art_unclipped(symbol, &art, *xf)?
                }
            };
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
/// a path's paints and clipping geometry. A group or layer keeps its members, and type becomes the
/// glyph outlines its effects reshape.
pub(crate) fn bake_clip_appearance(n: &Node) -> Option<Node> {
    match n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Text(_) => {
            crate::clip::with_clip_effects_applied(n)
        }
        _ => None,
    }
}

/// Clip group or clipping layer `n` with what its clipping type paints as art of its own, before an
/// envelope bends it ([`Hooks::separate_clip`]). The type stays type, so its effects reshape the
/// region and the paint alike.
pub(crate) fn separate_type_paint(n: &Node) -> Option<Node> {
    separate_clipping_text_paint(n, true)
}

/// [`outline_object`], with the art of a symbol instance rebased to `origin`. Its 9-slice cells are
/// clipped only for a writer that clips ([`crate::bake::clips_slices`]).
fn outline_rebased(doc: Option<&Document>, n: &Node, origin: Vec2) -> Option<Node> {
    let mut placed = outline_placed(doc, n, crate::bake::clips_slices())?;
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        rebase_materialized_art(&mut placed, origin);
    }
    Some(placed)
}

/// [`outline_object`] for a live member of a group or layer being baked, with the art of a symbol
/// instance rebased to the origin in force ([`Mounted`]). In a group or layer that takes the shapes
/// of its members ([`crate::reshape::PathShapes`]), that art is marked for the group's own fills and
/// strokes ([`vectorcraft_doc::NodeExtras::symbol_art`]).
pub(crate) fn outline_showing(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut art = outline_rebased(doc, n, ORIGIN.get())?;
    if crate::reshape::PathShapes::on() && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        art.extras_mut().symbol_art = true;
    }
    Some(art)
}

thread_local! {
    /// The origin that the art of symbol instances is rebased to while the appearance of a group or
    /// layer is baked ([`Mounted`]).
    static ORIGIN: std::cell::Cell<Vec2> = const { std::cell::Cell::new(Vec2::ZERO) };
}

/// Until it is dropped, the live members of a group or layer being baked rebase the art of symbol
/// instances to the origin given to [`Self::enter`]. It holds the origin that applied before.
pub(crate) struct Mounted(Vec2);

impl Mounted {
    pub(crate) fn enter(origin: Vec2) -> Self {
        Self(ORIGIN.replace(origin))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        ORIGIN.set(self.0);
    }
}

/// Run `f` with the hooks live evaluation needs; symbols and patterns come from `doc` (without a
/// document, symbol instances and pattern tiles stay as they are).
fn with_hooks<R>(doc: Option<&Document>, origin: Vec2, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks_for(doc, origin, false, f)
}

/// [`with_hooks`], with [`Hooks::visible_appearance_only`] set to `visible_only`.
fn with_hooks_for<R>(doc: Option<&Document>, origin: Vec2, visible_only: bool, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let outline = |n: &Node| outline_rebased(doc, n, origin);
    let tiles = |name: &str, xf: Affine, region: Rect| doc?.pattern(name)?.instances_in_for_warp(xf, region);
    let container = |n: &Node| {
        let _origin = Mounted::enter(origin);
        bake_container_appearance(doc, n, visible_only)
    };
    let appearance = |n: &Node| bake_appearance(doc, n).or_else(|| container(n));
    let type_appearance = |n: &Node| bake_type_appearance(doc, n).or_else(|| container(n));
    f(Hooks {
        outline: Some(&outline),
        outline_clip: Some(&clipping_text_runs),
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        clip_appearance: Some(&bake_clip_appearance),
        visible_appearance_only: visible_only,
        live_effects: Some(&crate::reshape::live_effects),
        separate_clip: Some(&separate_type_paint),
        separate_clip_paint: Some(&crate::reshape::separate_clip),
        pattern: Some(&tiles),
        symbols: doc,
        ..Default::default()
    })
}

/// Run `f` with the hooks for what an envelope bends with its art, when effects are then applied to
/// that art: strokes, geometry effects, those of groups and layers with their own fills and strokes
/// ([`bake_container_appearance`]), and pattern tiles, as [`with_hooks`] gives them, except that
/// a stroke with a gradient along or across it stays a stroke ([`bake_appearance_for_effects`]).
/// What a clipping path paints is taken out of it first, so its region keeps its shape. `doc` gives
/// the patterns and the swatches that live-effect plug-ins name (without one, pattern fills stay as
/// they are).
///
/// Nothing is baked once `reserve` refuses, nor for art whose shapes something else takes
/// ([`crate::reshape::PathShapes`]). When the caller requires complete outlines
/// ([`crate::try_live_outlines`]), a stroke too complex to outline in art that does not draw stays a
/// stroke and is not reported ([`crate::HiddenArt`]). While strokes are marked for the effects of a
/// symbol instance's fill and stroke, pattern fills stay as they are, so that each takes those
/// effects as one fill.
pub(crate) fn with_distort_hooks<R>(doc: Option<&Document>, reserve: Option<&dyn Fn(usize) -> bool>, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let open = || !crate::reshape::PathShapes::on() && reserve.is_none_or(|reserve| reserve(0));
    let bake = |bake: &dyn Fn() -> Option<Node>| open().then(|| crate::HiddenArt::bake(bake)).flatten();
    let container = |n: &Node| {
        let visible_only = crate::requires_complete_outlines();
        let Some(reserve) = reserve else { return bake_container_appearance(doc, n, visible_only) };
        let mut left = MAX_ROW_GROUP_WORK;
        match live::with_placement_work(&mut left, || (bake_container_appearance(doc, n, visible_only), 0)) {
            Some((art, _)) => art,
            None => {
                // The caller refuses the whole evaluation, as it does art past its own limit.
                reserve(usize::MAX);
                None
            }
        }
    };
    let appearance = |n: &Node| bake(&|| bake_appearance_for_effects(doc, n).or_else(|| container(n)));
    let type_appearance = |n: &Node| bake(&|| bake_type_appearance(doc, n).or_else(|| container(n)));
    let clip_appearance = |n: &Node| bake(&|| bake_clip_appearance(n));
    let separate_clip_paint = |n: &Node| bake(&|| crate::reshape::separate_clip(n));
    let tiles = |name: &str, xf: Affine, region: Rect| {
        if !open() {
            return None;
        }
        doc?.pattern(name)?.instances_in_for_warp(xf, region)
    };
    f(Hooks {
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        clip_appearance: Some(&clip_appearance),
        separate_clip_paint: Some(&separate_clip_paint),
        pattern: if crate::reshape::marks_strokes() { None } else { Some(&tiles) },
        live_effects: Some(&crate::reshape::live_effects),
        enter_hidden: Some(&|| Box::new(crate::HiddenArt::enter())),
        ..Default::default()
    })
}

fn with_drawing_hooks<R>(doc: Option<&Document>, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks_for(doc, Vec2::ZERO, crate::requires_complete_outlines(), f)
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

/// [`expanded_live_group_charged`] with `appearance` in place of [`bake_appearance`] and
/// [`bake_container_appearance`] for the paths, groups and layers that an envelope with Distort
/// Appearance bends, retaining hidden members without expanding their art.
pub fn expanded_live_group_charged_with(
    doc: Option<&Document>,
    n: &Node,
    appearance: &dyn Fn(&Node) -> Option<Node>,
    left: &mut usize,
) -> Option<(Node, usize)> {
    with_hooks_for(doc, Vec2::ZERO, true, |h| {
        let hooks = Hooks { appearance: Some(appearance), ..h };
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

/// [`expand_live_deep`] for a live member of a group or layer being baked, leaving the objects that
/// do not draw as they are with `visible_only` ([`Hooks::visible_appearance_only`]). A stroke with a
/// gradient along or across it stays a stroke on the bent path, which the effects of the group or
/// layer reshape, and so does one at 0% opacity ([`bake_appearance_for_effects`]). One too complex
/// to outline in art that does not draw is not reported ([`crate::HiddenArt`]). A visible live
/// object inside `n` with effects of its own becomes the art it draws with them
/// ([`crate::reshape::bent_member_art`], which `nodes` limits). In a group or layer that takes the
/// shapes of its members ([`crate::reshape::PathShapes`]), strokes stay strokes on the bent paths.
pub(crate) fn expand_live_deep_showing(doc: Option<&Document>, n: &Node, visible_only: bool, nodes: &crate::reshape::SymbolNodes) -> Node {
    let open = || !crate::reshape::PathShapes::on();
    let bake = |bake: &dyn Fn() -> Option<Node>| open().then(|| crate::HiddenArt::bake(bake)).flatten();
    let container = |n: &Node| bake_container_appearance(doc, n, visible_only);
    let appearance = |n: &Node| bake(&|| bake_appearance_for_effects(doc, n).or_else(|| container(n)));
    let type_appearance = |n: &Node| bake(&|| bake_type_appearance(doc, n).or_else(|| container(n)));
    let clip_appearance = |n: &Node| bake(&|| bake_clip_appearance(n));
    let separate_clip_paint = |n: &Node| bake(&|| crate::reshape::separate_clip(n));
    let origin = ORIGIN.get();
    let outline = |n: &Node| outline_showing(doc, n);
    let live_member = |m: &Node, _: usize| {
        let has_effects = m.appearance.effects.iter().any(|e| e.visible);
        has_effects.then(|| crate::reshape::bent_member_art(doc, m, visible_only, nodes)).flatten()
    };
    with_hooks_for(doc, origin, visible_only, |h| {
        let tiles = |name: &str, xf: Affine, region: Rect| h.pattern.filter(|_| open()).and_then(|tiles| tiles(name, xf, region));
        let hooks = Hooks {
            outline: Some(&outline),
            appearance: Some(&appearance),
            type_appearance: Some(&type_appearance),
            clip_appearance: Some(&clip_appearance),
            separate_clip_paint: Some(&separate_clip_paint),
            pattern: Some(&tiles),
            live_member: Some(&live_member),
            enter_member: Some(&crate::reshape::enter_shown_member),
            enter_hidden: Some(&|| Box::new(crate::HiddenArt::enter())),
            ..h
        };
        live::expand_deep_hooks(n, hooks)
    })
}

/// Evaluate live objects for a writer that draws mounted placements rebased to `origin`.
pub fn expand_live_deep_mounted(doc: &Document, n: &Node, origin: Vec2) -> Node {
    with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Point, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, CharStyle, ImageObject, NodeId, PatternDef, Symbol, TextKind, TextObject};

    /// `n` bent by an arc envelope whose contents span the same box whatever `n` is.
    fn bent(doc: &Document, n: Node, options: EnvelopeOptions) -> Node {
        (*expanded_live_group(Some(doc), &enveloped(n, options)).children().unwrap()[1]).clone()
    }

    /// The envelope of [`bent`]: a frame, then `n`.
    fn enveloped(n: Node, options: EnvelopeOptions) -> Node {
        let frame = shapes::rectangle(Rect::new(-20.0, -20.0, 60.0, 60.0));
        let frame = Node::path(NodeId(900), frame, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        Node::new(
            NodeId(901),
            NodeKind::Envelope {
                content: vec![Arc::new(frame), Arc::new(n)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 40.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options,
                fidelity: 50.0,
                editing: false,
            },
        )
    }

    /// Area type "H" with a red fill, a black stroke and a yellow frame.
    fn painted_type() -> Node {
        let solid = |r, g, b| Paint::solid(Color::rgb(r, g, b));
        let mut text = TextObject::point(Point::ZERO, "H", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(2.0, 2.0, 38.0, 38.0)) };
        let style = &mut text.runs[0].style;
        style.fill = solid(1.0, 0.0, 0.0);
        (style.stroke, style.stroke_width) = (solid(0.0, 0.0, 0.0), 1.0);
        text.type_path_paint = Some(Box::new(Appearance::basic(solid(1.0, 1.0, 0.0), Paint::None, 0.0)));
        Node::new(NodeId(10), NodeKind::Text(Box::new(text)))
    }

    fn unpainted(mut text: Node) -> Node {
        crate::reshape::clear_clipping_text_paint(&mut text);
        text
    }

    fn square(id: u64, look: Appearance) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(5.0, 5.0, 30.0, 30.0)), look)
    }

    /// `clip` clipping a black square that covers it.
    fn clipping(clip: Node) -> Node {
        let shown = Node::path(
            NodeId(20),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        Node::new(NodeId(21), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true })
    }

    fn paths(n: &Node) -> Vec<craft_geom::PathData> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                out.push(path.clone());
            }
        });
        out
    }

    /// Whether any object in `n` has a pattern fill, and whether any has a stroke that paints.
    fn unbent_paint(n: &Node) -> (bool, bool) {
        let (mut pattern, mut stroke) = (false, false);
        n.walk(&mut |c| {
            for item in &c.appearance.items {
                pattern |= matches!(item.paint(), Paint::Pattern { .. });
                stroke |= matches!(item, vectorcraft_doc::AppearanceItem::Stroke(s) if !s.paint.is_none());
            }
        });
        (pattern, stroke)
    }

    fn doc_with_tiles() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let art =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut pattern = PatternDef::new("Tiles", vec![Arc::new(art)]);
        pattern.tile = Rect::new(0.0, 0.0, 5.0, 5.0);
        doc.patterns.push(pattern);
        doc
    }

    #[test]
    fn envelopes_bend_the_pattern_fill_and_stroke_of_a_clipping_path() {
        let doc = doc_with_tiles();
        let tiles = || vectorcraft_doc::pattern::pattern_paint("Tiles");
        let line = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(tiles(), line(), 4.0);
        let mut fill_only = look.clone();
        fill_only.items.truncate(1);
        let fill = paths(&bent(&doc, square(10, fill_only), options));
        let stroke = paths(&bent(&doc, square(10, Appearance::basic(Paint::None, line(), 4.0)), options));
        let region = bent(&doc, square(10, Appearance::default()), options).geometric_bounds().unwrap();
        assert!(fill.len() > 2 && !stroke.is_empty());

        let mut marked = square(10, look.clone());
        marked.set_clipping_path(true);
        // The pieces that geometry effects on a clipping path's fill and stroke leave.
        let piece = |item: usize| {
            let mut one = look.clone();
            one.items = vec![look.items[item].clone()];
            Arc::new(square(10, one))
        };
        let mut pieces = Node::group(NodeId(10), vec![piece(0), piece(1)]);
        pieces.extras_mut().clip_pieces = true;
        let mut layer = Node::layer(NodeId(22), "Clipping layer", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = clipping(square(10, look.clone())).children().unwrap().clone();
        layer.set_clips(true);
        for source in [clipping(square(10, look.clone())), clipping(marked), clipping(pieces), layer] {
            let art = bent(&doc, source, options);
            assert!(!art.clips(), "the stroke paints outside the clip");
            let [inner, over] = art.children().unwrap().as_slice() else { panic!("the clip group and the stroke: {art:?}") };
            let [clip, behind, _shown] = inner.children().unwrap().as_slice() else { panic!("the region, the tiles and the art: {inner:?}") };
            assert!(inner.clips() && clip.is_clipping_path() && !crate::clip_paints(clip));
            let clipped = clip.geometric_bounds().unwrap();
            assert!((clipped.x0 - region.x0).abs() < 0.01 && (clipped.y1 - region.y1).abs() < 0.01, "{clipped:?} {region:?}");
            assert_eq!(paths(behind), fill, "the tiles bend as those of a path that does not clip");
            assert_eq!(paths(over), stroke, "the stroke bends as that of a path that does not clip");
        }

        let mut compound = Node::new(
            NodeId(11),
            NodeKind::Compound { children: vec![Arc::new(square(10, Appearance::default()))], rule: craft_geom::FillRule::EvenOdd },
        );
        compound.appearance = look.clone().into();
        assert_eq!(unbent_paint(&bent(&doc, clipping(compound), options)), (false, false));

        // The tiles follow Distort Pattern Fills alone, and without Distort Appearance nothing is taken apart.
        let art = bent(&doc, clipping(square(10, look.clone())), EnvelopeOptions { distort_pattern_fills: false, ..options });
        assert_eq!(unbent_paint(&art), (true, false));
        let art = bent(&doc, clipping(square(10, look.clone())), EnvelopeOptions { distort_appearance: false, ..options });
        assert!(art.clips() && unbent_paint(&art) == (true, true));
    }

    #[test]
    fn envelopes_take_only_drawn_paint_out_of_a_clipping_path() {
        let doc = doc_with_tiles();
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::BLACK), 4.0);
        let mut hidden = square(10, look.clone());
        hidden.visible = false;
        // The clipping path of `group` is still one path that holds its fill and stroke as they are.
        let holds_its_paint = |group: &Node, paint| {
            assert!(group.clips() && group.children().unwrap().len() == 2, "nothing is taken out: {group:?}");
            let clip = &group.children().unwrap()[0];
            assert!(matches!(clip.kind, NodeKind::Path { .. }), "{clip:?}");
            assert_eq!(unbent_paint(clip), paint);
        };
        // A hidden clipping path paints nothing.
        holds_its_paint(&bent(&doc, clipping(hidden), options), (true, true));

        // A clip group that is a clipping path itself gives only its region.
        let nested = bent(&doc, clipping(clipping(square(10, look))), options);
        assert!(nested.clips());
        holds_its_paint(&nested.children().unwrap()[0], (true, true));

        // Distort Appearance does not outline a brushed stroke, so it stays on the clipping path.
        let mut brushed = square(10, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        brushed.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
        holds_its_paint(&bent(&doc, clipping(brushed.clone()), options), (false, true));

        // A pattern fill that bends takes the brushed stroke out too: it stays a stroke with its brush, over the clip group.
        brushed.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::BLACK), 4.0).into();
        brushed.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
        let group = bent(&doc, clipping(brushed), options);
        let [clipped, stroke] = group.children().unwrap().as_slice() else { panic!("a clip group and its stroke: {group:?}") };
        assert!(!group.clips() && clipped.clips(), "{group:?}");
        assert!(matches!(stroke.kind, NodeKind::Path { .. }), "{stroke:?}");
        assert_eq!(stroke.appearance.stroke().unwrap().brush.as_deref(), Some("Test brush"));
    }

    /// An Outline Stroke effect on a clipping path or its fill outlines the path's own stroke, 8 pt
    /// wide here, also when that stroke is taken out to bend.
    #[test]
    fn envelopes_outline_the_stroke_of_a_clipping_path_in_its_fill() {
        let doc = Document::new(100.0, 100.0);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let outline = vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };
        let plain = square(10, Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 8.0));
        let mut on_fill = plain.clone();
        on_fill.appearance.items[0].effects_mut().push(outline.clone());
        let mut on_path = plain;
        on_path.appearance.effects.push(outline);
        for (what, clip) in [("the fill", on_fill), ("the path", on_path)] {
            let art = bent(&doc, clipping(clip), options);
            let [inner, _stroke] = art.children().unwrap().as_slice() else { panic!("{what}: the clip group and the stroke: {art:?}") };
            let [region, fill, _shown] = inner.children().unwrap().as_slice() else { panic!("{what}: the region, the fill and the art: {inner:?}") };
            let (region, fill) = (region.geometric_bounds().unwrap(), fill.geometric_bounds().unwrap());
            assert!((region.width() - fill.width()).abs() < 1.0, "{what}: the fill reaches the edge of its region: {fill:?} {region:?}");
        }
    }

    /// An envelope around a clip group whose clipping path, `clip`, has an opacity mask that holds
    /// another such clip group, `depth` clip groups in all.
    fn nested_through_masks(clip: &Node, depth: usize) -> Node {
        let art = square(40, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        let mask = |art| Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        let nested = (0..depth).fold(art, |art, _| clipping(clip.clone().with_mask(mask(art))));
        enveloped(nested, EnvelopeOptions { distort_appearance: true, ..Default::default() })
    }

    /// The copies of a mask that taking apart `clip` makes count as generated objects, so masks
    /// nested in masks are refused before all of their copies are mapped.
    fn assert_nested_masks_are_charged(clip: &Node, expand: &dyn Fn(&Node) -> Node) {
        let within = |limit, envelope: &Node| {
            live::with_generation_budget(limit, || {
                let refusals = live::generation_refusals();
                (expand(envelope), live::generation_refusals() - refusals)
            })
        };
        let one = nested_through_masks(clip, 1);
        let (art, refusals) = within(200, &one);
        assert_eq!((art.children().unwrap().len(), refusals), (2, 0));
        assert_eq!(art, expand(&one), "a mask within the budget maps as without one");

        // Each level at least doubles the copies of the levels inside it.
        let deep = nested_through_masks(clip, 6);
        assert!(deep.count_with_masks() < 30);
        let (art, refusals) = within(200, &deep);
        assert!(refusals > 0 && art.children().unwrap().is_empty(), "the copies do not fit: {refusals}");
    }

    #[test]
    fn envelopes_charge_the_masks_of_separated_clipping_paths() {
        let doc = Document::new(100.0, 100.0);
        let clip = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0));
        assert_nested_masks_are_charged(&clip, &|n| expanded_live_group(Some(&doc), n));
        // The placement budget pays for each copy once, when it is mapped.
        let one = nested_through_masks(&clip, 1);
        let (art, _) = expanded_live_group_bounded(Some(&doc), &one, 200).unwrap();
        assert_eq!(art, expanded_live_group(Some(&doc), &one));
    }

    /// An enabled opacity mask draws its root also when that is hidden, so the root's stroke and
    /// pattern fill bend as those of a visible root, for a caller that evaluates only drawn appearance too.
    #[test]
    fn envelopes_bend_the_hidden_root_of_an_opacity_mask() {
        let doc = doc_with_tiles();
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::WHITE), 4.0);
        let bake = |n: &Node| bake_appearance(Some(&doc), n);
        let bent_mask = |visible: bool| {
            let mask = vectorcraft_doc::OpacityMask::new(Node { visible, ..square(40, look.clone()) }, true);
            let masked = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)).with_mask(Some(Box::new(mask)));
            let (art, _) = expanded_live_group_charged_with(Some(&doc), &enveloped(masked, options), &bake, &mut 10_000).unwrap();
            (*art.children().unwrap()[1].extras().mask.as_ref().unwrap().art).clone()
        };
        let (shown, hidden) = (bent_mask(true), bent_mask(false));
        assert_eq!(unbent_paint(&shown), (false, false));
        assert!(shown.visible && !hidden.visible, "the root stays hidden");
        assert_eq!(Node { visible: true, ..hidden }, shown);
    }

    /// Live art in an opacity mask that makes more objects than live evaluation takes stays as it is,
    /// and [`crate::draw_mask_art`] tells the caller.
    #[test]
    fn live_art_refused_in_an_opacity_mask_is_reported() {
        let mut doc = Document::new(100.0, 100.0);
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(square(50, black())), dynamic: false });
        let clip = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0));
        for (depth, fits) in [(1, true), (6, false)] {
            let mut envelope = nested_through_masks(&clip, depth);
            let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope: {envelope:?}") };
            content.push(Arc::new(Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY })));
            let mut masked = square(70, black()).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(envelope, false))));

            let drawn = live::with_generation_budget(200, || crate::draw_mask_art(&doc, &mut masked, &mut 10_000, false, &|_| true));

            assert_eq!(drawn, fits, "{depth} clip groups");
            assert_eq!(live::is_live(&masked.extras().mask.as_ref().unwrap().art), !fits, "{depth} clip groups");
        }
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

    #[test]
    fn envelopes_charge_the_masks_of_separated_clipping_type() {
        let doc = Document::new(100.0, 100.0);
        let clip = painted_type();
        assert_nested_masks_are_charged(&clip, &|n| expanded_live_group(Some(&doc), n));
        // The evaluation for effects on an envelope takes the paint apart too.
        assert_nested_masks_are_charged(&clip, &|n| crate::reshape::evaluated(Some(&doc), n));
        let one = nested_through_masks(&clip, 1);
        let (art, _) = expanded_live_group_bounded(Some(&doc), &one, 1000).unwrap();
        assert_eq!(art, expanded_live_group(Some(&doc), &one));
    }

    #[test]
    fn envelopes_keep_what_clipping_type_paints() {
        let doc = Document::new(100.0, 100.0);
        let mut moved = painted_type();
        moved.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 6.0}), visible: true });
        for text in [painted_type(), moved] {
            for distort_appearance in [false, true] {
                let options = EnvelopeOptions { distort_appearance, ..Default::default() };
                let paint = text.clip_paint();
                let [frame, fill, stroke] = [paint.background, paint.fill, paint.stroke].map(|part| bent(&doc, part.unwrap(), options));
                let region = crate::clip_outline(&bent(&doc, unpainted(text.clone()), options)).unwrap();

                let art = bent(&doc, clipping(text.clone()), options);
                assert!(!art.clips(), "the frame and the stroke paint outside the clip");
                let [behind, inner, over] = art.children().unwrap().as_slice() else { panic!("the frame, the clip group and the stroke: {art:?}") };
                let [clip, filled, _shown] = inner.children().unwrap().as_slice() else { panic!("the letters, their fill and the art: {inner:?}") };
                assert!(inner.clips() && !crate::clip_paints(clip));
                assert_eq!(crate::clip_outline(clip).unwrap(), region, "the letters clip without the frame");
                assert_eq!(paths(filled), paths(clip), "the fill covers what the letters clip to");
                assert_eq!(filled.appearance.effects, clip.appearance.effects);
                assert_eq!((paths(behind), paths(filled), paths(over)), (paths(&frame), paths(&fill), paths(&stroke)));
                assert!(unbent_paint(over).1, "the stroke paints along the bent letters");

                // The art that an effect on the envelope reshapes has the same paint.
                let evaluated = crate::reshape::evaluated(Some(&doc), &enveloped(clipping(text.clone()), options));
                let art = &evaluated.children().unwrap()[1];
                assert!(!art.clips() && art.children().unwrap().len() == 3, "{art:?}");
            }
        }
    }

    #[test]
    fn envelopes_give_type_in_a_nested_or_hidden_clipping_path_as_its_letters() {
        let doc = Document::new(100.0, 100.0);
        let options = EnvelopeOptions::default();
        // The strokes of type scaled unevenly are outlined to shapes of their own.
        let mut uneven = painted_type();
        if let NodeKind::Text(t) = &mut uneven.kind {
            t.xf = Affine::scale_non_uniform(1.0, 1.5);
        }
        for text in [painted_type(), uneven] {
            let region = crate::clip_outline(&bent(&doc, unpainted(text.clone()), options)).unwrap();
            let mut hidden = text.clone();
            hidden.visible = false;
            for clip in [clipping(text.clone()), Node::group(NodeId(30), vec![Arc::new(text)]), hidden] {
                let source = enveloped(clipping(clip), options);
                for art in [expanded_live_group(Some(&doc), &source), crate::reshape::evaluated(Some(&doc), &source)] {
                    let art = &art.children().unwrap()[1];
                    assert!(art.clips() && art.children().unwrap().len() == 2, "nothing is taken out: {art:?}");
                    let clipped = crate::clip_outline(&art.children().unwrap()[0]).unwrap();
                    assert_eq!(clipped, region, "the frame and the strokes are no part of the region");
                }
            }
        }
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
