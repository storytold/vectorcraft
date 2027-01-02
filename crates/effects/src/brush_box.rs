//! The box of the brush art an object draws, for callers that size a page or an image by it.

use std::sync::Arc;

use craft_geom::{BezPath, Rect, union_opt};
use vectorcraft_doc::symbol_overrides::dynamic_art;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeKind, StrokeLayer};

use crate::bake::{apply_item, leaf_base_in};
use crate::reshape::{as_art, geometry_effects};

/// The box of the art a stroke's brush draws along a path. `None` when it draws none. The objects
/// and anchors made come off the count given with the stroke.
pub type BrushBox<'a> = &'a mut dyn FnMut(&BezPath, &StrokeLayer, &mut usize) -> Option<Rect>;

/// The box of the brush art that the brushed strokes of `n`, and of the objects in it and in the
/// symbols and placed files it shows, draw: along the paths they follow once geometry effects and live
/// objects have reshaped them. Hidden art, guides, template layers and objects at 0% opacity draw no
/// brush art, including their contents. A clip group or clipping layer draws only its clipping path's
/// brush art. An unread placed file draws none. `n` itself counts as visible. The measurement skips
/// raster effects and gradient meshes. It returns `Some(None)` when `n` draws no brush art and `None`
/// when the count exceeds `left`, art is nested too deeply, a 3D or halftone effect is present, or
/// the reshaped art cannot be made.
pub fn brush_art_box(doc: &Document, n: &Node, left: &mut usize, brush: BrushBox<'_>) -> Option<Option<Rect>> {
    brush_art_box_grown(doc, n, left, brush, &|b, _, _| b).unwrap_or_default()
}

/// The box `b` with the room of the raster effects among `effects`, which draw with `seed`.
pub(crate) type Grow<'a> = &'a dyn Fn(Rect, &[Effect], u64) -> Rect;

/// [`brush_art_box`], where `grow` gives the box of brush art the room of the raster effects on its
/// stroke and on the objects in `n` that hold it, without those on `n` itself. An error when the box
/// can't be told because the art is past `left` objects and anchors.
pub(crate) fn brush_art_box_grown(
    doc: &Document,
    n: &Node,
    left: &mut usize,
    brush: BrushBox<'_>,
    grow: Grow<'_>,
) -> Result<Option<Option<Rect>>, PastLimit> {
    if n.opacity <= 0.0 || n.is_guide() || n.is_template() {
        return Ok(Some(None));
    }
    let mut measure = Measure { doc, left, brush, grow, depth: 0, past_limit: false, partial: false, places_image: None, seen: None };
    let art = measure.drawn(n, false);
    if measure.past_limit { Err(PastLimit) } else { Ok(art) }
}

/// [`brush_art_box_grown`] without the objects in `n` whose art cannot be measured, such as those with a 3D
/// effect. `None` when no other object draws brush art, and when the art of `n` itself cannot be measured.
pub(crate) fn measurable_brush_art_box(
    doc: &Document,
    n: &Node,
    left: &mut usize,
    brush: BrushBox<'_>,
    grow: Grow<'_>,
) -> Result<Option<Rect>, PastLimit> {
    if n.opacity <= 0.0 || n.is_guide() || n.is_template() {
        return Ok(None);
    }
    let mut measure = Measure { doc, left, brush, grow, depth: 0, past_limit: false, partial: true, places_image: None, seen: None };
    let art = measure.drawn(n, false);
    if measure.past_limit { Err(PastLimit) } else { Ok(art.flatten()) }
}

/// Whether an object draws an image that Transform effects place, whose brush art is left out.
pub(crate) type PlacesImage<'a> = &'a dyn Fn(&Node) -> bool;

/// [`brush_art_box`] as far as the brush art can be measured: objects in `n` whose art cannot are left
/// out, and so are the rest once `left` is used up, which it is set to 0 for. The objects that
/// `places_image` finds are left out too. The box is in the frame of the boxes that `brush` gives.
pub(crate) fn shown_brush_art_box(doc: &Document, n: &Node, left: &mut usize, brush: BrushBox<'_>, places_image: PlacesImage<'_>) -> Option<Rect> {
    if n.opacity <= 0.0 || n.is_guide() || n.is_template() {
        return None;
    }
    let grow: Grow<'_> = &|b, _, _| b;
    let mut measure = Measure { doc, left, brush, grow, depth: 0, past_limit: false, partial: true, places_image: Some(places_image), seen: None };
    measure.drawn(n, false);
    if measure.past_limit {
        *measure.left = 0;
    }
    measure.seen
}

/// There was more art to look at than the caller's limit.
pub(crate) struct PastLimit;

struct Measure<'a> {
    doc: &'a Document,
    left: &'a mut usize,
    brush: BrushBox<'a>,
    grow: Grow<'a>,
    depth: usize,
    /// Whether the art did not fit in `left`.
    past_limit: bool,
    /// Whether the objects whose art cannot be measured are left out, and not all the art with them.
    partial: bool,
    /// For [`shown_brush_art_box`].
    places_image: Option<PlacesImage<'a>>,
    /// The boxes of the brushed strokes measured so far.
    seen: Option<Rect>,
}

fn brushed(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && crate::paints(i));
    n.appearance.items.iter().any(brushed)
}

impl Measure<'_> {
    fn take(&mut self, count: usize) -> Option<()> {
        let Some(left) = self.left.checked_sub(count) else {
            self.past_limit = true;
            return None;
        };
        *self.left = left;
        Some(())
    }

    /// The brush art of `n`, none when it is not drawn, with the room of the raster effects around it.
    fn object(&mut self, n: &Node) -> Option<Option<Rect>> {
        self.object_grown(n, true)
    }

    /// [`Self::object`], with the room of the raster effects around `n` only when `grow_outer`.
    fn object_grown(&mut self, n: &Node, grow_outer: bool) -> Option<Option<Rect>> {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return Some(None);
        }
        if self.depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            return None;
        }
        self.take(1)?;
        self.depth += 1;
        let b = self.drawn(n, grow_outer);
        self.depth -= 1;
        // The objects next to one that cannot be measured still can.
        if b.is_none() && self.partial && !self.past_limit { Some(None) } else { b }
    }

    /// The brush art of `n`, which counts as visible, and with `grow_outer` the room of the raster
    /// effects around it.
    fn drawn(&mut self, n: &Node, grow_outer: bool) -> Option<Option<Rect>> {
        if crate::has_revolve(n) || crate::has_solid(n) || crate::addons::halftone::has_halftone(n) {
            return None;
        }
        if let Some(art) = crate::crop_marks_art(Some(self.doc), n) {
            // The first member is the object with its raster effects, and the marks draw no brush art.
            return art.children().and_then(|members| members.first()).map_or(Some(None), |object| self.object_grown(object, grow_outer));
        }
        // Art with crop marks holds the object with its raster effects.
        let grow_outer = grow_outer && !crate::has_crop_marks(n);
        let grow = self.grow;
        let around = |b: Rect, fx: &[Effect]| if grow_outer { grow(b, fx, n.id.0) } else { b };
        let leaf = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if leaf && !brushed(n) && !crate::has_painted_effects(n) {
            return Some(None);
        }
        if self.places_image.is_some_and(|places| places(n)) {
            return Some(None);
        }
        if leaf {
            if crate::has_transform_art(n) || crate::has_painted_effects(n) {
                let art = crate::reshape(Some(self.doc), n, None)?;
                return Some(self.members(&art)?.map(|b| around(b, &crate::drawn_outer_effects(n, &art))));
            }
            return self.strokes(n, grow_outer);
        }
        Some(self.drawn_art(n)?.map(|b| around(b, crate::outer_effects(n))))
    }

    /// [`Self::drawn`] of an object other than a path or compound path, without the raster effects
    /// around it.
    fn drawn_art(&mut self, n: &Node) -> Option<Option<Rect>> {
        let doc = Some(self.doc);
        match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                if crate::has_container_appearance(n) || crate::has_pathfinder(n) {
                    return self.members(&crate::evaluate_container(doc, n)?);
                }
                self.members(n)
            }
            NodeKind::Text(t) => {
                let frame = t.type_path_appearance().is_some_and(|a| {
                    a.items.iter().any(crate::paints) && a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
                });
                if !frame && !brushed(n) && !t.runs.iter().any(|r| r.inline.is_some()) {
                    return Some(None);
                }
                self.members(&as_art(doc, n, None)?)
            }
            NodeKind::Image(_) if brushed(n) => self.members(&as_art(doc, n, None)?),
            NodeKind::SymbolInstance { symbol, .. } => {
                let Some(source) = self.doc.symbols.iter().find(|s| &s.name == symbol) else { return Some(None) };
                self.take(source.art.count_with_masks())?;
                self.members(&crate::instance_as_art(doc, n, Some(&dynamic_art(&source.art, n)))?)
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                if geometry_effects(n).is_empty() {
                    let Some((art, _)) = crate::expanded_live_group_charged(doc, n, self.left) else {
                        self.past_limit = true;
                        return None;
                    };
                    return self.members(&art);
                }
                self.members(&as_art(doc, n, None)?)
            }
            NodeKind::PlacedDocument(p) => {
                let Some(read) = p.art_read(doc).0 else { return Some(None) };
                let count = read.shown_art().count_with_masks();
                if self.is_large_without_brushes(count, read.shown_art()) {
                    return Some(None);
                }
                self.take(count)?;
                if geometry_effects(n).is_empty() {
                    return p.art_in(n, doc).iter().try_fold(None, |b, art| Some(union_opt(b, self.object(art)?)));
                }
                self.members(&as_art(doc, n, None)?)
            }
            _ => Some(None),
        }
    }

    /// Whether looking at the `count` objects of `art`, once to copy it and once for its strokes, would
    /// use up what is left of [`shown_brush_art_box`] although none of them can draw brush art.
    fn is_large_without_brushes(&self, count: usize, art: &Node) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        let can_draw = |c: &Node| {
            brushed(c)
                || crate::has_painted_effects(c)
                || matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
        };
        self.places_image.is_some()
            && count.saturating_mul(2) > *self.left
            && art.try_walk(&mut |c| if can_draw(c) { Break(()) } else { Continue(()) }).is_continue()
    }

    /// The members of `art`, or `art` itself when it holds none.
    fn members(&mut self, art: &Node) -> Option<Option<Rect>> {
        let Some(members) = art.children().filter(|_| !matches!(art.kind, NodeKind::Compound { .. })) else {
            return match art.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } => self.strokes(art, false),
                _ => self.object(art),
            };
        };
        if art.clips() {
            let Some(paint) = art.clipping_path().map(|clip| clip.clip_paint()) else { return Some(None) };
            return [paint.background, paint.fill, paint.stroke]
                .into_iter()
                .flatten()
                .try_fold(None, |b, part| Some(union_opt(b, self.object(&part)?)));
        }
        // The first member of a Shaper group is its source art, which paints nothing.
        let mut shown = members.iter().skip(usize::from(art.extras().shaper.is_some()));
        shown.try_fold(None, |b, c: &Arc<Node>| Some(union_opt(b, self.object(c)?)))
    }

    /// The brushed strokes of path or compound path `n`, with their raster effects as its Transform
    /// effects scale and turn them, and with `grow_outer` those of `n`.
    fn strokes(&mut self, n: &Node, grow_outer: bool) -> Option<Option<Rect>> {
        let Some((path, _, ctx, base)) = leaf_base_in(Some(self.doc), n) else { return Some(None) };
        let mut all = None;
        for (item, carried) in n.appearance.items.iter().zip(&base.appearance.items).filter(|(i, _)| crate::paints(i)) {
            if let (path, AppearanceItem::Stroke(st)) = apply_item(item, carried, &path, &ctx)
                && st.brush.is_some()
            {
                let art = (self.brush)(&path.to_bezpath(), &st, self.left);
                self.seen = union_opt(self.seen, art);
                all = union_opt(all, art.map(|b| (self.grow)(b, &st.effects, n.id.0)));
                // Pieces past the count are not made.
                self.take(1)?;
            }
        }
        Some(if grow_outer { all.map(|b| (self.grow)(b, &base.appearance.effects, n.id.0)) } else { all })
    }
}
