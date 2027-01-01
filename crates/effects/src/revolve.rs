//! Revolve and Revolve (Classic) as live, shaded vector art, shared by the canvas and every
//! exporter.
use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, PathEl, Point, Rect, Vec2};
use serde_json::Value;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId, NodeKind};
use vectorcraft_three_d::{Edge, PlanarFace, Revolve, RevolveBudget, SolidFaces, SurfaceKind};

use crate::solids::graphics::layers::{self, Outline, Over, SurfaceArt};
use crate::solids::graphics::map_art::{MapArt, MapBudget, MapSource, MeshMaps, SolidLayout, flat_center, surface_maps};
use crate::solids::graphics::{self, SymbolArt};
use crate::solids::wireframe::{WireFace, wireframe_params};
use crate::solids::{
    Build, Profile, Scope, built_group, is_container, members, object_profile, object_shapes, own_shape, past_effect, profile, reshape_members,
    resolve_for, solid_members, solid_paints, solid_shapes, union_bounds, without_idle_pathfinder, without_shown_three_d,
};
use crate::util::{flag, num, text};
use crate::{GeomContext, is_geometry, merged_params};

pub const REVOLVE: &str = "threeD.revolve";

mod classic;
pub use classic::CLASSIC_REVOLVE;
mod numbered;
pub(crate) use numbered::{Numbered, numbered, seen_edges, split_side};

/// Is `id` Revolve or Revolve (Classic), the effects this module draws?
pub fn is_revolve(id: &str) -> bool {
    id == REVOLVE || id == CLASSIC_REVOLVE
}

/// Most bytes the copies of the object's paint in the faces may take together. Each face and the
/// seam stroke around it gets a copy of the paint, so a gradient of many stops times tens of
/// thousands of faces took gigabytes; past this the source path is drawn.
pub(crate) const MAX_PAINT_COPIES: usize = 256 << 20;

/// An object's surface and graphics paint budgets, and the geometry budget of the current sweep.
/// Graphics past their budget are left out.
#[derive(Default)]
struct Copies {
    surfaces: usize,
    graphics: usize,
    sweep: RevolveBudget,
}

/// The most face and box tests a group's transparent members' faces take together to rejoin their
/// members' last runs; past them each starts a run of its own.
pub(crate) const MAX_OVERLAP_TESTS: usize = 1 << 22;

/// The width of the stroke around each face that covers the seams between faces.
pub(crate) const SEAM_WIDTH: f64 = 0.75;

/// About the bytes one copy of `paint` takes, with the strings it owns (swatch and pattern names).
pub(crate) fn paint_bytes(paint: &Paint) -> usize {
    use std::mem::size_of;
    use vectorcraft_doc::color::{FreeformPoint, GradientStop};
    let own = size_of::<Paint>();
    let name = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    let g = match paint {
        Paint::Solid { swatch, .. } => return own + name(swatch),
        Paint::Pattern { pattern, .. } => return own + pattern.len(),
        Paint::Gradient(g) => g,
        _ => return own,
    };
    let freeform = g.freeform.as_ref().map_or(0, |f| {
        // Each line is a Vec: its header too, not only its indices.
        f.points.len() * size_of::<FreeformPoint>()
            + f.lines.len() * size_of::<Vec<usize>>()
            + f.lines.iter().map(|l| l.len() * size_of::<usize>()).sum::<usize>()
    });
    let stops: usize = g.gradient.stops.iter().map(|s| size_of::<GradientStop>() + name(&s.swatch)).sum();
    own + size_of::<vectorcraft_doc::color::GradientPaint>() + name(&g.swatch) + stops + freeform
}

/// Add `copies` copies of `paint` to the running byte total `used`; whether it still fits within
/// [`MAX_PAINT_COPIES`] (for the solid surfaces, whose items' copies count together).
pub(crate) fn paint_copies_add(used: &mut usize, copies: usize, paint: &Paint) -> bool {
    *used = used.saturating_add(copies.saturating_mul(paint_bytes(paint)));
    *used <= MAX_PAINT_COPIES
}

fn visible(fx: &[Effect]) -> bool {
    fx.iter().any(|e| e.visible && is_revolve(&e.id))
}

pub fn has_revolve(n: &Node) -> bool {
    visible(&n.appearance.effects) || n.appearance.items.iter().any(|i| i.visible() && visible(i.effects()))
}

/// Shared document-parameter conversion for rendering and interactive preview guides.
pub fn revolve_options(p: &Value) -> Revolve {
    Revolve {
        angle: num(p, "angle", 360.0),
        offset: num(p, "offset", 0.0),
        edge: if text(p, "edge", "left") == "right" { Edge::Right } else { Edge::Left },
        rotation_x: num(p, "rotationX", 0.0),
        rotation_y: num(p, "rotationY", 0.0),
        rotation_z: num(p, "rotationZ", 0.0),
        perspective: num(p, "perspectiveAngle", 0.0),
        segments: num(p, "segments", 64.0).clamp(8.0, 128.0) as usize,
        light_rotation: num(p, "lightRotation", vectorcraft_three_d::DEFAULT_LIGHT.0),
        light_height: num(p, "lightHeight", vectorcraft_three_d::DEFAULT_LIGHT.1),
        light_behind: flag(p, "lightBehind", false),
        light_color: crate::lighting::light_color(p),
        lights: crate::lighting::lights(p),
        light_intensity: num(p, "lightIntensity", 80.0) / 100.0,
        light_softness: num(p, "lightSoftness", 0.0) / 100.0,
        ambient: num(p, "ambient", 25.0) / 100.0,
        shade: flag(p, "shade", true),
        material: crate::solids::material::read(p),
        environment: crate::solids::environment::read(p),
        smooth_shading: true,
        cap_ends: flag(p, "cap", true),
        fill_rule: FillRule::NonZero,
        curve_samples: None,
        map_surface: false,
        map_runs: false,
    }
}

/// The options Revolve (`id` [`REVOLVE`]) or Revolve (Classic) ([`CLASSIC_REVOLVE`]) with
/// parameters `p` sweeps its surface with. A Revolve with graphics lays out its side for them.
pub(crate) fn options_of(id: &str, p: &Value) -> Revolve {
    if id == CLASSIC_REVOLVE {
        classic::options(p)
    } else {
        Revolve { map_surface: id == REVOLVE && !crate::solids::mapped_graphics(p).is_empty(), ..revolve_options(p) }
    }
}

/// The options effect `fx`, a Revolve or a Revolve (Classic), sweeps its surface with.
fn fx_options(fx: &Effect) -> Revolve {
    options_of(&fx.id, &merged_params(&fx.id, &fx.params))
}

fn wire_options(options: Revolve) -> Revolve {
    Revolve { map_runs: false, map_surface: false, ..options }
}

fn art_options(id: &str, p: &Value) -> Revolve {
    let options = options_of(id, p);
    if wireframe_params(id, p) || (id == CLASSIC_REVOLVE && p.get("surface").and_then(Value::as_str) == Some("wireframe")) {
        wire_options(options)
    } else {
        options
    }
}

/// Validate before a command mutates the document. Loading external files is still bounded
/// by the evaluator; unsupported source kinds remain unchanged when rendered.
pub fn validate_revolve(n: &Node, p: &Value) -> Result<(), String> {
    validate_revolve_in(None, n, p)
}

/// [`validate_revolve`] with the symbols of `doc`: a symbol instance, a live object and a
/// clipping group revolve the art they show ([`resolve_for`]), cut for Revolve whatever 3D effect `n`
/// carries now.
pub fn validate_revolve_in(doc: Option<&Document>, n: &Node, p: &Value) -> Result<(), String> {
    validate_in(doc, n, REVOLVE, p)
}

/// [`validate_revolve_in`] for Revolve or Revolve (Classic), `id`.
pub(crate) fn validate_in(doc: Option<&Document>, n: &Node, id: &str, p: &Value) -> Result<(), String> {
    validate_params_of(id, p)?;
    let n = &*resolve_for(doc, n, "Revolve", Some((id, p)))?;
    let effects = &n.appearance.effects;
    // The profile is measured before the object's one Revolve, hidden or shown.
    let before = effects.iter().position(|e| is_revolve(&e.id)).and_then(|i| effects.get(..i)).unwrap_or(effects);
    if is_container(n) {
        const EMPTY: &str = "Revolve requires a group holding a shape with at least two anchors";
        if !members(n, "Revolve")?.iter().any(|s| has_two_anchors(&s.path)) {
            return Err(EMPTY.into());
        }
        let shapes = solid_members(n, "Revolve", before, (id, p))?;
        return check_shapes(doc, id, p, &shapes, union_bounds(&shapes).ok_or(EMPTY)?);
    }
    let (path, rule) = object_profile(n, "Revolve")?;
    if !has_two_anchors(&path) {
        return Err("Revolve requires a shape with at least two anchors".into());
    }
    let shapes = solid_shapes(n, (path, rule), solid_paints(n), before, (id, p));
    let b = union_bounds(&shapes).ok_or("Revolve requires a shape with at least two anchors")?;
    let [shape] = shapes.as_slice() else { return check_shapes(doc, id, p, &shapes, b) };
    let wire = wireframe_params(id, p);
    let mut options = Revolve { fill_rule: shape.rule, ..art_options(id, p) };
    let layered = takes_layers(&shapes, true);
    check_map_symbols(doc, id, p, (&shapes, layered), b, &mut options, &mut 0)?;
    check_surface(&shape.path, b, options, surface_item(&shape.items).filter(|_| !wire), &mut 0, &mut RevolveBudget::default())?;
    if wire {
        return Ok(());
    }
    check_graphics(doc, id, (&shape.path, layered), b, options, p, &mut 0)?;
    check_shadow(p, [(&shape.path, rule)], b, options)
}

/// Does the mapped art on the surfaces of `shapes` that is not opaque go on layers over their faces? It
/// does where every surface is painted with a paint that [`layers::takes_layers`]. `alone` says that
/// the one surface is drawn whole, in its opacity and blending mode. The faces of several surfaces go in
/// one order, and then every surface has to be opaque and blend normally too.
fn takes_layers(shapes: &[Profile], alone: bool) -> bool {
    shapes.iter().all(|s| {
        surface_item(&s.items).map(paint_of).is_none_or(|(paint, opacity, blend)| {
            layers::takes_layers(&paint) && (alone || (opacity >= 1.0 && blend == Default::default() && s.scopes.is_empty()))
        })
    })
}

/// An error when the surfaces of `shapes`, the members of a group or the copies of one object, swept
/// about the axis of `b`, are past the limits together in Revolve (`id`) parameters `p`, with their
/// paints, graphics and shadow.
fn check_shapes(doc: Option<&Document>, id: &str, p: &Value, shapes: &[Profile], b: Rect) -> Result<(), String> {
    let mut options = shared_options(shapes, art_options(id, p))?;
    let layered = takes_layers(shapes, false);
    check_map_symbols(doc, id, p, (shapes, layered), b, &mut options, &mut 0)?;
    let mut copies = 0;
    // In wireframe mode the edges are drawn with no paint copies, graphics or shadow.
    let wire = wireframe_params(id, p);
    // Each shape is swept with its own fill rule, as it is drawn.
    let ruled = |s: &Profile| Revolve { fill_rule: s.rule, ..options };
    let mut sweep = RevolveBudget::default();
    for s in shapes {
        let item = surface_item(&s.items);
        let mut own_sweep = RevolveBudget::default();
        let budget = if item.is_some() { &mut sweep } else { &mut own_sweep };
        check_surface(&s.path, b, ruled(s), item.filter(|_| !wire), &mut copies, budget)?;
    }
    if wire {
        return Ok(());
    }
    // Without graphics, or without the document they draw from, no shape is measured for them.
    if let Some(doc) = doc.filter(|_| id == REVOLVE && !crate::solids::mapped_graphics(p).is_empty()) {
        match graphics_member(shapes, b, options).and_then(|k| shapes.get(k)) {
            Some(s) => check_graphics(Some(doc), id, (&s.path, layered), b, ruled(s), p, &mut 0)?,
            // With no shape to carry them, the graphics' art must still fit its limits.
            None => {
                let mut symbols = SymbolArt::new(Some(doc));
                graphics::validate_symbols(&mut symbols, p)?;
                graphics::validate_surface_symbols(&mut symbols, p, PlanarFace::Front)?;
            }
        }
    }
    let casting = shapes.iter().filter(|s| surface_item(&s.items).is_some_and(|i| crate::solids::shadow::casts(paint_of(i).1 * s.opacity)));
    check_shadow(p, casting.map(|s| (&s.path, s.rule)), b, options)
}

/// An error when the graphics in Revolve (`id`) parameters `p`, with the symbols of `doc`, are past
/// their limits on the surface of `path` about the axis of `b`: their art, or the parts they draw
/// on its faces and, when `layered`, over them ([`crate::solids::graphics::surface_art`]), whose paint
/// copies count after `copies`, the bytes of the copies of the object's graphics so far ([`Copies`]). The
/// parts' copies are added to `copies` when they fit, as drawing adds them. Without `doc` nothing is
/// drawn, and nothing is checked.
fn check_graphics(
    doc: Option<&Document>,
    id: &str,
    (path, layered): (&PathData, bool),
    b: Rect,
    options: Revolve,
    p: &Value,
    copies: &mut usize,
) -> Result<(), String> {
    let graphics = crate::solids::mapped_graphics(p);
    let Some(doc) = doc.filter(|_| id == REVOLVE && !graphics.is_empty()) else { return Ok(()) };
    let mut symbols = SymbolArt::new(Some(doc));
    graphics::validate_symbols(&mut symbols, p)?;
    graphics::validate_surface_symbols(&mut symbols, p, PlanarFace::Front)?;
    let faces = vectorcraft_three_d::revolve(path, b, options)?;
    let mut used = *copies;
    match graphics::surface_art(&mut symbols, NodeId(0), (&graphics, PlanarFace::Front), &faces, &|_, c| Paint::solid(c), &mut used, layered) {
        Some(_) => {
            *copies = used;
            Ok(())
        }
        None => Err("The graphics are too complex for this surface: simplify the symbols' art or reduce Segments".into()),
    }
}

/// The member of a group whose side takes the group's graphics: the first with the longest
/// profile among those with a fill or stroke.
pub(crate) fn graphics_member(shapes: &[Profile], b: Rect, options: Revolve) -> Option<usize> {
    shapes
        .iter()
        .enumerate()
        .filter(|(_, s)| surface_item(&s.items).is_some())
        .filter_map(|(k, s)| vectorcraft_three_d::revolve_surface_size(&s.path, b, options).map(|(_, h)| (k, h)))
        .fold(None, |best: Option<(usize, f64)>, (k, h)| if best.is_some_and(|(_, top)| top >= h) { best } else { Some((k, h)) })
        .map(|(k, _)| k)
}

/// With the shadow of Revolve parameters `p` on, an error when the surfaces of `paths`, each filled
/// with its rule, it is cast from, about the axis of `b`, are past the limits together.
fn check_shadow<'a>(p: &Value, paths: impl IntoIterator<Item = (&'a PathData, FillRule)>, b: Rect, options: Revolve) -> Result<(), String> {
    if crate::solids::shadow::options(p).is_none() {
        return Ok(());
    }
    let mut caster = vectorcraft_three_d::ShadowCaster::new();
    let mut sweep = RevolveBudget::default();
    paths
        .into_iter()
        .try_for_each(|(path, rule)| caster.revolve_with_budget(path, rule, b, Revolve { fill_rule: rule, ..options }, &mut sweep).map(|_| ()))
}

/// Lay out the mapped surfaces of `shapes` and check their art against the shared drawing limits, with
/// the art that is not opaque on layers when `layered` ([`takes_layers`]).
fn check_map_symbols(
    doc: Option<&Document>,
    id: &str,
    p: &Value,
    (shapes, layered): (&[Profile], bool),
    b: Rect,
    options: &mut Revolve,
    copies: &mut usize,
) -> Result<(), String> {
    if !(options.map_runs || options.map_surface) {
        return Ok(());
    }
    let numbered = map_layout(id, p, shapes, b, *options);
    if let Some(numbered) = &numbered {
        *options = numbered.options;
    }
    let Some(art) = map_art_of(doc, id, p, (shapes, layered)) else { return Ok(()) };
    let mut symbols = SymbolArt::new(doc);
    graphics::validate_symbols(&mut symbols, p)?;
    if let Some(numbered) = numbered {
        let unrolled = |surface: usize| numbered.surface(surface).filter(|s| !matches!(s.kind, SurfaceKind::End(_))).map(flat_center);
        graphics::validate_unrolled_symbols(&mut symbols, p, &unrolled)?;
        let (mut budget, mut used) = (MapBudget::default(), *copies);
        let mut sweep = RevolveBudget::default();
        for (shape, layout) in shapes.iter().zip(&numbered.layouts).filter(|(_, l)| !l.surfaces.is_empty()) {
            let facets = sweep.facets(&shape.path, b, Revolve { fill_rule: shape.rule, ..*options })?;
            let facets = ordered_facets(facets);
            art.art_on(NodeId(0), &facets, layout, &|_, c| c, &mut budget, &mut used)
                .ok_or("The mapped art is too complex for this surface: simplify the symbols' art")?;
        }
        *copies = used;
    }
    Ok(())
}

/// Revolve (Classic)'s maps in parameters `p` of effect `id`, for the surfaces of `shapes`, whose art that
/// is not opaque goes on layers over the faces when `layered` ([`takes_layers`]). With Invisible Geometry
/// the art on one surface shows through the art on another, so only that on a lone surface does.
fn map_art_of<'d>(doc: Option<&'d Document>, id: &str, p: &Value, (shapes, layered): (&[Profile], bool)) -> Option<MapArt<'d>> {
    let mut art = MapArt::of(doc, id, p)?;
    art.layered = layered && !(art.invisible && shapes.len() > 1);
    Some(art)
}

/// [`validate_revolve`] for a Revolve with parameters `p` at index `index` of the effects of
/// appearance item `target` of `n` ([`validate_item_of`]).
#[cfg(test)]
pub(crate) fn validate_item_revolve(n: &Node, p: &Value, target: usize, index: usize) -> Result<(), String> {
    validate_item_of(None, n, REVOLVE, p, target, index)
}

/// [`validate_revolve`] for a Revolve or Revolve (Classic), `id`, with parameters `p` at index
/// `index` of the effects of appearance item `target` of `n`. The surfaces of every fill and stroke
/// that carries one, `target`'s included, share one budget of paint copies, as in [`art`]. A visible
/// object-level Revolve draws in place of those surfaces. With `doc`, `target`'s graphics must fit
/// its surface ([`check_graphics`]).
pub(crate) fn validate_item_of(doc: Option<&Document>, n: &Node, id: &str, p: &Value, target: usize, index: usize) -> Result<(), String> {
    if is_container(n) || visible(&n.appearance.effects) || target >= n.appearance.items.len() {
        return validate_in(doc, n, id, p);
    }
    let proposed = merged_params(id, p);
    validate_params_of(id, &proposed)?;
    const EMPTY: &str = "Revolve requires a shape with at least two anchors";
    let (path, rule) = object_profile(n, "Revolve")?;
    if !has_two_anchors(&path) {
        return Err(EMPTY.into());
    }
    let own = own_shape(n, path, rule, n.appearance.items.clone()).ok_or(EMPTY)?;
    let (mut copies, mut graphic_copies) = (0, 0);
    for (i, (item, moved)) in n.appearance.items.iter().zip(&own.shape.items).enumerate() {
        let effects = item.effects();
        let edited = i == target;
        let (at, kind, params) = if edited {
            (index, id, Cow::Borrowed(&proposed))
        } else {
            if !crate::paints(item) {
                continue;
            }
            let Some((at, fx)) = effects.iter().enumerate().find(|(_, e)| e.visible && is_revolve(&e.id)) else { continue };
            (at, fx.id.as_str(), Cow::Owned(merged_params(&fx.id, &fx.params)))
        };
        let shape = own.item(moved, item, effects.get(..at).unwrap_or(effects)).ok_or(EMPTY)?;
        let b = shape.path.bounds().ok_or(EMPTY)?;
        let mut options = Revolve { fill_rule: shape.rule, ..art_options(kind, &params) };
        let shapes = std::slice::from_ref(&shape);
        let layered = takes_layers(shapes, true);
        let maps = check_map_symbols(doc, kind, &params, (shapes, layered), b, &mut options, &mut graphic_copies);
        if edited {
            maps?;
        }
        let path = shape.path;
        let wire = wireframe_params(kind, &params);
        check_surface(&path, b, options, (crate::paints(item) && !wire).then_some(item), &mut copies, &mut RevolveBudget::default())?;
        if wire {
            continue;
        }
        // The graphics of every item add their paints' copies to the graphics' budget, as they
        // are drawn; only the edited item's graphics are refused here.
        let graphics = check_graphics(doc, kind, (&path, layered), b, options, &params, &mut graphic_copies);
        if edited {
            graphics?;
        }
        check_shadow(&params, [(&path, shape.rule)], b, options)?;
    }
    Ok(())
}

fn has_two_anchors(path: &PathData) -> bool {
    path.subpaths.iter().any(|sp| sp.anchors.len() >= 2)
}

/// The bytes the copies of `paint` take on `faces` faces: a face's fill, its shadow and their seam
/// strokes make up to four copies.
fn paint_copies(faces: usize, paint: &Paint) -> usize {
    faces.saturating_mul(4).saturating_mul(paint_bytes(paint))
}

/// Do Revolve's `options` light its surface with colored lights, or with its material and
/// environment ([`Revolve::shades_material`]), which also shade in RGB?
fn colored(options: &Revolve) -> bool {
    options.light_color != [1.0; 3] || options.lights.is_some() || options.shades_material()
}

/// Do Revolve's `faces` in `paint` lie over an underlay of themselves ([`sealed_run`])? Under
/// colored lights (`colored`), in a solid color or a gradient, when a face takes a smooth light
/// ramp ([`crate::lighting::rgb_gradient_art`], [`crate::lighting::gradient_art`],
/// [`crate::lighting::smooth_paint`]). Not in a gradient with transparent stops: its composed faces
/// carry its opacity mask, which the underlay does not take ([`crate::lighting::underlay`]).
fn seals(faces: &[vectorcraft_three_d::Face], paint: &Paint, colored: bool) -> bool {
    colored
        && (matches!(paint, Paint::Gradient(_)) || paint.color().is_some())
        && faces.iter().any(|f| f.rgb_gradient.is_some() || f.light_gradient.is_some())
        && crate::lighting::opaque_paint(paint).1.is_none()
}

/// The bytes the copies of `paint` take on Revolve's `faces` ([`paint_copies`]), twice that when the
/// faces lie over an underlay of themselves ([`seals`]).
fn surface_copies(faces: &[vectorcraft_three_d::Face], paint: &Paint, colored: bool) -> usize {
    let copies = paint_copies(faces.len(), paint);
    if seals(faces, paint, colored) { copies.saturating_mul(2) } else { copies }
}

/// An error when `path` does not revolve or when its surface in `item`'s paint takes `copies`, the
/// bytes of an object's paint copies so far, past [`MAX_PAINT_COPIES`].
fn check_surface(
    path: &PathData,
    b: Rect,
    options: Revolve,
    item: Option<&AppearanceItem>,
    copies: &mut usize,
    sweep: &mut RevolveBudget,
) -> Result<(), String> {
    let faces = sweep.faces(path, b, options)?;
    *copies = copies.saturating_add(item.map_or(0, |i| surface_copies(&faces, &paint_of(i).0, colored(&options))));
    if *copies > MAX_PAINT_COPIES {
        return Err("Revolve paint is too complex for this surface; reduce Segments or simplify the gradient".into());
    }
    Ok(())
}

/// `options` with one number of samples for every curve of `shapes`, the members of one group: the
/// members share Revolve's limits.
pub(crate) fn shared_options(shapes: &[Profile], options: Revolve) -> Result<Revolve, String> {
    let samples = vectorcraft_three_d::revolve_curve_samples(shapes.iter().map(|s| &s.path), options)?;
    Ok(Revolve { curve_samples: Some(samples), ..options })
}

/// The item whose paint an object's surface takes: its top fill, else its top stroke.
pub(crate) fn surface_item(items: &[AppearanceItem]) -> Option<&AppearanceItem> {
    items.iter().rev().find(|i| matches!(i, AppearanceItem::Fill(_))).or_else(|| items.last())
}

/// Check Revolve's parameter values `p` alone: its lights, shadow, environment, `edge` and `cap`.
pub(crate) fn validate_revolve_params(p: &Value) -> Result<(), String> {
    crate::lighting::validate(p)?;
    crate::solids::shadow::validate(p)?;
    crate::solids::environment::validate(p)?;
    if p.get("edge").is_some_and(|v| v.as_str() != Some("left") && v.as_str() != Some("right")) {
        return Err("Revolve edge must be left or right".into());
    }
    if p.get("cap").is_some_and(|v| v.as_bool().is_none()) {
        return Err("Revolve cap must be a boolean".into());
    }
    Ok(())
}

/// [`validate_revolve_params`] for Revolve or Revolve (Classic), `id`; Revolve (Classic) also takes
/// only its own parameters, each in its range.
pub(crate) fn validate_params_of(id: &str, p: &Value) -> Result<(), String> {
    validate_revolve_params(p)?;
    crate::solids::graphics::validate(id, p)?;
    crate::solids::wireframe::validate_render(id, p)?;
    crate::solids::material::validate(id, p)?;
    if id == CLASSIC_REVOLVE {
        classic::validate(p)?;
    }
    Ok(())
}

/// The shadow of Revolve `fx` cast by the surface of `path` in `item`'s paint about the axis of
/// `b`, revolved with `options`, as dark as `item` is opaque and in its blending mode; `None` with
/// the shadow off, when `item` is fully transparent or its opacity is not a finite number, or when
/// it casts nothing, and an error when the surface it is cast from is past the limits.
///
/// `kept` holds the faces the surface drawn kept for its shadow ([`surface`]); without them the
/// surface is swept again for its shadow alone.
fn shadow_of(
    id: NodeId,
    fx: &Effect,
    path: &PathData,
    item: &AppearanceItem,
    b: Rect,
    options: Revolve,
    kept: Option<SolidFaces>,
) -> Result<Option<Node>, String> {
    let Some(settings) = crate::solids::shadow::options(&merged_params(&fx.id, &fx.params)) else { return Ok(None) };
    let (_, opacity, blend) = paint_of(item);
    if !crate::solids::shadow::casts(opacity) {
        return Ok(None);
    }
    let mut caster = vectorcraft_three_d::ShadowCaster::new();
    cast_surface(&mut caster, path, b, options, kept, &mut RevolveBudget::default())?;
    Ok(crate::solids::shadow::art(id, &caster, settings, crate::solids::shadow::Ink { opacity, blend }))
}

/// Does Revolve `fx` cast a shadow, so a surface in paint as opaque as `opacity` keeps the faces
/// its shadow is cast from ([`surface`])?
fn casts(fx: &Effect, opacity: f32) -> bool {
    crate::solids::shadow::casts(opacity) && crate::solids::shadow::options(&merged_params(&fx.id, &fx.params)).is_some()
}

/// Add the surface of `path` about the axis of `b` to `caster`: the faces it kept when it was
/// drawn, or without them, the surface swept for its shadow alone.
fn cast_surface(
    caster: &mut vectorcraft_three_d::ShadowCaster,
    path: &PathData,
    b: Rect,
    options: Revolve,
    kept: Option<SolidFaces>,
    sweep: &mut RevolveBudget,
) -> Result<std::ops::Range<usize>, String> {
    match kept {
        Some(kept) => caster.add_solid(kept),
        None => {
            #[cfg(test)]
            crate::solids::SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
            caster.revolve_with_budget(path, options.fill_rule, b, options, sweep)
        }
    }
}

/// The shadow of group Revolve `fx` cast by the surfaces of the members `shapes` that have one,
/// about the axis of `b`, on one plane; each member's part is as dark as its surface is opaque,
/// in its paint's blending mode, and its opacity mask and blending mode apply to that part
/// ([`crate::solids::shadow::scoped_art`]). An error when the surfaces it is cast from are past the
/// limits. `kept` holds, member by member, the faces each surface drawn kept for its shadow
/// ([`surface`]); a member without them is swept again for its shadow alone.
fn group_shadow(
    id: NodeId,
    fx: &Effect,
    shapes: &[Profile],
    b: Rect,
    options: Revolve,
    kept: Vec<Option<SolidFaces>>,
) -> Result<Vec<Arc<Node>>, String> {
    let Some(settings) = crate::solids::shadow::options(&merged_params(&fx.id, &fx.params)) else { return Ok(vec![]) };
    let mut caster = vectorcraft_three_d::ShadowCaster::new();
    let mut cast = vec![];
    let mut sweep = RevolveBudget::default();
    let mut kept = kept.into_iter();
    for s in shapes {
        let kept = kept.next().flatten();
        let Some((_, opacity, blend)) = surface_item(&s.items).map(paint_of) else { continue };
        // A member whose surface is fully transparent, or whose opacity is not a finite number, casts nothing.
        let ink = crate::solids::shadow::Ink { opacity: opacity * s.opacity, blend };
        if !ink.casts() {
            continue;
        }
        let faces = cast_surface(&mut caster, &s.path, b, Revolve { fill_rule: s.rule, ..options }, kept, &mut sweep)?;
        cast.push((s.scopes.as_slice(), ink, faces));
    }
    Ok(crate::solids::shadow::scoped_art(id, &caster, settings, cast, crate::solids::has_masks(shapes)))
}

/// One object's surface of revolution about the axis of `b`, and each face it draws ([`Drawn`]),
/// back to front: by depth, and where two faces overlap, by their depths there
/// ([`crate::solids::surface_order`]). `copies` counts
/// the bytes of the paint copies of every surface and graphic of the object. Revolve (Classic) draws every face
/// with its classic surface, as Extrude & Bevel (Classic) does. Revolve's graphics, with the
/// symbols of `doc`, are drawn on the faces of the side ([`crate::solids::graphics::surface_art`]):
/// a face with a part of a graphic is a group of the face and that part. With `cast`, the sweep
/// that draws the surface also keeps the faces its shadow is cast from ([`SolidFaces`]). Revolve
/// (Classic) draws the mapped art `maps` on its numbered surfaces
/// ([`crate::solids::classic::surface`]). The last value is whether the faces
/// go over an underlay of themselves ([`seals`]): the caller seals them ([`sealed_surface`],
/// [`sealed_runs`]) in the order it draws them. The last one of all is the mapped art over the faces,
/// which holds the art that is not opaque when `layered` ([`takes_layers`]): the caller draws it
/// ([`Over::whole`], [`layers::drawn_over`]).
/// `dropped` is set if the numbered sweep or its shadow faces fail, or the mapped art exceeds its drawing limits.
/// A surface painted with a pattern takes no material highlight: a white coverage paint does not
/// keep the transparency of the pattern's tiles.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn surface(
    doc: Option<&Document>,
    n: &Node,
    path: &PathData,
    b: Rect,
    options: Revolve,
    fx: &Effect,
    paint: Paint,
    opacity: f32,
    blend: vectorcraft_doc::color::BlendMode,
    expand: bool,
    copies: &mut Copies,
    cast: bool,
    maps: Option<PlacedMaps<'_, '_>>,
    layered: bool,
    dropped: &mut bool,
) -> Option<(Vec<Drawn>, Node, Option<SolidFaces>, bool, Over)> {
    #[cfg(test)]
    crate::solids::SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
    // A loaded file or a profile edited past the limits keeps drawing its source path instead
    // of crashing the frame. Commands validate the same evaluator and report its errors.
    if fx.id == CLASSIC_REVOLVE {
        let (facets, kept) = if cast {
            copies.sweep.facets_shadowed(path, b, options).map(|(f, kept)| (f, Some(kept)))
        } else {
            copies.sweep.facets(path, b, options).map(|f| (f, None))
        }
        .inspect_err(|_| *dropped |= options.map_runs)
        .ok()?;
        if options.map_runs && kept.as_ref().is_some_and(SolidFaces::failed) {
            *dropped = true;
            return None;
        }
        copies.surfaces = copies.surfaces.saturating_add(paint_copies(facets.len(), &paint));
        if copies.surfaces > MAX_PAINT_COPIES {
            return None;
        }
        let facets = ordered_facets(facets);
        let drawn =
            facets.iter().map(|f| Drawn { depth: f.depth, points: f.contours.first().cloned().unwrap_or_default(), plane: f.plane }).collect();
        let p = merged_params(&fx.id, &fx.params);
        // The copies of mapped art's paints count with the graphics', and art past the limits is
        // left out.
        let mapped =
            maps.map(|PlacedMaps { art, layout, budget }| crate::solids::classic::Mapped { art, layout, budget, copies: &mut copies.graphics });
        let (art, over, left_out) = crate::solids::classic::surface(n, &facets, &paint, (opacity, blend), &p, mapped);
        *dropped |= left_out;
        return Some((drawn, art, kept, false, over));
    }
    let colored = colored(&options);
    let (faces, kept) = if cast {
        vectorcraft_three_d::revolve_shadowed(path, b, options).ok().map(|(f, kept)| (f, Some(kept)))?
    } else {
        (vectorcraft_three_d::revolve(path, b, options).ok()?, None)
    };
    let seal = seals(&faces, &paint, colored);
    copies.surfaces = copies.surfaces.saturating_add(surface_copies(&faces, &paint, colored));
    if copies.surfaces > MAX_PAINT_COPIES {
        return None;
    }
    // Under a material's highlight the faces are drawn opaque under one mask of a transparent
    // paint's coverage ([`crate::lighting::opaque_surface_paint`]), so the faces and their
    // highlights take that coverage once.
    let (paint, mask) = if options.shades_material() {
        crate::lighting::opaque_surface_paint(&paint, || {
            faces.iter().filter_map(|f| f.path().bounds()).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO)
        })
    } else {
        (paint, None)
    };
    let order = crate::solids::surface_order(faces.iter().map(|f| (f.points.as_slice(), f.plane, f.depth)));
    let faces = in_order(faces, &order);
    let graphics = crate::solids::mapped_graphics(&merged_params(&fx.id, &fx.params));
    let shade = |face: &vectorcraft_three_d::Face, c: Color| {
        if colored { lit_paint(c, face.illumination, face.light_gradient) } else { shaded_paint(c, face.brightness, face.gradient) }
    };
    // Graphics past the limits are left out, and the surface draws without them and their paints'
    // copies.
    let mut used = copies.graphics;
    let mut art = if graphics.is_empty() {
        SurfaceArt::default()
    } else {
        let mut symbols = SymbolArt::new(doc);
        match graphics::surface_art(&mut symbols, n.id, (&graphics, PlanarFace::Front), &faces, &shade, &mut used, layered) {
            Some(art) => {
                copies.graphics = used;
                art
            }
            None => SurfaceArt::default(),
        }
    };
    let drawn = !art.is_empty();
    // Visibility is an expansion option, never a change to live geometry or export baking.
    // Keep all faces for paints whose coverage we cannot prove opaque. A bounded visibility
    // failure also retains the complete surface rather than losing any of the user's art. With
    // graphics drawn, every face stays, each with its part of the graphics.
    let visible = (expand
        && !drawn
        && flag(&fx.params, "expandVisibleOnly", true)
        && paint.color().is_some()
        && opacity == 1.0
        && blend == Default::default()
        && n.has_default_transparency())
    .then(|| vectorcraft_three_d::visible_faces(&faces).ok())
    .flatten();
    let (faces, keys): (Vec<vectorcraft_three_d::VisibleFace>, Vec<Drawn>) = match visible {
        Some(visible) => {
            let keys = visible.iter().map(|f| Drawn { depth: f.depth, points: vec![], plane: None }).collect();
            (visible, keys)
        }
        None => {
            let keys = faces.iter().map(|f| Drawn { depth: f.depth, points: f.points.clone(), plane: f.plane }).collect();
            let faces = faces
                .into_iter()
                .map(|f| vectorcraft_three_d::VisibleFace {
                    path: f.path(),
                    brightness: f.brightness,
                    depth: f.depth,
                    gradient: f.gradient,
                    illumination: f.illumination,
                    light_gradient: f.light_gradient,
                    rgb_gradient: f.rgb_gradient,
                    highlight: f.highlight,
                })
                .collect();
            (faces, keys)
        }
    };
    // A material's highlight goes over each face and the parts of graphics drawn on it, or over the
    // layers of graphics on all of the faces.
    let lifted = art.lifts();
    let over = if graphics.is_empty() {
        Over::default()
    } else {
        art.over(faces.iter().map(|f| Outline::new(f.path.clone(), SEAM_WIDTH).lit(f.highlight.filter(|_| lifted))).collect())
    };
    let lights: Vec<_> = faces.iter().map(|face| (face.path.clone(), face.highlight.filter(|_| !lifted))).collect();
    let children = faces
        .into_iter()
        .map(|face| {
            if let Some(g) = face.rgb_gradient
                && (paint.color().is_some() || matches!(paint, Paint::Gradient(_)))
            {
                return Arc::new(crate::lighting::rgb_gradient_art(n.id, &face.path, &paint, g, SEAM_WIDTH));
            }
            if let (true, Paint::Gradient(_), Some(g)) = (colored, &paint, face.light_gradient) {
                return Arc::new(crate::lighting::gradient_art(n.id, &face.path, &paint, g));
            }
            let mut fill = FillLayer::new(paint.clone());
            let mut items = vec![];
            if let Some(c) = paint.color() {
                fill.paint =
                    if colored { lit_paint(c, face.illumination, face.light_gradient) } else { shaded_paint(c, face.brightness, face.gradient) };
                items.push(AppearanceItem::Fill(fill));
            } else if colored && matches!(paint, Paint::Gradient(_)) {
                items = crate::lighting::fills(&paint, face.illumination, face.brightness, true);
            } else {
                items.push(AppearanceItem::Fill(fill));
                let mut shadow = FillLayer::new(Paint::solid(Color::BLACK));
                if let Some(g) = face.gradient {
                    shadow.paint = shading_paint(g, |_| Color::BLACK, |s| (1.0 - s) as f32);
                } else {
                    shadow.opacity = (1.0 - face.brightness) as f32;
                }
                items.push(AppearanceItem::Fill(shadow));
            }
            // Independently antialiased adjacent polygons otherwise leave a hairline grid.
            // Matching narrow edge paint overlaps their coverage in the canvas and exporters.
            // Keep opacity on the surface group so these edges never accumulate transparency.
            let items = items
                .into_iter()
                .flat_map(|item| {
                    let AppearanceItem::Fill(fill) = &item else { return vec![item] };
                    // Acute face corners must stay within the overlap width: meets() counts on a
                    // stroked seam reaching no more than half its width; faces drawn as clipped
                    // groups are measured by their box.
                    let mut edge = crate::lighting::seam_stroke(fill.paint.clone(), SEAM_WIDTH);
                    edge.opacity = fill.opacity;
                    vec![item, AppearanceItem::Stroke(edge)]
                })
                .collect();
            Arc::new(Node::path(n.id, face.path, Appearance { items, ..Default::default() }))
        })
        .collect::<Vec<_>>();
    let children = if drawn {
        children
            .into_iter()
            .zip(art.parts.into_iter().chain(std::iter::repeat_with(Vec::new)))
            .map(|(face, part)| if part.is_empty() { face } else { Arc::new(Node::group(n.id, std::iter::once(face).chain(part).collect())) })
            .collect()
    } else {
        children
    };
    let children = children
        .into_iter()
        .zip(lights)
        .map(|(face, (path, highlight))| {
            if highlight.is_none() || matches!(paint, Paint::Pattern { .. }) {
                return face;
            }
            let face = Arc::unwrap_or_clone(face);
            Arc::new(crate::lighting::highlighted(n.id, face, &path, SEAM_WIDTH, highlight))
        })
        .collect();
    let mut group = Node::group(n.id, children);
    group.opacity = opacity;
    group.blend = blend;
    if let Some(mask) = mask {
        let bounds = group.visual_bounds().unwrap_or(Rect::ZERO).inflate(1.0, 1.0);
        let coverage = Node::path(n.id, craft_geom::shapes::rectangle(bounds), Appearance::basic(mask, Paint::None, 0.0));
        group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(coverage, true)));
    }
    Some((keys, group, kept, seal, over))
}

/// Plain `surface` ([`surface`]: a group of its faces) over an underlay of its faces when `seal`
/// ([`sealed_run`]), keeping the surface's opacity and blending mode.
fn sealed_surface(id: NodeId, surface: Node, seal: bool) -> Node {
    let NodeKind::Group { children, clip: false } = &surface.kind else { return surface };
    let Some(mut out) = seal.then(|| sealed_run(id, children)).flatten() else { return surface };
    out.opacity = surface.opacity;
    out.blend = surface.blend;
    out
}

/// The faces `run` of one surface, in drawing order, over an underlay of themselves, all clipped
/// once to the faces' outline, as [`crate::lighting::sealed`] draws them. A face drawn with a part
/// of a graphic, a group of the face and that part, takes its face's underlay and stays in the
/// order with its part; the part is cut to its face's outline ([`crate::solids::graphics::surface_art`]),
/// so the clip keeps it. `None` when [`crate::lighting::underlay`] does not take the faces.
fn sealed_run(id: NodeId, run: &[Arc<Node>]) -> Option<Node> {
    let facet = |face: &Arc<Node>| {
        let mut facet = face.clone();
        while let NodeKind::Group { children, clip: false } = &facet.kind {
            facet = children.first()?.clone();
        }
        Some(facet)
    };
    let faces: Vec<Arc<Node>> = run.iter().map(facet).collect::<Option<_>>()?;
    if faces.is_empty() {
        return None;
    }
    let (clip, mut underlay) = crate::lighting::underlay(id, &faces)?;
    underlay.extend(run.iter().cloned());
    Some(Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(Node::group(id, underlay))], clip: true }))
}

/// `faces` in their drawing order, each with the index of its surface. Each run of consecutive
/// faces of one surface that `seal` takes lies over an underlay of its own faces ([`sealed_run`]),
/// so no underlay reaches under another surface's faces, as Inflate's surfaces do
/// (`crate::solids::underlaid_runs`). A run the underlay does not take keeps its faces.
fn sealed_runs(id: NodeId, faces: Vec<(usize, Arc<Node>)>, seal: impl Fn(usize) -> bool) -> Vec<Arc<Node>> {
    let mut out = Vec::with_capacity(faces.len());
    let mut run: Vec<Arc<Node>> = vec![];
    let mut faces = faces.into_iter().peekable();
    while let Some((surface, face)) = faces.next() {
        run.push(face);
        if faces.peek().is_some_and(|(next, _)| *next == surface) {
            continue;
        }
        match seal(surface).then(|| sealed_run(id, &run)).flatten() {
            Some(sealed) => {
                out.push(Arc::new(sealed));
                run.clear();
            }
            None => out.append(&mut run),
        }
    }
    out
}

/// A face [`surface`] draws: its depth and, for [`crate::solids::surface_order`], its polygon on the
/// drawing and its plane (none for a face trimmed to the part of it that shows).
struct Drawn {
    depth: f64,
    points: Vec<Point>,
    plane: Option<vectorcraft_three_d::DepthPlane>,
}

/// `items` in `order`, a permutation of their indices.
fn in_order<T>(items: Vec<T>, order: &[usize]) -> Vec<T> {
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    order.iter().filter_map(|&k| slots.get_mut(k).and_then(Option::take)).collect()
}

fn ordered_facets(facets: Vec<vectorcraft_three_d::Facet>) -> Vec<vectorcraft_three_d::Facet> {
    let order = crate::solids::surface_order(facets.iter().map(|f| (f.contours.first().map_or(&[][..], Vec::as_slice), f.plane, f.depth)));
    in_order(facets, &order)
}

/// The surface of one object's `shape` about its own bounds, painted with its surface's fill or
/// stroke and built with options derived from `fx` ([`rule_options`]), and when `fx` casts a shadow
/// from it, the faces it is cast from ([`surface`]). `copies` is the count [`surface`] adds to; its
/// graphics and mapped art take the symbols of `doc`.
fn object_surface(
    doc: Option<&Document>,
    n: &Node,
    shape: &Profile,
    fx: &Effect,
    expand: bool,
    later: &[Effect],
    copies: &mut Copies,
) -> Option<(Node, Option<SolidFaces>)> {
    let b = shape.path.bounds()?;
    let item = surface_item(&shape.items)?;
    let (paint, opacity, blend) = paint_of(item);
    let cast = casts(fx, opacity);
    let mut options = rule_options(fx, shape.rule);
    let p = merged_params(&fx.id, &fx.params);
    let shapes = std::slice::from_ref(shape);
    let layered = takes_layers(shapes, true);
    let numbered = map_layout(&fx.id, &p, shapes, b, options);
    let art = numbered.as_ref().and_then(|_| map_art_of(doc, &fx.id, &p, (shapes, layered)));
    options = numbered.as_ref().map_or(options, |numbered| numbered.options);
    copies.sweep = RevolveBudget::default();
    let (mut budget, mut dropped) = (MapBudget::default(), false);
    let layout = numbered.as_ref().and_then(|numbered| numbered.layouts.first());
    let maps = art.as_ref().zip(layout).map(|(art, layout)| PlacedMaps { art, layout, budget: &mut budget });
    let trim = expand && !later.iter().any(|e| e.visible && is_geometry(&e.id));
    let mut built = surface(doc, n, &shape.path, b, options, fx, paint, opacity, blend, trim, copies, cast, maps, layered, &mut dropped);
    if dropped {
        crate::note_incomplete_effect();
        if expand {
            return None;
        }
        if built.is_none() {
            options.map_runs = false;
            let (paint, _, _) = paint_of(item);
            built = surface(doc, n, &shape.path, b, options, fx, paint, opacity, blend, trim, copies, cast, None, layered, &mut dropped);
        }
    }
    built.map(|(_, art, kept, seal, over)| (over.whole(n.id, art, |art| sealed_surface(n.id, art, seal)), kept))
}

/// Revolve (Classic)'s mapped art for one of the shapes it sweeps ([`surface`]).
struct PlacedMaps<'a, 'd> {
    art: &'a MapArt<'d>,
    /// The shape's place among the numbered surfaces of all of them.
    layout: &'a SolidLayout,
    /// The limits the art on every shape shares.
    budget: &'a mut MapBudget,
}

/// The numbered surfaces that the maps of effect `id` with parameters `p` place art on, over the
/// `shapes` it sweeps about the axis of `b` with `options` ([`numbered`]). `None` for an effect other
/// than Revolve (Classic) and for one without maps.
fn map_layout(id: &str, p: &Value, shapes: &[Profile], b: Rect, options: Revolve) -> Option<Numbered> {
    if id != CLASSIC_REVOLVE || !(options.map_runs || options.map_surface) || surface_maps(p).is_empty() {
        return None;
    }
    let options = if options.curve_samples.is_some() { options } else { shared_options(shapes, options).ok()? };
    numbered(p, shapes, b, options)
}

/// The options `fx` sweeps each of `shapes` about the axis of `b` with, from `options`: with the
/// surfaces its maps place art on laid out ([`map_layout`]).
fn laid_out(fx: &Effect, shapes: &[Profile], b: Rect, options: Revolve) -> Revolve {
    map_layout(&fx.id, &merged_params(&fx.id, &fx.params), shapes, b, options).map_or(options, |numbered| numbered.options)
}

/// The options effect `fx` sweeps the surface of a profile filled with `rule` with: its cut sides
/// leave open the holes `rule` leaves in the profile.
fn rule_options(fx: &Effect, rule: FillRule) -> Revolve {
    Revolve { fill_rule: rule, ..art_options(&fx.id, &merged_params(&fx.id, &fx.params)) }
}

/// The paint of solid color `c`, the surface's fill or a graphic's, on a face of `brightness`, across
/// the face with its smooth shading `gradient`.
fn shaded_paint(c: Color, brightness: f64, gradient: Option<vectorcraft_three_d::ShadeGradient>) -> Paint {
    let shown = c.to_rgb();
    let color = |s: f64| Color::from_display_rgb(crate::lighting::lit_rgb(shown, [s; 3]));
    gradient.map_or_else(|| Paint::solid(color(brightness)), |g| shading_paint(g, color, |_| 1.0))
}

/// [`shaded_paint`] under colored lights: `illumination`, and across the face `gradient`.
fn lit_paint(c: Color, illumination: [f64; 3], gradient: Option<vectorcraft_three_d::LightGradient>) -> Paint {
    gradient.map_or_else(|| Paint::solid(crate::lighting::shade(c, illumination)), |g| crate::lighting::smooth_paint(g, c))
}

fn shading_paint(g: vectorcraft_three_d::ShadeGradient, color: impl Fn(f64) -> Color, opacity: impl Fn(f64) -> f32) -> Paint {
    use vectorcraft_doc::color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops =
        g.brightness.into_iter().enumerate().map(|(i, s)| GradientStop { opacity: opacity(s), ..GradientStop::new(i as f32, color(s)) }).collect();
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    paint.geom = Some(GradientGeom { start: g.start, end: g.end, aspect: 1.0, focal: None });
    Paint::Gradient(Box::new(paint))
}

/// `item`'s paint, its opacity and the blend it knocks out with: a revolved surface does not
/// overprint.
fn paint_of(item: &AppearanceItem) -> (Paint, f32, vectorcraft_doc::color::BlendMode) {
    (item.paint().clone(), item.opacity(), item.knockout_blend())
}

/// Evaluated art keeps the source's identity and transparency. Each item's opacity belongs
/// to its entire surface, not to each face, so overlapping faces don't accumulate alpha.
pub fn revolve_art(n: &Node) -> Option<Node> {
    revolve_art_in(None, n)
}

/// [`revolve_art`] with the symbols of `doc`: a symbol instance, a live object and a clipping
/// group, alone or in a group, revolve the art they show ([`resolve_for`]).
/// `None` too when that art can't be resolved.
pub fn revolve_art_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    art_reporting(doc, n, false, Build::Vector, &mut None)
}

/// [`expand_revolve_art_in`] without a document.
#[cfg(test)]
pub(crate) fn expand_revolve_art(n: &Node) -> Option<Node> {
    expand_revolve_art_in(None, n)
}

/// Revolve's own Expand Appearance path, with the symbols of `doc` ([`revolve_art_in`]): in
/// Render Settings › Rendered, the rendered image where it can be made. The shared command and UI
/// remain unchanged.
pub(crate) fn expand_revolve_art_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    art_reporting(doc, n, true, Build::Draw, &mut None)
}

/// The surfaces [`revolve_art`] draws, as meshes ([`crate::three_d_meshes`]): with the effect on
/// the object, one in its top visible fill (else its stroke); with it on fills and strokes, one for
/// each of them. Each mesh adds its triangles to `total` as it is built, and the first that takes
/// `total` past `limit` stops with an error before the next is built. With `source`, the side of
/// Revolve (Classic) that Map Art maps a symbol of its document onto is a mesh of its own.
pub(crate) fn revolve_meshes(source: Option<&MapSource>, n: &Node, total: &mut usize, limit: usize) -> Result<Vec<crate::SolidMesh>, String> {
    if is_container(n) {
        return group_meshes(source, n, total, limit);
    }
    let (path, rule) = object_profile(n, "Revolve")?;
    let mut out = vec![];
    if let Some(index) = n.appearance.effects.iter().position(|e| e.visible && is_revolve(&e.id)) {
        let before = n.appearance.effects.get(..index).unwrap_or_default();
        let Some(fx) = n.appearance.effects.get(index) else { return Ok(out) };
        let shapes = object_shapes(n, path, rule, solid_paints(n), before);
        if shapes.iter().all(|s| s.items.is_empty()) {
            return Err("the revolved object has no fill or stroke".into());
        }
        if let [shape] = shapes.as_slice() {
            own_meshes(source, fx, shape)?.into_iter().try_for_each(|m| crate::solids::keep_mesh(&mut out, total, m, limit))?;
            return Ok(out);
        }
        let b = union_bounds(&shapes).ok_or("Revolve requires a shape with at least two anchors")?;
        return members_meshes(source, fx, &shapes, (b, shared_options(&shapes, fx_options(fx))?), total, limit, false);
    }
    let originals: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| crate::paints(i)).collect();
    let Some(own) = own_shape(n, path, rule, originals.iter().map(|i| (*i).clone()).collect()) else { return Ok(out) };
    for (original, item) in originals.into_iter().zip(&own.shape.items) {
        if let Some(index) = item.effects().iter().position(|e| e.visible && is_revolve(&e.id))
            && let Some(fx) = item.effects().get(index)
            && let Some(shape) = own.item(item, original, item.effects().get(..index).unwrap_or_default())
        {
            own_meshes(source, fx, &shape)?.into_iter().try_for_each(|m| crate::solids::keep_mesh(&mut out, total, m, limit))?;
        }
    }
    Ok(out)
}

/// The meshes of the surface Revolve `fx` sweeps from `shape` alone, about its own bounds. None when
/// it has no fill or stroke.
fn own_meshes(source: Option<&MapSource>, fx: &Effect, shape: &Profile) -> Result<Vec<crate::SolidMesh>, String> {
    let Some(item) = surface_item(&shape.items) else { return Ok(vec![]) };
    let b = shape.path.bounds().ok_or("Revolve requires a shape with at least two anchors")?;
    let options = fx_options(fx);
    let numbered = numbered_maps(source, fx, std::slice::from_ref(shape), b, options);
    let (options, art) = match &numbered {
        Some((maps, numbered)) => (numbered.options, numbered.layouts.first().map_or(SideArt::Graphics, |layout| SideArt::Mapped { maps, layout })),
        None => (options, SideArt::Graphics),
    };
    surface_meshes(shape, item, b, fx, options, art, &mut RevolveBudget::default())
}

/// The Map Art of `fx`, when it is Revolve (Classic) and draws it, with the numbered surfaces of
/// `shapes` that it goes on ([`map_layout`]). As on the canvas, shapes without a surface take no maps.
/// Art past the drawing limits is left out, which `source` notes ([`MeshMaps::within`]).
fn numbered_maps(source: Option<&MapSource>, fx: &Effect, shapes: &[Profile], b: Rect, options: Revolve) -> Option<(MeshMaps, Numbered)> {
    let source = source?;
    let p = merged_params(&fx.id, &fx.params);
    let numbered = map_layout(&fx.id, &p, shapes, b, options)?;
    let maps = MeshMaps::of(Some(source.doc), &fx.id, &p)?;
    let maps = maps.within(source, |surface| numbered.surface(surface).map(|s| (s.kind, flat_center(s))))?;
    Some((maps, numbered))
}

/// The art on the side of a surface's mesh ([`surface_meshes`]).
#[derive(Clone, Copy)]
enum SideArt<'a> {
    /// None: another member of the group carries it.
    None,
    /// The graphics of Revolve, when it has some.
    Graphics,
    /// The Map Art of Revolve (Classic), on this surface's place among the numbered ones, `layout`.
    Mapped { maps: &'a MeshMaps, layout: &'a SolidLayout },
}

/// The surface Revolve `fx` sweeps from `shape` about the axis of `b` with `options`, painted with
/// `item`, its fill or stroke, at the shape's opacity (1 for an object of its own), as meshes. When
/// `art` puts art on the side, the side's triangles are a mesh of their own with the point of the
/// unrolled side surface each corner shows ([`crate::MeshGraphics`]), the points the canvas places
/// the graphics by ([`crate::solids::graphics::surface_art`]), after a mesh of the rest (the end
/// caps and the cut sides); Map Art gives each numbered surface with a map a mesh of its own
/// ([`crate::solids::split_mapped`]). As on the canvas, the item's opacity and the shape's apply to
/// the side and its graphics or Map Art together. With Invisible Geometry only the surfaces with a map
/// are given. Otherwise the surface is one mesh. Every mesh carries the item's blending mode, and each without a library surface its
/// gradient or pattern ([`crate::MeshPaint`]), which Invisible Geometry leaves out.
fn surface_meshes(
    shape: &Profile,
    item: &AppearanceItem,
    b: Rect,
    fx: &Effect,
    options: Revolve,
    art: SideArt<'_>,
    sweep: &mut RevolveBudget,
) -> Result<Vec<crate::SolidMesh>, String> {
    let (path, member) = (&shape.path, shape.opacity);
    let bare = matches!(art, SideArt::Mapped { maps, .. } if maps.bare);
    let params = merged_params(&fx.id, &fx.params);
    let material = crate::solids::material::of(&fx.id, &params);
    let surface = crate::solids::material::surface(&fx.id, &params).map(Arc::new);
    let projection = Some(vectorcraft_three_d::revolve_mesh_projection(b, options));
    let (paint, opacity, blend) = paint_of(item);
    let meshes = surface_meshes_of(path, shape.rule, b, fx, options, (&paint, opacity, member), (art, sweep))?;
    let shown = surface.is_none() && !bare;
    let traced = if shown { crate::MeshPaint::outline_art(item, shape) } else { None };
    let mut area = None;
    Ok(meshes
        .into_iter()
        .map(|m| {
            let art = |mesh: &vectorcraft_three_d::Mesh| vectorcraft_three_d::revolve_mesh_art(mesh, b, options);
            let unrolled = m.graphics.as_ref().is_some_and(|g| g.unrolled);
            let paint = if shown {
                crate::MeshPaint::of(item, shape, traced.as_ref(), unrolled.then_some(&mut area), opacity * member, &m.mesh, art)
            } else {
                None
            };
            let averaged = shown && paint.is_none() && crate::solids::is_picture(item.paint());
            crate::SolidMesh { paint, averaged, material, surface: surface.clone(), projection, blend, ..m }
        })
        .collect())
}

/// [`surface_meshes`] in the default material.
fn surface_meshes_of(
    path: &PathData,
    rule: FillRule,
    b: Rect,
    fx: &Effect,
    options: Revolve,
    (paint, opacity, member): (&Paint, f32, f32),
    (art, sweep): (SideArt<'_>, &mut RevolveBudget),
) -> Result<Vec<crate::SolidMesh>, String> {
    let color = crate::solids::mesh_color(paint, opacity * member);
    if let SideArt::Mapped { maps, layout } = art {
        if options.map_runs {
            if maps.bare && !(0..layout.surfaces.len()).any(|k| maps.on(layout.first + k).is_some()) {
                // Hidden geometry still counts against the shared sweep budget.
                sweep.charge_mesh(path, rule, b, options)?;
                return Ok(vec![]);
            }
            let mesh = sweep.mesh_numbered(path, rule, b, options)?;
            return Ok(crate::solids::split_mapped(maps, layout, mesh, color));
        }
        // The whole side is one surface, which one shape carries.
        let map = maps.on(layout.first).filter(|_| !layout.surfaces.is_empty());
        let (side, on_side, rest) = match map {
            Some(_) => {
                let (mesh, on) = vectorcraft_three_d::revolve_mesh_surface(path, rule, b, options)?;
                crate::solids::take_triangles(&mesh, |k, _, _| on.get(k).copied().flatten())
            }
            None if maps.bare => return Ok(vec![]),
            None => (vectorcraft_three_d::Mesh::default(), vec![], sweep.mesh(path, rule, b, options)?),
        };
        let mut out = vec![];
        if !rest.is_empty() && !maps.bare {
            out.push(crate::SolidMesh::plain(rest, color));
        }
        if let Some(map) = map.filter(|_| !side.is_empty()) {
            out.extend(maps.mesh((side, on_side), map, (PlanarFace::Front, Point::ZERO, true), color));
        }
        return Ok(out);
    }
    let list: Vec<crate::MappedGraphic> = if matches!(art, SideArt::Graphics) && fx.id == REVOLVE && options.map_surface {
        crate::solids::mapped_graphics(&merged_params(&fx.id, &fx.params)).into_iter().filter(|g| g.face == crate::PlanarFace::Front).collect()
    } else {
        vec![]
    };
    if list.is_empty() {
        return Ok(vec![crate::SolidMesh::plain(sweep.mesh(path, rule, b, options)?, color)]);
    }
    let (mesh, on) = vectorcraft_three_d::revolve_mesh_surface(path, rule, b, options)?;
    let (mut side, mut rest, mut art) = (vectorcraft_three_d::Mesh::default(), vectorcraft_three_d::Mesh::default(), vec![]);
    for ((t, points), part) in mesh.triangles.iter().zip(&on).zip(&mesh.parts) {
        let corner = |i: u32| {
            let i = i as usize;
            Some((*mesh.positions.get(i)?, *mesh.normals.get(i)?, *mesh.uvs.get(i)?))
        };
        let Some(corners) = t.iter().map(|&i| corner(i)).collect::<Option<Vec<_>>>() else { continue };
        let into = match points {
            Some(points) => {
                art.extend(points);
                &mut side
            }
            None => &mut rest,
        };
        let base = into.positions.len() as u32;
        for (p, n, uv) in corners {
            into.positions.push(p);
            into.normals.push(n);
            into.uvs.push(uv);
        }
        into.triangles.push([base, base + 1, base + 2]);
        into.parts.push(*part);
    }
    let mut out = vec![];
    if !rest.is_empty() {
        out.push(crate::SolidMesh::plain(rest, color));
    }
    if !side.is_empty() {
        let graphics = crate::MeshGraphics {
            face: crate::PlanarFace::Front,
            graphics: list,
            map: None,
            center: Point::ZERO,
            unrolled: true,
            art,
            opacity: 1.0,
            object: (opacity * member).clamp(0.0, 1.0),
            recolor: None,
        };
        out.push(crate::SolidMesh { graphics: Some(graphics), ..crate::SolidMesh::plain(side, color) });
    }
    Ok(out)
}

/// The outline of every face [`revolve_art`] draws for `n`'s Revolve or Revolve (Classic) (`n`
/// already resolved by [`resolve_for`]), in document coordinates: with the
/// effect on the object, the surface in its top visible fill (else its stroke); with it on fills and strokes, one surface for each of
/// them, reshaped by the geometry effects after each one's Revolve; on a group or layer, one for
/// each member, about one shared axis. With the effect on the object, group or layer, also the
/// shadow drawn behind them. The swatches and patterns named by a live-effect plug-in after a fill's
/// or stroke's Revolve are looked up in `doc`. Each face carries the width of the stroke the canvas
/// draws around it ([`surface`]).
pub(crate) fn revolve_face_paths(doc: Option<&Document>, n: &Node) -> Result<crate::solids::wireframe::FacesAndShadow, String> {
    if is_container(n) {
        let index = n
            .appearance
            .effects
            .iter()
            .position(|e| e.visible && is_revolve(&e.id))
            .ok_or("a 3D effect on a group's fill or stroke draws nothing")?;
        let Some(fx) = n.appearance.effects.get(index) else { return Ok((vec![], vec![])) };
        let mut shapes = members(n, "Revolve")?;
        reshape_members(n, n.appearance.effects.get(..index).unwrap_or_default(), &mut shapes);
        let b = union_bounds(&shapes).ok_or("Revolve requires a group holding a shape with at least two anchors")?;
        return shapes_faces(n.id, fx, &shapes, b);
    }
    let (path, rule) = object_profile(n, "Revolve")?;
    if let Some(index) = n.appearance.effects.iter().position(|e| e.visible && is_revolve(&e.id)) {
        let Some(fx) = n.appearance.effects.get(index) else { return Ok((vec![], vec![])) };
        let shapes = object_shapes(n, path, rule, solid_paints(n), n.appearance.effects.get(..index).unwrap_or_default());
        if shapes.iter().all(|s| s.items.is_empty()) {
            return Err("the revolved object has no fill or stroke".into());
        }
        let b = union_bounds(&shapes).ok_or("Revolve requires a shape with at least two anchors")?;
        if let [shape] = shapes.as_slice()
            && let Some(item) = surface_item(&shape.items)
        {
            let options = laid_out(fx, &shapes, b, rule_options(fx, rule));
            let surface = wire_faces(&shape.path, b, fx, options, &mut RevolveBudget::default())?;
            let shadow = if crate::solids::renders_wireframe(fx) { None } else { shadow_of(n.id, fx, &shape.path, item, b, options, None)? };
            return Ok((surface, shadow.into_iter().map(Arc::new).collect()));
        }
        return shapes_faces(n.id, fx, &shapes, b);
    }
    let mut out = vec![];
    // The items' raster effects follow the object's Transform effects, as on the canvas.
    let originals: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| crate::paints(i)).collect();
    let Some(own) = own_shape(n, path, rule, originals.iter().map(|i| (*i).clone()).collect()) else { return Ok((out, vec![])) };
    let mut items = own.shape.items.clone();
    crate::raster::follow_paints(&mut items, &own.ran, n.id.0);
    for (original, item) in originals.into_iter().zip(&items) {
        if let Some(index) = item.effects().iter().position(|e| e.visible && is_revolve(&e.id))
            && let Some(fx) = item.effects().get(index)
            && let Some(shape) = own.item(item, original, original.effects().get(..index).unwrap_or_default())
        {
            let b = shape.path.bounds().ok_or("Revolve requires a shape with at least two anchors")?;
            let surface =
                wire_faces(&shape.path, b, fx, laid_out(fx, std::slice::from_ref(&shape), b, rule_options(fx, rule)), &mut RevolveBudget::default())?;
            let later = item.effects().get(index + 1..).unwrap_or_default();
            out.extend(crate::solids::wireframe::reshaped(surface, later, &GeomContext { doc, ..own.ctx }));
        }
    }
    Ok((out, vec![]))
}

/// The outlines of the faces Revolve `fx` of object or group `id` sweeps from `shapes` about the axis
/// of `b`, and the shadow drawn behind them.
fn shapes_faces(id: NodeId, fx: &Effect, shapes: &[Profile], b: Rect) -> Result<crate::solids::wireframe::FacesAndShadow, String> {
    let options = laid_out(fx, shapes, b, shared_options(shapes, rule_options(fx, FillRule::NonZero))?);
    let mut out = vec![];
    let mut sweep = RevolveBudget::default();
    for s in shapes.iter().filter(|s| surface_item(&s.items).is_some()) {
        out.extend(wire_faces(&s.path, b, fx, Revolve { fill_rule: s.rule, ..options }, &mut sweep)?);
    }
    // In wireframe mode the canvas draws no shadow.
    let shadow = if crate::solids::renders_wireframe(fx) { vec![] } else { group_shadow(id, fx, shapes, b, options, vec![])? };
    Ok((out, shadow))
}

/// The faces Revolve or Revolve (Classic) `fx` sweeps from `path` about the bounds `b` with
/// `options`, each with the width of the stroke the canvas draws around it.
fn wire_faces(path: &PathData, b: Rect, fx: &Effect, options: Revolve, sweep: &mut RevolveBudget) -> Result<Vec<WireFace>, String> {
    if fx.id == CLASSIC_REVOLVE {
        let p = merged_params(&fx.id, &fx.params);
        let facets = sweep.facets(path, b, options)?;
        return Ok(facets.iter().map(|f| WireFace { path: f.path(), stroke: crate::solids::classic::stroke_width(f, &p) }).collect());
    }
    Ok(vectorcraft_three_d::revolve(path, b, options)?.iter().map(|f| WireFace { path: f.path(), stroke: SEAM_WIDTH }).collect())
}

/// The art Revolve `fx` in wireframe mode draws for object `id` from the profiles `paths`, each with
/// its fill rule, all swept about the bounds `b` with `options`: the edges of their faces
/// ([`crate::solids::wireframe::wire_art`]). `None` when a profile can't be swept or past the edge
/// limit, when the canvas draws the source art.
fn wire_art<'a>(id: NodeId, paths: impl IntoIterator<Item = (&'a PathData, FillRule)>, b: Rect, fx: &Effect, options: Revolve) -> Option<Arc<Node>> {
    let options = wire_options(options);
    let mut faces = vec![];
    let mut sweep = RevolveBudget::default();
    for (path, rule) in paths {
        faces.extend(wire_faces(path, b, fx, Revolve { fill_rule: rule, ..options }, &mut sweep).ok()?.into_iter().map(|f| f.path));
    }
    crate::solids::wireframe::wire_art(id, &faces)
}

/// [`revolve_meshes`] of group or layer `n`: one mesh for each member, about one shared axis.
fn group_meshes(source: Option<&MapSource>, n: &Node, total: &mut usize, limit: usize) -> Result<Vec<crate::SolidMesh>, String> {
    let index = n
        .appearance
        .effects
        .iter()
        .position(|e| e.visible && is_revolve(&e.id))
        .ok_or("a 3D effect on a group's fill or stroke draws nothing to export")?;
    let Some(fx) = n.appearance.effects.get(index) else { return Ok(vec![]) };
    let mut shapes = members(n, "Revolve")?;
    reshape_members(n, n.appearance.effects.get(..index).unwrap_or_default(), &mut shapes);
    let b = union_bounds(&shapes).ok_or("Revolve requires a group holding a shape with at least two anchors")?;
    let options = shared_options(&shapes, fx_options(fx))?;
    members_meshes(source, fx, &shapes, (b, options), total, limit, false)
}

/// The meshes of the members `shapes` of a group with Revolve `fx`, each swept about the axis of `b`
/// with `options` and painted with its surface's fill or stroke at its member's opacity, in order.
/// Members with no fill or stroke are left out. Each mesh is counted against `limit`
/// ([`crate::solids::keep_mesh`]) before the next is built. With `rendered`, zero-opacity
/// members add no meshes or triangles to the budget; the shared axis stays the same. With `source`,
/// Map Art goes on the surfaces numbered through the members, and Invisible Geometry leaves out those
/// without a map.
fn members_meshes(
    source: Option<&MapSource>,
    fx: &Effect,
    shapes: &[Profile],
    (b, options): (Rect, Revolve),
    total: &mut usize,
    limit: usize,
    rendered: bool,
) -> Result<Vec<crate::SolidMesh>, String> {
    // The graphics go on the side of the member with the longest profile, as the canvas draws them.
    let longest = if options.map_surface { graphics_member(shapes, b, options) } else { None };
    let maps = numbered_maps(source, fx, shapes, b, options);
    let options = maps.as_ref().map_or(options, |(_, numbered)| numbered.options);
    let mut out = vec![];
    let mut sweep = RevolveBudget::default();
    for (k, s) in shapes.iter().enumerate() {
        let Some(item) = surface_item(&s.items) else { continue };
        if !rendered {
            vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        }
        if rendered && !crate::solids::shadow::casts(item.opacity() * s.opacity) {
            continue;
        }
        let mapped = maps.as_ref().and_then(|(maps, numbered)| Some(SideArt::Mapped { maps, layout: numbered.layouts.get(k)? }));
        let art = mapped.unwrap_or(if longest == Some(k) { SideArt::Graphics } else { SideArt::None });
        for mesh in surface_meshes(s, item, b, fx, options, art, &mut sweep)? {
            crate::solids::keep_mesh(&mut out, total, mesh, limit)?;
        }
    }
    Ok(out)
}

/// The art [`revolve_art_in`] builds, as it is drawn and exported: in Render Settings › Rendered,
/// the image of the lit surface where it can be made, in place of the shaded faces that
/// [`revolve_art_in`] keeps for bounds, hit testing and snapping.
pub fn revolve_art_drawn_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    art_reporting(doc, n, false, Build::Draw, &mut None)
}

/// [`revolve_art_drawn_in`] as the canvas draws it while a 3D and Materials panel control is
/// dragged: a rendered image is made at Low quality, whatever quality the effect holds.
pub fn revolve_art_draft_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    art_reporting(doc, n, false, Build::Draft, &mut None)
}

/// [`revolve_art_in`], or with `expand` Revolve's Expand Appearance art, built for `build`, with
/// the reason a rendered image can't be made kept in `warning`. Item effects separate the shadow
/// plane behind every fill and stroke; opaque Normal object effects keep one image with shadows.
/// Check, Bounds and Draw use the same layer plan.
pub(crate) fn art_reporting(doc: Option<&Document>, n: &Node, expand: bool, build: Build, warning: &mut Option<String>) -> Option<Node> {
    art_with_adjustments(doc, n, expand, build, warning).map(|(art, _)| art)
}

/// [`art_reporting`]'s art and whether the build used a source recolored by the object's own adjustments.
pub(crate) fn art_with_adjustments(
    doc: Option<&Document>,
    n: &Node,
    expand: bool,
    build: Build,
    warning: &mut Option<String>,
) -> Option<(Node, bool)> {
    if !has_revolve(n) {
        return None;
    }
    let recolored =
        crate::rendered::draw_recolored(doc, n, true, build, warning, |source, build, warning| art_from_source(doc, source, expand, build, warning));
    if let Some(art) = recolored {
        return Some((art, true));
    }
    art_from_source(doc, n, expand, build, warning).map(|art| (art, false))
}

/// The Revolve art built from `n` with its source paints.
fn art_from_source(doc: Option<&Document>, n: &Node, expand: bool, build: Build, warning: &mut Option<String>) -> Option<Node> {
    let check_only = build == Build::Check;
    let object = n;
    let n = &*match resolve_for(doc, n, "Revolve", None) {
        Ok(n) => n,
        Err(error) => {
            // Art that has to be resolved draws only the Revolve on the object itself.
            if n.appearance.effects.iter().find(|e| e.visible && is_revolve(&e.id)).is_some_and(crate::renders_image) {
                warning.get_or_insert(error);
            }
            return None;
        }
    };
    if is_container(n) {
        return group_art(doc, n, expand, build, warning).map(|art| without_idle_pathfinder(object, art));
    }
    let (path, rule) = profile(n)?;
    let mut children = vec![];
    let mut copies = Copies::default();
    let mut remaining;
    if let Some(index) = n.appearance.effects.iter().position(|e| e.visible && is_revolve(&e.id)) {
        let fx = n.appearance.effects.get(index)?;
        let shapes = object_shapes(n, path, rule, solid_paints(n), n.appearance.effects.get(..index)?);
        let [shape] = shapes.as_slice() else {
            // Copies with paints of their own are swept about one axis, as a group's members are.
            if check_only && !crate::renders_image(fx) {
                return None;
            }
            let b = union_bounds(&shapes)?;
            let options = shared_options(&shapes, rule_options(fx, FillRule::NonZero)).ok()?;
            let mut art = shapes_art(doc, n, Swept { index, fx, shapes: &shapes, b, options }, expand, build, warning)?;
            art.appearance.effects.retain(|e| !is_revolve(&e.id));
            return Some(art);
        };
        let path = &shape.path;
        // An object's surface uses its top visible fill, falling back to its stroke.
        let item = surface_item(&shape.items)?;
        let later = n.appearance.effects.get(index + 1..).unwrap_or_default();
        let image = surface_image(ImageFor { doc, id: n.id, build, apart: false }, fx, later, shape, warning);
        if check_only || build.gives_up(warning) {
            return None;
        }
        if let Some((behind, image)) = image {
            children.extend(behind);
            children.push(image);
        } else if crate::solids::renders_wireframe(fx) {
            // In wireframe mode the edges of the faces, with no shadow.
            children.push(wire_art(n.id, [(path, rule)], path.bounds()?, fx, fx_options(fx))?);
        } else {
            let (surface, kept) = object_surface(doc, n, shape, fx, expand, later, &mut copies)?;
            if let Some(b) = path.bounds()
                && let Some(shadow) = shadow_of(n.id, fx, path, item, b, rule_options(fx, rule), kept).ok()?
            {
                children.push(Arc::new(shadow));
            }
            children.push(Arc::new(surface));
        }
        // Later geometry acts on the projected art as a whole through container evaluation.
        remaining = past_effect(&n.appearance.effects, index, n.id.0);
        remaining.retain(|e| !is_revolve(&e.id));
    } else {
        // Each item carried by the object's effects keeps the original beside it, which plug-in
        // effects are told they sit on.
        let originals: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| crate::paints(i)).collect();
        let own = own_shape(n, path, rule, originals.iter().map(|i| (*i).clone()).collect())?;
        remaining = without_shown_three_d(crate::without_geometry(&own.ran, n.id.0));
        // The object's Transform effects, applied to the shape above, transform the items' raster
        // effects too.
        let mut items = own.shape.items.clone();
        crate::raster::follow_paints(&mut items, &own.ran, n.id.0);
        // Every item's shadow goes behind every item's art.
        let mut shadows = vec![];
        for (original, item) in originals.into_iter().zip(&items) {
            if let Some(index) = item.effects().iter().position(|e| e.visible && is_revolve(&e.id)) {
                let fx = item.effects().get(index)?;
                if check_only && !crate::renders_image(fx) {
                    continue;
                }
                let shape = own.item(item, original, original.effects().get(..index)?)?;
                let p = &shape.path;
                // Rendered, this fill's or stroke's surface as an image, under the effects after its
                // Revolve, with the shadows on the surface in the image; the shadow plane's images go
                // behind every item's art, as the shaded faces' shadow does.
                let later = item.effects().get(index + 1..).unwrap_or_default();
                let image = surface_image(ImageFor { doc, id: n.id, build, apart: true }, fx, later, &shape, warning);
                if check_only || build.gives_up(warning) {
                    continue;
                }
                if let Some((behind, mut image)) = image {
                    let effects: Vec<Effect> = later.iter().filter(|e| !crate::is_three_d(&e.id)).cloned().collect();
                    for mut plane in behind {
                        Arc::make_mut(&mut plane).appearance.effects = effects.clone();
                        shadows.push(plane);
                    }
                    Arc::make_mut(&mut image).appearance.effects = effects;
                    children.push(image);
                    continue;
                }
                if crate::solids::renders_wireframe(fx) {
                    let mut art = wire_art(n.id, [(p, rule)], p.bounds()?, fx, fx_options(fx))?;
                    Arc::make_mut(&mut art).appearance.effects =
                        item.effects().iter().skip(index + 1).filter(|e| !crate::is_three_d(&e.id)).cloned().collect();
                    children.push(art);
                    continue;
                }
                let (mut art, kept) = object_surface(doc, n, &shape, fx, expand, later, &mut copies)?;
                art.appearance.effects = item.effects().iter().skip(index + 1).filter(|e| !crate::is_three_d(&e.id)).cloned().collect();
                if let Some(b) = p.bounds()
                    && let Some(mut shadow) = shadow_of(n.id, fx, p, item, b, rule_options(fx, rule), kept).ok()?
                {
                    // The shadow keeps its own blur (the light's Softness) below the later effects.
                    shadow.appearance.effects.extend(art.appearance.effects.iter().cloned());
                    crate::solids::flag_solid_art(&mut shadow);
                    shadows.push(Arc::new(shadow));
                }
                crate::solids::flag_solid_art(&mut art);
                children.push(Arc::new(art));
            } else {
                let path = &own.shape.path;
                let item = crate::geometry::with_part(own.flat_item(item), original, path, &GeomContext { doc, ..own.ctx });
                let flat = Appearance { items: vec![item], ..Default::default() };
                children.push(Arc::new(crate::group::shape_node(n.id, path.clone(), rule, flat)));
            }
        }
        children.splice(0..0, shadows);
    }
    let mut art = n.clone();
    art.kind = NodeKind::Group { children, clip: false };
    art.appearance = Appearance { effects: remaining, ..Default::default() }.into();
    crate::solids::flag_solid_art(&mut art);
    Some(art)
}

/// What a rendered image is made for: the object `id` it is art of, the document `doc` whose raster
/// effects resolution it takes, the art `build` it goes in, and whether an item effect needs its
/// shadow plane `apart` from its surface in every build.
#[derive(Clone, Copy)]
struct ImageFor<'a> {
    doc: Option<&'a Document>,
    id: NodeId,
    build: Build,
    apart: bool,
}

/// The rendered image of Revolve `fx` for `to`, swept from `shape` about its own bounds and painted
/// with its surface's fill or stroke; `later` are the effects after `fx`. `None` when `fx` draws no
/// image or `to.build` takes none, and when the image can't be made, with the reason in `warning`:
/// the caller then draws the shaded faces. The image comes in two parts: the shadow plane's images,
/// for the caller to draw behind every fill and stroke ([`crate::solids::rendered::art_apart`]),
/// and the rest when `to.apart` is true. Otherwise opaque Normal solids share one image with shadows.
fn surface_image(to: ImageFor, fx: &Effect, later: &[Effect], shape: &Profile, warning: &mut Option<String>) -> Option<(Vec<Arc<Node>>, Arc<Node>)> {
    let (path, item) = (&shape.path, surface_item(&shape.items)?);
    let p = merged_params(&fx.id, &fx.params);
    let settings = to.build.settings(crate::render_settings(&fx.id, &p).filter(|_| to.build != Build::Vector)?);
    let opacity = item.opacity();
    let result = if crate::solids::rendered::reshapes_paths_only(later) {
        Err(crate::solids::rendered::PATHS_ONLY.into())
    } else if !crate::mapped_graphics(&p).is_empty() || !crate::solids::rendered::takes([item], false) {
        Err(crate::solids::rendered::OPAQUE_ONLY.into())
    } else if let Some(b) = path.bounds() {
        let options = rule_options(fx, shape.rule);
        surface_meshes(shape, item, b, fx, options, SideArt::Graphics, &mut RevolveBudget::default()).and_then(|meshes| {
            let lighting = crate::solids::rendered::lighting(&fx.id, &p);
            let lighting = match crate::solids::rendered::plane_settings(&p, &lighting).filter(|_| crate::solids::shadow::casts(opacity)) {
                Some(shadow) => {
                    let mut caster = vectorcraft_three_d::ShadowCaster::new();
                    let faces = cast_surface(&mut caster, path, b, options, None, &mut RevolveBudget::default())?;
                    crate::solids::rendered::with_receiver(lighting, &caster, shadow, &[faces])
                }
                None => lighting,
            };
            match to.build {
                Build::Bounds => crate::solids::rendered::bounds_art_apart(to.doc, to.id, &lighting, &meshes, settings, to.apart).map(Some),
                Build::Draw | Build::Draft | Build::DrawImage | Build::DraftImage => {
                    crate::solids::rendered::art_apart(to.doc, to.id, &lighting, &meshes, settings, to.apart).map(Some)
                }
                _ => image_for(to, &lighting, &meshes, settings).map(|image| image.map(|image| (vec![], image))),
            }
        })
    } else {
        Err("Revolve requires a shape with at least two anchors".into())
    };
    crate::solids::rendered::reported(result, warning)
}

/// [`surface_image`] of the members `shapes` of a group, every member swept about the axis of `b`
/// with `options` into one image, as the shaded faces draw them in one order. The shaded faces are
/// drawn instead when a member's surface is not a solid color ([`crate::solids::rendered::OPAQUE_ONLY`]),
/// when a member or a group it is in has a blending mode or an opacity mask (the same message), and
/// when a member's surface is below 100% opacity or in a blending mode other than Normal, the
/// member's own opacity included ([`crate::solids::rendered::GROUP_OPAQUE_ONLY`]).
fn members_image(
    to: ImageFor,
    fx: &Effect,
    later: &[Effect],
    shapes: &[Profile],
    b: Rect,
    options: Revolve,
    warning: &mut Option<String>,
) -> Option<Arc<Node>> {
    let p = merged_params(&fx.id, &fx.params);
    let settings = to.build.settings(crate::render_settings(&fx.id, &p).filter(|_| to.build != Build::Vector)?);
    let profiles = shapes.iter().filter(|s| surface_item(&s.items).is_some());
    let surfaces = profiles.clone().filter_map(|s| surface_item(&s.items));
    let result = if profiles.clone().next().is_none() {
        Err("Revolve requires a group holding a shape with a fill or stroke".into())
    } else if crate::solids::rendered::reshapes_paths_only(later) {
        Err(crate::solids::rendered::PATHS_ONLY.into())
    } else if !crate::mapped_graphics(&p).is_empty() || !crate::solids::rendered::takes(surfaces, crate::solids::profiles_have_masks(profiles)) {
        Err(crate::solids::rendered::OPAQUE_ONLY.into())
    } else if !shapes.iter().all(|s| {
        let Some(item) = surface_item(&s.items) else { return true };
        let (paint, opacity, blend) = paint_of(item);
        !crate::solids::shadow::casts(opacity * s.opacity)
            || (crate::solids::mesh_color(&paint, opacity * s.opacity)[3] == 1.0 && blend == vectorcraft_doc::color::BlendMode::Normal)
    }) {
        Err(crate::solids::rendered::GROUP_OPAQUE_ONLY.into())
    } else {
        members_meshes(None, fx, shapes, (b, options), &mut 0, crate::solids::MAX_MESH_TRIANGLES, true).and_then(|meshes| {
            let lighting = crate::solids::rendered::lighting(&fx.id, &p);
            let lighting = match crate::solids::rendered::plane_settings(&p, &lighting) {
                Some(shadow) => {
                    let mut caster = vectorcraft_three_d::ShadowCaster::new();
                    let mut faces = vec![];
                    let mut sweep = RevolveBudget::default();
                    for s in shapes {
                        let Some((_, opacity, _)) = surface_item(&s.items).map(paint_of) else { continue };
                        if crate::solids::shadow::casts(opacity * s.opacity) {
                            faces.push(cast_surface(&mut caster, &s.path, b, Revolve { fill_rule: s.rule, ..options }, None, &mut sweep)?);
                        }
                    }
                    crate::solids::rendered::with_receiver(lighting, &caster, shadow, &faces)
                }
                None => lighting,
            };
            image_for(to, &lighting, &meshes, settings)
        })
    };
    crate::solids::rendered::reported(result, warning)
}

/// The rendered art of `meshes` lit by `lighting` for `to`: for [`Build::Bounds`] its images as
/// rectangles without pixels, for [`Build::Check`] only the check of its limits. Every build uses `to.apart`
/// to choose whether an item effect's shadow plane is separate.
fn image_for(
    to: ImageFor,
    lighting: &crate::solids::rendered::Lighting,
    meshes: &[crate::SolidMesh],
    settings: crate::solids::wireframe::RenderSettings,
) -> Result<Option<Arc<Node>>, String> {
    if to.build == Build::Bounds {
        crate::solids::rendered::bounds_art(to.doc, to.id, lighting, meshes, settings, to.apart).map(Some)
    } else {
        crate::solids::rendered::art(to.doc, to.id, lighting, meshes, settings, to.apart, to.build == Build::Check)
    }
}

/// The members' `surfaces`, or runs of their faces, in order, from the [`Scope`] at `level` of each
/// one's `Profile::scopes` inward: consecutive surfaces that share a scope go in one group with its
/// opacity, blending mode and opacity mask, so each applies once, to the faces it holds together.
pub(crate) fn scoped<'a>(id: NodeId, surfaces: Vec<(&'a [Scope], Arc<Node>)>, level: usize) -> Vec<Arc<Node>> {
    fn close(id: NodeId, run: &mut Vec<(&[Scope], Arc<Node>)>, scope: Option<&Scope>, level: usize, out: &mut Vec<Arc<Node>>) {
        if let Some(scope) = scope {
            out.push(Arc::new(scope.group(id, scoped(id, std::mem::take(run), level + 1))));
        }
    }
    let mut out = vec![];
    let mut run = vec![];
    let mut scope: Option<&'a Scope> = None;
    for (scopes, s) in surfaces {
        let at = scopes.get(level);
        if at.map(|a| a.key) != scope.map(|s| s.key) {
            close(id, &mut run, scope, level, &mut out);
            scope = at;
        }
        if scope.is_some() {
            run.push((scopes, s));
        } else {
            out.push(s);
        }
    }
    close(id, &mut run, scope, level, &mut out);
    out
}

/// What a face can paint, to tell whether two faces overlap: the convex hull of the points and
/// control points of its outline, which holds the outline, and the hull's box grown by half the
/// seam stroke.
pub(crate) struct Coverage {
    pub(crate) bounds: Rect,
    hull: Vec<Point>,
}

impl Coverage {
    /// `None` for a face with no outline and no box.
    pub(crate) fn of(face: &Node) -> Option<Coverage> {
        let points: Vec<Point> = match face.path_data() {
            Some(path) => path
                .to_bezpath()
                .elements()
                .iter()
                .flat_map(|e| match *e {
                    PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
                    PathEl::QuadTo(a, b) => vec![a, b],
                    PathEl::CurveTo(a, b, c) => vec![a, b, c],
                    PathEl::ClosePath => vec![],
                })
                .collect(),
            None => {
                let b = face.visual_bounds()?;
                vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]
            }
        };
        let hull = convex_hull(points);
        let first = *hull.first()?;
        let reach = SEAM_WIDTH / 2.0;
        let bounds = hull.iter().fold(Rect::from_points(first, first), |b, p| b.union_pt(*p)).inflate(reach, reach);
        Some(Coverage { bounds, hull })
    }

    /// Do the two faces' hulls, each grown by half the seam stroke, overlap? A test of the
    /// separating axes of their edges and of the page's axes: `true` whenever they overlap, and
    /// sometimes near a corner when they don't.
    pub(crate) fn meets(&self, other: &Coverage) -> bool {
        fn normals(hull: &[Point]) -> impl Iterator<Item = Vec2> + '_ {
            (0..hull.len()).filter_map(|i| {
                let (a, b) = (hull.get(i)?, hull.get((i + 1) % hull.len())?);
                Some(Vec2::new(a.y - b.y, b.x - a.x))
            })
        }
        let axes = [Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)].into_iter().chain(normals(&self.hull)).chain(normals(&other.hull));
        let span = |hull: &[Point], axis: Vec2| {
            hull.iter().map(|p| p.to_vec2().dot(axis)).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
        };
        axes.filter(|axis| axis.hypot() > 0.0).all(|axis| {
            let ((a0, a1), (b0, b1)) = (span(&self.hull, axis), span(&other.hull, axis));
            let gap = SEAM_WIDTH * axis.hypot();
            b0 - a1 < gap && a0 - b1 < gap
        })
    }
}

/// The convex hull of `points`, counterclockwise in a y-up frame, without repeated points.
fn convex_hull(mut points: Vec<Point>) -> Vec<Point> {
    points.retain(|p| p.is_finite());
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    // One side of the hull from the first point to the last, without the last.
    fn side<'a>(points: impl Iterator<Item = &'a Point>) -> Vec<Point> {
        let mut chain: Vec<Point> = vec![];
        for &p in points {
            while let [.., o, a] = chain[..]
                && (a - o).cross(p - o) <= 0.0
            {
                chain.pop();
            }
            chain.push(p);
        }
        chain.pop();
        chain
    }
    let mut hull = side(points.iter());
    hull.extend(side(points.iter().rev()));
    hull
}

/// Do boxes `a` and `b` overlap with some area?
pub(crate) fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// [`art`] of group or layer `n`: every member swept about one axis on the bounds of all of them,
/// each in its own paint. Every member's faces are drawn in one back-to-front order. `None` when
/// the effect is only on the group's own fills or strokes or when its members can't be revolved.
/// Rendered opaque Normal members share one image with their shadows in every build.
fn group_art(doc: Option<&Document>, n: &Node, expand: bool, build: Build, warning: &mut Option<String>) -> Option<Node> {
    let check_only = build == Build::Check;
    let index = n.appearance.effects.iter().position(|e| e.visible && is_revolve(&e.id))?;
    let fx = n.appearance.effects.get(index)?;
    if check_only && !crate::renders_image(fx) {
        return None;
    }
    let prepared = members(n, "Revolve").and_then(|mut shapes| {
        reshape_members(n, n.appearance.effects.get(..index).unwrap_or_default(), &mut shapes);
        let b = union_bounds(&shapes).ok_or("Revolve requires a group holding a shape with at least two anchors")?;
        let options = shared_options(&shapes, rule_options(fx, FillRule::NonZero))?;
        Ok((shapes, b, options))
    });
    let (shapes, b, options) = match prepared {
        Ok(prepared) => prepared,
        Err(e) => {
            // In rendered mode the reason the members can't be revolved is reported, as the reason
            // an image can't be made is; the canvas then draws the source art.
            if crate::renders_image(fx) {
                warning.get_or_insert(e);
            }
            return None;
        }
    };
    shapes_art(doc, n, Swept { index, fx, shapes: &shapes, b, options }, expand, build, warning)
}

/// The shapes a Revolve sweeps about one axis: the members of a group, or the copies of one object.
#[derive(Clone, Copy)]
struct Swept<'a> {
    /// The place of `fx` among the effects of the object or group.
    index: usize,
    fx: &'a Effect,
    shapes: &'a [Profile],
    /// The bounds of every shape together, whose axis they are swept about.
    b: Rect,
    /// The options every shape is swept with ([`shared_options`]).
    options: Revolve,
}

/// The art of object or group `n`, whose Revolve sweeps several shapes ([`group_art`]).
fn shapes_art(doc: Option<&Document>, n: &Node, swept: Swept, expand: bool, build: Build, warning: &mut Option<String>) -> Option<Node> {
    let Swept { index, fx, shapes, b, options } = swept;
    let check_only = build == Build::Check;
    // Rendered, one image of every member's surface, with the shadows of every light on the
    // surfaces and on the shadow plane; the shaded faces when it can't be made.
    let later = n.appearance.effects.get(index + 1..).unwrap_or_default();
    let image = members_image(ImageFor { doc, id: n.id, build, apart: false }, fx, later, shapes, b, options, warning);
    if check_only || build.gives_up(warning) {
        return None;
    }
    if let Some(image) = image {
        return Some(built_group(n, index, vec![image]));
    }
    if crate::solids::renders_wireframe(fx) {
        // In wireframe mode the edges of every member's faces, with no shadow.
        let paths =
            shapes.iter().filter(|s| surface_item(&s.items).is_some() && !s.scopes.iter().any(|s| s.exclude_effect_paint)).map(|s| (&s.path, s.rule));
        return Some(built_group(n, index, vec![wire_art(n.id, paths, b, fx, options)?]));
    }
    let trim = expand && !later.iter().any(|e| e.visible && is_geometry(&e.id));
    let mut surfaces = vec![];
    // The faces each member's surface kept for the shadow, member by member.
    let mut kept = vec![];
    // Whether each member's faces lie over an underlay of themselves ([`surface`]).
    let mut seals = vec![];
    let mut opaque = true;
    // The graphics go once, on the side of the member with the longest profile. Without graphics
    // no member is measured for them.
    let p = merged_params(&fx.id, &fx.params);
    let mapped = fx.id == REVOLVE && !crate::solids::mapped_graphics(&p).is_empty();
    let longest = if mapped { graphics_member(shapes, b, options) } else { None };
    // Revolve (Classic)'s mapped art goes on the surfaces numbered through every member. With
    // Invisible Geometry a member that carries none leaves its faces out too.
    let layered = takes_layers(shapes, false);
    let numbered = map_layout(&fx.id, &p, shapes, b, options);
    let map_art = numbered.as_ref().and_then(|_| map_art_of(doc, &fx.id, &p, (shapes, layered)));
    let mut options = numbered.as_ref().map_or(options, |numbered| numbered.options);
    let layouts = numbered.as_ref().map_or(&[][..], |numbered| numbered.layouts.as_slice());
    // Member `k`'s surface with its opacity and blending mode; `None` for a member with no fill or
    // stroke.
    let member = |k: usize, s: &Profile, options: Revolve, copies: &mut Copies, maps: Option<PlacedMaps<'_, '_>>, dropped: &mut bool| {
        let item = surface_item(&s.items)?;
        // The opacity and blending of the member and the groups it is in apply through its scopes.
        let (paint, opacity, blend) = paint_of(item);
        // A member with transparency of its own keeps every face, as a transparent object does.
        let trim = trim && s.scopes.is_empty();
        let doc = doc.filter(|_| longest == Some(k));
        let cast = casts(fx, opacity * s.opacity);
        let options = Revolve { fill_rule: s.rule, ..options };
        Some((opacity, blend, surface(doc, n, &s.path, b, options, fx, paint, opacity, blend, trim, copies, cast, maps, layered, dropped)))
    };
    // If a numbered sweep fails or the art exceeds the shared limits, every member draws without maps.
    let all = |options: Revolve, with_art: bool| {
        let (mut copies, mut budget, mut dropped) = (Copies::default(), MapBudget::default(), false);
        let mut built = Vec::with_capacity(shapes.len());
        for (k, s) in shapes.iter().enumerate() {
            let maps = map_art.as_ref().filter(|_| with_art).zip(layouts.get(k)).map(|(art, layout)| PlacedMaps { art, layout, budget: &mut budget });
            built.push(member(k, s, options, &mut copies, maps, &mut dropped));
            // Nothing more is built for a member past the limits, or for art that is left out.
            if dropped || matches!(built.last(), Some(Some((_, _, None)))) {
                break;
            }
        }
        (built, dropped)
    };
    let (mut members, dropped) = all(options, map_art.is_some());
    if dropped {
        crate::note_incomplete_effect();
        if expand {
            return None;
        }
        options.map_runs = false;
        members = all(options, false).0;
    }
    for (s, built) in shapes.iter().zip(members) {
        let Some((opacity, blend, built)) = built else {
            kept.push(None);
            continue;
        };
        opaque &= opacity >= 1.0 && blend == Default::default() && s.scopes.is_empty();
        let (depths, art, faces, seal, over) = built?;
        surfaces.push((depths, art, s.scopes.as_slice(), over));
        kept.push(faces);
        seals.push(seal);
    }
    // The faces of a member whose surface takes an underlay lie over one, run by run in the one
    // order of every member's faces ([`sealed_runs`]).
    let seal = |member: usize| seals.get(member) == Some(&true);
    if surfaces.is_empty() {
        return None;
    }
    let plain = surfaces.iter().all(|(depths, s, ..)| matches!(&s.kind, NodeKind::Group { children, clip: false } if children.len() == depths.len()));
    // A classic surface whose gradient has transparent stops carries an opacity mask: its faces go
    // in runs, as a transparent member's do, and each run carries the mask.
    let masks: Vec<Option<Box<vectorcraft_doc::OpacityMask>>> = surfaces.iter().map(|(_, s, ..)| s.extras().mask.clone()).collect();
    let opaque = opaque && masks.iter().all(Option::is_none);
    let children = if !plain {
        scoped(n.id, surfaces.into_iter().map(|(_, s, scopes, over)| (scopes, Arc::new(over.whole(n.id, s, |s| s)))).collect(), 0)
    } else {
        let count = surfaces.len();
        let mut faces = vec![];
        let mut overs = Vec::with_capacity(count);
        for (member, (drawn, s, scopes, over)) in surfaces.into_iter().enumerate() {
            overs.push(over);
            let (opacity, blend) = (s.opacity, s.blend);
            if let NodeKind::Group { children, .. } = s.kind {
                // Each face with its member and its place among the faces of that member.
                let drawn = drawn.into_iter().zip(children).enumerate();
                faces.extend(drawn.map(|(k, (drawn, face))| (drawn, (member, k), opacity, blend, scopes, face)));
            }
        }
        // A stable sort: faces at the same depth keep the members' order. Overlapping faces, of one
        // member or of two, then go in the order of their depths where they overlap.
        faces.sort_by(|a, b| a.0.depth.total_cmp(&b.0.depth));
        let order = crate::solids::surface_order(faces.iter().map(|(d, ..)| (d.points.as_slice(), d.plane, d.depth)));
        let faces = in_order(faces, &order);
        if opaque {
            // The faces with mapped art go as late as they can, and the layers of mapped art over all
            // of the faces.
            let places: Vec<(usize, usize)> = faces.iter().map(|(_, place, ..)| *place).collect();
            let around = layers::around_art(&overs, &places);
            let over = layers::drawn_over(n.id, &overs, &in_order(places, &around));
            let faces = in_order(faces, &around).into_iter().map(|(_, (member, _), .., face)| (member, face)).collect();
            vec![Arc::new(Node::group(n.id, sealed_runs(n.id, faces, seal).into_iter().chain(over).collect()))]
        } else {
            // An opaque member's face goes in the order on its own. The faces of a member with
            // transparency share a run, one group with the opacity and blending mode of its fill or
            // stroke, and its scopes group runs further. Such a face joins its member's last run
            // unless a face drawn after that run overlaps it: only then does the member split,
            // where one group can't be both behind and in front of another face.
            struct Run<'a> {
                member: Option<usize>,
                // The member the faces are of.
                of: usize,
                scopes: &'a [Scope],
                bounds: Rect,
                faces: Vec<Arc<Node>>,
                cover: Vec<Coverage>,
                opacity: f32,
                blend: vectorcraft_doc::color::BlendMode,
            }
            let mut runs: Vec<Run> = vec![];
            let mut last_run = vec![None; count];
            // Past this many tests a face starts a run of its own, which never draws out of order.
            let mut budget = MAX_OVERLAP_TESTS;
            for (_, (member, _), opacity, blend, scopes, face) in faces {
                let paints = opacity > 0.0 && scopes.iter().all(|s| s.opacity > 0.0);
                let Some(cover) = Coverage::of(&face).filter(|_| paints) else {
                    // A face that paints nothing goes in the order on its own and overlaps nothing.
                    runs.push(Run { member: None, of: member, scopes, bounds: Rect::ZERO, faces: vec![face], cover: vec![], opacity, blend });
                    continue;
                };
                let masked = masks.get(member).is_some_and(Option::is_some);
                if opacity >= 1.0 && blend == Default::default() && scopes.is_empty() && !masked {
                    runs.push(Run { member: None, of: member, scopes, bounds: cover.bounds, faces: vec![face], cover: vec![cover], opacity, blend });
                    continue;
                }
                let mut clear = |r: &Run| {
                    budget = budget.saturating_sub(1);
                    if !overlaps(r.bounds, cover.bounds) {
                        return budget > 0;
                    }
                    budget = budget.saturating_sub(r.cover.len());
                    budget > 0 && r.cover.iter().all(|c| !overlaps(c.bounds, cover.bounds) || !c.meets(&cover))
                };
                let joins =
                    last_run.get(member).copied().flatten().filter(|&i: &usize| runs.get(i + 1..).is_some_and(|later| later.iter().all(&mut clear)));
                match joins.and_then(|i| runs.get_mut(i)) {
                    Some(run) => {
                        run.bounds = run.bounds.union(cover.bounds);
                        run.faces.push(face);
                        run.cover.push(cover);
                    }
                    None => {
                        if let Some(last) = last_run.get_mut(member) {
                            *last = Some(runs.len());
                        }
                        runs.push(Run {
                            member: Some(member),
                            of: member,
                            scopes,
                            bounds: cover.bounds,
                            faces: vec![face],
                            cover: vec![cover],
                            opacity,
                            blend,
                        });
                    }
                }
            }
            // Consecutive faces of opaque members on their own wait in `solo` and go over an
            // underlay of their member's faces, run by run ([`sealed_runs`]).
            let mut out: Vec<(&[Scope], Arc<Node>)> = Vec::with_capacity(runs.len());
            let mut solo: Vec<(usize, Arc<Node>)> = vec![];
            for mut r in runs {
                // A face on its own needs a group only for the opacity or blending mode of its fill or stroke.
                if r.member.is_none() && r.opacity >= 1.0 && r.blend == Default::default() {
                    let Some(face) = r.faces.pop() else { continue };
                    if r.scopes.is_empty() && !r.cover.is_empty() {
                        solo.push((r.of, face));
                    } else {
                        out.extend(sealed_runs(n.id, std::mem::take(&mut solo), seal).into_iter().map(|face| (&[][..], face)));
                        out.push((r.scopes, face));
                    }
                    continue;
                }
                out.extend(sealed_runs(n.id, std::mem::take(&mut solo), seal).into_iter().map(|face| (&[][..], face)));
                let mut group = match r.member.filter(|m| seal(*m)).and_then(|_| sealed_run(n.id, &r.faces)) {
                    Some(sealed) => sealed,
                    None => Node::group(n.id, r.faces),
                };
                group.opacity = r.opacity;
                group.blend = r.blend;
                if let Some(mask) = r.member.and_then(|m| masks.get(m)).cloned().flatten() {
                    group.extras_mut().mask = Some(mask);
                }
                out.push((r.scopes, Arc::new(group)));
            }
            out.extend(sealed_runs(n.id, solo, seal).into_iter().map(|face| (&[][..], face)));
            scoped(n.id, out, 0)
        }
    };
    // One shadow for every member's surface, behind them all.
    let mut children = children;
    children.splice(0..0, group_shadow(n.id, fx, shapes, b, options, kept).ok()?);
    Some(built_group(n, index, children))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, BezPath};
    use serde_json::json;
    use vectorcraft_doc::{Document, NodeId};
    fn profile_node() -> Node {
        let mut b = BezPath::new();
        b.move_to((100.0, 40.0));
        b.line_to((130.0, 60.0));
        b.line_to((130.0, 140.0));
        b.line_to((100.0, 160.0));
        Node::path(NodeId(1), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(Color::rgb(0.8, 0.2, 0.1)), Paint::None, 0.0))
    }
    fn fx() -> Effect {
        crate::new_effect(REVOLVE, &json!({})).unwrap()
    }

    #[test]
    fn wire_art_sweeps_a_dense_profile_without_mapping_its_runs() {
        let mut path = BezPath::new();
        for i in 0..1200 {
            let (near, far) = (20.0 + f64::from(i) * 0.1, 400.0 - f64::from(i) * 0.1);
            path.move_to((near, near));
            path.line_to((far, near));
            path.line_to((far, far));
            path.line_to((near, far));
            path.close_path();
        }
        let path = PathData::from_bezpath(&path);
        let bounds = path.bounds().unwrap();
        let params = json!({
            "surface": "wireframe", "angle": 1, "cap": false, "mapRuns": true,
            "mapArt": [{"surface": 1, "symbol": "Mark"}]
        });
        let fx = crate::new_effect(CLASSIC_REVOLVE, &params).unwrap();
        let options = fx_options(&fx);
        assert!(options.map_runs);
        assert!(vectorcraft_three_d::revolve_facets(&path, bounds, options).is_err());
        let wire = wire_art(NodeId(1), [(&path, FillRule::NonZero)], bounds, &fx, options).unwrap();
        assert!(matches!(&wire.kind, NodeKind::Group { children, .. } if !children.is_empty()));
    }

    #[test]
    fn zero_opacity_members_do_not_spend_the_rendered_mesh_budget() {
        let visible = profile_node();
        let mut invisible = profile_node();
        invisible.id = NodeId(2);
        invisible.opacity = 0.0;
        let mut group = Node::group(NodeId(10), vec![Arc::new(visible), Arc::new(invisible)]);
        let fx = crate::new_effect(REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap();
        let shapes = members(&group, "Revolve").unwrap();
        let b = union_bounds(&shapes).unwrap();
        let options = shared_options(&shapes, fx_options(&fx)).unwrap();
        let exported = members_meshes(None, &fx, &shapes, (b, options), &mut 0, usize::MAX, false).unwrap();
        assert_eq!(exported.len(), 2);
        let limit = exported[0].mesh.triangles.len();
        assert!(members_meshes(None, &fx, &shapes, (b, options), &mut 0, limit, false).is_err());
        let mut total = 0;
        let rendered = members_meshes(None, &fx, &shapes, (b, options), &mut total, limit, true).unwrap();
        assert_eq!(rendered.len(), 1);
        assert_eq!(total, limit);
        assert_eq!(rendered[0].projection, exported[0].projection);
        group.appearance.effects.push(fx);
        assert_eq!(crate::rendered_warning(&Document::new(400.0, 400.0), &group), None);
        let art = revolve_art_drawn_in(None, &group).unwrap();
        let mut images = 0;
        art.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
        assert!(images > 0);
    }
    #[test]
    fn seam_strokes_stay_within_half_a_stroke_width_of_each_face() {
        use kurbo::Shape;
        for shade in [false, true] {
            for angle in [110.0, 360.0] {
                let mut n = profile_node();
                n.appearance.effects.push(
                    crate::new_effect(
                        REVOLVE,
                        &json!({
                            "offset":20,"rotationX":-18,"segments":24,"cap":true,
                            "shade":shade,"angle":angle
                        }),
                    )
                    .unwrap(),
                );
                for art in [revolve_art(&n).unwrap(), expand_revolve_art(&n).unwrap()] {
                    let mut checked = 0;
                    art.walk(&mut |face| {
                        let Some(path) = face.path_data() else { return };
                        for item in &face.appearance.items {
                            let AppearanceItem::Stroke(stroke) = item else { continue };
                            let bounds = path.bounds().unwrap().inflate(stroke.width / 2.0 + 0.005, stroke.width / 2.0 + 0.005);
                            let ink = crate::stroke::line_outline(&path.to_bezpath(), stroke, stroke.width, 0.001).bounding_box();
                            assert!(
                                bounds.contains_rect(ink),
                                "seam protrudes beyond its overlap: {ink:?}, {bounds:?}, shade {shade}, sweep {angle}"
                            );
                            checked += 1;
                        }
                    });
                    assert!(checked > 20);
                }
            }
        }
    }
    #[test]
    fn smooth_shading_is_automatic_and_non_solid_paints_keep_their_base_paint() {
        let mut n = profile_node();
        n.appearance.effects.push(fx());
        assert!(!n.appearance.effects[0].params.as_object().unwrap().contains_key("smoothShading"));
        let smooth = revolve_art(&n).unwrap();
        assert!(
            smooth.children().unwrap()[0].children().unwrap().iter().any(|face| {
                matches!(face.appearance.items.first(), Some(AppearanceItem::Fill(fill)) if matches!(fill.paint, Paint::Gradient(_)))
            })
        );
        n.appearance.effects[0].params["smoothShading"] = json!(false);
        assert_eq!(revolve_art(&n), Some(smooth.clone()));
        n.appearance.effects[0].params["smoothShading"] = json!(true);
        assert_eq!(revolve_art(&n), Some(smooth));
        use vectorcraft_doc::color::{Gradient, GradientPaint};
        let base = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        n.appearance.set_fill(base.clone());
        let art = revolve_art(&n).unwrap();
        let faces = art.children().unwrap()[0].children().unwrap();
        assert!(faces.iter().all(|f| matches!(f.appearance.items.first(), Some(AppearanceItem::Fill(fill)) if fill.paint == base)));
        assert!(faces.iter().any(|f| f.appearance.items.iter().any(|item| {
            matches!(item, AppearanceItem::Fill(fill) if matches!(&fill.paint, Paint::Gradient(g) if g.gradient.stops.iter().all(|s| s.color == Color::BLACK) && g.gradient.stops[0].opacity != g.gradient.stops[1].opacity))
        })));
        assert_eq!(expand_revolve_art(&n), Some(art), "unknown paint opacity keeps complete surfaces");
    }
    #[test]
    fn missing_cap_parameter_defaults_on_and_explicit_false_restores_open_ends() {
        let mut n = profile_node();
        let mut effect = fx();
        effect.params["offset"] = json!(20);
        effect.params["rotationX"] = json!(-35);
        effect.params.as_object_mut().unwrap().remove("cap");
        n.appearance.effects.push(effect);
        let capped = revolve_art(&n).unwrap();
        n.appearance.effects[0].params["cap"] = json!(false);
        let uncapped = revolve_art(&n).unwrap();
        assert_ne!(uncapped, capped);
        n.appearance.effects[0].params["cap"] = json!(true);
        assert_eq!(revolve_art(&n), Some(capped));
        n.appearance.effects[0].params["cap"] = json!(false);
        assert_eq!(revolve_art(&n), Some(uncapped));
    }
    #[test]
    fn source_stays_editable_surface_moves_and_hidden_effect_restores_it() {
        let mut n = profile_node();
        let before = n.path_data().unwrap().clone();
        n.appearance.effects.push(fx());
        let a = revolve_art(&n).unwrap();
        assert!(!a.children().unwrap().is_empty());
        assert_eq!(n.path_data().unwrap(), &before);
        let b = a.visual_bounds().unwrap();
        n.transform(Affine::translate((80.0, 20.0)), false);
        let moved = revolve_art(&n).unwrap().visual_bounds().unwrap();
        assert!((moved.x0 - b.x0 - 80.0).abs() < 1e-6 && (moved.y0 - b.y0 - 20.0).abs() < 1e-6);
        n.appearance.effects[0].visible = false;
        assert!(revolve_art(&n).is_none());
    }
    #[test]
    fn item_effect_and_transparency_are_scoped_to_whole_surface() {
        let mut n = profile_node();
        n.opacity = 0.6;
        n.appearance.items[0].effects_mut().push(fx());
        if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
            f.opacity = 0.4;
        }
        let a = revolve_art(&n).unwrap();
        assert_eq!(a.opacity, 0.6);
        let surface = &a.children().unwrap()[0];
        assert_eq!(surface.opacity, 0.4);
        assert!(!surface.children().unwrap().is_empty());
        assert!(surface.children().unwrap().iter().all(|c| c.opacity == 1.0 && !has_revolve(c)));
    }
    #[test]
    fn a_fill_without_the_revolve_keeps_the_even_odd_hole() {
        use craft_geom::FillRule;
        use craft_geom::hit::fill_contains;
        // Two nested squares drawn in the same direction: only the even-odd rule leaves a hole.
        let [outer, inner] = [(100.0, 200.0), (130.0, 170.0)].map(|(lo, hi)| {
            let mut b = BezPath::new();
            b.move_to((lo, lo));
            b.line_to((hi, lo));
            b.line_to((hi, hi));
            b.line_to((lo, hi));
            b.close_path();
            PathData::from_bezpath(&b)
        });
        let flat = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.1, 0.3, 0.9))));
        for id in [REVOLVE, CLASSIC_REVOLVE] {
            let mut top = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.8, 0.2, 0.1))));
            top.effects_mut().push(crate::new_effect(id, &json!({})).unwrap());
            let appearance = Appearance { items: vec![flat.clone(), top], ..Default::default() };
            let members = vec![
                Arc::new(Node::path(NodeId(2), outer.clone(), Appearance::default())),
                Arc::new(Node::path(NodeId(3), inner.clone(), Appearance::default())),
            ];
            let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: members, rule: FillRule::EvenOdd });
            compound.appearance = appearance.clone().into();
            let both = PathData::new(outer.subpaths.iter().chain(&inner.subpaths).cloned().collect());
            let path = crate::group::shape_node(NodeId(1), both, FillRule::EvenOdd, appearance);
            for (n, shape) in [(compound, "compound path"), (path, "path")] {
                for (art, how) in [(revolve_art(&n), "live"), (expand_revolve_art(&n), "expanded")] {
                    let what = format!("{id} on the top fill of a {shape}, {how}");
                    let art = art.unwrap_or_else(|| panic!("{what}"));
                    let children = art.children().unwrap();
                    let plain: Vec<usize> = (0..children.len())
                        .filter(|&i| children[i].appearance.items == [flat.clone()] && children[i].path_data().is_some())
                        .collect();
                    let [index] = plain[..] else { panic!("{what}: one flat child, got {plain:?}") };
                    let NodeKind::Path { path, rule, .. } = &children[index].kind else { panic!("{what}: a path") };
                    assert_eq!(*rule, FillRule::EvenOdd, "{what}");
                    let bez = path.to_bezpath();
                    assert!(fill_contains(&bez, *rule, Point::new(110.0, 150.0)), "{what}: the ring is filled");
                    assert!(!fill_contains(&bez, *rule, Point::new(150.0, 150.0)), "{what}: the hole stays open");
                    assert!(index + 1 < children.len(), "{what}: the revolved art is drawn above");
                }
            }
        }
    }
    #[test]
    fn export_bakes_faces_with_unique_ids_and_no_revolve_effects() {
        let mut d = Document::new(300.0, 300.0);
        let mut n = profile_node();
        n.id = d.alloc_id();
        n.appearance.effects.push(fx());
        let mut stroke = |_: &mut Document, _: &PathData, _: craft_geom::FillRule, _: &vectorcraft_doc::StrokeLayer| None;
        let art = crate::expand_leaf(&mut d, &n, &mut stroke).unwrap();
        let mut ids = std::collections::HashSet::new();
        fn visit(n: &Node, ids: &mut std::collections::HashSet<NodeId>) {
            assert!(ids.insert(n.id));
            assert!(!has_revolve(n));
            for c in n.children().into_iter().flatten() {
                visit(c, ids);
            }
        }
        visit(&art, &mut ids);
        assert!(ids.len() > 50);
    }

    #[test]
    fn visible_surface_option_only_affects_expansion_and_can_keep_all_faces() {
        let mut n = profile_node();
        n.appearance.effects.push(fx());
        let source = n.path_data().unwrap().clone();
        let live = revolve_art(&n).unwrap();
        let expanded = expand_revolve_art(&n).unwrap();
        let count = |n: &Node| n.children().unwrap()[0].children().unwrap().len();
        assert!(count(&expanded) < count(&live) * 3 / 4, "hidden back surfaces are removed");
        assert_eq!(crate::bake_appearance(None, &n), Some(live.clone()), "other baking retains the full surface");
        n.appearance.effects[0].params["expandVisibleOnly"] = json!(false);
        assert_eq!(revolve_art(&n), Some(live.clone()), "the live view ignores the expansion setting");
        assert_eq!(expand_revolve_art(&n), Some(live));
        assert_eq!(n.path_data(), Some(&source));
        n.appearance.effects[0].params["expandVisibleOnly"] = json!(true);
        assert_eq!(expand_revolve_art(&n), Some(expanded.clone()));
        // Per-item Revolve uses the same option, without trimming another item's artwork.
        let effect = n.appearance.effects.remove(0);
        n.appearance.items[0].effects_mut().push(effect);
        assert_eq!(expand_revolve_art(&n).unwrap().children().unwrap()[0], expanded.children().unwrap()[0]);
    }

    /// A closed rectangle `x` to `x + 10` across, filled solid.
    fn member(id: u64, x: f64) -> Arc<Node> {
        let mut b = BezPath::new();
        b.move_to((x, 0.0));
        b.line_to((x + 10.0, 0.0));
        b.line_to((x + 10.0, 40.0));
        b.line_to((x, 40.0));
        b.close_path();
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(Color::rgb(0.8, 0.2, 0.1)), Paint::None, 0.0)))
    }

    fn group_with(params: Value, children: Vec<Arc<Node>>) -> Node {
        let mut g = Node::group(NodeId(9), children);
        g.appearance.effects.push(crate::new_effect(REVOLVE, &params).unwrap());
        g
    }

    #[test]
    fn a_groups_members_share_the_axis_on_the_edge_of_them_all() {
        let mut hidden = (*member(3, -500.0)).clone();
        hidden.visible = false;
        let nested = Arc::new(Node::group(NodeId(5), vec![member(4, 90.0)]));
        let children = vec![member(1, 0.0), nested, Arc::new(hidden)];
        // Left edge, 5 pt out: the axis at -5, the far wall (100) 105 from it.
        let g = group_with(json!({"segments":32,"offset":5,"rotationX":0}), children.clone());
        let b = revolve_art(&g).unwrap().visual_bounds().unwrap();
        assert!((b.x0 + 110.0).abs() < 1.5 && (b.x1 - 100.0).abs() < 1.5, "{b:?}");
        // Right edge, 5 pt out: the axis at 105, the far wall (0) 105 from it.
        let g = group_with(json!({"segments":32,"offset":5,"edge":"right","rotationX":0}), children);
        let b = revolve_art(&g).unwrap().visual_bounds().unwrap();
        assert!((b.x1 - 210.0).abs() < 1.5 && (b.x0 - 0.0).abs() < 1.5, "{b:?}");
    }

    #[test]
    fn opaque_members_share_one_back_to_front_order() {
        let g = group_with(json!({"segments":16}), vec![member(1, 0.0), member(2, 50.0)]);
        let art = revolve_art(&g).unwrap();
        assert_eq!(art.children().unwrap().len(), 1, "one order for every face");
        assert!(art.children().unwrap()[0].children().unwrap().len() > 16);
    }

    /// The opacities and blending modes of the groups a face is drawn in, outermost first, leaving
    /// out groups with neither.
    type Chain = Vec<(f32, vectorcraft_doc::color::BlendMode)>;

    /// The faces of `art` in drawing order, each with its [`Chain`].
    fn faces_in_order(art: &Node) -> Vec<(Node, Chain)> {
        fn visit(n: &Node, mut scopes: Chain, out: &mut Vec<(Node, Chain)>) {
            match n.children() {
                Some(children) => {
                    if n.opacity != 1.0 || n.blend != Default::default() {
                        scopes.push((n.opacity, n.blend));
                    }
                    for c in children {
                        visit(c, scopes.clone(), out);
                    }
                }
                None => out.push((n.clone(), scopes)),
            }
        }
        let mut out = vec![];
        visit(art, vec![], &mut out);
        out
    }

    #[test]
    fn a_transparent_member_leaves_every_face_in_one_back_to_front_order() {
        let faces_of = |members| faces_in_order(&revolve_art(&group_with(json!({"segments":16}), members)).unwrap());
        let alone = faces_of(vec![member(1, 0.0), member(2, 50.0)]);
        let mut faded = (*member(3, 20.0)).clone();
        faded.opacity = 0.5;
        let faces = faces_of(vec![member(1, 0.0), member(2, 50.0), Arc::new(faded)]);
        let opaque: Vec<_> = faces.iter().filter(|(_, s)| s.is_empty()).map(|(f, _)| f).collect();
        assert_eq!(opaque, alone.iter().map(|(f, _)| f).collect::<Vec<_>>(), "the opaque members' faces keep their shared order");
        assert!(faces.iter().all(|(_, s)| s.is_empty() || s == &[(0.5, Default::default())]), "the member's opacity applies once to each face");
        let first = faces.iter().position(|(_, s)| !s.is_empty()).unwrap();
        let last = faces.iter().rposition(|(_, s)| !s.is_empty()).unwrap();
        assert!(first > 0 && last + 1 < faces.len(), "the ring between the others draws in front of the back ones and behind the front ones");
        let groups = |art: &Node| {
            let mut count = 0;
            art.walk(&mut |n| count += usize::from(n.children().is_some() && n.opacity == 0.5));
            count
        };
        // Rings one above the other: their faces alternate in the order but none overlaps the
        // other ring, so each ring's opacity applies once, to all its faces.
        let faded = |id, y: f64| {
            let mut n = (*member(id, 40.0)).clone();
            n.opacity = 0.5;
            if let NodeKind::Path { path, .. } = &mut n.kind {
                *path = PathData::from_bezpath(&(Affine::translate((0.0, y)) * path.to_bezpath()));
            }
            Arc::new(n)
        };
        let art = revolve_art(&group_with(json!({"segments":16}), vec![faded(1, 0.0), faded(2, 200.0)])).unwrap();
        assert!(!faces_in_order(&art).is_empty());
        assert!(faces_in_order(&art).iter().all(|(_, s)| s == &[(0.5, Default::default())]));
        assert_eq!(groups(&art), 2, "one group for each ring");
        // A tall cylinder inside both that paints nothing splits neither.
        let mut hidden = (*member(3, 0.0)).clone();
        hidden.opacity = 0.0;
        if let NodeKind::Path { path, .. } = &mut hidden.kind {
            *path = PathData::from_bezpath(&(Affine::translate((0.0, -20.0)) * Affine::scale_non_uniform(1.0, 7.0) * path.to_bezpath()));
        }
        let art = revolve_art(&group_with(json!({"segments":16}), vec![faded(1, 0.0), faded(2, 200.0), Arc::new(hidden)])).unwrap();
        assert_eq!(groups(&art), 2, "one group for each faded ring");
    }

    #[test]
    fn a_member_whose_fill_or_stroke_paints_nothing_stays_invisible() {
        let clear_fill = {
            let mut n = (*member(3, 20.0)).clone();
            if let Some(AppearanceItem::Fill(f)) = n.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Fill(_))) {
                f.opacity = 0.0;
            }
            n
        };
        let clear_stroke = {
            let mut n = (*member(4, 20.0)).clone();
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            for item in n.appearance.items.iter_mut() {
                if let AppearanceItem::Stroke(s) = item {
                    s.opacity = 0.0;
                }
            }
            n
        };
        for clear in [clear_fill, clear_stroke] {
            let art = revolve_art(&group_with(json!({"segments":16}), vec![member(1, 0.0), member(2, 50.0), Arc::new(clear)])).unwrap();
            let faces = faces_in_order(&art);
            let alone = faces_in_order(&revolve_art(&group_with(json!({"segments":16}), vec![member(1, 0.0), member(2, 50.0)])).unwrap());
            let opaque: Vec<_> = faces.iter().filter(|(_, s)| s.is_empty()).map(|(f, _)| f).collect();
            assert_eq!(opaque, alone.iter().map(|(f, _)| f).collect::<Vec<_>>(), "only the opaque members' faces draw without transparency");
            assert!(faces.len() > alone.len(), "the clear member's faces stay in the art");
            assert!(faces.iter().all(|(_, s)| s.is_empty() || s.iter().any(|(o, _)| *o == 0.0)), "each clear face is drawn at 0% opacity");
        }
    }

    fn star(id: u64) -> Arc<Node> {
        let anchors = (0..1200)
            .map(|i| {
                let (s, c) = (i as f64 * std::f64::consts::PI / 600.0).sin_cos();
                let r = if i % 2 == 0 { 100.0 } else { 60.0 };
                craft_geom::Anchor::corner(craft_geom::Point::new(200.0 + r * c, 200.0 + r * s))
            })
            .collect();
        Arc::new(Node::path(
            NodeId(id),
            PathData::new(vec![craft_geom::SubPath::new(anchors, true)]),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        ))
    }

    #[test]
    fn faces_overlap_by_their_painted_shapes_and_seams_not_only_their_boxes() {
        let face = |points: &[(f64, f64)]| {
            let mut b = BezPath::new();
            b.move_to(points[0]);
            for &p in &points[1..] {
                b.line_to(p);
            }
            b.close_path();
            Coverage::of(&Node::path(NodeId(1), PathData::from_bezpath(&b), Appearance::default())).unwrap()
        };
        let a = face(&[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
        assert_eq!(a.hull.len(), 3);
        assert_eq!(
            face(&[(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (10.0, 10.0), (5.0, 5.0), (0.0, 10.0)]).hull.len(),
            4,
            "a point on an edge or inside is left out"
        );
        // Across the diagonal 2 / sqrt(2) apart: their boxes overlap, their shapes and seams don't.
        let b = face(&[(10.0, 10.0), (10.0, 2.0), (2.0, 10.0)]);
        assert!(overlaps(a.bounds, b.bounds) && !a.meets(&b) && !b.meets(&a));
        // 1 / sqrt(2) apart, within the two half seam strokes.
        let c = face(&[(10.0, 10.0), (10.0, 1.0), (1.0, 10.0)]);
        assert!(a.meets(&c) && c.meets(&a));
        assert!(a.meets(&a), "a face meets itself");
    }

    #[test]
    fn a_groups_members_share_revolves_limits() {
        let alone = group_with(json!({}), vec![star(1)]);
        assert!(validate_revolve(&alone, &json!({})).is_ok());
        let both = group_with(json!({}), vec![star(1), star(2)]);
        let refused = validate_revolve(&both, &json!({})).unwrap_err();
        assert!(refused.contains("reduce Segments"), "{refused}");
        assert_eq!(revolve_art(&both), None, "past the limits the source draws");
    }

    #[test]
    fn blending_modes_apply_once_to_the_member_or_group_that_has_them() {
        use vectorcraft_doc::color::BlendMode;
        let blend = |n: Arc<Node>, mode: BlendMode| {
            let mut n = (*n).clone();
            n.blend = mode;
            Arc::new(n)
        };
        let inner = blend(member(4, 60.0), BlendMode::Multiply);
        let screened = blend(Arc::new(Node::group(NodeId(5), vec![member(3, 40.0), inner])), BlendMode::Screen);
        let group = group_with(json!({}), vec![blend(member(1, 0.0), BlendMode::Multiply), member(2, 20.0), screened]);
        let art = revolve_art(&group).expect("revolved");
        let faces = faces_in_order(&art);
        let modes = |s: &[(f32, BlendMode)]| s.iter().map(|(_, b)| *b).collect::<Vec<_>>();
        let chains = [vec![BlendMode::Multiply], vec![], vec![BlendMode::Screen], vec![BlendMode::Screen, BlendMode::Multiply]];
        for chain in &chains {
            assert!(faces.iter().any(|(_, s)| &modes(s) == chain), "faces drawn in {chain:?}");
        }
        assert!(faces.iter().all(|(_, s)| chains.contains(&modes(s))), "each mode applies once, to the member or group that has it");
        // Faces of the screened group's members that come together in the drawing order share one Screen group.
        let runs = |faces: &[(Node, Chain)], inside: &dyn Fn(&Chain) -> bool| {
            faces.windows(2).filter(|w| inside(&w[1].1) && !inside(&w[0].1)).count() + usize::from(faces.first().is_some_and(|f| inside(&f.1)))
        };
        let groups = |art: &Node, pick: &dyn Fn(&Node) -> bool| {
            let mut count = 0;
            art.walk(&mut |n| count += usize::from(n.children().is_some() && pick(n)));
            count
        };
        let screened = |s: &Chain| s.first().is_some_and(|(_, b)| *b == BlendMode::Screen);
        assert_eq!(groups(&art, &|n| n.blend == BlendMode::Screen), runs(&faces, &screened));
        let plain = group_with(json!({}), vec![member(1, 0.0)]);
        assert_ne!(expand_revolve_art(&plain), revolve_art(&plain), "an opaque member's hidden faces are removed");
        let multiplied = group_with(json!({}), vec![blend(member(1, 0.0), BlendMode::Multiply)]);
        assert_eq!(expand_revolve_art(&multiplied), revolve_art(&multiplied), "a blended member keeps every face");
        // A nested group's opacity applies once, to its members' faces that come together.
        let mut faded = Node::group(NodeId(6), vec![member(3, 40.0), member(4, 45.0)]);
        faded.opacity = 0.5;
        let art = revolve_art(&group_with(json!({}), vec![member(1, 0.0), Arc::new(faded)])).expect("revolved");
        let faces = faces_in_order(&art);
        assert!(faces.iter().all(|(_, s)| s.is_empty() || s == &[(0.5, BlendMode::Normal)]), "the faded group's opacity applies once");
        let half = |s: &Chain| !s.is_empty();
        assert!(faces.iter().any(|(_, s)| half(s)) && faces.iter().any(|(_, s)| !half(s)));
        assert_eq!(groups(&art, &|n| n.opacity == 0.5), runs(&faces, &half), "the faded group's members, together");
    }

    #[test]
    fn a_3d_effect_on_a_groups_fill_is_refused() {
        let mut group = Node::group(NodeId(9), vec![member(1, 0.0)]);
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        for id in [REVOLVE, crate::EXTRUDE] {
            assert!(crate::validate_three_d(&group, id, &json!({})).is_ok(), "{id} on the group itself");
            let refused = crate::validate_three_d_at(&group, id, &json!({}), (Some(0), 0)).unwrap_err();
            assert!(refused.contains("on the group itself"), "{id}: {refused}");
        }
    }

    #[test]
    fn validation_measures_the_profile_after_the_geometry_effects_before_revolve() {
        let roughen = crate::new_effect("distort.roughen", &json!({"size": 1, "detail": 100})).unwrap();
        let mut group = group_with(json!({}), vec![star(1)]);
        assert!(validate_revolve(&group, &json!({})).is_ok());
        group.appearance.effects.insert(0, roughen.clone());
        assert!(validate_revolve(&group, &json!({})).is_err(), "the group's reshaped member");
        assert_eq!(revolve_art(&group), None);
        let mut object = (*star(1)).clone();
        assert!(validate_revolve(&object, &json!({})).is_ok());
        object.appearance.effects.insert(0, roughen);
        assert!(validate_revolve(&object, &json!({})).is_err(), "a reshaped object not yet revolved");
    }

    #[test]
    fn validation_of_a_hidden_revolve_leaves_out_the_geometry_effects_after_it() {
        let roughen = crate::new_effect("distort.roughen", &json!({"size": 1, "detail": 100})).unwrap();
        let mut hidden = crate::new_effect(REVOLVE, &json!({})).unwrap();
        hidden.visible = false;
        let mut object = (*star(1)).clone();
        object.appearance.effects = vec![hidden.clone(), roughen.clone()];
        assert_eq!(validate_revolve(&object, &json!({})), Ok(()), "an object whose Revolve is shown again");
        let mut group = group_with(json!({}), vec![star(1)]);
        group.appearance.effects = vec![hidden, roughen];
        assert_eq!(validate_revolve(&group, &json!({})), Ok(()), "a group whose Revolve is shown again");
        for n in [&mut object, &mut group] {
            n.appearance.effects[0].visible = true;
            assert!(revolve_art(n).is_some(), "shown, the Revolve draws");
        }
    }

    #[test]
    fn paint_copies_past_the_budget_are_refused_for_the_whole_group() {
        use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let painted = |id: u64, x: f64, stops: usize| {
            let stops = (0..stops).map(|i| GradientStop::new(i as f32 / stops as f32, Color::BLACK)).collect();
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let mut node = (*member(id, x)).clone();
            node.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
            Arc::new(node)
        };
        let plain = member(1, 0.0);
        let NodeKind::Path { path: profile, .. } = &plain.kind else { panic!("a path") };
        let faces = vectorcraft_three_d::revolve(profile, profile.bounds().unwrap(), revolve_options(&json!({}))).unwrap().len();
        let stops = MAX_PAINT_COPIES * 6 / 10 / (faces * 4) / std::mem::size_of::<GradientStop>();
        let one = group_with(json!({}), vec![painted(1, 0.0, stops)]);
        assert_eq!(validate_revolve(&one, &json!({})), Ok(()));
        let two = group_with(json!({}), vec![painted(1, 0.0, stops), painted(2, 20.0, stops)]);
        let refused = validate_revolve(&two, &json!({})).unwrap_err();
        assert!(refused.contains("simplify the gradient"), "{refused}");
        assert_eq!(revolve_art(&two), None, "past the budget the source draws");
        let object = painted(3, 0.0, stops * 2);
        assert!(validate_revolve(&object, &json!({})).is_err(), "one object past the budget");
        // Under a colored light the faces lie over an underlay of themselves, which copies their
        // paints again: the gradient that fits in white light is past the budget.
        let lit = json!({"lightColor": "#ff0000"});
        let object = painted(4, 0.0, stops);
        assert_eq!(validate_revolve(&object, &json!({})), Ok(()));
        let refused = validate_revolve(&object, &lit).unwrap_err();
        assert!(refused.contains("simplify the gradient"), "{refused}");
        let mut drawn = (*object).clone();
        drawn.appearance.effects.push(crate::new_effect(REVOLVE, &lit).unwrap());
        assert_eq!(revolve_art(&drawn), None, "past the budget the source draws");
    }

    #[test]
    fn paint_copies_are_counted_on_the_faces_the_fill_rule_draws() {
        use craft_geom::FillRule;
        use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
        // Three nested squares drawn in the same direction, swept part way with Cap: under the
        // even-odd rule each cut side is a ring and the inner square, and under the nonzero rule
        // each cut side is one whole square.
        let both = PathData::new(
            [(100.0, 200.0), (120.0, 180.0), (140.0, 160.0)]
                .iter()
                .flat_map(|&(lo, hi)| {
                    let mut b = BezPath::new();
                    b.move_to((lo, lo));
                    b.line_to((hi, lo));
                    b.line_to((hi, hi));
                    b.line_to((lo, hi));
                    b.close_path();
                    PathData::from_bezpath(&b).subpaths
                })
                .collect(),
        );
        let p = json!({"angle": 180, "cap": true});
        let b = both.bounds().unwrap();
        let faces = |rule| vectorcraft_three_d::revolve(&both, b, Revolve { fill_rule: rule, ..revolve_options(&p) }).unwrap().len();
        let (drawn, other) = (faces(FillRule::EvenOdd), faces(FillRule::NonZero));
        assert_ne!(drawn, other, "the two rules draw different faces");
        // A gradient whose copies fit on the faces of one rule and not on those of the other.
        let gradient = |n: usize| {
            let stops = (0..n).map(|i| GradientStop::new(i as f32 / n as f32, Color::BLACK)).collect();
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
        };
        let target = MAX_PAINT_COPIES / 4 * 2 / (drawn + other);
        let paint = gradient(target / std::mem::size_of::<GradientStop>());
        let bytes = paint_bytes(&paint);
        let fits = |faces: usize| faces * 4 * bytes <= MAX_PAINT_COPIES;
        assert_ne!(fits(drawn), fits(other), "{bytes} bytes per copy on {drawn} and {other} faces");
        // The surface is drawn on the even-odd faces, so validation counts the copies on them.
        let expected = if fits(drawn) {
            Ok(())
        } else {
            Err("Revolve paint is too complex for this surface; reduce Segments or simplify the gradient".to_string())
        };
        let shape = |effects: Vec<Effect>| {
            let mut fill = AppearanceItem::Fill(FillLayer::new(paint.clone()));
            fill.effects_mut().extend(effects);
            crate::group::shape_node(NodeId(1), both.clone(), FillRule::EvenOdd, Appearance { items: vec![fill], ..Default::default() })
        };
        let revolve = || crate::new_effect(REVOLVE, &p).unwrap();
        let mut object = shape(vec![]);
        assert_eq!(validate_revolve(&object, &p), expected, "an object");
        object.appearance.effects.push(revolve());
        assert_eq!(revolve_art(&object).is_some(), expected.is_ok(), "the object's surface draws when it is accepted");
        let group = group_with(p.clone(), vec![Arc::new(shape(vec![]))]);
        assert_eq!(validate_revolve(&group, &p), expected, "a group's member");
        assert_eq!(revolve_art(&group).is_some(), expected.is_ok(), "the group's surface draws when it is accepted");
        let item = shape(vec![revolve()]);
        assert_eq!(validate_item_of(None, &item, REVOLVE, &p, 0, 0), expected, "a fill's Revolve");
    }

    /// Is `u` the underlay [`crate::lighting::underlay`] draws for `face`, a face [`surface`] draws?
    fn underlies(u: &Node, face: &Node) -> bool {
        match (&u.kind, &face.kind) {
            (NodeKind::Path { .. }, NodeKind::Path { .. }) => {
                u.path_data() == face.path_data()
                    && u.appearance.items.iter().all(|i| !matches!(i, AppearanceItem::Stroke(s) if s.width != crate::lighting::UNDERLAY_SEAM))
            }
            (NodeKind::Group { children: under, clip: true }, NodeKind::Group { children, clip: true }) => {
                matches!((under.get(1), children.get(1)), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
            }
            (_, NodeKind::Group { children, clip: false }) => children.first().is_some_and(|f| underlies(u, f)),
            _ => false,
        }
    }

    /// The runs of faces in `art` that lie over an underlay of themselves ([`sealed_run`]), each
    /// run's faces in drawing order.
    pub(super) fn sealed_faces(art: &Node) -> Vec<Vec<Arc<Node>>> {
        let mut out = vec![];
        art.walk(&mut |n| {
            let NodeKind::Group { children, clip: true } = &n.kind else { return };
            let [clip, inner] = &children[..] else { return };
            let NodeKind::Group { children: drawn, clip: false } = &inner.kind else { return };
            let (under, faces) = drawn.split_at(drawn.len() / 2);
            if clip.path_data().is_some() && !inner.isolate && drawn.len() % 2 == 0 && under.iter().zip(faces).all(|(u, f)| underlies(u, f)) {
                out.push(faces.to_vec());
            }
        });
        out
    }

    /// `n`'s surface as [`surface`] draws it before its faces are sealed, and whether they are.
    fn unsealed(n: &Node) -> (Node, bool) {
        let path = n.path_data().unwrap();
        let fx = n.appearance.effects.first().unwrap();
        let (paint, opacity, blend) = paint_of(n.appearance.items.first().unwrap());
        let (_, art, _, seal, _) = surface(
            None,
            n,
            path,
            path.bounds().unwrap(),
            fx_options(fx),
            fx,
            paint,
            opacity,
            blend,
            false,
            &mut Copies::default(),
            false,
            None,
            false,
            &mut false,
        )
        .unwrap();
        (art, seal)
    }

    #[test]
    fn colored_light_faces_lie_over_an_underlay_of_themselves_once_per_surface() {
        use vectorcraft_doc::color::{BlendMode, Gradient, GradientKind, GradientPaint, GradientStop};
        let lit = |params: Value, paint: Paint| {
            let mut n = profile_node();
            n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
            n.appearance.effects.push(crate::new_effect(REVOLVE, &params).unwrap());
            n
        };
        let red = Paint::solid(Color::rgb(0.8, 0.2, 0.1));
        let ramp = |opacity: f32| {
            let stops = [Color::WHITE, Color::rgb(0.5, 0.5, 0.5)].into_iter().enumerate();
            let stops = stops.map(|(i, c)| GradientStop { opacity, ..GradientStop::new(i as f32, c) }).collect();
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
        };
        let lights = json!([{"color": "#ff8080", "rotation": 120.0}, {"color": "#8080ff", "rotation": -30.0}]);
        // In white light nothing is sealed.
        let white = lit(json!({}), red.clone());
        assert!(!unsealed(&white).1);
        assert!(sealed_faces(&revolve_art(&white).unwrap()).is_empty());
        for (name, n) in [
            ("solid", lit(json!({"lightColor": "#ff0000"}), red.clone())),
            ("gradient", lit(json!({"lightColor": "#ff0000"}), ramp(1.0))),
            ("two lights", lit(json!({"lights": lights}), ramp(1.0))),
            ("edge-on", lit(json!({"lightColor": "#ff0000", "rotationX": -80}), red.clone())),
        ] {
            // Every face of the surface, in its order, lies over its underlay, once.
            let (plain, seal) = unsealed(&n);
            assert!(seal, "{name}");
            let faces = plain.children().unwrap().to_vec();
            assert_eq!(sealed_faces(&revolve_art(&n).unwrap()), vec![faces], "{name}");
        }
        // The surface's opacity and blending mode apply once, to the sealed surface.
        let mut n = lit(json!({"lightColor": "#ff0000"}), ramp(1.0));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.opacity = 0.5;
            f.blend = BlendMode::Multiply;
        }
        let art = revolve_art(&n).unwrap();
        assert_eq!(sealed_faces(&art).len(), 1);
        // Inside the surface only a face's own lit art blends (its light multiplied over its paint).
        let once = |chain: &Chain| chain.first() == Some(&(0.5, BlendMode::Multiply)) && chain.iter().skip(1).all(|(o, _)| *o == 1.0);
        let faces = faces_in_order(&art);
        assert!(faces.iter().all(|(_, chain)| once(chain)), "{:?}", faces.iter().map(|f| &f.1).find(|c| !once(c)));
        // Faces in a gradient with transparent stops carry its opacity mask, which the underlay
        // does not take: the surface keeps its faces as they are, and their paints are not
        // counted twice.
        let n = lit(json!({"lightColor": "#ff0000"}), ramp(0.6));
        let (plain, seal) = unsealed(&n);
        assert!(!seal);
        assert_eq!(sealed_surface(n.id, plain.clone(), true), plain);
        assert!(sealed_faces(&revolve_art(&n).unwrap()).is_empty());
        let path = n.path_data().unwrap();
        let faces = vectorcraft_three_d::revolve(path, path.bounds().unwrap(), fx_options(&n.appearance.effects[0])).unwrap();
        assert_eq!(surface_copies(&faces, &ramp(0.6), true), paint_copies(faces.len(), &ramp(0.6)));
        assert_eq!(surface_copies(&faces, &ramp(1.0), true), 2 * paint_copies(faces.len(), &ramp(1.0)));
        // Revolve (Classic) takes no colored light, so none of its faces are sealed.
        assert!(!colored(&classic::options(&json!({"lightColor": "#ff0000"}))));
    }

    #[test]
    fn each_members_run_of_faces_lies_over_an_underlay_of_its_own() {
        // Rings one above the other: their faces alternate in the one order, so each ring's
        // faces go over underlays run by run, and no run holds faces of both.
        let ring = |id, y: f64, opacity: f32| {
            let mut n = (*member(id, 40.0)).clone();
            if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
                f.opacity = opacity;
            }
            if let NodeKind::Path { path, .. } = &mut n.kind {
                *path = PathData::from_bezpath(&(Affine::translate((0.0, y)) * path.to_bezpath()));
            }
            Arc::new(n)
        };
        let lit = json!({"segments": 16, "lightColor": "#ff0000"});
        for opacity in [1.0, 0.5] {
            let members = vec![ring(1, 0.0, 1.0), ring(2, 200.0, opacity)];
            let art = revolve_art(&group_with(lit.clone(), members.clone())).unwrap();
            let runs = sealed_faces(&art);
            assert!(runs.len() >= 2, "{opacity}: {} runs", runs.len());
            for run in &runs {
                let ys: Vec<f64> = run.iter().filter_map(|f| f.visual_bounds()).map(|b| b.center().y).collect();
                assert!(!ys.is_empty(), "{opacity}: a run holds faces");
                assert!(ys.iter().all(|y| *y < 100.0) || ys.iter().all(|y| *y > 100.0), "{opacity}: a run holds one ring's faces: {ys:?}");
            }
            // Each ring's opacity applies once, to its faces and their underlays; inside, only a
            // face's own lit art blends.
            let faded = |chain: &Chain| chain.iter().filter(|(o, _)| *o != 1.0).count();
            let chains: Vec<Chain> = faces_in_order(&art).into_iter().map(|(_, c)| c).collect();
            assert!(chains.iter().all(|c| faded(c) <= 1 && c.iter().all(|(o, _)| *o == 1.0 || *o == opacity)), "{opacity}");
            assert_eq!(chains.iter().any(|c| faded(c) == 1), opacity < 1.0, "{opacity}");
            if opacity == 1.0 {
                // Opaque rings share one order, and every face in it lies over an underlay.
                let white = revolve_art(&group_with(json!({"segments": 16}), members)).unwrap();
                let count = white.children().unwrap()[0].children().unwrap().len();
                assert_eq!(runs.iter().map(Vec::len).sum::<usize>(), count);
            }
        }
    }

    #[test]
    fn the_art_of_symbol_instances_and_blends_shares_the_budget_of_paint_copies() {
        use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
        use vectorcraft_doc::{BlendSpacing, BlendSpec, Symbol};
        let plain = member(1, 0.0);
        let NodeKind::Path { path: profile, .. } = &plain.kind else { panic!("a path") };
        let faces = vectorcraft_three_d::revolve(profile, profile.bounds().unwrap(), revolve_options(&json!({}))).unwrap().len();
        let stops = MAX_PAINT_COPIES * 6 / 10 / (faces * 4) / std::mem::size_of::<GradientStop>();
        let painted = |id: u64, x: f64| {
            let stops = (0..stops).map(|i| GradientStop::new(i as f32 / stops as f32, Color::BLACK)).collect();
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let mut node = (*member(id, x)).clone();
            node.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
            Arc::new(node)
        };
        let mut d = Document::new(500.0, 500.0);
        d.symbols.push(Symbol { dynamic: false, name: "P".into(), art: painted(0, 0.0) });
        let instance = |id: u64| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "P".into(), xf: Affine::IDENTITY }));
        // One instance's art fits; two in the same place, each of whose surfaces fits alone, pass
        // the budget together, as two paths would.
        assert_eq!(validate_revolve_in(Some(&d), &group_with(json!({}), vec![instance(1)]), &json!({})), Ok(()));
        let two = group_with(json!({}), vec![instance(1), instance(2)]);
        let refused = validate_revolve_in(Some(&d), &two, &json!({})).unwrap_err();
        assert!(refused.contains("simplify the gradient"), "{refused}");
        assert_eq!(revolve_art_in(Some(&d), &two), None, "past the budget the source draws");
        // A blend's keys and step count together too.
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Arc::new(Node::new(NodeId(3), NodeKind::Blend { children: vec![painted(4, 0.0), painted(5, 0.0)], spec }));
        let refused = validate_revolve_in(Some(&d), &group_with(json!({}), vec![blend]), &json!({})).unwrap_err();
        assert!(refused.contains("simplify the gradient"), "{refused}");
    }

    #[test]
    fn the_fills_of_one_object_share_the_budget_of_paint_copies() {
        use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let source = profile_node();
        let NodeKind::Path { path: profile, .. } = &source.kind else { panic!("a path") };
        let faces = vectorcraft_three_d::revolve(profile, profile.bounds().unwrap(), revolve_options(&json!({}))).unwrap().len();
        let stops = MAX_PAINT_COPIES * 6 / 10 / (faces * 4) / std::mem::size_of::<GradientStop>();
        let fill = |stops: usize, revolved: bool| {
            let stops = (0..stops).map(|i| GradientStop::new(i as f32 / stops as f32, Color::BLACK)).collect();
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let mut item = AppearanceItem::Fill(FillLayer::new(paint));
            if revolved {
                item.effects_mut().push(fx());
            }
            item
        };
        let with = |items: Vec<AppearanceItem>| {
            let mut n = source.clone();
            n.appearance = Appearance { items, ..Default::default() }.into();
            n
        };
        let one = with(vec![fill(stops, true)]);
        assert!(revolve_art(&one).is_some());
        assert_eq!(validate_item_revolve(&one, &json!({}), 0, 0), Ok(()));
        let two = with(vec![fill(stops, true), fill(stops, true)]);
        assert_eq!(revolve_art(&two), None, "past the budget the source draws");
        let refused = validate_item_revolve(&two, &json!({}), 1, 0).unwrap_err();
        assert!(refused.contains("simplify the gradient"), "{refused}");
        let second = with(vec![fill(stops, true), fill(stops, false)]);
        assert!(validate_item_revolve(&second, &json!({}), 1, 0).is_err(), "the item the effect goes on counts");
        assert_eq!(validate_item_revolve(&second, &json!({}), 0, 0), Ok(()), "an item without a Revolve does not");
        let below = with(vec![fill(stops * 2, false), fill(1, false)]);
        assert!(validate_item_revolve(&below, &json!({}), 0, 0).is_err(), "the item's own paint, not the top fill");
        assert_eq!(validate_item_revolve(&below, &json!({}), 1, 0), Ok(()));
    }

    #[test]
    fn an_items_revolve_is_validated_after_only_the_geometry_effects_before_it() {
        let roughen = crate::new_effect("distort.roughen", &json!({"size": 1, "detail": 100})).unwrap();
        let mut object = (*star(1)).clone();
        let mut hidden = fx();
        hidden.visible = false;
        let item = object.appearance.items.first_mut().unwrap();
        item.effects_mut().push(hidden);
        item.effects_mut().push(roughen);
        assert_eq!(validate_item_revolve(&object, &json!({}), 0, 0), Ok(()), "the roughen after it is not swept");
        assert!(validate_item_revolve(&object, &json!({}), 0, 2).is_err(), "a Revolve added after the roughen");
    }

    #[test]
    fn transparency_unknown_paints_and_later_distortion_keep_complete_surfaces() {
        let mut n = profile_node();
        n.appearance.effects.push(fx());
        for change in 0..4 {
            let mut sample = n.clone();
            match change {
                0 => sample.opacity = 0.5,
                1 => {
                    if let AppearanceItem::Fill(f) = &mut sample.appearance.items[0] {
                        f.opacity = 0.4;
                    }
                }
                2 => sample.blend = vectorcraft_doc::color::BlendMode::Multiply,
                _ => sample.appearance.effects.push(crate::new_effect("distort.twist", &json!({"angle":45})).unwrap()),
            }
            assert_eq!(expand_revolve_art(&sample), revolve_art(&sample), "preserve surface for case {change}");
        }
        let mut sample = n;
        if let AppearanceItem::Fill(f) = &mut sample.appearance.items[0] {
            f.paint = Paint::Pattern { pattern: "unknown transparency".into(), xf: Affine::IDENTITY };
        }
        assert_eq!(expand_revolve_art(&sample), revolve_art(&sample));
    }

    /// The settings the shadows are compared with: the defaults, a partial sweep turned with
    /// perspective, and an open surface away from its axis under a colored light.
    fn shadow_settings() -> [Value; 3] {
        [
            json!({"shadow": true}),
            json!({"shadow": true, "rotationX": -25, "rotationY": 35, "perspective": 50, "angle": 220, "shadowDistance": 40}),
            json!({"shadow": true, "shadowDistance": 30, "lightColor": "#ff8040", "offset": 20, "cap": false}),
        ]
    }

    /// The shadow of the faces Revolve and Revolve (Classic) kept when they swept their surfaces,
    /// to the bit: the shadow of surfaces swept for the shadow alone, for one object, for an
    /// object whose fill is half transparent, and for a group of two members, one at half opacity.
    #[test]
    fn the_shadow_cast_from_the_surfaces_drawn_is_the_shadow_of_surfaces_swept_for_it() {
        for id in [REVOLVE, CLASSIC_REVOLVE] {
            for params in shadow_settings() {
                // Revolve (Classic) takes no shadow settings from commands, but a file can carry them.
                let mut fx = crate::new_effect(id, &json!({})).unwrap();
                fx.params = params.clone();
                let n = profile_node();
                let (path, rule) = profile(&n).unwrap();
                let b = path.bounds().unwrap();
                let mut half = n.clone();
                if let AppearanceItem::Fill(f) = &mut half.appearance.items[0] {
                    f.opacity = 0.5;
                }
                for n in [n, half] {
                    let item = surface_item(&n.appearance.items).unwrap();
                    let shape = Profile::new(path.clone(), rule, n.appearance.items.clone());
                    let (_, kept) = object_surface(None, &n, &shape, &fx, false, &[], &mut Copies::default()).unwrap();
                    let drawn = shadow_of(n.id, &fx, &path, item, b, rule_options(&fx, rule), kept).unwrap();
                    let alone = shadow_of(n.id, &fx, &path, item, b, rule_options(&fx, rule), None).unwrap();
                    assert!(alone.is_some() || id == CLASSIC_REVOLVE, "{id} {params}");
                    assert_eq!(format!("{drawn:?}"), format!("{alone:?}"), "{id} {params}");
                }
                let mut other = profile_node();
                other.id = NodeId(2);
                other.transform(Affine::translate((120.0, 0.0)), false);
                other.opacity = 0.5;
                let mut g = Node::group(NodeId(9), vec![Arc::new(profile_node()), Arc::new(other)]);
                g.appearance.effects.push(fx.clone());
                let shapes = members(&g, "").unwrap();
                let b = union_bounds(&shapes).unwrap();
                let options = shared_options(&shapes, fx_options(&fx)).unwrap();
                let kept: Vec<Option<SolidFaces>> = shapes
                    .iter()
                    .map(|s| {
                        let (paint, opacity, blend) = paint_of(surface_item(&s.items).unwrap());
                        let cast = casts(&fx, opacity * s.opacity);
                        let copies = &mut Copies::default();
                        surface(None, &g, &s.path, b, options, &fx, paint, opacity, blend, false, copies, cast, None, false, &mut false)
                            .unwrap()
                            .2
                    })
                    .collect();
                assert_eq!(kept.len(), 2, "{id} {params}");
                assert!(kept.iter().all(Option::is_some), "{id} {params}");
                let drawn = group_shadow(g.id, &fx, &shapes, b, options, kept).unwrap();
                let alone = group_shadow(g.id, &fx, &shapes, b, options, vec![]).unwrap();
                assert!(!alone.is_empty() || id == CLASSIC_REVOLVE, "{id} {params}");
                assert_eq!(format!("{drawn:?}"), format!("{alone:?}"), "{id} {params}");
            }
        }
    }

    /// A surface whose fill, or whose member, is at NaN or infinite opacity casts no shadow, as one
    /// at 0 % does, whether the shadow is cast from the surface drawn or swept for it alone; the
    /// member beside it still casts its part.
    #[test]
    fn a_surface_whose_opacity_is_not_a_finite_number_casts_no_shadow() {
        let fx = crate::new_effect(REVOLVE, &json!({"shadow": true})).unwrap();
        let group = |opacity: f32| {
            let mut other = profile_node();
            other.id = NodeId(2);
            other.transform(Affine::translate((120.0, 0.0)), false);
            other.opacity = opacity;
            let mut g = Node::group(NodeId(9), vec![Arc::new(profile_node()), Arc::new(other)]);
            g.appearance.effects.push(fx.clone());
            g
        };
        let group_shadows = |g: &Node| {
            let shapes = members(g, "").unwrap();
            let b = union_bounds(&shapes).unwrap();
            let options = shared_options(&shapes, fx_options(&fx)).unwrap();
            let kept: Vec<Option<SolidFaces>> = shapes
                .iter()
                .map(|s| {
                    let (paint, opacity, blend) = paint_of(surface_item(&s.items).unwrap());
                    let cast = casts(&fx, opacity * s.opacity);
                    surface(None, g, &s.path, b, options, &fx, paint, opacity, blend, false, &mut Copies::default(), cast, None, false, &mut false)
                        .unwrap()
                        .2
                })
                .collect();
            [group_shadow(g.id, &fx, &shapes, b, options, kept).unwrap(), group_shadow(g.id, &fx, &shapes, b, options, vec![]).unwrap()]
                .map(|art| format!("{art:?}"))
        };
        let expected = group_shadows(&group(0.0));
        for bad in [f32::NAN, f32::INFINITY] {
            let mut n = profile_node();
            if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
                f.opacity = bad;
            }
            let (path, rule) = profile(&n).unwrap();
            let b = path.bounds().unwrap();
            let item = surface_item(&n.appearance.items).unwrap();
            assert!(!casts(&fx, bad), "{bad}: the surface keeps no faces for a shadow");
            let shape = Profile::new(path.clone(), rule, n.appearance.items.clone());
            let (_, kept) = object_surface(None, &n, &shape, &fx, false, &[], &mut Copies::default()).unwrap();
            assert_eq!(shadow_of(n.id, &fx, &path, item, b, fx_options(&fx), kept).unwrap(), None, "{bad} drawn");
            assert_eq!(shadow_of(n.id, &fx, &path, item, b, fx_options(&fx), None).unwrap(), None, "{bad} alone");
            let shadows = group_shadows(&group(bad));
            assert!(!expected[0].is_empty() && expected[0] != "[]", "the opaque member casts");
            assert_eq!(shadows, expected, "{bad}: only the opaque member casts");
        }
    }
}

#[cfg(test)]
#[path = "revolve/tests_graphics.rs"]
mod tests_graphics;
