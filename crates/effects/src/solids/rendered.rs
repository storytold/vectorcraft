//! Render Settings › Rendered: the solids of a 3D effect drawn as one image, with a depth buffer,
//! the metallic-roughness shading of every light and the shadows each light casts on the solids,
//! instead of the shaded vector faces. The image lies on the page where the vector faces lie: each
//! mesh point goes through the projection the effect draws its faces with
//! ([`vectorcraft_three_d::MeshProjection`]).
use std::io::Cursor;
use std::sync::Arc;

use craft_raster3d::{Limits, Scene, Vertex, srgb_to_linear, try_encode, try_render_cpu, try_shadow_maps};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind};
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

/// The message for Revolve on a group or on a fill or stroke, which draws its shaded faces.
pub const OBJECTS_ONLY: &str = "Revolve renders on a single object only; showing the shaded faces instead";

/// Why a visible 3D effect in rendered mode on `n` draws shaded faces instead of an image.
/// Messages are English, to be translated when displayed. `None` when no rendered effect falls back.
pub fn rendered_warning(doc: &vectorcraft_doc::Document, n: &Node) -> Option<String> {
    let rendered = |fx: &vectorcraft_doc::Effect| fx.visible && crate::renders_image(fx);
    if !n.appearance.effects.iter().any(rendered) && !n.appearance.items.iter().any(|i| i.effects().iter().any(rendered)) {
        return None;
    }
    let mut warning = None;
    if crate::has_revolve(n) {
        let _ = crate::revolve::art_reporting(Some(doc), n, false, true, &mut warning);
    } else {
        let _ = super::solid_art_reporting(Some(doc), n, true, &mut warning);
    }
    warning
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
    /// The ambient light, 0 to 2.
    pub ambient: f64,
    /// Shading on: off, the solids show their paint unlit, as the shaded faces do.
    pub shade: bool,
}

/// A rendered image: `cols` × `rows` straight-alpha sRGB RGBA8 pixels covering `rect` on the page,
/// made with `samples` × `samples` samples a pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub rect: Rect,
    pub cols: u32,
    pub rows: u32,
    pub samples: u32,
    pub pixels: Vec<u8>,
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
    let Measured { projection, rect, z, clip, cols, rows, samples: k, low } = measure(meshes, settings, doc_ppi, draft, limits)?;
    let mut scene = scene(meshes, lighting, projection, z, clip, (cols * k, rows * k)).ok_or_else(too_large)?;
    scene.ssaa = k;
    #[cfg(test)]
    RASTERIZATIONS.with(|n| n.set(n.get() + 1));
    if lighting.shade {
        try_shadow_maps(&mut scene, low, limits).map_err(|_| too_large())?;
    }
    let (mut image, _) = try_render_cpu(&scene, limits).map_err(|_| too_large())?;
    try_encode(&mut image).map_err(|_| too_large())?;
    let pixels = image
        .data
        .iter()
        .flat_map(|p| {
            let p = if settings.white { [p[0] + 1.0 - p[3], p[1] + 1.0 - p[3], p[2] + 1.0 - p[3], 1.0] } else { *p };
            let a = p[3].clamp(0.0, 1.0);
            let straight = |c: f32| if a > 0.0 { (c / a).clamp(0.0, 1.0) } else { 0.0 };
            [straight(p[0]), straight(p[1]), straight(p[2]), a].map(|c| (c * 255.0).round() as u8)
        })
        .collect();
    Ok(Rendered { rect, cols, rows, samples: k, pixels })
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

/// Measure the image and choose its samples without building a scene or producing pixels.
fn measure(meshes: &[SolidMesh], settings: RenderSettings, doc_ppi: f64, draft: bool, limits: &Limits) -> Result<Measured, String> {
    let too_large = || TOO_LARGE.to_string();
    let projection = meshes.first().and_then(|m| m.projection).ok_or_else(too_large)?;
    if meshes.iter().any(|m| m.projection != Some(projection)) {
        return Err(too_large());
    }
    let (bounds, z) = extent(meshes, projection).ok_or_else(too_large)?;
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
/// craft-raster3d at 64383b5906b5a0a14fa4bea21dac379f2deae4bc: lib.rs:178-223,
/// scene.rs:242-278,325-328, raster.rs:245-281,307-385,740-747 and
/// shadow.rs:109-135,262-276,316-356,413-449,500-515,533-538,576-657.
/// Measured solids lie inside the clip volume and use opaque, visible materials and directional
/// lights only, so each source triangle contributes one bounding box, without clipping or an
/// alpha-discard search. Raster and shadow work have separate budgets, as in the renderer.
fn check(meshes: &[SolidMesh], lighting: &Lighting, settings: RenderSettings, ppi: f64, limits: &Limits) -> Result<(), String> {
    let m = measure(meshes, settings, ppi, false, limits)?;
    let s = scene(meshes, lighting, m.projection, m.z, m.clip, (m.cols * m.samples, m.rows * m.samples)).ok_or(TOO_LARGE)?;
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
    if s.lights.is_empty() || s.indices.is_empty() {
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
    let sizes = craft_raster3d::shadow_sizes(s.width, s.height, m.low, &vec![1; s.lights.len()]);
    let mut work = 0u64;
    for (light, size) in s.lights.iter().zip(sizes) {
        let Some(size) = size else { continue };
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
        for tri in s.indices.as_chunks::<3>().0 {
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

/// The page bounds the points of `meshes` project to, and the range of their depths. `None` with no
/// point, a point that isn't finite, or one at or behind the eye.
fn extent(meshes: &[SolidMesh], projection: MeshProjection) -> Option<(Rect, [f64; 2])> {
    let mut bounds: Option<Rect> = None;
    let mut z = [f64::INFINITY, f64::NEG_INFINITY];
    for p in meshes.iter().flat_map(|m| &m.mesh.positions) {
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
    let (lo, hi) = (DEPTH_MARGIN * w(z0), (1.0 - DEPTH_MARGIN) * w(z1));
    let dz = (hi - lo) / (z1 - z0);
    let d0 = lo - dz * z0;
    if !(dz > 0.0 && dz.is_finite() && d0.is_finite()) {
        return None;
    }
    let m = [[2.0 / rw, 0.0, -a * inv_eye, a], [0.0, -2.0 / rh, -b * inv_eye, b], [0.0, 0.0, dz, d0], [0.0, 0.0, -inv_eye, 1.0]];
    let m = m.map(|row| row.map(|v| v as f32));
    m.iter().flatten().all(|v| v.is_finite()).then_some(m)
}

/// The scene of `meshes` for an image `size` raster pixels with clip matrix `clip`: every triangle in world
/// space (mesh space with y down, as the page is), opaque ones first, then
/// those of see-through solids from back to front; one material for each mesh; one parallel light,
/// casting shadows, for each of `lighting`'s lights.
fn scene(meshes: &[SolidMesh], lighting: &Lighting, projection: MeshProjection, z: [f64; 2], clip: [[f32; 4]; 4], size: (u32, u32)) -> Option<Scene> {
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
    // Later meshes paint over earlier ones in the shaded faces. Submit their opaque triangles
    // first so the strict depth test keeps that paint when surfaces share a depth.
    let opaque_count = (opaque.len() * 3) as u32;
    let indices = opaque.into_iter().rev().flatten().chain(clear.into_iter().flat_map(|(t, _)| t)).collect();
    let lights = lighting
        .lights
        .iter()
        .filter(|_| lighting.shade)
        .map(|l| {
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
                shadow: 0,
                shadow_darkness: 1.0,
                shadow_diffusion: l.softness as f32,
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
    let raw = image::RgbaImage::from_raw(image.cols, image.rows, image.pixels.clone())?;
    let mut png = vec![];
    raw.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    let blob = ImageBlob::png(png);
    let cell = image.rect.width() / f64::from(image.cols);
    let object = ImageObject {
        key: blob.content_key(),
        width: image.cols,
        height: image.rows,
        xf: Affine::new([cell, 0.0, 0.0, image.rect.height() / f64::from(image.rows), image.rect.x0, image.rect.y0]),
        link: None,
        placement: Default::default(),
        pixels: Some(Arc::new(blob)),
    };
    Some(Arc::new(Node::new(id, NodeKind::Image(Box::new(object)))))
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
    image_node(id, &render(meshes, lighting, settings, ppi, false, &Limits::default())?).map(Some).ok_or_else(|| TOO_LARGE.into())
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
    if id == crate::REVOLVE {
        let o = crate::revolve_options(p);
        Lighting { lights: o.active_lights(), ambient: o.ambient, shade: o.shade }
    } else {
        let v = super::view_options(p);
        Lighting { lights: v.active_lights(), ambient: v.ambient, shade: v.shade }
    }
}

#[cfg(test)]
#[path = "rendered/tests.rs"]
mod tests;
