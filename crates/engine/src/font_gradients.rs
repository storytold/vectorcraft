//! Gradient color-layer artboards, in the same design coordinate space as the font outlines.
use crate::font_design::Letters;
use crate::font_export::{outline_path, outline_sources};
use crate::font_opentype::{Plan, rules};
use craft_geom::{Affine, Point, Rect, Shape, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_color::{BlendMode, Color, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Node};

pub(crate) fn sources(layers: &str) -> Result<BTreeSet<char>, String> {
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

fn simple_ancestry(doc: &Document, node: &Node) -> bool {
    let mut parent = doc.parent_of(node.id);
    while let Some(id) = parent {
        let Some(node) = doc.node(id) else { return false };
        if node.opacity != 1. || node.blend != BlendMode::Normal {
            return false;
        }
        parent = doc.parent_of(id);
    }
    node.blend == BlendMode::Normal
}

pub(crate) fn collect(doc: &Document, boards: &[(char, Rect, Affine)], wanted: &BTreeSet<char>) -> Result<BTreeMap<char, GradientPaint>, String> {
    if wanted.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut gradients: BTreeMap<char, GradientPaint> = BTreeMap::new();
    let cms = crate::cmd::colormgmt::doc_cms(doc);
    for source in outline_sources(doc, &doc.symbol_boxes(), |_| {}, |source, _| source) {
        let Some(&(ch, _, matrix)) = boards.iter().find(|(ch, rect, _)| wanted.contains(ch) && rect.contains(source.bounds.center())) else {
            continue;
        };
        let error = || format!("Draw the gradient source on one artboard with a single gradient fill and expanded outlines.\n{ch}");
        if !source.filled || source.clipped || !simple_ancestry(doc, source.node) || source.node.appearance.has_drawn_stroke() {
            return Err(error());
        }
        let mut fills = source.node.appearance.items.iter().filter_map(|item| match item {
            AppearanceItem::Fill(fill) if fill.visible && fill.opacity > 0. && !fill.paint.is_none() => Some(fill),
            _ => None,
        });
        let fill = fills.next().ok_or_else(error)?;
        if fills.next().is_some() || fill.blend != BlendMode::Normal {
            return Err(error());
        }
        let Paint::Gradient(paint) = &fill.paint else { return Err(error()) };
        let mut paint = (**paint).clone();
        if !matches!(paint.gradient.kind, GradientKind::Linear | GradientKind::Radial | GradientKind::Conic)
            || paint.gradient.method != GradientMethod::Classic
            || paint.gradient.dither
            || paint.gradient.stops.iter().any(|stop| stop.midpoint != 0.5)
        {
            return Err(format!("Use a linear, radial or conic undithered Classic gradient with centered midpoints for this color layer.\n{ch}"));
        }
        let bounds = outline_path(source.node).ok_or_else(error)?.bounding_box();
        paint.pin(bounds);
        paint.transform(matrix);
        paint.swatch = None;
        paint.gradient.dither = false;
        // No midpoint is off center, so their curve draws nothing: it must not tell two paints apart.
        paint.gradient.midpoints = vectorcraft_color::MidpointCurve::Straight;
        for stop in &mut paint.gradient.stops {
            let [r, g, b, _] = vectorcraft_color::cms::with_active(cms.clone(), || stop.color.to_rgba8(1.));
            stop.set_color(Color::rgb8(r, g, b), None);
            stop.opacity *= fill.opacity * source.node.opacity;
        }
        if let Some(previous) = gradients.get(&ch) {
            // A single outline may be formed from several opaque paths that
            // share exactly one placed gradient. A translucent union would
            // otherwise change how those separate fills overlap.
            if previous != &paint || paint.gradient.stops.iter().any(|stop| stop.opacity < 1.) {
                return Err(error());
            }
        } else {
            gradients.insert(ch, paint);
        }
    }
    Ok(gradients)
}

/// The placed gradient of a color layer that is not drawn yet.
pub(crate) fn stand_in() -> GradientPaint {
    let mut paint = GradientPaint::new(vectorcraft_color::Gradient::default());
    paint.pin(Rect::new(0., 0., 1000., 1000.));
    paint
}

pub(crate) fn colors(paint: &GradientPaint) -> impl Iterator<Item = [u8; 3]> + '_ {
    paint.gradient.stops.iter().map(stop_rgb)
}

fn stop_rgb(stop: &GradientStop) -> [u8; 3] {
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

pub(crate) fn positioned(letters: &Letters, ch: char, mut paint: GradientPaint) -> GradientPaint {
    let shift = letters.fitted_offsets.get(&ch).copied().unwrap_or_default() + f64::from(letters.plan.bearing_offset(ch));
    paint.transform(Affine::translate((shift, 0.)));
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

pub(crate) fn proof_paint(letters: &Letters, palette: usize, base: char, index: usize, source: char, color: [u8; 3]) -> Paint {
    if let Some(gradient) = letters.plan.gradient_layers.get(&(base, index)) {
        let gradient = positioned(letters, source, gradient.clone());
        return paint_for_palette(&letters.plan, palette, &gradient);
    }
    let [r, g, b] = letters.plan.palette_color(palette, color);
    Paint::solid(Color::rgb8(r, g, b))
}

pub(crate) fn render_proof(
    face: &ttf_parser::Face<'_>,
    positions: Vec<crate::font_export::Placed>,
    scale: f32,
    left: f32,
    top: f32,
) -> Result<tiny_skia::Pixmap, String> {
    use craft_geom::PathData;
    use vectorcraft_doc::Appearance;
    let mut doc = Document::new(840., 180.);
    let layer = doc.layers[0].id;
    let mut index = 0;
    for (glyph, x, y, mut paint) in positions {
        let Some((path, _)) = crate::font_specimen::glyph_outline(face, glyph) else { continue };
        let at = Affine::new([f64::from(scale), 0., 0., -f64::from(scale), f64::from(12. + (x - left) * scale), f64::from(20. + (top - y) * scale)]);
        if let Paint::Gradient(gradient) = &mut paint {
            gradient.transform(at);
        }
        let item = Node::path(doc.alloc_id(), PathData::from_bezpath(&(at * path)), Appearance::basic(paint, Paint::None, 0.));
        doc.insert(Some(layer), index, item).map_err(|error| error.to_string())?;
        index += 1;
    }
    let options = vectorcraft_render::RenderOptions { background: Some([255; 4]), artboards: false, ..Default::default() };
    let rendered = vectorcraft_render::Renderer::new().render(&doc, 840, 180, Affine::IDENTITY, &options);
    let size = tiny_skia::IntSize::from_wh(840, 180).ok_or("Cannot allocate the preview.")?;
    tiny_skia::Pixmap::from_vec(rendered.pixels, size).ok_or_else(|| "Cannot allocate the preview.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn run(session: &mut crate::Session, command: &str, params: Value) -> Result<Value, String> {
        session.execute(command, &params).map_err(|error| error.to_string())
    }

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

    #[test]
    fn palette_gradient_colors_ignore_temporary_edit_mode_layers() -> Result<(), String> {
        use craft_geom::PathData;
        use vectorcraft_doc::{Appearance, MaskEdit};
        let mut session = crate::Session::new();
        run(&mut session, "file.new", json!({"width": 600, "height": 1000, "artboards": 2}))?;
        run(&mut session, "artboard.setProps", json!({"index": 0, "name": "A", "x": 0, "y": 0}))?;
        run(&mut session, "artboard.setProps", json!({"index": 1, "name": "B", "x": 1000, "y": 0}))?;
        let id = run(&mut session, "shape.rectangle", json!({"x": 1025, "y": 150, "width": 400, "height": 650}))?["id"].clone();
        run(&mut session, "paint.setStroke", json!({"ids": [id], "none": true}))?;
        run(
            &mut session,
            "paint.setFill",
            json!({"ids": [id], "gradient": {
                "kind": "linear", "start": [1025, 475], "end": [1425, 475],
                "stops": [{"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#0000FF"}]
            }}),
        )?;
        let features = crate::font_opentype::Features { layers: "A=B@gradient".into(), ..Default::default() };
        let mut doc = (*session.doc().map_err(|error| error.to_string())?.doc).clone();
        let expected = crate::font_export::color_layer_palette_colors(&doc, "AB", 800, &features)?;
        assert_eq!(expected, [("0000FF".into(), [0, 0, 255]), ("FF0000".into(), [255, 0, 0])]);
        let layer = doc.add_layer(Some("Temporary mask edit"));
        let node = Node::path(
            doc.alloc_id(),
            PathData::from_bezpath(&Rect::new(1060., 200., 1100., 240.).to_path(0.1)),
            Appearance::basic(Paint::solid(Color::rgb8(0, 255, 0)), Paint::None, 0.),
        );
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        let object = doc.alloc_id();
        doc.mask_edit = Some(MaskEdit { object, layer });
        assert_eq!(crate::font_export::color_layer_palette_colors(&doc, "AB", 800, &features)?, expected);
        Ok(())
    }

    #[derive(Default)]
    struct ExportedPaints<'a>(Vec<ttf_parser::colr::Paint<'a>>);

    impl<'a> ttf_parser::colr::Painter<'a> for ExportedPaints<'a> {
        fn outline_glyph(&mut self, _: ttf_parser::GlyphId) {}
        fn paint(&mut self, paint: ttf_parser::colr::Paint<'a>) {
            self.0.push(paint);
        }
        fn push_clip(&mut self) {}
        fn push_clip_box(&mut self, _: ttf_parser::colr::ClipBox) {}
        fn pop_clip(&mut self) {}
        fn push_layer(&mut self, _: ttf_parser::colr::CompositeMode) {}
        fn pop_layer(&mut self) {}
        fn push_transform(&mut self, _: ttf_parser::Transform) {}
        fn pop_transform(&mut self) {}
    }

    fn exported_stops(face: &ttf_parser::Face<'_>, glyph: ttf_parser::GlyphId, kind: &str, palette: u16) -> Result<Vec<(f32, [u8; 4])>, String> {
        use ttf_parser::colr::{GradientExtend, Paint};
        let mut paints = ExportedPaints::default();
        face.paint_color_glyph(glyph, palette, ttf_parser::RgbaColor::new(0, 0, 0, 255), &mut paints).ok_or("Could not read exported color glyph")?;
        assert_eq!(paints.0.len(), 1, "{kind}: exported layer paints");
        let (extend, stops) = match (kind, &paints.0[0]) {
            ("linear", Paint::LinearGradient(gradient)) => (gradient.extend, gradient.stops(palette, &[])),
            ("radial", Paint::RadialGradient(gradient)) => (gradient.extend, gradient.stops(palette, &[])),
            ("conic", Paint::SweepGradient(gradient)) => (gradient.extend, gradient.stops(palette, &[])),
            _ => return Err(format!("Unexpected exported {kind} paint")),
        };
        assert_eq!(extend, GradientExtend::Pad);
        Ok(stops.map(|stop| (stop.stop_offset, [stop.color.red, stop.color.green, stop.color.blue, stop.color.alpha])).collect())
    }
    #[test]
    fn authored_gradient_layers_export_and_preview_their_colors() -> Result<(), String> {
        let mut session = crate::Session::new();
        run(&mut session, "file.new", json!({"width": 600, "height": 1000, "artboards": 2}))?;
        run(&mut session, "artboard.setProps", json!({"index": 0, "name": "A", "x": 0, "y": 0}))?;
        run(&mut session, "artboard.setProps", json!({"index": 1, "name": "B", "x": 1000, "y": 0}))?;
        run(&mut session, "shape.rectangle", json!({"x": 25, "y": 150, "width": 400, "height": 650}))?;
        let id = run(&mut session, "shape.rectangle", json!({"x": 1025, "y": 150, "width": 400, "height": 650}))?["id"].clone();
        run(&mut session, "paint.setStroke", json!({"ids": [id], "none": true}))?;
        let features = crate::font_opentype::Features {
            layers: "A=B@gradient".into(),
            palettes: vec![BTreeMap::from([("FF0000".into(), [0, 255, 0])])],
            ..Default::default()
        };
        for kind in ["linear", "radial", "conic"] {
            run(
                &mut session,
                "paint.setFill",
                json!({"ids": [id], "gradient": {
                    "kind": kind, "start": [1225, 475], "end": [1425, 475],
                    "stops": [{"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#0000FF"}]
                }}),
            )?;
            let doc = &session.doc().map_err(|error| error.to_string())?.doc;
            for format in ["ttf", "otf"] {
                let mut letters = crate::font_export::collect_with_metrics(doc, "AB", 800, false, 25, &features, format)?;
                features.apply(&mut letters)?;
                let bytes = crate::font_export::export(&letters, "Gradient Proof", "", format)?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
                let glyph = face.glyph_index('A').ok_or("Missing A")?;
                assert!(face.is_color_glyph(glyph), "{kind} {format}");
                assert_eq!(exported_stops(&face, glyph, kind, 0)?, [(0., [255, 0, 0, 255]), (1., [0, 0, 255, 255])], "{kind} {format} original CPAL");
                assert_eq!(
                    exported_stops(&face, glyph, kind, 1)?,
                    [(0., [0, 255, 0, 255]), (1., [0, 0, 255, 255])],
                    "{kind} {format} alternate CPAL"
                );
                let image = crate::font_export::proof(&bytes, "A", &letters, &features)?;
                let pixels = image.data().as_chunks::<4>().0;
                let red = pixels.iter().filter(|pixel| i16::from(pixel[0]) - i16::from(pixel[2]) > 50).count();
                let blue = pixels.iter().filter(|pixel| i16::from(pixel[2]) - i16::from(pixel[0]) > 50).count();
                assert!(red > 20 && blue > 20, "{kind} {format}: {red} {blue}");
                let mut alternate = features.clone();
                alternate.preview_palette = 1;
                let image = crate::font_export::proof(&bytes, "A", &letters, &alternate)?;
                let green = image.data().as_chunks::<4>().0.iter().filter(|pixel| pixel[1] > 150 && pixel[0] < 50).count();
                assert!(green > 20, "{kind} {format}");
            }
        }
        Ok(())
    }
}
