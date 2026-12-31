use super::ATOMIC;
use super::input_resize::sampled_input;
use crate::{CookContext, CookResult, NodeDefinition, node};
use craft_texture::{Image, Kind};
use materialcraft_core::OutputFormat;

/// The destination grid is the size of the intensity map. The source can have a larger grid.
#[derive(Clone, Copy)]
struct WarpSampling {
    step: [f32; 2],
    tiling: [bool; 2],
}

impl WarpSampling {
    const BASE_RESOLUTION: f32 = 256.0;

    fn new(width: u32, height: u32, intensity: f32, angle: f32, tiling: [bool; 2]) -> Self {
        let radians = angle * std::f32::consts::TAU;
        // The quarter turn rounds in radians before evaluating the sine
        let component = |phase: f32| crate::function::truncate_float(f64::from(phase).sin());
        let direction = if radians == 0.0 { [1.0, 0.0] } else { [component(radians + std::f32::consts::FRAC_PI_2), component(radians)] };
        let strength = intensity / Self::BASE_RESOLUTION;
        let (width, height) = (width as f32, height as f32);
        let shorter = width.min(height);
        let step = [direction[0] * strength * (shorter / width), direction[1] * strength * (shorter / height)];
        Self { step, tiling }
    }
}

pub(super) fn definition() -> NodeDefinition {
    node("directional_warp", "Directional warp", ATOMIC)
        .desc("Offsets the input along a direction, by an intensity map.")
        .atomic()
        .any_in("input", "Input")
        .gray_in("intensity_input", "Intensity input")
        .float("intensity", "Intensity", 10.0, 0.0, 64.0)
        .slider_range(0.0, 20.0)
        .angle("angle", "Warp angle", 0.0)
        .boolean("nearest", "Filtering", false)
        .modes(["Nearest", "Bilinear"])
        .float("map_offset", "Intensity map offset", 0.0, 0.0, 1.0)
        .any_out()
        .cook(directional_warp)
}

fn directional_warp(context: &CookContext) -> CookResult {
    let target = [context.w, context.h].map(|side| side.clamp(1, craft_texture::MAX_SIDE));
    let tiling = context.tiling_axes();
    let (nearest, offset) = (context.b("nearest"), context.f("map_offset"));
    let (image, format) = if nearest { (nearest_source(context), context.format) } else { sampled_input(context, 0) };
    let (map, map_format) = sampled_input(context, 1);
    let map = map.to_gray();
    let sampling = WarpSampling::new(target[0], target[1], context.f("intensity"), context.f("angle"), tiling);

    let source_uv = |x, y| warped_uv(x, y, target, &map, map_format, sampling, offset);
    if nearest {
        return Ok(vec![Image::generate(context.w, context.h, image.kind(), |x, y| {
            let uv = source_uv(x, y);
            image.sample_nearest_axes(uv[0], uv[1], tiling)
        })]);
    }

    // The gray sampler filters bilinearly without an offset
    if offset == 0.0
        && let Some(source) = crate::texture_sampler::NormalizedGray::new(&image, [context.w, context.h])
    {
        return Ok(vec![Image::gray(context.w, context.h, |x, y| source.sample(source_uv(x, y), tiling))]);
    }

    Ok(vec![Image::generate(context.w, context.h, image.kind(), |x, y| {
        crate::texture_sampler::sample(&image, source_uv(x, y), tiling, format, None)
    })])
}

// Nearest lookups use the connected source to avoid filtering before the warp
fn nearest_source(context: &CookContext<'_>) -> Image {
    context.input(0).cloned().unwrap_or_else(|| Image::filled(1, 1, Kind::Gray, [0.0; 4]))
}

/// The source position of output pixel `(x, y)`: shifted along the warp direction by the map value less `offset`.
fn warped_uv(x: u32, y: u32, target: [u32; 2], map: &Image, format: OutputFormat, sampling: WarpSampling, offset: f32) -> [f32; 2] {
    let (u, v) = ((x as f32 + 0.5) / target[0] as f32, (y as f32 + 0.5) / target[1] as f32);
    let amount = if [map.width(), map.height()] == target {
        map.get_gray(i64::from(x), i64::from(y), false)
    } else {
        crate::texture_sampler::sample(map, [u, v], sampling.tiling, format, None)[0]
    } - offset;
    [sampling.step[0].mul_add(amount, u), sampling.step[1].mul_add(amount, v)]
}

#[cfg(test)]
mod offset_tests {
    use super::*;
    use crate::resolve_params;
    use materialcraft_core::Value;
    use std::collections::BTreeMap;

    fn warped(map: f32, offset: f32, nearest: bool) -> Image {
        // A ramp so any shift changes the pixels
        let inputs = [Some(Image::gray(16, 1, |x, _| x as f32 / 15.0)), Some(Image::gray(16, 1, |_, _| map))];
        let params = resolve_params(
            &definition(),
            &BTreeMap::from([
                ("intensity".into(), Value::Float(10.0)),
                ("map_offset".into(), Value::Float(offset)),
                ("nearest".into(), Value::Bool(nearest)),
            ]),
        );
        let vars = BTreeMap::new();
        let context = CookContext {
            input_formats: &[OutputFormat::F32, OutputFormat::F32],
            format: OutputFormat::F32,
            w: 16,
            h: 1,
            seed: 0,
            tile: true,
            inputs: &inputs,
            params: &params,
            resource: &|_| None,
            vars: &vars,
        };
        directional_warp(&context).unwrap().remove(0)
    }

    #[test]
    fn the_map_offset_is_subtracted_before_the_shift() {
        let still = warped(0.0, 0.0, false);
        let shifted = warped(0.5, 0.0, false);
        let canceled = warped(0.5, 0.5, false);
        let row = |image: &Image| (0..16).map(|x| image.get_gray(x, 0, false)).collect::<Vec<_>>();

        assert_ne!(row(&shifted), row(&still), "a map value shifts the input");
        assert_eq!(row(&canceled), row(&still), "an equal offset cancels the shift");
    }

    #[test]
    fn nearest_filtering_returns_only_source_values() {
        let source: Vec<f32> = (0..16).map(|x| x as f32 / 15.0).collect();
        let image = warped(0.3, 0.0, true);

        assert!((0..16).all(|x| source.contains(&image.get_gray(x, 0, false))), "no blended values");
    }

    #[test]
    fn nearest_filtering_reads_a_smaller_source_unblended() {
        let inputs = [Some(Image::gray(2, 1, |x, _| x as f32)), Some(Image::gray(4, 1, |_, _| 0.0))];
        let params = resolve_params(&definition(), &BTreeMap::from([("nearest".into(), Value::Bool(true))]));
        let vars = BTreeMap::new();
        let context = CookContext {
            input_formats: &[OutputFormat::F32, OutputFormat::F32],
            format: OutputFormat::F32,
            w: 4,
            h: 1,
            seed: 0,
            tile: false,
            inputs: &inputs,
            params: &params,
            resource: &|_| None,
            vars: &vars,
        };
        let image = directional_warp(&context).unwrap().remove(0);

        assert!((0..4).all(|x| [0.0, 1.0].contains(&image.get_gray(x, 0, false))), "only the source's own values");
    }
}
