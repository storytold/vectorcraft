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
//! Each blend is checked with the reader's own reading ([`crate::import::blend_reads`]) before it is
//! written: one the reader would read with other settings is written as its steps.

use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::blend::{blend_matches, blend_spine, blend_steps, blend_steps_settled, pin_spine};
use vectorcraft_doc::inks::map_node_colors;
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, Node, NodeId, NodeKind, StrokeLayer, TextKind, TextObject};

use super::{MAX_NEST, Writer, Xy, clip_path, hide, paint_objects_in, texts};
use crate::ai_ops;
use crate::import::{
    BLEND_PLUGIN, MAX_BLEND_KEYS, MAX_BLEND_OBJECTS, MAX_KEY_SLOTS, MAX_TYPED_BLENDS, blend_reads, texts_in, type_as_read, wrapped_around,
};

pub(in crate::ai_editing) const BLENDS: &str = "blends with easing, a color shift, start points of their own, Fill to Stroke as Rings, or Blend Stroke Edges, blends that keep contour starts other than the ones the keys match best, blends with geometry effects, an appearance or an opacity mask of their own, blends of objects other than type, paths, compound paths and groups, of type that is threaded, Dynamic Text, scaled by two factors, in a Lab color, painted with a pattern, with attributes the editing copy leaves out or that it holds as outlines, of area type in a document with text wrap options, blends of type with text wrap options or in a group with them in a document with area type, blends of type past 256 or past 1,000 text objects in their key objects, blends of clipping groups whose clipping object is hidden or isn't a path or compound path, of more than 62 key objects, of hidden key objects, of key objects that hold a blend, of key objects with geometry or Pathfinder effects or a group's own fills and strokes, or of key objects the editing copy would change (empty paths or subpaths, paths and compound path members of several subpaths, several fills or strokes, strokes a plain line can't draw, dashes of more than 64 lengths, hidden fills or strokes, fills or strokes other than a color, in a Lab color or with transparency or effects of their own, effects or opacity masks), blends where one key object has a fill or stroke of no paint or a stroke of no width and another has one that draws, blends inside objects with geometry or Pathfinder effects or a group's own fills and strokes, blends whose spine has more than one part, blends whose step count is close to where rounding changes it, blends that would open with other settings or not as they are drawn, blends in opacity masks, pattern tiles, symbols and art cut to a clipping object or nested eight levels deep in art written in place of other objects (symbol instances, live objects, brushed strokes), blends whose art would pass the most objects the reader reads, and every blend on a large canvas are written as their steps in the editing data for other apps";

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
}

impl Writer<'_> {
    /// Blend `n` as the reader reads it live, or `None` when it would read other settings or none
    /// (the blend is then written as its steps).
    pub(super) fn live_blend(&mut self, n: &Node) -> Option<LiveBlend> {
        let NodeKind::Blend { children: keys, spec } = &n.kind else { return None };
        // Hidden lines (pattern tiles, opacity masks) but those of a group with an art style, symbols'
        // definitions and art cut to a clipping object aren't read as live blends. (No blend is
        // written live in a look, which holds its steps.)
        if !self.blends_live || (self.hidden > 0 && !self.at_group()) || self.in_symbol || self.clip.is_some() || self.nest >= MAX_NEST {
            return None;
        }
        // Baking changes its keys, or the art it sits in ([`unbaked_blends`]).
        if !self.unbaked_blends.contains(&n.id) {
            return None;
        }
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
        // The key objects with their type as the reader makes it and their colors as written, which
        // is what it lays the steps out from.
        let given = keys;
        let keys: Vec<Arc<Node>> = given.iter().map(|k| self.colors_as_written(type_as_read(k))).collect();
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
        // change may come back other than drawn. Specified Distance counts from the spine's length,
        // and every segment of the spine adds to how far that may move.
        let segments = written.spine.as_ref().and_then(|s| s.subpaths.first()).map_or(0, |s| s.segment_count());
        let settle = match written.spacing {
            BlendSpacing::Distance(_) => SETTLE_LENGTH + segments as f64 * SETTLE_SEGMENT,
            _ => SETTLE_LENGTH,
        };
        if !blend_steps_settled(keys, &written, settle, SETTLE_COLOR) {
            return None;
        }
        let ids: Vec<String> = IDS.iter().take(keys.len()).map(|c| char::from(*c).to_string()).collect();
        let record = self.record(keys, &written)?;
        // Without room for the anchors of its steps, the blend is written as its keys.
        let doc = self.doc;
        let (art, copies) = self.expanded_in_room(|| vectorcraft_effects::expand_live_deep(Some(doc), n), |art| art);
        let copies = copies.ok()?;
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
        Some(LiveBlend { keys: given.clone(), ids, spine: part, record, steps, copies })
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
    pub(super) fn blend(&mut self, n: &Node, xy: Xy) -> bool {
        let budget = self.blend_budget;
        let Some(b) = self.live_blend(n) else { return false };
        if !self.write_blend(&b, n) {
            self.blend_budget = budget;
            return false;
        }
        // The blend's dictionary goes after the record and before this block ([`Self::node`]).
        self.state_block(xy);
        true
    }

    /// Blend `n`, as `b` holds it, without the state block of its transparency ([`Self::blend`]).
    /// False, writing nothing, when art in it would be left out at the object limit, or when the drawn
    /// look written before it with an art style left no room for the copies in its steps.
    pub(super) fn write_blend(&mut self, b: &LiveBlend, n: &Node) -> bool {
        if self.copied == 0 && b.copies > self.copied_anchor_room() {
            return false;
        }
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
                self.blend_role = None;
            }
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
        let steps = self.open_group("u");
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
        // A key or a step of type written as its outlines would open as other art than the other.
        if !opened || !steps || self.outlined != outlined || self.left_out_since(charges) {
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
/// with a clipping group of as many members.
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
        for (i, c) in n.children().into_iter().flatten().enumerate() {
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
/// [`Writer::type_reads_back`] says so too), paths, compound paths and groups (holding no blend),
/// clipping groups among them when they clip by a shown path or compound path, without effects or
/// opacity masks, each with at most one fill and one plain stroke over it (a line the data draws as
/// it is), each fill and stroke shown, in a color other than Lab or none, opaque in the normal
/// blending mode? (A group's own fills and strokes are baked into art of their
/// own, and such blends aren't [`unbaked_blends`].)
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
            NodeKind::Group { clip: false, .. } | NodeKind::Text(_) => true,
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
