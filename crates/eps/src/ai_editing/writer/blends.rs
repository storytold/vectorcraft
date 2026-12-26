//! Blends: a live blend as the `.ai` reader reads one ([`crate::import`]'s `.ai` reader, `blend.rs`
//! and `read/containers.rs`' `end_blend`).
//!
//! The blend's own art on `%_` lines: `0 Ae` (not in an older version's data), a group of its key objects, each with an
//! `/ArtDictionary` naming it a key (`ShapeBlendPathType` `K`) and its id (`ShapeBlendPathID`, a
//! letter or digit), and its spine as an unpainted path named the spine (`S`), written only when the
//! blend has a spine of its own; then its steps drawn, a group on plain lines; then `0 Ae`,
//! the `XP` line of the blend plugin ([`BLEND_PLUGIN`], `1 0 n XP`) and the blend's record, `n` bytes
//! as hex on `%` lines; then the blend's name in an `/ArtDictionary` and its transparency, as a
//! group's after its end. The record
//! is `DCBA` and little-endian 32-bit words: 1, the spacing (0 Smooth Color, 1 Specified Steps, 2
//! Specified Distance); 2, the distance as a float (Specified Steps: the spine's length shared out
//! between the steps; Smooth Color: 4); 4, the steps between the first two keys; 5, the orientation
//! (0 Align to Page, a float of 8 and the spine's starting angle in radians for Align to Path); 6,
//! the next free id (0 after the 62nd); 9, 1; 10, the number of keys; then six words a key: its id,
//! 0, the anchor of the spine it sits on as a float, two words of all ones, and the steps between
//! it and the key before it. The reader reads words 1, 2 (for Specified Distance), 5 (0, or 8 or
//! more), 10 and the keys' ids; the others are written as the record's form has them.
//!
//! A key object that is type, and a step of type, is a text object naming a story of its own in the
//! text document, as type anywhere on the layers is.
//!
//! A key object that is a blend, or a group that holds one, has that blend's own art, steps and
//! record in its place among the key objects, all on `%_` lines (the record's hex on `%_%` lines).
//! The dictionary that names the key object comes after them. The steps of the blend around it hold
//! the inner blend's steps as groups. An inner blend that can't be live makes the blend around it
//! its steps.
//!
//! Each blend is checked with the reader's own reading ([`crate::import::blend_reads`]) before it is
//! written: one the reader would read with other settings is written as its steps.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::blend::{blend_expand, blend_matches, blend_spine, blend_steps, blend_steps_settled, member_pairs_of, pin_spine};
use vectorcraft_doc::inks::map_node_colors;
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, Node, NodeId, NodeKind, StrokeLayer, TextKind, TextObject};

use super::{MAX_NEST, Writer, Xy, clip_path, hide, paint_objects_in, texts};
use crate::ai_ops;
use crate::import::{
    BLEND_PLUGIN, MAX_BLEND_KEYS, MAX_BLEND_OBJECTS, MAX_KEY_SLOTS, MAX_TYPED_BLENDS, blend_reads, holds_blend, holds_type, laid_cost, nested_cost,
    texts_in, type_as_read, wrapped_around,
};

pub(in crate::ai_editing) const BLENDS: &str = "blends with easing, a color shift, start points of their own, Fill to Stroke as Rings, or Blend Stroke Edges, blends that keep contour starts other than the ones the keys match best, blends with geometry effects, an appearance or an opacity mask of their own, blends of objects other than type, paths, compound paths, groups and blends, of type that is threaded, Dynamic Text, scaled by two factors, in a Lab color, painted with a pattern, with attributes the editing copy leaves out or that it holds as outlines, of area type in a document with text wrap options, blends of type in the art of a graph, blends of type with text wrap options or in a group with them in a document with area type, blends of type past 256 or past 1,000 text objects in their key objects, blends of clipping groups whose clipping object is hidden or isn't a path or compound path, of more than 62 key objects, of hidden key objects, of key objects that hold a blend of type or a blend that is written as its steps itself, of key objects with geometry or Pathfinder effects or a group's own fills and strokes, or of key objects the editing copy would change (empty paths or subpaths, paths and compound path members of several subpaths, several fills or strokes, strokes a plain line can't draw, dashes of more than 64 lengths, hidden fills or strokes, fills or strokes other than a color, in a Lab color or with transparency or effects of their own, effects or opacity masks), blends where one key object has a fill or stroke of no paint or a stroke of no width and another has one that draws, blends inside objects with geometry or Pathfinder effects or a group's own fills and strokes, blends whose spine has more than one part, blends whose step count is close to where rounding changes it, blends that would open with other settings or not as they are drawn, blends in opacity masks, pattern tiles, symbols and art cut to a clipping object or nested eight levels deep in art written in place of other objects (symbol instances, live objects, brushed strokes), blends whose art would pass the most objects the reader reads, and every blend on a large canvas are written as their steps in the editing data for other apps";

/// How far (pt) the lengths a blend counts its steps from may move when written (coordinates are
/// written to 4 decimals and read back through art space) without changing a count.
const SETTLE_LENGTH: f64 = 0.01;
/// How far (pt) each segment of a spine may add to [`SETTLE_LENGTH`]: rounding moves each of its
/// points by up to 0.00005 √2 pt, which moves the segment's length by up to six times that.
const SETTLE_SEGMENT: f64 = 5e-4;
/// How far a key's color (each channel, 0 to 1) may move when written without changing a Smooth
/// Color count.
const SETTLE_COLOR: f64 = 0.001;

/// The most dash lengths the reader reads; a stroke with more opens solid.
const MAX_DASH_LENGTHS: usize = 64;

/// The ids the keys take, in their order (letters and digits, as the reader reads them).
const IDS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// Hex digits on one `%` line of a record.
const HEX_LINE: usize = 60;

/// A blend to write live.
pub(super) struct LiveBlend {
    keys: Vec<Arc<Node>>,
    ids: Vec<String>,
    /// Its spine part; `None`: the blend has no spine of its own.
    spine: Option<PathData>,
    record: Vec<u8>,
    steps: Vec<Arc<Node>>,
    /// The anchors of the steps between the keys.
    copies: usize,
    /// The blend as the reader makes it: its keys as read and its settings as written.
    read: NodeKind,
    /// The blends in its key objects, but for those in the key objects of these.
    inner: HashMap<NodeId, LiveBlend>,
}

impl LiveBlend {
    /// The anchors of its steps and of those of the blends in its key objects.
    fn all_copies(&self) -> usize {
        self.inner.values().map(Self::all_copies).fold(self.copies, usize::saturating_add)
    }
}

impl Writer<'_> {
    /// Blend `n` as the reader reads it live, or `None` when it would read other settings or none
    /// (the blend is then written as its steps).
    pub(super) fn live_blend(&mut self, n: &Node) -> Option<LiveBlend> {
        // Hidden lines (pattern tiles, opacity masks), symbols' definitions and art cut to a
        // clipping object aren't read as live blends. (No blend is written live in a look: a blend's
        // own look holds its steps, and other styled objects' looks hold no blends.)
        if !self.blends_live || self.hidden > 0 || self.in_symbol || self.clip.is_some() || self.nest >= MAX_NEST {
            return None;
        }
        // Baking changes its keys, or the art it sits in ([`unbaked_blends`]).
        if !self.unbaked_blends.contains(&n.id) {
            return None;
        }
        let budget = self.blend_budget;
        let live = self.plan_blend(n);
        if live.is_none() {
            self.blend_budget = budget;
        }
        live
    }

    /// Blend `n`, on the layers or in a key object of another blend, as [`Self::live_blend`] gives
    /// it. The blends in its key objects are planned first, each once, in the order the reader reads
    /// their records; one of them that can't be live makes `n` its steps.
    fn plan_blend(&mut self, n: &Node) -> Option<LiveBlend> {
        let NodeKind::Blend { children: keys, spec } = &n.kind else { return None };
        if !spec.ease.is_default() || spec.color_shift != 0.0 || !spec.starts.is_empty() || spec.rings || spec.stroke_edges {
            return None;
        }
        // Its effects don't change its steps: an art style holds them, or they are left out of both forms.
        if !n.appearance.items.is_empty() || n.extras().mask.is_some() {
            return None;
        }
        // The reader shows every key object it reads.
        if keys.len() < 2 || keys.len() > IDS.len().min(MAX_BLEND_KEYS) || !keys.iter().all(|k| k.visible && plain_key(k)) {
            return None;
        }
        let mut texts = vec![];
        keys.iter().for_each(|k| texts_in(k, &mut texts));
        let (blends, slots) = self.typed_blends;
        if !texts.is_empty() && (blends >= MAX_TYPED_BLENDS || slots.saturating_add(texts.len()) > MAX_KEY_SLOTS) {
            return None;
        }
        // The reader doesn't wait for the type of a blend in a graph.
        if !texts.is_empty() && self.in_graph {
            return None;
        }
        // The reader wraps the area type of the steps around the wrap objects above it, which the
        // steps of a live blend don't.
        if texts.iter().any(|t| matches!(t.kind, TextKind::Area { .. })) && self.has_text_wrap() {
            return None;
        }
        // The reader keeps the drawn steps of a blend of type that area type wraps around.
        if !texts.is_empty() && self.is_wrapped_around(n.id) {
            return None;
        }
        if !keys.iter().all(|k| self.type_reads_back(k)) {
            return None;
        }
        // The key objects with their type and the blends in them as the reader makes them and their
        // colors as written, which is what it lays the steps out from.
        let given = keys;
        let mut inner = HashMap::new();
        let mut keys: Vec<Arc<Node>> = given.iter().map(|k| self.colors_as_written(type_as_read(k))).collect();
        for (k, given) in keys.iter_mut().zip(given).filter(|(k, _)| holds_blend(k)) {
            self.plan_inner_blends(k, given, &mut inner)?;
        }
        let nested = !inner.is_empty();
        let keys = &keys;
        // A fill or stroke the editing copy leaves out is read back as none at all, and the steps
        // blend from it to another key's otherwise.
        if left_out_against_drawn(keys) {
            return None;
        }
        // The spine written: a replaced spine (no key anchors) with an anchor where each key sits, a
        // spine edited on the canvas with its keys' anchors moved onto them.
        let spec: &BlendSpec = spec;
        // The blend lays out along the spine's first subpath, and only that part is written: a
        // spine of more parts would open without the others.
        if spec.spine.as_ref().is_some_and(|s| s.subpaths.len() > 1) {
            return None;
        }
        let written = match &spec.spine {
            None => BlendSpec { key_anchors: vec![], ..spec.clone() },
            Some(_) if spec.key_anchors.is_empty() => {
                let (path, anchors) = pin_spine(keys, spec)?;
                let anchors = anchors.into_iter().map(u32::try_from).collect::<Result<Vec<u32>, _>>().ok()?;
                BlendSpec { spine: Some(path), key_anchors: anchors, ..spec.clone() }
            }
            Some(_) => BlendSpec { spine: Some(blend_spine(keys, spec)?.0), ..spec.clone() },
        };
        // The reader keeps no matches of its own.
        let written = BlendSpec { matches: vec![], ..written };
        // The record holds Specified Distance as a 32-bit float, which the reader reads back as its
        // shortest decimal (10 mm comes back as 28.346457 pt): the blend is compared with that
        // distance, and kept live only when it lays out as many steps with it.
        let written = match written.spacing {
            BlendSpacing::Distance(d) => {
                let read: f64 = (d as f32).to_string().parse().ok().filter(|r: &f64| r.is_finite() && *r > 0.0)?;
                let stored = BlendSpec { spacing: BlendSpacing::Distance(read), ..written.clone() };
                if blend_steps(keys, &stored) != blend_steps(keys, &written) {
                    return None;
                }
                stored
            }
            _ => written,
        };
        // As many objects as the reader lays out for one blend, twice within what its budget has left,
        // counted before the steps are drawn.
        let objects = blend_steps(keys, &written).into_iter().fold(keys.len(), usize::saturating_add);
        if objects > MAX_BLEND_OBJECTS || objects.saturating_mul(2) > self.blend_budget {
            return None;
        }
        // The reader counts the steps from the keys as written, rounded: a count that rounding can
        // change may come back other than drawn.
        if !blend_steps_settled(keys, &written, settle_length(&written), SETTLE_COLOR) {
            return None;
        }
        // Each step holds a copy of the blends in the key it is nearer to, moved and scaled. The
        // copies are counted against the budget before they are made, and their steps, by what is in
        // them as the reader counts them, in each orientation, before any is laid out: a turned copy
        // can have another number of steps. Every copy is to come back with as many steps as it is drawn
        // with.
        if nested {
            let mut cost = laid_cost(keys, objects, 0, self.blend_budget)?;
            for orientation in [BlendOrientation::AlignToPage, BlendOrientation::AlignToPath] {
                let read = blend_expand(keys, &BlendSpec { orientation, ..written.clone() });
                cost = cost.saturating_add(nested_cost(&read, self.blend_budget.saturating_sub(cost))?);
            }
            let by = growth(given);
            let settled = |orientation| blend_expand(given, &BlendSpec { orientation, ..spec.clone() }).iter().all(|s| copies_read_back(s, by));
            if !settled(spec.orientation) {
                return None;
            }
            // The reader only counts the steps in the other orientation. Rounding can add one to a blend
            // there, which matters when the budget has less than twice the room.
            let other = match spec.orientation {
                BlendOrientation::AlignToPage => BlendOrientation::AlignToPath,
                BlendOrientation::AlignToPath => BlendOrientation::AlignToPage,
            };
            if cost.saturating_mul(2) > self.blend_budget && !settled(other) {
                return None;
            }
        }
        let ids: Vec<String> = IDS.iter().take(keys.len()).map(|c| char::from(*c).to_string()).collect();
        let record = self.record(keys, &written)?;
        // Without room for the anchors of its steps, the blend is written as its keys.
        let doc = self.doc;
        let (art, copies) = self.expanded_in_room(|| vectorcraft_effects::expand_live_deep(Some(doc), n), |art| art);
        let copies = copies.ok()?;
        // The blends in the key objects are written with steps of their own, which need room too.
        let inside = inner.values().map(LiveBlend::all_copies).fold(copies, usize::saturating_add);
        let room = if self.copied == 0 { self.copied_anchor_room() } else { usize::MAX };
        if nested && inside > room.min(self.made_room()) {
            return None;
        }
        let mut steps: Vec<Arc<Node>> = art.children().cloned().unwrap_or_default();
        // Between a group and an object it doesn't blend with member by member (a clipping group and
        // a path), a step can be a copy of the group painted with fills and strokes of its own. They
        // are written as art among the members of the group, so the reader compares the steps with
        // that art.
        let paint = steps.iter().map(|s| paint_objects_in(self.doc, s)).fold(0, usize::saturating_add);
        let mut painted = || steps.iter_mut().all(|s| vectorcraft_effects::paint_groups(Some(self.doc), Arc::make_mut(s)));
        if paint > 0 && !(self.has_room(paint) && painted()) {
            return None;
        }
        let drawn: Vec<Node> = steps.iter().map(|s| Arc::unwrap_or_clone(self.colors_as_written(s.clone()))).collect();
        // The spine part as written: the first subpath of the spine laid out.
        let part = written.spine.as_ref().and_then(|s| s.subpaths.first()).map(|sp| PathData::single(sp.clone()));
        let mut budget = self.blend_budget;
        let read = blend_reads(keys, &ids, part.as_ref(), &record, &drawn, &mut budget)?;
        if read != written {
            return None;
        }
        // The reader lays out a group's own fill on the group, which matches no fill drawn as art in
        // it, whichever way the step is turned. It then takes the orientation from the steps'
        // centers, which are the same for both but for rounding.
        if paint > 0 && !crate::import::blend_lays_turned(keys, &read, &drawn) {
            return None;
        }
        // The reader matches the contours anew, so a blend that keeps other matches is written
        // as its steps.
        if !spec.matches.is_empty() && !keeps_fresh_matches(keys, spec) {
            return None;
        }
        self.blend_budget = budget;
        let read = NodeKind::Blend { children: keys.clone(), spec: Box::new(written) };
        Some(LiveBlend { keys: given.clone(), ids, spine: part, record, steps, copies, read, inner })
    }

    /// Plan each blend in key object `k` ([`Self::plan_blend`]) into `inner` and make it the blend
    /// the reader makes of it. `None` when one can't be written live, or holds type: the reader keeps
    /// the drawn steps of a blend that waits for its type in another blend's key object. `None` too
    /// when two have the same id, as the plans are kept by it.
    ///
    /// `given` is the key object in the document, whose colors the drawn steps are mixed from. The
    /// blends in it are planned, not those in `k`, whose colors are in the document's color model
    /// already and can mix to other steps.
    fn plan_inner_blends(&mut self, k: &mut Arc<Node>, given: &Node, inner: &mut HashMap<NodeId, LiveBlend>) -> Option<()> {
        if matches!(k.kind, NodeKind::Blend { .. }) {
            if holds_type(k) {
                return None;
            }
            let plan = self.plan_blend(given)?;
            Arc::make_mut(k).kind = plan.read.clone();
            return inner.insert(k.id, plan).is_none().then_some(());
        }
        let members = Arc::make_mut(k).children_mut().into_iter().flatten().zip(given.children().into_iter().flatten());
        for (c, given) in members.filter(|(c, _)| holds_blend(c)) {
            self.plan_inner_blends(c, given, inner)?;
        }
        Some(())
    }

    /// `n` with its colors in the document's color model, as the reader reads them back
    /// ([`ai_ops::linked_in_mode`]).
    fn colors_as_written(&self, mut n: Arc<Node>) -> Arc<Node> {
        let doc = self.doc;
        if doc.color_mode == ColorMode::Cmyk {
            map_node_colors(Arc::make_mut(&mut n), &mut |c, link| ai_ops::linked_in_mode(doc, *c, link));
        }
        n
    }

    /// Has an object of the document text wrap options?
    fn has_text_wrap(&mut self) -> bool {
        let doc = self.doc;
        *self.has_text_wrap.get_or_insert_with(|| {
            let mut wraps = false;
            doc.walk(|n| wraps |= n.extras().wrap.is_some());
            wraps
        })
    }

    /// Does area type wrap around blend `id` ([`wrapped_around`])?
    fn is_wrapped_around(&mut self, id: NodeId) -> bool {
        let doc = self.doc;
        let blends = self.wrapped_blends.get_or_insert_with(|| wrapped_around(doc, &|n| matches!(n.kind, NodeKind::Blend { .. })));
        blends.contains(&id)
    }

    /// Is all the type in key object `k` type that the reader makes the same type of again: type the
    /// text document holds with all its attributes ([`texts::holds`]), not threaded or Dynamic Text,
    /// without text wrap options, at one scale both ways, and in no Lab color or pattern (the reader
    /// keeps the drawn steps of a blend of patterned type)?
    fn type_reads_back(&mut self, k: &Node) -> bool {
        let mut held = true;
        k.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                let [a, b, c, d, ..] = t.xf.as_coeffs();
                // A turn and one scale, without a skew.
                let near = |x: f64, y: f64| (x - y).abs() <= 1e-9 * t.xf.determinant().abs().sqrt();
                let lab = |p: &Paint| matches!(p, Paint::Solid { color: Color::Lab { .. }, .. });
                held &= texts::holds(n, t, false)
                    && !t.dynamic_text
                    && n.extras().wrap.is_none()
                    && near(a, d)
                    && near(b, -c)
                    && !t.runs.iter().any(|r| lab(&r.style.fill) || lab(&r.style.stroke))
                    && !texts::patterned(t)
                    && self.thread_of(n.id).is_none();
            }
        });
        if !held {
            return false;
        }
        let mut found: Vec<&TextObject> = vec![];
        texts_in(k, &mut found);
        // Colors linked to a swatch are held by art styles, which are looked at first.
        self.link_type_paints(&found);
        found.iter().all(|t| !self.texts.loses(t))
    }

    /// The record of a blend of `keys` with the settings `spec` (its spine as written).
    fn record(&self, keys: &[Arc<Node>], spec: &BlendSpec) -> Option<Vec<u8>> {
        let (spine, anchors) = blend_spine(keys, spec)?;
        let steps = blend_steps(keys, spec);
        let first = u32::try_from(*steps.first()?).ok()?;
        let (spacing, value) = match spec.spacing {
            BlendSpacing::SmoothColor => (0, 4.0),
            BlendSpacing::Steps(n) => (1, spine.length() / (f64::from(n) + 1.0)),
            BlendSpacing::Distance(d) => (2, d),
        };
        let orientation = match spec.orientation {
            BlendOrientation::AlignToPage => 0.0,
            BlendOrientation::AlignToPath => 8.0 + self.starting_angle(&spine)?,
        };
        let count = u32::try_from(keys.len()).ok()?;
        let next = IDS.get(keys.len()).copied().map_or(0, u32::from);
        let mut words: Vec<u32> = vec![u32::from_le_bytes(*b"DCBA"), spacing, (value as f32).to_bits(), 0, first, (orientation as f32).to_bits()];
        words.extend([next, 0, 0, 1, count]);
        for (i, id) in IDS.iter().take(keys.len()).enumerate() {
            let anchor = anchors.as_ref().and_then(|a| a.get(i)).copied().unwrap_or(i);
            let before = i.checked_sub(1).and_then(|j| steps.get(j)).copied().unwrap_or(0);
            words.extend([u32::from(*id), 0, (anchor as f32).to_bits(), u32::MAX, u32::MAX, u32::try_from(before).ok()?]);
        }
        Some(words.iter().flat_map(|w| w.to_le_bytes()).collect())
    }

    /// The angle in art space (radians, from 0 to 2π) at which `spine` starts.
    fn starting_angle(&self, spine: &PathData) -> Option<f64> {
        let sp = spine.subpaths.first()?;
        let first = sp.anchors.first()?;
        let towards = if (first.h_out - first.p).hypot() > 1e-9 { first.h_out } else { sp.anchors.get(1)?.p };
        let (a, b) = (self.to_art * first.p, self.to_art * towards);
        let angle = (b.y - a.y).atan2(b.x - a.x);
        Some(if angle < 0.0 { angle + std::f64::consts::TAU } else { angle })
    }

    /// Blend `n`, of transparency `xy`, written live ([`Self::live_blend`]): its own art on `%_`
    /// lines, its steps and its record, then the state block of its transparency, before which the
    /// object's dictionary (its name, text wrap options and variables) goes. False, writing
    /// nothing, when it is written as its steps: the reader would read it otherwise, or art in it
    /// would be left out at the object limit ([`Self::take_objects`]).
    ///
    /// A blend in a key object of another blend is written as it was planned with that blend
    /// ([`LiveBlend::inner`]). Where it can't be, it is noted ([`Self::key_blend_lost`]) and the
    /// blend around it is written as its steps in its place: true, writing nothing.
    pub(super) fn blend(&mut self, n: &Node, xy: Xy) -> bool {
        let budget = self.blend_budget;
        let in_key = self.blend_level.is_some();
        let mut planned = if in_key { self.planned_blends.remove(&n.id) } else { self.live_blend(n) };
        if planned.as_mut().is_some_and(|b| self.write_blend(b, n)) {
            // The blend's dictionary goes after the record and before this block ([`Self::node`]).
            self.state_block(xy);
            return true;
        }
        self.key_blend_lost = in_key;
        if !in_key {
            self.blend_budget = budget;
        }
        in_key
    }

    /// Blend `n`, as `b` holds it, without the state block of its transparency ([`Self::blend`]). The
    /// blends in its key objects are taken out of `b` ([`Self::planned_blends`]).
    /// False, writing nothing, when art in it would be left out at the object limit, when the drawn
    /// look written before it with an art style left no room for the copies in its steps, or when a
    /// blend in a key object can't be written live ([`Self::key_blend_lost`]).
    pub(super) fn write_blend(&mut self, b: &mut LiveBlend, n: &Node) -> bool {
        if self.copied == 0 && b.all_copies() > self.copied_anchor_room() {
            return false;
        }
        self.planned_blends.extend(b.inner.drain());
        // The dictionary of the key object that this blend is or is in comes after the blend.
        let role = self.blend_role.take();
        let start = self.body.len();
        let (state, gs, charges, bound, warnings) = (self.state, self.gs, self.charges(), self.bound.len(), self.warnings.len());
        let assets = self.asset_order.len();
        let (outlined, texts, typed) = (self.outlined, self.texts.written(), self.typed_definitions);
        self.take_made_copies(Ok(b.copies));
        let outer = std::mem::take(&mut self.body);
        self.hidden += 1;
        let flat = std::mem::replace(&mut self.flat_gradients, true);
        self.blend_state();
        let opened = self.open_group("u");
        if opened {
            let level = self.blend_level.replace((self.hidden, self.nest));
            for (k, id) in b.keys.iter().zip(&b.ids) {
                self.blend_role = Some((k.id, format!("%_(K) /String (ShapeBlendPathType) ,\n%_({id}) /String (ShapeBlendPathID) ,\n")));
                self.node(k);
                if self.key_blend_lost {
                    break;
                }
            }
            self.blend_role = None;
            self.blend_level = level;
            if let Some(spine) = &b.spine {
                self.plain_object(spine, FillRule::NonZero, None, None, Xy::OPAQUE);
                self.body.push_str("%_/ArtDictionary :\n%_(S) /String (ShapeBlendPathType) ,\n%_;\n%_\n");
            }
            self.line("U");
            self.line("9 () XW");
        }
        self.hidden -= 1;
        let part = std::mem::replace(&mut self.body, outer);
        hide(&part, &mut self.body);
        // Readers of the printed form skip the hidden lines: the steps set their own state.
        (self.state, self.gs) = (None, None);
        self.state(n.locked, !n.visible);
        let steps = !self.key_blend_lost && self.open_group("u");
        if steps {
            // The steps are drawn art: copies of the keys carry no text wrap options of their own.
            self.nest += 1;
            self.drawn += 1;
            for s in &b.steps {
                self.node(s);
            }
            self.drawn -= 1;
            self.nest -= 1;
            self.state(n.locked, !n.visible);
            self.line("U");
            self.line("9 () XW");
        }
        self.flat_gradients = flat;
        self.blend_role = role;
        let lost = std::mem::take(&mut self.key_blend_lost);
        // A key or a step of type written as its outlines would open as other art than the other.
        if lost || !opened || !steps || self.outlined != outlined || self.left_out_since(charges) {
            let lines = self.body.split_off(start);
            self.give_back(charges, &lines);
            self.bound.truncate(bound);
            self.assets_back(assets);
            self.replaced_since(charges);
            self.texts_back(texts, typed);
            // The warnings of art written as its steps again are those steps'.
            if !self.left_out_since(charges) {
                self.warnings_back(warnings);
            }
            (self.state, self.gs, self.block_end) = (state, gs, usize::MAX);
            if self.blend_level.is_none() {
                self.planned_blends.clear();
            }
            return false;
        }
        let mut typed = vec![];
        b.keys.iter().for_each(|k| texts_in(k, &mut typed));
        self.typed_blends.0 += usize::from(!typed.is_empty());
        self.typed_blends.1 += typed.len();
        self.blend_state();
        let hex: String = b.record.iter().map(|x| format!("{x:02X}")).collect();
        let _ = writeln!(self.body, "({BLEND_PLUGIN}) 1 0 {} XP", b.record.len());
        for chunk in hex.as_bytes().chunks(HEX_LINE) {
            self.body.push('%');
            self.body.push_str(&String::from_utf8_lossy(chunk));
            self.body.push('\n');
        }
        true
    }
}

/// The blends on `doc`'s layers that baking leaves as they are: blends with nothing in them that
/// [`vectorcraft_effects::needs_bake`] evaluates (geometry and Pathfinder effects, a group's own
/// fills and strokes), inside no object that has such things of its own. Baking changes the keys
/// of the others, so they are written as their steps.
pub(in crate::ai_editing) fn unbaked_blends(doc: &Document) -> HashSet<NodeId> {
    fn walk(nodes: &[Arc<Node>], out: &mut HashSet<NodeId>) {
        for n in nodes {
            if matches!(n.kind, NodeKind::Blend { .. }) {
                if !vectorcraft_effects::needs_bake(n) {
                    out.insert(n.id);
                }
                continue;
            }
            let Some(children) = n.children() else { continue };
            let mut own = (**n).clone();
            if let Some(c) = own.children_mut() {
                c.clear();
            }
            if !vectorcraft_effects::needs_bake(&own) {
                walk(children, out);
            }
        }
    }
    let mut out = HashSet::new();
    walk(&doc.layers, &mut out);
    out
}

/// How far (pt) the lengths that a blend of `spec` counts its steps from may move when written.
/// Specified Distance counts from the spine's length, and every segment of the spine adds to how
/// far that may move.
fn settle_length(spec: &BlendSpec) -> f64 {
    let segments = spec.spine.as_ref().and_then(|s| s.subpaths.first()).map_or(0, |s| s.segment_count());
    match spec.spacing {
        BlendSpacing::Distance(_) => SETTLE_LENGTH + segments as f64 * SETTLE_SEGMENT,
        _ => SETTLE_LENGTH,
    }
}

/// The most a step between two neighbors of `keys` can enlarge the object of a key it copies: that
/// far apart are the widths and heights of two objects that blend with each other
/// ([`member_pairs_of`]). At least 1.
fn growth(keys: &[Arc<Node>]) -> f64 {
    fn between(a: &Node, b: &Node) -> f64 {
        if let Some(pairs) = member_pairs_of(a, b) {
            return pairs.into_iter().filter_map(|(a, b)| Some(between(a?, b?))).fold(1.0, f64::max);
        }
        let Some((a, b)) = a.geometric_bounds().zip(b.geometric_bounds()) else { return 1.0 };
        [(a.width(), b.width()), (a.height(), b.height())]
            .into_iter()
            // A copy without a width or height isn't scaled that way.
            .filter(|(x, y)| x.min(*y) > 1e-9)
            .map(|(x, y)| x.max(y) / x.min(y))
            .fold(1.0, f64::max)
    }
    keys.iter().zip(keys.iter().skip(1)).map(|(a, b)| between(a, b)).fold(1.0, f64::max)
}

/// Does each blend in `n`, a step of the blend around it or a part of one, come back with as many
/// steps, matched the same way? `by` is how much larger than in the key objects written `n` can be
/// ([`growth`]), and the rounding of their coordinates with it.
fn copies_read_back(n: &Node, by: f64) -> bool {
    let NodeKind::Blend { children: keys, spec } = &n.kind else {
        return n.children().into_iter().flatten().all(|c| copies_read_back(c, by));
    };
    blend_steps_settled(keys, spec, settle_length(spec) * by, SETTLE_COLOR)
        && (spec.matches.is_empty() || keeps_fresh_matches(keys, spec))
        && (!keys.iter().any(|k| holds_blend(k)) || {
            let by = by * growth(keys);
            blend_expand(keys, spec).iter().all(|s| copies_read_back(s, by))
        })
}

/// Whether blend `spec` of `keys` matches its closed contours as a blend without stored matches
/// would ([`BlendSpec::matches`]).
fn keeps_fresh_matches(keys: &[Arc<Node>], spec: &BlendSpec) -> bool {
    let (kept, fresh) = (blend_matches(keys, spec), blend_matches(keys, &BlendSpec { matches: vec![], ..spec.clone() }));
    kept.len() == fresh.len() && kept.iter().zip(&fresh).all(|(k, f)| k.same_steps(f))
}

/// Does the reader read stroke `s`'s dashes back as they are (`read/ops.rs`' `d`): at most 64
/// lengths, each finite and not negative, and a finite offset? It reads other dashes as a solid
/// line.
fn dash_read_back(s: &StrokeLayer) -> bool {
    s.dash
        .as_ref()
        .is_none_or(|d| d.pattern.len() <= MAX_DASH_LENGTHS && d.pattern.iter().all(|v| v.is_finite() && *v >= 0.0) && d.offset.is_finite())
}

/// Do the keys hold a fill or stroke that the editing copy leaves out (a fill of no paint; a stroke
/// of no paint or of no width, as `visible_items` leaves them out) where another holds one of the
/// same kind that it writes? The steps blend the width, paint and settings of the one left out, and
/// the keys read back blend from no fill or stroke, so the steps would open otherwise. The clipping
/// paths of clipping groups are compared with each other and the other art with the other art: a
/// clipping path blends only with a clipping path, as a clipping group blends member by member only
/// with a clipping group of as many members. A blend among the keys isn't looked into: its steps are
/// copied whole, and its own key objects are compared when it is planned.
fn left_out_against_drawn(keys: &[Arc<Node>]) -> bool {
    /// Fills and strokes: is one left out somewhere, is one written somewhere.
    type Seen = [[bool; 2]; 2];
    fn tally(n: &Node, clipping: bool, art: &mut Seen, clips: &mut Seen) {
        let seen = if clipping { &mut *clips } else { &mut *art };
        for i in &n.appearance.items {
            let (kind, out) = match i {
                AppearanceItem::Fill(f) => (0, f.paint.is_none()),
                AppearanceItem::Stroke(s) => (1, s.paint.is_none() || !(s.width > 0.0 && s.width.is_finite())),
            };
            seen[kind][usize::from(!out)] = true;
        }
        let members = n.children().filter(|_| !matches!(n.kind, NodeKind::Blend { .. }));
        for (i, c) in members.into_iter().flatten().enumerate() {
            tally(c, clipping || (i == 0 && n.clips()), art, clips);
        }
    }
    let (mut art, mut clips) = (Seen::default(), Seen::default());
    for k in keys {
        tally(k, false, &mut art, &mut clips);
    }
    art.iter().chain(&clips).any(|seen| *seen == [true, true])
}

/// Can `k` be a key object written live, as the reader reads it back: type (when
/// [`Writer::type_reads_back`] says so too), paths, compound paths, groups, blends (when
/// [`Writer::plan_blend`] can write them live) and clipping groups that clip by a shown path or
/// compound path, without effects or opacity masks, each with at most one fill and one plain stroke
/// over it (a line the data draws as it is), each fill and stroke shown, in a color other than Lab
/// or none, opaque in the normal blending mode? (A group's own fills and strokes are baked into art
/// of their own, and such blends aren't [`unbaked_blends`].)
fn plain_key(k: &Node) -> bool {
    let mut plain = true;
    k.walk(&mut |n| {
        let kind = match &n.kind {
            // The writer leaves out a path with nothing to draw and subpaths without anchors, and
            // writes a path of several subpaths as a compound path.
            NodeKind::Path { path, guide: false, .. } => matches!(path.subpaths.as_slice(), [one] if !one.anchors.is_empty()),
            // A compound path is written as one path, and read back with a member for each
            // subpath.
            NodeKind::Compound { children, .. } => {
                !children.is_empty()
                    && children.iter().all(|c| matches!(&c.kind, NodeKind::Path { path, guide: false, .. } if path.subpaths.len() == 1))
            }
            NodeKind::Group { clip: false, .. } | NodeKind::Text(_) | NodeKind::Blend { .. } => true,
            // A clipping group with another clipping object is written as its art cut to that object
            // ([`Writer::clip_group`]).
            NodeKind::Group { children, clip: true } => children.first().is_some_and(|c| c.visible && clip_path(c).is_some()),
            _ => false,
        };
        let items = &n.appearance.items;
        let fills = items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_))).count();
        let strokes = items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count();
        let order = !matches!(items.as_slice(), [AppearanceItem::Stroke(_), AppearanceItem::Fill(_)]);
        let quiet = items.iter().all(|i| {
            i.visible()
                && matches!(i.paint(), Paint::Solid { .. } | Paint::None)
                // A color that names no global or spot swatch is written in RGB, so a Lab color
                // would come back as another.
                && !matches!(i.paint(), Paint::Solid { color: Color::Lab { .. }, .. })
                && i.effects().is_empty()
                && i.opacity() >= 1.0
                && i.blend() == BlendMode::Normal
                && !matches!(i, AppearanceItem::Stroke(s) if !crate::ai_ops::plain_stroke(s) || !dash_read_back(s))
        });
        plain &= kind && fills <= 1 && strokes <= 1 && order && quiet && n.appearance.effects.is_empty() && n.extras().mask.is_none();
    });
    plain
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, SubPath};

    use super::*;
    use crate::import::blend_work;

    /// The steps of the blends in each step count by what is in them, as the reader counts them, before
    /// any is laid out: a blend with three steps between two blends, each with four steps between two
    /// groups of 40 squares, takes 319 objects, 12 for each inner blend by itself, 99 for the two
    /// layouts of the outer one's five objects and 98 for the inner steps in each layout. With room for
    /// one fewer it isn't written live, takes nothing, and only the inner blends by themselves have
    /// been laid out, six objects twice each.
    #[test]
    fn heavy_steps_of_nested_blends_count_before_they_are_laid_out() {
        let mut doc = Document::new(400.0, 200.0);
        let steps = |n: u32| Box::new(BlendSpec { spacing: BlendSpacing::Steps(n), ..BlendSpec::default() });
        let keys = [0.0, 200.0].map(|left| {
            let groups = [left, left + 60.0].map(|x| {
                let path = craft_geom::shapes::rectangle(kurbo::Rect::new(x, 40.0, x + 20.0, 60.0));
                let squares = (0..40).map(|_| Arc::new(Node::path(doc.alloc_id(), path.clone(), Default::default()))).collect();
                Arc::new(Node::group(doc.alloc_id(), squares))
            });
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Blend { children: groups.to_vec(), spec: steps(4) }))
        });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: steps(3) });
        for (room, live, left, laid) in [(319, true, 0, 2 * 2 * 6 + 2 * (5 + 5 * 4)), (318, false, 318, 2 * 2 * 6)] {
            let mut w = Writer::new(&doc, kurbo::Affine::FLIP_Y, (0.0, 0.0));
            w.unbaked_blends.insert(blend.id);
            w.blend_budget = room;
            let before = blend_work().0;
            assert_eq!(w.live_blend(&blend).is_some(), live, "room for {room}");
            assert_eq!((w.blend_budget, blend_work().0 - before), (left, laid), "room for {room}");
        }
    }

    /// The inner steps count as many in each orientation as the reader lays out in it. The key objects
    /// are Smooth Color blends of two squares above each other, three inner steps each, and one where the
    /// spine's bend turns them 45 degrees: 15 inner steps aligned to the page and nine aligned to the
    /// path, after ten objects for the two inner blends' layouts each and ten for the outer one's. Twice
    /// the 15 would not fit in the room for 54. With room for one fewer it isn't written live.
    #[test]
    fn the_inner_steps_of_each_orientation_count_as_the_reader_lays_them_out() {
        let mut doc = Document::new(400.0, 300.0);
        let centers = [Point::new(60.0, 80.0), Point::new(260.0, 180.0)];
        let keys = centers.map(|at| {
            let squares = [-40.0, 40.0].map(|by| {
                let path = craft_geom::shapes::rectangle(kurbo::Rect::from_center_size(at + (0.0, by), (20.0, 20.0)));
                Arc::new(Node::path(doc.alloc_id(), path, Default::default()))
            });
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::SmoothColor, ..BlendSpec::default() });
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Blend { children: squares.to_vec(), spec }))
        });
        let spine = PathData::single(SubPath::polyline(&[centers[0], Point::new(160.0, 80.0), centers[1]], false));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), spine: Some(spine), key_anchors: vec![0, 2], ..BlendSpec::default() };
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
        for (room, live, left, laid) in [(54, true, 0, 54), (53, false, 53, 20)] {
            let mut w = Writer::new(&doc, kurbo::Affine::FLIP_Y, (0.0, 0.0));
            w.unbaked_blends.insert(blend.id);
            w.blend_budget = room;
            let before = blend_work().0;
            assert_eq!(w.live_blend(&blend).is_some(), live, "room for {room}");
            assert_eq!((w.blend_budget, blend_work().0 - before), (left, laid), "room for {room}");
        }
    }
}
