//! Render Settings › Rendered: the solids of a 3D effect drawn as one image, with a depth buffer,
//! the metallic-roughness shading of every light and the shadows each light casts on the solids,
//! instead of the shaded vector faces. The image lies on the page where the vector faces lie: each
//! mesh point goes through the projection the effect draws its faces with
//! ([`vectorcraft_three_d::MeshProjection`]).
use std::borrow::Cow;
use std::io::Cursor;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use craft_raster3d::{Limits, Scene, Vertex, srgb_to_linear, try_encode, try_render_cpu, try_shadow_maps};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, Effect, ImageBlob, ImageObject, Node, NodeId, NodeKind, RasterColorModel, SurfaceMaterial, SymbolBoxes,
};
use vectorcraft_three_d::{Light, MeshProjection};

use super::SolidMesh;
use super::material_textures::{self, Textures};
pub use super::material_textures::{leaving_textures_unread, texture_known_readable, texture_readable};
use super::wireframe::RenderSettings;
use crate::util::num;

/// The message a rendered image that can't be made is reported with; the effect then draws its
/// shaded faces.
pub const TOO_LARGE: &str = "The 3D render is too large; showing the shaded faces instead";

/// The message for a solid painted with something other than a solid color, one with graphics, and
/// one under a group member's opacity mask or blending mode; the effect then draws its shaded faces.
pub const OPAQUE_ONLY: &str = "The 3D render shows solid colors only; showing the shaded faces instead";

/// The message for Revolve on a group with a member painted below 100% opacity or in a blending
/// mode other than Normal; the effect then draws its shaded faces.
pub const GROUP_OPAQUE_ONLY: &str = "Revolve on a group renders opaque members in Normal blending only; showing the shaded faces instead";

/// The message for a later geometry effect that reshapes paths but leaves images unchanged.
pub const PATHS_ONLY: &str = "A later effect reshapes the 3D object's paths; showing the shaded faces instead";

/// Does `warning` ([`rendered_warning`]) say that the effect draws shaded faces in place of its image,
/// including when a texture can't be read? The other warnings are about a solid that can't be built.
pub fn shows_shaded_faces(warning: &str) -> bool {
    [TOO_LARGE, OPAQUE_ONLY, GROUP_OPAQUE_ONLY, PATHS_ONLY, material_textures::INVALID].contains(&warning)
}

/// Do any visible effects reshape paths without also reshaping images in `reshape_leaves`?
pub fn reshapes_paths_only(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| {
        e.visible
            && (crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id))
            && e.id != "distort.transform"
            && e.id.strip_prefix("warp.").and_then(crate::warp::WarpStyle::from_id).is_none()
    })
}

/// Why a visible 3D effect in rendered mode on `n`, as `doc` draws it, draws shaded faces instead of an image.
/// A fill that Don't Fill Open Paths leaves out does not count. Messages are English, to be translated when
/// displayed. `None` when no rendered effect falls back.
pub fn rendered_warning(doc: &vectorcraft_doc::Document, n: &Node) -> Option<String> {
    let n = &*if doc.hides_open_fill_of(n.id) { doc.with_open_fills_hidden_in(n) } else { Cow::Borrowed(n) };
    own_rendered_warning(doc, n).or_else(|| reshaped_by_groups(doc, n))
}

/// Every reason why a visible 3D effect in rendered mode on `n` draws shaded faces, each once and that of
/// [`rendered_warning`] first. Fills and strokes with a 3D effect of their own can have different ones, and the
/// effects of the groups and layers around `n` can add one. Every fill of `n` counts: give the object of
/// [`Document::with_open_fills_hidden`] to leave out those that are not drawn.
pub fn rendered_warnings(doc: &vectorcraft_doc::Document, n: &Node) -> Vec<String> {
    let mut warnings = vec![];
    let mut add = |warning: Option<String>| {
        if let Some(warning) = warning
            && !warnings.contains(&warning)
        {
            warnings.push(warning);
        }
    };
    let rows: Vec<&AppearanceItem> = rendered_rows(n, super::builds_revolve(n)).map(|(row, _, _)| row).collect();
    if rows.len() > 1 {
        add(unread_texture(doc, n));
        let mut one = n.clone();
        for row in rows {
            one.appearance.items = vec![row.clone()];
            add(own_rendered_warning(doc, &one));
        }
    } else {
        add(own_rendered_warning(doc, n));
    }
    add(reshaped_by_groups(doc, n));
    warnings
}

/// Why the effects of a group or layer around `n` in `doc` have its 3D effects in rendered mode draw shaded
/// faces: [`PATHS_ONLY`]. An object that does not show ([`is_shown`]) draws none for them.
fn reshaped_by_groups(doc: &Document, n: &Node) -> Option<String> {
    (renders(n) && is_shown(doc, n) && crate::group::has_paths_only_effects_around(doc, n)).then(|| PATHS_ONLY.into())
}

/// Are `n` and every group and layer around it in `doc` visible and above 0% opacity?
fn is_shown(doc: &Document, n: &Node) -> bool {
    doc.ancestry(n.id).is_some_and(|ids| ids.iter().all(|id| doc.node(*id).is_some_and(|n| n.visible && n.opacity > 0.0)))
}

/// Why a member of `n`, a group or layer in `doc`, with a visible 3D effect in rendered mode draws shaded
/// faces for the effects of `n` or of the groups and layers around it ([`rendered_warning`]). `None` when
/// none does. A member that is hidden or at 0% opacity, and one in such a group or layer, draws nothing and
/// does not count. None counts when `n` itself or a group or layer around it is hidden or at 0% opacity. An object
/// in a symbol instance counts when a path-only effect reshapes the placed art. An object in the linked opacity
/// mask of a member counts for every geometry effect around the member. So does one in the mask of `n` itself for
/// the groups and layers around `n`.
pub fn members_rendered_warning(doc: &vectorcraft_doc::Document, n: &Node) -> Option<String> {
    members_rendered_warning_in(doc, n, true)
}

/// [`members_rendered_warning`] for a file that holds opacity mask art only when `masks` is true.
pub fn members_rendered_warning_in(doc: &Document, n: &Node, masks: bool) -> Option<String> {
    fn draws_faces(doc: &Document, n: &Node, masks: bool) -> bool {
        let mut shown = n.children().into_iter().flatten().filter(|c| c.visible && c.opacity > 0.0);
        shown.any(|c| {
            renders(c) && crate::group::has_paths_only_effects_around(doc, c)
                || crate::group::instance_shows_faces(doc, c, renders, masks)
                || masks && crate::group::mask_shows_faces(doc, c, renders)
                || draws_faces(doc, c, masks)
        })
    }
    let holds_members = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let faces = || {
        masks && crate::group::mask_shows_faces(doc, n, renders)
            || crate::group::instance_shows_faces(doc, n, renders, masks)
            || holds_members && draws_faces(doc, n, masks)
    };
    (is_shown(doc, n) && faces()).then(|| PATHS_ONLY.into())
}

/// Can an effect of a group or layer around `n`, a symbol instance or an object with a linked opacity mask, have
/// `n` drawn with the shaded faces of a 3D effect in rendered mode? Those in opacity masks count with `masks`.
pub fn places_rendered_members(doc: &Document, n: &Node, masks: bool) -> bool {
    n.visible && crate::group::places_faces(doc, n, renders, masks)
}

/// Is the 3D effect that `n` or a fill or stroke of it draws in rendered mode ([`built_effect`])? A 3D effect of the
/// object itself is drawn in place of those of its fills and strokes, and a fill or stroke that paints nothing draws
/// none ([`rendered_rows`]).
pub fn renders(n: &Node) -> bool {
    let revolves = super::builds_revolve(n);
    let own = &n.appearance.effects;
    built_effect(own, revolves).map_or_else(|| rendered_rows(n, revolves).next().is_some(), |at| crate::renders_image(&own[at]))
}

/// [`renders`] for `n` in the stored art of a symbol, where a symbol instance can give a paint to a fill or stroke that
/// has none.
pub fn can_render(n: &Node) -> bool {
    possible_renders(n, super::builds_revolve(n)).next().is_some()
}

/// The 3D effects that `n` or its fills and strokes can draw in rendered mode, those of fills and strokes without a paint
/// included ([`can_render`]).
fn possible_renders(n: &Node, revolves: bool) -> impl Iterator<Item = &Effect> {
    fn built(effects: &[Effect], revolves: bool) -> Option<&Effect> {
        built_effect(effects, revolves).map(|at| &effects[at])
    }
    let own = built(&n.appearance.effects, revolves);
    let items = if own.is_none() { n.appearance.items.as_slice() } else { &[] };
    let rows = items.iter().filter(|i| i.visible()).filter_map(move |i| built(i.effects(), revolves));
    own.into_iter().chain(rows).filter(|fx| crate::renders_image(fx))
}

/// About how many pixels the largest image needs that the 3D effects of `n` itself draw in rendered mode where `to` places
/// it, for comparing copies of an object at different sizes and angles. `symbols` measures the instances in it. The view
/// turns the outline and the depth of the object, and no solid is built: perspective, bevels and shadows do not count. It
/// can be more than an image can have, and is 0 when none of these effects can draw in that mode ([`can_render`]).
pub fn estimated_pixels(doc: &Document, symbols: &SymbolBoxes, n: &Node, to: Affine) -> f64 {
    estimated_pixels_in(doc, n, |view| n.bounds_in_frame(symbols, view * to, true))
}

/// [`estimated_pixels`] for art of `n` that fills the box `bounds`, which takes no longer for an object with many anchors.
/// It is too high for art that leaves the corners of its box empty.
pub fn estimated_pixels_of_box(doc: &Document, n: &Node, bounds: Rect, to: Affine) -> f64 {
    estimated_pixels_in(doc, n, |view| Some((view * to).transform_rect_bbox(bounds)))
}

/// [`estimated_pixels`] with `bounds` for the box of the art as a view turns it.
fn estimated_pixels_in(doc: &Document, n: &Node, bounds: impl Fn(Affine) -> Option<Rect>) -> f64 {
    let revolves = super::builds_revolve(n);
    let size = |view: Affine| bounds(view).map_or((0.0, 0.0), |b| (b.width(), b.height()));
    let pixels = |fx: &Effect| {
        let Some(settings) = crate::render_settings(&fx.id, &fx.params) else { return 0.0 };
        let p = crate::merged_params(&fx.id, &fx.params);
        let (width, height) = if revolves {
            // The turn about an upright axis at the side of the outline draws each of its points as a circle.
            let options = crate::revolve::options_of(&fx.id, &p);
            let ([x, y, z], (across, down)) = (options.view_axes(), size(Affine::IDENTITY));
            let diameter = 2.0 * (across + options.offset.max(0.0));
            (diameter * x.x.hypot(z.x) + down * y.x.abs(), diameter * x.y.hypot(z.y) + down * y.y.abs())
        } else {
            let [x, y, z] = super::view_options(&p).axes();
            let (width, height) = size(Affine::new([x.x, x.y, y.x, y.y, 0.0, 0.0]));
            let mut depth = num(&p, "depth", 0.0).abs();
            if fx.id == super::INFLATE {
                let (options, (across, down)) = (super::inflate_options(&p), size(Affine::IDENTITY));
                depth += options.volume / 100.0 * across.min(down) * if options.both_sides { 2.0 } else { 1.0 };
            }
            (width + depth * z.x.abs(), height + depth * z.y.abs())
        };
        let (cols, rows) = pixel_size(width, height, settings, doc.raster_ppi());
        cols * rows
    };
    possible_renders(n, revolves).map(pixels).fold(0.0, f64::max)
}

/// Does `n` need recoloring before its selected 3D effects build Rendered images?
pub(crate) fn makes_image(doc: Option<&Document>, n: &Node) -> bool {
    match image_plan(n, super::builds_revolve(n)) {
        ImagePlan::None => false,
        ImagePlan::One => doc.is_none_or(|d| check_warning(d, n).is_none()),
        ImagePlan::SeveralRows => true,
    }
}

/// Whether at least one selected Rendered effect can keep its image past later effects, and whether
/// a fallback warning for the whole object can decide if it did.
#[derive(PartialEq, Eq)]
enum ImagePlan {
    None,
    One,
    SeveralRows,
}

/// The Rendered effects of `n` that can keep their images past later effects, before checking for fallback.
/// With `revolves` they are those of the art that Revolve builds, otherwise those of the art that Extrude &
/// Bevel, Inflate or Rotate builds.
fn image_plan(n: &Node, revolves: bool) -> ImagePlan {
    let renders = |effects: &[Effect], at: usize| crate::renders_image(&effects[at]) && !reshapes_paths_only(&effects[at + 1..]);
    let own = &n.appearance.effects;
    if let Some(at) = built_effect(own, revolves) {
        return if renders(own, at) { ImagePlan::One } else { ImagePlan::None };
    }

    // The warning covers the whole object, so it decides only when exactly one row uses Rendered.
    // Count all rendered rows, including rows with a later path-only effect.
    let mut can_make_image = false;
    for (row, (_, _, later)) in rendered_rows(n, revolves).enumerate() {
        can_make_image = can_make_image || !reshapes_paths_only(later);
        if can_make_image && row > 0 {
            return ImagePlan::SeveralRows;
        }
    }
    if can_make_image { ImagePlan::One } else { ImagePlan::None }
}

/// The place in `effects` of the 3D effect that builds their art: Revolve with `revolves`, otherwise Extrude &
/// Bevel, Inflate or Rotate.
fn built_effect(effects: &[Effect], revolves: bool) -> Option<usize> {
    if revolves { effects.iter().position(|fx| fx.visible && crate::is_revolve(&fx.id)) } else { super::solid(effects).map(|(at, _)| at) }
}

/// Whether a 3D effect draws the base color of its library surface in place of the paint of `item`, a fill or stroke of
/// `n`. With `None`, whether the 3D effect of `n` itself does so, which it then does for every paint of `n` and of the
/// objects in it. The faces and the rendered image show the base color, and the edges of wireframe mode show the
/// paints. An object whose art no 3D effect takes keeps its paints, and so does a symbol mapped onto the faces.
pub fn draws_base_color(doc: &Document, n: &Node, item: Option<&AppearanceItem>) -> bool {
    let has_base_color = |fx: &Effect| {
        !super::wireframe::wireframe_params(&fx.id, &fx.params)
            && super::material::surface(&fx.id, &fx.params).is_some_and(|surface| surface.base_color.is_some())
    };
    let revolves = super::builds_revolve(n);
    let own = &n.appearance.effects;
    let effects = if built_effect(own, revolves).is_some() { own.as_slice() } else { item.map_or(&[][..], |item| item.effects().as_slice()) };
    built_effect(effects, revolves).is_some_and(|at| has_base_color(&effects[at])) && super::takes_three_d_art(Some(doc), n)
}

/// The fills and strokes of `n` that draw a 3D effect of their own in rendered mode ([`built_effect`]), each
/// with that effect and the effects after it. None when the object itself has a 3D effect, which is then
/// the only one drawn.
fn rendered_rows(n: &Node, revolves: bool) -> impl Iterator<Item = (&AppearanceItem, &Effect, &[Effect])> {
    // A fill or stroke that paints nothing makes no art, except on a symbol instance, where its effects go
    // on the fills or strokes of the symbol's art.
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let drawn = move |i: &AppearanceItem| if instance { i.visible() } else { crate::paints(i) };
    let items = if built_effect(&n.appearance.effects, revolves).is_none() { n.appearance.items.as_slice() } else { &[] };
    items.iter().filter(move |i| drawn(i)).filter_map(move |i| {
        let effects = i.effects();
        let at = built_effect(effects, revolves)?;
        crate::renders_image(&effects[at]).then_some((i, &effects[at], &effects[at + 1..]))
    })
}

/// Does `n` have a visible color adjustment on the object itself?
fn has_own_adjustment(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && crate::is_adjustment(&e.id))
}

/// The recolored source for an export of `n` when its own adjustments apply to its Rendered images.
pub(crate) fn recolored_export_source(doc: &Document, n: &Node) -> Option<Node> {
    if has_own_adjustment(n) && makes_image(Some(doc), n) { recolored_source(Some(doc), n, super::builds_revolve(n)) } else { None }
}

/// The art that `draw` builds of `n`, with its own color adjustments, when a Rendered effect can keep its
/// image. `revolves` tells whether `draw` builds the art of Revolve or that of the other 3D effects.
/// With one Rendered effect, `draw` builds no shaded faces once its image can't be made, and there is no art
/// then. With several Rendered rows, a warning can come from any row, so the art and its warning are kept.
pub(crate) fn draw_recolored(
    doc: Option<&Document>,
    n: &Node,
    revolves: bool,
    build: super::Build,
    warning: &mut Option<String>,
    draw: impl FnOnce(&Node, super::Build, &mut Option<String>) -> Option<Node>,
) -> Option<Node> {
    if !matches!(build, super::Build::Draw | super::Build::Draft) || !has_own_adjustment(n) {
        return None;
    }
    let plan = image_plan(n, revolves);
    let build = match plan {
        ImagePlan::None => return None,
        ImagePlan::One => build.image_only(),
        ImagePlan::SeveralRows => build,
    };
    let mut fallback = None;
    let art = draw(&recolored_source(doc, n, revolves)?, build, &mut fallback)?;
    if plan == ImagePlan::One && fallback.is_some() {
        return None;
    }
    if let Some(message) = fallback {
        warning.get_or_insert(message);
    }
    Some(super::without_idle_pathfinder(n, art))
}

/// The plain art that Revolve (`revolves`) or the other 3D effects of `n` build from, with the color
/// adjustments of `n` applied and hidden. Effects keep their places in the list, by which a plug-in effect is
/// reported.
fn recolored_source(doc: Option<&Document>, n: &Node, revolves: bool) -> Option<Node> {
    let mut art = super::source::resolve_recolored(doc, n, revolves).ok()?.into_owned();
    for fx in art.appearance.effects.iter_mut().filter(|e| crate::is_adjustment(&e.id)) {
        fx.visible = false;
    }
    Some(art)
}

/// [`rendered_warning`] for `n` by itself, without the effects of the groups and layers around it.
pub fn own_rendered_warning(doc: &vectorcraft_doc::Document, n: &Node) -> Option<String> {
    unread_texture(doc, n).or_else(|| check_warning(doc, n))
}

/// The message for a texture of the library surface `surface` that can't be read from the images of `doc`.
pub fn unread_surface_texture(doc: &Document, surface: &SurfaceMaterial) -> Option<String> {
    material_textures::unread(Some(doc), surface)
}

/// The first unread texture of the Rendered effects that draw faces for `n` ([`draws_solid`]).
fn unread_texture(doc: &Document, n: &Node) -> Option<String> {
    let revolves = super::builds_revolve(n);
    let own = &n.appearance.effects;
    let unread = |fx: &Effect| super::material::unread_texture(doc, fx);
    if let Some(at) = built_effect(own, revolves) {
        let told = crate::renders_image(&own[at]).then(|| unread(&own[at])).flatten();
        return told.filter(|_| draws_solid(doc, n));
    }
    rendered_rows(n, revolves).find_map(|(row, fx, _)| {
        unread(fx).filter(|_| {
            let mut one = n.clone();
            one.appearance.items = vec![row.clone()];
            draws_solid(doc, &one)
        })
    })
}

/// Does a 3D effect of `n` draw shaded faces when its image can't be made? It draws none for art without a
/// painted path, such as a group that holds only an image.
fn draws_solid(doc: &Document, n: &Node) -> bool {
    let mut paints = false;
    if let Some(art) = three_d_art(Some(doc), n, super::Build::Vector) {
        art.walk(&mut |piece| paints = paints || piece.appearance.items.iter().any(crate::paints));
    }
    paints
}

/// The reason the check build gives, without decoding textures.
fn check_warning(doc: &Document, n: &Node) -> Option<String> {
    if !renders(n) {
        return None;
    }
    let mut warning = None;
    if super::builds_revolve(n) {
        let _ = crate::revolve::art_reporting(Some(doc), n, false, super::Build::Check, &mut warning);
    } else {
        let _ = super::solid_art_reporting(Some(doc), n, super::Build::Check, &mut warning);
    }
    warning
}

/// The art of `n`'s 3D effect for painted bounds, with rendered images represented by their page
/// rectangles without pixels. Shaded fallback art and later effects keep their normal bounds.
/// This art is for measurement only; selection and snapping use the vector art instead.
pub fn three_d_bounds_art_in(doc: Option<&vectorcraft_doc::Document>, n: &Node) -> Option<Node> {
    three_d_art(doc, n, super::Build::Bounds)
}

/// The art of `n`'s 3D effect built for `build`, as the canvas picks it: Revolve's, else that of its
/// Extrude & Bevel, Inflate or Rotate.
pub(crate) fn three_d_art(doc: Option<&vectorcraft_doc::Document>, n: &Node, build: super::Build) -> Option<Node> {
    let (mut art, _) = three_d_art_with_adjustments(doc, n, build)?;
    // The faces and images are made in colors of their own.
    vectorcraft_doc::note_recolored_meshes(doc, n, &mut art);
    Some(art)
}

/// The 3D art drawn for `n` and whether it was built with the object's own color adjustments.
/// With `draft`, rendered images use Low quality.
pub fn three_d_art_drawn_in(doc: Option<&Document>, n: &Node, draft: bool) -> Option<(Node, bool)> {
    let build = if draft { super::Build::Draft } else { super::Build::Draw };
    three_d_art_with_adjustments(doc, n, build)
}

/// [`three_d_art`]'s art for `build` with its source recoloring flag.
fn three_d_art_with_adjustments(doc: Option<&Document>, n: &Node, build: super::Build) -> Option<(Node, bool)> {
    crate::revolve::art_with_adjustments(doc, n, false, build, &mut None).or_else(|| super::solid_art_with_adjustments(doc, n, build, &mut None))
}

/// [`art`] for painted measurements: the same objects, their images as page rectangles without
/// pixels, so that art counted against a limit has the same count as when it is drawn. It has the
/// same eligibility and scene limits, without rasterizing or adding an image to the cache.
pub(crate) fn bounds_art(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
) -> Result<Arc<Node>, String> {
    Ok(bounds_parts(doc, id, lighting, meshes, settings, apart)?.whole(id))
}

/// [`art_apart`] for painted measurements, as [`bounds_art`] is for [`art`].
pub(crate) fn bounds_art_apart(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
) -> Result<(Vec<Arc<Node>>, Arc<Node>), String> {
    Ok(bounds_parts(doc, id, lighting, meshes, settings, apart)?.split(id))
}

/// The [`parts`] of the drawn art with each image as its page rectangle without pixels.
fn bounds_parts(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
) -> Result<Parts, String> {
    parts(doc, id, lighting, meshes, settings, apart, true)?;
    let layers = layers(meshes, lighting, apart);
    let mut out = Parts::default();
    // Without drawn solids there is no image or white background to measure.
    if layers.is_empty() {
        return Ok(out);
    }
    // Every layer's image has the same rectangle, and the white background has it too.
    let m = measure(meshes, lighting, settings, doc.map_or(72.0, |d| d.raster_ppi()), false, &Limits::default())?;
    if settings.white && !draws_one_image(&layers) {
        out.add_white(id, m.rect);
    }
    let object = ImageObject {
        key: String::new(),
        width: m.cols,
        height: m.rows,
        xf: Affine::new([m.rect.width() / f64::from(m.cols), 0.0, 0.0, m.rect.height() / f64::from(m.rows), m.rect.x0, m.rect.y0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    for (layer, ink) in &layers {
        out.add_image(id, object.clone(), *layer, *ink, apart && !settings.white);
    }
    Ok(out)
}

/// The rendered image of `result`, or `None` after a successful check. An error keeps its message
/// in `warning` when no earlier reason is there; the caller then draws its shaded faces.
pub(crate) fn reported<T>(result: Result<Option<T>, String>, warning: &mut Option<String>) -> Option<T> {
    match result {
        Ok(image) => image,
        Err(message) => {
            warning.get_or_insert(message);
            None
        }
    }
}

/// The lights a rendered image is shaded with, as the effect's shaded faces are.
#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    /// The directional lights ([`vectorcraft_three_d::Revolve::active_lights`]).
    pub lights: Vec<Light>,
    /// Each light's shadow diffusion in points, in the same order as `lights`.
    pub diffusion: Vec<f64>,
    /// The ambient light, 0 to 2.
    pub ambient: f64,
    /// The surroundings the solids reflect, scaled by `ambient`. The studio is drawn as even ambient
    /// light alone.
    pub environment: vectorcraft_three_d::Environment,
    /// Shading on: off, the solids show their paint unlit, as the shaded faces do.
    pub shade: bool,
    /// Shadows on: each light that lights the art casts shadows on the solids and on
    /// [`Lighting::receiver`]. Off, no light casts one.
    pub shadows: bool,
    /// The part of the shadow plane the shadows fall on, as four corners in mesh space (y up), in
    /// order round it ([`receiver`]); `None` without one.
    pub receiver: Option<[[f64; 3]; 4]>,
}

impl Lighting {
    /// Does light `l` cast shadows in the image: Shading and Shadows are on and it lights the art?
    fn casts(&self, l: &Light) -> bool {
        self.shade && self.shadows && l.intensity > 0.0
    }
}

/// The opacity of the black the shadow plane shows where a shadow falls, as the effect's vector
/// shadow paints it.
const PLANE_SHADOW: f32 = 0.5;

/// How far the shadow plane reaches past the shadows on it, as a share of the solids' largest size,
/// so a soft edge is not cut. VectorCraft's own value.
const PLANE_MARGIN: f64 = 0.05;

/// `lighting` with the part of the shadow plane the shadows of the faces in `faces` of `caster`
/// fall on, with settings `shadow`, for every light that casts one ([`Lighting::casts`]).
pub(crate) fn with_receiver(
    mut lighting: Lighting,
    caster: &vectorcraft_three_d::ShadowCaster,
    shadow: vectorcraft_three_d::Shadow,
    faces: &[std::ops::Range<usize>],
) -> Lighting {
    let toward: Vec<[f64; 3]> = lighting.lights.iter().filter(|l| lighting.casts(l)).map(|l| l.direction()).collect();
    lighting.diffusion = lighting
        .lights
        .iter()
        .map(|l| caster.shadow_blur(vectorcraft_three_d::Shadow { softness: l.softness, ..shadow }, faces).unwrap_or(0.0))
        .collect();
    let softness = lighting.lights.iter().filter(|l| lighting.casts(l)).map(|l| l.softness).fold(0.0, f64::max);
    let shadow = vectorcraft_three_d::Shadow { softness, ..shadow };
    lighting.receiver = caster.receiver(shadow, faces, &toward, PLANE_MARGIN).map(|q| q.map(|[x, y, z]| [x, -y, z]));
    lighting
}

/// A rendered image: `cols` × `rows` straight-alpha sRGB RGBA8 pixels covering `rect` on the page,
/// made with `samples` × `samples` samples a pixel. `gray` when the color model is Grayscale or
/// Bitmap: every pixel's red, green and blue are equal, and the image is stored as a gray PNG.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub rect: Rect,
    pub cols: u32,
    pub rows: u32,
    pub samples: u32,
    pub pixels: Vec<u8>,
    pub gray: bool,
}

/// The margin, as a share of the depth range, the solids' nearest and farthest points keep from the
/// ends of the depth buffer.
const DEPTH_MARGIN: f64 = 0.01;

/// The largest share of the eye's distance a point may lie in front of the projection origin: at it
/// the vector faces stop growing ([`vectorcraft_three_d::MeshProjection::project`]).
const NEAREST: f64 = 0.999;

/// The image of `meshes` lit by `lighting`, with `settings`, at the document's raster effects
/// resolution `doc_ppi` when the settings take it, within `limits`. An error ([`TOO_LARGE`]) when a
/// mesh has no projection or a different one, when a point lies at or behind the eye, when the
/// image has more pixels than `limits` allow even at one sample a pixel, or when the rasterizer
/// refuses the scene. `draft` takes one sample a pixel and draft shadow maps, as Low quality does.
pub fn render(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    settings: RenderSettings,
    doc_ppi: f64,
    draft: bool,
    limits: &Limits,
) -> Result<Rendered, String> {
    let textures = Textures::prepare(None, meshes, true)?;
    let measured = measure(meshes, lighting, settings, doc_ppi, draft, limits)?;
    render_layer(meshes, lighting, Layer::All, settings, measured, limits, &textures)
}

/// [`render`] of what `layer` draws. Every layer of the same meshes and lighting covers the same
/// page rectangle, and the measured projection and dimensions build its scene.
fn render_layer(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    layer: Layer,
    settings: RenderSettings,
    m: Measured,
    limits: &Limits,
    textures: &Textures,
) -> Result<Rendered, String> {
    let too_large = || TOO_LARGE.to_string();
    let mut scene = scene(meshes, lighting, layer, &m, textures).ok_or_else(too_large)?;
    let Measured { rect, cols, rows, samples: k, low, .. } = m;
    scene.ssaa = k;
    if lighting.shade {
        super::environment::reflect(&mut scene, lighting.environment).ok_or_else(too_large)?;
    }
    #[cfg(test)]
    RASTERIZATIONS.with(|n| n.set(n.get() + 1));
    if scene.lights.iter().any(|l| l.shadow >= 0) {
        try_shadow_maps(&mut scene, low, limits).map_err(|_| too_large())?;
    }
    let (mut image, _) = try_render_cpu(&scene, limits).map_err(|_| too_large())?;
    try_encode(&mut image).map_err(|_| too_large())?;
    let pixels = image
        .data
        .iter()
        .flat_map(|p| {
            let p = if settings.white { [p[0] + 1.0 - p[3], p[1] + 1.0 - p[3], p[2] + 1.0 - p[3], 1.0] } else { *p };
            color_model_pixel(p, settings.color_model, settings.white)
        })
        .collect();
    Ok(Rendered { rect, cols, rows, samples: k, pixels, gray: settings.color_model != RasterColorModel::Document })
}

/// Premultiplied sRGB float pixel `p` as a straight RGBA8 pixel in color model `model`, `white`
/// when `p` is already on the white background. Grayscale and Bitmap map the straight color before
/// the coverage is rounded, so an edge pixel takes the gray or the black or white of the surface it
/// covers. On a transparent background, Bitmap turns a dark pixel with at least 50% alpha opaque
/// black and clears every other pixel.
fn color_model_pixel(p: [f32; 4], model: RasterColorModel, white: bool) -> [u8; 4] {
    let a = p[3].clamp(0.0, 1.0);
    let straight = |c: f32| if a > 0.0 { (c / a).clamp(0.0, 1.0) } else { 0.0 };
    if model == RasterColorModel::Document {
        return [straight(p[0]), straight(p[1]), straight(p[2]), a].map(|c| (c * 255.0).round() as u8);
    }
    let alpha = (a * 255.0).round() as u8;
    if alpha == 0 {
        return [0; 4];
    }
    let luma = 0.2126 * straight(p[0]) + 0.7152 * straight(p[1]) + 0.0722 * straight(p[2]);
    if model == RasterColorModel::Bitmap && !white {
        return if alpha >= 128 && luma < 0.5 { [0, 0, 0, 255] } else { [0; 4] };
    }
    let gray = if model == RasterColorModel::Bitmap { if luma < 0.5 { 0 } else { 255 } } else { (luma * 255.0).round() as u8 };
    [gray, gray, gray, alpha]
}

#[cfg(test)]
thread_local! {
    /// How many rendered images enter the rasterizing path on this thread.
    static RASTERIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The projection, clip matrix and raster dimensions within the image's sample budget.
struct Measured {
    projection: MeshProjection,
    rect: Rect,
    z: [f64; 2],
    clip: [[f32; 4]; 4],
    cols: u32,
    rows: u32,
    samples: u32,
    low: bool,
}

/// How many points the side of a pixel takes in an image with `settings` in a document of `doc_ppi`.
fn pixel_side(settings: RenderSettings, doc_ppi: f64) -> f64 {
    72.0 / settings.resolution.unwrap_or(doc_ppi).clamp(1.0, 2400.0)
}

/// The columns and rows of pixels of such an image of `width` by `height` points.
fn pixel_size(width: f64, height: f64, settings: RenderSettings, doc_ppi: f64) -> (f64, f64) {
    let cell = pixel_side(settings, doc_ppi);
    ((width / cell).ceil().max(1.0), (height / cell).ceil().max(1.0))
}

/// Measure the image of `meshes` and the shadow plane `lighting` places, and choose its samples,
/// without building a scene or producing pixels.
fn measure(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    settings: RenderSettings,
    doc_ppi: f64,
    draft: bool,
    limits: &Limits,
) -> Result<Measured, String> {
    let too_large = || TOO_LARGE.to_string();
    let projection = meshes.first().and_then(|m| m.projection).ok_or_else(too_large)?;
    if meshes.iter().any(|m| m.projection != Some(projection)) {
        return Err(too_large());
    }
    let (bounds, z) = extent(meshes, receiver(lighting), projection).ok_or_else(too_large)?;
    let cell = pixel_side(settings, doc_ppi);
    let (cols, rows) = pixel_size(bounds.width(), bounds.height(), settings, doc_ppi);
    let pixels = cols * rows;
    if pixels.is_nan() || pixels > limits.max_pixels as f64 {
        return Err(too_large());
    }
    let (cols, rows) = (cols as u32, rows as u32);
    let rect = Rect::new(bounds.x0, bounds.y0, bounds.x0 + f64::from(cols) * cell, bounds.y0 + f64::from(rows) * cell);
    let low = draft || settings.quality == 0;
    let mut k = if low { 1 } else { settings.samples() };
    while k > 1 && pixels * f64::from(k * k) > limits.max_pixels as f64 {
        k -= 1;
    }
    let clip = clip(projection, rect, z).ok_or_else(too_large)?;
    Ok(Measured { projection, rect, z, clip, cols, rows, samples: k, low })
}

/// Check scene limits without allocating raster or shadow depth buffers. The counts follow
/// craft-raster3d at 2680a3b3fe464c7afa3d260b33a828fa94e12f6d: lib.rs:178-223,
/// scene.rs:242-278,325-328, raster.rs:245-281,307-385,740-747 and
/// shadow.rs:109-135,262-276,316-356,413-449,500-515,533-538,576-657.
/// Measured solids and the shadow plane lie inside the clip volume, the solids use opaque
/// materials, the plane's two triangles hold no texture and the lights are directional, so each
/// drawn source triangle contributes one bounding box, without clipping or an alpha-discard search;
/// a triangle `layer` does not draw adds no raster work. Raster and shadow work have separate
/// budgets, as in the renderer. The scene takes its projection and raster dimensions from the measurement.
fn check(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    layer: Layer,
    settings: RenderSettings,
    ppi: f64,
    limits: &Limits,
    textures: &Textures,
) -> Result<(), String> {
    let m = measure(meshes, lighting, settings, ppi, false, limits)?;
    let s = scene(meshes, lighting, layer, &m, textures).ok_or(TOO_LARGE)?;
    limits.check(s.width, s.height).map_err(|_| TOO_LARGE)?;
    if s.indices.len() as u64 / 3 > limits.max_triangles || s.vertices.len() as u64 > limits.max_vertices || s.lights.len() > limits.max_lights {
        return Err(TOO_LARGE.into());
    }
    let transform =
        |matrix: &[[f32; 4]], p: [f32; 3], row: usize| matrix[row][0] * p[0] + matrix[row][1] * p[1] + matrix[row][2] * p[2] + matrix[row][3];
    let mut work = 0u64;
    let drawn = |t: &[u32; 3]| s.materials.get(s.vertices[t[0] as usize].material as usize).is_some_and(|m| m.visible);
    for tri in s.indices.as_chunks::<3>().0.iter().filter(|t| drawn(t)) {
        let mut points = [[0.0; 2]; 3];
        for (point, &i) in points.iter_mut().zip(tri) {
            let p = s.vertices[i as usize].pos;
            let c = [0, 1, 2, 3].map(|r| transform(&s.clip, p, r));
            // Refuse transforms whose rounding escapes the measured clip volume.
            if !c.iter().all(|v| v.is_finite()) || c[3] <= 0.0 || c[2] < 0.0 || c[2] > c[3] {
                return Err(TOO_LARGE.into());
            }
            let iw = 1.0 / c[3];
            *point = [(f64::from(c[0] * iw) + 1.0) * 0.5 * f64::from(s.width), (1.0 - f64::from(c[1] * iw)) * 0.5 * f64::from(s.height)];
        }
        let area = (0..3).map(|i| points[i][0] * points[(i + 1) % 3][1] - points[(i + 1) % 3][0] * points[i][1]).sum::<f64>();
        if !area.is_finite() {
            return Err(TOO_LARGE.into());
        }
        if area != 0.0 {
            let pixels = bounding_work(points, [s.width, s.height]);
            if pixels > 0 {
                work = work.saturating_add(pixels + 1);
            }
        }
        if work > limits.max_work {
            return Err(TOO_LARGE.into());
        }
    }
    // Shadow maps are made only for the lights that cast shadows, from the triangles that cast them.
    let casters: Vec<&[u32; 3]> = s
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| s.materials.get(s.vertices[t[0] as usize].material as usize).is_some_and(|m| m.casts_shadows))
        .collect();
    if casters.is_empty() || s.lights.iter().all(|l| l.shadow < 0) {
        return Ok(());
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in &s.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(f64::from(v.pos[k]));
            hi[k] = hi[k].max(f64::from(v.pos[k]));
        }
    }
    let center = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
    let radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt() * 0.5 + 1.0;
    let kinds: Vec<u32> = s.lights.iter().map(|l| u32::from(l.shadow >= 0)).chain(std::iter::once(0)).collect();
    let sizes = craft_raster3d::shadow_sizes(s.width, s.height, m.low, &kinds);
    let maps = sizes.iter().flatten().count() as u64;
    if maps.saturating_mul(casters.len() as u64) > limits.max_work {
        return Err(TOO_LARGE.into());
    }
    let mut work = 0u64;
    for (light, size) in s.lights.iter().zip(sizes) {
        let (Some(size), true) = (size, light.shadow >= 0) else { continue };
        let dir = light.dir.map(f64::from);
        let eye = [0, 1, 2].map(|k| center[k] - dir[k] * radius * 2.0);
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let unit = |v: [f64; 3]| v.map(|x| x / dot(v, v).sqrt());
        let forward = unit(dir);
        let hint = if dir[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
        let down = unit([0, 1, 2].map(|k| hint[k] - forward[k] * dot(hint, forward)));
        let right = unit([
            down[1] * forward[2] - down[2] * forward[1],
            down[2] * forward[0] - down[0] * forward[2],
            down[0] * forward[1] - down[1] * forward[0],
        ]);
        let view = [right, down].map(|row| [row[0] as f32, row[1] as f32, row[2] as f32, (-dot(row, eye)) as f32]);
        let focal = (f64::from(size) * 0.5 / radius) as f32;
        for tri in &casters {
            let points = [0, 1, 2].map(|k| {
                let p = s.vertices[tri[k] as usize].pos;
                [0, 1].map(|r| f64::from(transform(&view, p, r) * focal + size as f32 * 0.5))
            });
            let [a, b, c] = points;
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if !area.is_finite() {
                return Err(TOO_LARGE.into());
            }
            let texels = if area.abs() < 1e-12 { 0 } else { bounding_work(points, [size; 2]) };
            work = work.saturating_add(texels + 1);
            if work > limits.max_work {
                return Err(TOO_LARGE.into());
            }
        }
    }
    Ok(())
}

/// The pixels inside a triangle's bounding box, clamped to the raster.
fn bounding_work(points: [[f64; 2]; 3], size: [u32; 2]) -> u64 {
    [0, 1]
        .map(|k| {
            let lo = points.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min).floor().clamp(0.0, f64::from(size[k])) as u64;
            let hi = points.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max).ceil().clamp(0.0, f64::from(size[k])) as u64;
            hi.saturating_sub(lo)
        })
        .into_iter()
        .product()
}

/// The corners of the shadow plane of `lighting`, in mesh space; none without one.
fn receiver(lighting: &Lighting) -> &[[f64; 3]] {
    lighting.receiver.as_ref().map_or(&[], |q| q.as_slice())
}

/// The page bounds the points of `meshes` and the shadow plane's corners `plane` project to, and
/// the range of their depths. Solids at 0% opacity, which draw nothing and cast no shadow, are left
/// out unless every solid is. `None` with no mesh point, a point that isn't finite, or one at or
/// behind the eye.
fn extent(meshes: &[SolidMesh], plane: &[[f64; 3]], projection: MeshProjection) -> Option<(Rect, [f64; 2])> {
    let mut bounds: Option<Rect> = None;
    let mut z = [f64::INFINITY, f64::NEG_INFINITY];
    let drawn = |m: &&SolidMesh| super::shadow::casts(m.color[3]);
    let any = meshes.iter().any(|m| drawn(&m));
    let points = || meshes.iter().filter(|m| !any || drawn(m)).flat_map(|m| &m.mesh.positions);
    points().next()?;
    for p in points().chain(plane) {
        if !p.iter().all(|v| v.is_finite()) || projection.eye.is_some_and(|e| p[2] >= e * NEAREST) {
            return None;
        }
        let at = projection.project(*p);
        let r = Rect::from_points(at, at);
        bounds = Some(bounds.map_or(r, |b| b.union(r)));
        z = [z[0].min(p[2]), z[1].max(p[2])];
    }
    bounds.filter(|b| b.width().is_finite() && b.height().is_finite()).map(|b| (b, z))
}

/// The row-major clip matrix that takes a point of the solids' world space (mesh space with y down,
/// about the projection origin) to the image `rect` as [`MeshProjection::project`] places it, with
/// depths `z` kept inside the depth buffer and nearer points deeper in it. `None` when no depth
/// mapping keeps them in order.
fn clip(projection: MeshProjection, rect: Rect, z: [f64; 2]) -> Option<[[f32; 4]; 4]> {
    let (rw, rh) = (rect.width(), rect.height());
    let a = 2.0 * (projection.origin.x - rect.x0) / rw - 1.0;
    let b = 1.0 - 2.0 * (projection.origin.y - rect.y0) / rh;
    // w = 1 − z / eye without perspective's eye: 1.
    let inv_eye = projection.eye.map_or(0.0, |e| 1.0 / e);
    let (z0, z1) = if z[1] > z[0] { (z[0], z[1]) } else { (z[0] - 0.5, z[0] + 0.5) };
    let w = |z: f64| 1.0 - z * inv_eye;
    // ndc depth (dz · z + d0) / w: the farthest at DEPTH_MARGIN, the nearest at 1 − DEPTH_MARGIN.
    // With w positive over [z0, z1] the ndc depth is a linear-fractional function of z, so it rises
    // monotonically between those two ends even when dz itself is negative (a near eye).
    let (w0, w1) = (w(z0), w(z1));
    if !(w0 > 0.0 && w1 > 0.0) {
        return None;
    }
    let (lo, hi) = (DEPTH_MARGIN * w0, (1.0 - DEPTH_MARGIN) * w1);
    let dz = (hi - lo) / (z1 - z0);
    let d0 = lo - dz * z0;
    if !(dz.is_finite() && d0.is_finite() && hi / w1 > lo / w0) {
        return None;
    }
    let m = [[2.0 / rw, 0.0, -a * inv_eye, a], [0.0, -2.0 / rh, -b * inv_eye, b], [0.0, 0.0, dz, d0], [0.0, 0.0, -inv_eye, 1.0]];
    let m = m.map(|row| row.map(|v| v as f32));
    m.iter().flatten().all(|v| v.is_finite()).then_some(m)
}

/// The scene of `meshes` with the projection, clip matrix and raster dimensions in `measured`: every triangle in world
/// space (mesh space with y down, as the page is), opaque ones first, then
/// those of see-through solids from back to front; one material for each mesh; one parallel light,
/// casting shadows, for each of `lighting`'s lights, and even ambient light without its
/// environment ([`super::environment::reflect`]). Shadow diffusion scales to the measured raster
/// pixels per point, including the samples per image pixel. With a `layer` other than [`Layer::All`] only the solid or the
/// shadow plane it names is drawn, opaque, and only the solids that cast in that layer cast
/// shadows; the other casting solids stay in the scene unseen. Zero-opacity solids add no triangles.
fn scene(meshes: &[SolidMesh], lighting: &Lighting, layer: Layer, measured: &Measured, textures: &Textures) -> Option<Scene> {
    let Measured { projection, z, clip, .. } = *measured;
    let size = (measured.cols * measured.samples, measured.rows * measured.samples);
    let scale = f64::from(size.0) / measured.rect.width();
    let eye = projection.eye.unwrap_or(z[1] + 1.0);
    let mut vertices = vec![];
    let mut opaque: Vec<[u32; 3]> = vec![];
    let mut clear: Vec<([u32; 3], f64)> = vec![];
    let mut materials = vec![];
    let shadows = lighting.lights.iter().any(|l| lighting.casts(l));
    for (index, m) in meshes.iter().enumerate() {
        let [r, g, b, alpha] = m.color.map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 });
        let casts = super::shadow::casts(m.color[3]);
        let (visible, casts, alpha) = match layer {
            Layer::All | Layer::Solids => (casts, casts, alpha),
            Layer::Solid(k) => (index == k, casts, 1.0),
            Layer::Plane(start, end) => (false, casts && (start..end).contains(&index), 1.0),
        };
        let casts = casts && shadows;
        let skipped = !visible && !casts;
        let mut material = craft_raster3d::Material {
            base: [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), 1.0],
            metallic: m.material.metallic() as f32,
            roughness: m.material.roughness() as f32,
            opacity: alpha,
            double_sided: true,
            unlit: !lighting.shade,
            casts_shadows: casts,
            visible,
            ..Default::default()
        };
        textures.apply(index, m, &mut material);
        let transparent = material.transparent();
        materials.push(material);
        // A solid this image neither draws nor shadows with adds no triangles.
        if skipped {
            continue;
        }
        let base = vertices.len() as u32;
        let mesh = &m.mesh;
        for (i, p) in mesh.positions.iter().enumerate() {
            let n = mesh.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
            vertices.push(Vertex {
                pos: [p[0] as f32, -p[1] as f32, p[2] as f32],
                normal: [n[0] as f32, -n[1] as f32, n[2] as f32],
                uv: mesh.uvs.get(i).map_or([0.0; 2], |uv| [uv[0] as f32, uv[1] as f32]),
                tangent: [1.0, 0.0, 0.0, 1.0],
                material: index as u32,
            });
        }
        for t in &mesh.triangles {
            if t.iter().any(|&i| i as usize >= mesh.positions.len()) {
                return None;
            }
            let tri = t.map(|i| base + i);
            if !transparent {
                opaque.push(tri);
            } else {
                let depth = t.iter().map(|&i| mesh.positions[i as usize][2]).sum::<f64>() / 3.0;
                clear.push((tri, depth));
            }
        }
        material_textures::mapped_vertices(m, vertices.get_mut(base as usize..)?, textures.has_normal(index));
    }
    clear.sort_by(|a, b| a.1.total_cmp(&b.1));
    // The shadow plane: drawn only where a shadow falls on it, black at the vector shadow's
    // opacity, behind every surface, so first in the see-through range.
    let mut plane = vec![];
    if let Some(q) = lighting.receiver.filter(|_| shadows) {
        let edge = |a: [f64; 3], b: [f64; 3]| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let (e1, e2) = (edge(q[0], q[1]), edge(q[0], q[3]));
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len.is_finite() && len > 0.0 {
            let material = materials.len() as u32;
            materials.push(craft_raster3d::Material {
                base: [0.0, 0.0, 0.0, 1.0],
                opacity: PLANE_SHADOW,
                double_sided: true,
                shadows_only: true,
                receives_shadows: true,
                casts_shadows: false,
                // In a solid's own image the plane stays in the scene unseen, so the shadow maps
                // cover what they cover in the other images.
                visible: !matches!(layer, Layer::Solid(_) | Layer::Solids),
                ..Default::default()
            });
            let base = vertices.len() as u32;
            for p in q {
                vertices.push(Vertex {
                    pos: [p[0] as f32, -p[1] as f32, p[2] as f32],
                    normal: [(n[0] / len) as f32, (-n[1] / len) as f32, (n[2] / len) as f32],
                    uv: [0.0; 2],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    material,
                });
            }
            plane = vec![[base, base + 1, base + 2], [base, base + 2, base + 3]];
        }
    }
    // Later meshes paint over earlier ones in the shaded faces. Submit their opaque triangles
    // first so the strict depth test keeps that paint when surfaces share a depth.
    let opaque_count = (opaque.len() * 3) as u32;
    let indices = opaque.into_iter().rev().flatten().chain(plane.into_iter().flatten()).chain(clear.into_iter().flat_map(|(t, _)| t)).collect();
    let lights = lighting
        .lights
        .iter()
        .enumerate()
        .filter(|_| lighting.shade)
        .map(|(i, l)| {
            // The direction the light travels: away from it.
            let [x, y, z] = l.direction().map(|v| -v);
            let len = (x * x + y * y + z * z).sqrt();
            craft_raster3d::Light {
                kind: 0,
                pos: [0.0; 3],
                dir: [(x / len) as f32, (y / len) as f32, (z / len) as f32],
                color: l.color.map(|c| srgb_to_linear((c * l.intensity).clamp(0.0, 1.0) as f32)),
                cos_inner: 1.0,
                cos_outer: 1.0,
                falloff: 0,
                radius: 0.0,
                falloff_distance: 0.0,
                // With Shadows off no light casts one, on the solids or on a plane.
                shadow: if lighting.casts(l) { 0 } else { -1 },
                shadow_darkness: 1.0,
                shadow_diffusion: lighting.diffusion.get(i).map_or(l.softness, |blur| blur * scale) as f32,
            }
        })
        .collect();
    // Ambient light up to 100% goes through the sRGB curve; above it, the linear value scales with
    // the intensity, as the shaded faces' ambient term does.
    let ambient = lighting.ambient.clamp(0.0, 2.0) as f32;
    let ambient = srgb_to_linear(ambient.min(1.0)) * ambient.max(1.0);
    Some(Scene {
        width: size.0,
        height: size.1,
        ssaa: 1,
        clip,
        // Camera depth: the distance in front of the eye, on the z axis.
        view: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, -1.0, eye as f32], [0.0, 0.0, 0.0, 1.0]],
        eye: [0.0, 0.0, eye as f32],
        cam_fwd: [0.0, 0.0, -1.0],
        ortho: projection.eye.is_none(),
        vertices,
        indices,
        opaque_count,
        // Read only by the renderers with auxiliary outputs, which this one does not use.
        part_ids: vec![],
        materials,
        textures: textures.info.clone(),
        texels: textures.pixels.clone(),
        lights,
        shadows: vec![],
        shadow_texels: vec![],
        env: None,
        ambient: [ambient; 3],
        linear_io: false,
    })
}

/// `image` as an image object of `id`'s art, holding its pixels as a PNG; `None` when it can't be
/// encoded.
pub fn image_node(id: NodeId, image: &Rendered) -> Option<Arc<Node>> {
    Some(Arc::new(Node::new(id, NodeKind::Image(Box::new(image_object(image)?)))))
}

/// `image` as an image object holding its pixels as a PNG: RGBA, or for a [`Rendered::gray`] image
/// gray, with alpha unless every pixel is opaque. `None` when it can't be encoded.
fn image_object(image: &Rendered) -> Option<ImageObject> {
    let mut png = vec![];
    let mut out = Cursor::new(&mut png);
    if image.gray {
        let pixels = image.pixels.as_chunks::<4>().0;
        if pixels.iter().all(|p| p[3] == 255) {
            let levels = pixels.iter().map(|p| p[0]).collect();
            image::GrayImage::from_raw(image.cols, image.rows, levels)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
        } else {
            let gray_alpha = pixels.iter().flat_map(|p| [p[0], p[3]]).collect();
            image::GrayAlphaImage::from_raw(image.cols, image.rows, gray_alpha)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
        }
    } else {
        image::RgbaImage::from_raw(image.cols, image.rows, image.pixels.clone())?.write_to(&mut out, image::ImageFormat::Png).ok()?;
    }
    let blob = ImageBlob::png(png);
    let cell = image.rect.width() / f64::from(image.cols);
    Some(ImageObject {
        key: blob.content_key(),
        width: image.cols,
        height: image.rows,
        xf: Affine::new([cell, 0.0, 0.0, image.rect.height() / f64::from(image.rows), image.rect.x0, image.rect.y0]),
        link: None,
        placement: Default::default(),
        pixels: Some(Arc::new(blob)),
    })
}

/// The image a 3D effect with `settings` draws for object `id` from `meshes`, lit by `lighting`, with
/// the raster effects resolution of `doc` (72 ppi without one): one image when every drawn solid is
/// opaque and in Normal blending and `apart` does not separate an item effect's plane. Otherwise a
/// group holds the images [`layers`] lists, each in its solid's opacity and blending mode, sharing
/// the pixel and work limits. An error when it can't be made, or when it would take more than [`MAX_LAYERS`] images: the effect then draws its
/// shaded faces. With `check_only`, validate the colors and scene limits without producing pixels,
/// returning `Ok(None)` when it fits.
pub(crate) fn art(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
    check_only: bool,
) -> Result<Option<Arc<Node>>, String> {
    Ok(parts(doc, id, lighting, meshes, settings, apart, check_only)?.map(|parts| parts.whole(id)))
}

/// [`art`] in two parts: the shadow plane's images behind every other fill and stroke when `apart`
/// is true, and the solids' images at the affected paint's position. A white background starts the
/// front part, followed by the plane images and solids. With `apart` false, the plane stays in front
/// with the solids, combined in one image for opaque Normal solids.
pub(crate) fn art_apart(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
) -> Result<(Vec<Arc<Node>>, Arc<Node>), String> {
    Ok(parts(doc, id, lighting, meshes, settings, apart, false)?.unwrap_or_default().split(id))
}

/// The art behind the object's other paints and the art at the affected paint's position.
/// A white background and all images over it stay in the front part.
#[derive(Default)]
struct Parts {
    behind: Vec<Arc<Node>>,
    front: Vec<Arc<Node>>,
}

impl Parts {
    /// Add the white background that several images go over.
    fn add_white(&mut self, id: NodeId, rect: Rect) {
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        self.front.push(Arc::new(Node::path(id, craft_geom::shapes::rectangle(rect), white)));
    }

    /// Add the image `object` of `layer` in `ink`. With `plane_behind`, a shadow plane goes behind the
    /// object's other paints.
    fn add_image(&mut self, id: NodeId, object: ImageObject, layer: Layer, ink: Ink, plane_behind: bool) {
        let mut node = Node::new(id, NodeKind::Image(Box::new(object)));
        node.opacity = ink.0;
        node.blend = ink.1;
        let into = if plane_behind && matches!(layer, Layer::Plane(..)) { &mut self.behind } else { &mut self.front };
        into.push(Arc::new(node));
    }

    /// Both parts as one object of [`art`].
    fn whole(self, id: NodeId) -> Arc<Node> {
        let Self { behind, mut front } = self;
        if behind.is_empty() && front.len() == 1 && front.iter().all(|n| matches!(n.kind, NodeKind::Image(_)) && n.opacity == 1.0) {
            return front.remove(0);
        }
        Arc::new(Node::group(id, behind.into_iter().chain(front).collect()))
    }

    /// The two parts of [`art_apart`].
    fn split(self, id: NodeId) -> (Vec<Arc<Node>>, Arc<Node>) {
        let Self { behind, mut front } = self;
        let front = if front.len() == 1 { front.remove(0) } else { Arc::new(Node::group(id, front)) };
        (behind, front)
    }
}

/// Do `layers` draw every solid and the shadow plane in one image?
fn draws_one_image(layers: &[(Layer, Ink)]) -> bool {
    layers.first().is_some_and(|(layer, _)| *layer == Layer::All)
}

/// The images [`art`] draws, in two parts ([`art_apart`]); `None` with `check_only` once the colors
/// and scene limits are checked with the same `apart` layer plan as drawing. A white rectangle
/// starts the front part, followed by plane images and solids; otherwise `apart` puts plane images
/// behind the object's other paints.
fn parts(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    apart: bool,
    check_only: bool,
) -> Result<Option<Parts>, String> {
    // Mapped graphics keep their shaded faces, which draw the graphics.
    if meshes.iter().any(|m| m.graphics.is_some() || m.color[3].is_nan()) {
        return Err(OPAQUE_ONLY.into());
    }
    let ppi = doc.map_or(72.0, |d| d.raster_ppi());
    let layers = layers(meshes, lighting, apart);
    // Without drawn solids there is no image or white background to size.
    if layers.is_empty() {
        return Ok((!check_only).then(Parts::default));
    }
    if layers.len() > MAX_LAYERS {
        return Err(TOO_LARGE.into());
    }
    let limits = shared_limits(&Limits::default(), layers.len());
    let one = draws_one_image(&layers);
    // The white background behind several images is measured as the images are.
    let white = if settings.white && !one { Some(measure(meshes, lighting, settings, ppi, false, &Limits::default())?) } else { None };
    if check_only {
        let textures = Textures::prepare(doc, meshes, false)?;
        for (layer, _) in &layers {
            check(meshes, lighting, *layer, settings, ppi, &limits, &textures)?;
        }
        return Ok(None);
    }
    // Images drawn one over another keep their background clear; a white one goes once, behind
    // them all, at the object's or the item's own place.
    let each = RenderSettings { white: settings.white && one, ..settings };
    let mut out = Parts::default();
    if let Some(m) = white {
        out.add_white(id, m.rect);
    }
    let sources = material_textures::source_handles(doc, meshes);
    let mut textures = None;
    for (layer, ink) in &layers {
        let key = image_key(meshes, lighting, each, ppi, (*layer, layers.len()), &sources);
        let made = match cached(key) {
            Some(made) => made,
            None => {
                if textures.is_none() {
                    textures = Some(Textures::prepare(doc, meshes, true)?);
                }
                let prepared = textures.as_ref().ok_or(TOO_LARGE)?;
                let made = measure(meshes, lighting, each, ppi, false, &limits)
                    .and_then(|measured| render_layer(meshes, lighting, *layer, each, measured, &limits, prepared))
                    .and_then(|image| image_object(&image).ok_or_else(|| TOO_LARGE.to_string()));
                keep(key, &made, &sources);
                made
            }
        };
        out.add_image(id, made?, *layer, *ink, apart && !settings.white);
    }
    Ok(Some(out))
}

/// What one image of a 3D object draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Layer {
    /// Every solid and the shadow plane: the one image of solids that are all opaque and in Normal
    /// blending, including the shadow plane unless an item effect needs it apart.
    All,
    /// Every solid, without the shadow plane: the image of solids that are all opaque and in
    /// Normal blending, with a shadow plane drawn behind them.
    Solids,
    /// Only solid `k`, lit and shadowed as in [`Layer::All`]; the other solids cast their shadows
    /// on it without being drawn.
    Solid(usize),
    /// Only the shadow plane, with the shadows the solids in `start..end` cast on it.
    Plane(usize, usize),
}

/// Most images one 3D object draws. VectorCraft's own value.
const MAX_LAYERS: usize = 16;

/// A solid's opacity and blending mode ([`SolidMesh::color`], [`SolidMesh::blend`]).
type Ink = (f32, vectorcraft_doc::color::BlendMode);

/// The ink of mesh `m`.
fn ink(m: &SolidMesh) -> Ink {
    (m.color[3], m.blend)
}

/// The images that draw `meshes` lit by `lighting`, back to front, each in its own ink. When all
/// drawn solids are opaque Normal, one image includes the plane unless `apart` separates it for an
/// item effect. Otherwise the plane comes first, one image per run of solids in the same ink, then
/// each solid in mesh order. With `apart` and a plane, opaque Normal solids use [`Layer::Solids`].
/// A solid at 0% opacity draws nothing, casts no shadow and does not split the image.
fn layers(meshes: &[SolidMesh], lighting: &Lighting, apart: bool) -> Vec<(Layer, Ink)> {
    use vectorcraft_doc::color::BlendMode;
    let plane = lighting.receiver.is_some() && lighting.shade && lighting.shadows;
    let drawn: Vec<&SolidMesh> = meshes.iter().filter(|m| super::shadow::casts(m.color[3])).collect();
    if drawn.is_empty() {
        return vec![];
    }
    let opaque = drawn.iter().all(|m| m.color[3] >= 1.0 && m.blend == BlendMode::Normal);
    if opaque && !(apart && plane) {
        return vec![(Layer::All, (1.0, BlendMode::Normal))];
    }
    let mut out = vec![];
    if plane {
        let casting: Vec<usize> = (0..meshes.len()).filter(|&k| super::shadow::casts(meshes[k].color[3])).collect();
        let mut run: Option<(usize, usize, Ink)> = None;
        for k in casting {
            match run {
                Some((start, _, run_ink)) if run_ink == ink(&meshes[k]) => run = Some((start, k + 1, run_ink)),
                _ => {
                    out.extend(run.map(|(start, end, run_ink)| (Layer::Plane(start, end), run_ink)));
                    run = Some((k, k + 1, ink(&meshes[k])));
                }
            }
        }
        out.extend(run.map(|(start, end, run_ink)| (Layer::Plane(start, end), run_ink)));
    }
    if opaque {
        out.push((Layer::Solids, (1.0, BlendMode::Normal)));
        return out;
    }
    out.extend((0..meshes.len()).filter(|&k| super::shadow::casts(meshes[k].color[3])).map(|k| (Layer::Solid(k), ink(&meshes[k]))));
    out
}

/// `limits` shared by `count` images: each takes its part of the pixels and the work.
fn shared_limits(limits: &Limits, count: usize) -> Limits {
    let count = count.max(1) as u64;
    let mut shared = *limits;
    shared.max_pixels /= count;
    shared.max_work /= count;
    shared
}

/// Most rendered images [`art`] keeps for reuse, and most PNG bytes they hold together. VectorCraft's
/// own values.
const KEPT_IMAGES: usize = 32;
const KEPT_BYTES: usize = 64 << 20;

/// What [`art`] made, newest last, under the key of what it was made from ([`image_key`]).
type Kept = Vec<(u128, Result<ImageObject, String>, Vec<std::sync::Weak<Vec<u8>>>)>;

#[cfg(not(test))]
static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// Each test thread keeps its own images, so a test's count of rasterizations doesn't depend on
    /// what other tests drew.
    static KEPT: std::cell::RefCell<Kept> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Run `f` on the kept images; `None` when they can't be reached.
fn with_kept<T>(f: impl FnOnce(&mut Kept) -> T) -> Option<T> {
    #[cfg(not(test))]
    {
        KEPT.lock().ok().map(|mut kept| f(&mut kept))
    }
    #[cfg(test)]
    {
        KEPT.with(|kept| kept.try_borrow_mut().ok().map(|mut kept| f(&mut kept)))
    }
}

/// The image kept under `key`, moved to the newest place.
fn cached(key: u128) -> Option<Result<ImageObject, String>> {
    with_kept(|kept| {
        let at = kept.iter().position(|(k, _, _)| *k == key)?;
        let entry = kept.remove(at);
        let made = entry.1.clone();
        kept.push(entry);
        Some(made)
    })
    .flatten()
}

/// Keep `made` under `key`, letting the oldest go past [`KEPT_IMAGES`] or [`KEPT_BYTES`].
fn keep(key: u128, made: &Result<ImageObject, String>, sources: &[std::sync::Weak<Vec<u8>>]) {
    let bytes = |m: &Result<ImageObject, String>| m.as_ref().ok().and_then(|o| o.pixels.as_ref()).map_or(0, |b| b.bytes.len());
    if bytes(made) > KEPT_BYTES {
        return;
    }
    with_kept(|kept| {
        kept.retain(|(k, _, _)| *k != key);
        kept.push((key, made.clone(), sources.to_vec()));
        while kept.len() > KEPT_IMAGES || kept.iter().map(|(_, m, _)| bytes(m)).sum::<usize>() > KEPT_BYTES {
            drop(kept.remove(0));
        }
    });
}

/// A 128-bit hash of everything a rendered image is made from: every mesh's points, normals,
/// texture coordinates, triangles, color, material and projection, the lights, ambient light,
/// environment, shading, shadows and shadow plane, the render settings and the resolution, and the layer the image
/// draws with the number of images the object draws (`layer`). Moving, turning or reshaping the
/// object, or changing any setting, changes it; panning and redrawing do not.
fn image_key(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    settings: RenderSettings,
    ppi: f64,
    layer: (Layer, usize),
    sources: &[std::sync::Weak<Vec<u8>>],
) -> u128 {
    use std::hash::{Hash, Hasher};
    let half = |seed: u8| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut h);
        layer.hash(&mut h);
        let mut f = |v: f64| v.to_bits().hash(&mut h);
        for m in meshes {
            let mesh = &m.mesh;
            mesh.positions.iter().chain(&mesh.normals).flatten().for_each(|v| f(*v));
            mesh.uvs.iter().flatten().for_each(|v| f(*v));
            m.color.iter().for_each(|c| f(f64::from(*c)));
            f(m.material.roughness());
            f(m.material.metallic());
            if let Some(p) = m.projection {
                [p.origin.x, p.origin.y, p.eye.unwrap_or(f64::NAN)].into_iter().for_each(&mut f);
            }
            f(mesh.positions.len() as f64);
            f(mesh.triangles.len() as f64);
        }
        for l in &lighting.lights {
            [l.rotation, l.height, l.intensity, l.softness, f64::from(u8::from(l.behind))].into_iter().chain(l.color).for_each(&mut f);
        }
        lighting.receiver.iter().flatten().flatten().for_each(|v| f(*v));
        lighting.diffusion.iter().for_each(|v| f(*v));
        f(lighting.diffusion.len() as f64);
        [lighting.ambient, f64::from(u8::from(lighting.shade)), f64::from(u8::from(lighting.shadows)), lighting.lights.len() as f64]
            .into_iter()
            .for_each(&mut f);
        let environment = lighting.environment;
        [f64::from(environment.source() as u8), environment.rotation(), environment.intensity()].into_iter().for_each(&mut f);
        [settings.quality as f64, settings.resolution.unwrap_or(f64::NAN), f64::from(u8::from(settings.white)), ppi].into_iter().for_each(&mut f);
        settings.color_model.id().hash(&mut h);
        for source in sources {
            source.as_ptr().hash(&mut h);
        }
        for m in meshes {
            if let Some(surface) = m.surface.as_ref() {
                serde_json::to_string(surface.as_ref()).ok().hash(&mut h);
            }
            m.mesh.triangles.hash(&mut h);
        }
        h.finish()
    };
    (u128::from(half(1)) << 64) | u128::from(half(2))
}

/// Can the solids of `items` be drawn as rendered images: is each painted with a solid color (or
/// nothing), at any opacity and in any blending mode, with no member's opacity mask or blending
/// mode applying to them (`masked`)? Otherwise the effect draws its shaded faces, which keep
/// gradients, patterns, mapped graphics and masks.
pub(crate) fn takes<'a>(items: impl IntoIterator<Item = &'a AppearanceItem>, masked: bool) -> bool {
    !masked
        && items.into_iter().all(|i| match i {
            AppearanceItem::Fill(f) => matches!(f.paint, Paint::Solid { .. } | Paint::None),
            AppearanceItem::Stroke(s) => matches!(s.paint, Paint::Solid { .. } | Paint::None),
        })
}

/// The lights a 3D effect with parameters `p` shades its faces with: Revolve's ([`crate::revolve_options`])
/// for Revolve, the other effects' ([`super::view_options`]) otherwise.
pub(crate) fn lighting(id: &str, p: &serde_json::Value) -> Lighting {
    let (lights, ambient, environment, shade) = if id == crate::REVOLVE {
        let o = crate::revolve_options(p);
        (o.active_lights(), o.ambient, o.environment, o.shade)
    } else {
        let v = super::view_options(p);
        (v.active_lights(), v.ambient, v.environment, v.shade)
    };
    let lit = lights.iter().any(|l| l.intensity > 0.0);
    let shadows = super::shadow::rendered_options(p, lit).is_some();
    Lighting { lights, diffusion: vec![], ambient, environment, shade, shadows, receiver: None }
}

/// The shadow settings a rendered image of a 3D effect with parameters `p` and lights `lighting`
/// draws its shadow plane with; `None` with Shadows off or no light lighting the art.
pub(crate) fn plane_settings(p: &serde_json::Value, lighting: &Lighting) -> Option<vectorcraft_three_d::Shadow> {
    super::shadow::rendered_options(p, lighting.lights.iter().any(|l| l.intensity > 0.0))
}

#[cfg(test)]
#[path = "rendered/tests.rs"]
mod tests;
