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
//! distorted art on plain lines, and the plugin's `XP`. VectorCraft writes Keep Stroke Weight
//! (`VectorCraftKeepStrokeWeight`) when it is on. In files without the key, the reader recognizes
//! the option by the drawn art. In Edit Contents, the group holds the contents and the dictionary
//! holds the mesh. If a mesh or top object draws its contents at the right size but in a different
//! place, the reader also tries moving its grid onto the drawn art. A top
//! object's outline is the edge of its one-patch mesh. A warp's mesh is a grid of its shape. A warp that
//! was scaled keeps its contents at their first size in the file: the reader scales them to where the
//! warp has the shape of the grid. A warp that doesn't come out as drawn with that either opens as a mesh
//! envelope on that grid where that does. Symbol instances in the contents are drawn as their symbols' art, and the envelope maps from the
//! box of that art where the drawn art does ([`super::envelope_symbols`]). An envelope whose parts don't
//! read, or that doesn't come out as drawn, keeps its drawn art.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::PathData;
use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::live::{
    CornerAxes, EnvelopeKind, EnvelopeMap, EnvelopeOptions, GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, PreserveShape, default_fidelity,
    envelope_content_boxes, envelope_content_boxes_with, envelope_margin_lengths, envelope_stroke_margin,
};
use vectorcraft_doc::random_transform::{flag, num, number};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, CustomArrowhead, Document, Effect, ImageBlob, Knockout, LayerColor, LineCap, Node, NodeId, NodeKind,
    PatternDef, Scaling, StrokeAlign, StrokeLayer, SymbolBoxes, TransformedMasks,
};
use vectorcraft_effects::EffectWork;
use vectorcraft_render::Rendered;

use super::envelope_symbols::Shown;
use super::image_look::without_raster_effects;
use super::masked_type::{Around, InMask, compared_in_masks, fits, objects_in_masks, replace_in_masks, with_looks_in};
use super::obj::{Obj, V};
use super::read::{mask_for_look, put_mask};
use crate::import::native::compare::{MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE, compare_scale, differ, differ_in_colour, differ_on_black};

/// The plugin that writes envelopes.
pub const PLUGIN: &str = "Adobe Deform Plugin"; // brand-ok: the plugin name the files use
/// The editing-data key for Keep Stroke Weight.
pub const KEEP_STROKE_WEIGHT_KEY: &str = "VectorCraftKeepStrokeWeight";
/// The note for an envelope that keeps its drawn art.
pub const DRAWN: &str = "an envelope VectorCraft couldn't read as a live envelope comes in as its drawn art";
/// The note for an envelope of type, which keeps its drawn art with its type hidden (unless the
/// text document gives the type nothing, which a note of its own then says).
pub const TYPE_DRAWN: &str = "type in an envelope comes in as the envelope's drawn art, not as editable type";
/// The note for warped type that keeps its drawn art, before how many.
pub const WARPED_TYPE_DRAWN: &str = "warped text objects that came in as drawn art, not as editable type";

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
/// The most envelopes, images and text objects with a Warp, and paths with a Warp or with an effect that
/// reshapes one of their fills or strokes, one import draws to check; more keep their drawn art.
pub const MAX_CHECKED: usize = 256;
/// The most comparisons with pages those checks, and those of [`MAX_DASH_CHECKS`] on type in opacity
/// masks, make in one import, one for each page an object is on ([`drawn_alike`]), the comparisons of
/// the other objects in opacity masks ([`WarpedType::settle_masked`]) among them; an object that needs
/// more keeps its drawn art.
pub const MAX_PAGE_COMPARISONS: usize = 4 * (MAX_CHECKED + MAX_DASH_CHECKS);
/// The most objects whose strokes have dashes aligned to corners or one centered width array that
/// one import draws to check against their drawn looks (apart from [`MAX_CHECKED`]); more keep
/// their drawn looks.
pub const MAX_DASH_CHECKS: usize = 256;
/// The most that geometry effects make in one reading of a file's editing data to compare objects with
/// their drawn looks, all its comparisons together ([`EffectWork::work_out`]): VectorCraft's own limit,
/// 16 times what they may make of one path. An object that needs more than is left keeps its drawn
/// look. Data read again, for its color mode say, starts with all of it, as with [`MAX_CHECKED`]: what
/// an earlier reading spent doesn't keep an object from opening live. Each drawing of an object counts,
/// and so does measuring what an envelope of type paints ([`painted_of`]). Measuring an object's bounds
/// before its first drawing doesn't, nor where a moved grid belongs ([`moved_onto`]). Outlines compared
/// without drawing them have a limit of their own (`read::ops`' `OutlineWork`), and so have the effects
/// under a brush ([`super::brush::ChecksLeft`]).
const OPEN_WORK: EffectWork = EffectWork::new(32_000_000, 128_000_000);
/// The most they make for the same comparisons in one save: a quarter of [`OPEN_WORK`], as opening
/// can compare an object more than once (with the look of an envelope it is in, too).
const SAVE_WORK: EffectWork = EffectWork::new(8_000_000, 32_000_000);
/// The most objects with a Transform that makes copies, of the object or of one of its fills or strokes,
/// that one reading of a file's editing data draws to check against their drawn looks (apart from
/// [`MAX_CHECKED`] and [`MAX_DASH_CHECKS`]); more keep their drawn looks.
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
        let Some(left) = self.after(object, appearance, |dash| &dash.pattern) else { return false };
        *self = left;
        true
    }

    /// What is left once an import has drawn `object` as a file written from it holds it: with its
    /// dash patterns as they are written ([`crate::ai_ops::written_dashes`]). `None` when it doesn't fit.
    pub fn after_written(self, object: &Node) -> Option<Self> {
        self.after(object, &object.appearance, |dash| crate::ai_ops::written_dashes(dash).unwrap_or(&dash.pattern))
    }

    /// What is left after drawing `object` with `appearance`, its dash patterns as `list` gives them.
    /// With no object left, its arrowheads and parts aren't counted.
    fn after(self, object: &Node, appearance: &Appearance, list: fn(&vectorcraft_doc::Dash) -> &[f64]) -> Option<Self> {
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
    copies_by(&appearance.effects)
}

/// [`copies`] for the Transforms among `effects`, those of an object or of one fill or stroke.
pub(super) fn copies_by(effects: &[Effect]) -> usize {
    // A cast from a float past the range of `usize` gives its end.
    let made = effects.iter().filter(|e| transforms(e)).filter_map(|e| number(&e.params, "copies"));
    made.fold(1usize, |all, n| all.saturating_mul((n as usize).saturating_add(1))) - 1
}

/// The fills and strokes of `appearance` that show and paint.
fn shown_rows(appearance: &Appearance) -> impl Iterator<Item = &AppearanceItem> {
    appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none())
}

/// Does a fill or stroke of `appearance` that shows have a Transform of its own that makes copies?
pub(super) fn copies_rows(appearance: &Appearance) -> bool {
    shown_rows(appearance).any(|i| copies_by(i.effects()) > 0)
}

/// [`copies_rows`] for a fill or stroke that draws something: one at 0% opacity draws no copy to check.
pub(super) fn draws_copies_of_rows(appearance: &Appearance) -> bool {
    shown_rows(appearance).any(|i| i.opacity() > 0.0 && copies_by(i.effects()) > 0)
}

/// Does `drawn`, the drawn look of an object with `appearance`, paint each fill and stroke that
/// `appearance` shows as often as its own Transforms repeat it, the bottom one first and all its copies
/// in one paint, its own ([`paints_as`])? Copies less than a pixel apart look alike with one more or one
/// fewer, so they are counted. An appearance without such copies ([`draws_copies_of_rows`]) isn't counted.
pub(super) fn draws_row_copies(appearance: &Appearance, drawn: &Node) -> bool {
    if !draws_copies_of_rows(appearance) {
        return true;
    }
    let mut painted = vec![];
    shown_paints(drawn, &mut painted);
    let mut left = painted.as_slice();
    for row in shown_rows(appearance).filter(|i| i.opacity() > 0.0) {
        let times = copies_by(row.effects()).saturating_add(1);
        let Some((copies, above)) = left.split_at_checked(times) else { return false };
        if copies.windows(2).any(|pair| !alike_unplaced(pair[0], pair[1])) || copies.first().is_some_and(|drawn| !paints_as(row.paint(), drawn)) {
            return false;
        }
        left = above;
    }
    left.is_empty()
}

/// Can a fill or stroke in paint `row` have drawn `drawn`? Solid colors show within a tenth of each channel of each
/// other, as the two can be written in different color models. Gradients aren't of two swatches: their stops can be
/// written apart. Patterns, whose placement and name a drawn look can change, count as alike.
fn paints_as(row: &Paint, drawn: &Paint) -> bool {
    match (row, drawn) {
        (Paint::Solid { color: a, .. }, Paint::Solid { color: b, .. }) => a.to_rgb().into_iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() <= 0.1),
        (Paint::Gradient(a), Paint::Gradient(b)) => a.swatch.is_none() || b.swatch.is_none() || a.swatch == b.swatch,
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

/// Are `a` and `b` one paint, wherever each places its gradient, which a Transform can move along?
fn alike_unplaced(a: &Paint, b: &Paint) -> bool {
    match (a, b) {
        (Paint::Gradient(a), Paint::Gradient(b)) => a.gradient == b.gradient && a.swatch == b.swatch,
        (a, b) => a == b,
    }
}

/// The paint of each fill and stroke of the paths and compound paths in `n` that show, at an opacity
/// above 0, in the order they are drawn, added to `paints`.
fn shown_paints<'a>(n: &'a Node, paints: &mut Vec<&'a Paint>) {
    match n.kind {
        _ if !n.visible || n.opacity <= 0.0 => {}
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            paints.extend(shown_rows(&n.appearance).filter(|i| i.opacity() > 0.0).map(AppearanceItem::paint));
        }
        _ => n.children().into_iter().flatten().for_each(|c| shown_paints(c, paints)),
    }
}

/// What drawing `object` once with `appearance` takes ([`painted_parts`]).
pub(super) fn painted_work(object: &Node, appearance: &Appearance) -> usize {
    painted_parts(object, appearance, |dash| &dash.pattern)
}

/// What drawing path, compound path or group `n` once with `appearance` takes, with the copies that the
/// Transforms of its fills and strokes make: the anchors of each
/// outline that a fill or stroke paints, the entries of a stroke's dash pattern as often as it
/// repeats along that outline, and the anchors of its arrowheads on every subpath. A stroke with a
/// width profile or inside or outside the path counts [`OUTLINED_STROKE`] times, and one with a brush
/// for more than any import draws: it is compared without the brushes of [`Shared`]. A compound path's
/// subpaths are painted by its own appearance, and a group's members by theirs and by the group's own
/// fills and strokes. Every object counts for at least 1. A dash pattern is counted as `list` gives it.
fn painted_parts(n: &Node, appearance: &Appearance, list: fn(&vectorcraft_doc::Dash) -> &[f64]) -> usize {
    let parts = match &n.kind {
        NodeKind::Path { path, .. } => appearance.items.iter().filter(|i| !i.paint().is_none()).fold(0usize, |all, i| {
            let painted = match i {
                AppearanceItem::Stroke(s) if s.brush.is_some() => usize::MAX,
                AppearanceItem::Stroke(s) => {
                    let dashes = s.dash.as_ref().filter(|d| d.is_dashed()).map_or(0, |d| dash_entries(path, list(d), d.align_corners));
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
            all.saturating_add(painted.saturating_mul(copies_by(i.effects()).saturating_add(1)))
        }),
        NodeKind::Compound { children, .. } => children.iter().fold(0usize, |all, c| all.saturating_add(painted_parts(c, appearance, list))),
        _ => {
            let members = n.children().into_iter().flatten().fold(0usize, |all, c| all.saturating_add(painted_parts(c, &c.appearance, list)));
            let paints = appearance.items.iter().any(|i| !i.paint().is_none());
            if paints { members.saturating_add(parts_by_group(n, appearance, list)) } else { members }
        }
    };
    parts.max(1)
}

/// What the fills and strokes of `appearance`, a group's own, take to paint the outlines in `n`, the
/// group or a member of it, at any depth ([`painted_parts`]).
fn parts_by_group(n: &Node, appearance: &Appearance, list: fn(&vectorcraft_doc::Dash) -> &[f64]) -> usize {
    match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => painted_parts(n, appearance, list),
        _ => n.children().into_iter().flatten().fold(0usize, |all, c| all.saturating_add(parts_by_group(c, appearance, list))),
    }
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

/// How much one reading of a file's editing data checks objects whose effect moves an opacity mask,
/// gradients, patterns or other effects along with their outline against their drawn looks (apart
/// from [`MAX_CHECKED`]): each such object counts once, and so does each object in it that has one
/// of these or paints under a mask or an effect in it. VectorCraft's own limit. More keep their
/// drawn looks.
pub(crate) const MAX_MOVE_CHECKS: usize = 512;
/// The fewest pixels an object must ink in a comparison for a fault in it to show
/// ([`moved_alike`]).
const MIN_INKED: f64 = 16.0;
/// How far a channel of a pixel (0 to 255) may be off among neighbors that are off too when a moved
/// object is compared ([`moved_alike`]).
const MOVED_LEVELS: u8 = 4;

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// How many objects [`MAX_DASH_CHECKS`] counts have been drawn on this thread to check them
    /// against their looks.
    pub static DASH_CHECKS_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// [`OPEN_WORK`] for the imports made on this thread.
    pub static OPEN_WORK_LIMIT: std::cell::Cell<EffectWork> = const { std::cell::Cell::new(OPEN_WORK) };
    /// [`SAVE_WORK`] for the saves made on this thread.
    pub static SAVE_WORK_LIMIT: std::cell::Cell<EffectWork> = const { std::cell::Cell::new(SAVE_WORK) };
    /// The raster effects resolution of the latest drawn-look comparison on this thread.
    #[cfg(test)]
    pub(super) static LAST_COMPARISON_PPI: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// [`OPEN_WORK`], what a new import has left.
fn open_work() -> EffectWork {
    #[cfg(any(test, feature = "work-count"))]
    {
        OPEN_WORK_LIMIT.get()
    }
    #[cfg(not(any(test, feature = "work-count")))]
    {
        OPEN_WORK
    }
}

/// [`SAVE_WORK`], what a new save has left.
pub fn save_work() -> EffectWork {
    #[cfg(any(test, feature = "work-count"))]
    {
        SAVE_WORK_LIMIT.get()
    }
    #[cfg(not(any(test, feature = "work-count")))]
    {
        SAVE_WORK
    }
}

/// The most rows or columns of a mesh read (Make with Mesh's own limit).
const MAX_GRID: u32 = 50;
/// How far, in points over width and height together, a saved size may lie from the contents'
/// bounds with their strokes and still count as that box.
const SAVED_SIZE_SLACK: f64 = 0.5;
/// How far, as a share of the diagonal of a warp's saved grid, the warp at the grid's size may lie from
/// the grid at any place checked and still count as the warp the grid was made from
/// ([`scaled_to_grid`]). A grid that VectorCraft writes follows its warp within a third of that.
const GRID_SLACK: f64 = 3e-3;
/// The smallest meaningful difference in points when fitting a warp to its saved grid.
const GRID_FIT_EPSILON: f64 = 0.01;
/// How unlike the scales across and down may be, as a share of the larger, and still count as one.
const EVEN_SCALE_SLACK: f64 = 1e-3;
/// The most a warp's contents are scaled up or down to its saved grid ([`scaled_to_grid`]).
pub const MAX_CONTENT_SCALE: f64 = 1e3;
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
/// [`MAX_ANY`] for a path or compound path with a visible stroke under a Twist ([`moved_alike`]).
/// Files hold the drawn look of a twisted stroke in whole points, so more pixels along its edges
/// differ. The patches of differing pixels keep to [`MAX_SOLID`].
const MAX_TWISTED: f64 = 0.2;
/// The length of an envelope's longer side, in points, below which [`fitted_any`] allows more.
const FITTED_SIZE: f64 = 150.0;

/// The share of the inked pixels in `region` that may differ at all for an envelope that doesn't come
/// out as drawn any other way. Files save an envelope's drawn art as curves fitted to within a
/// fraction of a point at any size, so the edges of a small one differ in a larger share of its
/// pixels: up to 1.6 times [`MAX_ANY`]. Whole patches may differ no more than in a large one
/// ([`MAX_SOLID`]).
pub(crate) fn fitted_any(region: Rect) -> f64 {
    MAX_ANY * (FITTED_SIZE / region.width().max(region.height()).max(1.0)).clamp(1.0, 1.6)
}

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
        bounds_shift: [0.0; 4],
        keep_stroke_weight: bit(0) && matches!(o.get(KEEP_STROKE_WEIGHT_KEY), Some([V::Num(on), V::Name(ty)]) if *on == 1.0 && ty == "Bool"),
    };
    Some((options, fidelity))
}

/// The margins of contents with the bounds `plain`, and `stroked` with their strokes, when the size the
/// file saves for them (`AIDeformArtWidthKey`, `AIDeformArtHeightKey`) matches `stroked` within
/// [`SAVED_SIZE_SLACK`] and lies nearer it than `plain`. The saved size is in art space, and `scale`
/// takes it to the contents' space (a Large Canvas copy read at its declared scale). None without that
/// size, or for contents with neither a width nor a height.
pub(super) fn saved_margin(o: &Obj, stroked: Rect, plain: Rect, scale: f64) -> Option<[f32; 4]> {
    let saved = |key: &str| match o.nums(key).as_slice() {
        [v] if v.is_finite() => Some(*v * scale).filter(|v| v.is_finite()),
        _ => None,
    };
    let (w, h) = (saved("AIDeformArtWidthKey")?, saved("AIDeformArtHeightKey")?);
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
/// on the type object itself do not count. `None` when nothing in it has bounds.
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

/// [`Painted`] for envelope `kind` with Distort Appearance; `None` without it and where
/// [`painted_margin`] gives none. [`TypeKept::Budget`] where the geometry effects of its contents
/// need more than `work` has left: then nothing is measured.
fn painted_of(kind: &NodeKind, work: &mut EffectWork) -> Result<Option<Painted>, TypeKept> {
    let NodeKind::Envelope { content, options, .. } = kind else { return Ok(None) };
    if !options.distort_appearance {
        return Ok(None);
    }
    for c in content {
        work.work_out(c).ok_or(TypeKept::Budget)?;
    }
    let Some((_, plain)) = envelope_content_boxes(content, Affine::IDENTITY) else { return Ok(None) };
    let margin = painted_box(content).and_then(|painted| painted_margin(painted, plain));
    Ok(margin.map(|margin| Painted { plain, margin }))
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

/// [`live_on_saved_grid`] from parts that [`live`] still needs.
pub(super) fn saved_grid(o: &Obj, before: &Option<Node>, inner: &[Node], scale: f64) -> Option<NodeKind> {
    if is_warp(o) { live_on_saved_grid(o, before.clone(), inner.to_vec(), scale) } else { None }
}

/// Warp `live`, read from its dictionary ([`live`]), with its contents scaled to the size at which it
/// has the shape of `grid`, the mesh envelope on the grid its editing data saves ([`saved_grid`]). Files
/// keep the contents of a warp that was scaled at their first size, and scale its grid and its drawn
/// art. Contents with strokes have several ways, in the order to try them: with all strokes at their own
/// weight, with only the strokes of type scaled, where paths have strokes too, and with all strokes
/// scaled, which Distort Appearance then bends. Empty for an envelope that isn't a warp, where the warp
/// has the grid's place and size already, and where it has another shape than the grid at every size.
/// Type, and strokes that bend, are only scaled evenly.
pub(super) fn scaled_to_grid(live: &NodeKind, grid: &NodeKind) -> ScaledWays {
    let none = ScaledWays::default();
    let (NodeKind::Envelope { content, kind, options, .. }, NodeKind::Envelope { kind: grid, .. }) = (live, grid) else { return none };
    if !matches!(**kind, EnvelopeKind::Warp { .. }) {
        return none;
    }
    let Some((to_grid, resized)) = onto_grid(content, kind, *options, grid) else { return none };
    let (on_paths, on_type) = (content.iter().any(holds_stroke), content.iter().any(holds_type_stroke));
    let strokes = options.distort_appearance && on_paths;
    let [x, _, _, y, _, _] = to_grid.as_coeffs();
    let even = (x - y).abs() <= x.max(y) * EVEN_SCALE_SLACK;
    if !even && (strokes || content.iter().any(|c| super::blend::holds_type(c))) {
        return none;
    }
    let common = Scaling { patterns: options.patterns(), stretch_corners: true, ..Scaling::default() };
    let own_weight = Scaling { keep_type_strokes: true, ..common };
    let bent = Scaling { strokes: true, effects: Some(vectorcraft_effects::scale_effect), symbol_art_strokes: true, ..common };
    let scaled = |scaling: Scaling, keep: bool| {
        let mut masks = TransformedMasks::default();
        let mut kind = live.clone();
        if let NodeKind::Envelope { content, options, .. } = &mut kind {
            content.iter_mut().for_each(|c| Arc::make_mut(c).transform_with(to_grid, scaling, &mut masks));
            options.keep_stroke_weight |= keep;
        }
        kind
    };
    let mut ways = vec![scaled(own_weight, strokes)];
    if on_type && on_paths {
        ways.push(scaled(Scaling { keep_type_strokes: false, ..own_weight }, strokes));
    }
    let kept = strokes && options.keep_stroke_weight;
    if even && !kept && (on_paths || on_type) {
        ways.push(scaled(bent, false));
    }
    // A bend can follow the contents' width alone, so scaled unevenly the warp can have another shape.
    ways.retain(|way| lies_on_grid(way, grid));
    ScaledWays { ways, resized }
}

/// Does warp `way` have the shape of `grid`, within [`GRID_SLACK`]?
fn lies_on_grid(way: &NodeKind, grid: &EnvelopeKind) -> bool {
    let (NodeKind::Envelope { content, kind, options, .. }, EnvelopeKind::Mesh { rows, cols, .. }) = (way, grid) else { return false };
    let places = |kind: &EnvelopeKind| grid_places(content, kind, *options, (*rows, *cols));
    let Some((own, saved)) = places(kind).zip(places(grid)) else { return false };
    box_of(&saved).is_some_and(|b| farthest(&own, &saved, Affine::IDENTITY) <= grid_slack(b))
}

/// The ways to try a warp with its contents scaled to its saved grid ([`scaled_to_grid`]).
#[derive(Default)]
pub(super) struct ScaledWays {
    pub ways: Vec<NodeKind>,
    /// Whether resizing fits the grid much better than moving the warp alone.
    resized: bool,
}

impl ScaledWays {
    /// These ways, each made with `way`, and the `others` in the order to try them with `checks` checks
    /// left. The first `own` of the others are the warp as its data gives it. The scaled ways come first
    /// where the grid indicates a resize and every way can be checked. A fit that only moves the warp
    /// comes after the warp's own ways, as does a resize when checks are limited.
    pub fn in_order<T>(self, others: Vec<T>, own: usize, checks: usize, way: impl Fn(NodeKind) -> T) -> Vec<T> {
        let first = self.resized && checks >= self.ways.len().saturating_add(others.len());
        let at = if first { 0 } else { own.min(others.len()) };
        let mut all = others;
        all.splice(at..at, self.ways.into_iter().map(way));
        all
    }
}

/// The scale and move that take the contents `content` of warp `kind` with `options` to where the warp has
/// the shape of `grid`: the one between the boxes of the two shapes, where every place checked on the
/// warp, at the grid's lines and half way between them, then lies on the grid within [`GRID_SLACK`].
/// The flag indicates whether the grid calls for resizing the warp beyond just moving it.
/// `None` for a poor fit, a shape without a width or height, a scale past [`MAX_CONTENT_SCALE`], a warp
/// that lies on the grid already, or a fit that changes the warp by no more than [`GRID_FIT_EPSILON`].
fn onto_grid(content: &[Arc<Node>], kind: &EnvelopeKind, options: EnvelopeOptions, grid: &EnvelopeKind) -> Option<(Affine, bool)> {
    let EnvelopeKind::Mesh { rows, cols, .. } = grid else { return None };
    let places = |kind: &EnvelopeKind| grid_places(content, kind, options, (*rows, *cols));
    let (own, saved) = (places(kind)?, places(grid)?);
    let (from, to) = (box_of(&own)?, box_of(&saved)?);
    let slack = grid_slack(to);
    let distance = |a: Affine| farthest(&own, &saved, a);
    let off = distance(Affine::IDENTITY);
    let scale = [to.width() / from.width(), to.height() / from.height()];
    if off <= GRID_FIT_EPSILON || !scale.iter().all(|s| (1.0 / MAX_CONTENT_SCALE..=MAX_CONTENT_SCALE).contains(s)) {
        return None;
    }
    let to_grid = Affine::new([scale[0], 0.0, 0.0, scale[1], to.x0 - from.x0 * scale[0], to.y0 - from.y0 * scale[1]]);
    let fit = distance(to_grid);
    let changes = own.iter().any(|p| (to_grid * *p).distance(*p) > GRID_FIT_EPSILON);
    if fit > slack || !changes {
        return None;
    }
    // The writer's grid can differ slightly from its warp. A resize should explain the difference.
    let moved = distance(Affine::translate(to.center() - from.center()));
    let resized = moved > GRID_FIT_EPSILON && (moved > slack || moved > 10.0 * fit);
    Some((to_grid, resized))
}

/// The places on an envelope of `kind` around `content` with `options` where it is compared with a saved
/// grid of `rows` and `cols`: at the grid's lines and half way between them, row by row.
fn grid_places(content: &[Arc<Node>], kind: &EnvelopeKind, options: EnvelopeOptions, (rows, cols): (u32, u32)) -> Option<Vec<Point>> {
    let map = EnvelopeMap::new(content, kind, Affine::IDENTITY, options)?;
    // Four places a side at least: a warp's curves are cubics.
    let (down, across) = ((2 * rows).max(4), (2 * cols).max(4));
    let share = |i: u32, n: u32| f64::from(i) / f64::from(n);
    Some((0..=down).flat_map(|r| (0..=across).map(move |c| (share(c, across), share(r, down)))).map(|(u, v)| map.at(u, v)).collect())
}

/// The longest distance from a point of `from`, mapped by `a`, to the point of `to` with its index;
/// infinite when one of them isn't finite.
fn farthest(from: &[Point], to: &[Point], a: Affine) -> f64 {
    from.iter().zip(to).fold(0.0_f64, |largest, (p, q)| {
        let d = (a * *p).distance(*q);
        if d.is_finite() { largest.max(d) } else { f64::INFINITY }
    })
}

/// How far a warp may lie from a saved grid with the box `grid` and still count as having its shape.
fn grid_slack(grid: Rect) -> f64 {
    grid.width().hypot(grid.height()) * GRID_SLACK
}

/// The box of `points`, which are all finite; `None` otherwise.
fn box_of(points: &[Point]) -> Option<Rect> {
    let first = *points.first()?;
    points.iter().all(|p| p.is_finite()).then(|| points.iter().fold(Rect::from_points(first, first), |b, p| b.union_pt(*p)))
}

/// Does `c`, an object in an envelope's contents, hold a path with a stroke, itself or in an opacity
/// mask, or a symbol instance, whose art can have one?
fn holds_stroke(c: &Arc<Node>) -> bool {
    let can_stroke = |n: &Node| match n.kind {
        NodeKind::Text(_) => false,
        NodeKind::SymbolInstance { .. } => true,
        _ => n.appearance.has_drawn_stroke(),
    };
    let mut any = false;
    vectorcraft_doc::swatches::walk_with_masks(c, &mut |n| any |= can_stroke(n));
    any
}

/// Does `c`, an object in an envelope's contents, hold type with a stroke, on its characters or of the
/// whole object, itself or in an opacity mask?
fn holds_type_stroke(c: &Arc<Node>) -> bool {
    let mut any = false;
    vectorcraft_doc::swatches::walk_with_masks(c, &mut |n| {
        any |= matches!(n.kind, NodeKind::Text(_)) && (n.appearance.has_drawn_stroke() || n.char_stroke_outsets() != Vec2::ZERO);
    });
    any
}

/// Envelope `kind` with the strokes of its contents' paths at their own weight
/// ([`EnvelopeOptions::keep_stroke_weight`]), as files draw them, for an envelope with Distort
/// Appearance that holds a path with a stroke ([`holds_stroke`]); `None` otherwise.
pub(super) fn unbent_strokes(kind: &NodeKind) -> Option<NodeKind> {
    let NodeKind::Envelope { content, options, .. } = kind else { return None };
    if !options.distort_appearance || options.keep_stroke_weight || !content.iter().any(holds_stroke) {
        return None;
    }
    let mut kind = kind.clone();
    if let NodeKind::Envelope { options, .. } = &mut kind {
        options.keep_stroke_weight = true;
    }
    Some(kind)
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
        let boxes = envelope_content_boxes(&content, Affine::IDENTITY);
        options.bounds_margin = boxes.and_then(|(stroked, plain)| saved_margin(o, stroked, plain, scale)).unwrap_or_default();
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
            // Axes along the page draw what the saved corners draw, and turn with the envelope.
            EnvelopeKind::TopObject { path: outline(rows, cols, &pts)?, corners: Some(corners), axes: Some(CornerAxes::PAGE) }
        }
        _ => return None,
    };
    Some(NodeKind::Envelope { content, kind: Box::new(kind), fidelity, editing, options, frame: Box::default() })
}

/// Document settings and assets used to compare art: the patterns and image blobs, and the brushes
/// on the strokes of type compared with its look ([`Brushes`], [`super::brushed_type`]).
pub(super) struct Shared<'a> {
    pub(super) patterns: &'a [PatternDef],
    pub(super) images: &'a BTreeMap<String, ImageBlob>,
    pub(super) brushes: &'a [vectorcraft_brush::Brush],
    /// The document's raster effects resolution in pixels per inch.
    pub(super) ppi: f64,
}

/// The brushes of a document, read the first time type with a brushed stroke is compared with its look.
#[derive(Debug, Default)]
struct Brushes(Option<Vec<vectorcraft_brush::Brush>>);

impl Brushes {
    /// The brushes of `doc`, the same document each time, that the strokes of `text` paint with.
    fn on(&mut self, doc: &Document, text: &Node) -> Vec<vectorcraft_brush::Brush> {
        let named = |i: &AppearanceItem| match i {
            AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => s.brush.clone(),
            _ => None,
        };
        let names: BTreeSet<String> = text.appearance.items.iter().filter_map(named).collect();
        if names.is_empty() {
            return vec![];
        }
        let all = self.0.get_or_insert_with(|| vectorcraft_brush::library(doc));
        all.iter().filter(|b| names.contains(&b.name)).cloned().collect()
    }
}

/// A document of `node` alone, on a layer with id `layer`, with the patterns and images it shows and
/// the shared brushes.
fn alone(node: &Node, layer: NodeId, shared: &Shared<'_>) -> Document {
    let mut doc = Document::new(1.0, 1.0);
    doc.raster_effects_ppi = shared.ppi;
    let mut l = Node::layer(layer, "", LayerColor::Preset(0));
    if let Some(c) = l.children_mut() {
        c.push(Arc::new(node.clone()));
    }
    doc.layers = vec![Arc::new(l)];
    doc.patterns = shared.patterns.to_vec();
    add_images(&mut doc, shared);
    if !shared.brushes.is_empty() {
        vectorcraft_brush::store(&mut doc, shared.brushes);
    }
    doc
}

/// Gives `doc` the shared images that it shows.
fn add_images(doc: &mut Document, shared: &Shared<'_>) {
    let mut keys = vec![];
    doc.visit_images(|_, im| keys.push(im.key.clone()));
    for k in keys {
        if let Some(blob) = shared.images.get(&k) {
            doc.images.insert(k, blob.clone());
        }
    }
}

/// [`alone`] with the symbols that the instances in `node` show.
fn alone_with(node: &Node, layer: NodeId, shared: &Shared<'_>, symbols: Option<&Shown>) -> Document {
    let mut doc = alone(node, layer, shared);
    if let Some(symbols) = symbols {
        symbols.put_in(&mut doc);
        add_images(&mut doc, shared);
    }
    doc
}

/// How many pixels long the lengths that make a stroke what it is ([`WeighedStroke::least`]) must be
/// where it is compared with its drawn look: VectorCraft's own limit. In a thinner line or a finer
/// dash pattern, widths or dashes unlike the look's differ too little to tell apart.
const MIN_WIDTH_PIXELS: f64 = 2.0;

/// The variable-width stroke of an object compared with its drawn look, or the stroke of type with
/// dashes aligned to corners or an Art brush: the differences are weighed against the pixels where
/// it shows, so the object's other paints, over it or under it, don't hide widths, dashes or brush
/// art unlike the look's. A group with drawn looks put back in it is weighed against those looks the
/// same way (`read::member_looks`): then they are what `with` has and `without` doesn't paint, under
/// the group's effects, and `least` is infinite. A path drawn with brush pieces beside other paint
/// uses the same comparison, with and without the brush pieces under the same mask.
pub(super) struct WeighedStroke {
    /// The object, shown, with the paint being weighed. For a stroke built by [`Self::new`], only
    /// reshaping effects count, and the stroke is at half opacity and has no arrowheads.
    pub(super) with: Node,
    /// The same with the weighed paint removed or at zero opacity.
    pub(super) without: Node,
    /// The shortest length of the stroke that must show: its width where it is widest (that of its
    /// brush's art, with an Art brush) and, when its dashes are what is compared, its shortest dash
    /// and gap ([`shortest_dash`]).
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
        differing(&alone(&self.with, layer, shared), &alone(&self.without, layer, shared), region, scale, None).map_or(0, |(any, ..)| any)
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

/// Does `appearance` have a stroke with a paint, shown or hidden, whose dashes are aligned to corners
/// and path ends? A file holds no stroke without a paint, so one of those takes no check.
pub fn aligns_dashes(appearance: &Appearance) -> bool {
    let aligned = |s: &StrokeLayer| !s.paint.is_none() && s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed());
    appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if aligned(s)))
}

/// Would type `text` of `doc`, outside threads, with a stroke that has dashes aligned to corners and
/// path ends, open with its appearance when a file has `look` as its drawn look: its outlines as its
/// geometry effects leave them, with its strokes as the file has them? This is the comparison
/// [`WarpedType::settle_dashed`] makes when that file is opened, without the effects that a drawn look
/// is written without. `None`, comparing nothing, where the reader would compare nothing either
/// ([`dashed_stroke`], before `look` is made) and leave the look, and without a look. What geometry
/// effects make for it is taken from `work`; with less left than that, the type doesn't open so.
pub fn dashed_type_opens_live(doc: &Document, text: &Node, look: impl FnOnce() -> Option<Node>, work: &mut EffectWork) -> Option<bool> {
    // Weighed without the mask, as the reader weighs it.
    let live = bare(text);
    let stroke = dashed_stroke(&live, &live.appearance)?;
    Some(opens_as_look(doc, &live, look()?, Some(&stroke), work))
}

/// [`dashed_type_opens_live`] for a path or compound path `object`, which is compared with its look
/// when the file's reader comes to it, however fine its dashes are and on however many strokes. One
/// whose Transform makes copies is compared by [`copied_alike`].
pub fn dashed_path_opens_live(doc: &Document, object: &Node, look: Node, work: &mut EffectWork) -> bool {
    opens_as_look(doc, &bare(object), look, None, work)
}

/// `n` shown, opaque, in the Normal mode and without its opacity mask, which a file has on the object
/// and not on its look.
fn bare(n: &Node) -> Node {
    let mut out = n.clone();
    (out.visible, out.opacity, out.blend) = (true, 1.0, BlendMode::Normal);
    if out.extras().mask.is_some() {
        out.extras_mut().mask = None;
    }
    out
}

/// Does `live`, an object of `doc` that is [`bare`], draw as `drawn`, the look a file has for it,
/// without the effects of the look ([`warped_alike`] with `weighed`, or [`copied_alike`] for an object
/// other than type whose Transform makes copies)? What geometry effects make for it is taken from
/// `work`.
fn opens_as_look(doc: &Document, live: &Node, mut drawn: Node, weighed: Option<&WeighedStroke>, work: &mut EffectWork) -> bool {
    strip_effects(&mut drawn);
    let drawn = bare(&drawn);
    let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
    // No object has this id: it only holds the object on a layer.
    let layer = NodeId(u64::MAX);
    let mut spent = Spent::with_work(*work);
    let alike = match copies(&live.appearance) {
        made if made > 0 && !matches!(live.kind, NodeKind::Text(_)) => copied_alike(live, &drawn, made, weighed, layer, &shared, &mut spent),
        _ => warped_alike(live, &drawn, weighed, layer, &shared, &[], &mut spent),
    };
    *work = spent.work;
    alike
}

/// Take the effects off `n`, off its fills and strokes and off what is in it.
fn strip_effects(n: &mut Node) {
    if !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty()) {
        n.appearance.effects.clear();
        n.appearance.items.iter_mut().for_each(|i| i.effects_mut().clear());
    }
    for c in n.children_mut().into_iter().flatten() {
        strip_effects(Arc::make_mut(c));
    }
}

/// How much the Transforms among `effects`, in order, scale a stroke's width and dashes: the mean
/// scale of each with Scale Strokes & Effects on and, once an Outline Stroke has made them a shape,
/// the smaller scale of each with Transform Objects on. Of the copies one makes, the smallest counts.
fn strokes_scale<'a>(effects: impl IntoIterator<Item = &'a Effect>) -> f64 {
    let (mut scale, mut outlined) = (1.0, false);
    for e in effects.into_iter().filter(|e| e.visible) {
        outlined |= e.id == "path.outlineStroke";
        let objects = flag(&e.params, "objects", true);
        let applies = if outlined { objects } else { flag(&e.params, "strokes", false) };
        if e.id != "distort.transform" || !applies {
            continue;
        }
        let of = |key: &str| (num(&e.params, key, 100.0) / 100.0).abs();
        let (h, v) = (of("scaleH"), of("scaleV"));
        let once = if outlined { h.min(v) } else { (h * v).sqrt() };
        scale *= match vectorcraft_doc::random_transform::copies(&e.params) as i32 {
            0 => once,
            copies => once.powi(copies).min(1.0),
        };
    }
    scale
}

/// A new renderer for one object or its drawn look, at most about 400 pixels a side ([`compare_scale`]).
/// It draws on the calling thread: an import can make thousands of these, and starting worker threads
/// for each takes longer than drawing.
fn look_renderer() -> vectorcraft_render::Renderer {
    let mut renderer = vectorcraft_render::Renderer::new();
    renderer.threads = 0;
    renderer
}

/// How `live` and `drawn`, drawn over `region` at `scale`, differ: the pixels that differ in
/// lightness or colour, seen on white or on black (each is drawn on its own: white art shows only on
/// black), those whose neighbours all differ too (where one draws something the other doesn't, not
/// an edge drawn a little apart), and the pixels either inks. `None` when they can't be drawn.
/// With `levels`, a pixel among such neighbors differs when one of its channels does by more.
fn differing(live: &Document, drawn: &Document, region: Rect, scale: f64, levels: Option<u8>) -> Option<(usize, usize, usize)> {
    let (x, y) = (rendered(live, region, scale)?, rendered(drawn, region, scale)?);
    if x.width != y.width || x.height != y.height {
        return None;
    }
    let (w, h) = (x.width as usize, x.height as usize);
    let (xs, ys) = (x.pixels.as_chunks::<4>().0, y.pixels.as_chunks::<4>().0);
    let differs: Vec<bool> = xs.iter().zip(ys).map(|(p, q)| looks_apart(p, q)).collect();
    let inked = xs.iter().zip(ys).filter(|(p, q)| p[3] > 8 || q[3] > 8).count();
    let any = differs.iter().filter(|d| **d).count();
    let patches: Vec<bool> = match levels {
        Some(most) => xs.iter().zip(ys).map(|(p, q)| p.iter().zip(q).any(|(a, b)| a.abs_diff(*b) > most)).collect(),
        None => differs,
    };
    let at = |i: usize, j: usize| patches.get(j * w + i).copied().unwrap_or(false);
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
    let drawn = look_renderer().render_region_with(doc, region, scale, &opts);
    (drawn.width > 0 && drawn.height > 0).then_some(drawn)
}

/// Do two pixels differ in lightness or colour, seen on white or on black?
fn looks_apart(p: &[u8; 4], q: &[u8; 4]) -> bool {
    differ(p, q) || differ_in_colour(p, q) || differ_on_black(p, q)
}

/// The shares of a page, of pixels that differ at all and of those whose neighbors all differ too,
/// that type under a Warp always has beside live envelopes, images with a Warp or Transforms and
/// compared paths ([`bends_path`]): a quarter of what the page check allows, however much the others,
/// compared first, spent of their half ([`Spent`]). The page check itself leaves the box of such type's
/// look out ([`super::Structure::restyled`]).
const TYPE_SHARES: (f64, f64) = (MAX_DIFFERENCE / 4.0, MAX_SOLID_DIFFERENCE / 4.0);

/// The shares of a page that the compared paths and compound paths ([`bends_path`]) always have
/// together, as [`TYPE_SHARES`] are the type's: an eighth of what the page check allows. A save can't
/// tell how much of the page the objects before a path spent, so it counts on no more than this beside
/// them ([`WarpedTypeSave::new`]).
const PATH_SHARES: (f64, f64) = (MAX_DIFFERENCE / 8.0, MAX_SOLID_DIFFERENCE / 8.0);

/// The differences from their drawn art that the live envelopes, the warped type and, in opacity masks,
/// the type with dashes aligned to corners and the objects checked against their drawn looks
/// ([`WarpedType::masked`]) of one import may add up to on each page the art may be
/// compared with, as shares of that page drawn as the page check draws it: half of what that check
/// allows ([`MAX_DIFFERENCE`], [`MAX_SOLID_DIFFERENCE`]), or up to seven eighths where the shares kept
/// for warped type and compared paths are taken ([`TYPE_SHARES`], [`PATH_SHARES`]), so they never make the
/// file open from its PDF part instead. Each page has its own share.
#[derive(Clone, Debug)]
pub(crate) struct Spent {
    /// Each page with the shares of it spent so far: of pixels that differ at all, and of those
    /// whose neighbors all differ too.
    pub(super) pages: Vec<(Rect, f64, f64)>,
    /// What the paths under a Warp spent of those shares ([`Self::for_path`]).
    pub(super) paths: Vec<(Rect, f64, f64)>,
    /// How many comparisons with pages have been made ([`MAX_PAGE_COMPARISONS`]).
    pub(super) compared: usize,
    /// What geometry effects may still make for the comparisons ([`OPEN_WORK`]).
    pub(super) work: EffectWork,
    /// Was the last comparison not made, or not finished, as the effects of what was compared need
    /// more than was left?
    pub(super) refused: bool,
}

impl Default for Spent {
    fn default() -> Self {
        Self { pages: vec![], paths: vec![], compared: 0, work: open_work(), refused: false }
    }
}

impl Spent {
    /// Nothing spent of the pages, with `work` left for geometry effects.
    pub(super) fn with_work(work: EffectWork) -> Self {
        Self { work, ..Self::default() }
    }

    /// What the geometry effects of `live` and `drawn`, and of the tiles of `patterns` that they paint
    /// with, take, spent for one drawing of them, before they are compared; or the comparison's answer
    /// where nothing needs to be drawn: `true` when neither paints ([`paints`]), `false` when the
    /// effects need more than is left.
    fn begin(&mut self, live: &Node, drawn: &Node, patterns: &[PatternDef]) -> Result<EffectWork, bool> {
        self.refused = false;
        // Neither has any paint (type with no fill and no stroke, its drawn art the outlines unpainted):
        // both draw nothing, so they draw alike and add nothing to what the page check sees. Their
        // shapes aren't compared. Art that paints, however faintly, is compared.
        if !paints(live, 0) && !paints(drawn, 0) {
            return Err(true);
        }
        // A drawn look can hold objects read live before it, with effects of their own.
        let mut one = |n: &Node| Some(self.work.work_out(n)?.plus(self.tiles(n, patterns)?));
        let cost = one(live).and_then(|cost| one(drawn).map(|more| cost.plus(more)));
        self.refused = cost.is_none();
        cost.ok_or(false)
    }

    /// What the geometry effects in the tiles that `n` paints with take, once for each pattern, of
    /// those in the tiles' own art too; spent as [`EffectWork::work_out`] spends it.
    fn tiles(&mut self, n: &Node, patterns: &[PatternDef]) -> Option<EffectWork> {
        let mut cost = EffectWork::new(0, 0);
        let (mut names, mut drawn) = (vec![], BTreeSet::new());
        pattern_names(n, &mut names);
        while let Some(name) = names.pop() {
            let Some(tile) = patterns.iter().find(|p| p.name == name) else { continue };
            if !drawn.insert(name) {
                continue;
            }
            for art in &tile.art {
                cost = cost.plus(self.work.work_out(art)?);
                pattern_names(art, &mut names);
            }
        }
        Some(cost)
    }

    /// What the geometry effects in the art of `symbols` that the instances in `n` draw take, for every
    /// instance, with those of its tiles; spent as [`Self::begin`] spends it.
    fn in_symbols(&mut self, n: &Node, symbols: &Shown, patterns: &[PatternDef]) -> Option<EffectWork> {
        let mut cost = EffectWork::new(0, 0);
        for art in symbols.art_in(n) {
            let own = self.work.work_out(art).and_then(|own| Some(own.plus(self.tiles(art, patterns)?)));
            self.refused = own.is_none();
            cost = cost.plus(own?).plus(self.in_symbols(art, symbols, patterns)?);
        }
        Some(cost)
    }

    /// Spend what the geometry effects of `a` and `b` take, as [`Self::begin`] does, for one drawing of
    /// both: `false` when it is more than is left.
    fn pays(&mut self, a: &Node, b: &Node, patterns: &[PatternDef]) -> bool {
        !matches!(self.begin(a, b, patterns), Err(false))
    }

    /// Spend `cost` for extra drawings only if the full cost fits.
    pub(super) fn again(&mut self, cost: EffectWork) -> bool {
        self.refused = !self.work.take(cost);
        !self.refused
    }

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

    /// Does `compare` find that a path or compound path under a Warp draws as its drawn look, with what
    /// is left of each page or, where that is more, of the paths' own [`PATH_SHARES`] of it? `compare`
    /// is given the shares to add to, as [`warped_alike`] takes them.
    pub(super) fn for_path(&mut self, compare: impl FnOnce(&mut Self) -> bool) -> bool {
        let mut own = Self { pages: std::mem::take(&mut self.paths), ..Self::default() };
        let mut beside = self.clone();
        for (page, any, solid) in &mut beside.pages {
            let (own_any, own_solid) = own.on(*page);
            *any = any.min(MAX_DIFFERENCE / 2.0 - (PATH_SHARES.0 - own_any).max(0.0));
            *solid = solid.min(MAX_SOLID_DIFFERENCE / 2.0 - (PATH_SHARES.1 - own_solid).max(0.0));
        }
        // `compare` changes the shares of the pages it compares, or adds pages after the others.
        let before = beside.pages.clone();
        let alike = compare(&mut beside);
        (self.compared, self.work, self.refused) = (beside.compared, beside.work, beside.refused);
        if alike {
            for (i, &(page, any, solid)) in beside.pages.iter().enumerate() {
                let was = before.get(i).map_or((0.0, 0.0), |&(_, any, solid)| (any, solid));
                if (any, solid) == was {
                    continue;
                }
                let (own_was, all_was) = (own.on(page), self.on(page));
                let (any, solid) = (any - was.0, solid - was.1);
                own.set(page, own_was.0 + any, own_was.1 + solid);
                self.set(page, all_was.0 + any, all_was.1 + solid);
            }
        }
        self.paths = own.pages;
        alike
    }

    /// Leave type under a Warp at least [`TYPE_SHARES`] of every page.
    fn keep_type_shares(&mut self) {
        for (_, any, solid) in &mut self.pages {
            (*any, *solid) = (any.min(MAX_DIFFERENCE / 2.0 - TYPE_SHARES.0), solid.min(MAX_SOLID_DIFFERENCE / 2.0 - TYPE_SHARES.1));
        }
    }
}

/// Add the names of the patterns that `n`, what it holds and its opacity masks paint with to `names`.
fn pattern_names(n: &Node, names: &mut Vec<String>) {
    vectorcraft_doc::swatches::visit_node_paints(n, &mut |paint| {
        if let vectorcraft_color::Paint::Pattern { pattern, .. } = paint {
            names.push(pattern.clone());
        }
    });
}

/// The comparisons a save makes of paths and type under a Warp with their drawn looks: the ones the
/// reader makes when the file is opened, of paths as it reads the layers and of type afterwards
/// ([`WarpedType::settle_with`]), with what the file's envelopes and images with a Warp or
/// Transforms, which are compared before the type, are expected to leave.
#[derive(Debug)]
pub struct WarpedTypeSave {
    /// The pages the art may be compared with, in the document.
    pages: Vec<Rect>,
    /// The type's own shares of those pages, and the comparisons with pages used or kept.
    spent: Spent,
    /// The paths' own, as `spent` holds the type's.
    paths: Spent,
    /// `spent` with the type last compared, when it draws alike.
    tried: Option<Spent>,
    /// `paths` with the path last compared, when it draws alike. The opacity mask of type compared and
    /// not yet written can hold paths, so the two are apart.
    tried_path: Option<Spent>,
    /// How many more objects may be drawn to compare them, written live or not ([`MAX_CHECKED`]).
    left: usize,
    /// How many more objects of type may be written live: the checks that the envelopes, images and
    /// paths don't take.
    room: usize,
    /// How many comparisons with pages were made, for type and paths written live or not
    /// ([`MAX_PAGE_COMPARISONS`]).
    compared: usize,
    /// How many comparisons with pages the envelopes, images and paths on the layers take
    /// ([`Self::left_for_masks`]).
    on_layers: usize,
    /// What geometry effects may still make for the comparisons, of what is written live or not
    /// ([`SAVE_WORK`]).
    pub work: EffectWork,
    /// The document's brushes.
    brushes: Brushes,
}

/// What the paths of a save had of the pages before one was written ([`WarpedTypeSave::path_written`]);
/// `None` when that path took nothing.
#[derive(Debug)]
pub struct PathShares(Option<Spent>);

/// The pages the art of a save may be compared with, of `boxes` in the document: two of them within half
/// a point of each other are one page.
pub fn compared_pages(boxes: impl IntoIterator<Item = Rect>) -> Vec<Rect> {
    let mut pages: Vec<Rect> = vec![];
    for page in boxes {
        let same = |p: &Rect| [p.x0 - page.x0, p.y0 - page.y0, p.x1 - page.x1, p.y1 - page.y1].iter().all(|d| d.abs() <= 0.5);
        if !pages.iter().any(same) {
            pages.push(page);
        }
    }
    pages
}

/// How many of the [`MAX_PAGE_COMPARISONS`] an object that draws in `reach` takes: one for each of
/// `pages` it is on.
pub fn page_comparisons(pages: &[Rect], reach: Rect) -> usize {
    pages.iter().filter(|page| on_page(around(reach), **page).is_some()).count()
}

impl WarpedTypeSave {
    /// The comparisons of a file with the pages of `boxes` ([`compared_pages`]), and an envelope or
    /// image with a Warp or Transforms for each of `others`: the box it draws in, or `None` for one
    /// that may be on any page. `paths` are the boxes of the paths compared ([`bends_path`]). For each
    /// of both, a check and a comparison with every page it is on are kept from the type. Type on a
    /// page with any of those has [`TYPE_SHARES`] of it, as in [`WarpedType::settle_with`]. The paths have
    /// half of what the comparisons may differ by on a page, or [`PATH_SHARES`] of one that one of
    /// `others` is on, whatever those differ by, and the comparisons `others` leave.
    pub fn new(boxes: impl IntoIterator<Item = Rect>, others: &[Option<Rect>], paths: &[Option<Rect>]) -> Self {
        Self::with_definitions(boxes, others, paths, 0)
    }

    /// Like [`Self::new`], with `definitions` additional images or envelopes that reserve checks and
    /// page comparisons for type. The mask budget counts only the page comparisons for `others` and `paths`.
    pub fn with_definitions(boxes: impl IntoIterator<Item = Rect>, others: &[Option<Rect>], paths: &[Option<Rect>], definitions: usize) -> Self {
        let pages = compared_pages(boxes);
        let room = MAX_CHECKED.saturating_sub(others.len().saturating_add(paths.len()).saturating_add(definitions));
        let (mut spent, mut own) = (Spent::default(), Spent::default());
        let mut on_layers = 0usize;
        for &page in &pages {
            let there = |boxes: &[Option<Rect>]| boxes.iter().filter(|b| on_page(b.map_or(page, around), page).is_some()).count();
            let (before, warped) = (there(others), there(paths));
            on_layers = on_layers.saturating_add(before + warped);
            let before = before.saturating_add(if on_page(page, page).is_some() { definitions } else { 0 });
            // With no room and no paths, nothing is compared.
            if room == 0 && paths.is_empty() {
                continue;
            }
            let reserved = before.saturating_add(warped);
            if reserved > 0 {
                spent.compared = spent.compared.saturating_add(reserved);
                spent.set(page, MAX_DIFFERENCE / 2.0, MAX_SOLID_DIFFERENCE / 2.0);
            }
            // One limit holds the comparisons with every page, with a path on it or not.
            own.compared = own.compared.saturating_add(before);
            if warped > 0 {
                // A path draws alike while the page's share stays at half of the limit.
                let shares = if before > 0 { PATH_SHARES } else { (MAX_DIFFERENCE / 4.0, MAX_SOLID_DIFFERENCE / 4.0) };
                own.set(page, MAX_DIFFERENCE / 2.0 - shares.0, MAX_SOLID_DIFFERENCE / 2.0 - shares.1);
            }
        }
        spent.keep_type_shares();
        Self {
            pages,
            spent,
            paths: own,
            tried: None,
            tried_path: None,
            left: MAX_CHECKED,
            room,
            compared: 0,
            on_layers,
            work: save_work(),
            brushes: Brushes::default(),
        }
    }

    /// How many of the [`MAX_PAGE_COMPARISONS`] the envelopes, images and paths on the layers, and the
    /// type with `typed` of them, leave for the objects in opacity masks, which the reader compares last
    /// ([`WarpedType::settle_masked`]).
    pub fn left_for_masks(&self, typed: usize) -> usize {
        MAX_PAGE_COMPARISONS.saturating_sub(self.on_layers.saturating_add(typed))
    }

    /// How many more objects of type may be written live.
    #[cfg(any(test, feature = "work-count"))]
    pub fn room(&self) -> usize {
        self.room
    }

    /// The object of type last compared was written live.
    pub fn written(&mut self) {
        self.room = self.room.saturating_sub(1);
        if let Some(spent) = self.tried.take() {
            self.spent = spent;
        }
    }

    /// The path last compared is written live, with the objects of its opacity mask next. What the paths
    /// had before it is for [`Self::path_taken_back`].
    pub fn path_written(&mut self) -> PathShares {
        let before = self.tried_path.take().map(|spent| std::mem::replace(&mut self.paths, spent));
        PathShares(before)
    }

    /// The path that [`Self::path_written`] gave `before` for isn't in the file after all, nor is its
    /// opacity mask: the paths after it have what it and the paths in the mask took. The comparisons
    /// made still count against [`MAX_PAGE_COMPARISONS`].
    pub fn path_taken_back(&mut self, before: PathShares) {
        if let Some(spent) = before.0 {
            self.paths = spent;
        }
    }

    /// Does `path`, a path or compound path of `doc` that the reader compares ([`bends_path`]), draw as
    /// `look`, the art that baking left of it? They are compared as [`Self::opens_live`] compares type,
    /// and a look that paints nothing isn't the path's, as on opening. What the comparison spends counts
    /// once the path is [`Self::path_written`].
    pub fn path_opens_live(&mut self, doc: &Document, path: &Node, look: &Node, shown: bool) -> bool {
        self.tried_path = None;
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.tried_path = self.alike(doc, path, look, shown, self.paths.clone()).flatten();
        self.tried_path.is_some()
    }

    /// `spent` with the differences between `live`, an object of `doc`, and its drawn look `look`,
    /// without the effects that a drawn look is written without: `Some(None)` when they draw unlike.
    /// Both are compared shown and opaque, without the opacity mask, which the file writes on the
    /// object, and with the pages only when `shown`. `None` for a look that paints nothing, which is
    /// not compared. The comparisons made count against [`MAX_PAGE_COMPARISONS`] of their own, and what
    /// geometry effects make for them against [`SAVE_WORK`], written live or not.
    fn alike(&mut self, doc: &Document, live: &Node, look: &Node, shown: bool, mut spent: Spent) -> Option<Option<Spent>> {
        let brushes = self.brushes.on(doc, live);
        let (mut live, mut drawn) = (live.clone(), look.clone());
        without_effects(&mut drawn);
        distort_as_read(&mut live.appearance);
        write_dashes(&mut live);
        // The pieces that baking made of a hidden object are hidden as it is.
        if !drawn.visible {
            show_members(&mut drawn);
        }
        for n in [&mut live, &mut drawn] {
            (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
            if n.extras().mask.is_some() {
                n.extras_mut().mask = None;
            }
        }
        if !paints(&drawn, 0) {
            return None;
        }
        let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &brushes, ppi: doc.raster_effects_ppi };
        let on: &[Rect] = if shown { &self.pages } else { &[] };
        let kept = spent.compared;
        let before = kept.max(self.compared);
        (spent.compared, spent.work) = (before, self.work);
        let alike = warped_alike(&live, &drawn, None, NodeId(u64::MAX), &shared, on, &mut spent);
        self.work = spent.work;
        let made = spent.compared.saturating_sub(before);
        self.compared = self.compared.saturating_add(made);
        spent.compared = kept.saturating_add(made);
        Some(alike.then_some(spent))
    }

    /// Does `text`, type of `doc` under a Warp, draw as `look`, its outlines as baking left them,
    /// without the effects that a drawn look is written without? Both are compared shown and opaque,
    /// without the opacity mask, which the file writes on the type, and with the pages only when
    /// `shown`: the type and all that holds it are. The type is drawn as it is read back: a Free
    /// Distort with the map the reader gives every one, and its dash patterns as they are written. A
    /// look that paints nothing is not compared. What the comparison spends counts once the type is
    /// [`Self::written`], and the comparisons made count against [`MAX_PAGE_COMPARISONS`] of their own
    /// whether it is or not.
    pub fn opens_live(&mut self, doc: &Document, text: &Node, look: &Node, shown: bool) -> bool {
        self.tried = None;
        if self.left == 0 || self.room == 0 {
            return false;
        }
        self.left -= 1;
        let Some(tried) = self.alike(doc, text, look, shown, self.spent.clone()) else { return true };
        self.tried = tried;
        self.tried.is_some()
    }
}

/// Give every Free Distort of `appearance` the map that a style's have once they are read: the file
/// holds no map version.
fn distort_as_read(appearance: &mut Appearance) {
    let own = appearance.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
    for e in appearance.effects.iter_mut().chain(own).filter(|e| e.id == "distort.freeDistort") {
        if let Some(params) = e.params.as_object_mut() {
            params.insert("version".into(), vectorcraft_effects::WARP_NET.into());
        }
    }
}

/// Take the effects off `n`, its fills and strokes and what is in it.
fn without_effects(n: &mut Node) {
    if !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty()) {
        n.appearance.effects.clear();
        n.appearance.items.iter_mut().for_each(|i| i.effects_mut().clear());
    }
    for c in n.children_mut().into_iter().flatten() {
        without_effects(Arc::make_mut(c));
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

/// A text object whose style has a stroke with dashes aligned to corners and path ends, or strokes
/// with an Art brush. It is in the document as plain type over its drawn look until it is laid out
/// ([`WarpedType::settle_dashed`]).
#[derive(Debug)]
pub(super) struct DashedLook {
    /// The id of its slot.
    pub(super) slot: NodeId,
    /// The id of its drawn look, which stays where the type doesn't draw as it: `None` for type with
    /// an Art brush whose look was empty, which left the document.
    pub(super) look: Option<NodeId>,
    /// Whether the look drew the characters as type of its own, which it no longer holds.
    pub(super) characters: bool,
    /// The name of its style.
    pub(super) style: String,
    /// The slot, with the appearance, transparency and graphic style that the type takes.
    pub(super) styled: Arc<Node>,
    /// How many strokes with an Art brush it has, each of which takes one of
    /// [`super::MAX_BRUSHED_TYPE`]: 0 for type with aligned dashes.
    pub(super) brushed: usize,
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
    /// The import has no check left, or its geometry effects need more than the import has left for
    /// them ([`OPEN_WORK`]).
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

/// The text objects read with a Warp, dashes aligned to corners or an Art brush, the envelopes of type
/// and the objects in opacity masks checked against their drawn looks, and what the import has left of
/// the budgets for checks ([`drawn_alike`]). Type is laid out, and what shows is known, after the layers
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
    /// The images whose alpha channel is their opacity mask, those in the looks included.
    pub(super) alpha_masked: HashSet<NodeId>,
    /// The images of [`Self::masked`] whose drawn looks hold their shadows, glows, feathers and blurs too.
    pub(super) shadows_in_look: HashSet<NodeId>,
    pub(super) envelopes: Vec<TypedEnvelope>,
    pub(super) checks: usize,
    pub(super) spent: Spent,
    /// The pages the art may be compared with, each with its own share of the budget ([`Spent`]).
    pub(super) pages: Vec<Rect>,
    /// Whether those pages draw the layers that show and don't print ([`Self::compared`]). They draw no
    /// template layer ([`Around::draws`]).
    pub(super) non_printing: bool,
    /// [`super::Structure::type_clips`]: type in an envelope's contents clips its clipping group too.
    pub(super) type_clips: HashMap<NodeId, NodeId>,
    /// The envelopes of type that may open live in layers built without a page, by their place
    /// among them ([`Self::open_alone`]): none when `None`.
    pub(super) alone: Option<BTreeSet<usize>>,
}

impl WarpedType {
    /// Keeps envelope contents for type settlement if a page comparison is available or [`Self::open_alone`] enabled standalone settlement.
    fn keeps_envelopes(&self, compared: bool) -> bool {
        compared || self.alone.is_some()
    }

    /// Are envelopes of type waiting for their type?
    pub(crate) fn has_envelopes(&self) -> bool {
        !self.envelopes.is_empty()
    }

    /// The art these keep beside the document's, each with the ID of the object it can replace: the drawn
    /// looks of warped type, the slots of type with dashes aligned to corners, the drawn looks of objects in
    /// opacity masks, and the parts of the envelopes of type that [`Self::compared`] keeps for this value of
    /// `compared`.
    pub(crate) fn owned_art(&self, compared: bool) -> impl Iterator<Item = (NodeId, &Node)> {
        let kept = if self.keeps_envelopes(compared) { self.envelopes.as_slice() } else { &[] };
        let looks = self.looks.iter().map(|l| (l.slot, &l.look));
        let dashed = self.dashed.iter().map(|d| (d.slot, &*d.styled));
        let masked = self.masked.iter().map(|(&id, art)| (id, art));
        let envelopes = kept.iter().flat_map(|e| e.before.iter().chain(&e.inner).map(move |art| (e.drawn, art)));
        looks.chain(dashed).chain(masked).chain(envelopes)
    }

    /// Discard art saved for objects that left the document.
    pub(crate) fn discard_removed(&mut self, removed: &HashSet<NodeId>) {
        self.looks.retain(|l| !removed.contains(&l.slot));
        self.dashed.retain(|d| !removed.contains(&d.slot));
        self.masked.retain(|id, _| !removed.contains(id));
        self.envelopes.retain(|e| !removed.contains(&e.drawn));
    }

    /// Keeps waiting envelopes for layers `compared` with a page or configured by [`Self::open_alone`].
    /// Otherwise, any waiting envelopes keep their drawn art and hidden type, and [`TYPE_DRAWN`]
    /// is added to `notes` once. The page draws the layers that show and don't print where
    /// `non_printing`; what is on a layer that it doesn't draw takes none of its share.
    pub(crate) fn compared(mut self, compared: bool, non_printing: bool, notes: &mut Vec<String>) -> Self {
        self.non_printing = non_printing;
        if !self.keeps_envelopes(compared) && !std::mem::take(&mut self.envelopes).is_empty() && !notes.iter().any(|n| n == TYPE_DRAWN) {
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

    /// The art that goes into the layers only once the type is laid out: what the envelopes of type
    /// are made of, and the saved looks of the type read with a Warp.
    pub(crate) fn waiting_art(&mut self) -> impl Iterator<Item = &mut Node> {
        let envelopes = self.envelopes.iter_mut().flat_map(|e| e.before.iter_mut().chain(&mut e.inner));
        envelopes.chain(self.looks.iter_mut().map(|l| &mut l.look))
    }

    /// The art of [`Self::waiting_art`], and the drawn looks of the objects of opacity masks.
    pub(crate) fn art_beside(&mut self) -> impl Iterator<Item = &mut Node> {
        let envelopes = self.envelopes.iter_mut().flat_map(|e| e.before.iter_mut().chain(&mut e.inner));
        envelopes.chain(self.looks.iter_mut().map(|l| &mut l.look)).chain(self.masked.values_mut())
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
        doc.layers.iter().for_each(|l| collect_shown(l, Around::layers(self.non_printing), &mut shown));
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
        // grid the file saves for it: then it opens as a mesh envelope on that grid. Where the warp has
        // the grid's shape at another size, it is tried with its contents at that size too
        // ([`ScaledWays::in_order`]).
        let on_grid = saved_grid(&obj, &before, &inner, scale);
        let as_warp = live(&obj, before, inner, scale);
        let scaled = as_warp.as_ref().zip(on_grid.as_ref()).map(|(warp, grid)| scaled_to_grid(warp, grid)).unwrap_or_default();
        // With Distort Appearance, a file's envelope may map its type from its glyphs grown by half
        // their strokes' weight or from the glyphs alone, and for type the size the file saves for
        // that box is often out of date (not the size of the type there now): each is checked.
        // After all of those, each is checked mapping from what its type paints, where that box is
        // another: it is measured only when such a check comes and one is left.
        let kinds: Vec<NodeKind> = as_warp.into_iter().chain(on_grid).collect();
        if kinds.is_empty() {
            return Err(TypeKept::Read);
        }
        // The strokes of paths beside the type are checked at their own weight after that.
        let unbent: Vec<NodeKind> = kinds.iter().filter_map(unbent_strokes).collect();
        let each = kinds.iter().chain(&unbent);
        let as_kind = |k: &NodeKind| std::iter::once(Way::As(k.clone())).chain(with_strokes(k).map(Way::As));
        let mut ways: Vec<Way> = each.flat_map(as_kind).collect();
        // The warp's own ways come before those on its grid.
        let own = if scaled.ways.is_empty() { 0 } else { kinds.first().map_or(0, |k| as_kind(k).count()) };
        ways.extend(kinds.into_iter().chain(unbent).map(Way::Painted));
        let spare = self.checks.saturating_sub(waiting + self.looks.len());
        let ways = scaled.in_order(ways, own, spare, Way::As);
        // What the type paints, measured once: the kinds share their contents.
        let mut painted: Option<Option<Painted>> = None;
        let (id, layer) = (doc.alloc_id(), doc.alloc_id());
        // Compared without the effects of its art style, which both would draw: an envelope without
        // type is compared before its style is read.
        let bare = |n: &mut Node| {
            (n.visible, n.opacity) = (true, 1.0);
            if !n.appearance.effects.is_empty() {
                n.appearance.effects.clear();
            }
        };
        let mut plain = art.clone();
        bare(&mut plain);
        let pages: Vec<Rect> = if shown.contains(&drawn) { self.pages.clone() } else { vec![] };
        let (mut alike, mut nearest) = (None, Nearest::default());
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
                Way::Painted(base) => {
                    let measured = match painted {
                        Some(measured) => measured,
                        None => painted_of(&base, &mut self.spent.work)?,
                    };
                    painted = Some(measured);
                    match measured.and_then(|p| as_painted(&base, &p)) {
                        Some(kind) => kind,
                        None => continue,
                    }
                }
            };
            self.checks -= 1;
            i += 1;
            let mut envelope = art.clone();
            (envelope.id, envelope.kind) = (id, kind);
            let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
            let mut live_one = envelope.clone();
            bare(&mut live_one);
            match drawn_alike(&live_one, &plain, layer, &shared, &pages, &mut self.spent, MAX_ANY) {
                Ok(()) => {
                    alike = Some(envelope);
                    break;
                }
                Err(near) => nearest.keep(near, &envelope.kind),
            }
            if self.spent.refused {
                return Err(TypeKept::Budget);
            }
            if !again && let Some(kind) = moved_onto(&live_one, &plain) {
                moved.push(Way::As(kind));
            }
        }
        // The nearest way, where that is near enough for its size ([`fitted_any`]).
        if alike.is_none()
            && self.checks > waiting + self.looks.len()
            && let Some((any, kind)) = nearest.take()
        {
            self.checks -= 1;
            let mut envelope = art.clone();
            (envelope.id, envelope.kind) = (id, kind);
            let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
            let mut live_one = envelope.clone();
            bare(&mut live_one);
            alike = drawn_alike(&live_one, &plain, layer, &shared, &pages, &mut self.spent, any).is_ok().then_some(envelope);
            if self.spent.refused {
                return Err(TypeKept::Budget);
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
    /// became, and `grouped` the group that holds a slot's type and its look. Dashed type in
    /// `threaded` keeps its look, since the frames of a thread share one story, and so does dashed
    /// type past the last check. A threaded frame with an Art brush is compared with the part of the
    /// story it shows ([`super::brushed_type::flowed_frames`]), and type with one keeps its look once
    /// the brush art of those checks passes [`super::MAX_BRUSHED_ART`]. The box of a look that the page
    /// draws ([`undrawn`]) is left out of the comparisons with it (`restyled`).
    /// Dashed type in the art of opacity masks is settled the same way, in the order it was read among
    /// the rest and with the same checks: that in the masks of `doc`'s layers, and that in the masks of
    /// the art kept `aside` (each with how deep it would be). Its look's box stays in the comparisons
    /// with the page, which shows the masked object there, so the differences of type whose mask shows
    /// count against the share of the budget of each page it is on, as warped type's do
    /// ([`Self::settle_with`]). What takes a look's place nests no deeper. Type with an Art brush in a
    /// mask keeps its look.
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
        let made = |one: &DashedLook| made(one.slot).filter(|id| one.brushed > 0 || !threaded.contains(id));
        let dashed: Vec<(NodeId, DashedLook)> = std::mem::take(&mut self.dashed).into_iter().filter_map(|one| Some((made(&one)?, one))).collect();
        if dashed.is_empty() {
            return settled;
        }
        let undrawn = undrawn(doc);
        let mut shown = BTreeSet::new();
        doc.layers.iter().for_each(|l| collect_shown(l, Around::layers(self.non_printing), &mut shown));
        let framed: BTreeSet<NodeId> = dashed.iter().map(|(id, _)| *id).filter(|id| threaded.contains(id)).collect();
        let mut flowed = super::brushed_type::flowed_frames(doc, &framed);
        let brushes = if dashed.iter().any(|(_, d)| d.brushed > 0) { vectorcraft_brush::library(doc) } else { vec![] };
        let mut room = super::MAX_BRUSHED_ART;
        // What isn't among the layers' objects is in masks, and so are its look and the group of both.
        let on_layers = doc.index_paths(dashed.iter().map(|(id, _)| *id));
        let elsewhere: HashSet<NodeId> = dashed
            .iter()
            .filter(|(id, _)| !on_layers.contains_key(id))
            .flat_map(|(id, one)| [Some(*id), one.look, grouped.get(&one.slot).copied()])
            .flatten()
            .collect();
        let mut masked = if elsewhere.is_empty() { HashMap::new() } else { objects_in_masks(&doc.layers, aside, &elsewhere, self.non_printing) };
        let (mut live_in_masks, mut gone) = (HashMap::new(), HashSet::new());
        for (id, one) in dashed {
            let (in_mask, brushed) = (elsewhere.contains(&id), one.brushed > 0);
            let frame = flowed.remove(&id);
            let checked = if brushed { !in_mask && (frame.is_some() || !threaded.contains(&id)) } else { self.dash_checks > 0 };
            if !checked {
                continue;
            }
            let mut find = |id| if in_mask { masked.remove(&id) } else { on_layer(doc, id, &shown) };
            let Some(mut text) = find(id) else { continue };
            let look = one.look.map(find);
            if matches!(look, Some(None)) {
                continue;
            }
            let look = look.flatten();
            // A threaded frame is compared with the text it shows.
            if let Some(frame) = frame {
                text.node = frame;
            }
            let art = brushed.then_some((&*brushes, &mut room));
            if !self.draws_dashed(doc, &one, &text, look.as_ref(), in_mask && text.shown, art) {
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
                    gone.extend(one.look);
                }
                settled.live.push(id);
                continue;
            }
            if let Some(look) = look {
                let Ok(drawn) = doc.remove(look.node.id) else { continue };
                if look.shown && text.shown && !undrawn.contains(&look.node.id) && !undrawn.contains(&id) {
                    restyled.extend(shown_bounds(&drawn, None).and_then(|b| ClipBoxes::new(doc).cut(&doc.index_path(id)?, b)));
                }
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
    /// where the look drew them? `look` is `None` where it was empty and left the document. Type with
    /// aligned dashes takes one of the import's checks when they are drawn, and its differences count
    /// against the share of the budget of each page it is on when it `counts`. For type with an Art
    /// brush, `art` holds the document's brushes and what is left of [`super::MAX_BRUSHED_ART`].
    fn draws_dashed(
        &mut self,
        doc: &mut Document,
        dashed: &DashedLook,
        text: &InMask,
        look: Option<&InMask>,
        counts: bool,
        art: Option<(&[vectorcraft_brush::Brush], &mut usize)>,
    ) -> bool {
        let (place, text) = (text.place, &text.node);
        // The page's own type can come in with fills, strokes or effects.
        if !matches!(text.kind, NodeKind::Text(_)) || !text.appearance.items.is_empty() || !text.appearance.effects.is_empty() {
            return false;
        }
        // An empty look isn't in the document, and type that shows nothing draws as it.
        let Some(look) = look else { return super::brushed_type::shows_nothing(text) };
        let (Some((holder, at)), Some((look_holder, look_at))) = (place, look.place) else { return false };
        if holder != look_holder || look_at + 1 != at || !look.can_go {
            return false;
        }
        let look = &look.node;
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
        let mut live = plain.clone();
        live.appearance = dashed.styled.appearance.clone();
        // The comparison ignores the overprint that the text takes if its style is kept.
        if live.appearance.items.iter().any(|item| item.overprint()) {
            for item in &mut live.appearance.items {
                *item.overprint_mut() = false;
            }
        }
        let stroke = if art.is_some() {
            None
        } else {
            let Some(stroke) = dashed_stroke(&plain, &live.appearance) else { return false };
            self.dash_checks = self.dash_checks.saturating_sub(1);
            #[cfg(any(test, feature = "work-count"))]
            DASH_CHECKS_MADE.set(DASH_CHECKS_MADE.get() + 1);
            Some(stroke)
        };
        let layer = doc.alloc_id();
        let drawn = if dashed.characters {
            // The style paints all of its fills and strokes over the characters, or all under them.
            let mut both = [Arc::new(plain), Arc::new(look)];
            if dashed.styled.appearance.contents_at() > 0 {
                both.reverse();
            }
            Node::group(doc.alloc_id(), both.to_vec())
        } else {
            look
        };
        if let Some((brushes, room)) = art {
            let named = |name: &str| brushes.iter().find(|b| b.name == name);
            return super::brushed_type::draws_as_look(doc, &named, &live, &live.appearance, &drawn, layer, (room, &mut self.spent.work));
        }
        let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
        warped_alike(&live, &drawn, stroke.as_ref(), layer, &shared, if counts { &self.pages } else { &[] }, &mut self.spent)
    }

    /// Replace each warped text object of `doc` that doesn't draw as its saved look (or that the
    /// budget has no check left for) with that look: `made` gives the text object a slot became, and
    /// the object that is all the slot became, that text object or a group of its painted frame and
    /// it. The look draws the frame too, so it is compared with the group and takes the group's
    /// place, except where the text object in the group has an opacity mask of its own, which doesn't
    /// mask the frame: there the look takes the place of the text object alone. The file writes the
    /// opacity mask of what the look replaces on that and not on the look, so the two are compared
    /// without it, and the look takes it with the place where it needs it ([`mask_for_look`]). A text object in
    /// `threaded` stays type, since the frames of a thread share one story. A replaced object's box
    /// goes back into the comparisons with the page (out of `restyled`), and only what `doc` shows
    /// counts against the share of the budget of each page it is on, of which the type has at least
    /// [`TYPE_SHARES`]. Text objects in the art of opacity masks are settled the same way, in the order
    /// they were read among the others and within the same budget: those in the masks of `doc`'s
    /// layers, and those in the masks of the art kept `aside`, which can take its place in `doc` again (each with how deep it would be). There a look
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
        let Self { looks, checks, spent, pages, masked: waiting, alpha_masked, .. } = self;
        let looks = std::mem::take(looks);
        if !looks.is_empty() {
            spent.keep_type_shares();
        }
        let mut shown_ids = BTreeSet::new();
        doc.layers.iter().for_each(|l| collect_shown(l, Around::layers(non_printing), &mut shown_ids));
        // Type that draws nothing has no box in `restyled`: an equal one there is another object's.
        let undrawn = undrawn(doc);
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
        let mut brushes = Brushes::default();
        for ([text, id], WarpedLook { mut look, left_out, .. }) in looks {
            let in_mask = elsewhere.contains(&id);
            let found = if in_mask { masked.remove(&id) } else { on_layer(doc, id, &shown_ids) };
            let Some(InMask { node: whole, shown: shows, depth, clips, .. }) = found else { continue };
            let Some(text) = text_in(&whole, text).filter(|n| warps(&n.appearance)) else { continue };
            // The look would clip its group elsewhere than the letters do, or lose paint there, or have an
            // object taken apart that waits to be compared with its own look.
            let clips_apart = clips && !(draws_letters_alone(text) && clips_as_painted(&look, 0) && !holds_one_of(&look, waiting));
            let name = text.name.clone();
            let mask = mask_for_look(&look, &whole, alpha_masked);
            let mut alike = false;
            if *checks > 0 {
                *checks -= 1;
                let layer = doc.alloc_id();
                let brushes = brushes.on(doc, text);
                let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &brushes, ppi: doc.raster_effects_ppi };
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
            if let Some(mask) = mask {
                put_mask(&mut look, mask, alpha_masked);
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
                let left_out = left_out.filter(|_| shows && !undrawn.contains(&id));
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
    /// doesn't show, or that is in or on what the page doesn't draw (a layer, or an object at 0% opacity),
    /// takes no share, and one that shows only in others of them is compared as part of those
    /// ([`compared_in_masks`]). One whose place takes no other object ([`can_go`]), as where it clips the
    /// group around it, stays with what it holds, and so does one whose look would nest past the depth
    /// limit; what they differ by counts all the same. The shadows, glows, feathers and blurs of an image
    /// are left out of its comparison and of those of the objects that hold it
    /// ([`without_raster_effects`]), unless its drawn look holds them ([`Self::shadows_in_look`]).
    /// Returns how many were replaced.
    pub(crate) fn settle_masked(&mut self, doc: &mut Document, aside: &mut [(usize, &mut Node)]) -> usize {
        let masked = std::mem::take(&mut self.masked);
        if masked.is_empty() || self.pages.is_empty() {
            return 0;
        }
        let mut found = objects_in_masks(&doc.layers, aside, &masked.keys().copied().collect(), self.non_printing);
        let compared = compared_in_masks(&doc.layers, &masked, self.non_printing, &self.alpha_masked);
        let layer = doc.alloc_id();
        let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
        let mut looks = HashMap::new();
        // The images with such effects as their drawn looks show them, each with its opacity mask where the look
        // takes that too.
        let mut bare: HashMap<NodeId, Node> = HashMap::new();
        for (id, f) in &found {
            let Some(look) = masked.get(id).filter(|_| matches!(f.node.kind, NodeKind::Image(_))) else { continue };
            if !self.shadows_in_look.contains(id) && f.node.appearance.effects.iter().any(|e| !vectorcraft_effects::is_geometry(&e.id)) {
                let mut image = without_raster_effects(&f.node, &f.node.appearance);
                if let Some(mask) = mask_for_look(look, &f.node, &self.alpha_masked) {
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
            let mut drawn = look.clone();
            (drawn.visible, drawn.opacity, drawn.blend) = (true, 1.0, BlendMode::Normal);
            // The mask would be on either, so what it covers is compared too.
            let masks_look = mask_for_look(&look, &whole, &self.alpha_masked).is_some();
            take_place(&mut look, &whole, &self.alpha_masked);
            let stays = !can_go || !fits(&look, depth);
            // An image without its shadows, glows, feathers and blurs, and then with them.
            let without = bare.get(&id).cloned();
            let mut alike = false;
            for (shown, with_shadows) in without.into_iter().map(|image| (image, false)).chain([(whole, true)]) {
                let shown = with_looks_in(&shown, &mut bare).unwrap_or(shown);
                // The objects in it that come in as their looks, as they show outside it too, are those looks here.
                let mut live = with_looks_in(&shown, &mut looks).unwrap_or(shown);
                if masks_look {
                    live.extras_mut().mask = None;
                }
                (live.visible, live.opacity, live.blend) = (true, 1.0, BlendMode::Normal);
                alike = checks > 0 && alike_on_pages(&live, &drawn, layer, &shared, &self.pages, &mut self.spent, stays);
                checks = checks.saturating_sub(1);
                if alike {
                    // What holds the image is compared with it as it matched.
                    if with_shadows {
                        bare.remove(&id);
                    }
                    break;
                }
            }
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

/// `look`, the drawn look of `whole`, takes its place: its name, visibility, lock, transparency, text
/// wrap, attributes, perspective plane and, where the look needs it, opacity mask ([`mask_for_look`]).
/// `alpha_masked` has the images whose alpha channel is their opacity mask. The look keeps its own id.
pub(super) fn take_place(look: &mut Node, whole: &Node, alpha_masked: &HashSet<NodeId>) {
    if let Some(mask) = mask_for_look(look, whole, alpha_masked) {
        put_mask(look, mask, alpha_masked);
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

/// The symbols of a document, for measuring their instances ([`shown_bounds`]).
pub(crate) struct SymbolArt<'a> {
    boxes: SymbolBoxes<'a>,
    /// The names of the symbols whose art draws nothing ([`draws_nothing`]).
    empty: HashSet<&'a str>,
    /// Both of the symbols without the art at 0% opacity ([`without_clear_art`]), when any has some.
    clear: Option<(SymbolBoxes<'a>, HashSet<&'a str>)>,
    /// The names of the symbols whose art is plain ([`plain_art`]) and holds no instances.
    plain: HashSet<&'a str>,
}

impl<'a> SymbolArt<'a> {
    /// The symbols of `doc`; `clear` is what [`without_clear_art`] made of it.
    pub(crate) fn new(doc: &'a Document, clear: Option<&'a Document>) -> Self {
        fn named(doc: &Document, of: impl Fn(&Node) -> bool) -> HashSet<&str> {
            doc.symbols.iter().filter(|s| of(&s.art)).map(|s| s.name.as_str()).collect()
        }
        Self {
            boxes: doc.symbol_boxes(),
            empty: named(doc, draws_nothing),
            clear: clear.map(|doc| (doc.symbol_boxes(), named(doc, draws_nothing))),
            plain: named(doc, |art| plain_art(art, None)),
        }
    }

    /// The visual box of `n` ([`Node::visual_bounds_with`]). An instance of a symbol whose art draws
    /// nothing ([`draws_nothing`]) has none. `still`: nothing round `n` or in it moves what it draws
    /// ([`stays_put`]), so the art at 0% opacity in the symbols counts for nothing.
    fn measured(&self, n: &Node, still: bool) -> Option<Rect> {
        let (boxes, empty) = match &self.clear {
            Some((boxes, empty)) if still => (boxes, empty),
            _ => (&self.boxes, &self.empty),
        };
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if empty.contains(symbol.as_str()) => None,
            _ => n.visual_bounds_with(boxes),
        }
    }
}

/// `doc` with the members at 0% opacity of its symbols' plain art ([`plain_art`]) hidden, when it has
/// any: those of groups that don't paint along them, but for a clipping path, which clips all the same.
/// On the heap, as a document is large.
#[inline(never)]
pub(crate) fn without_clear_art(doc: &Document) -> Option<Box<Document>> {
    fn cleared(n: &Node) -> Option<Node> {
        let NodeKind::Group { children, .. } = &n.kind else { return None };
        if has_paint(n) {
            return None;
        }
        let clip = n.clipping_path_index();
        let mut new: Option<Node> = None;
        for (i, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
            let member = if c.visible && c.opacity <= 0.0 { Some(Node { visible: false, ..Node::clone(c) }) } else { cleared(c) };
            if let Some(member) = member
                && let Some(slot) = new.get_or_insert_with(|| n.clone()).children_mut().and_then(|held| held.get_mut(i))
            {
                *slot = Arc::new(member);
            }
        }
        new
    }
    let symbols: Vec<Option<Node>> = doc.symbols.iter().map(|s| if plain_art(&s.art, None) { cleared(&s.art) } else { None }).collect();
    if symbols.iter().all(Option::is_none) {
        return None;
    }
    let mut d = Box::new(doc.clone());
    // The box of an instance in the art of another symbol leaves out hidden members.
    d.keep_inline_sizes_of(doc);
    for (symbol, new) in d.symbols.iter_mut().zip(symbols) {
        if let Some(new) = new {
            symbol.art = Arc::new(new);
        }
    }
    Some(d)
}

/// Has `n` a fill or stroke that draws?
fn has_paint(n: &Node) -> bool {
    n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()
}

/// Does `n` clip without drawing anything: a path or compound path without paint, or a group of these
/// without a clipping path of its own?
fn is_bare(n: &Node) -> bool {
    let bare = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Group { children, clip: false } => children.iter().all(|c| is_bare(c)),
        _ => false,
    };
    bare && !has_paint(n)
}

/// Is `art` a group or layer that draws nothing: without members, or with only hidden ones, others like
/// it and a clipping path without paint?
fn draws_nothing(art: &Node) -> bool {
    match &art.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
            art.drawn_children().all(|c| !has_paint(art) && draws_nothing(c))
        }
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => match art.clipping_path_index() {
            Some(at) => {
                let empty = |(i, c): (usize, &Arc<Node>)| if i == at { is_bare(c) } else { !c.visible || draws_nothing(c) };
                !has_paint(art) && children.iter().enumerate().all(empty)
            }
            None => true,
        },
        _ => false,
    }
}

/// Does what `n` draws stay where its art is: no live effect in it but those painted round the art
/// (shadows, glows, feathers, blurs), and no symbol instance with a fill or stroke, which is drawn along
/// the symbol's art, or with changes of its own to that art, which can show more of it?
fn stays_put(n: &Node) -> bool {
    let moves = |e: &Effect| e.visible && !vectorcraft_effects::is_raster(&e.id);
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    !n.appearance.effects.iter().any(moves)
        && !n.appearance.items.iter().any(|i| i.effects().iter().any(moves))
        && !(instance && (has_paint(n) || !n.extras().symbol_overrides.is_empty()))
        && n.children().is_none_or(|c| c.iter().all(|c| stays_put(c)))
}

/// The visual box of what `n` draws when it shows, symbol instances measured by their art in `symbols`
/// ([`SymbolArt::measured`]); without `symbols`, where their art isn't known yet, they add nothing to it.
/// The hidden members of groups and of the layers in them, at any depth, add nothing to it either. One
/// at 0% opacity does only where a group round it has a fill or stroke that draws, which is drawn along
/// it. The template layers in it add nothing either, as no page draws them. When `n` holds only plain art
/// ([`plain_art`]), a clipping group in it whose clipping path paints nothing ([`is_bare`]) has the box of
/// what that path shows of the other members.
pub(crate) fn shown_bounds(n: &Node, symbols: Option<&SymbolArt>) -> Option<Rect> {
    /// The art measured: the symbols, and whether what it draws stays put ([`stays_put`]).
    #[derive(Clone, Copy)]
    struct Of<'a, 'b> {
        symbols: Option<&'a SymbolArt<'b>>,
        still: bool,
    }
    /// `n` with the template layers in it hidden; `None` when it has none. A clipping object gives a clipped
    /// group its box, and a template layer in one adds to the region it clips to, so those stay.
    fn without_templates(n: &Node) -> Option<Node> {
        let (NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. }) = &n.kind else { return None };
        let hidden = |c: &Node| if c.is_template() { Some(Node { visible: false, ..c.clone() }) } else { without_templates(c) };
        let changed: Vec<_> = children.iter().enumerate().filter_map(|(i, c)| Some((i, Arc::new(hidden(c)?)))).collect();
        (!changed.is_empty()).then(|| super::with_parts(n, None, changed))
    }
    fn measured(n: &Node, of: Of) -> Option<Rect> {
        match of.symbols {
            Some(symbols) => symbols.measured(n, of.still),
            None if matches!(n.kind, NodeKind::SymbolInstance { .. }) => None,
            None => n.visual_bounds(),
        }
    }
    /// `plain`: the object measured is plain art. `painted`: a group round `n` paints along its members.
    fn within(n: &Node, of: Of, plain: bool, painted: bool) -> Option<Rect> {
        if let NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } = n.kind {
            let painted = painted || has_paint(n);
            let shown = n.editing_children().iter().filter(|c| c.visible && (painted || c.opacity > 0.0));
            let shown = shown.map(|c| (c.as_ref(), within(c, of, plain, painted)));
            return n.visual_of_measured_members(shown, of.symbols.map(|s| &s.boxes));
        }
        let whole = measured(n, of);
        if plain && !painted && n.clips() { through(n, of, whole?) } else { whole }
    }
    /// The box of what `region` shows of plain art `n`.
    fn through(n: &Node, of: Of, region: Rect) -> Option<Rect> {
        let (members, region) = match &n.kind {
            // A path that paints nothing has a box all the same.
            _ if is_bare(n) => return None,
            NodeKind::Group { children, clip: false } if !has_paint(n) => (children, region),
            NodeKind::Group { children, clip: true } if !has_paint(n) && n.clipping_path().is_some_and(|c| is_bare(c)) => {
                (children, region.intersect(measured(n, of)?))
            }
            _ => return Some(measured(n, of)?.intersect(region)).filter(|b| b.area() > 0.0),
        };
        // The clipping path is bare, so it adds nothing here.
        let shown = members.iter().filter(|c| c.visible && c.opacity > 0.0);
        shown.filter_map(|c| through(c, of, region)).reduce(|a, b| a.union(b))
    }
    let shown = without_templates(n);
    let n = shown.as_ref().unwrap_or(n);
    within(n, Of { symbols, still: stays_put(n) }, plain_art(n, symbols), false)
}

/// Is `n` art whose box holds all that it draws: paths, compound paths, images, instances of the plain
/// symbols of `symbols` and groups of these, with no live effects, brushes or slots of type?
fn plain_art(n: &Node, symbols: Option<&SymbolArt>) -> bool {
    let measured = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => true,
        NodeKind::SymbolInstance { symbol, .. } => symbols.is_some_and(|s| s.plain.contains(symbol.as_str())),
        NodeKind::Group { .. } => !n.is_compound_shape() && super::slot_of(n.name.as_deref()).is_none(),
        _ => false,
    };
    let reaches = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()) || i.effects().iter().any(|e| e.visible);
    measured
        && !n.appearance.effects.iter().any(|e| e.visible)
        && !n.appearance.items.iter().any(reaches)
        && n.children().is_none_or(|c| c.iter().all(|c| plain_art(c, symbols)))
}

/// Add to `out` the ids of `n`, with `around` it, and what is in it, unless the page doesn't draw them
/// ([`Around::draws`]).
fn collect_shown(n: &Node, around: Around, out: &mut BTreeSet<NodeId>) {
    if around.draws(n) {
        out.insert(n.id);
        n.children().into_iter().flatten().enumerate().for_each(|(at, c)| collect_shown(c, around.child(n, at), out));
    }
}

/// The objects on `doc`'s layers that draw nothing on the page: those hidden or at 0% opacity, and all
/// that is in them. In a knockout group an object at 0% opacity still hides what is below it, so it
/// isn't one of them.
pub(crate) fn undrawn(doc: &Document) -> BTreeSet<NodeId> {
    fn walk(n: &Node, within: bool, knocks_out: bool, out: &mut BTreeSet<NodeId>) {
        let undrawn = within || !n.visible || (n.opacity <= 0.0 && !knocks_out);
        if undrawn {
            out.insert(n.id);
        }
        let knocks_out = n.knocks_out(knocks_out);
        n.children().into_iter().flatten().for_each(|c| walk(c, undrawn, knocks_out, out));
    }
    let mut out = BTreeSet::new();
    doc.layers.iter().for_each(|l| walk(l, false, false, &mut out));
    out
}

/// Can object `id` of `doc` go, or another take its place, with what holds it staying what it is
/// ([`can_go`])?
pub fn replaceable(doc: &Document, id: NodeId) -> bool {
    let Some((Some(parent), at, _)) = doc.position(id) else { return false };
    doc.node(parent).is_some_and(|p| can_go(p, at))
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
        clips: holder.is_some_and(|(p, at)| p.clipping_path_index() == Some(at)),
        can_go: holder.is_some_and(|(p, at)| can_go(p, at)),
    })
}

/// The text object `text` takes the appearance and the graphic style of its style with aligned dashes or
/// an Art brush.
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
        NodeKind::Layer { .. } => holder.clipping_path_index() != Some(at),
        NodeKind::Group { .. } => {
            holder.clipping_path_index() != Some(at) && !holder.is_compound_shape() && holder.extras().objects_on_path.is_none()
        }
        _ => false,
    }
}

/// Cuts the boxes of a document's objects to the clipping objects round them, measuring each once.
pub(crate) struct ClipBoxes<'a> {
    doc: &'a Document,
    /// The boxes measured, by the clipping object: `None` for one whose shape its box may not hold, and
    /// `Some(None)` for one that shows nothing.
    clips: HashMap<*const Node, Option<Option<Rect>>>,
}

impl<'a> ClipBoxes<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self { doc, clips: HashMap::new() }
    }

    /// What the clipping objects round the object at `path` ([`Document::index_path`]) leave of
    /// `bounds`: `None` when they leave nothing. Whether the layers and groups round it draw at all is
    /// for [`undrawn`] to tell. A clipping object whose shape its box may not hold leaves all of
    /// `bounds`: one with live effects, type on a path, whose box is the path's, point type that isn't
    /// laid out, whose box is a guess, and anything but paths, compound paths, other type and groups of
    /// these.
    pub(crate) fn cut(&mut self, path: &[usize], bounds: Rect) -> Option<Rect> {
        fn plain(n: &Node) -> bool {
            let measured = match &n.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } => true,
                NodeKind::Text(t) => match t.kind {
                    vectorcraft_doc::TextKind::Point => t.cached_bounds.is_some(),
                    vectorcraft_doc::TextKind::OnPath { .. } => false,
                    _ => true,
                },
                _ => false,
            };
            measured
                && !n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(AppearanceItem::effects)).any(|e| e.visible)
                && n.children().is_none_or(|c| c.iter().all(|c| plain(c)))
        }
        let (mut members, mut left) = (self.doc.layers.as_slice(), bounds);
        for step in path.windows(2) {
            let &[outer, at] = step else { return None };
            let outer = members.get(outer)?;
            members = outer.children()?;
            let Some(clip) = outer.clipping_path_index().filter(|i| *i != at).and_then(|i| members.get(i)) else { continue };
            let measured = self.clips.entry(Arc::as_ptr(clip)).or_insert_with(|| plain(clip).then(|| clip.clip_box(None)));
            if let Some(clip) = *measured {
                left = left.intersect(clip?);
                if left.area() <= 0.0 {
                    return None;
                }
            }
        }
        Some(left)
    }
}

/// `looks`, the boxes of drawn looks by the ids of the objects of `doc` that took their places, cut to
/// what shows of them ([`ClipBoxes::cut`]). One of an object that isn't on the layers stays as it is.
pub(super) fn clipped_looks(doc: &Document, looks: &[(NodeId, Rect)]) -> HashMap<NodeId, Rect> {
    if looks.is_empty() {
        return HashMap::new();
    }
    let paths = doc.index_paths(looks.iter().map(|(id, _)| *id));
    let mut clips = ClipBoxes::new(doc);
    let shown = |(id, b): &(NodeId, Rect)| Some((*id, paths.get(id).map_or(Some(*b), |p| clips.cut(p, *b))?));
    looks.iter().filter_map(shown).collect()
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

/// `text`, in the group `g` with nothing else to stay there, with the group's transparency, opacity mask,
/// visibility and lock. `None` when the group has more than those, or when both have a mask. The type
/// keeps its own knockout where the group has none set, and is hidden or locked where either is: the group
/// round a mask's art has no state of its own, and one that has the type's transparency holds type with none.
fn without_group(g: &Node, text: &Node) -> Option<Node> {
    let mask = &g.extras().mask;
    let two_masks = mask.is_some() && text.extras().mask.is_some();
    if g.name.is_some() || !g.appearance.items.is_empty() || !g.appearance.effects.is_empty() || two_masks {
        return None;
    }
    let mut text = text.clone();
    if mask.is_some() {
        text.extras_mut().mask = mask.clone();
    }
    (text.opacity, text.blend, text.isolate, text.knockout_shape) = (g.opacity, g.blend, g.isolate, g.knockout_shape);
    if g.knockout != Knockout::Neutral {
        text.knockout = g.knockout;
    }
    (text.visible, text.locked) = (text.visible && g.visible, text.locked || g.locked);
    Some(text)
}

/// Does `appearance` have a Warp that shows, on the object or on one of its fills or strokes that paint?
pub fn warps(appearance: &Appearance) -> bool {
    let warp = |e: &Effect| e.visible && e.id.starts_with("warp.");
    appearance.effects.iter().any(warp) || shown_rows(appearance).flat_map(AppearanceItem::effects).any(warp)
}

/// Does `appearance`, on a path or compound path, have a Warp that shows on the object, or an effect that
/// shows and reshapes one of its fills or strokes that paint: is the path checked against its drawn look?
pub fn bends_path(appearance: &Appearance) -> bool {
    warps(appearance) || shown_rows(appearance).any(|i| vectorcraft_effects::has_geometry(i.effects()))
}

/// Do `live` and `drawn` draw alike? Either neither has any paint ([`paints`]), or few of the
/// pixels either inks differ and fewer still where a whole patch differs, and, on each of `pages`
/// they are on (the pages the art may be compared with), they differ little enough that with the
/// differences `spent` holds for that page the page check still takes the layers' art (they are
/// added to `spent` when they do on every one). Both are drawn on `layer`, a layer id no other node
/// has. `most` is the share of the inked pixels that may differ at all: [`MAX_ANY`], or what an
/// earlier call gave as its error, which it does where only that share is over `most` and no more than
/// [`fitted_any`] allows. What the geometry effects of both make is taken from what `spent` has left
/// for them, once for each time they are drawn, and with less left than that they don't draw alike.
pub(super) fn drawn_alike(
    live: &Node,
    drawn: &Node,
    layer: NodeId,
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
    most: f64,
) -> Result<(), Option<f64>> {
    drawn_alike_with(live, drawn, (layer, None), shared, pages, spent, most)
}

/// [`drawn_alike`] with the symbol instances in both drawn as the art of `symbols`, placed as the opened
/// document places them ([`Shown::placed`]). Without those, an instance draws nothing.
pub(super) fn drawn_alike_with(
    live: &Node,
    drawn: &Node,
    (layer, symbols): (NodeId, Option<&Shown>),
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
    most: f64,
) -> Result<(), Option<f64>> {
    let placed = symbols.map(|symbols| [symbols.placed(live), symbols.placed(drawn)]);
    let (live, drawn) = placed.as_ref().map_or((live, drawn), |[live, drawn]| (&**live, &**drawn));
    let cost = match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => cost,
        Err(true) => return Ok(()),
        Err(false) => return Err(None),
    };
    let (mut cost, mut reach) = (cost, live.visual_bounds());
    if let Some(symbols) = symbols {
        for n in [live, drawn] {
            cost = cost.plus(spent.in_symbols(n, symbols, shared.patterns).ok_or(None)?);
            // The art of an instance can reach past the square that measures it, and be drawn past the envelope.
            let with_art = alone_with(n, layer, shared, Some(symbols));
            reach = craft_geom::union_opt(reach, vectorcraft_render::drawn_bounds_with(&with_art.symbol_boxes(), n));
        }
    }
    let measure = Measure { reach, cost, moved: None, weighed: None, symbols, most };
    compared_within(live, drawn, &measure, layer, shared, pages, spent)
}

/// The way to draw an envelope that came nearest its drawn art among those that didn't draw alike,
/// with the share of the pixels it differs in ([`drawn_alike`]).
#[derive(Default)]
pub(super) struct Nearest(Option<(f64, NodeKind)>);

impl Nearest {
    /// Keep `kind`, whose comparison gave `near`, if it is nearer than the one kept.
    pub(super) fn keep(&mut self, near: Option<f64>, kind: &NodeKind) {
        if let Some(any) = near
            && self.0.as_ref().is_none_or(|(least, _)| any < *least)
        {
            self.0 = Some((any, kind.clone()));
        }
    }

    pub(super) fn take(self) -> Option<(f64, NodeKind)> {
        self.0
    }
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
    match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => alike_within(live, drawn, (effects_reach(live, layer, shared), cost, None), weighed, layer, shared, pages, spent),
        Err(alike) => alike,
    }
}

/// [`warped_alike`] on no page, with `live` measured as `reach`.
pub(super) fn alike_over(
    live: &Node,
    drawn: &Node,
    reach: Option<Rect>,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    spent: &mut Spent,
) -> bool {
    match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => alike_within(live, drawn, (reach, cost, None), weighed, layer, shared, &[], spent),
        Err(alike) => alike,
    }
}

/// Do `live` and `drawn` draw alike over a light and over a dark filled area, where blend modes that draw
/// alike on nothing differ? The area is `area` in the group `group`, ids no other node has.
/// The pixels that differ are counted against those that either inks on its own.
pub(super) fn alike_over_backdrop(
    live: &Node,
    drawn: &Node,
    (layer, [group, area]): (NodeId, [NodeId; 2]),
    shared: &Shared<'_>,
    spent: &mut Spent,
) -> bool {
    let cost = match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => cost,
        Err(alike) => return alike,
    };
    let Some(region) = compared_region(effects_reach(live, layer, shared), drawn) else { return false };
    let scale = compare_scale(region);
    let Some((_, _, inked)) = differing(&alone(live, layer, shared), &alone(drawn, layer, shared), region, scale, None) else { return false };
    let share = |n: usize| n as f64 / inked as f64;
    // Darken leaves a dark area as it is and Lighten a light one.
    let areas = [vectorcraft_color::Color::rgb(0.8, 0.95, 0.7), vectorcraft_color::Color::rgb(0.1, 0.2, 0.3)];
    inked > 0
        && areas.into_iter().all(|color| {
            let filled = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
            let backdrop = Arc::new(Node::path(area, craft_geom::shapes::rectangle(region), filled));
            let over = |n: &Node| alone(&Node::group(group, vec![Arc::clone(&backdrop), Arc::new(n.clone())]), layer, shared);
            spent.again(cost)
                && differing(&over(live), &over(drawn), region, scale, None)
                    .is_some_and(|(any, solid, _)| share(solid) <= MAX_SOLID && share(any) <= MAX_ANY)
        })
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
/// that paints nothing draws as a look that paints nothing. What geometry effects make for every
/// drawing of them is taken from what `spent` has left, and with less left than that they don't draw
/// alike.
pub(super) fn copied_alike(
    live: &Node,
    drawn: &Node,
    copies: usize,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    spent: &mut Spent,
) -> bool {
    let original = without_transforms(live);
    if !paints(&original, 0) && !paints(drawn, 0) {
        return true;
    }
    if !warped_alike(live, drawn, weighed, layer, shared, &[], spent) {
        return false;
    }
    let Some(fewer) = with_one_copy_fewer(live) else { return false };
    copies_shown(live, drawn, &CopiesDrawn { copies, fewer, original }, None, layer, shared, spent)
        .is_some_and(|region| heads_alike(live, drawn, region, layer, shared, spent))
}

/// An object whose Transforms make copies, drawn without some of them, to see each copy in its drawn
/// look ([`copies_shown`]).
pub(super) struct CopiesDrawn {
    /// How many copies its Transforms make.
    pub(super) copies: usize,
    /// The object without the last copy.
    pub(super) fewer: Node,
    /// The object without its Transforms.
    pub(super) original: Node,
}

/// The region `live` and its drawn look `drawn` are compared over, if they differ there by no more
/// pixels than [`copied_alike`] allows an object that makes the copies of `parts`, whose last one
/// shows. With `weighed`, the strokes that brushes draw beside other paint, they also differ by at most
/// half of one object's even share of the pixels where those strokes show, so that a copy with its
/// other paint alone is seen.
pub(super) fn copies_shown(
    live: &Node,
    drawn: &Node,
    parts: &CopiesDrawn,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    spent: &mut Spent,
) -> Option<Rect> {
    let (fewer, original) = (&parts.fewer, &parts.original);
    if ![(live, drawn), (live, fewer), (original, original)].into_iter().all(|(a, b)| spent.pays(a, b, shared.patterns)) {
        return None;
    }
    if weighed.is_some_and(|w| !spent.pays(&w.with, &w.without, shared.patterns)) {
        return None;
    }
    let region = compared_region(effects_reach(live, layer, shared), drawn)?;
    let [whole, look, fewer, original] = [live, drawn, fewer, original].map(|n| alone(n, layer, shared));
    let differing = |a: &Document, b: &Document| differing(a, b, region, compare_scale(region), None);
    let (any, _, inked) = differing(&whole, &look)?;
    let (added, ..) = differing(&whole, &fewer)?;
    let (_, _, first) = differing(&original, &original)?;
    let shared_out = weighed.map_or(inked, |w| w.shown(layer, shared, region, compare_scale(region)).min(inked));
    let alike =
        added > 0 && any.saturating_mul(2) <= first.min(added) && any.saturating_mul(2).saturating_mul(parts.copies.saturating_add(1)) <= shared_out;
    alike.then_some(region)
}

/// The least area, in pixels, of an arrowhead that [`head_alike`] takes as covered by other art where
/// no pixel looks different without it.
const SEEN_HEAD: f64 = 16.0;

/// Do `live`, an object and its `copies` copies, and `drawn` draw each of the object's arrowheads
/// alike over `region`, on every copy? For each arrowhead ([`head_alike`]), the object is drawn twice
/// more without it, as a look without it can have the stroke end where it ends under the arrowhead or
/// at the path's end: [`CopyChecks::take`] limits how often, and what geometry effects make for it is
/// taken from what `spent` has left. The places of an arrowhead are known where Transforms are the
/// object's only geometry effects, which on a group only move it
/// ([`vectorcraft_effects::transform_places`]), and no other effect changes what has the arrowhead
/// ([`take_head`]). Other arrowheads are compared only together with all else the object draws
/// ([`copied_alike`]).
fn heads_alike(live: &Node, drawn: &Node, region: Rect, layer: NodeId, shared: &Shared<'_>, spent: &mut Spent) -> bool {
    let heads = arrowheads(live, &live.appearance);
    if heads == 0 {
        return true;
    }
    let most = copies(&live.appearance).saturating_add(1);
    let Some(maps) = vectorcraft_effects::transform_places(live, most) else { return true };
    let mut original = live.clone();
    original.appearance.effects.clear();
    let scale = compare_scale(region);
    let view = Affine::scale(scale) * Affine::translate(-region.origin().to_vec2());
    let draw = |n: &Node| rendered(&alone(n, layer, shared), region, scale);
    let mut both = None;
    for at in 0..heads {
        let bare = [true, false].map(|short| {
            let mut bare = live.clone();
            take_head(&mut bare, &mut { at }, short).map(|outline| (bare, outline))
        });
        // Fewer than counted draw: a hidden member's don't.
        let [Some((short, outline)), Some((long, _))] = bare else { break };
        // Nor does one on a closed path.
        if outline.elements().is_empty() {
            continue;
        }
        if both.is_none() && spent.pays(live, drawn, shared.patterns) {
            both = draw(live).zip(draw(drawn));
        }
        let Some((whole, look)) = &both else { return false };
        let placed = |head: &BezPath| (view.transform_rect_bbox(head.bounding_box()), head.area().abs() * scale * scale);
        let (first, area) = placed(&outline);
        let places: Vec<(Rect, f64)> = maps
            .iter()
            .map(|(map, by)| {
                if map.with_translation(Vec2::ZERO) == Affine::IDENTITY && *by == 1.0 {
                    return (first + map.translation() * scale, area);
                }
                // An arrowhead is as large as the copy's stroke has it and points along the copy's path.
                let mut copy = original.clone();
                copy.transform(*map, false);
                copy.appearance.scale_strokes(*by);
                placed(&take_head(&mut copy, &mut { at }, true).unwrap_or_default())
            })
            .collect();
        let alike = |bare: &Node| draw(bare).is_some_and(|bare| head_alike(whole, look, &bare, &places));
        if !spent.pays(&short, &long, shared.patterns) || !alike(&short) || !alike(&long) {
            return false;
        }
    }
    true
}

/// The [`pixel_sums`] of the pixels of a raster `w` wide and `h` high that two or more of `boxes`, each
/// the columns and the rows from the first number to the one before the second, have in them.
fn shared_pixels(w: usize, h: usize, boxes: &[([usize; 2], [usize; 2])]) -> Vec<u32> {
    // What each pixel adds to the number of boxes for those below it and to its right, itself included.
    let mut steps = vec![0i64; (w + 1) * (h + 1)];
    for &([x0, x1], [y0, y1]) in boxes {
        for (x, y, step) in [(x0, y0, 1), (x1, y0, -1), (x0, y1, -1), (x1, y1, 1)] {
            steps[y * (w + 1) + x] += step;
        }
    }
    for i in 0..steps.len() {
        let (x, y) = (i % (w + 1), i / (w + 1));
        let left = if x > 0 { steps[i - 1] } else { 0 };
        let above = if y > 0 { steps[i - (w + 1)] } else { 0 };
        let both = if x > 0 && y > 0 { steps[i - (w + 1) - 1] } else { 0 };
        steps[i] += left + above - both;
    }
    pixel_sums(w, h, |i| steps[i / w * (w + 1) + i % w] > 1)
}

/// Is an arrowhead, drawn in `live` within each of `places`, one for each copy, each with the area that
/// the arrowhead covers there (all in pixels), drawn alike in each of them in `drawn`? `bare` is `live`
/// without it. Of the pixels in a place, those where `drawn` looks different from `live` are at most
/// half of those that look different without the arrowhead. Where none does, it is alike only when it is
/// large enough to be seen ([`SEEN_HEAD`]) and other art covers it: hardly a pixel changes even faintly
/// without it, and `drawn` hardly differs. A smaller or fainter one isn't told from none, so it isn't
/// alike. Where a place overlaps another ([`shared_pixels`]), what its arrowhead alone draws can be any
/// part of it: it must be large enough to be seen and no pixel in the place that looks different without
/// it may differ in `drawn`.
fn head_alike(live: &Rendered, drawn: &Rendered, bare: &Rendered, places: &[(Rect, f64)]) -> bool {
    let (w, h) = (live.width as usize, live.height as usize);
    if [drawn, bare].iter().any(|r| (r.width, r.height) != (live.width, live.height)) {
        return false;
    }
    let pixel = |r: &Rendered, i: usize| r.pixels.as_chunks::<4>().0[i];
    let is_shown = |i: usize| looks_apart(&pixel(live, i), &pixel(bare, i));
    let is_wrong = |i: usize| looks_apart(&pixel(live, i), &pixel(drawn, i));
    let (shown, wrong) = (pixel_sums(w, h, is_shown), pixel_sums(w, h, is_wrong));
    let changed = pixel_sums(w, h, |i| pixel(live, i) != pixel(bare, i));
    // The whole pixels that hold a place and one more on each side.
    let pixels = |from: f64, to: f64, size: usize| [from.floor() - 1.0, to.ceil() + 1.0].map(|v| v.clamp(0.0, size as f64) as usize);
    let boxes: Vec<_> = places.iter().map(|(place, _)| (pixels(place.x0, place.x1, w), pixels(place.y0, place.y1, h))).collect();
    let shared = shared_pixels(w, h, &boxes);
    let missed = pixel_sums(w, h, |i| is_shown(i) && is_wrong(i));
    boxes.iter().zip(places).all(|(&([x0, x1], [y0, y1]), &(_, area))| {
        let count = |sums: &[u32]| {
            let at = |x: usize, y: usize| sums[y * (w + 1) + x];
            f64::from(at(x1, y1) + at(x0, y0) - at(x0, y1) - at(x1, y0))
        };
        if count(&shared) > 0.0 && (area < SEEN_HEAD || count(&missed) > 0.0) {
            return false;
        }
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
/// have, those of its members included and those of strokes and members at 0% opacity left out. A
/// compound path's subpaths are painted by its own strokes.
fn arrowheads(n: &Node, appearance: &Appearance) -> usize {
    let own = appearance.items.iter().fold(0usize, |all, i| match i {
        AppearanceItem::Stroke(s) if !s.paint.is_none() && s.opacity > 0.0 => {
            all + usize::from(s.start_arrow.is_some()) + usize::from(s.end_arrow.is_some())
        }
        _ => all,
    });
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return own;
    }
    let members = n.children().into_iter().flatten().filter(|c| c.opacity > 0.0);
    members.fold(own, |all, c| all.saturating_add(arrowheads(c, &c.appearance)))
}

/// Take off the arrowhead that comes after `at` others among those [`arrowheads`] counts in `n`,
/// without those of hidden members and strokes. Returns what it draws, an empty outline at the end of a
/// closed path or where an effect of its stroke, or of a member of `n` that holds it, changes where it
/// is, or `None` when there is none; `at` is left less those passed. An arrowhead that draws nothing
/// takes its place, so copies of a path whose stroke has arrowheads stay objects of their own. The stroke
/// ends where it ended under the arrowhead when `short`, else it reaches the path's end.
fn take_head(n: &mut Node, at: &mut usize, short: bool) -> Option<BezPath> {
    if !n.visible || n.opacity <= 0.0 {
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
        if !s.visible || s.paint.is_none() || s.opacity <= 0.0 {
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
            let placed = !vectorcraft_effects::has_geometry(&s.effects);
            return Some(head.filter(|_| placed).map(|h| h.outline).unwrap_or_default());
        }
    }
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return None;
    }
    n.children_mut().into_iter().flatten().find_map(|c| {
        let placed = !vectorcraft_effects::has_geometry(&c.appearance.effects);
        let outline = take_head(Arc::make_mut(c), at, short)?;
        Some(if placed { outline } else { BezPath::new() })
    })
}

/// Does the last copy that the Transform of `object`, an object of `doc`, makes show where an import
/// compares the object with its drawn look ([`copied_alike`], which else keeps the look)? An object
/// that paints nothing has no copy that must. It is drawn with its dash patterns as they are written,
/// as the import draws it and as [`CopyChecks::after_written`] counts it, and what a hidden object
/// holds shows as the import shows it ([`super::read::show_look_members`]). The strokes of an object
/// written live have no arrowheads, so whether those show isn't asked. What geometry effects make to
/// draw it is taken from `work`: `None` with less left than that.
pub fn last_copy_shows(object: &Node, doc: &Document, work: &mut EffectWork) -> Option<bool> {
    let mut live = object.clone();
    write_dashes(&mut live);
    super::read::show_look_members(&mut live, &HashMap::new(), &std::collections::HashSet::new());
    (live.visible, live.opacity, live.blend) = (true, 1.0, BlendMode::Normal);
    if !paints(&without_transforms(&live), 0) {
        return Some(true);
    }
    let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &[], ppi: doc.raster_effects_ppi };
    // No object has this id: it only holds the object on a layer.
    let layer = NodeId(u64::MAX);
    let Some(fewer) = with_one_copy_fewer(&live) else { return Some(false) };
    let mut spent = Spent::with_work(*work);
    let fits = spent.pays(&live, &fewer, shared.patterns);
    *work = spent.work;
    if !fits {
        return None;
    }
    let Some(region) = compared_region(effects_reach(&live, layer, &shared), &live) else { return Some(false) };
    let [live, fewer] = [&live, &fewer].map(|n| alone(n, layer, &shared));
    Some(differing(&live, &fewer, region, compare_scale(region), None).is_some_and(|(added, ..)| added > 0))
}

/// Give the strokes of `n`, and of everything in it, their dash patterns as they are written
/// ([`crate::ai_ops::written_dashes`]).
fn write_dashes(n: &mut Node) {
    let shorter = |i: &AppearanceItem| {
        let AppearanceItem::Stroke(s) = i else { return None };
        let dash = s.dash.as_ref()?;
        crate::ai_ops::written_dashes(dash).filter(|short| short.len() < dash.pattern.len()).map(<[f64]>::to_vec)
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
pub(super) fn without_transforms(live: &Node) -> Node {
    let mut original = live.clone();
    original.appearance.effects.retain(|e| !transforms(e));
    original
}

/// `live` without the last copy of its last visible Transform that makes any. `None` when none does.
pub(super) fn with_one_copy_fewer(live: &Node) -> Option<Node> {
    let mut fewer = live.clone();
    fewer.appearance.effects.iter_mut().rev().filter(|e| transforms(e)).find_map(|e| {
        let n = number(&e.params, "copies").filter(|n| *n >= 1.0)? as u64;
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
    let region = around(reach?.union(drawn.visual_bounds()?));
    let sized = region.is_finite() && region.width() > 0.0 && region.height() > 0.0;
    (sized && region.width().max(region.height()) <= 1e6).then_some(region)
}

/// How many objects there are, and what makes one of them, by its number.
pub(super) type Made<'a> = (usize, &'a mut dyn FnMut(usize) -> Option<Node>);

/// [`warped_alike`] for an object whose effect moves more than its outline, on no page. `members`
/// are the objects in `live` that a fault may be confined to, each as it shows there with that
/// effect: the pixels that may differ are counted against the one that inks the least
/// ([`least_part`]), so a fault in one small object isn't missed. A gradient a little out of place
/// differs by less than [`warped_alike`] sees, so a whole patch differs here from [`MOVED_LEVELS`]
/// on. A variable-width stroke (`weighed`) is weighed as [`warped_alike`] weighs it. What geometry
/// effects make is taken from what `spent` has left for them, as [`warped_alike`] takes it.
pub(super) fn moved_alike(
    live: &Node,
    drawn: &Node,
    members: Made<'_>,
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    spent: &mut Spent,
) -> bool {
    let cost = match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => cost,
        Err(alike) => return alike,
    };
    // Finding the least part draws the whole object, and each member by itself: together about as much.
    if members.0 > 0 && !(spent.again(cost) && spent.again(cost)) {
        return false;
    }
    let Some(part) = least_part(live, members, layer, shared) else { return false };
    // All that either draws: the look can hold objects with effects of their own.
    let reach = vectorcraft_render::effect_bounds(&alone(live, layer, shared).symbol_boxes(), live);
    // A variable-width stroke is weighed where it is without the effect.
    let reach = craft_geom::union_opt(reach, weighed.and_then(|w| w.with.visual_bounds()));
    let reach = craft_geom::union_opt(reach, effects_reach(drawn, layer, shared));
    alike_within(live, drawn, (reach, cost, Some(part)), weighed, layer, shared, &[], spent)
}

/// The share of the pixels `whole` inks that the one of `members` inking the least does, at most 1,
/// each drawn on its own (1 without members). `None` when they can't be drawn or one inks nothing.
/// One member at a time is held, made once to measure it and once to draw it.
fn least_part(whole: &Node, (count, member): Made<'_>, layer: NodeId, shared: &Shared<'_>) -> Option<f64> {
    if count == 0 {
        return Some(1.0);
    }
    let own = effects_reach(whole, layer, shared)?;
    let boxes = (0..count).map(|i| effects_reach(&member(i)?, layer, shared)).collect::<Option<Vec<_>>>()?;
    let all = boxes.iter().fold(own, |a, b| a.union(*b)).inflate(2.0, 2.0);
    if !all.is_finite() || all.width().max(all.height()) > 1e6 {
        return None;
    }
    let scale = compare_scale(all);
    let opts = vectorcraft_render::RenderOptions { skip_templates: true, hard_image_masks: false, ..Default::default() };
    let inked = |n: &Node, b: &Rect| {
        let drawn = look_renderer().render_region_with(&alone(n, layer, shared), b.inflate(2.0, 2.0), scale, &opts);
        drawn.pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 8).count()
    };
    let mut least = usize::MAX;
    for (i, b) in boxes.iter().enumerate() {
        least = least.min(inked(&member(i)?, b));
    }
    let of = inked(whole, &own);
    (least > 0 && of > 0).then(|| (least as f64 / of as f64).min(1.0))
}

/// The region that art drawing in `reach` is compared over: 2 points more on each side.
fn around(reach: Rect) -> Rect {
    reach.inflate(2.0, 2.0)
}

/// What of `region` is on `page`, and the scale it is compared at there, as the page check draws the
/// page (about 400 pixels along its longer side). `None` when that is less than a pixel, or the page
/// has no size.
fn on_page(region: Rect, page: Rect) -> Option<(Rect, f64)> {
    if !(page.is_finite() && page.width() > 0.0 && page.height() > 0.0) {
        return None;
    }
    let (on, scale) = (region.intersect(page), compare_scale(page));
    (on.width() * scale >= 1.0 && on.height() * scale >= 1.0).then_some((on, scale))
}

/// [`drawn_alike`], with `live` measured as `reach`, and `cost` what the geometry effects of both take
/// each time they are drawn, taken once already ([`Spent::begin`]). For a `moved` object
/// ([`moved_alike`]), a whole patch differs from [`MOVED_LEVELS`] on, and the pixels that may differ are
/// counted against that share (at most 1) of those inked, which must be [`MIN_INKED`] or more when it is
/// less than 1. With a stroke to weigh them by (`weighed`), the pixels where that stroke shows take the
/// place of those inked.
#[allow(clippy::too_many_arguments)]
fn alike_within(
    live: &Node,
    drawn: &Node,
    (reach, cost, moved): (Option<Rect>, EffectWork, Option<f64>),
    weighed: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
) -> bool {
    compared_within(live, drawn, &Measure { reach, cost, moved, weighed, symbols: None, most: MAX_ANY }, layer, shared, pages, spent).is_ok()
}

/// How [`compared_within`] measures an object: over the box `reach` with its drawn art, as a `moved`
/// one or `weighed` by a stroke where given, each drawing for `cost` ([`alike_within`]), its symbol
/// instances drawn as the art of `symbols`, with at most the share `most` of the pixels differing at all.
struct Measure<'a> {
    reach: Option<Rect>,
    cost: EffectWork,
    moved: Option<f64>,
    weighed: Option<&'a WeighedStroke>,
    symbols: Option<&'a Shown>,
    most: f64,
}

/// [`alike_within`] as `measure` says, with the error of [`drawn_alike`].
fn compared_within(
    live: &Node,
    drawn: &Node,
    &Measure { reach, cost, moved, weighed, symbols, most }: &Measure<'_>,
    layer: NodeId,
    shared: &Shared<'_>,
    pages: &[Rect],
    spent: &mut Spent,
) -> Result<(), Option<f64>> {
    let region = compared_region(reach, drawn).ok_or(None)?;
    let scale = compare_scale(region);
    if weighed.is_some_and(|w| !w.shows_at(scale)) {
        return Err(None);
    }
    let [x, y] = [live, drawn].map(|n| alone_with(n, layer, shared, symbols));
    #[cfg(test)]
    LAST_COMPARISON_PPI.set(Some(x.raster_effects_ppi));
    let (any, solid, inked) = differing(&x, &y, region, scale, moved.map(|_| MOVED_LEVELS)).ok_or(None)?;
    // Weighing a stroke draws the object twice more.
    if weighed.is_some() && !(spent.again(cost) && spent.again(cost)) {
        return Err(None);
    }
    let inked = weighed.map_or(inked, |w| w.shown(layer, shared, region, scale));
    if inked == 0 {
        return Err(None);
    }
    let part = moved.unwrap_or(1.0);
    let counted = inked as f64 * part;
    if part < 1.0 && counted < MIN_INKED {
        return Err(None);
    }
    let share = |n: usize| n as f64 / counted;
    let twisted = moved.is_some()
        && live.visible
        && live.opacity > 0.0
        && matches!(live.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && live.appearance.has_drawn_stroke()
        && live.appearance.effects.iter().any(|e| e.visible && e.id == "distort.twist");
    let most = if twisted { most.max(MAX_TWISTED) } else { most };
    if share(solid) > MAX_SOLID {
        return Err(None);
    }
    if share(any) > most {
        return Err(Some(share(any)).filter(|any| *any <= fitted_any(region)));
    }
    if within_share(&x, &y, (region, cost), pages, spent, false) { Ok(()) } else { Err(None) }
}

/// Do `live`, an object of a mask that shows, and `drawn`, its drawn look, differ within what `spent`
/// leaves of each of `pages` they are on ([`within_share`])? They were compared more closely when they
/// were read. Both are drawn on `layer`, as [`drawn_alike`] draws them. What an object that `stays`
/// differs by is spent whatever is left. Measuring where they draw takes as much of what `spent` has
/// left for geometry effects as drawing them once.
fn alike_on_pages(live: &Node, drawn: &Node, layer: NodeId, shared: &Shared<'_>, pages: &[Rect], spent: &mut Spent, stays: bool) -> bool {
    let cost = match spent.begin(live, drawn, shared.patterns) {
        Ok(cost) => cost,
        Err(alike) => return alike,
    };
    let Some(region) = compared_region(effects_reach(live, layer, shared), drawn) else { return false };
    let (x, y) = (alone(live, layer, shared), alone(drawn, layer, shared));
    #[cfg(test)]
    LAST_COMPARISON_PPI.set(Some(x.raster_effects_ppi));
    within_share(&x, &y, (region, cost), pages, spent, stays)
}

/// Do `x` and `y`, which draw in `region`, differ on each of `pages` they are on within what `spent`
/// leaves of its share? Each page takes `cost`, what the geometry effects of both make for one drawing.
/// What they differ by is added to `spent` when they do on every one. An object that `stays` counts as
/// within the share, which can then be overspent, and so does one that doesn't differ on the page.
fn within_share(x: &Document, y: &Document, (region, cost): (Rect, EffectWork), pages: &[Rect], spent: &mut Spent, stays: bool) -> bool {
    let mut added = vec![];
    for &page in pages {
        // Only what is on the page counts.
        let Some((there, scale)) = on_page(region, page) else { continue };
        if spent.compared >= MAX_PAGE_COMPARISONS || !spent.again(cost) {
            return false;
        }
        spent.compared += 1;
        let Some((any, solid, _)) = differing(x, y, there, scale, None) else { return false };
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

/// Would [`warped_alike`] hold for `drawn`, of solid paints, against a look that draws the same, on
/// `layer`, a layer id no other node has? It has no paint, or it inks a pixel, drawn as the comparison
/// draws it, twice as strongly as the comparison needs, as a look's numbers are rounded.
/// When the brushes are weighed, [`weighed_compares`] also checks their contribution.
pub(super) fn compares(drawn: &Node, layer: NodeId) -> bool {
    if !paints(drawn, 0) {
        return true;
    }
    let Some(region) = drawn.visual_bounds().map(|b| b.inflate(2.0, 2.0)) else { return false };
    if !region.is_finite() || region.width().max(region.height()) > 1e6 {
        return false;
    }
    let images = BTreeMap::new();
    let doc = alone(drawn, layer, &Shared { patterns: &[], images: &images, brushes: &[], ppi: 72.0 });
    let opts = vectorcraft_render::RenderOptions { skip_templates: true, hard_image_masks: false, ..Default::default() };
    let pixels = look_renderer().render_region_with(&doc, region, compare_scale(region), &opts).pixels;
    pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 16)
}

/// Does the weighed paint change any pixels where the reader compares the group with its look?
pub(super) fn weighed_compares(weighed: &WeighedStroke, layer: NodeId) -> bool {
    let drawn = &weighed.with;
    let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
    compared_region(effects_reach(drawn, layer, &shared), drawn)
        .is_some_and(|region| weighed.shown(layer, &shared, region, compare_scale(region)) > 0)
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
    use vectorcraft_color::Color;
    use vectorcraft_doc::{ArrowAlign, CharStyle, Dash, FillLayer, LineJoin, TextObject};

    #[test]
    fn comparison_document_uses_the_shared_raster_effects_resolution() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 300.0 };
        let node = square_node(1, Some(1.0));
        assert_eq!(alone(&node, NodeId(2), &shared).raster_effects_ppi, 300.0);
    }

    #[test]
    fn the_art_kept_aside_includes_the_contents_of_waiting_envelopes() {
        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Base".into(), xf: Affine::IDENTITY });
        for (before, inner) in [(Some(instance.clone()), vec![]), (None, vec![instance])] {
            let envelope = TypedEnvelope { obj: Obj::default(), before, inner, drawn: NodeId(2), scale: 10.0 };
            let mut warped = WarpedType { envelopes: vec![envelope], ..Default::default() };
            let aside = |warped: &WarpedType, compared: bool| warped.owned_art(compared).map(|(_, n)| n.id).collect::<Vec<_>>();
            assert_eq!(aside(&warped, false), []);
            assert_eq!(aside(&warped, true), [NodeId(1)]);
            warped.open_alone(&[0], 1);
            assert_eq!(aside(&warped, false), [NodeId(1)]);
        }
    }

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

    /// A Flag warp without a bend around `content`, and the mesh on its box scaled by `scale`.
    fn flat_warp(content: Vec<Arc<Node>>, scale: (f64, f64)) -> (NodeKind, NodeKind) {
        let warp = EnvelopeKind::Warp { style: "flag".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: vectorcraft_doc::live::WARP_NET };
        let b = EnvelopeMap::new(&content, &warp, Affine::IDENTITY, EnvelopeOptions::NEW).unwrap().src();
        let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)];
        let points = corners.map(|(x, y)| Point::new(x * scale.0, y * scale.1)).to_vec();
        let of = |kind| {
            let mut made = envelope_of(content.clone());
            if let NodeKind::Envelope { kind: k, .. } = &mut made {
                **k = kind;
            }
            made
        };
        (of(warp), of(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }))
    }

    /// The points of a mesh envelope.
    fn mesh_points(kind: &mut NodeKind) -> &mut Vec<Point> {
        let NodeKind::Envelope { kind, .. } = kind else { panic!("not an envelope") };
        let EnvelopeKind::Mesh { points, .. } = &mut **kind else { panic!("not a mesh") };
        points
    }

    fn contents(kind: &NodeKind) -> &[Arc<Node>] {
        let NodeKind::Envelope { content, .. } = kind else { panic!("not an envelope") };
        content
    }

    /// A warp 1,000 pt wide and 1 pt high is scaled to a grid of twice its height, though no point of it
    /// lies far from that grid for its length. On a grid of its own size it stays as it is.
    #[test]
    fn a_flat_warp_is_scaled_across_its_short_side() {
        let mut flat = square_node(1, Some(1.0));
        flat.transform_with(Affine::scale_non_uniform(25.0, 0.025), Scaling::default(), &mut TransformedMasks::default());
        let content = vec![Arc::new(flat)];
        let (warp, grid) = flat_warp(content.clone(), (1.0, 2.0));
        let scaled = scaled_to_grid(&warp, &grid);
        assert!(scaled.ways.len() == 1 && scaled.resized);
        let b = contents(&scaled.ways[0])[0].geometric_bounds().unwrap();
        assert!((b.width() - 1000.0).abs() < 1e-6 && (b.height() - 2.0).abs() < 1e-6, "{b:?}");
        let (warp, grid) = flat_warp(content.clone(), (1.008, 1.0));
        let scaled = scaled_to_grid(&warp, &grid);
        assert_eq!(scaled.in_order(vec!["own", "grid"], 1, 3, |_| "fitted"), ["fitted", "own", "grid"]);

        let (warp, mut grid) = flat_warp(content.clone(), (1.0, 1.0));
        let points = mesh_points(&mut grid);
        points[3].y -= 0.5;
        assert!(scaled_to_grid(&warp, &grid).ways.is_empty());

        let (warp, mut grid) = flat_warp(content.clone(), (1.0, 1.0));
        let points = mesh_points(&mut grid);
        for point in points {
            point.x += 10.0;
        }
        let scaled = scaled_to_grid(&warp, &grid);
        assert!(scaled.ways.len() == 1 && !scaled.resized);
        assert_eq!(scaled.in_order(vec!["own", "grid"], 1, 3, |_| "fitted"), ["own", "fitted", "grid"]);

        let (warp, grid) = flat_warp(content, (1.0, 1.0));
        assert!(scaled_to_grid(&warp, &grid).ways.is_empty());
    }

    /// A warp is scaled to its grid only where the warp around the scaled contents has the grid's shape.
    /// The height of an Arc's bend follows the contents' width, so scaled unevenly an Arc has another
    /// shape than its scaled grid. A Flag has the same shape.
    #[test]
    fn a_warp_is_scaled_only_to_a_shape_it_has() {
        let mut wide = square_node(1, Some(1.0));
        wide.transform_with(Affine::scale_non_uniform(3.0, 1.5), Scaling::default(), &mut TransformedMasks::default());
        let content = vec![Arc::new(wide)];
        for (style, scale, fits) in [("arc", (0.5, 0.5), true), ("arc", (0.5, 2.0), false), ("arc", (2.0, 0.5), false), ("flag", (0.5, 2.0), true)] {
            let (mut warp, mut saved) = flat_warp(content.clone(), scale);
            let (NodeKind::Envelope { kind, .. }, NodeKind::Envelope { kind: grid, .. }) = (&mut warp, &mut saved) else { panic!("not envelopes") };
            let EnvelopeKind::Warp { style: s, bend, .. } = &mut **kind else { panic!("not a warp") };
            (*s, *bend) = (style.into(), 50.0);
            let map = EnvelopeMap::new(&content, kind, Affine::IDENTITY, EnvelopeOptions::NEW).unwrap();
            let to_grid = Affine::scale_non_uniform(scale.0, scale.1);
            let m = GradientMesh::from_surface(4, 4, &|u, v| to_grid * map.at(u, v), &|_, _| Color::BLACK);
            drop(map);
            let (points, handles) = m.points.iter().map(|q| (q.p, q.handles)).unzip();
            **grid = EnvelopeKind::Mesh { rows: 4, cols: 4, points, handles };
            assert!(onto_grid(&content, kind, EnvelopeOptions::NEW, grid).is_some(), "{style} {scale:?}");
            let scaled = scaled_to_grid(&warp, &saved);
            assert_eq!(scaled.ways.len(), usize::from(fits), "{style} {scale:?}");
            for way in &scaled.ways {
                let b = contents(way)[0].geometric_bounds().unwrap();
                assert!((b.width() - 120.0 * scale.0).abs() < 0.1 && (b.height() - 60.0 * scale.1).abs() < 0.1, "{style} {scale:?}: {b:?}");
            }
        }
    }

    /// A fitted candidate accounts for a small resize combined with a move.
    #[test]
    fn a_warp_with_a_sub_tenth_percent_resize_has_a_fitted_candidate() {
        let mut wide = square_node(1, Some(1.0));
        wide.transform_with(Affine::scale_non_uniform(25.0, 7.5), Scaling::default(), &mut TransformedMasks::default());
        let (warp, mut grid) = flat_warp(vec![Arc::new(wide)], (1.0, 1.0009));
        let points = mesh_points(&mut grid);
        for point in points {
            point.y += 2.75;
        }
        let scaled = scaled_to_grid(&warp, &grid);
        let [fitted] = scaled.ways.as_slice() else { panic!("expected a fitted warp") };
        let b = contents(fitted)[0].geometric_bounds().unwrap();
        assert!((b.y0 - (75.0 * 1.0009 + 2.75)).abs() < 1e-6 && (b.height() - 300.0 * 1.0009).abs() < 1e-6, "{b:?}");
    }

    /// The strokes of type in a scaled warp are tried at their own weight and scaled with the type, with
    /// and without the strokes of a path beside it.
    #[test]
    fn the_strokes_of_type_in_a_scaled_warp_are_tried_scaled_too() {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
        let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 40.0), "HH", style)))));
        let mut path = square_node(2, Some(1.0));
        let mut look = (*path.appearance).clone();
        look.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)));
        path.appearance = look.into();
        let weights = |kind: &NodeKind| {
            let NodeKind::Envelope { options, .. } = kind else { panic!("not an envelope") };
            let content = contents(kind);
            let on_path = content.get(1).map(|n| n.appearance.stroke_width());
            (content[0].char_stroke_outsets().x * 2.0, on_path, options.keep_stroke_weight)
        };
        let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let rows = [
            (vec![text.clone()], vec![(4.0, None, false), (2.0, None, false)]),
            (vec![text, Arc::new(path)], vec![(4.0, Some(4.0), true), (2.0, Some(4.0), true), (2.0, Some(2.0), false)]),
        ];
        for (content, want) in rows {
            let (warp, grid) = flat_warp(content, (0.5, 0.5));
            let got: Vec<_> = scaled_to_grid(&warp, &grid).ways.iter().map(weights).collect();
            let alike = got
                .iter()
                .zip(&want)
                .all(|(g, w)| close(g.0, w.0) && g.1.zip(w.1).is_none_or(|(g, w)| close(g, w)) && g.1.is_some() == w.1.is_some() && g.2 == w.2);
            assert!(got.len() == want.len() && alike, "{got:?} {want:?}");
        }
    }

    /// The scaled way of a warp comes first where it changes the size and every way can be checked. Where
    /// not, it comes after the warp's own ways and before those on its grid.
    #[test]
    fn a_scaled_warp_waits_for_its_own_size_when_the_checks_are_few() {
        for (resized, checks, want) in [
            (true, 4, ["scaled", "own", "own stroked", "grid"]),
            (true, 3, ["own", "own stroked", "scaled", "grid"]),
            (false, 4, ["own", "own stroked", "scaled", "grid"]),
        ] {
            let scaled = ScaledWays { ways: vec![envelope_of(vec![])], resized };
            let order = scaled.in_order(vec!["own", "own stroked", "grid"], 2, checks, |_| "scaled");
            assert_eq!(order, want, "resized {resized}, {checks} checks");
        }
    }

    /// A look holds the copies of a fill's Transform where it paints each fill as often as they repeat it,
    /// the bottom one first, in that fill's paint. What doesn't show isn't counted, and copies can place a
    /// gradient differently.
    #[test]
    fn a_look_holds_as_many_paints_as_a_fills_copies() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let gradient = |x: f64| {
            let geom = GradientGeom { start: Point::new(x, 0.0), end: Point::new(x + 10.0, 0.0), aspect: 1.0, focal: None };
            Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::default()) }))
        };
        // A blue fill over `paint` with two copies.
        let two_copies = |paint: &Paint| {
            let copies = Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2}), visible: true };
            let mut appearance = (*square_node(1, None).appearance).clone();
            appearance.items = [paint, &blue].map(|p| AppearanceItem::Fill(FillLayer::new(p.clone()))).into();
            appearance.items[0].effects_mut().push(copies);
            appearance
        };
        // A group of squares, each with one paint and an opacity.
        let look = |paints: &[(&Paint, f32)]| {
            let square = |&(paint, opacity): &(&Paint, f32)| {
                let mut n = square_node(2, Some(opacity));
                let mut appearance = (*n.appearance).clone();
                appearance.set_fill(paint.clone());
                n.appearance = appearance.into();
                Arc::new(n)
            };
            Node::group(NodeId(3), paints.iter().map(square).collect())
        };
        let placed = [0.0, 10.0, 20.0].map(gradient);
        for (what, paint, drawn, holds) in [
            ("each copy", &red, look(&[(&red, 1.0), (&red, 1.0), (&red, 1.0), (&blue, 1.0)]), true),
            ("a transparent path more", &red, look(&[(&red, 1.0), (&red, 0.0), (&red, 1.0), (&red, 1.0), (&blue, 1.0)]), true),
            ("a transparent copy", &red, look(&[(&red, 1.0), (&red, 0.0), (&red, 1.0), (&blue, 1.0)]), false),
            ("a blue one for a copy", &red, look(&[(&red, 1.0), (&red, 1.0), (&blue, 1.0), (&blue, 1.0)]), false),
            ("a copy too many", &red, look(&[(&red, 1.0), (&red, 1.0), (&red, 1.0), (&red, 1.0), (&blue, 1.0)]), false),
            ("one more on top", &red, look(&[(&red, 1.0), (&red, 1.0), (&red, 1.0), (&blue, 1.0), (&blue, 1.0)]), false),
            ("copies of a gradient", &placed[2], look(&[(&placed[0], 1.0), (&placed[1], 1.0), (&placed[2], 1.0), (&blue, 1.0)]), true),
            ("the copies in the other fill's color", &red, look(&[(&blue, 1.0), (&blue, 1.0), (&blue, 1.0), (&blue, 1.0)]), false),
            ("the copies of a gradient in a color", &placed[2], look(&[(&red, 1.0), (&red, 1.0), (&red, 1.0), (&blue, 1.0)]), false),
        ] {
            assert_eq!(draws_row_copies(&two_copies(paint), &drawn), holds, "{what}");
        }
        // Copies of a fill at 0% opacity draw nothing, so there are none to count.
        let mut clear = two_copies(&red);
        let AppearanceItem::Fill(fill) = &mut clear.items[0] else { panic!("a fill") };
        fill.opacity = 0.0;
        assert_eq!((copies_rows(&clear), draws_copies_of_rows(&clear), draws_copies_of_rows(&two_copies(&red))), (true, false, true));
        assert!(draws_row_copies(&clear, &look(&[(&blue, 1.0)])));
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
        // The copies of the only fill's own Transform, as many as those of the object's.
        let mut by_fill = copying(7, None);
        let mut appearance = (*by_fill.appearance).clone();
        let effects = std::mem::take(&mut appearance.effects);
        appearance.items[0].effects_mut().extend(effects);
        by_fill.appearance = appearance.into();
        assert_eq!(parts(&by_fill), parts(&copying(7, None)));
        // A group's members paint with their own appearances, under the group's effect.
        let mut group = Node::group(NodeId(5), vec![Arc::new(square_node(2, Some(1.0))), Arc::new(square_node(3, Some(1.0)))]);
        group.appearance = Appearance { effects: copying(1, None).appearance.effects.clone(), ..Appearance::default() }.into();
        let unpainted = parts(&group);
        assert!(unpainted > one);
        // The group's own fill paints every member's outline once more, in a group in it too.
        let mut fill = (*group.appearance).clone();
        fill.set_fill(Paint::solid(Color::BLACK));
        group.appearance = fill.into();
        let painted = parts(&group);
        assert!(painted > unpainted, "the group's fill counts: {painted} parts, {unpainted} without it");
        let mut nested = Node::group(NodeId(6), vec![Arc::new(Node { appearance: Default::default(), ..group.clone() })]);
        nested.appearance = group.appearance.clone();
        assert_eq!(parts(&nested), painted);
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
        // The end of the last member's stroke, whose head is 4 long: at the path's end or halfway along
        // the head.
        for (short, end) in [(false, 10.0), (true, 8.0)] {
            let mut bare = group.clone();
            take_head(&mut bare, &mut 2, short).unwrap();
            let last = &bare.children().unwrap()[2];
            let path = last.path_data().unwrap().to_bezpath();
            let line = vectorcraft_doc::arrow::stroke_pieces(&path, last.appearance.stroke().unwrap()).line.bounding_box();
            assert!(line.x0.abs() < 1e-6 && (line.x1 - end).abs() < 1e-6, "{short}: {line:?}");
        }
        // An effect that changes the outline of a member or of its stroke moves its arrowhead elsewhere.
        let twist = Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 30.0}), visible: true };
        for on_stroke in [false, true] {
            let mut member = line(true, false, true).as_ref().clone();
            if on_stroke {
                member.appearance.items[0].effects_mut().push(twist.clone());
            } else {
                member.appearance.effects.push(twist.clone());
            }
            let mut twisted = Node::group(NodeId(1), vec![Arc::new(member), line(true, false, true)]);
            assert_eq!(take_head(&mut twisted.clone(), &mut 0, true), Some(BezPath::new()), "{on_stroke}");
            assert!(!take_head(&mut twisted, &mut 1, true).unwrap().elements().is_empty(), "{on_stroke}");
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
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        for (what, copy, alike) in [
            ("with its head", line(2, 50.0, 400.0, true), true),
            ("a shortened line", line(2, 50.0, 336.0, false), false),
            ("a whole line", line(2, 50.0, 400.0, false), false),
        ] {
            let look = Node::group(NodeId(3), vec![Arc::new(copy), Arc::new(line(4, 0.0, 400.0, true))]);
            assert_eq!(copied_alike(&live, &look, 1, None, NodeId(999), &shared, &mut Spent::default()), alike, "{what}");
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
        let at = |x: f64, area: f64| (Rect::new(x, 0.0, x + 10.0, 10.0), area);
        let places = [at(0.0, 100.0), at(40.0, 100.0)];
        let (none, whole, part) = (raster(&[]), (0..10, 255), (40..42, 255));
        let both = raster(&[whole.clone(), part.clone()]);
        let alike = |drawn: &Rendered| head_alike(&both, drawn, &none, &places);
        assert!(alike(&both));
        assert!(!alike(&raster(std::slice::from_ref(&whole))), "missing on the copy");
        assert!(!alike(&raster(std::slice::from_ref(&part))), "missing on the original");
        assert!(alike(&raster(&[whole.clone(), part.clone(), (20..35, 255)])), "much drawn elsewhere");
        // Faint on the copy: told from none only by a few levels.
        let faint = raster(&[whole, (40..50, 20)]);
        assert!(!head_alike(&faint, &faint, &none, &places));
        // Covered by other art, with a sliver of it that shows through faintly.
        let (cover, sliver) = (raster(&[(0..60, 255)]), raster(&[(0..40, 255), (40..42, 235), (42..60, 255)]));
        assert!(head_alike(&cover, &cover, &sliver, &places));
        assert!(!head_alike(&cover, &cover, &sliver, &[places[0], at(40.0, 10.0)]), "too small on the copy to tell from none");
        assert!(!head_alike(&none, &both, &none, &places), "drawn by the look alone");
        // Three close copies, each of them over at least half of the next: what one alone draws is a
        // small part of the pixels in its place.
        let close = [0.0, 4.0, 8.0].map(|x| at(x, 100.0));
        let (all, without) = (raster(&[(0..18, 255)]), raster(&[(0..8, 255), (10..18, 255)]));
        assert!(head_alike(&all, &all, &none, &close));
        assert!(!head_alike(&all, &without, &none, &close));
        // The original's and the second copy's in the same place, with the first copy's elsewhere.
        let back = [at(0.0, 100.0), at(40.0, 100.0), at(0.0, 100.0)];
        let (all, without) = (raster(&[(0..10, 255), (40..50, 255)]), raster(&[(0..8, 255), (40..50, 255)]));
        assert!(head_alike(&all, &all, &none, &back));
        assert!(!head_alike(&all, &without, &none, &back));
        let small = [at(0.0, 100.0), at(40.0, 10.0), at(0.0, 100.0)];
        assert!(head_alike(&all, &all, &none, &small), "a small one that shows in a place of its own");
        assert!(head_alike(&all, &without, &none, &back[..2]), "a small part of one that is alone in its place");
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
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let alike = |live: &Node, look: &Node| copied_alike(live, look, 1, None, NodeId(999), &shared, &mut Spent::default());
        for (large, small) in [(true, true), (true, false), (false, true)] {
            assert_eq!(alike(&live, &look(large, small)), large && small, "large {large}, small {small}");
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
        assert!(alike(&live, &covered));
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

    /// Dashes aligned to corners are written with their whole list, so they count and are drawn with it.
    #[test]
    fn an_aligned_dash_list_counts_as_long_as_it_is() {
        let dash = vectorcraft_doc::Dash { pattern: vec![6.0, 4.0, 6.0, 4.0], offset: 0.0, align_corners: true };
        let stroke = StrokeLayer { dash: Some(dash), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let mut n = square_node(1, None);
        let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 1}), visible: true }];
        n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() }.into();
        let mut read = CopyChecks::ALL;
        assert!(read.take(&n, &n.appearance));
        assert_eq!(CopyChecks::ALL.after_written(&n), Some(read));
        let mut drawn = n.clone();
        write_dashes(&mut drawn);
        assert_eq!(drawn.appearance, n.appearance);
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
        assert_eq!(made(serde_json::json!({"copies": "2"}), true), 2, "text, as a document can store it");
        assert_eq!(made(serde_json::json!({"copies": 2}), false), 0);
        assert_eq!(made(serde_json::json!({"copies": 2, "objects": false}), true), 2);
        assert_eq!(made(serde_json::json!({}), true), 0);
        let twice = Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2}), visible: true };
        assert_eq!(copies(&Appearance { effects: vec![twice.clone(), twice], ..Appearance::default() }) + 1, 3 * 3);
    }

    /// The last copy is taken off a Transform that stores its copies as text too.
    #[test]
    fn a_copy_is_taken_off_a_number_stored_as_text() {
        for (stored, left) in [(serde_json::json!(3), Some(2)), (serde_json::json!("3"), Some(2)), (serde_json::json!("0"), None)] {
            let mut n = square_node(1, None);
            n.appearance.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({ "copies": stored }), visible: true }];
            assert_eq!(with_one_copy_fewer(&n).map(|fewer| copies(&fewer.appearance)), left, "{:?}", n.appearance.effects);
        }
    }

    /// Copies that shrink or lie almost over each other add little ink, and one of them that the look
    /// doesn't draw still keeps the object from drawing as the look.
    #[test]
    fn a_faint_missing_copy_is_seen() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let with = |copies: u64, params: &serde_json::Value| {
            let mut n = square_node(1, Some(1.0));
            let mut params = params.clone();
            params["copies"] = copies.into();
            n.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            n
        };
        let alike = |live: &Node, look: &Node, copies: usize| copied_alike(live, look, copies, None, NodeId(999), &shared, &mut Spent::default());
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
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let alike = |a: &Node, b: &Node| drawn_alike(a, b, NodeId(999), &shared, &[], &mut Spent::default(), MAX_ANY).is_ok();
        let (none, other_none) = (square_node(1, None), square_node(2, None));
        assert!(alike(&none, &other_none));
        let (faint, other_faint) = (square_node(1, Some(0.02)), square_node(2, Some(0.02)));
        assert!(!alike(&faint, &other_faint));
        assert!(!alike(&none, &square_node(2, Some(1.0))));
    }

    #[test]
    fn empty_space_does_not_hide_blend_differences_over_a_backdrop() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let square = |id: u64, at: f64, gray: f32| {
            let path = craft_geom::shapes::rectangle(Rect::new(at, at, at + 100.0, at + 100.0));
            Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::rgb(gray, gray, gray)), Paint::None, 0.0))
        };
        let blended = |gray: f32, blend: BlendMode| {
            let mut far = square(2, 900.0, gray);
            far.blend = blend;
            Node::group(NodeId(3), vec![Arc::new(square(1, 0.0, 0.0)), Arc::new(far)])
        };
        let alike = |a: &Node, b: &Node| alike_over_backdrop(a, b, (NodeId(4), [NodeId(5), NodeId(6)]), &shared, &mut Spent::default());
        // Darken leaves the dark area, and Lighten the light one.
        for (gray, blend, want) in [
            (0.0, BlendMode::Normal, true),
            (0.0, BlendMode::Multiply, true),
            (0.0, BlendMode::Screen, false),
            (0.5, BlendMode::Darken, false),
            (0.5, BlendMode::Lighten, false),
        ] {
            assert_eq!(alike(&blended(gray, blend), &blended(gray, BlendMode::Normal)), want, "{gray} {blend:?}");
        }
    }

    /// A file holds no map version for a Free Distort, so the reader gives each the newer map. A save
    /// compares type with that map too, on the object and on its fills and strokes.
    #[test]
    fn a_save_draws_every_free_distort_with_the_map_that_is_read() {
        let distort = |id: &str| Effect { id: id.into(), params: serde_json::json!({"version": 0}), visible: true };
        let mut fill = FillLayer::new(Paint::None);
        fill.effects = vec![distort("distort.freeDistort")];
        let effects = vec![distort("distort.freeDistort"), distort("warp.arc")];
        let mut appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], effects, ..Default::default() };
        distort_as_read(&mut appearance);
        let maps = |effects: &[Effect]| effects.iter().map(|e| vectorcraft_effects::map_version(&e.params)).collect::<Vec<_>>();
        assert_eq!(maps(&appearance.effects), [vectorcraft_effects::WARP_NET, 0]);
        assert_eq!(maps(appearance.items[0].effects()), [vectorcraft_effects::WARP_NET]);
    }

    /// Each page an object is on takes one of the import's comparisons with pages. With none left,
    /// art on a page keeps its drawn art, and art on no page needs none.
    #[test]
    fn comparisons_with_pages_stop_at_their_limit() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let (live, drawn) = (square_node(1, Some(1.0)), square_node(2, Some(1.0)));
        let (page, other) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 60.0, 60.0));
        let mut spent = Spent { compared: MAX_PAGE_COMPARISONS - 2, ..Default::default() };
        assert_eq!(drawn_alike(&live, &drawn, NodeId(999), &shared, &[page, other], &mut spent, MAX_ANY), Ok(()));
        assert_eq!(spent.compared, MAX_PAGE_COMPARISONS);
        assert_eq!(drawn_alike(&live, &drawn, NodeId(999), &shared, &[page], &mut spent, MAX_ANY), Err(None));
        let off = Rect::new(500.0, 500.0, 600.0, 600.0);
        assert_eq!(drawn_alike(&live, &drawn, NodeId(999), &shared, &[off], &mut spent, MAX_ANY), Ok(()));
        assert_eq!(spent.compared, MAX_PAGE_COMPARISONS);
    }

    /// Strokes are tried at their own weight for a stroked path in the contents and one in an opacity
    /// mask there, not without a stroke or with Distort Appearance off.
    #[test]
    fn unbent_strokes_are_tried_for_stroked_paths_and_masks() {
        let path = |weight: f64| {
            let stroke = if weight > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
            let look = Appearance::basic(Paint::solid(Color::BLACK), stroke, weight);
            Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look)
        };
        let mut masked = path(0.0);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(path(4.0), true)));
        let mut plain = envelope_of(vec![Arc::new(path(4.0))]);
        let NodeKind::Envelope { options, .. } = &mut plain else { panic!("an envelope") };
        options.distort_appearance = false;
        let keeps = |kind: NodeKind| match unbent_strokes(&kind) {
            Some(NodeKind::Envelope { options, .. }) => options.keep_stroke_weight,
            _ => false,
        };
        assert!(keeps(envelope_of(vec![Arc::new(path(0.0)), Arc::new(path(4.0))])));
        assert!(keeps(envelope_of(vec![Arc::new(masked)])));
        assert!(!keeps(envelope_of(vec![Arc::new(path(0.0))])));
        assert!(!keeps(plain));
    }

    /// Bars 3 wide and 10 apart whose sides the drawn art has 0.25 further out: an envelope 68 long
    /// differs at the edges alone, in more of its pixels than [`MAX_ANY`], and draws alike when
    /// that share is allowed. One 4 times as large that differs in as large a share doesn't, nor does a
    /// small one with whole patches elsewhere.
    #[test]
    fn a_small_envelope_may_differ_along_more_of_its_edges() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let bars = |by: f64, out: f64, aside: f64| -> Vec<Arc<Node>> {
            let bar = |i: u32| {
                let x = f64::from(i) * 13.0 + aside;
                let path = Rect::new((x - out) * by, 0.0, (x + 3.0 + out) * by, 40.0 * by);
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                Arc::new(Node::path(NodeId(u64::from(i) + 1), craft_geom::shapes::rectangle(path), look))
            };
            (0..6).map(bar).collect()
        };
        let compared = |by: f64, out: f64, aside: f64| {
            let (w, h) = (68.0 * by, 40.0 * by);
            let mut kind = envelope_of(bars(by, 0.0, 0.0));
            let NodeKind::Envelope { kind: shape, .. } = &mut kind else { panic!("an envelope") };
            let points = vec![Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(0.0, h), Point::new(w, h)];
            **shape = EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] };
            let (live, drawn) = (Node::new(NodeId(20), kind), Node::group(NodeId(21), bars(by, out, aside)));
            let alike = |most: f64| drawn_alike(&live, &drawn, NodeId(999), &shared, &[], &mut Spent::default(), most);
            alike(MAX_ANY).map_err(|near| near.map(|any| (any > MAX_ANY, alike(any).is_ok())))
        };
        assert_eq!(compared(1.0, 0.0, 0.0), Ok(()));
        assert_eq!(compared(1.0, 0.25, 0.0), Err(Some((true, true))));
        assert_eq!(compared(4.0, 0.25, 0.0), Err(None));
        assert_eq!(compared(1.0, 0.0, 2.0), Err(None));
    }

    /// What a Transform's copies make is taken from what is left for effects each time an object is
    /// drawn to compare its copies, on opening and on saving, and with an anchor less left than that
    /// they aren't compared.
    #[test]
    fn copies_compared_take_from_the_budget() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let mut live = square_node(1, Some(1.0));
        let params = serde_json::json!({"scaleH": 50.0, "scaleV": 50.0, "moveH": 50.0, "copies": 3});
        live.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
        // The square's 4 anchors and four times as many, or three times with a copy fewer.
        let (all, fewer) = (4 + 16, 4 + 12);
        let opened = |anchors: usize| {
            let mut spent = Spent::with_work(EffectWork::new(anchors, 1_000_000));
            let alike = copied_alike(&live, &live, 3, None, NodeId(999), &shared, &mut spent);
            (alike, spent.work.anchors())
        };
        // Drawn twice beside itself, once beside the object with a copy fewer, and alone without copies.
        assert_eq!(opened(5 * all + fewer), (true, 0));
        assert!(!opened(5 * all + fewer - 1).0);
        let doc = Document::new(200.0, 100.0);
        let saved = |anchors: usize| {
            let mut work = EffectWork::new(anchors, 1_000_000);
            let shows = last_copy_shows(&live, &doc, &mut work);
            (shows, work.anchors())
        };
        assert_eq!(saved(all + fewer), (Some(true), 0));
        assert_eq!(saved(all + fewer - 1).0, None);
    }

    /// A path whose Transform scales, rotates or reflects its copy has its arrowhead compared where the
    /// copy has it, as large as the copy's stroke has it. That of a member of a group is compared with
    /// all that the group draws.
    #[test]
    fn an_arrowhead_is_compared_where_a_scaled_rotated_or_reflected_copy_has_it() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let line = |id: u64, from: (f64, f64), to: (f64, f64), width: f64, head: bool| {
            let mut bp = BezPath::new();
            bp.move_to(from);
            bp.line_to(to);
            let stroke = StrokeLayer { end_arrow: head.then_some(Arrowhead::Triangle), ..StrokeLayer::new(Paint::solid(Color::BLACK), width) };
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
            Node::path(NodeId(id), PathData::from_bezpath(&bp), appearance)
        };
        let transform = |params: serde_json::Value| Effect { id: "distort.transform".into(), params, visible: true };
        let original = |id: u64| line(id, (0.0, 0.0), (400.0, 0.0), 4.0, true);
        for (params, from, to, width) in [
            (serde_json::json!({"moveV": 100.0, "scaleH": 80.0, "scaleV": 80.0, "copies": 1}), (40.0, 100.0), (360.0, 100.0), 4.0),
            (serde_json::json!({"moveV": 100.0, "scaleH": 75.0, "scaleV": 75.0, "strokes": true, "copies": 1}), (50.0, 100.0), (350.0, 100.0), 3.0),
            (serde_json::json!({"rotate": 90.0, "copies": 1}), (200.0, 200.0), (200.0, -200.0), 4.0),
            (serde_json::json!({"moveV": 100.0, "reflectX": true, "copies": 1}), (400.0, 100.0), (0.0, 100.0), 4.0),
        ] {
            let mut live = original(1);
            live.appearance.effects = vec![transform(params.clone())];
            for head in [true, false] {
                let look = Node::group(NodeId(2), vec![Arc::new(line(3, from, to, width, head)), Arc::new(original(4))]);
                assert_eq!(copied_alike(&live, &look, 1, None, NodeId(999), &shared, &mut Spent::default()), head, "{params}");
            }
            let mut group = Node::group(NodeId(5), vec![Arc::new(original(6))]);
            group.appearance.effects = vec![transform(params.clone())];
            assert!(copied_alike(&group, &group, 1, None, NodeId(999), &shared, &mut Spent::default()), "{params}: a group");
        }
        // Another geometry effect: where the arrowheads are isn't known.
        let mut twisted = original(1);
        let twist = Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 0.0}), visible: true };
        twisted.appearance.effects = vec![twist, transform(serde_json::json!({"reflectX": true, "copies": 1}))];
        assert!(copied_alike(&twisted, &twisted, 1, None, NodeId(999), &shared, &mut Spent::default()));
        // A small arrowhead that isn't seen, on a second stroke: at 0% opacity it draws nothing.
        for (opacity, alike) in [(0.02, false), (0.0, true)] {
            let mut two = original(1);
            let AppearanceItem::Stroke(mut thin) = line(2, (0.0, 0.0), (1.0, 0.0), 0.5, true).appearance.items[0].clone() else { panic!("a stroke") };
            thin.opacity = opacity;
            two.appearance.items.push(AppearanceItem::Stroke(thin));
            two.appearance.effects = vec![transform(serde_json::json!({"moveV": 100.0, "copies": 1}))];
            assert_eq!(copied_alike(&two, &two, 1, None, NodeId(999), &shared, &mut Spent::default()), alike, "{opacity}");
        }
    }

    /// The drawings that compare an arrowhead take from what is left for effects too.
    #[test]
    fn arrowheads_compared_take_from_the_budget() {
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let line = |head: bool| {
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.line_to((100.0, 0.0));
            let stroke = StrokeLayer { end_arrow: head.then_some(Arrowhead::Triangle), ..StrokeLayer::new(Paint::solid(Color::BLACK), 4.0) };
            let params = serde_json::json!({"moveV": 50.0, "copies": 1});
            let effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            Node::path(
                NodeId(1),
                PathData::from_bezpath(&bp),
                Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() },
            )
        };
        let opened = |live: &Node, anchors: usize| {
            let mut spent = Spent::with_work(EffectWork::new(anchors, 1_000_000));
            let alike = copied_alike(live, live, 1, None, NodeId(999), &shared, &mut spent);
            (alike, spent.work.anchors())
        };
        let takes = |live: &Node| {
            let (alike, left) = opened(live, 1_000_000);
            assert!(alike);
            1_000_000 - left
        };
        let headed = line(true);
        let needed = takes(&headed);
        assert!(needed > takes(&line(false)));
        assert_eq!(opened(&headed, needed), (true, 0));
        assert!(!opened(&headed, needed - 1).0);
    }

    /// The effects in the tiles that the objects compared paint with are taken from what is left for
    /// effects, those in the tiles of a tile's own patterns too, each pattern once for each object.
    #[test]
    fn the_effects_in_pattern_tiles_count() {
        let copied = |id, copies: usize| {
            let mut n = square_node(id, Some(1.0));
            let params = serde_json::json!({"moveH": 5.0, "copies": copies});
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            n
        };
        let tiled = |mut n: Node, name: &str| {
            *n.appearance.items[0].paint_mut() = Paint::Pattern { pattern: name.into(), xf: Default::default() };
            Arc::new(n)
        };
        let outer = PatternDef::new("Outer", vec![tiled(copied(10, 2), "Inner"), tiled(square_node(11, Some(1.0)), "Inner")]);
        let patterns = [outer, PatternDef::new("Inner", vec![Arc::new(copied(12, 1))])];
        let (live, drawn) = (tiled(square_node(1, Some(1.0)), "Outer"), square_node(2, Some(1.0)));
        // The square's 4 anchors and three times as many, then the inner one's 4 and twice as many.
        let all = EffectWork::new((4 + 12) + (4 + 8), 1000);
        let mut spent = Spent::with_work(all);
        assert_eq!(spent.begin(&live, &drawn, &patterns).map(EffectWork::anchors), Ok(28));
        assert_eq!((spent.work.anchors(), spent.refused), (0, false));
        let mut short = Spent::with_work(EffectWork::new(27, 1000));
        assert_eq!(short.begin(&live, &drawn, &patterns), Err(false));
        assert!(short.refused);
        assert_eq!(Spent::with_work(all).begin(&live, &drawn, &[]).map(EffectWork::anchors), Ok(0), "no such patterns");
    }

    /// A path that a save writes live beside an envelope, whatever the envelope differs by, opens live
    /// after objects that spent nearly all of what the comparisons may differ by on the page, or all of
    /// it. An image or envelope doesn't, and the paths together have no more than their share.
    #[test]
    fn warped_paths_have_a_share_of_the_page_that_the_objects_before_them_leave() {
        let page = Rect::new(0.0, 0.0, 200.0, 100.0);
        let doc = Document::new(200.0, 100.0);
        let live = square_node(1, Some(1.0));
        let drawn = |up: f64| {
            let shape = kurbo::Shape::to_path(&Rect::new(10.0, 10.0 + up, 50.0, 50.0 + up), 0.1);
            let kind = NodeKind::Path { path: PathData::from_bezpath(&shape), rule: Default::default(), live: None, clipping: false, guide: false };
            Node { kind, ..square_node(2, Some(1.0)) }
        };
        // The look is drawn a little lower, so far that a save writes one such path and not a second.
        let saves_one = |look: &Node| {
            let mut save = WarpedTypeSave::new([page], &[None], &[None]);
            save.path_opens_live(&doc, &live, look, true) && {
                save.path_written();
                !save.path_opens_live(&doc, &live, look, true)
            }
        };
        let look = (1..60).map(|i| drawn(f64::from(i) * 0.05)).find(saves_one).expect("a look that takes most of the share");
        let shared = Shared { patterns: &[], images: &BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let alike = |spent: &mut Spent| warped_alike(&live, &look, None, NodeId(999), &shared, &[page], spent);
        for share in [0.48, 0.5] {
            let mut spent = Spent { pages: vec![(page, MAX_DIFFERENCE * share, MAX_SOLID_DIFFERENCE * share)], ..Default::default() };
            assert!(!alike(&mut spent), "{share}: an envelope has no room");
            assert!(spent.for_path(alike), "{share}: a path has its own");
            assert_eq!(spent.compared, 2, "{share}");
            assert!(spent.on(page).0 > MAX_DIFFERENCE * share, "{share}: {spent:?}");
            let after = spent.pages.clone();
            assert!(!spent.for_path(alike), "{share}: a second path is past the paths' share");
            assert_eq!(spent.pages, after, "{share}");
            assert!(spent.on(page).0 <= MAX_DIFFERENCE * 0.625 + 1e-9, "{share}: {spent:?}");
        }
        // With the page to themselves, paths have all of what the comparisons may differ by.
        let mut spent = Spent::default();
        assert!(spent.for_path(alike) && spent.for_path(alike));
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
        let dashed = vec![DashedLook { slot, look: Some(look), characters, style: String::new(), styled: Arc::new(styled), brushed: 0 }];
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

    /// A look in a layer at 0% opacity draws nothing on the page, and leaves no area out of the
    /// comparisons with it.
    #[test]
    fn type_with_aligned_dashes_in_a_transparent_layer_leaves_no_area_out() {
        let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
        let (layer, text) = (doc.layers[0].id, doc.layers[0].children().unwrap()[1].id);
        doc.node_mut(layer).unwrap().opacity = 0.0;
        assert_eq!(settled(&mut doc, &mut warped, false), (1, vec![(text, 1)], 0));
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

    /// A clipping group has the box of what its clipping path shows of its members that paint. The path's
    /// own box counts where it paints, and where a member is type or has an effect or a brush.
    #[test]
    fn a_clipping_group_has_the_box_of_what_it_shows() {
        // GUARDS: a clipping path over most of a page hid a difference of other art from the page check.
        let square = |x: f64, y: f64, s: f64, painted: bool| {
            let mut n = square_node(1, painted.then_some(1.0));
            let NodeKind::Path { path, .. } = &mut n.kind else { panic!("{n:?}") };
            *path = PathData::from_bezpath(&kurbo::Shape::to_path(&Rect::new(x, y, x + s, y + s), 0.1));
            Arc::new(n)
        };
        let clipping = |clip: Arc<Node>, members: &[Arc<Node>]| {
            let children = std::iter::once(clip).chain(members.iter().cloned()).collect();
            Arc::new(Node::new(NodeId(2), NodeKind::Group { children, clip: true }))
        };
        let (all, small) = (Rect::new(0.0, 0.0, 400.0, 400.0), Rect::new(390.0, 20.0, 410.0, 40.0));
        let (bare, member) = (square(0.0, 0.0, 400.0, false), square(390.0, 20.0, 20.0, true));
        let hidden = Arc::new(Node { visible: false, ..(*square(100.0, 100.0, 50.0, true)).clone() });
        let mut slot = Node::group(NodeId(3), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        let mut moved = (*square(500.0, 20.0, 20.0, true)).clone();
        let mut appearance = (*moved.appearance).clone();
        appearance.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveX": -200.0}), visible: true }];
        moved.appearance = appearance.into();
        let beside = [square(-50.0, 20.0, 20.0, true), square(500.0, 20.0, 20.0, true)];
        // A group clips too, and shows all of its box where a path in it paints or it has a clipping path.
        let grouped = |n: Arc<Node>| Arc::new(Node::group(NodeId(6), vec![n]));
        let nested = clipping(bare.clone(), std::slice::from_ref(&bare));
        let cases = [
            (clipping(grouped(bare.clone()), std::slice::from_ref(&member)), Some(small.intersect(all))),
            (clipping(grouped(square(0.0, 0.0, 400.0, true)), std::slice::from_ref(&member)), Some(all)),
            (clipping(grouped(nested), std::slice::from_ref(&member)), Some(all)),
            (clipping(bare.clone(), &[member.clone(), hidden, bare.clone()]), Some(small.intersect(all))),
            (clipping(square(0.0, 0.0, 400.0, true), std::slice::from_ref(&member)), Some(all)),
            (clipping(bare.clone(), &[member.clone(), Arc::new(slot)]), Some(all)),
            (clipping(bare.clone(), &[member, Arc::new(moved)]), Some(all)),
            (clipping(bare.clone(), &beside), None),
            (clipping(bare.clone(), &[Arc::new(Node::group(NodeId(5), beside.iter().cloned().chain([bare]).collect()))]), None),
        ];
        for (i, (group, shown)) in cases.into_iter().enumerate() {
            assert_eq!(shown_bounds(&group, None), shown, "{i}");
            assert_eq!(shown_bounds(&Node::group(NodeId(4), vec![group]), None), shown, "{i} in a group");
        }
        // A symbol instance counts as its art does, once that is measured.
        let mut doc = Document::new(400.0, 400.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Dot".into(), art: square(390.0, 20.0, 20.0, true), dynamic: false });
        let placed = Arc::new(Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY }));
        let group = clipping(square(0.0, 0.0, 400.0, false), &[placed]);
        assert_eq!(shown_bounds(&group, Some(&SymbolArt::new(&doc, None))), Some(small.intersect(all)));
    }

    /// Without the art at 0% opacity, a symbol that shows it through an instance keeps its size in type.
    #[test]
    fn symbols_without_clear_art_keep_their_size_in_type() {
        let mut clear = square_node(2, Some(1.0));
        if let NodeKind::Path { path, .. } = &mut clear.kind {
            *path = PathData::from_bezpath(&kurbo::Shape::to_path(&Rect::new(300.0, 10.0, 340.0, 50.0), 0.1));
        }
        clear.opacity = 0.0;
        let inner = Node::group(NodeId(3), vec![Arc::new(square_node(1, Some(1.0))), Arc::new(clear)]);
        let outer = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
        let mut doc = Document::new(400.0, 400.0);
        for (name, art) in [("Inner", inner), ("Outer", outer)] {
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let without = without_clear_art(&doc).unwrap();
        let widths = |d: &Document| {
            let placed = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
            let shown = placed.visual_bounds_with(&d.symbol_boxes()).unwrap();
            [shown.width(), d.inline_art_bounds("Outer").unwrap().width()]
        };
        assert_eq!([widths(&doc), widths(&without)], [[330.0, 330.0], [40.0, 330.0]]);
    }

    /// Type in a layer or a group at 0% opacity takes the place of its look, whose box isn't left out of
    /// the comparisons with the page: neither shows.
    #[test]
    fn a_look_in_a_container_at_no_opacity_leaves_no_box_out() {
        // GUARDS: a difference of other art in the box went unseen.
        for in_group in [false, true] {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let layer = doc.layers[0].id;
            let text = doc.layers[0].children().unwrap()[1].id;
            let mut round = layer;
            if in_group {
                let members = doc.layers[0].children().unwrap().clone();
                for n in &members {
                    doc.remove(n.id).unwrap();
                }
                let group = Node::group(doc.alloc_id(), members);
                round = group.id;
                doc.insert(Some(layer), 0, group).unwrap();
            }
            doc.node_mut(round).unwrap().opacity = 0.0;
            let mut restyled = vec![];
            let live = warped.settle_dashed(&mut doc, &mut [], |_| Some(text), &HashMap::new(), &BTreeSet::new(), &mut restyled).live;
            assert_eq!((live, restyled), (vec![text], vec![]), "{in_group}");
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

    /// Type that takes the place of its look and of the group of both takes the opacity mask of that group.
    /// Where the type has a mask too, the group stays round it.
    #[test]
    fn type_with_aligned_dashes_takes_the_opacity_mask_of_its_group() {
        for own_mask in [false, true] {
            let (mut doc, mut warped) = dashed_type(false, true, Some(aligned(vec![6.0, 4.0])));
            let [look, mut text] = look_and_text(&mut doc);
            let art = Arc::new(square_node(doc.alloc_id().0, None));
            let mask = masked_square(&mut doc, &art).extras().mask.clone();
            if own_mask {
                Arc::make_mut(&mut text).extras_mut().mask = mask.clone();
            }
            let (id, slot, layer) = (text.id, warped.dashed[0].slot, doc.layers[0].id);
            let mut group = Node::group(doc.alloc_id(), vec![look, text]);
            group.extras_mut().mask = mask;
            let round = group.id;
            doc.insert(Some(layer), 0, group).unwrap();
            let grouped = HashMap::from([(slot, round)]);
            let settled = warped.settle_dashed(&mut doc, &mut [], |_| Some(id), &grouped, &BTreeSet::new(), &mut vec![]);
            assert_eq!((settled.live, settled.ungrouped), (vec![id], if own_mask { vec![] } else { vec![slot] }), "{own_mask}");
            let [n] = doc.layers[0].children().unwrap().as_slice() else { panic!("{:#?}", doc.layers[0]) };
            assert_eq!((n.id, mask_of(n).id), (if own_mask { round } else { id }, art.id), "{own_mask}");
        }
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
            let (look, styled) = (Some(copies[0].id), of_layer.styled.clone());
            let copy = DashedLook { slot, look, characters: true, style: String::new(), styled, brushed: 0 };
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
        doc.raster_effects_ppi = 144.0;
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
        LAST_COMPARISON_PPI.set(None);
        assert_eq!(warped.settle_masked(&mut doc, &mut [(2, &mut aside)]), 1);
        assert_eq!(LAST_COMPARISON_PPI.get(), Some(doc.raster_effects_ppi));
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
                doc.layers.iter().for_each(|l| collect_shown(l, Around::layers(non_printing), &mut shown));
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

    /// What is at 0% opacity, or in or on something that is, paints nothing, so the objects in masks there
    /// take no comparison and none of the page's share. An object at 0% that knocks out what is below it, that
    /// clips, or whose outline a stroke of its group paints, shows by its shape and takes one, and so does an
    /// object whose mask art shows elsewhere too.
    #[test]
    fn objects_in_masks_at_no_opacity_take_no_share() {
        for (clear, around, drawn) in [
            ("layer", "", false),
            ("group", "", false),
            ("masked object", "", false),
            ("masked object", "shared", true),
            ("mask's root", "", false),
            ("object in the mask", "", false),
            ("object in the mask", "knockout", true),
            ("object in the mask", "knockout by opacity", false),
            ("object in the mask", "clips", true),
            ("object in the mask", "stroked", true),
            ("object in the mask", "in a group that clips", true),
            ("nothing", "", true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let (mut live, look) = square_and_look(&mut doc, 2.0);
            let id = live.id;
            let opacity = |what: &str| if what == clear { 0.0 } else { 1.0 };
            live.opacity = opacity("object in the mask");
            live.knockout_shape = around == "knockout by opacity";
            if around == "in a group that clips" {
                live = Node::group(doc.alloc_id(), vec![Arc::new(live)]);
                live.knockout = Knockout::Off;
            }
            let clip = matches!(around, "clips" | "in a group that clips");
            let mut children = vec![Arc::new(live), Arc::new(square_node(doc.alloc_id().0, Some(1.0)))];
            if !clip {
                // Over the other square, which it knocks out in a knockout group.
                children.reverse();
            }
            let mut root = Node::new(doc.alloc_id(), NodeKind::Group { children, clip });
            root.opacity = opacity("mask's root");
            match around {
                "knockout" | "knockout by opacity" => root.knockout = Knockout::On,
                "stroked" => root.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into(),
                _ => {}
            }
            let art = Arc::new(root);
            let mut object = masked_square(&mut doc, &art);
            object.opacity = opacity("masked object");
            let object_id = object.id;
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
            group.opacity = opacity("group");
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, group).unwrap();
            doc.node_mut(layer).unwrap().opacity = opacity("layer");
            if around == "shared" {
                let other = masked_square(&mut doc, &art);
                doc.insert(Some(layer), 1, other).unwrap();
            }
            let what = format!("{clear} {around}");
            let mut shown = BTreeSet::new();
            doc.layers.iter().for_each(|l| collect_shown(l, Around::layers(false), &mut shown));
            assert_eq!(shown.contains(&object_id), !matches!(clear, "layer" | "group" | "masked object"), "{what}");
            let found = objects_in_masks(&doc.layers, &[], &HashSet::from([id]), false);
            assert_eq!(found[&id].shown, drawn, "{what}");
            let pages = vec![Rect::new(0.0, 0.0, 100.0, 100.0)];
            let mut warped = WarpedType { pages, masked: BTreeMap::from([(id, look)]), ..Default::default() };
            assert_eq!(warped.settle_masked(&mut doc, &mut []), 0, "{what}");
            assert_eq!(warped.spent.compared, usize::from(drawn), "{what}");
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

    /// The look that takes the place of an object in a mask takes the object's own opacity mask too where one
    /// of its two pieces has none, and leaves it out where both have one.
    #[test]
    fn a_look_in_a_mask_takes_the_mask_that_its_pieces_do_not_all_have() {
        // GUARDS: one masked piece in the look was enough for the object's mask to go.
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (masked_pieces, takes) in [(1, true), (2, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let (mut live, mut look) = square_and_look(&mut doc, 20.0);
            let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let art = Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(page), white));
            let mask = masked_square(&mut doc, &art).extras().mask.clone();
            for piece in look.children_mut().unwrap().iter_mut().take(masked_pieces) {
                Arc::make_mut(piece).extras_mut().mask = mask.clone();
            }
            live.extras_mut().mask = mask;
            let id = live.id;
            let mut warped = WarpedType { pages: vec![page], masked: BTreeMap::from([(id, look)]), ..Default::default() };
            let object = masked_square(&mut doc, &Arc::new(live));
            doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
            assert_eq!(warped.settle_masked(&mut doc, &mut []), 1, "{masked_pieces}");
            let taken = mask_of(&doc.layers[0].children().unwrap()[0]);
            assert_eq!((taken.id, taken.children().map(Vec::len)), (id, Some(2)), "{masked_pieces}");
            assert_eq!(taken.extras().mask.as_ref().map(|m| m.art.id), takes.then_some(art.id), "{masked_pieces}");
        }
    }

    /// The look that takes the place of warped type on a layer takes the type's opacity mask where a piece of
    /// it has none or only an image's alpha channel, and leaves it out where all its pieces have one.
    #[test]
    fn a_look_takes_the_mask_of_warped_type_that_its_pieces_do_not_all_have() {
        // GUARDS: a masked piece or an alpha channel in the look was enough for the type's mask to go.
        for (what, masked_pieces, alpha, takes) in
            [("one masked piece", 1, false, true), ("two masked pieces", 2, false, false), ("alpha channels", 2, true, true)]
        {
            let mut doc = Document::new(100.0, 100.0);
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 50.0), "TILT", Default::default()))));
            let mut appearance = Appearance::default();
            appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: true });
            text.appearance = appearance.into();
            let slot = text.id;
            let (_, mut look) = square_and_look(&mut doc, 20.0);
            let [own, on_piece] = [(); 2].map(|()| Arc::new(square_node(doc.alloc_id().0, Some(1.0))));
            let piece_mask = masked_square(&mut doc, &on_piece).extras().mask.clone();
            text.extras_mut().mask = masked_square(&mut doc, &own).extras().mask.clone();
            for piece in look.children_mut().unwrap().iter_mut().take(masked_pieces) {
                Arc::make_mut(piece).extras_mut().mask = piece_mask.clone();
            }
            let pieces: Vec<NodeId> = look.children().unwrap().iter().map(|n| n.id).collect();
            let mut warped = WarpedType::unchecked(vec![(slot, look)]);
            warped.alpha_masked.extend(pieces.into_iter().filter(|_| alpha));
            doc.insert(Some(doc.layers[0].id), 0, text).unwrap();
            let settled = warped.settle_with(&mut doc, &mut [], |s| Some((s, s)), &BTreeSet::new(), &mut vec![]);
            assert_eq!(settled, (1, 0), "{what}");
            let taken = doc.node(slot).unwrap();
            assert_eq!(taken.children().map(Vec::len), Some(2), "{what}");
            assert_eq!(taken.extras().mask.as_ref().map(|m| m.art.id), takes.then_some(own.id), "{what}");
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
        assert_eq!(compared_in_masks(&[Arc::new(object)], &warped.masked, false, &HashSet::new()), own);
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
            assert_eq!(compared_in_masks(&doc.layers, &warped.masked, false, &HashSet::new()), own, "{shows}");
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
    /// that is compared with a look of its own. One that draws elsewhere than its look takes the look. One
    /// whose look holds its shadow is compared with the shadow.
    #[test]
    fn images_in_masks_are_compared_without_their_shadows() {
        // GUARDS: a shadow counted as a difference from the look, which replaced the image or its group.
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        // With `shadowed`, how far the look's own shadow is from where the shadow falls, and whether the
        // image is already known to match with its shadow. One that isn't is compared without it and then
        // with it.
        let cases = [
            (false, 0.0, None, (0, 1)),
            (true, 0.0, None, (0, 1)),
            (false, 5.0, None, (1, 2)),
            (false, 0.0, Some((0.0, true)), (0, 1)),
            (true, 0.0, Some((0.0, true)), (0, 1)),
            (false, 0.0, Some((20.0, true)), (1, 1)),
            (false, 0.0, Some((0.0, false)), (0, 2)),
        ];
        for (in_group, moved, shadowed, want) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let pixels = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![0, 0, 0]).unwrap();
            let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
            let blob = ImageBlob::png(png);
            let key = blob.content_key();
            doc.images.insert(key.clone(), blob);
            let image = |id: NodeId, x: f64, y: f64| {
                let xf = Affine::new([40.0, 0.0, 0.0, 40.0, x, y]);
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
            let mut live = image(doc.alloc_id(), 10.0, 10.0);
            let mut appearance = (*live.appearance).clone();
            let shadow = serde_json::json!({"x": 10.0, "y": 10.0, "blur": 0.0, "opacity": 100.0});
            appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
            live.appearance = appearance.into();
            let own_shadow = shadowed.map(|(apart, _): (f64, bool)| image(doc.alloc_id(), 20.0 + apart, 20.0));
            let drawn = image(doc.alloc_id(), 10.0 + moved, 10.0);
            let look = Node::group(doc.alloc_id(), own_shadow.into_iter().chain([drawn]).map(Arc::new).collect());
            let mut warped = WarpedType { pages: vec![page], masked: BTreeMap::from([(live.id, look.clone())]), ..Default::default() };
            warped.shadows_in_look.extend(shadowed.filter(|(_, known)| *known).map(|_| live.id));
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
            let replaced = warped.settle_masked(&mut doc, &mut []);
            assert_eq!((replaced, warped.spent.compared), want, "in a group: {in_group}, moved: {moved}, {shadowed:?}");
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
            // Copies as a decimal number or as text, and switches as numbers.
            (vec![transform(serde_json::json!({"scaleH": "50", "scaleV": 50.0, "copies": 3.0, "strokes": 1}))], 0.125),
            (vec![transform(serde_json::json!({"scaleH": 50.0, "scaleV": 50.0, "copies": "3", "objects": 0, "strokes": true}))], 0.5),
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
        let mut work = OPEN_WORK;
        match as_painted(&kind, &painted_of(&kind, &mut work).unwrap()?) {
            Some(NodeKind::Envelope { options, .. }) => Some(options.bounds_margin),
            _ => None,
        }
    }

    /// An envelope of type with Distort Appearance, checked as it is and not drawn as its drawn art,
    /// is next checked mapped from what its type paints. Where its effects leave too little to measure
    /// that, it keeps its drawn art because the import has too little left. With enough left, it keeps
    /// it because it draws apart from it.
    #[test]
    fn an_envelope_of_type_whose_paint_is_not_measured_stops_at_the_budget() {
        vectorcraft_text::register_envelope_ink();
        let mut text = type_node(900, CharStyle::default());
        let copies = serde_json::json!({"moveH": 5.0, "copies": 2});
        text.appearance.effects.push(Effect { id: "distort.transform".into(), params: copies, visible: true });
        // It has no strokes to map from, so what its type paints is its second way.
        assert_eq!(stroked_margin(vec![Arc::new(text.clone())]), None);
        let entries = [("AIDeformStyle", 1.0), ("AIDeformOptionsKey", 1.0), ("DeformStyle", 1.0), ("DeformValue", 0.3)];
        let entries = entries.map(|(key, value)| (Some(key.to_string()), vec![super::super::obj::V::Num(value)])).to_vec();
        let obj = Obj { entries, ..Default::default() };
        let cost = |n: &Node| EffectWork::new(1_000_000, 1_000_000).work_out(n).unwrap().anchors();
        // What one drawing of the envelope takes, and measuring its type.
        let kind = live(&obj, Some(Node::group(NodeId(901), vec![])), vec![text.clone()], 1.0).unwrap();
        let (drawing, measuring) = (cost(&Node::new(NodeId(902), kind)), cost(&text));
        // The type's effects draw on it before it is bent, so both take the same.
        assert!(measuring > 0);
        assert_eq!(drawing, measuring);
        let settled = |anchors: usize| {
            let mut doc = Document::new(100.0, 100.0);
            let (layer, drawn, slot_id) = (doc.layers[0].id, doc.alloc_id(), doc.alloc_id());
            let mut art = square_node(1, Some(1.0));
            art.id = drawn;
            doc.insert(Some(layer), 0, art).unwrap();
            let mut slot = Node::group(slot_id, vec![]);
            slot.name = Some("\u{0}text0:0".into());
            let envelope =
                TypedEnvelope { obj: obj.clone(), before: Some(Node::group(doc.alloc_id(), vec![])), inner: vec![slot], drawn, scale: 1.0 };
            let spent = Spent::with_work(EffectWork::new(anchors, 1_000_000));
            let mut warped = WarpedType { envelopes: vec![envelope], checks: 8, spent, ..Default::default() };
            let settled = warped.settle_envelopes(&mut doc, |_, _| Some((NodeId(900), text.clone())));
            assert!(doc.node(drawn).is_some(), "{anchors}: the drawn art stays");
            (settled.live, settled.kept, warped.checks, warped.spent.work.anchors())
        };
        // One drawing, then an anchor less than measuring takes: the second way isn't checked.
        let (live, kept, checks, left) = settled(drawing + measuring - 1);
        assert_eq!((live, kept, checks), (0, vec![TypeKept::Budget], 7));
        assert!(left < measuring, "{left}: the drawing is spent, and what measuring took before it stopped");
        let (live, kept, ..) = settled(1_000_000);
        assert_eq!((live, kept), (0, vec![TypeKept::Differs]));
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
