//! Blends: a live blend as the `.ai` reader reads one ([`crate::import`]'s `.ai` reader, `blend.rs`
//! and `read/containers.rs`' `end_blend`).
//!
//! The blend's own art on `%_` lines: `0 Ae` (not in an older version's data), a group of its key objects, each with an
//! `/ArtDictionary` naming it a key (`ShapeBlendPathType` `K`) and its id (`ShapeBlendPathID`, a
//! letter or digit), and its spine as an unpainted path named the spine (`S`) with its curve spacing
//! flag ([`EVEN_ALONG_CURVES_KEY`]) when on; then its steps drawn, a group on plain lines; then `0 Ae`,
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
//!
//! On a large canvas a blend is written at the canvas's scale with the rest of the layers, its
//! distance too, and stays live only where it makes as many steps at that scale as at its own. The
//! others are written as the steps they make at their own size ([`counted_at_full_size`]).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point};
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::blend::{blend_expand, blend_matches, blend_spine, blend_steps, blend_steps_settled, member_pairs_of, pin_spine};
use vectorcraft_doc::inks::map_node_colors;
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{
    AppearanceItem, ChangedMasks, ColorMode, Document, FillLayer, Node, NodeId, NodeKind, PlacedDocument, StrokeLayer, TextKind, TextObject,
};

use super::paints::curve_as_stops;
use super::{MAX_NEST, Writer, Xy, clip_path, hide, paint_objects_in, texts};
use crate::ai_ops;
use crate::import::{
    BLEND_PLUGIN, EVEN_ALONG_CURVES_KEY, MAX_BLEND_KEYS, MAX_BLEND_OBJECTS, MAX_KEY_SLOTS, MAX_TYPED_BLENDS, blend_reads, holds_blend, holds_type,
    laid_cost, nested_cost, same_steps_scaled, texts_in, type_as_read,
};

pub(in crate::ai_editing) const BLENDS: &str = "blends with easing, a color shift, start points of their own, Fill to Stroke as Rings, or Blend Stroke Edges, blends that keep contour starts other than the ones the keys match best, blends with geometry effects, an appearance or an opacity mask of their own, blends of objects other than type, paths, compound paths, groups and blends, of type that is threaded, Dynamic Text, scaled by two factors, in a Lab color, painted with a pattern, with attributes the editing copy leaves out or that it holds as outlines, of area type in a document with text wrap options, blends of type in the art of a graph, blends of type past 256 or past 1,000 text objects in their key objects, blends of clipping groups whose clipping object is hidden or isn't a path or compound path, of more than 62 key objects, of hidden key objects, of key objects that hold a blend of type or a blend that is written as its steps itself, of key objects with geometry or Pathfinder effects or a group's own fills and strokes, or of key objects the editing copy would change (empty paths or subpaths, paths and compound path members of several subpaths, several fills or strokes, strokes a plain line can't draw, dashes of more than 64 lengths, hidden fills or strokes, fills or strokes other than a color or, where every key object is a path or compound path, a linear or radial gradient fill with Classic interpolation, at least 1 pt long and wide, of up to 64 opaque stops that name no swatches and are at least 1% apart, without moved midpoints, spread or dither, in a Lab color or with transparency or effects of their own, effects or opacity masks), blends where one key object has a fill or stroke of no paint or a stroke of no width and another has one that draws, blends inside objects with geometry or Pathfinder effects or a group's own fills and strokes, blends whose spine has more than one part, blends whose step count is close to where rounding changes it, blends that would open with other settings or not as they are drawn (such as blends of gradients fitted to their objects at different angles), blends in opacity masks, pattern tiles, symbols and art cut to a clipping object or nested eight levels deep in art written in place of other objects (symbol instances, live objects, brushed strokes), blends whose art would pass the most objects the reader reads, and blends that hold other blends or that make another number of steps at the reduced scale of a large canvas are written as their steps in the editing data for other apps";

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
    /// The spine part and its curve spacing flag.
    spine: Option<(PathData, bool)>,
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
        // Hidden lines (pattern tiles, opacity masks) but those of a group with an art style, symbols'
        // definitions and art cut to a clipping object aren't read as live blends. (No blend is
        // written live in a look, which holds its steps.)
        if (self.hidden > 0 && !self.at_group()) || self.in_symbol || self.clip.is_some() || self.nest >= MAX_NEST {
            return None;
        }
        // At a large canvas's scale it makes other steps than the ones drawn ([`counted_at_full_size`]).
        if self.full_size.contains_key(&n.id) {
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
        if !keys.iter().all(|k| self.type_reads_back(k)) {
            return None;
        }
        // The key objects with their type and the blends in them as the reader makes them and their
        // colors as written, which is what it lays the steps out from.
        let given = keys;
        let mut inner = HashMap::new();
        let mut keys = self.keys_as_written(given)?;
        for (k, given) in keys.iter_mut().zip(given).filter(|(k, _)| holds_blend(k)) {
            self.plan_inner_blends(k, given, &mut inner)?;
        }
        let nested = !inner.is_empty();
        let keys = &keys;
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
        let part = written.spine.as_ref().and_then(|s| s.subpaths.first());
        let curved = part.is_some_and(|s| (0..s.segment_count()).any(|i| !s.segment_is_line(i)));
        let part = part.map(|sp| (PathData::single(sp.clone()), written.even_along_curves));
        let mut budget = self.blend_budget;
        let read = blend_reads(keys, &ids, part.as_ref().map(|(path, even)| (path, *even)), &record, &drawn, self.canvas_scale, &mut budget)
            .filter(|read| gradients_read_back(keys, read, &drawn))?;
        let without_curve_spacing = |spec| BlendSpec { even_along_curves: false, ..spec };
        if read != written && (curved || without_curve_spacing(read.clone()) != without_curve_spacing(written)) {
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
        let read = NodeKind::Blend { children: keys.clone(), spec: Box::new(read) };
        Some(LiveBlend { keys: given.clone(), ids, spine: part, record, steps, copies, read, inner })
    }

    /// Key objects `given` with their type as the reader makes it, their colors as written and their
    /// gradients placed as the data holds them. `None` when a gradient would read back otherwise, or
    /// is blended with another key object than a path or compound path.
    fn keys_as_written(&self, given: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
        let mut keys: Vec<Arc<Node>> = given.iter().map(|k| self.colors_as_written(type_as_read(k))).collect();
        let graded = keys.iter().any(|k| k.appearance.items.iter().any(|i| fill_gradient(i).is_some()));
        let held = !graded || keys.iter_mut().all(|k| is_shape(k) && place_gradient(Arc::make_mut(k), self.doc));
        // A fill or stroke the editing copy leaves out is read back as none at all, and the steps
        // blend from it to another key's otherwise.
        (held && !left_out_against_drawn(&keys)).then_some(keys)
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

    /// Object `n` as it is at the document's own size, when its blends are drawn from there
    /// ([`counted_at_full_size`]): one of the layers, or of the art that [`Self::node_on_canvas`]
    /// is writing. `None` for the others, and for a definition's art.
    pub(super) fn at_full_size(&self, n: &Node) -> Option<Arc<Node>> {
        let own = self.on_reduced_canvas() && self.drawn == self.full_size_drawn;
        self.full_size.get(&n.id).filter(|_| own).cloned().flatten()
    }

    /// Is the art being written at the scale of a large canvas: not in a symbol's or pattern's
    /// definition, whose art keeps its own size?
    pub(super) fn on_reduced_canvas(&self) -> bool {
        self.mask_canvas_scale != 1.0 && !self.in_symbol && self.defining.is_empty()
    }

    /// Is the art being written reduced to the scale of a large canvas ([`Self::on_reduced_canvas`])?
    /// Not in a pattern fill's tiles, which are written in the pattern's space, at their own size.
    pub(super) fn writes_reduced_art(&self) -> bool {
        self.on_reduced_canvas() && !self.pattern_mask_art
    }

    /// Is the art of `symbol` placed at the document's own size and then written by
    /// [`Self::node_on_canvas`]: on a large canvas, one of [`symbols_at_full_size`]?
    pub(super) fn places_at_full_size(&self, symbol: &str) -> bool {
        self.writes_reduced_art() && self.full_size_symbols.contains(symbol)
    }

    /// Write `art`, drawn at the document's own size for an object, at the canvas's scale, as the
    /// layers are. The blends left in it make the steps they make at their own size.
    pub(super) fn node_on_canvas(&mut self, mut art: Arc<Node>) {
        let (doc, symbols, files, k) = (self.symbol_doc, &self.full_size_symbols, &mut self.file_blends, 1.0 / self.canvas_scale);
        let mut count = |art: &Arc<Node>| counted_at_full_size(doc, std::slice::from_ref(art), symbols, files, k);
        let mut counted = count(&art);
        if tell_apart(&mut art, &counted) {
            counted = count(&art);
        }
        let outer = (std::mem::replace(&mut self.full_size, counted), std::mem::replace(&mut self.full_size_drawn, self.drawn));
        // Its strokes and effects are scaled here, and those of its unlinked opacity masks where the
        // masks are written ([`Self::mask_art_in_layer`]).
        crate::ai_editing::unmark_design_copies(&mut art, &mut ChangedMasks::default());
        crate::import::scale_art(Arc::make_mut(&mut art), 1.0 / self.canvas_scale, true);
        self.node(&art);
        (self.full_size, self.full_size_drawn) = outer;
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

    /// Is all the type in key object `k` type that the reader makes the same type of again: type the
    /// text document holds with all its attributes ([`texts::holds`]), not threaded or Dynamic Text,
    /// without text wrap options, at one scale both ways, and in no Lab color, pattern or gradient (the
    /// reader keeps the drawn steps of a blend of patterned type)?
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
                    && !texts::placed_paints(t)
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
            if let Some((spine, even_along_curves)) = &b.spine {
                self.plain_object(spine, FillRule::NonZero, None, None, Xy::OPAQUE);
                self.body.push_str("%_/ArtDictionary :\n%_(S) /String (ShapeBlendPathType) ,\n");
                if *even_along_curves {
                    let _ = writeln!(self.body, "%_1 /Bool ({EVEN_ALONG_CURVES_KEY}) ,");
                }
                self.body.push_str("%_;\n%_\n");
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
/// Specified Distance counts from the length of a stored spine, and every segment of that spine
/// adds to how far the length may move. Without a stored spine, or where it has no length between two
/// keys, it counts from the keys' edges.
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

/// The objects [`counted_at_full_size`] finds, by id: each as it is at its own size, or `None` where
/// two of them have the same id, which are then drawn at the canvas's scale. An object in an opacity mask that
/// several objects share is one object.
pub(in crate::ai_editing) type FullSize = HashMap<NodeId, Option<Arc<Node>>>;

/// The objects in `art` (of `doc`, at its own size), opacity masks' art included, whose blends are
/// drawn from there when `art` is written `k` times as large: the blends that make another number of
/// steps at that size ([`same_steps_scaled`]), which are written as the steps they make at their own,
/// and the blends, envelopes, repeats, intertwined groups and placed documents that hold a blend (in
/// an opacity mask too), whose art is drawn with those of the blends in them, an instance or inline
/// graphic of one of `symbols` ([`symbols_at_full_size`]), or an opacity mask that isn't linked to its
/// object, whose art stays at its own size until the mask is written ([`Writer::mask_art_in_layer`])
/// while a repeat or a placed document moves it with the art. An envelope that bends pattern tiles
/// ([`bends_tiles`]), and what holds one, is among them too. (No blend with such a mask, repeat,
/// envelope or symbol in it is written live: [`plain_key`].) `files`: the answers for the placed files.
pub(in crate::ai_editing) fn counted_at_full_size(
    doc: &Document,
    art: &[Arc<Node>],
    symbols: &HashSet<String>,
    files: &mut FileBlends,
    k: f64,
) -> FullSize {
    /// The answers of `walk` for the art of opacity masks, by its address: `art` stays in memory and unchanged.
    type Masks = HashMap<*const Node, bool>;
    /// Does an object that holds `n` draw it at the document's own size?
    fn walk(n: &Arc<Node>, doc: &Document, symbols: &HashSet<String>, files: &mut FileBlends, k: f64, out: &mut FullSize, masks: &mut Masks) -> bool {
        let mut holds = false;
        for c in n.children().into_iter().flatten() {
            holds |= walk(c, doc, symbols, files, k, out, masks);
        }
        // `n`'s own mask is written with `n`, not drawn with its art.
        let mut masked = false;
        if let Some(mask) = n.extras().mask.as_ref() {
            let art = Arc::as_ptr(&mask.art);
            masked = match masks.get(&art) {
                Some(&drawn) => drawn,
                None => {
                    let drawn = walk(&mask.art, doc, symbols, files, k, out, masks);
                    masks.insert(art, drawn);
                    drawn
                }
            } || !mask.linked;
        }
        let full = match &n.kind {
            NodeKind::Blend { .. } => holds || !same_steps_scaled(&n.kind, k),
            NodeKind::Envelope { .. } => holds || bends_tiles(n),
            NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => holds,
            NodeKind::PlacedDocument(p) => files.may_hold(doc, p),
            _ => false,
        };
        if full {
            out.entry(n.id).and_modify(|e| *e = None).or_insert_with(|| Some(n.clone()));
        }
        full || holds || masked || matches!(n.kind, NodeKind::Blend { .. }) || symbols_shown(n).any(|s| symbols.contains(s))
    }
    let (mut out, mut masks) = (FullSize::new(), Masks::new());
    for n in art {
        walk(n, doc, symbols, files, k, &mut out, &mut masks);
    }
    out
}

/// Is `n` an envelope with Distort Pattern Fills? It draws the tiles of the patterns in its contents
/// as art, and a tile can hold blends, instances through 9-slice guides and unlinked opacity masks.
/// Such an envelope is drawn at the document's own size whatever its tiles hold: they aren't looked
/// into.
fn bends_tiles(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Envelope { options, .. } if options.patterns())
}

/// The symbols that object `n` draws the art of: an instance's, and those of type's inline graphics.
pub(super) fn symbols_shown(n: &Node) -> impl Iterator<Item = &str> {
    let (instance, text) = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => (Some(symbol.as_str()), None),
        NodeKind::Text(t) => (None, Some(t)),
        _ => (None, None),
    };
    let inline = text.into_iter().flat_map(|t| &t.runs).filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.as_str());
    instance.into_iter().chain(inline)
}

#[cfg(test)]
thread_local! {
    /// How many objects of placed files' art [`needs_full_size`] has looked at on this thread.
    pub(in crate::ai_editing) static FILE_OBJECTS_LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the art of each placed file that a save has met is drawn at the document's own size
/// ([`needs_full_size`]), by the address of that art (which each entry keeps). Every placement of the
/// file shares the answer.
#[derive(Default)]
pub(in crate::ai_editing) struct FileBlends(HashMap<usize, (Arc<Node>, bool)>);

impl FileBlends {
    /// Is the art that placed document `p` of `doc` shows drawn at the document's own size? That is what
    /// baking made of its file's art, else the art given in place of it, else the file's own.
    fn may_hold(&mut self, doc: &Document, p: &PlacedDocument) -> bool {
        let Some(read) = p.art_read(Some(doc)).0 else { return false };
        let art = doc.baked_placed_art(&p.key).unwrap_or_else(|| read.shown_art());
        self.0.entry(Arc::as_ptr(art) as usize).or_insert_with(|| (art.clone(), needs_full_size(art))).1
    }
}

/// Does `n`, of a placed file's art, hold an opacity mask that isn't linked to its object, which the
/// file's placement moves with the art, or can it draw a blend: does it hold one, in its opacity
/// masks too, or a symbol's art ([`symbols_shown`]), another placed document or an envelope's pattern
/// tiles ([`bends_tiles`]), which aren't looked into? Looks no further than the first of these.
fn needs_full_size(n: &Node) -> bool {
    /// `seen`: the art of the opacity masks looked at.
    fn needs(n: &Node, seen: &mut HashSet<*const Node>) -> bool {
        #[cfg(test)]
        FILE_OBJECTS_LOOKED_AT.with(|c| c.set(c.get() + 1));
        matches!(n.kind, NodeKind::Blend { .. } | NodeKind::PlacedDocument(_))
            || bends_tiles(n)
            || symbols_shown(n).next().is_some()
            || n.extras().mask.as_ref().is_some_and(|mask| !mask.linked || (seen.insert(Arc::as_ptr(&mask.art)) && needs(&mask.art, seen)))
            || n.children().into_iter().flatten().any(|c| needs(c, seen))
    }
    needs(n, &mut HashSet::new())
}

/// The names of the symbols of `doc` with 9-slice guides, whose corners keep the size of the art, and
/// of those whose art draws a blend, has an opacity mask that isn't linked to its object, or has an
/// envelope that bends pattern tiles ([`bends_tiles`]): in the art itself, its opacity masks' art, a
/// file it places (`files`), or the art of a symbol that one of these shows, at any depth. A symbol
/// whose art shows one with guides is among them too. So are those in `shaped`, whose effects are
/// applied where an instance puts the art ([`super::expanded::ShapedSymbols`]).
pub(in crate::ai_editing) fn symbols_at_full_size(doc: &Document, shaped: &HashSet<&String>, files: &mut FileBlends) -> HashSet<String> {
    // The symbols whose art shows each symbol.
    let mut shown_by: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut todo: Vec<&str> = vec![];
    for s in &doc.symbols {
        let mut holds = doc.symbol_nine_slice(&s.name).is_some() || shaped.contains(&s.name);
        walk_with_masks_once(&s.art, &mut HashSet::new(), &mut |n| {
            holds |= match &n.kind {
                NodeKind::Blend { .. } => true,
                NodeKind::PlacedDocument(p) => files.may_hold(doc, p),
                _ => bends_tiles(n),
            };
            holds |= n.extras().mask.as_ref().is_some_and(|mask| !mask.linked);
            for symbol in symbols_shown(n) {
                shown_by.entry(symbol).or_default().push(&s.name);
            }
        });
        if holds {
            todo.push(&s.name);
        }
    }
    let mut found = HashSet::new();
    while let Some(name) = todo.pop() {
        if found.insert(name.to_string()) {
            todo.extend(shown_by.get(name).into_iter().flatten());
        }
    }
    found
}

/// Gives the live objects in `art` that have the id of another one there (9-slice guides draw an
/// object once in each cell, and a repeat once for each copy) ids of their own where `counted` has
/// that id, so [`counted_at_full_size`] finds each. An object in an opacity mask that several objects share
/// counts once, and they go on sharing the mask. True when it changed any.
fn tell_apart(art: &mut Arc<Node>, counted: &FullSize) -> bool {
    fn shared(n: &Node, counted: &FullSize) -> bool {
        let live = matches!(
            n.kind,
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } | NodeKind::PlacedDocument(_)
        );
        live && counted.contains_key(&n.id)
    }
    /// `used`: every id in the art; `met`: those of the shared ids passed; `next`: above the ids left
    /// to give; `masks`: the changed art of the opacity masks passed.
    fn renumber(
        n: &mut Arc<Node>,
        counted: &FullSize,
        used: &mut HashSet<NodeId>,
        met: &mut HashSet<NodeId>,
        next: &mut u64,
        masks: &mut ChangedMasks,
    ) {
        let n = Arc::make_mut(n);
        if shared(n, counted) && !met.insert(n.id) {
            while *next > 0 {
                *next -= 1;
                if used.insert(NodeId(*next)) {
                    n.id = NodeId(*next);
                    break;
                }
            }
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            let changed = masks.changed(&mask.art, |art, masks| {
                let mut art = art.clone();
                renumber(&mut art, counted, used, met, next, masks);
                Some(art)
            });
            if let Some(changed) = changed {
                mask.art = changed;
            }
        }
        for c in n.children_mut().into_iter().flatten() {
            renumber(c, counted, used, met, next, masks);
        }
    }
    let (mut used, mut met, mut twice) = (HashSet::new(), HashSet::new(), false);
    walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
        used.insert(n.id);
        twice |= shared(n, counted) && !met.insert(n.id);
    });
    if twice {
        met.clear();
        let mut next = u64::MAX;
        renumber(art, counted, &mut used, &mut met, &mut next, &mut ChangedMasks::default());
    }
    twice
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
/// copied whole, and its own key objects are compared when it is planned. Neither is a compound path,
/// whose members' own fills and strokes don't draw.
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
        let clip = n.clipping_path_index();
        let members = n.children().filter(|_| !matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Compound { .. }));
        for (i, c) in members.into_iter().flatten().enumerate() {
            tally(c, clipping || clip == Some(i), art, clips);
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
/// or none, or the fill of a key that is itself a path or compound path in a gradient the data holds
/// ([`plain_gradient`]; the reader compares those of a group's members by their outlines alone),
/// opaque in the normal blending mode? (A group's own fills and strokes are baked into art of their
/// own, and such blends aren't [`unbaked_blends`]. Those of a compound path's members don't draw, so
/// they can be any.)
fn plain_key(k: &Node) -> bool {
    /// [`plain_key`] of `n`: the key itself (`own`) or an object in it, whose fills and strokes draw
    /// (`painted`) unless a compound path paints it.
    fn plain(n: &Node, own: bool, painted: bool) -> bool {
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
            NodeKind::Group { clip: true, .. } => n.clipping_path().is_some_and(|c| c.visible && clip_path(c).is_some()),
            _ => false,
        };
        let items: &[AppearanceItem] = if painted { &n.appearance.items } else { &[] };
        let fills = items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_))).count();
        let strokes = items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count();
        let order = !matches!(items, [AppearanceItem::Stroke(_), AppearanceItem::Fill(_)]);
        let graded = |i: &AppearanceItem| own && is_shape(n) && fill_gradient(i).is_some_and(plain_gradient);
        let quiet = items.iter().all(|i| {
            i.visible()
                && (matches!(i.paint(), Paint::Solid { .. } | Paint::None) || graded(i))
                // A color that names no global or spot swatch is written in RGB, so a Lab color
                // would come back as another.
                && !matches!(i.paint(), Paint::Solid { color: Color::Lab { .. }, .. })
                && i.effects().is_empty()
                && i.opacity() >= 1.0
                && i.blend() == BlendMode::Normal
                && !matches!(i, AppearanceItem::Stroke(s) if !crate::ai_ops::plain_stroke(s) || !dash_read_back(s))
        });
        let members_painted = !matches!(n.kind, NodeKind::Compound { .. });
        kind && fills <= 1
            && strokes <= 1
            && order
            && quiet
            && n.appearance.effects.is_empty()
            && n.extras().mask.is_none()
            && n.children().into_iter().flatten().all(|c| plain(c, false, members_painted))
    }
    plain(k, true, true)
}

/// The most stops a gradient of a key object has in a blend written live. A step between two
/// gradients has a stop at each stop of both at most, which the reader still reads
/// ([`crate::import::MAX_GRADIENT_STOPS`]).
const MAX_KEY_STOPS: usize = crate::import::MAX_GRADIENT_STOPS / 4;
/// How far apart, along the gradient, its stops are at least there, and how long (pt) the gradient is
/// at least, and across it a radial one. The reader compares the colors at some places of each step,
/// and a gradient that changes color more abruptly can have another color there once its numbers are
/// rounded.
const MIN_STOP_GAP: f32 = 0.01;
const MIN_KEY_GRADIENT: f64 = 1.0;

fn is_shape(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

/// The gradient of fill `i`; `None` for a stroke and for another paint.
fn fill_gradient(i: &AppearanceItem) -> Option<&GradientPaint> {
    match i {
        AppearanceItem::Fill(FillLayer { paint: Paint::Gradient(g), .. }) => Some(g),
        _ => None,
    }
}

/// Is `g` a linear or radial gradient with Classic interpolation, neither dithered nor repeated, whose stops the data mixes as
/// they are: opaque ones, at most [`MAX_KEY_STOPS`], in their order and at least [`MIN_STOP_GAP`]
/// apart, with centered midpoints, that link to no swatch, in colors other than Lab?
fn plain_gradient(g: &GradientPaint) -> bool {
    let g = &g.gradient;
    let plain = |s: &GradientStop| s.opacity >= 1.0 && s.swatch.is_none() && s.plates.is_none() && !matches!(s.color, Color::Lab { .. });
    matches!(g.kind, GradientKind::Linear | GradientKind::Radial)
        && g.method.is_classic()
        && !g.is_spread()
        && !g.dither
        && !g.moves_midpoints()
        && g.stops.windows(2).all(|w| w[1].offset - w[0].offset >= MIN_STOP_GAP)
        && (1..=MAX_KEY_STOPS).contains(&g.stops.len())
        && g.stops.iter().all(plain)
}

/// Fix the gradient fill of path or compound path `n`, if it has one, to its place on `n`'s bounds, as
/// the data holds it. False when the data would hold it with other stops, or when it is shorter or
/// narrower than [`MIN_KEY_GRADIENT`].
fn place_gradient(n: &mut Node, doc: &Document) -> bool {
    let Some(bounds) = n.geometric_bounds() else { return false };
    n.appearance.items.iter_mut().all(|i| {
        let AppearanceItem::Fill(FillLayer { paint: Paint::Gradient(g), .. }) = i else { return true };
        g.pin(bounds);
        let sized =
            g.geom.is_some_and(|at| at.length().is_finite() && at.length() >= MIN_KEY_GRADIENT && at.length() * at.aspect >= MIN_KEY_GRADIENT);
        sized && *curve_as_stops(&g.gradient, doc, false) == g.gradient
    })
}

/// How far apart, as a fraction of its length, a point can be along the gradients of a drawn step and of
/// the step that the reader lays out: a tenth of [`MIN_STOP_GAP`].
const GRADIENT_SHIFT: f64 = 0.001;
/// How far apart the red, green and blue of two such gradients can be at a stop.
const GRADIENT_COLOR: f32 = 0.02;

/// Do the steps `drawn` have the gradient fills of those that the reader lays out from `keys` and `read`,
/// all over each step? The reader compares the colors at some places only ([`blend_reads`]), and a narrow
/// band of color can lie between them.
fn gradients_read_back(keys: &[Arc<Node>], read: &BlendSpec, drawn: &[Node]) -> bool {
    let graded = |n: &Node| n.appearance.items.iter().any(|i| fill_gradient(i).is_some());
    if !drawn.iter().any(graded) {
        return true;
    }
    let laid = blend_expand(keys, read);
    laid.len() == drawn.len() && laid.iter().zip(drawn).all(|(a, b)| same_step_gradient(a, b))
}

/// Do steps `a` and `b` have the same gradient fill, or neither one?
fn same_step_gradient(a: &Node, b: &Node) -> bool {
    let gradient = |n: &Node| n.appearance.items.iter().find_map(fill_gradient).cloned();
    match (gradient(a), gradient(b)) {
        (None, None) => true,
        (Some(x), Some(y)) => x.gradient.kind == y.gradient.kind && same_stops(&x, &y) && same_places(&along(&x, a), &along(&y, b)),
        _ => false,
    }
}

/// Do `a` and `b` have the same colors at each stop of either? Both mix evenly between their stops, so
/// they have the same ones between them too.
fn same_stops(a: &GradientPaint, b: &GradientPaint) -> bool {
    let (x, y) = (a.gradient.sampler_keep_model(), b.gradient.sampler_keep_model());
    a.gradient.stops.iter().chain(&b.gradient.stops).all(|s| {
        let ((x, x_opacity), (y, y_opacity)) = (x(s.offset), y(s.offset));
        let near = |a: f32, b: f32| (a - b).abs() <= GRADIENT_COLOR;
        near(x_opacity, y_opacity) && x.to_rgb().iter().zip(y.to_rgb()).all(|(x, y)| near(*x, y))
    })
}

/// How far along `g`, the linear or radial gradient fill of `n`, the corners of `n`'s bounds, the middles of
/// their sides and their center are. The nine places tell a linear gradient's position, and a radial one's,
/// from any other. Empty without bounds.
fn along(g: &GradientPaint, n: &Node) -> Vec<f64> {
    let Some(bounds) = n.geometric_bounds() else { return vec![] };
    let at = g.resolve(bounds);
    let places = [0.0, 0.5, 1.0].map(|x| [0.0, 0.5, 1.0].map(|y| Point::new(bounds.x0 + bounds.width() * x, bounds.y0 + bounds.height() * y)));
    places.as_flattened().iter().map(|p| at.param_at(g.gradient.kind, *p)).collect()
}

/// Are the places `a` and `b` that [`along`] gives the same, but for [`GRADIENT_SHIFT`]?
fn same_places(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= GRADIENT_SHIFT)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Point, Rect, SubPath, shapes};
    use vectorcraft_color::{Gradient, GradientSpread};
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, WARP_NET};
    use vectorcraft_doc::{Appearance, CharStyle, InlineArt, MAX_SYMBOL_NODES, OpacityMask, RepeatSpec, Symbol, TextRun};

    use super::super::SYMBOL_LIMIT;
    use super::*;
    use crate::import::blend_work;

    /// An envelope that bends pattern tiles, in shared opacity masks, is found once and keeps the masks shared.
    /// One that is there twice, in masks of their own too, gets an id for each.
    #[test]
    fn art_drawn_at_full_size_is_found_and_told_apart_in_shared_masks() {
        use vectorcraft_doc::shared_mask_art::{read_each, rows, shared_levels};

        let mut doc = Document::new(100.0, 100.0);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let square = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(square.clone())],
            kind: Box::new(arc),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions { distort_pattern_fills: true, ..EnvelopeOptions::NEW },
            frame: Box::default(),
        };
        let bent = Node::new(doc.alloc_id(), kind);
        let twice = Node::group(doc.alloc_id(), vec![Arc::new(bent.clone()), Arc::new(bent.clone())]);
        for (object, envelopes) in [(&square, 0), (&bent, 1), (&twice, 2)] {
            for row in rows(&mut doc, object) {
                let what = format!("{envelopes} envelopes, {}", row.name);
                let mut art = Arc::new(row.art);
                assert_eq!(needs_full_size(&art), envelopes > 0, "{what}");
                let mut placed = Document::new(100.0, 100.0);
                placed.symbols.push(Symbol { name: "Masked".into(), art: art.clone(), dynamic: false });
                let mut files = FileBlends::default();
                let symbols = symbols_at_full_size(&placed, &HashSet::new(), &mut files);
                assert_eq!(symbols.contains("Masked"), envelopes > 0, "{what}");
                let counted = counted_at_full_size(&placed, std::slice::from_ref(&art), &symbols, &mut files, 0.1);
                // An id that several objects have has no object.
                let copies = envelopes * row.copies;
                let found: Vec<_> = counted.iter().map(|(id, n)| (*id, n.is_some())).collect();
                assert_eq!(found, if envelopes == 0 { vec![] } else { vec![(bent.id, copies == 1)] }, "{what}");

                assert_eq!(tell_apart(&mut art, &counted), copies > 1, "{what}");
                let ids = read_each(&art, |n| matches!(n.kind, NodeKind::Envelope { .. }).then_some(n.id));
                assert_eq!((ids.len(), ids.iter().collect::<HashSet<_>>().len()), (copies, copies), "{what}");
                assert_eq!(shared_levels(&art), row.shared, "{what}");
            }
        }
    }

    /// A placed file counts at full size by the art that the document shows for it: what baking made of
    /// the file's art, else the art given in its place, else the file's own.
    #[test]
    fn a_placed_file_counts_by_the_art_shown_for_it() {
        use vectorcraft_doc::placed_document::prime;
        let square = |id: u64, x: f64| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let blend = || {
            let kind = NodeKind::Blend { children: vec![square(1, 0.0), square(2, 50.0)], spec: Box::new(BlendSpec::default()) };
            Node::group(NodeId(3), vec![Arc::new(Node::new(NodeId(4), kind))])
        };
        let plain = || Node::group(NodeId(5), vec![square(6, 0.0)]);
        let placed = PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("shown.vectorcraft"),
            key: "ai-editing-counted-by-the-art-shown".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = vectorcraft_doc::ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
        prime(&placed, blob.bytes.clone(), (Document::new(100.0, 20.0), plain(), Rect::new(0.0, 0.0, 100.0, 20.0)));
        let mut doc = Document::new(200.0, 100.0);
        doc.images.insert(placed.key.clone(), blob);
        let shown = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed.clone())));
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let mut doc = doc.with_placed_art().into_owned();
        let mut files = FileBlends::default();
        assert!(!files.may_hold(&doc, &placed), "the file's own art has no blend");
        doc.set_placed_art(&placed.key, Arc::new(blend()));
        assert!(files.may_hold(&doc, &placed), "the art given in its place has one");
        doc.bake_placed_art(&placed.key, plain());
        assert!(!files.may_hold(&doc, &placed), "the baked art has none");
    }

    /// A clipping path is compared with clipping paths wherever it lies in its group: a filled member
    /// below a marked path without a fill is art, as the filled member above one is.
    #[test]
    fn a_marked_clipping_path_is_compared_with_clipping_paths() {
        let square = |id: u64, fill: Paint| {
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0))
        };
        let group = |above: bool| {
            let mut clip = square(1, Paint::None);
            clip.set_clipping_path(true);
            let mut children = vec![Arc::new(clip), Arc::new(square(2, Paint::solid(Color::BLACK)))];
            if above {
                children.reverse();
            }
            Arc::new(Node::new(NodeId(3), NodeKind::Group { children, clip: true }))
        };
        // Neither the strokes, which are all left out, nor the fills differ among the clipping paths or the art.
        assert!(!left_out_against_drawn(&[group(false), group(true)]));
        assert!(left_out_against_drawn(&[group(false), Arc::new(square(4, Paint::None))]), "art without a fill beside art with one");
    }

    /// A compound path can be a key object of a live blend whatever fills its members have, since those don't
    /// draw: here one member has none and the other a gradient that repeats, which the compound path itself
    /// or a path in a group can't have.
    #[test]
    fn the_fills_of_a_compound_paths_members_do_not_count_in_a_key_object() {
        let repeating = || {
            let stops = [(0.0, Color::BLACK), (1.0, Color::rgb(1.0, 0.0, 0.0))].map(|(at, color)| GradientStop::new(at, color));
            let mut g = Gradient::new(GradientKind::Linear, stops.into());
            (g.spread, g.repeats) = (GradientSpread::Repeat, 3);
            Paint::Gradient(Box::new(GradientPaint::new(g)))
        };
        let black = || Paint::solid(Color::BLACK);
        let look = |fill: Paint| Appearance::basic(fill, Paint::None, 0.0);
        let square = |id: u64, fill: Paint| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(fill)));
        let compound = |fill: Paint, members: [Paint; 2]| {
            let children = members.into_iter().zip(1..).map(|(fill, id)| square(id, fill)).collect();
            let mut n = Node::new(NodeId(3), NodeKind::Compound { children, rule: FillRule::EvenOdd });
            n.appearance = look(fill).into();
            Arc::new(n)
        };
        let key = compound(black(), [Paint::None, repeating()]);
        assert!(plain_key(&key));
        assert!(!left_out_against_drawn(&[key, square(4, black())]));
        // The compound path's own fill counts, and so does that of a group's member.
        assert!(!plain_key(&compound(repeating(), [black(), black()])));
        assert!(!plain_key(&Node::group(NodeId(5), vec![square(6, repeating())])));
        assert!(left_out_against_drawn(&[compound(Paint::None, [black(), black()]), square(4, black())]));
    }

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

    /// An envelope of one square, and a repeat of it, are drawn at the document's own size when the
    /// envelope bends pattern tiles: with Distort Appearance and Distort Pattern Fills. The symbol
    /// that has the envelope in its art is placed at its own size then too, and so is a placed file.
    #[test]
    fn envelopes_that_bend_pattern_tiles_are_drawn_at_full_size() {
        let new = EnvelopeOptions::NEW;
        let cases = [
            ("both", EnvelopeOptions { distort_pattern_fills: true, ..new }, true),
            ("Distort Pattern Fills off", new, false),
            ("Distort Appearance off", EnvelopeOptions { distort_appearance: false, distort_pattern_fills: true, ..new }, false),
        ];
        for (what, options, full) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let square = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(square)],
                kind: Box::new(arc),
                fidelity: 50.0,
                editing: false,
                options,
                frame: Box::default(),
            };
            let envelope = Arc::new(Node::new(doc.alloc_id(), kind));
            let repeat = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![envelope.clone()], 8.0, 12.0))));
            doc.symbols.push(Symbol { name: "Bent".into(), art: envelope.clone(), dynamic: false });
            let mut files = FileBlends::default();
            let symbols = symbols_at_full_size(&doc, &HashSet::new(), &mut files);
            assert_eq!(symbols.contains("Bent"), full, "{what}");
            let counted = counted_at_full_size(&doc, std::slice::from_ref(&repeat), &symbols, &mut files, 0.1);
            assert_eq!([repeat.id, envelope.id].map(|id| counted.contains_key(&id)), [full; 2], "{what}");
            assert_eq!(needs_full_size(&repeat), full, "{what}");
        }
    }

    /// On a large canvas, the art of a symbol whose opacity mask holds a blend counts against the
    /// limit on symbol art with the mask's objects, for an instance and for an inline graphic: a
    /// path, and the mask's blend of two paths, fit where there is room for four objects and are
    /// left out, with the warning, where there is room for three.
    #[test]
    fn symbol_art_placed_at_full_size_counts_with_its_masks() {
        let mut doc = Document::new(400.0, 100.0);
        let mut square = |x: f64| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let (mut art, keys) = (square(0.0), vec![Arc::new(square(0.0)), Arc::new(square(100.0))]);
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(BlendSpec::default()) });
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(blend, true)));
        assert_eq!((art.count(), art.count_with_masks()), (1, 4));
        doc.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Masked".into(), xf: Affine::IDENTITY });
        let mut t = TextObject::point(Point::new(10.0, 70.0), "A", CharStyle::default());
        t.runs.push(TextRun::inline(InlineArt::new("Masked"), CharStyle::default()));
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        for (what, n) in [("instance", &instance), ("inline graphic", &text)] {
            for (room, fits) in [(4, true), (3, false)] {
                let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
                (w.symbols_live, w.canvas_scale, w.mask_canvas_scale) = (false, 10.0, 10.0);
                w.full_size_symbols = symbols_at_full_size(&doc, &HashSet::new(), &mut w.file_blends);
                w.symbol_nodes = MAX_SYMBOL_NODES - room;
                w.node(n);
                assert_eq!(MAX_SYMBOL_NODES - w.symbol_nodes, if fits { 0 } else { room }, "{what}, room for {room}");
                assert_eq!(w.warnings.iter().any(|x| x == SYMBOL_LIMIT), !fits, "{what}, room for {room}: {:?}", w.warnings);
            }
        }
    }
}
