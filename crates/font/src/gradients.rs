//! The gradients of color layers, in the same design coordinate space as the font outlines, and the COLR and CPAL tables.
use crate::design::Letters;
use crate::opentype::{Plan, rules};
use craft_geom::{Affine, Point, Rect, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_color::{Color, GradientGeom, GradientKind, GradientPaint, GradientSpread, GradientStop, Paint};

/// The characters that color layers use as gradients: the ones written `B@gradient` in `layers`.
pub fn sources(layers: &str) -> Result<BTreeSet<char>, String> {
    rules(layers)?
        .into_iter()
        .flat_map(|(_, layers)| layers.split('+'))
        .filter_map(|layer| layer.strip_suffix("@gradient"))
        .map(|source| {
            let mut chars = source.chars();
            chars.next().filter(|_| chars.next().is_none()).ok_or_else(|| "Use one gradient source character.".into())
        })
        .collect()
}

/// The placed gradient of a color layer that is not drawn yet.
pub fn stand_in() -> GradientPaint {
    let mut paint = GradientPaint::new(vectorcraft_color::Gradient::default());
    paint.pin(Rect::new(0., 0., 1000., 1000.));
    paint
}

/// The colors of the stops of `paint`.
pub fn colors(paint: &GradientPaint) -> impl Iterator<Item = [u8; 3]> + '_ {
    paint.gradient.stops.iter().map(stop_rgb)
}

pub(crate) fn stop_rgb(stop: &GradientStop) -> [u8; 3] {
    stop.color.to_rgb_uncalibrated().map(|value| (value.clamp(0., 1.) * 255.).round() as u8)
}

pub(crate) fn paint_for_palette(plan: &Plan, palette: usize, gradient: &GradientPaint) -> Paint {
    let mut paint = gradient.clone();
    for stop in &mut paint.gradient.stops {
        let rgb = stop_rgb(stop);
        let [r, g, b] = plan.palette_color(palette, rgb);
        stop.color = Color::rgb8(r, g, b);
    }
    Paint::Gradient(Box::new(paint))
}

/// The gradient `paint` of a layer with the outline of `ch`, moved with that outline, with its placement as it is
/// drawn ([`GradientGeom::drawn_as`]).
pub(crate) fn positioned(letters: &Letters, ch: char, mut paint: GradientPaint) -> GradientPaint {
    let shift = letters.fitted_offsets.get(&ch).copied().unwrap_or_default() + f64::from(letters.plan.bearing_offset(ch));
    paint.transform(Affine::translate((shift, 0.)));
    paint.geom = paint.geom.map(|geom| geom.drawn_as(paint.gradient.kind));
    paint
}

fn fixed_transform(transform: Affine) -> Result<[i32; 6], String> {
    let mut output = [0; 6];
    for (value, coefficient) in output.iter_mut().zip(transform.as_coeffs()) {
        let scaled = (coefficient * 65536.).round();
        if !scaled.is_finite() || !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&scaled) {
            return Err("Gradient placement is outside the COLR coordinate range.".into());
        }
        *value = scaled as i32;
    }
    Ok(output)
}

/// Pick integer radius and focal coordinates together with the fixed-point affine. Off-center
/// repeats extrapolate both the ellipse basis and the displacement from focus to center, so
/// a small error in either can become visible at the farthest repetition.
fn radial_encoding(frame: Affine, focal: Point, repeats: u32, off_center: bool) -> Result<(u16, [i16; 2], Affine), String> {
    let coordinates = |span: u16| {
        let factor = f64::from(span);
        (span, [(focal.x * factor).round() as i16, (focal.y * factor).round() as i16], frame * Affine::scale(1. / factor))
    };
    if !off_center || repeats == 1 {
        return Ok(coordinates(if off_center { 1000 } else { (1000 / repeats).max(1) as u16 }));
    }

    // Retain the original 1000-point representation as a candidate. Dyadic radii can make
    // common small period transforms exact; decimal radii can represent many focal offsets
    // exactly. Balance the two quantizations at the actual size of this period too.
    let [a, b, c, d, _, _] = frame.as_coeffs();
    let balanced = ((a.hypot(b).min(c.hypot(d)) * 65536.).sqrt().round().clamp(1., 1024.) as u16).max(1);
    let spans =
        [1000, 1024, 800, 640, 512, 500, 400, 320, 256, 250, 200, 160, 128, 125, 100, 80, 64, 50, 40, 32, 25, 20, 16, 10, 8, 4, 2, 1, balanced];
    let to_unit = frame.inverse();
    let n = f64::from(repeats);
    let focus_vector = focal.to_vec2();
    let focus_length = focus_vector.hypot();
    let toward = if focus_length > 0. { focus_vector / focus_length } else { Vec2::new(1., 0.) };
    let across = Vec2::new(-toward.y, toward.x);
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    let rays = [
        toward,
        (toward + across) * diagonal,
        across,
        (across - toward) * diagonal,
        -toward,
        -(toward + across) * diagonal,
        -across,
        (toward - across) * diagonal,
    ];
    let mut best = None;
    let mut best_error = f64::INFINITY;
    for span in spans {
        let (span, center, transform) = coordinates(span);
        let Ok(fixed) = fixed_transform(transform) else { continue };
        let represented = Affine::new(fixed.map(|v| f64::from(v) / 65536.));
        if represented.determinant() == 0. {
            continue;
        }
        let relative = to_unit * represented * Affine::scale(f64::from(span));
        let [a, b, c, d, _, _] = relative.as_coeffs();
        let encoded_focal = Point::new(f64::from(center[0]) / f64::from(span), f64::from(center[1]) / f64::from(span));
        if encoded_focal.to_vec2().hypot2() >= 1. {
            continue;
        }
        let represented_focal = relative * encoded_focal;
        let focal_error = represented_focal - focal;
        let center_error = relative * Point::ORIGIN - Point::ORIGIN;
        // Bound positional error on the farthest ellipse in the ideal period's unit space.
        // The Frobenius norm bounds the error of the ellipse basis in every direction.
        let drift = (center_error * n + focal_error * (1. - n)).hypot();
        let basis_error = (a - 1.).hypot(b).hypot(c.hypot(d - 1.));
        // A focal point near the edge makes equal displacements along different rays produce
        // very different level errors. Evaluate the renderer's radial parameter of the encoded
        // gradient at authored first and farthest ellipse positions, including the closest side.
        let encoded = GradientGeom { start: Point::ORIGIN, end: Point::new(1., 0.), aspect: 1., focal: Some(encoded_focal) };
        let to_encoded = relative.inverse();
        let mut phase_error = 0.0f64;
        for level in [1., n] {
            for ray in rays {
                let authored = focal + (ray.to_point() - focal) * level;
                let phase = encoded.param_at(GradientKind::Radial, to_encoded * authored);
                phase_error = if phase.is_finite() { phase_error.max((phase - level).abs()) } else { f64::INFINITY };
            }
        }
        let error = focal_error.hypot().max(drift + n * basis_error).max(phase_error);
        if error < best_error {
            best = Some((span, center, transform));
            best_error = error;
            if error == 0. {
                break;
            }
        }
    }
    best.ok_or_else(|| "Gradient placement is outside the COLR coordinate range.".into())
}

fn layer(paint: &GradientPaint, glyph: u16, indices: &BTreeMap<[u8; 3], u16>) -> Result<craft_font_color::Layer, String> {
    use craft_font_color::{ColorStop, Extend, Fill, Gradient, Layer};
    use std::borrow::Cow;
    let source = &paint.gradient;
    let geom = paint.geom.ok_or("The gradient has no placement.")?;
    let mut extend = match source.spread {
        GradientSpread::Pad => Extend::Pad,
        GradientSpread::Repeat => Extend::Repeat,
        GradientSpread::Reflect => Extend::Reflect,
    };
    let repeats = if extend == Extend::Pad { 1 } else { source.repeat_count() };
    // Linear and radial geometry can represent a shorter period directly. A conic makes a
    // single turn using its original geometry: store every ramp's positions across that turn
    // so F2Dot14 rounding of one period does not accumulate around the circle.
    let source = if source.kind == GradientKind::Conic && extend != Extend::Pad {
        let padded = source
            .stops
            .len()
            .saturating_add(usize::from(source.stops.first().is_some_and(|stop| stop.offset > 0.)))
            .saturating_add(usize::from(source.stops.last().is_some_and(|stop| stop.offset < 1.)));
        if padded.saturating_mul(repeats as usize) > vectorcraft_color::gradient::MAX_SPREAD_STOPS {
            return Err("Use fewer stops or repeats in this conic color gradient.".into());
        }
        extend = Extend::Pad;
        source.unrolled()
    } else {
        Cow::Borrowed(source)
    };
    let mut stops: Vec<_> = source
        .stops
        .iter()
        .map(|stop| ColorStop {
            offset: (stop.offset.clamp(-2., 32767. / 16384.) * 16384.).round() as i16,
            palette_index: indices[&stop_rgb(stop)],
            alpha: (stop.opacity.clamp(0., 1.) * 16384.).round() as u16,
        })
        .collect();
    if extend != Extend::Pad {
        // VectorCraft repeats the full [0, 1] ramp, including its padded
        // ends. COLR repeats only the interval between the outermost stops.
        stops.sort_by_key(|stop| stop.offset);
        if let Some(first) = stops.first().copied().filter(|stop| stop.offset > 0) {
            stops.insert(0, ColorStop { offset: 0, ..first });
        }
        let end = 16384;
        if let Some(last) = stops.last().copied().filter(|stop| stop.offset < end) {
            stops.push(ColorStop { offset: end, ..last });
        }
    }
    let gradient = Gradient { extend, stops };
    let (fill, transform) = match source.kind {
        GradientKind::Linear => {
            let vector = geom.end - geom.start;
            let frame = Affine::new([vector.x, vector.y, -vector.y, vector.x, geom.start.x, geom.start.y]);
            // Keep most of the shortened length in integer coordinates so the fixed-point
            // transform stays well conditioned even for many repeats.
            let span = (1000 / repeats).max(1) as i16;
            let scale = 1. / (f64::from(span) * f64::from(repeats));
            (Fill::Linear { points: [[0, 0], [span, 0], [0, span]], gradient }, frame * Affine::scale(scale))
        }
        GradientKind::Radial => {
            // A radial's successive ellipses grow about its focal point. Use the renderer's
            // period placement so an off-center focus stays fixed as the ellipse shortens.
            let period = geom.period(GradientKind::Radial, repeats);
            let frame = period.unit_frame().ok_or("A radial color gradient must have a nonzero extent.")?;
            let focal = frame.inverse() * period.focal_point();
            let (span, focal, transform) = radial_encoding(frame, focal, repeats, period.focal.is_some())?;
            (Fill::Radial { centers: [focal, [0, 0]], radii: [0, span], gradient }, transform)
        }
        GradientKind::Conic => (Fill::Sweep { center: [0, 0], angles: [-16384, 16384], gradient }, geom.conic_frame() * Affine::scale(0.001)),
        _ => return Err("This gradient cannot be represented by COLR.".into()),
    };
    Ok(Layer { glyph, fill, transform: Some(fixed_transform(transform)?) })
}

pub(crate) fn add_tables(font: &mut write_fonts::FontBuilder<'_>, letters: &Letters, ids: &BTreeMap<char, u16>) -> Result<(), String> {
    use craft_font_color::{Fill, Glyph, Layer};
    use write_fonts::types::Tag;
    let plan = &letters.plan;
    let mut indices = BTreeMap::new();
    let mut palette_colors = Vec::new();
    for (base, layers) in &plan.layers {
        for (index, &(_, color)) in layers.iter().enumerate() {
            let values: Vec<_> = match plan.gradient_layers.get(&(*base, index)) {
                Some(paint) => colors(paint).collect(),
                None => vec![color],
            };
            for rgb in values {
                if let std::collections::btree_map::Entry::Vacant(entry) = indices.entry(rgb) {
                    let index = u16::try_from(palette_colors.len()).map_err(|_| "Use fewer color stops.")?;
                    entry.insert(index);
                    palette_colors.push(rgb);
                }
            }
        }
    }
    let palettes = (0..=plan.palettes.len())
        .map(|index| {
            palette_colors
                .iter()
                .map(|&rgb| {
                    let [r, g, b] = plan.palette_color(index, rgb);
                    [r, g, b, 255]
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut glyphs = Vec::new();
    for (base, layers) in &plan.layers {
        let mut output = Vec::new();
        for (index, &(ch, rgb)) in layers.iter().enumerate() {
            let glyph = ids[&ch];
            output.push(match plan.gradient_layers.get(&(*base, index)) {
                Some(paint) => layer(&positioned(letters, ch, paint.clone()), glyph, &indices)?,
                None => Layer { glyph, fill: Fill::Solid { palette_index: indices[&rgb], alpha: 16384 }, transform: None },
            });
        }
        glyphs.push(Glyph { base: ids[base], layers: output });
    }
    let glyph_count = ids.values().copied().max().unwrap_or(1).checked_add(1).ok_or("Too many color glyphs.")?;
    let tables = craft_font_color::encode(glyph_count, &glyphs, &palettes, 32 * 1024 * 1024)?;
    font.add_raw(Tag::new(b"COLR"), tables.colr);
    font.add_raw(Tag::new(b"CPAL"), tables.cpal);
    Ok(())
}

/// What a preview fills the color layer `index` of `base` with: its gradient, or `color`, in the chosen palette.
pub fn proof_paint(letters: &Letters, palette: usize, base: char, index: usize, source: char, color: [u8; 3]) -> Paint {
    if let Some(gradient) = letters.plan.gradient_layers.get(&(base, index)) {
        let gradient = positioned(letters, source, gradient.clone());
        return paint_for_palette(&letters.plan, palette, &gradient);
    }
    let [r, g, b] = letters.plan.palette_color(palette, color);
    Paint::solid(Color::rgb8(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_gradient_keeps_padding_at_each_period_boundary() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientStop};
        let mut gradient =
            Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.2, Color::rgb8(255, 0, 0)), GradientStop::new(0.8, Color::rgb8(0, 0, 255))]);
        gradient.repeats = 2;
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
            gradient.spread = spread;
            let mut paint = GradientPaint::new(gradient.clone());
            paint.pin(Rect::new(0., 0., 1000., 1000.));
            let result = layer(&paint, 1, &indices)?;
            let craft_font_color::Fill::Linear { gradient, .. } = result.fill else { return Err("Expected linear gradient".into()) };
            assert_eq!(
                gradient.stops.iter().map(|stop| (stop.offset, stop.palette_index)).collect::<Vec<_>>(),
                [(0, 0), (3277, 0), (13107, 1), (16384, 1)]
            );
        }
        Ok(())
    }

    #[test]
    fn linear_gradient_uses_geometry_for_non_power_of_two_repeat_periods() -> Result<(), String> {
        use craft_geom::Point;
        use vectorcraft_color::{Gradient, GradientStop};
        let mut gradient =
            Gradient::new(GradientKind::Linear, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), GradientStop::new(1., Color::rgb8(0, 0, 255))]);
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        for repeats in [2, 7, 100] {
            gradient.repeats = repeats;
            for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
                gradient.spread = spread;
                let mut paint = GradientPaint::new(gradient.clone());
                paint.pin(Rect::new(0., 0., 1000., 1000.));
                let geom = paint.geom.ok_or("Expected placed gradient")?;
                let result = layer(&paint, 1, &indices)?;
                let craft_font_color::Fill::Linear { points, gradient } = result.fill else { return Err("Expected linear gradient".into()) };
                assert_eq!(gradient.stops.iter().map(|stop| stop.offset).collect::<Vec<_>>(), [0, 16384]);
                let matrix = Affine::new(result.transform.ok_or("Expected gradient transform")?.map(|v| f64::from(v) / 65536.));
                let point = |p: [i16; 2]| matrix * Point::new(f64::from(p[0]), f64::from(p[1]));
                let actual = point(points[1]) - point(points[0]);
                let expected = (geom.end - geom.start) / f64::from(repeats);
                assert!((actual.x - expected.x).hypot(actual.y - expected.y) < 0.01, "{repeats}: {actual:?} vs {expected:?}");
                let cycles = expected.x.hypot(expected.y) * f64::from(repeats - 1) / actual.x.hypot(actual.y);
                assert!((cycles - f64::from(repeats - 1)).abs() < 0.02, "{repeats}: final period starts at cycle {cycles}");
            }
        }
        Ok(())
    }

    #[test]
    fn radial_gradient_repeats_keep_the_rendered_levels_and_focal_point() -> Result<(), String> {
        use craft_geom::Point;
        use vectorcraft_color::{Gradient, GradientStop};
        let mut gradient =
            Gradient::new(GradientKind::Radial, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), GradientStop::new(1., Color::rgb8(0, 0, 255))]);
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        for repeats in [7, 100] {
            gradient.repeats = repeats;
            for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
                gradient.spread = spread;
                for (radius, off_center) in [(100., false), (100., true), (1024., false), (1024., true)] {
                    let mut paint = GradientPaint::new(gradient.clone());
                    paint.pin(Rect::new(0., 0., radius * 2., radius * 2.));
                    let mut geom = paint.geom.ok_or("Expected placed gradient")?;
                    if off_center {
                        let frame = geom.unit_frame().ok_or("Expected radial frame")?;
                        geom.set_focal(Some(frame * Point::new(0.25, 0.125)));
                    }
                    paint.geom = Some(geom);
                    let result = layer(&paint, 1, &indices)?;
                    let craft_font_color::Fill::Radial { centers, radii, gradient } = result.fill else {
                        return Err("Expected radial gradient".into());
                    };
                    assert_eq!(gradient.stops.iter().map(|stop| stop.offset).collect::<Vec<_>>(), [0, 16384]);
                    let matrix = Affine::new(result.transform.ok_or("Expected gradient transform")?.map(|v| f64::from(v) / 65536.));
                    let start = matrix * Point::new(f64::from(centers[0][0]), f64::from(centers[0][1]));
                    let outer = matrix * Point::new(f64::from(centers[1][0]) + f64::from(radii[1]), f64::from(centers[1][1]));
                    assert!((start - geom.focal_point()).hypot() < 0.02);
                    let level = geom.param_at(GradientKind::Radial, outer) * f64::from(repeats);
                    assert!((level - 1.).abs() < 0.002, "radius {radius}, {repeats} {off_center}: {level}");
                    let last_period = start + (outer - start) * f64::from(repeats - 1);
                    let level = geom.param_at(GradientKind::Radial, last_period) * f64::from(repeats);
                    assert!((level - f64::from(repeats - 1)).abs() < 0.05, "radius {radius}, {repeats} {off_center}: {level}");
                }
            }
        }
        Ok(())
    }

    /// A radial gradient whose ellipse is too thin or too long to draw has the ellipse that is drawn in the color table,
    /// with the focal point at its place in that ellipse.
    #[test]
    fn a_radial_gradient_exports_the_ellipse_that_is_drawn() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientStop};
        let gradient =
            Gradient::new(GradientKind::Radial, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), GradientStop::new(1., Color::rgb8(0, 0, 255))]);
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        let mut letters = Letters::from([]);
        letters.fitted_offsets.insert('B', 30.);
        for (radius, aspect, across) in [(200., 1e-5, 0.2), (0.01, 1e5, 100.)] {
            let mut geom = GradientGeom { start: Point::new(300., 200.), end: Point::new(300. + radius, 200.), aspect, focal: None };
            let frame = geom.unit_frame().ok_or("Expected radial frame")?;
            geom.set_focal(Some(frame * Point::new(0.5, 0.25)));
            let mut paint = GradientPaint::new(gradient.clone());
            paint.geom = Some(geom);
            let result = layer(&positioned(&letters, 'B', paint), 1, &indices)?;
            let craft_font_color::Fill::Radial { centers, radii, .. } = result.fill else { return Err("Expected radial gradient".into()) };
            let matrix = Affine::new(result.transform.ok_or("Expected gradient transform")?.map(|v| f64::from(v) / 65536.));
            let side = matrix * Point::new(0., f64::from(radii[1]));
            assert!(side.distance(Point::new(330., 200. + across)) < 0.02, "aspect {aspect}: {side:?}");
            let focal = matrix * Point::new(f64::from(centers[0][0]), f64::from(centers[0][1]));
            assert!(focal.distance(Point::new(330. + radius * 0.5, 200. + across * 0.25)) < 0.02, "aspect {aspect}: {focal:?}");
        }
        Ok(())
    }

    #[test]
    fn radial_repeats_score_phase_near_the_focal_edge_of_an_ellipse() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientGeom, GradientStop};
        let radius = 100.7080078125;
        let geom = GradientGeom { start: Point::ORIGIN, end: Point::new(radius, 0.), aspect: 0.2, focal: Some(Point::new(radius * 0.989, 0.)) };
        let period = geom.period(GradientKind::Radial, 100);
        let frame = period.unit_frame().ok_or("Expected radial frame")?;
        let mut gradient =
            Gradient::new(GradientKind::Radial, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), GradientStop::new(1., Color::rgb8(0, 0, 255))]);
        gradient.repeats = 100;
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        let levels = |matrix: Affine, focal: [i16; 2], span: u16| {
            let encoded = GradientGeom {
                start: Point::ORIGIN,
                end: Point::new(f64::from(span), 0.),
                aspect: 1.,
                focal: Some(Point::new(f64::from(focal[0]), f64::from(focal[1]))),
            };
            let inverse = matrix.inverse();
            let focus = geom.focal_point();
            let phase_at = |p| encoded.param_at(GradientKind::Radial, inverse * p);
            let mut worst = 0.0f64;
            for level in [1., 100.] {
                for direction in 0..8 {
                    let angle = f64::from(direction) * std::f64::consts::FRAC_PI_4;
                    let boundary = frame * Point::new(angle.cos(), angle.sin());
                    let commanded = focus + (boundary - focus) * level;
                    worst = worst.max((phase_at(commanded) - level).abs());
                }
            }
            (phase_at(geom.end), worst)
        };
        // The old position-only score selected radius 400. Its focal rounding makes the
        // authored positive boundary nearly ten periods too far into the exported gradient.
        let previous = Affine::new(fixed_transform(frame * Affine::scale(1. / 400.))?.map(|v| f64::from(v) / 65536.));
        let old_focal = frame.inverse() * period.focal_point();
        let old_focal = [(old_focal.x * 400.).round() as i16, (old_focal.y * 400.).round() as i16];
        let (old_positive, old_worst) = levels(previous, old_focal, 400);
        assert!(old_positive > 109. && old_worst > 9., "{old_positive}, {old_worst}");
        for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
            gradient.spread = spread;
            let mut paint = GradientPaint::new(gradient.clone());
            paint.geom = Some(geom);
            let result = layer(&paint, 1, &indices)?;
            let craft_font_color::Fill::Radial { centers, radii, .. } = result.fill else { return Err("Expected radial gradient".into()) };
            let matrix = Affine::new(result.transform.ok_or("Expected gradient transform")?.map(|v| f64::from(v) / 65536.));
            let (positive, worst) = levels(matrix, centers[0], radii[1]);
            assert!((positive - 100.).abs() < 0.05, "{spread:?}: positive boundary {positive}");
            assert!(worst < old_worst, "{spread:?}: sampled phase error {worst} vs {old_worst}");
        }
        Ok(())
    }

    #[test]
    fn conic_gradient_repeats_do_not_accumulate_rounded_turn_offsets() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientStop};
        let mut gradient =
            Gradient::new(GradientKind::Conic, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), GradientStop::new(1., Color::rgb8(0, 0, 255))]);
        let indices = BTreeMap::from([([255, 0, 0], 0), ([0, 0, 255], 1)]);
        for repeats in [7, 100] {
            gradient.repeats = repeats;
            for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
                gradient.spread = spread;
                let mut paint = GradientPaint::new(gradient.clone());
                paint.pin(Rect::new(0., 0., 1000., 1000.));
                let result = layer(&paint, 1, &indices)?;
                let craft_font_color::Fill::Sweep { angles, gradient, .. } = result.fill else { return Err("Expected sweep gradient".into()) };
                assert_eq!(angles, [-16384, 16384]);
                assert_eq!(gradient.extend, craft_font_color::Extend::Pad);
                assert_eq!(gradient.stops.len(), repeats as usize * 2);
                for (run, stops) in gradient.stops.as_chunks::<2>().0.iter().enumerate() {
                    let offset = |k: usize| (16384. * k as f64 / f64::from(repeats)).round() as i16;
                    let expected = if spread == GradientSpread::Reflect && run % 2 == 1 { [1, 0] } else { [0, 1] };
                    assert_eq!([stops[0].offset, stops[1].offset], [offset(run), offset(run + 1)]);
                    assert_eq!([stops[0].palette_index, stops[1].palette_index], expected);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn conic_repeat_export_rejects_over_budget_runs_without_dropping_stops() {
        use vectorcraft_color::{Gradient, GradientStop};
        let stops = (0..200).map(|i| GradientStop::new(i as f32 / 199., Color::rgb8(255, 0, 0))).collect();
        let mut gradient = Gradient::new(GradientKind::Conic, stops);
        gradient.spread = GradientSpread::Repeat;
        gradient.repeats = 100;
        let mut paint = GradientPaint::new(gradient);
        paint.pin(Rect::new(0., 0., 1000., 1000.));
        let indices = BTreeMap::from([([255, 0, 0], 0)]);
        assert!(layer(&paint, 1, &indices).is_err_and(|error| error.contains("fewer stops or repeats")));
    }
}
