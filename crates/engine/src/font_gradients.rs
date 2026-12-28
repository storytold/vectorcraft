//! Gradient color-layer artboards, in the same design coordinate space as the font outlines.
use crate::font_export::{outline_path, outline_sources};
use craft_geom::{Affine, Rect, Shape};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientMethod, GradientPaint, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Node};
pub(crate) use vectorcraft_font::gradients::{colors, proof_paint, sources, stand_in};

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
    fn saved_svg_glyphs_reach_the_export_and_are_one_undo_step() -> Result<(), String> {
        let mut session = crate::Session::new();
        run(&mut session, "file.new", json!({"width": 600, "height": 1000, "artboards": 2}))?;
        run(&mut session, "artboard.setProps", json!({"index": 0, "name": "A", "x": 0, "y": 0}))?;
        run(&mut session, "artboard.setProps", json!({"index": 1, "name": "B", "x": 1000, "y": 0}))?;
        run(&mut session, "shape.rectangle", json!({"x": 25, "y": 150, "width": 400, "height": 650}))?;
        let id = run(&mut session, "shape.rectangle", json!({"x": 1025, "y": 150, "width": 400, "height": 650}))?["id"].clone();
        run(&mut session, "paint.setStroke", json!({"ids": [id], "none": true}))?;
        run(
            &mut session,
            "paint.setFill",
            json!({"ids": [id], "gradient": {
                "kind": "radial", "start": [1225, 475], "end": [1425, 475],
                "stops": [{"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#0000FF", "opacity": 58}]
            }}),
        )?;
        let settings = |svg: bool| json!({"family": "Colors", "features": {"layers": "A=B@gradient", "svgGlyphs": svg}});
        run(&mut session, "document.setFontSettings", settings(false))?;
        assert_eq!(run(&mut session, "document.setFontSettings", settings(true))?, json!({"changed": true}));
        // Saving the same settings again adds no step, so one undo removes the setting.
        assert_eq!(run(&mut session, "document.setFontSettings", settings(true))?, json!({"changed": false}));

        let document = |session: &mut crate::Session| -> Result<Option<String>, String> {
            let font = run(session, "document.exportFont", json!({"format": "ttf"}))?;
            let bytes = font["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or("Missing font bytes")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let glyph = face.glyph_index('A').ok_or("Missing A")?;
            assert!(face.is_color_glyph(glyph), "COLR stays with and without SVG glyphs");
            Ok(face.glyph_svg_image(glyph).map(|document| String::from_utf8_lossy(document.data).into_owned()))
        };
        let svg = document(&mut session)?.ok_or("Missing SVG glyph")?;
        assert!(svg.contains("<radialGradient") && svg.contains(r#"stop-opacity="0.58""#), "{svg}");
        run(&mut session, "edit.undo", json!({}))?;
        assert_eq!(document(&mut session)?, None);
        run(&mut session, "edit.redo", json!({}))?;
        assert_eq!(document(&mut session)?, Some(svg));

        // The proofs are drawn without the SVG glyphs, so only the font is refused for a conic layer.
        run(
            &mut session,
            "paint.setFill",
            json!({"ids": [id], "gradient": {
                "kind": "conic", "start": [1225, 475], "end": [1425, 475],
                "stops": [{"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#0000FF"}]
            }}),
        )?;
        let error = run(&mut session, "document.exportFont", json!({"format": "ttf"})).err().ok_or("A conic SVG glyph was exported")?;
        assert!(error.contains("SVG color glyphs need linear or radial gradients"), "{error}");
        for format in ["png", "csv"] {
            run(&mut session, "document.exportFont", json!({"format": format, "sample": "A"}))?;
        }
        run(&mut session, crate::font_specimen::COMMAND, json!({"sample": "A"}))?;
        Ok(())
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
