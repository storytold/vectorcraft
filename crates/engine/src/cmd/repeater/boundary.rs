//! What a new Repeater fills ([`CreateMode`]), and the region of a boundary that is type
//! ([`saved_region`]).

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, rotate_deg};
use serde_json::Value;
use vectorcraft_color::Paint;
use vectorcraft_doc::repeater::{RepeaterGrid, can_bound};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};
use vectorcraft_render::effects::{geometric_clip_outline, outline_clip_glyphs};

use super::super::{Result, Session, bad, given, id_param};

/// Why Make Repeater refuses objects of which none, or not the one named, can be the boundary.
pub const REPEATER_BOUNDARY_KINDS: &str = "the boundary must be a path, compound path, text object or image";

/// How many cells a Repeater made from all the selected objects has across and down.
const AREA_CELLS: f64 = 3.0;

/// The Create Mode in the Repeater panel's menu: what a new Repeater fills when no boundary is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CreateMode {
    /// The path, compound path, type or image with the largest bounds.
    Largest,
    /// The object selected first.
    First,
    /// Nothing: every object is repeated, on a new rectangle without paint.
    All,
}

impl CreateMode {
    /// The mode named `name` in the `createMode` param and the `repeaterCreateMode` preference.
    fn named(name: &str) -> Option<Self> {
        match name {
            "largest" => Some(Self::Largest),
            "first" => Some(Self::First),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// The name of this mode in the param and the preference.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Largest => "largest",
            Self::First => "first",
            Self::All => "all",
        }
    }
}

/// The Create Mode that Make Repeater takes from `prefs`, by its name. A saved name that is not a mode stands for
/// Create in Largest Object, the default.
pub fn repeater_create_mode(prefs: &crate::Prefs) -> &'static str {
    preferred(prefs).name()
}

fn preferred(prefs: &crate::Prefs) -> CreateMode {
    CreateMode::named(&prefs.repeater_create_mode).unwrap_or(CreateMode::Largest)
}

/// The mode that a make with `p` uses: its `createMode`, else the preference. `None` when `p` names the
/// boundary, and for a saved step or a call from a running filter plug-in without `createMode`, which cannot
/// take the preference ([`Session::notes_preferences`]): these fill the largest path or compound path.
pub(super) fn create_mode(s: &Session, p: &Value, cmd: &str) -> Result<Option<CreateMode>> {
    let asked = given(p, "createMode")
        .map(|v| v.as_str().and_then(CreateMode::named).ok_or_else(|| bad(cmd, format!("createMode must be largest, first or all, not {v}"))))
        .transpose()?;
    if p.get("boundary").is_some() {
        if asked == Some(CreateMode::All) {
            return Err(bad(cmd, "createMode all has no boundary; leave out `boundary`"));
        }
        return Ok(None);
    }
    Ok(asked.or_else(|| s.notes_preferences().then(|| preferred(&s.prefs))))
}

/// What the copies of a new Repeater fill.
#[derive(Clone, Debug)]
pub(super) enum Fill {
    /// One of the objects.
    Object(NodeId),
    /// A new path without paint.
    Area(Box<PathData>),
}

/// The object that `boundary` in `p` names, or the one that `mode` chooses among `roots`, the outermost objects in
/// paint order. `None` with [`CreateMode::All`].
pub(super) fn chosen(s: &Session, p: &Value, roots: &[NodeId], mode: Option<CreateMode>, cmd: &str) -> Result<Option<NodeId>> {
    const KINDS: &str = REPEATER_BOUNDARY_KINDS;
    let doc = &s.doc()?.doc;
    let id = match (p.get("boundary"), mode) {
        (Some(v), _) => {
            let id = id_param(p, "boundary").ok_or_else(|| bad(cmd, format!("`boundary` must be an object id, not {v}")))?;
            // A path of a compound path stands for the compound path, as it does among the objects.
            let object = super::super::path::compound_or_self(doc, id);
            if !roots.contains(&object) {
                return Err(bad(cmd, format!("the boundary {} is not one of the objects", id.0)));
            }
            object
        }
        (None, Some(CreateMode::All)) => return Ok(None),
        (None, Some(CreateMode::First)) => {
            let listed = super::super::ids_param(p, "ids", cmd)?;
            let listed = listed.as_deref().unwrap_or(&s.doc()?.selection.objects);
            first_root(doc, roots, listed).ok_or_else(|| bad(cmd, KINDS))?
        }
        (None, Some(CreateMode::Largest)) => largest(doc, roots, can_bound).ok_or_else(|| bad(cmd, KINDS))?,
        (None, None) => {
            let path = |n: &Node| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. });
            largest(doc, roots, path).ok_or_else(|| bad(cmd, KINDS))?
        }
    };
    let node = doc.node(id).filter(|n| can_bound(n)).ok_or_else(|| bad(cmd, KINDS))?;
    if !node.geometric_bounds().is_some_and(|b| b.width() > 0.0 && b.height() > 0.0) {
        return Err(bad(cmd, "the boundary must have positive width and height"));
    }
    Ok(Some(id))
}

/// The object of `roots` that the first of `listed` is or lies in, passing over those in none of them.
fn first_root(doc: &Document, roots: &[NodeId], listed: &[NodeId]) -> Option<NodeId> {
    let known: HashSet<NodeId> = roots.iter().copied().collect();
    listed.iter().find_map(|id| doc.ancestry(*id)?.into_iter().find(|at| known.contains(at)))
}

/// The object of `roots` that `fits` with the largest bounds, the backmost of equals. Type without letters that cover
/// an area is passed over.
fn largest(doc: &Document, roots: &[NodeId], fits: impl Fn(&Node) -> bool) -> Option<NodeId> {
    let sized = roots.iter().filter_map(|id| {
        let node = doc.node(*id).filter(|n| fits(n))?;
        Some((node, node.geometric_bounds().map_or(0.0, |bounds| bounds.area())))
    });
    let mut sized: Vec<(&Node, f64)> = sized.collect();
    // The sort is stable and `roots` is in paint order, so the backmost of equals stays first.
    sized.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    let shaped = |n: &Node| !matches!(n.kind, NodeKind::Text(_)) || region(doc, n).0.bounds().is_some_and(|b| b.area() > 0.0);
    sized.into_iter().map(|(n, _)| n).find(|n| shaped(n)).map(|n| n.id)
}

/// The type `id` as a path of its letters with the same id, when it is the boundary of a Repeater. No edit may take
/// the boundary out of its Repeater, so the path goes where the type is.
pub(in crate::cmd) fn boundary_letters(d: &Document, id: NodeId) -> Option<Node> {
    let NodeKind::Repeat(spec) = &d.node(d.parent_of(id)?)?.kind else { return None };
    let boundary = spec.boundary()?;
    if boundary.id == id && matches!(boundary.kind, NodeKind::Text(_)) { spec.boundary_area() } else { None }
}

/// The area of a Repeater that repeats every object: [`AREA_CELLS`] steps of `grid` across and down around the middle
/// of the objects' bounds `source`, turned with the grid.
pub(super) fn repeat_area(grid: &RepeaterGrid, source: Rect) -> PathData {
    let (width, height) = (AREA_CELLS * (grid.extent_w + grid.space_x), AREA_CELLS * (grid.extent_h + grid.space_y));
    let mut path =
        PathData::from_bezpath(&craft_geom::kurbo::Shape::to_path(&Rect::new(-width / 2.0, -height / 2.0, width / 2.0, height / 2.0), 0.1));
    path.transform(Affine::translate(source.center().to_vec2()) * rotate_deg(grid.angle));
    path
}

/// `path` as the boundary `id` of a Repeater that repeats every object: a path without paint.
pub(super) fn area_node(id: NodeId, path: PathData) -> Node {
    Node::path(id, path, Appearance::basic(Paint::None, Paint::None, 0.0))
}

/// Does `boundary` need a saved region ([`RepeaterGrid::boundary_region`])? Type does. Other art that is not a path,
/// compound path or image does when it took the place of `was`, a boundary that was type or an image, or when `saved`
/// says the Repeater has a region already.
pub(super) fn keeps_region(boundary: &Node, was: Option<&Node>, saved: bool) -> bool {
    match boundary.kind {
        NodeKind::Text(_) => true,
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => false,
        _ => saved || was.is_some_and(|n| matches!(n.kind, NodeKind::Text(_) | NodeKind::Image(_))),
    }
}

/// The region of `boundary`, an object of `doc`: the letters of type, laid out with its inline graphics, or the area
/// other art covers. An empty region when it has none, so that the Repeater draws no copies.
pub(super) fn region(doc: &Document, boundary: &Node) -> Box<(PathData, FillRule)> {
    let covered = if matches!(boundary.kind, NodeKind::Text(_)) {
        outline_clip_glyphs(boundary, Some(&doc.inline_bounds())).and_then(|n| n.path_data().cloned()).map(|path| (path, FillRule::NonZero))
    } else {
        geometric_clip_outline(boundary).map(|(path, rule)| (PathData::from_bezpath(&path), rule))
    };
    Box::new(covered.unwrap_or_else(|| (PathData::new(vec![]), FillRule::NonZero)))
}

/// The region to save for `boundary` in the Repeater `grid`, for a command that changes the Repeater's options
/// ([`keeps_region`]).
pub(super) fn saved_region(doc: &Document, boundary: Option<&Arc<Node>>, grid: &RepeaterGrid) -> Option<Box<(PathData, FillRule)>> {
    let boundary = boundary?;
    keeps_region(boundary, None, grid.boundary_region.is_some()).then(|| region(doc, boundary))
}

/// Does the layout of type `n` depend on the art of symbols, those of its inline graphics?
pub(super) fn holds_inline_art(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|run| run.inline.is_some()))
}
