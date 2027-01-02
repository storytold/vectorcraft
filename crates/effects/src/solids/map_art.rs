//! Map Art: the art of a document symbol mapped onto the numbered surfaces of Extrude & Bevel
//! (Classic) and Revolve (Classic).
//!
//! The effect keeps its maps in its `mapArt` parameter, each `{surface, symbol, x, y, scaleX,
//! scaleY, rotation}`: the surface's number (from 1), the symbol's name, the offset of the art's
//! center from the center of the surface laid out flat (points, x to the right and y down as the
//! surface is seen from outside the solid), its size as a share of the symbol's own, and its turn
//! (degrees, counterclockwise). `mapShade` shades the mapped art with its surface, and
//! `mapInvisible` draws the mapped art without the solid's faces.
//!
//! The surfaces of Extrude & Bevel (Classic) are numbered through its solids in the order they are
//! built, each solid's as [`vectorcraft_three_d::extrude_surfaces`] lists them. Those of Revolve
//! (Classic) are numbered through the shapes it sweeps in order, each shape's as
//! [`vectorcraft_three_d::revolve_surfaces`] lists them: one for each part of the profile between
//! corner anchors, then the cut faces of a partial sweep. Its `mapRuns` says that its maps are placed
//! on those: maps without it are of a drawing saved when the whole side was one surface, and stay on
//! that surface ([`maps_runs`]). A map whose number is past the object's surfaces draws nothing.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect};
use serde_json::{Map, Value, json};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, Node, NodeId, NodeKind};
use vectorcraft_three_d::{Extrude, FaceMap, Facet, MapCell, MeshFace, PlanarFace, Revolve, SolidSurface, SurfaceKind, View};

use super::layers::{self, SurfaceArt};
use super::{
    MAX_ELEMENTS, MAX_SURFACE_CUTS, MAX_SURFACE_POINTS, NotMapped, SURFACE_TOLERANCE, SymbolArt, Unrolled, anchors, copies_paints, counterclockwise,
    lap, map_front, outline, planned_levels, straight_pieces, takes_lap, triangle_map,
};

/// The effect parameter that holds the maps.
pub const MAP_ART: &str = "mapArt";

/// The effect parameter of Shade Artwork.
pub const MAP_SHADE: &str = "mapShade";

/// The effect parameter of Invisible Geometry.
pub const MAP_INVISIBLE: &str = "mapInvisible";

/// The Revolve (Classic) parameter that marks its maps as placed on the parts of the profile between
/// corner anchors, and not around the whole side ([`maps_runs`]).
pub const MAP_RUNS: &str = "mapRuns";

/// The most surfaces Revolve (Classic) lists for one object. The side of an object with more is one
/// surface.
pub const MAX_RUN_SURFACES: usize = 256;

/// Why the side of an object with more than [`MAX_RUN_SURFACES`] surfaces is one surface.
pub const SIDE_STAYS_WHOLE: &str = "The object has more than 256 surfaces, so its side stays one surface";

/// The most surfaces of one 3D effect that carry a map.
pub const MAX_MAPS: usize = 64;

/// The highest surface number a map may name.
pub const MAX_MAP_SURFACE: usize = 100_000;

/// The error for maps on a 3D effect that takes none.
pub const MAP_ART_NOT_TAKEN: &str = "Map Art maps symbols onto Extrude & Bevel (Classic) and Revolve (Classic)";

/// The symbol mapped onto one numbered surface of a 3D object.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceMap {
    /// The surface's number, from 1.
    pub surface: usize,
    pub symbol: String,
    pub x: f64,
    pub y: f64,
    /// Percent of the symbol's own width.
    pub scale_x: f64,
    /// Percent of the symbol's own height.
    pub scale_y: f64,
    /// Degrees, counterclockwise.
    pub rotation: f64,
}

impl SurfaceMap {
    pub fn to_value(&self) -> Value {
        json!({
            "surface": self.surface,
            "symbol": self.symbol,
            "x": self.x,
            "y": self.y,
            "scaleX": self.scale_x,
            "scaleY": self.scale_y,
            "rotation": self.rotation,
        })
    }

    /// The map `v` describes. `surface` and `symbol` are required: the offsets and the rotation
    /// default to 0 and the scales to 100.
    pub fn from_value(v: &Value) -> Result<Self, String> {
        let Value::Object(m) = v else { return Err(format!("each of `{MAP_ART}` must be an object")) };
        if let Some(k) = m.keys().find(|k| !matches!(k.as_str(), "surface" | "symbol" | "x" | "y" | "scaleX" | "scaleY" | "rotation")) {
            return Err(format!("`{MAP_ART}` entries take surface, symbol, x, y, scaleX, scaleY and rotation, not `{k}`"));
        }
        let surface = m
            .get("surface")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_MAP_SURFACE).contains(n))
            .ok_or_else(|| format!("each of `{MAP_ART}` needs `surface`, a whole number from 1 to {MAX_MAP_SURFACE}"))?;
        let symbol = match m.get("symbol") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => return Err(format!("each of `{MAP_ART}` needs `symbol`, the name of a symbol")),
        };
        let number = |key: &str, default: f64, (lo, hi): (f64, f64)| -> Result<f64, String> {
            match m.get(key) {
                None => Ok(default),
                Some(v) => v
                    .as_f64()
                    .filter(|n| n.is_finite() && (lo..=hi).contains(n))
                    .ok_or_else(|| format!("`{MAP_ART}` {key} must be a number from {lo} to {hi}")),
            }
        };
        Ok(Self {
            surface,
            symbol,
            x: number("x", 0.0, (-super::MAX_OFFSET, super::MAX_OFFSET))?,
            y: number("y", 0.0, (-super::MAX_OFFSET, super::MAX_OFFSET))?,
            scale_x: number("scaleX", 100.0, super::SCALE_RANGE)?,
            scale_y: number("scaleY", 100.0, super::SCALE_RANGE)?,
            rotation: number("rotation", 0.0, (-360.0, 360.0))?,
        })
    }

    /// Where the symbol's art goes on the flat surface, for art whose bounds are `art` on a
    /// surface with center `center`. With `mirrored` (the back cap) x runs to the right as the
    /// surface is seen from behind the solid.
    pub fn placement(&self, art: Rect, center: Point, mirrored: bool) -> Affine {
        let place = Affine::translate((center.x + self.x, center.y + self.y))
            * Affine::rotate(-self.rotation.to_radians())
            * Affine::scale_non_uniform(self.scale_x / 100.0, self.scale_y / 100.0)
            * Affine::translate(-art.center().to_vec2());
        if mirrored {
            Affine::translate(center.to_vec2()) * Affine::scale_non_uniform(-1.0, 1.0) * Affine::translate(-center.to_vec2()) * place
        } else {
            place
        }
    }

    /// The scales (percent) at which art with bounds `art`, turned by the map's rotation, fills a
    /// surface `width` by `height` points: Scale to Fit. `None` for art or a surface with no area.
    pub fn fitting_scales(&self, art: Rect, (width, height): (f64, f64)) -> Option<(f64, f64)> {
        let (w, h) = (art.width(), art.height());
        if w <= 0.0 || h <= 0.0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        // The box of the art turned by the rotation, at its own size.
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (bw, bh) = (w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs());
        let clamp = |v: f64| v.clamp(super::SCALE_RANGE.0, super::SCALE_RANGE.1);
        if sin.abs() < 1e-9 || cos.abs() < 1e-9 {
            // Square to the surface, each side takes its own scale.
            let (sx, sy) = if cos.abs() >= 0.5 { (width / w, height / h) } else { (height / w, width / h) };
            return Some((clamp(sx * 100.0), clamp(sy * 100.0)));
        }
        let fit = (width / bw).min(height / bh);
        Some((clamp(fit * 100.0), clamp(fit * 100.0)))
    }
}

/// The 3D effects that take Map Art: Extrude & Bevel (Classic) and Revolve (Classic).
pub fn takes_map_art(id: &str) -> bool {
    id == super::super::CLASSIC_EXTRUDE || id == crate::CLASSIC_REVOLVE
}

/// The maps in parameters `p`, leaving out entries that are not valid and, of two maps of one
/// surface, the later one (a file may hold anything; commands check every entry with
/// [`validate`]).
pub fn surface_maps(p: &Value) -> Vec<SurfaceMap> {
    let Some(Value::Array(list)) = p.get(MAP_ART) else { return vec![] };
    let mut seen = HashSet::new();
    list.iter().filter_map(|v| SurfaceMap::from_value(v).ok()).filter(|m| seen.insert(m.surface)).take(MAX_MAPS).collect()
}

/// Does Revolve (Classic) with parameters `p` number its surfaces part by part of the profile? True
/// without a map, and with maps that [`MAP_RUNS`] marks as placed on them. Maps without the mark lie
/// around the whole side, as drawings made before the parts were numbered hold them.
pub fn maps_runs(p: &Value) -> bool {
    crate::util::flag(p, MAP_RUNS, false) || surface_maps(p).is_empty()
}

/// Are the maps in parameters `p` of 3D effect `id` valid? Only Extrude & Bevel (Classic) and
/// Revolve (Classic) take maps, at most [`MAX_MAPS`] of them, one for a surface.
pub fn validate(id: &str, p: &Value) -> Result<(), String> {
    let list = match p.get(MAP_ART) {
        None => return Ok(()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(format!("`{MAP_ART}` must be an array")),
    };
    if list.is_empty() {
        return Ok(());
    }
    if !takes_map_art(id) {
        return Err(MAP_ART_NOT_TAKEN.into());
    }
    if list.len() > MAX_MAPS {
        return Err(format!("`{MAP_ART}` takes at most {MAX_MAPS} maps"));
    }
    let mut seen = HashSet::new();
    for v in list {
        let m = SurfaceMap::from_value(v)?;
        if !seen.insert(m.surface) {
            return Err(format!("`{MAP_ART}` maps surface {} more than once", m.surface));
        }
    }
    Ok(())
}

/// `p` with the map of surface `surface` replaced by `map`, or removed with `None`. The maps stay
/// in the order of their surfaces. The first map of an effect that has [`MAP_RUNS`] sets it, since it
/// is placed on the surfaces the effect lists without a map ([`maps_runs`]).
pub fn with_surface_map(p: &Value, surface: usize, map: Option<&SurfaceMap>) -> Value {
    let kept = surface_maps(p);
    let first = kept.is_empty() && map.is_some();
    let mut maps: Vec<SurfaceMap> = kept.into_iter().filter(|m| m.surface != surface).collect();
    maps.extend(map.cloned());
    maps.sort_by_key(|m| m.surface);
    let mut out = p.as_object().cloned().unwrap_or_else(Map::new);
    if let Some(runs) = out.get_mut(MAP_RUNS).filter(|_| first) {
        *runs = Value::Bool(true);
    }
    out.insert(MAP_ART.into(), Value::Array(maps.iter().map(SurfaceMap::to_value).collect()));
    Value::Object(out)
}

/// One solid's place among its object's numbered surfaces: the index of its first surface, its
/// surfaces, and for a solid with planar ends how it was built.
pub(crate) struct SolidLayout {
    pub(crate) first: usize,
    pub(crate) surfaces: Vec<SolidSurface>,
    pub(crate) ends: Option<SolidEnds>,
}

/// How a solid with planar ends was built, which places the points of its ends' own planes.
pub(crate) enum SolidEnds {
    /// The caps of Extrude & Bevel: the bounds, options and view.
    Extrude(Box<(Rect, Extrude, View)>),
    /// The cut faces of Revolve's partial sweep: the bounds and options.
    Revolve(Box<(Rect, Revolve)>),
}

impl SolidEnds {
    /// The map of `end` from its own plane to the page. `None` for a cut face of Revolve turned away
    /// from the viewer: Revolve draws its faces whichever way they are turned, and that one shows its
    /// inside.
    pub(crate) fn face_map(&self, end: PlanarFace) -> Option<FaceMap> {
        match self {
            Self::Extrude(built) => {
                let (bounds, options, view) = **built;
                vectorcraft_three_d::extrude_face_map(bounds, options, view, end)
            }
            Self::Revolve(built) => {
                let (bounds, options) = **built;
                vectorcraft_three_d::revolve_face_map(bounds, options, end).filter(|map| map.visible)
            }
        }
    }

    /// `end` in the solid's mesh.
    pub(crate) fn mesh_face(&self, end: PlanarFace) -> Option<MeshFace> {
        match self {
            Self::Extrude(built) => {
                let (bounds, options, view) = **built;
                vectorcraft_three_d::extrude_mesh_face(bounds, options, view, end)
            }
            Self::Revolve(built) => {
                let (bounds, options) = **built;
                vectorcraft_three_d::revolve_mesh_face(bounds, options, end)
            }
        }
    }
}

/// The drawing work of the mapped art of one object, against the limits its maps share.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MapBudget {
    elements: usize,
    /// The points of the maps' symbols cut into straight pieces, against [`MAX_ELEMENTS`].
    input: usize,
    /// The points the maps' art draws on the faces, against [`MAX_SURFACE_POINTS`].
    points: usize,
    cuts: usize,
    clear_work: usize,
    patches: lap::PatchWork,
}

impl MapBudget {
    /// Count `points` points drawn. `None` past the limit.
    fn draw(&mut self, points: usize) -> Option<()> {
        self.points = self.points.saturating_add(points);
        (self.points <= MAX_SURFACE_POINTS).then_some(())
    }

    /// Does any of `pieces` take a patch over `strips` ([`lap::Strips::take`])? Each of them counts as one
    /// point cut, and past the limits of the patches none does.
    fn takes_patch(&mut self, strips: &lap::Strips, pieces: &[Unrolled]) -> bool {
        !self.patches.spent() && self.patches.cut(pieces.len()).is_some() && pieces.iter().any(|piece| strips.take(piece, &mut self.patches))
    }
}

struct EndArt {
    node: Arc<Node>,
    elements: usize,
    paint_bytes: usize,
}

/// The maps of one 3D effect, with the document whose symbols they place.
pub(crate) struct MapArt<'a> {
    /// Reads survive drawing budget rollbacks.
    symbols: RefCell<SymbolArt<'a>>,
    maps: Vec<SurfaceMap>,
    /// Shade Artwork: the mapped art takes the shading of its surface.
    pub(crate) shade: bool,
    /// Invisible Geometry: only the mapped art is drawn.
    pub(crate) invisible: bool,
    /// Whether the pieces from the first one on that is not opaque go on layers over the faces
    /// ([`layers::Plan`]). Off for a new map art.
    pub(crate) layered: bool,
}

/// The art of a map on one numbered surface laid out flat.
struct Flat {
    pieces: Vec<Unrolled>,
    plan: Option<layers::Plan>,
    /// How many layers of the art on other surfaces lie below the layers of `plan`.
    below: usize,
    /// The edges between the cells of the surface ([`cell_edges`]), for the parts on layers.
    edges: Option<CellEdges>,
}

/// The [`cell_edges`] of a solid's facets, with the index there of each facet that has a cell, by the
/// index of the facet.
type CellEdges = (lap::Edges, HashMap<usize, usize>);

/// The indices of the facets that carry the art of each numbered surface of `facets`, in drawing order.
fn facets_by_surface(facets: &[Facet]) -> HashMap<usize, Vec<usize>> {
    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, f) in facets.iter().enumerate().filter(|(_, f)| !f.away && f.end.is_none()) {
        if let Some(cell) = f.cell.as_deref() {
            out.entry(cell.surface).or_default().push(index);
        }
    }
    out
}

impl<'a> MapArt<'a> {
    /// The maps of 3D effect `id` with parameters `p`. `None` without a document, for an effect
    /// that takes no maps and for one that has none.
    pub(crate) fn of(doc: Option<&'a Document>, id: &str, p: &Value) -> Option<Self> {
        let maps = surface_maps(p);
        let flag = |key: &str| crate::util::flag(p, key, false);
        (takes_map_art(id) && !maps.is_empty()).then_some(Self {
            symbols: RefCell::new(SymbolArt::new(Some(doc?))),
            maps,
            shade: flag(MAP_SHADE),
            invisible: flag(MAP_INVISIBLE),
            layered: false,
        })
    }

    fn map_of(&self, index: usize) -> Option<&SurfaceMap> {
        self.maps.iter().find(|m| m.surface == index + 1)
    }

    /// The mapped art that falls on each of `facets`, one solid's facets in drawing order, for an
    /// object with id `id`: for each facet, the nodes to draw right after it, and the layers over all of
    /// them when the art is [`layered`](Self::layered). Only facets turned
    /// toward the viewer carry art. `shade` gives a color as its facet shades it, for Shade
    /// Artwork. A map whose symbol is missing or fails to read draws nothing. The maps share
    /// a work limit for reading symbols. `None` when the art is past the drawing limits the maps
    /// of one object share, or the copies of its paints take `copies` past the object's allowance:
    /// the solid then draws without mapped art.
    pub(crate) fn art_on(
        &self,
        id: NodeId,
        facets: &[Facet],
        layout: &SolidLayout,
        shade: &dyn Fn(&Facet, Color) -> Color,
        budget: &mut MapBudget,
        copies: &mut usize,
    ) -> Option<SurfaceArt> {
        // Without the facets drawn, the art on one shows through the art on a nearer one.
        let carries = |f: &&Facet| !f.away && (f.cell.is_some() || f.end.is_some());
        let layered = self.layered && !(self.invisible && layers::overlapping(&facets.iter().filter(carries).map(outline).collect::<Vec<_>>()));
        let by_surface = if layered { facets_by_surface(facets) } else { HashMap::new() };
        let mut out = SurfaceArt::on(facets.len());
        let mut flat: HashMap<usize, Flat> = HashMap::new();
        let mut edges = None;
        let mut ends = HashMap::new();
        for (index, f) in facets.iter().enumerate() {
            if f.away {
                continue;
            }
            let recolor = |c: Color| if self.shade { shade(f, c) } else { c };
            if let Some(end) = f.end {
                let Some(local) = layout.surfaces.iter().position(|s| s.kind == SurfaceKind::End(end)) else { continue };
                let (Some(m), Some(center)) = (self.map_of(layout.first + local), layout.surfaces.get(local).and_then(|s| s.center)) else {
                    continue;
                };
                // Facets on one end share the projection and shading.
                let art = match ends.entry(local) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => {
                        let Some(map) = layout.ends.as_ref().and_then(|ends| ends.face_map(end)) else { continue };
                        e.insert(self.end_art(id, m, (end, &map), center, &recolor, MAX_ELEMENTS.saturating_sub(budget.elements))?)
                    }
                };
                if let Some(art) = art {
                    // Each clip draws the entire projected group.
                    budget.elements = budget.elements.saturating_add(art.elements);
                    *copies = copies.saturating_add(art.paint_bytes);
                    if budget.elements > MAX_ELEMENTS || *copies > crate::revolve::MAX_PAINT_COPIES {
                        return None;
                    }
                    let node = clip_end_art(id, f, Arc::clone(&art.node));
                    out.draw(None, std::iter::once(layers::Part { face: index, piece: 0, node, coverage: None }));
                }
            } else if let Some(cell) = f.cell.as_deref() {
                let (Some(m), Some(surface)) = (self.map_of(layout.first + cell.surface), layout.surfaces.get(cell.surface)) else { continue };
                if let Entry::Vacant(e) = flat.entry(cell.surface) {
                    let on = by_surface.get(&cell.surface).map(Vec::as_slice);
                    e.insert(self.flat(m, surface, (facets, on), budget, &mut out)?);
                }
                let Some(on) = flat.get(&cell.surface).filter(|on| !on.pieces.is_empty()) else { continue };
                let edges = edges.get_or_insert_with(|| cell_edges(facets, 0..facets.len()));
                let clear = on.plan.is_none() && !on.pieces.iter().all(takes_lap);
                let mut reaching = self.reaching((f, cell, index), edges, (&on.pieces, clear), budget);
                if let Some(edges) = &on.edges {
                    let [alone, _] = self.reaching((f, cell, index), edges, (&on.pieces, false), budget);
                    reaching[1] = alone;
                }
                let plan = on.plan.as_ref().map(|plan| (plan, on.below));
                draw_cell(id, (&on.pieces, plan), (cell, &reaching), (f, index), &recolor, (&mut *budget, &mut *copies), &mut out)?;
            }
        }
        Some(out)
    }

    /// The nodes of [`MapArt::art_on`] to draw right after each facet, for art without layers.
    #[cfg(test)]
    pub(crate) fn parts(
        &self,
        id: NodeId,
        facets: &[Facet],
        layout: &SolidLayout,
        shade: &dyn Fn(&Facet, Color) -> Color,
        budget: &mut MapBudget,
        copies: &mut usize,
    ) -> Option<Vec<Vec<Arc<Node>>>> {
        self.art_on(id, facets, layout, shade, budget, copies).map(|art| art.parts)
    }

    /// The art of map `m` on `surface` of the solid with the facets `facets`. With `on`, the indices of the
    /// facets that carry the surface, the art goes on layers, which are added to `out`. The layers of all
    /// the maps of the solid share the limits. `None` past the limit on cutting the symbol into pieces.
    fn flat(
        &self,
        m: &SurfaceMap,
        surface: &SolidSurface,
        (facets, on): (&[Facet], Option<&[usize]>),
        budget: &mut MapBudget,
        out: &mut SurfaceArt,
    ) -> Option<Flat> {
        let mut pieces = self.unrolled(m, surface, budget)?;
        let doc = self.symbols.borrow().document();
        let plan = on.and_then(|on| {
            let overlapping = || layers::overlapping(&on.iter().filter_map(|k| facets.get(*k)).map(outline).collect::<Vec<_>>());
            layers::Plan::of(&mut pieces, (facets.len(), out.layer_count()), doc, &overlapping)
        });
        let edges = on.filter(|_| plan.is_some()).map(|on| cell_edges(facets, on.iter().copied()));
        let below = out.add_layers(plan.as_ref());
        Some(Flat { pieces, plan, below, edges })
    }

    /// How far the art `pieces` on facet `f`, number `index` of its solid, reaches past the edges of its
    /// cell `cell` that `edges` holds: an opaque piece on its own, and when `clear`, one under art that is
    /// not opaque ([`lap::Edges::reach`]).
    fn reaching(
        &self,
        (f, cell, index): (&Facet, &MapCell, usize),
        (edges, ids): &CellEdges,
        (pieces, clear): (&[Unrolled], bool),
        budget: &mut MapBudget,
    ) -> [lap::Reach; 2] {
        let outline = own_outline(f, cell);
        // Without the facets drawn, no seam of theirs covers the art.
        let seam = if self.invisible { 0.0 } else { crate::solids::seam_width(f) };
        let highlighted = !self.invisible && crate::lighting::shows_highlight(f.highlight);
        let own = lap::Face { surface: cell.surface, uv: &cell.uv, page: &cell.page, outline: outline.as_ref(), highlighted };
        let mut reaching = edges.reach(own, seam);
        let laps = lap::Laps::of(seam, highlighted, &reaching);
        let at = ids.get(&index).copied().filter(|_| !budget.patches.spent());
        let strips = at.and_then(|at| edges.strips(at, laps[0]));
        let patched = at.filter(|_| strips.is_some_and(|strips| budget.takes_patch(&strips, pieces)));
        let patches = patched.and_then(|at| {
            let laps = [Some(laps[0]), clear.then_some(laps[1])];
            edges.patches(at, None, laps, &mut budget.patches)
        });
        for (reach, patch) in reaching.iter_mut().zip(patches.into_iter().flatten()) {
            reach.patch = patch;
        }
        reaching
    }

    /// Project a planar end's art before clipping it to its facets. An empty group is omitted.
    /// The outer option is `None` past the drawing limits.
    fn end_art(
        &self,
        id: NodeId,
        m: &SurfaceMap,
        (end, map): (PlanarFace, &FaceMap),
        center: Point,
        recolor: &dyn Fn(Color) -> Color,
        limit: usize,
    ) -> Option<Option<EndArt>> {
        let Some(Ok(pieces)) = self.symbols.borrow_mut().pieces(&m.symbol) else { return Some(None) };
        let Some(bounds) = pieces.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { return Some(None) };
        let place = m.placement(bounds, center, end == PlanarFace::Back);
        let affine = map.local_affine(center).filter(|_| map.is_affine());
        // Gradients follow the end's map as it is near the art's center, or near the middle of the
        // part in front of the eye when the center is not.
        let local = map.local_affine(place * bounds.center()).or_else(|| {
            let part = map.mapped_part(place.transform_rect_bbox(bounds))?;
            let sum = part.iter().fold(Point::ZERO, |s, p| s + p.to_vec2());
            map.local_affine(Point::new(sum.x / part.len() as f64, sum.y / part.len() as f64))
        });
        let Some(local) = local else { return Some(None) };
        let gradient_map = local * place;
        let mut children = vec![];
        let mut elements = 0usize;
        let mut paint_bytes = 0usize;
        for piece in pieces.iter() {
            let placed = piece.path.transformed(place);
            let least: usize = placed.subpaths.iter().map(|s| s.anchors.len()).sum();
            let room = limit - elements;
            if least > room {
                return None;
            }
            let (mapped, rule) = match map_front(&placed, piece.rule, map, affine, room) {
                Ok(mapped) => mapped,
                Err(NotMapped::Full) => return None,
                Err(NotMapped::Behind) => continue,
            };
            elements += mapped.elements().len();
            paint_bytes = paint_bytes.saturating_add(crate::revolve::paint_bytes(&piece.paint));
            if paint_bytes > crate::revolve::MAX_PAINT_COPIES {
                return None;
            }
            let mapped = PathData::from_bezpath(&mapped);
            children.push(Arc::new(piece_node(id, piece.paint.clone(), (piece.opacity, piece.blend), (mapped, rule), gradient_map, recolor)));
        }
        Some((!children.is_empty()).then(|| EndArt { node: Arc::new(Node::group(id, children)), elements, paint_bytes }))
    }

    /// The areas of map `m`'s symbol placed on `surface` laid out flat, cut into straight pieces.
    /// Empty for a missing symbol or one that fails to read. `None` when the pieces of the object's
    /// maps take more than [`MAX_ELEMENTS`] points together.
    fn unrolled(&self, m: &SurfaceMap, surface: &SolidSurface, budget: &mut MapBudget) -> Option<Vec<Unrolled>> {
        let Some(Ok(art)) = self.symbols.borrow_mut().pieces(&m.symbol) else { return Some(vec![]) };
        let Some(bounds) = art.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { return Some(vec![]) };
        let place = m.placement(bounds, flat_center(surface), false);
        let mut pieces = vec![];
        for piece in art.iter() {
            let placed = place * piece.path.to_bezpath();
            let mut polygons = straight_pieces(&placed, &mut budget.input)?;
            polygons.retain(|p| p.len() >= 3 && p.iter().all(|q| q.is_finite()));
            let boxes: Vec<Rect> = polygons.iter().filter_map(|polygon| box_of(polygon)).collect();
            let Some(bounds) = boxes.iter().copied().reduce(|a, b| a.union(b)) else { continue };
            pieces.push(Unrolled {
                polygons,
                boxes,
                bounds,
                rule: piece.rule,
                paint: piece.paint.clone(),
                opacity: piece.opacity,
                blend: piece.blend,
                place,
            });
        }
        Some(pieces)
    }
}

fn clip_end_art(id: NodeId, facet: &Facet, art: Arc<Node>) -> Arc<Node> {
    let mut outline = facet.path().to_bezpath();
    // Reverse the outline and its holes together to preserve their opposite winding.
    if craft_geom::kurbo::Shape::area(&outline) < 0.0 {
        outline = outline.reverse_subpaths();
    }
    let clip = Arc::new(Node::path(id, PathData::from_bezpath(&outline), Appearance::default()));
    Arc::new(Node::new(id, NodeKind::Group { children: vec![clip, art], clip: true }))
}

/// The map on one numbered surface of a 3D (Classic) object's mesh ([`super::MeshGraphics::map`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MeshMap {
    /// The maps of the whole effect whose symbols read. Every surface of one effect carries the same
    /// list, so an export reads that effect's symbols with one reader, within one work limit.
    pub maps: Arc<Vec<SurfaceMap>>,
    /// The number of the surface, from 1.
    pub surface: usize,
}

impl MeshMap {
    /// The map of the surface.
    pub fn placed(&self) -> Option<&SurfaceMap> {
        self.maps.iter().find(|m| m.surface == self.surface)
    }
}

/// The document whose symbols Map Art places on the meshes of an export, and whether some of that art
/// was left out past the drawing limits ([`MeshMaps::within`]).
pub(crate) struct MapSource<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) left_out: Cell<bool>,
}

impl<'a> MapSource<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self { doc, left_out: Cell::new(false) }
    }
}

/// The maps of one 3D effect as its meshes carry them.
pub(crate) struct MeshMaps {
    maps: Arc<Vec<SurfaceMap>>,
    /// The art of the symbol of each of `maps`, with its bounds.
    art: Vec<(Arc<Vec<super::Piece>>, Rect)>,
    /// Invisible Geometry: only the surfaces with a map are meshes, without their own paint.
    pub(crate) bare: bool,
}

impl MeshMaps {
    /// The maps of 3D effect `id` with parameters `p` whose symbols, in `doc`, read within the work
    /// limit they share. `None` where the canvas draws the faces alone: without a document, for an
    /// effect without maps, on the Wireframe surface, and, without Invisible Geometry, when no
    /// symbol reads. A symbol without fills or strokes maps nothing.
    pub(crate) fn of(doc: Option<&Document>, id: &str, p: &Value) -> Option<Self> {
        let art = MapArt::of(doc, id, p)?;
        if crate::solids::classic_shading(p).surface == vectorcraft_three_d::ClassicSurface::Wireframe {
            return None;
        }
        let (mut symbols, mut maps, mut drawn) = (art.symbols.into_inner(), vec![], vec![]);
        for m in art.maps {
            let Some(Ok(pieces)) = symbols.pieces(&m.symbol) else { continue };
            let Some(bounds) = pieces.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { continue };
            maps.push(m);
            drawn.push((pieces, bounds));
        }
        (art.invisible || !maps.is_empty()).then(|| Self { maps: Arc::new(maps), art: drawn, bare: art.invisible })
    }

    /// Does the mapped art fit the limits it is drawn within on the canvas? The art on the caps draws
    /// at most [`MAX_ELEMENTS`] path elements together. That on the walls, the bevels or Revolve's
    /// surfaces takes at most as many points together, cut into straight pieces and within reach. The art
    /// of each map is also at most as many path elements, the most one picture draws.
    /// `surface` gives, by its number, the kind of a surface and its center laid out flat
    /// ([`flat_center`]), and `None` past the object's surfaces, where a map draws nothing. Every
    /// mapped surface counts, whichever way it faces, since the mesh holds them all.
    pub(crate) fn fits(&self, surface: impl Fn(usize) -> Option<(SurfaceKind, Point)>) -> bool {
        let (mut elements, mut points) = (0usize, 0usize);
        self.maps.iter().zip(&self.art).all(|(m, (pieces, bounds))| {
            let Some((kind, center)) = surface(m.surface) else { return true };
            let drawn: usize = pieces.iter().map(|p| super::drawn_elements(&p.path, 1)).sum();
            if matches!(kind, SurfaceKind::End(_)) {
                elements = elements.saturating_add(drawn);
                return elements <= MAX_ELEMENTS;
            }
            // The picture of the surface draws the art's paths whole ([`super::mesh_graphics_art`]).
            if drawn > MAX_ELEMENTS {
                return false;
            }
            let place = m.placement(*bounds, center, false);
            pieces.iter().all(|piece| straight_pieces(&(place * piece.path.to_bezpath()), &mut points).is_some()) && points <= MAX_ELEMENTS
        })
    }

    /// The maps to put on the meshes: these when their art [`fits`](Self::fits) the surfaces that
    /// `surface` gives. Past the limits `source` notes that art was left out, and the faces are meshes
    /// without it (`None`); with Invisible Geometry, which hides the faces, no surface is a mesh.
    pub(crate) fn within(self, source: &MapSource, surface: impl Fn(usize) -> Option<(SurfaceKind, Point)>) -> Option<Self> {
        if self.fits(surface) {
            return Some(self);
        }
        source.left_out.set(true);
        self.bare.then(|| Self { maps: Arc::default(), art: vec![], bare: true })
    }

    /// The map on the surface at `index`, counted from 0 through the object's surfaces.
    pub(crate) fn on(&self, index: usize) -> Option<MeshMap> {
        let map = MeshMap { maps: self.maps.clone(), surface: index + 1 };
        map.placed().is_some().then_some(map)
    }

    /// The mesh of the surface that carries `map`, painted `color`. As on the canvas, the opacity of
    /// the fill or stroke applies to the face and its mapped art together, so it is the object's
    /// ([`super::MeshGraphics::object`]), with that of a gradient averaged into `color`. With
    /// Invisible Geometry the face itself has no opacity, and a surface that the art's filled area does
    /// not overlap (it lies past the surface or in a hole of it, or draws nothing) gives `None`.
    pub(crate) fn mesh(
        &self,
        (mesh, art): (vectorcraft_three_d::Mesh, Vec<Point>),
        map: MeshMap,
        (face, center, unrolled): (PlanarFace, Point, bool),
        color: [f32; 4],
    ) -> Option<crate::SolidMesh> {
        if self.bare {
            let (m, (pieces, bounds)) = self.maps.iter().zip(&self.art).find(|(m, _)| m.surface == map.surface)?;
            let place = m.placement(*bounds, center, face == PlanarFace::Back);
            let placed = pieces.iter().filter(|piece| piece.draws).map(|piece| (piece.path.transformed(place), piece.rule));
            if !crate::solids::reach::paths_reach(placed, &art, &mesh.triangles, &mut 0) {
                return None;
            }
        }
        let [r, g, b, alpha] = color;
        let graphics =
            super::MeshGraphics { face, graphics: vec![], map: Some(map), center, unrolled, art, opacity: 1.0, object: alpha, recolor: None };
        Some(crate::SolidMesh { graphics: Some(graphics), ..crate::SolidMesh::plain(mesh, [r, g, b, if self.bare { 0.0 } else { alpha }]) })
    }
}

/// The center of `surface` laid out flat, which a map's offset is measured from: the middle of a
/// wall or a bevel, whose flat coordinates start at its corner, and the origin of Revolve's whole
/// side, whose flat coordinates start at its middle.
pub fn flat_center(surface: &SolidSurface) -> Point {
    match surface.kind {
        SurfaceKind::Side => Point::ZERO,
        SurfaceKind::End(_) => surface.center.unwrap_or(Point::ZERO),
        SurfaceKind::Wall | SurfaceKind::Bevel => Point::new(surface.width / 2.0, surface.height / 2.0),
    }
}

/// The box around the points, or `None` without any.
pub(super) fn box_of(points: &[Point]) -> Option<Rect> {
    points.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b))
}

/// A map from a region of a flat surface onto the page.
#[derive(Clone)]
pub(super) enum Mapper {
    /// The affine map from the unrolled surface to the page.
    Affine(Affine),
    /// The projective map that takes the rectangle with corner `origin` and size `size` onto a
    /// quadrilateral: `rows` are its coefficients on the unit square.
    Quad { origin: Point, size: (f64, f64), rows: [f64; 8] },
}

impl Mapper {
    /// Where this map takes the point `p` of the flat surface on the page.
    pub(super) fn at(&self, p: Point) -> Point {
        match self {
            Mapper::Affine(a) => *a * p,
            Mapper::Quad { origin, size, rows: [a, b, c, d, e, f, g, h] } => {
                let (u, v) = ((p.x - origin.x) / size.0, (p.y - origin.y) / size.1);
                let w = g * u + h * v + 1.0;
                Point::new((a * u + b * v + c) / w, (d * u + e * v + f) / w)
            }
        }
    }

    /// The point of the flat surface this map takes to `p` on the page. `None` where there is none.
    pub(super) fn back(&self, p: Point) -> Option<Point> {
        let q = match self {
            Mapper::Affine(a) => a.inverse() * p,
            Mapper::Quad { origin, size, rows: [a, b, c, d, e, f, g, h] } => {
                // x (g u + h v + 1) = a u + b v + c, and the same for y, solved for u and v.
                let (m00, m01, r0) = (a - g * p.x, b - h * p.x, p.x - c);
                let (m10, m11, r1) = (d - g * p.y, e - h * p.y, p.y - f);
                let det = m00 * m11 - m01 * m10;
                let (u, v) = ((r0 * m11 - m01 * r1) / det, (m00 * r1 - r0 * m10) / det);
                Point::new(origin.x + u * size.0, origin.y + v * size.1)
            }
        };
        q.is_finite().then_some(q)
    }

    /// Does this map take the point `p` of the flat surface onto the page, in front of the line a
    /// projective map takes away to infinity?
    pub(super) fn holds(&self, p: Point) -> bool {
        match self {
            Mapper::Affine(_) => true,
            Mapper::Quad { origin, size, rows } => {
                let (u, v) = ((p.x - origin.x) / size.0, (p.y - origin.y) / size.1);
                rows[6] * u + rows[7] * v + 1.0 > 1e-6
            }
        }
    }

    /// The affine map nearest this one at the middle of `area`, for gradients, patterns and its scale
    /// there.
    pub(super) fn local(&self, area: Rect) -> Affine {
        match self {
            Mapper::Affine(a) => *a,
            Mapper::Quad { .. } => {
                let (p, step) = (area.center(), (area.width().max(area.height()) * 1e-3).max(1e-6));
                let (o, x, y) = (self.at(p), self.at(Point::new(p.x + step, p.y)), self.at(Point::new(p.x, p.y + step)));
                let (dx, dy) = ((x - o) / step, (y - o) / step);
                Affine::new([dx.x, dx.y, dy.x, dy.y, o.x - dx.x * p.x - dy.x * p.y, o.y - dx.y * p.x - dy.y * p.y])
            }
        }
    }
}

/// The projective map of `cell`, a cell whose flat corners are those of an upright rectangle, in
/// order along its edge nearest the origin and back: exact for a flat wall under a perspective. `None`
/// for any other cell and for a quadrilateral the map turns inside out.
fn quad_mapper(cell: &MapCell) -> Option<(Vec<Point>, Mapper)> {
    let [mut u0, mut u1, mut u2, mut u3] = <[Point; 4]>::try_from(cell.uv.as_slice()).ok()?;
    let [mut p0, mut p1, mut p2, mut p3] = <[Point; 4]>::try_from(cell.page.as_slice()).ok()?;
    // A cell whose first edge runs from right to left is read from its other end.
    if u1.x < u0.x {
        (u0, u1, u2, u3) = (u1, u0, u3, u2);
        (p0, p1, p2, p3) = (p1, p0, p3, p2);
    }
    let size = (u1.x - u0.x, u3.y - u0.y);
    let upright = u1.y == u0.y && u2.x == u1.x && u2.y == u3.y && u3.x == u0.x && size.0 > 1e-9 && size.1 > 1e-9;
    if !upright {
        return None;
    }
    let (dx1, dx2, sx) = (p1.x - p2.x, p3.x - p2.x, p0.x - p1.x + p2.x - p3.x);
    let (dy1, dy2, sy) = (p1.y - p2.y, p3.y - p2.y, p0.y - p1.y + p2.y - p3.y);
    let den = dx1 * dy2 - dx2 * dy1;
    let scale = dx1.abs() + dx2.abs() + dy1.abs() + dy2.abs();
    if den.is_nan() || den.abs() <= 1e-12 * scale * scale {
        return None;
    }
    let (g, h) = ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den);
    let rows = [p1.x - p0.x + g * p1.x, p3.x - p0.x + h * p3.x, p0.x, p1.y - p0.y + g * p1.y, p3.y - p0.y + h * p3.y, p0.y, g, h];
    let inside = g + 1.0 > 1e-6 && h + 1.0 > 1e-6 && g + h + 1.0 > 1e-6;
    (inside && rows.iter().all(|v| v.is_finite())).then(|| (vec![u0, u1, u2, u3], Mapper::Quad { origin: u0, size, rows }))
}

/// The regions of `cell` on its flat surface, each a convex polygon wound as [`clip_convex`] reads
/// it, with its map onto the page: the whole of an upright rectangle ([`quad_mapper`]), else the
/// triangles the cell is cut into.
fn regions(cell: &MapCell) -> Vec<(Vec<Point>, Mapper)> {
    if let Some(quad) = quad_mapper(cell) {
        return vec![quad];
    }
    let triangles: &[[usize; 3]] = if cell.uv.len() == 3 { &[[0, 1, 2]] } else { &[[0, 1, 2], [0, 2, 3]] };
    triangles
        .iter()
        .filter_map(|corners| {
            let pick = |of: &[Point]| corners.iter().map(|k| of.get(*k).copied()).collect::<Option<Vec<Point>>>();
            let (uv, page) = (pick(&cell.uv)?, pick(&cell.page)?);
            Some((counterclockwise(&uv)?.to_vec(), Mapper::Affine(triangle_map(&uv, &page)?)))
        })
        .collect()
}

/// The map that places the gradients and patterns of the art on `cell`, which has `regions`: the cell's
/// map as it is at the cell's middle.
fn paint_map(cell: &MapCell, regions: &[(Vec<Point>, Mapper)]) -> Affine {
    regions.first().zip(box_of(&cell.uv)).map_or(Affine::IDENTITY, |((_, mapper), area)| mapper.local(area))
}

/// The edges of the cells of those of `facets` that `of` lists and that are turned toward the viewer, with
/// the maps of their regions, and the index there of each facet with such a cell.
fn cell_edges(facets: &[Facet], of: impl Iterator<Item = usize>) -> CellEdges {
    let mut edges = lap::Edges::default();
    let add = |index: usize| {
        let f = facets.get(index).filter(|f| !f.away && f.end.is_none())?;
        let cell = f.cell.as_deref()?;
        let outline = own_outline(f, cell);
        let face = lap::Face { surface: cell.surface, uv: &cell.uv, page: &cell.page, outline: outline.as_ref(), highlighted: false };
        let regions = regions(cell);
        let paint = paint_map(cell, &regions);
        let part = |(number, (uv, map))| lap::Part { number, uv, place: lap::Place { map, paint } };
        Some((index, edges.add_mapped(face, regions.into_iter().enumerate().map(part).collect(), &f.cuts)))
    };
    let ids = of.filter_map(add).collect();
    (edges, ids)
}

/// The part of `polygon` inside the convex `window` (one step of Sutherland and Hodgman's clip for
/// each of its edges), wound so that its inside is on the positive side of each edge.
/// A polygon that is not convex keeps its area, with edges along the window's sides where it leaves
/// and comes back.
pub(super) fn clip_convex(polygon: &[Point], window: &[Point]) -> Vec<Point> {
    let mut out = polygon.to_vec();
    for (k, &a) in window.iter().enumerate() {
        let Some(&b) = window.get((k + 1) % window.len()) else { continue };
        let side = |p: Point| (b - a).cross(p - a);
        let input = std::mem::take(&mut out);
        for (i, &p) in input.iter().enumerate() {
            let Some(&q) = input.get((i + 1) % input.len()) else { continue };
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                out.push(p.lerp(q, sp / (sp - sq)));
            }
        }
        if out.len() < 3 {
            return vec![];
        }
    }
    out
}

/// How far `p` lies outside the convex `polygon`, wound with its inside on the positive side of each
/// edge, across the edges for which `counts` holds: 0 or less when it lies inside them.
pub(super) fn beyond(polygon: &[Point], p: Point, counts: &dyn Fn(Point, Point) -> bool) -> f64 {
    let mut most = f64::NEG_INFINITY;
    for (k, &a) in polygon.iter().enumerate() {
        let Some(&b) = polygon.get((k + 1) % polygon.len()) else { continue };
        let length = (b - a).hypot();
        if length > 0.0 && counts(a, b) {
            most = most.max(-(b - a).cross(p - a) / length);
        }
    }
    most
}

/// `regions` of `cell` ([`regions`]) with the edges they share with the cell's own outline moved out
/// on the flat surface, far enough that their maps reach the facet's outline and its laps where
/// they extend past the cell. Each outline point and its reach are taken back onto the
/// flat surface through the region's map. The edge between two triangles stays, so the regions do
/// not overlap. A region moves out at most four times the size of the cell, and one whose map would turn
/// inside out where it reaches stays as it is. Without a facet outline, the regions are returned
/// unchanged.
fn reaching_outline(regions: Vec<(Vec<Point>, Mapper)>, cell: &MapCell, f: &Facet, lap: f64) -> Vec<(Vec<Point>, Mapper)> {
    let Some(outline) = f.outline.as_ref() else { return regions };
    let Some(uv) = box_of(&cell.uv) else { return regions };
    // The cell on the page, wound with its inside on the positive side of each edge.
    let mut around = cell.page.clone();
    let turn: f64 = around.iter().zip(around.iter().cycle().skip(1)).map(|(a, b)| a.to_vec2().cross(b.to_vec2())).sum();
    if turn < 0.0 {
        around.reverse();
    }
    // At each flattened outline point, a square covers the curve tolerance and the lap on the page.
    let mut out = vec![];
    let outline = outline.to_bezpath();
    let t = SURFACE_TOLERANCE + lap;
    craft_geom::kurbo::flatten(outline.iter(), SURFACE_TOLERANCE, |el| {
        if let craft_geom::kurbo::PathEl::MoveTo(p) | craft_geom::kurbo::PathEl::LineTo(p) = el
            && beyond(&around, p, &|_, _| true) > -2.0 * t
        {
            out.extend([(t, t), (t, -t), (-t, t), (-t, -t)].map(|(x, y)| p + craft_geom::Vec2::new(x, y)));
        }
    });
    if out.is_empty() {
        return regions;
    }
    let most = 4.0 * uv.width().hypot(uv.height());
    let on_outline = |a, b| cell_edge(cell, a, b).is_some();
    regions
        .into_iter()
        .map(|(window, mapper)| {
            let reach = out.iter().filter_map(|p| mapper.back(*p)).map(|q| beyond(&window, q, &on_outline)).fold(0.0f64, f64::max);
            if reach <= 0.0 {
                return (window, mapper);
            }
            // A little past the farthest point, so the cut to the outline meets it.
            let reach = (reach * 1.01 + 1e-9).min(most);
            let grown = grown_window(&window, reach, &on_outline);
            let holds = grown.iter().all(|p| mapper.holds(*p));
            (if holds && grown.len() == window.len() { grown } else { window }, mapper)
        })
        .collect()
}

/// The convex `window`, wound as [`clip_convex`] reads it, with each edge for which `moves` holds
/// moved out by `by`, and its corners where the moved edges meet.
pub(super) fn grown_window(window: &[Point], by: f64, moves: &dyn Fn(Point, Point) -> bool) -> Vec<Point> {
    let count = window.len();
    // Each edge as a point on its line and its direction, moved out where it moves.
    let lines: Vec<(Point, craft_geom::Vec2)> = (0..count)
        .filter_map(|k| {
            let (a, b) = (*window.get(k)?, *window.get((k + 1) % count)?);
            let d = b - a;
            let length = d.hypot();
            let out = if moves(a, b) && length > 0.0 { craft_geom::Vec2::new(d.y, -d.x) * (by / length) } else { craft_geom::Vec2::ZERO };
            Some((a + out, d))
        })
        .collect();
    (0..count)
        .filter_map(|k| {
            let ((p1, d1), (p2, d2)) = (*lines.get((k + count - 1) % count)?, *lines.get(k)?);
            let den = d1.cross(d2);
            if den.abs() <= 1e-12 * d1.hypot() * d2.hypot() {
                return Some(p2);
            }
            let t = (p2 - p1).cross(d2) / den;
            let p = p1 + d1 * t;
            p.is_finite().then_some(p)
        })
        .collect()
}

/// Is the outline of facet `f` the polygon of the corners of `cell`, its cell? It is not for a facet
/// cut after it was built, or one whose edges follow the profile's curves.
fn is_whole(f: &Facet, cell: &MapCell) -> bool {
    f.outline.is_none() && f.contours.len() == 1 && f.contours.first() == Some(&cell.page)
}

/// The outline of facet `f` when it is not the polygon of its cell's corners ([`is_whole`]).
fn own_outline(f: &Facet, cell: &MapCell) -> Option<PathData> {
    (!is_whole(f, cell)).then(|| f.path())
}

/// The index and direction of the matching nonzero edge of `cell`.
fn cell_edge(cell: &MapCell, a: Point, b: Point) -> Option<(usize, bool)> {
    if a == b {
        return None;
    }
    cell.uv
        .iter()
        .zip(cell.uv.iter().cycle().skip(1))
        .enumerate()
        .find_map(|(i, (&from, &to))| if (a, b) == (from, to) { Some((i, false)) } else { ((b, a) == (from, to)).then_some((i, true)) })
}

/// How far each edge of `window`, a region of `cell` ([`regions`]), moves out on the page: `past`
/// holds that for each edge of the cell, and an edge between two regions stays.
fn window_past(window: &[Point], cell: &MapCell, past: &[lap::Past]) -> Vec<lap::Past> {
    window
        .iter()
        .zip(window.iter().cycle().skip(1))
        .map(|(&a, &b)| {
            cell_edge(cell, a, b).and_then(|(i, reversed)| past.get(i).map(|p| if reversed { p.reversed() } else { *p })).unwrap_or_default()
        })
        .collect()
}

/// `window` with each of its edges moved out as `past` says, on the page that `mapper` takes it to.
/// `window` itself where no edge moves or the map does not reach that far.
fn lapped_window(window: &[Point], mapper: &Mapper, past: &[lap::Past], cell: &MapCell, reach: &lap::Reach) -> Vec<Point> {
    let page: Vec<Point> = window.iter().map(|p| mapper.at(*p)).collect();
    let grown = lap::lapped(&page, past);
    // A diagonal has no lap, but its endpoints still take the cuts of the whole face.
    let grown = grown.map(|grown| if window.len() < cell.page.len() { reach.clip_corners(grown, &page, &cell.page) } else { grown });
    let back = grown.and_then(|grown| grown.iter().map(|p| mapper.back(*p).filter(|q| mapper.holds(*q))).collect::<Option<Vec<Point>>>());
    let Some(mut back) = back else { return window.to_vec() };
    if lap::turn(&back) < 0.0 {
        back.reverse();
    }
    back
}

/// What the art on one cell is cut to.
struct CellCuts<'a> {
    /// The regions of the cell, each reaching as far as the facet does.
    regions: &'a [(Vec<Point>, Mapper)],
    /// The windows that an opaque part is cut to, and those of one that lies under clear art. Empty
    /// where neither reaches past the cell.
    lapped: [Vec<Vec<Point>>; 2],
    /// A box of the flat surface that holds all of those.
    within: Rect,
    /// The facet's own outline, when it is not that of its cell ([`is_whole`]), and the outlines that
    /// opaque parts are cut to.
    outline: Option<PathData>,
    lapped_outlines: [Option<PathData>; 2],
}

impl CellCuts<'_> {
    /// The part of `piece` on the cell, drawn on the page, and the rule to fill it under. `level` says
    /// which of the lapped windows an opaque piece takes. An empty path where nothing of the piece
    /// falls on the cell, and `None` past the limits.
    fn part(&self, piece: &Unrolled, level: Option<usize>, budget: &mut MapBudget) -> Option<(PathData, FillRule)> {
        // Each contour's bounds test counts as one point cut, whether or not the contour reaches the
        // cell.
        budget.cuts = budget.cuts.saturating_add(piece.boxes.len());
        if budget.cuts > MAX_SURFACE_CUTS {
            return None;
        }
        let near: Vec<&Vec<Point>> = piece.polygons.iter().zip(&piece.boxes).filter(|(_, b)| b.overlaps(self.within)).map(|(p, _)| p).collect();
        let windows = level.and_then(|l| self.lapped.get(l));
        let mut points = 0usize;
        let mut cuts = Vec::with_capacity(self.regions.len());
        for (k, (own, _)) in self.regions.iter().enumerate() {
            let window = windows.and_then(|w| w.get(k)).unwrap_or(own);
            let mut contours = Vec::with_capacity(near.len());
            for polygon in &near {
                budget.cuts = budget.cuts.saturating_add(polygon.len());
                if budget.cuts > MAX_SURFACE_CUTS {
                    return None;
                }
                let cut = clip_convex(polygon, window);
                if cut.is_empty() {
                    continue;
                }
                points = points.saturating_add(cut.len());
                contours.push(cut);
            }
            cuts.push(lap::Cuts { contours, window, own });
        }
        budget.draw(points)?;
        let rim = level.and_then(|l| self.lapped_outlines.get(l)).unwrap_or(&self.outline).as_ref();
        let at = |k: usize, q: Point| self.regions.get(k).map_or(q, |(_, mapper)| mapper.at(q));
        let (path, rule) = lap::part(cuts, &at, piece.rule, (rim, self.outline.as_ref()), (&mut budget.cuts, &mut budget.clear_work))?;
        if !path.elements().iter().all(el_is_finite) {
            return Some((PathData::default(), rule));
        }
        let path = PathData::from_bezpath(&path);
        budget.draw(anchors(&path).saturating_sub(points))?;
        Some((path, rule))
    }
}

/// The parts of `pieces` on the cell of `f` that [`draw_cell`] draws right after it.
#[cfg(test)]
fn cell_art(
    id: NodeId,
    pieces: &[Unrolled],
    on: (&MapCell, &[lap::Reach; 2]),
    f: &Facet,
    recolor: &dyn Fn(Color) -> Color,
    budget: &mut MapBudget,
    copies: &mut usize,
) -> Option<Vec<Arc<Node>>> {
    let mut out = SurfaceArt::on(1);
    draw_cell(id, (pieces, None), on, (f, 0), recolor, (budget, copies), &mut out)?;
    out.parts.pop()
}

/// Draws the parts of `pieces`, a map's art on its flat surface, that fall on `cell`, the cell of facet
/// `f`, number `index` of its solid, into `out`. They go right after the facet, or where the plan says
/// that comes with the number of layers below its own. An opaque part right after the facet reaches past
/// the edges of the cell as the first of `reaching` says ([`lap::Edges::reach`]), and as the second under
/// art that is not opaque. A part on a layer reaches as the second says. `None` past the limits.
fn draw_cell(
    id: NodeId,
    (pieces, plan): (&[Unrolled], Option<(&layers::Plan, usize)>),
    (cell, reaching): (&MapCell, &[lap::Reach; 2]),
    (f, index): (&Facet, usize),
    recolor: &dyn Fn(Color) -> Color,
    (budget, copies): (&mut MapBudget, &mut usize),
    out: &mut SurfaceArt,
) -> Option<()> {
    if cell.uv.len() != cell.page.len() || !(3..=4).contains(&cell.uv.len()) {
        return Some(());
    }
    let Some(reach) = box_of(&cell.uv) else { return Some(()) };
    // A facet cut after it was built, or one whose edges follow the profile's curves, draws only the
    // part of the art inside its own outline, which the regions reach where it bows out of the cell.
    let whole = is_whole(f, cell);
    let exact = regions(cell);
    let most = reaching.iter().map(lap::Reach::most).fold(0.0, f64::max);
    let unlapped = (!whole).then(|| reaching_outline(exact.clone(), cell, f, 0.0));
    let regions = unlapped.as_ref().unwrap_or(&exact);
    let grown = (!whole && most > 0.0).then(|| reaching_outline(exact.clone(), cell, f, most));
    let grown = grown.as_ref().unwrap_or(&exact);
    // The windows an opaque part is cut to, and one that lies under clear art.
    let lapped = reaching.each_ref().map(|reach| {
        if most == 0.0 {
            return vec![];
        }
        exact
            .iter()
            .zip(regions)
            .zip(grown)
            .map(|(((w, m), (unlapped, _)), (grown, _))| {
                let window = if grown == w { unlapped } else { grown };
                lapped_window(window, m, &window_past(w, cell, &reach.past), cell, reach)
            })
            .collect::<Vec<_>>()
    });
    let patches = reaching.each_ref().map(|reach| reach.patch.as_ref());
    let windows = regions.iter().map(|(w, _)| w).chain(lapped.iter().flatten()).filter_map(|w| box_of(w));
    let within = windows.chain(patches.iter().flatten().map(|patch| patch.bounds())).fold(reach, |a, b| a.union(b));
    // The outlines the parts are cut to, for one that ends at the facet's own and for the others.
    let outline = own_outline(f, cell);
    let lapped_outlines = reaching.each_ref().map(|reach| lap::with_strips(outline.as_ref(), &cell.page, reach));
    let cuts = CellCuts { regions, lapped, within, outline, lapped_outlines };
    let (plan, below) = plan.map_or((None, 0), |(plan, below)| (Some(plan), below));
    let numbers: Vec<usize> = pieces.iter().enumerate().filter(|(_, p)| p.bounds.overlaps(within)).map(|(k, _)| k).collect();
    let near = planned_levels(pieces, &numbers, plan, 1);
    let mut on_patch = lap::patched(patches, near.iter().copied(), &mut budget.patches).unwrap_or_default().into_iter();
    let local = paint_map(cell, regions);
    for ((piece, level), k) in near.into_iter().zip(numbers) {
        let shown = match on_patch.next().flatten() {
            Some(shown) => shown,
            None => lap::Shown::from(cuts.part(piece, level, budget)?),
        };
        budget.draw(shown.own)?;
        if shown.is_empty() {
            continue;
        }
        let coverage = plan.and_then(|plan| plan.coverage(k));
        if !copies_paints(copies, piece, coverage) || plan.is_some_and(|plan| !plan.reserve_backing(k, &piece.paint, copies)) {
            return None;
        }
        let part = |(path, rule, map): (PathData, FillRule, Affine)| layers::Part {
            face: index,
            piece: k,
            coverage: coverage.map(|paint| Arc::new(layers::coverage(id, paint, (path.clone(), rule), map * piece.place))),
            node: Arc::new(piece_node(id, piece.paint.clone(), (piece.opacity, piece.blend), (path, rule), map * piece.place, recolor)),
        };
        out.draw(plan.and_then(|plan| plan.layer(k)).map(|layer| below + layer), shown.parts(local).map(part));
    }
    Some(())
}

fn el_is_finite(el: &craft_geom::kurbo::PathEl) -> bool {
    use craft_geom::kurbo::PathEl;
    match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => p.is_finite(),
        PathEl::QuadTo(a, p) => a.is_finite() && p.is_finite(),
        PathEl::CurveTo(a, b, p) => a.is_finite() && b.is_finite() && p.is_finite(),
        PathEl::ClosePath => true,
    }
}

/// One painted area of mapped art on the page: `path` filled under `rule` with `paint`, its
/// gradients and pattern tiles placed through `gradient_map` and its colors through `recolor`.
fn piece_node(
    id: NodeId,
    mut paint: Paint,
    (opacity, blend): (f32, vectorcraft_doc::color::BlendMode),
    (path, rule): (PathData, FillRule),
    gradient_map: Affine,
    recolor: &dyn Fn(Color) -> Color,
) -> Node {
    if let Paint::Pattern { xf, .. } = &mut paint {
        *xf = gradient_map * *xf;
    }
    let mut fill = FillLayer::new(paint);
    fill.opacity = opacity;
    fill.blend = blend;
    let mut appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
    appearance.transform_gradients(gradient_map);
    for item in appearance.items.iter_mut() {
        if let AppearanceItem::Fill(f) = item {
            // Pattern tiles keep their colors: the document's pattern draws them.
            vectorcraft_doc::recolor::map_paint(&mut f.paint, recolor);
        }
    }
    let mut node = Node::path(id, path, appearance);
    if let NodeKind::Path { rule: r, .. } = &mut node.kind {
        *r = rule;
    }
    node
}

#[cfg(test)]
#[path = "tests_map_art.rs"]
mod tests;
