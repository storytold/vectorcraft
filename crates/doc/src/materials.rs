use std::collections::BTreeMap;

use image::{GenericImageView, Pixel, Primitive};
use serde::{Deserialize, Serialize};

/// Image channels of a physically based surface. The image's samples are stored in the document.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialMapRole {
    BaseColor,
    Roughness,
    Metallic,
    Normal,
    AmbientOcclusion,
    Height,
    Opacity,
    Emissive,
}

/// A texture image stored by content in the document's image resources.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialMap {
    pub key: String,
    /// Color images whose numeric channels are already linear (data maps are always linear).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linear: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialAlpha {
    #[default]
    Auto,
    Opaque,
    Mask,
    Blend,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialWrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

/// The material values copied into an object's 3D effect when applying a library entry.
/// Absent base color retains the object's original paint.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SurfaceMaterial {
    pub roughness: f64,
    pub metallic: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_color: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub maps: BTreeMap<MaterialMapRole, MaterialMap>,
    /// Whether the normal map uses the DirectX convention (green is down).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub normal_y_down: bool,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub emissive: [f32; 3],
    pub alpha: MaterialAlpha,
    pub alpha_cutoff: f32,
    pub unlit: bool,
    pub wrap: [MaterialWrap; 2],
    pub height_scale: f32,
    pub repeat: [f32; 2],
    pub rotation: f32,
    pub offset: [f32; 2],
}

impl Default for SurfaceMaterial {
    fn default() -> Self {
        Self {
            roughness: 1.0,
            metallic: 0.0,
            base_color: None,
            maps: BTreeMap::new(),
            normal_y_down: false,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            emissive: [0.0; 3],
            alpha: MaterialAlpha::Auto,
            alpha_cutoff: 0.5,
            unlit: false,
            wrap: [MaterialWrap::Repeat; 2],
            height_scale: 1.0,
            repeat: [1.0; 2],
            rotation: 0.0,
            offset: [0.0; 2],
        }
    }
}

/// The triangle filter holds an RGBA32F plane of source width times destination height
/// before its horizontal pass. Choose the cheaper of the two equivalent axis orders,
/// including when the maps in an export have unrelated aspect ratios.
fn filter_transpose([sw, sh]: [u32; 2], [w, h]: [u32; 2]) -> Option<bool> {
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return None;
    }
    // Material decode permits at most 256 MiB as RGBA8 and export at most 4096 squared samples.
    // Their geometric mean bounds the cheaper intermediate to 32 Mi RGBA32F samples.
    let pixels = |a, b| u64::from(a) * u64::from(b);
    if pixels(sw, sh) > (256_u64 << 20) / 4 || w > 4096 || h > 4096 {
        return None;
    }
    let direct = pixels(sw, h);
    let rotated = pixels(sh, w);
    (direct.min(rotated) <= 32 * 1024 * 1024).then_some(rotated < direct)
}

/// Read bounded linear or data samples without allocating a second full-size image.
struct MapSamplesView<'a, I> {
    image: &'a I,
    srgb: bool,
    premultiply: bool,
    transpose: bool,
}

fn finite_unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

impl<I> GenericImageView for MapSamplesView<'_, I>
where
    I: GenericImageView,
    <I::Pixel as Pixel>::Subpixel: Into<f32>,
{
    type Pixel = image::Rgba<f32>;

    fn dimensions(&self) -> (u32, u32) {
        let (w, h) = self.image.dimensions();
        if self.transpose { (h, w) } else { (w, h) }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let (x, y) = if self.transpose { (y, x) } else { (x, y) };
        let max: f32 = <<I::Pixel as Pixel>::Subpixel as Primitive>::DEFAULT_MAX_VALUE.into();
        let mut pixel = self.image.get_pixel(x, y).to_rgba().0.map(|v| {
            let v: f32 = v.into();
            finite_unit(v / max)
        });
        if self.srgb {
            pixel[..3].iter_mut().for_each(|v| *v = vectorcraft_color::cms::lab::srgb_to_linear(*v));
        }
        if self.premultiply {
            let alpha = pixel[3];
            pixel[..3].iter_mut().for_each(|v| *v *= alpha);
        }
        image::Rgba(pixel)
    }
}

/// One destination sample of the triangle filter. Its support expands with a
/// reduction; only a Repeat edge keeps the samples outside the original extent.
struct TriangleAxis {
    first: i64,
    end: i64,
    center: f64,
    scale: f64,
    total: f64,
    source: i64,
    repeat_edge: bool,
}

impl TriangleAxis {
    fn new(source: u32, dest: u32, index: u32, repeat: bool) -> Self {
        let ratio = f64::from(source) / f64::from(dest);
        let scale = ratio.max(1.0);
        let input = (f64::from(index) + 0.5) * ratio;
        let center = input - 0.5;
        let source = i64::from(source);
        let first = (input - scale).floor() as i64;
        let end = (input + scale).ceil() as i64;
        let repeat_edge = repeat && source > 1 && source != i64::from(dest) && (first < 0 || end > source);
        let first = if repeat_edge { first } else { first.clamp(0, source - 1) };
        let end = if repeat_edge { end } else { end.clamp(first + 1, source) };
        let mut axis = Self { first, end, center, scale, total: 0.0, source, repeat_edge };
        axis.total = (first..end).map(|i| axis.weight(i)).sum();
        axis
    }

    fn weight(&self, index: i64) -> f64 {
        (1.0 - ((index as f64 - self.center) / self.scale).abs()).max(0.0)
    }

    fn samples(&self) -> impl Iterator<Item = (u32, f32)> + Clone + '_ {
        (self.first..self.end).filter_map(|i| {
            let weight = self.weight(i);
            (weight > 0.0).then(|| {
                let sample = if i < 0 || i >= self.source { i.rem_euclid(self.source) } else { i };
                (sample as u32, (weight / self.total) as f32)
            })
        })
    }
}

fn sample_repeat_pixel<I: GenericImageView<Pixel = image::Rgba<f32>>>(
    image: &I,
    xs: &TriangleAxis,
    ys: impl Iterator<Item = (u32, f32)> + Clone,
) -> image::Rgba<f32> {
    let mut pixel = [0.0; 4];
    // Use the same vertical-then-horizontal order as the ordinary filter.
    for (sx, wx) in xs.samples() {
        let mut vertical = [0.0; 4];
        for (sy, wy) in ys.clone() {
            let sample = image.get_pixel(sx, sy).0;
            for (sum, value) in vertical.iter_mut().zip(sample) {
                *sum += value * wy;
            }
        }
        for (sum, value) in pixel.iter_mut().zip(vertical) {
            *sum += value * wx;
        }
    }
    image::Rgba(pixel.map(finite_unit))
}

/// Re-evaluate only the destination boundary pixels whose filter support crosses a
/// repeating edge. The ordinary triangle filter remains responsible for every interior
/// pixel; the periodic samples reuse its typed source view, with no padded source plane.
fn correct_repeat_edges<I: GenericImageView<Pixel = image::Rgba<f32>>>(image: &I, pixels: &mut image::Rgba32FImage, repeat: [bool; 2]) {
    let (sw, sh) = image.dimensions();
    let (w, h) = pixels.dimensions();
    if !(repeat[0] && sw > 1 && sw != w || repeat[1] && sh > 1 && sh != h) {
        return;
    }
    let xs: Vec<_> = (0..w).map(|x| TriangleAxis::new(sw, w, x, repeat[0])).collect();
    let edge_columns: Vec<_> = xs.iter().enumerate().filter_map(|(x, axis)| axis.repeat_edge.then_some(x)).collect();
    for y in 0..h {
        let ys = TriangleAxis::new(sh, h, y, repeat[1]);
        if !ys.repeat_edge && edge_columns.is_empty() {
            continue;
        }
        // Small filter supports can reuse a row's normalized weights without heap storage.
        // Larger reductions retain the streaming iterator and the existing memory budget.
        let mut row_samples = [(0, 0.0); 4];
        let cached = if ys.end - ys.first <= row_samples.len() as i64 {
            let mut count = 0;
            for (index, sample) in ys.samples().enumerate() {
                row_samples[index] = sample;
                count = index + 1;
            }
            Some(&row_samples[..count])
        } else {
            None
        };
        let mut correct = |x: usize| {
            let pixel = match cached {
                Some(samples) => sample_repeat_pixel(image, &xs[x], samples.iter().copied()),
                None => sample_repeat_pixel(image, &xs[x], ys.samples()),
            };
            pixels.put_pixel(x as u32, y, pixel);
        };
        if ys.repeat_edge {
            (0..xs.len()).for_each(&mut correct);
        } else {
            edge_columns.iter().copied().for_each(&mut correct);
        }
    }
}

/// Filtered material samples in the requested orientation. The backing plane may be
/// transposed to bound the separable filter's intermediate without copying the result.
pub struct MaterialMapPixels {
    pixels: image::Rgba32FImage,
    transpose: bool,
}

impl MaterialMapPixels {
    /// Logical map dimensions before the filter's temporary axis swap.
    pub fn dimensions(&self) -> (u32, u32) {
        let (w, h) = self.pixels.dimensions();
        if self.transpose { (h, w) } else { (w, h) }
    }

    /// Read a sample at the logical destination coordinates.
    pub fn get_pixel(&self, x: u32, y: u32) -> image::Rgba<f32> {
        let (x, y) = if self.transpose { (y, x) } else { (x, y) };
        *self.pixels.get_pixel(x, y)
    }
}

fn resized_map<I: GenericImageView>(image: &I, w: u32, h: u32, srgb: bool, premultiply: bool, transpose: bool, repeat: [bool; 2]) -> MaterialMapPixels
where
    <I::Pixel as Pixel>::Subpixel: Into<f32>,
{
    let (rw, rh) = if transpose { (h, w) } else { (w, h) };
    let view = MapSamplesView { image, srgb, premultiply, transpose };
    let mut pixels = image::imageops::resize(&view, rw, rh, image::imageops::FilterType::Triangle);
    let repeat = if transpose { [repeat[1], repeat[0]] } else { repeat };
    correct_repeat_edges(&view, &mut pixels, repeat);
    if premultiply {
        for pixel in pixels.pixels_mut() {
            let alpha = pixel.0[3];
            if alpha > 0.0 {
                pixel.0[..3].iter_mut().for_each(|v| *v /= alpha);
            }
        }
    }
    MaterialMapPixels { pixels, transpose }
}

fn sampled_map(image: &image::DynamicImage, w: u32, h: u32, srgb: bool, premultiply: bool, transpose: bool, repeat: [bool; 2]) -> MaterialMapPixels {
    use image::DynamicImage as D;
    // DynamicImage's GenericImageView exposes 8-bit channels. Keep the original source
    // precision by passing its typed buffer to the filter.
    match image {
        D::ImageLuma8(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageLumaA8(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgb8(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgba8(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageLuma16(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageLumaA16(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgb16(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgba16(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgb32F(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        D::ImageRgba32F(buf) => resized_map(buf, w, h, srgb, premultiply, transpose, repeat),
        _ => resized_map(image, w, h, srgb, premultiply, transpose, repeat),
    }
}

impl SurfaceMaterial {
    /// Map common glTF texture coordinates with scale, then counterclockwise rotation, then offset.
    pub fn map_uv(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (u, v) = (u * self.repeat[0], v * self.repeat[1]);
        [cos * u - sin * v + self.offset[0], sin * u + cos * v + self.offset[1]]
    }

    /// Filter a decoded material image to the requested bounded map grid. RGB color is
    /// returned in linear light, with straight alpha. Data channels stay linear and finite.
    /// Base color for alpha-consuming surfaces is weighted by its alpha while filtering.
    pub fn filtered_map(&self, image: &image::DynamicImage, role: MaterialMapRole, linear: bool, [w, h]: [u32; 2]) -> Option<MaterialMapPixels> {
        let transpose = filter_transpose([image.width(), image.height()], [w, h])?;
        let color = matches!(role, MaterialMapRole::BaseColor | MaterialMapRole::Emissive);
        let premultiply = role == MaterialMapRole::BaseColor && self.alpha != MaterialAlpha::Opaque && image.dimensions() != (w, h);
        let repeat = self.wrap.map(|wrap| wrap == MaterialWrap::Repeat);
        Some(sampled_map(image, w, h, color && !linear, premultiply, transpose, repeat))
    }

    /// Samples the nonempty height map's 3×3 neighborhood for tangent-space normals, using
    /// periodic neighbors on each Repeat axis and the nearest edge sample on Clamp or Mirror.
    pub fn height_neighborhood(&self, [x, y]: [u32; 2], [width, height]: [u32; 2], sample: impl Fn(i64, i64) -> f32) -> [[f32; 3]; 3] {
        let coordinate = |i: i64, extent: u32, wrap: MaterialWrap| {
            let extent = i64::from(extent);
            if wrap == MaterialWrap::Repeat { i.rem_euclid(extent) } else { i.clamp(0, extent - 1) }
        };
        let xs = [-1, 0, 1].map(|dx| coordinate(i64::from(x) + dx, width, self.wrap[0]));
        let ys = [-1, 0, 1].map(|dy| coordinate(i64::from(y) + dy, height, self.wrap[1]));
        ys.map(|y| xs.map(|x| sample(x, y)))
    }

    /// The limits apply to loaded documents as well as newly edited or imported materials.
    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        (0.0..=1.0).contains(&self.roughness)
            && (0.0..=1.0).contains(&self.metallic)
            && self.base_color.is_none_or(|c| c.into_iter().all(unit))
            && self.maps.values().all(|m| !m.key.is_empty() && m.key.len() <= 1024)
            && self.normal_scale.is_finite()
            && (0.0..=8.0).contains(&self.normal_scale)
            && unit(self.occlusion_strength)
            && self.emissive.into_iter().all(|v| v.is_finite() && (0.0..=64.0).contains(&v))
            && unit(self.alpha_cutoff)
            && self.height_scale.is_finite()
            && (0.0..=8.0).contains(&self.height_scale)
            && self.repeat.into_iter().all(|v| v.is_finite() && (0.01..=100.0).contains(&v))
            && self.rotation.is_finite()
            && self.rotation.abs() <= 360.0
            && self.offset.into_iter().all(|v| v.is_finite() && v.abs() <= 100.0)
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.maps.values().map(|m| std::mem::size_of::<(MaterialMapRole, MaterialMap)>() + m.key.capacity() + 2 * std::mem::size_of::<usize>()).sum()
    }
}

/// The source of a material downloaded from a library or imported from an asset package.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialSource {
    pub provider: String,
    pub asset_id: String,
    pub url: String,
    pub licence: String,
}

/// An editable entry in the document's Materials library. Applying it copies its surface values
/// into the effect, so deleting a library entry does not remove a material already used on art.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPreset {
    pub name: String,
    pub surface: SurfaceMaterial,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MaterialSource>,
}

impl MaterialPreset {
    pub const MAX: usize = 256;
    pub const MAX_NAME_BYTES: usize = 256;

    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.len() <= Self::MAX_NAME_BYTES
            && !self.name.chars().any(char::is_control)
            && self.surface.valid()
            && self.source.as_ref().is_none_or(|s| [&s.provider, &s.asset_id, &s.url, &s.licence].into_iter().all(|v| v.len() <= 2048))
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.name.capacity()
            + self.surface.heap_bytes()
            + self.source.as_ref().map_or(0, |s| s.provider.capacity() + s.asset_id.capacity() + s.url.capacity() + s.licence.capacity())
    }
}

/// The format's normal node budget also counts the entries; additionally limit the library's
/// number of materials and reject malformed or duplicate names before making it available.
pub(super) fn read_materials<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::Shared<Vec<MaterialPreset>>, D::Error> {
    use serde::de::Error as _;
    let list: Vec<MaterialPreset> = crate::node::counted_list(d)?;
    if list.len() > MaterialPreset::MAX {
        return Err(D::Error::custom("too many materials"));
    }
    let mut names = std::collections::BTreeSet::new();
    if list.iter().any(|m| !m.valid() || !names.insert(&m.name)) {
        return Err(D::Error::custom("invalid or duplicate material"));
    }
    Ok(list.into())
}

impl crate::Document {
    pub fn material(&self, name: &str) -> Option<&MaterialPreset> {
        self.materials.iter().find(|m| m.name == name)
    }
}

fn modern_three_d(effect: &crate::Effect) -> bool {
    matches!(effect.id.as_str(), "threeD.extrude" | "threeD.revolve" | "threeD.inflate" | "threeD.rotate")
}

impl crate::Appearance {
    /// Resource keys of applied library materials, including effects on individual paint rows.
    pub fn material_texture_keys(&self) -> impl Iterator<Item = &str> {
        self.effects
            .iter()
            .chain(self.items.iter().flat_map(|item| item.effects()))
            .filter(|effect| modern_three_d(effect))
            .flat_map(|effect| effect.params.get("material").and_then(|m| m.get("maps")).and_then(serde_json::Value::as_object).into_iter())
            .flat_map(|maps| maps.values())
            .filter_map(|map| map.get("key").and_then(serde_json::Value::as_str))
    }

    /// Resolve resource names when art is copied into a different document or placed namespace.
    pub fn map_material_texture_keys(&mut self, mut f: impl FnMut(&mut String)) {
        for effect in self.effects.iter_mut().chain(self.items.iter_mut().flat_map(|item| item.effects_mut())) {
            if !modern_three_d(effect) {
                continue;
            }
            if let Some(maps) = effect.params.get_mut("material").and_then(|m| m.get_mut("maps")).and_then(serde_json::Value::as_object_mut) {
                for map in maps.values_mut() {
                    if let Some(serde_json::Value::String(key)) = map.get_mut("key") {
                        f(key);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    #[test]
    fn periodic_row_samples_match_streaming_for_small_and_large_supports() {
        let source =
            image::Rgba32FImage::from_fn(7, 9, |x, y| image::Rgba([x as f32 / 7.0, y as f32 / 9.0, (x * y) as f32 / 63.0, (x + y) as f32 / 16.0]));
        for [w, h] in [[7, 17], [13, 5], [3, 2]] {
            for repeat in [[false, true], [true, false], [true, true]] {
                let original = image::imageops::resize(&source, w, h, image::imageops::FilterType::Triangle);
                let mut corrected = original.clone();
                correct_repeat_edges(&source, &mut corrected, repeat);
                for y in 0..h {
                    let ys = TriangleAxis::new(9, h, y, repeat[1]);
                    for x in 0..w {
                        let xs = TriangleAxis::new(7, w, x, repeat[0]);
                        let expected = if xs.repeat_edge || ys.repeat_edge {
                            sample_repeat_pixel(&source, &xs, ys.samples())
                        } else {
                            *original.get_pixel(x, y)
                        };
                        assert_eq!(corrected.get_pixel(x, y).0.map(f32::to_bits), expected.0.map(f32::to_bits), "{w}x{h} {repeat:?} at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn downscaled_map_edges_follow_each_repeat_axis() {
        let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, y| {
            image::Rgba([if x == 3 { 255 } else { 0 }, if y == 3 { 255 } else { 0 }, 0, 255])
        }));
        for u in [MaterialWrap::Repeat, MaterialWrap::Clamp, MaterialWrap::Mirror] {
            for v in [MaterialWrap::Repeat, MaterialWrap::Clamp, MaterialWrap::Mirror] {
                let surface = SurfaceMaterial { wrap: [u, v], ..Default::default() };
                let filtered = surface.filtered_map(&source, MaterialMapRole::Normal, true, [2, 2]).unwrap();
                let first = filtered.get_pixel(0, 0).0;
                let last = filtered.get_pixel(1, 1).0;
                let first_expected = [u, v].map(|wrap| if wrap == MaterialWrap::Repeat { 0.125 } else { 0.0 });
                let last_expected = [u, v].map(|wrap| if wrap == MaterialWrap::Repeat { 0.375 } else { 3.0 / 7.0 });
                for (actual, expected) in first[..2].iter().zip(first_expected) {
                    assert!((*actual - expected).abs() < 0.00001, "{u:?}, {v:?}: {first:?}");
                }
                for (actual, expected) in last[..2].iter().zip(last_expected) {
                    assert!((*actual - expected).abs() < 0.00001, "{u:?}, {v:?}: {last:?}");
                }
            }
        }

        // Non-integral reduction with the filter's temporary axes exchanged in the wide case.
        for [w, h] in [[5, 1], [1, 5]] {
            let axis = usize::from(w == 1);
            let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([if [x, y][axis] == 4 { 255 } else { 0 }, 0, 0, 255])
            }));
            let mut wrap = [MaterialWrap::Clamp; 2];
            wrap[axis] = MaterialWrap::Repeat;
            let surface = SurfaceMaterial { wrap, ..Default::default() };
            let target = if axis == 0 { [2, 1] } else { [1, 2] };
            let filtered = surface.filtered_map(&source, MaterialMapRole::Roughness, true, target).unwrap();
            assert!((filtered.get_pixel(0, 0).0[0] - 0.12).abs() < 0.00001, "{w}x{h}");
        }
    }

    #[test]
    fn upsampled_repeat_edge_keeps_pixel_center_phase() {
        let source =
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [0, 0, 0, 255] } else { [255; 4] })));
        for wrap in [MaterialWrap::Repeat, MaterialWrap::Clamp] {
            let surface = SurfaceMaterial { wrap: [wrap, MaterialWrap::Clamp], ..Default::default() };
            let filtered = surface.filtered_map(&source, MaterialMapRole::Roughness, true, [4, 1]).unwrap();
            let expected = if wrap == MaterialWrap::Repeat { [0.25, 0.25, 0.75, 0.75] } else { [0.0, 0.25, 0.75, 1.0] };
            for (x, expected) in expected.into_iter().enumerate() {
                assert!((filtered.get_pixel(x as u32, 0).0[0] - expected).abs() < 0.00001, "{wrap:?}");
            }
        }
    }

    #[test]
    fn filter_axis_order_bounds_crossed_aspect_intermediates() {
        assert_eq!(filter_transpose([16384, 1], [4096, 4096]), Some(true));
        assert_eq!(filter_transpose([1, 16384], [4096, 4096]), Some(false));
        assert_eq!(filter_transpose([8192, 8192], [4096, 4096]), Some(false));
        assert_eq!(filter_transpose([8193, 8192], [4096, 4096]), None);
        assert_eq!(filter_transpose([4, 4], [0, 1]), None);
        assert_eq!(filter_transpose([4, 4], [4097, 1]), None);
        let surface = SurfaceMaterial::default();
        for [w, h] in [[128, 1], [1, 128]] {
            let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([64, 128, 192, 255])));
            let filtered = surface.filtered_map(&source, MaterialMapRole::Roughness, true, [32, 32]).unwrap();
            assert_eq!(filtered.dimensions(), (32, 32));
            let expected = [64.0 / 255.0, 128.0 / 255.0, 192.0 / 255.0, 1.0];
            for y in 0..32 {
                for x in 0..32 {
                    let pixel = filtered.get_pixel(x, y).0;
                    for (actual, expected) in pixel.into_iter().zip(expected) {
                        assert!((actual - expected).abs() < 0.00001);
                    }
                }
            }
        }
    }
}
