use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{Deserialize, NodeId, PathData, Serialize};
use crate::Node;

// =====================================================================================
// Data
// =====================================================================================

/// Blend Options → Spacing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendSpacing {
    /// Step count chosen from the colour difference (or the distance when colours match).
    #[default]
    SmoothColor,
    /// Specified number of steps between each pair of key objects (1–1000).
    Steps(u32),
    /// Specified distance in points between steps, with values below 0.01 pt counted as 0.01 pt.
    /// Measures along an edited or replaced spine where it has length between the keys.
    /// Otherwise, measures between corresponding edges, or between centers if either key has no
    /// bounds, is a symbol instance, or contains one.
    Distance(f64),
}

/// Blend Options → Orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendOrientation {
    #[default]
    AlignToPage,
    AlignToPath,
}

/// Distribution of blend steps, as offered by the Blend panel's Type menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendEaseType {
    #[default]
    In,
    Out,
    InOut,
    OutIn,
}

impl BlendEaseType {
    pub fn id(self) -> &'static str {
        match self {
            Self::In => "easeIn",
            Self::Out => "easeOut",
            Self::InOut => "easeInOut",
            Self::OutIn => "easeOutIn",
        }
    }
}

/// Blend panel Type and Ramp. Ramp is a fraction from 0 (even) to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlendEase {
    #[serde(default)]
    pub kind: BlendEaseType,
    #[serde(default, deserialize_with = "blend_ramp")]
    pub ramp: f64,
}

impl BlendEase {
    pub fn is_linear(&self) -> bool {
        self.ramp <= 0.0
    }

    /// Only the default Type and Ramp can be omitted without losing a chosen Type at Ramp 0.
    pub fn is_default(&self) -> bool {
        self.kind == BlendEaseType::In && self.ramp == 0.0
    }

    /// A monotone polynomial distribution, blended with even spacing by Ramp. Public help
    /// describes the four distributions, not their numeric curves; these curves are original.
    pub fn apply(&self, u: f64) -> f64 {
        let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
        let r = if self.ramp.is_finite() { self.ramp.clamp(0.0, 1.0) } else { 0.0 };
        let eased = match self.kind {
            BlendEaseType::In => u * u,
            BlendEaseType::Out => u * (2.0 - u),
            BlendEaseType::InOut => u * u * (3.0 - 2.0 * u),
            BlendEaseType::OutIn if u < 0.5 => 2.0 * u * (1.0 - u),
            BlendEaseType::OutIn => 0.5 + 2.0 * (u - 0.5) * (u - 0.5),
        };
        u + r * (eased - u)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlendSpec {
    #[serde(default)]
    pub spacing: BlendSpacing,
    #[serde(default)]
    pub orientation: BlendOrientation,
    /// Acceleration of the steps' shapes and positions along the spine between two keys.
    #[serde(default, skip_serializing_if = "BlendEase::is_default")]
    pub ease: BlendEase,
    /// Independent color acceleration. -100..100, with 0 preserving the even color ramp.
    #[serde(default, rename = "colorShift", skip_serializing_if = "is_zero", deserialize_with = "blend_color_shift")]
    pub color_shift: f64,
    /// Replaced spine. `None` = the straight lines between the key objects' centres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spine: Option<PathData>,
    /// The anchor of the spine's first subpath each key object sits on (a spine edited on the
    /// canvas: moving a key moves its anchor and the other way round). Empty: the keys spread
    /// evenly along the spine by arc length (Replace Spine).
    #[serde(default, rename = "keyAnchors", skip_serializing_if = "Vec::is_empty")]
    pub key_anchors: Vec<u32>,
    /// The steps between two keys pinned to the spine's anchors (`key_anchors`) go evenly by the
    /// curve parameter of the spine's segments, so they sit closer together where a curve's
    /// handles are short. Off: evenly by arc length. The `.ai` reader sets it for a blend whose
    /// file draws its steps so.
    #[serde(default, rename = "evenAlongCurves", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub even_along_curves: bool,
    /// Per key object, the anchor the blend starts from (Blend tool clicks on anchor points),
    /// counted through the key's paths and their subpaths in order
    /// ([`crate::blend::start_paths`]); `None`: chosen so closed shapes don't twist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starts: Vec<Option<u32>>,
    /// The blend was made without a spine (Create Spine › Never): it has no spine to show, edit,
    /// reverse or release, and no easing. Its steps still sit on the straight lines between the
    /// key centers. Replace Spine gives it one.
    #[serde(default, rename = "noSpine", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub no_spine: bool,
    /// Fill to Stroke as Rings: between a closed key with only a fill and a closed key with only a
    /// stroke, each step draws no fill and an inside stroke whose weight goes from filling the
    /// step to the part of the stroke key's stroke inside its path
    /// ([`crate::blend::Lerp::with_rings`]). Off: the steps keep the fill and grow or hide the
    /// stroke.
    #[serde(default, rename = "rings", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub rings: bool,
    /// Blend Stroke Edges: between two closed keys whose strokes have different alignments, the
    /// inner and the outer edge of each step's stroke go evenly from one key's to the other's
    /// ([`crate::blend::Lerp::with_stroke_edges`]). Off: the alignment switches halfway.
    #[serde(default, rename = "strokeEdges", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub stroke_edges: bool,
    /// Per pair of neighboring keys, how their closed contours were matched when the blend was
    /// made ([`crate::blend::blend_matches`]). A match is used while the pair keeps its contour
    /// layout and member order, and the match keeps its drawn winding, normalization, and fold.
    /// Missing or outdated matches are worked out when the blend is drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_matches")]
    pub matches: Vec<BlendPairMatches>,
    /// Source color differences for a temporary separation plate. Set before the keys are recolored.
    #[serde(skip)]
    pub plate_color_distances: Vec<Option<f64>>,
    /// Composite keys for measuring Smooth Color after separation changes strokes and fills.
    #[serde(skip)]
    pub plate_source_keys: Vec<Arc<Node>>,
    /// In a copy of a blend with Align to Path whose keys are where it draws them
    /// ([`crate::hit::placed_keys`]), the keys as the document stores them. The steps are made from those
    /// and turned after that. Empty in any other blend.
    #[serde(skip)]
    pub stored_keys: Vec<Arc<Node>>,
    /// Which numbering of its points the spine has ([`Self::renumber_spine`]).
    #[serde(skip)]
    pub spine_numbering: SpineNumbering,
}

/// Which numbering of its points a blend's spine has. An edit that gives numbers to other points, some
/// or all of them, gives the spine a new one, and Undo brings back the one before. Editing state, not document
/// content: two blends are equal whatever numbering they have ([`Self::is`] compares them).
#[derive(Clone, Copy, Debug, Default)]
pub struct SpineNumbering(u64);

impl SpineNumbering {
    /// Whether the two are the same numbering.
    pub fn is(self, other: Self) -> bool {
        self.0 == other.0
    }
}

impl PartialEq for SpineNumbering {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl BlendSpec {
    /// Note that an edit gave the numbers of the spine's points to other points, so that a tool which
    /// holds points by number can tell ([`Self::spine_numbering`]).
    pub fn renumber_spine(&mut self) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.spine_numbering = SpineNumbering(LAST.fetch_add(1, Ordering::Relaxed) + 1);
    }

    /// Retarget stored matches after a copy assigns fresh IDs to the keys and their descendants.
    /// For ambiguous old key IDs, use a complete match list by position when the key counts
    /// agree; otherwise discard the matches. A pair with a member ID that several descendants
    /// share takes its new member IDs by the contours' positions.
    pub fn remap_matches(&mut self, before: &[Arc<Node>], after: &[Arc<Node>]) {
        if self.matches.is_empty() {
            return;
        }
        if crate::blend::ambiguous_ids(before.iter().map(|key| key.id)) {
            if before.len() != after.len() || self.matches.len() != before.len().saturating_sub(1) {
                self.matches.clear();
                return;
            }
            self.matches = std::mem::take(&mut self.matches)
                .into_iter()
                .enumerate()
                .filter_map(|(index, mut pair)| {
                    if !pair.members.is_empty() {
                        pair.members = self.members_by_position(before, after, index, &pair)?;
                    }
                    pair.keys = [after.get(index)?.id, after.get(index + 1)?.id];
                    Some(pair)
                })
                .collect();
            return;
        }
        // Each key's place and new ID.
        let keys: HashMap<_, _> = before.iter().zip(after).enumerate().map(|(i, (old, new))| (old.id, (i, new.id))).collect();
        // Each descendant's new ID, or `None` for an old ID that names several of them.
        let mut renamed = HashMap::new();
        if self.matches.iter().any(|pair| !pair.members.is_empty()) {
            let mut old_ids = Vec::new();
            let mut new_ids = Vec::new();
            for (old, new) in before.iter().zip(after) {
                old.walk(&mut |node| old_ids.push(node.id));
                new.walk(&mut |node| new_ids.push(node.id));
            }
            for (old, new) in old_ids.into_iter().zip(new_ids) {
                renamed.entry(old).and_modify(|id| *id = None).or_insert(Some(new));
            }
        }
        self.matches = std::mem::take(&mut self.matches)
            .into_iter()
            .filter_map(|mut pair| {
                let [a, b] = pair.keys;
                let (&(index, a), &(next, b)) = (keys.get(&a)?, keys.get(&b)?);
                if pair.members.iter().flatten().flatten().any(|id| renamed.get(id) == Some(&None)) {
                    // Only neighboring keys use their match.
                    if next != index + 1 {
                        return None;
                    }
                    pair.members = self.members_by_position(before, after, index, &pair)?;
                } else {
                    for id in pair.members.iter_mut().flatten().flatten() {
                        *id = (*renamed.get(id)?)?;
                    }
                }
                pair.keys = [a, b];
                Some(pair)
            })
            .collect();
    }

    /// The new member IDs of `pair`, the match of the keys at `index` and after it, read from the
    /// contours' places.
    fn members_by_position(
        &self,
        before: &[Arc<Node>],
        after: &[Arc<Node>],
        index: usize,
        pair: &BlendPairMatches,
    ) -> Option<Vec<[Option<NodeId>; 2]>> {
        let old = [before.get(index)?.as_ref(), before.get(index + 1)?.as_ref()];
        let new = [after.get(index)?.as_ref(), after.get(index + 1)?.as_ref()];
        crate::blend::remapped_members(old, new, (self.start(index), self.start(index + 1)), pair)
    }
}

impl Node {
    /// Resolve stored blend matches in key order before imports or generated copies normalize IDs.
    pub fn resolve_blend_matches(&mut self) {
        if let crate::NodeKind::Blend { children, spec } = &mut self.kind
            && !spec.matches.is_empty()
        {
            spec.matches = crate::blend::blend_matches(children, spec);
        }
    }

    /// Update descendant IDs while keeping the blend's stored matches attached to its keys.
    pub fn remap_blend_child_ids(&mut self, update: impl FnOnce(&mut Self)) {
        let old_keys = match &self.kind {
            crate::NodeKind::Blend { children, spec } if !spec.matches.is_empty() => Some(children.clone()),
            _ => None,
        };
        update(self);
        if let (Some(old_keys), crate::NodeKind::Blend { children, spec }) = (old_keys, &mut self.kind) {
            spec.remap_matches(&old_keys, children);
        }
    }
}

/// How the closed contours of two neighboring keys were matched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendPairMatches {
    /// The two keys, in blend order. These IDs identify the pair when the blend has unique nonzero
    /// key IDs. Generated copies with ambiguous IDs can use a complete match list in pair order.
    pub keys: [NodeId; 2],
    /// The drawn anchor counts of every contour pair in traversal order, including unmatched
    /// pairs. A missing contour contributes zero anchors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout: Vec<[u32; 2]>,
    /// For group and compound path keys, the path member IDs of each contour pair, in layout
    /// order. A missing contour contributes no ID. Empty for keys that are plain paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<[Option<NodeId>; 2]>,
    /// One match per pair of closed contours whose start is matched, or that has a picked start
    /// and gains anchors.
    pub contours: Vec<BlendMatch>,
}

impl BlendPairMatches {
    /// Whether two matches of a pair of keys draw the same steps: they are equal, except that
    /// their splits may differ by a rounding error.
    pub fn same_steps(&self, other: &Self) -> bool {
        let whole = |pair: &Self| Self {
            contours: pair.contours.iter().map(|m| BlendMatch { splits: Default::default(), ..m.clone() }).collect(),
            ..pair.clone()
        };
        let same = |a: &[BlendSplit], b: &[BlendSplit]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.segment == y.segment && (x.at - y.at).abs() <= 1e-6)
        };
        whole(self) == whole(other) && self.contours.iter().zip(&other.contours).all(|(m, o)| m.splits.iter().zip(&o.splits).all(|(a, b)| same(a, b)))
    }
}

/// A place where a closed contour is split to gain an anchor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendSplit {
    /// The segment of the contour before it is split, counted from the anchor it starts from.
    pub segment: u32,
    /// The parameter on that segment, from 0 to 1.
    pub at: f64,
}

/// How one closed contour of a key was matched to the paired contour of the next key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendMatch {
    /// Which pair of contours of the two keys this is, counting every pair the keys' contours
    /// form, in the order they pair.
    pub contour: u32,
    /// The anchor of each contour picked as the blend's start ([`BlendSpec::starts`]), counted in
    /// that contour. A contour pair with a picked start keeps `start` 0, and `parts` and `splits`
    /// count its segments from the picked anchor on.
    #[serde(default, skip_serializing_if = "none_picked")]
    pub picked: [Option<u32>; 2],
    /// The anchor counts after any open contour was folded, before resampling.
    pub anchors: [u32; 2],
    /// The anchor of the second contour, counted after it gains anchors to match the first, that
    /// pairs with the first contour's start.
    pub start: u32,
    /// Whether the second contour was reversed to match the first contour's winding.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reversed: bool,
    /// The sign of each contour's drawn area before winding normalization, an open one's once a
    /// straight segment closes it. Zero is used for a folded contour or zero area. Older files omit this field and keep their stored start
    /// when the other match checks agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winding: Option<[i8; 2]>,
    /// Which open contour was folded, run along itself and back, and from which end. None when both
    /// are closed or a straight segment closed the open one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold: Option<BlendFold>,
    /// For the contour with fewer anchors, how many parts each of its segments was split into to
    /// gain them, in segment order. Empty when the counts are equal or the contours were matched
    /// by position ([`Self::splits`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<u32>,
    /// Where each of two closed contours with different anchor counts was split so that both have
    /// the same count, in order along the contour. Files written before contours were matched by
    /// position have none, and their contours are matched again. Empty when the counts are equal
    /// or a contour was folded.
    #[serde(default, skip_serializing_if = "no_splits")]
    pub splits: [Vec<BlendSplit>; 2],
}

/// Which open contour was folded to pair with a closed contour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendFold {
    /// The first contour. True if the fold starts at its last drawn anchor.
    First(bool),
    /// The second contour. True if the fold starts at its last drawn anchor.
    Second(bool),
}

impl BlendSpec {
    /// Whether the steps turn with the spine they sit on, which without a stored spine is the lines
    /// between the centers of the keys.
    pub(crate) fn turns_steps(&self) -> bool {
        self.orientation == BlendOrientation::AlignToPath
    }

    /// The keys of this blend as the document stores them, when `keys` are placed copies of them
    /// ([`Self::stored_keys`]).
    pub(crate) fn stored_keys_of(&self, keys: &[Arc<Node>]) -> Option<&[Arc<Node>]> {
        (!keys.is_empty() && self.stored_keys.len() == keys.len()).then_some(self.stored_keys.as_slice())
    }

    /// The start anchor of key `i` (see [`Self::starts`]).
    pub fn start(&self, i: usize) -> Option<usize> {
        self.starts.get(i).copied().flatten().map(|a| a as usize)
    }

    /// Whether [`Self::ease`] moves the steps: the blend has a spine ([`Self::no_spine`] is off)
    /// and a replaced spine or Align to Path, the cases where the steps are placed along it.
    pub fn eases_along_spine(&self) -> bool {
        !self.no_spine && (self.spine.is_some() || self.orientation == BlendOrientation::AlignToPath)
    }
}

/// The Blend panel's Create Spine setting: whether a new blend gets a spine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendSpineMode {
    /// The usual rule: every new blend gets a spine, the straight lines between its key centers.
    #[default]
    Auto,
    /// Every new blend gets a spine, whatever its key objects are.
    Always,
    /// New blends get no spine.
    Never,
}

impl BlendSpineMode {
    /// Every mode, in the order the Blend panel lists them.
    pub const ALL: [Self; 3] = [Self::Auto, Self::Always, Self::Never];

    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// Whether a new blend made with this mode gets a spine.
    pub fn creates_spine(self) -> bool {
        self != Self::Never
    }
}

/// Blend Options set with no blend selected: what new blends start with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlendDefaults {
    #[serde(default)]
    pub spacing: BlendSpacing,
    #[serde(default)]
    pub orientation: BlendOrientation,
    /// Create Spine (`object.blend.createSpine`).
    #[serde(default, rename = "createSpine", skip_serializing_if = "is_auto", deserialize_with = "spine_mode")]
    pub create_spine: BlendSpineMode,
    /// Fill to Stroke as Rings ([`BlendSpec::rings`]) for new blends.
    #[serde(default, rename = "rings", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub rings: bool,
    /// Blend Stroke Edges ([`BlendSpec::stroke_edges`]) for new blends.
    #[serde(default, rename = "strokeEdges", skip_serializing_if = "is_false", deserialize_with = "lenient_bool")]
    pub stroke_edges: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn none_picked(v: &[Option<u32>; 2]) -> bool {
    v.iter().all(Option::is_none)
}

fn no_splits(v: &[Vec<BlendSplit>; 2]) -> bool {
    v.iter().all(Vec::is_empty)
}

fn is_auto(v: &BlendSpineMode) -> bool {
    *v == BlendSpineMode::Auto
}

/// Reading a native file never fails over a switch that is not a boolean, such as `noSpine`: it
/// is read as off.
fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool().unwrap_or(false))
}

/// Reading a native file keeps each valid pair of matches. Invalid pairs are skipped, and a
/// value that is not a list gives no matches; [`crate::lost::counting`] counts a blend that loses
/// some. Missing matches are worked out when drawn.
fn lenient_matches<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<BlendPairMatches>, D::Error> {
    let (saved, kept): (usize, Vec<BlendPairMatches>) = match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => return Ok(vec![]),
        serde_json::Value::Array(pairs) => (pairs.len(), pairs.into_iter().filter_map(|pair| serde_json::from_value(pair).ok()).collect()),
        _ => (1, vec![]),
    };
    if kept.len() < saved {
        crate::lost::count(|lost| lost.blends += 1);
    }
    Ok(kept)
}

/// Reading the preferences never fails over an unknown Create Spine value: it becomes Auto.
fn spine_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BlendSpineMode, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().and_then(BlendSpineMode::from_id).unwrap_or_default())
}

/// Reading a native file never fails over one bad blend number: out-of-range values clamp,
/// and anything that is not a finite number (NaN, null, text) becomes the default. The
/// commands still refuse such input (`ease_param`).
fn blend_number<'de, D: serde::Deserializer<'de>>(d: D, min: f64, max: f64) -> Result<f64, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().filter(|n| n.is_finite()).map_or(0.0, |n| n.clamp(min, max)))
}

pub(super) fn blend_ramp<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    blend_number(d, 0.0, 1.0)
}

pub(super) fn blend_color_shift<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    blend_number(d, -100.0, 100.0)
}

/// Whether an optional stored color shift has its unchanged default.
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

impl BlendSpec {
    /// Shift the color transition independently of shape placement. The exponential curve is
    /// original; the documented behavior specifies the direction, not numeric sample values.
    pub fn color_position(&self, u: f64) -> f64 {
        let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
        let shift = if self.color_shift.is_finite() { self.color_shift.clamp(-100.0, 100.0) } else { 0.0 };
        if shift == 0.0 { u } else { u.powf(2.0f64.powf(shift / 50.0)) }
    }
}
