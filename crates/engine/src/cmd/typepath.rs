//! The type paths of area type and type on a path, selected with Direct Selection or Group
//! Selection (`select.typePath`, [`vectorcraft_doc::Selection::type_paths`]): the fill and stroke
//! commands paint them ([`vectorcraft_doc::TextObject::type_path_paint`]) instead of the characters.
//! <https://help.adobe.com/archive/en_US/illustrator/cs3/illustrator_cs3_help.pdf#page=312>

use craft_geom::Rect;
use serde_json::Value;
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

use super::{EngineError, Result, Session};

/// The type objects whose type paths a fill or stroke command with params `p` paints: the selected
/// type paths, when only type paths are selected and `p` names no non-null `ids` or `id`. Empty otherwise,
/// and then the command paints what it paints without them. Null targets occur in saved steps;
/// new commands refuse them. An `item` stands for a fill or stroke of the type path's own ([`item`]).
/// With `typePaths: true` the type paths are those of the type `p` names ([`named_targets`]).
pub(crate) fn targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    if names_type_paths(p)? {
        return named_targets(s, p);
    }
    let named = ["ids", "id"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    let Some(st) = s.active() else { return Ok(vec![]) };
    if named || !st.selection.is_type_paths() {
        return Ok(vec![]);
    }
    Ok(st.selection.objects.iter().copied().filter(|id| st.doc.node(*id).is_some_and(|n| outline_of(n).is_some())).collect())
}

/// The param that aims a fill or stroke command at the type paths of the type in `ids` or `id`.
const TYPE_PATHS: &str = "typePaths";

/// Whether `p` aims its command at the type paths of the type it names, whatever is selected.
pub(crate) fn names_type_paths(p: &Value) -> Result<bool> {
    super::switch_or(p, TYPE_PATHS, false, TYPE_PATHS)
}

/// The type objects in `p`'s `ids` or `id`, each area type or type on a path outside perspective that
/// can be edited: one that is hidden or locked, or on a locked artboard, is refused. `target` makes no
/// difference to them, but a value it does not take is refused.
pub(crate) fn named_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    super::appearance::targets_contents(p)?;
    let mut ids = super::given_objects(s, p, TYPE_PATHS)?.filter(|ids| !ids.is_empty()).ok_or_else(|| super::bad(TYPE_PATHS, "needs ids or id"))?;
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    let d = &s.doc()?.doc;
    if let Some(id) = ids.iter().find(|id| !d.node(**id).is_some_and(super::select::has_selectable_type_path)) {
        return Err(super::bad(TYPE_PATHS, format!("object {} is not area type or type on a path outside perspective", id.0)));
    }
    let editable = d.editable();
    if let Some(id) = ids.iter().find(|id| !editable(**id)) {
        return Err(super::bad(TYPE_PATHS, format!("object {} is hidden or locked, or on a locked artboard", id.0)));
    }
    Ok(ids)
}

/// Resolve a recorded frame edit against a normal selection, using only the saved target marker.
pub(crate) fn recorded_targets(s: &Session, p: &Value, cmd: &str) -> Result<Option<Vec<NodeId>>> {
    if !s.replaying() || p.get("recordedTypePath") != Some(&Value::Bool(true)) {
        return Ok(None);
    }
    let invalid = || super::bad(cmd, "a recorded frame edit needs one or more editable text frames selected");
    if ["ids", "id"].iter().any(|k| p.get(*k).is_some_and(|value| !value.is_null()))
        || super::switch_or(p, "defaultsOnly", false, cmd)?
        || s.proxy_text_selection().is_some()
    {
        return Err(invalid());
    }
    let ids = replayable_frames(s).ok_or_else(invalid)?;
    // The gradient commands leave out the art of graph designs, as `gradient_targets` does live.
    let gradient = matches!(cmd, "paint.setGradientGeom" | "paint.editGradient") || cmd.starts_with("paint.freeform.");
    let kept = |id: &NodeId| !gradient || s.active().is_some_and(|st| !st.doc.is_graph_design_art(*id));
    if p.get("recordedSingleTypePath") == Some(&Value::Bool(true)) && ids.len() != 1 {
        return Err(super::bad(cmd, "the saved point edit needs exactly one text frame selected"));
    }
    if let Some(at) = p.get("recordedTypePathAt") {
        let id = at.as_u64().and_then(|at| usize::try_from(at).ok()).and_then(|at| ids.get(at)).copied().filter(kept);
        let id = id.ok_or_else(|| super::bad(cmd, "the saved point edit needs an editable text frame at the same place in the selection"))?;
        return Ok(Some(vec![id]));
    }
    let ids: Vec<NodeId> = ids.iter().copied().filter(kept).collect();
    if ids.is_empty() { Err(invalid()) } else { Ok(Some(ids)) }
}

/// The selected objects when a recorded frame edit can address them: one or more objects, each
/// with a selectable type path.
pub(crate) fn replayable_frames(s: &Session) -> Option<&[NodeId]> {
    let st = s.active()?;
    let ids = st.selection.objects.as_slice();
    let frame = |id: &NodeId| st.doc.node(*id).is_some_and(super::select::has_selectable_type_path);
    (!ids.is_empty() && ids.iter().all(frame)).then_some(ids)
}

/// Keep the frame target and the resolved row in the saved step independently of UI selection. With
/// `aligned` and no `item`, the row was resolved by its literal index in every frame, and the step
/// says so. A step that names its type paths by id keeps those ids and is saved as it is.
pub(crate) fn note_frame_edit(s: &mut Session, p: &Value, row: Option<usize>, stroke: Option<bool>) {
    if replayable_frames(s).is_none() || names_type_paths(p).unwrap_or(false) {
        return;
    }
    s.note_journal("recordedTypePath", Value::Bool(true));
    if p.get("item").is_none() {
        s.note_journal("item", row.map_or(Value::Null, |index| serde_json::json!(index)));
        if p.get("aligned") == Some(&Value::Bool(true)) {
            s.note_journal("recordedLiteralTypePathRow", Value::Bool(true));
        }
    }
    if let Some(stroke) = stroke {
        s.note_journal("stroke", Value::Bool(stroke));
    }
}

/// The params that [`note_frame_edit`] and `paint.editGradient` add to a saved step, without which its paint goes to the
/// selected type instead of its type paths.
const FRAME_MARKS: [&str; 3] = ["typePath", "recordedTypePath", "recordedLiteralTypePathRow"];

/// The row of a saved frame edit in a step of `library.use`, whose `item` names the library item.
const ROW_BESIDE_ITEM: &str = "recordedTypePathRow";

/// Whether `p` are the params of a saved step that edits the type paths of the selected text frames.
pub(crate) fn plays_frame_edit(s: &Session, p: &Value) -> bool {
    s.replaying() && ["typePath", "recordedTypePath"].iter().any(|key| p.get(*key) == Some(&Value::Bool(true)))
}

/// `q`, the params of a paint command that the command with params `p` runs, with the type paths and the row that `p`
/// gives when it is a saved frame edit ([`plays_frame_edit`]).
pub(crate) fn with_recorded_frames(s: &Session, p: &Value, mut q: Value) -> Value {
    if plays_frame_edit(s, p)
        && let Some(params) = q.as_object_mut()
    {
        for key in FRAME_MARKS {
            params.extend(p.get(key).map(|mark| (key.to_string(), mark.clone())));
        }
        let row = p.get(ROW_BESIDE_ITEM).or_else(|| p.get("item").filter(|item| !item.is_string()));
        params.extend(row.map(|row| ("item".to_string(), row.clone())));
    }
    q
}

/// Keep in the running command's saved step the type paths and the row that a paint command it ran noted in its own
/// params, `noted`. Returns whether that command edited type paths.
pub(crate) fn note_recorded_frames(s: &mut Session, noted: &Value) -> bool {
    let mut edited = false;
    for key in FRAME_MARKS {
        if let Some(mark) = noted.get(key) {
            s.note_journal(key, mark.clone());
            edited = true;
        }
    }
    if edited && let Some(row) = noted.get("item") {
        s.note_journal("item", row.clone());
    }
    edited
}

/// Whether the running command's saved step has type paths noted as its targets.
pub(crate) fn noted_frames(s: &Session) -> bool {
    s.keeps_notes() && FRAME_MARKS.iter().any(|key| s.journal_note.contains_key(*key))
}

/// Checks the selection and the row of a saved frame edit `p` of fills (`fill`) or strokes by `cmd`, for a command that
/// changes the document before it paints. Anything else passes.
pub(crate) fn check_recorded_frames(s: &Session, p: &Value, fill: bool, cmd: &str) -> Result<()> {
    if let Some(ids) = recorded_targets(s, p, cmd)? {
        item(s, p, &ids, fill, cmd)?;
    }
    Ok(())
}

/// The row (None: the topmost) that the `paint.editGradient` params `p` of a command `cmd` edit in the selected type
/// paths when art of a graph design is selected with them. `paint.editGradient` leaves that art out and marks no frames
/// in its step, so `cmd` marks them in its own ([`note_frame_edit`]). None for any other edit.
pub(crate) fn row_beside_design_art(s: &Session, p: &Value, stroke: bool, cmd: &str) -> Result<Option<Option<usize>>> {
    if plays_frame_edit(s, p) || super::paint::for_tool(s, p, stroke) || s.proxy_text_selection().is_some() {
        return Ok(None);
    }
    let ids = gradient_targets(s, p)?;
    let Some(first) = ids.first() else { return Ok(None) };
    if replayable_frames(s).is_none_or(|frames| frames.len() == ids.len()) {
        return Ok(None);
    }
    Ok(Some(row_items(s, p, &ids, !stroke, cmd)?.get(first).copied().flatten()))
}

/// Move the row that the running command noted as `item` to a param of its own, for a command whose `item` names
/// something else.
pub(crate) fn note_row_beside_item(s: &mut Session) {
    if s.keeps_notes()
        && let Some(row) = s.journal_note.get("item").filter(|row| row.is_u64()).cloned()
    {
        s.journal_note.remove("item");
        s.note_journal(ROW_BESIDE_ITEM, row);
    }
}

/// The type paths whose gradients can be edited. Graph designs regenerate their own artwork.
pub(crate) fn gradient_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let mut ids = targets(s, p)?;
    if let Some(st) = s.active() {
        ids.retain(|id| !st.doc.is_graph_design_art(*id));
    }
    Ok(ids)
}

/// The stored fills and strokes of `n`'s type path, in paint order (none for anything but type),
/// read without building the type path's geometry.
pub(crate) fn stored_items(n: &Node) -> &[vectorcraft_doc::AppearanceItem] {
    match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref().map_or(&[], |ap| ap.items.as_slice()),
        _ => &[],
    }
}

/// The fill (`fill`) or stroke of the type paths that `p`'s `item` names, as the Appearance panel
/// lists them for a selected type path (paint order, from 0). Without `item`, the active row applies
/// when it has the edited kind in every target; otherwise, and with null, the topmost one applies.
/// The active row is a row of the first selected type path, so it does not apply when that path is
/// generated graph art left out of `ids` ([`gradient_targets`]). An explicit index that is not a number, or that names no fill (or stroke) of
/// every one of `ids`, is an error of command `cmd`.
pub(crate) fn item(s: &Session, p: &Value, ids: &[NodeId], fill: bool, cmd: &str) -> Result<Option<usize>> {
    let index = match p.get("item") {
        // The journal keeps no null, so a recorded frame edit without a row edited the topmost one.
        None if s.replaying() && p.get("recordedTypePath") == Some(&Value::Bool(true)) => return Ok(None),
        // The active row is a row of the selection, which type paths named by id need not be in.
        None if names_type_paths(p)? => return Ok(None),
        None => {
            let active = s.appearance_item().filter(|index| {
                s.active().is_some_and(|st| {
                    st.selection.subjects().first().is_none_or(|first| ids.contains(first) || !st.doc.is_graph_design_art(*first))
                        && ids.iter().all(|id| st.doc.node(*id).is_some_and(|n| stored_items(n).get(*index).is_some_and(|it| it.is_fill() == fill)))
                })
            });
            return Ok(active);
        }
        Some(Value::Null) => return Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| super::bad(cmd, "`item` must be an appearance item index (paint order) or null"))?,
    };
    let d = &s.doc()?.doc;
    let kind = if fill { "fill" } else { "stroke" };
    for id in ids {
        let held = d.node(*id).is_some_and(|n| outline_of(n).is_some() && stored_items(n).get(index).is_some_and(|it| it.is_fill() == fill));
        if !held {
            return Err(super::bad(cmd, format!("the type path of object {} has no {kind} at item {index}", id.0)));
        }
    }
    Ok(Some(index))
}

/// Resolve paint rows independently for aligned edits, preserving literal validation otherwise.
pub(crate) fn row_items(s: &Session, p: &Value, ids: &[NodeId], fill: bool, cmd: &str) -> Result<std::collections::HashMap<NodeId, Option<usize>>> {
    if super::switch_or(p, "aligned", false, cmd)?
        && !(s.replaying() && p.get("recordedLiteralTypePathRow") == Some(&Value::Bool(true)))
        && let Some(index) = p.get("item").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok())
    {
        item(s, p, ids.get(..1).unwrap_or(ids), fill, cmd)?;
        return Ok(rows(s, ids, index, cmd)?.into_iter().map(|(id, index)| (id, Some(index))).collect());
    }
    let index = item(s, p, ids, fill, cmd)?;
    Ok(ids.iter().map(|id| (*id, index)).collect())
}

/// Match `index` in the first listed type path to the row of the same kind and rank in each
/// target's paint order. Targets without that row are omitted; a missing first row is an error
/// of command `cmd`.
pub(crate) fn rows(s: &Session, ids: &[NodeId], index: usize, cmd: &str) -> Result<std::collections::HashMap<NodeId, usize>> {
    let d = &s.doc()?.doc;
    let first = ids.first().and_then(|id| d.node(*id)).and_then(shape_of);
    let ap = first.as_ref().map(|n| &n.appearance);
    let fill = ap
        .and_then(|ap| ap.items.get(index))
        .map(|it| it.is_fill())
        .ok_or_else(|| super::bad(cmd, format!("the first selected type path has no fill or stroke at index {index}")))?;
    let rank = ap.map_or(0, |ap| ap.items[..index].iter().filter(|it| it.is_fill() == fill).count());
    Ok(ids
        .iter()
        .filter_map(|id| {
            let n = shape_of(d.node(*id)?)?;
            let index = n.appearance.items.iter().enumerate().filter(|(_, it)| it.is_fill() == fill).nth(rank)?.0;
            Some((*id, index))
        })
        .collect())
}

/// The type path of type `n` in document space, `None` for point type and anything else.
fn outline_of(n: &Node) -> Option<craft_geom::PathData> {
    match &n.kind {
        NodeKind::Text(t) => t.type_path_outline(),
        _ => None,
    }
}

/// The type path of type `n` as the path object whose fill and stroke the proxies show: its frame
/// or path with its own fills and strokes (none when it has none), with `n`'s id. `None` for point
/// type and anything else.
pub(crate) fn shape_of(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let outline = t.type_path_outline()?;
    Some(Node::path(n.id, outline, t.type_path_paint.as_deref().cloned().unwrap_or_default()))
}

/// Run `f` on the fills and strokes of the type path of each of `ids`, with the type's id and the
/// bounds of its type path (document space), in one undo step labeled `label`. A fill or stroke
/// without paint stays, with its options, as on a path; a type path left with no rows or stack
/// effects stores none. Replies how many type paths changed; when none did, no undo step is recorded.
pub(crate) fn edit(s: &mut Session, ids: &[NodeId], label: &str, mut f: impl FnMut(&mut Appearance, NodeId, Rect) -> Result<()>) -> Result<usize> {
    // A recorded frame edit can run with the outer text object selected. Inserting a
    // frame fill displaces only rows in the frame's own Appearance stack.
    let before = s.active().filter(|st| st.selection.is_type_paths()).and_then(|st| {
        let index = s.appearance_item()?;
        let id = *st.selection.objects.first()?;
        let n = st.doc.node(id)?;
        Some((id, index, stored_items(n).iter().filter(|it| it.is_fill()).count()))
    });
    let changed = super::overprint::edit_counted(s, label, |d| {
        let mut changed = 0;
        for id in ids {
            let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            let NodeKind::Text(t) = &mut n.kind else { continue };
            let Some(bounds) = t.type_path_outline().and_then(|p| p.bounds()) else { continue };
            let mut ap = t.type_path_paint.as_deref().cloned().unwrap_or_default();
            f(&mut ap, *id, bounds)?;
            let new = (!ap.items.is_empty() || !ap.effects.is_empty()).then(|| Box::new(ap));
            if new != t.type_path_paint {
                t.type_path_paint = new;
                changed += 1;
            }
        }
        Ok(changed)
    })?;
    if let Some((id, index, 0)) = before
        && ids.contains(&id)
        && s.active().and_then(|st| st.doc.node(id)).is_some_and(|n| stored_items(n).iter().any(|it| it.is_fill()))
    {
        rows_changed(s);
        let before = s.active_appearance_item.clone();
        s.reactivate_appearance_item(index + 1);
        s.remember_preview_appearance_remap(before);
    }
    Ok(changed)
}

/// The paint the proxies remember after an edit of the type paths of `ids`: the first one's fill
/// (or stroke, `stroke`) at the resolved `index`, or the topmost one when it is `None`.
pub(crate) fn first_paint(s: &Session, ids: &[NodeId], stroke: bool, index: Option<usize>) -> Option<Paint> {
    let d = &s.doc().ok()?.doc;
    let n = shape_of(d.node(*ids.first()?)?)?;
    Some(super::paint::proxy_paint(&n, stroke, index))
}

/// Record a frame-row remap in the history entry that owns the paint edit.
pub(crate) fn rows_changed(s: &mut Session) {
    if let Some(st) = s.active_mut() {
        if let Some(it) = st.interaction.as_mut() {
            it.appearance_rows_changed = true;
        } else if let Some(e) = st.history.undo.last_mut() {
            e.appearance_item_changed = true;
            e.appearance_item_remaps = e.appearance_item_remaps.saturating_add(1);
        }
    }
}
