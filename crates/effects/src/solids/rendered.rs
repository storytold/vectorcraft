//! Render Settings › Rendered: the solids of a 3D effect drawn as one image, with a depth buffer,
//! the metallic-roughness shading of every light and the shadows each light casts on the solids,
//! instead of the shaded vector faces. The image lies on the page where the vector faces lie: each
//! mesh point goes through the projection the effect draws its faces with
//! ([`vectorcraft_three_d::MeshProjection`]).
use std::io::Cursor;
use std::sync::Arc;

use craft_raster3d::{Limits, Scene, Vertex, srgb_to_linear, try_encode, try_render_cpu, try_shadow_maps};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind, RasterColorModel};
use vectorcraft_geom::{Affine, Rect};
use vectorcraft_three_d::{Light, MeshProjection};

use super::SolidMesh;
use super::wireframe::RenderSettings;

/// The message a rendered image that can't be made is reported with; the effect then draws its
/// shaded faces.
pub const TOO_LARGE: &str = "The 3D render is too large; showing the shaded faces instead";

/// The message for a solid painted with something other than an opaque solid color in Normal
/// blending, or with graphics; the effect then draws its shaded faces.
pub const OPAQUE_ONLY: &str = "The 3D render shows opaque solid colors only; showing the shaded faces instead";

/// The message for a later geometry effect that reshapes paths but leaves images unchanged.
pub const PATHS_ONLY: &str = "A later effect reshapes the 3D object's paths; showing the shaded faces instead";

/// Do any visible effects reshape paths without also reshaping images in `reshape_leaves`?
pub(crate) fn reshapes_paths_only(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| {
        e.visible
            && (crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id))
            && e.id != "distort.transform"
            && e.id.strip_prefix("warp.").and_then(crate::warp::WarpStyle::from_id).is_none()
    })
}

/// Why a visible 3D effect in rendered mode on `n` draws shaded faces instead of an image.
/// Messages are English, to be translated when displayed. `None` when no rendered effect falls back.
pub fn rendered_warning(doc: &vectorcraft_doc::Document, n: &Node) -> Option<String> {
    let rendered = |fx: &vectorcraft_doc::Effect| fx.visible && crate::renders_image(fx);
    if !n.appearance.effects.iter().any(rendered) && !n.appearance.items.iter().any(|i| i.effects().iter().any(rendered)) {
        return None;
    }
    let mut warning = None;
    if crate::has_revolve(n) {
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
    crate::revolve::art_reporting(doc, n, false, super::Build::Bounds, &mut None)
        .or_else(|| super::solid_art_reporting(doc, n, super::Build::Bounds, &mut None))
}

/// The image rectangle for painted measurements, with the same eligibility and scene limits as
/// the rendered image, without rasterizing or adding an image to the cache.
pub(crate) fn bounds_art(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
) -> Result<Option<Arc<Node>>, String> {
    art(doc, id, lighting, meshes, settings, true)?;
    let m = measure(meshes, lighting, settings, doc.map_or(72.0, |d| d.raster_ppi()), false, &Limits::default())?;
    let object = ImageObject {
        key: String::new(),
        width: m.cols,
        height: m.rows,
        xf: Affine::new([m.rect.width() / f64::from(m.cols), 0.0, 0.0, m.rect.height() / f64::from(m.rows), m.rect.x0, m.rect.y0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Ok(Some(Arc::new(Node::new(id, NodeKind::Image(Box::new(object))))))
}

/// The rendered image of `result`, or `None` after a successful check. An error keeps its message
/// in `warning` when no earlier reason is there; the caller then draws its shaded faces.
pub(crate) fn reported(result: Result<Option<Arc<Node>>, String>, warning: &mut Option<String>) -> Option<Arc<Node>> {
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
    let too_large = || TOO_LARGE.to_string();
    let Measured { projection, rect, z, clip, cols, rows, samples: k, low } = measure(meshes, lighting, settings, doc_ppi, draft, limits)?;
    let scale = f64::from(cols * k) / rect.width();
    let mut scene = scene(meshes, lighting, projection, z, clip, (cols * k, rows * k), scale).ok_or_else(too_large)?;
    scene.ssaa = k;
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
/// covers. Bitmap on a transparent background is black and transparent: a dark pixel at least half
/// covered is opaque black, and every other pixel is transparent.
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
    let cell = 72.0 / settings.resolution.unwrap_or(doc_ppi).clamp(1.0, 2400.0);
    let (cols, rows) = ((bounds.width() / cell).ceil().max(1.0), (bounds.height() / cell).ceil().max(1.0));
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
/// Measured solids and the shadow plane lie inside the clip volume, the solids use opaque, visible
/// materials, the plane's two triangles hold no texture and the lights are directional, so each
/// source triangle contributes one bounding box, without clipping or an alpha-discard search. Raster and shadow work have separate budgets, as in the renderer.
fn check(meshes: &[SolidMesh], lighting: &Lighting, settings: RenderSettings, ppi: f64, limits: &Limits) -> Result<(), String> {
    let m = measure(meshes, lighting, settings, ppi, false, limits)?;
    let size = (m.cols * m.samples, m.rows * m.samples);
    let s = scene(meshes, lighting, m.projection, m.z, m.clip, size, f64::from(size.0) / m.rect.width()).ok_or(TOO_LARGE)?;
    limits.check(s.width, s.height).map_err(|_| TOO_LARGE)?;
    if s.indices.len() as u64 / 3 > limits.max_triangles || s.vertices.len() as u64 > limits.max_vertices || s.lights.len() > limits.max_lights {
        return Err(TOO_LARGE.into());
    }
    let transform =
        |matrix: &[[f32; 4]], p: [f32; 3], row: usize| matrix[row][0] * p[0] + matrix[row][1] * p[1] + matrix[row][2] * p[2] + matrix[row][3];
    let mut work = 0u64;
    for tri in s.indices.as_chunks::<3>().0 {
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
/// the range of their depths. `None` with no mesh point, a point that isn't finite, or one at or
/// behind the eye.
fn extent(meshes: &[SolidMesh], plane: &[[f64; 3]], projection: MeshProjection) -> Option<(Rect, [f64; 2])> {
    let mut bounds: Option<Rect> = None;
    let mut z = [f64::INFINITY, f64::NEG_INFINITY];
    meshes.iter().flat_map(|m| &m.mesh.positions).next()?;
    for p in meshes.iter().flat_map(|m| &m.mesh.positions).chain(plane) {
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

/// The scene of `meshes` for an image `size` raster pixels with clip matrix `clip`: every triangle in world
/// space (mesh space with y down, as the page is), opaque ones first, then
/// those of see-through solids from back to front; one material for each mesh; one parallel light,
/// casting shadows, for each of `lighting`'s lights. `scale` is raster pixels per point, including
/// the samples per image pixel.
fn scene(
    meshes: &[SolidMesh],
    lighting: &Lighting,
    projection: MeshProjection,
    z: [f64; 2],
    clip: [[f32; 4]; 4],
    size: (u32, u32),
    scale: f64,
) -> Option<Scene> {
    let eye = projection.eye.unwrap_or(z[1] + 1.0);
    let mut vertices = vec![];
    let mut opaque: Vec<[u32; 3]> = vec![];
    let mut clear: Vec<([u32; 3], f64)> = vec![];
    let mut materials = vec![];
    for (index, m) in meshes.iter().enumerate() {
        let [r, g, b, alpha] = m.color.map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 });
        materials.push(craft_raster3d::Material {
            base: [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), 1.0],
            metallic: m.material.metallic() as f32,
            roughness: m.material.roughness() as f32,
            opacity: alpha,
            double_sided: true,
            unlit: !lighting.shade,
            casts_shadows: true,
            ..Default::default()
        });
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
            if alpha >= 1.0 {
                opaque.push(tri);
            } else {
                let depth = t.iter().map(|&i| mesh.positions[i as usize][2]).sum::<f64>() / 3.0;
                clear.push((tri, depth));
            }
        }
    }
    clear.sort_by(|a, b| a.1.total_cmp(&b.1));
    // The shadow plane: drawn only where a shadow falls on it, black at the vector shadow's
    // opacity, behind every surface, so first in the see-through range.
    let mut plane = vec![];
    if let Some(q) = lighting.receiver.filter(|_| lighting.shade && lighting.shadows) {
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
        textures: vec![],
        texels: vec![],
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
/// the raster effects resolution of `doc` (72 ppi without one). An error when it can't be made: the
/// effect then draws its shaded faces. With `check_only`, validate the colors and scene limits
/// without producing pixels, returning `Ok(None)` when it fits.
pub(crate) fn art(
    doc: Option<&vectorcraft_doc::Document>,
    id: NodeId,
    lighting: &Lighting,
    meshes: &[SolidMesh],
    settings: RenderSettings,
    check_only: bool,
) -> Result<Option<Arc<Node>>, String> {
    // Mapped graphics and see-through solids keep their shaded faces, which draw the graphics and
    // apply a solid's opacity once to the whole surface.
    if meshes.iter().any(|m| m.graphics.is_some() || m.color[3].is_nan() || m.color[3] < 1.0) {
        return Err(OPAQUE_ONLY.into());
    }
    let ppi = doc.map_or(72.0, |d| d.raster_ppi());
    if check_only {
        check(meshes, lighting, settings, ppi, &Limits::default())?;
        return Ok(None);
    }
    let key = image_key(meshes, lighting, settings, ppi);
    let made = match cached(key) {
        Some(made) => made,
        None => {
            let made = render(meshes, lighting, settings, ppi, false, &Limits::default())
                .and_then(|image| image_object(&image).ok_or_else(|| TOO_LARGE.to_string()));
            keep(key, &made);
            made
        }
    };
    made.map(|object| Some(Arc::new(Node::new(id, NodeKind::Image(Box::new(object))))))
}

/// Most rendered images [`art`] keeps for reuse, and most PNG bytes they hold together. VectorCraft's
/// own values.
const KEPT_IMAGES: usize = 32;
const KEPT_BYTES: usize = 64 << 20;

/// What [`art`] made, newest last, under the key of what it was made from ([`image_key`]).
type Kept = Vec<(u128, Result<ImageObject, String>)>;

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
        let at = kept.iter().position(|(k, _)| *k == key)?;
        let entry = kept.remove(at);
        let made = entry.1.clone();
        kept.push(entry);
        Some(made)
    })
    .flatten()
}

/// Keep `made` under `key`, letting the oldest go past [`KEPT_IMAGES`] or [`KEPT_BYTES`].
fn keep(key: u128, made: &Result<ImageObject, String>) {
    let bytes = |m: &Result<ImageObject, String>| m.as_ref().ok().and_then(|o| o.pixels.as_ref()).map_or(0, |b| b.bytes.len());
    if bytes(made) > KEPT_BYTES {
        return;
    }
    with_kept(|kept| {
        kept.retain(|(k, _)| *k != key);
        kept.push((key, made.clone()));
        while kept.len() > KEPT_IMAGES || kept.iter().map(|(_, m)| bytes(m)).sum::<usize>() > KEPT_BYTES {
            drop(kept.remove(0));
        }
    });
}

/// A 128-bit hash of everything a rendered image is made from: every mesh's points, normals,
/// texture coordinates, triangles, color, material and projection, the lights, ambient light,
/// shading, shadows and shadow plane, the render settings and the resolution. Moving, turning or
/// reshaping the object, or changing any setting, changes it; panning and redrawing do not.
fn image_key(meshes: &[SolidMesh], lighting: &Lighting, settings: RenderSettings, ppi: f64) -> u128 {
    use std::hash::{Hash, Hasher};
    let half = |seed: u8| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut h);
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
        [settings.quality as f64, settings.resolution.unwrap_or(f64::NAN), f64::from(u8::from(settings.white)), ppi].into_iter().for_each(&mut f);
        settings.color_model.id().hash(&mut h);
        for m in meshes {
            m.mesh.triangles.hash(&mut h);
        }
        h.finish()
    };
    (u128::from(half(1)) << 64) | u128::from(half(2))
}

/// Can the solids of `items` be drawn as a rendered image: is each painted with a solid color (or
/// nothing) in Normal blending, with no member's opacity mask or blending mode applying to them
/// (`masked`)? Otherwise the effect draws its shaded faces, which keep gradients, patterns, mapped
/// graphics, masks and blending.
pub(crate) fn takes<'a>(items: impl IntoIterator<Item = &'a vectorcraft_doc::AppearanceItem>, masked: bool) -> bool {
    use vectorcraft_doc::AppearanceItem;
    use vectorcraft_doc::color::Paint;
    !masked
        && items.into_iter().all(|i| match i {
            AppearanceItem::Fill(f) => matches!(f.paint, Paint::Solid { .. } | Paint::None) && f.blend == Default::default(),
            AppearanceItem::Stroke(s) => matches!(s.paint, Paint::Solid { .. } | Paint::None) && s.blend == Default::default(),
        })
}

/// The lights a 3D effect with parameters `p` shades its faces with: Revolve's ([`crate::revolve_options`])
/// for Revolve, the other effects' ([`super::view_options`]) otherwise.
pub(crate) fn lighting(id: &str, p: &serde_json::Value) -> Lighting {
    let (lights, ambient, shade) = if id == crate::REVOLVE {
        let o = crate::revolve_options(p);
        (o.active_lights(), o.ambient, o.shade)
    } else {
        let v = super::view_options(p);
        (v.active_lights(), v.ambient, v.shade)
    };
    let lit = lights.iter().any(|l| l.intensity > 0.0);
    let shadows = super::shadow::rendered_options(p, lit).is_some();
    Lighting { lights, diffusion: vec![], ambient, shade, shadows, receiver: None }
}

/// The shadow settings a rendered image of a 3D effect with parameters `p` and lights `lighting`
/// draws its shadow plane with; `None` with Shadows off or no light lighting the art.
pub(crate) fn plane_settings(p: &serde_json::Value, lighting: &Lighting) -> Option<vectorcraft_three_d::Shadow> {
    super::shadow::rendered_options(p, lighting.lights.iter().any(|l| l.intensity > 0.0))
}

#[cfg(test)]
#[path = "rendered/tests.rs"]
mod tests;
