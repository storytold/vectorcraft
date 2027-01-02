use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};

use craft_raster3d::{Material, TexInfo, Vertex};
use craft_texture::{Image, Kind, Limits};
use vectorcraft_doc::{Document, ImageBlob, MaterialAlpha, MaterialMap, MaterialMapPixels, MaterialMapRole as Role, MaterialWrap, SurfaceMaterial};

use super::SolidMesh;

const MAP_SIDE: u32 = 1024;
const MAX_MAP_BYTES: u64 = 256 << 20;
const MAX_TEXELS: usize = 8 << 20;

pub(super) const INVALID: &str = "A material texture is missing, invalid or over the texture limits";

#[derive(Clone, Copy)]
struct Slots {
    base: i32,
    mr: i32,
    normal: i32,
    ao: i32,
    emissive: i32,
    transparent: bool,
}

impl Default for Slots {
    fn default() -> Self {
        Self { base: -1, mr: -1, normal: -1, ao: -1, emissive: -1, transparent: false }
    }
}

#[derive(Default)]
pub(super) struct Textures {
    pub info: Vec<TexInfo>,
    pub pixels: Vec<[f32; 4]>,
    slots: Vec<Slots>,
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_side = MAP_SIDE;
    limits.max_pixels = u64::from(MAP_SIDE) * u64::from(MAP_SIDE);
    limits.max_bytes = limits.max_pixels * 16;
    limits
}

fn err<E>(_: E) -> String {
    INVALID.into()
}

fn size(w: u32, h: u32) -> (u32, u32) {
    let longest = w.max(h).max(1);
    let scale = f64::from(MAP_SIDE.min(longest)) / f64::from(longest);
    ((f64::from(w) * scale).round().max(1.0) as u32, (f64::from(h) * scale).round().max(1.0) as u32)
}

fn finite_unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

fn render_texture_map(image: image::DynamicImage, role: Role, linear: bool, surface: &SurfaceMaterial) -> Result<MaterialMapPixels, String> {
    let (w, h) = size(image.width(), image.height());
    surface.filtered_map(&image, role, linear, [w, h]).ok_or_else(|| INVALID.into())
}

#[cfg(test)]
thread_local! {
    /// How often this thread read a texture.
    pub(super) static TEXTURES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn decode(bytes: &[u8]) -> Result<vectorcraft_doc::decode::DecodedImage, String> {
    #[cfg(test)]
    TEXTURES_READ.with(|n| n.set(n.get() + 1));
    vectorcraft_doc::decode::decode_within(bytes, MAX_MAP_BYTES).map_err(err)?.ok_or_else(|| INVALID.into())
}

/// Most image decode results kept for reuse.
const KEPT_DECODES: usize = 8 * vectorcraft_doc::MaterialPreset::MAX;

/// Whether each image decodes, newest last. The weak references keep the addresses unique.
type KeptDecodes = Vec<(Weak<Vec<u8>>, bool)>;
static DECODES: Mutex<KeptDecodes> = Mutex::new(Vec::new());

fn remembered(list: &mut KeptDecodes, source: &Weak<Vec<u8>>) -> Option<bool> {
    let at = list.iter().position(|(bytes, _)| bytes.ptr_eq(source))?;
    let entry = list.remove(at);
    let good = entry.1;
    list.push(entry);
    Some(good)
}

fn remember(list: &mut KeptDecodes, source: Weak<Vec<u8>>, good: bool) {
    list.retain(|(bytes, _)| !bytes.ptr_eq(&source));
    if list.len() >= KEPT_DECODES {
        list.remove(0);
    }
    list.push((source, good));
}

fn load(doc: Option<&Document>, surface: &SurfaceMaterial, role: Role) -> Result<Option<Image>, String> {
    let Some(reference) = surface.maps.get(&role) else { return Ok(None) };
    let blob = doc.and_then(|d| d.images.get(&reference.key)).ok_or(INVALID)?;
    let decoded = decode(&blob.bytes);
    if let Ok(mut list) = DECODES.lock() {
        remember(&mut list, Arc::downgrade(&blob.bytes), decoded.is_ok());
    }
    let (image, icc) = decoded?;
    let color = matches!(role, Role::BaseColor | Role::Emissive);
    let image = if color && !reference.linear { vectorcraft_doc::source_icc::in_srgb(image, icc.as_deref()) } else { image };
    // Filter color in linear light, sanitize float data before filtering, and keep the
    // original image unchanged for export.
    let image = render_texture_map(image, role, reference.linear, surface)?;
    let (w, h) = image.dimensions();
    let kind = if color || role == Role::Normal { Kind::Color } else { Kind::Gray };
    Image::try_generate(w, h, kind, &limits(), |x, y| {
        let mut p = image.get_pixel(x, y).0.map(finite_unit);
        if role == Role::Normal && surface.normal_y_down {
            p[1] = 1.0 - p[1];
        }
        p
    })
    .map(Some)
    .map_err(err)
}

/// Derive normals with the same per-axis edge sampling the surface uses when drawing.
fn height_normal(height: &Image, surface: &SurfaceMaterial) -> Result<Image, String> {
    use craft_texture::normal::{HeightNormalOptions, NormalConvention, encode_normal, normal_from_neighborhood, try_height_to_normal};

    let repeat = surface.wrap.map(|mode| mode == MaterialWrap::Repeat);
    if !repeat[0] && !repeat[1] {
        let mut options = HeightNormalOptions::default();
        options.strength = surface.height_scale;
        return try_height_to_normal(height, &options, &limits()).map_err(err);
    }
    if !surface.height_scale.is_finite() {
        return Err(INVALID.into());
    }

    Image::try_generate(height.width(), height.height(), Kind::Color, &limits(), |x, y| {
        let heights = surface.height_neighborhood([x, y], [height.width(), height.height()], |x, y| height.get_gray(x, y, false));
        let [r, g, b] = encode_normal(normal_from_neighborhood(heights, surface.height_scale), NormalConvention::OpenGl);
        [r, g, b, 1.0]
    })
    .map_err(err)
}

fn same_size(images: &[Option<&Image>]) -> (u32, u32) {
    images.iter().flatten().fold((1, 1), |(w, h), image| (w.max(image.width()), h.max(image.height())))
}

/// The base color texture `base` of `surface` in linear light, its alpha multiplied by the texture
/// `opacity`. `None` without either texture.
fn colored(surface: &SurfaceMaterial, base: Option<Image>, opacity: Option<Image>) -> Result<Option<Image>, String> {
    let tiling = surface.wrap.map(|mode| mode == MaterialWrap::Repeat);
    if base.is_none() && opacity.is_none() {
        return Ok(None);
    }
    let (w, h) = same_size(&[base.as_ref(), opacity.as_ref()]);
    let premultiply = surface.alpha != MaterialAlpha::Opaque && base.as_ref().is_some_and(|image| (image.width(), image.height()) != (w, h));
    let base = if premultiply {
        base.map(|image| {
            Image::try_generate(image.width(), image.height(), Kind::Color, &limits(), |x, y| {
                let mut pixel = image.get(i64::from(x), i64::from(y), false);
                let alpha = pixel[3];
                pixel[..3].iter_mut().for_each(|v| *v *= alpha);
                pixel
            })
            .map_err(err)
        })
        .transpose()?
    } else {
        base
    };
    Image::try_generate_uv(w, h, Kind::Color, &limits(), |u, v| {
        let mut pixel = base.as_ref().map_or([1.0; 4], |image| image.sample_axes(u, v, tiling));
        if premultiply && pixel[3] > 0.0 {
            let alpha = pixel[3];
            pixel[..3].iter_mut().for_each(|v| *v /= alpha);
        }
        pixel[3] *= opacity.as_ref().map_or(1.0, |image| image.sample_axes(u, v, tiling)[0]);
        pixel
    })
    .map(Some)
    .map_err(err)
}

/// A surface's textures in one value each, for faces that are drawn without textures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Averages {
    /// The average linear color of the base color texture where the surface shows, white without one.
    pub base: [f32; 3],
    /// The part of the surface that shows, 0 to 1: its alpha, the share of it that passes the cutoff
    /// of a mask, or all of an opaque surface.
    pub shown: f32,
    /// The average linear color of the emissive texture, white without one.
    pub emissive: [f32; 3],
}

impl Averages {
    /// The averages of `surface` over its [`colored`] and emissive textures.
    fn of(surface: &SurfaceMaterial, colored: Option<&Image>, emissive: Option<&Image>) -> Self {
        let factor = surface.base_color.map_or(1.0, |[.., alpha]| alpha);
        let (base, shown) = average(colored, |alpha| match surface.alpha {
            MaterialAlpha::Opaque => 1.0,
            MaterialAlpha::Mask if factor * alpha < surface.alpha_cutoff => 0.0,
            MaterialAlpha::Mask => 1.0,
            MaterialAlpha::Auto | MaterialAlpha::Blend => factor * alpha,
        });
        let (emissive, _) = average(emissive, |_| 1.0);
        Self { base, shown, emissive }
    }
}

/// The average color of `texture` with each pixel weighted by what `weight` makes of its alpha, and
/// the average weight. A missing texture is opaque white, and so is the color of one whose weights are all 0.
fn average(texture: Option<&Image>, weight: impl Fn(f32) -> f32) -> ([f32; 3], f32) {
    const WHITE: &[[f32; 4]] = &[[1.0; 4]];
    let pixels = texture.map_or(WHITE, |image| image.data().as_chunks::<4>().0);
    let (mut sum, mut weights) = ([0.0f64; 3], 0.0f64);
    for &[r, g, b, alpha] in pixels {
        let weight = f64::from(weight(alpha));
        weights += weight;
        for (sum, value) in sum.iter_mut().zip([r, g, b]) {
            *sum += weight * f64::from(value);
        }
    }
    let color = if weights > 0.0 { sum.map(|sum| (sum / weights) as f32) } else { [1.0; 3] };
    (color, (weights / pixels.len().max(1) as f64) as f32)
}

/// Most surfaces whose [`averages`] are kept for reuse, as many as the material library holds.
const KEPT_AVERAGES: usize = vectorcraft_doc::MaterialPreset::MAX;

/// The averages made last, newest last: the surface they are of, the image data its textures were read
/// from, and the averages.
type KeptAverages = Vec<(SurfaceMaterial, Vec<Weak<Vec<u8>>>, Averages)>;

/// The averages of `surface` with the images of `doc`. A texture that can't be read counts as none.
/// Redrawing the surface reads no texture again, and neither does changing a property that the
/// averages do not depend on.
pub(super) fn averages(doc: Option<&Document>, surface: &SurfaceMaterial) -> Averages {
    static KEPT: Mutex<KeptAverages> = Mutex::new(Vec::new());
    averages_in(&KEPT, doc, surface)
}

/// [`averages`], reused from `kept` and added to it.
fn averages_in(kept: &Mutex<KeptAverages>, doc: Option<&Document>, surface: &SurfaceMaterial) -> Averages {
    let averaged = |role: &Role| matches!(role, Role::BaseColor | Role::Opacity | Role::Emissive);
    let alpha = surface.base_color.map_or(1.0, |[.., alpha]| alpha);
    let factor = if matches!(surface.alpha, MaterialAlpha::Auto | MaterialAlpha::Blend) { alpha } else { 1.0 };
    let with_alpha = |mut values: Averages| {
        values.shown *= factor;
        // When no pixel shows, its color is white, as in `average`.
        if factor == 0.0 {
            values.base = [1.0; 3];
        }
        values
    };
    let mask = surface.alpha == MaterialAlpha::Mask;
    let defaults = SurfaceMaterial::default();
    let surface = SurfaceMaterial {
        base_color: mask.then_some([1.0, 1.0, 1.0, alpha]),
        maps: surface.maps.iter().filter(|(role, _)| averaged(role)).map(|(role, map)| (*role, map.clone())).collect(),
        alpha: surface.alpha,
        alpha_cutoff: if mask { surface.alpha_cutoff } else { defaults.alpha_cutoff },
        wrap: surface.wrap,
        ..defaults
    };
    if surface.maps.is_empty() {
        return with_alpha(Averages::of(&surface, None, None));
    }
    let image = |key: &String| doc.and_then(|d| d.images.get(key)).map_or_else(Weak::new, |blob| Arc::downgrade(&blob.bytes));
    let sources: Vec<Weak<Vec<u8>>> = surface.maps.values().map(|map| image(&map.key)).collect();
    if let Ok(mut list) = kept.lock()
        && let Some(at) = list.iter().position(|(of, from, _)| *of == surface && from.iter().zip(&sources).all(|(a, b)| a.ptr_eq(b)))
    {
        let entry = list.remove(at);
        let found = entry.2;
        list.push(entry);
        return with_alpha(found);
    }
    let [base, opacity, emissive] = [Role::BaseColor, Role::Opacity, Role::Emissive].map(|role| load(doc, &surface, role));
    let colored = colored(&surface, base.unwrap_or_default(), opacity.unwrap_or_default());
    let found = Averages::of(&surface, colored.unwrap_or_default().as_ref(), emissive.unwrap_or_default().as_ref());
    if let Ok(mut list) = kept.lock() {
        if list.len() >= KEPT_AVERAGES {
            list.remove(0);
        }
        list.push((surface, sources, found));
    }
    with_alpha(found)
}

/// Whether the image `blob` of a texture decodes, when something has tried that already.
pub fn texture_known_readable(blob: &ImageBlob) -> Option<bool> {
    DECODES.lock().ok().and_then(|mut list| remembered(&mut list, &Arc::downgrade(&blob.bytes)))
}

/// Decodes the image `blob` of a texture and remembers whether that worked ([`texture_known_readable`]).
pub fn texture_readable(blob: &ImageBlob) -> bool {
    let good = decode(&blob.bytes).is_ok();
    if let Ok(mut list) = DECODES.lock() {
        remember(&mut list, Arc::downgrade(&blob.bytes), good);
    }
    good
}

thread_local! {
    /// The images that [`leaving_textures_unread`] has not decoded, while it runs.
    static LEFT_UNREAD: RefCell<Option<Vec<ImageBlob>>> = const { RefCell::new(None) };
}

/// Runs `f`, in which the warnings of 3D effects in Rendered mode decode no texture. One that nothing has decoded yet
/// counts as readable there. Returns the images of those textures too, each once, for [`texture_readable`].
pub fn leaving_textures_unread<T>(f: impl FnOnce() -> T) -> (T, Vec<ImageBlob>) {
    struct Outer(Option<Vec<ImageBlob>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            LEFT_UNREAD.set(self.0.take());
        }
    }
    let _outer = Outer(LEFT_UNREAD.replace(Some(vec![])));
    let made = f();
    (made, LEFT_UNREAD.take().unwrap_or_default())
}

/// In [`leaving_textures_unread`], notes the image `blob` and returns true.
fn leaves_unread(blob: &ImageBlob) -> bool {
    LEFT_UNREAD.with_borrow_mut(|left| {
        let Some(left) = left else { return false };
        if !left.iter().any(|noted| Arc::ptr_eq(&noted.bytes, &blob.bytes)) {
            left.push(blob.clone());
        }
        true
    })
}

/// The textures that an image of `surface` is drawn with. A Normal map takes the place of a Height map.
fn drawn_maps(surface: &SurfaceMaterial) -> impl Iterator<Item = &MaterialMap> {
    let normal = surface.maps.contains_key(&Role::Normal);
    surface.maps.iter().filter(move |(role, _)| !(normal && **role == Role::Height)).map(|(_, map)| map)
}

/// Checks the header of each of the textures `maps` and any remembered decode result. With `read`, also decodes images
/// whose result is unknown, except in [`leaving_textures_unread`].
fn check_maps<'a>(doc: Option<&Document>, maps: impl IntoIterator<Item = &'a MaterialMap>, read: bool) -> Result<(), String> {
    maps.into_iter().try_for_each(|map| {
        let blob = doc.and_then(|d| d.images.get(&map.key)).ok_or(INVALID)?;
        let (w, h) = vectorcraft_doc::header_size(&blob.bytes).ok_or(INVALID)?;
        if (u64::from(w) * u64::from(h)).saturating_mul(4) > MAX_MAP_BYTES {
            return Err(INVALID.into());
        }
        let good = texture_known_readable(blob).unwrap_or_else(|| !read || leaves_unread(blob) || texture_readable(blob));
        if good { Ok(()) } else { Err(INVALID.into()) }
    })
}

/// The message for any texture of `surface` that can't be read from the images of `doc`.
pub(super) fn unread(doc: Option<&Document>, surface: &SurfaceMaterial) -> Option<String> {
    check_maps(doc, surface.maps.values(), true).err()
}

/// [`unread`] for the textures that an image of `surface` is drawn with ([`drawn_maps`]).
pub(super) fn unread_when_drawn(doc: Option<&Document>, surface: &SurfaceMaterial) -> Option<String> {
    check_maps(doc, drawn_maps(surface), true).err()
}

impl Textures {
    /// Prepare each distinct surface once. Checking bounds validates the image headers and uses known
    /// decode results without reading pixels or allocating their float planes.
    pub(super) fn prepare(doc: Option<&Document>, meshes: &[SolidMesh], decode: bool) -> Result<Self, String> {
        let mut out = Self::default();
        if meshes.iter().all(|mesh| mesh.surface.is_none()) {
            return Ok(out);
        }
        let mut known: Vec<(&SurfaceMaterial, Slots)> = vec![];
        for mesh in meshes {
            let slots = if let Some(surface) = mesh.surface.as_deref() {
                if let Some((_, slots)) = known.iter().find(|(s, _)| *s == surface) {
                    *slots
                } else {
                    if known.len() == vectorcraft_doc::MaterialPreset::MAX {
                        return Err(INVALID.into());
                    }
                    check_maps(doc, drawn_maps(surface), false)?;
                    let slots = if decode {
                        out.add_surface(doc, surface)?
                    } else {
                        Slots {
                            transparent: surface.maps.contains_key(&Role::Opacity) || surface.maps.contains_key(&Role::BaseColor),
                            ..Slots::default()
                        }
                    };
                    known.push((surface, slots));
                    slots
                }
            } else {
                Slots::default()
            };
            out.slots.push(slots);
        }
        Ok(out)
    }

    fn add(&mut self, image: &Image, wrap: [MaterialWrap; 2]) -> Result<i32, String> {
        let count = image.width() as usize * image.height() as usize;
        if self.pixels.len().saturating_add(count) > MAX_TEXELS {
            return Err(INVALID.into());
        }
        self.pixels.try_reserve(count).map_err(err)?;
        let offset = self.pixels.len() as u32;
        let index = self.info.len() as i32;
        let wrap_id = |mode| match mode {
            MaterialWrap::Repeat => 0,
            MaterialWrap::Clamp => 1,
            MaterialWrap::Mirror => 2,
        };
        self.info.push(TexInfo { offset, width: image.width(), height: image.height(), wrap_u: wrap_id(wrap[0]), wrap_v: wrap_id(wrap[1]) });
        match image.kind() {
            Kind::Color => self.pixels.extend_from_slice(image.data().as_chunks::<4>().0),
            Kind::Gray => self.pixels.extend(image.data().iter().map(|&v| [v, v, v, 1.0])),
        }
        Ok(index)
    }

    fn add_surface(&mut self, doc: Option<&Document>, surface: &SurfaceMaterial) -> Result<Slots, String> {
        let mut slots = Slots::default();
        let tiling = surface.wrap.map(|mode| mode == MaterialWrap::Repeat);
        let (base, opacity) = (load(doc, surface, Role::BaseColor)?, load(doc, surface, Role::Opacity)?);
        if let Some(combined) = colored(surface, base, opacity)? {
            slots.transparent = combined.data().as_chunks::<4>().0.iter().any(|pixel| pixel[3] < 1.0);
            slots.base = self.add(&combined, surface.wrap)?;
        }
        let rough = load(doc, surface, Role::Roughness)?;
        let metal = load(doc, surface, Role::Metallic)?;
        if rough.is_some() || metal.is_some() {
            let (w, h) = same_size(&[rough.as_ref(), metal.as_ref()]);
            // The shared rasterizer multiplies the packed channels by the scalar material
            // factors. Missing channels are therefore 1, so their factor is unchanged.
            let resize = |image: Option<Image>| -> Result<Image, String> {
                match image {
                    Some(image) if (image.width(), image.height()) == (w, h) => Ok(image),
                    Some(image) => Image::try_generate_uv(w, h, Kind::Gray, &limits(), |u, v| image.sample_axes(u, v, tiling)).map_err(err),
                    None => Image::try_filled(w, h, Kind::Gray, [1.0; 4], &limits()).map_err(err),
                }
            };
            let rough = resize(rough)?;
            let metal = resize(metal)?;
            let mut sources = craft_texture::packing::OrmSources::default();
            sources.roughness = Some(&rough);
            sources.metallic = Some(&metal);
            let packed = craft_texture::packing::try_pack_orm(&sources, &limits()).map_err(err)?;
            slots.mr = self.add(&packed, surface.wrap)?;
        }
        let mut normal = load(doc, surface, Role::Normal)?;
        if normal.is_none()
            && let Some(height) = load(doc, surface, Role::Height)?
        {
            normal = Some(height_normal(&height, surface)?);
        }
        if let Some(normal) = normal {
            slots.normal = self.add(&normal, surface.wrap)?;
        }
        if let Some(ao) = load(doc, surface, Role::AmbientOcclusion)? {
            slots.ao = self.add(&ao, surface.wrap)?;
        }
        if let Some(emissive) = load(doc, surface, Role::Emissive)? {
            slots.emissive = self.add(&emissive, surface.wrap)?;
        }
        Ok(slots)
    }

    pub(super) fn has_normal(&self, index: usize) -> bool {
        self.slots.get(index).is_some_and(|slots| slots.normal >= 0)
    }

    pub(super) fn apply(&self, index: usize, mesh: &SolidMesh, material: &mut Material) {
        let Some(surface) = mesh.surface.as_ref() else { return };
        let slots = self.slots.get(index).copied().unwrap_or_default();
        if let Some(color) = surface.base_color {
            material.base = color;
        }
        material.normal_scale = surface.normal_scale;
        material.occlusion_strength = surface.occlusion_strength;
        material.emissive = surface.emissive;
        material.tex_base = slots.base;
        material.tex_mr = slots.mr;
        material.tex_normal = slots.normal;
        material.tex_occlusion = slots.ao;
        material.tex_emissive = slots.emissive;
        material.unlit |= surface.unlit;
        material.alpha_cutoff = surface.alpha_cutoff;
        material.alpha_mode = match surface.alpha {
            MaterialAlpha::Opaque => 0,
            MaterialAlpha::Mask => 1,
            MaterialAlpha::Blend => 2,
            MaterialAlpha::Auto => u32::from(slots.transparent || material.base[3] < 1.0) * 2,
        };
    }
}

/// Map the mesh's already-authored UVs and derive tangent frames with the shared MikkTSpace
/// implementation when relief maps need them. VectorCraft creates a separate corner for each
/// triangle, so no tangent discontinuity needs a vertex split.
pub(super) fn mapped_vertices(mesh: &SolidMesh, vertices: &mut [Vertex], tangents: bool) {
    let Some(surface) = mesh.surface.as_ref() else { return };
    for vertex in vertices.iter_mut() {
        vertex.uv = surface.map_uv(vertex.uv);
    }
    if !tangents {
        return;
    }
    use craft_mesh_ops::glam::{Vec2, Vec3};
    let mut tangent_mesh = craft_mesh_ops::Mesh {
        positions: vertices.iter().map(|v| Vec3::from_array(v.pos)).collect(),
        normals: vertices.iter().map(|v| Vec3::from_array(v.normal)).collect(),
        uvs: vertices.iter().map(|v| Vec2::from_array(v.uv)).collect(),
        indices: mesh.mesh.triangles.iter().flatten().copied().collect(),
        ..Default::default()
    };
    tangent_mesh.compute_tangents();
    for (vertex, tangent) in vertices.iter_mut().zip(tangent_mesh.tangents) {
        vertex.tangent = tangent.to_array();
    }
}

/// A weak reference keeps the image allocation's address unique while a rendered result is
/// cached, without keeping the potentially large image data alive.
pub(super) fn source_handles(doc: Option<&Document>, meshes: &[SolidMesh]) -> Vec<Weak<Vec<u8>>> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    if let Some(doc) = doc {
        for map in meshes.iter().filter_map(|m| m.surface.as_ref()).flat_map(|s| s.maps.values()) {
            if let Some(blob) = doc.images.get(&map.key)
                && seen.insert(Arc::as_ptr(&blob.bytes))
            {
                found.push(Arc::downgrade(&blob.bytes));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_raster3d::srgb_to_linear;

    fn map(doc: &mut Document, surface: &mut SurfaceMaterial, role: Role, image: impl Into<image::DynamicImage>) {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.into().write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let key = format!("{role:?}");
        doc.images.insert(key.clone(), ImageBlob::png(bytes.into_inner()));
        surface.maps.insert(role, MaterialMap { key, linear: true });
    }

    #[test]
    fn oversized_srgb_color_maps_average_in_linear_light() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial { alpha: MaterialAlpha::Opaque, ..Default::default() };
        for role in [Role::BaseColor, Role::Emissive] {
            map(
                &mut doc,
                &mut surface,
                role,
                image::RgbaImage::from_fn(2048, 2, |x, _| image::Rgba(if x.is_multiple_of(2) { [0, 0, 0, 64] } else { [255, 255, 255, 192] })),
            );
            for linear in [false, true] {
                surface.maps.get_mut(&role).unwrap().linear = linear;
                let resized = load(Some(&doc), &surface, role).unwrap().unwrap();
                assert_eq!((resized.width(), resized.height()), (1024, 1));
                let value = resized.get(512, 0, false);
                for &sample in &value[..3] {
                    assert!((sample - 0.5).abs() < 0.01, "{role:?}, linear={linear}: {value:?}");
                }
                assert!((value[3] - 128.0 / 255.0).abs() < 0.005, "alpha is linear: {value:?}");
            }
        }
    }

    #[test]
    fn oversized_base_color_filters_transparent_pixels_without_color_fringes() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        for role in [Role::BaseColor, Role::Emissive] {
            map(
                &mut doc,
                &mut surface,
                role,
                image::RgbaImage::from_fn(2048, 2, |x, _| image::Rgba(if x.is_multiple_of(2) { [255, 0, 0, 0] } else { [0, 0, 255, 255] })),
            );
            surface.maps.get_mut(&role).unwrap().linear = false;
            for alpha in [MaterialAlpha::Auto, MaterialAlpha::Mask, MaterialAlpha::Blend, MaterialAlpha::Opaque] {
                surface.alpha = alpha;
                let image = load(Some(&doc), &surface, role).unwrap().unwrap();
                let pixel = image.get(512, 0, false);
                let expected = if role == Role::BaseColor && alpha != MaterialAlpha::Opaque { [0.0, 0.0, 1.0, 0.5] } else { [0.5, 0.0, 0.5, 0.5] };
                for (actual, expected) in pixel.into_iter().zip(expected) {
                    assert!((actual - expected).abs() < 0.01, "{role:?}, {alpha:?}: {pixel:?}");
                }
            }
        }
    }

    #[test]
    fn combining_base_color_with_larger_opacity_map_weights_color_by_base_alpha() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial { wrap: [MaterialWrap::Clamp; 2], ..Default::default() };
        map(
            &mut doc,
            &mut surface,
            Role::BaseColor,
            image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [255, 0, 0, 0] } else { [0, 0, 255, 255] })),
        );
        map(&mut doc, &mut surface, Role::Opacity, image::RgbaImage::from_pixel(4, 1, image::Rgba([128; 4])));
        for alpha in [MaterialAlpha::Auto, MaterialAlpha::Mask, MaterialAlpha::Blend, MaterialAlpha::Opaque] {
            surface.alpha = alpha;
            let mut textures = Textures::default();
            let slots = textures.add_surface(Some(&doc), &surface).unwrap();
            let info = &textures.info[slots.base as usize];
            assert_eq!((info.width, info.height), (4, 1));
            let pixel = textures.pixels[info.offset as usize + 1];
            let expected = if alpha == MaterialAlpha::Opaque { [0.75, 0.0, 0.25] } else { [0.0, 0.0, 1.0] };
            for (actual, expected) in pixel[..3].iter().zip(expected) {
                assert!((*actual - expected).abs() < 0.00001, "{alpha:?}: {pixel:?}");
            }
            assert!((pixel[3] - 0.25 * 128.0 / 255.0).abs() < 0.00001, "{pixel:?}");
        }
    }

    #[test]
    fn oversized_float_data_maps_sanitize_source_samples_before_filtering() {
        let source = image::Rgba32FImage::from_fn(2048, 2, |x, _| {
            image::Rgba(if x.is_multiple_of(2) { [f32::NAN, f32::INFINITY, -1.0, f32::NAN] } else { [1.0, 0.5, 2.0, 1.0] })
        });
        for role in [Role::Roughness, Role::Metallic, Role::Height, Role::AmbientOcclusion, Role::Opacity, Role::Normal] {
            let image = render_texture_map(image::DynamicImage::ImageRgba32F(source.clone()), role, true, &SurfaceMaterial::default()).unwrap();
            let value = image.get_pixel(512, 0).0.map(finite_unit);
            assert!((value[0] - 0.5).abs() < 0.01, "{role:?}: {value:?}");
            if role == Role::Normal {
                assert!((value[1] - 0.25).abs() < 0.01 && (value[2] - 0.5).abs() < 0.01, "{value:?}");
            }
        }
    }

    #[test]
    fn oversized_color_maps_keep_sixteen_bit_samples() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        let values = [12345u16, 23456, 34567, 45678];
        map(&mut doc, &mut surface, Role::BaseColor, image::ImageBuffer::from_pixel(2048, 2, image::Rgba(values)));
        surface.maps.get_mut(&Role::BaseColor).unwrap().linear = false;
        let resized = load(Some(&doc), &surface, Role::BaseColor).unwrap().unwrap();
        let actual = resized.get(512, 0, false);
        for i in 0..3 {
            assert!((actual[i] - srgb_to_linear(f32::from(values[i]) / 65535.0)).abs() < 0.00001, "{actual:?}");
        }
        assert!((actual[3] - f32::from(values[3]) / 65535.0).abs() < 0.00001, "{actual:?}");
    }

    #[test]
    fn float_color_samples_are_made_finite_before_filtering() {
        for (w, h) in [(2048, 2), (2, 2048)] {
            let source = image::Rgba32FImage::from_fn(w, h, |x, y| {
                let i = if w > h { x } else { y };
                image::Rgba(if i.is_multiple_of(2) { [f32::NAN, f32::INFINITY, -1.0, f32::NAN] } else { [1.0, 0.5, 2.0, 1.0] })
            });
            let (rw, rh) = size(w, h);
            let surface = SurfaceMaterial { alpha: MaterialAlpha::Opaque, ..Default::default() };
            let resized = surface.filtered_map(&image::DynamicImage::ImageRgba32F(source), Role::BaseColor, false, [rw, rh]).unwrap();
            let value = resized.get_pixel(rw / 2, rh / 2).0;
            let expected = [0.5, srgb_to_linear(0.5) / 2.0, 0.5, 0.5];
            for (sample, expected) in value.into_iter().zip(expected) {
                assert!((sample - expected).abs() < 0.00001, "{value:?}");
            }
        }
    }

    #[test]
    fn height_map_normals_respect_each_surface_wrap_axis() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial { height_scale: 1.0, ..Default::default() };
        let heights = [63, 126, 63, 0];
        map(
            &mut doc,
            &mut surface,
            Role::Height,
            image::RgbaImage::from_fn(4, 4, |x, y| {
                let h = (heights[x as usize] + heights[y as usize]) as u8;
                image::Rgba([h, h, h, 255])
            }),
        );
        for wrap in [
            [MaterialWrap::Repeat; 2],
            [MaterialWrap::Repeat, MaterialWrap::Clamp],
            [MaterialWrap::Mirror, MaterialWrap::Repeat],
            [MaterialWrap::Clamp; 2],
            [MaterialWrap::Mirror; 2],
        ] {
            surface.wrap = wrap;
            let mut textures = Textures::default();
            let slots = textures.add_surface(Some(&doc), &surface).unwrap();
            let actual = textures.pixels[textures.info[slots.normal as usize].offset as usize];
            let [gx, gy] = wrap.map(|mode| if mode == MaterialWrap::Repeat { 63.0 / 255.0 } else { 31.5 / 255.0 });
            let length = (gx * gx + gy * gy + 1.0_f32).sqrt();
            let expected = [0.5 - gx / length / 2.0, 0.5 + gy / length / 2.0, 0.5 + 1.0 / length / 2.0, 1.0];
            for (sample, wanted) in actual.into_iter().zip(expected) {
                assert!((sample - wanted).abs() < 0.00001, "{wrap:?}: {actual:?}, {expected:?}");
            }
        }
    }

    #[test]
    fn material_combining_respects_the_wrap_of_each_axis() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        map(
            &mut doc,
            &mut surface,
            Role::BaseColor,
            image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba([255 * (1 - x) as u8, 255 * (1 - y) as u8, 0, 255])),
        );
        map(&mut doc, &mut surface, Role::Opacity, image::RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])));
        map(&mut doc, &mut surface, Role::Roughness, image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([255 * (1 - x) as u8; 4])));
        map(&mut doc, &mut surface, Role::Metallic, image::RgbaImage::from_fn(4, 2, |_, y| image::Rgba([255 * (1 - y) as u8; 4])));
        for (wrap, expected) in [
            ([MaterialWrap::Repeat; 2], [0.75, 0.75]),
            ([MaterialWrap::Clamp, MaterialWrap::Repeat], [1.0, 0.75]),
            ([MaterialWrap::Repeat, MaterialWrap::Mirror], [0.75, 1.0]),
            ([MaterialWrap::Clamp; 2], [1.0, 1.0]),
        ] {
            surface.wrap = wrap;
            let mut textures = Textures::default();
            let slots = textures.add_surface(Some(&doc), &surface).unwrap();
            let base = textures.pixels[textures.info[slots.base as usize].offset as usize];
            let mr = textures.pixels[textures.info[slots.mr as usize].offset as usize];
            assert_eq!([base[0], base[1]], expected, "base color edge for {wrap:?}");
            assert_eq!(mr[1], expected[0], "roughness edge for {wrap:?}");
        }
    }

    #[test]
    fn smaller_opacity_and_metallic_maps_respect_the_surface_edge() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        map(&mut doc, &mut surface, Role::BaseColor, image::RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])));
        map(&mut doc, &mut surface, Role::Opacity, image::RgbaImage::from_fn(1, 2, |_, y| image::Rgba([255 * (1 - y) as u8; 4])));
        map(&mut doc, &mut surface, Role::Roughness, image::RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])));
        map(&mut doc, &mut surface, Role::Metallic, image::RgbaImage::from_fn(1, 2, |_, y| image::Rgba([255 * (1 - y) as u8; 4])));
        for (mode, expected) in [(MaterialWrap::Repeat, 0.75), (MaterialWrap::Clamp, 1.0), (MaterialWrap::Mirror, 1.0)] {
            surface.wrap = [MaterialWrap::Repeat, mode];
            let mut textures = Textures::default();
            let slots = textures.add_surface(Some(&doc), &surface).unwrap();
            let base = textures.pixels[textures.info[slots.base as usize].offset as usize];
            let mr = textures.pixels[textures.info[slots.mr as usize].offset as usize];
            assert_eq!(base[3], expected, "opacity edge for {mode:?}");
            assert_eq!(mr[2], expected, "metallic edge for {mode:?}");
        }
    }

    /// A texture holds an opaque red pixel and a blue one at an alpha of 0.2. Each color counts by how much of its
    /// pixel shows, and with a mask only the pixels that reach the cutoff show.
    #[test]
    fn averages_count_each_color_by_how_much_of_it_shows() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        map(
            &mut doc,
            &mut surface,
            Role::BaseColor,
            image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 51] })),
        );
        let red = 1.0 / 1.2;
        for (alpha, cutoff, factor, base, shown) in [
            (MaterialAlpha::Auto, 0.5, 1.0, [red, 0.0, 1.0 - red], 0.6),
            (MaterialAlpha::Blend, 0.5, 0.5, [red, 0.0, 1.0 - red], 0.3),
            (MaterialAlpha::Opaque, 0.5, 0.5, [0.5, 0.0, 0.5], 1.0),
            (MaterialAlpha::Mask, 0.5, 1.0, [1.0, 0.0, 0.0], 0.5),
            (MaterialAlpha::Mask, 0.5, 0.5, [1.0, 0.0, 0.0], 0.5),
            (MaterialAlpha::Mask, 0.125, 1.0, [0.5, 0.0, 0.5], 1.0),
            (MaterialAlpha::Mask, 0.5, 0.25, [1.0; 3], 0.0),
        ] {
            (surface.alpha, surface.alpha_cutoff) = (alpha, cutoff);
            surface.base_color = Some([1.0, 1.0, 1.0, factor]);
            let found = averages(Some(&doc), &surface);
            for (value, want) in found.base.into_iter().chain([found.shown]).zip(base.into_iter().chain([shown])) {
                assert!((value - want).abs() < 0.00001, "{alpha:?}, cutoff {cutoff}, factor {factor}: {found:?}");
            }
        }
    }

    /// A black and a gray pixel average to half of the gray's light. The average of their stored values is darker
    /// once it is converted to linear light, and lighter without a conversion.
    #[test]
    fn averages_are_taken_in_linear_light() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial::default();
        for role in [Role::BaseColor, Role::Emissive] {
            let pixels = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [0, 0, 0, 255] } else { [188, 188, 188, 255] }));
            map(&mut doc, &mut surface, role, pixels);
            surface.maps.get_mut(&role).unwrap().linear = false;
        }
        let half = srgb_to_linear(188.0 / 255.0) / 2.0;
        let found = averages(Some(&doc), &surface);
        for value in found.base.into_iter().chain(found.emissive) {
            assert!((value - half).abs() < 0.0001, "{half} expected: {found:?}");
        }
    }

    /// The average base color of `surface` in steps of 1/255, and how many textures were read for it.
    fn base_and_reads(kept: &Mutex<KeptAverages>, doc: Option<&Document>, surface: &SurfaceMaterial) -> ([f32; 3], usize) {
        let before = TEXTURES_READ.with(std::cell::Cell::get);
        let base = averages_in(kept, doc, surface).base.map(|v| (v * 255.0).round());
        (base, TEXTURES_READ.with(std::cell::Cell::get) - before)
    }

    fn one_pixel(color: [u8; 4]) -> image::RgbaImage {
        image::RgbaImage::from_pixel(1, 1, image::Rgba(color))
    }

    /// A texture that can't be read counts as none, and the other textures of its surface stay. The surface then has
    /// the message for it, also when the file has lost its last bytes and still gives the size of its image.
    #[test]
    fn averages_keep_the_textures_that_can_be_read() {
        for (broken, lost) in
            [(None, 0), (Some(Role::BaseColor), 20), (Some(Role::Opacity), 20), (Some(Role::Emissive), 20), (Some(Role::Emissive), usize::MAX)]
        {
            let mut doc = Document::new(10.0, 10.0);
            let mut surface = SurfaceMaterial::default();
            map(&mut doc, &mut surface, Role::BaseColor, one_pixel([255, 0, 0, 255]));
            map(&mut doc, &mut surface, Role::Opacity, one_pixel([51, 51, 51, 255]));
            map(&mut doc, &mut surface, Role::Emissive, one_pixel([0, 255, 0, 255]));
            if let Some(role) = broken {
                let key = surface.maps[&role].key.clone();
                let bytes = &doc.images[&key].bytes;
                let left = bytes[..bytes.len().saturating_sub(lost)].to_vec();
                doc.images.insert(key, ImageBlob::png(left));
            }
            assert_eq!(check_maps(Some(&doc), surface.maps.values(), false).is_ok(), lost != usize::MAX, "{broken:?}");
            assert_eq!(unread(Some(&doc), &surface).is_some(), broken.is_some(), "{broken:?}");
            let found = averages(Some(&doc), &surface);
            let base = if broken == Some(Role::BaseColor) { [1.0; 3] } else { [1.0, 0.0, 0.0] };
            let shown = if broken == Some(Role::Opacity) { 1.0 } else { 0.2 };
            let emissive = if broken == Some(Role::Emissive) { [1.0; 3] } else { [0.0, 1.0, 0.0] };
            let values = found.base.into_iter().chain([found.shown]).chain(found.emissive);
            for (value, want) in values.zip(base.into_iter().chain([shown]).chain(emissive)) {
                assert!((value - want).abs() < 0.00001, "{broken:?}: {found:?}");
            }
        }
    }

    /// Drawing a surface again reads no texture, and neither does a change of a property that the averages do not
    /// depend on. Another image under the same key is read, and a texture that is not there counts as none.
    #[test]
    fn averages_read_a_texture_again_only_when_they_can_change() {
        let [red, blue, white] = [[255.0, 0.0, 0.0], [0.0, 0.0, 255.0], [255.0; 3]];
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial { base_color: Some([1.0; 4]), ..Default::default() };
        map(&mut doc, &mut surface, Role::BaseColor, one_pixel([255, 0, 0, 255]));
        let kept = Mutex::new(vec![]);
        assert_eq!(base_and_reads(&kept, Some(&doc), &surface), (red, 1), "the first draw");
        assert_eq!(base_and_reads(&kept, Some(&doc), &surface), (red, 0), "the same surface");
        let other = SurfaceMaterial { roughness: 0.25, emissive: [0.5; 3], base_color: Some([0.5, 0.25, 0.0, 1.0]), ..surface.clone() };
        assert_eq!(base_and_reads(&kept, Some(&doc), &other), (red, 0), "another roughness, emission and base color");
        for (alpha, base) in [(0.25, red), (0.0, white)] {
            let faded = SurfaceMaterial { base_color: Some([1.0, 1.0, 1.0, alpha]), ..surface.clone() };
            let before = TEXTURES_READ.with(std::cell::Cell::get);
            let found = averages_in(&kept, Some(&doc), &faded);
            assert_eq!(TEXTURES_READ.with(std::cell::Cell::get), before, "reads at base alpha {alpha}");
            assert_eq!(found.base.map(|v| (v * 255.0).round()), base, "color at base alpha {alpha}");
            assert!((found.shown - alpha).abs() < f32::EPSILON, "coverage at base alpha {alpha}");
            let plain = SurfaceMaterial { maps: Default::default(), ..faded };
            let shown = averages_in(&kept, None, &plain).shown;
            assert!((shown - alpha).abs() < f32::EPSILON, "coverage without textures at base alpha {alpha}");
        }
        assert_eq!(base_and_reads(&kept, None, &surface).0, white, "no image");
        map(&mut doc, &mut surface, Role::BaseColor, one_pixel([0, 0, 255, 255]));
        assert_eq!(base_and_reads(&kept, Some(&doc), &surface), (blue, 1), "another image");
    }

    /// A surface stays until as many others as the list holds have been drawn since its last draw.
    #[test]
    fn averages_keep_the_surfaces_drawn_last() {
        let mut doc = Document::new(10.0, 10.0);
        let mut surface = SurfaceMaterial { alpha: MaterialAlpha::Mask, alpha_cutoff: 1.0, ..Default::default() };
        map(&mut doc, &mut surface, Role::BaseColor, one_pixel([255, 0, 0, 255]));
        let middle = KEPT_AVERAGES / 2;
        for (others, again, reads) in [(KEPT_AVERAGES - 1, None, 0), (KEPT_AVERAGES, None, 1), (KEPT_AVERAGES, Some(middle), 0)] {
            let kept = Mutex::new(vec![]);
            base_and_reads(&kept, Some(&doc), &surface);
            for i in 0..others {
                if again == Some(i) {
                    base_and_reads(&kept, Some(&doc), &surface);
                }
                let other = SurfaceMaterial { alpha_cutoff: i as f32 / KEPT_AVERAGES as f32, ..surface.clone() };
                base_and_reads(&kept, Some(&doc), &other);
            }
            let (_, read) = base_and_reads(&kept, Some(&doc), &surface);
            assert_eq!(read, reads, "after {others} others, drawn again before {again:?}");
            assert_eq!(kept.lock().unwrap().len(), KEPT_AVERAGES, "cache size after {others} others");
        }
    }
}
