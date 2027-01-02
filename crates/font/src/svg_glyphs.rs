//! The `SVG ` table: the color layers of each glyph as an SVG document, for programs that do not draw COLR.
use crate::design::{Flavor, Letters};
use crate::gradients::{positioned, stop_rgb};
use craft_geom::{Affine, BezPath};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt::Write as _;
use vectorcraft_color::{GradientKind, GradientPaint, GradientSpread};

/// The most bytes the table takes.
const MAX_TABLE_BYTES: usize = 32 * 1024 * 1024;
/// The bytes before the document list: the version, the place of the list and a reserved number.
const HEADER_BYTES: usize = 10;
/// The bytes of one record of the document list.
const RECORD_BYTES: usize = 12;

/// Adds the `SVG ` table with a document for each glyph with color layers, in the colors of the original palette, when
/// the font takes SVG glyphs and is not for a proof. `ids` are the glyphs of the font by character. The layers have the
/// outlines that the font of this `flavor` has for them.
pub(crate) fn add_table(font: &mut write_fonts::FontBuilder<'_>, letters: &Letters, ids: &BTreeMap<char, u16>, flavor: Flavor) -> Result<(), String> {
    if !letters.plan.svg_glyphs || letters.plan.layers.is_empty() || flavor == Flavor::Proof {
        return Ok(());
    }
    let cff = flavor == Flavor::Cff;
    if letters.plan.is_variable() {
        return Err("SVG color glyphs cannot change along an axis. Turn them off or remove the variable axes.".into());
    }
    let mut outlines = BTreeMap::new();
    let mut documents = BTreeMap::new();
    let mut size = 0;
    let limit = vectorcraft_svg::MAX_SVG_GLYPH_BYTES as usize;
    for (base, layers) in &letters.plan.layers {
        let glyph = ids[base];
        let mut art = Vec::with_capacity(layers.len());
        let mut outline_bytes = 0;
        for (index, &(ch, color)) in layers.iter().enumerate() {
            let layer_outline = match outlines.entry(ch) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(outline(letters, ch, cff)?.to_svg()),
            };
            outline_bytes += layer_outline.len();
            if outline_bytes > limit {
                return Err(glyph_too_large(*base));
            }
            let gradient = letters.plan.gradient_layers.get(&(*base, index)).map(|paint| positioned(letters, ch, paint.clone()));
            art.push(Layer { ch, color, gradient });
        }
        let document = document(*base, glyph, &art, &outlines, limit)?;
        // Stop at the limit, before the documents of the other glyphs are in memory too.
        size += document.len();
        check_size(size, MAX_TABLE_BYTES)?;
        documents.insert(glyph, document);
    }
    font.add_raw(write_fonts::types::Tag::new(b"SVG "), table(&documents, MAX_TABLE_BYTES)?);
    Ok(())
}

/// A color layer: the outline of `ch` filled with `gradient`, or with `color` when it has none.
struct Layer {
    ch: char,
    color: [u8; 3],
    gradient: Option<GradientPaint>,
}

fn check_size(bytes: usize, limit: usize) -> Result<(), String> {
    if bytes > limit {
        return Err("SVG color glyphs take more than 32 MiB. Use fewer color layers or simpler outlines.".into());
    }
    Ok(())
}

/// The outline of `ch` as the font stores it, in font units with y up.
fn outline(letters: &Letters, ch: char, cff: bool) -> Result<BezPath, String> {
    let path = if cff {
        crate::formats::positioned_cubic_outline(&letters[&ch].0, letters.plan.bearing_offset(ch)).map(|(path, _)| path)
    } else {
        crate::opentype::base_outline(letters, ch).map(|glyph| crate::design::glyph_path(&glyph).unwrap_or_default())
    };
    path.map_err(|error| if error.contains('\n') { error } else { format!("{error}\n{ch}") })
}

fn glyph_too_large(base: char) -> String {
    format!("An SVG color glyph takes more than 1 MiB. Use fewer color layers or simpler outlines.\n{base}")
}

/// The document of `glyph`, which `base` maps to, in at most `limit` bytes: its layers, bottom first, with their
/// `outlines`. Its units are font units.
fn document(base: char, glyph: u16, layers: &[Layer], outlines: &BTreeMap<char, String>, limit: usize) -> Result<String, String> {
    let mut definitions = String::new();
    let mut art = String::new();
    for (index, layer) in layers.iter().enumerate() {
        let fill = match &layer.gradient {
            None => hex(layer.color),
            Some(paint) => {
                let id = format!("glyph{glyph}-paint{index}");
                definitions.push_str(&gradient(&id, paint).map_err(|error| format!("{error}\n{}", layer.ch))?);
                format!("url(#{id})")
            }
        };
        let outline = &outlines[&layer.ch];
        // Many layers can share one long outline, so the size is checked before each copy of it.
        if definitions.len() + art.len() + outline.len() > limit {
            return Err(glyph_too_large(base));
        }
        let _ = write!(art, r#"<path fill="{fill}" d="{outline}"/>"#);
    }
    if !definitions.is_empty() {
        definitions = format!("<defs>{definitions}</defs>");
    }
    // SVG has y down, and the outlines and the gradients have it up.
    let document = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" version="1.1">{definitions}<g id="glyph{glyph}"><g transform="scale(1 -1)">{art}</g></g></svg>"#
    );
    if document.len() > limit { Err(glyph_too_large(base)) } else { Ok(document) }
}

/// The definition of the placed gradient `paint`, in the space of the outlines.
fn gradient(id: &str, paint: &GradientPaint) -> Result<String, String> {
    let source = &paint.gradient;
    let (spread, repeats) = source.painted_spread();
    let geom = paint.geom.ok_or("The gradient has no placement.")?.period(source.kind, repeats);
    let (tag, place) = match source.kind {
        GradientKind::Linear => {
            let [x1, y1, x2, y2] = [geom.start.x, geom.start.y, geom.end.x, geom.end.y].map(number);
            ("linearGradient", format!(r#"x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}""#))
        }
        GradientKind::Radial => {
            let radius = (geom.end - geom.start).hypot();
            let frame = geom.unit_frame().ok_or("A radial color gradient must have a nonzero extent.")? * Affine::scale(1. / radius);
            let focal = frame.inverse() * geom.focal_point();
            let matrix = frame.as_coeffs().map(number).join(" ");
            let [radius, fx, fy] = [radius, focal.x, focal.y].map(number);
            ("radialGradient", format!(r#"cx="0" cy="0" r="{radius}" fx="{fx}" fy="{fy}" gradientTransform="matrix({matrix})""#))
        }
        _ => return Err("SVG color glyphs need linear or radial gradients. Change this gradient or turn off SVG color glyphs.".into()),
    };
    let spread = match spread {
        GradientSpread::Pad => "",
        GradientSpread::Repeat => r#" spreadMethod="repeat""#,
        GradientSpread::Reflect => r#" spreadMethod="reflect""#,
    };
    let mut definition = format!(r#"<{tag} id="{id}" gradientUnits="userSpaceOnUse" {place}{spread}>"#);
    for stop in &source.stops {
        let _ = write!(definition, r#"<stop offset="{}" stop-color="{}""#, number(f64::from(stop.offset)), hex(stop_rgb(stop)));
        if stop.opacity < 1. {
            let _ = write!(definition, r#" stop-opacity="{}""#, number(f64::from(stop.opacity.max(0.))));
        }
        definition.push_str("/>");
    }
    let _ = write!(definition, "</{tag}>");
    Ok(definition)
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// `value` with at most six decimals.
fn number(value: f64) -> String {
    ((value * 1e6).round() / 1e6).to_string()
}

/// The table that holds `documents`, by glyph, in at most `limit` bytes.
fn table(documents: &BTreeMap<u16, String>, limit: usize) -> Result<Vec<u8>, String> {
    let list = 2 + RECORD_BYTES * documents.len();
    let size = documents.values().fold(HEADER_BYTES + list, |size, document| size.saturating_add(document.len()));
    check_size(size, limit)?;
    let long = |value: usize| u32::try_from(value).map(u32::to_be_bytes).map_err(|error| error.to_string());
    let mut out = Vec::with_capacity(size);
    out.extend([0; 2]);
    out.extend(long(HEADER_BYTES)?);
    out.extend([0; 4]);
    out.extend(u16::try_from(documents.len()).map_err(|error| error.to_string())?.to_be_bytes());
    // The records count from the start of the list.
    let mut offset = list;
    for (glyph, document) in documents {
        out.extend(glyph.to_be_bytes());
        out.extend(glyph.to_be_bytes());
        out.extend(long(offset)?);
        out.extend(long(document.len())?);
        offset += document.len();
    }
    out.extend(documents.values().flat_map(|document| document.bytes()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{export, proof_font};
    use crate::opentype::{Features, GlyphMetrics};
    use craft_geom::{Point, Rect, Shape};
    use vectorcraft_color::{Color, Gradient, GradientStop, Paint};
    use vectorcraft_doc::{AppearanceItem, Node, NodeKind};

    /// A regular glyph and two layers that lie at different places, also below the baseline.
    fn letters() -> Letters {
        let square = |rect: Rect| (rect.to_path(0.1), 600);
        Letters::from([
            ('A', square(Rect::new(50., 0., 550., 700.))),
            ('B', square(Rect::new(100., -120., 300., 650.))),
            ('C', square(Rect::new(250., 80., 520., 400.))),
        ])
    }

    fn placed(kind: GradientKind, opacity: f32) -> GradientPaint {
        let mut last = GradientStop::new(1., Color::rgb8(0, 0, 255));
        last.opacity = opacity;
        let mut paint = GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0., Color::rgb8(255, 0, 0)), last]));
        paint.pin(Rect::new(250., 80., 520., 400.));
        paint
    }

    fn svg_features(layers: &str) -> Features {
        Features { layers: layers.into(), svg_glyphs: true, ..Default::default() }
    }

    fn compiled(letters: &mut Letters, features: &Features, format: &str) -> Result<Vec<u8>, String> {
        features.apply(letters)?;
        export(letters, "Sample", "", format)
    }

    /// The filled paths of the art that VectorCraft reads for `ch` from the font's `SVG ` table, bottom first.
    fn art(bytes: &[u8], ch: char) -> Result<Vec<(Rect, Paint)>, String> {
        fn paths(node: &Node, out: &mut Vec<(Rect, Paint)>) {
            if matches!(node.kind, NodeKind::Path { .. }) {
                let fill = node.appearance.items.iter().find_map(|item| match item {
                    AppearanceItem::Fill(fill) => Some(fill.paint.clone()),
                    _ => None,
                });
                out.extend(node.geometric_bounds().zip(fill));
            }
            node.children().into_iter().flatten().for_each(|child| paths(child, out));
        }
        let face = ttf_parser::Face::parse(bytes, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index(ch).ok_or("Missing glyph")?;
        let document = face.glyph_svg_image(glyph).ok_or("Missing SVG document")?;
        let (art, _) =
            vectorcraft_svg::glyph_art(document.data, u32::from(glyph.0), 1000., Color::BLACK, None).ok_or("The document does not read")?;
        let mut out = Vec::new();
        paths(&art, &mut out);
        Ok(out)
    }

    /// The bounds of the outline of `ch` in the font, with y down as in SVG.
    fn font_bounds(bytes: &[u8], ch: char) -> Result<Rect, String> {
        let face = ttf_parser::Face::parse(bytes, 0).map_err(|error| error.to_string())?;
        let bounds = face.glyph_index(ch).and_then(|glyph| face.glyph_bounding_box(glyph)).ok_or("Missing outline")?;
        let [x_min, y_min, x_max, y_max] = [bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max].map(f64::from);
        Ok(Rect::new(x_min, -y_max, x_max, -y_min))
    }

    fn solid(paint: &Paint) -> Option<[u8; 3]> {
        let Paint::Solid { color, .. } = paint else { return None };
        let [r, g, b, _] = color.to_rgba8(1.);
        Some([r, g, b])
    }

    fn close(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|difference| difference.abs() < 0.01)
    }

    /// The layers are drawn in their order at the places of the font's own outlines, also after a custom bearing moved one,
    /// and the plain outline stays as the fallback.
    #[test]
    fn layers_match_the_outlines_of_the_font() -> Result<(), String> {
        for format in ["ttf", "otf"] {
            let mut features = svg_features("A=B#FF0000+C#0066FF");
            features.glyph_metrics.insert('C', GlyphMetrics { advance: 600, left_bearing: 40 });
            let bytes = compiled(&mut letters(), &features, format)?;
            let layers = art(&bytes, 'A')?;
            assert_eq!(layers.len(), 2, "{format}");
            for ((bounds, paint), (ch, color)) in layers.iter().zip([('B', [255, 0, 0]), ('C', [0, 102, 255])]) {
                assert!(close(*bounds, font_bounds(&bytes, ch)?), "{format} {ch}: {bounds:?}");
                assert_eq!(solid(paint), Some(color), "{format} {ch}");
            }
            assert!(close(font_bounds(&bytes, 'A')?, Rect::new(50., -700., 550., 0.)), "{format} fallback");
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let glyph = |ch| face.glyph_index(ch).ok_or("Missing glyph");
            assert!(face.is_color_glyph(glyph('A')?), "{format} keeps COLR");
            assert!(face.glyph_svg_image(glyph('B')?).is_none(), "{format}: a glyph without layers has no document");
        }
        Ok(())
    }

    /// The glyphs are found by number, whatever the order of the rules.
    #[test]
    fn each_glyph_has_its_own_document() -> Result<(), String> {
        let bytes = compiled(&mut letters(), &svg_features("C=B#00FF00,A=C#0000FF"), "ttf")?;
        for (ch, layer, color) in [('A', 'C', [0, 0, 255]), ('C', 'B', [0, 255, 0])] {
            let layers = art(&bytes, ch)?;
            let [(bounds, paint)] = layers.as_slice() else { return Err(format!("{ch}: {} layers", layers.len())) };
            assert!(close(*bounds, font_bounds(&bytes, layer)?), "{ch}: {bounds:?}");
            assert_eq!(solid(paint), Some(color), "{ch}");
        }
        Ok(())
    }

    /// A gradient keeps its place, its colors and the opacity of its stops, and moves with its outline.
    #[test]
    fn gradients_keep_their_place_and_opacity() -> Result<(), String> {
        for kind in [GradientKind::Linear, GradientKind::Radial] {
            let mut glyphs = letters();
            let source = placed(kind, 0.58);
            glyphs.plan.gradient_sources.insert('C', source.clone());
            let mut features = svg_features("A=B#FF0000+C@gradient");
            // 30 units to the right of the drawing.
            features.glyph_metrics.insert('C', GlyphMetrics { advance: 600, left_bearing: 280 });
            let layers = art(&compiled(&mut glyphs, &features, "ttf")?, 'A')?;
            let Some((_, Paint::Gradient(read))) = layers.last() else { return Err(format!("{kind:?}: no gradient")) };
            assert_eq!(read.gradient.kind, kind);
            let stops: Vec<_> = read.gradient.stops.iter().map(|stop| (stop.offset, stop_rgb(stop), (stop.opacity * 100.).round())).collect();
            assert_eq!(stops, [(0., [255, 0, 0], 100.), (1., [0, 0, 255], 58.)], "{kind:?}");
            let (drawn, read) = (source.geom.ok_or("No placement")?, read.geom.ok_or("No placement")?);
            for (x, y) in [(270., 100.), (400., 240.), (500., 390.)] {
                let expected = drawn.param_at(kind, Point::new(x, y));
                let actual = read.param_at(kind, Point::new(x + 30., -y));
                assert!((expected - actual).abs() < 1e-3, "{kind:?} at {x}, {y}: {actual} instead of {expected}");
            }
        }
        Ok(())
    }

    /// The definition holds one period of a repeating gradient and says how it goes on.
    #[test]
    fn repeating_gradients_write_one_period() -> Result<(), String> {
        let mut paint = placed(GradientKind::Linear, 1.);
        paint.gradient.repeats = 4;
        paint.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(100., 50.), end: Point::new(500., 50.), aspect: 1., focal: None });
        for (spread, written) in [(GradientSpread::Repeat, "repeat"), (GradientSpread::Reflect, "reflect")] {
            paint.gradient.spread = spread;
            let definition = gradient("p", &paint)?;
            assert!(definition.contains(r#"x1="100" y1="50" x2="200" y2="50""#), "{definition}");
            assert!(definition.contains(&format!(r#"spreadMethod="{written}""#)), "{definition}");
        }
        paint.gradient.spread = GradientSpread::Pad;
        let definition = gradient("p", &paint)?;
        assert!(definition.contains(r#"x2="500""#) && !definition.contains("spreadMethod"), "{definition}");
        Ok(())
    }

    /// An off-center focal point stays where it is in a stretched radial gradient, and at its place in the ellipse that
    /// is drawn when the gradient's own ellipse is too thin to draw.
    #[test]
    fn a_radial_gradient_keeps_its_focal_point() -> Result<(), String> {
        for (aspect, drawn) in [(0.5, 0.5), (1e-5, 1e-3)] {
            let mut paint = placed(GradientKind::Radial, 1.);
            let mut geom = paint.geom.ok_or("No placement")?;
            geom.aspect = drawn;
            let focal = geom.unit_frame().ok_or("No frame")? * Point::new(0.5, 0.25);
            geom.aspect = aspect;
            let own = geom.unit_frame().ok_or("No frame")? * Point::new(0.5, 0.25);
            geom.set_focal(Some(own));
            paint.geom = Some(geom);
            let mut glyphs = letters();
            glyphs.plan.gradient_sources.insert('C', paint);
            let layers = art(&compiled(&mut glyphs, &svg_features("A=C@gradient"), "otf")?, 'A')?;
            let [(_, Paint::Gradient(read))] = layers.as_slice() else { return Err("No gradient".into()) };
            let read = read.geom.ok_or("No placement")?.focal_point();
            assert!((read - Point::new(focal.x, -focal.y)).hypot() < 0.01, "aspect {aspect}: {read:?} instead of {focal:?}");
        }
        Ok(())
    }

    /// The table is there only when it is asked for and the font has color layers.
    #[test]
    fn the_table_needs_the_setting_and_color_layers() -> Result<(), String> {
        let with_layers = Features { layers: "A=B#FF0000".into(), ..Default::default() };
        for (features, expected) in [(svg_features("A=B#FF0000"), true), (with_layers, false), (svg_features(""), false)] {
            for format in ["ttf", "otf"] {
                let bytes = compiled(&mut letters(), &features, format)?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
                assert_eq!(face.tables().svg.is_some(), expected, "{format} {:?} {}", features.layers, features.svg_glyphs);
            }
        }
        Ok(())
    }

    #[test]
    fn what_svg_glyphs_cannot_show_is_an_error() -> Result<(), String> {
        let variable = Features { width_axis: true, ..svg_features("A=B#FF0000") };
        assert!(compiled(&mut letters(), &variable, "ttf").is_err_and(|error| error.contains("variable axes")));
        // Without color layers there is no SVG glyph that the axis would leave behind.
        compiled(&mut letters(), &Features { layers: String::new(), ..variable }, "ttf")?;

        let mut glyphs = letters();
        glyphs.plan.gradient_sources.insert('C', placed(GradientKind::Conic, 1.));
        let mut features = svg_features("A=C@gradient");
        let refused = compiled(&mut glyphs, &features, "ttf");
        assert!(refused.is_err_and(|error| error.contains("linear or radial") && error.ends_with("\nC")));
        features.svg_glyphs = false;
        compiled(&mut glyphs, &features, "ttf")?;
        Ok(())
    }

    #[test]
    fn a_table_over_its_limit_is_an_error() -> Result<(), String> {
        let documents = BTreeMap::from([(3, "<svg/>".to_owned()), (7, "<svg></svg>".to_owned())]);
        let size = table(&documents, usize::MAX)?.len();
        assert_eq!(table(&documents, size)?.len(), size);
        assert!(table(&documents, size - 1).is_err());

        let outlines = BTreeMap::from([('B', "M0,0 L9,0 L9,9 Z".to_owned())]);
        let layers = [[255, 0, 0], [0, 0, 255]].map(|color| Layer { ch: 'B', color, gradient: None });
        let size = document('A', 5, &layers, &outlines, usize::MAX)?.len();
        assert_eq!(document('A', 5, &layers, &outlines, size)?.len(), size);
        // Over the limit by one byte, and before the first layer is written.
        for limit in [size - 1, 1] {
            assert!(document('A', 5, &layers, &outlines, limit).is_err_and(|error| error.ends_with("\nA")), "{limit}");
        }
        Ok(())
    }

    /// A proof draws the color layers itself, so what SVG glyphs cannot show does not stop it.
    #[test]
    fn a_proof_has_no_svg_glyphs() -> Result<(), String> {
        let mut glyphs = letters();
        glyphs.plan.gradient_sources.insert('C', placed(GradientKind::Conic, 1.));
        svg_features("A=C@gradient").apply(&mut glyphs)?;
        assert!(export(&glyphs, "Sample", "", "ttf").is_err());
        let proof = proof_font(&glyphs, "Sample", "")?;
        let face = ttf_parser::Face::parse(&proof, 0).map_err(|error| error.to_string())?;
        assert!(face.tables().svg.is_none());
        assert!(face.is_color_glyph(face.glyph_index('A').ok_or("Missing A")?));

        let mut variable = letters();
        Features { width_axis: true, ..svg_features("A=B#FF0000") }.apply(&mut variable)?;
        proof_font(&variable, "Sample", "")?;
        Ok(())
    }

    /// SVG glyphs keep the drawn colors when the font has a palette with others.
    #[test]
    fn another_palette_does_not_change_the_svg_glyphs() -> Result<(), String> {
        let mut features = svg_features("A=B#FF0000");
        features.palettes.push(BTreeMap::from([("FF0000".to_owned(), [0, 255, 0])]));
        features.preview_palette = 1;
        let layers = art(&compiled(&mut letters(), &features, "ttf")?, 'A')?;
        assert_eq!(layers.iter().map(|(_, paint)| solid(paint)).collect::<Vec<_>>(), [Some([255, 0, 0])]);
        Ok(())
    }

    #[test]
    fn the_setting_is_saved_only_when_it_is_on() -> Result<(), String> {
        let saved = |features: &Features| serde_json::to_value(features).map_err(|error| error.to_string());
        assert!(saved(&Features::default())?.get("svgGlyphs").is_none());
        let on = svg_features("A=B#FF0000");
        let read: Features = serde_json::from_value(saved(&on)?).map_err(|error| error.to_string())?;
        assert_eq!(read, on);
        Ok(())
    }
}
