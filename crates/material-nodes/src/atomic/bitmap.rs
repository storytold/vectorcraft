use super::ATOMIC;
use super::bitmap_placement::{BitmapPlacement, check_cancel, generate};
use crate::{CookContext, CookResult, NodeDefinition, node};
use craft_texture::{Image, Kind};
use materialcraft_core::OutputFormat;
use std::sync::atomic::AtomicBool;

pub(super) fn definition() -> NodeDefinition {
    node("bitmap", "Bitmap", ATOMIC)
        .desc("A bitmap resource of the package, resampled to the node size.")
        .atomic()
        .generator()
        .resource("resource", "Bitmap resource")
        .choice("colour_space", "Color space", &["sRGB", "Linear", "From file"], 2)
        .boolean("color_mode", "Color output", true)
        .choice("resize_mode", "Resize mode", &["Stretch", "Keep aspect ratio", "No resize"], 0)
        .choice("resize_method", "Resize method", &["Smooth", "Nearest"], 0)
        .choice("alignment", "Alignment", &["Centered", "Top left"], 0)
        .color("padding", "Padding color", [0.0, 0.0, 0.0, 0.0])
        .any_out()
        .cook(bitmap)
}

fn bitmap(context: &CookContext) -> CookResult {
    let name = context.text("resource");
    let source = context.bitmap_resource(name);
    if let Some(placement) = BitmapPlacement::of(context)
        && let Some(source) = source.as_ref()
    {
        return Ok(vec![placement.image(source, [context.w, context.h], context.b("color_mode"), OutputFormat::F32, context.format, None)?]);
    }

    let image = bitmap_image(source, name, [context.w, context.h], context.b("color_mode"), context.tile, context.format)?;

    Ok(vec![image])
}

/// Draw a decoded resource at the node size.
pub fn bitmap_image(source: Option<Image>, name: &str, size: [u32; 2], color: bool, tile: bool, format: OutputFormat) -> Result<Image, String> {
    bitmap_image_with_cancel(source, name, size, color, tile, format, None)
}

/// Draw a decoded resource with cancellation during resampling.
pub fn bitmap_image_with_cancel(
    source: Option<Image>,
    name: &str,
    [w, h]: [u32; 2],
    color: bool,
    tile: bool,
    format: OutputFormat,
    cancel: Option<&AtomicBool>,
) -> Result<Image, String> {
    check_cancel(cancel)?;
    let image = match source {
        Some(image)
            if image.integer_sampling()
                && ((image.width(), image.height()) != (w, h) || (!color && image.kind() == Kind::Color))
                && [image.width(), image.height(), w, h].into_iter().all(u32::is_power_of_two) =>
        {
            // The first filtered level converts RGB to its channel mean before storing it.
            let kind = if color { image.kind() } else { Kind::Gray };
            crate::texture_sampler::resize_bound_bitmap(image, (w, h), kind, format, cancel)?
        }
        Some(image) => stretch(&image, [w, h], tile, cancel)?,
        None if name.is_empty() => Image::generate_uv(w, h, Kind::Color, |u, v| {
            let c = if ((u * 8.0) as i32 + (v * 8.0) as i32) % 2 == 0 { 0.8 } else { 0.2 };
            [c, c, c, 1.0]
        }),
        None => return Err(format!("no bitmap resource `{name}`")),
    };

    Ok(if color { image.to_color() } else { image.to_gray() })
}

fn stretch(image: &Image, [w, h]: [u32; 2], tile: bool, cancel: Option<&AtomicBool>) -> Result<Image, String> {
    let (w, h) = craft_texture::clamp_size(w, h);
    let (sw, sh) = (image.width(), image.height());
    if cancel.is_none() || (sw, sh) == (w, h) {
        return Ok(image.resize(w, h, tile));
    }
    // Match Image::resize's whole-factor box filter and bilinear coordinates.
    if w <= sw && h <= sh && sw.is_multiple_of(w) && sh.is_multiple_of(h) {
        let (fx, fy) = (i64::from(sw / w), i64::from(sh / h));
        let inv = 1.0 / (fx * fy) as f64;
        return generate(w, h, image.kind(), cancel, |x, y| {
            let mut sum = [0.0f64; 4];
            for j in 0..fy {
                check_cancel(cancel)?;
                for i in 0..fx {
                    let pixel = image.get(i64::from(x) * fx + i, i64::from(y) * fy + j, tile);
                    for (total, sample) in sum.iter_mut().zip(pixel) {
                        *total += f64::from(sample);
                    }
                }
            }
            Ok(sum.map(|value| (value * inv) as f32))
        });
    }
    let resize = image
        .resize_rows(w, h, tile, craft_texture::resample::ResizeFilter::AreaOrLinear, &craft_texture::Limits::default())
        .map_err(|error| error.to_string())?;
    generate(w, h, image.kind(), cancel, |x, y| resize.pixel(x, y).ok_or_else(|| "invalid bitmap sample coordinates".into()))
}
