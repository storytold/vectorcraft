//! The Parametric Shape Tool's commands (`addon.pathtools.shape.*`): draw a parametric shape, change
//! one's numbers, and turn plain rectangles, ellipses and regular polygons into them. A parametric
//! shape is an ordinary path whose numbers sit in one entry of its object data
//! (`vectorcraft_tools::addons::parametric_shape`), which SVG export leaves out.

use craft_geom::corners::cut_corners;
use craft_geom::{Affine, Anchor, FillRule, PathData, Point};
use craft_pathops::addons::pathtools::shapes::{ParametricShape, ShapeKind, recognise_with_order};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, Scaling};
use vectorcraft_render::effects;
use vectorcraft_tools::addons::parametric_shape::{CREATE, DrawnShape, EDIT, KEY, apply_drawn, read_drawn, stored, to_json};

use super::super::super::edit::{copy_above, outermost, refuse_symbol_part};
use super::super::super::menucmds::whole_or;
use super::super::super::object::{self, same_corner_anchor};
use super::super::super::oncanvas::drawing_into;
use super::super::super::{CommandSpec, bad, check_switches, checked_id, checked_ids_or_selection, cmd, given, has_doc, has_selection};
use crate::{EngineError, Result, Session};

/// The undo step's name and the command's label.
const CONVERT: &str = "Convert to Parametric Shape";
/// The undo step's name and the command's label.
const REVERSE: &str = "Reverse Slice";
/// The undo step's name and the command's label.
const DUPLICATE_REVERSE: &str = "Duplicate and Reverse Slice";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.pathtools.shape.create",
            "Parametric Shape",
            [],
            None,
            "{center: [x, y], kind?: \"rectangle\"|\"ellipse\"|\"polygon\" (default)|\"star\"|\"ring\"|\"arrow\"|\"cross\"|\"heart\"|\"gear\"|\"bubble\" (a speech bubble), width?, height?: 0.01..16384 pt (100), rotation?: degrees clockwise (0: upright), count?: 3..1000 (a polygon's sides, a star's points, a gear's teeth), a?, b?: the kind's own values (star: inner radius 0.01..1 of the outer, 0.5; ring: hole 0.01..0.99 of the size, 0.5; arrow: head length and shaft width 0.05..0.95, 0.4 and 0.4; cross: bar offset −0.9..0.9 (0, − up) and arm thickness 0.05..0.95 (1/3); heart: notch depth and point roundness 0..1 (0.4 and 0); gear: tooth height 0.01..0.9 (0.2); bubble: tail height 0.05..0.9 (0.25) and tail tip −1..1 across (−0.4)), radius?: corner radius 0..16384 pt (0; no corner rounds past the middle of a side), sliceStart?, sliceEnd?: 0..360 degrees clockwise from the shape's top (measured as if it were as high as it is wide; 0 and 0: whole; a rectangle, ellipse, polygon, star or ring is cut from the start clockwise to the end and back through the center, a ring back along its hole; other kinds ignore them), sliceOpen?: bool (false; true leaves out the straight edges of a slice, so it is an open path along the outline, a ring's two open paths, one along its outside and one along its hole)} draw a parametric shape with the current paint, selected, as one undo step; it stays editable with addon.pathtools.shape.set until its anchors are edited (moving, turning or scaling it keeps it) → {id, shape}",
            has_doc,
            create
        ),
        cmd!(
            "addon.pathtools.shape.set",
            "Edit Parametric Shape",
            [],
            None,
            "{id, kind?, center?, width?, height?, rotation?: degrees clockwise (0: upright), count?, a?, b?, radius?, sliceStart?, sliceEnd?, sliceOpen?, reference?: 0..8 (a point on the bounding box's 9-point grid, measured using the box's stored angle, which may differ from the shape's rotation), basis?: \"box\"|\"page\" (the bounding box that reference is a point of: box, the default, the one at the stored angle; page, the one square to the page), strokes?, symbolArtStrokes?, patterns?: bool (Scale Strokes & Effects, its scaling of symbol instances' art strokes and Transform Patterns, as object.scale takes them; default: the preferences)} change a parametric shape's numbers (as addon.pathtools.shape.create takes them; a new kind takes its own defaults for the count, a and b not given, and keeps the rest, sliceOpen included), as one undo step; a new center, size or rotation moves, scales or turns the object as a transform does, so a linked opacity mask, placed gradients and (with `patterns`) pattern tiles go with it, and with `strokes` its strokes and effects scale; after a new size or rotation its connector ports stay on the art when object.rotateBoundingBox turns its box; with `reference` and no `center`, that point of the bounding box keeps its place (as object.setBounds keeps it; snapping to the pixel grid and an attachment to a path apply afterwards), with `center` the shape's center moves to it, otherwise the center stays; with none, or the same ones, nothing changes → {id, shape (its numbers now; null when snapping to the pixel grid left a plain path)}",
            has_doc,
            set
        ),
        cmd!(
            "addon.pathtools.shape.basicShape",
            "Basic Shape",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{ids?: [id…] (default: the selection)} restore the defaults of each editable parametric shape's current kind, clearing its corners and slice while keeping its center, overall size and rotation, as one undo step → {ids (changed)}",
            has_selection,
            basic_shape
        ),
        cmd!(
            "addon.pathtools.shape.convert",
            "Convert to Parametric Shape",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{ids?: [id…] (default: the selection)} make each plain closed path that is a rectangle, an ellipse or a polygon with equal sides and corners (stretched along its own axes at most) a parametric shape of the same outline, as one undo step → {ids (converted)}",
            has_selection,
            convert
        ),
        cmd!(
            "addon.pathtools.shape.reverseSlice",
            "Reverse Slice",
            [],
            None,
            "{ids?: [id…] (default: the selection)} swap the slice start and end (sliceStart, sliceEnd) of each parametric shape that is cut as a slice, so it keeps the part the slice left out, open or closed as it was, as one undo step; other objects are skipped, and with no sliced shape among them it is refused → {ids (reversed)}",
            has_selection,
            reverse_slice
        ),
        cmd!(
            "addon.pathtools.shape.duplicateReverseSlice",
            "Duplicate and Reverse Slice",
            [],
            None,
            "{ids?: [id…] (default: the selection)} copy each parametric shape that is cut as a slice directly above itself and swap the copy's slice start and end (as addon.pathtools.shape.reverseSlice does), so the original and its copy make up the whole shape; the copies are selected, as one undo step; other objects are skipped, and with no sliced shape among them it is refused → {ids (the copies)}",
            has_selection,
            duplicate_reverse_slice
        ),
    ]
}

/// Give path node `n` the outline `path` of shape `s` and keep its numbers; a live shape goes.
fn shape_node(n: &mut Node, s: &DrawnShape, path: PathData) {
    let entry = stored(s, &path);
    if let NodeKind::Path { path: p, live, .. } = &mut n.kind {
        *p = path;
        *live = None;
    }
    n.edit_attrs(|a| match a.data.iter_mut().find(|(k, _)| k == KEY) {
        Some(e) => e.1 = entry,
        None => a.data.push((KEY.into(), entry)),
    });
}

/// The transform that takes the outline of `old` to the one `new` would have if only their
/// center, size and rotation differed: what moves, turns and scales the rest of the object (a
/// linked opacity mask, gradients and patterns placed on it) with the new numbers.
fn carry(old: &ParametricShape, new: &ParametricShape) -> Option<Affine> {
    let same = old.center == new.center && old.width == new.width && old.height == new.height && old.rotation == new.rotation;
    (!same).then(|| new.frame() * Affine::scale_non_uniform(new.width / old.width, new.height / old.height) * old.frame().inverse())
}

/// Path `id` of `d`, shape `old`, becomes shape `new`: the node takes the transform between them
/// ([`carry`]) with `sc`, and then the outline and numbers of `new` ([`shape_node`]). `gradients` has the
/// gradients of the command's objects.
fn reshape(
    d: &mut Document,
    id: NodeId,
    (old, new): (&DrawnShape, &DrawnShape),
    sc: Scaling,
    gradients: &mut object::DrawnGradients,
    cmd: &str,
) -> Result<()> {
    let path = outline(new, cmd)?;
    let carried = carry(&old.shape, &new.shape);
    if let Some(xf) = carried {
        gradients.node(d, id, xf, sc, true);
        d.start_corner_axes([id], Some((xf, sc.repeater_extent)));
    }
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    if let Some(xf) = carried {
        n.transform(xf, sc.for_edit());
    }
    shape_node(n, new, path);
    Ok(())
}

/// The anchor of shape `new`'s outline that stands for anchor (`si`, `ai`) of `old`'s; `None` when
/// none does.
fn same_anchor(old: &DrawnShape, new: &DrawnShape, (si, ai): (usize, usize)) -> Option<(usize, usize)> {
    let (drawn_old, drawn_new) = (old, new);
    let (old, new) = (&old.shape, &new.shape);
    if old.kind != new.kind {
        return None;
    }
    // A closed slice of a single contour starts at its center, whatever its boundary.
    let from_center = |s: &DrawnShape| s.shape.sliced() && !s.open_slice();
    if (si, ai) == (0, 0) && from_center(drawn_old) && from_center(drawn_new) && old.kind != ShapeKind::Ring {
        return Some((0, 0));
    }
    // The outlines about the shape's center, so that its place does not matter.
    let upright = |s: &ParametricShape| ParametricShape { center: Point::ZERO, rotation: 0.0, ..*s };
    let about_center = |s: &DrawnShape| DrawnShape { shape: upright(&s.shape), ..*s }.path();
    let (was, now) = (about_center(drawn_old)?, about_center(drawn_new)?);
    if !old.sliced() && !new.sliced() && (!old.kind.counted() || old.count == new.count) {
        // For each anchor of a whole outline, the corner of the outline with sharp corners it comes from.
        let corners = |s: &ParametricShape| {
            let sharp = ParametricShape { radius: 0.0, ..upright(s) }.path()?;
            let radius = if s.kind.rounds() { s.radius } else { 0.0 };
            Some(cut_corners(&sharp, &vec![radius; sharp.anchor_count()], &[]).1)
        };
        let (before, after) = (corners(old)?, corners(new)?);
        let corner = *before.get(si)?.get(ai)?;
        // The anchor keeps its place where its corner is drawn with as many anchors, round or sharp.
        let drawn = |layout: &[Vec<usize>]| layout.iter().flatten().filter(|c| **c == corner).count();
        if drawn(&before) == drawn(&after) {
            return same_corner_anchor(&before, (si, ai), &after, corner);
        }
    }
    // Otherwise it is the anchor exactly where stretching the shape puts it.
    let stretch = Affine::scale_non_uniform(new.width / old.width, new.height / old.height);
    let meets = |a: Point, b: Point| (stretch * a).distance(b) <= 1e-6_f64.max(b.x.abs().max(b.y.abs()) * 1e-9);
    // An open ring slice has the anchors of the closed one in two contours instead of one.
    let same_place = |((si, ai, a), (sj, aj, b)): ((usize, usize, &Anchor), (usize, usize, &Anchor))| (si, ai) == (sj, aj) && meets(a.p, b.p);
    if was.anchor_count() == now.anchor_count() && was.anchors().zip(now.anchors()).all(same_place) {
        return Some((si, ai));
    }
    let p = was.subpaths.get(si)?.anchors.get(ai)?.p;
    let mut there = now.anchors().filter(|(_, _, a)| meets(p, a.p)).map(|(si, ai, _)| (si, ai));
    there.next().filter(|_| there.next().is_none())
}

/// The outline of `s`, checked already.
fn outline(s: &DrawnShape, cmd: &str) -> Result<PathData> {
    s.path().ok_or_else(|| bad(cmd, "the shape's numbers are out of range"))
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.create";
    if p.get("center").is_none_or(Value::is_null) {
        return Err(bad(C, "`center` must be [x, y]"));
    }
    let fresh = DrawnShape::closed(ParametricShape::new(ShapeKind::Polygon, Point::ZERO, 100.0, 100.0));
    let shape = apply_drawn(fresh, p).map_err(|e| bad(C, e))?;
    let path = outline(&shape, C)?;
    let parent = s.doc()?.target_parent()?;
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    // shortcut: always on top of the insertion layer, as Draw Normal; honour Draw Behind/Inside if asked.
    let id = drawing_into(s, parent, |s, art| {
        s.edit(CREATE, |d, sel| {
            let id = d.alloc_id();
            let mut n =
                Node::new(id, NodeKind::Path { path: PathData::default(), rule: FillRule::NonZero, live: None, clipping: false, guide: false });
            shape_node(&mut n, &shape, path);
            look.apply(d, &mut n);
            art.store(d, &mut n);
            d.insert(parent, usize::MAX, n)?;
            sel.set([id]);
            Ok(id)
        })
    })?;
    // The numbers as they are stored, which `addon.pathtools.shape.set` takes.
    let made = s.doc()?.doc.node(id).and_then(read_drawn);
    Ok(json!({ "id": id.0, "shape": made.map_or(Value::Null, |c| to_json(&c)) }))
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.set";
    let id = checked_id(s, p.get("id").unwrap_or(&Value::Null), C)?;
    let d = &s.doc()?.doc;
    if !d.is_editable(id) {
        return Err(bad(C, "the path is locked or hidden"));
    }
    let old = d.node(id).and_then(read_drawn).ok_or_else(|| bad(C, "the object is not an editable parametric shape"))?;
    check_switches(p, &["strokes", "symbolArtStrokes", "corners", "patterns"], C)?;
    let reference = match p.get("reference").filter(|v| !v.is_null()) {
        Some(_) => match whole_or(p, "reference", 4, C)? {
            i @ 0..=8 => Some(i as usize),
            _ => return Err(bad(C, "`reference` must be from 0 to 8")),
        },
        None => None,
    };
    let page = object::choice(p, C, "basis", &["box", "page"])? == Some("page");
    let shape = apply_drawn(old, p).map_err(|e| bad(C, e))?;
    if shape != old {
        // Keep the reference point in the box's stored orientation, or with `basis` "page" on the box
        // square to the page. Measure the new outline the same way, using geometric bounds if preview
        // bounds were unavailable.
        let how = s.bounds_measure();
        let geometric = effects::preview::Measure { preview: false, ..how };
        let boxed = |d: &Document, m: effects::preview::Measure| effects::preview::box_bounds_with(d, &[id], m, page).map(|b| (m, b));
        let keep = match reference.filter(|_| p.get("center").is_none_or(Value::is_null)) {
            Some(i) => {
                let d = &s.doc()?.doc;
                let (m, b) = boxed(d, how).or_else(|| boxed(d, geometric)).ok_or_else(|| EngineError::Other("no bounds".into()))?;
                Some((i, m, b.reference_point(i)))
            }
            None => None,
        };
        // A new center, size or rotation moves, turns or scales the object as a transform does,
        // with Scale Strokes & Effects and Transform Patterns from `strokes` and `patterns` or the
        // preferences.
        let scales = carry(&old.shape, &shape.shape).is_some_and(|xf| Scaling::factor(xf).is_some());
        let base = if scales { object::scaling(s, p) } else { Scaling::default() };
        let sc = Scaling { patterns: object::transform_patterns(s, p, &[id])?, ..base };
        let mut gradients = object::DrawnGradients::of(s);
        let edited = s.edit(EDIT, |d, sel| {
            reshape(d, id, (&old, &shape), sc, &mut gradients, C)?;
            if let Some((i, m, was)) = keep
                && let Some(now) = boxed(d, m).map(|(_, b)| b.reference_point(i))
                && now != was
            {
                let mut moved = shape;
                moved.shape.center += was - now;
                reshape(d, id, (&shape, &moved), sc, &mut gradients, C)?;
            }
            // A shape named by `id` and not selected is not checked after the edit: one the edit
            // takes past the coordinate limit is an error here, and nothing changes.
            if !crate::sanity::objects_in_range(d, &[id]) {
                return Err(bad(C, format!("coordinate out of range (limit ±{} pt)", d.coord_limit())));
            }
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            sel.renumber_key_anchor(id, |r| same_anchor(&old, &shape, r));
            Ok(())
        });
        gradients.keep(s);
        edited?;
        // The numbers the edit committed (an object attached to a path is put back on it); none
        // when snapping to the pixel grid left a plain path.
        let committed = s.doc()?.doc.node(id).and_then(read_drawn);
        return Ok(json!({ "id": id.0, "shape": committed.map_or(Value::Null, |c| to_json(&c)) }));
    }
    Ok(json!({ "id": id.0, "shape": to_json(&shape) }))
}

fn basic_shape(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.basicShape";
    let st = s.doc()?;
    let roots = if super::super::super::given(p, "ids").is_some() {
        checked_ids_or_selection(s, p, C)?
    } else {
        super::super::super::edit::refuse_symbol_part(s)?;
        super::super::super::edit::outermost(&st.doc, st.selection.objects.clone())
    };
    let mut seen = std::collections::HashSet::new();
    let mut found = vec![];
    for id in roots.into_iter().filter(|id| seen.insert(*id)) {
        let Some(old) = st.doc.node(id).filter(|_| st.doc.is_editable(id)).and_then(read_drawn) else { continue };
        let was = old.shape;
        let basic = ParametricShape { rotation: was.rotation, ..ParametricShape::new(was.kind, was.center, was.width, was.height) };
        let shape = DrawnShape::closed(basic);
        if old != shape {
            found.push((id, old, shape, outline(&shape, C)?));
        }
    }
    let ids: Vec<NodeId> = found.iter().map(|(id, ..)| *id).collect();
    if !ids.is_empty() {
        s.edit("Basic Shape", |d, sel| {
            for (id, old, shape, path) in found {
                shape_node(d.node_mut(id).ok_or(EngineError::NoNode(id))?, &shape, path);
                sel.anchors.remove(&id);
                sel.segments.remove(&id);
                sel.renumber_key_anchor(id, |r| same_anchor(&old, &shape, r));
            }
            if !crate::sanity::objects_in_range(d, &ids) {
                return Err(bad(C, format!("coordinate out of range (limit ±{} pt)", d.coord_limit())));
            }
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() }))
}

fn convert(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.convert";
    let roots = checked_ids_or_selection(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut seen = std::collections::HashSet::new();
    let mut found = vec![];
    for id in roots.into_iter().filter(|id| seen.insert(*id)) {
        let Some(n) = d.node(id).filter(|n| d.is_editable(id) && read_drawn(n).is_none()) else { continue };
        if let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind
            && let Some((shape, order)) = recognise_with_order(path)
        {
            let shape = DrawnShape::closed(shape);
            found.push((id, shape, outline(&shape, C)?, order));
        }
    }
    if found.is_empty() {
        return Err(bad(C, "select plain rectangles, ellipses or regular polygons to convert"));
    }
    let ids: Vec<u64> = found.iter().map(|(id, ..)| id.0).collect();
    s.edit(CONVERT, |d, sel| {
        for (id, shape, path, order) in found {
            // The outline's anchor `i` stands where the path's anchor `order[i]` stood.
            let same = path.subpaths.len() == 1 && path.subpaths.first().is_some_and(|sp| sp.anchors.len() == order.len());
            sel.renumber_key_anchor(id, |(si, ai)| (same && si == 0).then(|| order.iter().position(|&old| old == ai).map(|i| (0, i))).flatten());
            shape_node(d.node_mut(id).ok_or(EngineError::NoNode(id))?, &shape, path);
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids }))
}

/// The editable parametric shapes cut as a slice among `ids` (else the selection), each with its
/// slice reversed and the outline that gives; refused when there are none.
fn reversed_slices(s: &Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, DrawnShape, PathData)>> {
    let st = s.doc()?;
    let roots = if given(p, "ids").is_some() {
        checked_ids_or_selection(s, p, cmd)?
    } else {
        refuse_symbol_part(s)?;
        outermost(&st.doc, st.selection.objects.clone())
    };
    let d = &st.doc;
    let mut seen = std::collections::HashSet::new();
    let mut found = vec![];
    for id in roots.into_iter().filter(|id| seen.insert(*id)) {
        let Some(old) = d.node(id).filter(|_| d.is_editable(id)).and_then(read_drawn).filter(|s| s.shape.sliced()) else { continue };
        let shape = old.shape;
        let reversed = DrawnShape { shape: ParametricShape { slice_start: shape.slice_end, slice_end: shape.slice_start, ..shape }, ..old };
        found.push((id, reversed, outline(&reversed, cmd)?));
    }
    if found.is_empty() {
        return Err(bad(cmd, "select parametric shapes cut as a slice"));
    }
    Ok(found)
}

fn reverse_slice(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.reverseSlice";
    let found = reversed_slices(s, p, C)?;
    let ids: Vec<u64> = found.iter().map(|(id, ..)| id.0).collect();
    s.edit(REVERSE, |d, sel| {
        for (id, shape, path) in found {
            let node = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
            let old = read_drawn(node);
            shape_node(node, &shape, path);
            sel.renumber_key_anchor(id, |r| same_anchor(old.as_ref()?, &shape, r));
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
        }
        // Shapes named by `ids` and not selected are not checked after the edit: one whose other
        // part lies past the coordinate limit is an error here, and nothing changes.
        let changed: Vec<NodeId> = ids.iter().map(|&i| NodeId(i)).collect();
        if !crate::sanity::objects_in_range(d, &changed) {
            return Err(bad(C, format!("coordinate out of range (limit ±{} pt)", d.coord_limit())));
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids }))
}

fn duplicate_reverse_slice(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.shape.duplicateReverseSlice";
    let found = reversed_slices(s, p, C)?;
    let roots: Vec<NodeId> = found.iter().map(|(id, ..)| *id).collect();
    let mut shapes: std::collections::HashMap<_, _> = found.into_iter().map(|(id, shape, path)| (id, (shape, path))).collect();
    let copies = s.edit(DUPLICATE_REVERSE, |d, sel| {
        let copies = copy_above(d, &roots, |_, n, c| {
            if let Some((shape, path)) = shapes.remove(&n.id) {
                shape_node(c, &shape, path);
            }
        })?;
        if !crate::sanity::objects_in_range(d, &copies) {
            return Err(bad(C, format!("coordinate out of range (limit ±{} pt)", d.coord_limit())));
        }
        sel.set(copies.iter().copied());
        Ok(copies)
    })?;
    Ok(json!({ "ids": copies.iter().map(|i| i.0).collect::<Vec<_>>() }))
}
