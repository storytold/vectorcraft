//! Select › Start Global Edit / Stop Global Edit, and the Global Edit Options.
//!
//! Behaviour from the public help pages "Edit similar objects"
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-similar-objects.html>)
//! and "Update assets quickly with Global Edit"
//! (<https://helpx.adobe.com/ph_fil/illustrator/how-to/global-editing-sensei.html>), in our words:
//!
//! - With one object selected, Start Global Edit finds the objects that repeat its shape: the
//!   same outline, wherever it lies, at whatever size and at whatever angle. Two options narrow
//!   the match: Appearance (the same fill and stroke too) and Size (the same width and height
//!   too). The search covers every artboard and the canvas around them by default; it can be
//!   limited to a range of artboards (`1, 3-5`) and can leave out the objects that lie on no
//!   artboard. Images, type, masks, linked files and selections of more than one object are not
//!   supported.
//! - The help page "Edit groups with similar objects"
//!   (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-groups-with-similar-objects.html>):
//!   with a group selected, Start Global Edit finds the groups like it, and an edit made to an
//!   object inside one of them is made to the matching object in each of the others. Here a group
//!   is like another when it holds as many objects, in the same order, each like the one at its
//!   place (paths, compound paths, symbol instances and groups of them, clipping paths included),
//!   and they lie the same way relative to each other: the group as a whole is moved, scaled or
//!   rotated. With Appearance on, each of those objects must have the same fill and stroke too;
//!   with Size, the groups the same width and height.
//! - The how-to "Design a modern geometric logo"
//!   (<https://helpx.adobe.com/vn_vi/illustrator/how-to/modern-logo-design.html>) makes rotated
//!   copies of a group of shapes around a point, then starts Global Edit on one object and edits
//!   every copy of it at once. Here a rotated copy is found as a moved or scaled one is, and an
//!   edit reaches it turned by its own angle: an anchor moved to the right on the selected object
//!   moves downward on a copy turned a quarter turn clockwise. The rules below for rotated copies
//!   are VectorCraft's own. The angle is the one that lays each anchor and handle of the selected
//!   object on the copy's of the same order, so a square whose anchors were turned a quarter turn
//!   is a copy turned a quarter turn. A copy is the same shape when, laid so, every anchor and
//!   handle lies within a millionth of the larger side of the copy's box of its own ([`SAME`]).
//!   A reflected copy is another shape. With Size, a rotated copy has the same size when it is the
//!   selected object rotated without scaling: its width and height are compared as they were
//!   before the rotation.
//! - Selecting one of the repeated objects with the Selection tool highlights the similar objects
//!   at once, before Global Edit starts. Here they are the objects Start Global Edit would take
//!   with the current Global Edit Options ([`similar`]), while Selection & Anchor Display ›
//!   Highlight Similar Objects is on (the default).
//! - While Global Edit is on, an edit made to one of the found objects is made to all of them,
//!   each in proportion to its own size: halving the height of a 100 pt object halves a 20 pt
//!   match to 10 pt. Stop Global Edit (or Escape) ends it.
//!
//! Here the found objects ([`GlobalEdit::members`]) stay highlighted while the selection keeps the
//! object that was selected, so that the Transform panel and the bounding box measure that object
//! and not the whole set. Each member keeps the transform (a move, a uniform scale and, for a
//! rotated copy, a turn) that maps the first object's outline onto its own. After every edit
//! ([`propagate`], run inside [`Session::edit`], so the whole change is one undo step), the first
//! selected member the edit changed is the model: what changed about it is given to every other
//! member, and nothing else, so members found by shape alone keep their own fills and strokes
//! where the edit didn't touch them:
//!
//! - its outline (and anchors), placed through that transform, so in proportion to each member's
//!   size and turned by its angle. Only geometry is placed so: no stroke weight is scaled to a
//!   member's size;
//! - its opacity, blending, knockout and the object's effects, each when it changed;
//! - of its fills and strokes, each setting that changed (paint, weight, opacity, blending,
//!   effects, caps, dashes, arrowheads …), as it is: it goes to the member's fill or stroke of the
//!   same rank (the second fill from the bottom to the second fill), and a member without one is
//!   left without it. A weight set to 4 pt is 4 pt on a smaller member too. The pen pressure,
//!   tilt, bearing and rotation a stroke was drawn with stay each member's own;
//! - a fill or stroke added or removed: a member whose fills and strokes lie in the model's
//!   former order gains the same item at the same place (or loses the one at that place). A
//!   member with another order, and any other change to the list (items moved, or several added
//!   or removed at once), takes the model's whole list of fills and strokes.
//!
//! A path directly in a graph series that takes an edit from another member (a graph's paths are
//! members only while the graph is isolated) also has what changed stored on its graph, so that
//! every path of the series takes it when the graph is drawn again (docs/mcp.md).
//!
//! Members that are hidden or locked at the time are left as they are. An edit that would take any
//! member past the canvas (beyond [`vectorcraft_doc::MAX_COORD`]) is refused whole, as one that
//! takes the selection there is, and so is one that would move a member from the drawing area
//! completely off it. Whenever the document is put back (Undo, Redo, a cancelled drag
//! or scrub, an edit that failed), the members it lacks (or no longer supports) leave the Global
//! Edit, and it ends when fewer than two are left ([`follow_history`]), so that an object made
//! later under a freed id is never edited. Already matched members can stay as meshes or groups
//! containing meshes. After a partial mesh conversion, geometry edits stay with peers of the
//! same geometry type. Shared properties such as opacity still reach both paths and meshes.
//! A mesh point edit reaches peers whose grids were created together and still correspond.
//! Adding or removing lines makes that grid independent, even if later edits restore its dimensions.
//! Whole-object transforms and expansion still reach each peer and use its own grid.
//! When a command records how it arranged an object, that placement takes precedence.
//!
//! During the session that expanded a mesh, edits to its pieces stay local and group properties
//! reach peers. Whole-group affine transforms act on each peer's own artwork, preserving hidden,
//! locked and directly placed descendants. In groups containing expanded meshes, structural
//! changes stay local and later edits still reach surviving children that correspond in their
//! slots, including inside ordinary subgroups and on clipping paths. Mesh creation and expansion
//! compare both slots before the command changes their kinds. Expanded groups match by the
//! expansion that paired them. Live mesh point edits still require grid correspondence.
//! Moving an ordinary nested subgroup with mismatched slots leaves the peer subgroup in place.
//!
//! A member that is a group takes, of an edit made inside the model group, what changed about
//! each object in it, given by the same rules to the object at the same place in the member (its
//! hidden and locked objects are left as they are), and what changed about the group itself (its
//! opacity, blending, fills and effects). When the model group gains or loses objects, or one of
//! them becomes another kind of object, each member takes the model's objects at that level
//! whole, keeping its own ids in order, except that groups containing live meshes keep their own
//! children and share deletions only when the current slots correspond. At most [`MAX_MEMBERS`]
//! objects are taken, so that a huge document can't stall the start or every edit.
//!
//! In the how-to above, a Shift-click on one of the found objects takes it out of the edit. Here a
//! Shift-click (not a Shift-drag) with the Selection tool on a highlighted member, or on an object
//! inside it, leaves that member out (`select.globalEditExclude`): it is no longer highlighted,
//! and later edits leave it as it is.
//! The object the edit started from can't be left out (a Shift-click on it selects it or
//! deselects it as before), Global Edit ends when fewer than two members are left, and leaving
//! one out is not an undo step.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, Shape, Vec2};
use serde::Serialize;
use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, Node, NodeId, NodeKind, Scaling, Shared, StrokeLayer, TransformedMasks};
use vectorcraft_tools::addons::box3d::CustomShape;

use super::wand::{fill_of, stroke_of};
use super::{CommandSpec, Result, Session, bad, checked_id, cmd, has_doc, recorded_switch_or};

const C: &str = "select.globalEdit";
const OPTIONS: &str = "select.globalEditOptions";
const EXCLUDE: &str = "select.globalEditExclude";
/// The most objects a Global Edit takes, the selected one included.
pub const MAX_MEMBERS: usize = 10_000;
const UNSUPPORTED: &str = "Global Edit works on paths, compound paths, symbol instances and groups of them";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "select.globalEdit",
            "Start Global Edit",
            ["Select"],
            None,
            "{appearance?: bool, size?: bool, artboards?: \"all\" | range such as \"1, 3-5\", includeCanvas?: bool} (each defaults to the Global Edit Options) while Global Edit is off: start it on the one selected object (a path, compound path, symbol instance or group of them), with the objects of the same shape, moved, scaled or rotated copies of it and not reflected ones (for a group: the groups holding objects like its own, at the same places) (and, with `appearance`, the same fill and stroke; with `size`, the same width and height, for a rotated copy before its rotation) on the artboards given (and, with `includeCanvas`, off every artboard), at most 10000 → {active: true, count, ids}; while on: stop it (Escape does the same) → {active: false}",
            can_toggle,
            toggle
        ),
        cmd!(
            "select.globalEditOptions",
            "Global Edit Options",
            [],
            None,
            "{appearance?: bool, size?: bool, artboards?: \"all\" | range such as \"1, 3-5\", includeCanvas?: bool} set the options Start Global Edit matches with (defaults: shape only, all artboards, objects on the canvas included) → {appearance, size, artboards, includeCanvas, count: the objects Start Global Edit would take now (0 unless one supported object is selected)}",
            has_doc,
            set_options
        ),
        cmd!(
            "select.globalEditExclude",
            "Leave Out of Global Edit",
            [],
            None,
            "{id} while Global Edit is on: leave the object `id` of the Global Edit (not the one it started from) out of it, as a Shift-click on it with the Selection tool does: it is no longer highlighted and later edits leave it as it is; with fewer than two objects left, Global Edit ends; not an undo step → {active, count, ids} (the objects left in it; none once it has ended)",
            is_on,
            exclude
        ),
    ]
}

/// The Global Edit Options: what a similar object must share with the selected one besides its
/// shape, and where it may lie. Kept for the session.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// Match the fill and stroke too.
    pub appearance: bool,
    /// Match the width and height too.
    pub size: bool,
    /// The artboards to search (1-based range as typed); `None`: all of them.
    pub artboards: Option<String>,
    /// Include the objects that lie on no artboard.
    pub include_canvas: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { appearance: false, size: false, artboards: None, include_canvas: true }
    }
}

impl Options {
    /// These options with the ones `p` gives, checked against `d`'s artboards.
    fn with(&self, p: &Value, d: &Document, cmd: &str) -> Result<Self> {
        let mut o = self.clone();
        o.appearance = recorded_switch_or(p, "appearance", o.appearance, cmd)?;
        o.size = recorded_switch_or(p, "size", o.size, cmd)?;
        o.include_canvas = recorded_switch_or(p, "includeCanvas", o.include_canvas, cmd)?;
        match p.get("artboards") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("all") => o.artboards = None,
            Some(Value::String(s)) => {
                vectorcraft_doc::range::parse_range(s, d.artboards.len()).map_err(|e| bad(cmd, e))?;
                o.artboards = Some(s.trim().to_string());
            }
            Some(v) => return Err(bad(cmd, format!("`artboards`: all or a range such as 1, 3-5, not {v}"))),
        }
        Ok(o)
    }

    fn json(&self, count: usize) -> Value {
        json!({
            "appearance": self.appearance,
            "size": self.size,
            "artboards": self.artboards.as_deref().unwrap_or("all"),
            "includeCanvas": self.include_canvas,
            "count": count,
        })
    }
}

/// Outlines with their layer colours ([`highlights`]).
pub type Outlines = Vec<(BezPath, [u8; 3])>;

/// The outlines [`highlights`] gives the canvas, grouped by layer color. The canvas asks every frame and gets the same
/// allocation back until the outlines are found again.
#[derive(Debug, Default, PartialEq)]
pub struct Highlights {
    /// A number given to each set of outlines when it is found, and never to another set: the canvas keeps the lines
    /// it stroked for these outlines while the number stays the same.
    pub revision: u64,
    /// The outlines in each layer color, the colors in the order of their first outline.
    pub groups: Vec<([u8; 3], std::sync::Arc<[BezPath]>)>,
}

/// The [`Highlights::revision`] the next set of outlines takes.
static NEXT_HIGHLIGHTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static NEXT_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The revision of a new set of outlines the canvas shows, never given to another set.
pub(crate) fn next_outlines_revision() -> u64 {
    NEXT_HIGHLIGHTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// [`Highlights`] with no outline, shared so the frames that show none allocate nothing.
static NO_HIGHLIGHTS: std::sync::LazyLock<std::sync::Arc<Highlights>> = std::sync::LazyLock::new(Default::default);

impl Highlights {
    /// `outlines` grouped by color, under a new revision.
    fn new(outlines: Outlines) -> std::sync::Arc<Self> {
        if outlines.is_empty() {
            return NO_HIGHLIGHTS.clone();
        }
        let mut groups: Vec<([u8; 3], Vec<BezPath>)> = vec![];
        for (path, color) in outlines {
            match groups.iter_mut().find(|(c, _)| *c == color) {
                Some((_, paths)) => paths.push(path),
                None => groups.push((color, vec![path])),
            }
        }
        let revision = next_outlines_revision();
        std::sync::Arc::new(Highlights { revision, groups: groups.into_iter().map(|(c, paths)| (c, paths.into())).collect() })
    }

    /// How many outlines there are, in every color.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|(_, paths)| paths.len()).sum()
    }

    /// Whether there is no outline.
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|(_, paths)| paths.is_empty())
    }
}

/// A Global Edit in progress (per document; not saved, not an undo step).
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalEdit {
    /// Associates expansion markers in document history with this session.
    pub(crate) id: u64,
    /// The objects edited together, the one selected at the start first, each with the transform
    /// (a move, a uniform scale and, for a turned copy, a turn) that maps that first object's
    /// outline onto its own.
    pub members: Vec<(NodeId, Affine)>,
    /// [`highlights`] as of a document revision: the canvas asks every frame.
    outlines: std::cell::RefCell<Option<(u64, std::sync::Arc<Highlights>)>>,
}

/// An outline reduced to its form: the anchors and handles placed in a unit box, with what tells
/// such outlines apart (kind, fill rule, subpaths and their anchor counts, open or closed). A
/// group's is its objects' together, in order.
struct Form {
    tag: Vec<u64>,
    symbols: Vec<String>,
    points: Vec<Point>,
    /// The unit box → the object.
    frame: Affine,
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`Form::of`] reduced an object to its form on this thread.
    pub(crate) static FORMS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`outlines`] made the outline of a highlighted object on this thread.
    pub(crate) static OUTLINES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many objects [`matches`] looked at on this thread.
    pub(crate) static OBJECTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Form {
    fn of(n: &Node) -> Option<Self> {
        #[cfg(test)]
        FORMS_MADE.with(|c| c.set(c.get() + 1));
        Self::at_depth(n, 0)
    }

    fn at_depth(n: &Node, depth: usize) -> Option<Self> {
        let mut f = Self { tag: vec![], symbols: vec![], points: vec![], frame: Affine::IDENTITY };
        f.add(n, depth)?;
        let first = *f.points.first()?;
        let b = f.points.iter().fold(Rect::from_points(first, first), |r, p| r.union_pt(*p));
        let side = b.width().max(b.height());
        if !(side.is_finite() && side > 1e-9) {
            return None;
        }
        f.frame = Affine::translate(b.origin().to_vec2()) * Affine::scale(side);
        let back = f.frame.inverse();
        f.points.iter_mut().for_each(|p| *p = back * *p);
        Some(f)
    }

    /// Add `n`, `depth` groups down from the selected object; `None` when it isn't supported.
    fn add(&mut self, n: &Node, depth: usize) -> Option<()> {
        let rule = |r: craft_geom::FillRule| u64::from(r == craft_geom::FillRule::EvenOdd);
        match &n.kind {
            // A clipping path only as part of a (clip) group.
            NodeKind::Path { path, rule: r, clipping, guide: false, .. } if !*clipping || depth > 0 => {
                self.tag.extend([0, rule(*r), u64::from(*clipping)]);
                self.push(path);
            }
            NodeKind::Compound { children, rule: r } => {
                self.tag.extend([1, rule(*r), children.len() as u64]);
                for c in children {
                    self.push(c.path_data()?);
                }
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                self.tag.push(2);
                self.symbols.push(symbol.clone());
                self.points.extend([*xf * Point::ZERO, *xf * Point::new(1.0, 0.0), *xf * Point::new(0.0, 1.0)]);
            }
            // Documents are never deeper than `MAX_DEPTH`: the check only bounds the recursion.
            NodeKind::Group { children, clip } if plain_group(n) && depth < vectorcraft_doc::MAX_DEPTH => {
                self.tag.extend([3, u64::from(*clip), children.len() as u64]);
                for c in children {
                    if c.extras().mask.is_some() {
                        return None;
                    }
                    self.add(c, depth + 1)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn push(&mut self, path: &PathData) {
        self.tag.push(path.subpaths.len() as u64);
        for sp in &path.subpaths {
            self.tag.extend([u64::from(sp.closed), sp.anchors.len() as u64]);
            self.points.extend(sp.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]));
        }
    }

    /// The transform that lays this form's object on `o`'s, point for point in order, and whether
    /// it turns the object: a move and a uniform scale when the two lie the same way, otherwise a
    /// turn too. `None` when `o` is another shape, a reflected copy included.
    fn onto(&self, o: &Form) -> Option<(Affine, bool)> {
        if !self.same_structure(o) {
            return None;
        }
        let back = self.frame.inverse();
        if self.points_match(o, Affine::IDENTITY) {
            return Some((o.frame * back, false));
        }
        let turn = self.turn_onto(o)?;
        self.points_match(o, turn).then(|| (o.frame * turn * back, true))
    }

    fn same_structure(&self, o: &Form) -> bool {
        self.tag == o.tag && self.symbols == o.symbols && self.points.len() == o.points.len()
    }

    fn points_match(&self, o: &Form, xf: Affine) -> bool {
        self.points.iter().zip(&o.points).all(|(a, b)| (xf * *a).distance(*b) < SAME)
    }

    fn matches_at(&self, o: &Form, placement: Affine) -> bool {
        self.same_structure(o) && self.points_match(o, o.frame.inverse() * placement * self.frame)
    }

    /// The turn, uniform scale and move (both forms in their unit boxes) that best lays this
    /// form's points on `o`'s in order, by least squares. A turn within [`SQUARE`] of a quarter
    /// turn is that quarter turn exactly.
    fn turn_onto(&self, o: &Form) -> Option<Affine> {
        let n = self.points.len() as f64;
        let middle = |f: &Form| f.points.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / n;
        let (from, to) = (middle(self), middle(o));
        // With the points as complex numbers about their middles, the fit is `Σ conj(p) q / Σ |p|²`.
        let (mut re, mut im, mut spread) = (0.0, 0.0, 0.0);
        for (a, b) in self.points.iter().zip(&o.points) {
            let (p, q) = (a.to_vec2() - from, b.to_vec2() - to);
            re += p.dot(q);
            im += p.cross(q);
            spread += p.hypot2();
        }
        let len = re.hypot(im);
        let scale = len / spread;
        if !(scale.is_finite() && scale > 0.0) {
            return None;
        }
        let (mut cos, mut sin) = (re / len, im / len);
        if cos.abs() < SQUARE {
            (cos, sin) = (0.0, sin.signum());
        } else if sin.abs() < SQUARE {
            (cos, sin) = (cos.signum(), 0.0);
        }
        let (a, b) = (scale * cos, scale * sin);
        Some(Affine::translate(to) * Affine::new([a, b, -b, a, 0.0, 0.0]) * Affine::translate(-from))
    }
}

/// How far apart two forms' points may lie, each form in its unit box, for the forms to be the
/// same. For a turned copy this bounds the angle too: a copy turned and then changed by more than
/// a millionth of its larger side is another shape.
const SAME: f64 = 1e-6;
/// A turn whose sine or cosine is below this is taken as a whole number of quarter turns.
const SQUARE: f64 = 1e-9;

/// Global Edit supports paths, compound paths, symbol instances and groups of them; not images,
/// type, linked files, objects with an opacity mask, clipping paths or guides (the help page lists
/// images, text, masks and links as unsupported).
fn supported(n: &Node) -> bool {
    supports_shape(n, None)
}

/// Check masks and the bounds from [`Form::of`] without collecting or normalizing points.
/// Existing sessions also support live meshes and their own expanded groups with local masks.
fn supports_shape(n: &Node, session: Option<u64>) -> bool {
    let mut b = None;
    form_box(n, 0, session, &mut b).is_some()
        && b.is_some_and(|b: Rect| {
            let side = b.width().max(b.height());
            side.is_finite() && side > 1e-9
        })
}

/// Grow `b` by the control bounds of `n` and its supported children.
fn form_box(n: &Node, depth: usize, session: Option<u64>, b: &mut Option<Rect>) -> Option<()> {
    let live_mesh = matches!(n.kind, NodeKind::Mesh(_));
    if n.extras().mask.is_some() && !session.is_some_and(|id| live_mesh || expansion_model(n, id).is_some()) {
        return None;
    }
    match &n.kind {
        NodeKind::Path { path, clipping, guide: false, .. } if !*clipping || depth > 0 => grow_by_path(b, path),
        NodeKind::Compound { children, .. } => {
            for c in children {
                grow_by_path(b, c.path_data()?);
            }
        }
        NodeKind::SymbolInstance { xf, .. } => {
            for p in [*xf * Point::ZERO, *xf * Point::new(1.0, 0.0), *xf * Point::new(0.0, 1.0)] {
                grow(b, p);
            }
        }
        NodeKind::Mesh(mesh) if session.is_some() && mesh.is_valid() => {
            let bounds = mesh.bounds()?;
            *b = Some(b.map_or(bounds, |b| b.union(bounds)));
        }
        NodeKind::Group { children, .. } if plain_group(n) && depth < vectorcraft_doc::MAX_DEPTH => {
            for c in children {
                form_box(c, depth + 1, session, b)?;
            }
        }
        _ => return None,
    }
    Some(())
}

fn grow_by_path(b: &mut Option<Rect>, path: &PathData) {
    for a in path.subpaths.iter().flat_map(|sp| &sp.anchors) {
        for p in [a.p, a.h_in, a.h_out] {
            grow(b, p);
        }
    }
}

/// `b` grown to take in `p`, as [`Form::of`] measures its points.
fn grow(b: &mut Option<Rect>, p: Point) {
    *b = Some(b.unwrap_or(Rect::from_points(p, p)).union_pt(p));
}

/// A plain group (a clip group too), not one that is live art (a graph, Shaper group, dimension,
/// objects on a path or a tracing).
fn plain_group(n: &Node) -> bool {
    let x = n.extras();
    matches!(n.kind, NodeKind::Group { .. })
        && x.graph.is_none()
        && x.shaper.is_none()
        && x.dimension.is_none()
        && x.objects_on_path.is_none()
        && x.trace.is_none()
}

/// Do `a` and `b` show the same fill and stroke, and so does each object in them (groups like each
/// other)?
fn same_look(a: &Node, b: &Node) -> bool {
    let (sa, sb) = (stroke_of(a), stroke_of(b));
    super::select::same_paint(&fill_of(a), &fill_of(b), true)
        && super::select::same_paint(&sa.0, &sb.0, true)
        && close(sa.1, sb.1)
        && match (&a.kind, &b.kind) {
            (NodeKind::Group { children: x, .. }, NodeKind::Group { children: y, .. }) => x.iter().zip(y).all(|(p, q)| same_look(p, q)),
            _ => true,
        }
}

/// Is `n`, or an object in it, among `ids`?
fn holds(n: &Node, ids: &[NodeId]) -> bool {
    let mut found = false;
    n.walk(&mut |c| found = found || ids.contains(&c.id));
    found
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

/// The members a Global Edit started on the one selected object would take, with `o`: that
/// object first, then the others in paint order. Refused while an object of a dynamic symbol
/// instance's art is selected.
fn matches(s: &Session, o: &Options) -> Result<Vec<(NodeId, Affine)>> {
    super::edit::refuse_symbol_part(s)?;
    let st = s.doc()?;
    let d = &st.doc;
    let [id] = st.selection.objects.as_slice() else { return Err(bad(C, "select one object")) };
    let key = d.node(*id).ok_or_else(|| bad(C, "nothing selected"))?;
    let form = match Form::of(key) {
        Some(f) if supported(key) => f,
        _ => return Err(bad(C, UNSUPPORTED)),
    };
    let symbols = d.symbol_boxes();
    let size = |n: &Node| n.geometric_bounds_with(&symbols).map(|b| (b.width(), b.height()));
    let key_size = size(key);
    let (group, count) = (matches!(key.kind, NodeKind::Group { .. }), key.children().map(Vec::len));
    let boards: Option<Vec<Rect>> = match &o.artboards {
        None => None,
        Some(r) => Some(
            vectorcraft_doc::range::parse_range(r, d.artboards.len())
                .map_err(|e| bad(C, e))?
                .into_iter()
                .filter_map(|i| d.artboards.get(i).map(|a| a.rect))
                .collect(),
        ),
    };
    let on = |r: Rect, b: Rect| b.intersect(r).area() > 0.0 || vectorcraft_doc::artboard_holds(r, b.center());
    let in_scope = |b: Option<Rect>| {
        let Some(b) = b else { return false };
        if !d.artboards.iter().any(|a| on(a.rect, b)) {
            return o.include_canvas;
        }
        boards.as_ref().is_none_or(|rs| rs.iter().any(|r| on(*r, b)))
    };
    // A copy that lies the same way has the size of the selected object when their boxes are as
    // wide and as high; a turned copy, when the transform that lays the object on it doesn't scale.
    let same_size = |b: Option<Rect>, xf: Affine, turned: bool| {
        if turned {
            close(xf.determinant().abs().sqrt(), 1.0)
        } else {
            matches!((key_size, b), (Some((w, h)), Some(b)) if close(w, b.width()) && close(h, b.height()))
        }
    };
    let mut out = vec![(*id, Affine::IDENTITY)];
    let mut cache = st.global_edit_forms.0.borrow_mut();
    let mut pass = cache.forms.pass();
    super::select::walk_selectable(d, st.isolation, |n| {
        #[cfg(test)]
        OBJECTS_WALKED.with(|c| c.set(c.get() + 1));
        if n.id == *id || out.len() >= MAX_MEMBERS {
            return false;
        }
        // Look into layers and plain groups (clip groups too: their art, not their clipping path).
        let look_in = match &n.kind {
            NodeKind::Layer { .. } => return true,
            NodeKind::Group { .. } if !plain_group(n) => return false,
            NodeKind::Group { .. } if !group => return true,
            NodeKind::Group { .. } => true,
            // Only groups are like a group.
            _ if group => return false,
            _ => false,
        };
        // The object count first: it turns most objects down before their form is made.
        if n.children().map(Vec::len) != count {
            return look_in;
        }
        let seen = pass.get(n, || Seen { form: Form::of(n).filter(|_| supported(n)), bounds: None });
        if let Some((xf, turned)) = seen.form.as_ref().and_then(|f| form.onto(f)) {
            let b = seen.bounds(n, &symbols);
            if (!o.size || same_size(b, xf, turned)) && (!o.appearance || same_look(key, n)) && in_scope(b) {
                out.push((n.id, xf));
                // A group taken is taken whole, as compound paths, symbol instances and the others are.
                return false;
            }
        }
        look_in
    });
    cache.forms.end(pass, d);
    Ok(out)
}

/// What [`matches`] and [`outlines`] found for each object they looked at, kept from one call to
/// the next so that after an edit only the objects the edit replaced are measured again. A clone
/// starts empty.
#[derive(Default)]
pub struct FormCache(std::cell::RefCell<FormCacheInner>);

#[derive(Default)]
struct FormCacheInner {
    forms: ByNode<Seen>,
    /// The outline of each highlighted object, or `None` when it has none and its box is shown.
    outlines: ByNode<Option<BezPath>>,
}

/// An object as [`matches`] found it.
struct Seen {
    /// Its form, or `None` when Global Edit doesn't support it.
    form: Option<Form>,
    /// Its geometric bounds, once measured; not kept for an object with symbol instances, whose
    /// bounds follow the symbols' art.
    bounds: Option<Option<Rect>>,
}

impl Seen {
    fn bounds(&mut self, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes<'_>) -> Option<Rect> {
        if self.form.as_ref().is_some_and(|f| !f.symbols.is_empty()) {
            return n.geometric_bounds_with(symbols);
        }
        *self.bounds.get_or_insert_with(|| n.geometric_bounds_with(symbols))
    }
}

/// Values found for nodes of a document, by node address. The layers they were found in are held,
/// which keeps every node in them alive and unchanged (an edit replaces each node it changes), so
/// no other node can have that address while its entry is here.
struct ByNode<T> {
    layers: Vec<Arc<Node>>,
    values: ByAddress<T>,
}

impl<T> Default for ByNode<T> {
    fn default() -> Self {
        Self { layers: vec![], values: ByAddress::default() }
    }
}

/// Values by node address.
type ByAddress<T> = std::collections::HashMap<usize, T, std::hash::BuildHasherDefault<AddressHasher>>;

/// Hashes a node address: a multiply that spreads its bits, with the high half folded into the low
/// half (addresses are aligned, so their low bits are always the same).
#[derive(Default)]
struct AddressHasher(u64);

impl std::hash::Hasher for AddressHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn write_usize(&mut self, n: usize) {
        let x = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = x ^ (x >> 32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// One walk of a document: the values it asks for, taken from the ones kept or found anew.
struct Pass<T> {
    old: ByAddress<T>,
    new: ByAddress<T>,
}

impl<T> Pass<T> {
    fn get(&mut self, n: &Node, find: impl FnOnce() -> T) -> &mut T {
        let at = std::ptr::from_ref(n) as usize;
        let old = &mut self.old;
        self.new.entry(at).or_insert_with(|| old.remove(&at).unwrap_or_else(find))
    }
}

impl<T> ByNode<T> {
    fn pass(&mut self) -> Pass<T> {
        let old = std::mem::take(&mut self.values);
        Pass { new: ByAddress::with_capacity_and_hasher(old.len(), Default::default()), old }
    }

    /// Keep the values `pass` asked for, found in `d`.
    fn end(&mut self, pass: Pass<T>, d: &Document) {
        self.values = pass.new;
        self.layers.clone_from(&d.layers);
    }
}

impl Clone for FormCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for FormCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let c = self.0.borrow();
        f.debug_struct("FormCache").field("forms", &c.forms.values.len()).field("outlines", &c.outlines.values.len()).finish()
    }
}

fn can_toggle(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.global_edit.is_some() {
        return Ok(());
    }
    super::edit::no_symbol_part(s)?;
    let [id] = st.selection.objects.as_slice() else {
        return Err(if st.selection.is_empty() { "nothing selected" } else { "select one object" }.into());
    };
    // The object, a group's contents included, is measured ([`supported`]), not reduced to its
    // form, and the answer is kept until the document's revision moves: the Control bar asks
    // every frame, and a group's walk takes time with the anchors in it.
    let ok = match st.global_edit_support.get() {
        Some((rev, key, ok)) if rev == st.revision && key == *id => ok,
        _ => {
            let ok = st.doc.node(*id).is_some_and(supported);
            st.global_edit_support.set(Some((st.revision, *id, ok)));
            ok
        }
    };
    if ok { Ok(()) } else { Err(UNSUPPORTED.into()) }
}

/// [`can_toggle`]'s answer for the one selected object: the revision and the object it was found
/// for, and whether Global Edit supports it.
pub type SupportCache = std::cell::Cell<Option<(u64, NodeId, bool)>>;

fn toggle(s: &mut Session, p: &Value) -> Result<Value> {
    if s.doc()?.global_edit.is_some() {
        let st = s.doc_mut()?;
        st.global_edit = None;
        st.revision += 1;
        return Ok(json!({ "active": false }));
    }
    let o = s.global_edit_options.with(p, &s.doc()?.doc, C)?;
    let members = matches(s, &o)?;
    if members.len() < 2 {
        return Err(bad(C, "no similar objects found (reflected copies are not matched); change the Global Edit Options and try again"));
    }
    let ids: Vec<u64> = members.iter().map(|(id, _)| id.0).collect();
    let st = s.doc_mut()?;
    let id = NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    st.global_edit = Some(GlobalEdit { id, members, outlines: Default::default() });
    st.revision += 1;
    Ok(json!({ "active": true, "count": ids.len(), "ids": ids }))
}

fn is_on(s: &Session) -> std::result::Result<(), String> {
    match s.active() {
        None => Err("no document open".into()),
        Some(st) if st.global_edit.is_none() => Err("Global Edit is off".into()),
        Some(_) => Ok(()),
    }
}

/// Leave one object out of the Global Edit (a Shift-click on it): not the object it started from.
fn exclude(s: &mut Session, p: &Value) -> Result<Value> {
    let id = checked_id(s, p.get("id").ok_or_else(|| bad(EXCLUDE, "missing id"))?, EXCLUDE)?;
    let st = s.doc_mut()?;
    let Some(ge) = &mut st.global_edit else { return Err(bad(EXCLUDE, "Global Edit is off")) };
    match ge.members.iter().position(|(m, _)| *m == id) {
        Some(i) if i > 0 => {
            ge.members.remove(i);
        }
        _ => return Err(bad(EXCLUDE, "only an object of the Global Edit other than the one it started from can be left out")),
    }
    let ids: Vec<u64> = if ge.members.len() < 2 {
        st.global_edit = None;
        vec![]
    } else {
        ge.members.iter().map(|(id, _)| id.0).collect()
    };
    st.revision += 1;
    Ok(json!({ "active": !ids.is_empty(), "count": ids.len(), "ids": ids }))
}

fn set_options(s: &mut Session, p: &Value) -> Result<Value> {
    let o = s.global_edit_options.with(p, &s.doc()?.doc, OPTIONS)?;
    s.global_edit_options = o.clone();
    Ok(o.json(match_count(s)))
}

/// How many objects Start Global Edit would take now with the session's options (the Results
/// line of the options): 0 unless one supported object is selected.
pub fn match_count(s: &Session) -> usize {
    match s.active() {
        Some(st) if st.global_edit.is_none() => matches(s, &s.global_edit_options).map_or(0, |m| m.len()),
        Some(st) => st.global_edit.as_ref().map_or(0, |g| g.members.len()),
        None => 0,
    }
}

/// Is `id` there, shown and unlocked, with every layer and group it is in?
fn editable(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).is_some_and(|a| a.iter().all(|i| d.node(*i).is_some_and(|n| n.visible && !n.locked && !n.is_template())))
}

/// Whether Global Edit gives the paints that an edit of object `id` changes to the matching objects,
/// as [`propagate`] does: `id` is one of them or is in one, which holds a selected object now or
/// holds `id` selected after the edit (`selects`).
pub(crate) fn shares_paints(st: &crate::DocState, id: NodeId, selects: bool) -> bool {
    st.global_edit.as_ref().is_some_and(|ge| {
        let holders = st.doc.ancestry(id).unwrap_or_default();
        let selected = |m: NodeId| selects || st.doc.node(m).is_some_and(|n| holds(n, &st.selection.objects));
        ge.members.iter().any(|(m, _)| holders.contains(m) && selected(*m))
    })
}

/// An object that takes the place of another in one of the matching groups goes to that place in the
/// others too ([`propagate`]). Returns how many levels deeper than the object its deepest copy is, 0
/// without a deeper one. `up` is the [`Document::ancestry`] of the object whose place it takes.
pub(crate) fn copies_deeper_by(st: &crate::DocState, up: &[NodeId]) -> usize {
    let (Some(ge), d) = (&st.global_edit, &st.doc) else { return 0 };
    let Some(above) = up.iter().position(|id| ge.members.iter().any(|(m, _)| m == id)) else { return 0 };
    let (Some(model), Some(slots @ [_, ..])) = (up.get(above).and_then(|id| d.node(*id)), up.get(above + 1..)) else { return 0 };
    let takes = |id: NodeId| editable(d, id) && d.node(id).is_some_and(|peer| takes_replacement(model, peer, slots, ge.id));
    let deepest = ge.members.iter().filter(|(m, _)| takes(*m)).filter_map(|(m, _)| d.ancestry(*m)).map(|up| up.len()).max();
    deepest.unwrap_or(0).saturating_sub(above + 1)
}

/// Whether [`give`] puts an object that takes the place of another in the group `model` in the matching
/// group `peer` too. `slots` are the objects from the one in `model` down to the replaced one.
fn takes_replacement(model: &Node, peer: &Node, slots: &[NodeId], session_id: u64) -> bool {
    let live_mesh = [model, peer].into_iter().any(contains_live_mesh);
    let Some((slot, below)) = slots.split_first() else { return !live_mesh };
    // A group with an expanded mesh, or with a mesh beside the replaced object, keeps the change to itself.
    if [model, peer].into_iter().any(|n| group_holds_expanded(n, session_id)) || (live_mesh && below.is_empty()) {
        return false;
    }
    match (model.children(), &peer.kind) {
        // In groups of as many objects the change goes to the object at the same place.
        (Some(own), NodeKind::Group { children, .. }) if own.len() == children.len() => own
            .iter()
            .zip(children)
            .find(|(n, _)| n.id == *slot)
            .is_some_and(|(n, at)| at.visible && !at.locked && takes_replacement(n, at, below, session_id)),
        // Otherwise the whole group is replaced.
        _ => !live_mesh,
    }
}

/// After the document of `st` was put back to an earlier one (Undo, Redo, a cancelled interaction
/// or undo group, a failed or panicked command, a preview starting again, Discard Empty Type): the
/// members it lacks (or no longer supports) leave the Global Edit, so that an object made later
/// under a freed id is never edited; with fewer than two left, Global Edit ends.
pub(crate) fn follow_history(st: &mut crate::DocState) {
    let Some(ge) = &mut st.global_edit else { return };
    let d = &st.doc;
    ge.members.retain(|(id, _)| d.node(*id).is_some_and(|n| supports_shape(n, Some(ge.id))));
    if ge.members.len() < 2 {
        st.global_edit = None;
    }
}

/// What an edit changed about a member: what [`propagate`] gives the others.
#[derive(Default)]
struct Changed {
    outline: bool,
    /// The member's appearance before and after the edit, when it changed.
    appearance: Option<[Shared<Appearance>; 2]>,
    opacity: bool,
    blend: bool,
    isolate: bool,
    knockout: bool,
    knockout_shape: bool,
}

impl Changed {
    fn between(a: &Node, b: &Node) -> Self {
        Self {
            outline: a.kind != b.kind || a.bbox_angle != b.bbox_angle,
            appearance: (a.appearance != b.appearance).then(|| [a.appearance.clone(), b.appearance.clone()]),
            opacity: a.opacity != b.opacity,
            blend: a.blend != b.blend,
            isolate: a.isolate != b.isolate,
            knockout: a.knockout != b.knockout,
            knockout_shape: a.knockout_shape != b.knockout_shape,
        }
    }

    /// A replayed transform already scales or moves the peer's own appearance.
    fn exclude_transformed_appearance(&mut self, before: &Node, after: &Node, xf: Affine, scaling: Scaling) {
        if self.appearance.is_some() {
            let mut transformed = before.clone();
            transformed.transform(xf, scaling);
            self.appearance = (transformed.appearance != after.appearance).then(|| [transformed.appearance, after.appearance.clone()]);
        }
    }

    fn any(&self) -> bool {
        self.outline || self.properties()
    }

    fn properties(&self) -> bool {
        self.appearance.is_some() || self.opacity || self.blend || self.isolate || self.knockout || self.knockout_shape
    }

    /// Give `n` what changed, from `model` (the changed member placed on `n`).
    fn apply(&self, model: Node, n: &mut Node, check_outline: &OutlineCheck<'_>) -> Result<()> {
        self.apply_properties(&model, n);
        if self.outline {
            check_outline(n, &model)?;
            // The stored shape goes with the outline it draws.
            CustomShape::copy_stored(&model, n);
            vectorcraft_doc::shape_data::copy_stored(&model, n);
            n.kind = model.kind;
            n.bbox_angle = model.bbox_angle;
        }
        Ok(())
    }

    fn apply_properties(&self, model: &Node, n: &mut Node) {
        if let Some([a, b]) = &self.appearance {
            give_appearance(a, b, &model.appearance, &mut n.appearance);
        }
        if self.opacity {
            n.opacity = model.opacity;
        }
        if self.blend {
            n.blend = model.blend;
        }
        if self.isolate {
            n.isolate = model.isolate;
        }
        if self.knockout {
            n.knockout = model.knockout;
        }
        if self.knockout_shape {
            n.knockout_shape = model.knockout_shape;
        }
    }
}

/// Set each field of `$n` that differs between `$a` and `$b` to the binding of the same name.
macro_rules! give_fields {
    ($a:ident, $b:ident, $n:ident: $($f:ident),+) => {
        $(
            if $a.$f != $b.$f {
                $n.$f = Clone::clone($f);
            }
        )+
    };
}

/// Give `n` what changed about the model's appearance from `a` (before the edit) to `b` (after),
/// with the values of `m` (`b` placed on `n`'s object); the module doc gives the rules.
fn give_appearance(a: &Appearance, b: &Appearance, m: &Appearance, n: &mut Shared<Appearance>) {
    let Appearance { items, effects, contents_index } = m;
    if a.effects != b.effects || a.contents_index != b.contents_index {
        let n = &mut **n;
        give_fields!(a, b, n: effects, contents_index);
    }
    if a.items == b.items {
        return;
    }
    let kinds = |v: &[AppearanceItem]| v.iter().map(AppearanceItem::is_fill).collect::<Vec<_>>();
    if kinds(&a.items) == kinds(&b.items) {
        // Fills and strokes kept in order: each changed one goes to the member's of its kind and
        // rank.
        for (k, ((p, q), mq)) in a.items.iter().zip(&b.items).zip(items).enumerate() {
            if p == q {
                continue;
            }
            let rank = a.items.iter().take(k).filter(|x| x.is_fill() == p.is_fill()).count();
            if let Some(t) = n.items.iter_mut().filter(|x| x.is_fill() == p.is_fill()).nth(rank) {
                give_item(p, q, mq, t);
            }
        }
        return;
    }
    // One item added (`grew`) or removed at `at`, the others kept in order; the member must hold
    // the model's former kinds in order.
    let one = |long: &[AppearanceItem], short: &[AppearanceItem]| {
        if long.len() != short.len() + 1 {
            return None;
        }
        let at = long.iter().zip(short).position(|(x, y)| x != y).unwrap_or(short.len());
        let mut rest = kinds(long);
        rest.remove(at);
        (rest == kinds(short)).then_some(at)
    };
    let step = match (one(&b.items, &a.items), one(&a.items, &b.items)) {
        (Some(at), _) => Some((at, true)),
        (None, Some(at)) => Some((at, false)),
        _ => None,
    };
    match step {
        Some((at, grew)) if kinds(&n.items) == kinds(&a.items) => {
            let n = &mut n.items;
            for (i, (p, t)) in a.items.iter().zip(n.iter_mut()).enumerate() {
                // The model's item after the edit that was `p` before it.
                let j = match (grew, i < at) {
                    (_, true) => i,
                    (true, false) => i + 1,
                    (false, false) if i == at => continue,
                    (false, false) => i - 1,
                };
                if let (Some(q), Some(mq)) = (b.items.get(j), items.get(j))
                    && p != q
                {
                    give_item(p, q, mq, t);
                }
            }
            match (grew, items.get(at)) {
                (true, Some(new)) => n.insert(at.min(n.len()), new.clone()),
                (false, _) if at < n.len() => {
                    n.remove(at);
                }
                _ => {}
            }
        }
        _ => n.items = items.clone(),
    }
}

/// Give the member's fill or stroke `n` the settings of the model's that changed from `a` to `b`,
/// with the values of `m` (`b` placed on the member). A stroke's pen pressure, tilt, bearing,
/// rotation and wheel, and the subpath its end arrowhead is on, stay its own.
fn give_item(a: &AppearanceItem, b: &AppearanceItem, m: &AppearanceItem, n: &mut AppearanceItem) {
    use AppearanceItem::{Fill, Stroke};
    match (a, b, m, n) {
        (Fill(a), Fill(b), Fill(m), Fill(n)) => {
            let FillLayer {
                paint,
                opacity,
                blend,
                visible,
                effects,
                overprint,
                source_inks: _,
                mesh_inks: _,
                mesh_source: _,
                plate_source: _,
                darkened: _,
                open: _,
                part: _,
                measure_for_marks: _,
            } = m;
            give_fields!(a, b, n: paint, opacity, blend, visible, effects, overprint);
        }
        (Stroke(a), Stroke(b), Stroke(m), Stroke(n)) => give_stroke(a, b, m, n),
        _ => {}
    }
}

fn give_stroke(a: &StrokeLayer, b: &StrokeLayer, m: &StrokeLayer, n: &mut StrokeLayer) {
    let StrokeLayer {
        source_inks: _,
        plate_source: _,
        brush_placement: _,
        brush_space: _,
        measure_in_clip_fill: _,
        measure_for_marks: _,
        darkened: _,
        paint,
        width,
        cap,
        join,
        miter_limit,
        align,
        dash,
        start_arrow,
        end_arrow,
        end_arrow_subpath: _,
        arrow_scale,
        profile,
        profile_start,
        brush,
        brush_options,
        brush_uses_width_profile,
        opacity,
        blend,
        visible,
        effects,
        arrow_align,
        overprint,
        gradient_mode,
        pressure: _,
        tilt: _,
        bearing: _,
        rotation: _,
        wheel: _,
    } = m;
    give_fields!(a, b, n: paint, width, cap, join, miter_limit, align, dash, start_arrow, end_arrow, arrow_scale, profile, profile_start, brush, brush_options, brush_uses_width_profile, opacity, blend, visible, effects, arrow_align, overprint, gradient_mode);
    if n.profile.is_none() {
        n.profile_start = 0.0;
    }
    // A stroke's own brush settings go with the brush they set: a new brush takes the model's.
    if a.brush != b.brush {
        n.brush_options = brush_options.clone();
    }
    if a.brush != b.brush || a.profile != b.profile || a.profile_start != b.profile_start {
        n.brush_uses_width_profile = n.profile.is_some() && *brush_uses_width_profile;
    }
}

/// Give the children of a copy placed on another object ids of that object's: its own children's
/// in order, new ids for any more and for everything deeper.
fn renumber(children: &mut [std::sync::Arc<Node>], own: &[NodeId], d: &mut Document) {
    for (i, c) in children.iter_mut().enumerate() {
        let c = std::sync::Arc::make_mut(c);
        c.id = own.get(i).copied().unwrap_or_else(|| d.alloc_id());
        c.remap_blend_child_ids(|c| {
            if let Some(ch) = c.children_mut() {
                renumber(ch, &[], d);
            }
        });
    }
}

fn contains_live_mesh(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Mesh(_)) || n.children().is_some_and(|children| children.iter().any(|c| contains_live_mesh(c)))
}

/// Share a deletion when the current slots correspond and the survivors keep their order.
fn delete_matching_slots(before: &Node, after: &Node, peer: &mut Node, ctx: &GiveContext<'_>) {
    let (Some(before), Some(after), Some(peers)) = (before.children(), after.children(), peer.children()) else { return };
    if before.len() != peers.len() || after.len() >= before.len() {
        return;
    }
    let mut remaining = after.iter().peekable();
    let mut keep = Vec::with_capacity(before.len());
    for (old, target) in before.iter().zip(peers) {
        let survives = remaining.next_if(|child| child.id == old.id).is_some();
        if !ctx.matching_deletion_slot(old, target, !survives, 1) {
            return;
        }
        keep.push(survives);
    }
    if remaining.peek().is_none()
        && let Some(peers) = peer.children_mut()
    {
        let mut keep = keep.into_iter();
        peers.retain(|_| keep.next() == Some(true));
    }
}

/// Give member `n` what changed from `a` to `b` (the model before and after the edit), with the
/// values of `m` (`b` placed on `n`): in a group that kept its objects (as many, the group still a
/// group of the same kind), each object's change to the shown and unlocked object at its place;
/// otherwise as one object, whose new children keep `n`'s ids in order. Mesh effects
/// take precedence so independently expanded peers keep their artwork. Return whether the caller
/// should snap the whole result. Groups with expanded meshes snap only the artwork that took edits.
fn give(a: &Node, b: &Node, mut m: Node, n: &mut Node, ctx: &mut GiveContext<'_>, check_slots: bool) -> Result<bool> {
    let mut changed = Changed::between(a, b);
    let give_node = if check_slots {
        // Creation and expansion can already have changed the peer's kind in this edit.
        let peer_slot = match ctx.mesh_effect {
            MeshEffect::Create { .. } | MeshEffect::Expand(_) => ctx.before.node(n.id).unwrap_or(n),
            _ => n,
        };
        let can_descend = ctx.ordinary_group_pair(a, peer_slot);
        // Check an ordinary group's full contents for edits to the group itself. Descendant
        // edits can still follow the matching slots when another part of the group diverged.
        let affine = ctx.recorded_transform(a.id).is_some();
        let own_edit = changed.properties() || a.bbox_angle != b.bbox_angle || affine;
        let matched = (!can_descend || own_edit) && ctx.corresponding_child(a, peer_slot, 1);
        if !matched && (!can_descend || affine) {
            return Ok(false);
        }
        matched
    } else {
        true
    };
    if changed.outline
        && let Some(snap) = ctx.apply_mesh_effect(a, b, n)?
    {
        return Ok(snap);
    }
    let mesh_group = [a, b, &*n].into_iter().any(|node| group_holds_expanded(node, ctx.session_id));
    let live_mesh = matches!(a.kind, NodeKind::Mesh(_)) || matches!(n.kind, NodeKind::Mesh(_));
    let live_group = [a, b, &*n].into_iter().any(|node| matches!(node.kind, NodeKind::Group { .. }) && contains_live_mesh(node));
    if (mesh_group || live_mesh || live_group) && std::mem::discriminant(&a.kind) != std::mem::discriminant(&b.kind) {
        // A baked replacement consumes appearance along with geometry. Preserve both on the peer.
        return Ok(false);
    }
    if mesh_group || check_slots || (live_group && matches!(ctx.mesh_effect, MeshEffect::Distort(_))) {
        // A path that declined mesh conversion keeps its own geometry.
        if give_node && matches!((&a.kind, &n.kind), (NodeKind::Group { .. }, NodeKind::Group { .. })) && ctx.give_group_transform(a, b, &m, n)? {
            return Ok(false);
        }
        if [a, b, &*n].into_iter().any(|node| expanded_here(node, ctx.session_id)) {
            changed.apply_properties(&m, n);
            return Ok(false);
        }
    }
    if changed.outline && live_mesh {
        give_mesh(a, b, &m, n, ctx, &mut changed)?;
        changed.outline = false;
    }
    let check_slots = mesh_group || (check_slots && matches!(a.kind, NodeKind::Group { .. }));
    let len = a.children().map(Vec::len);
    let same_group_kind = matches!(
        (&a.kind, &b.kind, &n.kind),
        (NodeKind::Group { clip: x, .. }, NodeKind::Group { clip: y, .. }, NodeKind::Group { clip: z, .. })
            if x == y && (!check_slots || x == z)
    );
    let same_child_ids = a.children().zip(b.children()).is_some_and(|(a, b)| a.iter().map(|c| c.id).eq(b.iter().map(|c| c.id)));
    if live_group && !check_slots && (!same_child_ids || !same_group_kind || n.children().map(Vec::len) != len) {
        if ctx.ordinary_group_pair(a, n) && ctx.ordinary_group_pair(a, b) {
            delete_matching_slots(a, b, n, ctx);
        }
        changed.apply_properties(&m, n);
        return Ok(false);
    }
    let kept = same_group_kind
        && if check_slots {
            // A structural edit stays local. A prior deletion can leave fewer slots on one side.
            same_child_ids
        } else {
            [b, &m, &*n].iter().all(|x| x.children().map(Vec::len) == len)
        };
    if check_slots && !kept {
        if give_node {
            changed.apply_properties(&m, n);
        }
        return Ok(false);
    }
    if kept {
        if let (Some(ac), Some(bc), Some(mc), Some(nc)) = (a.children(), b.children(), m.children(), n.children_mut()) {
            for (((p, q), mq), t) in ac.iter().zip(bc).zip(mc).zip(nc.iter_mut()) {
                if !std::sync::Arc::ptr_eq(p, q) && t.visible && !t.locked && !ctx.mesh_effect.has_direct_placement(ctx.before, t.id) {
                    let target = std::sync::Arc::make_mut(t);
                    if give(p, q, (**mq).clone(), target, ctx, check_slots)? && check_slots {
                        super::object::keep_pixel_aligned_with(target, Scaling::default(), ctx.masks);
                    }
                }
            }
        }
        if give_node && a.bbox_angle != b.bbox_angle {
            n.bbox_angle = m.bbox_angle;
        }
        changed.outline = false;
    } else if changed.outline {
        let own: Vec<NodeId> = n.children().map(|c| c.iter().map(|c| c.id).collect()).unwrap_or_default();
        m.remap_blend_child_ids(|m| {
            if let Some(ch) = m.children_mut() {
                renumber(ch, &own, ctx.doc);
            }
        });
    }
    if give_node {
        changed.apply(m, n, ctx.check_outline)?;
    }
    Ok(!check_slots)
}

struct GiveContext<'a> {
    before: &'a Document,
    doc: &'a mut Document,
    placement: Affine,
    session_id: u64,
    mesh_effect: MeshEffect<'a>,
    result: &'a mut Propagation,
    check_outline: &'a OutlineCheck<'a>,
    /// The opacity masks that the peers of the edit share.
    masks: &'a mut TransformedMasks,
}

pub(crate) type OutlineCheck<'a> = dyn Fn(&Node, &Node) -> Result<()> + 'a;
type MeshTransform<'a> = dyn Fn(&Document, NodeId) -> Option<(Affine, Scaling)> + 'a;

fn expanded_here(n: &Node, session_id: u64) -> bool {
    n.extras().expanded_mesh_session.is_some_and(|(session, _, _)| session == session_id) && matches!(n.kind, NodeKind::Group { .. })
}

fn expansion_model(n: &Node, session_id: u64) -> Option<NodeId> {
    let (session, model, owner) = n.extras().expanded_mesh_session?;
    (session == session_id && owner == n.id && matches!(n.kind, NodeKind::Group { .. })).then_some(model)
}

fn contains_expanded(n: &Node, session_id: u64) -> bool {
    expanded_here(n, session_id) || n.children().is_some_and(|children| children.iter().any(|c| contains_expanded(c, session_id)))
}

fn group_holds_expanded(n: &Node, session_id: u64) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && contains_expanded(n, session_id)
}

/// The mesh-specific part of an edit. Affine commands supply their transform so the
/// same operation can be applied to a peer's own grid or expanded pieces.
/// `RecordedTransforms` also preserves placements the command chose, including
/// for objects it kept in place.
#[derive(Clone, Copy)]
pub(crate) enum MeshEffect<'a> {
    None,
    Create { settings: super::live::MeshCreate, requested: &'a [NodeId] },
    Expand(&'a super::live::MeshExpansion),
    Transform(&'a MeshTransform<'a>),
    Distort(&'a MeshTransform<'a>),
    RecordedTransforms(&'a MeshTransform<'a>),
}

impl MeshEffect<'_> {
    fn has_direct_placement(self, before: &Document, id: NodeId) -> bool {
        match self {
            Self::RecordedTransforms(transform) => transform(before, id).is_some(),
            _ => false,
        }
    }

    fn transform(self, before: &Document, id: NodeId) -> Option<(Affine, Scaling)> {
        match self {
            Self::Transform(transform) | Self::Distort(transform) | Self::RecordedTransforms(transform) => transform(before, id),
            _ => None,
        }
    }
}

impl GiveContext<'_> {
    fn matching_deletion_slot(&self, model: &Node, peer: &Node, removing: bool, depth: usize) -> bool {
        if depth > vectorcraft_doc::MAX_DEPTH || (removing && (!peer.visible || peer.locked || peer.is_template())) {
            return false;
        }
        match (&model.kind, &peer.kind) {
            (NodeKind::Mesh(_), NodeKind::Mesh(_)) => model.extras().mesh_grid.zip(peer.extras().mesh_grid).is_some_and(|(a, b)| a.0 == b.0),
            _ if self.ordinary_group_pair(model, peer) => self.matching_deletion_children(model, peer, removing, depth),
            (NodeKind::Compound { .. }, NodeKind::Compound { .. }) => {
                self.corresponding_child(model, peer, depth) && self.matching_deletion_children(model, peer, removing, depth)
            }
            _ => self.corresponding_child(model, peer, depth),
        }
    }

    fn matching_deletion_children(&self, model: &Node, peer: &Node, removing: bool, depth: usize) -> bool {
        model.children().zip(peer.children()).is_some_and(|(a, b)| {
            !a.is_empty() && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.matching_deletion_slot(a, b, removing, depth + 1))
        })
    }

    fn ordinary_group_pair(&self, a: &Node, b: &Node) -> bool {
        matches!((&a.kind, &b.kind), (NodeKind::Group { clip: a, .. }, NodeKind::Group { clip: b, .. }) if a == b)
            && [a, b].into_iter().all(|n| plain_group(n) && !expanded_here(n, self.session_id) && n.extras().mask.is_none())
    }

    fn corresponding_child(&self, before: &Node, peer: &Node, depth: usize) -> bool {
        let expanded = expanded_here(before, self.session_id);
        if expanded != expanded_here(peer, self.session_id) {
            return false;
        }
        if expanded {
            let model = expansion_model(before, self.session_id);
            return model.is_some() && model == expansion_model(peer, self.session_id);
        }
        // A live mesh retains its slot when it gets a local mask.
        if matches!((&before.kind, &peer.kind), (NodeKind::Mesh(_), NodeKind::Mesh(_))) {
            return true;
        }
        if before.extras().mask.is_some() || peer.extras().mask.is_some() {
            return false;
        }
        match (&before.kind, &peer.kind) {
            (NodeKind::Group { children: a, .. }, NodeKind::Group { children: b, .. })
                if self.ordinary_group_pair(before, peer) && depth < vectorcraft_doc::MAX_DEPTH =>
            {
                !a.is_empty() && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.corresponding_child(a, b, depth + 1))
            }
            _ => Form::at_depth(before, depth).zip(Form::at_depth(peer, depth)).is_some_and(|(a, n)| a.matches_at(&n, self.placement)),
        }
    }

    /// The transform the command recorded for object `id`, scaled as an edit of a peer repeats it.
    fn recorded_transform(&self, id: NodeId) -> Option<(Affine, Scaling)> {
        self.mesh_effect.transform(self.before, id).map(|(xf, scaling)| (xf, scaling.for_edit()))
    }

    fn transform_in_peer_frame(&self, xf: Affine) -> Affine {
        self.placement * xf * self.placement.inverse()
    }

    fn geometry_was_edited(&self, n: &Node) -> bool {
        self.before.node(n.id).is_some_and(|before| before.kind != n.kind || before.bbox_angle != n.bbox_angle)
    }

    fn keep_direct_edit(&self, n: &Node) -> bool {
        self.mesh_effect.has_direct_placement(self.before, n.id)
            || self.before.node(n.id).is_some_and(|before| {
                !std::ptr::eq(before, n)
                    && (self.recorded_transform(n.id).is_some()
                        || (n.children().is_none() && (before.kind != n.kind || before.bbox_angle != n.bbox_angle)))
            })
    }

    fn protect_child(&self, n: &Node, replayed: bool, protected: bool) -> bool {
        (protected && (!n.visible || n.locked || n.is_template())) || (replayed && self.keep_direct_edit(n))
    }

    fn give_group_transform(&mut self, before: &Node, after: &Node, placed: &Node, peer: &mut Node) -> Result<bool> {
        let Some((xf, scaling)) = self.recorded_transform(before.id) else { return Ok(false) };
        if self.recorded_transform(peer.id).is_some() {
            return Ok(true);
        }
        let original = peer.clone();
        let peer_xf = self.transform_in_peer_frame(xf);
        peer.start_corner_axes(self.before.corner_placement(peer.id), Some((peer_xf, scaling.repeater_extent)));
        if matches!(self.mesh_effect, MeshEffect::Distort(_)) {
            super::xform::warp_affine_node(peer, peer_xf, &|child| !self.protect_child(child, true, true))?;
        } else {
            peer.transform_with(peer_xf, scaling, self.masks);
            // Scaling already applies to the peer's own appearance. Pass on any
            // additional edits, such as Make Pixel Perfect rounding the stroke width.
            let mut changed = Changed::between(before, after);
            changed.exclude_transformed_appearance(before, after, xf, scaling);
            changed.apply_properties(placed, peer);
        }
        super::object::keep_pixel_aligned_with(peer, Scaling::default(), self.masks);
        keep_protected_children(&original, peer, self, true, true);
        Ok(true)
    }

    /// Replay a mesh command and report whether its result needs to snap to the pixel grid.
    fn apply_mesh_effect(&mut self, before: &Node, after: &Node, peer: &mut Node) -> Result<Option<bool>> {
        Ok(match self.mesh_effect {
            MeshEffect::Create { settings, .. } if !matches!(before.kind, NodeKind::Mesh(_)) && matches!(after.kind, NodeKind::Mesh(_)) => {
                self.convert_mesh_peer(settings, after, peer);
                Some(true)
            }
            MeshEffect::Expand(expansion) if matches!((&before.kind, &after.kind), (NodeKind::Mesh(_), NodeKind::Group { .. })) => {
                if matches!(peer.kind, NodeKind::Mesh(_)) {
                    *peer = super::live::expand_mesh(self.doc, peer, Some((self.session_id, after.id)), expansion)?;
                    Some(true)
                } else if expansion_model(peer, self.session_id) == Some(peer.id)
                    && self.before.node(peer.id).is_some_and(|p| matches!(p.kind, NodeKind::Mesh(_)))
                {
                    // This peer was already expanded by the same command. Keep its pieces.
                    peer.extras_mut().expanded_mesh_session = Some((self.session_id, after.id, peer.id));
                    Some(false)
                } else {
                    None
                }
            }
            _ => None,
        })
    }

    fn convert_mesh_peer(&mut self, settings: super::live::MeshCreate, model: &Node, peer: &mut Node) {
        let Some(source) = self.before.node(peer.id) else { return };
        // Rebuild direct conversions in this edit in the same frame as the other peers.
        if matches!(source.kind, NodeKind::Mesh(_)) {
            return;
        }
        match settings.peer(self.doc, source, self.placement) {
            Ok((mesh, index)) => {
                if let Some(index) = index {
                    self.result.mesh_indices.insert(peer.id, index);
                }
                let grid = model.extras().mesh_grid.map(|(id, _)| (id, self.placement.with_translation(Vec2::ZERO)));
                super::live::set_mesh(peer, mesh, grid);
                peer.bbox_angle = vectorcraft_doc::orient::transformed_angle(model.bbox_angle, self.placement);
            }
            Err(reason) => {
                self.result.mesh_refusals.insert(peer.id, reason);
                // A direct conversion may have succeeded at the page point. The mapped
                // conversion decides the outcome for this peer before the edit commits.
                if matches!(peer.kind, NodeKind::Mesh(_)) {
                    *peer = source.clone();
                }
            }
        }
    }
}

/// Transfer point edits by grid index, keeping the peer's untouched geometry and paint.
fn give_mesh(a: &Node, b: &Node, placed: &Node, n: &mut Node, ctx: &mut GiveContext<'_>, changed: &mut Changed) -> Result<()> {
    if ctx.geometry_was_edited(n) {
        return Ok(());
    }
    let peer_grid = n.extras().mesh_grid;
    let (NodeKind::Mesh(before), NodeKind::Mesh(after), NodeKind::Mesh(peer)) = (&a.kind, &b.kind, &mut n.kind) else { return Ok(()) };
    if let Some((xf, scaling)) = ctx.recorded_transform(a.id) {
        let peer_xf = ctx.transform_in_peer_frame(xf);
        n.start_corner_axes(ctx.before.corner_placement(n.id), Some((peer_xf, scaling.repeater_extent)));
        if matches!(ctx.mesh_effect, MeshEffect::Distort(_)) {
            super::xform::transform_for_distort(n, peer_xf, &|_| true)?;
        } else {
            n.transform_with(peer_xf, scaling, ctx.masks);
        }
        changed.exclude_transformed_appearance(a, b, xf, scaling);
        return Ok(());
    }
    if a.bbox_angle != b.bbox_angle {
        n.bbox_angle = placed.bbox_angle;
    }
    let (Some((id, frame)), Some((peer_id, peer_frame))) = (a.extras().mesh_grid, peer_grid) else { return Ok(()) };
    let size = (before.rows, before.cols);
    if id != peer_id
        || b.extras().mesh_grid != Some((id, frame))
        || [before, after, &*peer].into_iter().any(|m| (m.rows, m.cols) != size || !m.is_valid())
    {
        return Ok(());
    }
    let vector = peer_frame * frame.inverse();
    if !vector.is_finite() {
        return Ok(());
    }
    let delta = |v: Vec2| (vector * (Point::ORIGIN + v)).to_vec2();
    for ((a, b), p) in before.points.iter().zip(&after.points).zip(&mut peer.points) {
        if a.p != b.p {
            p.p += delta(b.p - a.p);
        }
        for ((a, b), h) in a.handles.iter().zip(&b.handles).zip(&mut p.handles) {
            if a != b {
                *h += delta(*b - *a);
            }
        }
        if a.color != b.color || a.swatch != b.swatch || a.tint != b.tint {
            p.set_paint(&b.paint());
        }
        if a.opacity != b.opacity {
            p.opacity = b.opacity;
        }
    }
    Ok(())
}

/// Restore descendants from the command's result after Global Edit replay and pixel snapping.
fn keep_protected_children(before: &Node, peer: &mut Node, ctx: &GiveContext<'_>, replayed: bool, protected: bool) {
    let protected = protected || (expanded_here(before, ctx.session_id) && expanded_here(peer, ctx.session_id));
    let (Some(was), Some(now)) = (before.children(), peer.children_mut()) else { return };
    for (original, piece) in was.iter().zip(now) {
        if original.id != piece.id || std::sync::Arc::ptr_eq(original, piece) {
            continue;
        }
        if ctx.protect_child(original, replayed, protected) {
            *piece = original.clone();
        } else if original.children().is_some() {
            keep_protected_children(original, std::sync::Arc::make_mut(piece), ctx, replayed, protected);
        }
    }
}

#[derive(Default)]
pub(crate) struct Propagation {
    pub edited: Vec<NodeId>,
    pub mesh_refusals: std::collections::BTreeMap<NodeId, &'static str>,
    pub mesh_indices: std::collections::BTreeMap<NodeId, usize>,
    /// Requested conversions confirmed by the session before it saves the edit to history.
    pub created_meshes: Vec<NodeId>,
}

/// After an edit made while Global Edit is on (`before` → `d`): the first member selected before
/// or after the edit (or holding an object that is) that it changed is the model, and every other
/// member that is shown, unlocked and has no placement recorded by the command gets what changed
/// about it, placed by the members' transforms. → the members it changed so (which
/// [`Session::edit`] checks stay within the canvas,
/// as it checks the selection, and on the drawing area with [`check_members_on_drawing_area`]),
/// and why any mesh conversions were refused. Check each copied
/// outline before it replaces the peer's geometry and before alignment can change it.
pub(crate) fn propagate(
    before: &Document,
    d: &mut Document,
    ge: &GlobalEdit,
    selected: [&[NodeId]; 2],
    mesh_effect: MeshEffect<'_>,
    check_outline: &OutlineCheck<'_>,
) -> Result<Propagation> {
    let mut models = ge.members.iter().filter_map(|(id, xf)| {
        let (a, b) = (before.node(*id)?, d.node(*id)?);
        if std::ptr::eq(a, b) || !Changed::between(a, b).any() || !selected.iter().any(|s| holds(a, s) || holds(b, s)) {
            return None;
        }
        Some((*id, *xf, a, b))
    });
    let mut result = Propagation::default();
    let Some(first) = models.next() else { return Ok(result) };
    let replay_affine = matches!(mesh_effect, MeshEffect::Transform(_) | MeshEffect::Distort(_) | MeshEffect::RecordedTransforms(_));
    let holds_expanded = |a, b| group_holds_expanded(a, ge.id) || group_holds_expanded(b, ge.id);
    // A directly moved descendant can make its group the first changed member.
    // Prefer the whole-group transform so it can still reach that member's other artwork.
    let (model_id, model_xf, was, model) =
        if replay_affine && matches!(first.2.kind, NodeKind::Group { .. }) && mesh_effect.transform(before, first.0).is_none() {
            models
                .find(|&(id, _, a, b)| {
                    matches!(a.kind, NodeKind::Group { .. })
                        && mesh_effect.transform(before, id).is_some()
                        && (holds_expanded(first.2, first.3) || holds_expanded(a, b))
                })
                .unwrap_or(first)
        } else {
            first
        };
    let model = model.clone();
    let back = model_xf.inverse();
    let mut masks = TransformedMasks::default();
    for (id, xf) in &ge.members {
        if *id == model_id || mesh_effect.has_direct_placement(before, *id) || !editable(d, *id) {
            continue;
        }
        let Some(mut n) = d.node(*id).cloned() else { continue };
        let placement = *xf * back;
        let mut ctx =
            GiveContext { before, doc: d, placement, session_id: ge.id, mesh_effect, result: &mut result, check_outline, masks: &mut masks };
        let original = (replay_affine && n.children().is_some()).then(|| n.clone());
        let snap = if let Some(snap) = ctx.apply_mesh_effect(was, &model, &mut n)? {
            snap
        } else {
            let mut placed = model.clone();
            placed.transform_with(placement, Scaling::default(), ctx.masks);
            give(was, &model, placed, &mut n, &mut ctx, false)?
        };
        if snap {
            super::object::keep_pixel_aligned_with(&mut n, Scaling::default(), ctx.masks);
            if let Some(original) = &original {
                keep_protected_children(original, &mut n, &ctx, false, false);
            }
        }
        if let Some(slot) = d.node_mut(*id) {
            *slot = n;
            result.edited.push(*id);
        }
        super::object::keep_compound_aligned(d, *id, Scaling::default(), &mut masks);
    }
    keep_series_changes(before, d, &result.edited);
    Ok(result)
}

/// An error when the edit `before` → `d` took one of the members `edited`, which Global Edit changed with the
/// edited one, from the drawing area completely off it, as a move gives for the objects it moves. A member that
/// was off the area already can go anywhere. A member that got new paint or effects and no new outline is not
/// checked.
pub(crate) fn check_members_on_drawing_area(before: &Document, d: &Document, edited: &[NodeId]) -> Result<()> {
    if edited.is_empty() || d.canvas.is_infinite() {
        return Ok(());
    }
    let on_area: HashSet<NodeId> = super::object::on_drawing_area(d, edited).into_iter().collect();
    let moved = |id: NodeId| before.node(id).zip(d.node(id)).is_some_and(|(was, now)| !keeps_outline(was, now));
    let moved_off: Vec<NodeId> = edited.iter().copied().filter(|id| !on_area.contains(id) && moved(*id)).collect();
    super::object::ensure_stayed_on_drawing_area(d, &super::object::on_drawing_area(before, &moved_off))
}

/// Whether every path and symbol instance of the member `now` is the one that `was` has in its place, whatever the
/// paints and effects. Other art, such as a gradient mesh, is compared by its bounds.
fn keeps_outline(was: &Node, now: &Node) -> bool {
    match (&was.kind, &now.kind) {
        (NodeKind::Path { path: a, .. }, NodeKind::Path { path: b, .. }) => a == b,
        (NodeKind::SymbolInstance { .. }, NodeKind::SymbolInstance { .. }) => was.kind == now.kind,
        (NodeKind::Group { children: a, .. }, NodeKind::Group { children: b, .. })
        | (NodeKind::Compound { children: a, .. }, NodeKind::Compound { children: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| keeps_outline(a, b))
        }
        _ => was.geometric_bounds() == now.geometric_bounds(),
    }
}

/// Fit the text wraps of the art that an edit made of the selected objects and that Global Edit gave to
/// the members `spread` ([`super::textwrap_results::fit_spread_wraps`]). After Expand Gradient Mesh, fit
/// those of the selected meshes and their Global Edit peers
/// ([`super::textwrap_results::fit_made_wraps`]), make the pieces of the meshes that lost theirs overlap,
/// then check the saved size of the result.
pub(crate) fn settle_expanded_art(
    before: &Document,
    d: &mut Arc<Document>,
    mesh_effect: MeshEffect<'_>,
    selected: &[NodeId],
    spread: &[NodeId],
) -> Result<()> {
    let MeshEffect::Expand(expansion) = mesh_effect else {
        if spread.is_empty() {
            return Ok(());
        }
        return super::textwrap_results::fit_spread_wraps(before, Arc::make_mut(d), selected, spread);
    };
    let doc = Arc::make_mut(d);
    super::textwrap_results::fit_made_wraps(before, doc, selected.iter().chain(spread).copied())?;
    super::live::overlap_unwrapped_pieces(before, doc, selected, expansion);
    for id in super::live::overlap_unwrapped_pieces(before, doc, spread, expansion) {
        if let Some(n) = doc.node_mut(id) {
            super::object::keep_pixel_aligned(n, Scaling::default());
        }
    }
    super::live::check_mesh_document_budget(d)
}

/// Store on their graphs what the members `edited`, and the objects in them, took on the paths directly in a graph
/// series, and the transparency a series group among them took, for the graph's next redraw. The edited member is left to
/// the edit's own command.
fn keep_series_changes(before: &Document, d: &mut Document, edited: &[NodeId]) {
    let mut taken = vec![];
    for id in edited {
        if let Some(n) = d.node(*id) {
            n.walk(&mut |c: &Node| taken.push(c.id));
        }
    }
    super::appearance::capture_series_changes(before, d, &taken);
    let groups = super::graph::series_groups_among(d, &taken);
    super::graph::capture_series_object_opacity(d, &groups);
}

/// The outlines of the members of the active document's Global Edit that are not selected, hold
/// no selected object and sit inside no selected object, in their layer's colour: the canvas
/// highlights them while Global Edit is on. While it is off, with one supported object selected,
/// they are the outlines of the objects Start Global Edit would take with the Global Edit Options
/// ([`similar`]), or none with Highlight Similar Objects off.
pub fn highlights(s: &Session) -> std::sync::Arc<Highlights> {
    let Some(st) = s.active() else { return NO_HIGHLIGHTS.clone() };
    let Some(ge) = &st.global_edit else { return similar(s) };
    // A rollback can restore the preview cache even while Global Edit supplies the outlines.
    if !s.prefs.highlight_similar_objects {
        forget_similar(st);
    }
    if let Some((rev, out)) = &*ge.outlines.borrow()
        && *rev == st.revision
    {
        return out.clone();
    }
    let out = Highlights::new(outlines(st, &ge.members));
    *ge.outlines.borrow_mut() = Some((st.revision, out.clone()));
    out
}

/// [`similar`]'s outlines as of a document revision, with what they were found from.
pub type SimilarCache = std::cell::RefCell<Option<Similar>>;

/// [`similar`]'s outlines and what they were found from.
#[derive(Clone, Debug)]
pub struct Similar {
    revision: u64,
    options: Options,
    /// The document, the one selected object and the isolated object they were found with.
    doc: Arc<Document>,
    key: NodeId,
    isolation: Option<NodeId>,
    out: Arc<Highlights>,
}

/// Drop the outlines [`similar`] kept for a document, if any, and the forms they were found from,
/// with the document and the layers those hold: Highlight Similar Objects is off.
pub(crate) fn forget_similar(st: &crate::DocState) {
    if st.similar_outlines.take().is_some() {
        st.global_edit_forms.0.take();
    }
}

/// Before Global Edit starts: with one supported object selected, the outlines of the other
/// objects Start Global Edit would take now with the session's Global Edit Options, so the canvas
/// shows them as soon as the object is selected. None while Selection & Anchor Display ›
/// Highlight Similar Objects is off (without a walk), during a document-editing interaction,
/// or when fewer than two objects would be taken. Kept per document revision and
/// options, as finding them walks the whole document. After an edit that replaced only the
/// selected object, and left what the others are compared with as it was (a move), the outlines
/// found before are kept without a walk.
pub fn similar(s: &Session) -> std::sync::Arc<Highlights> {
    let Some(st) = s.active() else { return NO_HIGHLIGHTS.clone() };
    if !s.prefs.highlight_similar_objects {
        // A document put back after a failed batch or script can bring outlines kept before the
        // preference was turned off.
        forget_similar(st);
        return NO_HIGHLIGHTS.clone();
    }
    // Global Edit is refused while an object of a dynamic symbol instance's art is selected.
    if st.global_edit.is_some() || st.interaction.is_some() || st.selection.objects.len() != 1 || super::edit::refuse_symbol_part(s).is_err() {
        return NO_HIGHLIGHTS.clone();
    }
    let o = &s.global_edit_options;
    let key = st.selection.objects[0];
    if let Some(c) = &mut *st.similar_outlines.borrow_mut()
        && c.options == *o
        && c.key == key
        && c.isolation == st.isolation
        && (c.revision == st.revision || Arc::ptr_eq(&c.doc, &st.doc) || only_key_changed(&c.doc, &st.doc, key))
    {
        c.revision = st.revision;
        c.doc = st.doc.clone();
        return c.out.clone();
    }
    let out = Highlights::new(match matches(s, o) {
        Ok(m) if m.len() >= 2 => outlines(st, &m),
        _ => vec![],
    });
    *st.similar_outlines.borrow_mut() =
        Some(Similar { revision: st.revision, options: o.clone(), doc: st.doc.clone(), key, isolation: st.isolation, out: out.clone() });
    out
}

/// Would [`matches`] find the same objects in `now` as in `then`, with `key` selected in both?
/// True when the layers differ only in `key` and in the layers and groups that hold it (the same
/// apart from their contents), `key` is compared with the others as before ([`same_key`]), and the
/// rest of the document is the same. A group that holds `key` is never like it (its form holds
/// `key`'s and more), so the walk looks into it before and after alike.
fn only_key_changed(then: &Document, now: &Document, key: NodeId) -> bool {
    let mut found = None;
    let same_symbol = |a: &vectorcraft_doc::Symbol, b: &vectorcraft_doc::Symbol| {
        a.name == b.name && a.dynamic == b.dynamic && (Arc::ptr_eq(&a.art, &b.art) || a.art == b.art)
    };
    // Everything else in the document (artboards, symbol settings, editing modes) as it was: the
    // symbols' art is compared on its own, as one copy when no edit changed it.
    let rest = |d: &Document| {
        let mut d = d.clone();
        d.layers.clear();
        d.symbols.clear();
        d
    };
    if then.symbols.len() != now.symbols.len()
        || !then.symbols.iter().zip(&now.symbols).all(|(a, b)| same_symbol(a, b))
        || rest(then) != rest(now)
        || !changed_only(&then.layers, &now.layers, key, &mut found)
    {
        return false;
    }
    found.is_none_or(|(a, b)| same_key(a, b, &now.symbol_boxes()))
}

/// Do `then` and `now` hold the same objects, apart from `key` and the layers and groups on the way
/// to it? `found` takes the two versions of `key` when it changed.
fn changed_only<'a>(then: &'a [Arc<Node>], now: &'a [Arc<Node>], key: NodeId, found: &mut Option<(&'a Node, &'a Node)>) -> bool {
    if then.len() != now.len() {
        return false;
    }
    then.iter().zip(now).all(|(a, b)| {
        if Arc::ptr_eq(a, b) {
            return true;
        }
        if a.id != b.id {
            return false;
        }
        if a.id == key {
            return found.replace((a, b)).is_none();
        }
        match (holder_children(a), holder_children(b)) {
            (Some(x), Some(y)) => same_holder(a, b) && changed_only(x, y, key, found),
            _ => false,
        }
    })
}

/// The objects in a layer or a group.
fn holder_children(n: &Node) -> Option<&[Arc<Node>]> {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => Some(children),
        _ => None,
    }
}

/// Are two versions of a layer or a group the same apart from the objects in them?
fn same_holder(a: &Node, b: &Node) -> bool {
    let Node { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras } = a;
    let kinds = match (kind, &b.kind) {
        (
            NodeKind::Layer { color, template, printable, children: _, clip, preview, dim_images, dim_all_art },
            NodeKind::Layer { color: c, template: t, printable: p, children: _, clip: cl, preview: pv, dim_images: di, dim_all_art: da },
        ) => color == c && template == t && printable == p && clip == cl && preview == pv && dim_images == di && dim_all_art == da,
        (NodeKind::Group { children: _, clip }, NodeKind::Group { children: _, clip: c }) => clip == c,
        _ => false,
    };
    kinds
        && *id == b.id
        && *name == b.name
        && *visible == b.visible
        && *locked == b.locked
        && *opacity == b.opacity
        && *blend == b.blend
        && *isolate == b.isolate
        && *knockout == b.knockout
        && *knockout_shape == b.knockout_shape
        && *appearance == b.appearance
        && *bbox_angle == b.bbox_angle
        && *extras == b.extras
}

/// How far apart two versions of the selected object's form may lie, in its unit box, and how much
/// their sizes may differ (relative), for [`similar`] to keep the objects found like the first: a
/// millionth of [`SAME`]. A move leaves the form the same but for rounding (the form is placed in
/// its unit box by a transform that includes the move), well within this.
const KEPT: f64 = 1e-12;

/// Are two versions of the selected object compared with the other objects in the same way by
/// [`matches`]: the same form in a box of the same size and the same geometric size (a perspective
/// projection changes that alone), within [`KEPT`], and the same fill and stroke in each object in
/// them?
fn same_key(a: &Node, b: &Node, symbols: &vectorcraft_doc::SymbolBoxes<'_>) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= KEPT * x.abs().max(y.abs()).max(1.0);
    fn same_look(a: &Node, b: &Node) -> bool {
        fill_of(a) == fill_of(b)
            && stroke_of(a) == stroke_of(b)
            && match (a.children(), b.children()) {
                (Some(x), Some(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_look(p, q)),
                (x, y) => x.is_none() && y.is_none(),
            }
    }
    if !(supported(a) && supported(b)) {
        return false;
    }
    let (Some(f), Some(g)) = (Form::of(a), Form::of(b)) else { return false };
    let (fl, gl) = (f.frame.as_coeffs(), g.frame.as_coeffs());
    let sizes = match (a.geometric_bounds_with(symbols), b.geometric_bounds_with(symbols)) {
        (Some(x), Some(y)) => near(x.width(), y.width()) && near(x.height(), y.height()),
        (x, y) => x.is_none() && y.is_none(),
    };
    f.tag == g.tag
        && f.symbols == g.symbols
        && f.points.len() == g.points.len()
        && f.points.iter().zip(&g.points).all(|(p, q)| p.distance(*q) <= KEPT)
        && fl[..4].iter().zip(&gl[..4]).all(|(x, y)| near(*x, *y))
        && sizes
        && same_look(a, b)
}

/// The outlines of `members` that are not selected, hold no selected object and sit inside no
/// selected object, in their layer's color.
fn outlines(st: &crate::DocState, members: &[(NodeId, Affine)]) -> Outlines {
    let symbols = st.doc.symbol_boxes();
    let mut cache = st.global_edit_forms.0.borrow_mut();
    let mut pass = cache.outlines.pass();
    let out = members
        .iter()
        .filter_map(|(id, _)| {
            // One look-up of the object's place, then down through its layers and groups: none of
            // them may be selected, and the innermost layer gives the color.
            let (mut nodes, mut found, mut layer) = (&st.doc.layers, None, None);
            for i in st.doc.index_path(*id)? {
                let c: &Node = nodes.get(i)?;
                if st.selection.objects.contains(&c.id) {
                    return None;
                }
                if c.is_layer() {
                    layer = Some(c);
                }
                if let Some(ch) = c.children() {
                    nodes = ch;
                }
                found = Some(c);
            }
            let n = found.filter(|n| n.id == *id && !holds(n, &st.selection.objects))?;
            let color = match layer.map(|l| &l.kind) {
                Some(NodeKind::Layer { color, .. }) => color.rgb(),
                _ => vectorcraft_doc::LAYER_COLORS[0].1,
            };
            let path = match pass.get(n, || {
                #[cfg(test)]
                OUTLINES_MADE.with(|c| c.set(c.get() + 1));
                n.stroke_path()
            }) {
                Some(p) => p.clone(),
                None => n.geometric_bounds_with(&symbols)?.to_path(0.1),
            };
            Some((path, color))
        })
        .collect();
    cache.outlines.end(pass, &st.doc);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Anchor, SubPath};
    use std::sync::Arc;
    use vectorcraft_doc::OpacityMask;

    #[test]
    fn renumbering_global_edit_copies_keeps_blend_matches() {
        use crate::tests::blendfidelity::{blend_middle, stretched_blend};

        let mut doc = Document::new(100.0, 100.0);
        let blend = stretched_blend(&mut doc);
        let expected = blend_middle(&blend);
        let mut children = [Arc::new(blend)];
        renumber(&mut children, &[], &mut doc);
        assert_eq!(blend_middle(&children[0]), expected);
    }

    #[test]
    fn global_edit_width_points_take_the_models_size_source() {
        let mut before = StrokeLayer::new(crate::Paint::solid(crate::Color::BLACK), 1.0);
        before.brush = Some("Band".into());
        let width = |left| vectorcraft_doc::WidthProfile { points: vec![(0.0, left, 1.0), (1.0, 1.0, 1.0)] };
        before.set_width_profile(Some(width(1.5)));
        let mut after = before.clone();
        after.set_width_profile(Some(width(2.0)));
        let mut peer = before.clone();
        peer.brush_uses_width_profile = false;
        give_stroke(&before, &after, &after, &mut peer);
        assert_eq!(peer.profile, after.profile);
        assert!(peer.brush_uses_width_profile, "a peer following the points uses them");
    }

    /// Global Edit's support as it was decided by building the form.
    fn by_form(n: &Node) -> bool {
        n.extras().mask.is_none() && Form::of(n).is_some()
    }

    /// A small seeded generator (xorshift64*), so that a failure repeats.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        /// A spread for the points of one object: none, below and around the smallest size a form
        /// takes, ordinary, or past every bound.
        fn spread(&mut self) -> f64 {
            [0.0, 1e-10, 5e-10, 1e-9, 2e-9, 1.0, 1.0, 100.0, 100.0, 100.0, f64::INFINITY, f64::NAN][self.below(12) as usize]
        }
        fn point(&mut self, base: Point, spread: f64) -> Point {
            let mut c = |b: f64| match self.below(400) {
                0 => f64::NAN,
                1 => f64::INFINITY,
                2 => f64::NEG_INFINITY,
                _ => b + (self.unit() - 0.5) * spread,
            };
            Point::new(c(base.x), c(base.y))
        }
    }

    fn path_data(r: &mut Rng) -> PathData {
        let (base, spread) = (Point::new(r.unit() * 200.0, r.unit() * 200.0), r.spread());
        let subpaths = (0..r.below(3))
            .map(|_| {
                let anchors = (0..r.below(4))
                    .map(|_| Anchor { p: r.point(base, spread), h_in: r.point(base, spread), h_out: r.point(base, spread), ..Anchor::corner(base) })
                    .collect();
                SubPath::new(anchors, r.below(2) == 0)
            })
            .collect();
        PathData::new(subpaths)
    }

    /// A random object: paths (clipping paths and guides too), compound paths, symbol instances,
    /// groups (clip groups, live art, members with an opacity mask), type, blends and intertwined
    /// objects, any of them with an opacity mask.
    fn object(r: &mut Rng, d: &mut Document, text: &Node, depth: usize) -> Node {
        let leaf = depth >= 3;
        let mut n = match r.below(if leaf { 4 } else { 8 }) {
            0 | 1 => {
                let mut n = Node::path(d.alloc_id(), path_data(r), Appearance::default());
                if let NodeKind::Path { clipping, guide, .. } = &mut n.kind {
                    *clipping = r.below(6) == 0;
                    *guide = r.below(8) == 0;
                }
                n
            }
            2 => {
                let xf = match r.below(4) {
                    0 => Affine::scale(0.0),
                    1 => Affine::scale(1e-10),
                    _ => Affine::translate((r.unit() * 100.0, r.unit() * 100.0)) * Affine::scale(r.spread()),
                };
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf })
            }
            3 => {
                let mut t = text.clone();
                t.id = d.alloc_id();
                t
            }
            4 => {
                let children = (0..r.below(4))
                    .map(|_| match r.below(5) {
                        0 => Arc::new(object(r, d, text, depth + 1)),
                        _ => Arc::new(Node::path(d.alloc_id(), path_data(r), Appearance::default())),
                    })
                    .collect();
                Node::new(d.alloc_id(), NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero })
            }
            5 => {
                let children = (0..r.below(3)).map(|_| Arc::new(object(r, d, text, depth + 1))).collect();
                Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() })
            }
            _ => {
                let children = (0..r.below(4)).map(|_| Arc::new(object(r, d, text, depth + 1))).collect();
                let mut g = Node::new(d.alloc_id(), NodeKind::Group { children, clip: r.below(3) == 0 });
                if r.below(8) == 0 {
                    g.extras_mut().trace = Some(Box::new(Value::Null));
                }
                g
            }
        };
        if r.below(10) == 0 {
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::path(d.alloc_id(), path_data(r), Appearance::default()), true)));
        }
        n
    }

    /// `n` and every object in it.
    fn every(n: &Node) -> Vec<Node> {
        let mut out = vec![];
        n.walk(&mut |c| out.push(c.clone()));
        out
    }

    #[test]
    fn support_is_decided_as_building_the_form_decides() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let t = NodeId(s.execute("text.create", &json!({"x": 50, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
        let text = s.doc().unwrap().doc.node(t).unwrap().clone();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (mut checked, mut taken, mut asked) = (0, 0, 0);
        for seed in 1..=400u64 {
            let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let n = object(&mut r, Arc::make_mut(&mut s.doc_mut().unwrap().doc), &text, 0);
            for c in every(&n) {
                assert_eq!(supported(&c), by_form(&c), "seed {seed}: {c:?}");
                checked += 1;
                taken += usize::from(by_form(&c));
            }
            // The enabled check of Start Global Edit on it, and Start Global Edit itself.
            let id = Arc::make_mut(&mut s.doc_mut().unwrap().doc).insert(Some(layer), usize::MAX, n.clone()).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            if s.doc().unwrap().selection.objects != [id] {
                continue;
            }
            asked += 1;
            assert_eq!(can_toggle(&s).is_ok(), by_form(&n), "seed {seed}");
            match s.execute(C, &json!({})) {
                Ok(_) => {
                    assert!(by_form(&n), "seed {seed}");
                    s.execute(C, &json!({})).unwrap();
                }
                Err(e) => assert_eq!(e.to_string().contains(UNSUPPORTED), !by_form(&n), "seed {seed}: {e}"),
            }
        }
        // Both answers came up often, and most objects could be selected alone.
        assert!(taken > 100 && checked - taken > 100 && asked > 200, "{taken} of {checked}, {asked} selected");
    }

    #[test]
    fn a_form_is_laid_on_a_turned_copy_and_on_no_reflected_or_unmeasurable_one() {
        let mut d = Document::new(800.0, 600.0);
        let mut path = |points: &[(f64, f64)]| {
            let anchors = points.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect();
            Node::path(d.alloc_id(), PathData::new(vec![SubPath::new(anchors, true)]), Appearance::default())
        };
        let form = Form::of(&path(&[(0.0, 0.0), (30.0, 0.0), (30.0, 70.0)])).unwrap();
        let mut onto = |points: &[(f64, f64)]| Form::of(&path(points)).and_then(|f| form.onto(&f));
        let near = |xf: Affine, want: [f64; 6]| xf.as_coeffs().iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9);
        // The same way at twice the size: a move and a scale, no turn.
        let (xf, turned) = onto(&[(100.0, 0.0), (160.0, 0.0), (160.0, 140.0)]).unwrap();
        assert!(!turned && near(xf, [2.0, 0.0, 0.0, 2.0, 100.0, 0.0]), "{xf:?}");
        // A quarter turn, (x, y) → (−y, x), moved by (100, 0); and a turn by 30° at half the size.
        let (xf, turned) = onto(&[(100.0, 0.0), (100.0, 30.0), (30.0, 30.0)]).unwrap();
        assert!(turned && near(xf, [0.0, 1.0, -1.0, 0.0, 100.0, 0.0]), "{xf:?}");
        let by = Affine::rotate(30f64.to_radians()) * Affine::scale(0.5);
        let at = |x: f64, y: f64| {
            let p = by * Point::new(x, y);
            (p.x, p.y)
        };
        let (xf, turned) = onto(&[at(0.0, 0.0), at(30.0, 0.0), at(30.0, 70.0)]).unwrap();
        assert!(turned && near(xf, by.as_coeffs()), "{xf:?}");
        // A reflected copy, a copy with an anchor a thousandth of its size away, and points that
        // are not numbers or not finite.
        assert!(onto(&[(0.0, 0.0), (-30.0, 0.0), (-30.0, 70.0)]).is_none());
        assert!(onto(&[at(0.0, 0.0), at(30.0, 0.0), at(30.0, 70.07)]).is_none());
        assert!(onto(&[(f64::NAN, 0.0), (30.0, 0.0), (30.0, 70.0)]).is_none());
        assert!(onto(&[(0.0, 0.0), (f64::INFINITY, 0.0), (30.0, 70.0)]).is_none());
        assert!(onto(&[(0.0, 0.0), (30.0, 0.0)]).is_none(), "another count of anchors");
    }

    #[test]
    fn support_of_empty_degenerate_and_deep_objects_is_decided_as_building_the_form_decides() {
        let mut d = Document::new(800.0, 600.0);
        let corner = |x: f64, y: f64| Anchor::corner(Point::new(x, y));
        let path = |d: &mut Document, subpaths: Vec<SubPath>| Node::path(d.alloc_id(), PathData::new(subpaths), Appearance::default());
        let mut cases = vec![
            path(&mut d, vec![]),
            path(&mut d, vec![SubPath::new(vec![], true)]),
            path(&mut d, vec![SubPath::new(vec![corner(5.0, 5.0)], false)]),
            path(&mut d, vec![SubPath::new(vec![corner(0.0, 0.0), corner(0.0, 1e-9)], false)]),
            path(&mut d, vec![SubPath::new(vec![corner(0.0, 0.0), corner(0.0, 2e-9)], false)]),
            path(&mut d, vec![SubPath::new(vec![corner(0.0, 0.0), corner(f64::INFINITY, 0.0)], false)]),
            path(&mut d, vec![SubPath::new(vec![corner(f64::NAN, 0.0), corner(10.0, 0.0), corner(0.0, 0.0)], false)]),
            path(&mut d, vec![SubPath::new(vec![corner(f64::NAN, f64::NAN)], false)]),
            Node::new(d.alloc_id(), NodeKind::Compound { children: vec![], rule: Default::default() }),
            Node::group(d.alloc_id(), vec![]),
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::scale(0.0) }),
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY }),
        ];
        // A group as deep as the walk goes, and one level deeper.
        let mut deep = path(&mut d, vec![SubPath::new(vec![corner(0.0, 0.0), corner(10.0, 10.0)], false)]);
        for _ in 0..=vectorcraft_doc::MAX_DEPTH {
            deep = Node::group(d.alloc_id(), vec![Arc::new(deep)]);
            cases.push(deep.clone());
        }
        let expected = [false, false, false, false, true, false, true, false, false, false, false, true];
        for (i, n) in cases.iter().enumerate() {
            assert_eq!(supported(n), by_form(n), "case {i}: {n:?}");
            if let Some(e) = expected.get(i) {
                assert_eq!(supported(n), *e, "case {i}");
            }
        }
        assert!(supported(&cases[cases.len() - 2]) && !supported(&cases[cases.len() - 1]));
    }
}
