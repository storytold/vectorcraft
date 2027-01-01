use std::io::Cursor;

use craft_mesh::{AlphaMode, Scene, TextureRef, UvTransform, Wrap};
use image::{DynamicImage, RgbaImage};
use vectorcraft_doc::{Document, MaterialAlpha, MaterialMapRole as Role, MaterialPreset, MaterialWrap, SurfaceMaterial};

use super::Exported;
use super::formats::{MAX_BYTES, ReadResult};

fn failure(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn wrap(mode: MaterialWrap) -> Wrap {
    match mode {
        MaterialWrap::Repeat => Wrap::Repeat,
        MaterialWrap::Clamp => Wrap::Clamp,
        MaterialWrap::Mirror => Wrap::Mirror,
    }
}

struct Export<'a> {
    doc: &'a Document,
    preset: &'a MaterialPreset,
    /// The material format the warnings name.
    format: &'static str,
    scene: Scene,
    bytes: usize,
    warnings: Vec<String>,
}

impl Export<'_> {
    /// glTF core images are PNG or JPEG, with base and emissive maps in sRGB. Decode the
    /// source within the same budget as importing a material and make an interoperable PNG.
    fn load(&self, role: Role) -> ReadResult<Option<RgbaImage>> {
        let Some(map) = self.preset.surface.maps.get(&role) else { return Ok(None) };
        let blob = self.doc.images.get(&map.key).ok_or("A material map is missing")?;
        let (image, icc) = vectorcraft_doc::decode::decode_within(&blob.bytes, 256 << 20).map_err(failure)?.ok_or("Material image is too large")?;
        let color = matches!(role, Role::BaseColor | Role::Emissive);
        let image = if color && !map.linear { vectorcraft_doc::source_icc::in_srgb(image, icc.as_deref()) } else { image };
        let mut rgba = image.into_rgba8();
        if color && map.linear {
            for pixel in rgba.pixels_mut() {
                for value in &mut pixel.0[..3] {
                    *value = (craft_texture::linear_to_srgb(f32::from(*value) / 255.0).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
        if role == Role::Normal && self.preset.surface.normal_y_down {
            for pixel in rgba.pixels_mut() {
                pixel.0[1] = 255 - pixel.0[1];
            }
        }
        Ok(Some(rgba))
    }

    fn texture(&mut self, name: &str, image: RgbaImage) -> ReadResult<TextureRef> {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image).write_to(&mut png, image::ImageFormat::Png).map_err(failure)?;
        let bytes = png.into_inner();
        self.bytes = self.bytes.saturating_add(bytes.len());
        if self.bytes > MAX_BYTES {
            return Err("Material images exceed the export size limit".into());
        }
        let index = self.scene.images.len();
        self.scene.images.push(craft_mesh::Image { name: name.into(), mime_type: Some("image/png".into()), data: Some(bytes), ..Default::default() });
        let s = &self.preset.surface;
        Ok(TextureRef {
            image: index,
            uv_set: 0,
            wrap: s.wrap.map(wrap),
            transform: Some(UvTransform { offset: s.offset, rotation: s.rotation.to_radians(), scale: s.repeat }),
        })
    }

    /// The size one picture of all of `images` has ([`dimensions`]), with a warning once when that is
    /// smaller than the largest of them.
    fn size(&mut self, images: &[Option<&RgbaImage>]) -> (u32, u32) {
        let (w, h) = dimensions(images);
        if images.iter().flatten().any(|image| image.width() > w || image.height() > h) {
            let warning = format!("The {} material has pictures of at most 4096 pixels along a side; larger maps were made smaller.", self.format);
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
        (w, h)
    }

    fn single(&mut self, name: &str, role: Role) -> ReadResult<Option<TextureRef>> {
        self.load(role)?.map(|image| self.texture(name, image)).transpose()
    }

    fn base(&mut self) -> ReadResult<(Option<TextureRef>, bool)> {
        let color = self.load(Role::BaseColor)?;
        let opacity = self.load(Role::Opacity)?;
        if color.is_none() && opacity.is_none() {
            return Ok((None, false));
        }
        let (w, h) = self.size(&[color.as_ref(), opacity.as_ref()]);
        let mut color = resize(color, w, h, [255; 4], &self.preset.surface, Role::BaseColor)?;
        if let Some(opacity) = opacity {
            let opacity = resize(Some(opacity), w, h, [255; 4], &self.preset.surface, Role::Opacity)?;
            for (pixel, alpha) in color.pixels_mut().zip(opacity.pixels()) {
                pixel.0[3] = ((u16::from(pixel.0[3]) * u16::from(alpha.0[0]) + 127) / 255) as u8;
            }
        }
        if self.preset.surface.alpha == MaterialAlpha::Opaque {
            for pixel in color.pixels_mut() {
                pixel.0[3] = 255;
            }
        }
        let transparent = color.pixels().any(|p| p.0[3] < 255);
        Ok((Some(self.texture("Base color", color)?), transparent))
    }

    fn metallic_roughness(&mut self) -> ReadResult<Option<TextureRef>> {
        let rough = self.load(Role::Roughness)?;
        let metal = self.load(Role::Metallic)?;
        if rough.is_none() && metal.is_none() {
            return Ok(None);
        }
        let (w, h) = self.size(&[rough.as_ref(), metal.as_ref()]);
        let rough = resize(rough, w, h, [255; 4], &self.preset.surface, Role::Roughness)?;
        let metal = resize(metal, w, h, [255; 4], &self.preset.surface, Role::Metallic)?;
        let packed = RgbaImage::from_fn(w, h, |x, y| image::Rgba([255, rough.get_pixel(x, y).0[0], metal.get_pixel(x, y).0[0], 255]));
        Ok(Some(self.texture("Metallic roughness", packed)?))
    }

    fn normal(&mut self) -> ReadResult<Option<TextureRef>> {
        if let Some(image) = self.load(Role::Normal)? {
            if self.preset.surface.maps.contains_key(&Role::Height) {
                self.warnings
                    .push(format!("The {} material carries its normal map; keep the texture-set package for the separate height map.", self.format));
            }
            return Ok(Some(self.texture("Normal", image)?));
        }
        let Some(height) = self.load(Role::Height)? else { return Ok(None) };
        let (w, h) = self.size(&[Some(&height)]);
        let height = resize(Some(height), w, h, [0; 4], &self.preset.surface, Role::Height)?;
        let mut limits = craft_texture::Limits::default();
        limits.max_side = 4096;
        limits.max_pixels = 4096 * 4096;
        limits.max_bytes = limits.max_pixels * 16;
        let gray =
            craft_texture::Image::try_generate(w, h, craft_texture::Kind::Gray, &limits, |x, y| [f32::from(height.get_pixel(x, y).0[0]) / 255.0; 4])
                .map_err(failure)?;
        use craft_texture::normal::{HeightNormalOptions, NormalConvention, encode_normal, normal_from_neighborhood, try_height_to_normal};
        let surface = &self.preset.surface;
        let normal = if surface.wrap.contains(&MaterialWrap::Repeat) {
            craft_texture::Image::try_generate(w, h, craft_texture::Kind::Color, &limits, |x, y| {
                let heights = surface.height_neighborhood([x, y], [w, h], |x, y| gray.get_gray(x, y, false));
                let [r, g, b] = encode_normal(normal_from_neighborhood(heights, surface.height_scale), NormalConvention::OpenGl);
                [r, g, b, 1.0]
            })
            .map_err(failure)?
        } else {
            let mut options = HeightNormalOptions::default();
            options.strength = surface.height_scale;
            try_height_to_normal(&gray, &options, &limits).map_err(failure)?
        };
        let image = RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba(normal.get(i64::from(x), i64::from(y), false).map(|p| (p.clamp(0.0, 1.0) * 255.0).round() as u8))
        });
        self.warnings.push(format!("The height map was converted to a tangent-space normal map for {}.", self.format));
        Ok(Some(self.texture("Normal", image)?))
    }
}

/// Fit the largest map into a 4096-side export plane, holding the limit before merging
/// mismatched input dimensions. Its axes retain the normalized texture coordinates.
fn dimensions(images: &[Option<&RgbaImage>]) -> (u32, u32) {
    let (w, h) = images.iter().flatten().fold((1, 1), |(w, h), image| (w.max(image.width()), h.max(image.height())));
    let scale = f64::from(4096u32.min(w.max(h))) / f64::from(w.max(h));
    ((f64::from(w) * scale).round().max(1.0) as u32, (f64::from(h) * scale).round().max(1.0) as u32)
}

/// `image` filtered to `w` × `h` pixels, at most 4096 along a side; `default` everywhere without one.
/// Color maps are in sRGB.
pub(crate) fn resize(image: Option<RgbaImage>, w: u32, h: u32, default: [u8; 4], surface: &SurfaceMaterial, role: Role) -> ReadResult<RgbaImage> {
    let Some(image) = image else { return Ok(RgbaImage::from_pixel(w, h, image::Rgba(default))) };
    if image.dimensions() == (w, h) {
        return Ok(image);
    }
    // load has encoded color maps in sRGB for glTF. The common filter reads linear
    // color and alpha-weighted base color, and chooses its intermediate axis before allocating.
    let filtered =
        surface.filtered_map(&DynamicImage::ImageRgba8(image), role, false, [w, h]).ok_or("Material texture scaling exceeds the image limits")?;
    let color = matches!(role, Role::BaseColor | Role::Emissive);
    Ok(RgbaImage::from_fn(w, h, |x, y| {
        let mut pixel = filtered.get_pixel(x, y).0;
        if color {
            pixel[..3].iter_mut().for_each(|v| *v = craft_texture::linear_to_srgb(*v));
        }
        image::Rgba(pixel.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
    }))
}

/// A material with its glTF texture images, reused by material and 3D-object export. The warnings
/// name `format`, the format the material is written in. Each image belongs to one texture.
pub(crate) fn surface_material(
    doc: &Document,
    preset: &MaterialPreset,
    format: &'static str,
) -> ReadResult<(craft_mesh::Material, Vec<craft_mesh::Image>, Vec<String>)> {
    let s = &preset.surface;
    let mut export = Export { doc, preset, format, scene: Scene::default(), bytes: 0, warnings: vec![] };
    let (base_color_texture, transparent) = export.base()?;
    let base_color = s.base_color.unwrap_or([1.0; 4]);
    let alpha_mode = match s.alpha {
        MaterialAlpha::Opaque => AlphaMode::Opaque,
        MaterialAlpha::Mask => AlphaMode::Mask(s.alpha_cutoff),
        MaterialAlpha::Blend => AlphaMode::Blend,
        MaterialAlpha::Auto if transparent || base_color[3] < 1.0 => AlphaMode::Blend,
        MaterialAlpha::Auto => AlphaMode::Opaque,
    };
    let material = craft_mesh::Material {
        name: preset.name.clone(),
        base_color,
        metallic: s.metallic as f32,
        roughness: s.roughness as f32,
        emissive: s.emissive,
        alpha_mode,
        double_sided: true,
        unlit: s.unlit,
        base_color_texture,
        metallic_roughness_texture: export.metallic_roughness()?,
        normal_texture: export.normal()?,
        normal_scale: s.normal_scale,
        occlusion_texture: export.single("Occlusion", Role::AmbientOcclusion)?,
        occlusion_strength: s.occlusion_strength,
        emissive_texture: export.single("Emissive", Role::Emissive)?,
        ..Default::default()
    };
    Ok((material, export.scene.images, export.warnings))
}

pub(super) fn export(doc: &Document, preset: &MaterialPreset, json_file: bool) -> ReadResult<Exported> {
    let (material, images, warnings) = surface_material(doc, preset, "glTF")?;
    let scene = Scene { materials: vec![material], images, ..Default::default() };
    Ok(Exported { bytes: encode_scene(&scene, json_file)?, warnings })
}

pub(crate) fn encode_scene(scene: &Scene, json_file: bool) -> ReadResult<Vec<u8>> {
    let limits = craft_mesh::Limits { max_data_bytes: MAX_BYTES, ..Default::default() };
    let glb = craft_mesh::gltf::write_glb(scene, &limits).map_err(failure)?;
    let bytes = if json_file {
        // Use the shared glTF writer's validated JSON and binary chunks, replacing its single
        // GLB buffer with a data URI to make a self-contained JSON glTF file.
        let (json, bin) = craft_mesh::gltf::split_glb(&glb).map_err(failure)?;
        let mut doc: serde_json::Value = serde_json::from_slice(json).map_err(failure)?;
        if let Some(bin) = bin {
            let buffer = doc
                .get_mut("buffers")
                .and_then(serde_json::Value::as_array_mut)
                .and_then(|buffers| buffers.first_mut())
                .ok_or("The glTF binary chunk has no buffer declaration")?;
            buffer["uri"] = serde_json::Value::String(format!("data:application/octet-stream;base64,{}", vectorcraft_format::base64_encode(bin)));
        }
        serde_json::to_vec_pretty(&doc).map_err(failure)?
    } else {
        glb
    };
    if bytes.len() > MAX_BYTES {
        return Err("The exported material exceeds the file size limit".into());
    }
    Ok(bytes)
}
