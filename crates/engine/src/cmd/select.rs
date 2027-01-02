//! Select menu.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AnchorRef, Document, LockedArtboards, Node, NodeId, NodeKind, Selection};
use vectorcraft_tools::builder::is_live_paint;
use vectorcraft_tools::select::opens_for_deselection;

use super::object::can_align;
use super::panelcmds::artboard_at;
use super::pathops::{hairline_slivers, sliver_width, unmeasured_warning};
use super::wand::{fill_of, stroke_of};
use super::{
    CommandSpec, Result, Session, bad, checked_id, checked_ids_param, cmd, color_value, f64_req, has_doc, has_selection, index_opt, number_or, ok,
    recorded_switch_or, recorded_text, switch_or, text_param,
};
use crate::{DocState, LastSelectionCommand};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "select.all",
            "All",
            ["Select"],
            Some("Cmd+A"),
            "{editing?: true or the id of a type object (the journal gives it for a Select All of the text being edited; with no text being edited, true leaves the selection as it is and an id selects that frame; omitted or null: every object)} → {count}; while the Type tool edits text, all of that text instead → {editing, start, end} (byte offsets); in a frame of threaded text, the whole story: the tool edits the thread's first frame that holds text (selected when it was not) with the text of every frame selected → {editing, start, end, story: [id…] (the frames in thread order)}",
            has_doc,
            all
        ),
        cmd!(
            "select.allOnArtboard",
            "All on Active Artboard",
            ["Select"],
            Some("Cmd+Alt+A"),
            "{artboard?: index (0-based whole number; the app passes the active one; default, or null: the first)}",
            has_doc,
            all_on_artboard
        ),
        cmd!("select.none", "Deselect", ["Select"], Some("Cmd+Shift+A"), "{}", has_doc, none),
        cmd!("select.reselect", "Reselect", ["Select"], Some("Cmd+6"), "{}", has_doc, reselect),
        cmd!(
            "select.markSizeReference",
            "Mark Size Reference",
            [],
            None,
            "{} store the selected objects' width and height in points and snap a resize in this document to them; turns the snapToSizeReference preference on and, when it was off, clears the sizes marked in other open documents → {width, height, warning?: given while Allow Snapping is off, which suspends the snap}",
            has_selection,
            mark_size_reference
        ),
        cmd!(
            "select.clearSizeReference",
            "Clear Size Reference",
            [],
            None,
            "{} stop snapping a resize to the marked size in this document; turns the snapToSizeReference preference off when no other open document has a marked size",
            has_doc,
            clear_size_reference
        ),
        cmd!("select.inverse", "Inverse", ["Select"], None, "{}", has_doc, inverse),
        cmd!("select.nextAbove", "Next Object Above", ["Select"], Some("Cmd+Alt+]"), "{}", has_selection, |s, _| step(s, 1)),
        cmd!("select.nextBelow", "Next Object Below", ["Select"], Some("Cmd+Alt+["), "{}", has_selection, |s, _| step(s, -1)),
        cmd!(
            "select.set",
            "Select Objects",
            [],
            None,
            "{ids: [id…]} all ids must be non-negative integers naming existing objects. An explicit pick of a live drawing preview stays selected on release → {count, ids} (resulting selection)",
            has_doc,
            set
        ),
        cmd!(
            "select.storedPath",
            "Select Path",
            [],
            None,
            "{id: object id, fingerprint: text (\"v1:\" and 16 lowercase hex digits)} the Actions panel's Select Path step: select only the path or compound path `id` when its fingerprint (a hash of its kind, fill rule and anchors, its members' for a compound path) is still `fingerprint` and it can be selected: not hidden or locked, nor in a hidden or locked layer or group, a template layer or on a locked artboard, and inside the isolated object in isolation mode. A missing object, another kind of object, a path whose kind, fill rule or anchors changed, or one that cannot be selected is an error, and the selection stays as it was → {count, ids} (the resulting selection)",
            has_doc,
            stored_path
        ),
        cmd!(
            "select.add",
            "Add to Selection",
            [],
            None,
            "{ids: [id…], whole?: bool (default false)} all ids must be non-negative integers naming existing objects. A listed object that is selected already stays selected as it is, with only the anchors or segments picked on it; with whole: true every listed object is selected whole, and the anchors and segments picked on it or on a path inside it are not picked any more. The rest of the selection stays, the key object, guide or anchor included → {count, ids} (resulting selection)",
            has_doc,
            add
        ),
        cmd!(
            "select.toggle",
            "Toggle Selection",
            [],
            None,
            "{id} or {ids: [id…]}: each selected one leaves the selection, the others join it; all ids must be non-negative integers naming existing objects → {count, ids} (resulting selection)",
            has_doc,
            toggle
        ),
        cmd!(
            "select.remove",
            "Remove from Selection",
            [],
            None,
            "{id} or {ids: [id…]}: each one leaves the selection; one inside a selected group or compound path (Direct Selection's Shift-click on it) leaves it too, and the rest of that group stays selected: the outermost selected object around it gives way to the objects inside it on the way down, leaving out hidden and locked objects. When one target contains another, the targets are applied in the order given. An id that is neither selected nor inside a selected object is left alone; all ids must be non-negative integers naming existing objects → {count, ids} (resulting selection)",
            has_doc,
            remove
        ),
        cmd!(
            "select.key",
            "Cancel Key Object",
            [],
            None,
            "{id?: a selected top-level object (not a layer, a compound-path member or an object inside another selected object); one of two or more or the only one with ruler guides selected (the Selection tool: a click on one object of a selection of several, or of one with guides; on the key again: no id), guide?: index (a selected ruler guide, guide.list, with one or more objects selected: the Selection tool's click on a selected guide; Align lines the objects up on it and the guide stays put), anchor?: [subpath, anchor] with `id` the path (an anchor point selected with Direct Selection beside at least one other point becomes the key anchor: Align and Distribute move the other points relative to it and it stays put; a click without modifiers on an already-selected anchor point makes it the key anchor)} the key object Align aligns to and Distribute Spacing spaces from; without `id` or `guide` it cancels the key, as does a selection that holds only the key and objects inside it (one object, or a group key and its own members) and no ruler guide, or a key guide with no object selected or taken out of the selection, or a key anchor that is deselected, deleted or left as the only selected point; any other id, guide or anchor is an error that leaves the key as it was → {key, guide?, keyAnchor?} (the resulting key object, or null; guide: the key guide, left out without one; keyAnchor: {id, anchor}, left out without one)",
            has_doc,
            key
        ),
        cmd!(
            "select.anchors",
            "Select Anchors",
            [],
            None,
            "{id, anchors: [[subpath, anchor]…], mode?: \"set\"|\"add\"|\"toggle\" (set by default)} add and toggle deselect the path's picked segments and their ends first, then change the listed anchors and keep its other selected anchors",
            has_doc,
            anchors
        ),
        cmd!(
            "select.typePath",
            "Select Type Path",
            [],
            None,
            "{ids: [id…], mode?: \"set\"|\"add\"|\"toggle\" (set by default)} select the type path of area type or type on a path, as Direct Selection does with a click on an area's frame or on an anchor of its frame or of a path type's path, and Group Selection with a click on an area's frame. While only type paths are selected, paint.setFill, paint.setStroke, paint.none, paint.swap, paint.default, paint.invert, paint.complement, paint.editGradient, paint.setGradientGeom, stroke.set, stroke.setAdvanced, stroke.widthProfile.set, stroke.weightUp, stroke.weightDown and appearance.setItem without ids or id paint the type paths (drawn behind the characters) instead of the characters, and paint.proxies shows their paint. add and toggle keep the type paths already selected, the selected ruler guides, the key guide while a type path stays selected, and the key object while it stays selected together with another object or a ruler guide; with other objects selected they deselect those objects first; set starts a new selection. Removing selected type paths keeps the remaining type paths in this mode, and selecting ordinary objects ends it. Attaching selected type to perspective ends type path mode and keeps the object selection. Point type, type in perspective, other objects and targets that are hidden, locked or outside the isolated object are errors that leave the selection unchanged → {count, ids} (resulting selection)",
            has_doc,
            type_path
        ),
        cmd!(
            "select.segments",
            "Select Segments",
            [],
            None,
            "{id, segments: [[subpath, segment]…], mode?: \"set\"|\"add\"|\"toggle\"} select path segments; their endpoints move with them, Delete removes only their connections. Playback deselects the path and returns {skipped: true, reason} if a recorded segment no longer exists, its endpoint picks do not match, or its subpath anchor count changes",
            has_doc,
            segments
        ),
        cmd!(
            "select.sharedPoints",
            "Select Shared Points",
            [],
            None,
            "{x, y, tolerance?: pt (1; how far from (x, y) the nearest anchor or segment can be, from 0), mode?: \"set\" (default) | \"add\"} select what shares the place nearest to (x, y), as the Shared Points tool does: coincident anchors at the closest anchor within the tolerance, or the closest segment and those that overlap it. Only visible, unlocked paths are eligible. Clipping masks can hide anchors and limit the closest segment hit. A fill can cover an anchor without excluding it → {anchors: [{id, anchors: [[subpath, anchor], ...]}, ...]} or {segments: [{id, segments: [[subpath, segment], ...]}, ...]}. An error when nothing is that near; the selection then stays as it is",
            has_doc,
            shared_points
        ),
        cmd!(
            "select.anchorsMany",
            "Select Anchors",
            [],
            None,
            "{items: [{id, anchors, segments?: [[subpath, segment]…] (mode replace only)}], mode?: \"set\"|\"add\"|\"toggle\"|\"subtract\"|\"replace\" (set by default; add: true is mode add), add?: bool (an older way to ask for mode add), openGroups?: bool (true by default; for toggle and subtract), directionHandles?: bool (modes set and replace only: Direct Selection shows and drags the handles of the listed anchors, and the ones of the anchors next to them that face them, until the selection changes, also with showHandlesMultipleAnchors off; without effect when a listed object is not a path, is hidden or is locked, or when replace leaves an object or a guide selected that is not listed; an error with segments)}: toggle selects the anchors not selected and deselects the others, subtract deselects them; replace gives each listed selected path exactly the listed existing anchors, and the listed segments with their endpoints; a path left with none leaves the selection; a path (or other object) that toggle or subtract changes inside a selected group or compound path starts from all its anchors, unless some of its own are selected: the outermost selected object around it gives way to the objects inside it on the way down, so the rest of the group stays selected. Live objects such as Objects on Path and Live Paint groups stay selected. Set openGroups: false to leave any enclosing group selected",
            has_doc,
            anchors_many
        ),
        cmd!(
            "select.color",
            "Select by Color",
            [],
            None,
            "{fill?: colour, stroke?: colour (as paint.setFill's color, #rrggbbaa and #rgba refused; at least one)} select the objects whose fill (and stroke) reads as that colour in #rrggbb, as document.inspect reports colours, whatever its swatch or tint; with both, the objects that match both. No object needs to be selected first; Select > Reselect repeats it → {count}",
            has_doc,
            select_color
        ),
        cmd!(
            "select.byNote",
            "Select by Note",
            [],
            None,
            "{note, caseSensitive?: bool, wholeWord?: bool} select the objects whose Attributes note (attributes.set) holds `note`, without its leading and trailing spaces (1 to 1,024 bytes): anywhere in the note and in any letter case by default; caseSensitive (default false) asks for the same letter case, and wholeWord (default false) for no letter, digit or _ right before or after it. It looks at the objects Select All takes and the objects inside them, leaving out hidden and locked objects and art on a locked artboard; an object whose note matches is selected without the objects inside it. The objects found replace the selection, in paint order. No object found is an error that leaves the selection as it was. Not an undo step; Select > Reselect repeats it. The Actions panel's Select Object step (ui.action.insertSelectObject) runs this → {count, ids} (resulting selection)",
            has_doc,
            by_note
        ),
        cmd!(
            "select.same.fillColor",
            "Fill Color",
            ["Select", "Same"],
            None,
            "{} the objects filled with the first selected object's fill colour (any tint of its global or spot swatch, the same tint with prefs selectSameTintPercent); a member path of a compound path selected first compares as its compound path, except in isolation mode inside that compound path; from a Live Paint face, the faces of its Live Paint group only, and from any other object, no Live Paint face; every select.same command that compares with the first selected object passes over a selected object that is hidden or locked, on a template layer or outside the isolated group",
            has_selection,
            |s, _| {
                let tint = s.prefs.select_same_tint_percent;
                same_fill(s, "select.same.fillColor", |a, b| same_paint(&fill_of(a), &fill_of(b), tint))
            }
        ),
        cmd!(
            "select.same.strokeColor",
            "Stroke Color",
            ["Select", "Same"],
            None,
            "{} the objects stroked with the first selected object's stroke colour (tints and compound paths as select.same.fillColor)",
            has_selection,
            |s, _| {
                let tint = s.prefs.select_same_tint_percent;
                same(s, "select.same.strokeColor", |a, b| same_paint(&stroke_of(a).0, &stroke_of(b).0, tint))
            }
        ),
        cmd!("select.same.strokeWeight", "Stroke Weight", ["Select", "Same"], None, "{}", has_selection, |s, _| same(
            s,
            "select.same.strokeWeight",
            |a, b| (stroke_weight(a) - stroke_weight(b)).abs() < 1e-9
        )),
        cmd!(
            "select.same.fillAndStroke",
            "Fill & Stroke",
            ["Select", "Same"],
            None,
            "{} the objects with the first selected object's fill and stroke colours (tints, compound paths and Live Paint faces as select.same.fillColor)",
            has_selection,
            |s, _| {
                let tint = s.prefs.select_same_tint_percent;
                same_fill(s, "select.same.fillAndStroke", |a, b| {
                    same_paint(&fill_of(a), &fill_of(b), tint) && same_paint(&stroke_of(a).0, &stroke_of(b).0, tint)
                })
            }
        ),
        cmd!("select.same.opacity", "Opacity", ["Select", "Same"], None, "{}", has_selection, |s, _| same(s, "select.same.opacity", |a, b| (a
            .opacity
            - b.opacity)
            .abs()
            < 1e-6)),
        cmd!("select.same.blendingMode", "Blending Mode", ["Select", "Same"], None, "{}", has_selection, |s, _| same(
            s,
            "select.same.blendingMode",
            |a, b| a.blend == b.blend
        )),
        cmd!("select.same.appearance", "Appearance", ["Select", "Same"], None, "{}", has_selection, |s, _| same(
            s,
            "select.same.appearance",
            |a, b| a.appearance == b.appearance && a.opacity == b.opacity && a.blend == b.blend
        )),
        cmd!("select.same.shapeType", "Shape", ["Select", "Same"], None, "{}", has_selection, |s, _| same(s, "select.same.shapeType", |a, b| a
            .kind_label()
            == b.kind_label())),
        cmd!("select.object.allOnSameLayers", "All on Same Layers", ["Select", "Object"], None, "{}", has_selection, same_layers),
        cmd!("select.object.clippingMasks", "Clipping Masks", ["Select", "Object"], None, "{}", has_doc, |s, _| by_kind(s, |n| matches!(
            n.kind,
            NodeKind::Path { clipping: true, .. }
        ))),
        cmd!("select.object.textObjects", "All Text Objects", ["Select", "Object"], None, "{}", has_doc, |s, _| by_kind(s, |n| matches!(
            n.kind,
            NodeKind::Text(_)
        ))),
        cmd!("select.object.strayPoints", "Stray Points", ["Select", "Object"], None, "{}", has_doc, |s, _| by_kind(s, |n| n
            .path_data()
            .is_some_and(|p| p.anchor_count() == 1))),
        cmd!(
            "select.object.hairlineSlivers",
            "Hairline Slivers…",
            ["Select", "Object"],
            None,
            "{width?: pt 0.001..3 (0.03 mm, VectorCraft's own default)} select, in the document or inside the isolated group, the closed paths and compound paths that object.path.cleanUp's hairlineSlivers removes with this sliverWidth: a visible fill, no visible stroke, no effect, and no circle `width` across fits inside the fill; a compound path counts as one object, and hidden and locked objects, objects at 0% opacity and their members, template layers, clipping paths, guides and the members of live and generated art are left out → {count, warning?: how many shapes could not be measured (too complex, or past the run's limit of work) and were left out}",
            has_doc,
            select_hairline_slivers
        ),
        cmd!("select.object.openPaths", "Open Paths", ["Select", "Object"], None, "{}", has_doc, |s, _| by_kind(s, |n| n
            .path_data()
            .is_some_and(|p| !p.is_closed()))),
        cmd!(
            "select.object.notAlignedToPixelGrid",
            "Not Aligned to Pixel Grid",
            ["Select", "Object"],
            None,
            "{} the paths (not guides) and compound paths whose pixel-aligned property (object.setPixelAligned) is off, looking into groups, clip groups, blends, envelopes, repeats and Intertwine groups but not into compound paths → {count}",
            has_doc,
            not_pixel_aligned
        ),
        cmd!(
            "select.same.graphicStyle",
            "Graphic Style",
            ["Select", "Same"],
            None,
            "{} select objects that share the graphic style of the targeted layer or, when no layer is targeted, the first eligible selected object. Compound members match by the style that draws them, except that paths in an isolated compound path match by their own links.",
            has_style_reference,
            same_graphic_style
        ),
        cmd!(
            "select.same.appearanceAttribute",
            "Appearance Attribute",
            ["Select", "Same"],
            None,
            "{item?: appearance item index (0-based whole number; default: the Appearance panel's active item)} the objects sharing an appearance attribute of the first selected object: its fill or stroke at the chosen item, else its first effect, else its topmost fill. In isolation within a compound path, the active item matches the appearance that draws each member, and an explicit `item` matches the member's own stack. Ordinary object selections match the appearance that draws compound members, including within isolated compound shapes. Selected type paths supply their own fill or stroke",
            has_selection,
            same_attribute
        ),
        cmd!(
            "select.similar",
            "Select Similar Objects",
            [],
            None,
            "{by?: \"all\"|\"fillColor\"|\"fillAndStroke\"|\"strokeColor\"|\"strokeWeight\"|\"opacity\"|\"blendingMode\"|\"appearance\"|\"graphicStyle\"|\"shapeType\"|\"symbolInstance\"} the Control bar's Select Similar Objects button and its menu: runs the select.same command named by `by`. `all` selects the objects matching the first selected object by fill and stroke colors, stroke weight, opacity and blending mode (tints, compound paths and Live Paint faces as select.same.fillColor). A `by` given is kept for the session once the selection is made. An omitted `by` uses the kept one (`all` until one is given). Any other `by` is an error that keeps the selection and the kept attribute → {count, by}",
            has_style_reference,
            similar
        ),
    ]
}

/// Marks the selection's size in the current document and turns on the snap to it. When the snap was off, the marks of
/// the other open documents are cleared, so it does not come back in them. A selection without a usable size is an
/// error that keeps the earlier marks and the preference.
fn mark_size_reference(s: &mut Session, _: &Value) -> Result<Value> {
    const CMD: &str = "select.markSizeReference";
    let bounds = s.shown_box(&s.doc()?.selection.objects).ok_or_else(|| bad(CMD, "the selection has no bounds"))?;
    let [width, height] = [bounds.rect.width(), bounds.rect.height()];
    if !width.is_finite() || !height.is_finite() || (width <= 0.0 && height <= 0.0) {
        return Err(bad(CMD, "the selection has no usable dimensions"));
    }
    if !s.prefs.snap_to_size_reference {
        for st in &mut s.docs {
            st.snap_size_reference = None;
        }
    }
    s.doc_mut()?.snap_size_reference = Some([width, height]);
    s.prefs.snap_to_size_reference = true;
    let mut marked = json!({"width": width, "height": height});
    if !s.prefs.allow_snapping {
        marked["warning"] = json!("The size is marked. Resizing does not snap to it while Allow Snapping is off.");
    }
    Ok(marked)
}

/// Clears the current document's marked size, and turns the snap off unless another open document has a marked size.
fn clear_size_reference(s: &mut Session, _: &Value) -> Result<Value> {
    s.doc_mut()?.snap_size_reference = None;
    if !s.docs.iter().any(DocState::has_size_reference) {
        s.prefs.snap_to_size_reference = false;
    }
    ok()
}

/// The attributes Select Similar Objects (`select.similar`) selects by, in its menu's order, each
/// with the Select › Same command it runs; `all` compares the fill and stroke colours, the stroke
/// weight, the opacity and the blending mode at once, with no command of its own.
pub const SIMILAR: [(&str, Option<&str>); 11] = [
    ("all", None),
    ("fillColor", Some("select.same.fillColor")),
    ("fillAndStroke", Some("select.same.fillAndStroke")),
    ("strokeColor", Some("select.same.strokeColor")),
    ("strokeWeight", Some("select.same.strokeWeight")),
    ("opacity", Some("select.same.opacity")),
    ("blendingMode", Some("select.same.blendingMode")),
    ("appearance", Some("select.same.appearance")),
    ("graphicStyle", Some("select.same.graphicStyle")),
    ("shapeType", Some("select.same.shapeType")),
    ("symbolInstance", Some("select.same.symbolInstance")),
];

fn similar(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.similar";
    let by = match text_param(p, "by", C)? {
        Some(name) => *SIMILAR.iter().find(|(n, _)| *n == name).ok_or_else(|| {
            let names: Vec<&str> = SIMILAR.iter().map(|(n, _)| *n).collect();
            bad(C, format!("unknown `by` \"{name}\": expected one of {}", names.join(", ")))
        })?,
        None => *SIMILAR.iter().find(|(n, _)| *n == s.select_similar).unwrap_or(&SIMILAR[0]),
    };
    let mut r = match by.1 {
        Some(same_cmd) => s.execute(same_cmd, &json!({}))?,
        None => {
            let tint = s.prefs.select_same_tint_percent;
            let r = same_fill(s, C, |a, b| {
                same_paint(&fill_of(a), &fill_of(b), tint)
                    && same_paint(&stroke_of(a).0, &stroke_of(b).0, tint)
                    && (stroke_weight(a) - stroke_weight(b)).abs() < 1e-9
                    && (a.opacity - b.opacity).abs() < 1e-6
                    && a.blend == b.blend
            })?;
            // Select › Reselect repeats `all`, whichever attribute is kept by then.
            if let Some(last) = s.doc_mut()?.last_selection_cmd.as_mut() {
                last.params = json!({ "by": by.0 });
            }
            r
        }
    };
    s.select_similar = by.0;
    // A recorded action or the journal repeats the attribute used, not the one kept by then.
    s.note_journal("by", json!(by.0));
    r["by"] = json!(by.0);
    Ok(r)
}

/// Selectable objects: children of visible, unlocked layers (or of the isolation container).
/// The objects Select All takes: those of the isolated container, else of every layer (looking
/// through sublayers, which are not objects). In isolation mode there are none while the isolated
/// container, or a group or layer it is in, is hidden, locked or a template layer.
pub(crate) fn selectable(d: &Document, iso: Option<NodeId>) -> Vec<NodeId> {
    match iso.and_then(|i| d.node(i)) {
        Some(c) if d.ancestry(c.id).is_some_and(|a| a.iter().all(|i| d.node(*i).is_some_and(|n| n.visible && !n.locked && !n.is_template()))) => {
            // A single object isolated is all there is to select.
            if c.is_container() { c.layer_art(true) } else { vec![c.id] }
        }
        Some(_) => vec![],
        None => d.selectable_art(),
    }
}

/// Visit, in paint order, the objects Select All takes ([`selectable`]) and the objects inside
/// them, leaving out every hidden or locked object with what it holds. `f` returns whether to
/// visit the objects inside the one it is given.
pub(crate) fn walk_selectable(d: &Document, iso: Option<NodeId>, mut f: impl FnMut(&Node) -> bool) {
    walk_selectable_in(d, iso, |n, _| f(n));
}

/// [`walk_selectable`], handing `f` each object with the node that holds it in the tree: its
/// layer, sublayer, group or other container, or `None` for a top-level layer.
fn walk_selectable_in(d: &Document, iso: Option<NodeId>, mut f: impl FnMut(&Node, Option<&Node>) -> bool) {
    fn inside(n: &Node, parent: Option<&Node>, f: &mut impl FnMut(&Node, Option<&Node>) -> bool) {
        if n.visible && !n.locked && f(n, parent) {
            for c in n.children().into_iter().flatten() {
                inside(c, Some(n), f);
            }
        }
    }
    fn find(n: &Node, parent: Option<&Node>, tops: &BTreeSet<NodeId>, f: &mut impl FnMut(&Node, Option<&Node>) -> bool) {
        if tops.contains(&n.id) {
            return inside(n, parent, f);
        }
        for c in n.children().into_iter().flatten() {
            find(c, Some(n), tops, f);
        }
    }
    let tops: BTreeSet<NodeId> = selectable(d, iso).into_iter().collect();
    for l in &d.layers {
        find(l, None, &tops, &mut f);
    }
}

/// The objects [`walk_selectable`] visits.
pub(crate) fn selectable_ids(d: &Document, iso: Option<NodeId>) -> BTreeSet<NodeId> {
    let mut ids = BTreeSet::new();
    walk_selectable(d, iso, |n| {
        ids.insert(n.id);
        true
    });
    ids
}

/// Whether [`walk_selectable`] visits `id`, read from the objects that hold it instead of a walk of
/// the document. `locks` is the document's [`Document::locked_artboards`].
pub(crate) fn is_selectable(d: &Document, iso: Option<NodeId>, locks: &LockedArtboards, id: NodeId) -> bool {
    is_selectable_within(d, iso, Some(locks), id)
}

/// [`is_selectable`] without the locked artboards, for an edit's new selection: after the edit,
/// the session takes the art on a locked artboard out of the selection, except the new art the
/// edit made.
pub(crate) fn is_selectable_on_any_artboard(d: &Document, iso: Option<NodeId>, id: NodeId) -> bool {
    is_selectable_within(d, iso, None, id)
}

/// [`is_selectable`], leaving out the locked artboards when `locks` is `None`.
fn is_selectable_within(d: &Document, iso: Option<NodeId>, locks: Option<&LockedArtboards>, id: NodeId) -> bool {
    let Some(a) = d.ancestry(id) else { return false };
    if !a.iter().all(|i| d.node(*i).is_some_and(|n| n.visible && !n.locked && !n.is_template())) {
        return false;
    }
    match iso.and_then(|i| d.node(i)) {
        // Inside the isolated container, or the single object isolated.
        Some(c) => a.iter().position(|i| *i == c.id).is_some_and(|p| p + 1 < a.len() || !c.is_container()),
        None => {
            // The object Select All takes: the outermost one that is not a layer.
            let top = a.iter().filter_map(|i| d.node(*i)).find(|n| !n.is_layer());
            top.is_some_and(|t| locks.is_none_or(|l| l.is_empty() || !l.holds(t)))
        }
    }
}

/// The object Next Object Above (`dir` > 0) or Next Object Below selects from `cur`: the nearest
/// sibling of `cur` in that direction that [`walk_selectable`] visits. Hidden and locked objects
/// and sublayers are passed over. Only the siblings are read, not the rest of the document.
fn step_target(d: &Document, iso: Option<NodeId>, cur: NodeId, dir: i64) -> Option<NodeId> {
    let path = d.index_path(cur)?;
    let (&idx, up) = path.split_last()?;
    // The objects that hold `cur` and its siblings, from the top-level layer down.
    let mut holders = Vec::with_capacity(up.len());
    let mut siblings = &d.layers;
    for &i in up {
        let n = siblings.get(i)?;
        holders.push(n.as_ref());
        siblings = n.children()?;
    }
    let iso = iso.and_then(|i| d.node(i));
    let locks = d.locked_artboards();
    let visits = |n: &Node| walk_visits(&holders, n, iso, &locks);
    let next = if dir > 0 { siblings.iter().skip(idx + 1).find(|n| visits(n)) } else { siblings.iter().take(idx).rev().find(|n| visits(n)) };
    next.map(|n| n.id)
}

/// Whether [`walk_selectable`] visits `n`, read from the objects that hold it: `holders` are its
/// layer and the sublayers, groups and other containers inside it that hold `n`, outermost first
/// (its [`Document::ancestry`] without `n`). `iso` is the isolated object. Unlike
/// [`is_selectable`], it passes over sublayers and the ruler guides of a layer, which the walk
/// looks through or leaves out.
fn walk_visits(holders: &[&Node], n: &Node, iso: Option<&Node>, locks: &LockedArtboards) -> bool {
    let len = holders.len() + 1;
    let at = |i: usize| holders.get(i).copied().unwrap_or(n);
    let open = |i: usize| at(i).visible && !at(i).locked;
    let start = match iso {
        Some(c) => {
            let Some(p) = (0..len).find(|&i| at(i).id == c.id) else { return false };
            if !(0..=p).all(|i| open(i) && !at(i).is_template()) {
                return false;
            }
            // A single object isolated is all there is to select.
            if !c.is_container() {
                return p + 1 == len;
            }
            p + 1
        }
        None => 0,
    };
    // The object Select All takes: the first one that is not a layer, inside visible, unlocked
    // layers and sublayers that are not template layers.
    let Some(top) = (start..len).find(|&i| !at(i).is_layer()) else { return false };
    (start..top).all(|i| open(i) && !at(i).is_template())
        && !at(top).is_ruler_guide()
        && (top..len).all(open)
        && (iso.is_some() || locks.is_empty() || !locks.holds(at(top)))
}

/// The first selected object, in selection order, that [`is_selectable`] accepts.
pub(crate) fn first_selectable(st: &DocState) -> Option<&Node> {
    let locks = st.doc.locked_artboards();
    st.selection.objects.iter().find(|id| is_selectable(&st.doc, st.isolation, &locks, **id)).and_then(|id| st.doc.node(*id))
}

fn all(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.all";
    // A journaled Select All of the text being edited: true, or the frame of threaded text it selected.
    let of_text = match p.get("editing") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(true)) => Some(None),
        Some(v @ Value::Number(_)) => {
            let id = checked_id(s, v, C)?;
            if !matches!(s.doc()?.doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
                return Err(bad(C, format!("`editing` {v} is not a type object")));
            }
            Some(Some(id))
        }
        Some(v) => return Err(bad(C, format!("`editing` must be true or the id of a type object, not {v}"))),
    };
    // While the Type tool edits text, Select All takes all of that text and leaves the art
    // selection as it is (Illustrator: text cursor in a text object).
    if s.tool_wants_text() {
        // In a frame of threaded text, the whole story: the tool edits its first frame that holds
        // text with every frame's text selected, and that frame is selected when it was not.
        let editing = s.tool_options()["editing"].as_u64().map(NodeId);
        let story = match editing {
            Some(id) => super::threads::story_of(&s.doc()?.doc, id),
            None => vec![],
        };
        if let Some(&first) = story.first() {
            let d = &s.doc()?.doc;
            let holds_text = |f: &NodeId| matches!(d.node(*f).map(|n| &n.kind), Some(NodeKind::Text(t)) if t.runs.iter().any(|r| !r.text.is_empty()));
            let first = story.iter().copied().find(holds_text).unwrap_or(first);
            super::textedit::editing_range(s)?;
            let ids: Vec<u64> = story.iter().map(|id| id.0).collect();
            s.set_tool_option("selectAll", &json!({ "story": ids, "editing": first.0 }));
            let st = s.doc()?;
            let selected = std::iter::successors(Some(first), |c| st.doc.parent_of(*c)).any(|c| st.selection.contains(c));
            if !selected {
                s.select(|_, sel| sel.set([first]))?;
            }
            // A replay has no text being edited: it selects the frame this selected.
            s.note_journal("editing", if selected { json!(true) } else { json!(first.0) });
            let end = match s.doc()?.doc.node(first).map(|n| &n.kind) {
                Some(NodeKind::Text(t)) => t.plain_text().len(),
                _ => 0,
            };
            return Ok(json!({ "editing": first.0, "start": 0, "end": end, "story": ids }));
        }
        s.set_tool_option("selectAll", &json!(true));
        s.note_journal("editing", json!(true));
        let editing = s.tool_options()["editing"].clone();
        let id = editing.as_u64().map(NodeId);
        let end = id.and_then(|id| match &s.doc().ok()?.doc.node(id)?.kind {
            NodeKind::Text(t) => Some(t.plain_text().len()),
            _ => None,
        });
        return Ok(json!({ "editing": editing, "start": 0, "end": end.unwrap_or(0) }));
    }
    // Replayed with no text being edited: the art selection stays, or becomes the frame.
    if let Some(of_text) = of_text {
        if let Some(frame) = of_text {
            s.select(|_, sel| sel.set([frame]))?;
        }
        return Ok(json!({ "count": s.doc()?.selection.len() }));
    }
    let st = s.doc()?;
    let ids = selectable(&st.doc, st.isolation);
    select_whole(s, ids)?;
    Ok(json!({ "count": s.doc()?.selection.len() }))
}

/// Select the objects `ids` whole, for a command that finds them. Mesh points picked before are
/// unpicked: Delete then removes the meshes and envelopes, not their mesh lines or anchors.
pub(super) fn select_whole(s: &mut Session, ids: impl IntoIterator<Item = NodeId>) -> Result<()> {
    s.select(|_, sel| sel.set(ids))?;
    s.unpick_mesh_points();
    Ok(())
}

fn all_on_artboard(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = artboard_at(&st.doc, p, "artboard", "select.allOnArtboard")?.unwrap_or(0);
    let r = st.doc.artboards.get(i).map(|a| a.rect).ok_or_else(|| bad("select.allOnArtboard", "no such artboard"))?;
    let symbols = st.doc.symbol_boxes();
    let ids: Vec<NodeId> =
        selectable(&st.doc, st.isolation).into_iter().filter(|id| st.doc.node(*id).is_some_and(|n| on_artboard(n, &symbols, r))).collect();
    select_whole(s, ids)?;
    ok()
}

/// Is `n` on the artboard at `r`, as All on Active Artboard takes it: its geometric bounds (a
/// symbol instance's measured by its art) overlap the artboard, or its center is on it.
pub(crate) fn on_artboard(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes, r: craft_geom::Rect) -> bool {
    n.geometric_bounds_with(symbols).is_some_and(|b| b.intersect(r).area() > 0.0 || vectorcraft_doc::artboard_holds(r, b.center()))
}

fn none(s: &mut Session, _: &Value) -> Result<Value> {
    s.select(|_, sel| sel.clear())?;
    ok()
}

fn reselect(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let Some(last) = st.last_selection_cmd.clone() else { return ok() };
    // A failed replay also puts back the current layer and the highlighted rows that the restored
    // reference changed.
    let (active_layer, rows) = (st.active_layer, st.layer_rows.clone());
    // After Deselect, a Same command takes its reference again from the objects that were selected
    // when it ran, those still there (#903), with their target and Appearance context.
    let restore = st.selection.objects.is_empty() && st.selection.target.is_none() && restore_reselect_source(s, &last)?;
    let r = s.execute(&last.command, &last.params);
    if restore && r.is_err() {
        s.select(|_, sel| sel.clear())?;
        let st = s.doc_mut()?;
        st.active_layer = active_layer;
        st.layer_rows = rows;
    }
    r
}

fn restore_reselect_source(s: &mut Session, last: &LastSelectionCommand) -> Result<bool> {
    let st = s.doc()?;
    let d = &st.doc;
    let locks = d.locked_artboards();
    let target = last.target.filter(|id| d.is_editable_with(&locks, *id) && super::layer::in_isolation(d, st.isolation, *id));
    // Saved type paths that are hidden, locked or outside the isolated group are left out.
    let kept: Vec<&Node> = last
        .objects
        .iter()
        .filter_map(|id| d.node(*id))
        .filter(|n| !last.type_paths || (d.is_editable_with(&locks, n.id) && is_selectable(d, st.isolation, &locks, n.id)))
        .collect();
    // Type that can no longer have a type path (attached to a perspective plane, or no longer area
    // or path type) comes back as the type object itself, with the rest of the saved objects.
    let type_paths = last.type_paths
        && kept.iter().all(|n| n.extras().perspective.is_none() && matches!(&n.kind, NodeKind::Text(t) if t.type_path_outline().is_some()));
    let ids: Vec<_> = kept.iter().map(|n| n.id).collect();
    if ids.is_empty() && target.is_none() {
        return Ok(false);
    }
    s.select(|_, sel| {
        if type_paths {
            sel.set_type_paths(ids);
        } else {
            sel.set(ids);
        }
        sel.target = target;
    })?;
    let st = s.doc()?;
    let sel = &st.selection;
    // The saved row goes back only on the object the command takes its reference from again: the
    // equal row wherever the stack holds it now, else the row at the saved place while the stack
    // still holds the same fills and strokes in the same order (rows edited in place). A row that
    // moved into the place of a deleted one is not the saved row, and neither is a row of another
    // object's stack (a path that became a compound path's member shows the compound's).
    let refn = same_reference(st, &last.command).ok().map(|(n, _)| n);
    if let Some((index, owner, saved)) = &last.appearance_item
        && let Some(row) = saved.get(*index)
        && refn.is_some_and(|n| Some(n.id) == last.reference)
        && sel.target == last.target
        && sel.is_type_paths() == last.type_paths
        && last.target.as_ref().or(last.objects.first()) == sel.subjects().first()
        && let Some((now_owner, rows)) = indexed_rows(s)
        && now_owner == *owner
    {
        let edited_in_place = || rows.len() == saved.len() && rows.iter().zip(saved).all(|(now, was)| now.is_fill() == was.is_fill());
        let at = match rows.get(*index) {
            Some(r) if r == row => Some(*index),
            _ => rows.iter().position(|x| x == row).or_else(|| edited_in_place().then_some(*index)),
        };
        if let Some(index) = at {
            s.reactivate_appearance_item(index);
        }
    }
    Ok(true)
}

fn inverse(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let selected: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
    let ids: Vec<NodeId> = selectable(&st.doc, st.isolation).into_iter().filter(|id| !selected.contains(id)).collect();
    select_whole(s, ids)?;
    ok()
}

fn step(s: &mut Session, dir: i64) -> Result<Value> {
    let st = s.doc()?;
    let Some(cur) = st.selection.objects.first().copied() else { return ok() };
    let Some(id) = step_target(&st.doc, st.isolation, cur, dir) else { return ok() };
    select_whole(s, vec![id])?;
    ok()
}

pub(crate) const RESTORED_NEW_ART: &str = "restoredNewArt";
pub(crate) const RESTORE_NEW_ART_ONLY: &str = "restoreNewArtOnly";
/// A post-draw restoration replaces the preview pick even when every saved object is gone.
pub(crate) const CLEAR_MISSING_SELECTION: &str = "clearMissingSelection";

/// Whether a selection command loads paint proxies. A replay step that prepares the selection
/// for a specialized target leaves the proxies for the target command that follows.
pub(crate) fn loads_paints(command: &str, params: &Value) -> bool {
    let selects = command.starts_with("select.") || command.starts_with("addon.select.") || matches!(command, "layer.target" | "edit.searchSelect");
    selects && !(command == "select.set" && params[RESTORE_NEW_ART_ONLY] == true)
}

/// Keep the surviving IDs of a saved selection. A departing tool leaves the current selection
/// alone when its saved objects are all gone. Explicit commands still validate every ID.
fn selection_ids(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    if !s.restoring_selection {
        return checked_ids_param(s, p, "ids", command);
    }
    let mut ids = super::ids_param(p, "ids", command)?.ok_or_else(|| bad(command, "missing ids"))?;
    let doc = &s.doc()?.doc;
    let first = ids.first().copied();
    ids.retain(|id| doc.node(*id).is_some());
    if ids.is_empty()
        && p[CLEAR_MISSING_SELECTION] != true
        && let Some(first) = first
    {
        return Err(crate::EngineError::NoNode(first));
    }
    Ok(ids)
}

/// The new art on locked artboards that a step putting the selection back names in `p` ([`RESTORED_NEW_ART`]), which
/// stays editable while it is selected. Saved steps give what they recorded. A step of any other batch can only name
/// art that was new when the batch started, so that no command makes other art on a locked artboard editable. Other
/// art is no [`bad`] parameter, which would only skip the step: the batch fails, and the journal has nothing of it.
fn restored_new_art(s: &Session, p: &Value, command: &str) -> Result<Option<Vec<NodeId>>> {
    if s.replaying() {
        return super::ids_param(p, RESTORED_NEW_ART, command);
    }
    let Some(stash) = &s.batch_stash else { return Ok(None) };
    let Some(ids) = super::ids_param(p, RESTORED_NEW_ART, command)? else { return Ok(None) };
    let st = s.doc()?;
    let started_with = stash.new_art.get(&(st.uid, st.reverts));
    match ids.iter().find(|id| started_with.is_none_or(|art| !art.contains(id))) {
        Some(id) => Err(crate::EngineError::Other(format!("object {} was not new art when the batch started", id.0))),
        None => Ok(Some(ids)),
    }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = selection_ids(s, p, "select.set")?;
    let new_art = restored_new_art(s, p, "select.set")?;
    if new_art.is_some() || s.restoring_selection {
        s.select_recorded_objects(ids, new_art.unwrap_or_default().into_iter().collect(), false, p[CLEAR_MISSING_SELECTION] == true)?;
    } else {
        s.select(|_, sel| sel.set(ids.iter().copied()))?;
    }
    selection_result(s)
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = checked_ids_param(s, p, "ids", "select.add")?;
    let whole = switch_or(p, "whole", false, "select.add")?;
    s.select(|d, sel| if whole { sel.add_all_whole(d, ids) } else { sel.add_all(ids) })?;
    selection_result(s)
}

fn toggle(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = if p.get("ids").is_some() {
        checked_ids_param(s, p, "ids", "select.toggle")?
    } else {
        let value = p.get("id").ok_or_else(|| bad("select.toggle", "missing id or ids"))?;
        vec![checked_id(s, value, "select.toggle")?]
    };
    s.select(|_, sel| sel.toggle_all(ids))?;
    selection_result(s)
}

pub(crate) fn has_selectable_type_path(n: &Node) -> bool {
    n.extras().perspective.is_none() && matches!(&n.kind, NodeKind::Text(t) if t.type_path_outline().is_some())
}

/// `select.typePath`: the type paths of area type and type on a path outside perspective
/// ([`Selection::type_paths`]); every target must be editable and selectable within isolation.
/// Invalid targets leave the selection unchanged. Attaching selected type to perspective ends this mode during pruning.
fn type_path(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.typePath";
    let mut ids = selection_ids(s, p, C)?;
    if ids.is_empty() && !(s.restoring_selection && p[CLEAR_MISSING_SELECTION] == true) {
        return Err(bad(C, "`ids` must name at least one object"));
    }
    let mode = match text_param(p, "mode", C)? {
        None | Some("set") => "set",
        Some("add") => "add",
        Some("toggle") => "toggle",
        Some(m) => return Err(bad(C, format!("unknown mode {m:?}"))),
    };
    let new_art = if mode == "set" { restored_new_art(s, p, C)?.map(|ids| ids.into_iter().collect::<HashSet<_>>()) } else { None };
    let st = s.doc()?;
    let d = &st.doc;
    let locks = d.locked_artboards();
    let invalid = |id: NodeId| {
        let Some(n) = d.node(id) else { return Some(super::EngineError::NoNode(id)) };
        if !has_selectable_type_path(n) {
            return Some(bad(C, format!("object {} is not area type or type on a path outside perspective", id.0)));
        }
        let selectable = if let Some(new_art) = &new_art {
            is_selectable_on_any_artboard(d, st.isolation, id)
                && !d.layer_object(id).is_some_and(|object| !new_art.contains(&object.id) && locks.overlaps(object))
        } else {
            d.is_editable_with(&locks, id) && is_selectable(d, st.isolation, &locks, id)
        };
        if !selectable {
            return Some(bad(C, format!("object {} is hidden, locked or outside the isolated object", id.0)));
        }
        None
    };
    if s.restoring_selection {
        // A departing tool's restoration leaves the selection alone when no saved frame is eligible.
        let first_error = ids.iter().copied().find_map(invalid);
        let requested = !ids.is_empty();
        ids.retain(|id| invalid(*id).is_none());
        if requested
            && ids.is_empty()
            && p[CLEAR_MISSING_SELECTION] != true
            && let Some(error) = first_error
        {
            return Err(error);
        }
    } else if let Some(error) = ids.iter().copied().find_map(invalid) {
        return Err(error);
    }
    if let Some(new_art) = new_art {
        s.select_recorded_objects(ids, new_art, true, p[CLEAR_MISSING_SELECTION] == true)?;
        return selection_result(s);
    }
    s.select(|_, sel| match mode {
        "add" => sel.add_type_paths(ids),
        "toggle" => sel.toggle_type_paths(ids),
        _ => sel.set_type_paths(ids),
    })?;
    selection_result(s)
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.remove";
    let ids = if p.get("ids").is_some() {
        checked_ids_param(s, p, "ids", C)?
    } else {
        let value = p.get("id").ok_or_else(|| bad(C, "missing id or ids"))?;
        vec![checked_id(s, value, C)?]
    };
    s.select(|d, sel| {
        let targets: HashSet<NodeId> = ids.iter().copied().collect();
        if ids.iter().any(|id| d.ancestry(*id).is_some_and(|chain| chain.iter().any(|a| a != id && targets.contains(a)))) {
            for id in ids {
                sel.expand_to(d, id);
                if sel.contains(id) {
                    sel.remove(id);
                }
            }
            return;
        }
        sel.expand_to_each(d, ids);
        let gone: Vec<NodeId> = sel.objects.iter().copied().filter(|o| targets.contains(o)).collect();
        sel.remove_all(gone);
    })?;
    selection_result(s)
}

fn selection_result(s: &Session) -> Result<Value> {
    let selection = &s.doc()?.selection;
    Ok(json!({ "count": selection.len(), "ids": selection.objects }))
}

/// The prefix of every fingerprint [`path_fingerprint`] gives: the version of its hash.
const FINGERPRINT_PREFIX: &str = "v1:";

/// FNV-1a (64 bits) over the bytes written to it, starting from the offset basis.
pub(crate) struct Fnv(pub(crate) u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl std::io::Write for Fnv {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = buf.iter().fold(self.0, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The fingerprint of the path or compound path `n` that `select.storedPath` compares: FNV-1a (64
/// bits) over a kind byte, the fill rule and the anchors of the path, or of each member of the
/// compound path in order, as JSON, written as [`FINGERPRINT_PREFIX`] and 16 lowercase hex digits.
/// None for any object [`is_storable_kind`] does not take.
pub fn path_fingerprint(n: &Node) -> Option<String> {
    fn feed(h: &mut Fnv, n: &Node) -> Option<()> {
        use std::io::Write;
        match &n.kind {
            NodeKind::Path { path, rule, .. } => {
                h.write_all(b"P").ok()?;
                serde_json::to_writer(&mut *h, rule).ok()?;
                serde_json::to_writer(&mut *h, path).ok()
            }
            NodeKind::Compound { children, rule } => {
                h.write_all(b"C").ok()?;
                serde_json::to_writer(&mut *h, rule).ok()?;
                h.write_all(&(children.len() as u64).to_le_bytes()).ok()?;
                children.iter().try_for_each(|c| feed(h, c))
            }
            _ => None,
        }
    }
    if !is_storable_kind(n) {
        return None;
    }
    let mut h = Fnv::default();
    feed(&mut h, n)?;
    Some(format!("{FINGERPRINT_PREFIX}{:016x}", h.0))
}

/// Whether `n` is an object a Select Path step can store: a path that is not a guide, or a compound
/// path whose members all are.
fn is_storable_kind(n: &Node) -> bool {
    let path = |n: &Node| matches!(n.kind, NodeKind::Path { guide: false, .. });
    match &n.kind {
        NodeKind::Compound { children, .. } => children.iter().all(|c| path(c)),
        _ => path(n),
    }
}

/// The `id` and `fingerprint` of `select.storedPath`'s params `p`, or why they are not ones: an
/// object with only a non-negative whole `id` and a `fingerprint` that [`path_fingerprint`] could give.
pub fn stored_path_params(p: &Value) -> std::result::Result<(NodeId, &str), String> {
    let o = p.as_object().ok_or("`params` must be an object")?;
    if let Some(key) = o.keys().find(|k| !matches!(k.as_str(), "id" | "fingerprint")) {
        let keys = "id, fingerprint";
        return Err(format!("unknown parameter `{key}`; the command takes: {keys}"));
    }
    let value = o.get("id").unwrap_or(&Value::Null);
    let id = value.as_u64().map(NodeId).ok_or_else(|| format!("invalid object id {value}: expected a non-negative integer"))?;
    let fingerprint = o.get("fingerprint").and_then(Value::as_str).unwrap_or_default();
    let hex = fingerprint.strip_prefix(FINGERPRINT_PREFIX).unwrap_or_default();
    if hex.len() != 16 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("`fingerprint` must be \"v1:\" and 16 lowercase hex digits".into());
    }
    Ok((id, fingerprint))
}

/// Why the object `id` of `st` cannot be the path of a Select Path step: it is not there, is not a
/// path (not a guide) or compound path ([`is_storable_kind`]), is a member of a compound path, cannot
/// be selected ([`is_selectable`]), or is on a locked artboard, in isolation mode too.
fn storable_path(st: &DocState, id: NodeId) -> std::result::Result<(), String> {
    let value = id.0;
    let n = st.doc.node(id).ok_or_else(|| format!("no such object id {value}"))?;
    let in_compound = st.doc.parent_of(id).and_then(|p| st.doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
    if !is_storable_kind(n) || in_compound {
        return Err(WHOLE_PATH.into());
    }
    // In isolation mode `is_selectable` does not look at the locked artboards, so they are checked here too.
    let locks = st.doc.locked_artboards();
    if !is_selectable(&st.doc, st.isolation, &locks, id) || locks.holds_id(id) {
        return Err("the path is hidden or locked, or cannot be selected here".into());
    }
    Ok(())
}

/// What [`storable_selection`] asks for when the selection is not a whole path or compound path.
const WHOLE_PATH: &str = "select one whole path or compound path";

/// The one object selected in `st` when it can be the path of a Select Path step: a whole path or
/// compound path that can be selected ([`storable_path`]). An error for no selection, several
/// objects, a path with ruler guides, anchors or segments of a path alone, a group, type or any other object, a guide, or a
/// member of a compound path. It does not hash the path, so menus can ask it every frame.
pub fn storable_selection(st: &DocState) -> std::result::Result<NodeId, String> {
    let sel = &st.selection;
    let id = match sel.objects.as_slice() {
        [] => return Err("select a path".into()),
        [id] if sel.guides.is_empty() => *id,
        _ => return Err("select only one path".into()),
    };
    if sel.anchors.get(&id).is_some_and(|a| !a.is_empty()) || sel.segments.get(&id).is_some_and(|s| !s.is_empty()) {
        return Err(WHOLE_PATH.into());
    }
    storable_path(st, id)?;
    Ok(id)
}

/// The params of a `select.storedPath` step for the path selected in `st` ([`storable_selection`]):
/// `{id, fingerprint}`.
pub fn stored_path_step(st: &DocState) -> std::result::Result<Value, String> {
    let id = storable_selection(st)?;
    let fingerprint = st.doc.node(id).and_then(path_fingerprint).ok_or(WHOLE_PATH)?;
    Ok(json!({ "id": id.0, "fingerprint": fingerprint }))
}

/// `select.storedPath {id, fingerprint}`: selects only the path `id` when it is still the path the
/// step stored ([`path_fingerprint`]) and can be selected ([`storable_path`]); else an error, and
/// the selection stays as it was.
fn stored_path(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.storedPath";
    let (id, fingerprint) = stored_path_params(p).map_err(|e| bad(C, e))?;
    let st = s.doc()?;
    let value = id.0;
    let n = st.doc.node(id).ok_or_else(|| bad(C, format!("no such object id {value}")))?;
    if path_fingerprint(n).as_deref() != Some(fingerprint) {
        return Err(bad(C, format!("object {value} is not the stored path: it changed, or the document is another one")));
    }
    storable_path(st, id).map_err(|e| bad(C, e))?;
    s.select(|_, sel| sel.set([id]))?;
    selection_result(s)
}

/// Whether `select.key {id}` takes object `id` as the key object of `selection`: a selected object that is no member of a
/// compound path and not inside another selected object.
pub fn can_be_key_object(doc: &Document, selection: &Selection, id: NodeId) -> bool {
    // A selected top-level object is the only top-level object among the selected ones of
    // itself and its ancestors.
    let selected: Vec<NodeId> = doc.ancestry(id).unwrap_or_default().into_iter().filter(|a| selection.contains(*a)).collect();
    super::edit::roots_in_paint_order(doc, &selected) == [id]
}

fn key(s: &mut Session, p: &Value) -> Result<Value> {
    let id = p.get("id").map(|value| checked_id(s, value, "select.key")).transpose()?;
    let guide = match crate::cmd::given(p, "guide") {
        Some(v) => {
            Some(v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad("select.key", "`guide` must be a guide index (guide.list)"))?)
        }
        None => None,
    };
    if let Some(v) = crate::cmd::given(p, "anchor") {
        return key_anchor(s, id, guide, v);
    }
    if let Some(g) = guide {
        let sel = &s.doc()?.selection;
        if id.is_some() {
            return Err(bad("select.key", "give `id` or `guide`, not both"));
        }
        let gid = super::docmenu::guide_ids(&s.doc()?.doc).get(g).copied();
        let Some(gid) = gid.filter(|id| sel.guides.contains(id)) else {
            return Err(bad("select.key", format!("guide {g} is not selected")));
        };
        if sel.is_empty() {
            return Err(bad("select.key", "select objects to align to the guide"));
        }
        s.select(|_, sel| {
            sel.key = None;
            sel.key_anchor = None;
            sel.key_guide = Some(gid);
        })?;
        return key_result(s);
    }
    if let Some(id) = id {
        let st = s.doc()?;
        if !can_be_key_object(&st.doc, &st.selection, id) {
            return Err(bad("select.key", format!("object {id} is not a selected top-level object")));
        }
    }
    s.select(|_, sel| {
        sel.key = id;
        sel.key_guide = None;
        sel.key_anchor = None;
    })?;
    key_result(s)
}

/// `select.key {id, anchor: [subpath, anchor]}`: anchor point `anchor` of path `id`, selected with
/// Direct Selection beside at least one other point, becomes the key anchor
/// ([`vectorcraft_doc::Selection::key_anchor`]).
fn key_anchor(s: &mut Session, id: Option<NodeId>, guide: Option<usize>, v: &Value) -> Result<Value> {
    const C: &str = "select.key";
    let r = match checked_refs(Some(&Value::Array(vec![v.clone()])), C)?.as_slice() {
        [r] => *r,
        _ => return Err(bad(C, "`anchor` must be a [subpath, anchor] pair")),
    };
    if guide.is_some() {
        return Err(bad(C, "give `anchor` or `guide`, not both"));
    }
    let id = id.ok_or_else(|| bad(C, "`anchor` needs `id`, the path the point is on"))?;
    let st = s.doc()?;
    let sel = &st.selection;
    let on_path = st.doc.node(id).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths.get(r.0).is_some_and(|sp| r.1 < sp.anchors.len()));
    let is_selected_anchor = on_path
        && !sel.segments.contains_key(&id)
        && (sel.anchors.get(&id).is_some_and(|set| set.contains(&r)) || (!sel.anchors.contains_key(&id) && sel.contains(id)));
    if !is_selected_anchor {
        return Err(bad(C, format!("anchor [{}, {}] of object {id} is not a selected anchor point", r.0, r.1)));
    }
    // Check the new key on a copy first, so a request that fails leaves the key as it was.
    let mut trial = sel.clone();
    if !trial.anchors.contains_key(&id)
        && let Some(p) = st.doc.node(id).and_then(|n| n.path_data())
    {
        trial.anchors.insert(id, p.anchors().map(|(s, a, _)| (s, a)).collect());
    }
    trial.key_anchor = Some((id, r));
    trial.prune(&st.doc);
    if trial.key_anchor.is_none() {
        return Err(bad(C, "select another anchor point to align to the key anchor"));
    }
    s.select(|d, sel| {
        if !sel.anchors.contains_key(&id)
            && let Some(p) = d.node(id).and_then(|n| n.path_data())
        {
            sel.anchors.insert(id, p.anchors().map(|(s, a, _)| (s, a)).collect());
        }
        sel.key_anchor = Some((id, r));
    })?;
    key_result(s)
}

/// `{key}`, with `guide` when a guide is the key and `keyAnchor` (`{id, anchor}`) when an anchor
/// point is.
fn key_result(s: &Session) -> Result<Value> {
    let st = s.doc()?;
    let mut out = json!({ "key": st.selection.key });
    if let Some(g) = st.selection.key_guide.and_then(|id| super::docmenu::guide_indexes(&st.doc, &[id]).first().copied()) {
        out["guide"] = json!(g);
    }
    if let Some((id, (si, ai))) = st.selection.key_anchor {
        out["keyAnchor"] = json!({ "id": id.0, "anchor": [si, ai] });
    }
    Ok(out)
}

/// `[[subpath, anchor]…]` anchor references of `cmd`: a malformed entry fails rather than being
/// left out, which would act on other anchors than the ones given.
pub(crate) fn checked_refs(v: Option<&Value>, cmd: &str) -> Result<Vec<(usize, usize)>> {
    let refs = v.and_then(Value::as_array).ok_or_else(|| bad(cmd, "`anchors` must be an array of [subpath, anchor] pairs"))?;
    refs.iter()
        .map(|v| {
            let Some([subpath, anchor]) = v.as_array().map(Vec::as_slice) else {
                return Err(bad(cmd, format!("invalid anchor reference {v}: expected [subpath, anchor]")));
            };
            let coordinate = |v: &Value| {
                v.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| bad(cmd, format!("invalid anchor index {v}: expected a non-negative integer")))
            };
            Ok((coordinate(subpath)?, coordinate(anchor)?))
        })
        .collect()
}

fn segment_endpoints(doc: &Document, id: NodeId, refs: &BTreeSet<(usize, usize)>, cmd: &str) -> Result<BTreeSet<(usize, usize)>> {
    let path = doc.node(id).and_then(|n| n.path_data()).ok_or_else(|| bad(cmd, "object is not a path"))?;
    let mut endpoints = BTreeSet::new();
    for &(si, seg) in refs {
        let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count()).ok_or_else(|| bad(cmd, "segment does not exist"))?;
        let n = sp.anchors.len().max(1);
        endpoints.extend([(si, seg), (si, (seg + 1) % n)]);
    }
    Ok(endpoints)
}

pub(crate) const RECORDED_SEGMENT_ENDPOINTS: &str = "recordedSegmentEndpoints";

/// The subpath index, start and end anchor indices, and anchor count for each segment.
pub(crate) fn recorded_segment_endpoints(doc: &Document, id: NodeId, refs: &BTreeSet<(usize, usize)>) -> Option<Value> {
    let path = doc.node(id).and_then(|n| n.path_data())?;
    let mut endpoints = Vec::with_capacity(refs.len());
    for &(si, seg) in refs {
        let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count())?;
        let n = sp.anchors.len();
        endpoints.push(json!([si, seg, (seg + 1) % n.max(1), n]));
    }
    Some(Value::Array(endpoints))
}

/// `select.sharedPoints`: selects the anchors, or the segments, that share the place nearest to a point.
fn shared_points(s: &mut Session, p: &Value) -> Result<Value> {
    use vectorcraft_tools::shared::{SharedSet, set_at};
    const C: &str = "select.sharedPoints";
    let at = craft_geom::Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let tolerance = number_or(p, "tolerance", 1.0, C)?;
    if !(at.x.is_finite() && at.y.is_finite()) {
        return Err(bad(C, "x and y must be finite"));
    }
    if !(tolerance.is_finite() && tolerance >= 0.0) {
        return Err(bad(C, "`tolerance` must be 0 or more"));
    }
    let add = super::object::choice(p, C, "mode", &["set", "add"])? == Some("add");
    s.doc()?;
    let found = s.with_tool_cx(crate::ViewInfo::default(), |_, cx| set_at(cx, at, tolerance));
    let found = found.ok_or_else(|| bad(C, "no anchor or segment within the tolerance of the point"))?;
    let (key, sets) = match &found {
        SharedSet::Anchors(sets) => ("anchors", sets),
        SharedSet::Segments(sets) => ("segments", sets),
    };
    let mut picks = vec![];
    for (&id, refs) in sets {
        let (ends, segments) = match &found {
            SharedSet::Anchors(_) => (refs.clone(), BTreeSet::new()),
            SharedSet::Segments(_) => (segment_endpoints(&s.doc()?.doc, id, refs, C)?, refs.clone()),
        };
        picks.push((id, ends, segments));
    }
    let listed: Vec<Value> = sets.iter().map(|(id, refs)| json!({"id": id.0, key: refs})).collect();
    s.select(|_, sel| {
        sel.direction_handles = false;
        if !add {
            sel.clear();
        }
        for (id, ends, segments) in picks {
            if sel.contains(id) && sel.partial(id).is_none() {
                continue;
            }
            sel.add(id);
            sel.anchors.entry(id).or_default().extend(ends);
            if !segments.is_empty() {
                sel.segments.entry(id).or_default().extend(segments);
            }
        }
    })?;
    Ok(json!({ key: listed }))
}

fn segments(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.segments";
    let id = checked_id(s, p.get("id").ok_or_else(|| bad(C, "missing id"))?, C)?;
    let refs: BTreeSet<_> = checked_refs(p.get("segments"), C)?.into_iter().collect();
    let mode = match recorded_text(p, "mode", C)? {
        None | Some("set") => "set",
        Some("add") => "add",
        Some("toggle") => "toggle",
        Some(m) => return Err(bad(C, format!("unknown mode {m:?}"))),
    };
    let st = s.doc()?;
    if s.restoring_selection && !st.doc.is_editable(id) {
        return ok();
    }
    let endpoints = segment_endpoints(&st.doc, id, &refs, C);
    if s.restoring_selection
        && (p.get(RECORDED_SEGMENT_ENDPOINTS).is_some_and(|recorded| recorded_segment_endpoints(&st.doc, id, &refs).as_ref() != Some(recorded))
            || !endpoints.as_ref().is_ok_and(|endpoints| st.selection.anchors.get(&id).is_some_and(|anchors| endpoints.is_subset(anchors))))
    {
        s.select(|_, sel| sel.remove(id))?;
        return Ok(json!({"skipped": true, "reason": "recorded segment no longer matches the path or its selected anchors"}));
    }
    let endpoints = endpoints?;
    s.select(|d, sel| {
        sel.direction_handles = false;
        if mode == "set" {
            sel.clear();
            if !refs.is_empty() {
                sel.add(id);
                sel.anchors.insert(id, endpoints);
                sel.segments.insert(id, refs);
            }
        } else if mode == "add" {
            if !refs.is_empty() {
                sel.add(id);
                sel.anchors.entry(id).or_default().extend(endpoints);
                sel.segments.entry(id).or_default().extend(refs);
            }
        } else if mode == "toggle" {
            let seg_entry = sel.segments.entry(id).or_default();
            let mut removed_endpoints = BTreeSet::new();
            let mut added_endpoints = BTreeSet::new();
            let path = d.node(id).and_then(|n| n.path_data());
            for &(si, seg) in &refs {
                let Some(sp) = path.as_ref().and_then(|p| p.subpaths.get(si)) else { continue };
                let n = sp.anchors.len().max(1);
                let end1 = (si, seg);
                let end2 = (si, (seg + 1) % n);
                if seg_entry.contains(&(si, seg)) {
                    seg_entry.remove(&(si, seg));
                    removed_endpoints.insert(end1);
                    removed_endpoints.insert(end2);
                } else {
                    seg_entry.insert((si, seg));
                    added_endpoints.insert(end1);
                    added_endpoints.insert(end2);
                }
            }
            let mut surviving_seg_endpoints = BTreeSet::new();
            for &(si, seg) in seg_entry.iter() {
                if let Some(sp) = path.as_ref().and_then(|p| p.subpaths.get(si)) {
                    let n = sp.anchors.len().max(1);
                    surviving_seg_endpoints.insert((si, seg));
                    surviving_seg_endpoints.insert((si, (seg + 1) % n));
                }
            }
            let anchor_entry = sel.anchors.entry(id).or_default();
            for pt in removed_endpoints {
                if !surviving_seg_endpoints.contains(&pt) {
                    anchor_entry.remove(&pt);
                }
            }
            anchor_entry.extend(added_endpoints);
            if seg_entry.is_empty() {
                sel.segments.remove(&id);
            }
            if anchor_entry.is_empty() {
                sel.remove(id);
            } else {
                sel.add(id);
            }
        }
    })?;
    ok()
}

fn anchors(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.anchors";
    let id = checked_id(s, p.get("id").ok_or_else(|| bad(C, "missing id"))?, C)?;
    let refs = checked_refs(p.get("anchors"), C)?;
    let mode = match recorded_text(p, "mode", C)? {
        None | Some("set") => "set",
        Some("add") => "add",
        Some("toggle") => "toggle",
        Some(m) => return Err(bad(C, format!("unknown mode {m:?}"))),
    };
    if s.restoring_selection && !s.doc()?.doc.is_editable(id) {
        return ok();
    }
    s.select(|d, sel| {
        if mode == "set" {
            sel.clear();
        }
        // A path selected as a whole has every anchor selected: toggle and add start from them all,
        // but only when no partial anchor selection is active and only on a single isolated object.
        // A toggle on a path inside a selected group selects the path itself in the group's place,
        // beside the group's other objects, and starts from all its anchors, unless some of its own
        // anchors are already selected: then only the clicked anchors change. A toggle on a group
        // member that is itself selected whole (as an earlier toggle in the group leaves the other
        // members) starts from all its anchors whatever else is selected.
        let toggle = mode == "toggle";
        let inside = toggle && sel.expand_to(d, id);
        let own = sel.contains(id) && sel.partial(id).is_none();
        let in_group = || d.ancestry(id).is_some_and(|c| c.len() >= 2 && d.node(c[c.len() - 2]).is_some_and(|n| !n.is_layer()));
        let whole = (inside && sel.partial(id).is_none()) || (own && ((sel.anchors.is_empty() && sel.objects.len() <= 1) || (toggle && in_group())));
        sel.add(id);
        // The ends of the picked segments aren't selected anchors: start from the others.
        let ends = sel.segments.remove(&id).and_then(|segments| segment_endpoints(d, id, &segments, C).ok());
        let e = sel.anchors.entry(id).or_default();
        if let Some(ends) = ends {
            e.retain(|r| !ends.contains(r));
        }
        if whole && let Some(path) = d.node(id).and_then(|n| n.path_data()) {
            e.extend(path.anchors().map(|(s, i, _)| (s, i)));
        }
        for r in refs {
            if mode == "toggle" && e.contains(&r) {
                e.remove(&r);
            } else {
                e.insert(r);
            }
        }
        if e.is_empty() {
            sel.remove(id);
        }
    })?;
    ok()
}

fn anchors_many(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.anchorsMany";
    // `add: true` is the older spelling of mode add.
    let add = recorded_switch_or(p, "add", false, C)?;
    let mode = match recorded_text(p, "mode", C)? {
        Some(m @ ("set" | "add" | "toggle" | "subtract" | "replace")) => m,
        Some(m) => return Err(bad("select.anchorsMany", format!("unknown mode {m:?}"))),
        None if add => "add",
        None => "set",
    };
    let handles = switch_or(p, "directionHandles", false, C)?;
    if handles && !matches!(mode, "set" | "replace") {
        return Err(bad(C, "`directionHandles` needs mode set or replace"));
    }
    let raw = p.get("items").and_then(Value::as_array).ok_or_else(|| bad(C, "`items` must be an array of {id, anchors}"))?;
    let mut segments: HashMap<NodeId, BTreeSet<(usize, usize)>> = HashMap::new();
    let mut items: Vec<(NodeId, BTreeSet<(usize, usize)>)> = raw
        .iter()
        .map(|it| {
            let id = it.get("id").ok_or_else(|| bad(C, "each item needs an id"))?;
            let id = if s.restoring_selection {
                id.as_u64().map(NodeId).ok_or_else(|| bad(C, format!("invalid object id {id}: expected a non-negative integer")))?
            } else {
                checked_id(s, id, C)?
            };
            let mut refs: BTreeSet<_> = checked_refs(it.get("anchors"), C)?.into_iter().collect();
            // Items apply in order: a later one replaces the picks of an earlier one on the same path.
            segments.remove(&id);
            if let Some(picks) = it.get("segments") {
                if mode != "replace" {
                    return Err(bad(C, "`segments` needs mode replace"));
                }
                if handles {
                    return Err(bad(C, "give `segments` or `directionHandles`, not both"));
                }
                if !picks.is_array() {
                    return Err(bad(C, "`segments` must be an array of [subpath, segment] pairs"));
                }
                let picks: BTreeSet<_> = checked_refs(Some(picks), C)?.into_iter().collect();
                if !picks.is_empty() {
                    match segment_endpoints(&s.doc()?.doc, id, &picks, C) {
                        Ok(endpoints) => {
                            refs.extend(endpoints);
                            segments.insert(id, picks);
                        }
                        // Playback leaves out segments the path no longer has.
                        Err(_) if s.restoring_selection => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            Ok((id, refs))
        })
        .collect::<Result<_>>()?;
    let listed: BTreeSet<NodeId> = if handles { items.iter().map(|(id, _)| *id).collect() } else { BTreeSet::new() };
    if s.restoring_selection {
        let doc = &s.doc()?.doc;
        let editable = doc.editable();
        items.retain(|(id, _)| editable(*id) && doc.node(*id).is_some_and(|node| !node.is_ruler_guide()));
    }
    let open = switch_or(p, "openGroups", true, C)? && matches!(mode, "toggle" | "subtract");
    let guides_locked = s.menu.guides_locked;
    // A recorded point pick on an object that is no longer a path is dropped, so playback does not
    // leave the whole object selected in its place.
    let drop_non_paths = s.restoring_selection && mode == "replace";
    s.select(|d, sel| {
        let marked = (mode != "set" && sel.direction_handles).then(|| sel.clone());
        if open {
            let parts: Vec<NodeId> =
                items.iter().filter(|(id, refs)| !locked_guide_path(d, *id, guides_locked) && names_part(d, *id, refs)).map(|(id, _)| *id).collect();
            open_groups(d, sel, &parts);
        }
        select_anchor_items(d, sel, items, mode, drop_non_paths);
        // A listed path that is not selected has no picked anchors, and takes no segments.
        sel.segments.extend(segments.into_iter().filter(|(id, _)| sel.anchors.contains_key(id)));
        if let Some(marked) = marked {
            list_same_picks(d, sel, marked);
        }
    })?;
    if handles {
        // `select` leaves out locked guides and art on a locked artboard.
        let st = s.doc_mut()?;
        let (d, sel) = (&st.doc, &mut st.selection);
        let path = |id: &NodeId| d.node(*id).and_then(|n| n.path_data());
        let editable = d.editable();
        // `replace` leaves a listed path out that is not selected or that gets no anchors.
        let listed_only = !sel.objects.is_empty() && (mode == "replace" || sel.objects.len() == listed.len()) && sel.guides.is_empty();
        let can_show = |id: &NodeId| path(id).is_some() && editable(*id);
        if listed_only && listed.iter().all(can_show) && sel.objects.iter().all(|id| listed.contains(id)) {
            // A path listed with all its anchors is selected whole; Direction Handles lists them.
            for id in &sel.objects {
                sel.anchors.entry(*id).or_insert_with(|| path(id).into_iter().flat_map(|p| p.anchors().map(|(s, i, _)| (s, i))).collect());
            }
            sel.direction_handles = true;
        }
    }
    ok()
}

/// Is `id` a path made into a guide, which cannot be selected or deselected while guides are locked?
pub(crate) fn locked_guide_path(d: &Document, id: NodeId, guides_locked: bool) -> bool {
    guides_locked && d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: true, .. }))
}

/// Before `ids` are deselected: each selected group or compound path around one of them gives way
/// to the objects inside it ([`Selection::expand_to_each`]). One around it that `ids` lists too
/// does not, since it is deselected whole. Neither does a live object such as an envelope or a
/// blend, which would come apart.
pub(crate) fn open_groups(d: &Document, sel: &mut Selection, ids: &[NodeId]) {
    let (listed, selected): (HashSet<NodeId>, HashSet<NodeId>) = (ids.iter().copied().collect(), sel.objects.iter().copied().collect());
    let opens = |id: &NodeId| {
        let Some(mut around) = d.ancestry(*id) else { return false };
        around.pop();
        let Some(top) = around.iter().position(|a| selected.contains(a)) else { return false };
        around[top..].iter().all(|a| !listed.contains(a) && d.node(*a).is_some_and(opens_for_deselection))
    };
    sel.expand_to_each(d, ids.iter().copied().filter(opens));
}

/// Does an item of `select.anchorsMany` change its object: has it no anchors, or does `refs` name
/// one of them?
fn names_part(d: &Document, id: NodeId, refs: &BTreeSet<AnchorRef>) -> bool {
    let path = d.node(id).and_then(|n| n.path_data());
    path.is_none_or(|p| p.anchors().next().is_none() || refs.iter().any(|(si, ai)| p.subpaths.get(*si).is_some_and(|sp| *ai < sp.anchors.len())))
}

/// `select.anchorsMany`'s change to `sel`: each item in order, with the selected objects kept in a
/// [`Members`] map while the items run, so that an item's membership check and change don't go
/// through `sel.objects`.
/// With `drop_non_paths`, replace mode deselects a listed object that is not a path instead of
/// leaving it selected.
pub(super) fn select_anchor_items(d: &Document, sel: &mut Selection, items: Vec<(NodeId, BTreeSet<AnchorRef>)>, mode: &str, drop_non_paths: bool) {
    if mode == "set" {
        sel.clear();
    }
    if items.is_empty() {
        return;
    }
    sel.direction_handles = false;
    let mut members = Members::of(sel);
    for (id, refs) in items {
        let endpoints = sel.segments.remove(&id).and_then(|segments| segment_endpoints(d, id, &segments, "select.anchorsMany").ok());
        let all: BTreeSet<AnchorRef> =
            d.node(id).and_then(|n| n.path_data()).map(|p| p.anchors().map(|(s, i, _)| (s, i)).collect()).unwrap_or_default();
        if mode == "replace" {
            // Only paths take point picks here; other listed objects keep their selection unless
            // playback drops them.
            let is_path = d.node(id).and_then(|n| n.path_data()).is_some();
            if !is_path && drop_non_paths && members.contains(id) {
                members.remove(sel, id);
            } else if is_path && members.contains(id) {
                let picked: BTreeSet<_> = refs.intersection(&all).copied().collect();
                if picked.is_empty() {
                    members.remove(sel, id);
                } else {
                    sel.anchors.insert(id, picked);
                }
            }
            continue;
        }
        // An object without anchors changes selection as a whole.
        if all.is_empty() {
            match mode {
                "toggle" => members.toggle(sel, id),
                "subtract" => members.remove(sel, id),
                _ => members.add(sel, id),
            }
            continue;
        }
        // From the anchors selected now (all of them for a path selected as a whole).
        let now = match sel.partial(id) {
            Some(a) => match &endpoints {
                Some(endpoints) => a.difference(endpoints).copied().collect(),
                None => a.clone(),
            },
            None if members.contains(id) => all.clone(),
            None => BTreeSet::new(),
        };
        let refs: BTreeSet<AnchorRef> = refs.intersection(&all).copied().collect();
        let next: BTreeSet<AnchorRef> = match mode {
            "toggle" => now.symmetric_difference(&refs).copied().collect(),
            "subtract" => now.difference(&refs).copied().collect(),
            _ => now.union(&refs).copied().collect(),
        };
        if next.is_empty() {
            members.remove(sel, id);
            continue;
        }
        members.add(sel, id);
        if next.len() < all.len() {
            sel.anchors.insert(id, next);
        } else {
            sel.anchors.remove(&id);
        }
    }
    members.finish(sel);
}

/// List the anchors in `sel` as `marked` lists them when both hold the same picks. Direction Handles
/// lists all the anchors of a path, and [`select_anchor_items`] selects such a path as a whole.
fn list_same_picks(d: &Document, sel: &mut Selection, marked: Selection) {
    let same = |(id, picked): (&NodeId, &BTreeSet<AnchorRef>)| match sel.anchors.get(id) {
        Some(now) => now == picked,
        None => d.node(*id).and_then(|n| n.path_data()).is_some_and(|p| p.anchors().map(|(s, i, _)| (s, i)).eq(picked.iter().copied())),
    };
    let same_picks = marked.anchors.iter().all(same) && sel.anchors.keys().all(|id| marked.anchors.contains_key(id));
    if same_picks && sel.objects == marked.objects {
        sel.anchors = marked.anchors;
    }
}

/// The selected objects of a [`Selection`] while [`select_anchor_items`] changes them. Each
/// selected id maps to the activation that selected it: 0 for the objects selected before, and
/// a new number for each later [`Members::add`] of an unselected id, which `added` lists in order.
/// [`Members::finish`] writes them back to `objects`.
struct Members {
    live: std::collections::HashMap<NodeId, usize>,
    added: Vec<(NodeId, usize)>,
    removed: bool,
}

impl Members {
    fn of(sel: &Selection) -> Self {
        count_objects_walk();
        Self { live: sel.objects.iter().map(|id| (*id, 0)).collect(), added: Vec::new(), removed: false }
    }

    fn contains(&self, id: NodeId) -> bool {
        self.live.contains_key(&id)
    }

    /// [`Selection::add`]: clears what any selection change clears, and selects `id` at the end
    /// unless it is selected.
    fn add(&mut self, sel: &mut Selection, id: NodeId) {
        sel.type_paths.clear();
        sel.target = None;
        sel.slices.clear();
        sel.symbol_part = None;
        sel.on_path_member = None;
        if let std::collections::hash_map::Entry::Vacant(e) = self.live.entry(id) {
            let activation = self.added.len() + 1;
            e.insert(activation);
            self.added.push((id, activation));
        }
    }

    /// [`Selection::remove`]: clears what any selection change clears, and deselects `id` with
    /// its anchors, segments, and the key or key anchor it is.
    fn remove(&mut self, sel: &mut Selection, id: NodeId) {
        sel.type_paths.remove(&id);
        sel.target = None;
        sel.slices.clear();
        sel.symbol_part = None;
        sel.on_path_member = None;
        if self.live.remove(&id).is_some() {
            self.removed = true;
        }
        sel.anchors.remove(&id);
        sel.segments.remove(&id);
        if sel.key == Some(id) {
            sel.key = None;
        }
        if sel.key_anchor.is_some_and(|(k, _)| k == id) {
            sel.key_anchor = None;
        }
    }

    /// [`Selection::toggle`].
    fn toggle(&mut self, sel: &mut Selection, id: NodeId) {
        if self.contains(id) { self.remove(sel, id) } else { self.add(sel, id) }
    }

    /// Writes the selected objects to `sel.objects`: the slots of the objects selected before and
    /// still selected by that activation, in their order, then the ids selected since and still
    /// selected by the activation that added them, in the order they were added.
    fn finish(self, sel: &mut Selection) {
        if self.removed {
            count_objects_walk();
            sel.objects.retain(|id| self.live.get(id) == Some(&0));
        }
        sel.objects.extend(self.added.into_iter().filter(|(id, n)| self.live.get(id) == Some(n)).map(|(id, _)| id));
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many walks [`select_anchor_items`] made over the selected objects on this thread.
    pub(crate) static OBJECTS_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: count one walk over the selected objects.
fn count_objects_walk() {
    #[cfg(test)]
    OBJECTS_WALKS.set(OBJECTS_WALKS.get() + 1);
}

/// Select › Same › Fill/Stroke Color: is `a` the same colour as `b`? Tints of one global or spot
/// swatch are, unless `tint` (General › Select Same Tint %) asks for the same tint too.
pub(crate) fn same_paint(a: &Paint, b: &Paint, tint: bool) -> bool {
    match (a, b) {
        (Paint::Solid { swatch: Some(x), tint: ta, .. }, Paint::Solid { swatch: Some(y), tint: tb, .. }) if x == y => !tint || (ta - tb).abs() < 1e-4,
        _ => a == b,
    }
}

/// Select › Same › Stroke Weight: an unpainted stroke weighs nothing, as
/// [`vectorcraft_doc::Appearance::stroke_width`] has it.
fn stroke_weight(n: &Node) -> f64 {
    let (paint, width) = stroke_of(n);
    if paint.is_none() { 0.0 } else { width }
}

/// Select by Color: the objects whose fill and stroke read as the colours given, compared as the
/// `#rrggbb` `document.inspect` reports, so a script can pick art by colour without an object id.
fn select_color(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.color";
    let hex = |key: &str| match crate::cmd::given(p, key) {
        None => Ok(None),
        Some(v) => color_value(v).map(|c| Some(c.to_hex())).ok_or_else(|| bad(C, format!("`{key}`: not a colour: {v}"))),
    };
    let (fill, stroke) = (hex("fill")?, hex("stroke")?);
    if fill.is_none() && stroke.is_none() {
        return Err(bad(C, "give `fill`, `stroke` or both"));
    }
    let reads_as = |paint: Paint, hex: Option<&str>| hex.is_none_or(|h| paint.color().is_some_and(|c| c.to_hex() == h));
    select_where(s, C, p, |_, n, parent| {
        paint_reported(n, parent) && reads_as(fill_of(n), fill.as_deref()) && reads_as(stroke_of(n).0, stroke.as_deref())
    })
}

/// The longest note, in bytes, that Select by Note searches for.
const MAX_NOTE_QUERY: usize = 1024;

/// Select by Note: the objects whose Attributes note holds `note` ([`note_matches`]). An object
/// whose note matches is selected without the objects inside it. With none found, the selection
/// stays as it was.
fn by_note(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.byNote";
    let query = text_param(p, "note", C)?.map(str::trim).unwrap_or_default();
    if query.is_empty() {
        return Err(bad(C, "the note is empty"));
    }
    if query.len() > MAX_NOTE_QUERY {
        return Err(bad(C, "the note is longer than 1,024 bytes"));
    }
    let case_sensitive = switch_or(p, "caseSensitive", false, C)?;
    let whole_word = switch_or(p, "wholeWord", false, C)?;
    let not_found = || bad(C, format!("no object that can be selected has a note matching “{query}”"));
    let st = s.doc()?;
    let locks = st.doc.locked_artboards();
    let mut ids = vec![];
    walk_selectable(&st.doc, st.isolation, |n| {
        let note = n.extras().attrs.as_deref().map_or("", |a| a.note.as_str());
        if note_matches(note, query, case_sensitive, whole_word) && is_selectable(&st.doc, st.isolation, &locks, n.id) {
            ids.push(n.id);
            return false;
        }
        true
    });
    // The selection leaves out guides under Lock Guides and hidden slices, whatever selects them.
    let mut found = st.selection.clone();
    found.set(ids.iter().copied());
    crate::deselect_hidden(&s.menu, &st.doc, &mut found);
    if found.objects.is_empty() {
        return Err(not_found());
    }
    select_and_remember(s, C, p, ids)?;
    selection_result(s)
}

/// Whether `note` holds `query`: anywhere, and in any letter case unless `case_sensitive`. With
/// `whole_word`, the match starts and ends on whole characters of `note`, and the characters of
/// `note` right before and right after it are not a letter, a digit or `_`.
///
/// Letter case is compared one character at a time ([`fold_case`]), so a final Σ still matches σ,
/// and each folded character keeps the byte offset of the character of `note` it comes from.
pub(crate) fn note_matches(note: &str, query: &str, case_sensitive: bool, whole_word: bool) -> bool {
    if note.is_empty() || query.is_empty() {
        return false;
    }
    let fold = |text: &str| -> Vec<(char, usize)> {
        let mut out = Vec::with_capacity(text.len());
        for (at, c) in text.char_indices() {
            if case_sensitive {
                out.push((c, at));
            } else {
                out.extend(fold_case(c).map(|f| (f, at)));
            }
        }
        out
    };
    let folded = fold(note);
    let query: Vec<char> = fold(query).into_iter().map(|(c, _)| c).collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    // Whether the match of `query` that starts at `folded[i]` counts.
    let accept = |i: usize| {
        if !whole_word {
            return true;
        }
        let (start, last) = (folded[i].1, folded[i + query.len() - 1].1);
        let starts_whole = i == 0 || folded[i - 1].1 != start;
        let ends_whole = folded.get(i + query.len()).is_none_or(|(_, at)| *at != last);
        if !starts_whole || !ends_whole {
            return false;
        }
        let end = last + note[last..].chars().next().map_or(0, char::len_utf8);
        !note[..start].chars().next_back().is_some_and(word) && !note[end..].chars().next().is_some_and(word)
    };
    // Knuth-Morris-Pratt, so a long note takes time in proportion to its length, and every place
    // the query occurs is tried, also places that overlap. `fail[k]` is the length of the longest
    // proper prefix of `query[..=k]` that is also its suffix.
    let mut fail = vec![0; query.len()];
    let mut k = 0;
    for i in 1..query.len() {
        while k > 0 && query[i] != query[k] {
            k = fail[k - 1];
        }
        if query[i] == query[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let mut k = 0;
    for (j, (c, _)) in folded.iter().enumerate() {
        while k > 0 && *c != query[k] {
            k = fail[k - 1];
        }
        if *c == query[k] {
            k += 1;
        }
        if k == query.len() {
            if accept(j + 1 - k) {
                return true;
            }
            k = fail[k - 1];
        }
    }
    false
}

/// `c` in lowercase for a comparison that ignores letter case, with the final sigma ς read as σ.
fn fold_case(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().map(|l| if l == 'ς' { 'σ' } else { l })
}

/// Whether `a` and `b` are the same name, apart from letter case ([`fold_case`]).
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.chars().flat_map(fold_case).eq(b.chars().flat_map(fold_case))
}

/// Does `document.inspect` report a fill and stroke for `n`, held by `parent`? A compound path's
/// are its own, though it holds its members, and its members report none.
fn paint_reported(n: &Node, parent: Option<&Node>) -> bool {
    let compound = |n: &Node| matches!(n.kind, NodeKind::Compound { .. });
    compound(n) || (!n.is_container() && !parent.is_some_and(compound))
}

/// The object Select > Same compares the others with, and whether isolation mode is inside a
/// compound path. The object is the first selected one that [`is_selectable`] accepts (none that is
/// hidden, locked, on a hidden, locked or template layer, or outside the isolated group).
fn same_reference<'a>(st: &'a DocState, cmd: &str) -> Result<(&'a Node, bool)> {
    let compound = |n: &Node| matches!(n.kind, NodeKind::Compound { .. });
    let members = st.isolation.and_then(|i| st.doc.ancestry(i)).is_some_and(|a| a.iter().any(|i| st.doc.node(*i).is_some_and(compound)));
    let first = first_selectable(st).ok_or_else(|| bad(cmd, "nothing selected"))?;
    Ok((first, members))
}

/// Select > Same: the objects `eq` matches with the first selectable object, among those
/// [`paint_reported`] accepts. A compound path matches as a whole. In isolation mode inside a
/// compound path, its member paths are matched instead.
fn same(s: &mut Session, cmd: &str, eq: impl Fn(&Node, &Node) -> bool) -> Result<Value> {
    same_in(s, cmd, false, eq)
}

/// Select > Same > Fill Color and Fill & Stroke: [`same`], kept to one side of a Live Paint group.
/// From a face or edge of a Live Paint group, only the faces and edges of that group match; from
/// any other object, no face or edge of a Live Paint group does
/// (<https://helpx.adobe.com/illustrator/desktop/paint-and-fill/learn-painting-basics/select-objects-with-same-fill-and-stroke.html>).
fn same_fill(s: &mut Session, cmd: &str, eq: impl Fn(&Node, &Node) -> bool) -> Result<Value> {
    same_in(s, cmd, true, eq)
}

fn same_in(s: &mut Session, cmd: &str, live_paint: bool, eq: impl Fn(&Node, &Node) -> bool) -> Result<Value> {
    let st = s.doc()?;
    let (refn, members) = same_reference(st, cmd)?;
    let refn = match st.doc.parent_of(refn.id).and_then(|p| st.doc.node(p)) {
        Some(p) if !members && matches!(p.kind, NodeKind::Compound { .. }) => p,
        _ => refn,
    };
    let group = live_paint_group(st.doc.parent_of(refn.id).and_then(|p| st.doc.node(p)));
    let refn = refn.clone();
    select_where(s, cmd, &json!({}), |_, n, parent| same_candidate(n, parent, live_paint, group, members) && eq(n, &refn))
}

/// Whether Select > Same compares `n`, held by `parent`, with its reference: with `live_paint`, only
/// when `n` is a face or edge of the Live Paint group `group` (or of none, for `None`); in
/// isolation mode inside a compound path (`members`), any object that is not a container;
/// otherwise one that [`paint_reported`] accepts.
fn same_candidate(n: &Node, parent: Option<&Node>, live_paint: bool, group: Option<NodeId>, members: bool) -> bool {
    (!live_paint || live_paint_group(parent) == group) && (if members { !n.is_container() } else { paint_reported(n, parent) })
}

/// The Live Paint group an object held by `parent` is a face or edge of.
fn live_paint_group(parent: Option<&Node>) -> Option<NodeId> {
    parent.filter(|p| is_live_paint(p)).map(|p| p.id)
}

/// Select the objects [`walk_selectable`] visits that `f` accepts (not looking inside accepted
/// ones); `f` is given each object with the node that holds it. Select > Reselect repeats `cmd`
/// with `p`.
pub(crate) fn select_where(s: &mut Session, cmd: &str, p: &Value, f: impl Fn(&Document, &Node, Option<&Node>) -> bool) -> Result<Value> {
    let st = s.doc()?;
    let ids = matching(&st.doc, st.isolation, |n, parent| f(&st.doc, n, parent));
    select_and_remember(s, cmd, p, ids)?;
    // The objects selected, after Lock Guides has left out guide paths.
    Ok(json!({ "count": s.doc()?.selection.objects.len() }))
}

/// Select the results of a repeatable command, remembering how it read its reference.
pub(super) fn select_and_remember(s: &mut Session, cmd: &str, p: &Value, ids: Vec<NodeId>) -> Result<()> {
    let st = s.doc()?;
    let sel = &st.selection;
    let refn = same_reference(st, cmd).ok().map(|(n, _)| n);
    let last = LastSelectionCommand {
        command: cmd.to_string(),
        params: selection_params(p),
        objects: sel.objects.clone(),
        target: sel.target,
        undone_target: None,
        type_paths: sel.is_type_paths(),
        reference: refn.map(|n| n.id),
        // Save the active row's index with the object whose stack it indexes and the whole stack.
        appearance_item: s
            .appearance_item()
            .and_then(|i| refn.and(indexed_rows(s)).filter(|(_, rows)| i < rows.len()).map(|(owner, rows)| (i, owner, rows.to_vec()))),
    };
    select_whole(s, ids)?;
    let st = s.doc_mut()?;
    if let Some(group) = &mut st.undo_group {
        group.undone_target = None;
        group.reselect_changed = true;
    }
    st.last_selection_cmd = Some(last);
    Ok(())
}

/// The stack the active Appearance row indexes ([`Session::appearance_item`]): the stack the panel
/// lists for the first subject, or that type path's own stack while type paths are selected, with
/// the object that holds it.
fn indexed_rows(s: &Session) -> Option<(NodeId, &[vectorcraft_doc::AppearanceItem])> {
    let type_paths = s.active()?.selection.is_type_paths();
    let n = s.first_appearance_subject()?;
    let rows = match &n.kind {
        NodeKind::Text(t) if type_paths => &t.type_path_paint.as_deref()?.items,
        _ if type_paths => return None,
        _ => &n.appearance.items,
    };
    Some((n.id, rows))
}

/// The objects [`walk_selectable`] visits that `f` accepts, in paint order, not looking inside
/// accepted ones. `f` is given each object with the node that holds it.
fn matching(d: &Document, iso: Option<NodeId>, f: impl Fn(&Node, Option<&Node>) -> bool) -> Vec<NodeId> {
    let mut ids = vec![];
    walk_selectable_in(d, iso, |n, parent| {
        if f(n, parent) {
            ids.push(n.id);
            return false;
        }
        true
    });
    ids
}

fn targeted_style_layer(st: &DocState) -> Option<&Node> {
    st.selection.target.and_then(|id| st.doc.node(id)).filter(|n| n.is_layer())
}

fn has_style_reference(s: &Session) -> std::result::Result<(), String> {
    if s.active().and_then(targeted_style_layer).is_some() { Ok(()) } else { has_selection(s) }
}

fn same_graphic_style(s: &mut Session, _: &Value) -> Result<Value> {
    let cmd = "select.same.graphicStyle";
    let st = s.doc()?;
    let (owner, own_links) = if let Some(layer) = targeted_style_layer(st) {
        if !(st.editable_in_isolation())(layer.id) {
            return Err(bad(cmd, "the targeted layer is unavailable"));
        }
        (layer, false)
    } else {
        let (refn, members) = same_reference(st, cmd)?;
        let owner = if members { refn } else { super::appearance::selected_appearance_owner(st, refn) };
        (owner, members)
    };
    let id = super::style::linked_style(&st.doc, owner).map(|g| g.id).ok_or_else(|| bad(cmd, "the selection has no graphic style"))?;
    let target = st.selection.target;
    select_where(s, cmd, &json!({}), |d, n, _| {
        let n = if own_links || target == Some(n.id) { n } else { d.appearance_owner(n) };
        n.extras().graphic_style == Some(id) && super::style::linked_style(d, n).is_some()
    })
}

/// An appearance attribute Select > Same > Appearance Attribute matches.
// An appearance item takes up to 328 bytes and an effect 64; one search holds a single attribute.
#[allow(clippy::large_enum_variant)]
enum Attribute {
    Item(vectorcraft_doc::AppearanceItem),
    Effect(vectorcraft_doc::Effect),
}

fn same_attribute(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "select.same.appearanceAttribute";
    let explicit = index_opt(p, "item", cmd)?;
    let item = explicit.or(s.appearance_item());
    let st = s.doc()?;
    let (refn, members) = same_reference(st, cmd)?;
    // A row, given or active, comes from the stack the Appearance panel lists, including a selected type path's own stack.
    // Inside an isolated compound path, a given row is the member's own.
    let own_stack = members && (explicit.is_some() || item.is_none());
    let listed = if own_stack { refn } else { s.appearance_subject(refn.id).unwrap_or(refn) };
    // For a targeted layer or object, the active row indexes the target's own stack, which the panel
    // lists, rather than its first selected object's.
    let row = match (explicit, item) {
        (None, Some(i)) if st.selection.target.is_some() => indexed_rows(s).and_then(|(_, rows)| rows.get(i)),
        _ => item.and_then(|i| match &listed.kind {
            NodeKind::Text(t) if st.selection.is_type_paths() => t.type_path_paint.as_deref()?.items.get(i),
            _ => listed.appearance.items.get(i),
        }),
    };
    let ap = if members { &refn.appearance } else { &listed.appearance };
    let attr = match (row, ap.effects.first()) {
        (Some(it), _) => Attribute::Item(it.clone()),
        (None, Some(e)) => Attribute::Effect(e.clone()),
        (None, None) => {
            Attribute::Item(ap.items.iter().rev().find(|i| i.is_fill()).cloned().ok_or_else(|| bad(cmd, "the object has no fill, stroke or effect"))?)
        }
    };
    let own_stack = own_stack || st.selection.is_type_paths() || (members && row.is_none());
    let target = st.selection.target;
    select_where(s, cmd, p, |d, n, _| {
        let n = if own_stack || target == Some(n.id) { n } else { d.appearance_owner(n) };
        match &attr {
            Attribute::Item(it) => n.appearance.items.contains(it),
            Attribute::Effect(e) => n.appearance.effects.iter().any(|x| x.same_settings(e)),
        }
    })
}

fn same_layers(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    // The layers or sublayers the selected objects are on (art in their sublayers too). A selected
    // object that `is_selectable` does not accept adds no layer.
    let locks = st.doc.locked_artboards();
    let layers: BTreeSet<NodeId> = st
        .selection
        .objects
        .iter()
        .filter(|id| is_selectable(&st.doc, st.isolation, &locks, **id))
        .filter_map(|id| st.doc.layer_containing(*id))
        .collect();
    let mut on = BTreeSet::new();
    for l in layers.iter().filter_map(|l| st.doc.node(*l)) {
        l.walk(&mut |n| {
            on.insert(n.id);
        });
    }
    // The objects Select All takes there (in isolation mode, those in the isolated group or layer).
    let ids: Vec<NodeId> = selectable(&st.doc, st.isolation).into_iter().filter(|id| on.contains(id)).collect();
    select_whole(s, ids)?;
    ok()
}

fn by_kind(s: &mut Session, f: fn(&Node) -> bool) -> Result<Value> {
    let st = s.doc()?;
    let mut ids = vec![];
    walk_selectable(&st.doc, st.isolation, |n| {
        if f(n) {
            ids.push(n.id);
        }
        true
    });
    select_whole(s, ids)?;
    // The objects selected, after Lock Guides has left out guide paths.
    Ok(json!({ "count": s.doc()?.selection.objects.len() }))
}

/// Select › Object › Hairline Slivers: the objects Clean Up's Hairline Slivers removes
/// ([`hairline_slivers`]), inside the isolated group while one is isolated.
fn select_hairline_slivers(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "select.object.hairlineSlivers";
    let width = sliver_width(p, "width", C)?;
    let st = s.doc()?;
    let (d, iso) = (&st.doc, st.isolation);
    let locks = d.locked_artboards();
    let found = hairline_slivers(d, width, &|id| is_selectable(d, iso, &locks, id));
    let warning = unmeasured_warning(found.unmeasured.len());
    select_whole(s, found.ids)?;
    let count = s.doc()?.selection.objects.len();
    Ok(match warning {
        Some(w) => json!({ "count": count, "warning": w }),
        None => json!({ "count": count }),
    })
}

/// Select › Object › Not Aligned to Pixel Grid: the objects that can take the pixel-aligned
/// property ([`can_align`]) and do not have it. A compound path counts as one object, so the walk
/// does not look at the paths inside it.
fn not_pixel_aligned(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let mut ids = vec![];
    walk_selectable(&st.doc, st.isolation, |n| {
        if can_align(n) && !n.extras().pixel_aligned {
            ids.push(n.id);
        }
        !matches!(n.kind, NodeKind::Compound { .. })
    });
    select_whole(s, ids)?;
    Ok(json!({ "count": s.doc()?.selection.objects.len() }))
}

#[cfg(test)]
mod same_tests;

#[cfg(test)]
mod step_tests;

#[cfg(test)]
mod tests;

/// Cached selection commands run live when reselected. Preserve values, but leave out the nulls
/// their readers omitted during replay, in both the general selector and Select by Note.
fn selection_params(p: &Value) -> Value {
    p.as_object().map_or_else(
        || p.clone(),
        |params| {
            Value::Object(params.iter().filter(|(key, _)| super::given(p, key).is_some()).map(|(key, value)| (key.clone(), value.clone())).collect())
        },
    )
}
