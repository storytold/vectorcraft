//! Object → Slice, View → Hide/Lock Slices and Select → Object → Slices.
//!
//! The model is in [`vectorcraft_doc::slices`]: user slices live in [`Document::slices`], object
//! slices are objects with slice options, auto slices are laid out around them. The Object → Slice
//! commands act on the selected slices: those the Slice Selection tool (or `object.slice.select`)
//! selected and the selected objects that are object slices, or the layer the Layers panel targets
//! when it is an object slice. Commands that take slice ids take user slice ids and the ids of
//! objects with an object slice.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::slices::valid_rect;
use vectorcraft_doc::{Appearance, CellAlign, CellVAlign, Document, Node, NodeKind, Slice, SliceKind, SliceOptions};

use super::{
    CommandSpec, EngineError, NodeId, Result, Session, bad, cmd, f64_req, has_doc, has_selection, ids_param, index, number_or, object_param,
    switch_or, targets,
};
use crate::DocState;

/// The most slices one Divide Slices makes.
const MAX_PIECES: usize = 1000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.slice.make",
            "Make",
            ["Object", "Slice"],
            None,
            "{ids?} make each selected object (or ids, which can name layers) an object slice: its slice follows the object's bounds; without ids, a targeted layer (layer.target) is sliced itself, not each object in it. An id inside another listed layer or object is left out, also when the outer one is sliced already. A layer's slice follows the art the layer and its sublayers show (not hidden objects, guides or template sublayers), and a layer that is hidden, a template or shows no art has no slice area. A group of just a sliced object and its crop marks, as effect.expandAppearance makes, stands for that object's slice and gets no second one → {ids: the new object slices}",
            can_make,
            make
        ),
        cmd!(
            "object.slice.release",
            "Release",
            ["Object", "Slice"],
            None,
            "{} release the selected slices: an object slice leaves its object as it was, a user slice becomes an unpainted rectangle; the objects end up selected, for an object in a group with its crop marks that group (in isolation mode the outermost such group inside the isolated object, or else the object), for a layer its visible, unlocked art (a visible, unlocked layer released alone is targeted); hidden and locked objects are not selected; in isolation mode a layer that is not inside the isolated layer is not targeted, and neither art outside the isolated object nor an isolated group itself is selected → {ids}",
            slices_targeted,
            release
        ),
        cmd!(
            "object.slice.fromGuides",
            "Create from Guides",
            ["Object", "Slice"],
            None,
            "{} replace the user slices with the grid the ruler guides cut the artboards into (two vertical and two horizontal guides give 9) → {ids}",
            has_doc,
            from_guides
        ),
        cmd!(
            "object.slice.fromSelection",
            "Create from Selection",
            ["Object", "Slice"],
            None,
            "{ids?|id?} a user slice over the visual bounds of the selected objects (or ids), selected → {id}",
            has_selection,
            from_selection
        ),
        cmd!(
            "object.slice.duplicate",
            "Duplicate Slice",
            ["Object", "Slice"],
            None,
            "{dx?: pt (default 10), dy?: pt (default 10)} copy the selected slices as user slices with their options, offset by dx, dy; the copies are selected → {ids}",
            slices_targeted,
            duplicate
        ),
        cmd!(
            "object.slice.combine",
            "Combine Slices",
            ["Object", "Slice"],
            None,
            "{} replace the two or more selected slices with one user slice over their bounds (the first one's options; object slices are released; a slice without an area is left as it is and does not count) → {id}",
            slices_targeted,
            combine
        ),
        cmd!(
            "object.slice.divide",
            "Divide Slices…",
            ["Object", "Slice"],
            None,
            "{rows?: slices down, rowHeight?: pt per slice, columns?: slices across, columnWidth?: pt per slice} cut each selected slice into a grid of user slices (evenly by count, or by size with a smaller last one; an object slice is released); the pieces are selected → {ids}",
            slices_targeted,
            divide
        ),
        cmd!(
            "object.slice.deleteAll",
            "Delete All",
            ["Object", "Slice"],
            None,
            "{} delete every user slice and release every object slice → {count}",
            doc_has_slices,
            delete_all
        ),
        cmd!(
            "object.slice.options",
            "Slice Options…",
            ["Object", "Slice"],
            None,
            "{kind?: \"image\"|\"noImage\"|\"htmlText\" (object slices of type only), name?, url?, target?, message?, alt?: (image), text?: cell text; HTML allowed (noImage), background?: \"\"|\"matte\"|\"#rrggbb\" (#rrggbbaa and #rgba are refused), hAlign?: \"default\"|\"left\"|\"center\"|\"right\", vAlign?: \"default\"|\"top\"|\"middle\"|\"baseline\"|\"bottom\"} set the selected slices' options as one undo step; no options: read them → the first slice's {kind, name, url, target, message, alt, text, background, hAlign, vAlign, htmlText: whether HTML Text applies}",
            slices_targeted,
            options
        ),
        cmd!(
            "object.slice.clipToArtboard",
            "Clip to Artboard",
            ["Object", "Slice"],
            None,
            "{on?: bool} toggle (or set) Clip to Artboard: on, slices are clipped to the artboards and auto slices fill them; off, auto slices cover the slices and what the art draws, brush art and effects included (template layers do not count) → {on}",
            has_doc,
            clip_to_artboard
        ),
        cmd!(
            query "view.slices.hide",
            "Hide Slices",
            ["View"],
            None,
            "{hidden?: bool} toggle (or set) whether the canvas hides the slices (session view state); hiding deselects the slices in every open document, and showing them again leaves them deselected and does not restore the selection that was cleared; while they are hidden no command selects one (an object that is an object slice can still be selected as art) → {hidden}",
            has_doc,
            hide
        ),
        cmd!(
            query "view.slices.lock",
            "Lock Slices",
            ["View"],
            None,
            "{locked?: bool} toggle (or set) the slice lock: locked slices can't be selected or edited with the Slice Selection tool; locking deselects the slices in every open document, and unlocking leaves them deselected and does not restore the selection that was cleared; while it is on no command selects one (an object that is an object slice can still be selected as art) → {locked}",
            has_doc,
            lock
        ),
        cmd!(
            query "slice.list",
            "List Slices",
            [],
            None,
            "{} the Save for Web slice layout, excluding temporary opacity-mask and symbol editing layers, numbered left to right and top to bottom → {slices: [{number, id (null for auto slices), source: \"user\"|\"object\"|\"auto\", name, x, y, width, height, options, selected (selected with the Slice Selection tool or a slice command, or an object slice whose object is selected)}], clipToArtboard, hidden, locked}",
            has_doc,
            list
        ),
        cmd!("select.object.slices", "Slices", ["Select", "Object"], None, "{} select every user and object slice → {count}", has_doc, select_all),
        cmd!(
            "object.slice.create",
            "Create Slice",
            [],
            None,
            "{x, y, width, height} a user slice over that rectangle, selected (the Slice tool's drag) → {id}",
            has_doc,
            create
        ),
        cmd!(
            "object.slice.setRect",
            "Set Slice Rectangle",
            [],
            None,
            "{id: user slice, x, y, width, height} move or resize a user slice (an object slice follows its object) → {id}",
            has_doc,
            set_rect
        ),
        cmd!(
            "object.slice.move",
            "Move Slices",
            [],
            None,
            "{slices?: [id…] (default: the selected slices; the group of a sliced object and its crop marks stands for its slice), dx, dy} move the slices: user slices move, object slices move their objects, with the crop marks around them, and a layer's slice moves the layer's visible, unlocked art, without the paths made into guides while Lock Guides is on (one in a group moves with its group); an object slice inside another one's object moves once, with that object → {ids}",
            has_doc,
            move_slices
        ),
        cmd!(
            "object.slice.delete",
            "Delete Slices",
            [],
            None,
            "{slices?: [id…] (default: the selected slices; the group of a sliced object and its crop marks stands for its slice)} delete the user slices and release the object slices (their objects stay) → {count}",
            has_doc,
            delete
        ),
        cmd!(
            "object.slice.select",
            "Select Slices",
            [],
            None,
            "{slices?: [id…] (user slice ids, or ids of objects with an object slice or of the groups of such objects and their crop marks; none: deselect the slices), toggle?: bool (Shift: add the unselected ones, drop the selected ones)} select slices as the Slice Selection tool does; the objects are deselected → {selected: [id…]}",
            has_doc,
            select
        ),
    ]
}

impl DocState {
    /// The selected slice IDs in this document, including selected objects with slices.
    pub fn selected_slice_ids(&self) -> Vec<NodeId> {
        selected_slices(&self.doc, &self.selection)
    }
}

impl Session {
    /// The selected slice IDs in the active document.
    pub fn selected_slice_ids(&self) -> Vec<NodeId> {
        self.active().map_or_else(Vec::new, DocState::selected_slice_ids)
    }
    /// The layer the Layers panel targets when it is an object slice: its slice is then the only
    /// selected one ([`Session::selected_slice_ids`]).
    pub fn targeted_layer_slice(&self) -> Option<NodeId> {
        self.active().and_then(|st| targeted_layer_slice(&st.doc, &st.selection))
    }

    /// View → Hide Slices.
    pub fn slices_hidden(&self) -> bool {
        self.menu.slices_hidden
    }
    /// View → Lock Slices.
    pub fn slices_locked(&self) -> bool {
        self.menu.slices_locked
    }
}

// ---------- targets and params ----------

/// The slices a command acts on: `slices` (ids that must all stand for slices,
/// [`Document::slice_named`]), else the selected ones.
fn slice_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    match ids_param(p, "slices", cmd)? {
        Some(ids) => {
            let named = ids.into_iter().map(|id| st.doc.slice_named(id).ok_or_else(|| bad(cmd, format!("{id} is not a slice"))));
            Ok(dedup(named.collect::<Result<_>>()?))
        }
        None => Ok(selected_slices(&st.doc, &st.selection)),
    }
}

/// The selected slices ([`selected_slices`]) of the active document.
fn selected(s: &Session) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    Ok(selected_slices(&st.doc, &st.selection))
}

/// The layer the Layers panel targets ([`vectorcraft_doc::Selection::target`]), when a layer is.
fn target_layer(d: &Document, sel: &vectorcraft_doc::Selection) -> Option<NodeId> {
    sel.target.filter(|id| d.node(*id).is_some_and(Node::is_layer))
}

/// Object › Slice › Make needs a targeted layer, which can hold no selected object, or a selection.
fn can_make(s: &Session) -> std::result::Result<(), String> {
    let targeted = s.active().is_some_and(|st| target_layer(&st.doc, &st.selection).is_some());
    if targeted { Ok(()) } else { has_selection(s) }
}

/// The targeted layer when it is an object slice: the Object → Slice commands act on its slice alone.
fn targeted_layer_slice(d: &Document, sel: &vectorcraft_doc::Selection) -> Option<NodeId> {
    target_layer(d, sel).filter(|id| d.is_slice(*id))
}

/// The selected slices: those the Slice Selection tool selected and the object slices that the selected
/// objects stand for ([`Node::sliced`]). A targeted layer that is an object slice stands for the art its
/// target selects.
pub(crate) fn selected_slices(d: &Document, sel: &vectorcraft_doc::Selection) -> Vec<NodeId> {
    if let Some(layer) = targeted_layer_slice(d, sel) {
        return vec![layer];
    }
    let objects = sel.objects.iter().filter_map(|id| Some(d.node(*id)?.sliced()?.id));
    dedup(sel.slices.iter().copied().chain(objects).collect())
}

fn dedup(mut ids: Vec<NodeId>) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    ids
}

fn slices_targeted(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if selected_slices(&st.doc, &st.selection).is_empty() { Err("no slice selected".into()) } else { Ok(()) }
}

fn doc_has_slices(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.doc.slices.is_empty() && object_slice_ids(&st.doc).is_empty() { Err("the document has no slices".into()) } else { Ok(()) }
}

/// Every object with slice options, hidden ones included.
fn object_slice_ids(d: &Document) -> Vec<NodeId> {
    let mut ids = vec![];
    d.walk(|n| {
        if n.extras().slice.is_some() {
            ids.push(n.id);
        }
    });
    ids
}

/// A rectangle a slice can have: a size, and coordinates on the canvas ([`crate::coord_limit`]).
pub(crate) fn slice_rect_ok(r: Rect) -> bool {
    let limit = crate::coord_limit();
    valid_rect(r) && [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.abs() <= limit)
}

/// A new user slice over `rect` with `options`.
pub(crate) fn add_slice(d: &mut Document, rect: Rect, options: SliceOptions) -> NodeId {
    let id = d.alloc_id();
    d.slices.push(Slice { id, rect, options });
    id
}

/// Remove slice `id`: a user slice goes, an object slice's object loses its slice options.
pub(crate) fn remove_slice(d: &mut Document, id: NodeId) {
    let before = d.slices.len();
    d.slices.retain(|s| s.id != id);
    if d.slices.len() == before
        && let Some(n) = d.node_mut(id)
    {
        n.extras_mut().slice = None;
    }
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!(ids.iter().map(|i| i.0).collect::<Vec<_>>())
}

/// Slice options as the commands give them back (every field).
pub(crate) fn options_json(o: &SliceOptions) -> Value {
    json!({
        "kind": o.kind.key(), "name": o.name, "url": o.url, "target": o.target, "message": o.message, "alt": o.alt,
        "text": o.text, "background": o.background, "hAlign": o.h_align.key(), "vAlign": o.v_align.key(),
    })
}

// ---------- Object → Slice ----------

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = match ids_param(p, "ids", "object.slice.make")? {
        Some(ids) => super::edit::outermost_once(&s.doc()?.doc, ids),
        None => {
            let st = s.doc()?;
            match target_layer(&st.doc, &st.selection) {
                Some(layer) => vec![layer],
                // The selection's roots leave out the layers selected as objects (`select.set`).
                None => {
                    let mut ids = super::edit::selected_roots(s)?;
                    ids.extend(st.selection.objects.iter().filter(|id| st.doc.node(**id).is_some_and(Node::is_layer)));
                    super::edit::outermost_once(&st.doc, ids)
                }
            }
        }
    };
    let d = &s.doc()?.doc;
    let made: Vec<NodeId> = ids.into_iter().filter(|id| d.node(*id).is_some_and(|n| n.sliced().is_none())).collect();
    if made.is_empty() {
        return Ok(json!({ "ids": [] }));
    }
    s.edit("Make Slice", |d, _| {
        for id in &made {
            if let Some(n) = d.node_mut(*id) {
                n.extras_mut().slice = Some(Box::default());
            }
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids_json(&made) }))
}

fn release(s: &mut Session, _: &Value) -> Result<Value> {
    let targets = selected(s)?;
    let st = s.doc()?;
    let (parent, isolation) = (st.insertion_parent(), st.isolation);
    let ids = s.edit("Release Slice", |d, sel| {
        let mut out = vec![];
        // The groups whose sliced object is hidden or locked: an edit of the group would change it too.
        let mut protected = vec![];
        for id in &targets {
            match d.slice(*id).map(|s| s.rect) {
                // A user slice becomes an unpainted rectangle.
                Some(r) => {
                    d.slices.retain(|s| s.id != *id);
                    let parent = parent.ok_or_else(|| EngineError::Other("Release: no layer to put the rectangle in".into()))?;
                    let rid = d.alloc_id();
                    d.insert(Some(parent), usize::MAX, Node::path(rid, shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 1.0)))?;
                    out.push(rid);
                }
                None => {
                    let object = released_object(d, isolation, *id);
                    if object != *id && !super::select::is_selectable_on_any_artboard(d, isolation, *id) {
                        protected.push(object);
                    }
                    remove_slice(d, *id);
                    out.push(object);
                }
            }
        }
        select_released(d, sel, isolation, &out, &protected);
        Ok(out)
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

/// The object that Release gives for object slice `id`: the outermost group of the object and its crop
/// marks that stands for the slice ([`Node::sliced`]) and is inside the isolated object, or else the
/// object itself.
fn released_object(d: &Document, isolation: Option<NodeId>, id: NodeId) -> NodeId {
    let stands = |a: &NodeId| d.node(*a).and_then(Node::sliced).is_some_and(|n| n.id == id);
    let around = d.ancestry(id).unwrap_or_default();
    around.into_iter().find(|a| stands(a) && super::layer::in_isolation(d, isolation, *a)).unwrap_or(id)
}

/// Select the released objects `ids`: a layer released alone is targeted, and one released with
/// others has its art selected. Hidden and locked objects are left out, and so are the groups
/// `protected`. In isolation mode a layer that is not inside the isolated object is not targeted, and
/// what the isolation leaves out, the isolated group itself included, is not selected.
fn select_released(d: &Document, sel: &mut vectorcraft_doc::Selection, isolation: Option<NodeId>, ids: &[NodeId], protected: &[NodeId]) {
    let is_layer = |id: NodeId| d.node(id).is_some_and(Node::is_layer);
    match ids {
        [id] if is_layer(*id) && d.is_editable(*id) && super::layer::in_isolation(d, isolation, *id) => {
            sel.set_target(d, *id);
            sel.deselect_on_locked_artboards(d);
        }
        _ => {
            let released = |id: &NodeId| if is_layer(*id) { layer_art(d, *id) } else { vec![*id] };
            let free = ids.iter().filter(|id| !protected.contains(id));
            sel.set(free.flat_map(released).filter(|id| super::select::is_selectable_on_any_artboard(d, isolation, *id)));
        }
    }
}

/// The art of layer `id` that can be edited, its sublayers' included: none for a hidden or locked
/// layer.
fn layer_art(d: &Document, id: NodeId) -> Vec<NodeId> {
    let mut art = d.node(id).map(|n| n.layer_art(true)).unwrap_or_default();
    let editable = d.editable();
    art.retain(|id| editable(*id));
    art
}

fn from_guides(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let region = d.slice_clip().ok_or_else(|| EngineError::Other("Create from Guides: the document has no artboard".into()))?;
    let guides = d.ruler_guides();
    let cuts = |vertical: bool, lo: f64, hi: f64| -> Vec<f64> {
        let mut v: Vec<f64> =
            guides.iter().filter(|g| g.vertical == vertical && g.slant().is_none() && g.pos > lo && g.pos < hi).map(|g| g.pos).collect();
        v.extend([lo, hi]);
        v.sort_by(f64::total_cmp);
        v.dedup();
        v
    };
    let (xs, ys) = (cuts(true, region.x0, region.x1), cuts(false, region.y0, region.y1));
    // One past the limit tells too many, without making every piece of a huge grid first.
    let rects: Vec<Rect> = ys
        .windows(2)
        .flat_map(|y| xs.windows(2).map(move |x| Rect::new(x[0], y[0], x[1], y[1])))
        .filter(|r| valid_rect(*r))
        .take(MAX_PIECES + 1)
        .collect();
    if rects.len() > MAX_PIECES {
        return Err(EngineError::Other(format!("Create from Guides: the guides make more than {MAX_PIECES} slices")));
    }
    let ids = s.edit("Create Slices from Guides", |d, _| {
        d.slices.clear();
        Ok(rects.iter().map(|r| add_slice(d, *r, SliceOptions::default())).collect::<Vec<_>>())
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

fn from_selection(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    let r = s.doc()?.doc.bounds_of(&ids, true).filter(|r| slice_rect_ok(*r));
    let r = r.ok_or_else(|| EngineError::Other("Create from Selection: the selection has no area".into()))?;
    let id = s.edit("Create Slice from Selection", |d, sel| {
        let id = add_slice(d, r, SliceOptions::default());
        sel.set_slices([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let targets = selected(s)?;
    let dx = number_or(p, "dx", 10.0, "object.slice.duplicate")?;
    let dy = number_or(p, "dy", 10.0, "object.slice.duplicate")?;
    let ids = s.edit("Duplicate Slice", |d, sel| {
        let mut out = vec![];
        for id in &targets {
            let (Some(r), Some(o)) = (d.slice_bounds(*id), d.slice_options(*id).cloned()) else { continue };
            let r = r + craft_geom::Vec2::new(dx, dy);
            if !slice_rect_ok(r) {
                return Err(bad("object.slice.duplicate", "the copy would leave the canvas"));
            }
            out.push(add_slice(d, r, o));
        }
        if out.is_empty() {
            return Err(EngineError::Other("Duplicate Slice: the slices have no bounds".into()));
        }
        sel.set_slices(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

fn combine(s: &mut Session, _: &Value) -> Result<Value> {
    let mut targets = selected(s)?;
    // A slice without an area (a hidden layer's) stays as it is.
    let d = &s.doc()?.doc;
    targets.retain(|id| d.slice_bounds(*id).is_some());
    if targets.len() < 2 {
        return Err(bad("object.slice.combine", "select two or more slices to combine"));
    }
    let id = s.edit("Combine Slices", |d, sel| {
        let r = targets.iter().filter_map(|id| d.slice_bounds(*id)).reduce(|a, b| a.union(b));
        let r = r.ok_or_else(|| EngineError::Other("Combine Slices: the slices have no bounds".into()))?;
        let o = targets.first().and_then(|id| d.slice_options(*id)).cloned().unwrap_or_default();
        for id in &targets {
            remove_slice(d, *id);
        }
        let id = add_slice(d, r, o);
        sel.set_slices([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The cuts that split `lo..hi` into `count` equal parts or parts `size` long (the last one
/// shorter), whichever `count`/`size` gives; `None` for neither.
fn splits(lo: f64, hi: f64, count: Option<u64>, size: Option<f64>) -> std::result::Result<Vec<f64>, String> {
    let len = hi - lo;
    let n = match (count, size) {
        (Some(n), _) => n,
        (None, Some(sz)) if sz.is_finite() && sz > 0.0 => (len / sz - 1e-9).ceil().max(1.0).min(MAX_PIECES as f64 + 1.0) as u64,
        (None, Some(_)) => return Err("a slice size must be a positive number of points".into()),
        (None, None) => 1,
    };
    if n == 0 || index(n) > MAX_PIECES {
        return Err(format!("divide into 1 to {MAX_PIECES} slices"));
    }
    let step = match (count, size) {
        (None, Some(sz)) => sz,
        _ => len / n as f64,
    };
    Ok((0..=n).map(|i| if i == n { hi } else { lo + step * i as f64 }).collect())
}

fn divide(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.slice.divide";
    let targets = selected(s)?;
    let count = |k: &str| p.get(k).map(|v| v.as_u64().ok_or_else(|| bad(C, format!("`{k}` must be a whole number")))).transpose();
    let size = |k: &str| p.get(k).map(|v| v.as_f64().ok_or_else(|| bad(C, format!("`{k}` must be a number of points")))).transpose();
    let (rows, row_h, cols, col_w) = (count("rows")?, size("rowHeight")?, count("columns")?, size("columnWidth")?);
    if rows.is_none() && row_h.is_none() && cols.is_none() && col_w.is_none() {
        return Err(bad(C, "give rows, rowHeight, columns or columnWidth"));
    }
    let ids = s.edit("Divide Slices", |d, sel| {
        let mut out = vec![];
        for id in &targets {
            let (Some(r), Some(o)) = (d.slice_bounds(*id), d.slice_options(*id).cloned()) else { continue };
            let ys = splits(r.y0, r.y1, rows, row_h).map_err(|e| bad(C, e))?;
            let xs = splits(r.x0, r.x1, cols, col_w).map_err(|e| bad(C, e))?;
            if (ys.len() - 1) * (xs.len() - 1) + out.len() > MAX_PIECES {
                return Err(bad(C, format!("that makes more than {MAX_PIECES} slices")));
            }
            remove_slice(d, *id);
            for (i, rect) in ys.windows(2).flat_map(|y| xs.windows(2).map(move |x| Rect::new(x[0], y[0], x[1], y[1]))).enumerate() {
                // The pieces keep the options; only the first keeps the name.
                let o = if i == 0 { o.clone() } else { SliceOptions { name: String::new(), ..o.clone() } };
                out.push(add_slice(d, rect, o));
            }
        }
        if out.is_empty() {
            return Err(EngineError::Other("Divide Slices: the slices have no bounds".into()));
        }
        sel.set_slices(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

fn delete_all(s: &mut Session, _: &Value) -> Result<Value> {
    let n = s.edit("Delete All Slices", |d, _| {
        let objects = object_slice_ids(d);
        let n = d.slices.len() + objects.len();
        d.slices.clear();
        for id in objects {
            remove_slice(d, id);
        }
        Ok(n)
    })?;
    Ok(json!({ "count": n }))
}

/// The Slice Options edits a command's params ask for.
#[derive(Default)]
struct Edits {
    kind: Option<SliceKind>,
    text: Vec<(&'static str, String)>,
    background: Option<String>,
    h_align: Option<CellAlign>,
    v_align: Option<CellVAlign>,
}

impl Edits {
    const TEXT: [&'static str; 6] = ["name", "url", "target", "message", "alt", "text"];

    fn parse(p: &Value) -> Result<Self> {
        const C: &str = "object.slice.options";
        let text = |k: &str| -> Result<Option<String>> {
            p.get(k).map(|v| v.as_str().map(str::to_string).ok_or_else(|| bad(C, format!("`{k}` must be a string")))).transpose()
        };
        let named = |k: &str| text(k).map(|v| v.map(|s| s.trim().to_string()));
        let mut e = Edits {
            kind: named("kind")?.map(|k| SliceKind::parse(&k).ok_or_else(|| bad(C, "`kind` must be image, noImage or htmlText"))).transpose()?,
            h_align: named("hAlign")?
                .map(|k| CellAlign::parse(&k).ok_or_else(|| bad(C, "`hAlign` must be default, left, center or right")))
                .transpose()?,
            v_align: named("vAlign")?
                .map(|k| CellVAlign::parse(&k).ok_or_else(|| bad(C, "`vAlign` must be default, top, middle, baseline or bottom")))
                .transpose()?,
            ..Default::default()
        };
        e.background = named("background")?
            .map(|b| match b.to_ascii_lowercase().as_str() {
                "" | "none" => Ok(String::new()),
                "matte" => Ok("matte".to_string()),
                _ => vectorcraft_color::Color::from_hex(&b)
                    .filter(|_| !super::hex_with_alpha(&b))
                    .map(|c| c.to_hex())
                    .ok_or_else(|| bad(C, "`background` must be \"\", \"matte\" or #rrggbb")),
            })
            .transpose()?;
        for k in Self::TEXT {
            // Names, links and frames are trimmed; the cell text and alt text keep their spaces.
            let v = if matches!(k, "text" | "alt" | "message") { text(k)? } else { named(k)? };
            if let Some(v) = v {
                e.text.push((k, v));
            }
        }
        Ok(e)
    }

    fn is_empty(&self) -> bool {
        self.kind.is_none() && self.text.is_empty() && self.background.is_none() && self.h_align.is_none() && self.v_align.is_none()
    }

    fn apply(&self, o: &mut SliceOptions) {
        if let Some(k) = self.kind {
            o.kind = k;
        }
        for (k, v) in &self.text {
            let field = match *k {
                "name" => &mut o.name,
                "url" => &mut o.url,
                "target" => &mut o.target,
                "message" => &mut o.message,
                "alt" => &mut o.alt,
                _ => &mut o.text,
            };
            field.clone_from(v);
        }
        if let Some(b) = &self.background {
            o.background.clone_from(b);
        }
        if let Some(a) = self.h_align {
            o.h_align = a;
        }
        if let Some(a) = self.v_align {
            o.v_align = a;
        }
    }
}

/// Can slice `id` be HTML Text: an object slice of a type object?
fn html_text_allowed(d: &Document, id: NodeId) -> bool {
    d.slice(id).is_none() && d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))
}

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    let targets = selected(s)?;
    let edits = Edits::parse(p)?;
    let html_ok = |d: &Document| targets.iter().all(|id| html_text_allowed(d, *id));
    if edits.kind == Some(SliceKind::HtmlText) && !html_ok(&s.doc()?.doc) {
        return Err(bad("object.slice.options", "HTML Text applies to object slices of type only"));
    }
    if !edits.is_empty() {
        s.edit("Slice Options", |d, _| {
            for id in &targets {
                let o = match d.slice_mut(*id) {
                    Some(sl) => Some(&mut sl.options),
                    None => d.node_mut(*id).and_then(|n| n.extras_if_any().and_then(|e| e.slice.as_deref_mut())),
                };
                if let Some(o) = o {
                    edits.apply(o);
                }
            }
            Ok(())
        })?;
    }
    let d = &s.doc()?.doc;
    let o = targets.first().and_then(|id| d.slice_options(*id)).cloned().unwrap_or_default();
    let mut v = options_json(&o);
    v["htmlText"] = json!(html_ok(d));
    Ok(v)
}

fn clip_to_artboard(s: &mut Session, p: &Value) -> Result<Value> {
    let on = switch_or(p, "on", !s.doc()?.doc.slices_clip_to_artboard, "object.slice.clipToArtboard")?;
    if on != s.doc()?.doc.slices_clip_to_artboard {
        s.edit("Clip to Artboard", |d, _| {
            d.slices_clip_to_artboard = on;
            Ok(())
        })?;
    }
    Ok(json!({ "on": on }))
}

fn hide(s: &mut Session, p: &Value) -> Result<Value> {
    let v = switch_or(p, "hidden", !s.menu.slices_hidden, "view.slices.hide")?;
    s.menu.slices_hidden = v;
    if v {
        deselect_in_every_document(s);
    }
    Ok(json!({ "hidden": v }))
}

fn lock(s: &mut Session, p: &Value) -> Result<Value> {
    let v = switch_or(p, "locked", !s.menu.slices_locked, "view.slices.lock")?;
    s.menu.slices_locked = v;
    if v {
        deselect_in_every_document(s);
    }
    Ok(json!({ "locked": v }))
}

/// Locked or hidden slices can't stay selected, in any open document ([`crate::deselect_hidden`]).
fn deselect_in_every_document(s: &mut Session) {
    for st in &mut s.docs {
        if crate::deselect_hidden(&s.menu, &st.doc, &mut st.selection) {
            st.revision += 1;
        }
    }
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let d = &st.doc;
    // What the Object → Slice commands act on: the selected objects that are object slices too.
    let selected = selected_slices(d, &st.selection);
    let name = st.title_file_stem();
    let slices: Vec<Value> = vectorcraft_render::encode::output_slice_layout(d)
        .iter()
        .map(|a| {
            let o = a.id.and_then(|id| d.slice_options(id)).cloned().unwrap_or_default();
            json!({
                "number": a.number, "id": a.id.map(|i| i.0), "source": a.source.key(), "name": d.slice_name(a, &name),
                "x": a.rect.x0, "y": a.rect.y0, "width": a.rect.width(), "height": a.rect.height(),
                "options": options_json(&o), "selected": a.id.is_some_and(|id| selected.contains(&id)),
            })
        })
        .collect();
    Ok(json!({ "slices": slices, "clipToArtboard": d.slices_clip_to_artboard, "hidden": s.menu.slices_hidden, "locked": s.menu.slices_locked }))
}

fn select_all(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = s.doc()?.doc.slice_ids();
    s.select(|_, sel| sel.set_slices(ids))?;
    // None while the slices are locked or hidden.
    Ok(json!({ "count": s.doc()?.selection.slices.len() }))
}

// ---------- the Slice and Slice Selection tools ----------

/// `{x, y, width, height}` as a rectangle a slice can have.
fn rect_param(p: &Value, cmd: &str) -> Result<Rect> {
    let (x, y) = (f64_req(p, "x", cmd)?, f64_req(p, "y", cmd)?);
    let r = Rect::new(x, y, x + f64_req(p, "width", cmd)?, y + f64_req(p, "height", cmd)?).abs();
    if slice_rect_ok(r) { Ok(r) } else { Err(bad(cmd, "the rectangle needs a size and must lie on the canvas")) }
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let r = rect_param(p, "object.slice.create")?;
    let id = s.edit("Slice", |d, sel| {
        let id = add_slice(d, r, SliceOptions::default());
        sel.set_slices([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

fn set_rect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.slice.setRect";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let r = rect_param(p, C)?;
    let d = &s.doc()?.doc;
    let Some(slice) = d.slice(id) else {
        return Err(bad(C, if d.is_slice(id) { format!("{id} is an object slice: it follows its object") } else { format!("{id} is not a slice") }));
    };
    // The rectangle it has already records no undo step.
    if slice.rect == r {
        return Ok(json!({ "id": id.0 }));
    }
    s.edit("Resize Slice", |d, _| {
        if let Some(sl) = d.slice_mut(id) {
            sl.rect = r;
        }
        Ok(())
    })?;
    Ok(json!({ "id": id.0 }))
}

fn move_slices(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.slice.move";
    let targets = slice_targets(s, p, C)?;
    let v = craft_geom::Vec2::new(f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    if !(v.x.is_finite() && v.y.is_finite()) {
        return Err(bad(C, "dx and dy must be numbers"));
    }
    // A move that ends where it began records no undo step.
    if v == craft_geom::Vec2::ZERO {
        return Ok(json!({ "ids": ids_json(&targets) }));
    }
    let (d, isolation) = (&s.doc()?.doc, s.doc()?.isolation);
    // A layer's slice moves the layer's art, as moving the targeted layer does. What is inside
    // another moved object moves with it, once.
    let locked_guide = |id: &NodeId| s.menu.guides_locked && d.node(*id).is_some_and(Node::is_guide);
    let mut moved = vec![];
    for id in &targets {
        match d.node(*id) {
            // Lock Guides keeps the layer's guides where they are; one in a group moves with its group.
            Some(n) if n.is_layer() => moved.extend(layer_art(d, *id).into_iter().filter(|id| !locked_guide(id))),
            // The crop marks around an object move with it, except those outside the isolated group.
            _ => moved.push(d.slice_mover(*id, isolation)),
        }
    }
    let moved = super::edit::outermost_once(d, moved);
    if moved.is_empty() {
        return Ok(json!({ "ids": ids_json(&targets) }));
    }
    // Clipped art that is off the canvas already does not stop a move, so it can come back.
    let outside = d.objects_beyond_canvas(&moved);
    s.edit("Move Slice", |d, _| {
        let mut masks = vectorcraft_doc::TransformedMasks::default();
        for id in &moved {
            match d.slice_mut(*id) {
                Some(sl) if slice_rect_ok(sl.rect + v) => sl.rect = sl.rect + v,
                Some(_) => return Err(bad(C, "the slice would leave the canvas")),
                None => {
                    if let Some(n) = d.node_mut(*id) {
                        n.transform_with(craft_geom::Affine::translate(v), vectorcraft_doc::Scaling::default(), &mut masks);
                        super::object::keep_pixel_aligned_with(n, vectorcraft_doc::Scaling::default(), &mut masks);
                    }
                    super::object::keep_compound_aligned(d, *id, vectorcraft_doc::Scaling::default(), &mut masks);
                }
            }
        }
        // The edit's own check covers the selected objects only, and measures a clipping group as its
        // clipping path. The art it clips moves too.
        if !crate::sanity::objects_in_range(d, &moved) || !d.objects_beyond_canvas(&moved).is_subset(&outside) {
            return Err(bad(C, "the slice would leave the canvas"));
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids_json(&targets) }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let targets = slice_targets(s, p, "object.slice.delete")?;
    if targets.is_empty() {
        return Ok(json!({ "count": 0 }));
    }
    s.edit("Delete Slice", |d, _| {
        for id in &targets {
            remove_slice(d, *id);
        }
        Ok(())
    })?;
    Ok(json!({ "count": targets.len() }))
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let slices = super::given(p, "slices").cloned().unwrap_or(json!([]));
    let ids = slice_targets(s, &json!({ "slices": slices }), "object.slice.select")?;
    let toggle = switch_or(p, "toggle", false, "object.slice.select")?;
    s.select(|_, sel| {
        let mut now = if toggle { sel.slices.clone() } else { vec![] };
        for id in ids {
            match now.iter().position(|x| *x == id) {
                Some(i) if toggle => {
                    now.remove(i);
                }
                Some(_) => {}
                None => now.push(id),
            }
        }
        sel.set_slices(now);
    })?;
    Ok(json!({ "selected": ids_json(&s.doc()?.selection.slices) }))
}
