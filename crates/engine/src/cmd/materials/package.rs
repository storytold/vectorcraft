use std::collections::BTreeMap;
use std::io::Cursor;

use serde::{Deserialize, Serialize};
use vectorcraft_doc::{Document, MaterialAlpha, MaterialMapRole as Role, MaterialPreset, MaterialWrap, SurfaceMaterial};

use super::formats::{Imported, ReadResult};

const MANIFEST: &str = "vectorcraft-material.json";
const COMBINED_OPACITY: &str = "maps/material_CombinedOpacity.png";
const MAX_MAP_ALLOC: u64 = 256 << 20;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    material: MaterialPreset,
    files: BTreeMap<String, String>,
}

pub(super) struct Exported {
    pub bytes: Vec<u8>,
    pub warnings: Vec<String>,
}

fn failure(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn role_name(role: Role, surface: &SurfaceMaterial) -> &'static str {
    match role {
        Role::BaseColor => "BaseColor",
        Role::Roughness => "Roughness",
        Role::Metallic => "Metallic",
        Role::Normal if surface.normal_y_down => "NormalDX",
        Role::Normal => "NormalGL",
        Role::AmbientOcclusion => "AmbientOcclusion",
        Role::Height => "Height",
        Role::Opacity => "Opacity",
        Role::Emissive => "Emissive",
    }
}

pub(super) fn read_manifest(bytes: &[u8], mut read: impl FnMut(&str) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(failure)?;
    if manifest.version != 1 || !manifest.material.valid() {
        return Err("Invalid material package manifest".into());
    }
    let mut imported = Imported { preset: manifest.material, images: BTreeMap::new(), warnings: vec![] };
    let mut total = 0u64;
    for map in imported.preset.surface.maps.values() {
        if imported.images.contains_key(&map.key) {
            continue;
        }
        let file = manifest.files.get(&map.key).ok_or("The material package is missing a map")?;
        if craft_zip::has_traversal_component(file) {
            return Err("Unsafe material map path".into());
        }
        let image = read(file)?;
        total = total.saturating_add(image.len() as u64);
        if total > 512 << 20 {
            return Err("Material maps exceed the import limit".into());
        }
        vectorcraft_doc::decode::decode_within(&image, 256 << 20).map_err(failure)?.ok_or("Material image is too large")?;
        let format = craft_image_codecs::detect(&image).ok_or("Unknown material image")?;
        let blob = vectorcraft_doc::ImageBlob::new(format.mime_type(), image);
        if blob.content_key() != map.key {
            return Err("A material map does not match its manifest".into());
        }
        imported.images.insert(map.key.clone(), blob);
    }
    Ok(imported)
}

fn constant(name: &str, ty: &str, value: impl ToString) -> craft_xml::El {
    craft_xml::El::new("input").with_attr("name", name).with_attr("type", ty).with_attr("value", value)
}

fn color([r, g, b]: [f32; 3]) -> String {
    format!("{r}, {g}, {b}")
}

/// Export a standard MaterialX document alongside every original map and a versioned package
/// manifest. The manifest preserves the source attribution and application mapping values.
fn materialx(preset: &MaterialPreset, files: &BTreeMap<String, String>, opaque_base: Option<&str>) -> ReadResult<String> {
    use craft_xml::El;
    let s = &preset.surface;
    let [r, g, b, a] = s.base_color.unwrap_or([1.0; 4]);
    let mut root = El::new("materialx").with_attr("version", "1.39").with_attr("colorspace", "lin_rec709");
    let mut shader = El::new("gltf_pbr").with_attr("name", "Surface").with_attr("type", "surfaceshader");
    let mut add = |role: Role, input: &str, ty: &str, factor: String| -> ReadResult<()> {
        let map = s.maps.get(&role);
        let derived = match role {
            Role::BaseColor => opaque_base,
            Role::Opacity => opaque_base.map(|_| COMBINED_OPACITY),
            _ => None,
        };
        let file = match (derived, map) {
            (Some(file), _) => file,
            (None, Some(map)) => files.get(&map.key).ok_or("The material is missing an image")?,
            (None, None) => {
                shader.push(constant(input, ty, factor));
                return Ok(());
            }
        };
        let name = format!("map_{input}");
        let mut image = El::new("tiledimage").with_attr("name", &name).with_attr("type", ty);
        let mut path = constant("file", "filename", file);
        if ty == "color3" {
            path.set_attr("colorspace", if map.is_some_and(|map| map.linear) { "lin_rec709" } else { "srgb_texture" });
        }
        image.push(path);
        image.push(constant("uvtiling", "vector2", format!("{}, {}", s.repeat[0], s.repeat[1])));
        root.push(image);
        if factor == "1" || factor == "1, 1, 1" {
            shader.push(El::new("input").with_attr("name", input).with_attr("type", ty).with_attr("nodename", &name));
            return Ok(());
        }
        let factor_node = format!("factor_{input}");
        let mut multiply = El::new("multiply").with_attr("name", &factor_node).with_attr("type", ty);
        multiply.push(El::new("input").with_attr("name", "in1").with_attr("type", ty).with_attr("nodename", &name));
        multiply.push(constant("in2", ty, factor));
        root.push(multiply);
        shader.push(El::new("input").with_attr("name", input).with_attr("type", ty).with_attr("nodename", &factor_node));
        Ok(())
    };
    add(Role::BaseColor, "base_color", "color3", color([r, g, b]))?;
    add(Role::Roughness, "roughness", "float", s.roughness.to_string())?;
    add(Role::Metallic, "metallic", "float", s.metallic.to_string())?;
    add(Role::Opacity, "alpha", "float", a.to_string())?;
    add(Role::AmbientOcclusion, "occlusion", "float", s.occlusion_strength.to_string())?;
    add(Role::Emissive, "emissive", "color3", color(s.emissive))?;
    if let Some(map) = s.maps.get(&Role::Normal) {
        let file = files.get(&map.key).ok_or("The normal map is missing")?;
        let image = El::new("tiledimage")
            .with_attr("name", "map_normal")
            .with_attr("type", "vector3")
            .with_child(constant("file", "filename", file))
            .with_child(constant("uvtiling", "vector2", format!("{}, {}", s.repeat[0], s.repeat[1])));
        root.push(image);
        let mut normal = El::new("normalmap").with_attr("name", "Normal").with_attr("type", "vector3");
        normal.push(El::new("input").with_attr("name", "in").with_attr("type", "vector3").with_attr("nodename", "map_normal"));
        normal.push(constant("scale", "float", s.normal_scale));
        root.push(normal);
        shader.push(El::new("input").with_attr("name", "normal").with_attr("type", "vector3").with_attr("nodename", "Normal"));
    }
    let alpha_mode = match s.alpha {
        MaterialAlpha::Opaque => 0,
        MaterialAlpha::Mask => 1,
        MaterialAlpha::Blend => 2,
        MaterialAlpha::Auto => 2,
    };
    shader.push(constant("alpha_mode", "integer", alpha_mode));
    shader.push(constant("alpha_cutoff", "float", s.alpha_cutoff));
    root.push(shader);
    let mut material = El::new("surfacematerial").with_attr("name", "Material").with_attr("type", "material");
    material.push(El::new("input").with_attr("name", "surfaceshader").with_attr("type", "surfaceshader").with_attr("nodename", "Surface"));
    if let Some(map) = s.maps.get(&Role::Height) {
        let file = files.get(&map.key).ok_or("The height map is missing")?;
        root.push(
            El::new("tiledimage")
                .with_attr("name", "map_height")
                .with_attr("type", "float")
                .with_child(constant("file", "filename", file))
                .with_child(constant("uvtiling", "vector2", format!("{}, {}", s.repeat[0], s.repeat[1]))),
        );
        root.push(
            El::new("displacement")
                .with_attr("name", "Height")
                .with_attr("type", "displacementshader")
                .with_child(El::new("input").with_attr("name", "displacement").with_attr("type", "float").with_attr("nodename", "map_height"))
                .with_child(constant("scale", "float", s.height_scale)),
        );
        material
            .push(El::new("input").with_attr("name", "displacementshader").with_attr("type", "displacementshader").with_attr("nodename", "Height"));
    }
    root.push(material);
    Ok(craft_materialx::Document::from_root(root).map_err(failure)?.to_xml())
}

type Gray16 = image::ImageBuffer<image::Luma<u16>, Vec<u16>>;

fn decode_map(doc: &Document, surface: &SurfaceMaterial, role: Role) -> ReadResult<Option<craft_image_codecs::Image>> {
    let Some(map) = surface.maps.get(&role) else { return Ok(None) };
    let blob = doc.images.get(&map.key).ok_or("The material texture is missing")?;
    let options = craft_image_codecs::DecodeOptions {
        limits: craft_image_codecs::Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: u64::MAX, max_alloc: MAX_MAP_ALLOC },
        keep_orientation: true,
    };
    craft_image_codecs::decode_with(&blob.bytes, &options).map(Some).map_err(failure)
}

fn plane(image: &craft_image_codecs::Image, channel: usize) -> Gray16 {
    let (w, h) = image.dimensions();
    let channels = image.layout().channels();
    Gray16::from_fn(w, h, |x, y| {
        let value = image.sample_normalized((y as usize * w as usize + x as usize) * channels + channel);
        image::Luma([(value.clamp(0.0, 1.0) * 65535.0).round() as u16])
    })
}

struct StandaloneAlpha {
    base_name: String,
    base: Vec<u8>,
    opacity: Vec<u8>,
    resized: bool,
}

/// MaterialX glTF PBR takes separate color3 and scalar alpha textures. The package keeps the
/// original textures, while its standalone graph uses an opaque color copy and the combined
/// base-color alpha and opacity map. This also prevents applying alpha twice on direct import.
fn standalone_alpha(doc: &Document, surface: &SurfaceMaterial) -> ReadResult<Option<StandaloneAlpha>> {
    if surface.alpha == MaterialAlpha::Opaque {
        return Ok(None);
    }
    let Some(map) = surface.maps.get(&Role::BaseColor) else { return Ok(None) };
    let blob = doc.images.get(&map.key).ok_or("The material texture is missing")?;
    let format = craft_image_codecs::detect(&blob.bytes).ok_or("Unknown material texture format")?;
    if !format.caps().alpha {
        return Ok(None);
    }
    let Some(base) = decode_map(doc, surface, Role::BaseColor)? else { return Ok(None) };
    if !base.has_translucency() {
        return Ok(None);
    }
    let mut alpha = plane(&base, base.layout().channels() - 1);
    let color = base.convert(base.layout().without_alpha(), base.sample_type());
    drop(base);
    let format = if color.sample_type().is_float()
        || !matches!(color.layout(), craft_image_codecs::ChannelLayout::Rgb | craft_image_codecs::ChannelLayout::Gray)
    {
        craft_image_codecs::Format::Tiff
    } else {
        craft_image_codecs::Format::Png
    };
    let extension = format.extensions().first().ok_or("Unknown material texture extension")?;
    let path = format!("maps/material_OpaqueBaseColor.{extension}");
    let color = craft_image_codecs::encode(&color, format, &Default::default()).map_err(failure)?;
    let mut resized = false;
    if let Some(map) = surface.maps.get(&Role::Opacity) {
        let blob = doc.images.get(&map.key).ok_or("The material opacity texture is missing")?;
        let opacity = super::formats::channel_image(&blob.bytes, |p| p[0])?;
        let (w, h) = (alpha.width().max(opacity.width()), alpha.height().max(opacity.height()));
        // Use the same bounded export-plane size as glTF for differently-sized maps.
        let longest = w.max(h);
        let scale = f64::from(4096.min(longest)) / f64::from(longest);
        let (w, h) = ((f64::from(w) * scale).round().max(1.0) as u32, (f64::from(h) * scale).round().max(1.0) as u32);
        let resize = |image: Gray16| {
            if image.dimensions() == (w, h) { image } else { image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle) }
        };
        resized = alpha.dimensions() != (w, h) || opacity.dimensions() != (w, h);
        alpha = resize(alpha);
        for (base, opacity) in alpha.pixels_mut().zip(resize(opacity).pixels()) {
            base.0[0] = ((u32::from(base.0[0]) * u32::from(opacity.0[0]) + 32767) / 65535) as u16;
        }
    }
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma16(alpha).write_to(&mut png, image::ImageFormat::Png).map_err(failure)?;
    Ok(Some(StandaloneAlpha { base_name: path, base: color, opacity: png.into_inner(), resized }))
}

pub(super) fn package(doc: &Document, preset: &MaterialPreset) -> ReadResult<Exported> {
    let mut writer = craft_zip::Writer::new();
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for (&role, map) in &preset.surface.maps {
        if files.contains_key(&map.key) {
            continue;
        }
        let blob = doc.images.get(&map.key).ok_or("The material's texture is missing")?;
        total = total.saturating_add(blob.bytes.len() as u64);
        if total > super::formats::MAX_BYTES as u64 {
            return Err("The material exceeds the export size limit".into());
        }
        let format = craft_image_codecs::detect(&blob.bytes).ok_or("Unknown material texture format")?;
        let extension = format.extensions().first().ok_or("Unknown material texture extension")?;
        let path = format!("maps/material_{}.{extension}", role_name(role, &preset.surface));
        writer.add(&path, &blob.bytes, craft_zip::Compression::Stored).map_err(failure)?;
        files.insert(map.key.clone(), path);
    }
    let mut warnings = vec![];
    let derived = standalone_alpha(doc, &preset.surface)?;
    if let Some(alpha) = &derived {
        total = total.saturating_add(alpha.base.len() as u64).saturating_add(alpha.opacity.len() as u64);
        if total > super::formats::MAX_BYTES as u64 {
            return Err("The material exceeds the export size limit".into());
        }
        writer.add(&alpha.base_name, &alpha.base, craft_zip::Compression::Stored).map_err(failure)?;
        writer.add(COMBINED_OPACITY, &alpha.opacity, craft_zip::Compression::Stored).map_err(failure)?;
        if alpha.resized {
            warnings.push(
                "MaterialX combines base-color alpha and opacity into a common-sized texture; the original maps are preserved in the package.".into(),
            );
        }
    }
    let mtlx = materialx(preset, &files, derived.as_ref().map(|alpha| alpha.base_name.as_str()))?;
    writer.add("material.mtlx", mtlx.as_bytes(), craft_zip::Compression::Deflated).map_err(failure)?;
    let mut material = preset.clone();
    let mut canonical_files = BTreeMap::new();
    for map in material.surface.maps.values_mut() {
        let blob = doc.images.get(&map.key).ok_or("The material texture is missing")?;
        let file = files.get(&map.key).cloned().ok_or("The material texture file is missing")?;
        map.key = blob.content_key();
        canonical_files.entry(map.key.clone()).or_insert(file);
    }
    let manifest = Manifest { version: 1, material, files: canonical_files };
    let data = serde_json::to_vec_pretty(&manifest).map_err(failure)?;
    writer.add(MANIFEST, &data, craft_zip::Compression::Deflated).map_err(failure)?;
    let bytes = writer.finish().map_err(failure)?;
    if bytes.len() > super::formats::MAX_BYTES {
        return Err("The material exceeds the export size limit".into());
    }
    if preset.surface.normal_y_down {
        warnings.push(
            "The MaterialX normal texture uses DirectX green-down values. The original convention is preserved in the package manifest.".into(),
        );
    }
    if preset.surface.rotation != 0.0 || preset.surface.offset != [0.0; 2] || preset.surface.wrap != [MaterialWrap::Repeat; 2] {
        warnings.push("The package manifest preserves texture rotation, offset and wrapping; the MaterialX uses repeat tiling.".into());
    }
    if preset.surface.occlusion_strength != 1.0 && preset.surface.maps.contains_key(&Role::AmbientOcclusion) {
        warnings.push("The package manifest preserves occlusion strength; the MaterialX uses the texture multiplied by that factor.".into());
    }
    if preset.surface.unlit {
        warnings.push("The package manifest preserves unlit shading; the MaterialX describes the PBR surface.".into());
    }
    Ok(Exported { bytes, warnings })
}

pub(super) fn manifest_name() -> &'static str {
    MANIFEST
}
