use super::directives::{holds_text_slot, masks_with_text_slot, pair_ids};
use super::document::{BindingRef, holds_wrap_object, is_wrap_object, slot_frame, slot_of};
use super::legacy_object::{LEGACY_MASK_LEFT_OUT, LEGACY_TEXT, holds_art, is_legacy_text, join_left_out, last_kept, only_kept};
use super::legacy_text::{MASK_NOT_CLIPPED, NESTED_MASK_LEFT_OUT, PATHS_MASK_LEFT_OUT, TYPE_MASK_LEFT_OUT, is_painted};
use super::masks::{copy_weight, fill_weight};
use super::ops::{
    check_left_for, draws_opaque, is_opaque, item_shows, keep_contents, paints_apart, path_rule, show_look_members, take_attributes, takes_room,
};
use super::profile::{Foreign, ForeignColors};
use super::types::{
    AddedParts, BlendArt, DrawnEnvelope, Frame, GState, Kind, LayerMark, MAX_DEPTH, MAX_TAGS, Missing, MissingIn, PLACED_FILES, PartState,
    PathsMasks, PendingEnvelope, PluginEnded, SetFor, UNSET_BLACK, WrapPlaces, default_black, settle_black,
};
use super::{
    AppearanceItem, Arc, BezPath, BlendMode, ColorMode, FillRule, HashMap, HashSet, LayerColor, Node, NodeId, NodeKind, Obj, Paint, PathData, PathEl,
    Rc, Reader, V, obj,
};
use crate::import::ai::envelope::{DashedLook, WarpedLook};
use crate::import::ai::masked_type::put_looks_in;
use craft_geom::SubPath;
use kurbo::{Point, Rect};
use std::borrow::Cow;
use std::collections::BTreeSet;
use vectorcraft_doc::live::BlendSpacing;
use vectorcraft_doc::{
    Appearance, Effect, Knockout, ObjectAttributes, OpacityMask, PatternDef, ShapeMode, Shared, TextKind, TextObject, TextWrap, VariableKind,
    VariantLookup,
};

/// The effects of the paths of a compound path that ends, by path ([`Reader::without_nested_compounds`]).
type NestedPathEffects = HashMap<NodeId, NestedPathEffect>;

/// [`Reader::skipped`] and [`Reader::left_out`], and [`Reader::missing`], when a container opened.
type Counts = ((usize, usize), Missing);

#[derive(Clone, Default)]
struct NestedPathEffect {
    /// The nested compound path that the path was in, if any.
    source: Option<NodeId>,
    /// The path's own effects, which go before those of `source`.
    own: Vec<Effect>,
    /// Does an effect of `source` reshape several paths around their joint bounds?
    reshapes_together: bool,
}

/// The note for a group with clipping paths in a compound path that an effect keeps whole ([`Reader::holds_grouped_clip`]).
pub(super) const GROUP_NOT_CLIPPED: &str =
    "some groups with clipping paths in a compound path don't clip, because an effect applies to the whole group";

/// The note for one whose effects would have too many copies ([`Reader::take_grouped_clips`]).
pub(super) const GROUP_EFFECTS_NOT_COPIED: &str =
    "some groups with clipping paths in a compound path don't clip, because their effects on each object are more than can be read";

/// The note for one that several clipping paths clip where they can't be read as one path ([`Reader::joined_stack`]).
pub(crate) const GROUP_CLIPS_NOT_JOINED: &str =
    "some groups with several clipping paths in a compound path don't clip, because the area that the paths all cover can't be one path";

/// The note for one whose fills reach out of that one path, which clips them too.
pub(crate) const GROUP_FILLS_CUT: &str =
    "some fills of groups with several clipping paths in a compound path show only in the area that the paths all cover";

/// The note for a compound path or a group in a compound path whose effect goes to each of its paths
/// ([`Reader::finish_nested_path_effects`], [`Reader::pass_look`]).
const NESTED_PATHS_RESHAPED_APART: &str =
    "some effects on groups or compound paths in compound paths reshape each path on its own instead of all of them together";

/// The note for effects on some paths of a compound path that aren't applied ([`Reader::reshape_path`]).
pub(crate) const PATH_EFFECTS_LEFT_OUT: &str =
    "some effects on single paths of compound paths were left out, because they make too many points or can't be applied in full";

/// The note for a pattern or stroke that an effect on one path of a compound path changes too.
const PATH_PAINT_LEFT: &str =
    "some effects on single paths of compound paths reshape the path, but don't move its patterns or scale its strokes along";

/// Most points that effects on single paths of compound paths take or make in one import ([`Reader::reshaped_points`]).
pub(super) const MAX_RESHAPED_POINTS: usize = 1 << 22;

/// Fewest of those points that an effect which can't be applied in full counts as: its result doesn't show how much work it
/// took.
const INCOMPLETE_EFFECT_POINTS: usize = MAX_RESHAPED_POINTS / 64;

/// The transparency of an object that has none of its own.
pub(super) const NO_TRANSPARENCY: PartState = (1.0, BlendMode::Normal, false, false);

/// The note for a text frame whose transparency can't be kept apart from its text's.
pub(super) const FRAME_TRANSPARENCY: &str =
    "the frame of some type has a transparency of its own that its fill and stroke can't keep beside the type's: it shows differently";

/// The note for a text frame in a symbol painted with a pattern whose place in the symbol isn't known.
pub(super) const SYMBOL_FRAME_PATTERN: &str = "the pattern on the frame of some type in a symbol is left out";

/// The note for type that ends a clipping group in groups whose place it can't take ([`Reader::ungrouped_type`]).
pub(super) const TYPE_UNCLIPPED: &str =
    "some type in a group that has a style, or an opacity mask beside another, doesn't clip the art it is a clipping mask of";

/// The note for type that takes the place of its group when both have a blending mode.
const GROUPED_TYPE_BLENDS: &str =
    "some type that clips a group has a blending mode and is in a group that has one too: the type keeps the group's only";

/// The note for type that takes the place of its groups when they and it have more tags than one object can.
pub(crate) const GROUPED_TYPE_TAGS: &str =
    "some type that clips a group is in groups with more object tags than it can take on: the last ones are left out";

/// The note for painted type that goes out of wraparound text with a transparency of its own ([`Reader::end_wraparound`]).
pub(crate) const WRAPAROUND_TRANSPARENCY: &str =
    "some wraparound text used as a mask has group transparency: the painted parts blend separately, which can change how they overlap";

/// The note when a clipping path stays in wraparound text as painted type moves out.
pub(crate) const WRAPAROUND_PAINT_CLIP: &str = "a clipping path in wraparound text clips its other objects but does not clip the lifted type's paint";

/// The note when copies of painted clipping paths clip what is around wraparound text, and that text's group with it.
pub(crate) const WRAPAROUND_PATH_PAINT_CUT: &str =
    "a clipping path in wraparound text keeps only the part of its fill and stroke that is inside every clipping path of that text";

/// The note when an asset member names a group whose type masks went out of it, all of them or all but the first.
pub(crate) const SHARED_TYPE_ASSET: &str = "an Asset Export asset that holds wraparound text leaves out type used as a mask in it";

impl<'a> Reader<'a> {
    // ---- frames ----------------------------------------------------------------------------

    pub(super) fn open(&mut self, kind: Kind, hidden: bool) -> Result<(), String> {
        if self.frames.len() >= MAX_DEPTH {
            return Err("its objects are nested too deeply".into());
        }
        if matches!(kind, Kind::Layer(_)) {
            self.ensure_space();
            self.check_symbols();
            if self.defs_only {
                self.make_no_checks();
            }
            // A layer's art starts from the default transparency, not from that of the art before
            // it: a placed file writes no `Xy` when it has none of its own. VectorCraft's data
            // leaves out an `Xy` that the art before the layer set.
            if !self.symbols_own_size {
                let plain = GState::default();
                let gs = &mut self.gs;
                (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape, gs.set_in) =
                    (plain.opacity, plain.blend, plain.isolate, plain.knockout, plain.knockout_shape, plain.set_in);
            }
        }
        // An image that nothing ended is in the art before this, not in it.
        if !matches!(kind, Kind::Obj(_)) {
            self.count_open_image();
        }
        let base = if matches!(kind, Kind::Obj(_)) { self.stack.len() } else { self.frames.last().map_or(0, |f| f.base) };
        // Type outside an opacity mask doesn't wrap around the mask's art.
        let type_in_layer = self.type_in_layer;
        self.type_in_layer &= !matches!(kind, Kind::Mask);
        self.frames.push(Frame {
            type_in_layer,
            kind,
            children: Vec::new(),
            hidden,
            after: self.after_object,
            after_unread_object: self.after_unread_object,
            plugin_ended: self.plugin_ended.take(),
            group_ended: self.group_ended,
            look_ended: self.look_ended,
            plugin_group: self.plugin_group,
            legacy_apart: self.legacy_apart,
            legacy_clip: self.legacy_clip,
            mesh_ended: self.mesh_ended,
            gs: self.gs.clone(),
            pending_unread_fill: self.pending_unread_fill,
            pending_unread_stroke: self.pending_unread_stroke,
            base,
            start: self.lex.offset(),
            clips: Vec::new(),
            wraps: WrapPlaces::default(),
            parts: None,
            compound_members: false,
            unread: Vec::new(),
            mask_owner_left_out: false,
            skipped: self.skipped,
            left_out: self.left_out,
            missing: self.missing,
            notes: Vec::new(),
            state: None,
            drawn_envelope: None,
        });
        self.set_after_object(false);
        Ok(())
    }

    /// Close the innermost frame, which must be of the kind `is` accepts.
    pub(super) fn close(&mut self, what: &str, is: impl Fn(&Kind) -> bool) -> Result<Frame, String> {
        match self.frames.last() {
            Some(f) if is(&f.kind) => {
                // A clipping path can wrap type outside its container. Wraparound text checks its own objects when it ends.
                let can_wrap = match &f.kind {
                    Kind::Layer(a) => a.visible,
                    Kind::Wrap | Kind::Compound => false,
                    _ => !f.gs.hidden,
                };
                // Legacy text passes its clipping paths to the parent below any lifted type.
                let wraps = can_wrap
                    && (f.wraps.any()
                        || (!matches!(f.kind, Kind::LegacyText) && f.clips.iter().any(|&i| f.children.get(i).is_some_and(holds_wrap_object))));
                let closed = self.pop_frame().ok_or_else(|| format!("`{what}` closes nothing"));
                if let Some(parent) = self.frames.last_mut().filter(|_| wraps) {
                    parent.wraps.note(parent.children.len());
                }
                closed
            }
            _ => Err(format!("`{what}` closes something it didn't open")),
        }
    }

    /// Add a node to the innermost container.
    pub(crate) fn add(&mut self, node: Node, hidden: bool) -> Result<(), String> {
        self.nodes += 1;
        self.node_room.check(self.nodes)?;
        if hidden {
            self.hidden_ids.insert(node.id);
        } else {
            self.member_looks.clear();
        }
        let id = node.id;
        match self.frames.last_mut() {
            Some(f) => {
                // The layer's art goes on: a state read after its last object wasn't the layer's.
                if matches!(f.kind, Kind::Layer(_)) {
                    self.layer_state = None;
                    (self.mesh_undo, self.container_undo) = (None, None);
                }
                f.children.push(node);
            }
            None => return Err("it has art outside its layers".into()),
        }
        self.set_after_object(true);
        self.look_ended = Some(id);
        Ok(())
    }

    /// Set whether an object just ended and clear any previous unread owner.
    pub(super) fn set_after_object(&mut self, after: bool) {
        self.after_object = after;
        self.after_unread_object = false;
    }

    /// The last object read, while nothing else started.
    pub(super) fn last_object(&mut self) -> Option<&mut Node> {
        if !self.after_object {
            return None;
        }
        self.frames.last_mut()?.children.last_mut()
    }

    pub(crate) fn new_node(&mut self, kind: NodeKind, gs: &GState) -> Node {
        let mut n = Node::new(self.doc.alloc_id(), kind);
        n.visible = !gs.hidden;
        n.locked = gs.locked;
        if n.locked
            && let Some(origin) = gs.lock_origin
        {
            self.lock_origins.insert(n.id, origin);
        }
        n
    }

    /// A shown object the file doesn't have, made of clipping paths and what they clip.
    pub(super) fn joined(&mut self, kind: NodeKind) -> Node {
        let n = Node::new(self.doc.alloc_id(), kind);
        if !n.children().into_iter().flatten().any(|c| c.visible && !self.joined_hidden.contains(&c.id)) {
            self.joined_hidden.insert(n.id);
        }
        n
    }

    /// The container that operator `what` ends.
    fn close_container(&mut self, what: &str) -> Result<Frame, String> {
        match what {
            "U" => self.close(what, |k| matches!(k, Kind::Group)),
            "*U" => self.close(what, |k| matches!(k, Kind::Compound)),
            "*W" => self.close(what, |k| matches!(k, Kind::Wrap)),
            _ => self.close(what, |k| matches!(k, Kind::Clip)),
        }
    }

    pub(super) fn end_container(&mut self, what: &str, hidden: bool) -> Result<(), String> {
        self.multi_mask_container_ends()?;
        let f = self.close_container(what)?;
        let Frame {
            kind,
            children: mut kids,
            gs,
            mut clips,
            mask_owner_left_out,
            hidden: opened_hidden,
            compound_members,
            mut unread,
            skipped,
            left_out,
            missing,
            pending_unread_fill,
            pending_unread_stroke,
            ..
        } = f;
        let counts = ((skipped, left_out), missing);
        if matches!(kind, Kind::Clip) {
            self.restore_colors(&gs, pending_unread_fill, pending_unread_stroke);
        }
        // Take out stand-ins before wraparound text assigns wrap options to its objects.
        let holds_lifted = self.holds_lifted_type(&kids, &clips);
        self.take_wraparound_looks(&mut kids, &mut clips)?;
        if holds_lifted && matches!(kind, Kind::Group | Kind::Clip) {
            self.note_lifted_wraps(&kids, &clips, !gs.hidden);
        }
        if matches!(kind, Kind::Wrap) && self.end_wraparound(&mut kids, &clips, (&mut unread, counts), &gs, opened_hidden || hidden)? {
            return Ok(());
        }
        if self.is_type_part(&kind, &kids, &clips) {
            if let Some(parent) = self.frames.last_mut() {
                parent.unread.extend(unread);
            }
            return self.add_parts(&kind, kids, &clips, opened_hidden || hidden);
        }
        let clips_out = self.take_out_wraparound_clips(&kind, &mut kids, &mut clips, &gs, opened_hidden || hidden)?;
        let has_clips = matches!(kind, Kind::Group) && !mask_owner_left_out && unread.is_empty() && !clips.is_empty();
        if has_clips && self.take_out_clips(&mut kids, &clips, &gs, opened_hidden || hidden, holds_lifted)? {
            return Ok(());
        }
        let is_look = self.take_compound_members(&kind, &mut kids, &mut clips);
        let type_shape = self.compound_type_shape(&kind, &mut kids, &mut clips, opened_hidden || hidden);
        // A legacy text slot used as the clipping text must be a direct child.
        if matches!(kind, Kind::Clip)
            && clips.is_empty()
            && let Some(last) = kids.last_mut()
            && self.legacy_slot_groups.remove(&last.id)
            && let NodeKind::Group { children, .. } = &last.kind
            && let [slot] = children.as_slice()
            && slot_of(slot.name.as_deref()).is_some()
            && !super::is_look_slot(slot.name.as_deref())
        {
            *last = self.legacy_clipping_slot(last, slot.as_ref().clone());
        }
        // A clipping group (`q` … `Q`) with no clipping path whose last object is type: that type is
        // its clipping path: a clipping mask of type made from the text document (`/AI11Text`)
        // has no `W`. The slot is filled later ([`clip_by_type`]).
        let type_clip = if matches!(kind, Kind::Clip) && clips.is_empty() { self.clipping_type(&mut kids)? } else { None };
        let type_alone = matches!(kind, Kind::Group) && matches!(kids.as_slice(), [n] if is_type_slot(n) || self.type_groups.contains(&n.id));
        // A compound path of clipping paths clips its clipping group.
        let clipping = matches!(kind, Kind::Compound) && !clips.is_empty();
        self.group_ended = !matches!(kind, Kind::Compound);
        let mut painted = None;
        let node = match kind {
            Kind::Compound if is_look => {
                let nested = self.look_type_paint(&mut kids, &clips)?;
                let (mut children, clip) = self.clip_first(kids, &clips, true, self.nesting() + 1)?;
                let at = usize::from(clip);
                children.splice(at..at, nested.into_iter().map(Arc::new));
                let mut look = self.new_node(NodeKind::Group { children, clip }, &gs);
                show_look_members(&mut look, &self.own_states, &self.joined_hidden);
                look
            }
            Kind::Compound => {
                let made;
                (made, painted) = self.compound_beside_type(kids, &clips, &gs, type_shape, opened_hidden || hidden)?;
                let Some(n) = made else {
                    if gs.hidden || !self.shown() {
                        self.hidden_unread.extend(unread);
                    } else {
                        self.unsupported.extend(unread);
                    }
                    return Ok(());
                };
                n
            }
            // A group with a clipping path (`q` … `Q`, or a `W` path in a group) is a clipping group.
            _ => self.clip_group(&kind, kids, &clips, &gs)?,
        };
        if clipping && let Some(f) = self.frames.last_mut() {
            f.clips.push(f.children.len());
        }
        if type_alone {
            self.type_groups.insert(node.id);
        }
        // They leave with the group when something else takes its place ([`remove_group`]).
        self.wrapped_masks.extend(clips_out.into_iter().map(|id| (id, node.id)));
        if compound_members {
            self.compound_groups.insert(node.id);
        }
        self.note_partly_read(&node, counts, type_clip);
        self.unread_in(&node, unread);
        self.add(node, opened_hidden || hidden)?;
        if let Some(p) = painted {
            self.clip_fills.insert(p.id);
            self.add(p, opened_hidden || hidden)?;
        }
        Ok(())
    }

    /// Count the object being read as [`Self::skipped`], unless it is hidden (`1 Xw`). One on `%_`
    /// lines counts: a group with a drawn look is on them itself, with all that shows in it.
    pub(super) fn skip(&mut self) {
        self.skip_if(!self.gs.hidden);
    }

    /// Count an object as [`Self::skipped`] if it is `visible` or in a compound path, which shows all
    /// its members ([`Self::compound`]). For one already read, `visible` is its own: `U` doesn't bring
    /// back the state before a group, so the state can be that of the group's last member.
    pub(super) fn skip_if(&mut self, visible: bool) {
        self.skipped += usize::from(visible || self.in_compound());
    }

    /// Count an object as [`Self::left_out`], if it is `visible` or in a compound path as in
    /// [`Self::skip_if`].
    pub(super) fn leave_out_if(&mut self, visible: bool) {
        self.left_out += usize::from(visible || self.in_compound());
    }

    /// Type used as a mask doesn't clip: a warning. It counts as [`Self::skipped`], hidden or not, since
    /// what it would clip shows whole. In the art of an opacity mask, only an enabled mask gives the warning.
    pub(super) fn type_unclipped(&mut self) {
        self.skipped += 1;
        self.warn_once_shown(MASK_NOT_CLIPPED);
    }

    /// Count the embedded image that nothing ended, if there is one, as [`Self::skipped`] and
    /// [`Self::left_out`], once and unless it is hidden. Called where a group or a mask's art opens or
    /// ends, or another image follows, so that it counts in the art it is in.
    pub(super) fn count_open_image(&mut self) {
        let Some(open) = self.raster.as_mut().filter(|r| r.unread() && !r.counted) else { return };
        open.counted = true;
        let (counts, copy) = (usize::from(!open.hidden), open.on_hidden_lines);
        self.skipped += counts;
        self.left_out += counts;
        if self.reads_copies(copy) {
            self.missing.objects += counts;
        }
    }

    /// Note the group `node` that ends in [`Self::partly_read`] when it is one, and what it lacks
    /// ([`Self::note_missing_in`]): [`Self::skipped`] and [`Self::left_out`], and [`Self::missing`], were
    /// `counts` and `missing` when it opened, and the type `type_clip` clips it once its slot is filled
    /// ([`Self::type_clips`]). What is in a hidden group doesn't count for the groups around it.
    fn note_partly_read(&mut self, node: &Node, (counts, missing): Counts, type_clip: Option<NodeId>) {
        if let Some(slot) = type_clip {
            self.type_clips.insert(node.id, slot);
        }
        self.count_open_image();
        // A placed file that nothing ended in the group is noted only later, and is in it too.
        let open = self.place.as_ref().map(|p| p.hidden);
        if let Some(hidden) = open {
            self.miss_object(hidden);
        }
        if self.skipped > counts.0 || open.is_some() || type_clip.is_some() {
            self.partly_read.insert(node.id);
        }
        if !node.visible && !self.in_compound() {
            (self.skipped, self.left_out) = counts;
        }
        self.note_missing_in(node.id, node.visible, missing);
    }

    /// Note in [`Self::missing_in`] what object `id` lacks: what [`Self::missing`] has counted since the object opened,
    /// when it was `before`. It doesn't count for the objects around one that is hidden (not `visible`).
    pub(super) fn note_missing_in(&mut self, id: NodeId, visible: bool, before: Missing) {
        let missing = self.missing.without(before);
        if missing.is_none() {
            return;
        }
        let counted = visible || self.in_compound();
        if !counted {
            self.missing = before;
        }
        self.missing_in.insert(id, MissingIn { missing, counted });
    }

    /// Are the objects here, on `%_` lines (`hidden`) or not, copies of what the file draws elsewhere? Those on such lines
    /// are, and so is what a dictionary holds, as the contents of an envelope. The art of an opacity mask isn't.
    pub(super) fn reads_copies(&self, hidden: bool) -> bool {
        (hidden || self.in_dictionary()) && !self.in_mask()
    }

    /// Count a copy ([`Self::reads_copies`]) that isn't read and has nothing in its place, in [`Self::missing`].
    pub(super) fn miss_object(&mut self, hidden: bool) {
        if self.reads_copies(hidden) {
            self.missing.objects += self.state_counts();
        }
    }

    /// Count something that isn't read, and whose state isn't known, as [`Self::skipped`] and, as a copy
    /// ([`Self::reads_copies`]), in [`Self::missing`].
    pub(super) fn skip_whatever_shows(&mut self, hidden: bool) {
        self.skipped += 1;
        self.missing.objects += usize::from(self.reads_copies(hidden));
    }

    /// [`Self::miss_object`], with the style marker that can follow the object its own, not that of the object
    /// before it ([`Self::ends_unread_copy`]).
    pub(super) fn leave_out_copy(&mut self, hidden: bool) {
        self.miss_object(hidden);
        self.after_unread_object |= self.reads_copies(hidden);
    }

    /// The object just read, when it is a copy ([`Self::reads_copies`]), has a fill or stroke whose pattern isn't read.
    pub(super) fn miss_pattern(&mut self, hidden: bool) {
        self.miss_paints(hidden, true, false);
    }

    /// The object just read, when it is a copy ([`Self::reads_copies`]), has a fill or stroke whose pattern isn't read
    /// (`pattern`) or whose gradient the file doesn't define (`gradient`).
    pub(super) fn miss_paints(&mut self, hidden: bool, pattern: bool, gradient: bool) {
        if !(pattern || gradient) || !self.reads_copies(hidden) {
            return;
        }
        let Some((id, visible)) = self.last_object().map(|n| (n.id, n.visible)) else { return };
        let counted = visible || self.in_compound();
        self.missing.patterns += usize::from(counted && pattern);
        self.missing.gradients += usize::from(counted && gradient);
        let of = self.missing_in.entry(id).or_insert(MissingIn { missing: Missing::default(), counted });
        of.missing.patterns += usize::from(pattern);
        of.missing.gradients += usize::from(gradient);
    }

    /// 1 for an object that shows with what it is in, as the state says ([`Self::skip`]), else 0.
    fn state_counts(&self) -> usize {
        usize::from(!self.gs.hidden || self.in_compound())
    }

    /// Is the style marker just read, on `%_` lines too or not (`hidden`), that of an object that isn't read
    /// ([`Self::leave_out_copy`])? Where it names a style (`styled`) and the object's drawn look is there, that stays,
    /// and what the two are in doesn't lack the object.
    pub(super) fn ends_unread_copy(&mut self, styled: bool, hidden: bool) -> bool {
        if !self.after_unread_object {
            return false;
        }
        let look = self.frames.last().and_then(|f| f.children.last());
        if styled && look.is_some_and(|look| self.can_be_look(look, hidden)) {
            self.missing = self.missing.without(Missing { objects: self.state_counts(), ..Missing::default() });
        }
        true
    }

    /// What object `id` lacks no longer counts for what it is in: the object goes, or its style gives that back.
    pub(super) fn uncount_missing(&mut self, id: NodeId) {
        if let Some(lacks) = self.missing_in.get_mut(&id).filter(|lacks| lacks.counted) {
            lacks.counted = false;
            self.missing = self.missing.without(lacks.missing);
        }
    }

    /// Object `id`, on `%_` lines, goes or stays hidden, and its drawn art shows: that has what the object lacks, and the
    /// page's art doesn't take the object's place.
    pub(super) fn leave_to_drawn_art(&mut self, id: NodeId) {
        self.uncount_missing(id);
        self.hidden_unread.extend(self.unread.take_off(id));
    }

    /// An image past the limits is on `%_` lines, with the box `boxed` in its place where it shows: the box is the image's
    /// copy, which goes where its drawn look, or that of an object around it, is there ([`Self::style_marker`]).
    pub(super) fn note_large_copy(&mut self, boxed: Option<NodeId>) {
        let Some(id) = boxed else { return self.leave_out_copy(true) };
        let missing = Missing { objects: 1, ..Missing::default() };
        self.hidden_ids.insert(id);
        self.missing.objects += missing.objects;
        self.missing_in.insert(id, MissingIn { missing, counted: true });
    }

    /// Keep the kinds `unread` that weren't read in the container that `node` stands for with it, or as hidden ones where
    /// it doesn't show.
    fn unread_in(&mut self, node: &Node, unread: Vec<String>) {
        if unread.is_empty() {
            return;
        }
        if !node.visible || !self.shown() {
            self.hidden_unread.extend(unread);
        } else {
            self.unread.push(node.id, unread);
        }
    }

    /// Do `kids`, the objects of a group (`u` … `U`) that ends, all of them clipping paths, clip what is around the group?
    /// They do in a clipping group and in a compound path, also through other groups. In wraparound text, type clips around a
    /// visible group too.
    fn clips_go_out(&self, kids: &[Node], gs: &GState) -> bool {
        let around = self.frames.iter().rev().find(|f| !matches!(f.kind, Kind::Group) && !is_legacy_text(f));
        around.is_some_and(|f| matches!(f.kind, Kind::Clip))
            || self.in_compound()
            || (!gs.hidden && self.in_wraparound_groups() && kids.iter().all(holds_type))
    }

    /// A group holding only clipping paths (`q … u <path> W n U … Q`), `kids` at `clips`, doesn't clip on its own: `u`/`U`
    /// don't save the graphics state as `q`/`Q` do, so its paths clip the clipping group around it, as the file's PDF part
    /// draws it. In a compound path (`*u u <path> W n … U *U`, possibly nested in other groups) they are the compound path's
    /// subpaths, as its other grouped paths are: the compound clipping path, their union. The fills read apart from compound
    /// paths among them go there with them. Returns whether `kids` went out; `holds_lifted`: type that went out of wraparound
    /// text is among them, which can stay ([`Self::lifted_type_stays`]).
    fn take_out_clips(&mut self, kids: &mut Vec<Node>, clips: &[usize], gs: &GState, hidden: bool, holds_lifted: bool) -> Result<bool, String> {
        let fills = self.count_clip_fills(kids);
        if clips.len() + fills != kids.len() || !self.clips_go_out(kids, gs) || (holds_lifted && self.lifted_type_stays(kids, gs)) {
            return Ok(false);
        }
        // The lifted paths stay below any wraparound type in the parent.
        if let Some(parent) = self.frames.last_mut() {
            parent.wraps.forget_from(parent.children.len());
        }
        let kids = std::mem::take(kids);
        if self.in_wraparound_groups() || (holds_lifted && !self.in_compound()) {
            self.add_group_clips(kids, clips, gs, hidden)?;
            return Ok(true);
        }
        self.add_parts(&Kind::Group, kids, clips, hidden)?;
        if let Some(parts) = self.frames.last_mut().and_then(|f| f.parts.as_mut()) {
            parts.only_paths = fills == 0;
        }
        Ok(true)
    }

    /// Are any of `kids`, at `clips`, type masks that went out of wraparound text ([`Self::end_wraparound`])?
    fn holds_lifted_type(&self, kids: &[Node], clips: &[usize]) -> bool {
        !self.wrapped_masks.is_empty() && clips.iter().any(|&i| kids.get(i).is_some_and(|n| self.wrapped_masks.contains_key(&n.id)))
    }

    /// Does lifted type among `kids`, the clipping paths of a group that ended, stay in that group? It does in a hidden
    /// group, and area type does, with a warning, after wrap objects in the container around the group. In wraparound text
    /// the end of that text decides.
    fn lifted_type_stays(&mut self, kids: &[Node], gs: &GState) -> bool {
        if gs.hidden {
            return true;
        }
        let after_wraps = self.frames.last().is_some_and(|f| f.wraps.any_below(f.children.len()));
        let stays = !self.in_wraparound_groups() && after_wraps && kids.iter().any(holds_area_type);
        if stays {
            self.type_unclipped();
        }
        stays
    }

    /// Area type below a visible container flows around lifted type with wrap options from its stand-in.
    fn note_lifted_wraps(&mut self, kids: &[Node], clips: &[usize], visible: bool) {
        if visible
            && clips.iter().any(|&i| kids.get(i).is_some_and(holds_wrap_object))
            && let Some(parent) = self.frames.last_mut()
        {
            parent.wraps.note(parent.children.len());
        }
    }

    /// Is the open container a clipping group (`q` … `Q`), looking past groups, wraparound text and legacy text?
    pub(super) fn in_clipping_group(&self) -> bool {
        let around = self.frames.iter().rev().find(|f| !matches!(f.kind, Kind::Group | Kind::Wrap) && !is_legacy_text(f));
        around.is_some_and(|f| matches!(f.kind, Kind::Clip))
    }

    /// The copies of clipping paths that wraparound text left in a group (`u` … `U`) that ends ([`Self::end_wraparound`]) go
    /// to its parent, below the group, as they clip until the `Q` around it. `kids`: the group's objects, with the clipping
    /// paths at `clips`. The copies stay in a hidden group, as do those after a clipping path of the group's own that paints,
    /// as they don't clip that paint. Returns the ids of those that went out.
    fn take_out_wraparound_clips(
        &mut self,
        kind: &Kind,
        kids: &mut Vec<Node>,
        clips: &mut Vec<usize>,
        gs: &GState,
        hidden: bool,
    ) -> Result<Vec<NodeId>, String> {
        if self.wrap_clips.is_empty() || !matches!(kind, Kind::Group) || gs.hidden || !self.in_clipping_group() {
            return Ok(vec![]);
        }
        let clip_indices: HashSet<usize> = clips.iter().copied().collect();
        // The first clipping path of the group that paints, or the paint beside it. A hidden one paints nothing.
        let paints_here = |(i, n): (usize, &Node)| {
            // A copy paints nothing, also when the parts of a compound path in it have paint.
            let clip = clip_indices.contains(&i) && !self.wrap_clips.contains(&n.id) && (paints(n) || is_painted(n));
            n.visible && (clip || self.clip_fills.contains(&n.id) || self.type_paints.contains_key(&n.id))
        };
        let end = kids.iter().enumerate().position(paints_here).unwrap_or(kids.len());
        if !kids.iter().take(end).any(|n| self.wrap_clips.contains(&n.id)) {
            return Ok(vec![]);
        }
        clips.clear();
        let mut out = vec![];
        for (i, n) in std::mem::take(kids).into_iter().enumerate() {
            if i < end && self.wrap_clips.contains(&n.id) {
                out.push(n);
                continue;
            }
            if clip_indices.contains(&i) {
                clips.push(kids.len());
            }
            kids.push(n);
        }
        if let Some(parent) = self.frames.last_mut() {
            let at = parent.children.len();
            parent.wraps.insert(at, out.len());
            parent.clips.extend(at..at + out.len());
        }
        let ids = out.iter().map(|n| n.id).collect();
        // `add` counts them again.
        self.nodes = self.nodes.saturating_sub(out.len());
        for mut n in out {
            n.locked |= gs.locked;
            self.add(n, hidden)?;
        }
        Ok(ids)
    }

    /// Is the open container wraparound text, looking past groups?
    fn in_wraparound_groups(&self) -> bool {
        self.frames.iter().rev().find(|f| !matches!(f.kind, Kind::Group)).is_some_and(|f| matches!(f.kind, Kind::Wrap))
    }

    /// Add `kids`, the clipping paths (at `clips`) of a group in wraparound text, or with type that went out of it, and the
    /// fills read apart from them, to the group's parent. An empty group takes the look that follows `U` for the type.
    fn add_group_clips(&mut self, kids: Vec<Node>, clips: &[usize], gs: &GState, hidden: bool) -> Result<(), String> {
        let clips: HashSet<usize> = clips.iter().copied().collect();
        let group = self.new_node(NodeKind::Group { children: Vec::new(), clip: false }, gs);
        for (i, mut kid) in kids.into_iter().enumerate() {
            if holds_type(&kid) {
                kid.locked |= gs.locked;
                self.wrapped_masks.insert(kid.id, group.id);
            }
            if clips.contains(&i)
                && let Some(parent) = self.frames.last_mut()
            {
                parent.clips.push(parent.children.len());
            }
            self.add(kid, hidden)?;
        }
        self.group_ended = true;
        self.add(group, hidden)
    }

    /// The group of `kids`, the objects of a group of `kind` that ends ([`Self::clip_first`]). The clipping paths (at `clips`)
    /// and the fills among them first get the opacity masks of the groups they were in ([`Self::take_out_clips`]), but in a
    /// group (`u`) in a compound path, whose end decides about them. A clipping group in a compound path that holds several
    /// clipping paths and nothing they clip is noted in [`Reader::clip_stacks`]. An error past the limit of objects.
    fn clip_group(&mut self, kind: &Kind, mut kids: Vec<Node>, clips: &[usize], gs: &GState) -> Result<Node, String> {
        let is_clip = matches!(kind, Kind::Clip);
        if !self.masked_parts.is_empty() && (is_clip || (matches!(kind, Kind::Group) && !self.in_compound())) {
            self.mask_type_parts(&mut kids, Some(clips))?;
        }
        let is_stack = is_clip && clips.len() > 1 && self.in_compound() && clips.len() + self.count_clip_fills(&kids) == kids.len();
        let masks = if is_clip { self.stack_masks(&mut kids, is_stack) } else { vec![] };
        let (children, clip) = self.clip_first(kids, clips, false, self.nesting() + 1)?;
        let mut n = self.new_node(NodeKind::Group { children, clip }, gs);
        for mask in &masks {
            if !self.add_mask_to_whole(&mut n, mask, true)? {
                self.paths_lose_mask();
            }
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|_| !masks.is_empty()) {
            self.whole_masks.insert(n.id, mask.clone());
        }
        if is_stack && clip {
            self.clip_stacks.insert(n.id);
        }
        Ok(n)
    }

    /// The opacity masks of the groups in a clipping group that ends which held all of `kids`, its objects, from the innermost
    /// out: the clipping group can have them. The last path of each such group has its own mask again. Only for several
    /// clipping paths alone in a compound path (`is_stack`). Otherwise, and in a symbol where the mask holds type, the path
    /// keeps the group's. A warning where a group of some of the paths that paint loses its mask.
    fn stack_masks(&mut self, kids: &mut [Node], is_stack: bool) -> Vec<OpacityMask> {
        let (mut whole, mut lost) = (vec![], false);
        if self.paths_masks.is_empty() {
            return whole;
        }
        let all = kids.len();
        for k in kids.iter_mut() {
            let Some(noted) = self.paths_masks.remove(&k.id) else { continue };
            if !is_stack || (self.symbol.is_some() && mask_has_look_slot(k)) {
                continue;
            }
            k.extras_mut().mask = noted.own;
            for (count, mask) in noted.masks {
                if count == all {
                    whole.push(mask);
                } else {
                    lost = true;
                }
            }
        }
        if lost && kids.iter().any(paints) {
            self.paths_lose_mask();
        }
        whole
    }

    /// Give each clipping group of [`Reader::clip_stacks`] in `n`, a member of a compound path that ends, itself or in plain
    /// groups, one clipping path in place of the several that clip one after another ([`Self::joined_stack`]). One where that
    /// can't be stays as it is, with a warning. Returns whether any fill reaches outside its stack's shared area.
    fn join_clip_stacks(&mut self, n: &mut Node) -> bool {
        if self.clip_stacks.is_empty() {
            return false;
        }
        if self.clip_stacks.remove(&n.id) {
            match self.joined_stack(n) {
                Some((children, reaches_out)) => {
                    n.kind = NodeKind::Group { children, clip: true };
                    return reaches_out;
                }
                None => self.warn_once_shown(GROUP_CLIPS_NOT_JOINED),
            }
        } else if let NodeKind::Group { children, clip: false } = &mut n.kind {
            let mut reaches_out = false;
            for c in children {
                reaches_out |= self.join_clip_stacks(Arc::make_mut(c));
            }
            return reaches_out;
        }
        false
    }

    /// The objects of `group`, a clipping group of several clipping paths alone that nest as [`Self::clip_first`] nests them:
    /// a clipping path of the area they all cover, which paints nothing, and the fill of each, cut to the paths before it. A
    /// flag indicates whether a fill reaches outside the shared area. `None` for paint other than the clipping paths' fills,
    /// for a fill past the first that isn't a solid color, for other effects and shapes than [`clip_outline`] takes, and past
    /// the limits of work and objects.
    fn joined_stack(&mut self, group: &Node) -> Option<(Vec<Arc<Node>>, bool)> {
        let (mut levels, mut inside) = (vec![], group.children());
        while let Some(children) = inside {
            let (path, rest) = children.split_first()?;
            let next = rest.split_last().filter(|(n, _)| matches!(n.kind, NodeKind::Group { clip: true, .. }) && !self.clip_fills.contains(&n.id));
            levels.push((path, next.map_or(rest, |(_, fills)| fills)));
            inside = next.and_then(|(n, _)| n.children());
        }
        let has_solid_fills = |n: &Node| {
            n.appearance.items.iter().all(|i| matches!(i, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Solid { .. }) && f.effects.is_empty()))
        };
        // A geometry effect of a fill moves or reshapes the area that its path clips to.
        let keeps_outline = |n: &Node| !n.appearance.items.iter().any(|i| vectorcraft_effects::has_geometry(i.effects()));
        let mut read = self.nodes;
        for (i, (path, fills)) in levels.iter().enumerate() {
            let fits = path.appearance.items.iter().all(is_fill)
                && keeps_outline(path)
                && fills.iter().all(|f| keeps_outline(f))
                && fills.iter().all(|f| self.clip_fills.contains(&f.id))
                && (i == 0 || (has_solid_fills(path) && fills.iter().all(|f| has_solid_fills(f))))
                && !self.type_paints.contains_key(&path.id);
            if !fits {
                return None;
            }
            if path.appearance.items.iter().any(is_fill) {
                read = read.saturating_add(self.detached_fill_weight(path));
            }
        }
        self.node_room.check(read).ok()?;
        let mut pairs_left = MAX_CLIP_PAIRS;
        let mut boolean = |reader: &mut Self, op, a: &(PathData, FillRule), b: &(PathData, FillRule)| {
            let points = a.0.anchor_count().saturating_add(b.0.anchor_count());
            reader.spend_type_cut(points.saturating_mul(points)).then(|| clip_areas(op, a, b, &mut pairs_left)).flatten()
        };
        let mut area: Option<(PathData, FillRule)> = None;
        let mut outlines = Vec::with_capacity(levels.len());
        for (path, fills) in &levels {
            let outline = clip_outline(path)?;
            let own = path.appearance.items.iter().any(is_fill).then(|| outline.clone());
            // The path's own fill is under those read apart from it.
            let fills = own.map(Some).into_iter().chain(fills.iter().map(|f| clip_outline(f)));
            let clipped = fills.map(|fill| {
                let fill = fill?;
                match &area {
                    Some(around) => Some((boolean(self, craft_pathops::BoolOp::Intersect, around, &fill)?, FillRule::NonZero)),
                    None => Some(fill),
                }
            });
            outlines.push(clipped.collect::<Option<Vec<_>>>()?);
            area = Some(match &area {
                Some(around) => (boolean(self, craft_pathops::BoolOp::Intersect, around, &outline)?, FillRule::NonZero),
                None => outline,
            });
        }
        let area = area?;
        let is_cut = |path: PathData| {
            let mut bounds = path.subpaths.into_iter().filter_map(|subpath| PathData::new(vec![subpath]).bounds());
            bounds.any(|b| b.width() > 0.01 && b.height() > 0.01)
        };
        let reaches_out = outlines
            .iter()
            .flatten()
            .filter(|(path, _)| !path.subpaths.is_empty())
            .any(|fill| boolean(self, craft_pathops::BoolOp::Difference, fill, &area).is_none_or(is_cut));
        let children = self.joined_stack_children(levels, outlines, area)?;
        Some((children, reaches_out))
    }

    /// Detach the fills and apply the computed outlines, for each level that of its path's own fill first. The object
    /// budget covers every detached fill.
    fn joined_stack_children(
        &mut self,
        levels: Vec<(&Arc<Node>, &[Arc<Node>])>,
        outlines: Vec<Vec<(PathData, FillRule)>>,
        area: (PathData, FillRule),
    ) -> Option<Vec<Arc<Node>>> {
        let (mut out, mut first) = (vec![], None);
        for (i, ((path, fills), outlines)) in levels.into_iter().zip(outlines).enumerate() {
            let mut path = Node::clone(path);
            let mut outlines = outlines.into_iter();
            // The fill of a compound path whose paths are all read apart has an outline too, and no object of its own.
            let own_outline = if path.appearance.items.iter().any(is_fill) { outlines.next() } else { None };
            let own = self.fill_apart(&mut path).ok()?.zip(own_outline);
            for (mut fill, (path, rule)) in own.into_iter().chain(fills.iter().map(|f| Node::clone(f)).zip(outlines)) {
                if i > 0 {
                    if path.subpaths.is_empty() {
                        continue;
                    }
                    fill.kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
                }
                self.clip_fills.insert(fill.id);
                out.push(Arc::new(fill));
            }
            first.get_or_insert(path);
        }
        let mut clip = first?;
        let (path, rule) = area;
        clip.kind = NodeKind::Path { path, rule, live: None, clipping: true, guide: false };
        out.insert(0, Arc::new(clip));
        Some(out)
    }

    /// Replace the groups with clipping paths among `kids`, the members of a compound path that ends (`kind`), with their
    /// members ([`Self::with_grouped_clips`]). Returns true, with nothing done, for a compound path holding a group (its
    /// drawn look): it is that look, its paths paint apart. Some files mark every group so, the plain one holding the
    /// subpaths too (#980): one paint for all its paths keeps it one compound path, its holes cut.
    fn take_compound_members(&mut self, kind: &Kind, kids: &mut Vec<Node>, clips: &mut Vec<usize>) -> bool {
        if !matches!(kind, Kind::Compound) {
            return false;
        }
        let is_look = kids.iter().any(|k| self.looks.contains(&k.id) && paints_apart(k));
        if !is_look {
            let mut reaches_out = false;
            for k in kids.iter_mut() {
                reaches_out |= self.join_clip_stacks(k);
            }
            (*kids, *clips) = self.with_grouped_clips(std::mem::take(kids), std::mem::take(clips));
            if reaches_out && !clips.is_empty() {
                self.warn_once_shown(GROUP_FILLS_CUT);
            }
        }
        is_look
    }

    /// Is `n`, a member of a compound path that ends, a clipping group of one path or compound path that clips nothing but the
    /// fills read apart from it, or a plain group that holds such a group at any depth? Not one that holds something unread.
    /// Nor, with a warning, a group of several objects with an effect that reshapes them together: each object would have the
    /// effect around its own center.
    fn holds_grouped_clip(&mut self, n: &Node) -> bool {
        let holds = match &n.kind {
            NodeKind::Group { children, clip: true } => {
                let Some((clip, clipped)) = children.split_first() else { return false };
                matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                    && clipped.iter().all(|c| self.clip_fills.contains(&c.id))
                    && !self.unread.any_in(n)
            }
            NodeKind::Group { children, clip: false } => {
                !super::is_look_slot(n.name.as_deref()) && children.iter().any(|c| self.holds_grouped_clip(c)) && !self.unread.any_in(n)
            }
            _ => false,
        };
        if holds && n.appearance.effects.iter().any(reshapes_around_bounds) && ungrouped_count(n) > 1 {
            self.warn_once_shown(GROUP_NOT_CLIPPED);
            return false;
        }
        holds
    }

    /// `kids`, the members of a compound path that ends, with the clipping paths at `clips`, where the members of the groups
    /// that [`Self::holds_grouped_clip`] finds take the groups' place. A path in such a clipping group is a subpath of the
    /// compound path. It clips with the others in a clipping group. Elsewhere `Q` ends what it clips, so it doesn't make a
    /// compound path of other paths a clipping path.
    fn with_grouped_clips(&mut self, mut kids: Vec<Node>, clips: Vec<usize>) -> (Vec<Node>, Vec<usize>) {
        let mut around = self.frames.iter().rev().filter(|f| !matches!(f.kind, Kind::Group | Kind::Compound) && !is_legacy_text(f));
        let clipping = !clips.is_empty() || around.next().is_some_and(|f| matches!(f.kind, Kind::Clip));
        if clipping && !self.cleared_group_clips.is_empty() {
            for k in &mut kids {
                restore_group_clips(k, &mut self.cleared_group_clips);
            }
        }
        if !kids.iter().any(|k| self.holds_grouped_clip(k)) {
            return (kids, clips);
        }
        self.note_ungrouped(&kids);
        let clips: HashSet<usize> = clips.into_iter().collect();
        let (mut out, mut out_clips) = (Vec::with_capacity(kids.len()), vec![]);
        let mut starts = Vec::with_capacity(kids.len());
        for (i, k) in kids.into_iter().enumerate() {
            starts.push(out.len());
            let id = k.id;
            if clips.contains(&i) {
                out_clips.push(out.len());
                out.push(k);
            } else {
                self.take_grouped_clips(k, clipping, &mut out, &mut out_clips);
            }
            self.remap_grouped_masks(id, &starts, &out);
        }
        (out, out_clips)
    }

    /// Move `k`, a member of a compound path that ends, to `out`, or its members where [`Self::holds_grouped_clip`] holds for
    /// it, with its transparency, effects, perspective plane and state. Its opacity mask is kept for them
    /// ([`Reader::masked_parts`]). The places of the paths of clipping groups go to `clips` when the compound path is
    /// `clipping`. Each copy of an effect counts toward the objects read. Past their limit `k` stays whole, with a warning.
    fn take_grouped_clips(&mut self, mut k: Node, clipping: bool, out: &mut Vec<Node>, clips: &mut Vec<usize>) {
        if !self.holds_grouped_clip(&k) {
            out.push(k);
            return;
        }
        let copied = k.appearance.effects.len();
        if copied > 0 {
            let read = self.nodes.saturating_add(copied.saturating_mul(ungrouped_count(&k)));
            if self.node_room.check(read).is_err() {
                self.warn_once_shown(GROUP_EFFECTS_NOT_COPIED);
                out.push(k);
                return;
            }
            self.nodes = read;
        }
        let start = out.len();
        let clips_group = matches!(k.kind, NodeKind::Group { clip: true, .. });
        self.forget_grouped_looks(&k, false);
        let foreign = self.foreign_groups.get(&k.id).filter(|_| clips_group).cloned();
        let children = k.children_mut().map(std::mem::take).unwrap_or_default();
        let mut starts = Vec::with_capacity(if clips_group { 0 } else { children.len() });
        for (i, c) in children.into_iter().enumerate() {
            let mut c = Arc::unwrap_or_clone(c);
            if !clips_group {
                starts.push(out.len());
                let id = c.id;
                self.take_grouped_clips(c, clipping, out, clips);
                self.remap_grouped_masks(id, &starts, out);
                continue;
            }
            if i == 0 && clipping {
                clips.push(out.len());
            } else if i == 0 {
                self.clear_group_clip(&mut c);
                for path in c.children_mut().into_iter().flatten() {
                    self.clear_group_clip(Arc::make_mut(path));
                }
            }
            if let Some(Foreign::Whole(colors) | Foreign::Members(colors)) = &foreign {
                self.foreign_groups.insert(c.id, Foreign::Whole(colors.clone()));
            }
            out.push(c);
        }
        self.masked_looks.remove(&k.id);
        self.part_looks.remove(&k.id);
        if self.symbol.is_some() && mask_has_look_slot(&k) {
            self.left_out_of_symbol();
        }
        let on_hidden_lines = self.is_copy(&k);
        let parts = out.get_mut(start..).unwrap_or_default();
        self.pass_look(&k, parts);
        if self.drawn_parts.remove(&k.id) {
            self.drawn_parts.extend(parts.iter().map(|n| n.id));
        }
        if on_hidden_lines {
            self.hidden_ids.extend(parts.iter().map(|n| n.id));
        }
        if let Some(mask) = k.extras().mask.as_ref().filter(|m| !m.disabled)
            && let Some(last) = parts.last()
        {
            self.masked_parts.entry(last.id).or_default().push((parts.len(), (**mask).clone()));
        }
    }

    /// Give `parts`, the members of `group` that take its place in a compound path, its transparency, effects, perspective
    /// plane and state, over their own.
    fn pass_look(&mut self, group: &Node, parts: &mut [Node]) {
        self.pass_effects(&group.appearance.effects, parts);
        for n in parts {
            take_transparency(n, look_of(group));
            n.visible &= group.visible;
            n.locked |= group.locked;
            if let Some(plane) = group.extras().perspective.as_ref().filter(|_| !is_type(n)) {
                n.extras_mut().perspective = Some(plane.clone());
            }
        }
    }

    /// Add `effects`, those of a group that goes, after those of each of `parts`, its members. The drawn look kept for a part
    /// other than type doesn't show them, so it is dropped.
    fn pass_effects(&mut self, effects: &[Effect], parts: &mut [Node]) {
        add_effects(parts, effects);
        if !effects.is_empty() {
            for n in parts.iter().filter(|n| !is_type(n)) {
                self.masked_looks.remove(&n.id);
                self.part_looks.remove(&n.id);
            }
        }
    }

    /// Count the copies of the effects of `group` for `parts` members toward the objects read, and warn where an effect that
    /// reshapes the group as a whole reshapes each of several parts on its own. Past the limit of objects the effects are
    /// taken off the group, with a warning.
    fn count_passed_effects(&mut self, group: &mut Node, parts: usize) {
        if !self.count_effect_copies(&group.appearance.effects, parts) {
            group.appearance.effects.clear();
        }
    }

    /// Count the effects copied to each part, with a warning if they exceed the limit.
    fn count_effect_copies(&mut self, effects: &[Effect], parts: usize) -> bool {
        if effects.is_empty() || parts == 0 {
            return true;
        }
        let read = self.nodes.saturating_add(effects.len().saturating_mul(parts));
        if self.node_room.check(read).is_err() {
            self.warn_once_shown(PATH_EFFECTS_LEFT_OUT);
            return false;
        }
        self.nodes = read;
        if parts > 1 && effects.iter().any(|e| e.visible && reshapes_around_bounds(e)) {
            self.warn_once_shown(NESTED_PATHS_RESHAPED_APART);
        }
        true
    }

    /// `kids`, the members of a compound path that ends, with the members of each plain group among them in the group's place,
    /// at any depth, with its look ([`Self::pass_look`]). The effects of a group that holds all the members are those of the
    /// whole compound path, and are returned. Plain groups beside it that hold nothing don't count.
    fn ungrouped_members(&mut self, mut kids: Vec<Node>) -> (Vec<Node>, Vec<Effect>) {
        let (mut around, mut effects) = (vec![], vec![]);
        kids.retain(|k| !holds_nothing(k));
        while matches!(kids.as_slice(), [only] if matches!(only.kind, NodeKind::Group { clip: false, .. }))
            && let Some(mut group) = kids.pop()
        {
            kids = taken_children(&mut group);
            kids.retain(|k| !holds_nothing(k));
            if !group.appearance.effects.is_empty() {
                effects.splice(0..0, std::mem::take(&mut group.appearance.effects));
            }
            around.push(group);
        }
        let mut out = Vec::with_capacity(kids.len());
        for k in kids {
            self.ungroup_into(k, &mut out);
        }
        for group in around.iter().rev() {
            self.pass_look(group, &mut out);
        }
        (out, effects)
    }

    /// Add `k`, one of several members of a compound path that ends, to `out`, or its members where it is a plain group
    /// ([`Self::ungrouped_members`]). Of its effects those that reshape paths go to its members. The compound path's own
    /// appearance would have the others, such as a shadow, on all its paths, so they are left out, with a warning.
    fn ungroup_into(&mut self, mut k: Node, out: &mut Vec<Node>) {
        if !matches!(k.kind, NodeKind::Group { clip: false, .. }) {
            out.push(k);
            return;
        }
        if k.appearance.effects.iter().any(|e| e.visible && !is_geometry(e)) {
            self.warn_once_shown(PATH_EFFECTS_LEFT_OUT);
        }
        if !k.appearance.effects.is_empty() {
            k.appearance.effects.retain(is_geometry);
        }
        let start = out.len();
        for c in taken_children(&mut k) {
            self.ungroup_into(c, out);
        }
        let parts = out.get_mut(start..).unwrap_or_default();
        self.count_passed_effects(&mut k, parts.len());
        self.pass_look(&k, parts);
    }

    /// Give the members of each plain group in `n`, itself included, that holds both type and paths its effects and
    /// perspective plane, before [`take_type`] takes it apart. `beside_paths`: the compound path has other paths than those in
    /// `n`, so these get only the effects that reshape paths ([`Self::ungroup_into`]).
    fn pass_effects_of_mixed(&mut self, n: &mut Node, beside_paths: bool) {
        if !matches!(n.kind, NodeKind::Group { clip: false, .. }) || !matches!(members_drawn(n), (1.., 1..)) {
            return;
        }
        let parts = n.children().map_or(0, |c| c.len());
        self.count_passed_effects(n, parts);
        let effects = std::mem::take(&mut n.appearance.effects);
        let reshaping: Vec<Effect> = effects.iter().filter(|e| is_geometry(e)).cloned().collect();
        let plane = n.extras().perspective.clone();
        let mut children = taken_children(n);
        let paths = children.iter().filter(|c| members_drawn(c).1 > 0).count();
        for c in &mut children {
            let (types, others) = members_drawn(c);
            if plane.is_some() && others > 0 {
                c.extras_mut().perspective = plane.clone();
            }
            let passed = self.effects_for_mixed_child(c, beside_paths, (types, others), &effects, &reshaping);
            self.pass_effects(passed, std::slice::from_mut(c));
            self.pass_effects_of_mixed(c, beside_paths || paths > 1);
        }
        if let Some(to) = n.children_mut() {
            *to = children.into_iter().map(Arc::new).collect();
        }
    }

    /// Pass effects that leave geometry alone directly to the paths of a plain group when it shares all the effects.
    fn effects_for_mixed_child<'b>(
        &mut self,
        child: &mut Node,
        beside_paths: bool,
        (types, others): (usize, usize),
        effects: &'b [Effect],
        reshaping: &'b [Effect],
    ) -> &'b [Effect] {
        if types > 0 || others == 0 || effects.len() == reshaping.len() {
            return effects;
        }
        if beside_paths {
            if effects.iter().any(|e| e.visible && !is_geometry(e)) {
                self.warn_once_shown(PATH_EFFECTS_LEFT_OUT);
            }
            return reshaping;
        }
        if matches!(child.kind, NodeKind::Group { clip: false, .. }) && only_paths(child) {
            let local: Vec<_> = effects.iter().filter(|e| !is_geometry(e)).cloned().collect();
            // The count for the group's immediate children includes one copy for this group.
            if self.count_effect_copies(&local, others - 1) {
                self.pass_effects_to_paths(child, &local);
            }
            return reshaping;
        }
        effects
    }

    /// Add effects to each path or compound path, through any plain groups.
    fn pass_effects_to_paths(&mut self, n: &mut Node, effects: &[Effect]) {
        if let NodeKind::Group { children, clip: false } = &mut n.kind {
            for child in children {
                self.pass_effects_to_paths(Arc::make_mut(child), effects);
            }
        } else {
            self.pass_effects(effects, std::slice::from_mut(n));
        }
    }

    /// Make `path` one that doesn't clip, until a compound path around it that clips takes it ([`restore_group_clips`]).
    fn clear_group_clip(&mut self, path: &mut Node) {
        if path.is_clipping_path() {
            self.cleared_group_clips.insert(path.id);
            path.set_clipping_path(false);
        }
    }

    /// Move masks ending at `id` to its last replacement, using the start of each original sibling in `out` to resize the ranges.
    fn remap_grouped_masks(&mut self, id: NodeId, starts: &[usize], out: &[Node]) {
        let Some(mut masks) = self.masked_parts.remove(&id) else { return };
        let Some(last) = out.last() else { return };
        for (count, _) in &mut masks {
            let first = starts.len().saturating_sub(*count);
            *count = starts.get(first).map_or(0, |&start| out.len() - start);
        }
        self.masked_parts.entry(last.id).or_default().append(&mut masks);
    }

    /// Wraparound text ends (`*W`, §15.4.2 of the version 7 specification), with the objects `kids` and the clipping paths
    /// among them at `clips`. Every object in it other than type and guides is a wrap object, before the text or after it,
    /// with no offset (the format gives none) unless its dictionary gives its options. One before the text is below it, so
    /// the text flows around it only once it moves above.
    ///
    /// Type used as a mask (§5.7) clips what is around visible wraparound text. It goes before the group of the other
    /// objects, as the lowest object of the container around it, so the type flows around all the objects of the group.
    /// A hidden group keeps its masks and they clip its own objects. Area type after earlier wrap objects in the same
    /// container also clips its own group, with a warning. So does type right in the art of a symbol, a pattern or a
    /// brush, or anywhere in the kept art of legacy text.
    ///
    /// A `W` path clips until the `Q` of the clipping group around it (§5.6.2), so visible wraparound text in a clipping
    /// group, also through groups and other wraparound text, leaves copies of its clipping paths in the container around
    /// it ([`Self::clips_out_of_wraparound`]). Those in a group go on to its parent
    /// ([`Self::take_out_wraparound_clips`]). The paths themselves stay in the text's group with what they paint, under the
    /// group's transparency. The copies clip that group too, so a path's stroke loses what is outside the path, and its fill
    /// what is outside a later path, with a warning. A hidden path in that text clips too, as one right in the clipping
    /// group does.
    /// Returns true when the type or such copies go out and the group of other objects is added with the unread kinds in
    /// `unread`, noted as partly read since `counts` ([`Self::note_partly_read`]).
    fn end_wraparound(
        &mut self,
        kids: &mut Vec<Node>,
        clips: &[usize],
        (unread, counts): (&mut Vec<String>, Counts),
        gs: &GState,
        hidden: bool,
    ) -> Result<bool, String> {
        let clip_indices: HashSet<usize> = clips.iter().copied().collect();
        let mut type_masks: HashSet<usize> = clips.iter().copied().filter(|&i| kids.get(i).is_some_and(holds_type)).collect();
        for (i, k) in kids.iter_mut().enumerate() {
            let guide = matches!(k.kind, NodeKind::Path { guide: true, .. });
            // The copy of a clipping path is beside the group that holds the path itself.
            let apart = guide || is_type(k) || type_masks.contains(&i) || self.wrap_clips.contains(&k.id);
            if !apart && slot_of(k.name.as_deref()).is_none() && k.extras().wrap.is_none() {
                k.extras_mut().wrap = Some(TextWrap { offset: 0.0, invert: false });
            }
        }
        if gs.hidden {
            return Ok(false);
        }
        // Only wrap objects above the type can wrap it.
        let wraps = kids.iter().enumerate().any(|(i, k)| !type_masks.contains(&i) && is_wrap_object(k));
        let no_place = self.right_in_definition() || self.frames.iter().any(is_legacy_text);
        let clips_group = self.in_clipping_group() && !no_place && !hidden;
        let Some(parent) = self.frames.last_mut() else { return Ok(false) };
        let wraps_before = parent.wraps.any();
        let paths: HashSet<usize> = if clips_group {
            let is_path = |n: &Node| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. });
            clips.iter().copied().filter(|&i| kids.get(i).is_some_and(is_path)).collect()
        } else {
            HashSet::new()
        };
        let mask_count = type_masks.len();
        if no_place {
            type_masks.clear();
        } else if wraps_before {
            type_masks.retain(|&i| !kids.get(i).is_some_and(holds_area_type));
        }
        if wraps {
            // The group of the other objects comes after the type that moves out and the copies of its clipping paths.
            parent.wraps.note(parent.children.len() + type_masks.len() + paths.len());
        }
        if type_masks.len() < mask_count {
            self.type_unclipped();
            self.note_mask_left_in_wraparound();
        }
        if type_masks.is_empty() && paths.is_empty() {
            return Ok(false);
        }
        let copies = self.clips_out_of_wraparound(kids, &paths)?;
        self.keep_unclipped_after(kids, type_masks.iter().chain(&paths));
        let (mut masks, rest): (Vec<Indexed>, Vec<Indexed>) = std::mem::take(kids).into_iter().enumerate().partition(|(i, _)| type_masks.contains(i));
        let rest_clips: Vec<usize> = rest.iter().enumerate().filter(|(_, (i, _))| clip_indices.contains(i)).map(|(at, _)| at).collect();
        let painted = |n: &Node| n.visible && (paints_wraparound_mask(n) || self.type_paints.contains_key(&n.id));
        if rest_clips.len() > paths.len() && masks.iter().any(|(_, n)| painted(n)) {
            self.warn_once_shown(WRAPAROUND_PAINT_CLIP);
        }
        let alone = rest.is_empty();
        let rest = rest.into_iter().map(|(_, n)| n).collect();
        let (children, clip) = self.clip_first(rest, &rest_clips, false, self.nesting() + 1)?;
        let group = self.new_node(NodeKind::Group { children, clip }, gs);
        // Each clips what those before it leave, as in the file.
        masks.extend(copies);
        masks.sort_unstable_by_key(|(i, _)| *i);
        for (_, mut n) in masks {
            n.locked |= gs.locked;
            self.wrapped_masks.insert(n.id, group.id);
            // Type alone stays without the group.
            if alone {
                self.unread_in(&n, std::mem::take(unread));
            }
            if let Some(parent) = self.frames.last_mut() {
                parent.clips.push(parent.children.len());
            }
            self.add(n, hidden)?;
        }
        self.note_partly_read(&group, counts, None);
        self.unread_in(&group, std::mem::take(unread));
        self.group_ended = true;
        self.add(group, hidden)?;
        Ok(true)
    }

    /// Copies of the clipping paths at `paths` among `kids`, the objects of wraparound text, that paint nothing, each with
    /// its index. They clip the clipping group around that text. An error past the limit of objects.
    fn clips_out_of_wraparound(&mut self, kids: &[Node], paths: &HashSet<usize>) -> Result<Vec<Indexed>, String> {
        let last = paths.iter().copied().max().unwrap_or(0);
        let cut = kids.iter().enumerate().filter(|(_, kid)| kid.visible).any(|(i, kid)| {
            if !paths.contains(&i) {
                return i < last && self.clip_fills.contains(&kid.id);
            }
            let paint = kid.clip_paint();
            paint.stroke.is_some() || (i < last && paint.fill.is_some())
        });
        if cut {
            self.warn_once_shown(WRAPAROUND_PATH_PAINT_CUT);
        }
        let mut copies = Vec::with_capacity(paths.len());
        for (i, kid) in kids.iter().enumerate().filter(|(i, _)| paths.contains(i)) {
            let mut read = kid.clone();
            clear_paint(&mut read);
            read.appearance.effects.retain(|e| is_geometry(e) || vectorcraft_effects::replaces_members(e));
            // Effects on fills and strokes can give each item a different outline, and those of the object can take their
            // settings from its strokes.
            let items = &kid.appearance.items;
            let of_object = !items.is_empty() && vectorcraft_effects::has_geometry(&kid.appearance.effects);
            if of_object || items.iter().any(|item| vectorcraft_effects::has_geometry(item.effects())) {
                let (path, rule) = vectorcraft_effects::clip_outline(kid)
                    .map_or_else(|| (PathData::default(), FillRule::NonZero), |(path, rule)| (PathData::from_bezpath(&path), rule));
                read.kind = NodeKind::Path { path, rule, live: None, clipping: true, guide: false };
                read.appearance.effects.clear();
            }
            read.name = None;
            if let Some(extras) = read.extras_if_any() {
                (extras.attrs, extras.wrap, extras.mask) = (None, None, None);
            }
            for c in read.children_mut().into_iter().flatten().filter(|c| c.extras().mask.is_some()) {
                Arc::make_mut(c).extras_mut().mask = None;
            }
            // `add` counts the root when it inserts the copy.
            self.count_copies(self.copy_weight(&read, 1).saturating_sub(1))?;
            let copy = self.copy_of(&read);
            self.spare_clips.insert(copy.id);
            self.wrap_clips.insert(copy.id);
            copies.push((i, copy));
        }
        Ok(copies)
    }

    /// A container with the objects `kids` and the clipping paths among them at `clips` ended: give the type that went out of
    /// wraparound text in it ([`Self::end_wraparound`]) the transparency and the opacity mask that the file gives that text
    /// after its end, over its own. An opacity mask shows only in what the type paints. The group of wraparound text with
    /// nothing but type stands for it until then, as does a group holding only type masks inside it. Both are taken out.
    /// Adjust the clip indexes as stand-ins leave. An error past the limit of objects.
    pub(super) fn take_wraparound_looks(&mut self, kids: &mut Vec<Node>, clips: &mut [usize]) -> Result<(), String> {
        if self.wrapped_masks.is_empty() {
            return Ok(());
        }
        let masks: Vec<(usize, NodeId)> =
            clips.iter().filter_map(|&i| kids.get(i).and_then(|n| self.wrapped_masks.remove(&n.id)).map(|group| (i, group))).collect();
        // How many parts the type of each group paints, and how many of those are in visible type.
        let mut painted_types: HashMap<NodeId, (usize, usize)> = HashMap::new();
        for &(i, group) in &masks {
            let Some(n) = kids.get(i) else { continue };
            let parts = self.painted_part_count(n);
            let (painted, shown) = painted_types.entry(group).or_default();
            *painted += parts;
            *shown += if n.visible { parts } else { 0 };
        }
        // The indexes of the groups with no object.
        let mut stand_ins: Vec<usize> = Vec::new();
        // Each group's transparency and mask, whether its hidden type and its visible type share the group with other
        // paint, and whether the group blends as one. Hidden type also shares it with other hidden type.
        let mut looks: HashMap<NodeId, (PartState, Option<OpacityMask>, [bool; 2], bool)> = HashMap::new();
        for (i, k) in kids.iter().enumerate() {
            let Some(&(painted, shown)) = painted_types.get(&k.id) else { continue };
            let has_objects = k.children().is_some_and(|c| !c.is_empty());
            let mask = k.extras().mask.as_deref();
            let active_mask = mask.is_some_and(|m| !m.disabled);
            let objects_show = has_objects && shows_paint(k);
            let shared = [painted, shown].map(|parts| objects_show || parts > 1);
            let group_blends = k.opacity < 1.0 || k.blend != BlendMode::Normal || k.knockout == Knockout::On || active_mask;
            let mask = mask.filter(|m| !has_objects || !m.disabled).cloned();
            looks.insert(k.id, (look_of(k), mask, shared, group_blends));
            if !has_objects {
                stand_ins.push(i);
            } else if painted > 0 {
                self.shared_type_stand_ins.insert(k.id);
            } else {
                self.unpainted_type_groups.insert(k.id);
            }
        }
        for &(i, group) in &masks {
            let (Some((state, mask, shared, group_blends)), Some(n)) = (looks.get(&group), kids.get_mut(i)) else { continue };
            if !(paints_wraparound_mask(n) || self.type_paints.contains_key(&n.id)) {
                continue;
            }
            let [hidden_shares, visible_shares] = *shared;
            let shares = if n.visible { visible_shares } else { hidden_shares };
            self.take_wraparound_transparency(n, *state, shares, *group_blends);
            let Some(mask) = mask else { continue };
            match n.extras().mask.as_deref() {
                Some(own) if !mask.disabled && own.disabled => n.extras_mut().mask = None,
                // Active masks need separate objects when the outer mask shows what is outside its art.
                Some(_) if !mask.disabled && (!mask.clip || mask.invert) => {
                    if n.visible {
                        self.warn_once_shown(LEGACY_MASK_LEFT_OUT);
                    }
                    continue;
                }
                _ => {}
            }
            self.add_mask(n, mask)?;
        }
        if !stand_ins.is_empty() {
            self.name_stood_for(kids, &masks, &stand_ins);
            for index in clips {
                *index -= stand_ins.partition_point(|at| *at < *index);
            }
            let mut at = 0;
            kids.retain(|_| {
                at += 1;
                stand_ins.binary_search(&(at - 1)).is_err()
            });
        }
        Ok(())
    }

    /// How many parts `n`, a type mask that went out of wraparound text, paints.
    fn painted_part_count(&self, n: &Node) -> usize {
        if let Some(paint) = self.type_paints.get(&n.id) {
            paint.behind.len() + paint.under.len() + paint.over.len()
        } else if matches!(n.kind, NodeKind::Group { .. }) && n.extras().clip_pieces {
            let paint = n.clip_paint();
            usize::from(paint.background.is_some()) + usize::from(paint.fill.is_some()) + usize::from(paint.stroke.is_some())
        } else {
            usize::from(is_painted(n))
        }
    }

    /// Apply the group's transparency to lifted type and account for the paint that it draws separately. Hidden type gives
    /// no warning.
    fn take_wraparound_transparency(&mut self, n: &mut Node, state: PartState, shared: bool, group_blends: bool) {
        let (_, blend, isolate, _) = state;
        let part_blends = isolate && self.type_paints.get_mut(&n.id).is_some_and(|paint| paint.isolate_blends(blend, shared));
        // Isolation limits the type's own blending to the objects inside the group.
        if n.visible && shared && (group_blends || (isolate && (n.blend != BlendMode::Normal || part_blends))) {
            self.warn_once_shown(WRAPAROUND_TRANSPARENCY);
        }
        take_transparency(n, state);
        if isolate {
            n.blend = blend;
        }
        // Type with a transparency from the text doesn't show as it was painted.
        if state != NO_TRANSPARENCY {
            self.type_looks.remove(&n.id);
        }
    }

    /// Give type the explicit wrap option of its stand-in, and give the name, attributes and XML id to the first frame
    /// of linked areas or to the type itself. The type's own settings take precedence. A marked mask group takes the
    /// stand-in's Knockout Group setting when its own is neutral.
    fn name_stood_for(&mut self, kids: &mut [Node], masks: &[(usize, NodeId)], stand_ins: &[usize]) {
        let groups: HashMap<NodeId, usize> = stand_ins.iter().filter_map(|&i| kids.get(i).map(|g| (g.id, i))).collect();
        for &(i, group) in masks {
            let (Some(g), Some(id)) = (groups.get(&group).and_then(|&at| kids.get(at)), kids.get(i).map(|n| n.id)) else { continue };
            let wrap = g.extras().wrap;
            let knockout = g.knockout;
            let first_frame = self.linked_clips.get(&id).is_none_or(|first| *first == id);
            let metadata = (first_frame && !self.legacy_slot_ids.contains_key(&group)).then(|| (g.name.clone(), g.extras().attrs.clone()));
            let Some(n) = kids.get_mut(i) else { continue };
            if n.knockout == Knockout::Neutral && matches!(n.kind, NodeKind::Group { .. }) && n.extras().clip_pieces {
                n.knockout = knockout;
            }
            if wrap.is_some() && n.extras().wrap.is_none() {
                n.extras_mut().wrap = wrap;
            }
            if let Some((name, attrs)) = metadata {
                n.name = n.name.take().or(name);
                if let Some(attrs) = attrs.as_deref() {
                    self.merge_type_attributes(n, attrs);
                }
                self.legacy_slot_ids.insert(group, id);
            } else if first_frame {
                // Each linked story contributes only its first frame to the count.
                self.shared_type_stand_ins.insert(group);
            }
        }
    }

    /// Are `kids`, the objects of a container of `kind` that ends, parts of the compound path around it? Type used as a mask
    /// (among `clips`) makes them so in a group in a compound path (§5.6.2 and §5.7 of the version 7 specification), as the
    /// group's paths are. So does type alone in a clipping group, where the compound path is in a clipping group itself:
    /// elsewhere it clips nothing outside its `q` … `Q`, as a path alone in one does.
    fn is_type_part(&self, kind: &Kind, kids: &[Node], clips: &[usize]) -> bool {
        let mut around = self.frames.iter().rev().filter(|f| !matches!(f.kind, Kind::Group | Kind::Compound) && !is_legacy_text(f));
        let is_part = match kind {
            Kind::Group | Kind::Compound => true,
            Kind::Clip => (kids.len() == 1 || self.is_linked_story(kids)) && around.next().is_some_and(|f| matches!(f.kind, Kind::Clip)),
            _ => false,
        };
        is_part && clips.iter().any(|&i| kids.get(i).is_some_and(is_type)) && self.in_plain_compound()
    }

    /// Are `kids` the frames of one linked text object used as a mask?
    fn is_linked_story(&self, kids: &[Node]) -> bool {
        let story = kids.first().and_then(|n| self.linked_clips.get(&n.id));
        story.is_some() && kids.iter().all(|n| self.linked_clips.get(&n.id) == story)
    }

    /// Add `kids`, the objects of a container of `kind` that ends, to the open container, those at `clips` as clipping paths
    /// of it. What is written about the container after its end is then about them all ([`Self::last_parts`]).
    fn add_parts(&mut self, kind: &Kind, mut kids: Vec<Node>, clips: &[usize], hidden: bool) -> Result<(), String> {
        let clips: HashSet<usize> = clips.iter().copied().collect();
        let last = kids.last().map(|n| n.id);
        // What is written after a compound path takes the place of the transparency its parts were all painted with.
        let look = if matches!(kind, Kind::Compound) { self.painted_look(kids.iter()) } else { None };
        let painted: Option<usize> = look.map(|look| kids.iter_mut().map(|n| set_look(n, look, &self.masked_types)).sum());
        let own = kids.iter().map(look_of).collect();
        let looks = kids.iter().map(|n| self.type_looks.get(&n.id).copied()).collect();
        let own_mask = kids.iter().any(|n| n.extras().mask.is_some());
        let one_story = self.is_linked_story(&kids);
        for (i, kid) in kids.into_iter().enumerate() {
            if clips.contains(&i)
                && let Some(parent) = self.frames.last_mut()
            {
                parent.clips.push(parent.children.len());
            }
            self.add(kid, hidden)?;
        }
        if let Some(parent) = self.frames.last_mut() {
            parent.parts =
                last.map(|last| AddedParts { last, own, painted, looks, set: false, own_mask, one_story, masked: false, only_paths: false });
        }
        self.group_ended = !matches!(kind, Kind::Compound);
        Ok(())
    }

    /// The parts of the container that ended last in the innermost frame, while no object follows it, where they went to the
    /// compound path around it ([`Self::add_parts`]), and what is kept about them. `None` otherwise.
    fn last_parts(&mut self) -> Option<(&mut [Node], &mut AddedParts)> {
        let f = self.frames.last_mut()?;
        let last = f.children.last()?.id;
        let added = f.parts.as_mut().filter(|p| p.last == last)?;
        let start = f.children.len().checked_sub(added.own.len())?;
        Some((f.children.get_mut(start..)?, added))
    }

    /// Give the parts of the container that ended last ([`Self::last_parts`]) the current transparency, which is its own,
    /// over theirs, or in place of the one that they were all painted with ([`AddedParts::painted`]). False, with nothing
    /// done, when there are none. Transparency written again for the same container replaces what they have from it and
    /// counts toward [`Reader::type_cut_work`]. Past that they keep what they have. The first time looks at the objects that
    /// [`Self::add_parts`] looked at when the container ended, so the depth of the open containers bounds how often one is.
    /// What compound clipping paths among them paint apart ([`Reader::type_paints`]) keeps it too, for
    /// [`Self::type_paint_of`].
    pub(super) fn parts_transparency(&mut self) -> bool {
        let Some((parts, added)) = self.last_parts() else { return false };
        let again = if added.set { added.painted.unwrap_or(parts.len()) } else { 0 };
        if !self.spend_type_cut(again) {
            return true;
        }
        let gs = &self.gs;
        let state = (gs.opacity, gs.blend, gs.isolate, gs.knockout_shape);
        let (mut types, mut grouped, mut under_container, mut again) = (vec![], vec![], vec![], false);
        let masked_types = std::mem::take(&mut self.masked_types);
        if let Some((parts, added)) = self.last_parts() {
            again = std::mem::replace(&mut added.set, true);
            for ((n, own), look) in parts.iter_mut().zip(&added.own).zip(&added.looks) {
                if added.painted.is_some() {
                    set_look(n, state, &masked_types);
                    if !is_type(n) {
                        each_plain_part(n, &mut |c| {
                            grouped.push(c.id);
                            false
                        });
                    }
                } else {
                    (n.opacity, n.blend, n.isolate, n.knockout_shape) = *own;
                    take_transparency(n, state);
                    under_container.push(n.id);
                }
                types.extend(look.map(|look| (n.id, look)));
            }
        }
        self.masked_types = masked_types;
        // Type with a transparency from the container doesn't show as it was painted.
        for id in grouped {
            self.type_looks.remove(&id);
            // What a clipping path paints apart gets the one in the place of the path's own, also one equal to that.
            if let Some(paint) = self.type_paints.get_mut(&id) {
                paint.before = None;
            }
        }
        for (id, look) in types {
            if state == NO_TRANSPARENCY {
                self.type_looks.insert(id, look);
            } else {
                self.type_looks.remove(&id);
            }
        }
        for id in under_container {
            let Some(paint) = self.type_paints.get_mut(&id) else { continue };
            if again {
                paint.containers.pop();
            }
            paint.containers.push(state);
        }
        true
    }

    /// Is `mask`, an opacity mask written after the last object, that of a container whose parts went to the compound path
    /// around it, and are they several, or one with a mask of its own? It is then kept for them ([`Reader::masked_parts`]):
    /// type doesn't clip with them ([`Self::type_shape`]), and gets the mask beside the paths ([`Self::mask_type_parts`]). A
    /// disabled one, which hides nothing, is left out. Either replaces the one written before for the same container. False
    /// when the last object can take the mask itself, in place of one that it has from the container, with the other frames
    /// where the parts are those of one linked text object ([`Self::each_linked_frame`]), and where they are clipping paths
    /// alone ([`Self::note_paths_mask`]).
    pub(super) fn parts_take_mask(&mut self, mask: &OpacityMask) -> bool {
        if !self.after_object {
            return false;
        }
        let in_compound = self.in_compound() || self.in_compounds_clip_group();
        let Some((parts, added)) = self.last_parts() else { return false };
        if added.only_paths {
            if in_compound {
                self.note_paths_mask(mask);
            }
            return false;
        }
        if (parts.len() < 2 || added.one_story) && !added.own_mask {
            return false;
        }
        let (count, last, again) = (parts.len(), added.last, std::mem::replace(&mut added.masked, !mask.disabled));
        let mut masks = self.masked_parts.remove(&last).unwrap_or_default();
        // The container's own is the last one: those before it are of containers in it.
        if again {
            masks.pop();
        }
        if !mask.disabled {
            masks.push((count, mask.clone()));
        }
        // Type clips with parts that have no entry.
        if !masks.is_empty() {
            self.masked_parts.insert(last, masks);
        }
        true
    }

    /// Note `mask`, the opacity mask of the container that ended last, whose parts ([`Self::last_parts`]) are clipping paths
    /// alone, where they are several ([`Reader::paths_masks`]). The last path takes it, in place of the one that it has. A
    /// disabled one, or one written again for the container, takes the place of the container's one before.
    fn note_paths_mask(&mut self, mask: &OpacityMask) {
        let Some((parts, added)) = self.last_parts() else { return };
        let [_, .., last] = &*parts else { return };
        let (count, id, own) = (parts.len(), last.id, last.extras().mask.clone());
        let again = std::mem::replace(&mut added.masked, !mask.disabled);
        let noted = self.paths_masks.entry(id).or_insert_with(|| PathsMasks { own, masks: vec![] });
        if again {
            noted.masks.pop();
        }
        if !mask.disabled {
            noted.masks.push((count, mask.clone()));
        }
    }

    /// Move the opacity masks of groups of several clipping paths, which the last path of each has ([`Reader::paths_masks`]),
    /// to those kept for all paths of the group ([`Reader::masked_parts`]). `kids`: the members of a compound path that ends,
    /// which type doesn't clip with. In a symbol a mask that holds type stays on the path.
    fn settle_paths_masks(&mut self, kids: &mut [Node]) {
        if self.paths_masks.is_empty() {
            return;
        }
        for k in kids {
            let Some(noted) = self.paths_masks.remove(&k.id) else { continue };
            if self.symbol.is_some() && mask_has_look_slot(k) {
                continue;
            }
            k.extras_mut().mask = noted.own;
            // The groups of paths alone are the innermost ones.
            self.masked_parts.entry(k.id).or_default().splice(0..0, noted.masks);
        }
    }

    /// Give the type among `kids`, the members of a compound path that ends, which it doesn't clip with, the opacity masks
    /// of the containers it was in ([`Reader::masked_parts`]), over its own. The members of a drawn look, whose clipping paths
    /// are those at `look_clips`, stay apart, so all but those get them. Returns the masks that are over all the paths among
    /// `kids` where those become one compound path, from the innermost out: it can have them. A warning when paths that paint
    /// lose another one. An error past the limit of objects.
    fn mask_type_parts(&mut self, kids: &mut [Node], look_clips: Option<&[usize]>) -> Result<Vec<OpacityMask>, String> {
        let clips: Option<HashSet<usize>> = look_clips.map(|clips| clips.iter().copied().collect());
        let mut whole = vec![];
        if clips.is_none() {
            self.note_ungrouped(kids);
            self.settle_paths_masks(kids);
            let mut holding = kids.iter_mut().filter(|k| self.holds_paths(k));
            if let (Some(only), None) = (holding.next(), holding.next()) {
                self.take_masks_of_only(only, &mut whole);
            }
        }
        let mut lost = clips.is_none() && kids.iter().any(|k| self.loses_mask(k));
        let masked: Vec<_> = kids.iter().enumerate().filter_map(|(i, k)| Some((i, self.masked_parts.remove(&k.id)?))).collect();
        let holds_paths = |k: &Node| clips.is_none() && self.holds_paths(k);
        let paths = kids.iter().position(holds_paths).zip(kids.iter().rposition(holds_paths));
        for (last, masks) in masked {
            for (count, mask) in masks {
                let first = (last + 1).saturating_sub(count);
                let covers_paths = paths.is_some_and(|(first_path, last_path)| first <= first_path && last_path <= last);
                for (i, n) in kids.iter_mut().enumerate().take(last + 1).skip(first) {
                    let apart = clips.as_ref().is_some_and(|clips| !clips.contains(&i));
                    lost |= !self.mask_part(n, &mask, apart)? && !covers_paths;
                }
                whole.extend(covers_paths.then_some(mask));
            }
        }
        if lost {
            self.paths_lose_mask();
        }
        Ok(whole)
    }

    /// Paths of a compound path that paint lose an opacity mask: a warning, and they count as [`Self::skipped`].
    fn paths_lose_mask(&mut self) {
        self.skipped += 1;
        self.warn_once_shown(PATHS_MASK_LEFT_OUT);
    }

    /// Does `n`, a member of a compound path that ends, hold a part of it other than type and the fills read apart?
    fn holds_paths(&self, n: &Node) -> bool {
        !self.clip_fills.contains(&n.id) && members_drawn(n).1 > 0
    }

    /// Take the enabled opacity masks off `n`, the one member of a compound path that holds paths, and off the one that holds
    /// them in it where it is a plain group, to `out`, from the innermost out. False, with its mask left, for a group with type
    /// or a clipping group, a compound path that type is read apart from, since its mask is over that too, and in a symbol one
    /// whose mask holds type.
    fn take_masks_of_only(&self, n: &mut Node, out: &mut Vec<OpacityMask>) -> bool {
        if members_drawn(n).0 > 0 || self.type_paints.contains_key(&n.id) || (self.symbol.is_some() && mask_has_look_slot(n)) {
            return false;
        }
        match &mut n.kind {
            NodeKind::Group { children, clip: false } => {
                let mut holding = children.iter_mut().filter(|c| self.holds_paths(c));
                if let (Some(only), None) = (holding.next(), holding.next())
                    && !self.take_masks_of_only(Arc::make_mut(only), out)
                {
                    return false;
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
            _ => return false,
        }
        if n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            out.extend(n.extras_mut().mask.take().map(|m| *m));
        }
        true
    }

    /// Do paths in `n`, a member of a compound path that type doesn't clip with, paint under an opacity mask of their own or
    /// of a plain group, which they are taken out of ([`Self::ungrouped_members`])? What is on `%_` lines counts only in the
    /// art of an opacity mask, a symbol or a pattern. The mask of a compound path in it is noted when that is taken apart
    /// ([`Self::without_nested_compounds`]).
    fn loses_mask(&self, n: &Node) -> bool {
        let shapes = self.in_mask() || self.symbol.is_some() || self.pattern.is_some();
        let masked = || n.extras().mask.as_ref().is_some_and(|m| !m.disabled) && paints(n) && (shapes || self.draws(n, |_| true));
        match &n.kind {
            NodeKind::Path { .. } => masked(),
            NodeKind::Group { children, clip: false } => (members_drawn(n).1 > 0 && masked()) || children.iter().any(|c| self.loses_mask(c)),
            _ => false,
        }
    }

    /// Give `n`, a compound path that ends or the fill read apart from it, the opacity masks `masks` that were over all its
    /// paths, and keep them for a mask written after the compound path ([`Reader::whole_masks`]). A warning where it paints and
    /// can't have one. An error past the limit of objects.
    fn add_whole_masks(&mut self, n: &mut Node, masks: &[OpacityMask], clipping: bool) -> Result<(), String> {
        if masks.is_empty() || !paints(n) {
            return Ok(());
        }
        for mask in masks {
            if !self.add_mask_to_whole(n, mask, clipping)? {
                self.paths_lose_mask();
            }
        }
        if let Some(mask) = &n.extras().mask {
            self.whole_masks.insert(n.id, (**mask).clone());
        }
        Ok(())
    }

    /// [`Self::add_mask`] for `n`, which stays a clipping path when it is one (`clipping`): it doesn't go into a group for a
    /// second mask. False, with nothing done, where only that group could have both.
    fn add_mask_to_whole(&mut self, n: &mut Node, mask: &OpacityMask, clipping: bool) -> Result<bool, String> {
        let is_shape = |m: &OpacityMask| m.clip && !m.invert;
        let own = n.extras().mask.as_deref().filter(|_| clipping && !mask.disabled && !is_shape(mask)).cloned();
        let Some(own) = own else {
            self.add_mask(n, mask)?;
            return Ok(true);
        };
        if !is_shape(&own) {
            return Ok(false);
        }
        // The art of a mask that hides what is outside it can have the other one.
        n.extras_mut().mask = None;
        self.add_mask(n, mask)?;
        self.add_mask(n, &own)?;
        Ok(true)
    }

    /// Give the object read last the opacity mask `mask` written after it, over the ones that were over all its paths
    /// ([`Reader::whole_masks`]). False, with nothing done, when it has none of those. An error past the limit of objects.
    pub(super) fn mask_whole_again(&mut self, mask: &OpacityMask) -> Result<bool, String> {
        let Some(own) = self.last_object().map(|n| n.id).and_then(|id| self.whole_masks.get(&id).cloned()) else { return Ok(false) };
        let Some(f) = self.frames.last_mut() else { return Ok(false) };
        let Some(mut n) = f.children.pop() else { return Ok(false) };
        let clipping = f.clips.last() == Some(&f.children.len());
        n.extras_mut().mask = Some(Box::new(own));
        // A group made for a second mask is the fill read apart in its place.
        let is_fill = self.clip_fills.contains(&n.id);
        let added = self.add_mask_to_whole(&mut n, mask, clipping)?;
        if is_fill {
            self.clip_fills.insert(n.id);
        }
        if let Some(f) = self.frames.last_mut() {
            f.children.push(n);
        }
        if !added {
            self.paths_lose_mask();
        }
        Ok(true)
    }

    /// Give `n`, a part of a container with the opacity mask `mask`, that mask when it is type, stays `apart` from the
    /// other parts, or is a fill read apart from a compound clipping path. Also mask paint kept in [`Reader::type_paints`].
    /// False when paths in `n` that paint don't get the mask. An error past the limit of objects.
    fn mask_part(&mut self, n: &mut Node, mask: &OpacityMask, apart: bool) -> Result<bool, String> {
        if self.clip_fills.contains(&n.id) {
            let mut fills = HashSet::from([n.id]);
            self.mask_painted_part(n, mask, &mut fills)?;
            self.clip_fills.extend(fills);
            return Ok(true);
        }
        let mut painted = vec![];
        if !self.type_paints.is_empty() {
            n.walk(&mut |n| painted.extend(self.type_paints.contains_key(&n.id).then_some(n.id)));
        }
        for id in painted {
            let Some(mut paint) = self.type_paints.remove(&id) else { continue };
            for n in paint.behind.iter_mut().chain(&mut paint.under).chain(&mut paint.over) {
                self.mask_painted_part(n, mask, &mut paint.own)?;
            }
            self.type_paints.insert(id, paint);
        }
        let (types, others) = members_drawn(n);
        let kept = apart || others == 0 || !paints(n);
        if apart || types > 0 {
            self.add_mask(n, mask)?;
        }
        Ok(kept)
    }

    /// [`Self::nested_type_paint`] of `kids`, the members of a drawn look with clipping paths at `clips`, which get the masks
    /// of the containers they were in ([`Self::mask_type_parts`]).
    fn look_type_paint(&mut self, kids: &mut [Node], clips: &[usize]) -> Result<Vec<Node>, String> {
        self.mask_type_parts(kids, Some(clips))?;
        self.nested_type_paint(kids, &mut HashSet::new())
    }

    /// [`Self::type_shape`] of `kids`, the objects of a container of `kind`, when it is a compound path that type is among
    /// the clipping paths of (at `clips`). `hidden`: it is on `%_` lines. The frames of each linked text object are then one
    /// member, a group. Type that can't clip is taken out of `clips`, with a warning, and its frames are members of their own.
    fn compound_type_shape(&mut self, kind: &Kind, kids: &mut Vec<Node>, clips: &mut Vec<usize>, hidden: bool) -> Option<TypeShape> {
        let holds_mask = |clips: &[usize]| clips.iter().any(|&i| kids.get(i).is_some_and(is_type));
        if !matches!(kind, Kind::Compound) || !holds_mask(clips) {
            return None;
        }
        // Type doesn't clip with parts that an opacity mask is kept for, which their places among `kids` find.
        if !kids.iter().any(|k| self.masked_parts.contains_key(&k.id)) {
            // [`Self::type_shape`] checks how deep the groups are.
            (*kids, *clips) = self.group_linked_type(std::mem::take(kids), clips, 0);
            clips.sort_unstable();
        }
        let shape = self.type_shape(kids, clips, hidden);
        if shape.is_none() {
            self.type_unclipped();
            self.note_unclipped_multi_mask(clips.iter().any(|&i| kids.get(i).is_some_and(holds_area_type)));
            self.leave_type_unclipped(kids, clips);
        }
        shape
    }

    /// Take the type among `kids`, the members of a compound path that ends, out of its clipping paths `clips`. The frames of
    /// linked type take the place of their group, shown and locked as it is.
    fn leave_type_unclipped(&mut self, kids: &mut Vec<Node>, clips: &mut Vec<usize>) {
        let clipping: HashSet<usize> = clips.drain(..).collect();
        for (i, mut kid) in std::mem::take(kids).into_iter().enumerate() {
            if !clipping.contains(&i) {
                kids.push(kid);
            } else if self.linked_type_in(&kid).is_some() {
                for frame in kid.children_mut().map(std::mem::take).unwrap_or_default() {
                    let mut frame = Arc::unwrap_or_clone(frame);
                    (frame.visible, frame.locked) = (kid.visible, kid.locked);
                    self.linked_clips.remove(&frame.id);
                    kids.push(frame);
                }
            } else {
                if is_type(&kid) {
                    self.linked_clips.remove(&kid.id);
                } else {
                    clips.push(kids.len());
                }
                kids.push(kid);
            }
        }
    }

    /// [`Self::made_compound`] of `kids` with the type among them. A compound path draws paths alone: type that doesn't clip
    /// with them goes beside them, with its paint, and so do the fills read apart from compound paths in it. The paths' fill
    /// goes in the place of the first path that has one ([`Self::beside_paths`]).
    fn compound_beside_type(
        &mut self,
        mut kids: Vec<Node>,
        clips: &[usize],
        gs: &GState,
        shape: Option<TypeShape>,
        hidden: bool,
    ) -> Result<(Option<Node>, Option<Node>), String> {
        let mut beside = BesidePaths::default();
        let goes_beside = |k: &Node| self.clip_fills.contains(&k.id) || self.masked_parts.contains_key(&k.id) || members_drawn(k).0 > 0;
        let mut masks = vec![];
        if shape.is_none() {
            let has_beside = !self.type_paints.is_empty() || kids.iter().any(goes_beside);
            masks = self.mask_type_parts(&mut kids, None)?;
            if has_beside {
                (kids, beside) = self.beside_paths(kids, hidden)?;
            }
        } else if kids.iter().any(|k| !self.clip_fills.contains(&k.id) && self.loses_mask(k)) {
            // The paths are one compound path where type clips with them.
            self.paths_lose_mask();
        }
        let BesidePaths { mut under, mut over, mut own_fills, rule: painted_rule } = beside;
        let has_type = !under.is_empty() || !over.is_empty();
        let (mut made, mut painted) = self.made_compound(kids, clips, gs, shape, hidden)?;
        if let (Some(painted), Some(NodeKind::Compound { rule, .. })) = (painted_rule, made.as_mut().map(|n| &mut n.kind)) {
            *rule = painted;
        }
        if hidden {
            self.hidden_ids.extend(made.iter().chain(&painted).map(|n| n.id));
        }
        let type_is_clipped = has_type && !clips.is_empty() && !self.right_in_definition();
        if !type_is_clipped {
            for (n, clipping) in made.iter_mut().map(|n| (n, !clips.is_empty())).chain(painted.iter_mut().map(|n| (n, false))) {
                self.add_whole_masks(n, &masks, clipping)?;
            }
        }
        let node = match made {
            // The type is art that the paths clip, in the file's order with their fill.
            Some(mut n) if type_is_clipped => {
                if painted.is_none() && !under.is_empty() {
                    painted = self.fill_apart(&mut n)?;
                }
                // A mask on the paths would be over the type too, which has it already.
                if let Some(fill) = &mut painted {
                    self.add_whole_masks(fill, &masks, false)?;
                }
                if !masks.is_empty() && paints(&n) {
                    self.paths_lose_mask();
                }
                let look = look_of(&n);
                own_fills.extend(painted.as_ref().map(|p| p.id));
                under.extend(painted.take());
                under.append(&mut over);
                let mut own = HashMap::new();
                for n in &under {
                    self.painted_types(n, look, &mut own);
                }
                own_fills.extend(own.into_keys());
                self.type_paints.insert(n.id, TypePaint { under, before: Some(look), own: own_fills, ..TypePaint::default() });
                Some(n)
            }
            made if has_type => {
                let paths = painted.take().into_iter().chain(made).collect();
                Some(self.beside_type(under, paths, over, &own_fills, gs))
            }
            made => made,
        };
        Ok((node, painted))
    }

    /// The paths of `kids`, the members of a compound path that type doesn't clip with, and what goes beside them: under the
    /// paths until one gives the compound path its fill, and over them after it. Where none has a fill of the compound path,
    /// that is the first one with a stroke, or the first one of paths that paint nothing. `hidden`: the compound path is on
    /// `%_` lines. An error past the limit of objects.
    fn beside_paths(&mut self, kids: Vec<Node>, hidden: bool) -> Result<(Vec<Node>, BesidePaths), String> {
        let has_apart = kids.iter().any(|k| self.is_apart(k.id));
        let many_paths = kids.iter().filter(|k| self.holds_paths(k)).nth(1).is_some();
        let drawn_only = !hidden && kids.iter().any(|k| self.beside_paint(k, true, false));
        let shared_fill = kids.iter().any(|k| self.beside_paint(k, drawn_only, true));
        let any_paints = kids.iter().any(|k| self.beside_paint(k, drawn_only, false));
        // Where no path clips, the paths' strokes paint among the type.
        let in_definition = self.right_in_definition();
        let (mut paths, mut after_paths) = (Vec::with_capacity(kids.len()), false);
        let mut beside = BesidePaths::default();
        // The fill rule of the member before, and that of the last member that paints: drawn, and on `%_` lines. The rule is
        // `None` where the paths give it themselves.
        let mut previous_rule = None;
        let (mut drawn_rule, mut hidden_rule) = (None, None);
        for mut k in kids {
            self.drop_looks_of_split(&k);
            // A fill read apart can be a group ([`Self::group_masked`]), and that counts itself.
            let is_copy = self.is_copy(&k) || (self.clip_fills.contains(&k.id) && self.hidden_ids.contains(&k.id));
            let drawn = hidden || !is_copy;
            let last_rule = if drawn && !self.paints_only_on_hidden_lines(&k, hidden) { &mut drawn_rule } else { &mut hidden_rule };
            let rule = previous_rule.replace(path_rule(&k));
            // A fill read apart from the compound path before it keeps its place, under that path's stroke.
            if self.clip_fills.contains(&k.id) {
                *last_rule = Some(rule);
                beside.own_fills.insert(k.id);
                let to = if after_paths { &mut beside.over } else { &mut beside.under };
                to.push(k);
                continue;
            }
            // Below, its type and paths go out of the groups that non-native art is known by.
            self.note_ungrouped(std::slice::from_ref(&k));
            let fill_count = beside.own_fills.len();
            let mut paint = self.paint_apart(&mut k, &mut beside.own_fills)?;
            // The last path that paints sets the fill rule ([`Self::end_compound`]), including when its fill paints apart.
            let fill_apart = beside.own_fills.len() > fill_count;
            if fill_apart || self.last_member_rule(&[&k], false).is_some() {
                *last_rule = Some((!paint.is_empty()).then(|| path_rule(&k)));
            }
            let shares_fill = paint.is_empty();
            let to = if after_paths { &mut beside.over } else { &mut beside.under };
            to.append(&mut paint);
            self.forget_grouped_looks(&k, false);
            // The detached paint gets the group effects in paint_apart.
            self.pass_effects_of_mixed(&mut k, many_paths);
            let gives_paint = |reader: &Reader<'_>, n: &Node| {
                let paints = reader.beside_paint(n, drawn_only, false);
                let first_path = !shared_fill && !has_apart && (!any_paints || paints);
                first_path || (shares_fill && reader.beside_paint(n, drawn_only, true)) || (in_definition && paints)
            };
            take_type(self, vec![k], &mut paths, &mut beside.under, &mut beside.over, &mut after_paths, &gives_paint);
        }
        beside.rule = drawn_rule.or(hidden_rule).flatten();
        Ok((paths, beside))
    }

    /// Does `n`, a member of a compound path that ends, paint, or with `shared_fill` have a fill that it doesn't paint apart
    /// from the paths ([`Self::is_apart`])? With `drawn_only`, what is on `%_` lines doesn't count ([`Self::draws`]).
    fn beside_paint(&self, n: &Node, drawn_only: bool, shared_fill: bool) -> bool {
        if shared_fill && self.is_apart(n.id) {
            return false;
        }
        match &n.kind {
            NodeKind::Group { children, clip: false } => children.iter().any(|c| self.beside_paint(c, drawn_only, shared_fill)),
            _ if drawn_only => self.draws(n, if shared_fill { is_fill } else { |_| true }),
            _ if shared_fill => has_fill(n),
            _ => paints(n),
        }
    }

    /// Does the object `id`, a member of a compound path that ends, paint apart from the paths there? What a compound clipping
    /// path with type among them paints is apart from it, and so are the fills read apart.
    fn is_apart(&self, id: NodeId) -> bool {
        self.clip_fills.contains(&id) || self.type_paints.contains_key(&id)
    }

    /// Do `kids`, the members of a compound path that ends, have a fill that isn't on `%_` lines and that the paths share?
    fn has_drawn_fill(&self, kids: &[Node]) -> bool {
        kids.iter().any(|k| !self.type_paints.contains_key(&k.id) && self.draws(k, is_fill))
    }

    /// Does `n` or an object in it, type aside, paint something that is `wanted`? What is on `%_` lines and the fills read
    /// apart from a compound path (`clip_fills`) don't count, at any depth. A compound path paints its paths as its own
    /// appearance says, so what they have themselves doesn't count.
    fn draws(&self, n: &Node, wanted: fn(&AppearanceItem) -> bool) -> bool {
        if self.is_copy(n) || self.clip_fills.contains(&n.id) || matches!(n.kind, NodeKind::Text(_)) {
            return false;
        }
        let in_members = || n.children().into_iter().flatten().any(|c| self.draws(c, wanted));
        n.appearance.items.iter().any(wanted) || (!matches!(n.kind, NodeKind::Compound { .. }) && in_members())
    }

    /// Is `n`, a member of a compound path, on `%_` lines? A plain group is left out ([`Self::ungrouped_members`]): whether its
    /// paths are on such lines counts, not whether it is.
    fn is_copy(&self, n: &Node) -> bool {
        !matches!(n.kind, NodeKind::Group { clip: false, .. }) && self.hidden_ids.contains(&n.id)
    }

    /// Are all the paths that paint in `k`, a member of a compound path, on `%_` lines, and the compound path isn't (`hidden`)?
    fn paints_only_on_hidden_lines(&self, k: &Node, hidden: bool) -> bool {
        !hidden && self.last_member_rule(&[k], true).is_none() && self.last_member_rule(&[k], false).is_some()
    }

    /// How many of `kids` are fills read apart from the compound clipping path before them (`clip_fills`).
    fn count_clip_fills(&self, kids: &[Node]) -> usize {
        kids.iter().filter(|k| self.clip_fills.contains(&k.id)).count()
    }

    /// The fill rule of the last path that paints in `kids`, members of a compound path. The fills read apart from a compound
    /// path are after it (`clip_fills`) or kept for it ([`Reader::type_paints`]), and it has the rule of its own last path
    /// that paints ([`Self::end_compound`]). With `drawn_only`, what is on `%_` lines doesn't count, at any depth. `None` when
    /// no path paints.
    fn last_member_rule(&self, kids: &[&Node], drawn_only: bool) -> Option<FillRule> {
        kids.iter().enumerate().rev().find_map(|(i, n)| {
            if drawn_only && self.is_copy(n) {
                return None;
            }
            if self.clip_fills.contains(&n.id) {
                return i.checked_sub(1).and_then(|before| kids.get(before)).map(|n| path_rule(n));
            }
            let rule_in = |children: &[Arc<Node>], drawn_only: bool| {
                self.last_member_rule(&children.iter().map(|c| c.as_ref()).collect::<Vec<_>>(), drawn_only)
            };
            match &n.kind {
                NodeKind::Path { rule, .. } => (!n.appearance.items.is_empty()).then_some(*rule),
                // One that is drawn paints its paths, also with the paint of a path on `%_` lines.
                NodeKind::Compound { rule, .. }
                    if !n.appearance.items.is_empty() || self.type_paints.get(&n.id).is_some_and(|p| p.own_fills().next().is_some()) =>
                {
                    Some(*rule)
                }
                NodeKind::Compound { children, .. } => {
                    rule_in(children, drawn_only).or_else(|| if drawn_only { rule_in(children, false) } else { None })
                }
                // What a clipping group clips isn't a path of the compound path.
                NodeKind::Group { clip: true, .. } if !holds_parts(n) => None,
                NodeKind::Group { children, .. } => rule_in(children, drawn_only),
                _ => None,
            }
        })
    }

    /// The last painted member's fill rule, preferring drawn members unless the compound path is itself on `%_` lines.
    fn preferred_member_rule(&self, kids: &[Node], hidden: bool) -> Option<FillRule> {
        let kids: Vec<_> = kids.iter().collect();
        self.last_member_rule(&kids, !hidden).or_else(|| self.last_member_rule(&kids, false))
    }

    /// Drops the drawn looks kept ([`Reader::masked_looks`]) for the plain groups in `k`, itself included, that
    /// [`take_type`] takes apart: such a look draws the paths that go to the compound path too.
    fn drop_looks_of_split(&mut self, k: &Node) {
        if self.masked_looks.is_empty() {
            return;
        }
        k.walk(&mut |n| {
            if matches!(members_drawn(n), (1.., 1..)) {
                self.masked_looks.remove(&n.id);
            }
        });
    }

    /// Type in `n` that is `in_seen_through` groups, plain ones with a transparency of their own, doesn't show as it was
    /// painted, also where the group's leaves its values as they are, such as the same blending mode: take it out of
    /// [`Reader::type_looks`], before [`take_type`] takes it out of the groups.
    fn forget_grouped_looks(&mut self, n: &Node, in_seen_through: bool) {
        if in_seen_through {
            self.type_looks.remove(&n.id);
        }
        if let NodeKind::Group { children, clip: false } = &n.kind {
            let in_seen_through = in_seen_through || look_of(n) != NO_TRANSPARENCY;
            for c in children {
                self.forget_grouped_looks(c, in_seen_through);
            }
        }
    }

    /// The group that stands for a compound path whose type doesn't clip with its paths: the type `under` them, the compound
    /// path `paths` with its fill before it when that is read apart, and the type `over` them. The fills `own_fills` of the
    /// paths can be among the type. What is written after the compound path replaces the transparency of its paths and of
    /// those fills, and of the type painted with the same one, and is over that of the other type
    /// ([`Self::replace_paths_transparency`]).
    fn beside_type(&mut self, under: Vec<Node>, paths: Vec<Node>, over: Vec<Node>, own_fills: &HashSet<NodeId>, gs: &GState) -> Node {
        let types = || under.iter().chain(&over).filter(|n| !own_fills.contains(&n.id));
        let fills = under.iter().chain(&over).filter(|n| own_fills.contains(&n.id));
        let mut states: HashMap<NodeId, PartState> = paths.iter().chain(fills).map(|n| (n.id, look_of(n))).collect();
        // Without paths, the compound path has the transparency that its type was all painted with.
        let look = paths.last().map(look_of).or_else(|| types().find_map(|n| self.first_type_look(n)));
        if let Some(look) = look.filter(|look| !paths.is_empty() || types().all(|n| self.is_all_painted_as(n, *look))) {
            for n in types() {
                self.painted_types(n, look, &mut states);
            }
        }
        let children: Vec<Arc<Node>> = under.into_iter().chain(paths).chain(over).map(Arc::new).collect();
        let looked = children.iter().map(|n| plain_parts(n)).sum();
        let group = self.new_node(NodeKind::Group { children, clip: false }, gs);
        self.compound_groups.insert(group.id);
        self.paths_beside_type.insert(group.id, PathStates { states, looked, restored: false });
        group
    }

    /// Note the transparency of each part in `n` where that is a plain group that stands for a compound path, with drawn
    /// looks of its parts in it ([`Self::parts_beside_drawn`]): one written after the compound path replaces it
    /// ([`Self::replace_paths_transparency`]). A drawn look is one part, unless it stands for a compound path in the same way.
    /// The group can have a transparency of its own, which that one replaces too.
    pub(super) fn keep_part_states(&mut self, n: &Node) {
        let NodeKind::Group { children, clip: false } = &n.kind else { return };
        if self.drawn_parts.contains(&n.id) {
            return;
        }
        let mut states = HashMap::new();
        for c in children {
            self.part_states(c, &mut states);
        }
        if !states.is_empty() {
            let looked = 1 + children.iter().map(|c| plain_parts(c)).sum::<usize>();
            self.paths_beside_type.insert(n.id, PathStates { states, looked, restored: false });
        }
    }

    /// Add to `states` the transparency of `n`, a part of a compound path, or of each part in it where it is a plain group
    /// without one of its own ([`Self::keep_part_states`]).
    fn part_states(&mut self, n: &Node, states: &mut HashMap<NodeId, PartState>) {
        let members = plain_members(n);
        if let Some(inner) = self.paths_beside_type.remove(&n.id).filter(|_| members.is_some()) {
            states.extend(inner.states);
            return;
        }
        match members {
            Some(members) if !self.drawn_parts.contains(&n.id) => members.iter().for_each(|c| self.part_states(c, states)),
            _ => {
                states.insert(n.id, look_of(n));
            }
        }
    }

    /// Add to `out` the type in `n` that was painted with `look`, in plain groups without a transparency of their own too
    /// ([`plain_members`]). `n` is beside the paths of a compound path, whose transparency is that type's too where `look` is
    /// the paths' own.
    fn painted_types(&self, n: &Node, look: PartState, out: &mut HashMap<NodeId, PartState>) {
        if self.is_painted_as(n, look) {
            out.insert(n.id, look);
            return;
        }
        for c in plain_members(n).into_iter().flatten() {
            self.painted_types(c, look, out);
        }
    }

    /// Was everything in `n` painted with `look`: paths, also in groups ([`paths_look`]), and type, also in plain groups
    /// without a transparency of their own?
    fn is_all_painted_as(&self, n: &Node, look: PartState) -> bool {
        match plain_members(n) {
            _ if self.is_painted_as(n, look) => true,
            Some(members) => members.iter().all(|c| self.is_all_painted_as(c, look)),
            None => members_drawn(n).0 == 0 && paths_look(n, look),
        }
    }

    /// The transparency that the first type in `n` was painted with, in plain groups without one of their own too.
    fn first_type_look(&self, n: &Node) -> Option<PartState> {
        let own = self.type_looks.get(&n.id).copied();
        own.or_else(|| plain_members(n)?.iter().find_map(|c| self.first_type_look(c)))
    }

    /// Take the transparency of its paths off the last object, `id`, where that is a compound path that is a group with the
    /// type beside it ([`Reader::paths_beside_type`]), and off the type painted with the same one: one written after the
    /// compound path, which the group has, replaces it. Doing it again for the same compound path, once
    /// [`Self::restore_paths_transparency`] has undone it, counts toward [`Reader::type_cut_work`]. Past that they keep what
    /// they have, under the group's.
    pub(super) fn replace_paths_transparency(&mut self, id: NodeId) {
        // What a clipping path paints apart gets one written after it, also one equal to the path's own.
        if let Some(paint) = self.type_paints.get_mut(&id) {
            paint.replaced = paint.before.take();
        }
        self.paths_undo = None;
        let Some(paths) = self.paths_beside_type.remove(&id) else { return };
        if !self.spend_type_cut(if paths.restored { paths.looked } else { 0 }) {
            return;
        }
        if let Some(group) = self.frames.last_mut().and_then(|f| f.children.last_mut()).filter(|n| n.id == id) {
            for c in group.children_mut().into_iter().flatten() {
                each_plain_part(Arc::make_mut(c), &mut |n| {
                    // The type has the group's now, which one around the group is over.
                    self.type_looks.remove(&n.id);
                    let has_paths = paths.states.contains_key(&n.id);
                    if has_paths {
                        give_look(n, NO_TRANSPARENCY);
                    }
                    has_paths
                });
            }
        }
        self.paths_undo = Some((id, paths));
    }

    /// Undo [`Self::replace_paths_transparency`] of `id` where the transparency written last did it: it was the layer's.
    pub(super) fn restore_paths_transparency(&mut self, id: NodeId) {
        if let Some(paint) = self.type_paints.get_mut(&id)
            && let Some(own) = paint.replaced.take()
        {
            paint.before = Some(own);
        }
        let Some((_, paths)) = self.paths_undo.take().filter(|(of, _)| *of == id) else { return };
        let Some(group) = self.layers_object(id) else { return };
        for c in group.children_mut().into_iter().flatten() {
            each_plain_part(Arc::make_mut(c), &mut |n| {
                let state = paths.states.get(&n.id);
                if let Some(state) = state {
                    give_look(n, *state);
                }
                state.is_some()
            });
        }
        self.paths_beside_type.insert(id, PathStates { restored: true, ..paths });
    }

    /// [`Self::type_compound`] of `kids` where type and paths clip as one in the form `shape`, else [`Self::end_compound`].
    fn made_compound(
        &mut self,
        kids: Vec<Node>,
        clips: &[usize],
        gs: &GState,
        shape: Option<TypeShape>,
        hidden: bool,
    ) -> Result<(Option<Node>, Option<Node>), String> {
        match shape {
            Some(shape) => Ok((Some(self.type_compound(kids, clips, gs, shape, hidden)?), None)),
            None => self.end_compound(kids, gs, !clips.is_empty(), hidden),
        }
    }

    /// The compound path of `kids`, the members of one that ends (`*U`), `clipping` or not, and the
    /// fills read apart from it, which go under what it clips. Where it draws apart from the drawn looks of
    /// `kids`, those are in its place ([`Self::compound_or_look`]). Neither when `kids` hold no path: the
    /// slots of a look's type that a symbol keeps are then added in its place, `hidden` or not.
    fn end_compound(&mut self, kids: Vec<Node>, gs: &GState, clipping: bool, hidden: bool) -> Result<(Option<Node>, Option<Node>), String> {
        // A symbol keeps the slots of a look's type that ungrouping would remove. Slots in
        // dropped opacity masks leave the symbol incomplete immediately.
        let mut slots = self.symbol_look_slots(&kids);
        // Where the drawn look of a part is in its place, no live appearance of another part goes on it.
        // The art of an opacity mask is on `%_` lines too.
        let draws = !clipping && (!hidden || self.in_mask());
        let beside_drawn = if draws && slots.is_empty() { self.parts_beside_drawn(&kids, gs, hidden) } else { None };
        let drawn = match beside_drawn {
            Some(drawn) if !self.in_mask() => return Ok((Some(drawn.node), None)),
            drawn => drawn,
        };
        // A group in a compound path (`*u u … U *U`) only holds its paths, and so does a compound path in one.
        self.note_ungrouped(&kids);
        let mut nested_paths = NestedPathEffects::new();
        let (kids, effects) = self.ungrouped_members(kids);
        let (mut kids, mut nested_slots) = self.without_nested_compounds(kids, hidden, &mut nested_paths);
        slots.append(&mut nested_slots);
        // A compound clipping path keeps its subpaths' fill when they all paint alike. When they paint
        // differently, the fills of the filled clipping ones are a compound path of their own, under what it clips.
        let look = |n: &Node| (n.appearance.clone(), n.opacity, n.blend);
        let (mut painted, mut painted_rule) = (None, None);
        if clipping && kids.windows(2).any(|w| look(&w[0]) != look(&w[1])) {
            // The last path that paints says the fill rule, also once its fill is no longer its own. As for the paint
            // ([`Self::compound`]), one that isn't a copy on `%_` lines comes first.
            painted_rule = self.preferred_member_rule(&kids, hidden);
            let mut fills = Vec::new();
            for k in kids.iter_mut().filter(|k| matches!(k.kind, NodeKind::Path { clipping: true, .. })) {
                if let Some(fill) = self.fill_apart(k)? {
                    if let Some(effects) = nested_paths.get(&k.id).cloned() {
                        nested_paths.insert(fill.id, effects);
                    }
                    fills.push(fill);
                }
            }
            painted = self.compound(fills, gs, hidden);
            if let Some(fill) = &mut painted {
                self.finish_nested_path_effects(fill, &nested_paths);
            }
        }
        // A drawn look in the compound path's place would have no paths to keep the slots with, nor the effects of a group.
        let whole = self.take_parts_look(&kids.iter().collect::<Vec<_>>()).filter(|_| slots.is_empty() && effects.is_empty());
        let Some(mut n) = self.compound(kids, gs, hidden) else {
            // With no path to keep the slots with, they are in the compound path's place.
            for slot in slots {
                self.add(Arc::unwrap_or_clone(slot), hidden)?;
            }
            return Ok((None, None));
        };
        self.finish_nested_path_effects(&mut n, &nested_paths);
        // The fill has the effects only together with the path that it belongs to.
        if self.count_effect_copies(&effects, 1 + usize::from(painted.is_some())) {
            self.pass_effects(&effects, std::slice::from_mut(&mut n));
            self.pass_effects(&effects, painted.as_mut_slice());
        }
        if let (Some(painted), NodeKind::Compound { rule, .. }) = (painted_rule, &mut n.kind) {
            *rule = painted;
        }
        if let Some(children) = n.children_mut() {
            children.append(&mut slots);
        }
        let n = match (drawn, whole) {
            (Some(drawn), _) => self.drawn_for_now(drawn, n),
            (None, Some(whole)) => self.compound_or_look(n, whole, clipping),
            (None, None) => n,
        };
        Ok((Some(n), painted))
    }

    /// `kids`, the members of a compound path, with the members of each compound path among them in its place, and the slots of
    /// a look's type that those hold. A compound path of the document draws and clips with the paths right in it alone. One of
    /// the file has one paint, transparency and fill rule for its paths, so each path gets those. When the path or its
    /// compound has effects, save the path's own effects and the ID of its compound path before replacing its appearance.
    /// A path right in `kids` keeps its own appearance and has no enclosing source. Warn when paint loses an opacity mask.
    /// `hidden`: the compound path is on `%_` lines.
    fn without_nested_compounds(&mut self, kids: Vec<Node>, hidden: bool, nested_paths: &mut NestedPathEffects) -> (Vec<Node>, Vec<Arc<Node>>) {
        // Paint on `%_` lines counts when no drawn member paints.
        let has_drawn_paint = kids.iter().any(|k| !self.hidden_ids.contains(&k.id) && !k.appearance.items.is_empty());
        let (mut out, mut slots) = (Vec::with_capacity(kids.len()), vec![]);
        for mut k in kids {
            let NodeKind::Compound { rule, .. } = k.kind else {
                if is_path(&k) && !k.appearance.effects.is_empty() {
                    nested_paths.insert(k.id, NestedPathEffect::default());
                }
                out.push(k);
                continue;
            };
            self.masked_looks.remove(&k.id);
            self.part_looks.remove(&k.id);
            if self.symbol.is_some() && mask_has_look_slot(&k) {
                self.left_out_of_symbol();
            }
            let on_hidden_lines = self.hidden_ids.contains(&k.id);
            let masked = k.extras().mask.as_ref().is_some_and(|m| !m.disabled);
            if masked && !k.appearance.items.is_empty() && (self.in_mask() || (!hidden && (!on_hidden_lines || !has_drawn_paint))) {
                self.warn_once_shown(NESTED_MASK_LEFT_OUT);
            }
            let children = k.children_mut().map(std::mem::take).unwrap_or_default();
            let reshapes_together =
                k.appearance.effects.iter().any(reshapes_around_bounds) && children.iter().filter(|c| is_path(c)).nth(1).is_some();
            // All of a compound clipping path clips, also its paths that aren't clipping paths themselves.
            let clips = children.iter().any(|c| matches!(c.kind, NodeKind::Path { clipping: true, .. }));
            for c in children {
                if matches!(c.kind, NodeKind::Group { clip: false, .. }) && super::is_look_slot(c.name.as_deref()) {
                    slots.push(c);
                    continue;
                }
                let mut c = Arc::unwrap_or_clone(c);
                if let NodeKind::Path { rule: own, clipping, .. } = &mut c.kind {
                    *own = rule;
                    *clipping |= clips;
                    if !c.appearance.effects.is_empty() || !k.appearance.effects.is_empty() {
                        nested_paths.insert(c.id, NestedPathEffect { source: Some(k.id), own: c.appearance.effects.clone(), reshapes_together });
                    }
                    c.appearance = k.appearance.clone();
                    if let Some(plane) = &k.extras().perspective {
                        c.extras_mut().perspective = Some(plane.clone());
                    }
                }
                self.note_nested_paint(&k, &c);
                give_look(&mut c, look_of(&k));
                c.visible &= k.visible;
                c.locked |= k.locked;
                // Its paths paint as the compound path does, so whether that is drawn counts, not whether they are.
                if on_hidden_lines {
                    self.hidden_ids.insert(c.id);
                } else {
                    self.hidden_ids.remove(&c.id);
                }
                out.push(c);
            }
        }
        (out, slots)
    }

    /// Move the effects of the paths of `compound` to where they show. A compound path of the document draws its paths' own
    /// geometry and applies only its own effects. It takes the ones that reshape all its paths alike ([`common_geometry`]).
    /// The others that reshape a path are applied to that path's geometry, and the paint that `compound` has from the path
    /// goes with it. A warning when an effect that reshaped several paths together now reshapes each on its own.
    fn finish_nested_path_effects(&mut self, compound: &mut Node, nested_paths: &NestedPathEffects) {
        if nested_paths.is_empty() {
            return;
        }
        let look = compound.appearance.clone();
        let NodeKind::Compound { children, .. } = &mut compound.kind else { return };
        let common = common_geometry(children, nested_paths);
        // As [`Self::compound`] takes the paint: a path on `%_` lines comes last.
        let gives_paint = |c: &Node| is_path(c) && c.appearance == look;
        let drawn = children.iter().rposition(|c| gives_paint(c) && !self.hidden_ids.contains(&c.id));
        let painted_by = drawn.or_else(|| children.iter().rposition(|c| gives_paint(c)));
        let mut paint_moves = vec![];
        for (i, child) in children.iter_mut().enumerate().filter(|(_, c)| is_path(c)) {
            let Some(NestedPathEffect { own, reshapes_together, .. }) = nested_paths.get(&child.id) else { continue };
            // The paint is the one of the compound path that the path was in, which the path's own effects don't move.
            self.reshape_path(child, own);
            let shared = child.appearance.clone();
            let apart = shared.effects.iter().filter(|e| is_geometry(e)).count().saturating_sub(common.len());
            if apart == 0 {
                continue;
            }
            if *reshapes_together {
                self.warn_once_shown(NESTED_PATHS_RESHAPED_APART);
            }
            let end = shared.effects.iter().enumerate().filter(|(_, e)| is_geometry(e)).nth(apart).map(|(end, _)| end);
            let effects = shared.effects.get(..end.unwrap_or(shared.effects.len())).unwrap_or_default();
            let moves = self.reshape_path(child, effects);
            if painted_by == Some(i) {
                if reshapes_paint(effects, &look) {
                    self.warn_once_shown(PATH_PAINT_LEFT);
                }
                paint_moves = moves;
            }
        }
        take_path_effects(children, &look.effects, nested_paths);
        set_geometry(&mut compound.appearance, &common);
        for carry in paint_moves {
            if carry.moves(&compound.appearance) {
                carry.apply(&mut compound.appearance);
            }
        }
    }

    /// Apply the visible ones of `effects` that reshape paths to the geometry of path `n` → how its gradients follow each. The
    /// points that each takes or makes count toward [`Reader::reshaped_points`], at least [`INCOMPLETE_EFFECT_POINTS`] for one
    /// that can't be applied in full. That one alone is left out, with a warning, and those after it apply to the path without
    /// it. The first one past the limit of points is left out with all later ones of the import.
    fn reshape_path(&mut self, n: &mut Arc<Node>, effects: &[Effect]) -> Vec<vectorcraft_effects::Carry> {
        let NodeKind::Path { path, .. } = &n.kind else { return vec![] };
        if !vectorcraft_effects::has_geometry(effects) {
            return vec![];
        }
        let context = vectorcraft_effects::GeomContext::of(n);
        let (mut shape, mut moves) = (path.clone(), vec![]);
        // The effects that don't reshape the path, such as a shadow, can count in the place an effect after them works from.
        let mut step = vec![];
        for e in effects.iter().filter(|e| e.visible) {
            step.push(e.clone());
            if !is_geometry(e) {
                continue;
            }
            let Some(bounds) = shape.bounds() else { break };
            let before = shape.anchor_count();
            let apply = || vectorcraft_effects::apply_geometry_carrying(&step, &shape, bounds, &context);
            let made = (before <= self.reshaped_points).then(|| vectorcraft_effects::noting_incomplete_effects(apply));
            let left = made.as_ref().and_then(|((made, _), incomplete)| {
                let least = if *incomplete { INCOMPLETE_EFFECT_POINTS.max(before) } else { before };
                self.reshaped_points.checked_sub(made.anchor_count().max(least))
            });
            self.reshaped_points = left.unwrap_or(0);
            let Some(((made, carry), incomplete)) = made.filter(|_| left.is_some()) else {
                self.warn_once_shown(PATH_EFFECTS_LEFT_OUT);
                break;
            };
            step.pop();
            if incomplete {
                self.warn_once_shown(PATH_EFFECTS_LEFT_OUT);
                continue;
            }
            shape = made;
            moves.push(carry);
        }
        if let NodeKind::Path { path, live, .. } = &mut Arc::make_mut(n).kind
            && *path != shape
        {
            *path = shape;
            *live = None;
        }
        moves
    }

    /// The state after the end (`Q`) of a clipping group that `gs` was in force before, with whether that
    /// fill and stroke were ones that weren't read.
    ///
    /// `Q` restores the colors, not the stroke settings, the transparency or the fill rule: the
    /// writer sets each only when the next object's differs from the last one written, wherever
    /// that was, so one set inside a clipping group stays after it (a glow set to Screen, then
    /// a clipping path set back to Normal: the type after the group has no `Xy` and is Normal;
    /// round joins, then a miter `j` in the group: the next outline has no `j` and miter joins).
    /// The fill rule stays too: PostScript keeps none in its graphics state, and `XR` is
    /// written only when it changes (an even-odd clipping path, then a ring with no `XR`:
    /// even-odd, not a disc). A color set for the clipping path stays as well: the page paints
    /// the next object with it. Whether one set for other art in the group does isn't known,
    /// as the files write the color again after those. One the clipping path of a nested group sets
    /// is taken to stay after the outer group too: no file shows it either way.
    fn restore_colors(&mut self, gs: &GState, pending_unread_fill: bool, pending_unread_stroke: bool) {
        let kept = std::mem::replace(&mut self.gs, gs.clone());
        self.gs.used_by_art();
        let now = &mut self.gs;
        (now.width, now.cap, now.join, now.miter, now.dash) = (kept.width, kept.cap, kept.join, kept.miter, kept.dash);
        (now.opacity, now.blend, now.isolate, now.set_in) = (kept.opacity, kept.blend, kept.isolate, kept.set_in);
        (now.knockout, now.knockout_shape, now.rule) = (kept.knockout, kept.knockout_shape, kept.rule);
        if kept.fill_for == SetFor::ClippingPath {
            (now.fill, now.fill_for) = (kept.fill, kept.fill_for);
        } else {
            self.pending_unread_fill = pending_unread_fill;
        }
        if kept.stroke_for == SetFor::ClippingPath {
            (now.stroke, now.stroke_for) = (kept.stroke, kept.stroke_for);
        } else {
            self.pending_unread_stroke = pending_unread_stroke;
        }
    }

    /// The text slot that clips a clipping group of `kids` without a clipping path: the last of them, when it is type.
    /// Type alone in a group (`q … u /AI11Text … U Q`) takes that group's place, as a clipping path alone in one
    /// does. Type and its drawn look can split if their group only applies an opacity mask.
    /// Returns an error if copying the mask exceeds the object limit.
    fn clipping_type(&mut self, kids: &mut Vec<Node>) -> Result<Option<NodeId>, String> {
        self.look_beside_type(kids)?;
        let Some(last) = kids.last_mut() else { return Ok(None) };
        if let Some(slot) = self.ungrouped_type(last) {
            *last = slot;
        }
        Ok(is_type_slot(last).then_some(last.id))
    }

    /// Splits the final group if it only applies an opacity mask and its second child is a type slot that can clip.
    /// Both children keep their compositing settings and inherit the group's visibility, lock, and mask. An image look
    /// whose alpha channel is its mask stays in the group, which has the mask. The copied mask art counts toward the
    /// object limit.
    fn look_beside_type(&mut self, kids: &mut Vec<Node>) -> Result<(), String> {
        let Some(group) = kids.last().filter(|n| self.text_looks.contains_key(&n.id) && is_opaque(n)) else { return Ok(()) };
        let Some(mask) = &group.extras().mask else { return Ok(()) };
        let Some([look, text]) = group.children().map(Vec::as_slice) else { return Ok(()) };
        if !is_type_slot(text) {
            return Ok(());
        }
        let masked = |n: &Node| {
            let mut n = n.clone();
            (n.visible, n.locked) = (group.visible, group.locked);
            n.extras_mut().mask = Some(mask.clone());
            n
        };
        let text = masked(text);
        let look = if self.alpha_masked.contains(&look.id) {
            let mut around = group.clone();
            if let Some(held) = around.children_mut() {
                held.truncate(1);
            }
            around
        } else {
            masked(look)
        };
        let own = self.own_states.get(&group.id).map(|own| (look.id, *own));
        self.own_states.extend(own);
        let copied = self.copy_weight(&mask.art, 1);
        self.text_looks.remove(&group.id);
        kids.pop();
        kids.extend([look, text]);
        self.count_copies(copied)
    }

    /// The text slot that is alone in `group`, a group of [`Reader::type_groups`], or in groups nested
    /// in it, with what was written for those groups: their visibility, lock, transparency, opacity
    /// mask, text wrap and attributes, and a group's name where the type has none. `None` when
    /// `group` isn't such a group, or when a group has an appearance or there is more than one
    /// opacity mask, which the type alone can't have: a note says that such type doesn't clip.
    /// Records the individually hidden objects before combining their visibility.
    fn ungrouped_type(&mut self, group: &Node) -> Option<Node> {
        let mut groups = vec![];
        let mut slot = group;
        while self.type_groups.contains(&slot.id) {
            if !slot.appearance.items.is_empty() || !slot.appearance.effects.is_empty() {
                self.warn(TYPE_UNCLIPPED);
                return None;
            }
            groups.push(slot);
            let [only] = slot.children()?.as_slice() else { return None };
            slot = only;
        }
        if groups.is_empty() || !is_type_slot(slot) {
            return None;
        }
        if groups.iter().chain([&slot]).filter(|n| n.extras().mask.is_some()).count() > 1 {
            self.warn(TYPE_UNCLIPPED);
            return None;
        }
        self.ungrouped_hidden.insert(slot.id, groups.iter().copied().chain([slot]).filter(|n| !n.visible).map(|n| n.id).collect());
        // A state of its own that a group has is the type's, with the states inside that group.
        let mut inward = groups.iter().copied().chain([slot]);
        if let Some(own) = inward.find_map(|n| self.own_states.get(&n.id).copied()) {
            self.own_states.insert(slot.id, own && inward.all(|n| n.visible));
        }
        let mut slot = slot.clone();
        if self.painted_frames.contains_key(&slot.id) {
            self.ungrouped_looks.insert(slot.id, look_of(&slot));
        }
        // From the innermost group out.
        for g in groups.into_iter().rev() {
            slot.visible &= g.visible;
            slot.locked |= g.locked;
            slot.opacity *= g.opacity;
            // Type has one blending mode: that of a group that blends or is isolated takes the place of
            // its own. In an isolated group the type's has nothing below it to blend with.
            if g.blend != BlendMode::Normal || g.isolate {
                if slot.blend != BlendMode::Normal && !g.isolate {
                    self.warn(GROUPED_TYPE_BLENDS);
                }
                slot.blend = g.blend;
            }
            // Knockout Group is left: it is between a group's objects, and there is one.
            slot.isolate |= g.isolate;
            slot.knockout_shape |= g.knockout_shape;
            let of = g.extras();
            if let Some(mask) = &of.mask {
                slot.extras_mut().mask = Some(mask.clone());
            }
            if let Some(wrap) = of.wrap {
                slot.extras_mut().wrap = Some(wrap);
            }
            if let Some(attrs) = of.attrs.as_deref() {
                self.merge_type_attributes(&mut slot, attrs);
            }
            if let Some(name) = &g.name {
                self.slot_names.entry(slot.id).or_insert_with(|| name.clone());
            }
            if self.hidden_ids.contains(&g.id) {
                self.hidden_ids.insert(slot.id);
            }
            self.type_groups.remove(&g.id);
            self.ungrouped.insert(g.id, slot.id);
        }
        Some(slot)
    }

    /// Give type its group's attributes where it has none of its own. Keep the type's tags first, then as many of the
    /// group's as fit. The first tag with a given name counts where the name is written once, as in SVG.
    fn merge_type_attributes(&mut self, slot: &mut Node, attrs: &ObjectAttributes) {
        let own = slot.clone();
        let room = MAX_TAGS.saturating_sub(own.extras().attrs.as_ref().map_or(0, |a| a.data.len()));
        if attrs.data.len() > room {
            self.warn(GROUPED_TYPE_TAGS);
        }
        slot.extras_mut().attrs = Some(Box::new(attrs.clone()));
        slot.edit_attrs(|a| a.data.truncate(room));
        take_attributes(slot, &own);
        slot.edit_attrs(|a| a.data.rotate_left(attrs.data.len().min(room)));
    }

    /// Make the XML ids and the asset members that name a group whose type took its place
    /// ([`Self::ungrouped_type`]) name that type.
    pub(super) fn name_ungrouped_type(&mut self) {
        if self.ungrouped.is_empty() {
            return;
        }
        self.join_visibility_variables();
        let renamed = |id: &mut NodeId| {
            if let Some(slot) = self.ungrouped.get(id) {
                *id = *slot;
            }
        };
        self.xml_ids.values_mut().flatten().for_each(renamed);
        self.assets.members_mut().for_each(renamed);
    }

    /// Type that took the place of its groups has one visibility, where the file has one for each of
    /// them and for the type. A binding stays if the first object bound has that variable and every
    /// other individually hidden joined object also has it. Other bindings are skipped and counted
    /// in the note on bindings.
    fn join_visibility_variables(&mut self) {
        let slots: HashSet<NodeId> = self.ungrouped.values().copied().collect();
        let library = &mut self.variables;
        // The object a visibility variable's binding names and the slot that stands for it, where that
        // slot took the place of groups.
        let joined = |b: &BindingRef| -> Option<(NodeId, NodeId)> {
            let object = b.target.as_ref().and_then(|t| self.xml_ids.get(t).copied().flatten())?;
            let slot = self.ungrouped.get(&object).copied().unwrap_or(object);
            let visibility = library.variables.variable(&b.variable)?.kind == VariableKind::Visibility;
            (visibility && slots.contains(&slot)).then_some((object, slot))
        };
        // The object first bound for each slot, and the variables of every joined object.
        let mut first_bound = HashMap::new();
        let mut bound: HashMap<NodeId, HashSet<String>> = HashMap::new();
        for b in &library.bindings {
            let Some((object, slot)) = joined(b) else { continue };
            first_bound.entry(slot).or_insert(object);
            bound.entry(object).or_default().insert(b.variable.clone());
        }
        let before = library.bindings.len();
        library.bindings.retain(|b| {
            let Some((object, slot)) = joined(b) else { return true };
            let has_variable = |id: &NodeId| bound.get(id).is_some_and(|variables| variables.contains(&b.variable));
            let first_matches = first_bound.get(&slot).is_some_and(|first| *first == object || has_variable(first));
            first_matches && self.ungrouped_hidden.get(&slot).into_iter().flatten().all(|id| *id == object || has_variable(id))
        });
        library.bindings_skipped += before - library.bindings.len();
    }

    /// Is the innermost open frame a compound path (`*u`), or a group in one, looking past the
    /// frames of text that was never updated?
    pub(super) fn in_compound(&self) -> bool {
        for f in self.frames.iter().rev().filter(|f| !is_legacy_text(f)) {
            match f.kind {
                Kind::Group => {}
                Kind::Compound => return true,
                _ => return false,
            }
        }
        false
    }

    /// Is the innermost open frame a clipping group (`q`) in a compound path (`*u`), or a group in such a clipping group,
    /// looking past groups and the frames of text that was never updated?
    fn in_compounds_clip_group(&self) -> bool {
        let mut frames = self.frames.iter().rev().filter(|f| !is_legacy_text(f) && !matches!(f.kind, Kind::Group));
        frames.next().is_some_and(|f| matches!(f.kind, Kind::Clip)) && frames.next().is_some_and(|f| matches!(f.kind, Kind::Compound))
    }

    /// Is the innermost open frame a compound path (`*u`), or a group (`u`) in one, with nothing else between?
    pub(super) fn in_plain_compound(&self) -> bool {
        self.frames.iter().rev().find(|f| !matches!(f.kind, Kind::Group)).is_some_and(|f| matches!(f.kind, Kind::Compound))
    }

    /// Is the open container the art of a symbol, a pattern or a brush itself, where no path clips?
    pub(super) fn right_in_definition(&self) -> bool {
        (self.symbol.is_some() || self.pattern.is_some()) && self.frames.iter().filter(|f| !is_legacy_text(f)).count() == 1
    }

    /// What compound clipping paths in `kids`, the members of a compound path that ends, paint apart from them
    /// ([`Reader::type_paints`]), with the effects of the plain groups around them. The enclosing compound path clips that
    /// paint. An error past the limit of objects.
    fn nested_type_paint(&mut self, kids: &[Node], own_fills: &mut HashSet<NodeId>) -> Result<Vec<Node>, String> {
        let mut out = vec![];
        if self.type_paints.is_empty() {
            return Ok(out);
        }
        for k in kids {
            let paint = self.type_paint_of(k)?;
            own_fills.extend(paint.own_fills().map(|n| n.id));
            out.extend(paint.behind.into_iter().chain(paint.under).chain(paint.over));
            let start = out.len();
            for c in k.children().into_iter().flatten() {
                out.append(&mut self.nested_type_paint(std::slice::from_ref(c.as_ref()), own_fills)?);
            }
            if matches!(k.kind, NodeKind::Group { clip: false, .. }) && self.count_effect_copies(&k.appearance.effects, out.len() - start) {
                add_effects(&mut out[start..], &k.appearance.effects);
            }
        }
        Ok(out)
    }

    /// [`Self::nested_type_paint`] of `k`, a member of a compound path that ends. If that paint is nonempty and no descendant
    /// already paints a detached fill, a fill that `k` keeps goes first in the returned paint. `own_fills` collects the ids
    /// of fills taken out here or in a nested compound path. An error past the limit of objects.
    fn paint_apart(&mut self, k: &mut Node, own_fills: &mut HashSet<NodeId>) -> Result<Vec<Node>, String> {
        let mut paint = self.nested_type_paint(std::slice::from_ref(k), own_fills)?;
        if paint.is_empty() || k.children().into_iter().flatten().any(|c| has_detached_fill(c, &self.clip_fills)) {
            return Ok(paint);
        }
        let fill = self.fill_apart(k)?;
        own_fills.extend(fill.as_ref().map(|n| n.id));
        paint.splice(0..0, fill);
        Ok(paint)
    }

    /// How the members `kids` of a compound path that ends clip as one, some of the clipping ones (at `clips`) being type.
    /// A compound path of the document holds paths alone, so type and paths are a group in one of these forms, where the
    /// type stays type. `None` when they can't: the compound path is a drawn look, whose parts paint apart, it holds a
    /// clipping group with more than one path, a compound path or a group of parts with an opacity mask, or art that a
    /// compound path doesn't draw ([`member_paths`]), it is in a clipping group in another compound path, or directly in a
    /// symbol's, a pattern's or a brush's art, where no path clips, the group would be too deep for the document, or the
    /// paths cut the letters and what they cut is past the limits of a live shape or of [`Reader::type_cut_work`]. Nor when
    /// parts of the paths' area would be members of the group in place of paths that an effect reshapes.
    ///
    /// Under the even-odd rule a point is in the clip when it is inside an odd number of the parts. Under the nonzero
    /// winding number rule the letters together wind once, in the direction of PostScript outlines as the first text object
    /// is placed, and each subpath winds once in the direction of its area, or with the letters where that is 0. These
    /// windings are VectorCraft's own rule: the file has no outlines of the type. Linked type with both
    /// mirrored and other frames can't clip under this rule where the bounds of a subpath overlap a frame that winds against that
    /// direction.
    ///
    /// `hidden`: the compound path is on `%_` lines, so its paths on such lines set the rule as the others do.
    fn type_shape(&mut self, kids: &[Node], clips: &[usize], hidden: bool) -> Option<TypeShape> {
        if kids.iter().any(|k| self.masked_parts.contains_key(&k.id) || (self.looks.contains(&k.id) && paints_apart(k)))
            || self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Mask)).any(|f| matches!(f.kind, Kind::Compound))
            || self.right_in_definition()
        {
            return None;
        }
        let types: Vec<&Node> = clips.iter().filter_map(|&i| kids.get(i)).filter(|n| self.is_type_member(n)).collect();
        // What is written after the compound path takes the place of the transparency the type was painted with, as it does
        // for a compound path of paths. It would also take that of a transparency or an opacity mask that the type has from
        // a container in the compound path, so such type goes into a group, which has those of the compound path.
        let as_painted = |n: &Node| n.extras().mask.is_none() && self.type_looks.get(&n.id) == Some(&look_of(n));
        if let ([only], [_, ..]) = (kids, types.as_slice())
            && (clips_alone(only) || as_painted(only))
        {
            return Some(TypeShape::Alone);
        }
        // The group, the compound path of the paths or the group of linked type, and a path or a frame in it, and the group
        // over all that strokes over the clipped art need.
        if self.nesting() + 4 > vectorcraft_doc::MAX_DEPTH {
            return None;
        }
        let mut paths = Vec::new();
        let clips: HashSet<usize> = clips.iter().copied().collect();
        for (i, k) in kids.iter().enumerate() {
            let is_mask = clips.contains(&i) && self.is_type_member(k);
            if !is_mask && !member_paths(k, &self.clip_fills, &mut paths) {
                return None;
            }
        }
        let painted = self.preferred_member_rule(kids, hidden);
        let rule = painted.or(paths.last().map(|p| path_rule(p))).unwrap_or(self.gs.rule);
        let subpaths: Vec<&SubPath> = paths.iter().filter_map(|p| p.path_data()).flat_map(|p| &p.subpaths).collect();
        // The paths are one compound path in the live shape.
        let whole = || PathData::new(subpaths.iter().map(|s| (*s).clone()).collect());
        if rule == FillRule::EvenOdd {
            let one = types.len() == 1 && subpaths.is_empty();
            let fits = one || self.cut_letters(&types).is_some_and(|letters| cut_fits(&letters, &[whole()]));
            return fits.then_some(if one { TypeShape::United } else { TypeShape::EvenOdd });
        }
        let mirrored = types.first().is_some_and(|n| type_objects(n).first().is_some_and(|t| t.xf.determinant() < 0.0));
        if self.paths_over_mixed_frames(&types, &subpaths, mirrored) {
            return None;
        }
        // An effect reshapes a path or a compound path as a whole, which parts of its area don't show.
        let reshaped = kids.iter().any(|k| !self.is_type_member(k) && reshapes_paths(k, &self.clip_fills));
        let turns: Vec<i32> = subpaths.iter().map(|s| turn_of(s, mirrored)).collect();
        if !turns.contains(&-1) {
            // In one compound path a loop that winds against the letters would cancel another path that is over it.
            let apart = subpaths.len() > 1 && !subpaths.iter().all(|s| turns_one_way(s));
            return (!apart || !reshaped).then_some(if apart { TypeShape::United } else { TypeShape::Beside });
        }
        let letters = self.cut_letters(&types)?;
        if !cut_fits(&letters, &[whole()]) {
            return None;
        }
        if turns.len() == 1 {
            return Some(TypeShape::Cut);
        }
        // Areas are cut out and added on their own: a symbol's look slots have no place there.
        let segments: usize = subpaths.iter().map(|s| s.anchors.len()).sum();
        let pairs = segments.checked_mul(segments).filter(|pairs| *pairs <= MAX_WINDING_PAIRS && self.symbol.is_none())?;
        if !self.spend_type_cut(pairs) {
            return None;
        }
        let parts: Vec<PathData> = subpaths.iter().map(|s| PathData::single((*s).clone())).collect();
        let parts: Vec<(&PathData, FillRule)> = parts.iter().map(|p| (p, FillRule::NonZero)).collect();
        let winding = |inside: &[usize]| inside.iter().filter_map(|i| turns.get(*i)).sum::<i32>();
        // Where the paths wind once against the letters, they cut the letters and are filled beside them. Elsewhere the
        // paths' own area is filled whether letters are there or not.
        let cut = craft_pathops::try_boolean_n(&parts, |inside| winding(inside) == -1).ok()?;
        let added = craft_pathops::try_boolean_n(&parts, |inside| !matches!(winding(inside), 0 | -1)).ok()?;
        // The paths stay as they are where they are filled in the one area found. They aren't always: a figure eight's loops
        // wind both ways, so another path over it cancels one of them.
        if cut.is_empty() && self.fills_only(&whole(), &added) {
            return Some(TypeShape::Beside);
        }
        if !cut.is_empty() && added.is_empty() && self.fills_only(&whole(), &cut) {
            return Some(TypeShape::Cut);
        }
        // Each is a member of its own of the live shape.
        let areas = [cut, added];
        let fits = !reshaped && cut_fits(&letters, &areas);
        let [cut, added] = areas;
        fits.then_some(TypeShape::Wound { cut, added })
    }

    /// Are the bounds of any of `subpaths` over a frame of linked type among `types` that winds against `mirrored`, the
    /// direction of the story's other frames ([`frames_against`])? A frame without bounds counts as under them, and so does
    /// one that the subpaths surround when comparing it with each takes more than what is left of [`Reader::type_cut_work`].
    fn paths_over_mixed_frames(&mut self, types: &[&Node], subpaths: &[&SubPath], mirrored: bool) -> bool {
        let linked = types.iter().filter(|n| self.linked_type_in(n).is_some());
        let frames: Vec<Option<Rect>> = linked.flat_map(|n| frames_against(n, mirrored)).collect();
        if frames.is_empty() {
            return false;
        }
        let bounds: Vec<Rect> = subpaths.iter().filter_map(|s| PathData::single((*s).clone()).bounds()).collect();
        let Some(all) = bounds.iter().copied().reduce(|a, b| a.union(b)) else { return false };
        let over = |a: Rect, b: Rect| a.intersect(b).area() > 0.0;
        frames.into_iter().any(|frame| {
            let Some(frame) = frame else { return true };
            over(all, frame) && bounds.iter().any(|b| !self.spend_type_cut(1) || over(*b, frame))
        })
    }

    /// Is `n` type, or the group of the frames of linked type used as a mask ([`Self::linked_type_group`])? As a member of a
    /// compound path, either is one part, whose letters are together one area.
    fn is_type_member(&self, n: &Node) -> bool {
        is_type(n) || self.linked_type_in(n).is_some()
    }

    /// Is `path`, filled by the nonzero winding number rule, `area` but for slivers? Also false when finding out takes more
    /// than what is left of [`Reader::type_cut_work`].
    fn fills_only(&mut self, path: &PathData, area: &PathData) -> bool {
        let segments = path.anchor_count().saturating_add(area.anchor_count());
        if !self.spend_type_cut(segments.saturating_mul(segments)) {
            return false;
        }
        let parts = [(path, FillRule::NonZero), (area, FillRule::NonZero)];
        let Ok(apart) = craft_pathops::try_boolean_n(&parts, |inside| inside.len() == 1) else { return false };
        let slivers = path.bounds().map_or(0.0, |b| b.area()) * 1e-6;
        apart.subpaths.iter().map(SubPath::signed_area).sum::<f64>().abs() <= slivers
    }

    /// The outlines of `types`, letters that paths cut: one path for each run, as a live compound shape takes them. `None`
    /// past [`MAX_CUT_CHARS`] or [`Reader::type_cut_work`]. What the type paints isn't outlined, since outlines of strokes
    /// and their dashes take work that the number of characters doesn't bound. [`vectorcraft_effects::clipping_text_runs`]
    /// leaves them out itself, but a fill or stroke of the text object as a whole gives it all the letters once more, which
    /// the clipping path doesn't have: [`clear_paint`] takes those off. The story of linked type is laid out through its
    /// frames first ([`type_with_its_text`]), so its characters take that work once for each frame.
    fn cut_letters(&mut self, types: &[&Node]) -> Option<Vec<Node>> {
        let (mut chars, mut laid_out) = (0usize, 0usize);
        for n in types {
            let texts = type_objects(n);
            let own: usize = texts.iter().flat_map(|t| &t.runs).map(|r| r.text.chars().count()).sum();
            chars = chars.saturating_add(own);
            laid_out = laid_out.saturating_add(own.saturating_mul(texts.len()));
        }
        if chars > MAX_CUT_CHARS || !self.spend_type_cut(laid_out.saturating_mul(CUT_CHAR_WORK)) {
            return None;
        }
        let outlined = |mut n: Node| {
            clear_paint(&mut n);
            vectorcraft_effects::clipping_text_runs(&n)
        };
        Some(types.iter().flat_map(|n| type_with_its_text(n)).filter_map(outlined).collect())
    }

    /// Take `work` off [`Reader::type_cut_work`]. False, with nothing taken, when less is left.
    fn spend_type_cut(&mut self, work: usize) -> bool {
        let left = self.type_cut_work.checked_sub(work);
        self.type_cut_work = left.unwrap_or(self.type_cut_work);
        left.is_some()
    }

    /// `kids`, the members of a compound path that ends, as the type among those at `clips`, the paths ([`parted`]), and the
    /// order in which they paint. The paths' fill goes in the place of the first member that contributes a shared fill, not
    /// one that paints apart ([`Self::paint_apart`]). An error past the limit of objects.
    fn painted_parts(&mut self, kids: Vec<Node>, clips: &[usize], hidden: bool) -> Result<PaintedParts, String> {
        let clips: HashSet<usize> = clips.iter().copied().collect();
        let drawn_fill = !hidden && self.has_drawn_fill(&kids);
        let (mut types, mut paths, mut order) = (vec![], Vec::with_capacity(kids.len()), vec![]);
        // The place of the first path, and of the first member that contributes a shared fill.
        let (mut first, mut place) = (None, None);
        let mut kids = kids.into_iter().enumerate().peekable();
        while let Some((i, mut k)) = kids.next() {
            if clips.contains(&i) && self.is_type_member(&k) {
                order.push(PaintedPart::Type(types.len()));
                types.push(k);
                continue;
            }
            if self.clip_fills.contains(&k.id) {
                order.push(PaintedPart::Apart(Box::new(k)));
                continue;
            }
            // A transparency written later is over all that the clipping path paints, so whose the fills are doesn't matter.
            let own = self.paint_apart(&mut k, &mut HashSet::new())?;
            // Before `k` is taken apart: a compound path in it has a fill of its own, also that of a path on `%_` lines.
            let draws_fill = !drawn_fill || self.draws(&k, is_fill);
            // The fills read apart from a compound path come right after it.
            let paints_with_others = own.is_empty() && !kids.peek().is_some_and(|(_, next)| self.clip_fills.contains(&next.id));
            let mut fills = vec![];
            let mut shared = parted(vec![k], &self.clip_fills, &mut fills);
            order.extend(fills.into_iter().map(|n| PaintedPart::Apart(Box::new(n))));
            first = first.or(Some(order.len()));
            if draws_fill && paints_with_others && place.is_none() && shared.iter().any(has_fill) {
                place = Some(order.len());
            }
            paths.append(&mut shared);
            order.extend(own.into_iter().map(|n| PaintedPart::Apart(Box::new(n))));
        }
        if let Some(at) = place.or(first) {
            order.insert(at, PaintedPart::Paths);
        }
        Ok((types, paths, order))
    }

    /// The clipping path of `kids`, the members of a compound path that ends, in the form `shape` ([`Self::type_shape`]).
    /// The type is the clipping path itself when it is alone. Otherwise a group is, whose members paint nothing: what they
    /// painted is kept for the container that the group clips ([`Reader::type_paints`]). The group of a linked text object's
    /// frames is one member.
    fn type_compound(&mut self, kids: Vec<Node>, clips: &[usize], gs: &GState, shape: TypeShape, hidden: bool) -> Result<Node, String> {
        let look = self.painted_look(kids.iter());
        let (mut members, mut rest, mut order) = self.painted_parts(kids, clips, hidden)?;
        for n in &mut members {
            (n.visible, n.locked) = (true, false);
        }
        if matches!(shape, TypeShape::Alone)
            && let Some(mut only) = members.pop()
        {
            (only.visible, only.locked) = (!gs.hidden, gs.locked);
            self.legacy_clip = Some(only.id);
            self.type_compounds.insert(only.id);
            return Ok(only);
        }
        let look = self.take_painted_look(look, &mut members, &mut rest, &mut order);
        let mut paint = TypePaint::default();
        let (mut paths, apart) = if rest.is_empty() { (None, None) } else { self.end_compound(rest, gs, true, hidden)? };
        for part in order {
            match part {
                PaintedPart::Type(i) => self.take_type_paint(members.get_mut(i), None, &mut paint, gs, hidden)?,
                PaintedPart::Paths => self.take_type_paint(paths.as_mut(), apart.as_ref(), &mut paint, gs, hidden)?,
                PaintedPart::Apart(n) => paint.under.push(*n),
            }
        }
        if let Some(n) = &mut paths {
            // The rule that the form was found for: that of the last path that paints, also where its fill is read apart.
            if let NodeKind::Compound { rule, .. } = &mut n.kind {
                *rule = if matches!(shape, TypeShape::EvenOdd) { FillRule::EvenOdd } else { FillRule::NonZero };
            }
            (n.visible, n.locked) = (true, false);
            if hidden {
                self.hidden_ids.extend(apart.iter().map(|a| a.id).chain([n.id]));
            }
        }
        let combined = !matches!(shape, TypeShape::United | TypeShape::Beside);
        // Under the even-odd rule text objects cut each other too, as the paths cut them.
        let uncut = if matches!(shape, TypeShape::EvenOdd) { 1 } else { members.len() };
        if let TypeShape::Wound { cut, added } = shape {
            for (path, mode) in [(cut, ShapeMode::Exclude), (added, ShapeMode::Add)].into_iter().filter(|(path, _)| !path.is_empty()) {
                let mut n =
                    Node::new(self.doc.alloc_id(), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false });
                n.extras_mut().shape_mode = mode;
                if let Some(paths) = &paths {
                    super::perspective::take_plane(&mut n, paths);
                }
                self.count_copies(self.copy_weight(&n, 1))?;
                if hidden {
                    self.hidden_ids.insert(n.id);
                }
                members.push(n);
            }
        } else if matches!(shape, TypeShape::United) && paths.as_ref().is_some_and(|n| n.children().is_some_and(|c| c.iter().all(|c| is_path(c)))) {
            self.paths_apart(paths, hidden, &mut members)?;
        } else {
            members.extend(paths);
            if combined {
                for n in members.iter_mut().skip(uncut) {
                    n.extras_mut().shape_mode = ShapeMode::Exclude;
                }
            }
        }
        let mut group = self.new_node(NodeKind::Group { children: members.into_iter().map(Arc::new).collect(), clip: false }, gs);
        (group.opacity, group.blend, group.isolate, group.knockout_shape) = look;
        if combined {
            group.extras_mut().compound_shape = true;
        }
        if !paint.is_empty() {
            self.type_paints.insert(group.id, paint);
        }
        Ok(group)
    }

    /// Take `look`, the transparency that the members of a compound path were all painted with ([`Self::painted_look`]), off
    /// them: `types`, the paths `rest`, and what paints apart in `order`. It is that of the compound path until another is
    /// written after it, as for one of paths ([`Self::compound`]). None, with nothing taken, when the members differ, the
    /// type has its transparency from a container in the compound path, or something that paints apart was painted with
    /// another one: each then keeps its own, so that none is over another.
    fn take_painted_look(&mut self, look: Option<PartState>, types: &mut [Node], rest: &mut [Node], order: &mut [PaintedPart]) -> PartState {
        let apart = order.iter_mut().filter_map(|part| if let PaintedPart::Apart(n) = part { Some(n.as_mut()) } else { None });
        let mut apart: Vec<&mut Node> = apart.collect();
        let Some(look) = look.filter(|look| apart.iter().all(|n| self.is_all_painted_as(n, *look))) else {
            if !apart.is_empty() {
                for n in types {
                    self.type_looks.remove(&n.id);
                }
            }
            return NO_TRANSPARENCY;
        };
        for n in types.iter_mut().chain(rest) {
            clear_look(n);
        }
        for n in &mut apart {
            each_plain_part(n, &mut |n| {
                let has_it = look_of(n) == look;
                if has_it {
                    give_look(n, NO_TRANSPARENCY);
                }
                has_it
            });
        }
        look
    }

    /// The one transparency that `parts`, type that clips and other type and paths, also in groups
    /// ([`Self::is_all_painted_as`]), were all painted with. `None` when they differ, when type has its transparency from a
    /// container, or without type that clips.
    fn painted_look<'n>(&self, mut parts: impl Iterator<Item = &'n Node> + Clone) -> Option<PartState> {
        let look = self.first_type_look(parts.clone().find(|n| self.is_type_member(n))?)?;
        parts.all(|n| self.is_all_painted_as(n, look)).then_some(look)
    }

    /// Is `n` type, or the group that stands for it under a second opacity mask ([`Self::group_masked`]), that has the
    /// transparency `look`, and was it painted with that?
    fn is_painted_as(&self, n: &Node, look: PartState) -> bool {
        look_of(n) == look && self.type_looks.get(&n.id) == Some(&look)
    }

    /// Add the paths of the compound path `paths` to `members`, each subpath as a clipping path of its own that paints
    /// nothing, on its path's plane, so that none of them cancels another one's area. An error past the limit of objects.
    fn paths_apart(&mut self, paths: Option<Node>, hidden: bool, members: &mut Vec<Node>) -> Result<(), String> {
        let children = paths.as_ref().and_then(Node::children).into_iter().flatten();
        for c in children {
            for (i, s) in c.path_data().into_iter().flat_map(|p| &p.subpaths).enumerate() {
                let kind = NodeKind::Path { path: PathData::single(s.clone()), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
                let n = if i == 0 {
                    let mut n = Node::clone(c);
                    clear_paint(&mut n);
                    n.kind = kind;
                    n
                } else {
                    self.count_copies(1)?;
                    let mut n = Node::new(self.doc.alloc_id(), kind);
                    super::perspective::take_plane(&mut n, c);
                    n
                };
                if hidden {
                    self.hidden_ids.insert(n.id);
                }
                members.push(n);
            }
        }
        Ok(())
    }

    /// Move what `n`, a member of a clipping path made of type and paths, paints to `paint`, as objects of their own that
    /// are shown and locked as `gs` says. `apart`: the fills already read apart from it, which are under its own. Counts the
    /// copies toward the objects read; an error past the limit. A drawn look kept for `n` ([`Reader::masked_looks`]) is
    /// dropped: it draws that paint too. The characters of a linked text object, which its group `n` stands for, are laid out
    /// through frames of their own in each copy ([`Self::thread_copied_story`]).
    pub(super) fn take_type_paint(
        &mut self,
        n: Option<&mut Node>,
        apart: Option<&Node>,
        paint: &mut TypePaint,
        gs: &GState,
        hidden: bool,
    ) -> Result<(), String> {
        let Some(n) = n else { return Ok(()) };
        paint.under.extend(apart.cloned());
        self.masked_looks.remove(&n.id);
        // As in [`Self::fill_apart`].
        let inside = self.nesting() + 4;
        let mut parts = n.clip_paint();
        let areas = if self.linked_type_in(n).is_some() { n.children().map_or(1, Vec::len) } else { 1 };
        let is_story = areas > 1;
        if is_story {
            for frame in n.children().into_iter().flatten() {
                self.masked_looks.remove(&frame.id);
            }
            parts.fill = parts.fill.map(|_| story_part(n, |frame| frame.clip_paint().fill));
            parts.stroke = parts.stroke.map(|_| story_part(n, |frame| frame.clip_paint().stroke));
        }
        for (part, to) in [(parts.background, &mut paint.behind), (parts.fill, &mut paint.under), (parts.stroke, &mut paint.over)] {
            let Some(read) = part else { continue };
            self.count_copies(self.copy_weight(&read, areas))?;
            let mut part = self.copy_of(&read);
            if let Some(origin) = gs.lock_origin.filter(|_| gs.locked) {
                self.lock_origins.insert(part.id, origin);
            }
            self.copy_slots(&read, &mut part, false, inside);
            if is_story {
                self.thread_copied_story(&mut part);
            }
            part.set_clipping_path(false);
            // The name, the attributes and the text wrap stay with the clipping path.
            part.name = None;
            if let Some(extras) = part.extras_if_any() {
                (extras.attrs, extras.wrap) = (None, None);
            }
            for c in part.children_mut().into_iter().flatten() {
                Arc::make_mut(c).set_clipping_path(false);
            }
            (part.visible, part.locked) = (!gs.hidden, gs.locked);
            if hidden {
                part.walk(&mut |p| {
                    self.hidden_ids.insert(p.id);
                });
            }
            to.push(part);
        }
        clear_paint(n);
        if is_story {
            if n.extras().clip_pieces {
                n.extras_mut().clip_pieces = false;
            }
            for frame in n.children_mut().into_iter().flatten() {
                clear_paint(Arc::make_mut(frame));
            }
        }
        Ok(())
    }

    /// Thread the frames of `part`, a copy of the group of a linked text object's frames ([`Self::linked_type_group`]) that
    /// paints beside it: the story flows through them as through the frames it was copied from. They are known as frames of
    /// linked type too ([`Reader::linked_clips`]). The names, the attributes and the text wrap stay with the clipping path.
    /// The frames that paint behind the letters are paths, which have no story.
    fn thread_copied_story(&mut self, part: &mut Node) {
        let mut frames = vec![];
        // The group holds the story's first frame last.
        for frame in part.children_mut().into_iter().flatten().rev() {
            let frame = Arc::make_mut(frame);
            frame.name = None;
            if let Some(extras) = frame.extras_if_any() {
                (extras.attrs, extras.wrap) = (None, None);
            }
            if is_type(frame) {
                frames.push(frame.id);
            }
        }
        if let [first, _, ..] = frames.as_slice() {
            self.linked_clips.extend(frames.iter().map(|id| (*id, *first)));
            self.doc.text_threads.push(frames);
        }
    }

    /// `children` of a container at depth `at`, their clipping path first when `clip`, with what that path paints where it
    /// is one made of type and paths ([`Self::type_compound`]) → the children and whether they clip. Fills are under the
    /// art and clipped with it. The frame of area type is under all that and strokes are over it, neither clipped, so the
    /// clipped art is then a clipping group of its own between them. A layer that holds layers, which can't be in a group,
    /// clips all of it instead. Where that group is too deep for the document, the type doesn't clip, with a warning. An
    /// error past the limit of objects.
    fn with_type_paint(&mut self, mut children: Vec<Arc<Node>>, clip: bool, at: usize) -> Result<(Vec<Arc<Node>>, bool), String> {
        let Some(shape) = children.first().filter(|_| clip) else { return Ok((children, clip)) };
        let mut paint = self.type_paint_of(shape)?;
        if children.iter().any(|n| matches!(n.kind, NodeKind::Layer { .. })) {
            paint.behind.append(&mut paint.under);
            paint.under = std::mem::take(&mut paint.behind);
            children.extend(std::mem::take(&mut paint.over).into_iter().map(Arc::new));
        }
        children.splice(1..1, paint.under.into_iter().map(Arc::new));
        if paint.behind.is_empty() && paint.over.is_empty() {
            return Ok((children, true));
        }
        let too_deep = at + 1 + deepest(children.iter().map(|n| (0, n.as_ref())), &self.linked_clips) > vectorcraft_doc::MAX_DEPTH;
        let mut out: Vec<Arc<Node>> = paint.behind.into_iter().map(Arc::new).collect();
        if too_deep {
            self.type_unclipped();
            out.append(&mut children);
        } else {
            // A layer's ruler guides are looked for right in it.
            let (guides, children): (Vec<_>, Vec<_>) = children.into_iter().partition(|n| self.ruler_guides.contains_key(&n.id));
            out.extend(guides);
            out.push(Arc::new(self.joined(NodeKind::Group { children, clip: true })));
        }
        out.extend(paint.over.into_iter().map(Arc::new));
        Ok((out, false))
    }

    /// What the clipping path `shape` paints apart from it, taken out of [`Reader::type_paints`], with the transparency,
    /// the opacity mask, the plane and the state (hidden, locked) that the file gives the compound path after its end.
    /// Nothing for any other clipping path. An error past the limit of objects.
    pub(super) fn type_paint_of(&mut self, shape: &Node) -> Result<TypePaint, String> {
        let Some(mut paint) = self.type_paints.remove(&shape.id) else { return Ok(TypePaint::default()) };
        let transparency = (paint.before != Some(look_of(shape))).then(|| look_of(shape));
        // The clipping path's has that of its last path in it, unless one written after it took its place. Each object gets
        // those of the containers over its own, without the path's.
        let containers = paint.containers.iter().copied().reduce(with_transparency).filter(|_| paint.before.is_some());
        for n in paint.behind.iter_mut().chain(&mut paint.under).chain(&mut paint.over) {
            if let Some(containers) = containers {
                if containers != NO_TRANSPARENCY {
                    each_plain_part(n, &mut |n| {
                        self.type_looks.remove(&n.id);
                        false
                    });
                }
                take_transparency(n, containers);
            } else if let Some(transparency) = transparency {
                each_plain_part(n, &mut |n| {
                    // One around it is over the one it has now.
                    self.type_looks.remove(&n.id);
                    let own = paint.own.contains(&n.id);
                    if own {
                        // The new one replaces the clipping path's own.
                        give_look(n, NO_TRANSPARENCY);
                    }
                    own
                });
                take_transparency(n, transparency);
            }
            n.visible &= shape.visible;
            n.locked |= shape.locked;
            if let Some(shown) = self.own_states.get(&shape.id).copied() {
                let shown = shown && self.own_states.get(&n.id).copied().unwrap_or(true);
                self.own_states.insert(n.id, shown);
            }
            super::perspective::take_plane(n, shape);
            if let Some(mask) = &shape.extras().mask {
                self.mask_painted_part(n, mask, &mut paint.own)?;
            }
        }
        Ok(paint)
    }

    /// Give `n` a copy of the opacity mask `mask` of an object it was taken out of, over its own. A disabled one leaves its
    /// own. An error past the limit of objects.
    fn add_mask(&mut self, n: &mut Node, mask: &OpacityMask) -> Result<(), String> {
        let own = n.extras().mask.clone();
        if mask.disabled && own.is_some() {
            return Ok(());
        }
        self.count_copies(self.copy_weight(&mask.art, 1).saturating_add(1))?;
        let mut art = self.copy_of(&mask.art);
        // Under the object and the groups that it and the art can go in here and in the clipped art.
        self.copy_slots(&mask.art, &mut art, true, self.nesting() + 6);
        // With a mask of its own, the object shows where both do. A mask that shows what is outside its art, or that is
        // inverted, would show the object where the other one hides that art: each is then on an object of its own.
        if own.is_some() && (!mask.clip || mask.invert) {
            self.group_masked(n);
        } else if own.is_some() {
            // A drawn look kept for the art ([`Reader::masked_looks`]) has no part of the object's own mask, so that goes
            // on a group around it.
            if art.extras().mask.is_some() || self.masked_looks.contains_key(&art.id) {
                art = self.joined(NodeKind::Group { children: vec![Arc::new(art)], clip: false });
            }
            art.extras_mut().mask = own;
        }
        n.extras_mut().mask = Some(Box::new(OpacityMask { art: Arc::new(art), ..mask.clone() }));
        Ok(())
    }

    /// Give the paint `n` a mask. A group made for that ([`Self::group_masked`]) stands for it in `own`, so that its
    /// transparency, which the group has, can be replaced there.
    fn mask_painted_part(&mut self, n: &mut Node, mask: &OpacityMask, own: &mut HashSet<NodeId>) -> Result<(), String> {
        let is_own = own.remove(&n.id);
        self.add_mask(n, mask)?;
        if is_own {
            own.insert(n.id);
        }
        Ok(())
    }

    /// Put `n`, which has an opacity mask, in a group that another mask can go on. The group has the transparency of `n`, and
    /// stands for it in [`Reader::type_looks`] and, as one of [`Reader::masked_types`], where it gets another one.
    fn group_masked(&mut self, n: &mut Node) {
        let look = look_of(n);
        give_look(n, NO_TRANSPARENCY);
        let mut group = self.joined(NodeKind::Group { children: vec![Arc::new(n.clone())], clip: false });
        give_look(&mut group, look);
        group.locked = n.locked;
        self.lock_origins.replace(group.id, n);
        if let Some(painted) = self.type_looks.remove(&n.id) {
            self.type_looks.insert(group.id, painted);
            self.masked_types.insert(group.id);
        }
        if self.hidden_ids.contains(&n.id) {
            self.hidden_ids.insert(group.id);
        }
        *n = group;
    }

    /// The nodes of a container whose clipping paths are too many to nest, with the type among the clipping paths `clip` no
    /// clipping path but art in its place, with its paint, and the indexes of the clipping paths left. The paths beside type
    /// in a compound clipping path still clip, without the type ([`take_deep_type`]). `rest`: the other nodes. Where no
    /// clipping path is type, those that can stop clipping do ([`Reader::spare_clips`]). `None` when there are none of either;
    /// a group of linked type doesn't count ([`Self::without_linked_type_clips`]). An error past the limit of objects.
    fn without_type_clips(&mut self, mut clip: Vec<Indexed>, mut rest: Vec<Indexed>) -> Result<Option<NodesAndClips>, String> {
        let is_path = |n: &Node| !holds_type(n) || self.linked_type_in(n).is_some();
        let mut clips: HashSet<usize> = clip.iter().filter(|(_, n)| is_path(n)).map(|(i, _)| *i).collect();
        let every = clip.len();
        if clips.len() == every && !clip.iter().any(|(_, n)| self.type_paints.contains_key(&n.id)) {
            clips = clip.iter().filter(|(_, n)| !self.spare_clips.contains(&n.id)).map(|(i, _)| *i).collect();
            if clips.len() == every {
                return Ok(None);
            }
            self.skipped += 1;
            self.warn_once_shown(PATHS_NOT_CLIPPED);
        } else {
            self.type_unclipped();
        }
        // The clipping paths made of paths and type, which are paths once the type is out of them.
        let mixed: HashSet<usize> = clip.iter().filter(|(i, n)| !clips.contains(i) && self.holds_type_and_paths(n)).map(|(i, _)| *i).collect();
        // A marked path among the art would be the group's clipping path in place of an unmarked one, such as a compound path.
        for (_, n) in clip.iter_mut().filter(|(i, _)| !clips.contains(i) && !mixed.contains(i)) {
            n.set_clipping_path(false);
        }
        clip.append(&mut rest);
        clip.sort_unstable_by_key(|(i, _)| *i);
        let (mut kids, mut left, mut copies) = (Vec::with_capacity(clip.len()), Vec::with_capacity(clips.len()), 0);
        for (i, mut n) in clip {
            let paint = self.type_paint_of(&n)?;
            kids.extend(paint.behind.into_iter().chain(paint.under));
            let mut types = None;
            if mixed.contains(&i) {
                let mut ids = std::mem::take(&mut self.legacy_slot_ids);
                types = take_deep_type(&mut n, false, (&self.linked_clips, &|id| self.slot_weight(id, true)), &mut ids, &mut copies);
                self.legacy_slot_ids = ids;
                self.spare_clips.insert(n.id);
            }
            if clips.contains(&i) || types.is_some() {
                left.push(kids.len());
            }
            kids.push(n);
            kids.extend(types.into_iter().flatten().map(Arc::unwrap_or_clone));
            kids.extend(paint.over);
        }
        self.count_copies(copies)?;
        Ok(Some((kids, left)))
    }

    /// Is `n` a clipping path made of type and paths ([`Self::type_compound`]), not of type alone?
    fn holds_type_and_paths(&self, n: &Node) -> bool {
        let typed = |c: &Arc<Node>| is_type(c) || holds_frames(c, &self.linked_clips);
        let NodeKind::Group { children, clip: false } = &n.kind else { return false };
        children.iter().any(typed) && !children.iter().all(typed)
    }

    /// The slots of a look's type that [`Self::ungrouped_members`] drops from `kids`, a compound path's, in a
    /// symbol's definition (none elsewhere). A dropped opacity mask with such a slot leaves the
    /// symbol out.
    fn symbol_look_slots(&mut self, kids: &[Node]) -> Vec<Arc<Node>> {
        let mut slots = vec![];
        if self.symbol.is_some() {
            for k in kids {
                if dropped_look_slots(k, &mut slots) {
                    self.left_out_of_symbol();
                }
            }
        }
        slots
    }

    /// Note each object that [`Self::ungrouped_members`] or [`take_type`] takes out of a group of non-native art in `kids`
    /// as such art itself, since the group it is known by goes, and so the opacity mask's art of a group in
    /// it, as [`take_type`] keeps such a group for its type.
    pub(super) fn note_ungrouped(&mut self, kids: &[Node]) {
        fn note(n: &Node, held: Option<&ForeignColors>, known: &mut HashMap<NodeId, Foreign>) {
            let own = match known.get(&n.id) {
                Some(Foreign::Members(colors)) => Some(colors.clone()),
                _ => None,
            };
            // The opacity mask of the group the art came in as is the file's own.
            let inner = own.is_none();
            let held = own.as_ref().or(held);
            if let NodeKind::Group { children, clip: false } = &n.kind {
                if let (true, Some(colors), Some(mask)) = (inner, held, &n.extras().mask) {
                    known.insert(mask.art.id, Foreign::Whole(colors.clone()));
                }
                children.iter().for_each(|c| note(c, held, known));
            } else if let Some(colors) = held {
                known.insert(n.id, Foreign::Whole(colors.clone()));
            }
        }
        if !self.foreign_groups.is_empty() {
            kids.iter().for_each(|n| note(n, None, &mut self.foreign_groups));
        }
    }

    /// Note whether `member`, taken out of the compound path `compound` ([`Self::without_nested_compounds`]), is
    /// non-native art: all of it when all of the compound path is, and the paint a path gets from it when that is.
    pub(super) fn note_nested_paint(&mut self, compound: &Node, member: &Node) {
        let is_path = matches!(member.kind, NodeKind::Path { .. });
        let whole = matches!(self.foreign_groups.get(&member.id), Some(Foreign::Whole(_)));
        match self.foreign_groups.get(&compound.id) {
            Some(Foreign::Whole(colors)) => {
                let art = Foreign::Whole(colors.clone());
                self.foreign_groups.insert(member.id, art);
            }
            Some(Foreign::Paint(colors)) if is_path => {
                let colors = colors.clone();
                self.foreign_groups.insert(member.id, if whole { Foreign::Whole(colors) } else { Foreign::Paint(colors) });
            }
            None if is_path => {
                self.foreign_groups.remove(&member.id);
            }
            _ => {}
        }
    }

    /// The compound path of `kids`, painted and made transparent as its subpaths say. `hidden`: it
    /// is itself on `%_` lines. Since it paints its subpaths, callers first take the drawn looks kept
    /// for them with [`Self::take_parts_look`] or [`Self::parts_beside_drawn`].
    pub(super) fn compound(&mut self, mut kids: Vec<Node>, gs: &GState, hidden: bool) -> Option<Node> {
        // The compound path's paint is its last path's (a gradient's instance wraps only
        // that one); the last painted one, should the last have none. A copy on `%_` lines isn't
        // drawn, so in a compound path that isn't on such lines itself its paint counts only when
        // no other path has one.
        let painted = |k: &&Node| !k.appearance.items.is_empty();
        let drawn = kids.iter().rev().filter(|k| hidden || !self.hidden_ids.contains(&k.id)).find(painted);
        let shown = drawn.or_else(|| kids.iter().rev().find(painted)).or(kids.last())?;
        let (appearance, transparency, rule) = (shown.appearance.clone(), look_of(shown), path_rule(shown));
        let foreign = match self.foreign_groups.get(&shown.id) {
            Some(Foreign::Whole(colors) | Foreign::Paint(colors)) => Some(Foreign::Paint(colors.clone())),
            Some(Foreign::Members(_)) | None => None,
        };
        for k in &mut kids {
            (k.opacity, k.blend, k.isolate, k.knockout_shape) = NO_TRANSPARENCY;
            k.visible = true;
            k.locked = false;
        }
        let mut n = self.new_node(NodeKind::Compound { children: kids.into_iter().map(Arc::new).collect(), rule }, gs);
        n.appearance = appearance;
        (n.opacity, n.blend, n.isolate, n.knockout_shape) = transparency;
        self.foreign_groups.extend(foreign.map(|art| (n.id, art)));
        Some(n)
    }

    /// How deep in the document the objects the open frames hold are, less one: a dictionary adds no level, and an
    /// opacity mask's art is two under the frames around the object it masks.
    pub(super) fn nesting(&self) -> usize {
        self.frames
            .iter()
            .map(|f| match f.kind {
                Kind::Obj(_) => 0,
                Kind::Mask => 2,
                _ => 1,
            })
            .sum()
    }

    /// `kids` with the clipping paths among them (indexes `clips`) first → the children and whether they clip.
    ///
    /// Several clipping paths in a clipping group or a layer clip to their intersection, as each `W` reduces the clip
    /// set by the ones before it: each clipping path after the first clips a clipping group nested in the one before
    /// it, and the innermost one holds the art. As with one clipping path, every object in the group is clipped by all
    /// of them, wherever it is written. The fill of a compound clipping path read apart from it (`clip_fills`) stays at
    /// its path's level. In a compound path (`union`), several clipping paths are one compound path. `at`: how deep the
    /// group or layer made of them is in the document.
    fn clip_first(&mut self, kids: Vec<Node>, clips: &[usize], union: bool, at: usize) -> Result<(Vec<Arc<Node>>, bool), String> {
        let (kids, clips) = if union { (kids, clips.to_vec()) } else { self.group_linked_type(kids, clips, at) };
        let clips = clips.as_slice();
        if union || clips.len() < 2 {
            let (children, clip) = self.clip_union(kids, clips)?;
            return self.with_type_paint(children, clip, at);
        }
        let clips: std::collections::HashSet<usize> = clips.iter().copied().collect();
        let (clip, rest): (Vec<Indexed>, Vec<Indexed>) = kids.into_iter().enumerate().partition(|(i, _)| clips.contains(i));
        let levels: Vec<usize> = rest.iter().map(|(i, n)| self.clip_level(&clip, *i, n)).collect();
        // Each nested clipping group adds a level over the nodes placed in it, the clipping paths included. Past the
        // document's limit, the document would merge the deepest groups and drop their clipping paths. Recover
        // with one path for their common area only when the replacement and surviving art fit. Refuse paths with
        // paint other than one fill they all share, effects, unsupported or inconclusive geometry, and output that is
        // still too deep. The opacity masks of linked type don't count, as in [`Self::group_linked_type`].
        let placed = rest.iter().zip(&levels).map(|((_, n), k)| (*k, n));
        let deepest_level = deepest(placed.chain(clip.iter().enumerate().map(|(k, (_, n))| (k, n))), &self.linked_clips);
        // Recovery replaces every compound clip with a path and keeps only the first clip's
        // opacity mask. Its discarded members do not contribute to the output depth.
        let replacement_depth = clip.first().and_then(|(_, n)| n.extras().mask.as_ref()).map_or(1, |m| 1 + depth(&m.art));
        // Clipping paths that share one fill keep the first path whole, painted, beside a group that holds a path of
        // their common area and the art.
        let rest_depth = deepest(rest.iter().map(|(_, n)| (0, n)), &self.linked_clips);
        let output_depth = match clip.first() {
            Some((_, first)) if !first.appearance.items.is_empty() => depth(first).max(1 + rest_depth.max(1)),
            _ => replacement_depth.max(rest_depth),
        };
        if at + deepest_level > MAX_DEPTH || at + deepest_level > vectorcraft_doc::MAX_DEPTH {
            // What a path paints apart from it, such as type beside it, has no place in one path for their common area.
            let paints_apart = clip.iter().any(|(_, n)| self.type_paints.contains_key(&n.id));
            let fits = !paints_apart && at + output_depth <= vectorcraft_doc::MAX_DEPTH;
            let has_type = paints_apart || clip.iter().any(|(_, n)| holds_type(n));
            // Without any type, some paths can stop clipping.
            let can_leave = has_type || clip.iter().any(|(_, n)| self.spare_clips.contains(&n.id));
            let kept = (can_leave || !self.linked_clips.is_empty()).then(|| (clip.clone(), rest.clone()));
            if let Some(one) = fits.then(|| self.clip_intersection(clip, rest)).flatten() {
                self.warn(CLIPS_COMBINED);
                return Ok(one);
            }
            // Type has no common area with a path: without it as a clipping path, what is left can fit.
            let (clip, rest) = kept.ok_or(CLIPS_TOO_DEEP)?;
            let types = can_leave.then(|| (clip.clone(), rest.clone()));
            let left = match self.without_linked_type_clips(clip, rest, at)? {
                Some(left) => {
                    self.type_unclipped();
                    Some(left)
                }
                None => types.map(|(clip, rest)| self.without_type_clips(clip, rest)).transpose()?.flatten(),
            };
            let (kids, clips) = left.ok_or(CLIPS_TOO_DEEP)?;
            return self.clip_first(kids, &clips, union, at);
        }
        // Each level: its clipping path, the fills read apart from it, which paint under the art they clip, then the art.
        let mut fills_at: Vec<Vec<Node>> = clip.iter().map(|_| Vec::new()).collect();
        let mut art_at: Vec<Vec<Node>> = clip.iter().map(|_| Vec::new()).collect();
        for ((_, n), k) in rest.into_iter().zip(levels) {
            let at = if self.clip_fills.contains(&n.id) { &mut fills_at } else { &mut art_at };
            if let Some(v) = at.get_mut(k) {
                v.push(n);
            }
        }
        let mut children: Vec<Arc<Node>> = Vec::new();
        let mut levels = clip.into_iter().map(|(_, n)| n).zip(fills_at.into_iter().zip(art_at)).rev().peekable();
        while let Some((path, (fills, art))) = levels.next() {
            let mut inner: Vec<Arc<Node>> = Vec::with_capacity(fills.len() + art.len() + children.len() + 1);
            inner.push(Arc::new(path));
            inner.extend(fills.into_iter().chain(art).map(Arc::new));
            inner.append(&mut children);
            if levels.peek().is_none() {
                return self.with_type_paint(inner, true, at);
            }
            // The group of this level, and what type paints beside it, are all a level under the next one's.
            let (inner, clip) = self.with_type_paint(inner, true, 0)?;
            children = if clip { vec![Arc::new(self.joined(NodeKind::Group { children: inner, clip: true }))] } else { inner };
        }
        Ok((children, false))
    }

    /// How many of the clipping paths `clip` nest over the node `n` of their container, at index `i`, less one: a fill read
    /// apart follows its clipping path, and the art goes in the innermost level.
    fn clip_level(&self, clip: &[Indexed], i: usize, n: &Node) -> usize {
        let over = if self.clip_fills.contains(&n.id) { clip.partition_point(|(c, _)| *c < i) } else { clip.len() };
        over.saturating_sub(1)
    }

    /// `kids` and the clipping paths among them (indexes `clips`) with the frames of each linked text object used as a
    /// mask as one clipping path, a plain group in the place of the lowest frame: it clips to the letters of all of them.
    /// Where such a group would be too deep for the document in a container at depth `at`, the document would clip to
    /// one frame alone, so linked type doesn't clip there, with a warning.
    fn group_linked_type(&mut self, kids: Vec<Node>, clips: &[usize], at: usize) -> (Vec<Node>, Vec<usize>) {
        let thread_of = |i: usize| kids.get(i).and_then(|n| self.linked_clips.get(&n.id)).copied();
        let threads: HashSet<NodeId> =
            if self.linked_clips.is_empty() { HashSet::new() } else { clips.iter().filter_map(|&i| thread_of(i)).collect() };
        if threads.is_empty() {
            return (kids, clips.to_vec());
        }
        let others: Vec<usize> = clips.iter().copied().filter(|&i| thread_of(i).is_none()).collect();
        // A group adds a level over its frames. The levels that other clipping paths add are checked where they nest
        // ([`Self::clip_first`]). The art of the frames' opacity masks can be too deep: the document leaves the mask out
        // and the letters still clip, with a warning where the type is painted ([`Self::unclip_deep_linked_type`]).
        if at + 2 > vectorcraft_doc::MAX_DEPTH {
            self.type_unclipped();
            return (kids, others);
        }
        let clips: HashSet<usize> = clips.iter().copied().collect();
        // An empty place holds the group of a linked text object, whose frames are taken out of `kids`.
        let mut out: Vec<Option<Node>> = Vec::with_capacity(kids.len());
        let mut out_clips = Vec::with_capacity(others.len() + threads.len());
        let mut linked: HashMap<NodeId, (usize, Vec<Node>)> = HashMap::new();
        for (i, kid) in kids.into_iter().enumerate() {
            if clips.contains(&i) {
                if let Some(thread) = self.linked_clips.get(&kid.id) {
                    let (_, frames) = linked.entry(*thread).or_insert_with(|| {
                        out.push(None);
                        (out.len() - 1, Vec::new())
                    });
                    frames.push(kid);
                    continue;
                }
                out_clips.push(out.len());
            }
            out.push(Some(kid));
        }
        let mut groups: Vec<(usize, Vec<Node>)> = linked.into_values().collect();
        groups.sort_unstable_by_key(|(place, _)| *place);
        for (place, frames) in groups {
            if let Some(empty) = out.get_mut(place) {
                *empty = Some(self.linked_type_group(frames));
            }
            out_clips.push(place);
        }
        (out.into_iter().flatten().collect(), out_clips)
    }

    /// The first frame of the linked text object whose frames `n` is the group of ([`Self::linked_type_group`]).
    pub(super) fn linked_type_in(&self, n: &Node) -> Option<NodeId> {
        n.children()?.first().and_then(|frame| self.linked_clips.get(&frame.id)).copied()
    }

    /// Take apart the groups of linked type used as a mask that are too deep for the document after all, for a mask over
    /// several layers or an outer clipping path added a level around them since [`Self::group_linked_type`]: their type
    /// doesn't clip, with a warning. An error past the limit of objects.
    pub(super) fn unclip_deep_linked_type(&mut self) -> Result<(), String> {
        if self.linked_clips.is_empty() {
            return Ok(());
        }
        let mut copies = 0;
        let mut layers = std::mem::take(&mut self.doc.layers);
        let any = self.unclip_linked_type_in(layers.iter_mut().map(Arc::make_mut), 1, &mut copies);
        self.doc.layers = layers;
        if any {
            self.type_unclipped();
        }
        self.count_copies(copies)
    }

    /// [`unclip_linked_type`] for each of `art`, all at depth `level` → whether there was such type in any.
    fn unclip_linked_type_in<'n>(&mut self, art: impl Iterator<Item = &'n mut Node>, level: usize, copies: &mut usize) -> bool {
        let mut ids = std::mem::take(&mut self.legacy_slot_ids);
        let beside = |id: NodeId| self.slot_weight(id, true);
        let mut any = false;
        for n in art {
            any |= unclip_linked_type(n, level, (&self.linked_clips, &beside), &mut ids, copies);
        }
        self.legacy_slot_ids = ids;
        any
    }

    /// Warn when painted frames of linked type used as a mask keep an opacity mask whose art is too deep, which the document
    /// leaves out. The levels are final once [`Self::settle_waiting_groups`] has taken out the groups that stand for a
    /// layer's art.
    pub(super) fn note_lost_type_masks(&mut self) {
        if self.linked_clips.is_empty() {
            return;
        }
        let mut depths = HashMap::new();
        if self.doc.layers.iter().any(|layer| loses_type_mask(layer, 1, &self.linked_clips, &mut depths)) {
            self.skipped += 1;
            self.warn(TYPE_MASK_LEFT_OUT);
        }
    }

    /// Make the asset members that name a group its type replaced (`legacy_slot_ids`) name that type.
    pub(super) fn name_legacy_assets(&mut self) {
        if !self.shared_type_stand_ins.is_empty() && self.assets.listed_members().any(|id| self.shared_type_stand_ins.contains(id)) {
            self.warn(SHARED_TYPE_ASSET);
        }
        for id in self.assets.members_mut() {
            if let Some(slot) = self.legacy_slot_ids.get(id) {
                *id = *slot;
            }
        }
    }

    /// The clipping paths `clip` and the other nodes `rest` of a container at depth `at` whose clipping groups would be too
    /// deep, with groups of linked type used as a mask taken apart: those in the art that are too deep under one clipping
    /// path, and those in a clipping path with other parts that are too deep there ([`Self::take_deep_linked_members`]).
    /// Without the second kind, those among the clipping paths that don't fit ([`Self::linked_type_that_fits`]), or else
    /// those in the art that are too deep under all the clipping paths, or else all of the second kind. And the indexes of
    /// the clipping paths left. `None` when there is none, and an error past the limit of objects.
    fn without_linked_type_clips(&mut self, mut clip: Vec<Indexed>, mut rest: Vec<Indexed>, at: usize) -> Result<Option<NodesAndClips>, String> {
        let mut copies = 0;
        // Under one clipping path the art is a level under the container. Type too deep there can't clip in any case, and
        // the art goes less deep without its clip. Two paths can still be read as one, so more levels aren't sure here.
        let mut any = self.unclip_linked_type_in(rest.iter_mut().map(|(_, n)| n), at + 1, &mut copies);
        // What fits is found anew once such type is out of the clipping paths.
        let mut apart = self.take_deep_linked_members(&mut clip, at, &mut copies);
        any |= !apart.is_empty();
        let fits = apart.is_empty().then(|| self.linked_type_that_fits(&clip, &rest, at));
        let leaves = |i: &usize| fits.as_ref().is_some_and(|fits| !fits.contains(i));
        any |= clip.iter().any(|(i, n)| self.linked_type_in(n).is_some() && leaves(i));
        if !any {
            // The art goes in the innermost clipping group ([`Self::clip_first`]), a level under it.
            let level = at + clip.len();
            any = self.unclip_linked_type_in(rest.iter_mut().map(|(_, n)| n), level, &mut copies);
        }
        if !any {
            // The art is too deep under them all. Paths can be read as one clipping path, which type beside them can't.
            apart = self.take_deep_linked_members(&mut clip, vectorcraft_doc::MAX_DEPTH, &mut copies);
        }
        if !any && apart.is_empty() {
            return Ok(None);
        }
        let clips: HashSet<usize> = clip.iter().map(|(i, _)| *i).collect();
        clip.append(&mut rest);
        clip.sort_unstable_by_key(|(i, _)| *i);
        let (mut kids, mut left) = (Vec::with_capacity(clip.len()), Vec::new());
        for (i, n) in clip {
            if !clips.contains(&i) {
                kids.push(n);
            } else if let Some(frames) = apart.remove(&i) {
                if let Some(frames) = frames {
                    left.push(kids.len());
                    kids.push(n);
                    kids.extend(frames.into_iter().map(Arc::unwrap_or_clone));
                } else {
                    let paint = self.type_paint_of(&n)?;
                    kids.extend(paint.behind.into_iter().chain(paint.under));
                    kids.push(n);
                    kids.extend(paint.over);
                }
            } else if self.linked_type_in(&n).is_some() && leaves(&i) {
                let mut ids = std::mem::take(&mut self.legacy_slot_ids);
                let frames = linked_type_frames(n, &|id| self.slot_weight(id, true), &mut ids, &mut copies);
                self.legacy_slot_ids = ids;
                kids.extend(frames.into_iter().map(Arc::unwrap_or_clone));
            } else {
                left.push(kids.len());
                kids.push(n);
            }
        }
        self.count_copies(copies)?;
        Ok(Some((kids, left)))
    }

    /// Take the groups of linked type out of the clipping paths `clip` of a container at depth `at` that hold them with other
    /// parts ([`Self::type_compound`]), where their frames are too deep under the clipping paths outside them. Linked type that
    /// is a clipping path itself doesn't count there: it can stop clipping. → what [`take_deep_type`] gives for each such
    /// clipping path, by its index. `copies`: as in [`linked_type_frames`].
    fn take_deep_linked_members(&mut self, clip: &mut [Indexed], at: usize, copies: &mut usize) -> HashMap<usize, Option<Vec<Arc<Node>>>> {
        let (mut apart, mut over) = (HashMap::new(), 0);
        for (i, n) in clip {
            if holds_frames(n, &self.linked_clips) {
                continue;
            }
            // Three levels: the clipping path, the group of the frames and a frame.
            if at + over + 3 > vectorcraft_doc::MAX_DEPTH && holds_linked_group(n, &self.linked_clips) {
                let mut ids = std::mem::take(&mut self.legacy_slot_ids);
                let frames = take_deep_type(n, false, (&self.linked_clips, &|id| self.slot_weight(id, true)), &mut ids, copies);
                self.legacy_slot_ids = ids;
                // With no part left it isn't a clipping path over the next ones.
                if frames.is_some() {
                    over += 1;
                    self.spare_clips.insert(n.id);
                }
                apart.insert(*i, frames);
            } else {
                over += 1;
            }
        }
        apart
    }

    /// The indexes of the groups of linked type used as a mask among the clipping paths `clip` of a container at depth `at`
    /// that can stay with everything else in the document's levels: from the outermost one in, each that leaves room for
    /// its frames, the other clipping paths and the art in `rest`. None when those don't fit without linked type either.
    fn linked_type_that_fits(&self, clip: &[Indexed], rest: &[Indexed], at: usize) -> HashSet<usize> {
        let (fills, art): (Vec<&Indexed>, Vec<&Indexed>) = rest.iter().partition(|(_, n)| self.clip_fills.contains(&n.id));
        // How far each clipping path goes down with the fills read apart from it, and whether it is linked type.
        let mut paths: Vec<(usize, bool)> =
            clip.iter().map(|(_, n)| (deepest([(0, n)], &self.linked_clips), self.linked_type_in(n).is_some())).collect();
        for (i, n) in fills {
            if let Some((levels, _)) = paths.get_mut(self.clip_level(clip, *i, n)) {
                *levels = (*levels).max(deepest([(0, n)], &self.linked_clips));
            }
        }
        // The clipping paths that can be over a node that goes `levels` down, `over` of them there already.
        let room = |levels: usize, over: usize| vectorcraft_doc::MAX_DEPTH.checked_sub(at + levels + over);
        let mut others = paths.iter().filter(|(_, linked)| !linked).count();
        // The most linked type that can clip outside each clipping path, for that path and what is inside it. One clipping
        // path adds no level over the art, for the container holds both.
        let art = deepest(art.into_iter().map(|(_, n)| (0, n)), &self.linked_clips);
        let Some(over_art) = room(art, others.saturating_sub(1)) else { return HashSet::new() };
        let mut least = if others == 0 { over_art + 1 } else { over_art };
        let mut most = vec![0; paths.len()];
        for (most, (levels, linked)) in most.iter_mut().zip(&paths).rev() {
            if !linked {
                others -= 1;
                let Some(over_path) = room(*levels, others) else { return HashSet::new() };
                least = least.min(over_path);
            }
            *most = least;
        }
        let mut fits = HashSet::new();
        for (((i, _), (levels, linked)), most) in clip.iter().zip(paths).zip(most) {
            if !linked {
                others += 1;
            } else if fits.len() < most && room(levels, others + fits.len()).is_some() {
                fits.insert(*i);
            }
        }
        fits
    }

    /// The frames of one linked text object used as a mask as one clipping path: a plain group, which clips to the
    /// letters of all its members. Only its shown members clip, so the group takes the frames' visibility and lock. The
    /// group of a story that is painted paints as its type does ([`vectorcraft_doc::NodeExtras::clip_pieces`]).
    pub(super) fn linked_type_group(&mut self, mut frames: Vec<Node>) -> Node {
        let painted = frames.iter().any(is_painted);
        let shown = frames.iter().all(|n| n.visible);
        let locked = frames.iter().any(|n| n.locked);
        let on_comment_lines = frames.iter().any(|n| self.hidden_ids.contains(&n.id));
        for n in &mut frames {
            (n.visible, n.locked) = (true, false);
        }
        let mut group = Node::new(self.doc.alloc_id(), NodeKind::Group { children: frames.into_iter().map(Arc::new).collect(), clip: false });
        (group.visible, group.locked) = (shown, locked);
        if painted {
            group.extras_mut().clip_pieces = true;
        }
        if on_comment_lines {
            self.hidden_ids.insert(group.id);
        }
        group
    }

    /// Clipping paths `clip` as one clipping path, the area they all cover, first, then the art `rest` they clip → the
    /// children and whether they clip. Clipping paths that all paint one opaque solid fill ([`one_fill`]) paint, nested,
    /// what the first one paints alone: each later path lies inside the ones before it. The first path then stays,
    /// painted, and clips a group of the common area and the art. `None` for guide clips, other painted clips,
    /// unsupported shapes or compound members, separately read fills, geometry effects, or refused checked geometry.
    /// While the color mode isn't known, a fill on the layers that waits for its black is taken as the black the others
    /// set, which [`Reader::finish`] checks against the mode; in a definition, `None` ([`super::with_known_black`]).
    fn clip_intersection(&mut self, mut clip: Vec<Indexed>, rest: Vec<Indexed>) -> Option<(Vec<Arc<Node>>, bool)> {
        if rest.iter().any(|(_, n)| self.clip_fills.contains(&n.id)) {
            return None;
        }
        let painted = clip.first().is_some_and(|(_, n)| !n.appearance.items.is_empty());
        // The mode the paths share a fill in counts only once they are read as one.
        let mut shared = None;
        if painted && !one_fill(&clip) {
            let mode = self.color_model.is_none().then(|| one_waiting_fill(&mut clip)).flatten()?;
            if self.subreader_depth > 0 {
                self.left_out_shared.add(mode);
                return None;
            }
            shared = Some(mode);
        }
        let mut outlines = Vec::with_capacity(clip.len());
        for (_, n) in &clip {
            if !painted && !n.appearance.items.is_empty() {
                return None;
            }
            outlines.push(clip_outline(n)?);
        }
        let mut outlines = outlines.into_iter();
        let mut area = outlines.next()?;
        let mut pairs_left = MAX_CLIP_PAIRS;
        for next in outlines {
            area = (clip_intersected(&area, &next, &mut pairs_left)?, FillRule::NonZero);
            if area.0.subpaths.is_empty() {
                break;
            }
        }
        let (area, _) = area;
        let mut clips = clip.into_iter().map(|(_, n)| n);
        let mut first = clips.next()?;
        let common = NodeKind::Path { path: area, rule: FillRule::NonZero, live: None, clipping: true, guide: false };
        if painted {
            shared.into_iter().for_each(|mode| self.clips_shared.add(mode));
            let inner = std::iter::once(self.joined(common)).chain(rest.into_iter().map(|(_, n)| n)).map(Arc::new).collect();
            let group = self.joined(NodeKind::Group { children: inner, clip: true });
            if let NodeKind::Path { clipping, .. } = &mut first.kind {
                *clipping = true;
            }
            return Some((vec![Arc::new(first), Arc::new(group)], true));
        }
        let mut one = first;
        one.kind = common;
        let children = std::iter::once(one).chain(rest.into_iter().map(|(_, n)| n)).map(Arc::new).collect();
        Some((children, true))
    }

    /// `kids` with the clipping paths among them (indexes `clips`) first, several as one compound
    /// path → the children and whether they clip.
    fn clip_union(&mut self, kids: Vec<Node>, clips: &[usize]) -> Result<(Vec<Arc<Node>>, bool), String> {
        let clips: std::collections::HashSet<usize> = clips.iter().copied().collect();
        let (mut clip, rest): (Vec<Indexed>, Vec<Indexed>) = kids.into_iter().enumerate().partition(|(i, _)| clips.contains(i));
        let mut fills = Vec::new();
        let clip_node = match clip.len() {
            0 => None,
            1 => clip.pop().map(|(_, n)| n),
            _ => {
                let rule = clip.first().map_or(FillRule::NonZero, |(_, n)| path_rule(n));
                // Each clipping path's fill is a path of its own, under the art it clips, as each one paints it. The
                // compound path keeps the clipping paths' stroke, opacity and blend mode when they all have the same ones,
                // and the isolation and knockout shape flags when they all have them: it has one appearance for all its paths.
                for (_, n) in &mut clip {
                    fills.extend(self.fill_apart(n)?);
                }
                // The compound path paints its paths, so none keeps a drawn look of its own.
                let whole = self.take_parts_look(&clip.iter().map(|(_, n)| n).collect::<Vec<_>>());
                let (isolate, shape) = (clip.iter().all(|(_, n)| n.isolate), clip.iter().all(|(_, n)| n.knockout_shape));
                let look = |n: &Node| (n.appearance.clone(), n.opacity, n.blend);
                let shared =
                    clip.split_first().and_then(|((_, first), others)| others.iter().all(|(_, n)| look(n) == look(first)).then(|| look(first)));
                let unset = Paint::solid(UNSET_BLACK);
                self.unset_black_dropped |= shared.is_none() && clip.iter().any(|(_, n)| n.appearance.items.iter().any(|i| *i.paint() == unset));
                let mut nested_paths = NestedPathEffects::new();
                let (paths, slots) = self.without_nested_compounds(clip.into_iter().map(|(_, n)| n).collect(), false, &mut nested_paths);
                let children = paths.into_iter().map(Arc::new).chain(slots).collect();
                // Without the appearance of its paths it paints nothing to compare with their looks.
                let whole = whole.filter(|_| shared.is_some());
                let mut n = self.joined(NodeKind::Compound { children, rule });
                if let Some((appearance, opacity, blend)) = shared {
                    n.appearance = appearance;
                    n.opacity = opacity;
                    n.blend = blend;
                }
                self.finish_nested_path_effects(&mut n, &nested_paths);
                (n.isolate, n.knockout_shape) = (isolate, shape);
                Some(match whole {
                    Some(whole) => self.compound_or_look(n, whole, true),
                    None => n,
                })
            }
        };
        let clips = clip_node.is_some();
        // A fill read apart paints under the art it clips.
        let (apart, rest): (Vec<Indexed>, Vec<Indexed>) = rest.into_iter().partition(|(_, n)| self.clip_fills.contains(&n.id));
        let children = clip_node.into_iter().chain(fills).chain(apart.into_iter().chain(rest).map(|(_, n)| n)).map(Arc::new).collect();
        Ok((children, clips))
    }

    /// Clipping path `n`'s fills as a path of their own, taken off `n`. Returns `None` when there is no fill or no path
    /// for it to paint. Both paths keep the effects. The fill also keeps `n`'s transparency, visibility, lock, opacity mask
    /// and perspective plane. The new path counts toward the objects read ([`fill_weight`]), with the text slots
    /// [`Self::copy_slots`] copies for its mask. An error past the limit. A drawn look kept for `n`
    /// ([`Reader::masked_looks`], [`Reader::part_looks`]) is dropped because it also draws the fill.
    pub(super) fn fill_apart(&mut self, n: &mut Node) -> Result<Option<Node>, String> {
        let is_fill = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(_));
        if !n.appearance.items.iter().any(is_fill) {
            return Ok(None);
        }
        self.masked_looks.remove(&n.id);
        self.part_looks.remove(&n.id);
        let nested_kind = match &n.kind {
            NodeKind::Compound { children, rule } if children.iter().any(|c| holds_parts(c)) => {
                let mut paths = Vec::with_capacity(children.len());
                for c in children.iter().filter(|c| !self.clip_fills.contains(&c.id)) {
                    if holds_parts(c) {
                        nested_fill_paths(c, &self.clip_fills, &mut paths);
                    } else {
                        paths.push(Arc::clone(c));
                    }
                }
                if paths.is_empty() {
                    n.appearance.items.retain(|i| !is_fill(i));
                    return Ok(None);
                }
                Some(NodeKind::Compound { children: paths, rule: *rule })
            }
            _ => None,
        };
        let weight = self.detached_fill_weight(n);
        self.count_copies(weight)?;
        let mut kind = nested_kind.unwrap_or_else(|| n.kind.clone());
        if let NodeKind::Path { clipping, .. } = &mut kind {
            *clipping = false;
        }
        let mut fill = Node::new(self.doc.alloc_id(), kind);
        if n.locked
            && let Some(origin) = self.lock_origins.origin(n.id)
        {
            self.lock_origins.insert(fill.id, origin);
        }
        // Its paint is that of non-native art when `n`'s is.
        if let Some(art) = self.foreign_groups.get(&n.id).cloned() {
            self.foreign_groups.insert(fill.id, art);
        }
        // The copies of a path read on `%_` lines are on those lines too, as `add` records them.
        let hidden = self.hidden_ids.contains(&n.id);
        if hidden {
            self.hidden_ids.insert(fill.id);
        }
        // How deep what the fill holds is at most: the container that `n` clips is one under the open frames, or two for
        // a mask's art, and the fill is in it.
        let inside = self.nesting() + 4;
        // A compound clipping path's subpaths: copies with ids of their own, linked to the same swatches, that don't clip.
        for c in fill.children_mut().into_iter().flatten() {
            let mut copy = self.copy_of(c);
            self.copy_slots(c, &mut copy, false, inside);
            if let NodeKind::Path { clipping, .. } = &mut copy.kind {
                *clipping = false;
            }
            if hidden {
                self.hidden_ids.insert(copy.id);
            }
            *c = Arc::new(copy);
        }
        (fill.opacity, fill.blend, fill.isolate, fill.knockout, fill.knockout_shape, fill.visible, fill.locked) =
            (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape, n.visible, n.locked);
        if let Some(own) = self.own_states.get(&n.id).copied() {
            self.own_states.insert(fill.id, own);
        }
        // The opacity mask's art is a copy with ids of its own, linked to the same swatches.
        if let Some(mut mask) = n.extras().mask.clone() {
            let mut art = self.copy_of(&mask.art);
            self.copy_slots(&mask.art, &mut art, true, inside);
            mask.art = Arc::new(art);
            fill.extras_mut().mask = Some(mask);
        }
        super::perspective::take_plane(&mut fill, n);
        let (mut fills, mut rest) = ((*n.appearance).clone(), (*n.appearance).clone());
        fills.items.retain(is_fill);
        rest.items.retain(|i| !is_fill(i));
        fill.appearance = fills.into();
        n.appearance = rest.into();
        Ok(Some(fill))
    }

    /// What a copy of `n`, whose linked type flows through `areas` frames, counts toward the objects read
    /// ([`copy_weight`]), with what [`Self::copy_slots`] copies for its text slots.
    pub(super) fn copy_weight(&self, n: &Node, areas: usize) -> usize {
        copy_weight(n, areas, &|id| self.slot_weight(id, true))
    }

    /// The weight of a detached fill, which leaves out the clipping path's own drawn look.
    fn detached_fill_weight(&self, n: &Node) -> usize {
        fill_weight(n, &|id| self.slot_weight(id, id != n.id))
    }

    /// What [`Self::copy_slots`] copies for object `id` when it is a text slot: the points of its frame, as it is and
    /// painted, its name, the look of its warped type and, while a copy may wait to be checked, its style with dashes
    /// aligned to corners. The look of the latter is in the art beside the slot, which counts it. For an object of an
    /// opacity mask with a drawn look kept ([`Reader::masked_looks`]), that look.
    fn slot_weight(&self, id: NodeId, keep_look: bool) -> usize {
        let frame = self.slot_frames.get(&id).and_then(Option::as_ref).map_or(0, |f| f.elements().len());
        let painted = self.painted_frames.get(&id).and_then(|(f, _)| f.path_data()).map_or(0, PathData::anchor_count);
        let name = self.slot_names.get(&id).map_or(0, String::len);
        // A look holds no text slot. That of warped type can hold objects with a look kept, whose looks count too, and
        // theirs hold no other such object, so this goes no deeper.
        let look = self.warped_slots.get(&id).and_then(|i| self.warped_type.get(*i)).map(|w| &w.look);
        let look = look.or_else(|| keep_look.then(|| self.masked_looks.get(&id)).flatten());
        let look = look.map_or(0, |look| self.copy_weight(look, 1));
        let room = check_left_for(&self.dashed_type, 0, self.dash_checks);
        let dashed = self.dashed_type.iter().find(|d| room && d.brushed == 0 && d.slot == id);
        // The style is on a node with the slot's own id: what is beside it counts here already.
        let styled = dashed.map_or(0, |d| copy_weight(&d.styled, 1, &|_| 0));
        [painted, name, look, styled].into_iter().fold(frame, usize::saturating_add)
    }

    /// Gives the text slots of `copy`, a copy of `read` with ids of its own, the names, frames, paint,
    /// clipped groups, groups with a look, unread styles, styles with dashes aligned to corners and looks
    /// of warped type that those of `read` have, and the objects of opacity masks in `copy` the looks kept for
    /// those of `read` ([`Reader::masked_looks`]). A look's copy has ids of its own too. An object whose look has
    /// no room for a copy comes in as that look in `copy`, and the note on drawn looks counts it. So does `copy`
    /// itself only where it is all of a mask's art (`whole`). `copy` goes `depth` deep in the document, or less: an
    /// object whose look would go past the depth limit there stays, with no look kept, as one does whose place takes
    /// no other. What those draw apart from their looks isn't counted.
    pub(super) fn copy_slots(&mut self, read: &Node, copy: &mut Node, whole: bool, depth: usize) {
        let mut drawn = self.copy_masked_looks(read, copy);
        if holds_text_slot(read, 0) || masks_with_text_slot(read, 0) {
            self.copy_type(read, copy, depth);
        }
        self.drawn_looks += put_looks_in(copy, whole, &mut drawn, depth, &mut self.alpha_masked);
    }

    /// [`Self::copy_slots`] for the text slots of `copy`, which goes `level` deep in the document.
    fn copy_type(&mut self, read: &Node, copy: &Node, level: usize) {
        fn copied<T: Clone>(of: &mut HashMap<NodeId, T>, from: NodeId, to: NodeId) {
            if let Some(v) = of.get(&from).cloned() {
                of.insert(to, v);
            }
        }
        let mut ids = HashMap::new();
        pair_ids(read, copy, &mut ids, 0);
        // Mask art that several objects share is copied for each of them. The slot in copy `n` of a clipping
        // group or of a group with a look, and the type beside a slot in its copy `n`, are those of the same
        // copy.
        let copies = ids.iter().flat_map(|(from, copies)| copies.iter().enumerate().map(move |(n, to)| (*from, n, *to)));
        let same_copy = |slot: &NodeId, n: usize| ids.get(slot).and_then(|copies| copies.get(n)).copied();
        for (from, n, to) in copies {
            copied(&mut self.slot_names, from, to);
            copied(&mut self.slot_frames, from, to);
            copied(&mut self.painted_frames, from, to);
            copied(&mut self.ungrouped_looks, from, to);
            if let Some(slot) = self.type_clips.get(&from).and_then(|slot| same_copy(slot, n)) {
                self.type_clips.insert(to, slot);
            }
            if let Some(slot) = self.text_looks.get(&from).and_then(|slot| same_copy(slot, n)) {
                self.text_looks.insert(to, slot);
            }
            if let Some(beside) = self.type_left_plain.get(&from) {
                // Past the budget the type is noted whatever is beside it ([`Self::style_marker`]).
                let beside = match self.type_beside.checked_sub(beside.len()) {
                    Some(left) => {
                        self.type_beside = left;
                        beside.iter().map(|slot| same_copy(slot, n).unwrap_or(*slot)).collect()
                    }
                    None => vec![],
                };
                self.type_left_plain.insert(to, beside);
            }
        }
        // In the order they were read, which the import settles them in.
        let looks = ids.iter().filter_map(|(from, copies)| Some((*self.warped_slots.get(from)?, copies)));
        let mut warped: Vec<(usize, NodeId)> = looks.flat_map(|(at, copies)| copies.iter().map(move |to| (at, *to))).collect();
        warped.sort_unstable();
        // No slot is deeper than the deepest object of the copy, which the looks put in here are checked for.
        let slot_level = if warped.is_empty() { level } else { level + depth(copy) - 1 };
        for (at, slot) in warped {
            let Some(read) = self.warped_type.get(at).map(|w| w.look.clone()).filter(|_| self.warped_type.len() < self.node_room.most) else {
                continue;
            };
            let mut look = self.copy_of(&read);
            let mut drawn = self.copy_masked_looks(&read, &look);
            self.drawn_looks += put_looks_in(&mut look, false, &mut drawn, slot_level, &mut self.alpha_masked);
            self.warped_slots.insert(slot, self.warped_type.len());
            self.warped_type.push(WarpedLook { slot, look, left_out: None });
        }
        // Each copy of type with dashes aligned to corners is over its copy of the look, and as many wait as
        // there are checks left, as in [`Self::style_marker`]. A copy of type with an Art brush keeps its look.
        let waiting = || self.dashed_type.iter().filter(|d| d.brushed == 0);
        let room = self.dash_checks.saturating_sub(waiting().count());
        let copies_of = |id: NodeId| ids.get(&id).into_iter().flatten().copied();
        let dashed: Vec<DashedLook> = waiting()
            .filter_map(|d| Some((d, d.look?)))
            .flat_map(|(d, look)| copies_of(d.slot).zip(copies_of(look)).map(move |(slot, look)| (d, slot, look)))
            .map(|(d, slot, look)| {
                let mut styled = Node::clone(&d.styled);
                styled.id = slot;
                let (look, styled) = (Some(look), Arc::new(styled));
                DashedLook { slot, look, characters: d.characters, style: d.style.clone(), styled, brushed: 0 }
            })
            .take(room)
            .collect();
        self.dashed_type.extend(dashed);
    }

    /// Keeps a copy of the look of each object in `read` that has one kept ([`Reader::masked_looks`]) for the object in
    /// each of its places in `copy` ([`pair_ids`]), while there is room for it ([`Reader::looks_room`]). Returns the
    /// copies that there is no room for, by the ids of the objects in `copy`, to put in those objects' places.
    fn copy_masked_looks(&mut self, read: &Node, copy: &Node) -> HashMap<NodeId, Node> {
        let mut drawn = HashMap::new();
        if self.masked_looks.is_empty() {
            return drawn;
        }
        let mut ids = HashMap::new();
        pair_ids(read, copy, &mut ids, 0);
        // In the order they were read, which the copies' own order follows.
        let looks = ids.into_iter().filter(|(from, _)| self.masked_looks.contains_key(from));
        let mut kept: Vec<(NodeId, NodeId)> = looks.flat_map(|(from, copies)| copies.into_iter().map(move |to| (from, to))).collect();
        kept.sort_unstable();
        // A kept look holds no object that has one.
        let none = std::collections::BTreeMap::new();
        for (from, to) in kept {
            let Some(look) = self.masked_looks.get(&from).cloned() else { continue };
            let fits = takes_room(&look, &none, &mut self.looks_room, &self.alpha_masked);
            let look = self.copy_of(&look);
            if fits {
                self.masked_looks.insert(to, look);
                if self.shadows_in_look.contains(&from) {
                    self.shadows_in_look.insert(to);
                }
            } else {
                drawn.insert(to, look);
            }
        }
        drawn
    }

    /// An `Xy` right after the layer's last mesh (or the group of its patches), blend or plug-in group,
    /// then the layer's `7 () XW` or `LB`: the layer's, not theirs, so they go back to the state they had.
    pub(super) fn last_object_before_layer_state(&mut self) {
        if let (Some(_), Some((id, before))) = (self.layer_state, self.mesh_undo.take())
            && let Some(last) = self.layers_object(id)
        {
            (last.opacity, last.blend, last.isolate, last.knockout, last.knockout_shape) = before;
            self.restore_paths_transparency(id);
        }
    }

    /// The object `id` of the innermost frame, a layer: the last one read there. When a multi-layer
    /// mask ended after it, it is the last one in the mask's clipping group.
    pub(super) fn layers_object(&mut self, id: NodeId) -> Option<&mut Node> {
        let Some(Frame { kind: Kind::Layer(_), children, .. }) = self.frames.last_mut() else { return None };
        children.iter_mut().rev().find_map(|n| {
            if n.id == id {
                return Some(n);
            }
            match &mut n.kind {
                NodeKind::Group { children, clip: true } => children.last_mut().filter(|c| c.id == id).map(Arc::make_mut),
                _ => None,
            }
        })
    }

    pub(super) fn end_layer(&mut self) -> Result<(), String> {
        self.pending_unread_fill = false;
        self.pending_unread_stroke = false;
        let mut f = self.close("LB", |k| matches!(k, Kind::Layer(_)))?;
        let state = self.layer_state.take();
        self.container_undo = None;
        let holds_lifted = self.holds_lifted_type(&f.children, &f.clips);
        self.take_wraparound_looks(&mut f.children, &mut f.clips)?;
        let Kind::Layer(a) = f.kind else { return Ok(()) };
        if holds_lifted {
            self.note_lifted_wraps(&f.children, &f.clips, a.visible);
        }
        let (mut children, mut clip) = self.clip_first(f.children, &f.clips, false, self.nesting() + 1)?;
        let mask = self.layer_mask(&mut children, &mut clip);
        // The outermost layer, of the page or of an opacity mask's art, goes through the art of those in it.
        let mut around = self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Mask));
        if !self.layer_marks.is_empty() && !around.any(|f| matches!(f.kind, Kind::Layer(_))) {
            self.sublayers(&mut children);
        }
        let color = a.color.unwrap_or(LayerColor::Preset(0));
        let mut layer = Node::new(
            self.doc.alloc_id(),
            NodeKind::Layer {
                color,
                template: a.template,
                printable: a.printable,
                children,
                clip,
                preview: a.preview,
                dim_images: a.dim,
                dim_all_art: a.dim_all_art,
            },
        );
        layer.name = Some(a.name.clone());
        layer.visible = a.visible;
        layer.locked = a.locked;
        layer.extras_mut().mask = mask;
        if let Some(uid) = a.uid {
            super::remember_xml_id(&mut self.xml_ids, &mut self.xml_id_bytes, uid, layer.id);
        }
        // The layer's own opacity, blend and knockout, written after its art (#2003).
        if let Some((opacity, blend, isolate, knockout, shape)) = state {
            (layer.opacity, layer.blend, layer.isolate, layer.knockout, layer.knockout_shape) = (opacity, blend, isolate, knockout, shape);
        }
        match self.frames.last_mut() {
            Some(parent) => {
                parent.children.push(layer);
                self.set_after_object(true);
            }
            None => {
                self.doc.layers.push(Arc::new(layer));
                self.set_after_object(false);
            }
        }
        Ok(())
    }

    /// The opacity mask of a layer of `children`, clipped or not (`clip`), whose art is one group that
    /// VectorCraft marked as all of it ([`LayerMark::Art`]): the group's objects take its place, and the
    /// layer clips as the group did. `None`, leaving the group as it is, when the layer holds more than
    /// the group, when the group has settings of its own besides the mask or the file refers to it, when
    /// something in it wasn't read, which the group is known by, and while it may be an Objects on Path
    /// group ([`Self::waits_for_records`]).
    fn layer_mask(&mut self, children: &mut Vec<Arc<Node>>, clip: &mut bool) -> Option<Box<vectorcraft_doc::OpacityMask>> {
        let [group] = children.as_slice() else { return None };
        if *clip
            || !matches!(self.layer_marks.get(&group.id), Some(LayerMark::Art))
            || self.referred_groups.contains(&group.id)
            || !only_masked(group)
            || (self.hidden_ids.contains(&group.id) && !self.in_mask())
            || self.type_clips.contains_key(&group.id)
            || self.unread.any_in(group)
            || self.waits_for_records(group, LayerMark::Art)
        {
            return None;
        }
        take_masked_art(children, clip)
    }

    /// Whether `group`, which `mark` says stands for a layer's art or for a sublayer, may be an Objects
    /// on Path group ([`super::on_path::OnPath::may_be_group`]) or an object along the path of one, which
    /// can't be a layer. Such a group stays a group until the whole file is read
    /// ([`Self::settle_waiting_groups`]). No record names the art of an opacity mask, a symbol or a
    /// pattern.
    fn waits_for_records(&mut self, group: &Node, mark: LayerMark) -> bool {
        let tagged = self.on_path.may_be_group(group) || self.on_path.may_be_member(group.id);
        let waits = tagged && self.symbol.is_none() && self.pattern.is_none() && !self.in_mask();
        if waits {
            self.waiting_groups.insert(group.id, mark);
        }
        waits
    }

    /// The groups that waited for the Objects on Path records ([`Self::waits_for_records`]) and that
    /// none of them made an Objects on Path group, or an object of one, give their layer its mask and art,
    /// or become sublayers.
    pub(super) fn settle_waiting_groups(&mut self) {
        if self.waiting_groups.is_empty() {
            return;
        }
        for layer in &mut self.doc.layers {
            settle_waiting_in(layer, &self.waiting_groups, false);
        }
    }

    /// Make the groups that stand for sublayers ([`LayerMark::Sublayer`]) sublayers, among `members` and
    /// in the groups and layers there. A color that isn't one of the presets is the first one. A group
    /// that clips by its type, and one that something in it wasn't read, which is known by the group,
    /// stay groups, and one that may be an Objects on Path group waits ([`Self::waits_for_records`]).
    fn sublayers(&mut self, members: &mut [Arc<Node>]) {
        for member in members {
            if !matches!(member.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                continue;
            }
            let n = Arc::make_mut(member);
            self.sublayers(n.children_mut().map(Vec::as_mut_slice).unwrap_or_default());
            let Some(LayerMark::Sublayer(settings)) = self.layer_marks.remove(&n.id) else { continue };
            if self.type_clips.contains_key(&n.id) || self.unread.any_in(n) || self.waits_for_records(n, LayerMark::Sublayer(settings)) {
                continue;
            }
            make_sublayer(n, settings);
        }
    }

    /// An operator the reader doesn't know is scoped to its top-level object when possible. `An`
    /// inside a text object is not counted.
    pub(super) fn note_unknown(&mut self, w: &str, hidden: bool) {
        // `An` sets no geometry in a text object's frame or path, which
        // [`crate::import::ai::text_frames`] reads from its `/Art` block.
        if w == "An" && self.frames.iter().any(|f| matches!(&f.kind, Kind::Obj(o) if o.ty == "AI11Text")) {
            return;
        }
        // What it is about isn't known, so it counts whatever the state says shows.
        self.skip_whatever_shows(hidden);
        let op: String = w.chars().take(24).collect();
        // A pattern definition or an owning mask can be on `%_` lines while still
        // determining visible art. Unknown operators there must remain unread.
        if (self.gs.hidden && self.pattern.is_none()) || (hidden && self.pattern.is_none() && !self.in_mask()) || !self.containers_show() {
            if self.hidden_unread.len() < 16 {
                self.hidden_unread.insert(format!("`{op}`"));
            }
        } else if !self.defer_to_mask(&format!("`{op}`")) && !self.mark_unread(format!("`{op}`")) && self.unknown.len() < 16 {
            self.unknown.insert(op);
        }
    }

    /// `:` after `/Type`: a dictionary opens.
    pub(super) fn begin_obj(&mut self, hidden: bool) -> Result<(), String> {
        let ty = match self.stack.pop() {
            Some(V::Name(n)) => n,
            Some(other) => {
                self.stack.push(other);
                String::new()
            }
            None => String::new(),
        };
        self.open(Kind::Obj(Box::new(Obj { ty, ..Obj::default() })), hidden)?;
        // A dictionary's state starts afresh (styles set theirs inside).
        self.gs = self.fresh_state();
        self.pending_unread_fill = false;
        self.pending_unread_stroke = false;
        Ok(())
    }

    /// Capture mask art in document coordinates, without adding it to the owner's siblings.
    pub(super) fn end_mask(&mut self) -> Result<(), String> {
        self.end_path_quietly();
        let mut f = self.close("X+", |k| matches!(k, Kind::Mask))?;
        self.type_in_layer = f.type_in_layer;
        self.closed_mask_notes = Some(f.notes);
        self.take_wraparound_looks(&mut f.children, &mut f.clips)?;
        // The mask's art is one level under the object it masks.
        let (children, clip) = self.clip_first(f.children, &f.clips, false, self.nesting() + 2)?;
        let notes = self.closed_mask_notes.take().unwrap_or_default();
        // One shown object is the art itself. A hidden object or a guide stays in a group: the canvas draws the art's root
        // whether it is shown or not and whether guides show, and a group doesn't draw a hidden member or a left-out guide.
        let art = match children.as_slice() {
            [only] if !clip && only.visible && !matches!(only.kind, NodeKind::Path { guide: true, .. }) => only.clone(),
            all => {
                // Shown type over a look that it may take the place of once it is laid out
                // ([`crate::import::ai::envelope::DashedLook`]): where it does, it is the art itself too, with
                // its own knockout and lock, as the group has no state of its own.
                let styled = match all {
                    [look, object] if !clip && object.visible => {
                        self.dashed_type.last().filter(|d| (d.look, d.slot) == (Some(look.id), object.id)).map(|d| d.slot)
                    }
                    _ => None,
                };
                let group = self.new_node(NodeKind::Group { children, clip }, &f.gs);
                self.text_looks.extend(styled.map(|slot| (group.id, slot)));
                Arc::new(group)
            }
        };
        self.gs = f.gs;
        self.pending_unread_fill = f.pending_unread_fill;
        self.pending_unread_stroke = f.pending_unread_stroke;
        self.after_object = f.after;
        self.after_unread_object = f.after_unread_object;
        self.plugin_ended = f.plugin_ended;
        self.mesh_ended = f.mesh_ended;
        // The last group that ended is the block's own.
        self.group_ended = false;
        self.count_open_image();
        let partly_read = self.left_out > f.left_out || !f.unread.is_empty() || self.place.is_some();
        self.left_out = f.left_out;
        let Some(Frame { kind: Kind::Obj(o), .. }) = self.frames.last_mut() else {
            return Err("mask art ends outside a mask dictionary".into());
        };
        if o.art.replace(art).is_some() {
            return Err("a mask has more than one art block".into());
        }
        (o.unread, o.notes) = (f.unread, notes);
        o.partly_read = partly_read;
        // It counts for the groups around the mask's object once the mask is known to be enabled.
        o.skipped = self.skipped - f.skipped;
        self.skipped = f.skipped;
        Ok(())
    }

    /// `;`: the innermost dictionary closes.
    pub(super) fn end_obj(&mut self) -> Result<(), String> {
        if !matches!(self.frames.last(), Some(Frame { kind: Kind::Obj(_), .. })) {
            return Ok(());
        }
        let Some(mut f) = self.pop_frame() else { return Ok(()) };
        self.take_wraparound_looks(&mut f.children, &mut f.clips)?;
        let depth = self.frames.len();
        // A block left open ends with its dictionary, and envelopes still waiting in it keep their
        // drawn art: nothing after the dictionary is theirs.
        self.envelope_blocks.retain(|d| *d <= depth);
        while let Some(p) = self.envelopes.pop_if(|p| p.depth > depth) {
            self.warn(crate::import::ai::envelope::drawn_note(p.typed));
        }
        let Frame {
            kind,
            children,
            clips,
            wraps,
            base,
            start,
            hidden,
            gs,
            pending_unread_fill,
            pending_unread_stroke,
            after,
            after_unread_object,
            plugin_ended,
            group_ended,
            look_ended,
            plugin_group,
            legacy_apart,
            legacy_clip,
            mesh_ended,
            skipped,
            left_out,
            missing,
            state,
            ..
        } = f;
        let Kind::Obj(mut o) = kind else { return Ok(()) };
        obj::close(&mut o, &mut self.stack, base);
        self.obj_hidden = hidden;
        let lacks = !self.missing.without(missing).is_none();
        // What its art lacks matters to what is around it only where the art stays there.
        if o.ty != LEGACY_TEXT {
            self.missing = missing;
        }
        // Art made inside a dictionary (type's paths, a mask's art) isn't kept, and doesn't end what
        // follows the object the dictionary is about: a mesh's or a group's state comes after its mask.
        // The art of text that was never updated is an object of its own ([`Self::legacy_text`]).
        self.gs = gs;
        self.pending_unread_fill = pending_unread_fill;
        self.pending_unread_stroke = pending_unread_stroke;
        if let Some(state) = state {
            self.keep_state(state);
        }
        self.after_object = after;
        self.after_unread_object = after_unread_object;
        self.plugin_ended = plugin_ended;
        // Operators in a dictionary that is an object of its own end it, whatever comes of their art.
        let about_it = matches!(o.ty.as_str(), "ArtDictionary" | LEGACY_TEXT) || (self.look_ended == look_ended && children.is_empty());
        self.look_ended = look_ended.filter(|_| about_it);
        self.plugin_group = plugin_group;
        self.legacy_apart = legacy_apart;
        self.legacy_clip = legacy_clip;
        self.mesh_ended = mesh_ended;
        // Another dictionary with operators or art in it (a text object's, one the reader leaves out) is
        // an object of its own, after the group: an `Xd` that follows isn't the group's.
        self.group_ended = group_ended && (o.ty == "ArtDictionary" || (self.group_ended && children.is_empty()));
        // An object's dictionary in an envelope's `AIDeformArtKey` block is about the art before it
        // there, as it is in a container: an envelope there is one of the outer envelope's contents.
        // So is the art of text that was never updated.
        let in_block = matches!(o.ty.as_str(), "ArtDictionary" | LEGACY_TEXT) && self.envelope_blocks.last() == Some(&depth);
        if !in_block && matches!(self.frames.last(), Some(Frame { kind: Kind::Obj(_), .. })) {
            return self.push(V::Obj(Rc::new(*o)));
        }
        // An art dictionary is about the object before it, whose state can differ from the state here
        // ([`Self::skip_if`]); any other dictionary with art is an object itself.
        let of_an_object = o.ty != "ArtDictionary";
        // These, and other dictionaries that hold art, are objects of their own: where one adds none,
        // an `Xd` or `XP` after it isn't for the group before it, nor is an `Xy` for a plug-in group.
        if matches!(o.ty.as_str(), "SymbolInstance" | "ForeignObject")
            || (!matches!(o.ty.as_str(), "ArtDictionary" | "Document") && children.iter().any(holds_art))
        {
            (self.group_ended, self.look_ended, self.plugin_ended) = (false, None, None);
            let last = self.frames.last().and_then(|f| f.children.last());
            self.set_after_object(self.after_object && !last.is_some_and(|n| self.plugin_group == Some(n.id)));
        }
        // The dictionary right after a layer's name is the layer's: its XML id names the layer to the
        // variable library's bindings.
        if let Some(Frame { kind: Kind::Layer(a), children, .. }) = self.frames.last_mut()
            && std::mem::take(&mut a.named)
            && children.is_empty()
            && o.ty == "ArtDictionary"
        {
            a.uid = o.xml_uid();
            a.dim_all_art = o.nums(crate::ai_editing::LAYER_DIM_ALL_ART_KEY).first() == Some(&1.0);
        }
        match o.ty.as_str() {
            "ArtDictionary" => {
                let envelope = o.get("AIDeformOptionsKey").is_some();
                self.dynamic_entries(&o);
                self.art_dictionary(&o)?;
                if envelope && let Some(kinds) = self.last_unread_mask_kinds() {
                    return Err(super::super::unread_error(kinds.iter()));
                }
                let before = self.envelope_art.take();
                if envelope {
                    // It counts whether it is hidden or not, which its drawn art, later, says. One that
                    // comes in live doesn't count ([`Self::end_envelope`]).
                    self.skipped += 1;
                    // [`Self::drop_envelope_art`] put the slots of the group before the dictionary
                    // here already.
                    let mut slots = vec![];
                    before.iter().for_each(|n| envelope_text_slots(n, &mut slots));
                    let put = slots.len();
                    children.iter().for_each(|n| envelope_text_slots(n, &mut slots));
                    let typed = !slots.is_empty();
                    let here = self.frames.last().map_or(0, |f| f.children.len()).saturating_sub(put);
                    for mut slot in slots.into_iter().skip(put) {
                        // The editing data keeps the source text inside the envelope's options;
                        // its visible result is the outlined art the PDF page carries.
                        slot.visible = false;
                        self.own_states.insert(slot.id, false);
                        self.add(slot, false)?;
                    }
                    // An envelope of type keeps its drawn art and its type, hidden, as above, until
                    // the type is filled in after reading: then it opens live where it draws as its
                    // drawn art ([`crate::import::ai::envelope::TypedEnvelope`]). In a symbol's or a
                    // pattern's art it keeps them.
                    let waits = !typed || (self.symbol.is_none() && self.pattern.is_none());
                    let stays_drawn = !waits || self.envelopes.len() >= crate::import::ai::envelope::MAX_PENDING;
                    let siblings = self.frames.last().map_or(0, |f| f.children.len());
                    let slots = siblings.saturating_sub(here);
                    // Its style marker still follows its `XP`.
                    if let Some(f) = self.frames.last_mut() {
                        f.drawn_envelope = stays_drawn.then_some(DrawnEnvelope { siblings, typed, slots });
                    }
                    if stays_drawn {
                        self.warn(crate::import::ai::envelope::drawn_note(typed));
                    } else {
                        let (depth, start) = (self.frames.len(), self.frames.last().map_or(0, |f| f.start));
                        let whole = !lacks && before.as_ref().is_none_or(|n| !self.missing_in.contains_key(&n.id));
                        self.envelopes.push(PendingEnvelope { obj: *o, before, inner: children, whole, depth, siblings, start, typed, slots });
                    }
                }
            }
            "Document" => self.document(&o),
            "AI11Text" => self.text_slot(&o, start)?,
            "SymbolInstance" => self.symbol_instance(&o)?,
            "ForeignObject" => self.foreign_art(&o)?,
            LEGACY_TEXT => {
                // Linked type used as a mask is one object, which what is written after the dictionary is for.
                let (children, clips) = self.group_linked_type(children, &clips, self.nesting());
                self.legacy_text(children, clips, wraps.any())?;
                self.count_open_image();
                if let Some((id, visible)) = self.last_object().map(|n| (n.id, n.visible)) {
                    if self.skipped > skipped {
                        self.partly_read.insert(id);
                    }
                    self.note_missing_in(id, visible, missing);
                }
            }
            // A dictionary of another type that holds art: left out, but not silently.
            ty if children.iter().any(holds_art) => {
                self.skipped += 1;
                self.miss_object(hidden);
                let ty: String = ty.chars().take(24).collect();
                let what = super::super::UNKNOWN_PART.replace("{type}", &ty);
                if !self.definition_art_left_out(&what, hidden) && !hidden && !self.gs.hidden && self.containers_show() {
                    self.warn(&format!("art in a part of the file that VectorCraft doesn't know (`{ty}`) was left out"));
                }
                // After a group that shows, the state can be that of the group's last member.
                if self.frames.last().and_then(|f| f.children.last()).is_some_and(|n| n.visible && n.children().is_some()) {
                    return Ok(());
                }
            }
            // One without art may be about any object, so what isn't read in it counts, as an operator
            // the reader doesn't know does ([`Self::note_unknown`]).
            _ => {
                self.missing.objects += usize::from(lacks && self.reads_copies(hidden));
                return Ok(());
            }
        }
        // The art in a hidden object's dictionary has a state of its own, and is hidden with the object.
        if of_an_object && self.gs.hidden && !self.in_compound() {
            (self.skipped, self.left_out) = (skipped, left_out);
        }
        Ok(())
    }

    /// Give `n` and its descendants ids of this document, and unlink their swatches other than the
    /// spot inks of placed PDFs.
    pub(super) fn reid(&mut self, n: &mut Node) {
        let was = std::mem::replace(&mut n.id, self.doc.alloc_id());
        if let Some(colors) = self.foreign_groups.get(&was).cloned() {
            self.foreign_groups.insert(n.id, colors);
        }
        if let Some(filled) = self.type_fills.get(&was).cloned() {
            self.type_fills.insert(n.id, filled);
        }
        let parts = self.placed_parts.as_ref();
        for p in vectorcraft_doc::swatches::node_paints_mut(n) {
            if let Paint::Gradient(g) = p {
                g.swatch = None;
            }
            p.map_links(&mut |_, link, _| {
                if link.as_ref().is_some_and(|l| parts.is_some_and(|parts| parts.has_link(l))) {
                    return false;
                }
                *link = None;
                true
            });
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            self.reid(Arc::make_mut(&mut m.art));
        }
        if let Some(children) = n.children_mut() {
            for c in children {
                self.reid(Arc::make_mut(c));
            }
        }
    }

    /// [`Self::reid`] for `art` read as a document of its own. Its ids can be those of objects read here, which are other
    /// ones: it takes nothing that is known of those ([`Reader::foreign_groups`], [`Reader::type_fills`]).
    pub(super) fn reid_imported(&mut self, art: &mut [Node]) {
        let known = (std::mem::take(&mut self.foreign_groups), std::mem::take(&mut self.type_fills));
        for n in art {
            self.reid(n);
        }
        (self.foreign_groups, self.type_fills) = known;
    }

    /// Mark omitted art in a definition that needs complete artwork.
    pub(super) fn definition_art_left_out(&mut self, what: &str, hidden: bool) -> bool {
        if self.symbol.is_some() {
            self.left_out_of_symbol();
        } else if self.pattern.is_some() || self.in_mask() {
            self.unreadable(what, hidden);
        } else {
            return false;
        }
        true
    }

    /// Note something the data has that isn't read: an error where it shows, left out of a layer or a
    /// group that doesn't ([`Self::containers_show`]).
    pub(super) fn unreadable(&mut self, what: &str, hidden: bool) {
        self.skip();
        if (!hidden || self.in_mask()) && !self.gs.hidden && self.containers_show() {
            if !self.defer_to_mask(what) && !self.mark_unread(what.to_string()) {
                self.unsupported.insert(what.into());
            }
        } else {
            self.hidden_unread.insert(what.into());
        }
    }

    /// [`Self::unreadable`] for a whole object. The page doesn't draw a copy ([`Self::reads_copies`]) where
    /// that is. In a file read without what isn't read ([`Reader::leave_out_unread`]), the transparency and
    /// name written after it aren't those of the object before it.
    pub(super) fn unread_object(&mut self, what: &str, hidden: bool) {
        self.unreadable(what, hidden || self.reads_copies(hidden));
        self.leave_out_copy(hidden);
        if self.leave_out_unread {
            self.after_object = false;
            self.after_unread_object = true;
        }
    }

    /// Keep what an opacity mask's art doesn't read with the mask, until its dictionary says
    /// whether the mask is enabled. Whether art of a mask is being read. Operators it doesn't know
    /// are kept up to 16, as [`Reader::note_unknown`] keeps them.
    pub(super) fn defer_to_mask(&mut self, what: &str) -> bool {
        let Some(f) = self.frames.iter_mut().rev().find(|f| matches!(f.kind, Kind::Mask)) else { return false };
        let full = what.starts_with('`') && f.unread.iter().filter(|w| w.starts_with('`')).count() >= 16;
        if !full && !f.unread.iter().any(|w| w == what) {
            f.unread.push(what.into());
        }
        true
    }

    /// Give the warning `note` about art just read. In an opacity mask's art it stays with the mask, until its
    /// dictionary says whether the mask is enabled: a disabled one shapes nothing that shows. That includes art whose
    /// block just ended ([`Reader::closed_mask_notes`]).
    pub(super) fn warn_once_shown(&mut self, note: &'static str) {
        let open = self.frames.iter_mut().rev().find(|f| matches!(f.kind, Kind::Mask)).map(|f| &mut f.notes);
        let Some(notes) = self.closed_mask_notes.as_mut().or(open) else { return self.warn(note) };
        if !notes.contains(&note) {
            notes.push(note);
        }
    }

    /// Mark the first object container below the innermost layer.
    pub(super) fn mark_unread(&mut self, what: String) -> bool {
        // No box stands for this placed file, so the container can't do without the page's art.
        if what == PLACED_FILES {
            let start = self.top_start();
            self.unlinked.extend(start);
        }
        self.mark_container(what)
    }

    /// [`Self::mark_unread`] for an object that has a box in its place ([`Self::unread_box`]).
    fn mark_container(&mut self, what: String) -> bool {
        let Some(top) = self.top_object() else { return false };
        let Some(frame) = self.frames.get_mut(top).filter(|f| matches!(f.kind, Kind::Group | Kind::Wrap | Kind::Compound | Kind::Clip)) else {
            return false;
        };
        if !frame.unread.contains(&what) {
            frame.unread.push(what);
        }
        true
    }

    /// Stand in for one unread object with a box that the page can match, or leave it out when the
    /// file is read that way ([`Reader::leave_out_unread`]).
    pub(super) fn unread_box(&mut self, what: &str, bounds: super::Rect, hidden: bool) -> Result<Option<NodeId>, String> {
        // No page art to match: the object is left out.
        if self.leave_out_unread {
            self.unread_object(what, hidden);
            return Ok(None);
        }
        self.skip();
        // The page doesn't draw a copy where that is.
        if self.reads_copies(hidden) || self.gs.hidden || !self.containers_show() {
            self.hidden_unread.insert(what.into());
            self.leave_out_copy(hidden);
            return Ok(None);
        }
        // A mask's art isn't an object of the layers: its object, or the file, is what isn't read.
        if self.in_mask() {
            self.unreadable(what, false);
            return Ok(None);
        }
        let in_container = self
            .top_object()
            .and_then(|top| self.frames.get(top))
            .is_some_and(|f| matches!(f.kind, Kind::Group | Kind::Wrap | Kind::Compound | Kind::Clip));
        if !super::art::sane(bounds) || bounds.area() <= 0.0 {
            self.unsupported.insert(what.into());
            return Ok(None);
        }
        let path = craft_geom::shapes::rectangle(bounds);
        let gs = self.gs.clone();
        let node = self.new_node(NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false }, &gs);
        let id = node.id;
        if in_container {
            self.mark_container(what.into());
        }
        self.add(node, hidden)?;
        if !in_container {
            self.unread.push(id, vec![what.into()]);
        }
        Ok(Some(id))
    }

    /// Is `n` a box that the page's art is to take the place of ([`Self::unread_box`]), and not in a container?
    pub(super) fn is_unread_box(&self, n: &Node) -> bool {
        matches!(n.kind, NodeKind::Path { .. }) && n.appearance.items.is_empty() && self.unread.is_marked(n.id)
    }

    /// A symbol instance (`/SymbolInstance`): the symbol its `SymbolRef` names, placed by its
    /// `RTransformMatrix`, hidden and locked as the state says. In a symbol's art the matrix is
    /// written about the canvas point of art space's origin, and the name is the file's until the
    /// symbols are checked ([`Self::check_symbols`]). Files of versions 10 to 13 place an instance
    /// by a `TransformMatrix` instead, which takes the symbol's art to the canvas (y down); in a
    /// symbol's art, it takes the art to that symbol's space. The reader converts it with the canvas
    /// point of art space's origin, from the template box. An instance of a symbol that wasn't
    /// read, one whose appearance differs from its symbol's, or one placed only by a `Matrix` or
    /// `Transform`, comes in as the page draws it, within the symbol's box placed by the matrix
    /// when the box is known.
    fn symbol_instance(&mut self, o: &Obj) -> Result<(), String> {
        let name = self.names.entry(o, "SymbolRef");
        let affine = |n: &[f64]| match n {
            [a, b, c, d, e, f] if [a, b, c, d, e, f].iter().all(|v| v.is_finite()) => Some(super::Affine::new([*a, *b, *c, *d, *e, *f])),
            _ => None,
        };
        // The canvas → art space: y turned up about the canvas point of art space's origin.
        let from_canvas = self.canvas_origin().map(|o| super::Affine::new([1.0, 0.0, 0.0, -1.0, -o.x, o.y]));
        let live = affine(&o.nums("RTransformMatrix")).or_else(|| Some(from_canvas? * affine(&o.nums("TransformMatrix"))?));
        let boxed_only = live.is_none();
        let matrix = live.or_else(|| {
            o.get("Matrix")
                .or_else(|| o.get("Transform"))
                .map(|v| v.iter().find_map(|item| if let V::Arr(a) = item { Some(Self::nums(a)) } else { None }).unwrap_or_else(|| Self::nums(v)))
                .and_then(|n| affine(&n))
        });
        let hidden = self.obj_hidden;
        let place = if self.symbol.is_some() {
            self.canvas_origin().map(|o| super::Affine::new([1.0, 0.0, 0.0, -1.0, o.x, o.y]))
        } else {
            Some(self.space())
        };
        let (Some(name), Some(m), Some(place)) = (name, matrix, place) else {
            self.unread_object("symbols", hidden);
            return Ok(());
        };
        let xf = place * m;
        let usable = xf.determinant().abs() >= 1e-12 && xf.as_coeffs().iter().all(|v| v.is_finite());
        let symbol = if self.symbol.is_some() { Some(name.clone()) } else { self.symbol_names.get(&name).cloned() };
        match symbol.filter(|_| usable && !boxed_only && !overrides(o)) {
            Some(symbol) => {
                // Its transparency is the `Xy` after it, as a group's is.
                let gs = self.gs.clone();
                let kind = match self.instance_as_art(&symbol, xf)? {
                    Some(art) => NodeKind::Group { children: vec![Arc::new(art)], clip: false },
                    None => NodeKind::SymbolInstance { symbol, xf },
                };
                let node = self.new_node(kind, &gs);
                self.add(node, hidden)
            }
            None => {
                let bounds = self.symbol_art_bounds(&name).or_else(|| self.symbol_bounds.get(&name).copied());
                match bounds.map(|b| xf.transform_rect_bbox(b)).filter(|_| usable && self.symbol.is_none()) {
                    Some(b) => self.unread_box("symbols", b, hidden).map(|_| ()),
                    None => {
                        self.unread_object("symbols", hidden);
                        Ok(())
                    }
                }
            }
        }
    }

    /// The art of `symbol`, a symbol of the document, placed by `xf` with the patterns that a placed PDF
    /// in it paints with, where an instance would show those elsewhere: an instance leaves patterns where
    /// the symbol has them, so it is only right where `xf` moves them by whole tiles. `None` where it is,
    /// in a symbol's art, and for a symbol whose instances draw more than its art moved (9-slice guides,
    /// changes to its parts) or that has type, which isn't made yet. An error past the limit of objects.
    fn instance_as_art(&mut self, symbol: &str, xf: super::Affine) -> Result<Option<Node>, String> {
        let Some(parts) = self.placed_parts.as_ref().filter(|_| self.symbol.is_none()) else { return Ok(None) };
        let Some(def) = self.doc.symbols.iter().find(|s| s.name == symbol).filter(|s| !s.dynamic) else { return Ok(None) };
        let mut moved = false;
        vectorcraft_doc::swatches::visit_node_paints(&def.art, &mut |paint| {
            if let Paint::Pattern { pattern, xf: place } = paint
                && let Some(tile) = parts.tile(pattern)
            {
                moved |= !moves_by_tiles(place.inverse() * xf * *place, tile);
            }
        });
        let guided = self.symbol_guides.iter().any(|(name, _)| name == symbol);
        if !moved || guided || holds_text_slot(&def.art, 0) || masks_with_text_slot(&def.art, 0) {
            return Ok(None);
        }
        let art = Arc::clone(&def.art);
        self.count_copies(self.copy_weight(&art, 1))?;
        let mut art = self.copy_of(&art);
        vectorcraft_doc::pattern::place_art(&mut art, xf, vectorcraft_doc::Scaling { patterns: true, ..Default::default() });
        Ok(Some(art))
    }

    /// The art box (symbol space) of the symbol read under `name` (its name in the file), measured
    /// once.
    fn symbol_art_bounds(&mut self, name: &str) -> Option<super::Rect> {
        if let Some(b) = self.symbol_art_bounds.get(name) {
            return *b;
        }
        let named = self.symbol_names.get(name)?;
        let boxes = self.doc.symbol_boxes();
        let b = self.doc.symbols.iter().find(|s| &s.name == named).and_then(|s| s.art.visual_bounds_with(&boxes));
        drop(boxes);
        self.symbol_art_bounds.insert(name.to_string(), b);
        b
    }

    /// Check the symbols read for instances in their art of symbols the file doesn't have, before
    /// the first layer: a symbol with one isn't kept, and so on for the symbols holding its
    /// instances. The instances in the art kept, and in the drawn steps of its blends, then name the
    /// symbols as the document does, and the notes on that art are added.
    pub(super) fn check_symbols(&mut self) {
        if std::mem::replace(&mut self.symbols_checked, true) {
            return;
        }
        self.leave_out_barred();
        // The symbols are all read now: the heads of those defined after the styles.
        self.read_arrowheads(false);
        // Each symbol's name in the file (none for one named as an earlier one), and the names its
        // instances use, those in the drawn steps that a blend becomes at the scale the file declares
        // among them.
        let declared = self.declared_symbol_scale();
        let files: HashMap<&str, &str> = self.symbol_names.iter().map(|(file, named)| (named.as_str(), file.as_str())).collect();
        let defs: Vec<(Option<String>, Vec<String>)> = self
            .doc
            .symbols
            .iter()
            .map(|s| {
                let mut uses = vec![];
                symbol_uses(&s.art, &mut uses, 0);
                let rescaled = self.drawn_steps.at_scale(&s.art, declared);
                rescaled.iter().for_each(|art| symbol_uses(art, &mut uses, 0));
                (files.get(s.name.as_str()).map(|f| f.to_string()), uses.into_iter().map(str::to_string).collect())
            })
            .collect();
        // A symbol goes when one of its instances names a symbol that isn't kept: first those
        // naming one the file doesn't have, then, one at a time, those using a symbol that went.
        let mut kept: Vec<bool> = vec![true; defs.len()];
        let mut users: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut going: Vec<usize> = vec![];
        for (i, (_, uses)) in defs.iter().enumerate() {
            for u in uses {
                users.entry(u.as_str()).or_default().push(i);
            }
            if uses.iter().any(|u| !self.symbol_names.contains_key(u)) {
                going.push(i);
            }
        }
        while let Some(i) = going.pop() {
            match kept.get_mut(i) {
                Some(k) if *k => *k = false,
                _ => continue,
            }
            if let Some(file) = defs.get(i).and_then(|(file, _)| file.as_deref()) {
                going.extend(users.get(file).into_iter().flatten().copied().filter(|j| kept.get(*j).copied().unwrap_or(false)));
            }
        }
        drop(users);
        if kept.iter().any(|k| !k) {
            let left: Vec<(Option<String>, String)> = defs
                .iter()
                .zip(&self.doc.symbols)
                .zip(&kept)
                .filter(|(_, k)| !**k)
                .map(|(((file, _), s), _)| (file.clone(), s.name.clone()))
                .collect();
            let mut i = 0;
            self.doc.symbols.retain(|_| {
                i += 1;
                kept.get(i - 1).copied().unwrap_or(false)
            });
            // Their art's box isn't known (the instances that made them go have none), so their
            // instances have no box either.
            for (file, named) in left {
                self.doc.set_symbol_registration(&named, vectorcraft_doc::SymbolRegistration::CENTER);
                self.doc.clear_symbol_export_type(&named);
                let Some(file) = file else { continue };
                self.symbol_names.remove(&file);
            }
        }
        let names = self.symbol_names.clone();
        for s in &mut self.doc.symbols {
            rename_uses(Arc::make_mut(&mut s.art), &names, 0);
        }
        // The drawn steps of the symbols' live blends name them so too. Those with an instance of a
        // symbol that isn't kept are forgotten: at a scale the file doesn't declare, the blend is then
        // the steps it makes itself ([`crate::import::scale_read_symbols`]).
        self.drawn_steps.retain(|steps| {
            let mut uses = vec![];
            steps.iter().for_each(|n| symbol_uses(n, &mut uses, 0));
            uses.into_iter().all(|u| names.contains_key(u))
        });
        for step in self.drawn_steps.objects_mut() {
            rename_uses(Arc::make_mut(step), &names, 0);
        }
        self.keep_variants(&names);
        self.note_kept_symbols();
    }

    /// Make the symbols the file marks as variants of another ones, when their base symbol was read as a
    /// dynamic symbol and the variant's art draws each new symbol where its replacement puts it in the
    /// base symbol's art ([`vectorcraft_doc::Document::variant_holds`]). Any other stays an ordinary symbol.
    /// `names` gives the document's name of each symbol of the file.
    fn keep_variants(&mut self, names: &HashMap<String, String>) {
        let shows = |art: &Node, path: &[u32], name: &str| {
            let nested = vectorcraft_doc::symbol_overrides::part(art, path).map(|n| &n.kind);
            matches!(nested, Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == name)
        };
        let mut variants = VariantLookup::default();
        for (named, mut v) in std::mem::take(&mut self.symbol_variants) {
            let Some(of) = names.get(&v.of) else { continue };
            v.of.clone_from(of);
            let Some(own) = variants.symbol(&self.doc, &named).map(|s| &s.art) else { continue };
            let drawn = !v.swaps.is_empty()
                && v.swaps.iter_mut().all(|swap| {
                    let Some(symbol) = names.get(&swap.symbol) else { return false };
                    swap.symbol.clone_from(symbol);
                    shows(own, &swap.path, symbol)
                })
                && variants.holds(&self.doc, own, &v);
            if drawn {
                variants.set(&mut self.doc, &named, Some(&v));
            }
        }
        // A symbol made a variant after one that has it as a replacement can end that one's link.
        self.doc.drop_broken_variants();
    }

    /// Drop the object just read when it is an envelope's own: a group on `%_` lines, before the
    /// envelope's dictionary. It holds the mesh that shapes the envelope, or, while the envelope's
    /// contents are being edited, those contents (the mesh then is in the dictionary); either way the
    /// distorted art follows on plain lines. The source text in the contents stays, hidden, as the
    /// dictionary's does. The group is kept in [`Reader::envelope_art`] for the envelope to be made
    /// of; a hidden envelope's is hidden, and what it holds isn't. Whether it was dropped.
    pub(super) fn drop_envelope_art(&mut self) -> bool {
        let Some(n) = self.last_object() else { return false };
        let id = n.id;
        if !matches!(n.kind, NodeKind::Group { .. }) || !self.hidden_ids.contains(&id) {
            return false;
        }
        let mut slots = vec![];
        let mut kept_steps = 0;
        if let Some(f) = self.frames.last_mut()
            && let Some(at) = f.children.len().checked_sub(1)
        {
            let mut group = remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
            show_look_members(&mut group, &self.own_states, &self.joined_hidden);
            // The type of a blend among the contents stays with them, as the type of its steps.
            kept_steps = drop_waiting_blends(&mut group, &mut self.typed_blends, &mut self.blend_art);
            envelope_text_slots(&group, &mut slots);
            for mut slot in slots {
                slot.visible = false;
                self.own_states.insert(slot.id, false);
                f.children.push(slot);
            }
            self.envelope_art = Some(group);
        }
        if kept_steps > 0 {
            self.warn(crate::import::ai::blend::DRAWN);
        }
        self.hidden_ids.remove(&id);
        self.leave_to_drawn_art(id);
        self.set_after_object(false);
        self.group_ended = false;
        true
    }

    /// Do the layers being read show, and the text that was never updated whose art is being read?
    pub(super) fn shown(&self) -> bool {
        self.frames.iter().all(|f| match &f.kind {
            Kind::Layer(a) => a.visible,
            Kind::LegacyText => !f.gs.hidden,
            _ => true,
        })
    }

    /// Is the art being read an opacity mask's? It is on `%_` lines and still shapes what shows.
    pub(super) fn in_mask(&self) -> bool {
        self.frames.iter().any(|f| matches!(f.kind, Kind::Mask))
    }

    /// Is the art being read in a dictionary in its layer, as the contents of an envelope and an opacity mask's art are?
    /// That of text that was never updated is where the text is, and doesn't count.
    pub(super) fn in_dictionary(&self) -> bool {
        let mut in_layer = self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Layer(_)));
        in_layer.any(|f| matches!(f.kind, Kind::Obj(_)) && !is_legacy_text(f))
    }

    /// May the document have type below the object read next that can wrap around it: type read before it
    /// ([`Self::type_in_layer`]), or the type of the wraparound text it is in, which can move below it
    /// ([`Self::end_wraparound`])?
    fn type_may_be_below(&self) -> bool {
        self.type_in_layer || self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Mask)).any(|f| matches!(f.kind, Kind::Wrap))
    }

    /// A blend's record read: the blend's own art (the group of its key objects and spine, on `%_`
    /// lines) and its drawn steps (the group after it) become one live blend, or, where they can't,
    /// the drawn steps stay, without the blend's own art drawn over them (see [`super::blend`]).
    /// A blend whose key objects hold type, or whose steps type may wrap around, waits for the type
    /// ([`Self::wait_for_key_type`]).
    pub(super) fn end_blend(&mut self) {
        let Some((_, hex)) = self.blend_record.take() else { return };
        let mut record = crate::import::ai::blend::hex_bytes(&hex).as_deref().and_then(crate::import::ai::blend::record);
        // The record's distance is in the art's units, and the art is at its size here.
        if let Some(BlendSpacing::Distance(d)) = record.as_mut().and_then(|r| r.spacing.as_mut()) {
            *d = crate::import::ai::blend::scaled_distance(*d, self.space_scale());
        }
        let in_compound = self.in_compound();
        if self.wait_for_key_type(&mut record) {
            // Whether it is live is known once its type is laid out, after the groups around it end.
            let steps = |f: &Frame| f.children.get(last_kept(&f.children, &self.legacy_left_out)?).map(|n| (n.id, n.visible));
            let waits = self.frames.last().and_then(steps);
            if let Some((id, visible)) = waits {
                self.skip_if(visible);
                self.partly_read.insert(id);
            }
            // The state block that follows is the drawn steps', which the live blend takes over.
            self.look_ended = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id);
            self.set_after_object(true);
            self.group_ended = true;
            return;
        }
        self.unread_blend_ended(false);
        let type_below = self.type_may_be_below();
        let roles = &self.blend_roles;
        let Some(f) = self.frames.last_mut() else { return };
        // Text of an older format version with no art is neither: it leaves the document.
        let before = |end: usize| f.children.get(..end).and_then(|c| last_kept(c, &self.legacy_left_out));
        let Some(drawn) = before(f.children.len()) else { return };
        let Some(at) = before(drawn) else { return };
        let (Some(edit), Some(steps)) = (f.children.get(at), f.children.get(drawn)) else { return };
        if !self.blend_art.holds_parts(edit, roles) {
            return;
        }
        // Left as its drawn steps, it counts as in [`Self::skip_if`]; live, only in a compound path,
        // which has no live members.
        let left = usize::from(steps.visible || in_compound);
        let own_art = edit.id;
        if !matches!(steps.kind, NodeKind::Group { clip: false, .. }) {
            // The steps aren't a group of drawn steps: the blend's own art goes all the same, so
            // its keys and spine aren't drawn over what the file draws.
            self.skipped += left;
            remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
            self.leave_to_drawn_art(own_art);
            self.unread_blend_ended(true);
            self.warn(crate::import::ai::blend::DRAWN);
            return;
        }
        // The live blend, or its steps, is the last object read, as a group is after its end.
        self.plugin_ended = None;
        // Type that isn't waited for can't be compared: the drawn steps stay, with theirs. So they do where
        // the blend's own art lacks something, which its steps can lack too.
        let whole = !self.missing_in.contains_key(&own_art);
        let record = record.filter(|_| whole && !self.blend_art.holds_type(edit) && !self.blend_art.holds_type(steps));
        let wraps = f.wraps.forget(drawn);
        let mut steps = f.children.remove(drawn);
        let mut edit = remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
        // A hidden blend's steps are hidden as one, and so is what its keys hold.
        for art in [&mut steps, &mut edit] {
            show_look_members(art, &self.own_states, &self.joined_hidden);
        }
        // A live blend has one set of text wrap options, and type wraps around its bounds: steps with
        // several, or with some on a part of them, stay as drawn, and so do those that can't wait for the
        // type below them, which may wrap around the outline of each.
        // Steps that an asset lists or a variable is bound to stay too.
        let referenced = !self.referenced.is_empty()
            && steps.children().into_iter().flatten().any(|step| crate::import::ai::blend::any_node(step, &|n| self.referenced.contains(&n.id)));
        let live = record.filter(|_| !referenced).and_then(|record| {
            let wrap = if crate::import::ai::blend::has_wrap_options(&steps) {
                if type_below {
                    return None;
                }
                Some(steps.found_text_wrap()?)
            } else {
                None
            };
            crate::import::ai::blend::live_blend(&edit, &steps, &record, roles, &mut self.blend_budget).map(|kind| (kind, wrap))
        });
        // The steps, or the blend in their place, go after text left out that followed them.
        match live {
            Some((kind, wrap)) => {
                // The steps the blend lays out count as the objects they draw, as its drawn steps
                // did (they were counted as read).
                let mut blend = Node::new(self.doc.alloc_id(), kind);
                (blend.name, blend.visible, blend.locked) = (steps.name.take(), steps.visible, steps.locked);
                (blend.opacity, blend.blend, blend.isolate, blend.knockout, blend.knockout_shape) =
                    (steps.opacity, steps.blend, steps.isolate, steps.knockout, steps.knockout_shape);
                // Its note, URL and data (object tags) too, and the text wrap options that the steps share.
                blend.extras_mut().attrs = steps.extras_mut().attrs.take();
                if wrap.is_some() {
                    blend.extras_mut().wrap = wrap;
                }
                // On `%_` lines as its steps are, it is an object after its drawn look
                // ([`Self::style_marker`]), and an object that comes in keeps what it holds. On plain
                // lines, its keys are its own, not copies on `%_` lines that the `strip` of a look
                // around it would remove.
                if self.hidden_ids.contains(&steps.id) {
                    self.hidden_ids.insert(blend.id);
                } else {
                    keep_contents(&blend, &mut self.hidden_ids, &mut self.kept_type);
                }
                show_look_members(&mut blend, &self.own_states, &self.joined_hidden);
                // Steps with a state of their own give it to the blend.
                if let Some(own) = self.own_states.get(&steps.id).copied() {
                    self.own_states.insert(blend.id, own);
                }
                super::perspective::take_plane(&mut blend, &steps);
                let promoted_wrap = wrap.is_some() && steps.extras().wrap.is_none();
                self.drawn_steps.remember(&blend, steps.kind, promoted_wrap);
                self.skipped += usize::from(in_compound);
                if is_wrap_object(&blend) {
                    f.wraps.note(f.children.len());
                }
                f.children.push(blend);
            }
            None => {
                self.skipped += left;
                self.partly_read.insert(steps.id);
                if wraps {
                    f.wraps.note(f.children.len());
                }
                f.children.push(steps);
                self.warn(crate::import::ai::blend::DRAWN);
            }
        }
        self.leave_to_drawn_art(own_art);
        // The blend's own state block follows its record, as a group's follows its end.
        self.look_ended = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id);
        self.set_after_object(true);
        self.group_ended = true;
    }

    /// A blend that isn't made live ended ([`PluginEnded::Blend`]): its style marker may follow.
    pub(super) fn unread_blend_ended(&mut self, own_art_out: bool) {
        let last = self.frames.last().and_then(|f| f.children.last());
        self.plugin_ended = last.map(|n| (n.id, PluginEnded::Blend { own_art_out }));
    }

    /// A plug-in group's `XP` right after its drawn art: the dictionary and the state block that
    /// follow are the plug-in group's, as a group's follow its end. They go to its drawn group, or
    /// the live envelope that took that group's place. Text of an older format version with no art
    /// after it goes here, as it would when the container closes ([`Self::pop_frame`]), so that the
    /// group is the last object.
    pub(super) fn plugin_group_ended(&mut self) {
        let Some(f) = self.frames.last_mut() else { return };
        let Some(at) = last_kept(&f.children, &self.legacy_left_out) else { return };
        if let Some(n) = f.children.get(at).filter(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Envelope { .. })) {
            (self.plugin_group, self.look_ended) = (Some(n.id), Some(n.id));
            f.children.truncate(at + 1);
            self.set_after_object(true);
            self.group_ended = true;
        }
    }

    /// The blend whose record was just read waits for the text document's type when its key objects
    /// hold text slots ([`crate::import::ai::blend::TypedBlend`]), or when its drawn steps have text wrap
    /// options and there is type below them that may wrap around each ([`Self::type_in_layer`]): its own art stays, hidden, before
    /// its drawn steps, and its record is taken. It waits on a layer, outside opacity masks, compound
    /// paths, wraparound text and dictionaries, when it holds no other blend that waits, its key
    /// objects no type that a look draws and none of its art an object the reader couldn't read, and
    /// while no more wait than the limits allow. Whether it waits.
    fn wait_for_key_type(&mut self, record: &mut Option<crate::import::ai::blend::Record>) -> bool {
        use crate::import::ai::blend::{MAX_KEY_SLOTS, MAX_TYPED_BLENDS, TypedBlend};
        let on_layer = self.frames.iter().all(|f| matches!(f.kind, Kind::Layer(_) | Kind::Group | Kind::Clip))
            && self.frames.iter().any(|f| matches!(f.kind, Kind::Layer(_)))
            && self.symbol.is_none()
            && self.pattern.is_none()
            && self.graph.is_none();
        let Some(f) = self.frames.last_mut() else { return false };
        let before = |end: usize| f.children.get(..end).and_then(|c| last_kept(c, &self.legacy_left_out));
        let Some(drawn) = before(f.children.len()) else { return false };
        let Some(at) = before(drawn) else { return false };
        // Without art of the blend's own before its steps, the objects there aren't its.
        if !f.children.get(at).is_some_and(|n| self.blend_art.holds_parts(n, &self.blend_roles)) {
            return false;
        }
        // A blend in this one's art is part of what this one draws: it keeps its drawn steps.
        let mut nested = 0;
        for i in [at, drawn] {
            if let Some(n) = f.children.get_mut(i) {
                nested += drop_waiting_blends(n, &mut self.typed_blends, &mut self.blend_art);
            }
        }
        if nested > 0 {
            self.warn(crate::import::ai::blend::DRAWN);
            return false;
        }
        // What rules a blend out without a look at its art comes first.
        if !on_layer || record.is_none() || self.typed_blends.len() >= MAX_TYPED_BLENDS {
            return false;
        }
        let (Some(edit), Some(steps)) = (f.children.get(at), f.children.get(drawn)) else { return false };
        // The blend's own dictionary, and that of a group around it, come after the record: their options
        // aren't the steps'.
        let wrapped_steps = crate::import::ai::blend::has_wrap_options(steps);
        if !(self.type_in_layer && wrapped_steps) && !self.blend_art.holds_type(edit) {
            return false;
        }
        let mut look_type = false;
        edit.walk(&mut |n| look_type |= super::is_look_slot(n.name.as_deref()));
        let roles: HashMap<_, _> = edit.children().into_iter().flatten().filter_map(|c| Some((c.id, self.blend_roles.get(&c.id)?.clone()))).collect();
        let mut slots = vec![];
        envelope_text_slots(edit, &mut slots);
        let slots: Vec<NodeId> = slots.into_iter().map(|s| s.id).collect();
        let waiting = self.typed_blends.iter().map(|b| b.slots.len()).sum::<usize>();
        let waits = !look_type
            && !roles.is_empty()
            && matches!(edit.kind, NodeKind::Group { clip: false, .. })
            && matches!(steps.kind, NodeKind::Group { clip: false, .. })
            && waiting.saturating_add(slots.len()) <= MAX_KEY_SLOTS
            && !self.unread.any_in(steps)
            && !self.unread.any_in(edit)
            && !self.missing_in.contains_key(&edit.id);
        let (edit, drawn) = (edit.id, steps.id);
        if waits
            && let Some(record) = record.take()
            && let Some(own) = f.children.get_mut(at)
        {
            own.visible = false;
            f.wraps.forget(at);
            self.blend_art.waits.insert(drawn, edit);
            self.typed_blends.push(TypedBlend { edit, drawn, record, roles, slots, wrapped_steps });
            return true;
        }
        false
    }

    /// The object read last, on `%_` lines before the marker of its style, no longer waits as a blend
    /// for its type and keeps its drawn steps.
    pub(super) fn drop_styled_waiting_blend(&mut self) {
        let Some(id) = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id) else { return };
        if !self.hidden_ids.contains(&id) || !self.waits_as_blend(id) {
            return;
        }
        if let Some(blend) = self.typed_blends.pop()
            && let Some(f) = self.frames.last_mut()
        {
            self.blend_art.waits.remove(&blend.drawn);
            // Its own art is right before its drawn steps, but for art left out.
            let own = |n: &Node| {
                #[cfg(test)]
                super::types::note_blend_look();
                n.id == blend.edit
            };
            if let Some(at) = f.children.iter().rposition(own) {
                remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
            }
            self.warn(crate::import::ai::blend::DRAWN);
        }
    }

    /// The blends that wait for their type in a styled object that goes (`object`) no longer do, nor
    /// do those in its look, the last object read, whose own art goes with the look's other copies on
    /// `%_` lines: they keep their drawn steps. A look that is itself `hidden` keeps its copies.
    pub(super) fn drop_styled_blends(&mut self, object: Option<&mut Node>, hidden: bool) {
        if let Some(object) = object {
            drop_waiting_blends(object, &mut self.typed_blends, &mut self.blend_art);
        }
        let Some(f) = self.frames.last_mut().filter(|_| !hidden) else { return };
        if drop_waiting_blends_in_last(f, &mut self.typed_blends, &mut self.blend_art, &self.legacy_left_out) > 0 {
            self.warn(crate::import::ai::blend::DRAWN);
        }
    }

    /// Is `id` the drawn steps of the blend that was last to wait for its type?
    pub(super) fn waits_as_blend(&self, id: NodeId) -> bool {
        self.typed_blends.last().is_some_and(|b| b.drawn == id)
    }

    /// An envelope's plugin `XP`: the envelope whose dictionary was read last in this container
    /// and its drawn art, the one object read since, become one live envelope, or, where they
    /// can't, the drawn art stays (see [`crate::import::ai::envelope`]). Envelopes left waiting
    /// in containers that closed keep their drawn art.
    pub(super) fn end_envelope(&mut self) {
        let depth = self.frames.len();
        while let Some(p) = self.envelopes.pop_if(|p| p.depth > depth) {
            self.warn(crate::import::ai::envelope::drawn_note(p.typed));
        }
        // The dictionary read last is that of an envelope that stays its drawn art.
        if let Some(f) = self.frames.last_mut()
            && let Some(p) = f.drawn_envelope.take()
        {
            let at = only_kept(&f.children, p.siblings, &self.legacy_left_out);
            let drawn = at.and_then(|at| Some((f.children.get(at)?.id, at)));
            // As below: its style's own fills and strokes aren't its members'.
            self.partly_read.extend(drawn.map(|(id, _)| id));
            self.plugin_ended = drawn.and_then(|(id, at)| Some((id, envelope_ended(at, p.siblings, p.typed, p.slots)?)));
            return;
        }
        if self.envelopes.last().is_none_or(|p| p.depth != depth) {
            return;
        }
        let Some(p) = self.envelopes.pop() else { return };
        if p.typed {
            self.keep_envelope_type(p.siblings);
        }
        let scale = self.space_scale();
        let symbol_scale = self.symbol_scale();
        let pages = self.pages_in_doc();
        let drawn = self.frames.last_mut().and_then(|f| {
            let at = only_kept(&f.children, p.siblings, &self.legacy_left_out)?;
            // Hidden drawn art is hidden as one: what it holds is compared with the envelope, and
            // shows with it.
            show_look_members(f.children.get_mut(at)?, &self.own_states, &self.joined_hidden);
            Some((at, f.children.get(at)?))
        });
        let Some((at, drawn)) = drawn else {
            self.warn(crate::import::ai::envelope::drawn_note(p.typed));
            return;
        };
        // While it is the envelope's drawn art: a live envelope gets an id of its own.
        self.partly_read.insert(drawn.id);
        self.plugin_ended = envelope_ended(at, p.siblings, p.typed, p.slots).map(|ended| (drawn.id, ended));
        // No page shows a hidden one.
        let pages: &[super::Rect] = if drawn.visible { &pages } else { &[] };
        if p.typed {
            self.wait_for_type(p, at);
            return;
        }
        let kinds = (self.envelope_checks > 0).then(|| {
            let on_grid = crate::import::ai::envelope::saved_grid(&p.obj, &p.before, &p.inner, scale);
            Some((crate::import::ai::envelope::live(&p.obj, p.before, p.inner, scale)?, on_grid))
        });
        let Some((kind, on_grid)) = kinds.flatten() else {
            self.warn(crate::import::ai::envelope::DRAWN);
            return;
        };
        // Objects the reader couldn't read come in as the page's art in their place: the envelope's
        // drawn art stays round them.
        let content = match &kind {
            NodeKind::Envelope { content, .. } => content.as_slice(),
            _ => &[],
        };
        // So it does where type masks an object of the contents: the type isn't made yet, and the
        // two can't be compared without it.
        fn masked_by_type(n: &Node) -> bool {
            n.extras().mask.as_ref().is_some_and(|m| !m.disabled && (holds_text_slot(&m.art, 0) || masks_with_text_slot(&m.art, 0)))
                || n.children().into_iter().flatten().any(|c| masked_by_type(c))
        }
        if !p.whole || self.unread.any_in(drawn) || content.iter().any(|c| self.unread.any_in(c) || masked_by_type(c)) {
            self.warn(crate::import::ai::envelope::DRAWN);
            return;
        }
        // The drawn art's own properties (name, visibility, lock, transparency, appearance, mask,
        // attributes) become the envelope's. So does its id, which the XML ids and the assets name
        // it by: the art kept beside it gets a new one, until it takes the envelope's place again.
        let on_hidden_lines = self.hidden_ids.contains(&drawn.id);
        let mut envelope = drawn.clone();
        envelope.kind = kind.clone();
        super::perspective::take_plane(&mut envelope, drawn);
        let (layer, mark) = (self.doc.alloc_id(), self.doc.alloc_id());
        let mut shown = envelope.clone();
        (shown.visible, shown.opacity) = (true, 1.0);
        let mut plain = drawn.clone();
        (plain.visible, plain.opacity) = (true, 1.0);
        // The type in the envelope's own opacity mask isn't made yet, and the mask is the same on
        // both: they are compared without it.
        if drawn.extras().mask.as_ref().is_some_and(|m| holds_text_slot(&m.art, 0) || masks_with_text_slot(&m.art, 0)) {
            (shown.extras_mut().mask, plain.extras_mut().mask) = (None, None);
        }
        // The type of symbols isn't made yet either: an instance of one with type draws nothing here.
        let unmade = |art: &Node| holds_text_slot(art, 0) || masks_with_text_slot(art, 0);
        let both = [&shown, &plain];
        let scaled = symbol_scale.is_some();
        let symbols = crate::import::ai::envelope_symbols::Shown::of(both, &self.doc, &self.symbol_guides, scaled, &unmade);
        // [`Self::finish`] draws the art of a Large Canvas file's symbols larger, and places the instances
        // by that. The two looks are compared as they are then; the instances kept here wait for it.
        let symbols = symbols.and_then(|symbols| symbols.at_scale(symbol_scale, both, &mut self.doc, &self.drawn_steps, &unmade));
        // An instance that cannot be drawn prevents comparison of the two looks. Finding that out can
        // expand the blends and repeats of its symbol, so it takes a check.
        if symbols.is_none() && both.into_iter().any(crate::import::ai::envelope_symbols::holds_instance) {
            self.envelope_checks -= 1;
            self.warn(crate::import::ai::envelope::DRAWN);
            return;
        }
        let patterns = marked_typed_tiles(&self.doc.patterns, mark);
        let shared = crate::import::ai::envelope::Shared { patterns: &patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
        // Each way to draw it takes a check, until one draws alike or its effects need more than is left
        // for them: as its data gives it, mapped from the box of the symbols' art where it holds instances
        // and then from the box the document measures them by, each with the strokes of its paths at their
        // own weight too, then all on the grid the file saves for a warp, which a warp that was scaled may
        // need, since its data keeps its contents at another size.
        let mut ways = std::collections::VecDeque::new();
        for kind in std::iter::once(kind).chain(on_grid) {
            let from_art = symbols.as_ref().and_then(|symbols| symbols.mapped_from_art(&p.obj, &kind, scale));
            for kind in from_art.into_iter().chain([kind]) {
                let unbent = crate::import::ai::envelope::unbent_strokes(&kind);
                ways.push_back((kind, true));
                ways.extend(unbent.map(|kind| (kind, true)));
            }
        }
        let on_layer = (layer, symbols.as_ref());
        let (mut alike, mut nearest) = (false, crate::import::ai::envelope::Nearest::default());
        while !alike
            && self.envelope_checks > 0
            && let Some((kind, may_move)) = ways.pop_front()
        {
            self.envelope_checks -= 1;
            (envelope.kind, shown.kind) = (kind.clone(), kind);
            let most = crate::import::ai::envelope::MAX_ANY;
            match crate::import::ai::envelope::drawn_alike_with(&shown, &plain, on_layer, &shared, pages, &mut self.envelope_spent, most) {
                Ok(()) => alike = true,
                Err(_) if self.envelope_spent.refused => {
                    nearest = Default::default();
                    break;
                }
                Err(near) => {
                    nearest.keep(near, &shown.kind);
                    // In Edit Contents, a grid that draws the contents elsewhere than the drawn art
                    // is checked again moved onto that art, after every other way.
                    if may_move {
                        ways.extend(crate::import::ai::envelope::moved_onto(&shown, &plain).map(|kind| (kind, false)));
                    }
                }
            }
        }
        // The nearest way, where that is near enough for its size.
        if !alike
            && self.envelope_checks > 0
            && let Some((any, kind)) = nearest.take()
        {
            self.envelope_checks -= 1;
            (envelope.kind, shown.kind) = (kind.clone(), kind);
            alike = crate::import::ai::envelope::drawn_alike_with(&shown, &plain, on_layer, &shared, pages, &mut self.envelope_spent, any).is_ok();
        }
        if !alike {
            self.warn(crate::import::ai::envelope::DRAWN);
            return;
        }
        // The contents are the envelope's own now, not a copy on `%_` lines.
        fn forget(n: &Node, hidden: &mut HashSet<NodeId>) {
            hidden.remove(&n.id);
            for c in n.children().into_iter().flatten() {
                forget(c, hidden);
            }
        }
        forget(&envelope, &mut self.hidden_ids);
        // The envelope itself still is one, after its drawn look ([`Self::style_marker`]).
        if on_hidden_lines {
            self.hidden_ids.insert(envelope.id);
        }
        for c in envelope.children().into_iter().flatten() {
            self.drop_masked_looks(c);
        }
        if let Some(f) = self.frames.last_mut()
            && let Some(slot) = f.children.get_mut(at)
        {
            // Drawn art with a state of its own gives it to the envelope, which has its id.
            let id = envelope.id;
            let mut drawn = std::mem::replace(slot, envelope);
            // Should the drawn art take its place again, its blends of type are as drawn.
            drop_waiting_blends(&mut drawn, &mut self.typed_blends, &mut self.blend_art);
            drawn.id = self.doc.alloc_id();
            self.envelopes_drawn.push((id, drawn));
            // It was counted when its dictionary was read, in this container unless the data is
            // malformed. In a compound path it stays counted, as a live blend does.
            if !self.in_compound() && self.frames.last().is_some_and(|f| f.start == p.start) {
                self.skipped = self.skipped.saturating_sub(1);
            }
        }
    }
}

impl Reader<'_> {
    /// The source type of the envelope whose drawn art was just read, the slots before that art
    /// (at `at` in this container), is the envelope's own and not a copy on `%_` lines, unless the
    /// art is on them too: the look of an object around the envelope keeps it
    /// ([`Reader::kept_type`]).
    fn keep_envelope_type(&mut self, at: usize) {
        let Some(f) = self.frames.last() else { return };
        if f.children.get(at).is_some_and(|drawn| self.hidden_ids.contains(&drawn.id)) {
            return;
        }
        let before = f.children.get(..at).unwrap_or_default();
        for slot in before.iter().rev().take_while(|n| is_type_slot(n) && self.own_states.get(&n.id) == Some(&false)) {
            // The slots before one kept already are kept too.
            if !self.kept_type.insert(slot.id) {
                break;
            }
        }
    }

    /// The drawn art that may take a live envelope's place again ([`super::Structure::envelopes_drawn`])
    /// shows as the envelope does: one in a hidden object's look shows in the look.
    pub(super) fn show_drawn_art_as_envelopes(&mut self) {
        if self.envelopes_drawn.is_empty() {
            return;
        }
        let mut shown = HashMap::new();
        self.doc.walk(|n| {
            if matches!(n.kind, NodeKind::Envelope { .. }) {
                shown.insert(n.id, n.visible);
            }
        });
        for (id, drawn) in &mut self.envelopes_drawn {
            drawn.visible = shown.get(id).copied().unwrap_or(drawn.visible);
        }
    }

    /// Drops the drawn looks kept ([`Reader::masked_looks`]) for the objects in `content`, an object an envelope
    /// bends, and in its opacity masks: the envelope is compared with its drawn art with all of it in.
    fn drop_masked_looks(&mut self, content: &Node) {
        if !self.masked_looks.is_empty() {
            vectorcraft_doc::swatches::walk_with_masks(content, &mut |n| {
                self.masked_looks.remove(&n.id);
            });
        }
    }

    /// An envelope of type `p` whose drawn art was just read (the object at `at` in this container):
    /// it waits for its type to be laid out ([`crate::import::ai::envelope::TypedEnvelope`]), unless
    /// objects the reader couldn't read are in it, or too many already wait. Then it keeps its
    /// drawn art and its type, hidden.
    fn wait_for_type(&mut self, p: PendingEnvelope, at: usize) {
        let Some(drawn) = self.frames.last().and_then(|f| f.children.get(at)) else { return };
        // Type in the opacity masks of the contents isn't laid out with theirs.
        if self.typed_envelopes.len() >= crate::import::ai::envelope::MAX_CHECKED
            || !p.whole
            || std::iter::once(drawn).chain(&p.before).chain(&p.inner).any(|n| self.unread.any_in(n))
            || p.before.iter().chain(&p.inner).any(|n| masks_with_text_slot(n, 0))
        {
            self.warn(crate::import::ai::envelope::TYPE_DRAWN);
            return;
        }
        let (drawn, scale) = (drawn.id, self.space_scale());
        for n in p.before.iter().chain(&p.inner) {
            self.drop_masked_looks(n);
        }
        self.typed_envelopes.push(crate::import::ai::envelope::TypedEnvelope { obj: p.obj, before: p.before, inner: p.inner, drawn, scale });
    }
}

impl Reader<'_> {
    /// The slot of each text object with a painted frame, those in the art of opacity masks and of
    /// patterns' tiles included, becomes an empty text object in that frame, painted as its type path
    /// ([`TextObject::type_path_paint`]): the import gives the paint to the type that fills the slot.
    /// The frame shows with the transparency the text object ends up with; one that its own art sets
    /// differently goes on its fill and stroke. For type that took the place of its groups, that is the
    /// transparency it had in them: theirs is over the frame and the type both.
    pub(super) fn paint_slot_frames(&mut self) {
        let frames = std::mem::take(&mut self.painted_frames);
        let looks = std::mem::take(&mut self.ungrouped_looks);
        if frames.is_empty() {
            return;
        }
        let mut slots = PaintedSlots { frames, looks, differs: false, done: HashMap::new() };
        for (id, at) in self.doc.index_paths(slots.frames.keys().copied()) {
            let (Some(frame), Some(slot)) = (slots.frames.remove(&id), self.doc.node_mut_at(&at)) else { continue };
            slots.paint(slot, frame);
        }
        // What is left is in the art of opacity masks or of patterns' tiles, or left out. The drawn art
        // kept aside for live envelopes has the masks of what took its place.
        if !slots.frames.is_empty() {
            for layer in &mut self.doc.layers {
                if let Some(painted) = slots.masks_in(layer, false) {
                    *layer = Arc::new(painted);
                }
            }
            for (_, n) in &mut self.envelopes_drawn {
                if let Some(painted) = slots.masks_in(n, false) {
                    *n = painted;
                }
            }
            // The slots of patterns' tiles, and of the masks there.
            for art in self.doc.patterns.iter_mut().flat_map(|p| &mut p.art) {
                if let Some(painted) = slots.masks_in(art, true) {
                    *art = Arc::new(painted);
                }
            }
        }
        if slots.differs {
            self.warn(FRAME_TRANSPARENCY);
        }
    }

    /// The painted frames in `art`, that of the symbol this reader reads, made as
    /// [`Self::paint_slot_frames`] makes them on the layers. They are kept beside the art, which has
    /// only the slots until the file is read ([`Self::paint_symbol_frames`]): the box of a symbol the
    /// page draws instead is measured without its type, which can be out of its frame. A pattern on a
    /// frame is left out, with a note, unless the symbol's patterns are placed in its own space
    /// (`pattern_space`).
    pub(super) fn keep_symbol_frames(&mut self, art: &[Arc<Node>], pattern_space: bool) {
        if self.painted_frames.is_empty() {
            return;
        }
        self.doc.layers = art.to_vec();
        self.paint_slot_frames();
        let mut frames = HashMap::new();
        for n in std::mem::take(&mut self.doc.layers) {
            n.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    frames.insert(n.id, t.clone());
                }
            });
        }
        let mut patterns = false;
        for paint in frames.values_mut().filter_map(|t| t.type_path_paint.as_mut()).filter(|_| !pattern_space) {
            let all = paint.items.len();
            paint.items.retain(|i| !matches!(i.paint(), Paint::Pattern { .. }));
            patterns |= paint.items.len() < all;
        }
        if patterns {
            self.warn(SYMBOL_FRAME_PATTERN);
        }
        self.symbol_frames = frames;
    }

    /// The slots in the symbols' art take the painted frames kept for them.
    pub(super) fn paint_symbol_frames(&mut self) {
        fn paint(n: &mut Arc<Node>, frames: &mut HashMap<NodeId, Box<TextObject>>, depth: usize) {
            if frames.is_empty() || depth > MAX_DEPTH || !holds_text_slot(n, depth) {
                return;
            }
            let n = Arc::make_mut(n);
            if let Some(t) = frames.remove(&n.id) {
                n.kind = NodeKind::Text(t);
            }
            n.children_mut().into_iter().flatten().for_each(|c| paint(c, frames, depth + 1));
        }
        let mut frames = std::mem::take(&mut self.symbol_frames);
        if !frames.is_empty() {
            self.doc.symbols.iter_mut().for_each(|s| paint(&mut s.art, &mut frames, 0));
        }
    }
}

/// The painted frames that [`Reader::paint_slot_frames`] gives to their text objects' slots.
struct PaintedSlots {
    /// [`Reader::painted_frames`].
    frames: HashMap<NodeId, (Node, bool)>,
    /// [`Reader::ungrouped_looks`].
    looks: HashMap<NodeId, (f32, BlendMode, bool, bool)>,
    /// A frame's own transparency has no place beside its text object's.
    differs: bool,
    /// The mask art passed so far by its address, held so that no other takes it, and what it became
    /// when that is other art: art that several objects share stays shared.
    done: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
}

impl PaintedSlots {
    /// `slot` as an empty text object in its painted `frame`, whose art sets a transparency of its own
    /// or not.
    fn paint(&mut self, slot: &mut Node, (frame, own): (Node, bool)) {
        let NodeKind::Path { path, .. } = frame.kind else { return };
        let mut paint = (*frame.appearance).clone();
        let look = self.looks.get(&slot.id).copied().unwrap_or_else(|| look_of(slot));
        self.differs |= own && keep_frame_transparency(&mut paint, (frame.opacity, frame.blend), frame.knockout_shape, look);
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.set_new_frame(path);
        text.type_path_paint = Some(Box::new(paint));
        slot.kind = NodeKind::Text(Box::new(text));
    }

    /// `n` with the slots painted in the opacity masks on it and on the objects in it, and in mask art
    /// (`in_mask`) its own and those of the objects in it; `None` when there are none.
    fn masks_in(&mut self, n: &Node, in_mask: bool) -> Option<Node> {
        let differs = self.differs;
        let mask = n.extras().mask.as_deref().and_then(|m| self.mask_art(&m.art));
        if n.extras().mask.as_deref().is_some_and(|m| m.disabled) {
            // A disabled mask shapes nothing that shows, so how a frame in it draws has no note.
            self.differs = differs;
        }
        let mut changed = vec![];
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            changed.extend(self.masks_in(c, in_mask).map(|c| (i, Arc::new(c))));
        }
        let frame = if in_mask { self.frames.get(&n.id).cloned() } else { None };
        if mask.is_none() && changed.is_empty() && frame.is_none() {
            return None;
        }
        let mut n = with_parts(n, mask, changed);
        if let Some(frame) = frame {
            self.paint(&mut n, frame);
        }
        Some(n)
    }

    /// Mask art `art` with its slots painted; `None` when it has none.
    fn mask_art(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        if let Some((_, done)) = self.done.get(&Arc::as_ptr(art)) {
            return done.clone();
        }
        let painted = self.masks_in(art, true).map(Arc::new);
        self.done.insert(Arc::as_ptr(art), (art.clone(), painted.clone()));
        painted
    }
}

/// Put the opacity and blending mode `own` that the frame or path of some type was painted with on its fill and stroke,
/// `paint`, where the type's transparency is `look` → whether the frame shows differently for it ([`FRAME_TRANSPARENCY`]).
/// A fill or stroke can't have the knockout shape setting `shape` that the frame was painted with, so another one than the
/// type's shows differently, also at 0%: in a knockout group, art at 0% whose opacity doesn't define its knockout shape
/// still removes what is below it. At 0% a blending mode makes no difference.
pub(super) fn keep_frame_transparency(paint: &mut Appearance, own: (f32, BlendMode), shape: bool, look: PartState) -> bool {
    if own == (look.0, look.1) || (own.0 <= 0.0 && look.0 <= 0.0) {
        return shape != look.3;
    }
    // A fill and a stroke that are see-through one by one show each other where they overlap, and in a
    // text object that is see-through as a whole they can't be less so.
    let opaque = look == NO_TRANSPARENCY;
    for item in paint.items.iter_mut().filter(|_| opaque) {
        let (opacity, blend) = match item {
            AppearanceItem::Fill(f) => (&mut f.opacity, &mut f.blend),
            AppearanceItem::Stroke(s) => (&mut s.opacity, &mut s.blend),
        };
        (*opacity, *blend) = (*opacity * own.0, own.1);
    }
    !opaque || shape != look.3 || paint.items.len() > 1
}

/// `n` with `mask` as the art of its opacity mask, where there is one, and each of `children` in the
/// place it names.
pub(crate) fn with_parts(n: &Node, mask: Option<Arc<Node>>, children: Vec<(usize, Arc<Node>)>) -> Node {
    let mut n = n.clone();
    if let Some(art) = mask
        && let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
    {
        m.art = art;
    }
    if let Some(slots) = n.children_mut().filter(|_| !children.is_empty()) {
        for (i, c) in children {
            if let Some(slot) = slots.get_mut(i) {
                *slot = c;
            }
        }
    }
    n
}

/// What an envelope's `XP` ended ([`Reader::plugin_ended`]): its art is the child at `at`, after
/// `slots` of its text slots when it is right after the `siblings` its dictionary was read after.
/// `None` when type left out lies between the slots of one that holds type (`typed`) and its art.
fn envelope_ended(at: usize, siblings: usize, typed: bool, slots: usize) -> Option<PluginEnded> {
    let slots = if at == siblings { slots } else { 0 };
    (!typed || slots > 0).then_some(PluginEnded::Envelope(slots))
}

/// The transparency of `n`: its opacity, blending mode, isolation and knockout shape.
pub(super) fn look_of(n: &Node) -> PartState {
    (n.opacity, n.blend, n.isolate, n.knockout_shape)
}

/// Is `n` the slot of type that the file's art holds (not of type that a look draws)?
fn is_type_slot(n: &Node) -> bool {
    let name = n.name.as_deref();
    slot_of(name).is_some() && !super::is_look_slot(name)
}

/// The blends in `n` that wait for their type (`waiting`) no longer do and keep their drawn steps:
/// their own art goes. Returns how many there were.
pub(super) fn drop_waiting_blends(n: &mut Node, waiting: &mut Vec<crate::import::ai::blend::TypedBlend>, art: &mut BlendArt) -> usize {
    /// Take the objects `gone` out of `n` and of what is in it, as far down as `holders` go.
    fn take_out(n: &mut Node, gone: &HashSet<NodeId>, holders: &HashSet<NodeId>) {
        if !holders.contains(&n.id) {
            return;
        }
        let Some(children) = n.children_mut() else { return };
        children.retain(|c| !gone.contains(&c.id));
        for c in children.iter_mut().filter(|c| holders.contains(&c.id)) {
            take_out(Arc::make_mut(c), gone, holders);
        }
    }
    let (mut gone, mut holders) = (HashSet::new(), HashSet::new());
    art.take_waiting(n, &mut gone, &mut holders);
    if !gone.is_empty() {
        waiting.retain(|b| !gone.contains(&b.edit));
        take_out(n, &gone, &holders);
    }
    gone.len()
}

/// [`drop_waiting_blends`] for the last object of `frame`. Where that is itself the drawn steps of a
/// blend that waits, the blend's own art goes from beside it. `left_out` as [`remove_group`] takes it.
pub(super) fn drop_waiting_blends_in_last(
    frame: &mut Frame,
    waiting: &mut Vec<crate::import::ai::blend::TypedBlend>,
    art: &mut BlendArt,
    left_out: &HashSet<NodeId>,
) -> usize {
    let Some(last) = frame.children.last_mut() else { return 0 };
    let own = waiting.iter().find(|b| b.drawn == last.id).map(|b| b.edit);
    let count = drop_waiting_blends(last, waiting, art);
    if let Some(at) = own.and_then(|own| frame.children.iter().rposition(|n| n.id == own)) {
        frame.children.remove(at);
        frame.wraps.remove(at, at);
        join_left_out(frame, at, left_out);
    }
    count
}

/// Does `node` hold a text slot?
pub(super) fn has_text_slot(node: &Node) -> bool {
    let mut slots = vec![];
    envelope_text_slots(node, &mut slots);
    !slots.is_empty()
}

/// The source text inside an envelope options dictionary, carried through its containing metadata
/// (not type that a look draws, which isn't the envelope's source text).
fn envelope_text_slots(node: &Node, out: &mut Vec<Node>) {
    if super::is_look_slot(node.name.as_deref()) {
        return;
    }
    if slot_of(node.name.as_deref()).is_some() {
        out.push(node.clone());
    } else if let Some(children) = node.children() {
        for child in children {
            envelope_text_slots(child, out);
        }
    }
}

/// The text objects written twice in `nodes` (a file's layers, or a symbol's art), plainly and on
/// `%_` lines: the commented copy (`hidden`) of a story that also has a plain one goes. The text objects
/// `keys` in the key objects of blends that wait for their type are no copies, and stay. Nor is type that
/// waits to be compared with its drawn look (`waiting`) a copy of another frame of its thread.
pub(super) fn drop_commented_copies(
    nodes: &mut Vec<Arc<Node>>,
    hidden: &HashSet<NodeId>,
    keys: &HashSet<NodeId>,
    waiting: impl Iterator<Item = NodeId>,
) {
    /// The stories with a plain text object, and which of their frames it is.
    type Frames = BTreeSet<(u32, usize)>;
    fn plain(nodes: &[Arc<Node>], hidden: &HashSet<NodeId>, out: &mut Frames) {
        for n in nodes {
            match slot_of(n.name.as_deref()) {
                Some(Some(story)) if !hidden.contains(&n.id) => {
                    out.insert((story, slot_frame(n.name.as_deref())));
                }
                _ => {
                    if let Some(c) = n.children() {
                        plain(c, hidden, out);
                    }
                }
            }
        }
    }
    fn drop(nodes: &mut Vec<Arc<Node>>, copy: &dyn Fn(NodeId, Option<&str>) -> bool) {
        nodes.retain(|n| !copy(n.id, n.name.as_deref()));
        for n in nodes.iter_mut() {
            if n.children().is_some_and(|c| !c.is_empty())
                && let Some(c) = Arc::make_mut(n).children_mut()
            {
                drop(c, copy);
            }
        }
    }
    let mut frames = Frames::new();
    plain(nodes, hidden, &mut frames);
    if !frames.is_empty() {
        let waiting: HashSet<NodeId> = waiting.collect();
        drop(nodes, &|id, name| {
            let Some(story) = slot_of(name).flatten().filter(|_| hidden.contains(&id) && !keys.contains(&id)) else { return false };
            if waiting.contains(&id) {
                frames.contains(&(story, slot_frame(name)))
            } else {
                frames.range((story, 0)..=(story, usize::MAX)).next().is_some()
            }
        });
    }
}

/// A node and its index among its siblings.
type Indexed = (usize, Node);

/// The type among the members of a compound path, its paths, and the order in which they paint.
type PaintedParts = (Vec<Node>, Vec<Node>, Vec<PaintedPart>);

/// Nodes, and the indexes of the clipping paths among them.
type NodesAndClips = (Vec<Node>, Vec<usize>);

/// How type and paths in one compound path clip together ([`Reader::type_shape`]).
#[derive(Debug)]
enum TypeShape {
    /// One text object with no transparency other than the one it was painted with, which is the compound path's only member.
    Alone,
    /// The area that any of the parts covers, each path on its own: a plain group.
    United,
    /// The area that the letters or the paths together, with their holes, cover: a plain group.
    Beside,
    /// The area that an odd number of the parts covers: a live compound shape.
    EvenOdd,
    /// The area that either the letters or the paths cover: a live compound shape.
    Cut,
    /// The letters where `cut` doesn't overlap them, `cut` beside the letters, and `added`: a live compound shape. Either
    /// can be empty.
    Wound { cut: PathData, added: PathData },
}

/// What goes beside the paths of a compound path that type doesn't clip with ([`Reader::beside_paths`]).
#[derive(Debug, Default)]
struct BesidePaths {
    /// Under the paths, from bottom to top.
    under: Vec<Node>,
    /// Over them.
    over: Vec<Node>,
    /// The fills among these that were read apart from the paths. They have the paths' transparency.
    own_fills: HashSet<NodeId>,
    /// The fill rule of the last path that paints, where its fill is one of those.
    rule: Option<FillRule>,
}

/// What paints in a compound path that type and paths clip in ([`Reader::painted_parts`]).
#[derive(Debug)]
enum PaintedPart {
    /// The text object at this place among the ones that clip.
    Type(usize),
    /// The paths together.
    Paths,
    /// An object that a compound path in it paints apart.
    Apart(Box<Node>),
}

/// What a clipping path made of type and paths paints, from bottom to top each ([`Reader::with_type_paint`]).
#[derive(Debug, Default)]
pub(super) struct TypePaint {
    /// The frames of area type and the paths that type runs along.
    pub(super) behind: Vec<Node>,
    /// Fills, under the art.
    pub(super) under: Vec<Node>,
    /// Strokes, over the art.
    pub(super) over: Vec<Node>,
    /// `before` until the transparency written last took its place ([`Reader::restore_paths_transparency`]).
    replaced: Option<PartState>,
    /// The transparency the clipping path took from its last path, when it has any of that: not one written after it, which
    /// is also theirs.
    before: Option<PartState>,
    /// The transparencies of the containers around the clipping path that it is a part of, from the innermost out
    /// ([`Reader::parts_transparency`]). Its own has them over it already.
    containers: Vec<PartState>,
    /// The detached fills in `under` whose transparency is the clipping path's, including fills from nested compound paths,
    /// and the type there, also in plain groups, that was painted with the path's transparency ([`Reader::painted_types`]).
    own: HashSet<NodeId>,
}

/// What a compound path's transparency is that of in the group that holds its paths and the type beside them
/// ([`Reader::beside_type`]), or its parts with the drawn looks of some ([`Reader::keep_part_states`]).
#[derive(Debug)]
pub(super) struct PathStates {
    /// The transparency of each of the paths, and of the type painted with theirs, also in plain groups.
    states: HashMap<NodeId, PartState>,
    /// How many objects are looked at to find them.
    looked: usize,
    /// Did they get it back after another took its place ([`Reader::restore_paths_transparency`])?
    restored: bool,
}

/// Remove a group and the lifted masks immediately before it, adjusting the places of the remaining clipping paths and wrap
/// objects. Of the objects left out (`left_out`) that this puts side by side, one stays ([`join_left_out`]).
pub(super) fn remove_group(
    frame: &mut Frame,
    at: usize,
    wrapped_masks: &mut HashMap<NodeId, NodeId>,
    type_paints: &mut HashMap<NodeId, TypePaint>,
    left_out: &HashSet<NodeId>,
) -> Node {
    let group = frame.children.remove(at);
    let mut start = at;
    if !wrapped_masks.is_empty() {
        while let Some(mask) = start.checked_sub(1).and_then(|i| frame.children.get(i)).map(|n| n.id) {
            if wrapped_masks.get(&mask) != Some(&group.id) {
                break;
            }
            wrapped_masks.remove(&mask);
            type_paints.remove(&mask);
            start -= 1;
        }
    }
    if start < at {
        frame.children.drain(start..at);
    }
    frame.wraps.remove(start, at);
    if frame.clips.last().is_some_and(|&i| i >= start) {
        frame.clips.retain_mut(|i| {
            if *i > at {
                *i -= at - start + 1;
            } else if *i >= start {
                return false;
            }
            true
        });
    }
    join_left_out(frame, start, left_out);
    group
}

impl TypePaint {
    fn is_empty(&self) -> bool {
        self.behind.is_empty() && self.under.is_empty() && self.over.is_empty()
    }

    /// The fills among `own`, without the type.
    fn own_fills(&self) -> impl Iterator<Item = &Node> {
        self.under.iter().filter(|n| self.own.contains(&n.id) && members_drawn(n).0 == 0)
    }

    /// Check the blend of each painted part. A part alone in an isolated group takes the group's blend.
    fn isolate_blends(&mut self, blend: BlendMode, shared: bool) -> bool {
        let mut own_blend = false;
        for n in self.behind.iter_mut().chain(&mut self.under).chain(&mut self.over) {
            own_blend |= n.blend != BlendMode::Normal;
            if !shared {
                n.blend = blend;
            }
        }
        own_blend
    }
}

/// Most pairs of segments compared to find where the paths of a compound path wind around its type ([`Reader::type_shape`]).
const MAX_WINDING_PAIRS: usize = 1 << 22;

/// Most characters of type that the paths of its compound path cut.
const MAX_CUT_CHARS: usize = 1 << 14;

/// What outlining a character counts for in [`Reader::type_cut_work`], in pairs of segments compared.
const CUT_CHAR_WORK: usize = 256;

/// Most work an import does on compound paths with type ([`Reader::type_cut_work`]), in pairs of segments compared.
pub(super) const MAX_TYPE_CUT_WORK: usize = 1 << 25;

fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// A painted type mask or a group marked to paint as a clipping path.
fn paints_wraparound_mask(n: &Node) -> bool {
    is_painted(n) || (matches!(n.kind, NodeKind::Group { .. }) && n.extras().clip_pieces)
}

/// Does `n`, or an object in it, show paint? Hidden objects and fills and those at 0% opacity don't. Those on `%_` lines do:
/// they stay in the document. A text object's slot does too: its type is filled in later. Visible Crop Marks are paint
/// without a fill or stroke, around what is visible in the object.
fn shows_paint(n: &Node) -> bool {
    if n.draws_nothing() {
        return false;
    }
    let marked = n.appearance.has_crop_marks();
    let paints = marked || n.appearance.items.iter().any(|i| item_shows(i) && !i.paint().is_none());
    match &n.kind {
        NodeKind::Group { children, .. } => slot_of(n.name.as_deref()).is_some() || children.iter().any(|c| (paints && c.visible) || shows_paint(c)),
        NodeKind::Text(_) => paints || is_painted(n),
        NodeKind::Compound { children, .. } if marked => children.iter().any(|c| c.visible),
        _ => marked || draws_opaque(n, &HashSet::new(), false),
    }
}

/// Is `n`, a clipping path, type or a group with type ([`Reader::type_compound`]), alone or in the group of a linked text
/// object's frames ([`Reader::linked_type_group`])?
fn holds_type(n: &Node) -> bool {
    is_type(n) || matches!(&n.kind, NodeKind::Group { children, .. } if children.iter().any(|c| !type_objects(c).is_empty()))
}

/// Is `n`, a clipping path that holds type ([`holds_type`]), area type or a group with area type?
fn holds_area_type(n: &Node) -> bool {
    let is_area = |n: &Node| type_objects(n).iter().any(|t| matches!(t.kind, TextKind::Area { .. }));
    is_area(n) || matches!(&n.kind, NodeKind::Group { children, .. } if children.iter().any(|c| is_area(c)))
}

/// The text object that `n` is.
fn type_object(n: &Node) -> Option<&TextObject> {
    if let NodeKind::Text(t) = &n.kind { Some(t) } else { None }
}

/// The text objects of `n`, which is type or the group of a linked text object's frames ([`Reader::linked_type_group`]), in
/// the order that the story flows through them.
fn type_objects(n: &Node) -> Vec<&TextObject> {
    match &n.kind {
        NodeKind::Group { children, .. } => children.iter().rev().filter_map(|n| type_object(n)).collect(),
        _ => type_object(n).into_iter().collect(),
    }
}

/// The bounds of the frames of linked type `n` that wind against `mirrored`, where others of its frames don't. Empty when
/// all its frames wind one way.
fn frames_against(n: &Node, mirrored: bool) -> Vec<Option<Rect>> {
    let (mut same, mut against) = (false, vec![]);
    for frame in n.children().into_iter().flatten() {
        let Some(text) = type_object(frame) else { continue };
        if (text.xf.determinant() < 0.0) == mirrored {
            same = true;
        } else {
            against.push(frame.geometric_bounds());
        }
    }
    if same { against } else { vec![] }
}

/// The text objects of `n` ([`type_objects`]), those of linked type each with the part of the story that it has room for.
/// The reader keeps the whole story in the first frame.
fn type_with_its_text(n: &Node) -> Vec<Node> {
    let NodeKind::Group { children, .. } = &n.kind else { return vec![n.clone()] };
    let frames = type_objects(n);
    let (runs, paras) = (vectorcraft_text::thread::story(&frames), vectorcraft_text::thread::story_paras(&frames, &[]));
    let parts = vectorcraft_text::thread::distribute(vectorcraft_text::FontDb::global(), &frames, &runs, &paras);
    let mut out: Vec<Node> = children.iter().rev().filter(|n| is_type(n)).map(|n| Node::clone(n)).collect();
    for (frame, part) in out.iter_mut().zip(parts) {
        if let NodeKind::Text(t) = &mut frame.kind {
            t.set_list_counts(part.list_counts());
            t.first_para_continues = part.continues;
            t.runs = part.runs;
            t.ruby = part.ruby;
            t.set_paragraph_styles(part.paras);
        }
    }
    out
}

fn is_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. })
}

/// How many text objects `n` holds in plain groups, itself included, and how many other objects.
fn members_drawn(n: &Node) -> (usize, usize) {
    match &n.kind {
        NodeKind::Text(_) => (1, 0),
        NodeKind::Group { children, clip: false } => children.iter().fold((0, 0), |(types, others), c| {
            let (t, o) = members_drawn(c);
            (types + t, others + o)
        }),
        _ => (0, 1),
    }
}

/// Whether a node is a path, a compound path, or a plain group of these at any depth.
fn only_paths(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Group { children, clip: false } => children.iter().all(|c| only_paths(c)),
        _ => false,
    }
}

/// Move `kids`, the members of a compound path that type doesn't clip with, to `paths`, and the type among them to `under`,
/// or to `over` once `after_paths`: from the first path on that `gives_paint` holds for, the one whose paint the paths have.
/// A plain group of type alone stays one. In place of one with other objects are its members, with its transparency and
/// state. The paths taken out of a drawn look are still drawn parts.
fn take_type(
    reader: &mut Reader<'_>,
    kids: Vec<Node>,
    paths: &mut Vec<Node>,
    under: &mut Vec<Node>,
    over: &mut Vec<Node>,
    after_paths: &mut bool,
    gives_paint: &dyn Fn(&Reader<'_>, &Node) -> bool,
) {
    for mut k in kids {
        match members_drawn(&k) {
            (0, _) => {
                *after_paths |= gives_paint(reader, &k);
                paths.push(k);
            }
            (_, 0) if !*after_paths => under.push(k),
            (_, 0) => over.push(k),
            // The group stays for the type, with its opacity mask.
            _ if k.extras().mask.is_some() => {
                let children = k.children_mut().map(std::mem::take).unwrap_or_default();
                let children = children.into_iter().map(Arc::unwrap_or_clone).collect();
                let (was_after_paths, mut types, mut types_over) = (*after_paths, vec![], vec![]);
                let start = paths.len();
                take_type(reader, children, paths, &mut types, &mut types_over, after_paths, gives_paint);
                let parts = &mut paths[start..];
                for path in parts.iter_mut() {
                    take_transparency(path, look_of(&k));
                }
                if reader.drawn_parts.contains(&k.id) {
                    reader.drawn_parts.extend(parts.iter().map(|n| n.id));
                }
                // Over the paths when any of the type is, so that no path covers it.
                let to = if was_after_paths || !types_over.is_empty() { &mut *over } else { &mut *under };
                types.append(&mut types_over);
                if let Some(children) = k.children_mut() {
                    children.extend(types.into_iter().map(Arc::new));
                }
                to.push(k);
            }
            _ => {
                let children = k.children_mut().map(std::mem::take).unwrap_or_default();
                let mut children: Vec<Node> = children.into_iter().map(Arc::unwrap_or_clone).collect();
                if reader.drawn_parts.remove(&k.id) {
                    reader.drawn_parts.extend(children.iter().map(|n| n.id));
                }
                for c in &mut children {
                    take_transparency(c, look_of(&k));
                    c.visible &= k.visible;
                    c.locked |= k.locked;
                }
                take_type(reader, children, paths, under, over, after_paths, gives_paint);
            }
        }
    }
}

/// Take off `n`, a member of a clipping path made of type and paths, what it paints: its fills and strokes, and those of
/// the characters and the frame of type. The effects stay: they shape the area it clips to.
fn clear_paint(n: &mut Node) {
    n.appearance = Appearance { effects: n.appearance.effects.clone(), ..Appearance::default() }.into();
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
        }
    }
}

/// The group `n` of a linked text object's frames with the `part` that each paints, as ordinary art. A frame without that
/// part, or one whose part isn't type, stays, unpainted and without effects: the story flows through it. The paths that
/// frames paint, which carry Crop Marks, are between the first frame and the others, as the story's order is that of its
/// first and last object.
fn story_part(n: &Node, part: fn(&Node) -> Option<Node>) -> Node {
    let mut n = n.clone();
    n.extras_mut().clip_pieces = false;
    let Some(frames) = n.children_mut() else { return n };
    let mut marks = vec![];
    for frame in frames.iter_mut() {
        let (painted, other) = match part(frame) {
            Some(painted) if is_type(&painted) => (Some(painted), None),
            other => (None, other),
        };
        marks.extend(other.map(Arc::new));
        *frame = Arc::new(painted.unwrap_or_else(|| {
            let mut empty = Node::clone(frame);
            clear_paint(&mut empty);
            empty.appearance.effects.clear();
            empty
        }));
    }
    let at = frames.len().min(1);
    frames.splice(at..at, marks);
    n
}

/// Restore flags cleared when a clipping group's paths joined a compound path that did not clip.
fn restore_group_clips(n: &mut Node, cleared: &mut HashSet<NodeId>) {
    if cleared.remove(&n.id) {
        n.set_clipping_path(true);
    }
    if let NodeKind::Group { children, clip: false } | NodeKind::Compound { children, .. } = &mut n.kind {
        for child in children {
            restore_group_clips(Arc::make_mut(child), cleared);
        }
    }
}

/// Whether the effect can reshape paths differently when applied to their individual bounds.
fn reshapes_around_bounds(effect: &Effect) -> bool {
    if !vectorcraft_effects::has_geometry(std::slice::from_ref(effect)) {
        return false;
    }
    let default = |key, value| effect.params.get(key).and_then(serde_json::Value::as_f64).unwrap_or(value) == value;
    effect.id != "distort.transform"
        || ![("scaleH", 100.0), ("scaleV", 100.0), ("rotate", 0.0), ("copies", 0.0)].into_iter().all(|(key, value)| default(key, value))
        || ["reflectX", "reflectY", "random"].into_iter().any(|key| effect.params.get(key).and_then(serde_json::Value::as_bool) == Some(true))
}

/// Does `e` reshape paths, when it is visible?
fn is_geometry(e: &Effect) -> bool {
    vectorcraft_effects::is_geometry(&e.id)
}

/// The last effects in the appearances of the paths in `children`, the members of a compound path, that reshape every path in
/// the same way, whether they apply to each path or to all of them together: those of a single path, those of the one
/// compound path that all the paths were in, and others that don't depend on the bounds of what they reshape.
fn common_geometry(children: &[Arc<Node>], nested_paths: &NestedPathEffects) -> Vec<Effect> {
    let mut paths = children.iter().filter(|c| is_path(c));
    let Some(first) = paths.next() else { return vec![] };
    let others: Vec<_> = paths.collect();
    let mut common: Vec<&Effect> = first.appearance.effects.iter().filter(|e| is_geometry(e)).rev().collect();
    let source = |n: &Node| nested_paths.get(&n.id).and_then(|path| path.source);
    if !others.is_empty() && (source(first).is_none() || others.iter().any(|c| source(c) != source(first))) {
        let anywhere = common.iter().take_while(|e| !reshapes_around_bounds(e)).count();
        common.truncate(anywhere);
        for c in others {
            let effects = c.appearance.effects.iter().filter(|e| is_geometry(e)).rev();
            let same = common.iter().zip(effects).take_while(|(a, b)| **a == *b).count();
            common.truncate(same);
        }
    }
    common.into_iter().rev().cloned().collect()
}

/// Give `appearance`, a compound path's, the effects `geometry` in place of its own that reshape paths. It has the last ones
/// of them already, or more before those, or none.
fn set_geometry(appearance: &mut Shared<Appearance>, geometry: &[Effect]) {
    let own = appearance.effects.iter().filter(|e| is_geometry(e)).count();
    if own > geometry.len() {
        let mut extra = own - geometry.len();
        appearance.effects.retain(|e| {
            let drop = extra > 0 && is_geometry(e);
            extra -= usize::from(drop);
            !drop
        });
    } else if let Some(missing) = geometry.get(..geometry.len() - own).filter(|missing| !missing.is_empty()) {
        appearance.effects.splice(0..0, missing.iter().cloned());
    }
}

/// Take the effects that the compound path has (`outer`) or that reshape paths off the paths in `children`, its members,
/// after putting back those that a path had before it took its compound path's. Neighbors with equal appearances share the
/// new one.
fn take_path_effects(children: &mut [Arc<Node>], outer: &[Effect], nested_paths: &NestedPathEffects) {
    let mut last: Option<(Shared<Appearance>, Shared<Appearance>)> = None;
    for child in children {
        let Some(NestedPathEffect { own, .. }) = nested_paths.get(&child.id) else { continue };
        let appearance = &child.appearance;
        let inherited = &appearance.effects;
        let count = own.len() + inherited.len();
        let before_outer = count.checked_sub(outer.len()).filter(|kept| own.iter().chain(inherited).skip(*kept).eq(outer));
        let effects = own.iter().chain(inherited).take(before_outer.unwrap_or(count)).filter(|e| !is_geometry(e));
        if effects.clone().eq(inherited) {
            continue;
        }
        if let Some((before, after)) = &last
            && before == appearance
            && effects.clone().eq(&after.effects)
        {
            Arc::make_mut(child).appearance = after.clone();
            continue;
        }
        let mut updated = appearance.clone();
        updated.effects = effects.cloned().collect();
        last = Some((appearance.clone(), updated.clone()));
        Arc::make_mut(child).appearance = updated;
    }
}

/// Do `effects` change more of `look` than the shape of what it paints: patterns that move along, or strokes that scale?
fn reshapes_paint(effects: &[Effect], look: &Appearance) -> bool {
    let on = |e: &Effect, key: &str| e.params.get(key).and_then(serde_json::Value::as_bool) == Some(true);
    let has_pattern = look.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. }));
    let has_stroke = look.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_)));
    let changes = |e: &Effect| (has_pattern && on(e, "patterns")) || (has_stroke && on(e, "strokes") && reshapes_around_bounds(e));
    effects.iter().any(|e| e.visible && e.id == "distort.transform" && changes(e))
}

/// Is `n` opaque, with no transparency or opacity mask of its own?
fn has_no_transparency(n: &Node) -> bool {
    n.opacity >= 1.0 && n.blend == BlendMode::Normal && !n.isolate && !n.knockout_shape && n.extras().mask.is_none()
}

/// Give `n` the transparency `look` in place of its own. What is in it keeps its own.
fn give_look(n: &mut Node, look: PartState) {
    (n.opacity, n.blend, n.isolate, n.knockout_shape) = look;
}

/// The members of `n` when it is a plain group with no transparency of its own: each shows as it would in the group's place.
fn plain_members(n: &Node) -> Option<&[Arc<Node>]> {
    match &n.kind {
        NodeKind::Group { children, clip: false } if look_of(n) == NO_TRANSPARENCY => Some(children.as_slice()),
        _ => None,
    }
}

/// Is `n` a plain group without anything in it but such groups? The place of a look's type isn't one.
fn holds_nothing(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Group { children, clip: false } if children.iter().all(|c| holds_nothing(c)))
        && !super::is_look_slot(n.name.as_deref())
}

/// How many objects [`each_plain_part`] goes through in `n`. Containers in the file nest at most [`MAX_DEPTH`] deep, and so
/// do the groups read from them.
fn plain_parts(n: &Node) -> usize {
    1 + plain_members(n).into_iter().flatten().map(|c| plain_parts(c)).sum::<usize>()
}

/// Call `f` on `n` and on what is in it in plain groups without a transparency of their own ([`plain_members`]), but on
/// nothing in an object that `f` returns true for.
fn each_plain_part(n: &mut Node, f: &mut impl FnMut(&mut Node) -> bool) {
    if f(n) || plain_members(n).is_none() {
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        each_plain_part(Arc::make_mut(c), f);
    }
}

/// Give `n`, taken out of an object, that object's transparency over its own: its opacity, blending mode, isolation and
/// knockout shape.
pub(super) fn take_transparency(n: &mut Node, around: PartState) {
    (n.opacity, n.blend, n.isolate, n.knockout_shape) = with_transparency(look_of(n), around);
}

/// The transparency `own` of an object with that of an object around it, `around`, over it.
fn with_transparency(own: PartState, around: PartState) -> PartState {
    let blend = if around.1 == BlendMode::Normal { own.1 } else { around.1 };
    (own.0 * around.0, blend, own.2 || around.2, own.3 || around.3)
}

/// Were the paths in `n`, a member of a compound path with type, all painted with `look`? A group's transparency is over that
/// of its paths ([`parted`]).
fn paths_look(n: &Node, look: PartState) -> bool {
    match &n.kind {
        NodeKind::Group { children, .. } if look_of(n) == NO_TRANSPARENCY => children.iter().all(|c| paths_look(c, look)),
        NodeKind::Group { children, .. } => look_of(n) == look && children.iter().all(|c| paths_look(c, NO_TRANSPARENCY)),
        _ => look_of(n) == look,
    }
}

/// Take the transparency off `n`, a member of a compound path with type, and off the paths in it where it is a group → how
/// many objects it looked at.
fn clear_look(n: &mut Node) -> usize {
    (n.opacity, n.blend, n.isolate, n.knockout_shape) = NO_TRANSPARENCY;
    let mut looked = 1;
    if matches!(n.kind, NodeKind::Group { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            looked += clear_look(Arc::make_mut(c));
        }
    }
    looked
}

/// Give `n`, a member of a compound path with type, the transparency `look` in place of its own and of that of the paths in
/// it. In a plain group, which [`Reader::ungrouped_members`] leaves out, each member gets it. A group in `masked_types`
/// ([`Reader::masked_types`]) stands for the type in it and gets it itself. → how many objects it looked at.
fn set_look(n: &mut Node, look: PartState, masked_types: &HashSet<NodeId>) -> usize {
    if matches!(&n.kind, NodeKind::Group { children, clip: false } if !children.is_empty()) && !masked_types.contains(&n.id) {
        (n.opacity, n.blend, n.isolate, n.knockout_shape) = NO_TRANSPARENCY;
        let mut looked = 1;
        for c in n.children_mut().into_iter().flatten() {
            looked += set_look(Arc::make_mut(c), look, masked_types);
        }
        return looked;
    }
    let looked = clear_look(n);
    (n.opacity, n.blend, n.isolate, n.knockout_shape) = look;
    looked
}

/// Does `n`, a member of a compound path with type, only hold paths of it: a compound path in it, or a clipping group with
/// one path or compound path and nothing that it clips?
fn holds_parts(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Compound { .. } => true,
        NodeKind::Group { children, clip: true } => {
            matches!(children.as_slice(), [only] if matches!(only.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }))
        }
        _ => false,
    }
}

/// Does `m`, in the space of a pattern with the tile `tile`, move its tiles onto each other?
fn moves_by_tiles(m: kurbo::Affine, tile: craft_geom::Rect) -> bool {
    let [a, b, c, d, x, y] = m.as_coeffs();
    let near = |v: f64, to: f64| (v - to).abs() < 1e-6;
    let whole = |v: f64, step: f64| (v / step - (v / step).round()).abs() < 1e-3;
    near(a, 1.0) && near(b, 0.0) && near(c, 0.0) && near(d, 1.0) && whole(x, tile.width()) && whole(y, tile.height())
}

/// `patterns` as an envelope is compared with its drawn art in them: the type in a tile isn't made yet,
/// and one with nothing else would draw nothing on either, wherever it is. A black mark in a quarter of
/// the tile stands for it, so both show where they put the pattern. `mark` is an id that no object of
/// the two or of the patterns has.
fn marked_typed_tiles(patterns: &[PatternDef], mark: NodeId) -> Cow<'_, [PatternDef]> {
    let typed = |p: &PatternDef| p.art.iter().any(|n| holds_text_slot(n, 0) || masks_with_text_slot(n, 0));
    if !patterns.iter().any(typed) {
        return Cow::Borrowed(patterns);
    }
    let mut marked = patterns.to_vec();
    for p in marked.iter_mut().filter(|p| typed(p)) {
        let quarter = craft_geom::Rect::from_origin_size(p.tile.origin(), p.tile.size() / 2.0);
        let paint = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        p.art.push(Arc::new(Node::path(mark, craft_geom::shapes::rectangle(quarter), paint)));
    }
    Cow::Owned(marked)
}

/// `kids`, members of a compound path with type, with the path or compound path of each clipping group that holds nothing
/// else ([`holds_parts`]) in its place, also in groups. The fills read apart from a compound path (`clip_fills`) go to
/// `fills`. What is in a group has the group's transparency, and the group has none. A compound path stays one, with its look
/// ([`Reader::without_nested_compounds`]).
fn parted(kids: Vec<Node>, clip_fills: &HashSet<NodeId>, fills: &mut Vec<Node>) -> Vec<Node> {
    let mut out = Vec::with_capacity(kids.len());
    for mut k in kids {
        if clip_fills.contains(&k.id) {
            fills.push(k);
            continue;
        }
        let holds_parts = holds_parts(&k);
        if !holds_parts && !matches!(k.kind, NodeKind::Group { clip: false, .. }) {
            out.push(k);
            continue;
        }
        let is_compound = matches!(k.kind, NodeKind::Compound { .. });
        let children = k.children_mut().map(std::mem::take).unwrap_or_default();
        let mut children: Vec<Node> = children.into_iter().map(Arc::unwrap_or_clone).collect();
        // First, so that a group among them passes it on to its paths.
        if !is_compound {
            for c in &mut children {
                take_transparency(c, look_of(&k));
            }
        }
        let children = parted(children, clip_fills, fills);
        if holds_parts && !is_compound {
            out.extend(children);
        } else {
            if let Some(to) = k.children_mut() {
                *to = children.into_iter().map(Arc::new).collect();
            }
            if !is_compound {
                give_look(&mut k, NO_TRANSPARENCY);
            }
            out.push(k);
        }
    }
    out
}

/// Does `n` or an object in it, type aside, have a fill or stroke?
fn paints(n: &Node) -> bool {
    (!matches!(n.kind, NodeKind::Text(_)) && !n.appearance.items.is_empty()) || n.children().into_iter().flatten().any(|c| paints(c))
}

/// Is `item` of an object's appearance a fill?
fn is_fill(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Fill(_))
}

/// Does `n` or an object in it, type aside, have a fill? A compound path paints its paths as its own appearance says.
fn has_fill(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(_) => false,
        _ if n.appearance.items.iter().any(is_fill) => true,
        NodeKind::Compound { .. } => false,
        _ => n.children().into_iter().flatten().any(|c| has_fill(c)),
    }
}

/// Does an effect of `n` or of an object in it, or of one of their fills and strokes, reshape paths? Those of a fill read
/// apart from its path (`clip_fills`) don't count: it doesn't clip.
fn reshapes_paths(n: &Node, clip_fills: &HashSet<NodeId>) -> bool {
    use vectorcraft_effects::has_geometry;
    !clip_fills.contains(&n.id)
        && (has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| has_geometry(i.effects()))
            || n.children().into_iter().flatten().any(|c| reshapes_paths(c, clip_fills)))
}

/// The paths in `n`, a member of a compound path with type, as [`parted`] and [`Reader::ungrouped_members`] take them out.
/// False when it holds a clipping group that they leave whole, paths under an opacity mask that isn't their own, or other
/// art, such as type that isn't used as a mask, which a compound path doesn't draw.
fn member_paths<'n>(n: &'n Node, clip_fills: &HashSet<NodeId>, out: &mut Vec<&'n Node>) -> bool {
    match &n.kind {
        _ if clip_fills.contains(&n.id) => true,
        NodeKind::Path { .. } => {
            out.push(n);
            true
        }
        NodeKind::Group { clip: true, .. } if !holds_parts(n) => false,
        // Taken apart, `n` would lose its mask, which hides nothing of a group whose paths paint nothing.
        _ if n.extras().mask.as_ref().is_some_and(|m| !m.disabled) && (holds_parts(n) || paints(n)) => false,
        NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => children.iter().all(|c| member_paths(c, clip_fills, out)),
        _ => false,
    }
}

/// How subpath `s` winds beside the letters of type, `mirrored` or not: 1 as they do, -1 the other way. One whose loops
/// balance, such as a figure eight, has no direction and gets 1, so that it adds what it encloses. Its area is then 0 but for
/// rounding: up to a millionth of its bounds' area.
fn turn_of(s: &SubPath, mirrored: bool) -> i32 {
    // Positive clockwise on screen, where the letters' outer contours wind counterclockwise.
    let area = s.signed_area();
    if !area.is_finite() {
        return 0;
    }
    let around = PathData::single(s.clone()).bounds().map_or(0.0, |b| b.area());
    if area.abs() <= around * 1e-6 || (area < 0.0) != mirrored { 1 } else { -1 }
}

/// Does `s`, closed, only turn one way, so that all its loops wind the same way? Its curves turn as their handles do. False
/// for some subpaths whose loops do, such as one with a notch.
fn turns_one_way(s: &SubPath) -> bool {
    let mut sides = Vec::with_capacity(s.anchors.len() * 3 + 1);
    for c in (0..s.segment_count()).map(|i| s.segment(i)) {
        sides.extend([c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2]);
    }
    if let (Some(first), Some(last)) = (s.anchors.first(), s.anchors.last())
        && !s.closed
    {
        sides.push(first.p - last.p);
    }
    sides.retain(|d| d.hypot2() > 0.0);
    let mut turned = 0.0;
    sides.iter().zip(sides.iter().cycle().skip(1)).all(|(a, b)| {
        let turn = a.cross(*b);
        if turn == 0.0 {
            return a.dot(*b) > 0.0;
        }
        let same = turned * turn >= 0.0;
        turned = turn;
        same
    })
}

/// Can a live compound shape cut `letters`, outlines of type, with `paths`? Past its limits
/// ([`vectorcraft_effects::pathfinder_within_budget`]) it would show the area of all its members instead.
fn cut_fits(letters: &[Node], paths: &[PathData]) -> bool {
    let paths: Vec<Node> = paths.iter().filter(|p| !p.is_empty()).map(|p| Node::path(NodeId(0), p.clone(), Default::default())).collect();
    let mut shapes: Vec<&Node> = paths.iter().collect();
    for n in letters {
        n.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                shapes.push(n);
            }
        });
    }
    vectorcraft_effects::pathfinder_within_budget(shapes)
}

/// The note for clipping paths too many to nest that were read as one ([`Reader::clip_intersection`]).
pub(super) const CLIPS_COMBINED: &str =
    "clipping masks with more clipping paths than objects can be nested were each read as one clipping path, the area the paths all cover";

/// The note for paths of [`Reader::spare_clips`] that don't clip.
pub(super) const PATHS_NOT_CLIPPED: &str =
    "some clipping paths beside type in a compound path, or in wraparound text, don't clip all they should: there are too many to nest";

/// The error for clipping paths too many to nest that can't be read as one.
pub(super) const CLIPS_TOO_DEEP: &str = "its clipping masks are nested too deeply";

/// Most pairs of segments that the areas of the clipping paths of one group are compared by ([`clip_intersected`]).
const MAX_CLIP_PAIRS: usize = 1 << 22;

/// The area that clipping path or fill `n` covers, with its fill rule. `None` for a guide, for a path or a compound path that
/// has effects, itself or in it, and for other objects.
fn clip_outline(n: &Node) -> Option<(PathData, FillRule)> {
    if !n.appearance.effects.is_empty() {
        return None;
    }
    let path = match &n.kind {
        NodeKind::Path { path, guide: false, .. } => path.clone(),
        NodeKind::Compound { children, .. } => {
            let mut subpaths = Vec::new();
            for c in children {
                if !c.appearance.effects.is_empty() {
                    return None;
                }
                subpaths.extend(c.path_data()?.subpaths.iter().cloned());
            }
            PathData::new(subpaths)
        }
        _ => return None,
    };
    Some((path, path_rule(n)))
}

/// The area that both `area` and `next` cover ([`clip_areas`]).
fn clip_intersected(area: &(PathData, FillRule), next: &(PathData, FillRule), pairs_left: &mut usize) -> Option<PathData> {
    clip_areas(craft_pathops::BoolOp::Intersect, area, next, pairs_left)
}

/// What `op` makes of `area` and `next`. `None` when the checked solver refuses it, or past `pairs_left`, the pairs of
/// segments left to compare. That bounds the work of many areas in a row, which the solver's own limit for one doesn't.
fn clip_areas(op: craft_pathops::BoolOp, area: &(PathData, FillRule), next: &(PathData, FillRule), pairs_left: &mut usize) -> Option<PathData> {
    let count = area.0.anchor_count().checked_add(next.0.anchor_count())?;
    *pairs_left = pairs_left.checked_sub(count.checked_mul(count)?)?;
    craft_pathops::try_boolean_checked(&area.0, area.1, &next.0, next.1, op, craft_pathops::DEFAULT_PRECISION).ok()
}

/// Give the fills of clipping paths `clip` that wait for the color mode's black ([`UNSET_BLACK`]) the black that the
/// others set, when they then all paint one fill ([`one_fill`]) → the color mode it is the black of.
fn one_waiting_fill(clip: &mut [Indexed]) -> Option<ColorMode> {
    let unset = Paint::solid(UNSET_BLACK);
    let set = clip.iter().flat_map(|(_, n)| &n.appearance.items).map(|i| i.paint()).find(|p| **p != unset)?;
    let mode = [ColorMode::Rgb, ColorMode::Cmyk].into_iter().find(|m| *set == Paint::solid(default_black(*m)))?;
    for (_, n) in clip.iter_mut() {
        vectorcraft_doc::swatches::map_node_paints(n, &mut |p| settle_black(p, default_black(mode)));
    }
    one_fill(clip).then_some(mode)
}

/// Whether clipping paths `clip` all paint one opaque solid fill alone, with no stroke, opacity mask or transparency,
/// the first of them shown:
/// nested, each paints its fill inside the paths before it, so together they paint what the first one paints.
fn one_fill(clip: &[Indexed]) -> bool {
    // A hidden first path keeps its clipping area but paints nothing, so it can't paint for the others.
    let Some((_, first)) = clip.first().filter(|(_, n)| n.visible) else { return false };
    let opaque = |n: &Node| n.opacity >= 1.0 && n.blend == BlendMode::Normal && n.extras().mask.is_none();
    let solid = match first.appearance.items.as_slice() {
        [AppearanceItem::Fill(f)] => {
            f.visible && f.opacity >= 1.0 && f.blend == BlendMode::Normal && f.effects.is_empty() && matches!(f.paint, Paint::Solid { .. })
        }
        _ => false,
    };
    solid
        && clip
            .iter()
            .all(|(_, n)| opaque(n) && n.appearance == first.appearance && n.knockout_shape == first.knockout_shape && n.isolate == first.isolate)
}

/// The names of the symbols the instances in `node`, and in the art of its opacity masks, use.
fn symbol_uses<'n>(node: &'n Node, out: &mut Vec<&'n str>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &node.kind {
        out.push(symbol);
    }
    if let Some(m) = &node.extras().mask {
        symbol_uses(&m.art, out, depth + 1);
    }
    for c in node.children().into_iter().flatten() {
        symbol_uses(c, out, depth + 1);
    }
}

/// The instances in `node`, and in the art of its opacity masks, named by `names` (a name in the
/// file → the symbol's in the document).
fn rename_uses(node: &mut Node, names: &HashMap<String, String>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &mut node.kind
        && let Some(named) = names.get(symbol.as_str())
    {
        symbol.clone_from(named);
    }
    if let Some(m) = node.extras_if_any().and_then(|e| e.mask.as_mut()) {
        rename_uses(Arc::make_mut(&mut m.art), names, depth + 1);
    }
    for c in node.children_mut().into_iter().flatten() {
        rename_uses(Arc::make_mut(c), names, depth + 1);
    }
}

/// Whether a symbol instance's own record carries appearance of its own (a dynamic symbol's edits).
/// Only changes in the art dictionary after it are read ([`Reader::instance_changes`]).
fn overrides(o: &Obj) -> bool {
    const KEYS: [&str; 5] = [
        "AI19SymbolAppearanceMap",
        "AI19SymbolOverriddenSymbolMap",
        "AI Local Art of Symbol Instance",
        "AI15 Layer In Symbol",
        "AI15 Color Of Layer In Symbol",
    ];
    // In a dictionary or array nested in it, as a keyed entry's value, in an array or among the
    // values closed without a key.
    fn has(o: &Obj, depth: usize) -> bool {
        depth <= 8
            && (o.entries.iter().any(|(k, v)| k.as_deref().is_some_and(|k| KEYS.contains(&k)) || v.iter().any(|v| in_value(v, depth + 1)))
                || o.content.iter().any(|v| in_value(v, depth + 1)))
    }
    fn in_value(v: &V, depth: usize) -> bool {
        match v {
            V::Obj(c) => has(c, depth),
            V::Arr(items) => depth <= 8 && items.iter().any(|v| in_value(v, depth + 1)),
            _ => false,
        }
    }
    has(o, 0)
}

/// Close the subpath `bp` ends with, if it has one open.
pub(super) fn close(bp: &mut BezPath) {
    if bp.elements().last().is_some_and(|e| !matches!(e, PathEl::ClosePath)) {
        bp.close_path();
    }
}

/// How many levels of nodes `n` holds, itself included, its opacity masks' art included.
pub(super) fn depth(n: &Node) -> usize {
    deepest([(0, n)], &HashMap::new())
}

/// How many levels `nodes` go down to, each with the levels over it: the most levels over a node and in it ([`depth`]).
/// The frames of a linked text object share one opacity mask's art, which is read once and not for every frame.
///
/// The opacity masks of the unpainted frames in `linked` (`Reader::linked_clips`) and of a group that holds only such frames
/// don't count: that type paints nothing for a mask to show in, and the document leaves out a mask that is too deep.
fn deepest<'a>(nodes: impl IntoIterator<Item = (usize, &'a Node)>, linked: &HashMap<NodeId, NodeId>) -> usize {
    let is_frame = |n: &Node| linked.contains_key(&n.id) && !is_painted(n);
    let only_frames = |n: &Node| n.children().is_some_and(|c| !c.is_empty() && c.iter().all(|c| is_frame(c)));
    let mut deepest = 0;
    let mut todo: Vec<(&Node, usize)> = nodes.into_iter().map(|(over, n)| (n, over + 1)).collect();
    // The level that each opacity mask's art was read at.
    let mut masks: HashMap<*const Node, usize> = HashMap::new();
    while let Some((n, d)) = todo.pop() {
        deepest = deepest.max(d);
        todo.extend(n.children().into_iter().flatten().map(|c| (c.as_ref(), d + 1)));
        if let Some(m) = n.extras().mask.as_ref().filter(|_| !is_frame(n) && !only_frames(n)) {
            let read_at = masks.entry(Arc::as_ptr(&m.art)).or_default();
            if *read_at < d + 1 {
                *read_at = d + 1;
                todo.push((m.art.as_ref(), d + 1));
            }
        }
    }
    deepest
}

/// The frames of the linked text object that `group` holds ([`Reader::linked_type_group`]), hidden and locked as it is.
/// What was written for the group after text that was never updated goes where it does after other linked type: the
/// transparency, the text wrap and the opacity mask to every frame, the name, the URL and tags and the ids (through `ids`,
/// a group's id and its frame's) to the last one. What the wrap and the mask, with what the reader keeps `beside` its objects
/// ([`Reader::slot_weight`]), weigh for each frame after the first is added to `copies`, as for other linked type
/// ([`Reader::count_linked_frames`]).
fn linked_type_frames(mut group: Node, beside: &dyn Fn(NodeId) -> usize, ids: &mut HashMap<NodeId, NodeId>, copies: &mut usize) -> Vec<Arc<Node>> {
    let mut frames = group.children_mut().map(std::mem::take).unwrap_or_default();
    *copies = copies.saturating_add(shared_weight(&group, beside).saturating_mul(frames.len().saturating_sub(1)));
    for frame in &mut frames {
        let frame = Arc::make_mut(frame);
        (frame.visible, frame.locked) = (group.visible, group.locked);
        take_shared(frame, &group);
    }
    if let Some(last) = frames.last_mut() {
        ids.insert(group.id, last.id);
        let last = Arc::make_mut(last);
        if group.name.is_some() {
            last.name = group.name.clone();
        }
        take_attributes(last, &group);
    }
    frames
}

/// Is `n`, the one member of a compound path that ends and type or the group of a linked text object's frames, the clipping
/// path itself ([`TypeShape::Alone`])? What is written after the compound path takes the place of the type's own transparency
/// and opacity mask, so type with either goes into a group, which has those of the compound path. The group of the frames has
/// them itself. Where the frames are too deep for the document, they stop clipping once the file is read
/// ([`Reader::unclip_deep_linked_type`]).
fn clips_alone(n: &Node) -> bool {
    !is_type(n) || has_no_transparency(n)
}

/// Give `n`, type taken out of `group`, what every object of the group gets when it goes: its transparency, text wrap and
/// opacity mask.
fn take_shared(n: &mut Node, group: &Node) {
    take_look(n, group);
    if let Some(mask) = &group.extras().mask {
        n.extras_mut().mask = Some(mask.clone());
    }
}

/// Give `n`, type taken out of `group`, the transparency and the text wrap of the group.
fn take_look(n: &mut Node, group: &Node) {
    // As in [`Reader::ungrouped_type`], which leaves Knockout Group out too.
    n.opacity *= group.opacity;
    if group.blend != BlendMode::Normal || group.isolate {
        n.blend = group.blend;
    }
    n.isolate |= group.isolate;
    n.knockout_shape |= group.knockout_shape;
    if let Some(wrap) = group.extras().wrap {
        n.extras_mut().wrap = Some(wrap);
    }
}

/// What the text wrap and the opacity mask of `group` weigh for each object that gets them ([`take_shared`]), the mask with
/// what the reader keeps `beside` its objects ([`Reader::slot_weight`]).
fn shared_weight(group: &Node, beside: &dyn Fn(NodeId) -> usize) -> usize {
    let of = group.extras();
    of.mask.as_ref().map_or(0, |m| copy_weight(&m.art, 1, beside)).saturating_add(usize::from(of.wrap.is_some()))
}

/// Is `n` the group of a linked text object's frames ([`Reader::linked_type_group`])? `linked`: the frames of such type.
fn holds_frames(n: &Node, linked: &HashMap<NodeId, NodeId>) -> bool {
    n.children().and_then(|c| c.first()).is_some_and(|frame| linked.contains_key(&frame.id))
}

/// Does `n`, at depth `level`, hold a painted frame of linked type used as a mask, or the group of such frames, with an
/// enabled opacity mask whose art is too deep for the document, which leaves the mask out? `linked`: the frames of such type.
/// `depths`: the levels of each mask's art measured so far, which the frames share.
fn loses_type_mask(n: &Node, level: usize, linked: &HashMap<NodeId, NodeId>, depths: &mut HashMap<*const Node, usize>) -> bool {
    let painted = (linked.contains_key(&n.id) && is_painted(n)) || (n.extras().clip_pieces && holds_frames(n, linked));
    if painted
        && let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled)
        && level + *depths.entry(Arc::as_ptr(&mask.art)).or_insert_with(|| depth(&mask.art)) > vectorcraft_doc::MAX_DEPTH
    {
        return true;
    }
    n.children().into_iter().flatten().any(|c| loses_type_mask(c, level + 1, linked, depths))
}

/// Is a group of a linked text object's frames ([`holds_frames`]) a member of `n`, a clipping path?
fn holds_linked_group(n: &Node, linked: &HashMap<NodeId, NodeId>) -> bool {
    n.children().is_some_and(|parts| parts.iter().any(|c| holds_frames(c, linked)))
}

/// Take the groups of linked type out of `shape`, a clipping path made of type and paths ([`Reader::type_compound`]) → their
/// frames, which go after it. Beside paths the other type goes too, and `shape` is the path or the compound path that they
/// are without type: it is less deep, and can be read as one with other clipping paths. Without paths, the other type still
/// clips. What goes gets the transparency, the text wrap and the opacity mask of `shape` ([`take_shared`]), which keeps its
/// own. Other type without a mask of its own gets that mask when it goes right `beside` the shape, as deep as the shape's:
/// elsewhere the mask can be too deep for the document, which counts that of other type. `None` when no part is left: the
/// frames stay in `shape`, which is no clipping path then. `linked`: the frames of such type; `weight`: what the reader keeps
/// beside an object, `ids` and `copies`: as in [`linked_type_frames`].
fn take_deep_type(
    shape: &mut Node,
    beside: bool,
    (linked, weight): (&HashMap<NodeId, NodeId>, &dyn Fn(NodeId) -> usize),
    ids: &mut HashMap<NodeId, NodeId>,
    copies: &mut usize,
) -> Option<Vec<Arc<Node>>> {
    let members = shape.children_mut().map(std::mem::take).unwrap_or_default();
    let has_paths = members.iter().any(|c| !is_type(c) && !holds_frames(c, linked));
    let (types, mut rest): (Vec<Arc<Node>>, Vec<Arc<Node>>) = members.into_iter().partition(|c| holds_frames(c, linked) || (has_paths && is_type(c)));
    let mut art = Vec::with_capacity(types.len());
    for n in types {
        if holds_frames(&n, linked) {
            art.extend(linked_type_frames(Arc::unwrap_or_clone(n), weight, ids, copies));
        } else {
            art.push(n);
        }
    }
    // The parts are shown and unlocked in `shape`, which has the state that the file gives them all.
    if !rest.is_empty() {
        let (whole, wrap) = (shared_weight(shape, weight), usize::from(shape.extras().wrap.is_some()));
        for n in &mut art {
            let n = Arc::make_mut(n);
            n.visible &= shape.visible;
            n.locked |= shape.locked;
            // An opacity mask can be too deep for other type, where the file would be refused ([`deepest`]).
            // Other type has one mask of its own already or none.
            let masked = linked.contains_key(&n.id) || (beside && n.extras().mask.is_none());
            *copies = copies.saturating_add(if masked { whole } else { wrap });
            if masked {
                take_shared(n, shape);
            } else {
                take_look(n, shape);
            }
        }
    }
    // The first part left has nothing to cut, and the parts of a compound path have no mode.
    let without_mode = if has_paths { rest.len() } else { 1 };
    for n in rest.iter_mut().take(without_mode).filter(|n| n.extras().shape_mode != ShapeMode::Add) {
        Arc::make_mut(n).extras_mut().shape_mode = ShapeMode::Add;
    }
    let clips = !rest.is_empty();
    if (has_paths || !clips) && shape.extras().compound_shape {
        shape.extras_mut().compound_shape = false;
    }
    if !has_paths {
        let (inside, after) = if clips { (rest, Some(art)) } else { (art, None) };
        if let Some(members) = shape.children_mut() {
            *members = inside;
        }
        return after;
    }
    // What the paths painted is kept for `shape` ([`Reader::type_paints`]). Several fill what is inside any of them by the
    // nonzero winding number rule, as they do in the file's compound path.
    let only = if rest.len() == 1 { rest.pop() } else { None };
    if let Some(part) = only.map(Arc::unwrap_or_clone) {
        (shape.kind, shape.appearance) = (part.kind, part.appearance);
        if shape.name.is_none() {
            shape.name = part.name;
        }
    } else {
        shape.kind = NodeKind::Compound { children: rest, rule: FillRule::NonZero };
    }
    Some(art)
}

/// Take apart the groups of linked type used as a mask in `n`, at depth `level`, whose frames are too deep for the
/// document → whether there was one. What each clipped isn't clipped then. A clipping path that holds such a group beside
/// other parts ([`Reader::type_compound`]) clips by those alone. The art of their opacity masks doesn't count to the depth,
/// as in [`deepest`]. `linked`: the frames of such type; `beside`, `ids` and `copies`: as in [`linked_type_frames`].
fn unclip_linked_type(
    n: &mut Node,
    level: usize,
    (linked, beside): (&HashMap<NodeId, NodeId>, &dyn Fn(NodeId) -> usize),
    ids: &mut HashMap<NodeId, NodeId>,
    copies: &mut usize,
) -> bool {
    let mut any = false;
    // Beside other parts the frames are three levels under what the clipping path clips.
    if level + 3 > vectorcraft_doc::MAX_DEPTH
        && let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut n.kind
        && *clip
        && let Some(shape) = children.first_mut().filter(|c| holds_linked_group(c, linked))
    {
        let frames = take_deep_type(Arc::make_mut(shape), true, (linked, beside), ids, copies);
        *clip = frames.is_some();
        children.splice(1..1, frames.into_iter().flatten());
        any = true;
    }
    // The frames are two levels under what their group clips.
    if level + 2 > vectorcraft_doc::MAX_DEPTH
        && let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut n.kind
        && *clip
        && children.first().is_some_and(|c| holds_frames(c, linked))
    {
        let frames = linked_type_frames(Arc::unwrap_or_clone(children.remove(0)), beside, ids, copies);
        children.splice(..0, frames);
        *clip = false;
        any = true;
    }
    for c in n.children_mut().into_iter().flatten() {
        if c.children().is_some_and(|c| !c.is_empty()) {
            any |= unclip_linked_type(Arc::make_mut(c), level + 1, (linked, beside), ids, copies);
        }
    }
    any
}

/// Whether `group` is shown and has nothing of its own but its members and an opacity mask: no name, lock,
/// transparency, style or other property.
fn only_masked(group: &Node) -> bool {
    let mut extras = group.extras().clone();
    extras.mask = None;
    let transparency = (group.opacity, group.blend, group.isolate, group.knockout, group.knockout_shape);
    group.visible
        && !group.locked
        && group.name.is_none()
        && transparency == (1.0, BlendMode::Normal, false, vectorcraft_doc::Knockout::Neutral, false)
        && group.appearance.items.is_empty()
        && group.appearance.effects.is_empty()
        && extras.only_ports()
}

/// Add `effects` after those of each of `parts`. Neighbors with equal appearances share the new one.
fn add_effects(parts: &mut [Node], effects: &[Effect]) {
    if effects.is_empty() {
        return;
    }
    let mut last: Option<(Shared<Appearance>, Shared<Appearance>)> = None;
    for n in parts {
        if let Some((before, after)) = &last
            && *before == n.appearance
        {
            n.appearance = after.clone();
            continue;
        }
        let before = n.appearance.clone();
        n.appearance.effects.extend_from_slice(effects);
        last = Some((before, n.appearance.clone()));
    }
}

/// The number of objects in `n` that aren't groups, at any depth, or 1 for one that is no group.
fn ungrouped_count(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Group { children, .. } => children.iter().map(|c| ungrouped_count(c)).sum(),
        _ => 1,
    }
}

/// Put the objects of the one group in `children` in its place, the layer they are in clipping (`clip`)
/// as the group did. Returns the group's opacity mask.
fn take_masked_art(children: &mut Vec<Arc<Node>>, clip: &mut bool) -> Option<Box<vectorcraft_doc::OpacityMask>> {
    let group = Arc::unwrap_or_clone(children.pop()?);
    let mask = group.extras().mask.clone();
    if let NodeKind::Group { children: members, clip: clips } = group.kind {
        (*children, *clip) = (members, clips);
    }
    mask
}

/// Make group `n` a sublayer with the settings of [`LayerMark::Sublayer`].
fn make_sublayer(n: &mut Node, (color, template, printable, preview, dim, dim_all_art): (LayerColor, bool, bool, bool, Option<u8>, bool)) {
    let NodeKind::Group { children, clip } = &mut n.kind else { return };
    let (children, clip) = (std::mem::take(children), *clip);
    let color = match color {
        LayerColor::Preset(i) if usize::from(i) >= vectorcraft_doc::LAYER_COLORS.len() => LayerColor::Preset(0),
        color => color,
    };
    n.kind = NodeKind::Layer { color, template, printable, children, clip, preview, dim_images: dim.map(|d| d.min(100)), dim_all_art };
    n.name.get_or_insert_with(|| "Layer".into());
}

/// [`Reader::settle_waiting_groups`] for `member` and what is in it: the groups of `waiting`. With
/// `on_path`, `member` is right in an Objects on Path group.
fn settle_waiting_in(member: &mut Arc<Node>, waiting: &HashMap<NodeId, LayerMark>, on_path: bool) {
    if !matches!(member.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return;
    }
    let n = Arc::make_mut(member);
    let holds_path = n.extras().objects_on_path.is_some();
    for child in n.children_mut().into_iter().flatten() {
        settle_waiting_in(child, waiting, holds_path);
    }
    let mut mask = None;
    if let NodeKind::Layer { children, clip, .. } = &mut n.kind
        && let [group] = children.as_slice()
        && !*clip
        && matches!(waiting.get(&group.id), Some(LayerMark::Art))
        && only_masked(group)
    {
        mask = take_masked_art(children, clip);
    }
    if mask.is_some() {
        n.extras_mut().mask = mask;
    }
    if let Some(LayerMark::Sublayer(settings)) = waiting.get(&n.id)
        && !holds_path
        && !on_path
    {
        make_sublayer(n, *settings);
    }
}

/// The objects in `n`, taken out of it.
fn taken_children(n: &mut Node) -> Vec<Node> {
    let children = n.children_mut().map(std::mem::take).unwrap_or_default();
    children.into_iter().map(Arc::unwrap_or_clone).collect()
}

/// Does `n` or a descendant paint a detached clipping fill?
fn has_detached_fill(n: &Node, clip_fills: &HashSet<NodeId>) -> bool {
    clip_fills.contains(&n.id) || n.children().into_iter().flatten().any(|c| has_detached_fill(c, clip_fills))
}

/// Collect paths in order from a nested compound with its own fill or a single-path clipping group, skipping separate fills.
fn nested_fill_paths(n: &Arc<Node>, clip_fills: &HashSet<NodeId>, out: &mut Vec<Arc<Node>>) {
    if clip_fills.contains(&n.id) {
        return;
    }
    match &n.kind {
        NodeKind::Path { .. } => out.push(Arc::clone(n)),
        NodeKind::Compound { .. } if !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_))) => {}
        NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } if holds_parts(n) => {
            for c in children {
                nested_fill_paths(c, clip_fills, out);
            }
        }
        _ => {}
    }
}

/// Collect look slots that are themselves plain groups dropped by [`Reader::ungrouped_members`]. Return whether
/// any dropped group's opacity mask contains a look slot, including in nested masks.
fn dropped_look_slots(n: &Node, out: &mut Vec<Arc<Node>>) -> bool {
    let NodeKind::Group { children, clip: false } = &n.kind else { return false };
    if super::is_look_slot(n.name.as_deref()) {
        out.push(Arc::new(n.clone()));
    }
    let mut masked_slot = mask_has_look_slot(n);
    for c in children {
        masked_slot |= dropped_look_slots(c, out);
    }
    masked_slot
}

/// Does the opacity mask of `n` contain a look slot, including in nested masks?
fn mask_has_look_slot(n: &Node) -> bool {
    let mut found = false;
    if let Some(m) = n.extras().mask.as_ref() {
        vectorcraft_doc::swatches::walk_with_masks(&m.art, &mut |n| found |= super::is_look_slot(n.name.as_deref()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::types::MAX_NODES;
    use super::*;
    use vectorcraft_doc::TextKind;

    /// Wrap objects count at the places of their objects. An object that leaves takes its own along and moves the later ones
    /// down, but one whose place isn't known stays.
    #[test]
    fn wrap_objects_leave_with_the_objects_that_hold_them() {
        let mut wraps = WrapPlaces::default();
        for at in [1, 1, 4, 6] {
            wraps.note(at);
        }
        assert_eq!([1, 2].map(|at| wraps.any_below(at)), [false, true]);
        // 0 to 2 leave: those at 4 and 6 are at 1 and 3.
        wraps.remove(0, 2);
        assert_eq!([1, 2].map(|at| wraps.any_below(at)), [false, true]);
        assert_eq!([1, 2].map(|at| wraps.forget(at)), [true, false]);
        wraps.insert(4, 1);
        wraps.insert(3, 2);
        assert_eq!([5, 6].map(|at| wraps.any_below(at)), [false, true]);
        wraps.remove(0, 1);
        assert_eq!([3, 4].map(|at| wraps.any_below(at)), [false, true]);
        wraps.forget_from(3);
        assert!(!wraps.any());
        for at in [2, 5, 7] {
            wraps.note(at);
        }
        // 1, 5 and 6 leave: those at 2 and 7 are at 1 and 4.
        wraps.remove_many(&[1, 5, 6]);
        assert_eq!([0, 1, 2, 3, 4].map(|at| wraps.forget(at)), [false, true, false, false, true]);
        assert!(!wraps.any());
        wraps.note(5);
        wraps.unplace(5);
        wraps.remove(0, 9);
        assert!(wraps.any() && wraps.any_below(0));
    }

    /// A story with frames of both orientations clips beside paths on both sides of the frame that winds against the others,
    /// but not under a path over it, nor once comparing the frame with each path takes more work than is left.
    #[test]
    fn paths_around_a_mirrored_frame_are_not_over_it() {
        let rect = |x: f64| SubPath::polyline(&[(x, 0.0), (x + 10.0, 0.0), (x + 10.0, 20.0), (x, 20.0)].map(craft_geom::Point::from), true);
        let frame = |id, x: f64, xf| {
            let mut t = TextObject::point(Point::ORIGIN, "", Default::default());
            (t.kind, t.xf) = (TextKind::Area { frame: PathData::single(rect(x)) }, xf);
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        // The mirrored frame is from x 50 to x 60.
        let frames = vec![frame(2, -60.0, kurbo::Affine::scale_non_uniform(-1.0, 1.0)), frame(1, 0.0, kurbo::Affine::IDENTITY)];
        let linked = Node::new(NodeId(3), NodeKind::Group { children: frames, clip: false });
        let mut reader = Reader::new(&[]);
        reader.linked_clips.extend([1, 2].map(|id| (NodeId(id), NodeId(1))));
        let [left, over, right] = [20.0, 55.0, 80.0].map(rect);
        let mut over_frame = |paths: &[&SubPath], work: usize| {
            reader.type_cut_work = work;
            (reader.paths_over_mixed_frames(&[&linked], paths, false), reader.type_cut_work)
        };
        assert_eq!(over_frame(&[&left, &right], 2), (false, 0));
        assert_eq!(over_frame(&[&left, &right], 1), (true, 0));
        assert_eq!(over_frame(&[&left, &over, &right], 3), (true, 1));
        assert_eq!(over_frame(&[&left], 0), (false, 0));
    }

    /// The frames of several linked text objects used as masks, the first and the last object of the container included,
    /// go into one group each in the place of the lowest frame. The other objects keep their order, and every clipping
    /// path keeps its place.
    #[test]
    fn groups_of_linked_type_take_their_places_among_the_other_objects() {
        let mut reader = Reader::new(&[]);
        for (first, frames) in [(12, [11, 12]), (22, [21, 22]), (32, [31, 32])] {
            reader.linked_clips.extend(frames.map(|id| (NodeId(id), NodeId(first))));
        }
        let ids = [11, 12, 1, 2, 21, 3, 22, 4, 31, 32];
        let kids = ids.map(|id| Node::path(NodeId(id), PathData::default(), Default::default())).to_vec();
        // The object 2 is a `W` path. The others that clip are the frames.
        let (out, clips) = reader.group_linked_type(kids, &[0, 1, 3, 4, 6, 8, 9], 1);
        let members = |n: &Node| n.children().map_or(vec![n.id.0], |c| c.iter().map(|k| k.id.0).collect());
        assert_eq!(out.iter().map(members).collect::<Vec<_>>(), [vec![11, 12], vec![1], vec![2], vec![21, 22], vec![3], vec![4], vec![31, 32]]);
        assert_eq!(clips, [2, 0, 3, 6]);
        assert!(reader.warnings.is_empty(), "{:?}", reader.warnings);
    }

    /// A fill that is hidden or at 0% opacity shows no paint, on a path, on a group and on an object in one.
    #[test]
    fn a_fill_that_does_not_show_is_no_shown_paint() {
        let filled = |id, shown: bool, opacity: f32| {
            let mut n =
                Node::path(NodeId(id), PathData::default(), Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0));
            for item in &mut n.appearance.items {
                if let AppearanceItem::Fill(f) = item {
                    (f.visible, f.opacity) = (shown, opacity);
                }
            }
            n
        };
        for (shown, opacity, paints) in [(true, 1.0, true), (true, 0.5, true), (true, 0.0, false), (false, 1.0, false)] {
            let path = filled(1, shown, opacity);
            let in_group = Node::group(NodeId(2), vec![Arc::new(path.clone())]);
            let bare = Node::path(NodeId(3), PathData::default(), Default::default());
            let mut on_group = Node::group(NodeId(4), vec![Arc::new(bare)]);
            on_group.appearance = path.appearance.clone();
            assert_eq!([&path, &in_group, &on_group].map(shows_paint), [paints; 3], "{shown} {opacity}");
        }
    }

    /// Visible Crop Marks show paint around an object without a fill or stroke: a path, and a compound path and a group
    /// with something visible in them. Hidden marks and those of a hidden object don't.
    #[test]
    fn crop_marks_show_paint_without_a_fill_or_stroke() {
        let square = |id, visible| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(id), path, Default::default());
            n.visible = visible;
            n
        };
        let compound = |id, child: Node| Node::new(NodeId(id), NodeKind::Compound { children: vec![Arc::new(child)], rule: FillRule::NonZero });
        let group = |id, child: Node| Node::group(NodeId(id), vec![Arc::new(child)]);
        for (marks_shown, shown, paints) in [(true, true, true), (false, true, false), (true, false, false)] {
            let objects = [square(1, true), compound(2, square(3, true)), group(4, square(5, true))].map(|mut n| {
                n.visible = shown;
                let params = serde_json::json!({});
                n.appearance.effects.push(Effect { id: vectorcraft_doc::marks::CROP_MARKS.into(), params, visible: marks_shown });
                n
            });
            assert_eq!(objects.each_ref().map(shows_paint), [paints; 3], "{marks_shown} {shown}");
            assert_eq!(shows_paint(&group(6, objects[0].clone())), paints, "in a group, {marks_shown} {shown}");
        }
        for mut empty in [compound(7, square(8, false)), group(9, square(10, false))] {
            empty.appearance.effects.push(Effect { id: vectorcraft_doc::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
            assert!(!shows_paint(&empty), "{empty:?}");
        }
    }

    /// Opacity mask art that several objects share counts at the deepest of them, in either order.
    #[test]
    fn shared_mask_art_counts_at_its_deepest_object() {
        let group =
            |id, children: Vec<Node>| Node::new(NodeId(id), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: false });
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let mut masked = leaf(1);
        // The mask's art holds two levels.
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group(2, vec![leaf(3)]), true)));
        assert_eq!(depth(&masked), 3);
        let deeper = group(4, vec![masked.clone()]);
        for nodes in [[&masked, &deeper], [&deeper, &masked]] {
            assert_eq!(deepest(nodes.map(|n| (0, n)), &HashMap::new()), 4);
        }
        assert_eq!(deepest([(5, &masked), (0, &deeper)], &HashMap::new()), 8);
        assert_eq!(deepest([], &HashMap::new()), 0);
    }

    /// A group `id` of `children`.
    fn group_of(id: u64, children: Vec<Node>, clip: bool) -> Node {
        Node::new(NodeId(id), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip })
    }

    /// The drawn image keeps its alpha when its type slot becomes the clipping path.
    #[test]
    fn an_image_look_keeps_its_alpha_beside_clipping_type() {
        let mut reader = Reader::new(&[]);
        let image = vectorcraft_doc::ImageObject {
            key: "look".into(),
            width: 1,
            height: 1,
            xf: kurbo::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut look = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let mut slot = Node::path(NodeId(2), PathData::default(), Default::default());
        slot.name = Some(format!("{}0:0", super::super::document::TEXT_SLOT));
        let slot_id = slot.id;
        let mask = |id| Box::new(OpacityMask::new(Node::path(NodeId(id), PathData::default(), Default::default()), true));
        look.extras_mut().mask = Some(mask(3));
        reader.alpha_masked.insert(look.id);
        let mut group = group_of(4, vec![look, slot], false);
        group.extras_mut().mask = Some(mask(5));
        reader.text_looks.insert(group.id, slot_id);

        let mut kids = vec![group];
        assert_eq!(reader.clipping_type(&mut kids).unwrap(), Some(slot_id));
        let [look, slot] = kids.as_slice() else { panic!("{kids:#?}") };
        let art = |n: &Node| n.extras().mask.as_ref().unwrap().art.id;
        assert_eq!((nesting_of(look), art(look)), ("group(1)".into(), NodeId(5)));
        let image = &look.children().unwrap()[0];
        assert_eq!((image.id, art(image)), (NodeId(1), NodeId(3)));
        assert_eq!(art(slot), NodeId(5));
    }

    #[test]
    fn a_masked_look_with_free_undo_type_stays_grouped() {
        let mut reader = Reader::new(&[]);
        let path = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let mut slot = path(2);
        slot.name = Some(super::super::document::LOOK_SLOT.into());
        let slot_id = slot.id;
        let mut group = group_of(3, vec![path(1), slot], false);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(path(4), true)));
        reader.text_looks.insert(group.id, slot_id);

        let mut kids = vec![group];
        assert_eq!(reader.clipping_type(&mut kids).unwrap(), None);
        let [group] = kids.as_slice() else { panic!("{kids:#?}") };
        assert_eq!(nesting_of(group), "group(1 2)");
    }

    /// For [`linked_type_frames`] with nothing kept beside the objects.
    const NONE_BESIDE: &dyn Fn(NodeId) -> usize = &|_| 0;

    /// A clipping group `id` of a path `id + 4` clipped to linked type, a group `id + 1` of the frames `id + 2` and
    /// `id + 3`, which go into `linked`.
    fn clipped_to_linked_type(id: u64, linked: &mut HashMap<NodeId, NodeId>) -> Node {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        linked.extend([id + 2, id + 3].map(|frame| (NodeId(frame), NodeId(id + 3))));
        group_of(id, vec![group_of(id + 1, vec![leaf(id + 2), leaf(id + 3)], false), leaf(id + 4)], true)
    }

    /// Two clipping paths, 1 and 2, that can't be read as one: the second has an effect.
    fn paths_that_only_nest() -> [Node; 2] {
        let plain = Node::path(NodeId(1), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0)), Default::default());
        let mut shifted = plain.clone();
        shifted.id = NodeId(2);
        shifted.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 50}),
            visible: true,
        });
        [plain, shifted]
    }

    /// An unpainted wraparound clip copy keeps its transform and drops crop marks.
    #[test]
    fn wraparound_clip_copy_keeps_the_transform_and_leaves_crop_marks_on_the_original() {
        let mut reader = Reader::new(&[]);
        let [_, mut path] = paths_that_only_nest();
        path.set_clipping_path(true);
        let transforms = path.appearance.effects.clone();
        path.appearance.effects.push(Effect { id: vectorcraft_doc::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
        let copies = reader.clips_out_of_wraparound(std::slice::from_ref(&path), &HashSet::from([0])).unwrap();
        let [(0, copy)] = copies.as_slice() else { panic!("{copies:?}") };
        assert!(path.clip_paint().stroke.is_some());
        assert!(copy.clip_paint().stroke.is_none());
        assert_eq!(copy.appearance.effects, transforms);
        assert!(copy.is_clipping_path());
        assert_eq!(reader.nodes + 1, reader.copy_weight(copy, 1));
    }

    /// A wraparound clip copy clips to the outline that an effect of the fill, or one of the object that takes its width from
    /// the stroke, gives the original. It doesn't paint.
    #[test]
    fn wraparound_clip_copy_keeps_the_outline_of_effects_on_paint() {
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut offset = vectorcraft_doc::FillLayer::new(black());
        offset.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 5.0})));
        let stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black(), 6.0));
        for (item, own) in [(AppearanceItem::Fill(offset), None), (stroke, Some(effect("path.outlineStroke", serde_json::json!({}))))] {
            let [mut path, _] = paths_that_only_nest();
            path.set_clipping_path(true);
            path.appearance.items = vec![item];
            path.appearance.effects.extend(own);
            let original = vectorcraft_effects::clip_outline(&path).unwrap();
            assert_ne!(original.0, vectorcraft_effects::geometric_clip_outline(&path).unwrap().0);

            let copies = Reader::new(&[]).clips_out_of_wraparound(std::slice::from_ref(&path), &HashSet::from([0])).unwrap();
            let [(0, copy)] = copies.as_slice() else { panic!("{copies:?}") };
            assert!(copy.is_clipping_path());
            assert!(!vectorcraft_effects::clip_paints(copy));
            let outline = vectorcraft_effects::clip_outline(copy).unwrap();
            assert_eq!(outline.1, original.1);
            let (area, bounds) = (|p: &BezPath| kurbo::Shape::area(p), |p: &BezPath| kurbo::Shape::bounding_box(p));
            assert!((area(&outline.0) - area(&original.0)).abs() < 1e-6, "{outline:?}");
            assert_eq!(bounds(&outline.0), bounds(&original.0));
        }
    }

    /// The ids of the paths in `n`, those of a group in `group(…)` and those of a clipping group in `clip(…)`.
    fn nesting_of(n: &Node) -> String {
        let NodeKind::Group { children, clip } = &n.kind else { return n.id.0.to_string() };
        let held: Vec<String> = children.iter().map(|c| nesting_of(c)).collect();
        format!("{}({})", if *clip { "clip" } else { "group" }, held.join(" "))
    }

    /// A clipping path made of a linked text object and a path keeps the path where the frames alone are too deep for the
    /// document: the frames are art after it, hidden and locked as it is, with its transparency, text wrap and opacity mask,
    /// which count for each frame. One made of linked type alone stops clipping there.
    #[test]
    fn linked_type_beside_a_path_leaves_the_clipping_path_where_it_is_too_deep() {
        const MAX: usize = vectorcraft_doc::MAX_DEPTH;
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let clipped = |paths: u64| {
            let mut parts = vec![group_of(11, vec![leaf(12), leaf(13)], false)];
            parts.extend((0..paths).map(|k| {
                let mut cut = if paths == 1 { compound_of(14) } else { leaf(14 + k) };
                cut.extras_mut().shape_mode = ShapeMode::Exclude;
                cut
            }));
            let mut shape = group_of(10, parts, false);
            shape.extras_mut().compound_shape = true;
            (shape.visible, shape.locked, shape.opacity) = (false, true, 0.5);
            shape.extras_mut().wrap = Some(TextWrap { offset: 3.0, invert: false });
            shape.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(30), true)));
            group_of(20, vec![shape, leaf(21)], true)
        };
        let linked: HashMap<NodeId, NodeId> = [12, 13].map(|id| (NodeId(id), NodeId(13))).into();
        let kept = (&linked, NONE_BESIDE);
        for (paths, level, nesting, modes) in [
            (2, MAX - 3, "clip(group(group(12 13) 14 15) 21)", vec![ShapeMode::Add, ShapeMode::Exclude, ShapeMode::Exclude]),
            // The paths left are one compound path.
            (2, MAX - 2, "clip(10 12 13 21)", vec![ShapeMode::Add, ShapeMode::Add]),
            (1, MAX - 3, "clip(group(group(12 13) 14) 21)", vec![ShapeMode::Add, ShapeMode::Exclude]),
            // The compound path left is the clipping path itself.
            (1, MAX - 2, "clip(10 12 13 21)", vec![ShapeMode::Add]),
            (0, MAX - 3, "clip(group(group(12 13)) 21)", vec![ShapeMode::Add]),
            (0, MAX - 2, "group(group(12 13) 21)", vec![ShapeMode::Add, ShapeMode::Add]),
        ] {
            let mut n = clipped(paths);
            let mut copies = 0;
            let any = unclip_linked_type(&mut n, level, kept, &mut HashMap::new(), &mut copies);
            assert_eq!((any, nesting_of(&n)), (level == MAX - 2, nesting.to_string()), "{paths} paths, at {level}");
            let kids = n.children().unwrap();
            let hidden: Vec<u64> = kids.iter().filter(|c| !c.visible && c.locked).map(|c| c.id.0).collect();
            let expected: &[u64] = if any && paths > 0 { &[10, 12, 13] } else { &[10] };
            assert_eq!(hidden, expected, "hidden and locked with {paths} paths, at {level}");
            let looks = |n: &Node| (n.opacity, n.extras().wrap.map(|w| w.offset), n.extras().mask.is_some());
            let with_looks: Vec<u64> = kids.iter().filter(|c| looks(c) == (0.5, Some(3.0), true)).map(|c| c.id.0).collect();
            assert_eq!(with_looks, expected, "the looks with {paths} paths, at {level}");
            // The text wrap and the one object of the mask's art, for each of the two frames.
            assert_eq!(copies, if any && paths > 0 { 4 } else { 0 }, "{paths} paths, at {level}");
            let shape = &kids[0];
            assert_eq!(shape.extras().compound_shape, !any, "{paths} paths, at {level}");
            assert_eq!(matches!(shape.kind, NodeKind::Compound { .. }), any && paths > 0, "{paths} paths, at {level}");
            assert_eq!(shape.children().unwrap().iter().map(|n| n.extras().shape_mode).collect::<Vec<_>>(), modes, "{paths} paths, at {level}");
        }
    }

    /// Other type that leaves a clipping path with linked type keeps the transparency and the text wrap of that path, which
    /// count for it too. It has the opacity mask where it goes right beside the path, as deep as the path's own.
    #[test]
    fn other_type_that_leaves_a_clipping_path_keeps_its_look() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let linked: HashMap<NodeId, NodeId> = [12, 13].map(|id| (NodeId(id), NodeId(13))).into();
        // The wrap and the one object of the mask's art count for each frame, and for the other type what it has.
        for (beside, weight) in [(true, 6), (false, 5)] {
            let text = Node::new(NodeId(16), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "A", Default::default()))));
            let mut shape = group_of(10, vec![group_of(11, vec![leaf(12), leaf(13)], false), text, leaf(14)], false);
            (shape.opacity, shape.blend, shape.isolate) = (0.5, BlendMode::Multiply, true);
            shape.extras_mut().wrap = Some(TextWrap { offset: 3.0, invert: false });
            shape.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(30), true)));
            let mut copies = 0;
            let art = take_deep_type(&mut shape, beside, (&linked, NONE_BESIDE), &mut HashMap::new(), &mut copies).unwrap();
            assert_eq!(art.iter().map(|n| n.id.0).collect::<Vec<_>>(), [12, 13, 16], "beside: {beside}");
            for n in &art {
                let look = (n.opacity, n.blend, n.isolate, n.extras().wrap.map(|w| w.offset));
                assert_eq!(look, (0.5, BlendMode::Multiply, true, Some(3.0)), "{:?}, beside: {beside}", n.id);
                assert_eq!(n.extras().mask.is_some(), beside || n.id != NodeId(16), "{:?}, beside: {beside}", n.id);
            }
            assert_eq!(copies, weight, "beside: {beside}");
        }
        // Type with an opacity mask of its own keeps it.
        let mut text = Node::new(NodeId(16), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "A", Default::default()))));
        text.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(31), true)));
        let mut shape = group_of(10, vec![group_of(11, vec![leaf(12), leaf(13)], false), text, leaf(14)], false);
        shape.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(30), true)));
        let art = take_deep_type(&mut shape, true, (&linked, NONE_BESIDE), &mut HashMap::new(), &mut 0).unwrap();
        let masks: Vec<_> = art.iter().map(|n| n.extras().mask.as_ref().map(|m| m.art.id.0)).collect();
        assert_eq!(masks, [Some(30), Some(30), Some(31)]);
    }

    /// A compound path of one path, as the reader makes of the paths beside type in a compound path. The path has the next id.
    fn compound_of(id: u64) -> Node {
        let path = Node::path(NodeId(id + 1), PathData::default(), Default::default());
        Node::new(NodeId(id), NodeKind::Compound { children: vec![Arc::new(path)], rule: FillRule::NonZero })
    }

    /// So it is where other clipping paths of the container nest over that clipping path. Linked type that is a clipping path
    /// itself stops clipping first, and the other clipping paths all stay. The compound path beside the linked type is as deep
    /// as the frames until it is the clipping path itself.
    #[test]
    fn linked_type_beside_a_path_leaves_the_clipping_path_under_others() {
        const MAX: usize = vectorcraft_doc::MAX_DEPTH;
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        // The clipping path holds the frames 1012 and 1013, a compound path, and other type.
        let shape = |path: bool, text: bool| {
            let mut parts = vec![group_of(1011, vec![leaf(1012), leaf(1013)], false)];
            let other = TextObject::point(Point::ORIGIN, "A", Default::default());
            parts.extend(text.then(|| Node::new(NodeId(1016), NodeKind::Text(Box::new(other)))));
            parts.extend(path.then(|| compound_of(1014)));
            group_of(1010, parts, false)
        };
        let paths = || vec![leaf(1), leaf(2)];
        let story = || vec![leaf(1021), leaf(1022)];
        for (over, shape, at, nesting) in [
            (paths(), shape(true, false), MAX - 5, "clip(1 clip(2 clip(group(group(1012 1013) 1014) 1099)))"),
            (paths(), shape(true, false), MAX - 4, "clip(1 clip(2 clip(1010 1012 1013 1099)))"),
            (paths(), shape(false, false), MAX - 4, "clip(1 clip(2 group(1012 1013) 1099))"),
            // The other type goes too beside a path. Alone it still clips.
            (paths(), shape(true, true), MAX - 4, "clip(1 clip(2 clip(1010 1012 1013 1016 1099)))"),
            (paths(), shape(false, true), MAX - 4, "clip(1 clip(2 clip(group(1016) 1012 1013 1099)))"),
            (story(), shape(true, false), MAX - 4, "clip(group(1021 1022) clip(group(group(1012 1013) 1014) 1099))"),
            (story(), shape(true, false), MAX - 3, "clip(group(group(1012 1013) 1014) 1021 1022 1099)"),
        ] {
            let mut reader = Reader::new(&[]);
            reader.linked_clips.extend([(1012, 1013), (1013, 1013), (1021, 1022), (1022, 1022)].map(|(id, first)| (NodeId(id), NodeId(first))));
            let mut kids = over;
            kids.extend([shape, leaf(1099)]);
            let (children, clip) = reader.clip_first(kids, &[0, 1, 2], false, at).unwrap();
            assert_eq!(nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip })), nesting, "at {at}");
            let all_clip = nesting.contains("group(group(") && !nesting.contains(" 1021 1022 1099");
            assert_eq!(reader.warnings, if all_clip { vec![] } else { vec![MASK_NOT_CLIPPED] }, "at {at}: {nesting}");
        }
    }

    /// Where the art is too deep under a clipping path made of linked type and a path, and under the paths nested in it, the
    /// type stops clipping and that path is read as one with the others.
    #[test]
    fn linked_type_beside_a_path_lets_it_combine_with_the_paths_nested_in_it() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let [plain, _] = paths_that_only_nest();
        let mut own = plain.clone();
        own.id = NodeId(1015);
        let compound = Node::new(NodeId(1014), NodeKind::Compound { children: vec![Arc::new(own)], rule: FillRule::NonZero });
        let shape = group_of(1010, vec![group_of(1011, vec![leaf(1012), leaf(1013)], false), compound], false);
        let mut kids = vec![shape];
        kids.extend(vec![plain; 4]);
        kids.push(leaf(1099));
        let mut reader = Reader::new(&[]);
        reader.linked_clips.extend([1012, 1013].map(|id| (NodeId(id), NodeId(1013))));
        let (children, clip) = reader.clip_first(kids, &[0, 1, 2, 3, 4], false, vectorcraft_doc::MAX_DEPTH - 4).unwrap();
        assert_eq!(nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip })), "clip(1010 1012 1013 1099)");
        assert_eq!(reader.warnings, [MASK_NOT_CLIPPED, CLIPS_COMBINED]);
    }

    /// Where a clipping path made of type and a path is too deep under another one, the type alone stops clipping: the path
    /// clips, nested or read as one with the other. It stops too where neither fits, so that the file still opens.
    #[test]
    fn a_path_beside_type_clips_without_it_where_clipping_paths_nest_too_deeply() {
        const MAX: usize = vectorcraft_doc::MAX_DEPTH;
        let [plain, shifted] = paths_that_only_nest();
        for (outer, at, nesting, notes) in [
            (&shifted, MAX - 2, "clip(2 clip(1010 1012 1099))", vec![MASK_NOT_CLIPPED]),
            (&plain, MAX - 1, "clip(1 1012 1099)", vec![MASK_NOT_CLIPPED, CLIPS_COMBINED]),
            (&shifted, MAX - 1, "clip(2 1010 1012 1099)", vec![MASK_NOT_CLIPPED, PATHS_NOT_CLIPPED]),
        ] {
            let mut own = plain.clone();
            own.id = NodeId(1015);
            let text = TextObject::point(kurbo::Point::ZERO, "a", Default::default());
            let shape = group_of(1010, vec![Node::new(NodeId(1012), NodeKind::Text(Box::new(text))), own], false);
            let art = Node::path(NodeId(1099), PathData::default(), Default::default());
            let mut reader = Reader::new(&[]);
            let (children, clip) = reader.clip_first(vec![outer.clone(), shape, art], &[0, 1], false, at).unwrap();
            assert_eq!(nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip })), nesting, "at {at}");
            assert_eq!(reader.warnings, notes, "at {at}");
        }
    }

    /// A copy of a wraparound text's clipping path that is too many to nest is art after the clipping path that stays, a
    /// compound path, and doesn't take its place.
    #[test]
    fn a_wraparound_clip_copy_that_stops_clipping_leaves_a_compound_path_to_clip() {
        let mut reader = Reader::new(&[]);
        let [mut path, shifted] = paths_that_only_nest();
        path.set_clipping_path(true);
        let mut copies = reader.clips_out_of_wraparound(std::slice::from_ref(&path), &HashSet::from([0])).unwrap();
        let Some((0, copy)) = copies.pop() else { panic!("no copy") };
        let spare = copy.id;
        // An effect keeps the two from being read as one.
        let mut outer = compound_of(10);
        outer.appearance = shifted.appearance.clone();
        let art = group_of(98, vec![Node::path(NodeId(99), PathData::default(), Default::default())], false);
        let (children, clip) = reader.clip_first(vec![outer, copy, art], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 2).unwrap();
        let group = Node::new(NodeId(97), NodeKind::Group { children, clip });
        assert_eq!(nesting_of(&group), format!("clip(10 {} group(99))", spare.0));
        assert_eq!(group.clipping_path().map(|n| n.id), Some(NodeId(10)));
        assert_eq!(reader.warnings, [PATHS_NOT_CLIPPED]);
    }

    /// Of two linked text objects that clip a container beside a path, the inner one alone stops clipping where only one
    /// fits over the art, or where its own frames are too deep. Both stop where the art has no room for either.
    #[test]
    fn linked_type_that_clips_a_container_stays_where_it_fits() {
        const MAX: usize = vectorcraft_doc::MAX_DEPTH;
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        for (at, groups, nesting) in [
            (MAX - 4, 0, "clip(group(1011 1012) clip(1 clip(group(1021 1022) 1099)))"),
            // The inner type's frames would be 33 deep.
            (MAX - 3, 0, "clip(group(1011 1012) clip(1 1021 1022 1099))"),
            // The frames of both fit, and the art doesn't.
            (MAX - 4, 2, "clip(group(1011 1012) clip(1 1021 1022 group(group(1099))))"),
            (MAX - 4, 3, "clip(1 1011 1012 1021 1022 group(group(group(1099))))"),
        ] {
            let mut reader = Reader::new(&[]);
            reader.linked_clips.extend([(1011, 1012), (1012, 1012), (1021, 1022), (1022, 1022)].map(|(id, first)| (NodeId(id), NodeId(first))));
            let art = (0..groups).fold(leaf(1099), |art, k| group_of(1100 + k, vec![art], false));
            let kids = vec![leaf(1011), leaf(1012), leaf(1), leaf(1021), leaf(1022), art];
            let (children, clip) = reader.clip_first(kids, &[0, 1, 2, 3, 4], false, at).unwrap();
            assert_eq!(nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip })), nesting, "at {at}, art in {groups} groups");
            let both_clip = nesting.contains("group(1011") && nesting.contains("group(1021");
            assert_eq!(reader.warnings, if both_clip { vec![] } else { vec![MASK_NOT_CLIPPED] }, "at {at}, art in {groups} groups");
        }
    }

    /// Of two linked text objects that clip a container, the outer one still clips when linked type used as a mask in the art
    /// is too deep even under one of them: that type stops clipping, which leaves room for one.
    #[test]
    fn linked_type_too_deep_in_the_art_leaves_room_for_the_outer_linked_type() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let mut reader = Reader::new(&[]);
        reader.linked_clips.extend([(1011, 1012), (1012, 1012), (1021, 1022), (1022, 1022)].map(|(id, first)| (NodeId(id), NodeId(first))));
        let art = clipped_to_linked_type(20, &mut reader.linked_clips);
        let kids = vec![leaf(1011), leaf(1012), leaf(1021), leaf(1022), art];
        let (children, clip) = reader.clip_first(kids, &[0, 1, 2, 3], false, vectorcraft_doc::MAX_DEPTH - 2).unwrap();
        let nesting = nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip }));
        assert_eq!(nesting, "clip(group(1011 1012) 1021 1022 group(22 23 24))");
        assert_eq!(reader.warnings, [MASK_NOT_CLIPPED]);
    }

    /// Linked type used as a mask in the art still clips when the paths around it are read as one, once the linked type
    /// beside them has stopped clipping.
    #[test]
    fn linked_type_in_the_art_still_clips_when_the_paths_around_it_combine() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let mut reader = Reader::new(&[]);
        reader.linked_clips.extend([1011, 1012].map(|id| (NodeId(id), NodeId(1012))));
        let art = clipped_to_linked_type(20, &mut reader.linked_clips);
        let [plain, _] = paths_that_only_nest();
        let kids = vec![leaf(1011), leaf(1012), plain.clone(), plain, art];
        let (children, clip) = reader.clip_first(kids, &[0, 1, 2, 3], false, vectorcraft_doc::MAX_DEPTH - 3).unwrap();
        let nesting = nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip }));
        assert_eq!(nesting, "clip(1 1011 1012 clip(group(22 23) 24))");
        assert_eq!(reader.warnings, [MASK_NOT_CLIPPED, CLIPS_COMBINED]);
    }

    /// A clipping path of nothing but linked stories paints beside its frames where it is too deep to clip.
    #[test]
    fn a_compound_clip_of_linked_stories_keeps_its_paint_when_it_stops_clipping() {
        let mut reader = Reader::new(&[]);
        let story = |id: u64, linked: &mut HashMap<NodeId, NodeId>| {
            let frames = [id + 1, id + 2].map(|i| {
                linked.insert(NodeId(i), NodeId(id + 2));
                Node::new(NodeId(i), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "", Default::default()))))
            });
            group_of(id, Vec::from(frames), false)
        };
        let shape = group_of(10, vec![story(20, &mut reader.linked_clips), story(30, &mut reader.linked_clips)], false);
        let [path, _] = paths_that_only_nest();
        let part = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        reader
            .type_paints
            .insert(shape.id, TypePaint { behind: vec![part(40)], under: vec![part(41)], over: vec![part(42)], ..TypePaint::default() });
        let (children, clip) = reader.clip_first(vec![shape, path, part(50)], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 2).unwrap();
        assert_eq!(nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip })), "clip(1 40 41 group(21 22 31 32) 42 50)");
        assert!(reader.type_paints.is_empty());
        assert_eq!(reader.warnings, [MASK_NOT_CLIPPED]);
    }

    /// An opacity mask on linked type used as a mask, or on the group of its frames, that is too deep doesn't keep the type
    /// from clipping beside clipping paths, nor the paths from being read as one. That of other art is still refused.
    #[test]
    fn opacity_masks_of_linked_type_do_not_count_where_clipping_paths_nest() {
        const MAX: usize = vectorcraft_doc::MAX_DEPTH;
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let masked = |mut n: Node, art: Node| {
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            n
        };
        let read = |kids: Vec<Node>, clips: &[usize], at: usize| {
            let mut reader = Reader::new(&[]);
            reader.linked_clips.extend([1012, 1013].map(|id| (NodeId(id), NodeId(1013))));
            let read = reader.clip_first(kids, clips, false, at);
            (read.map(|(children, clip)| nesting_of(&Node::new(NodeId(0), NodeKind::Group { children, clip }))), reader.warnings)
        };
        let frames = || vec![masked(leaf(1012), leaf(1020)), leaf(1013)];
        let [plain, shifted] = paths_that_only_nest();

        let mut kids = frames();
        kids.extend([leaf(1), leaf(1099)]);
        assert_eq!(read(kids, &[0, 1, 2], MAX - 2), (Ok("clip(group(1012 1013) clip(1 1099))".into()), vec![]));

        // Deeper in, with a mask on the group of the frames too, whose art holds two levels.
        let type_group = masked(group_of(1011, frames(), false), group_of(1030, vec![leaf(1031)], false));
        let clipped = group_of(1010, vec![type_group, leaf(1014)], true);
        // Paths that could be read as one stay two, for they fit.
        for second in [leaf(2), shifted.clone()] {
            let nested = read(vec![plain.clone(), second, clipped.clone()], &[0, 1], MAX - 4);
            assert_eq!(nested, (Ok("clip(1 clip(2 clip(group(1012 1013) 1014)))".into()), vec![]));
        }
        let mut many = vec![plain.clone(); MAX];
        many.push(clipped);
        let one = read(many, &(0..MAX).collect::<Vec<_>>(), MAX - 3);
        assert_eq!(one, (Ok("clip(1 clip(group(1012 1013) 1014))".into()), vec![CLIPS_COMBINED.to_string()]));

        let refused = read(vec![plain, shifted, masked(leaf(1099), leaf(1020))], &[0, 1], MAX - 2);
        assert_eq!(refused, (Err("its clipping masks are nested too deeply".into()), vec![]));
    }

    /// Where clipping paths that can't be read as one nest over linked type used as a mask, only the type that is too
    /// deep for the document stops clipping: type a level less deep beside it still clips.
    #[test]
    fn clipping_paths_that_nest_too_deeply_unclip_only_the_linked_type_that_is_too_deep() {
        let mut reader = Reader::new(&[]);
        let [plain, shifted] = paths_that_only_nest();
        let fits = group_of(10, vec![clipped_to_linked_type(20, &mut reader.linked_clips)], false);
        let deep = group_of(30, vec![group_of(31, vec![clipped_to_linked_type(40, &mut reader.linked_clips)], false)], false);
        let (children, clipping) = reader.clip_first(vec![plain, shifted, fits, deep], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 5).unwrap();
        assert!(clipping);
        let NodeKind::Group { children, clip: true } = &children[1].kind else { panic!("the second path's group: {children:?}") };
        let [_, fits, deep] = children.as_slice() else { panic!("the second path and the art: {children:?}") };
        let members = |n: &Node| {
            let NodeKind::Group { children, clip } = &n.kind else { panic!("a group: {n:?}") };
            (*clip, children.iter().map(|c| c.id.0).collect::<Vec<_>>())
        };
        assert_eq!(members(&fits.children().unwrap()[0]), (true, vec![21, 24]));
        assert_eq!(members(&deep.children().unwrap()[0].children().unwrap()[0]), (false, vec![42, 43, 44]));
        assert_eq!(reader.warnings, [MASK_NOT_CLIPPED]);
    }

    /// The art of a frame's opacity mask doesn't count to the depth of linked type used as a mask: the type paints nothing,
    /// so it clips without its mask. The frames taken out of their group take on what was written for it: the transparency
    /// and the wrap each of them, the name, the tags and the ids the last one. The wrap counts for the frame after the first.
    #[test]
    fn linked_type_that_is_too_deep_is_unclipped_with_what_its_group_had() {
        let (mut linked, mut ids, mut copies) = (HashMap::new(), HashMap::new(), 0);
        let mut clipped = clipped_to_linked_type(10, &mut linked);
        let level = vectorcraft_doc::MAX_DEPTH - 2;
        let kept = (&linked, NONE_BESIDE);
        assert!(unclip_linked_type(&mut clipped.clone(), level + 1, kept, &mut HashMap::new(), &mut copies), "the frames are too deep");
        assert_eq!(copies, 0, "the group had nothing for its frames");
        let wrap = Some(TextWrap { offset: 3.0, invert: false });
        let type_group = Arc::make_mut(&mut clipped.children_mut().unwrap()[0]);
        type_group.name = Some("Heading".into());
        type_group.extras_mut().wrap = wrap;
        type_group.edit_attrs(|a| a.data.push(("part".into(), "A-12".into())));
        (type_group.opacity, type_group.blend, type_group.isolate, type_group.knockout_shape) = (0.5, BlendMode::Multiply, true, true);
        let art = Node::path(NodeId(20), PathData::default(), Default::default());
        let frame = Arc::make_mut(&mut type_group.children_mut().unwrap()[0]);
        (frame.opacity, frame.blend) = (0.5, BlendMode::Screen);
        frame.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        assert!(!unclip_linked_type(&mut clipped, level, kept, &mut ids, &mut copies), "the frames fit, and the mask's art doesn't");
        assert_eq!(copies, 0);
        assert!(unclip_linked_type(&mut clipped, level + 1, kept, &mut ids, &mut copies), "the frames are too deep");
        assert_eq!(copies, 1);
        let NodeKind::Group { children, clip: false } = &clipped.kind else { panic!("{:?}", clipped.kind) };
        let [first, last, art] = children.as_slice() else { panic!("{children:?}") };
        assert_eq!([first.id, last.id, art.id], [12, 13, 14].map(NodeId));
        assert!(first.extras().mask.is_some() && last.extras().mask.is_none());
        assert_eq!([first, last, art].map(|n| (n.name.as_deref(), n.extras().wrap)), [(None, wrap), (Some("Heading"), wrap), (None, None)]);
        assert_eq!([first, last].map(|n| n.extras().attrs.as_ref().map_or(0, |a| a.data.len())), [0, 1]);
        let looks = [first, last, art].map(|n| (n.opacity, n.blend, n.isolate, n.knockout_shape));
        let multiplied = |opacity| (opacity, BlendMode::Multiply, true, true);
        assert_eq!(looks, [multiplied(0.25), multiplied(0.5), (1.0, BlendMode::Normal, false, false)]);
        assert_eq!(ids, HashMap::from([(NodeId(11), NodeId(13))]));
        // Nor does the mask's art keep the frames from being grouped: here at the last level that they fit.
        let frames: Vec<Node> = children.iter().take(2).map(|n| n.as_ref().clone()).collect();
        for (at, clips) in [(level, vec![0]), (level + 1, vec![])] {
            let mut reader = Reader::new(&[]);
            reader.linked_clips = linked.clone();
            let (_, grouped) = reader.group_linked_type(frames.clone(), &[0, 1], at);
            assert_eq!((grouped, reader.warnings.is_empty()), (clips.clone(), !clips.is_empty()), "at {at}");
        }
    }

    /// Linked type that turns out too deep once the whole file is read counts what its frames take on from their group. Here
    /// that is one, the second frame's text wrap: the file is refused only when it is at the limit of objects already.
    #[test]
    fn linked_type_unclipped_at_the_end_counts_what_its_frames_take_on() {
        for (read, unclipped) in [(MAX_NODES - 1, Ok(())), (MAX_NODES, Err(format!("it has more than {MAX_NODES} objects")))] {
            let mut reader = Reader::new(&[]);
            let mut top = clipped_to_linked_type(10, &mut reader.linked_clips);
            Arc::make_mut(&mut top.children_mut().unwrap()[0]).extras_mut().wrap = Some(TextWrap { offset: 3.0, invert: false });
            for id in 0..vectorcraft_doc::MAX_DEPTH as u64 - 2 {
                top = group_of(100 + id, vec![top], false);
            }
            reader.doc.layers.push(Arc::new(top));
            reader.nodes = read;
            assert_eq!(reader.unclip_deep_linked_type(), unclipped, "{read} objects read");
            assert_eq!((reader.nodes, reader.warnings.as_slice()), (read + 1, [MASK_NOT_CLIPPED.to_string()].as_slice()));
        }
    }

    /// A group that stands for its layer's art goes at the end, and what it held is a level less deep: an opacity mask of
    /// painted linked type that fits then is kept without a warning. A group that stays leaves the mask too deep.
    #[test]
    fn a_type_mask_that_fits_once_the_layer_takes_its_art_has_no_warning() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        for waits in [true, false] {
            let mut reader = Reader::new(&[]);
            let mut frame = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Type", Default::default()))));
            assert!(is_painted(&frame));
            frame.extras_mut().mask = Some(Box::new(OpacityMask::new(leaf(2), true)));
            reader.linked_clips.insert(NodeId(1), NodeId(1));
            // The layer and the group of its art are over these groups, and the frame is at the last level.
            let mut top = frame;
            for id in 0..vectorcraft_doc::MAX_DEPTH as u64 - 3 {
                top = group_of(100 + id, vec![top], false);
            }
            let mut art = group_of(200, vec![top], false);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(leaf(3), true)));
            if waits {
                reader.waiting_groups.insert(NodeId(200), LayerMark::Art);
            }
            let mut layer = Node::layer(NodeId(201), "Layer 1", LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(art));
            reader.doc.layers = vec![Arc::new(layer)];
            let Ok(read) = reader.finish() else { panic!("the file is read") };
            assert_eq!(read.warnings.iter().any(|w| w == TYPE_MASK_LEFT_OUT), !waits, "waits {waits}: {:?}", read.warnings);
        }
    }

    /// The opacity mask of linked type counts for each frame after the first with the looks kept for the objects in its art,
    /// which can take their places in every frame: here one object and its look of three, for the second frame. That holds
    /// for the mask in the type's own dictionary and for one its group had, and for the look of warped type as for that of
    /// another object.
    #[test]
    fn a_mask_of_linked_type_counts_the_looks_kept_for_its_objects() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let look = group_of(51, vec![leaf(52), leaf(53)], false);
        let mut reader = Reader::new(&[]);
        reader.masked_looks.insert(NodeId(50), look.clone());
        reader.open(Kind::Group, false).unwrap();
        reader.frames.last_mut().unwrap().children = vec![leaf(2), leaf(1)];
        reader.after_object = true;
        reader.doc.text_threads = vec![vec![NodeId(1), NodeId(2)]];
        let mask = Obj { art: Some(Arc::new(leaf(50))), ..Default::default() };
        let dictionary = Obj { entries: vec![(Some("AI9_Mask".into()), vec![V::Obj(Rc::new(mask))])], ..Default::default() };
        let before = reader.nodes;
        reader.art_dictionary(&dictionary).unwrap();
        assert_eq!(reader.nodes - before, 4);
        let masked: Vec<bool> = reader.frames.last().unwrap().children.iter().map(|n| n.extras().mask.is_some()).collect();
        assert_eq!(masked, [true, true]);

        // Groups that make the frames too deep for the document once the file is read.
        for warped in [false, true] {
            let mut reader = Reader::new(&[]);
            if warped {
                reader.warped_slots.insert(NodeId(50), 0);
                reader.warped_type.push(WarpedLook { slot: NodeId(50), look: look.clone(), left_out: None });
            } else {
                reader.masked_looks.insert(NodeId(50), look.clone());
            }
            let mut top = clipped_to_linked_type(10, &mut reader.linked_clips);
            let type_group = Arc::make_mut(&mut top.children_mut().unwrap()[0]);
            type_group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(50), true)));
            for id in 0..vectorcraft_doc::MAX_DEPTH as u64 - 2 {
                top = group_of(100 + id, vec![top], false);
            }
            reader.doc.layers = vec![Arc::new(top)];
            let before = reader.nodes;
            assert_eq!(reader.unclip_deep_linked_type(), Ok(()), "warped: {warped}");
            assert_eq!((reader.nodes - before, reader.warnings.as_slice()), (4, [MASK_NOT_CLIPPED.to_string()].as_slice()), "warped: {warped}");
            assert_eq!(reader.doc.layers.len(), 1, "warped: {warped}");
        }
    }

    /// The effects and the transparency of a plain group in a compound path are the compound path's where the group holds all
    /// its paths. Beside other paths they reshape the group's own, with a warning when the paths use separate bounds.
    #[test]
    fn the_effects_of_a_group_in_a_compound_path_reshape_its_paths() {
        let (shifted, path) = nested_compound_with_effect();
        let gs = GState::default();
        let other = |id, x: f64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 40.0, 40.0));
            let mut n = Node::path(NodeId(id), shape, Default::default());
            n.appearance = path.appearance.clone();
            n
        };
        let group = |kids: Vec<Node>| {
            let mut group = group_of(904, kids, false);
            group.appearance.effects = shifted.appearance.effects.clone();
            group.opacity = 0.75;
            group
        };
        let mut reader = Reader::new(&[]);
        for alone in [group(vec![path.clone()]), group_of(906, vec![group(vec![path.clone()])], false)] {
            let (outer, _) = reader.end_compound(vec![alone], &gs, false, false).unwrap();
            let outer = outer.unwrap();
            assert_eq!((effects_and_places(&outer), outer.opacity), ((1, vec![(0, 0.0)]), 0.75));
            assert_eq!(drawn_at(&outer, [20.0, 60.0, 100.0]), [false, true, false]);
        }
        let (outer, _) = reader.end_compound(vec![group(vec![path.clone()]), other(905, 120.0)], &gs, false, false).unwrap();
        let outer = outer.unwrap();
        assert_eq!((effects_and_places(&outer), outer.opacity), ((0, vec![(0, 50.0), (0, 120.0)]), 1.0));
        assert_eq!(drawn_at(&outer, [20.0, 60.0, 140.0]), [false, true, true]);
        // One that turns the group around its middle turns each path around its own.
        for (parts, warned) in [(vec![path.clone()], false), (vec![path.clone(), other(907, 60.0)], true)] {
            let mut reader = Reader::new(&[]);
            let mut turned = group(parts);
            turned.appearance.effects[0].params = serde_json::json!({"rotate": 90});
            let kids = vec![turned, other(905, 120.0)];
            assert!(reader.end_compound(kids, &gs, false, false).unwrap().0.is_some());
            assert_eq!(reader.warnings.iter().any(|w| w == NESTED_PATHS_RESHAPED_APART), warned, "{:?}", reader.warnings);
        }
        // A clipping path and its separate fill turn around their own bounds.
        let mut reader = Reader::new(&[]);
        let mut filled = path.clone();
        filled.set_clipping_path(true);
        let mut unpainted = other(907, 60.0);
        unpainted.set_clipping_path(true);
        clear_paint(&mut unpainted);
        let mut turned = group(vec![filled, unpainted]);
        turned.appearance.effects[0].params = serde_json::json!({"rotate": 90});
        let (outer, fill) = reader.end_compound(vec![turned], &gs, true, false).unwrap();
        assert!(outer.is_some() && fill.is_some());
        assert_eq!(reader.warnings, [NESTED_PATHS_RESHAPED_APART]);
        // A shadow of the group would be on the other path too. Where the group is alone it is the compound path's.
        for beside in [vec![], vec![other(905, 120.0)]] {
            let mut reader = Reader::new(&[]);
            let mut shaded = group(vec![path.clone()]);
            shaded.appearance.effects[0].id = "stylize.dropShadow".into();
            let alone = beside.is_empty();
            let (outer, _) = reader.end_compound([vec![shaded.clone()], beside].concat(), &gs, false, false).unwrap();
            assert_eq!(outer.unwrap().appearance.effects.len(), usize::from(alone));
            assert_eq!(reader.warnings.iter().any(|w| w == PATH_EFFECTS_LEFT_OUT), !alone, "{:?}", reader.warnings);
            // Type keeps the shadow in both cases. The paths keep it when the group holds all the paths.
            let mut reader = Reader::new(&[]);
            shaded.children_mut().unwrap().extend([Arc::new(other(907, 60.0)), Arc::new(mask_type(908))]);
            reader.pass_effects_of_mixed(&mut shaded, !alone);
            let effects: Vec<_> = shaded.children().unwrap().iter().map(|n| n.appearance.effects.len()).collect();
            assert_eq!((effects, shaded.appearance.effects.len()), (vec![usize::from(alone), usize::from(alone), 1], 0));
            assert_eq!(reader.warnings.iter().any(|w| w == PATH_EFFECTS_LEFT_OUT), !alone, "{:?}", reader.warnings);
        }
        // A nested mixed group has a path beside it.
        let mut reader = Reader::new(&[]);
        let mut shaded = group_of(909, vec![path.clone(), mask_type(908)], false);
        shaded.appearance.effects = shifted.appearance.effects.clone();
        shaded.appearance.effects[0].id = "stylize.dropShadow".into();
        let mut mixed = group_of(910, vec![other(907, 60.0), shaded], false);
        reader.pass_effects_of_mixed(&mut mixed, false);
        let children = mixed.children().unwrap()[1].children().unwrap();
        assert!(children[0].appearance.effects.is_empty());
        assert_eq!(children[1].appearance.effects.len(), 1);
        assert_eq!(reader.warnings, [PATH_EFFECTS_LEFT_OUT]);
        // The shadow reaches both paths through plain groups, which keep the transform until they are ungrouped.
        let mut compound = shifted.clone();
        compound.appearance.effects.clear();
        let paths = group_of(910, vec![path.clone(), group_of(911, vec![compound], false)], false);
        let mut mixed = group(vec![paths, mask_type(908)]);
        let mut shadow = shifted.appearance.effects[0].clone();
        shadow.id = "stylize.dropShadow".into();
        mixed.appearance.effects.push(shadow.clone());
        let mut full = Reader::new(&[]);
        full.nodes = MAX_NODES - 4;
        let mut limited = mixed.clone();
        full.pass_effects_of_mixed(&mut limited, false);
        assert_eq!(full.nodes, MAX_NODES);
        assert_eq!(full.warnings, [PATH_EFFECTS_LEFT_OUT]);
        assert!(limited.children().unwrap()[0].children().unwrap()[0].appearance.effects.is_empty());
        let mut reader = Reader::new(&[]);
        reader.pass_effects_of_mixed(&mut mixed, false);
        assert_eq!(reader.nodes, 5);
        let paths = &mixed.children().unwrap()[0];
        assert_eq!(paths.appearance.effects, shifted.appearance.effects);
        let mut parts = vec![];
        reader.ungroup_into(Node::clone(paths), &mut parts);
        assert_eq!(parts.len(), 2);
        for part in parts {
            assert_eq!(part.appearance.effects.as_slice(), &[shadow.clone(), shifted.appearance.effects[0].clone()]);
        }
        assert!(reader.warnings.is_empty());
        // Past the limit of objects the effects are left out, with a warning.
        let mut reader = Reader::new(&[]);
        reader.nodes = usize::MAX;
        let (kids, _) = reader.ungrouped_members(vec![group(vec![path.clone()]), other(905, 120.0)]);
        assert!(kids[0].appearance.effects.is_empty(), "{kids:?}");
        assert_eq!(reader.warnings, [PATH_EFFECTS_LEFT_OUT]);
    }

    #[test]
    fn paint_read_apart_from_a_clipping_path_gets_its_enclosing_groups_effects() {
        let (mut clip, fill) = nested_compound_with_effect();
        let inner_effect = clip.appearance.effects[0].clone();
        let mut outer_effect = inner_effect.clone();
        outer_effect.params = serde_json::json!({"moveH": 20});
        clip.appearance = Default::default();

        let mut inner = group_of(904, vec![clip.clone(), mask_type(905)], false);
        inner.appearance.effects.push(inner_effect.clone());
        let mut outer = group_of(906, vec![inner, mask_type(907)], false);
        outer.appearance.effects.push(outer_effect.clone());
        let effects = [inner_effect, outer_effect];

        // Two copies go to the fill, two to the outer group's children, and four to the inner group's children.
        for (read, fits) in [(MAX_NODES - 8, true), (MAX_NODES, false)] {
            let mut reader = Reader::new(&[]);
            reader.nodes = read;
            reader.type_paints.insert(clip.id, TypePaint { under: vec![fill.clone()], ..TypePaint::default() });
            let (_, beside) = reader.beside_paths(vec![outer.clone()], false).unwrap();
            let paint = beside.under.iter().chain(&beside.over).find(|n| n.id == fill.id).expect("the detached paint");
            assert_eq!(paint.appearance.effects.as_slice(), if fits { &effects[..] } else { &[] });
            assert_eq!(reader.nodes, MAX_NODES);
            assert_eq!(reader.warnings, if fits { vec![] } else { vec![PATH_EFFECTS_LEFT_OUT] });
        }
    }

    /// A clipping group of several clipping paths in a compound path keeps them, with a warning, where the area they share
    /// can't be one path: one has a stroke, is a guide or has a fill with a geometry effect. Of filled ones it has one clipping path and their fills.
    #[test]
    fn stroked_clipping_paths_of_one_group_in_a_compound_path_are_not_joined() {
        let clip = |id, x: f64, stroked: bool| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 40.0, 40.0));
            let mut n = Node::path(NodeId(id), shape, Default::default());
            let black = Paint::solid(vectorcraft_color::Color::BLACK);
            // A path read from a file has a fill or a stroke only when the file paints one.
            if stroked {
                n.appearance.set_stroke(black);
            } else {
                n.appearance.set_fill(black);
            }
            if let NodeKind::Path { clipping, .. } = &mut n.kind {
                *clipping = true;
            }
            n
        };
        for (stroked, guide, moved) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
            let mut reader = Reader::new(&[]);
            let mut first = clip(901, 0.0, stroked);
            if moved {
                let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true };
                first.appearance.fill_mut().unwrap().effects.push(effect);
            }
            let mut second = clip(902, 20.0, false);
            if let NodeKind::Path { guide: is_guide, .. } = &mut second.kind {
                *is_guide = guide;
            }
            reader.masked_looks.insert(first.id, first.clone());
            let read = reader.nodes;
            let mut group = group_of(903, vec![first.clone(), group_of(904, vec![second], true)], true);
            reader.clip_stacks.insert(group.id);
            let before = group.clone();
            let reaches_out = reader.join_clip_stacks(&mut group);
            if stroked || guide || moved {
                assert_eq!(group, before);
                assert!(!reaches_out);
                assert_eq!(reader.nodes, read);
                assert!(reader.clip_fills.is_empty());
                assert_eq!(reader.masked_looks.get(&first.id), Some(&first));
                assert_eq!(reader.warnings, [GROUP_CLIPS_NOT_JOINED]);
                continue;
            }
            // The first fill reaches out of the area.
            assert!(reaches_out);
            assert!(reader.warnings.is_empty());
            let places: Vec<_> = group.children().unwrap().iter().map(|n| n.path_data().unwrap().bounds().unwrap()).collect();
            let sides: Vec<_> = places.iter().map(|b| (b.x0.round(), b.x1.round())).collect();
            assert_eq!(sides, [(20.0, 40.0), (0.0, 40.0), (20.0, 40.0)]);
        }
        // Type painted inside the first clipping path keeps the clipping paths separate.
        let mut reader = Reader::new(&[]);
        let paths = vec![clip(901, 0.0, false), clip(902, 20.0, false)];
        let text = Node::new(NodeId(905), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default()))));
        reader.type_paints.insert(paths[0].id, TypePaint { under: vec![text], ..TypePaint::default() });
        let (children, clip) = reader.clip_first(paths, &[0, 1], false, 2).unwrap();
        assert!(clip && is_type(&children[1]));
        let mut group = Node::new(NodeId(903), NodeKind::Group { children, clip });
        reader.clip_stacks.insert(group.id);
        let before = group.clone();
        assert!(!reader.join_clip_stacks(&mut group));
        assert_eq!(group, before);
        assert_eq!(reader.warnings, [GROUP_CLIPS_NOT_JOINED]);
    }

    #[test]
    fn clipping_paths_stay_separate_when_their_fills_exceed_the_object_limit() {
        let (_, mut first) = nested_compound_with_effect();
        first.set_clipping_path(true);
        let mut second = first.clone();
        second.id = NodeId(904);
        let stack = group_of(905, vec![first.clone(), group_of(906, vec![second], true)], true);
        let weight = fill_weight(&first, &|_| 0);
        for (read, work) in [(MAX_NODES - weight, usize::MAX), (MAX_NODES - 2 * weight, 0)] {
            let mut reader = Reader::new(&[]);
            reader.nodes = read;
            reader.type_cut_work = work;
            reader.masked_looks.insert(first.id, first.clone());
            reader.clip_stacks.insert(stack.id);
            let mut group = stack.clone();
            assert!(!reader.join_clip_stacks(&mut group));
            assert_eq!(group, stack);
            assert_eq!(reader.nodes, read);
            assert!(reader.clip_fills.is_empty());
            assert_eq!(reader.masked_looks.get(&first.id), Some(&first));
            assert_eq!(reader.warnings, [GROUP_CLIPS_NOT_JOINED]);
        }
    }

    #[test]
    fn a_nested_compound_keeps_its_effects_on_the_paths_only_when_needed() {
        let (inner, painted_path) = nested_compound_with_effect();
        let appearance = inner.appearance.clone();
        let effects = &appearance.effects;
        let mut reader = Reader::new(&[]);
        let gs = GState::default();

        let (outer, _) = reader.end_compound(vec![inner.clone()], &gs, false, false).unwrap();
        let outer = outer.unwrap();
        assert_eq!(&outer.appearance.effects, effects);
        let children = outer.children().unwrap();
        assert_eq!(children.len(), 1);
        assert!(children[0].appearance.effects.is_empty());

        let (outer, _) = reader.end_compound(vec![inner, painted_path], &gs, false, false).unwrap();
        let outer = outer.unwrap();
        assert_eq!(effects_and_places(&outer), (0, vec![(0, 50.0), (0, 0.0)]));
        assert_eq!(drawn_at(&outer, [20.0, 60.0, 100.0]), [true, true, false]);
    }

    /// How many effects compound path `n` has, and for each of its paths how many it has and its left edge.
    fn effects_and_places(n: &Node) -> (usize, Vec<(usize, f64)>) {
        let paths = n.children().unwrap().iter().map(|c| (c.appearance.effects.len(), c.path_data().unwrap().bounds().unwrap().x0));
        (n.appearance.effects.len(), paths.collect())
    }

    /// Whether `n` is drawn at each of `xs`, 20 pt down, on the canvas. An export draws it there too.
    #[track_caller]
    fn drawn_at<const N: usize>(n: &Node, xs: [f64; N]) -> [bool; N] {
        let mut doc = vectorcraft_doc::Document::new(200.0, 50.0);
        let mut n = n.clone();
        n.id = doc.alloc_id();
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(n));
        let at = |doc: &vectorcraft_doc::Document| {
            let drawn = vectorcraft_render::Renderer::new().render_region(doc, craft_geom::Rect::new(0.0, 0.0, 200.0, 50.0), 1.0, false);
            let pixels = drawn.pixels.as_chunks::<4>().0;
            xs.map(|x| pixels[20 * drawn.width as usize + x as usize][3] > 128)
        };
        let canvas = at(&doc);
        if let Some(baked) = vectorcraft_effects::bake_document(&doc) {
            let exported = at(&baked);
            assert_eq!(canvas, exported, "the canvas and an export");
        }
        canvas
    }

    /// The fill of a compound path shows the effects of its paths: those that all of them have on the compound path, the
    /// others in the geometry of the path that has them, also where each path has the same one around its own center.
    #[test]
    fn a_compound_path_draws_the_effects_that_some_of_its_paths_have() {
        let (inner, plain) = nested_compound_with_effect();
        let moved = inner.appearance.effects[0].clone();
        let narrowed = Effect { params: serde_json::json!({"scaleH": 50}), ..moved.clone() };
        let path = |id, x: f64, effects: &[&Effect]| {
            let mut n = plain.clone();
            n.id = NodeId(id);
            let rect = craft_geom::Rect::new(x, 0.0, x + 40.0, 40.0);
            n.kind = Node::path(n.id, craft_geom::shapes::rectangle(rect), Default::default()).kind;
            n.appearance.effects = effects.iter().copied().cloned().collect();
            n
        };
        type Case = (Vec<Node>, [bool; 4]);
        let cases: [Case; 6] = [
            (vec![path(911, 0.0, &[&moved]), path(912, 100.0, &[])], [false, true, true, false]),
            (vec![path(911, 0.0, &[]), path(912, 100.0, &[&moved])], [true, false, false, true]),
            (vec![path(911, 0.0, &[&moved]), path(912, 100.0, &[&moved])], [false, true, false, true]),
            (vec![inner.clone(), path(912, 100.0, &[])], [false, true, true, false]),
            (vec![path(911, 100.0, &[]), inner.clone()], [false, true, true, false]),
            // Together they would be narrowed toward the middle, and drawn at none of these points.
            (vec![path(911, 0.0, &[&narrowed]), path(912, 100.0, &[&narrowed])], [true, false, true, false]),
        ];
        for (i, (kids, expected)) in cases.into_iter().enumerate() {
            let mut reader = Reader::new(&[]);
            let (outer, _) = reader.end_compound(kids, &GState::default(), false, false).unwrap();
            assert_eq!(drawn_at(&outer.unwrap(), [20.0, 70.0, 120.0, 170.0]), expected, "case {i}");
            assert_eq!(reader.warnings, Vec::<String>::new(), "case {i}");
        }
    }

    /// The gradient that a compound path has from a path moves with the path. A pattern stays, with a warning.
    #[test]
    fn the_paint_of_a_compound_path_follows_the_path_that_it_is_from() {
        use vectorcraft_color::gradient::{Gradient, GradientGeom, GradientPaint};
        let (inner, plain) = nested_compound_with_effect();
        let geom = GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(40.0, 0.0), aspect: 1.0, focal: None };
        let mut last = plain.clone();
        last.id = NodeId(904);
        last.appearance.effects.clone_from(&inner.appearance.effects);
        last.appearance.effects[0].params = serde_json::json!({"moveH": 50, "patterns": true});
        last.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::default()) })));
        let mut reader = Reader::new(&[]);
        let (outer, _) = reader.end_compound(vec![plain.clone(), last.clone()], &GState::default(), false, false).unwrap();
        let outer = outer.unwrap();
        let Paint::Gradient(gradient) = outer.appearance.fill_paint() else { panic!("{:?}", outer.appearance) };
        assert_eq!(gradient.geom.map(|g| (g.start.x, g.end.x)), Some((50.0, 90.0)));
        assert!(reader.warnings.is_empty(), "{:?}", reader.warnings);

        last.appearance.set_fill(Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY });
        let _ = reader.end_compound(vec![plain.clone(), last.clone()], &GState::default(), false, false).unwrap();
        assert_eq!(reader.warnings, [PATH_PAINT_LEFT]);

        // A stroke that the effect would scale keeps its width, with the warning. One that only moves has none.
        last.appearance.set_fill(Paint::None);
        last.appearance.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        for (scale, strokes, warnings) in [(50, true, &[PATH_PAINT_LEFT][..]), (50, false, &[][..]), (100, true, &[][..])] {
            last.appearance.effects[0].params = serde_json::json!({"moveH": 50, "scaleH": scale, "strokes": strokes});
            let mut reader = Reader::new(&[]);
            let _ = reader.end_compound(vec![plain.clone(), last.clone()], &GState::default(), false, false).unwrap();
            assert_eq!(reader.warnings.as_slice(), warnings, "{scale} {strokes}");
        }
    }

    /// Effects on single paths stop where they would take or make more points than an import may. The paths then keep their
    /// geometry, with a warning.
    #[test]
    fn effects_on_single_paths_of_compound_paths_stay_within_the_points_of_an_import() {
        let (inner, direct) = nested_compound_with_effect();
        for (points, places, warnings) in [(4, [50.0, 0.0], &[][..]), (3, [0.0, 0.0], &[PATH_EFFECTS_LEFT_OUT][..])] {
            let mut reader = Reader::new(&[]);
            reader.reshaped_points = points;
            let (outer, _) = reader.end_compound(vec![inner.clone(), direct.clone()], &GState::default(), false, false).unwrap();
            assert_eq!(effects_and_places(&outer.unwrap()), (0, places.map(|x| (0, x)).to_vec()));
            assert_eq!(reader.reshaped_points, 0);
            assert_eq!(reader.warnings.as_slice(), warnings);
        }
        // Each effect of a path counts.
        let mut twice = inner;
        let effect = twice.appearance.effects[0].clone();
        twice.appearance.effects.push(effect);
        for (points, place, warned) in [(8, 100.0, false), (7, 50.0, true)] {
            let mut reader = Reader::new(&[]);
            reader.reshaped_points = points;
            let (outer, _) = reader.end_compound(vec![twice.clone(), direct.clone()], &GState::default(), false, false).unwrap();
            assert_eq!(effects_and_places(&outer.unwrap()), (0, vec![(0, place), (0, 0.0)]));
            assert_eq!(reader.warnings.len(), usize::from(warned), "{:?}", reader.warnings);
        }
    }

    /// An effect that can't be applied in full, here one of a plug-in that isn't installed, is left out alone. It counts as
    /// many points, so the effects of later paths stop once those run out.
    #[test]
    fn an_effect_on_a_single_path_that_cannot_be_applied_leaves_those_of_other_paths() {
        let (inner, direct) = nested_compound_with_effect();
        let mut missing = inner.clone();
        missing.appearance.effects[0].id = "plugin.not-installed".into();
        for (more, place) in [(4, 50.0), (3, 0.0)] {
            let mut reader = Reader::new(&[]);
            reader.reshaped_points = INCOMPLETE_EFFECT_POINTS + more;
            for (first, place) in [(&missing, 0.0), (&inner, place)] {
                let (outer, _) = reader.end_compound(vec![first.clone(), direct.clone()], &GState::default(), false, false).unwrap();
                assert_eq!(effects_and_places(&outer.unwrap()), (0, vec![(0, place), (0, 0.0)]), "{more}");
                assert_eq!(reader.warnings, [PATH_EFFECTS_LEFT_OUT], "{more}");
            }
        }
    }

    /// The effects listed after one that can't be applied in full still reshape the path, until the points run out.
    #[test]
    fn an_effect_on_a_single_path_that_cannot_be_applied_leaves_those_after_it() {
        let (inner, direct) = nested_compound_with_effect();
        let moving = inner.appearance.effects[0].clone();
        let mut missing = moving.clone();
        missing.id = "plugin.not-installed".into();
        let first = [missing.clone(), moving.clone()];
        let between = [moving.clone(), missing, moving];
        for (effects, more, place) in [(&first[..], 4, 50.0), (&first[..], 3, 0.0), (&between[..], 8, 100.0), (&between[..], 7, 50.0)] {
            let mut styled = inner.clone();
            styled.appearance.effects = effects.to_vec();
            let mut reader = Reader::new(&[]);
            reader.reshaped_points = INCOMPLETE_EFFECT_POINTS + more;
            let (outer, _) = reader.end_compound(vec![styled, direct.clone()], &GState::default(), false, false).unwrap();
            assert_eq!(effects_and_places(&outer.unwrap()), (0, vec![(0, place), (0, 0.0)]), "{} {more}", effects.len());
            assert_eq!(reader.reshaped_points, 0);
            assert_eq!(reader.warnings, [PATH_EFFECTS_LEFT_OUT]);
        }
    }

    #[test]
    fn a_nested_compound_warns_when_its_effect_reshapes_multiple_paths_separately() {
        for (several, beside, scale, warned) in [(true, true, 50, true), (true, false, 50, false), (false, true, 50, false), (true, true, 100, false)]
        {
            let (mut inner, direct) = nested_compound_with_effect();
            inner.appearance.effects[0].params = serde_json::json!({"scaleH": scale, "moveH": 50});
            if several {
                let mut second = direct.clone();
                second.id = NodeId(904);
                inner.children_mut().unwrap().push(Arc::new(second));
            }
            let kids: Vec<_> = std::iter::once(inner).chain(beside.then_some(direct)).collect();
            let mut reader = Reader::new(&[]);
            for _ in 0..2 {
                let _ = reader.end_compound(kids.clone(), &GState::default(), false, false).unwrap();
            }
            let expected: &[&str] = if warned { &[NESTED_PATHS_RESHAPED_APART] } else { &[] };
            assert_eq!(reader.warnings.as_slice(), expected);
        }
    }

    #[test]
    fn fills_read_apart_keep_a_nested_compound_effect_once() {
        let (mut inner, mut direct) = nested_compound_with_effect();
        if let NodeKind::Path { clipping, .. } = &mut Arc::make_mut(&mut inner.children_mut().unwrap()[0]).kind {
            *clipping = true;
        }
        if let NodeKind::Path { clipping, .. } = &mut direct.kind {
            *clipping = true;
        }
        let appearance = inner.appearance.clone();
        let effects = &appearance.effects;
        let mut reader = Reader::new(&[]);
        let gs = GState::default();
        let mut unpainted = direct.clone();
        unpainted.appearance.items.clear();

        let (_, fill) = reader.end_compound(vec![inner.clone(), unpainted], &gs, true, false).unwrap();
        let fill = fill.unwrap();
        assert_eq!(&fill.appearance.effects, effects);
        let children = fill.children().unwrap();
        assert_eq!(children.len(), 1);
        assert!(children[0].appearance.effects.is_empty());

        let (_, fill) = reader.end_compound(vec![inner, direct], &gs, true, false).unwrap();
        let fill = fill.unwrap();
        assert_eq!(effects_and_places(&fill), (0, vec![(0, 50.0), (0, 0.0)]));
        assert_eq!(drawn_at(&fill, [20.0, 60.0, 100.0]), [true, true, false]);
    }

    /// Several clipping paths joined into one keep an effect that all of them have on it, and one that some of them have in
    /// those paths' geometry.
    #[test]
    fn a_clip_union_applies_the_effects_of_paths_from_different_sources() {
        let (mut inner, mut direct) = nested_compound_with_effect();
        inner.appearance.items.clear();
        direct.appearance.items.clear();
        let appearance = inner.appearance.clone();
        let effects = &appearance.effects;
        let mut reader = Reader::new(&[]);
        let mut shifted = direct.clone();
        shifted.appearance.effects.clone_from(effects);

        let (nodes, clipping) = reader.clip_union(vec![inner.clone(), shifted], &[0, 1]).unwrap();
        assert!(clipping);
        assert_eq!(nodes.len(), 1);
        assert_eq!(&nodes[0].appearance.effects, effects);
        assert_eq!(effects_and_places(&nodes[0]), (1, vec![(0, 0.0), (0, 0.0)]));

        let (nodes, clipping) = reader.clip_union(vec![inner, direct], &[0, 1]).unwrap();
        assert!(clipping);
        assert_eq!(nodes.len(), 1);
        assert_eq!(effects_and_places(&nodes[0]), (0, vec![(0, 50.0), (0, 0.0)]));
    }

    /// Several clipping paths joined into one are isolated when all of them are.
    #[test]
    fn a_clip_union_is_isolated_when_all_its_paths_are() {
        let (_, path) = nested_compound_with_effect();
        for (isolated, expected) in [([true, true], true), ([true, false], false), ([false, false], false)] {
            let kids = isolated.map(|isolate| {
                let mut n = path.clone();
                n.isolate = isolate;
                n
            });
            let (nodes, clipping) = Reader::new(&[]).clip_union(kids.to_vec(), &[0, 1]).unwrap();
            assert_eq!((nodes[0].isolate, clipping), (expected, true), "{isolated:?}");
        }
    }

    #[test]
    fn a_path_keeps_its_effect_through_three_compound_levels() {
        let (inner, direct) = nested_compound_with_effect();
        let mut reader = Reader::new(&[]);
        let gs = GState::default();

        let (middle, _) = reader.end_compound(vec![inner, direct], &gs, false, false).unwrap();
        let middle = middle.unwrap();
        let moved_once = (0, vec![(0, 50.0), (0, 0.0)]);
        assert_eq!(effects_and_places(&middle), moved_once);

        let (outer, _) = reader.end_compound(vec![middle], &gs, false, false).unwrap();
        assert_eq!(effects_and_places(&outer.unwrap()), moved_once);
    }

    #[test]
    fn a_flattened_path_keeps_its_own_effect_before_any_inherited_effect() {
        let (mut inner, mut direct) = nested_compound_with_effect();
        let inherited = inner.appearance.effects[0].clone();
        let own = Effect { params: serde_json::json!({"moveH": 25}), ..inherited.clone() };
        Arc::make_mut(&mut inner.children_mut().unwrap()[0]).appearance.effects.push(own);
        let mut reader = Reader::new(&[]);
        let gs = GState::default();

        let (outer, _) = reader.end_compound(vec![inner.clone()], &gs, false, false).unwrap();
        let outer = outer.unwrap();
        assert_eq!(outer.appearance.effects, [inherited]);
        assert_eq!(effects_and_places(&outer), (1, vec![(0, 25.0)]));
        assert_eq!(drawn_at(&outer, [20.0, 60.0, 100.0]), [false, false, true]);

        inner.appearance.items.clear();
        direct.appearance.items.clear();
        let (nodes, clipping) = reader.clip_union(vec![inner, direct], &[0, 1]).unwrap();
        assert!(clipping);
        let [outer] = nodes.as_slice() else { panic!("expected one compound clip") };
        assert_eq!(effects_and_places(outer), (0, vec![(0, 75.0), (0, 0.0)]));
    }

    #[test]
    fn paths_flattened_from_one_compound_share_their_updated_appearance() {
        let (mut inner, direct) = nested_compound_with_effect();
        let children = inner.children_mut().unwrap();
        let mut second = children[0].as_ref().clone();
        second.id = direct.id;
        children.push(Arc::new(second));
        let effects = inner.appearance.effects.clone();

        let (outer, _) = Reader::new(&[]).end_compound(vec![inner], &GState::default(), false, false).unwrap();
        let outer = outer.unwrap();
        assert_eq!(outer.appearance.effects, effects);
        let children = outer.children().unwrap();
        assert_eq!(children.len(), 2);
        assert!(children[0].appearance.effects.is_empty());
        assert!(Shared::ptr_eq(&children[0].appearance, &children[1].appearance));
    }

    /// A path right in a compound path has none of the effects that the compound path takes from it, so each is applied
    /// once. One that the compound path doesn't have is in the path's geometry, and so is one before those it has.
    #[test]
    fn a_path_and_its_compound_path_do_not_both_have_an_effect() {
        // The members, the compound path's own effects, the left edge of each path, and where the fill is drawn.
        type Case<'a> = (Vec<Node>, &'a [Effect], &'a [f64], [bool; 3]);
        let (inner, plain) = nested_compound_with_effect();
        let shared = inner.appearance.effects[0].clone();
        let own = Effect { params: serde_json::json!({"moveH": 25}), ..shared.clone() };
        let with = |effects: &[Effect]| {
            let mut n = plain.clone();
            n.appearance.effects = effects.to_vec();
            n
        };
        let mut other = plain.clone();
        other.id = NodeId(904);
        let mut last = with(std::slice::from_ref(&shared));
        last.id = NodeId(905);
        let both = [own.clone(), shared.clone()];
        let shared = std::slice::from_ref(&shared);
        let cases: [Case<'_>; 5] = [
            (vec![with(shared)], shared, &[0.0], [false, true, false]),
            (vec![with(shared), other.clone()], &[], &[50.0, 0.0], [true, true, false]),
            // The effect of the last path doesn't reshape the first one.
            (vec![other, with(shared)], &[], &[0.0, 50.0], [true, true, false]),
            (vec![with(&both), last.clone()], shared, &[25.0, 0.0], [false, true, true]),
            (vec![with(shared), last], shared, &[0.0, 0.0], [false, true, false]),
        ];
        for (kids, outer_effects, places, drawn) in cases {
            let (outer, _) = Reader::new(&[]).end_compound(kids, &GState::default(), false, false).unwrap();
            let outer = outer.unwrap();
            assert_eq!(outer.appearance.effects.as_slice(), outer_effects);
            assert_eq!(effects_and_places(&outer), (outer_effects.len(), places.iter().map(|x| (0, *x)).collect()));
            assert_eq!(drawn_at(&outer, [20.0, 60.0, 100.0]), drawn);
        }
    }

    /// Type that clips with a compound path in its compound path leaves that one its effects and its perspective plane, as
    /// where no type clips: the paths clip to the same area.
    #[test]
    fn a_nested_compound_that_clips_with_type_keeps_its_effects_and_plane() {
        let (mut inner, _) = nested_compound_with_effect();
        inner.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("ground", 10.0)));
        for path in inner.children_mut().unwrap() {
            Arc::make_mut(path).set_clipping_path(true);
        }
        let gs = GState::default();
        let bounds = |n: &Node| kurbo::Shape::bounding_box(&vectorcraft_effects::clip_outline(n).expect("a clip area").0);
        let plane = |n: &Node| n.children().unwrap()[0].extras().perspective.as_ref().map(|at| (at.plane.clone(), at.depth));
        let (without, _) = Reader::new(&[]).end_compound(vec![inner.clone()], &gs, true, false).unwrap();
        let without = without.unwrap();
        assert!(bounds(&without).x0 > 45.0, "moved: {:?}", bounds(&without));

        let mut reader = Reader::new(&[]);
        let kids = vec![mask_type(1), inner];
        let shape = reader.type_shape(&kids, &[0], false);
        assert!(matches!(shape, Some(TypeShape::Beside | TypeShape::Cut)), "{shape:?}");
        let (group, _) = reader.made_compound(kids, &[0], &gs, shape, false).unwrap();
        let group = group.unwrap();
        let [text, paths] = group.children().unwrap().as_slice() else { panic!("{group:?}") };
        assert!(is_type(text) && matches!(paths.kind, NodeKind::Compound { .. }), "{group:?}");
        assert_eq!(bounds(paths), bounds(&without));
        for n in [paths.as_ref(), &without] {
            assert_eq!(plane(n), Some(("ground".to_owned(), 10.0)));
        }
        // The fill that it paints is moved once too.
        let paint = reader.type_paints.get(&group.id).expect("the fill");
        let [fill] = paint.under.as_slice() else { panic!("{paint:?}") };
        assert_eq!((fill.appearance.effects.len(), fill.children().unwrap()[0].appearance.effects.len()), (1, 0));
    }

    /// Type doesn't clip with paths that an effect reshapes where parts of their area would take their place: subpaths that
    /// each clip on their own, and the areas of paths that wind both ways.
    #[test]
    fn type_does_not_clip_with_parts_of_paths_that_an_effect_reshapes() {
        let (nested, _) = nested_compound_with_effect();
        let path = |id, points: [(f64, f64); 4]| {
            let points = points.map(craft_geom::Point::from);
            Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default()))
        };
        let compound = |paths: [Arc<Node>; 2]| {
            let mut n = nested.clone();
            *n.children_mut().unwrap() = paths.to_vec();
            n
        };
        // Counterclockwise on screen, with the letters, and clockwise.
        let with = |id| path(id, [(5.0, 0.0), (15.0, 0.0), (15.0, -10.0), (5.0, -10.0)]);
        let against = path(912, [(0.0, -10.0), (10.0, -10.0), (10.0, 0.0), (0.0, 0.0)]);
        let eight = path(913, [(0.0, 20.0), (20.0, 26.0), (20.0, 20.0), (0.0, 26.0)]);
        // A fill read apart doesn't clip, so its effect doesn't matter.
        let mut fill = nested.clone();
        fill.id = NodeId(914);
        for (paths, both_ways) in [([with(911), eight], false), ([with(911), against], true)] {
            let mut paths = compound(paths);
            let mut reader = Reader::new(&[]);
            reader.clip_fills.insert(fill.id);
            let shape = reader.type_shape(&[mask_type(1), paths.clone()], &[0], false);
            assert!(shape.is_none(), "{shape:?}");
            paths.appearance.effects.clear();
            let shape = reader.type_shape(&[mask_type(1), fill.clone(), paths], &[0], false);
            let in_parts = if both_ways { matches!(shape, Some(TypeShape::Wound { .. })) } else { matches!(shape, Some(TypeShape::United)) };
            assert!(in_parts, "{shape:?}");
        }
    }

    /// A clipping group of one path in a compound path gives the path the effect that reshapes the group. One with more
    /// objects stays whole, with a warning, as each would have the effect around its own center. An effect that only moves
    /// them goes to each.
    #[test]
    fn an_effect_on_a_clipping_group_in_a_compound_path_reshapes_its_objects_together() {
        let (inner, plain) = nested_compound_with_effect();
        let mut path = plain.clone();
        path.set_clipping_path(true);
        let mut fill = plain;
        fill.id = NodeId(921);
        let group = |children: Vec<Node>| {
            let children = children.into_iter().map(Arc::new).collect();
            let mut n = Node::new(NodeId(920), NodeKind::Group { children, clip: true });
            n.appearance = Appearance { effects: inner.appearance.effects.clone(), ..Appearance::default() }.into();
            n
        };
        let mut reader = Reader::new(&[]);
        let (kids, clips) = reader.with_grouped_clips(vec![group(vec![path.clone()])], vec![]);
        let [taken] = kids.as_slice() else { panic!("{kids:?}") };
        assert!(is_path(taken) && clips.is_empty() && reader.warnings.is_empty(), "{kids:?} {clips:?} {:?}", reader.warnings);
        assert_eq!(taken.appearance.effects, inner.appearance.effects);

        reader.clip_fills.insert(fill.id);
        let moved = group(vec![path, fill]);
        let mut scaled = moved.clone();
        scaled.appearance.effects[0].params = serde_json::json!({"scaleH": 50});
        let before = reader.nodes;
        let (kids, _) = reader.with_grouped_clips(vec![moved.clone()], vec![]);
        let effects: Vec<_> = kids.iter().map(|n| n.appearance.effects.as_slice()).collect();
        assert_eq!(effects, [inner.appearance.effects.as_slice(); 2]);
        assert_eq!((reader.nodes - before, reader.warnings.len()), (2, 0));
        // Two copies of the effect are past the limit of objects.
        let mut full = Reader::new(&[]);
        full.clip_fills.insert(NodeId(921));
        full.nodes = MAX_NODES - 1;
        assert_eq!(full.with_grouped_clips(vec![moved], vec![]).0.len(), 1);
        assert_eq!((full.nodes, full.warnings.as_slice()), (MAX_NODES - 1, [GROUP_EFFECTS_NOT_COPIED.to_string()].as_slice()));
        let (kids, _) = reader.with_grouped_clips(vec![scaled], vec![]);
        assert!(matches!(kids.as_slice(), [n] if matches!(n.kind, NodeKind::Group { clip: true, .. })), "{kids:?}");
        assert_eq!(reader.warnings, [GROUP_NOT_CLIPPED]);
    }

    /// A clipping group of one path in a compound path, or a plain group that holds it, stays whole where a part of it wasn't
    /// read. So does the group that stands for the type of a drawn look.
    #[test]
    fn a_group_in_a_compound_path_stays_whole_with_unread_parts_or_as_a_look_slot() {
        let (_, mut path) = nested_compound_with_effect();
        path.set_clipping_path(true);
        let clip = Node::new(NodeId(920), NodeKind::Group { children: vec![Arc::new(path)], clip: true });
        let plain = Node::group(NodeId(922), vec![Arc::new(clip.clone())]);
        let mut slot = plain.clone();
        slot.name = Some(super::super::document::LOOK_SLOT.into());
        let cases = [(&clip, None, true), (&clip, Some(903), false), (&plain, None, true), (&plain, Some(922), false), (&slot, None, false)];
        for (i, (group, unread, taken)) in cases.into_iter().enumerate() {
            let mut reader = Reader::new(&[]);
            if let Some(id) = unread {
                reader.unread.push(NodeId(id), vec!["part".into()]);
            }
            let (kids, _) = reader.with_grouped_clips(vec![group.clone()], vec![]);
            assert_eq!(kids.iter().map(is_path).collect::<Vec<_>>(), [taken], "case {i}");
        }
    }

    /// The effects of a group count once for each member that gets them, so many of both stay within the limit of objects.
    /// Members that look alike share them.
    #[test]
    fn the_effects_of_a_group_of_many_paths_count_toward_the_objects_read() {
        let (inner, _) = nested_compound_with_effect();
        let (members, effects) = (1000, 200);
        let part = |id| Arc::new(Node::path(NodeId(id), PathData::default(), Default::default()));
        let clip_group = Node::new(NodeId(5000), NodeKind::Group { children: vec![part(5001)], clip: true });
        let children = std::iter::once(Arc::new(clip_group)).chain((1..members).map(part)).collect();
        let mut group = Node::new(NodeId(5002), NodeKind::Group { children, clip: false });
        group.appearance.effects = vec![inner.appearance.effects[0].clone(); effects];
        let copies = members as usize * effects;
        for (read, fits) in [(MAX_NODES - copies, true), (MAX_NODES - copies + 1, false)] {
            let mut reader = Reader::new(&[]);
            reader.nodes = read;
            let (kids, _) = reader.with_grouped_clips(vec![group.clone()], vec![]);
            assert_eq!((kids.len(), reader.warnings.is_empty()), if fits { (1000, true) } else { (1, false) });
            assert_eq!(reader.nodes, if fits { MAX_NODES } else { read });
            if fits {
                assert_eq!(kids[999].appearance.effects.len(), effects);
                assert!(kids.windows(2).all(|two| Shared::ptr_eq(&two[0].appearance, &two[1].appearance)));
            }
        }
    }

    /// The path of a clipping group in non-native art is known as such art itself once it leaves the groups. A clipping group
    /// beside that art isn't part of it.
    #[test]
    fn a_path_of_a_clipping_group_stays_known_as_non_native_art() {
        let part = |id| Arc::new(Node::path(NodeId(id), PathData::default(), Default::default()));
        let clip_group = |id, path| Node::new(NodeId(id), NodeKind::Group { children: vec![part(path)], clip: true });
        let art = Node::group(NodeId(10), vec![Arc::new(clip_group(11, 12)), part(13)]);
        let mut reader = Reader::new(&[]);
        reader.foreign_groups.insert(art.id, Foreign::Members(None));
        let (kids, _) = reader.with_grouped_clips(vec![art, clip_group(14, 15)], vec![]);
        let known = |n: &Node| matches!(reader.foreign_groups.get(&n.id), Some(Foreign::Whole(None)));
        assert_eq!(kids.iter().map(|n| (n.id.0, known(n))).collect::<Vec<_>>(), [(12, true), (13, true), (15, false)]);
    }

    #[test]
    fn drawn_parts_stay_known_when_their_groups_are_taken_apart() {
        let path = |id| Arc::new(Node::path(NodeId(id), PathData::default(), Default::default()));
        let clip = Node::new(NodeId(2), NodeKind::Group { children: vec![path(3)], clip: true });
        let group = Node::group(NodeId(1), vec![Arc::new(clip), path(4)]);
        let mut reader = Reader::new(&[]);
        reader.drawn_parts.insert(group.id);
        let (mut kids, mut clips) = (vec![group], vec![]);
        assert!(!reader.take_compound_members(&Kind::Compound, &mut kids, &mut clips));
        assert_eq!(kids.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(3), NodeId(4)]);
        assert_eq!(reader.drawn_parts, HashSet::from([NodeId(3), NodeId(4)]));

        for masked in [false, true] {
            let mut reader = Reader::new(&[]);
            let mut mixed = Node::group(NodeId(5), vec![path(6), Arc::new(mask_type(7))]);
            if masked {
                mixed.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::clone(&path(8)), true)));
            }
            reader.drawn_parts.insert(mixed.id);
            let (paths, _) = reader.beside_paths(vec![mixed], false).unwrap();
            assert_eq!(paths.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(6)]);
            assert!(reader.drawn_parts.contains(&NodeId(6)));
        }
    }

    #[test]
    fn mask_ranges_follow_the_members_of_a_replaced_clipping_group() {
        let part = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let group = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(part(3)), Arc::new(part(4))], clip: true });
        let mut reader = Reader::new(&[]);
        reader.clip_fills.insert(NodeId(4));
        let mask = OpacityMask::new(part(9), true);
        reader.masked_parts.insert(group.id, vec![(1, mask.clone())]);
        reader.masked_parts.insert(NodeId(5), vec![(1, mask.clone()), (2, mask)]);

        let (kids, _) = reader.with_grouped_clips(vec![part(1), group, part(5)], vec![]);
        assert_eq!(kids.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1), NodeId(3), NodeId(4), NodeId(5)]);
        assert!(!reader.masked_parts.contains_key(&NodeId(2)));
        assert_eq!(reader.masked_parts[&NodeId(4)].iter().map(|(count, _)| *count).collect::<Vec<_>>(), [2]);
        assert_eq!(reader.masked_parts[&NodeId(5)].iter().map(|(count, _)| *count).collect::<Vec<_>>(), [1, 3]);
    }

    /// Point type that paints nothing.
    fn mask_type(id: u64) -> Node {
        let mut n = Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default()))));
        clear_paint(&mut n);
        n
    }

    fn nested_compound_with_effect() -> (Node, Node) {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
        let member = Node::path(NodeId(901), path.clone(), Default::default());
        let mut inner = Node::new(NodeId(902), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        inner.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true };
        inner.appearance.effects.push(effect);
        let mut direct = Node::path(NodeId(903), path, Default::default());
        direct.appearance.set_fill(Paint::solid(vectorcraft_color::Color::WHITE));
        (inner, direct)
    }

    /// Plain groups that hold nothing leave a compound path the shadow of the group that holds all its paths.
    #[test]
    fn empty_groups_leave_a_compound_path_the_shadow_of_its_paths_group() {
        let (shifted, path) = nested_compound_with_effect();
        let mut shaded = group_of(904, vec![path], false);
        shaded.appearance.effects = shifted.appearance.effects.clone();
        shaded.appearance.effects[0].id = "stylize.dropShadow".into();
        let empty = || group_of(912, vec![group_of(913, vec![], false)], false);
        for (what, kids) in [
            ("after it", vec![shaded.clone(), empty()]),
            ("before it", vec![empty(), shaded.clone()]),
            ("in a group", vec![group_of(914, vec![shaded, empty()], false)]),
        ] {
            let mut reader = Reader::new(&[]);
            let (outer, _) = reader.end_compound(kids, &GState::default(), false, false).unwrap();
            assert_eq!(outer.expect("the compound path").appearance.effects.len(), 1, "{what}");
            assert!(reader.warnings.is_empty(), "{what}: {:?}", reader.warnings);
        }
    }

    /// The effects of a group that go to a compound clipping path and to its fill, read apart from it, count toward the
    /// objects read. Past the limit both stay without them, with a warning.
    #[test]
    fn a_groups_effects_on_a_compound_clipping_path_count_toward_the_objects_read() {
        let (shifted, mut filled) = nested_compound_with_effect();
        filled.set_clipping_path(true);
        let mut unpainted = filled.clone();
        unpainted.id = NodeId(905);
        clear_paint(&mut unpainted);
        let read = |effects: &[Effect], nodes: usize| {
            let mut group = group_of(904, vec![filled.clone(), unpainted.clone()], false);
            group.appearance.effects = effects.to_vec();
            let mut reader = Reader::new(&[]);
            reader.nodes = nodes;
            let (outer, fill) = reader.end_compound(vec![group], &GState::default(), true, false).unwrap();
            let copies = [outer.expect("the clipping path"), fill.expect("its fill")].map(|n| n.appearance.effects.len());
            (copies, reader.nodes, reader.warnings)
        };
        let (_, plain, _) = read(&[], 0);
        let effects = &shifted.appearance.effects;
        assert_eq!(read(effects, 0), ([1, 1], plain + 2, vec![]));
        assert_eq!(read(effects, MAX_NODES - plain - 2), ([1, 1], MAX_NODES, vec![]));
        // With room for one of the two, neither has the effect, so the fill stays on its path.
        for left in [0, 1] {
            assert_eq!(read(effects, MAX_NODES - plain - left), ([0, 0], MAX_NODES - left, vec![PATH_EFFECTS_LEFT_OUT.to_string()]));
        }
    }

    /// The fill that a path of a clip stack has itself is under the fills read apart from it.
    #[test]
    fn a_joined_clip_stack_keeps_a_paths_own_fill_under_those_read_apart() {
        let filled = |id, [x0, x1]: [f64; 2], clipping| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, x1, 40.0));
            let mut n = Node::path(NodeId(id), shape, Default::default());
            n.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
            n.set_clipping_path(clipping);
            n
        };
        let inner = group_of(904, vec![filled(902, [20.0, 60.0], true), filled(905, [25.0, 30.0], false)], true);
        let mut group = group_of(903, vec![filled(901, [0.0, 40.0], true), inner], true);
        let mut reader = Reader::new(&[]);
        reader.clip_fills.insert(NodeId(905));
        reader.clip_stacks.insert(group.id);
        assert!(reader.join_clip_stacks(&mut group));
        let children = group.children().unwrap();
        let sides: Vec<_> = children.iter().map(|n| n.path_data().unwrap().bounds().unwrap()).map(|b| (b.x0.round(), b.x1.round())).collect();
        assert_eq!(sides, [(20.0, 40.0), (0.0, 40.0), (20.0, 40.0), (25.0, 30.0)]);
        assert_eq!(children.last().map(|n| n.id), Some(NodeId(905)));
    }

    /// The Crop Marks of linked frames that type used as a mask paints stay with the copy of its strokes, and the story
    /// flows through its frames all the same: the first and the last object are frames.
    #[test]
    fn a_linked_storys_strokes_keep_the_crop_marks_of_its_frames() {
        let frame = |id| {
            let mut text = TextObject::point(Point::ORIGIN, "Hi", Default::default());
            text.cached_bounds = Some(Rect::new(0.0, -10.0, 20.0, 0.0));
            let mut n = Node::new(NodeId(id), NodeKind::Text(Box::new(text)));
            n.appearance.effects.push(Effect { id: vectorcraft_doc::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true });
            n
        };
        let copy = story_part(&group_of(20, vec![frame(21), frame(22)], false), |frame| frame.clip_paint().stroke);
        let kept: Vec<_> = copy.children().unwrap().iter().map(|n| (is_type(n), n.appearance.effects.len())).collect();
        assert_eq!(kept, [(true, 0), (false, 1), (false, 1), (true, 0)]);
    }

    /// What a compound path in an opacity mask's art loses stays with the mask, which can be disabled.
    #[test]
    fn notes_on_compound_paths_in_an_opacity_mask_wait_for_it() {
        let (shifted, path) = nested_compound_with_effect();
        let other = |id| Node { id: NodeId(id), ..path.clone() };
        let group = |kids: Vec<Node>, id: &str, params: serde_json::Value| {
            let mut group = group_of(904, kids, false);
            group.appearance.effects = shifted.appearance.effects.clone();
            (group.appearance.effects[0].id, group.appearance.effects[0].params) = (id.into(), params);
            group
        };
        let shaded = group(vec![path.clone()], "stylize.dropShadow", serde_json::json!({}));
        let turned = group(vec![path.clone(), other(907)], "distort.transform", serde_json::json!({"rotate": 90}));
        let mut stroked = other(909);
        stroked.appearance.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        let stack = group_of(910, vec![stroked, group_of(911, vec![other(912)], true)], true);
        for (kids, points, note) in [
            (vec![shaded, other(905)], usize::MAX, PATH_EFFECTS_LEFT_OUT),
            (vec![shifted.clone(), other(905)], 0, PATH_EFFECTS_LEFT_OUT),
            (vec![turned, other(905)], usize::MAX, NESTED_PATHS_RESHAPED_APART),
            (vec![stack], usize::MAX, GROUP_CLIPS_NOT_JOINED),
        ] {
            let mut reader = Reader::new(&[]);
            reader.open(Kind::Mask, true).unwrap();
            reader.reshaped_points = points;
            reader.clip_stacks.insert(NodeId(910));
            let mut kids = kids;
            for k in &mut kids {
                reader.join_clip_stacks(k);
            }
            if note != GROUP_CLIPS_NOT_JOINED {
                assert!(reader.end_compound(kids, &GState::default(), false, false).unwrap().0.is_some(), "{note}");
            }
            assert_eq!(reader.warnings, Vec::<String>::new(), "{note}");
            assert_eq!(reader.frames.last().unwrap().notes, [note]);
        }
    }

    #[test]
    fn overflowing_clips_with_geometry_effects_keep_the_depth_error() {
        let mut reader = Reader::new(&[]);
        let plain = Node::path(NodeId(1), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0)), Default::default());
        let mut shifted = plain.clone();
        shifted.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 50}),
            visible: true,
        });
        let compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(shifted.clone())], rule: FillRule::NonZero });
        let clips: Vec<_> = (0..vectorcraft_doc::MAX_DEPTH).collect();
        let (combined, clipping) = reader.clip_first(vec![plain.clone(); clips.len()], &clips, false, 2).unwrap();
        assert!(clipping);
        assert_eq!(combined.len(), 1);
        for styled in [shifted, compound] {
            let mut kids = vec![plain.clone(); clips.len()];
            kids[1] = styled;
            let error = reader.clip_first(kids, &clips, false, 2).unwrap_err();
            assert_eq!(error, "its clipping masks are nested too deeply");
        }
    }

    /// A compound path takes the paint of its last painted path that isn't a copy on `%_` lines. One
    /// on such lines itself takes its last painted path's, and so does one with copies only.
    #[test]
    fn a_compound_path_takes_no_paint_from_a_copy_on_comment_lines() {
        let mut reader = Reader::new(&[]);
        let path = |id: u64, color: vectorcraft_color::Color| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0)), Default::default());
            n.appearance.set_fill(Paint::solid(color));
            n
        };
        let (first, last) = (path(901, vectorcraft_color::Color::WHITE), path(902, vectorcraft_color::Color::BLACK));
        for (what, copies, hidden, from) in [
            ("no copy", vec![], false, &last),
            ("the last path a copy", vec![902], false, &first),
            ("copies only", vec![901, 902], false, &last),
            ("on such lines itself, its first path read with its style", vec![902], true, &last),
        ] {
            reader.hidden_ids = copies.into_iter().map(NodeId).collect();
            let n = reader.compound(vec![first.clone(), last.clone()], &GState::default(), hidden).expect("a compound path");
            assert_eq!(n.appearance.items, from.appearance.items, "{what}");
        }
    }

    #[test]
    fn overflowing_clip_recovery_requires_plain_clipping_geometry() {
        let plain = Node::path(NodeId(1), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        let mut other = plain.clone();
        other.id = NodeId(2);
        let compound = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(other.clone())], rule: FillRule::NonZero });
        let mut painted = other.clone();
        painted.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
        let mut guide = other.clone();
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let group = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(other.clone())], clip: false });
        let invalid_compound = Node::new(NodeId(5), NodeKind::Compound { children: vec![Arc::new(group.clone())], rule: FillRule::NonZero });
        for (label, candidate, split_fill, fits) in [
            ("plain", other.clone(), false, true),
            ("compound", compound, false, true),
            ("painted", painted, false, false),
            ("guide", guide, false, false),
            ("group", group, false, false),
            ("compound group member", invalid_compound, false, false),
            ("separate fill", other, true, false),
        ] {
            let mut reader = Reader::new(&[]);
            let mut art = plain.clone();
            art.id = NodeId(99);
            if split_fill {
                reader.clip_fills.insert(art.id);
            }
            let result = reader.clip_first(vec![plain.clone(), candidate, art], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 1);
            if fits {
                let (children, clipping) = result.unwrap();
                assert!(clipping, "{label}");
                let [clip, art] = children.as_slice() else { panic!("{label}: expected a clip and artwork") };
                assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }), "{label}");
                assert_eq!(art.id, NodeId(99), "{label}");
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply", "{label}");
            }
            assert_eq!(reader.warnings.iter().any(|w| w.contains("read as one clipping path")), fits, "{label}");
        }
    }

    /// A clipping path's fill read apart has the state the path has of its own.
    #[test]
    fn a_fill_read_apart_keeps_its_clipping_paths_own_state() {
        // GUARDS: the fill of a clipping path hidden for itself showed in a hidden object's look.
        for own in [None, Some(true), Some(false)] {
            let mut reader = Reader::new(&[]);
            let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut path = Node::path(reader.doc.alloc_id(), rect, Default::default());
            path.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
            if let Some(own) = own {
                reader.own_states.insert(path.id, own);
            }
            let fill = reader.fill_apart(&mut path).unwrap().unwrap();
            assert_ne!(fill.id, path.id);
            assert_eq!(reader.own_states.get(&fill.id).copied(), own);
        }
    }

    /// Clipping paths that share a fill in one color mode need that mode only when they are read as one:
    /// those with an unsupported shape among them don't, as they are read another way or refused.
    #[test]
    fn clips_that_are_not_read_as_one_need_no_color_mode() {
        let path = |id, color| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            n.appearance.set_fill(Paint::solid(color));
            n
        };
        for (what, unsupported) in [("plain paths", false), ("a guide among them", true)] {
            let mut last = path(2, vectorcraft_color::Color::BLACK);
            if let NodeKind::Path { guide, .. } = &mut last.kind {
                *guide = unsupported;
            }
            let mut reader = Reader::new(&[]);
            let read = reader.clip_intersection(vec![(0, path(1, UNSET_BLACK)), (1, last)], vec![]);
            assert_eq!(read.is_some(), !unsupported, "{what}");
            assert_eq!(reader.clips_shared.has(ColorMode::Rgb), !unsupported, "{what}");
            assert!(!reader.clips_shared.has(ColorMode::Cmyk), "{what}");
        }
    }

    #[test]
    fn overflowing_clips_sharing_one_fill_keep_it_over_their_common_area() {
        let rect = |id, x0: f64| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, 10.0, 10.0)), Default::default());
            n.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
            n
        };
        let art = Node::path(NodeId(99), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        let mut reader = Reader::new(&[]);
        let (children, clipping) = reader
            .clip_first(vec![rect(1, 0.0), rect(2, 4.0), rect(3, 2.0), art.clone()], &[0, 1, 2], false, vectorcraft_doc::MAX_DEPTH - 2)
            .unwrap();
        assert!(clipping);
        let [first, group] = children.as_slice() else { panic!("expected the first clip and a clip group") };
        // The first path still clips and paints its whole fill, as all the nested fills did together.
        assert!(matches!(first.kind, NodeKind::Path { clipping: true, .. }));
        assert_eq!(first.appearance, rect(1, 0.0).appearance);
        let NodeKind::Group { children: inner, clip: true } = &group.kind else { panic!("expected a clip group") };
        let [common, kept] = inner.as_slice() else { panic!("expected the common clip and the art") };
        assert!(common.appearance.items.is_empty(), "the common area doesn't paint again");
        let (outer, area) = (first.visual_bounds().unwrap(), common.visual_bounds().unwrap());
        assert!(area.width() < outer.width() && area.min_x() >= outer.min_x() && area.max_x() <= outer.max_x(), "{area:?} in {outer:?}");
        assert_eq!(kept.id, art.id);
        assert!(reader.warnings.iter().any(|w| w.contains("read as one clipping path")));

        // Fills that differ, or that let what is under them show, don't paint as one fill: the depth error stays.
        let mut other = rect(2, 4.0);
        other.appearance.set_fill(Paint::solid(vectorcraft_color::Color::WHITE));
        let mut faint = rect(2, 4.0);
        faint.opacity = 0.5;
        let mut first_faint = rect(1, 0.0);
        first_faint.opacity = 0.5;
        // A hidden first path paints nothing, so the fill the later paths paint would be lost.
        let mut first_hidden = rect(1, 0.0);
        first_hidden.visible = false;
        // A first path kept whole must fit too: a compound member's opacity mask is one level under the member.
        let mut member = rect(4, 0.0);
        member.appearance = Default::default();
        member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(rect(5, 0.0), true)));
        let mut masked_member = Node::new(NodeId(1), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        masked_member.appearance = rect(1, 0.0).appearance;
        for (label, a, b) in [
            ("another fill", rect(1, 0.0), other),
            ("translucent", rect(1, 0.0), faint),
            ("translucent first", first_faint, rect(2, 4.0)),
            ("hidden first", first_hidden, rect(2, 4.0)),
            ("masked compound member first", masked_member, rect(2, 4.0)),
        ] {
            let result = Reader::new(&[]).clip_first(vec![a, b, rect(3, 2.0), art.clone()], &[0, 1, 2], false, vectorcraft_doc::MAX_DEPTH - 2);
            assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply", "{label}");
        }
    }

    #[test]
    fn overflowing_clip_recovery_distinguishes_disjoint_and_discarded_areas() {
        let rect = |id, x0, x1| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, x1, 10.0)), Default::default());
        for (x, expected_width) in [(9.0, Some(1.0)), (10.0, Some(0.0)), (11.0, Some(0.0)), (9.99609375, None)] {
            let mut reader = Reader::new(&[]);
            let result = reader.clip_first(vec![rect(1, 0.0, 10.0), rect(2, x, 20.0)], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 1);
            if let Some(width) = expected_width {
                let (children, clipping) = result.unwrap();
                assert!(clipping);
                let [clip] = children.as_slice() else { panic!("expected one combined clip") };
                let path = clip.path_data().unwrap();
                if width == 0.0 {
                    assert!(path.subpaths.is_empty(), "disjoint clips must stay empty");
                } else {
                    assert!((clip.geometric_bounds().unwrap().width() - width).abs() < 1e-6);
                }
                assert!(reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply");
                assert!(!reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            }
        }
    }

    #[test]
    fn overflowing_clip_recovery_refuses_partial_contour_loss() {
        let rect = |x0, x1| craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, x1, 10.0));
        let left = rect(0.0, 10.0);
        let mut both = left.clone();
        both.subpaths.extend(rect(20.0, 30.0).subpaths);
        for (right, fits) in [(21.0, true), (20.00390625, false)] {
            let mut cut = left.clone();
            cut.subpaths.extend(rect(20.0, right).subpaths);
            let mut reader = Reader::new(&[]);
            let result = reader.clip_first(
                vec![Node::path(NodeId(1), both.clone(), Default::default()), Node::path(NodeId(2), cut, Default::default())],
                &[0, 1],
                false,
                vectorcraft_doc::MAX_DEPTH - 1,
            );
            if fits {
                let (children, clipping) = result.unwrap();
                assert!(clipping);
                assert_eq!(children[0].path_data().unwrap().subpaths.len(), 2);
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply");
                assert!(!reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            }
        }
    }

    #[test]
    fn overflowing_compound_clips_fit_by_their_replacement_depth() {
        let plain = Node::path(NodeId(1), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        let compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(plain.clone())], rule: FillRule::NonZero });
        let wrap = |child| Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(child)], clip: false });
        let mut masked = compound.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(wrap(plain.clone()), true)));
        for (first, art, at, fits) in [
            (compound.clone(), plain.clone(), vectorcraft_doc::MAX_DEPTH - 1, true),
            (compound.clone(), plain.clone(), vectorcraft_doc::MAX_DEPTH, false),
            (compound.clone(), wrap(plain.clone()), vectorcraft_doc::MAX_DEPTH - 1, false),
            (masked.clone(), plain.clone(), vectorcraft_doc::MAX_DEPTH - 3, true),
            (masked, plain.clone(), vectorcraft_doc::MAX_DEPTH - 2, false),
        ] {
            let mut reader = Reader::new(&[]);
            let expected_mask = first.extras().mask.clone();
            let expected_art = art.clone();
            let result = reader.clip_first(vec![first, compound.clone(), compound.clone(), art], &[0, 1, 2], false, at);
            if fits {
                let (children, clipping) = result.unwrap();
                assert!(clipping);
                let [clip, art] = children.as_slice() else { panic!("expected a replacement clip and artwork") };
                assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }));
                assert_eq!(clip.extras().mask, expected_mask);
                assert_eq!(art.as_ref(), &expected_art);
                assert!(at + depth(clip) <= vectorcraft_doc::MAX_DEPTH);
                assert!(at + depth(art) <= vectorcraft_doc::MAX_DEPTH);
                assert!(reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply");
                assert!(!reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            }
        }
    }

    #[test]
    fn overflowing_clip_recovery_refuses_unverified_and_over_budget_geometry() {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        for copies in [1, 9, 512] {
            let repeated = PathData::new(vec![path.subpaths[0].clone(); copies]);
            let a = Node::path(NodeId(1), repeated, Default::default());
            let b = Node::path(NodeId(2), path.clone(), Default::default());
            let mut reader = Reader::new(&[]);
            let result = reader.clip_first(vec![a, b], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 1);
            if copies == 1 {
                let (children, clipping) = result.unwrap();
                assert!(clipping);
                let [clip] = children.as_slice() else { panic!("expected one combined clip") };
                assert_eq!(clip.geometric_bounds(), Some(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
                assert!(reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply");
                assert!(!reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            }
        }
    }

    #[test]
    fn overflowing_clip_recovery_bounds_accumulated_intersections() {
        let points: Vec<_> = (0..128)
            .map(|i| {
                let angle = f64::from(i) * std::f64::consts::TAU / 128.0;
                craft_geom::Point::new(100.0 * angle.cos(), 100.0 * angle.sin())
            })
            .collect();
        let path = PathData::single(craft_geom::SubPath::polyline(&points, true));
        let node = Node::path(NodeId(1), path, Default::default());
        // Each pair fits the budget on its own. A long stack must spend the same budget across pairs.
        for (copies, fits) in [(2, true), (300, false)] {
            let mut reader = Reader::new(&[]);
            let clips: Vec<_> = (0..copies).collect();
            let result = reader.clip_first(vec![node.clone(); copies], &clips, false, vectorcraft_doc::MAX_DEPTH - 1);
            if fits {
                let (children, clipping) = result.unwrap();
                assert!(clipping);
                assert!(!children[0].path_data().unwrap().subpaths.is_empty());
            } else {
                assert_eq!(result.unwrap_err(), "its clipping masks are nested too deeply");
                assert!(!reader.warnings.iter().any(|w| w.contains("read as one clipping path")));
            }
        }
    }

    /// The fill of a filled clipping path is a copy of it with its opacity mask. The points in the mask's art, and
    /// those of the frames of its text slots, count toward the objects read, and a copy past the limit is refused before
    /// it is made. Copies of copies count again.
    #[test]
    fn a_clipping_paths_fill_counts_the_frames_in_its_mask_before_it_is_copied() {
        let points: Vec<_> = (0..500).map(|i| Point::new(f64::from(i), f64::from(i % 7))).collect();
        let large = PathData::single(craft_geom::SubPath::polyline(&points, true));
        let filled = |id| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            n.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();
            n
        };
        let setup = || {
            let mut reader = Reader::new(&[]);
            let mut slot = Node::group(reader.doc.alloc_id(), vec![]);
            slot.name = Some(format!("{}0:0", super::super::document::TEXT_SLOT));
            reader.slot_frames.insert(slot.id, Some(large.to_bezpath()));
            reader.painted_frames.insert(slot.id, (Node::path(NodeId(900), large.clone(), Default::default()), false));
            let mut path = filled(901);
            let mask = vectorcraft_doc::OpacityMask { art: Arc::new(slot), clip: true, invert: false, disabled: false, linked: true };
            path.extras_mut().mask = Some(Box::new(mask));
            (reader, path)
        };
        let (reader, path) = setup();
        let one = reader.copy_weight(&path, 1);
        // The path and its 4 points, the slot, and the 500 points of its frame twice, as it is and painted.
        assert!(one >= 1006, "{one}");
        for (room, fits) in [(one, true), (one - 1, false)] {
            let (mut reader, mut path) = setup();
            reader.nodes = MAX_NODES - room;
            let result = reader.fill_apart(&mut path);
            assert_eq!(result.is_ok(), fits, "{room}");
            let copies = usize::from(fits);
            assert_eq!((reader.slot_frames.len(), reader.painted_frames.len()), (1 + copies, 1 + copies), "{room}");
        }
        // A mask that holds the path and its fill, on a filled path: its copy counts both frames.
        let (mut reader, mut path) = setup();
        let fill = reader.fill_apart(&mut path).unwrap().expect("a fill");
        let mut outer = filled(902);
        let art = Arc::new(Node::group(NodeId(903), vec![Arc::new(path), Arc::new(fill)]));
        outer.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { art, clip: true, invert: false, disabled: false, linked: true }));
        assert!(reader.copy_weight(&outer, 1) >= 2 * one);
        reader.nodes = MAX_NODES - one;
        assert!(reader.fill_apart(&mut outer).is_err());
        assert_eq!(reader.slot_frames.len(), 2);
    }

    /// The parts of a compound path, which paints them, have no drawn looks kept for them, whether their fill is made a
    /// path of its own or they have none. The object in a part's opacity mask keeps its look, for the fill's copy of the
    /// mask too. A clipping path on its own whose fill goes apart loses its look, as the look draws the fill too.
    #[test]
    fn parts_of_compound_paths_and_paths_whose_fill_goes_apart_have_no_look_kept() {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        for ends in [true, false] {
            let mut reader = Reader::new(&[]);
            let mut path = |fills: bool| {
                let kind = NodeKind::Path { path: square.clone(), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
                let mut n = Node::new(reader.doc.alloc_id(), kind);
                let mut painted = vectorcraft_doc::Appearance::basic(black(), black(), 1.0);
                if !fills {
                    painted.items.remove(0);
                }
                n.appearance = painted.into();
                let look = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
                reader.masked_looks.insert(n.id, look);
                n
            };
            let (mut filled, stroked, leaf, mut alone) = (path(true), path(false), path(false), path(true));
            let (parts, leaf_id) = ([filled.id, stroked.id], leaf.id);
            filled.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf, true)));
            assert_eq!(reader.masked_looks.len(), 4);
            assert!(reader.fill_apart(&mut alone).unwrap().is_some());
            assert!(!reader.masked_looks.contains_key(&alone.id));
            if ends {
                let (compound, fill) = reader.end_compound(vec![filled, stroked], &GState::default(), true, false).unwrap();
                assert!(compound.is_some() && fill.is_some());
            } else {
                let (children, clips) = reader.clip_union(vec![filled, stroked], &[0, 1]).unwrap();
                assert_eq!((children.len(), clips), (2, true));
            }
            assert_eq!(parts.map(|id| reader.masked_looks.contains_key(&id)), [false; 2], "{ends}");
            assert!(reader.masked_looks.contains_key(&leaf_id), "{ends}");
            // The other is for the object in the fill's copy of the mask.
            assert_eq!(reader.masked_looks.len(), 2, "{ends}");
        }
    }

    /// Two objects can share the art of one opacity mask. In a copy of both each has mask art of its own, and the type in
    /// each keeps its name, frame, paint, look, the group it clips, the type beside it and its style with dashes aligned
    /// to corners, with that style's look and the group of both, all of its own copy. The style's copies count.
    #[test]
    fn copies_of_mask_art_that_objects_share_each_keep_what_their_type_has() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let slot = |reader: &mut Reader<'_>, name: &str| {
            let mut n = Node::group(reader.doc.alloc_id(), vec![]);
            n.name = Some(format!("{}{name}", super::super::document::TEXT_SLOT));
            n
        };
        let (clipping, beside) = (slot(&mut reader, "0:0"), slot(&mut reader, "1:0"));
        let (text, other) = (clipping.id, beside.id);
        let drawn = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        let styled = Arc::new(clipping.clone());
        let look = Some(drawn.id);
        reader.dashed_type.push(DashedLook { slot: text, look, characters: true, style: "Dashed".into(), styled, brushed: 0 });
        let clipped = Node::group(reader.doc.alloc_id(), vec![Arc::new(clipping), Arc::new(drawn)]);
        reader.type_clips.insert(clipped.id, text);
        reader.text_looks.insert(clipped.id, text);
        reader.slot_names.insert(text, "Title".into());
        reader.slot_frames.insert(text, Some(square.to_bezpath()));
        reader.painted_frames.insert(text, (Node::path(NodeId(900), square.clone(), Default::default()), false));
        reader.ungrouped_looks.insert(text, (0.5, BlendMode::Normal, false, false));
        reader.type_left_plain.insert(text, vec![other]);
        reader.warped_slots.insert(text, 0);
        // The look holds an object that has a look of its own kept.
        let look = Node::group(NodeId(901), vec![Arc::new(Node::path(NodeId(902), square.clone(), Default::default()))]);
        reader.warped_type.push(WarpedLook { slot: text, look, left_out: None });
        reader.masked_looks.insert(NodeId(902), Node::path(NodeId(903), square.clone(), Default::default()));
        let art = Arc::new(Node::group(reader.doc.alloc_id(), vec![Arc::new(clipped), Arc::new(beside)]));
        let masked: Vec<Arc<Node>> = (0..2)
            .map(|_| {
                let mut n = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
                let mask = vectorcraft_doc::OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true };
                n.extras_mut().mask = Some(Box::new(mask));
                Arc::new(n)
            })
            .collect();
        let read = Node::group(reader.doc.alloc_id(), masked);
        let weight = reader.copy_weight(&read, 1);
        let dashed = std::mem::take(&mut reader.dashed_type);
        assert_eq!(weight - reader.copy_weight(&read, 1), 2 * copy_weight(&dashed[0].styled, 1, &|_| 0));
        reader.dashed_type = dashed;
        let mut copy = reader.doc.reid(&read);
        reader.reid_masks(&mut copy, 0);
        reader.copy_slots(&read, &mut copy, false, 1);
        let mut seen = HashSet::new();
        for (i, c) in copy.children().unwrap().iter().enumerate() {
            let in_mask = c.extras().mask.as_ref().unwrap().art.children().unwrap().clone();
            let [group, beside] = in_mask.as_slice() else { panic!("{in_mask:#?}") };
            let text = group.children().unwrap()[0].id;
            assert!(seen.insert(text), "{i}");
            // GUARDS: only the last copy had them.
            assert_eq!(reader.slot_names.get(&text).map(String::as_str), Some("Title"), "{i}");
            assert!(reader.slot_frames.contains_key(&text) && reader.painted_frames.contains_key(&text), "{i}");
            assert!(reader.ungrouped_looks.contains_key(&text), "{i}");
            assert_eq!(reader.type_clips.get(&group.id), Some(&text), "{i}");
            assert_eq!(reader.type_left_plain.get(&text), Some(&vec![beside.id]), "{i}");
            let look = reader.warped_slots.get(&text).and_then(|at| reader.warped_type.get(*at));
            assert_eq!(look.map(|w| w.slot), Some(text), "{i}");
            let held = look.and_then(|w| w.look.children()?.first()).map(|n| n.id).unwrap();
            assert!(held != NodeId(902) && reader.masked_looks.contains_key(&held), "{i}");
            assert_eq!(reader.text_looks.get(&group.id), Some(&text), "{i}");
            let dashed: Vec<_> = reader.dashed_type.iter().filter(|d| d.slot == text).map(|d| (d.look, d.styled.id)).collect();
            assert_eq!(dashed, [(Some(group.children().unwrap()[1].id), text)], "{i}");
        }
        assert_eq!((reader.warped_type.len(), reader.masked_looks.len(), reader.dashed_type.len()), (3, 3, 3));
    }

    /// In a copy of two objects that share the art of an opacity mask, the object in each copy of the art has a copy of
    /// the look kept for it, noted as one that holds the object's shadows like that look, and type with dashes aligned to
    /// corners is over the look in the same copy.
    #[test]
    fn copies_of_mask_art_that_objects_share_each_keep_the_looks_of_their_objects() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let leaf = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        reader.masked_looks.insert(leaf.id, Node::path(reader.doc.alloc_id(), square.clone(), Default::default()));
        reader.shadows_in_look.insert(leaf.id);
        let look = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        let mut text = Node::group(reader.doc.alloc_id(), vec![]);
        text.name = Some(format!("{}0:0", super::super::document::TEXT_SLOT));
        let styled = Arc::new(text.clone());
        reader.dashed_type.push(DashedLook { slot: text.id, look: Some(look.id), characters: true, style: "Dashed".into(), styled, brushed: 0 });
        let slot = text.id;
        let typed = Node::group(reader.doc.alloc_id(), vec![Arc::new(look), Arc::new(text)]);
        reader.text_looks.insert(typed.id, slot);
        let art = Arc::new(Node::group(reader.doc.alloc_id(), vec![Arc::new(leaf), Arc::new(typed)]));
        let mut masked = vec![];
        for _ in 0..2 {
            let mut n = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
            let mask = vectorcraft_doc::OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true };
            n.extras_mut().mask = Some(Box::new(mask));
            masked.push(Arc::new(n));
        }
        let read = Node::group(reader.doc.alloc_id(), masked);
        let mut copy = reader.doc.reid(&read);
        reader.reid_masks(&mut copy, 0);
        reader.copy_slots(&read, &mut copy, false, 1);
        for (i, c) in copy.children().unwrap().iter().enumerate() {
            let in_mask = c.extras().mask.as_ref().unwrap().art.children().unwrap().clone();
            let [leaf, typed] = in_mask.as_slice() else { panic!("{in_mask:#?}") };
            let [look, text] = typed.children().unwrap().as_slice() else { panic!("{typed:#?}") };
            assert!(reader.masked_looks.contains_key(&leaf.id), "{i}");
            assert_eq!(reader.text_looks.get(&typed.id), Some(&text.id), "{i}");
            let dashed: Vec<Option<NodeId>> = reader.dashed_type.iter().filter(|d| d.slot == text.id).map(|d| d.look).collect();
            assert_eq!(dashed, [Some(look.id)], "{i}");
        }
        assert_eq!((reader.masked_looks.len(), reader.dashed_type.len(), reader.text_looks.len()), (3, 3, 3));
        let ids: HashSet<NodeId> = reader.masked_looks.values().map(|n| n.id).collect();
        assert_eq!(ids.len(), 3);
        let looks: HashSet<NodeId> = reader.masked_looks.keys().copied().collect();
        assert_eq!(reader.shadows_in_look, looks);
    }

    /// The looks kept for copied objects take of the room for kept looks. Here there is room for one more, so the
    /// object in the second copy of the mask art comes in as its look, with its own id, name and opacity, and the
    /// note on drawn looks counts it. Where the object clips the art, no other can take its place, and it stays, as it
    /// does where the look would go past the depth limit: its path is four levels under the copy.
    #[test]
    fn a_copied_object_without_room_for_its_look_comes_in_as_the_look() {
        // GUARDS: the copies of kept looks took nothing off the room.
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        const DEEPEST: usize = vectorcraft_doc::MAX_DEPTH - 4;
        for (clips, depth, stays) in [(false, DEEPEST, false), (true, DEEPEST, true), (false, DEEPEST + 1, true)] {
            let mut reader = Reader::new(&[]);
            let mut path = || Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
            let (mut leaf, beside, drawn) = (path(), path(), path());
            (leaf.name, leaf.opacity) = (Some("Leaf".into()), 0.5);
            let mut masked = [path(), path()];
            let look = Node::group(reader.doc.alloc_id(), vec![Arc::new(drawn)]);
            reader.looks_room = copy_weight(&look, 1, &|_| 0);
            reader.masked_looks.insert(leaf.id, look);
            let kind = NodeKind::Group { children: vec![Arc::new(leaf), Arc::new(beside)], clip: clips };
            let art = Arc::new(Node::new(reader.doc.alloc_id(), kind));
            for n in &mut masked {
                let mask = vectorcraft_doc::OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true };
                n.extras_mut().mask = Some(Box::new(mask));
            }
            let read = Node::group(reader.doc.alloc_id(), masked.map(Arc::new).to_vec());
            let mut copy = reader.doc.reid(&read);
            reader.reid_masks(&mut copy, 0);
            let leaf_of = |n: &Node| n.extras().mask.as_ref().unwrap().art.children().unwrap()[0].clone();
            let before: Vec<NodeId> = copy.children().unwrap().iter().map(|n| leaf_of(n).id).collect();
            reader.copy_slots(&read, &mut copy, false, depth);
            let what = format!("clips: {clips}, depth: {depth}");
            let after: Vec<Arc<Node>> = copy.children().unwrap().iter().map(|n| leaf_of(n)).collect();
            assert_eq!(after.iter().map(|n| n.id).collect::<Vec<_>>(), before, "{what}");
            assert_eq!(after.len(), 2, "{what}");
            assert!(after.iter().all(|n| (n.name.as_deref(), n.opacity) == (Some("Leaf"), 0.5)), "{what}: {after:#?}");
            let live: Vec<bool> = after.iter().map(|n| matches!(n.kind, NodeKind::Path { .. })).collect();
            assert_eq!(live, [true, stays], "{what}: {after:#?}");
            assert_eq!([0, 1].map(|i| reader.masked_looks.contains_key(&before[i])), [true, false], "{what}");
            assert_eq!((reader.looks_room, reader.drawn_looks), (0, usize::from(!stays)), "{what}");
        }
    }

    /// The fill of a clipping path takes a copy of its opacity mask. Where the look of the object that is all of the
    /// mask's art has no room for a copy, that look is the art of the copy, and the path's own mask stays as it was.
    #[test]
    fn a_copy_of_a_mask_without_room_for_the_look_of_its_art_has_the_look_as_its_art() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut path = || Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        let (mut clip, leaf, drawn) = (path(), path(), path());
        let leaf_id = leaf.id;
        clip.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0).into();
        clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf, true)));
        let look = Node::group(reader.doc.alloc_id(), vec![Arc::new(drawn)]);
        reader.masked_looks.insert(leaf_id, look);
        reader.looks_room = 0;
        let fill = reader.fill_apart(&mut clip).unwrap().unwrap();
        let art = |n: &Node| n.extras().mask.as_ref().unwrap().art.clone();
        assert!(matches!(art(&fill).kind, NodeKind::Group { .. }), "{fill:#?}");
        assert_eq!((art(&clip).id, matches!(art(&clip).kind, NodeKind::Path { .. })), (leaf_id, true));
        assert_eq!((reader.masked_looks.len(), reader.drawn_looks), (1, 1));
    }

    /// The fill read apart from a clipping compound path painted as non-native art is known as painted
    /// so too, and the copies of the paths in it as such art.
    #[test]
    fn a_fill_apart_of_non_native_art_is_known_as_such_art() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut look = vectorcraft_doc::Appearance::default();
        look.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(vectorcraft_color::Color::BLACK))));
        let path = Node::path(reader.doc.alloc_id(), square, look);
        let group = Node::group(reader.doc.alloc_id(), vec![Arc::new(path)]);
        reader.foreign_groups.insert(group.id, Foreign::Members(None));
        reader.note_ungrouped(std::slice::from_ref(&group));
        let (paths, _) = reader.ungrouped_members(vec![group]);
        let mut clip = reader.compound(paths, &GState::default(), false).unwrap();
        let fill = reader.fill_apart(&mut clip).unwrap().unwrap();
        for n in [&clip, &fill] {
            assert!(matches!(reader.foreign_groups.get(&n.id), Some(Foreign::Paint(None))), "{n:?}");
            let [path] = n.children().unwrap().as_slice() else { panic!("{n:?}") };
            assert!(matches!(reader.foreign_groups.get(&path.id), Some(Foreign::Whole(None))), "{n:?}");
        }
        assert_ne!(clip.id, fill.id);
    }

    /// Type and paths of non-native art in a compound path go out of the group they came in as. Each is then known as such
    /// art itself, and so is the art of an opacity mask that a group in it keeps for its type.
    #[test]
    fn non_native_type_beside_paths_is_known_as_such_art() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let ids: [NodeId; 7] = std::array::from_fn(|_| reader.doc.alloc_id());
        let [text, path, masked_text, mask, masked_group, wrapper, own_mask] = ids;
        let type_of = |id| {
            let text = vectorcraft_doc::TextObject::point(Point::ZERO, "Hi", vectorcraft_doc::CharStyle::default());
            Node::new(id, NodeKind::Text(Box::new(text)))
        };
        let mask_of = |id| Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::path(id, square.clone(), Default::default()), true)));
        let inner = Node::group(masked_group, vec![Arc::new(type_of(masked_text))]).with_mask(mask_of(mask));
        let members = vec![Arc::new(inner), Arc::new(type_of(text)), Arc::new(Node::path(path, square.clone(), Default::default()))];
        let group = Node::group(wrapper, members).with_mask(mask_of(own_mask));
        reader.foreign_groups.insert(wrapper, Foreign::Members(None));
        let (paths, _) = reader.beside_paths(vec![group], false).unwrap();
        assert_eq!(paths.iter().map(|n| n.id).collect::<Vec<_>>(), [path]);
        let whole = ids.map(|id| matches!(reader.foreign_groups.get(&id), Some(Foreign::Whole(None))));
        assert_eq!(whole, [true, true, true, true, false, false, false]);
    }

    /// A placed PDF is read as a document of its own, whose ids can be those of non-native art read before it: it doesn't
    /// take what is known of that art. A copy of art read here does.
    #[test]
    fn a_placed_pdf_takes_nothing_known_of_the_art_with_its_ids() {
        let mut reader = Reader::new(&[]);
        let known = reader.doc.alloc_id();
        reader.foreign_groups.insert(known, Foreign::Members(None));
        let mut art = [Node::group(known, vec![])];
        reader.reid_imported(&mut art);
        assert_ne!(art[0].id, known);
        assert_eq!(reader.foreign_groups.keys().copied().collect::<Vec<_>>(), [known]);
        let mut copy = Node::group(known, vec![]);
        reader.reid(&mut copy);
        assert!(matches!(reader.foreign_groups.get(&copy.id), Some(Foreign::Members(None))));
    }

    /// A path taken out of a nested compound path is painted as that is, so its paint is non-native art's
    /// when the compound path's is, and not when it isn't.
    #[test]
    fn a_path_of_a_nested_compound_is_non_native_art_as_its_paint_is() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut nested = |of_compound: Option<Foreign>, of_path: Option<Foreign>| {
            let path = Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
            let id = path.id;
            let compound = Node::new(reader.doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(path)], rule: FillRule::NonZero });
            reader.foreign_groups.extend(of_compound.map(|art| (compound.id, art)));
            reader.foreign_groups.extend(of_path.map(|art| (id, art)));
            let (paths, _) = reader.without_nested_compounds(vec![compound], false, &mut NestedPathEffects::new());
            assert_eq!(paths.iter().map(|n| n.id).collect::<Vec<_>>(), [id]);
            reader.foreign_groups.get(&id).cloned()
        };
        assert!(matches!(nested(Some(Foreign::Whole(None)), None), Some(Foreign::Whole(None))));
        assert!(matches!(nested(Some(Foreign::Paint(None)), None), Some(Foreign::Paint(None))));
        assert!(matches!(nested(Some(Foreign::Paint(None)), Some(Foreign::Whole(None))), Some(Foreign::Whole(None))));
        assert!(nested(None, Some(Foreign::Whole(None))).is_none());
    }

    /// What was found out about a container is looked up again once a style takes objects out of it, at
    /// any depth.
    #[test]
    fn containers_that_a_style_strips_are_gone_through_again() {
        let mut slot = Node::group(NodeId(1), vec![]);
        slot.name = Some(super::super::document::TEXT_SLOT.into());
        let nested = |slots: Vec<Arc<Node>>| Node::group(NodeId(3), vec![Arc::new(Node::group(NodeId(2), slots))]);
        let (whole, stripped) = (nested(vec![Arc::new(slot)]), nested(vec![]));
        let (mut art, mut unread) = (BlendArt::default(), super::super::types::UnreadMarks::default());
        let roles = HashMap::from([(NodeId(1), ())]);
        unread.push(NodeId(1), vec![]);
        let inner = |n: &Node| n.children().and_then(|c| c.first().cloned()).expect("the inner group");
        assert_eq!((art.holds_type(&whole), art.holds_parts(&inner(&whole), &roles), unread.any_in(&whole)), (true, true, true));
        art.forget(&stripped);
        unread.forget(&stripped);
        assert_eq!((art.holds_type(&stripped), art.holds_parts(&inner(&stripped), &roles), unread.any_in(&stripped)), (false, false, false));
    }

    /// Finding what a compound path with type clips to takes work off the import's: outlining the letters, then comparing
    /// the paths. There is no such clipping path once too little is left, or directly in a pattern's art, where no path
    /// clips.
    #[test]
    fn compound_paths_with_type_spend_the_imports_work() {
        // Clockwise on screen, against the letters, unless `with` them.
        let rect = |id, x: f64, with: bool| {
            let mut points = [(x, -10.0), (x + 10.0, -10.0), (x + 10.0, 0.0), (x, 0.0)].map(craft_geom::Point::from);
            if with {
                points.reverse();
            }
            Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default())
        };
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default()))));
        let kids = [text, rect(2, 0.0, false), rect(3, 5.0, true)];
        let shape_with = |left: usize| {
            let mut reader = Reader::new(&[]);
            reader.type_cut_work = left;
            let shape = reader.type_shape(&kids, &[0], false);
            (shape.is_some(), reader.type_cut_work)
        };
        let (found, left) = shape_with(MAX_TYPE_CUT_WORK);
        let work = MAX_TYPE_CUT_WORK - left;
        assert!(found && work > 0, "{work}");
        assert_eq!(shape_with(work), (true, 0));
        assert!(!shape_with(work - 1).0 && !shape_with(0).0);
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Group, false).unwrap();
        assert!(reader.type_shape(&kids, &[0], false).is_some(), "in a group of a layer");
        reader.pattern = Some(super::super::types::PatternHead::default());
        assert!(reader.type_shape(&kids, &[0], false).is_none(), "directly in a pattern's art");
    }

    /// Type wraps around the art after it in its layer and in an opacity mask apart from the other. The type of
    /// wraparound text may also move below the art before it there.
    #[test]
    fn type_of_a_layer_is_not_below_the_art_of_an_opacity_mask() {
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Layer(Box::default()), false).unwrap();
        for (in_layer, in_mask) in [(false, true), (true, false)] {
            reader.type_in_layer = in_layer;
            reader.open(Kind::Obj(Box::default()), true).unwrap();
            reader.open(Kind::Mask, true).unwrap();
            assert!(!reader.type_may_be_below(), "type in the layer: {in_layer}");
            reader.type_in_layer = in_mask;
            assert_eq!(reader.type_may_be_below(), in_mask);
            reader.end_mask().unwrap();
            assert_eq!(reader.type_may_be_below(), in_layer);
            reader.close("", |k| matches!(k, Kind::Obj(_))).unwrap();
        }
        reader.type_in_layer = false;
        reader.open(Kind::Wrap, false).unwrap();
        reader.open(Kind::Group, false).unwrap();
        assert!(reader.type_may_be_below());
    }

    /// A filled path that winds with the letters of type, with the fill rule `rule`.
    fn filled_member(id: u64, rule: FillRule) -> Node {
        let points = [(0.0, 0.0), (10.0, 0.0), (10.0, -10.0), (0.0, -10.0)].map(craft_geom::Point::from);
        let black = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0);
        let mut n = Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), black);
        if let NodeKind::Path { rule: own, .. } = &mut n.kind {
            *own = rule;
        }
        n
    }

    /// A path on `%_` lines sets the fill rule of a compound clipping path with type only where no drawn path paints, also in
    /// a drawn group. Where the compound path is on such lines itself, its last painted path does.
    #[test]
    fn paths_on_hidden_lines_set_the_rule_of_a_clip_with_type_only_without_drawn_ones() {
        let text = || Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default()))));
        let (drawn, copy) = (|| filled_member(2, FillRule::NonZero), || filled_member(3, FillRule::EvenOdd));
        let group = |members: Vec<Node>| Node::group(NodeId(4), members.into_iter().map(Arc::new).collect());
        let mut plain = drawn();
        plain.appearance = Default::default();
        let is_even_odd = |kids: &[Node], hidden: bool| {
            let mut reader = Reader::new(&[]);
            reader.hidden_ids.extend([NodeId(3), NodeId(9)]);
            reader.type_shape(kids, &[0], hidden).map(|shape| matches!(shape, TypeShape::EvenOdd))
        };
        for (name, kids) in [("beside", vec![text(), drawn(), copy()]), ("in a group", vec![text(), group(vec![drawn(), copy()])])] {
            assert_eq!((is_even_odd(&kids, false), is_even_odd(&kids, true)), (Some(false), Some(true)), "{name}");
        }
        assert_eq!(is_even_odd(&[text(), group(vec![plain, copy()])], false), Some(true), "no drawn path paints");
        // A plain group is left out, so it doesn't matter that it is on such lines itself.
        let of_drawn = Node::group(NodeId(9), vec![Arc::new(drawn())]);
        assert_eq!(is_even_odd(&[text(), of_drawn, copy()], false), Some(false), "a drawn path in a group on such lines");
        // A drawn compound path that has its paint from a path on `%_` lines paints with its own rule.
        let mut compound = Node::new(NodeId(5), NodeKind::Compound { children: vec![Arc::new(copy())], rule: FillRule::EvenOdd });
        compound.appearance = copy().appearance;
        assert_eq!(is_even_odd(&[text(), drawn(), compound], false), Some(true), "a drawn compound path");
    }

    /// A filled path on `%_` lines in a drawn group doesn't give the drawn paths of the compound path their place among the
    /// fills read apart, nor their fill rule.
    #[test]
    fn a_path_on_hidden_lines_in_a_group_does_not_place_the_drawn_fill() {
        // The fill 6 is read apart from the path 5, which has no other one.
        let mut unfilled = filled_member(5, FillRule::EvenOdd);
        unfilled.appearance = Default::default();
        let group = Node::group(NodeId(2), vec![Arc::new(filled_member(3, FillRule::NonZero))]);
        let (apart, filled) = (filled_member(6, FillRule::EvenOdd), filled_member(7, FillRule::EvenOdd));
        let reader = || {
            let mut reader = Reader::new(&[]);
            reader.hidden_ids.insert(NodeId(3));
            reader.clip_fills.insert(NodeId(6));
            reader
        };
        // A compound path whose only fill is that of its path on `%_` lines paints with it.
        let children = vec![Arc::new(filled_member(3, FillRule::NonZero))];
        let mut compound = Node::new(NodeId(8), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance = filled.appearance.clone();
        // One with a stroke alone doesn't fill its path, so the paths have only the fill on `%_` lines.
        let children = vec![Arc::new(filled_member(12, FillRule::NonZero))];
        let mut stroked = Node::new(NodeId(11), NodeKind::Compound { children, rule: FillRule::NonZero });
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        stroke.items.retain(|i| !is_fill(i));
        stroked.appearance = stroke.into();
        let kids = vec![group.clone(), unfilled.clone(), apart.clone(), filled];
        let cases = [
            ("a path", kids.clone()),
            ("a compound path", vec![unfilled.clone(), apart.clone(), compound]),
            ("a stroked compound path", vec![unfilled.clone(), apart.clone(), group.clone(), stroked]),
        ];
        for (name, kids) in cases {
            let (_, _, order) = reader().painted_parts(kids, &[], false).unwrap();
            let order: Vec<_> = order.iter().map(|part| if let PaintedPart::Apart(n) = part { n.id.0 } else { 0 }).collect();
            assert_eq!(order, [6, 0], "{name}: the paths are over the fill read apart");
        }
        // A fill read apart in a group isn't one of the paths' either: they have only that on `%_` lines.
        let mut with_nested = reader();
        with_nested.clip_fills.insert(NodeId(9));
        let nested = Node::group(NodeId(10), vec![Arc::new(filled_member(9, FillRule::NonZero))]);
        let (_, _, order) = with_nested.painted_parts(vec![unfilled.clone(), apart.clone(), group.clone(), nested], &[], false).unwrap();
        let order: Vec<_> = order.iter().map(|part| if let PaintedPart::Apart(n) = part { n.id.0 } else { 0 }).collect();
        assert_eq!(order, [6, 0, 9]);
        let ids = |nodes: &[Node]| nodes.iter().map(|n| n.id.0).collect::<Vec<_>>();
        for in_pattern in [false, true] {
            let mut reader = reader();
            if in_pattern {
                reader.open(Kind::Group, false).unwrap();
                reader.pattern = Some(super::super::types::PatternHead::default());
            }
            let (paths, beside) = reader.beside_paths(kids.clone(), false).unwrap();
            assert_eq!((ids(&paths), ids(&beside.under), ids(&beside.over)), (vec![2, 5, 7], vec![6], vec![]), "in a pattern: {in_pattern}");
        }
        // The fill read apart is the last drawn one, so its path's rule counts and not that of the path in the group.
        let (_, beside) = reader().beside_paths(vec![unfilled.clone(), apart.clone(), group], false).unwrap();
        assert_eq!(beside.rule, Some(FillRule::EvenOdd));
        // A drawn path in a group that is on `%_` lines itself is the last drawn one: the paths give the rule themselves.
        let of_drawn = Node::group(NodeId(3), vec![Arc::new(filled_member(13, FillRule::NonZero))]);
        let (_, beside) = reader().beside_paths(vec![unfilled.clone(), apart.clone(), of_drawn], false).unwrap();
        assert_eq!(beside.rule, None);
        // A fill read apart that is a group on such lines doesn't set the rule before a drawn one.
        let mut masked = reader();
        masked.clip_fills.insert(NodeId(3));
        let of_copy = Node::group(NodeId(3), vec![Arc::new(filled_member(14, FillRule::NonZero))]);
        let drawn = filled_member(15, FillRule::NonZero);
        let (_, beside) = masked.beside_paths(vec![unfilled, apart, drawn, of_copy], false).unwrap();
        assert_eq!(beside.rule, None);
    }

    /// The letters of a linked story that paths cut are outlined in every frame that the story flows into, and its characters
    /// count toward the import's work once for each frame.
    #[test]
    fn letters_of_linked_type_that_paths_cut_are_outlined_in_every_frame() {
        // Each frame has room for one line of one letter.
        let frame = |id, x: f64, text: &str| {
            let mut t = TextObject::point(Point::ORIGIN, text, Default::default());
            let corners = [(x, 0.0), (x + 14.0, 0.0), (x + 14.0, 20.0), (x, 20.0)].map(craft_geom::Point::from);
            t.kind = TextKind::Area { frame: PathData::single(SubPath::polyline(&corners, true)) };
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        // The first frame, on top, holds the story.
        let linked = Node::new(NodeId(3), NodeKind::Group { children: vec![frame(2, 50.0, ""), frame(1, 0.0, "H O")], clip: false });
        let work = 3 * 2 * CUT_CHAR_WORK;
        let mut reader = Reader::new(&[]);
        reader.type_cut_work = work;
        let letters = reader.cut_letters(&[&linked]).expect("within the limits");
        assert_eq!(reader.type_cut_work, 0);
        let loops = |n: &Node| {
            let mut loops = 0;
            n.walk(&mut |n| loops += n.path_data().map_or(0, |p| p.subpaths.len()));
            loops
        };
        assert_eq!(letters.iter().map(loops).collect::<Vec<_>>(), [1, 2], "an H in the first frame and an O in the second");
        reader.type_cut_work = work - 1;
        assert!(reader.cut_letters(&[&linked]).is_none());
        assert_eq!(reader.type_cut_work, work - 1);
    }

    /// Letters that paths cut are outlined without what the type paints: the dashes of its strokes, which are areas of their
    /// own where it is placed unevenly, the frame of area type, and the fill and stroke of the text object as a whole, which
    /// are all the letters once more. Painted type gives the same paths as unpainted type and counts for the same work.
    #[test]
    fn letters_that_paths_cut_are_outlined_without_their_paint() {
        let ink = || Paint::solid(vectorcraft_color::Color::BLACK);
        let outlined = |xf: kurbo::Affine, painted: bool| {
            let mut text = TextObject::point(Point::ORIGIN, "HO", Default::default());
            let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(craft_geom::Point::from);
            text.kind = TextKind::Area { frame: PathData::single(SubPath::polyline(&corners, true)) };
            text.xf = xf;
            if painted {
                let style = &mut text.runs[0].style;
                (style.stroke, style.stroke_width) = (ink(), 1.0);
                style.stroke_dash = Some(vectorcraft_doc::Dash { pattern: vec![0.5], offset: 0.0, align_corners: false });
                text.type_path_paint = Some(Box::new(Appearance::basic(ink(), ink(), 1.0)));
            }
            let mut text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
            if painted {
                text.appearance = Appearance::basic(ink(), ink(), 1.0).into();
            }
            let mut reader = Reader::new(&[]);
            let letters = reader.cut_letters(&[&text]).expect("within the limits");
            let mut paths = vec![];
            for n in &letters {
                n.walk(&mut |n| paths.extend(n.path_data().cloned()));
            }
            (paths, reader.type_cut_work)
        };
        for xf in [kurbo::Affine::scale(2.0), kurbo::Affine::scale_non_uniform(2.0, 1.0)] {
            let (plain, left) = outlined(xf, false);
            assert_eq!((plain.len(), left), (1, MAX_TYPE_CUT_WORK - 2 * CUT_CHAR_WORK), "{xf:?}: one path for the run");
            assert!(plain[0].subpaths.len() >= 3, "{xf:?}: an H and an O: {plain:?}");
            let painted = outlined(xf, true);
            assert_eq!(painted, (plain, left), "{xf:?}");
        }
    }

    /// Where the paths of a compound path both cut letters and add to them, what they cut and what they add are two members
    /// of the live shape. Each counts toward its limits with every letter in its bounds.
    #[test]
    fn the_areas_that_paths_cut_and_add_each_count_toward_the_limits() {
        // Across all the letters, clockwise on screen, against them, unless `with` them.
        let band = |id, y0: f64, y1: f64, with: bool| {
            let mut points = [(-10.0, y0), (1e6, y0), (1e6, y1), (-10.0, y1)].map(craft_geom::Point::from);
            if with {
                points.reverse();
            }
            Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, true)), Default::default())
        };
        // The bounds of the two bands that add hold the letters, which only the band between them covers.
        let fits = |letters: usize| {
            let mut text = TextObject::point(Point::ORIGIN, "-", Default::default());
            let one = text.runs[0].clone();
            text.runs = (0..letters)
                .map(|i| {
                    let mut run = one.clone();
                    run.style.size += (i % 2) as f64;
                    run
                })
                .collect();
            let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
            let kids = [text, band(2, -20.0, 20.0, false), band(3, -40.0, -30.0, true), band(4, 30.0, 40.0, true)];
            Reader::new(&[]).type_shape(&kids, &[0], false).map(|shape| matches!(shape, TypeShape::Wound { .. }))
        };
        assert_eq!((fits(4_000), fits(9_000)), (Some(true), None));
    }

    /// An opacity mask after a container whose objects are parts of the compound path around it goes to a lone part without
    /// one, as does one written again for the container. For several parts, or one that has a mask, it is kept, the last one
    /// written for the container, and a disabled one leaves theirs as they are and takes the place of the one before.
    #[test]
    fn parts_of_a_compound_path_take_one_mask_of_their_container() {
        let part = |id, masked: bool| {
            let mut n = Node::path(NodeId(id), PathData::default(), Default::default());
            let mask = masked.then(|| Box::new(vectorcraft_doc::OpacityMask::new(n.clone(), true)));
            n.extras_mut().mask = mask;
            n
        };
        for (parts, one) in [(vec![part(1, false)], true), (vec![part(1, true)], false), (vec![part(1, false), part(2, false)], false)] {
            let mut reader = Reader::new(&[]);
            reader.open(Kind::Compound, false).expect("open");
            let (count, last) = (parts.len(), NodeId(parts.len() as u64));
            reader.add_parts(&Kind::Compound, parts, &[0], false).expect("within the limits");
            let mask = |disabled, invert| OpacityMask { disabled, invert, ..OpacityMask::new(part(9, false), true) };
            assert_eq!((reader.parts_take_mask(&mask(true, false)), reader.masked_parts.len()), (!one, 0), "disabled: {last:?}");
            assert_eq!(reader.parts_take_mask(&mask(false, false)), !one, "{last:?}");
            if one {
                // As the dictionary gives it to the last object.
                reader.last_object().expect("the part").extras_mut().mask = Some(Box::new(mask(false, false)));
            }
            assert_eq!(reader.parts_take_mask(&mask(false, true)), !one, "again: {last:?}");
            let kept = reader.masked_parts.get(&last).map(|m| m.iter().map(|(count, m)| (*count, m.invert)).collect::<Vec<_>>());
            assert_eq!(kept, (!one).then(|| vec![(count, true)]), "{last:?}");
            assert_eq!((reader.parts_take_mask(&mask(true, false)), reader.masked_parts.len()), (!one, 0), "disabled again: {last:?}");
        }
        // The last one of clipping paths alone takes it.
        let mut reader = Reader::new(&[]);
        for kind in [Kind::Compound, Kind::Group] {
            reader.open(kind, false).expect("open");
        }
        for id in [1, 2] {
            reader.add(part(id, false), false).expect("within the limits");
        }
        reader.frames.last_mut().expect("the group").clips = vec![0, 1];
        reader.end_container("U", false).expect("within the limits");
        assert_eq!(reader.last_parts().map(|(parts, _)| parts.len()), Some(2));
        assert!(!reader.parts_take_mask(&OpacityMask::new(part(9, false), true)));
        assert!(reader.masked_parts.is_empty());
    }

    /// An opacity mask written again for a container, disabled or not, leaves the parts those of the containers in it.
    #[test]
    fn another_mask_of_a_container_replaces_its_own_alone() {
        let part = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let mask = |disabled| OpacityMask { disabled, ..OpacityMask::new(part(9), true) };
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Compound, false).expect("open");
        reader.add_parts(&Kind::Compound, vec![part(1), part(2)], &[0], false).expect("within the limits");
        reader.masked_parts.insert(NodeId(2), vec![(1, mask(false))]);
        let kept = |reader: &Reader<'_>| reader.masked_parts.get(&NodeId(2)).map(|m| m.iter().map(|(count, _)| *count).collect::<Vec<_>>());
        for (disabled, counts) in [(false, vec![1, 2]), (true, vec![1]), (true, vec![1]), (false, vec![1, 2])] {
            assert!(reader.parts_take_mask(&mask(disabled)), "disabled: {disabled}");
            assert_eq!(kept(&reader), Some(counts), "disabled: {disabled}");
        }
    }

    /// The transparency of a container whose objects are parts of the compound path around it is over their own. Written
    /// again, it replaces the one before and counts toward the import's work. With too little left, the parts keep theirs.
    #[test]
    fn transparency_written_again_for_parts_of_a_compound_path_counts_toward_the_work() {
        let part = |id, opacity: f32| {
            let mut n = Node::path(NodeId(id), PathData::default(), Default::default());
            n.opacity = opacity;
            n
        };
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Compound, false).expect("open");
        reader.add(part(1, 1.0), false).expect("within the limits");
        assert!(!reader.parts_transparency(), "an object of the compound path itself");
        reader.add_parts(&Kind::Group, vec![part(2, 1.0), part(3, 0.5)], &[], false).expect("within the limits");
        reader.type_cut_work = 3;
        for (opacity, expected, left) in [(0.5, [1.0, 0.5, 0.25], 3), (0.25, [1.0, 0.25, 0.125], 1), (1.0, [1.0, 0.25, 0.125], 1)] {
            reader.gs.opacity = opacity;
            assert!(reader.parts_transparency(), "{opacity}");
            let opacities: Vec<f32> = reader.frames[0].children.iter().map(|n| n.opacity).collect();
            assert_eq!((opacities, reader.type_cut_work), (expected.to_vec(), left), "{opacity}");
        }
    }

    /// A transparency for a plain group goes to its members, and for a group that stands for type with two opacity masks to
    /// the group itself, which then still has the one that it counts as painted with.
    #[test]
    fn a_group_that_stands_for_masked_type_takes_a_transparency_itself() {
        let look = |opacity: f32| (opacity, BlendMode::Normal, false, false);
        for (stands, opacities, looked) in [(true, (0.25, 1.0), 2), (false, (1.0, 0.25), 2)] {
            let mut group = group_of(2, vec![Node::path(NodeId(1), PathData::default(), Default::default())], false);
            group.opacity = 0.5;
            let masked_types = HashSet::from_iter(stands.then_some(group.id));
            assert_eq!(set_look(&mut group, look(0.25), &masked_types), looked, "stands for type: {stands}");
            let member = group.children().and_then(|c| c.first()).map(|c| c.opacity);
            assert_eq!((group.opacity, member), (opacities.0, Some(opacities.1)), "stands for type: {stands}");
        }
        // Also in a group among the parts of a compound path, each time that a transparency is written after it.
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default()))));
        let stands = group_of(3, vec![Node::path(NodeId(2), PathData::default(), Default::default())], false);
        let mut reader = Reader::new(&[]);
        reader.type_looks.extend([&text, &stands].map(|n| (n.id, NO_TRANSPARENCY)));
        reader.masked_types.insert(stands.id);
        reader.open(Kind::Compound, false).expect("open");
        reader.add_parts(&Kind::Compound, vec![text, group_of(4, vec![stands], false)], &[0], false).expect("within the limits");
        for opacity in [0.5, 0.25] {
            reader.gs.opacity = opacity;
            assert!(reader.parts_transparency(), "{opacity}");
            let mut opacities = vec![];
            reader.frames[0].children[1].walk(&mut |n| opacities.push((n.id.0, n.opacity)));
            opacities.sort_by_key(|(id, _)| *id);
            assert_eq!(opacities, [(2, 1.0), (3, opacity), (4, 1.0)], "{opacity}");
        }
    }

    /// The transparency after a compound path with type beside it takes the place of its paths' whatever is left of the
    /// import's work. Once that was undone, doing it again counts toward the work. With too little left, the paths keep theirs.
    #[test]
    fn transparency_replaced_again_beside_type_counts_toward_the_work() {
        for (restored, work, left, opacity) in [(false, 0, 0, 1.0), (true, 3, 2, 1.0), (true, 0, 0, 0.5)] {
            let mut reader = Reader::new(&[]);
            reader.open(Kind::Group, false).expect("open");
            let mut path = Node::path(NodeId(1), PathData::default(), Default::default());
            path.opacity = 0.5;
            let gs = reader.gs.clone();
            let group = reader.beside_type(vec![], vec![path], vec![], &HashSet::new(), &gs);
            let id = group.id;
            reader.add(group, false).expect("within the limits");
            reader.paths_beside_type.get_mut(&id).expect("the compound path's").restored = restored;
            reader.type_cut_work = work;
            reader.replace_paths_transparency(id);
            let opacities: Vec<f32> = reader.frames[0].children[0].children().into_iter().flatten().map(|n| n.opacity).collect();
            assert_eq!((opacities, reader.type_cut_work), (vec![opacity], left), "restored: {restored}, work: {work}");
        }
    }

    /// Where the opacity mask of a compound clipping path with type shows what is outside its art, or is inverted, an object
    /// that the path paints with a mask of its own goes into a group with that mask. Under any other, the mask's art takes
    /// the object's own.
    #[test]
    fn what_a_clipping_path_with_type_paints_shows_where_its_own_mask_and_the_paths_do() {
        let square = |id| {
            let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(craft_geom::Point::from);
            Node::path(NodeId(id), PathData::single(SubPath::polyline(&corners, true)), Default::default())
        };
        for (clip, invert, grouped) in [(true, false, false), (false, false, true), (true, true, true), (false, true, true)] {
            let mut reader = Reader::new(&[]);
            let mut part = square(1);
            (part.blend, part.knockout_shape) = (BlendMode::Multiply, true);
            part.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(2), true)));
            let mut shape = square(3);
            let mut mask = vectorcraft_doc::OpacityMask::new(square(4), clip);
            mask.invert = invert;
            shape.extras_mut().mask = Some(Box::new(mask));
            reader.type_paints.insert(shape.id, TypePaint { under: vec![part], ..TypePaint::default() });
            let paint = reader.type_paint_of(&shape).expect("within the limits");
            let [n] = paint.under.as_slice() else { panic!("one object: {paint:?}") };
            let mask = n.extras().mask.clone().expect("the path's mask");
            assert_eq!((mask.clip, mask.invert, n.blend, n.knockout_shape), (clip, invert, BlendMode::Multiply, true));
            let member = n.children().and_then(|c| c.first());
            let own = member.map(|c| (c.extras().mask.is_some(), c.blend, c.knockout_shape));
            assert_eq!(own, grouped.then_some((true, BlendMode::Normal, false)), "clip {clip}, invert {invert}");
            assert_eq!(mask.art.extras().mask.is_some(), !grouped, "clip {clip}, invert {invert}");
        }
    }

    #[test]
    fn transparency_on_a_clipping_path_replaces_its_masked_fills_transparency() {
        let mut reader = Reader::new(&[]);
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(craft_geom::Point::from);
        let mut square = || Node::path(reader.doc.alloc_id(), PathData::single(SubPath::polyline(&corners, true)), Default::default());
        let (mut fill, mut shape) = (square(), square());
        let fill_id = fill.id;
        fill.appearance = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();
        (fill.opacity, fill.isolate) = (0.5, true);
        fill.extras_mut().mask = Some(Box::new(OpacityMask::new(square(), true)));
        let mask = OpacityMask { invert: true, ..OpacityMask::new(square(), true) };
        shape.set_clipping_path(true);
        (shape.opacity, shape.isolate) = (0.5, true);
        reader
            .type_paints
            .insert(shape.id, TypePaint { under: vec![fill], before: Some(look_of(&shape)), own: HashSet::from([fill_id]), ..TypePaint::default() });

        reader.mask_part(&mut shape, &mask, false).expect("within the limits");
        let paint = &reader.type_paints[&shape.id];
        let [group] = paint.under.as_slice() else { panic!("one masked fill: {paint:?}") };
        assert_eq!((group.opacity, group.isolate), (0.5, true));

        (shape.opacity, shape.isolate) = (0.25, false);
        let paint = reader.type_paint_of(&shape).expect("within the limits");
        let [group] = paint.under.as_slice() else { panic!("one masked fill: {paint:?}") };
        assert_eq!((group.opacity, group.isolate), (0.25, false));
        assert!(group.extras().mask.as_ref().is_some_and(|mask| mask.invert));
        let Some([fill]) = group.children().map(Vec::as_slice) else { panic!("one fill in the group: {group:?}") };
        assert_eq!((fill.id, fill.opacity, fill.isolate), (fill_id, 1.0, false));
        assert!(fill.extras().mask.is_some());
    }

    /// What a clipping path made of type and paths paints is taken off a path with the look kept for that path. The copies of
    /// its opacity mask on the fill and the stroke each keep the look of the object in it.
    #[test]
    fn what_a_path_that_clips_with_type_paints_keeps_the_looks_in_its_mask() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let mut path = || Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        let (mut n, leaf, looks) = (path(), path(), [path(), path()]);
        for (id, look) in [n.id, leaf.id].into_iter().zip(looks) {
            reader.masked_looks.insert(id, look);
        }
        let leaf_id = leaf.id;
        n.appearance = Appearance::basic(black(), black(), 1.0).into();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(leaf, true)));
        let mut paint = TypePaint::default();
        reader.take_type_paint(Some(&mut n), None, &mut paint, &GState::default(), false).expect("within the limits");
        let ([fill], [stroke]) = (paint.under.as_slice(), paint.over.as_slice()) else { panic!("a fill and a stroke: {paint:?}") };
        let art = |n: &Node| n.extras().mask.as_ref().expect("a mask").art.id;
        let kept: HashSet<NodeId> = reader.masked_looks.keys().copied().collect();
        assert_eq!(kept, HashSet::from([leaf_id, art(fill), art(stroke)]));
        assert_eq!(kept.len(), 3);
    }

    /// The opacity mask of a compound clipping path with type, whose art has a look kept, goes on an object with a mask of
    /// its own. That mask goes on a group around the art, so that it stays where the look takes the art's place.
    #[test]
    fn a_mask_over_an_objects_own_keeps_the_look_of_its_art() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut path = || Node::path(reader.doc.alloc_id(), square.clone(), Default::default());
        let (mut n, own, art, look) = (path(), path(), path(), path());
        reader.masked_looks.insert(art.id, look);
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(own, true)));
        reader.add_mask(&mut n, &OpacityMask::new(art, true)).expect("within the limits");
        let art = n.extras().mask.as_ref().expect("a mask").art.clone();
        let Some([held]) = art.children().map(Vec::as_slice) else { panic!("a group of one: {art:#?}") };
        assert!(art.extras().mask.is_some() && held.extras().mask.is_none(), "{art:#?}");
        assert!(reader.masked_looks.contains_key(&held.id), "{art:#?}");
        assert_eq!(reader.masked_looks.len(), 2);
    }

    /// A group of type and paths in a compound path that the type doesn't clip with is taken apart, so it has no look kept.
    /// A group of type alone stays, with its look.
    #[test]
    fn groups_that_a_compound_path_takes_its_paths_out_of_have_no_look_kept() {
        let mut reader = Reader::new(&[]);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut group = |paths: usize| {
            let text = NodeKind::Text(Box::new(TextObject::point(Point::ORIGIN, "Hi", Default::default())));
            let mut members = vec![Arc::new(Node::new(reader.doc.alloc_id(), text))];
            members.extend((0..paths).map(|_| Arc::new(Node::path(reader.doc.alloc_id(), square.clone(), Default::default()))));
            let n = Node::group(reader.doc.alloc_id(), members);
            reader.masked_looks.insert(n.id, Node::path(reader.doc.alloc_id(), square.clone(), Default::default()));
            n
        };
        let (mixed, of_type) = (group(1), group(0));
        let whole = of_type.id;
        let (made, _) = reader.compound_beside_type(vec![mixed, of_type], &[], &GState::default(), None, false).expect("within the limits");
        assert_eq!(reader.masked_looks.keys().copied().collect::<Vec<_>>(), [whole]);
        let made = made.expect("a group");
        assert!(made.children().is_some_and(|c| c.iter().any(|c| c.id == whole)), "{made:#?}");
    }

    #[test]
    fn a_self_crossing_clip_keeps_its_exact_intersection_past_the_depth_limit() {
        // The shared boolean #5478 winding-recovery fixture.
        let polygon = |id, points: &[(f64, f64)]| {
            let points: Vec<craft_geom::Point> = points.iter().copied().map(Into::into).collect();
            Node::path(NodeId(id), PathData::single(craft_geom::SubPath::polyline(&points, true)), Default::default())
        };
        let a = polygon(1, &[(3.0, 1.0), (3.0, 3.0), (0.0, 1.0)]);
        let b = polygon(2, &[(3.0, 0.0), (0.0, 2.0), (3.0, 2.0), (0.0, 0.0), (0.0, 1.0)]);
        let (combined, clipping) = Reader::new(&[]).clip_first(vec![a, b], &[0, 1], false, vectorcraft_doc::MAX_DEPTH - 1).unwrap();
        assert!(clipping);
        let [clip] = combined.as_slice() else { panic!("expected one combined clip") };
        let area = craft_pathops::area(clip.path_data().unwrap(), FillRule::NonZero);
        assert!((area - 1.125).abs() < 1e-6, "expected exact shared area, got {area}");
    }
}
