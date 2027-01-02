use std::borrow::Cow;
use std::sync::{Arc, PoisonError};

use super::contact::{self, Outline, Work};
use super::{
    Affine, Document, EngineError, NodeId, OrientedBox, Point, Rect, Result, Scaling, Session, Value, Vec2, bad, check_numbers, check_switches,
    effects, has_multi, ok, selected_roots, str_param,
};
use super::{optical_center, transform::transform_patterns};
use crate::cmd::edit::outermost;
use crate::cmd::oncanvas::{holding, stored_move};
use crate::interaction::OwnCenters;
use vectorcraft_doc::hit::{drawn_document, drawn_key_transforms, drawn_transform, held_by_placing_blends};
use vectorcraft_doc::{IdMap, IdSet, NodeKind, TextKind, TransformedMasks};
use vectorcraft_render::effects::preview::BrushBoxes;

impl Session {
    /// The bounds of `ids` square to the page, as the Transform panel measures them: with Use Preview
    /// Bounds on, visual bounds as drawn (strokes and geometry effects included, see
    /// [`effects::preview`]), else geometric bounds; with Measure Type by Glyph Bounds on, point
    /// type by the ink of its glyphs ([`Session::bounds_measure`]).
    pub fn transform_bounds(&self, ids: &[NodeId]) -> Option<Rect> {
        effects::preview::page_bounds_readout_with(&self.doc().ok()?.doc, ids, self.bounds_measure()).map(|readout| readout.rect)
    }
    /// [`Session::transform_bounds`] square to the objects' own angle (their rotated bounding
    /// box, see [`Document::oriented_bounds`]).
    pub fn transform_box(&self, ids: &[NodeId]) -> Option<OrientedBox> {
        effects::preview::oriented_bounds_with(&self.doc().ok()?.doc, ids, self.bounds_measure())
    }
    /// [`Session::transform_box`] of `ids` where the canvas shows them: a key that a blend turns or
    /// moves is measured there. The box around the selection and its handles, square to the page
    /// with General › Keep Bounding Box Square to the Page on.
    pub fn shown_box(&self, ids: &[NodeId]) -> Option<OrientedBox> {
        self.drawn_box(ids, self.bounds_measure(), self.prefs.bounding_box_stays_square)
    }
    /// [`Session::shown_box`] at the angle the objects keep, whatever that preference says: the box
    /// that `basis: "box"` names.
    pub fn kept_box(&self, ids: &[NodeId]) -> Option<OrientedBox> {
        self.kept_box_with(ids, self.bounds_measure())
    }
    /// [`Session::kept_box`] measured by `measure` instead of by the preferences.
    pub(crate) fn kept_box_with(&self, ids: &[NodeId], measure: effects::preview::Measure) -> Option<OrientedBox> {
        self.drawn_box(ids, measure, false)
    }
    /// The box of `ids` where the canvas shows them, with `square` square to the page.
    fn drawn_box(&self, ids: &[NodeId], measure: effects::preview::Measure, square: bool) -> Option<OrientedBox> {
        let doc = &self.doc().ok()?.doc;
        let ids = outermost(doc, ids.to_vec());
        let shown = drawn_document(doc, ids.iter().copied());
        effects::preview::box_bounds_with(&shown, &ids, measure, square)
    }
    /// The center of the bounding box of each of `ids`, none inside another, less those without bounds: the box the
    /// canvas shows with the object alone selected ([`Session::shown_box`]), or without `drawn` the box where the
    /// object is stored. The previews of a drag measure the same objects once ([`Interaction::own_centers`]).
    ///
    /// [`Interaction::own_centers`]: crate::Interaction::own_centers
    pub(crate) fn box_centers(&self, ids: &[NodeId], drawn: bool) -> Vec<(NodeId, Point)> {
        let Ok(st) = self.doc() else { return vec![] };
        let (measure, square) = (self.bounds_measure(), self.prefs.bounding_box_stays_square);
        let trim = vectorcraft_doc::stroke_geometry::trim_key();
        let on_baseline = st.interaction.as_ref().filter(|it| Arc::ptr_eq(&it.doc, &st.doc));
        let mut kept = on_baseline.map(|it| it.own_centers.lock().unwrap_or_else(PoisonError::into_inner));
        let same = |known: &&OwnCenters| {
            known.doc.as_ptr() == Arc::as_ptr(&st.doc)
                && known.ids == ids
                && (known.drawn, known.measure, known.square, known.trim) == (drawn, measure, square, trim)
        };
        if let Some(known) = kept.as_ref().and_then(|kept| kept.as_ref()).filter(same) {
            return known.centers.clone();
        }
        let shown = if drawn { drawn_document(&st.doc, ids.iter().copied()) } else { Cow::Borrowed(&*st.doc) };
        let centers: Vec<_> =
            effects::preview::individual_box_bounds_with(&shown, ids, measure, square).map(|(id, bounds)| (id, bounds.center())).collect();
        if let Some(kept) = &mut kept {
            **kept = Some(OwnCenters { doc: Arc::downgrade(&st.doc), ids: ids.to_vec(), drawn, measure, square, trim, centers: centers.clone() });
        }
        centers
    }
    /// The selection's page-aligned bounds used by Transform, Properties, the Control bar and Info,
    /// with a key that a blend turns or moves measured where the canvas shows it. With Direct
    /// Selection, the bounds include the selected anchors and any objects selected whole. Returns
    /// `None` when the selection has no bounds.
    pub fn selection_page_bounds(&self) -> Option<Rect> {
        self.selection_page_readout().map(|readout| readout.rect)
    }

    /// The page bounds and whether the work limit for transformed geometry or preview effects leaves an approximate readout.
    pub fn selection_page_readout(&self) -> Option<effects::preview::PageBoundsReadout> {
        let st = self.active()?;
        let measure = self.bounds_measure();
        effects::preview::drawn_anchor_page_readout_with(&st.selection, &st.doc, measure).or_else(|| {
            let ids = outermost(&st.doc, st.selection.objects.clone());
            let shown = drawn_document(&st.doc, ids.iter().copied());
            effects::preview::page_bounds_readout_with(&shown, &ids, measure)
        })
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
/// (`area`) by the ink of its glyphs instead of its em box or frame (Align to Glyph Bounds). An
/// object inside a blend's key, or the key, is measured where the blend draws it ([`with_placed`]),
/// as the anchor points are.
#[derive(Clone, Copy, Default)]
struct Measure {
    preview: bool,
    point: bool,
    area: bool,
}

impl Measure {
    /// The bounds of `ids`, none inside another, together. In preview mode they are those of the
    /// objects measured one at a time, as they are aligned.
    fn bounds(self, d: &Document, ids: &[NodeId]) -> Option<Rect> {
        let d = &*with_placed(d, ids);
        if !(self.point || self.area || self.preview) {
            return effects::preview::bounds_of(d, ids, false);
        }
        let brushes = BrushBoxes::default();
        ids.iter().filter_map(|id| self.of_placed(d, &brushes, *id)).reduce(|a, b| a.union(b))
    }
    /// The bounds of `id`.
    fn of(self, d: &Document, id: NodeId) -> Option<Rect> {
        self.of_placed(&with_placed(d, &[id]), &BrushBoxes::default(), id)
    }
    /// The bounds of `id`, which `d` holds where it is drawn. Align to Glyph Bounds takes precedence
    /// for point or area type with ink when enabled for its kind. It measures the original glyph
    /// ink, including the outset of the characters' strokes and of those in inline graphics in
    /// preview mode. Otherwise use preview or geometric bounds. `brushes` reads the brushes of `d`.
    fn of_placed(self, d: &Document, brushes: &BrushBoxes, id: NodeId) -> Option<Rect> {
        if let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind)
            && match t.kind {
                TextKind::Point => self.point,
                TextKind::Area { .. } => self.area,
                TextKind::OnPath { .. } => false,
            }
            && let Some(ink) = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ink_bounds()
        {
            let r = t.xf.transform_rect_bbox(ink);
            if !self.preview {
                return Some(r);
            }
            let (chars, o) = (t.char_stroke_outsets(), t.char_fill_paint_outset().max(d.symbol_boxes().inline_outset(t)));
            return Some(r.inflate(o.max(chars.x), o.max(chars.y)));
        }
        effects::preview::shown_bounds_of(d, brushes, &[id], self.preview)
    }
}

/// `d` with the objects `ids`, none inside another, where the canvas draws them
/// ([`drawn_transform`]): one copy for all of them, and `d` itself when no blend moves any.
fn with_placed<'a>(d: &'a Document, ids: &[NodeId]) -> Cow<'a, Document> {
    let mut placed = Cow::Borrowed(d);
    let mut masks = TransformedMasks::default();
    for (id, m) in placements(d, ids) {
        if let Some(n) = placed.to_mut().node_mut(id) {
            n.transform_with(m, false, &mut masks);
        }
    }
    placed
}

/// The objects of `ids` that a blend draws away from where they are stored, each with its
/// [`drawn_transform`], looked up once for the members of one container and once for all the
/// keys of one blend ([`drawn_key_transforms`]). Objects that no such blend holds are not looked up.
fn placements(d: &Document, ids: &[NodeId]) -> IdMap<Affine> {
    let mut known = IdMap::default();
    let held = held_by_placing_blends(d, ids.iter().copied());
    for &id in &held {
        let by = placed_by(d, id);
        if known.contains_key(&by) {
            continue;
        }
        match d.parent_of(by).filter(|up| is_blend(d, *up)) {
            Some(blend) => known.extend(drawn_key_transforms(d, blend)),
            None => {
                known.insert(by, drawn_transform(d, by));
            }
        }
    }
    let placed = held.iter().map(|&id| (id, known.get(&placed_by(d, id)).copied().unwrap_or(Affine::IDENTITY)));
    placed.filter(|(_, m)| *m != Affine::IDENTITY).collect()
}

/// Whether `id` is a blend in `d`.
fn is_blend(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }))
}

/// The object whose place decides where the canvas draws `id`: `id` itself when it is a key of a
/// blend, else its container.
fn placed_by(d: &Document, id: NodeId) -> NodeId {
    let holder = d.ancestry(id).and_then(|up| up.iter().rev().nth(1).copied());
    holder.filter(|up| !is_blend(d, *up)).unwrap_or(id)
}

/// `items` in the order of `at`. Among items level within the rounding of a turn, the `turned` ones
/// (placed by a blend's turn) take the places they came in, and the others fill the remaining places
/// in their exact order.
fn in_order<T>(items: impl IntoIterator<Item = T>, turned: impl Fn(&T) -> bool, at: impl Fn(&T) -> f64) -> Vec<T> {
    let mut ordered: Vec<(usize, T)> = items.into_iter().enumerate().collect();
    ordered.sort_by(|(_, a), (_, b)| at(a).total_cmp(&at(b)));
    let mut out = Vec::with_capacity(ordered.len());
    let mut rest = ordered.into_iter().peekable();
    while let Some(first) = rest.next() {
        let mut level = vec![first];
        while let Some(next) = rest.next_if(|(_, b)| level.last().is_some_and(|(_, a)| at(b) - at(a) <= 1e-9)) {
            level.push(next);
        }
        if level.iter().any(|(_, item)| turned(item)) {
            let mut places: Vec<(usize, bool)> = level.iter().map(|(i, item)| (*i, turned(item))).collect();
            places.sort_by_key(|(i, _)| *i);
            let (mut turned_items, plain): (Vec<_>, Vec<_>) = level.into_iter().partition(|(_, item)| turned(item));
            turned_items.sort_by_key(|(i, _)| *i);
            let (mut turned_items, mut plain) = (turned_items.into_iter(), plain.into_iter());
            level = places.iter().filter_map(|(_, is_turned)| if *is_turned { turned_items.next() } else { plain.next() }).collect();
        }
        out.extend(level.into_iter().map(|(_, item)| item));
    }
    out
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

/// `horizontal` and `vertical` of `object.distribute`, each checked by [`choice`]. `object.align` also takes the
/// outside edges ([`align_direction`]).
fn direction<'a>(p: &'a Value, cmd: &str) -> Result<(Option<&'a str>, Option<&'a str>)> {
    Ok((choice(p, cmd, "horizontal", &["left", "center", "right"])?, choice(p, cmd, "vertical", &["top", "center", "bottom"])?))
}

/// The `horizontal` choices of `object.align` and `artboard.align`: [`direction`]'s, and the outside
/// edges, which put an object's right edge on the reference's left edge (`outsideLeft`) or its left
/// edge on the reference's right edge (`outsideRight`).
pub(crate) const ALIGN_HORIZONTAL: [&str; 5] = ["left", "center", "right", "outsideLeft", "outsideRight"];
/// The `vertical` choices of `object.align` and `artboard.align`, as [`ALIGN_HORIZONTAL`] has them:
/// `outsideTop` puts an object's bottom edge on the reference's top edge, and `outsideBottom` its
/// top edge on the reference's bottom edge.
pub(crate) const ALIGN_VERTICAL: [&str; 5] = ["top", "center", "bottom", "outsideTop", "outsideBottom"];

/// `horizontal` and `vertical` of `object.align` and `artboard.align` (command `cmd`), each checked
/// by [`choice`] against [`ALIGN_HORIZONTAL`] and [`ALIGN_VERTICAL`].
pub(crate) fn align_direction<'a>(p: &'a Value, cmd: &str) -> Result<(Option<&'a str>, Option<&'a str>)> {
    Ok((choice(p, cmd, "horizontal", &ALIGN_HORIZONTAL)?, choice(p, cmd, "vertical", &ALIGN_VERTICAL)?))
}

/// How far Align moves something along one axis for choice `c` of [`ALIGN_HORIZONTAL`] or
/// [`ALIGN_VERTICAL`]. The reference spans `lo..hi` with its center at `mid`, and the moved thing
/// spans `from..to` with its center at `at`. An edge choice lines the same edges up, an outside
/// choice puts the thing's far edge on the reference's near edge, and no choice moves nothing.
pub(crate) fn align_shift(c: Option<&str>, (lo, mid, hi): (f64, f64, f64), (from, at, to): (f64, f64, f64)) -> f64 {
    match c {
        Some("left" | "top") => lo - from,
        Some("center") => mid - at,
        Some("right" | "bottom") => hi - to,
        Some("outsideLeft" | "outsideTop") => lo - to,
        Some("outsideRight" | "outsideBottom") => hi - from,
        _ => 0.0,
    }
}

/// Where Align puts something with no size (an anchor point or a ruler guide) for choice `c`, as
/// [`align_shift`] measures: its line, `None` for no choice. An outside edge is the reference's
/// edge, as for the edge it sits against.
fn align_line(c: Option<&str>, (lo, mid, hi): (f64, f64, f64)) -> Option<f64> {
    match c? {
        "left" | "top" | "outsideLeft" | "outsideTop" => Some(lo),
        "center" => Some(mid),
        "right" | "bottom" | "outsideRight" | "outsideBottom" => Some(hi),
        _ => None,
    }
}

/// `spacing` of `object.distribute` and `object.distributeSpacing`: a finite number, or `None`
/// when it is missing. Any other value is an error.
fn spacing(p: &Value, cmd: &str) -> Result<Option<f64>> {
    crate::cmd::given(p, "spacing").map(|v| v.as_f64().filter(|g| g.is_finite()).ok_or_else(|| bad(cmd, "`spacing` must be a number"))).transpose()
}

/// `ids`, none inside another, with their bounds, measured by `m`.
fn items_bounds(d: &Document, ids: &[NodeId], m: Measure) -> Vec<(NodeId, Rect)> {
    let d = &*with_placed(d, ids);
    let brushes = BrushBoxes::default();
    ids.iter().filter_map(|id| Some((*id, m.of_placed(d, &brushes, *id)?))).collect()
}

/// Move each object of `moves` by its offset on the canvas and each ruler guide of `guides` (id,
/// position) to its position, as undo step `label`; pattern tiles move too when
/// [`transform_patterns`] says so for `ids`. A turned blend key that holds an object keeps its
/// placement ([`holding`]). When every move is a rounding error (1e-9 pt or less on both axes), the
/// document and its undo history stay as they are.
fn apply_moves(s: &mut Session, label: &str, p: &Value, ids: &[NodeId], moves: &[(NodeId, Vec2)], guides: &[(NodeId, f64)]) -> Result<Value> {
    let sc = Scaling { patterns: transform_patterns(s, p, ids)?, ..Scaling::default() };
    let guides: Vec<(NodeId, f64)> = {
        let d = &s.doc()?.doc;
        guides.iter().copied().filter(|&(i, pos)| d.ruler_guide(i).is_some_and(|g| (g.pos - pos).abs() > 1e-9)).collect()
    };
    if moves.iter().all(|(_, dv)| dv.x.abs() <= 1e-9 && dv.y.abs() <= 1e-9) && guides.is_empty() {
        return ok();
    }
    let d = &s.doc()?.doc;
    let moved: Vec<NodeId> = moves.iter().map(|(id, _)| *id).collect();
    let placed = placements(d, &moved);
    // An object that no blend can draw away from its place has no turned key around it.
    let holders: IdSet = held_by_placing_blends(d, moved.iter().copied()).into_iter().map(|id| placed_by(d, id)).collect();
    holding(s, holders, |s| {
        s.edit_with_mesh_transforms(label, |d, _, record| {
            let on_area_before = super::on_drawing_area(d, &moved);
            // This includes a selected key object, whose position is already fixed.
            for &id in ids {
                record(id, Affine::IDENTITY, sc);
            }
            let mut masks = TransformedMasks::default();
            for (id, dv) in moves {
                let m = placed.get(id).copied().unwrap_or(Affine::IDENTITY);
                let by = stored_move(m, *dv);
                let xf = Affine::translate(by);
                // A blend turns a key's art but not its pattern tiles. The tiles take the move on
                // the canvas, then the pixel grid's snap of the stored art as the canvas shows it.
                let canvas_tiles = sc.patterns && by != *dv;
                if let Some(n) = d.node_mut(*id) {
                    n.transform_with(xf, if canvas_tiles { Scaling { patterns: false, ..sc } } else { sc }, &mut masks);
                    if canvas_tiles {
                        vectorcraft_doc::pattern::transform_patterns_only_with(n, Affine::translate(*dv), &mut masks);
                    }
                    record(*id, xf, sc);
                    super::pixelgrid::keep_pixel_aligned_drawn(n, sc, m, &mut masks);
                }
                super::pixelgrid::keep_compound_aligned_drawn(d, *id, sc, m, &mut masks);
            }
            super::ensure_stayed_on_drawing_area(d, &on_area_before)?;
            for &(i, pos) in &guides {
                d.edit_ruler_guide(i, |g| g.pos = pos);
            }
            Ok(())
        })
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

/// Bounds of the selected ruler guides, for Align to Selection when no objects are selected: x from
/// the first vertical guide to the last, y from the first horizontal guide to the last. An axis
/// without guides is 0. `None` without a vertical or horizontal guide.
fn selected_guides_bounds(st: &crate::DocState) -> Option<Rect> {
    let span = |vertical: bool| {
        let guides = st.selection.guides.iter().filter_map(|&i| st.doc.ruler_guide(i));
        let across = guides.filter(|g| g.slant().is_none() && g.vertical == vertical).map(|g| (g.pos, g.pos));
        across.reduce(|(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
    };
    let (x, y) = (span(true), span(false));
    x.or(y)?;
    let ((x0, x1), (y0, y1)) = (x.unwrap_or_default(), y.unwrap_or_default());
    Some(Rect::new(x0, y0, x1, y1))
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

/// Refuses an `artboard` that is not a whole number of 0 or more. A saved step with a fraction or a negative number uses
/// the artboard that [`reference_rect`] finds without one, as when it was recorded.
fn check_artboard(p: &Value, cmd: &str) -> Result<()> {
    check_numbers(p, &["artboard"], cmd)?;
    crate::cmd::recorded_index(p, "artboard", cmd).map(|_| ())
}

pub(super) fn align(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    let m = measure(s, p, "object.align")?;
    let (h, v) = align_direction(p, "object.align")?;
    let to = choice(p, "object.align", "to", &["selection", "artboard", "key", "auto"])?;
    check_switches(p, &["patterns"], "object.align")?;
    check_artboard(p, "object.align")?;
    if h.is_none() && v.is_none() {
        return Err(bad("object.align", "give horizontal or vertical"));
    }
    check_key_guide(s, p, "object.align")?;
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
    let to = align_to(s, p);
    let key = (to == Some("key")).then(|| key_root(s, &ids)).flatten();
    let optical = s.prefs.align_optical_centers && (h == Some("center") || v == Some("center"));
    let (moves, center) = {
        let st = s.doc()?;
        let items = items_bounds(&st.doc, &ids, m);
        let brushes = optical_center::BrushCoverage::default();
        let shown = if optical { with_placed(&st.doc, &ids) } else { Cow::Borrowed(&*st.doc) };
        let optical_at = |id| shown.node(id).and_then(|n| optical_center::of(&shown, n, m.preview, &brushes));
        let measured = optical.then(|| items.iter().map(|&(id, _)| if Some(id) == key { None } else { optical_at(id) }).collect::<Vec<_>>());
        let center = match (&measured, to) {
            (Some(_), Some("key")) if key_guide(s, p).is_none() => st.selection.key.and_then(optical_at).map(|(center, _)| center),
            (Some(measured), None | Some("selection")) => selection_optical_center(&items, measured, r.center()),
            _ => None,
        }
        .unwrap_or_else(|| r.center());
        let moves: Vec<_> = items
            .into_iter()
            .enumerate()
            .filter(|(_, (id, _))| Some(*id) != key)
            .map(|(i, (id, b))| {
                let at = measured.as_ref().and_then(|m| m[i]).map_or_else(|| b.center(), |(at, _)| at);
                let dx = align_shift(h, (r.x0, center.x, r.x1), (b.x0, at.x, b.x1));
                let dy = align_shift(v, (r.y0, center.y, r.y1), (b.y0, at.y, b.y1));
                (id, Vec2::new(dx, dy))
            })
            .collect();
        (moves, center)
    };
    let guides = guide_moves(s, p, r, center, h, v)?;
    apply_moves(s, "Align", p, &ids, &moves, &guides)
}

/// The selection center weights each object by its outline area, or by its fallback rectangle.
/// A selection without any supported outline uses the usual center of its collective bounds.
fn selection_optical_center(items: &[(NodeId, Rect)], measured: &[Option<(Point, f64)>], origin: Point) -> Option<Point> {
    if measured.iter().all(Option::is_none) {
        return None;
    }
    let (mut area, mut offset) = (0.0, Vec2::ZERO);
    for ((_, bounds), mass) in items.iter().zip(measured) {
        let (center, weight) = mass.unwrap_or_else(|| (bounds.center(), bounds.area()));
        offset += (center - origin) * weight;
        area += weight;
    }
    let center = origin + offset / area;
    center.is_finite().then_some(center)
}

/// The selected ruler guides that Align moves, and where. Vertical guides follow `h` to an edge
/// of `r` or to `center.x`. Horizontal guides follow `v` to an edge or to `center.y`.
/// Align to the key object (or key guide) moves them too, and the key guide stays put.
/// Align to the artboard moves them (#3463). Align to the selection moves them when only guides are
/// selected; with objects in the selection they stay put.
fn guide_moves(s: &Session, p: &Value, r: Rect, center: Point, h: Option<&str>, v: Option<&str>) -> Result<Vec<(NodeId, f64)>> {
    let st = s.doc()?;
    let to = align_to(s, p);
    let move_guides = match to {
        Some("key" | "artboard") => true,
        // Without a key, an omitted `to` is the selection.
        None | Some("selection") => st.selection.is_empty(),
        _ => false,
    };
    if !move_guides {
        return Ok(vec![]);
    }
    let at = |vertical: bool| if vertical { align_line(h, (r.x0, center.x, r.x1)) } else { align_line(v, (r.y0, center.y, r.y1)) };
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

/// Where the canvas draws the key anchor of [`key_anchor`].
fn key_anchor_point(s: &Session, p: &Value) -> Option<Point> {
    let (id, _) = key_anchor(s, p)?;
    let st = s.doc().ok()?;
    st.selection.key_anchor_point(&st.doc).map(|q| drawn_transform(&st.doc, id) * q)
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

/// Anchor points of one path, where the canvas draws them.
pub(crate) struct PlacedAnchors {
    pub(crate) id: NodeId,
    /// From where the path is stored to where it is drawn ([`drawn_transform`]).
    pub(crate) m: Affine,
    pub(crate) points: Vec<((usize, usize), Point)>,
}

/// The anchor points `targets` that `d` holds, by path, where the canvas draws them.
pub(crate) fn placed_anchors(d: &Document, targets: &crate::cmd::path::AnchorTargets) -> Vec<PlacedAnchors> {
    let placed = |(id, refs): &(NodeId, Vec<(usize, usize)>)| {
        let path = d.node(*id)?.path_data()?;
        let m = drawn_transform(d, *id);
        let points = refs.iter().filter_map(|&(si, ai)| Some(((si, ai), m * path.subpaths.get(si)?.anchors.get(ai)?.p))).collect();
        Some(PlacedAnchors { id: *id, m, points })
    };
    targets.iter().filter_map(placed).collect()
}

/// [`align`] of the selected anchor points (whole paths among them give all theirs): each point
/// moves to the edge or centre of the points' bounds, of the artboard with Align To Artboard, or of
/// the key object (measured by `m`) or to the key anchor when aligning to it. The key object's own
/// points stay where they are. The points, the key and the offsets are where the canvas draws them,
/// and a turned blend key keeps its placement ([`holding`]). Pixel snapping can move a key anchor on
/// a newly straight segment.
fn align_anchors(s: &mut Session, p: &Value, ids: &[NodeId], m: Measure, (h, v): (Option<&str>, Option<&str>)) -> Result<Value> {
    let key = key_object(s, p, false);
    let paths = placed_anchors(&s.doc()?.doc, &anchors_beside_key(s, key)?);
    let mut pts = paths.iter().flat_map(|path| path.points.iter().map(|(_, q)| *q));
    let Some(first) = pts.next() else {
        return ok();
    };
    let bounds = pts.fold(Rect::from_points(first, first), |b, q| b.union_pt(q));
    // Aligning to the key, the points go to the key object or the key anchor, which stays where it
    // is (a key guide lines them up on it).
    let (m, own) = match key {
        Some(_) => (m, None),
        None => (Measure::default(), Some(key_anchor_point(s, p).map_or(bounds, |k| Rect::from_points(k, k)))),
    };
    let (r, along_x, along_y) = align_reference(s, p, ids, m, own)?;
    let (h, v) = (h.filter(|_| along_x), v.filter(|_| along_y));
    let target = |q: Point| {
        let x = align_line(h, (r.x0, r.center().x, r.x1)).unwrap_or(q.x);
        let y = align_line(v, (r.y0, r.center().y, r.y1)).unwrap_or(q.y);
        Point::new(x, y)
    };
    if paths.iter().flat_map(|path| &path.points).all(|(_, q)| {
        let dv = target(*q) - *q;
        dv.x.abs() <= 1e-9 && dv.y.abs() <= 1e-9
    }) {
        return ok();
    }
    holding(s, paths.iter().map(|path| path.id), |s| {
        s.edit("Align", |d, _| {
            let mut masks = TransformedMasks::default();
            for PlacedAnchors { id, m, points } in &paths {
                let moves: Vec<((usize, usize), Vec2)> =
                    points.iter().map(|&(r, q)| (r, stored_move(*m, target(q) - q))).filter(|(_, dv)| *dv != Vec2::ZERO).collect();
                if moves.is_empty() {
                    continue;
                }
                let path = crate::cmd::path::path_mut(d, *id)?;
                for ((si, ai), dv) in moves {
                    if let Some(a) = path.anchor_mut(si, ai) {
                        a.translate(dv);
                    }
                }
                snap_anchor_path(d, *id, &mut masks);
            }
            Ok(())
        })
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
fn spaced_key(s: &Session, p: &Value, ids: &[NodeId], mut items: impl Iterator<Item = Spaced>) -> Option<usize> {
    let key = match key_root(s, ids) {
        Some(id) => Spaced::Object(id),
        None => key_guide(s, p).and(s.doc().ok()?.selection.key_guide).map(Spaced::Guide)?,
    };
    items.position(|it| it == key)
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
/// has no size; the chosen edge or center matters only with a key object and a gap. The points are
/// spaced where the canvas draws them, as [`align_anchors`] aligns them.
fn distribute_anchors(s: &mut Session, label: &str, horiz: bool, gap: Option<f64>, key: Option<AnchorsKey>) -> Result<Value> {
    let targets = anchors_beside_key(s, key.and_then(|k| if let AnchorsKey::Object(id, ..) = k { Some(id) } else { None }))?;
    let paths = placed_anchors(&s.doc()?.doc, &targets);
    let frames: std::collections::HashMap<NodeId, Affine> = paths.iter().map(|path| (path.id, path.m)).collect();
    let along = |q: Point| if horiz { q.x } else { q.y };
    let mut items: Vec<Spot> =
        paths.iter().flat_map(|path| path.points.iter().map(|&(r, q)| Spot { anchor: Some((path.id, r)), at: along(q), size: 0.0 })).collect();
    let mut fixed = None;
    match key {
        Some(AnchorsKey::Object(_, Some((at, size)))) => items.push(Spot { anchor: None, at, size }),
        Some(AnchorsKey::Point(id, r)) => fixed = Some((id, r)),
        _ => {}
    }
    // Points drawn level keep their selection order: the rounding of a key's turn does not order
    // them.
    let turned_key = matches!(key, Some(AnchorsKey::Object(id, _)) if drawn_transform(&s.doc()?.doc, id) != Affine::IDENTITY);
    let turned = turned_key || frames.values().any(|m| *m != Affine::IDENTITY);
    let items = in_order(items, |_| turned, |q| q.at);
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
    holding(s, targets.iter().map(|(id, _)| *id), |s| {
        s.edit(label, |d, _| {
            for &(id, si, ai, delta) in &moves {
                let m = frames.get(&id).copied().unwrap_or(Affine::IDENTITY);
                let dv = stored_move(m, if horiz { Vec2::new(delta, 0.0) } else { Vec2::new(0.0, delta) });
                if dv == Vec2::ZERO {
                    continue;
                }
                if let Some(a) = crate::cmd::path::path_mut(d, id)?.anchor_mut(si, ai) {
                    a.translate(dv);
                }
            }
            let mut masks = TransformedMasks::default();
            for (id, _) in &targets {
                snap_anchor_path(d, *id, &mut masks);
            }
            Ok(())
        })
    })?;
    ok()
}

/// After anchors of path `id` moved: snap the path, or the compound path that holds it, to the
/// pixel grid again when it is pixel-aligned. `masks` is for all the paths of the edit.
fn snap_anchor_path(d: &mut Document, id: NodeId, masks: &mut TransformedMasks) {
    let top = crate::cmd::path::compound_or_self(d, id);
    if let Some(n) = d.node_mut(top) {
        super::pixelgrid::snap_if_aligned_with(n, masks);
    }
}

pub(super) fn distribute(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &["patterns"], "object.distribute")?;
    check_artboard(p, "object.distribute")?;
    let ids = selected_roots(s)?;
    let m = measure(s, p, "object.distribute")?;
    let board = distribute_to(s, p, &ids, m, "object.distribute")?;
    let spacing = spacing(p, "object.distribute")?;
    let (h, v) = direction(p, "object.distribute")?;
    let optical = s.prefs.align_optical_centers && h.or(v) == Some("center");
    let (horiz, key): (bool, fn(&Rect, bool) -> f64) = match (h, v) {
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
    let doc = &s.doc()?.doc;
    let placed = placements(doc, &ids);
    let shown = if optical { with_placed(doc, &ids) } else { Cow::Borrowed(&**doc) };
    let brushes = optical_center::BrushCoverage::default();
    let items: Vec<_> = spaced_items(s, &ids, m, horiz)?
        .into_iter()
        .map(|(item, bounds)| {
            let pos = match item {
                Spaced::Object(id) if optical => shown
                    .node(id)
                    .and_then(|n| optical_center::of(&shown, n, m.preview, &brushes))
                    .map(|(center, _)| if horiz { center.x } else { center.y }),
                _ => None,
            };
            (item, bounds, pos.unwrap_or_else(|| key(&bounds, horiz)))
        })
        .collect();
    let items = in_order(items, |item| matches!(item.0, Spaced::Object(id) if placed.contains_key(&id)), |item| item.2);
    let n = items.len();
    if spacing.is_some() && key_guide_along(s, p, horiz) {
        return ok();
    }
    // With a spacing, the key object (or the compound path or selected group it is in) or the key
    // guide stays where it is, and the lines are placed `spacing` apart, outward from its line, in
    // their order. Without a key the spacing is not used. `from_key` is the key's index in
    // `items` and the spacing.
    let from_key = spacing.zip(spaced_key(s, p, &ids, items.iter().map(|i| i.0))).map(|(g, k)| (k, g));
    // Two items are enough on an artboard, where they go to its edges, and when they are spaced
    // from a key.
    if n < 2 || (n < 3 && board.is_none() && from_key.is_none()) {
        return ok();
    }
    let ((_, first_box, first), (_, last_box, last)) = (items[0], items[n - 1]);
    // `first` and `last` are the lines that the first and last items end on. Without an artboard
    // the first and last items stay where they are. On an artboard the first item moves until
    // its left (top) edge is on the artboard's left (top) edge, and the last item moves until its
    // right (bottom) edge is on the artboard's right (bottom) edge.
    let (first, last) = match board {
        Some(r) if horiz => (first + r.x0 - first_box.x0, last + r.x1 - last_box.x1),
        Some(r) => (first + r.y0 - first_box.y0, last + r.y1 - last_box.y1),
        None => (first, last),
    };
    let deltas: Vec<(Spaced, f64)> = items
        .iter()
        .enumerate()
        .map(|(i, (it, _, pos))| {
            let target = match from_key {
                Some((k, g)) => items[k].2 + g * (i as f64 - k as f64),
                None => first + (last - first) * i as f64 / (n - 1) as f64,
            };
            (*it, target - pos)
        })
        .collect();
    apply_spaced(s, "Distribute", p, &ids, horiz, &deltas)
}

pub(super) fn distribute_spacing(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &["patterns"], "object.distributeSpacing")?;
    check_artboard(p, "object.distributeSpacing")?;
    let ids = selected_roots(s)?;
    let horiz = choice(p, "object.distributeSpacing", "axis", &["horizontal", "vertical"])? != Some("vertical");
    let m = measure(s, p, "object.distributeSpacing")?;
    let board = distribute_to(s, p, &ids, m, "object.distributeSpacing")?;
    let spacing = spacing(p, "object.distributeSpacing")?;
    if has_selected_points(s.doc()?) {
        let key = anchors_key(s, p, spacing, m, |r| if horiz { (r.x0, r.width()) } else { (r.y0, r.height()) })?;
        return distribute_anchors(s, "Distribute Spacing", horiz, spacing, key);
    }
    if spacing.is_some() {
        check_key_guide(s, p, "object.distributeSpacing")?;
    }
    // The selected guides across the axis are spaced with the objects, as items with no size (#1597).
    let placed = placements(&s.doc()?.doc, &ids);
    let turned = |i: &(Spaced, Rect)| matches!(i.0, Spaced::Object(id) if placed.contains_key(&id));
    let items = in_order(spaced_items(s, &ids, m, horiz)?, turned, |i| if horiz { i.1.x0 } else { i.1.y0 });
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
    let fixed = spacing.and_then(|_| spaced_key(s, p, &ids, items.iter().map(|i| i.0))).and_then(|k| deltas.get(k)).map_or(0.0, |k| k.1);
    let deltas: Vec<(Spaced, f64)> = deltas.into_iter().map(|(it, d)| (it, d - fixed)).collect();
    apply_spaced(s, "Distribute Spacing", p, &ids, horiz, &deltas)
}

/// Push Together needs two or more objects selected whole: anchor points have no outline.
pub(super) fn can_push_together(s: &Session) -> std::result::Result<(), String> {
    has_multi(s)?;
    if s.active().is_some_and(has_selected_points) { Err("select whole objects, not anchor points".into()) } else { Ok(()) }
}

/// Slides the selected objects along an axis until their outlines touch, plus `spacing`. They keep
/// the order their outlines start in along the axis. The key object (or the selected group it is
/// in) stays where it is and the others come to it from both sides; without one, the first stays.
pub(super) fn push_together(s: &mut Session, p: &Value) -> Result<Value> {
    push_together_within(s, p, &mut Work::new())
}

/// [`push_together`] with the work it may do. An error that changes nothing when that is not enough
/// or the command is canceled.
pub(super) fn push_together_within(s: &mut Session, p: &Value, work: &mut Work) -> Result<Value> {
    const C: &str = "object.pushTogether";
    check_switches(p, &["patterns"], C)?;
    let horiz = choice(p, C, "axis", &["horizontal", "vertical"])? != Some("vertical");
    let preview = measure(s, p, C)?.preview;
    let gap = spacing(p, C)?.unwrap_or(0.0);
    let ids = selected_roots(s)?;
    let d = &s.doc()?.doc;
    let mut items: Vec<(NodeId, Outline)> = vec![];
    for (id, n) in ids.iter().filter_map(|id| Some((*id, d.node(*id)?))) {
        items.extend(Outline::of(d, n, preview, horiz, work)?.map(|o| (id, o)));
    }
    if items.len() < 2 {
        return Err(EngineError::Other("select at least two objects".into()));
    }
    let placed = placements(d, &ids);
    items = in_order(items, |i| placed.contains_key(&i.0), |i| i.1.start());
    let kept = key_root(s, &ids).and_then(|key| items.iter().position(|i| i.0 == key)).unwrap_or(0);
    let (order, outlines): (Vec<NodeId>, Vec<Outline>) = items.into_iter().unzip();
    let shifts = contact::shifts(&outlines, kept, gap, work)?;
    let moves: Vec<(NodeId, Vec2)> =
        order.into_iter().zip(shifts).map(|(id, d)| (id, if horiz { Vec2::new(d, 0.0) } else { Vec2::new(0.0, d) })).collect();
    if !moves.iter().all(|(_, d)| d.is_finite()) {
        return Err(EngineError::Other("the objects are too far apart".into()));
    }
    let mut reply = apply_moves(s, "Push Together", p, &ids, &moves, &[])?;
    if outlines.iter().any(|o| o.limited) {
        reply["warning"] = serde_json::json!("Some objects are too complex to follow and were measured by their bounding box");
    }
    Ok(reply)
}
