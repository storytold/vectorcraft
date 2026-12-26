//! The crop of objects exported alone: what the layers and groups that hold them, with their clipping
//! paths, show of each object.

use std::collections::HashSet;

use craft_geom::{FillRule, PathData, Rect, Shape, shapes, union_opt};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean_checked};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_render::effects;

/// Art that a clip shows by less than this, in points, counts as hidden: the precision of the
/// path operations, so shapes that only touch don't count.
const HAIR: f64 = DEFAULT_PRECISION;

/// The crop of `n`, a layer or object holding the exported objects `keep`, by `measure`, which gives
/// the bounds an object draws in. A layer or group that holds `keep`'s objects without being one of
/// them, and that is visible, above 0% opacity and without effects, fills and strokes of its own, is
/// measured by its members ([`members_of`]). A member of a clip group or clipping layer counts by the
/// part of its bounds that the clipping path's outline shows, with the clips around that one, and not
/// at all when the outline shows none of it. A clipping path that paints, is in `keep` or holds one
/// of them (a path of a compound path) stands for the whole clipping region, so its group or layer
/// is measured whole, as every other object is. `None` when nothing shows.
pub(super) fn crop_of(n: &Node, keep: &HashSet<NodeId>, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    let mut crop = Crop { keep, measure, clips: true, bounds: None };
    crop.add(n, None);
    crop.bounds
}

/// [`crop_of`] for a file that applies no clipping paths: a member of a clip group or clipping layer
/// counts by all of its bounds, also when the group or layer, or one around it, is in `keep`.
pub(super) fn unclipped_crop_of(n: &Node, keep: &HashSet<NodeId>, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    let mut crop = Crop { keep, measure, clips: false, bounds: None };
    crop.add(n, None);
    crop.bounds
}

/// A crop being measured ([`crop_of`]).
struct Crop<'a> {
    /// The exported objects.
    keep: &'a HashSet<NodeId>,
    /// The bounds an object draws in.
    measure: &'a dyn Fn(&Node) -> Option<Rect>,
    /// Whether the file applies clipping paths.
    clips: bool,
    /// The crop so far.
    bounds: Option<Rect>,
}

impl Crop<'_> {
    /// Grows the crop to what `within`, the clips around `n` (`None`: no clip), shows of `n`.
    fn add(&mut self, n: &Node, within: Option<&Shown>) {
        let children = n.children().filter(|_| self.looks_into(n));
        let Some(children) = children else { return self.add_whole(n, within) };
        let (clip, members) = match children.split_first() {
            Some((clip, members)) if n.clips() => (Some(clip), members),
            _ => (None, &children[..]),
        };
        let mut shown = None;
        if let Some(clip) = clip {
            if self.stands_for_region(clip) {
                self.add_whole(n, within);
                if self.clips {
                    return;
                }
            }
            if self.clips {
                shown = Shown::by(clip).and_then(|s| s.inside(within));
                if shown.is_none() {
                    return;
                }
            }
        }
        for c in members {
            self.add(c, shown.as_ref().or(within));
        }
    }

    /// Grows the crop to what `within` shows of the bounds of all of `n`.
    fn add_whole(&mut self, n: &Node, within: Option<&Shown>) {
        let part = (self.measure)(n).and_then(|b| within.map_or(Some(b), |w| w.part_of(b, self.bounds)));
        self.bounds = union_opt(self.bounds, part);
    }

    /// Is `n` a layer or group that is measured by its members ([`crop_of`])?
    fn looks_into(&self, n: &Node) -> bool {
        matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
            && !(self.clips && self.keep.contains(&n.id))
            && n.visible
            && n.opacity > 0.0
            && n.extras().shaper.is_none()
            && n.appearance.effects.iter().all(|e| !e.visible)
            && !effects::has_container_appearance(n)
    }

    /// Does clipping path `clip` paint, or is it or a path of it one of the exported objects?
    fn stands_for_region(&self, clip: &Node) -> bool {
        let paint = clip.clip_paint();
        let mut kept = false;
        clip.walk(&mut |n| kept |= self.keep.contains(&n.id));
        kept || paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
    }
}

/// The region that one or more clips, each inside the one before, show.
struct Shown {
    bounds: Rect,
    /// The region's outline, `None` when it is all of `bounds`.
    outline: Option<(PathData, FillRule)>,
}

impl Shown {
    /// The region clipping path `clip` clips to, `None` when it clips everything away.
    fn by(clip: &Node) -> Option<Self> {
        let (path, rule) = effects::clip_outline(clip)?;
        let bounds = path.bounding_box();
        if path.elements().is_empty() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let whole = craft_geom::hit::polygon_covers_rect(&path, bounds, HAIR.min(bounds.width() / 4.0).min(bounds.height() / 4.0));
        Some(Self { bounds, outline: (!whole).then(|| (PathData::from_bezpath(&path), rule)) })
    }

    /// The part of the region that `outer`, the clips around it, shows; `None` when that is nothing.
    /// When the outlines can't be combined, the region keeps its own outline or takes `outer`'s.
    fn inside(self, outer: Option<&Self>) -> Option<Self> {
        let Some(outer) = outer else { return Some(self) };
        let bounds = overlap(self.bounds, outer.bounds)?;
        if self.outline.is_none() && outer.outline.is_none() {
            return Some(Self { bounds, outline: None });
        }
        let shape = |s: &Self| s.outline.clone().unwrap_or_else(|| (shapes::rectangle(s.bounds), FillRule::NonZero));
        let ((a, a_rule), (b, b_rule)) = (shape(&self), shape(outer));
        match try_boolean_checked(&a, a_rule, &b, b_rule, BoolOp::Intersect, DEFAULT_PRECISION) {
            Ok(both) => {
                let bounds = overlap(both.bounds()?, bounds)?;
                Some(Self { bounds, outline: Some((both, FillRule::NonZero)) })
            }
            Err(_) => Some(Self { bounds, outline: self.outline.or_else(|| outer.outline.clone()) }),
        }
    }

    /// The bounds of what the region shows of a box `b`, `None` when that is nothing. A box that
    /// can't enlarge `crop`, the crop so far, is not tested against the outline, and neither is one
    /// the outline can't be combined with: both count by the region's bounds.
    fn part_of(&self, b: Rect, crop: Option<Rect>) -> Option<Rect> {
        let b = overlap(b, self.bounds)?;
        let Some((outline, rule)) = &self.outline else { return Some(b) };
        if b == self.bounds || crop.is_some_and(|c| c.union(b) == c) {
            return Some(b);
        }
        // Smaller by a hair, so that a box that only touches the outline doesn't count, and neither do
        // the parts of a box that the outline shows less than a hair of along one of its edges.
        let (dx, dy) = (HAIR.min(b.width() / 4.0), HAIR.min(b.height() / 4.0));
        let inner = b.inflate(-dx, -dy);
        if inner.width() <= 0.0 || inner.height() <= 0.0 {
            return Some(b);
        }
        match try_boolean_checked(&shapes::rectangle(inner), FillRule::NonZero, outline, *rule, BoolOp::Intersect, DEFAULT_PRECISION) {
            Ok(part) => {
                let p = part.bounds()?;
                // A side the outline doesn't cut is the box's own, without the hair or rounding.
                let side = |p: f64, inner: f64, b: f64| if (p - inner).abs() <= HAIR { b } else { p };
                Some(Rect::new(side(p.x0, inner.x0, b.x0), side(p.y0, inner.y0, b.y0), side(p.x1, inner.x1, b.x1), side(p.y1, inner.y1, b.y1)))
            }
            Err(_) => Some(b),
        }
    }
}

/// The overlap of two boxes, `None` when they share less than [`HAIR`] in either direction and
/// neither lies inside the other in that direction.
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let meets = |a0: f64, a1: f64, b0: f64, b1: f64| {
        let within = |a0: f64, a1: f64, b0: f64, b1: f64| a0 >= b0 && a1 <= b1;
        a1.min(b1) - a0.max(b0) >= HAIR || within(a0, a1, b0, b1) || within(b0, b1, a0, a1)
    };
    (meets(a.x0, a.x1, b.x0, b.x1) && meets(a.y0, a.y1, b.y0, b.y1)).then(|| a.intersect(b))
}
