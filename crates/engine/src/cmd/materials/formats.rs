use std::collections::BTreeMap;
use std::io::Cursor;

use craft_pbr::{TextureBinding, TextureEncoding, TextureInput, TextureSource};
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
use craft_texture::texture_set::{MapRole, NameLimits, TextureSet, recognize};
use vectorcraft_doc::{ImageBlob, MaterialAlpha, MaterialMap, MaterialMapRole as Role, MaterialPreset, MaterialWrap, SurfaceMaterial};

pub(super) const MAX_BYTES: usize = 128 << 20;
const MAX_TOTAL_BYTES: u64 = 512 << 20;
const MAX_MAP_ALLOC: u64 = 256 << 20;

/// The message for file names that hold no texture set, or more than one.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
pub(super) const ONE_TEXTURE_SET: &str = "Choose exactly one named texture set";

pub(super) type ReadResult<T> = Result<T, String>;

pub(super) struct Imported {
    pub preset: MaterialPreset,
    pub images: BTreeMap<String, ImageBlob>,
    pub warnings: Vec<String>,
}

fn failure(err: impl std::fmt::Display) -> String {
    err.to_string()
}

impl Imported {
    fn new(name: String, surface: SurfaceMaterial) -> Self {
        Self { preset: MaterialPreset { name, surface, source: None }, images: BTreeMap::new(), warnings: vec![] }
    }

    fn finish(self) -> ReadResult<Self> {
        if self.preset.valid() && self.images.values().map(|b| b.bytes.len() as u64).sum::<u64>() <= MAX_TOTAL_BYTES {
            Ok(self)
        } else {
            Err("Invalid material or its maps exceed the limits".into())
        }
    }

    pub(super) fn map(&mut self, role: Role, bytes: Vec<u8>, linear: bool) -> ReadResult<()> {
        if self.preset.surface.maps.contains_key(&role) {
            return Err(format!("The material has more than one {role:?} map"));
        }
        if bytes.len() > MAX_BYTES {
            return Err("The material map exceeds the file size limit".into());
        }
        let format = craft_image_codecs::detect(&bytes).ok_or("Unknown material image format")?;
        // Decode once at import to reject damaged data before creating a library entry.
        vectorcraft_doc::decode::decode_within(&bytes, MAX_MAP_ALLOC).map_err(failure)?.ok_or("Material image is too large")?;
        let blob = ImageBlob::new(format.mime_type(), bytes);
        let key = blob.content_key();
        if self.images.get(&key).is_some_and(|existing| existing.bytes != blob.bytes) {
            return Err("Two material images collide on their resource key".into());
        }
        if !self.images.contains_key(&key)
            && self.images.values().map(|b| b.bytes.len() as u64).sum::<u64>().saturating_add(blob.bytes.len() as u64) > MAX_TOTAL_BYTES
        {
            return Err("Material maps exceed the total byte limit".into());
        }
        self.images.entry(key.clone()).or_insert(blob);
        self.preset.surface.maps.insert(role, MaterialMap { key, linear });
        Ok(())
    }
}

/// The name of the file at `path` without its extension.
fn file_stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn name_of(name: &str) -> String {
    let stem: String = file_stem(name).chars().filter(|c| !c.is_control()).take(60).collect();
    if stem.trim().is_empty() { "Material".into() } else { stem }
}

/// A data channel in the same decoded RGB layout that material rendering uses.
pub(super) fn channel_image(bytes: &[u8], f: impl Fn([u16; 4]) -> u16) -> ReadResult<image::ImageBuffer<image::Luma<u16>, Vec<u16>>> {
    let (w, h) = vectorcraft_doc::header_size(bytes).ok_or("Invalid material image size")?;
    if u64::from(w) * u64::from(h) * 8 > MAX_MAP_ALLOC {
        return Err("Material channel image is too large".into());
    }
    let (image, _) = vectorcraft_doc::decode::decode_within(bytes, MAX_MAP_ALLOC).map_err(failure)?.ok_or("Material image is too large")?;
    let image = image.to_rgba16();
    Ok(image::ImageBuffer::from_fn(image.width(), image.height(), |x, y| image::Luma([f(image.get_pixel(x, y).0)])))
}

/// A data channel as a 16-bit grayscale PNG, including the inversion of a glossiness map.
fn channel(bytes: &[u8], f: impl Fn([u16; 4]) -> u16) -> ReadResult<Vec<u8>> {
    let gray = channel_image(bytes, f)?;
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma16(gray).write_to(&mut png, image::ImageFormat::Png).map_err(failure)?;
    Ok(png.into_inner())
}

fn orm(imported: &mut Imported, bytes: &[u8], ao: bool) -> ReadResult<()> {
    if ao {
        imported.map(Role::AmbientOcclusion, channel(bytes, |p| p[0])?, true)?;
    }
    imported.map(Role::Roughness, channel(bytes, |p| p[1])?, true)?;
    imported.map(Role::Metallic, channel(bytes, |p| p[2])?, true)?;
    imported.preset.surface.metallic = 1.0;
    Ok(())
}

/// The digits that `name` ends with, empty without any.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
fn last_digits(name: &str) -> &str {
    name.strip_prefix(name.trim_end_matches(|c: char| c.is_ascii_digit())).unwrap_or_default()
}

/// Whether `picture` is a picture of the material whose maps are in `set`: a single file in the same
/// folder, and the name of every map in `set` is its name with more words, as in `Metal001.png` beside
/// `Metal001_1K_Color.png`. The last word of a picture's name is a word with a number, such as `Metal001`. A file
/// whose name ends in the word for a map, such as `Metal.png` or `Old_Metal.png`, is that map, and so is one with a
/// map's word and resolution, such as `Metal128.png` or `Old_Metal128.png`: a resolution is not in the stem of its set.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
fn is_picture_of(picture: &TextureSet<'_>, set: &TextureSet<'_>) -> bool {
    let [file] = picture.maps.as_slice() else { return false };
    let name = file_stem(file.name);
    let last = name.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or(name);
    let number = last_digits(last);
    let numbered = !number.is_empty() && last.contains(char::is_alphabetic);
    let named = |rest: &str| rest.starts_with(|c: char| !c.is_alphanumeric());
    numbered
        && last_digits(&picture.stem) == number
        && picture.folder == set.folder
        && set.maps.iter().all(|map| file_stem(map.name).strip_prefix(name).is_some_and(named))
}

/// The material of the one texture set among the files `names`. A picture of that material beside its
/// maps is left out.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
pub(super) fn texture_set(names: &[String], mut read: impl FnMut(&str) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    let found = recognize(names.iter().map(String::as_str), &NameLimits::default()).map_err(failure)?;
    let others_are_pictures = |set: &&TextureSet<'_>| found.sets.iter().all(|other| std::ptr::eq(other, *set) || is_picture_of(other, set));
    let set = found.sets.iter().find(others_are_pictures).ok_or(ONE_TEXTURE_SET)?;
    let surface = SurfaceMaterial::default();
    let mut imported = Imported::new(if set.stem.is_empty() { "Material".into() } else { name_of(&set.stem) }, surface);
    let has_gl = set.maps.iter().any(|map| map.role == MapRole::Normal && map.convention == Some(craft_texture::normal::NormalConvention::OpenGl));
    for map in &set.maps {
        if map.tile.is_some() {
            return Err("UDIM texture sets require separate UV tiles".into());
        }
        if map.role == MapRole::Normal && has_gl && map.convention == Some(craft_texture::normal::NormalConvention::DirectX) {
            continue;
        }
        let bytes = read(map.name)?;
        let role = match map.role {
            MapRole::BaseColor => Role::BaseColor,
            MapRole::Roughness => Role::Roughness,
            MapRole::Metallic => Role::Metallic,
            MapRole::Normal => {
                imported.preset.surface.normal_y_down = map.convention == Some(craft_texture::normal::NormalConvention::DirectX);
                Role::Normal
            }
            MapRole::AmbientOcclusion => Role::AmbientOcclusion,
            MapRole::Height => Role::Height,
            MapRole::Opacity => Role::Opacity,
            MapRole::Emissive => Role::Emissive,
            MapRole::Glossiness => {
                imported.map(Role::Roughness, channel(&bytes, |p| u16::MAX - p[0])?, true)?;
                continue;
            }
            MapRole::PackedOrm => {
                orm(&mut imported, &bytes, true)?;
                continue;
            }
            _ => return Err("The texture set has an unsupported map role".into()),
        };
        imported.map(role, bytes, !matches!(role, Role::BaseColor | Role::Emissive))?;
        if role == Role::BaseColor {
            imported.preset.surface.base_color = Some([1.0; 4]);
        }
        if role == Role::Metallic {
            imported.preset.surface.metallic = 1.0;
        }
        if role == Role::Emissive {
            imported.preset.surface.emissive = [1.0; 3];
        }
    }
    imported.finish()
}

fn wrap(mode: craft_pbr::Wrap) -> MaterialWrap {
    match mode {
        craft_pbr::Wrap::Repeat => MaterialWrap::Repeat,
        craft_pbr::Wrap::Clamp => MaterialWrap::Clamp,
        craft_pbr::Wrap::Mirror => MaterialWrap::Mirror,
    }
}

/// The shared converter resolves shader inputs and model-specific defaults. VectorCraft
/// supports a common UV transform for the material's maps, and reports unsupported layers.
fn converted(conversion: craft_pbr::Conversion, mut read: impl FnMut(&TextureSource) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    let source = conversion.surface;
    let [r, g, b] = source.material.base_color();
    let (alpha, cutoff) = match source.alpha_mode {
        craft_pbr::AlphaMode::Opaque => (MaterialAlpha::Opaque, 0.5),
        craft_pbr::AlphaMode::Mask(cutoff) => (MaterialAlpha::Mask, cutoff),
        craft_pbr::AlphaMode::Blend => (MaterialAlpha::Blend, 0.5),
    };
    let surface = SurfaceMaterial {
        base_color: Some([r, g, b, source.alpha]),
        roughness: f64::from(source.material.roughness()),
        metallic: f64::from(source.material.metallic()),
        emissive: source.emissive,
        unlit: source.unlit,
        alpha,
        alpha_cutoff: cutoff,
        ..SurfaceMaterial::default()
    };
    let mut imported = Imported::new(if source.name.is_empty() { "Material".into() } else { source.name }, surface);
    for item in conversion.report.items {
        use craft_pbr::ReportItem;
        match item {
            ReportItem::Approximated { input, how } => imported.warnings.push(format!("{input}: {how}")),
            ReportItem::Dropped { input, why } => imported.warnings.push(format!("{input}: {why}")),
            ReportItem::Warning(s) => imported.warnings.push(s),
            _ => {}
        }
    }
    if source.clearcoat.is_some() {
        imported.warnings.push("Clearcoat is not drawn by these 3D effects".into());
    }
    if source.sheen.is_some() {
        imported.warnings.push("Sheen is not drawn by these 3D effects".into());
    }
    // MaterialX's scalar multiplication of an occlusion texture is a per-sample operation,
    // not the renderer's glTF occlusion-strength interpolation. Preserve it in the imported map.
    let ao_factor = source
        .other_inputs
        .iter()
        .find(|(name, _)| name == "occlusion")
        .and_then(|(_, values)| values.first().copied())
        .filter(|_| source.textures.iter().any(|binding| binding.input == TextureInput::Occlusion));
    if source.other_inputs.iter().any(|(name, _)| name != "occlusion" || ao_factor.is_none()) {
        imported.warnings.push("Some additional shader inputs are not drawn".into());
    }
    let mut mapping = None;
    for binding in source.textures {
        let role = match binding.input {
            TextureInput::BaseColor | TextureInput::BaseColorFirst => Role::BaseColor,
            TextureInput::Metallic => Role::Metallic,
            TextureInput::Roughness => Role::Roughness,
            TextureInput::MetallicRoughness => Role::Roughness,
            TextureInput::Normal => Role::Normal,
            TextureInput::Occlusion => Role::AmbientOcclusion,
            TextureInput::Emissive | TextureInput::EmissiveFirst => Role::Emissive,
            TextureInput::Opacity | TextureInput::OpacityRgb => Role::Opacity,
            TextureInput::Displacement => Role::Height,
            _ => {
                imported.warnings.push(format!("The {:?} map is not drawn", binding.input));
                continue;
            }
        };
        let TextureBinding { uv_set, wrap: wraps, transform, encoding, scale, input, source } = binding;
        if uv_set != 0 {
            return Err("The material needs more than one texture coordinate set".into());
        }
        let (repeat, rotation, offset) = transform.map_or(([1.0; 2], 0.0, [0.0; 2]), |t| (t.scale, t.rotation.to_degrees(), t.offset));
        let current = (repeat, rotation, offset, wraps.map(wrap));
        if mapping.is_some_and(|previous| previous != current) {
            return Err("The material has different UV transforms or wrap modes on its maps".into());
        }
        mapping = Some(current);
        let linear = match encoding {
            TextureEncoding::Linear => true,
            TextureEncoding::Srgb => false,
            TextureEncoding::Named(name) => return Err(format!("Unsupported material texture color space {name}")),
        };
        let bytes = read(&source)?;
        match input {
            TextureInput::BaseColorFirst | TextureInput::EmissiveFirst => {
                // A MaterialX float image uses its first channel as linear data. The color
                // tint already lives in the surface factor, so every RGB sample gets that scalar.
                imported.map(role, channel(&bytes, |p| p[0])?, true)?;
            }
            TextureInput::MetallicRoughness => {
                let metallic = imported.preset.surface.metallic;
                orm(&mut imported, &bytes, false)?;
                imported.preset.surface.metallic = metallic;
            }
            TextureInput::OpacityRgb => {
                imported.map(
                    Role::Opacity,
                    channel(&bytes, |p| {
                        let value = |sample| {
                            let value = f32::from(sample) / 65535.0;
                            f64::from(if linear { value } else { craft_texture::srgb_to_linear(value) })
                        };
                        ((0.2126 * value(p[0]) + 0.7152 * value(p[1]) + 0.0722 * value(p[2])) * 65535.0).round() as u16
                    })?,
                    true,
                )?;
            }
            TextureInput::Occlusion => {
                if let Some(factor) = ao_factor {
                    imported.map(role, channel(&bytes, |p| (f32::from(p[0]) * factor).round() as u16)?, true)?;
                } else {
                    imported.map(role, bytes, linear)?;
                }
            }
            _ => imported.map(role, bytes, linear)?,
        }
        if role == Role::Normal {
            imported.preset.surface.normal_scale = scale;
        }
        if role == Role::AmbientOcclusion {
            imported.preset.surface.occlusion_strength = scale;
        }
    }
    if let Some((repeat, rotation, offset, wrap)) = mapping {
        imported.preset.surface.repeat = repeat;
        imported.preset.surface.rotation = rotation;
        imported.preset.surface.offset = offset;
        imported.preset.surface.wrap = wrap;
    }
    imported.finish()
}

fn materialx(bytes: &[u8], mut resolve: impl FnMut(&str) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    let parsed = craft_materialx::Document::parse(bytes).map_err(failure)?;
    let material = parsed.read_material_with_factors(None).map_err(failure)?;
    let converted_material = craft_pbr::try_from_factored_materialx(&material).map_err(failure)?;
    converted(converted_material, |source| match source {
        TextureSource::File(name) => resolve(name),
        TextureSource::Image(_) => Err("Invalid MaterialX texture reference".into()),
    })
}

fn mesh_limits() -> craft_mesh::Limits {
    craft_mesh::Limits {
        max_materials: 256,
        max_data_bytes: MAX_TOTAL_BYTES as usize,
        max_vertices: 1_000_000,
        max_triangles: 1_000_000,
        ..Default::default()
    }
}

fn gltf(bytes: &[u8], mut resolve: impl FnMut(&str) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    let scene = craft_mesh::gltf::read(bytes, &mesh_limits(), &mut |name| resolve(name).ok()).map_err(failure)?;
    let material = scene.materials.first().ok_or("The glTF file has no material")?;
    let converted_material = craft_pbr::try_from_mesh(material).map_err(failure)?;
    let mut imported = converted(converted_material, |source| match source {
        TextureSource::Image(index) => {
            let image = scene.images.get(*index).ok_or("The glTF texture image is missing")?;
            if let Some(data) = &image.data {
                Ok(data.clone())
            } else if let Some(uri) = &image.uri {
                resolve(uri)
            } else {
                Err("The glTF texture image is missing".into())
            }
        }
        TextureSource::File(name) => resolve(name),
    })?;
    if scene.materials.len() > 1 {
        imported.warnings.push("Imported the first material in the glTF file".into());
    }
    imported.warnings.extend(scene.warnings);
    Ok(imported)
}

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
fn zip(bytes: &[u8], check: impl Fn() -> ReadResult<()>) -> ReadResult<Imported> {
    check()?;
    let mut archive = craft_zip::Archive::open(bytes, craft_zip::Limits { max_entries: 4096, max_total_bytes: MAX_TOTAL_BYTES }).map_err(failure)?;
    if archive.has_duplicate_names() {
        return Err("The material archive contains duplicate entries".into());
    }
    let mut names = Vec::new();
    for index in 0..archive.len() {
        let name = archive.entry_name(index).map_err(failure)?.ok_or("Unsafe material archive entry")?;
        if archive.entry_is_symlink(index).map_err(failure)? != Some(false) {
            return Err("Symbolic links are not allowed in material archives".into());
        }
        if archive.entry_is_dir(index).map_err(failure)? == Some(false) {
            names.push(name);
        }
    }
    let mut read = |name: &str| -> ReadResult<Vec<u8>> {
        check()?;
        if craft_zip::has_traversal_component(name) {
            return Err("Unsafe material texture path".into());
        }
        archive.read(name, MAX_BYTES as u64).map_err(failure)?.ok_or("Material texture is missing".into())
    };
    if names.iter().any(|name| name == super::package::manifest_name()) {
        let data = read(super::package::manifest_name())?;
        return super::package::read_manifest(&data, read);
    }
    if names.iter().any(|name| name == "material.mtlx") {
        let data = read("material.mtlx")?;
        return materialx(&data, read);
    }
    texture_set(&names, read)
}

#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
fn zip(_: &[u8], _: impl Fn() -> ReadResult<()>) -> ReadResult<Imported> {
    Err(super::ARCHIVES_UNAVAILABLE.into())
}

/// Import a ZIP material, asking `check` before the archive opens and before each entry is read.
/// An error from `check` ends the import; the decode of an entry already read is not interrupted.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn import_zip(bytes: &[u8], check: impl Fn() -> ReadResult<()>) -> ReadResult<Imported> {
    if bytes.len() > MAX_BYTES {
        return Err("The material source exceeds the file size limit".into());
    }
    zip(bytes, check)
}

pub(super) fn import(name: &str, bytes: Vec<u8>, resolve: impl FnMut(&str) -> ReadResult<Vec<u8>>) -> ReadResult<Imported> {
    if bytes.len() > MAX_BYTES {
        return Err("The material source exceeds the file size limit".into());
    }
    match super::super::fileio::extension(name).as_str() {
        "zip" => zip(&bytes, || Ok(())),
        "mtlx" => materialx(&bytes, resolve),
        "gltf" | "glb" => gltf(&bytes, resolve),
        _ => {
            let mut imported = Imported::new(name_of(name), SurfaceMaterial { base_color: Some([1.0; 4]), ..Default::default() });
            imported.map(Role::BaseColor, bytes, false)?;
            imported.finish()
        }
    }
}
