//! Envelopes from the editing data (`(Adobe Deform Plugin) 1 0 0 XP`), read as live envelopes.
//!
//! What an envelope is and does is Illustrator's public documentation: Make with Warp, Make with
//! Mesh (rows and columns) and Make with Top Object
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-objects-with-envelopes.html>),
//! Edit Contents
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/edit-the-contents-of-envelopes.html>),
//! Envelope Options
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/envelope-panel-options.html>)
//! and the warp styles with their bend and distortions
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html>).
//!
//! An envelope is written in three parts. On `%_` lines, a group holding the mesh that shapes it,
//! then its `/ArtDictionary`: Envelope Options as a bit word (`AIDeformOptionsKey`), Fidelity
//! (`AIDeformFidelityKey`), Edit Contents (`AIDeformEditModeKey`), a warp's style (`DeformStyle`,
//! numbered as Effect › Warp lists them), bend and distortions (`DeformValue`, `DeformHoriz`,
//! `DeformVert`, fractions) and orientation (`Rotate`), the size of the contents, read as the size
//! of the box they map from with Distort Appearance on when it matches their bounds with strokes
//! (`AIDeformArtWidthKey`, `AIDeformArtHeightKey`), the contents (`X=` … `X+`, then
//! `(AIDeformArtKey)`) and the kind (`AIDeformStyle`: 1 a warp, 2 a mesh, 3 a top object). Then the
//! distorted art on plain lines, and the plugin's `XP`. While the contents are edited, the group
//! holds the contents and the dictionary the mesh, which in some files lies away from the drawn art
//! by a move, as if it hadn't followed the envelope: such a mesh or top object whose grid draws its
//! contents as large as the drawn art but elsewhere is tried again moved onto that art. A top
//! object's outline is the edge of its one-patch mesh. A warp's mesh is a grid of its shape: a warp
//! of type whose own warp doesn't come out as drawn opens as a mesh envelope on that grid where that
//! does. An envelope whose parts don't read, or that doesn't come out as drawn, keeps its drawn art.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::PathData;
use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::live::{
    EnvelopeKind, EnvelopeOptions, GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, PreserveShape, default_fidelity, envelope_content_boxes,
    envelope_content_boxes_with, envelope_margin_lengths, envelope_stroke_margin,
};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, CustomArrowhead, Document, Effect, ImageBlob, Knockout, LayerColor, LineCap, Node, NodeId, NodeKind,
    OpacityMask, PatternDef, StrokeAlign, StrokeLayer,
};
use vectorcraft_render::Rendered;

use super::image_look::without_raster_effects;
use super::masked_type::{InMask, compared_in_masks, fits, objects_in_masks, page_draws, replace_in_masks, with_looks_in};
use super::obj::Obj;
use crate::import::native::compare::{
    MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE, compare_scale, differ, differ_in_colour, differ_on_black, non_printing_in,
};

/// The plugin that writes envelopes.
pub const PLUGIN: &str = "Adobe Deform Plugin"; // brand-ok: the plugin name the files use
/// The note for an envelope that keeps its drawn art.
pub const DRAWN: &str = "an envelope VectorCraft couldn't read as a live envelope comes in as its drawn art";
/// The note for an envelope of type, which keeps its drawn art with its type hidden (unless the
/// text document gives the type nothing, which a note of its own then says).
pub const TYPE_DRAWN: &str = "type in an envelope comes in as the envelope's drawn art, not as editable type";
/// The note for warped type that keeps its drawn art, before how many.
pub(crate) const WARPED_TYPE_DRAWN: &str = "warped text objects that came in as drawn art, not as editable type";

/// The note, before how many, for warped type whose saved look can't take its place: in an opacity mask
/// where the look would nest past the depth limit, or as a clipping path whose look draws more than the
/// letters or holds more than painted paths.
pub(crate) const WARPED_TYPE_KEPT: &str = "warped text objects that stay type because the art saved with them can't take their place";

/// The note, before how many, for objects in opacity masks that come in as their drawn looks because
/// they differ from those by more than a page has left to allow ([`WarpedType::settle_masked`]).
pub(crate) const MASKED_LOOKS_DRAWN: &str =
    "objects in opacity masks that came in as their drawn look because their differences from it add up to too much of the page";

/// The note for an envelope that keeps its drawn art: [`TYPE_DRAWN`] for an envelope of type
/// (`typed`), else [`DRAWN`].
pub(crate) fn drawn_note(typed: bool) -> &'static str {
    if typed { TYPE_DRAWN } else { DRAWN }
}
/// The most envelopes waiting for their drawn art at once.
pub(super) const MAX_PENDING: usize = 64;
/// The most envelopes and warped text objects one import draws to check; more keep their drawn art.
pub const MAX_CHECKED: usize = 256;
/// The most comparisons with pages those checks, and those of [`MAX_DASH_CHECKS`] on type in opacity
/// masks, make in one import, one for each page an object is on ([`drawn_alike`]), the comparisons of
/// the other objects in opacity masks ([`WarpedType::settle_masked`]) among them; an object that needs
/// more keeps its drawn art.
pub(crate) const MAX_PAGE_COMPARISONS: usize = 4 * (MAX_CHECKED + MAX_DASH_CHECKS);
/// The most objects whose strokes have dashes aligned to corners or one centered width array that
/// one import draws to check against their drawn looks (apart from [`MAX_CHECKED`]); more keep
/// their drawn looks.
pub(crate) const MAX_DASH_CHECKS: usize = 256;
/// The most objects with a Transform that makes copies that one reading of a file's editing data
/// draws to check against their drawn looks (apart from [`MAX_CHECKED`] and [`MAX_DASH_CHECKS`]);
/// more keep their drawn looks.
pub const MAX_COPY_CHECKS: usize = 256;
/// The most arrowheads those objects may have in all, each counted once for all the copies: an object
/// is drawn twice more to check each ([`heads_alike`]). An object that would pass it keeps its drawn
/// look.
const MAX_HEAD_CHECKS: usize = 2 * MAX_COPY_CHECKS;
/// The most that those objects and their copies may hold in all, in anchors of the outlines they
/// paint and of their arrowheads and entries of the dash patterns along them ([`painted_parts`]),
/// counted twice more for each arrowhead. An object that would pass it keeps its drawn look.
pub(crate) const MAX_COPIED_PARTS: usize = 1_000_000;
/// How many times the parts of a plain stroke one drawn through an outline of its own counts for
/// ([`painted_parts`]).
const OUTLINED_STROKE: usize = 16;

/// What one reading of a file's editing data may still draw to check Transform's copies:
/// [`MAX_COPY_CHECKS`], [`MAX_HEAD_CHECKS`] and [`MAX_COPIED_PARTS`] less what it has drawn. The
/// default has nothing left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopyChecks {
    objects: usize,
    heads: usize,
    parts: usize,
}

impl CopyChecks {
    /// All that one reading may draw.
    pub const ALL: Self = Self { objects: MAX_COPY_CHECKS, heads: MAX_HEAD_CHECKS, parts: MAX_COPIED_PARTS };

    /// Take what drawing `object` with `appearance` needs, its Transform's copies included, and twice
    /// more for each of its arrowheads. Returns whether that was left; when it wasn't, nothing is taken.
    pub(crate) fn take(&mut self, object: &Node, appearance: &Appearance) -> bool {
        let Some(left) = self.after(object, appearance, |pattern| pattern) else { return false };
        *self = left;
        true
    }

    /// What is left once an import has drawn `object` as a file written from it holds it: with its
    /// dash patterns as they are written ([`crate::ai_ops::dash_pattern`]). `None` when it doesn't fit.
    pub fn after_written(self, object: &Node) -> Option<Self> {
        self.after(object, &object.appearance, |pattern| crate::ai_ops::dash_pattern(pattern).unwrap_or(pattern))
    }

    /// What is left after drawing `object` with `appearance`, its dash patterns as `list` gives them.
    /// With no object left, its arrowheads and parts aren't counted.
    fn after(self, object: &Node, appearance: &Appearance, list: fn(&[f64]) -> &[f64]) -> Option<Self> {
        let objects = self.objects.checked_sub(1)?;
        let heads = arrowheads(object, appearance);
        let left = self.heads.checked_sub(heads)?;
        let times = copies(appearance).saturating_add(1).saturating_mul(heads.saturating_mul(2).saturating_add(1));
        let parts = painted_parts(object, appearance, list).saturating_mul(times);
        Some(Self { objects, heads: left, parts: self.parts.checked_sub(parts)? })
    }

    /// `self` with `other` added.
    pub fn plus(self, other: Self) -> Self {
        Self {
            objects: self.objects.saturating_add(other.objects),
            heads: self.heads.saturating_add(other.heads),
            parts: self.parts.saturating_add(other.parts),
        }
    }

    /// `self` with `other` taken off.
    pub fn less(self, other: Self) -> Self {
        Self {
            objects: self.objects.saturating_sub(other.objects),
            heads: self.heads.saturating_sub(other.heads),
            parts: self.parts.saturating_sub(other.parts),
        }
    }
}

/// How many copies the visible Transform effects of `appearance` have, on the whole object; each
/// effect copies what those before it made. One with Transform Objects off counts, though
/// VectorCraft draws no copy for it: its drawn look may, so it isn't read without a check.
pub fn copies(appearance: &Appearance) -> usize {
    let transforms = appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform");
    // A cast from a float past the range of `usize` gives its end.
    let made = transforms.filter_map(|e| e.params["copies"].as_f64());
    made.fold(1usize, |all, n| all.saturating_mul((n as usize).saturating_add(1))) - 1
}

/// What drawing path, compound path or group `n` once with `appearance` takes: the anchors of each
/// outline that a fill or stroke paints, the entries of a stroke's dash pattern as often as it
/// repeats along that outline, and the anchors of its arrowheads on every subpath. A stroke with a
/// width profile or inside or outside the path counts [`OUTLINED_STROKE`] times, and one with a brush
/// for more than any import draws: [`Shared`] has no brushes to compare it with. A compound path's
/// subpaths are painted by its own appearance, and a group's members by theirs. Every object counts
/// for at least 1. A dash pattern is counted as `list` gives it.
fn painted_parts(n: &Node, appearance: &Appearance, list: fn(&[f64]) -> &[f64]) -> usize {
    let parts = match &n.kind {
        NodeKind::Path { path, .. } => appearance.items.iter().filter(|i| !i.paint().is_none()).fold(0usize, |all, i| {
            let painted = match i {
                AppearanceItem::Stroke(s) if s.brush.is_some() => usize::MAX,
                AppearanceItem::Stroke(s) => {
                    let dashes = s.dash.as_ref().filter(|d| d.is_dashed()).map_or(0, |d| dash_entries(path, list(&d.pattern), d.align_corners));
                    let heads = [&s.start_arrow, &s.end_arrow].into_iter().flatten().fold(0usize, |all, head| match head {
                        Arrowhead::Custom(head) => all.saturating_add(head.path.anchor_count()),
                        _ => all,
                    });
                    let times = if s.profile.is_some() || s.align != StrokeAlign::Center { OUTLINED_STROKE } else { 1 };
                    let line = path.anchor_count().saturating_add(dashes).saturating_mul(times);
                    line.saturating_add(heads.saturating_mul(path.subpaths.len()))
                }
                AppearanceItem::Fill(_) => path.anchor_count(),
            };
            all.saturating_add(painted)
        }),
        NodeKind::Compound { children, .. } => children.iter().fold(0usize, |all, c| all.saturating_add(painted_parts(c, appearance, list))),
        _ => n.children().into_iter().flatten().fold(0usize, |all, c| all.saturating_add(painted_parts(c, &c.appearance, list))),
    };
    parts.max(1)
}

/// The most entries of dash pattern `pattern` that lie along `path`, its length taken as that of
/// its segments' control polygons, which is never shorter. The pattern starts over on every subpath,
/// and with `aligned` (dashes aligned to corners) at every corner, where each run up to the next one
/// holds it at least once: every segment is counted as such a run. An odd pattern repeats with its
/// dashes and gaps swapped, so it counts twice over.
fn dash_entries(path: &PathData, pattern: &[f64], aligned: bool) -> usize {
    let polygon = |s: kurbo::PathSeg| {
        let c = s.to_cubic();
        c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)
    };
    let (segments, length) = path.to_bezpath().segments().fold((0usize, 0.0), |(n, all), s| (n + 1, all + polygon(s)));
    let starts = if aligned { segments } else { path.subpaths.len() };
    let times = 1 + pattern.len() % 2;
    // A cast from a float past the range of `usize` gives its end.
    let repeats = (length / (pattern.iter().sum::<f64>() * times as f64)).ceil() as usize;
    repeats.saturating_add(starts).saturating_mul(pattern.len().saturating_mul(times))
}

#[cfg(test)]
thread_local! {
    /// How many objects [`MAX_DASH_CHECKS`] counts have been drawn on this thread to check them
    /// against their looks.
    pub(crate) static DASH_CHECKS_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// The most rows or columns of a mesh read (Make with Mesh's own limit).
const MAX_GRID: u32 = 50;
/// How far, in points over width and height together, a saved size may lie from the contents'
/// bounds with their strokes and still count as that box.
const SAVED_SIZE_SLACK: f64 = 0.5;
/// How far, in points over width and height together, what an envelope draws may differ in size
/// from its drawn art and still count as that art moved, and how far it must lie from it to count
/// as moved at all ([`moved_onto`]).
const MOVED_SLACK: f64 = 0.5;
/// The bits of the options word that are read: Distort Appearance, Distort Pattern Fills, Distort
/// Linear Gradients, Anti-Alias (set: off) and Preserve Shape Using (set: Clipping Mask).
const KNOWN_BITS: i64 = 0b111 | 1 << 16 | 1 << 17;
/// More of the inked pixels than this differing, each with all its neighbours, and the envelope
/// doesn't come out as drawn.
pub(crate) const MAX_SOLID: f64 = 0.03;
/// More of the inked pixels than this differing at all, and the envelope doesn't come out as drawn.
pub(crate) const MAX_ANY: f64 = 0.1;

/// The whole number of entry `key`: `None` when it is missing, `Some(None)` when it isn't one.
fn whole(o: &Obj, key: &str) -> Option<Option<i64>> {
    o.get(key)?;
    let n = o.nums(key);
    Some(match n.as_slice() {
        [v] if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e12 => Some(*v as i64),
        _ => None,
    })
}

/// A switch (`0` or `1`), off when missing.
fn switch(o: &Obj, key: &str) -> Option<bool> {
    match whole(o, key) {
        None | Some(Some(0)) => Some(false),
        Some(Some(1)) => Some(true),
        _ => None,
    }
}

/// Envelope Options and Fidelity.
pub(super) fn options(o: &Obj) -> Option<(EnvelopeOptions, f64)> {
    let word = whole(o, "AIDeformOptionsKey")??;
    if word < 0 || word & !KNOWN_BITS != 0 {
        return None;
    }
    let fidelity = match whole(o, "AIDeformFidelityKey") {
        None => default_fidelity(),
        Some(Some(f)) if (0..=100).contains(&f) => f as f64,
        Some(_) => return None,
    };
    let bit = |n: u32| word & (1 << n) != 0;
    let options = EnvelopeOptions {
        anti_alias: !bit(16),
        preserve_shape: if bit(17) { PreserveShape::ClippingMask } else { PreserveShape::Transparency },
        distort_appearance: bit(0),
        distort_pattern_fills: bit(1),
        distort_linear_gradients: bit(2),
        bounds_margin: [0.0; 4],
    };
    Some((options, fidelity))
}

/// The margins of `content` when the size the file saves for it (`AIDeformArtWidthKey`,
/// `AIDeformArtHeightKey`) matches its bounds with its strokes within [`SAVED_SIZE_SLACK`] and lies
/// nearer them than its geometric bounds. The saved size is in art space, and `scale` takes it to the
/// contents' space (a Large Canvas copy read at its declared scale). None without that size, or for
/// contents with neither a width nor a height.
fn saved_margin(o: &Obj, content: &[Arc<Node>], scale: f64) -> Option<[f32; 4]> {
    let saved = |key: &str| match o.nums(key).as_slice() {
        [v] if v.is_finite() => Some(*v * scale).filter(|v| v.is_finite()),
        _ => None,
    };
    let (w, h) = (saved("AIDeformArtWidthKey")?, saved("AIDeformArtHeightKey")?);
    let (stroked, plain) = envelope_content_boxes(content, Affine::IDENTITY)?;
    let off = |r: Rect| (r.width() - w).abs() + (r.height() - h).abs();
    if off(stroked) > SAVED_SIZE_SLACK || off(stroked) >= off(plain) {
        return None;
    }
    envelope_stroke_margin(stroked, plain)
}

/// The box of `content` an envelope of type with Distort Appearance maps from in a file: type by
/// its glyph outlines grown by as far as its strokes paint along a side (half the weight of a
/// centred stroke), without what miter joins add at corners, as are groups by their own strokes;
/// other objects by their bounds with strokes. `None` when nothing in it has bounds.
fn half_stroked_box(content: &[Arc<Node>]) -> Option<Rect> {
    /// How far the visible strokes of `appearance` paint along the sides of closed outlines.
    fn along(appearance: &Appearance) -> f64 {
        appearance.painted_strokes().map(|s| s.side_reach(true)).fold(0.0, f64::max)
    }
    /// `r` grown by `by` on each side, where that is a distance.
    fn grown(r: Rect, by: f64) -> Rect {
        grown_xy(r, by, by)
    }
    /// `r` grown by `x` on its left and right and by `y` on its top and bottom, where each is a
    /// distance.
    fn grown_xy(r: Rect, x: f64, y: f64) -> Rect {
        let side = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
        r.inflate(side(x), side(y))
    }
    /// `n`'s box, with type that draws nothing given its laid-out box only with `blank`.
    fn walk(n: &Arc<Node>, acc: Option<Rect>, blank: bool) -> Option<Rect> {
        let one = std::slice::from_ref(n);
        match &n.kind {
            NodeKind::Text(_) => {
                let Some((_, ink)) = envelope_content_boxes_with(one, Affine::IDENTITY, blank) else { return acc };
                // The characters' own strokes as the type's bounds with strokes measure them (they
                // have no miter allowance there, and a transform that stretches the type stretches
                // them on each axis), and the strokes of its appearance along a side.
                let (chars, own) = (n.char_stroke_outsets(), along(&n.appearance));
                craft_geom::union_opt(acc, Some(grown_xy(ink, chars.x.max(own), chars.y.max(own))))
            }
            NodeKind::Group { children, clip: false } => {
                let members = children.iter().fold(None, |acc, c| walk(c, acc, blank));
                craft_geom::union_opt(acc, members.map(|b| grown(b, along(&n.appearance))))
            }
            _ => craft_geom::union_opt(acc, envelope_content_boxes_with(one, Affine::IDENTITY, blank).map(|(stroked, _)| stroked)),
        }
    }
    let blank = blank_type_box(content);
    content.iter().fold(None, |acc, c| walk(c, acc, blank))
}

/// Do the contents of an envelope give type that draws nothing its laid-out box: has nothing else
/// in `content` a box ([`envelope_content_boxes_with`])?
fn blank_type_box(content: &[Arc<Node>]) -> bool {
    envelope_content_boxes_with(content, Affine::IDENTITY, false).is_none()
}

/// Envelope `kind` mapping from its contents' glyphs grown by as far as their strokes paint along a
/// side ([`half_stroked_box`]), for an envelope with Distort Appearance whose contents have strokes it
/// doesn't map from already; `None` otherwise.
fn with_strokes(kind: &NodeKind) -> Option<NodeKind> {
    let NodeKind::Envelope { content, options, .. } = kind else { return None };
    if !options.distort_appearance {
        return None;
    }
    let (_, plain) = envelope_content_boxes(content, Affine::IDENTITY)?;
    let margin = envelope_stroke_margin(half_stroked_box(content)?, plain)?;
    if margin == options.bounds_margin || margin.iter().any(|m| *m < 0.0) || margin.iter().all(|m| *m == 0.0) {
        return None;
    }
    let mut kind = kind.clone();
    if let NodeKind::Envelope { options, .. } = &mut kind {
        options.bounds_margin = margin;
    }
    Some(kind)
}

/// How far, in points, the sides of two boxes may lie apart and still count as the same side: the
/// glyphs' box (from type's ink) and the box of what type paints (from its outlines) measure one
/// outline two ways, and where they meet they differ by rounding only ([`painted_margin`],
/// [`same_box`]).
const PAINTED_SLACK: f64 = 1e-4;

/// The box of what the pieces of type's outlines `outlines` ([`vectorcraft_effects::outline_text`])
/// paint as an envelope with Distort Appearance bends them: each piece baked as the envelope bakes
/// it ([`vectorcraft_effects::bake_type_appearance`]: geometry effects on its fills and strokes
/// applied, so a stroke a Transform effect moves counts where it is moved to), measured by its
/// visual bounds. Those are exact for miter joins (a tip counts where the miter limit keeps it) and
/// round joins, and an upper bound for bevel joins, miters the limit cuts, width profiles and
/// square-capped dashes; a contour of zero length, which paints nothing in the files' drawn art,
/// doesn't count, even where VectorCraft draws it as the dot of a round or projecting cap. Effects
/// on the type object itself are left out: VectorCraft applies them after the envelope bends the
/// type. `None` when nothing in it has bounds.
fn painted_outlines(outlines: &Node) -> Option<Rect> {
    outlines.children().into_iter().flatten().fold(None, |acc, piece| {
        let baked = vectorcraft_effects::bake_type_appearance(None, piece);
        let baked = baked.as_ref().unwrap_or(piece);
        let painted = without_zero_length_contours(baked);
        craft_geom::union_opt(acc, painted.as_ref().unwrap_or(baked).visual_bounds())
    })
}

/// `n` with its paths, and the paths in its groups and compound paths, without their subpaths of
/// one anchor (contours of zero length, which have no segment); a path with nothing else is left
/// empty, with no bounds. `None` when nothing changes.
fn without_zero_length_contours(n: &Node) -> Option<Node> {
    if let Some(path) = n.path_data() {
        let lone = |s: &craft_geom::SubPath| s.segment_count() == 0;
        if !path.subpaths.iter().any(lone) {
            return None;
        }
        let mut kept = n.clone();
        if let Some(p) = kept.path_data_mut() {
            p.subpaths.retain(|s| !lone(s));
        }
        return Some(kept);
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Compound { .. }) {
        return None;
    }
    let members = n.children()?;
    let changed: Vec<Option<Node>> = members.iter().map(|c| without_zero_length_contours(c)).collect();
    if changed.iter().all(Option::is_none) {
        return None;
    }
    let mut kept = n.clone();
    if let Some(children) = kept.children_mut() {
        for (c, new) in children.iter_mut().zip(changed) {
            if let Some(new) = new {
                *c = Arc::new(new);
            }
        }
    }
    Some(kept)
}

/// The box of `content` an envelope of type with Distort Appearance may map from in a file besides
/// [`half_stroked_box`]: what it paints, type by its outlines ([`painted_outlines`]), groups by
/// their members grown by as far as their own strokes paint along a side, other objects by their
/// bounds with strokes. `None` when nothing in it has bounds.
fn painted_box(content: &[Arc<Node>]) -> Option<Rect> {
    /// `n`'s box, with type that draws nothing given its laid-out box only with `blank`.
    fn walk(n: &Arc<Node>, acc: Option<Rect>, blank: bool) -> Option<Rect> {
        match &n.kind {
            NodeKind::Text(_) => craft_geom::union_opt(acc, vectorcraft_effects::outline_text(n).as_ref().and_then(painted_outlines)),
            NodeKind::Group { children, clip: false } => {
                let along = n.appearance.painted_strokes().map(|s| s.side_reach(true)).fold(0.0, f64::max);
                let members = children.iter().fold(None, |acc, c| walk(c, acc, blank));
                let grown = |r: Rect| if along.is_finite() && along > 0.0 { r.inflate(along, along) } else { r };
                craft_geom::union_opt(acc, members.map(grown))
            }
            _ => {
                craft_geom::union_opt(acc, envelope_content_boxes_with(std::slice::from_ref(n), Affine::IDENTITY, blank).map(|(stroked, _)| stroked))
            }
        }
    }
    let blank = blank_type_box(content);
    content.iter().fold(None, |acc, c| walk(c, acc, blank))
}

/// The bounds margin of `painted`, the box of what contents with geometric box `plain` paint, a side
/// within [`PAINTED_SLACK`] of the geometric box's counting as that side. `None` where it lies
/// inside the geometric box on a side, where it is that box, and for margins that don't fit.
fn painted_margin(painted: Rect, plain: Rect) -> Option<[f32; 4]> {
    let side = |p: f64, g: f64| if (p - g).abs() <= PAINTED_SLACK { g } else { p };
    let painted = Rect::new(side(painted.x0, plain.x0), side(painted.y0, plain.y0), side(painted.x1, plain.x1), side(painted.y1, plain.y1));
    let margin = envelope_stroke_margin(painted, plain)?;
    (margin.iter().all(|m| *m >= 0.0) && margin.iter().any(|m| *m > 0.0)).then_some(margin)
}

/// Do bounds margins `a` and `b` give contents with geometric box `plain` the same box, each side
/// within [`PAINTED_SLACK`]?
fn same_box(a: [f32; 4], b: [f32; 4], plain: Rect) -> bool {
    let Some(sizes) = envelope_margin_lengths(plain) else { return a == b };
    a.iter().zip(b).zip(sizes).all(|((a, b), size)| (f64::from(*a) - f64::from(b)).abs() * size <= PAINTED_SLACK)
}

/// What the contents of an envelope of type paint ([`painted_box`]): their geometric box and the
/// bounds margin of what they paint from it.
#[derive(Clone, Copy)]
struct Painted {
    plain: Rect,
    margin: [f32; 4],
}

/// [`Painted`] for envelope `kind` with Distort Appearance; `None` without it, and where
/// [`painted_margin`] gives none.
fn painted_of(kind: &NodeKind) -> Option<Painted> {
    let NodeKind::Envelope { content, options, .. } = kind else { return None };
    if !options.distort_appearance {
        return None;
    }
    let (_, plain) = envelope_content_boxes(content, Affine::IDENTITY)?;
    Some(Painted { plain, margin: painted_margin(painted_box(content)?, plain)? })
}

/// Envelope `kind` mapping from what its contents paint (`painted`, [`painted_of`]), for an
/// envelope with Distort Appearance where that box is neither the one it maps from already nor its
/// contents' glyphs grown by half their strokes' weight ([`with_strokes`]); `None` otherwise.
fn as_painted(kind: &NodeKind, painted: &Painted) -> Option<NodeKind> {
    let NodeKind::Envelope { options, .. } = kind else { return None };
    let half = match with_strokes(kind) {
        Some(NodeKind::Envelope { options, .. }) => Some(options.bounds_margin),
        _ => None,
    };
    let Painted { plain, margin } = *painted;
    if !options.distort_appearance || same_box(margin, options.bounds_margin, plain) || half.is_some_and(|h| same_box(margin, h, plain)) {
        return None;
    }
    let mut kind = kind.clone();
    if let NodeKind::Envelope { options, .. } = &mut kind {
        options.bounds_margin = margin;
    }
    Some(kind)
}

/// A way an envelope of type is tried: a kind, or a kind mapping from what its type paints
/// ([`as_painted`]), worked out when its turn comes.
enum Way {
    As(NodeKind),
    Painted(NodeKind),
}

/// The kind of `envelope`, a mesh or a top object in Edit Contents, with its grid moved onto
/// `drawn`, the drawn art the file saves for it, where what it draws is as large as that art (within
/// [`MOVED_SLACK`]) but lies elsewhere (further than that): moved by as far as the drawn art's box
/// lies from the box of what it draws. While the contents are edited, the grid is kept in the
/// envelope's dictionary, and in some files it lies away from the drawn art by a move, the contents
/// with the drawn art, as if the grid hadn't followed the envelope when it moved. `None` outside
/// Edit Contents, for a warp (it maps from its contents' box, which lies with them), and where
/// nothing is drawn. Symbol instances and pattern fills in the contents are measured as they are,
/// not drawn out: where that makes the sizes differ, no move is tried.
pub(super) fn moved_onto(envelope: &Node, drawn: &Node) -> Option<NodeKind> {
    let NodeKind::Envelope { kind, editing: true, .. } = &envelope.kind else { return None };
    if matches!(**kind, EnvelopeKind::Warp { .. }) {
        return None;
    }
    // What it draws, measured as its drawn art is: the pieces in a group with its own appearance.
    let mut drew = envelope.clone();
    drew.kind = NodeKind::Group { children: vectorcraft_render::expand_live(envelope).into_iter().map(Arc::new).collect(), clip: false };
    let (from, to) = (drew.visual_bounds()?, drawn.visual_bounds()?);
    let by = to.center() - from.center();
    let resized = (from.width() - to.width()).abs() + (from.height() - to.height()).abs();
    if !(resized <= MOVED_SLACK && by.x.abs() + by.y.abs() > MOVED_SLACK && by.x.is_finite() && by.y.is_finite()) {
        return None;
    }
    let mut moved = envelope.kind.clone();
    if let NodeKind::Envelope { kind, .. } = &mut moved {
        match &mut **kind {
            EnvelopeKind::Mesh { points, .. } => points.iter_mut().for_each(|p| *p += by),
            EnvelopeKind::TopObject { path, .. } => path.transform(Affine::translate(by)),
            EnvelopeKind::Warp { .. } => return None,
        }
    }
    Some(moved)
}

/// A warp: its style, bend, distortions and orientation.
fn warp(o: &Obj) -> Option<EnvelopeKind> {
    let style = whole(o, "DeformStyle")??;
    let id = super::style::warp_style(style)?;
    let percent = |key: &str| -> Option<f64> {
        if o.get(key).is_none() {
            return Some(0.0);
        }
        match o.nums(key).as_slice() {
            [v] if v.is_finite() && (-1.0..=1.0).contains(v) => Some(v * 100.0),
            _ => None,
        }
    };
    o.get("DeformValue")?;
    let vertical = switch(o, "Rotate")?;
    Some(EnvelopeKind::Warp {
        style: id.into(),
        bend: percent("DeformValue")?,
        h: percent("DeformHoriz")?,
        v: percent("DeformVert")?,
        horizontal: !vertical,
        version: vectorcraft_doc::live::WARP_NET,
    })
}

/// The gradient mesh `n` is, or the one its plain groups hold alone.
fn only_mesh(n: &Node) -> Option<&GradientMesh> {
    match &n.kind {
        NodeKind::Mesh(m) => Some(m),
        NodeKind::Group { children, clip: false } => match children.as_slice() {
            [c] => only_mesh(c),
            _ => None,
        },
        _ => None,
    }
}

/// A grid point and its handles.
pub type GridPoint = (Point, [Vec2; 4]);

/// The points of mesh `m` as a `rows`×`cols` grid with its first row at the top and its first
/// column at the left (y down), as an envelope's mesh lays them out; `None` for a grid out of range
/// or with points that aren't finite.
pub fn upright(m: &GradientMesh) -> Option<(u32, u32, Vec<GridPoint>)> {
    let (mut rows, mut cols) = (m.rows, m.cols);
    if rows == 0 || cols == 0 || rows > MAX_GRID || cols > MAX_GRID {
        return None;
    }
    let len = (rows as usize + 1) * (cols as usize + 1);
    if m.points.len() != len {
        return None;
    }
    let finite = |v: Vec2| v.x.is_finite() && v.y.is_finite();
    if !m.points.iter().all(|q| finite(q.p.to_vec2()) && q.handles.iter().all(|h| finite(*h))) {
        return None;
    }
    let mut pts: Vec<GridPoint> = m.points.iter().map(|q| (q.p, q.handles)).collect();
    let at = |pts: &[GridPoint], cols: u32, r: u32, c: u32| pts.get((r * (cols + 1) + c) as usize).map_or(Point::ZERO, |q| q.0);
    let remap = |h: [Vec2; 4], slots: [usize; 4]| slots.map(|s| h.get(s).copied().unwrap_or(Vec2::ZERO));
    // How far the grid reaches: a run much shorter than that is rounding, not a direction.
    let reach = {
        let first = pts.first().map_or(Point::ZERO, |q| q.0);
        let bounds = pts.iter().fold(Rect::from_points(first, first), |b, q| b.union_pt(q.0));
        bounds.width().hypot(bounds.height()) * 1e-6
    };
    // How the grid runs along its rows (every row end to end, added up) and down its columns (every
    // column): read from all of them, a grid bent far round (its end columns leaning more than
    // halfway over) still reads the way it runs. Each sum comes with how long its parts are: where
    // they nearly cancel out, as in a ring, what is left is rounding, not a direction, and the grid
    // reads by its first row or column instead.
    let runs = |pts: &[GridPoint], rows: u32, cols: u32| {
        let (mut along, mut down, mut along_len, mut down_len) = (Vec2::ZERO, Vec2::ZERO, 0.0, 0.0);
        for r in 0..=rows {
            let v = at(pts, cols, r, cols) - at(pts, cols, r, 0);
            (along, along_len) = (along + v, along_len + v.hypot());
        }
        for c in 0..=cols {
            let v = at(pts, cols, rows, c) - at(pts, cols, 0, c);
            (down, down_len) = (down + v, down_len + v.hypot());
        }
        let clear = |v: Vec2, len: f64| (v.hypot() >= len * 0.01 && v.hypot() > reach).then_some(v);
        let first_row = at(pts, cols, 0, cols) - at(pts, cols, 0, 0);
        let first_col = at(pts, cols, rows, 0) - at(pts, cols, 0, 0);
        (clear(along, along_len).unwrap_or(first_row), clear(down, down_len).unwrap_or(first_col))
    };
    // How much of a run is across the page.
    let level = |v: Vec2| if v.hypot() > 0.0 { v.x.abs() / v.hypot() } else { 0.0 };
    // Columns that run across the page more than rows do: the grid goes the other way round. Nearly
    // as much (a grid turned an eighth round) keeps the file's way round.
    let (along, down) = runs(&pts, rows, cols);
    if level(down) > level(along) + 1e-3 {
        let mut t = Vec::with_capacity(len);
        for r in 0..=cols {
            for c in 0..=rows {
                let (p, h) = pts.get((c * (cols + 1) + r) as usize).copied()?;
                // The new next column is the old next row.
                let mut slots = [0; 4];
                (slots[H_RIGHT], slots[H_LEFT], slots[H_DOWN], slots[H_UP]) = (H_DOWN, H_UP, H_RIGHT, H_LEFT);
                t.push((p, remap(h, slots)));
            }
        }
        (rows, cols) = (cols, rows);
        pts = t;
    }
    if runs(&pts, rows, cols).0.x < 0.0 {
        for row in pts.chunks_mut(cols as usize + 1) {
            row.reverse();
            for (_, h) in row.iter_mut() {
                h.swap(H_RIGHT, H_LEFT);
            }
        }
    }
    if runs(&pts, rows, cols).1.y < 0.0 {
        let mut flipped: Vec<GridPoint> = pts.chunks(cols as usize + 1).rev().flatten().copied().collect();
        for (_, h) in &mut flipped {
            h.swap(H_DOWN, H_UP);
        }
        pts = flipped;
    }
    Some((rows, cols, pts))
}

/// The outline of an upright grid: its edge, clockwise from the top left corner.
pub fn outline(rows: u32, cols: u32, pts: &[GridPoint]) -> Option<PathData> {
    let at = |r: u32, c: u32| pts.get((r * (cols + 1) + c) as usize).copied();
    // Each edge: from a point by one of its handles to the next point by one of its handles.
    type Edge = ((u32, u32), usize, (u32, u32), usize);
    let mut ring: Vec<Edge> = vec![];
    ring.extend((0..cols).map(|c| ((0, c), H_RIGHT, (0, c + 1), H_LEFT)));
    ring.extend((0..rows).map(|r| ((r, cols), H_DOWN, (r + 1, cols), H_UP)));
    ring.extend((1..=cols).rev().map(|c| ((rows, c), H_LEFT, (rows, c - 1), H_RIGHT)));
    ring.extend((1..=rows).rev().map(|r| ((r, 0), H_UP, (r - 1, 0), H_DOWN)));
    let mut bp = BezPath::new();
    bp.move_to(at(0, 0)?.0);
    for ((ar, ac), out, (br, bc), into) in ring {
        let ((a, ha), (b, hb)) = (at(ar, ac)?, at(br, bc)?);
        bp.curve_to(a + *ha.get(out)?, b + *hb.get(into)?, b);
    }
    bp.close_path();
    Some(PathData::from_bezpath(&bp))
}

/// Has group `n` nothing of its own: no name, lock, transparency, appearance or other properties,
/// shown?
fn plain_group(n: &Node) -> bool {
    let plain = Node::new(n.id, NodeKind::Group { children: vec![], clip: false });
    matches!(n.kind, NodeKind::Group { clip: false, .. })
        && (&n.name, n.visible, n.locked, n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape)
            == (&plain.name, plain.visible, plain.locked, plain.opacity, plain.blend, plain.isolate, plain.knockout, plain.knockout_shape)
        && n.appearance == plain.appearance
        && n.extras() == plain.extras()
}

/// `nodes` without the plain group the editing data puts round an envelope's contents.
fn unwrapped(mut nodes: Vec<Node>) -> Vec<Arc<Node>> {
    if nodes.len() == 1
        && let Some(n) = nodes.first()
        && plain_group(n)
        && let Some(n) = nodes.pop()
        && let NodeKind::Group { children, .. } = n.kind
    {
        return children;
    }
    nodes.into_iter().map(Arc::new).collect()
}

/// The live envelope of dictionary `o`, the group on `%_` lines before it (`before`) and the art
/// in its `AIDeformArtKey` block (`inner`); `None` where they don't make one. `scale` takes sizes in
/// art space to the space the art was read into ([`saved_margin`]).
pub(super) fn live(o: &Obj, before: Option<Node>, inner: Vec<Node>, scale: f64) -> Option<NodeKind> {
    envelope_as(o, before, inner, false, scale)
}

/// Is the envelope of dictionary `o` a warp?
fn is_warp(o: &Obj) -> bool {
    whole(o, "AIDeformStyle") == Some(Some(1))
}

/// [`live`] for a warp, as a mesh envelope on the grid its editing data saves (the mesh that shapes
/// it), its points and handles as saved: it draws as that grid does, without the warp's style, bend
/// and distortions. `None` for an envelope that isn't a warp, or whose grid doesn't read.
fn live_on_saved_grid(o: &Obj, before: Option<Node>, inner: Vec<Node>, scale: f64) -> Option<NodeKind> {
    envelope_as(o, before, inner, true, scale)
}

/// [`live`], or with `on_grid` [`live_on_saved_grid`].
fn envelope_as(o: &Obj, before: Option<Node>, inner: Vec<Node>, on_grid: bool, scale: f64) -> Option<NodeKind> {
    let editing = switch(o, "AIDeformEditModeKey")?;
    let (mut options, fidelity) = options(o)?;
    let before = before?;
    // While the contents are edited, they are the group before the dictionary and the mesh is in it.
    let (content, shape): (Vec<Arc<Node>>, Option<&GradientMesh>) = if editing {
        let NodeKind::Group { children, clip: false } = &before.kind else { return None };
        let shape = match inner.as_slice() {
            [n] => only_mesh(n),
            _ => None,
        };
        (children.clone(), shape)
    } else {
        let shape = only_mesh(&before);
        (unwrapped(inner), shape)
    };
    if content.is_empty() {
        return None;
    }
    if options.distort_appearance {
        options.bounds_margin = saved_margin(o, &content, scale).unwrap_or_default();
    }
    let kind = match (whole(o, "AIDeformStyle")??, on_grid) {
        (1, false) => warp(o)?,
        (1, true) | (2, false) => {
            let (rows, cols, pts) = upright(shape?)?;
            let (points, handles) = pts.into_iter().unzip();
            EnvelopeKind::Mesh { rows, cols, points, handles }
        }
        (3, false) => {
            let (rows, cols, pts) = upright(shape?)?;
            // The outline runs clockwise from the top left corner, one segment per grid edge.
            let corners = [0, cols, cols.checked_add(rows)?, cols.checked_mul(2)?.checked_add(rows)?];
            EnvelopeKind::TopObject { path: outline(rows, cols, &pts)?, corners: Some(corners) }
        }
        _ => return None,
    };
    Some(NodeKind::Envelope { content, kind: Box::new(kind), fidelity, editing, options, frame: Box::default() })
}

/// What the import's documents hold that art refers to: the patterns and image blobs.
pub(super) struct Shared<'a> {
    pub(super) patterns: &'a [PatternDef],
    pub(super) images: &'a BTreeMap<String, ImageBlob>,
}

/// A document of `node` alone, on a layer with id `layer`, with the patterns and images it shows.
fn alone(node: &Node, layer: NodeId, shared: &Shared<'_>) -> Document {
    let mut doc = Document::new(1.0, 1.0);
    let mut l = Node::layer(layer, "", LayerColor::Preset(0));
    if let Some(c) = l.children_mut() {
        c.push(Arc::new(node.clone()));
    }
    doc.layers = vec![Arc::new(l)];
    doc.patterns = shared.patterns.to_vec();
    let mut keys = vec![];
    doc.visit_images(|_, im| keys.push(im.key.clone()));
    for k in keys {
        if let Some(blob) = shared.images.get(&k) {
            doc.images.insert(k, blob.clone());
        }
    }
    doc
}

/// How many pixels long the lengths that make a stroke what it is ([`WeighedStroke::least`]) must be
/// where it is compared with its drawn look: VectorCraft's own limit. In a thinner line or a finer
/// dash pattern, widths or dashes unlike the look's differ too little to tell apart.
const MIN_WIDTH_PIXELS: f64 = 2.0;

/// The variable-width stroke of an object compared with its drawn look, or the stroke of type with
/// dashes aligned to corners: the differences are weighed against the pixels where it shows, so the
/// object's other paints, over it or under it, don't hide widths or dashes unlike the look's. A group
/// with drawn looks put back in it is weighed against those looks the same way
/// (`read::member_looks`): then they are what `with` has and `without` doesn't paint, under the
/// group's effects, and `least` is infinite.
pub(super) struct WeighedStroke {
    /// The object, shown, with its fills and strokes and only the effects of its own that reshape it,
    /// so that the stroke is where they draw it, this stroke without arrowheads and at half its
    /// opacity, so that one too faint for its edges to be compared doesn't show.
    pub(super) with: Node,
    /// The same with this stroke at no opacity.
    pub(super) without: Node,
    /// The shortest length of the stroke that must show: its width where it is widest and, when its
    /// dashes are what is compared, its shortest dash and gap ([`shortest_dash`]).
    pub(super) least: f64,
}

impl WeighedStroke {
    /// Item `at` of `appearance`, a stroke, on `object`, or `None` when `least`, scaled as the
    /// Transforms of the stroke and of `appearance` scale it, would not show even with nothing past
    /// the object in the comparison ([`Self::shows_at`]).
    pub(super) fn new(object: &Node, appearance: &Appearance, at: usize, least: f64) -> Option<Self> {
        let AppearanceItem::Stroke(stroke) = appearance.items.get(at)? else { return None };
        let least = least * strokes_scale(stroke.effects.iter().chain(&appearance.effects));
        // Effects that reshape the object stay: one that makes it smaller leaves fewer pixels to weigh
        // the differences against. A glow or shadow doesn't: its pixels aren't the stroke's. Without
        // the raster effects, the Transform effects keep the reference points they have with them.
        let mut pinned = object.clone();
        pinned.appearance = appearance.clone().into();
        vectorcraft_effects::pin_transforms(&mut pinned);
        let effects: Vec<Effect> = pinned.appearance.effects.iter().filter(|e| vectorcraft_effects::is_geometry(&e.id)).cloned().collect();
        // Its arrowheads don't take its widths or dashes. At half its opacity, it shows only where
        // the comparison also tells a pixel it half covers from one it leaves. At none it is still
        // there for an effect that outlines the object's stroke, which gives the other paints one
        // shape with and without it.
        let painted = |share: f32| {
            let mut appearance = Appearance { effects: effects.clone(), ..appearance.clone() };
            if let Some(AppearanceItem::Stroke(s)) = appearance.items.get_mut(at) {
                (s.start_arrow, s.end_arrow) = (None, None);
                s.opacity *= share;
            }
            let mut node = object.clone();
            node.appearance = appearance.into();
            (node.visible, node.opacity, node.blend) = (true, 1.0, BlendMode::Normal);
            node
        };
        let stroke = Self { with: painted(0.5), without: painted(0.0), least };
        let scale = compare_scale(stroke.with.visual_bounds()?);
        stroke.shows_at(scale).then_some(stroke)
    }

    /// Do its lengths show at `scale` ([`MIN_WIDTH_PIXELS`])?
    fn shows_at(&self, scale: f64) -> bool {
        self.least * scale >= MIN_WIDTH_PIXELS
    }

    /// The pixels where it shows over `region` at `scale`: those it changes.
    fn shown(&self, layer: NodeId, shared: &Shared<'_>, region: Rect, scale: f64) -> usize {
        differing(&alone(&self.with, layer, shared), &alone(&self.without, layer, shared), region, scale).map_or(0, |(any, ..)| any)
    }
}

/// The shortest dash or gap that `s`, a stroke with dashes, draws before they are fitted to corners.
/// Round and projecting caps make each dash longer by the stroke's width and each gap shorter by it.
/// A dash or gap they leave no length draws nothing and doesn't count.
fn shortest_dash(s: &StrokeLayer) -> f64 {
    let Some(dash) = &s.dash else { return f64::INFINITY };
    let caps = if s.cap == LineCap::Butt { 0.0 } else { s.width };
    let odd = dash.pattern.len() % 2 == 1;
    let each = |(i, v): (usize, &f64)| {
        // An odd pattern repeats with its dashes and gaps swapped.
        let on = (odd || i % 2 == 0).then_some(v + caps);
        let off = (odd || i % 2 == 1).then_some(v - caps);
        [on, off]
    };
    dash.pattern.iter().enumerate().flat_map(each).flatten().filter(|v| *v > 0.0).fold(f64::INFINITY, f64::min)
}

/// The one shown stroke of `appearance` with dashes aligned to corners and path ends, on type `text`
/// under the effects of the whole object that move or reshape it, for [`warped_alike`]. `None` when
/// there is none or more than one, or when it is too fine to compare ([`WeighedStroke::new`]).
fn dashed_stroke(text: &Node, appearance: &Appearance) -> Option<WeighedStroke> {
    let mut aligned = appearance.items.iter().enumerate().filter_map(|(i, item)| match item {
        AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed()) => {
            Some((i, s))
        }
        _ => None,
    });
    let (Some((at, s)), None) = (aligned.next(), aligned.next()) else { return None };
    let width = s.width * s.profile.as_ref().map_or(1.0, |p| p.widest());
    WeighedStroke::new(text, appearance, at, width.min(shortest_dash(s)))
}

/// How much the Transforms among `effects`, in order, scale a stroke's width and dashes: the mean
/// scale of each with Scale Strokes & Effects on and, once an Outline Stroke has made them a shape,
/// the smaller scale of each with Transform Objects on. Of the copies one makes, the smallest counts.
fn strokes_scale<'a>(effects: impl IntoIterator<Item = &'a Effect>) -> f64 {
    let (mut scale, mut outlined) = (1.0, false);
    for e in effects.into_iter().filter(|e| e.visible) {
        outlined |= e.id == "path.outlineStroke";
        let objects = e.params["objects"] != false;
        let applies = if outlined { objects } else { e.params["strokes"] == true };
        if e.id != "distort.transform" || !applies {
            continue;
        }
        let of = |key: &str| (e.params[key].as_f64().unwrap_or(100.0) / 100.0).abs();
        let (h, v) = (of("scaleH"), of("scaleV"));
        let once = if outlined { h.min(v) } else { (h * v).sqrt() };
        // Transform Objects off makes no copies.
        scale *= match e.params["copies"].as_i64().filter(|_| objects).unwrap_or(0).clamp(0, 1000) as i32 {
            0 => once,
            copies => once.powi(copies).min(1.0),
        };
    }
    scale
}

/// How `live` and `drawn`, drawn over `region` at `scale`, differ: the pixels that differ in
/// lightness or colour, seen on white or on black (each is drawn on its own: white art shows only on
/// black), those whose neighbours all differ too (where one draws something the other doesn't, not
/// an edge drawn a little apart), and the pixels either inks. `None` when they can't be drawn.
fn differing(live: &Document, drawn: &Document, region: Rect, scale: f64) -> Option<(usize, usize, usize)> {
    let (x, y) = (rendered(live, region, scale)?, rendered(drawn, region, scale)?);
    if x.width != y.width || x.height != y.height {
        return None;
    }
    let (w, h) = (x.width as usize, x.height as usize);
    let (xs, ys) = (x.pixels.as_chunks::<4>().0, y.pixels.as_chunks::<4>().0);
    let differs: Vec<bool> = xs.iter().zip(ys).map(|(p, q)| looks_apart(p, q)).collect();
    let inked = xs.iter().zip(ys).filter(|(p, q)| p[3] > 8 || q[3] > 8).count();
    let at = |i: usize, j: usize| differs.get(j * w + i).copied().unwrap_or(false);
    let any = differs.iter().filter(|d| **d).count();
    let solid = (1..h.saturating_sub(1))
        .flat_map(|j| (1..w.saturating_sub(1)).map(move |i| (i, j)))
        .filter(|&(i, j)| (j - 1..=j + 1).all(|n| (i - 1..=i + 1).all(|m| at(m, n))))
        .count();
    Some((any, solid, inked))
}

/// `doc` drawn over `region` at `scale` to compare it, `None` when it can't be drawn.
fn rendered(doc: &Document, region: Rect, scale: f64) -> Option<Rendered> {
    // Keep the same sampling as the page check: the drawn envelope may represent an
    // editable mask as an ordinary image with alpha.
    let opts = vectorcraft_render::RenderOptions { skip_templates: true, hard_image_masks: false, ..Default::default() };
    let drawn = vectorcraft_render::Renderer::new().render_region_with(doc, region, scale, &opts);
    (drawn.width > 0 && drawn.height > 0).then_some(drawn)
}

/// Do two pixels differ in lightness or colour, seen on white or on black?
fn looks_apart(p: &[u8; 4], q: &[u8; 4]) -> bool {
    differ(p, q) || differ_in_colour(p, q) || differ_on_black(p, q)
}

/// The differences from their drawn art that the live envelopes, the warped type and, in opacity masks,
/// the type with dashes aligned to corners and the objects checked against their drawn looks
/// ([`WarpedType::masked`]) of one import may add up to on each page the art may be
/// compared with, as shares of that page drawn as the page check draws it: half of what that check
/// allows ([`MAX_DIFFERENCE`], [`MAX_SOLID_DIFFERENCE`]), so they never make the file open from its PDF
/// part instead. Each page has its own share.
#[derive(Debug, Default)]
pub(crate) struct Spent {
    /// Each page with the shares of it spent so far: of pixels that differ at all, and of those
    /// whose neighbors all differ too.
    pub(super) pages: Vec<(Rect, f64, f64)>,
    /// How many comparisons with pages have been made ([`MAX_PAGE_COMPARISONS`]).
    pub(super) compared: usize,
}

impl Spent {
    /// The shares of `page` spent so far.
    pub(super) fn on(&self, page: Rect) -> (f64, f64) {
        self.pages.iter().find(|(p, ..)| *p == page).map_or((0.0, 0.0), |&(_, any, solid)| (any, solid))
    }

    /// Set the shares of `page` spent so far.
    fn set(&mut self, page: Rect, any: f64, solid: f64) {
        match self.pages.iter_mut().find(|(p, ..)| *p == page) {
            Some(spent) => *spent = (page, any, solid),
            None => self.pages.push((page, any, solid)),
        }
    }
}

/// A text object read with a Warp.
#[derive(Debug)]
pub(super) struct WarpedLook {
    /// The id of its slot.
    pub(super) slot: NodeId,
    /// The drawn art its style's look saved.
    pub(super) look: Node,
    /// That art's box, when the comparisons with the page leave it out ([`super::Structure::restyled`]).
    pub(super) left_out: Option<Rect>,
}

/// A text object whose style has a stroke with dashes aligned to corners and path ends. It is in the
/// document as plain type over its drawn look until it is laid out ([`WarpedType::settle_dashed`]).
#[derive(Debug)]
pub(super) struct DashedLook {
    /// The id of its slot.
    pub(super) slot: NodeId,
    /// The id of its drawn look, which stays where the type doesn't draw as it.
    pub(super) look: NodeId,
    /// Whether the look drew the characters as type of its own, which it no longer holds.
    pub(super) characters: bool,
    /// The name of its style.
    pub(super) style: String,
    /// The slot, with the appearance, transparency and graphic style that the type takes.
    pub(super) styled: Arc<Node>,
}

/// What [`WarpedType::settle_dashed`] did.
#[derive(Debug, Default)]
pub(crate) struct DashedSettled {
    /// The text objects that took their style and the place of their look.
    pub(crate) live: Vec<NodeId>,
    /// The slots of those that also took the place of the group that held them and their look alone.
    pub(crate) ungrouped: Vec<NodeId>,
}

/// An envelope of type read with its drawn art: its dictionary, the group on `%_` lines before it
/// and the art in its `AIDeformArtKey` block, as [`live`] takes them (their text slots still
/// empty), the id of its drawn art in the document, and the scale [`live`] takes. Type is laid out
/// after the layers are read, so it waits for that ([`WarpedType::settle_envelopes`]).
#[derive(Debug)]
pub(crate) struct TypedEnvelope {
    pub(super) obj: Obj,
    pub(super) before: Option<Node>,
    pub(super) inner: Vec<Node>,
    pub(super) drawn: NodeId,
    pub(super) scale: f64,
}

/// Why an envelope of type kept its drawn art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypeKept {
    /// Its type is set in a font that isn't available: the fallback font doesn't draw as the file.
    Font,
    /// A text slot of it has no type of its own (none made, or type a look draws, threaded type,
    /// type bound to a visibility variable or a wrap object).
    Type,
    /// Its parts don't make a live envelope, or its drawn art is gone.
    Read,
    /// The import has no check left.
    Budget,
    /// Its live envelope doesn't draw as its drawn art.
    Differs,
    /// A page that the layers, which don't draw as it, were compared with holds it against them
    /// ([`WarpedType::open_alone`]).
    Page,
}

/// What [`WarpedType::settle_envelopes`] did.
#[derive(Debug, Default)]
pub(crate) struct TypedSettled {
    /// How many envelopes of type opened live.
    pub(crate) live: usize,
    /// Why each of the others kept its drawn art.
    pub(crate) kept: Vec<TypeKept>,
    /// Each live envelope's place among the envelopes of type (in the order they were read) and
    /// id, with what takes its place again when the layers with it don't draw as the page: its
    /// hidden type, then its drawn art.
    pub(crate) put_back: Vec<(usize, NodeId, Vec<Node>)>,
    /// Each hidden text object a live envelope's type took the place of, with the id of that type.
    pub(crate) retyped: Retyped,
    /// [`DashedSettled::ungrouped`].
    pub(crate) ungrouped: Vec<NodeId>,
}

/// Hidden text objects, each with the id of the type a live envelope holds in its place.
type Retyped = Vec<(NodeId, NodeId)>;

/// The text objects read with a Warp or with dashes aligned to corners, the envelopes of type and the
/// objects in opacity masks checked against their drawn looks, and what the import has left of the
/// budgets for checks ([`drawn_alike`]). Type is laid out, and what shows is known, after the layers
/// are read, so these wait for that ([`Self::settle_with`], [`Self::settle_dashed`],
/// [`Self::settle_envelopes`], [`Self::settle_masked`]).
#[derive(Debug, Default)]
pub struct WarpedType {
    pub(super) looks: Vec<WarpedLook>,
    pub(super) dashed: Vec<DashedLook>,
    /// How many of [`MAX_DASH_CHECKS`] the layers left for [`Self::dashed`].
    pub(super) dash_checks: usize,
    /// The objects other than type in the art of opacity masks that VectorCraft may draw a little apart
    /// from their drawn looks, by id, each with that look: those with dashes aligned to corners or a
    /// centered width array, those whose Transform makes copies, images with a Warp or Transforms and groups
    /// with drawn looks put back in them. Whether a mask shows, and so whether the page shows the
    /// difference, is known once the layers are read ([`Self::settle_masked`]).
    pub(super) masked: BTreeMap<NodeId, Node>,
    pub(super) envelopes: Vec<TypedEnvelope>,
    pub(super) checks: usize,
    pub(super) spent: Spent,
    /// The pages the art may be compared with, each with its own share of the budget ([`Spent`]).
    pub(super) pages: Vec<Rect>,
    /// Whether those pages draw the layers that show and don't print ([`Self::compared`]). They draw no
    /// template layer ([`super::masked_type::page_draws`]).
    pub(super) non_printing: bool,
    /// [`super::Structure::type_clips`]: type in an envelope's contents clips its clipping group too.
    pub(super) type_clips: HashMap<NodeId, NodeId>,
    /// The envelopes of type that may open live in layers built without a page, by their place
    /// among them ([`Self::open_alone`]): none when `None`.
    pub(super) alone: Option<BTreeSet<usize>>,
}

impl WarpedType {
    /// Are envelopes of type waiting for their type?
    pub(crate) fn has_envelopes(&self) -> bool {
        !self.envelopes.is_empty()
    }

    /// These, for layers `compared` with a page. Layers that aren't leave the envelopes of type
    /// their drawn art and their hidden type, with the note ([`TYPE_DRAWN`]) added to `notes`: a
    /// live envelope opens only where the page chooses it. Unless [`Self::open_alone`] names some:
    /// then they all wait, as with a page, and only those named may stay live. The page draws the layers
    /// that show and don't print where `non_printing`; what is on a layer that it doesn't draw takes none
    /// of its share.
    pub(crate) fn compared(mut self, compared: bool, non_printing: bool, notes: &mut Vec<String>) -> Self {
        self.non_printing = non_printing;
        if !compared && self.alone.is_none() && !std::mem::take(&mut self.envelopes).is_empty() && !notes.iter().any(|n| n == TYPE_DRAWN) {
            notes.push(TYPE_DRAWN.into());
        }
        self
    }

    /// Let the envelopes of type at `places` (among them, in the order they were read) open live in
    /// layers built without a page, where they draw as their drawn art: a page these same layers,
    /// read the same way, were compared with weighed them and didn't hold them against the layers'
    /// difference from it. All the envelopes of type are settled as they were then, in the same
    /// order and with the same checks, so each that opens live draws as it was weighed; then the
    /// others get their drawn art back ([`Self::settle_envelopes`]). `count` is how many envelopes
    /// of type that reading had: a reading with another number of them names none.
    pub(crate) fn open_alone(&mut self, places: &[usize], count: usize) {
        if self.envelopes.len() == count {
            self.alone = Some(places.iter().copied().filter(|i| *i < count).collect());
        }
    }

    /// How many envelopes of type wait for their type.
    pub(crate) fn envelope_count(&self) -> usize {
        self.envelopes.len()
    }

    /// Make each envelope of type live where it draws as its drawn art, its contents' text slots
    /// holding their type: `type_of` gives, for a slot's id, the hidden text object it became in
    /// `doc` and the type the contents take in its place (the slot's visibility and lock are the
    /// type's). The live envelope takes its drawn art's place and the hidden type goes. A warp that
    /// doesn't draw as its drawn art is checked again as a mesh envelope on the grid the file saves
    /// for it ([`live_on_saved_grid`]), which opens in its place where it does: its type stays
    /// editable in that shape, and the warp's style and bend are lost. With Distort Appearance, each
    /// is also checked mapping from its type's glyphs grown by half their strokes' weight
    /// ([`with_strokes`]) and, after all of those, from what its type paints where that is another
    /// box ([`as_painted`]). In Edit Contents, a mesh or top object whose grid draws the type
    /// elsewhere than its drawn art is checked last moved onto that art ([`moved_onto`]). Each
    /// check uses one of the import's checks and, for an envelope that shows, adds to what the page
    /// check allows ([`drawn_alike`]). Elsewhere, and where the type is set in a font that isn't
    /// available, the drawn art and the hidden type stay.
    pub(crate) fn settle_envelopes(&mut self, doc: &mut Document, type_of: impl Fn(&Document, NodeId) -> Option<(NodeId, Node)>) -> TypedSettled {
        let mut settled = TypedSettled::default();
        if self.envelopes.is_empty() {
            return settled;
        }
        let mut shown = BTreeSet::new();
        doc.layers.iter().for_each(|l| collect_shown(l, self.non_printing, &mut shown));
        let envelopes = std::mem::take(&mut self.envelopes);
        let mut waiting = envelopes.len();
        for (place, envelope) in envelopes.into_iter().enumerate() {
            waiting -= 1;
            match self.typed_live(doc, envelope, &type_of, &shown, waiting) {
                Ok((id, put_back, retyped)) => {
                    settled.live += 1;
                    settled.retyped.extend(retyped);
                    settled.put_back.push((place, id, put_back));
                }
                Err(why) => settled.kept.push(why),
            }
        }
        // Built without a page, the envelopes [`Self::open_alone`] doesn't name get their drawn art
        // and hidden type back. One inside another that got its own back went with that art.
        if let Some(free) = &self.alone {
            let (stay, back): (Vec<_>, Vec<_>) = std::mem::take(&mut settled.put_back).into_iter().partition(|(place, ..)| free.contains(place));
            for (_, id, nodes) in back {
                if doc.insert_beside(vec![(id, nodes)], true).is_ok() || doc.node(id).is_none() {
                    settled.live = settled.live.saturating_sub(1);
                    settled.kept.push(TypeKept::Page);
                }
            }
            settled.put_back = stay;
        }
        settled
    }

    /// [`Self::settle_envelopes`] for `envelope`, the shown objects of `doc` being `shown` and
    /// `waiting` envelopes of type still to come: the live envelope's id and what takes its place
    /// again, with each hidden text object's id and the id of the type the live envelope holds in
    /// its place, or why its drawn art stays.
    fn typed_live(
        &mut self,
        doc: &mut Document,
        envelope: TypedEnvelope,
        type_of: &impl Fn(&Document, NodeId) -> Option<(NodeId, Node)>,
        shown: &BTreeSet<NodeId>,
        waiting: usize,
    ) -> Result<(NodeId, Vec<Node>, Retyped), TypeKept> {
        let TypedEnvelope { obj, mut before, mut inner, drawn, scale } = envelope;
        let art = doc.node(drawn).cloned().ok_or(TypeKept::Read)?;
        // The text slots in the contents, in the order the reader put their hidden copies in.
        let mut slots = vec![];
        before.iter().chain(&inner).for_each(|n| text_slots_in(n, &mut slots));
        if slots.is_empty() {
            return Err(TypeKept::Type);
        }
        let db = vectorcraft_text::FontDb::global();
        let (mut texts, mut hidden) = (HashMap::new(), vec![]);
        for (slot, look) in slots {
            let (id, mut text) = type_of(doc, slot).filter(|_| !look).ok_or(TypeKept::Type)?;
            let NodeKind::Text(t) = &text.kind else { return Err(TypeKept::Type) };
            if t.runs.iter().any(|r| r.style.font_family.is_empty() || !db.has_family(&r.style.font_family)) {
                return Err(TypeKept::Font);
            }
            text.id = doc.alloc_id();
            hidden.push((id, text.id));
            texts.insert(slot, text);
        }
        let typed = |slot: NodeId| texts.get(&slot).map(|t| t.id);
        for n in before.iter_mut().chain(inner.iter_mut()) {
            put_type(n, &texts);
            super::clip_by_type(n, &self.type_clips, &typed, &mut |_| ());
        }
        // A warp that VectorCraft's own warp doesn't draw as its drawn art may still draw as the
        // grid the file saves for it: then it opens as a mesh envelope on that grid.
        let on_grid = if is_warp(&obj) { live_on_saved_grid(&obj, before.clone(), inner.clone(), scale) } else { None };
        // With Distort Appearance, a file's envelope may map its type from its glyphs grown by half
        // their strokes' weight or from the glyphs alone, and for type the size the file saves for
        // that box is often out of date (not the size of the type there now): each is checked.
        // After all of those, each is checked mapping from what its type paints, where that box is
        // another: it is measured only when such a check comes and one is left.
        let kinds: Vec<NodeKind> = live(&obj, before, inner, scale).into_iter().chain(on_grid).collect();
        if kinds.is_empty() {
            return Err(TypeKept::Read);
        }
        let mut ways: Vec<Way> = kinds.iter().flat_map(|k| std::iter::once(Way::As(k.clone())).chain(with_strokes(k).map(Way::As))).collect();
        ways.extend(kinds.into_iter().map(Way::Painted));
        // What the type paints, measured once: the kinds share their contents.
        let mut painted: Option<Option<Painted>> = None;
        let (id, layer) = (doc.alloc_id(), doc.alloc_id());
        let mut plain = art.clone();
        (plain.visible, plain.opacity) = (true, 1.0);
        let pages: Vec<Rect> = if shown.contains(&drawn) { self.pages.clone() } else { vec![] };
        let mut alike = None;
        // In Edit Contents, a grid that draws the type elsewhere than its drawn art is tried again
        // moved onto that art ([`moved_onto`]), after every other way.
        let (mut tries, mut moved, mut again, mut i) = (ways.into_iter(), vec![], false, 0);
        loop {
            let Some(way) = tries.next() else {
                if again || moved.is_empty() {
                    break;
                }
                (tries, again) = (std::mem::take(&mut moved).into_iter(), true);
                continue;
            };
            // A second try is only made while more checks are left than there are envelopes of
            // type and warped text objects still to come (some of which may need none): one
            // envelope's tries don't use up the checks of the others.
            if self.checks == 0 || (i > 0 && self.checks <= waiting + self.looks.len()) {
                return Err(TypeKept::Budget);
            }
            let kind = match way {
                Way::As(kind) => kind,
                Way::Painted(base) => match painted.get_or_insert_with(|| painted_of(&base)).as_ref().and_then(|p| as_painted(&base, p)) {
                    Some(kind) => kind,
                    None => continue,
                },
            };
            self.checks -= 1;
            i += 1;
            let mut envelope = art.clone();
            (envelope.id, envelope.kind) = (id, kind);
            let shared = Shared { patterns: &doc.patterns, images: &doc.images };
            let mut live_one = envelope.clone();
            (live_one.visible, live_one.opacity) = (true, 1.0);
            if drawn_alike(&live_one, &plain, layer, &shared, &pages, &mut self.spent) {
                alike = Some(envelope);
                break;
            }
            if !again && let Some(kind) = moved_onto(&live_one, &plain) {
                moved.push(Way::As(kind));
            }
        }
        let envelope = alike.ok_or(TypeKept::Differs)?;
        if doc.node(drawn).is_none() {
            return Err(TypeKept::Read);
        }
        // The type is the envelope's now: its hidden copy goes, kept for when the drawn art comes back.
        let mut put_back: Vec<Node> = hidden.iter().filter_map(|(id, _)| doc.remove(*id).ok()).map(Arc::unwrap_or_clone).collect();
        let id = envelope.id;
        let Some(slot) = doc.node_mut(drawn) else { return Err(TypeKept::Read) };
        *slot = envelope;
        put_back.push(art);
        Ok((id, put_back, hidden))
    }

    /// Give each text object of [`Self::dashed`] its style in `doc`, in place of its drawn look, where
    /// it draws as that look does with the type's own characters: `made` gives the text object a slot
    /// became, and `grouped` the group that holds a slot's type and its look. A frame in `threaded`
    /// keeps its look, since the frames of a thread share one story, and so does type past the last
    /// check. The box of a look that showed is left out of the comparisons with the page (`restyled`).
    /// Type in the art of opacity masks is settled the same way, in the order it was read among the
    /// rest and with the same checks: that in the masks of `doc`'s layers, and that in the masks of the
    /// art kept `aside` (each with how deep it would be). Its look's box stays in the comparisons with
    /// the page, which shows the masked object there, so the differences of type whose mask shows count
    /// against the share of the budget of each page it is on, as warped type's do
    /// ([`Self::settle_with`]). What takes a look's place nests no deeper.
    pub(crate) fn settle_dashed(
        &mut self,
        doc: &mut Document,
        aside: &mut [(usize, &mut Node)],
        made: impl Fn(NodeId) -> Option<NodeId>,
        grouped: &HashMap<NodeId, NodeId>,
        threaded: &BTreeSet<NodeId>,
        restyled: &mut Vec<Rect>,
    ) -> DashedSettled {
        let mut settled = DashedSettled::default();
        let made = |slot| made(slot).filter(|id| !threaded.contains(id));
        let dashed: Vec<(NodeId, DashedLook)> = std::mem::take(&mut self.dashed).into_iter().filter_map(|one| Some((made(one.slot)?, one))).collect();
        if dashed.is_empty() {
            return settled;
        }
        let mut shown = BTreeSet::new();
        doc.layers.iter().for_each(|l| collect_shown(l, self.non_printing, &mut shown));
        // What isn't among the layers' objects is in masks, and so are its look and the group of both.
        let on_layers = doc.index_paths(dashed.iter().map(|(id, _)| *id));
        let elsewhere: HashSet<NodeId> = dashed
            .iter()
            .filter(|(id, _)| !on_layers.contains_key(id))
            .flat_map(|(id, one)| [Some(*id), Some(one.look), grouped.get(&one.slot).copied()])
            .flatten()
            .collect();
        let mut masked = if elsewhere.is_empty() { HashMap::new() } else { objects_in_masks(&doc.layers, aside, &elsewhere, self.non_printing) };
        let (mut live_in_masks, mut gone) = (HashMap::new(), HashSet::new());
        for (id, one) in dashed {
            if self.dash_checks == 0 {
                break;
            }
            let in_mask = elsewhere.contains(&id);
            let mut find = |id| if in_mask { masked.remove(&id) } else { on_layer(doc, id, &shown) };
            let (Some(text), Some(look)) = (find(id), find(one.look)) else { continue };
            if !self.draws_dashed(doc, &one, &text, &look, in_mask && text.shown) {
                continue;
            }
            let group = grouped.get(&one.slot).copied().filter(|g| text.place.is_some_and(|(holder, _)| holder == *g));
            if in_mask {
                let mut live = text.node;
                take_dashes(&mut live, &one);
                // The type and its look are next to each other, and all that a group of two holds.
                let group = group.and_then(|g| masked.get(&g)).filter(|g| g.can_go && g.node.children().is_some_and(|c| c.len() == 2));
                if let Some(alone) = group.and_then(|g| without_group(&g.node, &live)) {
                    live_in_masks.extend(group.map(|g| (g.node.id, alone)));
                    settled.ungrouped.push(one.slot);
                } else {
                    live_in_masks.insert(id, live);
                    gone.insert(one.look);
                }
                settled.live.push(id);
                continue;
            }
            let Ok(drawn) = doc.remove(one.look) else { continue };
            if look.shown && text.shown {
                restyled.extend(drawn.visual_bounds().and_then(|b| clipped_box(doc, id, b)));
            }
            let Some(text) = doc.node_mut(id) else { continue };
            take_dashes(text, &one);
            if group.is_some_and(|g| ungroup(doc, g, id)) {
                settled.ungrouped.push(one.slot);
            }
            settled.live.push(id);
        }
        replace_in_masks(&mut doc.layers, aside, live_in_masks, gone);
        settled
    }

    /// Does the text object `text`, directly over its drawn look in a layer or a group that the look can
    /// leave ([`can_go`]), draw under its style as its look `dashed`, `look`, does, with its characters
    /// where the look drew them? Takes one of the import's checks when they are drawn. The differences
    /// count against the share of the budget of each page the type is on when it `counts`.
    fn draws_dashed(&mut self, doc: &mut Document, dashed: &DashedLook, text: &InMask, look: &InMask, counts: bool) -> bool {
        let (Some((holder, at)), Some((look_holder, look_at))) = (text.place, look.place) else { return false };
        if holder != look_holder || look_at + 1 != at || !look.can_go {
            return false;
        }
        let (text, look) = (&text.node, &look.node);
        // The page's own type can come in with fills, strokes or effects.
        if !matches!(text.kind, NodeKind::Text(_)) || !text.appearance.items.is_empty() || !text.appearance.effects.is_empty() {
            return false;
        }
        // It can also keep transparency of its own, which the look, drawn apart from it, doesn't have.
        let transparency = |n: &Node| (n.opacity, n.blend, n.isolate, n.knockout_shape);
        if transparency(text) != transparency(look) {
            return false;
        }
        let (mut plain, mut look) = (text.clone(), look.clone());
        // The type's opacity mask is the live type's too, so neither is drawn with it.
        if plain.extras().mask.is_some() {
            (plain.extras_mut().mask, look.extras_mut().mask) = (None, None);
        }
        // What a hidden look holds is shown already.
        for n in [&mut plain, &mut look] {
            (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
        }
        let Some(stroke) = dashed_stroke(&plain, &dashed.styled.appearance) else { return false };
        self.dash_checks = self.dash_checks.saturating_sub(1);
        #[cfg(test)]
        DASH_CHECKS_MADE.set(DASH_CHECKS_MADE.get() + 1);
        let mut live = plain.clone();
        live.appearance = dashed.styled.appearance.clone();
        let layer = doc.alloc_id();
        let drawn = if dashed.characters {
            // The style paints all of its fills and strokes over the characters, or all under them.
            let mut art = [Arc::new(plain), Arc::new(look)];
            if dashed.styled.appearance.contents_at() > 0 {
                art.reverse();
            }
            Node::group(doc.alloc_id(), art.to_vec())
        } else {
            look
        };
        let shared = Shared { patterns: &doc.patterns, images: &doc.images };
        warped_alike(&live, &drawn, Some(&stroke), layer, &shared, if counts { &self.pages } else { &[] }, &mut self.spent)
    }

    /// Replace each warped text object of `doc` that doesn't draw as its saved look (or that the
    /// budget has no check left for) with that look: `made` gives the text object a slot became, and
    /// the object that is all the slot became, that text object or a group of its painted frame and
    /// it. The look draws the frame too, so it is compared with the group and takes the group's
    /// place, except where the text object in the group has an opacity mask of its own, which doesn't
    /// mask the frame: there the look takes the place of the text object alone. The file writes the
    /// opacity mask of what the look replaces on that and not on the look, so the two are compared
    /// without it, and a look without a mask, on it or in it, takes it with the place. A text object in
    /// `threaded` stays type, since the frames of a thread share one story. A replaced object's box
    /// goes back into the comparisons with the page (out of `restyled`), and only what `doc` shows
    /// counts against the share of the budget of each page it is on. Text objects in the art of
    /// opacity masks are settled the same way, in the order they were read among the others and within
    /// the same budget: those in the masks of `doc`'s layers, and those in the masks of the art kept
    /// `aside`, which can take its place in `doc` again (each with how deep it would be). There a look
    /// that would nest past the depth limit, which would take the whole mask out, doesn't take the
    /// type's place, and nowhere does a look take the place of type
    /// that clips its group where it would clip elsewhere than the letters or lose paint there: one
    /// that draws more than the letters, as the type's frame ([`draws_letters_alone`]), or one that is
    /// or holds anything but painted paths and compound paths in plain groups, as an image
    /// ([`clips_as_painted`]), or one that holds an object of [`Self::masked`], whose look can't be compared
    /// with it once its fill and stroke are apart. Returns how many were replaced, and how many stay type for
    /// one of those reasons.
    pub(crate) fn settle_with(
        &mut self,
        doc: &mut Document,
        aside: &mut [(usize, &mut Node)],
        made: impl Fn(NodeId) -> Option<(NodeId, NodeId)>,
        threaded: &BTreeSet<NodeId>,
        restyled: &mut Vec<Rect>,
    ) -> (usize, usize) {
        let non_printing = self.non_printing;
        let Self { looks, checks, spent, pages, masked: waiting, .. } = self;
        let looks = std::mem::take(looks);
        let mut shown_ids = BTreeSet::new();
        doc.layers.iter().for_each(|l| collect_shown(l, non_printing, &mut shown_ids));
        let looks: Vec<([NodeId; 2], WarpedLook)> = looks
            .into_iter()
            .filter_map(|w| made(w.slot).filter(|(text, _)| !threaded.contains(text)).map(|(text, whole)| ([text, whole], w)))
            .map(|([text, whole], w)| {
                let own_mask = text != whole && doc.node(text).is_some_and(|n| n.extras().mask.is_some());
                ([text, if own_mask { text } else { whole }], w)
            })
            .collect();
        // What isn't among the layers' objects is in masks.
        let on_layers = doc.index_paths(looks.iter().map(|([_, id], _)| *id));
        let elsewhere: HashSet<NodeId> = looks.iter().map(|([_, id], _)| *id).filter(|id| !on_layers.contains_key(id)).collect();
        let mut masked = if elsewhere.is_empty() { HashMap::new() } else { objects_in_masks(&doc.layers, aside, &elsewhere, non_printing) };
        let mut looks_in_masks = HashMap::new();
        let (mut replaced, mut kept) = (0, 0);
        for ([text, id], WarpedLook { mut look, left_out, .. }) in looks {
            let in_mask = elsewhere.contains(&id);
            let found = if in_mask { masked.remove(&id) } else { on_layer(doc, id, &shown_ids) };
            let Some(InMask { node: whole, shown: shows, depth, clips, .. }) = found else { continue };
            let Some(text) = text_in(&whole, text).filter(|n| warps(&n.appearance)) else { continue };
            // The look would clip its group elsewhere than the letters do, or lose paint there, or have an
            // object taken apart that waits to be compared with its own look.
            let clips_apart = clips && !(draws_letters_alone(text) && clips_as_painted(&look, 0) && !holds_one_of(&look, waiting));
            let name = text.name.clone();
            let mut look_masked = false;
            look.walk(&mut |n| look_masked |= n.extras().mask.is_some());
            let mask = whole.extras().mask.clone().filter(|_| !look_masked);
            let mut alike = false;
            if *checks > 0 {
                *checks -= 1;
                let layer = doc.alloc_id();
                let shared = Shared { patterns: &doc.patterns, images: &doc.images };
                let (mut shown, mut plain) = (whole.clone(), look.clone());
                // The mask would be on either, so what it covers is compared too.
                if mask.is_some() {
                    shown.extras_mut().mask = None;
                }
                (shown.visible, shown.opacity) = (true, 1.0);
                (plain.visible, plain.opacity) = (true, 1.0);
                let on: &[Rect] = if shows { pages } else { &[] };
                alike = warped_alike(&shown, &plain, None, layer, &shared, on, spent);
            }
            if alike {
                continue;
            }
            if mask.is_some() {
                look.extras_mut().mask = mask;
            }
            if clips_apart || in_mask && !fits(&look, depth) {
                kept += 1;
                continue;
            }
            // As the clipping path of its group, the look paints its fills and strokes as the type did.
            if clips {
                fills_and_strokes_apart(&mut look, &mut || doc.alloc_id());
                look.extras_mut().clip_pieces = true;
            }
            (look.id, look.name, look.visible, look.locked) = (id, name, whole.visible, whole.locked);
            if let Some(wrap) = whole.extras().wrap {
                look.extras_mut().wrap = Some(wrap);
            }
            if in_mask {
                looks_in_masks.insert(id, look);
                replaced += 1;
            } else if let Some(n) = doc.node_mut(id) {
                *n = look;
                replaced += 1;
                if let Some(at) = left_out.and_then(|b| restyled.iter().position(|r| *r == b)) {
                    restyled.remove(at);
                }
            }
        }
        replace_in_masks(&mut doc.layers, aside, looks_in_masks, HashSet::new());
        (replaced, kept)
    }

    /// Replace each object of [`Self::masked`] whose differences from its drawn look are more than what
    /// is left of the share of a page it is on, or of the comparisons with pages ([`Spent`],
    /// [`MAX_PAGE_COMPARISONS`]), with that look, the deepest first and those as deep in the order they
    /// were read. They are in the opacity masks of `doc`'s layers and of the art kept `aside` (each with
    /// how deep it would be), whose shown art the comparisons with the page see. An object in a mask that
    /// doesn't show, or that is on a layer the page doesn't draw, takes no share, and one that shows only
    /// in others of them is compared as part of those ([`compared_in_masks`]). One whose place takes no
    /// other object ([`can_go`]), as where it clips the group around it, stays with what it holds, and so
    /// does one whose look would nest past the depth limit; what they differ by counts all the same.
    /// The shadows, glows, feathers and blurs of an image, which its drawn look doesn't hold, are left out of
    /// its comparison and of those of the objects that hold it ([`without_raster_effects`]).
    /// Returns how many were replaced.
    pub(crate) fn settle_masked(&mut self, doc: &mut Document, aside: &mut [(usize, &mut Node)]) -> usize {
        let masked = std::mem::take(&mut self.masked);
        if masked.is_empty() || self.pages.is_empty() {
            return 0;
        }
        let mut found = objects_in_masks(&doc.layers, aside, &masked.keys().copied().collect(), self.non_printing);
        let compared = compared_in_masks(&doc.layers, &masked, self.non_printing);
        let layer = doc.alloc_id();
        let shared = Shared { patterns: &doc.patterns, images: &doc.images };
        let mut looks = HashMap::new();
        // The images with such effects as their drawn looks show them, each with its opacity mask where the look
        // takes that too.
        let mut bare: HashMap<NodeId, Node> = HashMap::new();
        for (id, f) in &found {
            let Some(look) = masked.get(id).filter(|_| matches!(f.node.kind, NodeKind::Image(_))) else { continue };
            if f.node.appearance.effects.iter().any(|e| !vectorcraft_effects::is_geometry(&e.id)) {
                let mut image = without_raster_effects(&f.node, &f.node.appearance);
                if let Some(mask) = mask_for(&f.node, look) {
                    image.extras_mut().mask = Some(mask);
                }
                bare.insert(*id, image);
            }
        }
        // No more objects are drawn than there can be comparisons, those on no page among them.
        let mut checks = MAX_PAGE_COMPARISONS;
        // What an object holds is deeper than it is, and is settled before it.
        let mut order: Vec<(NodeId, Node)> = masked.into_iter().filter(|(id, _)| compared.contains(id)).collect();
        order.sort_by_key(|(id, _)| std::cmp::Reverse(found.get(id).map_or(0, |f| f.depth)));
        for (id, mut look) in order {
            let Some(InMask { node: whole, depth, can_go, .. }) = found.remove(&id) else { continue };
            let shown = bare.get(&id).unwrap_or(&whole).clone();
            let shown = with_looks_in(&shown, &mut bare).unwrap_or(shown);
            // The objects in it that come in as their looks, as they show outside it too, are those looks here.
            let placed = with_looks_in(&shown, &mut looks);
            let (mut live, mut drawn) = (placed.unwrap_or(shown), look.clone());
            // The mask would be on either, so what it covers is compared too.
            if mask_for(&whole, &look).is_some() {
                live.extras_mut().mask = None;
            }
            for n in [&mut live, &mut drawn] {
                (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
            }
            take_place(&mut look, &whole);
            let stays = !can_go || !fits(&look, depth);
            let alike = checks > 0 && alike_on_pages(&live, &drawn, layer, &shared, &self.pages, &mut self.spent, stays);
            checks = checks.saturating_sub(1);
            if !alike && !stays {
                look.id = id;
                looks.insert(id, look);
            }
        }
        let replaced = looks.len();
        replace_in_masks(&mut doc.layers, aside, looks, HashSet::new());
        replaced
    }
}

/// Is `n`, or an object in it or in its opacity masks, one of `masked`?
fn holds_one_of(n: &Node, masked: &BTreeMap<NodeId, Node>) -> bool {
    let mut holds = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| holds |= masked.contains_key(&n.id));
    holds
}

/// The opacity mask of `whole`, which `look`, its drawn look, takes with its place unless it has masks.
pub(super) fn mask_for(whole: &Node, look: &Node) -> Option<Box<OpacityMask>> {
    let mut masked = false;
    look.walk(&mut |n| masked |= n.extras().mask.is_some());
    whole.extras().mask.clone().filter(|_| !masked)
}

/// `look`, the drawn look of `whole`, takes its place: its name, visibility, lock, transparency, text
/// wrap, attributes, perspective plane and opacity mask ([`mask_for`]). The look keeps its own id.
pub(super) fn take_place(look: &mut Node, whole: &Node) {
    if let Some(mask) = mask_for(whole, look) {
        look.extras_mut().mask = Some(mask);
    }
    look.name = whole.name.clone().or(look.name.take());
    (look.visible, look.locked, look.opacity, look.blend) = (whole.visible, whole.locked, whole.opacity, whole.blend);
    (look.isolate, look.knockout, look.knockout_shape) = (whole.isolate, whole.knockout, whole.knockout_shape);
    if let Some(wrap) = whole.extras().wrap {
        look.extras_mut().wrap = Some(wrap);
    }
    super::read::take_attributes(look, whole);
    super::take_plane(look, whole);
}

#[cfg(test)]
impl WarpedType {
    /// [`Self::settle_with`] with no art kept aside and each slot all one text object: how many were
    /// replaced.
    pub(crate) fn settle(
        mut self,
        doc: &mut Document,
        made: impl Fn(NodeId) -> Option<NodeId>,
        threaded: &BTreeSet<NodeId>,
        restyled: &mut Vec<Rect>,
    ) -> usize {
        self.settle_with(doc, &mut [], |slot| made(slot).map(|id| (id, id)), threaded, restyled).0
    }

    /// The text objects of `looks` (slot and saved look) with no check left.
    pub(crate) fn unchecked(looks: Vec<(NodeId, Node)>) -> Self {
        Self { looks: looks.into_iter().map(|(slot, look)| WarpedLook { slot, look, left_out: None }).collect(), ..Default::default() }
    }
}

/// The ids of the text slots in `n` and its groups, in order, each with whether it is a slot of type
/// that a look draws ([`super::is_look_slot`]).
fn text_slots_in(n: &Node, out: &mut Vec<(NodeId, bool)>) {
    let look = super::is_look_slot(n.name.as_deref());
    if look || super::slot_of(n.name.as_deref()).is_some() {
        out.push((n.id, look));
    } else if !matches!(n.kind, NodeKind::Compound { .. }) {
        n.children().into_iter().flatten().for_each(|c| text_slots_in(c, out));
    }
}

/// `n` with each text slot in it or its groups replaced by its type in `texts`, by the slot's id,
/// shown and locked as the slot is.
fn put_type(n: &mut Node, texts: &HashMap<NodeId, Node>) {
    if let Some(text) = texts.get(&n.id) {
        let (visible, locked) = (n.visible, n.locked);
        *n = text.clone();
        (n.visible, n.locked) = (visible, locked);
    } else if !matches!(n.kind, NodeKind::Compound { .. }) {
        n.children_mut().into_iter().flatten().for_each(|c| put_type(Arc::make_mut(c), texts));
    }
}

/// Add to `out` the ids of `n` and what is in it, unless hidden or on a layer that the page doesn't draw
/// ([`page_draws`], `non_printing` as there).
fn collect_shown(n: &Node, non_printing: bool, out: &mut BTreeSet<NodeId>) {
    if page_draws(n, non_printing) {
        out.insert(n.id);
        let non_printing = non_printing_in(n, non_printing);
        n.children().into_iter().flatten().for_each(|c| collect_shown(c, non_printing, out));
    }
}

/// The text object `id` in `n`, itself included.
fn text_in(n: &Node, id: NodeId) -> Option<&Node> {
    if n.id == id {
        return Some(n).filter(|n| matches!(n.kind, NodeKind::Text(_)));
    }
    n.children().into_iter().flatten().find_map(|c| text_in(c, id))
}

/// Does the look of `text` draw the region that `text` clips to and nothing beside it? Not where the type
/// has a painted frame, nor where a fill or a stroke has an effect of its own: type that clips doesn't
/// clip by the shapes those effects draw ([`vectorcraft_effects::clip_region_path`]). Nor where a stroke is
/// one that saved art can draw as filled shapes round the letters: with a brush, a width profile, an
/// alignment to the inside or outside, or dashes aligned to corners. Of the object's own effects only
/// those that change its geometry reshape that region; others, as Crop Marks, draw art beside it, and
/// Outline Stroke and Scribble draw its strokes as shapes round the letters too.
fn draws_letters_alone(text: &Node) -> bool {
    let shaped = |i: &AppearanceItem| match i {
        AppearanceItem::Stroke(s) => {
            s.brush.is_some() || s.profile.is_some() || s.align != StrokeAlign::Center || s.dash.as_ref().is_some_and(|d| d.align_corners)
        }
        AppearanceItem::Fill(_) => false,
    };
    let reshapes = |e: &Effect| vectorcraft_effects::is_geometry(&e.id) && !matches!(e.id.as_str(), "path.outlineStroke" | "stylize.scribble");
    text.type_path_shape().is_none()
        && text.appearance.items.iter().filter(|i| i.visible()).all(|i| !shaped(i) && i.effects().iter().all(|e| !e.visible))
        && text.appearance.effects.iter().filter(|e| e.visible).all(reshapes)
}

/// Puts the fills and the strokes of each path in the groups of `n` on paths of their own, as the pieces
/// of a clipping path are ([`vectorcraft_doc::NodeExtras::clip_pieces`]), the ones painted first below.
/// Fills and strokes that paint nothing go. `new_id` gives an added path its id.
fn fills_and_strokes_apart(n: &mut Node, new_id: &mut dyn FnMut() -> NodeId) {
    let NodeKind::Group { children, .. } = &mut n.kind else { return };
    for mut c in std::mem::take(children) {
        let piece = Arc::make_mut(&mut c);
        if matches!(piece.kind, NodeKind::Group { .. }) {
            fills_and_strokes_apart(piece, new_id);
            children.push(c);
            continue;
        }
        keep_items(piece, |i| i.visible() && !i.paint().is_none());
        let lower = piece.appearance.items.first().is_some_and(AppearanceItem::is_fill);
        let mut upper = piece.clone();
        keep_items(piece, |i| i.is_fill() == lower);
        keep_items(&mut upper, |i| i.is_fill() != lower);
        children.push(c);
        if !upper.appearance.items.is_empty() {
            upper.id = new_id();
            for path in upper.children_mut().into_iter().flatten() {
                Arc::make_mut(path).id = new_id();
            }
            children.push(Arc::new(upper));
        }
    }
}

/// Removes the fills and strokes of `n` that aren't to `keep`.
fn keep_items(n: &mut Node, keep: impl Fn(&AppearanceItem) -> bool) {
    for i in (0..n.appearance.items.len()).rev() {
        if !keep(&n.appearance.items[i]) {
            n.appearance.remove_item(i);
        }
    }
}

/// Does `n`, as a clipping path, clip where it paints and still paint its fills and strokes
/// ([`Node::clip_shapes`], [`Node::clip_paint`])? Each shown object in it has to be a path or a compound
/// path that paints, in groups that don't clip and have no fill or stroke of their own. An image clips by
/// its whole box, a path that paints nothing adds its shape, and an image, a mesh or a clipped group
/// paints nothing as a clipping path.
fn clips_as_painted(n: &Node, depth: usize) -> bool {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()),
        NodeKind::Group { children, clip: false } => {
            depth <= vectorcraft_doc::MAX_DEPTH
                && n.appearance.items.is_empty()
                && children.iter().filter(|c| c.visible).all(|c| clips_as_painted(c, depth + 1))
        }
        _ => false,
    }
}

/// Object `id` of `doc`'s layers as [`objects_in_masks`] gives those in masks, `shown` holding the ids of
/// what shows. How deep it is isn't looked up.
fn on_layer(doc: &Document, id: NodeId, shown: &BTreeSet<NodeId>) -> Option<InMask> {
    let node = doc.node(id)?.clone();
    let holder = doc.position(id).and_then(|(parent, at, _)| Some((doc.node(parent?)?, at)));
    Some(InMask {
        node,
        shown: shown.contains(&id),
        depth: 0,
        place: holder.map(|(p, at)| (p.id, at)),
        clips: holder.is_some_and(|(p, at)| at == 0 && p.clips()),
        can_go: holder.is_some_and(|(p, at)| can_go(p, at)),
    })
}

/// The text object `text` takes the appearance and the graphic style of its style with aligned dashes.
fn take_dashes(text: &mut Node, dashed: &DashedLook) {
    text.appearance = dashed.styled.appearance.clone();
    if let Some(style) = dashed.styled.extras().graphic_style {
        text.extras_mut().graphic_style = Some(style);
    }
}

/// Can the object at `at` in `holder` go, or another take its place, with `holder` staying what it is?
/// In a layer or a group, clipped or not, but not where the object is the path that clips the others, in
/// a compound shape or among objects on a path.
pub(super) fn can_go(holder: &Node, at: usize) -> bool {
    match &holder.kind {
        NodeKind::Layer { .. } => !holder.clips() || at > 0,
        NodeKind::Group { .. } => (!holder.clips() || at > 0) && !holder.is_compound_shape() && holder.extras().objects_on_path.is_none(),
        _ => false,
    }
}

/// What the boxes of the clipping paths round object `id` of `doc` leave of `bounds`, or `None` when
/// they leave nothing.
fn clipped_box(doc: &Document, id: NodeId, bounds: Rect) -> Option<Rect> {
    let (mut inner, mut left) = (id, bounds);
    while let Some((Some(outer), at, _)) = doc.position(inner) {
        let clip = doc.node(outer).filter(|n| at > 0 && n.clips()).and_then(|n| n.children()?.first()?.geometric_bounds());
        left = clip.map_or(left, |c| left.intersect(c));
        inner = outer;
    }
    (left.area() > 0.0).then_some(left)
}

/// Put text object `id` of `doc`, all that `group` holds, in the group's place ([`without_group`]).
/// `false`, with the group kept, when that place takes no other object or the group has more.
fn ungroup(doc: &mut Document, group: NodeId, id: NodeId) -> bool {
    let Some(g) = doc.node(group) else { return false };
    let Some([text]) = g.children().map(Vec::as_slice) else { return false };
    let holder = doc.position(group).and_then(|(parent, at, _)| Some((doc.node(parent?)?, at)));
    if text.id != id || !holder.is_some_and(|(p, at)| can_go(p, at)) {
        return false;
    }
    let Some(text) = without_group(g, text) else { return false };
    doc.insert_beside(vec![(group, vec![text])], true).is_ok()
}

/// `text`, in the group `g` with nothing else to stay there, with the group's transparency, visibility
/// and lock. `None` when the group has more than those. The type keeps its own knockout where the group
/// has none set, and is hidden or locked where either is: the group round a mask's art has no state of
/// its own, and one that has the type's transparency holds type with none.
fn without_group(g: &Node, text: &Node) -> Option<Node> {
    if g.name.is_some() || !g.appearance.items.is_empty() || !g.appearance.effects.is_empty() || g.extras().mask.is_some() {
        return None;
    }
    let mut text = text.clone();
    (text.opacity, text.blend, text.isolate, text.knockout_shape) = (g.opacity, g.blend, g.isolate, g.knockout_shape);
    if g.knockout != Knockout::Neutral {
        text.knockout = g.knockout;
    }
    (text.visible, text.locked) = (text.visible && g.visible, text.locked || g.locked);
    Some(text)
}

/// Does `appearance` have a Warp that shows, on the object or on one of its fills or strokes?
pub(super) fn warps(appearance: &Appearance) -> bool {
    let warp = |e: &Effect| e.visible && e.id.starts_with("warp.");
    appearance.effects.iter().any(warp) || appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(warp))
}

/// Do `live` and `drawn` draw alike? Either neither has any paint ([`paints`]), or few of the
/// pixels either inks differ and fewer still where a whole patch differs, and, on each of `pages`
/// they are on (the pages the art may be compared with), they differ little enough that with the
/// differences `spent` holds for that page the page check still takes the layers' art (they are
/// added to `spent` when they do on every one). Both are drawn on `layer`, a layer id no other node
/// has.
pub(super) fn drawn_alike(live: &Node, drawn: &Node, layer: NodeId, shared: &Shared<'_>, pages: &[Rect], spent: &mut Spent) -> bool {
    alike_within(live, drawn, live.visual_bounds(), None, layer, shared, pages, spent)
}

/// [`drawn_alike`] for type under a Warp, compared over all that its effects draw, which can reach
/// past its own box. The differences of an object with a stroke to weigh them by (`weighed`) are
/// weighed against the pixels where that stroke shows, and it draws alike only where its widths or
/// dashes show.
pub(super) fn warped_alike(
    live: &Node,
    drawn: &Node,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
) -> bool {
    alike_within(live, drawn, effects_reach(live, layer, shared), weighed, layer, shared, pages, spent)
}

/// All that `live` draws, effects included.
fn effects_reach(live: &Node, layer: NodeId, shared: &Shared<'_>) -> Option<Rect> {
    let reach = vectorcraft_render::effect_bounds(&alone(live, layer, shared).symbol_boxes(), live);
    craft_geom::union_opt(live.visual_bounds(), reach)
}

/// [`warped_alike`] for an object whose Transform makes `copies` copies, so that a copy that only
/// one of `live` and `drawn` has is seen, however many there are and however small it is: the pixels
/// that differ are at most half of one object's even share of the inked ones, of what the original
/// inks and of what the last copy adds. Where the last copy adds nothing that shows (it is too small,
/// or under the others), a look without it can't be told apart, so they don't draw alike. Each
/// arrowhead is compared too ([`heads_alike`]), so that a copy without one of them is seen. An object
/// that paints nothing draws as a look that paints nothing.
pub(super) fn copied_alike(live: &Node, drawn: &Node, copies: usize, weighed: Option<&WeighedStroke>, layer: NodeId, shared: &Shared<'_>) -> bool {
    let original = without_transforms(live);
    if !paints(&original, 0) && !paints(drawn, 0) {
        return true;
    }
    if !warped_alike(live, drawn, weighed, layer, shared, &[], &mut Spent::default()) {
        return false;
    }
    let Some(fewer) = with_one_copy_fewer(live) else { return false };
    let Some(region) = compared_region(effects_reach(live, layer, shared), drawn) else { return false };
    let [whole, look, fewer, original] = [live, drawn, &fewer, &original].map(|n| alone(n, layer, shared));
    let differing = |a: &Document, b: &Document| differing(a, b, region, compare_scale(region));
    let (Some((any, _, inked)), Some((added, ..)), Some((_, _, first))) =
        (differing(&whole, &look), differing(&whole, &fewer), differing(&original, &original))
    else {
        return false;
    };
    added > 0
        && any.saturating_mul(2) <= first.min(added)
        && any.saturating_mul(2).saturating_mul(copies.saturating_add(1)) <= inked
        && heads_alike(live, drawn, copies, region, layer, shared)
}

/// The least area, in pixels, of an arrowhead that [`head_alike`] takes as covered by other art where
/// no pixel looks different without it.
const SEEN_HEAD: f64 = 16.0;

/// Do `live`, an object and its `copies` copies, and `drawn` draw each of the object's arrowheads
/// alike over `region`, on every copy? For each arrowhead ([`head_alike`]), the object is drawn twice
/// more without it, as a look without it can have the stroke end where it ends under the arrowhead or
/// at the path's end: [`CopyChecks::take`] limits how often. The members of an object read with a
/// Transform have no effects, and its Transform only moves it when it has strokes, so an arrowhead is
/// at the same place on each copy.
fn heads_alike(live: &Node, drawn: &Node, copies: usize, region: Rect, layer: NodeId, shared: &Shared<'_>) -> bool {
    let scale = compare_scale(region);
    let draw = |n: &Node| rendered(&alone(n, layer, shared), region, scale);
    let (mut both, mut step) = (None, None);
    for (at, short) in (0..arrowheads(live, &live.appearance)).flat_map(|at| [(at, true), (at, false)]) {
        let mut bare = live.clone();
        // Fewer than counted draw: a hidden member's don't.
        let Some(outline) = take_head(&mut bare, &mut { at }, short) else { break };
        // Nor does one on a closed path.
        if outline.elements().is_empty() {
            continue;
        }
        if both.is_none() {
            both = draw(live).zip(draw(drawn));
            step = transform_step(&live.appearance);
        }
        let (Some((live, drawn)), Some(step), Some(bare)) = (&both, step, draw(&bare)) else { return false };
        let place = (Affine::scale(scale) * Affine::translate(-region.origin().to_vec2())).transform_rect_bbox(outline.bounding_box());
        let places = (0..=copies).map(|k| place + step * (scale * k as f64));
        if !head_alike(live, drawn, &bare, places, outline.area().abs() * scale * scale) {
            return false;
        }
    }
    true
}

/// How far the Transform of `appearance` moves each copy from the one before it. `None` when it does
/// more than move them.
fn transform_step(appearance: &Appearance) -> Option<Vec2> {
    let mut effect = appearance.effects.iter().find(|e| e.visible && e.id == "distort.transform")?.clone();
    // Whether patterns move and strokes scale along makes no difference to where a copy is.
    if let Some(p) = effect.params.as_object_mut() {
        p.extend(["patterns", "strokes"].map(|key| (key.into(), false.into())));
    }
    vectorcraft_effects::transform_translation(&effect).map(|(step, _)| step)
}

/// Is an arrowhead that covers `area` pixels, drawn in `live` within each of `places` (in pixels), one
/// for each copy, drawn alike in each of them in `drawn`? `bare` is `live` without it. Of the pixels in
/// a place, those where `drawn` looks different from `live` are at most half of those that look
/// different without the arrowhead. Where none does, it is alike only when it is large enough to be
/// seen ([`SEEN_HEAD`]) and other art covers it: hardly a pixel changes even faintly without it, and
/// `drawn` hardly differs. A smaller or fainter one isn't told from none, so it isn't alike. Where the
/// places of copies overlap, what one arrowhead alone draws can be any part of them: it must be large
/// enough to be seen and no pixel that looks different without it may differ in `drawn`.
fn head_alike(live: &Rendered, drawn: &Rendered, bare: &Rendered, places: impl IntoIterator<Item = Rect>, area: f64) -> bool {
    let (w, h) = (live.width as usize, live.height as usize);
    if [drawn, bare].iter().any(|r| (r.width, r.height) != (live.width, live.height)) {
        return false;
    }
    let pixel = |r: &Rendered, i: usize| r.pixels.as_chunks::<4>().0[i];
    let is_shown = |i: usize| looks_apart(&pixel(live, i), &pixel(bare, i));
    let is_wrong = |i: usize| looks_apart(&pixel(live, i), &pixel(drawn, i));
    let (shown, wrong) = (pixel_sums(w, h, is_shown), pixel_sums(w, h, is_wrong));
    let changed = pixel_sums(w, h, |i| pixel(live, i) != pixel(bare, i));
    let exact = std::cell::LazyCell::new(|| area >= SEEN_HEAD && !(0..w * h).any(|i| is_shown(i) && is_wrong(i)));
    let mut last = None::<Rect>;
    places.into_iter().all(|place| {
        // Each copy is as far from the one before it as any other is.
        if last.replace(place).is_some_and(|last| last.inflate(2.0, 2.0).overlaps(place)) && !*exact {
            return false;
        }
        // The whole pixels that hold the place and one more on each side.
        let [x0, x1] = [place.x0.floor() - 1.0, place.x1.ceil() + 1.0].map(|x| x.clamp(0.0, w as f64) as usize);
        let [y0, y1] = [place.y0.floor() - 1.0, place.y1.ceil() + 1.0].map(|y| y.clamp(0.0, h as f64) as usize);
        let count = |sums: &[u32]| {
            let at = |x: usize, y: usize| sums[y * (w + 1) + x];
            f64::from(at(x1, y1) + at(x0, y0) - at(x0, y1) - at(x1, y0))
        };
        let (shown, wrong) = (count(&shown), count(&wrong));
        if shown > 0.0 { wrong * 2.0 <= shown } else { area >= SEEN_HEAD && wrong * 8.0 <= area && count(&changed) * 2.0 <= area }
    })
}

/// For each corner (x, y) of the pixels of a raster `w` wide and `h` high, row by row, how many of the
/// pixels above and to the left of it `holds` is true for.
fn pixel_sums(w: usize, h: usize, holds: impl Fn(usize) -> bool) -> Vec<u32> {
    let mut sums = vec![0; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0;
        for x in 0..w {
            row += u32::from(holds(y * w + x));
            sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
        }
    }
    sums
}

/// How many arrowheads the strokes of path, compound path or group `n`, painted with `appearance`,
/// have, those of its members included. A compound path's subpaths are painted by its own strokes.
fn arrowheads(n: &Node, appearance: &Appearance) -> usize {
    let own = appearance.items.iter().fold(0usize, |all, i| match i {
        AppearanceItem::Stroke(s) if !s.paint.is_none() => all + usize::from(s.start_arrow.is_some()) + usize::from(s.end_arrow.is_some()),
        _ => all,
    });
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return own;
    }
    n.children().into_iter().flatten().fold(own, |all, c| all.saturating_add(arrowheads(c, &c.appearance)))
}

/// Take off the arrowhead that comes after `at` others among those [`arrowheads`] counts in `n`,
/// without those of hidden members and strokes. Returns what it draws, an empty outline at the end of a
/// closed path, or `None` when there is none; `at` is left less those passed. An arrowhead that draws
/// nothing takes its place, so copies of a path whose stroke has arrowheads stay objects of their own.
/// The stroke ends where it ended under the arrowhead when `short`, else it reaches the path's end.
fn take_head(n: &mut Node, at: &mut usize, short: bool) -> Option<BezPath> {
    if !n.visible {
        return None;
    }
    let kind = &n.kind;
    let line = || match kind {
        NodeKind::Path { path, .. } => path.to_bezpath(),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(PathData::to_bezpath).collect(),
        _ => BezPath::new(),
    };
    for item in &mut n.appearance.items {
        let AppearanceItem::Stroke(s) = item else { continue };
        if !s.visible || s.paint.is_none() {
            continue;
        }
        for start in [true, false] {
            if (if start { &s.start_arrow } else { &s.end_arrow }).is_none() {
                continue;
            }
            if *at > 0 {
                *at -= 1;
                continue;
            }
            let mut alone = s.clone();
            *(if start { &mut alone.end_arrow } else { &mut alone.start_arrow }) = None;
            let head = vectorcraft_doc::arrow::stroke_pieces(&line(), &alone).heads.into_iter().next();
            // A stop is in units of the arrowhead's weight.
            let stop = head.as_ref().filter(|_| short).map_or(0.0, |h| h.inset / s.arrow_weight(!start));
            let empty = CustomArrowhead { name: String::new(), path: PathData::default(), stop: Some(stop) };
            *(if start { &mut s.start_arrow } else { &mut s.end_arrow }) = Some(Arrowhead::Custom(Arc::new(empty)));
            return Some(head.map(|h| h.outline).unwrap_or_default());
        }
    }
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return None;
    }
    n.children_mut().into_iter().flatten().find_map(|c| take_head(Arc::make_mut(c), at, short))
}

/// Does the last copy that the Transform of `object`, an object of `doc`, makes show where an import
/// compares the object with its drawn look ([`copied_alike`], which else keeps the look)? An object
/// that paints nothing has no copy that must. It is drawn with its dash patterns as they are written,
/// as the import draws it and as [`CopyChecks::after_written`] counts it, and what a hidden object
/// holds shows as the import shows it ([`super::read::show_look_members`]). The strokes of an object
/// written live have no arrowheads, so whether those show isn't asked.
pub fn last_copy_shows(object: &Node, doc: &Document) -> bool {
    let mut live = object.clone();
    write_dashes(&mut live);
    super::read::show_look_members(&mut live, &HashMap::new(), &std::collections::HashSet::new());
    (live.visible, live.opacity, live.blend) = (true, 1.0, BlendMode::Normal);
    if !paints(&without_transforms(&live), 0) {
        return true;
    }
    let shared = Shared { patterns: &doc.patterns, images: &doc.images };
    // No object has this id: it only holds the object on a layer.
    let layer = NodeId(u64::MAX);
    let Some(fewer) = with_one_copy_fewer(&live) else { return false };
    let Some(region) = compared_region(effects_reach(&live, layer, &shared), &live) else { return false };
    let [live, fewer] = [&live, &fewer].map(|n| alone(n, layer, &shared));
    differing(&live, &fewer, region, compare_scale(region)).is_some_and(|(added, ..)| added > 0)
}

/// Give the strokes of `n`, and of everything in it, their dash patterns as they are written
/// ([`crate::ai_ops::dash_pattern`]).
fn write_dashes(n: &mut Node) {
    let shorter = |i: &AppearanceItem| {
        let AppearanceItem::Stroke(s) = i else { return None };
        let list = &s.dash.as_ref()?.pattern;
        crate::ai_ops::dash_pattern(list).filter(|short| short.len() < list.len()).map(<[f64]>::to_vec)
    };
    let lists: Vec<Option<Vec<f64>>> = n.appearance.items.iter().map(shorter).collect();
    if lists.iter().any(Option::is_some) {
        let mut appearance = (*n.appearance).clone();
        for (item, list) in appearance.items.iter_mut().zip(lists) {
            if let (AppearanceItem::Stroke(s), Some(list)) = (item, list)
                && let Some(dash) = &mut s.dash
            {
                dash.pattern = list;
            }
        }
        n.appearance = appearance.into();
    }
    for c in n.children_mut().into_iter().flatten() {
        write_dashes(Arc::make_mut(c));
    }
}

/// Is `e` a visible Transform?
fn transforms(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform"
}

/// `live` without the visible Transforms on the whole object.
fn without_transforms(live: &Node) -> Node {
    let mut original = live.clone();
    original.appearance.effects.retain(|e| !transforms(e));
    original
}

/// `live` without the last copy of its last visible Transform that makes any. `None` when none does.
fn with_one_copy_fewer(live: &Node) -> Option<Node> {
    let mut fewer = live.clone();
    fewer.appearance.effects.iter_mut().rev().filter(|e| transforms(e)).find_map(|e| {
        let n = e.params["copies"].as_f64().filter(|n| *n >= 1.0)? as u64;
        // Without copies, a Transform moves the object itself.
        e.visible = n > 1;
        e.params["copies"] = (n - 1).into();
        Some(())
    })?;
    Some(fewer)
}

/// Show every object in container `n`, at any depth.
pub(super) fn show_members(n: &mut Node) {
    for c in n.children_mut().into_iter().flatten() {
        let c = Arc::make_mut(c);
        c.visible = true;
        show_members(c);
    }
}

/// Where an object that draws within `reach` is compared with `drawn`: all that both draw. `None`
/// when either draws nowhere or they reach too far.
fn compared_region(reach: Option<Rect>, drawn: &Node) -> Option<Rect> {
    let region = reach?.union(drawn.visual_bounds()?).inflate(2.0, 2.0);
    let sized = region.is_finite() && region.width() > 0.0 && region.height() > 0.0;
    (sized && region.width().max(region.height()) <= 1e6).then_some(region)
}

/// [`warped_alike`], with `live` measured as `reach`.
#[allow(clippy::too_many_arguments)]
fn alike_within(
    live: &Node,
    drawn: &Node,
    reach: Option<Rect>,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
) -> bool {
    // Neither has any paint (type with no fill and no stroke, its drawn art the outlines unpainted):
    // both draw nothing, so they draw alike and add nothing to what the page check sees. Their
    // shapes aren't compared. Art that paints, however faintly, is compared as before.
    if !paints(live, 0) && !paints(drawn, 0) {
        return true;
    }
    let Some(region) = compared_region(reach, drawn) else { return false };
    let scale = compare_scale(region);
    if weighed.is_some_and(|w| !w.shows_at(scale)) {
        return false;
    }
    let (x, y) = (alone(live, layer, shared), alone(drawn, layer, shared));
    let Some((any, solid, inked)) = differing(&x, &y, region, scale) else { return false };
    let inked = weighed.map_or(inked, |w| w.shown(layer, shared, region, scale));
    if inked == 0 {
        return false;
    }
    let share = |n: usize| n as f64 / inked as f64;
    if share(solid) > MAX_SOLID || share(any) > MAX_ANY {
        return false;
    }
    within_share(&x, &y, region, pages, spent, false)
}

/// Do `live`, an object of a mask that shows, and `drawn`, its drawn look, differ within what `spent`
/// leaves of each of `pages` they are on ([`within_share`])? They were compared more closely when they
/// were read. Both are drawn on `layer`, as [`drawn_alike`] draws them. What an object that `stays`
/// differs by is spent whatever is left.
fn alike_on_pages(live: &Node, drawn: &Node, layer: NodeId, shared: &Shared<'_>, pages: &[Rect], spent: &mut Spent, stays: bool) -> bool {
    if !paints(live, 0) && !paints(drawn, 0) {
        return true;
    }
    let Some(region) = compared_region(effects_reach(live, layer, shared), drawn) else { return false };
    within_share(&alone(live, layer, shared), &alone(drawn, layer, shared), region, pages, spent, stays)
}

/// Do `x` and `y`, which draw in `region`, differ on each of `pages` they are on within what `spent`
/// leaves of its share? What they differ by is added to `spent` when they do on every one. An object that
/// `stays` counts as within the share, which can then be overspent, and so does one that doesn't differ on
/// the page.
fn within_share(x: &Document, y: &Document, region: Rect, pages: &[Rect], spent: &mut Spent, stays: bool) -> bool {
    let mut added = vec![];
    for &page in pages.iter().filter(|p| p.is_finite() && p.width() > 0.0 && p.height() > 0.0) {
        // Only what is on the page counts, drawn as the page check draws it (about 400 pixels along
        // the page's longer side).
        let on_page = region.intersect(page);
        let scale = compare_scale(page);
        if on_page.width() * scale < 1.0 || on_page.height() * scale < 1.0 {
            continue;
        }
        if spent.compared >= MAX_PAGE_COMPARISONS {
            return false;
        }
        spent.compared += 1;
        let Some((any, solid, _)) = differing(x, y, on_page, scale) else { return false };
        if any == 0 {
            continue;
        }
        let pixels = (page.width() * scale * page.height() * scale).max(1.0);
        let (was_any, was_solid) = spent.on(page);
        let (any, solid) = (was_any + any as f64 / pixels, was_solid + solid as f64 / pixels);
        if !stays && (any > MAX_DIFFERENCE / 2.0 || solid > MAX_SOLID_DIFFERENCE / 2.0) {
            return false;
        }
        added.push((page, any, solid));
    }
    for (page, any, solid) in added {
        spent.set(page, any, solid);
    }
    true
}

/// Does `n`, shown, paint anything: a fill or stroke of its own or of its type with a paint, an
/// effect, or an object of another kind than a path, type or container (an image, a mesh, a symbol
/// instance…)? Hidden objects paint nothing. Past `depth` 64 it is taken to paint.
fn paints(n: &Node, depth: usize) -> bool {
    if depth > 64 {
        return true;
    }
    if !n.visible {
        return false;
    }
    if n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) || n.appearance.effects.iter().any(|e| e.visible) {
        return true;
    }
    match &n.kind {
        NodeKind::Path { .. } => false,
        NodeKind::Text(t) => t.runs.iter().any(|r| !r.style.fill.is_none() || !r.style.stroke.is_none()),
        _ => n.children().is_none_or(|c| c.iter().any(|c| paints(c, depth + 1))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{ArrowAlign, CharStyle, Dash, LineJoin, TextObject};

    /// An envelope of `content` with Distort Appearance, on a flat one-patch mesh.
    fn envelope_of(content: Vec<Arc<Node>>) -> NodeKind {
        let points = vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(0.0, 50.0), Point::new(100.0, 50.0)];
        NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::default(),
        }
    }

    /// The bounds margin of the stroked candidate for an envelope of `content`.
    fn stroked_margin(content: Vec<Arc<Node>>) -> Option<[f32; 4]> {
        match with_strokes(&envelope_of(content)) {
            Some(NodeKind::Envelope { options, .. }) => Some(options.bounds_margin),
            _ => None,
        }
    }

    /// A 40 × 40 square at (10, 10) filled black at `opacity`, or with no fill when `None`.
    fn square_node(id: u64, opacity: Option<f32>) -> Node {
        let mut bp = BezPath::new();
        bp.move_to((10.0, 10.0));
        bp.line_to((50.0, 10.0));
        bp.line_to((50.0, 50.0));
        bp.line_to((10.0, 50.0));
        bp.close_path();
        let mut n = Node::new(
            NodeId(id),
            NodeKind::Path { path: PathData::from_bezpath(&bp), rule: Default::default(), live: None, clipping: false, guide: false },
        );
        let mut appearance = (*n.appearance).clone();
        appearance.items.clear();
        if let Some(o) = opacity {
            appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
            n.opacity = o;
        }
        n.appearance = appearance.into();
        n
    }

    /// A Transform's copies take one check and more parts for more copies, a stroke, finer dashes,
    /// larger arrowheads or more members. An object that needs more than is left takes nothing.
    #[test]
    fn copies_take_what_they_paint_from_the_checks() {
        let stroke = || StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let dashed = |entry: f64| {
            let dash = vectorcraft_doc::Dash { pattern: vec![entry, entry], offset: 0.0, align_corners: false };
            StrokeLayer { dash: Some(dash), ..stroke() }
        };
        let headed = |anchors: usize| {
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            (1..anchors).for_each(|i| bp.line_to((4.0 * i as f64 / anchors as f64, (i % 2) as f64)));
            let head = vectorcraft_doc::CustomArrowhead::new("Head".into(), PathData::from_bezpath(&bp));
            StrokeLayer { end_arrow: Some(Arrowhead::Custom(Arc::new(head))), ..stroke() }
        };
        let copying = |copies: u64, stroke: Option<StrokeLayer>| {
            let mut n = square_node(1, Some(1.0));
            let mut appearance = (*n.appearance).clone();
            appearance.items.extend(stroke.map(AppearanceItem::Stroke));
            appearance.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": copies}), visible: true }];
            n.appearance = appearance.into();
            n
        };
        let parts = |n: &Node| {
            let mut checks = CopyChecks::ALL;
            assert!(checks.take(n, &n.appearance), "{n:?}");
            assert_eq!(checks.objects, CopyChecks::ALL.objects - 1);
            CopyChecks::ALL.parts - checks.parts
        };
        let one = parts(&copying(1, None));
        assert!(one > 0);
        assert!(parts(&copying(2, None)) > one);
        let stroked = parts(&copying(1, Some(stroke())));
        assert!(stroked > one);
        assert!(parts(&copying(1, Some(StrokeLayer { align: StrokeAlign::Inside, ..stroke() }))) > stroked);
        let coarse = parts(&copying(1, Some(dashed(4.0))));
        assert!(coarse > stroked);
        assert!(parts(&copying(1, Some(dashed(1.0)))) > coarse);
        let small = parts(&copying(1, Some(headed(10))));
        assert!(small > stroked);
        assert!(parts(&copying(1, Some(headed(1000)))) > small);
        // A group's members paint with their own appearances, under the group's effect.
        let mut group = Node::group(NodeId(5), vec![Arc::new(square_node(2, Some(1.0))), Arc::new(square_node(3, Some(1.0)))]);
        group.appearance = Appearance { effects: copying(1, None).appearance.effects.clone(), ..Appearance::default() }.into();
        assert!(parts(&group) > one);
        // A brushed stroke, which the comparison would draw without its brush, never fits.
        let brushed = StrokeLayer { brush: Some("Brush".into()), ..stroke() };
        for heavy in [copying(1000, Some(dashed(0.08))), copying(1000, Some(headed(4000))), copying(1, Some(brushed))] {
            let mut checks = CopyChecks::ALL;
            assert!(!checks.take(&heavy, &heavy.appearance));
            assert_eq!(checks, CopyChecks::ALL);
        }
        let light = copying(1, None);
        assert!(!CopyChecks::default().take(&light, &light.appearance));
        // An arrowhead is taken once, however many copies there are.
        let headed = copying(3, Some(StrokeLayer { start_arrow: Some(Arrowhead::Triangle), ..headed(10) }));
        for (heads, left) in [(2, Some(0)), (1, None)] {
            let mut checks = CopyChecks { heads, ..CopyChecks::ALL };
            assert_eq!(checks.take(&headed, &headed.appearance).then_some(checks.heads), left, "{heads}");
        }
    }

    /// Each arrowhead is taken off by its number, start before end and member by member. Those of a
    /// hidden member are counted, as a hidden look's object is drawn with its members shown, but not
    /// taken off while it is hidden.
    #[test]
    fn each_arrowhead_is_taken_off_in_turn() {
        let line = |start: bool, end: bool, visible: bool| {
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((10.0, 0.0));
            let [start_arrow, end_arrow] = [start, end].map(|head| head.then_some(Arrowhead::Triangle));
            let stroke = StrokeLayer { start_arrow, end_arrow, arrow_align: ArrowAlign::Tip, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
            let mut n = Node::path(NodeId(2), PathData::from_bezpath(&bp), appearance);
            n.visible = visible;
            Arc::new(n)
        };
        let group = Node::group(NodeId(1), vec![line(true, true, true), line(true, false, false), line(false, true, true)]);
        assert_eq!(arrowheads(&group, &group.appearance), 4);
        // For each member, whether its start and its end draw a head.
        let drawn = |group: &Node| -> Vec<[bool; 2]> {
            let strokes = group.children().into_iter().flatten().filter_map(|c| c.appearance.stroke());
            strokes.map(|s| [&s.start_arrow, &s.end_arrow].map(|head| matches!(head, Some(Arrowhead::Triangle)))).collect()
        };
        for (at, left) in [
            (0, [[false, true], [true, false], [false, true]]),
            (1, [[true, false], [true, false], [false, true]]),
            (2, [[true, true], [true, false], [false, false]]),
        ] {
            for short in [false, true] {
                let mut bare = group.clone();
                let outline = take_head(&mut bare, &mut { at }, short).unwrap();
                // Its tip is on the end it is taken off.
                let off = if at == 0 { outline.bounding_box().x0 } else { outline.bounding_box().x1 - 10.0 };
                assert!(off.abs() < 1e-6, "{at} {short}: {outline:?}");
                assert_eq!(drawn(&bare), left, "{at} {short}");
            }
        }
        assert_eq!(take_head(&mut group.clone(), &mut 3, false), None, "three show");
        // The end of the second member's stroke, whose head is 4 long: at the path's start or halfway
        // along the head.
        for (short, from) in [(false, 0.0), (true, 2.0)] {
            let mut bare = group.clone();
            take_head(&mut bare, &mut 2, short).unwrap();
            let second = &bare.children().unwrap()[1];
            let path = second.path_data().unwrap().to_bezpath();
            let line = vectorcraft_doc::arrow::stroke_pieces(&path, second.appearance.stroke().unwrap()).line.bounding_box();
            assert!((line.x0 - from).abs() < 1e-6 && (line.x1 - 10.0).abs() < 1e-6, "{short}: {line:?}");
        }
    }

    /// A copy drawn without its arrowhead is seen where the look's line ends where the arrowhead has it
    /// end, however much longer than the arrowhead's area the line would be without it.
    #[test]
    fn a_copy_without_a_thin_arrowhead_on_a_shortened_line_is_not_alike() {
        // An 8 pt line, 400 long, whose head is 64 long and 3.2 wide and has the line end at its back.
        let line = |id: u64, y: f64, length: f64, head: bool| {
            let mut shape = BezPath::new();
            shape.move_to((0.0, 0.0));
            shape.line_to((8.0, 0.2));
            shape.line_to((8.0, -0.2));
            shape.close_path();
            let thin = CustomArrowhead::new("Thin".into(), PathData::from_bezpath(&shape)).with_stop(8.0);
            let stroke = StrokeLayer {
                end_arrow: head.then(|| Arrowhead::Custom(Arc::new(thin))),
                arrow_align: ArrowAlign::Tip,
                ..StrokeLayer::new(Paint::solid(Color::BLACK), 8.0)
            };
            let mut bp = BezPath::new();
            bp.move_to((0.0, y));
            bp.line_to((length, y));
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
            Node::path(NodeId(id), PathData::from_bezpath(&bp), appearance)
        };
        let mut live = line(1, 0.0, 400.0, true);
        let params = serde_json::json!({"moveV": 50.0, "copies": 1});
        live.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
        let (patterns, images) = (vec![], BTreeMap::new());
        let shared = Shared { patterns: &patterns, images: &images };
        for (what, copy, alike) in [
            ("with its head", line(2, 50.0, 400.0, true), true),
            ("a shortened line", line(2, 50.0, 336.0, false), false),
            ("a whole line", line(2, 50.0, 400.0, false), false),
        ] {
            let look = Node::group(NodeId(3), vec![Arc::new(copy), Arc::new(line(4, 0.0, 400.0, true))]);
            assert_eq!(copied_alike(&live, &look, 1, None, NodeId(999), &shared), alike, "{what}");
        }
    }

    /// An arrowhead is alike when each copy's is, whatever share of all their pixels one's is.
    #[test]
    fn an_arrowhead_is_alike_when_it_is_on_each_copy() {
        // Columns of a 60 × 10 raster, in black at an alpha.
        let raster = |columns: &[(std::ops::Range<usize>, u8)]| {
            let mut pixels = vec![0; 60 * 10 * 4];
            for (range, alpha) in columns {
                (0..10).flat_map(|y| range.clone().map(move |x| (y * 60 + x) * 4 + 3)).for_each(|i| pixels[i] = *alpha);
            }
            Rendered { width: 60, height: 10, pixels }
        };
        // The original's and one copy's, of which two columns show.
        let places = [0.0, 40.0].map(|x| Rect::new(x, 0.0, x + 10.0, 10.0));
        let (none, whole, part) = (raster(&[]), (0..10, 255), (40..42, 255));
        let both = raster(&[whole.clone(), part.clone()]);
        let alike = |drawn: &Rendered| head_alike(&both, drawn, &none, places, 100.0);
        assert!(alike(&both));
        assert!(!alike(&raster(std::slice::from_ref(&whole))), "missing on the copy");
        assert!(!alike(&raster(std::slice::from_ref(&part))), "missing on the original");
        assert!(alike(&raster(&[whole.clone(), part.clone(), (20..35, 255)])), "much drawn elsewhere");
        // Faint on the copy: told from none only by a few levels.
        let faint = raster(&[whole, (40..50, 20)]);
        assert!(!head_alike(&faint, &faint, &none, places, 100.0));
        // Covered by other art, with a sliver of it that shows through faintly.
        let (cover, sliver) = (raster(&[(0..60, 255)]), raster(&[(0..40, 255), (40..42, 235), (42..60, 255)]));
        assert!(head_alike(&cover, &cover, &sliver, places, 100.0));
        assert!(!head_alike(&cover, &cover, &sliver, places, 10.0), "too small to tell from none");
        assert!(!head_alike(&none, &both, &none, places, 100.0), "drawn by the look alone");
        // Three close copies, each of them over at least half of the next: what one alone draws is a
        // small part of the pixels in its place.
        let close = [0.0, 4.0, 8.0].map(|x| Rect::new(x, 0.0, x + 10.0, 10.0));
        let (all, without) = (raster(&[(0..18, 255)]), raster(&[(0..8, 255), (10..18, 255)]));
        assert!(head_alike(&all, &all, &none, close, 100.0));
        assert!(!head_alike(&all, &without, &none, close, 100.0));
    }

    /// Where copies are doesn't depend on whether patterns and strokes go along with the object, and
    /// copies made with Transform Objects off are all in the same place.
    #[test]
    fn copies_are_a_step_apart_however_patterns_and_strokes_go() {
        let step = |params: serde_json::Value| {
            let effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            transform_step(&Appearance { effects, ..Appearance::default() })
        };
        for on in [false, true] {
            let params =
                |objects: bool| serde_json::json!({"moveH": 3.0, "moveV": 4.0, "copies": 2, "objects": objects, "patterns": on, "strokes": on});
            assert_eq!(step(params(true)), Some(Vec2::new(3.0, 4.0)), "{on}");
            assert_eq!(step(params(false)), Some(Vec2::ZERO), "{on}");
        }
        assert_eq!(step(serde_json::json!({"moveH": 3.0, "rotate": 10.0, "copies": 2})), None);
    }

    /// A copy drawn without one of its arrowheads is seen whether the object's other heads are smaller
    /// or larger, and a head that other art covers doesn't keep copies that draw alike from being alike.
    #[test]
    fn a_copy_without_one_of_its_arrowheads_is_not_alike() {
        // A 4 pt line with a large head and a 2 pt one with a small head, and a box over the latter.
        let line = |id: u64, x: f64, y: f64, width: f64, head: bool| {
            let mut bp = BezPath::new();
            bp.move_to((x, y));
            bp.line_to((x + 400.0, y));
            let stroke = StrokeLayer { end_arrow: head.then_some(Arrowhead::Triangle), ..StrokeLayer::new(Paint::solid(Color::BLACK), width) };
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
            Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&bp), appearance))
        };
        let mut live = Node::group(NodeId(1), vec![line(2, 0.0, 0.0, 4.0, true), line(3, 0.0, 20.0, 2.0, true)]);
        let params = serde_json::json!({"moveV": 50.0, "copies": 1});
        live.appearance =
            Appearance { effects: vec![Effect { id: "distort.transform".into(), params, visible: true }], ..Appearance::default() }.into();
        let look = |large: bool, small: bool| {
            let copy = [line(4, 0.0, 50.0, 4.0, large), line(5, 0.0, 70.0, 2.0, small)];
            Node::group(NodeId(6), copy.into_iter().chain([line(7, 0.0, 0.0, 4.0, true), line(8, 0.0, 20.0, 2.0, true)]).collect())
        };
        let (patterns, images) = (vec![], BTreeMap::new());
        let shared = Shared { patterns: &patterns, images: &images };
        // GUARDS: only the smallest head was compared, so the copy without the large one was alike.
        for (large, small) in [(true, true), (true, false), (false, true)] {
            let alike = copied_alike(&live, &look(large, small), 1, None, NodeId(999), &shared);
            assert_eq!(alike, large && small, "large {large}, small {small}");
        }
        let cover = |id: u64, y: f64| {
            let fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() };
            let square = craft_geom::shapes::rectangle(Rect::new(390.0, y - 10.0, 410.0, y + 10.0));
            Arc::new(Node::path(NodeId(id), square, appearance))
        };
        let mut covered = look(true, true);
        for (n, covers) in [(&mut live, vec![cover(9, 20.0)]), (&mut covered, vec![cover(10, 70.0), cover(11, 20.0)])] {
            n.children_mut().unwrap().extend(covers);
        }
        assert!(copied_alike(&live, &covered, 1, None, NodeId(999), &shared));
    }

    /// Dashes aligned to corners fit their whole pattern at least once between two corners, however
    /// long it is, so a long pattern on many short runs counts for as many entries as it draws.
    #[test]
    fn dashes_aligned_to_corners_count_every_run() {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        (1..900).for_each(|i| bp.line_to((i as f64, (i % 2) as f64)));
        let path = PathData::from_bezpath(&bp);
        let pattern = [10_000.0, 10_000.0];
        assert!(dash_entries(&path, &pattern, true) >= 2 * 899);
        assert!(dash_entries(&path, &pattern, false) < 2 * 899);
        let mut n = square_node(1, None);
        n.kind = NodeKind::Path { path, rule: Default::default(), live: None, clipping: false, guide: false };
        let zigzag = |align_corners: bool| {
            let dash = vectorcraft_doc::Dash { pattern: pattern.to_vec(), offset: 0.0, align_corners };
            let stroke = StrokeLayer { dash: Some(dash), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 1000}), visible: true }];
            Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() }
        };
        for aligned in [false, true] {
            let mut checks = CopyChecks::ALL;
            assert_eq!(checks.take(&n, &zigzag(aligned)), !aligned, "aligned {aligned}");
        }
    }

    /// An object to be written counts its dash list as the file holds it: a list that repeats a
    /// shorter one as the shorter one. A file's own list counts as long as it is.
    #[test]
    fn a_written_dash_list_counts_as_it_is_written() {
        let dashed = |entries: usize| {
            let dash = vectorcraft_doc::Dash { pattern: vec![1.0; entries], offset: 0.0, align_corners: false };
            let stroke = StrokeLayer { dash: Some(dash), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            let mut n = square_node(1, None);
            let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 1}), visible: true }];
            n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() }.into();
            n
        };
        let (short, long) = (dashed(2), dashed(60_000));
        let mut read = CopyChecks::ALL;
        assert!(read.take(&short, &short.appearance));
        // Both are written as one entry, which draws as the short list does.
        assert_eq!(CopyChecks::ALL.after_written(&short), CopyChecks::ALL.after_written(&long));
        assert_eq!(CopyChecks::ALL.after_written(&short), Some(read));
        let mut read = CopyChecks::ALL;
        assert!(read.take(&long, &long.appearance));
        assert!(CopyChecks::ALL.less(read).parts > 60_000);
        // The object is drawn with the list that was counted, in a group too.
        let mut group = Node::group(NodeId(5), vec![Arc::new(long.clone())]);
        write_dashes(&mut group);
        let member = &group.children().unwrap()[0];
        let drawn = |n: &Node| n.appearance.stroke().unwrap().dash.as_ref().unwrap().pattern.clone();
        assert_eq!(drawn(member), [1.0]);
        let mut read = CopyChecks::ALL;
        assert!(read.take(member, &member.appearance));
        assert_eq!(CopyChecks::ALL.after_written(&long), Some(read));
    }

    /// The number of copies is read from a whole or a decimal number, as the effect draws it. A
    /// hidden Transform has none; one with Transform Objects off keeps its number, so that it is
    /// compared with its look. A second Transform copies the copies of the first.
    #[test]
    fn copies_are_those_of_the_visible_transform() {
        let made = |params: serde_json::Value, visible: bool| {
            copies(&Appearance { effects: vec![Effect { id: "distort.transform".into(), params, visible }], ..Appearance::default() })
        };
        assert_eq!(made(serde_json::json!({"copies": 2}), true), 2);
        assert_eq!(made(serde_json::json!({"copies": 2.0}), true), 2);
        assert_eq!(made(serde_json::json!({"copies": 2}), false), 0);
        assert_eq!(made(serde_json::json!({"copies": 2, "objects": false}), true), 2);
        assert_eq!(made(serde_json::json!({}), true), 0);
        let twice = Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2}), visible: true };
        assert_eq!(copies(&Appearance { effects: vec![twice.clone(), twice], ..Appearance::default() }) + 1, 3 * 3);
    }

    /// Copies that shrink or lie almost over each other add little ink, and one of them that the look
    /// doesn't draw still keeps the object from drawing as the look.
    #[test]
    fn a_faint_missing_copy_is_seen() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new() };
        let with = |copies: u64, params: &serde_json::Value| {
            let mut n = square_node(1, Some(1.0));
            let mut params = params.clone();
            params["copies"] = copies.into();
            n.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            n
        };
        let alike = |live: &Node, look: &Node, copies: usize| copied_alike(live, look, copies, None, NodeId(999), &shared);
        for params in [serde_json::json!({"scaleH": 50.0, "scaleV": 50.0, "moveH": 50.0}), serde_json::json!({"moveH": 1.0})] {
            let live = with(3, &params);
            assert!(alike(&live, &live, 3), "{params}");
            assert!(!alike(&live, &with(2, &params), 3), "{params}");
        }
        // A last copy too small to show can't be told from none, so no look draws alike.
        let shrinking = serde_json::json!({"scaleH": 1.0, "scaleV": 1.0, "moveH": 50.0});
        let live = with(3, &shrinking);
        for look in [&live, &with(2, &shrinking)] {
            assert!(!alike(&live, look, 3));
        }
        // So with one copy, which is told apart from the object alone: a larger one under it shows.
        let tiny = with(1, &serde_json::json!({"scaleH": 0.01, "scaleV": 0.01, "moveH": 50.0}));
        for look in [&tiny, &square_node(1, Some(1.0))] {
            assert!(!alike(&tiny, look, 1));
        }
        let larger = with(1, &serde_json::json!({"scaleH": 150.0, "scaleV": 150.0}));
        assert!(alike(&larger, &larger, 1));
        assert!(!alike(&larger, &square_node(1, Some(1.0)), 1));
        // Copies of what paints nothing paint nothing.
        let mut unpainted = with(3, &serde_json::json!({"moveH": 50.0}));
        unpainted.appearance.items.clear();
        assert!(alike(&unpainted, &square_node(2, None), 3));
        assert!(!alike(&unpainted, &square_node(2, Some(1.0)), 3));
    }

    /// Two objects with no paint draw alike; two that paint too faintly to ink a pixel (an alpha of
    /// 8 or less) aren't taken as alike, nor is one with paint against one without.
    #[test]
    fn art_with_no_paint_draws_alike_and_faint_art_is_still_compared() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new() };
        let alike = |a: &Node, b: &Node| drawn_alike(a, b, NodeId(999), &shared, &[], &mut Spent::default());
        let (none, other_none) = (square_node(1, None), square_node(2, None));
        assert!(alike(&none, &other_none));
        let (faint, other_faint) = (square_node(1, Some(0.02)), square_node(2, Some(0.02)));
        assert!(!alike(&faint, &other_faint));
        assert!(!alike(&none, &square_node(2, Some(1.0))));
    }

    /// Each page an object is on takes one of the import's comparisons with pages. With none left,
    /// art on a page keeps its drawn art, and art on no page needs none.
    #[test]
    fn comparisons_with_pages_stop_at_their_limit() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new() };
        let (live, drawn) = (square_node(1, Some(1.0)), square_node(2, Some(1.0)));
        let (page, other) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 60.0, 60.0));
        let mut spent = Spent { compared: MAX_PAGE_COMPARISONS - 2, ..Default::default() };
        assert!(drawn_alike(&live, &drawn, NodeId(999), &shared, &[page, other], &mut spent));
        assert_eq!(spent.compared, MAX_PAGE_COMPARISONS);
        assert!(!drawn_alike(&live, &drawn, NodeId(999), &shared, &[page], &mut spent));
        let off = Rect::new(500.0, 500.0, 600.0, 600.0);
        assert!(drawn_alike(&live, &drawn, NodeId(999), &shared, &[off], &mut spent));
        assert_eq!(spent.compared, MAX_PAGE_COMPARISONS);
    }

    /// "AVA" at 40 points, at (10, 60).
    fn type_node(id: u64, style: CharStyle) -> Node {
        Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "AVA", CharStyle { size: 40.0, ..style }))))
    }

    /// A 4 point stroke with miter joins at a limit of 4.
    fn mitred() -> StrokeLayer {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        (stroke.join, stroke.miter_limit) = (LineJoin::Miter, 4.0);
        stroke
    }

    /// A black type object over its drawn look, and what settles it: its style is a red stroke of 2
    /// points with aligned dashes, over the characters or (`below`) under them, and its look draws that
    /// stroke with `drawn` as its dashes, with the characters as outlines unless `characters` says that
    /// it drew them as type.
    fn dashed_type(below: bool, characters: bool, drawn: Option<Dash>) -> (Document, WarpedType) {
        let mut doc = Document::new(200.0, 100.0);
        let (layer, slot, look) = (doc.layers[0].id, doc.alloc_id(), doc.alloc_id());
        let stroked = |dash: Option<Dash>| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0);
            stroke.dash = dash;
            let mut appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
            appearance.set_contents_at(usize::from(below));
            appearance
        };
        let text = type_node(doc.alloc_id().0, CharStyle::default());
        let mut painted = text.clone();
        painted.appearance = stroked(drawn).into();
        let mut art = vectorcraft_effects::outline_text(&painted).unwrap();
        art.id = look;
        for piece in art.children_mut().unwrap() {
            Arc::make_mut(piece).id = doc.alloc_id();
        }
        let pieces = art.children().unwrap().len();
        assert_eq!(pieces, 2, "the characters and the stroke");
        if characters {
            art.children_mut().unwrap().retain(|c| c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_))));
            assert_eq!(art.children().unwrap().len(), 1);
        }
        let mut styled = Node::group(slot, vec![]);
        styled.appearance = stroked(Some(aligned(vec![6.0, 4.0]))).into();
        doc.insert(Some(layer), 0, art).unwrap();
        doc.insert(Some(layer), 1, text).unwrap();
        let dashed = vec![DashedLook { slot, look, characters, style: String::new(), styled: Arc::new(styled) }];
        (doc, WarpedType { dashed, dash_checks: 1, ..Default::default() })
    }

    /// Dashes of `pattern` aligned to corners and path ends.
    fn aligned(pattern: Vec<f64>) -> Dash {
        Dash { pattern, offset: 0.0, align_corners: true }
    }

    /// Settle the type of [`dashed_type`], its frame threaded or not: how many opened live, the
    /// objects left, each with how many fills and strokes it has, and the boxes left out of the
    /// comparisons with the page.
    fn settled(doc: &mut Document, warped: &mut WarpedType, threaded: bool) -> (usize, Vec<(NodeId, usize)>, usize) {
        let id = doc.layers[0].children().unwrap()[1].id;
        let threaded = threaded.then_some(id).into_iter().collect();
        let mut restyled = vec![];
        let live = warped.settle_dashed(doc, &mut [], |_| Some(id), &HashMap::new(), &threaded, &mut restyled).live.len();
        let left = doc.layers[0].children().unwrap().iter().map(|n| (n.id, n.appearance.items.len())).collect();
        (live, left, restyled.len())
    }

    /// Type with aligned dashes takes its look's place where it draws as that look: with the stroke
    /// over or under the characters, which the look drew as type or as outlines. It takes one check.
    #[test]
    fn type_with_aligned_dashes_takes_the_place_of_a_look_it_draws_as() {
        for (below, characters) in [(false, false), (false, true), (true, false), (true, true)] {
            let (mut doc, mut warped) = dashed_type(below, characters, Some(aligned(vec![6.0, 4.0])));
            let text = doc.layers[0].children().unwrap()[1].id;
            assert_eq!(settled(&mut doc, &mut warped, false), (1, vec![(text, 1)], 1), "{below} {characters}");
            assert_eq!(warped.dash_checks, 0);
        }
    }

    /// The look stays beside plain type where it draws an unbroken stroke, where no check is left,
    /// where the type's frame is threaded and where the type has an opacity that the look doesn't.
    /// Only the first is drawn to compare it.
    #[test]
    fn type_with_aligned_dashes_keeps_a_look_it_does_not_replace() {
        let dashes = || Some(aligned(vec![6.0, 4.0]));
        for (drawn, checks, threaded, opacity, left) in
            [(None, 1, false, 1.0, 0), (dashes(), 0, false, 1.0, 0), (dashes(), 1, true, 1.0, 1), (dashes(), 1, false, 0.3, 1)]
        {
            let (mut doc, mut warped) = dashed_type(false, true, drawn);
            warped.dash_checks = checks;
            let text = doc.layers[0].children().unwrap()[1].id;
            doc.node_mut(text).unwrap().opacity = opacity;
            let kept: Vec<(NodeId, usize)> = doc.layers[0].children().unwrap().iter().map(|n| (n.id, 0)).collect();
            assert_eq!(settled(&mut doc, &mut warped, threaded), (0, kept, 0), "{checks} {threaded} {opacity}");
            assert_eq!(warped.dash_checks, left, "{checks} {threaded} {opacity}");
        }
    }

    /// In a clipped layer, type takes the place of a look over the path that clips, and what that path
    /// shows of the look is left out of the comparisons with the page. A look that is itself what clips
    /// the type stays, without a check.
    #[test]
    fn type_with_aligned_dashes_leaves_a_look_that_clips() {
        for over_path in [true, false] {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let layer = doc.layers[0].id;
            let [look, text] = doc.layers[0].children().unwrap().as_slice() else { panic!("{:?}", doc.layers[0]) };
            let (look, text, drawn) = (look.id, text.id, look.visual_bounds().unwrap());
            let (mut left, mut restyled) = (vec![look, text], vec![]);
            if let Some(NodeKind::Layer { clip, .. }) = doc.node_mut(layer).map(|l| &mut l.kind) {
                *clip = true;
            }
            if over_path {
                let path = square_node(doc.alloc_id().0, None);
                left = vec![path.id, text];
                doc.insert(Some(layer), 0, path).unwrap();
            }
            assert!(doc.layers[0].clips());
            let live = warped.settle_dashed(&mut doc, &mut [], |_| Some(text), &HashMap::new(), &BTreeSet::new(), &mut restyled).live;
            assert_eq!(live, if over_path { vec![text] } else { vec![] }, "{over_path}");
            let shown = drawn.intersect(Rect::new(10.0, 10.0, 50.0, 50.0));
            assert!(shown.area() > 0.0 && shown != drawn, "{drawn:?}");
            assert_eq!(restyled, if over_path { vec![shown] } else { vec![] }, "{over_path}");
            assert_eq!(warped.dash_checks, usize::from(!over_path), "{over_path}");
            assert_eq!(doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), left, "{over_path}");
        }
    }

    /// A square with the opacity mask `art`.
    fn masked_square(doc: &mut Document, art: &Arc<Node>) -> Node {
        let mut object = square_node(doc.alloc_id().0, None);
        let mut mask = vectorcraft_doc::OpacityMask::new(Node::clone(art), true);
        mask.art = art.clone();
        object.extras_mut().mask = Some(Box::new(mask));
        object
    }

    /// The art of the opacity mask on `n`.
    fn mask_of(n: &Node) -> &Arc<Node> {
        &n.extras().mask.as_ref().unwrap().art
    }

    /// The look and the type of [`dashed_type`], taken out of the layer of `doc`.
    fn look_and_text(doc: &mut Document) -> [Arc<Node>; 2] {
        let [look, text] = doc.layers[0].children().unwrap().as_slice() else { panic!("{:?}", doc.layers[0]) };
        [look.id, text.id].map(|id| doc.remove(id).unwrap())
    }

    /// In mask art that two objects and art kept aside share, type takes the place of its look, and of the
    /// group that is known to hold only the two, with one check. The art stays shared. The page shows the
    /// masked objects there, so no box is left out of the comparisons with it.
    #[test]
    fn type_with_aligned_dashes_in_a_shared_mask_takes_the_place_of_its_look() {
        for known in [true, false] {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let both = look_and_text(&mut doc);
            let text = both[1].id;
            let art = Arc::new(Node::group(doc.alloc_id(), both.to_vec()));
            let layer = doc.layers[0].id;
            for at in 0..2 {
                let object = masked_square(&mut doc, &art);
                doc.insert(Some(layer), at, object).unwrap();
            }
            let mut aside = masked_square(&mut doc, &art);
            let slot = warped.dashed[0].slot;
            let grouped = known.then_some((slot, art.id)).into_iter().collect();
            let mut restyled = vec![];
            let settled = warped.settle_dashed(&mut doc, &mut [(2, &mut aside)], |_| Some(text), &grouped, &BTreeSet::new(), &mut restyled);
            assert_eq!((settled.live, settled.ungrouped), (vec![text], if known { vec![slot] } else { vec![] }), "{known}");
            assert_eq!((warped.dash_checks, restyled), (0, vec![]), "{known}");
            let objects = doc.layers[0].children().unwrap();
            let changed = mask_of(&objects[0]);
            assert!(Arc::ptr_eq(changed, mask_of(&objects[1])) && Arc::ptr_eq(changed, mask_of(&aside)), "{known}");
            let live = if known {
                changed
            } else {
                let [live] = changed.children().unwrap().as_slice() else { panic!("{changed:#?}") };
                assert_eq!(changed.id, art.id);
                live
            };
            assert!(matches!(live.kind, NodeKind::Text(_)), "{live:#?}");
            assert_eq!((live.id, live.appearance.items.len()), (text, 1), "{known}");
        }
    }

    /// In a mask, as on a layer, the look stays where it or the type is what clips the art, where the
    /// type's frame is threaded and where it draws other dashes. It goes from over another path that clips.
    #[test]
    fn type_with_aligned_dashes_in_a_mask_keeps_a_look_it_does_not_replace() {
        for (case, live, left) in
            [("look clips", false, 1), ("type clips", false, 1), ("threaded", false, 1), ("unbroken", false, 0), ("over a path", true, 0)]
        {
            let (mut doc, mut warped) = dashed_type(false, true, (case != "unbroken").then(|| aligned(vec![6.0, 4.0])));
            let both = look_and_text(&mut doc);
            let text = both[1].id;
            let mut children = both.to_vec();
            match case {
                "type clips" => children.reverse(),
                "over a path" => children.insert(0, Arc::new(square_node(doc.alloc_id().0, None))),
                _ => {}
            }
            let mut want: Vec<NodeId> = children.iter().map(|n| n.id).collect();
            if live {
                want.remove(1);
            }
            let mut art = Node::group(doc.alloc_id(), children);
            if let NodeKind::Group { clip, .. } = &mut art.kind {
                *clip = !matches!(case, "threaded" | "unbroken");
            }
            let object = masked_square(&mut doc, &Arc::new(art));
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let threaded = (case == "threaded").then_some(text).into_iter().collect();
            let settled = warped.settle_dashed(&mut doc, &mut [], |_| Some(text), &HashMap::new(), &threaded, &mut vec![]);
            assert_eq!(settled.live, if live { vec![text] } else { vec![] }, "{case}");
            assert_eq!(warped.dash_checks, left, "{case}");
            let art = mask_of(&doc.layers[0].children().unwrap()[0]);
            assert_eq!(art.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), want, "{case}");
        }
    }

    /// Type in a mask that shows takes the place of its look only within the share of the page that
    /// differences may take, which the comparison with the page sees. Type that draws as its look takes
    /// none of it. A hidden object's mask isn't there.
    #[test]
    fn type_with_aligned_dashes_in_a_mask_stays_within_the_share_of_the_page() {
        for (visible, spent_up, differs, live) in
            [(true, false, true, true), (true, true, true, false), (true, true, false, true), (false, true, true, true)]
        {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let mut both = look_and_text(&mut doc);
            let text = both[1].id;
            let bounds = both[0].visual_bounds().unwrap();
            if differs {
                // A short bar beside the letters, few enough pixels for the look to pass as the type.
                let bar = craft_geom::shapes::rectangle(Rect::new(bounds.x1 + 2.0, bounds.y0, bounds.x1 + 3.0, bounds.y0 + 8.0));
                let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
                let bar = Node::path(doc.alloc_id(), bar, red);
                Arc::make_mut(&mut both[0]).children_mut().unwrap().push(Arc::new(bar));
            }
            let page = bounds.inflate(200.0, 200.0);
            warped.pages = vec![page];
            if spent_up {
                warped.spent.set(page, MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE);
            }
            let art = Arc::new(Node::group(doc.alloc_id(), both.to_vec()));
            let mut object = masked_square(&mut doc, &art);
            object.visible = visible;
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let settled = warped.settle_dashed(&mut doc, &mut [], |_| Some(text), &HashMap::new(), &BTreeSet::new(), &mut vec![]);
            assert_eq!(settled.live, if live { vec![text] } else { vec![] }, "{visible} {spent_up} {differs}");
            let left = mask_of(&doc.layers[0].children().unwrap()[0]).children().unwrap().len();
            assert_eq!(left, if live { 1 } else { 2 }, "{visible} {spent_up} {differs}");
            assert_eq!(warped.spent.compared, usize::from(visible), "{visible} {spent_up} {differs}");
        }
    }

    /// Type in masks and type on the layers take from the same checks, in the order they were read.
    #[test]
    fn type_with_aligned_dashes_in_a_mask_shares_the_checks_of_the_layers() {
        for (mask_first, checks) in [(false, 1), (true, 1), (true, 2)] {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let both: Vec<Node> = doc.layers[0].children().unwrap().iter().map(|n| Node::clone(n)).collect();
            let copies: Vec<Arc<Node>> = both.iter().map(|n| Arc::new(doc.reid(n))).collect();
            let (on_layer, in_mask) = (both[1].id, copies[1].id);
            let of_layer = &warped.dashed[0];
            let (layer_slot, slot) = (of_layer.slot, doc.alloc_id());
            let copy = DashedLook { slot, look: copies[0].id, characters: true, style: String::new(), styled: of_layer.styled.clone() };
            warped.dashed.insert(usize::from(!mask_first), copy);
            warped.dash_checks = checks;
            let art = Arc::new(Node::group(doc.alloc_id(), copies));
            let object = masked_square(&mut doc, &art);
            doc.insert(Some(doc.layers[0].id), 2, object).unwrap();
            let made = |s| if s == layer_slot { Some(on_layer) } else { Some(in_mask) };
            let live = warped.settle_dashed(&mut doc, &mut [], made, &HashMap::new(), &BTreeSet::new(), &mut vec![]).live;
            let mut want = if mask_first { vec![in_mask, on_layer] } else { vec![on_layer, in_mask] };
            want.truncate(checks);
            assert_eq!((live, warped.dash_checks), (want, 0), "{mask_first} {checks}");
        }
    }

    /// A black square ([`square_node`]) and its drawn look, a group of such a square and another of
    /// `extra` points beside it, for an object in a mask.
    fn square_and_look(doc: &mut Document, extra: f64) -> (Node, Node) {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let beside = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(60.0, 60.0, 60.0 + extra, 60.0 + extra)), black);
        let drawn = [square_node(doc.alloc_id().0, Some(1.0)), beside].map(Arc::new).to_vec();
        let look = Node::group(doc.alloc_id(), drawn);
        (square_node(doc.alloc_id().0, Some(1.0)), look)
    }

    /// Objects in masks that show take of the page's share one after the other: each of these differs by
    /// 36 pixels whose neighbors differ too, where the page allows 80, so the third takes its look. A
    /// hidden object's mask, a disabled mask and art kept aside take no comparison, and the objects in
    /// them stay. With no comparison left, an object that draws as its look takes the look too.
    #[test]
    fn objects_in_masks_that_show_share_the_page() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut doc = Document::new(100.0, 100.0);
        let mut warped = WarpedType { pages: vec![page], ..Default::default() };
        let layer = doc.layers[0].id;
        for case in ["hidden", "disabled", "shown", "shown", "shown"] {
            let (live, look) = square_and_look(&mut doc, 2.0);
            warped.masked.insert(live.id, look);
            let mut object = masked_square(&mut doc, &Arc::new(live));
            object.visible = case != "hidden";
            object.extras_mut().mask.as_mut().unwrap().disabled = case == "disabled";
            let at = doc.layers[0].children().unwrap().len();
            doc.insert(Some(layer), at, object).unwrap();
        }
        let (live, look) = square_and_look(&mut doc, 2.0);
        warped.masked.insert(live.id, look);
        let mut aside = masked_square(&mut doc, &Arc::new(live));
        assert_eq!(warped.settle_masked(&mut doc, &mut [(2, &mut aside)]), 1);
        let live = |n: &Node| matches!(mask_of(n).kind, NodeKind::Path { .. });
        let objects: Vec<bool> = doc.layers[0].children().unwrap().iter().map(|n| live(n)).collect();
        assert_eq!((objects, live(&aside)), (vec![true, true, true, true, false], true));
        assert_eq!(warped.spent.compared, 3);

        let mut doc = Document::new(100.0, 100.0);
        let spent = Spent { compared: MAX_PAGE_COMPARISONS - 1, ..Default::default() };
        let mut warped = WarpedType { pages: vec![page], spent, ..Default::default() };
        for at in 0..2 {
            let live = square_node(doc.alloc_id().0, Some(1.0));
            let drawn = square_node(doc.alloc_id().0, Some(1.0));
            warped.masked.insert(live.id, Node::group(doc.alloc_id(), vec![Arc::new(drawn)]));
            let object = masked_square(&mut doc, &Arc::new(live));
            doc.insert(Some(doc.layers[0].id), at, object).unwrap();
        }
        assert_eq!(warped.settle_masked(&mut doc, &mut []), 1);
        assert_eq!(doc.layers[0].children().unwrap().iter().map(|n| live(n)).collect::<Vec<_>>(), [true, false]);
        assert_eq!(warped.spent.compared, MAX_PAGE_COMPARISONS);
    }

    /// The page draws no template layer, and the layers that don't print only where `non_printing`, so what is
    /// in the masks there takes no comparison and none of the page's share, on a sublayer too. Where an object
    /// on a layer the page draws shares the mask art, the object in it is compared.
    #[test]
    fn objects_in_masks_on_layers_the_page_leaves_out_take_no_share() {
        // GUARDS: a visible template layer counted as shown on the page.
        for (template, printable, non_printing, drawn) in [
            (true, false, false, false),
            (true, true, true, false),
            (false, false, false, false),
            (false, false, true, true),
            (false, true, false, true),
        ] {
            for (nested, shared) in [(false, false), (true, false), (true, true)] {
                let mut doc = Document::new(100.0, 100.0);
                let (live, look) = square_and_look(&mut doc, 2.0);
                let art = Arc::new(live);
                let object = masked_square(&mut doc, &art);
                let (object_id, outer) = (object.id, doc.layers[0].id);
                let mut layer = Node::clone(&doc.layers[0]);
                layer.id = doc.alloc_id();
                let NodeKind::Layer { template: is_template, printable: prints, children, .. } = &mut layer.kind else { panic!("{layer:?}") };
                (*is_template, *prints, *children) = (template, printable, vec![Arc::new(object)]);
                if nested {
                    doc.node_mut(outer).unwrap().children_mut().unwrap().push(Arc::new(layer));
                } else {
                    doc.layers = vec![Arc::new(layer)];
                }
                if shared {
                    let other = masked_square(&mut doc, &art);
                    doc.node_mut(outer).unwrap().children_mut().unwrap().push(Arc::new(other));
                }
                let what = format!("template {template}, printable {printable}, {non_printing}, nested {nested}, shared {shared}");
                let mut shown = BTreeSet::new();
                doc.layers.iter().for_each(|l| collect_shown(l, non_printing, &mut shown));
                assert_eq!(shown.contains(&object_id), drawn, "{what}");
                let found = objects_in_masks(&doc.layers, &[], &HashSet::from([art.id]), non_printing);
                assert_eq!(found[&art.id].shown, drawn || shared, "{what}");
                let pages = vec![Rect::new(0.0, 0.0, 100.0, 100.0)];
                let mut warped = WarpedType { pages, non_printing, masked: BTreeMap::from([(art.id, look)]), ..Default::default() };
                assert_eq!(warped.settle_masked(&mut doc, &mut []), 0, "{what}");
                assert_eq!(warped.spent.compared, usize::from(drawn || shared), "{what}");
            }
        }
    }

    /// Warped type that clips its group stays type where its look holds an object that waits to be compared
    /// with a look of its own, as the clipping path has the fill and the stroke of that object apart.
    /// Without such an object the look takes the type's place.
    #[test]
    fn a_look_with_a_waiting_object_does_not_clip_for_its_type() {
        for waits in [true, false] {
            let mut doc = Document::new(100.0, 100.0);
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 50.0), "TILT", Default::default()))));
            let mut appearance = Appearance::default();
            appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: true });
            text.appearance = appearance.into();
            let slot = text.id;
            let (leaf, own_look) = square_and_look(&mut doc, 2.0);
            let id = leaf.id;
            let look = Node::group(doc.alloc_id(), vec![Arc::new(leaf)]);
            let mut warped = WarpedType::unchecked(vec![(slot, look)]);
            if waits {
                warped.masked.insert(id, own_look);
            }
            let clipped = square_node(doc.alloc_id().0, Some(1.0));
            let kind = NodeKind::Group { children: vec![Arc::new(text), Arc::new(clipped)], clip: true };
            let art = Arc::new(Node::new(doc.alloc_id(), kind));
            let object = masked_square(&mut doc, &art);
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            let settled = warped.settle_with(&mut doc, &mut [], |s| Some((s, s)), &BTreeSet::new(), &mut vec![]);
            assert_eq!(settled, if waits { (0, 1) } else { (1, 0) });
            let clip = &mask_of(&doc.layers[0].children().unwrap()[0]).children().unwrap()[0];
            assert_eq!((clip.id, matches!(clip.kind, NodeKind::Text(_))), (slot, waits), "{clip:#?}");
        }
    }

    /// The look that takes an object's place in mask art that several objects share has the object's id,
    /// name, lock and transparency, and the art stays shared after one comparison. What clips the art stays,
    /// as its look would clip otherwise.
    #[test]
    fn a_look_takes_the_place_of_an_object_in_a_shared_mask() {
        for stays in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            // 100 pixels more whose neighbors differ too.
            let (mut live, look) = square_and_look(&mut doc, 3.0);
            (live.name, live.locked, live.opacity, live.blend) = (Some("Leaf".into()), true, 0.5, BlendMode::Multiply);
            let (id, page) = (live.id, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut warped = WarpedType { pages: vec![page], masked: BTreeMap::from([(id, look)]), ..Default::default() };
            let other = square_node(doc.alloc_id().0, Some(1.0));
            let children = vec![Arc::new(live), Arc::new(other)];
            let art = Arc::new(Node::new(doc.alloc_id(), NodeKind::Group { children, clip: stays }));
            for at in 0..2 {
                let object = masked_square(&mut doc, &art);
                doc.insert(Some(doc.layers[0].id), at, object).unwrap();
            }
            assert_eq!(warped.settle_masked(&mut doc, &mut []), usize::from(!stays), "clips: {stays}");
            assert_eq!(warped.spent.compared, 1, "clips: {stays}");
            // What the clipping path differs by is spent, past what the page allows too.
            assert_eq!(warped.spent.on(page).1, if stays { 100.0 / 160_000.0 } else { 0.0 }, "clips: {stays}");
            let objects = doc.layers[0].children().unwrap();
            let changed = mask_of(&objects[0]);
            assert!(Arc::ptr_eq(changed, mask_of(&objects[1])), "clips: {stays}");
            let taken = &changed.children().unwrap()[0];
            assert_eq!(taken.children().map(Vec::len), (!stays).then_some(2), "clips: {stays}: {taken:#?}");
            assert_eq!((taken.id, taken.name.as_deref(), taken.locked), (id, Some("Leaf"), true), "clips: {stays}");
            assert_eq!((taken.opacity, taken.blend), (0.5, BlendMode::Multiply), "clips: {stays}");
        }
    }

    /// Past the share of a page, an object that draws as its look keeps its appearance, and one that differs
    /// from it takes the look.
    #[test]
    fn an_object_that_draws_as_its_look_stays_past_the_share() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (extra, replaced) in [(0.0, 0), (2.0, 1)] {
            let mut doc = Document::new(100.0, 100.0);
            let (live, look) = square_and_look(&mut doc, extra);
            let mut warped = WarpedType { pages: vec![page], masked: BTreeMap::from([(live.id, look)]), ..Default::default() };
            warped.spent.set(page, MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE);
            let object = masked_square(&mut doc, &Arc::new(live));
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            assert_eq!(warped.settle_masked(&mut doc, &mut []), replaced, "{extra}");
            assert_eq!(warped.spent.compared, 1, "{extra}");
        }
    }

    /// An object that another object in a mask holds is compared as part of that one, whichever was read
    /// first: each group here and its member differ from their looks by the same 36 pixels whose neighbors
    /// differ too, which the page counts once, so two of the three groups stay and one look is counted. An
    /// object in the group's own mask, which its look takes too, is compared on its own.
    #[test]
    fn an_object_in_another_of_a_mask_is_compared_with_it() {
        let mut doc = Document::new(100.0, 100.0);
        let mut warped = WarpedType { pages: vec![Rect::new(0.0, 0.0, 100.0, 100.0)], ..Default::default() };
        let layer = doc.layers[0].id;
        for member_first in [true, false, true] {
            let early = doc.alloc_id();
            let (mut member, look) = square_and_look(&mut doc, 2.0);
            let late = doc.alloc_id();
            let (member_id, group_id) = if member_first { (early, late) } else { (late, early) };
            member.id = member_id;
            let group = Node::group(group_id, vec![Arc::new(member)]);
            warped.masked.extend([(member_id, look.clone()), (group_id, look)]);
            let object = masked_square(&mut doc, &Arc::new(group));
            let at = doc.layers[0].children().unwrap().len();
            doc.insert(Some(layer), at, object).unwrap();
        }
        assert_eq!(warped.settle_masked(&mut doc, &mut []), 1);
        assert_eq!(warped.spent.compared, 3);
        let sizes: Vec<_> = doc.layers[0].children().unwrap().iter().map(|n| mask_of(n).children().unwrap().len()).collect();
        assert_eq!(sizes, [1, 1, 2]);

        let mut doc = Document::new(100.0, 100.0);
        let (inner, inner_look) = square_and_look(&mut doc, 0.0);
        let art = Arc::new(inner);
        let outer = masked_square(&mut doc, &art);
        let outer_look = Node::group(doc.alloc_id(), vec![Arc::new(square_node(doc.alloc_id().0, None))]);
        warped.masked.extend([(art.id, inner_look), (outer.id, outer_look)]);
        let own = HashSet::from([art.id, outer.id]);
        let object = masked_square(&mut doc, &Arc::new(outer));
        assert_eq!(compared_in_masks(&[Arc::new(object)], &warped.masked, false), own);
    }

    /// Mask art that objects share can show both in an object that waits to be compared and outside it. An
    /// object in that art is compared on its own too then, as its difference shows there as well, but not
    /// where the art outside is on a hidden object.
    #[test]
    fn an_object_that_shows_outside_the_one_that_holds_it_is_compared_too() {
        for shows in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let mut warped = WarpedType { pages: vec![Rect::new(0.0, 0.0, 100.0, 100.0)], ..Default::default() };
            let (inner, inner_look) = square_and_look(&mut doc, 0.0);
            let art = Arc::new(inner);
            let member = masked_square(&mut doc, &art);
            let beside = square_node(doc.alloc_id().0, Some(1.0));
            let group = Node::group(doc.alloc_id(), vec![Arc::new(member), Arc::new(beside)]);
            let drawn = square_node(doc.alloc_id().0, Some(1.0));
            let group_look = Node::group(doc.alloc_id(), vec![Arc::new(drawn)]);
            let mut own = HashSet::from([group.id]);
            if shows {
                own.insert(art.id);
            }
            warped.masked.extend([(art.id, inner_look), (group.id, group_look)]);
            let holder = masked_square(&mut doc, &Arc::new(group));
            let mut other = masked_square(&mut doc, &art);
            other.visible = shows;
            for (at, object) in [holder, other].into_iter().enumerate() {
                doc.insert(Some(doc.layers[0].id), at, object).unwrap();
            }
            assert_eq!(compared_in_masks(&doc.layers, &warped.masked, false), own, "{shows}");
            warped.settle_masked(&mut doc, &mut []);
            assert_eq!(warped.spent.compared, own.len(), "{shows}");
        }
    }

    /// An object that shows in another one and outside it comes in as its look in both places once the share
    /// is spent. The other one is compared with that look in it, which its own look has too, so it stays,
    /// whichever was read first.
    #[test]
    fn an_object_is_compared_with_the_looks_that_come_in_inside_it() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let gray = |id: NodeId, end: f64| {
            let paint = Paint::solid(Color::rgb(0.8, 0.8, 0.8));
            Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, end)), Appearance::basic(paint, Paint::None, 0.0))
        };
        let black_masked = |doc: &mut Document, art: &Arc<Node>| {
            let mut n = masked_square(doc, art);
            n.appearance = square_node(0, Some(1.0)).appearance;
            Arc::new(n)
        };
        for inner_first in [true, false] {
            let mut doc = Document::new(100.0, 100.0);
            let (early, late) = (doc.alloc_id(), doc.alloc_id());
            let (inner_id, outer_id) = if inner_first { (early, late) } else { (late, early) };
            let inner = Arc::new(gray(inner_id, 50.0));
            let half = Arc::new(gray(doc.alloc_id(), 30.0));
            let inner_look = Node::group(doc.alloc_id(), vec![half]);
            let outer = Node::group(outer_id, vec![black_masked(&mut doc, &inner)]);
            let drawn = vec![black_masked(&mut doc, &Arc::new(inner_look.clone()))];
            let outer_look = Node::group(doc.alloc_id(), drawn);
            let mut warped = WarpedType { pages: vec![page], ..Default::default() };
            warped.spent.set(page, MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE);
            warped.masked.extend([(inner_id, inner_look), (outer_id, outer_look)]);
            let holder = masked_square(&mut doc, &Arc::new(outer));
            let other = masked_square(&mut doc, &inner);
            for (at, object) in [holder, other].into_iter().enumerate() {
                doc.insert(Some(doc.layers[0].id), at, object).unwrap();
            }
            assert_eq!(warped.settle_masked(&mut doc, &mut []), 1, "{inner_first}");
            assert_eq!(warped.spent.compared, 2, "{inner_first}");
            let objects = doc.layers[0].children().unwrap();
            let held = mask_of(&objects[0]);
            let places = [mask_of(&held.children().unwrap()[0]), mask_of(&objects[1])];
            assert_eq!(held.id, outer_id, "{inner_first}");
            assert_eq!(places.map(|n| (n.id, n.children().map(Vec::len))), [(inner_id, Some(1)); 2], "{inner_first}");
        }
    }

    /// The drawn look of an image doesn't hold its shadow, so the shadow is no difference from it: past the
    /// share of a page, an image that draws as its look but for a shadow stays, on its own and in a group
    /// that is compared with a look of its own. One that draws elsewhere than its look takes the look.
    #[test]
    fn images_in_masks_are_compared_without_their_shadows() {
        // GUARDS: a shadow counted as a difference from the look, which replaced the image or its group.
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (in_group, moved, replaced) in [(false, 0.0, 0), (true, 0.0, 0), (false, 5.0, 1)] {
            let mut doc = Document::new(100.0, 100.0);
            let pixels = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![0, 0, 0]).unwrap();
            let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
            let blob = ImageBlob::png(png);
            let key = blob.content_key();
            doc.images.insert(key.clone(), blob);
            let image = |id: NodeId, x: f64| {
                let xf = Affine::new([40.0, 0.0, 0.0, 40.0, x, 10.0]);
                let shown = vectorcraft_doc::ImageObject {
                    key: key.clone(),
                    width: 1,
                    height: 1,
                    xf,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                Node::new(id, NodeKind::Image(Box::new(shown)))
            };
            let mut live = image(doc.alloc_id(), 10.0);
            let mut appearance = (*live.appearance).clone();
            let shadow = serde_json::json!({"x": 10.0, "y": 10.0, "blur": 0.0, "opacity": 100.0});
            appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
            live.appearance = appearance.into();
            let drawn = image(doc.alloc_id(), 10.0 + moved);
            let look = Node::group(doc.alloc_id(), vec![Arc::new(drawn)]);
            let mut warped = WarpedType { pages: vec![page], masked: BTreeMap::from([(live.id, look.clone())]), ..Default::default() };
            warped.spent.set(page, MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE);
            let art = if in_group {
                let group = Node::group(doc.alloc_id(), vec![Arc::new(live)]);
                warped.masked.insert(group.id, look);
                group
            } else {
                live
            };
            let object = masked_square(&mut doc, &Arc::new(art));
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            assert_eq!(warped.settle_masked(&mut doc, &mut []), replaced, "in a group: {in_group}, moved: {moved}");
            assert_eq!(warped.spent.compared, 1, "in a group: {in_group}, moved: {moved}");
        }
    }

    /// The caps of a dashed stroke lengthen its dashes and shorten its gaps, a closed gap or an empty
    /// dash draws nothing, and an odd pattern swaps its dashes and gaps as it repeats.
    #[test]
    fn the_shortest_dash_counts_the_caps() {
        let shortest = |pattern: &[f64], cap: LineCap, width: f64| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            (stroke.cap, stroke.dash) = (cap, Some(aligned(pattern.to_vec())));
            shortest_dash(&stroke)
        };
        assert_eq!(shortest(&[6.0, 4.0], LineCap::Butt, 2.0), 4.0);
        assert_eq!(shortest(&[6.0, 5.0], LineCap::Round, 2.0), 3.0);
        assert_eq!(shortest(&[6.0, 4.0], LineCap::Square, 5.0), 11.0);
        assert_eq!(shortest(&[0.0, 6.0], LineCap::Butt, 2.0), 6.0);
        assert_eq!(shortest(&[5.0, 9.0, 8.0], LineCap::Round, 1.0), 4.0);
    }

    /// A Transform scales strokes with Scale Strokes & Effects on, once for each copy, and once only
    /// where Transform Objects is off, which makes no copies. It scales outlined strokes with the
    /// object, whatever that option says.
    #[test]
    fn transforms_scale_strokes_as_they_are_drawn() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let transform = |params| effect("distort.transform", params);
        let outline = || effect("path.outlineStroke", serde_json::json!({}));
        let half = |copies: i64, objects: bool| {
            transform(serde_json::json!({"scaleH": 50.0, "scaleV": 50.0, "copies": copies, "objects": objects, "strokes": true}))
        };
        let geometry = || transform(serde_json::json!({"scaleH": 50.0, "scaleV": -25.0, "strokes": false}));
        let double = transform(serde_json::json!({"scaleH": 200.0, "scaleV": 200.0, "copies": 2, "strokes": true}));
        for (effects, scale) in [
            (vec![], 1.0),
            (vec![half(0, true)], 0.5),
            (vec![half(3, true)], 0.125),
            (vec![half(3, false)], 0.5),
            (vec![double], 1.0),
            (vec![geometry()], 1.0),
            (vec![outline(), geometry()], 0.25),
            (vec![geometry(), outline()], 1.0),
            (vec![outline(), half(0, false)], 1.0),
            (vec![Effect { visible: false, ..half(0, true) }], 1.0),
        ] {
            assert_eq!(strokes_scale(&effects), scale, "{effects:?}");
        }
    }

    /// Dashes that a Transform with Scale Strokes & Effects draws too fine to compare aren't compared,
    /// whether it is on the type or on the stroke. Without that option they keep their lengths.
    #[test]
    fn dashes_that_a_transform_makes_too_fine_are_not_compared() {
        for on_stroke in [false, true] {
            for (strokes, compared) in [(true, false), (false, true)] {
                let params = serde_json::json!({"scaleH": 20.0, "scaleV": 20.0, "strokes": strokes});
                let effect = Effect { id: "distort.transform".into(), params, visible: true };
                let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
                stroke.dash = Some(aligned(vec![6.0, 4.0]));
                let mut appearance = Appearance::default();
                if on_stroke {
                    stroke.effects.push(effect);
                } else {
                    appearance.effects.push(effect);
                }
                appearance.items.push(AppearanceItem::Stroke(stroke));
                let text = type_node(1, CharStyle::default());
                assert_eq!(dashed_stroke(&text, &appearance).is_some(), compared, "{on_stroke} {strokes}");
            }
        }
    }

    /// A stroke with aligned dashes is weighed where the object draws it: a shadow 40 pt to the right
    /// before a Transform to 50 % moves the reference point of the square (10..50) to (50, 30), and
    /// it stays there without the shadow.
    #[test]
    fn dashes_are_weighed_about_the_reference_point_that_a_shadow_moves() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        stroke.dash = Some(aligned(vec![8.0, 6.0]));
        let mut appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
        appearance.effects = vec![
            effect("stylize.dropShadow", serde_json::json!({"x": 40, "y": 0, "blur": 0})),
            effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50})),
        ];
        let weighed = dashed_stroke(&square_node(1, None), &appearance).unwrap();
        for n in [&weighed.with, &weighed.without] {
            assert_eq!(n.appearance.effects.len(), 1, "the Transform alone");
            let path = n.path_data().unwrap();
            let ctx = vectorcraft_effects::GeomContext::of(n);
            let (made, _) = vectorcraft_effects::apply_geometry_carrying(&n.appearance.effects, path, path.bounds().unwrap(), &ctx);
            let (at, want) = (made.bounds().unwrap(), Rect::new(30.0, 20.0, 50.0, 40.0));
            let off = [at.x0 - want.x0, at.y0 - want.y0, at.x1 - want.x1, at.y1 - want.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{at:?}, not {want:?}");
        }
    }

    /// Type with Distort Appearance and a stroke from its appearance is tried mapped from its glyphs
    /// grown by half the stroke's weight, not from its bounds with strokes, which reach as far as a
    /// miter join may at a corner.
    #[test]
    fn stroked_type_is_tried_mapped_from_its_glyphs_grown_by_half_its_stroke() {
        vectorcraft_text::register_envelope_ink();
        let mut text = type_node(1, CharStyle::default());
        let mut appearance = (*text.appearance).clone();
        appearance.items.push(AppearanceItem::Stroke(mitred()));
        text.appearance = appearance.into();
        let content = vec![Arc::new(text)];
        let (with, glyphs) = envelope_content_boxes(&content, Affine::IDENTITY).unwrap();
        let half = glyphs.inflate(2.0, 2.0);
        assert!(with.width() > half.width() + 1.0, "{with:?} {half:?}");
        assert_eq!(stroked_margin(content), envelope_stroke_margin(half, glyphs));
    }

    /// Type stroked by its characters alone is tried mapped from its bounds with strokes, as before,
    /// turned and stretched as well as upright.
    #[test]
    fn type_with_a_character_stroke_is_tried_mapped_from_its_bounds_with_strokes() {
        vectorcraft_text::register_envelope_ink();
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
        for xf in [
            Affine::IDENTITY,
            Affine::rotate(std::f64::consts::FRAC_PI_4),
            Affine::scale_non_uniform(std::f64::consts::SQRT_2, std::f64::consts::FRAC_1_SQRT_2),
        ] {
            let mut text = type_node(1, style.clone());
            if let NodeKind::Text(t) = &mut text.kind {
                t.xf = xf * t.xf;
            }
            let content = vec![Arc::new(text)];
            let (with, glyphs) = envelope_content_boxes(&content, Affine::IDENTITY).unwrap();
            assert_eq!(stroked_margin(content), envelope_stroke_margin(with, glyphs), "{xf:?}");
        }
    }

    /// A stroke on a group's own appearance round type grows the box by half its weight too.
    #[test]
    fn a_stroke_on_a_group_of_type_grows_the_box_by_half_its_weight() {
        vectorcraft_text::register_envelope_ink();
        let mut group = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(type_node(1, CharStyle::default()))], clip: false });
        let mut appearance = (*group.appearance).clone();
        appearance.items.push(AppearanceItem::Stroke(mitred()));
        group.appearance = appearance.into();
        let content = vec![Arc::new(group)];
        let (_, glyphs) = envelope_content_boxes(&content, Affine::IDENTITY).unwrap();
        assert_eq!(stroked_margin(content), envelope_stroke_margin(glyphs.inflate(2.0, 2.0), glyphs));
    }

    /// The bounds margin of the candidate mapping from what `content` paints, for an envelope of it,
    /// type measured by its glyphs as the import measures it; `None` where there is none.
    fn painted_candidate(content: Vec<Arc<Node>>) -> Option<[f32; 4]> {
        vectorcraft_text::register_envelope_ink();
        let kind = envelope_of(content);
        match as_painted(&kind, &painted_of(&kind)?) {
            Some(NodeKind::Envelope { options, .. }) => Some(options.bounds_margin),
            _ => None,
        }
    }

    /// The box contents with geometric box `plain` map from with bounds margin `m`.
    fn box_of(m: [f32; 4], plain: Rect) -> Rect {
        let [top, bottom, left, right] = m.map(f64::from);
        Rect::new(
            plain.x0 - left * plain.width(),
            plain.y0 - top * plain.height(),
            plain.x1 + right * plain.width(),
            plain.y1 + bottom * plain.height(),
        )
    }

    /// Are the sides of `a` and `b` within `tol` of each other?
    fn close(a: Rect, b: Rect, tol: f64) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= tol)
    }

    /// The geometric box of `content`, type measured by its glyphs as the import measures it.
    fn glyphs_of(content: &[Arc<Node>]) -> (Rect, Rect) {
        vectorcraft_text::register_envelope_ink();
        envelope_content_boxes(content, Affine::IDENTITY).unwrap()
    }

    /// What the type in `content` paints, measured apart from the import's own measure: each piece
    /// of its outlines filled, and outlined by kurbo's stroker with each of its strokes' weight,
    /// join and miter limit.
    fn stroked_by_kurbo(content: &[Arc<Node>]) -> Rect {
        use kurbo::Shape;
        let mut out: Option<Rect> = None;
        for n in content {
            let outlines = vectorcraft_effects::outline_text(n).unwrap();
            for piece in outlines.children().unwrap() {
                let bp = piece.stroke_path().unwrap();
                out = craft_geom::union_opt(out, Some(bp.bounding_box()));
                for s in piece.appearance.painted_strokes() {
                    let join = match s.join {
                        LineJoin::Miter => kurbo::Join::Miter,
                        LineJoin::Round => kurbo::Join::Round,
                        LineJoin::Bevel => kurbo::Join::Bevel,
                    };
                    let stroke = kurbo::Stroke::new(s.width).with_join(join).with_miter_limit(s.miter_limit);
                    let outline = kurbo::stroke(bp.iter(), &stroke, &kurbo::StrokeOpts::default(), 1e-4);
                    out = craft_geom::union_opt(out, Some(outline.bounding_box()));
                }
            }
        }
        out.unwrap()
    }

    /// Type with Distort Appearance and a stroke with miter joins on its appearance is also tried
    /// mapped from what that stroke paints: past half its weight where a miter tip pokes out at a
    /// sharp corner (the feet of the A's), though not as far as its bounds with strokes, which allow
    /// for a miter as long as the limit lets one be at every corner.
    #[test]
    fn mitred_type_is_also_tried_mapped_from_what_its_stroke_paints_miter_tips_included() {
        let mut text = type_node(1, CharStyle::default());
        let mut appearance = (*text.appearance).clone();
        appearance.items.push(AppearanceItem::Stroke(mitred()));
        text.appearance = appearance.into();
        let content = vec![Arc::new(text)];
        let (with, glyphs) = glyphs_of(&content);
        let (half, painted) = (glyphs.inflate(2.0, 2.0), stroked_by_kurbo(&content));
        assert!(painted.x0 < half.x0 - 0.5 && painted.x1 > half.x1 + 0.5, "{painted:?} {half:?}");
        assert!(painted.width() < with.width() - 0.5, "{painted:?} {with:?}");
        let from = box_of(painted_candidate(content).unwrap(), glyphs);
        assert!(close(from, painted, 0.01), "{from:?} {painted:?}");
    }

    /// Type stroked by its characters with miter joins is also tried mapped from what those strokes
    /// paint, turned and stretched as well as upright.
    #[test]
    fn type_with_a_mitred_character_stroke_is_also_tried_mapped_from_what_it_paints() {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, stroke_join: LineJoin::Miter, ..CharStyle::default() };
        for xf in [
            Affine::IDENTITY,
            Affine::rotate(std::f64::consts::FRAC_PI_4),
            Affine::scale_non_uniform(std::f64::consts::SQRT_2, std::f64::consts::FRAC_1_SQRT_2),
        ] {
            let mut text = type_node(1, style.clone());
            if let NodeKind::Text(t) = &mut text.kind {
                t.xf = xf * t.xf;
            }
            let content = vec![Arc::new(text)];
            let (_, glyphs) = glyphs_of(&content);
            let painted = stroked_by_kurbo(&content);
            let from = box_of(painted_candidate(content).unwrap(), glyphs);
            assert!(close(from, painted, 0.01), "{xf:?}: {from:?} {painted:?}");
        }
    }

    /// A stroke that a Transform effect moves paints where it is moved to: type filled over its
    /// glyphs with a round 4 point stroke moved 10 points down is also tried mapped from its glyphs
    /// grown by 2 points on the left and right and 12 at the bottom, and not at the top.
    #[test]
    fn a_stroke_moved_by_a_transform_effect_counts_where_it_paints() {
        let mut text = type_node(1, CharStyle::default());
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        (stroke.join, stroke.cap) = (LineJoin::Round, LineCap::Round);
        stroke.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveV": 10.0 }), visible: true });
        let mut appearance = (*text.appearance).clone();
        appearance.items.push(AppearanceItem::Stroke(stroke));
        text.appearance = appearance.into();
        let content = vec![Arc::new(text)];
        let (_, glyphs) = glyphs_of(&content);
        let painted = Rect::new(glyphs.x0 - 2.0, glyphs.y0, glyphs.x1 + 2.0, glyphs.y1 + 12.0);
        let from = box_of(painted_candidate(content).unwrap(), glyphs);
        assert!(close(from, painted, 0.01), "{from:?} {painted:?}");
    }

    /// Type whose round-joined stroke paints half its weight past its glyphs everywhere is not tried
    /// a second time mapped from what it paints: that is the box of its glyphs grown by half the
    /// weight, already tried.
    #[test]
    fn round_joined_type_is_not_tried_twice_for_the_same_box() {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, stroke_join: LineJoin::Round, ..CharStyle::default() };
        let content = vec![Arc::new(type_node(1, style))];
        vectorcraft_text::register_envelope_ink();
        assert!(with_strokes(&envelope_of(content.clone())).is_some());
        assert_eq!(painted_candidate(content), None);
    }

    /// A contour of zero length paints nothing, so it isn't part of what type's outlines paint: a
    /// filled square with a round 2 point stroke and such a contour 5 points above it paints the
    /// square grown by 1 point.
    #[test]
    fn a_contour_of_zero_length_paints_nothing() {
        let mut bp = BezPath::new();
        bp.move_to((10.0, 10.0));
        bp.line_to((20.0, 10.0));
        bp.line_to((20.0, 20.0));
        bp.line_to((10.0, 20.0));
        bp.close_path();
        bp.move_to((15.0, 5.0));
        bp.line_to((15.0, 5.0));
        bp.close_path();
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        (stroke.join, stroke.cap) = (LineJoin::Round, LineCap::Round);
        let mut appearance = Appearance::default();
        appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
        appearance.items.push(AppearanceItem::Stroke(stroke));
        let piece = Node::path(NodeId(1), PathData::from_bezpath(&bp), appearance);
        let outlines = Node::group(NodeId(2), vec![Arc::new(piece)]);
        assert_eq!(painted_outlines(&outlines), Some(Rect::new(9.0, 9.0, 21.0, 21.0)));
    }

    /// A piece of type outlines that is only contours of zero length paints nothing either: a dot
    /// piece with a round 2 point stroke beside a stroked square adds nothing to the square's box.
    #[test]
    fn a_piece_of_only_zero_length_contours_paints_nothing() {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        (stroke.join, stroke.cap) = (LineJoin::Round, LineCap::Round);
        let mut appearance = Appearance::default();
        appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
        appearance.items.push(AppearanceItem::Stroke(stroke));
        let mut square = BezPath::new();
        square.move_to((10.0, 10.0));
        square.line_to((20.0, 10.0));
        square.line_to((20.0, 20.0));
        square.line_to((10.0, 20.0));
        square.close_path();
        let mut dot = BezPath::new();
        dot.move_to((50.0, 50.0));
        dot.line_to((50.0, 50.0));
        dot.close_path();
        let pieces = [(1, square), (2, dot)].map(|(id, bp)| Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&bp), appearance.clone())));
        let outlines = Node::group(NodeId(3), pieces.to_vec());
        assert_eq!(painted_outlines(&outlines), Some(Rect::new(9.0, 9.0, 21.0, 21.0)));
    }

    /// Type that draws nothing adds no box next to other content in the boxes the import tries an
    /// envelope with Distort Appearance mapped from, loose and in a group, as it adds none to the
    /// contents' geometric box: a rectangle with a round 4 point stroke beside type of only spaces
    /// gives the rectangle's bounds with strokes.
    #[test]
    fn type_that_draws_nothing_adds_no_box_to_the_stroked_boxes() {
        use kurbo::Shape;
        vectorcraft_text::register_envelope_ink();
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        (stroke.join, stroke.cap) = (LineJoin::Round, LineCap::Round);
        let mut appearance = Appearance::default();
        appearance.items.push(AppearanceItem::Stroke(stroke));
        let square = Arc::new(Node::path(NodeId(1), PathData::from_bezpath(&Rect::new(10.0, 10.0, 110.0, 60.0).to_path(0.1)), appearance));
        let blank = Node::new(
            NodeId(2),
            NodeKind::Text(Box::new(TextObject::point(Point::new(400.0, 450.0), "   ", CharStyle { size: 96.0, ..CharStyle::default() }))),
        );
        let laid = blank.geometric_bounds().unwrap();
        assert!(laid.x1 > 110.0 && laid.y1 > 60.0, "the laid-out box {laid:?} reaches past the rectangle");
        let want = Rect::new(8.0, 8.0, 112.0, 62.0);
        let blank = Arc::new(blank);
        for content in [vec![square.clone(), blank.clone()], vec![Arc::new(Node::group(NodeId(3), vec![square.clone(), blank.clone()]))]] {
            let (_, plain) = envelope_content_boxes(&content, Affine::IDENTITY).unwrap();
            assert!(close(plain, Rect::new(10.0, 10.0, 110.0, 60.0), 1e-6), "{plain:?}");
            let half = half_stroked_box(&content).unwrap();
            assert!(close(half, want, 1e-6), "{half:?}");
            let painted = painted_box(&content).unwrap();
            assert!(close(painted, want, 1e-6), "{painted:?}");
        }
        // With nothing else in the envelope, the type keeps its laid-out box.
        assert_eq!(half_stroked_box(&[blank]), Some(laid));
    }

    /// A side of what contents paint within a ten-thousandth of a point of their geometric box's is
    /// that side, inside it or out: the two boxes measure the same outline two ways. Further inside,
    /// there is no box; further out, it counts.
    #[test]
    fn a_side_within_the_slack_of_the_geometric_box_is_that_side() {
        let plain = Rect::new(10.0, 20.0, 110.0, 70.0);
        let painted = Rect::new(8.0, 20.0 + 1e-9, 112.0, 72.0);
        assert_eq!(painted_margin(painted, plain), Some([0.0, 0.04, 0.02, 0.02]));
        assert_eq!(painted_margin(Rect::new(8.0, 20.001, 112.0, 72.0), plain), None);
        assert_eq!(painted_margin(plain, plain), None);
        let half = [0.04_f32, 0.04, 0.02, 0.02];
        assert!(same_box(half, [0.04 + 1e-7, 0.04, 0.02, 0.02], plain));
        assert!(!same_box(half, [0.041, 0.04, 0.02, 0.02], plain));
    }
}
