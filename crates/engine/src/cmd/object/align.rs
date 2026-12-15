use super::transform::transform_patterns;
use super::{
    Affine, Document, EngineError, NodeId, OrientedBox, Point, Rect, Result, Scaling, Session, Value, Vec2, bad, check_numbers, check_switches,
    effects, has_multi, ok, selected_roots, str_param,
};
use vectorcraft_doc::{NodeKind, TextKind};

impl Session {
    /// The bounds of `ids` the Transform panel and the bounding box measure: with Use Preview
    /// Bounds on, visual bounds as drawn (strokes and geometry effects included, see
    /// [`effects::preview`]), else geometric bounds; with Measure Type by Glyph Bounds on, point
    /// type by the ink of its glyphs ([`Session::bounds_measure`]).
    pub fn transform_bounds(&self, ids: &[NodeId]) -> Option<Rect> {
        effects::preview::bounds_of_with(&self.doc().ok()?.doc, ids, self.bounds_measure())
    }
    /// [`Session::transform_bounds`] square to the objects' own angle (their rotated bounding
    /// box, see [`Document::oriented_bounds`]).
    pub fn transform_box(&self, ids: &[NodeId]) -> Option<OrientedBox> {
        effects::preview::oriented_bounds_with(&self.doc().ok()?.doc, ids, self.bounds_measure())
    }
    /// How the bounding box, the Transform panel and `object.setBounds` measure objects: Use
    /// Preview Bounds, and point type by its glyphs with Measure Type by Glyph Bounds
    /// (`typeGlyphBounds`).
    pub fn bounds_measure(&self) -> effects::preview::Measure {
        effects::preview::Measure { preview: self.prefs.use_preview_bounds, glyphs: self.prefs.type_glyph_bounds }
    }
}

/// How Align and Distribute measure each object: by visual bounds as drawn (`preview`, see
/// [`effects::preview::bounds_of`]) or geometric bounds, and point type (`point`) or area type
/// (`area`) by the ink of its glyphs instead of its em box or frame (Align to Glyph Bounds).
#[derive(Clone, Copy, Default)]
struct Measure {
    preview: bool,
    point: bool,
    area: bool,
}

impl Measure {
    /// The bounds of `ids` together.
    fn bounds(self, d: &Document, ids: &[NodeId]) -> Option<Rect> {
        if !(self.point || self.area) {
            return effects::preview::bounds_of(d, ids, self.preview);
        }
        ids.iter().filter_map(|id| self.of(d, *id)).reduce(|a, b| a.union(b))
    }
    /// The bounds of `id`: with Align to Glyph Bounds on for its kind of type, its glyphs' ink
    /// (with the characters' strokes when measuring visual bounds). Type on a path, and type that
    /// draws nothing, is measured as before.
    fn of(self, d: &Document, id: NodeId) -> Option<Rect> {
        if let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind)
            && match t.kind {
                TextKind::Point => self.point,
                TextKind::Area { .. } => self.area,
                TextKind::OnPath { .. } => false,
            }
            && let Some(ink) = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ink_bounds()
        {
            let r = t.xf.transform_rect_bbox(ink);
            return Some(if self.preview { r.inflate(t.char_stroke_outset(), t.char_stroke_outset()) } else { r });
        }
        effects::preview::bounds_of(d, &[id], self.preview)
    }
}

/// How the Align commands measure: preview (visual) bounds from the `bounds` param, else Use
/// Preview Bounds, and type by its glyphs as Align to Glyph Bounds says.
fn measure(s: &Session, p: &Value, cmd: &str) -> Result<Measure> {
    let preview = match choice(p, cmd, "bounds", &["preview", "geometric"])? {
        None => s.prefs.use_preview_bounds,
        Some(b) => b == "preview",
    };
    Ok(Measure { preview, point: s.prefs.align_glyph_bounds_point, area: s.prefs.align_glyph_bounds_area })
}

/// Param `key` of the Align commands, Shear, Unlock All, Show All, a warp's `orientation` and `text.setFormat`'s lists: one
/// of `values`, or `None` when it is missing. Any other value is an error that lists `values`.
pub(crate) fn choice<'a>(p: &'a Value, cmd: &str, key: &str, values: &[&str]) -> Result<Option<&'a str>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    match v.as_str() {
        Some(s) if values.contains(&s) => Ok(Some(s)),
        _ => Err(bad(cmd, format!("`{key}` must be one of {}", values.join(", ")))),
    }
}

/// `horizontal` and `vertical` of `object.align` and `object.distribute`, each checked by [`choice`].
fn direction<'a>(p: &'a Value, cmd: &str) -> Result<(Option<&'a str>, Option<&'a str>)> {
    Ok((choice(p, cmd, "horizontal", &["left", "center", "right"])?, choice(p, cmd, "vertical", &["top", "center", "bottom"])?))
}

fn optical_enabled(p: &Value, cmd: &str) -> Result<bool> {
    match p.get("optical") {
        None => Ok(false),
        Some(Value::Bool(enabled)) => Ok(*enabled),
        _ => Err(bad(cmd, "`optical` must be a boolean")),
    }
}

fn optical_items(d: &Document, ids: &[NodeId]) -> Result<Vec<(NodeId, effects::optical::Silhouette)>> {
    ids.iter()
        .map(|id| {
            let node = d.node(*id).ok_or(EngineError::NoNode(*id))?;
            effects::optical::silhouette(d, node)
                .map(|s| (*id, s))
                .map_err(|e| EngineError::Other(format!("optical alignment cannot measure the whole selection: {e:?}")))
        })
        .collect()
}

fn optical_center(items: &[(NodeId, effects::optical::Silhouette)]) -> Result<Point> {
    let area: f64 = items.iter().map(|(_, s)| s.area).sum();
    if !area.is_finite() || area <= 1e-12 {
        return Err(EngineError::Other("optical alignment has no painted area".into()));
    }
    let (x, y) = items.iter().fold((0.0, 0.0), |(x, y), (_, s)| (x + s.area * s.centroid.x, y + s.area * s.centroid.y));
    Ok(Point::new(x / area, y / area))
}

fn optical_bounds(items: &[(NodeId, effects::optical::Silhouette)]) -> Result<Rect> {
    items
        .iter()
        .map(|(_, s)| s.bounds)
        .reduce(|a, b| a.union(b))
        .ok_or_else(|| EngineError::Other("optical alignment has no measurable objects".into()))
}

fn align_optical(s: &mut Session, p: &Value, ids: &[NodeId], h: Option<&str>, v: Option<&str>) -> Result<Value> {
    if has_selected_points(s.doc()?) || !s.doc()?.selection.guides.is_empty() {
        return Err(EngineError::Other("optical alignment requires whole filled objects without selected guides or anchors".into()));
    }
    let (items, reference, target_bounds) = {
        let st = s.doc()?;
        let items = optical_items(&st.doc, ids)?;
        let selected_bounds = optical_bounds(&items)?;
        let resolved_to = match align_to(s, p) {
            Some("auto") => {
                let selection = &st.selection;
                if selection.has_key() {
                    Some("key")
                } else if selection.anchors.is_empty() && selection.len() == 1 {
                    Some("artboard")
                } else {
                    Some("selection")
                }
            }
            other => other,
        };
        let (reference, bounds) = match resolved_to {
            Some("key") => {
                let id = key_root(s, ids).ok_or_else(|| EngineError::Other("optical alignment requires a selected key object".into()))?;
                let shape = items
                    .iter()
                    .find(|(item, _)| *item == id)
                    .map(|(_, shape)| shape.clone())
                    .or_else(|| effects::optical::silhouette(&st.doc, st.doc.node(id)?).ok())
                    .ok_or_else(|| EngineError::Other("optical alignment cannot measure the key object".into()))?;
                (shape.centroid, shape.bounds)
            }
            Some("artboard") => {
                let mut reference_params = p.as_object().cloned().ok_or_else(|| bad("object.align", "expected an object of align parameters"))?;
                reference_params.insert("to".into(), Value::String("artboard".into()));
                let r = reference_rect(s, &Value::Object(reference_params), ids, measure(s, p, "object.align")?)?;
                (r.center(), r)
            }
            Some("selection") | None | Some("auto") => (optical_center(&items)?, selected_bounds),
            _ => return Err(bad("object.align", "unsupported optical reference")),
        };
        (items, reference, bounds)
    };
    let key = key_root(s, ids);
    let key_target = match align_to(s, p) {
        Some("key") => true,
        Some("auto") => s.doc()?.selection.has_key(),
        _ => false,
    };
    let moves: Vec<(NodeId, Vec2)> = items
        .into_iter()
        .filter(|(id, _)| Some(*id) != key || !key_target)
        .map(|(id, shape)| {
            let dx = match h {
                Some("left") => target_bounds.x0 - shape.bounds.x0,
                Some("center") => reference.x - shape.centroid.x,
                Some("right") => target_bounds.x1 - shape.bounds.x1,
                _ => 0.0,
            };
            let dy = match v {
                Some("top") => target_bounds.y0 - shape.bounds.y0,
                Some("center") => reference.y - shape.centroid.y,
                Some("bottom") => target_bounds.y1 - shape.bounds.y1,
                _ => 0.0,
            };
            (id, Vec2::new(dx, dy))
        })
        .collect();
    apply_moves(s, "Optical Align", p, ids, &moves, &[])
}

/// `spacing` of `object.distribute` and `object.distributeSpacing`: a finite number, or `None`
/// when it is missing. Any other value is an error.
fn spacing(p: &Value, cmd: &str) -> Result<Option<f64>> {
    crate::cmd::given(p, "spacing").map(|v| v.as_f64().filter(|g| g.is_finite()).ok_or_else(|| bad(cmd, "`spacing` must be a number"))).transpose()
}

/// `ids` with their bounds, measured by `m`.
fn items_bounds(d: &Document, ids: &[NodeId], m: Measure) -> Vec<(NodeId, Rect)> {
    ids.iter().filter_map(|id| Some((*id, m.of(d, *id)?))).collect()
}

/// Move each object of `moves` by its offset and each ruler guide of `guides` (id, position)
/// to its position, as undo step `label`; pattern tiles move too when [`transform_patterns`] says
/// so for `ids`. When every move is a rounding error (1e-9 pt or less on both axes), the document
/// and its undo history stay as they are.
fn apply_moves(s: &mut Session, label: &str, p: &Value, ids: &[NodeId], moves: &[(NodeId, Vec2)], guides: &[(NodeId, f64)]) -> Result<Value> {
    let sc = Scaling { patterns: transform_patterns(s, p, ids)?, ..Scaling::default() };
    let guides: Vec<(NodeId, f64)> = {
        let d = &s.doc()?.doc;
        guides.iter().copied().filter(|&(i, pos)| d.ruler_guide(i).is_some_and(|g| (g.pos - pos).abs() > 1e-9)).collect()
    };
    if moves.iter().all(|(_, dv)| dv.x.abs() <= 1e-9 && dv.y.abs() <= 1e-9) && guides.is_empty() {
        return ok();
    }
    s.edit(label, |d, _| {
        for (id, dv) in moves {
            if let Some(n) = d.node_mut(*id) {
                n.transform(Affine::translate(*dv), sc);
                super::pixelgrid::keep_pixel_aligned(n, sc);
            }
            super::pixelgrid::keep_compound_aligned(d, *id, sc);
        }
        for &(i, pos) in &guides {
            d.edit_ruler_guide(i, |g| g.pos = pos);
        }
        Ok(())
    })?;
    ok()
}

/// A surviving key keeps whole selected paths in point editing, whatever the reference target.
fn has_selected_points(st: &crate::DocState) -> bool {
    !st.selection.anchors.is_empty() || st.selection.key_anchor_point(&st.doc).is_some()
}

/// What `object.align` aligns to: `to`, else the key object, anchor or guide when there is one,
/// else the selection.
fn align_to<'a>(s: &Session, p: &'a Value) -> Option<&'a str> {
    str_param(p, "to").or_else(|| s.doc().ok()?.selection.has_key().then_some("key"))
}

/// An error when `cmd` would line the objects up on the key guide (aligning to the key with one
/// set) and that guide is angled: it gives no vertical or horizontal line to line them up on.
fn check_key_guide(s: &Session, p: &Value, cmd: &str) -> Result<()> {
    let st = s.doc()?;
    let angled = st.selection.key_guide.and_then(|i| st.doc.ruler_guide(i)).is_some_and(|g| g.slant().is_some());
    if angled && matches!(align_to(s, p), Some("key" | "auto")) {
        return Err(bad(cmd, "the key guide is angled; make a vertical or horizontal guide the key"));
    }
    Ok(())
}

/// The key guide `object.align` lines the objects up on (aligning to the key with one set,
/// [`vectorcraft_doc::Selection::key_guide`]): its position, and whether it is vertical. An angled
/// key guide gives none.
fn key_guide(s: &Session, p: &Value) -> Option<(f64, bool)> {
    let st = s.doc().ok()?;
    let g = st.doc.ruler_guide(st.selection.key_guide?).filter(|g| g.slant().is_none())?;
    (align_to(s, p) == Some("key")).then_some((g.pos, g.vertical))
}

/// Where Align puts the objects, `r`, and the axes it moves them along (x, y): a key guide gives
/// the line across its axis only (a vertical guide fixes x, a horizontal one y), so the other
/// axis stays as it is.
fn align_reference(s: &Session, p: &Value, ids: &[NodeId], m: Measure, own: Option<Rect>) -> Result<(Rect, bool, bool)> {
    if let Some((pos, vertical)) = key_guide(s, p) {
        return Ok((Rect::new(pos, pos, pos, pos), vertical, !vertical));
    }
    let r = match own {
        Some(b) if align_to(s, p) != Some("artboard") => b,
        _ => reference_rect(s, p, ids, m)?,
    };
    Ok((r, true, true))
}

/// Bounds of the selected ruler guides (each guide is a zero-thickness line), for Align to
/// Selection when no objects are selected.
fn selected_guides_bounds(st: &crate::DocState) -> Option<Rect> {
    st.selection.guides.iter().filter_map(|&i| st.doc.ruler_guide(i).filter(|g| g.slant().is_none())).fold(None, |acc: Option<Rect>, g| {
        let r = if g.vertical { Rect::new(g.pos, 0.0, g.pos, 0.0) } else { Rect::new(0.0, g.pos, 0.0, g.pos) };
        Some(acc.map(|a| a.union(r)).unwrap_or(r))
    })
}

fn reference_rect(s: &Session, p: &Value, ids: &[NodeId], m: Measure) -> Result<Rect> {
    let st = s.doc()?;
    match align_to(s, p) {
        Some("artboard") => {
            let b = m.bounds(&st.doc, ids).or_else(|| ids.is_empty().then(|| selected_guides_bounds(st)).flatten()).unwrap_or_default();
            // Align to Artboard uses artboard `artboard` (the app passes the active one). Without
            // it, or with an index the document doesn't have, it uses the artboard under the center
            // of the selection, or the first one when no artboard is there.
            let named = p.get("artboard").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).and_then(|i| st.doc.artboards.get(i));
            let i = st.doc.artboard_at(b.center()).unwrap_or(0);
            Ok(named.or(st.doc.artboards.get(i)).map(|a| a.rect).unwrap_or(b))
        }
        Some("key") => {
            let k = st.selection.key.ok_or_else(|| EngineError::Other("no key object".into()))?;
            m.of(&st.doc, k).ok_or(EngineError::NoNode(k))
        }
        _ => {
            if ids.is_empty() {
                selected_guides_bounds(st).ok_or_else(|| EngineError::Other("nothing to align".into()))
            } else {
                m.bounds(&st.doc, ids).ok_or_else(|| EngineError::Other("nothing to align".into()))
            }
        }
    }
}

/// Returns the artboard for `to: "artboard"` of `object.distribute` and `object.distributeSpacing`
/// (command `cmd`), the same artboard as `object.align` uses ([`reference_rect`]). It returns
/// `None` for the other choices. A `to` outside the choices is an error. Both commands call it
/// before they space selected anchor points, and they space those points without the artboard.
fn distribute_to(s: &Session, p: &Value, ids: &[NodeId], m: Measure, cmd: &str) -> Result<Option<Rect>> {
    match choice(p, cmd, "to", &["selection", "artboard", "key"])? {
        Some("artboard") => reference_rect(s, p, ids, m).map(Some),
        _ => Ok(None),
    }
}

/// Returns the selected root (one of `ids`) that is the key object or contains it, such as the
/// compound path or selected group the key is in. Align to the key object, and Distribute and
/// Distribute Spacing with a spacing, keep it in place.
fn key_root(s: &Session, ids: &[NodeId]) -> Option<NodeId> {
    let st = s.doc().ok()?;
    let ancestry = st.doc.ancestry(st.selection.key?)?;
    ids.iter().copied().find(|id| ancestry.contains(id))
}

pub(super) fn align(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    let m = measure(s, p, "object.align")?;
    let (h, v) = direction(p, "object.align")?;
    let to = choice(p, "object.align", "to", &["selection", "artboard", "key", "auto"])?;
    let optical = optical_enabled(p, "object.align")?;
    check_switches(p, &["patterns", "optical"], "object.align")?;
    check_numbers(p, &["artboard"], "object.align")?;
    if h.is_none() && v.is_none() {
        return Err(bad("object.align", "give horizontal or vertical"));
    }
    check_key_guide(s, p, "object.align")?;
    if optical {
        return align_optical(s, p, &ids, h, v);
    }
    // Resolve only the explicit automatic target at this step, without changing the caller's
    // parameters or selection. The existing reference/anchor/guide paths receive a concrete target.
    let automatic_params = if to == Some("auto") {
        let selection = &s.doc()?.selection;
        let to = if selection.has_key() {
            "key"
        } else if selection.anchors.is_empty() && selection.len() == 1 {
            "artboard"
        } else {
            "selection"
        };
        let Some(mut params) = p.as_object().cloned() else {
            return Err(bad("object.align", "expected an object of align parameters"));
        };
        params.insert("to".into(), Value::String(to.into()));
        Some(Value::Object(params))
    } else {
        None
    };
    let p = automatic_params.as_ref().unwrap_or(p);
    // Direct-selected points, or whole paths with a preserved key anchor, align as points.
    if has_selected_points(s.doc()?) {
        return align_anchors(s, p, &ids, m, (h, v));
    }
    let (r, along_x, along_y) = align_reference(s, p, &ids, m, None)?;
    let (h, v) = (h.filter(|_| along_x), v.filter(|_| along_y));
    let key = key_root(s, &ids);
    let moves: Vec<(NodeId, Vec2)> = {
        let d = &s.doc()?.doc;
        items_bounds(d, &ids, m)
            .into_iter()
            .filter(|(id, _)| Some(*id) != key || align_to(s, p) != Some("key"))
            .map(|(id, b)| {
                let dx = match h {
                    Some("left") => r.x0 - b.x0,
                    Some("center") => r.center().x - b.center().x,
                    Some("right") => r.x1 - b.x1,
                    _ => 0.0,
                };
                let dy = match v {
                    Some("top") => r.y0 - b.y0,
                    Some("center") => r.center().y - b.center().y,
                    Some("bottom") => r.y1 - b.y1,
                    _ => 0.0,
                };
                (id, Vec2::new(dx, dy))
            })
            .collect()
    };
    let guides = guide_moves(s, p, r, h, v)?;
    apply_moves(s, "Align", p, &ids, &moves, &guides)
}

/// The selected ruler guides that Align moves, and where: a vertical guide goes to the left edge,
/// centre or right edge of `r` that `h` names, a horizontal one to the top, centre or bottom that
/// `v` names. Align to the key object (or key guide) moves them too, and the key guide stays put.
/// Align to the artboard moves them (#3463). Align to the selection moves them when only guides are
/// selected; with objects in the selection they stay put.
fn guide_moves(s: &Session, p: &Value, r: Rect, h: Option<&str>, v: Option<&str>) -> Result<Vec<(NodeId, f64)>> {
    let st = s.doc()?;
    let to = align_to(s, p);
    let move_guides = match to {
        Some("key" | "artboard") => true,
        Some("selection") => st.selection.is_empty(),
        _ => false,
    };
    if !move_guides {
        return Ok(vec![]);
    }
    let at = |vertical: bool| match (vertical, h, v) {
        (true, Some("left"), _) => Some(r.x0),
        (true, Some("center"), _) => Some(r.center().x),
        (true, Some("right"), _) => Some(r.x1),
        (false, _, Some("top")) => Some(r.y0),
        (false, _, Some("center")) => Some(r.center().y),
        (false, _, Some("bottom")) => Some(r.y1),
        _ => None,
    };
    let skip_key = to == Some("key");
    Ok(st
        .selection
        .guides
        .iter()
        .filter(|&&i| !skip_key || Some(i) != st.selection.key_guide)
        .filter_map(|&i| Some((i, at(st.doc.ruler_guide(i).filter(|g| g.slant().is_none())?.vertical)?)))
        .collect())
}

/// The key anchor ([`vectorcraft_doc::Selection::key_anchor`]) when Align and Distribute act on the
/// selected anchor points and align to the key ([`align_to`]): the path and the point.
fn key_anchor(s: &Session, p: &Value) -> Option<(NodeId, (usize, usize))> {
    (align_to(s, p) == Some("key")).then(|| s.doc().ok()?.selection.key_anchor).flatten()
}

/// Where the key anchor of [`key_anchor`] is.
fn key_anchor_point(s: &Session, p: &Value) -> Option<Point> {
    key_anchor(s, p)?;
    let st = s.doc().ok()?;
    st.selection.key_anchor_point(&st.doc)
}

/// The key object, or the selected group or compound path that contains it, when Align and
/// Distribute act on the selected anchor points and keep it in place: when they align to the key
/// ([`align_to`]), or with the spacing of a Distribute command (`spaced`).
fn key_object(s: &Session, p: &Value, spaced: bool) -> Option<NodeId> {
    if key_anchor_point(s, p).is_some() {
        return None;
    }
    let st = s.doc().ok()?;
    let ancestry = st.doc.ancestry(st.selection.key?)?;
    let kept = ancestry.into_iter().find(|id| st.selection.contains(*id) && st.doc.node(*id).is_some_and(|n| !n.is_layer()))?;
    (spaced || align_to(s, p) == Some("key")).then_some(kept)
}

/// The selected anchor points of the paths that are not `key` ([`key_object`]) or inside it, so
/// that it keeps its place and its shape.
fn anchors_beside_key(s: &Session, key: Option<NodeId>) -> Result<crate::cmd::path::AnchorTargets> {
    let mut targets = crate::cmd::path::anchor_targets(s)?;
    if let Some(n) = key.and_then(|k| s.doc().ok()?.doc.node(k)) {
        let mut inside = std::collections::HashSet::new();
        n.walk(&mut |c| {
            inside.insert(c.id);
        });
        targets.retain(|(id, _)| !inside.contains(id));
    }
    Ok(targets)
}

/// [`align`] of the selected anchor points (whole paths among them give all theirs): each point
/// moves to the edge or centre of the points' bounds, of the artboard with Align To Artboard, or of
/// the key object (measured by `m`) or to the key anchor when aligning to it. The key object's own
/// points stay where they are. Pixel snapping can move a key anchor on a newly straight segment.
fn align_anchors(s: &mut Session, p: &Value, ids: &[NodeId], m: Measure, (h, v): (Option<&str>, Option<&str>)) -> Result<Value> {
    let key = key_object(s, p, false);
    let targets = anchors_beside_key(s, key)?;
    let d = &s.doc()?.doc;
    let pts: Vec<Point> = targets
        .iter()
        .flat_map(|(id, refs)| refs.iter().filter_map(move |(si, ai)| d.node(*id)?.path_data()?.subpaths.get(*si)?.anchors.get(*ai).map(|a| a.p)))
        .collect();
    let Some(bounds) = pts.iter().skip(1).fold(pts.first().map(|q| Rect::from_points(*q, *q)), |b, q| b.map(|b| b.union_pt(*q))) else {
        return ok();
    };
    // Aligning to the key, the points go to the key object or the key anchor, which stays where it
    // is (a key guide lines them up on it).
    let (m, own) = match key {
        Some(_) => (m, None),
        None => (Measure::default(), Some(key_anchor_point(s, p).map_or(bounds, |k| Rect::from_points(k, k)))),
    };
    let (r, along_x, along_y) = align_reference(s, p, ids, m, own)?;
    let (h, v) = (h.filter(|_| along_x), v.filter(|_| along_y));
    let target = |q: Point| {
        let x = match h {
            Some("left") => r.x0,
            Some("center") => r.center().x,
            Some("right") => r.x1,
            _ => q.x,
        };
        let y = match v {
            Some("top") => r.y0,
            Some("center") => r.center().y,
            Some("bottom") => r.y1,
            _ => q.y,
        };
        Point::new(x, y)
    };
    if pts.iter().all(|q| {
        let dv = target(*q) - *q;
        dv.x.abs() <= 1e-9 && dv.y.abs() <= 1e-9
    }) {
        return ok();
    }
    s.edit("Align", |d, _| {
        for (id, refs) in &targets {
            let unchanged = d.node(*id).and_then(|n| n.path_data()).is_some_and(|path| {
                refs.iter().all(|&(si, ai)| path.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)).is_none_or(|a| target(a.p) == a.p))
            });
            if unchanged {
                continue;
            }
            let path = crate::cmd::path::path_mut(d, *id)?;
            for &(si, ai) in refs {
                if let Some(a) = path.anchor_mut(si, ai) {
                    a.translate(target(a.p) - a.p);
                }
            }
            snap_anchor_path(d, *id);
        }
        Ok(())
    })?;
    ok()
}

/// Distribute needs two or more objects and ruler guides, or anchor points selected with Direct
/// Selection (they may all be on one path).
pub(super) fn can_distribute(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|st| has_selected_points(st) || st.selection.len() + st.selection.guides.len() >= 2) { Ok(()) } else { has_multi(s) }
}

/// What Distribute and Distribute Spacing space: a selected object, or a selected ruler guide
/// across the axis (#1597), which has no size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Spaced {
    Object(NodeId),
    Guide(NodeId),
}

/// The selected objects `ids` with their bounds (measured by `m`), and the selected
/// ruler guides across the axis (vertical ones when `horiz`) with their line as their bounds.
/// Guides along the axis are left out, so they stay where they are.
fn spaced_items(s: &Session, ids: &[NodeId], m: Measure, horiz: bool) -> Result<Vec<(Spaced, Rect)>> {
    let st = s.doc()?;
    let objects = items_bounds(&st.doc, ids, m).into_iter().map(|(id, r)| (Spaced::Object(id), r));
    let guides = st.selection.guides.iter().filter_map(|&i| {
        let g = st.doc.ruler_guide(i).filter(|g| g.vertical == horiz && g.slant().is_none())?;
        Some((Spaced::Guide(i), Rect::new(g.pos, g.pos, g.pos, g.pos)))
    });
    Ok(objects.chain(guides).collect())
}

/// The index in `items` of what Distribute and Distribute Spacing keep in place with a spacing:
/// the selected root that is the key object or contains it ([`key_root`]), or the key guide when
/// aligning to the key (#2143).
fn spaced_key(s: &Session, p: &Value, ids: &[NodeId], items: &[(Spaced, Rect)]) -> Option<usize> {
    let key = match key_root(s, ids) {
        Some(id) => Spaced::Object(id),
        None => key_guide(s, p).and(s.doc().ok()?.selection.key_guide).map(Spaced::Guide)?,
    };
    items.iter().position(|(it, _)| *it == key)
}

/// Whether the key is a guide along the axis (a horizontal guide for a horizontal distribution),
/// aligning to the key. It has no line there, so a spacing from it leaves everything where it
/// is, as Align does.
fn key_guide_along(s: &Session, p: &Value, horiz: bool) -> bool {
    key_guide(s, p).is_some_and(|(_, vertical)| vertical != horiz)
}

/// Moves each of `deltas` that far along the axis (x when `horiz`) as undo step `label`, as
/// [`apply_moves`] does: an object by that offset, a ruler guide to its new position.
fn apply_spaced(s: &mut Session, label: &str, p: &Value, ids: &[NodeId], horiz: bool, deltas: &[(Spaced, f64)]) -> Result<Value> {
    let along = |d: f64| if horiz { Vec2::new(d, 0.0) } else { Vec2::new(0.0, d) };
    let (mut moves, mut guides) = (vec![], vec![]);
    let d = &s.doc()?.doc;
    for &(it, delta) in deltas {
        match it {
            Spaced::Object(id) => moves.push((id, along(delta))),
            Spaced::Guide(i) => guides.extend(d.ruler_guide(i).map(|g| (i, g.pos + delta))),
        }
    }
    apply_moves(s, label, p, ids, &moves, &guides)
}

/// What Distribute and Distribute Spacing of the selected anchor points keep in place.
#[derive(Clone, Copy)]
enum AnchorsKey {
    /// The key anchor: a point of a path.
    Point(NodeId, (usize, usize)),
    /// The key object, with its start and size along the axis when spacing is given.
    Object(NodeId, Option<(f64, f64)>),
}

/// The key of [`distribute_anchors`]: the key object ([`key_object`]) or the key anchor. With
/// `spacing`, `span` gives the key object's start and size along the axis from its bounds (measured
/// by `m`), and a key object with no bounds is an error.
fn anchors_key(s: &Session, p: &Value, spacing: Option<f64>, m: Measure, span: impl Fn(&Rect) -> (f64, f64)) -> Result<Option<AnchorsKey>> {
    let Some(id) = key_object(s, p, spacing.is_some()) else {
        return Ok(key_anchor(s, p).map(|(id, r)| AnchorsKey::Point(id, r)));
    };
    let geometry = if spacing.is_some() {
        let bounds = m.of(&s.doc()?.doc, id).ok_or(EngineError::NoNode(id))?;
        Some(span(&bounds))
    } else {
        None
    };
    Ok(Some(AnchorsKey::Object(id, geometry)))
}

/// What [`distribute_anchors`] spaces along its axis: a selected anchor point, or the key object
/// (no `anchor`). `at` is where it starts.
struct Spot {
    anchor: Option<(NodeId, (usize, usize))>,
    at: f64,
    size: f64,
}

/// [`distribute`] and [`distribute_spacing`] of the selected anchor points (whole paths among them
/// give all theirs): the points between the first and the last along the axis are spaced evenly,
/// or `gap` apart from the first. Without a gap, a key anchor fixes its rank in that evenly
/// spaced sequence: the step is the original span divided by the number of intervals.
/// With a gap and a `key`, the key stays where it is and the points
/// are placed in their original order along the axis, stepping outward for a positive gap and
/// across the reference for a negative gap. A key object's own points
/// stay where they are when it is the `key`, and the other points are spaced without them. A point
/// has no size; the chosen edge or center matters only with a key object and a gap.
fn distribute_anchors(s: &mut Session, label: &str, horiz: bool, gap: Option<f64>, key: Option<AnchorsKey>) -> Result<Value> {
    let targets = anchors_beside_key(s, key.and_then(|k| if let AnchorsKey::Object(id, ..) = k { Some(id) } else { None }))?;
    let d = &s.doc()?.doc;
    let along = |q: Point| if horiz { q.x } else { q.y };
    let mut items: Vec<Spot> = targets
        .iter()
        .flat_map(|(id, refs)| {
            refs.iter().filter_map(move |&(si, ai)| {
                let at = along(d.node(*id)?.path_data()?.subpaths.get(si)?.anchors.get(ai)?.p);
                Some(Spot { anchor: Some((*id, (si, ai))), at, size: 0.0 })
            })
        })
        .collect();
    let mut fixed = None;
    match key {
        Some(AnchorsKey::Object(_, Some((at, size)))) => items.push(Spot { anchor: None, at, size }),
        Some(AnchorsKey::Point(id, r)) => fixed = Some((id, r)),
        _ => {}
    }
    items.sort_by(|a, b| a.at.total_cmp(&b.at));
    let (Some(first), Some(last)) = (items.first().map(|q| q.at), items.last().map(|q| q.at)) else {
        return ok();
    };
    let n = items.len();
    // Two points are the ends already; with a gap the second is placed from the first.
    if n < if gap.is_some() { 2 } else { 3 } {
        return ok();
    }
    // With a key anchor, its rank fixes the sequence origin, with or without a gap.
    let starts: Vec<f64> = match gap {
        None => {
            let step = (last - first) / (n - 1) as f64;
            let origin = fixed.and_then(|key| items.iter().position(|q| q.anchor == Some(key))).map_or(first, |i| items[i].at - step * i as f64);
            (0..n).map(|i| origin + step * i as f64).collect()
        }
        Some(gap) => {
            let from = items.iter().position(|q| q.anchor.is_none() || q.anchor == fixed).unwrap_or(0);
            let mut starts: Vec<f64> = items.iter().map(|q| q.at).collect();
            for i in from + 1..n {
                starts[i] = starts[i - 1] + items[i - 1].size + gap;
            }
            for i in (0..from).rev() {
                starts[i] = starts[i + 1] - gap - items[i].size;
            }
            starts
        }
    };
    // Excluding the fixed point also avoids a small delta from subtracting and adding its rank offset.
    let moves: Vec<(NodeId, usize, usize, f64)> = items
        .iter()
        .zip(starts)
        .filter(|(q, _)| q.anchor != fixed)
        .filter_map(|(q, to)| q.anchor.map(|(id, (si, ai))| (id, si, ai, to - q.at)))
        .collect();
    if moves.iter().all(|m| m.3.abs() <= 1e-9) {
        return ok();
    }
    s.edit(label, |d, _| {
        for &(id, si, ai, delta) in &moves {
            if delta == 0.0 {
                continue;
            }
            if let Some(a) = crate::cmd::path::path_mut(d, id)?.anchor_mut(si, ai) {
                a.translate(if horiz { Vec2::new(delta, 0.0) } else { Vec2::new(0.0, delta) });
            }
        }
        for (id, _) in &targets {
            snap_anchor_path(d, *id);
        }
        Ok(())
    })?;
    ok()
}

/// After anchors of path `id` moved: snap the path, or the compound path that holds it, to the
/// pixel grid again when it is pixel-aligned.
fn snap_anchor_path(d: &mut Document, id: NodeId) {
    let top = crate::cmd::path::compound_or_self(d, id);
    if let Some(n) = d.node_mut(top) {
        super::pixelgrid::snap_if_aligned(n);
    }
}

pub(super) fn distribute(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &["patterns"], "object.distribute")?;
    check_numbers(p, &["artboard"], "object.distribute")?;
    let ids = selected_roots(s)?;
    let m = measure(s, p, "object.distribute")?;
    let board = distribute_to(s, p, &ids, m, "object.distribute")?;
    let spacing = spacing(p, "object.distribute")?;
    let (horiz, key): (bool, fn(&Rect, bool) -> f64) = match direction(p, "object.distribute")? {
        (Some(h), _) => (
            true,
            match h {
                "left" => |r: &Rect, _| r.x0,
                "right" => |r: &Rect, _| r.x1,
                _ => |r: &Rect, _| r.center().x,
            },
        ),
        (_, Some(v)) => (
            false,
            match v {
                "top" => |r: &Rect, _| r.y0,
                "bottom" => |r: &Rect, _| r.y1,
                _ => |r: &Rect, _| r.center().y,
            },
        ),
        _ => return Err(bad("object.distribute", "give horizontal or vertical")),
    };
    // Anchor points selected with Direct Selection are distributed themselves, as Align aligns them;
    // with a key object or a key anchor, a spacing places them from it.
    if has_selected_points(s.doc()?) {
        let fixed = anchors_key(s, p, spacing, m, |r| (key(r, horiz), 0.0))?;
        return distribute_anchors(s, "Distribute", horiz, spacing.filter(|_| fixed.is_some()), fixed);
    }
    if spacing.is_some() {
        check_key_guide(s, p, "object.distribute")?;
    }
    // The selected guides across the axis are spaced with the objects (#1597). A guide has no
    // size, so its left edge, center and right edge are all its line.
    let mut items = spaced_items(s, &ids, m, horiz)?;
    items.sort_by(|a, b| key(&a.1, horiz).total_cmp(&key(&b.1, horiz)));
    let n = items.len();
    if spacing.is_some() && key_guide_along(s, p, horiz) {
        return ok();
    }
    // With a spacing, the key object (or the compound path or selected group it is in) or the key
    // guide stays where it is, and the lines are placed `spacing` apart, outward from its line, in
    // their order. Without a key the spacing is not used. `from_key` is the key's index in
    // `items` and the spacing.
    let from_key = spacing.zip(spaced_key(s, p, &ids, &items)).map(|(g, k)| (k, g));
    // Two items are enough on an artboard, where they go to its edges, and when they are spaced
    // from a key.
    if n < 2 || (n < 3 && board.is_none() && from_key.is_none()) {
        return ok();
    }
    let (first_box, last_box) = (&items[0].1, &items[n - 1].1);
    // `first` and `last` are the lines that the first and last items end on. Without an artboard
    // the first and last items stay where they are. On an artboard the first item moves until
    // its left (top) edge is on the artboard's left (top) edge, and the last item moves until its
    // right (bottom) edge is on the artboard's right (bottom) edge.
    let (first, last) = match board {
        Some(r) if horiz => (key(first_box, horiz) + r.x0 - first_box.x0, key(last_box, horiz) + r.x1 - last_box.x1),
        Some(r) => (key(first_box, horiz) + r.y0 - first_box.y0, key(last_box, horiz) + r.y1 - last_box.y1),
        None => (key(first_box, horiz), key(last_box, horiz)),
    };
    let deltas: Vec<(Spaced, f64)> = items
        .iter()
        .enumerate()
        .map(|(i, (it, r))| {
            let target = match from_key {
                Some((k, g)) => key(&items[k].1, horiz) + g * (i as f64 - k as f64),
                None => first + (last - first) * i as f64 / (n - 1) as f64,
            };
            (*it, target - key(r, horiz))
        })
        .collect();
    apply_spaced(s, "Distribute", p, &ids, horiz, &deltas)
}

pub(super) fn distribute_spacing(s: &mut Session, p: &Value) -> Result<Value> {
    let optical = optical_enabled(p, "object.distributeSpacing")?;
    check_switches(p, &["patterns", "optical"], "object.distributeSpacing")?;
    check_numbers(p, &["artboard"], "object.distributeSpacing")?;
    let ids = selected_roots(s)?;
    let horiz = choice(p, "object.distributeSpacing", "axis", &["horizontal", "vertical"])? != Some("vertical");
    let m = measure(s, p, "object.distributeSpacing")?;
    let board = distribute_to(s, p, &ids, m, "object.distributeSpacing")?;
    let spacing = spacing(p, "object.distributeSpacing")?;
    if has_selected_points(s.doc()?) {
        if optical {
            return Err(EngineError::Other("optical spacing requires whole objects without selected anchors".into()));
        }
        let key = anchors_key(s, p, spacing, m, |r| if horiz { (r.x0, r.width()) } else { (r.y0, r.height()) })?;
        return distribute_anchors(s, "Distribute Spacing", horiz, spacing, key);
    }
    if spacing.is_some() {
        check_key_guide(s, p, "object.distributeSpacing")?;
    }
    // The selected guides across the axis are spaced with the objects, as items with no size (#1597).
    let mut items = spaced_items(s, &ids, m, horiz)?;
    items.sort_by(|a, b| if horiz { a.1.x0.total_cmp(&b.1.x0) } else { a.1.y0.total_cmp(&b.1.y0) });
    if optical {
        if board.is_some() {
            return Err(EngineError::Other("optical spacing does not support Align to Artboard".into()));
        }
        if spacing.is_none_or(|gap| gap < 0.0) {
            return Err(EngineError::Other("optical spacing requires a non-negative `spacing` value".into()));
        }
        if !s.doc()?.selection.guides.is_empty() {
            return Err(EngineError::Other("optical spacing does not support selected guides".into()));
        }
        if s.doc()?.selection.key_guide.is_some() {
            return Err(EngineError::Other("optical spacing does not support a key guide".into()));
        }
        return distribute_optical_spacing(s, p, &ids, horiz, spacing.unwrap_or_default());
    }
    if spacing.is_some() && key_guide_along(s, p, horiz) {
        return ok();
    }
    let n = items.len();
    let &[(_, first), .., (_, last)] = items.as_slice() else {
        // Selected guides along the axis have nothing to space.
        return if s.doc()?.selection.guides.is_empty() { Err(EngineError::Other("select two or more objects to distribute".into())) } else { ok() };
    };
    let size = |r: &Rect| if horiz { r.width() } else { r.height() };
    let start = |r: &Rect| if horiz { r.x0 } else { r.y0 };
    // The items start at `lo`, and without a spacing the last one ends at `hi`. These are the
    // first item's left (top) edge and the last one's right (bottom) edge, or the artboard's
    // edges with Align to Artboard and no spacing.
    let (lo, hi) = match board.filter(|_| spacing.is_none()) {
        Some(r) if horiz => (r.x0, r.x1),
        Some(r) => (r.y0, r.y1),
        None if horiz => (first.x0, last.x1),
        None => (first.y0, last.y1),
    };
    let gap = match spacing {
        Some(g) => g,
        None => (hi - lo - items.iter().map(|i| size(&i.1)).sum::<f64>()) / (n - 1) as f64,
    };
    let mut pos = lo;
    let mut deltas = vec![];
    for (it, r) in &items {
        deltas.push((*it, pos - start(r)));
        pos += size(r) + gap;
    }
    // With a spacing the key stays where it is: the key object, with the compound path or
    // selected group it is in, or the key guide (#2143). The others are spaced from it.
    let fixed = spacing.and_then(|_| spaced_key(s, p, &ids, &items)).and_then(|k| deltas.get(k)).map_or(0.0, |k| k.1);
    let deltas: Vec<(Spaced, f64)> = deltas.into_iter().map(|(it, d)| (it, d - fixed)).collect();
    apply_spaced(s, "Distribute Spacing", p, &ids, horiz, &deltas)
}

fn distribute_optical_spacing(s: &mut Session, p: &Value, ids: &[NodeId], horiz: bool, gap: f64) -> Result<Value> {
    let mut items = {
        let st = s.doc()?;
        optical_items(&st.doc, ids)?
    };
    let along_start = |shape: &effects::optical::Silhouette| if horiz { shape.bounds.x0 } else { shape.bounds.y0 };
    items.sort_by(|(a_id, a), (b_id, b)| along_start(a).total_cmp(&along_start(b)).then(a_id.cmp(b_id)));
    if items.len() < 2 {
        return Err(EngineError::Other("select two or more filled objects to optical-space".into()));
    }
    let key = key_root(s, ids);
    let key_index = key.and_then(|id| items.iter().position(|(object, _)| *object == id));
    let mut placed: Vec<_> = items.iter().map(|(_, shape)| shape.clone()).collect();
    let shifts = optical_spacing_shifts(&mut placed, horiz, gap, key_index)
        .ok_or_else(|| EngineError::Other("optical spacing could not find a finite contour clearance".into()))?;
    let moves: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, (id, _))| {
            let delta = shifts[i];
            (delta.abs() > 1e-9).then_some((*id, if horiz { Vec2::new(delta, 0.0) } else { Vec2::new(0.0, delta) }))
        })
        .collect();
    apply_moves(s, "Optical Spacing", p, ids, &moves, &[])
}

/// Plans absolute translations against the already placed neighbor. Each right-hand silhouette
/// approaches from the outside of the ordered sequence. The furthest blocked endpoint across all
/// placed silhouettes keeps the plan outside disconnected interior pockets.
fn optical_spacing_shifts(shapes: &mut [effects::optical::Silhouette], horiz: bool, gap: f64, key: Option<usize>) -> Option<Vec<f64>> {
    if shapes.len() < 2 || key.is_some_and(|k| k >= shapes.len()) || !gap.is_finite() || gap < 0.0 {
        return None;
    }
    let mut shifts = vec![0.0; shapes.len()];
    let mut placed = vec![false; shapes.len()];
    let anchor = key.unwrap_or(0);
    placed[anchor] = true;
    let mut geometry_work = 0usize;
    for i in (anchor + 1)..shapes.len() {
        let obstacles = placed_silhouettes(shapes, &placed);
        let delta = optical_place_from_outside(&shapes[i], &obstacles, i - 1, horiz, gap, false, &mut geometry_work)?;
        shifts[i] = delta;
        translate_silhouette(&mut shapes[i], horiz, delta);
        placed[i] = true;
    }
    for i in (0..anchor).rev() {
        let obstacles = placed_silhouettes(shapes, &placed);
        let delta = -optical_place_from_outside(&shapes[i], &obstacles, i + 1, horiz, gap, true, &mut geometry_work)?;
        shifts[i] = delta;
        translate_silhouette(&mut shapes[i], horiz, delta);
        placed[i] = true;
    }
    Some(shifts)
}

const MAX_OPTICAL_GEOMETRY_WORK: usize = 4_000_000;
const OPTICAL_PLACEMENT_EPSILON: f64 = 1e-9;

fn placed_silhouettes<'a>(shapes: &'a [effects::optical::Silhouette], placed: &[bool]) -> Vec<(usize, &'a effects::optical::Silhouette)> {
    shapes.iter().zip(placed).enumerate().filter_map(|(index, (shape, placed))| (*placed).then_some((index, shape))).collect()
}

/// Chooses the first right-side placement after every already placed obstacle. The segment
/// difference solver returns each pair's exterior-most clearance endpoint, so disconnected safe
/// pockets inside those intervals are not selected. Immediate neighbors get the requested gap;
/// other objects only forbid filled overlap.
fn optical_place_from_outside(
    candidate: &effects::optical::Silhouette,
    obstacles: &[(usize, &effects::optical::Silhouette)],
    neighbor: usize,
    horiz: bool,
    gap: f64,
    reverse: bool,
    geometry_work: &mut usize,
) -> Option<f64> {
    if obstacles.is_empty() {
        return None;
    }
    let start = |shape: &effects::optical::Silhouette| match (horiz, reverse) {
        (true, false) => shape.bounds.x0,
        (false, false) => shape.bounds.y0,
        (true, true) => -shape.bounds.x1,
        (false, true) => -shape.bounds.y1,
    };
    let mut delta = obstacles.iter().map(|(_, shape)| start(shape)).max_by(f64::total_cmp)? - start(candidate);
    for (index, obstacle) in obstacles {
        let clearance = if *index == neighbor { gap } else { 0.0 };
        let clearance = clearance.max(OPTICAL_PLACEMENT_EPSILON);
        charge_optical_geometry_work(obstacle, candidate, *index == neighbor, geometry_work)?;
        let endpoint = optical_blocked_endpoint(obstacle, candidate, horiz, reverse, clearance)?;
        delta = delta.max(endpoint);
    }
    let mut placed = candidate.clone();
    translate_silhouette(&mut placed, horiz, if reverse { -delta } else { delta });
    for (index, obstacle) in obstacles {
        if effects::optical::filled_overlap(obstacle, &placed) {
            return None;
        }
        if *index == neighbor && effects::optical::contour_distance(obstacle, &placed) + OPTICAL_PLACEMENT_EPSILON < gap {
            return None;
        }
    }
    Some(delta)
}

fn optical_blocked_endpoint(
    obstacle: &effects::optical::Silhouette,
    candidate: &effects::optical::Silhouette,
    horiz: bool,
    reverse: bool,
    gap: f64,
) -> Option<f64> {
    let mut endpoint = f64::NEG_INFINITY;
    for a in &obstacle.contours {
        for a_segment in a.windows(2) {
            for b in &candidate.contours {
                for b_segment in b.windows(2) {
                    endpoint = endpoint.max(super::super::stepandrepeat::segment_pair_outward(
                        a_segment[0],
                        a_segment[1],
                        b_segment[0],
                        b_segment[1],
                        horiz,
                        reverse,
                        gap,
                    )?);
                }
            }
        }
    }
    Some(endpoint)
}

fn charge_optical_geometry_work(
    obstacle: &effects::optical::Silhouette,
    candidate: &effects::optical::Silhouette,
    is_neighbor: bool,
    work: &mut usize,
) -> Option<()> {
    let edges = |shape: &effects::optical::Silhouette| shape.contours.iter().map(|contour| contour.len().saturating_sub(1)).sum::<usize>();
    let pair_work = edges(obstacle).checked_mul(edges(candidate))?.checked_mul(if is_neighbor { 3 } else { 2 })?;
    *work = (*work).checked_add(pair_work)?;
    (*work <= MAX_OPTICAL_GEOMETRY_WORK).then_some(())
}

fn translate_silhouette(shape: &mut effects::optical::Silhouette, horiz: bool, delta: f64) {
    for contour in &mut shape.contours {
        for point in contour {
            if horiz { point.x += delta } else { point.y += delta }
        }
    }
    shape.centroid =
        if horiz { Point::new(shape.centroid.x + delta, shape.centroid.y) } else { Point::new(shape.centroid.x, shape.centroid.y + delta) };
    shape.bounds = if horiz {
        Rect::new(shape.bounds.x0 + delta, shape.bounds.y0, shape.bounds.x1 + delta, shape.bounds.y1)
    } else {
        Rect::new(shape.bounds.x0, shape.bounds.y0 + delta, shape.bounds.x1, shape.bounds.y1 + delta)
    };
}

#[cfg(test)]
mod optical_spacing_tests {
    use super::{Point, Rect, effects, optical_spacing_shifts};
    use craft_geom::FillRule;
    use effects::optical::{Silhouette, contour_distance, filled_overlap};

    fn shape(contours: Vec<Vec<(f64, f64)>>, fill_rule: FillRule) -> Silhouette {
        let contours: Vec<Vec<_>> = contours.into_iter().map(|contour| contour.into_iter().map(|(x, y)| Point::new(x, y)).collect()).collect();
        let points: Vec<_> = contours.iter().flatten().copied().collect();
        let (x0, x1) = (points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min), points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max));
        let (y0, y1) = (points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min), points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max));
        Silhouette { contours, fill_rule, area: 1.0, centroid: Point::new((x0 + x1) / 2.0, (y0 + y1) / 2.0), bounds: Rect::new(x0, y0, x1, y1) }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Silhouette {
        shape(vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]], FillRule::NonZero)
    }

    fn unit_rect(x: f64) -> Silhouette {
        rect(x, 0.0, x + 1.0, 1.0)
    }

    #[test]
    fn optical_spacing_closes_wide_gaps_once_with_and_without_key() {
        let mut selection = [unit_rect(0.0), unit_rect(1.0), unit_rect(4.0), unit_rect(8.0)];
        let selected = optical_spacing_shifts(&mut selection, true, 0.25, None).unwrap();
        assert_eq!(selected, [0.0, 0.25, -1.5, -4.25]);
        assert_eq!(selection.iter().map(|shape| shape.bounds.x0).collect::<Vec<_>>(), [0.0, 1.25, 2.5, 3.75]);

        let mut keyed = [unit_rect(0.0), unit_rect(1.0), unit_rect(4.0), unit_rect(8.0)];
        let key_positions = optical_spacing_shifts(&mut keyed, true, 0.25, Some(1)).unwrap();
        assert_eq!(key_positions, [-0.25, 0.0, -1.75, -4.5]);
        assert_eq!(keyed.iter().map(|shape| shape.bounds.x0).collect::<Vec<_>>(), [-0.25, 1.0, 2.25, 3.5]);
        assert_eq!(selected.iter().map(|shape| shape.bounds.width()).collect::<Vec<_>>(), [1.0; 4]);
    }

    #[test]
    fn optical_spacing_places_complementary_triangles_from_contour_edges() {
        let a = shape(vec![vec![(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (0.0, 0.0)]], FillRule::NonZero);
        let b = shape(vec![vec![(0.0, 10.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]], FillRule::NonZero);
        let mut placed = [a, b];
        let shifts = optical_spacing_shifts(&mut placed, true, 1.0, None).unwrap();
        assert!((shifts[1] - 2.0_f64.sqrt()).abs() < 1e-8);
        assert!((contour_distance(&placed[0], &placed[1]) - 1.0).abs() < 1e-8);
        assert!(!filled_overlap(&placed[0], &placed[1]));
    }

    #[test]
    fn optical_spacing_avoids_a_non_neighbor_and_does_not_pack_into_a_hole() {
        let mut separated = [rect(0.0, 0.0, 4.0, 1.0), rect(2.0, 10.0, 3.0, 11.0), rect(3.0, 0.0, 4.0, 1.0)];
        let shifts = optical_spacing_shifts(&mut separated, true, 0.25, None).unwrap();
        assert!((shifts[2] - 1.0).abs() < 1e-8);
        assert!(!filled_overlap(&separated[0], &separated[2]));

        let mut across_key = [rect(0.0, 0.0, 5.0, 1.0), rect(4.0, 10.0, 5.0, 11.0), rect(5.0, 0.0, 6.0, 1.0)];
        let shifts = optical_spacing_shifts(&mut across_key, true, 0.25, Some(1)).unwrap();
        assert!((shifts[0] + 1.0).abs() < 1e-8);
        assert_eq!(shifts[1], 0.0);
        assert!(!filled_overlap(&across_key[0], &across_key[2]));

        let ring = shape(
            vec![
                vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)],
                vec![(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0), (2.0, 2.0)],
            ],
            FillRule::EvenOdd,
        );
        let mut holed = [ring, rect(4.0, 4.0, 5.0, 5.0)];
        let shifts = optical_spacing_shifts(&mut holed, true, 0.25, None).unwrap();
        assert!((shifts[1] - 6.25).abs() < 1e-8);
        assert!(!filled_overlap(&holed[0], &holed[1]));
    }
}
