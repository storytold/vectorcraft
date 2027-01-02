//! The mapped art of a surface that goes over all of its faces at once, and the order its faces are
//! drawn in around the art on them.
//!
//! An opaque piece of the art is drawn on each face right after it. Each piece from the first one on
//! that is not opaque goes on a [`Layer`]. The layer is a group over the faces. Its parts are opaque and
//! each reaches over the faces beside its own, and the group takes the opacity, the blending mode and
//! the transparent gradient stops of the piece. A layer shows no art on a face where a later face covers
//! it ([`drawn_over`]), and a material's highlight lies over the layers.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use craft_geom::{Affine, FillRule, PathData, Point, Rect};
use vectorcraft_doc::color::{BlendMode, Color, GradientMethod, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_three_d::{Highlight, spend_geometry_work};

use super::super::{MAX_LOCAL_CHECKS, OVERLAP_WORK, clip_convex, convex};
use super::{Unrolled, lap, takes_lap};

/// The most layers the art on one surface goes on.
const MAX_LAYERS: usize = 256;

/// The most faces that the layers of one surface lie on together, each face counted for each layer.
const MAX_LAYER_FACES: usize = 1 << 19;

/// The most pieces of a layer that the next piece is compared with.
const MAX_SIDE_BY_SIDE: usize = 256;

/// How far the straight pieces of an [`Outline`] may stray from its curves, in points.
const OUTLINE_TOLERANCE: f64 = 0.002;

/// The width, in points, of the strip that two faces side by side may share along an edge.
const HAIRLINE: f64 = 0.01;

/// The width, in points, of the stroke in its own paint under each part of a layer whose parts have a
/// coverage ([`under_parts`]).
const RIM: f64 = 4.0;

/// Does a surface painted with `paint` take its mapped art on layers? One in a pattern, or in a
/// gradient with a stop or a point that is not opaque, does not: what its faces cover shows through them.
pub(crate) fn takes_layers(paint: &Paint) -> bool {
    match paint {
        Paint::Pattern { .. } => false,
        Paint::Gradient(_) => crate::lighting::opaque_paint(paint).1.is_none(),
        _ => true,
    }
}

/// How a layer lies over the faces.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    opacity: f32,
    blend: BlendMode,
    /// Whether each of its parts has a coverage of its own.
    fades: bool,
}

impl Look {
    /// Does the layer show its parts as they are?
    fn is_plain(self) -> bool {
        self.opacity >= 1.0 && self.blend == BlendMode::Normal && !self.fades
    }
}

/// Where the parts of one piece go.
struct Place {
    /// The layer they go on, or `None` right after their faces.
    layer: Option<usize>,
    /// Whether they reach past the edges of their faces.
    laps: bool,
    /// The opacities of the piece's gradient as [`shades`], when one of its stops or points is not opaque.
    coverage: Option<Paint>,
    /// Whether the first drawable part has paid for the shared backing.
    backing_reserved: Cell<bool>,
}

/// Where each piece of the art on a surface goes.
pub(super) struct Plan {
    places: Vec<Place>,
    looks: Vec<Look>,
}

impl Plan {
    /// The plan for `pieces`, the art on a surface with `faces` faces in drawing order, with the patterns
    /// of `doc`. The pieces that go on a layer are made opaque. `None`, and no piece changed, when every
    /// piece is opaque, when its layers and the `below` layers that those faces have already are past
    /// [`MAX_LAYERS`] or [`MAX_LAYER_FACES`], and when a pattern would go on a layer of a surface whose
    /// faces cover one another, as `overlapping` tells.
    pub(super) fn of(
        pieces: &mut [Unrolled],
        (faces, below): (usize, usize),
        doc: Option<&Document>,
        overlapping: &dyn Fn() -> bool,
    ) -> Option<Self> {
        if pieces.iter().all(takes_lap) {
            return None;
        }
        let plan = Self::laid_out(pieces, MAX_LAYERS.min(MAX_LAYER_FACES / faces.max(1)).saturating_sub(below), doc)?;
        let on_layer = |(piece, place): (&Unrolled, &Place)| place.layer.is_some() && matches!(piece.paint, Paint::Pattern { .. });
        if pieces.iter().zip(&plan.places).any(on_layer) && overlapping() {
            return None;
        }
        for (piece, place) in pieces.iter_mut().zip(&plan.places) {
            if place.layer.is_some() {
                piece.opacity = 1.0;
                piece.blend = BlendMode::Normal;
            }
            if place.coverage.is_some() {
                piece.paint = crate::lighting::opaque_paint(&piece.paint).0;
            }
        }
        Some(plan)
    }

    /// Where each of `pieces` goes, on up to `most` layers. `None` past those.
    fn laid_out(pieces: &[Unrolled], most: usize, doc: Option<&Document>) -> Option<Self> {
        let mut tiles: HashMap<&str, bool> = HashMap::new();
        let mut plan = Self { places: Vec::with_capacity(pieces.len()), looks: vec![] };
        let mut top = Top::default();
        for piece in pieces {
            let laps = match &piece.paint {
                Paint::Pattern { pattern, .. } => *tiles.entry(pattern).or_insert_with(|| has_opaque_tile(doc, pattern)),
                _ => true,
            };
            let coverage = crate::lighting::opaque_paint(&piece.paint).1.map(shades);
            let look = Look { opacity: piece.opacity.min(1.0), blend: piece.blend, fades: coverage.is_some() };
            if plan.looks.is_empty() && look.is_plain() && laps {
                plan.places.push(Place { layer: None, laps, coverage, backing_reserved: Cell::default() });
                continue;
            }
            if plan.looks.last() != Some(&look) || !top.takes(piece.bounds, laps, look) {
                plan.looks.push(look);
                top = Top::default();
            }
            if plan.looks.len() > most {
                return None;
            }
            top.add(piece.bounds, laps);
            plan.places.push(Place { layer: Some(plan.looks.len() - 1), laps, coverage, backing_reserved: Cell::default() });
        }
        Some(plan)
    }

    /// The layer that piece `k` goes on, or `None` for one drawn right after each face.
    pub(super) fn layer(&self, k: usize) -> Option<usize> {
        self.places.get(k).and_then(|place| place.layer)
    }

    /// Do the parts of piece `k` reach past the edges of their faces?
    pub(super) fn laps(&self, k: usize) -> bool {
        self.places.get(k).is_some_and(|place| place.laps)
    }

    /// The paint of the coverage of piece `k`, when it has one.
    pub(super) fn coverage(&self, k: usize) -> Option<&Paint> {
        self.places.get(k).and_then(|place| place.coverage.as_ref())
    }

    /// Reserve the rectangle under fading piece `k` when its first drawable part is found.
    pub(super) fn reserve_backing(&self, k: usize, paint: &Paint, copies: &mut usize) -> bool {
        self.places.get(k).is_none_or(|place| {
            place.coverage.is_none() || place.backing_reserved.replace(true) || crate::revolve::paint_copies_add(copies, 1, paint)
        })
    }

    /// The layers, without their parts.
    pub(super) fn layers(&self) -> impl Iterator<Item = Layer> + '_ {
        self.looks.iter().map(|look| Layer { look: *look, parts: vec![] })
    }
}

/// The pieces on the top layer of a [`Plan`] while it is made.
#[derive(Default)]
struct Top {
    bounds: Vec<Rect>,
    /// Whether the parts of one of them end at the edges of their faces.
    cut: bool,
}

impl Top {
    /// Can a piece within `bounds` whose layer has the look `look` too go on this layer? Pieces that
    /// reach past the edges go over one another on a plain layer. On any other one they lie apart.
    fn takes(&self, bounds: Rect, laps: bool, look: Look) -> bool {
        let over = look.is_plain() && laps && !self.cut;
        over || (self.bounds.len() < MAX_SIDE_BY_SIDE && !self.bounds.iter().any(|b| b.overlaps(bounds)))
    }

    fn add(&mut self, bounds: Rect, laps: bool) {
        self.bounds.push(bounds);
        self.cut |= !laps;
    }
}

/// Is all the art in the tile of pattern `name` of `doc` opaque? Only paths and groups of them are
/// looked at: a tile with other art, such as an image, counts as one with transparent art, and so does a
/// pattern that `doc` does not have.
fn has_opaque_tile(doc: Option<&Document>, name: &str) -> bool {
    let Some(pattern) = doc.and_then(|doc| doc.pattern(name)) else { return false };
    let mut plain = !vectorcraft_doc::blend::steps_knockout_shows(&pattern.art);
    let opaque = |item: &AppearanceItem| crate::lighting::opaque_paint(item.paint()).1.is_none();
    for node in &pattern.art {
        node.walk(&mut |n| {
            plain &= matches!(n.kind, NodeKind::Group { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. });
            plain &= n.appearance.items.iter().all(opaque);
        });
    }
    plain
}

/// A part of a piece on a layer.
pub(crate) struct Part {
    /// The index of the face it lies on.
    pub(super) face: usize,
    /// The index of the piece it is a part of.
    pub(super) piece: usize,
    pub(super) node: Arc<Node>,
    /// The coverage of the part: its paint's opacities as shades from black to white.
    pub(super) coverage: Option<Arc<Node>>,
}

/// One or more pieces of mapped art that lie over the faces of a surface as one group.
pub(crate) struct Layer {
    look: Look,
    parts: Vec<Part>,
}

/// The mapped art on the faces of a surface.
#[derive(Default)]
pub(crate) struct SurfaceArt {
    /// For each face, the nodes to draw right after it.
    pub(crate) parts: Vec<Vec<Arc<Node>>>,
    /// The art over all the faces, from the bottom up. Where there is any, the highlights of the
    /// surface's material go over it ([`SurfaceArt::lifts`]).
    layers: Vec<Layer>,
}

impl SurfaceArt {
    /// No art yet on `faces` faces.
    pub(crate) fn on(faces: usize) -> Self {
        Self { parts: vec![vec![]; faces], layers: vec![] }
    }

    /// The number of layers.
    pub(crate) fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Adds the layers of `plan` over those that are there, and returns how many were there.
    pub(super) fn add_layers(&mut self, plan: Option<&Plan>) -> usize {
        let before = self.layer_count();
        self.layers.extend(plan.into_iter().flat_map(Plan::layers));
        before
    }

    /// Draws `parts` on layer `layer`, or right after their faces.
    pub(super) fn draw(&mut self, layer: Option<usize>, parts: impl Iterator<Item = Part>) {
        if let Some(layer) = layer.and_then(|k| self.layers.get_mut(k)) {
            layer.parts.extend(parts);
            return;
        }
        for part in parts {
            if let Some(on) = self.parts.get_mut(part.face) {
                on.push(part.node);
            }
        }
    }

    /// Puts the art `over` of other pieces over this art, face by face and layer by layer.
    pub(crate) fn add(&mut self, over: Self) {
        for (slot, extra) in self.parts.iter_mut().zip(over.parts) {
            slot.extend(extra);
        }
        self.layers.extend(over.layers);
    }

    /// This art, or none at all when none of it falls on a face.
    pub(crate) fn drawn(self) -> Self {
        let shows = self.parts.iter().any(|on| !on.is_empty()) || self.layers.iter().any(|layer| !layer.parts.is_empty());
        if shows { self } else { Self::default() }
    }

    /// Is there no art on any face?
    pub(crate) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Do the highlights of the surface's material go over the layers, and not on the faces?
    pub(crate) fn lifts(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Takes the layers, for the surface whose faces have the outlines `faces`.
    pub(crate) fn over(&mut self, faces: Vec<Outline>) -> Over {
        let carries = self.parts.iter().map(|on| !on.is_empty()).chain(std::iter::repeat(false)).take(faces.len()).collect();
        Over { faces, carries, layers: std::mem::take(&mut self.layers) }
    }
}

/// The drawn shape of a face.
#[derive(Default)]
pub(crate) struct Outline {
    path: PathData,
    /// The width of the stroke the face is drawn with over its seams.
    seam: f64,
    /// The contours of the path in straight pieces. None for a face that is left out of the art.
    contours: Vec<Vec<Point>>,
    bounds: Rect,
    /// The highlight of the material on the face, when it goes over the layers.
    highlight: Option<Highlight>,
}

impl Outline {
    /// The outline `path` of a face drawn with a stroke `seam` wide over its seams.
    pub(crate) fn new(path: PathData, seam: f64) -> Self {
        let mut contours: Vec<Vec<Point>> = vec![];
        craft_geom::kurbo::flatten(path.to_bezpath().iter(), OUTLINE_TOLERANCE, |el| {
            if let PathEl::MoveTo(p) = el {
                contours.push(vec![p]);
            } else if let (PathEl::LineTo(p), Some(contour)) = (el, contours.last_mut()) {
                contour.push(p);
            }
        });
        let points = contours.iter().flatten().filter(|p| p.is_finite());
        let bounds = points.map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        Self { path, seam, contours, bounds, highlight: None }
    }

    /// The face with the material's highlight `highlight`, which goes over the layers.
    pub(crate) fn lit(self, highlight: Option<Highlight>) -> Self {
        Self { highlight, ..self }
    }

    fn points(&self) -> usize {
        self.contours.iter().map(Vec::len).sum()
    }

    /// Does this face, drawn after `under`, cover some of it, and not only a hairline along an edge that
    /// both share? Yes where their boxes overlap and neither is a convex polygon.
    fn covers(&self, under: &Outline) -> bool {
        let convex_one = |cut: &'_ [Vec<Point>], by: &'_ [Vec<Point>]| {
            let [window] = by else { return None };
            let turn = convex(window)?;
            let shared: Vec<Vec<Point>> = cut.iter().map(|contour| clip_convex(contour, window, turn)).collect();
            let bounds = shared.iter().flatten().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
            Some((shared.iter().map(|contour| lap::turn(contour)).sum::<f64>(), bounds.width().max(bounds.height())))
        };
        let shared = convex_one(&self.contours, &under.contours).or_else(|| convex_one(&under.contours, &self.contours));
        // Twice the area in common, against that of a hairline as long as the area.
        shared.is_none_or(|(area, length)| area.abs() > 2.0 * HAIRLINE * length)
    }

    /// The face in black, with the stroke over its seams.
    fn black(&self, id: NodeId) -> Node {
        let black = Paint::solid(Color::BLACK);
        let items = vec![AppearanceItem::Fill(FillLayer::new(black.clone())), AppearanceItem::Stroke(crate::lighting::seam_stroke(black, self.seam))];
        Node::path(id, self.path.clone(), Appearance { items, ..Default::default() })
    }
}

/// Do any of `faces`, in their drawing order, cover one another?
pub(crate) fn overlapping(faces: &[Outline]) -> bool {
    Covers::of(&faces.iter().collect::<Vec<_>>(), &vec![true; faces.len()]).covering.contains(&true)
}

/// Which faces cover the faces that carry art.
struct Covers {
    /// For each face that carries art, the first later face that covers some of it.
    first: Vec<Option<usize>>,
    /// Whether each face covers some of an earlier one that carries art.
    covering: Vec<bool>,
}

impl Covers {
    /// For `faces` in their drawing order, of which those that `carries` marks carry art. Past
    /// [`MAX_LOCAL_CHECKS`] pairs, and past the geometry work of the object, every face counts as covered
    /// by each later one.
    fn of(faces: &[&Outline], carries: &[bool]) -> Self {
        let count = faces.len();
        let mut covers = Self { first: vec![None; count], covering: vec![false; count] };
        if carries.contains(&true) && covers.compare(faces, carries).is_none() {
            covers = Self { first: (1..=count).map(|next| Some(next).filter(|next| *next < count)).collect(), covering: vec![true; count] };
        }
        covers
    }

    /// Compares each face that carries art with the later faces whose boxes overlap its own. `None` past
    /// the limits.
    fn compare(&mut self, faces: &[&Outline], carries: &[bool]) -> Option<()> {
        let bounds = |k: usize| faces.get(k).map_or(Rect::ZERO, |face| face.bounds);
        let mut sweep: Vec<usize> = (0..faces.len()).filter(|k| faces.get(*k).is_some_and(|face| !face.contours.is_empty())).collect();
        sweep.sort_by(|a, b| bounds(*a).x0.total_cmp(&bounds(*b).x0));
        // The faces whose boxes reach to the left side of the next one.
        let mut open: Vec<usize> = vec![];
        let mut pairs = 0usize;
        for at in sweep {
            open.retain(|k| bounds(*k).x1 > bounds(at).x0);
            pairs = pairs.saturating_add(open.len());
            if pairs > MAX_LOCAL_CHECKS || !spend_geometry_work(open.len()) {
                return None;
            }
            for other in &open {
                let (under, over) = (at.min(*other), at.max(*other));
                if carries.get(under) == Some(&true) && crate::revolve::overlaps(bounds(under), bounds(over)) {
                    self.take(faces, under, over)?;
                }
            }
            open.push(at);
        }
        Some(())
    }

    /// Notes whether face `over` covers some of face `under`. `None` past the geometry work.
    fn take(&mut self, faces: &[&Outline], under: usize, over: usize) -> Option<()> {
        let (Some(first), Some(covering)) = (self.first.get_mut(under), self.covering.get_mut(over)) else { return Some(()) };
        if *covering && first.is_some_and(|first| first <= over) {
            return Some(());
        }
        let (below, above) = (faces.get(under)?, faces.get(over)?);
        if !spend_geometry_work(OVERLAP_WORK.saturating_add(below.points()).saturating_add(above.points())) {
            return None;
        }
        if above.covers(below) {
            *covering = true;
            *first = Some(first.map_or(over, |first| first.min(over)));
        }
        Some(())
    }
}

/// The faces of one surface in drawing order, with the layers of art over them.
#[derive(Default)]
pub(crate) struct Over {
    faces: Vec<Outline>,
    /// Whether each face has art drawn right after it.
    carries: Vec<bool>,
    layers: Vec<Layer>,
}

impl Over {
    /// Marks face `face` as one with art drawn right after it, such as the graphic on a cap.
    pub(crate) fn carry(&mut self, face: usize) {
        if let Some(carries) = self.carries.get_mut(face) {
            *carries = true;
        }
    }

    /// Does one of the faces have art drawn right after it?
    pub(crate) fn carries_art(&self) -> bool {
        self.carries.contains(&true)
    }

    /// The whole `surface`, a group of its faces, with its art. The faces go in the order of
    /// [`around_art`] and through `seal`, and the layers go over them, inside the opacity, the blending
    /// mode and the opacity mask of the surface.
    pub(crate) fn whole(&self, id: NodeId, mut surface: Node, seal: impl FnOnce(Node) -> Node) -> Node {
        let faces = std::slice::from_ref(self);
        let order = around_art(faces, &(0..self.faces.len()).map(|face| (0, face)).collect::<Vec<_>>());
        if let NodeKind::Group { children, clip: false } = &mut surface.kind
            && children.len() == order.len()
        {
            *children = order.iter().filter_map(|face| children.get(*face).cloned()).collect();
        }
        let mut surface = seal(surface);
        let over = drawn_over(id, faces, &order.into_iter().map(|face| (0, face)).collect::<Vec<_>>());
        if over.is_empty() {
            return surface;
        }
        if let NodeKind::Group { children, clip: false } = &mut surface.kind {
            children.extend(over);
            return surface;
        }
        let (opacity, blend) = (std::mem::replace(&mut surface.opacity, 1.0), std::mem::take(&mut surface.blend));
        let mask = if surface.extras().mask.is_some() { surface.extras_mut().mask.take() } else { None };
        let mut group = Node::group(id, std::iter::once(Arc::new(surface)).chain(over).collect());
        group.opacity = opacity;
        group.blend = blend;
        if mask.is_some() {
            group.extras_mut().mask = mask;
        }
        group
    }
}

/// The faces of `surfaces` that `order` lists, each entry the index of a surface and that of a face of it.
fn listed<'s>(surfaces: &'s [Over], order: &[(usize, usize)], none: &'s Outline) -> Vec<&'s Outline> {
    order.iter().map(|(surface, face)| surfaces.get(*surface).and_then(|s| s.faces.get(*face)).unwrap_or(none)).collect()
}

/// An order of the places in `order`, the drawing order of the faces of `surfaces` ([`drawn_over`]),
/// that draws each face with art right after it as late as the faces that cover it let it be. The strokes
/// over the seams of the faces beside it then lie below its art. The faces without art keep their order.
pub(crate) fn around_art(surfaces: &[Over], order: &[(usize, usize)]) -> Vec<usize> {
    let carries: Vec<bool> = order.iter().map(|(surface, face)| surfaces.get(*surface).and_then(|s| s.carries.get(*face)) == Some(&true)).collect();
    let mut places: Vec<usize> = (0..order.len()).collect();
    if !carries.contains(&true) {
        return places;
    }
    let none = Outline::default();
    let covers = Covers::of(&listed(surfaces, order, &none), &carries);
    places.sort_by_key(|at| {
        let carries = carries.get(*at) == Some(&true);
        let before = if carries { covers.first.get(*at).copied().flatten().unwrap_or(order.len()) } else { *at };
        (before, !carries, *at)
    });
    places
}

/// The layers of `surfaces`, and the material highlights over them, as the nodes to draw over all the
/// faces of those surfaces. `order` is the order those faces are drawn in: the index of a surface and that
/// of a face of it. On a face, a layer shows nothing where a later face covers it. None without layers.
pub(crate) fn drawn_over(id: NodeId, surfaces: &[Over], order: &[(usize, usize)]) -> Vec<Arc<Node>> {
    if surfaces.iter().all(|surface| surface.layers.is_empty()) {
        return vec![];
    }
    let none = Outline::default();
    let faces = listed(surfaces, order, &none);
    let places: HashMap<(usize, usize), usize> = order.iter().enumerate().map(|(at, face)| (*face, at)).collect();
    // The parts of each layer by the place of their faces in the order.
    let mut layers: Vec<(Look, Vec<(usize, &Part)>)> = vec![];
    for (surface, over) in surfaces.iter().enumerate() {
        for layer in &over.layers {
            let mut parts: Vec<(usize, &Part)> =
                layer.parts.iter().filter_map(|part| places.get(&(surface, part.face)).map(|at| (*at, part))).collect();
            parts.sort_by_key(|(at, _)| *at);
            layers.push((layer.look, parts));
        }
    }
    let mut carries = vec![false; faces.len()];
    for (at, _) in layers.iter().flat_map(|(_, parts)| parts) {
        carries.get_mut(*at).into_iter().for_each(|carries| *carries = true);
    }
    let covers = Covers::of(&faces, &carries);
    let black = |(covering, face): (&bool, &&Outline)| (*covering && !face.contours.is_empty()).then(|| Arc::new(face.black(id)));
    let black: Vec<Option<Arc<Node>>> = covers.covering.iter().zip(&faces).map(black).collect();
    let mut out: Vec<Arc<Node>> = layers
        .into_iter()
        .filter(|(_, parts)| !parts.is_empty())
        .map(|(look, parts)| {
            let under = if look.fades { under_parts(id, &parts) } else { vec![] };
            let mut group = Node::group(id, under.into_iter().chain(parts.iter().map(|(_, part)| Arc::clone(&part.node))).collect());
            group.opacity = look.opacity;
            group.blend = look.blend;
            if let Some(art) = mask_art(id, look, &parts, &covers, &black) {
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(id, art), true)));
            }
            Arc::new(group)
        })
        .collect();
    out.extend(highlights(id, &faces).map(Arc::new));
    out
}

/// What lies under `parts`, those of a layer whose parts have a coverage, so that their edges are
/// antialiased in the coverage alone at every zoom: for each piece a rectangle around its parts in the
/// paint of its largest one, and over the rectangles the [`rim`] of each part. The mask of the layer hides
/// all of it past the edges of the parts.
fn under_parts(id: NodeId, parts: &[(usize, &Part)]) -> Vec<Arc<Node>> {
    // By piece: the bounds of its parts, the area of the bounds of the largest one, and its paint.
    let mut pieces: BTreeMap<usize, (Rect, f64, &Paint)> = BTreeMap::new();
    for (_, part) in parts {
        let bounds = shape(&part.node).and_then(|(path, _)| path.bounds());
        let (Some(bounds), Some(item)) = (bounds, part.node.appearance.items.first()) else { continue };
        let (around, most, paint) = pieces.entry(part.piece).or_insert((bounds, 0.0, item.paint()));
        *around = around.union(bounds);
        if bounds.area() > *most {
            (*most, *paint) = (bounds.area(), item.paint());
        }
    }
    let back = |(around, _, paint): (Rect, f64, &Paint)| {
        let past = RIM.max(around.width().max(around.height()) / 4.0);
        filled(id, craft_geom::shapes::rectangle(around.inflate(past, past)), FillRule::NonZero, paint.clone(), Affine::IDENTITY)
    };
    pieces.into_values().map(back).chain(parts.iter().filter_map(|(_, part)| rim(&part.node))).map(Arc::new).collect()
}

/// The stroke under the part `node` of a layer whose parts have a coverage, [`RIM`] wide in the paint of
/// the part. `None` for a part that is no path.
fn rim(node: &Node) -> Option<Node> {
    if !matches!(node.kind, NodeKind::Path { .. }) {
        return None;
    }
    let paint = node.appearance.items.first()?.paint().clone();
    let mut rim = node.clone();
    rim.appearance.items = vec![AppearanceItem::Stroke(crate::lighting::seam_stroke(paint, RIM))];
    Some(rim)
}

/// The art of the opacity mask of a layer with the parts `parts`, each with the place of its face, in
/// drawing order: white where a part shows, or its coverage there, and black where a face that covers
/// art lies over it. `black` holds those faces. `None` for a layer that shows its parts whole.
fn mask_art(id: NodeId, look: Look, parts: &[(usize, &Part)], covers: &Covers, black: &[Option<Arc<Node>>]) -> Option<Vec<Arc<Node>>> {
    let covered = parts.iter().any(|(at, _)| covers.first.get(*at).copied().flatten().is_some());
    if !covered && !look.fades {
        return None;
    }
    let mut art = vec![];
    if !look.fades {
        let bounds = parts.iter().filter_map(|(_, part)| shape(&part.node)?.0.bounds()).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        let whole = craft_geom::shapes::rectangle(bounds.inflate(1.0, 1.0));
        art.push(Arc::new(filled(id, whole, FillRule::NonZero, Paint::solid(Color::WHITE), Affine::IDENTITY)));
    }
    let start = parts.first().map_or(0, |(at, _)| *at);
    let mut covering = black.iter().enumerate().skip(start).filter(|_| covered).filter_map(|(at, face)| Some((at, face.as_ref()?))).peekable();
    let mut covering_any = false;
    for (at, part) in parts {
        while let Some((_, face)) = covering.next_if(|(face, _)| face <= at) {
            art.push(Arc::clone(face));
            covering_any = true;
        }
        if look.fades {
            art.extend(part.coverage.clone());
        } else if covering_any {
            let white = |(path, rule): (&PathData, FillRule)| filled(id, path.clone(), rule, Paint::solid(Color::WHITE), Affine::IDENTITY);
            art.extend(shape(&part.node).map(white).map(Arc::new));
        }
    }
    art.extend(covering.map(|(_, face)| Arc::clone(face)));
    Some(art)
}

/// The outline of the part `node` and its fill rule: its path, or for a part lit in each channel the
/// path its face's lit art is clipped to.
fn shape(node: &Node) -> Option<(&PathData, FillRule)> {
    match &node.kind {
        NodeKind::Group { children, clip: true } => shape(vectorcraft_doc::split_clipping_path(children)?.0),
        NodeKind::Path { path, rule, .. } => Some((path, *rule)),
        _ => None,
    }
}

/// `path` under `rule`, filled with `paint`, whose gradient is placed through `map`.
fn filled(id: NodeId, path: PathData, rule: FillRule, paint: Paint, map: Affine) -> Node {
    let mut appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Default::default() };
    appearance.transform_gradients(map);
    let mut node = Node::path(id, path, appearance);
    if let NodeKind::Path { rule: own, .. } = &mut node.kind {
        *own = rule;
    }
    node
}

/// The gradient `paint` with its opacities as opaque shades, from black where it is clear to white where it
/// is opaque. Parts that overlap in these shades add up to the same opacity, also along their edges.
fn shades(mut paint: Paint) -> Paint {
    let shade = |opacity: f32| Color::from_display_rgb([opacity.clamp(0.0, 1.0); 3]);
    if let Paint::Gradient(g) = &mut paint {
        g.gradient.method = GradientMethod::Classic;
        for stop in &mut g.gradient.stops {
            (stop.color, stop.opacity) = (shade(stop.opacity), 1.0);
        }
        for point in g.freeform.iter_mut().flat_map(|f| &mut f.points) {
            (point.color, point.opacity) = (shade(point.opacity), 1.0);
        }
    }
    paint
}

/// The coverage of a part with the outline `path` under `rule`: `paint`, the opacities of the part's
/// gradient ([`Plan::coverage`]), placed through `map` as the part's own gradient is.
pub(super) fn coverage(id: NodeId, paint: &Paint, (path, rule): (PathData, FillRule), map: Affine) -> Node {
    filled(id, path, rule, paint.clone(), map)
}

/// The material highlights of `faces`, in their drawing order, as one group over the layers: each face in
/// black, which changes nothing below it, with its highlight over it. `None` without highlights.
fn highlights(id: NodeId, faces: &[&Outline]) -> Option<Node> {
    let over: Vec<Option<Node>> = faces.iter().map(|face| crate::lighting::highlight_over(id, &face.path, face.seam, face.highlight)).collect();
    let first = over.iter().position(Option::is_some)?;
    let drawn = faces.iter().zip(over).skip(first).filter(|(face, _)| !face.contours.is_empty());
    let mut group = Node::group(id, drawn.flat_map(|(face, over)| std::iter::once(face.black(id)).chain(over)).map(Arc::new).collect());
    group.isolate = true;
    group.blend = BlendMode::Screen;
    Some(group)
}

#[cfg(test)]
#[path = "tests_layers.rs"]
mod tests;
