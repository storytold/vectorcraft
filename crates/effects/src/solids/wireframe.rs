//! Expand as Wireframes: the edges of the faces a 3D effect draws, as open and closed paths that
//! can be edited on their own. Also the 3D and Materials panel's Render Settings › Wireframe, which
//! draws those edges in place of the shaded faces while the effect stays live.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use craft_geom::{Anchor, CubicBez, FillRule, PathData, PathSeg, Point, SubPath};
use serde_json::Value;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::segment_length::segment_length;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, LineJoin, Node, NodeId, RasterColorModel, StrokeLayer};
use vectorcraft_three_d::{Facet, plane_lines, spend_boolean_work};

use super::{
    CLASSIC_EXTRUDE, CLASSIC_ROTATE, EXTRUDE, INFLATE, MAX_SEAM, Part, Profile, ROTATE, beveled_parts, builds_revolve, built_label, built_solids,
    facets, has_solid, is_container, is_plane, label_of, object_face_limit, object_profile, own_shape, region, resolve, resolve_for, set_gap_limits,
    solid, solid_members, solid_paint_sources, solid_parts, solid_shapes, union_bounds, view_options,
};
use crate::{GeomContext, is_geometry};

/// The most distinct edges one object's wireframe may have.
pub(crate) const MAX_WIRE_EDGES: usize = 1_000_000;

/// The parameter that holds a 3D effect's render settings: an object whose `mode` is one of
/// [`RENDER_MODES`], with the rendered image's `quality` ([`RENDER_QUALITIES`]), `resolution`,
/// `background` ([`RENDER_BACKGROUNDS`]) and `colorModel` ([`RENDER_COLOR_MODELS`]).
pub const RENDER: &str = "render";

/// The render modes of a 3D effect: `shaded` draws the lit faces, `wireframe` the edges of every
/// face ([`renders_wireframe`]), and `rendered` an image of the lit solid with the shadows of its
/// lights ([`render_settings`]).
pub const RENDER_MODES: [&str; 3] = ["shaded", "wireframe", "rendered"];

/// The qualities of the rendered image, from fastest to finest: 1, 2 × 2 and 3 × 3 samples a pixel
/// ([`RenderSettings::samples`]). VectorCraft's own values.
pub const RENDER_QUALITIES: [&str; 3] = ["low", "medium", "high"];

/// What the rendered image shows where no surface is: nothing, or white.
pub const RENDER_BACKGROUNDS: [&str; 2] = ["transparent", "white"];

/// The color models of the rendered image, the ids of [`RasterColorModel`]: RGB pixels in every
/// document, grayscale, or two pixel values, black and white on a white background and black and
/// transparent on a transparent one.
pub const RENDER_COLOR_MODELS: [&str; 3] = ["document", "grayscale", "bitmap"];

/// The index in [`RENDER_QUALITIES`] of the quality a `render` without one takes (VectorCraft's own
/// default).
const DEFAULT_QUALITY: usize = 1;

/// The settings of a 3D effect's rendered image ([`render_settings`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    /// The quality, as an index into [`RENDER_QUALITIES`] (0 low, 1 medium, 2 high).
    pub quality: usize,
    /// Pixels per inch, 1 to 2400; `None` takes Document Raster Effects Settings › Resolution.
    pub resolution: Option<f64>,
    /// A white background, which makes the image opaque; otherwise it is transparent where no
    /// surface or shadow is.
    pub white: bool,
    /// The image's color model, applied after the background.
    pub color_model: RasterColorModel,
}

impl RenderSettings {
    /// The samples a pixel takes along each side at this quality: 1, 2 or 3.
    pub fn samples(&self) -> u32 {
        self.quality.min(2) as u32 + 1
    }
}

/// The settings of the image 3D effect `id` with parameters `p` draws, when its `render` passes
/// [`validate_render`] and sets `mode` to `rendered`; `None` otherwise, when the effect draws its
/// shaded faces or its wireframe (a loaded file whose `render` breaks the rules draws shaded).
pub fn render_settings(id: &str, p: &Value) -> Option<RenderSettings> {
    let render = p.get(RENDER).filter(|_| TAKES_RENDER.contains(&id))?;
    if check_render(render).is_err() || render.get("mode").and_then(Value::as_str) != Some("rendered") {
        return None;
    }
    let quality = render.get("quality").and_then(Value::as_str).and_then(|q| RENDER_QUALITIES.iter().position(|k| *k == q));
    Some(RenderSettings {
        quality: quality.unwrap_or(DEFAULT_QUALITY),
        resolution: render.get("resolution").and_then(Value::as_f64),
        white: render.get("background").and_then(Value::as_str) == Some("white"),
        color_model: render
            .get("colorModel")
            .and_then(Value::as_str)
            .and_then(|m| RasterColorModel::ALL.into_iter().find(|c| c.id() == m))
            .unwrap_or_default(),
    })
}

/// Does effect `fx` draw as a rendered image ([`render_settings`])?
pub fn renders_image(fx: &Effect) -> bool {
    render_settings(&fx.id, &fx.params).is_some()
}

/// The message a `render` that breaks the rules of [`validate_render`] is refused with.
const RENDER_RULES: &str = "`render` must be an object holding only mode (shaded, wireframe or rendered), quality (low, medium or high), \
                            resolution (null or a number from 1 to 2400), background (transparent or white) and colorModel \
                            (document, grayscale or bitmap)";

/// Check one `render` value against [`RENDER_RULES`].
fn check_render(render: &Value) -> Result<(), String> {
    let one_of = |v: &Value, list: &[&str]| v.as_str().is_some_and(|s| list.contains(&s));
    let valid = render.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "mode" => one_of(value, &RENDER_MODES),
            "quality" => one_of(value, &RENDER_QUALITIES),
            "background" => one_of(value, &RENDER_BACKGROUNDS),
            "colorModel" => one_of(value, &RENDER_COLOR_MODELS),
            "resolution" => value.is_null() || value.as_f64().is_some_and(|r| (1.0..=2400.0).contains(&r)),
            _ => false,
        })
    });
    if valid { Ok(()) } else { Err(RENDER_RULES.into()) }
}

/// The 3D effects that take [`RENDER`]: the 3D and Materials panel's Extrude & Bevel, Revolve,
/// Inflate and Rotate. The 3D (Classic) effects have their own Wireframe surface.
const TAKES_RENDER: [&str; 4] = [EXTRUDE, crate::REVOLVE, INFLATE, ROTATE];

/// The weight of a rendered wireframe edge, in points: the weight Expand as Wireframes strokes its
/// edges with (VectorCraft's own).
pub(crate) const WIRE_WEIGHT: f64 = 0.5;

/// Does effect `fx` draw as a wireframe: is it one of the effects that take [`RENDER`], with its
/// `render.mode` set to `wireframe`?
pub fn renders_wireframe(fx: &Effect) -> bool {
    wireframe_params(&fx.id, &fx.params)
}

/// Do 3D effect `id`'s parameters `p` set it to draw as a wireframe ([`renders_wireframe`])? A
/// command that sets them is checked against the art that mode draws: the faces' edges, with no
/// shadow, graphics or paint copies.
pub(crate) fn wireframe_params(id: &str, p: &Value) -> bool {
    TAKES_RENDER.contains(&id) && p.get(RENDER).and_then(|r| r.get("mode")).and_then(Value::as_str) == Some("wireframe")
}

/// Check the render settings in 3D effect `id`'s parameters `p`: `render`, when given to one of the
/// effects in [`TAKES_RENDER`], is an object that holds only `mode` (one of [`RENDER_MODES`]),
/// `quality` (one of [`RENDER_QUALITIES`]), `resolution` (`null`, or a number from 1 to 2400 pixels
/// per inch), `background` (one of [`RENDER_BACKGROUNDS`]) and `colorModel` (one of
/// [`RENDER_COLOR_MODELS`]). A key left out takes its default: `shaded`, `medium`, the document's
/// raster effects resolution, `transparent` and `document`. The 3D (Classic)
/// effects refuse it as a parameter they do not take.
pub(crate) fn validate_render(id: &str, p: &Value) -> Result<(), String> {
    let Some(render) = p.get(RENDER).filter(|_| TAKES_RENDER.contains(&id)) else { return Ok(()) };
    check_render(render)
}

/// The art a 3D effect in wireframe mode draws for object `id` in place of its shaded faces: a group
/// of the edges of `faces`, each edge once ([`edges`]), stroked [`WIRE_WEIGHT`] black with round
/// joins and no fill, as Expand as Wireframes strokes them. Like Expand as Wireframes and the
/// Outline view, the mesh shows every edge whatever the opacity, blending mode or opacity mask of
/// the fills, strokes and group members it is built from; the object's own transparency applies to
/// the art as a whole. `None` past [`MAX_WIRE_EDGES`] edges, when the canvas draws the source art,
/// as it does for a solid past its limits.
pub(crate) fn wire_art(id: NodeId, faces: &[PathData]) -> Option<Arc<Node>> {
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), WIRE_WEIGHT);
    stroke.join = LineJoin::Round;
    let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let children = edges(faces).ok()?.into_iter().map(|path| Arc::new(Node::path(id, path, appearance.clone()))).collect();
    Some(Arc::new(Node::group(id, children)))
}

/// The art 3D effect `fx` in wireframe mode draws for object `id` from `shapes`: the edges of the
/// faces it builds ([`wire_art`]). `None` when a solid can't be built or past the edge limit, when
/// the canvas draws the source art.
pub(crate) fn wire_surfaces(id: NodeId, fx: &Effect, shapes: &[Profile]) -> Option<Vec<Arc<Node>>> {
    let faces: Vec<PathData> = facet_paths(fx, shapes, WireStrokes::Outlined).ok()?.into_iter().map(|f| f.path).collect();
    Some(vec![wire_art(id, &faces)?])
}

/// The grid points are rounded to before edges are compared, in points: two faces that share an
/// edge give it once.
const GRID: f64 = 1.0 / 1024.0;

const NO_EFFECT: &str = "the object has no 3D effect (Extrude & Bevel, Revolve, Inflate or Rotate)";

/// What a wireframe takes from an object's strokes ([`three_d_wireframe_with`]). Revolve sweeps the
/// path itself whatever its strokes are, so its wireframe is the same either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WireStrokes {
    /// The edges of the band each stroke is outlined to before the 3D effect, as the effect draws
    /// it: a stroked outline gives both sides of its stroke.
    #[default]
    Outlined,
    /// The path each stroke follows, once, whatever the stroke's weight, alignment, dashes, width
    /// profile or brush: Rotate and Rotate (Classic) turn the path itself, without its arrowheads,
    /// and the other effects build the solid of the area inside it. A shape keeps its strokes'
    /// bands, arrowheads included, in those solids when a subpath bounds no area (an open or a straight one) or
    /// when parts of its path run along each other, as the solid would lose the edges there. A
    /// stroke in a clipping group keeps its band too: the clip cuts it to an area first. The object
    /// turns about the center it is drawn about, its strokes' bands included, and later geometry
    /// effects measure the art with the bands. With Perspective, Inflate's one eye allows for the
    /// puffs of the areas built, which can be higher than the bands'.
    SingleLines,
}

/// [`three_d_wireframe_with`] with the strokes outlined, as the effect draws them.
pub fn three_d_wireframe_in(doc: Option<&Document>, n: &Node) -> Result<Vec<PathData>, String> {
    three_d_wireframe_with(doc, n, WireStrokes::Outlined)
}

/// The wireframe of `n`'s 3D effect (Extrude & Bevel, Revolve, Inflate, Rotate or one of their 3D
/// (Classic) forms), in document coordinates: the edges of every face the effect draws for the object as
/// it is turned and projected, each edge once. Edges that meet end to end are joined into one path;
/// a run that comes back to where it started is closed. A curved edge stays a curve. The geometry
/// effects after the object's 3D effect reshape the wireframe as they reshape the drawn art. On a
/// group or layer, the edges of the solids of all its members. An error when `n` has no visible 3D
/// effect, when its solids can't be built, when the canvas draws the source art in their place, when
/// they draw no face, or past [`MAX_WIRE_EDGES`] edges. `strokes` tells what the strokes give.
pub fn three_d_wireframe_with(doc: Option<&Document>, n: &Node, strokes: WireStrokes) -> Result<Vec<PathData>, String> {
    if !crate::has_revolve(n) && !has_solid(n) {
        return Err(NO_EFFECT.into());
    }
    // The faces come from the effect whose art the canvas draws (Revolve first, as the canvas tries
    // it first). When neither draws, past their limits, the canvas shows the source art and there
    // is no surface to expand.
    let revolve = crate::has_revolve(n) && crate::revolve_art_in(doc, n).is_some();
    if !revolve && !(has_solid(n) && super::solid_art_in(doc, n).is_some()) {
        // The builders' own error says why, when there is one. Revolve's art is cut for Revolve,
        // as the canvas cuts it.
        let revolves = builds_revolve(n);
        let label = built_label(n, revolves);
        if revolves {
            crate::revolve::revolve_face_paths(doc, &*resolve_for(doc, n, label, None)?)?;
        } else {
            solid_face_paths(doc, &*resolve(doc, n, label)?, WireStrokes::Outlined)?;
        }
        return Err(format!("{label} draws the source art for this object instead of its 3D surface"));
    }
    // Revolve's art is cut for Revolve whatever other 3D effect the object carries, as the canvas
    // cuts it ([`crate::revolve_art_in`]).
    let label = built_label(n, revolve);
    let n = &*if revolve { resolve_for(doc, n, label, None)? } else { resolve(doc, n, label)? };
    let ((faces, shadow), outlined) =
        if revolve { (crate::revolve::revolve_face_paths(doc, n)?, vec![]) } else { solid_face_paths(doc, n, strokes)? };
    let faces: Vec<PathData> = after_geometry(doc, n, faces, shadow, outlined, revolve).into_iter().map(|f| f.path).collect();
    let wire = edges(&faces)?;
    if wire.is_empty() {
        return Err(format!("{label} draws no faces for this object"));
    }
    Ok(wire)
}

/// `faces` reshaped by the visible geometry effects after the 3D effect of `n`'s own that drew them
/// ([`reshaped_beside`]): its first visible Revolve when `revolve` is set, else its first visible
/// Extrude & Bevel, Inflate or Rotate. The effects measure the faces together with `shadow`, the
/// shadow the canvas draws behind them, as they measure the drawn art; `outlined`, when there are
/// any, are measured in place of `faces`, which stand for them.
fn after_geometry(
    doc: Option<&Document>,
    n: &Node,
    faces: Vec<WireFace>,
    shadow: Vec<Arc<Node>>,
    outlined: Vec<WireFace>,
    revolve: bool,
) -> Vec<WireFace> {
    let fx = &n.appearance.effects;
    let drawn = if revolve { fx.iter().position(|e| e.visible && crate::revolve::is_revolve(&e.id)) } else { solid(fx).map(|(i, _)| i) };
    let Some(index) = drawn else { return faces };
    // The raster effects before the 3D effect stay on the drawn art, so a Transform effect measures them.
    reshaped_beside(faces, shadow, outlined, &super::past_effect(fx, index, n.id.0), &GeomContext { doc, ..GeomContext::of(n) })
}

/// One face of a drawn 3D surface: its outline and the width of the stroke the canvas draws around
/// it (the seam between faces, or a wire edge), which a later Outline Stroke outlines.
pub(crate) struct WireFace {
    pub(crate) path: PathData,
    pub(crate) stroke: f64,
}

/// `faces` reshaped by the visible geometry effects in `later` (the effects after a 3D effect), as
/// they reshape the faces of the drawn surface ([`crate::reshape::reshape_leaves`]): each effect
/// reshapes each face on its own, about the bounds all the faces have before it, and the faces keep
/// to one budget of anchors together. Each face is filled and carries its round-joined stroke, as on
/// the canvas, so an Outline Stroke outlines that stroke. `ctx` gives the object's id, the seed of a
/// random Transform, and the document.
pub(crate) fn reshaped(faces: Vec<WireFace>, later: &[Effect], ctx: &GeomContext) -> Vec<WireFace> {
    reshaped_beside(faces, vec![], vec![], later, ctx)
}

/// The name the faces carry through [`reshaped_beside`], which tells them from the shadow.
const FACE: &str = "face";

/// [`reshaped`] with `shadow`, the shadow drawn behind the faces, in the art the effects reshape:
/// each effect measures the faces and the shadow together, and only the faces are returned. With
/// `outlined`, the drawn faces that `faces` stand for ([`drawn_faces`]), it measures those and the
/// shadow instead.
fn reshaped_beside(faces: Vec<WireFace>, shadow: Vec<Arc<Node>>, outlined: Vec<WireFace>, later: &[Effect], ctx: &GeomContext) -> Vec<WireFace> {
    let after: Vec<&Effect> = later.iter().filter(|e| e.visible && is_geometry(&e.id)).collect();
    if after.is_empty() {
        return faces;
    }
    let id = NodeId(ctx.seed);
    let paint = Paint::solid(Color::BLACK);
    let face = |f: WireFace| {
        let items =
            vec![AppearanceItem::Fill(FillLayer::new(paint.clone())), AppearanceItem::Stroke(crate::lighting::seam_stroke(paint.clone(), f.stroke))];
        let mut face = Node::path(id, f.path, Appearance { items, ..Default::default() });
        face.name = Some(FACE.into());
        Arc::new(face)
    };
    let behind = |shadow: Vec<Arc<Node>>, faces: Vec<WireFace>| Node::group(id, shadow.into_iter().chain(faces.into_iter().map(face)).collect());
    let art = if outlined.is_empty() {
        let mut art = behind(shadow, faces);
        crate::reshape::reshape_leaves(&mut art, &after, later, crate::reshape::ArtOf::Object, ctx.doc);
        art
    } else {
        let mut art = behind(vec![], faces);
        crate::reshape::reshape_leaves_as(&mut art, behind(shadow, outlined), &after, later, crate::reshape::ArtOf::Object, ctx.doc);
        art
    };
    let mut out = vec![];
    face_paths(&art, false, &mut out);
    out
}

/// The faces `fx` draws for `shapes`, which the geometry effects in `later` measure in place of the
/// ones that stand for them when `strokes` leaves the strokes' bands out, so that they reshape the
/// wireframe about the bounds of the drawn art. None when nothing in `later` measures them, or no
/// band is left out.
fn drawn_faces(fx: &Effect, shapes: &[Profile], strokes: WireStrokes, later: &[Effect]) -> Result<Vec<WireFace>, String> {
    let banded = || shapes.iter().any(|s| s.items.iter().any(is_band));
    if strokes == WireStrokes::Outlined || !later.iter().any(|e| e.visible && is_geometry(&e.id)) || !banded() {
        return Ok(vec![]);
    }
    facet_paths(fx, shapes, WireStrokes::Outlined)
}

/// The faces in `n` ([`FACE`]), `inside` one or not, each with the width of its stroke: a face that
/// a Transform effect copies or a live-effect plug-in cuts into pieces becomes a group with its name.
fn face_paths(n: &Node, inside: bool, out: &mut Vec<WireFace>) {
    let inside = inside || n.name.as_deref() == Some(FACE);
    if inside && let Some(path) = n.path_data() {
        out.push(WireFace { path: path.clone(), stroke: n.appearance.stroke().map_or(0.0, |s| s.width) });
    }
    for c in n.children().into_iter().flatten() {
        face_paths(c, inside, out);
    }
}

/// The faces of a 3D effect on an object, group or layer itself, and the shadow the canvas draws
/// behind them (none with the shadow off, or with the effect on fills and strokes).
pub(crate) type FacesAndShadow = (Vec<WireFace>, Vec<Arc<Node>>);

/// The outline of every face [`super::solid_art`] draws for `n` (already resolved): with the effect
/// on the object, its solids; with it on fills and strokes, the solid of each; on a group or layer,
/// the solids of its members, about one shared axis. With the effect on the object, group or layer,
/// also the shadow drawn behind them. The swatches and patterns named by a live-effect plug-in after
/// a fill's or stroke's 3D effect are looked up in `doc`. `strokes` tells what the strokes give
/// ([`facet_paths`]); the faces after them are the ones a later effect on the object, group or
/// layer measures in their place ([`drawn_faces`]).
fn solid_face_paths(doc: Option<&Document>, n: &Node, strokes: WireStrokes) -> Result<(FacesAndShadow, Vec<WireFace>), String> {
    let with_shadow = |index: usize, fx: &Effect, shapes: &[Profile]| -> Result<(FacesAndShadow, Vec<WireFace>), String> {
        let faces = facet_paths(fx, shapes, strokes)?;
        let shadow = super::shadow_for(n.id, fx, shapes)?;
        let later = n.appearance.effects.get(index + 1..).unwrap_or_default();
        Ok(((faces, shadow), drawn_faces(fx, shapes, strokes, later)?))
    };
    if is_container(n) {
        let (index, fx) = solid(&n.appearance.effects).ok_or("a 3D effect on a group's fill or stroke draws nothing")?;
        let before = n.appearance.effects.get(..index).unwrap_or_default();
        let shapes = solid_members(n, label_of(&fx.id), before, (&fx.id, &fx.params))?;
        return with_shadow(index, fx, &shapes);
    }
    let (path, rule) = object_profile(n, built_label(n, false))?;
    let (sources, paints) = solid_paint_sources(n);
    if let Some((index, fx)) = solid(&n.appearance.effects) {
        let before = n.appearance.effects.get(..index).unwrap_or_default();
        return with_shadow(index, fx, &solid_shapes(n, (path, rule), paints, before, (&fx.id, &fx.params)));
    }
    let mut out = vec![];
    let Some(own_art) = own_shape(n, path, rule, paints) else { return Ok(((out, vec![]), vec![])) };
    let mut paints = own_art.shape.items.clone();
    // The items' raster effects follow the object's Transform effects, as on the canvas.
    crate::raster::follow_paints(&mut paints, &own_art.ran, n.id.0);
    for (source, item) in sources.into_iter().zip(&paints) {
        if let Some((index, fx)) = solid(item.effects()) {
            // Its effects as the object's Transform effects have not changed them yet.
            let own = source.unwrap_or(item);
            let Some(shape) = own_art.item(item, own, own.effects().get(..index).unwrap_or_default()) else { continue };
            let shapes = [shape];
            let later = item.effects().get(index + 1..).unwrap_or_default();
            let outlined = drawn_faces(fx, &shapes, strokes, later)?;
            out.extend(reshaped_beside(facet_paths(fx, &shapes, strokes)?, vec![], outlined, later, &GeomContext { doc, ..own_art.ctx }));
        }
    }
    Ok(((out, vec![]), vec![]))
}

/// The merged parameters `p` of a 3D effect as [`facet_paths`] has them: the edges are those of the faces
/// that the default material builds in the default environment, whatever the effect's own.
pub(super) fn edge_params(mut p: Value) -> Value {
    if let Some(p) = p.as_object_mut() {
        for key in super::environment::KEYS.into_iter().chain([super::MATERIAL]) {
            p.remove(key);
        }
    }
    p
}

/// The outlines of the facets effect `fx` builds from `shapes`, as `art_for` builds them: Rotate and
/// Rotate (Classic) turn every fill and stroke; Extrude & Bevel and Inflate build a solid from each shape's
/// top fill and from the outline of each stroke. A stroke whose solid is past the limits is left out,
/// as it is left out of the drawn art; past the limits of the object's solids together, the result
/// is an error, as the canvas draws the source art. Each facet carries the width of the stroke the
/// canvas draws around it.
///
/// With `strokes` as [`WireStrokes::SingleLines`], Rotate gives a stroked shape's own path in place
/// of its fills and strokes (an open subpath closed when the shape has a fill, as the fill closes
/// it), and the others build the strokes' solids from the area inside the path ([`trace_strokes`]).
pub(crate) fn facet_paths(fx: &Effect, shapes: &[Profile], strokes: WireStrokes) -> Result<Vec<WireFace>, String> {
    let single = strokes == WireStrokes::SingleLines;
    let label = label_of(&fx.id);
    let b = union_bounds(shapes).ok_or_else(|| format!("{label} requires a shape with at least two anchors"))?;
    let p = edge_params(crate::merged_params(&fx.id, &fx.params));
    let classic = fx.id == CLASSIC_EXTRUDE || fx.id == CLASSIC_ROTATE;
    let face = |f: &Facet| WireFace { path: f.path(), stroke: if classic { super::classic::stroke_width(f, &p) } else { super::seam_width(f) } };
    let mut out = vec![];
    if is_plane(&fx.id) {
        for s in shapes {
            let excluded = s.scopes.iter().any(|s| s.exclude_effect_paint);
            if single && s.items.iter().any(is_band) {
                let filled = s.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)));
                let path = plane_lines(&s.path, filled, b, view_options(&p))?;
                if !excluded {
                    out.push(WireFace { path, stroke: MAX_SEAM });
                }
                continue;
            }
            for item in &s.items {
                let (area, rule) = region(&s.path, s.rule, item);
                let built = facets(ROTATE, &area, rule, b, &p)?;
                if !excluded {
                    out.extend(built.iter().map(face));
                }
            }
        }
        return Ok(out);
    }
    // The bounds stay those of the drawn solids, bands included: they place the center it turns about.
    let (parts, bounds) = if single {
        let (mut parts, bounds) = solid_parts(shapes, b);
        trace_strokes(&fx.id, &p, shapes, &mut parts);
        (parts, bounds)
    } else {
        beveled_parts(&fx.id, &p, shapes, b)
    };
    // The solids the art draws, each past the limits of the object's solids together as it is.
    for (part, f) in parts.iter().zip(built_solids(&fx.id, &p, &parts, bounds, object_face_limit())) {
        let f = f?;
        if !part.4.iter().any(|s| s.exclude_effect_paint) {
            out.extend(f.iter().flatten().map(face));
        }
    }
    Ok(out)
}

/// Is `item` a stroke that [`region`] outlines to a band?
fn is_band(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Stroke(s) if s.width > 0.0 && s.width.is_finite())
}

/// Give the strokes in `parts` (the solids of `shapes`) the area inside their shape's path in place
/// of their band, where every subpath bounds one ([`bounds_areas`]) and no edge is lost
/// ([`keeps_edges`]), and keep one stroke for each such shape: its other strokes follow the same
/// path. The even-odd rule makes every subpath an edge of that area, one inside another that runs
/// the same way too.
fn trace_strokes(id: &str, p: &Value, shapes: &[Profile], parts: &mut Vec<Part<'_>>) {
    // Whether each shape's path is taken, worked out at its first stroke.
    let mut taken: HashMap<usize, bool> = HashMap::new();
    parts.retain_mut(|(item, _, area, rule, _, member, _)| {
        let Some(shape) = shapes.get(*member).filter(|_| is_band(item)) else { return true };
        if let Some(taken) = taken.get(member) {
            return !taken;
        }
        let takes = bounds_areas(&shape.path) && keeps_edges(&shape.path);
        if takes {
            (*area, *rule) = (shape.path.clone(), FillRule::EvenOdd);
        }
        taken.insert(*member, takes);
        true
    });
    set_gap_limits(id, p, shapes, parts.iter_mut().filter(|(item, _, _, _, _, member, _)| !(is_band(item) && taken.get(member) == Some(&true))));
}

/// Does the area inside `path` under the even-odd rule have all of `path` as its edge? Parts of it
/// that run along each other cancel there: two shapes that share a side, or one drawn twice. The
/// area is worked out as the solids work it out for a path whose parts meet, and one the boolean
/// refuses is built from the path as it is, as is one that takes more steps than are left for 3D
/// geometry ([`spend_boolean_work`]).
///
/// The boolean drops slivers thinner than 1e-6 pt, whose edges can be some hundredths of a point
/// long (two circles that all but touch). So the area's edge may be shorter than the path by 0.05 pt
/// or 1% of the path's length, whichever is less, plus a millionth of that length.
fn keeps_edges(path: &PathData) -> bool {
    let length = |p: &PathData| -> f64 {
        let drawn = p.subpaths.iter().filter(|sp| sp.anchors.len() >= 2);
        drawn
            .flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i)))
            .map(|c| segment_length(&PathSeg::Cubic(c), ((c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)) * 1e-7).max(1e-12)))
            .sum()
    };
    if !spend_boolean_work([path]) {
        return true;
    }
    match craft_pathops::try_unite_all_with(&[(path, FillRule::EvenOdd)], 1e-6) {
        Ok(area) => {
            let whole = length(path);
            whole - length(&area) <= (whole * 0.01).min(0.05) + whole * 1e-6
        }
        Err(_) => true,
    }
}

/// Does every subpath of `path` that draws anything (one with two anchors or more) bound an area:
/// is each closed, with its anchors and handles not all on one line?
fn bounds_areas(path: &PathData) -> bool {
    let mut drawn = path.subpaths.iter().filter(|sp| sp.anchors.len() >= 2).peekable();
    drawn.peek().is_some()
        && drawn.all(|sp| {
            let points = || sp.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]);
            let Some(a) = points().next() else { return false };
            let Some(b) = points().max_by(|p, q| a.distance(*p).total_cmp(&a.distance(*q))) else { return false };
            let length = a.distance(b);
            sp.closed && length > 1e-9 && points().any(|p| ((b - a).cross(p - a) / length).abs() > 1e-9)
        })
}

/// A point on the [`GRID`].
type Snap = (i64, i64);

fn snap(p: Point) -> Snap {
    ((p.x / GRID).round() as i64, (p.y / GRID).round() as i64)
}

fn reversed(c: CubicBez) -> CubicBez {
    CubicBez::new(c.p3, c.p2, c.p1, c.p0)
}

/// The edges of `faces`, each once, joined end to end into paths ([`three_d_wireframe_in`]).
pub(crate) fn edges(faces: &[PathData]) -> Result<Vec<PathData>, String> {
    let mut seen: HashSet<[Snap; 4]> = HashSet::new();
    let mut segments: Vec<CubicBez> = vec![];
    for sp in faces.iter().flat_map(|f| &f.subpaths) {
        for i in 0..sp.segment_count() {
            let mut c = sp.segment(i);
            if sp.segment_is_line(i) {
                c = CubicBez::new(c.p0, c.p0, c.p3, c.p3);
            }
            if [c.p0, c.p1, c.p2, c.p3].iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
                continue;
            }
            let key = [c.p0, c.p1, c.p2, c.p3].map(snap);
            // A segment that starts and ends on one grid point with its handles there too draws nothing.
            if key.iter().all(|k| *k == key[0]) {
                continue;
            }
            let back = [key[3], key[2], key[1], key[0]];
            if seen.contains(&back) || !seen.insert(key) {
                continue;
            }
            if segments.len() >= MAX_WIRE_EDGES {
                return Err(format!("the wireframe has more than {MAX_WIRE_EDGES} edges"));
            }
            segments.push(c);
        }
    }
    Ok(chain(&segments))
}

/// `segments` joined end to end: each path starts at the first segment not yet used and takes in
/// the unused segments that meet its ends until none is left at either end, or it closes.
fn chain(segments: &[CubicBez]) -> Vec<PathData> {
    let mut at: HashMap<Snap, Vec<usize>> = HashMap::new();
    for (i, c) in segments.iter().enumerate() {
        at.entry(snap(c.p0)).or_default().push(i);
        if snap(c.p3) != snap(c.p0) {
            at.entry(snap(c.p3)).or_default().push(i);
        }
    }
    let mut used = vec![false; segments.len()];
    // The next unused segment at `point`, turned to leave it (`leave`) or to arrive at it.
    let mut take = |used: &mut Vec<bool>, point: Snap, leave: bool| -> Option<CubicBez> {
        let list = at.get_mut(&point)?;
        while let Some(&i) = list.last() {
            if used.get(i).copied().unwrap_or(true) {
                list.pop();
                continue;
            }
            if let Some(u) = used.get_mut(i) {
                *u = true;
            }
            let c = *segments.get(i)?;
            let starts = snap(c.p0) == point;
            return Some(if starts == leave { c } else { reversed(c) });
        }
        None
    };
    let mut out = vec![];
    for (i, first) in segments.iter().enumerate() {
        if used.get(i).copied().unwrap_or(true) {
            continue;
        }
        if let Some(u) = used.get_mut(i) {
            *u = true;
        }
        let mut run: VecDeque<CubicBez> = VecDeque::from([*first]);
        // A path of one anchor has no segment (`SubPath::segment_count`), so a run of one segment
        // that comes back to its start stays open, with its two ends on one point.
        let closes = |run: &VecDeque<CubicBez>| run.len() > 1 && run.front().zip(run.back()).is_some_and(|(f, b)| snap(f.p0) == snap(b.p3));
        while !closes(&run) {
            let Some(end) = run.back().map(|c| snap(c.p3)) else { break };
            let Some(c) = take(&mut used, end, true) else { break };
            run.push_back(c);
        }
        while !closes(&run) {
            let Some(start) = run.front().map(|c| snap(c.p0)) else { break };
            let Some(c) = take(&mut used, start, false) else { break };
            run.push_front(c);
        }
        out.push(PathData::single(subpath(&run, closes(&run))));
    }
    out
}

/// `run`, segments that meet end to end, as one subpath; a closed one ends at its first anchor.
fn subpath(run: &VecDeque<CubicBez>, closed: bool) -> SubPath {
    let mut anchors: Vec<Anchor> = vec![];
    if let Some(first) = run.front() {
        let h_in = if closed { run.back().map_or(first.p0, |b| b.p2) } else { first.p0 };
        anchors.push(Anchor::with_handles(first.p0, h_in, first.p1));
    }
    for (k, c) in run.iter().enumerate() {
        let h_out = run.get(k + 1).map_or(c.p3, |next| next.p1);
        anchors.push(Anchor::with_handles(c.p3, c.p2, h_out));
    }
    // A closed run's last anchor is its first, whose in handle already comes from the last segment.
    if closed {
        anchors.pop();
    }
    SubPath::new(anchors, closed)
}

#[cfg(test)]
mod tests;
