use crate::{FormatError, Result, guard};
use craft_image_codecs::{ChannelLayout, CodecError, DecodeOptions, Format, Limits as CodecLimits, SampleType};
use craft_texture::{Image, Kind, Limits, MAX_SIDE, srgb_to_linear};
use materialcraft_nodes::BitmapColorSpace;

const MAX_DECODE_BYTES: u64 = 1 << 30;

/// Decode a bitmap using its file transfer or an explicit interpretation of its stored channels. A picture of more than
/// `max_pixels` is refused before its pixels are read.
pub(crate) fn decode(bytes: &[u8], space: BitmapColorSpace, max_pixels: u64) -> Result<Image> {
    if bytes.starts_with(b"DDS ") {
        let linear = space == BitmapColorSpace::Linear;
        return guard(|| crate::dds_image::decode(bytes, linear, max_pixels), || FormatError::Image("DDS decoder failed".into()));
    }

    if is_svg(bytes) {
        return guard(|| crate::svg::decode(bytes, max_pixels), || FormatError::Image("SVG decoder failed".into()));
    }

    let (format, decoded, limits) = read_pixels(bytes, max_pixels)?;
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(FormatError::Image(format!("{w}x{h} is outside 1..={MAX_SIDE} pixels")));
    }
    let png = if space == BitmapColorSpace::FromFile && format == Format::Png { materialcraft_core::png_raster_info(bytes) } else { None };
    let stored = match space {
        BitmapColorSpace::Linear => true,
        BitmapColorSpace::Srgb => false,
        BitmapColorSpace::FromFile => png.is_some() || matches!(format, Format::Jpeg | Format::Bmp | Format::Tiff | Format::Tga),
    };
    let table = png.and_then(|info| {
        let maximum = if info.format == materialcraft_core::OutputFormat::U8 { 255 } else { 65535 };
        png_channel_table(bytes, maximum)
    });
    let float = decoded.sample_type().is_float();
    if decoded.layout().is_gray() {
        let gray = decoded.converted(ChannelLayout::Gray, SampleType::F32);
        let mut data = gray.to_f32_samples().ok_or_else(|| FormatError::Image("bad buffer".into()))?;
        if let Some(table) = &table {
            for value in &mut data {
                *value = mapped_channel(table, *value);
            }
        }
        return finish(w, h, Kind::Gray, data, !float);
    }
    let mut data = decoded.to_rgba_f32(&limits).map_err(codec_error)?;
    if let Some(table) = table {
        map_colors(&mut data, |channel| mapped_channel(&table, channel));
    } else if !(float || stored) {
        map_colors(&mut data, srgb_to_linear);
    }
    finish(w, h, Kind::Color, data, stored && !float)
}

fn finish(w: u32, h: u32, kind: Kind, data: Vec<f32>, integer_sampling: bool) -> Result<Image> {
    Image::from_data(w, h, kind, data, &Limits::default())
        .map(|image| image.with_integer_sampling(integer_sampling))
        .map_err(|error| FormatError::Image(error.to_string()))
}

/// Change the color channels of RGBA pixels and leave alpha.
fn map_colors(data: &mut [f32], change: impl Fn(f32) -> f32) {
    for pixel in data.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            *channel = change(*channel);
        }
    }
}

fn is_svg(bytes: &[u8]) -> bool {
    const SVG_SNIFF_BYTES: usize = 4096;
    std::str::from_utf8(bytes.get(..bytes.len().min(SVG_SNIFF_BYTES)).unwrap_or_default()).is_ok_and(|text| text.contains("<svg"))
}

fn read_pixels(bytes: &[u8], max_pixels: u64) -> Result<(Format, craft_image_codecs::Image, CodecLimits)> {
    const LARGEST: u64 = MAX_SIDE as u64 * MAX_SIDE as u64;
    let limits = CodecLimits::new(MAX_SIDE, MAX_SIDE, LARGEST.min(max_pixels), MAX_DECODE_BYTES);
    let opts = DecodeOptions { limits, keep_orientation: true };
    let format = craft_image_codecs::detect(bytes).unwrap_or(Format::Tga);
    let failed = || FormatError::Image("the decoder failed on this file".into());
    let over = |error| match error {
        CodecError::LimitExceeded(ref message) if max_pixels < LARGEST && (pixel_limit(message, max_pixels) || over_pixels(bytes, max_pixels)) => {
            FormatError::TooManyPixels
        }
        error => codec_error(error),
    };
    let decoded = guard(|| craft_image_codecs::decode_as_with(format, bytes, &opts).map_err(over), failed)?;
    Ok((format, decoded, limits))
}

/// Whether the codec's size check refused the pixel count.
fn pixel_limit(message: &str, max_pixels: u64) -> bool {
    message
        .split_once(" pixels exceed max ")
        .is_some_and(|(pixels, limit)| limit.parse::<u64>() == Ok(max_pixels) && pixels.parse::<u64>().is_ok_and(|pixels| pixels > max_pixels))
}

/// Whether the file states an allowed size that has more pixels than are left.
fn over_pixels(bytes: &[u8], max_pixels: u64) -> bool {
    craft_image_codecs::probe_size(bytes).is_ok_and(|(w, h)| w <= MAX_SIDE && h <= MAX_SIDE && u64::from(w) * u64::from(h) > max_pixels)
}

fn codec_error(error: CodecError) -> FormatError {
    match error {
        CodecError::LimitExceeded(message) => FormatError::Image(message),
        error => FormatError::Image(error.to_string()),
    }
}

fn png_channel_table(bytes: &[u8], maximum: u32) -> Option<Vec<f32>> {
    let metadata = craft_image_codecs::png_probe::color_chunks(bytes)?;
    if metadata.srgb {
        return None;
    }
    // Recover the five-place file gamma before rounding the correction exponent.
    let gamma = (f64::from(metadata.gamma?) * 100_000.0).round() / 100_000.0;
    let ratio = gamma * 2.2;
    let exponent = (100_000.0 / ratio).round() / 100_000.0;
    if (ratio * 100_000.0).round() >= 95_000.0 && exponent >= 0.95 {
        return None;
    }
    let levels = f64::from(maximum);
    Some((0..=maximum).map(|v| ((f64::from(v) / levels).powf(exponent) * levels).round() as f32 / maximum as f32).collect())
}

fn mapped_channel(table: &[f32], value: f32) -> f32 {
    let last = table.len().saturating_sub(1) as f32;
    table.get((value * last).round() as usize).copied().unwrap_or(value)
}

#[cfg(test)]
#[path = "image.test.rs"]
mod tests;
