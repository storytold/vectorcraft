//! The PNG pictures an OBJ, USDA or USDZ file names for library surfaces, and what is drawn into
//! them where the format has no value of its own for it.

use std::collections::HashMap;

use image::{DynamicImage, GrayImage, RgbaImage};
use vectorcraft_doc::{MaterialMapRole as Role, SurfaceMaterial};

use super::TOO_LARGE;
use crate::cmd::materials::gltf::resize;

/// The most pixels along a side of a picture drawn with its mirror image beside it.
const MAX_MIRRORED_SIDE: u32 = 4096;

/// The most pixels the pictures of one 3D object hold together: 32 pictures of 4096 x 4096. An MTL
/// file has a picture for each color of the art, which the size of the PNG files alone does not bound.
const MAX_PIXELS: u64 = 1 << 29;

/// The most pixels drawn for the pictures of one 3D object, those of a picture equal to an earlier
/// one included.
pub(super) const MAX_DRAWN_PIXELS: u64 = 4 * MAX_PIXELS;

/// The pixels drawn so far for the pictures of one 3D object.
#[derive(Default)]
pub(super) struct Drawn(u64);

impl Drawn {
    /// Count `pixels` that are about to be drawn, or refuse them past [`MAX_DRAWN_PIXELS`].
    pub fn reserve(&mut self, pixels: u64) -> Result<(), String> {
        self.0 = self.0.saturating_add(pixels);
        if self.0 > MAX_DRAWN_PIXELS {
            return Err("The 3D asset's materials draw too many pixels: use smaller maps, or fewer colors or materials".into());
        }
        Ok(())
    }
}

/// The distinct pictures of one 3D object, in order of first use.
pub(super) struct Pictures {
    pub list: Vec<Vec<u8>>,
    /// The bytes and the pixels of `list`, and the most bytes it may take.
    bytes: usize,
    pixels: u64,
    limit: usize,
    drawn_pixels: Drawn,
    drawn: HashMap<Use, Vec<usize>>,
}

/// The width and height a PNG file's header gives, 0 when it has none.
fn png_size(png: &[u8]) -> [u32; 2] {
    [16, 20].map(|at| png.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map_or(0, u32::from_be_bytes))
}

/// The pixels a PNG file's header gives, 0 when it has none.
pub(super) fn png_pixels(png: &[u8]) -> u64 {
    let [w, h] = png_size(png).map(u64::from);
    w.saturating_mul(h)
}

/// What decides the pictures drawn for one use of a map: the first part with the map
/// ([`super::Source::first`]), the use, the mirrored directions, and the bits of the factors drawn in.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct Use {
    first: usize,
    name: &'static str,
    mirrored: [bool; 2],
    factors: Vec<u32>,
}

impl Use {
    pub fn new(first: usize, name: &'static str, mirrored: [bool; 2], factors: &[f32]) -> Self {
        Self { first, name, mirrored, factors: factors.iter().map(|v| v.to_bits()).collect() }
    }
}

impl Pictures {
    /// No pictures yet, and at most `limit` bytes of them.
    pub fn new(limit: usize) -> Self {
        Self { list: vec![], bytes: 0, pixels: 0, limit, drawn_pixels: Drawn::default(), drawn: HashMap::new() }
    }

    /// The indices of the pictures `draw` makes for `of`, which are drawn once. `draw` reserves the
    /// pixels of each picture before it decodes, changes or encodes it. A canceled export draws no
    /// more of them.
    pub fn draw(&mut self, of: Use, draw: impl FnOnce(&mut Drawn) -> Result<Vec<Vec<u8>>, String>) -> Result<Vec<usize>, String> {
        if let Some(known) = self.drawn.get(&of) {
            return Ok(known.clone());
        }
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        let made = draw(&mut self.drawn_pixels)?;
        let made = made.into_iter().map(|png| self.add(png)).collect::<Result<Vec<_>, _>>()?;
        self.drawn.insert(of, made.clone());
        Ok(made)
    }

    /// The index of `png` in the list; equal pictures share one.
    fn add(&mut self, png: Vec<u8>) -> Result<usize, String> {
        if let Some(known) = self.list.iter().position(|p| *p == png) {
            return Ok(known);
        }
        self.bytes = self.bytes.saturating_add(png.len());
        if self.bytes > self.limit {
            return Err(TOO_LARGE.into());
        }
        self.pixels = self.pixels.saturating_add(png_pixels(&png));
        if self.pixels > MAX_PIXELS {
            return Err("The 3D asset's material pictures hold too many pixels: use smaller maps or fewer colors".into());
        }
        self.list.push(png);
        Ok(self.list.len() - 1)
    }
}

pub(super) fn decode(png: &[u8]) -> Result<RgbaImage, String> {
    let (image, _) = vectorcraft_doc::decode::decode_within(png, 256 << 20).map_err(|e| e.to_string())?.ok_or("Material image is too large")?;
    Ok(image.into_rgba8())
}

pub(super) fn encode(image: impl Into<DynamicImage>) -> Result<Vec<u8>, String> {
    let mut png = std::io::Cursor::new(vec![]);
    image.into().write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("PNG encoding failed: {e}"))?;
    Ok(png.into_inner())
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Multiply an sRGB picture by `factor` in linear light.
pub(super) fn tint(image: &mut RgbaImage, factor: [f32; 3]) {
    let tables = factor.map(|f| -> [u8; 256] {
        std::array::from_fn(|v| byte(craft_texture::linear_to_srgb((craft_texture::srgb_to_linear(v as f32 / 255.0) * f).clamp(0.0, 1.0))))
    });
    for pixel in image.pixels_mut() {
        for (value, table) in pixel.0.iter_mut().zip(&tables) {
            *value = table[usize::from(*value)];
        }
    }
}

/// Make each pixel opaque where its alpha times `alpha` is at least `cutoff`, and clear elsewhere.
pub(super) fn cut(image: &mut RgbaImage, alpha: f32, cutoff: f32) {
    for pixel in image.pixels_mut() {
        pixel.0[3] = if f32::from(pixel.0[3]) / 255.0 * alpha >= cutoff { 255 } else { 0 };
    }
}

/// Move the alpha of `image` into a picture of its own as gray levels, when some of it is not opaque.
/// `drawn` counts that picture before it is made, and `image` stays as it is when it is refused.
pub(super) fn split_alpha(image: &mut RgbaImage, drawn: &mut Drawn) -> Result<Option<GrayImage>, String> {
    if image.pixels().all(|p| p.0[3] == 255) {
        return Ok(None);
    }
    drawn.reserve(u64::from(image.width()) * u64::from(image.height()))?;
    let gray = GrayImage::from_fn(image.width(), image.height(), |x, y| image::Luma([image.get_pixel(x, y).0[3]]));
    for pixel in image.pixels_mut() {
        pixel.0[3] = 255;
    }
    Ok(Some(gray))
}

/// One channel of `image`, times `factor`, as gray levels.
pub(super) fn channel(image: &RgbaImage, channel: usize, factor: f32) -> GrayImage {
    GrayImage::from_fn(image.width(), image.height(), |x, y| image::Luma([byte(f32::from(image.get_pixel(x, y).0[channel]) / 255.0 * factor)]))
}

/// Scale the x and y of a tangent-space normal map by `scale` and make each normal unit length
/// again, as glTF's `normalTexture.scale` does when a surface is drawn.
pub(super) fn scale_normals(image: &mut RgbaImage, scale: f32) {
    for pixel in image.pixels_mut() {
        let [x, y, z] = [0, 1, 2].map(|c| f32::from(pixel.0[c]) / 255.0 * 2.0 - 1.0);
        let (x, y) = (x * scale, y * scale);
        let length = (x * x + y * y + z * z).sqrt();
        let unit = if length > 1e-6 { [x / length, y / length, z / length] } else { [0.0, 0.0, 1.0] };
        for (value, v) in pixel.0.iter_mut().zip(unit) {
            *value = byte((v + 1.0) / 2.0);
        }
    }
}

/// The most pixels a side of `length` keeps in a picture drawn with a mirror image, in a direction
/// that has it (`twice`) or not.
fn mirrored_side(length: u32, twice: bool) -> u32 {
    length.min(if twice { MAX_MIRRORED_SIDE / 2 } else { MAX_MIRRORED_SIDE })
}

/// The pixels of the picture [`mirrored`] makes of `png` along `axes`.
pub(super) fn mirrored_pixels(png: &[u8], axes: [bool; 2]) -> u64 {
    if !axes.contains(&true) {
        return png_pixels(png);
    }
    let size = png_size(png);
    [0, 1].map(|k| u64::from(mirrored_side(size[k], axes[k])) * if axes[k] { 2 } else { 1 }).iter().product()
}

/// `image` followed by its mirror image along each of `axes`, so that repeating the result looks
/// the same as mirroring the picture. A side longer than [`MAX_MIRRORED_SIDE`] allows is scaled down,
/// which `warnings` reports.
pub(super) fn mirrored(
    image: RgbaImage,
    axes: [bool; 2],
    role: Role,
    surface: Option<&SurfaceMaterial>,
    warnings: &mut Vec<String>,
) -> Result<RgbaImage, String> {
    let Some(surface) = surface.filter(|_| axes.contains(&true)) else { return Ok(image) };
    let (w, h) = (mirrored_side(image.width(), axes[0]), mirrored_side(image.height(), axes[1]));
    if (w, h) != image.dimensions() {
        warnings.push("The MTL material's mirrored textures were scaled down to hold their mirror images.".into());
    }
    let image = resize(Some(image), w, h, [0; 4], surface, role)?;
    let at = |i: u32, length: u32| if i < length { i } else { 2 * length - 1 - i };
    let twice = |length: u32, twice: bool| if twice { 2 * length } else { length };
    Ok(RgbaImage::from_fn(twice(w, axes[0]), twice(h, axes[1]), |x, y| *image.get_pixel(at(x, w), at(y, h))))
}
