use std::collections::HashSet;
use std::sync::{Arc, Weak};

use craft_raster3d::{Material, TexInfo, Vertex};
use craft_texture::{Image, Kind, Limits};
use vectorcraft_doc::{Document, MaterialAlpha, MaterialMapPixels, MaterialMapRole as Role, MaterialWrap, SurfaceMaterial};

use super::SolidMesh;

const MAP_SIDE: u32 = 1024;
const MAX_MAP_BYTES: u64 = 256 << 20;
const MAX_TEXELS: usize = 8 << 20;

const INVALID: &str = "A material texture is missing, invalid or over the texture limits";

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

fn load(doc: Option<&Document>, surface: &SurfaceMaterial, role: Role) -> Result<Option<Image>, String> {
    let Some(reference) = surface.maps.get(&role) else { return Ok(None) };
    let blob = doc.and_then(|d| d.images.get(&reference.key)).ok_or(INVALID)?;
    let (image, icc) = vectorcraft_doc::decode::decode_within(&blob.bytes, MAX_MAP_BYTES).map_err(err)?.ok_or(INVALID)?;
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

impl Textures {
    /// Prepare each distinct surface once. Checking bounds validates the referenced image
    /// headers without decoding or allocating their float planes.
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
                    for map in surface.maps.values() {
                        let bytes = &doc.and_then(|d| d.images.get(&map.key)).ok_or(INVALID)?.bytes;
                        let (w, h) = vectorcraft_doc::header_size(bytes).ok_or(INVALID)?;
                        if u64::from(w) * u64::from(h) * 4 > MAX_MAP_BYTES {
                            return Err(INVALID.into());
                        }
                    }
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
        let base = load(doc, surface, Role::BaseColor)?;
        let opacity = load(doc, surface, Role::Opacity)?;
        if base.is_some() || opacity.is_some() {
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
            let combined = Image::try_generate_uv(w, h, Kind::Color, &limits(), |u, v| {
                let mut pixel = base.as_ref().map_or([1.0; 4], |image| image.sample_axes(u, v, tiling));
                if premultiply && pixel[3] > 0.0 {
                    let alpha = pixel[3];
                    pixel[..3].iter_mut().for_each(|v| *v /= alpha);
                }
                pixel[3] *= opacity.as_ref().map_or(1.0, |image| image.sample_axes(u, v, tiling)[0]);
                pixel
            })
            .map_err(err)?;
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
    use vectorcraft_doc::{ImageBlob, MaterialMap};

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
}
