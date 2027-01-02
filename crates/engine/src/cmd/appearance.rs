//! The Appearance panel: fill and stroke items, the active item that paint, stroke, gradient,
//! transparency and effect edits target, live effects, Clear / Reduce to Basic, and the
//! Eyedropper's appearance copy.
//!
//! **Item targeting.** Commands that edit a fill or stroke take `item?`: a paint-order index into
//! the appearance stack (`items[0]` is painted first, the bottom row of the panel). Omitted, they
//! edit the Appearance panel's active item (`appearance.setActiveItem`) when one is set for the
//! current selection and no `ids` are given, else the topmost fill or stroke; `null` always means
//! the topmost one. A targeted item lives in the selected objects' own stacks (a group's own fill,
//! not its contents'), so item edits apply to the selected objects themselves.
//!
//! **Object or contents.** The `appearance.*` and `effect.*` commands edit the stacks of the
//! selected objects themselves (`target: "object"`, the default; with `ids`, layers too) or, with
//! `target: "contents"`, of the painted objects inside the selected groups, layers and blends. A group's or
//! layer's own fills and strokes paint its members' geometry and its effects apply to them as one
//! piece; the Contents row (type: Characters) is the slot that says which of its fills and strokes
//! paint below the members and which above ([`Appearance::contents_at`], moved by
//! `appearance.moveItem {from: "contents"}`). An image's own fills and strokes paint only the
//! shape that a Convert to Shape or Outline Object effect on them gives them, below or above the
//! image as its Contents row says; new ones go right below that row.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use craft_geom::{Affine, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::appearance::SharedStack;
use vectorcraft_doc::text::{TypeChanges, TypeStyles};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, FillLayer, Node, NodeKind, ParaStyle, StrokeLayer, TransformedMasks};
use vectorcraft_tools::builder::{edges, faces, is_live_paint};

use super::edit::{outermost, selected_roots, selection_roots};
use super::graph::{both_kinds, top_overprint_changed};
use super::opacitymask::percent;
use super::paint::paint_from;
use super::{AppearanceAttrs, EyedropperAttrs, FillAttrs, StrokeAttrs};
use super::{
    CommandSpec, NodeId, ObjectKinds, Result, Session, bad, check_numbers, check_switches, cmd, has_doc, ids_param, index, leaf_targets,
    object_param, ok, paint_targets, switch_or, targets, u64_req,
};
use crate::{DocState, EngineError};

/// The Appearance panel's commands: fills and strokes, their order and copies, and the active item.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "appearance.addFill",
            "Add New Fill",
            ["Window", "Appearance"],
            Some("Cmd+/"),
            "{ids?|id?, target?: \"object\"|\"contents\"} add a fill on top of each selected object's own stack, on an image right below its Contents row, with its top fill's paint (type without one: its characters' fill; else the default fill). In the contents of a Live Paint group the fill goes on its faces only, and its hidden source paths, like every contents edit, are left as they are. With a fill row active (appearance.setActiveItem), no `ids`, no `id` and no `target: \"contents\"`, the new fill takes that row's paint, goes right above it, and becomes the active row; appearance.duplicateItem copies a whole row. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, what the edit changes, and the row it adds when that row becomes the line's topmost visible row of its kind)",
            has_doc,
            |s, p| add_item(s, p, true)
        ),
        cmd!(
            "appearance.addStroke",
            "Add New Stroke",
            ["Window", "Appearance"],
            Some("Cmd+Alt+/"),
            "{ids?|id?, target?} add a stroke on top of each selected object's own stack, on an image right below its Contents row, with its top stroke's paint (else the default stroke) and that stroke's weight when it has paint, at least 1 pt. In the contents of a Live Paint group the stroke goes on its edges only, and its hidden source paths are left as they are. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, what the edit changes, and the row it adds when that row becomes the line's topmost visible row of its kind)",
            has_doc,
            |s, p| add_item(s, p, false)
        ),
        cmd!(
            "appearance.clear",
            "Clear Appearance",
            ["Window", "Appearance"],
            None,
            "{ids?|id?, target?} leave each object one empty fill and stroke (None; a group none of its own; in the contents of a Live Paint group, a face one empty fill and an edge one empty stroke) and reset its opacity and blend mode. On a path directly in a graph series (a series group's id stands for those paths and the group), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke and the object's opacity and blend mode (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind",
            has_doc,
            clear_appearance
        ),
        cmd!(
            "appearance.reduceToBasic",
            "Reduce to Basic Appearance",
            ["Window", "Appearance"],
            None,
            "{ids?|id?, target?} keep only one visible fill and stroke (without ids: the Appearance panel's active row in place of the topmost one of its kind; else the topmost), without their own opacity, blend mode or effects (a group keeps no rows it lacked; in the contents of a Live Paint group, a face keeps only the fill and an edge only the stroke), and drop the object's effects. On a path directly in a graph series (a series group's id stands for those paths and the group), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, only what the edit changes)",
            has_doc,
            reduce_basic
        ),
        cmd!(
            "appearance.setItem",
            "Appearance Item",
            [],
            None,
            "{index: paint-order item index, ids?|id? (default: the selection), typePaths?: bool (requires ids or id: the fills and strokes of the type paths of that area type or type on a path, not its characters'; type that is hidden or locked is an error; index is then a row of the first type path), target?: \"object\"|\"contents\", opacity?: 0..100, blend?: name, visible?: bool, weight?: pt (strokes), color?|none?|swatch?|pattern?|gradient? (as paint.setFill), patternMatrix?: [a,b,c,d,e,f], tint?: 0..100, keepModel?: bool (all three as paint.setFill), aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} edit one fill/stroke of each target object's own appearance stack (with type paths selected (select.typePath) and no ids, of each type path's own fills and strokes: index names the first listed type path's row, matched by kind and rank in paint order in each other path, skipping paths without that row; a missing first row is an error). Invalid blend mode names and non-string blends are errors before editing any target; a null blend counts as omitted. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels; when their rows differ, `index` needs `aligned` and is a row of the backmost one), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, what the edit changes, and the paint, weight, opacity and blend mode it writes to the line's topmost visible row)",
            has_doc,
            set_item
        ),
        cmd!(
            "appearance.removeItem",
            "Remove Item",
            [],
            None,
            "{index | indices: [..] (paint-order item indices), ids?|id?, target?, aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} remove those fills/strokes from each target object's own stack. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels; when their rows differ, the indices need `aligned` and are rows of the backmost one), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, only what the edit changes)",
            has_doc,
            remove_item
        ),
        cmd!(
            "appearance.addEffect",
            "Add Effect",
            [],
            None,
            "{…as effect.apply} same as effect.apply (an alias): {effect: id, params?: {…}, puckerBloatAmount?: \"full\" (A Pucker & Bloat always takes its amount in full when applied. It refuses values other than full or null. Action set files write this field.), item?: appearance item index|null, ids?, target?, aligned?} → {ids, index, item}",
            has_doc,
            super::effectcmd::apply
        ),
        cmd!(
            "appearance.duplicateItem",
            "Duplicate Item",
            ["Window", "Appearance"],
            None,
            "{index | indices: [..] (paint-order item indices), to?: paint-order index of the copy (with several, of the lowest copy: they land together in their order; default: each right above its item; not with aligned rows of a mixed selection), contents?: count (with `to`: how many items paint below the Contents (Characters) row afterwards; default: it stays between the same items), ids?|id?, target?, aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} copy fills/strokes with their effects, as Alt-dragging rows places them. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels; when their rows differ, the indices need `aligned` and are rows of the backmost one), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, only what the edit changes)",
            has_doc,
            duplicate_item
        ),
        cmd!(
            "appearance.moveItem",
            "Reorder Appearance Item",
            [],
            None,
            "{from: paint-order item index | \"contents\", indices?: [..] (several items instead of from: they move as one block in their order, the lowest landing at `to`; a block landing next to the Contents row keeps its lowest item's side), to, contents?: count, ids?|id?, target?, aligned?: bool (refused when the targets' appearances differ, or differ from that of a graph design's art given first)} move fill/stroke `from` to paint-order index `to`; on a group, layer or type the Contents (Characters) row stays between the same items (a moved item landing next to it keeps its side) unless `contents` says how many items paint below it afterwards. from \"contents\": move that row so `to` items paint below the members (characters) and the rest above. On a path directly in a graph series (a series group's id stands for those paths, except with from \"contents\", which moves the group's own row), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels; moving rows of such a group whose members' rows differ is an error), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, only what the edit changes) → {index: where the item landed | contents: the row's slot}",
            has_doc,
            move_item
        ),
        cmd!(
            "appearance.copyFrom",
            "Eyedropper",
            [],
            None,
            "{source: id, at?: byte offset of the character of type `source` that gives its attributes (those of the character and its paragraph, the fill and the stroke; default: the first run and the first paragraph; not with `reverse`; without `append`, `source` then takes them too when it is a target: its other characters and paragraphs change, and its own rows, effects and transparency stay), ids?, pickUp?, apply? (trees as eyedropper.setOptions, merged over the Eyedropper Options for this call), reverse?: bool, append?: bool, defaultsOnly?: bool} copy the attributes both picked up and applied (by default the whole appearance stack (except selected type with an active object paint row), opacity and blend mode, and from type to type the character and paragraph attributes using effective character dimensions while preserving target transforms) from `source` to `ids` (when `ids` is omitted: highlighted characters while editing type, after Select All in a frame of threaded text the text of the story's frames, leaving out `source` without `at`, otherwise the object selection; highlighted characters reject enabled non-neutral object transparency), the fill, stroke and weight also to the paint defaults; a copy of some fill or stroke attributes without append onto the selection writes each selected object's focal fill and stroke: the active Appearance row (appearance.setActiveItem) where it is a row of that kind (in the other selected objects, the row equal to it, else the row at the same place), else the topmost row of that kind (always for a selected group's members and on a part of a graph, whose topmost rows the graph keeps), and leaves the other rows; without append, type takes the paints on its characters, except a kind its own stack has rows of (except on a graph label, whose characters take them without append): a copy of some attributes writes its focal row of that kind and keeps the characters' paint of that kind; a whole copy onto the selection with an active object paint row also writes the focal rows and keeps the characters' paint of the kinds its stack holds; other whole copies from type to type (except onto a graph label) give the characters the fill and stroke of the source's character at `at` (else its first characters) and replace the stack and effects with the source's own, each row on its side of the characters, and those from other objects put the picked rows below the characters of type with rows, which keep no fill or stroke; otherwise type with rows of its own as `source` gives those rows, with its characters' painted fill or stroke for a kind it has no row of; `defaultsOnly` updates only paint defaults and cannot be combined with ids, reverse or append; `reverse` (Alt-click) copies from the first selected object (or ids) onto `source` instead, or with nothing selected what the Eyedropper picked up last (a click without Alt); `append` (Shift+Alt-click) adds the source's fills, strokes and effects on top of each target's stack (from type to type, except onto a graph label, the rows below the source's characters go right below the target's characters); type without rows of its own as `source` gives its object effects, with or without `append`, only to other type, not to a path or a graph label; a whole Live Paint group (selected, in ids, or `source` with `reverse`) takes the fill attributes on its faces and the stroke attributes on its edges (a whole-appearance pick: every fill row on each face and every stroke row on each edge, which keep their rows of the other kind and their effects; `append` adds the source's rows but not its object effects to them), and its hidden source paths keep their paint; a whole Live Paint group picked up (`source`, or selected first with `reverse`) gives its first face's fills with its first edge's strokes above them and the group's own opacity, blend mode and effects; placed gradients land at the same place relative to each target's bounds (defaults: fitted to new art); with an object of a dynamic symbol instance selected by Direct Selection and no ids, reverse, append or defaultsOnly, that object takes the source's fill and stroke (solid, none, gradient or pattern) for this instance only, as the Eyedropper Options allow, and a source that is not a path, compound path or type, or options that pick up neither color, are refused. On a path directly in a graph series, the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke and the object's opacity and blend mode (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, the graph stores, for every label of its kind, the character attributes the pick gives all of its text, its object opacity and blend mode when transparency is applied, and with `append` its topmost visible fill and stroke rows of the kinds it adds; on a graph's axis line, tick mark or radar ring, its topmost visible fill and stroke rows, and when transparency is applied its object opacity and blend mode, for every line of its kind (a pick of some attributes without `append`: what it changes, and the paint, stroke weight, overprint and row transparency it applies to the topmost visible rows; with `append`: only the kinds of row it adds) → {ids, warning? (names the blend modes that characters could not take from a picked fill or stroke. Characters take the opacity and keep their own paint when the pick applies only transparency)}",
            has_doc,
            copy_from
        ),
        cmd!(
            "appearance.setActiveItem",
            "Select Appearance Item",
            [],
            None,
            "{index: paint-order item index in the Layers target's stack or the first selected object's stack (with type paths selected, its type path's stack) | null} make that fill/stroke row the target of the paint.setFill/setStroke, stroke.set/setAdvanced, paint.editGradient/setGradientGeom and transparency.set calls that omit `item`, and effect.* calls only for ordinary object selections (effect edits on selected type paths are unsupported); a fill row brings the Fill proxy forward, a stroke row the Stroke proxy. null or any selection change clears it. A row set or cleared outside a drag's preview stays set or cleared when the preview is replaced or canceled → {index}",
            |s| {
                let st = s.active().ok_or("no document open")?;
                if st.selection.subjects().is_empty() { Err("nothing selected".into()) } else { Ok(()) }
            },
            set_active_item
        ),
        cmd!(
            "appearance.showAllHidden",
            "Show All Hidden Attributes",
            ["Window", "Appearance"],
            None,
            "{ids?|id?, target?} make every hidden fill, stroke and effect (the object's and each item's) of each selected object visible again; errors when nothing is hidden. On a path directly in a graph series (a series group's id stands for those paths and the group), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind (of a line, only what the edit changes) → {ids}",
            has_doc,
            show_all_hidden
        ),
        cmd!(
            "appearance.targetContents",
            "Target Contents",
            [],
            None,
            "{ids?|id?, target?: \"object\"|\"contents\", displayed?: bool (default false; cannot accompany `ids`, `id` or `target: \"contents\"`)} \
             select the members of the selected groups and layers (or `ids`). With `displayed: true`, select the members of the objects whose \
             stacks the Appearance panel shows, scoped to isolation, as when double-clicking its Contents row. Errors if no member can be selected → {ids}",
            has_doc,
            target_contents
        ),
        cmd!(
            "appearance.transfer",
            "Move Appearance",
            [],
            None,
            "{source: id, target: id, copy?: bool} give `target` (a layer, group or object) the appearance (fills, strokes, effects) and transparency (opacity, blend mode, isolation, knockout) of `source`, as dragging a target circle onto another in the Layers panel does; the source is left with a cleared appearance (as appearance.clear) unless `copy` (Alt-drag). Opacity masks stay; placed gradients keep their place relative to each object's bounds. On a path directly in a graph series (a series group's id stands for those paths; as `source`, when the group has no effect, opacity, blend mode, isolation, knockout or style link of its own, the topmost one is read and a move clears them all; as `target` each takes the appearance and the group is cleared, a `source` among them keeps its look, and a `source` that is the group's only path is an error), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke and the object's opacity and blend mode (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind → {source, target}",
            has_doc,
            transfer
        ),
    ]
}

/// The Appearance panel's active row, remembered for the selection it was chosen in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveItem {
    doc: u64,
    /// Immutable subjects shared by the panel, previews, scopes and history steps.
    objects: Arc<[NodeId]>,
    owner: NodeId,
    index: usize,
    /// Whether the row belongs to the selected type paths rather than their text objects.
    type_paths: bool,
}

pub(crate) fn selected_appearance_owner<'a>(st: &'a crate::DocState, node: &'a Node) -> &'a Node {
    if st.selection.target == Some(node.id) { node } else { super::appearance_owner(&st.doc, node) }
}

impl DocState {
    fn appearance_subject(&self, id: NodeId) -> Option<&Node> {
        let node = self.doc.node(id)?;
        Some(if self.selection.is_type_paths() { node } else { selected_appearance_owner(self, node) })
    }

    /// Resolves the selected object `id` for Export 3D Object and Expand as Wireframes. A path first stands for its
    /// compound path. The Layers target circle keeps that object. Otherwise, the outermost compound takes its place
    /// when its 3D effect draws solids ([`vectorcraft_render::effects::exports_three_d`]).
    pub fn three_d_subject(&self, id: NodeId) -> Option<&Node> {
        let whole = |id| super::path::compound_or_self(&self.doc, id);
        let own = self.doc.node(whole(id))?;
        if self.selection.target.is_some_and(|target| whole(target) == own.id) {
            return Some(own);
        }
        let owner = super::appearance_owner(&self.doc, own);
        Some(if vectorcraft_render::effects::exports_three_d(owner) { owner } else { own })
    }

    /// The distinct stacks listed by the Appearance panel, in selection order. A selected
    /// descendant is omitted when its ancestor is also an edit target, unless the ancestor
    /// delegates its row edits to that graph member. Type paths keep their own selected stacks,
    /// and layers selected by id keep theirs.
    pub(crate) fn appearance_selection(&self) -> impl Iterator<Item = &Node> {
        let subjects = self.selection.subjects();
        let type_paths = self.selection.is_type_paths();
        let own_stacks = !type_paths && self.draws_own_stacks();
        // With as many roots as subjects, no subject is a layer or inside another one, and each lists its own stack.
        let list_all = subjects.len() < 2 || type_paths || (own_stacks && selection_roots(self).len() == subjects.len());
        let mut targets = (!list_all).then(|| {
            let owners = appearance_owners(self, &selection_roots(self));
            let member_targets = if owners.len() < subjects.len() { rowless_series_marks(&self.doc, &owners) } else { vec![] };
            // The selection's roots leave out layers; a sublayer selected with its parent is left out too.
            let layers: Vec<_> = subjects.iter().copied().filter(|id| self.doc.node(*id).is_some_and(Node::is_layer)).collect();
            let layers = if layers.is_empty() { layers } else { outermost(&self.doc, layers) };
            owners.into_iter().chain(member_targets).chain(layers).collect::<HashSet<_>>()
        });
        let stack = move |id: &NodeId| if own_stacks { self.doc.node(*id) } else { self.appearance_subject(*id) };
        subjects.iter().filter_map(stack).filter(move |node| targets.as_mut().is_none_or(|ids| ids.remove(&node.id)))
    }

    /// The first stack of [`Self::appearance_selection`]. A first subject that draws with its own stack
    /// and has no selected ancestor is listed first, read without finding the selection's roots.
    fn first_appearance_subject(&self) -> Option<&Node> {
        let subjects = self.selection.subjects();
        let first = self.appearance_subject(*subjects.first()?)?;
        if subjects.len() == 1 || self.selection.is_type_paths() {
            return Some(first);
        }
        let inside_a_subject = || self.doc.ancestry(first.id).is_none_or(|a| a.iter().rev().skip(1).any(|id| subjects.contains(id)));
        if first.id == subjects[0] && !inside_a_subject() {
            return Some(first);
        }
        self.appearance_selection().next()
    }
}

/// The corresponding row in another stack, falling back to the same index as paint edits do.
pub(super) fn aligned_row(first: &Appearance, other: &Appearance, index: usize) -> usize {
    if std::ptr::eq(first, other) { index } else { shared_stack(first, other).item_in(index, 1).unwrap_or(index) }
}

impl Session {
    /// Whether the selected object whose stack the panel displays can anchor aligned row edits.
    pub fn can_edit_aligned_appearance_rows(&self) -> bool {
        const C: &str = "appearance.setItem";
        let params = json!({"aligned": true});
        row_targets(self, &params, C).is_ok_and(|ids| !ids.is_empty() && design_reference(self, &params, &ids, C).is_ok())
    }

    /// Capture the effect list and target parameters for an edit, including the active row's fallback.
    pub fn appearance_effect_target(&self, params: &Value) -> Option<(Value, &[vectorcraft_doc::Effect])> {
        const C: &str = "effect.setParams";
        let mut ids = edit_targets(self, params, C).ok()?;
        let item = item_target(self, params, C).ok()?;
        let anchor = item.effect_anchor(self, params, &ids);
        let of = aligned_effect_reference(self, params, &ids, item, C).ok()?;
        let own = *ids.get(anchor)?;
        let node = self.active()?.doc.node(of.unwrap_or(own))?;
        let at = item.effect_anchor_item(&node.appearance, C).ok()?;
        let effects = node.appearance.effects_at(at)?;
        ids.swap(0, anchor);
        let ids: Vec<u64> = with_reference(of, &ids).into_iter().map(|id| id.0).collect();
        let aligned = match item {
            ItemTarget::Item { aligned, .. } => aligned,
            ItemTarget::Top => aligned(params, C).ok()?,
        };
        let mut target = json!({"ids": ids, "item": at, "aligned": aligned});
        if at.is_some() && matches!(item, ItemTarget::Item { explicit: false, .. }) {
            target["itemFallback"] = json!(true);
        }
        Some((target, effects.as_slice()))
    }

    /// The object whose Appearance stack is shown for a selected subject. A targeted layer or
    /// object keeps its own stack, and a selected type path belongs to its own text object.
    /// Selecting a compound's member shows the stack that draws it.
    pub fn appearance_subject(&self, id: NodeId) -> Option<&Node> {
        self.active()?.appearance_subject(id)
    }

    /// The distinct stacks listed by the Appearance panel, in selection order. A selected
    /// descendant is omitted when its ancestor is also an edit target, unless the ancestor
    /// delegates its row edits to that graph member. Type paths keep their own selected stacks,
    /// and layers selected by id keep theirs.
    pub fn appearance_selection(&self) -> impl Iterator<Item = &Node> {
        self.active().into_iter().flat_map(DocState::appearance_selection)
    }

    /// The appearance owner whose stack supplies the panel's row indices.
    pub fn first_appearance_subject(&self) -> Option<&Node> {
        self.active()?.first_appearance_subject()
    }

    /// The active fill or stroke in the first subject's appearance owner or selected type path.
    pub fn appearance_item(&self) -> Option<usize> {
        let a = self.active_appearance_item.as_ref()?;
        let st = self.active()?;
        if st.uid != a.doc || st.selection.subjects() != a.objects.as_ref() || st.selection.is_type_paths() != a.type_paths {
            return None;
        }
        let n = self.first_appearance_subject()?;
        // A selected type path's rows are its stored fills and strokes; the selection keeps only
        // type that has a type path, so its geometry is not rebuilt here.
        let len = match &n.kind {
            NodeKind::Text(t) if a.type_paths => t.type_path_paint.as_deref().map_or(0, |ap| ap.items.len()),
            _ if a.type_paths => return None,
            _ => n.appearance.items.len(),
        };
        (a.owner == n.id && a.index < len).then_some(a.index)
    }

    /// The active Appearance row's opacity and blend mode, read from the first selected object's
    /// stack or its type path's own stack while type paths are selected. None without an active row.
    pub fn appearance_item_transparency(&self) -> Option<(f32, BlendMode)> {
        let st = self.active()?;
        let n = self.first_appearance_subject()?;
        let shape = st.selection.is_type_paths().then(|| super::typepath::shape_of(n)).flatten();
        let n = if st.selection.is_type_paths() { shape.as_ref()? } else { n };
        let it = n.appearance.items.get(self.appearance_item()?)?;
        Some((it.opacity(), it.blend()))
    }

    /// Make item `index` of the first selected object's stack the active item again, as Undo does for the row a
    /// restored gradient mark was selected on, including a selected type path. Nothing changes without that row.
    pub(crate) fn reactivate_appearance_item(&mut self, index: usize) {
        let Some(st) = self.active() else { return };
        let Some(node) = self.first_appearance_subject() else { return };
        let objects: Arc<[NodeId]> = st.selection.subjects().into();
        let type_paths = st.selection.is_type_paths();
        let shape = type_paths.then(|| super::typepath::shape_of(node)).flatten();
        let Some(n) = (if type_paths { shape.as_ref() } else { Some(node) }) else { return };
        if index < n.appearance.items.len() {
            self.active_appearance_item = Some(ActiveItem { doc: st.uid, objects, owner: node.id, index, type_paths });
        }
    }

    /// Restore a history row and bring its owning object or type path paint kind forward.
    pub(crate) fn restore_appearance_item(&mut self, item: Option<ActiveItem>) {
        let type_paths = item.as_ref().is_some_and(|row| row.type_paths);
        self.active_appearance_item = item;
        if let Some(index) = self.appearance_item()
            && let Some(row) = self.first_appearance_subject().and_then(|n| match &n.kind {
                NodeKind::Text(t) if type_paths => t.type_path_paint.as_deref()?.items.get(index),
                _ => n.appearance.items.get(index),
            })
        {
            self.fill_active = row.is_fill();
        }
    }

    /// Keep the active row's original position when a preview edit that moved it is dropped.
    pub(crate) fn remember_preview_appearance_remap(&mut self, before: Option<ActiveItem>) {
        let after = self.active_appearance_item.clone();
        if before.is_some()
            && let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut())
        {
            match &mut it.active_appearance_item {
                Some(row) if row.after == before => row.after = after,
                row => *row = Some(crate::interaction::PreviewAppearanceItem { before, after }),
            }
        }
    }

    /// Re-point the active item after an edit of `ids` changed its stack (`None` drops it). Edits
    /// of other objects leave it alone.
    fn remap_appearance_item(&mut self, baseline: &std::sync::Arc<Document>, ids: &[NodeId], f: impl FnOnce(usize) -> Option<usize>) {
        // A multi-object command may leave the selected object's stack untouched. Apply the
        // same guard to remapping and history, including when no row is currently active.
        let changed = self.active().is_some_and(|st| {
            !std::sync::Arc::ptr_eq(baseline, &st.doc)
                && self.first_appearance_subject().is_some_and(|after| {
                    ids.contains(&after.id) && baseline.node_uncached(after.id).is_some_and(|before| before.appearance != after.appearance)
                })
        });
        // A wholly unchanged command still performs its existing panel-only reset.
        let panel_only = self.active().is_some_and(|st| std::sync::Arc::ptr_eq(baseline, &st.doc));
        if (changed || panel_only)
            && let Some(a) = &mut self.active_appearance_item
            && !a.type_paths
            && ids.contains(&a.owner)
        {
            let before = changed.then(|| a.clone());
            match f(a.index) {
                Some(i) => a.index = i,
                None => self.active_appearance_item = None,
            }
            self.remember_preview_appearance_remap(before);
        }
        if changed && let Some(st) = self.active_mut() {
            if let Some(it) = st.interaction.as_mut() {
                it.appearance_rows_changed = true;
            } else if let Some(e) = st.history.undo.last_mut() {
                e.appearance_item_changed = true;
                e.appearance_item_remaps = e.appearance_item_remaps.saturating_add(1);
            }
        }
    }
}

/// Which fill or stroke of an appearance stack an edit changes (the `item` param).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemTarget {
    /// The topmost fill or stroke (for effects: the object-level effects).
    Top,
    /// Item `index`. `explicit`: named by the `item` param, so it must exist and be of the edited
    /// kind; otherwise it is the panel's active item, which applies only where it fits. A captured
    /// active row in an effect dialog keeps the fallback, but takes its anchor from named IDs.
    /// `aligned`:
    /// `index` is a row of one target's stack ([`ItemTarget::anchor`]), and each other target edits
    /// the item equal to it there ([`ItemTarget::per_target`]): the active item always is, an
    /// explicit one with `aligned: true`. `listed`: that target is the first selected object, whose
    /// rows the Appearance panel lists, as for the active item and an aligned one without `ids` or
    /// `id`; otherwise it is the first target. `contents` lets a selected member anchor its own stack.
    Item { index: usize, explicit: bool, aligned: bool, listed: bool, contents: bool },
}

/// Parse the `item` param of `cmd` (see the module docs).
pub(crate) fn item_target(s: &Session, p: &Value, cmd: &str) -> Result<ItemTarget> {
    item_target_at(s, p, "item", cmd)
}

/// [`item_target`] read from param `key` (e.g. `fromItem`).
pub(crate) fn item_target_at(s: &Session, p: &Value, key: &str, cmd: &str) -> Result<ItemTarget> {
    let aligned = aligned(p, cmd)?;
    let fallback = cmd == "effect.setParams" && switch_or(p, "itemFallback", false, cmd)?;
    // Read `target` whatever names the objects, so that a bad one is refused with `ids` or `id` too.
    let contents = targets_contents(p)?;
    if fallback && (!aligned || !names_objects(p) || p.get(key).and_then(Value::as_u64).is_none()) {
        return Err(bad(cmd, "`itemFallback` requires aligned targets named by ID and an appearance item index"));
    }
    match p.get(key) {
        Some(Value::Null) => Ok(ItemTarget::Top),
        Some(v) => v
            .as_u64()
            .map(|i| ItemTarget::Item { index: index(i), explicit: !fallback, aligned, listed: aligned && !names_objects(p), contents })
            .ok_or_else(|| bad(cmd, format!("`{key}` must be an appearance item index (paint order) or null"))),
        // The active item is a row of the first selected object's own stack.
        None if p.get("ids").is_some() || p.get("id").is_some() || contents => Ok(ItemTarget::Top),
        None => {
            // A row of a graph design's art in a series stands for nothing: the commands leave that art out.
            let active = s.appearance_item().zip(s.active_appearance_item.as_ref());
            let row = active.filter(|(_, row)| s.active().is_some_and(|st| !super::graph::is_design_art(&st.doc, row.owner)));
            Ok(row.map_or(ItemTarget::Top, |(index, _)| ItemTarget::active(index)))
        }
    }
}

/// Do a command's params `p` name its objects (a non-null `ids` or `id`) instead of taking the selection?
fn names_objects(p: &Value) -> bool {
    ["ids", "id"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()))
}

/// Are the rows and effects of `p` `aligned` ones of the first selected object, as `p` names no objects?
fn uses_listed_anchor(p: &Value) -> bool {
    p.get("aligned").and_then(Value::as_bool) == Some(true) && !names_objects(p)
}

/// Where among `ids`, the targets of an edit with params `p`, the object whose stack the edit's `aligned` rows and
/// effects are in is: the first selected object's without `ids` or `id` ([`listed_at`]), else the first target.
pub(crate) fn aligned_anchor(s: &Session, p: &Value, ids: &[NodeId]) -> usize {
    if uses_listed_anchor(p) { listed_at(s, ids, targets_contents(p).unwrap_or_default()).unwrap_or(0) } else { 0 }
}

/// Where among `ids` the object whose rows the Appearance panel lists is (the first selected object, or the compound
/// that draws it). For Contents edits, a directly targeted first selected object takes precedence.
/// When the listed object contains the targets, its backmost target in paint order counts.
pub(crate) fn listed_at(s: &Session, ids: &[NodeId], contents: bool) -> Option<usize> {
    let (st, first) = (s.active()?, s.first_appearance_subject()?);
    if contents
        && let Some(subject) = st.selection.subjects().first()
        && let Some(at) = ids.iter().position(|id| id == subject)
    {
        return Some(at);
    }
    if let Some(at) = ids.iter().position(|id| *id == first.id) {
        return Some(at);
    }
    ids.iter()
        .enumerate()
        .filter_map(|(at, id)| {
            let path = st.doc.index_path(*id)?;
            st.doc.ancestry_at(&path)?.contains(&first.id).then_some((path, at))
        })
        .min()
        .map(|(_, at)| at)
}

/// Require a target of the first selected object when an aligned index is read from its stack.
fn check_listed_anchor(s: &Session, ids: &[NodeId], contents: bool, required: bool) -> Result<()> {
    if required && listed_at(s, ids, contents).is_none() && !s.doc()?.selection.subjects().is_empty() {
        return Err(EngineError::Other("the first selected appearance object must be a target or contain a target for an aligned edit".into()));
    }
    Ok(())
}

impl ItemTarget {
    /// The Appearance panel's active item: row `index` of the first selected object's stack.
    pub(crate) fn active(index: usize) -> Self {
        ItemTarget::Item { index, explicit: false, aligned: true, listed: true, contents: false }
    }

    /// Require the displayed row's owner when the caller explicitly requests alignment.
    pub(super) fn check_anchor(self, s: &Session, p: &Value, ids: &[NodeId]) -> Result<()> {
        if let ItemTarget::Item { listed: true, contents, .. } = self {
            check_listed_anchor(s, ids, contents, uses_listed_anchor(p))?;
        }
        Ok(())
    }

    /// Returns the objects a fill or stroke edit changes: their own stacks when an item is
    /// targeted, else the painted leaves ([`paint_targets`]). With `target: "contents"`, plain
    /// groups, layers and blends expand, and directly selected members retain their own stacks.
    pub(crate) fn targets(self, s: &Session, p: &Value) -> Result<Vec<NodeId>> {
        match self {
            ItemTarget::Top if targets_contents(p)? => appearance_targets(s, p),
            ItemTarget::Top => paint_targets(s, p),
            ItemTarget::Item { .. } => appearance_targets(s, p),
        }
    }

    /// [`ItemTarget::targets`] of a fill (`fill`) or a stroke edit: on the topmost fill or stroke, a
    /// Live Paint group stands for its faces in a fill edit and for its edges in a stroke edit
    /// ([`super::paint::live_paint_parts_skipped`]); an item edit with `target: "contents"` leaves out
    /// the parts of the other kind the same way ([`contents_skipped`]).
    pub(crate) fn targets_for(self, s: &Session, p: &Value, fill: bool) -> Result<Vec<NodeId>> {
        Ok(self.targets_and_skipped(s, p, fill)?.0)
    }

    /// [`ItemTarget::targets_for`], and whether it left out any object inside a Live Paint group: a
    /// group with no part of the edited kind was still given or selected, so the edit does not go
    /// to new art.
    pub(crate) fn targets_and_skipped(self, s: &Session, p: &Value, fill: bool) -> Result<(Vec<NodeId>, bool)> {
        let mut ids = self.targets(s, p)?;
        // An item edit of the contents of a Live Paint group goes to its parts of the edited kind too.
        let skipped = if self == ItemTarget::Top && !targets_contents(p)? {
            super::paint::live_paint_parts_skipped(&s.doc()?.doc, &super::targets(s, p)?, fill)
        } else {
            contents_skipped(s, p, fill)?
        };
        let before = ids.len();
        ids.retain(|id| !skipped.contains(id));
        self.check_anchor(s, p, &ids)?;
        // A contents edit already leaves hidden source paths out of `ids`, so `skipped` is checked on its own too.
        let skipped_any = ids.len() != before || !skipped.is_empty();
        Ok((ids, skipped_any))
    }

    /// The target of a fill (`fill`) or stroke edit: the panel's active item stands only for edits
    /// of its own kind, so a fill row leaves stroke edits on the topmost stroke of the painted
    /// leaves (as without an active item) and vice versa. Explicit items are kept (and checked).
    pub(crate) fn of_kind(self, s: &Session, fill: bool) -> Self {
        let ItemTarget::Item { index, explicit: false, .. } = self else { return self };
        let fits = s.first_appearance_subject().and_then(|n| n.appearance.items.get(index)).is_some_and(|it| it.is_fill() == fill);
        if fits { self } else { ItemTarget::Top }
    }

    /// This target for each of `ids` (in their order): an aligned item (a row of the first
    /// target's stack, or for the active item of the first selected object's, see
    /// [`ItemTarget::anchor`]) is, in each other target, the item equal to it there (see
    /// [`SharedStack`]), each target matched against that stack on its own, whatever the other
    /// targets have. An explicit aligned edit skips targets without an equal row. An implicit
    /// active-row edit falls back to the same index.
    pub(crate) fn per_target(self, s: &Session, ids: &[NodeId]) -> Vec<Option<ItemTarget>> {
        self.each_target(s, ids).collect()
    }

    /// [`ItemTarget::per_target`], one target at a time: a caller that stops at the first answer
    /// matches only the targets it reads against the anchor's stack.
    pub(crate) fn each_target<'a>(self, s: &'a Session, ids: &'a [NodeId]) -> impl Iterator<Item = Option<ItemTarget>> + 'a {
        let anchor = match self {
            ItemTarget::Item { aligned: true, .. } if ids.len() >= 2 => s.active().and_then(|st| {
                let k = self.anchor(s, ids);
                Some((&st.doc, k, ids.get(k).and_then(|id| st.doc.node(*id))?))
            }),
            _ => None,
        };
        ids.iter().enumerate().map(move |(j, id)| {
            let (ItemTarget::Item { index, explicit, listed, contents, .. }, Some((d, k, first))) = (self, anchor) else { return Some(self) };
            match d.node(*id) {
                Some(n) if j != k => {
                    let at = shared_stack(&first.appearance, &n.appearance).item_in(index, 1);
                    at.map(|index| ItemTarget::Item { index, explicit, aligned: true, listed, contents }).or((!explicit).then_some(self))
                }
                _ => Some(self),
            }
        })
    }

    /// [`ItemTarget::per_target`], with an explicit aligned item a row of the stack of `of` (see [`design_reference`]),
    /// which is not among `ids`, when there is one: each target edits the item equal to it there, and a target without
    /// an equal item is left out (`None`).
    pub(crate) fn per_target_of(self, s: &Session, of: Option<NodeId>, ids: &[NodeId]) -> Vec<Option<ItemTarget>> {
        self.each_target_of(s, of, ids).collect()
    }

    /// [`ItemTarget::per_target_of`], one target at a time (see [`ItemTarget::each_target`]).
    pub(crate) fn each_target_of<'a>(self, s: &'a Session, of: Option<NodeId>, ids: &'a [NodeId]) -> impl Iterator<Item = Option<ItemTarget>> + 'a {
        let reference = match self {
            ItemTarget::Item { index, explicit: true, aligned: true, listed, contents } => {
                s.active().map(|st| &st.doc).and_then(|d| Some((d, d.node(of?)?, index, listed, contents)))
            }
            _ => None,
        };
        let own = reference.is_none().then(|| self.each_target(s, ids));
        let shared = reference.map(|(d, r, index, listed, contents)| {
            ids.iter().map(move |id| {
                let index = shared_stack(&r.appearance, &d.node(*id)?.appearance).item_in(index, 1)?;
                Some(ItemTarget::Item { index, explicit: true, aligned: true, listed, contents })
            })
        });
        own.into_iter().flatten().chain(shared.into_iter().flatten())
    }

    /// Where among `ids` (the targets, in paint order) the object whose stack this item is a row of
    /// is: the first selected object (or the compound holding it) for a `listed` item, which need
    /// not paint first ([`listed_at`]); the first target otherwise.
    pub(crate) fn anchor(self, s: &Session, ids: &[NodeId]) -> usize {
        if let ItemTarget::Item { listed: true, contents, .. } = self { listed_at(s, ids, contents).unwrap_or(0) } else { 0 }
    }

    /// Where among `ids` the object whose effect list an effect command with params `p` indexes is: the one whose row
    /// this item is, or for the objects' own effects the one `aligned` effects are in ([`aligned_anchor`]).
    pub(crate) fn effect_anchor(self, s: &Session, p: &Value, ids: &[NodeId]) -> usize {
        if self == ItemTarget::Top { aligned_anchor(s, p, ids) } else { self.anchor(s, ids) }
    }

    /// The item of `ap` a fill (`fill`) or stroke edit changes; `None` = the topmost one.
    pub(crate) fn resolve(self, ap: &Appearance, fill: bool, cmd: &str) -> Result<Option<usize>> {
        match self {
            ItemTarget::Top => Ok(None),
            ItemTarget::Item { index, explicit, .. } => match ap.item_of_kind(Some(index), fill) {
                None if explicit => Err(bad(
                    cmd,
                    match ap.items.get(index) {
                        None => format!("no appearance item {index}"),
                        Some(_) => format!("appearance item {index} is not a {}", if fill { "fill" } else { "stroke" }),
                    },
                )),
                found => Ok(found),
            },
        }
    }

    /// An effect dialog captured the active row and its anchor when it opened.
    pub(super) fn captured_active(self) -> bool {
        matches!(self, ItemTarget::Item { explicit: false, listed: false, .. })
    }

    /// Resolve the reference row of an effect edit. A dialog's captured row must still exist.
    pub(super) fn effect_anchor_item(self, ap: &Appearance, cmd: &str) -> Result<Option<usize>> {
        if let ItemTarget::Item { index, explicit: false, listed: false, .. } = self
            && index >= ap.items.len()
        {
            return Err(bad(cmd, format!("no appearance item {index}")));
        }
        self.effects_item(ap, cmd)
    }

    /// The item whose own effects an effect edit changes; `None` = the object-level effects.
    pub(crate) fn effects_item(self, ap: &Appearance, cmd: &str) -> Result<Option<usize>> {
        match self {
            ItemTarget::Top => Ok(None),
            ItemTarget::Item { index, .. } if index < ap.items.len() => Ok(Some(index)),
            ItemTarget::Item { index, explicit: true, .. } => Err(bad(cmd, format!("no appearance item {index}"))),
            ItemTarget::Item { explicit: false, .. } => Ok(None),
        }
    }
}

/// The stack that `a` and `b` share ([`SharedStack::of`]), which [`ItemTarget::each_target`] and
/// [`ItemTarget::each_target_of`] match each target's rows in.
fn shared_stack(a: &Appearance, b: &Appearance) -> SharedStack {
    #[cfg(test)]
    STACKS_MATCHED.set(STACKS_MATCHED.get() + 1);
    SharedStack::of(&[a, b])
}

#[cfg(test)]
thread_local! {
    /// [`stacks_matched`] of this thread.
    static STACKS_MATCHED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many shared stacks [`shared_stack`] has built on this thread.
#[cfg(test)]
pub(crate) fn stacks_matched() -> u64 {
    STACKS_MATCHED.get()
}

/// Does `p` say its item and effect indices are rows of one target's stack (`aligned`, see
/// [`aligned_anchor`]), which each other target edits where it has them (see [`ItemTarget::per_target`])?
pub(crate) fn aligned(p: &Value, cmd: &str) -> Result<bool> {
    switch_or(p, "aligned", false, cmd)
}

/// Do the appearances of `ids` differ (several objects whose stacks aren't all equal)?
pub(crate) fn appearances_differ(d: &vectorcraft_doc::Document, ids: &[NodeId]) -> bool {
    let mut aps = ids.iter().filter_map(|id| d.node(*id)).map(|n| &n.appearance);
    let Some(first) = aps.next() else { return false };
    aps.any(|a| a != first)
}

/// Indices `idx` of the items of target `anchor` (a position in `ids`) in each of `ids`, with
/// `aligned`: that target's own, and in each other one the items equal to them there (see
/// [`SharedStack`]), each index and each target on its own: an index a target doesn't share with
/// it is left out of that target (never taken as the same index there), whatever the other
/// targets have. Not aligned, or one target: the same indices in each.
pub(crate) fn items_per_target(d: &vectorcraft_doc::Document, ids: &[NodeId], idx: &[usize], aligned: bool, anchor: usize) -> Vec<Vec<usize>> {
    let aps: Option<Vec<&Appearance>> = ids.iter().map(|id| d.node(*id).map(|n| &*n.appearance)).collect();
    match aps.filter(|aps| aligned && aps.len() >= 2) {
        Some(aps) => aps
            .iter()
            .enumerate()
            .map(|(k, ap)| match aps.get(anchor) {
                Some(first) if k != anchor => {
                    let sh = SharedStack::of(&[*first, *ap]);
                    idx.iter().filter_map(|i| sh.item_in(*i, 1)).collect()
                }
                _ => idx.to_vec(),
            })
            .collect(),
        None => vec![idx.to_vec(); ids.len()],
    }
}

/// The art of a graph design in a graph series whose stack the aligned rows of `p` (`aligned: true`) are rows of: the
/// first of the [`appearance_targets`], or the listed one ([`listed_at`]) for a selection edit, when it is such art.
/// The edit leaves that art out ([`without_design_art`]). Without a design reference, the anchor must be among `ids`.
pub(crate) fn design_reference(s: &Session, p: &Value, ids: &[NodeId], cmd: &str) -> Result<Option<NodeId>> {
    let of = design_reference_without_anchor_check(s, p, cmd)?;
    check_listed_anchor(s, ids, targets_contents(p)?, uses_listed_anchor(p) && of.is_none())?;
    Ok(of)
}

/// The [`design_reference`] of an edit that reads no row, such as isolation or knockout: no listed anchor is required.
pub(super) fn design_reference_without_anchor_check(s: &Session, p: &Value, cmd: &str) -> Result<Option<NodeId>> {
    if !aligned(p, cmd)? {
        return Ok(None);
    }
    let all = appearance_targets(s, p)?;
    let d = &s.doc()?.doc;
    let at = if uses_listed_anchor(p) { listed_at(s, &all, targets_contents(p)?) } else { Some(0) };
    Ok(at.and_then(|at| all.get(at)).copied().filter(|id| super::graph::is_design_art(d, *id)))
}

/// Resolve a graph design reference for aligned effects, or require the listed object when
/// alignment was requested for an implicit active row.
pub(super) fn aligned_effect_reference(s: &Session, p: &Value, ids: &[NodeId], item: ItemTarget, cmd: &str) -> Result<Option<NodeId>> {
    if let ItemTarget::Item { explicit: false, .. } = item {
        item.check_anchor(s, p, ids)?;
        Ok(None)
    } else {
        design_reference(s, p, ids, cmd)
    }
}

/// The [`design_reference`] of an edit aimed at an explicit `item`.
pub(crate) fn reference_of(s: &Session, p: &Value, ids: &[NodeId], item: ItemTarget, cmd: &str) -> Result<Option<NodeId>> {
    match item {
        ItemTarget::Item { explicit: true, .. } => design_reference(s, p, ids, cmd),
        _ => Ok(None),
    }
}

/// `ids` after `of` (see [`design_reference`]), when there is one.
pub(crate) fn with_reference(of: Option<NodeId>, ids: &[NodeId]) -> Vec<NodeId> {
    of.into_iter().chain(ids.iter().copied()).collect()
}

/// [`items_per_target`] of `ids`, with the aligned rows `idx` taken from the stack of `of` (see [`design_reference`])
/// when there is one, else from that of target `anchor`: a row a target has no equal of is left out of that target.
pub(crate) fn rows_per_target(d: &Document, of: Option<NodeId>, ids: &[NodeId], idx: &[usize], aligned: bool, anchor: usize) -> Vec<Vec<usize>> {
    match of {
        Some(of) => items_per_target(d, &with_reference(Some(of), ids), idx, true, 0).into_iter().skip(1).collect(),
        None => items_per_target(d, ids, idx, aligned, anchor),
    }
}

/// Whether the `target` param asks for the contents of groups, layers and blends (see the module docs).
pub(crate) fn targets_contents(p: &Value) -> Result<bool> {
    match p.get("target") {
        None | Some(Value::Null) => Ok(false),
        Some(v) => match v.as_str() {
            Some("object") => Ok(false),
            Some("contents") => Ok(true),
            _ => Err(bad("appearance", format!("`target` must be \"object\" or \"contents\", not {v}"))),
        },
    }
}

/// The objects appearance edits act on without `ids`: the targeted object, group or layer
/// (`layer.target`), else the selected objects (a selected compound-path member stands for its
/// compound).
pub(crate) fn subject_roots(s: &Session) -> Result<Vec<NodeId>> {
    match s.doc()?.selection.target {
        Some(t) => Ok(vec![t]),
        None => selected_roots(s),
    }
}

/// Returns the objects whose own appearance stacks a command edits, using `ids`/`id` (including layers)
/// or the [`subject_roots`], and dropping an id inside another given one.
/// With `target: "contents"`, plain groups, layers and blends expand without promotion to their appearance
/// owners ([`super::contents_targets`]), excluding the hidden source paths of Live Paint groups.
/// A layer target circle limits Contents edits to its editable artwork.
pub(crate) fn appearance_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    targets_from_roots(s, p, true)
}

fn targets_from_roots(s: &Session, p: &Value, resolve_owners: bool) -> Result<Vec<NodeId>> {
    let contents = targets_contents(p)?;
    let roots = appearance_roots(s, p, resolve_owners && !contents)?;
    if !contents {
        return Ok(roots);
    }
    let st = s.doc()?;
    let (_, _, hidden) = super::paint::live_paint_split(&st.doc, &roots);
    let mut ids = super::contents_targets(s, &roots)?;
    ids.retain(|id| !hidden.contains(id));
    if !names_objects(p) && targets_layer(st) {
        let editable = st.doc.editable();
        ids.retain(|id| editable(*id));
    }
    Ok(ids)
}

/// The objects [`appearance_targets`] starts from: non-null `ids`/`id` in the order given, else the [`subject_roots`]
/// in paint order. Contents edits keep selected layers and compound members as their own roots.
/// Implicit targets are refused while only type paths are selected.
pub(super) fn appearance_roots(s: &Session, p: &Value, resolve_owners: bool) -> Result<Vec<NodeId>> {
    if !names_objects(p) {
        // A selected type path takes a fill and a stroke (the paint and stroke commands), and its
        // type's own appearance stack is not what is selected.
        if s.doc()?.selection.is_type_paths() {
            return Err(EngineError::Other(
                "the selected type paths take only a fill and a stroke: give `ids`, or select the type to edit its appearance".into(),
            ));
        }
        let st = s.doc()?;
        let roots = if targets_contents(p)? && (st.selection.target.is_none() || targets_layer(st)) {
            super::edit::refuse_symbol_part(s)?;
            outermost(&st.doc, st.selection.in_paint_order(&st.doc))
        } else {
            subject_roots(s)?
        };
        if resolve_owners && !st.draws_own_stacks() { Ok(appearance_owners(st, &roots)) } else { Ok(roots) }
    } else {
        let d = &s.doc()?.doc;
        Ok(outermost(d, targets(s, p)?.into_iter().filter(|id| d.node(*id).is_some()).collect()))
    }
}

fn targets_layer(st: &crate::DocState) -> bool {
    st.selection.target.and_then(|id| st.doc.node(id)).is_some_and(Node::is_layer)
}

/// The stacks drawn for these subjects, keeping only one copy of each compound and dropping its contained subjects.
fn appearance_owners(st: &DocState, subjects: &[NodeId]) -> Vec<NodeId> {
    let owners: Vec<_> = subjects.iter().filter_map(|id| st.appearance_subject(*id).map(|node| node.id)).collect();
    if owners.as_slice() == subjects {
        return owners;
    }
    let mut seen = HashSet::new();
    let owners = owners.into_iter().filter(|id| seen.insert(*id)).collect();
    outermost(&st.doc, owners)
}

/// The parts of the Live Paint groups whose contents `p` targets (`target: "contents"`) that a fill
/// (`fill`) or stroke edit of those contents leaves as they are: their edges or faces. Empty without
/// `target: "contents"`.
pub(crate) fn contents_skipped(s: &Session, p: &Value, fill: bool) -> Result<HashSet<NodeId>> {
    if !targets_contents(p)? {
        return Ok(HashSet::new());
    }
    Ok(super::paint::live_paint_contents_skipped(&s.doc()?.doc, &appearance_roots(s, p, false)?, fill))
}

/// The faces and the edges of the Live Paint groups whose contents `p` targets (`target: "contents"`). A command that
/// gives them a whole appearance gives a face only its fill rows and an edge only its stroke rows
/// ([`keep_rows_of_kind`]). Both are empty without `target: "contents"`.
pub(crate) fn contents_parts(s: &Session, p: &Value) -> Result<(HashSet<NodeId>, HashSet<NodeId>)> {
    if !targets_contents(p)? {
        return Ok((HashSet::new(), HashSet::new()));
    }
    let (faces, edges, _) = super::paint::live_paint_split(&s.doc()?.doc, &appearance_roots(s, p, false)?);
    Ok((faces, edges))
}

/// Remove from `n` its stroke rows (`fill`) or its fill rows: a Live Paint face draws fills and an edge strokes.
pub(crate) fn keep_rows_of_kind(n: &mut Node, fill: bool) {
    if n.appearance.items.iter().any(|it| it.is_fill() != fill) {
        n.appearance.items.retain(|it| it.is_fill() == fill);
    }
}

/// The refusal of an appearance edit whose targets are all the art of graph designs drawn in graph series.
const DESIGN_ART: &str = "the art of a graph design in a graph series is drawn again from the design: edit the design to change it";

/// The [`appearance_targets`] whose rows and effects a command edits: the art of graph designs drawn in graph series
/// ([`super::graph::is_design_art`]) is left out, as the graph draws it again from the design. A command whose targets
/// are all such art is refused as an error of `cmd`.
pub(crate) fn edit_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = appearance_targets(s, p)?;
    if takes_no_graph_part(s, p) { Ok(ids) } else { without_design_art(&s.doc()?.doc, ids, cmd) }
}

/// Whether the [`appearance_targets`] of `p` are the selected objects, and none of them is a graph or in one.
fn takes_no_graph_part(s: &Session, p: &Value) -> bool {
    let selected = !names_objects(p) && targets_contents(p).is_ok_and(|contents| !contents);
    selected && s.active().is_some_and(|st| st.selection.target.is_none() && st.touches_none(ObjectKinds::GRAPH))
}

/// `ids` without the art of graph designs drawn in graph series; `cmd` is refused when `ids` held nothing else.
pub(crate) fn without_design_art(d: &Document, ids: Vec<NodeId>, cmd: &str) -> Result<Vec<NodeId>> {
    let given = ids.len();
    let ids = drop_design_art(d, ids);
    if given > 0 && ids.is_empty() {
        return Err(bad(cmd, DESIGN_ART));
    }
    Ok(ids)
}

/// `ids` without the art of graph designs drawn in graph series, for the paint commands, which leave it out without an
/// error.
pub(crate) fn drop_design_art(d: &Document, mut ids: Vec<NodeId>) -> Vec<NodeId> {
    let mut counts = super::graph::SeriesCounts::default();
    ids.retain(|id| !d.is_graph_design_art_with(*id, |group| counts.is_group(d, group)));
    ids
}

/// [`drop_design_art`] for an edit of the `item` rows of `ids` (`fill`: fill rows): an explicit `item` that a design's
/// art has no row of that kind for is still an error of `cmd`, as on any other object.
pub(crate) fn drop_design_art_rows(s: &Session, ids: Vec<NodeId>, item: ItemTarget, fill: bool, cmd: &str) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    for (id, it) in ids.iter().zip(item.per_target(s, &ids)) {
        if let (Some(it), Some(n)) = (it, d.node(*id))
            && super::graph::is_design_art(d, *id)
        {
            it.resolve(&n.appearance, fill, cmd)?;
        }
    }
    Ok(drop_design_art(d, ids))
}

/// The outermost art of graph designs drawn in graph series inside `roots`: the objects directly in a series group that
/// [`super::graph::is_design_art`] accepts.
pub(crate) fn design_art_in(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut out = vec![];
    for id in roots {
        let Some(n) = d.node(*id) else { continue };
        n.walk(&mut |m| {
            if m.extras().series_index.is_some() {
                out.extend(m.children().into_iter().flatten().map(|c| c.id).filter(|c| super::graph::is_design_art(d, *c)));
            }
        });
    }
    out
}

/// `ids` with each graph series group that has no fill or stroke row of its own replaced by the paths directly inside
/// it, and each such Axes or Legend group of a graph by the lines and labels directly inside it
/// ([`super::graph::series_group_marks`]). A series group with rows, as a document saved earlier can hold, stays:
/// the Appearance panel lists those rows and edits them by index.
pub(crate) fn rowless_series_marks(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    super::graph::series_group_marks_where(d, ids, |group| group.appearance.items.is_empty())
}

/// Whether series group `group` holds nothing of its own, as the graph draws it: no fill or stroke row, no effect, the
/// default opacity, blend mode, isolation and knockout, and no graphic style link.
fn holds_no_look(group: &Node) -> bool {
    let ap = &group.appearance;
    ap.items.is_empty()
        && ap.effects.is_empty()
        && group.opacity == 1.0
        && group.blend == BlendMode::Normal
        && !group.isolate
        && group.knockout == Default::default()
        && !group.knockout_shape
        && group.extras().graphic_style.is_none()
}

/// The objects whose appearance a command reads for `id`: a graph series group that holds nothing of its own
/// ([`holds_no_look`]) gives the paths directly inside it, backmost first, and such an Axes or Legend group of a graph
/// the lines and labels directly inside it. A series group with an effect, an opacity or another attribute of its own is
/// read itself, with that attribute.
fn look_holders(d: &Document, id: NodeId) -> Vec<NodeId> {
    super::graph::series_group_marks_where(d, &[id], holds_no_look)
}

/// The object whose appearance a command reads for `n`: a graph series group that holds nothing of its own stands for
/// the topmost path directly inside it ([`look_holders`]).
pub(crate) fn look_holder<'a>(d: &'a Document, n: &'a Node) -> &'a Node {
    look_holders(d, n.id).last().and_then(|id| d.node(*id)).unwrap_or(n)
}

/// Objects whose fill and stroke rows a command edits: the [`edit_targets`], with a graph series group standing for the
/// paths directly inside it ([`rowless_series_marks`]), so the graph can store the edit.
pub(crate) fn row_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let own = edit_targets(s, p, cmd)?;
    with_series_marks(s, p, &own)
}

/// Objects whose whole appearance a command edits: the [`row_targets`], then each graph series group they stand for,
/// which can hold effects and a graphic style link of its own.
pub(crate) fn whole_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let own = edit_targets(s, p, cmd)?;
    let mut ids = with_series_marks(s, p, &own)?;
    let groups = stood_for(&own, &ids);
    ids.extend(groups);
    Ok(ids)
}

/// The [`rowless_series_marks`] of `own`, the [`edit_targets`] of `p`.
pub(crate) fn with_series_marks(s: &Session, p: &Value, own: &[NodeId]) -> Result<Vec<NodeId>> {
    if takes_no_graph_part(s, p) { Ok(own.to_vec()) } else { Ok(rowless_series_marks(&s.doc()?.doc, own)) }
}

/// The series groups among `own` that `ids` ([`rowless_series_marks`] of `own`) replaced with their paths.
pub(crate) fn stood_for(own: &[NodeId], ids: &[NodeId]) -> Vec<NodeId> {
    if own == ids {
        return vec![];
    }
    let kept: HashSet<NodeId> = ids.iter().copied().collect();
    own.iter().copied().filter(|id| !kept.contains(id)).collect()
}

/// Clear Appearance on each series group a command gave a whole new appearance through its paths, so the group's own
/// opacity, blend mode, isolation, knockout, effects and style link do not stay on top of it. The graph stops keeping the
/// groups' opacity, blend mode, isolation and knockout. Returns whether what a graph keeps changed.
pub(crate) fn clear_stood_for(d: &mut Document, groups: &[NodeId]) -> bool {
    for id in groups {
        if let Some(n) = d.node_mut(*id) {
            clear(n);
            (n.isolate, n.knockout, n.knockout_shape) = (false, Default::default(), false);
            n.extras_mut().graphic_style = None;
        }
    }
    super::graph::capture_series_object_opacity(d, groups)
}

/// [`whole_targets`] of `cmd`, which needs at least one.
fn require_whole_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = whole_targets(s, p, cmd)?;
    if ids.is_empty() {
        return Err(bad(cmd, "select objects or give ids"));
    }
    Ok(ids)
}

/// [`row_targets`] of `cmd`, which needs at least one.
fn require_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = row_targets(s, p, cmd)?;
    if ids.is_empty() {
        check_listed_anchor(s, &ids, targets_contents(p)?, uses_listed_anchor(p))?;
        return Err(bad(cmd, "select objects or give ids"));
    }
    Ok(ids)
}

/// Refuse a row index given a graph's Axes or Legend group that stands for lines and labels whose stacks differ
/// ([`rowless_series_marks`]), unless the index is `aligned`, a row of the backmost one's stack: the same index names a
/// different row in each of them.
pub(crate) fn check_part_rows(s: &Session, p: &Value, aligned: bool, cmd: &str) -> Result<()> {
    if aligned {
        return Ok(());
    }
    let d = &s.doc()?.doc;
    for id in appearance_targets(s, p)? {
        let Some(n) = d.node(id).filter(|n| n.appearance.items.is_empty()) else { continue };
        if let Some(members) = super::graph::graph_part_members(d, n)
            && appearances_differ(d, &members)
        {
            return Err(bad(
                cmd,
                format!("the lines and labels in graph group {} have different appearance rows: pass `aligned: true` or their ids", id.0),
            ));
        }
    }
    Ok(())
}

/// Whether row `index` of `n` is the topmost visible row of its kind, the row a graph keeps for a label or line.
fn is_top_shown(n: &Node, index: usize) -> bool {
    let items = &n.appearance.items;
    items.get(index).is_some_and(|it| items.iter().rposition(|o| o.is_fill() == it.is_fill() && o.visible()) == Some(index))
}

/// `ids` without the objects whose topmost visible fill and stroke rows ([`super::graph::label_rows`]) an edit left as
/// they were (`before`: the document before it), unless `wrote` says the edit wrote one of those rows. An edit of a
/// hidden row of a graph label or line then leaves what the graph keeps for its kind as it is.
fn shown_rows_edited(before: &Document, d: &Document, ids: Vec<NodeId>, wrote: impl Fn(NodeId) -> bool) -> Vec<NodeId> {
    let shown = |doc: &Document, id: NodeId| doc.node(id).map(super::graph::label_rows);
    ids.into_iter().filter(|id| wrote(*id) || shown(before, *id) != shown(d, *id)).collect()
}

/// One undo step (`label`) running `f` on each of `ids` with the item a fill (`fill`) or stroke
/// edit aimed at `item` changes there (`None`: the topmost one; text then edits its characters).
/// What the edit changes on the topmost visible fill and stroke of graph series marks, and on the
/// rows and characters of graph labels, is stored on their graphs in the same step
/// ([`capture_series_changes`], [`super::graph::capture_label_changes`]), and so are the rows of
/// the graph lines it reaches ([`super::graph::capture_line_changes`]). Nothing targeted is not
/// an edit, and when `f` leaves every target as it was, the document and its undo history stay as
/// they are.
///
/// With `of` (see [`reference_of`]), an explicit aligned `item` is a row of the stack of `of`, which
/// is not among `ids`: it must be there and of the edited kind, each target edits the row equal to
/// it, a target without one is left as it is, and no target with one is an error. Returns the
/// targets `f` was aimed at, in the order of `ids`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_items(
    s: &mut Session,
    ids: &[NodeId],
    item: ItemTarget,
    of: Option<NodeId>,
    cmd: &str,
    label: &str,
    fill: bool,
    f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
) -> Result<Vec<NodeId>> {
    edit_items_then(s, ids, item, of, cmd, label, fill, f, capture_item_changes)
}

/// [`edit_items`], then `after` on the document as it was before the edit, the edited document and
/// the ids `f` ran on, inside the same undo step. `after` returns whether it changed the document;
/// when it did not and `f` left every target as it was, the document and its undo history stay as
/// they are.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_items_then(
    s: &mut Session,
    ids: &[NodeId],
    item: ItemTarget,
    of: Option<NodeId>,
    cmd: &str,
    label: &str,
    fill: bool,
    f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
    after: impl FnMut(&vectorcraft_doc::Document, &mut vectorcraft_doc::Document, &[NodeId]) -> Result<bool>,
) -> Result<Vec<NodeId>> {
    edit_items_writing_then(s, ids, item, of, cmd, label, fill, super::graph::RowWrites::NONE, f, after)
}

/// [`edit_items`] for an edit that writes the attributes `writes` says to the row of each target it edits: a graph line
/// keeps them for its kind when that row is its topmost visible one, also when the line already showed them
/// ([`super::graph::capture_line_row_writes`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_items_writing(
    s: &mut Session,
    ids: &[NodeId],
    item: ItemTarget,
    of: Option<NodeId>,
    cmd: &str,
    label: &str,
    fill: bool,
    writes: super::graph::RowWrites,
    f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
) -> Result<Vec<NodeId>> {
    edit_items_writing_then(s, ids, item, of, cmd, label, fill, writes, f, capture_item_changes)
}

/// [`edit_items_then`] with the attributes `writes` says, as [`edit_items_writing`] keeps them.
#[allow(clippy::too_many_arguments)]
fn edit_items_writing_then(
    s: &mut Session,
    ids: &[NodeId],
    item: ItemTarget,
    of: Option<NodeId>,
    cmd: &str,
    label: &str,
    fill: bool,
    writes: super::graph::RowWrites,
    f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
    after: impl FnMut(&vectorcraft_doc::Document, &mut vectorcraft_doc::Document, &[NodeId]) -> Result<bool>,
) -> Result<Vec<NodeId>> {
    let targets = item_targets(s, ids, item, of, cmd, fill)?;
    edit_item_targets(s, &targets, cmd, label, fill, writes, f, after)
}

/// Match the item to each object, using `None` for skipped objects. Checks the listed anchor
/// and aligned design reference. [`edit_item_targets`] checks explicit indices on each object.
pub(crate) fn item_targets(
    s: &Session,
    ids: &[NodeId],
    item: ItemTarget,
    of: Option<NodeId>,
    cmd: &str,
    fill: bool,
) -> Result<Vec<(NodeId, Option<ItemTarget>)>> {
    if let ItemTarget::Item { explicit: true, listed: true, contents, .. } = item {
        check_listed_anchor(s, ids, contents, of.is_none())?;
    }
    let art = of.and_then(|of| s.doc().ok()?.doc.node(of).map(|n| n.appearance.clone()));
    let per = match (item, art) {
        // Checked even when the art is the only object given, which leaves `ids` empty.
        (ItemTarget::Item { index, explicit: true, aligned: true, .. }, Some(art)) => {
            item.resolve(&art, fill, cmd)?;
            let per = item.per_target_of(s, of, ids);
            if per.iter().all(Option::is_none) {
                return Err(bad(cmd, format!("no appearance item {index}")));
            }
            per
        }
        _ if ids.is_empty() => return Ok(Vec::new()),
        _ => item.per_target(s, ids),
    };
    Ok(ids.iter().copied().zip(per).collect())
}

/// [`edit_items`] on some or all of the [`item_targets`] of an edit, each on the item given with it, so an aligned item
/// stays a row of its own stack when that object is not among them.
pub(crate) fn edit_items_at(
    s: &mut Session,
    targets: &[(NodeId, Option<ItemTarget>)],
    cmd: &str,
    label: &str,
    fill: bool,
    f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
) -> Result<Vec<NodeId>> {
    edit_item_targets(s, targets, cmd, label, fill, super::graph::RowWrites::NONE, f, capture_item_changes)
}

/// Keep what an [`edit_items`] edit changed in the graph designs and labels among `edited`.
fn capture_item_changes(before: &vectorcraft_doc::Document, d: &mut vectorcraft_doc::Document, edited: &[NodeId]) -> Result<bool> {
    let series = capture_series_changes(before, d, edited);
    // The rows the edit changed are kept by `edit_item_targets`.
    let labels = super::graph::capture_label_changes(before, d, edited, false, None);
    Ok(series || labels)
}

#[allow(clippy::too_many_arguments)]
fn edit_item_targets(
    s: &mut Session,
    targets: &[(NodeId, Option<ItemTarget>)],
    cmd: &str,
    label: &str,
    fill: bool,
    writes: super::graph::RowWrites,
    mut f: impl FnMut(&mut Node, Option<usize>) -> Result<()>,
    mut after: impl FnMut(&vectorcraft_doc::Document, &mut vectorcraft_doc::Document, &[NodeId]) -> Result<bool>,
) -> Result<Vec<NodeId>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let aimed: Vec<NodeId> = targets.iter().filter(|(_, item)| item.is_some()).map(|(id, _)| *id).collect();
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, label, |d| {
        let mut edited = Vec::new();
        // The objects whose rows `f` edited: on type, no row means its characters.
        let mut rows = Vec::new();
        // The objects where `f` wrote the topmost visible row of its kind.
        let mut wrote = HashSet::new();
        // The row of each object `f` wrote: its index, else the topmost row of the kind.
        let mut written = Vec::new();
        for (id, item) in targets {
            let Some(item) = item else { continue };
            let Some(n) = d.node_mut(*id) else { continue };
            let index = item.resolve(&n.appearance, fill, cmd)?;
            f(n, index)?;
            edited.push(*id);
            if index.is_some() {
                rows.push(*id);
            }
            if index.is_none_or(|i| is_top_shown(n, i)) {
                wrote.insert(*id);
            }
            written.extend(index.or_else(|| n.appearance.items.iter().rposition(|it| it.is_fill() == fill)).map(|at| (*id, at)));
        }
        let more = after(&before, d, &edited)?;
        // A graph line keeps only the attributes of its rows that the edit changed, and those it wrote (`writes`): the
        // others stay as its kind keeps them, which the line may not show yet.
        rows.retain(|id| !super::graph::is_graph_line(d, *id));
        let labels = super::graph::capture_label_rows(d, &shown_rows_edited(&before, d, rows, |id| wrote.contains(&id)));
        let mut lines = super::graph::capture_line_changes(&before, d, &edited);
        if writes != super::graph::RowWrites::NONE {
            let (on_fill, on_stroke) = if fill { (writes, super::graph::RowWrites::NONE) } else { (super::graph::RowWrites::NONE, writes) };
            lines |= super::graph::capture_line_row_writes(d, &written, on_fill, on_stroke);
        }
        Ok(count_changed(d, &before, &edited) + usize::from(more || labels || lines))
    })?;
    Ok(aimed)
}

/// The first of `ids` that [`edit_items`] aimed at `item` with `of` changes, and the item it changes there. Read it
/// before the edit: once edited, a row that was equal to a row of the art of `of` no longer is.
pub(crate) fn first_edited(s: &Session, item: ItemTarget, of: Option<NodeId>, ids: &[NodeId]) -> Option<(NodeId, ItemTarget)> {
    ids.iter().zip(item.each_target_of(s, of, ids)).find_map(|(id, it)| Some((*id, it?)))
}

/// Keep the object rows of the graph labels among `ids` for every label of their kind
/// ([`super::graph::capture_label_rows`]), and of the graph lines among them only the attributes the edit changed
/// ([`super::graph::capture_line_changes`]): a line's other attributes stay as its kind keeps them, which the line may
/// not show yet. Returns whether what a graph keeps changed.
fn capture_row_edits(before: &vectorcraft_doc::Document, d: &mut vectorcraft_doc::Document, ids: &[NodeId]) -> bool {
    let labels: Vec<NodeId> = ids.iter().copied().filter(|id| !super::graph::is_graph_line(d, *id)).collect();
    let labels = super::graph::capture_label_rows(d, &labels);
    let lines = super::graph::capture_line_changes(before, d, ids);
    labels || lines
}

/// How many of `ids` differ in `d` from `before`.
pub(crate) fn count_changed(d: &vectorcraft_doc::Document, before: &vectorcraft_doc::Document, ids: &[NodeId]) -> usize {
    ids.iter().filter(|id| d.node(**id) != before.node(**id)).count()
}

/// Whether an edit aimed at `item` changes a stroke: the `stroke` param, else the kind of the
/// targeted item (on the object whose row it is, see [`ItemTarget::anchor`] and [`reference_of`]), else `default`. A `stroke` other than
/// true, false or null is an error of command `cmd`.
pub(crate) fn edits_stroke(s: &Session, p: &Value, item: ItemTarget, default: bool, cmd: &str) -> Result<bool> {
    check_switches(p, &["stroke"], cmd)?;
    if let Some(b) = p.get("stroke").and_then(Value::as_bool) {
        return Ok(b);
    }
    let ItemTarget::Item { index, .. } = item else { return Ok(default) };
    let d = &s.doc()?.doc;
    let all = appearance_targets(s, p)?;
    let holder = match reference_of(s, p, &all, item, cmd)? {
        Some(of) => Some(of),
        None => {
            // The art of a graph design is left out, unless it is all there is: the item is then a row of that art.
            let kept = drop_design_art(d, all.clone());
            let ids = if kept.is_empty() { all } else { kept };
            item.check_anchor(s, p, &ids)?;
            ids.get(item.anchor(s, &ids)).copied()
        }
    };
    Ok(holder.and_then(|id| d.node(id)?.appearance.items.get(index)).map_or(default, |it| !it.is_fill()))
}

/// The whole number of 0 or more that `key` holds, read with [`u64_req`] and [`index`].
pub(crate) fn index_param(p: &Value, key: &str, cmd: &str) -> Result<usize> {
    u64_req(p, key, cmd).map(index)
}

/// Select a fill or stroke row of the Layers target, first selected object, or type path.
fn set_active_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.setActiveItem";
    let index = match p.get("index") {
        Some(Value::Null) => {
            s.active_appearance_item = None;
            clear_preview_item(s);
            return Ok(json!({ "index": Value::Null }));
        }
        Some(_) => index_param(p, "index", C)?,
        None => return Err(bad(C, "missing `index` (an item index or null)")),
    };
    let st = s.doc()?;
    let objects: Arc<[NodeId]> = st.selection.subjects().into();
    let first = s.first_appearance_subject().ok_or_else(|| EngineError::Other("nothing selected".into()))?;
    let type_paths = st.selection.is_type_paths();
    let owner = first.id;
    let shape = type_paths.then(|| super::typepath::shape_of(first)).flatten();
    let first = if type_paths { shape.as_ref().ok_or_else(|| bad(C, "no type path"))? } else { first };
    let fill = first.appearance.items.get(index).ok_or_else(|| bad(C, format!("no appearance item {index}")))?.is_fill();
    let doc = st.uid;
    s.fill_active = fill;
    s.active_appearance_item = Some(ActiveItem { doc, objects, owner, index, type_paths });
    clear_preview_item(s);
    Ok(json!({ "index": index }))
}

fn clear_preview_item(s: &mut Session) {
    if !s.previewing {
        s.appearance_item_writes = s.appearance_item_writes.wrapping_add(1);
        if let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.active_appearance_item = None;
        }
        if let Some(held) = &mut s.held_interaction {
            held.interaction.active_appearance_item = None;
        }
    }
}

fn add_item(s: &mut Session, p: &Value, fill: bool) -> Result<Value> {
    let cmd = if fill { "appearance.addFill" } else { "appearance.addStroke" };
    let mut ids = row_targets(s, p, cmd)?;
    if ids.is_empty() {
        // A selected Live Paint group left with only its hidden source paths has nothing to edit: it is
        // still a selection, so the edit changes nothing.
        if targets_contents(p)? {
            let roots = appearance_roots(s, p, false)?;
            if !roots.is_empty() && !super::paint::live_paint_split(&s.doc()?.doc, &roots).2.is_empty() {
                return ok();
            }
        }
        return Err(bad(cmd, "select objects or give ids"));
    }
    // In the contents of a Live Paint group, a new fill goes on its faces and a new stroke on its edges;
    // with no part of that kind, nothing changes.
    let skipped = contents_skipped(s, p, fill)?;
    if !skipped.is_empty() {
        ids.retain(|id| !skipped.contains(id));
        if ids.is_empty() {
            return ok();
        }
    }
    let defaults = s.paint.clone();
    // The panel's active Fill row, when the new fill goes on the selection: the new fill takes that
    // row's paint, right above it in each target that has it (others take their top fill's paint).
    // Where the new item went in on the active item's object, when it is an image.
    let active = s.active_appearance_item.as_ref().map(|a| a.owner);
    // The active row is a row of the active object's stack, which need not come first in `ids`
    // (they are in paint order): match the others against it.
    let anchor = active.and_then(|a| ids.iter().position(|id| *id == a));
    let selected = match (s.appearance_item(), anchor) {
        (Some(index), Some(_)) if fill && p.get("ids").is_none() && p.get("id").is_none() && !targets_contents(p)? => {
            ItemTarget::active(index).of_kind(s, true)
        }
        _ => ItemTarget::Top,
    };
    let per: Vec<Option<usize>> = match (selected, anchor) {
        (ItemTarget::Item { index, .. }, Some(k)) => {
            items_per_target(&s.doc()?.doc, &ids, &[index], true, k).into_iter().map(|v| v.first().copied()).collect()
        }
        _ => vec![None; ids.len()],
    };
    let before = s.doc()?.doc.clone();
    let mut inserted = None;
    // Where the new fill went in on the active item's object, when it went above the active row.
    let mut above = None;
    s.edit(if fill { "Add New Fill" } else { "Add New Stroke" }, |d, _| {
        // The objects that got a new topmost row of the kind: the series stores its paint even when the object showed it.
        let mut added = Vec::new();
        let mut masks = TransformedMasks::default();
        for (id, row) in ids.iter().zip(&per) {
            if let Some(n) = d.node_mut(*id) {
                if let Some(i) = n.appearance.item_of_kind(*row, true)
                    && let Some(paint) = n.appearance.paint_at(Some(i), true).cloned()
                {
                    n.appearance.insert_item(i + 1, AppearanceItem::Fill(FillLayer::new(paint)));
                    if let Some(kind) = top_row_kind(&n.appearance, i + 1) {
                        added.push((*id, kind));
                    }
                    if active == Some(*id) {
                        above = Some(i + 1);
                    }
                    continue;
                }
                // The top fill's (stroke's) paint; without one, type's characters' and otherwise the
                // default paint, so a new fill on a group or type shows. A new stroke takes the top
                // stroke's weight when that stroke has paint, at least 1 pt.
                let paint = match (n.appearance.paint_at(None, fill), &n.kind) {
                    (Some(p), _) => p.clone(),
                    (None, NodeKind::Text(_)) => super::paint::proxy_paint(n, !fill, None),
                    (None, _) => {
                        if fill {
                            defaults.fill.clone()
                        } else {
                            defaults.stroke.clone()
                        }
                    }
                };
                let item = if fill {
                    AppearanceItem::Fill(FillLayer::new(paint))
                } else {
                    AppearanceItem::Stroke(StrokeLayer::new(paint, n.appearance.stroke_width().max(1.0)))
                };
                if matches!(n.kind, NodeKind::Image(_)) {
                    // On an image it goes right below the Contents row (the image).
                    let k = n.appearance.contents_at();
                    n.appearance.items.insert(k, item);
                    n.appearance.set_contents_at(k + 1);
                    if active == Some(*id) {
                        inserted = Some(k);
                    }
                } else {
                    n.appearance.items.push(item);
                    added.push((*id, fill));
                }
                if !fill {
                    super::object::snap_if_aligned_with(n, &mut masks);
                }
            }
        }
        capture_series_look_changes(&before, d, &ids);
        let lines: Vec<NodeId> = added.iter().map(|(id, _)| *id).collect();
        let mut rows = top_paint_changed(&before, d, &ids);
        rows.extend(painted_rows(d, added));
        super::graph::capture_series_top_paints(&before, d, &rows);
        capture_row_edits(&before, d, &ids);
        // A graph line keeps the row it got for its kind, also when it showed that row's paint, weight and transparency.
        super::graph::capture_line_kind_rows(d, &lines, (fill, !fill), false);
        Ok(())
    })?;
    // A fill added above the active row becomes the active row; otherwise the rows above the new
    // item move up by one.
    s.remap_appearance_item(&before, &ids, |a| above.or(Some(a + usize::from(inserted.is_some_and(|k| k <= a)))));
    ok()
}

fn clear_appearance(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = require_whole_targets(s, p, "appearance.clear")?;
    let (faces, edges) = contents_parts(s, p)?;
    // When every object is cleared already, the document and its undo history stay as they are.
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, "Clear Appearance", |d| {
        let mut masks = TransformedMasks::default();
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                clear(n);
                // A Live Paint group's face keeps an empty fill and its edge an empty stroke.
                if faces.contains(id) || edges.contains(id) {
                    keep_rows_of_kind(n, faces.contains(id));
                }
                super::object::snap_if_aligned_with(n, &mut masks);
            }
        }
        let kept = capture_series_looks(&before, d, &ids);
        let painted = super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, &ids));
        let object = super::graph::capture_series_object_opacity(d, &ids);
        let labels = super::graph::capture_label_rows(d, &ids);
        Ok(count_changed(d, &before, &ids) + usize::from(kept || painted || object || labels))
    })?;
    s.remap_appearance_item(&before, &ids, |_| None);
    ok()
}

/// Each of `ids` whose object opacity or blend mode is another in `d` than in `before`, for
/// [`super::graph::capture_series_object_opacity`].
fn object_opacity_changed(before: &vectorcraft_doc::Document, d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<NodeId> {
    let of = |d: &vectorcraft_doc::Document, id: NodeId| d.node(id).map(|n| (n.opacity, n.blend));
    ids.iter().copied().filter(|id| of(before, *id) != of(d, *id)).collect()
}

/// Store on the graph the opacity, blend mode and overprint of the topmost visible fill and stroke of the series marks
/// among `ids`, for an edit (from `before` to `d`) that replaces whole stacks. A row without paint both before and after
/// it leaves the stored overprint alone. Returns whether a stored value changed.
fn capture_series_looks(before: &vectorcraft_doc::Document, d: &mut vectorcraft_doc::Document, ids: &[NodeId]) -> bool {
    let rows = both_kinds(ids);
    let opacity = super::graph::capture_series_opacity(d, &rows);
    let mut painted = painted_rows(before, rows.iter().copied());
    painted.extend(painted_rows(d, rows));
    super::graph::capture_series_overprint(d, &painted) || opacity
}

/// Store on the graph the opacity, blend mode and overprint that differ between `before` and `d` on the topmost visible
/// fill and stroke of the series marks among `ids`. Returns whether a stored value changed.
fn capture_series_look_changes(before: &vectorcraft_doc::Document, d: &mut vectorcraft_doc::Document, ids: &[NodeId]) -> bool {
    let opacity = super::graph::capture_series_opacity(d, &top_opacity_changed(before, d, ids));
    super::graph::capture_series_overprint(d, &top_overprint_changed(before, d, ids)) || opacity
}

/// Each of `ids` with each kind of row (fill `true`, stroke `false`) whose topmost visible row has another opacity or blend
/// mode in `d` than in `before` (no row counts as opaque and Normal), for [`super::graph::capture_series_opacity`].
fn top_opacity_changed(before: &vectorcraft_doc::Document, d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<(NodeId, bool)> {
    let top = |d: &vectorcraft_doc::Document, id: NodeId, fill: bool| {
        d.node(id)
            .and_then(|n| n.appearance.items.iter().rev().find(|it| it.is_fill() == fill && it.visible()).map(|it| (it.opacity(), it.blend())))
            .unwrap_or((1.0, BlendMode::Normal))
    };
    ids.iter().flat_map(|id| [(*id, true), (*id, false)]).filter(|(id, fill)| top(before, *id, *fill) != top(d, *id, *fill)).collect()
}

/// Each of `ids` with each kind of row (fill `true`, stroke `false`) whose topmost visible row has another paint, or a
/// stroke another weight, caps, joins, miter limit or dashes, in `d` than in `before` (no row counts as no paint), for
/// [`super::graph::capture_series_top_paints`].
fn top_paint_changed(before: &vectorcraft_doc::Document, d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<(NodeId, bool)> {
    let style = |n: &Node, fill: bool| if fill { None } else { super::graph::shown_stroke_style(n) };
    let top = |d: &vectorcraft_doc::Document, id: NodeId, fill: bool| d.node(id).map(|n| (super::graph::shown_paint(n, fill), style(n, fill)));
    ids.iter().flat_map(|id| [(*id, true), (*id, false)]).filter(|(id, fill)| top(before, *id, *fill) != top(d, *id, *fill)).collect()
}

/// `rows` (each object with the kind of row) whose topmost visible row of that kind has paint: a command that wrote them
/// replaces the paint another mark of the series left on the graph, even when the mark's own row comes out as it was.
fn painted_rows(d: &vectorcraft_doc::Document, rows: impl IntoIterator<Item = (NodeId, bool)>) -> Vec<(NodeId, bool)> {
    rows.into_iter().filter(|(id, fill)| d.node(*id).is_some_and(|n| !super::graph::shown_paint(n, *fill).0.is_none())).collect()
}

/// Store on the graph what an edit of `ids` (from `before` to `d`) leaves on the topmost visible fill and stroke of the
/// series marks among them: a paint, weight, opacity, blend mode or overprint that changed, and the paint (`paints`) and
/// the rest of the row (`looks`) of the kinds of row the edit wrote, as (fill, stroke). With `top_only` the edit wrote the
/// topmost row of each kind, which counts only when it is visible. It also stores the marks' object opacity and blend mode
/// when they changed, or on every mark when the edit wrote them (`object`). Returns whether the stored paint changed.
pub(super) fn capture_series_writes(
    before: &vectorcraft_doc::Document,
    d: &mut vectorcraft_doc::Document,
    ids: &[NodeId],
    paints: (bool, bool),
    looks: (bool, bool),
    top_only: bool,
    object: bool,
) -> bool {
    let top_shows = |d: &vectorcraft_doc::Document, id: NodeId, kind: bool| {
        let items = d.node(id).map_or(&[][..], |n| &n.appearance.items[..]);
        items.iter().rev().find(|it| it.is_fill() == kind).is_some_and(AppearanceItem::visible)
    };
    let kinds = |(fill, stroke): (bool, bool)| -> Vec<(NodeId, bool)> {
        let rows = ids.iter().flat_map(|id| [fill.then_some((*id, true)), stroke.then_some((*id, false))]).flatten();
        rows.filter(|(id, kind)| !top_only || top_shows(d, *id, *kind)).collect()
    };
    let written = |d: &vectorcraft_doc::Document, rows: (bool, bool)| painted_rows(d, kinds(rows));
    // A written row that had paint before the edit counts too when the edit left it without paint: only a row without
    // paint both before and after keeps what the graph stores.
    let look_rows: Vec<(NodeId, bool)> = painted_rows(before, kinds(looks)).into_iter().chain(written(d, looks)).collect();
    let mut opacity_rows = top_opacity_changed(before, d, ids);
    opacity_rows.extend(look_rows.iter().copied());
    let mut overprint_rows = top_overprint_changed(before, d, ids);
    overprint_rows.extend(look_rows);
    let mut rows = top_paint_changed(before, d, ids);
    rows.extend(written(d, paints));
    let kept = super::graph::capture_series_opacity(d, &opacity_rows) | super::graph::capture_series_overprint(d, &overprint_rows);
    let painted = super::graph::capture_series_top_paints(before, d, &rows);
    let objects = if object { ids.to_vec() } else { object_opacity_changed(before, d, ids) };
    let stored = super::graph::capture_series_object_opacity(d, &objects);
    kept || painted || stored
}

/// Store on the graph what an edit of `ids` (from `before` to `d`) changed on the series marks among them: the paint,
/// weight, caps, joins, miter limit, dashes, opacity, blend mode or overprint of the topmost visible fill and stroke, and
/// the object opacity and blend mode. Rows and objects the edit left as they were keep what the graph stores. When the
/// edit changes several marks of one series, the frontmost one sets what the graph stores, whatever order `ids` are in.
/// Returns whether the stored paint changed.
pub(crate) fn capture_series_changes(before: &vectorcraft_doc::Document, d: &mut vectorcraft_doc::Document, ids: &[NodeId]) -> bool {
    let marks = series_children_in_paint_order(d, ids);
    !marks.is_empty() && capture_series_writes(before, d, &marks, (false, false), (false, false), false, false)
}

/// Each of `ids` directly in a series group, from the back to the front: a later mark's capture replaces an earlier
/// one's, so the frontmost one sets what the graph stores.
pub(crate) fn series_children_in_paint_order(d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<NodeId> {
    // Only objects directly in a series group can be marks: other edits skip the search of the document for graphs.
    let in_series = |id: &NodeId| d.parent_of(*id).and_then(|p| d.node(p)).is_some_and(|g| g.extras().series_index.is_some());
    let mut marks: Vec<NodeId> = ids.iter().copied().filter(in_series).collect();
    marks.sort_by_cached_key(|id| d.index_path(*id));
    marks
}

/// Store on the graph the paint that an edit of `ids` (from `before` to `d`) leaves on the topmost visible fill and stroke
/// of the series marks among them: a paint or stroke weight that changed, and the paint of each row the edit wrote
/// (`written`: an object with the index of the row) when that row is the topmost visible one of its kind and has paint.
/// A row written under that one, and a hidden one, keep what the graph stores. When the edit reaches several marks of one
/// series, the frontmost one sets what the graph stores, whatever order `ids` are in. A row that had no paint before the
/// edit gives the graph its overprint as well ([`top_overprint_changed`]). Returns whether the stored paint changed.
pub(crate) fn capture_series_paint_writes(
    before: &vectorcraft_doc::Document,
    d: &mut vectorcraft_doc::Document,
    ids: &[NodeId],
    written: &[(NodeId, usize)],
) -> bool {
    // Only objects directly in a series group can be marks: other edits skip the comparison of paints and the search of
    // the document for graphs.
    let in_series = |id: &NodeId| d.parent_of(*id).and_then(|p| d.node(p)).is_some_and(|g| g.extras().series_index.is_some());
    let mut marks: Vec<NodeId> = ids.iter().copied().filter(in_series).collect();
    // A later mark's capture replaces an earlier one's: take them in paint order, each with all of its rows.
    marks.sort_by_cached_key(|id| d.index_path(*id));
    let mut rows = Vec::new();
    for id in &marks {
        rows.extend(top_paint_changed(before, d, &[*id]));
        let shown = written.iter().filter(|(w, _)| w == id).filter_map(|(_, at)| Some((*id, top_row_kind(&d.node(*id)?.appearance, *at)?)));
        rows.extend(painted_rows(d, shown.collect::<Vec<_>>()));
    }
    let overprint = super::graph::capture_series_overprint(d, &top_overprint_changed(before, d, &marks));
    super::graph::capture_series_top_paints(before, d, &rows) || overprint
}

/// Store on the graph the opacity and blend mode of each row an edit wrote (`written`: an object with the index of the
/// row) on the series marks among them, when that row is the topmost visible one of its kind, also when the mark
/// already showed that opacity: it replaces the opacity another mark of the series left on the graph. When the edit
/// reaches several marks of one series, the frontmost one sets what the graph stores. Returns whether the stored
/// opacity or blend mode changed.
pub(crate) fn capture_series_opacity_writes(d: &mut vectorcraft_doc::Document, written: &[(NodeId, usize)]) -> bool {
    let ids: Vec<NodeId> = written.iter().map(|(id, _)| *id).collect();
    // A later mark's capture replaces an earlier one's: take them in paint order.
    let rows: Vec<(NodeId, bool)> = series_children_in_paint_order(d, &ids)
        .into_iter()
        .flat_map(|id| {
            let shown = written.iter().filter(move |(w, _)| *w == id).filter_map(|(_, at)| Some((id, top_row_kind(&d.node(id)?.appearance, *at)?)));
            shown.collect::<Vec<_>>()
        })
        .collect();
    super::graph::capture_series_opacity(d, &rows)
}

/// The kind of the row at `at` (fill `true`, stroke `false`) when it is the topmost visible row of that kind in `ap`.
fn top_row_kind(ap: &Appearance, at: usize) -> Option<bool> {
    let fill = ap.items.get(at)?.is_fill();
    (ap.items.iter().rposition(|it| it.is_fill() == fill && it.visible()) == Some(at)).then_some(fill)
}

/// Clear Appearance on `n`: no fill, no stroke, and the object's Opacity row back to Default. A
/// group or blend keeps no fill or stroke rows of its own.
fn clear(n: &mut Node) {
    n.replace_look(if is_group(n) { Appearance::default() } else { Appearance::basic(Paint::None, Paint::None, 1.0) });
    n.opacity = 1.0;
    n.blend = BlendMode::Normal;
}

fn transfer(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.transfer";
    let source = object_param(p, "source", C)?.ok_or_else(|| bad(C, "missing `source` id"))?;
    let target = object_param(p, "target", C)?.ok_or_else(|| bad(C, "missing `target` id"))?;
    if source == target {
        return Err(bad(C, "`source` and `target` are the same object"));
    }
    let copy = switch_or(p, "copy", false, C)?;
    // The art of a graph design in a series is read as a source, but neither takes an appearance nor gives one up.
    without_design_art(&s.doc()?.doc, vec![target], C)?;
    if !copy {
        without_design_art(&s.doc()?.doc, vec![source], C)?;
    }
    // A graph series group stands for the paths directly inside it: as the source, the topmost of them is read and a
    // move clears them all; as the target, each of them other than a source takes the appearance.
    let sources = look_holders(&s.doc()?.doc, source);
    let read = sources.last().copied().unwrap_or(source);
    let from: Vec<NodeId> = sources.iter().copied().chain(stood_for(&[source], &sources)).collect();
    let marks = rowless_series_marks(&s.doc()?.doc, &[target]);
    let stands = !marks.contains(&target);
    let within: HashSet<NodeId> = from.iter().copied().collect();
    let mut targets: Vec<NodeId> = marks.iter().copied().filter(|id| !within.contains(id)).collect();
    if targets.is_empty() {
        if stands {
            return Err(bad(C, "`source` is the only path, line or label that graph group `target` stands for"));
        }
        targets.push(target);
    }
    // A source that is one of the target group's paths keeps its look: the group stands for it too.
    let part: HashSet<NodeId> = if stands { marks.into_iter().collect() } else { HashSet::new() };
    let from: Vec<NodeId> = stood_for(&from, &targets);
    let cleared: Vec<NodeId> = if copy { vec![] } else { from.iter().copied().filter(|id| !part.contains(id)).collect() };
    // The group its paths stand for loses its own opacity, blend mode and effects, which would stay on top of them.
    let group: Vec<NodeId> = if stands { vec![target] } else { vec![] };
    // When both objects come out as they were, the document and its undo history stay as they are.
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, if copy { "Copy Appearance" } else { "Move Appearance" }, |d| {
        d.node(source).ok_or(EngineError::NoNode(source))?;
        let src = d.node(read).cloned().ok_or(EngineError::NoNode(read))?;
        let mut masks = TransformedMasks::default();
        for id in &targets {
            let to = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            let mut ap = rebased(&src.appearance, src.geometric_bounds(), to.geometric_bounds());
            // Only groups, layers, type and images have a Contents (Characters) row to keep a slot for.
            if to.contents_label().is_none() {
                ap.contents_index = None;
            }
            to.replace_look(ap);
            (to.opacity, to.blend, to.isolate, to.knockout, to.knockout_shape) =
                (src.opacity, src.blend, src.isolate, src.knockout, src.knockout_shape);
            super::object::snap_if_aligned_with(to, &mut masks);
        }
        let forgot = clear_stood_for(d, &group);
        for id in &cleared {
            if let Some(n) = d.node_mut(*id) {
                clear(n);
                (n.isolate, n.knockout, n.knockout_shape) = (false, Default::default(), false);
                super::object::snap_if_aligned_with(n, &mut masks);
            }
        }
        let changed: Vec<NodeId> = cleared.iter().chain(&targets).copied().collect();
        let kept = capture_series_looks(&before, d, &changed);
        // The targets last: on marks of one series, their paint is the one the series keeps.
        let mut rows = top_paint_changed(&before, d, &changed);
        rows.extend(painted_rows(d, both_kinds(&targets)));
        let painted = super::graph::capture_series_top_paints(&before, d, &rows);
        let object = super::graph::capture_series_object_opacity(d, &changed);
        // The targets last: on two labels of one kind, the target's rows are the ones the kind keeps. Graph lines are
        // taken in paint order, so the targets are captured again on their own, after a cleared source in front of them.
        let labels = super::graph::capture_label_rows(d, &changed) | super::graph::capture_label_rows(d, &targets);
        let all: Vec<NodeId> = from.iter().chain(&targets).chain(&group).copied().collect();
        Ok(count_changed(d, &before, &all) + usize::from(kept || painted || object || labels || forgot))
    })?;
    let ids: Vec<NodeId> = cleared.iter().chain(&targets).chain(&group).copied().collect();
    s.remap_appearance_item(&before, &ids, |_| None);
    s.note_replaced_looks(&ids);
    Ok(json!({ "source": source.0, "target": target.0 }))
}

/// A group, layer or blend (no fill or stroke rows of its own unless added).
fn is_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. })
}

fn reduce_basic(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = require_whole_targets(s, p, "appearance.reduceToBasic")?;
    let (faces, edges) = contents_parts(s, p)?;
    // When every object comes out as it was, the document and its undo history stay as they are.
    let before = s.doc()?.doc.clone();
    // The Appearance panel's active row (a row of the first selected object's stack, and in each
    // other target the row equal to it there), when the command acts on that selection. The targets
    // are in paint order, so the first selected object can be any of them.
    let first = s.first_appearance_subject().and_then(|owner| ids.iter().position(|id| *id == owner.id));
    let active = match (s.appearance_item(), first) {
        (Some(index), Some(k)) if p.get("ids").is_none() && p.get("id").is_none() && !targets_contents(p)? => {
            items_per_target(&before, &ids, &[index], true, k)
        }
        _ => vec![Vec::new(); ids.len()],
    };
    super::overprint::edit_counted(s, "Reduce to Basic Appearance", |d| {
        let mut masks = TransformedMasks::default();
        for (id, at) in ids.iter().zip(&active) {
            if let Some(n) = d.node_mut(*id) {
                // The active row stays when it is a visible fill or stroke; otherwise the topmost
                // visible one of each kind does. Both lose their own transparency and effects.
                let picked = at.first().and_then(|i| n.appearance.items.get(*i)).filter(|i| i.visible()).cloned();
                let top = |fill: bool| match &picked {
                    Some(i) if i.is_fill() == fill => Some(i.clone()),
                    _ => n.appearance.items.iter().rev().find(|i| i.visible() && i.is_fill() == fill).cloned(),
                };
                let (fill, stroke) = (top(true), top(false));
                // Other objects always keep a fill row (None when there was none); a group only
                // keeps the rows it had.
                let fill =
                    (fill.is_some() || !is_group(n)).then(|| AppearanceItem::Fill(FillLayer::new(fill.map_or(Paint::None, |f| f.paint().clone()))));
                n.replace_look(Appearance { items: fill.into_iter().collect(), ..Default::default() });
                if let Some(AppearanceItem::Stroke(mut st)) = stroke {
                    st.effects.clear();
                    st.opacity = 1.0;
                    st.blend = BlendMode::Normal;
                    n.appearance.items.push(AppearanceItem::Stroke(st));
                }
                // A Live Paint group's face keeps only its fill and its edge only its stroke.
                if faces.contains(id) || edges.contains(id) {
                    keep_rows_of_kind(n, faces.contains(id));
                }
                super::object::snap_if_aligned_with(n, &mut masks);
            }
        }
        let kept = capture_series_looks(&before, d, &ids);
        let painted = super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, &ids));
        let labels = capture_row_edits(&before, d, &ids);
        Ok(count_changed(d, &before, &ids) + usize::from(kept || painted || labels))
    })?;
    s.remap_appearance_item(&before, &ids, |_| None);
    ok()
}

/// Edit each target's fill or stroke row. Selected type paths match the first listed path's row
/// by kind and rank, skipping paths without that row, and record all changes in one undo step.
/// Invalid `target` and `aligned` parameters are refused for type paths too. Supplied blends
/// must parse as blend mode names before either route edits; a null blend counts as omitted.
pub(super) fn set_item(s: &mut Session, p: &Value) -> Result<Value> {
    let idx = index_param(p, "index", "appearance.setItem")?;
    super::paint::check_keep_model(p, "appearance.setItem")?;
    check_numbers(p, &["weight", "opacity"], "appearance.setItem")?;
    check_switches(p, &["visible"], "appearance.setItem")?;
    super::paint::check_tint(p, "appearance.setItem")?;
    let paint = paint_from(s, p)?;
    let type_paths = match super::typepath::recorded_targets(s, p, "appearance.setItem")? {
        Some(ids) => ids,
        None => super::typepath::targets(s, p)?,
    };
    let blend = match p.get("blend") {
        None | Some(Value::Null) => None,
        Some(b) => Some(b.as_str().and_then(BlendMode::parse).ok_or_else(|| bad("appearance.setItem", format!("unknown blend mode {b}")))?),
    };
    // Selected type paths: the row of each one's own fills and strokes, as the panel lists them.
    if !type_paths.is_empty() {
        aligned(p, "appearance.setItem")?;
        targets_contents(p)?;
        let rows = super::typepath::rows(s, &type_paths, idx, "appearance.setItem")?;
        // A step that names its type paths by id is saved as it is.
        if super::typepath::replayable_frames(s).is_some() && !super::typepath::names_type_paths(p)? {
            s.note_journal("recordedTypePath", Value::Bool(true));
        }
        super::typepath::edit(s, &type_paths, "Appearance", |ap, id, bounds| {
            let Some(&idx) = rows.get(&id) else { return Ok(()) };
            if p.get("weight").and_then(Value::as_f64).is_none()
                && let Some(pa) = &paint
            {
                super::paint::restore_unpainted_stroke(ap, Some(idx), pa);
            }
            if let Some(item) = ap.items.get_mut(idx) {
                set_row(item, p, paint.as_ref(), blend, Some(bounds));
            }
            Ok(())
        })?;
        if let Some(pa) = &paint {
            s.remember_paint(pa);
        }
        return ok();
    }
    let ids = require_targets(s, p, "appearance.setItem")?;
    check_part_rows(s, p, aligned(p, "appearance.setItem")?, "appearance.setItem")?;
    // When every object comes out as it was, the document and its undo history stay as they are.
    let per = edit_row_indices(s, p, &ids, &[idx], "appearance.setItem")?;
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, "Appearance", |d| {
        let mut edited = Vec::new();
        // The targets that have the row: an aligned row leaves out the members of a graph's Axes or Legend group that
        // lack it, and the graph keeps the rows of the labels and lines it reached only.
        let mut reached = Vec::new();
        let mut masks = TransformedMasks::default();
        for (id, at) in ids.iter().zip(&per) {
            let Some(&idx) = at.first() else { continue };
            let Some(n) = d.node_mut(*id) else { continue };
            if p.get("weight").is_none()
                && let Some(pa) = &paint
            {
                super::paint::restore_unpainted_stroke(&mut n.appearance, Some(idx), pa);
            }
            let bounds = n.geometric_bounds();
            let Some(item) = n.appearance.items.get_mut(idx) else { continue };
            reached.push(*id);
            set_row(item, p, paint.as_ref(), blend, bounds);
            super::object::snap_if_aligned_with(n, &mut masks);
            let items = &n.appearance.items;
            if let Some(fill) =
                items.get(idx).map(AppearanceItem::is_fill).filter(|f| items.iter().rposition(|it| it.is_fill() == *f && it.visible()) == Some(idx))
            {
                edited.push((*id, fill));
            }
        }
        // The graph keeps an opacity, blend mode, paint or weight set on the topmost visible fill or stroke of its series art
        // for when it is drawn again, and hiding or showing a row changes which row that is.
        let mut opacities = top_opacity_changed(&before, d, &ids);
        if p.get("opacity").and_then(Value::as_f64).is_some() || blend.is_some() {
            opacities.extend(edited.iter().copied());
        }
        let kept =
            super::graph::capture_series_opacity(d, &opacities) | super::graph::capture_series_overprint(d, &top_overprint_changed(&before, d, &ids));
        // A weight goes with the paint of its stroke; a stroke without paint leaves the series' paint alone.
        let written = edited.iter().copied().filter(|(_, fill)| paint.is_some() || (!*fill && p.get("weight").is_some()));
        let mut rows = top_paint_changed(&before, d, &ids);
        rows.extend(painted_rows(d, written));
        let painted = super::graph::capture_series_top_paints(&before, d, &rows);
        let wrote: HashSet<NodeId> = edited.iter().map(|(id, _)| *id).collect();
        let reached = shown_rows_edited(&before, d, reached, |id| wrote.contains(&id));
        let labels = capture_row_edits(&before, d, &reached);
        // A graph line keeps what was written to its topmost visible row, also when it already showed it.
        let tops: Vec<(NodeId, usize)> = ids.iter().zip(&per).filter_map(|(id, at)| Some((*id, *at.first()?))).collect();
        // Only the values the edit applied: a null weight or opacity leaves the row as it is.
        let writes = super::graph::RowWrites {
            paint: paint.is_some(),
            weight: p.get("weight").and_then(Value::as_f64).is_some(),
            opacity: p.get("opacity").and_then(Value::as_f64).is_some(),
            blend: blend.is_some(),
            overprint: false,
        };
        let lines = super::graph::capture_line_row_writes(d, &tops, super::graph::RowWrites { weight: false, ..writes }, writes);
        Ok(count_changed(d, &before, &ids) + usize::from(kept || painted || labels || lines))
    })?;
    if let Some(pa) = &paint {
        s.remember_paint(pa);
    }
    ok()
}

/// `appearance.setItem`'s edit of fill or stroke row `item` with params `p`: its `paint` (placed on
/// `bounds`, the object's geometric bounds; a stroke's grown by its weight), a stroke's `weight`,
/// and the row's `opacity`, `blend` and `visible`.
fn set_row(item: &mut AppearanceItem, p: &Value, paint: Option<&Paint>, blend: Option<BlendMode>, bounds: Option<Rect>) {
    let (pp, op, bl, vis, bounds) = match item {
        AppearanceItem::Fill(f) => (&mut f.paint, &mut f.opacity, &mut f.blend, &mut f.visible, bounds),
        AppearanceItem::Stroke(st) => {
            if let Some(w) = p.get("weight").and_then(Value::as_f64) {
                st.width = w.max(0.0);
            }
            let bounds = bounds.map(|b| st.paint_bounds(b));
            (&mut st.paint, &mut st.opacity, &mut st.blend, &mut st.visible, bounds)
        }
    };
    if let Some(pa) = paint {
        *pp = super::gradient::place_paint(&super::paint::keep_pattern_xf(pa, p, Some(&*pp)), p, bounds);
    }
    if let Some(o) = p.get("opacity").and_then(Value::as_f64) {
        *op = percent(o);
    }
    if let Some(b) = blend {
        *bl = b;
    }
    if let Some(v) = p.get("visible").and_then(Value::as_bool) {
        *vis = v;
    }
}

/// The paint-order item indices a command acts on (`indices`, else `index`), ascending and
/// without repeats.
pub(super) fn item_indices(p: &Value, cmd: &str) -> Result<Vec<usize>> {
    let mut v = match p.get("indices") {
        Some(a) => a
            .as_array()
            .and_then(|a| a.iter().map(|x| x.as_u64().map(index)).collect::<Option<Vec<_>>>())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| bad(cmd, "`indices` must be a non-empty array of item indices"))?,
        None => vec![index_param(p, "index", cmd)?],
    };
    v.sort_unstable();
    v.dedup();
    Ok(v)
}

/// Resolve the rows to edit, checking that an aligned index names a row in the anchor's stack.
fn edit_row_indices(s: &Session, p: &Value, ids: &[NodeId], indices: &[usize], cmd: &str) -> Result<Vec<Vec<usize>>> {
    let d = &s.doc()?.doc;
    let of = design_reference(s, p, ids, cmd)?;
    let aligned = aligned(p, cmd)?;
    let anchor = aligned_anchor(s, p, ids);
    // Aligned rows are rows of the graph design's art when it is the reference, else of the anchor target.
    if aligned {
        let node = of.or_else(|| ids.get(anchor).copied()).and_then(|id| d.node(id));
        if let Some(index) = indices.iter().find(|&&index| node.is_none_or(|n| index >= n.appearance.items.len())) {
            return Err(bad(cmd, format!("no appearance item {index}")));
        }
    }
    Ok(rows_per_target(d, of, ids, indices, aligned, anchor))
}

/// `appearance.removeItem`: removes fill/stroke `index`, or every one of `indices`, from the selected objects in one undo step.
fn remove_item(s: &mut Session, p: &Value) -> Result<Value> {
    let idx = item_indices(p, "appearance.removeItem")?;
    let ids = require_targets(s, p, "appearance.removeItem")?;
    check_part_rows(s, p, aligned(p, "appearance.removeItem")?, "appearance.removeItem")?;
    // A literal index that no object has leaves the document and its undo history as they are.
    let per = edit_row_indices(s, p, &ids, &idx, "appearance.removeItem")?;
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, "Remove Item", |d| {
        // The targets that had a row to remove, as in `set_item`.
        let mut reached = Vec::new();
        let mut masks = TransformedMasks::default();
        for (id, idx) in ids.iter().zip(&per) {
            if let Some(n) = d.node_mut(*id) {
                if idx.iter().any(|i| *i < n.appearance.items.len()) {
                    reached.push(*id);
                }
                let mut idx = idx.clone();
                idx.sort_unstable();
                // From the top down, so the lower indices stay valid.
                for &i in idx.iter().rev() {
                    n.appearance.remove_item(i);
                }
                super::object::snap_if_aligned_with(n, &mut masks);
            }
        }
        let kept = capture_series_look_changes(&before, d, &ids);
        let painted = super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, &ids));
        let labels = capture_row_edits(&before, d, &shown_rows_edited(&before, d, reached, |_| false));
        Ok(count_changed(d, &before, &ids) + usize::from(kept || painted || labels))
    })?;
    // The rows removed from the active row's object, which need not come first in `ids`.
    let active = s.active_appearance_item.as_ref().map(|a| a.owner);
    let gone = active.and_then(|a| ids.iter().position(|id| *id == a)).and_then(|k| per.get(k)).unwrap_or(&idx);
    s.remap_appearance_item(&before, &ids, |a| (!gone.contains(&a)).then(|| a - gone.iter().filter(|i| **i < a).count()));
    ok()
}

/// `appearance.duplicateItem`: copies fill/stroke `index`, or the rows `indices` as one block at `to` (with the Contents row when `contents` says so), in one undo step.
fn duplicate_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.duplicateItem";
    let idx = item_indices(p, C)?;
    let to = p.get("to").map(|_| index_param(p, "to", C)).transpose()?;
    let contents = p.get("contents").map(|_| index_param(p, "contents", C)).transpose()?;
    if contents.is_some() && to.is_none() {
        return Err(bad(C, "`contents` goes with `to`"));
    }
    let ids = require_targets(s, p, C)?;
    check_part_rows(s, p, aligned(p, C)?, C)?;
    // Where the first target's copy landed, and where it landed on the active row's object (the
    // first selected one, not always the first target): copies placed at `to` land at a different
    // index on stacks of other lengths.
    let mut first_at = None;
    let active = s.active_appearance_item.as_ref().map(|a| a.owner);
    let mut active_at = None;
    // Aligned rows of a mixed selection are copied right above themselves in each object. Aligned rows of objects whose
    // stacks are the same, and rows of a graph design's art, which is left out, go to `to` as in one stack.
    // With `to`, aligned rows are rows of stacks that are all the same (the art's too), so each target takes the same
    // indices, each of which must exist.
    let per = if to.is_some() {
        let of = design_reference(s, p, &ids, C)?;
        if aligned(p, C)? && appearances_differ(&s.doc()?.doc, &with_reference(of, &ids)) {
            return Err(bad(C, "`to` takes the rows of one object's stack, not aligned rows"));
        }
        vec![idx.clone(); ids.len()]
    } else {
        edit_row_indices(s, p, &ids, &idx, C)?
    };
    let before = s.doc()?.doc.clone();
    s.edit("Duplicate Item", |d, _| {
        let mut any = false;
        // Copies that became the topmost visible row of their kind: the series stores their paint even when the object
        // showed it.
        let mut added = Vec::new();
        // The targets that took a copy, as in `set_item`.
        let mut reached = Vec::new();
        for (id, idx) in ids.iter().zip(&per) {
            let Some(n) = d.node_mut(*id) else { continue };
            let has_contents = n.contents_label().is_some();
            let ap = &mut n.appearance;
            if let Some(t) = to {
                // The copies land together at `to`, in their order; every item must exist.
                if idx.iter().any(|i| *i >= ap.items.len()) {
                    return Err(bad(C, format!("no item at one of the indices {idx:?}")));
                }
                let copies: Vec<_> = idx.iter().filter_map(|&i| ap.items.get(i).cloned()).collect();
                let at = t.min(ap.items.len());
                first_at.get_or_insert(at);
                if active == Some(*id) {
                    active_at = Some(at);
                }
                let count = copies.len();
                for (k, item) in copies.into_iter().enumerate() {
                    ap.insert_item(at + k, item);
                }
                added.extend((at..at + count).filter_map(|k| top_row_kind(ap, k)).map(|kind| (*id, kind)));
                if let Some(c) = contents.filter(|_| has_contents) {
                    ap.set_contents_at(c);
                }
                any = true;
                reached.push(*id);
                continue;
            }
            let mut idx = idx.clone();
            idx.sort_unstable();
            // From the top down, so the lower indices stay valid.
            for &i in idx.iter().rev() {
                if let Some(item) = ap.items.get(i).cloned() {
                    first_at.get_or_insert(i + 1);
                    ap.insert_item(i + 1, item);
                    // Copies below this one go in lower down, so a copy that is the topmost row of its kind stays it.
                    if let Some(kind) = top_row_kind(ap, i + 1) {
                        added.push((*id, kind));
                    }
                    any = true;
                    if reached.last() != Some(id) {
                        reached.push(*id);
                    }
                }
            }
        }
        if !any {
            return Err(bad(C, format!("no item at index {}", idx[0])));
        }
        capture_series_look_changes(&before, d, &ids);
        let mut rows = top_paint_changed(&before, d, &ids);
        let top_copies: HashSet<NodeId> = added.iter().map(|(id, _)| *id).collect();
        rows.extend(painted_rows(d, added));
        super::graph::capture_series_top_paints(&before, d, &rows);
        capture_row_edits(&before, d, &shown_rows_edited(&before, d, reached, |id| top_copies.contains(&id)));
        Ok(())
    })?;
    // Rows at or above each copy move up by one (by the block, for copies placed at `to`).
    let m = idx.len();
    let landed = active_at.or(first_at);
    // The rows copied in the active row's object, which need not come first in `ids`.
    let copied = active.and_then(|a| ids.iter().position(|id| *id == a)).and_then(|k| per.get(k)).unwrap_or(&idx);
    s.remap_appearance_item(&before, &ids, |a| {
        Some(match to {
            Some(_) => a + if landed.is_some_and(|at| at <= a) { m } else { 0 },
            None => a + copied.iter().filter(|i| **i < a).count(),
        })
    });
    ok()
}

/// `appearance.showAllHidden`: shows every hidden fill, stroke and effect of the selected objects.
fn show_all_hidden(s: &mut Session, p: &Value) -> Result<Value> {
    let roots = require_whole_targets(s, p, "appearance.showAllHidden")?;
    let before = s.doc()?.doc.clone();
    let ids = s.edit("Show All Hidden Attributes", |d, _| {
        let mut masks = TransformedMasks::default();
        let shown: Vec<NodeId> = roots
            .iter()
            .copied()
            .filter(|id| {
                d.node_mut(*id).is_some_and(|n| {
                    let shown = n.appearance.show_all();
                    if shown {
                        super::object::snap_if_aligned_with(n, &mut masks);
                    }
                    shown
                })
            })
            .collect();
        if shown.is_empty() {
            return Err(EngineError::Other("Show All Hidden Attributes: nothing is hidden".into()));
        }
        capture_series_look_changes(&before, d, &shown);
        super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, &shown));
        capture_row_edits(&before, d, &shown);
        Ok(shown)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// `appearance.moveItem`: moves fill/stroke `from` (or the Contents row) to `to`, or the rows `indices` as one block; the active item stays on its row.
fn move_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.moveItem";
    let to = index_param(p, "to", C)?;
    let aligned = aligned(p, C)?;
    if p.get("from").and_then(Value::as_str) == Some("contents") {
        // A graph series group's own Contents row, not its paths, which have none.
        let ids = edit_targets(s, p, C)?;
        if ids.is_empty() {
            return Err(bad(C, "select objects or give ids"));
        }
        // The Contents row's place counts the rows below it, which isn't one place in several different stacks either.
        if aligned && appearances_differ(&s.doc()?.doc, &with_reference(design_reference(s, p, &ids, C)?, &ids)) {
            return Err(bad(C, "rows of objects whose appearances differ can't be reordered together"));
        }
        return move_contents(s, &ids, to);
    }
    let ids = require_targets(s, p, C)?;
    check_part_rows(s, p, aligned, C)?;
    // Where an aligned row would go in each of several different stacks isn't one place.
    if aligned && appearances_differ(&s.doc()?.doc, &with_reference(design_reference(s, p, &ids, C)?, &ids)) {
        return Err(bad(C, "rows of objects whose appearances differ can't be reordered together"));
    }
    if p.get("indices").is_some() {
        if p.get("from").is_some() {
            return Err(bad(C, "give `from` or `indices`, not both"));
        }
        return move_items(s, p, &ids, to);
    }
    let from = index_param(p, "from", C)?;
    let contents = p.get("contents").map(|_| index_param(p, "contents", C)).transpose()?;
    let mut landed = to;
    let active = s.active_appearance_item.as_ref().map(|a| a.owner);
    let mut active_landed = None;
    // When every object's stack comes out as it was, the document and its undo history stay as they
    // are.
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, "Reorder Appearance", |d| {
        for id in &ids {
            let Some(n) = d.node_mut(*id) else { continue };
            landed = n.appearance.move_item(from, to).ok_or_else(|| bad(C, format!("no item at index {from}")))?;
            if active == Some(*id) {
                active_landed = Some(landed);
            }
            if let Some(k) = contents.filter(|_| n.contents_label().is_some()) {
                n.appearance.set_contents_at(k);
            }
        }
        let kept = capture_series_look_changes(&before, d, &ids);
        let painted = super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, &ids));
        let labels = super::graph::capture_label_changes(&before, d, &ids, true, None);
        Ok(count_changed(d, &before, &ids) + usize::from(kept || painted || labels))
    })?;
    // Track the row in its own object's stack, since other stacks may clamp to a different index.
    let at = active_landed.unwrap_or(landed);
    s.remap_appearance_item(&before, &ids, |a| {
        Some(if a == from {
            at
        } else if from < a && a <= at {
            a - 1
        } else if at <= a && a < from {
            a + 1
        } else {
            a
        })
    });
    Ok(json!({ "index": landed }))
}

/// `appearance.moveItem {indices}`: move several items as one block (the lowest landing at `to`),
/// placing the Contents row with `contents` when given, as one undo step. The active row moves with
/// its row; the rows the block passes are renumbered.
fn move_items(s: &mut Session, p: &Value, ids: &[NodeId], to: usize) -> Result<Value> {
    const C: &str = "appearance.moveItem";
    let idx = item_indices(p, C)?;
    let contents = p.get("contents").map(|_| index_param(p, "contents", C)).transpose()?;
    // Where the block landed on the first target (stacks of other lengths clamp `to` differently):
    // the result, as the panel lists the first object's stack.
    let mut first_landed = None;
    // Where it landed on the active row's object: the active row is in its stack.
    let active = s.active_appearance_item.as_ref().map(|a| a.owner);
    let mut active_landed = None;
    let before = s.doc()?.doc.clone();
    super::overprint::edit_counted(s, "Reorder Appearance", |d| {
        for id in ids {
            let Some(n) = d.node_mut(*id) else { continue };
            let landed = n.appearance.move_items(&idx, to).ok_or_else(|| bad(C, format!("no item at one of the indices {idx:?}")))?;
            first_landed.get_or_insert(landed);
            if active == Some(*id) {
                active_landed = Some(landed);
            }
            if let Some(k) = contents.filter(|_| n.contents_label().is_some()) {
                n.appearance.set_contents_at(k);
            }
        }
        let kept = capture_series_look_changes(&before, d, ids);
        let painted = super::graph::capture_series_top_paints(&before, d, &top_paint_changed(&before, d, ids));
        let labels = super::graph::capture_label_changes(&before, d, ids, true, None);
        Ok(count_changed(d, &before, ids) + usize::from(kept || painted || labels))
    })?;
    let m = idx.len();
    let landed = first_landed.unwrap_or(to);
    let at = active_landed.unwrap_or(landed);
    s.remap_appearance_item(&before, ids, |a| {
        Some(match idx.iter().position(|i| *i == a) {
            Some(k) => at + k,
            None => {
                // Its place among the unmoved rows, then above the block if it is at or above it.
                let r = a - idx.iter().filter(|i| **i < a).count();
                if r < at { r } else { r + m }
            }
        })
    });
    Ok(json!({ "index": landed }))
}

/// `appearance.moveItem {from: "contents"}`: put the Contents (Characters) row of each target that
/// has one above its bottom `to` items.
fn move_contents(s: &mut Session, ids: &[NodeId], to: usize) -> Result<Value> {
    // When every Contents row is above the bottom `to` items already, the document and its undo
    // history stay as they are.
    let before = s.doc()?.doc.clone();
    let mut slot = None;
    super::overprint::edit_counted(s, "Reorder Appearance", |d| {
        for id in ids {
            let Some(n) = d.node_mut(*id).filter(|n| n.contents_label().is_some()) else { continue };
            n.appearance.set_contents_at(to);
            slot.get_or_insert(n.appearance.contents_at());
        }
        slot.ok_or_else(|| bad("appearance.moveItem", "only groups, layers, type and images have a Contents (Characters) row"))?;
        // A graph label's kind keeps where its rows paint relative to the characters, from the labels the move changed.
        let labels = capture_row_edits(&before, d, &shown_rows_edited(&before, d, ids.to_vec(), |_| false));
        Ok(count_changed(d, &before, ids) + usize::from(labels))
    })?;
    Ok(json!({ "contents": slot }))
}

fn target_contents(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.targetContents";
    let displayed = match p.get("displayed") {
        None => false,
        Some(v) => {
            let displayed = v.as_bool().ok_or_else(|| bad(C, "`displayed` must be true or false"))?;
            if p.get("ids").is_some() || p.get("id").is_some() || targets_contents(p)? {
                return Err(bad(C, "`displayed` cannot accompany `ids`, `id` or `target: \"contents\"`"));
            }
            displayed
        }
    };
    let mut roots = targets_from_roots(s, p, displayed)?;
    let ids: Vec<NodeId> = {
        let st = s.doc()?;
        let d = &st.doc;
        if displayed && st.selection.target.is_none() {
            let mut listed: HashSet<NodeId> = roots.iter().copied().collect();
            for &id in &st.selection.objects {
                if d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. })) && listed.insert(id) {
                    roots.push(id);
                }
            }
            roots = outermost(d, roots);
        }
        let isolation = st.isolation.filter(|_| displayed);
        let group_or_layer = |n: &Node| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        let editable = d.editable();
        roots
            .into_iter()
            .filter_map(|id| match isolation {
                Some(iso) if vectorcraft_tools::in_isolation(d, Some(id), iso) => {
                    d.node(iso).filter(|n| group_or_layer(n) || (iso != id && matches!(n.kind, NodeKind::Compound { .. })))
                }
                _ if vectorcraft_tools::in_isolation(d, isolation, id) => d.node(id).filter(|n| group_or_layer(n)),
                _ => None,
            })
            .flat_map(|n| n.children().into_iter().flatten())
            .filter(|c| !c.is_ruler_guide() && !(s.menu.guides_locked && c.is_guide()) && editable(c.id))
            .map(|c| c.id)
            .collect()
    };
    if ids.is_empty() {
        return Err(bad(C, "select a container with selectable members"));
    }
    s.select(|_, sel| sel.set(ids))?;
    Ok(json!({ "ids": s.doc()?.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// What the Eyedropper picked up last: a copy of the object, and the byte of the character of type it was clicked on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sample {
    node: Arc<Node>,
    at: Option<usize>,
}

/// The `at` of `appearance.copyFrom`: the byte of the character of `source` that gives its attributes.
fn clicked_character(source: Option<&Node>, p: &Value, reverse: bool) -> Result<Option<usize>> {
    const C: &str = "appearance.copyFrom";
    if p.get("at") == Some(&Value::Null) {
        return Err(bad(C, "`at` must be a number, not null"));
    }
    let Some(at) = super::textedit::offset_given(p, "at", C)? else { return Ok(None) };
    if reverse {
        return Err(bad(C, "`at` cannot be combined with `reverse`, which copies onto `source`"));
    }
    match source.map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if t.run_with(at).is_some() => Ok(Some(at)),
        Some(NodeKind::Text(_)) => Err(bad(C, "`at` is past the end of the text of `source`")),
        Some(_) => Err(bad(C, "`at` needs type as `source`")),
        // The copy itself refuses a missing object.
        None => Ok(Some(at)),
    }
}

/// The run of `t` that gives its character attributes: the one with the character at byte `at`, else the first.
fn sampled_run(t: &vectorcraft_doc::TextObject, at: Option<usize>) -> Option<&vectorcraft_doc::TextRun> {
    at.and_then(|at| t.run_with(at)).or(t.runs.first())
}

/// The attributes of the paragraph of `t` with the character at byte `at`, else of the first paragraph.
fn sampled_para(t: &vectorcraft_doc::TextObject, at: Option<usize>) -> &ParaStyle {
    at.map_or(&t.para, |at| t.para_at(t.paragraphs_in(at, at).start))
}

/// Give paragraph `p` the attributes `from` of another paragraph of its own type (`own`) or of other type. Within one
/// type object, each paragraph keeps the number its list starts at.
fn give_paragraph(p: &mut ParaStyle, from: &ParaStyle, own: bool) {
    let start = p.list.and_then(|l| l.start);
    p.clone_from(from);
    if let Some(l) = p.list.as_mut().filter(|_| own) {
        l.start = start;
    }
}

/// Pick the first Live Paint group or painted leaf in selection order, or use the remembered sample.
fn reverse_source(s: &Session, selected: &[NodeId]) -> Result<Option<NodeId>> {
    let d = &s.doc()?.doc;
    for root in selected.iter().filter_map(|id| d.node(*id)).map(|n| super::appearance_owner(d, n)) {
        if live_paint_look(root).is_some() {
            return Ok(Some(root.id));
        }
        let (_, _, hidden) = super::paint::live_paint_split(d, &[root.id]);
        if let Some(leaf) = leaf_targets(s, &[root.id])?.into_iter().find(|id| !hidden.contains(id)) {
            return Ok(Some(leaf));
        }
    }
    if s.eyedropper_sample.is_some() { Ok(None) } else { Err(bad("appearance.copyFrom", "select the object to copy from")) }
}

/// Keep editable targets, including type that can take its own character's attributes.
fn copy_targets(
    d: &Document,
    mut targets: Vec<NodeId>,
    source: Option<NodeId>,
    character_source: Option<NodeId>,
    hidden: &HashSet<NodeId>,
) -> Result<(Vec<NodeId>, bool)> {
    let mut inside_source = HashSet::new();
    if let Some(n) = source.and_then(|id| d.node(id)).filter(|n| is_live_paint(n)) {
        n.walk(&mut |c| {
            inside_source.insert(c.id);
        });
    }
    targets.retain(|id| (Some(*id) != source || Some(*id) == character_source) && !hidden.contains(id) && !inside_source.contains(id));
    let mut targets = without_design_art(d, targets, "appearance.copyFrom")?;
    let source_selected = character_source.is_some_and(|id| targets.contains(&id));
    targets.retain(|id| Some(*id) != source);
    Ok((targets, source_selected))
}

/// Sample enabled attributes with transform-aware character dimensions and atomic validation.
fn copy_from(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.copyFrom";
    let clicked = object_param(p, "source", C)?.ok_or_else(|| bad(C, "missing `source` id"))?;
    // An object in a compound gives the appearance that draws it, the compound's, which is not one of its own targets.
    let d = &s.doc()?.doc;
    let clicked = d.node(clicked).map_or(clicked, |n| super::appearance_owner(d, n).id);
    let (reverse, append) = (switch_or(p, "reverse", false, C)?, switch_or(p, "append", false, C)?);
    let defaults_only = switch_or(p, "defaultsOnly", false, C)?;
    if defaults_only && (reverse || append || p.get("ids").is_some()) {
        return Err(bad(C, "`defaultsOnly` cannot be combined with `ids`, `reverse` or `append`"));
    }
    let clicked_at = clicked_character(d.node(clicked), p, reverse)?;
    let attrs = s.prefs.eyedropper.attrs(p).map_err(|e| bad(C, e))?;
    // An object of a dynamic symbol instance's art selected with Direct Selection takes the clicked
    // object's fill and stroke, as the Eyedropper Options allow, for this instance only. A source
    // that is not a path, compound path or type (a symbol instance's own appearance is empty) and
    // options that pick up neither color are refused, and the paint defaults stay as they are. A
    // path of a compound path stands for the compound path, which holds the paint.
    if !reverse
        && !append
        && !defaults_only
        && p.get("ids").is_none()
        && let Some((id, path)) = super::brushsym::selected_paint_part(s)?
    {
        let d = &s.doc()?.doc;
        let src = Arc::new(d.node(clicked).ok_or(EngineError::NoNode(clicked))?.clone());
        // Type with rows of its own gives the paints a pick onto whole objects takes from it ([`Picked::of`]).
        let picked = Picked::of(&src, clicked_at);
        let (fill, stroke) = if matches!(src.kind, NodeKind::Text(_)) && (clicked_at.is_some() || !src.appearance.items.is_empty()) {
            (picked.appearance.fill_paint(), picked.appearance.stroke_paint())
        } else {
            (super::paint::proxy_paint(&src, false, None), super::paint::proxy_paint(&src, true, None))
        };
        let a = attrs.appearance;
        // A compound shape has a fill and stroke to give, though an object of a symbol's art cannot be one.
        let gives_paint = vectorcraft_doc::symbol_overrides::takes_part_paint(&src) || src.is_compound_shape();
        if !gives_paint || !(a.fill.color || a.stroke.color) {
            return Err(super::brushsym::part_only());
        }
        super::brushsym::edit_part(s, id, &path, "Eyedropper", |o| {
            if a.fill.color {
                o.fill = Some(fill);
            }
            if a.stroke.color {
                o.stroke = Some(stroke);
            }
        })?;
        // The clicked object becomes the Eyedropper's sample, and new art takes its paint.
        picked.to_defaults(s, &attrs.appearance);
        s.eyedropper_sample = Some(Sample { node: src, at: clicked_at });
        return Ok(json!({ "ids": [id.0] }));
    }
    let copy_ids = if defaults_only { None } else { ids_param(p, "ids", C)? };
    if !defaults_only && copy_ids.is_none() && s.doc()?.selection.is_type_paths() {
        return Err(bad(C, "select whole objects or give explicit ids to copy an appearance"));
    }
    let range = if !defaults_only && !reverse && !append && p.get("ids").is_none() {
        super::textedit::editing_range(s)?.filter(|(_, a, b)| a != b)
    } else {
        None
    };
    let selected = if defaults_only {
        vec![]
    } else {
        match copy_ids {
            Some(v) => outermost(&s.doc()?.doc, v),
            None => selected_roots(s)?,
        }
    };
    // A pick of some attributes onto the selection writes the focal fill and stroke of each selected object: the
    // Appearance panel's active row where it is a row of that kind, else the topmost one. A whole pick replaces the
    // stack, except on type with an active object paint row.
    let whole = attrs.appearance.fill == FillAttrs::ALL && attrs.appearance.stroke == StrokeAttrs::ALL;
    let focal = if !defaults_only && !reverse && !append && p.get("ids").is_none() { focal_rows(s, p, &selected)? } else { HashMap::new() };
    let (source, targets) =
        if reverse { (reverse_source(s, &selected)?, leaf_targets(s, &[clicked])?) } else { (Some(clicked), leaf_targets(s, &selected)?) };
    // A whole Live Paint group takes the fill attributes on its faces and the stroke attributes on its edges, and its
    // hidden source paths keep their paint.
    let roots = if reverse { vec![clicked] } else { selected };
    let (faces, edges, hidden) = super::paint::live_paint_split(&s.doc()?.doc, &roots);
    // Some(true) for a face, Some(false) for an edge.
    let part_of = |id: &NodeId| {
        if faces.contains(id) {
            Some(true)
        } else if edges.contains(id) {
            Some(false)
        } else {
            None
        }
    };
    let attrs_for = |id: &NodeId| {
        let mut a = attrs;
        match part_of(id) {
            Some(true) => a.appearance.stroke = StrokeAttrs::NONE,
            Some(false) => a.appearance.fill = FillAttrs::NONE,
            None => {}
        }
        a
    };
    let character_source = source.filter(|_| clicked_at.is_some() && !append);
    let (mut targets, source_selected) = copy_targets(&s.doc()?.doc, targets, source, character_source, &hidden)?;
    let sample = match source {
        Some(id) => {
            let n = s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?;
            Sample { node: Arc::new(live_paint_look(n).unwrap_or_else(|| n.clone())), at: clicked_at }
        }
        None => s.eyedropper_sample.clone().ok_or_else(|| bad(C, "select the object to copy from"))?,
    };
    let story = super::textedit::editing_story(s);
    let mut picked = Picked::of(&sample.node, sample.at);
    picked.itself = character_source.filter(|_| picked.differs_in_itself(&sample.node, source_selected, range, &story, &attrs));
    targets.extend(picked.itself);
    let picked = picked;
    // The highlighted characters' type objects and ranges: after Select All in threaded text, all
    // the text of every frame of the story, in place of the object selection. A frame the attributes
    // come from takes them only when a character of it was clicked.
    let ranges: Vec<(NodeId, Option<(usize, usize)>)> = match range {
        Some((id, _, _)) if story.contains(&id) => {
            targets.clear();
            story.iter().copied().filter(|f| Some(*f) != source || picked.itself == source).map(|f| (f, None)).collect()
        }
        Some((id, start, end)) if character_source == Some(id) && source_selected => {
            // A click on the same type targets only the highlight, even when it already matches.
            targets.clear();
            picked.itself.into_iter().map(|id| (id, Some((start, end)))).collect()
        }
        Some((id, start, end)) if targets.contains(&id) => vec![(id, Some((start, end)))],
        _ => vec![],
    };
    let target_ids = || targets.iter().copied().filter(|_| ranges.is_empty()).chain(ranges.iter().map(|(id, _)| *id));
    // Prepare every dimensional copy before changing defaults or the remembered sample. A bad
    // source or target transform must refuse the entire pick, including a multi-frame range.
    let characters = if attrs.character && !append {
        let d = &s.doc()?.doc;
        copied_character_styles(&sample, picked.itself, target_ids().filter_map(|id| d.node(id)))?
    } else {
        HashMap::new()
    };
    // Character styles cannot represent object transparency. Refuse before even changing
    // paint defaults; applying it to the object would also alter the unselected characters.
    if attrs.appearance.transparency {
        for (id, _) in ranges.iter().filter(|(id, _)| picked.itself != Some(*id)) {
            let target = s.doc()?.doc.node(*id).ok_or(EngineError::NoNode(*id))?;
            if picked.opacity != 1.0 || picked.blend != BlendMode::Normal || target.opacity != 1.0 || target.blend != BlendMode::Normal {
                return Err(bad(
                    C,
                    "object transparency cannot be sampled onto highlighted characters; disable Transparency in Eyedropper Options or select the whole object",
                ));
            }
        }
    }
    // The session's bounds check follows the selection. Check text targets reached through
    // explicit IDs, a reverse pick, or a highlighted story as well. Paragraph changes can
    // move point text even when character copying is disabled.
    let text_ids: Vec<_> = if attrs.paragraph && !append && picked.text.is_some() {
        let d = &s.doc()?.doc;
        target_ids().filter(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))).collect()
    } else {
        characters.keys().copied().collect()
    };
    let check_text_bounds = |d: &Document| {
        if !text_ids.is_empty() && !crate::sanity::objects_in_range(d, &text_ids) {
            return Err(bad(C, "sampled text would exceed the canvas (coordinates out of range)"));
        }
        Ok(())
    };
    // Remember the pick only after the document edit has passed its own validation.
    let finish = |s: &mut Session, ids: &[NodeId]| {
        if !reverse {
            if !defaults_only {
                s.eyedropper_sample = Some(sample);
            }
            picked.to_defaults(s, &attrs.appearance);
        }
        json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
    };
    if (targets.is_empty() && ranges.is_empty()) || attrs.is_empty() {
        return Ok(finish(s, &[]));
    }
    // What a graph keeps for the kind of a label whose whole text took the pick: the attributes the pick gave its
    // characters, with a picked gradient fitted to each label, and the picked paragraph attributes.
    let source_rows = picked.placed(None);
    let kept_para = picked.text.as_ref().filter(|_| attrs.paragraph).map(|(_, para)| para);
    // The characters of paragraphs that take another paragraph style take what it sets, and so do those a graph keeps
    // for the kind of such a label. `label_styles`: the paragraph style the graph keeps for each target label.
    let styles = TypeStyles::of(&s.doc()?.doc);
    let label_styles: HashMap<NodeId, Option<String>> = if kept_para.is_some() && !append && styles.holds_chars() {
        super::graph::kept_label_para_styles(&s.doc()?.doc, target_ids())
    } else {
        HashMap::new()
    };
    let label_changes = std::cell::RefCell::new(TypeChanges::new(styles.clone(), styles.clone()));
    let mut changes = TypeChanges::new(styles.clone(), styles.clone());
    let kept_characters = super::graph::kept_label_characters(&s.doc()?.doc, &characters);
    let kept_text = |id: NodeId, st: &mut CharStyle| {
        if let (Some(from), Some(para)) = (label_styles.get(&id), kept_para) {
            let placed = super::textstyles::with_style_placement(&styles, from.as_deref(), st);
            let followed = label_changes.borrow_mut().follow(from.as_deref(), para.style_name.as_deref(), &placed);
            if let Some(mut followed) = followed {
                super::textstyles::without_new_placement(&mut followed, st);
                *st = followed;
            }
        }
        if let Some(cs) = kept_characters.get(&id) {
            Picked::characters(st, cs);
        }
        let own = picked.own_characters(id);
        run_attrs(st, own.unwrap_or(&source_rows), &attrs.appearance, own.is_some());
        if attrs.appearance.fill.color {
            st.fill = super::gradient::fitted_to_labels(&st.fill);
        }
        if attrs.appearance.stroke.color {
            st.stroke = super::gradient::fitted_to_labels(&st.stroke);
        }
    };
    // Only a pick that applies character attributes, a paragraph style or the paints, transparency, overprint and
    // stroke options characters take changes what a kind keeps for its characters.
    let (f, k) = (attrs.appearance.fill, attrs.appearance.stroke);
    let to_characters = (attrs.character && picked.text.is_some())
        || !label_styles.is_empty()
        || f.color
        || f.transparency
        || f.overprint
        || k.color
        || k.transparency
        || k.overprint
        || k.weight
        || k.cap
        || k.join
        || k.miter
        || k.dash;
    let kept_text: Option<super::graph::LabelTextChange> = to_characters.then_some(&kept_text);
    // The blend modes of the picked fill and stroke that characters did not take.
    let mut lost_blends: Vec<BlendMode> = Vec::new();
    // The labels whose fill follows the picked paragraph style, since the pick gives them no fill itself.
    let following = |ids: &[NodeId]| -> Vec<NodeId> { ids.iter().copied().filter(|id| !f.color && label_styles.contains_key(id)).collect() };
    if !ranges.is_empty() {
        let ids: Vec<NodeId> = ranges.iter().map(|(f, _)| *f).collect();
        let before = s.doc()?.doc.clone();
        let labels = super::graph::graph_labels_among(&before, &ids);
        // The labels whose whole text is highlighted.
        let whole: Vec<NodeId> = ranges
            .iter()
            .filter(|(id, range)| match (range, before.node(*id).map(|n| &n.kind)) {
                (None, _) => true,
                (Some((start, end)), Some(NodeKind::Text(t))) => *start == 0 && *end >= vectorcraft_text::edit::runs_len(&t.runs),
                _ => false,
            })
            .map(|(id, _)| *id)
            .collect();
        super::overprint::edit_counted(s, "Eyedropper", |d| {
            let legends = super::textstyles::LegendFills::before(d, &following(&whole));
            for &(id, range) in &ranges {
                let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
                let (start, end) = range.unwrap_or((0, vectorcraft_text::edit::runs_len(&t.runs)));
                // The characters follow the picked paragraph style before they and their paragraphs take the pick.
                let picked_para = picked.text.as_ref().filter(|_| attrs.paragraph).map(|(_, para)| para);
                let leading_at = picked_para.and_then(|para| {
                    let paras = t.paragraphs_in(start, end);
                    let label = labels.contains(&id).then_some(&styles);
                    super::textstyles::follow_paragraph_style(t, &mut changes, paras, &para.style_name, label)
                });
                picked.type_attrs(t, Some((start, end)), &attrs, characters.get(&id), picked.itself == Some(id));
                let placed = picked.placed_on_characters(id, Some(t.local_bounds()));
                vectorcraft_text::edit::style_range(&mut t.runs, start, end, |st| {
                    run_attrs(st, &placed, &attrs.appearance, picked.itself == Some(id));
                    lost_blends.extend(blends_lost_on_characters(st, &placed, &attrs.appearance));
                });
                // With Block on, a leading the picked paragraph style gives goes to the line gap, which
                // a pick of character attributes leaves as it is.
                match leading_at.filter(|_| !attrs.character) {
                    Some(at) => super::typecmd::refresh_with_given_leading(t, at),
                    None => super::typecmd::refresh_bounds(t),
                }
            }
            check_text_bounds(d)?;
            let labels = super::graph::capture_label_text(d, &whole, kept_text, kept_para)?;
            legends.settle(d, &styles, None);
            Ok(count_changed(d, &before, &ids) + usize::from(labels))
        })?;
        return Ok(with_lost_blends(finish(s, &ids), &lost_blends));
    }
    // When every target comes out as it was, the document and its undo history stay as they are.
    let before = s.doc()?.doc.clone();
    // A graph label takes the paints on its characters, which the graph keeps for its kind of label.
    let labels = super::graph::graph_labels_among(&before, &targets);
    // The targets whose whole stack the pick replaces, effects included.
    let mut restacked: Vec<NodeId> = Vec::new();
    super::overprint::edit_counted(s, "Eyedropper", |d| {
        let legends = super::textstyles::LegendFills::before(d, &following(&targets));
        let mut masks = TransformedMasks::default();
        for id in &targets {
            if let Some(n) = d.node_mut(*id) {
                match part_of(id) {
                    Some(fill) if whole && !append => picked.apply_rows(n, &attrs, fill),
                    // `append` does not add the picked object effects to a face or edge, as a whole pick keeps the part's
                    // own; a row's effects go with the row.
                    Some(_) => {
                        let effects = n.appearance.effects.len();
                        picked.follow_paragraphs(n, &attrs_for(id), append, &mut changes, None);
                        picked.apply(n, &attrs_for(id), append, characters.get(id), Focal::default(), false);
                        n.appearance.effects.truncate(effects);
                    }
                    None => {
                        let focal = focal.get(id).copied().unwrap_or_default();
                        let label = labels.contains(id).then_some(&styles);
                        picked.follow_paragraphs(n, &attrs_for(id), append, &mut changes, label);
                        let applied = picked.apply(n, &attrs_for(id), append, characters.get(id), focal, label.is_none());
                        restacked.extend(applied.restacked.then_some(*id));
                        lost_blends.extend(applied.lost_blends);
                    }
                }
                super::object::snap_if_aligned_with(n, &mut masks);
            }
        }
        check_text_bounds(d)?;
        // The paints the pick wrote, with a weight going with the paint of its stroke, as in `set_item`. `append` adds
        // only the colors of the visible rows the source has.
        let (fill, stroke) = (attrs.appearance.fill, attrs.appearance.stroke);
        let source_has = |kind: bool| picked.appearance.items.iter().any(|it| it.is_fill() == kind);
        let source_shows = |kind: bool| picked.appearance.items.iter().any(|it| it.is_fill() == kind && it.visible());
        // A whole pick replaces the stack: it removes the rows of a kind the source has no row of.
        let whole = fill == FillAttrs::ALL && stroke == StrokeAttrs::ALL;
        let (paints, opacities) = if append {
            let rows = (fill.color && source_shows(true), stroke.color && source_shows(false));
            (rows, rows)
        } else {
            (
                (fill.color, stroke.color || (stroke.weight && source_has(false))),
                (fill.transparency && (whole || source_has(true)), stroke.transparency && (whole || source_has(false))),
            )
        };
        // A pick of some attributes edits the topmost row of its kind, which may be hidden; `append` and a whole pick write rows.
        let rows_written = append || whole;
        let top_shows = |id: NodeId, kind: bool| {
            let items = d.node(id).map_or(&[][..], |n| &n.appearance.items[..]);
            items.iter().rev().find(|it| it.is_fill() == kind).is_some_and(|it| it.visible())
        };
        let written = |(fill, stroke): (bool, bool)| -> Vec<(NodeId, bool)> {
            targets
                .iter()
                .flat_map(|id| [fill.then_some((*id, true)), stroke.then_some((*id, false))])
                .flatten()
                .filter(|(id, kind)| rows_written || top_shows(*id, *kind))
                .collect()
        };
        // A pick of the overprint writes it on the rows of the kinds the source has; `append` and a whole pick write it with
        // their rows.
        let overprints =
            if append { paints } else { (fill.overprint && (whole || source_has(true)), stroke.overprint && (whole || source_has(false))) };
        let mut opacity_rows = top_opacity_changed(&before, d, &targets);
        // A written row that had paint before the pick counts too when the pick left it without paint, as in
        // `capture_series_writes`.
        opacity_rows.extend(painted_rows(&before, written(opacities)));
        opacity_rows.extend(painted_rows(d, written(opacities)));
        let mut overprint_rows = top_overprint_changed(&before, d, &targets);
        overprint_rows.extend(painted_rows(&before, written(overprints)));
        overprint_rows.extend(painted_rows(d, written(overprints)));
        let mut rows = top_paint_changed(&before, d, &targets);
        rows.extend(painted_rows(d, written(paints)));
        let kept = super::graph::capture_series_opacity(d, &opacity_rows) | super::graph::capture_series_overprint(d, &overprint_rows);
        let painted = super::graph::capture_series_top_paints(&before, d, &rows);
        // A pick of the object's transparency writes it on every target.
        let objects = if attrs.appearance.transparency { targets.clone() } else { object_opacity_changed(&before, d, &targets) };
        let object = super::graph::capture_series_object_opacity(d, &objects);
        // Graph labels keep their new rows, characters and paragraphs per kind of label.
        // On type, only `append` adds rows and a transparency pick changes the object's opacity and blend mode; the other
        // attributes go to the characters. Without a transparency pick, the object opacity and blend mode a kind keeps stay,
        // also when the label or line picked onto still shows other ones until the graph is drawn again. `append` keeps
        // only the kinds of row it added; a row of the other kind stays as the kind keeps it.
        let transparency = attrs.appearance.transparency;
        let rows = if append {
            super::graph::capture_label_kind_rows(d, &targets, paints, transparency)
        } else {
            // Type that takes the attributes of its own character keeps its object opacity and blend mode.
            let others: Vec<NodeId> = targets.iter().copied().filter(|id| picked.itself != Some(*id)).collect();
            transparency && super::graph::capture_label_object_opacity(d, &others)
        };
        // `append` adds rows and leaves the characters as they were.
        let text = !append && super::graph::capture_label_text(d, &targets, kept_text, kept_para)?;
        legends.settle(d, &styles, None);
        // A graph line is a path: a whole pick and `append` write its rows. A pick of some attributes keeps those it
        // changed, and the rest stay as its kind keeps them, which the line may not show yet. Row attributes the graph
        // does not keep for its lines (caps, joins, miter limit, dashes) leave what its kind keeps as it is.
        let lines = match (rows_written, transparency) {
            _ if append => super::graph::capture_line_kind_rows(d, &targets, paints, transparency),
            (true, true) => super::graph::capture_line_rows(d, &targets),
            (true, false) => super::graph::capture_line_fill_stroke_rows(d, &targets),
            (false, _) => {
                // The topmost row of each kind, which the pick wrote: what it wrote is kept also when the line showed it.
                let tops: Vec<(NodeId, usize)> = targets
                    .iter()
                    .filter_map(|id| d.node(*id).map(|n| (*id, &n.appearance.items)))
                    .flat_map(|(id, items)| {
                        [true, false].into_iter().filter_map(move |kind| items.iter().rposition(|it| it.is_fill() == kind).map(|at| (id, at)))
                    })
                    .collect();
                // A transparency pick applies the row's opacity and blend mode together.
                let on_fill =
                    super::graph::RowWrites { paint: fill.color, weight: false, opacity: opacities.0, blend: opacities.0, overprint: overprints.0 };
                let on_stroke = super::graph::RowWrites {
                    paint: stroke.color,
                    weight: stroke.weight && source_has(false),
                    opacity: opacities.1,
                    blend: opacities.1,
                    overprint: overprints.1,
                };
                super::graph::capture_line_changes(&before, d, &targets) | super::graph::capture_line_row_writes(d, &tops, on_fill, on_stroke)
            }
        };
        Ok(count_changed(d, &before, &targets) + usize::from(kept || painted || object || rows || text || lines))
    })?;
    s.note_replaced_looks(&restacked);
    let after = &s.doc()?.doc;
    // History drops the baseline lookup cache. Batch paths read it without rebuilding that cache.
    let paths = if whole || append { before.index_paths(targets.iter().copied()) } else { Default::default() };
    let changed_stacks: Vec<NodeId> = if whole || append {
        targets
            .iter()
            .copied()
            .filter(|id| {
                paths
                    .get(id)
                    .and_then(|path| before.node_at(path))
                    .is_some_and(|n| after.node(*id).is_some_and(|after| n.appearance != after.appearance))
            })
            .collect()
    } else {
        vec![]
    };
    // Appending adds rows above the active row, or right below the Characters row, which moves an active row above the
    // characters up. It records the baseline for undoing the added rows either way.
    if append {
        let first = s.first_appearance_subject().map(|owner| owner.id);
        let slot = |d: &Document| first.and_then(|id| d.node_uncached(id)).map_or(0, |n| n.appearance.contents_at());
        let (was, now) = (slot(&before), slot(&s.doc()?.doc));
        s.remap_appearance_item(&before, &changed_stacks, |i| Some(if i >= was { i + now.saturating_sub(was) } else { i }));
    }
    // Replacing a stack invalidates its row even when explicit targets bypass focal-row selection.
    if whole && !append {
        let replaced: Vec<NodeId> = changed_stacks
            .into_iter()
            .filter(|id| {
                paths.get(id).and_then(|path| before.node_at(path)).is_some_and(|n| match &n.kind {
                    // Type without rows can get some from other type.
                    NodeKind::Text(_) => !labels.contains(id) && focal.get(id).copied().unwrap_or_default() == Focal::default(),
                    _ => true,
                })
            })
            .collect();
        s.remap_appearance_item(&before, &replaced, |_| None);
    }
    // A fill a pick of some attributes created at the bottom of the stack the active row belongs to moves that row up one.
    if !whole
        && !append
        && let Some(first) = s.first_appearance_subject().map(|owner| owner.id)
        && targets.contains(&first)
    {
        let rows = |d: &Document| {
            d.node_uncached(first).map_or((0, false), |n| (n.appearance.items.len(), n.appearance.items.iter().any(|it| it.is_fill())))
        };
        let ((was, had_fill), (now, _)) = (rows(&before), rows(&s.doc()?.doc));
        if !had_fill && now > was {
            s.remap_appearance_item(&before, &[first], |i| Some(i + 1));
        }
    }
    Ok(with_lost_blends(finish(s, &targets), &lost_blends))
}

/// The focal fill and stroke for a partial pick or a whole pick onto type with an active object row
/// (paint-order indices; `None`: the topmost row of that kind).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Focal {
    fill: Option<usize>,
    stroke: Option<usize>,
}

/// The focal rows of each of `roots` (the selected objects): the Appearance panel's active row is the focal row of its
/// kind in the first selected object's stack, and in each other root the row equal to it there, else the row at the
/// same place ([`ItemTarget::per_target`]). The other kind keeps its topmost row. A root without a matching row of the
/// active kind, and every root while no row is active, is left out: its focal rows are its topmost ones. So is a part
/// of a graph (a path directly in a series, an axis line, tick mark or radar ring, a label), whose topmost rows the
/// graph keeps.
fn focal_rows(s: &Session, p: &Value, roots: &[NodeId]) -> Result<HashMap<NodeId, Focal>> {
    const C: &str = "appearance.copyFrom";
    // The command has no `item` param: only the panel's active row counts.
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.remove("item");
    }
    let item = item_target(s, &q, C)?;
    if item == ItemTarget::Top {
        return Ok(HashMap::new());
    }
    let st = s.doc()?;
    let d = &st.doc;
    let roots = appearance_owners(st, roots);
    let in_series = |id: NodeId| d.parent_of(id).and_then(|g| d.node(g)).is_some_and(|g| super::graph::is_series_group(d, g));
    let labels = super::graph::graph_labels_among(d, &roots);
    let active_fill = item.of_kind(s, true) != ItemTarget::Top;
    let mut out = HashMap::new();
    for (id, at) in roots.iter().zip(item.per_target(s, &roots)) {
        if in_series(*id) || super::graph::is_graph_line(d, *id) || labels.contains(id) {
            continue;
        }
        let (Some(n), Some(at)) = (d.node(*id), at) else { continue };
        // A mapped index belongs only to the anchor row's kind, even when the target has another kind there.
        let focal = if active_fill {
            Focal { fill: at.resolve(&n.appearance, true, C)?, ..Focal::default() }
        } else {
            Focal { stroke: at.resolve(&n.appearance, false, C)?, ..Focal::default() }
        };
        if focal != Focal::default() {
            out.insert(*id, focal);
        }
    }
    Ok(out)
}

/// Read source typography in document space, then compensate for each target's transform.
/// Paint stays in its existing sampling path; character scale never changes object placement.
/// `itself`, the target that is the source, takes the character's style as it is.
fn copied_character_styles<'a>(
    source: &Sample,
    itself: Option<NodeId>,
    targets: impl Iterator<Item = &'a Node>,
) -> Result<HashMap<NodeId, CharStyle>> {
    const C: &str = "appearance.copyFrom";
    let mut styles = HashMap::new();
    let at = source.at;
    let NodeKind::Text(source) = &source.node.kind else { return Ok(styles) };
    let Some(run) = sampled_run(source, at) else { return Ok(styles) };
    if let Some(id) = itself {
        styles.insert(id, run.style.clone());
    }
    let mut targets = targets
        .filter(|n| itself != Some(n.id))
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((n.id, t)),
            _ => None,
        })
        .peekable();
    if targets.peek().is_none() {
        return Ok(styles);
    }
    let effective = source.effective_char_style(&run.style).ok_or_else(|| bad(C, "source text transform is collapsed or unrepresentable"))?;
    if !copied_dimensions_fit(&run.style, &effective) {
        return Err(bad(C, "character dimensions cannot be represented with the source text transform"));
    }
    for (id, text) in targets {
        let scale = text.style_scale().ok_or_else(|| bad(C, "target text transform is collapsed or unrepresentable"))?;
        let mut local = effective.clone();
        local.size /= scale.points;
        local.leading = local.leading.map(|v| v / scale.points);
        local.baseline_shift /= scale.points;
        local.tcy_up_down /= scale.points;
        local.tcy_left_right /= scale.points;
        local.warichu_gap /= scale.points;
        local.h_scale /= scale.horizontal;
        // As with dimensional type commands, reject overflow and underflow before layout.
        if !copied_dimensions_fit(&effective, &local) {
            return Err(bad(C, "character dimensions cannot be represented with the target text transform"));
        }
        styles.insert(id, local);
    }
    Ok(styles)
}

/// Bound each converted type dimension and refuse loss to zero before layout reads it.
fn copied_dimensions_fit(from: &CharStyle, to: &CharStyle) -> bool {
    [
        (from.size, to.size),
        (from.leading.unwrap_or(0.0), to.leading.unwrap_or(0.0)),
        (from.baseline_shift, to.baseline_shift),
        (from.tcy_up_down, to.tcy_up_down),
        (from.tcy_left_right, to.tcy_left_right),
        (from.warichu_gap, to.warichu_gap),
        (from.h_scale, to.h_scale),
    ]
    .iter()
    .all(|(from, to)| to.is_finite() && to.abs() <= crate::MAX_COORD && (*from == 0.0 || *to != 0.0))
}

/// What the Eyedropper picks up from an object.
struct Picked {
    /// The appearance stack (type: the fill and stroke of the sampled character, else of its first run, as a basic
    /// appearance).
    appearance: Appearance,
    /// The box (in the source's paint space) its placed gradients are relative to.
    bounds: Option<Rect>,
    opacity: f32,
    blend: BlendMode,
    /// The style of type's sampled character, else of its first run, and the attributes of its paragraph.
    text: Option<(CharStyle, ParaStyle)>,
    /// Type's rows and character paints apart, for a pick onto other type.
    own: Option<TypeLook>,
    /// The source itself, when it is type that takes the attributes of its clicked character.
    itself: Option<NodeId>,
}

/// The look of type with its characters and its own rows apart, each on its side of the characters.
struct TypeLook {
    /// The type's own stack: its rows, effects and the place of its Characters row.
    stack: Appearance,
    /// The type's bounds, which the placed gradients of its rows are relative to.
    bounds: Option<Rect>,
    /// The fill and stroke of the sampled character, else of the first run.
    characters: Appearance,
    /// The text's local box, which the placed gradients of its characters are relative to.
    text_box: Rect,
    /// How many of the characters' paints are at the bottom of [`Picked::appearance`], under the type's rows.
    lead: usize,
}

impl TypeLook {
    /// Is item `i` of [`Picked::appearance`] a row below the type's characters?
    fn is_below(&self, i: usize) -> bool {
        (self.lead..self.lead + self.stack.contents_at()).contains(&i)
    }
}

/// What [`Picked::apply`] did to an object.
#[derive(Default)]
struct Applied {
    /// The picked stack, with its effects, replaced the object's.
    restacked: bool,
    /// The blend modes that the object's characters did not take ([`blends_lost_on_characters`]).
    lost_blends: Vec<BlendMode>,
}

/// A copy of `ap`, from an object whose box is `from`, for one whose box is `to`: placed gradients land at the same
/// place relative to it, and the user space of an SVG filter starts as far from its top left corner.
fn rebased(ap: &Appearance, from: Option<Rect>, to: Option<Rect>) -> Appearance {
    let mut ap = ap.clone();
    if let (Some(f), Some(t)) = (from, to) {
        ap.rebase_gradients(f, t);
        let moved = t.origin() - f.origin();
        if ap.has_svg_filter() && moved != Vec2::ZERO {
            ap.transform_svg_filters(Affine::translate(moved));
        }
    }
    ap
}

impl Picked {
    /// What `n` gives, type at the character at byte `at` (None: its first one).
    fn of(n: &Node, at: Option<usize>) -> Self {
        let mut lead = 0;
        let run = match &n.kind {
            NodeKind::Text(t) => sampled_run(t, at).map(|r| (t, &r.style)),
            _ => None,
        };
        let (mut appearance, bounds, text) = match run {
            Some((t, st)) => {
                let text = Some((st.clone(), sampled_para(t, at).clone()));
                let own = |fill: bool| n.appearance.items.iter().any(|it| it.is_fill() == fill);
                if !(own(true) || own(false)) {
                    (st.basic_appearance(), Some(t.local_bounds()), text)
                } else {
                    // Type with rows of its own: those rows, with the characters' painted fill below them or stroke
                    // above them for a kind the stack has no row of.
                    let mut ap = Appearance { items: n.appearance.items.clone(), effects: n.appearance.effects.clone(), contents_index: None };
                    // The characters' placed gradients, moved from the type's box to the object's, where its rows' are.
                    let mut chars = st.basic_appearance();
                    if let Some(to) = n.geometric_bounds() {
                        chars.rebase_gradients(t.local_bounds(), to);
                    }
                    if let Some(f) = chars.fill().filter(|f| !own(true) && !f.paint.is_none()) {
                        ap.items.insert(0, AppearanceItem::Fill(f.clone()));
                        lead = 1;
                    }
                    if let Some(k) = chars.stroke().filter(|k| !own(false) && !k.paint.is_none()) {
                        ap.items.push(AppearanceItem::Stroke(k.clone()));
                    }
                    (ap, n.geometric_bounds(), text)
                }
            }
            None => ((*n.appearance).clone(), n.geometric_bounds(), None),
        };
        let own = run.map(|(t, st)| {
            let mut stack = (*n.appearance).clone();
            stack.set_contents_at(stack.contents_at());
            vectorcraft_render::effects::forget_reference_maps(&mut stack);
            TypeLook { stack, bounds: n.geometric_bounds(), characters: st.basic_appearance(), text_box: t.local_bounds(), lead }
        });
        vectorcraft_render::effects::forget_reference_maps(&mut appearance);
        Self { appearance, bounds, opacity: n.opacity, blend: n.blend, text, own, itself: None }
    }

    /// Would the pick change `n`, the type its character is in? `selected`: `n` is among the selected objects. `range`:
    /// the highlighted characters, which stand for the frames of `story` when they are in one of those.
    fn differs_in_itself(&self, n: &Node, selected: bool, range: Option<(NodeId, usize, usize)>, story: &[NodeId], a: &EyedropperAttrs) -> bool {
        match range {
            Some((edited, ..)) if story.contains(&edited) => story.contains(&n.id) && self.differs_in(n, None, a),
            Some((edited, start, end)) if edited == n.id => selected && self.differs_in(n, Some((start, end)), a),
            _ => selected && self.differs_in(n, None, a),
        }
    }

    /// Would giving the sampled character's attributes `a` to the bytes `range` (None: all) of `n`, the type it is
    /// in, change their characters or paragraphs?
    fn differs_in(&self, n: &Node, range: Option<(usize, usize)>, a: &EyedropperAttrs) -> bool {
        let (NodeKind::Text(t), Some((st, para)), Some(own)) = (&n.kind, &self.text, &self.own) else { return false };
        let (start, end) = range.unwrap_or((0, vectorcraft_text::edit::runs_len(&t.runs)));
        let changes = |old: &CharStyle| {
            let mut new = old.clone();
            if a.character {
                Self::characters(&mut new, st);
            }
            run_attrs(&mut new, &own.characters, &a.appearance, true);
            new != *old
        };
        let paragraph_changes = |i: usize| {
            let old = t.para_at(i);
            let mut new = old.clone();
            give_paragraph(&mut new, para, true);
            new != *old
        };
        vectorcraft_text::edit::slice_runs(&t.runs, start, end).iter().any(|r| r.style != *st && changes(&r.style))
            || (a.paragraph && t.paragraphs_in(start, end).any(paragraph_changes))
    }

    /// The paints of the sampled character, when `id` is the type it is in and takes them.
    fn own_characters(&self, id: NodeId) -> Option<&Appearance> {
        self.own.as_ref().filter(|_| self.itself == Some(id)).map(|o| &o.characters)
    }

    /// The paints for the characters of type `id`, whose text box is `to`: a character's own for the type it is in,
    /// else those of the whole picked stack ([`Self::placed`]).
    fn placed_on_characters(&self, id: NodeId, to: Option<Rect>) -> Appearance {
        match (self.own_characters(id), &self.own) {
            (Some(characters), Some(own)) => rebased(characters, Some(own.text_box), to),
            _ => self.placed(to),
        }
    }

    /// The appearance placed on an object whose box (in its paint space) is `to` ([`rebased`]).
    fn placed(&self, to: Option<Rect>) -> Appearance {
        rebased(&self.appearance, self.bounds, to)
    }

    /// The paint defaults for new art take the picked-up fill, stroke and weight.
    fn to_defaults(&self, s: &mut Session, a: &AppearanceAttrs) {
        if a.fill.color {
            s.paint.choose(true, super::gradient::unplaced(&self.appearance.fill_paint()));
            s.remember_paint(&s.paint.fill.clone());
        }
        if a.stroke.color {
            s.paint.choose(false, super::gradient::unplaced(&self.appearance.stroke_paint()));
        }
        if a.stroke.weight && self.appearance.stroke().is_some() {
            s.choose_new_art_weight(self.appearance.stroke_width());
        }
    }

    /// Copy the character attributes of `cs`, leaving the paints of `st`.
    fn characters(st: &mut CharStyle, cs: &CharStyle) {
        let keeps_glyph =
            (&st.font_family, &st.font_style) == (&cs.font_family, &cs.font_style) && cs.glyph_form == vectorcraft_doc::text::GlyphForm::Default;
        *st = CharStyle {
            // A glyph chosen for one character stays with it while its face does, unless the copied glyph form replaces it
            // ([`CharStyle::set_glyph_form`]).
            glyph_alternate: st.glyph_alternate.take().filter(|_| keeps_glyph),
            fill: std::mem::take(&mut st.fill),
            fill_opacity: st.fill_opacity,
            stroke: std::mem::take(&mut st.stroke),
            stroke_opacity: st.stroke_opacity,
            fill_plate_source: st.fill_plate_source.take(),
            stroke_plate_source: st.stroke_plate_source.take(),
            fill_source_inks: st.fill_source_inks.take(),
            stroke_source_inks: st.stroke_source_inks.take(),
            stroke_width: st.stroke_width,
            stroke_cap: st.stroke_cap,
            stroke_join: st.stroke_join,
            stroke_miter_limit: st.stroke_miter_limit,
            stroke_dash: st.stroke_dash.clone(),
            stroke_align: st.stroke_align,
            overprint_fill: st.overprint_fill,
            overprint_stroke: st.overprint_stroke,
            // The space before a line's first character belongs to where the character is,
            // not to how it looks: a sample from one doesn't move the target's (#5111).
            kerning_before: st.kerning_before,
            ..cs.clone()
        };
    }

    /// Give the bytes `range` of `t` (None: all of it) the picked character attributes and their paragraphs the picked
    /// paragraph attributes. When the pick has a gradient with a place, lay the text out again, so that the gradient is
    /// placed on the box the text has with those attributes. `own`: `t` is the type of the sampled character.
    fn type_attrs(
        &self,
        t: &mut vectorcraft_doc::TextObject,
        range: Option<(usize, usize)>,
        a: &EyedropperAttrs,
        character: Option<&CharStyle>,
        own: bool,
    ) {
        if let Some(cs) = character {
            match range {
                Some((start, end)) => vectorcraft_text::edit::style_range(&mut t.runs, start, end, |st| Self::characters(st, cs)),
                None => t.runs.iter_mut().for_each(|r| Self::characters(&mut r.style, cs)),
            }
        }
        let para = self.text.as_ref().filter(|_| a.paragraph).map(|(_, para)| para);
        if let Some(para) = para {
            // The attributes of the source's sampled paragraph, on every one of these paragraphs.
            t.edit_paras(range.map(|(start, end)| t.paragraphs_in(start, end)), |p| give_paragraph(p, para, own));
        }
        let positioned = self.appearance.has_positioned_gradient() || self.own.as_ref().is_some_and(|o| o.characters.has_positioned_gradient());
        if positioned && (character.is_some() || para.is_some()) {
            super::typecmd::refresh_bounds(t);
        }
    }

    /// Before [`Self::apply`] gives type `n` the picked paragraph attributes: its characters follow
    /// from their paragraph style to the picked one. Character attributes the pick copies go over that.
    /// With Block on, a leading the picked style gives goes to the frame's line gap, which a pick of
    /// character attributes leaves as it is.
    fn follow_paragraphs(&self, n: &mut Node, a: &EyedropperAttrs, append: bool, changes: &mut TypeChanges, label: Option<&TypeStyles>) {
        if let (NodeKind::Text(t), Some((_, para))) = (&mut n.kind, self.text.as_ref().filter(|_| a.paragraph && !append))
            && let Some(at) = super::textstyles::follow_paragraph_style(t, changes, 0..usize::MAX, &para.style_name, label)
            && !a.character
        {
            // The lines are fitted with the picked indents.
            t.edit_paras(None, |p| give_paragraph(p, para, self.itself == Some(n.id)));
            super::typecmd::given_leading_to_line_gap(t, at);
        }
    }

    /// Apply attributes `a` to `n`. `append` adds the fills and strokes (and effects) on top of its
    /// stack instead, the rows below a type source's characters going right below the characters of type (with
    /// `type_rows`).
    /// A pick of some attributes writes the `focal` fill and stroke rows. Type takes the
    /// paints on its characters, except, with `type_rows`, a kind of row its own stack holds: a pick of
    /// some attributes writes its focal row of that kind and leaves the characters' paint of that kind,
    /// and a whole pick without a focal row puts the picked rows below the characters and leaves the characters without
    /// fill and stroke. From type, that whole pick (with `type_rows`) gives the characters the source's character paints
    /// and replaces the stack with the source's own, its Characters row in the same place. Type takes character and
    /// paragraph attributes from type. Type that is the source takes its sampled character's attributes on all of its
    /// characters, and its own rows, effects and transparency stay as they are.
    fn apply(&self, n: &mut Node, a: &EyedropperAttrs, append: bool, character: Option<&CharStyle>, focal: Focal, type_rows: bool) -> Applied {
        if self.itself == Some(n.id) {
            self.apply_to_itself(n, a, character);
            return Applied::default();
        }
        let ap = &a.appearance;
        if ap.transparency {
            n.opacity = self.opacity;
            n.blend = self.blend;
        }
        if append {
            let mut placed = self.placed(n.geometric_bounds());
            // A graph keeps only the topmost row of each kind for its labels, so those take every row on top.
            let own = self.own.as_ref().filter(|_| type_rows && matches!(n.kind, NodeKind::Text(_)));
            let rows = placed.items.into_iter().enumerate().filter(|(_, it)| if it.is_fill() { ap.fill.color } else { ap.stroke.color });
            let (below, above): (Vec<_>, Vec<_>) = rows.partition(|(i, _)| own.is_some_and(|o| o.is_below(*i)));
            if let Some(own) = own {
                // The rows below the source's characters join those below these ones.
                let at = n.appearance.contents_at();
                let added = below.len();
                n.appearance.items.splice(at..at, below.into_iter().map(|(_, it)| it));
                n.appearance.set_contents_at(at + added);
                placed.effects = rebased(&own.stack, own.bounds, n.geometric_bounds()).effects;
            }
            n.appearance.items.extend(above.into_iter().map(|(_, it)| it));
            n.appearance.effects.extend(placed.effects);
            return Applied::default();
        }
        let whole = ap.fill == FillAttrs::ALL && ap.stroke == StrokeAttrs::ALL;
        if let NodeKind::Text(t) = &mut n.kind {
            // A whole pick from type to type keeps the source's rows on their side of the characters.
            let look = self.own.as_ref().filter(|_| type_rows && whole && focal == Focal::default());
            let own = |fill: bool| type_rows && n.appearance.items.iter().any(|it| it.is_fill() == fill);
            let (own_fill, own_stroke) = (own(true), own(false));
            let rows_replaced = look.is_none() && whole && focal == Focal::default() && (own_fill || own_stroke);
            // The paints the characters take: all of them from the characters of a type source whose stack replaces
            // this one, else of the kinds the type's own stack holds no row of, and none when a whole pick replaces
            // those rows.
            let mut on_characters = *a;
            if rows_replaced || (look.is_none() && own_fill) {
                on_characters.appearance.fill = FillAttrs::NONE;
            }
            if rows_replaced || (look.is_none() && own_stroke) {
                on_characters.appearance.stroke = StrokeAttrs::NONE;
            }
            self.type_attrs(t, None, a, character, false);
            let to = Some(t.local_bounds());
            let placed = look.map_or_else(|| self.placed(to), |l| rebased(&l.characters, Some(l.text_box), to));
            let mut lost_blends = vec![];
            for r in &mut t.runs {
                run_attrs(&mut r.style, &placed, &on_characters.appearance, false);
                lost_blends.extend(blends_lost_on_characters(&r.style, &placed, &on_characters.appearance));
                if rows_replaced {
                    r.style.fill = Paint::None;
                    r.style.stroke = Paint::None;
                    r.style.fill_plate_source = None;
                    r.style.stroke_plate_source = None;
                    r.style.fill_source_inks = None;
                    r.style.stroke_source_inks = None;
                }
            }
            if self.text.is_some() && (a.character || a.paragraph) {
                super::typecmd::refresh_bounds(t);
            }
            if let Some(look) = look {
                n.replace_look(rebased(&look.stack, look.bounds, n.geometric_bounds()));
                return Applied { restacked: true, lost_blends };
            }
            if !(own_fill || own_stroke) {
                return Applied { restacked: false, lost_blends };
            }
            let rows = self.placed(n.geometric_bounds());
            if rows_replaced {
                // The picked rows all paint below the characters.
                let mut stack = rows;
                stack.set_contents_at(stack.items.len());
                n.replace_look(stack);
            } else {
                let only = AppearanceAttrs {
                    transparency: false,
                    fill: if own_fill { ap.fill } else { FillAttrs::NONE },
                    stroke: if own_stroke { ap.stroke } else { StrokeAttrs::NONE },
                };
                focal_attrs(&mut n.appearance, &rows, &only, focal);
            }
            return Applied { restacked: rows_replaced, lost_blends };
        }
        let mut placed = self.placed(n.geometric_bounds());
        if whole {
            // Only type and images have a Contents (Characters) row to keep a slot for.
            if n.contents_label().is_none() {
                placed.contents_index = None;
            }
            n.replace_look(placed);
        } else {
            focal_attrs(&mut n.appearance, &placed, ap, focal);
        }
        Applied { restacked: whole, ..Applied::default() }
    }

    /// Give every character and paragraph of type `n` the attributes `a` of the character of it that was sampled.
    fn apply_to_itself(&self, n: &mut Node, a: &EyedropperAttrs, character: Option<&CharStyle>) {
        let id = n.id;
        let NodeKind::Text(t) = &mut n.kind else { return };
        self.type_attrs(t, None, a, character, true);
        let placed = self.placed_on_characters(id, Some(t.local_bounds()));
        for r in &mut t.runs {
            run_attrs(&mut r.style, &placed, &a.appearance, true);
        }
        vectorcraft_text::edit::normalize(&mut t.runs);
        if a.character || a.paragraph {
            super::typecmd::refresh_bounds(t);
        }
    }

    /// A whole pick ([`Self::apply`] with every fill and stroke attribute) onto a Live Paint face
    /// (`fill`) or edge: the face's fills (the edge's strokes) become the picked ones, and its rows of
    /// the other kind and its effects stay as they are.
    fn apply_rows(&self, n: &mut Node, a: &EyedropperAttrs, fill: bool) {
        if a.appearance.transparency {
            n.opacity = self.opacity;
            n.blend = self.blend;
        }
        let taken: Vec<AppearanceItem> = self.placed(n.geometric_bounds()).items.into_iter().filter(|it| it.is_fill() == fill).collect();
        // The picked rows go where the part's first row of that kind was, the other rows keep their order; without
        // such a row, fills go to the bottom and strokes to the top.
        let items = &n.appearance.items;
        let at = items.iter().position(|it| it.is_fill() == fill);
        let at = at.map_or(if fill { 0 } else { items.iter().filter(|it| it.is_fill() != fill).count() }, |i| {
            items.iter().take(i).filter(|it| it.is_fill() != fill).count()
        });
        let mut kept: Vec<AppearanceItem> = items.iter().filter(|it| it.is_fill() != fill).cloned().collect();
        kept.splice(at..at, taken);
        n.appearance.items = kept;
    }
}

/// What the Eyedropper picks up from a whole Live Paint group `n`: its first face (else its first edge) with that
/// face's fills and the first edge's strokes above them, their gradients placed as on those parts, and the group's
/// own opacity, blend mode and effects. None for any other object, and for a group with no face and no edge.
fn live_paint_look(n: &Node) -> Option<Node> {
    if !is_live_paint(n) {
        return None;
    }
    let (face, edge) = (faces(n).first().copied(), edges(n).first().copied());
    let mut look = (**face.or(edge)?).clone();
    let rows = |part: Option<&Arc<Node>>, fill: bool| -> Vec<AppearanceItem> {
        part.map(|p| p.appearance.items.iter().filter(|it| it.is_fill() == fill).cloned().collect()).unwrap_or_default()
    };
    // The edge's strokes and the group's effects, placed relative to the look's bounds as they are to their own object's.
    let to = look.geometric_bounds();
    let strokes = Appearance { items: rows(edge, false), ..Default::default() };
    let strokes = rebased(&strokes, edge.and_then(|e| e.geometric_bounds()), to);
    look.appearance.items = rows(face, true).into_iter().chain(strokes.items).collect();
    look.appearance.effects = rebased(&n.appearance, n.geometric_bounds(), to).effects;
    look.opacity = n.opacity;
    look.blend = n.blend;
    Some(look)
}

/// The focal (topmost) fill and stroke attributes `a` of `from` onto the `focal` fill and stroke of
/// `to`. Taking a colour creates a missing fill or stroke.
fn focal_attrs(to: &mut Appearance, from: &Appearance, a: &AppearanceAttrs, mut focal: Focal) {
    if a.fill.color {
        let rows = to.items.len();
        to.set_fill_at(focal.fill, from.fill_paint());
        if let Some(t) = to.fill_at_mut(focal.fill) {
            (t.plate_source, t.source_inks) = from.fill().map(|f| (f.plate_source.clone(), f.source_inks.clone())).unwrap_or_default();
        }
        // A fill created at the bottom of the stack moves every row above it up one.
        if to.items.len() > rows {
            focal.stroke = focal.stroke.map(|i| i + 1);
        }
    }
    if let (Some(t), Some(f)) = (to.fill_at_mut(focal.fill), from.fill()) {
        if a.fill.transparency {
            (t.opacity, t.blend) = (f.opacity, f.blend);
        }
        if a.fill.overprint {
            t.overprint = f.overprint;
        }
    }
    if a.stroke.color {
        to.set_stroke_at(focal.stroke, from.stroke_paint());
        if let Some(t) = to.stroke_at_mut(focal.stroke) {
            (t.plate_source, t.source_inks) = from.stroke().map(|k| (k.plate_source.clone(), k.source_inks.clone())).unwrap_or_default();
        }
    }
    if let (Some(t), Some(k)) = (to.stroke_at_mut(focal.stroke), from.stroke()) {
        let s = &a.stroke;
        if s.transparency {
            (t.opacity, t.blend) = (k.opacity, k.blend);
        }
        if s.overprint {
            t.overprint = k.overprint;
        }
        if s.weight {
            t.width = k.width;
        }
        if s.cap {
            t.cap = k.cap;
        }
        if s.join {
            t.join = k.join;
        }
        if s.miter {
            t.miter_limit = k.miter_limit;
        }
        if s.dash {
            t.dash = k.dash.clone();
        }
    }
}

/// The fill and stroke attributes `a` of `from` onto a type run's characters (their stroke takes
/// what characters have: paint, opacity, weight, cap, join, miter limit, dashes and overprint). Taking a
/// stroke color gives an unpainted stroke no weight. Applying stroke attributes gives a painted
/// stroke a default weight of 1 pt. Type keeps an explicit zero from its own sampled character.
fn run_attrs(st: &mut CharStyle, from: &Appearance, a: &AppearanceAttrs, own: bool) {
    let mut ap = st.basic_appearance();
    focal_attrs(&mut ap, from, a, Focal::default());
    let (Some(f), Some(k)) = (ap.fill(), ap.stroke()) else { return };
    (st.fill, st.fill_opacity, st.overprint_fill) = (f.paint.clone(), f.opacity, f.overprint);
    if a.fill.color {
        (st.fill_plate_source, st.fill_source_inks) = (f.plate_source.clone(), f.source_inks.clone());
    }
    if a.stroke != StrokeAttrs::NONE {
        st.overprint_stroke = k.overprint;
        let width = if a.stroke.color { ap.stroke_width() } else { k.width };
        st.set_stroke_layer(&StrokeLayer { width, ..k.clone() });
        if a.stroke.color {
            st.stroke_plate_source = k.plate_source.clone();
        }
        let sampled_zero = own && from.stroke().is_some_and(|k| !k.paint.is_none() && k.width == 0.0);
        if !st.stroke.is_none() && !sampled_zero {
            super::gradient::run_stroke_weight(st);
        }
    }
}

/// The blend modes of the fill and stroke of `from` that the characters `st` did not take when [`run_attrs`] gave them
/// the attributes `a`: they take the opacity and have no blend mode. A fill or stroke that the characters do not paint
/// loses nothing.
fn blends_lost_on_characters(st: &CharStyle, from: &Appearance, a: &AppearanceAttrs) -> impl Iterator<Item = BlendMode> {
    let fill = from.fill().filter(|_| a.fill.transparency && !st.fill.is_none()).map(|f| f.blend);
    let stroke = from.stroke().filter(|_| a.stroke.transparency && !st.stroke.is_none()).map(|k| k.blend);
    fill.into_iter().chain(stroke).filter(|blend| *blend != BlendMode::Normal)
}

/// The warning prefix for blend modes that characters could not take.
pub const CHARACTER_BLEND_WARNING: &str = "Characters have no blend mode. Not applied:";

/// `reply` with a warning that names each of the blend modes `lost` once, when there are any.
fn with_lost_blends(mut reply: Value, lost: &[BlendMode]) -> Value {
    let names: Vec<&str> = BlendMode::ALL.into_iter().filter(|blend| lost.contains(blend)).map(BlendMode::label).collect();
    if !names.is_empty() {
        reply["warning"] = json!(format!("{CHARACTER_BLEND_WARNING} {}", names.join(", ")));
    }
    reply
}

#[cfg(test)]
mod row_snapshot_tests {
    use super::*;

    /// Ordinary edits and refused edits retain one immutable subject allocation across row snapshots.
    #[test]
    fn row_history_snapshots_share_the_selected_subjects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let row = s.active_appearance_item.clone().unwrap();
        for dx in [1, 2] {
            s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
            let saved = s.doc().unwrap().history.undo.last().unwrap().appearance_item.as_ref().unwrap().as_ref().unwrap();
            assert!(std::sync::Arc::ptr_eq(&saved.objects, &row.objects));
        }
        let undo = s.doc().unwrap().history.undo.len();
        assert!(s.execute("object.move", &json!({"dx": "invalid"})).is_err());
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert!(std::sync::Arc::ptr_eq(&s.active_appearance_item.as_ref().unwrap().objects, &row.objects));
        s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        assert!(s.doc().unwrap().history.undo.last().unwrap().appearance_item.as_ref().unwrap().is_none());
    }
}
