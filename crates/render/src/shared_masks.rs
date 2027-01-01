//! The opacity masks that the painted parts of a clipping path share. The parts are drawn one after
//! another (background, fills, strokes), each through the clipping path's own mask. The mask is
//! drawn by the first part that needs it, over an area that covers every object that uses it, and
//! the others take their pixels from that drawing. Masks nested in one another through painted
//! clipping paths are then drawn once each; a drawing for each part doubles them at every level.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::{MaskId, Node, NodeKind, OpacityMask};
use vello_cpu::RenderContext;

use crate::made_art::MadeArt;
use crate::{Frame, Renderer, group};

/// The most bytes of mask values one clipping path keeps while its parts are drawn, unless a single
/// mask takes more. Past it the masks that took the least work to draw are drawn again.
const KEPT_BYTES: usize = 64 << 20;

/// The most masks an outermost opacity mask and its nested masks draw again for one part of a
/// clipping path after the shared drawing fails. Retries at every level multiply the work. Past
/// this limit, a mask with other masks in its art that fails for all parts hides each of them.
const MAX_RETRIED: u64 = 256;

/// The masks the parts of one clipping path share, and the values of those drawn so far.
#[derive(Default)]
pub(crate) struct SharedMasks {
    areas: HashMap<MaskId, Area>,
    kept: HashMap<MaskId, KeptMask>,
    /// The keys of `kept`, those that took the least work first.
    by_work: BTreeSet<(u64, MaskId)>,
    /// The bytes of the values in `kept`.
    bytes: usize,
}

/// The work a mask requires to draw, in masks drawn, its values over its area (`None` when it
/// cannot be drawn whole), and any image failure counts.
struct KeptMask {
    work: u64,
    values: Option<Vec<u8>>,
    failure: Option<MaskFailure>,
    /// The frame's counts of made art once the mask was drawn ([`Renderer::count_kept_made`]).
    made: MadeArt,
}

/// The image failures of a discarded shared drawing.
#[derive(Clone)]
struct MaskFailure {
    decodes: crate::paint::DecodeFailures,
    patterns: u64,
}

/// The pixels a shared mask is drawn over.
#[derive(Clone, Copy)]
struct Area {
    view: Affine,
    visible: Rect,
    w: u16,
    h: u16,
    inputs: [usize; 4],
}

/// The document, symbols and options that mask art drawn in `f` depends on, by address.
fn inputs(f: &Frame) -> [usize; 4] {
    [
        std::ptr::from_ref(f.doc) as usize,
        std::ptr::from_ref(f.symbols) as usize,
        std::ptr::from_ref(f.opts) as usize,
        f.mask_source.map_or(0, |s| std::ptr::from_ref(s) as usize),
    ]
}

impl SharedMasks {
    /// The area shared mask `id` is drawn over, and where the first of the `w` × `h` pixels of `f`
    /// is in it. `None` when the mask isn't shared or those pixels aren't all pixels of the area.
    fn place(&self, id: MaskId, f: &Frame, w: u16, h: u16) -> Option<(Area, usize, usize)> {
        let area = self.areas.get(&id).filter(|a| a.inputs == inputs(f))?;
        let (to, from) = (area.view.as_coeffs(), f.view.as_coeffs());
        if to[..4] != from[..4] {
            return None;
        }
        let offset = |i: usize, size: u16, within: u16| {
            let by = to[i] - from[i];
            let px = by.round();
            ((by - px).abs() < 0.01 && px >= 0.0 && px + f64::from(size) <= f64::from(within)).then_some(px as usize)
        };
        Some((*area, offset(4, w, area.w)?, offset(5, h, area.h)?))
    }

    /// Keep mask `id` when there is room for its values.
    fn keep(&mut self, id: MaskId, mask: KeptMask) {
        let size = mask.values.as_ref().map_or(0, Vec::len);
        while self.bytes > 0 && self.bytes.saturating_add(size) > KEPT_BYTES {
            let Some(&(least, old)) = self.by_work.first().filter(|(least, _)| *least < mask.work) else { return };
            self.by_work.remove(&(least, old));
            if let Some(KeptMask { values: Some(values), .. }) = self.kept.remove(&old) {
                self.bytes -= values.len();
            }
        }
        self.bytes += size;
        self.by_work.insert((mask.work, id));
        self.kept.insert(id, mask);
    }
}

/// The `w` × `h` values of `values`, which are `row` to a row, from column `x` and row `y` on.
fn cropped(values: &[u8], row: usize, (x, y): (usize, usize), (w, h): (u16, u16)) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h));
    for line in values.chunks_exact(row.max(1)).skip(y).take(usize::from(h)) {
        out.extend_from_slice(&line[x..x + usize::from(w)]);
    }
    out
}

impl Renderer {
    /// The masks that `parts`, what a clipping path paints, share when they are drawn into `ctx`.
    pub(crate) fn shared_masks_of<'n>(&mut self, ctx: &RenderContext, f: &Frame, parts: impl IntoIterator<Item = &'n Arc<Node>>) -> SharedMasks {
        let mut shared = SharedMasks::default();
        if f.opts.outline {
            return shared;
        }
        for (id, users) in OpacityMask::shared_by(parts) {
            let (mut covered, mut everywhere): (Option<Rect>, bool) = (None, false);
            for n in users {
                match self.offscreen_bounds_of(f, n) {
                    Some(b) => covered = Some(covered.map_or(b, |c| c.union(b))),
                    None => everywhere |= n.is_container(),
                }
            }
            if f.patch_rejected() {
                return SharedMasks::default();
            }
            // One more pixel on each side than an object's own area has, whose edges are rounded in
            // the pixels of the group it is drawn in.
            let bounds = covered.filter(|_| !everywhere).map(|b| b.inflate(f.px, f.px));
            if bounds.is_none() && !everywhere {
                continue;
            }
            if let Some((r, sub)) = group::area(ctx, f, bounds) {
                shared.areas.insert(id, Area { view: sub.view, visible: sub.visible, w: r.w, h: r.h, inputs: inputs(f) });
            }
        }
        shared
    }

    /// Draw `part` of what a clipping path paints, whose parts share the masks in `shared`. It is dimmed
    /// when the clipping path is art around the isolated object.
    pub(crate) fn draw_clip_part(&mut self, ctx: &mut RenderContext, f: &Frame, part: &Arc<Node>, shared: &mut SharedMasks, source: Option<&Node>) {
        self.dimmed_around(ctx, f, part, &mut |r, c, fr| r.draw_clip_part_now(c, fr, part, shared, source));
    }

    /// [`Self::draw_clip_part`] past isolation mode's dimming.
    fn draw_clip_part_now(&mut self, ctx: &mut RenderContext, f: &Frame, part: &Arc<Node>, shared: &mut SharedMasks, source: Option<&Node>) {
        std::mem::swap(&mut self.shared_masks, shared);
        if let Some(source) = source.filter(|_| crate::fx::draws_type_rows(part)) {
            let art = crate::frame::SourceArt::new(source);
            self.draw_arc(ctx, &Frame { unseparated_art: Some(&art), ..*f }, part);
        } else {
            self.draw_arc(ctx, f, part);
        }
        std::mem::swap(&mut self.shared_masks, shared);
    }

    /// [`Self::draw_clip_part`] of what the strokes of a clipping path paint, with the clipping path in
    /// its own inks when they are strokes of type.
    pub(crate) fn draw_clip_stroke(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        stroke: Option<&Arc<Node>>,
        shared: &mut SharedMasks,
        source: Option<&vectorcraft_doc::node::ClipPaint>,
    ) {
        if let Some(stroke) = stroke {
            self.draw_clip_part(ctx, f, stroke, shared, source.and_then(|p| p.stroke.as_ref()));
        }
    }

    /// Draw what the clipping path of `n` paints over the clipped art when it has no region to clip to:
    /// the `stroke` of type, which without letters can still have underline and strikethrough bars, and
    /// the Crop Marks of a group of a clipping path's pieces ([`Node::clip_crop_marks`]).
    pub(crate) fn draw_stroke_without_region(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        stroke: Option<&Arc<Node>>,
        shared: &mut SharedMasks,
        source: Option<&vectorcraft_doc::node::ClipPaint>,
    ) {
        let Some(clip) = n.clipping_path() else { return };
        match &clip.kind {
            NodeKind::Text(_) => self.draw_clip_stroke(ctx, f, stroke, shared, source),
            NodeKind::Group { .. } => {
                if let Some(marks) = clip.clip_crop_marks() {
                    self.draw_clip_part(ctx, f, &Arc::new(marks), shared, None);
                }
            }
            _ => {}
        }
    }

    /// [`Self::mask_values`] of an object's mask, taken from the drawing that the parts of the
    /// clipping path being painted share when `m` is one of their masks.
    ///
    /// An image in the mask art that can't be drawn may be outside the pixels of this object. A mask
    /// that fails over the whole area is then drawn over those pixels alone, within [`MAX_RETRIED`].
    pub(crate) fn object_mask_values(&mut self, f: &Frame, m: &OpacityMask, w: u16, h: u16) -> Option<Vec<u8>> {
        if self.mask_art_depth == 0 {
            self.masks_retried = 0;
        }
        let id = m.id();
        let Some((area, x, y)) = self.shared_masks.place(id, f, w, h) else { return self.mask_values(f, m, w, h) };
        let part = |values: &[u8]| cropped(values, usize::from(area.w), (x, y), (w, h));
        let (work, own, failure) = if let Some(mask) = self.shared_masks.kept.get(&id) {
            let found = (mask.work, mask.values.as_deref().map(part), mask.failure.clone());
            let made = mask.made;
            self.count_kept_made(made);
            found
        } else {
            let made = self.made_art();
            let before = self.masks_drawn;
            let image_left_out = self.image_left_out;
            let decodes = crate::paint::DecodeMark::now();
            let patterns = crate::pattern::images_left_out();
            let band = self.rasterize_band;
            let values = self.mask_values(&Frame { view: area.view, visible: area.visible, ..*f }, m, area.w, area.h);
            let (work, own) = (self.masks_drawn - before, values.as_deref().map(part));
            // A failed shared drawing counts only for parts that use its failure.
            let failure = if values.is_none() && work > 0 {
                let failure = MaskFailure { decodes: decodes.take(), patterns: crate::pattern::images_left_out() - patterns };
                self.image_left_out = image_left_out;
                self.set_made_art(made);
                crate::pattern::restore_images_left_out(patterns);
                if matches!(self.rasterize_band, Some(crate::RasterizeBand::Rejected)) {
                    self.rasterize_band = band;
                }
                Some(failure)
            } else {
                None
            };
            if !crate::effects::render_allowance::refused() {
                let made = self.made_art();
                self.shared_masks.keep(id, KeptMask { work, values, failure: failure.clone(), made });
            }
            (work, own, failure)
        };
        // A mask with none in its art is drawn at most once more for each part.
        let retry = own.is_none() && work > 0 && (w, h) != (area.w, area.h) && (work == 1 || self.masks_retried.saturating_add(work) <= MAX_RETRIED);
        if retry {
            if work > 1 {
                self.masks_retried += work;
            }
            return self.mask_values(f, m, w, h);
        }
        if let Some(failure) = failure {
            self.image_left_out = self.image_left_out.map(|_| true);
            failure.decodes.count_again();
            crate::pattern::restore_images_left_out(crate::pattern::images_left_out() + failure.patterns);
            if matches!(self.rasterize_band, Some(crate::RasterizeBand::Drawing)) {
                self.rasterize_band = Some(crate::RasterizeBand::Rejected);
            }
        }
        own
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(art: &Arc<Node>) -> MaskId {
        OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true }.id()
    }

    /// Past the limit the masks that took the least work make room, and one that took no more than
    /// the least of them isn't kept. A single mask is kept whatever its size.
    #[test]
    fn the_masks_that_took_the_most_work_are_kept() {
        let arts: Vec<Arc<Node>> = (0..4).map(|i| Arc::new(Node::group(vectorcraft_doc::NodeId(i), vec![]))).collect();
        let [a, b, c, d] = [&arts[0], &arts[1], &arts[2], &arts[3]].map(id);
        let mask = |work, values| KeptMask { work, values, failure: None, made: MadeArt::default() };
        let mut shared = SharedMasks::default();
        shared.keep(a, mask(1, Some(vec![0; KEPT_BYTES + 1])));
        assert!(shared.kept.contains_key(&a), "one mask is kept whatever its size");
        shared.keep(b, mask(1, Some(vec![0; 8])));
        assert!(!shared.kept.contains_key(&b) && shared.kept.contains_key(&a), "no more work than the mask kept");
        shared.keep(c, mask(5, Some(vec![0; KEPT_BYTES])));
        assert!(!shared.kept.contains_key(&a) && shared.kept.contains_key(&c), "more work makes room");
        assert_eq!(shared.bytes, KEPT_BYTES);
        shared.keep(d, mask(1, None));
        assert!(shared.kept.contains_key(&d), "a mask with no values takes no room");
        assert_eq!((shared.bytes, shared.by_work.len()), (KEPT_BYTES, 2));
    }

    #[test]
    fn cropped_values_keep_their_rows() {
        let values: Vec<u8> = (0..20).collect();
        assert_eq!(cropped(&values, 5, (1, 2), (3, 2)), [11, 12, 13, 16, 17, 18]);
        assert_eq!(cropped(&values, 5, (0, 0), (5, 4)), values);
    }
}
