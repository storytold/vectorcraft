//! Graphics mapped onto a 3D object's faces (Window › 3D and Materials › Materials ›
//! Graphics): the art of a document symbol drawn on Extrude & Bevel's front or back cap or on its
//! side, or on a plane, turned, foreshortened and shaded with that face and clipped to it.
//!
//! The effect keeps its graphics in its `graphics` parameter, each `{symbol, face, x, y, scale,
//! rotation}`: the symbol's name, the face, the offset of the graphic's center from the center of
//! the object's bounds in the face's own plane (points, x to the right and y down as the face is
//! seen from the front of that face), its size as a share of the symbol's own, and its turn
//! (degrees, counterclockwise). On the back cap, x runs to the right as the back is seen from
//! behind, so the graphic reads the right way round there.
//!
//! On Revolve the graphics lie on the swept side surface, unrolled flat
//! ([`vectorcraft_three_d::SurfaceCell`]): x and y are the offset of the graphic's center from the
//! middle of that surface, x around the axis and y along the profile, and each face of the side
//! draws the part of the graphics that falls on it ([`surface_art`]). Graphics on Extrude &
//! Bevel's side (face `side`) lie on its walls and bevels unrolled the same way, x along the
//! outline and y from the front toward the back, drawn on the pieces of the side of the solid with
//! the longest outline.
//!
//! On Inflate the graphics lie on the puffed front, and on the puffed back when Both Sides is on:
//! each is placed in the art's plane as on Extrude & Bevel's caps and carried straight out onto
//! the surface above it, so it follows the puff. Each piece of the surface draws the part of the
//! graphics that falls on it, as on Revolve's side, and the twist and taper carry the back's
//! graphics with the back.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::kurbo::{CubicBez, ParamCurve, PathEl, Shape};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, SubPath, Vec2};
use serde_json::{Map, Value, json};
use vectorcraft_doc::color::{BlendMode, GradientPaint, Paint};
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, FillLayer, InlineBounds, InlinePlacement, Node, NodeId, NodeKind, Scaling, Symbol, SymbolBoxes,
    VariantBases,
};
use vectorcraft_three_d::{DepthPlane, FaceMap, Facet, FacetCut, PlanarFace};

use layers::{Outline, SurfaceArt};
use map_art::{MeshMap, SurfaceMap};

/// The effect parameter that holds the graphics.
pub const GRAPHICS: &str = "graphics";

/// The most graphics one 3D effect maps.
pub const MAX_GRAPHICS: usize = 64;

/// The most fills and stroke outlines the art of one symbol draws as a graphic.
const MAX_PIECES: usize = 4096;

/// The most path elements the graphics of one 3D effect draw together, after a perspective cuts
/// their curves.
const MAX_ELEMENTS: usize = 400_000;

/// The pieces each curve of a graphic is cut into under a perspective map, which bends it.
const PERSPECTIVE_PIECES: usize = 8;

/// How deep symbol instances in a graphic's art may nest.
const MAX_NESTING: usize = 8;

/// How deep the objects of a graphic's art may be, counting groups and the art of the symbols it
/// places: as deep as an object may be drawn.
const MAX_LEVELS: usize = 4 * vectorcraft_doc::MAX_DEPTH;

/// The work budget for symbol reads in one 3D effect ([`SymbolArt`]), and the
/// same limit as resolving the effect's own art.
const MAX_WORK: usize = super::source::MAX_WORK;

/// The error for a graphic's art past [`MAX_WORK`].
const TOO_MANY_OBJECTS: &str = "A graphic's art holds too many objects: simplify the symbol's art";

/// The error for graphics on a 3D effect that takes none.
pub const NOT_TAKEN: &str = "Graphics map onto the Plane, Extrude, Revolve and Inflate object types";

/// The buckets around the unrolled side surface that the pieces of Revolve's graphics are sorted
/// into, so each face looks only at the pieces near it.
const SURFACE_BUCKETS: usize = 256;

/// How closely the curves of a graphic on Revolve's side follow their shape when they are cut into
/// straight pieces, in points of the unrolled surface.
const SURFACE_TOLERANCE: f64 = 0.05;

/// How far from the middle of Revolve's unrolled side a curve of a graphic may reach, in points:
/// as far as a Revolve profile's coordinates may.
const SURFACE_REACH: f64 = 1e8;

/// The most points the parts of Revolve's graphics draw on its faces together, a graphic's area cut
/// at every face it crosses. Past it no graphic is drawn on that surface.
const MAX_SURFACE_POINTS: usize = 2_000_000;

/// The most points of Revolve's graphics cut at its faces together, counted before each cut whether
/// or not it keeps any of them. Past it no graphic is drawn on that surface.
const MAX_SURFACE_CUTS: usize = 32 * MAX_SURFACE_POINTS;

/// The size range of a graphic, as a percentage of its symbol's own size.
pub const SCALE_RANGE: (f64, f64) = (1.0, 10_000.0);

/// How far a graphic's center may be from the center of its object, in points.
pub const MAX_OFFSET: f64 = 1e6;

/// One graphic mapped onto a face of a 3D object.
#[derive(Clone, Debug, PartialEq)]
pub struct MappedGraphic {
    pub symbol: String,
    pub face: PlanarFace,
    pub x: f64,
    pub y: f64,
    /// Percent of the symbol's own size.
    pub scale: f64,
    /// Degrees, counterclockwise.
    pub rotation: f64,
}

impl MappedGraphic {
    pub fn to_value(&self) -> Value {
        json!({"symbol": self.symbol, "face": self.face.id(), "x": self.x, "y": self.y, "scale": self.scale, "rotation": self.rotation})
    }

    /// The graphic `v` describes. Only `symbol` is required: `face` defaults to front, the offsets
    /// and the rotation to 0 and the scale to 100.
    pub fn from_value(v: &Value) -> Result<Self, String> {
        let Value::Object(m) = v else { return Err(format!("each of `{GRAPHICS}` must be an object")) };
        if let Some(k) = m.keys().find(|k| !matches!(k.as_str(), "symbol" | "face" | "x" | "y" | "scale" | "rotation")) {
            return Err(format!("`{GRAPHICS}` entries take symbol, face, x, y, scale and rotation, not `{k}`"));
        }
        let symbol = match m.get("symbol") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => return Err(format!("each of `{GRAPHICS}` needs `symbol`, the name of a symbol")),
        };
        let face = match m.get("face") {
            None => PlanarFace::Front,
            Some(v) => v.as_str().and_then(PlanarFace::parse).ok_or_else(|| format!("`{GRAPHICS}` face must be front, back or side"))?,
        };
        let number = |key: &str, default: f64, (lo, hi): (f64, f64)| -> Result<f64, String> {
            match m.get(key) {
                None => Ok(default),
                Some(v) => v
                    .as_f64()
                    .filter(|n| n.is_finite() && (lo..=hi).contains(n))
                    .ok_or_else(|| format!("`{GRAPHICS}` {key} must be a number from {lo} to {hi}")),
            }
        };
        Ok(Self {
            symbol,
            face,
            x: number("x", 0.0, (-MAX_OFFSET, MAX_OFFSET))?,
            y: number("y", 0.0, (-MAX_OFFSET, MAX_OFFSET))?,
            scale: number("scale", 100.0, SCALE_RANGE)?,
            rotation: number("rotation", 0.0, (-360.0, 360.0))?,
        })
    }

    /// Where the graphic's art goes in the face's plane, for symbol art whose bounds are `art` on an
    /// object whose bounds have center `center`.
    pub(super) fn placement(&self, art: Rect, center: Point) -> Affine {
        let place = Affine::translate((center.x + self.x, center.y + self.y))
            * Affine::rotate(-self.rotation.to_radians())
            * Affine::scale(self.scale / 100.0)
            * Affine::translate(-art.center().to_vec2());
        match self.face {
            PlanarFace::Front | PlanarFace::Side => place,
            // Seen from behind, the back's right is the front's left.
            PlanarFace::Back => {
                Affine::translate(center.to_vec2()) * Affine::scale_non_uniform(-1.0, 1.0) * Affine::translate(-center.to_vec2()) * place
            }
        }
    }
}

/// The 3D effects that take graphics: Extrude & Bevel (its caps and its side), Rotate (the plane),
/// Revolve (its swept side) and Inflate (its puffed front and back).
pub fn takes_graphics(id: &str) -> bool {
    id == super::EXTRUDE || id == super::ROTATE || id == crate::REVOLVE || id == super::INFLATE
}

/// The graphics in parameters `p`, leaving out entries that are not valid (a file may hold
/// anything; commands check every entry with [`validate`]).
pub fn mapped_graphics(p: &Value) -> Vec<MappedGraphic> {
    match p.get(GRAPHICS) {
        Some(Value::Array(list)) => list.iter().take(MAX_GRAPHICS).filter_map(|v| MappedGraphic::from_value(v).ok()).collect(),
        _ => vec![],
    }
}

/// Are the graphics in parameters `p` of 3D effect `id` valid? Only Extrude & Bevel, Rotate,
/// Revolve and Inflate take graphics; a plane has only a front, and Revolve's graphics go on its
/// side, named the front. Only Extrude & Bevel takes graphics on its side.
pub fn validate(id: &str, p: &Value) -> Result<(), String> {
    // Map Art's maps are checked with the graphics: an effect that takes none refuses them.
    map_art::validate(id, p)?;
    let list = match p.get(GRAPHICS) {
        None => return Ok(()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(format!("`{GRAPHICS}` must be an array")),
    };
    if list.is_empty() {
        return Ok(());
    }
    if !takes_graphics(id) {
        return Err(NOT_TAKEN.into());
    }
    if list.len() > MAX_GRAPHICS {
        return Err(format!("`{GRAPHICS}` takes at most {MAX_GRAPHICS} graphics"));
    }
    for v in list {
        let g = MappedGraphic::from_value(v)?;
        if id == super::ROTATE && g.face != PlanarFace::Front {
            return Err("A plane has one face: map its graphics onto the front".into());
        }
        if id == crate::REVOLVE && g.face != PlanarFace::Front {
            return Err("Revolve maps graphics onto its side: map them onto the front".into());
        }
        if id == super::INFLATE && g.face == PlanarFace::Side {
            return Err("Inflate maps graphics onto its front and back, not onto a side".into());
        }
    }
    Ok(())
}

/// The first symbol the graphics in `p` name that `doc` does not have, leaving out the symbols the
/// graphics in `old` (the effect's parameters before an edit) already name: a graphic whose symbol
/// was deleted may stay.
pub fn missing_symbol(doc: &Document, p: &Value, old: Option<&Value>) -> Option<String> {
    let names = |p: &Value| -> Vec<String> {
        mapped_graphics(p).into_iter().map(|g| g.symbol).chain(map_art::surface_maps(p).into_iter().map(|m| m.symbol)).collect()
    };
    let kept = old.map(names).unwrap_or_default();
    names(p).into_iter().find(|name| !doc.symbols.iter().any(|s| s.name == *name) && !kept.contains(name))
}

/// Does the art of the symbols the graphics in `p` name fit the limits? A graphic with a missing
/// symbol draws nothing and is skipped. With a perspective, each curve counts as
/// the [`PERSPECTIVE_PIECES`] pieces it is cut into; without one, it counts once. The symbols Map
/// Art places count with the graphics, and reading all of their art counts against one
/// [`MAX_WORK`].
pub(crate) fn validate_symbols(symbols: &mut SymbolArt<'_>, p: &Value) -> Result<(), String> {
    let curve = if super::view_options(p).perspective > 0.0 { PERSPECTIVE_PIECES } else { 1 };
    let mut elements = 0usize;
    let names = mapped_graphics(p).into_iter().map(|g| g.symbol).chain(map_art::surface_maps(p).into_iter().map(|m| m.symbol));
    for name in names {
        let Some(pieces) = symbols.pieces(&name) else { continue };
        let pieces = pieces?;
        elements = elements.saturating_add(pieces.iter().map(|p| drawn_elements(&p.path, curve)).sum());
        if elements > MAX_ELEMENTS {
            return Err("The graphics are too complex: simplify the symbols' art".into());
        }
    }
    Ok(())
}

/// Does the art Map Art in `p` places on the surfaces that `unrolled` gives a flat center for (by
/// number, from 1; [`map_art::flat_center`]) fit the limits as a wall, a bevel or Revolve's side
/// draws it: each map's art placed about that center at its scale, cut into straight pieces, at
/// most [`MAX_ELEMENTS`] points together and within reach, and read within one
/// [`MAX_WORK`]? A map with a missing symbol is skipped.
pub(crate) fn validate_unrolled_symbols(symbols: &mut SymbolArt<'_>, p: &Value, unrolled: &dyn Fn(usize) -> Option<Point>) -> Result<(), String> {
    const TOO_COMPLEX: &str = "The graphics are too complex: simplify the symbols' art";
    let mut points = 0usize;
    for m in map_art::surface_maps(p) {
        let Some(center) = unrolled(m.surface) else { continue };
        let Some(pieces) = symbols.pieces(&m.symbol) else { continue };
        let pieces = pieces?;
        let Some(bounds) = pieces.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { continue };
        let place = m.placement(bounds, center, false);
        for piece in pieces.iter() {
            straight_pieces(&(place * piece.path.to_bezpath()), &mut points).ok_or(TOO_COMPLEX)?;
        }
        if points > MAX_ELEMENTS {
            return Err(TOO_COMPLEX.into());
        }
    }
    Ok(())
}

/// The path elements `path` draws when each curve draws `curve` elements, before curves near the
/// eye are split further: one for each straight line, move and close.
fn drawn_elements(path: &PathData, curve: usize) -> usize {
    let segments = |s: &SubPath| (0..s.segment_count()).map(|i| if s.segment_is_line(i) { 1 } else { curve }).sum::<usize>();
    path.subpaths.iter().map(|s| 1 + usize::from(s.closed) + segments(s)).sum()
}

/// One area of a graphic's art, drawn with one paint: a fill, or a stroke's outline.
struct Piece {
    path: PathData,
    rule: FillRule,
    paint: Paint,
    opacity: f32,
    blend: BlendMode,
    /// Does it draw anything ([`draws`])? One that does not still counts in the bounds of the art.
    draws: bool,
}

/// Does `paint` at `opacity` draw anything in `doc`? Not with no opacity, with a gradient that is
/// clear all over, or with a pattern whose tile is [`blank`], which `blanks` remembers by the
/// pattern's name. A pattern that `doc` does not have draws gray.
fn draws(doc: &Document, paint: &Paint, opacity: f32, blanks: &mut HashMap<String, bool>) -> bool {
    opacity > 0.0
        && match paint {
            Paint::None => false,
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => !clear(g),
            Paint::Pattern { pattern, .. } => {
                if let Some(blank) = blanks.get(pattern) {
                    return !blank;
                }
                let is_blank = doc.pattern(pattern).is_some_and(|p| p.art.iter().all(|n| blank(n)));
                blanks.insert(pattern.clone(), is_blank);
                !is_blank
            }
        }
}

/// Is `g` clear all over? One without stops is not.
fn clear(g: &GradientPaint) -> bool {
    !g.gradient.stops.is_empty() && !vectorcraft_doc::coverage::gradient_has_positive_opacity(g)
}

/// Is `n`, art of a pattern's tile, plainly without anything to draw: hidden, at no opacity, or
/// paths and plain groups of them without a fill or stroke that paints? A gradient that is
/// [`clear`] paints nothing, except on a stroke with a brush, whose own art draws under it, and any
/// pattern counts as painting. Any other object counts as drawing, and so does one with an effect.
fn blank(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    let faded = |i: &AppearanceItem| !brushed(i) && matches!(i.paint(), Paint::Gradient(g) if clear(g));
    let bare = |i: &AppearanceItem| !crate::paints(i) || i.opacity() <= 0.0 || faded(i);
    let unpainted = || n.appearance.effects.is_empty() && n.appearance.items.iter().all(|i| i.effects().is_empty() && bare(i));
    !n.visible
        || n.opacity <= 0.0
        || match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => unpainted(),
            NodeKind::Group { children, clip: false } => unpainted() && children.iter().all(|c| blank(c)),
            _ => false,
        }
}

/// What reading or outlining one anchor or object of a graphic's art counts as, where cutting one
/// point at a face counts as 1 ([`graphics_work`]).
const ANCHOR_WORK: usize = 16;

/// The bytes of a paint that take as long to copy as one point takes to cut.
const COPIED_BYTES: usize = 16;

thread_local! {
    static GRAPHICS_WORK: Cell<u64> = const { Cell::new(0) };
}

/// The work done on this thread so far to read the art of mapped graphics and Map Art and to cut
/// graphics at the faces of Revolve's, Extrude & Bevel's and Inflate's surfaces, in points cut. It
/// only grows: a caller that checks many 3D effects compares it before and after each to bound them
/// together. Each effect alone has the limits of its own art and cuts.
pub fn graphics_work() -> u64 {
    GRAPHICS_WORK.get()
}

/// Adds `steps` to [`graphics_work`].
fn worked(steps: usize) {
    GRAPHICS_WORK.set(GRAPHICS_WORK.get().saturating_add(u64::try_from(steps).unwrap_or(u64::MAX)));
}

/// The anchors of `path`.
fn anchors(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.anchors.len()).sum()
}

/// The anchors that placing a copy of `art` moves: those of all its objects, hidden ones included,
/// and of the art of the opacity masks that move with them ([`MaskScope`]).
fn placed_anchors(art: &Node) -> usize {
    fn count(n: &Node, outer: MaskScope) -> usize {
        let scope = outer.at(n);
        let mask = n.extras().mask.as_ref().filter(|m| scope.moves(m)).map_or(0, |m| count(&m.art, scope.mask_art()));
        let own = n.own_anchors().saturating_add(mask);
        n.children().into_iter().flatten().fold(own, |sum, c| sum.saturating_add(count(c, scope)))
    }
    count(art, MaskScope::default())
}

/// Cached symbol reads for one effect evaluation, or for the texture pictures of one 3D export
/// ([`mesh_graphics_art`]). All reads share a work budget, and a read that exhausts it leaves later
/// uncached reads without capacity.
pub struct SymbolArt<'a> {
    doc: Option<&'a Document>,
    /// The bytes of the tints on the surfaces of the object drawn so far ([`lap::PatchWork::paints`]).
    tint_bytes: usize,
    /// Work charged by successful and failed reads, capped at [`MAX_WORK`].
    work: usize,
    read: HashMap<&'a str, Result<Arc<Vec<Piece>>, String>>,
    /// The art boxes that 9-slice guides cut, measured once for all reads.
    boxes: Option<SymbolBoxes<'a>>,
    /// The symbols whose art `boxes` may measure, already charged to `work`.
    measured: HashSet<String>,
    /// The bounds that type lays its inline graphics out with, measured once for all reads.
    inline_bounds: Option<InlineBounds<'a>>,
}

impl<'a> SymbolArt<'a> {
    /// Start an evaluation with the document that supplies its symbols, if available.
    pub fn new(doc: Option<&'a Document>) -> Self {
        let boxes = doc.map(|d| d.symbol_boxes().quick());
        Self { doc, tint_bytes: 0, work: 0, read: HashMap::new(), boxes, measured: HashSet::new(), inline_bounds: doc.map(Document::inline_bounds) }
    }

    /// The document used to resolve the effect's graphics.
    pub(super) fn document(&self) -> Option<&'a Document> {
        self.doc
    }

    /// The shared pieces of `name`, or its cached error. A missing symbol returns `None`.
    fn pieces(&mut self, name: &str) -> Option<Result<Arc<Vec<Piece>>, String>> {
        if let Some(read) = self.read.get(name) {
            return Some(read.clone());
        }
        let (doc, boxes, inline_bounds) = (self.doc?, self.boxes.as_ref()?, self.inline_bounds.as_ref()?);
        worked(doc.symbols.len());
        let symbol = doc.symbols.iter().find(|s| s.name == name)?;
        let before = self.work;
        // Keep the work spent even when the read fails. Exceeding the limit exhausts the budget.
        let read = pieces_in(doc, symbol, &mut Reading::new(&mut self.work, boxes, inline_bounds, &mut self.measured)).map(Arc::new);
        worked(self.work.saturating_sub(before).saturating_mul(ANCHOR_WORK));
        self.read.insert(symbol.name.as_str(), read.clone());
        Some(read)
    }
}

/// The areas the art of `symbol` paints, back to front, at the symbol's natural size: the fills of
/// its paths, compound paths and type (as outlines, with the art of its inline graphics), and its
/// strokes' outlines, through the symbol instances it holds (with their changes to dynamic symbols,
/// and through 9-slice guides). Hidden objects in the art, the original shapes of its Shaper groups,
/// guides, clipping paths and images are left out, and clipping groups draw their art unclipped. The
/// root of a symbol's art counts as visible, as an instance draws it.
///
/// The work of `cx` counts the objects visited so far, hidden ones included, the members of each
/// compound path, and for each symbol instance and inline graphic the objects of the symbol's art,
/// counted before that art is copied, plus the estimated objects created by 9-slice placement. The
/// first instance of a symbol with 9-slice guides also counts the objects of every symbol art its
/// guides are measured from, hidden ones included, once for all reads that share `cx`'s boxes. The
/// first inline graphic of a symbol also counts what the layout copies and reads to measure it
/// ([`InlineBounds::measure_within`]), whether or not the graphic is drawn, once for all reads that
/// share `cx`'s inline bounds. Callers that read several graphics share the count. Exceeding
/// [`MAX_WORK`] exhausts the budget and returns an error, whether or not the art paints anything.
fn pieces_in(doc: &Document, symbol: &Symbol, cx: &mut Reading<'_, '_>) -> Result<Vec<Piece>, String> {
    fn spend(work: &mut usize, steps: u64) -> Result<(), String> {
        let total = u64::try_from(*work).unwrap_or(u64::MAX).saturating_add(steps);
        match usize::try_from(total) {
            Ok(total) if total <= MAX_WORK => {
                *work = total;
                Ok(())
            }
            _ => {
                *work = MAX_WORK;
                Err(TOO_MANY_OBJECTS.into())
            }
        }
    }
    /// The objects of `art` with its opacity masks' art, including ruler guides, giving `placed`
    /// the symbol of each instance among them outside unlinked masks, whose art the guides do not
    /// measure or place. `None` as soon as the count passes `room`.
    fn count_within(art: &Node, room: u64, placed: &mut dyn FnMut(&str)) -> Option<u64> {
        let mut count = 0u64;
        let flow = art.try_walk(&mut |c| {
            count += 1;
            if count > room {
                return ControlFlow::Break(());
            }
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                placed(symbol);
            }
            if let Some(m) = &c.extras().mask {
                let mut skip = |_: &str| {};
                let placed: &mut dyn FnMut(&str) = if m.linked { &mut *placed } else { &mut skip };
                match count_within(&m.art, room.saturating_sub(count), placed) {
                    Some(k) => count += k,
                    None => return ControlFlow::Break(()),
                }
            }
            ControlFlow::Continue(())
        });
        flow.is_continue().then_some(count)
    }
    /// Counts the objects of `art` as [`count_within`] does, stopping as soon as the count passes
    /// what is left of [`MAX_WORK`].
    fn spend_on_art(work: &mut usize, art: &Node, placed: &mut dyn FnMut(&str)) -> Result<(), String> {
        let room = u64::try_from(MAX_WORK.saturating_sub(*work)).unwrap_or(u64::MAX);
        let Some(count) = count_within(art, room, placed) else {
            *work = MAX_WORK;
            return Err(TOO_MANY_OBJECTS.into());
        };
        spend(work, count)
    }
    /// Counts the art that `cx`'s boxes measure to cut symbol `name` at its 9-slice guides: its own
    /// art and the art of every symbol it places at any depth, each symbol once for all reads.
    fn spend_on_boxes(name: &str, cx: &mut Reading<'_, '_>) -> Result<(), String> {
        let mut todo = vec![name.to_owned()];
        while let Some(name) = todo.pop() {
            if !cx.measured.insert(name.clone()) {
                continue;
            }
            let Some(s) = cx.boxes.symbol(&name) else { continue };
            spend_on_art(cx.work, &s.art, &mut |placed| todo.push(placed.to_owned()))?;
        }
        Ok(())
    }
    fn walk(
        doc: &Document,
        n: &Node,
        outer: f32,
        xf: Affine,
        (depth, level): (usize, usize),
        out: &mut Vec<Piece>,
        cx: &mut Reading<'_, '_>,
    ) -> Result<(), String> {
        spend(cx.work, 1)?;
        // Level 1 is the root of the graphic's art, which draws whatever its visibility.
        if (!n.visible && level > 1) || n.is_guide() {
            return Ok(());
        }
        if level > MAX_LEVELS {
            return Err(format!("A graphic's art may be nested at most {MAX_LEVELS} levels deep: simplify the symbol's art"));
        }
        let opacity = outer * n.opacity;
        let shape = match &n.kind {
            NodeKind::Path { path, rule, clipping: false, .. } => Some((path.clone(), *rule)),
            NodeKind::Compound { children, rule } => {
                spend(cx.work, u64::try_from(children.len()).unwrap_or(u64::MAX))?;
                Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
            }
            NodeKind::Text(t) => {
                let _paths = crate::reshape::PathShapes::enter();
                // The layout measures every inline graphic, those left out below included.
                let room = u64::try_from(MAX_WORK.saturating_sub(*cx.work)).unwrap_or(u64::MAX);
                spend(cx.work, cx.inline_bounds.measure_within(t, room).unwrap_or(u64::MAX))?;
                // The type is placed before it is outlined: the strokes of its characters and of its
                // inline graphics scale with it, and those of the object keep their width.
                let mut placed = n.clone();
                // The outlines do not use the type's opacity mask, whose art would be placed too.
                if placed.extras().mask.is_some() {
                    placed.extras_mut().mask = None;
                }
                placed.transform(xf, Scaling { patterns: true, ..Default::default() });
                // Each inline graphic that the type lays out is its symbol's art, charged before it
                // is copied, whose symbol instances and type are read where the walk meets them.
                // Graphics nested deeper than type draws them are left out, and so are those of a
                // clipping path without a fill or stroke of its own, as on the canvas.
                let left_out = cx.only_clips || cx.inlines >= vectorcraft_doc::MAX_INLINE_DEPTH;
                let place = |art: &Node, placement: InlinePlacement| -> Result<Option<Arc<Node>>, String> {
                    if left_out {
                        return Ok(None);
                    }
                    spend_on_art(cx.work, art, &mut |_| {})?;
                    worked(placed_anchors(art).saturating_mul(ANCHOR_WORK));
                    let mut art = art.clone();
                    // The canvas draws an inline graphic whatever the visibility of its symbol's art.
                    art.visible = true;
                    // Its patterns are placed with it, as those of all the art here are.
                    art.transform(placement.xf, Scaling { patterns: true, ..placement.scaling() });
                    let mut graphic = Node::group(n.id, vec![Arc::new(art)]);
                    graphic.extras_mut().inline_art = true;
                    Ok(Some(Arc::new(graphic)))
                };
                let rows = crate::InstanceRowEffects::default();
                if let Some(mut outlined) =
                    crate::outline_text_with_inlines(cx.boxes, cx.inline_bounds, &placed, &rows, |_| Ok::<_, String>(()), place)?
                {
                    // The outlines take the type's place, with its opacity.
                    outlined.visible = true;
                    outlined.opacity = n.opacity;
                    walk(doc, &outlined, outer, Affine::IDENTITY, (depth, level + 1), out, cx)?;
                }
                None
            }
            NodeKind::SymbolInstance { symbol, xf: at } => {
                if let Some(s) = doc.symbols.iter().find(|s| s.name == *symbol) {
                    if depth >= MAX_NESTING {
                        return Err(format!("A graphic's art may nest symbols at most {MAX_NESTING} levels deep: simplify the symbol's art"));
                    }
                    // The instance shows its own changes to a dynamic symbol's art, and a symbol
                    // with 9-slice guides is placed through them, as the canvas draws it. The
                    // pieces are not clipped, so paths that cross a guide are cut at it. The
                    // symbol's objects are charged before its art is copied, the art its guides
                    // are measured from before it is measured, and the placement estimate before
                    // the guides place the art. Every read shares one set of measured boxes. The
                    // estimate is within [`MAX_WORK`], below the most objects a placement makes.
                    spend_on_art(cx.work, &s.art, &mut |_| {})?;
                    if doc.symbol_nine_slice(symbol).is_some() {
                        spend_on_boxes(symbol, cx)?;
                    }
                    let art = vectorcraft_doc::symbol_overrides::dynamic_art(&s.art, n);
                    if let Some(slices) = cx.boxes.slice_map(symbol, *at).map(|m| m.unclipped()) {
                        spend(cx.work, slices.most_placed_with(&art, cx.boxes))?;
                        let placed = slices.place_with(&art, cx.boxes);
                        walk(doc, &placed, opacity, xf, (depth + 1, level + 1), out, cx)?;
                    } else {
                        walk(doc, &art, opacity, xf * *at, (depth + 1, level + 1), out, cx)?;
                    }
                }
                None
            }
            _ => {
                let (inlines, only_clips) = (cx.inlines, cx.only_clips);
                cx.inlines += u32::from(n.extras().inline_art);
                let clip = n.clipping_path_index();
                for (i, c) in n.editing_children().iter().enumerate() {
                    if Some(i) == clip && !only_clips {
                        cx.only_clips = !c.paints_as_clip();
                    }
                    walk(doc, c, opacity, xf, (depth, level + 1), out, cx)?;
                    cx.only_clips = only_clips;
                }
                cx.inlines = inlines;
                None
            }
        };
        let Some((path, rule)) = shape else { return Ok(()) };
        // Symbol art keeps its strokes' widths as drawn while its geometry is scaled to the
        // symbol's square, so a stroke is outlined after the art takes its size.
        let path = path.transformed(xf);
        worked(anchors(&path).saturating_mul(ANCHOR_WORK));
        for item in n.appearance.items.iter().filter(|i| i.visible()) {
            let (area, rule, paint, item_opacity) = match item {
                AppearanceItem::Fill(f) => (path.clone(), rule, f.paint.clone(), f.opacity),
                AppearanceItem::Stroke(s) if s.width > 0.0 && s.width.is_finite() => {
                    (crate::stroke::outline_region(&path, rule, s), FillRule::EvenOdd, s.paint.clone(), s.opacity)
                }
                AppearanceItem::Stroke(_) => continue,
            };
            // Mapped art does not overprint, so an overprinting item knocks out in Overprint
            // Preview as it does in exported and printed art.
            let blend = item.knockout_blend();
            worked(anchors(&area).saturating_mul(ANCHOR_WORK).saturating_add(crate::revolve::paint_bytes(&paint) / COPIED_BYTES));
            if matches!(paint, Paint::None) || area.bounds().is_none() {
                continue;
            }
            if out.len() >= MAX_PIECES {
                return Err(format!("A graphic draws at most {MAX_PIECES} fills and strokes: simplify the symbol's art"));
            }
            // A placed gradient or pattern takes the same size and place as its path.
            let mut paint = paint;
            match &mut paint {
                Paint::Gradient(g) => g.transform(xf),
                Paint::Pattern { xf: placed, .. } => *placed = xf * *placed,
                Paint::None | Paint::Solid { .. } => {}
            }
            let opacity = opacity * item_opacity;
            let draws = draws(doc, &paint, opacity, &mut cx.blanks);
            out.push(Piece { path: area, rule, paint, opacity, blend, draws });
        }
        Ok(())
    }
    let _shapes = crate::TypeOnOnePath::separate();
    let mut out = vec![];
    walk(doc, &symbol.art, 1.0, doc.symbol_natural_xf(&symbol.name), (0, 1), &mut out, cx)?;
    Ok(out)
}

/// The state [`pieces_in`] reads a symbol's art with: the work charged so far, the boxes that
/// 9-slice guides are measured with, and the symbols whose art those boxes may measure that are
/// already charged.
struct Reading<'r, 'a> {
    work: &'r mut usize,
    boxes: &'r SymbolBoxes<'a>,
    measured: &'r mut HashSet<String>,
    /// Whether the tile of each pattern met so far is [`blank`].
    blanks: HashMap<String, bool>,
    /// The bounds that type lays its inline graphics out with.
    inline_bounds: &'r InlineBounds<'a>,
    /// How many inline graphics, one inside another, hold the art being read.
    inlines: u32,
    /// Whether the art being read is a clipping path that paints no fill or stroke.
    only_clips: bool,
}

impl<'r, 'a> Reading<'r, 'a> {
    /// Start a read of one symbol that charges `work`, with the measurements that reads share.
    fn new(work: &'r mut usize, boxes: &'r SymbolBoxes<'a>, inline_bounds: &'r InlineBounds<'a>, measured: &'r mut HashSet<String>) -> Self {
        Self { work, boxes, measured, blanks: HashMap::new(), inline_bounds, inlines: 0, only_clips: false }
    }
}

/// `path` through `map`: exactly for an affine map, otherwise with each curve cut into
/// [`PERSPECTIVE_PIECES`] pieces whose control points go through it (straight lines stay straight
/// under a perspective). Fails when part of it has no page point, or when it takes more than `room`
/// elements.
fn map_path(path: &PathData, map: &FaceMap, affine: Option<Affine>, room: usize) -> Result<BezPath, NotMapped> {
    let bp = path.to_bezpath();
    if let Some(a) = affine {
        return if bp.elements().len() <= room { Ok(a * bp) } else { Err(NotMapped::Full) };
    }
    let to = |p: Point| map.to_page(p).ok_or(NotMapped::Behind);
    let mut out = BezPath::new();
    let mut at = Point::ZERO;
    for el in bp.elements() {
        if out.elements().len() > room {
            return Err(NotMapped::Full);
        }
        match *el {
            PathEl::MoveTo(p) => {
                out.move_to(to(p)?);
                at = p;
            }
            PathEl::LineTo(p) => {
                out.line_to(to(p)?);
                at = p;
            }
            PathEl::QuadTo(c, p) => {
                cubic_to(&mut out, craft_geom::kurbo::QuadBez::new(at, c, p).raise(), map).ok_or(NotMapped::Behind)?;
                at = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                cubic_to(&mut out, CubicBez::new(at, c1, c2, p), map).ok_or(NotMapped::Behind)?;
                at = p;
            }
            PathEl::ClosePath => out.close_path(),
        }
    }
    if out.elements().len() <= room { Ok(out) } else { Err(NotMapped::Full) }
}

/// Why [`map_path`] drew nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotMapped {
    /// Part of the path has no page point: it is at or behind the eye.
    Behind,
    /// The path takes more elements than it has room for.
    Full,
}

/// `path`, filled by `rule`, through `map` as [`map_path`] draws it, and the rule that fills the
/// result. Of a path that is partly at or behind the eye, the part in front is drawn. Fails with
/// [`NotMapped::Behind`] when no part is in front. A path that the path operations refuse to cut is cut
/// as straight pieces ([`cut_straight`]), and an evaluation that requires whole effects fails
/// ([`crate::try_whole_effects`]). One with too many of those pieces fails with [`NotMapped::Behind`]
/// too, so it is left out alone.
fn map_front(path: &PathData, rule: FillRule, map: &FaceMap, affine: Option<Affine>, room: usize) -> Result<(BezPath, FillRule), NotMapped> {
    match map_path(path, map, affine, room) {
        Err(NotMapped::Behind) => {
            let part = path.bounds().and_then(|b| map.mapped_part(b)).ok_or(NotMapped::Behind)?;
            let area = polygons_path([part.as_slice()]);
            let op = craft_pathops::BoolOp::Intersect;
            if let Ok(cut) = craft_pathops::try_boolean(path, rule, &area, FillRule::NonZero, op, craft_pathops::DEFAULT_PRECISION) {
                return map_path(&cut, map, affine, room).map(|mapped| (mapped, FillRule::NonZero));
            }
            crate::note_incomplete_effect();
            let cut = cut_straight(path, part).ok_or(NotMapped::Behind)?;
            map_path(&cut, map, affine, room).map(|mapped| (mapped, rule)).map_err(|_| NotMapped::Behind)
        }
        done => done.map(|mapped| (mapped, rule)),
    }
}

/// The part of `path` inside the convex polygon `window`, which the fill rule of `path` fills: each
/// contour cut into straight pieces ([`straight_pieces`]) and clipped on its own. `None` when there are
/// too many of those pieces.
fn cut_straight(path: &PathData, mut window: Vec<Point>) -> Option<PathData> {
    if lap::turn(&window) < 0.0 {
        window.reverse();
    }
    let pieces = straight_pieces(&path.to_bezpath(), &mut 0)?;
    let cut: Vec<Vec<Point>> = pieces.iter().map(|contour| map_art::clip_convex(contour, &window)).collect();
    Some(polygons_path(cut.iter().map(Vec::as_slice)))
}

/// One path of `polygons`, each a closed contour. Those without corners are left out.
fn polygons_path<'a>(polygons: impl IntoIterator<Item = &'a [Point]>) -> PathData {
    let mut out = BezPath::new();
    for polygon in polygons {
        let Some((&first, rest)) = polygon.split_first() else { continue };
        out.move_to(first);
        rest.iter().for_each(|p| out.line_to(*p));
        out.close_path();
    }
    PathData::from_bezpath(&out)
}

/// Curve `c` through `map`, cut into [`PERSPECTIVE_PIECES`] pieces. A piece that lies in front of
/// the eye while a control point does not is split further ([`piece_to`]). `None` when part of a
/// piece has no page point.
fn cubic_to(out: &mut BezPath, c: CubicBez, map: &FaceMap) -> Option<()> {
    for k in 0..PERSPECTIVE_PIECES {
        let (t0, t1) = (k as f64 / PERSPECTIVE_PIECES as f64, (k + 1) as f64 / PERSPECTIVE_PIECES as f64);
        let s = c.subsegment(t0..t1);
        if !map.maps_curve([s.p0, s.p1, s.p2, s.p3]) {
            return None;
        }
        piece_to(out, s, map, MAX_SPLITS)?;
    }
    Some(())
}

/// How many times [`piece_to`] halves a piece whose control points are behind the eye.
const MAX_SPLITS: usize = 4;

/// Piece `s`, which lies in front of the eye, through `map`: halved until the control points of
/// each half have page points, at most `splits` times, and drawn straight past that.
fn piece_to(out: &mut BezPath, s: CubicBez, map: &FaceMap, splits: usize) -> Option<()> {
    let end = map.to_page(s.p3)?;
    match (map.to_page(s.p1), map.to_page(s.p2)) {
        (Some(c1), Some(c2)) => out.curve_to(c1, c2, end),
        _ if splits == 0 => out.line_to(end),
        _ => {
            let (a, b) = s.subdivide();
            piece_to(out, a, map, splits - 1)?;
            piece_to(out, b, map, splits - 1)?;
        }
    }
    Some(())
}

/// The graphics `graphics` lists for `face`, drawn on caps `caps` (the faces of that end of the
/// object's solids that the viewer sees) through `map`, for an object whose bounds have
/// center `center`: one clipping group of every such graphic, shaded with the first cap's light
/// and material highlight.
/// Pattern tiles keep their colors: the document's pattern draws them. A graphic with a missing
/// symbol draws nothing. `elements` counts the path elements
/// the effect's graphics have drawn so far, after a perspective cuts their curves. Every call
/// for one effect shares `elements` and `symbols`. An error means the element count would pass
/// [`MAX_ELEMENTS`].
pub(super) fn face_art(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    graphics: &[MappedGraphic],
    (face, map): (PlanarFace, &FaceMap),
    center: Point,
    caps: &[&Facet],
    elements: &mut usize,
) -> Result<Option<Node>, ()> {
    let Some(first) = caps.first() else { return Ok(None) };
    let light = first.illumination;
    let highlight = first.highlight.map(|h| h.flat.map(|v| v.clamp(0.0, 1.0) as f32));
    let affine = map.local_affine(center).filter(|_| map.is_affine());
    let mut children = vec![];
    for g in graphics.iter().filter(|g| g.face == face) {
        let Some(Ok(pieces)) = symbols.pieces(&g.symbol) else { continue };
        let Some(bounds) = pieces.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { continue };
        let place = g.placement(bounds, center);
        // Gradients follow the face's map as it is near the graphic's center.
        let middle = place * bounds.center();
        // When the center is at or behind the eye, they follow it near the middle of the part that
        // is in front; a graphic with no part in front is left out.
        let local = map.local_affine(middle).or_else(|| {
            let part = map.mapped_part(place.transform_rect_bbox(bounds))?;
            let sum = part.iter().fold(Point::ZERO, |s, p| s + p.to_vec2());
            map.local_affine(Point::new(sum.x / part.len() as f64, sum.y / part.len() as f64))
        });
        let Some(local) = local else { continue };
        let gradient_map = local * place;
        for piece in pieces.iter() {
            // Each anchor draws at least one element. A perspective cuts curves into more, and
            // straight lines stay one each: the path may take what is left of the limit, and is
            // counted as it is drawn. Past the limit, the face draws nothing.
            let least: usize = piece.path.subpaths.iter().map(|s| s.anchors.len()).sum();
            let before = *elements;
            if before.saturating_add(least) > MAX_ELEMENTS {
                return Err(());
            }
            let placed = piece.path.transformed(place);
            let room = MAX_ELEMENTS - before;
            let (mapped, rule) = match map_front(&placed, piece.rule, map, affine, room) {
                Ok(mapped) => mapped,
                Err(NotMapped::Full) => {
                    worked(room);
                    return Err(());
                }
                Err(NotMapped::Behind) => continue,
            };
            let drawn = mapped.elements().len();
            *elements = before.saturating_add(drawn);
            worked(drawn.saturating_add(crate::revolve::paint_bytes(&piece.paint) / COPIED_BYTES));
            let mut paint = piece.paint.clone();
            vectorcraft_doc::recolor::map_paint(&mut paint, &|c| {
                let mut shown = crate::lighting::lit_rgb(c.to_rgb(), light);
                if let Some(highlight) = highlight {
                    for (v, h) in shown.iter_mut().zip(highlight) {
                        *v = 1.0 - (1.0 - *v) * (1.0 - h);
                    }
                }
                vectorcraft_doc::color::Color::from_display_rgb(shown)
            });
            // A pattern's tiles follow the graphic onto the face, as its gradients do below.
            if let Paint::Pattern { xf, .. } = &mut paint {
                *xf = gradient_map * *xf;
            }
            let mut fill = FillLayer::new(paint);
            fill.opacity = piece.opacity;
            fill.blend = piece.blend;
            let mut appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            appearance.transform_gradients(gradient_map);
            let mut node = Node::path(id, PathData::from_bezpath(&mapped), appearance);
            if let NodeKind::Path { rule: r, .. } = &mut node.kind {
                *r = rule;
            }
            children.push(Arc::new(node));
        }
    }
    if children.is_empty() {
        return Ok(None);
    }
    let mut clip = BezPath::new();
    for cap in caps {
        // A cap's holes are contours of the same path wound against its outline, so turning the
        // whole path keeps them holes under the nonzero rule.
        let mut outline = cap.path().to_bezpath();
        if outline.area() < 0.0 {
            outline = outline.reverse_subpaths();
        }
        clip.extend(outline.iter());
    }
    let clip = Node::path(id, PathData::from_bezpath(&clip), Appearance::default());
    Ok(Some(Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(Node::group(id, children))], clip: true })))
}

/// The graphics on one face of a solid's mesh ([`super::SolidMesh`]): those mapped onto `face`,
/// placed about `center`, or the symbol Map Art maps onto it, and the point each corner of the mesh
/// shows. On a planar face, the points are of the art's plane (document coordinates of the art before
/// its 3D effect, y down) and `center` is the center of the bounds the solids were built with, or for
/// Map Art the center of the face's own. On Extrude & Bevel's side and Revolve's (face
/// [`PlanarFace::Front`] there), the points are of the side unrolled, whose middle `center` is the
/// origin. On a numbered wall or bevel of Extrude & Bevel (Classic) (face [`PlanarFace::Side`]) they
/// are of that surface laid out flat, with `center` its middle.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshGraphics {
    pub face: PlanarFace,
    /// The graphics of the whole effect, on every face: [`mesh_graphics_art`] draws those on
    /// `face`. Every face of one effect carries the same list, so an export reads that effect's
    /// symbols with one reader, within one work limit.
    pub graphics: Vec<MappedGraphic>,
    /// The symbol mapped onto the surface of a 3D (Classic) object, whose `graphics` are empty.
    pub map: Option<MeshMap>,
    pub center: Point,
    /// Are the points in `art` of a side unrolled, and not of the art's plane, where a gradient or
    /// pattern lies ([`super::SolidMesh::paint`])?
    pub unrolled: bool,
    /// One for each position of the mesh.
    pub art: Vec<Point>,
    /// On a planar face, the opacity of the fill or stroke the face is painted with, which the
    /// graphics take too, as the canvas draws them; neither a gradient's stops nor the object's own
    /// opacity is in it. 1 on a side.
    pub opacity: f32,
    /// The opacity of the object the face belongs to, which applies to the face and its graphics
    /// together. On a side, the opacity of the fill or stroke is in it too: the canvas draws the
    /// side's graphics within its surface.
    pub object: f32,
    /// The color adjustments of the object, which [`mesh_graphics_art`] applies to the symbols' art.
    pub recolor: Option<Arc<crate::ColorMap>>,
}

impl MeshGraphics {
    /// The bounds of the art points of the mesh's corners; `None` without corners.
    pub fn art_bounds(&self) -> Option<Rect> {
        points_bounds(&self.art)
    }

    /// The symbols on the face, back to front, each with where its art goes for art of given bounds.
    fn placed(&self) -> impl Iterator<Item = (&str, Placement<'_>)> {
        let graphics = self.graphics.iter().filter(move |g| g.face == self.face).map(|g| (g.symbol.as_str(), Placement::Graphic(g)));
        graphics.chain(self.map.as_ref().and_then(MeshMap::placed).map(|m| (m.symbol.as_str(), Placement::Map(m))))
    }
}

/// How a symbol is placed on a face of a mesh: as a graphic, or by Map Art.
enum Placement<'a> {
    Graphic(&'a MappedGraphic),
    Map(&'a SurfaceMap),
}

impl Placement<'_> {
    /// Where art with bounds `art` goes on `face`.
    fn of(&self, art: Rect, face: &MeshGraphics) -> Affine {
        match self {
            Placement::Graphic(g) => g.placement(art, face.center),
            Placement::Map(m) => m.placement(art, face.center, face.face == PlanarFace::Back),
        }
    }
}

/// The bounds of `points`; `None` without any.
pub(super) fn points_bounds(points: &[Point]) -> Option<Rect> {
    let first = *points.first()?;
    Some(points.iter().fold(Rect::from_points(first, first), |r, p| r.union_pt(*p)))
}

/// The art `graphics` draws on its face, flat in the art's plane or on the side unrolled, unshaded
/// and unclipped: the fills and stroke outlines of each graphic ([`MappedGraphic`]) or of the symbol
/// Map Art maps ([`SurfaceMap`]) at its place, back to front, as one group of objects with id `id`, in the
/// colors that [`MeshGraphics::recolor`] gives. A graphic whose symbol the document of `symbols` does not
/// have, or whose art is past the limits of [`pieces_in`], is left out, as the canvas leaves it out. So are
/// fills and strokes that draw nothing, such as those with no opacity, though they count in the bounds the
/// art is placed by.
/// Every call that shares `symbols` (the pictures of one export) reads each symbol once, within one
/// work limit. `Ok(None)` when nothing is drawn; an error when the graphics' art draws more than
/// [`MAX_ELEMENTS`] path elements together.
pub fn mesh_graphics_art(symbols: &mut SymbolArt<'_>, id: NodeId, graphics: &MeshGraphics) -> Result<Option<Node>, String> {
    let mut children = vec![];
    let mut elements = 0usize;
    for (symbol, placement) in graphics.placed() {
        let Some(Ok(pieces)) = symbols.pieces(symbol) else { continue };
        let Some(bounds) = pieces.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { continue };
        let place = placement.of(bounds, graphics);
        for piece in pieces.iter() {
            elements = elements.saturating_add(drawn_elements(&piece.path, 1));
            if elements > MAX_ELEMENTS {
                return Err("The graphics are too complex: simplify the symbols' art".into());
            }
            if !piece.draws {
                continue;
            }
            let mut paint = piece.paint.clone();
            if let Paint::Pattern { xf, .. } = &mut paint {
                *xf = place * *xf;
            }
            if let Some(map) = &graphics.recolor {
                crate::adjust::recolor_paint(symbols.document(), &mut paint, map);
            }
            let mut fill = FillLayer::new(paint);
            fill.opacity = piece.opacity;
            fill.blend = piece.blend;
            let mut appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            appearance.transform_gradients(place);
            let mut node = Node::path(id, piece.path.transformed(place), appearance);
            if let NodeKind::Path { rule, .. } = &mut node.kind {
                *rule = piece.rule;
            }
            children.push(Arc::new(node));
        }
    }
    Ok((!children.is_empty()).then(|| Node::group(id, children)))
}

/// Which graphics on `graphics`' face, or its mapped symbol, [`mesh_graphics_art`] would draw from
/// `symbols`: for each one, in order, whether its symbol's art was read. The symbols are read as
/// [`mesh_graphics_art`] reads them, within the same work limit, and their art is not placed. With
/// the same `symbols`, faces with the same graphics, center and answer draw the same art.
pub fn mesh_graphics_read(symbols: &mut SymbolArt<'_>, graphics: &MeshGraphics) -> Vec<bool> {
    graphics.placed().map(|(symbol, _)| matches!(symbols.pieces(symbol), Some(Ok(_)))).collect()
}

/// One area of a graphic placed on Revolve's unrolled side surface, cut into straight pieces.
struct Unrolled {
    polygons: Vec<Vec<Point>>,
    /// The bounds of each of `polygons`.
    boxes: Vec<Rect>,
    bounds: Rect,
    rule: FillRule,
    paint: Paint,
    opacity: f32,
    blend: BlendMode,
    /// Where the graphic's art goes on the surface: its gradients and patterns are placed with it.
    place: Affine,
}

/// The areas of `graphics` on `face` (the front, for Revolve's side; Extrude & Bevel's side;
/// Inflate's front or back) placed on the unrolled side surface, or in the art's plane about the
/// center of the object's bounds, cut into straight pieces. A graphic with a missing symbol,
/// or whose art is past the limits of [`pieces_in`], is left out. `None` when the pieces
/// take more than [`MAX_ELEMENTS`] points together.
fn unrolled(symbols: &mut SymbolArt<'_>, graphics: &[MappedGraphic], face: PlanarFace) -> Option<Vec<Unrolled>> {
    let mut pieces = vec![];
    let mut points = 0usize;
    for g in graphics.iter().filter(|g| g.face == face) {
        let Some(Ok(art)) = symbols.pieces(&g.symbol) else { continue };
        let Some(bounds) = art.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b)) else { continue };
        let place = g.placement(bounds, Point::ZERO);
        for piece in art.iter() {
            let placed = place * piece.path.to_bezpath();
            let mut polygons = straight_pieces(&placed, &mut points)?;
            polygons.retain(|p| p.len() >= 3 && p.iter().all(|q| q.is_finite()));
            let boxes: Vec<Rect> =
                polygons.iter().filter_map(|polygon| polygon.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b))).collect();
            let Some(bounds) = boxes.iter().copied().reduce(|a, b| a.union(b)) else { continue };
            worked(crate::revolve::paint_bytes(&piece.paint) / COPIED_BYTES);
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
    }
    Some(pieces)
}

/// The contours of `path` cut into straight pieces within [`SURFACE_TOLERANCE`], adding the points
/// made to `points`. Each curve is cut on its own and the count is checked before the next one, so
/// the work stops at the first curve past [`MAX_ELEMENTS`] points: `None` then, and for a path with
/// a coordinate of a line or a curve farther than [`SURFACE_REACH`] from the origin, which bounds
/// the pieces of one curve and the arithmetic of the cuts at the faces.
fn straight_pieces(path: &BezPath, points: &mut usize) -> Option<Vec<Vec<Point>>> {
    let near = |p: &Point| p.x.abs() <= SURFACE_REACH && p.y.abs() <= SURFACE_REACH;
    let mut polygons: Vec<Vec<Point>> = vec![];
    let mut current: Vec<Point> = vec![];
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    for el in path.elements() {
        if *points > MAX_ELEMENTS {
            return None;
        }
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) if !near(&p) => return None,
            PathEl::MoveTo(p) => {
                polygons.push(std::mem::take(&mut current));
                current.push(p);
                *points += 1;
                (start, last) = (p, p);
            }
            PathEl::LineTo(p) => {
                current.push(p);
                *points += 1;
                last = p;
            }
            PathEl::ClosePath => {
                polygons.push(std::mem::take(&mut current));
                last = start;
            }
            PathEl::QuadTo(a, p) | PathEl::CurveTo(_, a, p) => {
                let first = if let PathEl::CurveTo(b, ..) = *el { b } else { a };
                if ![last, first, a, p].iter().all(near) {
                    return None;
                }
                craft_geom::kurbo::flatten([PathEl::MoveTo(last), *el], SURFACE_TOLERANCE, |cut| {
                    if let PathEl::LineTo(q) = cut {
                        current.push(q);
                        *points += 1;
                    }
                });
                last = p;
            }
        }
    }
    polygons.push(current);
    worked(polygons.iter().map(Vec::len).sum());
    (*points <= MAX_ELEMENTS).then_some(polygons)
}

/// Do the graphics on `face` in parameters `p` (the front of Revolve; Extrude & Bevel's side;
/// Inflate's front or back) fit the limits? Their art, cut into straight
/// pieces on the surface, may take up to [`MAX_ELEMENTS`] points together.
pub(crate) fn validate_surface_symbols(symbols: &mut SymbolArt<'_>, p: &Value, face: PlanarFace) -> Result<(), String> {
    let list = mapped_graphics(p);
    if !list.iter().any(|g| g.face == face) || unrolled(symbols, &list, face).is_some() {
        return Ok(());
    }
    Err("The graphics are too complex: simplify the symbols' art".into())
}

/// A face of a surface that graphics are drawn on ([`surface_art`]): a face of Revolve's swept
/// side, a piece of Extrude & Bevel's walls and bevels, or a piece of Inflate's front or back.
pub(crate) trait SurfaceFace {
    /// Where the face lies on the surface, when it carries graphics and shows the surface's outside
    /// to the viewer.
    fn outer_cell(&self) -> Option<&vectorcraft_three_d::SurfaceCell>;
    /// The outline the face's parts are cut to, when it is not the polygon of its cell's corners:
    /// its curved outline, when its edges along an end are curved, or the outline of a piece cut
    /// from a larger face.
    fn curved(&self) -> Option<Cow<'_, PathData>>;
    /// The cuts near this piece ([`Facet::cuts`]).
    fn cuts(&self) -> &[FacetCut] {
        &[]
    }
    /// The width of the stroke the face is drawn with over the seams between it and its neighbors.
    fn seam(&self) -> f64;
    /// The material's highlight over the face and the parts on it.
    fn highlight(&self) -> Option<vectorcraft_three_d::Highlight>;
    fn rgb_light(&self) -> Option<vectorcraft_three_d::RgbGradient>;
    fn light(&self) -> [f64; 3];
    fn outline_path(&self) -> PathData;
}

impl SurfaceFace for vectorcraft_three_d::Face {
    fn seam(&self) -> f64 {
        crate::revolve::SEAM_WIDTH
    }
    fn highlight(&self) -> Option<vectorcraft_three_d::Highlight> {
        self.highlight
    }
    fn outer_cell(&self) -> Option<&vectorcraft_three_d::SurfaceCell> {
        self.surface.as_ref().filter(|c| c.outward && !self.cap)
    }
    fn curved(&self) -> Option<Cow<'_, PathData>> {
        self.outline.as_ref().map(Cow::Borrowed)
    }
    fn rgb_light(&self) -> Option<vectorcraft_three_d::RgbGradient> {
        self.rgb_gradient
    }
    fn light(&self) -> [f64; 3] {
        self.illumination
    }
    fn outline_path(&self) -> PathData {
        self.path()
    }
}

/// A piece of Extrude & Bevel's side ([`Facet::surface`]).
impl SurfaceFace for Facet {
    fn seam(&self) -> f64 {
        super::seam_width(self)
    }
    fn highlight(&self) -> Option<vectorcraft_three_d::Highlight> {
        self.highlight
    }
    fn outer_cell(&self) -> Option<&vectorcraft_three_d::SurfaceCell> {
        self.surface.as_ref().filter(|c| c.outward)
    }
    fn curved(&self) -> Option<Cow<'_, PathData>> {
        if let Some(outline) = &self.outline {
            return Some(Cow::Borrowed(outline));
        }
        // A piece of a stroke's face cut where it passes through a wall keeps its face's cell.
        let cut = self.surface.as_ref().is_some_and(|c| self.contours.len() != 1 || self.contours.first() != Some(&c.page));
        cut.then(|| Cow::Owned(self.path()))
    }
    fn cuts(&self) -> &[FacetCut] {
        &self.cuts
    }
    fn rgb_light(&self) -> Option<vectorcraft_three_d::RgbGradient> {
        self.rgb_gradient
    }
    fn light(&self) -> [f64; 3] {
        self.illumination
    }
    fn outline_path(&self) -> PathData {
        self.path()
    }
}

/// A piece of Inflate's front or back ([`Facet::membrane`]) that carries graphics on `face` only.
pub(crate) struct OnFace<'a> {
    pub(crate) facet: &'a Facet,
    pub(crate) face: PlanarFace,
}

impl SurfaceFace for OnFace<'_> {
    fn seam(&self) -> f64 {
        super::seam_width(self.facet)
    }
    fn highlight(&self) -> Option<vectorcraft_three_d::Highlight> {
        self.facet.highlight
    }
    fn outer_cell(&self) -> Option<&vectorcraft_three_d::SurfaceCell> {
        self.facet.surface.as_ref().filter(|c| c.outward && self.facet.membrane == Some(self.face))
    }
    fn curved(&self) -> Option<Cow<'_, PathData>> {
        if let Some(outline) = &self.facet.outline {
            return Some(Cow::Borrowed(outline));
        }
        // A piece of a stroke's face cut where it passes through another face keeps its face's
        // cell, and its parts are cut to its own outline.
        let cut = self.facet.surface.as_ref().is_some_and(|c| self.facet.contours.len() != 1 || self.facet.contours.first() != Some(&c.page));
        cut.then(|| Cow::Owned(self.facet.path()))
    }
    fn cuts(&self) -> &[FacetCut] {
        &self.facet.cuts
    }
    fn rgb_light(&self) -> Option<vectorcraft_three_d::RgbGradient> {
        self.facet.rgb_gradient
    }
    fn light(&self) -> [f64; 3] {
        self.facet.illumination
    }
    fn outline_path(&self) -> PathData {
        self.facet.path()
    }
}

/// The face's drawable triangle or quadrilateral cell.
fn drawn_cell<F: SurfaceFace>(face: &F) -> Option<&vectorcraft_three_d::SurfaceCell> {
    face.outer_cell().filter(|cell| cell.uv.len() == cell.page.len() && (3..=4).contains(&cell.uv.len()))
}

/// One of the triangles that a cell is cut into, each with a map of its own.
struct Triangle {
    /// Which of them it is, whether or not the other one is drawn.
    number: usize,
    /// The indices of its corners in the cell.
    corners: [usize; 3],
    /// The map from the unrolled surface onto the page.
    map: Affine,
    /// Its corners on the unrolled surface, wound as [`map_art::clip_convex`] reads its window.
    window: [Point; 3],
    /// Its corners on the page.
    page: Vec<Point>,
}

/// The triangles of `cell` that have an area on the page, in drawing order.
fn triangles(cell: &vectorcraft_three_d::SurfaceCell) -> [Option<Triangle>; 2] {
    let triangles: &[[usize; 3]] = if cell.uv.len() == 3 { &[[0, 1, 2]] } else { &[[0, 1, 2], [0, 2, 3]] };
    let mut drawn = triangles.iter().enumerate().filter_map(|(number, corners)| {
        let pick = |of: &[Point]| corners.iter().map(|k| of.get(*k).copied()).collect::<Option<Vec<Point>>>();
        let (uv, page) = (pick(&cell.uv)?, pick(&cell.page)?);
        if lap::turn(&page) == 0.0 {
            return None;
        }
        Some(Triangle { number, corners: *corners, map: triangle_map(&uv, &page)?, window: counterclockwise(&uv)?, page })
    });
    [drawn.next(), drawn.next()]
}

/// The edges of the cells of `faces`, a surface's faces, for the laps of the art on them. With
/// `mapped`, they hold the maps of the cells too, and the index there of each face that has a cell
/// comes with them.
fn surface_edges<F: SurfaceFace>(faces: &[F], mapped: bool) -> (lap::Edges, Vec<Option<usize>>) {
    let mut edges = lap::Edges::default();
    let add = |face: &F| {
        let cell = drawn_cell(face)?;
        let curved = face.curved();
        let own = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: curved.as_deref(), highlighted: false };
        if !mapped {
            edges.add(own);
            return None;
        }
        let part = |t: Triangle| {
            let place = lap::Place { map: map_art::Mapper::Affine(t.map), paint: t.map };
            lap::Part { number: t.number, uv: t.window.to_vec(), place }
        };
        Some(edges.add_mapped(own, triangles(cell).into_iter().flatten().map(part).collect(), face.cuts()))
    };
    let ids = faces.iter().map(add).collect();
    (edges, ids)
}

/// The pieces of the graphics on a surface, by where they lie on it.
struct Listed {
    pieces: Vec<Unrolled>,
    /// The box of all of them.
    all: Rect,
    /// The pieces whose bounds reach across each of [`SURFACE_BUCKETS`] equal parts of the box's
    /// width.
    buckets: Vec<Vec<usize>>,
    /// For each piece, the last search that came across it.
    seen: Vec<usize>,
    searches: usize,
    /// The pieces looked at in all searches.
    looked: usize,
}

impl Listed {
    /// `None` without pieces.
    fn new(pieces: Vec<Unrolled>) -> Option<Self> {
        let all = pieces.iter().map(|p| p.bounds).reduce(|a, b| a.union(b))?;
        let seen = vec![0; pieces.len()];
        let mut listed = Self { pieces, all, buckets: vec![vec![]; SURFACE_BUCKETS], seen, searches: 0, looked: 0 };
        for (k, p) in listed.pieces.iter().enumerate() {
            let buckets = listed.bucket(p.bounds.x0)..=listed.bucket(p.bounds.x1);
            for b in listed.buckets.get_mut(buckets).into_iter().flatten() {
                b.push(k);
            }
        }
        Some(listed)
    }

    /// The bucket of the surface's x `x`.
    fn bucket(&self, x: f64) -> usize {
        let width = (self.all.width() / SURFACE_BUCKETS as f64).max(1e-9);
        (((x - self.all.x0) / width).floor().max(0.0) as usize).min(SURFACE_BUCKETS - 1)
    }

    /// The pieces whose bounds meet `area`, each once, in the graphics' drawing order.
    fn near(&mut self, area: Rect) -> Vec<usize> {
        if !area.overlaps(self.all) {
            return vec![];
        }
        self.searches += 1;
        let mut near = vec![];
        for b in self.buckets.get(self.bucket(area.x0)..=self.bucket(area.x1)).into_iter().flatten() {
            self.looked = self.looked.saturating_add(b.len());
            for &k in b {
                let Some(slot) = self.seen.get_mut(k) else { continue };
                if *slot != self.searches {
                    *slot = self.searches;
                    near.push(k);
                }
            }
        }
        near.retain(|k| self.pieces.get(*k).is_some_and(|p| p.bounds.overlaps(area)));
        near.sort_unstable();
        near
    }

    /// Does one of the pieces need a patch on a face with these strips? No past the limits of `work`,
    /// where each piece looked at counts as a point cut.
    fn take_patch(&mut self, strips: &lap::Strips, work: &mut lap::PatchWork) -> bool {
        let looked = self.looked;
        let near = self.near(strips.area);
        work.cut(self.looked.saturating_sub(looked)).is_some()
            && near.into_iter().any(|k| self.pieces.get(k).is_some_and(|piece| strips.take(piece, work)))
    }
}

/// What the parts of the graphics on one surface have taken, against its limits.
#[derive(Default)]
struct Spent {
    /// The points drawn, against [`MAX_SURFACE_POINTS`].
    drawn: usize,
    /// The points cut, against [`MAX_SURFACE_CUTS`].
    cut_points: usize,
    /// The steps of the sweeps ([`lap::charge_sweep`]).
    clear_work: usize,
    patches: lap::PatchWork,
}

impl Spent {
    /// Count `points` points drawn. `None` past the limit.
    fn draw(&mut self, points: usize) -> Option<()> {
        self.drawn = self.drawn.saturating_add(points);
        (self.drawn <= MAX_SURFACE_POINTS).then_some(())
    }
}

/// What the art on one triangle of a face is cut to.
struct TriangleCuts<'a> {
    map: Affine,
    /// The triangle on the unrolled surface.
    own: &'a [Point],
    /// The windows that an opaque part is cut to, and one that lies under clear art. `None` where the
    /// outline that goes with it is missing.
    windows: [Option<&'a [Point]>; 2],
    /// The box of all of those.
    reach: Rect,
    /// The part of the face's outline on the triangle's side of the diagonal, when its parts are cut
    /// to one, and the same outlines with the strips of the two windows.
    exact_rim: Option<PathData>,
    rims: [Option<PathData>; 2],
}

impl TriangleCuts<'_> {
    /// The part of `piece` on the triangle, drawn on the page, and the rule to fill it under. `level`
    /// says which of the windows an opaque piece takes. An empty path where nothing of the piece falls
    /// on the triangle, and `None` past the limits.
    fn part(&self, piece: &Unrolled, level: Option<usize>, spent: &mut Spent) -> Option<(PathData, FillRule)> {
        let window = level.and_then(|l| self.windows.get(l).copied().flatten()).unwrap_or(self.own);
        let rim = level.and_then(|l| self.rims.get(l)).and_then(Option::as_ref).or(self.exact_rim.as_ref());
        // Each contour is cut only where its own bounds reach the triangle. Each bounds test counts as
        // one point cut, whether or not the contour reaches it.
        spent.cut_points = spent.cut_points.saturating_add(piece.boxes.len());
        if spent.cut_points > MAX_SURFACE_CUTS {
            return None;
        }
        let mut contours = vec![];
        let mut points = 0usize;
        for (polygon, _) in piece.polygons.iter().zip(&piece.boxes).filter(|(_, b)| b.overlaps(self.reach)) {
            spent.cut_points = spent.cut_points.saturating_add(polygon.len());
            if spent.cut_points > MAX_SURFACE_CUTS {
                return None;
            }
            let cut = map_art::clip_convex(polygon, window);
            if !cut.is_empty() {
                points = points.saturating_add(cut.len());
                contours.push(cut);
            }
        }
        spent.draw(points)?;
        let cuts = vec![lap::Cuts { contours, window, own: self.own }];
        let work = (&mut spent.cut_points, &mut spent.clear_work);
        let (path, rule) = lap::part(cuts, &|_, q| self.map * q, piece.rule, (rim, self.exact_rim.as_ref()), work)?;
        let path = PathData::from_bezpath(&path);
        spent.draw(anchors(&path).saturating_sub(points))?;
        Some((path, rule))
    }
}

/// The parts of the graphics on `face` of `graphics` (the front of Revolve; Extrude & Bevel's side;
/// Inflate's front or back) that fall on each of `faces`, a surface's faces in drawing order, for
/// an object with id `id`: for each face, the nodes to draw right after it. Only faces of the
/// surface that show their outside to the viewer carry a part, so a graphic narrows toward the
/// silhouette, is hidden past it and is covered by the nearer faces drawn after it.
/// `shade` gives the paint of a solid color on a face, as the surface under it is shaded; the
/// colors of gradients and patterns are multiplied by the face's light. A graphic with a missing
/// symbol, or one whose art is past its limits, draws nothing. `None` past
/// [`MAX_ELEMENTS`] points together before they are cut at the faces, [`MAX_SURFACE_POINTS`]
/// after, [`MAX_SURFACE_CUTS`] points cut, or when the copies of their paints in the parts take
/// `copies`, the bytes of the copies of the object's graphics so far, past Revolve's budget for
/// them: commands refuse such graphics, and a loaded file draws the surface without them.
/// The effect shares `symbols` across its surfaces.
///
/// With `layered`, for a surface whose paint [`layers::takes_layers`], the pieces from the first one on
/// that is not opaque go on layers over all of the faces ([`layers::Plan`]), and the other ones right
/// after their faces.
pub(crate) fn surface_art<F: SurfaceFace>(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    (graphics, face): (&[MappedGraphic], PlanarFace),
    faces: &[F],
    shade: &dyn Fn(&F, vectorcraft_doc::color::Color) -> Paint,
    copies: &mut usize,
    layered: bool,
) -> Option<SurfaceArt> {
    surface_art_over(symbols, id, (graphics, face), faces, shade, copies, layered.then_some(0))
}

/// [`surface_art`] over the `below` layers of art that `faces` have already, and without layers of its own
/// when that is `None`. The limits on layers count both.
pub(crate) fn surface_art_over<F: SurfaceFace>(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    (graphics, face): (&[MappedGraphic], PlanarFace),
    faces: &[F],
    shade: &dyn Fn(&F, vectorcraft_doc::color::Color) -> Paint,
    copies: &mut usize,
    below: Option<usize>,
) -> Option<SurfaceArt> {
    let Some(mut listed) = Listed::new(unrolled(symbols, graphics, face)?) else { return Some(SurfaceArt::default()) };
    let overlapping = || layers::overlapping(&faces.iter().filter(|face| drawn_cell(*face).is_some()).map(outline).collect::<Vec<_>>());
    let plan = below.and_then(|below| layers::Plan::of(&mut listed.pieces, (faces.len(), below), symbols.document(), &overlapping));
    let mut spent = Spent { patches: lap::PatchWork::with_paints(symbols.tint_bytes), ..Spent::default() };
    let out = draw_surface_parts((&mut listed, plan.as_ref()), id, faces, shade, copies, &mut spent);
    symbols.tint_bytes = spent.patches.paints();
    out.map(SurfaceArt::drawn)
}

/// The parts of [`surface_art`] on each face, all of them drawn right after it.
#[cfg(test)]
pub(crate) fn surface_parts<F: SurfaceFace>(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    on: (&[MappedGraphic], PlanarFace),
    faces: &[F],
    shade: &dyn Fn(&F, vectorcraft_doc::color::Color) -> Paint,
    copies: &mut usize,
) -> Option<Vec<Vec<Arc<Node>>>> {
    let art = surface_art(symbols, id, on, faces, shade, copies, false)?;
    Some(if art.is_empty() { vec![vec![]; faces.len()] } else { art.parts })
}

/// The drawn outline of `face`.
pub(crate) fn outline<F: SurfaceFace>(face: &F) -> Outline {
    Outline::new(face.outline_path(), face.seam())
}

/// The [`surface_art`] of the pieces in `listed`, drawn as the plan that comes with them says, with what
/// it takes and the tints on it counted in `spent`.
fn draw_surface_parts<F: SurfaceFace>(
    (listed, plan): (&mut Listed, Option<&layers::Plan>),
    id: NodeId,
    faces: &[F],
    shade: &dyn Fn(&F, vectorcraft_doc::color::Color) -> Paint,
    copies: &mut usize,
    spent: &mut Spent,
) -> Option<SurfaceArt> {
    let mut out = SurfaceArt::on(faces.len());
    out.add_layers(plan);
    let copied = *copies;
    let clear = plan.is_none() && !listed.pieces.iter().all(takes_lap);
    let (edges, ids) = surface_edges(faces, listed.pieces.iter().any(takes_lap));
    for (index, (face, at)) in faces.iter().zip(ids).enumerate() {
        let Some(cell) = drawn_cell(face) else { continue };
        let curved = face.curved();
        // How far an opaque part reaches, and one under clear art. Over layers the highlight of the
        // material is not on the faces.
        let highlighted = !out.lifts() && crate::lighting::shows_highlight(face.highlight());
        let reaching = edges.reach(lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: curved.as_deref(), highlighted }, face.seam());
        let laps = lap::Laps::of(face.seam(), highlighted, &reaching);
        let at = at.filter(|_| !spent.patches.spent());
        let strips = at.and_then(|at| edges.strips(at, laps[0].with_diagonal(reaching[0].diagonal)));
        let patched = at.filter(|_| strips.is_some_and(|strips| listed.take_patch(&strips, &mut spent.patches)));
        let mapped = triangles(cell);
        let split = mapped.get(1).is_some_and(Option::is_some);
        for (half, Triangle { number, corners, map, window, page }) in mapped.into_iter().flatten().enumerate() {
            // A face along an end cap's ring has that edge curved on the page: its parts are cut
            // from a larger triangle and then to the face's own outline, so they reach the curve
            // where the graphic runs past the end of the profile. Two drawable triangles split
            // the outline along the diagonal from corner 0 to corner 2.
            let window = if curved.is_some() { grown(window, 3.0) } else { window };
            let own = corners.iter().find(|k| **k != 0 && **k != 2).and_then(|k| cell.page.get(*k)).filter(|_| split);
            let diagonal = own.zip(cell.page.first().zip(cell.page.get(2))).map(|(own, (a, b))| (*a, *b, *own));
            // An opaque part takes the part of the lapped face on the triangle's side of the
            // diagonal, and the second triangle's reach past it, over the first one's.
            let past = |lap: f64| if half > 0 { lap.min(lap::thickness(&page) / 2.0) } else { 0.0 };
            let windows = reaching.each_ref().map(|reach| {
                let part = match (&reach.page, diagonal) {
                    _ if curved.is_some() => None,
                    (Some(face), Some(line)) => Some(lap::beside(face, lap::moved(line, past(reach.diagonal)))),
                    (Some(face), None) => Some(face.clone()),
                    (None, _) => reach.triangle(&cell.page, corners, past(reach.diagonal)),
                };
                let back = map.inverse();
                let mut lapped: Vec<Point> = part.into_iter().flatten().map(|p| back * p).collect();
                if lap::turn(&lapped) < 0.0 {
                    lapped.reverse();
                }
                if lapped.len() >= 3 && lapped.iter().all(|p| p.is_finite()) {
                    lapped
                } else if curved.is_some() && reach.most() > 0.0 {
                    reaching_laps(window, map, reach)
                } else {
                    window.to_vec()
                }
            });
            // The pieces are looked up over the whole of the windows they are cut to.
            let Some(reach) = windows.iter().flatten().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { continue };
            let patches = patched.and_then(|at| {
                let [alone, under] = &reaching;
                let alone = laps[0].with_diagonal(past(alone.diagonal));
                let under = laps[1].with_diagonal(past(under.diagonal));
                edges.patches(at, Some(number), [Some(alone), clear.then_some(under)], &mut spent.patches)
            });
            let on_patches = || patches.iter().flatten().flatten();
            let mut numbers = listed.near(on_patches().map(lap::Patch::bounds).fold(reach, |a, b| a.union(b)));
            let on = |piece: &Unrolled| piece.bounds.overlaps(reach) || on_patches().any(|patch| patch.meets(piece.bounds));
            numbers.retain(|k| listed.pieces.get(*k).is_some_and(on));
            let near = planned_levels(&listed.pieces, &numbers, plan, 0);
            if near.is_empty() {
                continue;
            }
            let on_patch =
                patches.as_ref().and_then(|both| lap::patched(both.each_ref().map(Option::as_ref), near.iter().copied(), &mut spent.patches));
            // The part of an outline on the triangle's side of the diagonal, `lap` past it.
            let half_of = |outline: &PathData, lap: f64| match diagonal {
                Some(line) => {
                    use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean};

                    let side = side_of(lap::moved(line, past(lap)));
                    try_boolean(outline, FillRule::NonZero, &side, FillRule::NonZero, BoolOp::Intersect, DEFAULT_PRECISION).ok()
                }
                None => Some(outline.clone()),
            };
            let exact_rim = curved.as_deref().map(|outline| half_of(outline, 0.0).unwrap_or_default());
            let used = [0, 1].map(|level| on_patch.is_none() && near.iter().any(|(_, l)| *l == Some(level)));
            let mut rims = [None, None];
            // Whether the windows need no outline, or have one.
            let mut kept = [true, true];
            for ((rim, kept), (reach, used)) in rims.iter_mut().zip(&mut kept).zip(reaching.iter().zip(used)) {
                if used
                    && (reach.page.is_some() || !reach.curves.is_empty())
                    && let Some(outline) = lap::with_strips(curved.as_deref(), &cell.page, reach)
                    // With nothing moved, `exact_rim` is the cut.
                    && (past(reach.diagonal) > 0.0 || curved.as_deref() != Some(&outline))
                {
                    // The cut along the diagonal counts as a sweep of the outline and four corners.
                    if diagonal.is_none() || lap::charge_sweep(anchors(&outline).saturating_add(4), &mut spent.clear_work) {
                        *rim = half_of(&outline, reach.diagonal);
                    }
                    *kept = rim.is_some();
                }
            }
            let [alone, under] = &windows;
            let windows = [kept[0].then_some(alone.as_slice()), kept[1].then_some(under.as_slice())];
            let cuts = TriangleCuts { map, own: &window, windows, reach, exact_rim, rims };
            let mut on_patch = on_patch.unwrap_or_default().into_iter();
            for ((piece, level), k) in near.into_iter().zip(numbers) {
                let reaches = level.and_then(|l| reaching.get(l)).map_or(0.0, |reach| reach.most().max(past(reach.diagonal)));
                let (shown, reaches) = match on_patch.next().flatten() {
                    Some(shown) => (shown, reaches.max(laps[0].own)),
                    None => (lap::Shown::from(cuts.part(piece, level, spent)?), reaches),
                };
                spent.draw(shown.own)?;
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
                    node: Arc::new(surface_piece(id, piece, (path, rule), (map, reaches), face, shade)),
                };
                out.draw(plan.and_then(|plan| plan.layer(k)), shown.parts(map).map(part));
            }
        }
    }
    let copied = copies.saturating_sub(copied) / COPIED_BYTES;
    worked(faces.len().saturating_add(listed.looked).saturating_add(spent.cut_points).saturating_add(spent.drawn).saturating_add(copied));
    Some(out)
}

/// The node of the part `path` (on the page, filled under `rule`) of `piece`, which `map` takes
/// from the unrolled surface onto `face`, and which reaches at most `over` points past the edges of
/// the face.
fn surface_piece<F: SurfaceFace>(
    id: NodeId,
    piece: &Unrolled,
    (path, rule): (PathData, FillRule),
    (map, over): (Affine, f64),
    face: &F,
    shade: &dyn Fn(&F, vectorcraft_doc::color::Color) -> Paint,
) -> Node {
    let gradient_map = map * piece.place;
    // Under several lights a face's light varies across it in each channel: a solid color draws
    // as the face's own lit art in that color, clipped to the part. That art reaches as far past
    // the face as the part does, its corners included.
    if let (Some(c), Some(light)) = (piece.paint.color().filter(|_| matches!(piece.paint, Paint::Solid { .. })), face.rgb_light()) {
        let seam = (4.0 * over).max(crate::revolve::SEAM_WIDTH);
        let lit = crate::lighting::rgb_gradient_art(id, &face.outline_path(), &Paint::solid(c), light, seam);
        let mut clip = Node::path(id, path, Appearance::default());
        if let NodeKind::Path { rule: r, .. } = &mut clip.kind {
            *r = rule;
        }
        let mut group = Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(lit)], clip: true });
        group.opacity = piece.opacity;
        group.blend = piece.blend;
        return group;
    }
    let mut paint = piece.paint.clone();
    if let Paint::Pattern { xf, .. } = &mut paint {
        *xf = gradient_map * *xf;
    }
    let solid = paint.color().filter(|_| matches!(paint, Paint::Solid { .. }));
    let mut fill = FillLayer::new(paint);
    fill.opacity = piece.opacity;
    fill.blend = piece.blend;
    let mut appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
    appearance.transform_gradients(gradient_map);
    for item in appearance.items.iter_mut() {
        if let AppearanceItem::Fill(f) = item {
            match solid {
                Some(c) => f.paint = shade(face, c),
                None => {
                    vectorcraft_doc::recolor::map_paint(&mut f.paint, &|c| crate::lighting::shade(c, face.light()));
                }
            }
        }
    }
    let mut node = Node::path(id, path, appearance);
    if let NodeKind::Path { rule: r, .. } = &mut node.kind {
        *r = rule;
    }
    node
}

/// Does each part of `piece` reach over the parts on the faces beside its own ([`lap`])? Only an
/// opaque part does: the overlap of a transparent one, of one whose gradient has a stop or a
/// freeform point that is not fully opaque, or of a pattern, whose tile may hold transparent art,
/// would show.
fn takes_lap(piece: &Unrolled) -> bool {
    let clear = match &piece.paint {
        Paint::Gradient(g) => {
            g.gradient.stops.iter().any(|s| s.opacity < 1.0) || g.freeform.as_ref().is_some_and(|f| f.points.iter().any(|p| p.opacity < 1.0))
        }
        Paint::Pattern { .. } => true,
        _ => false,
    };
    piece.opacity >= 1.0 && piece.blend == BlendMode::Normal && !clear
}

/// `near`, the pieces near a face in drawing order, each with the lap it takes ([`takes_lap`]): 0 for
/// an opaque piece on its own, 1 for one under art that is not opaque, and `None` for the others.
fn levels(near: Vec<&Unrolled>) -> Vec<(&Unrolled, Option<usize>)> {
    // The pieces before the last one that is not opaque lie under clear art.
    let clear = near.iter().rposition(|piece| !takes_lap(piece));
    let under = |place: usize| usize::from(clear.is_some_and(|c| place < c));
    near.into_iter().enumerate().map(|(place, piece)| (piece, takes_lap(piece).then(|| under(place)))).collect()
}

/// The pieces `near` of `pieces`, each with the lap it takes on a face: [`levels`] without a plan. With
/// one, 0 for a piece drawn right after the face, `on_layers` for one on a layer, and `None` for one whose
/// parts end at the edges ([`layers::Plan::laps`]).
fn planned_levels<'p>(pieces: &'p [Unrolled], near: &[usize], plan: Option<&layers::Plan>, on_layers: usize) -> Vec<(&'p Unrolled, Option<usize>)> {
    let near = near.iter().filter_map(|k| Some((*k, pieces.get(*k)?)));
    let Some(plan) = plan else { return levels(near.map(|(_, piece)| piece).collect()) };
    near.map(|(k, piece)| (piece, plan.laps(k).then(|| if plan.layer(k).is_some() { on_layers } else { 0 }))).collect()
}

/// Counts the copies of the paint of `piece` and of its `coverage` in one of its parts. A part with a
/// coverage has a stroke in the paint of `piece` too. `false` when they take `copies` past the allowance.
fn copies_paints(copies: &mut usize, piece: &Unrolled, coverage: Option<&Paint>) -> bool {
    let rim = coverage.map(|_| &piece.paint);
    std::iter::once(&piece.paint).chain(rim).chain(coverage).all(|paint| crate::revolve::paint_copies_add(copies, 1, paint))
}

/// A region far larger than the face on the side of the line through `a` and `b` that `toward` is
/// on: a rectangle with one edge along the line, reaching a thousand times the line's length past
/// its ends and away from it.
fn side_of((a, b, toward): (Point, Point, Point)) -> PathData {
    let along = b - a;
    let mut across = Vec2::new(-along.y, along.x);
    if across.dot(toward - a) < 0.0 {
        across = -across;
    }
    let (far, wide) = (across * 1000.0, along * 1000.0);
    let mut out = BezPath::new();
    out.move_to(a - wide);
    out.line_to(b + wide);
    out.line_to(b + wide + far);
    out.line_to(a - wide + far);
    out.close_path();
    PathData::from_bezpath(&out)
}

/// The triangle's window grown to reach the laps along its face's shared edges.
fn reaching_laps(window: [Point; 3], map: Affine, reach: &lap::Reach) -> Vec<Point> {
    let mut page = window.map(|p| map * p);
    let reversed = lap::turn(&page) < 0.0;
    if reversed {
        page.reverse();
    }
    let mut extra = reach.most();
    for (curve, past) in &reach.curves {
        craft_geom::kurbo::flatten(curve.iter(), SURFACE_TOLERANCE, |el| {
            if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                extra = extra.max(map_art::beyond(&page, p, &|_, _| true) + past.lap + 2.0 * SURFACE_TOLERANCE);
            }
        });
    }
    let back = map.inverse();
    let mut grown = map_art::grown_window(&page, extra, &|_, _| true);
    if reversed {
        grown.reverse();
    }
    grown.iter_mut().for_each(|p| *p = back * *p);
    if grown.len() == window.len() && grown.iter().all(|p| p.is_finite()) { grown } else { window.to_vec() }
}

/// Triangle `t` scaled by `factor` about its centroid, wound as it was.
fn grown(t: [Point; 3], factor: f64) -> [Point; 3] {
    let c = Point::new((t[0].x + t[1].x + t[2].x) / 3.0, (t[0].y + t[1].y + t[2].y) / 3.0);
    t.map(|p| c + (p - c) * factor)
}

/// The affine map that takes the corners `from` of a triangle onto `to`. `None` for a triangle
/// with no area or a map that is not finite.
fn triangle_map(from: &[Point], to: &[Point]) -> Option<Affine> {
    let ([u0, u1, u2], [p0, p1, p2]) = (<[Point; 3]>::try_from(from).ok()?, <[Point; 3]>::try_from(to).ok()?);
    let (a, b) = (u1 - u0, u2 - u0);
    let det = a.x * b.y - b.x * a.y;
    if det.abs() <= 1e-12 * (a.hypot2() + b.hypot2()).max(1e-300) {
        return None;
    }
    let (c, d) = (p1 - p0, p2 - p0);
    let m = [(c.x * b.y - d.x * a.y) / det, (c.y * b.y - d.y * a.y) / det, (d.x * a.x - c.x * b.x) / det, (d.y * a.x - c.y * b.x) / det];
    let xf = Affine::new([m[0], m[1], m[2], m[3], p0.x - m[0] * u0.x - m[2] * u0.y, p0.y - m[1] * u0.x - m[3] * u0.y]);
    xf.as_coeffs().iter().all(|v| v.is_finite()).then_some(xf)
}

/// Triangle `t` wound counterclockwise (y up), as [`map_art::clip_convex`] reads its window. `None` without
/// three corners.
fn counterclockwise(t: &[Point]) -> Option<[Point; 3]> {
    let [a, b, c] = <[Point; 3]>::try_from(t).ok()?;
    Some(if (b - a).cross(c - a) < 0.0 { [a, c, b] } else { [a, b, c] })
}

/// Does symbol `name` of `doc` draw anything as a graphic?
pub(super) fn draws_art(doc: &Document, name: &str) -> bool {
    SymbolArt::new(Some(doc)).pieces(name).is_some_and(|read| read.is_ok_and(|pieces| pieces.iter().any(|p| p.draws)))
}

/// The bounds of the art symbol `name` of `doc` draws as a graphic, in the symbol's coordinates.
pub(super) fn art_bounds(doc: &Document, name: &str) -> Option<Rect> {
    SymbolArt::new(Some(doc)).pieces(name)?.ok()?.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(b))
}

/// Where a 3D object's graphics are drawn: the bounds its solids are built with (the graphics'
/// offsets are from their center), the maps of its front and back faces, when it has them, and
/// the visible part of its side unrolled, when it has graphics there, and for Inflate the pieces of
/// its puffed faces the viewer sees.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphicFrame {
    pub bounds: Rect,
    front: Option<FaceMap>,
    back: Option<FaceMap>,
    side: Option<SideFrame>,
    membrane: Option<MembraneFrame>,
}

/// Does triangle `t` hold point `q`, its edges included?
fn in_triangle(t: &[Point; 3], q: Point) -> bool {
    let side = |a: Point, b: Point| (b - a).cross(q - a);
    let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
    s.iter().all(|v| *v >= -1e-9) || s.iter().all(|v| *v <= 1e-9)
}

/// The pieces of Extrude & Bevel's side that show their outside to the viewer, as the graphics are
/// drawn on them ([`surface_art`]): each piece's corners on the side unrolled and on the page, the
/// outline its parts are cut to when that is not the polygon of its corners, and its depth (larger
/// is nearer).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SideFrame {
    pieces: Vec<SidePiece>,
}

#[derive(Clone, Debug, PartialEq)]
struct SidePiece {
    uv: Vec<Point>,
    page: Vec<Point>,
    outline: Option<BezPath>,
    depth: f64,
}

impl SideFrame {
    /// The pieces of `facets` that carry where they lie on the side unrolled and show its outside.
    pub(super) fn of(facets: &[Facet]) -> Self {
        let pieces = facets
            .iter()
            .filter_map(|f| {
                let cell = f.outer_cell().filter(|c| c.uv.len() == c.page.len() && (3..=4).contains(&c.uv.len()))?;
                let outline = f.curved().map(|o| o.to_bezpath());
                Some(SidePiece { uv: cell.uv.clone(), page: cell.page.clone(), outline, depth: f.depth })
            })
            .collect();
        Self { pieces }
    }

    /// Point `p` of the side unrolled mapped onto the page, or with `from_page` a page point mapped
    /// onto the side unrolled, through the nearest piece whose drawn part holds it: within the
    /// triangle of its corners on the same side of its diagonal from corner 0 to corner 2, grown and
    /// cut to its outline as [`surface_art`] cuts the parts. `None` when no piece holds it.
    fn map(&self, p: Point, from_page: bool) -> Option<Point> {
        let mut best: Option<(Point, f64)> = None;
        for piece in &self.pieces {
            let (from, to) = if from_page { (&piece.page, &piece.uv) } else { (&piece.uv, &piece.page) };
            let triangles: &[[usize; 3]] = if from.len() == 3 { &[[0, 1, 2]] } else { &[[0, 1, 2], [0, 2, 3]] };
            for corners in triangles {
                let pick = |of: &[Point]| Some([*of.get(corners[0])?, *of.get(corners[1])?, *of.get(corners[2])?]);
                let (Some(a), Some(b)) = (pick(from), pick(to)) else { continue };
                let window = if piece.outline.is_some() { grown(a, 3.0) } else { a };
                if !in_triangle(&window, p) {
                    continue;
                }
                // A four-cornered piece's two triangles meet along its diagonal: each holds its side.
                if triangles.len() == 2
                    && let (Some(&d0), Some(&d2), Some(&own)) = (from.first(), from.get(2), from.get(if corners[1] == 1 { 1 } else { 3 }))
                {
                    let across = |q: Point| (d2 - d0).cross(q - d0);
                    if across(p) * across(own) < 0.0 {
                        continue;
                    }
                }
                let Some(q) = triangle_map(&a, &b).map(|m| m * p).filter(|q| q.is_finite()) else { continue };
                let on_page = if from_page { p } else { q };
                if piece.outline.as_ref().is_some_and(|o| !o.contains(on_page)) {
                    continue;
                }
                if best.is_none_or(|(_, depth)| piece.depth > depth) {
                    best = Some((q, piece.depth));
                }
            }
        }
        best.map(|(q, _)| q)
    }
}

/// The pieces of Inflate's front and puffed back that show their outside to the viewer, as the
/// graphics are drawn on them ([`surface_art`]): each piece's face, its corners in the art's plane
/// (offsets from the center of the object's bounds) and on the page, its depth (larger is nearer)
/// and its plane, for its depth at a point of the page. The other facets the viewer sees (the
/// sides, and pieces that show the surface's inside) are kept as `covers`, for where they hide
/// a piece.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MembraneFrame {
    pieces: Vec<MembranePiece>,
    covers: Vec<Cover>,
}

/// A facet that can hide a piece of Inflate's front or back: its contours on the page (nonzero
/// winding), its depth, its plane and its place among the solid's facets.
#[derive(Clone, Debug, PartialEq)]
struct Cover {
    contours: Vec<Vec<Point>>,
    depth: f64,
    plane: Option<DepthPlane>,
    index: usize,
}

impl Cover {
    /// Does the facet hold page point `p`?
    fn holds(&self, p: Point) -> bool {
        let mut winding = 0i32;
        for c in &self.contours {
            for (a, b) in c.iter().zip(c.iter().cycle().skip(1)).take(c.len()) {
                let side = (*b - *a).cross(p - *a);
                if a.y <= p.y && b.y > p.y && side > 0.0 {
                    winding += 1;
                } else if a.y > p.y && b.y <= p.y && side < 0.0 {
                    winding -= 1;
                }
            }
        }
        winding != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MembranePiece {
    face: PlanarFace,
    uv: [Point; 3],
    page: [Point; 3],
    depth: f64,
    plane: Option<DepthPlane>,
    /// The piece's place among the solid's facets: of two facets drawn last, the later one is drawn
    /// over the other.
    index: usize,
}

impl MembranePiece {
    /// The piece's depth at page point `p`: its plane's depth there, or its own depth when it has
    /// no plane or the plane gives none.
    fn depth_at(&self, p: Point) -> f64 {
        self.plane.and_then(|plane| plane.depth_at(p)).unwrap_or(self.depth)
    }
}

impl MembraneFrame {
    /// The pieces of `facets` that carry where they lie in the art's plane and show the outside of
    /// Inflate's front or back, and the other facets not turned away from the viewer as covers.
    pub(super) fn of<'a>(facets: impl IntoIterator<Item = &'a Facet>) -> Self {
        let (mut pieces, mut covers) = (Vec::new(), Vec::new());
        for (index, f) in facets.into_iter().enumerate() {
            let piece = f.membrane.zip(f.surface.as_ref().filter(|c| c.outward)).and_then(|(face, cell)| {
                let uv = <[Point; 3]>::try_from(cell.uv.as_slice()).ok()?;
                let page = <[Point; 3]>::try_from(cell.page.as_slice()).ok()?;
                Some(MembranePiece { face, uv, page, depth: f.depth, plane: f.plane, index })
            });
            match piece {
                Some(piece) => pieces.push(piece),
                None if !f.away => covers.push(Cover { contours: f.contours.clone(), depth: f.depth, plane: f.plane, index }),
                None => {}
            }
        }
        Self { pieces, covers }
    }

    /// Point `p` of `face` in the art's plane mapped onto the page, or with `from_page` a page point
    /// mapped into the art's plane, through the piece of that face that holds it and is nearest at
    /// that point of the page. `None` when no piece the viewer sees holds it, or when another nearer
    /// piece, of either face, or a nearer cover hides that point of the page.
    fn map(&self, face: PlanarFace, p: Point, from_page: bool) -> Option<Point> {
        let inside = in_triangle;
        let mut best: Option<(Point, f64, &MembranePiece)> = None;
        for piece in self.pieces.iter().filter(|piece| piece.face == face) {
            let (from, to) = if from_page { (&piece.page, &piece.uv) } else { (&piece.uv, &piece.page) };
            if !inside(from, p) {
                continue;
            }
            let Some(q) = triangle_map(from, to).map(|m| m * p).filter(|q| q.is_finite()) else { continue };
            let depth = piece.depth_at(if from_page { p } else { q });
            // A piece drawn last is drawn over every other one, and the later of two drawn last is
            // drawn over the other, whatever their planes' depths.
            let over = |(_, nearest, other): (Point, f64, &MembranePiece)| match (piece.depth == f64::MAX, other.depth == f64::MAX) {
                (true, true) => piece.index > other.index,
                (true, false) => true,
                (false, true) => false,
                (false, false) => depth > nearest,
            };
            if best.is_none_or(over) {
                best = Some((q, depth, piece));
            }
        }
        let (q, depth, shown) = best?;
        let at = if from_page { p } else { q };
        // A facet drawn last (depth `f64::MAX`) is drawn over every other one, and over another
        // drawn last before it. Otherwise, where the front, the back and the sides meet, they give
        // the same depth there, and only a facet clearly nearer covers.
        let hides = |raw: f64, there: f64, index: usize| match (raw == f64::MAX, shown.depth == f64::MAX) {
            (true, true) => index > shown.index,
            (true, false) => true,
            (false, true) => false,
            (false, false) => there > depth + 1e-6 * depth.abs().max(1.0),
        };
        let covered = self
            .pieces
            .iter()
            .filter(|piece| !std::ptr::eq(*piece, shown))
            .any(|piece| inside(&piece.page, at) && hides(piece.depth, piece.depth_at(at), piece.index))
            || self.covers.iter().any(|c| c.holds(at) && hides(c.depth, c.plane.and_then(|plane| plane.depth_at(at)).unwrap_or(c.depth), c.index));
        (!covered).then_some(q)
    }
}

impl GraphicFrame {
    pub(super) fn new(bounds: Rect, front: Option<FaceMap>, back: Option<FaceMap>) -> Self {
        Self { bounds, front, back, side: None, membrane: None }
    }

    /// The frame with the visible part of the side `side`, for its graphics' handles.
    pub(super) fn with_side(self, side: SideFrame) -> Self {
        Self { side: Some(side), ..self }
    }

    /// The frame of an Inflate object built about `bounds`, whose graphics are drawn on the pieces
    /// of `membrane`.
    pub(super) fn inflated(bounds: Rect, membrane: MembraneFrame) -> Self {
        Self { bounds, front: None, back: None, side: None, membrane: Some(membrane) }
    }

    pub fn map(&self, face: PlanarFace) -> Option<&FaceMap> {
        match face {
            PlanarFace::Front => self.front.as_ref(),
            PlanarFace::Back => self.back.as_ref(),
            PlanarFace::Side => None,
        }
    }

    /// Does the object have `face`, with some of it turned toward the viewer?
    pub(super) fn shows(&self, face: PlanarFace) -> bool {
        if face == PlanarFace::Side {
            return self.side.as_ref().is_some_and(|s| !s.pieces.is_empty());
        }
        match &self.membrane {
            Some(membrane) => membrane.pieces.iter().any(|p| p.face == face),
            None => self.map(face).is_some_and(|m| m.visible),
        }
    }

    /// The point of `face`'s plane that offset `(x, y)` names, as [`MappedGraphic`] places a
    /// graphic's center.
    fn art_point(&self, face: PlanarFace, (x, y): (f64, f64)) -> Point {
        let c = self.bounds.center();
        match face {
            PlanarFace::Front => Point::new(c.x + x, c.y + y),
            PlanarFace::Back => Point::new(c.x - x, c.y + y),
            PlanarFace::Side => Point::new(x, y),
        }
    }

    /// Where graphic `g`'s center lands on the page, and whether its face is turned toward the
    /// viewer. `None` when the object has no such face or the point has no page point. A graphic on
    /// the side lands where its center is on the part of the side the viewer sees, and is `None`
    /// elsewhere. On Inflate the center lands on the puffed face above it, and is `None` where the
    /// viewer does not see that face.
    pub fn handle(&self, g: &MappedGraphic) -> Option<(Point, bool)> {
        if g.face == PlanarFace::Side {
            return Some((self.side.as_ref()?.map(Point::new(g.x, g.y), false)?, true));
        }
        if let Some(membrane) = &self.membrane {
            let uv = if g.face == PlanarFace::Back { Point::new(-g.x, g.y) } else { Point::new(g.x, g.y) };
            return Some((membrane.map(g.face, uv, false)?, true));
        }
        let map = self.map(g.face)?;
        Some((map.to_page(self.art_point(g.face, (g.x, g.y)))?, map.visible))
    }

    /// The offset of a graphic on `face` whose center lands on page point `page`. On the side, only
    /// a point on the part of the side the viewer sees has one, and on Inflate only a point on the
    /// part of the puffed face the viewer sees.
    pub fn offset_at(&self, face: PlanarFace, page: Point) -> Option<(f64, f64)> {
        let (x, y) = if face == PlanarFace::Side {
            let art = self.side.as_ref()?.map(page, true)?;
            (art.x, art.y)
        } else if let Some(membrane) = &self.membrane {
            let uv = membrane.map(face, page, true)?;
            if face == PlanarFace::Back { (-uv.x, uv.y) } else { (uv.x, uv.y) }
        } else {
            let art = self.map(face)?.to_art(page)?;
            let c = self.bounds.center();
            if face == PlanarFace::Back { (c.x - art.x, art.y - c.y) } else { (art.x - c.x, art.y - c.y) }
        };
        (x.abs() <= MAX_OFFSET && y.abs() <= MAX_OFFSET).then_some((x, y))
    }

    /// The scale (percent) at which art with bounds `art` fits inside the object's bounds, at most
    /// 100: where a newly mapped graphic starts.
    pub fn fitting_scale(&self, art: Rect) -> f64 {
        fitting(self.bounds.width(), self.bounds.height(), art)
    }
}

/// The scale (percent) at which art with bounds `art` fits inside a `width` × `height` area, at
/// most 100.
pub fn fitting(width: f64, height: f64, art: Rect) -> f64 {
    let fit = (width / art.width().max(1e-9)).min(height / art.height().max(1e-9));
    (fit * 100.0).clamp(SCALE_RANGE.0, 100.0)
}

/// The symbols the graphics of `n`'s 3D effects name (its own effects and its fills' and strokes').
pub fn graphic_symbols(n: &Node) -> Vec<String> {
    appearance_graphic_symbols(&n.appearance)
}

/// The symbols the graphics of the 3D effects in `appearance` name, as [`graphic_symbols`]: for a
/// graphic style's appearance.
pub fn appearance_graphic_symbols(appearance: &Appearance) -> Vec<String> {
    std::iter::once(&appearance.effects)
        .chain(appearance.items.iter().map(AppearanceItem::effects))
        .flatten()
        .filter(|e| takes_graphics(&e.id) || map_art::takes_map_art(&e.id))
        .flat_map(|e| {
            let graphics = mapped_graphics(&e.params).into_iter().map(|g| g.symbol).filter(|_| takes_graphics(&e.id));
            graphics.chain(map_art::surface_maps(&e.params).into_iter().map(|m| m.symbol).filter(|_| map_art::takes_map_art(&e.id)))
        })
        .collect()
}

/// Makes the graphics of the 3D effects in `appearance` that name symbol `from` name `to` instead.
/// Returns whether any changed.
pub fn rename_appearance_graphic_symbol(appearance: &mut Appearance, from: &str, to: &str) -> bool {
    if !appearance_graphic_symbols(appearance).iter().any(|s| s == from) {
        return false;
    }
    let mut lists: Vec<&mut Vec<vectorcraft_doc::Effect>> = vec![];
    let (effects, items) = (&mut appearance.effects, &mut appearance.items);
    lists.push(effects);
    lists.extend(items.iter_mut().map(AppearanceItem::effects_mut));
    for e in lists.into_iter().flatten() {
        let key = if takes_graphics(&e.id) {
            GRAPHICS
        } else if map_art::takes_map_art(&e.id) {
            map_art::MAP_ART
        } else {
            continue;
        };
        if let Some(Value::Array(list)) = e.params.get_mut(key) {
            for g in list.iter_mut() {
                if g.get("symbol").and_then(Value::as_str) == Some(from) {
                    g["symbol"] = json!(to);
                }
            }
        }
    }
    true
}

/// Does renaming symbol `from` to `to` change `n` itself, not the objects in it: does it name `from`
/// as an instance, in an inline graphic of its type or in a graphic of its 3D effects or its type
/// path's, or do the areas of its Repeater template take their art by that name (with `bases`)?
fn names_symbol(n: &Node, from: &str, to: &str, bases: Option<&VariantBases>) -> bool {
    let graphics = |appearance: &Appearance| appearance_graphic_symbols(appearance).iter().any(|s| s == from);
    graphics(&n.appearance)
        || match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => symbol == from,
            NodeKind::Text(t) => {
                t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|inline| inline.symbol == from)
                    || t.type_path_paint.as_deref().is_some_and(graphics)
            }
            NodeKind::Repeat(spec) => bases.is_some_and(|bases| spec.symbol_rename_moves_template_art(from, to, bases)),
            _ => false,
        }
}

/// Makes `n` itself name symbol `to` wherever it names `from` ([`names_symbol`]). The areas
/// of a Repeater template keep their art ([`vectorcraft_doc::RepeatSpec::keep_template_art`]).
fn rename_symbol(n: &mut Node, from: &str, to: &str, bases: Option<&VariantBases>) {
    // Checked first, so an appearance that names another symbol is not copied.
    if graphic_symbols(n).iter().any(|s| s == from) {
        rename_appearance_graphic_symbol(&mut n.appearance, from, to);
    }
    match &mut n.kind {
        NodeKind::SymbolInstance { symbol, .. } if *symbol == from => *symbol = to.to_string(),
        NodeKind::Text(t) => {
            for inline in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()).filter(|inline| inline.symbol == from) {
                inline.symbol = to.to_string();
            }
            if let Some(appearance) = t.type_path_paint.as_deref_mut() {
                rename_appearance_graphic_symbol(appearance, from, to);
            }
        }
        NodeKind::Repeat(spec) => {
            if let Some(bases) = bases.filter(|bases| spec.symbol_rename_moves_template_art(from, to, bases)) {
                spec.keep_template_art(from, to, bases);
            }
        }
        _ => {}
    }
}

/// `n` with symbol `to` named wherever it or an object in it, at any depth and in opacity masks,
/// names symbol `from` ([`names_symbol`]). `None` when nothing in it does. Only the objects on the
/// way to a changed name are copied. `bases` gives the base symbols of the document's variants, whose
/// instances fill the areas of a Repeater template by the base's name; with `None`, for a variant
/// whose base keeps its name, the templates stay as they are.
pub fn with_symbol_renamed(n: &Node, from: &str, to: &str, bases: Option<&VariantBases>) -> Option<Node> {
    let mut out = names_symbol(n, from, to, bases).then(|| {
        let mut renamed = n.clone();
        rename_symbol(&mut renamed, from, to, bases);
        renamed
    });
    if let Some(art) = n.extras().mask.as_deref().and_then(|mask| with_symbol_renamed(&mask.art, from, to, bases))
        && let Some(mask) = out.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|x| x.mask.as_deref_mut())
    {
        mask.art = Arc::new(art);
    }
    for i in 0..n.children().map_or(0, Vec::len) {
        // From the copy when there is one: a Repeater can have named the instances in it.
        let child = out.as_ref().unwrap_or(n).children().and_then(|children| children.get(i));
        if let Some(child) = child.and_then(|child| with_symbol_renamed(child, from, to, bases))
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = Arc::new(child);
        }
    }
    out
}

/// `p` with graphic `g` added at the end of its list.
pub fn with_graphic(p: &Value, g: &MappedGraphic) -> Value {
    let mut out = p.as_object().cloned().unwrap_or_else(Map::new);
    let mut list = match out.get(GRAPHICS) {
        Some(Value::Array(list)) => list.clone(),
        _ => vec![],
    };
    list.push(g.to_value());
    out.insert(GRAPHICS.into(), Value::Array(list));
    Value::Object(out)
}

#[path = "lap.rs"]
mod lap;

#[path = "layers.rs"]
pub(crate) mod layers;

#[path = "map_art.rs"]
pub(crate) mod map_art;

#[cfg(test)]
#[path = "tests_graphics.rs"]
mod tests;

#[cfg(test)]
#[path = "tests_graphics_side.rs"]
mod tests_side;

#[cfg(test)]
#[path = "tests_graphics_edges.rs"]
mod tests_edges;
