//! Object › Intertwine (#1763): the overlap areas of an Intertwine group, and the tool that
//! arranges them on the canvas.
//!
//! An overlap area is a face of the planar arrangement of what the group's members paint (their
//! fills and strokes, type outlined, with geometry effects and perspective applied; other objects by
//! their bounds): a part where two or more of them overlap, split wherever a member's edge crosses
//! it. `object.intertwine.arrange` changes which member is drawn on top there.
//!
//! The Intertwine tool is what `object.intertwine.make` and `object.intertwine.edit` leave the
//! canvas in: hovering highlights the overlap area under the pointer (where three or more members
//! overlap, the outline of the member nearest to the pointer, which the right-click menu
//! arranges: [`menu_target`]), a click arranges it, a drag
//! draws a path around overlap areas (Shift: a rectangle) and arranges every one inside it.
//! Esc or Enter goes back to the tool chosen before. Behaviour:
//! <https://helpx.adobe.com/illustrator/using/intertwine-objects.html>.

use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point, Rect, SubPath, shapes};
use craft_pathops as po;
use kurbo::BezPath;
use serde_json::{Value, json};
use vectorcraft_doc::intertwine::tier_at;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, SymbolBoxes};
use vectorcraft_effects as effects;

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The area `n` paints, in document coordinates, filled non-zero: its visible fills and stroke
/// outlines; type by its outlines; groups by their visible members and their own fills and strokes
/// (clip groups inside the region they clip to, with what the clipping path paints); other objects
/// by the bounds they are drawn in. Geometry effects and the perspective that type is drawn in are
/// applied. The 3D effects of paths, type and groups, every raster effect and Crop Marks are left
/// out. `symbols` measures the symbol instances of `n`'s document. Hidden objects contribute no area,
/// nor do objects, fills, or strokes at 0% opacity. Opacity masks and inline graphics in type do
/// not change the areas. `None` when `n` paints nothing.
pub fn painted_area(symbols: &SymbolBoxes, n: &Node) -> Option<PathData> {
    let has_opacity = |opacity: f32| opacity > 0.0;
    if !n.visible || !has_opacity(n.opacity) {
        return None;
    }
    let doc = Some(symbols.document());
    let (path, rule) = match &n.kind {
        NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. } => return None,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            if let Some(art) = effects::preview::drawn_own_art(symbols, n) {
                return members_area(symbols, &art);
            }
            match &n.kind {
                NodeKind::Path { path, rule, .. } => (path.clone(), *rule),
                NodeKind::Compound { children, rule } => {
                    let subs: Vec<SubPath> = children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect();
                    (PathData::new(subs), *rule)
                }
                _ => return None,
            }
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            return members_area(symbols, &effects::without_carried_marks(effects::evaluate_container_unprojected(doc, n).as_ref().unwrap_or(n)));
        }
        // Without the crop marks that its copies and its members' copies carry.
        NodeKind::Intertwine { .. } => return members_area(symbols, effects::preview::drawn_own_art(symbols, n).as_ref().unwrap_or(n)),
        // `reshape` gives none for type without geometry effects outside perspective.
        NodeKind::Text(_) => {
            let art = effects::reshape(doc, n, None).or_else(|| effects::outline_text(n))?;
            return members_area(symbols, &effects::without_carried_marks(&art));
        }
        _ => return effects::preview::visual_bounds(symbols, n).map(shapes::rectangle),
    };
    let mut parts: Vec<PathData> = vec![];
    if n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && has_opacity(f.opacity))) {
        parts.push(po::normalize(&path, rule));
    }
    for st in n.appearance.painted_strokes().filter(|st| st.width > 0.0 && st.width.is_finite() && has_opacity(st.opacity)) {
        parts.push(effects::stroke::outline_region(&path, rule, st));
    }
    unite(parts)
}

/// The area the members of `art`, plain art or a group without an appearance of its own, paint
/// ([`painted_area`]), inside the region it clips to when it is a clip group. Art that crosses the
/// region's outline too often to be cut is left out: what of it shows is not known.
fn members_area(symbols: &SymbolBoxes, art: &Node) -> Option<PathData> {
    let children = art.children()?;
    if !art.clips() {
        return unite(children.iter().filter_map(|c| painted_area(symbols, c)).collect());
    }
    let (clip_path, rest) = vectorcraft_doc::split_clipping_path(children)?;
    // As the renderer draws it: a type background always, unclipped; with a region to clip by, the
    // clipping path's fill inside it with the clipped art, and its stroke over it, unclipped.
    let paint = clip_path.clip_paint();
    let own = |part: Option<Node>| part.and_then(|p| painted_area(symbols, &unclipped(p)));
    let background = own(paint.background);
    let Some((clip, rule)) = effects::clip_outline(clip_path) else {
        return background;
    };
    let clip = PathData::from_bezpath(&clip);
    let shown = |inside: PathData| {
        po::try_boolean(&inside, FillRule::NonZero, &clip, rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION).ok().and_then(nonempty)
    };
    let clipped = unite(rest.filter_map(|c| painted_area(symbols, c)).chain(own(paint.fill)).collect()).and_then(shown);
    unite(clipped.into_iter().chain(own(paint.stroke)).chain(background).collect())
}

/// `n`, a part of a clipping path's paint ([`Node::clip_paint`]), measured as an ordinary path.
fn unclipped(mut n: Node) -> Node {
    if let NodeKind::Path { clipping, .. } = &mut n.kind {
        *clipping = false;
    }
    n
}

/// The area `parts` cover together. A part that crosses itself too often to resolve is left out, and
/// there is no area when the parts cross each other too often.
fn unite(parts: Vec<PathData>) -> Option<PathData> {
    let parts: Vec<PathData> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    match parts.len() {
        0 => None,
        1 => parts.into_iter().next(),
        _ => nonempty(po::unite_all(&parts.iter().map(|p| (p, FillRule::NonZero)).collect::<Vec<_>>())),
    }
}

/// Areas smaller than this (pt²) are what a boolean leaves of an area taken from itself.
pub const SLIVER: f64 = 1e-3;

/// `p`, unless it is empty or a sliver. A path too complex to measure is neither.
pub fn nonempty(p: PathData) -> Option<PathData> {
    let shows = || match po::try_area(&p, FillRule::NonZero) {
        Ok(area) => area.abs() > SLIVER,
        Err(e) => e == po::PathOpsError::TooComplex,
    };
    (!p.is_empty() && shows()).then_some(p)
}

/// Does area `a` (filled non-zero) contain `p`?
pub fn contains(a: &PathData, p: Point) -> bool {
    craft_geom::hit::fill_contains(&a.to_bezpath(), FillRule::NonZero, p)
}

/// One overlap area: its outline, a point inside it, and the members (child indices, bottom
/// first) that paint there.
#[derive(Clone, Debug)]
pub struct Face {
    pub path: PathData,
    pub inside: Point,
    pub members: Vec<usize>,
}

/// Every overlap area of `children`, objects of `doc`.
pub fn faces(doc: &Document, children: &[Arc<Node>]) -> Vec<Face> {
    faces_of(&painted_areas(doc, children))
}

/// What each of `children`, objects of `doc`, paints ([`painted_area`]), by child index.
pub fn painted_areas(doc: &Document, children: &[Arc<Node>]) -> Vec<Option<PathData>> {
    let symbols = doc.symbol_boxes();
    children.iter().map(|c| painted_area(&symbols, c)).collect()
}

/// Every overlap area of the members that paint `areas` ([`painted_areas`]).
pub fn faces_of(areas: &[Option<PathData>]) -> Vec<Face> {
    let shapes: Vec<po::Shape> =
        areas.iter().enumerate().filter_map(|(i, a)| Some(po::Shape::new(a.clone()?, FillRule::NonZero, i as u64))).collect();
    let key = |k: usize| shapes.get(k).map(|s| s.key as usize);
    po::regions(&shapes)
        .into_iter()
        .filter(|r| r.sources.len() >= 2)
        .filter_map(|r| {
            let inside = po::interior_point(&r.path)?;
            Some(Face { members: r.sources.iter().filter_map(|k| key(*k)).collect(), path: r.path, inside })
        })
        .collect()
}

/// The overlap area of `faces` under `p`, with `p` as its inside point (a click picks it).
pub fn face_at(faces: &[Face], p: Point) -> Option<Face> {
    face_containing(faces, p).map(|f| Face { inside: p, ..f.clone() })
}

/// The first overlap area under the pointer, borrowed for hit and highlight queries.
fn face_containing(faces: &[Face], p: Point) -> Option<&Face> {
    faces.iter().find(|f| contains(&f.path, p))
}

/// The overlap areas of `faces` whose inside `lasso` (a closed path) encloses.
pub fn faces_in(faces: &[Face], lasso: &PathData) -> Vec<Face> {
    faces.iter().filter(|f| contains(lasso, f.inside)).cloned().collect()
}

/// The members of `face` in the order they are drawn there, bottom first: by their tier there
/// ([`tier_at`]), and members of one tier in the group's order.
pub fn drawn_order(children: &[Arc<Node>], face: &Face) -> Vec<usize> {
    let tier = |i: usize| children.get(i).map_or(0, |c| tier_at(c, face.inside));
    let mut order = face.members.clone();
    order.sort_by_cached_key(|i| (tier(*i), *i));
    order
}

/// The fewest members an overlap area needs for the right-click menu that arranges one of them.
pub const MENU_MEMBERS: usize = 3;

/// The member of `face` whose outline (what it paints, `areas` from [`painted_areas`]) is nearest
/// to `p`.
pub fn nearest_member(areas: &[Option<PathData>], face: &Face, p: Point) -> Option<usize> {
    let dist = |i: usize| areas.get(i).and_then(Option::as_ref).map(|a| craft_geom::hit::distance_to_outline(&a.to_bezpath(), p));
    face.members.iter().filter_map(|i| Some((*i, dist(*i)?))).filter(|(_, d)| d.is_finite()).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// What a right-click at `p` arranges with the Intertwine tool: the Intertwine group of the
/// selection, and the member nearest to `p` (by id) in the overlap area under `p`, when
/// [`MENU_MEMBERS`] or more members overlap there.
pub fn menu_target(doc: &Document, selected: &[NodeId], p: Point) -> Option<(NodeId, NodeId)> {
    let g = selected_group(doc, selected)?;
    let children = doc.node(g)?.children()?;
    let areas = painted_areas(doc, children);
    let face = face_at(&faces_of(&areas), p).filter(|f| f.members.len() >= MENU_MEMBERS)?;
    let m = nearest_member(&areas, &face, p)?;
    Some((g, children.get(m)?.id))
}

/// The Intertwine group the selection is in, or is (the innermost one around the first selected
/// object that is in one).
pub fn selected_group(doc: &Document, selected: &[NodeId]) -> Option<NodeId> {
    selected.iter().find_map(|id| doc.ancestry(*id)?.into_iter().rev().find(|a| doc.node(*a).is_some_and(is_intertwine)))
}

pub fn is_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. })
}

/// Why `n` can't be in an Intertwine group, if it can't: it is or holds an Intertwine group, a
/// Repeat, a graph or a Live Paint group (the help page's limits).
pub fn refused_member(n: &Node) -> Option<&'static str> {
    let mut why = None;
    n.walk(&mut |c| why = why.or_else(|| refused_kind(c)));
    why
}

/// What `n` itself is, without the objects in it, when it can't be in an Intertwine group.
pub fn refused_kind(n: &Node) -> Option<&'static str> {
    match &n.kind {
        NodeKind::Intertwine { .. } => Some("an Intertwine group"),
        NodeKind::Repeat(_) => Some("a Repeat"),
        NodeKind::Group { .. } if n.extras().graph.is_some() => Some("a graph"),
        NodeKind::Group { .. } if crate::builder::is_live_paint(n) => Some("a Live Paint group"),
        _ => None,
    }
}

/// Whether `id` is an Intertwine group or lies inside one.
pub fn in_intertwine(doc: &Document, id: NodeId) -> bool {
    doc.ancestry(id).unwrap_or_default().iter().any(|a| doc.node(*a).is_some_and(is_intertwine))
}

// ---------- the tool ----------

/// What the overlap areas depend on besides the document: the fonts, plug-ins and placed files its
/// objects are drawn with ([`crate::select::outside_inputs`]), and how strokes are trimmed.
type Inputs = ((u64, u64), u64);

/// [`Inputs`] as they are now.
fn inputs() -> Inputs {
    (crate::select::outside_inputs(), effects::stroke::trim_key())
}

/// What a highlight was found for: the document revision, the selection's Intertwine group and the [`Inputs`].
type Seen = ((u64, u64), Option<NodeId>, Inputs);

/// [`Seen`] as it is now in `cx`.
fn seen(cx: &ToolContext) -> Seen {
    (cx.revision, selected_group(cx.doc, &cx.selection.objects), inputs())
}

/// The overlap areas of an Intertwine group for a document revision and [`Inputs`].
struct Found {
    revision: (u64, u64),
    group: NodeId,
    inputs: Inputs,
    /// What each member paints, by child index.
    areas: Arc<Vec<Option<PathData>>>,
    faces: Arc<Vec<Face>>,
}

/// The Intertwine tool (not in the toolbar: Make and Edit choose it).
#[derive(Default)]
pub struct IntertwineTool {
    /// The tool to go back to (Esc, Enter).
    prev: Option<String>,
    /// The overlap areas of the group, for the revision and [`Inputs`] they were found with.
    cache: Option<Found>,
    /// What the pointer highlights: the overlap area under it, or where [`MENU_MEMBERS`] or more
    /// members overlap, the outline of the member nearest to it, with the [`Seen`] it was found with.
    hover: Option<(BezPath, Seen)>,
    /// A drag's points (document space); the first is where it started.
    points: Vec<Point>,
    /// The drag draws a rectangle (Shift at its start).
    rect: bool,
    dragging: bool,
}

impl IntertwineTool {
    fn faces(&mut self, cx: &ToolContext) -> Option<(NodeId, Arc<Vec<Face>>)> {
        self.found(cx).map(|c| (c.group, c.faces.clone()))
    }

    /// The overlap areas of the selection's group, found again when the document or [`inputs`] change.
    fn found(&mut self, cx: &ToolContext) -> Option<&Found> {
        let g = selected_group(cx.doc, &cx.selection.objects)?;
        let inputs = inputs();
        if !self.cache.as_ref().is_some_and(|c| c.revision == cx.revision && c.group == g && c.inputs == inputs) {
            let children = cx.doc.node(g)?.children()?;
            let areas = painted_areas(cx.doc, children);
            let faces = Arc::new(faces_of(&areas));
            self.cache = Some(Found { revision: cx.revision, group: g, inputs, areas: Arc::new(areas), faces });
        }
        self.cache.as_ref()
    }

    /// What hovering `p` highlights ([`IntertwineTool::hover`]).
    fn highlight(&mut self, cx: &ToolContext, p: Point) -> Option<BezPath> {
        let found = self.found(cx)?;
        let face = face_containing(&found.faces, p)?;
        if face.members.len() >= MENU_MEMBERS
            && let Some(a) = nearest_member(&found.areas, face, p).and_then(|m| found.areas.get(m)).and_then(Option::as_ref)
        {
            return Some(a.to_bezpath());
        }
        Some(face.path.to_bezpath())
    }

    /// The closed path the drag drew.
    fn lasso(&self) -> Option<PathData> {
        let (first, last) = (*self.points.first()?, *self.points.last()?);
        let pts = if self.rect {
            let r = Rect::from_points(first, last);
            vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
        } else {
            self.points.clone()
        };
        (pts.len() >= 3).then(|| PathData::single(SubPath::polyline(&pts, true)))
    }

    fn back(&self) -> Vec<Action> {
        vec![Action::SwitchTool(self.prev.clone().unwrap_or_else(|| "selection".into()))]
    }
}

impl Tool for IntertwineTool {
    fn id(&self) -> &'static str {
        "intertwine"
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Move => {
                let seen = seen(cx);
                self.hover = self.highlight(cx, p).map(|path| (path, seen));
                vec![]
            }
            PointerKind::Down => {
                self.dragging = true;
                self.rect = ev.mods.shift;
                self.points = vec![p];
                vec![]
            }
            PointerKind::Drag if self.dragging => {
                if self.points.last().is_none_or(|q| q.distance(p) >= cx.tol(2.0)) {
                    self.points.push(p);
                }
                vec![]
            }
            PointerKind::Up if self.dragging => {
                self.dragging = false;
                self.hover = None;
                let start = self.points.first().copied().unwrap_or(p);
                self.points.push(p);
                let Some((g, faces)) = self.faces(cx) else { return vec![] };
                // A drag that never left the press is a click (a closed loop ends where it began).
                let click = self.points.iter().all(|q| q.distance(start) < cx.tol(3.0));
                let lasso = if click { None } else { self.lasso() };
                self.points.clear();
                let params = match lasso {
                    // Only where there is something to arrange: a miss changes nothing.
                    Some(l) if faces.iter().any(|f| contains(&l, f.inside)) => {
                        let area: Vec<Value> = l.subpaths.iter().flat_map(|s| s.anchors.iter()).map(|a| json!([a.p.x, a.p.y])).collect();
                        json!({ "id": g.0, "area": area })
                    }
                    None if face_containing(&faces, p).is_some() => json!({ "id": g.0, "at": [p.x, p.y] }),
                    _ => return vec![],
                };
                vec![Action::Exec("object.intertwine.arrange".into(), params)]
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Escape | ToolKey::Enter if !self.dragging => self.back(),
            ToolKey::Escape => {
                self.dragging = false;
                self.points.clear();
                vec![]
            }
            _ => vec![],
        }
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Escape | ToolKey::Enter)
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let color = crate::builder::HIGHLIGHT_RED;
        let mut out = vec![];
        if self.dragging && self.points.len() > 1 {
            if let Some(l) = self.lasso() {
                out.push(Overlay::Path { path: l.to_bezpath(), color, width: 1.0, dashed: true });
            }
        } else if let Some((path, found_with)) = &self.hover
            && *found_with == seen(cx)
        {
            out.push(Overlay::Path { path: path.clone(), color, width: 2.0, dashed: false });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Arrow
    }

    fn options(&self) -> Value {
        json!({ "prev": self.prev })
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "prev" {
            self.prev = value.as_str().filter(|t| *t != "intertwine").map(str::to_string);
        }
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        if key == "prev" { crate::option_check::string_or_null(key, value) } else { Err(crate::option_check::unknown(key)) }
    }

    fn busy(&self) -> bool {
        self.dragging
    }
}

pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    (id == "intertwine").then(|| Box::new(IntertwineTool::default()) as Box<dyn Tool>)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{Appearance, NodeId};

    use super::*;

    fn square(id: u64, x: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()))
    }

    #[test]
    fn two_overlapping_squares_have_one_overlap_area() {
        let kids = vec![square(1, 0.0), square(2, 5.0), square(3, 40.0)];
        let f = faces(&Document::new(100.0, 100.0), &kids);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].members, [0, 1]);
        let at = face_at(&f, Point::new(7.0, 5.0)).unwrap();
        assert_eq!(at.inside, Point::new(7.0, 5.0));
        assert!(face_at(&f, Point::new(2.0, 5.0)).is_none(), "one square alone is no overlap");
        assert_eq!(drawn_order(&kids, &at), [0, 1]);
    }

    /// A black rectangle from `x0` to `x1`, 10 tall, without a stroke.
    fn bar(id: u64, x0: f64, x1: f64) -> Node {
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let ap = Appearance::basic(black, vectorcraft_color::Paint::None, 0.0);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 10.0)), ap)
    }

    /// A Transform effect that moves what it applies to `dx` to the right.
    fn moved_by(dx: f64) -> vectorcraft_doc::Effect {
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({ "moveH": dx }), visible: true }
    }

    /// The bounds of what `n` paints in `d`.
    fn painted_bounds(d: &Document, n: &Node) -> Option<Rect> {
        painted_area(&d.symbol_boxes(), n).and_then(|a| a.bounds())
    }

    fn close(a: Option<Rect>, b: Rect) -> bool {
        a.is_some_and(|a| (a.x0 - b.x0).abs() < 0.01 && (a.y0 - b.y0).abs() < 0.01 && (a.x1 - b.x1).abs() < 0.01 && (a.y1 - b.y1).abs() < 0.01)
    }

    #[test]
    fn overlap_areas_follow_a_member_its_effect_moves() {
        let d = Document::new(100.0, 100.0);
        let mut moved = bar(1, 0.0, 10.0);
        moved.appearance.effects.push(moved_by(30.0));
        let kids = vec![Arc::new(moved), Arc::new(bar(2, 5.0, 15.0)), Arc::new(bar(3, 35.0, 45.0))];
        let f = faces(&d, &kids);
        assert!(face_at(&f, Point::new(7.0, 5.0)).is_none(), "the first bar is not drawn where its path is");
        assert_eq!(face_at(&f, Point::new(37.0, 5.0)).map(|f| f.members), Some(vec![0, 2]));

        let mut kids = kids;
        Arc::make_mut(&mut kids[0]).appearance.effects[0].visible = false;
        let f = faces(&d, &kids);
        assert_eq!(face_at(&f, Point::new(7.0, 5.0)).map(|f| f.members), Some(vec![0, 1]), "a hidden effect moves nothing");
        assert!(face_at(&f, Point::new(37.0, 5.0)).is_none());
    }

    #[test]
    fn a_fills_own_effect_moves_only_what_that_fill_paints() {
        let d = Document::new(100.0, 100.0);
        let mut n = bar(1, 0.0, 10.0);
        let mut moved = n.appearance.items[0].clone();
        moved.effects_mut().push(moved_by(30.0));
        n.appearance.items.push(moved);
        let area = painted_area(&d.symbol_boxes(), &n).unwrap();
        assert!(contains(&area, Point::new(5.0, 5.0)) && contains(&area, Point::new(35.0, 5.0)));
        assert!(!contains(&area, Point::new(20.0, 5.0)));
    }

    #[test]
    fn type_is_measured_where_its_perspective_and_effects_draw_it() {
        use vectorcraft_doc::{CharStyle, PerspectiveAttachment, TextObject};

        let d = Document::new(400.0, 300.0);
        let flat = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "HE", CharStyle::default()))));
        let at = painted_bounds(&d, &flat).expect("the letters paint");
        let mut projected = flat.clone();
        let h = craft_geom::Homography::from_affine(craft_geom::Affine::translate((0.0, 100.0)));
        projected.extras_mut().perspective =
            Some(Box::new(PerspectiveAttachment { projection: Some(h.to_array()), ..PerspectiveAttachment::new("left", 0.0) }));
        let down = craft_geom::Vec2::new(0.0, 100.0);
        assert!(close(painted_bounds(&d, &projected), at + down), "{:?}", painted_bounds(&d, &projected));
        let mut both = projected.clone();
        both.appearance.effects.push(moved_by(150.0));
        let across = craft_geom::Vec2::new(150.0, 0.0);
        assert!(close(painted_bounds(&d, &both), at + down + across), "{:?}", painted_bounds(&d, &both));

        // Type that clips a group clips it where the plane shows the letters.
        let wide = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), (*bar(2, 0.0, 1.0).appearance).clone());
        let clip = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(projected), Arc::new(wide)], clip: true });
        assert!(close(painted_bounds(&d, &clip), at + down), "{:?}", painted_bounds(&d, &clip));
    }

    #[test]
    fn groups_are_measured_with_their_own_effects_and_paints() {
        let d = Document::new(100.0, 100.0);
        let mut moved = Node::group(NodeId(3), vec![Arc::new(bar(1, 0.0, 10.0)), Arc::new(bar(2, 5.0, 20.0))]);
        moved.appearance.effects.push(moved_by(30.0));
        assert!(close(painted_bounds(&d, &moved), Rect::new(30.0, 0.0, 50.0, 10.0)), "{:?}", painted_bounds(&d, &moved));
        let mut woven = Node::new(NodeId(4), NodeKind::Intertwine { children: vec![Arc::new(bar(1, 0.0, 10.0)), Arc::new(bar(2, 5.0, 20.0))] });
        assert!(close(painted_bounds(&d, &woven), Rect::new(0.0, 0.0, 20.0, 10.0)), "{:?}", painted_bounds(&d, &woven));
        woven.appearance.effects.push(moved_by(30.0));
        assert!(close(painted_bounds(&d, &woven), Rect::new(30.0, 0.0, 50.0, 10.0)), "{:?}", painted_bounds(&d, &woven));

        // The 3D effect of a member in a group with an effect is left out of both.
        let mut solid = bar(1, 0.0, 10.0);
        let depth = json!({ "depth": 60, "position": "isometricTop" });
        solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: depth, visible: true });
        let mut held = Node::group(NodeId(5), vec![Arc::new(solid)]);
        held.appearance.effects.push(moved_by(10.0));
        let mut woven = Node::new(NodeId(4), NodeKind::Intertwine { children: vec![Arc::new(held), Arc::new(bar(2, 45.0, 60.0))] });
        assert!(close(painted_bounds(&d, &woven), Rect::new(10.0, 0.0, 60.0, 10.0)), "{:?}", painted_bounds(&d, &woven));
        woven.appearance.effects.push(moved_by(30.0));
        assert!(close(painted_bounds(&d, &woven), Rect::new(40.0, 0.0, 90.0, 10.0)), "{:?}", painted_bounds(&d, &woven));

        // As on the canvas, an Intertwine group's effects run before the 3D effects of its own members, about
        // the center of the members' flat paths.
        let mut solid = bar(1, 0.0, 10.0);
        let depth = json!({ "depth": 60, "position": "isometricTop" });
        solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: depth, visible: true });
        let mut woven = Node::new(NodeId(4), NodeKind::Intertwine { children: vec![Arc::new(solid), Arc::new(bar(2, 45.0, 60.0))] });
        woven.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({ "scaleH": 50, "scaleV": 100 }),
            visible: true,
        });
        assert!(close(painted_bounds(&d, &woven), Rect::new(15.0, 0.0, 45.0, 10.0)), "{:?}", painted_bounds(&d, &woven));

        // A path without paint of its own, painted by its group's fill.
        let mut bare = bar(1, 0.0, 10.0);
        let fill = bare.appearance.items.remove(0);
        let mut group = Node::group(NodeId(2), vec![Arc::new(bare)]);
        assert_eq!(painted_bounds(&d, &group), None);
        group.appearance.items.push(fill);
        assert!(close(painted_bounds(&d, &group), Rect::new(0.0, 0.0, 10.0, 10.0)), "{:?}", painted_bounds(&d, &group));
        group.visible = false;
        assert_eq!(painted_bounds(&d, &group), None, "a hidden group paints nothing");
    }

    #[test]
    fn a_clip_group_is_measured_inside_the_region_its_clipping_path_draws() {
        let d = Document::new(100.0, 100.0);
        let clipped = |clip: Node| {
            let group = Node::new(NodeId(9), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bar(2, 0.0, 60.0))], clip: true });
            painted_area(&d.symbol_boxes(), &group).unwrap()
        };
        let mut moved = bar(1, 0.0, 10.0);
        moved.appearance.effects.push(moved_by(30.0));
        let area = clipped(moved);
        assert!(contains(&area, Point::new(35.0, 5.0)) && !contains(&area, Point::new(5.0, 5.0)));
        // A compound path clips by its parts, not by the box around them.
        let parts = vec![Arc::new(bar(3, 0.0, 10.0)), Arc::new(bar(4, 30.0, 40.0))];
        let area = clipped(Node::new(NodeId(1), NodeKind::Compound { children: parts, rule: FillRule::NonZero }));
        assert!(contains(&area, Point::new(5.0, 5.0)) && contains(&area, Point::new(35.0, 5.0)));
        assert!(!contains(&area, Point::new(20.0, 5.0)));
    }

    /// Art that a clipping path is too complex to cut has no area, since a part of it that the path hides
    /// must not count as an overlap. An area too complex to measure stays one.
    #[test]
    fn art_that_cannot_be_cut_to_its_clip_group_has_no_area() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = (0..1100)
            .map(|i| f64::from(i) * 0.5)
            .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
            .flat_map(|r| shapes::rectangle(r).subpaths)
            .collect();
        let bars = PathData::new(bars);
        let clip = Node::path(NodeId(1), bars.clone(), Appearance::default());
        let group = Node::new(NodeId(9), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bar(2, 0.0, 60.0))], clip: true });
        assert!(painted_area(&Document::new(100.0, 100.0).symbol_boxes(), &group).is_none());
        assert!(nonempty(bars.clone()) == Some(bars));
    }

    #[test]
    fn a_symbol_instance_is_measured_by_the_bounds_its_art_is_drawn_in() {
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Bar".into(), art: Arc::new(bar(1, 0.0, 20.0)), dynamic: false });
        let xf = craft_geom::Affine::translate((5.0, 0.0));
        let mut n = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Bar".into(), xf });
        assert!(close(painted_bounds(&d, &n), Rect::new(5.0, 0.0, 25.0, 10.0)), "{:?}", painted_bounds(&d, &n));
        n.appearance.effects.push(moved_by(30.0));
        assert!(close(painted_bounds(&d, &n), Rect::new(35.0, 0.0, 55.0, 10.0)), "{:?}", painted_bounds(&d, &n));
    }

    #[test]
    fn hover_rechecks_overlap_when_stroke_trimming_changes() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{LineCap, Selection, StrokeLayer};
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        use crate::testutil::{cx, paint};

        let center = Point::new(200.0, 150.0);
        let mut path = BezPath::new();
        path.move_to(center + (30.0, 0.0));
        let arc = kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
        arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
        stroke.cap = LineCap::Butt;
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
        let mut doc = Document::new(400.0, 300.0);
        let rect = shapes::rectangle(Rect::new(205.0, 125.0, 225.0, 145.0));
        let below = Node::path(doc.alloc_id(), rect, Appearance::default_art());
        let above = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), appearance);
        let group = doc.alloc_id();
        let children = vec![Arc::new(below), Arc::new(above)];
        doc.insert(Some(doc.layers[0].id), 0, Node::new(group, NodeKind::Intertwine { children })).unwrap();
        let selection = Selection { objects: vec![group], ..Default::default() };
        let paint = paint();
        let cx = cx(&doc, &selection, &paint);
        let mut tool = IntertwineTool::default();
        let _held = crate::testutil::hold_outside_inputs();
        let hover = PointerEvent::new(PointerKind::Move, 214.0, 136.0);
        with_trim_inner_lobes(false, || {
            tool.pointer(&cx, &hover);
            assert!(!tool.overlays(&cx).is_empty());
        });
        with_trim_inner_lobes(true, || {
            assert!(tool.overlays(&cx).is_empty(), "the old highlight disappears before another pointer move");
            tool.pointer(&cx, &hover);
            assert!(tool.overlays(&cx).is_empty());
        });
    }

    #[test]
    fn hover_highlight_is_dropped_when_the_document_changes() {
        use vectorcraft_doc::Selection;

        use crate::testutil::{cx, paint};

        let mut doc = Document::new(100.0, 100.0);
        let group = doc.alloc_id();
        let children = vec![square(doc.alloc_id().0, 0.0), square(doc.alloc_id().0, 5.0)];
        doc.insert(Some(doc.layers[0].id), 0, Node::new(group, NodeKind::Intertwine { children })).unwrap();
        let selection = Selection { objects: vec![group], ..Default::default() };
        let paint = paint();
        let before = cx(&doc, &selection, &paint);
        let mut tool = IntertwineTool::default();
        let _held = crate::testutil::hold_outside_inputs();
        tool.pointer(&before, &PointerEvent::new(PointerKind::Move, 7.0, 5.0));
        assert!(!tool.overlays(&before).is_empty());
        tool.hover_ended(&before);
        assert!(tool.overlays(&before).is_empty(), "the highlight disappears when the pointer leaves the canvas");
        tool.pointer(&before, &PointerEvent::new(PointerKind::Move, 7.0, 5.0));
        assert!(!tool.overlays(&before).is_empty(), "the highlight returns on reentry");
        tool.pointer(&before, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
        assert!(tool.pointer(&before, &PointerEvent::new(PointerKind::Up, 50.0, 50.0)).is_empty());
        assert!(tool.overlays(&before).is_empty(), "a release with no overlap removes the old highlight");
        tool.pointer(&before, &PointerEvent::new(PointerKind::Move, 7.0, 5.0));
        let mut after = cx(&doc, &selection, &paint);
        after.revision = (1, 0);
        assert!(tool.overlays(&after).is_empty(), "the old highlight disappears before another pointer move");
        let none = Selection::default();
        assert!(tool.overlays(&cx(&doc, &none, &paint)).is_empty(), "nor is it drawn once the group is deselected");
    }

    #[test]
    fn a_member_at_no_opacity_paints_no_overlap_area() {
        let mut clear = (*square(2, 5.0)).clone();
        clear.opacity = 0.0;
        let f = faces(&Document::new(100.0, 100.0), &[square(1, 0.0), Arc::new(clear)]);
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn a_fill_at_no_opacity_paints_no_overlap_area() {
        let d = Document::new(100.0, 100.0);
        let mut clear = bar(2, 5.0, 15.0);
        clear.appearance.fill_mut().unwrap().opacity = 0.0;
        let f = faces(&d, &[square(1, 0.0), Arc::new(clear.clone())]);
        assert!(f.is_empty(), "{f:?}");

        clear.appearance.fill_mut().unwrap().effects.push(moved_by(1.0));
        let f = faces(&d, &[square(1, 0.0), Arc::new(clear)]);
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn a_stroke_at_no_opacity_paints_no_overlap_area_even_when_trimmed() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::LineCap;
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        let d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let below =
            Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(black.clone(), Paint::None, 0.0)));
        let mut line = BezPath::new();
        line.move_to((20.0, 20.0));
        line.line_to((40.0, 20.0));
        let mut straight = Node::path(NodeId(2), PathData::from_bezpath(&line), Appearance::basic(Paint::None, black.clone(), 4.0));
        assert!(!faces(&d, &[below.clone(), Arc::new(straight.clone())]).is_empty());
        straight.appearance.stroke_mut().unwrap().opacity = 0.0;
        let f = faces(&d, &[below.clone(), Arc::new(straight)]);
        assert!(f.is_empty(), "{f:?}");

        let center = Point::new(100.0, 100.0);
        let mut path = BezPath::new();
        path.move_to(center + (30.0, 0.0));
        let arc = kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
        arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let mut curve = Node::path(NodeId(3), PathData::from_bezpath(&path), Appearance::basic(Paint::None, black, 150.0));
        curve.appearance.stroke_mut().unwrap().cap = LineCap::Butt;
        let curve_path = PathData::from_bezpath(&path);
        with_trim_inner_lobes(true, || {
            let st = curve.appearance.stroke().unwrap();
            let trimmed = po::area(&effects::stroke::outline_region(&curve_path, FillRule::NonZero, st), FillRule::NonZero);
            let full = po::area(&effects::stroke::outline_region_untrimmed(&curve_path, FillRule::NonZero, st), FillRule::NonZero);
            assert!(trimmed.abs() + SLIVER < full.abs(), "the stroke is trimmed: {trimmed} vs {full}");
            assert!(!faces(&d, &[below.clone(), Arc::new(curve.clone())]).is_empty());
            curve.appearance.stroke_mut().unwrap().opacity = 0.0;
            let f = faces(&d, &[below, Arc::new(curve)]);
            assert!(f.is_empty(), "{f:?}");
        });
    }

    #[test]
    fn a_visible_stroke_overlaps_with_a_fill_at_no_opacity() {
        let d = Document::new(100.0, 100.0);
        let mut stroked = (*square(1, 0.0)).clone();
        stroked.appearance.fill_mut().unwrap().opacity = 0.0;
        let f = faces(&d, &[Arc::new(stroked), Arc::new(bar(2, 5.0, 15.0))]);
        assert_eq!(face_at(&f, Point::new(10.25, 5.0)).map(|f| f.members), Some(vec![0, 1]));
        assert!(face_at(&f, Point::new(7.0, 5.0)).is_none());
    }

    #[test]
    fn what_a_clipping_path_paints_is_part_of_its_clip_group() {
        let d = Document::new(100.0, 100.0);
        let clip_group = |mut clip: Node| {
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            // The clipping path below the art it clips, and above it.
            let children = vec![Arc::new(clip), Arc::new(bar(2, 0.0, 2.0))];
            let above = children.iter().rev().cloned().collect();
            [children, above].map(|children| Arc::new(Node::new(NodeId(9), NodeKind::Group { children, clip: true })))
        };
        // The fill paints inside the region it clips to.
        for group in clip_group(bar(1, 0.0, 10.0)) {
            let f = faces(&d, &[group, Arc::new(bar(3, 5.0, 15.0))]);
            assert_eq!(face_at(&f, Point::new(7.0, 5.0)).map(|f| f.members), Some(vec![0, 1]));
            assert!(face_at(&f, Point::new(12.0, 5.0)).is_none(), "nothing paints outside the region");
        }
        // The stroke paints over it, unclipped.
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let outline = Appearance::basic(vectorcraft_color::Paint::None, black, 4.0);
        let stroked = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), outline);
        for group in clip_group(stroked) {
            let f = faces(&d, &[group, Arc::new(bar(3, 11.0, 20.0))]);
            assert_eq!(face_at(&f, Point::new(11.5, 5.0)).map(|f| f.members), Some(vec![0, 1]));
        }
    }

    #[test]
    fn a_clipping_path_with_a_clear_fill_still_clips_its_children() {
        let d = Document::new(100.0, 100.0);
        let mut clip = bar(1, 0.0, 10.0);
        clip.set_clipping_path(true);
        clip.appearance.fill_mut().unwrap().opacity = 0.0;
        let children = vec![Arc::new(clip), Arc::new(bar(2, 5.0, 15.0))];
        let group = Arc::new(Node::new(NodeId(9), NodeKind::Group { children, clip: true }));
        let f = faces(&d, &[group, Arc::new(bar(3, 0.0, 20.0))]);
        assert_eq!(face_at(&f, Point::new(7.0, 5.0)).map(|f| f.members), Some(vec![0, 1]));
        assert!(face_at(&f, Point::new(2.0, 5.0)).is_none(), "the clipping path's fill adds no area");
        assert!(face_at(&f, Point::new(12.0, 5.0)).is_none(), "the child is clipped");
    }

    #[test]
    fn a_clip_group_without_a_region_paints_nothing() {
        let d = Document::new(100.0, 100.0);
        let mut clip = Node::group(NodeId(4), vec![square(1, 0.0), square(2, 20.0)]);
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        assert!(effects::clip_outline(&clip).is_none());
        let children = vec![Arc::new(clip), Arc::new(bar(3, 0.0, 40.0))];
        let group = Arc::new(Node::new(NodeId(9), NodeKind::Group { children, clip: true }));
        // As the renderer draws it, nothing to clip by hides the clipped art and the clipping path's paint.
        let f = faces(&d, &[group, Arc::new(bar(5, 5.0, 15.0))]);
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn a_member_with_an_area_there_is_drawn_last() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let f = faces(&Document::new(100.0, 100.0), &kids);
        assert_eq!(drawn_order(&kids, &f[0]), [1, 0]);
    }

    #[test]
    fn members_drawn_at_higher_tiers_are_drawn_later() {
        // Three squares over one another; the bottom one at tier 2, the middle one at tier 1.
        let over = || shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine_tiers = vec![over()];
        let mut b = (*square(2, 0.0)).clone();
        b.extras_mut().intertwine = Some(Box::new(over()));
        let kids = vec![Arc::new(a), Arc::new(b), square(3, 0.0)];
        let f = faces(&Document::new(100.0, 100.0), &kids);
        assert_eq!(f.len(), 1);
        assert_eq!(drawn_order(&kids, &f[0]), [2, 1, 0]);
    }

    #[test]
    fn the_member_nearest_to_the_pointer_is_picked_where_three_overlap() {
        // Squares 20 wide from x = 0, 4 and 8: all three overlap from x = 8 to 20.
        let wide =
            |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default_art()));
        let kids = vec![wide(1, 0.0), wide(2, 4.0), wide(3, 8.0)];
        let mut d = Document::new(100.0, 100.0);
        let areas = painted_areas(&d, &kids);
        let all = faces_of(&areas);
        let face = face_at(&all, Point::new(14.0, 10.0)).unwrap();
        assert_eq!(face.members, [0, 1, 2]);
        // By the left edge of the third square, then by the right edge of the first one.
        assert_eq!(nearest_member(&areas, &face, Point::new(8.5, 10.0)), Some(2));
        assert_eq!(nearest_member(&areas, &face, Point::new(19.5, 10.0)), Some(0));
        let l = d.layers[0].id;
        let g = d.alloc_id();
        d.insert(Some(l), 0, Node::new(g, NodeKind::Intertwine { children: kids })).unwrap();
        assert_eq!(menu_target(&d, &[g], Point::new(8.5, 10.0)), Some((g, NodeId(3))));
        assert_eq!(menu_target(&d, &[g], Point::new(19.5, 10.0)), Some((g, NodeId(1))));
        assert_eq!(menu_target(&d, &[g], Point::new(6.0, 10.0)), None, "only two overlap there");
        assert_eq!(menu_target(&d, &[], Point::new(8.5, 10.0)), None, "no Intertwine group selected");
    }

    #[test]
    fn a_lasso_takes_the_areas_whose_inside_it_encloses() {
        let kids = vec![square(1, 0.0), square(2, 5.0)];
        let f = faces(&Document::new(100.0, 100.0), &kids);
        let around = |r: Rect| shapes::rectangle(r);
        assert_eq!(faces_in(&f, &around(Rect::new(4.0, -1.0, 11.0, 11.0))).len(), 1);
        assert!(faces_in(&f, &around(Rect::new(20.0, 0.0, 30.0, 10.0))).is_empty());
    }
}
