//! Blends from the editing data (`(Adobe Path Blends) 1 0 n XP`), read as live blends.
//!
//! What a blend is and does is Illustrator's public documentation: key objects, the spine the
//! steps follow, Blend Options' Spacing (Smooth Color, Specified Steps, Specified Distance) and
//! Orientation (Align to Page, Align to Path), Replace Spine and Reverse Spine
//! (<https://helpx.adobe.com/illustrator/desktop/manage-colors/apply-transparency-and-blending/blend-options-overview.html>,
//! <https://web.archive.org/web/20241217212108/https://helpx.adobe.com/illustrator/using/blending-objects.html>).
//!
//! How the editing data writes one isn't documented. As written in files users sent (used
//! locally, never committed): the blend's own art on `%_` lines, a group holding the key objects
//! and the spine, each object's `/ArtDictionary` naming its part (`ShapeBlendPathType`: `K` a key,
//! `S` the spine), a key's id (`ShapeBlendPathID`), and the spine's curve spacing preference
//! (`VectorCraftEvenAlongCurves`); then the steps drawn, a group on plain
//! lines; then `(Adobe Path Blends) 1 0 n XP` and `n` bytes as hex on `%` lines (`%_%` lines
//! for a blend in hidden art, as an opacity mask's is: all of it is on `%_` lines). Those bytes
//! start `DCBA`. A blend whose spine was never edited has no spine part: only its keys.
//!
//! The reader reads the words after `DCBA` (little endian) this way. Word 1 is the spacing: 0 is
//! Smooth Color, 1 is Specified Steps and 2 is Specified Distance. For Specified Distance, word 2
//! is the distance in points, as a 32-bit float. Word 5 is 0 for Align to Page and, for Align to
//! Path, a 32-bit float of 8 or more. Word 10 is the number of keys, and the words after it are a
//! record of six words per key that starts with the key's id. For Specified Steps, the steps
//! between two keys are counted from the steps drawn. Smooth Color's steps are counted from the
//! keys' colors, which a file saves rounded, so a blend of two keys can draw one or two steps more or
//! fewer than the count and still read live when their sizes and turns match. The orientation is
//! the record's when it matches the drawing, or the closest one that matches. Steps on a curved
//! spine follow even arc lengths or even curve parameters. The spine dictionary sets which layout
//! is tried first. A blend with no spine part whose record names its keys in their order has no spine of
//! its own: it runs straight between its keys' centers. So does one whose record names them in the
//! opposite order, when it is aligned to the page. A blend whose parts don't agree, whose
//! spacing isn't one of these, or that doesn't come out as drawn, keeps its drawn steps.
//!
//! A key object can hold a blend, or be one: that blend's own art, steps and record come before the
//! key object's dictionary, among the key objects on `%_` lines, so it is live before the blend
//! around it is read. The steps drawn hold the inner blend's steps as groups, and each is compared
//! with the steps that the inner blend lays out there ([`draw_blends`]).
//!
//! A large canvas file holds its art at a fraction of its size, and a record's distance with it. The
//! distance is read in the units the art is read in. Where the art is read at that fraction and drawn
//! larger once it is read, a blend that would then make another number of steps is its drawn steps
//! again ([`DrawnSteps`]): VectorCraft counts Smooth Color's steps from the keys' sizes in points
//! too, so a small blend can make more steps at its own size. A blend in a symbol is read live too: its
//! drawn steps are kept under the ids its art has in the document, and put back in the same way.
//!
//! Type is a text object that names a story of the text document, which is read after the layers. A
//! blend whose keys hold type waits for it ([`TypedBlend`]) and is then checked against its drawn
//! steps in the same way, with the characters, font, size and paint of its type ([`same_type`]) and
//! the place, outline, transparency, fills and strokes of each part of a step ([`same_parts`]) compared too. It
//! is only live where its steps also have the sizes and turns drawn, and keeps its steps where one has
//! paint the check can't compare (a gradient, a pattern) or holds an object it can't (an envelope, a
//! repeat).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, ParamCurve, PathData, Point, SubPath};
use vectorcraft_color::{BlendMode, Color, GradientPaint, GradientSpread, Paint};
use vectorcraft_doc::blend::{
    Lerp, appearance_weight, blend_expand, blend_expand_within, blend_key_transforms, blend_steps, blend_steps_made, counts_by_color,
    depends_on_start, lies_on_a_line, member_pairs_of, pairs_read_to_count,
};
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec, EnvelopeKind, GradientMesh, expanded_group_with_children};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Dash, Document, Knockout, LineCap, Node, NodeId, NodeKind, ParaStyle, PathEffect, StrokeLayer,
    SymbolOverride, TextKind, TextObject, WrapShape,
};
use vectorcraft_effects::has_geometry;

/// The plugin that writes blends.
pub const PLUGIN: &str = "Adobe Path Blends"; // brand-ok: the plugin name the files use
/// The spine dictionary key for even curve parameter spacing.
pub const EVEN_ALONG_CURVES_KEY: &str = "VectorCraftEvenAlongCurves";
/// The most bytes of a blend's record read.
pub(super) const MAX_RECORD: usize = 4096;
/// The most keys read from one blend.
pub const MAX_KEYS: usize = 64;
/// The most steps between two keys (Blend Options' limit).
const MAX_STEPS: usize = 1000;
/// The most objects (keys and steps) one blend may lay out to be read live; more keep their
/// drawn steps.
pub const MAX_BLEND_OBJECTS: usize = 5_000;

/// How many objects one pass over the symbols or layers of a document lays out for the steps blends
/// make themselves ([`keep_rescaled_steps`], [`DrawnSteps::put_back`]); a blend past it stays live.
pub(crate) const MAX_RESCALED_OBJECTS: usize = 500_000;
/// How far (pt) a step laid out here may be from where the file draws it.
const PLACE_TOLERANCE: f64 = 0.5;
/// How far a step's colour (each channel, 0 to 1) may be from the drawn one.
const COLOR_TOLERANCE: f32 = 0.02;
/// The note for a blend that keeps its drawn steps.
pub(crate) const DRAWN: &str = "a blend VectorCraft couldn't read as a live blend comes in as its drawn steps";

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The work blends took on this thread (tests): the objects laid out to be checked, and the laid
    /// objects the check measured against a drawn step.
    static BLEND_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
thread_local! {
    /// The text objects of blends measured on this thread.
    static TYPE_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The objects [`compared_gradient`] looked at on this thread.
    static GRADIENTS_PLACED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The points of subpaths [`run_line`] made on this thread.
    static RUN_POINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The key pairs prepared to measure step work on this thread.
    static STEP_PAIRS_PREPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The entries of text threads and variable bindings [`forget`] looked at on this thread.
    static FORGET_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The objects blends laid out to be checked and made live on this thread, and the laid objects
/// the check measured against a drawn step (tests).
#[cfg(any(test, feature = "work-count"))]
pub fn blend_work() -> (usize, usize) {
    BLEND_WORK.get()
}

/// A blend part's type and its key ID (`K`) or curve spacing key (`S`).
pub(super) type Roles = HashMap<NodeId, (String, Option<String>)>;

/// The bytes of hex digits `hex`, or `None` when they aren't pairs of hex digits.
pub(super) fn hex_bytes(hex: &[u8]) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    hex.as_chunks::<2>().0.iter().map(|&[a, b]| Some(digit(a)? << 4 | digit(b)?)).collect()
}

/// What a blend's record says: its keys' ids, in its order, and its spacing.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Record {
    pub(super) ids: Vec<String>,
    /// `None`: Specified Steps, whose steps the reader counts from the drawn ones.
    pub(super) spacing: Option<BlendSpacing>,
    /// The orientation word 5 names, when it names one.
    pub(super) orientation: Option<BlendOrientation>,
}

/// A blend's record, or `None` for a record that isn't one or whose spacing isn't read: an
/// unknown spacing, or a distance that isn't a positive number.
pub(super) fn record(bytes: &[u8]) -> Option<Record> {
    if bytes.get(..4)? != b"DCBA" || bytes.len() > MAX_RECORD {
        return None;
    }
    let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
    let spacing = match *words.get(1)? {
        0 => Some(BlendSpacing::SmoothColor),
        1 => None,
        2 => Some(BlendSpacing::Distance(distance(*words.get(2)?)?)),
        _ => return None,
    };
    let ids = record_ids(&words)?;
    let orientation = words.get(5).and_then(|w| orientation(*w));
    Some(Record { ids, spacing, orientation })
}

/// The orientation in a record's word 5: 0 is Align to Page, a 32-bit float of 8 or more Align to
/// Path; anything else names none.
fn orientation(bits: u32) -> Option<BlendOrientation> {
    if bits == 0 {
        return Some(BlendOrientation::AlignToPage);
    }
    let a = f32::from_bits(bits);
    (a.is_finite() && a >= 8.0).then_some(BlendOrientation::AlignToPath)
}

/// The distance in a record's word `bits` (a 32-bit float), as the shortest decimal that reads
/// back as that float (2.3 for the float nearest 2.3), or `None` when it isn't a positive number.
fn distance(bits: u32) -> Option<f64> {
    let d: f64 = f32::from_bits(bits).to_string().parse().ok()?;
    (d.is_finite() && d > 0.0).then_some(d)
}

/// A Specified Distance of `d` points in units `k` times as small, as a record would hold it
/// ([`distance`]): 0.3 is 3 in units ten times as small and 3 is 0.3 in units ten times as large.
/// One that a 32-bit float can't hold is the plain product.
pub(crate) fn scaled_distance(d: f64, k: f64) -> f64 {
    distance(((d * k) as f32).to_bits()).unwrap_or(d * k)
}

/// Does `blend` make as many steps between each pair of its keys when it is drawn `k` times as large,
/// its keys, their strokes and its Specified Distance with it ([`crate::import::scale_art`])? Smooth
/// Color counts from the keys' sizes in points as well as from their colors, and Specified Distance
/// has a least distance in points, so either count can change. The steps are counted, not laid out.
pub fn same_steps_scaled(blend: &NodeKind, k: f64) -> bool {
    let NodeKind::Blend { children: keys, spec } = blend else { return true };
    if k == 1.0 || matches!(spec.spacing, BlendSpacing::Steps(_)) {
        return true;
    }
    steps_scaled(blend, k) == blend_steps(keys, spec)
}

/// The steps `blend` makes between each pair of its keys when it is drawn `k` times as large; none
/// for another kind of object.
fn steps_scaled(blend: &NodeKind, k: f64) -> Vec<usize> {
    let mut scaled = Node::new(NodeId(0), blend.clone());
    crate::import::scale_art(&mut scaled, k, false);
    if let NodeKind::Blend { children, spec } = &scaled.kind { blend_steps(children, spec) } else { vec![] }
}

/// Does `blend` make as many steps between each pair of its keys as `before` makes at its size, both at
/// its own size and drawn `k` times as large?
fn makes_steps_of(blend: &NodeKind, before: &NodeKind, k: f64) -> bool {
    let counts = steps_scaled(before, 1.0);
    steps_scaled(blend, 1.0) == counts && steps_scaled(blend, k) == counts
}

/// How many more objects a pass over a document's art may lay out for the steps blends make themselves,
/// and the copies made of objects of their keys for those steps.
#[derive(Debug)]
pub(crate) struct StepRoom {
    left: usize,
    /// How many more objects may be laid out in all, those of blends that stay live after all too.
    work: usize,
    copies: Vec<(NodeId, NodeId)>,
}

/// Where a [`StepRoom`] was before the blends in a blend's keys were laid out.
struct StepMark {
    left: usize,
    copies: usize,
}

impl Default for StepRoom {
    fn default() -> Self {
        Self::new(MAX_RESCALED_OBJECTS)
    }
}

impl StepRoom {
    /// Room for the steps of `left` objects, keys included. Blends that stay live after all can lay out as
    /// many objects again.
    pub(crate) fn new(left: usize) -> Self {
        Self { left, work: left.saturating_mul(2), copies: vec![] }
    }

    /// The objects of the steps, each as the id of the key's object it is made from and its own, a copy
    /// of a copy after it.
    pub(crate) fn copies(&self) -> &[(NodeId, NodeId)] {
        &self.copies
    }

    /// [`Self::copies`], taken.
    pub(crate) fn into_copies(self) -> Vec<(NodeId, NodeId)> {
        self.copies
    }

    /// Room for another pass; the copies made so far are kept.
    pub(crate) fn refill(&mut self) {
        let copies = std::mem::take(&mut self.copies);
        *self = Self { copies, ..Self::default() };
    }

    /// How many objects are left.
    #[cfg(test)]
    pub(crate) fn left(&self) -> usize {
        self.left
    }

    /// The keys and steps of a blend of `keys`, with the steps between each pair of keys, where there is
    /// room for the objects they hold ([`blend_expand_within`]). The steps' objects have the ids of the
    /// keys' objects they are made from.
    fn lay_out(&mut self, keys: &[Arc<Node>], spec: &BlendSpec) -> Option<(Vec<Node>, Vec<usize>)> {
        let most = self.left.min(self.work);
        let mut rest = most;
        let laid = blend_expand_within(keys, spec, &mut rest, true)?;
        let cost = most - rest;
        (self.left, self.work) = (self.left - cost, self.work - cost);
        Some(laid)
    }

    fn mark(&self) -> StepMark {
        StepMark { left: self.left, copies: self.copies.len() }
    }

    /// What was laid out since `mark` isn't in the art: its room is free again, though not its work.
    fn undo(&mut self, mark: &StepMark) {
        self.left = mark.left;
        self.copies.truncate(mark.copies);
    }

    /// `step`, whose objects have the ids of the keys' objects they are made from, copied by `reid`. The
    /// copy has no link to a graphic style: the caller links it, where it has that style's look
    /// ([`super::link_copies`]).
    fn copy(&mut self, step: &Node, reid: &mut dyn FnMut(&Node) -> Node) -> Node {
        let mut copy = reid(step);
        self.pair(step, &mut copy);
        copy
    }

    fn pair(&mut self, from: &Node, copy: &mut Node) {
        if from.id != NodeId(0) && from.id != copy.id {
            self.copies.push((from.id, copy.id));
        }
        if let Some(extras) = copy.extras_if_any() {
            extras.graphic_style = None;
            if let (Some(from), Some(mask)) = (from.extras().mask.as_ref(), extras.mask.as_mut()) {
                self.pair(&from.art, Arc::make_mut(&mut mask.art));
            }
        }
        if let (Some(from), Some(children)) = (from.children(), copy.children_mut()) {
            for (from, c) in from.iter().zip(children) {
                self.pair(from, Arc::make_mut(c));
            }
        }
    }
}

/// What `known` says of the objects that `copies` ([`StepRoom::copies`]) are made from, for each copy of
/// one, in the order of `copies`.
pub(crate) fn for_copies<T: Clone>(copies: &[(NodeId, NodeId)], known: &HashMap<NodeId, T>) -> Vec<(NodeId, T)> {
    // The object of the file that a copy of a copy is made from.
    let mut first: HashMap<NodeId, NodeId> = HashMap::new();
    copies
        .iter()
        .filter_map(|(from, copy)| {
            let from = first.get(from).copied().unwrap_or(*from);
            let of = known.get(&from)?.clone();
            first.insert(*copy, from);
            Some((*copy, of))
        })
        .collect()
}

/// The objects a blend of `keys` lays out, each with whether it is a key; the steps are copied by
/// `reid`. `ends`: what the keys have become, placed as the keys are. `None` when it would lay out more
/// objects than there is `room` for.
fn laid_out(
    keys: &[Arc<Node>],
    ends: Option<&[Arc<Node>]>,
    spec: &BlendSpec,
    room: &mut StepRoom,
    reid: &mut dyn FnMut(&Node) -> Node,
) -> Option<Vec<(bool, Arc<Node>)>> {
    let (laid, counts) = room.lay_out(keys, spec)?;
    let places = if ends.is_some() { blend_key_transforms(keys, spec) } else { vec![] };
    let mut laid = laid.into_iter();
    let mut children = Vec::with_capacity(laid.len());
    for i in 0..keys.len() {
        let Some(key) = laid.next() else { break };
        let end = ends.and_then(|ends| ends.get(i)).map(|end| {
            let mut end = Node::clone(end);
            if let Some(place) = places.get(i).filter(|place| **place != kurbo::Affine::IDENTITY) {
                end.transform(*place, false);
            }
            end
        });
        children.push((true, Arc::new(end.unwrap_or(key))));
        let steps = laid.by_ref().take(counts.get(i).copied().unwrap_or(0));
        children.extend(steps.map(|step| (false, Arc::new(room.copy(&step, reid)))));
    }
    Some(children)
}

/// Make each live blend in `n` (opacity masks included) that would make another number of steps when
/// it is drawn `k` times as large ([`same_steps_scaled`]) a group of the steps it makes now, each
/// copied by `reid`; its keys keep their ids. So is a blend that would make another number of them once
/// blends in its keys are their steps. Whether there is one. A blend that would lay out more
/// objects than there is `room` for stays live, with all it holds: the steps of blends in keys are blends
/// again, and their room is free again. Only the objects on the way to a blend are copied.
pub(crate) fn keep_rescaled_steps(n: &mut Arc<Node>, k: f64, room: &mut StepRoom, reid: &mut dyn FnMut(&Node) -> Node) -> bool {
    fn keep_children(n: &mut Node, k: f64, room: &mut StepRoom, reid: &mut dyn FnMut(&Node) -> Node) -> bool {
        let mut kept = false;
        for c in n.children_mut().into_iter().flatten() {
            kept |= keep_rescaled_steps(c, k, room, reid);
        }
        kept
    }
    let mut blends = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| blends |= matches!(c.kind, NodeKind::Blend { .. }));
    if !blends || !(k.is_finite() && k > 0.0) {
        return false;
    }
    let n = Arc::make_mut(n);
    let mut kept = false;
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        kept |= keep_rescaled_steps(&mut mask.art, k, room, reid);
    }
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        return keep_children(n, k, room, reid) || kept;
    }
    let live = n.kind.clone();
    let NodeKind::Blend { children: keys, spec } = &live else { return kept };
    let same = same_steps_scaled(&live, k);
    let mark = room.mark();
    if same {
        if !keep_children(n, k, room, reid) {
            return kept;
        }
        if makes_steps_of(&n.kind, &live, k) {
            return true;
        }
    }
    let ends = n.children().filter(|_| same).map(|keys| keys.as_slice());
    let Some(laid) = laid_out(keys, ends, spec, room, reid) else {
        n.kind = live;
        room.undo(&mark);
        return kept;
    };
    let mut children = Vec::with_capacity(laid.len());
    for (key, mut c) in laid {
        if !(key && same) {
            keep_rescaled_steps(&mut c, k, room, reid);
        }
        children.push(c);
    }
    n.kind = NodeKind::Group { children, clip: false };
    true
}

/// The keys' ids in a blend's record `words`, in its order; `None` when they aren't there.
fn record_ids(words: &[u32]) -> Option<Vec<String>> {
    let count = usize::try_from(*words.get(10)?).ok().filter(|c| (2..=MAX_KEYS).contains(c))?;
    let rest = words.len().checked_sub(11)?;
    if rest == 0 || !rest.is_multiple_of(count) {
        return None;
    }
    let size = rest / count;
    (0..count)
        .map(|i| {
            let w = *words.get(11 + i * size)?;
            let c = char::from_u32(w).filter(char::is_ascii_alphanumeric)?;
            Some(c.to_string())
        })
        .collect()
}

/// The blend `edit` (its key objects and spine, as their dictionaries name them in `roles`) and
/// `drawn` (its steps as the file draws them) make, with the keys and spacing of `record`: one
/// live blend, or `None` when they don't agree or it doesn't come out as drawn.
///
/// `budget`: how many more objects blends may lay out in this import; a blend that would lay out
/// more isn't made live (each blend is laid out twice, once per orientation, and checked against
/// its drawn steps, so a file of huge blends mustn't stall the import). In a blend of type, or one
/// whose key objects hold blends, an object counts as more than one by the type, members and anchors
/// in it ([`blend_cost`]), and the steps of the blends in each of its steps count the same way
/// ([`nested_cost`]) before any of them is laid out. In other blends it counts as more than one
/// by the members and anchors past those drawn ([`paths_cost`]). Once a blend without type matches
/// the drawn step count, it spends at least two units per drawn object, capped by the remaining
/// budget. This pays for counting the steps even if the drawn steps cannot be compared. Counting the
/// steps of keys with dense width profiles is paid for before that ([`counted_steps`]). A budget
/// refusal charges the keys and any prepared samples once, with the same drawn-work credit as an
/// accepted layout.
///
/// The text objects hold their type: a blend read before its type is waits for it ([`TypedBlend`]).
pub(super) fn live_blend(edit: &Node, drawn: &Node, record: &Record, roles: &Roles, budget: &mut usize) -> Option<NodeKind> {
    let ids = &record.ids;
    let parts = edit.children()?;
    let role = |n: &Arc<Node>| roles.get(&n.id);
    let keys: Vec<Arc<Node>> = parts.iter().filter(|n| role(n).is_some_and(|(t, _)| t == "K")).cloned().collect();
    let spine = parts.iter().find_map(|n| match (role(n), &n.kind) {
        (Some((t, option)), NodeKind::Path { path, .. }) if t == "S" => Some((path.clone(), option.as_deref() == Some(EVEN_ALONG_CURVES_KEY))),
        _ => None,
    });
    // Each key named once, and the record's keys the same.
    let mut named: Vec<&str> = keys.iter().filter_map(|k| role(k).and_then(|(_, id)| id.as_deref())).collect();
    if keys.len() < 2 || named.len() != keys.len() || ids.len() != keys.len() {
        return None;
    }
    let in_order = named.iter().zip(ids).all(|(n, id)| *n == id.as_str());
    let backwards = named.iter().zip(ids.iter().rev()).all(|(n, id)| *n == id.as_str());
    named.sort_unstable();
    let mut listed: Vec<&str> = ids.iter().map(String::as_str).collect();
    listed.sort_unstable();
    if named != listed || named.windows(2).any(|w| w.first() == w.get(1)) {
        return None;
    }
    let mut drawn: Vec<Arc<Node>> = drawn.children()?.clone();
    if drawn.len() < keys.len() || drawn.len() > MAX_BLEND_OBJECTS {
        return None;
    }
    // Such a blend never comes out as drawn: it takes nothing from the budget.
    if keys.iter().any(|k| holds_type(k)) && keys.iter().any(|k| holds_uncompared(k)) {
        return None;
    }
    let cost = blend_cost(&keys, &drawn, *budget)?;
    let mut keys: Vec<Arc<Node>> = keys
        .into_iter()
        .map(|k| {
            let mut k = (*k).clone();
            k.visible = true;
            Arc::new(k)
        })
        .collect();
    // Type is measured before the keys' centers are taken, and the steps' type with it.
    keys.iter_mut().chain(&mut drawn).for_each(measure_type);
    share_type_paths(&mut keys);
    // Two keys need no spine to match either orientation. More keys can turn on a reversed spine.
    let two_keys = keys.len() == 2;
    let own_line = in_order || (backwards && (two_keys || record.orientation == Some(BlendOrientation::AlignToPage)));
    // The reversed line can affect spacing even between two keys.
    let mut backwards_line = if spine.is_none() && own_line && !in_order {
        straight_spine(&keys, ids, roles).and_then(|line| on_spine(&keys, &line).map(|anchors| (line, anchors)))
    } else {
        None
    };
    let (spine, key_anchors, even_along_curves) = match spine {
        Some((spine, even_along_curves)) => {
            let anchors = on_spine(&keys, &spine)?;
            (Some(spine), anchors, even_along_curves)
        }
        None if own_line => (None, vec![], false),
        None => {
            let spine = straight_spine(&keys, ids, roles)?;
            let anchors = on_spine(&keys, &spine)?;
            (Some(spine), anchors, false)
        }
    };
    let spacing = match record.spacing {
        // Specified Steps: the steps between two keys are the drawn objects that aren't keys,
        // shared out.
        None => {
            let between = (drawn.len() - keys.len()).checked_div(keys.len() - 1)?;
            BlendSpacing::Steps(u32::try_from(between).ok().filter(|n| (1..=MAX_STEPS as u32).contains(n))?)
        }
        Some(spacing) => spacing,
    };
    let mut spec = BlendSpec { spacing, spine, key_anchors, even_along_curves, ..BlendSpec::default() };
    let (steps, rounded) = counted_steps(&keys, &mut spec, &mut backwards_line, &drawn, cost, budget)?;
    // Prepare the drawn steps for comparison before sampling the key pairs.
    let Some(compared) = drawn.iter().map(|d| drawn_as(d)).collect::<Option<Vec<_>>>() else {
        *budget -= cost;
        return None;
    };
    let nested = keys.iter().any(|k| holds_blend(k));
    let before = *budget;
    if nested || keys.iter().chain(&drawn).any(|n| holds_type(n)) {
        *budget -= cost;
    } else {
        paths_cost(&keys, &steps, &drawn, budget)?;
    }
    let taken = before - *budget;
    let turned_along = backwards_line.filter(|_| !two_keys);
    let mut found = laid_as_drawn(&keys, &spec, turned_along, &compared, record.orientation, budget);
    // The second spacing layout costs as much as the first.
    let curved = spec.spine.as_ref().and_then(|s| s.subpaths.first()).is_some_and(|s| (0..s.segment_count()).any(|i| !s.segment_is_line(i)));
    let matches_whole = |found: &Option<(BlendSpec, bool)>| found.as_ref().is_some_and(|(_, whole)| *whole);
    if !matches_whole(&found) && (curved || even_along_curves) && !spec.key_anchors.is_empty() && *budget >= taken {
        *budget -= taken;
        spec.even_along_curves = !even_along_curves;
        let other = laid_as_drawn(&keys, &spec, None, &compared, record.orientation, budget);
        if found.is_none() || matches_whole(&other) {
            found = other;
        }
    }
    let (spec, sizes_and_turns_match) = found?;
    if rounded && !sizes_and_turns_match {
        return None;
    }
    let spec = BlendSpec { spacing, ..spec };
    Some(NodeKind::Blend { children: keys, spec: Box::new(spec) })
}

/// The steps that `spec` lays out between each two of `keys`, and whether its spacing was changed to
/// Specified Steps for them ([`rounded_steps`]). `None` when they and the keys aren't as many as are
/// `drawn`. The orientation doesn't change how many they are. When they differ, the reversed line, if
/// there is one, becomes the blend's own spine first and they are counted again.
///
/// Each count takes the pairs it prepares ([`counting_work`]) from `budget` first, whether or not the
/// steps are as many as drawn. A count that would leave less than `cost` takes nothing and gives
/// `None`. What an earlier count took stays taken when there is no room for the next.
fn counted_steps(
    keys: &[Arc<Node>],
    spec: &mut BlendSpec,
    backwards_line: &mut Option<(PathData, Vec<u32>)>,
    drawn: &[Arc<Node>],
    cost: usize,
    budget: &mut usize,
) -> Option<(Vec<usize>, bool)> {
    let mut count = |spec: &BlendSpec| {
        let counting = counting_work(keys, spec).div_ceil(OBJECT_WORK);
        *budget = budget.checked_sub(counting).filter(|left| *left >= cost)?;
        let steps = blend_steps(keys, spec);
        let objects = steps.iter().copied().fold(keys.len(), usize::saturating_add);
        Some((steps, objects))
    };
    let (mut steps, mut objects) = count(spec)?;
    if objects != drawn.len()
        && let Some((spine, key_anchors)) = backwards_line.take()
    {
        (spec.spine, spec.key_anchors) = (Some(spine), key_anchors);
        (steps, objects) = count(spec)?;
    }
    if objects == drawn.len() {
        return Some((steps, false));
    }
    // The steps drawn are compared as drawn, one or two more or fewer than its own.
    spec.spacing = rounded_steps(spec.spacing, keys, objects, drawn)?;
    let (steps, objects) = count(spec)?;
    (objects == drawn.len()).then_some((steps, true))
}

/// The fewest steps in a pair of keys whose Smooth Color count [`rounded_steps`] lets differ.
const ROUNDED_STEPS: usize = 64;

/// The drawn step count as Specified Steps when a two-key Smooth Color blend counts by color
/// ([`counts_by_color`]) and differs from that count by at most two. The drawing must have at least
/// [`ROUNDED_STEPS`] steps, and neighboring centers must be within a tenth of the smallest key
/// dimension and within 1 point.
fn rounded_steps(spacing: BlendSpacing, keys: &[Arc<Node>], counted: usize, drawn: &[Arc<Node>]) -> Option<BlendSpacing> {
    let [a, b] = keys else { return None };
    let between = drawn.len().checked_sub(2)?;
    let close = counted.abs_diff(drawn.len()) <= 2 && (ROUNDED_STEPS..=MAX_STEPS).contains(&between);
    if spacing != BlendSpacing::SmoothColor || !close || !counts_by_color(a, b) {
        return None;
    }
    let boxes = drawn.iter().map(|n| n.visual_bounds()).collect::<Option<Vec<_>>>()?;
    let size = [a, b].into_iter().filter_map(|k| k.visual_bounds()).map(|b| b.width().min(b.height())).fold(f64::INFINITY, f64::min);
    let limit = (size / 10.0).min(1.0);
    if boxes.windows(2).all(|w| matches!(w, [p, q] if p.center().distance(q.center()) <= limit)) {
        Some(BlendSpacing::Steps(u32::try_from(between).ok()?))
    } else {
        None
    }
}

/// `spec`, the settings of a blend of `keys`, in the orientation (`recorded`: the record's) that lays
/// it out as the steps `drawn`, and whether their sizes and turns are the drawn ones too, not just
/// their centers; `None` when neither does. The steps of blends in the keys are taken from `budget`;
/// the layouts themselves are charged before. `turned_along`: the spine, and the keys' anchors on
/// it, that steps turned along the path follow in place of `spec`'s own.
fn laid_as_drawn(
    keys: &[Arc<Node>],
    spec: &BlendSpec,
    mut turned_along: Option<(PathData, Vec<u32>)>,
    drawn: &[Drawn],
    recorded: Option<BlendOrientation>,
    budget: &mut usize,
) -> Option<(BlendSpec, bool)> {
    let nested = keys.iter().any(|k| holds_blend(k));
    // The orientations that lay the steps out as drawn (the check compares the steps' centers, which
    // turning the steps along the spine leaves in place). Of those that also lay them out at their
    // drawn sizes and turned as drawn, the record's, else the closest; when none does, the closest
    // of them all, but for a blend of type, whose steps stay as drawn: it takes their place after
    // the layers are compared with the page.
    let typed = drawn.iter().any(|d| !d.texts.is_empty());
    let mut layouts: Vec<(BlendSpec, Vec<Node>)> = Vec::with_capacity(2);
    // Every step holds the blends of the key it copies: their steps are counted, by what is in them,
    // for both layouts before any of them is laid out, as a turned step can hold another number of
    // them. A blend without room for those of both takes nothing for them but the pairs prepared to
    // count them.
    let mut inner = 0;
    for orientation in [BlendOrientation::AlignToPage, BlendOrientation::AlignToPath] {
        let mut spec = BlendSpec { orientation, ..spec.clone() };
        if orientation == BlendOrientation::AlignToPath
            && let Some((spine, key_anchors)) = turned_along.take()
        {
            (spec.spine, spec.key_anchors) = (Some(spine), key_anchors);
        }
        let mut laid = blend_expand(keys, &spec);
        laid.iter_mut().for_each(measure_type_in);
        count_laid(laid.len());
        if nested {
            pay_for_inner_pairs(&laid, inner, budget)?;
            inner += nested_cost(&laid, budget.saturating_sub(inner))?;
        }
        layouts.push((spec, laid));
    }
    *budget -= inner;
    let mut fits: Vec<(f64, BlendSpec, Vec<Node>)> = Vec::with_capacity(2);
    for (spec, mut laid) in layouts {
        // The inner steps are compared with the drawn ones.
        if nested {
            laid.iter_mut().for_each(draw_blends);
        }
        if let Some(off) = how_far(&laid, drawn, false) {
            fits.push((off, spec, laid));
        }
    }
    let as_drawn: Vec<&(f64, BlendSpec, Vec<Node>)> = fits.iter().filter(|(_, _, laid)| how_far(laid, drawn, true).is_some()).collect();
    as_drawn
        .iter()
        .copied()
        .find(|(_, s, _)| Some(s.orientation) == recorded)
        .or_else(|| as_drawn.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)))
        .or_else(|| fits.iter().filter(|_| !typed).min_by(|a, b| a.0.total_cmp(&b.0)))
        .map(|(_, spec, _)| (spec.clone(), !as_drawn.is_empty()))
}

/// The most blends of an import that wait for their type.
pub const MAX_TYPED_BLENDS: usize = 256;
/// The most text objects in the keys of all the blends that wait for their type.
pub const MAX_KEY_SLOTS: usize = 1_000;

/// A blend whose key objects hold type, or whose drawn steps have text wrap options with type below
/// them. The text document's type goes into the text slots after the layers are read, so the blend waits
/// for that ([`TypedBlends::settle`]): its own art stays in the document, hidden, before its drawn steps.
#[derive(Debug)]
pub(crate) struct TypedBlend {
    /// The group of its key objects and spine.
    pub(super) edit: NodeId,
    /// The group of its drawn steps.
    pub(super) drawn: NodeId,
    pub(super) record: Record,
    /// The parts of `edit`, by the ids they were read with.
    pub(super) roles: Roles,
    /// The text slots in `edit`: none in a blend that waits for the type below it only.
    pub(super) slots: Vec<NodeId>,
    /// Did the drawn steps have text wrap options when the blend's record was read? Options read after
    /// it are those of the blend.
    pub(super) wrapped_steps: bool,
}

/// The objects of a document that hold a blend to its drawn steps when they are in them.
struct Held {
    /// The frames of threaded type, in the key objects too.
    threaded: HashSet<NodeId>,
    /// The objects of the Asset Export assets.
    exported: HashSet<NodeId>,
    /// The objects with variable bindings, including those that wait to bind.
    bound: HashSet<NodeId>,
}

impl Held {
    fn of(doc: &Document) -> Self {
        Self {
            threaded: doc.text_threads.iter().flatten().copied().collect(),
            exported: doc.assets.iter().flat_map(|a| &a.nodes).copied().collect(),
            bound: doc.variables.bindings.keys().copied().collect(),
        }
    }
}

/// What a blend that waited becomes: the live blend, and the text wrap options that its steps share.
type LiveKind = (NodeKind, Option<vectorcraft_doc::TextWrap>);

impl TypedBlend {
    /// The live blend that its own art and its drawn steps in `doc` make, drawn `scale` times as large, or
    /// `None` when it keeps its steps, but for area type around them ([`TypedBlends::settle`]).
    fn live(
        &self,
        (own, steps): (&Node, &Node),
        held: &Held,
        part_of: &impl Fn(NodeId) -> Option<NodeId>,
        scale: f64,
        budget: &mut usize,
    ) -> Option<LiveKind> {
        let any_in = |n: &Node, found: &dyn Fn(NodeId) -> bool| n.children().into_iter().flatten().any(|c| any_node(c, &|n| found(n.id)));
        if any_in(own, &|id| held.threaded.contains(&id))
            || any_in(steps, &|id| held.threaded.contains(&id) || held.exported.contains(&id) || held.bound.contains(&id))
        {
            return None;
        }
        let wrap = if has_wrap_options(steps) { Some(steps.found_text_wrap()?) } else { None };
        let roles = self.roles.iter().filter_map(|(id, role)| Some((part_of(*id)?, role.clone()))).collect();
        let kind = live_blend(own, steps, &self.record, &roles, budget)?;
        same_steps_scaled(&kind, scale).then_some((kind, wrap))
    }
}

/// The blends of the layers that wait for their type, and how many more objects blends may lay out
/// in this import.
#[derive(Debug, Default)]
pub struct TypedBlends {
    pub(super) blends: Vec<TypedBlend>,
    pub(super) budget: usize,
    /// How many times as large the layers are drawn once they are read ([`Self::drawn_at`]);
    /// `None`: they are read at their size.
    pub(super) grown: Option<f64>,
}

/// The live blends whose step count can change with their size (every spacing but Specified Steps),
/// by id, each with its steps as the file draws them, in the units they were read in.
#[derive(Debug, Default)]
pub struct DrawnSteps(HashMap<NodeId, DrawnGroup>);

#[derive(Debug)]
pub(super) struct DrawnGroup {
    pub(super) children: Vec<Arc<Node>>,
    /// The live blend carries wrap options shared by the steps, and the group has none of its own.
    pub(super) promoted_wrap: bool,
}

impl DrawnSteps {
    /// Remember the group `steps`, the drawn steps that live blend `blend` takes the place of.
    pub(super) fn remember(&mut self, blend: &Node, steps: NodeKind, promoted_wrap: bool) {
        if let (NodeKind::Blend { spec, .. }, NodeKind::Group { children, .. }) = (&blend.kind, steps)
            && !matches!(spec.spacing, BlendSpacing::Steps(_))
        {
            self.insert(blend.id, children, promoted_wrap);
        }
    }

    /// Are there none?
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Remember `steps` for the live blend `blend`.
    pub(super) fn insert(&mut self, blend: NodeId, children: Vec<Arc<Node>>, promoted_wrap: bool) {
        self.0.insert(blend, DrawnGroup { children, promoted_wrap });
    }

    /// The live blend `blend` has text wrap options of its own: its steps leave them on their group.
    pub(super) fn keep_wrap(&mut self, blend: NodeId) {
        if let Some(steps) = self.0.get_mut(&blend) {
            steps.promoted_wrap = false;
        }
    }

    /// The blends with their steps, the last one read first: a blend that is in the steps of another
    /// was read before it, so it comes after it.
    pub(super) fn into_last_read_first(self) -> Vec<(NodeId, DrawnGroup)> {
        let mut all: Vec<_> = self.0.into_iter().collect();
        all.sort_unstable_by_key(|(blend, _)| std::cmp::Reverse(*blend));
        all
    }

    /// Forget the steps of the blends that `keep` turns down.
    pub(super) fn retain(&mut self, keep: impl Fn(&[Arc<Node>]) -> bool) {
        self.0.retain(|_, steps| keep(&steps.children));
    }

    /// The remembered steps: what is done to the document's objects once they are all read is done to
    /// these too.
    pub(crate) fn objects(&self) -> impl Iterator<Item = &Arc<Node>> {
        self.0.values().flat_map(|steps| &steps.children)
    }

    /// [`Self::objects`], to change.
    pub(super) fn objects_mut(&mut self) -> impl Iterator<Item = &mut Arc<Node>> {
        self.0.values_mut().flat_map(|steps| &mut steps.children)
    }

    /// `n`, art of a symbol, with the drawn steps its blends become when it is drawn `k` times as large
    /// ([`Self::put_back`], with no steps laid out); `None` when none does.
    pub(super) fn at_scale(&self, n: &Node, k: f64) -> Option<Arc<Node>> {
        if self.0.is_empty() || k == 1.0 {
            return None;
        }
        let mut art = Arc::new(n.clone());
        self.put_back([&mut art], k, false, &mut StepRoom::new(0), &mut Node::clone).then_some(art)
    }

    /// The blends of `art` that would make another number of steps when it is drawn `k` times as
    /// large ([`same_steps_scaled`]) are their drawn steps again, under their ids; to be called
    /// before it is drawn so. So is a blend whose count changes with its keys, when a blend among them
    /// is its steps again. One of those without remembered steps is the steps it makes itself, copied by
    /// `reid`, with its keys as they are then; where it would lay out more objects than there is `room`
    /// for, it stays live, with all it holds. With `own_size` (the layers of data VectorCraft wrote), the art of
    /// a mask that doesn't move with its object is at its size already, unless it is marked as compact.
    /// Is there one? The steps are as the file nests them: the caller holds the document to its caps
    /// after.
    pub(crate) fn put_back<'a>(
        &self,
        art: impl IntoIterator<Item = &'a mut Arc<Node>>,
        k: f64,
        own_size: bool,
        room: &mut StepRoom,
        reid: &mut dyn FnMut(&Node) -> Node,
    ) -> bool {
        if self.0.is_empty() || k == 1.0 || !(k.is_finite() && k > 0.0) {
            return false;
        }
        let mut put = PutBack { steps: &self.0, k, own_size, room, reid };
        let mut back = false;
        for n in art {
            back |= put.walk(n, k);
        }
        back
    }
}

/// What [`DrawnSteps::put_back`] puts back, and into what.
struct PutBack<'a> {
    steps: &'a HashMap<NodeId, DrawnGroup>,
    /// How many times as large the art, and the masks that scale, are drawn.
    k: f64,
    own_size: bool,
    room: &'a mut StepRoom,
    reid: &'a mut dyn FnMut(&Node) -> Node,
}

impl PutBack<'_> {
    fn walk_children(&mut self, n: &mut Node, at: f64) -> bool {
        let mut back = false;
        for c in n.children_mut().into_iter().flatten() {
            back |= self.walk(c, at);
        }
        back
    }

    /// `at`: how many times as large `n` is drawn.
    fn walk(&mut self, n: &mut Arc<Node>, at: f64) -> bool {
        let n = Arc::make_mut(n);
        let mut back = false;
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            let at = match mask.linked {
                true => at,
                false if self.own_size && !mask.art.extras().compact_unlinked_mask => 1.0,
                false => self.k,
            };
            back |= self.walk(&mut mask.art, at);
        }
        if !matches!(n.kind, NodeKind::Blend { .. }) {
            return self.walk_children(n, at) || back;
        }
        let live = n.kind.clone();
        let drawn = self.steps.get(&n.id);
        let mark = self.room.mark();
        if drawn.is_none() || same_steps_scaled(&live, at) {
            if !self.walk_children(n, at) {
                return back;
            }
            // With its new keys it still makes the steps drawn, between each pair and at both sizes.
            if makes_steps_of(&n.kind, &live, at) {
                return true;
            }
        }
        if let Some(drawn) = drawn {
            // The keys leave with the steps laid out in them.
            n.kind = NodeKind::Group { children: drawn.children.clone(), clip: false };
            if drawn.promoted_wrap {
                n.extras_mut().wrap = None;
            }
            self.room.undo(&mark);
            self.walk_children(n, at);
            return true;
        }
        let laid = match &live {
            NodeKind::Blend { children: keys, spec } => laid_out(keys, n.children().map(|keys| keys.as_slice()), spec, self.room, self.reid),
            _ => None,
        };
        let Some(laid) = laid else {
            n.kind = live;
            self.room.undo(&mark);
            return back;
        };
        let mut children = Vec::with_capacity(laid.len());
        for (key, mut c) in laid {
            if !key {
                keep_rescaled_steps(&mut c, at, self.room, self.reid);
            }
            children.push(c);
        }
        n.kind = NodeKind::Group { children, clip: false };
        true
    }
}

impl TypedBlends {
    /// The layers are drawn `k` times as large once they are read.
    pub(crate) fn drawn_at(&mut self, k: f64) {
        self.grown = Some(k);
    }

    /// The text slots of the waiting blends' key objects.
    pub(crate) fn slots(&self) -> HashSet<NodeId> {
        self.blends.iter().flat_map(|b| &b.slots).copied().collect()
    }

    /// The ids of the groups [`Self::own_art`] gives.
    pub(crate) fn own_groups(&self) -> HashSet<NodeId> {
        self.blends.iter().map(|b| b.edit).collect()
    }

    /// Each waiting blend's drawn steps and its separate key group.
    pub(crate) fn steps_and_keys(&self) -> impl Iterator<Item = (NodeId, NodeId)> + '_ {
        self.blends.iter().map(|b| (b.drawn, b.edit))
    }

    /// Stop waiting for blends whose drawn steps left the document.
    pub(crate) fn discard_removed(&mut self, removed: &HashSet<NodeId>) {
        self.blends.retain(|b| !removed.contains(&b.drawn));
    }

    /// Until [`Self::settle`], have area type wrap around the drawn steps in `doc` as around the live blend,
    /// whose bounds are those of its key objects and spine, for each blend with text wrap options that its
    /// steps don't have. A blend that is to keep its steps, as the document is now or once their own area
    /// type wraps around the objects above it, has type wrap around those. `pending_bound` holds the objects
    /// that wait to bind. `part_of` is as in [`Self::settle`].
    pub(crate) fn wrap_as_live(
        &self,
        doc: &mut Document,
        pending_bound: impl IntoIterator<Item = NodeId>,
        part_of: impl Fn(NodeId) -> Option<NodeId>,
    ) {
        if self.blends.iter().all(|b| b.wrapped_steps) {
            return;
        }
        let sources: HashSet<NodeId> = vectorcraft_doc::text::wrap_ids_with_area_type_below(doc).collect();
        if !self.blends.iter().any(|b| !b.wrapped_steps && doc.node(b.drawn).is_some_and(|steps| wraps_drawn(doc, steps, &sources))) {
            return;
        }
        let (mut held, scale, mut budget) = (Held::of(doc), self.grown.unwrap_or(1.0), self.budget);
        held.bound.extend(pending_bound);
        let wrapped = vectorcraft_doc::text::wrapped_area_type(doc);
        for b in &self.blends {
            let Some((own, steps)) = doc.node(b.edit).zip(doc.node(b.drawn)) else { continue };
            let wraps = wraps_drawn(doc, steps, &sources);
            if b.wrapped_steps && wraps {
                continue;
            }
            let mut steps = Arc::new(steps.clone());
            mark_wrapped(&mut steps, &wrapped);
            let Some((kind, _)) = b.live((own, &steps), &held, &part_of, scale, &mut budget) else { continue };
            if b.wrapped_steps || !wraps {
                continue;
            }
            let bounds = Node::new(b.drawn, kind).geometric_bounds();
            if let Some(steps) = doc.node_mut(b.drawn) {
                steps.extras_mut().blend_box = bounds;
            }
        }
    }

    /// Does area type wrap around one of the blends in `doc` as [`Self::wrap_as_live`] has it?
    pub(crate) fn wraps_as_live(&self, doc: &Document) -> bool {
        self.blends.iter().any(|b| doc.node(b.drawn).is_some_and(|n| n.extras().blend_box.is_some()))
    }

    /// The waiting blends' own art in `doc`: for each, the group of its key objects and spine.
    pub(crate) fn own_art<'a>(&self, doc: &'a Document) -> Vec<&'a Node> {
        if self.blends.is_empty() {
            return vec![];
        }
        let at = doc.index_paths(self.blends.iter().map(|b| b.edit));
        at.values().filter_map(|at| doc.node_at(at)).collect()
    }

    /// The text slots of the waiting blends with a key object in `doc` that `picked` picks.
    pub(crate) fn slots_where(&self, doc: &Document, picked: impl Fn(&Node) -> bool) -> HashSet<NodeId> {
        let own: HashMap<NodeId, &Node> = self.own_art(doc).into_iter().map(|n| (n.id, n)).collect();
        let is_picked = |b: &&TypedBlend| {
            let mut parts = own.get(&b.edit).and_then(|n| n.children()).into_iter().flatten();
            parts.any(|c| b.roles.get(&c.id).is_some_and(|(kind, _)| kind == "K") && picked(c))
        };
        self.blends.iter().filter(is_picked).flat_map(|b| &b.slots).copied().collect()
    }

    /// Take out the blends with one of the text slots `slots` in their key objects, each of which
    /// [`Self::settle`] leaves as its drawn steps.
    pub(crate) fn take_as_drawn(&mut self, slots: &HashSet<NodeId>) -> Self {
        let (taken, waiting) = std::mem::take(&mut self.blends).into_iter().partition(|b| b.slots.iter().any(|s| slots.contains(s)));
        self.blends = waiting;
        Self { blends: taken, budget: 0, grown: self.grown }
    }

    /// Does no blend wait?
    pub(crate) fn is_empty(&self) -> bool {
        self.blends.is_empty()
    }

    /// The waiting blends, each of which [`Self::settle`] leaves as its drawn steps.
    pub(crate) fn left_as_drawn(self) -> Self {
        Self { budget: 0, ..self }
    }

    /// Make each blend live where it comes out as its drawn steps ([`live_blend`]), now that its text
    /// slots hold their type, and makes as many steps at the size the layers are then drawn at
    /// ([`same_steps_scaled`]): `part_of` gives the one object that a part of a blend became (a part
    /// that isn't a text slot is itself), if it is one. The live blend takes the place of the drawn
    /// steps under their id, with all they carry. A blend keeps its drawn steps where its keys or its
    /// steps hold threaded type, its steps an object bound to a variable or held by an Asset Export
    /// asset, or its steps have text wrap options of their own ([`TypedBlend::wrapped_steps`]) and area
    /// type wraps around them ([`wraps_drawn`]). Steps that share such options with no area type to wrap
    /// give them to the live blend. The options that the file gives the blend itself, or a group around
    /// it, leave it live, and area type wraps around its bounds.
    /// The blend's own art leaves the document either way. Returns how many kept their drawn steps.
    pub(crate) fn settle(self, doc: &mut Document, part_of: impl Fn(NodeId) -> Option<NodeId>) -> usize {
        let Self { blends, mut budget, grown } = self;
        if blends.is_empty() {
            return 0;
        }
        // The blends' own art leaves in one walk of the layers.
        let edits: HashSet<NodeId> = blends.iter().map(|b| b.edit).collect();
        let mut taken = HashMap::with_capacity(edits.len());
        for layer in &mut doc.layers {
            take_out(Arc::make_mut(layer), &edits, &mut taken);
        }
        doc.drop_lookup_cache();
        let (held, scale) = (Held::of(doc), grown.unwrap_or(1.0));
        let sources: HashSet<NodeId> = match blends.iter().any(|b| b.wrapped_steps) {
            true => vectorcraft_doc::text::wrap_ids_with_area_type_below(doc).collect(),
            false => HashSet::new(),
        };
        // The ids of the blends' own art that is no part of a live blend.
        let mut gone: HashSet<NodeId> = HashSet::new();
        let mut kept = 0;
        for b in blends {
            let own = taken.remove(&b.edit);
            let live = own.as_deref().zip(doc.node(b.drawn)).and_then(|(own, steps)| {
                if b.wrapped_steps && wraps_drawn(doc, steps, &sources) {
                    return None;
                }
                b.live((own, steps), &held, &part_of, scale, &mut budget)
            });
            if let Some(own) = &own {
                own.walk(&mut |n| {
                    gone.insert(n.id);
                });
            }
            let Some(steps) = doc.node_mut(b.drawn) else { continue };
            // Setting it to `None` allocates nothing.
            steps.extras_mut().blend_box = None;
            let Some((kind, wrap)) = live else {
                kept += 1;
                continue;
            };
            if let Some(wrap) = wrap {
                steps.extras_mut().wrap = Some(wrap);
            }
            steps.kind = kind;
            for key in steps.children().into_iter().flatten() {
                key.walk(&mut |n| {
                    gone.remove(&n.id);
                });
            }
        }
        forget(doc, &gone);
        kept
    }
}

/// Whether the drawn group or any wrap object within it has options.
/// Look members can still be hidden when the blend is read.
pub(super) fn has_wrap_options(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Layer { children, .. } => children.iter().any(|c| has_wrap_options(c)),
        NodeKind::Group { children, .. } => node.extras().wrap.is_some() || children.iter().any(|c| has_wrap_options(c)),
        _ => node.extras().wrap.is_some(),
    }
}

/// Does area type wrap around the drawn steps `steps`, an object in them or a group around them?
/// `sources`: the objects with text wrap options that have area type below them in their layer. Such
/// type keeps out of the outline of each step, and out of the bounds of a live blend.
fn wraps_drawn(doc: &Document, steps: &Node, sources: &HashSet<NodeId>) -> bool {
    !sources.is_empty()
        && (any_node(steps, &|n| sources.contains(&n.id)) || doc.ancestry(steps.id).is_some_and(|ids| ids.iter().any(|id| sources.contains(id))))
}

/// Give each text object of `n` that is in `wrapped` a wrap shape without an outline, so that it compares
/// as type that wraps around other objects ([`same_type`]).
fn mark_wrapped(n: &mut Arc<Node>, wrapped: &HashSet<NodeId>) {
    if wrapped.is_empty() || !any_node(n, &|n| wrapped.contains(&n.id)) {
        return;
    }
    let n = Arc::make_mut(n);
    if let NodeKind::Text(t) = &mut n.kind {
        t.wrap = vec![WrapShape { path: PathData::default(), member_ends: vec![], wrap: Default::default() }];
    }
    n.children_mut().into_iter().flatten().for_each(|c| mark_wrapped(c, wrapped));
}

/// Take the objects `ids` out of `n`, at any depth, into `taken`.
pub(super) fn take_out(n: &mut Node, ids: &HashSet<NodeId>, taken: &mut HashMap<NodeId, Arc<Node>>) {
    let Some(children) = n.children_mut() else { return };
    for c in children.extract_if(.., |c| ids.contains(&c.id)) {
        taken.insert(c.id, c);
    }
    for c in children.iter_mut().filter(|c| c.children().is_some_and(|c| !c.is_empty())) {
        take_out(Arc::make_mut(c), ids, taken);
    }
}

/// Take the ids `gone` out of the text threads and variable bindings of `doc`, looking at each
/// entry once. A thread left with one frame goes too.
fn forget(doc: &mut Document, gone: &HashSet<NodeId>) {
    let is_gone = |id: &NodeId| {
        #[cfg(test)]
        FORGET_LOOKUPS.with(|c| c.set(c.get() + 1));
        gone.contains(id)
    };
    doc.text_threads.retain_mut(|thread| {
        let frames = thread.len();
        thread.retain(|id| !is_gone(id));
        thread.len() == frames || thread.len() > 1
    });
    doc.variables.bindings.retain(|id, _| !is_gone(id));
}

/// Is `found` true of `n` or anything in it?
pub(super) fn any_node(n: &Node, found: &dyn Fn(&Node) -> bool) -> bool {
    found(n) || n.children().into_iter().flatten().any(|c| any_node(c, found))
}

/// The text objects of `n`, in order.
pub fn texts_in<'a>(n: &'a Node, out: &mut Vec<&'a TextObject>) {
    match &n.kind {
        NodeKind::Text(t) => out.push(t),
        _ => n.children().into_iter().flatten().for_each(|c| texts_in(c, out)),
    }
}

/// The work of laying out one object, the least an object of a blend counts as; a text object
/// anywhere in it counts as much again.
const OBJECT_WORK: usize = 1_000;
/// The work of an object that isn't type, in a group or an opacity mask or by itself.
const MEMBER_WORK: usize = 100;
/// The work of each anchor of a path and each point of a mesh.
const ANCHOR_WORK: usize = 5;
/// The work of each run of a text object.
const RUN_WORK: usize = 100;
/// The work of each paragraph style a text object keeps of its own paragraphs.
const PARAGRAPH_WORK: usize = 100;
/// How many fill and stroke rows an object holds without counting for more: its one fill and one stroke.
const PLAIN_ROWS: usize = 2;
/// The work of each fill or stroke row past [`PLAIN_ROWS`].
const ROW_WORK: usize = 50;
/// The work of each effect of an object or of a fill or stroke row, besides that of its parameters.
const EFFECT_WORK: usize = 20;
/// The work of each tab stop of a paragraph style.
const TAB_WORK: usize = 10;
/// The work of each byte of type.
const BYTE_WORK: usize = 10;
/// How many bytes of type are read in one unit of work, without being laid out.
const READ_BYTES: usize = 500;
/// How many bytes one more run counts as when type is read.
const READ_RUN_BYTES: usize = 20;

/// How many bytes of type `t` holds.
fn type_bytes(t: &TextObject) -> usize {
    t.runs.iter().map(|r| r.text.len()).fold(0, usize::saturating_add)
}

/// The work of the anchors of `path`.
fn path_work(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.anchors.len()).fold(0, usize::saturating_add).saturating_mul(ANCHOR_WORK)
}

/// The work of the paragraph styles text object `t` keeps, the tab stops of each included.
fn paragraph_work(t: &TextObject) -> usize {
    let tabs = |p: &ParaStyle| p.tabs.len().saturating_mul(TAB_WORK);
    t.paras.iter().map(|p| tabs(p).saturating_add(PARAGRAPH_WORK)).fold(tabs(&t.para), usize::saturating_add)
}

/// The work of text object `t`: its characters, runs, paragraph styles and frame or path, and the names and
/// lists of the fills and strokes of its frame or path ([`items_work`]) and of its characters ([`run_work`]).
fn text_work(t: &TextObject) -> usize {
    let outline = match &t.kind {
        TextKind::Point => 0,
        TextKind::Area { frame: path } | TextKind::OnPath { path, .. } => path_work(path),
    };
    let frame = t.type_path_paint.as_deref().map_or(0, |look| items_work(&look.items, 1).saturating_add(rows_work(look)));
    let parts = [t.runs.len().saturating_mul(RUN_WORK), type_bytes(t).saturating_mul(BYTE_WORK), paragraph_work(t), outline, frame];
    parts.into_iter().chain(t.runs.iter().map(|r| run_work(&r.style, 1))).fold(OBJECT_WORK, usize::saturating_add)
}

/// The most points or stops that a step's stroke or fill holds for each one its two key objects' have
/// ([`look_work`]): the steps between two width profiles or gradients take samples between their points.
const LOOK_SAMPLES: usize = 32;

/// How many times the work of its drawn steps a blend without type lays out without counting for more
/// than their number ([`paths_cost`]): it is laid out once per orientation, and a step can have twice the
/// anchors of a drawn one, those of both its key objects.
const DRAWN_TIMES: usize = 4;

/// The work of the names and lists that paint `p` holds: one for each byte of the name of a swatch or
/// pattern, and `samples` for each stop of a gradient and each point, each line and each point of a line
/// of a freeform one.
fn paint_work(p: &Paint, samples: usize) -> usize {
    let name = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    let g = match p {
        Paint::None => return 0,
        Paint::Solid { swatch, .. } => return name(swatch),
        Paint::Pattern { pattern, .. } => return pattern.len(),
        Paint::Gradient(g) => g,
    };
    let stops = g.gradient.stops.iter().map(|s| name(&s.swatch).saturating_add(samples));
    let free = g.freeform.iter().flat_map(|f| f.lines.iter().map(|l| l.len().saturating_add(1)).chain([f.points.len()]));
    stops.chain(free.map(|n| n.saturating_mul(samples))).fold(name(&g.swatch), usize::saturating_add)
}

/// The work of the names and lists that the fills and strokes `items` hold: those of their paints
/// ([`paint_work`]), and `samples` for each point of a width profile.
fn items_work(items: &[AppearanceItem], samples: usize) -> usize {
    let points = |i: &AppearanceItem| match i {
        AppearanceItem::Stroke(s) => s.profile.as_ref().map_or(0, |p| p.points.len()).saturating_mul(samples),
        AppearanceItem::Fill(_) => 0,
    };
    items.iter().map(|i| paint_work(i.paint(), samples).saturating_add(points(i))).fold(0, usize::saturating_add)
}

/// The work of the rows and effects of `look` besides that of the names and lists [`items_work`] counts:
/// its rows past [`PLAIN_ROWS`], and its effects and those of its rows, with one for each parameter, each
/// value in a list of one, and each byte of a name. The dashes, pen samples and brush options of its
/// strokes count the same way ([`appearance_weight`]).
fn rows_work(look: &Appearance) -> usize {
    let rows = look.items.len();
    let effects = look.items.iter().map(|i| i.effects().len()).fold(look.effects.len(), usize::saturating_add);
    let held = appearance_weight(look).saturating_sub(rows).saturating_sub(items_work(&look.items, 1));
    held.saturating_add(rows.saturating_sub(PLAIN_ROWS).saturating_mul(ROW_WORK)).saturating_add(effects.saturating_mul(EFFECT_WORK))
}

/// The work of the names and lists that the fill and stroke of a run of characters in style `s` hold
/// ([`paint_work`]).
fn run_work(s: &CharStyle, samples: usize) -> usize {
    paint_work(&s.fill, samples).saturating_add(paint_work(&s.stroke, samples))
}

/// The work of the fills, strokes and effects of `n`, which each step keeps its own of: that of the names
/// and lists they hold ([`items_work`]) and of the rows themselves ([`rows_work`]).
fn look_work(n: &Node, samples: usize) -> usize {
    items_work(&n.appearance.items, samples).saturating_add(rows_work(&n.appearance))
}

/// The work of the changes that symbol instance `n` has to its symbol's art: one for each, for each
/// step of the way to the object it changes, and the names and lists of its paints ([`paint_work`]).
fn overrides_work(n: &Node) -> usize {
    let paints = |o: &SymbolOverride| [&o.fill, &o.stroke].into_iter().flatten().map(|p| paint_work(p, 1)).fold(1, usize::saturating_add);
    n.extras().symbol_overrides.iter().map(|o| paints(o).saturating_add(o.path.len())).fold(0, usize::saturating_add)
}

/// The work of the points and handles of the grid or outline that an envelope of `kind` bends its
/// art to.
fn envelope_work(kind: &EnvelopeKind) -> usize {
    match kind {
        EnvelopeKind::Warp { .. } => 0,
        EnvelopeKind::Mesh { points, handles, .. } => points.len().saturating_add(handles.len()).saturating_mul(ANCHOR_WORK),
        EnvelopeKind::TopObject { path, .. } => path_work(path),
    }
}

/// The work of `n` without its members: its anchors, those of the grid or outline of an envelope
/// ([`envelope_work`]) or of the spine of a blend, its type, the lists of its fills and strokes
/// ([`look_work`]), its changes to a symbol's art ([`overrides_work`]) and its opacity mask.
fn own_work(n: &Node) -> usize {
    let own = match &n.kind {
        NodeKind::Path { path, .. } => MEMBER_WORK.saturating_add(path_work(path)),
        NodeKind::Envelope { kind, .. } => MEMBER_WORK.saturating_add(envelope_work(kind)),
        NodeKind::Blend { spec, .. } => MEMBER_WORK.saturating_add(spec.spine.as_ref().map_or(0, path_work)),
        NodeKind::Mesh(m) => MEMBER_WORK.saturating_add(m.points.len().saturating_mul(ANCHOR_WORK)),
        NodeKind::Text(t) => text_work(t),
        _ => MEMBER_WORK,
    };
    let mask = n.extras().mask.as_ref().map_or(0, |m| object_work(&m.art));
    own.saturating_add(look_work(n, 1)).saturating_add(overrides_work(n)).saturating_add(mask)
}

/// The work of laying out `n` once: its own and that of everything in it.
fn object_work(n: &Node) -> usize {
    let mut work = 0usize;
    n.walk(&mut |n| work = work.saturating_add(own_work(n)));
    work
}

/// The most work a step between key objects `a` and `b` takes: that of the members it draws, which
/// [`member_pairs_of`] pairs (a member paired with several is drawn once for each), a member that
/// doesn't pair further being the heavier of its two. For each run of a step between two text
/// objects, the runs and bytes of both are gone through too ([`READ_BYTES`]). The rows and effects of
/// both count, as a step can hold some of each, and the points and stops of
/// the fills and strokes of both count as many times as a step can sample them ([`LOOK_SAMPLES`]), and
/// those of the characters of both for each run of a step, which can lie between the runs that hold the
/// most.
fn step_work(a: &Node, b: &Node) -> usize {
    let looks = look_work(a, LOOK_SAMPLES).saturating_add(look_work(b, LOOK_SAMPLES));
    let Some(pairs) = member_pairs_of(a, b) else {
        let runs = match (&a.kind, &b.kind) {
            (NodeKind::Text(a), NodeKind::Text(b)) => {
                let [x, y] = [a, b].map(|t| t.runs.len().saturating_mul(READ_RUN_BYTES).saturating_add(type_bytes(t)));
                let [p, q] = [a, b].map(|t| t.runs.iter().map(|r| run_work(&r.style, LOOK_SAMPLES)).max().unwrap_or(0));
                let runs = a.runs.len().max(b.runs.len());
                let sampled = runs.saturating_mul(p.saturating_add(q));
                (runs.saturating_mul(x.saturating_add(y)) / READ_BYTES).saturating_add(sampled)
            }
            _ => 0,
        };
        return object_work(a).max(object_work(b)).saturating_add(runs).saturating_add(looks);
    };
    let group = own_work(a).max(own_work(b)).saturating_add(looks);
    pairs
        .into_iter()
        .map(|pair| match pair {
            (Some(a), Some(b)) => step_work(a, b),
            (Some(one), None) | (None, Some(one)) => object_work(one),
            (None, None) => 0,
        })
        .fold(group, usize::saturating_add)
}

/// The work of the pairs of `keys` that [`blend_steps`] reads or prepares to count the steps of a blend
/// of them with settings `spec` ([`pairs_read_to_count`]), each as the heaviest step between the two
/// ([`step_work`]).
fn pairs_work(keys: &[Arc<Node>], spec: &BlendSpec) -> usize {
    pairs_read_to_count(keys, spec).into_iter().map(|(a, b)| step_work(a, b)).fold(0, usize::saturating_add)
}

/// [`pairs_work`] of the blends in `n`, at any depth, `n` included, each as often as `times` says for
/// the number of blends it is in, counting itself and the `around` blends that `n` is in.
fn inner_pairs_work(n: &Node, around: usize, times: fn(usize) -> usize) -> usize {
    let (levels, own) = match &n.kind {
        NodeKind::Blend { children, spec } => (around + 1, pairs_work(children, spec).saturating_mul(times(around + 1))),
        _ => (around, 0),
    };
    n.children().into_iter().flatten().map(|c| inner_pairs_work(c, levels, times)).fold(own, usize::saturating_add)
}

/// The work of counting the steps of a blend of `keys` with settings `spec` once, before any pair is
/// prepared: that of the pairs prepared for it and for the blends in its keys, whose steps are counted
/// with them.
fn counting_work(keys: &[Arc<Node>], spec: &BlendSpec) -> usize {
    keys.iter().map(|k| inner_pairs_work(k, 0, |_| 1)).fold(pairs_work(keys, spec), usize::saturating_add)
}

/// How many objects a blend of `keys` drawn as the steps `drawn` lays out, counted before anything
/// of it is laid out or measured: once per orientation, each key and as many steps as are drawn, each
/// as the heaviest step between two keys ([`step_work`]), and the drawn steps that hold type, which
/// is measured. An object counts as one and more by what is in it ([`OBJECT_WORK`]); in a blend
/// without type or a blend in its keys, as one ([`paths_cost`] counts what is in it once its steps are
/// counted). `None` when it is more than `budget`.
fn blend_cost(keys: &[Arc<Node>], drawn: &[Arc<Node>], budget: usize) -> Option<usize> {
    // Each drawn step counts as one object at least: past the budget, none is gone through.
    let least = Some(drawn.len().saturating_mul(2)).filter(|cost| *cost <= budget)?;
    if !keys.iter().chain(drawn).any(|n| holds_type(n)) && !keys.iter().any(|k| holds_blend(k)) {
        return Some(least);
    }
    let type_drawn = drawn.iter().filter(|d| holds_type(d)).map(|d| object_work(d)).fold(0, usize::saturating_add);
    laid_cost(keys, drawn.len(), type_drawn, budget)
}

/// [`blend_cost`] of a blend of `keys` drawn as `drawn` objects, by what is in its keys, with the
/// work `type_drawn` of the drawn steps that hold type.
pub fn laid_cost(keys: &[Arc<Node>], drawn: usize, type_drawn: usize, budget: usize) -> Option<usize> {
    let laid = |work: usize| work.max(OBJECT_WORK);
    let within = |work: usize| Some(work.div_ceil(OBJECT_WORK)).filter(|cost| *cost <= budget);
    let own = keys.iter().map(|k| laid(object_work(k))).fold(0, usize::saturating_add).saturating_mul(2).saturating_add(type_drawn);
    // The pairs of heavy keys aren't gone through when the keys alone take too much.
    within(own)?;
    let step = keys.windows(2).filter_map(|w| <&[Arc<Node>; 2]>::try_from(w).ok()).map(|[a, b]| laid(step_work(a, b))).max().unwrap_or(0);
    within(own.saturating_add(step.saturating_mul(drawn.saturating_sub(keys.len())).saturating_mul(2)))
}

/// The contours of a path without a live shape or of a compound path, in pairing order.
fn step_contours(n: &Node) -> Option<Vec<&SubPath>> {
    Some(match &n.kind {
        NodeKind::Path { path, live: None, .. } => path.subpaths.iter().collect(),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(|p| &p.subpaths).collect(),
        _ => return None,
    })
}

/// Whether all contours of a key draw the same point, ignoring handles that draw no segment.
fn contours_draw_one_point(contours: &[&SubPath]) -> bool {
    let point = |sp: &SubPath| sp.anchors.first().map_or(Point::ZERO, |a| a.p);
    let Some(first) = contours.first().map(|sp| point(sp)) else {
        return false;
    };
    contours.iter().all(|sp| {
        point(sp) == first
            && (sp.segment_count() == 0
                || sp.anchors.iter().enumerate().all(|(i, a)| {
                    a.p == first && (a.h_in == first || (!sp.closed && i == 0)) && (a.h_out == first || (!sp.closed && i + 1 == sp.anchors.len()))
                }))
    })
}

/// The minimum number of anchors in a pair of existing contours, including the way back of an open
/// contour that lies on a straight line.
fn paired_anchors(a: &SubPath, b: &SubPath) -> usize {
    let (na, nb) = (a.anchors.len(), b.anchors.len());
    if na == 0 || nb == 0 {
        return 0;
    }
    let max = na.max(nb);
    let open = if a.closed { b } else { a };
    if a.closed != b.closed && na > 1 && nb > 1 && lies_on_a_line(open) && !contours_draw_one_point(&[a]) && !contours_draw_one_point(&[b]) {
        let n = open.anchors.len();
        max.max(n.saturating_add(n - 2))
    } else {
        max
    }
}

/// The minimum work a step between two keys holds, counting paired members and contours.
fn least_step_work(a: &Node, b: &Node) -> usize {
    if let Some(pairs) = member_pairs_of(a, b) {
        return pairs
            .into_iter()
            .map(|pair| match pair {
                (Some(a), Some(b)) => least_step_work(a, b),
                (Some(_), None) | (None, Some(_)) => MEMBER_WORK,
                (None, None) => 0,
            })
            .fold(MEMBER_WORK, usize::saturating_add);
    }
    let [Some(a), Some(b)] = [a, b].map(step_contours) else {
        return MEMBER_WORK;
    };
    let count = |sp: Option<&&SubPath>| sp.map_or(0, |sp| sp.anchors.len());
    let anchors = if contours_draw_one_point(&a) != contours_draw_one_point(&b) {
        // A point paired with a non-point can lose later contours. Count only the first pair.
        match (a.first(), b.first()) {
            (Some(a), Some(b)) => paired_anchors(a, b),
            _ => 0,
        }
    } else {
        // Missing contours grow to match their partners, but an existing empty contour stays empty.
        let paired = |i: usize| match (a.get(i), b.get(i)) {
            (Some(a), Some(b)) => paired_anchors(a, b),
            (a, b) => count(a).max(count(b)),
        };
        (0..a.len().max(b.len())).map(paired).fold(0, usize::saturating_add)
    };
    MEMBER_WORK.saturating_add(anchors.saturating_mul(ANCHOR_WORK))
}

/// The work of the heavier sample step and the total work of both samples, one nearer each key.
/// Steps between two keys have the same members and anchors apart from what they copy from the nearer key.
fn made_step_work(a: &Node, b: &Node) -> (usize, usize) {
    #[cfg(test)]
    STEP_PAIRS_PREPARED.set(STEP_PAIRS_PREPARED.get() + 1);
    let pair = Lerp::new(a, b, (None, None));
    let [near_a, near_b] = [0.25, 0.75].map(|t| object_work(&pair.at(t)));
    (near_a.max(near_b), near_a.saturating_add(near_b))
}

/// Charge a blend without type whose step count matches the drawing. The cost is the work past
/// [`DRAWN_TIMES`] the drawn work, rounded up in units of [`OBJECT_WORK`], with a minimum of two
/// units per drawn object to also cover counting the steps. Apply that rule to the keys and steps
/// for two layouts, one per orientation, and to the keys and both samples per prepared pair before
/// preparing another pair. Charge the layout cost on acceptance or the keys and samples once on
/// refusal, capped by the remaining budget.
fn paths_cost(keys: &[Arc<Node>], steps: &[usize], drawn: &[Arc<Node>], budget: &mut usize) -> Option<()> {
    let add = usize::saturating_add;
    let available = *budget;
    let least = drawn.len().saturating_mul(2);
    let free = drawn.iter().map(|d| object_work(d)).fold(0, add).saturating_mul(DRAWN_TIMES);
    let cost_of = |work: usize| work.saturating_sub(free).div_ceil(OBJECT_WORK).max(least);
    let within = |work| Some(cost_of(work)).filter(|cost| *cost <= available);
    let own = keys.iter().map(|k| object_work(k)).fold(0, add);
    let mut probe_work = 0usize;
    let mut pairs = keys.windows(2).filter_map(|w| <&[Arc<Node>; 2]>::try_from(w).ok()).zip(steps).filter(|(_, n)| **n > 0);
    let work = pairs.try_fold(own.saturating_mul(2), |work, ([a, b], &n)| {
        within(own.saturating_add(probe_work))?;
        // Check the minimum work of both layouts for this pair before preparing its samples.
        let both_orientations = |step_work: usize| step_work.saturating_mul(n).saturating_mul(2);
        within(work.saturating_add(both_orientations(least_step_work(a, b))))?;
        let (heaviest, samples) = made_step_work(a, b);
        probe_work = probe_work.saturating_add(samples);
        Some(work.saturating_add(both_orientations(heaviest)))
    });
    if let Some(cost) = work.and_then(within) {
        *budget -= cost;
        Some(())
    } else {
        *budget = budget.saturating_sub(cost_of(own.saturating_add(probe_work)));
        None
    }
}

/// Does `n` hold type?
pub fn holds_type(n: &Node) -> bool {
    any_node(n, &|n| matches!(n.kind, NodeKind::Text(_)))
}

/// Is `n` a blend, or does it hold one?
pub fn holds_blend(n: &Node) -> bool {
    any_node(n, &|n| matches!(n.kind, NodeKind::Blend { .. }))
}

/// How many objects the steps of the blends in the steps `laid` of a blend count as, once, by what is
/// in them ([`InnerSteps`], in units of [`OBJECT_WORK`]), without laying one out. `None` when it is
/// more than `budget`. The objects of `laid` are counted already, but a blend that holds others goes
/// through theirs too, so its objects count again for each level of blends in it. That is counted
/// first: past the budget, no step is.
pub fn nested_cost(laid: &[Node], budget: usize) -> Option<usize> {
    let within = |work: usize| Some(work.div_ceil(OBJECT_WORK)).filter(|cost| *cost <= budget);
    let again = laid.iter().map(|n| object_work(n).saturating_mul(blend_levels(n).saturating_sub(1))).fold(0, usize::saturating_add);
    within(again)?;
    within(laid.iter().map(|n| InnerSteps::of(n).work).fold(again, usize::saturating_add))
}

/// Take the pairs that [`nested_cost`] prepares to count the inner steps of `laid` from `budget`: each
/// counts twice for each blend it is in ([`InnerSteps::of`]). `None`, taking nothing, when that leaves
/// less than `kept`.
fn pay_for_inner_pairs(laid: &[Node], kept: usize, budget: &mut usize) -> Option<()> {
    let twice = |levels: usize| levels.saturating_mul(2);
    let work = laid.iter().map(|n| inner_pairs_work(n, 0, twice)).fold(0, usize::saturating_add);
    *budget = budget.checked_sub(work.div_ceil(OBJECT_WORK)).filter(|left| *left >= kept)?;
    Some(())
}

/// How many blends deep `n` is: 0 without one.
fn blend_levels(n: &Node) -> usize {
    let inside = n.children().into_iter().flatten().map(|c| blend_levels(c)).max().unwrap_or(0);
    inside.saturating_add(usize::from(matches!(n.kind, NodeKind::Blend { .. })))
}

/// The steps that the blends in an object lay out, at any depth.
struct InnerSteps {
    /// How many blends deep the object is ([`blend_levels`]).
    levels: usize,
    /// How many steps they are. A blend in a step makes the most it can at any size
    /// ([`blend_steps_made`]).
    made: usize,
    /// The work of the heaviest one, at least [`OBJECT_WORK`]: what it draws ([`step_work`]), once
    /// more for each level of blends in the key objects it is made of.
    step: usize,
    /// The work of all of them: each step between two key objects as the heaviest there, and each
    /// step of a blend in a step as the heaviest of the blends in the key objects.
    work: usize,
}

impl InnerSteps {
    fn of(n: &Node) -> Self {
        let none = Self { levels: 0, made: 0, step: OBJECT_WORK, work: 0 };
        let inside = n.children().into_iter().flatten().map(|c| Self::of(c)).fold(none, |a, b| Self {
            levels: a.levels.max(b.levels),
            made: a.made.saturating_add(b.made),
            step: a.step.max(b.step),
            work: a.work.saturating_add(b.work),
        });
        let NodeKind::Blend { children: keys, spec } = &n.kind else { return inside };
        let levels = inside.levels.saturating_add(1);
        let made = blend_steps_made(n);
        let (mut step, mut work, mut copied) = (inside.step, inside.work, made.saturating_sub(inside.made));
        for ((a, b), steps) in keys.iter().zip(keys.iter().skip(1)).zip(blend_steps(keys, spec)) {
            let each = step_work(a, b).saturating_mul(levels).max(OBJECT_WORK);
            step = step.max(each);
            work = work.saturating_add(each.saturating_mul(steps));
            copied = copied.saturating_sub(steps);
        }
        Self { levels, made, step, work: work.saturating_add(copied.saturating_mul(inside.step)) }
    }
}

/// Make each blend in `n`, at any depth, the group of its steps, as a file draws it: without fills or
/// strokes of its own, which a step between a blend and a painted object can have.
fn draw_blends(n: &mut Node) {
    if let NodeKind::Blend { children, spec } = &n.kind {
        let laid = blend_expand(children, spec);
        count_laid(laid.len().saturating_sub(children.len()));
        *n = expanded_group_with_children(n, laid);
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_blend(c)) {
        draw_blends(Arc::make_mut(c));
    }
}

/// Count `objects` as laid out by blends ([`blend_work`], tests).
fn count_laid(objects: usize) {
    #[cfg(any(test, feature = "work-count"))]
    BLEND_WORK.with(|w| w.set((w.get().0.saturating_add(objects), w.get().1)));
    #[cfg(not(any(test, feature = "work-count")))]
    let _ = objects;
}

/// Does `n` hold what is the same as no other in the check of a blend with type: a gradient or a pattern
/// ([`same_fill`]) of an object, of the frame or path of type, of its characters, of a change to a
/// symbol's art or of an image mask, an opacity mask ([`same_state`]), type that wraps around other
/// objects ([`same_type`]), or live art other than a blend ([`same_shown`])? The members of a compound
/// path aren't looked at: the check compares their outlines alone. Nor are a blend's own fills and
/// strokes, which its steps are drawn without ([`draw_blends`]).
fn holds_uncompared(n: &Node) -> bool {
    let other = |p: &Paint| matches!(paint(p), Fill::Other);
    let any = |items: &[AppearanceItem]| items.iter().any(|i| other(i.paint()));
    let blend = matches!(n.kind, NodeKind::Blend { .. });
    let own = match &n.kind {
        NodeKind::Text(t) => {
            !t.wrap.is_empty()
                || t.type_path_appearance().is_some_and(|look| any(&look.items))
                || t.runs.iter().filter(|r| !r.text.is_empty()).any(|r| other(&r.style.fill) || (r.style.has_stroke() && other(&r.style.stroke)))
        }
        NodeKind::SymbolInstance { .. } => n.extras().symbol_overrides.iter().any(|o| [&o.fill, &o.stroke].into_iter().flatten().any(other)),
        NodeKind::Image(_) => n.extras().colorize.as_deref().is_some_and(other),
        NodeKind::PlacedDocument(_) | NodeKind::Mesh(_) => false,
        _ => !is_group(n) && !is_shape(n) && !blend,
    };
    own || (!blend && any(&n.appearance.items))
        || n.extras().mask.is_some()
        || ((is_group(n) || blend) && n.children().into_iter().flatten().any(|c| holds_uncompared(c)))
}

/// [`measure_type_in`] for a shared object, copied only when it holds type.
fn measure_type(n: &mut Arc<Node>) {
    if holds_type(n) {
        measure_type_in(Arc::make_mut(n));
    }
}

/// Measure the point type in `n` that has no bounds yet: the bounds of other type are its frame's or
/// its path's.
fn measure_type_in(n: &mut Node) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            if matches!(t.kind, TextKind::Point) && t.cached_bounds.is_none() {
                #[cfg(test)]
                TYPE_MEASURED.with(|c| c.set(c.get() + 1));
                crate::import::file_fonts::remeasure(t);
            }
        }
        _ => n.children_mut().into_iter().flatten().for_each(measure_type),
    }
}

/// Scale the lengths of type `t` that aren't its characters': the indents, spacing, tab stops and
/// hyphenation zone of its paragraphs, its Area Type Options and its spacing on a path.
fn scale_line_lengths(t: &mut TextObject, by: f64) {
    if !by.is_finite() || (by - 1.0).abs() <= 1e-12 {
        return;
    }
    for p in t.para_styles_mut() {
        let own =
            [&mut p.left_indent, &mut p.right_indent, &mut p.first_line_indent, &mut p.space_before, &mut p.space_after, &mut p.hyphenation.zone];
        let stops = p.tabs.iter_mut().map(|s| &mut s.position);
        own.into_iter().chain(stops).chain(&mut p.default_tab_interval).for_each(|v| *v *= by);
    }
    let area = &mut t.area;
    let own = [&mut area.gutter, &mut area.inset, &mut area.first_baseline_min, &mut area.line_gap, &mut t.path_spacing];
    own.into_iter().chain(&mut area.row_gutter).for_each(|v| *v *= by);
}

/// Key object `k` with its type as the reader makes it of what is written: an even scale of a
/// matrix put into the characters and the other lengths ([`scale_line_lengths`]), the matrix of area
/// type and type on a path into its frame or path, and point type measured. The same object when it
/// holds no type.
pub fn type_as_read(k: &Arc<Node>) -> Arc<Node> {
    fn read(n: &mut Node) {
        let NodeKind::Text(t) = &mut n.kind else {
            for c in n.children_mut().into_iter().flatten().filter(|c| holds_type(c)) {
                read(Arc::make_mut(c));
            }
            return;
        };
        let scale = |t: &TextObject| t.xf.determinant().abs().sqrt();
        let before = scale(t);
        // Scale Text Attributes scales some of the lengths of lines, rounds them and gives a paragraph
        // a tab interval of its own; the text document holds each as it was, by the mean scale.
        let lines = (t.para.clone(), t.paras.clone(), t.area.clone(), t.path_spacing);
        t.scale_text_attributes();
        (t.para, t.paras, t.area, t.path_spacing) = lines;
        scale_line_lengths(t, before / scale(t));
        let xf = t.xf;
        match &mut t.kind {
            TextKind::Point => {}
            TextKind::Area { frame } => frame.transform(xf),
            TextKind::OnPath { path, .. } => path.transform(xf),
        }
        if !matches!(t.kind, TextKind::Point) {
            t.xf = kurbo::Affine::IDENTITY;
        }
        crate::import::file_fonts::remeasure(t);
    }
    let mut k = k.clone();
    if holds_type(&k) {
        read(Arc::make_mut(&mut k));
    }
    k
}

/// How far (pt) the points of two paths of type may be from being one path moved.
const SAME_PATH: f64 = 1e-3;

/// Give type on a path in each key object the path of the type at the same place in the key before
/// it, where its own is that path moved, with the move in its matrix. The text document holds each
/// path where it lies on the canvas, and the steps of a blend keep the path of the nearer key and
/// blend the matrices.
fn share_type_paths(keys: &mut [Arc<Node>]) {
    fn texts_mut<'a>(n: &'a mut Node, out: &mut Vec<&'a mut TextObject>) {
        if matches!(n.kind, NodeKind::Text(_)) {
            if let NodeKind::Text(t) = &mut n.kind {
                out.push(t);
            }
            return;
        }
        for c in n.children_mut().into_iter().flatten().filter(|c| holds_type(c)) {
            texts_mut(Arc::make_mut(c), out);
        }
    }
    for i in 1..keys.len() {
        let (before, rest) = keys.split_at_mut(i);
        let (Some(before), Some(key)) = (before.last(), rest.first_mut()) else { continue };
        let mut from = vec![];
        texts_in(before, &mut from);
        if from.is_empty() || !holds_type(key) {
            continue;
        }
        let mut texts = vec![];
        texts_mut(Arc::make_mut(key), &mut texts);
        for (from, t) in from.into_iter().zip(texts) {
            if let (TextKind::OnPath { path: shared, .. }, TextKind::OnPath { path, .. }) = (&from.kind, &mut t.kind)
                && let Some(moved) = moved_by(shared, path)
            {
                path.clone_from(shared);
                t.xf *= kurbo::Affine::translate(moved);
                // Its measured lines lay on its own path.
                crate::import::file_fonts::remeasure(t);
            }
        }
    }
}

/// The move that takes path `from` to `to`, if one does ([`SAME_PATH`]).
fn moved_by(from: &PathData, to: &PathData) -> Option<kurbo::Vec2> {
    let first = |p: &PathData| p.subpaths.first().and_then(|s| s.anchors.first()).map(|a| a.p);
    let by = first(to)? - first(from)?;
    let near = |a: Point, b: Point| (a + by - b).hypot() <= SAME_PATH;
    let same = from.subpaths.len() == to.subpaths.len()
        && from.subpaths.iter().zip(&to.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(&b.anchors).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
        });
    same.then_some(by)
}

/// What the reader makes of a blend written as the key objects `keys`, named by `ids` in their
/// order, the spine and its curve spacing flag (`None` for no spine), the record `bytes` and the drawn steps `drawn`,
/// in data whose layers draw `grown` times as large: the live blend's settings as read, or `None`
/// where it keeps the drawn steps, read as written or `grown` times as large. Takes from `budget` as
/// [`live_blend`] does for one reading.
pub fn blend_reads(
    keys: &[Arc<Node>],
    ids: &[String],
    spine: Option<(&PathData, bool)>,
    bytes: &[u8],
    drawn: &[Node],
    grown: f64,
    budget: &mut usize,
) -> Option<BlendSpec> {
    let record = record(bytes)?;
    let mut roles = Roles::new();
    let mut parts: Vec<Arc<Node>> = Vec::with_capacity(keys.len() + 1);
    for (k, id) in keys.iter().zip(ids) {
        roles.insert(k.id, ("K".to_string(), Some(id.clone())));
        parts.push(k.clone());
    }
    if let Some((s, even_along_curves)) = spine {
        let id = NodeId(u64::MAX);
        roles.insert(id, ("S".to_string(), even_along_curves.then(|| EVEN_ALONG_CURVES_KEY.to_string())));
        parts.push(Arc::new(Node::path(id, s.clone(), Default::default())));
    }
    let edit = Node::new(NodeId(u64::MAX - 1), NodeKind::Group { children: parts, clip: false });
    let drawn = Node::new(NodeId(u64::MAX - 2), NodeKind::Group { children: drawn.iter().cloned().map(Arc::new).collect(), clip: false });
    let mut left = *budget;
    let live = live_blend(&edit, &drawn, &record, &roles, budget)?;
    if grown != 1.0 {
        // Where it makes another number of steps at that size, the reader puts the drawn ones back.
        if !same_steps_scaled(&live, grown) {
            return None;
        }
        let grow = |mut n: Node| {
            crate::import::scale_art(&mut n, grown, false);
            n
        };
        let mut record = record;
        if let Some(BlendSpacing::Distance(d)) = &mut record.spacing {
            *d = scaled_distance(*d, grown);
        }
        live_blend(&grow(edit), &grow(drawn), &record, &roles, &mut left)?;
    }
    let NodeKind::Blend { spec, .. } = live else { return None };
    Some(*spec)
}

/// The anchor of `spine`'s first subpath each key's centre sits on (within a point), each a
/// different one.
fn on_spine(keys: &[Arc<Node>], spine: &PathData) -> Option<Vec<u32>> {
    let anchors = &spine.subpaths.first()?.anchors;
    let mut out: Vec<u32> = vec![];
    for k in keys {
        let c = centre(k)?;
        let (i, d) = anchors.iter().enumerate().map(|(i, a)| (i, (a.p - c).hypot())).min_by(|a, b| a.1.total_cmp(&b.1))?;
        let i = u32::try_from(i).ok()?;
        if d > 1.0 || out.contains(&i) {
            return None;
        }
        out.push(i);
    }
    Some(out)
}

/// The straight lines between the centres of `keys`, taken in the order of the record's `ids`: a
/// blend's spine until it is edited or replaced, as [`vectorcraft_doc::blend::blend_spine`] lays
/// out a blend with no spine of its own.
fn straight_spine(keys: &[Arc<Node>], ids: &[String], roles: &Roles) -> Option<PathData> {
    let centres = ids
        .iter()
        .map(|id| {
            let key = keys.iter().find(|k| roles.get(&k.id).and_then(|(_, named)| named.as_ref()) == Some(id))?;
            centre(key)
        })
        .collect::<Option<Vec<Point>>>()?;
    Some(PathData::single(SubPath::polyline(&centres, false)))
}

/// Does the blend of `keys` that [`blend_reads`] read as `spec` lay its steps out turned as the
/// drawn steps `drawn`? Where it doesn't, the reader takes the orientation from the steps' centers,
/// which both orientations share but for rounding. A blend of type is read only where it does.
pub fn blend_lays_turned(keys: &[Arc<Node>], spec: &BlendSpec, drawn: &[Node]) -> bool {
    let Some(drawn) = drawn.iter().map(drawn_as).collect::<Option<Vec<Drawn>>>() else { return false };
    drawn.iter().any(|d| !d.texts.is_empty()) || how_far(&blend_expand(keys, spec), &drawn, true).is_some()
}

fn centre(n: &Node) -> Option<Point> {
    n.geometric_bounds().map(|b| b.center()).filter(|p| p.x.is_finite() && p.y.is_finite())
}

/// The most anchors of an object's paths the check compares; an object with more is compared by its
/// size alone.
const MAX_MARK_ANCHORS: usize = 64;
/// The most drawn objects whose outlines one check compares, spread evenly from the first to the
/// last; the rest are compared by their sizes alone (the orientation turns every step alike).
const MAX_OUTLINE_CHECKS: usize = 16;
/// The most outline comparisons one check makes (a drawn object compared can have more than one
/// laid object in its place); past them, a drawn object whose outline is to be compared matches
/// none.
const MAX_OUTLINE_COMPARISONS: usize = 4 * MAX_OUTLINE_CHECKS;

/// The most type one check compares, as the work of the type of both objects ([`text_work`]) in each
/// comparison; past it, a drawn object that holds type matches none. All the type of a blend within
/// the import's budget is compared once within a quarter of it.
const MAX_TYPE_COMPARED: usize = 4 * super::BLEND_BUDGET * OBJECT_WORK;

/// An object as the check compares it.
#[derive(Clone, Debug)]
struct Drawn<'a> {
    centre: Point,
    fill: Fill,
    /// Its gradient fill, with the object's bounds ([`compared_gradient`]).
    gradient: Option<PlacedGradient<'a>>,
    /// Its width and height.
    size: Point,
    /// The object, for its paths' outline ([`outline`]), which turning it moves.
    node: &'a Node,
    /// The text objects in it, in order.
    texts: Vec<&'a TextObject>,
    /// The work of those text objects ([`text_work`]).
    type_work: usize,
}

/// `n` as the check compares it, or `None` when it has no finite bounds.
fn drawn_as(n: &Node) -> Option<Drawn<'_>> {
    let size = n.geometric_bounds().map(|b| Point::new(b.width(), b.height())).filter(|p| p.x.is_finite() && p.y.is_finite())?;
    let mut texts = vec![];
    texts_in(n, &mut texts);
    let type_work = texts.iter().map(|t| text_work(t)).fold(0, usize::saturating_add);
    Some(Drawn { centre: centre(n)?, fill: fill(n), gradient: compared_gradient(n), size, node: n, texts, type_work })
}

/// How far (pt; percent for scales) the size, leading and other lengths of two text objects may be
/// apart and still count as the same.
const TYPE_TOLERANCE: f64 = 0.05;
/// How far the turns of two text objects (the parts of a matrix without its scale) may be apart.
const TURN_TOLERANCE: f64 = 0.01;
/// How far the opacities (0 to 1) of two objects, fills or strokes of a blend of type may be apart.
const OPACITY_TOLERANCE: f32 = 0.01;

/// Do two text objects hold the same type: the same characters, of one kind (point type, area type
/// or type on a path at the same brackets), its paragraphs set alike ([`same_paragraphs`]), its Area
/// Type Options alike ([`same_area`], [`same_line_shift`]), its frame or path painted alike
/// ([`same_frame_paint`]), each
/// character in the same font, size and paint ([`same_char_style`]), and with `turned` turned alike,
/// area type in a frame of the same outline? Type that wraps around other objects is the same as no
/// other.
fn same_type(a: &TextObject, b: &TextObject, turned: bool) -> bool {
    let kinds = match (&a.kind, &b.kind) {
        (TextKind::Point, TextKind::Point) | (TextKind::Area { .. }, TextKind::Area { .. }) => true,
        (TextKind::OnPath { .. }, TextKind::OnPath { .. }) => match (a.kind.path_span(), b.kind.path_span()) {
            (Some((s, e)), Some((t, f))) => (s - t).abs() <= SAME_PATH && (e - f).abs() <= SAME_PATH,
            _ => false,
        },
        _ => false,
    };
    // The scale a matrix gives the lengths of its type.
    let scale = |t: &TextObject| t.xf.determinant().abs().sqrt();
    let across = |t: &TextObject| crate::import::ate::scale_across_lines(t.xf, t.vertical);
    let turn = |t: &TextObject| {
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        [a, b, c, d].map(|v| v / scale(t))
    };
    let alike = kinds
        && a.vertical == b.vertical
        && a.wrap.is_empty()
        && b.wrap.is_empty()
        && a.plain_text() == b.plain_text()
        && same_paragraphs((a, scale(a)), (b, scale(b)))
        && (!matches!(a.kind, TextKind::Area { .. })
            || same_area((a, scale(a), across(a)), (b, scale(b), across(b))) && same_line_shift((a, across(a)), (b, across(b))))
        && a.path_effect == b.path_effect
        && a.path_align == b.path_align
        && (a.path_spacing * scale(a) - b.path_spacing * scale(b)).abs() <= TYPE_TOLERANCE
        && same_frame_paint(a, b)
        && (!turned
            || match (&a.kind, &b.kind) {
                // The glyphs follow the path, whether the path or the matrix holds its turn.
                (TextKind::OnPath { path: p, .. }, TextKind::OnPath { path: q, .. }) if a.path_effect == PathEffect::Rainbow => {
                    a.xf.determinant().is_sign_positive() == b.xf.determinant().is_sign_positive() && same_path((p, a.xf), (q, b.xf))
                }
                (kind, other) => {
                    let framed = match (kind, other) {
                        (TextKind::Area { frame: p }, TextKind::Area { frame: q }) => same_path((p, a.xf), (q, b.xf)),
                        _ => true,
                    };
                    framed && turn(a).iter().zip(turn(b)).all(|(x, y)| (x - y).abs() <= TURN_TOLERANCE)
                }
            });
    if !alike {
        return false;
    }
    // The runs of the two can end at different characters: each stretch with one style in both.
    let (ka, kb) = (scale(a), scale(b));
    let [mut a, mut b] = [a, b].map(|t| t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| (r.text.len(), &r.style)));
    let (mut x, mut y) = (a.next(), b.next());
    while let (Some((n, s)), Some((m, t))) = (x, y) {
        if !same_char_style((s, ka), (t, kb)) {
            return false;
        }
        let stretch = n.min(m);
        x = if n > stretch { Some((n - stretch, s)) } else { a.next() };
        y = if m > stretch { Some((m - stretch, t)) } else { b.next() };
    }
    x.is_none() && y.is_none()
}

/// Are the paragraphs of two text objects of the same characters, each at the scale it is drawn at,
/// set alike? Styles that all the paragraphs of both share are compared once.
fn same_paragraphs((a, ka): (&TextObject, f64), (b, kb): (&TextObject, f64)) -> bool {
    (0..a.paras.len().max(b.paras.len()).max(1)).all(|i| same_para_style((a.para_at(i), ka), (b.para_at(i), kb)))
}

/// Do two paragraph styles, each at the scale its type is drawn at, lay lines out alike? Their names
/// don't count.
fn same_para_style((a, ka): (&ParaStyle, f64), (b, kb): (&ParaStyle, f64)) -> bool {
    let near = |x: f64, y: f64| (x * ka - y * kb).abs() <= TYPE_TOLERANCE;
    let near_or_none = |x: Option<f64>, y: Option<f64>| match (x, y) {
        (Some(x), Some(y)) => near(x, y),
        (x, y) => x == y,
    };
    let hyphenated = || {
        let (x, y) = (&a.hyphenation, &b.hyphenation);
        near(x.zone, y.zone)
            && (x.words_longer_than, x.after_first, x.before_last, x.hyphen_limit, x.capitalized)
                == (y.words_longer_than, y.after_first, y.before_last, y.hyphen_limit, y.capitalized)
    };
    a.justify == b.justify
        && near(a.left_indent, b.left_indent)
        && near(a.right_indent, b.right_indent)
        && near(a.first_line_indent, b.first_line_indent)
        && near(a.space_before, b.space_before)
        && near(a.space_after, b.space_after)
        && a.hyphenate == b.hyphenate
        && (!a.hyphenate || hyphenated())
        && a.justification == b.justification
        && a.composer == b.composer
        && a.tabs.len() == b.tabs.len()
        && a.tabs
            .iter()
            .zip(&b.tabs)
            .all(|(x, y)| near(x.position, y.position) && (x.align, &x.leader, x.align_on) == (y.align, &y.leader, y.align_on))
        && near_or_none(a.default_tab_interval, b.default_tab_interval)
        && a.list == b.list
        && a.mojikumi == b.mojikumi
        && a.mojikumi_set == b.mojikumi_set
        && a.mojikumi_before_roman == b.mojikumi_before_roman
        && a.mojikumi_after_roman == b.mojikumi_after_roman
        && a.direction == b.direction
        && a.leading_model == b.leading_model
        && a.burasagari == b.burasagari
        && a.kinsoku == b.kinsoku
        && a.kinsoku_set == b.kinsoku_set
        && a.kinsoku_type == b.kinsoku_type
        && a.bunri_kinshi == b.bunri_kinshi
        && a.kurikaeshi_moji_shori == b.kurikaeshi_moji_shori
        && a.roman_hanging == b.roman_hanging
        && a.kashida == b.kashida
        && a.korean_line_break_anywhere == b.korean_line_break_anywhere
}

/// Are the frames or paths of two text objects painted alike ([`same_items`])?
fn same_frame_paint(a: &TextObject, b: &TextObject) -> bool {
    fn items(t: &TextObject) -> &[AppearanceItem] {
        t.type_path_appearance().map_or(&[], |a| a.items.as_slice())
    }
    same_items(items(a), items(b))
}

/// Do two stacks of fills and strokes draw alike: as many with paint, in one order, each the same
/// solid color ([`same_fill`]) of one transparency, strokes with the same line?
fn same_items(a: &[AppearanceItem], b: &[AppearanceItem]) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= TYPE_TOLERANCE;
    let line = |x: &AppearanceItem, y: &AppearanceItem| match (x, y) {
        (AppearanceItem::Fill(_), AppearanceItem::Fill(_)) => true,
        (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => {
            near(x.width, y.width)
                && near(x.miter_limit, y.miter_limit)
                && (x.cap, x.join, x.align) == (y.cap, y.join, y.align)
                && same_dashes((x.dash.as_ref(), 1.0), (y.dash.as_ref(), 1.0))
                && x.start_arrow == y.start_arrow
                && x.end_arrow == y.end_arrow
                && x.arrow_align == y.arrow_align
                && near(x.arrow_scale.0, y.arrow_scale.0)
                && near(x.arrow_scale.1, y.arrow_scale.1)
                && x.profile == y.profile
                && x.brush == y.brush
                && x.brush_options == y.brush_options
        }
        _ => false,
    };
    let painted = |items: &[AppearanceItem]| items.iter().filter(|i| !i.paint().is_none()).count();
    painted(a) == painted(b)
        && a.iter().filter(|i| !i.paint().is_none()).zip(b.iter().filter(|i| !i.paint().is_none())).all(|(x, y)| {
            same_fill(paint(x.paint()), paint(y.paint()))
                && x.visible() == y.visible()
                && (x.opacity() - y.opacity()).abs() <= OPACITY_TOLERANCE
                && x.blend() == y.blend()
                && x.overprint() == y.overprint()
                && x.effects() == y.effects()
                && line(x, y)
        })
}

/// A part of a step of a blend that holds type, as the check compares it, in painting order.
enum Part<'a> {
    /// An object whose transparency, effects or paint changes how all that is in it draws starts.
    Open(&'a Node),
    /// That object ends.
    Shut,
    /// An object that is no group, with its center and its width and height, measured once.
    Leaf(&'a Node, Option<Point>, Point),
}

/// Is `n` a group: are its fills and strokes those of all its members?
fn is_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// The parts of `n`, in order. Groups that change nothing about their members are left out, so that
/// type at 50% opacity and type in a group at 50% opacity are the same parts.
fn parts_of(n: &Node) -> Vec<Part<'_>> {
    fn add<'a>(n: &'a Node, out: &mut Vec<Part<'a>>) {
        let group = is_group(n);
        let changes = !n.visible
            || n.opacity < 1.0
            || n.blend != BlendMode::Normal
            || n.knockout_shape
            || !n.appearance.effects.is_empty()
            || n.extras().mask.is_some()
            || (group
                && (n.isolate
                    || n.knockout == Knockout::On
                    || matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. })
                    || n.appearance.items.iter().any(|i| !i.paint().is_none())));
        if changes {
            out.push(Part::Open(n));
        }
        if group {
            n.children().into_iter().flatten().for_each(|c| add(c, out));
        } else {
            let bounds = n.geometric_bounds();
            let at = bounds.map(|b| b.center()).filter(|p| p.x.is_finite() && p.y.is_finite());
            out.push(Part::Leaf(n, at, bounds.map_or(Point::ZERO, |b| Point::new(b.width(), b.height()))));
        }
        if changes {
            out.push(Part::Shut);
        }
    }
    let mut out = vec![];
    add(n, &mut out);
    out
}

/// The parts ([`parts_of`]) of each of `steps`, with the work of comparing them: that of each part, of
/// all the anchors of its paths, of the points of its meshes and of its changes to a symbol's art.
fn parts_of_each<'a>(steps: &[Drawn<'a>]) -> Vec<(Vec<Part<'a>>, usize)> {
    let work = |p: &Part| match p {
        Part::Leaf(n, ..) if is_shape(n) || matches!(n.kind, NodeKind::Mesh(_) | NodeKind::SymbolInstance { .. }) => object_work(n),
        _ => MEMBER_WORK,
    };
    steps
        .iter()
        .map(|d| {
            let parts = parts_of(d.node);
            let work = parts.iter().map(work).fold(0, usize::saturating_add);
            (parts, work)
        })
        .collect()
}

/// Is `n` a path or a compound path?
fn is_shape(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

/// The subpaths of path or compound path `n` that have an anchor, in order.
fn subpaths_in<'a>(n: &'a Node, out: &mut Vec<&'a SubPath>) {
    match &n.kind {
        NodeKind::Path { path, .. } => out.extend(path.subpaths.iter().filter(|s| !s.anchors.is_empty())),
        _ => n.children().into_iter().flatten().for_each(|c| subpaths_in(c, out)),
    }
}

/// The rule path or compound path `n` fills or clips by, or `None` when it does neither.
fn area_rule(n: &Node) -> Option<FillRule> {
    let clips = |n: &Node| matches!(n.kind, NodeKind::Path { clipping: true, .. });
    let (rule, clipping) = match &n.kind {
        NodeKind::Path { rule, .. } => (*rule, clips(n)),
        NodeKind::Compound { children, rule } => (*rule, children.iter().any(|c| clips(c))),
        _ => return None,
    };
    let filled = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none()));
    (clipping || filled).then_some(rule)
}

/// Can a stroke of `n` draw a subpath of no extent, as a dot under a round cap or a square under a
/// projecting one? Dashes, a width profile, a brush or an alignment that can leave the dot out aren't
/// looked at: the steps are then kept as drawn.
fn draws_dots(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| drawn_stroke(i).is_some_and(|s| s.cap != LineCap::Butt))
}

/// The stroke that `i` is, when it draws anything.
fn drawn_stroke(i: &AppearanceItem) -> Option<&StrokeLayer> {
    match i {
        AppearanceItem::Stroke(s) => (s.visible && s.opacity > 0.0 && !s.paint.is_none() && s.width > 0.0).then_some(s),
        AppearanceItem::Fill(_) => None,
    }
}

/// Does `n` draw a path differently where it starts elsewhere, runs the other way or has its subpaths
/// in another order: does it have a stroke that [`depends_on_start`], or an effect that reshapes paths,
/// its own or a fill's?
fn draws_from_start(n: &Node) -> bool {
    has_geometry(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| match i {
            AppearanceItem::Fill(f) => f.visible && has_geometry(&f.effects),
            AppearanceItem::Stroke(_) => drawn_stroke(i).is_some_and(depends_on_start),
        })
}

/// What the strokes and effects of an object, and of the groups round it, draw of a path besides its
/// outline.
#[derive(Clone, Copy, Default)]
struct Marks {
    /// Its subpaths of no extent ([`draws_dots`]).
    dots: bool,
    /// Where its subpaths start and which way and in which order they run ([`draws_from_start`]).
    starts: bool,
    /// Where its open subpaths end, as a stroke does: with a cap, or with a join where a closed one
    /// closes.
    ends: bool,
}

impl Marks {
    /// These, with what `n` draws.
    fn with(self, n: &Node) -> Self {
        let ends = self.ends || n.appearance.items.iter().any(|i| drawn_stroke(i).is_some());
        Self { dots: self.dots || draws_dots(n), starts: self.starts || draws_from_start(n), ends }
    }
}

/// The most pairs of anchors that the comparisons of subpaths drawn from other anchors
/// ([`same_subpath`]) or in another order ([`same_shape`]) go through in a check of `steps` steps:
/// enough for [`MAX_MARK_ANCHORS`] anchors in each, and for as many as [`MAX_OUTLINE_COMPARISONS`]
/// steps have when there are fewer. Past them, two such subpaths aren't the same.
fn max_anchor_pairs(steps: usize) -> usize {
    steps.max(MAX_OUTLINE_COMPARISONS).saturating_mul(MAX_MARK_ANCHORS * MAX_MARK_ANCHORS)
}

/// Do two paths or compound paths draw one outline: the same subpaths ([`same_subpath`]), in any order,
/// filled or clipped by one rule ([`area_rule`]) where the rule can tell? It can't for one convex
/// subpath ([`is_convex`]). Every anchor is compared, however many there are. Subpaths of no extent
/// don't count where one of the two has more subpaths than the other, except those that a stroke draws
/// as dots. Where `marks` depend on where the subpaths start, there are as many in the same order,
/// each run from the same place in the same direction. Where they show where the subpaths end, an open
/// one isn't the same as a closed one. `pairs` is how many more pairs of anchors the check may go
/// through.
fn same_shape(a: &Node, b: &Node, marks: Marks, pairs: &Cell<usize>) -> bool {
    let Marks { dots, starts, ends } = marks;
    let rule = area_rule(a);
    let [mut s, mut t] = [a, b].map(|n| {
        let mut subpaths = vec![];
        subpaths_in(n, &mut subpaths);
        subpaths
    });
    if s.len() != t.len() && !starts {
        let counts = |s: &&SubPath| {
            let first = s.anchors.first().map(|a| a.p);
            // A lone anchor of an open subpath draws nothing under any cap.
            (dots && (s.closed || s.anchors.len() > 1))
                || s.anchors.iter().any(|a| [a.p, a.h_in, a.h_out].iter().any(|p| first.is_some_and(|f| (*p - f).hypot() > SAME_PATH)))
        };
        s.retain(counts);
        t.retain(counts);
    }
    if s.len() != t.len() || (rule != area_rule(b) && !matches!(s.as_slice(), [one] if is_convex(one))) {
        return false;
    }
    // Under the nonzero rule, the way one of several subpaths runs beside the others says whether it
    // cuts a hole: all of them may run the other way, or none.
    let ways = rule == Some(FillRule::NonZero) && s.len() > 1;
    let (mut same_way, mut other_way) = (false, false);
    let mut used = vec![false; t.len()];
    // The subpath in the same place of the order is tried first; each other one counts as a pair, and
    // as one more for each anchor that comparing them segment by segment can go through.
    s.iter().enumerate().all(|(i, s)| {
        let others = (0..t.len()).filter(|j| *j != i && !starts);
        let found = std::iter::once(i).chain(others).find(|&j| {
            if (j != i && !spend(pairs, 1)) || used.get(j).copied().unwrap_or(true) {
                return false;
            }
            t.get(j).is_some_and(|t| {
                (j == i || spend(pairs, s.anchors.len().min(t.anchors.len()))) && (!ends || s.closed == t.closed) && same_subpath(s, t, starts, pairs)
            })
        });
        let Some(j) = found else { return false };
        if let Some(used) = used.get_mut(j) {
            *used = true;
        }
        if ways && let Some(t) = t.get(j) {
            // An area under 1 square point says nothing about the way a subpath runs.
            let (x, y) = (s.area(), t.area());
            let known = x.abs().min(y.abs()) > 1.0;
            same_way |= known && (x < 0.0) == (y < 0.0);
            other_way |= known && (x < 0.0) != (y < 0.0);
        }
        !(same_way && other_way)
    })
}

/// Take `n` from `left`; false, with `left` as it was, when it has fewer.
fn spend(left: &Cell<usize>, n: usize) -> bool {
    let Some(rest) = left.get().checked_sub(n) else { return false };
    left.set(rest);
    true
}

/// Is subpath `s`, closed, convex by its anchors and handles: does it turn one way all along, and round
/// once? It then has no part that crosses another.
fn is_convex(s: &SubPath) -> bool {
    let points = (0..s.segment_count()).map(|i| s.segment(i)).flat_map(|c| [c.p0, c.p1, c.p2, c.p3]);
    let mut points: Vec<Point> = points.collect();
    points.dedup_by(|a, b| (*a - *b).hypot() <= SAME_PATH);
    if points.len() > 1 && points.first().zip(points.last()).is_some_and(|(a, b)| (*a - *b).hypot() <= SAME_PATH) {
        points.pop();
    }
    let sides: Vec<kurbo::Vec2> = points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| *b - *a).collect();
    let turns: Vec<f64> = sides.iter().zip(sides.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b).atan2(a.dot(*b))).collect();
    let one_way = turns.iter().all(|t| *t >= -SAME_PATH) || turns.iter().all(|t| *t <= SAME_PATH);
    one_way && (turns.iter().sum::<f64>().abs() - std::f64::consts::TAU).abs() < 0.1
}

/// Do two subpaths draw the same line within twice [`PLACE_TOLERANCE`]: segment by segment, or, where
/// their anchors differ, by their outline ([`same_outline`]) within `pairs`? They may run in either
/// direction and start at any anchor, but with `starts` they run alike ([`same_run`]).
fn same_subpath(a: &SubPath, b: &SubPath, starts: bool, pairs: &Cell<usize>) -> bool {
    let near = |x: Point, y: Point| (x - y).hypot() <= 2.0 * PLACE_TOLERANCE;
    let first = |s: &SubPath| s.anchors.first().map(|a| a.p);
    let alike = a.closed == b.closed
        && a.anchors.len() == b.anchors.len()
        && first(a).zip(first(b)).is_some_and(|(x, y)| near(x, y))
        && (0..a.segment_count()).all(|i| {
            let (x, y) = (a.segment(i), b.segment(i));
            near(x.p0, y.p0) && near(x.p1, y.p1) && near(x.p2, y.p2) && near(x.p3, y.p3)
        });
    alike
        || (spend(pairs, a.anchors.len().saturating_mul(b.anchors.len()))
            && same_outline(&[(Fill::None, a.clone())], &[(Fill::None, b.clone())], 2.0 * PLACE_TOLERANCE)
            && (!starts || same_run(a, b, pairs)))
}

/// Do two subpaths, both closed or both open, start in the same place and run the same way: are they as
/// long, and in the same place, within twice [`PLACE_TOLERANCE`], everywhere the same length along them?
/// How many anchors a straight or curved stretch has doesn't count. Each point of the lines they are
/// compared by ([`run_line`]) takes one from `pairs`, before any is made.
fn same_run(a: &SubPath, b: &SubPath, pairs: &Cell<usize>) -> bool {
    let tolerance = 2.0 * PLACE_TOLERANCE;
    if a.closed != b.closed {
        return false;
    }
    let Some((x, y)) = run_line(a, pairs).and_then(|x| Some((x, run_line(b, pairs)?))) else { return false };
    // A subpath whose points are all in one place has no way to run.
    if x.len() < 2 || y.len() < 2 {
        return x.len() < 2 && y.len() < 2;
    }
    let length = |line: &[(f64, Point)]| line.last().map_or(0.0, |(s, _)| *s);
    // Between the points of both lines how far apart they are is at most what it is at one of them.
    let follows = |line: &[(f64, Point)], other: &[(f64, Point)]| {
        let mut at = 0;
        line.iter().all(|&(s, p)| {
            while other.get(at + 1).is_some_and(|next| next.0 < s) {
                at += 1;
            }
            let Some(&(from, q)) = other.get(at) else { return false };
            let there = other.get(at + 1).map_or(q, |&(to, r)| q.lerp(r, ((s - from) / (to - from).max(1e-12)).clamp(0.0, 1.0)));
            p.distance(there) <= tolerance
        })
    };
    (length(&x) - length(&y)).abs() <= tolerance && follows(&x, &y) && follows(&y, &x)
}

/// How far (pt) a subpath may be from the line through the points it is compared by ([`run_line`]).
const RUN_TOLERANCE: f64 = 0.1;

/// The points of a line that stays within [`RUN_TOLERANCE`] of `s`, each with the length of the line up
/// to it. Points in one place are one. Each takes one from `pairs`, counted before any is made: `None`,
/// making none, when fewer are left, and for a subpath with coordinates that aren't numbers.
fn run_line(s: &SubPath, pairs: &Cell<usize>) -> Option<Vec<(f64, Point)>> {
    // The chords of a curve cut into `n` equal parts are at most 0.75 / n² times its bend from it, where
    // the bend is the longer second difference of its four points.
    let parts = |i: usize| {
        let c = s.segment(i);
        let bend = |p: Point, q: Point, r: Point| ((p - q) + (r - q)).hypot();
        let bend = if s.segment_is_line(i) { 0.0 } else { bend(c.p0, c.p1, c.p2).max(bend(c.p1, c.p2, c.p3)) };
        (0.75 * bend / RUN_TOLERANCE).sqrt().ceil().max(1.0) as usize
    };
    if !spend(pairs, (0..s.segment_count()).map(|i| parts(i).saturating_add(1)).fold(0, usize::saturating_add)) {
        return None;
    }
    let mut line: Vec<(f64, Point)> = vec![];
    for i in 0..s.segment_count() {
        let (c, n) = (s.segment(i), parts(i));
        for k in 0..=n {
            #[cfg(test)]
            RUN_POINTS.with(|c| c.set(c.get() + 1));
            let p = Some(c.eval(k as f64 / n as f64)).filter(|p| p.is_finite())?;
            match line.last() {
                None => line.push((0.0, p)),
                Some(&(at, q)) if q.distance(p) > 1e-9 => line.push((at + q.distance(p), p)),
                Some(_) => {}
            }
        }
    }
    Some(line)
}

/// Do two objects of one kind that aren't paths or type show the same, turned and scaled alike: one image
/// in the same color ([`same_colorize`]), one symbol with the same changes to its art
/// ([`same_overrides`]), one page of a placed file or one gradient mesh ([`same_mesh`])? Paths and type
/// are compared by themselves ([`same_shape`], [`same_type`]). Any other object, whose drawing isn't
/// compared, is the same as no other.
fn same_shown(a: &Node, b: &Node) -> bool {
    let near = |x: Point, y: Point| (x - y).hypot() <= 2.0 * PLACE_TOLERANCE;
    // The corners of a box this wide and high, under two matrices.
    let corners = |(w, h): (f64, f64), x: kurbo::Affine, y: kurbo::Affine| {
        [Point::ZERO, Point::new(w, 0.0), Point::new(0.0, h)].into_iter().all(|p| near(x * p, y * p))
    };
    match (&a.kind, &b.kind) {
        (NodeKind::Image(x), NodeKind::Image(y)) => {
            // An image's key names its pixels, and a linked one's its file too.
            x.key == y.key
                && (x.width, x.height) == (y.width, y.height)
                && corners((f64::from(x.width), f64::from(x.height)), x.xf, y.xf)
                && same_colorize(a, b)
        }
        (NodeKind::SymbolInstance { symbol: s, xf: x }, NodeKind::SymbolInstance { symbol: t, xf: y }) => {
            s == t && x.as_coeffs().iter().zip(y.as_coeffs()).take(4).all(|(x, y)| (x - y).abs() <= TURN_TOLERANCE) && same_overrides(a, b)
        }
        (NodeKind::PlacedDocument(x), NodeKind::PlacedDocument(y)) => {
            (&x.key, x.link.page, x.bounding, x.page_box) == (&y.key, y.link.page, y.bounding, y.page_box)
                && near(Point::new(x.width, x.height), Point::new(y.width, y.height))
                && corners((x.width, x.height), x.xf, y.xf)
        }
        (NodeKind::Mesh(x), NodeKind::Mesh(y)) => same_mesh(x, y),
        _ => (is_shape(a) && is_shape(b)) || matches!((&a.kind, &b.kind), (NodeKind::Text(_), NodeKind::Text(_))),
    }
}

/// Are two images colorized alike: neither, or both in the same solid color ([`same_fill`]),
/// overprinting and with clear white pixels alike?
fn same_colorize(a: &Node, b: &Node) -> bool {
    let color = |n: &Node| n.extras().colorize.as_deref().map_or(Fill::None, paint);
    same_fill(color(a), color(b))
        && a.colorize_overprints() == b.colorize_overprints()
        && a.colorize_opaque() == b.colorize_opaque()
        && a.colorize_clear_on_screen() == b.colorize_clear_on_screen()
}

/// Do two symbol instances change the same objects of their symbol's art alike, one after the other: to
/// the same solid colors or no paint ([`same_fill`]), opacity and blending mode?
fn same_overrides(a: &Node, b: &Node) -> bool {
    let painted = |x: Option<&Paint>, y: Option<&Paint>| match (x, y) {
        (Some(x), Some(y)) => same_fill(paint(x), paint(y)),
        (x, y) => x.is_none() && y.is_none(),
    };
    let faded = |x: Option<f32>, y: Option<f32>| match (x, y) {
        (Some(x), Some(y)) => (x - y).abs() <= OPACITY_TOLERANCE,
        (x, y) => x.is_none() && y.is_none(),
    };
    let (a, b) = (&a.extras().symbol_overrides, &b.extras().symbol_overrides);
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.path == y.path
                && painted(x.fill.as_ref(), y.fill.as_ref())
                && painted(x.stroke.as_ref(), y.stroke.as_ref())
                && faded(x.opacity, y.opacity)
                && x.blend == y.blend
        })
}

/// Are two gradient meshes the same: as many rows and columns, with each point and the ends of its
/// handles in the same place, within twice [`PLACE_TOLERANCE`], in the same color and opacity?
fn same_mesh(a: &GradientMesh, b: &GradientMesh) -> bool {
    let near = |x: Point, y: Point| (x - y).hypot() <= 2.0 * PLACE_TOLERANCE;
    (a.rows, a.cols, a.points.len()) == (b.rows, b.cols, b.points.len())
        && a.points.iter().zip(&b.points).all(|(x, y)| {
            near(x.p, y.p)
                && x.handles.iter().zip(&y.handles).all(|(h, k)| near(x.p + *h, y.p + *k))
                && same_fill(Fill::Solid(Color::to_rgb(&x.color)), Fill::Solid(Color::to_rgb(&y.color)))
                && (x.opacity - y.opacity).abs() <= OPACITY_TOLERANCE
        })
}

/// Do two objects change how what is in them draws alike: with the same transparency and effects and,
/// when both are groups, clipping, knocking out and painting their members alike? Opacity masks aren't
/// compared: an object with one is the same as no other.
fn same_state(a: &Node, b: &Node) -> bool {
    let clips = |n: &Node| matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. });
    let items = |n: &Node| is_group(n) && n.appearance.items.iter().any(|i| !i.paint().is_none());
    a.visible == b.visible
        && (a.opacity - b.opacity).abs() <= OPACITY_TOLERANCE
        && a.blend == b.blend
        && a.knockout_shape == b.knockout_shape
        && a.appearance.effects == b.appearance.effects
        && a.extras().mask.is_none()
        && b.extras().mask.is_none()
        && clips(a) == clips(b)
        && items(a) == items(b)
        && (!is_group(a)
            || !is_group(b)
            || (a.isolate == b.isolate
                && (a.knockout == Knockout::On) == (b.knockout == Knockout::On)
                && same_items(&a.appearance.items, &b.appearance.items)
                && painted_below(a) == painted_below(b)))
}

/// How many fills and strokes object `n` shows below its contents. Contents without a paint count as
/// others do: color glyphs and inline graphics show without one.
fn painted_below(n: &Node) -> usize {
    n.appearance.split_contents().0.iter().filter(|i| i.visible() && i.opacity() > 0.0 && !i.paint().is_none()).count()
}

/// Are the parts of two steps ([`parts_of`]) as many, each in its place in the page within twice the
/// tolerance, with the same transparency, fills and strokes, as many of them below its contents, those
/// that aren't type of one size, paths of one outline ([`same_shape`], within `pairs`), and other
/// objects that show the same ([`same_shown`])? What type says and how it is set is compared by
/// [`same_type`].
fn same_parts(a: &[Part], b: &[Part], pairs: &Cell<usize>) -> bool {
    let near = |x: Point, y: Point| (x.x - y.x).abs() <= 2.0 * PLACE_TOLERANCE && (x.y - y.y).abs() <= 2.0 * PLACE_TOLERANCE;
    let place = |a: Option<Point>, b: Option<Point>| match (a, b) {
        (Some(x), Some(y)) => near(x, y),
        (x, y) => x.is_none() && y.is_none(),
    };
    // What the strokes and effects of each object that is open, and of those round it, draw of a path: a
    // group's go along the paths in it.
    let mut open: Vec<Marks> = vec![];
    let round = |open: &[Marks]| open.last().copied().unwrap_or_default();
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (Part::Open(x), Part::Open(y)) => {
                open.push(round(&open).with(x));
                same_state(x, y)
            }
            (Part::Shut, Part::Shut) => {
                open.pop();
                true
            }
            (Part::Leaf(x, at, size), Part::Leaf(y, other_at, other_size)) => {
                place(*at, *other_at)
                    && (matches!(x.kind, NodeKind::Text(_)) || near(*size, *other_size))
                    && same_items(&x.appearance.items, &y.appearance.items)
                    // A path has no contents, and the place it can store for them draws nothing.
                    && (is_shape(x) || painted_below(x) == painted_below(y))
                    && same_shown(x, y)
                    && (!is_shape(x) || same_shape(x, y, round(&open).with(x), pairs))
            }
            _ => false,
        })
}

/// Do the lines of two objects of area type, each at the scale it is drawn at across its lines
/// ([`crate::import::ate::scale_across_lines`]), go as far from where
/// their options put them ([`TextObject::lines_lower`])? Each cell has the same number of lines,
/// and its first and last shifts use the ascent of its first laid out line.
fn same_line_shift((a, ka): (&TextObject, f64), (b, kb): (&TextObject, f64)) -> bool {
    let ((a_first, a_last), (b_first, b_last)) = (a.lines_lower(), b.lines_lower());
    if (a_first, a_last, b_first, b_last) == (0.0, 0.0, 0.0, 0.0) {
        return true;
    }
    let db = vectorcraft_text::FontDb::global();
    let [a, b] = [a, b].map(|t| vectorcraft_text::layout(db, t).lines);
    let in_cell = |a: &vectorcraft_text::LineInfo, b: &vectorcraft_text::LineInfo| a.region == b.region;
    a.len() == b.len()
        && a.chunk_by(in_cell).zip(b.chunk_by(in_cell)).all(|(a, b)| {
            let (a_line, b_line) = (&a[0], &b[0]);
            let (a_ascent, b_ascent) = (a_line.ascent * ka, b_line.ascent * kb);
            let near = |x: f64, y: f64| (x * a_ascent - y * b_ascent).abs() <= PLACE_TOLERANCE;
            a.len() == b.len() && in_cell(a_line, b_line) && near(a_first, b_first) && near(a_last, b_last)
        })
}

/// Do the Area Type Options of two text objects, each at the scale its type is drawn at and the scale
/// across its lines, lay lines out alike? A gutter counts where there are columns or rows for it to
/// part, and the measure of the first baseline in horizontal type, as vertical type always has the
/// font's. [`same_line_shift`] tells the line shift.
fn same_area((x, ka, a_across): (&TextObject, f64, f64), (y, kb, b_across): (&TextObject, f64, f64)) -> bool {
    let (a, b) = (&x.area, &y.area);
    let near = |x: f64, y: f64| (x * ka - y * kb).abs() <= TYPE_TOLERANCE;
    a.rows == b.rows
        && a.columns == b.columns
        && (a.columns <= 1 || near(a.gutter, b.gutter))
        && (a.rows <= 1 || near(a.row_gutter.unwrap_or(a.gutter), b.row_gutter.unwrap_or(b.gutter)))
        && near(a.inset, b.inset)
        && a.first_baseline == b.first_baseline
        && ((x.vertical && y.vertical) || a.measure() == b.measure())
        && (a.first_baseline_min * a_across - b.first_baseline_min * b_across).abs() <= PLACE_TOLERANCE
        && a.vertical_align == b.vertical_align
        && a.flow == b.flow
        && a.fit == b.fit
        && a.word_gap == b.word_gap
        && near(a.line_gap, b.line_gap)
}

/// Are two paths, each under its matrix, one path moved, each point of the one within
/// [`PLACE_TOLERANCE`] of its place in the other, measured from their first points?
fn same_path((p, a): (&PathData, kurbo::Affine), (q, b): (&PathData, kurbo::Affine)) -> bool {
    let first = |p: &PathData| p.subpaths.first().and_then(|s| s.anchors.first()).map(|a| a.p);
    let (Some(p0), Some(q0)) = (first(p), first(q)) else { return p.subpaths.is_empty() && q.subpaths.is_empty() };
    let (p0, q0) = (a * p0, b * q0);
    let near = |x: Point, y: Point| ((a * x - p0) - (b * y - q0)).hypot() <= PLACE_TOLERANCE;
    p.subpaths.len() == q.subpaths.len()
        && p.subpaths.iter().zip(&q.subpaths).all(|(s, t)| {
            s.closed == t.closed
                && s.anchors.len() == t.anchors.len()
                && s.anchors.iter().zip(&t.anchors).all(|(x, y)| near(x.p, y.p) && near(x.h_in, y.h_in) && near(x.h_out, y.h_out))
        })
}

/// Do two character styles, each at the scale its type is drawn at, set the same characters in the
/// same font, size, place and paint, with the same glyphs and line breaks?
fn same_char_style((a, ka): (&CharStyle, f64), (b, kb): (&CharStyle, f64)) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= TYPE_TOLERANCE;
    // Type without a language is in English: USA.
    fn language(s: &CharStyle) -> &str {
        s.language.as_deref().unwrap_or("en-US")
    }
    a.font_family == b.font_family
        && a.font_style == b.font_style
        && a.font_version == b.font_version
        && a.font_axes == b.font_axes
        && a.features == b.features
        && a.glyph_alternate == b.glyph_alternate
        && a.glyph_form == b.glyph_form
        && a.font_height_reference == b.font_height_reference
        && a.proportional_metrics == b.proportional_metrics
        && language(a) == language(b)
        && a.no_break == b.no_break
        && a.char_align == b.char_align
        && a.char_direction == b.char_direction
        && a.kashidas == b.kashidas
        && a.digits == b.digits
        && near(a.diacritic_horizontal, b.diacritic_horizontal)
        && near(a.diacritic_vertical, b.diacritic_vertical)
        && near(a.tsume, b.tsume)
        && near(a.kerning_before, b.kerning_before)
        && same_warichu((a, ka), (b, kb))
        && a.overprint_fill == b.overprint_fill
        && near(a.size * ka, b.size * kb)
        && near(a.effective_leading() * ka, b.effective_leading() * kb)
        && near(a.baseline_shift * ka, b.baseline_shift * kb)
        && near(a.tracking, b.tracking)
        && near(a.h_scale, b.h_scale)
        && near(a.v_scale, b.v_scale)
        && near(a.rotation, b.rotation)
        && near(a.aki_left, b.aki_left)
        && near(a.aki_right, b.aki_right)
        && a.tate_chu_yoko == b.tate_chu_yoko
        && (!a.tate_chu_yoko || (near(a.tcy_up_down * ka, b.tcy_up_down * kb) && near(a.tcy_left_right * ka, b.tcy_left_right * kb)))
        && a.standard_vertical_roman == b.standard_vertical_roman
        && a.kerning == b.kerning
        && a.optical_kerning == b.optical_kerning
        && a.underline == b.underline
        && a.strikethrough == b.strikethrough
        && a.small_caps == b.small_caps
        && a.all_caps == b.all_caps
        && a.position == b.position
        && same_fill(paint(&a.fill), paint(&b.fill))
        && a.has_stroke() == b.has_stroke()
        && (!a.has_stroke()
            || (same_fill(paint(&a.stroke), paint(&b.stroke))
                && near(a.stroke_width * ka, b.stroke_width * kb)
                && a.stroke_align == b.stroke_align
                && a.stroke_cap == b.stroke_cap
                && a.stroke_join == b.stroke_join
                && near(a.stroke_miter_limit, b.stroke_miter_limit)
                && a.overprint_stroke == b.overprint_stroke
                && same_dashes((a.stroke_dash.as_ref(), ka), (b.stroke_dash.as_ref(), kb))))
}

/// Do two character styles, each at the scale its type is drawn at, both set warichu the same way,
/// or neither of them any?
fn same_warichu((a, ka): (&CharStyle, f64), (b, kb): (&CharStyle, f64)) -> bool {
    a.warichu == b.warichu
        && (!a.warichu
            || (a.warichu_lines == b.warichu_lines
                && (a.warichu_gap * ka - b.warichu_gap * kb).abs() <= TYPE_TOLERANCE
                && (a.warichu_scale - b.warichu_scale).abs() <= TYPE_TOLERANCE
                && a.warichu_align == b.warichu_align
                && a.warichu_chars_before == b.warichu_chars_before
                && a.warichu_chars_after == b.warichu_chars_after))
}

/// Are two strokes, each at the scale it is drawn at, dashed alike?
fn same_dashes((a, ka): (Option<&Dash>, f64), (b, kb): (Option<&Dash>, f64)) -> bool {
    let near = |x: f64, y: f64| (x * ka - y * kb).abs() <= TYPE_TOLERANCE;
    match (a, b) {
        (Some(a), Some(b)) => {
            a.pattern.len() == b.pattern.len()
                && a.pattern.iter().zip(&b.pattern).all(|(x, y)| near(*x, *y))
                && near(a.offset, b.offset)
                && a.align_corners == b.align_corners
        }
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// How the check compares an object's turn.
enum Outline {
    /// By its outline: every subpath of more than one anchor of its paths, in any order, each with
    /// its path's fill, so that a turn that trades the places of paths painted differently doesn't
    /// pass.
    Paths(Vec<(Fill, SubPath)>),
    /// By its size alone: it holds art whose drawing isn't its members (a blend, an envelope, a
    /// repeat), art past eight levels down, more than [`MAX_MARK_ANCHORS`] anchors or no subpath to
    /// compare.
    Size,
}

/// How the check compares `n`'s turn (the members of its groups and compound paths looked through,
/// at most eight levels down; a compound path's members take its fill).
fn outline(n: &Node) -> Outline {
    /// What the walk found.
    #[derive(Default)]
    struct Walk {
        subpaths: Vec<(Fill, SubPath)>,
        anchors: usize,
        /// Art compared by the size alone, or too many anchors.
        size_only: bool,
    }
    fn add(n: &Node, depth: usize, painted: Option<Fill>, w: &mut Walk) {
        if w.size_only {
            return;
        }
        match &n.kind {
            NodeKind::Path { path, .. } => {
                let f = painted.unwrap_or_else(|| fill(n));
                // A subpath of one anchor has no segment to compare with.
                for s in path.subpaths.iter().filter(|s| s.anchors.len() > 1) {
                    w.anchors = w.anchors.saturating_add(s.anchors.len());
                    if w.anchors > MAX_MARK_ANCHORS {
                        w.size_only = true;
                        return;
                    }
                    w.subpaths.push((f, s.clone()));
                }
            }
            NodeKind::Group { children, .. } if depth < 8 => {
                for c in children {
                    add(c, depth + 1, painted, w);
                }
            }
            NodeKind::Compound { children, .. } if depth < 8 => {
                let f = painted.unwrap_or_else(|| fill(n));
                for c in children {
                    add(c, depth + 1, Some(f), w);
                }
            }
            // Type is compared by its characters ([`same_type`]).
            NodeKind::Text(_) => {}
            _ => w.size_only = true,
        }
    }
    let mut w = Walk::default();
    add(n, 0, None, &mut w);
    if w.size_only || w.subpaths.is_empty() { Outline::Size } else { Outline::Paths(w.subpaths) }
}

/// Do two outlines ([`Outline::Paths`]) draw the same lines in the same fills: each anchor of one,
/// and the points a quarter, half and three quarters along each of its segments (which show how a
/// curved side bends), within `tolerance` of the other's subpaths of a fill that matches its own?
/// Where a path starts, how many anchors it has on a straight or curved stretch, and the order of
/// the paths don't count.
fn same_outline(a: &[(Fill, SubPath)], b: &[(Fill, SubPath)], tolerance: f64) -> bool {
    let on = |from: &[(Fill, SubPath)], to: &[(Fill, SubPath)]| {
        from.iter().all(|(f, s)| {
            // Gradients and patterns are compared with each other by their outline alone.
            let varied = |f: &Fill| matches!(f, Fill::Gradient(_) | Fill::Other);
            let to = PathData::new(to.iter().filter(|(g, _)| same_fill(*f, *g) || (varied(f) && varied(g))).map(|(_, t)| t.clone()).collect());
            let near = |p: Point| to.nearest(p).is_some_and(|(.., d)| d <= tolerance);
            s.anchors.iter().all(|p| near(p.p))
                && (0..s.segment_count()).all(|i| {
                    let c = s.segment(i);
                    [0.25, 0.5, 0.75].into_iter().all(|t| near(c.eval(t)))
                })
        })
    };
    on(a, b) && on(b, a)
}

/// An object's fill, as far as the check compares it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fill {
    /// No fill.
    None,
    /// A solid colour, as RGB.
    Solid([f32; 3]),
    /// A linear, radial, conic or diamond gradient of a path or compound path, as the RGB color and
    /// opacity it has at each of [`GRADIENT_PLACES`].
    Gradient([[f32; 4]; GRADIENT_PLACES.len()]),
    /// A fill this can't compare (another gradient, a pattern): the blend isn't made live.
    Other,
}

/// Where the gradient fills of two objects are compared, as fractions of the width and height of
/// each one's bounds. They lie unevenly, so that turning or reflecting a gradient changes its colors
/// at some of them.
const GRADIENT_PLACES: [(f64, f64); 9] =
    [(0.07, 0.11), (0.46, 0.05), (0.91, 0.17), (0.13, 0.58), (0.53, 0.47), (0.86, 0.62), (0.04, 0.93), (0.39, 0.84), (0.95, 0.97)];

/// The paint of an object's first fill.
fn first_fill(n: &Node) -> Option<&Paint> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Fill(f) => Some(&f.paint),
        _ => None,
    })
}

/// An object's first fill.
fn fill(n: &Node) -> Fill {
    match first_fill(n) {
        None => Fill::None,
        Some(Paint::Gradient(g)) if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) => gradient_fill(g, n).unwrap_or(Fill::Other),
        Some(p) => paint(p),
    }
}

/// The gradient fill `g` of path or compound path `n` as the check compares it. `None` for a freeform
/// or contour gradient, one without stops and that of an object without bounds.
fn gradient_fill(g: &GradientPaint, n: &Node) -> Option<Fill> {
    let bounds = n.geometric_bounds()?;
    let places = GRADIENT_PLACES.map(|(x, y)| Point::new(bounds.x0 + bounds.width() * x, bounds.y0 + bounds.height() * y));
    let mut colors = [[0.0; 4]; GRADIENT_PLACES.len()];
    for (at, (color, opacity)) in colors.iter_mut().zip(g.colors_at(bounds, &places)?) {
        let [r, g, b] = color.to_rgb();
        *at = [r, g, b, opacity];
    }
    Some(Fill::Gradient(colors))
}

/// A gradient, and the bounds of the object that it fills.
type PlacedGradient<'a> = (&'a GradientPaint, craft_geom::Rect);

/// The gradient that [`gradient_fill`] compares of path or compound path `n`, with the bounds of `n`.
fn compared_gradient(n: &Node) -> Option<PlacedGradient<'_>> {
    #[cfg(test)]
    GRADIENTS_PLACED.set(GRADIENTS_PLACED.get() + 1);
    match first_fill(n) {
        Some(Paint::Gradient(g)) if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) => Some((g, n.geometric_bounds()?)),
        _ => None,
    }
}

/// The most work comparing gradients between their stops ([`same_stretches`]) takes in one check: 1 for
/// each stop looked at, and [`STRETCH_WORK`] for each whose stretches are compared. Past it, a drawn
/// object with a gradient fill matches none.
const MAX_STRETCH_WORK: usize = 8_000_000;
/// The work of finding and comparing the places in the stretches at one stop ([`stretch_places`]).
const STRETCH_WORK: usize = 64;

/// The most times the stops of a gradient that repeats are looked at: one of them can be cut off at
/// each end.
const MAX_RUNS_COMPARED: u8 = 3;

/// Places on an object with `bounds`, as fractions of their width and height, where gradient `g` shows
/// each stretch between two of its stops, before the first and after the last: a quarter and three
/// quarters along it. A stretch that the bounds don't show has none.
fn stretch_places(g: &GradientPaint, bounds: craft_geom::Rect) -> Vec<(f64, f64)> {
    let (gradient, geom) = (&g.gradient, g.resolve(bounds));
    let at = |place| geom.param_at(gradient.kind, place_in(bounds, place));
    let between = |(ax, ay): (f64, f64), (bx, by): (f64, f64), t: f64| (ax + (bx - ax) * t, ay + (by - ay) * t);
    // A way round the edge and through the least and the greatest parameter passes all that the bounds
    // show, but for some of a conic gradient's where the turn starts over.
    let sides = [((0.0, 0.0), (1.0, 0.0)), ((1.0, 0.0), (1.0, 1.0)), ((1.0, 1.0), (0.0, 1.0)), ((0.0, 1.0), (0.0, 0.0))];
    let mut way: Vec<(f64, f64)> = sides.into_iter().flat_map(|(a, b)| (0..8).map(move |i| between(a, b, f64::from(i) / 8.0))).collect();
    let within = |v: f64, from: f64, size: f64| if size > 0.0 { ((v - from) / size).clamp(0.0, 1.0) } else { 0.5 };
    let start = (within(geom.start.x, bounds.x0, bounds.width()), within(geom.start.y, bounds.y0, bounds.height()));
    let ends = way.iter().copied().chain(GRADIENT_PLACES).chain([start]).map(|place| (place, at(place)));
    let ends: Vec<_> = ends.filter(|(_, t)| t.is_finite()).collect();
    let by_param = |a: &&((f64, f64), f64), b: &&((f64, f64), f64)| a.1.total_cmp(&b.1);
    let (Some(&(first, least)), Some(&(last, greatest))) = (ends.iter().min_by(by_param), ends.iter().max_by(by_param)) else { return vec![] };
    way.extend([(0.0, 0.0), first, last]);
    let way: Vec<_> = way.into_iter().map(|place| (place, at(place))).collect();
    let find = |t: f64| {
        way.windows(2).find_map(|pair| {
            let &[(a, from), (b, to)] = pair else { return None };
            if !(from.min(to)..=from.max(to)).contains(&t) {
                return None;
            }
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..40 {
                let middle = (low + high) / 2.0;
                if (at(between(a, b, middle)) <= t) == (from <= to) { low = middle } else { high = middle }
            }
            let place = between(a, b, low);
            ((at(place) - t).abs() <= 1e-6).then_some(place)
        })
    };
    let mut offsets: Vec<f64> = gradient.stops.iter().map(|s| f64::from(s.offset)).filter(|o| o.is_finite()).chain([0.0, 1.0]).collect();
    offsets.sort_by(f64::total_cmp);
    let stretches = offsets.windows(2).filter_map(|w| match *w {
        [a, b] if a < b => Some((a, b - a)),
        _ => None,
    });
    let (spread, times) = gradient.painted_spread();
    let times = f64::from(times);
    let runs: Vec<f64> = match spread {
        GradientSpread::Pad => vec![0.0],
        _ => (0..MAX_RUNS_COMPARED).map(|i| (least * times).floor() + f64::from(i)).filter(|run| *run <= greatest * times).collect(),
    };
    let mut places = vec![];
    for (from, length) in stretches {
        places.extend(runs.iter().flat_map(|run| {
            // Every other run of a reflected gradient is mirrored.
            let mirrored = spread == GradientSpread::Reflect && run.rem_euclid(2.0) >= 1.0;
            let from = if mirrored { 1.0 - from - length } else { from };
            // Only a part of the stretch may be in the bounds.
            let (from, to) = (((run + from) / times).max(least), ((run + from + length) / times).min(greatest));
            let quarters = (from < to).then(|| [0.25, 0.75].map(|part| find(from + (to - from) * part)));
            // One narrower than an object may be out of place isn't compared.
            let wide = |a, b| 2.0 * (place_in(bounds, b) - place_in(bounds, a)).hypot() >= PLACE_TOLERANCE;
            let quarters = quarters.filter(|q| !matches!(*q, [Some(a), Some(b)] if !wide(a, b)));
            quarters.into_iter().flatten().flatten()
        }));
    }
    places
}

/// Do gradients `a` and `b` have the same stops, mixed and repeated alike, and run alike over the bounds
/// that each comes with? [`same_stretches`] doesn't look at the places in them then.
fn same_ramp((a, of): PlacedGradient<'_>, (b, on): PlacedGradient<'_>) -> bool {
    /// How far apart two offsets, midpoints or parameters may be.
    const NEAR: f64 = 1e-5;
    let near = |x: f32, y: f32| f64::from((x - y).abs()) <= NEAR;
    let (g, h) = (&a.gradient, &b.gradient);
    let stops = || {
        g.stops.iter().zip(&h.stops).all(|(s, t)| {
            near(s.offset, t.offset)
                && near(s.midpoint, t.midpoint)
                && (s.opacity - t.opacity).abs() <= COLOR_TOLERANCE
                && same_fill(Fill::Solid(s.color.to_rgb()), Fill::Solid(t.color.to_rgb()))
        })
    };
    let (from, to) = (a.resolve(of), b.resolve(on));
    let alike = |place| (from.param_at(g.kind, place_in(of, place)) - to.param_at(h.kind, place_in(on, place))).abs() <= NEAR;
    (g.kind, g.method, g.midpoints, g.painted_spread()) == (h.kind, h.method, h.midpoints, h.painted_spread())
        && g.stops.len() == h.stops.len()
        && GRADIENT_PLACES.into_iter().all(alike)
        && stops()
}

/// The point at `(x, y)` in `bounds`, as fractions of their width and height.
fn place_in(bounds: craft_geom::Rect, (x, y): (f64, f64)) -> Point {
    Point::new(bounds.x0 + bounds.width() * x, bounds.y0 + bounds.height() * y)
}

/// Do the gradient fills of two objects ([`compared_gradient`]) show the same colors and opacities
/// between their stops too, where [`GRADIENT_PLACES`] can miss a narrow band: at each of the
/// [`stretch_places`] of one, does the other have its color there or within [`PLACE_TOLERANCE`]? The
/// work is taken from `left` before it is done: `false` once that runs out. Objects without such a fill
/// match.
fn same_stretches(a: Option<PlacedGradient<'_>>, b: Option<PlacedGradient<'_>>, left: &Cell<usize>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return true };
    let stops = a.0.gradient.stops.len().saturating_add(b.0.gradient.stops.len());
    if !spend(left, stops) {
        return false;
    }
    if same_ramp(a, b) {
        return true;
    }
    if !spend(left, stops.saturating_mul(STRETCH_WORK)) {
        return false;
    }
    let around = [0.0, 0.5, -0.5, 1.0, -1.0].map(|part| part * PLACE_TOLERANCE);
    let across = around.into_iter().map(|x| kurbo::Vec2::new(x, 0.0));
    let near: Vec<kurbo::Vec2> = across.chain(around.into_iter().skip(1).map(|y| kurbo::Vec2::new(0.0, y))).collect();
    [(a, b), (b, a)].into_iter().all(|((g, bounds), (other, others))| {
        let places = stretch_places(g, bounds);
        let points: Vec<Point> = places.iter().map(|place| place_in(bounds, *place)).collect();
        let moved: Vec<Point> = places.iter().flat_map(|place| near.iter().map(|by| place_in(others, *place) + *by)).collect();
        let (Some(colors), Some(there)) = (g.colors_at(bounds, &points), other.colors_at(others, &moved)) else { return false };
        // Each channel between its least and greatest nearby, as a steep ramp has any color between them there.
        let channels = |(color, opacity): &(Color, f32)| {
            let [r, g, b] = color.to_rgb();
            [r, g, b, *opacity]
        };
        colors.iter().zip(there.chunks(near.len())).all(|(color, there)| {
            let there: Vec<[f32; 4]> = there.iter().map(channels).collect();
            channels(color).into_iter().enumerate().all(|(i, value)| {
                let nearby = || there.iter().filter_map(|c| c.get(i).copied());
                let (least, most) = (nearby().fold(f32::INFINITY, f32::min), nearby().fold(f32::NEG_INFINITY, f32::max));
                (least - COLOR_TOLERANCE..=most + COLOR_TOLERANCE).contains(&value)
            })
        })
    })
}

/// Paint `p` as the check compares it, whatever it is on: a gradient isn't compared.
fn paint(p: &Paint) -> Fill {
    match p {
        Paint::None => Fill::None,
        Paint::Solid { color, .. } => Fill::Solid(Color::to_rgb(color)),
        _ => Fill::Other,
    }
}

/// Do two fills match: both none, solid colours within the tolerance, or gradients whose colors and
/// opacities are within it at each of [`GRADIENT_PLACES`]?
fn same_fill(a: Fill, b: Fill) -> bool {
    match (a, b) {
        (Fill::None, Fill::None) => true,
        (Fill::Gradient(a), Fill::Gradient(b)) => a.as_flattened().iter().zip(b.as_flattened()).all(|(x, y)| (x - y).abs() <= COLOR_TOLERANCE),
        (Fill::Solid(a), Fill::Solid(b)) => a.iter().zip(b).all(|(x, y)| (x - y).abs() <= COLOR_TOLERANCE),
        _ => false,
    }
}

/// How far the objects `laid` are from the drawn ones (`drawn`: their centres and fills): the
/// farthest, each drawn object matched to a laid one of its own within the tolerance (each laid
/// one matches one drawn one: the nearest still free; through a grid of cells the tolerance wide,
/// so each finds its neighbours without looking at them all), when they are as many and each
/// matches in place and fill (between the stops of a gradient too: [`same_stretches`]), and with `turned` also in width and height and, for at most
/// [`MAX_OUTLINE_CHECKS`] drawn objects spread from the first to the last, in the outline of its
/// paths (each within twice the tolerance), which turning an object changes, and where one of the drawn
/// objects holds type, in the place and drawing of each part ([`same_parts`]) and in the order of those
/// that overlap ([`keeps_order`]); else `None` (also when
/// that matching leaves one out, and when it would take more than [`MAX_OUTLINE_COMPARISONS`]
/// outline comparisons).
fn how_far(laid: &[Node], drawn: &[Drawn], turned: bool) -> Option<f64> {
    if laid.len() != drawn.len() {
        return None;
    }
    let cell = |p: Point| ((p.x / PLACE_TOLERANCE).floor() as i64, (p.y / PLACE_TOLERANCE).floor() as i64);
    let laid: Vec<Drawn> = laid.iter().map(drawn_as).collect::<Option<_>>()?;
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::with_capacity(laid.len());
    for (i, l) in laid.iter().enumerate() {
        grid.entry(cell(l.centre)).or_default().push(i);
    }
    let close = |a: Point, b: Point| (a.x - b.x).abs() <= 2.0 * PLACE_TOLERANCE && (a.y - b.y).abs() <= 2.0 * PLACE_TOLERANCE;
    // The drawn objects whose outlines are compared: all of them, or as many as the limit allows,
    // spread evenly so that the first and the last are among them.
    let mut compare_outline = vec![drawn.len() <= MAX_OUTLINE_CHECKS; drawn.len()];
    if drawn.len() > MAX_OUTLINE_CHECKS {
        for j in 0..MAX_OUTLINE_CHECKS {
            if let Some(c) = compare_outline.get_mut(j * (drawn.len() - 1) / (MAX_OUTLINE_CHECKS - 1)) {
                *c = true;
            }
        }
    }
    let outlines_compared = std::cell::Cell::new(0usize);
    let same_turn = |l: &Drawn, d: &Drawn, compare: bool| {
        if !turned {
            return true;
        }
        if !close(l.size, d.size) || !compare {
            return close(l.size, d.size);
        }
        // An outline that isn't compared doesn't count as the same.
        if outlines_compared.get() >= MAX_OUTLINE_COMPARISONS {
            return false;
        }
        outlines_compared.set(outlines_compared.get() + 1);
        match (outline(l.node), outline(d.node)) {
            (Outline::Paths(a), Outline::Paths(b)) => same_outline(&a, &b, 2.0 * PLACE_TOLERANCE),
            // Live art against its drawing, too many anchors, or no paths: compared by the size
            // alone.
            _ => true,
        }
    };
    let type_compared = std::cell::Cell::new(0usize);
    let same_types = |l: &Drawn, d: &Drawn| {
        if d.texts.is_empty() {
            return true;
        }
        type_compared.set(type_compared.get().saturating_add(l.type_work).saturating_add(d.type_work));
        type_compared.get() <= MAX_TYPE_COMPARED && l.texts.iter().zip(&d.texts).all(|(a, b)| same_type(a, b, turned))
    };
    // A live blend of type takes the place of its drawn steps after the layers are compared with the
    // page, so all that its steps draw is compared here, in the steps without type too.
    let by_parts = turned && drawn.iter().any(|d| !d.texts.is_empty());
    let (laid_parts, drawn_parts) = if by_parts { (parts_of_each(&laid), parts_of_each(drawn)) } else { (vec![], vec![]) };
    let anchor_pairs = Cell::new(max_anchor_pairs(drawn.len()));
    let same_drawing = |i: usize, k: usize| {
        if !by_parts {
            return true;
        }
        let (Some((l, l_work)), Some((d, d_work))) = (laid_parts.get(i), drawn_parts.get(k)) else { return false };
        type_compared.set(type_compared.get().saturating_add(*l_work).saturating_add(*d_work));
        type_compared.get() <= MAX_TYPE_COMPARED && same_parts(l, d, &anchor_pairs)
    };
    let stretches_left = Cell::new(MAX_STRETCH_WORK);
    let mut used = vec![false; laid.len()];
    // The laid object that each drawn one matches.
    let mut order = Vec::with_capacity(drawn.len());
    let mut worst: f64 = 0.0;
    for (k, d) in drawn.iter().enumerate() {
        let (c, f) = (d.centre, d.fill);
        let compare = compare_outline.get(k).copied().unwrap_or(false);
        let (cx, cy) = cell(c);
        // Coordinates far out saturate the cells: the neighbours' keys saturate too.
        let candidates = (-1i64..=1)
            .flat_map(|dx| (-1i64..=1).map(move |dy| (cx.saturating_add(dx), cy.saturating_add(dy))))
            .filter_map(|k| grid.get(&k))
            .flatten()
            .filter(|&&i| !used.get(i).copied().unwrap_or(true))
            .filter_map(|&i| laid.get(i).map(|l| (i, l)))
            .filter(|(_, l)| {
                #[cfg(any(test, feature = "work-count"))]
                BLEND_WORK.with(|w| w.set((w.get().0, w.get().1.saturating_add(1))));
                (l.centre - c).hypot() <= PLACE_TOLERANCE
                    && same_fill(l.fill, f)
                    && l.texts.len() == d.texts.len()
                    && same_stretches(l.gradient, d.gradient, &stretches_left)
            });
        let (i, near) = if (turned && compare) || by_parts || !d.texts.is_empty() {
            // Outlines and type are tried nearest first, so that steps crowded in one place don't
            // spend the comparisons on candidates farther off. Where the order counts, the one in the
            // same place of it comes first, so that steps alike and that close don't change places.
            let mut nearest: Vec<(usize, f64)> =
                candidates.filter(|(_, l)| !turned || close(l.size, d.size)).map(|(i, l)| (i, (l.centre - c).hypot())).collect();
            let elsewhere = |i: usize| by_parts && i != k;
            nearest.sort_by(|a, b| elsewhere(a.0).cmp(&elsewhere(b.0)).then(a.1.total_cmp(&b.1)));
            nearest.into_iter().find(|(i, _)| laid.get(*i).is_some_and(|l| same_types(l, d) && same_drawing(*i, k) && same_turn(l, d, compare)))?
        } else {
            candidates.filter(|(_, l)| same_turn(l, d, false)).map(|(i, l)| (i, (l.centre - c).hypot())).min_by(|a, b| a.1.total_cmp(&b.1))?
        };
        if let Some(u) = used.get_mut(i) {
            *u = true;
        }
        order.push(i);
        worst = worst.max(near);
    }
    (!by_parts || keeps_order(&laid, &order, &anchor_pairs)).then_some(worst)
}

/// Are the objects `laid` that overlap painted in the order of their numbers in `order`? Each pair
/// painted the other way takes one from `pairs`; past them, the order isn't kept. An object that holds
/// a symbol instance counts as over every other: the symbol's art isn't at hand to measure.
fn keeps_order(laid: &[Drawn], order: &[usize], pairs: &Cell<usize>) -> bool {
    if order.is_sorted() {
        return true;
    }
    let bounds = |n: &Node| {
        let mut instances = false;
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| instances |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
        if instances { None } else { n.visual_bounds() }
    };
    let placed: Vec<(usize, Option<craft_geom::Rect>)> = order.iter().map(|&i| (i, laid.get(i).and_then(|l| bounds(l.node)))).collect();
    let apart = |a: Option<craft_geom::Rect>, b: Option<craft_geom::Rect>| {
        a.zip(b).is_some_and(|(a, b)| a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0)
    };
    placed.iter().enumerate().all(|(n, &(i, a))| placed.iter().skip(n + 1).all(|&(j, b)| i < j || (spend(pairs, 1) && apart(a, b))))
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::MeshPoint;

    use super::*;

    /// Records that aren't one: too short, another magic, an unknown spacing, key counts out of
    /// range or not dividing the rest, ids that aren't letters or digits, and hex digits that
    /// don't pair up. None of them panics.
    #[test]
    fn records_are_checked() {
        let words = |w: &[u32]| w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let magic = u32::from_le_bytes(*b"DCBA");
        let good = words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 'A' as u32, 0, 0, 0, 0, 0, 'B' as u32, 0, 0, 0, 0, 0]);
        assert_eq!(record(&good).map(|r| r.ids), Some(vec!["A".to_string(), "B".to_string()]));
        for bad in [
            vec![],
            b"DCB".to_vec(),
            words(&[0x41424344, 1]),
            words(&[magic, 2, 0, 0, 0, 0, 0, 0, 0, 0, 2, 65, 0, 66, 0]),
            words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 65]),
            words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1000, 65]),
            words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 65, 0, 66]),
            words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0x20, 0, 66, 0]),
            words(&[magic, 1, 0, 0, 0, 0, 0, 0, 0, 0, u32::MAX]),
        ] {
            assert_eq!(record(&bad), None, "{bad:?}");
        }
    }

    /// The spacing at word 1 (0 Smooth Color, 1 Specified Steps, 2 Specified Distance) and, for
    /// Specified Distance, the distance at word 2 as a 32-bit float, read as the decimal it was
    /// typed as. Specified Steps leaves the steps to be counted from the drawn ones, whatever word
    /// 4 holds. An unknown spacing, or a distance that isn't a positive number, isn't read.
    #[test]
    fn records_say_their_spacing() {
        let words = |spacing: u32, distance: f32, steps: u32| {
            let magic = u32::from_le_bytes(*b"DCBA");
            [magic, spacing, distance.to_bits(), 0, steps, 0, 0, 0, 0, 0, 2, 'A' as u32, 0, 0, 0, 0, 0, 'B' as u32, 0, 0, 0, 0, 0]
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let spacing = |b: Vec<u8>| record(&b).map(|r| r.spacing);
        assert_eq!(spacing(words(0, 4.0, 254)), Some(Some(BlendSpacing::SmoothColor)));
        assert_eq!(spacing(words(1, 50.0, 3)), Some(None));
        assert_eq!(spacing(words(1, 0.0, 0)), Some(None));
        assert_eq!(spacing(words(2, 12.5, 7)), Some(Some(BlendSpacing::Distance(12.5))));
        assert_eq!(spacing(words(2, 2.3, 0)), Some(Some(BlendSpacing::Distance(2.3))));
        assert_eq!(spacing(words(2, 0.1, 0)), Some(Some(BlendSpacing::Distance(0.1))));
        assert_eq!(spacing(words(2, 12345.67, 0)), Some(Some(BlendSpacing::Distance(12345.67))));
        for (kind, distance) in [(2, 0.0), (2, -10.0), (2, f32::NAN), (2, f32::INFINITY), (3, 10.0), (u32::MAX, 10.0)] {
            assert_eq!(spacing(words(kind, distance, 7)), None, "spacing {kind}, distance {distance}");
        }
        assert_eq!(hex_bytes(b"4A4"), None);
        assert_eq!(hex_bytes(b"4G"), None);
        assert_eq!(hex_bytes(b"4a4B"), Some(vec![0x4a, 0x4b]));
    }

    /// A distance at another scale is the one a record at that scale holds, and comes back the same
    /// at the first scale; one too small for a 32-bit float is the plain product.
    #[test]
    fn a_distance_is_scaled_as_a_record_holds_it() {
        for (d, tenth) in [(3.0, 0.3), (25.0, 2.5), (0.7, 0.07), (28.346457, 2.8346457)] {
            assert_eq!(scaled_distance(d, 0.1), tenth);
            assert_eq!(scaled_distance(tenth, 10.0), d);
        }
        assert_eq!(scaled_distance(1e-60, 0.1), 1e-60 * 0.1);
        assert_eq!(scaled_distance(0.0, 10.0), 0.0);
    }

    /// Whether a blend makes as many steps at a tenth of its size: Specified Steps always, Smooth
    /// Color where its colors set the count at both sizes (squares 800 pt apart) and not where the
    /// tenth is too short for them (20 pt apart), Specified Distance where the tenth of it is at
    /// least the smallest distance.
    #[test]
    fn steps_are_compared_at_another_scale() {
        let blend = |apart: f64, spacing: BlendSpacing| {
            let key = |id: u64, x: f64, c: Color| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 20.0, 20.0));
                Arc::new(Node::path(NodeId(id), path, vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
            };
            let children = vec![key(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), key(2, apart, Color::rgb(0.0, 0.0, 1.0))];
            NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing, ..BlendSpec::default() }) }
        };
        for (what, apart, spacing, same) in [
            ("steps", 20.0, BlendSpacing::Steps(3), true),
            ("smooth, far", 800.0, BlendSpacing::SmoothColor, true),
            ("smooth, near", 20.0, BlendSpacing::SmoothColor, false),
            ("distance", 20.0, BlendSpacing::Distance(3.0), true),
            ("smallest distance", 4.0, BlendSpacing::Distance(0.05), false),
        ] {
            let kind = blend(apart, spacing);
            assert_eq!(same_steps_scaled(&kind, 0.1), same, "{what}");
            assert!(same_steps_scaled(&kind, 1.0), "{what}");
        }
    }

    /// An edit group without keys takes nothing from the budget.
    #[test]
    fn a_blend_without_keys_takes_nothing_from_the_budget() {
        let edit = Node::new(NodeId(1), NodeKind::Group { children: vec![], clip: false });
        let drawn = Node::new(NodeId(2), NodeKind::Group { children: vec![], clip: false });
        let mut budget = 1;
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        assert!(live_blend(&edit, &drawn, &record, &Roles::new(), &mut budget).is_none());
        assert_eq!(budget, 1);
    }

    /// Two 20 pt keys (`A` at x 0 and `B` at x 100) on a straight spine through their centers,
    /// with three 20 pt steps drawn evenly between them: the blend's edit group, its drawn steps
    /// and the roles naming its parts.
    fn two_keys() -> (Node, Node, Roles) {
        let square = |id: u64, x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 40.0, x + 20.0, 60.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let spine = craft_geom::shapes::line(Point::new(10.0, 50.0), Point::new(110.0, 50.0));
        let spine = Arc::new(Node::path(NodeId(3), spine, Default::default()));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: vec![square(1, 0.0), square(2, 100.0), spine], clip: false });
        let steps = (0..5u32).map(|i| square(20 + u64::from(i), f64::from(i) * 25.0)).collect();
        let drawn = Node::new(NodeId(11), NodeKind::Group { children: steps, clip: false });
        let roles = Roles::from([
            (NodeId(1), ("K".to_string(), Some("A".to_string()))),
            (NodeId(2), ("K".to_string(), Some("B".to_string()))),
            (NodeId(3), ("S".to_string(), None)),
        ]);
        (edit, drawn, roles)
    }

    /// Five drawn squares cost ten once the step count matches, even if a drawn step lacks bounds.
    #[test]
    fn a_blend_of_squares_charges_the_budget_after_its_step_count_matches() {
        let (edit, mut drawn, roles) = two_keys();
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let mut budget = 10;
        assert!(matches!(live_blend(&edit, &drawn, &steps, &roles, &mut budget), Some(NodeKind::Blend { .. })));
        assert_eq!(budget, 0);
        let mut budget = 9;
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none());
        assert_eq!(budget, 9, "a blend past the budget takes nothing");
        let nine = Record { spacing: Some(BlendSpacing::Distance(10.0)), ..steps.clone() };
        let mut budget = 10;
        assert!(live_blend(&edit, &drawn, &nine, &roles, &mut budget).is_none());
        assert_eq!(budget, 10, "a spacing that lays out nine steps where three are drawn takes nothing");
        let children = drawn.children_mut().expect("drawn steps");
        children[2] = Arc::new(Node::path(children[2].id, PathData::default(), Default::default()));
        let before = STEP_PAIRS_PREPARED.get();
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none());
        assert_eq!((budget, STEP_PAIRS_PREPARED.get()), (0, before), "a step without bounds is charged without preparing a pair");
    }

    /// A file can hold the steps between two compound shapes as plain groups of the same members. The
    /// blend still comes in live, and its steps are compound shapes.
    #[test]
    fn plain_groups_drawn_between_compound_shapes_come_in_as_a_live_blend() {
        let black = || vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        // A 20 pt square with a 10 pt square in its middle, which cuts a hole in a compound shape.
        let squares = |id: u64, x: f64, compound: bool| {
            let square = |id: u64, inset: f64| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x + inset, 40.0 + inset, x + 20.0 - inset, 60.0 - inset));
                Node::path(NodeId(id), path, black())
            };
            let mut inner = square(id * 100 + 1, 5.0);
            if compound {
                inner.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Exclude;
            }
            let mut n = Node::group(NodeId(id), vec![Arc::new(square(id * 100, 0.0)), Arc::new(inner)]);
            n.extras_mut().compound_shape = compound;
            n.appearance = black().into();
            Arc::new(n)
        };
        let (mut edit, mut drawn, roles) = two_keys();
        let NodeKind::Group { children, .. } = &mut edit.kind else { panic!("a group") };
        (children[0], children[1]) = (squares(1, 0.0, true), squares(2, 100.0, true));
        let steps = (0..5u32).map(|i| squares(20 + u64::from(i), f64::from(i) * 25.0, i == 0 || i == 4)).collect();
        drawn.kind = NodeKind::Group { children: steps, clip: false };
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let mut budget = MAX_BLEND_OBJECTS;
        let Some(NodeKind::Blend { children: keys, spec }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
        assert_eq!(spec.spacing, BlendSpacing::Steps(3));
        let laid = blend_expand(&keys, &spec);
        assert_eq!(laid.iter().map(Node::is_compound_shape).collect::<Vec<_>>(), [true; 5]);
    }

    /// A 20 pt square at `x`, or a group of as many as `members` there.
    fn square_or_group(id: u64, x: f64, members: Option<u64>) -> Arc<Node> {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 40.0, x + 20.0, 60.0));
        let square = |id: u64| Arc::new(Node::path(NodeId(id), path.clone(), Default::default()));
        members.map_or_else(|| square(id), |n| Arc::new(Node::group(NodeId(id), (1..=n).map(|i| square(id * 1_000 + i)).collect())))
    }

    /// [`two_keys`] with a blend in place of each key, of two squares or groups of squares
    /// ([`square_or_group`]) 60 pt apart with four steps, no spine, and the steps between them drawn
    /// as groups of the inner blends' steps.
    fn two_blend_keys(members: Option<u64>) -> (Node, Node, Roles) {
        let inner = |id: u64, x: f64| {
            let keys = [(0, x), (1, x + 60.0)].map(|(i, x)| square_or_group(id * 100 + i, x, members));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..BlendSpec::default() };
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) }))
        };
        let keys = vec![inner(1, 0.0), inner(2, 200.0)];
        let mut laid = blend_expand(&keys, &BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() });
        laid.iter_mut().for_each(draw_blends);
        let (_, _, mut roles) = two_keys();
        roles.remove(&NodeId(3));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: keys, clip: false });
        let drawn = Node::new(NodeId(11), NodeKind::Group { children: laid.into_iter().map(Arc::new).collect(), clip: false });
        (edit, drawn, roles)
    }

    /// The steps of the blends in each step of a blend count against the budget before any is laid
    /// out: five objects with four steps in each, in two layouts, take 50. With less, the blend isn't
    /// made live: with room for fewer than the ten objects nothing is laid out, with room for fewer than
    /// the 40 inner steps of both layouts only the five objects of each are, and with room for fewer than
    /// the 20 of the first only its five are. No inner step is taken from the budget.
    #[test]
    fn the_steps_of_nested_blends_count_before_they_are_laid_out() {
        let (edit, drawn, roles) = two_blend_keys(None);
        assert_eq!(drawn.children().unwrap().iter().map(|c| c.children().map(Vec::len)).collect::<Vec<_>>(), [Some(6); 5]);
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        for (room, live, left, laid) in [(50, true, 0, 50), (49, false, 39, 10), (29, false, 19, 5), (9, false, 9, 0)] {
            let (mut budget, before) = (room, blend_work().0);
            let made = live_blend(&edit, &drawn, &record, &roles, &mut budget);
            assert_eq!(matches!(made, Some(NodeKind::Blend { .. })), live, "room for {room}");
            assert_eq!((budget, blend_work().0 - before), (left, laid), "room for {room}");
        }
    }

    /// The inner steps of both layouts are counted before any is taken from the budget, also where a
    /// turned step holds more or fewer of them. The key objects are Smooth Color blends of two diamonds
    /// a diagonal apart: one inner step each, and three when they are turned 45 degrees into squares above
    /// each other. The spine's bend turns three of the five objects aligned to the path by that much. From
    /// level key objects, the layout aligned to the page holds five inner steps and the other eleven; from
    /// turned ones, 15 and nine. With room for one fewer, no inner step is laid out or taken from the
    /// budget.
    #[test]
    fn the_inner_steps_of_both_orientations_count_before_any_is_taken() {
        let centers = [Point::new(40.0, 50.0), Point::new(240.0, 150.0)];
        for (degrees, counts, room) in [(0.0_f64, [5, 11], 26), (45.0, [15, 9], 34)] {
            let turn = kurbo::Affine::rotate(degrees.to_radians());
            let inner = |id: u64, at: Point| {
                let keys = [(0, -30.0), (1, 30.0)].map(|(i, by)| {
                    let corners = [(14.0, 0.0), (0.0, 14.0), (-14.0, 0.0), (0.0, -14.0)];
                    let corners = corners.map(|(x, y)| at + (turn * Point::new(by + x, by + y)).to_vec2());
                    let path = PathData::single(SubPath::polyline(&corners, true));
                    Arc::new(Node::path(NodeId(id * 100 + i), path, Default::default()))
                });
                let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() };
                Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) }))
            };
            let keys = vec![inner(1, centers[0]), inner(2, centers[1])];
            let spine = PathData::single(SubPath::polyline(&[centers[0], Point::new(140.0, 50.0), centers[1]], false));
            let laid = |orientation: BlendOrientation| {
                let spec = BlendSpec {
                    spacing: BlendSpacing::Steps(3),
                    orientation,
                    spine: Some(spine.clone()),
                    key_anchors: vec![0, 2],
                    ..BlendSpec::default()
                };
                blend_expand(&keys, &spec)
            };
            let mut steps = laid(BlendOrientation::AlignToPage);
            let counted = [&steps, &laid(BlendOrientation::AlignToPath)].map(|l| nested_cost(l, usize::MAX));
            assert_eq!(counted, counts.map(Some), "{degrees} degrees");
            steps.iter_mut().for_each(draw_blends);
            let drawn = Node::new(NodeId(11), NodeKind::Group { children: steps.into_iter().map(Arc::new).collect(), clip: false });
            let mut parts = keys;
            parts.push(Arc::new(Node::path(NodeId(3), spine, Default::default())));
            let edit = Node::new(NodeId(10), NodeKind::Group { children: parts, clip: false });
            let (_, _, roles) = two_keys();
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            // Ten objects for the two layouts of five, then the inner steps.
            for (room, live, left, laid) in [(room, true, 0, room), (room - 1, false, room - 11, 10)] {
                let what = format!("{degrees} degrees, room for {room}");
                let (mut budget, before) = (room, blend_work().0);
                let made = live_blend(&edit, &drawn, &record, &roles, &mut budget);
                assert_eq!(matches!(made, Some(NodeKind::Blend { .. })), live, "{what}");
                assert_eq!((budget, blend_work().0 - before), (left, laid), "{what}");
            }
        }
    }

    /// A step of a blend in a step counts by what is in it, before it is laid out: between two groups
    /// of 40 squares it takes 4,900 (100 for the group and 120 for each square, in thousandths of an
    /// object). The five objects of two layouts, each a blend of two such groups, take 99, and the 20
    /// inner steps of each layout 98. With room for one object too few for both layouts, or for one, no
    /// inner step is laid out or taken from the budget.
    #[test]
    fn the_steps_of_nested_blends_count_by_what_is_in_them() {
        let (edit, drawn, roles) = two_blend_keys(Some(40));
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        for (room, live, left, laid) in [(295, true, 0, 50), (294, false, 195, 10), (196, false, 97, 5), (98, false, 98, 0)] {
            let (mut budget, before) = (room, blend_work().0);
            let made = live_blend(&edit, &drawn, &record, &roles, &mut budget);
            assert_eq!(matches!(made, Some(NodeKind::Blend { .. })), live, "room for {room}");
            assert_eq!((budget, blend_work().0 - before), (left, laid), "room for {room}");
        }
    }

    /// The steps of the blends in an object count as at least as much as they hold when they are
    /// drawn: of squares and of groups, heavy ones beside light ones, blends in groups, and blends of
    /// blends, whose steps are blends themselves. Light steps in the steps of a heavy blend count as
    /// light: of a blend with five steps between two groups of 40 squares and a blend with 100 steps
    /// between two squares, the 700 inner steps count as one object each, the five as 5.24 (100 for the
    /// group, 4,800 for its squares and 340 for its blend, in thousandths) for each of the two levels,
    /// and the 10.58 objects of the blend once more.
    #[test]
    fn nested_steps_count_as_all_that_is_drawn() {
        let blend = |id: u64, keys: Vec<Arc<Node>>, steps: u32| {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(steps), ..BlendSpec::default() };
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) }))
        };
        let pair = |id: u64, x: f64, members: Option<u64>, steps: u32| {
            blend(id, vec![square_or_group(id * 10 + 1, x, members), square_or_group(id * 10 + 2, x + 60.0, members)], steps)
        };
        let cases = [
            ("squares", pair(1, 0.0, None, 4)),
            ("groups", pair(1, 0.0, Some(40), 4)),
            ("a group beside a square", blend(1, vec![square_or_group(11, 0.0, Some(40)), square_or_group(12, 60.0, None)], 4)),
            ("blends in a group", Arc::new(Node::group(NodeId(1), vec![pair(2, 0.0, Some(40), 3), pair(3, 200.0, None, 5)]))),
            ("a blend of blends", blend(1, vec![pair(2, 0.0, Some(40), 3), pair(3, 200.0, Some(40), 3)], 2)),
        ];
        for (what, n) in cases {
            let counted = nested_cost(std::slice::from_ref(&*n), usize::MAX).unwrap();
            let mut drawn = (*n).clone();
            draw_blends(&mut drawn);
            let work = object_work(&drawn).saturating_sub(object_work(&n));
            assert!(work > 0 && work <= counted * OBJECT_WORK, "{what}: {work} of {counted} objects");
        }
        let mixed = [(1, 0.0), (2, 200.0)].map(|(id, x)| {
            let mut group = square_or_group(id, x, Some(40));
            Arc::make_mut(&mut group).children_mut().unwrap().push(pair(id * 10, x, None, 100));
            group
        });
        let n = blend(3, mixed.to_vec(), 5);
        assert_eq!(blend_steps_made(&n), 2 * 100 + 5 * (1 + 100));
        let work = 700 * OBJECT_WORK + 5 * 2 * 5_240 + 10_580;
        let count = |budget: usize| nested_cost(std::slice::from_ref(&*n), budget);
        assert_eq!(count(763), Some(work.div_ceil(OBJECT_WORK)));
        assert_eq!(count(762), None);
    }

    /// The objects of blends inside one another count again for each blend around them, also where
    /// no blend lays out a step: ten levels of a blend and a square at a distance past them.
    #[test]
    fn blends_deep_in_others_count_for_each_level() {
        let around = |inner: Arc<Node>, level: u64| {
            let spec = BlendSpec { spacing: BlendSpacing::Distance(1e6), ..BlendSpec::default() };
            let keys = vec![inner, square_or_group(level * 10, 60.0, None)];
            Arc::new(Node::new(NodeId(level), NodeKind::Blend { children: keys, spec: Box::new(spec) }))
        };
        let deep = |levels: u64| (1..=levels).fold(square_or_group(1_000, 0.0, None), around);
        let square = MEMBER_WORK + 4 * ANCHOR_WORK;
        for levels in [1, 2, 10] {
            let n = deep(levels as u64);
            assert_eq!(blend_steps_made(&n), 0, "{levels} levels");
            let objects = levels * (MEMBER_WORK + square) + square;
            assert_eq!(object_work(&n), objects, "{levels} levels");
            let again = (objects * (levels - 1)).div_ceil(OBJECT_WORK);
            assert_eq!(nested_cost(std::slice::from_ref(&*n), again), Some(again), "{levels} levels");
        }
        // Ten levels hold 2,320 thousandths of an object, counted nine times more.
        assert_eq!(nested_cost(std::slice::from_ref(&*deep(10)), 20), None);
    }

    /// The key objects of a blend that each step copies count too, before a copy is made: a blend of
    /// 50 squares counts as 6.1 objects (100 for itself and 120 for each square, in thousandths), in
    /// each of the five objects of two layouts.
    #[test]
    fn the_keys_of_nested_blends_count_before_they_are_copied() {
        let (mut edit, drawn, roles) = two_blend_keys(None);
        for key in edit.children_mut().unwrap() {
            let NodeKind::Blend { children, .. } = &mut Arc::make_mut(key).kind else { panic!("a blend") };
            let square = children[0].clone();
            children.resize(50, square);
        }
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        for (room, laid) in [(60, 0), (61, 5)] {
            let (mut budget, before) = (room, blend_work().0);
            assert!(live_blend(&edit, &drawn, &record, &roles, &mut budget).is_none(), "room for {room}");
            assert_eq!(blend_work().0 - before, laid, "room for {room}");
        }
    }

    /// [`two_keys`] with its keys and steps as point type "Word", and one step reading `odd`.
    fn two_type_keys(odd: &str) -> (Node, Node, Roles) {
        let typed = |n: &mut Node, text: &str| {
            let NodeKind::Group { children, .. } = &mut n.kind else { panic!("a group") };
            for (i, c) in children.iter_mut().enumerate().filter(|(_, c)| c.id != NodeId(3)) {
                let at = c.geometric_bounds().map(|b| b.center()).unwrap_or_default();
                let mut t = TextObject::point(at, if i == 2 { text } else { "Word" }, CharStyle::default());
                crate::import::file_fonts::remeasure(&mut t);
                *c = Arc::new(Node::new(c.id, NodeKind::Text(Box::new(t))));
            }
        };
        let (mut edit, mut drawn, mut roles) = two_keys();
        typed(&mut edit, "Word");
        typed(&mut drawn, odd);
        // The spine goes: type's centers lie beside the squares' ones.
        if let NodeKind::Group { children, .. } = &mut edit.kind {
            children.truncate(2);
        }
        roles.remove(&NodeId(3));
        (edit, drawn, roles)
    }

    /// A blend of type is made live when its drawn steps hold the same type, and keeps them when
    /// one of them reads otherwise. Its type counts against the budget: "Word" as 1.14 objects
    /// (one text object, one run and four bytes), in two layouts of five and in the five drawn.
    #[test]
    fn a_blend_of_type_is_checked_by_its_characters_and_counts_them() {
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let (edit, drawn, roles) = two_type_keys("Word");
        let mut budget = 18;
        let Some(NodeKind::Blend { children, .. }) = live_blend(&edit, &drawn, &steps, &roles, &mut budget) else { panic!("a live blend") };
        assert_eq!((children.len(), children.iter().filter(|k| holds_type(k)).count(), budget), (2, 2, 0));
        let mut budget = 17;
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none(), "the characters count");
        let (edit, drawn, roles) = two_type_keys("Drow");
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut 1000).is_none(), "a step of other characters");
        let (edit, mut drawn, roles) = two_type_keys("Word");
        let step = drawn.children_mut().and_then(|c| c.get_mut(2)).map(Arc::make_mut).unwrap();
        let NodeKind::Text(t) = &mut step.kind else { panic!("type") };
        t.runs[0].style.underline = true;
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut 1000).is_none(), "an underlined step");
    }

    /// A blend of type keeps its drawn steps when one of them is turned as neither orientation lays it
    /// out, though every step lies in its place.
    #[test]
    fn a_blend_of_type_with_a_step_turned_otherwise_keeps_its_steps() {
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(BlendOrientation::AlignToPath) };
        let (edit, mut drawn, roles) = two_type_keys("Word");
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut 1000).is_some());
        let step = drawn.children_mut().and_then(|c| c.get_mut(2)).map(Arc::make_mut).unwrap();
        let at = centre(step).unwrap();
        let NodeKind::Text(t) = &mut step.kind else { panic!("type") };
        t.xf = kurbo::Affine::rotate_about(std::f64::consts::PI, at) * t.xf;
        assert!((centre(step).unwrap() - at).hypot() < 1e-6, "the turned step stays in its place");
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut 1000).is_none());
    }

    /// Rainbow type on a path is turned alike whether its path or its matrix holds the turn, and not
    /// alike when only one of the two is turned; the other effects keep the axes of the type's own
    /// space, so there the matrix counts.
    #[test]
    fn type_on_a_path_is_turned_as_its_path_lies() {
        let on = |from: Point, to: Point, xf: kurbo::Affine, effect: PathEffect| {
            let mut t = TextObject::point(Point::ZERO, "Word", CharStyle::default());
            t.kind = TextKind::OnPath { path: PathData::single(SubPath::polyline(&[from, to], false)), start: 0.0, end: None };
            (t.xf, t.path_effect) = (xf, effect);
            t
        };
        let (a, b, middle) = (Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(50.0, 0.0));
        let turn = kurbo::Affine::rotate_about(0.5, middle);
        for (effect, alike) in [(PathEffect::Rainbow, true), (PathEffect::Skew, false)] {
            let in_matrix = on(a, b, turn, effect);
            let in_path = on(turn * a, turn * b, kurbo::Affine::IDENTITY, effect);
            let level = on(a, b, kurbo::Affine::IDENTITY, effect);
            assert_eq!(same_type(&in_matrix, &in_path, true), alike, "{effect:?}");
            assert!(!same_type(&in_matrix, &level, true), "{effect:?}");
            assert!(same_type(&in_matrix, &level, false), "{effect:?}");
        }
    }

    /// Each column's lines go lower by a share of its own first line's ascent, so type whose small first
    /// column is near enough isn't the same when its large second column is not. Neither is type whose
    /// last line has no room in the frame once its lines are lower.
    #[test]
    fn type_with_a_shift_in_another_cell_or_an_overset_line_is_distinct() {
        let db = vectorcraft_text::FontDb::global();
        let lay = |t: &TextObject| vectorcraft_text::layout(db, t);
        let rect = |h| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 400.0, h));
        let style = |size| CharStyle { size, ..Default::default() };
        let shifted = |t: &TextObject, first: f64| {
            let mut t = t.clone();
            t.area.line_shift = Some(vectorcraft_doc::LineShift { first, ..Default::default() });
            t
        };
        let mut columns = TextObject::point(Point::ZERO, "M", style(48.0));
        columns.kind = TextKind::Area { frame: rect(200.0) };
        columns.area.columns = 2;
        let large_line = lay(&columns).lines.remove(0);
        columns.reframe(rect(large_line.baseline + large_line.descent + 5.0));
        columns.runs.insert(0, vectorcraft_doc::TextRun::new("a\nb\nc\n", style(8.0)));
        let before = lay(&columns).lines;
        let [first, _, _, fourth] = before.as_slice() else { panic!("four lines: {before:?}") };
        assert!(fourth.ascent > 2.0 * first.ascent, "{} and {}", fourth.ascent, first.ascent);
        // Lower by half the tolerance in the second column, and then in the first.
        for (line, alike) in [(fourth, true), (first, false)] {
            let lower = shifted(&columns, PLACE_TOLERANCE / 2.0 / line.ascent);
            assert_eq!(lay(&lower).lines.iter().map(|l| l.region).collect::<Vec<_>>(), [0, 0, 0, 1], "alike: {alike}");
            assert_eq!(same_type(&columns, &lower, true), alike);
        }

        let mut tight = TextObject::point(Point::ZERO, "One\nTwo", style(8.0));
        tight.kind = TextKind::Area { frame: rect(200.0) };
        let before = lay(&tight).lines;
        let [first, last] = before.as_slice() else { panic!("two lines: {before:?}") };
        tight.reframe(rect(last.baseline + last.descent));
        let lower = shifted(&tight, PLACE_TOLERANCE / 2.0 / first.ascent);
        assert_eq!((lay(&tight).lines.len(), lay(&lower).lines.len()), (2, 1));
        assert!(!same_type(&tight, &lower, true));
    }

    /// An Ascent by the letters and one by the font's metrics are two places in horizontal type and one in
    /// vertical type.
    #[test]
    fn the_measure_of_the_first_baseline_counts_in_horizontal_type_only() {
        use vectorcraft_doc::FirstBaselineMeasure::{Font, Letters};
        for (vertical, alike) in [(false, false), (true, true)] {
            let [font, letters] = [Font, Letters].map(|measure| {
                let mut t = TextObject::point(Point::ZERO, "M", CharStyle::default());
                t.set_measured_frame(craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0)), measure);
                t.vertical = vertical;
                t
            });
            assert_eq!(same_type(&font, &letters, true), alike, "vertical: {vertical}");
            assert!(same_type(&letters, &letters.clone(), true), "vertical: {vertical}, itself");
        }
    }

    /// Stretched type is the same when its lines are near each other as they are drawn: a distance from
    /// line to line counts at the scale across the lines, which for vertical type is the other one.
    #[test]
    fn lines_of_stretched_type_are_compared_where_they_are_drawn() {
        use vectorcraft_doc::FirstBaseline;
        let type_of = |(x, y): (f64, f64), vertical: bool, min: f64| {
            let mut t = TextObject::point(Point::ZERO, "M", CharStyle::default());
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0)) };
            (t.xf, t.vertical) = (kurbo::Affine::scale_non_uniform(x, y), vertical);
            (t.area.first_baseline, t.area.first_baseline_min) = (FirstBaseline::Fixed, min);
            t
        };
        let (wide, tall) = ((4.0, 0.25), (0.25, 4.0));
        // The type's stretch, a distance in its own units, and whether that is near horizontally and vertically.
        for (stretch, by, horizontal, vertical) in [
            ((1.0, 1.0), 0.25, true, true),
            ((1.0, 1.0), 1.0, false, false),
            (tall, 0.25, false, true),
            (wide, 0.25, true, false),
            (wide, 1.0, true, false),
        ] {
            for (turned, alike) in [(false, horizontal), (true, vertical)] {
                let what = format!("{stretch:?}, {by} lower, vertical: {turned}");
                let plain = type_of(stretch, turned, 40.0);
                assert_eq!(same_type(&plain, &type_of(stretch, turned, 40.0 + by), true), alike, "a minimum, {what}");
                let mut plain = plain;
                plain.area.first_baseline = FirstBaseline::CapHeight;
                plain.area.first_baseline_min = 0.0;
                let first = by / vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &plain).lines[0].ascent;
                let mut lower = plain.clone();
                let (first_baseline, first_baseline_measure) = (plain.area.first_baseline, plain.area.measure());
                lower.area.line_shift = Some(vectorcraft_doc::LineShift { first_baseline, first_baseline_measure, first, ..Default::default() });
                assert_ne!(lower.lines_lower(), (0.0, 0.0), "the shift counts, {what}");
                assert_eq!(same_type(&plain, &lower, true), alike, "a line shift, {what}");
            }
        }
    }

    /// Type whose paragraphs, Area Type Options or frame lay its lines out otherwise, or whose
    /// characters have other glyphs, spacing or line breaks, isn't the same, though its letters are;
    /// the name of a paragraph style and the settings of warichu, tate-chu-yoko and a stroke that are
    /// off don't count, and lengths count at the scale they are drawn at.
    #[test]
    fn type_whose_lines_are_laid_out_otherwise_is_not_the_same() {
        type Change = fn(&mut TextObject);
        let area = |change: Change| {
            let mut t = TextObject::point(Point::ZERO, "One word\nand more", CharStyle::default());
            t.xf = kurbo::Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
            t.para.left_indent = 10.0;
            change(&mut t);
            t
        };
        let plain = area(|_| {});
        let changes: [(&str, bool, Change); _] = [
            ("nothing", true, |_| {}),
            ("the default language by name", true, |t| t.runs[0].style.language = Some("en-US".into())),
            ("the settings of no warichu", true, |t| t.runs[0].style.warichu_lines = 3),
            ("a language", false, |t| t.runs[0].style.language = Some("de-DE".into())),
            ("No Break", false, |t| t.runs[0].style.no_break = true),
            ("an OpenType feature", false, |t| t.runs[0].style.features = vec!["dlig".into()]),
            ("a font axis", false, |t| t.runs[0].style.font_axes = [("wght".to_string(), 700.0)].into()),
            ("the font's version", false, |t| t.runs[0].style.font_version = Some("2".into())),
            ("tsume", false, |t| t.runs[0].style.tsume = 50.0),
            ("the space before a line", false, |t| t.runs[0].style.kerning_before = 100.0),
            ("Proportional Metrics", false, |t| t.runs[0].style.proportional_metrics = true),
            ("a glyph form", false, |t| t.runs[0].style.glyph_form = vectorcraft_doc::GlyphForm::Jis78),
            ("the digits", false, |t| t.runs[0].style.digits = vectorcraft_doc::Digits::Farsi),
            ("the character alignment", false, |t| t.runs[0].style.char_align = vectorcraft_doc::CharAlign::EmBoxCenter),
            ("the place of no tate-chu-yoko", true, |t| t.runs[0].style.tcy_up_down = 2.0),
            ("the alignment of no stroke", true, |t| t.runs[0].style.stroke_align = vectorcraft_doc::StrokeAlign::Inside),
            ("warichu", false, |t| t.runs[0].style.warichu = true),
            ("the marks' place across", false, |t| t.runs[0].style.diacritic_horizontal = 50.0),
            ("the marks' place up", false, |t| t.runs[0].style.diacritic_vertical = 50.0),
            ("the direction", false, |t| t.runs[0].style.char_direction = Some(vectorcraft_doc::ParaDirection::RightToLeft)),
            ("another glyph", false, |t| {
                let glyph = vectorcraft_doc::GlyphChoice { ch: 'O', gid: 7, font: "SourceSans3-Regular".into(), version: String::new() };
                t.runs[0].style.glyph_alternate = Some(glyph);
            }),
            ("no kashidas", false, |t| t.runs[0].style.kashidas = false),
            ("Overprint Fill", false, |t| t.runs[0].style.overprint_fill = true),
            ("the font height", false, |t| t.runs[0].style.font_height_reference = vectorcraft_doc::FontHeightReference::CapHeight),
            ("the gutter of one column", true, |t| t.area.gutter = 30.0),
            ("the paint of the frame", false, |t| {
                let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
                t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(red, Paint::None, 1.0)));
            }),
            ("the stroke of the frame", false, |t| stroke_frame(t, |_| {})),
            ("Insert Aki", false, |t| t.runs[0].style.aki_left = 250.0),
            ("a dashed stroke", false, |t| stroke_type(t, Some(3.0))),
            ("a stroke", false, |t| stroke_type(t, None)),
            ("the name of the paragraph style", true, |t| t.para.style_name = Some("Body".into())),
            ("a left indent", false, |t| t.para.left_indent = 40.0),
            ("the space after", false, |t| t.para.space_after = 6.0),
            ("the second paragraph", false, |t| t.edit_paras(Some(1..2), |p| p.first_line_indent = 12.0)),
            ("a tab stop", false, |t| t.para.tabs = vec![tab(36.0)]),
            ("the inset", false, |t| t.area.inset = 5.0),
            ("lines a fifth lower", false, |t| t.area.line_shift = Some(vectorcraft_doc::LineShift { first: 0.2, ..Default::default() })),
            ("lines hardly lower", true, |t| t.area.line_shift = Some(vectorcraft_doc::LineShift { first: 0.005, ..Default::default() })),
            ("the columns", false, |t| t.area.columns = 2),
            ("the frame", false, |t| {
                t.kind = TextKind::Area { frame: craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
            }),
        ];
        for (what, alike, change) in changes {
            assert_eq!(same_type(&plain, &area(change), true), alike, "{what}");
            assert_eq!(same_type(&area(change), &plain, true), alike, "{what}, the other way");
        }
        for (size, v_scale, share) in [(300.0, 100.0, 0.005), (20.0, 300.0, 0.02)] {
            let large = |first| {
                let mut t = plain.clone();
                t.reframe(craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2000.0, 1500.0)));
                t.runs[0].style.size = size;
                t.runs[0].style.v_scale = v_scale;
                t.area.line_shift = Some(vectorcraft_doc::LineShift { first, ..Default::default() });
                t
            };
            assert_eq!([0.0, share].map(|first| same_type(&large(0.0), &large(first), true)), [true, false], "{size} pt at {v_scale}%");
        }
        // Settings that count once what they are of is on.
        let settings: [(&str, Change, Change); _] = [
            ("the frame's dashes", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.dash = dash(3.0))),
            ("the length of the frame's dashes", |t| stroke_frame(t, |s| s.dash = dash(3.0)), |t| stroke_frame(t, |s| s.dash = dash(9.0))),
            ("the frame's caps", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.cap = vectorcraft_doc::LineCap::Round)),
            ("the frame's corners", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.join = vectorcraft_doc::LineJoin::Bevel)),
            ("the frame's miter limit", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.miter_limit = 2.0)),
            ("the frame's alignment", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.align = vectorcraft_doc::StrokeAlign::Inside)),
            ("the frame's opacity", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.opacity = 0.5)),
            ("the frame's blending mode", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.blend = BlendMode::Multiply)),
            ("the frame's overprint", |t| stroke_frame(t, |_| {}), |t| stroke_frame(t, |s| s.overprint = true)),
            ("the stroke's alignment", |t| stroke_type(t, None), |t| t.runs[0].style.stroke_align = vectorcraft_doc::StrokeAlign::Inside),
            ("up and down", |t| t.runs[0].style.tate_chu_yoko = true, |t| t.runs[0].style.tcy_up_down = 2.0),
            ("left and right", |t| t.runs[0].style.tate_chu_yoko = true, |t| t.runs[0].style.tcy_left_right = 2.0),
            ("warichu lines", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_lines = 3),
            ("warichu gap", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_gap = 1.0),
            ("warichu scale", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_scale = 60.0),
            ("warichu alignment", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_align = vectorcraft_doc::WarichuAlign::Center),
            ("before a warichu break", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_chars_before = 2),
            ("after a warichu break", |t| t.runs[0].style.warichu = true, |t| t.runs[0].style.warichu_chars_after = 2),
        ];
        for (what, on, change) in settings {
            let base = area(on);
            let mut changed = base.clone();
            change(&mut changed);
            assert!(same_type(&base, &base.clone(), true), "{what}: itself");
            assert!(!same_type(&base, &changed, true), "{what}");
        }
        let dashes = [Some(3.0), Some(9.0), None].map(|dash| {
            let mut t = plain.clone();
            stroke_type(&mut t, dash);
            t
        });
        assert_eq!([0, 1, 2].map(|i| same_type(&dashes[0], &dashes[i], true)), [true, false, false], "the dashes");
        let columns = [18.0, 30.0].map(|gutter| {
            let mut t = plain.clone();
            (t.area.columns, t.area.gutter) = (2, gutter);
            t
        });
        assert_eq!([0, 1].map(|i| same_type(&columns[0], &columns[i], true)), [true, false], "the gutter of two columns");
        let mut half = area(|t| {
            t.para.left_indent = 5.0;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 25.0)) };
        });
        half.xf = kurbo::Affine::scale(2.0);
        for r in &mut half.runs {
            r.style.size /= 2.0;
        }
        assert_eq!(half.runs[0].style.leading, plain.runs[0].style.leading, "leading follows the size");
        assert!(same_type(&plain, &half, true), "half the lengths at twice the scale");
    }

    /// Dashes of `length` pt.
    fn dash(length: f64) -> Option<Dash> {
        Some(Dash { pattern: vec![length], offset: 0.0, align_corners: false })
    }

    /// Give the frame of `t` a 1 pt blue stroke, changed by `change`.
    fn stroke_frame(t: &mut TextObject, change: fn(&mut vectorcraft_doc::StrokeLayer)) {
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
        change(&mut stroke);
        let items = vec![AppearanceItem::Stroke(stroke)];
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance { items, ..Default::default() }));
    }

    /// A blend of groups, each a square with "Word" in it, keeps its drawn steps when a part of one of
    /// them lies elsewhere in the step or draws otherwise, though the step keeps its place, its size and
    /// its characters. The transparency of type counts the same on the type and on a group round it.
    #[test]
    fn a_blend_of_groups_with_type_is_checked_part_by_part() {
        type Change = fn(&mut Node);
        fn part(n: &mut Node, i: usize) -> &mut Node {
            n.children_mut().and_then(|c| c.get_mut(i)).map(Arc::make_mut).expect("a part")
        }
        fn in_group(n: &mut Node, change: fn(&mut Node)) {
            let word = n.children_mut().and_then(|c| c.pop()).expect("type");
            let mut group = Node::group(NodeId(0), vec![word]);
            change(&mut group);
            n.children_mut().expect("a group").push(Arc::new(group));
        }
        // Each key and step of `two_keys` as a group of a 60 pt square and the type in its middle.
        let of_groups = |n: &mut Node, change: Change| {
            for c in n.children_mut().into_iter().flatten().filter(|c| c.id != NodeId(3)) {
                let at = centre(c).expect("bounds");
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::from_center_size(at, (60.0, 60.0)));
                let square = Node::path(NodeId(1_000 + c.id.0), path, vectorcraft_doc::Appearance::default_art());
                let mut word = TextObject::point(at - kurbo::Vec2::new(15.0, 0.0), "Word", CharStyle::default());
                crate::import::file_fonts::remeasure(&mut word);
                let word = Node::new(NodeId(2_000 + c.id.0), NodeKind::Text(Box::new(word)));
                *c = Arc::new(Node::group(c.id, vec![Arc::new(square), Arc::new(word)]));
                change(Arc::make_mut(c));
            }
        };
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        // The blend with `all` done to its keys and steps, and `one` to its third step.
        let live = |all: Change, one: Change| {
            let (mut edit, mut drawn, roles) = two_keys();
            of_groups(&mut edit, all);
            of_groups(&mut drawn, all);
            one(part(&mut drawn, 2));
            live_blend(&edit, &drawn, &steps, &roles, &mut 1_000).is_some()
        };
        let odd: [(&str, bool, Change, Change); _] = [
            ("as laid out", true, |_| {}, |_| {}),
            (
                "the type moved",
                false,
                |_| {},
                |n| {
                    let NodeKind::Text(t) = &mut part(n, 1).kind else { panic!("type") };
                    t.xf = kurbo::Affine::translate((0.0, 15.0)) * t.xf;
                    crate::import::file_fonts::remeasure(t);
                },
            ),
            ("the type at 50%", false, |_| {}, |n| part(n, 1).opacity = 0.5),
            ("the type in a group at 50%", false, |_| {}, |n| in_group(n, |g| g.opacity = 0.5)),
            ("the step at 50%", false, |_| {}, |n| n.opacity = 0.5),
            ("the type multiplied", false, |_| {}, |n| part(n, 1).blend = BlendMode::Multiply),
            ("the square with a wide stroke", false, |_| {}, |n| part(n, 0).appearance.stroke_mut().expect("a stroke").width = 6.0),
            ("the type in a plain group", true, |_| {}, |n| in_group(n, |_| {})),
            ("all the type at 50%", true, |n| part(n, 1).opacity = 0.5, |_| {}),
            (
                "the group round the type at 50% in one step",
                true,
                |n| part(n, 1).opacity = 0.5,
                |n| {
                    part(n, 1).opacity = 1.0;
                    in_group(n, |g| g.opacity = 0.5);
                },
            ),
        ];
        for (what, alike, all, one) in odd {
            assert_eq!(live(all, one), alike, "{what}");
        }
    }

    /// A step without type is compared part by part too when another step holds type.
    #[test]
    fn steps_without_type_in_a_blend_of_type_are_checked_too() {
        let (_, drawn, _) = two_type_keys("Word");
        let (_, squares, _) = two_keys();
        let both: Vec<Node> = [&drawn, &squares].into_iter().filter_map(|n| n.children()?.first()).map(|n| Node::clone(n)).collect();
        let check = |laid: &[Node], drawn: &[Node]| {
            let drawn: Vec<Drawn> = drawn.iter().map(|d| drawn_as(d).expect("bounds")).collect();
            how_far(laid, &drawn, true).is_some()
        };
        assert!(check(&both, &both));
        let mut faded = both.clone();
        faded[1].opacity = 0.5;
        assert!(!check(&both, &faded));
        assert!(check(&both[1..], &faded[1..]), "a blend without type is compared with the page instead");
    }

    /// Is a type step beside `laid` drawn as `drawn` by the check of a blend with type?
    fn drawn_alike(laid: &[Node], drawn: &[Node]) -> bool {
        let (_, words, _) = two_type_keys("Word");
        let word = words.children().and_then(|c| c.first()).map(|n| Node::clone(n)).expect("type");
        let with_type = |steps: &[Node]| [steps, std::slice::from_ref(&word)].concat();
        let (laid, drawn) = (with_type(laid), with_type(drawn));
        let drawn: Vec<Drawn> = drawn.iter().map(|d| drawn_as(d).expect("bounds")).collect();
        how_far(&laid, &drawn, true).is_some()
    }

    /// In a blend with type, a closed path isn't the open path that comes back to where it started when
    /// a stroke draws its caps there, its own or that of a group round it; filled alone, it is.
    #[test]
    fn steps_of_a_blend_with_type_are_compared_by_where_their_strokes_end() {
        let square = |closed: bool, stroked: bool, grouped: bool| {
            let mut corners = vec![(1_000.0, 40.0), (1_020.0, 40.0), (1_020.0, 60.0), (1_000.0, 60.0)];
            if !closed {
                corners.push((1_000.0, 40.0));
            }
            let points: Vec<Point> = corners.into_iter().map(Point::from).collect();
            let path = PathData::single(SubPath::polyline(&points, closed));
            let stroke = if stroked { Paint::solid(Color::BLACK) } else { Paint::None };
            let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), stroke, 4.0);
            if !grouped {
                return Node::path(NodeId(100), path, look);
            }
            let mut group = Node::group(NodeId(100), vec![Arc::new(Node::path(NodeId(101), path, Default::default()))]);
            group.appearance = look.into();
            group
        };
        for grouped in [false, true] {
            for stroked in [false, true] {
                let laid = [square(true, stroked, grouped)];
                assert!(drawn_alike(&laid, &laid), "stroked {stroked}, grouped {grouped}");
                let open = [square(false, stroked, grouped)];
                assert_eq!(drawn_alike(&laid, &open), !stroked, "stroked {stroked}, grouped {grouped}");
            }
        }
    }

    /// In a blend with type, a group or type with a fill below its contents isn't the one with that fill
    /// above them. A path has no contents, so the place it stores for them doesn't count, nor does a fill
    /// at 0% opacity.
    #[test]
    fn steps_of_a_blend_with_type_are_compared_by_where_their_contents_paint() {
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let look = |fill: &Paint| vectorcraft_doc::Appearance::basic(fill.clone(), Paint::None, 0.0);
        let square = |fill: &Paint| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(1_000.0, 40.0, 1_020.0, 60.0));
            Node::path(NodeId(100), path, look(fill))
        };
        let group = Node::group(NodeId(101), vec![Arc::new(square(&red))]);
        let mut word = TextObject::point((1_000.0, 60.0).into(), "Word", CharStyle::default());
        crate::import::file_fonts::remeasure(&mut word);
        let word = Node::new(NodeId(102), NodeKind::Text(Box::new(word)));
        for (what, n, opacity, alike) in [
            ("a group", &group, 1.0, false),
            ("type", &word, 1.0, false),
            ("a path", &square(&red), 1.0, true),
            ("a group with a clear fill", &group, 0.0, true),
        ] {
            let steps = [0, usize::MAX].map(|k| {
                let mut n = n.clone();
                n.appearance = look(&blue).into();
                n.appearance.fill_mut().expect("a fill").opacity = opacity;
                n.appearance.set_contents_at(k);
                n
            });
            let [above, below] = &steps;
            assert_ne!(above.appearance.contents_at(), below.appearance.contents_at(), "{what}");
            assert!(drawn_alike(std::slice::from_ref(below), std::slice::from_ref(below)), "{what}");
            assert_eq!(drawn_alike(std::slice::from_ref(above), std::slice::from_ref(below)), alike, "{what}");
        }
    }

    /// In a blend with type, steps that overlap are the steps laid out only when they are painted in the
    /// same order; steps apart, and steps alike and close, are whichever is painted first.
    #[test]
    fn overlapping_steps_of_a_blend_with_type_are_compared_by_their_order() {
        let square = |x: f64, c: Color| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(1_000.0 + x, 40.0, 1_020.0 + x, 60.0));
            Node::path(NodeId(100), path, vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0))
        };
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        for (what, by, other, alike) in [
            ("in one place", 0.0, blue, false),
            ("half over it", 10.0, blue, false),
            ("apart", 40.0, blue, true),
            ("alike and close", 0.2, red, true),
        ] {
            let laid = [square(0.0, red), square(by, other)];
            let mut drawn = laid.clone();
            assert!(drawn_alike(&laid, &drawn), "{what}");
            drawn.reverse();
            assert_eq!(drawn_alike(&laid, &drawn), alike, "{what}, the other way");
        }
        // The art of a symbol can reach farther than the box its instance has without it.
        let instance = |x: f64| {
            let xf = kurbo::Affine::translate((1_000.0 + x, 50.0));
            Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "Wide".into(), xf })
        };
        let laid = [instance(0.0), instance(300.0)];
        let mut drawn = laid.clone();
        assert!(drawn_alike(&laid, &drawn), "instances");
        drawn.reverse();
        assert!(!drawn_alike(&laid, &drawn), "instances, the other way");
    }

    /// The steps a blend keeps have its keys under their ids, and are laid out only while the objects
    /// they hold are left: the blend in a key is laid out again in each step.
    #[test]
    fn rescaled_steps_keep_their_keys_and_a_limit() {
        let blend = |id: u64, spacing: BlendSpacing, keys: [Arc<Node>; 2]| {
            let spec = BlendSpec { spacing, ..BlendSpec::default() };
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) }))
        };
        let key = |id: u64, x: f64, c: Color| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 20.0, 20.0));
            Arc::new(Node::path(NodeId(id), path, vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
        };
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let simple = blend(10, BlendSpacing::SmoothColor, [key(1, 0.0, red), key(2, 20.0, blue)]);
        let NodeKind::Blend { children, spec } = &simple.kind else { panic!("a blend") };
        let steps = blend_steps(children, spec)[0];
        assert!(steps > 0 && !same_steps_scaled(&simple.kind, 0.1), "{steps}");
        let run = |n: &Arc<Node>, left: usize| {
            let (mut n, mut next, mut room) = (n.clone(), 1_000u64, StepRoom::new(left));
            let kept = keep_rescaled_steps(&mut n, 0.1, &mut room, &mut |s| {
                next += 1;
                Node { id: NodeId(next), ..s.clone() }
            });
            (n, kept, room.left())
        };
        // The keys and the steps, each one path.
        let cost = 2 + steps;
        let (n, kept, left) = run(&simple, cost);
        let ids: Vec<u64> = n.children().expect("steps").iter().map(|s| s.id.0).collect();
        assert_eq!((ids.len(), ids[0], ids[steps + 1]), (steps + 2, 1, 2), "{ids:?}");
        assert!(ids[1..=steps].iter().all(|id| *id > 1_000), "{ids:?}");
        assert_eq!((kept, left), (true, 0));
        let (n, kept, left) = run(&simple, cost - 1);
        assert!(matches!(n.kind, NodeKind::Blend { .. }) && !kept, "one object short");
        assert_eq!(left, cost - 1);

        // Blends in the keys of a blend, laid out while there is room.
        let inner = |id: u64, x: f64| {
            let keys = [key(id, x, red), key(id + 1, x + 20.0, blue)];
            Arc::new(Node::group(NodeId(id + 3), vec![blend(id + 2, BlendSpacing::SmoothColor, keys)]))
        };
        let nested = blend(10, BlendSpacing::Distance(0.05), [inner(20, 0.0), inner(30, 4.0)]);
        assert!(!same_steps_scaled(&nested.kind, 0.1));
        let limit = 2_000;
        let (n, kept, left) = run(&nested, limit);
        assert!(kept && matches!(n.kind, NodeKind::Group { .. }), "the outer blend has room");
        assert!(n.count_with_masks() <= limit + nested.count_with_masks(), "{left} left");
    }

    /// A step can hold more objects than both keys do: between compound paths whose members don't have as
    /// many subpaths as it has, and between groups with a member that is paired with several. Those objects
    /// need room too.
    #[test]
    fn steps_with_more_objects_than_their_keys_need_room_for_them() {
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        // A compound path with a member for each of `members`, of that many bars.
        let compound = |id: u64, x: f64, members: &[usize], c: Color| {
            let mut left = (0..).map(|i| x + 2.0 * f64::from(i));
            let mut bar = || {
                let x = left.next().expect("a place");
                craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 1.0, 20.0)).subpaths
            };
            let member = |(id, &bars): (u64, &usize)| {
                let path = PathData::new((0..bars).flat_map(|_| bar()).collect());
                Arc::new(Node::path(NodeId(id), path, Default::default()))
            };
            let children = (id + 1..).zip(members).map(member).collect();
            let mut n = Node::new(NodeId(id), NodeKind::Compound { children, rule: FillRule::NonZero });
            n.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0).into();
            Arc::new(n)
        };
        let five = (0..5u32).map(|i| compound(100 + 10 * u64::from(i), 20.0 + 4.0 * f64::from(i), &[1], blue)).collect();
        let five = Arc::new(Node::group(NodeId(200), five));
        for (what, keys, of_keys, of_step) in [
            ("more subpaths than members", [compound(20, 0.0, &[10], red), compound(40, 20.0, &[11], blue)], 4, 12),
            ("one compound path to five", [compound(20, 0.0, &[1; 10], red), five], 22, 56),
        ] {
            assert_eq!(keys.iter().map(|key| key.count_with_masks()).sum::<usize>(), of_keys, "{what}");
            let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() };
            let steps = blend_steps(&keys, &spec)[0];
            let blend = Arc::new(Node::new(NodeId(10), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) }));
            assert!(steps > 1 && !same_steps_scaled(&blend.kind, 0.1), "{what}: {steps}");
            let run = |left: usize| {
                let (mut n, mut room) = (blend.clone(), StepRoom::new(left));
                let kept = keep_rescaled_steps(&mut n, 0.1, &mut room, &mut Node::clone);
                (n, kept, room.left())
            };
            let (n, kept, left) = run(MAX_RESCALED_OBJECTS);
            assert!(kept, "{what}");
            let made: Vec<usize> = n.children().expect("steps").iter().map(|c| c.count_with_masks()).collect();
            assert_eq!((made.len(), made[1]), (steps + 2, of_step), "{what}: the step beside the first key");
            let cost: usize = made.iter().sum();
            assert!(cost > of_keys * (steps + 1), "{what}: {cost} objects of {steps} steps");
            assert_eq!(MAX_RESCALED_OBJECTS - left, cost, "{what}");
            let (_, kept, left) = run(cost);
            assert_eq!((kept, left), (true, 0), "{what}");
            let (n, kept, left) = run(cost - 1);
            assert!(n == blend && !kept, "{what}: one object short");
            assert_eq!(left, cost - 1, "{what}");
        }
    }

    /// The room of steps that leave the art is free again, with no copy of theirs left, until twice the
    /// room was laid out in all.
    #[test]
    fn steps_that_leave_the_art_give_their_room_back() {
        let keys = [(1, 0.0), (2, 50.0)].map(|(id, x)| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
            Arc::new(Node::path(NodeId(id), path, vectorcraft_doc::Appearance::default_art()))
        });
        let [eight, one] = [8, 1].map(|steps| BlendSpec { spacing: BlendSpacing::Steps(steps), ..BlendSpec::default() });
        let mut room = StepRoom::new(10);
        for _ in 0..2 {
            let mark = room.mark();
            let (laid, steps) = room.lay_out(&keys, &eight).expect("room for the keys and eight steps");
            assert_eq!((laid.len(), steps), (10, vec![8]));
            assert!(room.lay_out(&keys, &one).is_none(), "no room");
            room.copies.push((NodeId(1), NodeId(2)));
            room.undo(&mark);
            assert_eq!((room.left(), room.copies()), (10, &[][..]));
        }
        assert!(room.lay_out(&keys, &one).is_none(), "twice the room was laid out");
    }

    /// What is known of an object goes to its copies and to theirs.
    #[test]
    fn copies_of_copies_have_what_the_first_object_has() {
        let copies = [(1, 10), (10, 20), (2, 30), (40, 50)].map(|(from, copy)| (NodeId(from), NodeId(copy)));
        let known = HashMap::from([(NodeId(1), 'a'), (NodeId(2), 'b')]);
        assert_eq!(for_copies(&copies, &known), [(NodeId(10), 'a'), (NodeId(20), 'a'), (NodeId(30), 'b')]);
    }

    /// The blends of remembered steps come out in the order of their ids, the last first, so that a blend
    /// in the steps of another comes after it.
    #[test]
    fn remembered_steps_come_out_last_read_first() {
        let mut steps = DrawnSteps::default();
        for id in [3, 1, 4, 2] {
            steps.insert(NodeId(id), vec![], false);
        }
        let order: Vec<u64> = steps.into_last_read_first().into_iter().map(|(blend, _)| blend.0).collect();
        assert_eq!(order, [4, 3, 2, 1]);
    }

    /// In a blend with type, the outline of every step is compared, however many steps there are and
    /// however many anchors each has: none of the steps drawn as another shape of the same box, center
    /// and fill passes.
    #[test]
    fn every_step_of_a_blend_with_type_is_compared_by_its_outline() {
        let shape = |i: u32, points: usize, turn: f64| {
            let center = Point::new(1_000.0 + 25.0 * f64::from(i), 50.0);
            let at = |k: usize| {
                let angle = std::f64::consts::TAU * k as f64 / points as f64;
                // A star with its tips on the axes, or with `turn` its waists there and longer tips.
                let reach = if k.is_multiple_of(2) { 10.0 } else { turn };
                center + kurbo::Vec2::from_angle(angle) * reach
            };
            let corners: Vec<Point> = (0..points).map(at).collect();
            Node::path(NodeId(100 + u64::from(i)), PathData::single(SubPath::polyline(&corners, true)), vectorcraft_doc::Appearance::default_art())
        };
        for points in [8, 200] {
            let laid: Vec<Node> = (0..20).map(|i| shape(i, points, 9.0)).collect();
            assert!(drawn_alike(&laid, &laid), "{points} anchors");
            for odd in 0..20u32 {
                let mut drawn = laid.clone();
                drawn[odd as usize] = shape(odd, points, 4.0);
                let boxes = [&laid, &drawn].map(|s| s[odd as usize].geometric_bounds().expect("a box"));
                assert!((boxes[0].width() - boxes[1].width()).abs() < 0.5, "{boxes:?}");
                assert!(!drawn_alike(&laid, &drawn), "{points} anchors, step {odd}");
            }
        }
    }

    /// In a blend with type, a path or compound path filled by the other rule, or with its hole running
    /// the other way under the nonzero rule, isn't the step laid out. A path that starts at another
    /// anchor, has its subpaths in another order or runs the other way all through is, and so is a
    /// square by the other rule, which fills it alike.
    #[test]
    fn steps_of_a_blend_with_type_are_compared_by_their_fill_rules() {
        // Squares round one center: half their side, whether they run the other way, and the corner
        // they start at.
        let ring = |rule: FillRule, compound: bool, squares: &[(f64, bool, usize)]| {
            let square = |&(half, reversed, from): &(f64, bool, usize)| {
                let mut corners = [(-half, -half), (half, -half), (half, half), (-half, half)].map(|(x, y)| Point::new(1_000.0 + x, 50.0 + y));
                corners.rotate_left(from);
                if reversed {
                    corners.reverse();
                }
                SubPath::polyline(&corners, true)
            };
            let subpaths: Vec<SubPath> = squares.iter().map(square).collect();
            let look = vectorcraft_doc::Appearance::default_art();
            if !compound {
                let mut n = Node::path(NodeId(100), PathData::new(subpaths), look);
                let NodeKind::Path { rule: own, .. } = &mut n.kind else { panic!("a path") };
                *own = rule;
                return n;
            }
            let member = |(id, s)| Arc::new(Node::path(NodeId(id), PathData::single(s), Default::default()));
            let children = (101..).zip(subpaths).map(member).collect();
            let mut n = Node::new(NodeId(100), NodeKind::Compound { children, rule });
            n.appearance = look.into();
            n
        };
        let (nonzero, even_odd) = (FillRule::NonZero, FillRule::EvenOdd);
        for compound in [false, true] {
            let two = [(10.0, false, 0), (5.0, false, 0)];
            let laid = [ring(nonzero, false, &two)];
            for (what, alike, rule, squares) in [
                ("as laid out", true, nonzero, two),
                ("from other anchors", true, nonzero, [(10.0, false, 2), (5.0, false, 1)]),
                ("in the other order", true, nonzero, [(5.0, false, 0), (10.0, false, 0)]),
                ("both the other way", true, nonzero, [(10.0, true, 0), (5.0, true, 0)]),
                ("by the other rule", false, even_odd, two),
                ("with a hole", false, nonzero, [(10.0, false, 0), (5.0, true, 0)]),
            ] {
                assert_eq!(drawn_alike(&laid, &[ring(rule, compound, &squares)]), alike, "{what}, compound {compound}");
            }
            let even = [ring(even_odd, false, &two)];
            assert!(drawn_alike(&even, &[ring(even_odd, compound, &[(10.0, false, 0), (5.0, true, 0)])]), "compound {compound}");
            let one = [(10.0, false, 0)];
            assert!(drawn_alike(&[ring(nonzero, false, &one)], &[ring(even_odd, compound, &one)]), "a square, compound {compound}");
        }
    }

    /// In a blend with type, a path whose stroke shows where it starts and which way it runs (its own
    /// stroke, or that of a group round it) isn't the step laid out when it starts at another anchor,
    /// runs the other way or has its subpaths in another order. With a plain stroke it is, beside a
    /// dashed group too.
    #[test]
    fn steps_of_a_blend_with_type_are_compared_by_where_their_dashes_start() {
        type Change = fn(&mut vectorcraft_doc::StrokeLayer);
        // Squares side by side, 20 pt wide, each from the corner `from` and the other way with `reversed`.
        let squares = |change: Change, grouped: bool, order: [f64; 2], from: usize, reversed: bool| {
            let square = |x: f64| {
                let mut corners =
                    [(-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)].map(|(dx, dy)| Point::new(1_000.0 + x + dx, 50.0 + dy));
                corners.rotate_left(from);
                if reversed {
                    corners.reverse();
                }
                SubPath::polyline(&corners, true)
            };
            let mut look = vectorcraft_doc::Appearance::default_art();
            change(look.stroke_mut().expect("a stroke"));
            let path = PathData::new(order.map(square).to_vec());
            if !grouped {
                return Node::path(NodeId(100), path, look);
            }
            let mut group = Node::group(NodeId(100), vec![Arc::new(Node::path(NodeId(101), path, Default::default()))]);
            group.appearance = look.into();
            group
        };
        let looks: [(&str, bool, Change); 6] = [
            ("plain", false, |_| {}),
            ("dashed", true, |s| s.dash = dash(7.0)),
            ("dashed to corners", true, |s| s.dash = dash(7.0).map(|d| Dash { align_corners: true, ..d })),
            ("tapered", true, |s| s.profile = Some(vectorcraft_doc::WidthProfile::taper_end())),
            ("with a brush", true, |s| s.brush = Some("Brush".into())),
            ("with a rough stroke", true, |s| {
                s.effects = vec![vectorcraft_doc::Effect { id: "distort.roughen".into(), params: Default::default(), visible: true }];
            }),
        ];
        let order = [0.0, 40.0];
        for (what, shows, change) in looks {
            for grouped in [false, true] {
                let laid = [squares(change, grouped, order, 0, false)];
                assert!(drawn_alike(&laid, &laid), "{what}, grouped {grouped}");
                for (how, drawn) in [
                    ("from another corner", squares(change, grouped, order, 1, false)),
                    ("the other way", squares(change, grouped, order, 0, true)),
                    ("in the other order", squares(change, grouped, [40.0, 0.0], 0, false)),
                ] {
                    assert_eq!(drawn_alike(&laid, &[drawn]), !shows, "{what}, {how}, grouped {grouped}");
                }
            }
        }
        // A plain path beside a dashed group, before it or after it, can still start elsewhere.
        for first in [false, true] {
            let step = |from: usize| {
                let mut parts = vec![squares(|s| s.dash = dash(7.0), true, order, 0, false), squares(|_| {}, false, order, from, false)];
                if first {
                    parts.reverse();
                }
                [Node::group(NodeId(99), parts.into_iter().map(Arc::new).collect())]
            };
            assert!(drawn_alike(&step(0), &step(1)), "the plain path first: {first}");
        }
    }

    /// In a blend with type, a step that holds an image of other pixels, or turned over in its place,
    /// another symbol's instance or a mesh of other colors isn't the step laid out, though its box is the
    /// same. An object whose art the check can't compare is the same as no other.
    #[test]
    fn steps_of_a_blend_with_type_are_compared_by_what_they_hold() {
        use kurbo::{Affine, Vec2};
        let image = |key: &str, xf: Affine| {
            let im = vectorcraft_doc::ImageObject {
                key: key.into(),
                width: 20,
                height: 20,
                xf: Affine::translate((1_000.0, 50.0)) * xf,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Node::new(NodeId(100), NodeKind::Image(Box::new(im)))
        };
        let colored = |c: Color| {
            let mut n = image("a", Affine::IDENTITY);
            n.extras_mut().colorize = Some(Box::new(Paint::solid(c)));
            n
        };
        let instance = |symbol: &str, turn: f64| {
            let xf = Affine::translate((1_000.0, 50.0)) * Affine::rotate(turn);
            Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
        };
        let mesh = |c: Color| {
            let at = [(0.0, 0.0), (20.0, 0.0), (0.0, 20.0), (20.0, 20.0)].map(|(x, y)| Point::new(1_000.0 + x, 50.0 + y));
            let points = at.map(|p| vectorcraft_doc::live::MeshPoint::new(p, c, 1.0, [Vec2::ZERO; 4])).to_vec();
            Node::new(NodeId(100), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }))
        };
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let over = Affine::new([-1.0, 0.0, 0.0, 1.0, 20.0, 0.0]);
        for (what, laid, drawn) in [
            ("an image of other pixels", image("a", Affine::IDENTITY), image("b", Affine::IDENTITY)),
            ("an image turned over", image("a", Affine::IDENTITY), image("a", over)),
            ("an image in another color", colored(red), colored(blue)),
            ("another symbol", instance("A", 0.0), instance("B", 0.0)),
            ("a symbol turned round", instance("A", 0.0), instance("A", std::f64::consts::PI)),
            ("a mesh of other colors", mesh(red), mesh(blue)),
        ] {
            assert!(drawn_alike(std::slice::from_ref(&laid), std::slice::from_ref(&laid)), "{what}: the same step");
            let boxes = [&laid, &drawn].map(|n| n.geometric_bounds().expect("a box"));
            assert!(
                (boxes[0].center() - boxes[1].center()).hypot() < 1e-6 && (boxes[0].width() - boxes[1].width()).abs() < 1e-6,
                "{what}: {boxes:?}"
            );
            assert!(!drawn_alike(&[laid], &[drawn]), "{what}");
        }
        let square = |x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(1_000.0 + x, 50.0, 1_020.0 + x, 70.0));
            Arc::new(Node::path(NodeId(101 + x as u64), path, vectorcraft_doc::Appearance::default_art()))
        };
        let blend = Node::new(NodeId(100), NodeKind::Blend { children: vec![square(0.0), square(60.0)], spec: Default::default() });
        let blend = std::slice::from_ref(&blend);
        assert!(!drawn_alike(blend, blend), "a live object in a step");
    }

    /// In a blend with type, a step with a subpath of no extent that the step laid out hasn't, or the
    /// other way round, isn't that step where a stroke draws it: a round or projecting cap on the path
    /// or on a group round it. It is where nothing draws it, and an open lone anchor is drawn by no cap.
    #[test]
    fn subpaths_of_no_extent_count_where_a_stroke_draws_them() {
        type Change = fn(&mut vectorcraft_doc::StrokeLayer);
        // A square, with `dot` also a lone anchor in the middle of it (of a closed subpath when it is
        // true), stroked itself or by a group.
        let step = |change: Change, grouped: bool, compound: bool, dot: Option<bool>| {
            let at = Point::new(1_000.0, 50.0);
            let mut path = craft_geom::shapes::rectangle(craft_geom::Rect::from_center_size(at, (20.0, 20.0)));
            path.subpaths.extend(dot.map(|closed| SubPath::polyline(&[at], closed)));
            let mut look = vectorcraft_doc::Appearance::default_art();
            change(look.stroke_mut().expect("a stroke"));
            let own = if grouped { Default::default() } else { look.clone() };
            let art = if compound {
                let member = |(id, s)| Arc::new(Node::path(NodeId(id), PathData::single(s), Default::default()));
                let children = (102..).zip(path.subpaths).map(member).collect();
                let mut n = Node::new(NodeId(101), NodeKind::Compound { children, rule: FillRule::NonZero });
                n.appearance = own.into();
                n
            } else {
                Node::path(NodeId(101), path, own)
            };
            if !grouped {
                return art;
            }
            let mut group = Node::group(NodeId(100), vec![Arc::new(art)]);
            group.appearance = look.into();
            group
        };
        let caps: [(&str, bool, Change); 7] = [
            ("round at 0%", false, |s| (s.cap, s.opacity) = (LineCap::Round, 0.0)),
            ("butt", false, |_| {}),
            ("round", true, |s| s.cap = LineCap::Round),
            ("projecting", true, |s| s.cap = LineCap::Square),
            ("round without paint", false, |s| (s.cap, s.paint) = (LineCap::Round, Paint::None)),
            ("round and hidden", false, |s| (s.cap, s.visible) = (LineCap::Round, false)),
            ("round of no width", false, |s| (s.cap, s.width) = (LineCap::Round, 0.0)),
        ];
        for (what, draws, change) in caps {
            for (grouped, compound) in [(false, false), (false, true), (true, false), (true, true)] {
                let what = format!("{what}, grouped {grouped}, compound {compound}");
                let [plain, open, dotted] = [None, Some(false), Some(true)].map(|dot| [step(change, grouped, compound, dot)]);
                assert!(drawn_alike(&dotted, &dotted), "{what}");
                assert!(drawn_alike(&plain, &open) && drawn_alike(&open, &plain), "an open lone anchor, {what}");
                assert_eq!(drawn_alike(&plain, &dotted), !draws, "a dot drawn, {what}");
                assert_eq!(drawn_alike(&dotted, &plain), !draws, "a dot laid out, {what}");
            }
        }
    }

    /// In a blend with type, a step whose subpaths start at other anchors, run the other way or are in
    /// another order isn't the step laid out where a stroke or effect draws the difference, on the path or
    /// on a group round it. More anchors along the same lines make no difference.
    #[test]
    fn where_subpaths_start_counts_where_a_stroke_draws_it() {
        type Change = fn(&mut vectorcraft_doc::Appearance);
        fn stroke(look: &mut vectorcraft_doc::Appearance) -> &mut StrokeLayer {
            look.stroke_mut().expect("a stroke")
        }
        fn dashes(pattern: &[f64]) -> Option<Dash> {
            Some(Dash { pattern: pattern.to_vec(), offset: 0.0, align_corners: false })
        }
        fn effect(id: &str) -> vectorcraft_doc::Effect {
            vectorcraft_doc::Effect { id: id.into(), params: Default::default(), visible: true }
        }
        // A square and a line in it, stroked themselves or by a group.
        let step = |change: Change, grouped: bool, compound: bool, square: &[(f64, f64)], line: &[(f64, f64)], swapped: bool| {
            let at = |points: &[(f64, f64)]| points.iter().map(|(x, y)| Point::new(1_000.0 + x, 50.0 + y)).collect::<Vec<_>>();
            let mut subpaths = vec![SubPath::polyline(&at(square), true), SubPath::polyline(&at(line), false)];
            if swapped {
                subpaths.reverse();
            }
            let mut look = vectorcraft_doc::Appearance::default_art();
            change(&mut look);
            let own = if grouped { Default::default() } else { look.clone() };
            let art = if compound {
                let member = |(id, s)| Arc::new(Node::path(NodeId(id), PathData::single(s), Default::default()));
                let children = (102..).zip(subpaths).map(member).collect();
                let mut n = Node::new(NodeId(101), NodeKind::Compound { children, rule: FillRule::NonZero });
                n.appearance = own.into();
                n
            } else {
                Node::path(NodeId(101), PathData::new(subpaths), own)
            };
            if !grouped {
                return [art];
            }
            let mut group = Node::group(NodeId(100), vec![Arc::new(art)]);
            group.appearance = look.into();
            [group]
        };
        let looks: [(&str, bool, Change); _] = [
            ("a plain stroke", false, |_| {}),
            ("dashes", true, |l| stroke(l).dash = dashes(&[7.0, 3.0])),
            ("dashes of no length", false, |l| stroke(l).dash = dashes(&[0.0])),
            ("hidden dashes", false, |l| {
                let s = stroke(l);
                (s.dash, s.visible) = (dashes(&[7.0, 3.0]), false);
            }),
            ("a width profile", true, |l| {
                stroke(l).profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.5, 0.5)] });
            }),
            ("an arrowhead", true, |l| stroke(l).end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle)),
            ("a shadow", false, |l| l.effects.push(effect("stylize.dropShadow"))),
            ("a rough outline", true, |l| l.effects.push(effect("distort.roughen"))),
            ("a rough fill", true, |l| l.fill_mut().expect("a fill").effects.push(effect("distort.roughen"))),
        ];
        let square = [(-20.0, -20.0), (20.0, -20.0), (20.0, 20.0), (-20.0, 20.0)];
        let line = [(-10.0, 0.0), (10.0, 0.0)];
        let (mut turned, mut reversed) = (square, square);
        turned.rotate_left(1);
        reversed.reverse();
        // The other way from the same corner.
        reversed.rotate_right(1);
        assert_eq!(reversed[0], square[0]);
        let more_square = [(-20.0, -20.0), (5.0, -20.0), (20.0, -20.0), (20.0, 20.0), (-20.0, 20.0)];
        let more_line = [(-10.0, 0.0), (-4.0, 0.0), (10.0, 0.0)];
        let other_line = [(10.0, 0.0), (-10.0, 0.0)];
        for (what, differs, change) in looks {
            for (grouped, compound) in [(false, false), (false, true), (true, false), (true, true)] {
                let laid = step(change, grouped, compound, &square, &line, false);
                for (how, alike, drawn) in [
                    ("as laid out", true, (&square[..], &line[..], false)),
                    ("with more anchors", true, (&more_square[..], &more_line[..], false)),
                    ("from another corner", !differs, (&turned[..], &line[..], false)),
                    ("with the square the other way", !differs, (&reversed[..], &line[..], false)),
                    ("with the line the other way", !differs, (&square[..], &other_line[..], false)),
                    ("in the other order", !differs, (&square[..], &line[..], true)),
                ] {
                    let drawn = step(change, grouped, compound, drawn.0, drawn.1, drawn.2);
                    assert_eq!(drawn_alike(&laid, &drawn), alike, "{what} {how}, grouped {grouped}, compound {compound}");
                }
            }
        }
    }

    /// A loop of one segment that ends where it starts doesn't run as the same loop drawn the other way,
    /// which it meets at its ends and its tip. Split in two it runs as it did, and each point compared
    /// takes one from the pairs, past which nothing runs alike.
    #[test]
    fn a_loop_of_one_segment_runs_one_way() {
        let (start, out, back) = (Point::new(0.0, 0.0), Point::new(-40.0, 60.0), Point::new(40.0, 60.0));
        let handled = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { h_in, h_out, ..craft_geom::Anchor::corner(p) };
        let one = |out: Point, back: Point| SubPath::new(vec![handled(start, start, out), handled(start, back, start)], false);
        let (loop_, other_way) = (one(out, back), one(back, out));
        // The halves of the curve at its middle.
        let halves = loop_.segment(0);
        let (first, second) = (halves.subsegment(0.0..0.5), halves.subsegment(0.5..1.0));
        let split =
            SubPath::new(vec![handled(start, start, first.p1), handled(first.p3, first.p2, second.p1), handled(start, second.p2, start)], false);
        let plenty = || Cell::new(10_000);
        assert!(same_run(&loop_, &loop_, &plenty()));
        assert!(same_run(&loop_, &split, &plenty()));
        assert!(!same_run(&loop_, &other_way, &plenty()));
        assert!(!same_subpath(&loop_, &other_way, true, &plenty()));
        assert!(same_subpath(&loop_, &other_way, false, &plenty()));
        let left = plenty();
        assert!(same_run(&loop_, &split, &left));
        let points = plenty().get() - left.get();
        assert!(points > 4, "{points}");
        assert!(!same_run(&loop_, &split, &Cell::new(points - 1)));
    }

    /// The points that two subpaths are compared by are counted before any is made: with room for one
    /// fewer than the first needs, or for a curve that would need more than 10^19, none is made and nothing
    /// is taken from the pairs. With room for the first alone, none of the second is made. A straight
    /// segment takes two points, however long.
    #[test]
    fn the_points_of_a_run_count_before_any_is_made() {
        let handled = |p: Point, h_in: Point, h_out: Point| craft_geom::Anchor { h_in, h_out, ..craft_geom::Anchor::corner(p) };
        let curve = |by: f64| {
            let (start, end) = (Point::ZERO, Point::new(100.0, 0.0));
            SubPath::new(vec![handled(start, start, Point::new(0.0, by)), handled(end, Point::new(100.0, by), end)], false)
        };
        // What is left of `room`, whether they run alike, and how many points are made.
        let run = |a: &SubPath, b: &SubPath, room: usize| {
            let (left, before) = (Cell::new(room), RUN_POINTS.get());
            let alike = same_run(a, b, &left);
            (left.get(), alike, RUN_POINTS.get() - before)
        };
        let low = curve(60.0);
        let (left, alike, made) = run(&low, &low, 10_000);
        assert!(alike);
        assert_eq!(10_000 - left, made);
        let one = made / 2;
        assert!(one > 2, "{one}");
        assert_eq!(run(&low, &low, made), (0, true, made));
        assert_eq!(run(&low, &low, made - 1), (one - 1, false, one));
        assert_eq!(run(&low, &low, one - 1), (one - 1, false, 0));
        assert_eq!(run(&curve(1e40), &low, 1_000_000), (1_000_000, false, 0));
        let line = SubPath::polyline(&[Point::ZERO, Point::new(1e9, 0.0)], false);
        assert_eq!(run(&line, &line, 4), (0, true, 4));
    }

    /// In a blend with type, a step that shows another image, or the image turned round in its place,
    /// isn't the step laid out; nor is a symbol instance of another symbol or turned round.
    #[test]
    fn steps_of_a_blend_with_type_show_the_same_images_and_symbols() {
        let place = kurbo::Affine::translate((1_000.0, 50.0));
        let round = place * kurbo::Affine::new([-1.0, 0.0, 0.0, -1.0, 20.0, 10.0]);
        let near = kurbo::Affine::translate((0.2, 0.0)) * place;
        let image = |key: &str, xf: kurbo::Affine| {
            let shown =
                vectorcraft_doc::ImageObject { key: key.into(), width: 20, height: 10, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(NodeId(100), NodeKind::Image(Box::new(shown)))
        };
        let symbol = |name: &str, xf: kurbo::Affine| Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: name.into(), xf });
        for (what, alike, name, xf) in
            [("as laid out", true, "a", place), ("close by", true, "a", near), ("another", false, "b", place), ("turned round", false, "a", round)]
        {
            assert_eq!(drawn_alike(&[image("a", place)], &[image(name, xf)]), alike, "an image, {what}");
            assert_eq!(same_shown(&symbol("a", place), &symbol(name, xf)), alike, "a symbol, {what}");
        }
    }

    /// In a blend with type, a symbol instance that changes its symbol's art otherwise, or an image mask in
    /// another color, isn't the one laid out.
    #[test]
    fn steps_of_a_blend_with_type_show_symbols_and_image_masks_in_the_same_colors() {
        let color = |g: f32| Paint::solid(Color::rgb(1.0, g, 0.0));
        let change = |fill: Option<Paint>| SymbolOverride { path: vec![0], fill, ..Default::default() };
        let symbol = |changes: &[SymbolOverride]| {
            let mut n = Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "a".into(), xf: kurbo::Affine::IDENTITY });
            n.extras_mut().symbol_overrides = changes.to_vec();
            n
        };
        let laid = change(Some(color(0.0)));
        for (what, alike, drawn) in [
            ("as laid out", true, vec![laid.clone()]),
            ("in nearly the same color", true, vec![change(Some(color(0.01)))]),
            ("without the change", false, vec![]),
            ("changed twice", false, vec![laid.clone(), laid.clone()]),
            ("another object", false, vec![SymbolOverride { path: vec![1], ..laid.clone() }]),
            ("another fill", false, vec![change(Some(color(1.0)))]),
            ("no fill", false, vec![change(Some(Paint::None))]),
            ("the fill of the symbol", false, vec![change(None)]),
            ("a stroke too", false, vec![SymbolOverride { stroke: Some(color(0.0)), ..laid.clone() }]),
            ("faded", false, vec![SymbolOverride { opacity: Some(0.5), ..laid.clone() }]),
            ("multiplied", false, vec![SymbolOverride { blend: Some(BlendMode::Multiply), ..laid.clone() }]),
        ] {
            let (laid, drawn) = (symbol(std::slice::from_ref(&laid)), symbol(&drawn));
            assert_eq!(same_shown(&laid, &drawn), alike, "a symbol, {what}");
            assert_eq!(same_shown(&drawn, &laid), alike, "a symbol laid out {what}");
        }
        let image = |colorize: Option<Paint>, overprints: bool, opaque: bool| {
            let xf = kurbo::Affine::translate((1_000.0, 50.0));
            let shown =
                vectorcraft_doc::ImageObject { key: "a".into(), width: 20, height: 10, xf, link: None, placement: Default::default(), pixels: None };
            let mut n = Node::new(NodeId(100), NodeKind::Image(Box::new(shown)));
            n.extras_mut().colorize = colorize.map(Box::new);
            n.extras_mut().colorize_overprint = overprints;
            n.extras_mut().colorize_opaque = opaque;
            n
        };
        let laid = image(Some(color(0.0)), false, false);
        for (what, alike, drawn) in [
            ("as laid out", true, image(Some(color(0.0)), false, false)),
            ("another color", false, image(Some(color(1.0)), false, false)),
            ("its own colors", false, image(None, false, false)),
            ("overprinting", false, image(Some(color(0.0)), true, false)),
            ("opaque", false, image(Some(color(0.0)), false, true)),
        ] {
            assert_eq!(drawn_alike(std::slice::from_ref(&laid), &[drawn]), alike, "an image, {what}");
        }
    }

    /// In a blend with type, a gradient mesh with another color, bend or opacity and another page of a
    /// placed file aren't the ones laid out, and neither is live art, whose drawing isn't compared.
    #[test]
    fn steps_of_a_blend_with_type_show_the_same_meshes_and_placed_pages() {
        type Change = fn(&mut MeshPoint);
        let mesh = |change: Change| {
            let point = |i: u32| {
                let at = Point::new(1_000.0 + 20.0 * f64::from(i % 2), 50.0 + 20.0 * f64::from(i / 2));
                MeshPoint::new(at, Color::rgb(1.0, 0.0, 0.0), 1.0, [kurbo::Vec2::ZERO; 4])
            };
            let mut points: Vec<MeshPoint> = (0..4).map(point).collect();
            change(&mut points[3]);
            Node::new(NodeId(100), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }))
        };
        let changes: [(&str, bool, Change); 5] = [
            ("as laid out", true, |_| {}),
            ("close by", true, |p| p.p.x += 0.2),
            ("another color", false, |p| p.color = Color::rgb(0.0, 0.0, 1.0)),
            ("faded", false, |p| p.opacity = 0.5),
            ("another bend", false, |p| p.handles[0] = kurbo::Vec2::new(-8.0, -8.0)),
        ];
        for (what, alike, change) in changes {
            assert_eq!(same_shown(&mesh(|_| {}), &mesh(change)), alike, "a mesh, {what}");
        }
        let page = |page: u32, key: &str, xf: kurbo::Affine| {
            let placed = vectorcraft_doc::PlacedDocument {
                link: vectorcraft_doc::LinkInfo { page: Some(page), ..vectorcraft_doc::LinkInfo::new("placed.pdf") },
                key: key.into(),
                bounding: false,
                page_box: Default::default(),
                width: 20.0,
                height: 10.0,
                xf,
                placement: Default::default(),
            };
            Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(placed)))
        };
        let round = kurbo::Affine::new([-1.0, 0.0, 0.0, -1.0, 20.0, 10.0]);
        let laid = page(1, "a", kurbo::Affine::IDENTITY);
        for (what, alike, drawn) in [
            ("as laid out", true, page(1, "a", kurbo::Affine::IDENTITY)),
            ("another page", false, page(2, "a", kurbo::Affine::IDENTITY)),
            ("another file", false, page(1, "b", kurbo::Affine::IDENTITY)),
            ("turned round", false, page(1, "a", round)),
        ] {
            assert_eq!(same_shown(&laid, &drawn), alike, "a placed page, {what}");
        }
        let blend = Node::new(NodeId(100), NodeKind::Blend { children: vec![words(1, "A"), words(2, "B")], spec: Default::default() });
        assert!(!same_shown(&blend, &blend), "live art");
    }

    /// Comparing a subpath segment by segment with one in another place of the order counts each
    /// anchor it can go through; with the one in its own place it counts nothing.
    #[test]
    fn subpaths_in_another_order_count_the_anchors_they_are_compared_by() {
        const ANCHORS: usize = 100;
        // Zigzags that share all but their last anchor.
        let zigzag = |end: f64| {
            let mut points: Vec<Point> = (0..ANCHORS - 1).map(|i| Point::new(5.0 * i as f64, if i.is_multiple_of(2) { 0.0 } else { 40.0 })).collect();
            points.push(Point::new(400.0, end));
            SubPath::polyline(&points, false)
        };
        let step = |ends: [f64; 2]| Node::path(NodeId(1), PathData::new(ends.map(zigzag).to_vec()), vectorcraft_doc::Appearance::default_art());
        let (laid, swapped) = (step([100.0, 200.0]), step([200.0, 100.0]));
        let alike = |drawn: &Node, pairs: usize| {
            let left = Cell::new(pairs);
            (same_parts(&parts_of(&laid), &parts_of(drawn), &left), left.get())
        };
        assert_eq!(alike(&laid, 0), (true, 0));
        // The first is compared by its outline with the one in its place, and then found in the other;
        // the one in the second's place is taken by then.
        let needed = ANCHORS * ANCHORS + 2 * (1 + ANCHORS);
        assert_eq!(alike(&swapped, needed), (true, 0));
        assert!(!alike(&swapped, needed - 1).0);
    }

    /// Only a subpath that turns one way and round once is convex.
    #[test]
    fn a_subpath_that_crosses_itself_is_not_convex() {
        let star = |step: usize| {
            let at = |k: usize| Point::ZERO + kurbo::Vec2::from_angle(std::f64::consts::TAU * (k * step) as f64 / 5.0) * 10.0;
            SubPath::polyline(&(0..5).map(at).collect::<Vec<_>>(), true)
        };
        assert!(is_convex(&star(1)), "a pentagon");
        assert!(is_convex(&craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0)).subpaths[0]), "an ellipse");
        assert!(!is_convex(&star(2)), "a star of five crossing sides");
        let bow = [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)].map(|(x, y)| Point::new(x, y));
        assert!(!is_convex(&SubPath::polyline(&bow, true)), "a bow tie");
    }

    /// Give the characters of `t` a 1 pt blue stroke, with dashes of `dash` pt.
    fn stroke_type(t: &mut TextObject, dash: Option<f64>) {
        let style = &mut t.runs[0].style;
        (style.stroke, style.stroke_width) = (Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
        style.stroke_dash = dash.map(|dash| Dash { pattern: vec![dash], offset: 0.0, align_corners: false });
    }

    /// Type is read with the scale of its matrix in every length, those of its paragraphs, its Area
    /// Type Options and its spacing on a path included.
    #[test]
    fn the_scale_of_type_goes_into_all_its_lengths() {
        let mut t = TextObject::point(Point::ZERO, "Word", CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
        t.xf = kurbo::Affine::scale(2.0);
        (t.para.left_indent, t.para.space_after, t.para.tabs) = (5.0, 3.0, vec![tab(36.0)]);
        (t.area.gutter, t.path_spacing) = (18.0, 4.0);
        let size = t.runs[0].style.size;
        let read = type_as_read(&Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t)))));
        let NodeKind::Text(t) = &read.kind else { panic!("type") };
        assert_eq!(t.xf, kurbo::Affine::IDENTITY);
        assert!((t.runs[0].style.size - 2.0 * size).abs() < 1e-9);
        let lengths = [t.para.left_indent, t.para.space_after, t.para.tabs[0].position, t.area.gutter, t.path_spacing];
        for (got, want) in lengths.into_iter().zip([10.0, 6.0, 72.0, 36.0, 8.0]) {
            assert!((got - want).abs() < 1e-9, "{got} for {want}");
        }
        assert_eq!(t.para.default_tab_interval, None, "no interval of its own is written");
    }

    /// A left tab stop at `position`.
    fn tab(position: f64) -> vectorcraft_doc::TabStop {
        vectorcraft_doc::TabStop { position, align: Default::default(), leader: String::new(), align_on: '.' }
    }

    /// The paragraph styles a text object keeps count, and the tab stops of each.
    #[test]
    fn paragraph_styles_and_their_tab_stops_count() {
        let mut t = TextObject::point(Point::ZERO, "a\nb\nc", CharStyle::default());
        let plain = text_work(&t);
        t.para.tabs = vec![tab(10.0); 7];
        assert_eq!(text_work(&t), plain + 7 * TAB_WORK, "one style for all");
        t.edit_paras(Some(1..2), |p| p.tabs.truncate(2));
        assert_eq!(t.paras.len(), 3);
        assert_eq!(text_work(&t), plain + 3 * PARAGRAPH_WORK + (7 + 7 + 2 + 7) * TAB_WORK);
    }

    /// Point type `text` in the default style.
    fn words(id: u64, text: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 50.0), text, CharStyle::default())))))
    }

    /// Every text object in a key counts, empty ones too, in every step and both orientations, before
    /// any of them is laid out or measured: two keys of 200 empty text objects drawn as five
    /// squares count as 2,201 objects, and with a budget of one less nothing is laid out.
    #[test]
    fn keys_of_many_empty_text_objects_are_counted_before_they_are_laid_out() {
        let (mut edit, drawn, mut roles) = two_keys();
        if let NodeKind::Group { children, .. } = &mut edit.kind {
            children.truncate(2);
            for (key, id) in children.iter_mut().zip([1u64, 2]) {
                *key = Arc::new(Node::group(NodeId(id), (0..200).map(|i| words(1_000 * id + i, "")).collect()));
            }
        }
        roles.remove(&NodeId(3));
        let children = |n: &Node| n.children().cloned().unwrap_or_default();
        assert_eq!(blend_cost(&children(&edit), &children(&drawn), 2_201), Some(2_201));
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let before = (blend_work(), TYPE_MEASURED.get());
        let mut budget = 2_200;
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none());
        assert_eq!((budget, blend_work(), TYPE_MEASURED.get()), (2_200, before.0, before.1), "nothing is laid out or measured");
    }

    /// The points of a width profile and the stops of a gradient count in every step of a blend with
    /// type, before any is laid out, and as at least as many as a step holds: two groups of a word drawn
    /// as five squares count as 13 objects, and with a stroke profile of 1,000 points on one group as
    /// 213.
    #[test]
    fn width_profiles_and_gradient_stops_count_before_they_are_laid_out() {
        let stroked = |points: usize| {
            let mut look = vectorcraft_doc::Appearance::default_art();
            let at = |i: usize| i as f64 / points as f64;
            let profile = vectorcraft_doc::WidthProfile { points: (0..points).map(|i| (at(i), 0.5, at(i))).collect() };
            look.stroke_mut().expect("a stroke").profile = Some(profile).filter(|p| !p.points.is_empty());
            look
        };
        let filled = |stops: usize| {
            let stop = |i: usize| vectorcraft_color::GradientStop::new(i as f32 / stops as f32, Color::rgb(0.1, 0.2, 0.3));
            let gradient = vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Linear, (0..stops).map(stop).collect());
            let mut look = vectorcraft_doc::Appearance::default_art();
            let paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(gradient)));
            look.fill_mut().expect("a fill").paint = paint;
            look
        };
        let key = |id: u64, look: vectorcraft_doc::Appearance| {
            let mut n = Node::group(NodeId(id), vec![words(id * 100, "Word")]);
            n.appearance = look.into();
            Arc::new(n)
        };
        let looks = [(stroked(1), stroked(0)), (stroked(3), stroked(40)), (stroked(1_000), stroked(0)), (filled(2), filled(9))];
        for (i, (a, b)) in looks.into_iter().enumerate() {
            let (a, b) = (key(1, a), key(2, b));
            let counted = step_work(&a, &b);
            let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..BlendSpec::default() };
            for (j, n) in blend_expand(&[a, b], &spec).iter().enumerate() {
                assert!(object_work(n) <= counted, "pair {i}, object {j}: {} of {counted}", object_work(n));
            }
        }
        let (mut edit, drawn, mut roles) = two_keys();
        roles.remove(&NodeId(3));
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let steps = drawn.children().cloned().unwrap_or_default();
        for (points, cost) in [(0, 13), (1_000, 213)] {
            let keys = vec![key(1, stroked(points)), key(2, stroked(0))];
            assert_eq!(blend_cost(&keys, &steps, cost), Some(cost), "{points} points");
            edit.kind = NodeKind::Group { children: keys, clip: false };
            let (mut budget, before) = (cost - 1, blend_work());
            assert!(live_blend(&edit, &drawn, &record, &roles, &mut budget).is_none());
            assert_eq!((budget, blend_work()), (cost - 1, before), "{points} points: nothing is laid out");
        }
    }

    /// A linear gradient of `stops` stops from one color to nearly the other, freeform with as many points
    /// and one line through them when `free`.
    fn many_stops(stops: usize, from: f32, free: bool) -> Paint {
        let color = |i: usize| Color::rgb(from, i as f32 / stops as f32, 0.5);
        let stop = |i: usize| vectorcraft_color::GradientStop::new(i as f32 / stops as f32, color(i));
        let kind = if free { vectorcraft_color::GradientKind::Freeform } else { vectorcraft_color::GradientKind::Linear };
        let mut paint = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(kind, (0..stops).map(stop).collect()));
        paint.freeform = free.then(|| vectorcraft_color::Freeform {
            points: (0..stops).map(|i| vectorcraft_color::FreeformPoint::new(Point::new(i as f64, 0.0), color(i))).collect(),
            lines: vec![(0..stops).collect()],
            ..Default::default()
        });
        Paint::Gradient(Box::new(paint))
    }

    /// The gradients of characters and of the frame of type, freeform ones among them, and the width
    /// profile of the frame's stroke count in every step of a blend with type, before any is laid out, and
    /// as at least as many as a step holds.
    #[test]
    fn the_gradients_of_type_count_before_it_is_laid_out() {
        type Change = fn(&mut TextObject);
        let key = |id: u64, text: &str, change: Change| {
            let mut t = TextObject::point(Point::ZERO, text, CharStyle::default());
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
            change(&mut t);
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        fn frame(t: &mut TextObject, fill: Paint, points: usize) {
            let mut look = vectorcraft_doc::Appearance::basic(fill, Paint::solid(Color::BLACK), 1.0);
            let at = |i: usize| i as f64 / points as f64;
            let profile = vectorcraft_doc::WidthProfile { points: (0..points).map(|i| (at(i), 0.5, at(i))).collect() };
            look.stroke_mut().expect("a stroke").profile = Some(profile).filter(|p| !p.points.is_empty());
            t.type_path_paint = Some(Box::new(look));
        }
        // The letters of `t` in runs of their own, painted by turns.
        fn letters(t: &mut TextObject, paints: &[Paint]) {
            let run = t.runs[0].clone();
            let letter = |(i, c): (usize, char)| {
                let mut r = run.clone();
                r.text = c.into();
                r.style.fill = paints[i % paints.len()].clone();
                r
            };
            t.runs = run.text.chars().enumerate().map(letter).collect();
        }
        let plain = key(9, "Word", |_| {});
        let work = |n: &Arc<Node>| object_work(n) - object_work(&plain);
        let cases: [(&str, usize, [Change; 2]); _] = [
            ("the fill of the characters", 1_000, [|t| t.runs[0].style.fill = many_stops(1_000, 0.0, false), |_| {}]),
            ("their stroke", 1_000, [|t| (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (many_stops(1_000, 0.0, false), 1.0), |_| {}]),
            (
                "the name of the swatch of their fill",
                1_000,
                [|t| t.runs[0].style.fill = Paint::Solid { color: Color::BLACK, swatch: Some("s".repeat(1_000)), tint: 1.0 }, |_| {}],
            ),
            (
                "the name of their pattern",
                1_000,
                [|t| t.runs[0].style.fill = Paint::Pattern { pattern: "p".repeat(1_000), xf: kurbo::Affine::IDENTITY }, |_| {}],
            ),
            ("their freeform fill", 3_001, [|t| t.runs[0].style.fill = many_stops(1_000, 0.0, true), |_| {}]),
            (
                "two gradients of their own stops",
                7,
                [|t| t.runs[0].style.fill = many_stops(7, 0.0, false), |t| t.runs[0].style.fill = many_stops(9, 1.0, false)],
            ),
            (
                "one letter of four against all",
                300 + 3 * RUN_WORK,
                [
                    |t| letters(t, &[many_stops(300, 0.0, false), Paint::solid(Color::BLACK), Paint::None, Paint::None]),
                    |t| t.runs[0].style.fill = many_stops(200, 1.0, false),
                ],
            ),
            ("the fill of the frame", 1_000, [|t| frame(t, many_stops(1_000, 0.0, false), 0), |t| frame(t, Paint::None, 0)]),
            ("the stroke of the frame", 1_000, [|t| frame(t, Paint::None, 1_000), |_| {}]),
        ];
        for (what, own, changes) in cases {
            let [a, b] = [(1, changes[0]), (2, changes[1])].map(|(id, change)| key(id, "Word", change));
            assert_eq!(work(&a), own, "{what}");
            let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..BlendSpec::default() };
            for (a, b) in [(&a, &b), (&b, &a)] {
                let counted = step_work(a, b);
                for (i, n) in blend_expand(&[a.clone(), b.clone()], &spec).iter().enumerate() {
                    assert!(object_work(n) <= counted, "{what}, object {i}: {} of {counted}", object_work(n));
                }
            }
        }
        // The two layouts of two keys and three steps, each step as the frame's 1,000 stops and the word.
        let steps = two_keys().1.children().cloned().unwrap_or_default();
        let filled = [1, 2].map(|id| key(id, "Word", |t| frame(t, many_stops(1_000, 0.0, false), 0)));
        let cost = (10 * object_work(&filled[0])).div_ceil(OBJECT_WORK);
        assert!(cost > 20, "{cost}");
        assert_eq!([cost, cost - 1].map(|budget| blend_cost(&filled, &steps, budget)), [Some(cost), None]);
    }

    /// A blend with type and what the check can't compare, a gradient or a pattern of its characters, of
    /// the frame of type or of what is beside it, an opacity mask or live art that isn't a blend, never
    /// comes out as drawn: it lays out nothing and takes nothing from the budget, which the blends after it
    /// need. With a gradient that isn't drawn, of a stroke without a width, of characters that aren't there
    /// or of a blend itself, it is compared.
    #[test]
    fn a_blend_of_type_that_cant_be_compared_takes_nothing_from_the_budget() {
        fn text(n: &mut Node) -> &mut TextObject {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t
        }
        fn style(n: &mut Node) -> &mut CharStyle {
            &mut text(n).runs[0].style
        }
        fn pattern() -> Paint {
            Paint::Pattern { pattern: "p".into(), xf: kurbo::Affine::IDENTITY }
        }
        // The type `n` in a group with `other`.
        fn beside(n: &mut Node, other: Node) {
            *n = Node::group(n.id, vec![Arc::new(n.clone()), Arc::new(other)]);
        }
        fn square(fill: Paint) -> Node {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0));
            Node::path(NodeId(900), path, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0))
        }
        fn symbol(fill: Paint) -> Node {
            let mut n = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "a".into(), xf: kurbo::Affine::IDENTITY });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(fill), ..Default::default() }];
            n
        }
        fn blend(fills: [Paint; 2]) -> Node {
            let keys = fills.map(|fill| Arc::new(square(fill)));
            Node::new(NodeId(901), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() })
        }
        type Change = fn(&mut Node);
        let cases: [(&str, bool, Change); _] = [
            ("in solid colors", true, |_| {}),
            ("a gradient fill", false, |n| style(n).fill = many_stops(2, 0.0, false)),
            ("a pattern fill", false, |n| style(n).fill = pattern()),
            ("a gradient stroke", false, |n| (style(n).stroke, style(n).stroke_width) = (many_stops(2, 0.0, false), 1.0)),
            ("a gradient stroke without a width", true, |n| (style(n).stroke, style(n).stroke_width) = (many_stops(2, 0.0, false), 0.0)),
            ("a gradient in no characters", true, |n| {
                let mut run = text(n).runs[0].clone();
                run.text.clear();
                run.style.fill = many_stops(2, 0.0, false);
                text(n).runs.push(run);
            }),
            ("a gradient frame", false, |n| {
                let t = text(n);
                t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
                t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(many_stops(2, 0.0, false), Paint::None, 0.0)));
            }),
            ("a gradient square beside it", false, |n| beside(n, square(many_stops(2, 0.0, false)))),
            ("a solid square beside it", true, |n| beside(n, square(Paint::solid(Color::BLACK)))),
            ("a symbol in a gradient beside it", false, |n| beside(n, symbol(many_stops(2, 0.0, false)))),
            ("a symbol in a solid color beside it", true, |n| beside(n, symbol(Paint::solid(Color::BLACK)))),
            ("an image mask in a pattern beside it", false, |n| {
                let xf = kurbo::Affine::IDENTITY;
                let shown = vectorcraft_doc::ImageObject {
                    key: "a".into(),
                    width: 20,
                    height: 10,
                    xf,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                let mut image = Node::new(NodeId(900), NodeKind::Image(Box::new(shown)));
                image.extras_mut().colorize = Some(Box::new(pattern()));
                beside(n, image);
            }),
            ("a masked square beside it", false, |n| {
                let mut masked = square(Paint::solid(Color::BLACK));
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(Paint::solid(Color::WHITE)), true)));
                beside(n, masked);
            }),
            ("a blend beside it", true, |n| beside(n, blend([Paint::solid(Color::BLACK), Paint::solid(Color::WHITE)]))),
            ("a blend of a gradient beside it", false, |n| beside(n, blend([Paint::solid(Color::BLACK), many_stops(2, 0.0, false)]))),
            ("a blend with a gradient of its own beside it", true, |n| {
                let mut painted = blend([Paint::solid(Color::BLACK), Paint::solid(Color::WHITE)]);
                painted.appearance = vectorcraft_doc::Appearance::basic(many_stops(2, 0.0, false), Paint::None, 0.0).into();
                beside(n, painted);
            }),
            ("an envelope beside it", false, |n| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0));
                let kind = Box::new(vectorcraft_doc::EnvelopeKind::TopObject { path, corners: None, axes: None });
                let content = vec![Arc::new(square(Paint::solid(Color::BLACK)))];
                let (options, frame) = Default::default();
                beside(n, Node::new(NodeId(900), NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame }));
            }),
        ];
        for (what, compared, change) in cases {
            let (mut edit, drawn, roles) = two_type_keys("Word");
            for key in edit.children_mut().into_iter().flatten().filter(|c| holds_type(c)) {
                change(Arc::make_mut(key));
            }
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            let (mut budget, before) = (1_000, blend_work().0);
            let live = live_blend(&edit, &drawn, &record, &roles, &mut budget).is_some();
            assert_eq!((budget < 1_000, blend_work().0 > before), (compared, compared), "{what}");
            assert!(!live || compared, "{what}");
        }
    }

    /// The changes of a symbol instance to its symbol's art count in every step: each change, the way to
    /// what it changes, and the stops of its paints and the names of their swatches.
    #[test]
    fn the_changes_of_symbol_instances_count() {
        let instance = |id: u64, changes: Vec<SymbolOverride>| {
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "a".into(), xf: kurbo::Affine::IDENTITY });
            n.extras_mut().symbol_overrides = changes;
            n
        };
        let change = SymbolOverride { path: vec![0, 1], fill: Some(many_stops(10, 0.0, false)), ..Default::default() };
        let (a, b) = (instance(1, vec![change; 100]), instance(2, vec![]));
        assert_eq!((object_work(&a), object_work(&b)), (MEMBER_WORK + 100 * 13, MEMBER_WORK));
        assert_eq!((step_work(&a, &b), step_work(&b, &a)), (MEMBER_WORK + 1_300, MEMBER_WORK + 1_300));
        let named = Paint::Solid { color: Color::BLACK, swatch: Some("s".repeat(5_000)), tint: 1.0 };
        let named = instance(3, vec![SymbolOverride { stroke: Some(named), ..Default::default() }]);
        assert_eq!(object_work(&named), MEMBER_WORK + 1 + 5_000);
    }

    /// A path of `anchors` anchors, two or more, that fills the 20 pt square of [`two_keys`] whose left
    /// side is at `x`.
    fn zigzag(id: u64, x: f64, anchors: u32) -> Arc<Node> {
        let at = |i: u32| Point::new(x + 20.0 * f64::from(i % 2), 40.0 + 20.0 * f64::from(i) / f64::from(anchors - 1));
        let points: Vec<Point> = (0..anchors).map(at).collect();
        Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default()))
    }

    /// An object of a blend without type whose steps are drawn as heavy as they are laid out counts as
    /// one, twice, however many anchors it has: key objects of 5,000 anchors with three or 200 steps
    /// between them and of 20 anchors with 1,000.
    #[test]
    fn a_blend_of_paths_drawn_as_laid_out_counts_its_objects_alone() {
        for (anchors, objects) in [(5_000, 5), (5_000, 202), (20, 1_002)] {
            let keys = [zigzag(1, 0.0, anchors), zigzag(2, 100.0, anchors)];
            let drawn = vec![zigzag(3, 50.0, anchors); objects];
            let cost = 2 * objects;
            let counted = |mut budget| {
                let type_cost = blend_cost(&keys, &drawn, budget);
                let paths = paths_cost(&keys, &[objects - 2], &drawn, &mut budget);
                (type_cost, paths, budget)
            };
            assert_eq!(counted(cost), (Some(cost), Some(()), 0), "{anchors} anchors");
            assert_eq!(counted(cost - 1), (None, None, 0), "{anchors} anchors");
        }
    }

    /// Key objects of many anchors or members count against the budget by what the steps hold past what
    /// is drawn, before any is laid out: 1,000 anchors in each of two paths drawn as five squares count
    /// as 49 objects. Two such blends that each fit in what is left don't fit together.
    #[test]
    fn a_blend_of_heavier_paths_than_it_draws_counts_their_anchors() {
        let (mut edit, drawn, roles) = two_keys();
        for (key, x) in edit.children_mut().into_iter().flatten().zip([0.0, 100.0]) {
            *key = zigzag(key.id.0, x, 1_000);
        }
        let steps = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let (mut budget, before) = (48, blend_work());
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none());
        assert_eq!((budget, blend_work()), (38, before), "nothing is laid out");
        let mut budget = 60;
        assert!(matches!(live_blend(&edit, &drawn, &steps, &roles, &mut budget), Some(NodeKind::Blend { .. })), "one fits");
        assert_eq!(budget, 11);
        let before = blend_work();
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none(), "the second doesn't");
        assert_eq!((budget, blend_work()), (1, before), "nothing more is laid out");
    }

    /// Two key objects of 5,000 anchors drawn as 1,102 squares take more than a whole import may lay out,
    /// but not when all the steps are between squares beside one of them. The members of a group count
    /// too: 100 squares in each of two groups drawn as five squares are 119 objects.
    #[test]
    fn the_anchors_and_members_of_a_blend_of_paths_have_a_limit() {
        let square = zigzag(3, 50.0, 4);
        let heavy = zigzag(1, 0.0, 5_000);
        let mut budget = crate::import::BLEND_BUDGET;
        let drawn = vec![square.clone(); 1_102];
        let before = STEP_PAIRS_PREPARED.get();
        assert_eq!(paths_cost(&[heavy.clone(), square.clone()], &[1_100], &drawn, &mut budget), None);
        assert_eq!(STEP_PAIRS_PREPARED.get(), before, "the refused pair is not prepared");
        assert_eq!(budget, crate::import::BLEND_BUDGET - 2_204);
        assert_eq!(paths_cost(&[heavy, square.clone(), square.clone()], &[0, 1_099], &drawn, &mut budget), Some(()));
        assert_eq!(budget, crate::import::BLEND_BUDGET - 2 * 2_204);
        let group = |id: u64| Arc::new(Node::group(NodeId(id), vec![square.clone(); 100]));
        let (keys, drawn) = ([group(1), group(2)], vec![square.clone(); 5]);
        let (mut exact, mut short) = (119, 118);
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut exact), Some(()));
        assert_eq!(exact, 0);
        let before = STEP_PAIRS_PREPARED.get();
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut short), None);
        assert_eq!((short, STEP_PAIRS_PREPARED.get()), (96, before));

        let dense = |id, x| Arc::new(Node::group(NodeId(id), vec![zigzag(id + 10, x, 500)]));
        let mut budget = 12;
        assert_eq!(paths_cost(&[dense(1, 0.0), dense(2, 100.0)], &[3], &drawn, &mut budget), None);
        assert_eq!((budget, STEP_PAIRS_PREPARED.get()), (2, before), "the member anchors alone put the steps over budget");

        let mut multi = zigzag(1, 0.0, 4);
        let dense = zigzag(2, 0.0, 500);
        let contour = dense.path_data().expect("dense path").subpaths[0].clone();
        Arc::make_mut(&mut multi).path_data_mut().expect("two-contour key").subpaths.push(contour);
        let mut budget = 12;
        let result = paths_cost(&[multi, square], &[3], &drawn, &mut budget);
        assert_eq!((result, budget, STEP_PAIRS_PREPARED.get()), (None, 2, before), "the second contour puts the steps over budget");
    }

    /// `zigzag` of four anchors with a look of its own.
    fn square_with(id: u64, x: f64, look: Appearance) -> Arc<Node> {
        let mut n = zigzag(id, x, 4);
        Arc::make_mut(&mut n).appearance = look.into();
        n
    }

    /// The fill and stroke rows past two, the effects and their parameters count in every step that copies
    /// them, in the key objects and as at least as many as a step holds: 12 fills and three effects with a
    /// list of 200 numbers each make a square of 120 thousandths of an object one of 1,349.
    #[test]
    fn rows_and_effects_of_key_objects_count() {
        let effect =
            || vectorcraft_doc::Effect { id: "distort.roughen".into(), params: serde_json::json!({ "values": vec![0.5; 200] }), visible: true };
        let look = |fills: usize, effects: usize| {
            let fill = |_| AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK)));
            Appearance { items: (0..fills).map(fill).collect(), effects: (0..effects).map(|_| effect()).collect(), ..Default::default() }
        };
        let own = |look: Appearance| object_work(&square_with(1, 0.0, look));
        assert_eq!([own(look(0, 0)), own(look(2, 0)), own(look(12, 0))], [120, 120, 120 + 10 * ROW_WORK]);
        // Each effect: itself, 15 bytes of its id, one parameter of six bytes and 200 numbers.
        let each = EFFECT_WORK + 1 + 15 + 1 + 6 + 200;
        assert_eq!(own(look(12, 3)), 120 + 10 * ROW_WORK + 3 * each);
        let mut on_row = look(1, 0);
        on_row.fill_mut().expect("a fill").effects.push(effect());
        assert_eq!(own(on_row), 120 + each);
        let mut type_frame = TextObject::point(Point::ZERO, "A", CharStyle::default());
        let plain = text_work(&type_frame);
        type_frame.type_path_paint = Some(Box::new(look(12, 3)));
        assert_eq!(text_work(&type_frame) - plain, 10 * ROW_WORK + 3 * each);

        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() };
        for (a, b) in [(look(12, 3), look(12, 3)), (look(12, 0), look(4, 3))] {
            let keys = [square_with(1, 0.0, a), square_with(2, 100.0, b)];
            let counted = step_work(&keys[0], &keys[1]);
            for n in blend_expand(&keys, &spec) {
                assert!(object_work(&n) <= counted, "{} of {counted}", object_work(&n));
            }
        }
        // Two layouts of two keys and three steps of 1,349 thousandths, less four times the drawn 600.
        let keys = [square_with(1, 0.0, look(12, 3)), square_with(2, 100.0, look(12, 3))];
        let drawn = vec![zigzag(3, 50.0, 4); 5];
        let (mut exact, mut short) = (12, 11);
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut exact), Some(()));
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut short), None);
        assert_eq!((exact, short), (0, 1));
    }

    /// A stroke of `color` with a width profile of 1,000 points, and no fill.
    fn dense_stroke(color: Color) -> Appearance {
        let mut look = Appearance::basic(Paint::None, Paint::solid(color), 1.0);
        let points = (0..1_000u32).map(|i| (f64::from(i) / 999.0, 0.5 + f64::from(i % 2), 0.5)).collect();
        look.stroke_mut().expect("a stroke").profile = Some(vectorcraft_doc::WidthProfile { points });
        look
    }

    /// A Smooth Color blend drawn with one step more than it counts by color has its steps counted a
    /// second time, as Specified Steps, and that count is taken from the budget too. Without room for the
    /// second, the first stays taken.
    #[test]
    fn counting_the_steps_of_a_rounded_color_blend_is_paid_for_twice() {
        let keys = [square_with(1, 0.0, dense_stroke(Color::BLACK)), square_with(2, 20.0, dense_stroke(Color::WHITE))];
        let smooth = BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() };
        let by_color = blend_steps(&keys, &smooth).iter().sum::<usize>();
        assert!((ROUNDED_STEPS..MAX_STEPS).contains(&by_color), "{by_color}");
        let more = by_color + 1;
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let drawn: Vec<Arc<Node>> = (0..more + 2).map(|i| square_with(3, 20.0 * i as f64 / (more + 1) as f64, look.clone())).collect();
        let counted = |mut budget: usize| {
            let mut spec = smooth.clone();
            let steps = counted_steps(&keys, &mut spec, &mut None, &drawn, 10, &mut budget);
            (steps, budget)
        };
        let units = |spacing: BlendSpacing| counting_work(&keys, &BlendSpec { spacing, ..BlendSpec::default() }).div_ceil(OBJECT_WORK);
        let (first, second) = (units(BlendSpacing::SmoothColor), units(BlendSpacing::Steps(more as u32)));
        assert!(first > 0 && second > 0, "both counts prepare the pair: {first}, {second}");
        assert_eq!(counted(first + second + 10), (Some((vec![more], true)), 10));
        assert_eq!(counted(first + second + 9), (None, second + 9), "no room for the second count");
        assert_eq!(counted(first + 9), (None, first + 9), "no room for the first count");
    }

    /// Counting the steps between key objects with dense width profiles is taken from the budget before
    /// it is done, also when the steps aren't as many as drawn. Without room for it nothing is counted.
    #[test]
    fn counting_the_steps_of_dense_width_profiles_is_paid_for() {
        let (mut edit, drawn, roles) = two_keys();
        let stroked = || dense_stroke(Color::BLACK);
        for (key, x) in edit.children_mut().into_iter().flatten().zip([0.0, 100.0]) {
            *key = square_with(key.id.0, x, stroked());
        }
        let keys: Vec<Arc<Node>> = edit.children().into_iter().flatten().take(2).cloned().collect();
        // A key of 1,120 and 32 samples for each of the 2,000 points of both, and nothing for a pair
        // without steps.
        let counting = |spacing: BlendSpacing| counting_work(&keys, &BlendSpec { spacing, ..BlendSpec::default() });
        assert_eq!([counting(BlendSpacing::Steps(3)), counting(BlendSpacing::Distance(1e6))], [1_120 + 64_000, 0]);
        // Profiles on the groups themselves count with their plain squares.
        let groups = [1, 2].map(|id: u64| {
            let mut n = Node::group(NodeId(id), vec![zigzag(id * 10, 100.0 * id as f64, 4)]);
            n.appearance = stroked().into();
            Arc::new(n)
        });
        let three = BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() };
        assert_eq!(counting_work(&groups, &three), 1_100 + 64_000 + 120);
        let nine = Record { ids: vec!["A".into(), "B".into()], spacing: Some(BlendSpacing::Distance(10.0)), orientation: None };
        let mut budget = 145;
        for left in [79, 13, 13] {
            assert!(live_blend(&edit, &drawn, &nine, &roles, &mut budget).is_none());
            assert_eq!(budget, left);
        }
        // The pairs of the blends inside a step are paid for, twice, before their three steps are counted
        // too. A deeper blend beside such a blend doesn't make its pairs count more often.
        let blend = |id: u64, children: Vec<Arc<Node>>, spacing: BlendSpacing| {
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing, ..BlendSpec::default() }) }))
        };
        let dense = blend(9, keys.clone(), BlendSpacing::Steps(3));
        let pay = |mut budget: usize, kept: usize| {
            let paid = pay_for_inner_pairs(std::slice::from_ref(&*dense), kept, &mut budget).is_some();
            (paid, budget)
        };
        assert_eq!([pay(131, 0), pay(130, 0), pay(200, 69), pay(200, 70)], [(true, 0), (false, 130), (true, 69), (false, 200)]);
        let far = |id: u64, inner: Arc<Node>| blend(id, vec![inner, zigzag(id * 10, 60.0, 4)], BlendSpacing::Distance(1e6));
        let deep = far(12, far(11, zigzag(7, 0.0, 4)));
        let beside = Node::group(NodeId(8), vec![dense, deep]);
        assert_eq!(inner_pairs_work(&beside, 0, |levels| 2 * levels), 2 * 65_120);
    }

    /// Straight lines of six anchors paired with closed contours count as the ten they fold out to, so a
    /// blend that they put over the budget is refused before its keys are prepared.
    #[test]
    fn folded_contours_count_before_a_pair_is_prepared() {
        let line = SubPath::polyline(&[0.0, 4.0, 8.0, 12.0, 16.0, 20.0].map(|y| Point::new(0.0, 40.0 + y)), false);
        let line = Arc::new(Node::path(NodeId(101), PathData::single(line), Default::default()));
        let keys = [(1, line), (2, zigzag(102, 100.0, 6))].map(|(id, member)| Arc::new(Node::group(NodeId(id), vec![member; 25])));
        let drawn = vec![zigzag(3, 50.0, 4); 5];
        let (mut exact, mut short) = (35, 34);
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut exact), Some(()));
        assert_eq!(exact, 0);
        let before = STEP_PAIRS_PREPARED.get();
        assert_eq!(paths_cost(&keys, &[3], &drawn, &mut short), None);
        assert_eq!((short, STEP_PAIRS_PREPARED.get()), (24, before));
    }

    /// The lower bound counts each live shape pair as a member. The samples also count its anchors,
    /// and a refusal charges for the samples it prepares.
    #[test]
    fn refused_group_blends_spend_the_budget_on_samples() {
        let (mut edit, drawn, roles) = two_keys();
        for (key, x) in edit.children_mut().into_iter().flatten().zip([0.0, 100.0]) {
            let mut member = zigzag(key.id.0 + 100, x, 6);
            let NodeKind::Path { path, live, .. } = &mut Arc::make_mut(&mut member).kind else {
                panic!("member path");
            };
            path.subpaths[0].closed = false;
            if x == 0.0 {
                *live = Some(Box::new(vectorcraft_doc::LiveShape::Path { base: path.clone(), radii: vec![], kinds: vec![], radii_relative: false }));
            }
            *key = Arc::new(Node::group(key.id, vec![member; 25]));
        }
        let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
        let mut budget = 31;
        let before = STEP_PAIRS_PREPARED.get();
        for (remaining, prepared) in [(20, 1), (10, 1), (0, 1), (0, 1)] {
            assert!(live_blend(&edit, &drawn, &record, &roles, &mut budget).is_none());
            assert_eq!((budget, STEP_PAIRS_PREPARED.get() - before), (remaining, prepared));
        }
    }

    /// The grid or outline of an envelope and the spine of a blend count in the step that copies them.
    #[test]
    fn the_points_of_envelopes_and_spines_count() {
        let line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(9.0, 9.0)], false);
        let lines = |n: usize| PathData::new(vec![line.clone(); n]);
        let envelope = |kind: EnvelopeKind| {
            let kind = NodeKind::Envelope {
                content: vec![],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Default::default(),
            };
            object_work(&Node::new(NodeId(1), kind))
        };
        let grid = |handles| EnvelopeKind::Mesh { rows: 9, cols: 9, points: vec![Point::ZERO; 100], handles };
        assert_eq!(envelope(grid(vec![])), MEMBER_WORK + 100 * ANCHOR_WORK);
        assert_eq!(envelope(grid(vec![[kurbo::Vec2::ZERO; 4]; 100])), MEMBER_WORK + 200 * ANCHOR_WORK);
        assert_eq!(envelope(EnvelopeKind::TopObject { path: lines(30), corners: None, axes: None }), MEMBER_WORK + 60 * ANCHOR_WORK);
        let spec = Box::new(BlendSpec { spine: Some(lines(30)), ..BlendSpec::default() });
        let blend = Node::new(NodeId(1), NodeKind::Blend { children: vec![], spec });
        assert_eq!(object_work(&blend), MEMBER_WORK + 60 * ANCHOR_WORK);
    }

    /// The anchors a step gains count: a straight line of 50 anchors blended with a closed path of 10 runs
    /// along itself and back, through 98. What is counted for a step is what one that is laid out holds.
    #[test]
    fn the_anchors_that_the_steps_of_a_blend_gain_count() {
        let points: Vec<Point> = (0..50u32).map(|i| Point::new(f64::from(i), 0.0)).collect();
        let open = Arc::new(Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, false)), Default::default()));
        let keys = [open, zigzag(2, 100.0, 10)];
        let (counted, _) = made_step_work(&keys[0], &keys[1]);
        assert_eq!(counted, MEMBER_WORK + 98 * ANCHOR_WORK);
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() };
        let laid: Vec<usize> = blend_expand(&keys, &spec).iter().map(object_work).collect();
        assert_eq!(laid.get(1..4), Some(&[counted; 3][..]));
    }

    /// A step counts as at least as much as it holds, whatever its keys pair: groups of as many
    /// members, one member of long type shared by ten, a square against a group with type, and
    /// groups in groups. The member shared by ten counts ten times.
    #[test]
    fn a_step_counts_as_all_that_it_draws() {
        let square = |id: u64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 40.0, 120.0, 60.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let group = |id: u64, members: Vec<Arc<Node>>| Arc::new(Node::group(NodeId(id), members));
        let long = "W".repeat(100);
        let short = |from: u64, n: u64| (from..from + n).map(|id| words(id, "A")).collect::<Vec<_>>();
        let shared = [group(1, short(100, 10)), group(2, vec![words(200, &long)])];
        assert_eq!(step_work(&shared[0], &shared[1]), MEMBER_WORK + 10 * (OBJECT_WORK + RUN_WORK + 100 * BYTE_WORK));
        let pairs = [
            shared,
            [group(1, short(100, 3)), group(2, vec![words(200, &long), square(201), words(202, "")])],
            [group(1, vec![words(100, &long), square(101)]), square(2)],
            [words(1, &long), square(2)],
            [group(1, vec![group(10, short(100, 4)), square(11)]), group(2, vec![group(20, vec![words(200, &long)]), words(21, "A")])],
        ];
        for (i, [a, b]) in pairs.into_iter().enumerate() {
            let counted = step_work(&a, &b);
            let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..BlendSpec::default() };
            let laid = blend_expand(&[a, b], &spec);
            assert_eq!(laid.len(), 6, "pair {i}");
            for (j, n) in laid.iter().enumerate() {
                assert!(object_work(n) <= counted, "pair {i}, object {j}: {} of {counted}", object_work(n));
            }
        }
    }

    /// A blend that waited for its type takes the place of its drawn steps, under their id and
    /// name, when they agree; when they don't, the steps stay, as they do when it would make another
    /// number of steps at the size it is then drawn at (3 at a distance of 25 points, and none once
    /// the distance is less than the least one). Its own hidden art goes either way, and so do the
    /// bindings of its key objects.
    #[test]
    fn a_waiting_blend_settles_without_its_own_art() {
        let far = Some(BlendSpacing::Distance(25.0));
        for (odd, spacing, grown, live) in [
            ("Word", None, None, true),
            ("Drow", None, None, false),
            ("Word", None, Some(1e-4), true),
            ("Word", far, None, true),
            ("Word", far, Some(10.0), true),
            ("Word", far, Some(1e-4), false),
        ] {
            let (mut edit, mut drawn, roles) = two_type_keys(odd);
            edit.visible = false;
            drawn.name = Some("Words".into());
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            // The parts' ids are past those the document gave out.
            let [edit, drawn] = [edit, drawn].map(|n| doc.insert(Some(layer), usize::MAX, n).map(|_| ()));
            assert_eq!((edit.is_ok(), drawn.is_ok()), (true, true));
            doc.variables.bindings.insert(NodeId(1), Default::default());
            let record = Record { ids: vec!["A".into(), "B".into()], spacing, orientation: None };
            let waiting = TypedBlend { edit: NodeId(10), drawn: NodeId(11), record, roles, slots: vec![NodeId(1), NodeId(2)], wrapped_steps: false };
            let kept = TypedBlends { blends: vec![waiting], budget: 1000, grown }.settle(&mut doc, Some);
            assert_eq!(kept, usize::from(!live), "{odd} {spacing:?} {grown:?}");
            let art = doc.layers[0].children().cloned().unwrap_or_default();
            let [only] = art.as_slice() else { panic!("{odd}: {art:#?}") };
            assert_eq!((only.id, only.name.as_deref(), only.visible), (NodeId(11), Some("Words"), true), "{odd}");
            assert_eq!(matches!(only.kind, NodeKind::Blend { .. }), live, "{odd}");
            assert_eq!(doc.variables.bindings.contains_key(&NodeId(1)), live, "{odd}");
        }
    }

    fn wrap_test_text(id: u64, area: bool) -> Node {
        let mut text = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        if area {
            text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0)) };
        }
        Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
    }

    /// Adds a layer whose id is none of those the blend's parts use.
    fn second_layer(doc: &mut Document) -> NodeId {
        let id = NodeId(60);
        doc.layers.push(Arc::new(Node::layer(id, "Second", vectorcraft_doc::LayerColor::Preset(1))));
        id
    }

    #[test]
    fn earlier_blends_share_the_budget_for_live_wrap() {
        // The five objects of type in each blend cost 18 units to lay out and compare.
        for (budget, second_live) in [(18, false), (36, true)] {
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, wrap_test_text(40, true)).unwrap();
            let mut blends = vec![];
            for base in [0, 100] {
                let (edit, mut drawn, roles) = two_type_keys("Word");
                if base == 100 {
                    drawn.extras_mut().wrap = Some(Default::default());
                }
                let [edit, drawn] = [edit, drawn].map(|mut n| {
                    n.id.0 += base;
                    for c in n.children_mut().into_iter().flatten() {
                        Arc::make_mut(c).id.0 += base;
                    }
                    doc.insert(Some(layer), usize::MAX, n).unwrap()
                });
                let roles = roles.into_iter().map(|(id, role)| (NodeId(id.0 + base), role)).collect();
                let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
                blends.push(TypedBlend { edit, drawn, record, roles, slots: vec![NodeId(base + 1), NodeId(base + 2)], wrapped_steps: false });
            }
            let waiting = TypedBlends { blends, budget, grown: None };
            waiting.wrap_as_live(&mut doc, [], Some);
            assert!(doc.node(NodeId(11)).unwrap().extras().blend_box.is_none());
            assert_eq!(doc.node(NodeId(111)).unwrap().extras().blend_box.is_some(), second_live);
            assert_eq!(waiting.settle(&mut doc, Some), usize::from(!second_live));
            assert!(matches!(doc.node(NodeId(11)).unwrap().kind, NodeKind::Blend { .. }));
            assert_eq!(matches!(doc.node(NodeId(111)).unwrap().kind, NodeKind::Blend { .. }), second_live);
        }
    }

    /// A waiting blend keeps its drawn steps, without its own art, where area type wraps around those
    /// steps by text wrap options that they were read with, and when it is to stay as drawn. It is live
    /// where the options are those of the blend itself or of a group around it, and without area type.
    /// Until it settles, area type wraps around such a blend as around a live one.
    #[test]
    fn a_waiting_blend_keeps_its_steps_where_area_type_wraps_around_them() {
        for (wrap, area, as_drawn, live) in [
            (true, "below", false, false),
            (true, "above", false, true),
            (true, "another layer", false, true),
            (true, "inside", false, true),
            (true, "none", false, true),
            (false, "below", false, true),
            (false, "none", true, false),
        ] {
            for options_of in ["the steps", "the blend", "a group"] {
                let in_group = options_of == "a group";
                if area == "inside" && !in_group {
                    continue;
                }
                let wrapped_steps = wrap && options_of == "the steps";
                let live = live || (!as_drawn && !wrapped_steps);
                let what = format!("wrap {wrap}, options of {options_of}, area type {area}, as drawn {as_drawn}");
                let (edit, mut drawn, roles) = two_type_keys("Word");
                let options = wrap.then(Default::default);
                if !in_group {
                    drawn.extras_mut().wrap = options;
                }
                let mut doc = Document::new(200.0, 100.0);
                let layer = doc.layers[0].id;
                if area == "below" {
                    doc.insert(Some(layer), usize::MAX, wrap_test_text(40, true)).unwrap();
                } else if matches!(area, "above" | "another layer") {
                    doc.insert(Some(layer), usize::MAX, wrap_test_text(42, false)).unwrap();
                }
                let mut art = vec![edit, drawn];
                if in_group {
                    if area == "inside" {
                        art.insert(0, wrap_test_text(40, true));
                    }
                    let mut group = Node::group(NodeId(41), art.into_iter().map(Arc::new).collect());
                    group.extras_mut().wrap = options;
                    art = vec![group];
                }
                for n in art {
                    doc.insert(Some(layer), usize::MAX, n).unwrap();
                }
                if matches!(area, "above" | "another layer") {
                    let layer = if area == "above" { layer } else { second_layer(&mut doc) };
                    doc.insert(Some(layer), usize::MAX, wrap_test_text(40, true)).unwrap();
                }
                let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
                let waiting = TypedBlend { edit: NodeId(10), drawn: NodeId(11), record, roles, slots: vec![NodeId(1), NodeId(2)], wrapped_steps };
                let waiting = TypedBlends { blends: vec![waiting], budget: 1000, grown: None };
                waiting.wrap_as_live(&mut doc, [], Some);
                assert_eq!(waiting.wraps_as_live(&doc), wrap && !wrapped_steps && area == "below", "{what}");
                let wrap_bounds = doc.node(NodeId(11)).unwrap().extras().blend_box;
                let waiting = if as_drawn { waiting.left_as_drawn() } else { waiting };
                assert_eq!(waiting.settle(&mut doc, Some), usize::from(!live), "{what}");
                if let Some(bounds) = wrap_bounds {
                    assert_eq!(doc.node(NodeId(11)).unwrap().geometric_bounds(), Some(bounds), "{what}");
                }
                assert_eq!(doc.node(NodeId(11)).map(|n| n.extras().blend_box), Some(None), "{what}");
                assert!(doc.node(NodeId(10)).is_none(), "{what}");
                assert_eq!(doc.node(NodeId(11)).map(|n| matches!(n.kind, NodeKind::Blend { .. })), Some(live), "{what}");
            }
        }
    }

    /// A waiting blend of area type below another wrap object keeps its drawn steps, since their type wraps
    /// around that object. Area type below the blend wraps around the steps before and after the blend
    /// settles, and around one box both times when nothing is above the blend.
    #[test]
    fn a_waiting_blend_whose_own_type_wraps_keeps_its_steps() {
        for (wrap_above, outlines) in [(false, vec![1]), (true, vec![5, 1])] {
            let (mut edit, mut drawn, roles) = two_type_keys("Word");
            for n in edit.children_mut().into_iter().chain(drawn.children_mut()).flatten() {
                let NodeKind::Text(t) = &mut Arc::make_mut(n).kind else { panic!("type") };
                t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0)) };
            }
            edit.visible = false;
            drawn.extras_mut().wrap = Some(Default::default());
            let mut square = Node::path(NodeId(30), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            square.extras_mut().wrap = wrap_above.then(Default::default);
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            for n in [wrap_test_text(40, true), edit, drawn, square] {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            let waiting = TypedBlend { edit: NodeId(10), drawn: NodeId(11), record, roles, slots: vec![NodeId(1), NodeId(2)], wrapped_steps: false };
            let waiting = TypedBlends { blends: vec![waiting], budget: 1000, grown: None };
            // The outlines in each wrap shape of the area type below the blend.
            let around = |doc: &mut Document| -> Vec<usize> {
                vectorcraft_doc::text::resolve_wrap(None, doc);
                let Some(NodeKind::Text(t)) = doc.node(NodeId(40)).map(|n| &n.kind) else { panic!("the area type") };
                t.wrap.iter().map(|w| w.path.subpaths.len()).collect()
            };
            waiting.wrap_as_live(&mut doc, [], Some);
            assert_eq!(waiting.wraps_as_live(&doc), !wrap_above);
            let compared = around(&mut doc);
            assert_eq!(waiting.settle(&mut doc, Some), usize::from(wrap_above));
            assert_eq!(doc.node(NodeId(11)).map(|n| matches!(n.kind, NodeKind::Blend { .. })), Some(!wrap_above));
            assert_eq!([compared, around(&mut doc)], [outlines.clone(), outlines]);
        }
    }

    /// Area type wraps around the wrap objects above it in its top-level layer. Type above such an object or in
    /// another layer does not, and neither does type above it in a group with options.
    #[test]
    fn area_type_wraps_only_around_the_objects_above_it_in_its_layer() {
        let wrap = |mut n: Node| {
            n.extras_mut().wrap = Some(Default::default());
            n
        };
        let rect = |side| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side));
        let square = || wrap(Node::path(NodeId(41), rect(10.0), Default::default()));
        let text = || {
            let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
            t.kind = TextKind::Area { frame: rect(50.0) };
            Node::new(NodeId(40), NodeKind::Text(Box::new(t)))
        };
        let group = |art: Vec<Node>| wrap(Node::group(NodeId(42), art.into_iter().map(Arc::new).collect()));
        let cases = [
            ("type below", vec![vec![text(), square()]], vec![NodeId(41)]),
            ("type above", vec![vec![square(), text()]], vec![]),
            ("type in the layer below", vec![vec![text()], vec![square()]], vec![]),
            ("type below a group", vec![vec![text(), group(vec![square()])]], vec![NodeId(41), NodeId(42)]),
            ("type above in a group", vec![vec![group(vec![square(), text()])]], vec![]),
        ];
        for (what, layers, wrapped) in cases {
            let mut doc = Document::new(200.0, 100.0);
            doc.layers = (50..)
                .zip(layers)
                .map(|(id, art)| {
                    let mut layer = Node::layer(NodeId(id), "", vectorcraft_doc::LayerColor::Preset(0));
                    layer.children_mut().unwrap().extend(art.into_iter().map(Arc::new));
                    Arc::new(layer)
                })
                .collect();
            let sources: HashSet<NodeId> = vectorcraft_doc::text::wrap_ids_with_area_type_below(&doc).collect();
            let wraps = |id: &NodeId| doc.node(*id).is_some_and(|n| wraps_drawn(&doc, n, &sources));
            let found: Vec<_> = [NodeId(41), NodeId(42)].into_iter().filter(wraps).collect();
            assert_eq!(found, wrapped, "{what}");
        }
    }

    /// A waiting blend takes the text wrap options its drawn steps share. The steps stay where area
    /// type wraps around them or only some of the steps have options.
    #[test]
    fn a_waiting_blend_takes_the_text_wrap_options_its_steps_share() {
        let options = Some(vectorcraft_doc::TextWrap { offset: 3.0, invert: false });
        for (steps, nested, area, live) in [
            (5, false, "none", true),
            (5, false, "below", false),
            (5, true, "below", false),
            (5, true, "above", true),
            (5, true, "another layer", true),
            (1, false, "none", false),
            (1, true, "none", false),
            (0, false, "below", true),
        ] {
            let what = format!("options on {steps} steps, nested {nested}, area type {area}");
            let (edit, mut drawn, roles) = two_type_keys("Word");
            assert_eq!(drawn.children().map(Vec::len), Some(5));
            for step in drawn.children_mut().into_iter().flatten().take(steps) {
                Arc::make_mut(step).extras_mut().wrap = options;
                if nested {
                    *step = Arc::new(Node::group(NodeId(step.id.0 + 100), vec![step.clone()]));
                }
            }
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            if area != "none" {
                doc.insert(Some(layer), usize::MAX, wrap_test_text(40, area == "below")).unwrap();
            }
            for n in [edit, drawn] {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            if matches!(area, "above" | "another layer") {
                let layer = if area == "above" { layer } else { second_layer(&mut doc) };
                doc.insert(Some(layer), usize::MAX, wrap_test_text(41, true)).unwrap();
            }
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            let (slots, wrapped_steps) = (vec![NodeId(1), NodeId(2)], steps > 0);
            let waiting = TypedBlend { edit: NodeId(10), drawn: NodeId(11), record, roles, slots, wrapped_steps };
            assert_eq!(TypedBlends { blends: vec![waiting], budget: 1000, grown: None }.settle(&mut doc, Some), usize::from(!live), "{what}");
            let made = doc.node(NodeId(11)).unwrap();
            assert_eq!(matches!(made.kind, NodeKind::Blend { .. }), live, "{what}");
            assert_eq!(made.extras().wrap, options.filter(|_| live && steps > 0), "{what}");
        }
    }

    /// A waiting blend keeps its drawn steps when an asset or variable holds a step. Area type
    /// wraps around those steps even while the variable binding waits to be installed.
    #[test]
    fn a_waiting_blend_with_a_step_in_an_asset_or_variable_keeps_its_steps() {
        for (held, live, variable) in [(NodeId(22), false), (NodeId(11), true), (NodeId(30), true)]
            .into_iter()
            .flat_map(|(held, live)| [(held, live, false), (held, live, true)])
        {
            let (edit, mut drawn, roles) = two_type_keys("Word");
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            let other = Node::path(NodeId(30), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            drawn.extras_mut().wrap = Some(Default::default());
            for n in [wrap_test_text(40, true), edit, drawn, other] {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            assert!(doc.node(held).is_some(), "{held:?}");
            if !variable {
                doc.assets.push(vectorcraft_doc::ExportAsset { id: 50, name: "Asset 1".into(), nodes: vec![held], format_3d: None });
            }
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            let waiting = TypedBlend { edit: NodeId(10), drawn: NodeId(11), record, roles, slots: vec![NodeId(1), NodeId(2)], wrapped_steps: false };
            let waiting = TypedBlends { blends: vec![waiting], budget: 1000, grown: None };
            waiting.wrap_as_live(&mut doc, variable.then_some(held), Some);
            assert_eq!(waiting.wraps_as_live(&doc), live, "{held:?}");
            if variable {
                doc.variables.bindings.insert(held, Default::default());
            }
            assert_eq!(waiting.settle(&mut doc, Some), usize::from(!live), "{held:?}");
            assert_eq!(doc.node(NodeId(11)).map(|n| matches!(n.kind, NodeKind::Blend { .. })), Some(live), "{held:?}");
            if variable {
                assert!(doc.variables.bindings.contains_key(&held), "{held:?}");
            } else {
                doc.prune_assets();
                assert_eq!(doc.assets.iter().map(|a| a.nodes.clone()).collect::<Vec<_>>(), [vec![held]]);
            }
        }
    }

    /// Only blends whose drawn steps were removed stop waiting.
    #[test]
    fn removed_drawn_steps_stop_waiting_for_type() {
        let make = |base| {
            let (_, _, roles) = two_type_keys("Drow");
            let roles = roles.into_iter().map(|(id, role)| (NodeId(id.0 + base), role)).collect();
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            let slots = vec![NodeId(base + 1), NodeId(base + 2)];
            TypedBlend { edit: NodeId(base + 10), drawn: NodeId(base + 11), record, roles, slots, wrapped_steps: false }
        };
        let mut blends = TypedBlends { blends: vec![make(0), make(100)], ..Default::default() };
        blends.discard_removed(&HashSet::from([NodeId(11)]));
        assert_eq!(blends.steps_and_keys().collect::<Vec<_>>(), [(NodeId(111), NodeId(110))]);
        assert_eq!(blends.slots(), HashSet::from([NodeId(101), NodeId(102)]));
    }

    /// The ids of the own art of blends that keep their steps leave the text threads and bindings,
    /// each entry of which is looked at once for all the blends together.
    #[test]
    fn threads_and_bindings_are_looked_at_once_for_all_blends() {
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let mut blends = vec![];
        for base in (1..=8u64).map(|i| 1_000 * i) {
            let (edit, drawn, roles) = two_type_keys("Drow");
            let [edit, drawn] = [edit, drawn].map(|mut n| {
                n.id.0 += base;
                for c in n.children_mut().into_iter().flatten() {
                    Arc::make_mut(c).id.0 += base;
                }
                doc.insert(Some(layer), usize::MAX, n).unwrap()
            });
            let roles = roles.into_iter().map(|(id, role)| (NodeId(id.0 + base), role)).collect();
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: None };
            blends.push(TypedBlend { edit, drawn, record, roles, slots: vec![NodeId(base + 1), NodeId(base + 2)], wrapped_steps: false });
            doc.variables.bindings.insert(NodeId(base + 1), Default::default());
        }
        for i in 0..20 {
            doc.text_threads.push(vec![NodeId(50_000 + 2 * i), NodeId(50_001 + 2 * i)]);
            doc.variables.bindings.insert(NodeId(60_000 + i), Default::default());
        }
        let others = doc.text_threads.clone();
        // A key object threaded with one frame elsewhere, and one threaded with two.
        doc.text_threads.push(vec![NodeId(1_001), NodeId(70_000)]);
        doc.text_threads.push(vec![NodeId(2_001), NodeId(70_001), NodeId(70_002)]);
        let entries = doc.text_threads.iter().map(Vec::len).sum::<usize>() + doc.variables.bindings.len();
        assert_eq!(entries, 73);
        let before = FORGET_LOOKUPS.get();
        assert_eq!(TypedBlends { blends, budget: 1_000, grown: None }.settle(&mut doc, Some), 8);
        assert_eq!(FORGET_LOOKUPS.get() - before, entries);
        assert_eq!(doc.layers[0].children().map(Vec::len), Some(8), "the drawn steps alone");
        assert_eq!(doc.text_threads, [others, vec![vec![NodeId(70_001), NodeId(70_002)]]].concat());
        assert_eq!(doc.variables.bindings.keys().map(|id| id.0).collect::<Vec<_>>(), (60_000..60_020).collect::<Vec<u64>>());
    }

    /// A distance longer than the keys are apart lays out no steps: a blend drawn as its two keys
    /// alone comes in live with that distance, and one of Specified Steps drawn that way doesn't.
    #[test]
    fn a_distance_past_the_keys_lays_out_no_steps() {
        let (edit, drawn, roles) = two_keys();
        let NodeKind::Group { children, .. } = &drawn.kind else { panic!("a group") };
        let keys_alone = [children[0].clone(), children[4].clone()];
        let drawn = Node::new(NodeId(11), NodeKind::Group { children: keys_alone.to_vec(), clip: false });
        let far = Record { ids: vec!["A".into(), "B".into()], spacing: Some(BlendSpacing::Distance(150.0)), orientation: None };
        let mut budget = 10;
        let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &far, &roles, &mut budget) else { panic!("a live blend") };
        assert_eq!(spec.spacing, BlendSpacing::Distance(150.0));
        assert_eq!(budget, 6);
        let steps = Record { spacing: None, ..far };
        assert!(live_blend(&edit, &drawn, &steps, &roles, &mut budget).is_none());
        assert_eq!(budget, 6);
    }

    /// Word 5 names the orientation: 0 Align to Page, a 32-bit float of 8 or more (8 and an angle)
    /// Align to Path; any other value names none, and a record too short to hold it names none.
    #[test]
    fn records_say_their_orientation() {
        let magic = u32::from_le_bytes(*b"DCBA");
        let words = |w5: u32| {
            [magic, 1, 50f32.to_bits(), 0, 3, w5, 'C' as u32, 0, 0, 1, 2, 'A' as u32, 0, 0, u32::MAX, u32::MAX, 0, 'B' as u32, 0, 1f32.to_bits()]
                .into_iter()
                .chain([u32::MAX, u32::MAX, 3])
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let orientation = |w5: u32| record(&words(w5)).map(|r| r.orientation);
        assert_eq!(orientation(0), Some(Some(BlendOrientation::AlignToPage)));
        assert_eq!(orientation(8f32.to_bits()), Some(Some(BlendOrientation::AlignToPath)));
        assert_eq!(orientation(11.141593f32.to_bits()), Some(Some(BlendOrientation::AlignToPath)));
        for other in [1f32.to_bits(), 7.9f32.to_bits(), (-9f32).to_bits(), f32::NAN.to_bits(), f32::INFINITY.to_bits()] {
            assert_eq!(orientation(other), Some(None), "{other:#x}");
        }
    }

    /// On a level straight spine both orientations lay two squares' steps out alike: the blend takes
    /// the record's orientation, and Align to Page when the record names none.
    #[test]
    fn the_records_orientation_is_kept_where_both_lay_out_alike() {
        let (edit, drawn, roles) = two_keys();
        for (named, want) in [
            (Some(BlendOrientation::AlignToPath), BlendOrientation::AlignToPath),
            (Some(BlendOrientation::AlignToPage), BlendOrientation::AlignToPage),
            (None, BlendOrientation::AlignToPage),
        ] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: named };
            let mut budget = 10;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, want, "{named:?}");
        }
    }

    /// Steps filled with a gradient match those drawn in the same colors, fitted to the object or
    /// placed there, and none with other colors, turned, at half opacity or in one color.
    #[test]
    fn gradient_steps_are_compared_by_their_colors() {
        use vectorcraft_color::{Gradient, GradientKind, GradientStop};
        let circle = |fill: Paint| {
            let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
            Node::path(NodeId(0), path, Appearance::basic(fill, Paint::None, 0.0))
        };
        let red = Color::rgb(1.0, 0.0, 0.0);
        let ramp = |to: Color, angle: f64, opacity: f32| {
            let stops = vec![GradientStop::new(0.0, red), GradientStop { opacity, ..GradientStop::new(1.0, to) }];
            GradientPaint { angle, ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }
        };
        let of = |g: GradientPaint| circle(Paint::Gradient(Box::new(g)));
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let laid = [of(ramp(blue, 0.0, 1.0))];
        let matches = |drawn: Node| [false, true].map(|turned| how_far(&laid, &[drawn_as(&drawn).unwrap()], turned).is_some());
        let mut placed = ramp(blue, 0.0, 1.0);
        placed.pin(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        let cases = [
            ("the same", of(ramp(blue, 0.0, 1.0)), true),
            ("placed", of(placed), true),
            ("to green", of(ramp(Color::rgb(0.0, 1.0, 0.0), 0.0, 1.0)), false),
            ("turned", of(ramp(blue, 90.0, 1.0)), false),
            ("half opaque", of(ramp(blue, 0.0, 0.5)), false),
            ("one color", circle(Paint::solid(red)), false),
        ];
        for (what, drawn, same) in cases {
            assert_eq!(matches(drawn), [same; 2], "{what}");
        }
    }

    /// Gradients with a narrow band match only where both have it in the same place, though none of the
    /// nine places compared in every gradient is on a band. A placed gradient still matches a fitted one.
    #[test]
    fn gradient_steps_with_a_band_elsewhere_do_not_match() {
        use vectorcraft_color::{Gradient, GradientKind, GradientStop};
        let bounds = craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0);
        let banded = |kind: GradientKind, spread: GradientSpread, from: f32| {
            let white = Color::rgb(1.0, 1.0, 1.0);
            let stops = [(0.0, Color::BLACK), (from, Color::BLACK), (from, white), (from + 0.05, white), (from + 0.05, Color::BLACK)];
            let mut g = Gradient::new(kind, stops.into_iter().map(|(at, color)| GradientStop::new(at, color)).collect());
            g.spread = spread;
            GradientPaint::new(g)
        };
        let filled = |g: GradientPaint| {
            let path = craft_geom::shapes::rectangle(bounds);
            Node::path(NodeId(0), path, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0))
        };
        let matches = |a: &GradientPaint, b: &GradientPaint| how_far(&[filled(a.clone())], &[drawn_as(&filled(b.clone())).unwrap()], true).is_some();
        // The bands of the linear gradients lie between the nine places.
        let [here, there] = [0.2, 0.65].map(|from| banded(GradientKind::Linear, GradientSpread::Pad, from));
        assert!(same_fill(fill(&filled(here.clone())), fill(&filled(there))));
        for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
            for spread in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
                let [here, there] = [0.2, 0.65].map(|from| banded(kind, spread, from));
                let mut placed = here.clone();
                placed.pin(bounds);
                assert!(matches(&here, &placed) && matches(&placed, &here), "{kind:?}, {spread:?}");
                assert!(!matches(&here, &there) && !matches(&there, &placed), "{kind:?}, {spread:?}");
            }
        }
        // Alike in what they show, though one has a stop more.
        let mut split = here.clone();
        split.gradient.stops.insert(1, GradientStop::new(0.1, Color::BLACK));
        assert!(matches(&here, &split) && matches(&split, &here));
        // Of a wide band only the end is on the object, where the gradient starts to its left.
        let edge = |to: f32| {
            let white = Color::rgb(1.0, 1.0, 1.0);
            let stops = [(0.0, white), (to, white), (to, Color::BLACK), (1.0, Color::BLACK)];
            let stops = stops.into_iter().map(|(at, color)| GradientStop::new(at, color)).collect();
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
            g.pin(craft_geom::Rect::new(-60.0, 0.0, 40.0, 40.0));
            g
        };
        // The band ends 1.5 points into the object, before the first of the nine places at 1.6, and
        // outside the object.
        let (shown, hidden) = (edge(0.615), edge(0.5));
        assert!(same_fill(fill(&filled(shown.clone())), fill(&filled(hidden.clone()))));
        assert!(matches(&shown, &shown) && !matches(&shown, &hidden) && !matches(&hidden, &shown));
        // A band 1.6 points wide on a ramp of 20,000 points counts, however narrow its stops are.
        let striped = |from: f32| {
            let white = Color::rgb(1.0, 1.0, 1.0);
            let stops = [(0.0, Color::BLACK), (from, Color::BLACK), (from, white), (from + 0.000_08, white), (from + 0.000_08, Color::BLACK)];
            let stops = stops.into_iter().map(|(at, color)| GradientStop::new(at, color)).collect();
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20_000.0, 40.0));
            let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            Node::path(NodeId(0), path, Appearance::basic(fill, Paint::None, 0.0))
        };
        let work = Cell::new(MAX_STRETCH_WORK);
        let same = |a: &Node, b: &Node, left: &Cell<usize>| same_stretches(compared_gradient(a), compared_gradient(b), left);
        assert!(same(&striped(0.2), &striped(0.2), &work) && !same(&striped(0.2), &striped(0.3), &work));
        // Gradients that are the same take only a look at their 502 stops, and others need more.
        let stops = (0..=250u8).map(|i| GradientStop::new(f32::from(i) / 250.0, Color::rgb8(i, 0, 0))).collect();
        let long = filled(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)));
        assert!(same(&long, &long, &Cell::new(502)) && !same(&long, &long, &Cell::new(501)));
        let banded = [filled(here), filled(split)];
        assert!(same(&banded[0], &banded[1], &Cell::new(11 * (1 + STRETCH_WORK))));
        assert!(!same(&banded[0], &banded[1], &Cell::new(11 * STRETCH_WORK)));
    }

    /// The gradient and the bounds of each step are found once, however many steps in the same place it is
    /// compared with.
    #[test]
    fn crowded_gradient_steps_are_measured_once() {
        let step = || {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
            let gradient = GradientPaint::new(vectorcraft_color::Gradient::default());
            Node::path(NodeId(0), path, Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 0.0))
        };
        let steps: Vec<Node> = (0..20).map(|_| step()).collect();
        let before = GRADIENTS_PLACED.get();
        let drawn: Vec<Drawn> = steps.iter().map(|n| drawn_as(n).unwrap()).collect();
        assert!(how_far(&steps, &drawn, false).is_some());
        assert_eq!(GRADIENTS_PLACED.get() - before, 40);
    }

    /// Two drawn steps on one laid object don't both match it: each laid object matches one drawn
    /// one, so a drawing the blend doesn't lay out isn't taken for it.
    #[test]
    fn each_laid_step_matches_one_drawn_step() {
        let square = |x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(NodeId(0), path, Default::default())
        };
        // `laid` against the objects `drawn` as the check compares them.
        let check = |laid: &[Node], drawn: &[Node], turned: bool| {
            let drawn: Vec<Drawn> = drawn.iter().map(|d| drawn_as(d).expect("bounds")).collect();
            how_far(laid, &drawn, turned)
        };
        let laid = [square(0.0), square(50.0)];
        assert!(check(&laid, &[square(0.0), square(50.0)], true).is_some());
        assert!(check(&laid, &[square(0.0), square(0.1)], false).is_none(), "both drawn steps near the first laid one");
        // Sizes and outlines count only when asked for: a wider rectangle with the same center, and
        // a triangle turned a half turn.
        let wide = |x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x - 5.0, 2.5, x + 15.0, 7.5));
            Node::path(NodeId(0), path, Default::default())
        };
        assert!(check(&laid, &[wide(0.0), wide(50.0)], false).is_some());
        assert!(check(&laid, &[wide(0.0), wide(50.0)], true).is_none());
        // Steps on one center match by their size, in whichever order they are drawn.
        let big = |x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x - 5.0, -5.0, x + 15.0, 15.0));
            Node::path(NodeId(0), path, Default::default())
        };
        assert!(check(&[square(0.0), big(0.0)], &[big(0.0), square(0.0)], true).is_some());
        // A group's members in close reds match in whichever order they are drawn.
        let reds = |x: f64, order: [usize; 3]| {
            let member = |k: usize| {
                let left = x + k as f64 * 10.0;
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(left, 0.0, left + 8.0, 8.0));
                let red = [0.25, 0.265, 0.28].get(k).copied().unwrap_or(0.0);
                Arc::new(Node::path(NodeId(0), path, vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(red, 0.0, 0.0)), Paint::None, 0.0)))
            };
            Node::group(NodeId(0), order.iter().map(|k| member(*k)).collect())
        };
        assert!(check(&[reds(0.0, [0, 1, 2]), reds(50.0, [0, 1, 2])], &[reds(0.0, [1, 0, 2]), reds(50.0, [1, 0, 2])], true).is_some());
        // A triangle turned a half turn has its anchors elsewhere.
        let polygon = |points: &[Point]| Node::path(NodeId(0), PathData::single(SubPath::polyline(points, true)), Default::default());
        let triangle = |x: f64, turn: f64| {
            let mut n = polygon(&[Point::new(x, 0.0), Point::new(x, 10.0), Point::new(x + 10.0, 5.0)]);
            n.transform(craft_geom::Affine::rotate_about(turn, Point::new(x + 5.0, 5.0)), false);
            n
        };
        let laid = [triangle(0.0, 0.0), triangle(50.0, 0.0)];
        let turned = |x: f64| triangle(x, std::f64::consts::PI);
        assert!(check(&laid, &[turned(0.0), turned(50.0)], false).is_some());
        assert!(check(&laid, &[turned(0.0), turned(50.0)], true).is_none());
        // So has one in a group, filled with a gradient, which the check compares by its outline.
        let graded = |x: f64, turn: f64| {
            let mut t = triangle(x, turn);
            let gradient = vectorcraft_color::gradient::GradientPaint::new(vectorcraft_color::gradient::Gradient::default());
            t.appearance.set_fill(Paint::Gradient(Box::new(gradient)));
            Node::group(NodeId(0), vec![Arc::new(t)])
        };
        let in_groups = [graded(0.0, 0.0), graded(50.0, 0.0)];
        assert!(check(&in_groups, &[graded(0.0, 0.0), graded(50.0, 0.0)], true).is_some());
        assert!(check(&in_groups, &[graded(0.0, std::f64::consts::PI), graded(50.0, std::f64::consts::PI)], true).is_none());
        // The same triangle drawn from another of its anchors matches.
        let shifted = |x: f64| polygon(&[Point::new(x + 10.0, 5.0), Point::new(x, 0.0), Point::new(x, 10.0)]);
        assert!(check(&laid, &[shifted(0.0), shifted(50.0)], true).is_some());
        // So does the same triangle drawn with another anchor on one of its sides.
        let split = |x: f64| polygon(&[Point::new(x, 0.0), Point::new(x, 5.0), Point::new(x, 10.0), Point::new(x + 10.0, 5.0)]);
        assert!(check(&laid, &[split(0.0), split(50.0)], true).is_some());
        // A square with its top side bent inward has the same corners as its half turn, whose bent
        // side is at the bottom: the points along its sides tell them apart.
        let bent = |x: f64, turn: f64| {
            let (tl, tr) = (Point::new(x, 0.0), Point::new(x + 10.0, 0.0));
            let anchors = vec![
                craft_geom::Anchor::with_handles(tl, tl, Point::new(x + 3.0, 4.0)),
                craft_geom::Anchor::with_handles(tr, Point::new(x + 7.0, 4.0), tr),
                craft_geom::Anchor::corner(Point::new(x + 10.0, 10.0)),
                craft_geom::Anchor::corner(Point::new(x, 10.0)),
            ];
            let mut n = Node::path(NodeId(0), PathData::single(SubPath::new(anchors, true)), Default::default());
            n.transform(craft_geom::Affine::rotate_about(turn, Point::new(x + 5.0, 5.0)), false);
            n
        };
        let upright = [bent(0.0, 0.0), bent(50.0, 0.0)];
        assert!(check(&upright, &[bent(0.0, 0.0), bent(50.0, 0.0)], true).is_some());
        let half = std::f64::consts::PI;
        assert!(check(&upright, &[bent(0.0, half), bent(50.0, half)], false).is_some());
        assert!(check(&upright, &[bent(0.0, half), bent(50.0, half)], true).is_none(), "the bent side at the bottom");
        // Past the limit of outlines compared, the last object is still among them.
        let row = |last: Node| {
            let mut row: Vec<Node> = (0..MAX_OUTLINE_CHECKS).map(|i| square(20.0 * i as f64)).collect();
            row.push(last);
            row
        };
        let end = 20.0 * MAX_OUTLINE_CHECKS as f64;
        assert!(check(&row(bent(end, 0.0)), &row(bent(end, 0.0)), true).is_some());
        assert!(check(&row(bent(end, 0.0)), &row(bent(end, half)), true).is_none(), "the last one turned");
        // A hundred steps crowded within the tolerance of each other match their drawn copies:
        // each drawn one is compared with the nearest laid one first.
        let crowd = |turn: f64| (0..100u32).map(|i| triangle(0.4 * f64::from(i) / 99.0, turn)).collect::<Vec<_>>();
        assert!(check(&crowd(0.0), &crowd(0.0), true).is_some());
        assert!(check(&crowd(0.0), &crowd(half), true).is_none(), "the crowd turned");
        // A compound path matches with its contours in another order, and not turned a half turn.
        let pair = |x: f64, flip: bool, turn: f64| {
            let a = SubPath::polyline(&[Point::new(x, 0.0), Point::new(x, 4.0), Point::new(x + 10.0, 2.0)], true);
            let b = SubPath::polyline(&[Point::new(x, 6.0), Point::new(x, 10.0), Point::new(x + 4.0, 8.0)], true);
            let subpaths = if flip { vec![b, a] } else { vec![a, b] };
            let mut n = Node::path(NodeId(0), PathData::new(subpaths), Default::default());
            n.transform(craft_geom::Affine::rotate_about(turn, Point::new(x + 5.0, 5.0)), false);
            n
        };
        let laid = [pair(0.0, false, 0.0), pair(50.0, false, 0.0)];
        assert!(check(&laid, &[pair(0.0, true, 0.0), pair(50.0, true, 0.0)], true).is_some());
        assert!(check(&laid, &[pair(0.0, true, std::f64::consts::PI), pair(50.0, true, std::f64::consts::PI)], true).is_none());
        // A lone anchor in a path draws nothing: the same path with one matches itself.
        let dotted = |x: f64| {
            let triangle = SubPath::polyline(&[Point::new(x, 0.0), Point::new(x, 10.0), Point::new(x + 10.0, 5.0)], true);
            let dot = SubPath::polyline(&[Point::new(x + 3.0, 5.0)], false);
            Node::path(NodeId(0), PathData::new(vec![triangle, dot]), Default::default())
        };
        assert!(check(&[dotted(0.0), dotted(50.0)], &[dotted(0.0), dotted(50.0)], true).is_some());
        // A live blend draws more than its keys: one is compared with its drawn copy by size alone.
        let blend = |x: f64| {
            let keys = vec![Arc::new(triangle(x, 0.0)), Arc::new(triangle(x, 0.0))];
            Node::new(NodeId(0), NodeKind::Blend { children: keys, spec: Box::default() })
        };
        let expanded = |x: f64| {
            let inside = SubPath::polyline(&[Point::new(x + 3.0, 4.0), Point::new(x + 3.0, 6.0)], false);
            let inside = Node::path(NodeId(0), PathData::single(inside), Default::default());
            Node::group(NodeId(0), vec![Arc::new(triangle(x, 0.0)), Arc::new(inside)])
        };
        assert!(check(&[blend(0.0), blend(50.0)], &[expanded(0.0), expanded(50.0)], true).is_some());
        // Coordinates far out don't overflow the grid.
        let far = [square(1e300), square(-1e300)];
        let _ = check(&far, &[square(1e300), square(-1e300)], false);
    }

    /// The objects, keys included, that a blend of `keys` with `steps` steps between them lays out
    /// on `spine` with `orientation`, as a file draws them.
    fn laid_out(keys: &[Arc<Node>], spine: &PathData, steps: u32, orientation: BlendOrientation) -> Node {
        let key_anchors = on_spine(keys, spine).expect("the keys sit on the spine's anchors");
        let spec = BlendSpec { spacing: BlendSpacing::Steps(steps), spine: Some(spine.clone()), key_anchors, orientation, ..BlendSpec::default() };
        let children = blend_expand(keys, &spec).into_iter().map(Arc::new).collect();
        Node::new(NodeId(11), NodeKind::Group { children, clip: false })
    }

    /// Rectangles at the corners of an L, with no spine written and a record that names them from the
    /// last to the first. A record of Align to Page gives a blend with no spine of its own. Where the
    /// steps are drawn turned along the lines, the blend is Align to Path on the lines as the record
    /// runs them, though the record says Align to Page.
    #[test]
    fn keys_named_backwards_keep_their_line_only_for_turned_steps() {
        let rect = |id: u64, x: f64, y: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 20.0, y + 10.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let keys = [rect(1, 0.0, 0.0), rect(2, 100.0, 0.0), rect(3, 100.0, 100.0)];
        let line = PathData::single(SubPath::polyline(&[Point::new(110.0, 105.0), Point::new(110.0, 5.0), Point::new(10.0, 5.0)], false));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: keys.to_vec(), clip: false });
        let named = |id: &str| ("K".to_string(), Some(id.to_string()));
        let roles = Roles::from([(NodeId(1), named("A")), (NodeId(2), named("B")), (NodeId(3), named("C"))]);
        for (drawn_as, spine, key_anchors) in
            [(BlendOrientation::AlignToPage, None, vec![]), (BlendOrientation::AlignToPath, Some(line.clone()), vec![2, 1, 0])]
        {
            let drawn = laid_out(&keys, &line, 2, drawn_as);
            let ids = ["C", "B", "A"].map(String::from).to_vec();
            let record = Record { ids, spacing: None, orientation: Some(BlendOrientation::AlignToPage) };
            let mut budget = MAX_BLEND_OBJECTS;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!((spec.orientation, spec.spine, spec.key_anchors), (drawn_as, spine, key_anchors));
        }
    }

    /// A page-aligned blend with concentric keys stays live when its record names them backwards.
    #[test]
    fn keys_named_backwards_at_one_center_stay_live_without_a_spine() {
        let rect = |id, half_width: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(-half_width, -5.0, half_width, 5.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let keys = [rect(1, 10.0), rect(2, 30.0)];
        let edit = Node::new(NodeId(10), NodeKind::Group { children: keys.to_vec(), clip: false });
        let named = |id: &str| ("K".to_string(), Some(id.to_string()));
        let roles = Roles::from([(NodeId(1), named("A")), (NodeId(2), named("B"))]);
        let orientation = BlendOrientation::AlignToPage;
        let record = Record { ids: ["B", "A"].map(String::from).to_vec(), spacing: None, orientation: Some(orientation) };
        let line = straight_spine(&keys, &record.ids, &roles).expect("a line between the key centers");
        assert_eq!(on_spine(&keys, &line), None);

        let spacing = BlendSpacing::Steps(1);
        let steps = blend_expand(&keys, &BlendSpec { spacing, orientation, ..Default::default() });
        let [first, middle, last] = steps.as_slice() else { panic!("two keys and a step") };
        let width = |node: &Node| node.geometric_bounds().unwrap().width();
        assert!(width(first) < width(middle) && width(middle) < width(last));
        let drawn = Node::group(NodeId(11), steps.into_iter().map(Arc::new).collect());
        let mut budget = MAX_BLEND_OBJECTS;
        let Some(NodeKind::Blend { children, spec }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
        assert_eq!(children.iter().map(|key| key.id).collect::<Vec<_>>(), [NodeId(1), NodeId(2)]);
        assert_eq!((spec.spacing, spec.orientation, spec.spine, spec.key_anchors), (spacing, orientation, None, vec![]));
    }

    /// A backwards distance blend keeps its spine when the drawn count needs it.
    /// It stays drawn when neither layout gives that count.
    #[test]
    fn keys_named_backwards_keep_the_line_that_matches_the_drawn_count() {
        let rect = |id, x, y, half_width| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x - half_width, y - 5.0, x + half_width, y + 5.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let keys = [rect(1, 10.0, 5.0, 10.0), rect(2, 110.0, 5.0, 50.0), rect(3, 110.0, 105.0, 50.0)];
        let line = PathData::single(SubPath::polyline(&[Point::new(110.0, 105.0), Point::new(110.0, 5.0), Point::new(10.0, 5.0)], false));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: keys.to_vec(), clip: false });
        let named = |id: &str| ("K".to_string(), Some(id.to_string()));
        let roles = Roles::from([(NodeId(1), named("A")), (NodeId(2), named("B")), (NodeId(3), named("C"))]);
        // Each span on the line gives 100 / 20 minus 1, or four steps.
        // The first span without it gives 140 / 20 minus 1, or six steps.
        let spacing = BlendSpacing::Distance(20.0);
        let drawn = laid_out(&keys, &line, 4, BlendOrientation::AlignToPath);
        assert_eq!(blend_steps(&keys, &BlendSpec { spacing, ..BlendSpec::default() }), [6, 4]);
        let record =
            Record { ids: ["C", "B", "A"].map(String::from).to_vec(), spacing: Some(spacing), orientation: Some(BlendOrientation::AlignToPage) };
        let mut budget = MAX_BLEND_OBJECTS;
        let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
        assert_eq!(
            (spec.spacing, spec.orientation, spec.spine, spec.key_anchors),
            (spacing, BlendOrientation::AlignToPath, Some(line.clone()), vec![2, 1, 0])
        );
        let drawn = laid_out(&keys, &line, 3, BlendOrientation::AlignToPath);
        budget = MAX_BLEND_OBJECTS;
        assert!(live_blend(&edit, &drawn, &record, &roles, &mut budget).is_none());
    }

    /// Triangles pointing right on a spine that runs right, down and back left, with their steps
    /// drawn pointing right: Align to Path would turn the objects on its last stretch (the last key
    /// included) a half turn and those on its middle one a quarter turn, which leaves their centers
    /// and sizes as they are but not their points. A record naming Align to Path doesn't make the
    /// blend Align to Path.
    #[test]
    fn the_records_orientation_must_lay_the_steps_out_turned_as_drawn() {
        let triangle = |id: u64, x: f64, y: f64| {
            let points = [Point::new(x, y), Point::new(x, y + 10.0), Point::new(x + 20.0, y + 5.0)];
            Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default()))
        };
        let path = SubPath::polyline(&[Point::new(10.0, 5.0), Point::new(60.0, 5.0), Point::new(60.0, 55.0), Point::new(10.0, 55.0)], false);
        let path = PathData::single(path);
        let keys = [triangle(1, 0.0, 0.0), triangle(2, 0.0, 50.0)];
        let spine = Arc::new(Node::path(NodeId(3), path.clone(), Default::default()));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: vec![keys[0].clone(), keys[1].clone(), spine], clip: false });
        let drawn = laid_out(&keys, &path, 3, BlendOrientation::AlignToPage);
        let roles = Roles::from([
            (NodeId(1), ("K".to_string(), Some("A".to_string()))),
            (NodeId(2), ("K".to_string(), Some("B".to_string()))),
            (NodeId(3), ("S".to_string(), None)),
        ]);
        for named in [BlendOrientation::AlignToPath, BlendOrientation::AlignToPage] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(named) };
            let mut budget = 10;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, BlendOrientation::AlignToPage, "{named:?}");
        }
    }

    /// Triangles pointing right on a spine 1.8 pt long that runs left, down and back right, with 998
    /// steps drawn unturned, so that the steps crowd within the tolerance of each other. Align to
    /// Path would turn the objects on the spine's last stretch (the last key included) to point left.
    /// A record naming Align to Path doesn't make the blend Align to Path, however many steps one
    /// step's place matches; a record naming Align to Page keeps it.
    #[test]
    fn the_records_orientation_is_checked_on_crowded_steps() {
        let triangle = |id: u64, x: f64, y: f64| {
            let points = [Point::new(x, y), Point::new(x, y + 10.0), Point::new(x + 20.0, y + 5.0)];
            Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default()))
        };
        let path = SubPath::polyline(&[Point::new(11.0, 5.0), Point::new(10.4, 5.0), Point::new(10.4, 5.6), Point::new(11.0, 5.6)], false);
        let path = PathData::single(path);
        let keys = [triangle(1, 1.0, 0.0), triangle(2, 1.0, 0.6)];
        let spine = Arc::new(Node::path(NodeId(3), path.clone(), Default::default()));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: vec![keys[0].clone(), keys[1].clone(), spine], clip: false });
        let drawn = laid_out(&keys, &path, 998, BlendOrientation::AlignToPage);
        let roles = Roles::from([
            (NodeId(1), ("K".to_string(), Some("A".to_string()))),
            (NodeId(2), ("K".to_string(), Some("B".to_string()))),
            (NodeId(3), ("S".to_string(), None)),
        ]);
        for named in [BlendOrientation::AlignToPath, BlendOrientation::AlignToPage] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(named) };
            let mut budget = MAX_BLEND_OBJECTS;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, BlendOrientation::AlignToPage, "{named:?}");
        }
    }

    /// Groups of a red square on the left and a blue one on the right, on a spine that runs left,
    /// down and back right, with their steps drawn unturned: Align to Path would give the groups on
    /// its last stretch (the last key included) a half turn, which keeps their outline but trades the
    /// squares' places. A record naming Align to Path doesn't make the blend Align to Path.
    #[test]
    fn the_records_orientation_must_keep_each_member_where_it_is_drawn() {
        let square = |id: u64, x: f64, y: f64, color: Color| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 10.0, y + 10.0));
            Arc::new(Node::path(NodeId(id), path, vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0)))
        };
        let pair = |id: u64, x: f64, y: f64| {
            let children = vec![square(id * 10, x, y, Color::rgb(1.0, 0.0, 0.0)), square(id * 10 + 1, x + 10.0, y, Color::rgb(0.0, 0.0, 1.0))];
            Arc::new(Node::new(NodeId(id), NodeKind::Group { children, clip: false }))
        };
        let path = SubPath::polyline(&[Point::new(110.0, 5.0), Point::new(10.0, 5.0), Point::new(10.0, 25.0), Point::new(110.0, 25.0)], false);
        let path = PathData::single(path);
        let keys = [pair(1, 100.0, 0.0), pair(2, 100.0, 20.0)];
        let spine = Arc::new(Node::path(NodeId(3), path.clone(), Default::default()));
        let edit = Node::new(NodeId(4), NodeKind::Group { children: vec![keys[0].clone(), keys[1].clone(), spine], clip: false });
        let drawn = laid_out(&keys, &path, 4, BlendOrientation::AlignToPage);
        let roles = Roles::from([
            (NodeId(1), ("K".to_string(), Some("A".to_string()))),
            (NodeId(2), ("K".to_string(), Some("B".to_string()))),
            (NodeId(3), ("S".to_string(), None)),
        ]);
        for named in [BlendOrientation::AlignToPath, BlendOrientation::AlignToPage] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(named) };
            let mut budget = 100;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, BlendOrientation::AlignToPage, "{named:?}");
        }
        // Drawn turned by how far the spine has turned from its start, heading left, where each sits
        // 44 pt along it from the last: none on the short stretch down, and blue on the left on the
        // way back, so each group keeps its outline and only the squares trade places. The blend is
        // Align to Path, whichever orientation the record names.
        let half = std::f64::consts::PI;
        let placed = [(110.0, 5.0, 0.0), (66.0, 5.0, 0.0), (22.0, 5.0, 0.0), (22.0, 25.0, half), (66.0, 25.0, half), (110.0, 25.0, half)];
        let steps = placed
            .iter()
            .zip(30u64..)
            .map(|(&(x, y, turn), id)| {
                let mut group = (*pair(id, x - 10.0, y - 5.0)).clone();
                group.transform(craft_geom::Affine::rotate_about(turn, Point::new(x, y)), false);
                Arc::new(group)
            })
            .collect();
        let drawn = Node::new(NodeId(5), NodeKind::Group { children: steps, clip: false });
        for named in [BlendOrientation::AlignToPath, BlendOrientation::AlignToPage] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(named) };
            let mut budget = 100;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, BlendOrientation::AlignToPath, "{named:?}");
        }
    }

    /// Rectangles 20 pt wide and 10 pt high on a spine that runs right and then down, with their
    /// steps drawn upright: Align to Path would turn the objects on its second stretch (the last key
    /// included) a quarter turn, which leaves the centers in place but not the sizes. A record naming
    /// Align to Path doesn't make the blend Align to Path; a record naming Align to Page does.
    #[test]
    fn the_records_orientation_must_lay_the_steps_out_at_their_drawn_sizes() {
        let rect = |id: u64, x: f64, y: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 20.0, y + 10.0));
            Arc::new(Node::path(NodeId(id), path, Default::default()))
        };
        let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 5.0), Point::new(110.0, 5.0), Point::new(110.0, 105.0)], false));
        let keys = [rect(1, 0.0, 0.0), rect(2, 100.0, 100.0)];
        let spine = Arc::new(Node::path(NodeId(3), path.clone(), Default::default()));
        let edit = Node::new(NodeId(10), NodeKind::Group { children: vec![keys[0].clone(), keys[1].clone(), spine], clip: false });
        let drawn = laid_out(&keys, &path, 3, BlendOrientation::AlignToPage);
        let roles = Roles::from([
            (NodeId(1), ("K".to_string(), Some("A".to_string()))),
            (NodeId(2), ("K".to_string(), Some("B".to_string()))),
            (NodeId(3), ("S".to_string(), None)),
        ]);
        for named in [BlendOrientation::AlignToPath, BlendOrientation::AlignToPage] {
            let record = Record { ids: vec!["A".into(), "B".into()], spacing: None, orientation: Some(named) };
            let mut budget = 10;
            let Some(NodeKind::Blend { spec, .. }) = live_blend(&edit, &drawn, &record, &roles, &mut budget) else { panic!("a live blend") };
            assert_eq!(spec.orientation, BlendOrientation::AlignToPage, "{named:?}");
        }
    }
}
