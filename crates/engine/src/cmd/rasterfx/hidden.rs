//! Hidden artwork that the file being written keeps: an SVG with `hiddenLayers` holds hidden layers and
//! objects, and a PDF with layers holds hidden layers. Their raster effects become images as those of
//! shown art do, and the art stays hidden.

use std::cell::Cell;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, shapes};
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::node::ClipPaint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, SymbolBoxes};
use vectorcraft_render::effects;

use crate::cmd::fileio::HiddenArtwork;

thread_local! {
    static WRITTEN: Cell<HiddenArtwork> = const { Cell::new(HiddenArtwork::Omitted) };
}

/// Until it is dropped, the raster effects of the hidden art that the file holds are prepared too.
/// Without one, those of shown art alone are.
#[must_use]
pub(in crate::cmd) struct WrittenHidden(HiddenArtwork);

impl WrittenHidden {
    pub fn enter(hidden: HiddenArtwork) -> Self {
        Self(WRITTEN.replace(hidden))
    }

    /// For the art of symbols, patterns and placed files: a PDF makes layers of those of the document
    /// alone, and leaves out hidden layers elsewhere.
    pub(super) fn in_resources() -> Self {
        let hidden = WRITTEN.get();
        Self::enter(if hidden == HiddenArtwork::PdfLayers { HiddenArtwork::Omitted } else { hidden })
    }
}

impl Drop for WrittenHidden {
    fn drop(&mut self) {
        WRITTEN.set(self.0);
    }
}

/// What the file being written holds, as [`WrittenHidden`] sets it, for the work an export hands to
/// another thread.
pub(super) fn held_artwork() -> HiddenArtwork {
    WRITTEN.get()
}

/// Sets what the file being written holds ([`held_artwork`]).
pub(super) fn set_held_artwork(held: HiddenArtwork) {
    WRITTEN.set(held);
}

/// Does the file hold `n`, shown or hidden?
pub(super) fn written(n: &Node) -> bool {
    n.visible
        || match WRITTEN.get() {
            HiddenArtwork::Omitted => false,
            HiddenArtwork::PdfLayers | HiddenArtwork::Layers => matches!(n.kind, NodeKind::Layer { .. }),
            HiddenArtwork::Included => true,
        }
}

/// What `prepare` makes of `n`. Hidden art that the file holds ([`written`]) is prepared as shown art,
/// and what is made of it is hidden.
pub(super) fn prepared(out: &mut Document, n: &Node, prepare: impl FnOnce(&mut Document, &Node) -> Option<Node>) -> Option<Node> {
    if n.visible || !written(n) {
        return prepare(out, n);
    }
    let mut shown = n.clone();
    shown.visible = true;
    prepare(out, &shown).map(|art| hide(out, n, art))
}

/// The members of an object that an image of it doesn't show.
pub(super) struct ImageMembers {
    pub members: Vec<Arc<Node>>,
    /// How many of them, from the first, are under all that the image shows.
    pub below: usize,
    /// Whether the image shows nothing.
    empty: bool,
}

impl ImageMembers {
    fn add(&mut self, inner: Self) {
        if self.empty {
            self.below += inner.below;
        }
        self.empty &= inner.empty;
        self.members.extend(inner.members);
    }
}

/// The topmost hidden members of `n` that the file holds, which an image of `n` doesn't show. Those in a
/// shown group or layer that clips or has transparency are in a group or layer with its clip and
/// transparency. The hidden paint of their clipping paths stays with those groups. The caller puts the
/// hidden paint of `n`'s clipping path beside the image using [`clip_paint`].
pub(super) fn image_members(out: &mut Document, n: &Node) -> ImageMembers {
    let mut all = ImageMembers { members: vec![], below: 0, empty: false };
    if WRITTEN.get() == HiddenArtwork::Omitted || !super::is_container(n) {
        return all;
    }
    let filled = |clip: &Node| {
        let paint = clip.clip_paint();
        paint.background.is_some() || paint.fill.is_some()
    };
    all.empty = n.appearance.items.is_empty() && !n.clipping_path().is_some_and(|c| c.visible && filled(c));
    let clip = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        if Some(i) == clip || c.is_clipping_path() || c.is_template() {
            continue;
        }
        if !c.visible {
            let members: Vec<_> = written(c).then(|| c.clone()).into_iter().collect();
            all.add(ImageMembers { below: members.len(), members, empty: true });
            continue;
        }
        let inner = image_members(out, c);
        let painted = c.clipping_path().filter(|clip| paints_hidden(c, clip));
        let paint = hidden_piece_paint(out, c);
        let has_paint = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
        if !has_paint && painted.is_none() && (inner.members.is_empty() || !c.clips() && c.has_default_transparency()) {
            all.add(inner);
            continue;
        }
        let empty = inner.empty;
        // The strokes of the clipping path are over all that the group shows.
        let over = !empty && (paint.stroke.is_some() || painted.is_some_and(|clip| clip.clip_paint().stroke.is_some()));
        let below = usize::from(!over && inner.below == inner.members.len());
        let around = match c.clipping_path() {
            Some(clip) if has_paint => {
                let mut group = Node::group(c.id, vec![]);
                put_beside(out, &mut group, (inner.members, vec![]), Some(clip), paint);
                group
            }
            Some(clip) if painted.is_some() => {
                let mut clip = Node::clone(clip);
                clip.extras_mut().wrap = None;
                clipped(c.id, clip, inner.members)
            }
            Some(clip) => clipped(c.id, region(clip), inner.members),
            None => Node::group(c.id, inner.members),
        };
        let around = keep_container_properties(c, around);
        all.add(ImageMembers { members: vec![Arc::new(around)], below, empty });
    }
    all
}

/// The source vector art for an outline warning. Where an image replaces an object, keep its
/// retained members with the same clips as raster preparation, above an unpainted rectangle of the
/// object's bounds with its geometry effects, about which the effects of the objects around it work. The
/// pending geometry effects of those members can then be checked and measured independently of the image.
/// The members of a symbol instance are those of its symbol's art where the instance places it. An instance
/// has none there when it is in [`MAX_DEPTH`] others, or when the symbol art placed for the whole document would
/// pass [`effects::SYMBOL_ART_MAX_NODES`] objects, so the type in it does not count.
pub(in crate::cmd) fn retained_vector_art(doc: &Document, draws_image: &dyn Fn(&Node) -> bool) -> Document {
    retained_within(doc, draws_image, effects::SYMBOL_ART_MAX_NODES)
}

/// [`retained_vector_art`] that places at most `room` objects of symbol art.
fn retained_within(doc: &Document, draws_image: &dyn Fn(&Node) -> bool, mut room: u64) -> Document {
    /// The group that instance `n` of `symbol` places, when `room` has space for it. What is made counts
    /// also when it does not fit.
    fn place(d: &Document, n: &Node, symbol: &str, room: &mut u64) -> Option<Node> {
        if d.symbol(symbol)?.art.count() as u64 > *room {
            return None;
        }
        let placed = super::placed_symbol(d, n, true)?;
        let made = placed.count() as u64;
        let fits = made <= *room;
        *room = room.saturating_sub(made);
        fits.then_some(placed)
    }

    // `inside` names the symbols of the instances around `n`.
    fn retain(
        out: &mut Document,
        n: &Node,
        draws_image: &dyn Fn(&Node) -> bool,
        symbols: &SymbolBoxes,
        inside: &[&str],
        room: &mut u64,
    ) -> Option<Node> {
        if draws_image(n) {
            let symbol = match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } if held_artwork() != HiddenArtwork::Omitted => Some(symbol.as_str()),
                _ => None,
            };
            let placed =
                symbol.filter(|name| inside.len() < MAX_DEPTH && !inside.contains(name)).and_then(|name| place(symbols.document(), n, name, room));
            let inside: Vec<&str> = inside.iter().copied().chain(symbol).collect();
            let ImageMembers { mut members, below, .. } = image_members(out, placed.as_ref().unwrap_or(n));
            for member in &mut members {
                if let Some(art) = retain(out, member, draws_image, symbols, &inside, room) {
                    *member = Arc::new(art);
                }
            }
            let above = members.split_off(below.min(members.len()));
            let mut held = keep_container_properties(n, Node::group(n.id, vec![]));
            held.visible = n.visible;
            put_beside(out, &mut held, (members, above), n.clipping_path().map(|clip| &**clip), ClipPaint::default());
            if let Some(bounds) = n.geometric_bounds_with(symbols)
                && let Some(children) = held.children_mut()
            {
                // A Transform effect after the raster effects places the image, about the point that they
                // give it and by the random share of the object's id. The clip of the members is not on it.
                let look = Appearance { effects: n.appearance.effects.clone(), ..Default::default() };
                let mut placed = Node::path(n.id, shapes::rectangle(bounds), look);
                effects::pin_transforms(&mut placed);
                placed.appearance.effects.retain(|e| !effects::is_raster(&e.id));
                children.insert(0, Arc::new(placed));
            }
            return Some(held);
        }
        let mut held = None;
        let clip = n.clipping_path_index();
        for (i, child) in n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            if let Some(art) = retain(out, child, draws_image, symbols, inside, room)
                && let Some(children) = held.get_or_insert_with(|| n.clone()).children_mut()
            {
                children[i] = Arc::new(art);
            }
        }
        held
    }

    let symbols = doc.symbol_boxes();
    let mut out = doc.clone();
    for (i, layer) in doc.layers.iter().enumerate() {
        if let Some(art) = retain(&mut out, layer, draws_image, &symbols, &[], &mut room) {
            out.layers[i] = Arc::new(art);
        }
    }
    let _resources = WrittenHidden::in_resources();
    for (i, symbol) in doc.symbols.iter().enumerate() {
        if let Some(art) = retain(&mut out, &symbol.art, draws_image, &symbols, &[], &mut room) {
            out.symbols[i].art = Arc::new(art);
        }
    }
    out.keep_inline_sizes_of(doc);
    out
}

/// Keep the source container's transparency and, for a layer, its layer properties.
fn keep_container_properties(source: &Node, mut around: Node) -> Node {
    if source.is_layer() {
        let mut layer = source.clone();
        layer.appearance = Default::default();
        layer.set_clips(around.clips());
        if let (Some(members), Some(inner)) = (layer.children_mut(), around.children_mut()) {
            *members = std::mem::take(inner);
        }
        return layer;
    }
    (around.opacity, around.blend, around.isolate) = (source.opacity, source.blend, source.isolate);
    (around.knockout, around.knockout_shape) = (source.knockout, source.knockout_shape);
    if source.extras().mask.is_some() {
        around.extras_mut().mask.clone_from(&source.extras().mask);
    }
    around
}

/// The hidden pieces of the shown clipping path `clip` ([`vectorcraft_doc::NodeExtras::clip_pieces`]) that
/// the file holds, those in a shown group in a copy of the group.
fn hidden_pieces(clip: &Node) -> Option<Node> {
    fn only_hidden(group: &Node) -> Option<Node> {
        let NodeKind::Group { children, clip: false } = &group.kind else { return None };
        let kept = |c: &Arc<Node>| if c.visible { only_hidden(c).map(Arc::new) } else { Some(c.clone()) };
        let children: Vec<_> = children.iter().filter_map(kept).collect();
        if children.is_empty() {
            return None;
        }
        Some(Node { kind: NodeKind::Group { children, clip: false }, ..group.clone() })
    }

    if !clip.visible || !clip.extras().clip_pieces || WRITTEN.get() != HiddenArtwork::Included {
        return None;
    }
    only_hidden(clip)
}

/// Whether `clip`, the clipping path of `n`, is hidden, paints and is in the file. A Pathfinder effect of
/// `n` replaces its members, so the path paints nothing of its own then.
fn paints_hidden(n: &Node, clip: &Node) -> bool {
    !clip.visible && written(clip) && !effects::has_pathfinder(n) && effects::clip_paints_kept(clip)
}

/// What the clipping path of `n` paints as hidden art of its own, when the file holds it.
pub(super) fn clip_paint(out: &mut Document, n: &Node) -> ClipPaint {
    if let Some(clip) = n.clipping_path().filter(|clip| paints_hidden(n, clip)) {
        return hidden_paint(out, clip);
    }
    hidden_piece_paint(out, n)
}

fn hidden_piece_paint(out: &mut Document, n: &Node) -> ClipPaint {
    n.clipping_path()
        .filter(|_| !effects::has_pathfinder(n))
        .and_then(|clip| hidden_pieces(clip))
        .map_or_else(ClipPaint::default, |pieces| hidden_paint(out, &pieces))
}

fn hidden_paint(out: &mut Document, clip: &Node) -> ClipPaint {
    let mut paint = clip.clip_paint_kept(true);
    paint.keep_shared_stroke_links();
    let mut seen = std::collections::HashSet::new();
    effects::preserving_shared_mask_ids(|| {
        for part in [&mut paint.background, &mut paint.fill, &mut paint.stroke].into_iter().flatten() {
            part.set_clipping_path(false);
            part.visible = false;
            // The id seeds geometry effects that are still to be applied.
            if !effects::needs_bake(part) {
                effects::fresh_ids(out, part, &mut seen);
            }
        }
    });
    paint
}

/// Put `below` and `above`, hidden members of the object that the image or images in `n` replace, under
/// and over the images. `clip`, the clipping path of that object, clips them. `paint` is what that path
/// paints as hidden art ([`clip_paint`]): its fills go under the members and its strokes over them.
pub(super) fn put_beside(
    out: &mut Document,
    n: &mut Node,
    (mut below, above): (Vec<Arc<Node>>, Vec<Arc<Node>>),
    clip: Option<&Node>,
    paint: ClipPaint,
) {
    let layers = WRITTEN.get() == HiddenArtwork::PdfLayers;
    if let Some(clip) = clip
        && !n.is_layer()
        && layers
    {
        put_layers_beside(out, n, below, above, clip);
        return;
    }
    let mut around = |members: Vec<Arc<Node>>| match clip {
        // A PDF makes layers of the sublayers directly in a layer or in a clip group in it.
        Some(clip) if layers => members.into_iter().map(|c| Arc::new(clip_member(out, c, clip))).collect(),
        Some(clip) if !members.is_empty() => {
            let region = fresh_region(out, clip);
            vec![Arc::new(clipped(out.alloc_id(), region, members))]
        }
        _ => members,
    };
    // The clip cuts off the fills only.
    if let Some(fill) = paint.fill {
        below.insert(0, Arc::new(fill));
    }
    let (below, above) = (around(below), around(above));
    if let Some(children) = n.children_mut() {
        let guides = Node::guide_run_start(children);
        drop(children.splice(guides..guides, above.into_iter().chain(paint.stroke.map(Arc::new))));
        drop(children.splice(0..0, paint.background.map(Arc::new).into_iter().chain(below)));
    }
}

/// [`put_beside`] in a clip group. A PDF makes layers of the sublayers directly in one, so the result is a
/// clip group too: it clips to a rectangle around all that is in it, and each sublayer clips itself.
fn put_layers_beside(out: &mut Document, n: &mut Node, below: Vec<Arc<Node>>, above: Vec<Arc<Node>>, clip: &Node) {
    let images = n.children().cloned().unwrap_or_default();
    let bounds = images.iter().filter_map(|c| c.geometric_bounds()).chain(region(clip).geometric_bounds()).reduce(|a, b| a.union(b));
    let cover = shapes::rectangle(bounds.unwrap_or_default().inflate(1.0, 1.0));
    let mut cover = Node::path(out.alloc_id(), cover, Default::default());
    cover.set_clipping_path(true);
    let mut children = vec![Arc::new(cover)];
    children.extend(below.into_iter().map(|c| Arc::new(clip_member(out, c, clip))));
    children.extend(images);
    children.extend(above.into_iter().map(|c| Arc::new(clip_member(out, c, clip))));
    n.kind = NodeKind::Group { children, clip: true };
}

/// `member` clipped to the region of `clip`: a layer as a clipping layer, a clip group by both regions, and
/// anything else in a clip group.
fn clip_member(out: &mut Document, member: Arc<Node>, clip: &Node) -> Node {
    let region = fresh_region(out, clip);
    let mut layer = Arc::unwrap_or_clone(member);
    let clips = layer.clips();
    let own = layer.clipping_path_index().zip(layer.clipping_path().filter(|c| !effects::clip_paints(c)).and_then(|c| overlap(c, &region)));
    if own.is_none() && !layer.is_layer() {
        return clipped(out.alloc_id(), region, vec![Arc::new(layer)]);
    }
    if let Some(children) = layer.children_mut() {
        if let Some((at, both)) = own {
            children[at] = Arc::new(both);
            return layer;
        }
        if clips {
            // The sublayers directly in a clip group in a layer are layers of the PDF.
            let inner = NodeKind::Group { children: std::mem::take(children), clip: true };
            children.push(Arc::new(Node::new(out.alloc_id(), inner)));
        }
        children.insert(0, Arc::new(region));
    }
    layer.set_clips(true);
    layer
}

/// The region of `clip` that lies in the path `other` too, as a clipping path. `None` when it can't be made.
fn overlap(clip: &Node, other: &Node) -> Option<Node> {
    use craft_pathops as po;

    let mut both = region(clip);
    if let (NodeKind::Path { path, rule, .. }, NodeKind::Path { path: with, rule: with_rule, .. }) = (&mut both.kind, &other.kind) {
        *path = po::try_boolean(path, *rule, with, *with_rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION).ok()?;
        *rule = FillRule::NonZero;
    }
    Some(both)
}

fn fresh_region(out: &mut Document, clip: &Node) -> Node {
    let mut region = region(clip);
    out.set_fresh_id(&mut region);
    region
}

/// A clip group with the id `id` that clips `members` to `region`.
fn clipped(id: NodeId, region: Node, mut members: Vec<Arc<Node>>) -> Node {
    members.insert(0, Arc::new(region));
    Node::new(id, NodeKind::Group { children: members, clip: true })
}

/// The region of `clip` as a clipping path. A clipping path without an outline gives an empty region.
fn region(clip: &Node) -> Node {
    let mut region = effects::clip_region_path(clip).unwrap_or_else(|| {
        let mut empty = Node::path(clip.id, PathData::default(), Default::default());
        empty.set_clipping_path(true);
        empty
    });
    region.extras_mut().wrap = None;
    region
}

/// What `separate` makes of `n`, a clip group or clipping layer whose clipping path it takes apart into
/// the region and what the path paints. A hidden clipping path that the file holds is taken apart as a
/// shown one, and the region and the painted parts, which have its id, are hidden.
pub(super) fn separated(n: &Node, separate: impl FnOnce(&Node) -> Option<Node>) -> Option<Node> {
    fn hide_all(n: &mut Node, id: NodeId) {
        if n.id == id {
            n.visible = false;
            return;
        }
        for c in n.children_mut().into_iter().flatten().filter(|c| c.id == id || c.children().is_some()) {
            hide_all(Arc::make_mut(c), id);
        }
    }

    let hidden = n.clipping_path_index().and_then(|at| Some((at, n.children()?.get(at)?.id)));
    let Some((at, id)) = hidden.filter(|_| n.clipping_path().is_some_and(|c| !c.visible && written(c))) else {
        return separate(n);
    };
    let mut shown = n.clone();
    Arc::make_mut(shown.children_mut()?.get_mut(at)?).visible = true;
    let mut art = separate(&shown)?;
    hide_all(&mut art, id);
    Some(art)
}

/// `art`, made of hidden `n`, hidden. A layer that became other art holds that art, because a PDF leaves
/// out hidden art that is not a layer.
fn hide(out: &mut Document, n: &Node, mut art: Node) -> Node {
    if n.is_layer() && !art.is_layer() {
        if art.id == n.id {
            out.set_fresh_id(&mut art);
        }
        let mut layer = n.clone();
        layer.appearance = Default::default();
        (layer.opacity, layer.blend, layer.isolate) = (1.0, Default::default(), false);
        (layer.knockout, layer.knockout_shape) = (Default::default(), false);
        layer.extras_mut().mask = None;
        layer.set_clips(false);
        if let Some(members) = layer.children_mut() {
            *members = vec![Arc::new(art)];
        }
        art = layer;
    }
    art.visible = false;
    art
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect};
    use serde_json::{Value, json};
    use vectorcraft_doc::{Appearance, Effect, LayerColor};

    use super::super::tests::placing;
    use super::super::{export_pdf_with_report, flatten_pixel_effects, flatten_raster_effects, raster_fx};
    use super::*;

    fn square(id: NodeId, effects: &[(&str, Value)]) -> Node {
        let mut n = Node::path(id, shapes::rectangle(Rect::new(20.0, 30.0, 60.0, 50.0)), Appearance::default_art());
        for (id, params) in effects {
            n.appearance.effects.push(Effect { id: (*id).into(), params: params.clone(), visible: true });
        }
        n
    }

    fn radial() -> (&'static str, Value) {
        ("blur.radial", json!({"amount": 4, "quality": "draft"}))
    }

    /// How many images `n` holds, and how many objects in it still have raster effects.
    fn made(n: &Node) -> (usize, usize) {
        let (mut images, mut live) = (0, 0);
        n.walk(&mut |n| {
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            live += usize::from(!raster_fx(n).is_empty());
        });
        (images, live)
    }

    /// The pixel effect of a hidden object, and the Rasterize image that a Transform effect turns in a
    /// hidden group, become images only for a file that keeps hidden objects. They stay hidden.
    #[test]
    fn hidden_objects_that_an_svg_keeps_get_images() {
        let mut d = Document::new(100.0, 100.0);
        let turned = [("rasterize", json!({})), ("distort.transform", json!({"rotate": 90}))];
        let mut object = square(d.alloc_id(), &[radial()]);
        let member = square(d.alloc_id(), &turned);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        (object.visible, group.visible) = (false, false);
        let ids = [object.id, group.id];
        for n in [object, group] {
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
        }
        for hidden in [HiddenArtwork::Omitted, HiddenArtwork::PdfLayers] {
            let _written = WrittenHidden::enter(hidden);
            assert!(flatten_pixel_effects(&d).is_none());
        }
        let _written = WrittenHidden::enter(HiddenArtwork::Included);
        let flat = flatten_pixel_effects(&d).unwrap();
        for id in ids {
            let n = flat.node(id).unwrap();
            assert_eq!((n.visible, made(n)), (false, (1, 0)), "{id:?}");
        }
    }

    /// The art beside the image of a symbol instance is what the symbol hides, where the instance places it
    /// and once, also when the symbol hides an instance of itself.
    #[test]
    fn the_hidden_art_of_a_rasterized_instance_is_kept_where_it_is_placed() {
        let rasterized = |id: NodeId| {
            let kind = NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((100.0, 0.0)) };
            let mut n = Node::new(id, kind);
            n.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
            n
        };
        let mut d = Document::new(200.0, 100.0);
        let shown = square(d.alloc_id(), &[]);
        let mut hidden = square(d.alloc_id(), &[]);
        let mut itself = rasterized(d.alloc_id());
        (hidden.visible, itself.visible) = (false, false);
        let id = hidden.id;
        let art = Node::group(d.alloc_id(), [shown, hidden, itself].map(Arc::new).into());
        d.symbols.push(vectorcraft_doc::Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
        let instance = rasterized(d.alloc_id());
        d.insert(Some(d.layers[0].id), 0, instance).unwrap();

        for (written, want) in [(HiddenArtwork::Included, vec![Rect::new(120.0, 30.0, 160.0, 50.0)]), (HiddenArtwork::Omitted, vec![])] {
            let _written = WrittenHidden::enter(written);
            let kept = retained_vector_art(&d, &|n| super::super::pdf_draws_image(&d, n));
            let mut places = vec![];
            for layer in &kept.layers {
                layer.walk(&mut |n| places.extend(n.geometric_bounds().filter(|_| n.id == id)));
            }
            assert_eq!(places, want);
        }
    }

    /// Symbols that each hide a square and instances of the next one: the art placed for all of them stays
    /// within the room, which the instances share, and goes [`MAX_DEPTH`] symbols deep.
    #[test]
    fn the_hidden_art_of_nested_rasterized_instances_is_kept_within_a_limit() {
        for (symbols, instances, room, want) in [(6, 2, 1000, 63..=63), (6, 2, 30, 1..=7), (MAX_DEPTH + 8, 1, 1000, MAX_DEPTH..=MAX_DEPTH)] {
            let mut d = Document::new(200.0, 100.0);
            let mut hidden_squares = std::collections::HashSet::new();
            let instance = |d: &mut Document, at: usize| {
                let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("Art {at}"), xf: Affine::IDENTITY });
                n.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
                n
            };
            for at in 0..symbols {
                let mut hidden = vec![square(d.alloc_id(), &[])];
                hidden_squares.insert(hidden[0].id);
                if at + 1 < symbols {
                    hidden.extend((0..instances).map(|_| instance(&mut d, at + 1)));
                }
                hidden.iter_mut().for_each(|n| n.visible = false);
                let shown = square(d.alloc_id(), &[]);
                let art = Node::group(d.alloc_id(), std::iter::once(shown).chain(hidden).map(Arc::new).collect());
                d.symbols.push(vectorcraft_doc::Symbol { name: format!("Art {at}"), art: Arc::new(art), dynamic: false });
            }
            let first = instance(&mut d, 0);
            d.insert(Some(d.layers[0].id), 0, first).unwrap();

            let _written = WrittenHidden::enter(HiddenArtwork::Included);
            let kept = retained_within(&d, &|n| super::super::pdf_draws_image(&d, n), room);
            let mut found = 0;
            for layer in &kept.layers {
                layer.walk(&mut |n| found += usize::from(hidden_squares.contains(&n.id)));
            }
            assert!(want.contains(&found), "{symbols} symbols with {instances} instances in a room of {room}: {found}");
        }
    }

    /// A PDF with layers holds the shadow of an object on a hidden layer as an image and gives no warning
    /// of it. The layer stays a hidden layer. The PDF leaves out a hidden object on it, whose effect stays
    /// live, and without layers the PDF has no image.
    #[test]
    fn a_hidden_layer_that_a_pdf_keeps_gets_images() {
        let mut d = Document::new(100.0, 100.0);
        let shadow = [("stylize.dropShadow", json!({}))];
        let shown = square(d.alloc_id(), &shadow);
        let mut left_out = square(d.alloc_id(), &shadow);
        left_out.visible = false;
        let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(0));
        layer.visible = false;
        *layer.children_mut().unwrap() = vec![Arc::new(shown), Arc::new(left_out)];
        let id = layer.id;
        d.layers.push(Arc::new(layer));

        let mut opts = vectorcraft_pdf::PdfOptions::default();
        let mut images = |layers| {
            opts.settings.create_layers = layers;
            let pdf = export_pdf_with_report(&d, &opts).unwrap();
            assert_eq!(pdf.warnings, Vec::<String>::new(), "{layers}");
            String::from_utf8_lossy(&pdf.bytes).contains("/Subtype/Image")
        };
        assert_eq!([images(false), images(true)], [false, true]);

        let _written = WrittenHidden::enter(HiddenArtwork::PdfLayers);
        let flat = flatten_raster_effects(&d).unwrap();
        let layer = flat.node(id).unwrap();
        assert!(layer.is_layer() && !layer.visible);
        assert_eq!(made(layer), (1, 1));
    }

    /// The image of a blurred layer, hidden or shown, leaves out the hidden sublayer in it. The sublayer
    /// stays beside the image with an image of its own, in a clip group when the layer clips.
    #[test]
    fn a_layer_that_became_an_image_keeps_its_hidden_sublayer() {
        for (visible, clips) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut d = Document::new(100.0, 100.0);
            let mut sublayer = Node::layer(d.alloc_id(), "Details", LayerColor::Preset(0));
            sublayer.visible = false;
            *sublayer.children_mut().unwrap() = vec![Arc::new(square(d.alloc_id(), &[radial()]))];
            let sublayer_id = sublayer.id;
            let group = Node::group(d.alloc_id(), vec![Arc::new(sublayer)]);
            let mut first = square(d.alloc_id(), &[]);
            first.set_clipping_path(clips);
            let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(0));
            layer.visible = visible;
            let (id, params) = radial();
            layer.appearance.effects.push(Effect { id: id.into(), params, visible: true });
            *layer.children_mut().unwrap() = vec![Arc::new(first), Arc::new(square(d.alloc_id(), &[])), Arc::new(group)];
            layer.set_clips(clips);
            let layer_id = layer.id;
            d.layers.push(Arc::new(layer));

            let _written = WrittenHidden::enter(HiddenArtwork::PdfLayers);
            let flat = flatten_raster_effects(&d).unwrap();
            let layer = flat.node(layer_id).unwrap();
            let case = format!("visible {visible}, clips {clips}");
            assert_eq!((layer.is_layer(), layer.visible, layer.clips(), made(layer)), (true, visible, false, (2, 0)), "{case}");
            let sublayer = flat.node(sublayer_id).unwrap();
            assert_eq!((sublayer.is_layer(), sublayer.visible, made(sublayer)), (true, false, (1, 0)), "{case}");
            let clipped = layer.children().unwrap().iter().any(|n| n.clipping_path().is_some());
            assert_eq!(clipped, clips, "{case}");

            let mut ids = std::collections::HashSet::new();
            for root in &flat.layers {
                root.walk(&mut |n| assert!(ids.insert(n.id), "{case}: {:?}", n.id));
            }
        }
    }

    /// A blurred clip group in a layer becomes an image. A PDF with layers still has the hidden sublayer of
    /// the group, which clips to the region of the group, as a layer under the image.
    #[test]
    fn a_hidden_sublayer_of_a_clip_group_that_became_an_image_stays_a_pdf_layer() {
        for clips in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut sublayer = Node::layer(d.alloc_id(), "Details", LayerColor::Preset(0));
            sublayer.visible = false;
            let mut first = square(d.alloc_id(), &[]);
            first.appearance = Default::default();
            first.set_clipping_path(clips);
            *sublayer.children_mut().unwrap() = vec![Arc::new(first), Arc::new(square(d.alloc_id(), &[]))];
            sublayer.set_clips(clips);
            let id = sublayer.id;
            let mut clip = square(d.alloc_id(), &[]);
            clip.appearance = Default::default();
            clip.set_clipping_path(true);
            let members = vec![Arc::new(clip), Arc::new(sublayer), Arc::new(square(d.alloc_id(), &[]))];
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
            let (effect, params) = radial();
            group.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
            let group_id = d.insert(Some(d.layers[0].id), 0, group).unwrap();

            {
                let _written = WrittenHidden::enter(HiddenArtwork::PdfLayers);
                let flat = flatten_raster_effects(&d).unwrap();
                let group = flat.node(group_id).unwrap();
                let members: Vec<_> = group.children().unwrap().iter().map(|n| (n.id == id, n.clips(), made(n).0)).collect();
                assert_eq!((group.clips(), members), (true, vec![(false, false, 0), (true, true, 0), (false, false, 1)]), "{clips}");
            }

            let mut opts = vectorcraft_pdf::PdfOptions::default();
            opts.settings.create_layers = true;
            let pdf = export_pdf_with_report(&d, &opts).unwrap();
            let back = vectorcraft_pdf::import(&pdf.bytes).unwrap();
            let mut layers = vec![];
            back.walk(|n| layers.extend(n.is_layer().then(|| (n.name.clone().unwrap_or_default(), n.visible))));
            assert!(layers.contains(&("Details".into(), false)), "{clips}: {layers:?}");
        }
    }

    /// A hidden sublayer in a clip group stays directly in that group, clipped to both regions, when an
    /// image replaces the clipping layer around them in a PDF.
    #[test]
    fn a_hidden_sublayer_stays_in_one_clip_group_in_a_pdf() {
        let mut d = Document::new(100.0, 100.0);
        let clip = |id, area| {
            let mut clip = Node::path(id, shapes::rectangle(area), Default::default());
            clip.set_clipping_path(true);
            clip
        };
        let mut sublayer = Node::layer(d.alloc_id(), "Details", LayerColor::Preset(0));
        sublayer.visible = false;
        *sublayer.children_mut().unwrap() = vec![Arc::new(square(d.alloc_id(), &[]))];
        let sublayer_id = sublayer.id;
        let inner = clip(d.alloc_id(), Rect::new(0.0, 0.0, 50.0, 100.0));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(inner), Arc::new(sublayer)], clip: true });
        let outer = clip(d.alloc_id(), Rect::new(30.0, 0.0, 100.0, 100.0));
        let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(outer), Arc::new(square(d.alloc_id(), &[])), Arc::new(group)];
        layer.set_clips(true);
        let (effect, params) = radial();
        layer.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        let id = layer.id;
        d.layers.push(Arc::new(layer));

        let _written = WrittenHidden::enter(HiddenArtwork::PdfLayers);
        let flat = flatten_raster_effects(&d).unwrap();
        let members = flat.node(id).unwrap().children().unwrap();
        let group = members.iter().find(|n| n.clips()).unwrap();
        let both = group.clipping_path().unwrap().geometric_bounds().unwrap();
        assert_eq!([both.x0, both.x1].map(f64::round), [30.0, 50.0]);
        let inside: Vec<_> = group.children().unwrap().iter().skip(1).map(|n| (n.id, n.is_layer(), n.visible)).collect();
        assert_eq!(inside, [(sublayer_id, true, false)]);
    }

    /// Hidden members under everything that an image shows go under it, also those in a plain group, and
    /// the others go over it.
    #[test]
    fn hidden_members_keep_their_side_of_the_image() {
        let mut d = Document::new(100.0, 100.0);
        let mut members: Vec<Node> = (0..4).map(|_| square(d.alloc_id(), &[])).collect();
        for hidden in [0, 2] {
            members[hidden].visible = false;
        }
        let ids: Vec<_> = members.iter().map(|n| n.id).collect();
        let mut members: Vec<_> = members.into_iter().map(Arc::new).collect();
        let last = members.split_off(2);
        members = [vec![Arc::new(Node::group(d.alloc_id(), members))], last].concat();
        let mut group = Node::group(d.alloc_id(), members);
        let (effect, params) = radial();
        group.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        let id = d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let _written = WrittenHidden::enter(HiddenArtwork::Included);
        let flat = flatten_pixel_effects(&d).unwrap();
        let order: Vec<_> = flat.node(id).unwrap().children().unwrap().iter().map(|n| ids.iter().position(|id| *id == n.id)).collect();
        assert_eq!(order, [Some(0), None, Some(2)]);
    }

    /// A hidden object in a shown clip group stays clipped and as transparent as the group makes it when
    /// an image replaces the object around them. Plain groups are left out.
    #[test]
    fn hidden_members_beside_an_image_keep_the_clips_and_transparency_around_them() {
        let mut object = square(NodeId(1), &[]);
        object.visible = false;
        let plain = Node::group(NodeId(2), vec![Arc::new(object), Arc::new(square(NodeId(3), &[]))]);
        let mut clip = square(NodeId(4), &[]);
        clip.set_clipping_path(true);
        let mut group = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(plain)], clip: true });
        group.opacity = 0.5;
        let layer = Node::group(NodeId(6), vec![Arc::new(group)]);
        let mut d = Document::new(100.0, 100.0);
        assert!(image_members(&mut d, &layer).members.is_empty());

        let _written = WrittenHidden::enter(HiddenArtwork::Included);
        let ImageMembers { members, below, .. } = image_members(&mut d, &layer);
        assert_eq!(below, 0, "the clipping path has a fill");
        let around: Vec<_> = members.iter().map(|n| (n.id.0, n.opacity, n.clipping_path().map(|c| c.id.0))).collect();
        assert_eq!(around, [(5, 0.5, Some(4))]);
        let inside: Vec<_> = members[0].children().unwrap().iter().map(|n| (n.id.0, n.visible)).collect();
        assert_eq!(inside, [(4, true), (1, false)]);
    }

    /// An image of a clip group shows nothing of a hidden clipping path, so a file that keeps hidden art
    /// holds the path's fill under the image, clipped, and its stroke over it. For a clip group in the
    /// object that becomes an image, a group over the image keeps the hidden path.
    #[test]
    fn a_hidden_clipping_path_keeps_its_paint_beside_the_image() {
        for nested in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut clip = square(d.alloc_id(), &[]);
            clip.set_clipping_path(true);
            clip.visible = false;
            let path = clip.id;
            let members = vec![Arc::new(clip), Arc::new(square(d.alloc_id(), &[]))];
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
            let inner = group.id;
            if nested {
                group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
            }
            let (effect, params) = radial();
            group.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
            let id = d.insert(Some(d.layers[0].id), 0, group).unwrap();
            let left_out = flatten_pixel_effects(&d).unwrap();
            assert!(matches!(left_out.node(id).unwrap().kind, NodeKind::Image(_)), "nested: {nested}");

            let _written = WrittenHidden::enter(HiddenArtwork::Included);
            let flat = flatten_pixel_effects(&d).unwrap();
            let beside = flat.node(id).unwrap().children().unwrap();
            let kinds: Vec<_> = beside.iter().map(|n| (matches!(n.kind, NodeKind::Image(_)), n.clips(), n.visible)).collect();
            let fills = |n: &Node| n.appearance.items.iter().map(|i| i.is_fill()).collect::<Vec<_>>();
            if nested {
                assert_eq!(kinds, [(true, false, true), (false, true, true)]);
                let held: Vec<_> = beside[1].children().unwrap().iter().map(|n| (n.id, n.visible, n.is_clipping_path())).collect();
                assert_eq!((beside[1].id, held), (inner, vec![(path, false, true)]));
                continue;
            }
            assert_eq!(kinds, [(false, true, true), (true, false, true), (false, false, false)]);
            let fill = &beside[0].children().unwrap()[1];
            assert_eq!((fill.visible, fill.is_clipping_path(), fills(fill)), (false, false, vec![true]));
            assert_eq!(fills(&beside[2]), [false]);
            assert_ne!(fill.id, beside[2].id);
        }
    }

    /// The painted frame of hidden type stays under the image that a clip group becomes, when the file holds
    /// hidden objects, also when the type is a hidden piece of a hidden or shown clipping path.
    #[test]
    fn the_frame_of_hidden_clipping_type_stays_beside_the_image() {
        let cases = [(false, false, false), (false, false, true), (true, false, false), (true, true, false), (true, true, true)];
        for (piece, shown, nested) in cases {
            let mut d = Document::new(200.0, 200.0);
            let style = vectorcraft_doc::CharStyle { fill: vectorcraft_color::Paint::None, ..Default::default() };
            let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "H", style);
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 28.0, 180.0, 140.0)) };
            let look = Appearance::default_art();
            text.type_path_paint = Some(Box::new(look.clone()));
            let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            clip.visible = false;
            if piece {
                clip = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(square(d.alloc_id(), &[]))]);
                clip.extras_mut().clip_pieces = true;
                clip.visible = shown;
            }
            let mut members = vec![Arc::new(clip), Arc::new(square(d.alloc_id(), &[]))];
            if shown {
                let mut hidden = square(d.alloc_id(), &[]);
                hidden.visible = false;
                members.push(Arc::new(hidden));
            }
            let mut group = Node::group(d.alloc_id(), members);
            group.set_clips(true);
            if nested {
                group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
            }
            let (effect, params) = radial();
            group.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
            let id = d.insert(Some(d.layers[0].id), 0, group).unwrap();

            let _written = WrittenHidden::enter(HiddenArtwork::Included);
            let flat = flatten_pixel_effects(&d).unwrap();

            if nested && !piece {
                // A clip group beside the image keeps the hidden type, which has the frame.
                let beside = flat.node(id).unwrap().children().unwrap();
                let images = beside.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count();
                let kept = beside.iter().find_map(|n| n.clipping_path()).unwrap();
                let frame = kept.clip_paint_kept(true).background.unwrap();
                assert_eq!((images, kept.visible, frame.visible), (1, false, false));
                assert_eq!(frame.appearance.items, look.items);
                continue;
            }
            let mut images = 0;
            let mut frames = vec![];
            let is_frame = |n: &Node| {
                let bounds = n.path_data().and_then(|path| path.bounds());
                bounds.is_some_and(|b| b.width() > 100.0) && n.appearance.items == look.items
            };
            let mut ids = std::collections::HashSet::new();
            flat.node(id).unwrap().walk(&mut |n| {
                assert!(ids.insert(n.id), "duplicate id {:?}", n.id);
                images += usize::from(matches!(n.kind, NodeKind::Image(_)));
                if is_frame(n) {
                    frames.push(n.visible);
                }
                if n.clips() {
                    n.walk(&mut |member| assert!(!is_frame(member), "the frame is inside a clip group"));
                }
            });
            assert_eq!((images, frames), (1, vec![false]), "a piece: {piece}, of a shown path: {shown}, nested: {nested}");
        }
    }

    /// The blurred frame of hidden clipping type counts when the file holds hidden objects.
    #[test]
    fn the_frame_of_a_written_hidden_text_clip_needs_an_image() {
        use vectorcraft_doc::{TextKind, TextObject};

        use super::super::{Which, clip_paint_needs};

        let mut text = TextObject::point(craft_geom::Point::ZERO, "H", Default::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0)) };
        let mut frame = Appearance::default_art();
        let (id, params) = radial();
        frame.effects.push(Effect { id: id.into(), params, visible: true });
        text.type_path_paint = Some(Box::new(frame));
        let mut clip = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        clip.set_clipping_path(true);
        assert!(clip_paint_needs(&clip, Which::All));

        clip.visible = false;
        for hidden in [HiddenArtwork::Omitted, HiddenArtwork::PdfLayers, HiddenArtwork::Included] {
            let _written = WrittenHidden::enter(hidden);
            assert_eq!(clip_paint_needs(&clip, Which::All), hidden == HiddenArtwork::Included);
        }
    }

    /// An SVG that keeps hidden art holds a hidden layer of a placed file, also when the placement is
    /// hidden. A PDF makes no layer of it and leaves it out.
    #[test]
    fn a_hidden_layer_of_a_placed_file_gets_images_for_an_svg_that_keeps_it() {
        let mut layer = Node::layer(NodeId(3), "Notes", LayerColor::Preset(0));
        layer.visible = false;
        *layer.children_mut().unwrap() = vec![Arc::new(square(NodeId(2), &[radial()]))];
        let key = "engine-file-hidden-layer";
        let (mut d, placed) = placing(key, 91, Document::new(100.0, 100.0), vec![layer]);
        {
            let _written = WrittenHidden::enter(HiddenArtwork::PdfLayers);
            assert!(flatten_raster_effects(&d).is_none());
        }
        let _written = WrittenHidden::enter(HiddenArtwork::Included);
        for visible in [true, false] {
            d.node_mut(placed.id).unwrap().visible = visible;
            let flat = flatten_pixel_effects(&d).unwrap();
            assert_eq!(made(&flat.placed_art_of(key).unwrap()), (1, 0), "visible placement: {visible}");
        }
    }

    /// The blurred stroke of a hidden clipping path becomes a hidden image for an SVG that keeps it, and so
    /// does a rasterized stroke that a Transform effect turns. The images are placed as those of a shown
    /// path are, and the art that the path clips still shows.
    #[test]
    fn the_stroke_of_a_hidden_clipping_path_gets_a_hidden_image() {
        fn shown(n: &Node, counted: &dyn Fn(&Node) -> bool) -> usize {
            if !n.visible {
                return 0;
            }
            usize::from(counted(n)) + n.children().into_iter().flatten().map(|c| shown(c, counted)).sum::<usize>()
        }

        fn placed(n: &Node) -> Vec<craft_geom::Affine> {
            let mut places = vec![];
            n.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    places.push(im.xf);
                }
            });
            places
        }

        for effects in [vec![radial()], vec![("rasterize", json!({})), ("distort.transform", json!({"rotate": 90}))]] {
            let mut d = Document::new(100.0, 100.0);
            let mut clip = square(d.alloc_id(), &[]);
            let stroke = clip.appearance.stroke_mut().unwrap();
            stroke.effects.extend(effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }));
            clip.set_clipping_path(true);
            let clipped = square(d.alloc_id(), &[]);
            let (path, member) = (clip.id, clipped.id);
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            let of_shown = placed(&flatten_pixel_effects(&d).unwrap().layers[0]);
            assert_eq!(of_shown.len(), 1, "{effects:?}");
            d.node_mut(path).unwrap().visible = false;
            assert!(flatten_pixel_effects(&d).is_none());

            let _written = WrittenHidden::enter(HiddenArtwork::Included);
            let flat = flatten_pixel_effects(&d).unwrap();
            let layer = &flat.layers[0];
            assert_eq!(placed(layer), of_shown, "{effects:?}");
            assert_eq!(shown(layer, &|n| matches!(n.kind, NodeKind::Image(_))), 0);
            assert_eq!(shown(layer, &|n| n.id == member), 1);
        }
    }

    /// A hidden layer that became a group stays a hidden layer, and the group in it shows and keeps the
    /// transparency.
    #[test]
    fn a_hidden_layer_that_became_a_group_stays_a_layer() {
        let mut d = Document::new(100.0, 100.0);
        let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(0));
        (layer.visible, layer.opacity) = (false, 0.5);
        let mut group = Node::group(layer.id, vec![Arc::new(square(d.alloc_id(), &[]))]);
        group.opacity = 0.5;
        let hidden = hide(&mut d, &layer, group);
        assert_eq!((hidden.is_layer(), hidden.visible, hidden.opacity), (true, false, 1.0));
        assert_ne!(hidden.id, hidden.children().unwrap()[0].id);
        let members: Vec<_> = hidden.children().unwrap().iter().map(|n| (n.is_layer(), n.visible, n.opacity)).collect();
        assert_eq!(members, [(false, true, 0.5)]);
    }
}
