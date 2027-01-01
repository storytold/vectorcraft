use super::align::choice;
use super::{
    Affine, Arc, Document, EngineError, LastTransform, Node, NodeId, NodeKind, OrientedBox, Point, Rect, Result, Scaling, Session, Value, Vec2, bad,
    bool_or, check_numbers, check_switches, duplicate_beside, effects, f64_or, f64_req, ids_param, json, matrix_param, ok, outermost, outermost_once,
    point_param, selected_roots_to_transform,
};
use crate::DocState;
use crate::cmd::oncanvas::{holding, is_drawn, measured_doc, stored_transform_in};
use crate::cmd::shaper::Released;
use crate::cmd::textwrap_results::warn_dropped;
use crate::history::TransformAgain;
use crate::session::EditValidation;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use vectorcraft_doc::hit::{HeldKeys, drawn_transforms, transform_each_key};
use vectorcraft_doc::pattern::{MaskScope, characters_use_pattern, transform_character_patterns, transform_patterns_only_with};
use vectorcraft_doc::{AngledGuides, IdMap, RepeaterExtent, TransformedMasks};

/// An error unless the `origin` param is omitted, null, or `[x, y]` with two finite numbers. An
/// omitted or null `origin` gives the transform's default point.
pub(crate) fn check_origin(p: &Value, cmd: &str) -> Result<()> {
    match p.get("origin") {
        None | Some(Value::Null) => Ok(()),
        Some(v) => match point_param(p, "origin") {
            Some(o) if v.as_array().is_some_and(|a| a.len() == 2) && o.x.is_finite() && o.y.is_finite() => Ok(()),
            _ => Err(bad(cmd, "origin must be [x, y] with two numbers")),
        },
    }
}

/// The center a transform without `origin` acts about ([`pivot_origin`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pivot {
    /// The center of the objects' box square to the page, which their X, Y, W and H measure. A flip
    /// along the page's horizontal or vertical axis leaves that box where it is, unless ruler guides
    /// selected with the objects count toward the center ([`objects_center`]).
    Page,
    /// The center of the bounding box, turned with rotated objects.
    Box,
    /// The center of the bounding box for Rotate, Shear and a saved step that has no `pivot`. Unlike
    /// [`Pivot::Box`], it is that of the direct-selected anchors also with Transform Objects off.
    Unnamed,
}

/// The [`Pivot`] of `object.scale` and `object.reflect`, from their `pivot`: `"page"` or `"box"`, and
/// without it the one their `basis` names (`page`). With no `origin` the journal notes it. A saved
/// step without `pivot` (recorded before it) acts about the center it did when it was recorded.
fn named_pivot(s: &mut Session, p: &Value, cmd: &str, page: bool) -> Result<Pivot> {
    let page = match choice(p, cmd, "pivot", &["page", "box"])? {
        Some(pivot) => pivot == "page",
        None if s.replaying() => return Ok(Pivot::Unnamed),
        None => page,
    };
    if point_param(p, "origin").is_none() {
        s.note_journal("pivot", json!(if page { "page" } else { "box" }));
    }
    Ok(if page { Pivot::Page } else { Pivot::Box })
}

/// An error unless `originRel` is omitted, null, or `[rx, ry]` with two finite numbers (offset
/// from the target's oriented bounding-box center in fractions of its width and height).
fn check_origin_rel(p: &Value, cmd: &str) -> Result<()> {
    match p.get("originRel") {
        None | Some(Value::Null) => Ok(()),
        Some(v) => match point_param(p, "originRel") {
            Some(o) if v.as_array().is_some_and(|a| a.len() == 2) && o.x.is_finite() && o.y.is_finite() => Ok(()),
            _ => Err(bad(cmd, "originRel must be [x, y] with two numbers")),
        },
    }
}

/// Express `o` relative to the oriented bounding box of `ids`, in fractions of its width and
/// height from its center. Zero-width or zero-height axes yield `0.0`.
pub(crate) fn relative_pivot(s: &Session, ids: &[NodeId], o: Point) -> Option<[f64; 2]> {
    pivot_in_box(s.transform_box(ids)?, o)
}

/// Express `o` as a fractional offset from the center of `b`.
fn pivot_in_box(b: OrientedBox, o: Point) -> Option<[f64; 2]> {
    let local_o = b.to_local(o);
    let local_c = b.rect.center();
    let (w, h) = (b.rect.width(), b.rect.height());
    let rx = if w.abs() > 1e-9 { (local_o.x - local_c.x) / w } else { 0.0 };
    let ry = if h.abs() > 1e-9 { (local_o.y - local_c.y) / h } else { 0.0 };
    (rx.is_finite() && ry.is_finite()).then_some([rx, ry])
}

/// Resolve an `originRel` offset against the oriented bounding box `b`.
pub(crate) fn resolve_relative_pivot(b: OrientedBox, rel: Point) -> Option<Point> {
    let local_c = b.rect.center();
    let p = b.to_doc() * Point::new(local_c.x + rel.x * b.rect.width(), local_c.y + rel.y * b.rect.height());
    (p.x.is_finite() && p.y.is_finite()).then_some(p)
}

/// The pivot box of the key object, or of the whole selection when no key applies.
pub(crate) fn transform_pivot_box(s: &Session, ids: &[NodeId], key: Option<NodeId>, drawn: bool) -> Option<OrientedBox> {
    let ids = key.as_ref().map_or(ids, std::slice::from_ref);
    if drawn { s.kept_box(ids) } else { s.transform_box(ids) }
}

/// Find the matrix's fixed point as a fractional offset from its pivot box's center.
fn matrix_relative_pivot(s: &Session, p: &Value, ids: &[NodeId], key: Option<NodeId>, m: Affine) -> Option<[f64; 2]> {
    let b = transform_pivot_box(s, ids, key, key.is_some() && is_drawn(p))?;
    let fixed = rotation_from_matrix(m).map(|(_, pivot)| pivot).or_else(|| fixed_point_for_box(m, b))?;
    pivot_in_box(b, fixed)
}

/// Find a fixed point of affine transform `m` relative to box `b`: the unique fixed point when
/// `I - A` is invertible (2D scale, rotation, combined linear transform), or the fixed point on
/// the fixed line closest to `b`'s center for rank-1 transforms (1D scale, reflection, shear).
/// Returns `None` for pure translations, identity, or inconsistent transforms (glide reflections).
pub(crate) fn fixed_point_for_box(m: Affine, b: OrientedBox) -> Option<Point> {
    let [a, b1, c, d, e, f] = m.as_coeffs();
    let (k00, k01, k10, k11) = (1.0 - a, -c, -b1, 1.0 - d);
    let det = k00 * k11 - k01 * k10;
    if det.abs() > 1e-9 {
        let px = (k11 * e - k01 * f) / det;
        let py = (-k10 * e + k00 * f) / det;
        return (px.is_finite() && py.is_finite()).then_some(Point::new(px, py));
    }
    let n0 = k00 * k00 + k01 * k01;
    let n1 = k10 * k10 + k11 * k11;
    if n0.max(n1) <= 1e-12 {
        return None;
    }
    let center = b.to_doc() * b.rect.center();
    let rhs0 = e - (k00 * center.x + k01 * center.y);
    let rhs1 = f - (k10 * center.x + k11 * center.y);
    let (rx, ry, s, n2, ox, oy, os) = if n0 >= n1 { (k00, k01, rhs0, n0, k10, k11, rhs1) } else { (k10, k11, rhs1, n1, k00, k01, rhs0) };
    let dx = rx * s / n2;
    let dy = ry * s / n2;
    if (ox * dx + oy * dy - os).abs() > 1e-6 * (1.0 + os.abs()) {
        return None;
    }
    let p = Point::new(center.x + dx, center.y + dy);
    (p.x.is_finite() && p.y.is_finite()).then_some(p)
}

/// The point a transform of `ids` acts about: the `origin` param, else the center of the direct-selected
/// anchors that transform alone, else the center of the box that `pivot` names.
fn pivot_origin(s: &Session, p: &Value, ids: &[NodeId], pivot: Pivot) -> Result<Point> {
    if let Some(o) = point_param(p, "origin") {
        return Ok(o);
    }
    // Direct-selected anchors transform alone (see [`apply_transform`]), about their own centre. With
    // a copy or with Transform Objects off, the whole objects or their pattern tiles transform.
    let st = s.doc()?;
    let alone = !bool_or(p, "copy", false) && (transforms_objects(p) || pivot == Pivot::Unnamed);
    let drawn_anchors = is_drawn(p) && !st.selection.anchors.is_empty() && p.get("ids").is_none_or(Value::is_null);
    if alone
        && drawn_anchors
        && let Some(bounds) = s.selection_page_bounds()
    {
        return Ok(bounds.center());
    }
    let shown = measured_doc(st, p, ids);
    if alone
        && !drawn_anchors
        && !st.selection.anchors.is_empty()
        && let Some(b) = effects::preview::anchor_bounds_with(&st.selection, &shown, s.bounds_measure())
    {
        return Ok(b.center());
    }
    objects_center(s, st, p, ids, &shown, pivot == Pivot::Page)
}

/// [`pivot_origin`] for a command that transforms the objects `ids` whole, whatever anchors are
/// direct-selected: the `origin` param, else the center of the box including any ruler guides that scale with them.
pub(super) fn objects_origin(s: &Session, p: &Value, ids: &[NodeId]) -> Result<Point> {
    if let Some(o) = point_param(p, "origin") {
        return Ok(o);
    }
    let st = s.doc()?;
    objects_center(s, st, p, ids, &measured_doc(st, p, ids), false)
}

/// The center of the bounding box of `ids` in `shown`, the document they are measured in
/// ([`measured_doc`]), together with the selected ruler guides that transform with them. With `page`,
/// the box is the one square to the page also while the bounding box is turned.
fn objects_center(s: &Session, st: &DocState, p: &Value, ids: &[NodeId], shown: &Document, page: bool) -> Result<Point> {
    // Selected ruler guides transform with the selection (not with objects named by `ids`, nor
    // with Transform Objects off), so the center is that of the objects' box and the guides'
    // lines together.
    let guides = if p.get("ids").is_none_or(Value::is_null) && transforms_objects(p) { editable_guides(s)? } else { vec![] };
    let measure = s.bounds_measure();
    let boxed = if page && shown.bbox_angle(ids) != 0.0 {
        effects::preview::page_bounds_readout_with(shown, ids, measure).map(|readout| OrientedBox::aligned(readout.rect))
    } else {
        effects::preview::oriented_bounds_with(shown, ids, measure)
    };
    if guides.is_empty() {
        return boxed.map(|b| b.center()).ok_or_else(|| EngineError::Other("selection has no bounds".into()));
    }
    let objects = boxed.map(|b| {
        let c = b.corners();
        c.iter().fold(Rect::from_points(c[0], c[0]), |r, p| r.union_pt(*p))
    });
    let lines = guides.into_iter().filter_map(|g| st.doc.guide_line(&g)).map(|(a, b)| Rect::from_points(a, b));
    let b = lines.fold(objects, |acc, r| Some(acc.map_or(r, |acc| acc.union(r))));
    b.map(|b| b.center()).ok_or_else(|| EngineError::Other("selection has no bounds".into()))
}

/// [`pivot_origin`] for `object.rotate`: with no `origin` given and `pivot` "shape" (the default), a
/// single live rectangle, ellipse, polygon or star turns about the center it was drawn about
/// ([`vectorcraft_doc::LiveShape::center`], where its center point is drawn), unless direct-selected
/// anchors or ruler guides turn with it. `pivot` "page" does the same for a single live shape, and
/// turns anything else about the center of its bounds square to the page. With no `origin` and either
/// policy, the journal notes the `pivot` whatever is selected, so a recorded step played later on a
/// single live shape turns it about its center. `pivot` "box", and a saved step without `pivot`
/// (recorded before it), turn about the bounding box's center.
fn rotate_origin(s: &mut Session, p: &Value, ids: &[NodeId]) -> Result<Point> {
    let pivot = choice(p, "object.rotate", "pivot", &["shape", "box", "page"])?;
    let has_origin = point_param(p, "origin").is_some();
    let rel = (!has_origin).then(|| point_param(p, "originRel")).flatten();
    if let Some(rel) = rel
        && let Some(resolved) = s.transform_box(ids).and_then(|b| resolve_relative_pivot(b, rel))
    {
        return Ok(resolved);
    }
    let shape = (matches!(pivot, Some("shape" | "page")) || (pivot.is_none() && !s.replaying())) && !has_origin && rel.is_none();
    if shape {
        s.note_journal("pivot", json!(pivot.unwrap_or("shape")));
    }
    if shape && let [id] = ids {
        let st = s.doc()?;
        let anchors = !bool_or(p, "copy", false) && effects::preview::anchor_bounds_with(&st.selection, &st.doc, s.bounds_measure()).is_some();
        let guides = p.get("ids").is_none_or(Value::is_null) && transforms_objects(p) && !editable_guides(s)?.is_empty();
        let shown = measured_doc(st, p, ids);
        let center = shown.node(*id).and_then(Node::live_shape).and_then(vectorcraft_doc::LiveShape::center);
        if !anchors
            && !guides
            && let Some(c) = center.filter(|c| c.x.is_finite() && c.y.is_finite())
        {
            return Ok(c);
        }
    }
    pivot_origin(s, p, ids, if pivot == Some("page") { Pivot::Page } else { Pivot::Unnamed })
}

/// The selected ruler guides that a transform changes: those that can be edited.
fn editable_guides(s: &Session) -> Result<Vec<vectorcraft_doc::Guide>> {
    let st = s.doc()?;
    Ok(st.selection.guides.iter().filter_map(|id| st.doc.ruler_guide(*id)).filter(|g| st.doc.guide_editable(g)).collect())
}

/// What a transform command scales besides geometry: Scale Strokes & Effects and Scale Corners from
/// its `strokes` and `corners` params, else the preferences, and with strokes scaling, the strokes
/// in symbol instances' art from its `symbolArtStrokes` param, else General › Scale Strokes in
/// Symbol Instances for fresh commands. The values join the command's journal entry, including
/// `symbolArtStrokes` whenever strokes scale. Older steps without it keep the symbol art's stroke
/// weights on replay.
pub(crate) fn scaling(s: &mut Session, p: &Value) -> Scaling {
    let sc = scaling_options(s, p);
    s.note_journal("strokes", json!(sc.strokes));
    s.note_journal("corners", json!(!sc.keep_corners));
    if sc.strokes {
        s.note_journal("symbolArtStrokes", json!(sc.symbol_art_strokes));
    }
    sc
}

/// [`scaling`] without noting the values in the journal. An omitted `symbolArtStrokes` defaults
/// to false on replay and to the preference for fresh commands.
pub(super) fn scaling_options(s: &Session, p: &Value) -> Scaling {
    let strokes = bool_or(p, "strokes", s.prefs.scale_strokes);
    let corners = bool_or(p, "corners", s.prefs.scale_corners);
    Scaling {
        strokes,
        effects: strokes.then_some(vectorcraft_render::effects::scale_effect),
        keep_type_strokes: !strokes,
        symbol_art_strokes: strokes && bool_or(p, "symbolArtStrokes", s.prefs.scale_symbol_art_strokes && !s.replaying()),
        keep_corners: !corners,
        ..Scaling::default()
    }
}

/// Which Repeaters a stretch resizes by changing their copy count ([`Scaling::repeater_extent`]): all or none as
/// the `repeaterExtent` param says, else each as its own Resize Changes Copy Count option says. A Repeater without
/// that option follows the `repeaterExtentDefault` param, else the `repeaterResizeChangesCount` preference for
/// commands that can note it ([`Session::notes_preferences`]). In others it scales whole. None when the command
/// leaves the objects where they are ([`transforms_objects`]), which resizes no boundary. The object transform
/// commands and Transform Each read it; the artboard and arrange commands that scale art scale Repeaters whole.
pub(crate) fn repeater_extent(s: &Session, p: &Value) -> RepeaterExtent {
    if !transforms_objects(p) {
        return RepeaterExtent::Whole;
    }
    match repeater_extent_option(p) {
        Some(true) => RepeaterExtent::All,
        Some(false) => RepeaterExtent::Whole,
        None => {
            let unset = p.get("repeaterExtentDefault").and_then(Value::as_bool);
            RepeaterExtent::Own(unset.or_else(|| s.notes_preferences().then_some(s.prefs.repeater_resize_changes_count)))
        }
    }
}

/// The `repeaterExtent` param of `p`, when it has one; false when the command leaves the objects
/// where they are ([`transforms_objects`]).
pub(crate) fn repeater_extent_option(p: &Value) -> Option<bool> {
    p.get("repeaterExtent").and_then(Value::as_bool).map(|on| on && transforms_objects(p))
}

/// How a stretch of the objects at `paths` ([`Document::index_paths`]) resizes the Repeaters in them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExtentUse {
    /// `extent`, or [`RepeaterExtent::Whole`] when no Repeater there follows its own choice to change its copy count.
    pub(crate) extent: RepeaterExtent,
    /// What the Repeaters with no choice of their own follow, when there is one. Those that the stretch, or a snap
    /// to the pixel grid after it, resizes keep it as their choice ([`Scaling::repeater_choice`]).
    pub(crate) undecided: Option<bool>,
    /// Whether a Repeater with no choice of its own would change its copy count, also when there is none here.
    counts_by_default: bool,
}

impl ExtentUse {
    /// `extent` for the objects at `paths`, the Repeaters in them and in the linked masks of the compounds around them
    /// included. An `extent` other than [`RepeaterExtent::Own`] stays as it is.
    pub(crate) fn of(doc: &Document, paths: &IdMap<Vec<usize>>, extent: RepeaterExtent) -> Self {
        let RepeaterExtent::Own(unset) = extent else { return Self { extent, undecided: None, counts_by_default: false } };
        let (mut counts, mut undecided) = (false, false);
        let objects = paths.values().filter_map(|path| doc.node_at(path));
        let masks = masked_compounds(doc, paths.values());
        let masks = masks.iter().filter_map(|path| linked_mask_art(doc.node_at(path)?));
        for (_, spec) in walk_extent_repeaters(objects.chain(masks).collect(), RepeaterExtent::All) {
            counts |= spec.resizes_by_count(extent);
            undecided |= undecided_grid(spec);
        }
        Self {
            extent: if counts { extent } else { RepeaterExtent::Whole },
            undecided: unset.filter(|_| undecided),
            counts_by_default: unset == Some(true),
        }
    }

    /// Note in the journal what a replay needs to resize the Repeaters alike: `repeaterExtent` for all of them, and
    /// `repeaterExtentDefault` for those with no choice of their own. A replay without either scales those whole, so
    /// a default that changes the copy count is noted whatever is selected: another selection can hold one.
    pub(crate) fn note(self, s: &mut Session) {
        if self.extent == RepeaterExtent::All {
            s.note_journal("repeaterExtent", json!(true));
        }
        if self.counts_by_default || self.undecided.is_some() {
            s.note_journal("repeaterExtentDefault", json!(self.counts_by_default));
        }
    }
}

/// The index paths of the pixel-aligned compounds with a linked mask around the objects at `paths`: snapping a
/// compound after transforming one of its paths can resize the compound's own mask.
fn masked_compounds<'a>(doc: &Document, paths: impl Iterator<Item = &'a Vec<usize>>) -> Vec<Vec<usize>> {
    let compound = |path: &[usize]| {
        doc.node_at(path).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }) && n.extras().pixel_aligned && linked_mask_art(n).is_some())
    };
    let mut found: Vec<_> =
        paths.filter_map(|path| path.split_last().map(|(_, parent)| parent)).filter(|path| compound(path)).map(<[usize]>::to_vec).collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Whether `spec` is a Repeater that a stretch could resize by its copy count and that has no choice of its own.
fn undecided_grid(spec: &vectorcraft_doc::RepeatSpec) -> bool {
    spec.is_extent_grid() && matches!(&spec.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.resize_changes_count.is_none())
}

/// Holds the document and targets for checking the transformed layout after refresh.
#[derive(Default)]
pub(crate) struct RepeaterExtentCheck(std::cell::Cell<Option<(Document, ExtentTargets)>>);

struct ExtentTargets {
    objects: Vec<NodeId>,
    compound_masks: Vec<NodeId>,
    /// What the transform resizes the Repeaters by.
    extent: RepeaterExtent,
}

impl RepeaterExtentCheck {
    pub(crate) fn record(&self, before: Document, ids: Vec<NodeId>, extent: RepeaterExtent) {
        let paths = before.index_paths(ids.iter().copied());
        let compounds = masked_compounds(&before, paths.values());
        let compound_masks = compounds.iter().filter_map(|path| before.node_at(path)).map(|n| n.id).collect();
        self.0.set(Some((before, ExtentTargets { objects: ids, compound_masks, extent })));
    }

    pub(crate) fn validate(&self, stage: crate::session::EditValidation<'_>, label: &str) -> Result<()> {
        if let crate::session::EditValidation::BeforeCommit { doc, .. } = stage
            && let Some((before, ids)) = self.0.take()
        {
            check_repeater_extent(doc, &before, &ids, label)?;
        }
        Ok(())
    }
}

/// Reject a newly invalid layout in a Repeater that resizes by its boundary alone, or in a Repeater around it.
/// Check the targets, their descendants, linked opacity masks and ancestors. The earlier document includes
/// any copies made before the transform. Repeaters in the source art of another Repeat, and in a graph,
/// scale whole.
fn check_repeater_extent(after: &Document, before: &Document, ids: &ExtentTargets, label: &str) -> Result<()> {
    // Each Repeater is matched with the one at the same place in the walk of `before`: a transform
    // keeps the tree, and ids inside mask art can repeat across copies.
    let mut earlier = None;
    for (place, (id, spec)) in extent_repeaters(after, ids).enumerate() {
        if spec.repeater_fit_valid_with_doc(after) {
            continue;
        }
        let earlier = earlier.get_or_insert_with(|| extent_repeaters(before, ids).collect::<Vec<_>>());
        if earlier.get(place).filter(|(was, _)| *was == id).is_none_or(|(_, spec)| spec.repeater_fit_valid_with_doc(before)) {
            return Err(bad(label, "the resized Repeater boundary has no usable area or its layout exceeds the work limit"));
        }
    }
    check_containing_repeaters(after, before, ids, label)
}

/// Reject a resize by the boundary alone that leaves a Repeater around the resized one without a
/// usable layout: with no copies left to draw, the resized Repeater gives it no source to place.
fn check_containing_repeaters(after: &Document, before: &Document, ids: &ExtentTargets, label: &str) -> Result<()> {
    let resizes = |id: &NodeId| after.node(*id).is_some_and(|node| holds_extent_repeater(node, ids.extent));
    let resized: Vec<_> = ids.objects.iter().copied().filter(resizes).collect();
    crate::cmd::repeater::validate_containing(before, after, &resized, label)?;
    let mut seen: HashSet<_> = resized.iter().copied().collect();
    for id in resized.iter().flat_map(|id| after.ancestry(*id).unwrap_or_default()) {
        if seen.insert(id)
            && let Some(NodeKind::Repeat(spec)) = after.node(id).map(|n| &n.kind)
            && !spec.repeater_fit_valid_with_doc(after)
            && let Some(NodeKind::Repeat(was)) = before.node(id).map(|n| &n.kind)
            && was.repeater_fit_valid_with_doc(before)
        {
            return Err(bad(label, "the Repeater around the resized one would have no source to repeat or its layout would exceed the work limit"));
        }
    }
    Ok(())
}

/// Whether `node` is or holds a Repeater that resizes by its boundary alone under `extent`. Mask art does not
/// count: it adds nothing to the source of a Repeater around `node`. A graph scales its art whole.
fn holds_extent_repeater(node: &Node, extent: RepeaterExtent) -> bool {
    match &node.kind {
        _ if node.extras().graph.is_some() => false,
        NodeKind::Repeat(spec) => spec.resizes_by_count(extent),
        _ => node.children().into_iter().flatten().any(|child| holds_extent_repeater(child, extent)),
    }
}

/// Walk the Repeaters that resize by their boundary alone in the targets and their linked masks, including
/// the masks of pixel-aligned compounds that hold a target. Skip the source art of each Repeat, and graphs.
fn extent_repeaters<'a>(doc: &'a Document, targets: &ExtentTargets) -> impl Iterator<Item = (NodeId, &'a vectorcraft_doc::RepeatSpec)> {
    let objects = targets.objects.iter().filter_map(|id| doc.node(*id));
    let masks = targets.compound_masks.iter().filter_map(|id| linked_mask_art(doc.node(*id)?));
    walk_extent_repeaters(objects.chain(masks).collect(), targets.extent)
}

fn linked_mask_art(node: &Node) -> Option<&Node> {
    node.extras().mask.as_deref().filter(|mask| mask.linked).map(|mask| mask.art.as_ref())
}

/// Walk the Repeaters that resize by their boundary alone under `extent` in a single root and its linked masks.
pub(super) fn extent_repeaters_in(root: &Node, extent: RepeaterExtent) -> impl Iterator<Item = (NodeId, &vectorcraft_doc::RepeatSpec)> {
    walk_extent_repeaters(vec![root], extent)
}

/// Rebuild the saved boundary outlines of the Repeaters [`extent_repeaters_in`] finds in the trial
/// `root`, so that a fit measures and checks the outlines a committed edit ends with.
pub(super) fn rebuild_extent_outlines(root: &mut Node, extent: RepeaterExtent) {
    let saved =
        |spec: &vectorcraft_doc::RepeatSpec| matches!(&spec.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.boundary_distortion.is_some());
    if !extent_repeaters_in(root, extent).any(|(_, spec)| saved(spec)) {
        return;
    }
    if let Some(mask) = root.extras_if_any().and_then(|extras| extras.mask.as_mut())
        && mask.linked
    {
        rebuild_extent_outlines(Arc::make_mut(&mut mask.art), extent);
    }
    if let NodeKind::Repeat(spec) = &mut root.kind {
        if spec.resizes_by_count(extent) {
            crate::cmd::repeater::rebuild_boundary_outline(spec);
        }
        return;
    }
    for child in root.children_mut().into_iter().flatten() {
        rebuild_extent_outlines(Arc::make_mut(child), extent);
    }
}

fn walk_extent_repeaters(mut pending: Vec<&Node>, extent: RepeaterExtent) -> impl Iterator<Item = (NodeId, &vectorcraft_doc::RepeatSpec)> {
    std::iter::from_fn(move || {
        while let Some(node) = pending.pop() {
            // A graph scales its art and masks whole.
            if node.extras().graph.is_some() {
                continue;
            }
            if let Some(art) = linked_mask_art(node) {
                pending.push(art);
            }
            match &node.kind {
                NodeKind::Repeat(spec) if spec.resizes_by_count(extent) => return Some((node.id, spec)),
                NodeKind::Repeat(_) => {}
                _ => pending.extend(node.children().into_iter().flatten().map(Arc::as_ref)),
            }
        }
        None
    })
}

/// What [`apply_transform`] scales besides geometry for `xf`, without noting it in the journal: a
/// fitting trial measures the art with these. A transform that scales (by its mean scale) takes
/// [`scaling_options`], and one that [`can_resize_repeater_extent`] resizes the Repeaters in the objects at `paths` of
/// `doc` as [`repeater_extent`] says.
pub(super) fn trial_scaling(s: &Session, p: &Value, xf: Affine, doc: &Document, paths: &IdMap<Vec<usize>>) -> Scaling {
    let mut sc = if Scaling::factor(xf).is_some() { scaling_options(s, p) } else { Scaling::default() };
    if can_resize_repeater_extent(xf) {
        sc.repeater_extent = ExtentUse::of(doc, paths, repeater_extent(s, p)).extent;
    }
    sc
}

/// Can `xf` resize a Grid Repeater's boundary alone: does it do more than move, and is it a stretch
/// ([`vectorcraft_doc::pattern::is_resizing_stretch`])? A turn, a reflection or a shear is not, so
/// `object.rotate`, `object.reflect` and `object.shear` never note `repeaterExtent`, and Transform
/// Each checks the layouts of only the objects whose own matrix is one.
pub(crate) fn can_resize_repeater_extent(xf: Affine) -> bool {
    vectorcraft_doc::pattern::is_resizing_stretch(xf)
}

/// Transform Patterns: do the pattern fills and strokes of `ids` transform with them (`patterns`
/// param, else General › Transform Pattern Tiles)? Noted in the journal when they or the art of their
/// linked opacity masks use a pattern, or hold generated art ([`has_pattern_tiles_at`]), so a replay
/// moves their tiles alike whatever the preference is then.
pub(crate) fn transform_patterns(s: &mut Session, p: &Value, ids: &[NodeId]) -> Result<bool> {
    let paths = s.doc()?.doc.index_paths(ids.iter().copied());
    transform_patterns_at(s, p, &paths)
}

/// Resolve for trial artwork and any objects transformed separately in the current document.
pub(crate) fn transform_patterns_with_trial(s: &mut Session, p: &Value, doc: &Document, art: NodeId, separate: &[NodeId]) -> Result<bool> {
    let uses = doc.node(art).is_some_and(uses_pattern_tiles);
    let d = &s.doc()?.doc;
    let paths = d.index_paths(separate.iter().copied());
    let uses = uses || paths.values().filter_map(|path| d.node_at(path)).any(uses_pattern_tiles);
    Ok(note_transform_patterns(s, p, uses))
}

/// [`transform_patterns`] with `paths`, the places of the objects in the document's tree, found already.
fn transform_patterns_at(s: &mut Session, p: &Value, paths: &IdMap<Vec<usize>>) -> Result<bool> {
    let d = &s.doc()?.doc;
    let uses = paths.values().filter_map(|p| d.node_at(p)).any(uses_pattern_tiles);
    Ok(note_transform_patterns(s, p, uses))
}

fn uses_pattern_tiles(node: &Node) -> bool {
    // Type flattened to a line keeps its tiles in place but still uses their pattern.
    vectorcraft_doc::pattern::keeps_pattern_transform(node) || vectorcraft_doc::pattern::uses_pattern_with_linked_masks(node)
}

fn note_transform_patterns(s: &mut Session, p: &Value, uses: bool) -> bool {
    // test-lint: allow ignored-type the commands check it with `check_switches`
    let on = bool_or(p, "patterns", s.prefs.transform_pattern_tiles);
    if uses {
        s.note_journal("patterns", json!(on));
    }
    on
}

/// The objects of `ids` in which Transform Patterns has something to move
/// ([`vectorcraft_doc::pattern::keeps_pattern_transform`]).
pub(crate) fn with_pattern_tiles(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let paths = d.index_paths(ids.iter().copied());
    let holds = |id: &NodeId| paths.get(id).and_then(|p| d.node_at(p)).is_some_and(vectorcraft_doc::pattern::keeps_pattern_transform);
    ids.iter().copied().filter(holds).collect()
}

/// Whether Transform Patterns has something to move in the objects at `paths`: the tiles of a
/// pattern, those in the art of their linked opacity masks included, or generated art, which keeps
/// the transform for the tiles of the art it draws next.
fn has_pattern_tiles_at(d: &Document, paths: &IdMap<Vec<usize>>) -> bool {
    paths.values().filter_map(|p| d.node_at(p)).any(vectorcraft_doc::pattern::keeps_pattern_transform)
}

/// Transform Objects (`objects` param, on unless it is false): off, a transform leaves the art
/// where it is and, with Transform Patterns, moves only its pattern tiles.
pub(crate) fn transforms_objects(p: &Value) -> bool {
    bool_or(p, "objects", true)
}

/// If `m` is a pure rotation (uniform unit scale, no shear/reflection, non-zero angle), returns
/// `(angle_deg_ccw, pivot_on_page)` matching `object.rotate`'s sign convention (y-down).
pub(crate) fn rotation_from_matrix(m: Affine) -> Option<(f64, Point)> {
    let [a, b, c, d, e, f] = m.as_coeffs();
    if (a - d).abs() >= 1e-9 || (b + c).abs() >= 1e-9 || (a * a + b * b - 1.0).abs() >= 1e-9 {
        return None;
    }
    let det = (1.0 - a) * (1.0 - a) + b * b;
    if det <= 1e-12 {
        return None;
    }
    let ox = ((1.0 - a) * e - b * f) / det;
    let oy = (b * e + (1.0 - a) * f) / det;
    let angle = -b.atan2(a).to_degrees();
    (ox.is_finite() && oy.is_finite() && angle.is_finite()).then_some((angle, Point::new(ox, oy)))
}

/// The `object.rotate` switches that `object.transform` shares, kept when Action Studio converts
/// a pure-rotation `object.transform` matrix into `object.rotate`.
pub(crate) const ROTATE_TRANSFORM_SWITCHES: [&str; TRANSFORM_SWITCHES.len()] = TRANSFORM_SWITCHES;

/// The on/off params of the transform commands that [`apply_transform`], [`scaling`],
/// [`transform_patterns`], [`transforms_objects`] and [`is_drawn`] read. The transform commands in
/// this file check them with [`check_switches`] before they change anything.
pub(super) const TRANSFORM_SWITCHES: [&str; 13] = [
    "copy",
    "strokes",
    "symbolArtStrokes",
    "corners",
    "patterns",
    "objects",
    "typeAreas",
    "guideBox",
    "guideLines",
    "repeaterExtent",
    "repeaterExtentDefault",
    "drawn",
    "keepBoxAngle",
];

/// `xf` on `n` with Transform Objects (`objects`, see [`transforms_objects`]) on or off. The objects
/// in `n` that are aligned to the pixel grid snap to it again ([`super::pixelgrid::keep_pixel_aligned`]).
/// `masks` is for all the objects of the edit, which go on sharing their opacity masks.
pub(crate) fn transform_node(n: &mut Node, xf: Affine, sc: Scaling, objects: bool, masks: &mut TransformedMasks) -> bool {
    let sc = sc.for_edit();
    if objects {
        n.transform_with(xf, sc, masks);
        return super::pixelgrid::keep_pixel_aligned_with(n, sc, masks);
    }
    if sc.patterns {
        transform_patterns_only_with(n, xf, masks);
    }
    false
}

/// Transform Patterns without Transform Objects for characters: each object of `moves` has the
/// pattern tiles on the characters of the type in it, and in the art of the opacity masks that move
/// with it ([`MaskScope`]), moved by its transform on the canvas. [`transform_node`] with `objects`
/// off moves the other tiles. A blend that turns a key turns the tiles on its characters too, so
/// they take the transform where the key is stored.
pub(crate) fn transform_character_tiles(d: &mut Document, moves: &[(NodeId, Affine)]) {
    /// Whether `n`, in the scope `outer`, has something to move on its characters or in its mask.
    fn holds(n: &Node, outer: MaskScope) -> bool {
        let scope = outer.at(n);
        characters_use_pattern(n, None) || n.extras().mask.as_deref().is_some_and(|m| scope.moves(m) && holds_any(&m.art, scope.mask_art()))
    }
    fn holds_any(n: &Node, outer: MaskScope) -> bool {
        holds(n, outer) || n.children().into_iter().flatten().any(|c| holds_any(c, outer.at(n)))
    }
    /// The objects at and under `n` with something to move, each with the scope around it.
    fn holders(n: &Node, outer: MaskScope, found: &mut Vec<(NodeId, MaskScope)>) {
        if holds(n, outer) {
            found.push((n.id, outer));
        }
        for c in n.children().into_iter().flatten() {
            holders(c, outer.at(n), found);
        }
    }
    /// The same for the last of `lineage`, in mask art: each with its index path from the first and
    /// how the blends in between place it.
    fn find(lineage: &mut Vec<&Node>, path: &mut Vec<usize>, outer: MaskScope, found: &mut Vec<(Vec<usize>, Affine, MaskScope)>) {
        let Some(n) = lineage.last().copied() else { return };
        if holds(n, outer) {
            found.push((path.clone(), vectorcraft_doc::hit::lineage_transform(lineage), outer));
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            lineage.push(c);
            path.push(i);
            find(lineage, path, outer.at(n), found);
            path.pop();
            lineage.pop();
        }
    }
    fn shift(n: &mut Node, m: Affine, outer: MaskScope, masks: &mut TransformedMasks) {
        transform_character_patterns(n, m);
        let scope = outer.at(n);
        let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|mask| scope.moves(mask)) else { return };
        let scope = scope.mask_art();
        if !holds_any(&mask.art, scope) {
            return;
        }
        masks.move_character_tiles(&mut mask.art, scope, m, |art, masks| {
            let mut found = vec![];
            find(&mut vec![&*art], &mut vec![], scope, &mut found);
            for (path, frame, outer) in found {
                let held = path.iter().try_fold(&mut *art, |n, &i| n.children_mut()?.get_mut(i).map(Arc::make_mut));
                if let Some(held) = held {
                    shift(held, stored_transform_in(frame, m), outer, masks);
                }
            }
        });
    }
    let paths = d.index_paths(moves.iter().map(|(id, _)| *id));
    let mut typed = vec![];
    for (id, m) in moves {
        if let Some(n) = paths.get(id).and_then(|p| d.node_at(p)) {
            let mut found = vec![];
            holders(n, MaskScope::default(), &mut found);
            typed.extend(found.into_iter().map(|(id, scope)| (id, *m, scope)));
        }
    }
    if typed.is_empty() {
        return;
    }
    let ids = || typed.iter().map(|(id, ..)| *id);
    let drawn: HashMap<NodeId, Affine> = drawn_transforms(d, ids()).into_iter().collect();
    let paths = d.index_paths(ids());
    let mut masks = TransformedMasks::default();
    for (id, m, scope) in &typed {
        if let Some(n) = paths.get(id).and_then(|p| d.node_mut_at(p)) {
            shift(n, stored_transform_in(drawn.get(id).copied().unwrap_or(Affine::IDENTITY), *m), *scope, &mut masks);
        }
    }
}

/// [`transform_node`] for an object that the blends around it draw by `frame`: `stored` transforms its
/// stored art, and `canvas` is the same transform on the canvas.
pub(crate) fn transform_node_in_frame(
    n: &mut Node,
    stored: Affine,
    canvas: Affine,
    frame: Affine,
    sc: Scaling,
    objects: bool,
    masks: &mut TransformedMasks,
) -> bool {
    if !objects || frame == Affine::IDENTITY {
        return transform_node(n, stored, sc, objects, masks);
    }
    let sc = sc.for_edit();
    if sc.repeater_extent != RepeaterExtent::Whole && sc.patterns {
        n.transform_with(stored, Scaling { pattern_frame: Some(frame), ..sc }, masks);
    } else {
        n.transform_with(stored, Scaling { patterns: false, ..sc }, masks);
        if sc.patterns {
            transform_patterns_only_with(n, canvas, masks);
        }
    }
    super::pixelgrid::keep_pixel_aligned_drawn(n, sc, frame, masks)
}

/// Returns the subset of `ids` whose nodes currently do not fall completely outside `doc.drawing_area()`.
pub(crate) fn on_drawing_area(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    if doc.canvas.is_infinite() || ids.is_empty() {
        return Vec::new();
    }
    let da = doc.drawing_area();
    let symbols = (!doc.symbols.is_empty()).then(|| doc.symbol_boxes());
    if ids.len() == 1 {
        let id = ids[0];
        return doc.node(id).is_some_and(|n| !Document::node_falls_off_rect(n, da, symbols.as_ref())).then_some(id).into_iter().collect();
    }
    let paths = doc.index_paths(ids.iter().copied());
    ids.iter()
        .copied()
        .filter(|id| paths.get(id).and_then(|p| node_arc(doc, p)).is_some_and(|n| !Document::node_falls_off_rect(&n, da, symbols.as_ref())))
        .collect()
}

/// Rejects an edit when any node that started on the drawing area (`before`) now falls completely outside it.
pub(crate) fn ensure_stayed_on_drawing_area(doc: &Document, before: &[NodeId]) -> Result<()> {
    if doc.canvas.is_infinite() || before.is_empty() {
        return Ok(());
    }
    let da = doc.drawing_area();
    let symbols = (!doc.symbols.is_empty()).then(|| doc.symbol_boxes());
    if before.len() == 1 {
        if let Some(n) = doc.node(before[0])
            && Document::node_falls_off_rect(n, da, symbols.as_ref())
        {
            return Err(crate::EngineError::Other(crate::OFF_DRAWING_AREA_ERR.into()));
        }
        return Ok(());
    }
    let paths = doc.index_paths(before.iter().copied());
    for id in before {
        if let Some(n) = paths.get(id).and_then(|p| node_arc(doc, p))
            && Document::node_falls_off_rect(&n, da, symbols.as_ref())
        {
            return Err(crate::EngineError::Other(crate::OFF_DRAWING_AREA_ERR.into()));
        }
    }
    Ok(())
}

/// Apply `xf` to `ids` (`copy` param: duplicate first; `strokes`/`corners`: see [`scaling`];
/// `patterns`: see [`transform_patterns`]; `objects`: see [`transforms_objects`]; `typeAreas`:
/// see [`resize_type_area`]; `drawn`: `xf` maps what the canvas shows, where a blend can draw a key
/// turned or away from where it is stored). Outside an interaction, records `xf` and the options it
/// used for Transform Again. In an interaction whose document is still its snapshot, a transform
/// with `copy` keeps its copies ([`preview_copies`]), and the next one that copies the same objects
/// of the same snapshot transforms those copies.
///
/// `anchors` (`ids` being the selection): with anchors selected with Direct Selection and no
/// copy, only those anchors transform, their handles with them, and the objects selected whole.
pub(crate) fn apply_transform(s: &mut Session, label: &str, ids: Vec<NodeId>, xf: Affine, p: &Value, anchors: bool) -> Result<Value> {
    apply_transform_moving_guides(s, label, ids, xf, p, anchors, Placing::default())
}

/// Apply a whole-object transform and check its targets after geometry refresh, before committing.
pub(super) fn apply_checked_transform(
    s: &mut Session,
    label: &str,
    ids: Vec<NodeId>,
    xf: Affine,
    p: &Value,
    check: &TransformCheck<'_>,
) -> Result<Value> {
    apply_transform_moving_guides(s, label, ids, xf, p, false, Placing { check: Some(check), ..Placing::default() })
}

/// Apply a Set Bounds edit and report pixel alignment for a page reference or explicit origin.
pub(super) fn apply_bounds_transform(s: &mut Session, ids: Vec<NodeId>, xf: Affine, p: &Value, anchors: bool, warn_on_snap: bool) -> Result<Value> {
    let placing = Placing { warn_on_snap, ..Placing::default() }.with_key(s, p, &ids)?;
    apply_transform_moving_guides(s, "Transform", ids, xf, p, anchors, placing)
}

/// [`apply_transform`] for a command that only ever moves, by `(dx, dy)`: its journal entry gets no `guideBox`, as a
/// move makes no guide path.
pub(crate) fn apply_move(s: &mut Session, label: &str, ids: Vec<NodeId>, (dx, dy): (f64, f64), p: &Value) -> Result<Value> {
    apply_transform_moving_guides(s, label, ids, Affine::translate((dx, dy)), p, true, Placing { pure_move: true, ..Placing::default() })
}

type TransformCheck<'a> = dyn Fn(&Document, &[NodeId]) -> Result<()> + 'a;

/// How [`apply_transform_moving_guides`] places and checks its targets.
#[derive(Clone, Copy, Default)]
struct Placing<'a> {
    /// The key object that takes the matrix when each other object transforms about its own center.
    each_key: Option<NodeId>,
    /// The selected ruler guides move by this instead of by the transform's translation.
    guides: Option<Vec2>,
    /// Each copy goes directly below its original instead of above it.
    below: bool,
    /// The command only ever moves (Move, Nudge, Move Guide), so its journal entry needs no `guideBox`.
    pure_move: bool,
    /// Report snapping when a Set Bounds edit requested a page reference or an explicit origin.
    warn_on_snap: bool,
    /// Check the whole objects after the edit refreshes their geometry.
    check: Option<&'a TransformCheck<'a>>,
}

impl Placing<'_> {
    /// Resolve and record the per-object mode of a command that accepts `keyObjectEach`.
    fn with_key(mut self, s: &mut Session, p: &Value, ids: &[NodeId]) -> Result<Self> {
        self.each_key = transforms_each_by(s, p, ids)?;
        if bool_or(p, KEY_OBJECT_EACH, false) {
            s.note_journal(KEY_OBJECT_EACH, json!(self.each_key.is_some()));
        }
        Ok(self)
    }
}

/// Whether the transform moves selected ruler guides along with the objects.
pub(super) fn transforms_ruler_guides(p: &Value) -> bool {
    transforms_objects(p) && p.get("ids").is_none_or(Value::is_null)
}

/// The `guideBox` and `guideLines` of a transform: whether a guide path made from a ruler guide gets its box turned
/// with it, and whether a ruler guide turned to an angle stays a ruler guide.
pub(super) fn guide_options(s: &Session, p: &Value) -> (bool, bool) {
    // A guide path made from a ruler guide gets its box turned with it ([`Document::transform_ruler_guides`]) unless
    // `guideBox` is false. A saved step without `guideBox` was recorded before such boxes turned: its path stays
    // square to the page, so a later absolute rotation in the same recording turns as far as when it was recorded.
    let turn_box = p.get("guideBox").and_then(Value::as_bool).unwrap_or(!s.replaying());
    // A ruler guide turned to an angle stays a ruler guide unless `guideLines` is false. A saved step without
    // `guideLines` was recorded before ruler guides could be angled: it makes a guide path, as it did then.
    let guide_lines = p.get("guideLines").and_then(Value::as_bool).unwrap_or(!s.replaying());
    (turn_box, guide_lines)
}

pub(super) fn angled_guides(turn_box: bool, guide_lines: bool) -> AngledGuides {
    if guide_lines { AngledGuides::Ruler } else { AngledGuides::Path { turn_box } }
}

pub(super) fn is_translation(xf: Affine) -> bool {
    let c = xf.as_coeffs();
    (c[0] - 1.0).abs() < 1e-9 && c[1].abs() < 1e-9 && c[2].abs() < 1e-9 && (c[3] - 1.0).abs() < 1e-9
}

/// Move selected ruler guides by `delta` for a translation, or transform their lines with `xf`.
pub(super) fn transform_selected_guides(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    xf: Affine,
    angled: AngledGuides,
    delta: Option<Vec2>,
) -> Vec<NodeId> {
    if let Some(delta) = delta {
        if delta != Vec2::ZERO {
            for i in sel.guides.clone() {
                d.edit_ruler_guide(i, |g| *g = g.moved(delta));
            }
        }
        vec![]
    } else {
        d.transform_ruler_guides(sel, xf, angled)
    }
}

/// The switch of `object.transform` and `object.setBounds` that transforms each selected object about its own center,
/// measured by the key object ([`transforms_each_by`]).
pub(crate) const KEY_OBJECT_EACH: &str = "keyObjectEach";

/// The key object of a transform of the selected `ids` with params `p` that gives each of them a transform of its own
/// ([`KEY_OBJECT_EACH`]). `None` without the switch, for `ids` given by the caller, for copies and pattern tiles
/// alone, and for a selection without a key object to measure by ([`transform_each_key`]): one transform then takes
/// them all.
pub(crate) fn transforms_each_by(s: &Session, p: &Value, ids: &[NodeId]) -> Result<Option<NodeId>> {
    // test-lint: allow ignored-type `object.transform` and `object.transformAgain` checked it, and `object.setBounds` has no `copy`
    if !bool_or(p, KEY_OBJECT_EACH, false) || bool_or(p, "copy", false) || !transforms_objects(p) || p.get("ids").is_some_and(|ids| !ids.is_null()) {
        return Ok(None);
    }
    let st = s.doc()?;
    Ok(transform_each_key(&st.doc, &st.selection).filter(|key| ids.contains(key)))
}

/// The transform each object of a step takes on the canvas.
struct OwnTransforms {
    /// The transform of an object that has none of its own.
    shared: Affine,
    own: HashMap<NodeId, Affine>,
}

impl OwnTransforms {
    /// `xf` for every object. With a key object (`each_key`), the key object takes `xf` and each other object of `ids`
    /// scales, turns, slants and reflects as much about the center of its own bounding box ([`Session::box_centers`],
    /// with `drawn` where the canvas shows it). A move goes to all of them.
    fn new(s: &Session, ids: &[NodeId], each_key: Option<NodeId>, xf: Affine, drawn: bool) -> Self {
        let Some(key) = each_key.filter(|_| !is_translation(xf)) else { return Self { shared: xf, own: HashMap::new() } };
        let linear = xf.with_translation(Vec2::ZERO);
        let others: Vec<NodeId> = ids.iter().copied().filter(|id| *id != key).collect();
        let own = s.box_centers(&others, drawn).into_iter().map(|(id, center)| (id, about(center, linear))).collect();
        Self { shared: xf, own }
    }

    fn of(&self, id: &NodeId) -> Affine {
        self.own.get(id).copied().unwrap_or(self.shared)
    }
}

/// [`apply_transform`], with the selected ruler guides moved by `placing.guides` instead of by the
/// translation `xf` when given (a nudge along a turned Constrain Angle moves the art along it and
/// the guides along the page's axes), and with each copy directly below its original with
/// `placing.below`.
fn apply_transform_moving_guides(
    s: &mut Session,
    label: &str,
    ids: Vec<NodeId>,
    xf: Affine,
    p: &Value,
    anchors: bool,
    placing: Placing<'_>,
) -> Result<Value> {
    let Placing { each_key, guides, below, pure_move, warn_on_snap, check } = placing;
    let copy = bool_or(p, "copy", false);
    let areas = bool_or(p, "typeAreas", false);
    let objects = transforms_objects(p);
    let drawn = is_drawn(p);
    let (turn_box, guide_lines) = guide_options(s, p);
    let keep_box_angle = bool_or(p, "keepBoxAngle", false);
    let angled = angled_guides(turn_box && !keep_box_angle, guide_lines);
    let mut sc = if Scaling::factor(xf).is_some() { scaling(s, p) } else { Scaling::default() };
    // The places of `ids`, found in one walk for Transform Patterns and for the edit below.
    let paths = s.doc()?.doc.index_paths(ids.iter().copied());
    sc.patterns = transform_patterns_at(s, p, &paths)?;
    let c = xf.as_coeffs();
    let is_translation = is_translation(xf);
    if can_resize_repeater_extent(xf) {
        let resize = ExtentUse::of(&s.doc()?.doc, &paths, repeater_extent(s, p));
        resize.note(s);
        sc.repeater_extent = resize.extent;
        sc.repeater_choice = resize.undecided;
    }
    // Shear operations keep the boxes' angles (a shear slants the axes instead of turning them).
    sc.keep_box_angle = keep_box_angle;
    let delta = guides.unwrap_or(Vec2::new(c[4], c[5]));
    // The selected ruler guides transform with the selection: a move moves them, and any other
    // transform maps the line each one stands for ([`Document::transform_ruler_guides`]).
    let with_guides = transforms_ruler_guides(p);
    // A transform that leaves every guide where it is (a scale of a guide along its own line)
    // changes no guide; with a copy, the guides are copied all the same.
    let has_guides = with_guides && {
        let d = &s.doc()?.doc;
        let same = |g: &vectorcraft_doc::Guide| {
            d.transformed_guide(g, xf) == Some(vectorcraft_doc::GuideTransform { vertical: g.vertical, pos: g.pos, angle: g.angle })
        };
        editable_guides(s)?.iter().any(|g| is_translation || copy || !same(g))
    };
    // A transform of ids that name no object, or an identity transform without a copy, moves
    // nothing: the document and its undo history stay as they are, and Transform Again repeats it.
    // With a copy, the reply lists the copies, and there are none.
    // With Transform Objects off and no copy, one that has no pattern tiles to move changes nothing
    // either, and Transform Again keeps the transform before it, as after a preview that changed
    // nothing.
    let no_tiles = !objects && !copy && !(sc.patterns && has_pattern_tiles_at(&s.doc()?.doc, &paths));
    // An edit normally preserves the tree positions already found here. Settling an active
    // typing session can change the document before the edit closure runs, so look up again then.
    let reindex = copy || (!s.previewing && crate::cmd::typing_in_progress(s));
    let none = paths.is_empty() && !has_guides;
    // A move of direct-selected anchors may re-map the handles beside them (`interpolate`).
    let mut interpolate = None;
    let mut snapped = false;
    let edited;
    let ids = if anchors && objects && !copy && !s.doc()?.selection.anchors.is_empty() {
        if c[..4] == [1.0, 0.0, 0.0, 1.0] {
            interpolate = Some(crate::cmd::path::interpolates_handles(s, p, label)?);
        }
        let mut ids = ids;
        edited = xf != Affine::IDENTITY;
        if edited {
            let move_guides = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| {
                transform_selected_guides(d, sel, xf, angled, is_translation.then_some(delta))
            };
            let (guide_paths, aligned) = crate::cmd::path::transform_anchors(s, label, xf, sc, interpolate.unwrap_or(false), move_guides, drawn)?;
            ids.extend(guide_paths);
            snapped = aligned;
        }
        ids
    } else if none || no_tiles || (!copy && xf == Affine::IDENTITY) {
        edited = false;
        let targets = if copy { vec![] } else { ids };
        if let Some(check) = check {
            check(&s.doc()?.doc, &targets)?;
        }
        targets
    } else {
        edited = true;
        let kept = if copy { preview_copies(s, &ids, with_guides, below)? } else { None };
        // A move of whole objects, not of copies (which `reindex` covers): the document before it,
        // and the moved objects as the transform left them, for [`moved_by`] to check after the edit.
        let from = (objects && !areas && !reindex && c[..4] == [1.0, 0.0, 0.0, 1.0]).then(|| s.doc().map(|st| st.doc.clone())).transpose()?;
        let mut held: Vec<(Vec<usize>, Arc<Node>)> = vec![];
        // The objects a blend places, and the keys whose copies keep that placement.
        let doc = &s.doc()?.doc;
        let frames: HashMap<NodeId, Affine> =
            if drawn && objects { drawn_transforms(doc, ids.iter().copied()).into_iter().collect() } else { HashMap::new() };
        let own = OwnTransforms::new(s, &ids, each_key, xf, drawn);
        // Where blends draw older envelopes, whose contents turn from there also without `drawn`.
        let corners = doc.corner_placements(ids.iter().copied().filter(|_| objects && !is_translation));
        let copied_keys = HeldKeys::of(doc, ids.iter().copied().filter(|_| drawn && objects && copy));
        let originals: Vec<NodeId> = ids.iter().copied().filter(|id| paths.contains_key(id)).collect();
        let transform_mesh = |doc: &Document, id| {
            let ancestors = doc.ancestry(id)?;
            let moved = ids.iter().find(|id| ancestors.contains(id)).filter(|_| objects && !copy)?;
            let frame = frames.get(moved).copied().unwrap_or(Affine::IDENTITY);
            Some((stored_transform_in(frame, own.of(moved)), sc))
        };
        let mesh_effect = crate::cmd::globaledit::MeshEffect::Transform(&transform_mesh);
        let outer_suppression = s.suppress_step_subject;
        s.suppress_step_subject |= !objects;
        let extent_check = RepeaterExtentCheck::default();
        // The transformed objects or their copies, for `check`.
        let made: RefCell<Vec<NodeId>> = RefCell::default();
        let edit = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| {
            let mut targets = match &kept {
                // The document becomes the snapshot with the kept copies, untransformed, and the
                // loop below transforms only the copies.
                Some(k) => {
                    *d = Document::clone(&k.doc);
                    sel.clone_from(&k.selection);
                    k.ids.clone()
                }
                None if copy => {
                    let guide_copies = if with_guides {
                        let copies: Vec<_> = sel.guides.iter().filter_map(|&i| d.ruler_guide(i)).collect();
                        (!copies.is_empty()).then_some(copies)
                    } else {
                        None
                    };
                    let new_ids = duplicate_beside(d, sel, &ids, Affine::IDENTITY, below)?;
                    if let Some(copies) = guide_copies {
                        sel.guides = copies.iter().map(|g| d.add_ruler_guide(g)).collect();
                    }
                    new_ids
                }
                None => ids.clone(),
            };
            // The layout check compares the refreshed document with the document before the transform, including copies.
            let before_extent = (objects && sc.repeater_extent != RepeaterExtent::Whole).then(|| Document::clone(d));
            // Pattern editing with Move Tile with Art: the tile art's bounds before a move.
            let moves_only = c[0] == 1.0 && c[1] == 0.0 && c[2] == 0.0 && c[3] == 1.0;
            let tile_art = if objects && !copy && moves_only { crate::cmd::patterncmds::tile_art_bounds(d) } else { None };
            // Transforms don't move nodes in the tree, so reuse the paths found for the no-copy
            // case; copies and a settled typing session need paths from the edited document.
            let paths = if reindex { d.index_paths(targets.iter().copied()) } else { paths };
            let mut extent_targets = Vec::new();
            let turned_copies = copy && !(frames.is_empty() && corners.is_empty() && copied_keys.is_empty());
            let copies: Vec<(NodeId, NodeId)> = if turned_copies { originals.iter().copied().zip(targets.iter().copied()).collect() } else { vec![] };
            let copied_from: HashMap<NodeId, NodeId> = copies.iter().map(|(from, to)| (*to, *from)).collect();
            let frame_for = |id: &NodeId| frames.get(copied_from.get(id).unwrap_or(id)).copied().unwrap_or(Affine::IDENTITY);
            let check_da = objects && !d.canvas.is_infinite();
            let da = d.drawing_area();
            let has_symbols = check_da && !d.symbols.is_empty();
            // Capture pre-move on-area membership via `paths` (zero id lookups) before mutating nodes.
            let mut on_area_before: Vec<NodeId> = if has_symbols {
                let symbols = d.symbol_boxes();
                targets
                    .iter()
                    .copied()
                    .filter(|id| paths.get(id).and_then(|p| node_arc(d, p)).is_some_and(|n| !Document::node_falls_off_rect(&n, da, Some(&symbols))))
                    .collect()
            } else {
                Vec::new()
            };
            let mut masks = TransformedMasks::default();
            for id in &targets {
                let Some(n) = paths.get(id).and_then(|p| d.node_mut_at(p)) else { continue };
                if check_da && !has_symbols && !Document::node_falls_off_rect(n, da, None) {
                    on_area_before.push(*id);
                }
                let frame = frame_for(id);
                let xf = own.of(id);
                let by = stored_transform_in(frame, xf);
                if !(objects && areas && resize_type_area(n, by, sc.patterns.then_some(xf))) {
                    // A frame out of reach is refused: transforming the object would scale its type.
                    if objects && areas && super::bounds::area_text(n).is_some() {
                        return Err(bad("object.transform", "an area type frame would reach past the canvas"));
                    }
                    if let Some(placement) = corners.get(copied_from.get(id).unwrap_or(id)) {
                        n.start_corner_axes(*placement, Some((by, sc.repeater_extent)));
                    }
                    snapped |= transform_node_in_frame(n, by, xf, frame, sc, objects, &mut masks);
                    if before_extent.is_some() {
                        extent_targets.push(*id);
                    }
                }
            }
            if !objects && sc.patterns {
                let moves: Vec<(NodeId, Affine)> = targets.iter().map(|id| (*id, xf)).collect();
                transform_character_tiles(d, &moves);
            }
            copied_keys.of_copies(&copies).hold(d);
            // Holding them makes any later change to them copy them first, which `moved_by` sees.
            if from.is_some() {
                held = targets.iter().filter_map(|id| paths.get(id)).filter_map(|p| Some((p.clone(), node_arc(d, p)?))).collect();
            }
            if objects {
                // The transforms above leave every object at its place, so `paths` still holds them.
                for id in &targets {
                    if let Some(path) = paths.get(id) {
                        let frame = frame_for(id);
                        snapped |= if frame == Affine::IDENTITY {
                            super::pixelgrid::keep_compound_aligned_at(d, path, sc, &mut masks)
                        } else {
                            super::pixelgrid::keep_compound_aligned_drawn(d, *id, sc, frame, &mut masks)
                        };
                    }
                }
                if !on_area_before.is_empty() {
                    let symbols = has_symbols.then(|| d.symbol_boxes());
                    for id in &on_area_before {
                        if let Some(n) = paths.get(id).and_then(|p| node_arc(d, p))
                            && Document::node_falls_off_rect(&n, da, symbols.as_ref())
                        {
                            return Err(crate::EngineError::Other(crate::interaction::OFF_DRAWING_AREA_ERR.into()));
                        }
                    }
                }
                // Moving all of the tile art moves the tile as far.
                if let Some(before) = tile_art {
                    crate::cmd::patterncmds::move_tile_with_art(d, &targets, before);
                }
            }
            if with_guides {
                targets.extend(transform_selected_guides(d, sel, xf, angled, is_translation.then_some(delta)));
            }
            if check.is_some() {
                made.borrow_mut().clone_from(&targets);
            }
            if let Some(before) = before_extent {
                extent_check.record(before, extent_targets, sc.repeater_extent);
            }
            Ok(targets)
        };
        let keeping = if drawn && objects { ids.clone() } else { vec![] };
        let validate = |phase: EditValidation<'_>| {
            if let (Some(check), EditValidation::BeforeCommit { doc, .. }) = (check, &phase) {
                check(doc, &made.borrow())?;
            }
            extent_check.validate(phase, label)
        };
        let edited = holding(s, keeping, |s| s.edit_reporting_snap_validated(label, mesh_effect, edit, validate));
        s.suppress_step_subject = outer_suppression;
        let (targets, refreshed) = edited?;
        snapped |= refreshed;
        let st = s.doc_mut()?;
        st.moved = from.and_then(|from| moved_by(&from, st, &held, Vec2::new(c[4], c[5])));
        targets
    };
    // Every command that does more than move notes the resolved value, whatever is selected or the resolved matrix:
    // replaying on another selection can resolve an oblique matrix even where this one is square to the page.
    if !pure_move {
        s.note_journal("guideBox", json!(turn_box));
        s.note_journal("guideLines", json!(guide_lines));
    }
    let in_batch = s.batch_stash.is_some();
    let st = s.doc_mut()?;
    if TransformAgain::keeps_step(st, in_batch) && !no_tiles {
        let mut options = json!({ "copy": copy, "typeAreas": areas, "patterns": sc.patterns, "objects": objects });
        // Without repeaterExtent, Transform Again resizes each Repeater as its own choice says.
        if let Some(on) = repeater_extent_option(p) {
            options["repeaterExtent"] = json!(on && can_resize_repeater_extent(xf));
        }
        // A shear's repeat keeps the boxes' angles too.
        if sc.keep_box_angle {
            options["keepBoxAngle"] = json!(true);
        }
        // Transform Again repeats what this step did, not a request that no key object could take.
        if each_key.is_some() {
            options[KEY_OBJECT_EACH] = json!(true);
        }
        // Only non-translations need the guide options for Transform Again.
        if !is_translation {
            options["guideBox"] = json!(turn_box);
            options["guideLines"] = json!(guide_lines);
        } else if delta != xf.translation() {
            options[crate::history::GUIDE_STEP] = json!([delta.x, delta.y]);
        }
        if Scaling::factor(xf).is_some() {
            options["strokes"] = json!(sc.strokes);
            options["corners"] = json!(!sc.keep_corners);
            if sc.strokes {
                options["symbolArtStrokes"] = json!(sc.symbol_art_strokes);
            }
        }
        if let Some(on) = interpolate {
            options["interpolate"] = json!(on);
        }
        // A transform on the canvas repeated on objects that no blend turns stays one for the next repeat.
        if drawn {
            options["drawn"] = json!(true);
        }
        // Repeated on shapes without neighbors, a move that takes them along does so for the next repeat.
        for key in [crate::history::NEIGHBORS, crate::history::NEIGHBORS_IN_OUTLINE] {
            if bool_or(p, key, false) {
                options[key] = json!(true);
            }
        }
        TransformAgain::record_step(st, in_batch, edited, Some(LastTransform::Matrix(xf, options)), None);
    }
    let mut reply = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    if warn_on_snap && snapped {
        reply["warning"] = json!("Pixel alignment takes precedence and can move the reference point or origin.");
    }
    Ok(reply)
}

/// The node at index path `path` of `d`, shared.
fn node_arc(d: &Document, path: &[usize]) -> Option<Arc<Node>> {
    let (first, rest) = path.split_first()?;
    let mut cur = d.layers.get(*first)?;
    for &i in rest {
        cur = cur.children()?.get(i)?;
    }
    Some(cur.clone())
}

/// The [`crate::Moved`] of a move by `by` that took `from` to the document of `st`, given the moved
/// objects as the transform left them (`held`, each with its index path). `None` unless every moved
/// object is still that node at its path, none is inside a blend (whose spine follows its
/// members, and which can turn them along it), and every object the selection shows, the key object
/// and the key anchor's object included, is a moved object or inside one. A pass after the
/// transform that changes a moved object, such as the one that snaps moved pixel-aligned objects to
/// the pixel grid again ([`super::pixelgrid::refresh`]), copies it first, so it is no longer that
/// node. The checks read the nodes at their paths and look nothing up by id.
fn moved_by(from: &Arc<Document>, st: &crate::DocState, held: &[(Vec<usize>, Arc<Node>)], by: Vec2) -> Option<crate::Moved> {
    let d = &st.doc;
    let unchanged = |(p, n): &(Vec<usize>, Arc<Node>)| d.node_at(p).is_some_and(|now| std::ptr::eq(now, Arc::as_ptr(n)));
    if held.is_empty() || !held.iter().all(unchanged) {
        return None;
    }
    // The node at each path is the moved object, so the nodes it is in are those at the shorter paths.
    let in_blend = |p: &[usize]| {
        (1..p.len()).any(|len| p.get(..len).and_then(|up| d.node_at(up)).is_some_and(|holder| matches!(holder.kind, NodeKind::Blend { .. })))
    };
    if held.iter().any(|(p, _)| in_blend(p)) {
        return None;
    }
    let mut moved = std::collections::HashSet::new();
    for (_, n) in held {
        n.walk(&mut |c| {
            moved.insert(c.id);
        });
    }
    let sel = &st.selection;
    let mut shown = sel.objects.iter().copied().chain(sel.key).chain(sel.key_anchor.map(|(id, _)| id));
    if !shown.all(|id| moved.contains(&id)) {
        return None;
    }
    Some(crate::Moved { from: Arc::downgrade(from), to: Arc::downgrade(d), by, selection: sel.clone() })
}

/// Returns the copies of `roots` for a transform or a perspective edit with `copy` in an interaction
/// whose document is still its snapshot, as in a preview ([`Session::preview`] puts the snapshot
/// back first). These are the copies the interaction keeps when they were made of that snapshot for
/// the same `roots` on the same side (`below`: directly below each original); otherwise this copies
/// `roots` with [`duplicate_beside`] in a clone of the snapshot, untransformed, and the interaction
/// keeps that clone. It returns `None` outside an interaction,
/// and when the document is no longer the snapshot, as for a command run in a typing session or a
/// script batch after an earlier edit there: the command then copies the current document.
pub(crate) fn preview_copies(s: &mut Session, roots: &[NodeId], with_guides: bool, below: bool) -> Result<Option<Arc<crate::PreviewCopies>>> {
    let st = s.doc_mut()?;
    let Some(it) = &mut st.interaction else { return Ok(None) };
    if !Arc::ptr_eq(&st.doc, &it.doc) {
        return Ok(None);
    }
    let has_guide_copies = with_guides && !st.selection.guides.is_empty();
    if let Some(k) = &it.copies
        && Arc::ptr_eq(&k.from, &it.doc)
        && k.roots == roots
        && k.below == below
        && (k.selection.guides.is_empty() != has_guide_copies)
    {
        return Ok(Some(k.clone()));
    }
    let mut doc = it.doc.clone();
    let mut selection = st.selection.clone();
    let ids = duplicate_beside(Arc::make_mut(&mut doc), &mut selection, roots, Affine::IDENTITY, below)?;
    if has_guide_copies {
        let d = Arc::make_mut(&mut doc);
        let copies: Vec<_> = st.selection.guides.iter().filter_map(|&i| d.ruler_guide(i)).collect();
        selection.guides = copies.iter().map(|g| d.add_ruler_guide(g)).collect();
    }
    let k = Arc::new(crate::PreviewCopies { from: it.doc.clone(), roots: roots.to_vec(), below, doc, selection, ids });
    it.copies = Some(k.clone());
    Ok(Some(k))
}

/// Area type resized by its bounding box: `xf` reshapes its frame (the type area) and the text
/// reflows at its size. False for anything else (and type in perspective), which transforms as
/// usual. Gradients follow the frame without scaling stroke weights or characters; pattern
/// tiles take `patterns`, and stay without it.
pub(super) fn resize_type_area(n: &mut Node, xf: Affine, patterns: Option<Affine>) -> bool {
    if n.extras().perspective.is_some() {
        return false;
    }
    let NodeKind::Text(t) = &mut n.kind else { return false };
    let paint = t.type_path_paint.clone();
    let original = t.kind.clone();
    if crate::cmd::typecmd::reshape_area_with(t, |t| t.transform_area(xf)) {
        t.type_path_paint = paint.clone();
        let changed = std::mem::replace(&mut t.kind, original);
        t.transform_type_path_paint(xf, &vectorcraft_doc::Scaling::default());
        t.kind = changed;
        if let Some(tiles) = patterns
            && paint.is_some()
            && let Some(mut shape) = super::super::typepath::shape_of(n)
        {
            vectorcraft_doc::pattern::transform_pattern_paints(&mut shape, tiles);
            if let NodeKind::Text(t) = &mut n.kind {
                t.type_path_paint = Some(Box::new((*shape.appearance).clone()));
            }
        }
        true
    } else {
        t.type_path_paint = paint;
        false
    }
}

pub(super) fn transform(s: &mut Session, p: &Value) -> Result<Value> {
    transform_with_snap_warning(s, p, false)
}

/// For a Set Bounds preview rewritten to a matrix, keep the warning context of the original edit.
pub(crate) fn transform_with_snap_warning(s: &mut Session, p: &Value, warn_on_snap: bool) -> Result<Value> {
    check_switches(p, &TRANSFORM_SWITCHES, "object.transform")?;
    check_switches(p, &["anchors", "releaseOutside", "interpolate", "drawBehind", KEY_OBJECT_EACH], "object.transform")?;
    // An Alt-drag copy in Draw Behind goes directly below its original.
    let below = bool_or(p, "drawBehind", false) && bool_or(p, "copy", false) && s.draw_mode == crate::DrawMode::Behind;
    let m = matrix_param(p, "matrix").ok_or_else(|| bad("object.transform", "missing matrix [a,b,c,d,e,f]"))?;
    // An object selected in a symbol instance's art stays where the symbol puts it: the selection
    // is left as it is, and the reply's warning goes to the status bar.
    if p.get("ids").is_none() && crate::cmd::brushsym::selected_part(s)?.is_some() {
        s.rotate_pivot_rel = None;
        return Ok(json!({ "warning": crate::cmd::brushsym::part_only().to_string() }));
    }
    let (ids, anchors) = match ids_param(p, "ids", "object.transform")? {
        // An object listed twice is copied twice, and without `copy` transforms once.
        Some(v) if bool_or(p, "copy", false) => (outermost(&s.doc()?.doc, v), false),
        Some(v) => (outermost_once(&s.doc()?.doc, v), false),
        None => (selected_roots_to_transform(s)?, bool_or(p, "anchors", false)),
    };
    let placing = Placing { below, warn_on_snap, ..Placing::default() }.with_key(s, p, &ids)?;
    if s.depth == s.note_depth {
        s.rotate_pivot_rel = if p.get("ids").is_none() && !anchors { matrix_relative_pivot(s, p, &ids, placing.each_key, m) } else { None };
    }
    // Shaper's Construction mode: an original shape moved wholly outside its group's bounds leaves
    // the group.
    let moved = if bool_or(p, "releaseOutside", false) && !bool_or(p, "copy", false) && !anchors {
        crate::cmd::shaper::moving_sources(s, &ids)?
    } else {
        vec![]
    };
    // Outside a drag and an undo group, the move and the removal are one undo step, named for the
    // removal when there is one.
    let grouped = !moved.is_empty() && s.doc()?.interaction.is_none() && s.doc()?.undo_group.is_none();
    if grouped {
        s.begin_named_undo_group(None);
    }
    let mut r = apply_transform_moving_guides(s, "Transform", ids, m, p, anchors, placing);
    let released = match &r {
        Ok(_) if !moved.is_empty() => crate::cmd::shaper::release_outside(s, &moved),
        _ => Ok(Released::None),
    };
    if grouped && let Some(st) = s.active_mut() {
        st.undo_group = None;
        if matches!(released, Ok(Released::Taken { .. }))
            && let Some(e) = st.history.undo.last_mut()
        {
            e.label = "Remove from Shaper Group".into();
        }
    }
    match (released?, &mut r) {
        (Released::Refused(e), Ok(reply)) => {
            let kept = format!("The shape stays in its Shaper Group: {e}");
            reply["warning"] = match reply["warning"].as_str() {
                Some(warning) => json!(format!("{warning} {kept}")),
                None => json!(kept),
            };
        }
        (Released::Taken { wrap_dropped }, Ok(reply)) => warn_dropped(reply, wrap_dropped),
        _ => {}
    }
    r
}

pub(super) fn move_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    check_numbers(p, &["dx", "dy"], "object.move")?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.move")?;
    check_switches(p, &["interpolate"], "object.move")?;
    let ids = selected_roots_to_transform(s)?;
    apply_move(s, "Move", ids, (f64_or(p, "dx", 0.0), f64_or(p, "dy", 0.0)), p)
}

/// The arrow keys' step `(dx, dy)` (page axes, y down) along the x and y axes turned by General ›
/// Constrain Angle (`deg`, counter-clockwise on the page): with 30°, → moves 30° up from the
/// horizontal, as the reference app's arrow keys follow the constrain angle (users set it to −90°
/// to nudge along a view rotated by 90°:
/// <https://community.adobe.com/t5/illustrator-discussions/arrow-keys-and-ruler-guides-not-adjusted-when-using-rotate-view/m-p/12489564>).
pub(crate) fn along_constrain_angle(dx: f64, dy: f64, deg: f64) -> (f64, f64) {
    // Whole turns are the page's axes, exactly; quarter turns are exact too.
    let Some(axes) = craft_geom::constrain_axes(deg) else { return (dx, dy) };
    let v = axes * Point::new(dx, dy);
    (v.x, v.y)
}

pub(crate) use vectorcraft_tools::nudge_step;

/// Returns the page offsets for art and anchors, then for ruler guides, with y down.
/// Uses the keyboard increment of `s` ([`Session::keyboard_increment`]) and its constrain angle
/// unless `gridDelta` gives the offsets.
/// Returns an error for a nonnumeric `dx` or `dy`, a non-boolean `big` or `fine`,
/// or a `gridDelta` other than an array of two finite numbers.
pub fn nudge_distance(s: &Session, p: &Value) -> Result<(Vec2, Vec2)> {
    check_numbers(p, &["dx", "dy"], "object.nudge")?;
    check_switches(p, &["big", "fine"], "object.nudge")?;
    // The canvas records its resolved grid displacement so actions replay the move independently
    // of the current snapping preference and Transform panel reference point. It is an offset on the
    // page, which guides and art both move by.
    if crate::cmd::given(p, "gridDelta").is_some() {
        let delta = point_param(p, "gridDelta")
            .filter(|delta| p["gridDelta"].as_array().is_some_and(|a| a.len() == 2) && delta.x.is_finite() && delta.y.is_finite())
            .ok_or_else(|| bad("object.nudge", "gridDelta must be [dx, dy] with finite numbers"))?;
        return Ok((delta.to_vec2(), delta.to_vec2()));
    }
    let k = nudge_step(s.keyboard_increment(), bool_or(p, "big", false), bool_or(p, "fine", false));
    let (dx, dy) = (f64_or(p, "dx", 0.0) * k, f64_or(p, "dy", 0.0) * k);
    // Guides keep to the page's axes; art and anchors move along the constrain angle's.
    let (ax, ay) = along_constrain_angle(dx, dy, s.prefs.constrain_angle);
    Ok((Vec2::new(ax, ay), Vec2::new(dx, dy)))
}

/// `object.nudge`, the arrow keys: the selected anchors, else the selected objects (and the ruler
/// guides selected with either), else the selected ruler guides move by [`nudge_distance`], in one undo step.
pub(super) fn nudge(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &TRANSFORM_SWITCHES, "object.nudge")?;
    check_switches(p, &["interpolate"], "object.nudge")?;
    let (Vec2 { x: dx, y: dy }, Vec2 { x: gx, y: gy }) = nudge_distance(s, p)?;
    let objects = transforms_objects(p);
    let with = p.get("with").is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty));
    let mesh_points = crate::cmd::given(p, "meshPoints").is_some();
    let anchors = !s.doc()?.selection.anchors.is_empty();
    if mesh_points && !objects {
        return Err(bad("object.nudge", "`meshPoints` moves art, and `objects` is false"));
    }
    if mesh_points && bool_or(p, "typeAreas", false) {
        return Err(bad("object.nudge", "`meshPoints` and `typeAreas: true` cannot be used together"));
    }
    if mesh_points && !anchors && bool_or(p, "copy", false) {
        return Err(bad("object.nudge", "`copy` copies whole objects: leave `meshPoints` out"));
    }
    if with && !anchors && bool_or(p, "typeAreas", false) {
        return Err(bad("object.nudge", "`with` and `typeAreas: true` cannot be used together without selected anchors"));
    }
    if with && !anchors && bool_or(p, "copy", false) {
        return Err(bad("object.nudge", "`copy` copies whole objects: leave `with` out"));
    }
    if with && !(objects && !s.doc()?.selection.objects.is_empty()) {
        return Err(bad("object.nudge", "`with` moves with the selected anchors or objects, and none move"));
    }
    if objects && (anchors || mesh_points || with) {
        // When the anchors move by 0, the document and its undo history stay as they are. The anchors
        // `with` lists and the points `meshPoints` lists are checked all the same.
        if dx == 0.0 && dy == 0.0 && !with && !mesh_points {
            return ok();
        }
        let mut q = crate::cmd::passed_on(p, &["patterns", "interpolate", "with", "meshPoints", "drawn"]);
        (q["dx"], q["dy"]) = (json!(dx), json!(dy));
        // Selected anchors move on the canvas. With neighbors, whole-object moves default to canvas offsets.
        if anchors || (with && crate::cmd::given(&q, "drawn").is_none()) {
            q["drawn"] = json!(true);
        }
        return crate::cmd::path::nudge_anchors(s, &q, Vec2::new(gx, gy));
    }
    if objects && s.doc()?.selection.is_empty() {
        let copy = bool_or(p, "copy", false);
        // When guides move by 0 without a copy, the document and its undo history stay as they are.
        if gx == 0.0 && gy == 0.0 && !copy {
            return ok();
        }
        return crate::cmd::docmenu::guide_move(s, &json!({ "dx": gx, "dy": gy, "copy": copy }));
    }
    let ids = selected_roots_to_transform(s)?;
    apply_transform_moving_guides(
        s,
        "Move",
        ids,
        Affine::translate((dx, dy)),
        p,
        true,
        Placing { guides: Some(Vec2::new(gx, gy)), pure_move: true, ..Placing::default() },
    )
}

pub(super) fn about(o: Point, a: Affine) -> Affine {
    Affine::translate(o.to_vec2()) * a * Affine::translate(-o.to_vec2())
}

pub(super) fn rotate(s: &mut Session, p: &Value) -> Result<Value> {
    check_numbers(p, &["angle"], "object.rotate")?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.rotate")?;
    check_switches(p, &["absolute"], "object.rotate")?;
    check_origin(p, "object.rotate")?;
    check_origin_rel(p, "object.rotate")?;
    let ids = selected_roots_to_transform(s)?;
    // A bounding box angle is that of objects; ruler guides selected alone have none.
    if bool_or(p, "absolute", false) && ids.is_empty() {
        return Err(bad("object.rotate", "absolute needs objects selected: ruler guides have no bounding box angle"));
    }
    let o = rotate_origin(s, p, &ids)?;
    if s.depth == s.note_depth {
        s.rotate_pivot_rel = point_param(p, "origin").and_then(|origin| relative_pivot(s, &ids, origin));
    }
    let mut angle = f64_or(p, "angle", 0.0);
    if bool_or(p, "absolute", false) {
        angle = craft_geom::normalize_deg(angle - measured_doc(s.doc()?, p, &ids).bbox_angle(&ids));
    }
    // Angles are counter-clockwise; y is down, so negate.
    let a = about(o, Affine::rotate(-angle.to_radians()));
    apply_transform(s, "Rotate", ids, a, p, true)
}

pub(super) fn scale(s: &mut Session, p: &Value) -> Result<Value> {
    check_numbers(p, &["sy"], "object.scale")?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.scale")?;
    check_origin(p, "object.scale")?;
    let page = page_basis(p, "object.scale")?;
    let pivot = named_pivot(s, p, "object.scale", page)?;
    let ids = selected_roots_to_transform(s)?;
    let o = pivot_origin(s, p, &ids, pivot)?;
    if s.depth == s.note_depth {
        s.rotate_pivot_rel = point_param(p, "origin").and_then(|origin| relative_pivot(s, &ids, origin));
    }
    let sx = f64_req(p, "sx", "object.scale")?;
    let (sx, sy) = scale_factors(sx, f64_or(p, "sy", sx)).map_err(|e| bad("object.scale", e))?;
    let frame = basis_frame(s, p, &ids, page)?;
    apply_transform(s, "Scale", ids, about(o, frame.conjugate(Affine::scale_non_uniform(sx, sy))), p, true)
}

/// The factors `object.scale` applies for `sx` and `sy` in percent, or the error it returns when
/// either factor is 0.
pub fn scale_factors(sx: f64, sy: f64) -> std::result::Result<(f64, f64), String> {
    let (sx, sy) = (sx / 100.0, sy / 100.0);
    if sx == 0.0 || sy == 0.0 {
        return Err("scale must be non-zero".into());
    }
    Ok((sx, sy))
}

/// Whether the `basis` param of `object.scale` and `object.reflect` is `"page"`, the default, and not
/// `"box"`. Any other value is an error.
fn page_basis(p: &Value, cmd: &str) -> Result<bool> {
    Ok(choice(p, cmd, "basis", &["page", "box"])? != Some("box"))
}

/// The frame that `object.scale` and a named `object.reflect` act in, from their `basis`
/// ([`page_basis`]): with `page`, the page's axes; else the bounding box of `ids`, turned with
/// rotated objects until Reset Bounding Box ([`Document::bbox_angle`]). Anchors selected with
/// Direct Selection (with no copy and Transform Objects on) transform along the page's axes, as
/// their own box does. The journal records the step's explicit or default basis. Replay resolves
/// that basis against the selection at the time.
fn basis_frame(s: &mut Session, p: &Value, ids: &[NodeId], page: bool) -> Result<OrientedBox> {
    let st = s.doc()?;
    let anchors = !bool_or(p, "copy", false)
        && transforms_objects(p)
        && effects::preview::anchor_bounds_with(&st.selection, &st.doc, s.bounds_measure()).is_some();
    let angle = if page || anchors { 0.0 } else { measured_doc(st, p, ids).bbox_angle(ids) };
    s.note_journal("basis", json!(if page { "page" } else { "box" }));
    Ok(OrientedBox { angle, rect: Rect::ZERO })
}

pub(super) fn reflect(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &TRANSFORM_SWITCHES, "object.reflect")?;
    check_origin(p, "object.reflect")?;
    let page = page_basis(p, "object.reflect")?;
    let pivot = named_pivot(s, p, "object.reflect", page)?;
    let ids = selected_roots_to_transform(s)?;
    let o = pivot_origin(s, p, &ids, pivot)?;
    if s.depth == s.note_depth {
        s.rotate_pivot_rel = point_param(p, "origin").and_then(|origin| relative_pivot(s, &ids, origin));
    }
    // A named axis is one of the `basis` frame's (see [`basis_frame`]); an angle is a line on the page.
    let named = reflect_axis(p.get("axis")).map_err(|e| bad("object.reflect", e))?;
    let m = match named {
        Some(m) => basis_frame(s, p, &ids, page)?.conjugate(m),
        None => {
            let t = -p.get("axis").and_then(Value::as_f64).unwrap_or(90.0).to_radians();
            Affine::rotate(t) * Affine::scale_non_uniform(1.0, -1.0) * Affine::rotate(-t)
        }
    };
    apply_transform(s, "Reflect", ids, about(o, m), p, true)
}

/// The reflection `object.reflect` applies for its `axis` param: the matrix for a named axis
/// (`"vertical"`, the default, or `"horizontal"`), in the `basis` frame; `None` for an angle,
/// which is a line on the page; or the error for any other value.
pub fn reflect_axis(axis: Option<&Value>) -> std::result::Result<Option<Affine>, String> {
    match axis {
        Some(Value::String(a)) if a == "horizontal" => Ok(Some(Affine::scale_non_uniform(1.0, -1.0))),
        Some(Value::Number(_)) => Ok(None),
        None | Some(Value::Null) => Ok(Some(Affine::scale_non_uniform(-1.0, 1.0))),
        Some(Value::String(a)) if a == "vertical" => Ok(Some(Affine::scale_non_uniform(-1.0, 1.0))),
        Some(v) => {
            let given = v.as_str().map_or_else(|| v.to_string(), str::to_string);
            Err(format!("axis must be \"vertical\", \"horizontal\" or an angle in degrees, not `{given}`"))
        }
    }
}

/// Angles closer than this many degrees to ±90 or ±270, or to 0 or ±180, count as those angles. It
/// is far above the rounding error of an angle up to 359° and below any angle a field shows.
const SHEAR_ANGLE_TOLERANCE: f64 = 1e-9;

/// The slant `object.shear` applies for `angle` in degrees: its tangent, and 0 for 0 and ±180. An
/// angle outside -359 to 359, or ±90 or ±270, is an error.
pub fn shear_tangent(angle: f64) -> std::result::Result<f64, String> {
    if !(-359.0..=359.0).contains(&angle) {
        return Err(format!("`angle` must be from -359 to 359 degrees, not {angle}"));
    }
    // ±90 and ±270 slant an edge onto the shear axis: their tangent is unbounded.
    let flat = angle.rem_euclid(180.0);
    if (flat - 90.0).abs() < SHEAR_ANGLE_TOLERANCE {
        return Err(format!("`angle` cannot be {angle}: ±90 and ±270 degrees have no shear"));
    }
    // 0 and ±180 have no slant, but the tangent of ±180° in radians is about 1e-16, not 0.
    Ok(if flat < SHEAR_ANGLE_TOLERANCE || 180.0 - flat < SHEAR_ANGLE_TOLERANCE { 0.0 } else { angle.to_radians().tan() })
}

/// The shear `object.shear` applies for its `axis` param and the slant `t` ([`shear_tangent`]): along a named axis
/// (`"horizontal"`, the default, or `"vertical"`), or along a line on the page at an angle in degrees from -359 to 359,
/// counter-clockwise from horizontal. Any other axis is an error.
pub fn shear_matrix(axis: Option<&Value>, t: f64) -> std::result::Result<Affine, String> {
    let horizontal = Affine::new([1.0, 0.0, -t, 1.0, 0.0, 0.0]);
    match axis {
        None | Some(Value::Null) => Ok(horizontal),
        Some(Value::String(a)) if a == "horizontal" => Ok(horizontal),
        Some(Value::String(a)) if a == "vertical" => Ok(Affine::new([1.0, t, 0.0, 1.0, 0.0, 0.0])),
        Some(Value::Number(n)) if n.as_f64().is_some_and(|a| (-SHEAR_AXIS_MAX..=SHEAR_AXIS_MAX).contains(&a)) => {
            // y is down, so the page's counter-clockwise angle turns the other way on screen.
            let turn = craft_geom::rotate_deg(-n.as_f64().unwrap_or(0.0));
            Ok(turn * horizontal * turn.inverse())
        }
        Some(v) => {
            let given = v.as_str().map_or_else(|| v.to_string(), str::to_string);
            let range = format!("from -{SHEAR_AXIS_MAX} to {SHEAR_AXIS_MAX}");
            Err(format!("axis must be \"horizontal\", \"vertical\" or an angle in degrees {range}, not `{given}`"))
        }
    }
}

pub(super) fn shear(s: &mut Session, p: &Value) -> Result<Value> {
    if !p.is_object() {
        return Err(bad("object.shear", "params must be an object"));
    }
    check_numbers(p, &["angle"], "object.shear")?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.shear")?;
    check_origin(p, "object.shear")?;
    let t = shear_tangent(f64_or(p, "angle", 0.0)).map_err(|e| bad("object.shear", e))?;
    let pivot = match choice(p, "object.shear", "pivot", &["box", "page"])? {
        Some("page") => Pivot::Page,
        Some(_) => Pivot::Box,
        None => Pivot::Unnamed,
    };
    let ids = selected_roots_to_transform(s)?;
    let o = pivot_origin(s, p, &ids, pivot)?;
    if s.depth == s.note_depth {
        s.rotate_pivot_rel = point_param(p, "origin").and_then(|origin| relative_pivot(s, &ids, origin));
    }
    let m = shear_matrix(p.get("axis"), t).map_err(|e| bad("object.shear", e))?;
    // A shear slants the axes instead of turning them: the boxes keep their angles. The flag is
    // recorded in the journal, and a saved step without it (recorded before shears kept the
    // angles) replays with the old tracking, so a later absolute rotation turns as far as when
    // it was recorded.
    let keep = p.get("keepBoxAngle").and_then(Value::as_bool).unwrap_or(!s.replaying());
    s.note_journal("keepBoxAngle", json!(keep));
    let mut p = p.clone();
    p["keepBoxAngle"] = json!(keep);
    apply_transform(s, "Shear", ids, about(o, m), &p, true)
}

/// The largest angle, either way from horizontal, of the axis `object.shear` takes in degrees.
const SHEAR_AXIS_MAX: f64 = 359.0;

/// The items `with` of a move by stored offset, without the edges and the anchors on edges of paths that are drawn
/// `turned`: those were found where the canvas shows them, which is not where the paths are stored. Items that list
/// nothing else are left out.
fn without_turned_edges(with: Vec<Value>, turned: impl Fn(&NodeId) -> bool) -> Vec<Value> {
    let is_turned = |id: Option<&Value>| id.and_then(Value::as_u64).is_some_and(|id| turned(&NodeId(id)));
    let kept = |mut item: Value| {
        let own = is_turned(item.get("id"));
        if own && let Some(item) = item.as_object_mut() {
            item.remove("splits");
        }
        if let Some(entries) = item.get_mut("onEdges").and_then(Value::as_array_mut) {
            entries.retain(|entry| !own && !is_turned(entry.get(2)));
        }
        let lists = |key: &str| item.get(key).and_then(Value::as_array).is_some_and(|list| !list.is_empty());
        ["anchors", "segments", "splits", "onEdges"].into_iter().any(lists).then_some(item)
    };
    with.into_iter().filter_map(kept).collect()
}

/// Transform Again acts on the selection, except after a move or copy of artboards, which it repeats
/// on the artboards that one left. A step of a batch can repeat a transform of the batch or the one before it, so
/// either can be that move, and [`transform_again`] checks the selection for the one it repeats.
pub(super) fn can_transform_again(s: &Session) -> std::result::Result<(), String> {
    let artboards = |in_batch| s.active().is_some_and(|st| matches!(st.transform_to_repeat(in_batch), (Some(LastTransform::Artboards(_)), None)));
    if artboards(false) || s.batch_stash.is_some() && artboards(true) { Ok(()) } else { super::has_selection_or_guides(s) }
}

/// Whether Transform Again repeats the last transform that an earlier step of its batch or action made. A command run
/// directly in an open preview does not know the preview's transform, so it notes `inBatch: false` for the replay of
/// the batch that the journal makes of the two. `inBatch: true` outside a batch is an error.
fn repeats_batch_step(s: &mut Session, p: &Value) -> Result<bool> {
    let in_batch = s.batch_stash.is_some();
    let asked = crate::cmd::switch_or(p, "inBatch", in_batch, "object.transformAgain")?;
    if asked && !in_batch {
        return Err(bad("object.transformAgain", "`inBatch: true` needs a step of a batch or an action"));
    }
    if !in_batch && !s.previewing && s.doc()?.interaction.is_some() {
        s.note_journal("inBatch", json!(false));
    }
    Ok(asked)
}

/// Object → Transform → Transform Again (⌘D): the last move or copy of artboards on those artboards, else the last
/// transform of objects on the selection. `artboards: false` skips a move of artboards and repeats the transform of
/// objects before it. As a step of a batch or an action, it repeats the last transform of the steps before it, if any.
pub(super) fn transform_again(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(p, &TRANSFORM_SWITCHES, "object.transformAgain")?;
    let own_switches = ["interpolate", "onePlane", "skipPastHorizon", KEY_OBJECT_EACH, "artboards", "lockedAndHidden"];
    check_switches(p, &own_switches, "object.transformAgain")?;
    let in_batch = repeats_batch_step(s, p)?;
    let (last, perspective) = s.doc()?.transform_to_repeat(in_batch);
    let (mut last, mut perspective) = (last.cloned(), perspective.cloned());
    if perspective.is_none()
        && let Some(LastTransform::Artboards(again)) = last
    {
        // A saved step without `artboards` predates the repeat of artboard moves. A command that a filter plug-in
        // calls cannot note it, so its replay repeats what the live call did.
        let saved = s.replaying() && s.keeps_notes();
        if crate::cmd::switch_or(p, "artboards", !saved, "object.transformAgain")? {
            s.note_journal("artboards", json!(true));
            return crate::cmd::xform::artboards_again(s, &again, p);
        }
        (last, perspective) = (again.objects, again.perspective);
    } else if crate::cmd::switch_or(p, "artboards", false, "object.transformAgain")? {
        return Err(bad("object.transformAgain", "the last transform was not a move or copy of artboards"));
    }
    super::has_selection_or_guides(s).map_err(EngineError::Other)?;
    if let Some(again) = perspective {
        return crate::cmd::distortcmds::transform_again(s, &again, p);
    }
    objects_again(s, p, last.ok_or_else(|| EngineError::Other("no previous transform".into()))?)
}

/// `last` on the selection, with the options it keeps; an option that `p` sets to true or false (a recorded Transform
/// Again's) takes precedence. A Transform Each is repeated by running it again (its transform is per object, about
/// each one's bounds).
fn objects_again(s: &mut Session, p: &Value, last: LastTransform) -> Result<Value> {
    let legacy_guide_box = s.replaying() && p.get("guideBox").is_none_or(Value::is_null);
    let legacy_guide_lines = s.replaying() && p.get("guideLines").is_none_or(Value::is_null);
    let legacy_art_strokes = s.replaying() && p.get("symbolArtStrokes").is_none_or(Value::is_null);
    // A repeat that a filter plug-in calls could not note the option, so its replay takes it as the live call did.
    let unnoted_extent = s.replaying() && s.keeps_notes() && p.get("repeaterExtent").is_none_or(Value::is_null);
    let merge = |mut options: Value| {
        if let (Some(o), Some(given)) = (options.as_object_mut(), p.as_object()) {
            o.extend(given.iter().filter(|(_, v)| v.is_boolean()).map(|(k, v)| (k.clone(), v.clone())));
        }
        // A saved repeat without guideBox predates turned guide boxes, regardless of the stored transform's option.
        if legacy_guide_box {
            options["guideBox"] = json!(false);
        }
        // One without guideLines predates angled ruler guides: angled guides become guide paths as they did then.
        if legacy_guide_lines {
            options["guideLines"] = json!(false);
        }
        // One without symbolArtStrokes keeps the stroke weights in symbols' art.
        if legacy_art_strokes {
            options["symbolArtStrokes"] = json!(false);
        }
        // A saved repeat without repeaterExtent resized each Repeater as its own option says, whatever the transform
        // it repeats did.
        if unnoted_extent && let Some(o) = options.as_object_mut() {
            o.remove("repeaterExtent");
        }
        options
    };
    // The journal keeps a `repeaterExtent: false` taken from the transform repeated: without it, a replay after
    // another transform would follow each Repeater's own option. `ExtentUse::note` keeps a true one.
    let keep_whole = |s: &mut Session, options: &Value| {
        if repeater_extent_option(options) == Some(false) {
            s.note_journal("repeaterExtent", json!(false));
        }
    };
    match last {
        LastTransform::Matrix(m, options) => {
            let options = merge(options);
            keep_whole(s, &options);
            let guides = point_param(&options, crate::history::GUIDE_STEP).map(Point::to_vec2);
            // A move by canvas offset repeats on the canvas, also in a key that its blend turns.
            let moves = m.with_translation(Vec2::ZERO) == Affine::IDENTITY;
            let moves_art = moves && !bool_or(&options, "copy", false) && transforms_objects(&options);
            let on_canvas = moves_art && is_drawn(&options);
            // A move that took the neighbors of the shapes along takes those of the shapes selected now.
            let neighbors = if moves_art && bool_or(&options, crate::history::NEIGHBORS, false) {
                // Clipping masks hide the points that they hid for the move.
                let outline = bool_or(&options, crate::history::NEIGHBORS_IN_OUTLINE, false);
                s.with_tool_cx(crate::ViewInfo { outline, ..Default::default() }, |_, cx| vectorcraft_tools::shared::moved_along(cx))
            } else {
                vec![]
            };
            let st = s.doc()?;
            let turned = |id: &NodeId| vectorcraft_doc::hit::drawn_transform(&st.doc, *id) != Affine::IDENTITY;
            let neighbors = if on_canvas { neighbors } else { without_turned_edges(neighbors, turned) };
            if !neighbors.is_empty() || on_canvas && !st.selection.anchors.is_empty() && st.selection.objects.iter().any(turned) {
                let neighbor_keys = [crate::history::NEIGHBORS, crate::history::NEIGHBORS_IN_OUTLINE];
                let mut q = crate::cmd::passed_on(&options, &[&["patterns", "interpolate", "drawn"][..], &neighbor_keys].concat());
                let by = m.translation();
                (q["dx"], q["dy"]) = (json!(by.x), json!(by.y));
                if !neighbors.is_empty() {
                    q["with"] = neighbors.into();
                }
                return crate::cmd::path::move_anchors_again(s, &q, guides);
            }
            let ids = selected_roots_to_transform(s)?;
            let placing = Placing { guides, ..Placing::default() }.with_key(s, &options, &ids)?;
            apply_transform_moving_guides(s, "Transform Again", ids, m, &options, true, placing)
        }
        LastTransform::Each(params) => {
            let params = merge(params);
            keep_whole(s, &params);
            crate::cmd::menucmds::transform_each_again(s, &params)
        }
        LastTransform::Artboards(again) => crate::cmd::xform::artboards_again(s, &again, p),
    }
}

#[cfg(test)]
mod type_path_review_tests {
    use super::*;

    /// A rejected frame reshape restores paint that was pinned before geometry validation.
    #[test]
    fn type_path_review_failed_area_resize_restores_paint() {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        use vectorcraft_doc::{Appearance, CharStyle, TextKind, TextObject};
        let mut text = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0)) };
        text.type_path_paint =
            Some(Box::new(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.0)));
        let mut node = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let before = node.clone();
        let off = Affine::translate((crate::MAX_COORD * 2.0, 0.0));
        assert!(!resize_type_area(&mut node, off, Some(off)));
        assert_eq!(node, before);
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        assert!(resize_type_area(&mut node, wide, Some(wide)));
        assert_ne!(node, before);
    }
}
